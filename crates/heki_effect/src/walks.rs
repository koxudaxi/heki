//! Walks of a loaded document (`walk-mirrors`, `MUT209`): the places of the document each
//! function reads, relative to its parameters, and the places a walk from a function reaches.
//!
//! A document is the dicts and lists `json.load` or `yaml.safe_load` return. A **place** is a
//! path of keys from the document's root, [`Step::Any`] standing for any key of a map or any item
//! of a list. A function's facts ([`WalkFacts`]) name places by a base, one of its parameters or
//! the result of one of its project calls, and the steps from there:
//!
//! - **Reads**: `d["k"]`, `d.get("k")`, `"k" in d`, iterating `d` or its `.items()`, `.values()`,
//!   `.keys()`, `len(d)` and the other builtins of [`ITERATING_BUILTINS`], each with the tests
//!   of the function's parameters that hold where it reads ([`crate::guards`]).
//! - **Calls**: each project call handing on a value that holds a place, with what each parameter
//!   of the callee receives, constants among them (they decide the callee's tests of them), and a
//!   generator expression, which receives the iterable it walks.
//! - **Returns**: what the function returns, or yields when it is a generator.
//!
//! The local flow is one pass over the blocks in reverse postorder: a phi joins what its inputs
//! hold, and an input from later in the function (a loop's back edge) holds nothing then.
//! Propagation ([`propagate`]) replaces the call results among the returned values by what the
//! callees return, so a function's [`WalkFacts::returned`] names its parameters only.
//!
//! A walk ([`Walk`]) starts at a function with a place of the document in one parameter. Each
//! function it reaches with given values is one node of a [`Closure`]: its reads in those
//! values, and the calls it follows with the values they hand on. A call hands nothing on when it
//! is handed a `$ref` place (it resolves a reference, which names a place of its own), and
//! reaches no further at a function the walk ends at (`ends-at`), whose places it records. A call
//! of a function the walk is already inside, in one call cycle, is a recursive walk: the places
//! it hands on are recorded as places the walk goes on at.

use crate::guards::{fact_outcome, literal_fact};
use crate::{EffectSummary, FuncKey, GuardTest, InputGuard};
use heki_ast::Span;
use heki_env::WalkArgument;
use heki_ir::walk::{Answer, Budget, Closure, FnShape, Join, KeySet};
use heki_ir::{BinOpKind, FunctionId, Terminator, VarId};
use heki_ir::{BlockId, BuiltinKind, CompareOpKind, ConstLiteral, InstKind, IrFunction};
use heki_kb::{ArgFact, LiteralValue};
use rustc_hash::{FxHashMap, FxHashSet};
use serde::{Deserialize, Serialize};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fmt;

/// The most steps a place has: deeper places are not followed.
pub const MAX_DEPTH: usize = 16;

/// The most values one variable holds: past it the function's facts are open.
const MAX_VALUES: usize = 64;

/// How deep iterators and tuples nest in one value.
const MAX_NESTING: usize = 3;

/// Builtins that iterate their first argument, reading every item of it.
pub const ITERATING_BUILTINS: &[&str] = &[
    "builtins.len",
    "builtins.sum",
    "builtins.any",
    "builtins.all",
    "builtins.min",
    "builtins.max",
];

/// Builtins whose result holds the items of their first argument.
const ITEM_BUILTINS: &[&str] = &[
    "builtins.list",
    "builtins.tuple",
    "builtins.sorted",
    "builtins.reversed",
    "builtins.set",
    "builtins.frozenset",
    "builtins.iter",
];

/// Calls whose result is their first argument, or a copy of it.
const SAME_BUILTINS: &[&str] = &[
    "builtins.dict",
    "builtins.str",
    "copy.copy",
    "copy.deepcopy",
    "types.MappingProxyType",
];

/// Methods of a place that give it back (a copy, a string changed in case or space).
const SAME_METHODS: &[&str] = &[
    "copy",
    "lower",
    "upper",
    "strip",
    "casefold",
    "removeprefix",
    "removesuffix",
];

/// The methods of a dict or a list a walk reads a place with ([`SAME_METHODS`] besides).
const PLACE_METHODS: &[&str] = &["get", "pop", "setdefault", "items", "values", "keys"];

/// One step of a place: a key, or any key or item.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Step {
    Key(String),
    Any,
}

impl fmt::Display for Step {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Key(k) => f.write_str(k),
            Self::Any => f.write_str("*"),
        }
    }
}

/// A place as written in reports and configuration: its steps joined by `/`.
pub fn place_text(path: &[Step]) -> String {
    let steps: Vec<String> = path.iter().map(Step::to_string).collect();
    steps.join("/")
}

/// Where a value of a function comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Base {
    /// The root of the document a walk follows (never in a function's facts).
    Root,
    /// The parameter at this place of the function's parameters.
    Param(u8),
    /// The result of the function's call at this place of [`WalkFacts::calls`].
    Call(u32),
}

/// A value a walk follows.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Sym {
    /// A place: its base and the steps from there.
    Place(Base, Vec<Step>),
    /// An iterator, or a list or set, with the values of its items (`.items()`, `.values()`, a
    /// generator).
    Iter(Vec<Sym>),
    /// A tuple, with the values of each item (the pairs `.items()` gives).
    Tup(Vec<Vec<Sym>>),
    /// A constant, as tests of it are decided ([`crate::guards::fact_outcome`]).
    Const(Box<ArgFact>),
}

impl Sym {
    fn carries_place(&self) -> bool {
        match self {
            Self::Place(..) => true,
            Self::Iter(items) => items.iter().any(Self::carries_place),
            Self::Tup(items) => items.iter().flatten().any(Self::carries_place),
            Self::Const(_) => false,
        }
    }

