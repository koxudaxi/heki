//! Data values (`DATA102`, `DATA103`): where a function holds a value a data loader built, and
//! the hashing, equality, and truthiness sites it reaches.
//!
//! - **Sources**: the result of a call whose catalog entry or `[[tool.heki.ecosystem]]` row
//!   says it returns a data value (`EcosystemEntry::data_value`: `json.loads`,
//!   `yaml.safe_load`, a project function), reading an attribute such a row names on an
//!   instance of its class, a value of a declared union admitting `bool` and `int` or `float`
//!   (or a sequence or set of one), the function's parameters, and the results of its project
//!   calls (resolved through the callees' facts during propagation).
//! - **Flow**: a data value passes on through copies and phis, items, subscripts, `.get()`,
//!   `.values()`, `.items()`, and iteration (each item of a data value is one), and a sequence
//!   built from data values holds them (a list or tuple display, `list()`, `tuple()`, `zip()`,
//!   `sorted()` and the other builtins of [`HOLDING_BUILTINS`]). A call of a function whose row
//!   says it keeps the kinds apart (`EcosystemEntry::data_key`) ends the flow, and so do calls
//!   heki cannot resolve.
//! - **Sites**: a set, frozenset, or dict key holding the value (a display, `set()`,
//!   `frozenset()`, `dict()`); `==`, `!=`, `in`, and `not in` against
//!   anything but a constant that cannot merge with a boolean (`x == 200`, `x in ("a", "b")`);
//!   and a truthiness test (`if v`, `not v`, `v or d`, `bool(v)`). A site whose operand an
//!   `isinstance(v, bool)` or `type(v)` test reaches on every path (a test in a dominating block)
//!   keeps the kinds apart and is no site.
//!
//! Each function keeps, IR-free, the ends each source reaches ([`DataValueFacts::flows`]).
//! Propagation resolves them against the callees' facts into whether the function returns a
//! data value ([`DataValueFacts::returns`]), which parameters it returns
//! ([`DataValueFacts::returns_params`]), and which parameters reach a site in it or in a callee
//! ([`DataValueFacts::site_params`]); the rules read the same resolution ([`resolve`]).

use crate::resolver::Callee;
use crate::types::{Args, Elem, Ty};
use crate::{EffectSummary, FuncKey, TypeCtx, Val};
use heki_ast::Span;
use heki_ir::walk::{Budget, Closure, Def, FnShape, KeySet, Use};
use heki_ir::{
    BlockId, BuiltinKind, CompareOpKind, ConstLiteral, DictEntry, InstKind, UnaryOpKind,
};
use heki_ir::{IrFunction, Terminator, VarId};
use rustc_hash::{FxHashMap, FxHashSet};
use serde::{Deserialize, Serialize};

/// Builtins whose result holds the items of their first argument.
pub const HOLDING_BUILTINS: &[&str] = &[
    "builtins.list",
    "builtins.tuple",
    "builtins.sorted",
    "builtins.reversed",
    "builtins.iter",
    "builtins.zip",
    "builtins.enumerate",
];

/// Builtins whose result hashes the items of their first argument.
const HASHING_BUILTINS: &[&str] = &["builtins.set", "builtins.frozenset", "builtins.dict"];

/// Methods of a data value whose result is a data value again.
const VALUE_METHODS: &[&str] = &["get", "values", "items", "copy", "pop", "setdefault"];

/// Classes holding the items a declared mixed union is the item type of.
const SEQUENCE_CLASSES: &[&str] = &[
    "builtins.list",
    "builtins.tuple",
    "builtins.set",
    "builtins.frozenset",
    "collections.abc.Sequence",
    "collections.abc.Iterable",
    "collections.abc.Collection",
    "typing.Sequence",
    "typing.Iterable",
    "typing.List",
];

/// What a function does with data values ([`EffectSummary::data_values`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DataValueFacts {
    /// The ends each source of the function reaches (local, never propagated).
    pub flows: Vec<DataFlow>,
    /// The function may return a data value (propagated through the functions returning it).
    pub returns: bool,
    /// The parameters whose data value the function may return (propagated).
    pub returns_params: u64,
    /// The parameters whose data value may reach a site in the function or in a project
    /// function it hands the value to (propagated).
    pub site_params: u64,
}

