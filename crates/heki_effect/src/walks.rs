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
//! - **Filters**: the tests of a key or an item a branch makes when it decides whether the walk
//!   goes on with them ([`WalkFilter`]): a branch one of whose ways, entered from it alone,
//!   leads to a read, a call handing a place on, a yield, a return, the next turn of a loop, or
//!   a fill of a container with a place (`if path.startswith("x-"): continue`, a
//!   comprehension's condition). A branch one of whose ways only raises is validation, no
//!   filter. A test of a value's type (`isinstance`) only drops values that are no objects: it
//!   is no test of its own, and the other tests of its condition are. A function returning such
//!   a test ([`WalkFacts::returns_test`]) is compared by the tests it makes where a walk calls it
//!   as a predicate. A function that does nothing but return a call's result, or its negation
//!   (`return is_extension(key)`), is that call: [`Filter::made_by`] has both, so two walks that
//!   test the result of one call make the same filters whatever functions they call it through.
//!
//! Where a key is tested equal to a literal (`if key == "components":`, `case "components":`),
//! the code that runs only then reads the place of that key, not of any key.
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
use heki_ir::walk::{
    Answer, BitSet, Budget, Closure, Def, FnShape, Join, KeySet, Use, Visit, reach,
};
use heki_ir::{
    BinOpKind, FnIndex, FunctionId, FunctionKind, InPlaceChanges, ModuleConstants, Terminator,
};
use heki_ir::{BlockId, BuiltinKind, CompareOpKind, ConstLiteral, InstKind, IrFunction};
use heki_ir::{Inst, UnaryOpKind, VarId};
use heki_kb::{ArgFact, LiteralValue};
use rustc_hash::{FxHashMap, FxHashSet};
use serde::{Deserialize, Serialize};
use std::cell::{OnceCell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::rc::Rc;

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

/// Builtins whose result holds the items of their only argument, as a constant set does, and
/// whether the result is a list or a set, which code may change.
const SET_BUILTINS: &[(&str, bool)] = &[
    ("builtins.frozenset", false),
    ("builtins.set", true),
    ("builtins.tuple", false),
    ("builtins.list", true),
];

/// Builtins testing a value's type: no test of a key or an item, whatever condition holds them.
const TYPE_TESTS: &[&str] = &[
    "builtins.isinstance",
    "builtins.issubclass",
    "builtins.callable",
];

/// Methods of a container that keep a value in it.
const FILL_METHODS: &[&str] = &["append", "add", "extend", "insert", "appendleft", "update"];

/// The most tests one condition keeps.
const MAX_ATOMS: usize = 16;

/// A generator expression receives its iterable as parameter 0, and the parameters of the
/// function making it that it reads as the parameters from this one on.
const CAPTURED_FROM: u8 = 1;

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
    /// What each parameter of the callee receives, by its place among the callee's parameters:
    /// nothing for a value heki does not know. A parameter left out receives no argument.
    pub args: Vec<(u8, Vec<Sym>)>,
    pub span: Span,
    /// The tests of the parameters that hold where it calls ([`WalkFacts::guards`]).
    pub guards: u32,
}

/// A test of a key or an item, or of a place below one.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FilterTest {
    /// `key.startswith(...)`: the prefixes, sorted.
    Prefix(Vec<String>),
    /// `key.endswith(...)`: the suffixes, sorted.
    Suffix(Vec<String>),
    /// `key == "a"`, or `key in ("a", "b")` with a display of literals: the literals, sorted.
    OneOf(Vec<LiteralValue>),
    /// `key in NAME` with a module's constant: its fully qualified name. The module's facts
    /// hold its members ([`WalkFacts::constants`]).
    InConstant(String),
    /// `key in (LEGACY, 2)` with a display holding a value heki does not know as a literal, a
    /// display joining another (`BASE | {"x"}`), or a list or a set the function adds to (`add`,
    /// `extend`, `+=`): `start`, the literals of the display of literals it starts as (none for
    /// another set), and `all`, those with the literals the function adds on a path to the test
    /// (none when it may add another value). A home compares it by `start`, and a test of no
    /// members is no filter. A mirror holds `all`, and without them makes any test of membership.
    Grown {
        start: Vec<LiteralValue>,
        all: Option<Vec<LiteralValue>>,
    },
    /// A project function called with the key or the item, and the constants it is handed, by
    /// the place of their parameters.
    Call {
        callee: FuncKey,
        constants: Vec<(u8, ArgFact)>,
    },
}

impl FilterTest {
    /// A test of membership in a set no literal of which heki knows it starts with
    /// ([`FilterTest::Grown`]): no filter of a home.
    pub fn unknown_start(&self) -> bool {
        matches!(self, FilterTest::Grown { start, .. } if start.is_empty())
    }
}

/// A test of a place where a branch decides whether the walk goes on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WalkFilter {
    pub base: Base,
    pub path: Vec<Step>,
    pub test: FilterTest,
    /// The test in the source.
    pub span: Span,
    /// The tests of the parameters that hold where it tests ([`WalkFacts::guards`]).
    pub guards: u32,
    /// The call of a [`FilterTest::Call`], by its place in [`WalkFacts::calls`]. Of a test the
    /// function returns ([`WalkFacts::returns_test`]), only where the function does nothing but
    /// return the call's result or its negation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub call: Option<u32>,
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
    /// The tests of places at the branches deciding whether the walk goes on.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub filters: Vec<WalkFilter>,
    /// The function returns a test of its parameters (`return not key.startswith("x-")`): the
    /// tests it makes, none for a test of a value's type.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub returns_test: Option<Vec<WalkFilter>>,
    /// A module's constants bound to a display of literals (a set, a tuple, a list, or
    /// `frozenset` of one), with their members, sorted: in the facts of the module's body.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub constants: Vec<(String, Vec<LiteralValue>)>,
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
    filters: Vec::new(),
    returns_test: None,
    constants: Vec::new(),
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
        let tests = self.returns_test.iter_mut().flatten();
        (self.filters.iter_mut().chain(tests)).for_each(|t| t.span = Span { start: 0, end: 0 });
        self.name = Span { start: 0, end: 0 };
        self
    }

    /// The function may do more than return the result of one call ([`WalkFilter::call`]).
    pub(crate) fn forget_returned_call(&mut self) {
        (self.returns_test.iter_mut().flatten()).for_each(|t| t.call = None);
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
    /// The receiver the callees bind to their first parameter, which `candidates` leaves out.
    pub recv: Option<VarId>,
    /// For each of `candidates`, the parameters the call may hand a value `candidates` does not
    /// show: one `*` or `**` unpacks, or one a partial object holds.
    pub unread: Vec<Vec<u8>>,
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
    /// The fully qualified name of the module global the function reads by a name.
    pub global: &'c dyn Fn(&str) -> String,
    /// Whether the module body binds the global of a name once, to a display
    /// ([`heki_ir::ModuleConstants`]).
    pub fixed_global: &'c dyn Fn(&str) -> bool,
    /// The module's displays bound once, which the facts of what the function changes read.
    pub constants: &'c ModuleConstants,
    /// The parameter of the function making this generator expression that the closure cell of
    /// a name holds.
    pub captured: &'c dyn Fn(&str) -> Option<u8>,
    /// The parameters of the function that a generator expression it makes reads.
    pub captures_of: &'c dyn Fn(FunctionId) -> Vec<u8>,
    /// A decorator may return another function than this one.
    pub may_be_replaced: bool,
}

/// The tests a condition is made of. A test of a value's type is a condition of no tests: it
/// only drops values that are no objects.
#[derive(Debug, Clone, Default)]
struct Cond {
    atoms: Vec<Atom>,
}

impl Cond {
    fn join(&mut self, other: &Self) {
        let room = MAX_ATOMS.saturating_sub(self.atoms.len());
        self.atoms.extend(other.atoms.iter().take(room).cloned());
    }
}

/// Where an instruction is: its block and its index there.
type At = (BlockId, usize);