    fn nesting(&self) -> usize {
        match self {
            Self::Place(..) | Self::Const(_) => 0,
            Self::Iter(items) => 1 + items.iter().map(Self::nesting).max().unwrap_or(0),
            Self::Tup(items) => 1 + items.iter().flatten().map(Self::nesting).max().unwrap_or(0),
        }
    }

    /// The place of the document root this value is, when it is one.
    fn root_place(&self) -> Option<&[Step]> {
        match self {
            Self::Place(Base::Root, path) => Some(path),
            _ => None,
        }
    }
}

/// `values` sorted, without repeats, and at most [`MAX_VALUES`] of them: `false` when some were
/// dropped.
fn normalized(values: &mut Vec<Sym>) -> bool {
    values.retain(|v| v.nesting() <= MAX_NESTING);
    values.sort();
    values.dedup();
    let whole = values.len() <= MAX_VALUES;
    values.truncate(MAX_VALUES);
    whole
}

/// A read of a place.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WalkRead {
    pub base: Base,
    pub path: Vec<Step>,
    pub span: Span,
    /// The tests of the parameters that hold where it reads ([`WalkFacts::guards`]).
    pub guards: u32,
}

/// A project call handing on a value that holds a place.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WalkCall {
    pub callee: FuncKey,
    /// What each parameter of the callee receives, by its place among the callee's parameters.
    pub args: Vec<(u8, Vec<Sym>)>,
    pub span: Span,
    /// The tests of the parameters that hold where it calls ([`WalkFacts::guards`]).
    pub guards: u32,
}

/// What a function reads of the documents its parameters hold (`walk-mirrors`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WalkFacts {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reads: Vec<WalkRead>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub calls: Vec<WalkCall>,
    /// What the function returns, or yields when it is a generator, in its own terms.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub returns: Vec<Sym>,
    /// [`Self::returns`] with the calls' results replaced by what the callees return, which
    /// names the function's parameters only (propagated, [`propagate`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub returned: Vec<Sym>,
    /// The function is a generator: a call of it gives an iterator of what it yields.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub generator: bool,
    /// The sets of tests of [`WalkRead::guards`] and [`WalkCall::guards`]; the first is empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub guards: Vec<Vec<InputGuard>>,
    /// The constants the parameters take when a call passes nothing for them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub defaults: Vec<(u8, ArgFact)>,
    /// A variable held more values than heki follows: what the function reads is not known.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub open: bool,
    /// The function's name in its `def`, where a report on the function as a whole goes.
    pub name: Span,
}

/// The facts of a function without any: it reads and calls nothing.
static NO_WALK_FACTS: WalkFacts = WalkFacts {
    reads: Vec::new(),
    calls: Vec::new(),
    returns: Vec::new(),
    returned: Vec::new(),
    generator: false,
    guards: Vec::new(),
    defaults: Vec::new(),
    open: false,
    name: Span { start: 0, end: 0 },
};

impl WalkFacts {
    pub(crate) fn without_locations(mut self) -> Self {
        for r in &mut self.reads {
            r.span = Span { start: 0, end: 0 };
        }
        for c in &mut self.calls {
            c.span = Span { start: 0, end: 0 };
        }
        self.name = Span { start: 0, end: 0 };
        self
    }

    fn guards_of(&self, index: u32) -> &[InputGuard] {
        (self.guards.get(index as usize)).map_or(&[], Vec::as_slice)
    }
}

/// A project call of the function being summarized: where, and each callee with the parameter
/// each argument binds.
pub(crate) struct LocalCall<'c> {
    pub at: (BlockId, usize),
    pub span: Span,
    pub candidates: &'c [(FuncKey, Vec<(u8, VarId)>)],
}

/// What the summary of a function knows that its walk facts read.
pub(crate) struct LocalInput<'f, 'c> {
    pub f: &'f IrFunction,
    pub shape: &'c FnShape<'f>,
    pub calls: &'c [LocalCall<'c>],
    /// The library function or builtin the call at a position calls.
    pub external: &'c dyn Fn((BlockId, usize)) -> Option<&'c str>,
    /// The tests of the function's inputs that hold on every path to a block.
    pub guards_at: &'c dyn Fn(BlockId) -> Vec<InputGuard>,
    /// The function a generator expression the function makes runs.
    pub child: &'c dyn Fn(FunctionId) -> FuncKey,
}