impl DataValueFacts {
    fn is_empty(&self) -> bool {
        self.flows.is_empty() && !self.returns && self.returns_params == 0 && self.site_params == 0
    }
}

/// The ends one source of a function reaches.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DataFlow {
    pub source: DataSource,
    pub ends: Vec<DataEnd>,
}

/// What a flow starts from.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum DataSource {
    /// A call or an attribute read a catalog or project row names (`symbol`) gives a data value
    /// here. `container`: the attribute's declared type is a container (`list[Any]`), so a
    /// truthiness test of it tests emptiness.
    Load {
        span: Span,
        symbol: String,
        container: bool,
    },
    /// A value of a declared union admitting `bool` and a number (`bool | int | str`), or a
    /// sequence or set of one (`holder`).
    Typed { span: Span, holder: bool },
    /// What the caller passes for this parameter.
    Param(u8),
    /// What the project call at `span` returns, one of `callees` running there.
    Result { span: Span, callees: Vec<FuncKey> },
}

impl DataSource {
    /// Whether the source gives a data value whatever the callers and callees do.
    fn is_own(&self) -> bool {
        matches!(self, Self::Load { .. } | Self::Typed { .. })
    }
}

/// Where a flow ends.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum DataEnd {
    /// The function returns it.
    Return,
    /// A hashing, equality, or truthiness site.
    Site(DataSite),
    /// It is argument `param` of `callee` at the project call at `site`.
    Arg {
        site: Span,
        callee: FuncKey,
        param: u8,
    },
}

/// A site a data value reaches.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct DataSite {
    pub span: Span,
    pub kind: SiteKind,
    /// The value reaching it is a sequence the function built of data values, not one itself.
    pub holder: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SiteKind {
    /// A set, frozenset, or dict key holds it.
    Hashed,
    /// `==`, `!=`, `in`, or `not in` compares it with a value that may merge with it.
    Compared {
        /// The other side is `True`, `False`, `0`, `1`, `0.0`, or `1.0` (or a display of them).
        literal: bool,
    },
    /// A truthiness test.
    Truth,
}

// ----------------------------------------------------------------------------- local facts

/// A project call of the function: where it is, what it defines, and how it binds each
/// candidate's parameters.
pub(crate) struct DataCall<'c> {
    pub at: (BlockId, usize),
    pub dst: VarId,
    pub span: Span,
    pub candidates: &'c [(FuncKey, Vec<(u8, VarId)>)],
}

/// What the summary of a function knows of it that its data value flow reads.
pub(crate) struct LocalInput<'f, 'c> {
    pub f: &'f IrFunction,
    pub shape: &'c FnShape<'f>,
    pub cx: &'c TypeCtx<'f>,
    pub types: &'c FxHashMap<VarId, Val>,
    pub inferred: &'c crate::infer::Inferred,
    pub callees: &'c FxHashMap<(BlockId, usize), Callee>,
    /// The classes the second argument of each `isinstance` call names, by that argument.
    pub isinstance_classes: &'c FxHashMap<VarId, Vec<String>>,
}

/// How a value of the flow holds data values: it is one, or it is a sequence the function
/// built of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Kind {
    Value,
    Holder,
}

/// A value of the flow with how it holds data values.
type Node = (VarId, Kind);

/// What one use of a value does with it.
enum Step {
    To(VarId, Kind),
    End(DataEnd),
}