/// The members of a display a value holds ([`FilterTest::Grown`]), made at `made`: the literals
/// of the display of literals it starts as (none for another display), and the changes in place
/// that add to it, each with where it is and the literal it adds (none for another value). None
/// when heki does not know every change.
#[derive(Debug, Clone)]
struct Members {
    start: Vec<LiteralValue>,
    added: Option<Vec<(At, Option<LiteralValue>)>>,
    made: At,
}

impl Members {
    /// A display holding a value heki does not know as a literal, or joining another.
    fn unknown(made: At) -> Self {
        Self {
            start: Vec::new(),
            added: None,
            made,
        }
    }

    /// The members with the literals of the changes `added` keeps, sorted: none when one adds
    /// another value.
    fn with_added(&self, mut keep: impl FnMut(At) -> bool) -> Option<Vec<LiteralValue>> {
        let mut all: Vec<LiteralValue> = self.start.clone();
        for (at, literal) in self.added.as_ref()? {
            if keep(*at) {
                all.push(literal.clone()?);
            }
        }
        all.sort();
        all.dedup();
        Some(all)
    }
}

/// One test of a condition.
#[derive(Debug, Clone)]
struct Atom {
    /// The places tested.
    tested: Vec<Sym>,
    test: FilterTest,
    span: Span,
    call: Option<u32>,
    /// The block making it.
    at: BlockId,
}

/// A key tested equal to a literal on every way to a block: the places from `base` along
/// `path`, whose last step is any key, are the places of `key` there.
#[derive(Debug, Clone)]
struct Keyed {
    base: Base,
    path: Vec<Step>,
    key: String,
}

/// The base and the steps of a place.
fn place_of(v: &Sym) -> Option<(Base, &[Step])> {
    match v {
        Sym::Place(base, path) => Some((*base, path)),
        _ => None,
    }
}

/// `v` with the keys `keyed` names in place of any key.
fn keyed_sym(v: Sym, keyed: &[Keyed]) -> Sym {
    match v {
        Sym::Place(base, mut path) => {
            for k in keyed.iter().filter(|k| k.base == base) {
                if path.starts_with(&k.path) {
                    path[k.path.len() - 1] = Step::Key(k.key.clone());
                }
            }
            Sym::Place(base, path)
        }
        Sym::Iter(items) => Sym::Iter(items.into_iter().map(|v| keyed_sym(v, keyed)).collect()),
        Sym::Tup(items) => Sym::Tup(
            (items.into_iter())
                .map(|item| item.into_iter().map(|v| keyed_sym(v, keyed)).collect())
                .collect(),
        ),
        constant => constant,
    }
}

/// The places among the arguments `args` at the deepest any key: the key or the item a
/// predicate tests, not the document it also takes.
fn deepest_places(args: &[(u8, Vec<Sym>)]) -> Vec<Sym> {
    let depth = |path: &[Step]| path.iter().rposition(|s| *s == Step::Any);
    let places: Vec<(Base, &[Step])> = (args.iter().flat_map(|(_, v)| v))
        .filter_map(place_of)
        .collect();
    let deepest = places.iter().map(|(_, path)| depth(path)).max().flatten();
    (places.into_iter())
        .filter(|(_, path)| depth(path) == deepest)
        .map(|(base, path)| Sym::Place(base, path.to_vec()))
        .collect()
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
        conds: FxHashMap::default(),
        sets: FxHashMap::default(),
        changes: OnceCell::new(),
        after: RefCell::default(),
        budget: OnceCell::new(),
        sites: FxHashSet::default(),
        keyed: FxHashMap::default(),
        at: BlockId(0),
        returned_conds: Vec::new(),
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
        local.enter(bb);
        let block = f.block(bb);
        for phi in &block.phis {
            let mut joined: Vec<Sym> = (phi.incoming.iter())
                .flat_map(|(_, v)| local.held(*v).iter().cloned())
                .collect();
            if !joined.is_empty() {
                local.facts.open |= !normalized(&mut joined);
                local.values.insert(phi.dst, joined);
            }
            local.join_conds(phi.dst, phi.incoming.iter().map(|(_, v)| *v));
        }
        for (i, inst) in block.insts.iter().enumerate() {
            local.visit_inst(bb, i, &inst.kind, inst.span);
        }
        if let Terminator::Return(Some(v)) = block.terminator {
            let values = local.specialized(local.held(v).to_vec());
            if values.iter().any(Sym::carries_place) {
                local.sites.insert(bb);
            }
            returns.extend(values);
            local.returned_conds.extend(local.conds.get(&v).cloned());
        }
    }
    local.note_filters();
    let returned_conds = std::mem::take(&mut local.returned_conds);
    let call = local.returned_call();
    let returns_test = returned_test(&returned_conds, call, |bb| local.guard_set(bb));
    let Local {
        mut facts,
        yields,
        sets,
        ..
    } = local;
    facts.generator = (f.blocks.iter().flat_map(|b| &b.insts))
        .any(|i| matches!(i.kind, InstKind::Yield { .. } | InstKind::YieldFrom { .. }));
    facts.returns = if facts.generator { yields } else { returns };
    facts.returns.retain(Sym::carries_place);
    facts.open |= !normalized(&mut facts.returns);
    facts.returns_test = returns_test;
    if f.is_module_body {
        facts.constants = module_constants(input, &sets);
    }
    let empty = f.params.is_empty()
        && facts.reads.is_empty()
        && facts.calls.is_empty()
        && facts.returns.is_empty()
        && facts.constants.is_empty();
    if facts.guards.len() == 1 {
        facts.guards.clear();
    }
    (!empty).then(|| Box::new(facts))
}

/// The fact of a constant a value holds: a string, an integer, a boolean or `None`.
fn const_fact(literal: &ConstLiteral) -> Option<ArgFact> {
    let held = matches!(
        literal,
        ConstLiteral::Str(_) | ConstLiteral::Int(_) | ConstLiteral::Bool(_) | ConstLiteral::None
    );
    held.then(|| literal_fact(literal)).flatten()
}

/// [`WalkFacts::returns_test`] of a function returning the conditions `conds`, each test with the
/// guards of the block making it and with `call`, the one call the function is. A test of a set
/// no literal of which heki knows it starts with is left out (as no filter of a home), and a
/// condition of only such tests too: a function returning one is compared by its name.
fn returned_test(
    conds: &[Cond],
    call: Option<u32>,
    mut guards: impl FnMut(BlockId) -> u32,
) -> Option<Vec<WalkFilter>> {
    let mut joined: Option<Cond> = None;
    for c in conds {
        let atoms: Vec<Atom> = (c.atoms.iter())
            .filter(|a| !a.test.unknown_start())
            .cloned()
            .collect();
        if atoms.len() < c.atoms.len() && atoms.is_empty() {
            continue;
        }
        joined
            .get_or_insert_with(Cond::default)
            .join(&Cond { atoms });
    }
    let joined = joined?;
    let mut filters = Vec::new();
    for a in &joined.atoms {
        let guards = guards(a.at);
        let places = (a.tested.iter().filter_map(place_of))
            .filter(|(base, _)| matches!(base, Base::Param(_)));
        filters.extend(places.map(|(base, path)| WalkFilter {
            base,
            path: path.to_vec(),
            test: a.test.clone(),
            span: a.span,
            guards,
            call,
        }));
    }
    Some(filters)
}

