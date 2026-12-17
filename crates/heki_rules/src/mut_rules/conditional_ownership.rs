//! `MUT112` (opt-in, `conditional-ownership-mutation`): a value that is a new object on one path
//! and borrowed state on another (a parameter, an attribute, a global, a variable of an enclosing
//! function, an element of one, or what a function returns of such state), then changed in
//! place. The change reaches the borrowed object on its paths only: `scopes = given or []`,
//! then `scopes.extend(...)`, changes the caller's list whenever it is not empty.
//!
//! What a value holds comes from `heki_effect::ownership`, applied forward over the function's
//! values: a phi joins its inputs, a project call's result is what its callees' summaries say
//! they return (`EffectSummary::return_origins`, with the arguments bound to the parameters
//! they return), and a closure's variable of an enclosing function is what that function bound
//! to it. A new object the function stores in other state is that state's on every path. A
//! change is the function's own change of a container (an item stored or deleted, a container
//! method, an in-place operator) or a project callee's change of the container it is handed. A
//! value stored in `self.<attr>` is reported at the store when a method of the class family
//! changes that attribute in place. `raise X from Y` in place of a change sets `X.__cause__`
//! and `X.__suppress_context__`: it is reported when X is a new object on one path and the
//! exception an `except ... as e` clause caught on another (`raise wrap(e) from None`, `wrap`
//! returning `e` unless it builds a new one), where no `is` test on the way found X is not `e`,
//! and Y is not `X.__cause__`. A way of the callee that needs `isinstance(e, C)` is not taken
//! when an earlier clause of the same `try` names `C` or a base of it.

use super::readonly_mutation::IN_PLACE;
use super::{CallInst, CallParts, ClassMethods, facts_run_at, mutable_builtin, site_call};
use crate::eff_rules::recursion_handlers::EarlierClauses;
use crate::{CheckContext, FnSites, ModuleUnit, SitesBySpan};
use heki_ast::Span;
use heki_ast::text;
use heki_ast::text::{KeyText, Text};
use heki_diagnostics::Diagnostic;
use heki_effect::Asker;
use heki_effect::cache_flow::is_memo_name;
use heki_effect::ownership::{self, Holder, Place, Source};
use heki_effect::readonly;
use heki_effect::{
    BoundCallee, CallHop, CallSite, Callee, EffectSummary, FuncKey, GuardTest, InputGuard,
    SiteRole, TypeCtx, Val, container_mutator, param_change_at, self_aliases,
};
use heki_ir::walk::{Budget, Def, FnShape, ReadLog as _, Use, Visit as Step, reach};
use heki_ir::{
    BlockId, CompareOpKind, ConstLiteral, DominatorTree, FunctionId, Inst, InstKind, IrFunction,
    PhiNode, Terminator, UnaryOpKind, VarId,
};
use rustc_hash::{FxHashMap, FxHashSet};
use std::cell::{OnceCell, RefCell};
use std::cmp::Reverse;
use std::collections::BinaryHeap;

/// The help of a change in the function.
const COPY_FIRST: &str = "copy the borrowed value before changing it (`list(...)`, `dict(...)`, `.copy()`), so that every path changes an object of its own";
/// The help of a caught exception raised with a new cause.
const KEEP_THE_CAUSE: &str = "re-raise the caught exception with a bare `raise` (`if (x := ...) is error: raise`), or keep its cause with `from x.__cause__`";
/// The help of a value stored in an attribute.
const STORE_A_COPY: &str = "store a copy of the borrowed value (`list(...)`, `dict(...)`, `.copy()`), so that the instance owns what its methods change";

pub(crate) fn mut112(cx: &CheckContext<'_>, out: &mut Vec<Diagnostic>) {
    if !cx.selection.is_enabled("MUT112") {
        return;
    }
    debug_assert!(
        cx.index.propagates_typed_writes(),
        "`typed_writes` decides for MUT112"
    );
    debug_assert!(
        cx.index.opt_in_facts().return_origins,
        "`opt_in_facts` decides for MUT112"
    );
    let classes = ClassMethods::new(cx.units, cx.index);
    let check_unit = |unit: &ModuleUnit<'_>| {
        let mut d = Vec::new();
        if cx.enabled("MUT112", unit) {
            UnitCheck::new(cx, &crate::UnitRun::new(unit), &classes).run(&mut d);
        }
        d
    };
    // A recording keeps its reads on its own thread (`ProjectDecls::record`).
    let found = crate::allowance_uses::per_unit(cx.units, cx.decls.recording(), check_unit);
    out.extend(found.into_iter().flatten());
}

/// What a value may borrow, for the message.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Borrow {
    Param(String),
    /// An attribute of the object `Receiver` names.
    Attr(String, Receiver),
    Global(String),
    Cell(String),
    Element(Box<Borrow>),
    /// What the project function (its qualname) returns.
    Returned(String),
    /// The exception an `except ... as <name>` clause caught: the raiser and every handler
    /// outside hold it too.
    Caught(String),
}

impl Borrow {
    fn describe(&self) -> String {
        match self {
            Self::Param(n) => format!("the parameter `{n}`"),
            Self::Attr(a, _) => format!("the attribute `{a}`"),
            Self::Global(g) => format!("the global `{g}`"),
            Self::Cell(c) => format!("the enclosing function's `{c}`"),
            Self::Element(b) => format!("an element of {}", b.describe()),
            Self::Returned(q) => format!("what `{q}` returns"),
            Self::Caught(n) => format!("the caught exception `{n}`"),
        }
    }

    /// An element of what this borrows (an element of an element is one too, so that a loop
    /// stepping into its own elements reaches a fixpoint).
    fn element(&self) -> Self {
        match self {
            Self::Element(_) => self.clone(),
            _ => Self::Element(Box::new(self.clone())),
        }
    }

    /// A memo or cache attribute, or an element of one: filling it is what it is for.
    fn is_memo(&self) -> bool {
        match self {
            Self::Attr(a, _) => is_memo_name(a),
            Self::Element(b) => b.is_memo(),
            _ => false,
        }
    }
}

/// The object an attribute belongs to. Each read of `self`, of a global, or of a variable of an
/// enclosing function is the same object; any other is the value read, through copies.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Receiver {
    MethodSelf,
    Global(String),
    Cell(String),
    Value(FunctionId, VarId),
}

/// A new object a value may be.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct New {
    /// Where it is made (the first found).
    at: Span,
    /// Every new object it may be starts empty (`[]`, `{}`, `dict()`): removing from it does
    /// nothing.
    empty: bool,
    /// Every new object it may be replaces a parameter that an `is` test found to be `None` or
    /// a sentinel (`if out is None: out = []`).
    replacement: bool,
}

/// The objects a value may hold, path by path: the first found of each kind.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
struct Own {
    new: Option<New>,
    /// Borrowed state it may be.
    borrowed: Option<Borrow>,
    /// A parameter it may be when the caller passed one, where an `is` test found it is not
    /// `None` or a sentinel and the function replaces it with a new object otherwise (`if p is
    /// None: p = []`): the accumulator idiom fills what the caller hands it. It counts when a
    /// new object the value may be is no such replacement, or when the value is also stored
    /// on `self`.
    defaulted: Option<Borrow>,
    /// What its elements borrow while it is new itself (`*args`, `**kwargs`).
    items: Option<Borrow>,
    /// It may borrow more state than `borrowed` and `defaulted` name (two paths borrow
    /// different state): no one state is all it borrows.
    several: bool,
}

impl Own {
    fn new_at(at: Span, empty: bool) -> Self {
        Self {
            new: Some(New {
                at,
                empty,
                replacement: false,
            }),
            ..Self::default()
        }
    }

    fn borrowing(b: Borrow) -> Self {
        Self {
            borrowed: Some(b),
            ..Self::default()
        }
    }

    /// What either value may hold.
    fn join(&self, other: &Self) -> Self {
        let new = match (self.new, other.new) {
            (Some(a), Some(b)) => Some(New {
                at: a.at,
                empty: a.empty && b.empty,
                replacement: a.replacement && b.replacement,
            }),
            (a, b) => a.or(b),
        };
        let differ = |a: &Option<Borrow>, b: &Option<Borrow>| a.is_some() && b.is_some() && a != b;
        Self {
            new,
            borrowed: self.borrowed.clone().or_else(|| other.borrowed.clone()),
            defaulted: self.defaulted.clone().or_else(|| other.defaulted.clone()),
            items: self.items.clone().or_else(|| other.items.clone()),
            several: self.several
                || other.several
                || differ(&self.borrowed, &other.borrowed)
                || differ(&self.defaulted, &other.defaulted),
        }
    }

    /// The parameter that is the only state the value may borrow, as itself (not as the
    /// accumulator idiom's).
    fn only_param(&self) -> Option<&Borrow> {
        (self.borrowed.as_ref())
            .filter(|b| matches!(b, Borrow::Param(_)) && self.defaulted.is_none() && !self.several)
    }

    /// What an element of the value may hold: what the value borrows, below it.
    fn element(&self) -> Option<Self> {
        let below = self
            .borrowed
            .as_ref()
            .or(self.defaulted.as_ref())
            .or(self.items.as_ref())?;
        Some(Self::borrowing(below.element()))
    }

    /// Borrowed state on some path, other than a parameter's object next to its replacements
    /// only.
    fn borrows(&self) -> bool {
        self.borrowed.is_some()
            || self.defaulted.is_some() && !self.new.is_some_and(|n| n.replacement)
    }

    /// A new object on one path and borrowed state on another.
    fn is_conditional(&self) -> bool {
        self.new.is_some() && (self.borrowed.is_some() || self.defaulted.is_some())
    }

    /// The value on a path where it is not the object `other` is: without what `other`
    /// borrows.
    fn other_than(&self, other: &Self) -> Self {
        let differs = |b: &Option<Borrow>| {
            b.clone().filter(|b| {
                other.borrowed.as_ref() != Some(b) && other.defaulted.as_ref() != Some(b)
            })
        };
        Self {
            borrowed: differs(&self.borrowed),
            defaulted: differs(&self.defaulted),
            ..self.clone()
        }
    }

    /// What the value borrows, for the message.
    fn borrow(&self) -> &Borrow {
        self.borrowed
            .as_ref()
            .or(self.defaulted.as_ref())
            .expect("a conditional value borrows")
    }
}