/// The local facts of `f` ([`DataValueFacts::flows`]); `None` when no source reaches an end.
pub(crate) fn local_facts(
    input: LocalInput<'_, '_>,
    calls: &[DataCall<'_>],
) -> Option<Box<DataValueFacts>> {
    let budget = Budget::of_function("data value flow", input.f);
    let flow = LocalFlow {
        input,
        calls: calls.iter().map(|c| (c.at, c)).collect(),
        kind_tests: Vec::new(),
    };
    let flow = LocalFlow {
        kind_tests: flow.kind_tests(),
        ..flow
    };
    let mut sources = flow.sources();
    for c in calls {
        sources.push((
            DataSource::Result {
                span: c.span,
                callees: c.candidates.iter().map(|(k, _)| k.clone()).collect(),
            },
            c.dst,
            Kind::Value,
        ));
    }
    let mut ends_of: Vec<DataEnd> = Vec::new();
    let mut end_ids: FxHashMap<DataEnd, usize> = FxHashMap::default();
    let next_of: std::cell::RefCell<FxHashMap<Node, Vec<Node>>> = std::cell::RefCell::default();
    let closure: Closure<(VarId, Kind), KeySet<usize>> = Closure::new();
    let mut flows: Vec<DataFlow> = Vec::new();
    for (source, v, kind) in sources {
        let reached = closure.ask(
            &budget,
            (v, kind),
            |node| {
                let (own, next) = flow.data_node(node, &mut ends_of, &mut end_ids);
                next_of.borrow_mut().insert(node, next);
                own
            },
            |node, out| out.extend(next_of.borrow_mut().remove(&node).into_iter().flatten()),
        );
        // Past the budget nothing is decided: the function keeps no facts (below).
        let reached = reached.open_means(std::rc::Rc::default());
        if reached.is_empty() {
            continue;
        }
        let mut ends: Vec<DataEnd> = reached.iter().map(|i| ends_of[*i].clone()).collect();
        ends.sort();
        flows.push(DataFlow { source, ends });
    }
    let facts = DataValueFacts {
        flows,
        ..DataValueFacts::default()
    };
    (!facts.is_empty() && !budget.spent()).then(|| Box::new(facts))
}

/// The tables one function's data value flow reads.
struct LocalFlow<'f, 'c> {
    input: LocalInput<'f, 'c>,
    calls: FxHashMap<(BlockId, usize), &'c DataCall<'c>>,
    /// The values an `isinstance(v, bool)` or `type(v)` test reads, by their copy root, with
    /// where the test is.
    kind_tests: Vec<(VarId, BlockId, usize)>,
}

impl<'f, 'c> LocalFlow<'f, 'c> {
    fn inst_kind(&self, at: (BlockId, usize)) -> &'f InstKind {
        &self.input.f.block(at.0).insts[at.1].kind
    }

    fn defining(&self, v: VarId) -> Option<(BlockId, usize)> {
        match self.input.shape.def(v) {
            Def::Inst(b, i) => Some((b, i as usize)),
            _ => None,
        }
    }

    /// The value `v` copies, through every `Copy` (each copy names an earlier value, so the
    /// chain ends).
    fn copy_root(&self, mut v: VarId) -> VarId {
        while let Some(at) = self.defining(v)
            && let InstKind::Copy { src, .. } = self.inst_kind(at)
        {
            v = *src;
        }
        v
    }

    /// The builtin or library function the call at `at` calls.
    fn external(&self, at: (BlockId, usize)) -> Option<&'c str> {
        match self.input.callees.get(&at) {
            Some(Callee::External(symbol)) => Some(symbol),
            _ => None,
        }
    }

    /// The catalog or project row of each function the call at `at` may call.
    fn called_rows(&self, at: (BlockId, usize)) -> Vec<(String, &'f heki_kb::EcosystemEntry)> {
        let symbols: Vec<String> = match self.input.callees.get(&at) {
            Some(Callee::External(symbol)) => vec![symbol.clone()],
            Some(Callee::Project(keys, _)) => keys.iter().map(FuncKey::fqn).collect(),
            _ => Vec::new(),
        };
        (symbols.into_iter())
            .filter_map(|s| self.input.cx.catalog(&s).map(|e| (s, e)))
            .collect()
    }

    /// The class of the instance `v` holds, when heki knows exactly one.
    fn class_of(&self, v: VarId) -> Option<String> {
        match self.input.types.get(&v) {
            Some(Val::Inst(class, _)) => Some(class.clone()),
            _ => match self.input.inferred.ty(v) {
                Some(Ty::Inst(obj)) => Some(obj.class.clone()),
                _ => None,
            },
        }
    }

    /// The tests of a value's kind: `isinstance(v, bool)` (or a tuple naming `bool`) and
    /// `type(v) is ...` / `type(v) == ...`.
    fn kind_tests(&self) -> Vec<(VarId, BlockId, usize)> {
        let mut out = Vec::new();
        for bb in &self.input.f.blocks {
            for (i, inst) in bb.insts.iter().enumerate() {
                let tested = match &inst.kind {
                    InstKind::Call { args, .. }
                        if args.len() == 2
                            && self.external((bb.id, i)) == Some("builtins.isinstance")
                            && (self.input.isinstance_classes.get(&args[1]))
                                .is_some_and(|c| c.iter().any(|c| c == "builtins.bool")) =>
                    {
                        Some(args[0])
                    }
                    InstKind::Compare {
                        op: CompareOpKind::Is | CompareOpKind::Eq,
                        lhs,
                        ..
                    } => self.type_of_call(*lhs),
                    _ => None,
                };
                if let Some(v) = tested {
                    out.push((self.copy_root(v), bb.id, i));
                }
            }
        }
        out
    }

    /// The value `type(v)` defining `t` reads.
    fn type_of_call(&self, t: VarId) -> Option<VarId> {
        let at = self.defining(t)?;
        match self.inst_kind(at) {
            InstKind::Call { args, .. }
                if args.len() == 1 && self.external(at) == Some("builtins.type") =>
            {
                Some(args[0])
            }
            _ => None,
        }
    }

    /// Whether a test of `v`'s kind runs on every path to the site at `at` (an instruction
    /// index, or `usize::MAX` for the block's terminator).
    fn kind_tested(&self, v: VarId, at: (BlockId, usize)) -> bool {
        let root = self.copy_root(v);
        let dominators = self.input.shape.dominators();
        (self.kind_tests.iter()).any(|&(tested, b, i)| {
            tested == root
                && if b == at.0 {
                    i < at.1
                } else {
                    dominators.dominates(b, at.0)
                }
        })
    }

    /// The function's sources of data values: rows naming its calls and attribute reads, and
    /// values and parameters of a declared mixed union.
    fn sources(&self) -> Vec<(DataSource, VarId, Kind)> {
        let f = self.input.f;
        let mut out = Vec::new();
        for (i, p) in f.params.iter().enumerate().take(64) {
            out.push((DataSource::Param(i as u8), p.var, Kind::Value));
            if let Some(holder) = self.mixed_union(p.var) {
                let kind = if holder { Kind::Holder } else { Kind::Value };
                out.push((
                    DataSource::Typed {
                        span: f.span,
                        holder,
                    },
                    p.var,
                    kind,
                ));
            }
        }
        for bb in &f.blocks {
            for (i, inst) in bb.insts.iter().enumerate() {
                let at = (bb.id, i);
                match &inst.kind {
                    InstKind::Call { dst, .. } | InstKind::MethodCall { dst, .. } => {
                        if let Some((symbol, _)) =
                            (self.called_rows(at).into_iter()).find(|(_, e)| e.data_value.is_some())
                        {
                            out.push((
                                DataSource::Load {
                                    span: inst.span,
                                    symbol,
                                    container: false,
                                },
                                *dst,
                                Kind::Value,
                            ));
                        }
                    }
                    InstKind::AttrLoad { dst, obj, attr } => {
                        let symbol = self.class_of(*obj).map(|c| format!("{c}.{attr}"));
                        if let Some(symbol) = symbol
                            && (self.input.cx.catalog(&symbol))
                                .is_some_and(|e| e.data_value.is_some())
                        {
                            let container = self.declared_container(*dst);
                            out.push((
                                DataSource::Load {
                                    span: inst.span,
                                    symbol,
                                    container,
                                },
                                *dst,
                                Kind::Value,
                            ));
                        } else if let Some(holder) = self.mixed_union(*dst) {
                            let kind = if holder { Kind::Holder } else { Kind::Value };
                            out.push((
                                DataSource::Typed {
                                    span: inst.span,
                                    holder,
                                },
                                *dst,
                                kind,
                            ));
                        }
                    }
                    _ => {}
                }
            }
        }
        out
    }

    /// Whether the declared type of `v` is a container: a truthiness test of it tests emptiness.
    fn declared_container(&self, v: VarId) -> bool {
        matches!(self.input.inferred.ty(v), Some(Ty::Inst(obj))
            if matches!(obj.args, Args::Items(_) | Args::Map(..) | Args::Tuple(_)))
    }

    /// `Some(false)` when `v` is declared a union admitting `bool` and `int` or `float`,
    /// `Some(true)` when it is declared a sequence or set of one.
    fn mixed_union(&self, v: VarId) -> Option<bool> {
        let mixed = |t: &Ty| match t {
            Ty::Union(members) => {
                let has = |c: &str| members.iter().any(|m| m.class == c);
                has("builtins.bool") && (has("builtins.int") || has("builtins.float"))
            }
            _ => false,
        };
        match self.input.inferred.ty(v)? {
            t if mixed(t) => Some(false),
            Ty::Inst(obj) if SEQUENCE_CLASSES.contains(&obj.class.as_str()) => match &obj.args {
                Args::Items(item) if matches!(&**item, Elem::Of(t) if mixed(t)) => Some(true),
                _ => None,
            },
            _ => None,
        }
    }

    fn data_node(
        &self,
        (v, kind): (VarId, Kind),
        ends_of: &mut Vec<DataEnd>,
        end_ids: &mut FxHashMap<DataEnd, usize>,
    ) -> (KeySet<usize>, Vec<(VarId, Kind)>) {
        let mut own = KeySet::new();
        let mut next = Vec::new();
        for u in self.input.shape.readers(v) {
            let mut steps = Vec::new();
            match *u {
                Use::Phi(b, i) => {
                    steps.push(Step::To(self.input.f.block(b).phis[i as usize].dst, kind));
                }
                Use::Terminator(b) => self.terminator_use(b, v, kind, &mut steps),
                Use::Inst(b, i) => self.inst_use((b, i as usize), v, kind, &mut steps),
            }
            for step in steps {
                match step {
                    Step::To(w, k) => next.push((w, k)),
                    Step::End(end) => {
                        let id = *end_ids.entry(end.clone()).or_insert_with(|| {
                            ends_of.push(end);
                            ends_of.len() - 1
                        });
                        own.insert(id);
                    }
                }
            }
        }
        (own, next)
    }

    fn site(
        &self,
        v: VarId,
        at: (BlockId, usize),
        span: Span,
        kind: SiteKind,
        holder: Kind,
    ) -> Option<Step> {
        (!self.kind_tested(v, at)).then(|| {
            Step::End(DataEnd::Site(DataSite {
                span,
                kind,
                holder: holder == Kind::Holder,
            }))
        })
    }

    fn terminator_use(&self, b: BlockId, v: VarId, kind: Kind, out: &mut Vec<Step>) {
        let block = self.input.f.block(b);
        match block.terminator {
            Terminator::Return(Some(r)) if r == v => out.push(Step::End(DataEnd::Return)),
            // A loop's header branches on the item `IterNext` defines: whether one is left, not
            // its truthiness.
            Terminator::Branch { cond, .. }
                if cond == v
                    && kind == Kind::Value
                    && !(self.defining(cond)).is_some_and(|at| {
                        matches!(self.inst_kind(at), InstKind::IterNext { .. })
                    }) =>
            {
                let span = block.term_span.unwrap_or(self.input.f.span);
                out.extend(self.site(v, (b, usize::MAX), span, SiteKind::Truth, kind));
            }
            _ => {}
        }
    }

    /// What the instruction at `at` does with the data value (or holder) `v`.
    fn inst_use(&self, at: (BlockId, usize), v: VarId, kind: Kind, out: &mut Vec<Step>) {
        let inst = &self.input.f.block(at.0).insts[at.1];
        let span = inst.span;
        match &inst.kind {
            InstKind::Copy { dst, .. } => out.push(Step::To(*dst, kind)),
            InstKind::SubscriptLoad { dst, obj, .. } if *obj == v => {
                out.push(Step::To(*dst, Kind::Value));
            }
            InstKind::SubscriptLoad { index, .. } if *index == v => {
                out.extend(self.site(v, at, span, SiteKind::Hashed, kind));
            }
            InstKind::MakeIter { dst, iterable, .. } if *iterable == v => {
                for r in self.input.shape.readers(*dst) {
                    if let Use::Inst(b, i) = *r
                        && let InstKind::IterNext { dst, .. } = self.inst_kind((b, i as usize))
                    {
                        out.push(Step::To(*dst, Kind::Value));
                    }
                }
            }
            InstKind::AllocBuiltin {
                dst,
                kind: BuiltinKind::List | BuiltinKind::Tuple,
                ..
            } => out.push(Step::To(*dst, Kind::Holder)),
            InstKind::AllocBuiltin {
                kind: BuiltinKind::Set,
                ..
            } => out.extend(self.site(v, at, span, SiteKind::Hashed, kind)),
            InstKind::DictLiteral { dst, entries } => {
                let entry = |want: fn(&DictEntry) -> Option<VarId>| {
                    entries.iter().any(|e| want(e) == Some(v))
                };
                if entry(|e| match e {
                    DictEntry::KeyValue { key, .. } => Some(*key),
                    DictEntry::Unpack { .. } => None,
                }) {
                    out.extend(self.site(v, at, span, SiteKind::Hashed, kind));
                }
                if entry(|e| match e {
                    DictEntry::KeyValue { value, .. } => Some(*value),
                    DictEntry::Unpack { .. } => None,
                }) {
                    out.push(Step::To(*dst, Kind::Holder));
                }
            }
            InstKind::Compare { op, lhs, rhs, .. } => {
                let other = if *lhs == v { *rhs } else { *lhs };
                let compared = match op {
                    CompareOpKind::Eq | CompareOpKind::NotEq => true,
                    // `x in v`: `v` holds what is compared with `x`.
                    CompareOpKind::In | CompareOpKind::NotIn => true,
                    _ => false,
                };
                if compared && let Some(literal) = self.may_merge(other) {
                    out.extend(self.site(v, at, span, SiteKind::Compared { literal }, kind));
                }
            }
            InstKind::UnaryOp {
                op: UnaryOpKind::Not,
                ..
            } if kind == Kind::Value => out.extend(self.site(v, at, span, SiteKind::Truth, kind)),
            InstKind::MethodCall {
                dst, recv, method, ..
            } if *recv == v => {
                if VALUE_METHODS.contains(&method.as_str()) {
                    out.push(Step::To(*dst, kind));
                }
            }
            InstKind::Call {
                dst, args, kwargs, ..
            }
            | InstKind::MethodCall {
                dst, args, kwargs, ..
            } => {
                self.call_use(at, *dst, args, kwargs, v, kind, span, out);
            }
            _ => {}
        }
    }

    /// What a call does with the data value `v` it is handed.
    #[allow(clippy::too_many_arguments)]
    fn call_use(
        &self,
        at: (BlockId, usize),
        dst: VarId,
        args: &[VarId],
        kwargs: &[(Option<String>, VarId)],
        v: VarId,
        kind: Kind,
        span: Span,
        out: &mut Vec<Step>,
    ) {
        // A function keeping the kinds apart ends the flow.
        if self.called_rows(at).iter().any(|(_, e)| e.data_key) {
            return;
        }
        let first = args.first() == Some(&v);
        match self.external(at) {
            Some("builtins.bool") if first && kind == Kind::Value => {
                out.extend(self.site(v, at, span, SiteKind::Truth, kind));
            }
            Some(s) if first && HASHING_BUILTINS.contains(&s) => {
                out.extend(self.site(v, at, span, SiteKind::Hashed, kind));
            }
            Some(s) if HOLDING_BUILTINS.contains(&s) && args.contains(&v) => {
                out.push(Step::To(dst, Kind::Holder));
            }
            _ => {}
        }
        let Some(call) = self.calls.get(&at) else {
            return;
        };
        let passed = args.contains(&v) || kwargs.iter().any(|(_, a)| *a == v);
        if !passed {
            return;
        }
        for (callee, bound) in call.candidates {
            for (param, var) in bound {
                if *var == v {
                    out.push(Step::End(DataEnd::Arg {
                        site: call.span,
                        callee: callee.clone(),
                        param: *param,
                    }));
                }
            }
        }
    }

    /// `Some(true)` when `v` is a constant (or a display of constants) that merges with a
    /// boolean (`True`, `False`, `0`, `1`, `0.0`, `1.0`), `None` when it is a constant that never
    /// does (`200`, `"a"`, `None`), `Some(false)` when it is no constant.
    fn may_merge(&self, v: VarId) -> Option<bool> {
        let Some(at) = self.defining(v) else {
            return Some(false);
        };
        let merges = |literal: &ConstLiteral| match literal {
            ConstLiteral::Bool(_) => Some(true),
            ConstLiteral::Int(n) => (*n == 0 || *n == 1).then_some(true),
            ConstLiteral::Float(text) => text
                .parse::<f64>()
                .is_ok_and(|x| x == 0.0 || x == 1.0)
                .then_some(true),
            _ => None,
        };
        match self.inst_kind(at) {
            InstKind::Const { literal, .. } => merges(literal),
            InstKind::AllocBuiltin { elems, .. } if !elems.is_empty() => {
                let consts: Option<Vec<&ConstLiteral>> = (elems.iter())
                    .map(|e| match self.defining(*e).map(|a| self.inst_kind(a)) {
                        Some(InstKind::Const { literal, .. }) => Some(literal),
                        _ => None,
                    })
                    .collect();
                match consts {
                    Some(consts) => consts.into_iter().find_map(merges),
                    None => Some(false),
                }
            }
            _ => Some(false),
        }
    }
}