/// [`WalkFacts::constants`] of a module's body, whose displays are `sets`: the literals each
/// starts with.
fn module_constants(
    input: &LocalInput<'_, '_>,
    sets: &FxHashMap<VarId, Members>,
) -> Vec<(String, Vec<LiteralValue>)> {
    let mut out: Vec<(String, Vec<LiteralValue>)> = (input.f.blocks.iter())
        .flat_map(|b| &b.insts)
        .filter_map(|inst| match &inst.kind {
            InstKind::StoreGlobal { name, value } if (input.fixed_global)(name) => {
                let start = &sets.get(value)?.start;
                (!start.is_empty()).then(|| (name.clone(), start.clone()))
            }
            _ => None,
        })
        .collect();
    out.sort();
    out.dedup_by(|a, b| a.0 == b.0);
    out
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
    /// The tests each condition is made of.
    conds: FxHashMap<VarId, Cond>,
    /// The members of the displays values hold ([`Members`]).
    sets: FxHashMap<VarId, Members>,
    /// The changes in place the function makes ([`FnIndex::changes_in_place`]), read once a
    /// list or a set of literals is met: none past its budget.
    changes: OnceCell<Option<InPlaceChanges<'c>>>,
    /// The blocks a path leaves each block for without passing another block
    /// ([`Self::may_reach`]), as a test asks.
    after: RefCell<FxHashMap<(BlockId, BlockId), Option<BitSet>>>,
    /// The budget of the walks over the blocks after an addition and over the values holding a
    /// set, made once one is asked: past it, every addition may reach a test.
    budget: OnceCell<Budget>,
    /// The blocks where the function reads a place, hands one on, yields or returns one, or keeps
    /// one in a container: what a filter's branch decides.
    sites: FxHashSet<BlockId>,
    /// The keys tested equal to a literal on every way to each block, where there are any.
    keyed: FxHashMap<BlockId, Rc<Vec<Keyed>>>,
    /// The block being read.
    at: BlockId,
    /// The conditions the function returns.
    returned_conds: Vec<Cond>,
}

impl<'c> Local<'_, '_, 'c> {
    fn held(&self, v: VarId) -> &[Sym] {
        self.values.get(&v).map_or(&[], Vec::as_slice)
    }

    fn hold(&mut self, v: VarId, values: Vec<Sym>) {
        if values.is_empty() {
            return;
        }
        let mut values = self.specialized(values);
        self.facts.open |= !normalized(&mut values);
        self.values.insert(v, values);
    }

    /// Start reading the block `bb`: the keys tested equal to a literal on every way to it,
    /// those of its nearest dominator and of the branch only leading to it.
    fn enter(&mut self, bb: BlockId) {
        self.at = bb;
        let shape = self.input.shape;
        let inherited = (shape.dominators().strict_dominator(bb))
            .and_then(|d| self.keyed.get(&d))
            .cloned();
        let branch = self
            .only_way_in(bb)
            .map(|from| &shape.f.block(from).terminator);
        let fixed = match branch {
            Some(Terminator::Branch { cond, then_bb, .. }) => self.keyed_by(*cond, *then_bb == bb),
            _ => Vec::new(),
        };
        let keyed = match inherited {
            Some(k) if fixed.is_empty() => k,
            k => Rc::new(
                k.iter()
                    .flat_map(|k| k.iter().cloned())
                    .chain(fixed)
                    .collect(),
            ),
        };
        if !keyed.is_empty() {
            self.keyed.insert(bb, keyed);
        }
    }

    /// The block whose branch alone leads to `bb`: its one predecessor a run can reach.
    fn only_way_in(&self, bb: BlockId) -> Option<BlockId> {
        let shape = self.input.shape;
        let mut preds = shape.preds(bb).iter().filter(|p| shape.reachable(**p));
        match (preds.next(), preds.next()) {
            (Some(p), None) => Some(*p),
            _ => None,
        }
    }

    /// The keys a branch on `cond` fixes where it is true (`holds`) or false: a key compared
    /// with `==` (where it holds) or `!=` (where it fails) to a string literal.
    fn keyed_by(&self, cond: VarId, holds: bool) -> Vec<Keyed> {
        let Some(InstKind::Compare { op, lhs, rhs, .. }) =
            self.input.shape.inst(cond).map(|i| &i.kind)
        else {
            return Vec::new();
        };
        let equal = match op {
            CompareOpKind::Eq => holds,
            CompareOpKind::NotEq => !holds,
            _ => false,
        };
        let shape = self.input.shape;
        let (key, tested) = match (shape.str_const(*lhs), shape.str_const(*rhs)) {
            (None, Some(k)) => (k, *lhs),
            (Some(k), None) => (k, *rhs),
            _ => return Vec::new(),
        };
        (self.held(tested).iter().filter_map(place_of))
            .filter(|(_, path)| equal && path.last() == Some(&Step::Any))
            .map(|(base, path)| Keyed {
                base,
                path: path.to_vec(),
                key: key.to_owned(),
            })
            .collect()
    }

    /// `values` with the keys tested equal to a literal where the block being read runs.
    fn specialized(&self, values: Vec<Sym>) -> Vec<Sym> {
        match self.keyed.get(&self.at) {
            Some(keyed) => values.into_iter().map(|v| keyed_sym(v, keyed)).collect(),
            None => values,
        }
    }

    /// The condition a phi joins: the tests of its inputs (`a and b`, `a or b`).
    fn join_conds(&mut self, dst: VarId, inputs: impl Iterator<Item = VarId>) {
        let mut joined: Option<Cond> = None;
        for v in inputs {
            if let Some(c) = self.conds.get(&v) {
                joined.get_or_insert_with(Cond::default).join(c);
            }
        }
        if let Some(c) = joined {
            self.conds.insert(dst, c);
        }
    }

    /// The test `dst` makes of the places `tested` holds.
    fn atom(&mut self, dst: VarId, tested: VarId, test: FilterTest, span: Span) {
        let tested: Vec<Sym> = (self.held(tested).iter())
            .filter(|v| matches!(v, Sym::Place(..)))
            .cloned()
            .collect();
        if !tested.is_empty() {
            let atom = Atom {
                tested: self.specialized(tested),
                test,
                span,
                call: None,
                at: self.at,
            };
            self.conds.insert(dst, Cond { atoms: vec![atom] });
        }
    }

    /// The literal a value holds: a constant, or a float literal (`2.5`, `-1.5`), which only a
    /// test of a key or an item reads (a float handed to a call decides nothing). A float holding
    /// an integer is that integer, as Python's `==` compares them (`2.0 == 2`). A unary plus
    /// keeps the literal (`+1`).
    fn literal(&self, v: VarId) -> Option<LiteralValue> {
        // Every float below 2**63 that holds an integer converts to it exactly.
        const INTEGERS: f64 = 9_223_372_036_854_775_808.0;
        let shape = self.input.shape;
        let (sign, number) = match shape.inst(shape.copy_root(v)).map(|i| &i.kind) {
            Some(InstKind::UnaryOp {
                op: UnaryOpKind::USub,
                operand,
                ..
            }) => (-1.0, *operand),
            Some(InstKind::UnaryOp {
                op: UnaryOpKind::UAdd,
                operand,
                ..
            }) => (1.0, *operand),
            _ => (1.0, v),
        };
        if sign > 0.0
            && let [Sym::Const(fact)] = self.held(number)
        {
            return fact.literal.clone();
        }
        let text = match &shape.inst(shape.copy_root(number))?.kind {
            InstKind::Const {
                literal: ConstLiteral::Float(text),
                ..
            } => text,
            // A constant the walk has not reached yet: an item a later change adds to a list.
            InstKind::Const { literal, .. } if sign > 0.0 => return const_fact(literal)?.literal,
            _ => return None,
        };
        let f = sign * text.parse::<f64>().ok()?;
        let int = (f.fract() == 0.0 && f.abs() < INTEGERS).then_some(LiteralValue::Int(f as i64));
        Some(int.unwrap_or(LiteralValue::Float(f)))
    }

    /// The items of the constant set `v` holds where the test `at` is: a display, with the
    /// literals the function adds to it before, or a module's constant (`METHODS`,
    /// `spec.METHODS`).
    fn members(&self, v: VarId, at: At) -> Option<FilterTest> {
        if let Some(members) = self.set_of(v) {
            let all = members.with_added(|added| self.may_reach(added, at, members.made));
            return Some(match all {
                Some(all) if all == members.start => FilterTest::OneOf(all),
                all => FilterTest::Grown {
                    start: members.start.clone(),
                    all,
                },
            });
        }
        let shape = self.input.shape;
        let global = |v: VarId| match &shape.inst(shape.copy_root(v))?.kind {
            InstKind::LoadGlobal { name, .. } => Some((self.input.global)(name)),
            _ => None,
        };
        match &shape.inst(shape.copy_root(v))?.kind {
            InstKind::AttrLoad { obj, attr, .. } => {
                Some(FilterTest::InConstant(format!("{}.{attr}", global(*obj)?)))
            }
            _ => global(v).map(FilterTest::InConstant),
        }
    }