/// The walk facts of a function; `None` when it takes no parameter and reads no place, hands
/// none on, and returns none. A function with a parameter keeps them even when they are empty:
/// a mirror reading nothing is reported at its name.
pub(crate) fn local_facts(input: &LocalInput<'_, '_>) -> Option<Box<WalkFacts>> {
    let mut local = Local {
        input,
        values: FxHashMap::default(),
        facts: WalkFacts {
            guards: vec![Vec::new()],
            ..WalkFacts::default()
        },
        guard_sets: FxHashMap::default(),
        block_guards: FxHashMap::default(),
        reads: FxHashSet::default(),
        calls_at: input.calls.iter().map(|c| (c.at, c)).collect(),
        yields: Vec::new(),
    };
    let f = input.f;
    for (i, p) in f.params.iter().enumerate() {
        if p.is_vararg || p.is_kwarg {
            continue;
        }
        let Ok(i) = u8::try_from(i) else { break };
        local.hold(p.var, vec![Sym::Place(Base::Param(i), Vec::new())]);
        if let Some(fact) = p.default.as_ref().and_then(literal_fact) {
            local.facts.defaults.push((i, fact));
        }
    }
    // A generator expression receives the iterable it walks as `.0`.
    if f.passed_from.is_some()
        && let Some(v) = (f.var_names.iter()).position(|n| n.as_deref() == Some(".0"))
        && let Ok(v) = u32::try_from(v)
    {
        local.hold(VarId(v), vec![Sym::Place(Base::Param(0), Vec::new())]);
    }
    let last = f.qualname.rsplit('.').next().unwrap_or_default();
    let length = u32::try_from(last.len()).unwrap_or(0);
    local.facts.name = Span {
        start: f.undecorated.start,
        end: f.undecorated.start.saturating_add(length),
    };
    let mut returns = Vec::new();
    for &bb in input.shape.rpo() {
        let block = f.block(bb);
        for phi in &block.phis {
            let mut joined: Vec<Sym> = (phi.incoming.iter())
                .flat_map(|(_, v)| local.held(*v).iter().cloned())
                .collect();
            if !joined.is_empty() {
                local.facts.open |= !normalized(&mut joined);
                local.values.insert(phi.dst, joined);
            }
        }
        for (i, inst) in block.insts.iter().enumerate() {
            local.visit_inst(bb, i, &inst.kind, inst.span);
        }
        if let Terminator::Return(Some(v)) = block.terminator {
            returns.extend(local.held(v).iter().cloned());
        }
    }
    let Local {
        mut facts, yields, ..
    } = local;
    facts.generator = (f.blocks.iter().flat_map(|b| &b.insts))
        .any(|i| matches!(i.kind, InstKind::Yield { .. } | InstKind::YieldFrom { .. }));
    facts.returns = if facts.generator { yields } else { returns };
    facts.returns.retain(Sym::carries_place);
    facts.open |= !normalized(&mut facts.returns);
    let empty = f.params.is_empty()
        && facts.reads.is_empty()
        && facts.calls.is_empty()
        && facts.returns.is_empty();
    if facts.guards.len() == 1 {
        facts.guards.clear();
    }
    (!empty).then(|| Box::new(facts))
}

/// The state of [`local_facts`].
struct Local<'i, 'f, 'c> {
    input: &'i LocalInput<'f, 'c>,
    values: FxHashMap<VarId, Vec<Sym>>,
    facts: WalkFacts,
    guard_sets: FxHashMap<Vec<InputGuard>, u32>,
    block_guards: FxHashMap<BlockId, u32>,
    reads: FxHashSet<(Base, Vec<Step>, u32)>,
    calls_at: FxHashMap<(BlockId, usize), &'c LocalCall<'c>>,
    yields: Vec<Sym>,
}