/// One module: its call sites by `(caller, span)`, and what each function binds to the
/// variables its closures capture.
struct UnitCheck<'a> {
    cx: &'a CheckContext<'a>,
    unit: &'a ModuleUnit<'a>,
    classes: &'a ClassMethods<'a>,
    tcx: TypeCtx<'a>,
    /// The module's call sites by caller qualname and span.
    sites: SitesBySpan<'a>,
    /// Per closure, the enclosing function's values of the variables it captures.
    seeds: FxHashMap<FunctionId, FxHashMap<String, Own>>,
    /// The items of module globals that may hold an object something else holds too, found
    /// once, when a removal of an item first asks ([`Self::shared_items`]).
    shared_items: OnceCell<SharedItems<'a>>,
}

/// The items of the module's globals whose object may have another holder than the item
/// ([`FnCheck::share_items`]): every item of the globals in `every`, and the items in `keys`.
#[derive(Default)]
struct SharedItems<'a> {
    every: FxHashSet<&'a str>,
    keys: FxHashSet<(&'a str, &'a str)>,
}

impl<'a> SharedItems<'a> {
    /// Records that the item of `global` at `key` (`None`: a key heki cannot read, which may be
    /// any) may hold an object something else holds too.
    fn share(&mut self, global: &'a str, key: Option<&'a str>) {
        match key {
            Some(k) => self.keys.insert((global, k)),
            None => self.every.insert(global),
        };
    }

    fn holds(&self, global: &str, key: &str) -> bool {
        self.every.contains(global) || self.keys.contains(&(global, key))
    }
}

impl<'a> UnitCheck<'a> {
    fn new(
        cx: &'a CheckContext<'a>,
        unit: &'a crate::UnitRun<'a, 'a>,
        classes: &'a ClassMethods<'a>,
    ) -> Self {
        Self {
            cx,
            unit,
            classes,
            tcx: unit.type_ctx(cx),
            sites: cx.sites_by_span(unit),
            seeds: FxHashMap::default(),
            shared_items: OnceCell::new(),
        }
    }

    /// The items of the module's globals whose object may have another holder than the item,
    /// from what every function of the module does with the globals ([`FnCheck::share_items`]).
    fn shared_items(&self) -> &SharedItems<'a> {
        self.shared_items.get_or_init(|| {
            let mut out = SharedItems::default();
            for f in (self.unit.input.ir.functions.iter()).filter(|f| !f.is_class_body) {
                FnCheck::new(self, f).share_items(&mut out);
            }
            out
        })
    }

    /// Whether another module may add items to the module's global `name` or bind it again
    /// (`from pkg.cache import CACHE`, then `CACHE["rows"] = rows`): its items may then hold
    /// objects that module holds too ([`heki_effect::ProjectDecls::grown_elsewhere`]).
    fn filled_elsewhere(&self, name: &str) -> bool {
        let input = &self.unit.input;
        let fqn = format!("{}.{name}", input.module_name);
        (self.cx.decls).grown_elsewhere(&fqn, Asker::of(input.test_module))
    }

    fn run(mut self, out: &mut Vec<Diagnostic>) {
        let functions = &self.unit.input.ir.functions;
        for i in enclosing_first(functions) {
            let f = &functions[i];
            if f.is_class_body {
                continue;
            }
            let mut check = FnCheck::new(&self, f);
            check.propagate();
            check.report(out);
            let captured = check.captured();
            for (child, values) in captured {
                let seeds = self.seeds.entry(child).or_default();
                for (name, own) in values {
                    let joined = seeds
                        .get(&name)
                        .map_or_else(|| own.clone(), |o| o.join(&own));
                    seeds.insert(name, joined);
                }
            }
        }
    }
}

/// The positions of `functions`, every enclosing function before the functions it defines.
fn enclosing_first(functions: &[IrFunction]) -> Vec<usize> {
    let mut parent: FxHashMap<FunctionId, FunctionId> = FxHashMap::default();
    for f in functions {
        for inst in f.blocks.iter().flat_map(|b| &b.insts) {
            if let InstKind::MakeClosure {
                func_id: Some(child),
                ..
            } = &inst.kind
            {
                parent.insert(*child, f.id);
            }
        }
    }
    // Only the function a definition is nested in makes its function: the walk ends at the
    // module body.
    let depth = |id: FunctionId| {
        let mut d = 0;
        let mut cur = id;
        while let Some(p) = parent.get(&cur) {
            d += 1;
            cur = *p;
        }
        d
    };
    let mut order: Vec<usize> = (0..functions.len()).collect();
    order.sort_by_key(|&i| depth(functions[i].id));
    order
}

/// An `is` / `is not` test deciding a branch: its block, the successor where its operands are
/// the same object, the one where they are not, and the operands.
struct IdentityTest {
    at: BlockId,
    same: BlockId,
    differs: BlockId,
    lhs: VarId,
    rhs: VarId,
}

/// The tests (by position) an edge is on a side of, each with whether its operands are the same
/// object on that side.
type Sides = Vec<(usize, bool)>;

/// The `is` tests that rule a value out on their `differs` side, and by the copy root of each
/// side, the positions of the tests comparing it.
type TestsBySide = (Vec<IdentityTest>, FxHashMap<VarId, Vec<usize>>);

/// A change in place of a value: where, the value, and the calls down to a helper making it.
struct Change {
    span: Span,
    var: VarId,
    via: Vec<CallHop>,
    /// The change only removes (`del x[k]`, `x.pop(k)`, `x.clear()`, ...): on an empty new
    /// object it does nothing.
    removes: bool,
}

/// A phi (with its block) or an instruction (with the value it defines) the ownership fixpoint
/// derives a value at.
#[derive(Clone, Copy)]
enum Visit<'a> {
    Phi(BlockId, &'a heki_ir::PhiNode),
    Inst(&'a Inst, VarId),
}

/// Container methods that only remove.
const REMOVING_METHODS: &[&str] = &[
    "pop",
    "popitem",
    "remove",
    "discard",
    "clear",
    "__delitem__",
];

/// Per item of a global (the global and the key), where a function removes it, and per stored
/// value, where it stores the value somewhere ([`FnCheck::slot_removals`]).
#[derive(Default)]
struct Removals<'a> {
    removals: FxHashMap<(&'a str, &'a str), Vec<(BlockId, usize)>>,
    stores: FxHashMap<VarId, Vec<(BlockId, usize)>>,
}

/// One function: the values of its variables, to a fixpoint.
struct FnCheck<'a, 'u> {
    u: &'u UnitCheck<'a>,
    f: &'a IrFunction,
    shape: FnShape<'a>,
    key: FuncKey,
    /// The function's call sites by span.
    sites: FnSites<'u, 'a>,
    types: FxHashMap<VarId, Val>,
    defs: FxHashMap<VarId, &'a Inst>,
    /// What the parameters hold when the function starts.
    initial: FxHashMap<VarId, Own>,
    own: FxHashMap<VarId, Own>,
    /// The method's `self` and its aliases.
    self_vars: FxHashSet<VarId>,
    /// The method's receiver (`self`, `cls`), which has no value in `own`.
    receiver: Option<&'a heki_ir::ParamInfo>,
    /// The blocks a run can reach and the edges it can take.
    live: ownership::Live,
    /// Per phi input (the phi's variable and the block the input comes from), the values an
    /// `is` test that failed on the way tested it against (`if result is shared: result =
    /// shared.copy()`): it is not their objects.
    not_same: FxHashMap<(VarId, BlockId), Vec<VarId>>,
    /// The phi inputs that are a parameter's object where an `is` test found it is not `None`
    /// or a sentinel, at a phi whose inputs from the test's other side replace it (`if out is
    /// None: out = []`): the accumulator idiom.
    callers: FxHashSet<(VarId, BlockId)>,
    /// The phi inputs from the other side of such a test: the parameter's replacements.
    replacements: FxHashSet<(VarId, BlockId)>,
    /// Where the new objects the function stores in another object, a global, or a closure
    /// cell are made, and where they are stored: they are part of that state from then on, on
    /// every path.
    kept: FxHashMap<Span, Vec<Place<'a>>>,
    /// The values the loads of constant keys read: what the function stored there.
    slots: ownership::Slots,
    /// Per variable an `except` clause binds, the classes the earlier clauses of its `try` name:
    /// it is an instance of none of them.
    ruled_out: EarlierClauses,
}

impl<'a, 'u> FnCheck<'a, 'u> {
    fn new(u: &'u UnitCheck<'a>, f: &'a IrFunction) -> Self {
        let defs: FxHashMap<VarId, &'a Inst> = f
            .blocks
            .iter()
            .flat_map(|b| &b.insts)
            .filter_map(|i| i.kind.dst().map(|d| (d, i)))
            .collect();
        let is_method = f.owner_class_qualname.is_some()
            && !f.has_decorator(&["staticmethod"], heki_ast::Branches::Any);
        let receiver = f.params.first().filter(|_| is_method);
        let self_vars = receiver
            .filter(|_| !f.has_decorator(&["classmethod"], heki_ast::Branches::Any))
            .map(|p| self_aliases(f, p.var))
            .unwrap_or_default();
        let mut own = FxHashMap::default();
        for p in &f.params {
            if receiver.is_some_and(|r| r.var == p.var) {
                continue;
            }
            if p.is_vararg || p.is_kwarg {
                // A new tuple or dict on every call, holding the caller's objects.
                let items = Some(Borrow::Param(p.name.clone()));
                own.insert(
                    p.var,
                    Own {
                        items,
                        ..Own::new_at(f.span, false)
                    },
                );
            } else {
                own.insert(p.var, Own::borrowing(Borrow::Param(p.name.clone())));
            }
        }
        let live = ownership::Live::of(f, &defs);
        let key = CheckContext::key(u.unit, f);
        let shape = FnShape::new(f);
        let ruled_out = EarlierClauses::of(&shape, &u.tcx, u.cx.decls);
        let mut check = Self {
            sites: u.sites.of(&key.qualname),
            key,
            types: u.tcx.infer(f),
            u,
            f,
            shape,
            defs,
            initial: own.clone(),
            own,
            self_vars,
            receiver,
            live,
            not_same: FxHashMap::default(),
            callers: FxHashSet::default(),
            replacements: FxHashSet::default(),
            kept: FxHashMap::default(),
            slots: ownership::Slots::default(),
            ruled_out,
        };
        check.identity_sides();
        let class_of = |v: VarId| match check.types.get(&v) {
            Some(Val::Inst(c, _)) => Some(c.as_str()),
            _ => None,
        };
        let slots = ownership::Slots::in_function(f, &check.shape, &check.live, &class_of, &|v| {
            check.made_here(v)
        });
        check.slots = slots;
        check
    }