    /// The members of the display `v` holds ([`Local::sets`]).
    fn set_of(&self, v: VarId) -> Option<&Members> {
        let root = self.input.shape.copy_root(v);
        self.sets.get(&v).or_else(|| self.sets.get(&root))
    }

    /// Keep `members` as those of the display `dst` holds, with the literals the function adds
    /// to it when it is a list or a set (`changeable`).
    fn hold_set(&mut self, dst: VarId, mut members: Members, changeable: bool) {
        if changeable && let Some(added) = &mut members.added {
            match self.added(dst) {
                Some(more) => added.extend(more),
                None => members.added = None,
            }
        }
        self.sets.insert(dst, members);
    }

    /// The members of a copy made at `at` of the display `members` describe (`frozenset(s)`):
    /// the changes made to the display before the copy is made.
    fn copied(&self, members: &Members, at: At) -> Members {
        let added = (members.added.as_ref()).map(|added| {
            (added.iter())
                .filter(|(added, _)| self.may_reach(*added, at, members.made))
                .map(|(_, literal)| (at, literal.clone()))
                .collect()
        });
        Members {
            start: members.start.clone(),
            added,
            made: at,
        }
    }

    /// Whether a path leads from the instruction at `from` to the one at `to` without making
    /// the object again at `made` (a display made in a loop is a new one each time round).
    fn may_reach(&self, (from_bb, i): At, (to_bb, j): At, (made_bb, _): At) -> bool {
        let shape = self.input.shape;
        if from_bb == to_bb && i < j {
            return true;
        }
        let mut after = self.after.borrow_mut();
        let after = after.entry((from_bb, made_bb)).or_insert_with(|| {
            let mut seen = BitSet::new();
            let walked = reach(
                self.budget(),
                shape.succs(from_bb),
                |b, next| next.extend(shape.succs(b)),
                |b| {
                    if b == made_bb {
                        return Visit::<()>::Prune;
                    }
                    seen.insert(b.0 as usize);
                    Visit::Expand
                },
            );
            walked.map(|_| Some(seen)).open_means(None)
        });
        after
            .as_ref()
            .is_none_or(|after| after.contains(to_bb.0 as usize))
    }

    /// The budget of [`Self::may_reach`] and [`Self::changes_to`].
    fn budget(&self) -> &Budget {
        (self.budget).get_or_init(|| Budget::of_function("heki_effect::walks::Local", self.input.f))
    }

    /// The changes in place the function makes to the object `v` holds, through any value
    /// holding it, that add to it, each with where it is and the literal it adds: `add`,
    /// `append`, `insert`, and `extend`, `update`, `+=` or `|=` with displays of literals (none
    /// for another value). A change that adds no item, such as `remove`, adds none. None past the
    /// budget of the changes, and for an item store.
    fn added(&self, v: VarId) -> Option<Vec<(At, Option<LiteralValue>)>> {
        let mut added = Vec::new();
        for inst in self.changes_to(v)? {
            let literals = self.added_by(inst);
            // An item store (`s[0] = x`) defines no value: another value it may add.
            let def = (inst.kind.dst()).map_or(Def::None, |dst| self.input.shape.def(dst));
            let Def::Inst(bb, i) = def else {
                return None;
            };
            let at = (bb, i as usize);
            match literals {
                Some(literals) => added.extend(literals.into_iter().map(|l| (at, Some(l)))),
                None => added.push((at, None)),
            }
        }
        Some(added)
    }