impl Local<'_, '_, '_> {
    fn held(&self, v: VarId) -> &[Sym] {
        self.values.get(&v).map_or(&[], Vec::as_slice)
    }

    fn hold(&mut self, v: VarId, mut values: Vec<Sym>) {
        if values.is_empty() {
            return;
        }
        self.facts.open |= !normalized(&mut values);
        self.values.insert(v, values);
    }

    /// The tests of the parameters that hold in `bb` a constant can decide, as a set of
    /// [`WalkFacts::guards`].
    fn guard_set(&mut self, bb: BlockId) -> u32 {
        if let Some(&g) = self.block_guards.get(&bb) {
            return g;
        }
        let mut tests: Vec<InputGuard> = (self.input.guards_at)(bb)
            .into_iter()
            .filter(|g| {
                g.subject.attr.is_none()
                    && matches!(
                        g.test,
                        GuardTest::Truthy | GuardTest::IsNone | GuardTest::Equals(_)
                    )
            })
            .collect();
        tests.sort();
        tests.dedup();
        let g = match self.guard_sets.get(&tests) {
            Some(&g) => g,
            None if tests.is_empty() => 0,
            None => {
                let g = u32::try_from(self.facts.guards.len()).unwrap_or(u32::MAX);
                self.guard_sets.insert(tests.clone(), g);
                self.facts.guards.push(tests);
                g
            }
        };
        self.block_guards.insert(bb, g);
        g
    }

    fn note_read(&mut self, bb: BlockId, base: Base, path: &[Step], span: Span) {
        let guards = self.guard_set(bb);
        if self.reads.insert((base, path.to_vec(), guards)) {
            self.facts.reads.push(WalkRead {
                base,
                path: path.to_vec(),
                span,
                guards,
            });
        }
    }

    /// The values `step` from each of `values` gives, its reads recorded.
    fn stepped(&mut self, bb: BlockId, values: &[Sym], step: &Step, span: Span) -> Vec<Sym> {
        let mut out = Vec::new();
        for v in values {
            match (v, step) {
                (Sym::Place(base, path), _) if path.len() < MAX_DEPTH => {
                    let mut path = path.clone();
                    path.push(step.clone());
                    self.note_read(bb, *base, &path, span);
                    out.push(Sym::Place(*base, path));
                }
                (Sym::Iter(items), Step::Any) => out.extend(items.iter().cloned()),
                (Sym::Tup(items), Step::Any) => out.extend(items.iter().flatten().cloned()),
                _ => {}
            }
        }
        out
    }

    /// The keys a key value names ([`key_step`]), any key for a value heki does not know (a
    /// module's constant, a table's member). `None` for a `$ref` place: the place a reference
    /// names is not the document's.
    fn key_steps(&self, key: VarId) -> Option<Vec<Step>> {
        let reference = Step::Key("$ref".to_owned());
        let held = self.held(key);
        if (held.iter()).any(|v| matches!(v, Sym::Place(_, path) if path.contains(&reference))) {
            return None;
        }
        let mut keys: Vec<Step> = held.iter().map(key_step).collect();
        if keys.is_empty() {
            keys.push(Step::Any);
        }
        keys.sort();
        keys.dedup();
        Some(keys)
    }

    fn visit_inst(&mut self, bb: BlockId, i: usize, kind: &InstKind, span: Span) {
        match kind {
            InstKind::Const { dst, literal } => {
                if let Some(fact) = (matches!(
                    literal,
                    ConstLiteral::Str(_)
                        | ConstLiteral::Int(_)
                        | ConstLiteral::Bool(_)
                        | ConstLiteral::None
                ))
                .then(|| literal_fact(literal))
                .flatten()
                {
                    self.hold(*dst, vec![Sym::Const(Box::new(fact))]);
                }
            }
            InstKind::Copy { dst, src }
            | InstKind::Await { dst, value: src }
            | InstKind::MakeIter {
                dst, iterable: src, ..
            } => {
                let values = self.held(*src).to_vec();
                self.hold(*dst, values);
            }
            InstKind::IterNext { dst, iter, .. } => {
                let values = self.held(*iter).to_vec();
                let items = self.stepped(bb, &values, &Step::Any, span);
                self.hold(*dst, items);
            }
            InstKind::SubscriptLoad {
                dst,
                obj,
                index,
                key_const,
                is_slice,
                ..
            } => {
                let values = self.held(*obj).to_vec();
                if *is_slice {
                    let places = values.into_iter().filter(|v| matches!(v, Sym::Place(..)));
                    self.hold(*dst, places.collect());
                    return;
                }
                let out = match (key_const, self.input.shape.int_const(*index)) {
                    (Some(k), _) => self.stepped(bb, &values, &Step::Key(k.clone()), span),
                    (None, Some(n)) => self.indexed(bb, &values, n, span),
                    (None, None) => match self.key_steps(*index) {
                        Some(keys) => {
                            let mut out = Vec::new();
                            for k in &keys {
                                out.extend(self.stepped(bb, &values, k, span));
                            }
                            out
                        }
                        None => Vec::new(),
                    },
                };
                self.hold(*dst, out);
            }
            InstKind::Compare {
                op: CompareOpKind::In | CompareOpKind::NotIn,
                lhs,
                rhs,
                ..
            } => {
                if let Some(k) = self
                    .input
                    .shape
                    .str_const(*lhs)
                    .filter(|k| looks_like_key(k))
                {
                    let places: Vec<Sym> = (self.held(*rhs).iter())
                        .filter(|v| matches!(v, Sym::Place(..)))
                        .cloned()
                        .collect();
                    self.stepped(bb, &places, &Step::Key(k.to_owned()), span);
                }
            }
            InstKind::AllocBuiltin { dst, kind, elems } => {
                let items: Vec<Vec<Sym>> = elems.iter().map(|e| self.held(*e).to_vec()).collect();
                if !items.iter().flatten().any(Sym::carries_place) {
                    return;
                }
                // A list or a set display holds its items in any order (a comprehension's
                // accumulator, of any kind, starts without items).
                let value = match kind {
                    BuiltinKind::Tuple => Sym::Tup(items),
                    _ => Sym::Iter(items.concat()),
                };
                self.hold(*dst, vec![value]);
            }
            InstKind::BinOp {
                dst,
                op: BinOpKind::BitOr,
                lhs,
                rhs,
                ..
            } => {
                let places = (self.held(*lhs).iter().chain(self.held(*rhs)))
                    .filter(|v| matches!(v, Sym::Place(..)))
                    .cloned()
                    .collect();
                self.hold(*dst, places);
            }
            InstKind::Yield {
                value: Some(value), ..
            } => {
                let values = self.held(*value).to_vec();
                self.yields.extend(values);
            }
            InstKind::YieldFrom { value, .. } => {
                let values = self.held(*value).to_vec();
                let items = self.stepped(bb, &values, &Step::Any, span);
                self.yields.extend(items);
            }
            InstKind::MakeGenExpr {
                dst,
                func_id: Some(id),
                outer_iter,
                ..
            } => {
                let iterable = self.held(*outer_iter).to_vec();
                if iterable.iter().any(Sym::carries_place) {
                    let callee = (self.input.child)(*id);
                    let call = self.record_call(bb, callee, vec![(0, iterable)], span);
                    self.hold(*dst, vec![Sym::Place(Base::Call(call), Vec::new())]);
                }
            }
            InstKind::Call { dst, args, .. } | InstKind::MethodCall { dst, args, .. } => {
                // A place is a dict or a list: its methods are theirs, whatever project methods
                // of the same name the call may also reach.
                let on_place = match kind {
                    InstKind::MethodCall { recv, method, .. }
                        if PLACE_METHODS.contains(&method.as_str())
                            || SAME_METHODS.contains(&method.as_str()) =>
                    {
                        let places: Vec<Sym> = (self.held(*recv).iter())
                            .filter(|v| matches!(v, Sym::Place(..)))
                            .cloned()
                            .collect();
                        (!places.is_empty()).then_some((places, method.as_str()))
                    }
                    _ => None,
                };
                let out = match on_place {
                    Some((places, method)) => self.place_method(bb, &places, method, args, span),
                    None => match self.calls_at.get(&(bb, i)).copied() {
                        Some(c) => {
                            self.walk_project_call(bb, *dst, c);
                            return;
                        }
                        None => (self.input.external)((bb, i))
                            .map(|symbol| self.builtin_values(bb, symbol, args, span))
                            .unwrap_or_default(),
                    },
                };
                self.hold(*dst, out);
            }
            _ => {}
        }
    }

    /// `values[n]` with an integer constant `n`: an item of a tuple, an item of a list.
    fn indexed(&mut self, bb: BlockId, values: &[Sym], n: i64, span: Span) -> Vec<Sym> {
        let mut out = Vec::new();
        for v in values {
            match v {
                Sym::Tup(items) => {
                    let at = if n < 0 {
                        i64::try_from(items.len()).unwrap_or(0) + n
                    } else {
                        n
                    };
                    if let Some(item) = usize::try_from(at).ok().and_then(|at| items.get(at)) {
                        out.extend(item.iter().cloned());
                    }
                }
                _ => out.extend(self.stepped(bb, std::slice::from_ref(v), &Step::Any, span)),
            }
        }
        out
    }

    /// A method of [`PLACE_METHODS`] or [`SAME_METHODS`] called on `places`.
    fn place_method(
        &mut self,
        bb: BlockId,
        places: &[Sym],
        method: &str,
        args: &[VarId],
        span: Span,
    ) -> Vec<Sym> {
        match method {
            "get" | "pop" | "setdefault" => {
                let keys = args.first().and_then(|&key| self.key_steps(key));
                let mut out = Vec::new();
                for k in keys.unwrap_or_default() {
                    out.extend(self.stepped(bb, places, &k, span));
                }
                if let Some(&default) = args.get(1) {
                    let held = self.held(default).iter().filter(|v| v.carries_place());
                    out.extend(held.cloned().collect::<Vec<_>>());
                }
                out
            }
            "items" => {
                let items = self.stepped(bb, places, &Step::Any, span);
                items
                    .into_iter()
                    .map(|item| Sym::Iter(vec![Sym::Tup(vec![vec![item.clone()], vec![item]])]))
                    .collect()
            }
            "values" | "keys" => {
                let items = self.stepped(bb, places, &Step::Any, span);
                vec![Sym::Iter(items)]
            }
            _ => places.to_vec(),
        }
    }

    fn builtin_values(
        &mut self,
        bb: BlockId,
        symbol: &str,
        args: &[VarId],
        span: Span,
    ) -> Vec<Sym> {
        let held: Vec<Vec<Sym>> = args.iter().map(|a| self.held(*a).to_vec()).collect();
        let arg = |n: usize| held.get(n).cloned().unwrap_or_default();
        let first = arg(0);
        if ITERATING_BUILTINS.contains(&symbol) {
            let items = self.stepped(bb, &first, &Step::Any, span);
            return match symbol {
                "builtins.min" | "builtins.max" => items,
                _ => Vec::new(),
            };
        }
        if ITEM_BUILTINS.contains(&symbol) {
            let items = self.stepped(bb, &first, &Step::Any, span);
            return vec![Sym::Iter(items)];
        }
        match symbol {
            s if SAME_BUILTINS.contains(&s) => (first.into_iter())
                .filter(|v| matches!(v, Sym::Place(..)))
                .collect(),
            "typing.cast" => arg(1),
            "builtins.enumerate" => {
                let items = self.stepped(bb, &first, &Step::Any, span);
                vec![Sym::Iter(vec![Sym::Tup(vec![Vec::new(), items])])]
            }
            "builtins.zip" => {
                let mut columns = Vec::new();
                for n in 0..args.len() {
                    let values = arg(n);
                    columns.push(self.stepped(bb, &values, &Step::Any, span));
                }
                vec![Sym::Iter(vec![Sym::Tup(columns)])]
            }
            "builtins.next" => {
                let mut items = self.stepped(bb, &first, &Step::Any, span);
                items.extend(arg(1));
                items
            }
            "itertools.chain" => {
                let mut items = Vec::new();
                for n in 0..args.len() {
                    let values = arg(n);
                    items.extend(self.stepped(bb, &values, &Step::Any, span));
                }
                vec![Sym::Iter(items)]
            }
            _ => Vec::new(),
        }
    }

    /// A project call: one [`WalkCall`] for each callee when it hands on a place.
    fn walk_project_call(&mut self, bb: BlockId, dst: VarId, c: &LocalCall<'_>) {
        let mut results = Vec::new();
        for (callee, params) in c.candidates {
            let args: Vec<(u8, Vec<Sym>)> = (params.iter())
                .map(|(p, v)| (*p, self.held(*v).to_vec()))
                .filter(|(_, values)| !values.is_empty())
                .collect();
            if !args.iter().flat_map(|(_, v)| v).any(Sym::carries_place) {
                continue;
            }
            let call = self.record_call(bb, callee.clone(), args, c.span);
            results.push(Sym::Place(Base::Call(call), Vec::new()));
        }
        self.hold(dst, results);
    }

    fn record_call(
        &mut self,
        bb: BlockId,
        callee: FuncKey,
        args: Vec<(u8, Vec<Sym>)>,
        span: Span,
    ) -> u32 {
        let guards = self.guard_set(bb);
        let at = u32::try_from(self.facts.calls.len()).unwrap_or(u32::MAX);
        self.facts.calls.push(WalkCall {
            callee,
            args,
            span,
            guards,
        });
        at
    }
}