    /// Where the `is` tests deciding the function's branches tell its phi inputs apart
    /// ([`Self::not_same`], [`Self::callers`], [`Self::replacements`]). A phi input is on a side
    /// of a test when its edge leaves the test's branch to that successor, or leaves a block that
    /// successor dominates, entered by the branch alone: the walk up the dominator tree from the
    /// edge's source to the phi's dominator finds them, once per edge.
    fn identity_sides(&mut self) {
        let tests = self.identity_tests();
        if tests.is_empty() {
            return;
        }
        let idom = heki_ir::immediate_dominators(&self.shape, |p, b| self.live.edge(p, b));
        let test_at: FxHashMap<BlockId, usize> =
            tests.iter().enumerate().map(|(i, t)| (t.at, i)).collect();
        let mut heads: FxHashMap<BlockId, (usize, bool)> = FxHashMap::default();
        for (i, t) in tests.iter().enumerate() {
            for (side, same) in [(t.same, true), (t.differs, false)] {
                if self.shape.preds(side) == [t.at] {
                    heads.insert(side, (i, same));
                }
            }
        }
        // The tests the edge `from -> to` is on a side of, and whether its operands are the same
        // object there.
        let sides_of = |from: BlockId, to: BlockId| {
            let mut out: Sides = Vec::new();
            if let Some(&i) = test_at.get(&from) {
                let t = &tests[i];
                out.extend(
                    [(t.same, true), (t.differs, false)]
                        .into_iter()
                        .filter(|(side, _)| *side == to)
                        .map(|(_, same)| (i, same)),
                );
            }
            let stop = idom[to.0 as usize];
            let mut cur = from;
            while Some(cur) != stop {
                out.extend(heads.get(&cur).copied());
                cur = idom[cur.0 as usize].expect("a block a run reaches has a dominator");
            }
            out
        };
        let sentinel = |v: VarId| {
            matches!(
                self.defs.get(&v).map(|i| &i.kind),
                Some(
                    InstKind::Const { .. }
                        | InstKind::LoadGlobal { .. }
                        | InstKind::AttrLoad { .. }
                )
            )
        };
        let mut edge_sides: FxHashMap<(BlockId, BlockId), Sides> = FxHashMap::default();
        let mut not_same: FxHashMap<(VarId, BlockId), Vec<VarId>> = FxHashMap::default();
        let mut callers = FxHashSet::default();
        let mut replacements = FxHashSet::default();
        for b in self.f.blocks.iter().filter(|b| self.live.block(b.id)) {
            for phi in &b.phis {
                let inputs: Vec<(BlockId, VarId, Sides)> = phi
                    .incoming
                    .iter()
                    .filter(|(from, _)| self.live.edge(*from, b.id))
                    .map(|&(from, v)| {
                        let sides = edge_sides
                            .entry((from, b.id))
                            .or_insert_with(|| sides_of(from, b.id));
                        (from, v, sides.clone())
                    })
                    .collect();
                for (from, v, sides) in &inputs {
                    let root = self.shape.copy_root(*v);
                    for &(i, _) in sides.iter().filter(|(_, same)| !same) {
                        let t = &tests[i];
                        let other = if self.shape.copy_root(t.lhs) == root {
                            t.rhs
                        } else if self.shape.copy_root(t.rhs) == root {
                            t.lhs
                        } else {
                            continue;
                        };
                        not_same.entry((phi.dst, *from)).or_default().push(other);
                        if !sentinel(other) {
                            continue;
                        }
                        let replaced: Vec<BlockId> = inputs
                            .iter()
                            .filter(|(_, _, s)| s.contains(&(i, true)))
                            .map(|(f, _, _)| *f)
                            .collect();
                        if !replaced.is_empty() {
                            callers.insert((phi.dst, *from));
                            replacements.extend(replaced.into_iter().map(|f| (phi.dst, f)));
                        }
                    }
                }
            }
        }
        self.not_same = not_same;
        self.callers = callers;
        self.replacements = replacements;
    }

    /// The `is` / `is not` tests deciding the branches a run reaches.
    fn identity_tests(&self) -> Vec<IdentityTest> {
        let mut known = FxHashMap::default();
        self.f
            .blocks
            .iter()
            .filter(|b| self.live.block(b.id))
            .filter_map(|b| {
                let Terminator::Branch {
                    cond,
                    then_bb,
                    else_bb,
                } = b.terminator
                else {
                    return None;
                };
                let (same_when_true, lhs, rhs) = identity_condition(&self.defs, cond, &mut known)?;
                let (same, differs) = if same_when_true {
                    (then_bb, else_bb)
                } else {
                    (else_bb, then_bb)
                };
                Some(IdentityTest {
                    at: b.id,
                    same,
                    differs,
                    lhs,
                    rhs,
                })
            })
            .collect()
    }

    fn sites_at(&self, span: Span) -> &[&'a CallSite] {
        self.sites.at(span)
    }