    /// The changes in place the function makes to the object `v` holds, through any value
    /// holding it: none past the budget of the changes.
    fn changes_to(&self, v: VarId) -> Option<Vec<&'c Inst>> {
        let input = self.input;
        let changes = (self.changes).get_or_init(|| {
            let changes = FnIndex::new(input.f, input.constants).changes_in_place();
            changes.map(Some).open_means(None)
        });
        let changes = changes.as_ref()?;
        let mut out = Vec::new();
        let walked = reach(
            self.budget(),
            [v],
            |v, next| next.extend(changes.aliased_by.get(&v).into_iter().flatten()),
            |v| {
                out.extend(changes.by_receiver.get(&v).into_iter().flatten());
                Visit::<()>::Expand
            },
        );
        walked.map(|_| Some(out)).open_means(None)
    }

    /// The item the change in place `inst` adds by itself (`add`, `append`, `insert`).
    fn single_item(inst: &Inst) -> Option<VarId> {
        match &inst.kind {
            InstKind::MethodCall { method, args, .. } => match (method.as_str(), &args[..]) {
                ("add" | "append" | "appendleft", [item]) | ("insert", [_, item]) => Some(*item),
                _ => None,
            },
            _ => None,
        }
    }

    /// The literals the change in place `inst` adds, none when it may add another value.
    fn added_by(&self, inst: &Inst) -> Option<Vec<LiteralValue>> {
        if let Some(item) = Self::single_item(inst) {
            return Some(vec![self.literal(item)?]);
        }
        match &inst.kind {
            InstKind::MethodCall { method, args, .. } => match (method.as_str(), &args[..]) {
                ("extend", [items]) => self.display_literals(*items),
                ("update", items) => (items.iter())
                    .map(|items| self.display_literals(*items))
                    .collect::<Option<Vec<_>>>()
                    .map(|literals| literals.concat()),
                _ => None,
            },
            InstKind::BinOp { op, rhs, .. } => match op {
                BinOpKind::Add | BinOpKind::BitOr | BinOpKind::BitXor => {
                    self.display_literals(*rhs)
                }
                // `-=`, `&=` and `*=` keep or drop items.
                _ => Some(Vec::new()),
            },
            _ => None,
        }
    }

    /// The members of `lhs op rhs` defining `dst` at `at` when an operand is a display: those of
    /// both for `+`, `|` and `^` (`supported += [3]`, `BASE | {"x"}`), those of the left one but
    /// the literals the right display starts with for `-` (`{1, 2, 3} - {3}`), those of either
    /// for `&` (both when both are known), and those of the list for `*`. The home compares no
    /// members of it.
    fn note_joined_set(&mut self, (dst, at): (VarId, At), op: BinOpKind, lhs: VarId, rhs: VarId) {
        let (l, r) = (self.set_of(lhs), self.set_of(rhs));
        let with = |m: Option<&Members>| {
            let m = m?;
            m.with_added(|added| self.may_reach(added, at, m.made))
        };
        let all = match op {
            _ if l.is_none() && r.is_none() => return,
            BinOpKind::Add | BinOpKind::BitOr | BinOpKind::BitXor => {
                with(l).zip(with(r)).map(|(l, r)| [l, r].concat())
            }
            BinOpKind::Sub => with(l).map(|mut all| {
                let gone = r.map_or(&[][..], |r| &r.start[..]);
                all.retain(|m| !gone.contains(m));
                all
            }),
            BinOpKind::BitAnd => match (with(l), with(r)) {
                (Some(mut all), Some(r)) => {
                    all.retain(|m| r.contains(m));
                    Some(all)
                }
                (l, r) => l.or(r),
            },
            BinOpKind::Mult => with(l.or(r)),
            // `"%s-%s" % (a, b)` makes a string.
            _ => return,
        };
        let added = all.map(|all| all.into_iter().map(|l| (at, Some(l))).collect());
        let members = Members {
            start: Vec::new(),
            added,
            made: at,
        };
        self.hold_set(dst, members, true);
    }

    /// The literals of the display of literals `v` holds, with the literals the function adds to
    /// it one at a time (`positive.append(2)`), wherever: none when it changes it otherwise.
    fn display_literals(&self, v: VarId) -> Option<Vec<LiteralValue>> {
        let shape = self.input.shape;
        let root = shape.copy_root(v);
        let InstKind::AllocBuiltin {
            kind: BuiltinKind::Tuple | BuiltinKind::List | BuiltinKind::Set,
            elems,
            ..
        } = &shape.inst(root)?.kind
        else {
            return None;
        };
        let mut literals = self.literals_of(elems)?;
        for inst in self.changes_to(root)? {
            literals.push(self.literal(Self::single_item(inst)?)?);
        }
        literals.sort();
        literals.dedup();
        Some(literals)
    }

    /// The literals of a display of the items `elems`, sorted: none when one is a value heki
    /// does not know as a literal.
    fn literals_of(&self, elems: &[VarId]) -> Option<Vec<LiteralValue>> {
        let mut literals = (elems.iter())
            .map(|e| self.literal(*e))
            .collect::<Option<Vec<_>>>()?;
        literals.sort();
        literals.dedup();
        Some(literals)
    }

    /// The texts of a string, or of a tuple of strings (`startswith(("x-", "X-"))`).
    fn texts(&self, v: VarId) -> Option<Vec<String>> {
        let shape = self.input.shape;
        if let Some(text) = shape.str_const(v) {
            return Some(vec![text.to_owned()]);
        }
        match &shape.inst(v)?.kind {
            InstKind::AllocBuiltin {
                kind: BuiltinKind::Tuple,
                elems,
                ..
            } => (elems.iter())
                .map(|e| shape.str_const(*e).map(str::to_owned))
                .collect(),
            _ => None,
        }
    }

    /// What a method call adds to the tests: `startswith` and `endswith` of a place. A fill of a
    /// container with a place is a site.
    fn note_method_call(
        &mut self,
        bb: BlockId,
        (dst, recv): (VarId, VarId),
        (method, synthesized): (&str, bool),
        args: &[VarId],
        span: Span,
    ) {
        // A comprehension keeps each element it reaches, whatever it is.
        let keeps = |v: &VarId| self.held(*v).iter().any(Sym::carries_place);
        if synthesized || FILL_METHODS.contains(&method) && args.iter().any(keeps) {
            self.sites.insert(bb);
        }
        let test: fn(Vec<String>) -> FilterTest = match method {
            "startswith" => FilterTest::Prefix,
            "endswith" => FilterTest::Suffix,
            _ => return,
        };
        if let Some(mut texts) = args.first().and_then(|a| self.texts(*a)) {
            texts.sort();
            self.atom(dst, recv, test(texts), span);
        }
    }

    /// The call whose result, or its negation, is all the function returns: the one call of a
    /// body without branches that does nothing else, of one function, handing on parameters as
    /// they are and literals.
    fn returned_call(&self) -> Option<u32> {
        let f = self.input.f;
        let [bb] = *self.input.shape.rpo() else {
            return None;
        };
        let block = f.block(bb);
        let Terminator::Return(Some(returned)) = block.terminator else {
            return None;
        };
        if f.kind != FunctionKind::Sync || self.input.may_be_replaced {
            return None;
        }
        let mut calls = 0;
        for (i, inst) in block.insts.iter().enumerate() {
            match &inst.kind {
                InstKind::Const { .. }
                | InstKind::Copy { .. }
                | InstKind::LoadGlobal { .. }
                | InstKind::LoadDeref { .. }
                | InstKind::LoadName { .. }
                | InstKind::AttrLoad { .. }
                | InstKind::UnaryOp {
                    op: UnaryOpKind::Not,
                    ..
                } => {}
                InstKind::Call {
                    kwargs, star_from, ..
                }
                | InstKind::MethodCall {
                    kwargs, star_from, ..
                } => {
                    calls += 1;
                    let call = self.calls_at.get(&(bb, i))?;
                    let [(_, params)] = call.candidates else {
                        return None;
                    };
                    let as_is = |v: VarId| match self.held(v) {
                        [Sym::Place(Base::Param(_), path)] => path.is_empty(),
                        [Sym::Const(_)] => true,
                        _ => false,
                    };
                    let spread = star_from.is_some() || kwargs.iter().any(|(k, _)| k.is_none());
                    if spread || !params.iter().all(|(_, v)| as_is(*v)) {
                        return None;
                    }
                }
                _ => return None,
            }
        }
        match self.conds.get(&returned)?.atoms.as_slice() {
            [atom] if calls == 1 => atom.call,
            _ => None,
        }
    }

    /// What a call of the library function `symbol` adds: a test of a value's type is a
    /// condition of no tests, and `frozenset` of a display holds its members.
    fn note_library_call(&mut self, symbol: &str, (dst, at): (VarId, At), args: &[VarId]) {
        if TYPE_TESTS.contains(&symbol) {
            self.conds.insert(dst, Cond::default());
        } else if let Some(&(_, changeable)) = SET_BUILTINS.iter().find(|(s, _)| *s == symbol)
            && let [arg] = args
            && let Some(members) = self.set_of(*arg)
        {
            let members = self.copied(members, at);
            self.hold_set(dst, members, changeable);
        }
    }

    /// The filters of the function: the tests of places at the branches that decide whether
    /// the walk goes on ([`WalkFacts::filters`]).
    fn note_filters(&mut self) {
        let shape = self.input.shape;
        let f = shape.f;
        let below = self.sites_below();
        let raises = |b: BlockId| matches!(f.block(b).terminator, Terminator::Raise(_));
        let mut seen: FxHashSet<(Base, Vec<Step>, FilterTest, u32)> = FxHashSet::default();
        for &bb in shape.rpo() {
            let Terminator::Branch {
                cond,
                then_bb,
                else_bb,
            } = f.block(bb).terminator
            else {
                continue;
            };
            let Some(c) = self.conds.get(&cond).filter(|c| !c.atoms.is_empty()) else {
                continue;
            };
            // An operand of `and` or `or` is tested with the others where their phi is.
            let operand = (shape.readers(cond).iter()).any(|u| matches!(u, Use::Phi(..)));
            let decides = |s: BlockId| below[s.0 as usize] && self.only_way_in(s) == Some(bb);
            if operand
                || raises(then_bb)
                || raises(else_bb)
                || !(decides(then_bb) || decides(else_bb))
            {
                continue;
            }
            let atoms = c.atoms.clone();
            let guards = self.guard_set(bb);
            for atom in atoms {
                for (base, path) in atom.tested.iter().filter_map(place_of) {
                    if seen.insert((base, path.to_vec(), atom.test.clone(), guards)) {
                        self.facts.filters.push(WalkFilter {
                            base,
                            path: path.to_vec(),
                            test: atom.test.clone(),
                            span: atom.span,
                            guards,
                            call: atom.call,
                        });
                    }
                }
            }
        }
    }

    /// By block, whether it or a block it dominates is one of [`Self::sites`], returns, or goes
    /// back to the head of a loop: the blocks in the order of the dominator tree's numbers, last
    /// first, each telling its dominator.
    fn sites_below(&self) -> Vec<bool> {
        let shape = self.input.shape;
        let dom = shape.dominators();
        let mut order: Vec<(u32, BlockId)> = (shape.f.blocks.iter())
            .filter_map(|b| Some((dom.number(b.id)?, b.id)))
            .collect();
        order.sort_unstable_by(|a, b| b.cmp(a));
        let mut below = vec![false; shape.f.blocks.len()];
        for (_, b) in order {
            let exits = matches!(shape.f.block(b).terminator, Terminator::Return(_))
                || shape.succs(b).any(|s| dom.dominates(s, b));
            below[b.0 as usize] |= exits || self.sites.contains(&b);
            if below[b.0 as usize]
                && let Some(d) = dom.strict_dominator(b)
            {
                below[d.0 as usize] = true;
            }
        }
        below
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
        self.sites.insert(bb);
        let place = self.specialized(vec![Sym::Place(base, path.to_vec())]);
        for (base, path) in place.iter().filter_map(place_of) {
            if self.reads.insert((base, path.to_vec(), guards)) {
                self.facts.reads.push(WalkRead {
                    base,
                    path: path.to_vec(),
                    span,
                    guards,
                });
            }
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
                if let Some(fact) = const_fact(literal) {
                    self.hold(*dst, vec![Sym::Const(Box::new(fact))]);
                }
            }
            InstKind::Copy { dst, src }
            | InstKind::Await { dst, value: src }
            | InstKind::MakeIter {
                dst, iterable: src, ..
            }
            | InstKind::UnaryOp {
                dst,
                op: UnaryOpKind::Not,
                operand: src,
            } => {
                let values = self.held(*src).to_vec();
                // `not` of a place is a boolean, which holds no place.
                if !matches!(kind, InstKind::UnaryOp { .. }) {
                    self.hold(*dst, values);
                }
                self.join_conds(*dst, std::iter::once(*src));
            }
            InstKind::LoadDeref { dst, name } => {
                if let Some(p) = (self.input.captured)(name) {
                    let place = Sym::Place(Base::Param(CAPTURED_FROM + p), Vec::new());
                    self.hold(*dst, vec![place]);
                }
            }
            InstKind::SubscriptStore { index, value, .. } => {
                let keeps = |v: &VarId| self.held(*v).iter().any(Sym::carries_place);
                if keeps(index) || keeps(value) {
                    self.sites.insert(bb);
                }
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
                dst,
                op: CompareOpKind::In | CompareOpKind::NotIn,
                lhs,
                rhs,
            } => {
                // A reference is a string: `in` finds a part of it, no key.
                let reference = Step::Key("$ref".to_owned());
                let places: Vec<Sym> = (self.held(*rhs).iter())
                    .filter(|v| matches!(v, Sym::Place(_, path) if path.last() != Some(&reference)))
                    .cloned()
                    .collect();
                let keys = match self.input.shape.str_const(*lhs) {
                    Some(k) => looks_like_key(k).then(|| vec![Step::Key(k.to_owned())]),
                    None => self.key_steps(*lhs),
                };
                for k in keys.iter().flatten() {
                    self.stepped(bb, &places, k, span);
                }
                // A test of a value holding no place is no filter: its members are not read.
                let tested = (self.held(*lhs).iter()).any(|v| matches!(v, Sym::Place(..)));
                if tested && let Some(members) = self.members(*rhs, (bb, i)) {
                    self.atom(*dst, *lhs, members, span);
                }
            }
            InstKind::Compare {
                dst,
                op: CompareOpKind::Eq | CompareOpKind::NotEq,
                lhs,
                rhs,
            } => {
                let (tested, literal) = match (self.literal(*lhs), self.literal(*rhs)) {
                    (None, Some(l)) => (*lhs, l),
                    (Some(l), None) => (*rhs, l),
                    _ => return,
                };
                self.atom(*dst, tested, FilterTest::OneOf(vec![literal]), span);
            }
            InstKind::AllocBuiltin { dst, kind, elems } => {
                let set = [BuiltinKind::Tuple, BuiltinKind::List, BuiltinKind::Set].contains(kind);
                // An empty display is a container the function fills, no set it tests against.
                if set && !elems.is_empty() {
                    let made = (bb, i);
                    let members = match self.literals_of(elems) {
                        Some(start) => Members {
                            start,
                            added: Some(Vec::new()),
                            made,
                        },
                        None => Members::unknown(made),
                    };
                    self.hold_set(*dst, members, *kind != BuiltinKind::Tuple);
                }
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
                dst, op, lhs, rhs, ..
            } => {
                self.note_joined_set((*dst, (bb, i)), *op, *lhs, *rhs);
                if *op != BinOpKind::BitOr {
                    return;
                }
                let places = (self.held(*lhs).iter().chain(self.held(*rhs)))
                    .filter(|v| matches!(v, Sym::Place(..)))
                    .cloned()
                    .collect();
                self.hold(*dst, places);
            }
            InstKind::Yield {
                value: Some(value), ..
            } => {
                let values = self.specialized(self.held(*value).to_vec());
                self.yield_values(bb, values);
            }
            InstKind::YieldFrom { value, .. } => {
                let values = self.held(*value).to_vec();
                let items = self.stepped(bb, &values, &Step::Any, span);
                let items = self.specialized(items);
                self.yield_values(bb, items);
            }
            InstKind::MakeGenExpr {
                dst,
                func_id: Some(id),
                outer_iter,
                ..
            } => {
                // The parameters of this function it reads through closure cells besides.
                let captured = ((self.input.captures_of)(*id).into_iter()).map(|p| {
                    (
                        CAPTURED_FROM + p,
                        vec![Sym::Place(Base::Param(p), Vec::new())],
                    )
                });
                let mut args: Vec<(u8, Vec<Sym>)> = Vec::new();
                args.push((0, self.held(*outer_iter).to_vec()));
                args.extend(captured);
                args.retain(|(_, values)| !values.is_empty());
                if args.iter().flat_map(|(_, v)| v).any(Sym::carries_place) {
                    let callee = (self.input.child)(*id);
                    let call = self.record_call(bb, callee, args, span);
                    self.hold(*dst, vec![Sym::Place(Base::Call(call), Vec::new())]);
                }
            }
            InstKind::Call { dst, args, .. } | InstKind::MethodCall { dst, args, .. } => {
                // A place is a dict or a list: its methods are theirs, whatever project methods
                // of the same name the call may also reach.
                let on_place = match kind {
                    InstKind::MethodCall {
                        recv,
                        method,
                        synthesized,
                        ..
                    } => {
                        let call = (method.as_str(), *synthesized);
                        self.note_method_call(bb, (*dst, *recv), call, args, span);
                        let places: Vec<Sym> = (self.held(*recv).iter())
                            .filter(|v| matches!(v, Sym::Place(..)))
                            .cloned()
                            .collect();
                        let of_place = PLACE_METHODS.contains(&method.as_str())
                            || SAME_METHODS.contains(&method.as_str());
                        (of_place && !places.is_empty()).then_some((places, method.as_str()))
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
                        None => match (self.input.external)((bb, i)) {
                            Some(symbol) => {
                                self.note_library_call(symbol, (*dst, (bb, i)), args);
                                self.builtin_values(bb, symbol, args, span)
                            }
                            None => Vec::new(),
                        },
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

    /// Whether `v` holds the object whose method the function is.
    fn is_own_object(&self, v: VarId) -> bool {
        let f = self.input.f;
        let own = [Sym::Place(Base::Param(0), Vec::new())];
        f.owner_class_qualname.is_some()
            && !f.has_decorator(&["staticmethod"], heki_ast::Branches::Any)
            && *self.held(v) == own
    }

    /// A project call: one [`WalkCall`] for each callee when it hands on a place.
    fn walk_project_call(&mut self, bb: BlockId, dst: VarId, c: &LocalCall<'_>) {
        let mut results = Vec::new();
        let mut atoms = Vec::new();
        for ((callee, params), unread) in c.candidates.iter().zip(&c.unread) {
            let mut args: Vec<(u8, Vec<Sym>)> = (params.iter())
                .map(|(p, v)| (*p, self.held(*v).to_vec()))
                .chain(unread.iter().map(|p| (*p, Vec::new())))
                .collect();
            if !args.iter().flat_map(|(_, v)| v).any(Sym::carries_place) {
                continue;
            }
            let tested = deepest_places(&args);
            let constants: Vec<(u8, ArgFact)> = (args.iter())
                .filter_map(|(p, values)| match values.as_slice() {
                    [Sym::Const(fact)] => Some((*p, (**fact).clone())),
                    _ => None,
                })
                .collect();
            if let Some(recv) = c.recv.filter(|v| self.is_own_object(*v)) {
                args.push((0, self.held(recv).to_vec()));
            }
            let call = self.record_call(bb, callee.clone(), args, c.span);
            results.push(Sym::Place(Base::Call(call), Vec::new()));
            // The call may test the key or the item it is handed, as a predicate.
            let test = FilterTest::Call {
                callee: callee.clone(),
                constants,
            };
            atoms.push(Atom {
                tested,
                test,
                span: c.span,
                call: Some(call),
                at: bb,
            });
        }
        if !atoms.is_empty() {
            self.conds.insert(dst, Cond { atoms });
        }
        self.hold(dst, results);
    }

    /// Yield `values`: the walk goes on with an item, whatever it yields.
    fn yield_values(&mut self, bb: BlockId, values: Vec<Sym>) {
        self.sites.insert(bb);
        self.yields.extend(values);
    }

    fn record_call(
        &mut self,
        bb: BlockId,
        callee: FuncKey,
        args: Vec<(u8, Vec<Sym>)>,
        span: Span,
    ) -> u32 {
        let guards = self.guard_set(bb);
        self.sites.insert(bb);
        let args = (args.into_iter())
            .map(|(p, values)| (p, self.specialized(values)))
            .collect();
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
/// or a path (`"#/components"`, `"/pets"`): `"/v1/" in path` and `"/api" in server["url"]` test a
/// part of a string as often as `"/pets" in paths` tests a key.
fn looks_like_key(k: &str) -> bool {
    k.chars().any(char::is_alphanumeric) && !k.starts_with(['#', '/', '.'])
}

// ------------------------------------------------------------------------------- values

/// What the bases of a function's values hold: the values its parameters receive (`None`: each
/// parameter stands for itself, as in the function's own facts), and the results of its calls
/// known so far.
#[derive(Clone, Copy)]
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
pub struct Walked<'i> {
    /// Each place it reads, with the first place reading it (by function, then position).
    pub reads: BTreeMap<Vec<Step>, WalkSite>,
    /// Each place it hands to a function it ends at, with the first call doing so.
    pub ends: BTreeMap<Vec<Step>, WalkSite>,
    /// Each place a recursive call of the walk goes on at, with the first such call and the
    /// function it calls again.
    pub recursive: BTreeMap<Vec<Step>, (WalkSite, FuncKey)>,
    /// Each test of a place where the walk decides whether it goes on with a key or an item,
    /// with the first site making it. A predicate's call stands for the tests the predicate
    /// makes, and drops out when it tests a value's type.
    pub filters: BTreeMap<PlacedTest<'i>, Filter<'i>>,
    /// The tests it makes besides through functions that only return another one's result: no
    /// filters of a home, which is compared by the calls it makes ([`Filter::made_by`]).
    pub also: BTreeMap<PlacedTest<'i>, WalkSite>,
    /// The calls whose results it tests that make none of [`Self::filters`].
    tested: BTreeSet<SameCalls<'i>>,
    /// The walk reaches a function whose facts are open, or ran past its budget: what it reads
    /// is not known.
    pub open: bool,
}

impl<'i> Walked<'i> {
    /// The calls whose results it tests, and the calls each of them only returns the result of.
    pub fn tested_calls(&self) -> impl Iterator<Item = &TestedCall<'i>> {
        let filters = self.filters.values().flat_map(|f| &f.made_by);
        filters.chain(&self.tested).flat_map(|same| same.iter())
    }
}

/// A test and the place it tests.
pub type PlacedTest<'i> = (Vec<Step>, &'i FilterTest);

/// A call and, in order, the calls it only returns the result of.
type SameCalls<'i> = Rc<Vec<TestedCall<'i>>>;

/// Where a walk makes a filter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Filter<'i> {
    pub at: WalkSite,
    /// The calls it comes from where the walk tests their results, sorted: none of a call that
    /// may run several functions.
    made_by: Vec<SameCalls<'i>>,
}

impl<'i> Filter<'i> {
    /// Whether a walk testing the results of the calls `tested` makes the filter: each call it
    /// comes from is one of them, or only returns the result of one.
    pub fn is_made_by(&self, tested: &BTreeSet<&TestedCall<'i>>) -> bool {
        let made = |same: &SameCalls<'i>| same.iter().any(|c| tested.contains(c));
        !self.made_by.is_empty() && self.made_by.iter().all(made)
    }
}

/// [`keep_site`] of a filter, with the calls of each.
fn keep_filter<'i>(
    into: &mut BTreeMap<PlacedTest<'i>, Filter<'i>>,
    key: PlacedTest<'i>,
    filter: Filter<'i>,
) -> bool {
    let Some(kept) = into.get_mut(&key) else {
        into.insert(key, filter);
        return true;
    };
    let mut changed = false;
    if filter.at < kept.at {
        kept.at = filter.at;
        changed = true;
    }
    for same in filter.made_by {
        if let Err(at) = kept.made_by.binary_search(&same) {
            kept.made_by.insert(at, same);
            changed = true;
        }
    }
    changed
}