/// The key a value names: a string constant, else any key (a key the walk iterated, a number).
fn key_step(v: &Sym) -> Step {
    let literal = match v {
        Sym::Const(fact) => fact.literal.as_ref(),
        _ => None,
    };
    match literal {
        Some(LiteralValue::Str(s)) => Step::Key(s.clone()),
        _ => Step::Any,
    }
}

/// Whether a string a walk tests membership of names a key (`"paths" in doc`), not a reference
/// or a path (`"#/components"`, `"/pets"`).
fn looks_like_key(k: &str) -> bool {
    k.chars().any(char::is_alphanumeric) && !k.starts_with(['#', '/', '.'])
}

// ------------------------------------------------------------------------------- values

/// What the bases of a function's values hold: the values its parameters receive (`None`: each
/// parameter stands for itself, as in the function's own facts), and the results of its calls
/// known so far.
struct Bound<'b> {
    params: Option<&'b FxHashMap<u8, Vec<Sym>>>,
    results: &'b [Vec<Sym>],
}

impl Bound<'_> {
    /// The values `base` holds.
    fn base_values(&self, base: Base) -> Vec<Sym> {
        match (base, self.params) {
            (Base::Call(c), _) => (self.results.get(c as usize)).cloned().unwrap_or_default(),
            (Base::Param(p), Some(params)) => params.get(&p).cloned().unwrap_or_default(),
            // A parameter standing for itself, and the document's root.
            (base, _) => vec![Sym::Place(base, Vec::new())],
        }
    }

    /// The values the steps `path` from `base` give.
    fn place_values(&self, base: Base, path: &[Step]) -> Vec<Sym> {
        let mut values = self.base_values(base);
        for step in path {
            let mut next = Vec::new();
            for v in &values {
                match (v, step) {
                    (Sym::Place(b, p), _) if p.len() < MAX_DEPTH => {
                        let mut p = p.clone();
                        p.push(step.clone());
                        next.push(Sym::Place(*b, p));
                    }
                    (Sym::Iter(items), Step::Any) => next.extend(items.iter().cloned()),
                    (Sym::Tup(items), Step::Any) => next.extend(items.iter().flatten().cloned()),
                    _ => {}
                }
            }
            normalized(&mut next);
            values = next;
            if values.is_empty() {
                break;
            }
        }
        values
    }

    /// `values` in the terms of the bases' values.
    fn bound_values(&self, values: &[Sym]) -> Vec<Sym> {
        let mut out = Vec::new();
        for v in values {
            match v {
                Sym::Place(base, path) => out.extend(self.place_values(*base, path)),
                Sym::Iter(items) => out.push(Sym::Iter(self.bound_values(items))),
                Sym::Tup(items) => {
                    out.push(Sym::Tup(
                        items.iter().map(|i| self.bound_values(i)).collect(),
                    ));
                }
                Sym::Const(_) => out.push(v.clone()),
            }
        }
        normalized(&mut out);
        out
    }
}