    /// The parts of a call instruction: a project call as the summaries resolved it, any other
    /// call by the inferred values.
    fn call_of(&self, inst: &'a Inst) -> Option<CallParts<'a>> {
        if let Some(call) = site_call(&|v| self.defs.get(&v).copied(), self.sites, inst, false) {
            return Some(call);
        }
        let call = CallInst::of(&inst.kind)?;
        Some(CallParts {
            callee: call.callee(&self.u.tcx, &self.types),
            recv: call.recv,
            args: call.args,
            kwargs: call.kwargs,
            site: None,
        })
    }

    /// The property getter a read of `obj.<attr>` calls.
    fn getter_call(&self, inst: &'a Inst) -> Option<CallParts<'a>> {
        let InstKind::AttrLoad { obj, attr, .. } = &inst.kind else {
            return None;
        };
        let site = self.sites_at(inst.span).iter().find(|s| {
            s.role == SiteRole::Call
                && s.runner == heki_effect::Runner::Caller
                && !s.project_callees().is_empty()
        })?;
        Some(CallParts {
            recv: Some((*obj, attr.as_str())),
            args: &[],
            kwargs: &[],
            callee: Callee::Project(
                site.project_callees()
                    .iter()
                    .map(|bc| bc.callee.clone())
                    .collect(),
                site.binds_recv,
            ),
            site: Some(site),
        })
    }

    fn source(&self, inst: &'a Inst) -> Source<'a> {
        self.source_given(inst, &|v| self.made_here(v))
    }

    /// Whether the object `v` holds is one the function makes itself ([`ownership::made_here`]).
    fn made_here(&self, v: VarId) -> bool {
        ownership::made_here(self.shape.copy_root(v), &self.defs, &|i, made_here| {
            self.source_given(i, made_here)
        })
    }

    /// [`ownership::source`] of `inst`, where `made_here` tells the values that hold an object
    /// the function makes itself.
    fn source_given(&self, inst: &'a Inst, made_here: &dyn Fn(VarId) -> bool) -> Source<'a> {
        let kb = self.u.cx.kb;
        match &inst.kind {
            InstKind::AttrLoad { .. } if self.getter_call(inst).is_some() => Source::Project,
            InstKind::Call { .. }
            | InstKind::MethodCall { .. }
            | InstKind::SubscriptLoad { .. } => {
                let constructs = self
                    .sites_at(inst.span)
                    .iter()
                    .any(|s| s.constructs.is_some());
                let callee = self.call_of(inst).map(|c| c.callee);
                ownership::source(
                    self.f,
                    &inst.kind,
                    callee.as_ref(),
                    constructs,
                    kb,
                    made_here,
                )
            }
            kind => ownership::source(self.f, kind, None, false, kb, made_here),
        }
    }

    fn holder(&self, h: Holder<'_>) -> Borrow {
        match h {
            Holder::Attr { obj, attr } => Borrow::Attr(attr.to_owned(), self.receiver(obj)),
            Holder::NamedAttr { obj, name } => {
                let attr = match self.defs.get(&name).map(|i| &i.kind) {
                    Some(InstKind::Const {
                        literal: ConstLiteral::Str(s),
                        ..
                    }) => s.clone(),
                    _ => "?".to_owned(),
                };
                Borrow::Attr(attr, self.receiver(obj))
            }
            Holder::Global(g) => Borrow::Global(g.to_owned()),
            Holder::Cell(c) => Borrow::Cell(c.to_owned()),
        }
    }

    /// The object whose attributes `obj` reads or stores.
    fn receiver(&self, obj: VarId) -> Receiver {
        if self.self_vars.contains(&obj) {
            return Receiver::MethodSelf;
        }
        let root = self.shape.copy_root(obj);
        match self.defs.get(&root).map(|i| &i.kind) {
            Some(InstKind::LoadGlobal { name, .. }) => Receiver::Global(name.clone()),
            Some(InstKind::LoadDeref { name, .. }) => Receiver::Cell(name.clone()),
            _ => Receiver::Value(self.f.id, root),
        }
    }

    /// What a project call's result holds: what its callees return, with the arguments bound
    /// to the parameters they return.
    fn returned(&self, inst: &'a Inst) -> Option<Own> {
        let call = self.getter_call(inst).or_else(|| self.call_of(inst))?;
        let site = call.site?;
        let mut out: Option<Own> = None;
        let mut add = |o: &Own| out = Some(out.as_ref().map_or_else(|| o.clone(), |a| a.join(o)));
        // What each callee returns at this call: its arguments may rule out some returns, a
        // parameter of this function passed as itself by its annotation.
        let annotated = |i: u8| self.annotated_mro(i);
        let mut at_call: FxHashMap<&FuncKey, ownership::Origins> = FxHashMap::default();
        let bound: Vec<_> = call.bound_arguments(self.u.cx).collect();
        for bc in site.project_callees() {
            let summary = self.u.cx.index.summary(&bc.callee);
            // A way needing `isinstance(p, C)` of a parameter bound to a caught exception that an
            // earlier clause took every class `C` names of (or a base of it) is not taken.
            let fails = |g: &InputGuard| {
                let GuardTest::IsInstance(t) = &g.test else {
                    return false;
                };
                let Some(ruled_out) = (g.holds && g.subject.attr.is_none())
                    .then(|| {
                        bound.iter().find(|(k, _, pos, _)| {
                            std::ptr::eq(*k, &bc.callee) && *pos == usize::from(g.subject.param)
                        })
                    })
                    .flatten()
                    .map(|(_, _, _, v)| self.ruled_out.before(self.shape.copy_root(*v)))
                    .filter(|ruled_out| !ruled_out.is_empty())
                else {
                    return false;
                };
                t.classes.iter().all(|c| {
                    ruled_out.contains(c)
                        || (self.u.cx.decls.ancestors_of(c).iter()).any(|a| ruled_out.contains(a))
                })
            };
            let r = (summary.map(|s| {
                s.return_origin_facts()
                    .at_call_typed(site, bc, &annotated, &fails)
            }))
            .unwrap_or_default();
            at_call.entry(&bc.callee).or_default().join(r);
            if r.new {
                add(&Own::new_at(inst.span, false));
            }
            if r.held {
                add(&Own::borrowing(Borrow::Returned(
                    bc.callee.qualname.clone(),
                )));
            }
        }
        // A part of an argument the caller did not build is borrowed state: the object of
        // `type(self)`, `super()` or a library result, a parameter left to its default or to
        // `**kwargs` (no argument binds it).
        let mut unbound: FxHashMap<&FuncKey, u64> =
            at_call.iter().map(|(k, r)| (*k, r.elements)).collect();
        for (key, _, pos, var) in bound.into_iter().filter(|b| b.2 < 64) {
            let bit = 1u64 << pos;
            let returned = at_call[key];
            if let Some(u) = unbound.get_mut(key) {
                *u &= !bit;
            }
            let Some(o) = self.own.get(&var) else {
                // The method's own receiver is no borrowed state itself, but a part of it that a
                // callee returns is, as `self.<attr>` is.
                if returned.elements & bit != 0 {
                    add(&Own::borrowing(
                        self.receiver
                            .filter(|r| r.var == self.shape.copy_root(var))
                            .map_or_else(
                                || Borrow::Returned(key.qualname.clone()),
                                |r| Borrow::Param(r.name.clone()).element(),
                            ),
                    ));
                }
                continue;
            };
            if returned.params & bit != 0 {
                add(o);
            }
            if returned.elements & bit != 0
                && let Some(e) = o.element()
            {
                add(&e);
            }
        }
        for (key, elements) in unbound {
            if elements != 0 {
                add(&Own::borrowing(Borrow::Returned(key.qualname.clone())));
            }
        }
        out
    }

    /// The MRO of the class the annotation of the function's parameter `i` names (R2: its
    /// object is an instance of that class or of a subclass).
    fn annotated_mro(&self, i: u8) -> Option<Vec<String>> {
        let p = self.f.params.get(usize::from(i))?;
        let class = (self.u.tcx.module).param_class(self.u.cx.decls, self.f, p)?;
        Some(self.u.cx.decls.mro_of(&class))
    }

    /// What the value `inst` defines holds, from its operands': a new object it makes that the
    /// function stores somewhere is part of where it is stored (an element of that object).
    fn transfer(&self, inst: &'a Inst) -> Option<Own> {
        let mut out = self.derive(inst)?;
        if let Some(places) = out.new.and_then(|n| self.kept.get(&n.at)) {
            out.new = None;
            for place in places {
                let part = match place {
                    Place::Object(c) => self.own.get(c).and_then(Own::element),
                    Place::Global(g) => Some(Own::borrowing(self.holder(Holder::Global(g)))),
                    Place::Cell(c) => Some(Own::borrowing(self.holder(Holder::Cell(c)))),
                };
                out = part.map_or(out.clone(), |p| out.join(&p));
            }
        }
        (out != Own::default()).then_some(out)
    }

    fn derive(&self, inst: &'a Inst) -> Option<Own> {
        let own = |v: &VarId| self.own.get(v);
        // A load of a key the function stored is the value stored there, as a variable is the
        // value bound to it; the container's earlier contents are what the load's source says.
        if let Some(read) = inst.kind.dst().and_then(|d| self.slots.read(d)) {
            let stored = read.stored.iter().filter_map(own).cloned();
            let earlier = read.earlier.then(|| self.derive_source(inst)).flatten();
            return stored.chain(earlier).reduce(|a, b| a.join(&b));
        }
        self.derive_source(inst)
    }

    /// What the value `inst` defines holds by the instruction's [`ownership::source`].
    fn derive_source(&self, inst: &'a Inst) -> Option<Own> {
        let own = |v: &VarId| self.own.get(v);
        if let InstKind::CatchException { dst: Some(e), .. } = &inst.kind {
            let name = self.f.var_name(*e).unwrap_or("?").to_owned();
            return Some(Own::borrowing(Borrow::Caught(name)));
        }
        match self.source(inst) {
            Source::New => Some(Own::new_at(inst.span, starts_empty(&inst.kind))),
            // A shallow copy is new; its elements are what the copied values' elements are.
            Source::Copy(copied) => Some(Own {
                items: copied
                    .iter()
                    .filter_map(|v| own(v)?.element()?.borrowed)
                    .next(),
                ..Own::new_at(inst.span, starts_empty(&inst.kind))
            }),
            Source::Held(Holder::Cell(name)) => Some(self.captured_value(name)),
            Source::Held(h) => Some(Own::borrowing(self.holder(h))),
            Source::Same(v) => own(&v).cloned(),
            Source::Element(v) => own(&v)?.element(),
            Source::ElementOr(v, default) => {
                join_opt(own(&v).and_then(Own::element), own(&default).cloned())
            }
            Source::HeldOr(h, default) => Some(
                Own::borrowing(self.holder(h)).join(&own(&default).cloned().unwrap_or_default()),
            ),
            Source::Slice(v) => {
                let class = match self.types.get(&v) {
                    Some(Val::Inst(c, _)) => Some(c.as_str()),
                    _ => None,
                };
                if ownership::slice_copies(class) {
                    Some(Own::new_at(inst.span, false))
                } else {
                    own(&v).cloned()
                }
            }
            Source::Project => self.returned(inst),
            Source::Unknown => None,
        }
    }

    /// A variable of an enclosing function: what that function bound to it where it made the
    /// closure, or state that outlives the closure's calls.
    fn captured_value(&self, name: &str) -> Own {
        self.u
            .seeds
            .get(&self.f.id)
            .and_then(|s| s.get(name))
            .filter(|o| **o != Own::default())
            .cloned()
            .unwrap_or_else(|| Own::borrowing(self.holder(Holder::Cell(name))))
    }

    /// The values of the function's variables ([`Self::fixpoint`]), once more without the new
    /// objects the function stores somewhere ([`Self::kept`]).
    fn propagate(&mut self) {
        self.fixpoint();
        // A stored object the function makes there (through copies): a value joining several
        // new objects at a phi names only the first of them.
        let mut kept: FxHashMap<Span, Vec<Place<'a>>> = FxHashMap::default();
        for inst in self.live_insts() {
            for (v, place) in ownership::stores(&inst.kind) {
                let root = self.shape.copy_root(v);
                if let (Some(def), Some(o)) = (self.defs.get(&root), self.own.get(&root))
                    && o.new.is_some_and(|n| n.at == def.span)
                    && o.borrowed.is_none()
                    && o.defaulted.is_none()
                    && o.items.is_none()
                {
                    kept.entry(def.span).or_default().push(place);
                }
            }
        }
        if !kept.is_empty() {
            self.kept = kept;
            self.own = self.initial.clone();
            self.fixpoint();
        }
    }

    /// The values of the function's variables, to a fixpoint: a phi joins its inputs, and a
    /// value is derived again when a value it reads grows. Each phi and instruction is visited
    /// once in reverse postorder, then again only when a value it reads grows, always the
    /// earliest pending one in reverse postorder first (a phi input leaves out the objects an
    /// `is` test tested it against, so it reads those first), so a chain a loop carries one link
    /// per iteration is followed link by link without visiting the rest of the function again.
    /// A value only grows (each kind is set once, each flag turns once), so each is visited a
    /// bounded number of times.
    fn fixpoint(&mut self) {
        let mut visits: Vec<Visit<'a>> = Vec::new();
        // What reads each value, by visit: the phis it is an input of, and those whose inputs an
        // `is` test that failed on the way tested against it; the instructions it is an operand
        // of, and those making a new object kept in it.
        let mut readers: FxHashMap<VarId, Vec<usize>> = FxHashMap::default();
        let f = self.f;
        for &bb in self.shape.rpo().iter().filter(|b| self.live.block(**b)) {
            let block = f.block(bb);
            for phi in &block.phis {
                for &(from, v) in &phi.incoming {
                    let tested = self.not_same.get(&(phi.dst, from)).into_iter().flatten();
                    for read in std::iter::once(v).chain(tested.copied()) {
                        readers.entry(read).or_default().push(visits.len());
                    }
                }
                visits.push(Visit::Phi(bb, phi));
            }
            for inst in &block.insts {
                let Some(dst) = inst.kind.dst() else {
                    continue;
                };
                let containers = self.kept.get(&inst.span).into_iter().flatten().filter_map(
                    |place| match place {
                        Place::Object(c) => Some(*c),
                        Place::Global(_) | Place::Cell(_) => None,
                    },
                );
                let stored = self.slots.read(dst).into_iter().flat_map(|r| &r.stored);
                let reads = inst.kind.operands().into_iter().chain(containers);
                for read in reads.chain(stored.copied()) {
                    readers.entry(read).or_default().push(visits.len());
                }
                visits.push(Visit::Inst(inst, dst));
            }
        }
        let mut queued = vec![true; visits.len()];
        let mut pending: BinaryHeap<Reverse<usize>> = (0..visits.len()).map(Reverse).collect();
        while let Some(Reverse(i)) = pending.pop() {
            queued[i] = false;
            let grown = match visits[i] {
                Visit::Phi(bb, phi) => {
                    let mut joined: Option<Own> = None;
                    for &(from, v) in &phi.incoming {
                        if v == phi.dst || !self.live.edge(from, bb) {
                            continue;
                        }
                        joined = join_opt(joined, self.incoming(phi, from, v));
                    }
                    let grew = joined.is_some_and(|o| self.grow(phi.dst, o));
                    grew.then_some(phi.dst)
                }
                Visit::Inst(inst, dst) => {
                    let grew = self.transfer(inst).is_some_and(|o| self.grow(dst, o));
                    grew.then_some(dst)
                }
            };
            for &reader in grown
                .and_then(|var| readers.get(&var))
                .into_iter()
                .flatten()
            {
                if !queued[reader] {
                    queued[reader] = true;
                    pending.push(Reverse(reader));
                }
            }
        }
    }

    /// The value `v` brings into the phi `phi` from the block `from`: the input it copies where
    /// a flag of the caller's picks the copy ([`Self::picked_copy`]), not the objects of the
    /// values an `is` test that failed on the way tested it against, and the accumulator
    /// idiom's parameter or replacement where an `is` test against a sentinel selects them.
    fn incoming(&self, phi: &PhiNode, from: BlockId, v: VarId) -> Option<Own> {
        if let Some(original) = self.picked_copy(phi, from, v) {
            return self.own.get(&original).cloned();
        }
        let phi = phi.dst;
        let mut own = self.own.get(&v)?.clone();
        for other in self.not_same.get(&(phi, from)).into_iter().flatten() {
            if let Some(o) = self.own.get(other) {
                own = own.other_than(o);
            }
        }
        if self.callers.contains(&(phi, from)) && matches!(own.borrowed, Some(Borrow::Param(_))) {
            own.several |= own.defaulted.is_some() && own.defaulted != own.borrowed;
            own.defaulted = own.defaulted.or(own.borrowed.take());
        }
        if self.replacements.contains(&(phi, from)) {
            own.new = own.new.map(|n| New {
                replacement: true,
                ..n
            });
        }
        Some(own)
    }

    /// The input of `phi` that its input `v` (from `from`) copies, when a flag of the caller's
    /// picks the copy's edge (`if not in_place: x = x.copy()`, `list(x) if copy else x`). A copy
    /// that any other test picks, of the value (`x if isinstance(x, set) else set(x)`) or of
    /// other state (`if config.get("flag"): x = set(x)`), is no such choice.
    fn picked_copy(&self, phi: &PhiNode, from: BlockId, v: VarId) -> Option<VarId> {
        let def = self.defs.get(&self.shape.copy_root(v))?;
        let callee = self.call_of(def).map(|c| c.callee);
        let copied = ownership::copied_operand(self.f, &def.kind, callee.as_ref(), self.u.cx.kb)?;
        let original = self.shape.copy_root(copied);
        let other_input = phi
            .incoming
            .iter()
            .any(|&(_, w)| w != v && w != phi.dst && self.shape.copy_root(w) == original);
        let cond = self.deciding_condition(from).filter(|_| other_input)?;
        self.is_flag(cond, original).then_some(original)
    }

    /// The condition of the branch that leads to `block`, its only predecessor.
    fn deciding_condition(&self, block: BlockId) -> Option<VarId> {
        if let [pred] = self.shape.preds(block)
            && let Terminator::Branch { cond, .. } = self.f.block(*pred).terminator
        {
            return Some(cond);
        }
        None
    }

    /// Whether the condition `cond` is a flag the caller passes: built from parameters of the
    /// function other than its receiver and `value`, and constants, through `not`, copies,
    /// comparisons, and the inputs of `and` / `or`.
    fn is_flag(&self, cond: VarId, value: VarId) -> bool {
        let receiver = self
            .f
            .params
            .first()
            .filter(|_| self.f.owner_class_qualname.is_some())
            .map(|p| p.var);
        let flags: FxHashSet<VarId> = self
            .f
            .params
            .iter()
            .map(|p| p.var)
            .filter(|p| Some(*p) != receiver && *p != value && !self.self_vars.contains(p))
            .collect();
        let phis: FxHashMap<VarId, &PhiNode> = self
            .f
            .blocks
            .iter()
            .flat_map(|b| &b.phis)
            .map(|p| (p.dst, p))
            .collect();
        let mut work = vec![cond];
        let mut seen: FxHashSet<VarId> = FxHashSet::default();
        while let Some(x) = work.pop() {
            if !seen.insert(x) || flags.contains(&x) {
                continue;
            }
            match (self.defs.get(&x).map(|i| &i.kind), phis.get(&x)) {
                (Some(InstKind::Const { .. }), _) => {}
                (Some(InstKind::Copy { src, .. }), _) => work.push(*src),
                (Some(InstKind::UnaryOp { operand, .. }), _) => work.push(*operand),
                (Some(InstKind::Compare { lhs, rhs, .. }), _) => work.extend([*lhs, *rhs]),
                (None, Some(p)) => work.extend(p.incoming.iter().map(|(_, w)| *w)),
                _ => return false,
            }
        }
        seen.iter().any(|x| flags.contains(x))
    }

    /// Join `o` into the value of `var`; whether it grew.
    fn grow(&mut self, var: VarId, o: Own) -> bool {
        let next = match self.own.get(&var) {
            Some(old) => old.join(&o),
            None => o,
        };
        let grew = self.own.get(&var) != Some(&next);
        if grew {
            self.own.insert(var, next);
        }
        grew
    }

    /// The instructions of the blocks a run can reach.
    fn live_insts(&self) -> impl Iterator<Item = &'a Inst> + '_ {
        self.f
            .blocks
            .iter()
            .filter(|b| self.live.block(b.id))
            .flat_map(|b| &b.insts)
    }

    /// The values the function's closures capture, by closure and variable name.
    fn captured(&self) -> Vec<(FunctionId, Vec<(String, Own)>)> {
        let mut out = Vec::new();
        for inst in self.live_insts() {
            let InstKind::MakeClosure {
                func_id: Some(child),
                captured,
                ..
            } = &inst.kind
            else {
                continue;
            };
            let values: Vec<(String, Own)> = captured
                .iter()
                .filter_map(|v| Some((self.f.var_name(*v)?.to_owned(), self.own.get(v)?.clone())))
                .collect();
            if !values.is_empty() {
                out.push((*child, values));
            }
        }
        out
    }

    /// The function's own in-place changes of a container at `inst` (an item stored or deleted,
    /// a container method, an in-place operator), and the project calls that change the
    /// container they are handed itself (not a value below it).
    fn changes(&self, inst: &'a Inst) -> Vec<Change> {
        let own = |var: VarId, removes: bool| Change {
            span: inst.span,
            var,
            via: Vec::new(),
            removes,
        };
        match &inst.kind {
            InstKind::SubscriptStore { obj, .. } => return vec![own(*obj, false)],
            InstKind::SubscriptDelete { obj, .. } => return vec![own(*obj, true)],
            InstKind::BinOp {
                lhs,
                in_place: true,
                ..
            } => {
                let mutable = matches!(self.types.get(lhs), Some(Val::Inst(t, _)) if mutable_builtin(self.u.cx.decls, t));
                return if mutable {
                    vec![own(*lhs, false)]
                } else {
                    Vec::new()
                };
            }
            _ => {}
        }
        let Some(call) = site_call(&|v| self.defs.get(&v).copied(), self.sites, inst, false) else {
            return match &inst.kind {
                InstKind::MethodCall { recv, method, .. } if container_mutator(method) => {
                    vec![own(*recv, REMOVING_METHODS.contains(&method.as_str()))]
                }
                _ => Vec::new(),
            };
        };
        let site = call.site.expect("`site_call` names the call site");
        let mut out = Vec::new();
        for (key, callee, pos, var) in call.bound_arguments(self.u.cx) {
            let bc = (site.project_callees().iter()).find(|bc| std::ptr::eq(&bc.callee, key));
            let changes = (facts_run_at(self.u.cx.index, site, callee).zip(bc))
                .is_some_and(|(facts, bc)| changes_itself(facts, callee, site, bc, pos));
            if changes && self.own.get(&var).is_some_and(Own::is_conditional) {
                out.push(Change {
                    span: inst.span,
                    var,
                    via: vec![CallHop {
                        caller: self.key.clone(),
                        callee: key.fqn(),
                        span: inst.span,
                        path: self.u.unit.input.path.clone(),
                    }],
                    removes: false,
                });
            }
        }
        out
    }

    /// A value stored in `self.<attr>` at `inst`, and what it holds.
    fn self_store(&self, inst: &'a Inst) -> Option<(&'a str, VarId, &Own)> {
        match &inst.kind {
            InstKind::AttrStore { obj, attr, value } if self.self_vars.contains(obj) => {
                Some((attr.as_str(), *value, self.own.get(value)?))
            }
            _ => None,
        }
    }

    /// A conditional value stored back where it borrows from, the same attribute of the same
    /// object or an item of the same container (`self.items = self.items or []`,
    /// `d[k] = d.get(k) or []`): that state holds it on every path.
    fn settled(&self, inst: &'a Inst) -> Option<&Own> {
        let (value, place) = match &inst.kind {
            InstKind::AttrStore { obj, attr, value } => {
                (value, self.holder(Holder::Attr { obj: *obj, attr }))
            }
            InstKind::SubscriptStore { obj, value, .. } => {
                (value, self.own.get(obj)?.element()?.borrowed?)
            }
            InstKind::Call { callee, args, .. } if callee == "setattr" && args.len() == 3 => {
                let held = Holder::NamedAttr {
                    obj: args[0],
                    name: args[1],
                };
                (&args[2], self.holder(held))
            }
            _ => return None,
        };
        let o = self.own.get(value)?;
        (o.borrowed.as_ref() == Some(&place)).then_some(o)
    }

    /// Whether the instruction at `before` runs before the one at `at` on every path to it.
    fn runs_before(&self, (d, i): (BlockId, usize), (b, j): (BlockId, usize)) -> bool {
        if d == b {
            return i < j;
        }
        // An exception raised in the block before the instruction may take a handler to the
        // later one.
        self.shape.dominators().dominates(d, b) && self.f.block(d).exc_target.is_none()
    }

    /// The removals of an item of a module global at a constant key in the function, by the
    /// global and the key, with where each runs: `G.pop("k")` whose result nothing reads, or
    /// `del G["k"]`, of a global the function does not rebind, that is no instance of a project
    /// class and whose removal no project method makes (a `dict` subclass's own `pop`). And where
    /// the function stores each value somewhere.
    fn slot_removals(&self) -> Removals<'a> {
        let rebound: FxHashSet<&str> = (self.live_insts())
            .filter_map(|i| match &i.kind {
                InstKind::StoreGlobal { name, .. } => Some(name.as_str()),
                _ => None,
            })
            .collect();
        let global = |obj: VarId| match self.defs.get(&self.shape.copy_root(obj)).map(|i| &i.kind) {
            Some(InstKind::LoadGlobal { name, .. }) if !rebound.contains(name.as_str()) => {
                Some(name.as_str())
            }
            _ => None,
        };
        let mut out = Removals {
            stores: self.value_stores(),
            ..Removals::default()
        };
        for block in self.f.blocks.iter().filter(|b| self.live.block(b.id)) {
            for (j, inst) in block.insts.iter().enumerate() {
                let removed = match &inst.kind {
                    InstKind::SubscriptDelete {
                        obj,
                        key_const: Some(k),
                        ..
                    } => Some((*obj, k.as_str())),
                    InstKind::MethodCall {
                        dst,
                        recv,
                        method,
                        args,
                        ..
                    } if method == "pop" && self.shape.readers(*dst).is_empty() => (args.first())
                        .and_then(|k| self.shape.str_const(*k))
                        .map(|k| (*recv, k)),
                    _ => None,
                };
                // An instance of a project class may remove otherwise, by a method of its own or
                // one bound on the class after its body.
                let project = |obj: VarId| {
                    matches!(self.types.get(&obj), Some(Val::Inst(c, _)) if self.u.cx.decls.is_project_class(c))
                        || (self.sites_at(inst.span).iter())
                            .any(|s| !s.project_callees().is_empty())
                };
                if let Some((obj, key)) = removed
                    && let Some(g) = global(obj)
                    && !project(obj)
                {
                    out.removals
                        .entry((g, key))
                        .or_default()
                        .push((block.id, j));
                }
            }
        }
        out
    }

    /// Per value the function stores somewhere ([`ownership::stores`]), where it stores it.
    fn value_stores(&self) -> FxHashMap<VarId, Vec<(BlockId, usize)>> {
        let mut out: FxHashMap<VarId, Vec<(BlockId, usize)>> = FxHashMap::default();
        for block in self.f.blocks.iter().filter(|b| self.live.block(b.id)) {
            for (j, inst) in block.insts.iter().enumerate() {
                for (v, _) in ownership::stores(&inst.kind) {
                    out.entry(v).or_default().push((block.id, j));
                }
            }
        }
        out
    }

    /// Records in `out` the items of module globals whose object the function may leave held
    /// by something else as well, so that a removal of the item does not free it
    /// ([`SharedItems`]). The global's dict is a value a load of the global gives, or one the
    /// function stores as the global, through copies. An item may hold an object that has
    /// another holder where the function
    ///
    /// - stores in it (`G["k"] = v`, `G.setdefault("k", v)`, an entry of a display it stores as
    ///   `G`) an object it did not make (through copies and casts), one it also stores somewhere
    ///   else, or one made before a loop that stores it on each turn (under several keys),
    /// - stores as `G` an object it did not make, other than a copy of `G`'s own dict, whose
    ///   items are another dict's as well (`G = dict(DEFAULTS)`),
    /// - reads the item (`G["k"]`, `G.get("k")`, not a `pop`, which takes it out) and stores what
    ///   it read somewhere,
    /// - copies the dict's items into another object (`dict(G)`, `G.copy()`, `{**G}`,
    ///   `G | other`, `other.update(G)`) other than the new dict of `G` itself,
    /// - adds items it does not store one by one (`G.update(m)`, `G |= m`), calls another
    ///   method of the dict whose result or change is not one of a builtin's item reads,
    ///   removals, and tests (`G.values()`), or hands the dict to a project function,
    /// - returns the dict the global holds (`def cache(): return G`, not the old dict that `old =
    ///   G`, then `G = {}` leaves): its callers, here or in another module, may fill it
    ///   (`cache()["k"] = v`).
    ///
    /// Storing the dict itself somewhere adds no holder of its items: a removal from it removes
    /// the item there too. A key heki cannot read may be any key.
    fn share_items(&self, out: &mut SharedItems<'a>) {
        let live_insts = || {
            (self.f.blocks.iter())
                .filter(|b| self.live.block(b.id))
                .flat_map(|b| (b.insts.iter().enumerate()).map(move |(j, i)| ((b.id, j), i)))
        };
        let rebound: FxHashMap<VarId, &'a str> = live_insts()
            .filter_map(|(_, i)| match &i.kind {
                InstKind::StoreGlobal { name, value } => {
                    Some((self.shape.copy_root(*value), name.as_str()))
                }
                _ => None,
            })
            .collect();
        let dict_of = |v: VarId| {
            let root = self.shape.copy_root(v);
            match self.defs.get(&root).map(|i| &i.kind) {
                Some(InstKind::LoadGlobal { name, .. }) => Some(name.as_str()),
                _ => rebound.get(&root).copied(),
            }
        };
        let stores = self.value_stores();
        // Per object the function makes and stores in a global's dict, how many stores it takes:
        // found once per object, however many stores hold it (one list under thousands of keys).
        let counts: RefCell<FxHashMap<VarId, usize>> = RefCell::default();
        let stored = |v: VarId| -> usize {
            *(counts.borrow_mut().entry(v)).or_insert_with(|| {
                (self.may_be(v).iter())
                    .filter_map(|w| stores.get(w))
                    .map(Vec::len)
                    .sum()
            })
        };
        // The values whose object the function may store somewhere: the stored values and, back
        // through phis, copies, casts, and in-place operators, the values they may be
        // ([`Self::may_be`]), each walked once. Past the budget, every value.
        let budget = Budget::of_function("conditional_ownership::FnCheck::share_items", self.f);
        let mut kept: FxHashSet<VarId> = FxHashSet::default();
        let back = |v: VarId, next: &mut Vec<VarId>| match self.shape.def(v) {
            Def::Phi(b, i) => {
                next.extend((self.f.block(b).phis[i as usize].incoming.iter()).map(|(_, w)| *w));
            }
            Def::Inst(b, i) => {
                if let Source::Same(w) = self.source(&self.f.block(b).insts[i as usize]) {
                    next.push(w);
                }
            }
            Def::Param | Def::None => {}
        };
        let every = reach(&budget, stores.keys().copied(), back, |v| {
            kept.insert(v);
            Step::<()>::Expand
        })
        .is_open();
        let kept = |v: VarId| every || kept.contains(&v);
        // An object the function makes and stores in the item alone, once.
        let alone = |v: VarId, at: BlockId| {
            let origin = self.origin(v);
            let made_in = self.shape.defining(origin).map(|(b, _)| b);
            self.made_here(origin)
                && stored(origin) == 1
                && (self.shape.innermost(at))
                    .is_none_or(|lp| made_in.is_some_and(|b| self.shape.in_body(lp, b)))
        };
        for ((block, _), inst) in live_insts() {
            for (v, place) in ownership::stores(&inst.kind) {
                if let Place::Object(o) = place
                    && let Some(g) = dict_of(o)
                    && !alone(v, block)
                {
                    let key = match &inst.kind {
                        InstKind::SubscriptStore { key_const, .. } => key_const.as_deref(),
                        InstKind::MethodCall { args, .. } => {
                            (args.first()).and_then(|k| self.shape.str_const(*k))
                        }
                        _ => None,
                    };
                    out.share(g, key);
                }
            }
            if let InstKind::StoreGlobal { name, value } = &inst.kind {
                let own_copy = |ops: &[VarId]| ops.iter().all(|o| dict_of(*o) == Some(name));
                match self.defs.get(&self.origin(*value)).map(|i| self.source(i)) {
                    Some(Source::New) => {}
                    Some(Source::Copy(ops)) if own_copy(ops) => {}
                    _ => out.share(name, None),
                }
            }
            // A copy of the dict holds its items, unless it is the global's new dict.
            if let Source::Copy(ops) = self.source(inst)
                && let Some(g) = ops.iter().find_map(|o| dict_of(*o))
                && (inst.kind.dst())
                    .is_none_or(|d| rebound.get(&self.shape.copy_root(d)) != Some(&g))
            {
                out.share(g, None);
            }
            let (read, key, g) = match &inst.kind {
                InstKind::SubscriptLoad {
                    dst,
                    obj,
                    key_const,
                    ..
                } => (Some(*dst), key_const.as_deref(), dict_of(*obj)),
                InstKind::MethodCall {
                    dst,
                    recv,
                    method,
                    args,
                    ..
                } => {
                    let key = (args.first()).and_then(|k| self.shape.str_const(*k));
                    let reads = matches!(method.as_str(), "get" | "setdefault" | "__getitem__");
                    // A removal, a test, a new object, or the keys.
                    let plain = REMOVING_METHODS.contains(&method.as_str())
                        || method == "keys"
                        || readonly::result_detached_from_container(method)
                            && !container_mutator(method);
                    match dict_of(*recv) {
                        Some(g) if !reads && !plain => (None, None, Some(g)),
                        g => (reads.then_some(*dst), key, g.filter(|_| reads)),
                    }
                }
                InstKind::BinOp { lhs, rhs, .. } => (None, None, dict_of(*lhs).or(dict_of(*rhs))),
                _ => (None, None, None),
            };
            match (g, read) {
                (Some(g), Some(read)) if kept(read) => out.share(g, key),
                (Some(g), None) => out.share(g, None),
                _ => {}
            }
            // A project function handed the dict may fill it or keep its items, and a builtin
            // container method other than one storing its argument itself takes in its items
            // (`other.update(G)`).
            if let Some(call) = CallInst::of(&inst.kind) {
                let project =
                    (self.sites_at(inst.span).iter()).any(|s| !s.project_callees().is_empty());
                let merges = call.recv.is_some_and(|(_, m)| {
                    container_mutator(m) && !ownership::STORING_METHODS.contains(&m)
                });
                let handed = (call.args.iter())
                    .chain(call.kwargs.iter().map(|(_, v)| v))
                    .filter_map(|v| dict_of(*v));
                for g in handed.filter(|_| project || merges) {
                    out.share(g, None);
                }
            }
        }
        // A load of the global that a rebind of it may follow is a dict the global no longer
        // holds once the rebind runs (`old = G`, then `G = old.copy()` and `return old`).
        let dominators = self.shape.dominators();
        let rebinds: Vec<((BlockId, usize), &str)> = live_insts()
            .filter_map(|(at, i)| match &i.kind {
                InstKind::StoreGlobal { name, .. } => Some((at, name.as_str())),
                _ => None,
            })
            .collect();
        let replaced = |v: VarId, g: &str| {
            let root = self.shape.copy_root(v);
            !rebound.contains_key(&root)
                && rebinds.iter().any(|((b, j), name)| {
                    *name == g
                        && matches!(self.shape.def(root), Def::Inst(at, i)
                            if if at == *b { (i as usize) < *j } else { dominators.dominates(at, *b) })
                })
        };
        for block in self.f.blocks.iter().filter(|b| self.live.block(b.id)) {
            if let Terminator::Return(Some(v)) = block.terminator
                && let Some(g) = dict_of(v)
                && !replaced(v, g)
            {
                out.share(g, None);
            }
        }
    }

    /// The value `v` holds the object of, back through copies, casts, and in-place operators
    /// ([`Source::Same`]). A chain the budget cannot finish ends at a value of no such object.
    fn origin(&self, v: VarId) -> VarId {
        let budget = Budget::of_function("conditional_ownership::FnCheck::origin", self.f);
        let mut at = self.shape.copy_root(v);
        let next = |w: VarId, next: &mut Vec<VarId>| {
            if let Some(Source::Same(s)) = self.defs.get(&w).map(|i| self.source(i)) {
                next.push(self.shape.copy_root(s));
            }
        };
        let _ = reach(&budget, [at], next, |w| {
            at = w;
            Step::<()>::Expand
        });
        at
    }

    /// Where the function removes, after the project call defining `root` (through copies), the
    /// item of a global of this module that every callee of the call keeps the state it returns
    /// in ([`ownership::LocalOrigins::held_in`]), among the `removals`
    /// ([`Self::slot_removals`]): before every store of a value that may hold the result
    /// ([`Self::may_be`]; a store on another path or in an earlier turn of a loop leaves the
    /// object in the cache and there, and the next call returns it again), and with no project
    /// call between the call and the removal ([`Self::calls_between`]). A change of the result
    /// that every path reaches through one of them changes an object nothing else holds where
    /// it is borrowed; on the other paths the result is a new object.
    fn releases(&self, root: VarId, removals: &Removals<'a>) -> Vec<(BlockId, usize)> {
        let (Some(o), Def::Inst(b, i)) = (self.own.get(&root), self.shape.def(root)) else {
            return Vec::new();
        };
        if !matches!(o.borrowed, Some(Borrow::Returned(_))) || o.defaulted.is_some() || o.several {
            return Vec::new();
        }
        let call = &self.f.block(b).insts[i as usize];
        let site = (self.getter_call(call).or_else(|| self.call_of(call))).and_then(|c| c.site);
        let slots = site.iter().flat_map(|s| s.project_callees()).map(|bc| {
            (bc.callee.module == self.key.module)
                .then(|| self.u.cx.index.summary(&bc.callee))
                .flatten()
                .and_then(|s| s.return_origin_facts().returned.held_in.as_ref())
        });
        let Some(Some(slot)) = slots.reduce(|a, b| a.filter(|_| a == b)) else {
            return Vec::new();
        };
        let call_at = (b, i as usize);
        let may_be = self.may_be(root);
        let stores: Vec<&(BlockId, usize)> = (may_be.iter())
            .filter_map(|v| removals.stores.get(v))
            .flatten()
            .collect();
        let found = (removals
            .removals
            .get(&(slot.global.as_str(), slot.key.as_str()))
            .into_iter())
        .flatten()
        .filter(|at| {
            self.runs_before(call_at, **at)
                && stores.iter().all(|s| self.runs_before(**at, **s))
                && !self.calls_between(call_at, **at)
        })
        .copied()
        .collect::<Vec<_>>();
        // What the other functions of the module and other modules do with the global, asked
        // only for a removal that frees the result here.
        if found.is_empty()
            || self.u.shared_items().holds(&slot.global, &slot.key)
            || self.u.filled_elsewhere(&slot.global)
        {
            return Vec::new();
        }
        found
    }

    /// The values that may hold the object `root` holds: `root` and the copies, phis, casts, and
    /// in-place operators it flows into (`kept = items if archive else None`, `cast(list,
    /// items)`, [`Source::Same`]).
    fn may_be(&self, root: VarId) -> FxHashSet<VarId> {
        let mut out = FxHashSet::default();
        let budget = Budget::of_function("conditional_ownership::FnCheck::may_be", self.f);
        let next = |v: VarId, next: &mut Vec<VarId>| {
            next.extend(self.shape.readers(v).iter().filter_map(|u| match *u {
                Use::Phi(b, i) => Some(self.f.block(b).phis[i as usize].dst),
                Use::Inst(b, i) => {
                    let inst = &self.f.block(b).insts[i as usize];
                    match self.source(inst) {
                        Source::Same(s) if s == v => inst.kind.dst(),
                        _ => None,
                    }
                }
                Use::Terminator(_) => None,
            }));
        };
        // One step per value: the walk ends within the budget of the function.
        let _ = reach(&budget, [root], next, |v| {
            out.insert(v);
            Step::<()>::Expand
        });
        out
    }

    /// Whether a call of a project function may run after the call at `call` and before the
    /// removal at `removal`, on a path that does not make the call again: it may rebind the
    /// global the removal reads and keep the old object (`reload()`), or keep the result
    /// elsewhere, so that the removal leaves the result held. The call runs before the removal
    /// on every path, so such a path stays in the blocks the call's block dominates: a walk
    /// back from the removal that stops at the call's block. A walk too long for the budget
    /// answers yes.
    fn calls_between(&self, call: (BlockId, usize), removal: (BlockId, usize)) -> bool {
        let project_call = |inst: &Inst| {
            CallInst::of(&inst.kind).is_some()
                && (self.sites_at(inst.span).iter()).any(|s| !s.project_callees().is_empty())
        };
        let budget = Budget::of_function("conditional_ownership::FnCheck::calls_between", self.f);
        let preds = |b: BlockId, out: &mut Vec<BlockId>| {
            let live = (self.shape.preds(b).iter()).filter(|p| self.live.edge(**p, b));
            out.extend(live.filter(|_| b != call.0));
        };
        let walked = reach(&budget, [removal.0], preds, |b| {
            let insts = &self.f.block(b).insts;
            let from = if b == call.0 { call.1 + 1 } else { 0 };
            let to = if b == removal.0 {
                removal.1
            } else {
                insts.len()
            };
            if insts[from..to].iter().any(project_call) {
                Step::Stop(())
            } else {
                Step::Expand
            }
        });
        walked.open_means(Some(())).is_some()
    }

    fn report(&self, out: &mut Vec<Diagnostic>) {
        self.report_erased_causes(out);
        let mut stores: Vec<(Span, &'a str, &Own)> = Vec::new();
        let mut changes: Vec<(Change, &Own)> = Vec::new();
        let mut settled: FxHashSet<&Own> = FxHashSet::default();
        // Where the function changes a parameter's object itself, which nothing else may be.
        let mut param_changes: Vec<(&Borrow, (BlockId, usize))> = Vec::new();
        let mut at: FxHashMap<Span, (BlockId, usize)> = FxHashMap::default();
        // Per project call result (by copy root), the removals of the item its callees keep it
        // in that run after the call: found once.
        let removals = OnceCell::new();
        let releases: RefCell<FxHashMap<VarId, Vec<(BlockId, usize)>>> = RefCell::default();
        let released = |v: VarId, at: (BlockId, usize)| {
            let root = self.shape.copy_root(v);
            let mut releases = releases.borrow_mut();
            let found = releases.entry(root).or_insert_with(|| {
                self.releases(root, removals.get_or_init(|| self.slot_removals()))
            });
            found.iter().any(|r| self.runs_before(*r, at))
        };
        for block in self.f.blocks.iter().filter(|b| self.live.block(b.id)) {
            for (i, inst) in block.insts.iter().enumerate() {
                let conditional =
                    |v: VarId, o: &Own| o.is_conditional() && !released(v, (block.id, i));
                if let Some((attr, _, o)) =
                    self.self_store(inst).filter(|(_, v, o)| conditional(*v, o))
                {
                    stores.push((inst.span, attr, o));
                }
                settled.extend(self.settled(inst));
                for change in self.changes(inst) {
                    let Some(o) = self.own.get(&change.var) else {
                        continue;
                    };
                    if conditional(change.var, o) {
                        at.entry(change.span).or_insert((block.id, i));
                        changes.push((change, o));
                    } else if let Some(p) = o.only_param().filter(|_| change.via.is_empty()) {
                        param_changes.push((p, (block.id, i)));
                    }
                }
            }
        }
        // A change that runs after the function has changed the parameter's object itself on
        // every path changes nothing the caller would not see changed anyway.
        let changed_before = |p: &Borrow, at: (BlockId, usize)| {
            (param_changes.iter()).any(|&(q, before)| q == p && self.runs_before(before, at))
        };
        let stored: FxHashSet<&Own> = stores.iter().map(|(_, _, o)| *o).collect();
        // One report per value, at its first change; a settled value or a memo is never one.
        changes.sort_by_key(|(c, _)| (c.span.start, c.span.end));
        let mut reported: FxHashSet<&Own> = settled.clone();
        for (change, o) in changes {
            // Removing from an empty new object does nothing: the paths agree. A conditional
            // expression changed in place (`(a if c else b).append(x)`) picks the container on
            // purpose.
            let picked = self
                .f
                .var_name(change.var)
                .is_some_and(|n| n.starts_with(".ifexpr"));
            if !o.borrows() && !stored.contains(o)
                || o.borrow().is_memo()
                || change.removes && o.new.is_some_and(|n| n.empty)
                || picked
                || o.only_param()
                    .is_some_and(|p| changed_before(p, at[&change.span]))
                || !reported.insert(o)
            {
                continue;
            }
            let (what, shown) = match self.f.var_name(change.var) {
                Some(n) if !n.starts_with('.') => (KeyText::from(n), text!["`", n, "`"]),
                _ if self.slots.read(change.var).is_some() => {
                    let what = self.text_at(self.defs[&change.var].span);
                    (what.clone(), text!["`", what, "`"])
                }
                _ => (KeyText::from("a value"), Text::from("a value")),
            };
            self.u.cx.emit(
                out,
                "MUT112",
                self.u.unit,
                change.span,
                &self.key.qualname,
                what,
                text![
                    format!("`{}` changes ", self.key.qualname),
                    shown,
                    format!(
                        " in place, which is a new object on one path and {} on another",
                        o.borrow().describe()
                    )
                ],
                Some(COPY_FIRST.to_owned()),
                &change.via,
            );
        }
        stores.sort_by_key(|(span, _, _)| (span.start, span.end));
        for (span, attr, o) in stores {
            if reported.contains(o) || is_memo_name(attr) || o.borrow().is_memo() {
                continue;
            }
            let Some((changer, related)) = self.changer_of(attr) else {
                continue;
            };
            reported.insert(o);
            if let Some(d) = self.u.cx.emit(
                out,
                "MUT112",
                self.u.unit,
                span,
                &self.key.qualname,
                format!("self.{attr}"),
                format!(
                    "`{}` stores in `self.{attr}` a value that is a new object on one path and {} on another, and `{changer}` changes it in place",
                    self.key.qualname,
                    o.borrow().describe()
                ),
                Some(STORE_A_COPY.to_owned()),
                &[],
            ) {
                d.related.extend(related);
            }
        }
    }

    /// The source text at `span`, on one line.
    fn text_at(&self, span: Span) -> KeyText {
        self.u.cx.excerpt(&self.u.unit.input.path, span)
    }

    /// The text of the value `v`: its name, or the expression defining it.
    fn text_of(&self, v: VarId) -> KeyText {
        match self.f.var_name(v) {
            Some(n) if !n.starts_with('.') => n.into(),
            _ => (self.defs.get(&v)).map_or_else(|| "a value".into(), |d| self.text_at(d.span)),
        }
    }

    /// `raise X from Y` (Y not `X.__cause__`) where X is a new object on one path and a caught
    /// exception on another: on that path the raise replaces the cause of the exception the
    /// raiser and the handlers outside hold. An `is` test on the way that found X is not the
    /// caught exception (`if (x := wrap(e)) is e: raise`) leaves that path out.
    ///
    /// The `is` tests are indexed by the copy root of each side, and whether a test's `differs`
    /// side dominates the raise is one lookup in the dominator tree; the tests the raises read
    /// spend the function's budget, and a raise past it is not reported.
    fn report_erased_causes(&self, out: &mut Vec<Diagnostic>) {
        let mut dominators = None;
        let mut tests: Option<TestsBySide> = None;
        let budget = Budget::of_function("MUT112 erased causes", self.f);
        let raises = self.f.raises.iter().filter_map(|&(b, cause)| {
            match (&self.f.block(b).terminator, cause, self.live.block(b)) {
                (Terminator::Raise(Some(x)), Some(cause), true) => Some((b, *x, cause)),
                _ => None,
            }
        });
        for (b, x, cause) in raises {
            let root = self.shape.copy_root(x);
            let keeps = match self.defs.get(&self.shape.copy_root(cause)).map(|i| &i.kind) {
                Some(InstKind::AttrLoad { obj, attr, .. }) => {
                    attr == "__cause__" && self.shape.copy_root(*obj) == root
                }
                _ => false,
            };
            let Some(mut o) = self.own.get(&x).cloned().filter(|_| !keeps) else {
                continue;
            };
            let (tests, by_side) = tests.get_or_insert_with(|| {
                // A test rules a value out where only its `differs` edge enters.
                let tests: Vec<IdentityTest> = (self.identity_tests().into_iter())
                    .filter(|t| self.shape.preds(t.differs) == [t.at])
                    .collect();
                let mut by_side: FxHashMap<VarId, Vec<usize>> = FxHashMap::default();
                for (i, t) in tests.iter().enumerate() {
                    let (lhs, rhs) = (self.shape.copy_root(t.lhs), self.shape.copy_root(t.rhs));
                    by_side.entry(lhs).or_default().push(i);
                    if rhs != lhs {
                        by_side.entry(rhs).or_default().push(i);
                    }
                }
                (tests, by_side)
            });
            let dominators = dominators.get_or_insert_with(|| {
                DominatorTree::over(&self.shape, |p, b| self.live.edge(p, b))
            });
            let of_root = by_side.get(&root).map_or(&[][..], Vec::as_slice);
            if !budget.take(of_root.len()) {
                continue;
            }
            for t in of_root.iter().map(|&i| &tests[i]) {
                if !dominators.dominates(t.differs, b) {
                    continue;
                }
                let other = if self.shape.copy_root(t.lhs) == root {
                    t.rhs
                } else {
                    t.lhs
                };
                if let Some(not) = self.own.get(&other) {
                    o = o.other_than(not);
                }
            }
            let Some(borrow @ Borrow::Caught(caught)) =
                o.borrowed.as_ref().filter(|_| o.new.is_some())
            else {
                continue;
            };
            let what = self.text_of(x);
            let span = self.f.block(b).term_span.unwrap_or(self.f.span);
            self.u.cx.emit(
                out,
                "MUT112",
                self.u.unit,
                span,
                &self.key.qualname,
                what.clone(),
                text![
                    format!("`{}` raises `", self.key.qualname),
                    what,
                    "` from `",
                    self.text_of(cause),
                    format!(
                        "`, which is a new object on one path and {} on another: there the raise replaces the cause of `{caught}` and hides its context",
                        borrow.describe(),
                    )
                ],
                Some(KEEP_THE_CAUSE.to_owned()),
                &[],
            );
        }
    }

    /// The first method of the class family (and where it does it) that changes the object
    /// `self.<attr>` holds in place, directly or through the functions it calls.
    fn changer_of(
        &self,
        attr: &str,
    ) -> Option<(String, Option<heki_diagnostics::RelatedLocation>)> {
        let cx = self.u.cx;
        let class = format!(
            "{}.{}",
            self.u.unit.input.module_name,
            self.f.owner_class_qualname.as_deref()?
        );
        let mut related: FxHashSet<String> = cx
            .decls
            .subclasses_of(&class, Asker::Tests)
            .into_iter()
            .collect();
        related.extend(cx.decls.ancestors_of(&class));
        related.insert(class.clone());
        let in_place = |s: &EffectSummary| {
            s.typed_field_writes.iter().any(|w| {
                w.attr == attr && IN_PLACE.contains(&w.kind) && related.contains(&w.class_qualname)
            })
        };
        let mut family = self.u.classes.family(cx.decls, &class);
        family.sort_by(|a, b| a.key.cmp(&b.key));
        let m = family
            .into_iter()
            .find(|m| cx.index.summary(&m.key).is_some_and(in_place))?;
        let site = cx
            .index
            .files
            .get(m.path)
            .and_then(|f| f.local_functions.get(&m.key))
            .and_then(|s| {
                s.typed_field_write_sites.iter().find(|w| {
                    w.attr == attr
                        && IN_PLACE.contains(&w.kind)
                        && related.contains(&w.class_qualname)
                })
            })
            .map(|w| {
                cx.related_at(
                    m.path,
                    w.place.span,
                    format!("`{}` changes `self.{attr}` in place", m.key.qualname),
                )
            });
        Some((m.key.qualname.clone(), site))
    }
}

fn join_opt(a: Option<Own>, b: Option<Own>) -> Option<Own> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.join(&b)),
        (a, b) => a.or(b),
    }
}

/// Whether the facts of `callee` that run at `site` change the container bound to its
/// parameter `pos` in place (`mutated_param_paths` entry `""`), not only an attribute or the
/// objects below it, through an implementation the call binding `bc` can run.
fn changes_itself(
    facts: &EffectSummary,
    callee: &EffectSummary,
    site: &CallSite,
    bc: &BoundCallee,
    pos: usize,
) -> bool {
    u8::try_from(pos)
        .ok()
        .is_some_and(|p| param_change_at(facts, callee, p, "", site, bc))
}

/// The `is` / `is not` comparison a branch condition `cond` is, through `not` and copies:
/// whether the condition is true when its operands are the same object, and the operands. Each
/// value the walk passes keeps its answer in `known`, so a chain of copies is walked once for
/// all the branches on it. The walk ends: it follows values that instructions define, and a
/// cycle of values passes through a phi (`heki_ir` keeps the phi of a loop no path enters rather
/// than close its copies into a cycle).
fn identity_condition(
    defs: &FxHashMap<VarId, &Inst>,
    cond: VarId,
    known: &mut FxHashMap<VarId, Option<(bool, VarId, VarId)>>,
) -> Option<(bool, VarId, VarId)> {
    // The values passed on the way to an answer, and whether each negates the one it reads.
    let mut passed: Vec<(VarId, bool)> = Vec::new();
    let mut cur = cond;
    let mut answer = loop {
        if let Some(answer) = known.get(&cur) {
            break *answer;
        }
        match defs.get(&cur).map(|i| &i.kind) {
            Some(InstKind::UnaryOp {
                op: UnaryOpKind::Not,
                operand,
                ..
            }) => {
                passed.push((cur, true));
                cur = *operand;
            }
            Some(InstKind::Copy { src, .. }) => {
                passed.push((cur, false));
                cur = *src;
            }
            Some(InstKind::Compare { op, lhs, rhs, .. }) => {
                break match op {
                    CompareOpKind::Is => Some((true, *lhs, *rhs)),
                    CompareOpKind::IsNot => Some((false, *lhs, *rhs)),
                    _ => None,
                };
            }
            _ => break None,
        }
    };
    known.insert(cur, answer);
    for (v, negates) in passed.into_iter().rev() {
        if negates {
            answer = answer.map(|(same, lhs, rhs)| (!same, lhs, rhs));
        }
        known.insert(v, answer);
    }
    answer
}

/// Whether the new object `kind` makes starts empty: an empty display, or a container
/// constructor called without arguments (`defaultdict(list)` with its factory only).
fn starts_empty(kind: &InstKind) -> bool {
    match kind {
        InstKind::AllocBuiltin { elems, .. } => elems.is_empty(),
        InstKind::DictLiteral { entries, .. } => entries.is_empty(),
        InstKind::Call {
            callee,
            args,
            kwargs,
            ..
        } => {
            let name = callee.rsplit('.').next().unwrap_or(callee);
            kwargs.is_empty()
                && match name {
                    "list" | "dict" | "set" | "OrderedDict" | "Counter" | "deque" => {
                        args.is_empty()
                    }
                    "defaultdict" => args.len() <= 1,
                    _ => false,
                }
        }
        _ => false,
    }
}