// ----------------------------------------------------------------------------- propagation

/// What a function's flows reach once the sources `live` admits hold data values, with the
/// results of project calls that return one (a callee returning a data value, or one of the
/// parameters a live flow is passed to).
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Resolved<'a> {
    pub returns: bool,
    /// The sites reached, each with the flow's source.
    pub sites: Vec<(&'a DataSource, &'a DataSite)>,
    /// A live flow reaches a parameter of a callee that reaches a site.
    pub reaches_callee_site: bool,
}

/// Resolve `facts` of a function against its callees' facts (`summary_of`), with the sources
/// `live` admits as data values.
pub fn resolve<'a, 'i>(
    summary_of: &'i dyn Fn(&FuncKey) -> Option<&'i EffectSummary>,
    facts: &'a DataValueFacts,
    live: &dyn Fn(&DataSource) -> bool,
) -> Resolved<'a> {
    let callee = |k: &FuncKey| summary_of(k).and_then(|s| s.data_values.as_deref());
    let mut on: Vec<bool> = facts.flows.iter().map(|f| live(&f.source)).collect();
    // The results of calls whose result holds a data value grow monotonically: at most one
    // round per flow.
    for _ in 0..=facts.flows.len() {
        let returning: FxHashSet<Span> = (facts.flows.iter().zip(&on))
            .filter(|(_, on)| **on)
            .flat_map(|(f, _)| &f.ends)
            .filter_map(|end| match end {
                DataEnd::Arg {
                    site,
                    callee: k,
                    param,
                } if callee(k).is_some_and(|c| c.returns_params & (1u64 << param) != 0) => {
                    Some(*site)
                }
                _ => None,
            })
            .collect();
        let mut changed = false;
        for (flow, on) in facts.flows.iter().zip(on.iter_mut()) {
            if *on {
                continue;
            }
            if let DataSource::Result { span, callees } = &flow.source
                && (returning.contains(span)
                    || callees.iter().any(|k| callee(k).is_some_and(|c| c.returns)))
            {
                *on = true;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    let mut out = Resolved::default();
    for (flow, _) in facts.flows.iter().zip(&on).filter(|(_, on)| **on) {
        for end in &flow.ends {
            match end {
                DataEnd::Return => out.returns = true,
                DataEnd::Site(site) => out.sites.push((&flow.source, site)),
                DataEnd::Arg {
                    callee: k, param, ..
                } => {
                    if callee(k).is_some_and(|c| c.site_params & (1u64 << param) != 0) {
                        out.reaches_callee_site = true;
                    }
                }
            }
        }
    }
    out
}

/// Propagate the data value facts of one function: what it returns and which parameters reach
/// a site, from its own flows and its callees' propagated facts.
pub(crate) fn propagate<'i>(
    summary_of: &'i dyn Fn(&FuncKey) -> Option<&'i EffectSummary>,
    s: &mut EffectSummary,
) {
    let Some(facts) = s.data_values.as_deref() else {
        return;
    };
    let returns = resolve(summary_of, facts, &|source| source.is_own()).returns;
    let params = facts.flows.iter().filter_map(|f| match f.source {
        DataSource::Param(i) => Some(i),
        _ => None,
    });
    let mut returns_params = 0u64;
    let mut site_params = 0u64;
    for i in params {
        let r = resolve(summary_of, facts, &|source| *source == DataSource::Param(i));
        if r.returns {
            returns_params |= 1u64 << i;
        }
        if !r.sites.is_empty() || r.reaches_callee_site {
            site_params |= 1u64 << i;
        }
    }
    let facts = s.data_values.as_deref_mut().expect("checked above");
    facts.returns = returns;
    facts.returns_params = returns_params;
    facts.site_params = site_params;
}