/// Whether a call handed `args` resolves a reference: one of them is a `$ref` place.
fn resolves_reference(args: &[(u8, Vec<Sym>)]) -> bool {
    let reference = Step::Key("$ref".to_owned());
    (args.iter().flat_map(|(_, v)| v))
        .any(|v| matches!(v, Sym::Place(_, path) if path.contains(&reference)))
}

/// What a call of `callee` returns with `args`: what it returns, or an iterator of what it
/// yields.
fn call_result(callee: &WalkFacts, args: &[(u8, Vec<Sym>)]) -> Vec<Sym> {
    let mut params: FxHashMap<u8, Vec<Sym>> = args.iter().cloned().collect();
    for (p, fact) in &callee.defaults {
        params
            .entry(*p)
            .or_insert_with(|| vec![Sym::Const(Box::new(fact.clone()))]);
    }
    let bound = Bound {
        params: Some(&params),
        results: &[],
    };
    let values = bound.bound_values(&callee.returned);
    if callee.generator {
        vec![Sym::Iter(values)]
    } else {
        values
    }
}

/// [`WalkFacts::returned`] of the function `s`: its returns with each call result replaced by
/// what its callee returns, a callee in the function's own call cycle (`in_scc`) returning
/// nothing heki follows.
pub(crate) fn propagate<'i>(
    summary_of: &'i dyn Fn(&FuncKey) -> Option<&'i EffectSummary>,
    in_scc: &dyn Fn(&FuncKey) -> bool,
    facts: &mut WalkFacts,
) {
    let mut results: Vec<Vec<Sym>> = Vec::with_capacity(facts.calls.len());
    for call in &facts.calls {
        let bound = Bound {
            params: None,
            results: &results,
        };
        let args: Vec<(u8, Vec<Sym>)> = (call.args.iter())
            .map(|(p, v)| (*p, keep_params(bound.bound_values(v))))
            .collect();
        let callee = (!in_scc(&call.callee))
            .then(|| summary_of(&call.callee))
            .flatten()
            .and_then(|c| c.walks.as_deref());
        let result = match callee {
            Some(callee) if !resolves_reference(&args) => call_result(callee, &args),
            _ => Vec::new(),
        };
        results.push(result);
    }
    let bound = Bound {
        params: None,
        results: &results,
    };
    facts.returned = keep_params(bound.bound_values(&facts.returns));
}

/// `values` without the places of [`Base::Call`] bases that resolution left (a call of a
/// function without facts): they hold nothing heki follows.
fn keep_params(mut values: Vec<Sym>) -> Vec<Sym> {
    values.retain(|v| !matches!(v, Sym::Place(Base::Call(_), _)));
    values
}

// --------------------------------------------------------------------------------- walks

/// Where a walk reads a place: the function and the span of the read or call.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct WalkSite {
    pub func: FuncKey,
    pub span: Span,
}

/// What a walk reaches.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Walked {
    /// Each place it reads, with the first place reading it (by function, then position).
    pub reads: BTreeMap<Vec<Step>, WalkSite>,
    /// Each place it hands to a function it ends at, with the first call doing so.
    pub ends: BTreeMap<Vec<Step>, WalkSite>,
    /// Each place a recursive call of the walk goes on at, with the first such call and the
    /// function it calls again.
    pub recursive: BTreeMap<Vec<Step>, (WalkSite, FuncKey)>,
    /// The walk reaches a function whose facts are open, or ran past its budget: what it reads
    /// is not known.
    pub open: bool,
}

/// [`keep_site`] of each entry of `from`: whether `into` changed.
fn keep_first<V: Clone + Ord>(
    into: &mut BTreeMap<Vec<Step>, V>,
    from: &BTreeMap<Vec<Step>, V>,
) -> bool {
    let mut changed = false;
    for (place, site) in from {
        changed |= keep_site(into, place, site.clone());
    }
    changed
}