/// A call whose result a walk tests: the function, and what its parameters receive.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct TestedCall<'i> {
    pub func: &'i FuncKey,
    /// The places and the constants the parameters receive, among them the constant default of a
    /// parameter receiving no argument. None for a parameter receiving a value heki does not
    /// know.
    args: Vec<(u8, Vec<Sym>)>,
    /// The first parameter receives the object whose method tests the result: its class.
    receiver: Option<Rc<str>>,
}

impl TestedCall<'_> {
    /// Whether heki knows what the parameter `param` receives.
    pub fn knows(&self, param: usize) -> bool {
        let known = |(p, v): &(u8, Vec<Sym>)| usize::from(*p) == param && !v.is_empty();
        (param == 0 && self.receiver.is_some()) || self.args.iter().any(known)
    }

    /// Whether a parameter receives a value heki does not know.
    pub fn is_open(&self) -> bool {
        self.args.iter().any(|(_, v)| v.is_empty())
    }
}

/// [`keep_site`] of each entry of `from`: whether `into` changed.
fn keep_first<K: Clone + Ord, V: Clone + Ord>(
    into: &mut BTreeMap<K, V>,
    from: &BTreeMap<K, V>,
) -> bool {
    let mut changed = false;
    for (key, site) in from {
        changed |= keep_site(into, key.clone(), site.clone());
    }
    changed
}