impl Join for Walked {
    fn join(&mut self, other: &Self) -> bool {
        let reads = keep_first(&mut self.reads, &other.reads);
        let ends = keep_first(&mut self.ends, &other.ends);
        let recursive = keep_first(&mut self.recursive, &other.recursive);
        let open = other.open && !self.open;
        self.open |= other.open;
        reads || ends || recursive || open
    }

    fn weight(&self) -> usize {
        1 + self.reads.len() + self.ends.len() + self.recursive.len()
    }
}

/// Where a walk starts: a function, the parameter holding the document, the place of the
/// document it holds, and constants other parameters hold.
pub struct WalkStart {
    pub func: FuncKey,
    pub document: u8,
    pub at: Vec<Step>,
    pub arguments: Vec<(u8, ArgFact)>,
}

/// One function of a walk, with the values it receives.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Node {
    func: u32,
    args: Vec<(u8, Vec<Sym>)>,
    /// The functions of its call cycle the walk is inside, sorted.
    entered: Vec<u32>,
}

/// Walks over the summaries of a project, sharing the functions' places in their call graph.
pub struct Walks<'i> {
    summary_of: &'i dyn Fn(&FuncKey) -> Option<&'i EffectSummary>,
    is_end: &'i dyn Fn(&FuncKey) -> bool,
    budget: Budget,
    funcs: RefCell<Vec<FuncKey>>,
    func_ids: RefCell<FxHashMap<FuncKey, u32>>,
    nodes: RefCell<Vec<Node>>,
    node_ids: RefCell<FxHashMap<Node, u32>>,
    next_of: RefCell<FxHashMap<u32, Vec<u32>>>,
    callees_of: RefCell<FxHashMap<u32, Vec<u32>>>,
    reach: Closure<u32, KeySet<u32>>,
    walked: Closure<u32, Walked>,
}

impl<'i> Walks<'i> {
    /// `units`: the size of the facts the walks may read (their reads and calls), which sets
    /// their budget ([`Budget::of_graph`]).
    pub fn new(
        summary_of: &'i dyn Fn(&FuncKey) -> Option<&'i EffectSummary>,
        is_end: &'i dyn Fn(&FuncKey) -> bool,
        units: usize,
    ) -> Self {
        Self {
            summary_of,
            is_end,
            budget: Budget::of_graph("heki_effect::walks::Walks", units),
            funcs: RefCell::default(),
            func_ids: RefCell::default(),
            nodes: RefCell::default(),
            node_ids: RefCell::default(),
            next_of: RefCell::default(),
            callees_of: RefCell::default(),
            reach: Closure::new(),
            walked: Closure::new(),
        }
    }