impl Join for Walked<'_> {
    fn join(&mut self, other: &Self) -> bool {
        let reads = keep_first(&mut self.reads, &other.reads);
        let ends = keep_first(&mut self.ends, &other.ends);
        let recursive = keep_first(&mut self.recursive, &other.recursive);
        let also = keep_first(&mut self.also, &other.also);
        let mut tests = false;
        for (key, filter) in &other.filters {
            tests |= keep_filter(&mut self.filters, key.clone(), filter.clone());
        }
        for same in &other.tested {
            tests |= self.tested.insert(Rc::clone(same));
        }
        let open = other.open && !self.open;
        self.open |= other.open;
        reads || ends || recursive || also || tests || open
    }

    fn weight(&self) -> usize {
        let tests = self.filters.len() + self.also.len() + self.tested.len();
        1 + self.reads.len() + self.ends.len() + self.recursive.len() + tests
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
    binds_receiver: &'i dyn Fn(&FuncKey) -> bool,
    budget: Budget,
    funcs: RefCell<Vec<FuncKey>>,
    func_ids: RefCell<FxHashMap<FuncKey, u32>>,
    nodes: RefCell<Vec<Node>>,
    node_ids: RefCell<FxHashMap<Node, u32>>,
    next_of: RefCell<FxHashMap<u32, Vec<u32>>>,
    callees_of: RefCell<FxHashMap<u32, Vec<u32>>>,
    reach: Closure<u32, KeySet<u32>>,
    walked: Closure<u32, Walked<'i>>,
}