    /// The walk facts of the function `key`, none for a function without them.
    fn facts_of(&self, key: &FuncKey) -> &'i WalkFacts {
        ((self.summary_of)(key).and_then(|s| s.walks.as_deref())).unwrap_or(&NO_WALK_FACTS)
    }

    fn walk_facts(&self, func: u32) -> &'i WalkFacts {
        let key = self.funcs.borrow()[func as usize].clone();
        self.facts_of(&key)
    }

    fn func_number(&self, key: &FuncKey) -> u32 {
        if let Some(&id) = self.func_ids.borrow().get(key) {
            return id;
        }
        let mut funcs = self.funcs.borrow_mut();
        let id = u32::try_from(funcs.len()).unwrap_or(u32::MAX);
        funcs.push(key.clone());
        self.func_ids.borrow_mut().insert(key.clone(), id);
        id
    }

    fn node_number(&self, node: Node) -> u32 {
        if let Some(&id) = self.node_ids.borrow().get(&node) {
            return id;
        }
        let mut nodes = self.nodes.borrow_mut();
        let id = u32::try_from(nodes.len()).unwrap_or(u32::MAX);
        nodes.push(node.clone());
        self.node_ids.borrow_mut().insert(node, id);
        id
    }

    /// The functions `func` calls handing on a place.
    fn walk_callees(&self, func: u32) -> Vec<u32> {
        if let Some(c) = self.callees_of.borrow().get(&func) {
            return c.clone();
        }
        let mut callees: Vec<u32> = (self.walk_facts(func).calls.iter())
            .map(|c| self.func_number(&c.callee))
            .collect();
        callees.sort_unstable();
        callees.dedup();
        self.callees_of.borrow_mut().insert(func, callees.clone());
        callees
    }

    /// The functions `func` reaches through its calls, itself among them.
    fn reached_funcs(&self, func: u32) -> std::rc::Rc<KeySet<u32>> {
        let own = |f: u32| KeySet::from_iter([f]);
        let next = |f: u32, out: &mut Vec<u32>| out.extend(self.walk_callees(f));
        (self.reach.ask(&self.budget, func, own, next)).open_means(std::rc::Rc::default())
    }

    /// Whether `func` is in a call cycle: a function it calls reaches it.
    fn in_call_cycle(&self, func: u32) -> bool {
        (self.walk_callees(func).into_iter()).any(|c| self.reached_funcs(c).contains(&func))
    }

    /// What the walk from `start` reaches.
    pub fn walk_from(&self, start: &WalkStart) -> Walked {
        let func = self.func_number(&start.func);
        let mut args = vec![(
            start.document,
            vec![Sym::Place(Base::Root, start.at.clone())],
        )];
        for (p, fact) in &start.arguments {
            args.push((*p, vec![Sym::Const(Box::new(fact.clone()))]));
        }
        args.sort();
        let entered = if self.in_call_cycle(func) {
            vec![func]
        } else {
            Vec::new()
        };
        let root = self.node_number(Node {
            func,
            args,
            entered,
        });
        let answer = self.walk_node(root);
        let open = Walked {
            open: true,
            ..Walked::default()
        };
        (*answer.open_means(std::rc::Rc::new(open))).clone()
    }

    /// Whether the walk from some node of `func` reaches a function it ends at: a recursive
    /// call of it walks on.
    pub fn walks_to_an_end(&self, func: &FuncKey) -> bool {
        let id = self.func_ids.borrow().get(func).copied();
        let nodes: Vec<u32> = (self.nodes.borrow().iter().enumerate())
            .filter(|(_, n)| Some(n.func) == id)
            .filter_map(|(i, _)| u32::try_from(i).ok())
            .collect();
        nodes.into_iter().any(|n| {
            let answer = self.walk_node(n);
            !answer.open_means(std::rc::Rc::default()).ends.is_empty()
        })
    }

    /// What the walk from the node `n` reaches.
    fn walk_node(&self, n: u32) -> Answer<std::rc::Rc<Walked>> {
        self.walked.ask(
            &self.budget,
            n,
            |n| self.node_reads(n),
            |n, out| out.extend(self.next_of.borrow_mut().remove(&n).into_iter().flatten()),
        )
    }

    /// What the node `n` reads itself, its calls to follow kept for the closure.
    fn node_reads(&self, n: u32) -> Walked {
        let node = self.nodes.borrow()[n as usize].clone();
        let mut out = Walked::default();
        let facts = self.walk_facts(node.func);
        let key = self.funcs.borrow()[node.func as usize].clone();
        out.open = facts.open;
        let mut params: FxHashMap<u8, Vec<Sym>> = node.args.iter().cloned().collect();
        for (p, fact) in &facts.defaults {
            params
                .entry(*p)
                .or_insert_with(|| vec![Sym::Const(Box::new(fact.clone()))]);
        }
        let may_hold = |g: u32| holds(facts.guards_of(g), &params);
        let site = |span: Span| WalkSite {
            func: key.clone(),
            span,
        };
        let mut next = Vec::new();
        let mut results: Vec<Vec<Sym>> = Vec::with_capacity(facts.calls.len());
        for call in &facts.calls {
            let bound = Bound {
                params: Some(&params),
                results: &results,
            };
            let mut args: Vec<(u8, Vec<Sym>)> = (call.args.iter())
                .map(|(p, v)| (*p, bound.bound_values(v)))
                .filter(|(_, v)| !v.is_empty())
                .collect();
            args.sort();
            if !may_hold(call.guards) || resolves_reference(&args) {
                results.push(Vec::new());
                continue;
            }
            let places = || (args.iter().flat_map(|(_, v)| v)).filter_map(Sym::root_place);
            if (self.is_end)(&call.callee) {
                for place in places() {
                    keep_site(&mut out.ends, place, site(call.span));
                }
                results.push(Vec::new());
                continue;
            }
            results.push(call_result(self.facts_of(&call.callee), &args));
            if !args.iter().flat_map(|(_, v)| v).any(Sym::carries_place) {
                continue;
            }
            let callee = self.func_number(&call.callee);
            let entered = if self.reached_funcs(callee).contains(&node.func) {
                if node.entered.contains(&callee) {
                    for place in places() {
                        let at = (site(call.span), call.callee.clone());
                        keep_site(&mut out.recursive, place, at);
                    }
                    continue;
                }
                let mut entered = node.entered.clone();
                entered.push(callee);
                entered.sort_unstable();
                entered
            } else if self.in_call_cycle(callee) {
                vec![callee]
            } else {
                Vec::new()
            };
            next.push(self.node_number(Node {
                func: callee,
                args,
                entered,
            }));
        }
        let bound = Bound {
            params: Some(&params),
            results: &results,
        };
        for read in facts.reads.iter().filter(|r| may_hold(r.guards)) {
            for v in bound.place_values(read.base, &read.path) {
                if let Some(place) = v.root_place() {
                    keep_site(&mut out.reads, place, site(read.span));
                }
            }
        }
        self.next_of.borrow_mut().insert(n, next);
        out
    }
}

/// Keep `at` for `place` unless an earlier site is kept: whether `into` changed.
fn keep_site<V: Ord>(into: &mut BTreeMap<Vec<Step>, V>, place: &[Step], at: V) -> bool {
    match into.get_mut(place) {
        Some(kept) if *kept <= at => false,
        Some(kept) => {
            *kept = at;
            true
        }
        None => {
            into.insert(place.to_vec(), at);
            true
        }
    }
}

/// Whether the tests `guards` may all hold with the values `params` receive: a test fails only
/// where every value of its parameter is a constant failing it.
fn holds(guards: &[InputGuard], params: &FxHashMap<u8, Vec<Sym>>) -> bool {
    guards.iter().all(|g| {
        let Some(values) = params.get(&g.subject.param).filter(|v| !v.is_empty()) else {
            return true;
        };
        !values.iter().all(|v| {
            matches!(v, Sym::Const(fact) if fact_outcome(fact, &g.test, false) == Some(!g.holds))
        })
    })
}

/// The [`ArgFact`] of a constant of configuration: a string, an integer, a boolean, or a set
/// of them (a list), whose truth only is known.
pub fn argument_fact(value: &WalkArgument) -> ArgFact {
    let literal = match value {
        WalkArgument::Bool(b) => ConstLiteral::Bool(*b),
        WalkArgument::Int(n) => ConstLiteral::Int(*n),
        WalkArgument::Str(s) => ConstLiteral::Str(s.clone()),
        WalkArgument::Set(items) => {
            return ArgFact {
                class: Some("builtins.set".to_owned()),
                exact: true,
                truthy: Some(!items.is_empty()),
                ..ArgFact::default()
            };
        }
    };
    // A boolean, an integer, and a string always have one.
    literal_fact(&literal).unwrap_or_default()
}