impl<'i> Walks<'i> {
    /// `units`: the size of the facts the walks may read (their reads and calls), which sets
    /// their budget ([`Budget::of_graph`]). `binds_receiver`: the function is a method whose first
    /// parameter receives its object.
    pub fn new(
        summary_of: &'i dyn Fn(&FuncKey) -> Option<&'i EffectSummary>,
        is_end: &'i dyn Fn(&FuncKey) -> bool,
        binds_receiver: &'i dyn Fn(&FuncKey) -> bool,
        units: usize,
    ) -> Self {
        Self {
            summary_of,
            is_end,
            binds_receiver,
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
    pub fn walk_from(&self, start: &WalkStart) -> Walked<'i> {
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
    fn walk_node(&self, n: u32) -> Answer<std::rc::Rc<Walked<'i>>> {
        self.walked.ask(
            &self.budget,
            n,
            |n| self.node_reads(n),
            |n, out| out.extend(self.next_of.borrow_mut().remove(&n).into_iter().flatten()),
        )
    }

    /// What the node `n` reads itself, its calls to follow kept for the closure.
    fn node_reads(&self, n: u32) -> Walked<'i> {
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
        // The calls testing a key or an item, with the arguments they receive.
        let tests: FxHashSet<u32> = facts.filters.iter().filter_map(|f| f.call).collect();
        let mut predicates: FxHashMap<u32, Predicate<'i>> = FxHashMap::default();
        for (call_at, call) in (0u32..).zip(&facts.calls) {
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
                    keep_site(&mut out.ends, place.to_vec(), site(call.span));
                }
                results.push(Vec::new());
                continue;
            }
            results.push(call_result(self.facts_of(&call.callee), &args));
            if tests.contains(&call_at) {
                let callee = self.facts_of(&call.callee);
                let bound_args = args.iter().cloned().collect();
                predicates.insert(call_at, (&call.callee, callee, bound_args));
            }
            if !args.iter().flat_map(|(_, v)| v).any(Sym::carries_place) {
                continue;
            }
            let callee = self.func_number(&call.callee);
            let entered = if self.reached_funcs(callee).contains(&node.func) {
                if node.entered.contains(&callee) {
                    for place in places() {
                        let at = (site(call.span), call.callee.clone());
                        keep_site(&mut out.recursive, place.to_vec(), at);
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
                    keep_site(&mut out.reads, place.to_vec(), site(read.span));
                }
            }
        }
        // Whether the call site of `c` runs one function: its candidates are recorded in a row.
        let runs_one = |c: usize| {
            let span = facts.calls[c].span;
            (facts.calls[c.saturating_sub(1)..].iter().take(3))
                .filter(|o| o.span == span)
                .count()
                == 1
        };
        let receiver: Option<Rc<str>> = (key.qualname.rsplit_once('.'))
            .filter(|_| !predicates.is_empty() && (self.binds_receiver)(&key))
            .map(|(class, _)| format!("{}.{class}", key.module).into());
        for filter in facts.filters.iter().filter(|f| may_hold(f.guards)) {
            let tested: Vec<Vec<Step>> = (bound.place_values(filter.base, &filter.path).iter())
                .filter_map(|v| v.root_place().map(<[Step]>::to_vec))
                .collect();
            let predicate = filter.call.and_then(|c| Some((c, predicates.get(&c)?)));
            let Some((call, (func, callee, args))) = predicate else {
                for place in tested {
                    let made = Filter {
                        at: site(filter.span),
                        made_by: Vec::new(),
                    };
                    keep_filter(&mut out.filters, (place, &filter.test), made);
                }
                continue;
            };
            let same = Rc::new(if runs_one(call as usize) {
                self.same_calls(&facts.calls[call as usize], bound, receiver.clone())
            } else {
                Vec::new()
            });
            if let [_, .., last] = same.as_slice() {
                for (test, at) in self.literal_tests(last) {
                    keep_site(&mut out.also, test, at);
                }
            }
            // A predicate stands for the tests it makes of what it is handed: those it returns,
            // or those deciding its own walk, which come with it.
            let tests = match callee.returns_test.as_deref() {
                Some(tests) => handed_tests(func, tests, args),
                None if (handed_tests(func, &callee.filters, args).iter())
                    .any(|((place, _), _)| tested.contains(place)) =>
                {
                    Vec::new()
                }
                None => {
                    let at = site(filter.span);
                    (tested.into_iter())
                        .map(|place| ((place, &filter.test), at.clone()))
                        .collect()
                }
            };
            if tests.is_empty() {
                out.tested.insert(same);
                continue;
            }
            for (test, at) in tests {
                let made_by = vec![Rc::clone(&same)];
                keep_filter(&mut out.filters, test, Filter { at, made_by });
            }
        }
        self.next_of.borrow_mut().insert(n, next);
        out
    }

    /// The call `call` of a function whose values are `bound` and whose own object is one of
    /// `receiver`, and while a function does nothing but return the result of another call, that
    /// call: each gives the same result or its negation.
    fn same_calls(
        &self,
        call: &'i WalkCall,
        bound: Bound<'_>,
        receiver: Option<Rc<str>>,
    ) -> Vec<TestedCall<'i>> {
        let mut seen: FxHashSet<&FuncKey> = FxHashSet::default();
        let mut same = Vec::new();
        let mut next = Some(self.tested_call(call, bound, receiver));
        while let Some(call) = next.take() {
            if !self.budget.take(1) || !seen.insert(call.func) {
                break;
            }
            let facts = self.facts_of(call.func);
            let returned = facts.returns_test.iter().flatten().find_map(|t| t.call);
            if let Some(returned) = returned {
                let params = call.args.iter().cloned().collect();
                let bound = Bound {
                    params: Some(&params),
                    results: &[],
                };
                let receiver = call.receiver.clone();
                next = Some(self.tested_call(&facts.calls[returned as usize], bound, receiver))
                    .filter(|c| !(self.is_end)(c.func) && !resolves_reference(&c.args));
            }
            same.push(call);
        }
        same
    }

    /// `call` with the values its arguments have in the function making it.
    fn tested_call(
        &self,
        call: &'i WalkCall,
        bound: Bound<'_>,
        receiver: Option<Rc<str>>,
    ) -> TestedCall<'i> {
        let own = [Sym::Place(Base::Param(0), Vec::new())];
        let (mut args, mut of) = (Vec::with_capacity(call.args.len()), None);
        for (p, values) in &call.args {
            let known = bound.bound_values(values);
            if *p == 0 && known.is_empty() && *values == own && receiver.is_some() {
                of.clone_from(&receiver);
            } else {
                args.push((*p, known));
            }
        }
        for (p, fact) in &self.facts_of(&call.callee).defaults {
            if !call.args.iter().any(|(q, _)| q == p) {
                args.push((*p, vec![Sym::Const(Box::new(fact.clone()))]));
            }
        }
        args.sort();
        TestedCall {
            func: &call.callee,
            args,
            receiver: of,
        }
    }

    /// The literal tests the function of `call` returns, of the places the call hands it, each
    /// with where it makes it. None under a test of the parameters that what they receive may
    /// not pass.
    fn literal_tests(&self, call: &TestedCall<'i>) -> Vec<(PlacedTest<'i>, WalkSite)> {
        let facts = self.facts_of(call.func);
        let params = call.args.iter().cloned().collect();
        let tests = (facts.returns_test.iter().flatten())
            .filter(|t| !matches!(t.test, FilterTest::Call { .. }))
            .filter(|t| pass(facts.guards_of(t.guards), &params));
        handed_tests(call.func, tests, &params)
    }
}

/// A call of a predicate: the function, its facts and the values of its parameters.
type Predicate<'i> = (&'i FuncKey, &'i WalkFacts, FxHashMap<u8, Vec<Sym>>);

/// The tests `tests` of a predicate `func`'s parameters at the places a call hands it (`args`),
/// each with where the predicate makes it.
fn handed_tests<'i>(
    func: &FuncKey,
    tests: impl IntoIterator<Item = &'i WalkFilter>,
    args: &FxHashMap<u8, Vec<Sym>>,
) -> Vec<(PlacedTest<'i>, WalkSite)> {
    let bound = Bound {
        params: Some(args),
        results: &[],
    };
    let mut out = Vec::new();
    for t in tests {
        for v in bound.place_values(t.base, &t.path) {
            if let Some(place) = v.root_place() {
                let at = WalkSite {
                    func: func.clone(),
                    span: t.span,
                };
                out.push(((place.to_vec(), &t.test), at));
            }
        }
    }
    out
}

/// Keep `at` for `key` unless an earlier site is kept: whether `into` changed.
fn keep_site<K: Ord, V: Ord>(into: &mut BTreeMap<K, V>, key: K, at: V) -> bool {
    match into.get_mut(&key) {
        Some(kept) if *kept <= at => false,
        Some(kept) => {
            *kept = at;
            true
        }
        None => {
            into.insert(key, at);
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

/// Whether the tests `guards` hold with the values `params` receive: every value of each
/// parameter is a constant passing it.
fn pass(guards: &[InputGuard], params: &FxHashMap<u8, Vec<Sym>>) -> bool {
    guards.iter().all(|g| {
        let values = params.get(&g.subject.param).map_or(&[][..], Vec::as_slice);
        !values.is_empty()
            && values.iter().all(|v| {
                matches!(v, Sym::Const(fact) if fact_outcome(fact, &g.test, false) == Some(g.holds))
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
