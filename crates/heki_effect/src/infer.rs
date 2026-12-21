//! Receiver typing of one function (Advisory lane): a forward fixpoint over the SSA-CFG in
//! reverse postorder, repeated until no variable's type changes.
//!
//! Every variable starts unset: no value reaches it yet. A value that never arrives (a local read
//! before any assignment on that path, `None`, an item of an empty display) leaves what is
//! computed from it unset. Displays, the items added to a local container, and phis skip unset
//! values, so a variable rebound in a loop (`node = node.parent`) or assigned on some paths only
//! (a walrus in `and` / `or`) has the type of the values that reach it. A type only grows (the
//! new one is joined with the old), and classes and nesting depth are bounded, so the fixpoint
//! ends; a function without loops needs one pass, or two when a child scope it builds reads a
//! closure cell the function binds later.
//!
//! Types come from parameter, local, attribute, and return annotations (with the arguments of
//! generic containers and holders), constructors, constants, imports, `type(obj)`, and an
//! instance's own namespace (`obj.__dict__`, `vars(obj)`); they flow through
//! copies, the augmented assignments that change a built-in container in place (`xs += ys`
//! gives `xs`), attributes, calls, and the items of containers: iteration, subscripts,
//! unpacking, `dict` views and `get` / `pop`, the builtins that wrap an iterable (`enumerate`,
//! `zip`, `reversed`, `sorted`, `iter`, `next`, `list`, `tuple`, `set`, `frozenset`, `dict`,
//! `filter`, `itertools.chain`), displays, and the items added to a local container
//! (comprehensions build theirs that way). A comprehension or generator expression with a scope of its own iterates
//! the value its enclosing function hands it, and a nested scope reads the closure cells of the
//! functions enclosing it, so those functions are inferred first.
//!
//! A call of a value the function makes returns what the call written there would: a bound
//! method (`m = obj.method`) what `obj.method(...)` does, a lambda the value of its body, and a
//! `functools.partial` object what its callable does given the arguments it holds first. An
//! await gives a coroutine's result, or a future's where the call making it hands back what a
//! callable returns: `await asyncio.to_thread(f, x)` gives what `f(x)` does.

use crate::invokes;
use crate::ownership::CASTS;
use crate::partial::Partial;
use crate::resolver::stores::{CLASS_FIRST_METHODS, Read};
use crate::resolver::{
    self, BoundArg, CalledThrough, Callee, CopyMade, FieldHeld, InstReach, LocalNames, LookupOn,
    PatternGet, ProjectDecls, ReachedMethod, SubscriptRead, TypeCtx, TypePredicate, Val,
};
use crate::stub_types::{self, Index, Overloads};
use crate::types::{
    Added, Args, Change, Container, Elem, Excluded, Getter, Held, HeldKeywords, Obj, Opening,
    Operands, Ty,
};
use heki_ast::Span;
use heki_ir::walk::{
    And, Answer, Budget, Def, Facts, FnShape, Join, Sparse, Use, Visit, fixpoint, reach,
};
use heki_ir::{
    BinOpKind, BlockId, BuiltinKind, CompareOpKind, ConstLiteral, DictEntry, FunctionId,
    FunctionKind, Inst, InstKind, IrFunction, ModuleIr, PatternShape, PatternTest, PhiNode,
    Terminator, UnaryOpKind, VarId,
};
use heki_kb::{ArgFact, ResultOf};
use rustc_hash::{FxHashMap, FxHashSet};
use std::cell::{Cell, OnceCell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;
use var_map::VarMap;

mod var_map;

/// The arguments a call passes, as written (for the catalog's argument cases).
#[derive(Clone, Copy, Default)]
pub(crate) struct Passed<'c> {
    args: &'c [VarId],
    kwargs: &'c [(Option<String>, VarId)],
    star_from: Option<u8>,
    /// The call's arguments are not followed (a partial object's bound ones shift them), so
    /// each is unknown, not omitted.
    unknown: bool,
}

impl<'c> Passed<'c> {
    /// A call whose arguments cannot be followed: the catalog's argument cases read each as
    /// an unknown one.
    fn unknown() -> Self {
        Self {
            unknown: true,
            ..Self::default()
        }
    }

    /// A call passing `args` by position, unpacking from position `star_from`, and `kwargs`.
    pub(crate) fn new(
        args: &'c [VarId],
        kwargs: &'c [(Option<String>, VarId)],
        star_from: Option<u8>,
    ) -> Self {
        Self {
            args,
            kwargs,
            star_from,
            unknown: false,
        }
    }

    /// A call passing `args` by position and nothing else.
    fn positional(args: &'c [VarId]) -> Self {
        Self {
            args,
            ..Self::default()
        }
    }

    /// The argument the call binds to the parameter at `position` of the callee (past a bound
    /// receiver): the positional argument there, before any `*` unpacking; else, when nothing is
    /// unpacked by position, a keyword argument for which `names_param` holds (a `**` mapping
    /// could bind the parameter only where no written keyword does). `None` when the callee's
    /// default may fill it.
    pub(crate) fn bound_argument(
        &self,
        position: usize,
        names_param: impl Fn(&str) -> bool,
    ) -> Option<VarId> {
        // `star_from` is the index of a starred argument in `args`, so a position before it is a
        // written positional one.
        if self.star_from.is_some_and(|s| position >= usize::from(s)) {
            return None;
        }
        if let Some(&argument) = self.args.get(position) {
            return Some(argument);
        }
        self.kwargs
            .iter()
            .find_map(|(name, v)| names_param(name.as_deref()?).then_some(*v))
    }

    /// The overloads of a library function the call may run.
    fn overloads(&self) -> Overloads {
        if self.unknown || self.star_from.is_some() || !self.kwargs.is_empty() {
            return Overloads::Every;
        }
        Overloads::Positions(self.args.len())
    }

    /// What the call binds to the parameter at position `index` that `keyword` also names
    /// ([`resolver::bound_arg`]).
    fn bound(&self, index: u8, keyword: Option<&str>) -> BoundArg {
        resolver::bound_arg(
            self.args,
            self.kwargs,
            self.star_from,
            (Some(index), keyword),
        )
    }
}

/// What `of` gives of the argument `bound` binds: no item when nothing binds the parameter (a
/// container built empty, as from an empty display), unknown when unpacking may.
fn bound_elem(bound: BoundArg, of: impl FnOnce(VarId) -> Elem) -> Elem {
    match bound {
        BoundArg::Var(a) => of(a),
        BoundArg::Unbound => Elem::Empty,
        BoundArg::Unpacked => Elem::Unknown,
    }
}

/// What the fixpoint knows about a variable.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Fact {
    /// No value reaches it (yet).
    Unset,
    Known(Ty),
    Unknown,
}

impl Fact {
    /// The fact of a value that is either fact, the types joined as `cx` knows the project
    /// ([`TypeCtx::join`]).
    fn join(&self, other: &Fact, cx: &TypeCtx<'_>) -> Fact {
        match (self, other) {
            (Fact::Unset, f) | (f, Fact::Unset) => f.clone(),
            (Fact::Known(a), Fact::Known(b)) => cx.join(a, b).map_or(Fact::Unknown, Fact::Known),
            _ => Fact::Unknown,
        }
    }

    /// The fact as the item of a container (an unset value adds no item).
    fn elem(&self) -> Elem {
        match self {
            Fact::Unset => Elem::Empty,
            Fact::Known(t) => Elem::Of(t.clone()),
            Fact::Unknown => Elem::Unknown,
        }
    }

    /// The fact as a transfer's result.
    fn as_step(&self) -> Step {
        match self {
            Fact::Unset => Err(Pending),
            Fact::Known(t) => Ok(Some(t.clone())),
            Fact::Unknown => Ok(None),
        }
    }
}

/// The classes `isinstance`'s second argument names when it has type `t`: a class, or a tuple
/// of classes (sorted, deduplicated), each named canonically; and whether one of them is only one
/// candidate of what the argument holds (a class read through an import name another module
/// stores into, [`Ty::opened`]).
fn isinstance_classes(project: &ProjectDecls, t: &Ty) -> Option<(Vec<String>, bool)> {
    let class = |t: &Ty| match t.through_open() {
        Ty::Ref(c) => project
            .declared_ty(&Ty::inst(c.as_str()))
            .and_then(|t| t.obj().map(|o| o.class.clone())),
        _ => None,
    };
    let (mut out, open) = match t {
        Ty::Inst(Obj {
            args: Args::Tuple(es),
            ..
        }) => {
            let classes = (es.iter())
                .map(|e| match e {
                    Elem::Of(t) => class(t),
                    Elem::Empty | Elem::Unknown => None,
                })
                .collect::<Option<Vec<_>>>()?;
            (
                classes,
                es.iter().any(|e| matches!(e, Elem::Of(t) if t.is_open())),
            )
        }
        t => (vec![class(t)?], t.is_open()),
    };
    out.sort();
    out.dedup();
    Some((out, open))
}

/// The classes a [`TypePredicate`] being `truth` tests, each named canonically (sorted,
/// deduplicated), as `isinstance` with them would: `None` when `T` names anything but instances.
/// Where it is false, also `None` when `T` names a type alias of another module
/// ([`ProjectDecls::declared_ty_with`] without names): the alias may give the class type
/// arguments, and a false `TypeIs[Box[int]]` leaves a `Box[str]`.
fn predicate_classes(
    project: &ProjectDecls,
    p: &TypePredicate,
    truth: bool,
) -> Option<Vec<String>> {
    let mut out = Vec::new();
    if let Some(t) = &p.tested {
        let t = project.declared_ty_with(t, truth, resolver::Asker::Production)?;
        if t.members().is_empty() {
            return None;
        }
        out.extend(t.members().iter().map(|o| o.class.clone()));
    }
    if p.none {
        out.push("builtins.NoneType".to_owned());
    }
    out.sort();
    out.dedup();
    Some(out)
}

/// The name the class object `callee` is read under, `named` giving what a name holds: a
/// global of the function's module, what an import or a class statement in the function binds,
/// or a member of a module.
fn class_read<'n>(
    cx: &TypeCtx<'_>,
    shape: &FnShape<'_>,
    callee: VarId,
    named: impl Fn(VarId) -> Option<&'n str>,
) -> Option<String> {
    match &shape.inst(shape.copy_root(callee))?.kind {
        InstKind::LoadGlobal { name, .. } | InstKind::LoadName { name, .. } => {
            Some(format!("{}.{name}", cx.module_name()))
        }
        InstKind::Import { .. } | InstKind::MakeClosure { .. } => named(callee).map(str::to_owned),
        InstKind::AttrLoad { obj, attr, .. } => named(*obj)
            .filter(|m| cx.project.module(m).is_some())
            .map(|module| format!("{module}.{attr}")),
        _ => None,
    }
}

/// Whether a call of the name `read` makes an instance of exactly the class `made`: the name
/// holds it whenever it is read ([`ProjectDecls::exact_value`]), and the class constructs
/// exactly ([`ProjectDecls::constructs_exactly`]).
fn names_exactly(cx: &TypeCtx<'_>, read: &str, made: &str) -> bool {
    cx.project.exact_value(read, cx.asker()).as_deref() == Some(made)
        && cx.project.constructs_exactly(made, cx.asker())
}

/// The variables of `f` holding an instance of exactly their class: the result of calling a
/// project class by the name it is defined under (read as a global, imported, or as a member of
/// its module), which makes one of that class and of no subclass when the class constructs
/// exactly ([`ProjectDecls::constructs_exactly`]), and the copies of that result typed with the
/// same class. The name read must hold the class whenever it is read
/// ([`ProjectDecls::canonical_value`]): not when a module on the way binds it again (`global
/// Base; Base = Sub` in a function, a module-level store, a star import that may bind it). A
/// class object that may be a subclass (`cls(...)`, an attribute holding a class) constructs no
/// exact instance, nor does a function returning one; a value that leaves the function (a
/// store, a return, an item of a container) is typed again where it is read. A value bound on
/// several paths holds an instance of exactly a class each path binding one constructs so
/// ([`joined_exact_classes`]).
fn exact_instances(
    f: &IrFunction,
    shape: &FnShape<'_>,
    facts: &[Fact],
    cx: &TypeCtx<'_>,
) -> ExactInstances {
    let project = cx.project;
    let fact = |v: VarId| &facts[v.0 as usize];
    let instance_class = |v: VarId| match fact(v) {
        Fact::Known(Ty::Inst(o)) => Some(o.class.as_str()),
        _ => None,
    };
    let named = |v: VarId| match fact(v) {
        Fact::Known(Ty::Ref(name)) => Some(name.as_str()),
        _ => None,
    };
    let module_named = |v: VarId| named(v).filter(|m| project.module(m).is_some());
    let mut made: FxHashMap<VarId, &str> = FxHashMap::default();
    // The instances of a class outside the project its name constructs: no project class's.
    let mut foreign: FxHashSet<VarId> = FxHashSet::default();
    for inst in f.blocks.iter().flat_map(|b| &b.insts) {
        let (dst, class) = match &inst.kind {
            InstKind::Call {
                dst,
                callee_var: Some(c),
                is_awaited: false,
                ..
            } => {
                let Fact::Known(Ty::Ref(fqn)) = fact(*c) else {
                    continue;
                };
                let class = project.canonical(fqn);
                if instance_class(*dst) == Some(class.as_str()) && !project.is_project_class(&class)
                {
                    foreign.insert(*dst);
                }
                // The name the callee is read under: a global of the function's module, what
                // an import in the function binds, or a member of a module.
                let Some(read) = class_read(cx, shape, *c, named) else {
                    continue;
                };
                let Some(class) = instance_class(*dst) else {
                    continue;
                };
                if project.canonical(fqn) != class || !names_exactly(cx, &read, class) {
                    continue;
                }
                (*dst, class)
            }
            InstKind::MethodCall {
                dst,
                recv,
                method,
                is_awaited: false,
                ..
            } => {
                if let (Fact::Known(Ty::Ref(module)), Some(class)) =
                    (fact(*recv), instance_class(*dst))
                    && !project.is_project_class(class)
                    && project.canonical(&format!("{module}.{method}")) == class
                {
                    foreign.insert(*dst);
                }
                let (Some(module), Some(class)) = (module_named(*recv), instance_class(*dst))
                else {
                    continue;
                };
                if !names_exactly(cx, &format!("{module}.{method}"), class) {
                    continue;
                }
                (*dst, class)
            }
            _ => continue,
        };
        made.insert(dst, class);
    }
    if made.is_empty() {
        return ExactInstances::default();
    }
    let joined = joined_exact_classes(f, shape, facts, (&made, &foreign), project);
    let mut out = ExactInstances::default();
    for v in (0u32..).take(facts.len()).map(VarId) {
        let root = shape.copy_root(v);
        match fact(v) {
            Fact::Known(Ty::Inst(o)) => {
                let class = o.class.as_str();
                let exact = match joined.get(&root) {
                    Some(classes) => classes[..] == [class],
                    None => made.get(&root) == Some(&class),
                };
                if exact {
                    out.vars.insert(v);
                }
            }
            Fact::Known(Ty::Union(_)) => {
                if let Some(classes) = joined.get(&root).filter(|c| !c.is_empty()) {
                    let classes = classes.iter().map(|c| (*c).to_owned()).collect();
                    out.members.insert(v, classes);
                }
            }
            _ => {}
        }
    }
    out
}

/// The variables holding an instance of exactly their class ([`exact_instances`]), and those
/// holding an instance of one of several classes, some exactly.
#[derive(Default)]
struct ExactInstances {
    vars: FxHashSet<VarId>,
    /// The classes of the union a variable holds that it holds an instance of exactly
    /// ([`Inferred::exact_members`]).
    members: FxHashMap<VarId, Box<[String]>>,
}

/// For each phi of `f`, the classes it holds an instance of exactly: those an input binds
/// exactly (`made`, through copies) where no input may bind an instance of the class otherwise,
/// one of it or of a base of it (an input of the class or a base as declared, narrowed or
/// joined, or of unknown class). An instance of a class outside the project its name constructs
/// (`foreign`) is no project class's. A value bound on several paths holds what each path
/// binds, so a member of the union it holds keeps the exact class its own construction gives.
/// The phis are read once, in reverse postorder, so a phi joining an earlier one takes its
/// classes. One joining a phi a loop carries back, read later, takes its declared classes.
fn joined_exact_classes<'f>(
    f: &IrFunction,
    shape: &FnShape<'_>,
    facts: &'f [Fact],
    (made, foreign): (&FxHashMap<VarId, &'f str>, &FxHashSet<VarId>),
    project: &ProjectDecls,
) -> FxHashMap<VarId, Vec<&'f str>> {
    // The classes of the instances a value may be; `None` for a value of unknown class.
    let classes_of = |v: VarId| -> Option<&'f [Obj]> {
        match &facts[v.0 as usize] {
            Fact::Known(Ty::Inst(o)) => Some(std::slice::from_ref(o)),
            Fact::Known(Ty::Union(os)) => Some(os),
            other => (!matches!(other, Fact::Unknown)).then_some(&[][..]),
        }
    };
    let mut joined: FxHashMap<VarId, Vec<&'f str>> = FxHashMap::default();
    for b in shape.rpo() {
        for phi in &f.block(*b).phis {
            // Each input's classes, each with whether the input is an instance of exactly it.
            let inputs: Vec<Option<Vec<(&str, bool)>>> = (phi.incoming.iter())
                .map(|(_, x)| {
                    let root = shape.copy_root(*x);
                    let exact = (joined.get(&root).map(Vec::as_slice))
                        .or_else(|| made.get(&root).map(std::slice::from_ref))
                        .unwrap_or_default();
                    let made_here = foreign.contains(&root) || made.contains_key(&root);
                    let classes = classes_of(*x)?.iter().map(|o| o.class.as_str());
                    let held = classes.filter(|c| !made_here || exact.contains(c));
                    Some(held.map(|c| (c, exact.contains(&c))).collect())
                })
                .collect();
            let exact: Vec<&'f str> = (classes_of(phi.dst).unwrap_or_default().iter())
                .map(|o| o.class.as_str())
                .filter(|class| {
                    let line = project.lineage(class);
                    // `object` and `Any` are bases of every class.
                    let base =
                        |c: &str| resolver::of_any_class(c) || line.mro.iter().any(|m| m == c);
                    let otherwise = |(c, exact): &(&str, bool)| !exact && base(c);
                    let constructed = |(c, exact): &(&str, bool)| *exact && c == class;
                    inputs
                        .iter()
                        .all(|i| i.as_ref().is_some_and(|i| !i.iter().any(otherwise)))
                        && inputs.iter().flatten().flatten().any(constructed)
                })
                .collect();
            joined.insert(phi.dst, exact);
        }
    }
    joined
}

/// Whether the annotated type `t` declares instances, or class objects (`type[C]`), of classes
/// that only they and their subclasses pass to `isinstance` ([`ProjectDecls::instance_test_open`]):
/// a parameter so annotated holds one of them (R2).
fn declares_closed_classes(cx: &TypeCtx<'_>, t: &Ty) -> bool {
    let closed = |class: &str| !cx.project.instance_test_open(class, cx.kb);
    match t {
        Ty::Class(class) => closed(class),
        _ => {
            matches!(t, Ty::Inst(_) | Ty::Union(_))
                && !t.is_open()
                && (t.members().iter()).all(|o| closed(&o.class))
        }
    }
}

/// The owner of the walk of [`established_values`].
const ESTABLISHED_OWNER: &str = "heki_effect::infer::established_values";

/// The variables of `f` whose class the code at hand states, never what the inference takes to
/// have flowed into a value: the parameters of `stated` ([`Engine::stated_params`]), a module,
/// class or function a name reads and a name read from one, an instance the function constructs
/// by calling its class by name (`exact`, also an `operator` getter), `super()`, and a copy or a
/// phi of such values alone. What decides the class of any other value (an item of a container,
/// an attribute, what another call returns, a closure cell, a global holding an instance) is
/// code that hands values on, which heki may not follow in full. The greatest such set: a loop
/// passing a value around keeps it. Past the budget only the values decided at once are. Sorted.
fn established_values(
    shape: &FnShape<'_>,
    facts: &[Fact],
    exact: &FxHashSet<VarId>,
    stated: &[VarId],
) -> Box<[VarId]> {
    let f = shape.f;
    let named = |v: VarId| matches!(facts[v.0 as usize], Fact::Known(Ty::Ref(_) | Ty::Class(_)));
    let made = |v: VarId| match &facts[v.0 as usize] {
        Fact::Known(t @ Ty::Inst(_)) => exact.contains(&v) && !t.is_open(),
        Fact::Known(Ty::Super(_) | Ty::Getter(_)) => true,
        _ => false,
    };
    // A value is decided at once, or by the values it follows (a link).
    let mut at_once: Vec<bool> = vec![false; facts.len()];
    let mut link_of: FxHashMap<VarId, usize> = FxHashMap::default();
    let mut links: Vec<(VarId, Vec<VarId>)> = Vec::new();
    for v in (0u32..).take(facts.len()).map(VarId) {
        let kind = match shape.def(v) {
            Def::Param => {
                at_once[v.0 as usize] = stated.contains(&v);
                continue;
            }
            Def::Phi(bb, k) => {
                let incoming = f.block(bb).phis[k as usize].incoming.iter();
                link_of.insert(v, links.len());
                links.push((v, incoming.map(|(_, x)| *x).filter(|x| *x != v).collect()));
                continue;
            }
            _ => shape.inst(v).map(|i| &i.kind),
        };
        let inputs = match kind {
            Some(InstKind::Copy { src, .. }) => vec![*src],
            Some(InstKind::AttrLoad { obj, .. }) if named(v) && named(*obj) => vec![*obj],
            Some(
                InstKind::LoadGlobal { .. } | InstKind::LoadName { .. } | InstKind::Import { .. },
            ) => {
                at_once[v.0 as usize] = named(v);
                continue;
            }
            Some(InstKind::Call { .. } | InstKind::MethodCall { .. }) => {
                at_once[v.0 as usize] = made(v);
                continue;
            }
            _ => continue,
        };
        link_of.insert(v, links.len());
        links.push((v, inputs));
    }
    let readers = |i: usize, out: &mut Vec<usize>| {
        for u in shape.readers(links[i].0) {
            let dst = match *u {
                Use::Inst(b, k) => f.block(b).insts[k as usize].kind.dst(),
                Use::Phi(b, k) => Some(f.block(b).phis[k as usize].dst),
                Use::Terminator(_) => None,
            };
            out.extend(dst.and_then(|d| link_of.get(&d).copied()));
        }
    };
    // A link is visited once, then once per fact an input takes (its first and its loss).
    let most_inputs = links
        .iter()
        .map(|(_, inputs)| inputs.len())
        .max()
        .unwrap_or(0);
    let spec = Sparse {
        nodes: links.len(),
        readers: &readers,
        max_visits: u32::try_from(1 + 2 * most_inputs).unwrap_or(u32::MAX),
    };
    // A must-question: a link not visited yet holds until it is.
    let transfer = |i: usize, known: &Facts<And>| {
        let holds = |v: &VarId| match link_of.get(v) {
            Some(j) => known.get(*j).is_none_or(|a| a.0 == 1),
            None => at_once[v.0 as usize],
        };
        Some(And(u64::from(links[i].1.iter().all(holds))))
    };
    let budget = Budget::of_function(ESTABLISHED_OWNER, f);
    let found = fixpoint(&budget, spec, transfer).map(Facts::into_vec);
    let held = found.open_means(Vec::new());
    let by_link =
        |v: VarId| (link_of.get(&v)).is_some_and(|i| matches!(held.get(*i), Some(Some(And(1)))));
    (0u32..)
        .take(facts.len())
        .map(VarId)
        .filter(|v| at_once[v.0 as usize] || by_link(*v))
        .collect()
}

/// The types of one function's variables.
pub(crate) struct Inferred {
    facts: Vec<Fact>,
    /// The declared types of annotated local names (`x: Model = ...`).
    declared: FxHashMap<String, Ty>,
    /// Scopes nested in the function read its types: it builds comprehension or
    /// generator-expression scopes of its own, or binds closure cells.
    nested_read: bool,
    /// The closure cells the function binds, by name: every value bound to each.
    cells: FxHashMap<String, Fact>,
    /// The types `isinstance` checks give values in the blocks they guard, where they differ
    /// from the value's own, by block and the variable naming the value ([`values_named`])
    /// ([`Narrowed`]). Empty when they give none.
    narrowed: Vec<Narrowed>,
    /// [`Narrowing::value_of`].
    value_of: FxHashMap<VarId, VarId>,
    /// [`Narrowing::tested`].
    tested: FxHashSet<VarId>,
    /// The values an open one flows into, open wherever they are read
    /// ([`open_values::open_values`]).
    open_values: FxHashSet<VarId>,
    /// The closure cells of `cells` the function binds to one of `open_values`: a scope nested
    /// in it reads an open value from them ([`Seed::open_cells`]).
    open_cells: FxHashSet<String>,
    /// The child scopes the function hands an iterable that is open where it makes them
    /// ([`Seed::iterated_open`]).
    open_children: FxHashSet<FunctionId>,
    /// By block, the values whose class a true test decides ([`Certainty`]), also where the
    /// value already has the class.
    decided: Vec<VarMap<()>>,
    /// The variables holding an instance of exactly their class ([`exact_instances`]).
    exact: FxHashSet<VarId>,
    /// The variables whose class the code states ([`established_values`]). Sorted.
    established: Box<[VarId]>,
    /// The variables holding an instance of one of several classes ([`Ty::Union`]), each with
    /// the classes among them it holds an instance of exactly: those every path binding one
    /// constructs so ([`joined_exact_classes`]).
    exact_members: FxHashMap<VarId, Box<[String]>>,
    /// The variables holding the type heki guessed for a parameter (a `lambda-parameters`
    /// pattern's classes, a registration context's), and the copies keeping that type: no
    /// declaration states their classes. Sorted.
    guessed: Box<[VarId]>,
}

/// A value no path binds (`None`) adds no item type.
impl Operands for Inferred {
    fn operand_item(&self, v: VarId) -> Elem {
        self.item_type(v)
    }
}

impl Inferred {
    /// The type of the value `v` holds, as an item ([`Operands::operand_item`]).
    pub(crate) fn item_type(&self, v: VarId) -> Elem {
        self.facts[v.0 as usize].elem()
    }

    /// The fact of the closure cell `name` the function binds.
    fn cell_fact(&self, name: &str) -> Fact {
        self.cells[name].clone()
    }

    /// The declared type of the local name `name`.
    pub(crate) fn declared(&self, name: &str) -> Option<&Ty> {
        self.declared.get(name)
    }

    pub(crate) fn ty(&self, var: VarId) -> Option<&Ty> {
        match &self.facts[var.0 as usize] {
            // A mark that opens nothing counts in what a store binds only ([`Self::stored`]).
            Fact::Known(t) => Some(t.unmarked()),
            Fact::Unset | Fact::Unknown => None,
        }
    }

    /// The variables whose type heki knows ([`Self::ty`]).
    pub(crate) fn typed(&self) -> impl Iterator<Item = (VarId, &Ty)> {
        ((0u32..).map(VarId).take(self.facts.len())).filter_map(|v| Some((v, self.ty(v)?)))
    }

    /// The type of a read in a guarded block, preserving a narrower copy just
    /// as the transfer for an explicit attribute load does.
    pub(crate) fn ty_in(&self, bb: BlockId, var: VarId) -> Option<&Ty> {
        let own = self.ty(var);
        let value = self.value_of.get(&var).copied().unwrap_or(var);
        match (self.narrowed.get(bb.0 as usize)).and_then(|m| Some(&m.get(value)?.0)) {
            None => own,
            Some(None) => None,
            Some(Some(t)) if own.is_some_and(|o| o.join(t).as_ref() == Some(t)) => own,
            Some(Some(t)) => Some(t),
        }
    }

    /// [`Self::ty_in`] where the checks guarding block `bb` narrow `var`, `None` where they do
    /// not.
    pub(crate) fn narrowed_in(&self, bb: BlockId, var: VarId) -> Option<Option<&Ty>> {
        let value = self.value_of.get(&var).copied().unwrap_or(var);
        let narrows = (self.narrowed.get(bb.0 as usize)).is_some_and(|m| m.get(value).is_some());
        narrows.then(|| self.ty_in(bb, var))
    }

    /// The type of the value a store of `var` binds: `None` when no value reaches it (`None`,
    /// on which every call raises), `Some(None)` when its type is unknown.
    pub(crate) fn stored(&self, var: VarId) -> Option<Option<&Ty>> {
        match &self.facts[var.0 as usize] {
            Fact::Unset => None,
            Fact::Known(t) => Some(Some(t)),
            Fact::Unknown => Some(None),
        }
    }

    /// Whether `var` holds a value open in block `bb`: one a true `isinstance` test of a class
    /// another class may pass narrows on a path reaching `bb`, or one such a value flows into
    /// ([`Self::open_values`]) that no true test decides there, as
    /// [`NarrowedVals::certain_val_at`] reads it.
    pub(crate) fn open_in(&self, bb: BlockId, var: VarId) -> bool {
        let value = self.value_of.get(&var).copied().unwrap_or(var);
        let narrowed = (self.narrowed.get(bb.0 as usize)).and_then(|m| m.get(value));
        let decided = (self.decided.get(bb.0 as usize)).is_some_and(|m| m.get(value).is_some());
        narrowed.is_some_and(|(_, c)| *c == Certainty::Open)
            || (self.open_values.contains(&var) && !decided)
    }

    /// The values consumers see of the variables `isinstance` checks narrow, by block.
    pub(crate) fn narrowed_vals(&self) -> NarrowedVals {
        let mut by_value = VarMap::filter_map_each(&self.narrowed, |_, (t, _)| match t {
            Some(t) => Some(Some(t.val()?)),
            None => Some(None),
        });
        let (value_of, tested, opened) = if by_value.iter().all(VarMap::is_empty) {
            by_value.clear();
            // The decisions on open values read a copy as the value it names.
            let value_of = (!self.open_values.is_empty()).then(|| self.value_of.clone());
            (
                value_of.unwrap_or_default(),
                Default::default(),
                Default::default(),
            )
        } else {
            (
                self.value_of.clone(),
                self.tested.clone(),
                VarMap::filter_map_each(&self.narrowed, |_, (_, certainty)| {
                    (*certainty == Certainty::Open).then_some(())
                }),
            )
        };
        let (scope_of, scopes) = VarMap::numbered(&by_value);
        NarrowedVals {
            by_value,
            value_of,
            tested,
            opened,
            open_values: self.open_values.clone(),
            decided: self.decided.clone(),
            established: self.established.clone(),
            scope_of,
            scopes,
            copies_narrowed: FxHashMap::default(),
            steps: OnceCell::new(),
        }
    }

    /// The classes the second argument of each `isinstance(x, C)` call of `f` names, by that
    /// argument ([`Self::isinstance_test`]).
    pub(crate) fn isinstance_args(
        &self,
        f: &IrFunction,
        project: &ProjectDecls,
    ) -> FxHashMap<VarId, Vec<String>> {
        let tests = f.blocks.iter().flat_map(|b| &b.insts);
        (tests.filter_map(|inst| self.isinstance_test(&inst.kind, project)))
            .map(|(_, classes, arg)| (arg, classes))
            .collect()
    }

    /// The value an `isinstance(x, C)` call `kind` tests, the classes its second argument names
    /// ([`isinstance_classes`]), and that argument.
    pub(crate) fn isinstance_test(
        &self,
        kind: &InstKind,
        project: &ProjectDecls,
    ) -> Option<(VarId, Vec<String>, VarId)> {
        let InstKind::Call {
            callee_var: Some(c),
            args,
            ..
        } = kind
        else {
            return None;
        };
        let (&[x, arg, ..], Some(Ty::Ref(n))) = (args.as_slice(), self.ty(*c)) else {
            return None;
        };
        let named = (n == "builtins.isinstance").then(|| self.ty(arg))??;
        Some((x, isinstance_classes(project, named)?.0, arg))
    }

    /// Whether heki guessed the classes `var` holds ([`Inferred::guessed`]).
    pub(crate) fn holds_guess(&self, var: VarId) -> bool {
        self.guessed.binary_search(&var).is_ok()
    }

    /// The values consumers see, by variable: an instance of exactly its class says so.
    pub(crate) fn vals(&self) -> FxHashMap<VarId, Val> {
        (0u32..)
            .take(self.facts.len())
            .filter_map(|i| Some((VarId(i), self.seen_val(VarId(i))?)))
            .collect()
    }

    /// The value consumers see of `var` ([`Self::vals`]): an instance the function constructs
    /// by calling its class by name is exactly that class, also as a member of a union.
    pub(crate) fn seen_val(&self, var: VarId) -> Option<Val> {
        match self.ty(var)?.val()? {
            Val::Inst(class, _) if self.exact.contains(&var) => {
                Some(Val::Inst(class, InstReach::Exact))
            }
            Val::Union(members) => Some(Val::Union(match self.exact_members.get(&var) {
                Some(exact) => members.with_exact(exact),
                None => members,
            })),
            val => Some(val),
        }
    }
}

/// The owner of the steps of [`NarrowedVals::narrows_name`].
const NARROWS_NAME_OWNER: &str = "heki_effect::infer::NarrowedVals::narrows_name";

/// What `isinstance` checks give variables in the blocks they guard, as consumers see it.
pub struct NarrowedVals {
    /// By block and the variable naming the value ([`values_named`]), `None` where the checks
    /// leave its class unknown ([`Narrowed`]). Empty when they give no value.
    by_value: Vec<VarMap<Option<Val>>>,
    /// [`Narrowing::value_of`].
    value_of: FxHashMap<VarId, VarId>,
    /// [`Narrowing::tested`].
    tested: FxHashSet<VarId>,
    /// By block, the values of `by_value` a true test of a class another class may pass narrows
    /// ([`Narrowed`]).
    opened: Vec<VarMap<()>>,
    /// [`Inferred::open_values`].
    open_values: FxHashSet<VarId>,
    /// [`Inferred::decided`].
    decided: Vec<VarMap<()>>,
    /// [`Inferred::established`].
    established: Box<[VarId]>,
    /// [`Self::scope`] of each block.
    scope_of: Vec<usize>,
    /// [`Self::scopes`].
    scopes: usize,
    /// By each copy [`Self::narrows_name`] walked past, whether the name it copies is narrowed
    /// in the block the copy is bound in: the answer for a narrowed copy that no check tests.
    copies_narrowed: FxHashMap<VarId, bool>,
    /// The steps of [`Self::narrows_name`]'s walks, counted once one is asked.
    steps: OnceCell<Budget>,
}

impl NarrowedVals {
    /// What the checks guarding block `bb` give `var`, `Some(None)` when they leave its class
    /// unknown: a check narrows a value, so it narrows every copy of it as well.
    pub(crate) fn get(&self, bb: BlockId, var: VarId) -> Option<Option<&Val>> {
        let value = self.value_of.get(&var).copied().unwrap_or(var);
        let at = self.by_value.get(bb.0 as usize)?;
        at.get(value).map(Option::as_ref)
    }

    /// The value of `var` in block `bb`, where `own` is what it holds before the checks: a
    /// check narrows the value, so a variable whose own class is already within the narrowed
    /// ones keeps it (a copy of the value typed `a: A = x`), and one the checks leave of unknown
    /// class has none, as `Engine::need` does.
    pub fn val_at<'v>(&'v self, bb: BlockId, var: VarId, own: Option<&'v Val>) -> Option<&'v Val> {
        match self.get(bb, var) {
            Some(narrowed) => narrowed.map(|n| own.filter(|own| own.within(n)).unwrap_or(n)),
            None => own,
        }
    }

    /// [`Self::val_at`] for a call that runs one implementation for certain only when the value
    /// is of its class for certain (`MUT114`'s "Every implementation"), `types` giving what each
    /// variable holds before the checks. A true test of classes no other class passes decides the
    /// class ([`Certainty::Decided`]) where the tested value's class before the test is unknown
    /// or established: the narrowing joins the test with that class, which may rest on inference.
    /// Any other value has a class only where the code establishes it
    /// ([`Inferred::established`]), and none where a true `isinstance` test, or a class pattern,
    /// of a class another class may pass narrows it on a path reaching block `bb` ([`Narrowed`]),
    /// or where it is one such a value flows into ([`Inferred::open_values`]). The value left is
    /// one candidate only, as it is before the test.
    pub fn certain_val_at<'v>(
        &'v self,
        bb: BlockId,
        var: VarId,
        types: &'v FxHashMap<VarId, Val>,
    ) -> Option<&'v Val> {
        let value = self.value_of.get(&var).copied().unwrap_or(var);
        let established = |v: VarId| self.established.binary_search(&v).is_ok();
        let own = types.get(&var);
        let decided = (self.decided.get(bb.0 as usize)).is_some_and(|m| m.get(value).is_some());
        if decided && (!types.contains_key(&value) || established(value)) {
            return self.get(bb, var).unwrap_or(own);
        }
        let open = (self.opened.get(bb.0 as usize)).is_some_and(|m| m.get(value).is_some())
            || self.open_values.contains(&var);
        (established(var) && !open)
            .then(|| self.val_at(bb, var, own))
            .flatten()
    }

    /// Whether the checks guarding block `bb` narrow the name `var` binds for a type checker too,
    /// to a known class ([`Self::get`]). A type checker narrows the name a check tests, not the
    /// other names bound to its value, and a name bound to a narrowed one takes the narrowed type:
    /// `var` is a name a check tests, or a copy bound where its source is narrowed so. A copy
    /// bound before the check (`alias = items`, then `isinstance(items, list)`) is not.
    pub(crate) fn narrows_name(&mut self, shape: &FnShape<'_>, bb: BlockId, var: VarId) -> bool {
        let steps = (self.steps).get_or_init(|| Budget::unmetered(NARROWS_NAME_OWNER));
        let (mut bb, mut var) = (bb, var);
        let mut passed = Vec::new();
        // Copies of an SSA variable form a tree, so the walk ends. Each copy passed answers as
        // the walk does.
        let narrows = loop {
            steps.take(1);
            if !matches!(self.get(bb, var), Some(Some(_))) {
                break false;
            }
            if self.tested.contains(&var) {
                break true;
            }
            match shape.defining(var).map(|(at, inst)| (at, &inst.kind)) {
                Some((at, InstKind::Copy { src, .. })) => {
                    if let Some(&known) = self.copies_narrowed.get(&var) {
                        break known;
                    }
                    passed.push(var);
                    (bb, var) = (at, *src);
                }
                _ => break false,
            }
        };
        self.copies_narrowed
            .extend(passed.into_iter().map(|copy| (copy, narrows)));
        narrows
    }

    /// The narrowing scope of block `bb`, below [`Self::scopes`]: blocks share one when the
    /// checks guarding them give every value the same type, so that [`Self::get`] answers alike
    /// in all of them, and the blocks no check narrows a value in share scope 0. A walk reading
    /// the values of the block it is asked in keeps its answers per scope and value, not per
    /// block.
    pub(crate) fn scope(&self, bb: BlockId) -> usize {
        self.scope_of.get(bb.0 as usize).copied().unwrap_or(0)
    }

    /// How many narrowing scopes the function's blocks fall into ([`Self::scope`]).
    pub(crate) fn scopes(&self) -> usize {
        self.scopes
    }
}

/// The function making a lambda, the variable holding it there, and the values it captures and
/// keeps as defaults.
pub(crate) type LambdaSite = (FunctionId, VarId, Vec<VarId>);

/// Inference state shared by the functions of one module: a scope nested in a function needs
/// the types of the functions enclosing it (the value a comprehension or generator expression
/// iterates, and the closure cells it reads).
#[derive(Default)]
pub(crate) struct Scopes {
    nesting: OnceCell<Nesting>,
    /// Each lambda of the module with the function making it, the variable holding it there,
    /// and the values it captures and keeps as defaults ([`crate::lambdas::context_params`]).
    lambda_sites: OnceCell<FxHashMap<FunctionId, LambdaSite>>,
    /// The lambdas of the module that a call of the function making them takes as an argument
    /// ([`crate::lambdas::call_argument_lambdas`]).
    call_argument_lambdas: OnceCell<FxHashSet<FunctionId>>,
    /// The uses of the lambdas each function makes, from its final types.
    lambda_uses: RefCell<FxHashMap<FunctionId, Rc<crate::lambdas::LambdaUses>>>,
    /// The types of functions whose types nested scopes read.
    enclosing: RefCell<FxHashMap<FunctionId, Rc<Inferred>>>,
    /// What a child scope produces in each run.
    outputs: RefCell<FxHashMap<ChildRun, ChildOut>>,
}

impl Scopes {
    /// Forget the types and outputs kept so far (the nesting of the scopes stays).
    pub(crate) fn forget(&self) {
        self.enclosing.borrow_mut().clear();
        self.outputs.borrow_mut().clear();
        self.lambda_uses.borrow_mut().clear();
    }
}

/// The types of one module's functions, inferred under one set of declarations, which the
/// contexts that infer them alike share while one pass runs ([`TypeCtx::keeping_types`]).
/// Contexts infer alike when they read the same project declarations with the same catalog and
/// no answer of theirs is changed by a setting: no stores being decided answer their reads
/// (reads that only record what they asked answer nothing), no `layer1`, no seeded or lambda
/// parameter types, and no recording of the environment's answers. It is dropped with the pass:
/// nothing keeps it past the module's declarations or the module's rules.
#[derive(Default)]
pub struct KeptTypes(RefCell<FxHashMap<FunctionId, Rc<Inferred>>>);

/// How a context takes part in [`KeptTypes`].
#[derive(Clone, Copy)]
pub(crate) enum Keeping {
    /// Its inferences are kept and it reads none kept by another context: what it records of
    /// its own reads stays complete.
    Fills,
    /// Its inferences are kept, and an inference kept before is its own.
    Shares,
}

/// A run of a child scope: the scope, the type of the value it iterates, and the facts of the
/// cells it reads.
type ChildRun = (FunctionId, Option<Ty>, CellFacts);

/// What a run of a child scope gives the function running it.
#[derive(Clone)]
struct ChildOut {
    /// The items a generator expression yields, the container a comprehension returns, or the
    /// value of a lambda's body.
    produced: Elem,
    /// What it stores in the cells of that function that only the scopes the function creates
    /// store ([`Nesting::stored_by_children`]), by their names there.
    stored: Rc<[(String, Fact)]>,
}

/// The closure cell of a function, by the function and the cell's name there.
pub(crate) type CellKey = (FunctionId, String);

/// The closure cells a scope can read, by the name it reads each with.
type Cells = BTreeMap<String, CellKey>;

/// The facts of the cells a scope's inference reads, by name (sorted).
type CellFacts = Vec<(String, Fact)>;

/// Where the closure cells of the module's nested scopes are bound.
struct Nesting {
    /// The cells each scope nested in a function can read.
    visible: FxHashMap<FunctionId, Rc<Cells>>,
    /// The names each function's inference reads through cells (sorted): its own reads, and
    /// those of the child scopes it runs (comprehensions and generator expressions with a scope
    /// of their own, and the lambdas it makes) that are not its own cells.
    reads: FxHashMap<FunctionId, Vec<String>>,
    /// Cells a nested scope may rebind (`nonlocal`, or an assignment expression in a
    /// comprehension scope before 3.12): they hold more than what the function binding them
    /// binds.
    rebound: FxHashSet<CellKey>,
    /// The rebound cells that one comprehension or generator expression scope alone stores (its
    /// assignment expressions bind the enclosing function's variable, PEP 572), and that scope:
    /// such a cell holds what its function binds and what that scope stores.
    stored_by_one: FxHashMap<CellKey, FunctionId>,
    /// The rebound cells that only the comprehension and generator expression scopes their
    /// function creates store: the function reads in the variable what those scopes store.
    stored_by_children: FxHashSet<CellKey>,
    /// The rebound cells that only plain functions (no generator or coroutine) nested directly
    /// in their function store, with those functions: such a store runs only inside a call of
    /// one of them.
    stored_by_calls: FxHashMap<CellKey, Vec<FunctionId>>,
    /// The cells their function binds only as one of its parameters (`i < 64`), and that
    /// parameter ([`cell_bindings`]).
    param_cells: FxHashMap<CellKey, u8>,
}

/// How a function creates a nested scope.
struct Creation<'f> {
    creator: &'f IrFunction,
    /// The cells of inlined comprehensions' iteration variables of the creator that the scope
    /// reads: the values it captures name them.
    comprehension_cells: Vec<&'f str>,
}

impl Nesting {
    fn of(ir: &ModuleIr) -> Self {
        let mut out = Nesting {
            visible: FxHashMap::default(),
            reads: FxHashMap::default(),
            rebound: FxHashSet::default(),
            stored_by_one: FxHashMap::default(),
            stored_by_children: FxHashSet::default(),
            stored_by_calls: FxHashMap::default(),
            param_cells: FxHashMap::default(),
        };
        // No function keeps a cell: no scope reads or rebinds one.
        if ir.functions.iter().all(|f| f.captured_vars.is_empty()) {
            return out;
        }
        let mut created: FxHashMap<FunctionId, Creation<'_>> = FxHashMap::default();
        let mut runs: FxHashMap<FunctionId, Vec<FunctionId>> = FxHashMap::default();
        for g in &ir.functions {
            for inst in g.blocks.iter().flat_map(|b| &b.insts) {
                let (child, captured, runs_it) = match &inst.kind {
                    InstKind::MakeGenExpr {
                        func_id: Some(id),
                        captured,
                        ..
                    } => (*id, &captured[..], true),
                    InstKind::Call {
                        callee_var: None,
                        callee,
                        args,
                        ..
                    } => (comprehension_id(callee), &args[1..], true),
                    // A call of a lambda the function makes is typed by its body.
                    InstKind::MakeClosure {
                        func_id: Some(id),
                        captured,
                        ..
                    } => (*id, &captured[..], is_plain_lambda(ir.function(*id))),
                    _ => continue,
                };
                let comprehension_cells = captured
                    .iter()
                    .filter_map(|v| g.var_name(*v))
                    .filter(|n| {
                        heki_ir::comprehension_target_source(n).is_some()
                            && g.captured_vars.iter().any(|c| c == n)
                    })
                    .collect();
                created.insert(
                    child,
                    Creation {
                        creator: g,
                        comprehension_cells,
                    },
                );
                if runs_it {
                    runs.entry(g.id).or_default().push(child);
                }
            }
        }
        let none = Rc::new(Cells::new());
        // The comprehension and generator expression scopes storing each rebound cell, and the
        // cells another scope or an unmodeled body may store.
        let mut storers: FxHashMap<CellKey, Vec<&IrFunction>> = FxHashMap::default();
        let mut stored_elsewhere: FxHashSet<CellKey> = FxHashSet::default();
        // The cells an unmodeled body may store, whose stores no call is known to run.
        let mut stored_unseen: FxHashSet<CellKey> = FxHashSet::default();
        // The cells the scopes each function creates outside its inlined comprehensions can
        // read, shared by them.
        let mut for_nested: FxHashMap<FunctionId, Rc<Cells>> = FxHashMap::default();
        let mut own_reads: FxHashMap<FunctionId, BTreeSet<String>> = FxHashMap::default();
        // The builder numbers a function before the scopes nested in it, so the cells of a
        // scope's creator are known when the scope is reached.
        for f in &ir.functions {
            let cells = match created.get(&f.id) {
                Some(c) => {
                    let p = c.creator;
                    let shared = for_nested
                        .entry(p.id)
                        .or_insert_with(|| nested_in(p, out.visible.get(&p.id).unwrap_or(&none)));
                    with_comprehension_cells(shared, p.id, &c.comprehension_cells)
                }
                None => Rc::clone(&none),
            };
            // Nothing in an unmodeled body creates the scopes nested in it, and a scope's cells
            // come from its creator, so their stores are tied to no cell below: any cell they can
            // see may be rebound.
            if f.is_unmodeled() {
                for cell in nested_in(f, &cells).values() {
                    out.rebound.insert(cell.clone());
                    stored_elsewhere.insert(cell.clone());
                    stored_unseen.insert(cell.clone());
                }
            }
            for inst in f.blocks.iter().flat_map(|b| &b.insts) {
                match &inst.kind {
                    InstKind::LoadDeref { name, .. } => {
                        own_reads.entry(f.id).or_default().insert(name.clone());
                    }
                    // A store never rebinds a comprehension's iteration variable.
                    InstKind::StoreDeref { name, .. } => {
                        if let Some(cell) = cells.get(name) {
                            out.rebound.insert(cell.clone());
                            if f.passed_from.is_none() {
                                stored_elsewhere.insert(cell.clone());
                            }
                            let scopes = storers.entry(cell.clone()).or_default();
                            if scopes.last().is_none_or(|g| g.id != f.id) {
                                scopes.push(f);
                            }
                        }
                    }
                    _ => {}
                }
            }
            if !cells.is_empty() {
                out.visible.insert(f.id, cells);
            }
            for (name, vars) in cell_bindings(f) {
                if let [var] = vars[..]
                    && let Some(i) = f.params.iter().take(64).position(|p| p.var == var)
                {
                    let i = u8::try_from(i).expect("at most 64 parameters");
                    out.param_cells.insert((f.id, name.to_owned()), i);
                }
            }
        }
        for (cell, scopes) in storers {
            let called = |g: &&IrFunction| {
                g.kind == FunctionKind::Sync
                    && g.passed_from.is_none()
                    && g.enclosing == Some(cell.0)
            };
            if !stored_unseen.contains(&cell) && scopes.iter().all(called) {
                let functions = scopes.iter().map(|g| g.id).collect();
                out.stored_by_calls.insert(cell.clone(), functions);
            }
            if stored_elsewhere.contains(&cell) {
                continue;
            }
            if scopes
                .iter()
                .all(|g| g.passed_from.map(|(c, _)| c) == Some(cell.0))
            {
                out.stored_by_children.insert(cell.clone());
            }
            if let [one] = scopes[..] {
                out.stored_by_one.insert(cell, one.id);
            }
        }
        // The child scopes a function runs come after it.
        for f in ir.functions.iter().rev() {
            let mut names = own_reads.remove(&f.id).unwrap_or_default();
            for c in runs.get(&f.id).into_iter().flatten() {
                let visible = out.visible.get(c);
                for name in out.reads.get(c).into_iter().flatten() {
                    let bound_here = visible
                        .and_then(|v| v.get(name))
                        .is_some_and(|(owner, _)| *owner == f.id);
                    if !bound_here {
                        names.insert(name.clone());
                    }
                }
            }
            if !names.is_empty() {
                out.reads.insert(f.id, names.into_iter().collect());
            }
        }
        out
    }

    /// The functions whose calls run the only stores of `cell` ([`Self::stored_by_calls`]).
    fn stored_by_calls(&self, cell: &CellKey) -> Option<&[FunctionId]> {
        self.stored_by_calls.get(cell).map(Vec::as_slice)
    }

    /// The cells the inference of `f` reads, by the name `f` reads each with.
    fn read_by(&self, f: FunctionId) -> impl Iterator<Item = (&String, &CellKey)> {
        let visible = self.visible.get(&f);
        self.reads
            .get(&f)
            .into_iter()
            .flatten()
            .filter_map(move |name| Some((name, visible?.get(name)?)))
    }

    /// `cell`, when its values are those the function binding it binds.
    fn bound_only<'c>(&self, cell: &'c CellKey) -> Option<&'c CellKey> {
        (!self.rebound.contains(cell)).then_some(cell)
    }

    /// [`Self::bound_only`] as scope `reader` reads `cell`: its values are those the function
    /// binding it binds, and those `reader` stores itself ([`Self::stored_by_one`]).
    fn bound_besides<'c>(&self, cell: &'c CellKey, reader: FunctionId) -> Option<&'c CellKey> {
        (!self.rebound.contains(cell) || self.stored_by_one.get(cell) == Some(&reader))
            .then_some(cell)
    }

    /// The cells of an enclosing function that `f` alone stores, by the name `f` stores each
    /// with.
    fn stored_by(&self, f: FunctionId) -> impl Iterator<Item = (&String, &CellKey)> {
        self.visible_cells(f)
            .filter(move |(_, cell)| self.stored_by_one.get(*cell) == Some(&f))
    }

    /// The cells of the function creating `f` (`creator`) that only the scopes it creates store
    /// ([`Self::stored_by_children`]), by the name `f` reads each with.
    fn stored_for(
        &self,
        f: FunctionId,
        creator: FunctionId,
    ) -> impl Iterator<Item = (&String, &CellKey)> {
        self.visible_cells(f)
            .filter(move |(_, cell)| cell.0 == creator && self.stored_by_children.contains(*cell))
    }

    fn visible_cells(&self, f: FunctionId) -> impl Iterator<Item = (&String, &CellKey)> {
        self.visible
            .get(&f)
            .into_iter()
            .flat_map(|cells| cells.iter())
    }

    /// The function enclosing `f` that binds the variable `name` `f` reads from it, and its
    /// parameter the variable is on every path: the function binds the name only as that
    /// parameter, and no nested scope rebinds it.
    fn captured_param<'m>(
        &self,
        ir: &'m ModuleIr,
        f: &IrFunction,
        name: &str,
    ) -> Option<(&'m IrFunction, u8)> {
        let cell = self.bound_only(self.visible.get(&f.id)?.get(name)?)?;
        Some((ir.function(cell.0), *self.param_cells.get(cell)?))
    }
}

/// The closure cells of the module's nested scopes that an enclosing function binds only as one
/// of its parameters, which no nested scope rebinds ([`Nesting::captured_param`]).
pub(crate) struct ParamCells(Nesting);

impl ParamCells {
    pub(crate) fn of(ir: &ModuleIr) -> Self {
        Self(Nesting::of(ir))
    }

    /// The function enclosing `f` whose parameter the cell `name` that `f` reads holds, and
    /// that parameter's position.
    pub(crate) fn param<'m>(
        &self,
        ir: &'m ModuleIr,
        f: &IrFunction,
        name: &str,
    ) -> Option<(&'m IrFunction, u8)> {
        self.0.captured_param(ir, f, name)
    }
}

/// The parameters of enclosing functions that the nested scopes of the module read through
/// closure cells ([`resolver::CapturedParams`]), by the scope's qualname. A parameter of a function
/// that one scope nested in it reads is a parameter of every scope nested in it, so a scope can
/// hand it to the scope it calls (a generator expression calling a nested function reading
/// `self`). The scopes sharing a qualname (sibling lambdas, conditional definitions) share one
/// summary, so they share the positions too.
pub(crate) fn captured_params(ir: &ModuleIr) -> FxHashMap<&str, resolver::CapturedParams> {
    let nesting = Nesting::of(ir);
    if nesting.visible.is_empty() {
        return FxHashMap::default();
    }
    // The parameters of each function that the scopes nested in it read, by its qualname.
    let mut read: FxHashMap<&str, BTreeSet<u8>> = FxHashMap::default();
    for f in ir
        .functions
        .iter()
        .filter(|f| nesting.visible.contains_key(&f.id))
    {
        for inst in f.blocks.iter().flat_map(|b| &b.insts) {
            if let InstKind::LoadDeref { name, .. } = &inst.kind
                && let Some((owner, i)) = nesting.captured_param(ir, f, name)
            {
                read.entry(resolver::func_qualname(owner))
                    .or_default()
                    .insert(i);
            }
        }
    }
    if read.is_empty() {
        return FxHashMap::default();
    }
    // The parameters of enclosing functions each scope has, and the most parameters of its own
    // that a scope of its qualname takes.
    let mut captured: FxHashMap<&str, BTreeSet<(&str, u8)>> = FxHashMap::default();
    let mut own: FxHashMap<&str, usize> = FxHashMap::default();
    for f in &ir.functions {
        let qualname = f.qualname.as_str();
        let enclosing = ir
            .enclosing_functions(f)
            .filter_map(|g| read.get_key_value(resolver::func_qualname(g)));
        let mut params = enclosing
            .flat_map(|(owner, read)| read.iter().map(|i| (*owner, *i)))
            .peekable();
        if params.peek().is_none() {
            continue;
        }
        captured.entry(qualname).or_default().extend(params);
        let most = own.entry(qualname).or_default();
        *most = (*most).max(f.params.len());
    }
    captured
        .into_iter()
        .filter_map(|(qualname, params)| {
            let first = u8::try_from(own[qualname]).ok().filter(|f| *f < 64)?;
            let params = params
                .into_iter()
                .take(64 - usize::from(first))
                .map(|(owner, i)| (owner.to_owned(), i))
                .collect();
            Some((qualname, resolver::CapturedParams { first, params }))
        })
        .collect()
}

/// The cells the scopes `parent` creates outside its inlined comprehensions can read: those
/// `parent` reads, then its own (the locals of a function they capture).
fn nested_in(parent: &IrFunction, inherited: &Rc<Cells>) -> Rc<Cells> {
    let mut own = parent
        .captured_vars
        .iter()
        .filter(|n| heki_ir::comprehension_target_source(n).is_none())
        .peekable();
    if own.peek().is_none() {
        return Rc::clone(inherited);
    }
    let mut cells = (**inherited).clone();
    for name in own {
        cells.insert(name.clone(), (parent.id, name.clone()));
    }
    Rc::new(cells)
}

/// `shared` with the iteration variables of `parent`'s inlined comprehensions that a scope
/// created in them reads (`comprehension_cells`, by their cell names) in place of the names
/// they shadow.
fn with_comprehension_cells(
    shared: &Rc<Cells>,
    parent: FunctionId,
    comprehension_cells: &[&str],
) -> Rc<Cells> {
    if comprehension_cells.is_empty() {
        return Rc::clone(shared);
    }
    let mut cells = (**shared).clone();
    for cell in comprehension_cells {
        if let Some(source) = heki_ir::comprehension_target_source(cell) {
            cells.insert(source.to_owned(), (parent, (*cell).to_owned()));
        }
    }
    Rc::new(cells)
}

/// The function binding a closure's variable (fully qualified), and the class of the instance it
/// binds to it, when that is one class ([`TypeCtx::captured`]).
type Captured = (String, Option<String>);

/// The value each variable of `shape`'s function names where that is another variable's: the end
/// of its chain of copies ([`FnShape::copy_root`]), for a read of a cell, the value of the
/// store it sees ([`own_store_reads`]), and for a load of a plain attribute of `self`, the value
/// of the earlier load it reads again ([`own_attr_reads`]), both by the read in `store_read`. In
/// reverse postorder that store or load comes before the read.
fn values_named(
    shape: &FnShape<'_>,
    store_read: &FxHashMap<VarId, VarId>,
) -> FxHashMap<VarId, VarId> {
    let mut named = FxHashMap::default();
    for &bb in shape.rpo() {
        for inst in &shape.f.block(bb).insts {
            let Some(dst) = inst.kind.dst() else {
                continue;
            };
            let root = shape.copy_root(dst);
            let value = match store_read.get(&root) {
                Some(stored) => {
                    let stored = shape.copy_root(*stored);
                    named.get(&stored).copied().unwrap_or(stored)
                }
                None => named.get(&root).copied().unwrap_or(root),
            };
            if value != dst {
                named.insert(dst, value);
            }
        }
    }
    named
}

/// Which store of its own a read of a cell sees ([`own_store_reads`]).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Reach {
    /// No path reaches the point yet.
    Unreached,
    /// Every path reaching it passes this store last, the variable it binds.
    Store(VarId),
    /// Paths pass different stores, or none: the cell may hold what it held before.
    Other,
}

/// [`Reach`] of each tracked cell at a block's entry.
#[derive(Clone, PartialEq)]
struct Reaching(Vec<Reach>);

/// A cell moves up from `Unreached` through `Store` to `Other`, never back.
impl Join for Reaching {
    fn join(&mut self, other: &Self) -> bool {
        let mut grew = false;
        for (a, b) in self.0.iter_mut().zip(&other.0) {
            let joined = match (*a, *b) {
                (Reach::Unreached, r) | (r, Reach::Unreached) => r,
                (x, y) if x == y => x,
                _ => Reach::Other,
            };
            grew |= joined != *a;
            *a = joined;
        }
        grew
    }

    fn weight(&self) -> usize {
        self.0.len()
    }
}

/// The variable a read of one of the cells `names` (that the scope alone stores) sees, by the
/// read: the one store of the scope that every path reaching the read passes last. A path from
/// the scope's entry, or through a suspension or a `yield`, where the enclosing function may run
/// and bind the variable, sees what the cell held before. The scope is a comprehension's or a
/// generator expression's, whose blocks have no exception edges (it holds no statement).
fn own_store_reads(
    shape: &FnShape<'_>,
    names: &FxHashSet<&str>,
    budget: &Budget,
) -> FxHashMap<VarId, VarId> {
    let slots: FxHashMap<&str, usize> = names.iter().enumerate().map(|(i, n)| (*n, i)).collect();
    let step =
        |block: &heki_ir::BasicBlock, state: &mut [Reach], read: &mut dyn FnMut(VarId, VarId)| {
            through(block, &slots, state, read);
        };
    reach_reads(shape, slots.len(), budget, |_, _| false, step)
}

/// The earlier load a load of a plain attribute of `self` reads the value of, by the load: in a
/// method, a load of `self.a` names what the load of `self.a` that every path reaching it passes
/// last read, where no path between may change what `self.a` holds ([`through_attrs`]).
/// Reading the attribute runs no code on any class `self` may be ([`ProjectDecls::plain_attr`]):
/// a property, a descriptor or a hook may give a new value on each read. An exception edge or a
/// loop's back edge ends every link, as does a join of paths passing different loads. A load
/// with no link has its own class, so the links only carry a narrowing ([`values_named`]).
fn own_attr_reads(
    shape: &FnShape<'_>,
    cx: &TypeCtx<'_>,
    owner: Option<&str>,
    budget: &Budget,
) -> FxHashMap<VarId, VarId> {
    let f = shape.f;
    let this = (f.params.first().map(|p| p.var))
        .filter(|_| !f.has_decorator(&["staticmethod", "classmethod"], heki_ast::Branches::Any));
    let (Some(owner), Some(this)) = (owner, this) else {
        return FxHashMap::default();
    };
    let mut slots: FxHashMap<&str, usize> = FxHashMap::default();
    for inst in f.blocks.iter().flat_map(|b| &b.insts) {
        if let InstKind::AttrLoad { obj, attr, .. } = &inst.kind
            && shape.copy_root(*obj) == this
            && !slots.contains_key(attr.as_str())
            && cx.project.plain_attr(owner, attr)
        {
            slots.insert(attr.as_str(), slots.len());
        }
    }
    if slots.is_empty() {
        return FxHashMap::default();
    }
    let isinstance = matches!(cx.global("isinstance"), Ty::Ref(s) if s == "builtins.isinstance");
    let attrs = SelfAttrs {
        shape,
        this,
        slots: &slots,
        isinstance,
    };
    let ends = |p: BlockId, b: BlockId| {
        f.block(p).exc_target == Some(b) || shape.rpo_index(p) >= shape.rpo_index(b)
    };
    let step =
        |block: &heki_ir::BasicBlock, state: &mut [Reach], read: &mut dyn FnMut(VarId, VarId)| {
            attrs.through(block, state, read);
        };
    reach_reads(shape, slots.len(), budget, ends, step)
}

/// The plain attributes of `self` [`own_attr_reads`] links loads of, by slot.
struct SelfAttrs<'s, 'f> {
    shape: &'s FnShape<'f>,
    this: VarId,
    slots: &'s FxHashMap<&'f str, usize>,
    /// The module's `isinstance` is the builtin.
    isinstance: bool,
}

impl SelfAttrs<'_, '_> {
    /// [`own_attr_reads`] through the instructions of `block`, from `state`: a load of a tracked
    /// attribute reads the load that reaches it, or starts one. Only what runs no code keeps the
    /// loads: a constant, a copy, a load of a name, `is` / `is not`, a plain attribute load of
    /// `self`, the builtin `isinstance` and `not` of its result. Anything else may store the
    /// attribute (a call, an operator, an item access, an attribute store of any name, which may
    /// run a setter or `__setattr__`) or let other code run (a suspension, a `yield`).
    fn through(
        &self,
        block: &heki_ir::BasicBlock,
        state: &mut [Reach],
        read: &mut dyn FnMut(VarId, VarId),
    ) {
        let is_isinstance = |v: VarId| {
            self.isinstance
                && matches!(self.shape.inst(self.shape.copy_root(v)).map(|i| &i.kind),
                    Some(InstKind::LoadGlobal { name, .. } | InstKind::LoadName { name, .. })
                        if name == "isinstance")
        };
        let tests = |v: VarId| {
            matches!(self.shape.inst(self.shape.copy_root(v)).map(|i| &i.kind),
                Some(InstKind::Call { callee_var: Some(c), .. }) if is_isinstance(*c))
        };
        for inst in &block.insts {
            match &inst.kind {
                InstKind::AttrLoad { dst, obj, attr }
                    if self.shape.copy_root(*obj) == self.this =>
                {
                    let Some(&i) = self.slots.get(attr.as_str()) else {
                        state.fill(Reach::Other);
                        continue;
                    };
                    match state[i] {
                        Reach::Store(earlier) => read(*dst, earlier),
                        _ => state[i] = Reach::Store(*dst),
                    }
                }
                InstKind::Const { .. }
                | InstKind::Copy { .. }
                | InstKind::LoadGlobal { .. }
                | InstKind::LoadName { .. }
                | InstKind::LoadDeref { .. }
                | InstKind::LoadCell { .. } => {}
                InstKind::Compare {
                    op: CompareOpKind::Is | CompareOpKind::IsNot,
                    ..
                } => {}
                InstKind::Call {
                    callee_var: Some(c),
                    ..
                } if is_isinstance(*c) => {}
                InstKind::UnaryOp {
                    op: UnaryOpKind::Not,
                    operand,
                    ..
                } if tests(*operand) => {}
                _ => state.fill(Reach::Other),
            }
        }
    }
}

/// The variable each read of a slot sees, by the read, where every path reaching it passes one
/// store of the slot last: the reach analysis of [`own_store_reads`] and [`own_attr_reads`].
/// `step` moves a block's state through its instructions and hands it each read with its
/// store, and an edge `ends(pred, block)` holds carries no store.
fn reach_reads(
    shape: &FnShape<'_>,
    slots: usize,
    budget: &Budget,
    ends: impl Fn(BlockId, BlockId) -> bool,
    step: impl Fn(&heki_ir::BasicBlock, &mut [Reach], &mut dyn FnMut(VarId, VarId)),
) -> FxHashMap<VarId, VarId> {
    let f = shape.f;
    let rpo = shape.rpo();
    let node = |b: BlockId| shape.rpo_index(b).map(|i| i as usize);
    let transfer = |i: usize, facts: &Facts<Reaching>| {
        let start = if i == 0 {
            Reach::Other
        } else {
            Reach::Unreached
        };
        let mut entry = Reaching(vec![start; slots]);
        for &p in shape.preds(rpo[i]) {
            let Some(at) = node(p).and_then(|pi| facts.get(pi)) else {
                continue;
            };
            let mut exit = at.clone();
            if ends(p, rpo[i]) {
                exit.0.fill(Reach::Other);
            } else {
                step(f.block(p), &mut exit.0, &mut |_, _| {});
            }
            entry.join(&exit);
        }
        Some(entry)
    };
    let readers = |i: usize, out: &mut Vec<usize>| {
        out.extend(shape.succs(rpo[i]).filter_map(node));
    };
    // A block is visited once, then once per step a predecessor's cell takes.
    let most_preds = (rpo.iter().map(|b| shape.preds(*b).len()).max()).unwrap_or(0);
    let spec = Sparse {
        nodes: rpo.len(),
        readers: &readers,
        max_visits: u32::try_from(1 + most_preds * (1 + 2 * slots)).unwrap_or(u32::MAX),
    };
    let mut reads = FxHashMap::default();
    // Past the budget no read is tied to a store: each sees every value the slot may hold.
    if let Answer::Known(entries) = fixpoint(budget, spec, transfer) {
        let blocks = (rpo.iter().enumerate()).filter_map(|(i, b)| Some((*b, entries.get(i)?)));
        for (b, entry) in blocks {
            let mut state = entry.0.clone();
            step(f.block(b), &mut state, &mut |read, stored| {
                reads.insert(read, stored);
            });
        }
    }
    reads
}

/// [`own_store_reads`] through the instructions of `block`, from `state`: each read of a cell
/// one store reaches, with the variable it stores.
fn through(
    block: &heki_ir::BasicBlock,
    slots: &FxHashMap<&str, usize>,
    state: &mut [Reach],
    mut read: impl FnMut(VarId, VarId),
) {
    for inst in &block.insts {
        match &inst.kind {
            InstKind::StoreDeref { name, value } => {
                if let Some(&i) = slots.get(name.as_str()) {
                    state[i] = Reach::Store(*value);
                }
            }
            InstKind::LoadDeref { dst, name } => {
                if let Some(&i) = slots.get(name.as_str())
                    && let Reach::Store(stored) = state[i]
                {
                    read(*dst, stored);
                }
            }
            k if k.suspends()
                || matches!(k, InstKind::Yield { .. } | InstKind::YieldFrom { .. }) =>
            {
                state.fill(Reach::Other);
            }
            _ => {}
        }
    }
}

/// The variables binding each closure cell of `f`, by the cell's name. A cell holds every value
/// the function binds to it: its parameter's, and those of the instructions naming it (an
/// unassigned read, `LoadName`, and a read of the cell, `LoadCell`, bind none). A read of the cell in a nested scope is a phi of
/// them all.
pub(crate) fn cell_bindings(f: &IrFunction) -> FxHashMap<&str, Vec<VarId>> {
    let mut cell_vars: FxHashMap<&str, Vec<VarId>> = f
        .captured_vars
        .iter()
        .map(|name| (name.as_str(), Vec::new()))
        .collect();
    if cell_vars.is_empty() {
        return cell_vars;
    }
    for p in &f.params {
        if let Some(vars) = cell_vars.get_mut(p.name.as_str()) {
            vars.push(p.var);
        }
    }
    for inst in f.blocks.iter().flat_map(|b| &b.insts) {
        if let Some(d) = inst.kind.dst()
            && !matches!(
                inst.kind,
                InstKind::LoadName { .. } | InstKind::LoadCell { .. }
            )
            && let Some(vars) = f.var_name(d).and_then(|n| cell_vars.get_mut(n))
        {
            vars.push(d);
        }
    }
    cell_vars
}

/// Whether `x op= y` on a display of `kind` changes it in place.
fn display_changes_in_place(kind: BuiltinKind, op: BinOpKind) -> bool {
    crate::types::changes_in_place(&format!("builtins.{}", kind.name()), op)
}

/// The function id of a non-inlined comprehension call (Python 3.11).
fn comprehension_id(callee: &str) -> FunctionId {
    FunctionId(
        callee
            .strip_prefix("__comp_")
            .and_then(|n| n.parse().ok())
            .expect("the builder names non-inlined comprehension calls `__comp_<id>`"),
    )
}

/// What a nested scope receives from the functions enclosing it.
struct Seed {
    /// The type of the value a comprehension or generator expression with a scope of its own
    /// iterates (`None` inside when unknown).
    iterated: Option<Option<Ty>>,
    /// Whether that value is open where the function creating the scope makes it
    /// ([`Inferred::open_children`]): what the scope reads of it is open
    /// ([`open_values::open_values`]).
    iterated_open: bool,
    /// The facts of the closure cells its inference reads, by the name it reads each with: every
    /// value the function binding a cell binds to it, a cell read being a phi of them all.
    cells: FxHashMap<String, Fact>,
    /// The names of those cells the function binding one binds to an open value
    /// ([`Inferred::open_cells`]): a read of one is open ([`open_values::open_values`]).
    open_cells: FxHashSet<String>,
    /// The types the context of a lambda gives its parameters, by position; `None` for no value
    /// ([`TypeCtx::infer_with_params`]).
    params: Vec<(usize, Option<Ty>)>,
}

impl<'a> TypeCtx<'a> {
    /// The functions making each lambda of the module ([`Scopes::lambda_sites`]).
    pub(crate) fn lambda_sites(&self) -> &FxHashMap<FunctionId, (FunctionId, VarId, Vec<VarId>)> {
        self.scopes.lambda_sites.get_or_init(|| {
            let mut sites = FxHashMap::default();
            for f in &self.ir().functions {
                for inst in f.blocks.iter().flat_map(|b| &b.insts) {
                    if let InstKind::MakeClosure {
                        dst,
                        func_id: Some(id),
                        captured,
                    } = &inst.kind
                        && self.ir().function(*id).name == "<lambda>"
                    {
                        sites
                            .entry(*id)
                            .or_insert_with(|| (f.id, *dst, captured.clone()));
                    }
                }
            }
            sites
        })
    }

    /// Whether the lambda `id` is an argument of a call in the function making it.
    pub(crate) fn is_call_argument(&self, id: FunctionId) -> bool {
        (self.scopes.call_argument_lambdas)
            .get_or_init(|| crate::lambdas::call_argument_lambdas(self.ir()))
            .contains(&id)
    }

    /// The uses of the lambdas `creator` makes, whose types are `types`.
    fn lambda_uses(
        &self,
        creator: &IrFunction,
        types: &Inferred,
    ) -> Rc<crate::lambdas::LambdaUses> {
        if let Some(uses) = self.scopes.lambda_uses.borrow().get(&creator.id) {
            return Rc::clone(uses);
        }
        let uses = Rc::new(crate::lambdas::lambda_uses(self, creator, types));
        (self.scopes.lambda_uses.borrow_mut()).insert(creator.id, Rc::clone(&uses));
        uses
    }

    /// The types of `f`'s variables.
    pub(crate) fn infer_types(&self, f: &IrFunction) -> Rc<Inferred> {
        if let Some(done) = self.scopes.enclosing.borrow().get(&f.id) {
            return Rc::clone(done);
        }
        let kept = self.kept_types();
        if let Some((kept, Keeping::Shares)) = kept
            && let Some(done) = kept.0.borrow().get(&f.id)
        {
            return Rc::clone(done);
        }
        let seed = self.seed_of(f);
        let shape = FnShape::new(f);
        let inferred = Rc::new(Engine::new(self, &shape, seed).run());
        if let Some((kept, _)) = kept {
            (kept.0.borrow_mut()).insert(f.id, Rc::clone(&inferred));
        }
        if inferred.nested_read {
            self.scopes
                .enclosing
                .borrow_mut()
                .insert(f.id, Rc::clone(&inferred));
        }
        inferred
    }

    /// [`Self::infer_types`] of `f` with the parameters at the positions `params` holding what
    /// each names, or no value (`None`, as when the caller passes `None`), where no annotation
    /// types them: what the function gives for such arguments. Kept by no one.
    pub(crate) fn infer_with_params(
        &self,
        f: &IrFunction,
        params: Vec<(usize, Option<Ty>)>,
    ) -> Inferred {
        let seed = Seed {
            params,
            ..self.seed_of(f)
        };
        Engine::new(self, &FnShape::new(f), seed).run()
    }

    /// The type the annotation `text` of a parameter of `f` declares, before `Self` is bound.
    fn declared_param(&self, f: &IrFunction, text: &str) -> Option<Ty> {
        let t = self.module.resolve_signature_ty(f, text)?;
        self.declared_here(&t)
    }

    /// The type `t` an annotation of this module names ([`ProjectDecls::declared_ty`]), for a
    /// value of this module's code.
    fn declared_here(&self, t: &Ty) -> Option<Ty> {
        self.project.declared_ty_with(t, true, self.asker())
    }

    /// Whether the annotation `text` of a parameter of `f` gives it a class: not `Any`, `object`,
    /// a type variable, or a name heki does not resolve.
    pub(crate) fn annotation_names_class(&self, f: &IrFunction, text: &str) -> bool {
        self.declared_param(f, text)
            .is_some_and(|t| !names_no_class(&t))
    }

    /// Whether [`Self::infer_types`] of `f` now runs `f` and its child scopes and nothing else:
    /// `f` reads no enclosing scope's types (no iterable handed to it, no closure cell), and no
    /// earlier inference ran it. Another inference runs `f` only for a scope nested in it, which
    /// reads its types, so it kept them.
    pub(crate) fn infers_alone(&self, f: &IrFunction) -> bool {
        f.passed_from.is_none()
            && self.nesting().read_by(f.id).next().is_none()
            && !self.scopes.enclosing.borrow().contains_key(&f.id)
    }

    fn nesting(&self) -> &Nesting {
        self.scopes.nesting.get_or_init(|| Nesting::of(self.ir()))
    }

    /// What the functions enclosing `f` hand it: the type of the value a child scope iterates,
    /// and the facts of the cells a nested scope reads, from their final types.
    fn seed_of(&self, f: &IrFunction) -> Seed {
        let creator = f.passed_from.map(|(creator, var)| {
            let creator = self.infer_types(self.ir().function(creator));
            (
                creator.ty(var).cloned(),
                creator.open_children.contains(&f.id),
            )
        });
        let iterated = creator.as_ref().map(|(t, _)| t.clone());
        let iterated_open = creator.is_some_and(|(_, open)| open);
        let nesting = self.nesting();
        let mut open_cells = FxHashSet::default();
        let cells = nesting
            .read_by(f.id)
            .map(|(name, captured)| {
                let fact = nesting.bound_besides(captured, f.id).map_or(
                    Fact::Unknown,
                    |(owner, bound)| {
                        let owner = self.infer_types(self.ir().function(*owner));
                        if owner.open_cells.contains(bound) {
                            open_cells.insert(name.clone());
                        }
                        owner.cell_fact(bound)
                    },
                );
                (name.clone(), fact)
            })
            .collect();
        // The function making a lambda is inferred first, and kept for the lambdas it makes.
        let params = match self.lambda_sites().get(&f.id) {
            Some(site) if is_plain_lambda(f) => {
                let creator = self.ir().function(site.0);
                let inferred = self.infer_types(creator);
                (self.scopes.enclosing.borrow_mut())
                    .entry(creator.id)
                    .or_insert_with(|| Rc::clone(&inferred));
                let uses = self.lambda_uses(creator, &inferred);
                (crate::lambdas::context_params(f, site, &uses, &inferred).into_iter())
                    .map(|(i, t)| (i, Some(t)))
                    .collect()
            }
            _ => Vec::new(),
        };
        Seed {
            iterated,
            iterated_open,
            cells,
            open_cells,
            params,
        }
    }

    /// The cell the variable `name` that scope `f` reads from an enclosing function is, when the
    /// values that function binds to it are all it holds: no nested scope rebinds it
    /// (`nonlocal`).
    pub(crate) fn bound_cell(&self, f: &IrFunction, name: &str) -> Option<&CellKey> {
        let nesting = self.nesting();
        nesting.bound_only(nesting.visible.get(&f.id)?.get(name)?)
    }

    /// The plain functions nested in `f` whose calls run every store a nested scope makes in
    /// the variable `name` of `f`; none when another scope may store it
    /// ([`Nesting::stored_by_calls`]).
    pub(crate) fn cell_stored_by_calls(&self, f: &IrFunction, name: &str) -> Option<&[FunctionId]> {
        self.nesting().stored_by_calls(&(f.id, name.to_owned()))
    }

    /// The function enclosing scope `f` whose parameter the variable `name` `f` reads from it is
    /// on every path, and that parameter.
    pub(crate) fn captured_param(
        &self,
        f: &IrFunction,
        name: &str,
    ) -> Option<(&'a IrFunction, u8)> {
        self.nesting().captured_param(self.ir(), f, name)
    }

    /// What the variable `name` that scope `f` reads from an enclosing function is: the
    /// function binding it (fully qualified), and the class of the instance every value that
    /// function binds to it is, when that is one class. `None` when no function enclosing `f`
    /// binds it. The values nested scopes store through `nonlocal` are not among them
    /// ([`Nesting::rebound`]): a caller that needs them reads the rebindings itself.
    pub fn captured(&self, f: &IrFunction, name: &str) -> Option<Captured> {
        let (owner, cell) = self.nesting().visible.get(&f.id)?.get(name)?;
        let g = self.ir().function(*owner);
        Some((
            format!("{}.{}", self.module_name(), resolver::func_qualname(g)),
            self.bound_class(g, cell),
        ))
    }

    /// The class of the instance every value `g` binds to its cell `cell` is, when that is one
    /// class. The values nested scopes store there are not among them: a read of the cell in
    /// `g` (`LoadCell`) holds them too.
    pub fn bound_class(&self, g: &IrFunction, cell: &str) -> Option<String> {
        match self.infer_types(g).cell_fact(cell) {
            Fact::Known(t) => match t.val() {
                Some(Val::Inst(c, _)) => Some(c),
                _ => None,
            },
            Fact::Unset | Fact::Unknown => None,
        }
    }

    /// The items iterating a value of type `ty` yields: the arguments of a known container, what
    /// the subscript of a class gives when its `__iter__` reads subscripts
    /// ([`TypeCtx::iterates_by_subscript`]), or what the `__iter__` of a class returns.
    pub(crate) fn items(&self, ty: Option<&Ty>) -> Elem {
        let Some(o) = ty.and_then(Ty::obj) else {
            return Elem::Unknown;
        };
        let iterated = Ty::Inst(o.clone()).val();
        if self.iterates_by_subscript(iterated.as_ref()) {
            let item = self.dunder(o, "__getitem__", Overloads::Index(Index::Item));
            return item.map_or(Elem::Unknown, Elem::Of);
        }
        if o.args != Args::None {
            return o.args.item();
        }
        let items = (self.dunder(o, "__iter__", Overloads::Positions(0)))
            .and_then(|t| t.obj().map(|r| r.args.item()))
            .unwrap_or(Elem::Unknown);
        // The project `__iter__` of a subclass, where the class itself runs a library one, is one
        // of the methods iterating may run: what it yields is one candidate of the items.
        let partial = || {
            let callee = self.resolve_method(iterated.as_ref(), "__iter__");
            matches!(callee, Callee::Project(..))
                && !self.method_targets_complete(iterated.as_ref(), "__iter__", &callee)
        };
        match items {
            Elem::Of(t) if partial() => Elem::Of(t.opened_as(self.why_partial(o, "__iter__"))),
            items => items,
        }
    }

    /// Why what a call of `method` on the instance `o` gives is one candidate, where its targets
    /// are not every one it may run: for the reason the lookup or `o` itself is.
    fn why_partial(&self, o: &Obj, method: &str) -> Option<Opening> {
        let on = (o.class.as_str(), LookupOn::Instance);
        let found = (self.project).rebound_on(on, (false, None), method, self.asker());
        found
            .max(o.open)
            .filter(|why| *why >= Opening::Candidate)
            .or(Some(Opening::Other))
    }

    /// What calling special method `name` on an instance returns. The syntax calling it (`x[k]`,
    /// `for v in x`) hands no argument facts to the catalog's argument cases.
    fn dunder(&self, o: &Obj, name: &str, chosen: Overloads) -> Option<Ty> {
        if self
            .project
            .member_rebound(&o.class, name, false, self.asker())
        {
            return None;
        }
        let targets = (self.project).method_targets(
            &o.class,
            name,
            false,
            &o.excluded,
            self.kb,
            self.asker(),
        );
        self.callee_result(&targets, |_, _| None).or_else(|| {
            let Callee::External(symbol) = &targets else {
                return None;
            };
            let recv = Ty::Inst(o.clone());
            let view = (self.project.library_view(&o.class, name, self.asker()))
                .or_else(|| self.project.stored_view(&o.class, name, self.asker()));
            stub_types::method_result(&self.library, symbol, &recv, view.as_ref(), true, chosen)
        })
    }

    /// What child scope `id` produces when it reads cells of facts `cells` (and, for a
    /// comprehension or generator expression, iterates a value of type `seed`): the items a
    /// generator expression yields, the container a comprehension returns, or the value of a
    /// lambda's body.
    fn child_output(&self, id: FunctionId, seed: Option<Ty>, cells: CellFacts) -> ChildOut {
        let key = (id, seed, cells);
        if let Some(done) = self.scopes.outputs.borrow().get(&key) {
            return done.clone();
        }
        let child = self.ir().function(id);
        let seed = Seed {
            iterated: child.passed_from.map(|_| key.1.clone()),
            iterated_open: false,
            cells: key.2.iter().cloned().collect(),
            open_cells: FxHashSet::default(),
            params: Vec::new(),
        };
        let shape = FnShape::new(child);
        let inferred = Engine::new(self, &shape, seed).run();
        let produced = |v: VarId| inferred.facts[v.0 as usize].elem();
        let out = if matches!(
            child.kind,
            FunctionKind::Generator | FunctionKind::AsyncGenerator
        ) {
            let yields = child.blocks.iter().flat_map(|b| &b.insts);
            // `yield from xs`, and an unpacking element (`(*xs for xs in rows)`), yields each
            // item of `xs`.
            yields
                .filter_map(|i| match i.kind {
                    InstKind::Yield { value: Some(v), .. } => Some(produced(v)),
                    InstKind::YieldFrom { value, .. } => Some(match produced(value) {
                        Elem::Of(t) => self.items(Some(&t)),
                        other => other,
                    }),
                    _ => None,
                })
                .fold(Elem::Empty, |acc, e| acc.join(&e))
        } else {
            let returns = child.blocks.iter().filter_map(|b| match b.terminator {
                Terminator::Return(Some(v)) => Some(produced(v)),
                _ => None,
            });
            returns.fold(Elem::Empty, |acc, e| acc.join(&e))
        };
        let creator = child.passed_from.map(|(creator, _)| creator);
        let wanted: Vec<_> = (creator.into_iter())
            .flat_map(|creator| self.nesting().stored_for(id, creator))
            .collect();
        let found = child_cell_stores(child, &inferred.facts, &wanted, self);
        let stored = (wanted.iter())
            .map(|(name, (_, there))| {
                let fact = (found.as_ref())
                    .map(|found| found.get(name.as_str()).cloned().unwrap_or(Fact::Unset))
                    .open_means(Fact::Unknown);
                ((*there).clone(), fact)
            })
            .filter(|(_, fact)| *fact != Fact::Unset)
            .collect();
        let out = ChildOut {
            produced: out,
            stored,
        };
        self.scopes.outputs.borrow_mut().insert(key, out.clone());
        out
    }
}

/// What scope `child` stores in the cells `wanted` (by the name `child` reads each with), joined
/// per cell, from the facts of its variables: one pass over its instructions, charged to the
/// budget of the "cell stores" owner. Open past the budget.
fn child_cell_stores<'a>(
    child: &'a IrFunction,
    facts: &[Fact],
    wanted: &[(&String, &CellKey)],
    cx: &TypeCtx<'_>,
) -> Answer<FxHashMap<&'a str, Fact>> {
    if wanted.is_empty() {
        return Answer::Known(FxHashMap::default());
    }
    let names: FxHashSet<&str> = wanted.iter().map(|(name, _)| name.as_str()).collect();
    let stores = || child.blocks.iter().flat_map(|b| &b.insts);
    let pass = || {
        let mut joined: FxHashMap<&str, Fact> = FxHashMap::default();
        for inst in stores() {
            if let InstKind::StoreDeref { name, value } = &inst.kind
                && names.contains(name.as_str())
            {
                let slot = joined.entry(name.as_str()).or_insert(Fact::Unset);
                *slot = slot.join(&facts[value.0 as usize], cx);
            }
        }
        joined
    };
    Budget::of_function("cell stores", child)
        .take(stores().count())
        .then(pass)
        .map_or(Answer::Open, Answer::Known)
}

/// The builtin sequences a slice of which is a new sequence of their class.
const SLICED_SEQUENCES: &[&str] = &[
    "builtins.list",
    "builtins.tuple",
    "builtins.str",
    "builtins.bytes",
    "builtins.bytearray",
];

/// A transfer cannot run yet: an operand it needs is unset.
struct Pending;

type Step = Result<Option<Ty>, Pending>;

/// The value whose type decides what `kind` gives by what that type declares: the object read,
/// the receiver or callable called, the value iterated, entered, or awaited, the left operand.
fn read_from(kind: &InstKind) -> Option<VarId> {
    match kind {
        InstKind::AttrLoad { obj, .. } | InstKind::SubscriptLoad { obj, .. } => Some(*obj),
        InstKind::MethodCall { recv, .. } => Some(*recv),
        InstKind::Call { callee_var, .. } => *callee_var,
        InstKind::MakeIter { iterable, .. } => Some(*iterable),
        InstKind::IterNext { iter, .. } => Some(*iter),
        InstKind::EnterWith { mgr, .. } => Some(*mgr),
        InstKind::Await { value, .. } => Some(*value),
        InstKind::BinOp { lhs, .. } => Some(*lhs),
        _ => None,
    }
}

/// The fact a transfer's operand has.
fn to_fact(operand: Result<Option<&Ty>, Pending>) -> Fact {
    match operand {
        Ok(Some(t)) => Fact::Known(t.clone()),
        Ok(None) => Fact::Unknown,
        Err(Pending) => Fact::Unset,
    }
}

/// The type of an item, or `Pending` when no item can be there.
fn item_ty(e: Elem) -> Step {
    match e {
        Elem::Empty => Err(Pending),
        Elem::Of(t) => Ok(Some(t)),
        Elem::Unknown => Ok(None),
    }
}

/// The classes a matching sequence pattern narrows its subject to: a list or tuple it may be
/// keeps its items, and a value of no known type becomes a `Sequence` (a pattern never matches
/// a `str`, `bytes`, or `bytearray`).
const SEQUENCE_PATTERN_CLASSES: &[&str] = &[
    "builtins.list",
    "builtins.tuple",
    "collections.abc.Sequence",
];

/// The classes a matching mapping pattern narrows its subject to ([`SEQUENCE_PATTERN_CLASSES`]).
const MAPPING_PATTERN_CLASSES: &[&str] = &["builtins.dict", "collections.abc.Mapping"];

/// Whether `t` says nothing of a value's class: an instance of `Any` or `object`, as a
/// declaration of either gives.
fn names_no_class(t: &Ty) -> bool {
    let members = t.members();
    !members.is_empty() && members.iter().all(|o| resolver::of_any_class(&o.class))
}

/// An instance of `class`, which may be a subclass, without tracked arguments.
fn instance_of(class: &str) -> Obj {
    Obj {
        class: class.to_owned(),
        args: Args::None,
        unlocked: false,
        open: None,
        excluded: Excluded::EMPTY,
    }
}

/// The narrowed types both maps give (joined). A value the paths narrow apart (no join covers
/// both, or one leaves its class unknown and the other does not) has its own class where they
/// join: a call through it reaches that class on a path that does not rule it out.
fn intersect(a: Narrowed, b: &Narrowed) -> Narrowed {
    a.meet(b, |(t, certainty), (other, other_certainty)| {
        let joined = match (t, other) {
            (None, None) => None,
            (Some(t), Some(other)) => Some(t.join(other)?),
            _ => return None,
        };
        Some((joined, certainty.join(*other_certainty)))
    })
}

/// What awaiting a value of type `t` gives: a coroutine's result, a future's or a task's where
/// it is tracked ([`Args::Result`]), and otherwise the value's own type, since the catalog types
/// an external awaitable by what awaiting it gives (`psycopg.AsyncConnection.connect`).
fn awaited(t: &Ty) -> Step {
    match t {
        Ty::Coroutine(result) => Ok(Some((**result).clone())),
        Ty::Inst(o) if heki_kb::FUTURE_CLASSES.contains(&o.class.as_str()) => match &o.args {
            Args::Result(result) => item_ty((**result).clone()),
            _ => Ok(None),
        },
        other => Ok(Some(other.clone())),
    }
}

/// The most calls through `__call__` one call of a value follows, past which its result is
/// unknown.
const MAX_CALL_DEPTH: u8 = 16;

/// The join of every type, `None` when one is unknown or none covers them all.
fn join_all(types: impl IntoIterator<Item = Option<Ty>>) -> Option<Ty> {
    let mut out: Option<Ty> = None;
    for t in types {
        let t = t?;
        out = Some(match out {
            None => t,
            Some(acc) => acc.join(&t)?,
        });
    }
    out
}

/// `tuple[a, b]`.
fn pair(a: Elem, b: Elem) -> Elem {
    Elem::Of(Ty::container("builtins.tuple", Args::Tuple(vec![a, b])))
}

/// The types `isinstance` checks give values, by the variable naming each value
/// ([`values_named`]). `None` is a value of unknown class: the false branch of a test of every
/// class the value may have. The annotation is a hint, and the branch runs for a caller passing
/// something else, so the branch stays reachable and only calls through the value are unknown.
/// Beside each type, how certain the checks leave its class ([`Certainty`]).
/// The maps of the blocks share what they agree on ([`VarMap`]).
type Narrowed = VarMap<(Option<Ty>, Certainty)>;

/// How certain the checks on the paths to a block leave the class of a value they narrow
/// ([`NarrowedVals::certain_val_at`]).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Certainty {
    /// As certain as what the value held before the checks.
    Held,
    /// On some path, a true test of a class another class may pass narrows it
    /// ([`ProjectDecls::instance_test_open`]), and no later test decides its class.
    Open,
    /// On every path, a true test of classes no other class passes narrows it to those classes
    /// alone: an instance of one of them, whatever it held before.
    Decided,
}

impl Certainty {
    /// Where paths join: open when it is on one path, decided when it is on every path.
    fn join(self, other: Self) -> Self {
        if self == other {
            self
        } else if self == Self::Open || other == Self::Open {
            Self::Open
        } else {
            Self::Held
        }
    }
}

/// The values and calls of a function, as its inference types them ([`open_values::Typed`]).
struct TypedCalls<'r, 'e, 'a> {
    engine: &'r Engine<'e, 'a>,
    facts: &'r [Fact],
}

impl TypedCalls<'_, '_, '_> {
    fn ty(&self, v: VarId) -> Option<&Ty> {
        match &self.facts[v.0 as usize] {
            Fact::Known(t) => Some(t),
            Fact::Unset | Fact::Unknown => None,
        }
    }
}

impl open_values::Typed for TypedCalls<'_, '_, '_> {
    fn inert(&self, var: VarId) -> bool {
        let scalar = |t: &Ty| {
            !t.members().is_empty()
                && (t.members().iter()).all(|o| invokes::SCALARS.contains(&o.class.as_str()))
        };
        let of_scalars = |e: &Elem| matches!(e, Elem::Of(t) if scalar(t));
        // A container whose items, or keys and values, are all of those classes.
        let holds_scalars = |o: &Obj| match &o.args {
            Args::Items(item) => of_scalars(item),
            Args::Map(key, value) => of_scalars(key) && of_scalars(value),
            _ => false,
        };
        self.ty(var).is_some_and(|t| {
            scalar(t) || (!t.members().is_empty() && t.members().iter().all(holds_scalars))
        })
    }

    /// A call of a function or class outside the project's modules, also through its module
    /// (`itertools.chain(...)`), or of a method a library class defines, also on an instance of
    /// a project class deriving from it (`registry.pop(key, default)` of a `dict` subclass), runs
    /// code outside the project (`iter(xs)`, `next(it, default)`, `zip(a, b)`,
    /// `found.get(key, default)`, `kept.intersection(xs)`, `dict(main=x)`), unless the callee
    /// fixes the class of what it gives to a builtin scalar.
    fn runs(&self, call: &open_values::Call<'_>) -> open_values::Runs {
        let cx = self.engine.cx;
        // A builtin scalar whatever the call is handed (`str(x)`, `len(x)`): the callee fixes
        // the class of what it gives.
        let fixes_scalar = |fqn: &str| {
            (cx.call_result(fqn, CalledThrough::Name, |_, _| None)).is_some_and(|t| {
                !t.members().is_empty()
                    && (t.members().iter()).all(|o| invokes::SCALARS.contains(&o.class.as_str()))
            })
        };
        let callee = self.ty(call.callee);
        let outside = match call.method {
            None => match callee.map(Ty::named) {
                Some([fqn]) => Some(fqn.clone()),
                _ => None,
            },
            Some(method) => (self.engine.module_member(callee, method)).or_else(|| {
                match cx.resolve_method(callee.and_then(Ty::val).as_ref(), method) {
                    Callee::External(fqn) => Some(fqn),
                    _ => None,
                }
            }),
        };
        match outside.filter(|fqn| !cx.project.in_project_module(fqn)) {
            Some(fqn) if fixes_scalar(&fqn) => open_values::Runs::Scalar,
            Some(_) => open_values::Runs::Outside,
            None => open_values::Runs::Other,
        }
    }

    /// A call of code heki does not resolve may keep any argument. A call of functions of the
    /// project keeps one where a function stores the parameter it binds or hands it to another
    /// call ([`resolver::FunctionDecl::passes_params`]: `found.append(item)`), or where no
    /// declared parameter binds it (`*args`, `**kwargs`, an argument past an unpacked one).
    fn keeps(&self, call: &open_values::Call<'_>, arg: VarId) -> bool {
        let cx = self.engine.cx;
        let callee = self.ty(call.callee).and_then(Ty::val);
        let resolved = match call.method {
            None => cx.resolve_call(callee.as_ref()),
            Some(method) => cx.resolve_method(callee.as_ref(), method),
        };
        let position = (call.args.iter().position(|a| *a == arg))
            .and_then(|i| u8::try_from(i).ok())
            .filter(|i| call.star_from.is_none_or(|s| *i < s));
        let keyword = (call.kwargs.iter()).find_map(|(k, a)| (*a == arg).then_some(k.as_deref()));
        // The parameter `arg` binds in `d`, the receiver first where the call binds it to `d`
        // (no static method of a subclass overriding an instance method).
        let param = |d: &resolver::FunctionDecl, binds: bool| {
            let first = u8::from(binds && !d.is_staticmethod);
            match position {
                Some(i) => Some(i.saturating_add(first)).filter(|p| *p < d.positional_params),
                None => (keyword.flatten())
                    .and_then(|name| d.param_names.iter().position(|n| n == name))
                    .and_then(|p| u8::try_from(p).ok())
                    .filter(|p| *p >= d.positional_only && *p < d.named_params),
            }
        };
        resolved.into_project().is_none_or(|(keys, binds)| {
            keys.iter().any(|key| {
                cx.project.function_decl(key).is_none_or(|d| {
                    param(d, binds).is_none_or(|p| {
                        (d.passes_params.checked_shr(p.into())).is_none_or(|m| m & 1 == 1)
                    })
                })
            })
        })
    }

    fn zips(&self, callee: VarId) -> bool {
        matches!(self.ty(callee), Some(Ty::Ref(fqn)) if fqn == ZIP)
    }
}

/// The builtin pairing the items of iterables by position.
const ZIP: &str = "builtins.zip";

/// The catalog APIs handing back what a callable returns (`asyncio.to_thread(f, x)`) that one
/// call is followed through, each running the next (`to_thread(run_in_threadpool, f)`).
pub(crate) const MAX_HANDED_CALLS: usize = 4;

/// What a call is of: the value a variable holds, or a method of a receiver.
#[derive(Clone, Copy)]
pub(crate) enum Called<'m> {
    Value(VarId),
    Method(VarId, &'m str),
}

/// The arguments a call passes on to the call it makes: of the callable a `functools.partial`
/// object holds, or of the one a catalog API runs ([`ResultOf`]).
pub(crate) struct HandedArgs {
    args: Vec<VarId>,
    kwargs: Vec<(Option<String>, VarId)>,
    star_from: Option<u8>,
}

impl HandedArgs {
    /// The arguments a call passes, as its own.
    pub(crate) fn new(
        args: &[VarId],
        kwargs: &[(Option<String>, VarId)],
        star_from: Option<u8>,
    ) -> Self {
        Self {
            args: args.to_vec(),
            kwargs: kwargs.to_vec(),
            star_from,
        }
    }

    pub(crate) fn passed(&self) -> Passed<'_> {
        Passed::new(&self.args, &self.kwargs, self.star_from)
    }

    /// The callable a call of a `functools.partial` object calls, and what it passes it: the
    /// arguments the object holds, then the call's ([`crate::partial::Partial::called_with`]).
    pub(crate) fn held(held: crate::partial::PartialCall) -> (VarId, Self) {
        let args = Self {
            args: held.args,
            kwargs: held.kwargs,
            star_from: held.star_from,
        };
        (held.callable, args)
    }

    /// [`Self::held`] for a call of `partial` passing these arguments; `None` when a mapping
    /// unpacked may replace a keyword it holds.
    pub(crate) fn through_partial(
        &self,
        partial: crate::partial::Partial,
    ) -> Option<(VarId, Self)> {
        partial
            .called_with(&self.args, &self.kwargs, self.star_from)
            .map(Self::held)
    }

    /// The callable a call of a catalog API runs ([`ResultOf`]), at position `of.arg`, and what
    /// it passes it: the positional arguments after it and, with `of.keywords`, the call's
    /// keywords. `None` when it is not passed by position, or `*` unpacking may move it.
    pub(crate) fn of(of: ResultOf, call: Passed<'_>) -> Option<(VarId, HandedArgs)> {
        let k = usize::from(of.arg);
        if call.star_from.is_some_and(|s| usize::from(s) <= k) {
            return None;
        }
        let args = HandedArgs {
            args: call.args.get(k + 1..)?.to_vec(),
            kwargs: if of.keywords {
                call.kwargs.to_vec()
            } else {
                Vec::new()
            },
            star_from: call.star_from.map(|s| s - of.arg - 1),
        };
        Some((call.args[k], args))
    }
}

/// `f` is a lambda whose body does not yield: calling it gives the value of its body.
fn is_plain_lambda(f: &IrFunction) -> bool {
    f.name == "<lambda>" && f.kind == FunctionKind::Sync
}

/// The passes the inference takes at most; the corpora need seven at most.
const MAX_PASSES: usize = 24;

struct Engine<'e, 'a> {
    cx: &'e TypeCtx<'a>,
    f: &'e IrFunction,
    shape: &'e FnShape<'e>,
    owner: Option<String>,
    /// The instance `Self` stands for in a method's annotations.
    self_ty: Option<Ty>,
    /// Module and class bodies read unassigned names from the globals and builtins.
    reads_globals: bool,
    facts: Vec<Fact>,
    /// The declared types of annotated local names, and of the variables named like them.
    names: FxHashMap<String, Ty>,
    declared: FxHashMap<VarId, Ty>,
    /// Integer constants, with the span of their literal.
    ints: FxHashMap<VarId, (i64, Span)>,
    /// How many targets the unpacking assignments of each variable have (`a, b = pair`).
    unpacked: FxHashMap<VarId, usize>,
    /// Container displays built in the function (`[]`, `{}`, `set()` is a call), by kind.
    displays: FxHashMap<VarId, BuiltinKind>,
    /// The augmented assignments that give a display back (`xs += ys`), each operator of the
    /// chain from the display changing it in place, with the display and its kind.
    kept_displays: FxHashMap<VarId, (VarId, BuiltinKind)>,
    /// The displays the function changes through a variable that may hold another object
    /// ([`Self::collect_joined`]).
    joined_displays: FxHashSet<VarId>,
    /// The items (or keys) and values added to each display after it is built.
    added: FxHashMap<VarId, (Elem, Elem)>,
    /// The facts of the closure cells of enclosing functions the function can read, by name.
    cells: FxHashMap<String, Fact>,
    /// [`Seed::open_cells`].
    open_cells: FxHashSet<String>,
    /// The variable a child scope reads its iterated value from, where it is open
    /// ([`Seed::iterated_open`]).
    open_iterated: Option<VarId>,
    /// The closure cells the function binds, by name.
    own_cells: FxHashMap<String, OwnCell>,
    /// The position of each variable binding one of those cells (the cell it is named after)
    /// among the cell's variables.
    bound_at: FxHashMap<VarId, usize>,
    nested_read: bool,
    /// The parameters typed with heki's guess at their classes ([`TypeCtx::seeded_param`]).
    guessed_params: Vec<VarId>,
    /// The parameters whose class the code states ([`established_values`]): the receiver a
    /// method binds, and one whose annotation declares classes only they and their subclasses
    /// pass to `isinstance` (R2).
    stated_params: Vec<VarId>,
    changed: bool,
    /// A pass added items to a display.
    added_changed: bool,
    /// A pass handed a child scope one of the function's cells before every binding of it was
    /// computed.
    cells_deferred: Cell<bool>,
    /// The answers of [`Self::only_receives`], which the code alone decides.
    only_receives: RefCell<FxHashMap<VarId, bool>>,
    /// `isinstance` narrowing (only for functions that call a function named `isinstance`).
    narrowing: Option<Narrowing<'e>>,
    /// What `isinstance` checks guarding the current block give its variables.
    cur: Narrowed,
    /// [`Self::implied`] of each condition, truth, block of the narrowed types it starts from,
    /// and depth, while one block is entered: a condition reaches the same phi through many
    /// paths (a loop header's phi is an input of itself on each `continue`).
    implied_memo: RefCell<FxHashMap<(VarId, bool, BlockId, u8), Narrowed>>,
    /// How many calls of a value through its `__call__` are in progress ([`Self::called`]): a
    /// class whose `__call__` is declared as itself (or as a class declaring it back) calls
    /// itself forever.
    call_depth: Cell<u8>,
    /// The value of the body of each lambda the function makes and calls (by the variable
    /// holding it), as the function's cells hold in this pass: what calling the lambda gives.
    lambda_bodies: RefCell<FxHashMap<VarId, Elem>>,
    /// The lambdas a call's transfer called before the pass typed their bodies: the variable
    /// holding each, and its scope.
    lambdas_called: RefCell<Vec<(VarId, FunctionId)>>,
    /// The variables the scope stores in each cell of an enclosing function that it alone stores
    /// ([`Nesting::stored_by_one`]), by the name it stores it with.
    own_stores: StoreCells,
    /// The variable of the store of one of those cells that each read of it sees
    /// ([`own_store_reads`]).
    store_read: FxHashMap<VarId, VarId>,
    /// What the child scopes the function runs store in its cells, by name
    /// ([`ChildOut::stored`]).
    child_stored: RefCell<FxHashMap<String, Fact>>,
    /// A pass added a value to `child_stored`.
    child_stored_grew: Cell<bool>,
    /// The calls an identity test with an `object()` sentinel tests the result of, by the
    /// variable of the result, with the arguments naming the sentinels the tests name
    /// ([`Engine::sentinel_test`]).
    sentinel_calls: FxHashMap<VarId, Vec<VarId>>,
    /// By each of those calls and arguments, whether the call gives no instance of `object` but
    /// the sentinel the argument names: typed as if it did not pass the argument
    /// ([`Engine::is_left_out`]), it gives none.
    only_sentinel: FxHashMap<(VarId, VarId), bool>,
    /// The argument the call being typed again is typed without.
    left_out_arg: Cell<Option<VarId>>,
}

/// An identity test with an `object()` sentinel ([`Engine::sentinel_test`]).
struct SentinelTest {
    /// The value tested.
    value: VarId,
    /// The test is `is not`.
    is_not: bool,
    /// The result of the call handed the sentinel, which `value` copies, and the argument naming
    /// the sentinel.
    call: VarId,
    arg: VarId,
}

/// A closure cell the function binds.
struct OwnCell {
    /// The variables the function binds it to: its parameters and the instructions naming it.
    vars: Vec<VarId>,
    /// Their facts as bound, not as the `isinstance` checks of a block narrow them.
    bound: BoundFacts,
}

/// Facts in a fixed order, joined pairwise up a balanced tree: a new fact for one of them updates
/// the join in a step per level. A cell bound many times and read by a child scope created
/// after each binding is then read without folding every binding again.
struct BoundFacts {
    /// The facts from `width` on, padded with unset ones; below `width`, the join of each node's
    /// two children, the root at 1.
    nodes: Vec<Fact>,
    width: usize,
    /// How many of the facts are unset.
    unset: usize,
}

impl BoundFacts {
    fn new(facts: Vec<Fact>, cx: &TypeCtx<'_>) -> Self {
        let width = facts.len().next_power_of_two();
        let unset = facts.iter().filter(|f| **f == Fact::Unset).count();
        let mut nodes = vec![Fact::Unset; width];
        nodes.extend(facts);
        nodes.resize(2 * width, Fact::Unset);
        for node in (1..width).rev() {
            nodes[node] = nodes[2 * node].join(&nodes[2 * node + 1], cx);
        }
        Self {
            nodes,
            width,
            unset,
        }
    }

    /// Replaces fact `i` with `fact`, which is set: a computed value never becomes unset again.
    fn set(&mut self, i: usize, fact: Fact, cx: &TypeCtx<'_>) {
        let mut node = self.width + i;
        if self.nodes[node] == Fact::Unset {
            self.unset -= 1;
        }
        self.nodes[node] = fact;
        while node > 1 {
            node /= 2;
            self.nodes[node] = self.nodes[2 * node].join(&self.nodes[2 * node + 1], cx);
        }
    }

    fn joined(&self) -> &Fact {
        &self.nodes[1]
    }
}

/// The cells of enclosing functions that a scope stores in, by name: the join of what the scope
/// stores in each, kept as [`BoundFacts`] so that reads of a cell no single store reaches take it
/// from one joined fact, however many stores and reads there are.
#[derive(Default)]
struct StoreCells {
    cells: FxHashMap<String, BoundFacts>,
    /// The cell and the position among its stores of each variable stored.
    at: FxHashMap<VarId, Vec<(String, usize)>>,
}

impl StoreCells {
    /// The cells joining the stores `vars` (by cell name), from the facts `fact` gives their
    /// variables now. Joining takes a step per store of the budget.
    fn new(
        vars: FxHashMap<&str, Vec<VarId>>,
        budget: &Budget,
        fact: impl Fn(VarId) -> Fact,
        cx: &TypeCtx<'_>,
    ) -> Self {
        // Past the budget the joined fact is what a read sees without a store of its own too.
        budget.take(vars.values().map(Vec::len).sum());
        let mut out = Self::default();
        for (name, vars) in vars {
            for (i, v) in vars.iter().enumerate() {
                out.at.entry(*v).or_default().push((name.to_owned(), i));
            }
            let facts = vars.iter().map(|v| fact(*v)).collect();
            out.cells
                .insert(name.to_owned(), BoundFacts::new(facts, cx));
        }
        out
    }

    /// What the scope stores in cell `name`, joined: `Unset` when it stores nothing there.
    fn joined(&self, name: &str) -> Fact {
        self.cells
            .get(name)
            .map_or(Fact::Unset, |c| c.joined().clone())
    }

    fn binds(&self, var: VarId) -> bool {
        self.at.contains_key(&var)
    }

    /// Hands the new fact of `var` to the cells it is stored in.
    fn set_stored(&mut self, var: VarId, fact: &Fact, cx: &TypeCtx<'_>) {
        for (name, i) in self.at.get(&var).into_iter().flatten() {
            if let Some(cell) = self.cells.get_mut(name) {
                cell.set(*i, fact.clone(), cx);
            }
        }
    }
}

/// The CFG facts `isinstance` narrowing needs, and the narrowed types at each block's entry
/// (`None` until a pass reaches the block).
struct Narrowing<'e> {
    defs: FxHashMap<VarId, &'e InstKind>,
    /// The value each variable names where it is another's ([`values_named`]): a copy names
    /// the value its source holds, so a check of one narrows them all (`isinstance(v := x.f,
    /// C)` tests the value the walrus copies into `v`).
    value_of: FxHashMap<VarId, VarId>,
    /// The variables the checks that narrow a value test (`items` of `isinstance(items, list)`,
    /// a class pattern's subject): the names a type checker narrows ([`NarrowedVals::narrows_name`]).
    tested: RefCell<FxHashSet<VarId>>,
    /// Each phi with its block.
    phis: FxHashMap<VarId, (BlockId, &'e PhiNode)>,
    entry: Vec<Option<Narrowed>>,
}

impl Narrowing<'_> {
    /// The variable naming the value `var` names ([`Self::value_of`]).
    fn value(&self, var: VarId) -> VarId {
        self.value_of.get(&var).copied().unwrap_or(var)
    }
}

/// An operand not typed yet adds nothing yet.
impl Operands for Engine<'_, '_> {
    fn operand_item(&self, v: VarId) -> Elem {
        self.fact(v).elem()
    }

    fn operand_items(&self, v: VarId) -> Elem {
        self.items_of(v)
    }

    fn operand_entries(&self, v: VarId) -> (Elem, Elem) {
        self.mapping(v)
    }
}

impl<'e, 'a> Engine<'e, 'a> {
    fn new(cx: &'e TypeCtx<'a>, shape: &'e FnShape<'e>, seed: Seed) -> Self {
        let f = shape.f;
        let mut engine = Self {
            cx,
            f,
            shape,
            owner: cx.owner_fqn(f),
            self_ty: cx.owner_fqn(f).map(Ty::inst),
            reads_globals: f.is_module_body || f.is_class_body,
            facts: vec![Fact::Unset; f.var_names.len()],
            names: FxHashMap::default(),
            declared: FxHashMap::default(),
            ints: FxHashMap::default(),
            unpacked: FxHashMap::default(),
            displays: FxHashMap::default(),
            kept_displays: FxHashMap::default(),
            joined_displays: FxHashSet::default(),
            added: FxHashMap::default(),
            cells: seed.cells,
            open_cells: seed.open_cells,
            open_iterated: None,
            own_cells: FxHashMap::default(),
            bound_at: FxHashMap::default(),
            nested_read: false,
            guessed_params: Vec::new(),
            stated_params: Vec::new(),
            changed: false,
            added_changed: false,
            cells_deferred: Cell::new(false),
            only_receives: RefCell::default(),
            narrowing: None,
            cur: Narrowed::default(),
            implied_memo: RefCell::default(),
            call_depth: Cell::new(0),
            lambda_bodies: RefCell::default(),
            lambdas_called: RefCell::default(),
            own_stores: StoreCells::default(),
            store_read: FxHashMap::default(),
            child_stored: RefCell::default(),
            child_stored_grew: Cell::new(false),
            sentinel_calls: FxHashMap::default(),
            only_sentinel: FxHashMap::default(),
            left_out_arg: Cell::new(None),
        };
        engine.seed_params();
        for (i, t) in seed.params {
            let var = f.params[i].var.0 as usize;
            // A declaration of `Any` or `object` says nothing the seed does not.
            let fact = &engine.facts[var];
            if *fact == Fact::Unknown || matches!(fact, Fact::Known(t) if names_no_class(t)) {
                engine.facts[var] = t.map_or(Fact::Unset, Fact::Known);
            }
        }
        let iterated_open = seed.iterated_open;
        if let Some(seed) = seed.iterated {
            // The iterated value a child scope receives.
            let outer = (0u32..)
                .zip(&f.var_names)
                .find(|(_, n)| n.as_deref() == Some(".0"))
                .map(|(i, _)| VarId(i))
                .expect("child scopes read their iterated value from `.0`");
            engine.facts[outer.0 as usize] = seed.map_or(Fact::Unknown, Fact::Known);
            engine.open_iterated = iterated_open.then_some(outer);
        }
        engine.collect();
        engine
    }

    fn seed_params(&mut self) {
        let (cx, f) = (self.cx, self.f);
        let is_static = f.has_decorator(&["staticmethod"], heki_ast::Branches::Any);
        // Python hands `__new__` and the implicit class methods the class object first, as it
        // does a decorated class method.
        let is_classmethod = f.has_decorator(&["classmethod"], heki_ast::Branches::Any)
            || CLASS_FIRST_METHODS.contains(&f.name.as_str());
        for (i, p) in f.params.iter().enumerate() {
            // A registration context types the parameter it binds the registering object to as
            // that object's class, whatever the annotation says. It binds a named parameter
            // only: `*args` and `**kwargs` keep their annotations.
            let seeded = (cx.seeded_param(f, i)).filter(|_| !p.is_vararg && !p.is_kwarg);
            let fact = match &self.owner {
                Some(owner) if i == 0 && !is_static => {
                    // A class outside the owner's family that takes the method (`export =
                    // Store.export`, `Store.export(self)`) runs it on its own instances: the
                    // receiver may be another object, and a call on it may run other code. Read
                    // off its class, a class method stays bound to it.
                    let elsewhere = !is_classmethod && {
                        let module = cx.module_name();
                        cx.project
                            .bound_elsewhere(owner, module, &f.qualname, cx.asker())
                    };
                    if !elsewhere {
                        self.stated_params.push(p.var);
                    }
                    Fact::Known(match (is_classmethod, elsewhere) {
                        (true, _) => Ty::Class(owner.clone()),
                        (false, false) => Ty::inst(owner.as_str()),
                        (false, true) => Ty::inst(owner.as_str()).opened(),
                    })
                }
                _ if seeded.is_some() => seeded.map_or(Fact::Unknown, |(ty, guessed)| {
                    if guessed {
                        self.guessed_params.push(p.var);
                    }
                    Fact::Known(ty)
                }),
                _ => match p
                    .annotation
                    .as_deref()
                    .and_then(|a| cx.declared_param(f, a))
                    .and_then(|t| t.bind_self(self.self_ty.as_ref()))
                {
                    // `*args: T` is a tuple of `T`, `**kwargs: T` a dict of them.
                    Some(t) => Fact::Known(match t {
                        t if p.is_vararg => {
                            Ty::container("builtins.tuple", Args::items(Elem::Of(t)))
                        }
                        t if p.is_kwarg => Ty::container(
                            "builtins.dict",
                            Args::Map(
                                Box::new(Elem::Of(Ty::inst("builtins.str"))),
                                Box::new(Elem::Of(t)),
                            ),
                        ),
                        t => {
                            if declares_closed_classes(cx, &t) {
                                self.stated_params.push(p.var);
                            }
                            t
                        }
                    }),
                    // Each call collects the keyword arguments into a new dict, whatever its
                    // values are.
                    None if p.is_kwarg => Fact::Known(Ty::container(
                        "builtins.dict",
                        Args::Map(
                            Box::new(Elem::Of(Ty::inst("builtins.str"))),
                            Box::new(Elem::Unknown),
                        ),
                    )),
                    None => cx.fixture_param(f, i).map_or(Fact::Unknown, Fact::Known),
                },
            };
            self.facts[p.var.0 as usize] = fact;
        }
    }

    /// The identity test `kind` of a value with an `object()` sentinel the code names
    /// ([`Self::named_sentinel`]): `value is MISSING`, `MISSING is not value`, where `value` is
    /// what a call handed that sentinel gives ([`Self::given_sentinel`]).
    fn sentinel_test(&self, kind: &InstKind) -> Option<SentinelTest> {
        let InstKind::Compare {
            op: op @ (CompareOpKind::Is | CompareOpKind::IsNot),
            lhs,
            rhs,
            ..
        } = kind
        else {
            return None;
        };
        let (tested, sentinel) = match (self.named_sentinel(*lhs), self.named_sentinel(*rhs)) {
            (None, Some(sentinel)) => (*lhs, sentinel),
            (Some(sentinel), None) => (*rhs, sentinel),
            _ => return None,
        };
        let (call, arg) = self.given_sentinel(tested, &sentinel)?;
        Some(SentinelTest {
            value: tested,
            is_not: *op == CompareOpKind::IsNot,
            call,
            arg,
        })
    }

    /// The result of the call `value` copies, where the call is passed the sentinel `sentinel`
    /// (`rows.get(key, MISSING)`, `getattr(obj, name, MISSING)`, `next(items, MISSING)`), and the
    /// argument naming it.
    fn given_sentinel(&self, value: VarId, sentinel: &str) -> Option<(VarId, VarId)> {
        let call = self.shape.copy_root(value);
        let Some(InstKind::Call { args, kwargs, .. } | InstKind::MethodCall { args, kwargs, .. }) =
            self.shape.inst(call).map(|i| &i.kind)
        else {
            return None;
        };
        let names = |v: &VarId| self.named_sentinel(*v).as_deref() == Some(sentinel);
        let arg = (args.iter())
            .chain(kwargs.iter().map(|(_, v)| v))
            .find(|v| names(v));
        arg.map(|arg| (call, *arg))
    }

    /// Whether `var` is the argument the call being typed again is typed without (for
    /// [`Self::only_sentinel`]): the default it adds to the result adds nothing, and the argument
    /// cases and the parameters a project function hands on read it as left out.
    fn is_left_out(&self, var: VarId) -> bool {
        self.left_out_arg.get() == Some(var)
    }

    /// The `object()` sentinel ([`ProjectDecls::object_sentinel`]) `var` reads by its name: a
    /// global the module binds or imports, or a member of a module an import binds
    /// (`marks.MISSING`).
    fn named_sentinel(&self, var: VarId) -> Option<String> {
        let module = self.cx.module;
        let kind = |v: VarId| self.shape.inst(self.shape.copy_root(v)).map(|i| &i.kind);
        let fqn = match kind(var)? {
            InstKind::LoadGlobal { name, .. } => module.global_read(name),
            InstKind::AttrLoad { obj, attr, .. } => match kind(*obj) {
                Some(InstKind::LoadGlobal { name, .. }) => {
                    format!("{}.{attr}", module.fixed_import(name)?)
                }
                _ => return None,
            },
            _ => return None,
        };
        self.cx.project.object_sentinel(&fqn)
    }

    /// Whether the function calls a function declared `-> TypeIs[T]` or `-> TypeGuard[T]` by a
    /// name heki resolves before typing: a global name (`is_x(v)`), a member of the module a
    /// global name holds (`m.is_x(v)`), or a method of its own class on `self`
    /// (`self.is_x(v)`). Its narrowing is then collected as for `isinstance`.
    fn calls_predicate(&self) -> bool {
        let (cx, f) = (self.cx, self.f);
        let this = (self.owner.as_deref())
            .filter(|_| !f.has_decorator(&["staticmethod", "classmethod"], heki_ast::Branches::Any))
            .zip(f.params.first());
        let mut modules: FxHashMap<VarId, String> = FxHashMap::default();
        for i in f.blocks.iter().flat_map(|b| &b.insts) {
            match &i.kind {
                InstKind::LoadGlobal { dst, name, .. } | InstKind::LoadName { dst, name } => {
                    if let Ty::Ref(fqn) = cx.global(name) {
                        if cx.called_predicate(&fqn).is_some() {
                            return true;
                        }
                        modules.insert(*dst, fqn);
                    }
                }
                InstKind::MethodCall { recv, method, .. } => {
                    let found = match (modules.get(recv), this) {
                        (Some(m), _) => cx.called_predicate(&format!("{m}.{method}")),
                        (None, Some((owner, p))) if p.var == *recv => {
                            cx.method_predicate(owner, method)
                        }
                        (None, _) => None,
                    };
                    if found.is_some() {
                        return true;
                    }
                }
                _ => {}
            }
        }
        false
    }

    /// The facts the transfers look up: declared locals, constants, unpacking targets,
    /// copies, and displays (also as the in-place operators that keep them give them back).
    fn collect(&mut self) {
        let (cx, f) = (self.cx, self.f);
        let insts = || f.blocks.iter().flat_map(|b| &b.insts);
        let stored: FxHashSet<&str> = cx
            .nesting()
            .stored_by(f.id)
            .map(|(n, _)| n.as_str())
            .collect();
        let budget = Budget::of_function("cell stores", f);
        let mut store_vars: FxHashMap<&str, Vec<VarId>> = FxHashMap::default();
        if !stored.is_empty() {
            for i in insts() {
                if let InstKind::StoreDeref { name, value } = &i.kind
                    && stored.contains(name.as_str())
                {
                    store_vars.entry(name.as_str()).or_default().push(*value);
                }
            }
            self.store_read = own_store_reads(self.shape, &stored, &budget);
        }
        let mut sentinel_calls: FxHashMap<VarId, Vec<VarId>> = FxHashMap::default();
        for test in insts().filter_map(|i| self.sentinel_test(&i.kind)) {
            sentinel_calls.entry(test.call).or_default().push(test.arg);
        }
        self.sentinel_calls = sentinel_calls;
        if !f.class_patterns.is_empty()
            || !f.shape_patterns.is_empty()
            || !self.sentinel_calls.is_empty() || insts().any(|i| {
            matches!(&i.kind, InstKind::LoadGlobal { name, .. } | InstKind::LoadName { name, .. }
                if name == "isinstance")
        }) || self.calls_predicate()
        {
            let mut defs = FxHashMap::default();
            for i in insts() {
                if let Some(d) = i.kind.dst() {
                    defs.insert(d, &i.kind);
                }
            }
            let phis = f
                .blocks
                .iter()
                .flat_map(|b| b.phis.iter().map(move |p| (p.dst, (b.id, p))))
                .collect();
            // A load of a plain attribute of `self` names the value an earlier load read where
            // nothing between may change it, so a test of one narrows the other.
            let attr_budget = Budget::of_function("self attribute loads", f);
            let mut read_of = own_attr_reads(self.shape, cx, self.owner.as_deref(), &attr_budget);
            read_of.extend(self.store_read.iter().map(|(r, s)| (*r, *s)));
            let value_of = values_named(self.shape, &read_of);
            self.narrowing = Some(Narrowing {
                defs,
                value_of,
                tested: RefCell::default(),
                phis,
                entry: vec![None; f.blocks.len()],
            });
        }
        let locals = if f.local_annotations.is_empty() {
            LocalNames::default()
        } else {
            cx.local_names(f)
        };
        for ann in f
            .local_annotations
            .iter()
            .filter(|a| !a.target.contains('.'))
        {
            if let Some(t) = cx
                .module
                .resolve_annotation_ty_in(&ann.annotation, &locals)
                .and_then(|t| cx.declared_here(&t))
                .and_then(|t| t.bind_self(self.self_ty.as_ref()))
            {
                self.names.insert(ann.target.clone(), t);
            }
        }
        if !self.names.is_empty() {
            for (i, name) in (0u32..).zip(&f.var_names) {
                let var = VarId(i);
                if let Some(t) = name.as_deref().and_then(|n| self.names.get(n))
                    && !f.params.iter().any(|p| p.var == var)
                {
                    self.declared.insert(var, t.clone());
                }
            }
        }
        let own_stores = StoreCells::new(store_vars, &budget, |v| self.bound_fact(v), self.cx);
        self.own_stores = own_stores;
        let cell_vars = cell_bindings(f);
        if !cell_vars.is_empty() {
            self.nested_read = true;
        }
        for (name, vars) in cell_vars {
            self.bound_at
                .extend(vars.iter().enumerate().map(|(i, v)| (*v, i)));
            let facts = vars.iter().map(|v| self.bound_fact(*v)).collect();
            let bound = BoundFacts::new(facts, self.cx);
            self.own_cells
                .insert(name.to_owned(), OwnCell { vars, bound });
        }
        for inst in f.blocks.iter().flat_map(|b| &b.insts) {
            match &inst.kind {
                InstKind::Const {
                    dst,
                    literal: ConstLiteral::Int(n),
                } => {
                    self.ints.insert(*dst, (*n, inst.span));
                }
                InstKind::AllocBuiltin { dst, kind, .. } => {
                    self.displays.insert(*dst, *kind);
                }
                InstKind::DictLiteral { dst, .. } => {
                    self.displays.insert(*dst, BuiltinKind::Dict);
                }
                InstKind::MakeGenExpr { .. }
                | InstKind::Call {
                    callee_var: None, ..
                } => self.nested_read = true,
                _ => {}
            }
        }
        // In reverse postorder an operand comes before its users (only a phi, which ends a
        // chain, reaches back), so each result is decided from its operand's, once.
        for &bb in self.shape.rpo() {
            for inst in &f.block(bb).insts {
                if let InstKind::BinOp {
                    dst,
                    op,
                    lhs,
                    in_place: true,
                    ..
                } = &inst.kind
                    && let Some((root, kind)) = self.display_of(*lhs)
                    && display_changes_in_place(kind, *op)
                {
                    self.kept_displays.insert(*dst, (root, kind));
                }
            }
        }
        self.collect_joined();
        // An unpacking target loads its position with a constant spanning the target itself.
        for inst in f.blocks.iter().flat_map(|b| &b.insts) {
            if let InstKind::SubscriptLoad { obj, index, .. } = &inst.kind
                && let Some(&(n, at)) = self.ints.get(index)
                && at == inst.span
            {
                let len = usize::try_from(n).map_or(0, |n| n + 1);
                let slot = self.unpacked.entry(*obj).or_default();
                *slot = (*slot).max(len);
            }
        }
    }

    fn run(mut self) -> Inferred {
        let shape = self.shape;
        // Without loops every operand is computed before its users in reverse postorder: one
        // pass is final unless it added items to a display already computed, or handed a child
        // scope a cell bound later in the function.
        let acyclic = self.f.loops.is_empty();
        for pass in 1.. {
            if pass > MAX_PASSES {
                // A type a loop passes back through a chain of assignments takes a pass per
                // link: past the bound the types found so far are not final, so none is kept.
                self.facts.fill(Fact::Unknown);
                self.narrowing = None;
                break;
            }
            self.changed = false;
            self.added_changed = false;
            self.cells_deferred.set(false);
            self.child_stored_grew.set(false);
            // The cells the lambdas' bodies read may have grown.
            self.lambda_bodies.get_mut().clear();
            for &bb in shape.rpo() {
                let block = self.f.block(bb);
                self.enter(bb);
                for phi in &block.phis {
                    // A phi joins the inputs that have a value: one that never gets a value (an
                    // unassigned local, `None`) adds none, and a loop's back edge adds its value
                    // on the next pass.
                    let fact = phi
                        .incoming
                        .iter()
                        .filter(|(_, v)| *v != phi.dst)
                        .fold(Fact::Unset, |acc, (_, v)| acc.join(&self.fact(*v), self.cx));
                    self.update(phi.dst, fact);
                }
                for inst in &block.insts {
                    self.add_contents(inst);
                    if let Some(dst) = inst.kind.dst() {
                        let fact = match self.step(inst).map(|t| self.unlocked_from(inst, t)) {
                            Ok(Some(t)) => Fact::Known(t),
                            Ok(None) => Fact::Unknown,
                            Err(Pending) => Fact::Unset,
                        };
                        self.update(dst, fact);
                        // A call a sentinel test tests the result of, typed again without each
                        // sentinel, under the checks guarding its block.
                        for &arg in self.sentinel_calls.get(&dst).into_iter().flatten() {
                            self.left_out_arg.set(Some(arg));
                            let past = self.step(inst);
                            self.left_out_arg.set(None);
                            let only = matches!(past, Ok(Some(t))
                                if !t.members().iter().any(|o| o.class == "builtins.object"));
                            self.only_sentinel.insert((dst, arg), only);
                        }
                    }
                }
            }
            // Without loops a read of a cell comes after the child scopes storing in it run.
            let changed = self.changed || self.child_stored_grew.get();
            if !changed || acyclic && !self.added_changed && !self.cells_deferred.get() {
                break;
            }
        }
        self.cur.clear();
        self.implied_memo.get_mut().clear();
        let decided_inputs = self.decided_inputs();
        // The facts as transfers see them: a declared local has its declaration.
        let declared: Vec<(VarId, Fact)> =
            self.declared.keys().map(|v| (*v, self.fact(*v))).collect();
        let mut facts = std::mem::take(&mut self.facts);
        for (v, fact) in declared {
            facts[v.0 as usize] = fact;
        }
        let cells = self
            .own_cells
            .iter()
            .map(|(name, cell)| {
                let fact = cell.vars.iter().fold(Fact::Unset, |acc, v| {
                    acc.join(&facts[v.0 as usize], self.cx)
                });
                (name.clone(), fact)
            })
            .collect();
        let mut narrowed = Vec::new();
        let mut value_of = FxHashMap::default();
        let mut tested = FxHashSet::default();
        let mut decided = Vec::new();
        if let Some(n) = self.narrowing.take() {
            let entries: Vec<Narrowed> =
                n.entry.into_iter().map(Option::unwrap_or_default).collect();
            // An unknown class is kept even where the fact is already unknown: a copy declared
            // with a class gets it back from its declaration without the entry.
            narrowed = VarMap::filter_map_each(&entries, |v, (t, certainty)| {
                let own = t
                    .as_ref()
                    .is_some_and(|t| matches!(&facts[v.0 as usize], Fact::Known(f) if f == t));
                (!own).then(|| (t.clone(), *certainty))
            });
            // Every decided entry, also one whose type the fact already is: a value read from an
            // open closure cell is open where no narrowed entry is left.
            decided = VarMap::filter_map_each(&entries, |_, (_, certainty)| {
                (*certainty == Certainty::Decided).then_some(())
            });
            let narrows = narrowed.iter().any(|m| !m.is_empty());
            // A test deciding the class a value already has still reads a copy as the value it
            // names ([`open_values::open_values`], [`NarrowedVals::certain_val_at`]).
            if narrows || decided.iter().any(|m| !m.is_empty()) {
                value_of = n.value_of;
            }
            if narrows {
                tested = n.tested.into_inner();
            } else {
                narrowed.clear();
            }
        }
        let opened = VarMap::filter_map_each(&narrowed, |_, (_, certainty)| {
            (*certainty == Certainty::Open).then_some(())
        });
        let value = |v| value_of.get(&v).copied().unwrap_or(v);
        let opened_at =
            |bb: BlockId, v| (opened.get(bb.0 as usize)).is_some_and(|m| m.get(value(v)).is_some());
        let decided_at = |bb: BlockId, v| {
            (decided.get(bb.0 as usize)).is_some_and(|m| m.get(value(v)).is_some())
        };
        let f = self.f;
        let insts = || (f.blocks.iter()).flat_map(|b| b.insts.iter().map(|i| (b.id, i)));
        let open_values = if opened.iter().all(VarMap::is_empty)
            && self.open_cells.is_empty()
            && self.open_iterated.is_none()
        {
            FxHashSet::default()
        } else {
            let calls = TypedCalls {
                engine: &self,
                facts: &facts,
            };
            // What the function reads of an open closure cell, and the open iterable it is
            // handed.
            let read = insts().filter_map(|(_, i)| match &i.kind {
                InstKind::LoadDeref { dst, name }
                    if self.open_cells.contains(name) && !self.store_read.contains_key(dst) =>
                {
                    Some(*dst)
                }
                _ => None,
            });
            let received: Vec<VarId> = self.open_iterated.into_iter().chain(read).collect();
            open_values::open_values(
                shape,
                opened_at,
                decided_at,
                |phi, p| decided_inputs.contains(&(phi, p)),
                &calls,
                &received,
                |v| self.display_of(v),
            )
        };
        let open_cells = (self.own_cells.iter())
            .filter(|(_, cell)| cell.vars.iter().any(|v| open_values.contains(v)))
            .map(|(name, _)| name.clone())
            .collect();
        let some_open = !open_values.is_empty() || opened.iter().any(|m| !m.is_empty());
        let ExactInstances {
            vars: exact,
            members: exact_members,
        } = exact_instances(self.f, shape, &facts, self.cx);
        let established = established_values(shape, &facts, &exact, &self.stated_params);
        let guessed = (0u32..)
            .zip(&facts)
            .map(|(i, _)| VarId(i))
            .filter(|v| {
                let root = shape.copy_root(*v);
                !self.guessed_params.is_empty()
                    && self.guessed_params.contains(&root)
                    && facts[v.0 as usize] == facts[root.0 as usize]
            })
            .collect();
        let mut inferred = Inferred {
            facts,
            declared: self.names,
            nested_read: self.nested_read,
            cells,
            narrowed,
            value_of,
            tested,
            open_values,
            open_cells,
            open_children: FxHashSet::default(),
            decided,
            exact,
            established,
            exact_members,
            guessed,
        };
        // The child scopes handed an iterable that is open there.
        inferred.open_children = (insts().filter(|_| some_open))
            .filter_map(|(bb, i)| Some((bb, heki_ir::passed_iterable(&i.kind)?)))
            .filter(|&(bb, (_, v))| inferred.open_in(bb, v))
            .map(|(_, (child, _))| child)
            .collect();
        inferred
    }

    /// The fact of `var` (see [`Self::need`]).
    fn fact(&self, var: VarId) -> Fact {
        to_fact(self.need(var))
    }

    /// The type of `var` for a transfer that needs it. A declared local has its declaration, as
    /// for a type checker, unless what it holds is narrower: an instance of a subclass
    /// (`x: Base = Sub()`), or anything for a declaration of `Any` / `object`.
    fn need(&self, var: VarId) -> Result<Option<&Ty>, Pending> {
        let own = self.unnarrowed(var);
        if !self.cur.is_empty()
            && let Some(n) = &self.narrowing
            && let Some((narrowed, _)) = self.cur.get(n.value(var))
        {
            let Some(t) = narrowed else {
                return Ok(None);
            };
            // The checks narrow the value: a name bound where it was narrower (a copy on one of
            // the paths a block joins) keeps its own class.
            if let Ok(Some(o)) = own
                && o.join(t).as_ref() == Some(t)
            {
                return own;
            }
            return Ok(Some(t));
        }
        own
    }

    /// What a child scope the function runs produces; what it stores in the function's cells
    /// joins [`Self::child_stored`].
    fn produced(&self, out: ChildOut) -> Elem {
        if !out.stored.is_empty() {
            let mut known = self.child_stored.borrow_mut();
            for (name, fact) in out.stored.iter() {
                let slot = known.entry(name.clone()).or_insert(Fact::Unset);
                let joined = slot.join(fact, self.cx);
                if joined != *slot {
                    *slot = joined;
                    self.child_stored_grew.set(true);
                }
            }
        }
        out.produced
    }

    /// The facts of the cells the inference of child scope `id` reads, as the function hands
    /// them to it now: its own from the values bound to them so far, the others as it received
    /// them.
    fn child_cells(&self, id: FunctionId) -> CellFacts {
        let nesting = self.cx.nesting();
        nesting
            .read_by(id)
            .map(|(name, captured)| {
                let fact = match nesting.bound_besides(captured, id) {
                    Some((owner, bound)) if *owner == self.f.id => self.own_cell(bound),
                    Some(_) => self.cells[name].clone(),
                    None => Fact::Unknown,
                };
                (name.clone(), fact)
            })
            .collect()
    }

    /// The fact of the cell `name` the function binds, from the values bound to it so far: a
    /// binding not computed yet adds none, and asks for another pass.
    fn own_cell(&self, name: &str) -> Fact {
        let bound = &self.own_cells[name].bound;
        if bound.unset > 0 {
            self.cells_deferred.set(true);
        }
        bound.joined().clone()
    }

    /// The fact of `var` as bound to the cell it is named after, not as the `isinstance` checks
    /// of the current block narrow it.
    fn bound_fact(&self, var: VarId) -> Fact {
        to_fact(self.unnarrowed(var))
    }

    /// Hands the new fact of `var` to the cell it binds, if it binds one.
    fn rebind(&mut self, var: VarId) {
        if !self.bound_at.contains_key(&var) && !self.own_stores.binds(var) {
            return;
        }
        let fact = self.bound_fact(var);
        let cx = self.cx;
        self.own_stores.set_stored(var, &fact, cx);
        let Some(&i) = self.bound_at.get(&var) else {
            return;
        };
        let cell = self.f.var_name(var).and_then(|n| self.own_cells.get_mut(n));
        cell.expect("a variable binds the cell it is named after")
            .bound
            .set(i, fact, cx);
    }

    /// Whether reading `__class__` on a value of `t`, an instance of project classes, gives
    /// its class ([`ProjectDecls::reads_own_class`] of each).
    fn reads_own_class(&self, t: &Ty) -> bool {
        let (project, kb) = (self.cx.project, self.cx.kb);
        let members = t.members();
        !members.is_empty()
            && (members.iter()).all(|o| {
                project.is_project_class(&o.class)
                    && project.reads_own_class(&o.class, kb, self.cx.asker())
            })
    }

    /// What `type(value)` returns for a value of type `t`: the class object of the instance's
    /// class ([`ProjectDecls::class_object`]). An instance of a protocol is one of the classes
    /// implementing it ([`ProjectDecls::protocol_implementers`], as a call on it dispatches).
    /// For more than one class (a union, several implementations), one of their class objects:
    /// each class or a project subclass of it, named one by one, as a [`Ty::Class`] holds one
    /// class. `value.__class__` is this only where reading it gives the class
    /// ([`Self::reads_own_class`]): a class or a subclass may rebind it, as proxies do.
    fn class_of(&self, t: &Ty) -> Option<Ty> {
        let project = self.cx.project;
        let mut classes: Vec<&str> = Vec::new();
        for o in t.members() {
            match project.protocol_implementers(&o.class, self.cx.asker()) {
                Some([]) => return None,
                Some(found) => classes.extend(found.iter().map(String::as_str)),
                None => classes.push(&o.class),
            }
        }
        if let [class] = classes[..] {
            return project.class_object(class);
        }
        let mut named = Vec::new();
        for class in classes {
            let Some(Ty::Class(class)) = project.class_object(class) else {
                return None;
            };
            named.extend(project.subclasses_of(&class, self.cx.asker()));
            named.push(class);
        }
        Ty::one_of(named)
    }

    /// [`Self::need`] without the `isinstance` checks guarding the current block.
    fn unnarrowed(&self, var: VarId) -> Result<Option<&Ty>, Pending> {
        let inferred = match &self.facts[var.0 as usize] {
            Fact::Known(t) => Ok(Some(t)),
            Fact::Unknown => Ok(None),
            Fact::Unset => Err(Pending),
        };
        self.declared_or_inferred(inferred, self.declared.get(&var))
    }

    /// The type of a value an annotation declares (an annotated local, the result of
    /// `typing.cast`): the declaration types what nothing else types, and never replaces what
    /// the value is inferred to hold when that is narrower ([`ProjectDecls::narrower`]: an
    /// instance of a subclass, anything for a declaration of `Any` / `object`).
    fn declared_or_inferred<'t>(
        &self,
        inferred: Result<Option<&'t Ty>, Pending>,
        declared: Option<&'t Ty>,
    ) -> Result<Option<&'t Ty>, Pending> {
        match (inferred, declared) {
            (Ok(Some(t)), Some(d)) if !self.cx.project.narrower(t, d, self.cx.kb) => Ok(Some(d)),
            (Ok(Some(t)), _) => Ok(Some(t)),
            (_, Some(d)) => Ok(Some(d)),
            (inferred, None) => inferred,
        }
    }

    /// Start block `bb`: the narrowed types at its entry are those every reached predecessor
    /// hands it (a predecessor's own, and what its branch condition implies on this edge).
    fn enter(&mut self, bb: BlockId) {
        // The predecessors' narrowed types come from their entries, not the last block's.
        self.cur.clear();
        self.implied_memo.get_mut().clear();
        let Some(n) = &self.narrowing else {
            return;
        };
        let mut entry: Option<Narrowed> = None;
        for &p in self.shape.preds(bb) {
            let Some(edge) = self.edge(n, p, bb) else {
                continue;
            };
            entry = Some(match entry {
                None => edge,
                Some(acc) => intersect(acc, &edge),
            });
        }
        let entry = entry.unwrap_or_default();
        self.cur.clone_from(&entry);
        if let Some(n) = &mut self.narrowing {
            n.entry[bb.0 as usize] = Some(entry);
        }
    }

    /// The narrowed types predecessor `p` hands `bb`: its own, and what its branch condition
    /// implies on this edge. `None` when no pass reached `p`.
    fn edge(&self, n: &Narrowing<'_>, p: BlockId, bb: BlockId) -> Option<Narrowed> {
        let mut edge = n.entry[p.0 as usize].clone()?;
        if let Terminator::Branch { cond, then_bb, .. } = &self.f.block(p).terminator {
            edge.extend(self.implied(n, *cond, *then_bb == bb, p, 0));
        }
        Some(edge)
    }

    /// Each phi and predecessor whose input a true test decides the class of on the edge it
    /// comes in by ([`Certainty::Decided`]), within the type the phi takes it as, in a function
    /// where a test leaves a value open: what [`open_values::open_values`] reads of a phi's inputs.
    /// The phi takes an input as the checks guarding its own block narrow it, or as inferred.
    fn decided_inputs(&self) -> FxHashSet<(VarId, BlockId)> {
        let mut out = FxHashSet::default();
        let Some(n) = &self.narrowing else {
            return out;
        };
        let open = VarMap::filter_map_each(n.entry.iter().flatten(), |_, (_, c)| {
            (*c == Certainty::Open).then_some(())
        });
        if open.iter().all(VarMap::is_empty) {
            return out;
        }
        for b in self.f.blocks.iter().filter(|b| !b.phis.is_empty()) {
            let at = n.entry[b.id.0 as usize].as_ref();
            let taken = |v: VarId| match at.and_then(|at| at.get(n.value(v))) {
                Some((t, _)) => t.clone(),
                None => self.need(v).ok().flatten().cloned(),
            };
            for &p in self.shape.preds(b.id) {
                let edge = self.edge(n, p, b.id).unwrap_or_default();
                // The phi takes the input as a class the decided one is within.
                let decided = |v: VarId| {
                    (edge.get(n.value(v))).is_some_and(|(t, c)| {
                        *c == Certainty::Decided
                            && (taken(v).zip(t.as_ref())).is_some_and(|(k, t)| k.join(t) == Some(k))
                    })
                };
                for phi in &b.phis {
                    if (phi.incoming.iter()).any(|(q, v)| *q == p && decided(*v)) {
                        out.insert((phi.dst, p));
                    }
                }
            }
        }
        out
    }

    /// The narrowed types that `cond` being `truth` implies, where the narrowed types at the
    /// entry of `from` hold: `isinstance(x, C)` and `x is not MISSING` of an `object()` sentinel
    /// (with `not`, and through the values `and` / `or` join).
    fn implied(
        &self,
        n: &Narrowing<'_>,
        cond: VarId,
        truth: bool,
        from: BlockId,
        depth: u8,
    ) -> Narrowed {
        let key = (cond, truth, from, depth);
        if let Some(known) = self.implied_memo.borrow().get(&key) {
            return known.clone();
        }
        let out = self.implied_once(n, cond, truth, from, depth);
        self.implied_memo.borrow_mut().insert(key, out.clone());
        out
    }

    fn implied_once(
        &self,
        n: &Narrowing<'_>,
        cond: VarId,
        truth: bool,
        from: BlockId,
        depth: u8,
    ) -> Narrowed {
        let mut out = Narrowed::default();
        if depth > 8 {
            return out;
        }
        if let Some(&(block, phi)) = n.phis.get(&cond) {
            // `a and b` / `a or b`: the inputs that can be `truth` here, each with the narrowed
            // types of its path.
            let mut joined: Option<Narrowed> = None;
            for (p, v) in &phi.incoming {
                let Some(path) = &n.entry[p.0 as usize] else {
                    return out;
                };
                if let Terminator::Branch {
                    cond: c,
                    then_bb,
                    else_bb,
                } = &self.f.block(*p).terminator
                    && c == v
                {
                    let target = if truth { else_bb } else { then_bb };
                    if *target == block {
                        continue;
                    }
                }
                let mut facts = path.clone();
                facts.extend(self.implied(n, *v, truth, *p, depth + 1));
                joined = Some(match joined {
                    None => facts,
                    Some(acc) => intersect(acc, &facts),
                });
            }
            return joined.unwrap_or_default();
        }
        // A class pattern tests its subject as `isinstance(subject, class)` does.
        if let Some(p) = self.f.class_pattern(cond) {
            self.narrow_instance(n, p.subject, p.class, truth, from, &mut out);
            return out;
        }
        // A sequence or mapping pattern that matches tests its subject as `isinstance` with the
        // container classes does (PEP 634). One that fails may have failed on its length or keys.
        if let Some(PatternTest::Shape { subject, shape }) = self.f.pattern_test(cond) {
            if truth {
                let classes = match shape {
                    PatternShape::Mapping => MAPPING_PATTERN_CLASSES,
                    PatternShape::Sequence | PatternShape::IndexedSequence => {
                        SEQUENCE_PATTERN_CLASSES
                    }
                };
                let classes: Vec<String> = classes.iter().map(|&c| c.to_owned()).collect();
                // `Sequence` and `Mapping` are ABCs: a class registered with them matches too,
                // so the value is open as after a true test of an ABC.
                self.narrow_value(n, subject, (&classes, true, true, false), from, &mut out);
            }
            return out;
        }
        match n.defs.get(&cond) {
            Some(InstKind::UnaryOp {
                op: UnaryOpKind::Not,
                operand,
                ..
            }) => return self.implied(n, *operand, !truth, from, depth + 1),
            Some(InstKind::Copy { src, .. }) => {
                return self.implied(n, *src, truth, from, depth + 1);
            }
            Some(InstKind::Call {
                callee_var: Some(c),
                args,
                ..
            }) if args.len() >= 2
                && matches!(self.need(*c), Ok(Some(Ty::Ref(f))) if f == "builtins.isinstance") =>
            {
                self.narrow_instance(n, args[0], args[1], truth, from, &mut out);
            }
            Some(InstKind::Call {
                callee_var: Some(c),
                args,
                star_from,
                ..
            }) if !args.is_empty() && *star_from != Some(0) => {
                if let Ok(Some(Ty::Ref(f))) = self.need(*c)
                    && let Some(p) = self.cx.called_predicate(f)
                {
                    self.narrow_predicate(n, args[0], p, truth, from, &mut out);
                }
            }
            Some(InstKind::MethodCall {
                recv,
                method,
                args,
                star_from,
                ..
            }) if !args.is_empty() && *star_from != Some(0) => {
                if let Some(p) = self.called_method_predicate(*recv, method) {
                    self.narrow_predicate(n, args[0], p, truth, from, &mut out);
                }
            }
            Some(kind @ InstKind::Compare { .. }) => {
                if let Some(test) = self.sentinel_test(kind) {
                    self.narrow_by_sentinel(n, &test, truth != test.is_not, from, &mut out);
                }
            }
            _ => {}
        }
        out
    }

    /// What an identity test with an `object()` sentinel gives the value it tests, `holds` where
    /// the value is the sentinel (`value is MISSING` true), with the narrowed types at the entry
    /// of `from`. Where it fails, the value is not the sentinel, so the instances of `object`
    /// itself it may be leave, where the call handing the sentinel gives none but the sentinel
    /// ([`Self::only_sentinel`]): a sentinel is typed as an instance of `object`, as a value
    /// declared `object` is, so a call that may give another (`-> Row | object`, a stored value
    /// declared `object`) keeps them. Where it holds, the value is the sentinel, an instance of
    /// `object` itself, so the instances of other classes it may be leave. No type checker
    /// narrows a name so, so the test marks none as tested.
    fn narrow_by_sentinel(
        &self,
        n: &Narrowing<'_>,
        test: &SentinelTest,
        holds: bool,
        from: BlockId,
        out: &mut Narrowed,
    ) {
        let is_object = |o: &Obj| o.class == "builtins.object";
        let (x, (current, certainty)) = self.narrowed_at(n, test.value, from);
        let members = current.map_or(&[][..], Ty::members);
        let kept: Vec<Obj> = (members.iter())
            .filter(|o| is_object(o) == holds)
            .cloned()
            .collect();
        let narrows = match holds {
            true => !kept.is_empty(),
            false => self.only_sentinel.get(&(test.call, test.arg)) == Some(&true),
        };
        if kept.len() < members.len() && narrows {
            out.insert(x, (Ty::of_part(kept, members), certainty));
        }
    }

    /// The variable naming the value `value` names ([`Narrowing::value`]) and its type at the
    /// entry of `from`: as the checks before narrow it, or as inferred, and how certain its class
    /// is there ([`Certainty`]).
    fn narrowed_at<'n>(
        &'n self,
        n: &'n Narrowing<'_>,
        value: VarId,
        from: BlockId,
    ) -> (VarId, (Option<&'n Ty>, Certainty)) {
        let x = n.value(value);
        let current = match n.entry[from.0 as usize].as_ref().and_then(|at| at.get(x)) {
            Some((narrowed, certainty)) => (narrowed.as_ref(), *certainty),
            None => (self.need(value).ok().flatten(), Certainty::Held),
        };
        (x, current)
    }

    /// The [`TypePredicate`] a call of `method` on the value `recv` reads: a function of the
    /// module `recv` names ([`TypeCtx::called_predicate`]), or a method of the class of the
    /// instance it holds ([`TypeCtx::method_predicate`]).
    fn called_method_predicate(&self, recv: VarId, method: &str) -> Option<&'e TypePredicate> {
        let recv = self.need(recv).ok()?;
        if let Some(fqn) = self.module_member(recv, method) {
            return self.cx.called_predicate(&fqn);
        }
        match recv? {
            Ty::Inst(o) => self.cx.method_predicate(&o.class, method),
            _ => None,
        }
    }

    /// What a call of a function declared with the predicate `p` being `truth` gives the value
    /// `value` names (its first positional argument): what `isinstance(value, T)` being `truth`
    /// gives, where a false `TypeGuard` gives nothing.
    fn narrow_predicate(
        &self,
        n: &Narrowing<'_>,
        value: VarId,
        p: &TypePredicate,
        truth: bool,
        from: BlockId,
        out: &mut Narrowed,
    ) {
        if (truth || p.narrows_false)
            && let Some(classes) = predicate_classes(self.cx.project, p, truth)
        {
            self.narrow_value(n, value, (&classes, truth, false, false), from, out);
        }
    }

    /// What `isinstance(value, classes)` being `truth` gives the value `value` names, where the
    /// narrowed types at the entry of `from` hold. A true test of a class another class may pass
    /// ([`ProjectDecls::instance_test_open`]) leaves the value open ([`Narrowed`]). A class
    /// `classes` holds as one candidate ([`isinstance_classes`]: read through an import name
    /// that may hold another object) may be another class at run time: a true test leaves the
    /// value an instance of one candidate ([`Ty::opened`]), and a false one leaves it as it was.
    fn narrow_instance(
        &self,
        n: &Narrowing<'_>,
        value: VarId,
        classes: VarId,
        truth: bool,
        from: BlockId,
        out: &mut Narrowed,
    ) {
        if let Some((classes, candidate)) = self
            .need(classes)
            .ok()
            .flatten()
            .and_then(|t| isinstance_classes(self.cx.project, t))
        {
            if candidate && !truth {
                return;
            }
            let open = truth
                && (candidate
                    || (classes.iter()).any(|k| self.cx.project.instance_test_open(k, self.cx.kb)));
            self.narrow_value(n, value, (&classes, truth, open, candidate), from, out);
        }
    }

    /// What a test that the value `value` names is an instance of one of `classes` being
    /// `truth` gives it ([`Self::narrow`]), where the narrowed types at the entry of `from` hold.
    /// The value is open where the test is `open`, and where it was: a later test narrows what
    /// the open one left. Otherwise a true test of classes no other class passes decides its
    /// class where it leaves only instances of them ([`Certainty`]). Of `candidates`, classes
    /// that may be others at run time, what the test narrows the value to is one candidate
    /// ([`Ty::opened`]), and a value it leaves whole stays as it was.
    fn narrow_value(
        &self,
        n: &Narrowing<'_>,
        value: VarId,
        (classes, truth, open, candidates): (&[String], bool, bool, bool),
        from: BlockId,
        out: &mut Narrowed,
    ) {
        let (x, (current, was)) = self.narrowed_at(n, value, from);
        if let Some(t) = self.narrow(current, classes, truth) {
            // A value the test of classes that may be others at run time leaves whole stays as
            // it was. What it narrows the value to is one candidate.
            if candidates && t.as_ref() == current {
                return;
            }
            let t = t.map(|t| if candidates { t.opened() } else { t });
            // What the test alone gives: instances of the tested classes, each of them.
            let alone = || {
                self.narrow(None, classes, true)
                    .is_some_and(|only| only == t)
            };
            let certainty = if open || was == Certainty::Open {
                Certainty::Open
            } else if truth && alone() {
                Certainty::Decided
            } else {
                was
            };
            out.insert(x, (t, certainty));
            n.tested.borrow_mut().insert(value);
        }
    }

    /// The type of a value of type `t` once `isinstance(value, classes)` is `truth`, `None` when
    /// the test narrows nothing: true keeps the instances of those classes among what it may be,
    /// and meets each other instance with each tested class ([`Self::also_instance_of`]); a value
    /// of no known type is an instance of them, and so is one that may be another object than an
    /// instance it names ([`Obj::open`]); one candidate of the value's class
    /// ([`Opening::Candidate`]) is met as it is, and stays one. When the instances met are more
    /// classes than one type holds, the tested classes stand for them whole. False drops them
    /// unless a class has a custom metaclass. A value left with no instance is of unknown class
    /// ([`Narrowed`]). An instance false keeps excludes the tested project subclasses of its class
    /// ([`Obj::excluded`]).
    fn narrow(&self, t: Option<&Ty>, classes: &[String], truth: bool) -> Option<Option<Ty>> {
        let (project, kb) = (self.cx.project, self.cx.kb);
        let is_a = |c: &str| {
            classes
                .iter()
                .any(|k| c == k || project.specializes(c, k, kb))
        };
        let members = t.map_or(&[][..], Ty::members);
        if truth {
            if members.is_empty() || members.iter().any(|o| o.open > Some(Opening::Candidate)) {
                return Ty::of_members(classes.iter().map(|k| instance_of(k))).map(Some);
            }
            let passed: Vec<Obj> = members.iter().filter(|o| is_a(&o.class)).cloned().collect();
            let none_passed = passed.is_empty();
            let mut kept = passed.clone();
            let mut open: Vec<&String> = Vec::new();
            for o in members.iter().filter(|o| !is_a(&o.class)) {
                for k in classes {
                    match self.also_instance_of(o, k, Ty::part_limit(members)) {
                        Some(both) => kept.extend(both),
                        None => open.push(k),
                    }
                }
            }
            // A tested class heki cannot meet with an instance the value may be counts whole,
            // unless an instance it may be is one of the tested classes.
            if none_passed {
                kept.extend(open.into_iter().map(|k| instance_of(k)));
            }
            if kept.is_empty() {
                Some(None)
            } else {
                // The instances met make no type past `Ty::part_limit` classes: the value is then
                // what the instances passing the test make, or the tested classes whole when none
                // passes.
                let coarse = || {
                    if none_passed {
                        Ty::of_members(classes.iter().map(|k| instance_of(k)))
                    } else {
                        Ty::of_part(passed, members)
                    }
                };
                Ty::of_part(kept, members).or_else(coarse).map(Some)
            }
        } else {
            // A metaclass's `__instancecheck__` may reject an instance of its class or of a
            // subclass, so a false test rules out only classes `type` or `abc.ABCMeta` made.
            if classes.iter().any(|k| project.has_custom_metaclass(k)) {
                return None;
            }
            let kept: Vec<Obj> = members
                .iter()
                .filter(|o| !is_a(&o.class))
                .map(|o| self.excluding(o, classes))
                .collect();
            if members.is_empty() || kept.as_slice() == members {
                None
            } else if kept.is_empty() {
                Some(None)
            } else {
                Ty::of_part(kept, members).map(Some)
            }
        }
    }

    /// The instances an instance `o` that is no instance of the class `k` may be once
    /// `isinstance(o, k)` holds, `None` when heki cannot list them. A subclass of `o`'s class
    /// is what the test takes. Of a project protocol `k`, `o` keeps the classes implementing it
    /// that its class or a project subclass of it derives from, and rules out the others
    /// ([`Obj::excluded`]): a call on it runs every implementation of those, and is never
    /// complete, since a class may pass the test through `__getattr__` or a library base. A
    /// class kept is one a subclass may derive from below the first class implementing the
    /// protocol too (`class Child(Mixin, Both)`), whose method then runs first. Of
    /// another project class `k`, an instance of a project class (or `None`) keeps the project
    /// subclasses of its class deriving from `k`, and `None` when there is none: a class outside
    /// the project may be both, and the annotation may be wrong, so `k` counts whole. No class
    /// listed for a protocol: nothing implementing it is of `o`'s class, and the value is of
    /// unknown class. Past `most` subclasses no type holds them ([`Self::narrow`] then falls
    /// back, and a protocol counts whole), so one more is all a test needs to see.
    fn also_instance_of(&self, o: &Obj, k: &str, most: usize) -> Option<Vec<Obj>> {
        let (project, kb) = (self.cx.project, self.cx.kb);
        let asker = self.cx.asker();
        if project.specializes(k, &o.class, kb) {
            return Some(vec![instance_of(k)]);
        }
        let none = o.class == "builtins.NoneType";
        if !project.is_project_class(k)
            || project.has_custom_metaclass(k)
            || resolver::of_any_class(&o.class)
            || project.is_protocol(&o.class)
        {
            return None;
        }
        let class = project.canonical(&o.class);
        if project.is_protocol(k) {
            let roots = project.protocol_implementers(k, asker)?;
            let both = project.first_subclasses_of_both(&class, k, asker)?;
            let first = self.not_ruled_out(o, &both, most);
            if first.is_empty() {
                return Some(Vec::new());
            }
            // Every instance of `o`'s class implements the protocol: the value keeps its class.
            if first == [&class] {
                return Some(vec![o.clone()]);
            }
            // Past `most` classes the protocol counts whole, as a tested class does in
            // [`Self::narrow`].
            if first.len() > most {
                return Some(vec![instance_of(k)]);
            }
            // A class implementing it is ruled out when no class the value may be derives from
            // it, below the classes kept too: the answers are kept per class, as `both` is.
            let may_be = |r: &String| {
                (project.first_subclasses_of_both(&class, r, asker))
                    .is_none_or(|below| !self.not_ruled_out(o, &below, most).is_empty())
            };
            let excluded = Excluded::EMPTY.adding(roots.iter().filter(|r| !may_be(r)).cloned());
            return Some(vec![Obj {
                excluded,
                ..instance_of(k)
            }]);
        }
        if !none && !project.is_project_class(&class) {
            return None;
        }
        let both = project.first_subclasses_of_both(&class, k, asker)?;
        let first: Vec<Obj> = (self.not_ruled_out(o, &both, most).into_iter())
            .map(|c| instance_of(c))
            .collect();
        (!first.is_empty()).then_some(first)
    }

    /// The classes of `both` the instance `o` does not rule out ([`Obj::excluded`]). Past
    /// `most + 1` classes they are the first `most + 1` whatever `o` rules out: no type holds
    /// more than `most` ([`Self::also_instance_of`]), and reading which ones `o` rules out would
    /// take every class of `both` per test.
    fn not_ruled_out<'b>(&self, o: &Obj, both: &'b [String], most: usize) -> Vec<&'b String> {
        if both.len() > most + 1 {
            return both.iter().take(most + 1).collect();
        }
        (both.iter())
            .filter(|c| !self.cx.project.rules_out(&o.excluded, c))
            .collect()
    }

    /// The instance `o` once it is known to be an instance of none of `classes`: it excludes the
    /// project subclasses of its class among them.
    fn excluding(&self, o: &Obj, classes: &[String]) -> Obj {
        let project = self.cx.project;
        let subclasses = classes.iter().filter(|k| project.is_subclass(k, &o.class));
        Obj {
            excluded: o.excluded.adding(subclasses.cloned()),
            ..o.clone()
        }
    }

    fn update(&mut self, var: VarId, fact: Fact) {
        let slot = &mut self.facts[var.0 as usize];
        if *slot == fact {
            return;
        }
        let joined = slot.join(&fact, self.cx);
        if joined != *slot {
            *slot = joined;
            self.changed = true;
            self.rebind(var);
        }
    }

    /// [`TypeCtx::items`] of a type.
    fn items(&self, ty: Option<&Ty>) -> Elem {
        self.cx.items(ty)
    }

    /// [`Self::items`] of a variable (an unset one has none yet).
    fn items_of(&self, var: VarId) -> Elem {
        self.need(var).map_or(Elem::Empty, |t| self.items(t))
    }

    /// [`TypeCtx::dunder`] of an instance.
    fn dunder(&self, o: &Obj, name: &str, chosen: Overloads) -> Option<Ty> {
        self.cx.dunder(o, name, chosen)
    }

    /// What a call passes at position `index` or by `keyword`, for the catalog's argument cases
    /// (`resolver::passed_arg`): the argument's constant and its class. Nothing for the argument
    /// the call is typed without ([`Self::is_left_out`]).
    fn passed(
        &self,
        call: Passed<'_>,
        index: Option<u8>,
        keyword: Option<&str>,
    ) -> Option<ArgFact> {
        if call.unknown {
            return Some(ArgFact::default());
        }
        if let Some(out) = self.left_out_arg.get()
            && resolver::bound_arg(call.args, call.kwargs, call.star_from, (index, keyword))
                == BoundArg::Var(out)
        {
            return None;
        }
        let class = |v: VarId| {
            self.need(v)
                .ok()
                .flatten()
                .and_then(Ty::obj)
                .map(|o| o.class.clone())
        };
        resolver::passed_arg(
            call.args,
            call.kwargs,
            call.star_from,
            (index, keyword),
            |v| {
                let name_of = |n| match self.need(n).ok().flatten()? {
                    Ty::Ref(fqn) => Some(fqn.clone()),
                    _ => None,
                };
                resolver::arg_fact(
                    |d| self.shape.inst(d),
                    class,
                    name_of,
                    &|fqn| {
                        (self.cx.project)
                            .followed_module_variable(fqn, None, &self.cx.library)
                            .map(|o| o.class)
                    },
                    &|inst| self.cx.module_constant(inst, &name_of),
                    &|inst| self.cx.names_file_constant(inst, &name_of),
                    v,
                )
            },
        )
    }

    /// [`crate::partial::held_fact`] of `var`, a value a `functools.partial` object holds.
    fn held_fact(&self, var: VarId) -> ArgFact {
        let name_of = |n| match self.need(n).ok().flatten()? {
            Ty::Ref(fqn) => Some(fqn.clone()),
            _ => None,
        };
        crate::partial::held_fact(
            |d| self.shape.inst(d),
            name_of,
            &|inst| self.cx.module_constant(inst, &name_of),
            var,
        )
    }

    /// `t`, the type [`Self::step`] gives `inst`, marked [`Obj::unlocked`] or [`Obj::open`]
    /// when `inst` reads, calls, iterates, or awaits a value of an unlocked or open type: the
    /// result rests on the declaration or the call that typed the value.
    fn unlocked_from(&self, inst: &Inst, t: Option<Ty>) -> Option<Ty> {
        let read = self
            .read_through(&inst.kind)
            .and_then(|v| self.need(v).ok().flatten());
        let from_unlocked = read.is_some_and(Ty::is_unlocked);
        let from_open = read.and_then(Ty::opening);
        if from_unlocked {
            self.cx.library.note_environment_use();
        }
        let t = match t {
            Some(t) if from_unlocked => Some(t.unlocked()),
            t => t,
        };
        t.map(|t| self.made_off(&inst.kind, t.opened_as(from_open)))
    }

    /// `t`, what `kind` gives, marked with how a call reads the class it makes an instance of
    /// (`pkg.model.Backend()`, [`Opening::Attributes`]): pass 1, which types what stores bind,
    /// does not see that another module may store another object there.
    fn made_off(&self, kind: &InstKind, t: Ty) -> Ty {
        let module = self.cx.module;
        let Some(o) = t.obj().filter(|_| !module.completed) else {
            return t;
        };
        let text = match kind {
            InstKind::Call {
                callee_var: Some(callee),
                ..
            } => resolver::dotted_text(self.shape, *callee),
            InstKind::MethodCall { recv, method, .. } => {
                resolver::dotted_text(self.shape, *recv).map(|on| format!("{on}.{method}"))
            }
            _ => None,
        };
        let why = (text
            .filter(|text| module.resolve_dotted(text, true).as_ref() == Some(&o.class)))
        .and_then(|text| module.read_attributes(&text, &LocalNames::default()));
        t.opened_as(why)
    }

    fn step(&self, inst: &Inst) -> Step {
        let cx = self.cx;
        if let Some(namespace) = self.namespace(&inst.kind) {
            return namespace;
        }
        Ok(match &inst.kind {
            InstKind::Const {
                literal: ConstLiteral::None,
                ..
            } => return Err(Pending),
            InstKind::Const { dst, literal } => literal
                .builtin_kind()
                .map(|kind| self.display(*dst, kind, &[])),
            InstKind::AllocBuiltin { dst, kind, elems } => {
                Some(self.changed_through_join(*dst, self.display(*dst, *kind, elems)))
            }
            InstKind::DictLiteral { dst, entries } => {
                Some(self.changed_through_join(*dst, self.dict_display(*dst, entries)))
            }
            InstKind::Convert { dst, .. }
            | InstKind::Format { dst, .. }
            | InstKind::BuildString { dst, .. } => Some(self.display(*dst, BuiltinKind::Str, &[])),
            InstKind::LoadGlobal { name, .. } => return self.global(name),
            // An unassigned local of a function holds no value on this path.
            InstKind::LoadName { name, .. } if self.reads_globals => return self.global(name),
            // A child scope storing in the cell of a local the function never assigns binds it
            // (an assignment expression in a comprehension, PEP 572).
            InstKind::LoadName { name, .. } => {
                let stored = self.child_stored.borrow();
                return stored.get(name).map_or(Err(Pending), Fact::as_step);
            }
            InstKind::LoadDeref { dst, name } => {
                if let Some(stored) = self.store_read.get(dst) {
                    return Ok(self.need(*stored)?.cloned());
                }
                let outside = self.cells.get(name).cloned().unwrap_or(Fact::Unknown);
                return outside
                    .join(&self.own_stores.joined(name), self.cx)
                    .as_step();
            }
            // The cell holds what the function binds to it and what the scopes nested in it
            // store there. Only the stores of the comprehension and generator expression scopes
            // it creates are known here ([`Nesting::stored_by_children`]).
            InstKind::LoadCell { name, .. } => {
                if !(cx.nesting().stored_by_children).contains(&(self.f.id, name.clone())) {
                    return Fact::Unknown.as_step();
                }
                let stored = self.child_stored.borrow().get(name).cloned();
                return (self.own_cell(name))
                    .join(&stored.unwrap_or(Fact::Unset), cx)
                    .as_step();
            }
            InstKind::Import { .. } => cx.import_type(inst.span),
            InstKind::Copy { src, .. } => self.need(*src)?.cloned(),
            // An augmented assignment changing a built-in container in place gives the
            // container: the display it is, with what the function adds to it, or the type the
            // container has with what the operator adds.
            InstKind::BinOp {
                op,
                lhs,
                rhs,
                in_place: true,
                ..
            } => match self.display_of(*lhs) {
                Some((root, kind)) if display_changes_in_place(kind, *op) => {
                    self.need(root)?.cloned()
                }
                Some(_) => None,
                None => match self.need(*lhs)? {
                    Some(t @ Ty::Inst(o))
                        if self.cx.project.operator_changes_in_place(&o.class, *op) =>
                    {
                        let added = Added::of(&Change::Operator(*op, *rhs), self);
                        Some(t.with_added(&added))
                    }
                    // A project class defining the in-place method runs it, and what it returns
                    // is not known.
                    Some(Ty::Inst(o)) if self.defines_in_place(o, *op) => None,
                    // Without an in-place method (`path /= "a"`) the plain operator runs.
                    other => return self.operator(*op, (*lhs, other), *rhs),
                },
            },
            InstKind::BinOp {
                op,
                lhs,
                rhs,
                in_place: false,
                ..
            } => return self.operator(*op, (*lhs, self.need(*lhs)?), *rhs),
            InstKind::Await { value, .. } => match self.need(*value)? {
                Some(t) => return awaited(t),
                None => None,
            },
            // `with m as c` binds `m.__enter__()` (`async with`: `await m.__aenter__()`): what
            // its definition declares it returns; without a declaration, the manager itself, as
            // clients, sessions, and files return.
            InstKind::EnterWith { mgr, is_async, .. } => {
                let manager = self.need(*mgr)?;
                let enter = if *is_async { "__aenter__" } else { "__enter__" };
                let entered =
                    match manager.and_then(|m| self.member_result(m, enter, Passed::default())) {
                        Some(entered) if *is_async => return awaited(&entered),
                        Some(entered) => Some(entered),
                        None => manager.cloned(),
                    };
                // What code replacing the method on the class binds there is not known.
                let replaced = manager.is_some_and(|m| {
                    let asker = self.cx.asker();
                    (m.members().iter())
                        .any(|o| self.cx.project.enter_replaced(&o.class, enter, asker))
                });
                match replaced {
                    true => entered.map(|t| t.opened()),
                    false => entered,
                }
            }
            // An open receiver is read as the value it holds, its result open again
            // ([`Self::unlocked_from`]), as for `obj[index]` and `getattr(obj, name)`.
            // `obj.__class__` gives what `type(obj)` gives where reading it gives the class of
            // the value ([`ProjectDecls::reads_own_class`]).
            InstKind::AttrLoad { obj, attr, .. } => match self.need(*obj)?.map(Ty::through_open) {
                Some(t) if attr == "__class__" && self.reads_own_class(t) => {
                    return Ok(Self::opened_by(self.need(*obj)?, self.class_of(t)));
                }
                recv @ Some(Ty::Ref(fqn)) => match self.followed(recv, attr) {
                    Some(declared) => return self.cx.attribute_step(&declared, attr),
                    None => self.named_attribute(fqn, false, attr),
                },
                Some(Ty::Class(fqn)) => self.named_attribute(fqn, true, attr),
                // An attribute of one of several named objects (`http.post`, `http` one of two
                // modules) is the attribute of one of them.
                Some(Ty::OneOf(fqns)) => {
                    join_all(fqns.iter().map(|f| self.named_attribute(f, false, attr)))
                }
                Some(recv) => {
                    let exact = || self.makes_exactly(*obj, recv);
                    return self.cx.attribute_step_on(recv, attr, exact);
                }
                None => None,
            },
            InstKind::SubscriptLoad {
                obj,
                index,
                is_slice,
                ..
            } => return self.subscript(inst.span, *obj, *index, *is_slice),
            InstKind::MakeIter { iterable, .. } => match self.items(self.need(*iterable)?) {
                Elem::Unknown => None,
                item => Some(Ty::container("typing.Iterator", Args::items(item))),
            },
            InstKind::IterNext { iter, .. } => return item_ty(self.items(self.need(*iter)?)),
            InstKind::MakeGenExpr {
                func_id: Some(id),
                outer_iter,
                ..
            } => {
                let seed = self.need(*outer_iter)?.cloned();
                match self.produced(cx.child_output(*id, seed, self.child_cells(*id))) {
                    Elem::Unknown => None,
                    item => Some(Ty::container("typing.Generator", Args::items(item))),
                }
            }
            InstKind::MakeClosure {
                func_id: Some(id), ..
            } => {
                let f = cx.ir().function(*id);
                Some(Ty::Ref(format!("{}.{}", cx.module_name(), f.qualname)))
            }
            InstKind::Call {
                callee_var: Some(c),
                args,
                kwargs,
                star_from,
                ..
            } => {
                let call = Passed {
                    args,
                    kwargs,
                    star_from: *star_from,
                    unknown: false,
                };
                return self.typed_call(Called::Value(*c), call);
            }
            // A non-inlined comprehension (Python 3.11) returns the container it builds from the
            // value it iterates.
            InstKind::Call {
                callee_var: None,
                callee,
                args,
                ..
            } => {
                let seed = self.need(args[0])?.cloned();
                let id = comprehension_id(callee);
                return item_ty(self.produced(cx.child_output(id, seed, self.child_cells(id))));
            }
            InstKind::MethodCall {
                recv,
                method,
                args,
                kwargs,
                star_from,
                ..
            } => {
                let call = Passed {
                    args,
                    kwargs,
                    star_from: *star_from,
                    unknown: false,
                };
                return self.typed_call(Called::Method(*recv, method), call);
            }
            _ => None,
        })
    }

    /// The type of the new object `dst` of builtin `kind`: a display or a comprehension of
    /// `elems` and of what the function adds to it, a constant, or the `str` of an f-string.
    fn display(&self, dst: VarId, kind: BuiltinKind, elems: &[VarId]) -> Ty {
        let class = format!("builtins.{}", kind.name());
        // A starred element (`*xs`, lowered to a copy of `xs`) adds its items.
        let starred = elems.iter().any(|v| self.f.is_unpacked(*v));
        let item = || {
            elems.iter().fold(Elem::Empty, |acc, v| {
                let e = if self.f.is_unpacked(*v) {
                    self.items_of(*v)
                } else {
                    self.fact(*v).elem()
                };
                acc.join(&e)
            })
        };
        let (added, values) = self
            .added
            .get(&dst)
            .cloned()
            .unwrap_or((Elem::Empty, Elem::Empty));
        match kind {
            BuiltinKind::List | BuiltinKind::Set => {
                Ty::container(&class, Args::items(item().join(&added)))
            }
            BuiltinKind::Tuple if !starred => Ty::container(
                &class,
                Args::Tuple(elems.iter().map(|v| self.fact(*v).elem()).collect()),
            ),
            BuiltinKind::Tuple => Ty::container(&class, Args::items(item())),
            BuiltinKind::Dict => Ty::container(&class, Args::map(added, values)),
            _ => Ty::inst(class),
        }
    }

    fn dict_display(&self, dst: VarId, entries: &[DictEntry]) -> Ty {
        let (mut keys, mut values) = self
            .added
            .get(&dst)
            .cloned()
            .unwrap_or((Elem::Empty, Elem::Empty));
        for e in entries {
            let (k, v) = match e {
                DictEntry::KeyValue { key, value } => {
                    (self.fact(*key).elem(), self.fact(*value).elem())
                }
                // `{**other}` adds the keys and values of a mapping.
                DictEntry::Unpack { dict } => self.mapping(*dict),
            };
            keys = keys.join(&k);
            values = values.join(&v);
        }
        Ty::container("builtins.dict", Args::map(keys, values))
    }

    /// The keys and values of the mapping in `var`.
    fn mapping(&self, var: VarId) -> (Elem, Elem) {
        match self.need(var) {
            Err(Pending) => (Elem::Empty, Elem::Empty),
            Ok(Some(Ty::Inst(Obj {
                args: Args::Map(k, v),
                ..
            }))) => ((**k).clone(), (**v).clone()),
            Ok(_) => (Elem::Unknown, Elem::Unknown),
        }
    }

    /// Items added to a display after it is built ([`Container::added`]): `append` / `insert` /
    /// `extend` / `+=` of a list, `add` / `update` / `|=` / `^=` of a set, `xs[i] = v`, and
    /// `d[k] = v` / `setdefault` / `update` / `|=` of a dict (also through copies of the
    /// variable holding it, and through what an in-place operator gives). A change where paths
    /// join adds no type: [`Self::collect_joined`].
    fn add_contents(&mut self, inst: &Inst) {
        let Some((recv, change)) = Change::of(&inst.kind) else {
            return;
        };
        let Some((target, kind)) = self.display_of(recv) else {
            return;
        };
        let Some((item, value)) =
            Container::of_display(kind).and_then(|container| container.added(&change, &*self))
        else {
            return;
        };
        let slot = self
            .added
            .entry(target)
            .or_insert((Elem::Empty, Elem::Empty));
        let joined = (slot.0.join(&item), slot.1.join(&value));
        if joined != *slot {
            *slot = joined;
            self.changed = true;
            self.added_changed = true;
        }
    }

    /// The displays the function adds items to through a variable that holds one of them on some
    /// path only (`h = HANDLERS or {}`, then `h["run"] = f`): their items are candidates. One
    /// walk back from every such variable; past the budget, every display.
    fn collect_joined(&mut self) {
        let insts = self.f.blocks.iter().flat_map(|b| &b.insts);
        let changed = insts.filter_map(heki_ir::in_place_receiver);
        let joins: Vec<VarId> = changed
            .map(|v| self.shape.copy_root(v))
            .filter(|v| self.display_of(*v).is_none() && self.joined_from(*v).next().is_some())
            .collect();
        if joins.is_empty() || self.displays.is_empty() {
            return;
        }
        let budget = Budget::of_function("heki_effect::infer::Engine::collect_joined", self.f);
        let mut held = FxHashSet::default();
        let from = |v, out: &mut Vec<VarId>| out.extend(self.joined_from(v));
        let walked = reach(&budget, joins, from, |v| {
            held.extend(self.display_of(v).map(|(display, _)| display));
            Visit::<()>::Expand
        });
        let displays = self.displays.keys().copied();
        self.joined_displays = displays
            .filter(|display| walked.is_open() || held.contains(display))
            .collect();
    }

    /// The type `t` of the display `dst`, with its items as candidates where the function adds
    /// others through a variable that may hold another object ([`Self::collect_joined`]).
    fn changed_through_join(&self, dst: VarId, t: Ty) -> Ty {
        match self.joined_displays.contains(&dst) {
            true => t.container_handed_on(None),
            false => t,
        }
    }

    /// The values `v` is one of, without their copies: those a phi joins, and the one an
    /// in-place operator may give back.
    fn joined_from(&self, v: VarId) -> impl Iterator<Item = VarId> {
        let incoming = match self.shape.def(v) {
            Def::Phi(b, k) => &*self.f.block(b).phis[k as usize].incoming,
            _ => &[],
        };
        let operand = match self.shape.inst(v).map(|i| &i.kind) {
            Some(InstKind::BinOp {
                lhs,
                in_place: true,
                ..
            }) => Some(*lhs),
            _ => None,
        };
        (incoming.iter().map(|(_, x)| *x).chain(operand)).map(|x| self.shape.copy_root(x))
    }

    /// The display a variable holds (through copies, and the in-place operators that give it
    /// back), with its kind.
    fn display_of(&self, var: VarId) -> Option<(VarId, BuiltinKind)> {
        let root = self.shape.copy_root(var);
        match self.displays.get(&root) {
            Some(kind) => Some((root, *kind)),
            None => self.kept_displays.get(&root).copied(),
        }
    }

    fn subscript(&self, span: Span, obj: VarId, index: VarId, is_slice: bool) -> Step {
        let container = self.need(obj)?.map(Ty::through_open);
        if !is_slice && let Some(item) = self.table_item(obj, index) {
            return Ok(item);
        }
        if !is_slice && let Some(module) = self.loaded_entry(container, index) {
            return Ok(Some(module));
        }
        // A builtin container class subscripted with types (`frozenset[str]`) is an alias of the
        // class: calling it constructs the class, and its attributes are the class's.
        if !is_slice
            && let Some(Ty::Ref(class)) = container
            && crate::types::runtime_generic(class)
        {
            return Ok(Some(Ty::Ref(class.clone())));
        }
        let followed = self.followed(container, "__getitem__");
        let Some(o) = followed.as_ref().or(container).and_then(Ty::obj) else {
            return Ok(None);
        };
        let read = (!is_slice).then(|| resolver::subscript_read(self.shape, obj, index, span));
        // An unpacking (`a, b = obj`) and a sequence pattern without `*_` (`case [a, b]:`) take
        // the items iterating `obj` yields, in order.
        if read == Some(SubscriptRead::Iterated) {
            if let Args::Tuple(es) = &o.args {
                return item_ty(self.position(span, obj, index, es));
            }
            return match self.cx.items(Some(&Ty::Inst(o.clone()))) {
                // Where heki does not follow the iteration, what the subscript gives is one
                // candidate of the item.
                Elem::Unknown => Ok(self
                    .instance_item(span, obj, index, o, false)?
                    .map(|t| t.opened())),
                items => item_ty(items),
            };
        }
        let key = || (self.cx).str_constant_in(self.shape, index, &FxHashMap::default());
        if !is_slice && let Some(item) = self.cx.project.typed_dict_item(&o.class, key) {
            return Ok(Some(item));
        }
        // A mapping pattern (`case {"k": v}:`) reads a value by `obj.get(key, default)`.
        if read == Some(SubscriptRead::MappingGet) {
            return match (self.cx).pattern_get(Ty::Inst(o.clone()).val().as_ref()) {
                PatternGet::Subscript => self.instance_item(span, obj, index, o, false),
                PatternGet::Stored(view) => self.instance_item(span, obj, index, &view, false),
                PatternGet::Method => {
                    let subject = Ty::Inst(o.clone());
                    let value = self.member_result(
                        &subject,
                        "get",
                        Passed::new(std::slice::from_ref(&index), &[], None),
                    );
                    // Where the `get` methods the call resolves to are not every one it may
                    // run, what they give is one candidate of the value.
                    let subject = subject.val();
                    let callee = self.cx.resolve_method(subject.as_ref(), "get");
                    if self
                        .cx
                        .method_targets_complete(subject.as_ref(), "get", &callee)
                    {
                        Ok(value)
                    } else {
                        Ok(value.map(|t| t.opened_as(self.cx.why_partial(o, "get"))))
                    }
                }
                PatternGet::Open => Ok(None),
            };
        }
        self.instance_item(span, obj, index, o, is_slice)
    }

    /// What `obj[index]` (`obj[a:b]` when `is_slice`) gives when `obj` is an instance `o`.
    fn instance_item(&self, span: Span, obj: VarId, index: VarId, o: &Obj, is_slice: bool) -> Step {
        let item = match (&o.args, is_slice) {
            (
                Args::None
                | Args::Result(_)
                | Args::Fields(_)
                | Args::Returns(_)
                | Args::TypeArgs(_),
                false,
            ) => {
                return Ok(self.dunder(o, "__getitem__", Overloads::Index(Index::Item)));
            }
            // A slice of a builtin sequence is one of its class, whatever its items.
            (
                Args::None
                | Args::Result(_)
                | Args::Fields(_)
                | Args::Returns(_)
                | Args::TypeArgs(_),
                true,
            ) => {
                if SLICED_SEQUENCES.contains(&o.class.as_str()) {
                    return Ok(Some(Ty::inst(o.class.as_str())));
                }
                return Ok(self.dunder(o, "__getitem__", Overloads::Index(Index::Slice)));
            }
            (Args::Map(_, v), _) => (**v).clone(),
            // A slice keeps the container type (a tuple's length is lost).
            (Args::Items(_), true) => return Ok(Some(Ty::Inst(o.clone()))),
            (Args::Tuple(_), true) => {
                return Ok(Some(Ty::container(
                    "builtins.tuple",
                    Args::items(o.args.item()),
                )));
            }
            (Args::Items(e), false) => (**e).clone(),
            (Args::Tuple(es), false) => self.position(span, obj, index, es),
        };
        item_ty(item)
    }

    /// What `obj[index]` gives when `obj` reads a module's table of functions and `index` is
    /// one of its keys (`HANDLERS["create"]`, [`TypeCtx::table_value`]).
    fn table_item(&self, obj: VarId, index: VarId) -> Option<Option<Ty>> {
        let inst = self.shape.inst(self.shape.copy_root(obj))?;
        let module_of = |v: VarId| match self.fact(v) {
            Fact::Known(Ty::Ref(m)) => Some(m),
            _ => None,
        };
        let read = self.cx.global_read(inst, &module_of)?;
        let key = self
            .cx
            .str_constant_in(self.shape, index, &FxHashMap::default())?;
        self.cx.table_value(read, &key)
    }

    /// The item at constant position `index` of a tuple, or any of its items. An unpacking
    /// target takes its position only when the targets match the tuple's length: a starred
    /// target (`first, *rest = ...`) would shift the ones after it.
    fn position(&self, span: Span, obj: VarId, index: VarId, es: &[Elem]) -> Elem {
        let any = || es.iter().fold(Elem::Empty, |acc, e| acc.join(e));
        let Some(&(n, at)) = self.ints.get(&index) else {
            return any();
        };
        if at == span && self.unpacked.get(&obj) != Some(&es.len()) {
            return any();
        }
        let len = i64::try_from(es.len()).unwrap_or(i64::MAX);
        let pos = if n < 0 { len + n } else { n };
        usize::try_from(pos)
            .ok()
            .and_then(|p| es.get(p))
            .cloned()
            .unwrap_or_else(any)
    }

    /// [`Self::call_of`], with the bodies of the lambdas the call calls typed first: a lambda
    /// is typed only where the function calls it.
    fn typed_call(&self, called: Called<'_>, call: Passed<'_>) -> Step {
        let typed = self.call_of(called, call);
        let lambdas = self.lambdas_called.take();
        if lambdas.is_empty() {
            return typed;
        }
        for (made, id) in lambdas {
            let body = self
                .cx
                .child_output(id, None, self.child_cells(id))
                .produced;
            self.lambda_bodies.borrow_mut().insert(made, body);
        }
        self.call_of(called, call)
    }

    /// What a call returns. A call of a catalog API that runs a callable it is handed and hands
    /// back what that returns ([`ResultOf`]: `asyncio.to_thread(f, x)`) returns the future the
    /// catalog's `return_type` names holding that result, or the coroutine of an `async def`
    /// giving it; the call of the callable is followed in turn, through at most
    /// [`MAX_HANDED_CALLS`] such APIs (a callable passed by keyword, or one `*` unpacking may
    /// move, is not followed). A call of a value the function makes is typed as the call
    /// written where the value is made ([`Self::call_held`]), a `functools.partial` object's
    /// callable with the arguments the object holds first.
    fn call_of(&self, called: Called<'_>, call: Passed<'_>) -> Step {
        let mut called = called;
        // The arguments of the call followed last, once they are not the instruction's own.
        let mut handed: Option<HandedArgs> = None;
        // What each API followed hands back in: its future's class, or a coroutine.
        let mut holders: Vec<Option<String>> = Vec::new();
        // Past the bound, what the last call followed returns is unknown.
        let mut result = Ok(None);
        for _ in 0..=MAX_HANDED_CALLS {
            if let Called::Value(v) = called
                && let Some(partial) = Partial::of(
                    v,
                    |v| self.shape.copy_root(v),
                    |object| self.partial_parts(object),
                )
            {
                let passed = handed.as_ref().map_or(call, HandedArgs::passed);
                let Some(held) = partial.called_with(passed.args, passed.kwargs, passed.star_from)
                else {
                    break;
                };
                let (callable, args) = HandedArgs::held(held);
                called = Called::Value(callable);
                handed = Some(args);
            }
            let passed = handed.as_ref().map_or(call, HandedArgs::passed);
            let Some((symbol, of)) = self.hands_back(called) else {
                result = match called {
                    Called::Value(v) => self.call_held(v, passed),
                    Called::Method(recv, method) => self.method_call(recv, method, passed),
                };
                break;
            };
            let arg = |i, k: Option<&str>| self.passed(passed, i, k);
            let holder = match self.cx.call_result(&symbol, CalledThrough::Name, arg) {
                Some(Ty::Inst(future)) => Some(future.class),
                _ => None,
            };
            holders.push(holder);
            let Some(next) = HandedArgs::of(of, passed) else {
                break;
            };
            called = Called::Value(next.0);
            handed = Some(next.1);
        }
        holders
            .into_iter()
            .rev()
            .fold(result, |inner, holder| match holder {
                Some(class) => {
                    let result = inner.map_or(Elem::Empty, Elem::of);
                    Ok(Some(Ty::container(&class, Args::result(result))))
                }
                // A coroutine whose result no value reaches yet is not tracked: the coroutine
                // itself is a value.
                None => Ok(inner.ok().flatten().map(|t| Ty::Coroutine(Box::new(t)))),
            })
    }

    /// The catalog API a call runs when it hands back what a call of a callable it is handed
    /// returns ([`ResultOf`]), as the call targets resolve it.
    fn hands_back(&self, called: Called<'_>) -> Option<(String, ResultOf)> {
        let kb = self.cx.kb;
        let named = |fqn: &String| kb.may_hand_back(fqn.rsplit('.').next().unwrap_or(fqn));
        let method = match called {
            Called::Value(v) => self.bound_method(v),
            Called::Method(recv, method) => Some((recv, method)),
        };
        let val = |v: VarId| self.need(v).ok().flatten().and_then(Ty::val);
        let callee = match (called, method) {
            (_, Some((recv, method))) if kb.may_hand_back(method) => {
                self.cx.resolve_method(val(recv).as_ref(), method)
            }
            (Called::Value(v), None) if self.need(v).ok()??.named().iter().any(named) => {
                self.cx.resolve_call(val(v).as_ref())
            }
            _ => return None,
        };
        let Callee::External(symbol) = callee else {
            return None;
        };
        let of = self.cx.catalog(&symbol)?.result_of?;
        Some((symbol, of))
    }

    /// The receiver and method name of the bound method `v` holds (`m = obj.method`, through
    /// copies).
    fn bound_method(&self, v: VarId) -> Option<(VarId, &'e str)> {
        match &self.shape.inst(self.shape.copy_root(v))?.kind {
            InstKind::AttrLoad { obj, attr, .. } => Some((*obj, attr.as_str())),
            _ => None,
        }
    }

    /// The value `kind` reads, calls, iterates or awaits ([`read_from`]): for a call of a bound
    /// method (`m = obj.method; m()`) its receiver, which `obj.method()` calls through.
    fn read_through(&self, kind: &InstKind) -> Option<VarId> {
        let v = read_from(kind)?;
        match kind {
            InstKind::Call { .. } => Some(self.bound_method(v).map_or(v, |(recv, _)| recv)),
            _ => Some(v),
        }
    }

    /// What calling the value `callable` holds returns, when it is no `functools.partial` object
    /// made here: a bound method (`m = obj.method`) what `obj.method(...)` does, a lambda the
    /// value of its body; any other value what calling its type returns.
    fn call_held(&self, callable: VarId, call: Passed<'_>) -> Step {
        if let Some((recv, method)) = self.bound_method(callable) {
            return self.method_call(recv, method, call);
        }
        let root = self.shape.copy_root(callable);
        if let Some(InstKind::MakeClosure {
            func_id: Some(id), ..
        }) = self.shape.inst(root).map(|i| &i.kind)
            && is_plain_lambda(self.cx.ir().function(*id))
        {
            // Typed by [`Self::typed_call`] when the pass first calls it.
            return match self.lambda_bodies.borrow().get(&root) {
                Some(body) => item_ty(body.clone()),
                None => {
                    self.lambdas_called.borrow_mut().push((root, *id));
                    Err(Pending)
                }
            };
        }
        self.call_typed(self.need(callable)?, call)
    }

    /// What calling a value of type `callee` returns.
    fn call_typed(&self, callee: Option<&Ty>, call: Passed<'_>) -> Step {
        Ok(match callee.map(Ty::through_open) {
            Some(Ty::Ref(fqn)) if fqn == "builtins.super" && call.args.is_empty() => {
                self.owner.clone().map(Ty::Super)
            }
            Some(Ty::Ref(fqn)) => return self.call_named(fqn, CalledThrough::Name, call),
            // `cls(...)` may construct a subclass, whose constructor binds other fields.
            Some(Ty::Class(fqn)) => {
                let result = self.call_named(fqn, CalledThrough::ClassObject, call)?;
                let why = callee.and_then(Ty::marked);
                return Ok(result.map(|t| t.without_fields().opened_as(why)));
            }
            Some(callee) => self.called(callee, call),
            None => None,
        })
    }

    /// What the instance a call of exactly the class `fqn` constructs holds in its fields
    /// ([`ProjectDecls::constructor_fields`]): a field a position or a keyword binds holds the
    /// argument, any other its default; those holding a named object or `None` are tracked
    /// ([`Args::Fields`]). `None` when the call may bind fields heki does not see (`*` or `**`
    /// unpacking) or raises `TypeError` (too many positions, a keyword naming no field or one a
    /// position binds, a field without a default left unbound), and when the name `fqn` may
    /// hold another object than the class ([`ProjectDecls::holds_definition`]).
    fn constructed_fields(&self, fqn: &str, call: Passed<'_>) -> Option<Args> {
        let Some(fields) = self.cx.project.constructor_fields(fqn) else {
            return self.injected_fields(fqn, call);
        };
        if !self.cx.project.holds_definition(fqn, self.cx.asker()) || unpacks(&call) {
            return None;
        }
        let positional: Vec<&str> = fields
            .iter()
            .filter(|f| !f.kw_only)
            .map(|f| &*f.name)
            .collect();
        let named = |k: &Option<String>| fields.iter().any(|f| Some(f.keyword()) == k.as_deref());
        if call.args.len() > positional.len() || !call.kwargs.iter().all(|(k, _)| named(k)) {
            return None;
        }
        let mut out: Vec<(Box<str>, Elem)> = Vec::new();
        for field in &fields {
            let at = positional.iter().position(|p| *p == &*field.name);
            let by_position = at.and_then(|i| call.args.get(i));
            let by_keyword = call
                .kwargs
                .iter()
                .find_map(|(k, v)| (k.as_deref() == Some(field.keyword())).then_some(v));
            let held = match (by_position, by_keyword) {
                (Some(_), Some(_)) => return None,
                (Some(v), None) | (None, Some(v)) => self.fact(*v).elem(),
                (None, None) => match &field.default {
                    resolver::FieldDefault::Required => return None,
                    resolver::FieldDefault::None => Elem::Empty,
                    resolver::FieldDefault::Named(name) => Elem::Of(self.cx.named(name)),
                    resolver::FieldDefault::Value | resolver::FieldDefault::Other => Elem::Unknown,
                },
            };
            if let Some(held) = self.held_elem(held) {
                out.push((field.name.clone(), held));
            }
        }
        Some(Args::fields(out.into_boxed_slice()))
    }

    /// What a construction's type carries of a value bound to a field ([`Args::Fields`]): a
    /// named object or `None`, or an instance of project classes, as its classes alone (what its
    /// own construction holds is left out, so the type stays one construction deep). `None` for
    /// a value heki tracks no further.
    fn held_elem(&self, held: Elem) -> Option<Elem> {
        let project = self.cx.project;
        match held {
            Elem::Empty => Some(Elem::Empty),
            Elem::Of(t) if !t.named().is_empty() => Some(Elem::Of(t)),
            Elem::Of(t @ (Ty::Inst(_) | Ty::Union(_)))
                if t.members()
                    .iter()
                    .all(|o| project.is_project_class(&o.class)) =>
            {
                let classes = t.map_members(|o| {
                    Some(Obj {
                        class: o.class.clone(),
                        args: Args::None,
                        unlocked: o.unlocked,
                        open: o.open,
                        excluded: Default::default(),
                    })
                });
                Some(Elem::Of(classes?))
            }
            Elem::Of(_) | Elem::Unknown => None,
        }
    }

    /// What the instance a call of exactly the class `fqn`, whose constructor `__init__` is
    /// written by hand, holds in the attributes `__init__` stores a parameter in as passed and
    /// no other code stores ([`ProjectDecls::injected_params`]): the argument bound to the
    /// parameter, by its position or keyword. An attribute the call binds nothing to holds the
    /// parameter's default, which is not tracked. `None` when the call tracks no attribute.
    fn injected_fields(&self, fqn: &str, call: Passed<'_>) -> Option<Args> {
        let params = self.cx.project.injected_params(fqn);
        if params.is_empty()
            || call.unknown
            || !self.cx.project.holds_definition(fqn, self.cx.asker())
            || unpacks(&call)
        {
            return None;
        }
        let mut out: Vec<(Box<str>, Elem)> = Vec::new();
        for param in params {
            let by_position = param.position.and_then(|i| call.args.get(i));
            let by_keyword = (call.kwargs.iter()).find_map(|(k, v)| {
                (k.is_some() && k.as_deref() == param.keyword.as_deref()).then_some(v)
            });
            let held = match (by_position, by_keyword) {
                // Binding the parameter twice raises `TypeError`: no instance is made.
                (Some(_), Some(_)) => return None,
                (Some(v), None) | (None, Some(v)) => self.fact(*v).elem(),
                (None, None) => continue,
            };
            if let Some(held) = self.held_elem(held) {
                out.push((param.attr, held));
            }
        }
        // A call tracking nothing is typed as any other call of the callee.
        (!out.is_empty()).then(|| Args::fields(out.into_boxed_slice()))
    }

    /// The [`crate::partial::parts`] of the call making `object`, when it calls
    /// `functools.partial`.
    #[allow(clippy::type_complexity)]
    fn partial_parts(
        &self,
        object: VarId,
    ) -> Option<(VarId, &'e [VarId], &'e [(Option<String>, VarId)], bool)> {
        let partial = "functools.partial";
        let (args, kwargs, star_from) = match &self.shape.inst(object)?.kind {
            InstKind::Call {
                callee_var: Some(c),
                args,
                kwargs,
                star_from,
                ..
            } if matches!(self.need(*c).ok()?, Some(Ty::Ref(fqn)) if fqn == partial) => {
                (args, kwargs, star_from)
            }
            InstKind::MethodCall {
                recv,
                method,
                args,
                kwargs,
                star_from,
                ..
            } if self
                .module_member(self.need(*recv).ok()?, method)
                .as_deref()
                == Some(partial) =>
            {
                (args, kwargs, star_from)
            }
            _ => return None,
        };
        crate::partial::parts(args, kwargs, *star_from)
    }

    /// The result of calling the named object `fqn` as the call reaches it (`through`): the
    /// builtins that wrap an iterable keep its items, anything else returns what
    /// [`TypeCtx::call_result`] says. A container they
    /// build is one whatever it wraps, so an unset argument adds no items yet (as in a display):
    /// a loop rebinding `items = list(items)` keeps its type. An iterable that `*` or `**`
    /// unpacking may pass leaves the items unknown; `deque` and `enumerate` also take theirs by
    /// the keyword `iterable`, the others by position only (`list(iterable=xs)` raises
    /// `TypeError`, and a `**` mapping binds no positional-only parameter); `dict` also takes
    /// entries by keyword.
    fn call_named(&self, fqn: &str, through: CalledThrough, call: Passed<'_>) -> Step {
        let result = || {
            self.cx
                .call_result(fqn, through, |i, k| self.passed(call, i, k))
        };
        let args = call.args;
        let items_at = |index: u8, keyword: Option<&str>| {
            bound_elem(call.bound(index, keyword), |a| self.items_of(a))
        };
        let items = |index: u8| items_at(index, None);
        let iterator = |class: &str, item: Elem| Ty::container(class, Args::items(item));
        Ok(Some(match fqn {
            "builtins.enumerate" => iterator(
                fqn,
                pair(
                    Elem::Of(Ty::inst("builtins.int")),
                    items_at(0, Some("iterable")),
                ),
            ),
            // `*` unpacking passes iterables heki does not count (as for `itertools.chain`).
            "builtins.zip" if call.star_from.is_some() => iterator(fqn, Elem::Unknown),
            "builtins.zip" => {
                let columns = args.iter().map(|a| self.items_of(*a)).collect();
                iterator(
                    fqn,
                    Elem::Of(Ty::container("builtins.tuple", Args::Tuple(columns))),
                )
            }
            "builtins.reversed" | "builtins.iter" if args.len() == 1 => iterator(fqn, items(0)),
            "builtins.filter" => iterator(fqn, items(1)),
            "itertools.chain" if call.star_from.is_some() => iterator(fqn, Elem::Unknown),
            "itertools.chain" => {
                let item = (args.iter()).fold(Elem::Empty, |acc, a| acc.join(&self.items_of(*a)));
                iterator(fqn, item)
            }
            "itertools.chain.from_iterable" => {
                let inner = match items(0) {
                    Elem::Of(t) => self.items(Some(&t)),
                    other => other,
                };
                iterator(fqn, inner)
            }
            // `object.__new__(cls)` allocates an instance of `cls` without initializing it.
            "builtins.object.__new__" if !args.is_empty() => {
                let cls = self.need(args[0])?;
                let made = match cls.map(Ty::through_open) {
                    Some(Ty::Ref(class) | Ty::Class(class)) => Some(Ty::inst(class.as_str())),
                    _ => None,
                };
                return Ok(Self::opened_by(cls, made));
            }
            "builtins.type" if args.len() == 1 && call.star_from.is_none() => {
                let t = self.need(args[0])?;
                return Ok(Self::opened_by(t, t.and_then(|t| self.class_of(t))));
            }
            // `getattr(m, "name")` on a module or another named object outside the project
            // reads `m.name`, as the methods called on such a value are its members
            // (`Self::module_member`).
            "builtins.getattr"
                if (2..=3).contains(&args.len())
                    && call.kwargs.is_empty()
                    && call.star_from.is_none() =>
            {
                let recv = self.need(args[0])?;
                let name = || (self.cx).str_constant_in(self.shape, args[1], &FxHashMap::default());
                return match recv.map(Ty::through_open) {
                    Some(Ty::Ref(fqn))
                        if args.len() == 2 && !self.cx.project.is_project_class(fqn) =>
                    {
                        Ok(name().and_then(|name| self.named_attribute(fqn, false, &name)))
                    }
                    Some(recv @ (Ty::Inst(_) | Ty::Union(_))) => match name() {
                        Some(name) => self.got_attribute(recv, &name, args.get(2).copied()),
                        None => Ok(None),
                    },
                    _ => Ok(None),
                }
                .map(|t| Self::opened_by(recv, t.or_else(result)));
            }
            // A call importing a module by a constant name gives the module.
            _ if let Some(module) =
                (self.cx).module_loaded(fqn, self.shape, args, call.kwargs, call.star_from) =>
            {
                self.cx.named(&module)
            }
            "builtins.sorted" => Ty::container("builtins.list", Args::items(items(0))),
            "builtins.list" | "builtins.set" | "builtins.frozenset" => {
                Ty::container(fqn, Args::items(items(0)))
            }
            "collections.deque" => Ty::container(fqn, Args::items(items_at(0, Some("iterable")))),
            "builtins.tuple" => match call.bound(0, None) {
                BoundArg::Unbound => Ty::container(fqn, Args::Tuple(Vec::new())),
                BoundArg::Var(_) | BoundArg::Unpacked => Ty::container(fqn, Args::items(items(0))),
            },
            "builtins.dict" | "builtins.frozendict" => {
                let mut args = match call.bound(0, None) {
                    BoundArg::Unbound => Args::map(Elem::Empty, Elem::Empty),
                    BoundArg::Unpacked => Args::None,
                    BoundArg::Var(a) => {
                        match self.need(a).map(|t| t.and_then(Ty::obj).map(|o| &o.args)) {
                            Err(Pending) => Args::map(Elem::Empty, Elem::Empty),
                            Ok(Some(Args::Map(k, v))) => Args::Map(k.clone(), v.clone()),
                            // `dict(pairs)` of `(key, value)` tuples.
                            Ok(Some(other)) => match other.item() {
                                Elem::Of(Ty::Inst(Obj {
                                    args: Args::Tuple(kv),
                                    ..
                                })) if kv.len() == 2 => Args::map(kv[0].clone(), kv[1].clone()),
                                _ => Args::None,
                            },
                            Ok(None) => Args::None,
                        }
                    }
                };
                // A keyword is an entry under its name (`dict(a=x)`), and a `**` mapping adds
                // its entries, as in a display.
                for (name, v) in call.kwargs {
                    let (key, value) = match name {
                        Some(_) => (Elem::Of(Ty::inst("builtins.str")), self.fact(*v).elem()),
                        None => self.mapping(*v),
                    };
                    args = match args {
                        Args::Map(keys, values) => Args::map(keys.join(&key), values.join(&value)),
                        _ => Args::None,
                    };
                }
                Ty::container(fqn, args)
            }
            // A read-only view of a mapping shows its keys and values.
            "types.MappingProxyType" => match call.bound(0, None) {
                BoundArg::Var(a) => match self.need(a)?.and_then(Ty::obj).map(|o| &o.args) {
                    Some(Args::Map(k, v)) => Ty::container(fqn, Args::Map(k.clone(), v.clone())),
                    _ => return Ok(result()),
                },
                _ => return Ok(result()),
            },
            // `next(it, default)`: a `None` default adds nothing.
            "builtins.next" if !args.is_empty() => {
                return item_ty(items(0).join(&self.passed_default(call, 1, None)));
            }
            "functools.partial" if !args.is_empty() => {
                let held = crate::partial::parts(args, call.kwargs, call.star_from)
                    .map_or(Held::Positions, |(_, held, kwargs, open)| {
                        Held::of(held, open, kwargs)
                    });
                let keywords = HeldKeywords::of(call.kwargs, |v| self.held_fact(v));
                return Ok(self
                    .need(args[0])?
                    .map(|t| Ty::Partial(Box::new(t.clone()), held, keywords)));
            }
            // `typing.cast(T, value)` returns `value`, which `T` declares.
            _ if CASTS.contains(&fqn) && !args.is_empty() => {
                let declared = self.type_form(args[0]);
                let value = args.get(1).map_or(Ok(None), |v| self.need(*v));
                return self
                    .declared_or_inferred(value, declared.as_ref())
                    .map(|t| t.cloned());
            }
            // A library class that copies its argument (`collections.OrderedDict(pairs)`) makes
            // an instance of itself.
            "collections.OrderedDict" | "builtins.bytearray" => {
                return Ok(result());
            }
            // A copy (`copy.copy`, `copy.deepcopy`, `dataclasses.replace`) has its original's
            // type; given other values too (`replace(spec, run=f)`), not its fields'.
            _ if !args.is_empty()
                && self
                    .cx
                    .catalog(fqn)
                    .is_some_and(|e| e.copy_sanitizer.is_some()) =>
            {
                let original = self.need(args[0])?;
                let alone = args.len() == 1 && call.kwargs.is_empty() && call.star_from.is_none();
                return Ok(original.map(|t| {
                    if alone && self.copy_keeps_fields(fqn, t) {
                        t.clone()
                    } else {
                        t.without_fields()
                    }
                }));
            }
            _ if let Some(getter) = self.getter_made(fqn, call) => Ty::Getter(getter),
            // A dynamic key loses the literal, but the object still dispatches
            // to itemgetter.__call__. A single key returns the subscript itself.
            Getter::ITEMS
                if args.len() == 1 && call.kwargs.is_empty() && call.star_from.is_none() =>
            {
                Ty::inst(fqn)
            }
            _ if let Some(fields) = self.constructed_fields(fqn, call) => {
                Ty::container(fqn, fields)
            }
            _ => return Ok(result()),
        }))
    }

    /// The getter object a call of `fqn` makes ([`Getter::made`]), when it is `attrgetter` or
    /// `itemgetter` called with constants only: neither takes a keyword, and what `*` unpacks
    /// is no constant heki reads.
    fn getter_made(&self, fqn: &str, call: Passed<'_>) -> Option<Getter> {
        if !Getter::is_class(fqn) || !call.kwargs.is_empty() || call.star_from.is_some() {
            return None;
        }
        Getter::made(fqn, call.args.iter().map(|a| self.held_fact(*a).literal))
    }

    /// Whether the copy `fqn` makes of `original`, handed nothing else, holds the values its
    /// fields hold: a replace (`dataclasses.replace`) passes them to the constructor again, and
    /// `copy.copy` / `copy.deepcopy` copy the attributes of an instance whose class has no copy
    /// hook ([`ProjectDecls::copy_of`]; a deep copy of a function or a class is itself). A hook
    /// (`__copy__`) may return an instance holding anything.
    fn copy_keeps_fields(&self, fqn: &str, original: &Ty) -> bool {
        let Some(depth) = resolver::copy_protocol_depth(fqn) else {
            return true;
        };
        let cx = self.cx;
        original.members().iter().all(|o| {
            !matches!(o.args, Args::Fields(_))
                || cx.project.copy_of(&o.class, depth, cx.kb) == CopyMade::Attributes
        })
    }

    /// What reading `attr` on the named object `fqn`, or on the class object `fqn` when
    /// `subclasses` (it may be a subclass), gives: a member of an enumeration is an instance of
    /// it, a class attribute the catalog types an instance of its class, one bound to a getter
    /// object that object ([`TypeCtx::class_object_getter`]), and any other name the object it
    /// names.
    fn named_attribute(&self, fqn: &str, subclasses: bool, attr: &str) -> Option<Ty> {
        let cx = self.cx;
        if cx.project.enum_member(fqn, attr) {
            return Some(Ty::inst(fqn));
        }
        if let Some(getter) = cx.class_object_getter(fqn, attr, subclasses) {
            return getter;
        }
        Some(
            match cx
                .project
                .class_object_attribute(fqn, attr, subclasses, cx.kb, cx.asker())
            {
                Some((class, false)) => Ty::inst(class),
                Some((class, true)) => Ty::inst(class).opened(),
                None => cx.named(&format!("{fqn}.{attr}")),
            },
        )
    }

    /// Whether `obj`, an instance of type `recv`, is what the function makes by calling that
    /// class by its name, as [`exact_instances`] decides it once every value is typed, an
    /// instance of exactly the class, and the function hands it to no other code: code taking it
    /// may run the `__init__` of a subclass on it (`Fake.__init__(shared)`).
    fn makes_exactly(&self, obj: VarId, recv: &Ty) -> bool {
        let named = |v: VarId| match self.need(v) {
            Ok(Some(Ty::Ref(name))) => Some(name.as_str()),
            _ => None,
        };
        let read = match self.shape.inst(self.shape.copy_root(obj)).map(|i| &i.kind) {
            Some(InstKind::Call {
                callee_var: Some(c),
                is_awaited: false,
                ..
            }) => class_read(self.cx, self.shape, *c, named),
            Some(InstKind::MethodCall {
                recv,
                method,
                is_awaited: false,
                ..
            }) => named(*recv).map(|module| format!("{module}.{method}")),
            _ => None,
        };
        (read.zip(recv.obj())).is_some_and(|(read, o)| names_exactly(self.cx, &read, &o.class))
            && self.only_receives(self.shape.copy_root(obj))
    }

    /// Whether every use of `made` and of its copies reads or stores an attribute of it or calls
    /// a method on it, without passing it along.
    fn only_receives(&self, made: VarId) -> bool {
        if let Some(known) = self.only_receives.borrow().get(&made) {
            return *known;
        }
        let inst = |b: BlockId, i: u32| &self.f.blocks[b.0 as usize].insts[i as usize].kind;
        let next = |v: VarId, out: &mut Vec<VarId>| {
            for u in self.shape.readers(v) {
                if let Use::Inst(b, i) = *u
                    && let InstKind::Copy { dst, .. } = inst(b, i)
                {
                    out.push(*dst);
                }
            }
        };
        let passed_along = |v: VarId| {
            let receives = |u: &Use| match *u {
                Use::Inst(b, i) => match inst(b, i) {
                    InstKind::Copy { .. } => true,
                    InstKind::AttrLoad { attr, .. } => attr != "__dict__",
                    InstKind::AttrStore { attr, value, .. } => *value != v && attr != "__class__",
                    InstKind::MethodCall { args, kwargs, .. } => {
                        !args.contains(&v) && kwargs.iter().all(|(_, a)| *a != v)
                    }
                    _ => false,
                },
                _ => false,
            };
            match self.shape.readers(v).iter().all(receives) {
                true => Visit::Expand,
                false => Visit::Stop(()),
            }
        };
        let budget = Budget::of_function("heki_effect::infer::Engine::only_receives", self.f);
        let receives = reach(&budget, [made], next, passed_along) == Answer::Known(None);
        self.only_receives.borrow_mut().insert(made, receives);
        receives
    }

    /// What `getattr(obj, "name"[, default])` gives on an instance of type `recv`: what reading
    /// `obj.name` gives ([`TypeCtx::attribute_step`]). With a default, either of them, or the
    /// default alone where no class the instance may be has the attribute and no hook may supply it
    /// ([`ProjectDecls::lacks_attribute`]). Unknown where the read may run code (a property,
    /// a method, a hook, `__getattr__` when the instance may lack the attribute): the call runs
    /// no getter, so a value typed past it would hide what the getter does. With a `None`
    /// default, the attribute alone where heki types it, and no type yet where it does not.
    fn got_attribute(&self, recv: &Ty, name: &str, default: Option<VarId>) -> Step {
        let project = self.cx.project;
        let runs_code = recv.members().iter().any(|o| {
            // A protocol's value is an instance of an implementation, which may bind the name
            // to a property, or supply it from a hook the protocol does not declare.
            let implementers = project.protocol_implementers(&o.class, self.cx.asker());
            let classes = implementers.unwrap_or(std::slice::from_ref(&o.class));
            classes.is_empty()
                || classes.iter().any(|class| {
                    let read = project.attr_read(class, name);
                    !read.code_binders.is_empty() || read.runs_hook(true)
                })
        });
        if runs_code {
            return Ok(None);
        }
        let Some(default) = default.filter(|d| !self.is_left_out(*d)) else {
            return self.cx.attribute_step(recv, name);
        };
        let default = self.need(default);
        if (recv.members().iter()).all(|o| project.lacks_attribute(&o.class, name)) {
            return default.map(Option::<&Ty>::cloned);
        }
        let attribute = self.cx.attribute_step(recv, name)?;
        match default {
            // A default no value reaches (`None`) adds no type, as an unset operand of a phi. An
            // attribute without a type stays as unset: a value typed as unknown would join the
            // object a later `if value is None: value = make()` makes into an unknown one.
            Err(Pending) => attribute.ok_or(Pending).map(Some),
            Ok(default) => Ok(attribute.zip(default).and_then(|(a, d)| a.join(d))),
        }
    }

    /// The module the `index` of `sys.modules`, the value of `obj`, names when it is a
    /// constant, or the module's own `__name__` it binds no global for (`sys.modules[__name__]`,
    /// [`TypeCtx::own_name`]): the import protocol keeps each module loaded under its name
    /// there.
    fn loaded_entry(&self, obj: Option<&Ty>, index: VarId) -> Option<Ty> {
        let Some(Ty::Ref(holder)) = obj else {
            return None;
        };
        if holder != "sys.modules" {
            return None;
        }
        let name = match (self.cx).own_name(self.shape.inst(index)) {
            Some(own) => own.to_owned(),
            None => (self.cx).str_constant_in(self.shape, index, &FxHashMap::default())?,
        };
        let project = &self.cx.project;
        project.names_module(&name).then(|| self.cx.named(&name))
    }

    /// The instance the library module variable `recv` names holds for a read or a call of its
    /// member `member` ([`ProjectDecls::followed_module_variable`]).
    fn followed(&self, recv: Option<&Ty>, member: &str) -> Option<Ty> {
        let Some(Ty::Ref(fqn)) = recv.map(Ty::through_open) else {
            return None;
        };
        (self.cx.project)
            .followed_module_variable(fqn, Some(member), &self.cx.library)
            .map(Ty::Inst)
    }

    /// `t`, what a builtin gives by reading its argument `read` (`getattr(obj, name)`,
    /// `type(obj)`), open when `read` is: [`Self::unlocked_from`] reads only the callee of a call.
    fn opened_by(read: Option<&Ty>, t: Option<Ty>) -> Option<Ty> {
        t.map(|t| t.opened_as(read.and_then(Ty::opening)))
    }

    /// The member `name` of the module or library class `recv` names (`os.listdir`), through
    /// re-exports and module aliases; an open module stays open ([`Self::unlocked_from`]).
    fn module_member(&self, recv: Option<&Ty>, name: &str) -> Option<String> {
        let project = &self.cx.project;
        match recv?.through_open() {
            Ty::Ref(fqn) if !project.is_project_class(fqn) => {
                let target = project.object_named(&format!("{fqn}.{name}"), self.cx.asker());
                Some(self.cx.outside_object(target))
            }
            _ => None,
        }
    }

    fn method_call(&self, recv: VarId, method: &str, call: Passed<'_>) -> Step {
        let r = self.need(recv)?;
        // `obj.__class__(...)` calls what `type(obj)` gives where reading `__class__` gives it
        // (`AttrLoad` in [`Self::step`]).
        if let Some(t) = r.map(Ty::through_open)
            && method == "__class__"
            && self.reads_own_class(t)
        {
            let made = self.call_typed(self.class_of(t).as_ref(), call)?;
            return Ok(Self::opened_by(r, made));
        }
        // A member of one of several named objects (`http.Session()`, `http` one of two modules)
        // gives what the member of one of them gives.
        if let Some(Ty::OneOf(fqns)) = r {
            let each = (fqns.iter())
                .map(|f| self.method_call_on(Some(&Ty::Ref(f.clone())), method, call))
                .collect::<Result<Vec<_>, _>>()?;
            return Ok(join_all(each));
        }
        self.method_call_on(r, method, call)
    }

    /// [`Self::method_call`] on a receiver of type `r`.
    fn method_call_on(&self, r: Option<&Ty>, method: &str, call: Passed<'_>) -> Step {
        let cx = self.cx;
        let followed = self.followed(r, method);
        let r = followed.as_ref().or(r);
        if method == "__new__"
            && let Some(Ty::Ref(class) | Ty::Class(class) | Ty::Super(class)) = r
        {
            let skip_self = matches!(r, Some(Ty::Super(_)));
            // `Model.__new__(Model)`, `super().__new__(cls)`: what `object.__new__` allocates.
            if cx.project.new_is_object_new(class, skip_self, cx.kb) {
                return self.call_named("builtins.object.__new__", CalledThrough::Name, call);
            }
            // `super().__new__(cls, text)` of a `str` subclass: the `__new__` of a library type
            // allocates an instance of the class it is passed, as `object.__new__` does. A
            // project `__new__` returns what it declares.
            if cx
                .project
                .mro_definition(class, "__new__", skip_self)
                .is_none()
                && let Some(&first) = call.args.first()
                && let Some(made) = self.library_allocation(first)?
            {
                return Ok(Some(made));
            }
        }
        if let Some(Ty::Ref(class)) = r
            && let Some(result) = self.library_method_on(class, method, call)
        {
            return Ok(Some(result));
        }
        if let Some(member) = self.module_member(r, method) {
            return self.call_named(&member, CalledThrough::Name, call);
        }
        if let Some(o) = r.and_then(Ty::obj)
            && let Some(item) = self
                .container_method(o, method, call)
                .or_else(|| self.held_value(o, method, call))
        {
            return item_ty(item);
        }
        Ok(r.and_then(|recv| self.member_result(recv, method, call)))
    }

    /// What calling the method `method` of the library class `library` through the class gives
    /// (`dict.get(self, key)`) on an instance of a project class deriving from it, which the call
    /// passes first: that method, whatever the instance's class binds the name to, on the
    /// container the instance is ([`ProjectDecls::reached_view`]), the other arguments being the
    /// method's. `None` for any other call, typed as a call of the library's object.
    fn library_method_on(&self, library: &str, method: &str, call: Passed<'_>) -> Option<Ty> {
        let cx = self.cx;
        let (&first, rest) = call.args.split_first()?;
        let (Fact::Known(Ty::Inst(o)), None | Some(1..)) = (self.fact(first), call.star_from)
        else {
            return None;
        };
        let reached = ReachedMethod::OfLibrary(library);
        let view = (cx.project).reached_view(&o.class, reached, method, cx.asker())?;
        let passed = Passed::new(rest, call.kwargs, call.star_from.map(|s| s - 1));
        match self.container_method(&view, method, passed)? {
            Elem::Of(t) => Some(t),
            Elem::Empty | Elem::Unknown => None,
        }
    }

    /// The instance a library type's `__new__` allocates when the call passes it a project
    /// class object first. A class past the project's keeps today's answer: its `__new__` may
    /// return what its stub says.
    fn library_allocation(&self, first: VarId) -> Step {
        let cls = self.need(first)?;
        let made = match cls.map(Ty::through_open) {
            Some(Ty::Ref(class) | Ty::Class(class)) if self.cx.project.is_project_class(class) => {
                Ty::inst(class.as_str())
            }
            _ => return Ok(None),
        };
        Ok(Self::opened_by(cls, Some(made)))
    }

    /// What calling `method` on `o`, a holder whose value its type argument names
    /// ([`Args::Result`]), returns when the catalog says the method returns that value
    /// ([`heki_kb::HeldValue`]): the value, or the default the call passes instead.
    fn held_value(&self, o: &Obj, method: &str, call: Passed<'_>) -> Option<Elem> {
        let Args::Result(held) = &o.args else {
            return None;
        };
        let cx = self.cx;
        // The held classes are library classes, so the method is the catalog's `Class.method`.
        let symbol = format!("{}.{method}", cx.project.canonical(&o.class));
        let returns = cx.catalog(&symbol)?.returns_held?;
        Some(match returns.default {
            Some(at) => held.join(&self.passed_default(call, at, None)),
            None => (**held).clone(),
        })
    }

    /// The item the default a call passes by position `at`, or by `keyword` where the method
    /// takes it by name too (`ChainMap.get(key, default=fallback)`), adds to what the method
    /// returns: none when the call passes none, unknown when `*` unpacking may pass it.
    fn passed_default(&self, call: Passed<'_>, at: u8, keyword: Option<&str>) -> Elem {
        match call.bound(at, keyword) {
            BoundArg::Var(d) if self.is_left_out(d) => Elem::Empty,
            bound => bound_elem(bound, |d| self.fact(d).elem()),
        }
    }

    /// The type of an instance's own namespace loaded by `kind` (`obj.__dict__`, `vars(obj)`:
    /// [`resolver::namespace_load`]) when reading it runs no code
    /// ([`invokes::reads_own_namespace`]): a builtin `dict`, of keys and values of any class.
    /// `None` for any other instruction, and for a load whose read may run code, which is typed
    /// as the attribute read or the call it is.
    fn namespace(&self, kind: &InstKind) -> Option<Step> {
        let called = OnceCell::new();
        let (_, obj) = resolver::namespace_load(kind, |f| {
            let held = self.need(f).ok().flatten().and_then(Ty::val)?;
            Some(called.get_or_init(|| held))
        })?;
        let obj = match self.need(obj) {
            Ok(t) => t.and_then(Ty::val),
            Err(pending) => return Some(Err(pending)),
        };
        invokes::reads_own_namespace(self.cx.project, self.cx.kb, obj.as_ref())
            .then(|| Ok(Some(Ty::inst("builtins.dict"))))
    }

    /// The value of the module global `name` read inside this module (no value yet while the
    /// stores deciding its type have bound none, `resolver::stores`).
    fn global(&self, name: &str) -> Step {
        match self.cx.store_read_global(name) {
            Some(Read::Pending) => Err(Pending),
            Some(Read::Of(t)) => Ok(Some(t)),
            None => Ok(Some(self.cx.global(name))),
        }
    }
}

impl TypeCtx<'_> {
    /// The class the static type of a member of `recv` comes from, whether the lookup starts
    /// past it (`super()`), and the instance `Self` stands for there.
    pub(crate) fn static_receiver<'t>(&self, recv: &'t Ty) -> Option<(&'t str, bool, Ty)> {
        match recv {
            // Another instance of the class, which a method may return as `Self`.
            Ty::Inst(o) => Some((&o.class, false, recv.without_fields())),
            Ty::Super(c) => Some((c, true, Ty::inst(c.as_str()))),
            Ty::Ref(c) | Ty::Class(c) if self.project.is_project_class(c) => {
                Some((c, false, Ty::inst(c.as_str())))
            }
            Ty::Ref(_)
            | Ty::Class(_)
            | Ty::SelfType
            | Ty::Partial(..)
            | Ty::Getter(_)
            | Ty::Coroutine(_)
            | Ty::Union(_)
            | Ty::OneOf(_)
            | Ty::Open(_) => None,
        }
    }

    /// The declared type of reading `attr` on a value of type `recv`: a property getter's
    /// return annotation or the attribute's annotation along its MRO (`Self` bound to it); on
    /// an instance whose MRO declares none, the class the catalog gives the attribute of a
    /// library class. The members of a union no store has bound a value of yet
    /// (`resolver::stores`) add nothing.
    /// What it gives is open where the classes of another `class` statement may give another
    /// member ([`Self::alike_on_paths`]).
    fn attribute_step(&self, recv: &Ty, attr: &str) -> Step {
        self.attribute_step_on(recv, attr, || false)
    }

    /// [`Self::attribute_step`] on a receiver that is an instance of exactly its class where
    /// `exact` says so, asked for a property's name alone: only what code stores over one is
    /// told apart by it ([`ProjectDecls::member_type_on`]).
    fn attribute_step_on(&self, recv: &Ty, attr: &str, exact: impl Fn() -> bool) -> Step {
        // What is read from an open value is open ([`Engine::unlocked_from`]).
        let recv = recv.through_open();
        let step = match recv {
            Ty::Union(os) => {
                let bound: Vec<Option<Ty>> = os
                    .iter()
                    .filter_map(|o| {
                        self.member_on_one(&Ty::Inst(o.clone()), attr, &|| false)
                            .ok()
                    })
                    .collect();
                (!bound.is_empty()).then(|| join_all(bound)).ok_or(Pending)
            }
            _ => self.member_on_one(recv, attr, &exact),
        };
        match self.alike_on_paths(recv, attr, false) {
            true => step,
            false => step.map(|t| t.map(|t| t.opened())),
        }
    }

    /// Whether reading `name` on `recv` (on each member of a union), or calling the method of
    /// the name with `call`, finds the member on every MRO its class may have through another
    /// `class` statement ([`ProjectDecls::found_alike_on_paths`],
    /// [`ProjectDecls::method_alike_on_paths`]): the facts heki keeps of a class defined in more
    /// than one statement are its last one's.
    fn alike_on_paths(&self, recv: &Ty, name: &str, call: bool) -> bool {
        let project = self.project;
        // An instance's own attributes come first only where the lookup is on the instance.
        let on = match recv {
            Ty::Inst(_) | Ty::Union(_) => LookupOn::Instance,
            _ => LookupOn::Class,
        };
        let alike = |class: &str, past| match call {
            true => project.method_alike_on_paths(class, (name, on), past, self.asker()),
            false => project.found_alike_on_paths(class, name, past),
        };
        match recv {
            Ty::Union(os) => os.iter().all(|o| alike(&o.class, None)),
            _ => (self.static_receiver(recv))
                .is_none_or(|(class, skip_self, _)| alike(class, skip_self.then_some(class))),
        }
    }

    /// A union holds only instances, so each lookup has a single receiver.
    fn member_on_one(&self, recv: &Ty, attr: &str, exact: &dyn Fn() -> bool) -> Step {
        let cx = self;
        match self.field_held(recv, attr) {
            Some(FieldHeld::Built(held)) => return item_ty(held.clone()),
            Some(FieldHeld::Joined(t)) => return Ok(Some(t)),
            Some(FieldHeld::TooMany) => return Ok(None),
            None => {}
        }
        let Some((class, skip_self, self_ty)) = self.static_receiver(recv) else {
            return Ok(None);
        };
        let alias = match recv {
            Ty::Inst(_) => cx.instance_alias(class, attr),
            Ty::Ref(_) => cx.class_object_getter(class, attr, false),
            Ty::Class(_) => cx.class_object_getter(class, attr, true),
            _ => None,
        };
        if let Some(value) = alias {
            return Ok(value);
        }
        if let Ty::Inst(obj) = recv
            && let Some(t) = cx.project.type_argument(obj, attr)
        {
            return Ok(Some(t));
        }
        let t = match cx.store_read_member(class, attr, skip_self) {
            Some(Read::Pending) => return Err(Pending),
            Some(Read::Of(t)) => Some(t),
            None => {
                let exact = cx.project.names_property(attr) && exact();
                (cx.project).member_type_on(class, attr, (skip_self, exact), cx.asker())
            }
        };
        if let Some(t) = t {
            return Ok(cx
                .project
                .declared_ty(&t)
                .and_then(|t| t.bind_self(Some(&self_ty))));
        }
        let Ty::Inst(_) = recv else {
            return Ok(None);
        };
        // A row typing the read `Self` gives the instance's own class (`Path.parent`).
        // A `C[X]` row gives a `C` of `X`s (`NamedTuple._fields`, a tuple of strings).
        if let Some(row) = cx.project.catalog_attribute(class, attr, cx.kb) {
            let (container, items) = heki_kb::split_items(&row);
            let holding = |item| Ty::container(container, Args::items(Elem::Of(item)));
            return Ok(Some(match items {
                _ if container == heki_kb::SELF_RETURN_TYPE => self_ty,
                heki_kb::RowItems::Receiver => holding(self_ty),
                heki_kb::RowItems::Of(item) => holding(Ty::inst(item)),
                heki_kb::RowItems::Untracked => Ty::inst(container),
            }));
        }
        if matches!(attr, "value" | "_value_")
            && let Some(value) = cx.project.enum_value_class(class)
        {
            return Ok(Some(value));
        }
        // An instance of a library class: the attribute its stub declares. A project subclass
        // may bind the name itself, which the project's own facts above decide.
        Ok((!cx.project.is_project_class(class))
            .then(|| stub_types::attribute_result(&cx.library, class, attr, &self_ty))
            .flatten())
    }

    /// [`Self::attribute_step`] once the stores deciding attribute types have bound theirs.
    pub(crate) fn attribute_ty(&self, recv: &Ty, attr: &str) -> Option<Ty> {
        self.attribute_step(recv, attr).ok().flatten()
    }
}

impl<'e, 'a> Engine<'e, 'a> {
    /// Whether a project class binds the in-place method `x op= y` calls on an instance of
    /// `o`'s class.
    fn defines_in_place(&self, o: &Obj, op: BinOpKind) -> bool {
        let cx = self.cx;
        let method = op.in_place_method();
        let targets =
            (cx.project).method_targets(&o.class, method, false, &o.excluded, cx.kb, cx.asker());
        matches!(targets, Callee::Project(..) | Callee::TooMany(_))
    }

    /// What the operator `op` gives on the operands `lhs` and `rhs`, when the library types the
    /// special method that runs: the left operand's (`path / "a"`), else, the left operand being
    /// a `str`, which has none of the reflected ones, the right operand's reflected one (`"a" /
    /// path`). The left operand's method gives `NotImplemented` for an operand it does not
    /// handle, and the right operand's reflected method then runs: the left's result is typed
    /// only when the right operand is a `str` or has the catalogued reflected method itself.
    /// Past the catalog, the standard library's stubs type the left operand's method when the
    /// right operand is of the left operand's class (`n + 1`, `"A" + s`), which a builtin's
    /// method handles, or a `str`. A method a project class defines is not followed, and an
    /// operand of no known class leaves the result untyped, whatever the other operand is.
    fn operator(&self, op: BinOpKind, lhs: (VarId, Option<&Ty>), rhs: VarId) -> Step {
        let (lhs_var, Some(Ty::Inst(left))) = lhs else {
            return Ok(None);
        };
        let cx = self.cx;
        let library = |o: &Obj, method: &str| match cx.project.method_targets(
            &o.class,
            method,
            false,
            &o.excluded,
            cx.kb,
            cx.asker(),
        ) {
            Callee::External(symbol) => Some(symbol),
            _ => None,
        };
        let catalogued =
            |o: &Obj, method: &str| library(o, method).is_some_and(|s| cx.catalog(&s).is_some());
        let right = self.need(rhs)?;
        let right_class = right.and_then(|r| match r {
            Ty::Inst(o) => Some(o),
            _ => None,
        });
        let left_result = || {
            let call = Passed::positional(std::slice::from_ref(&rhs));
            self.member_result(&Ty::Inst(left.clone()), op.method(), call)
        };
        if catalogued(left, op.method()) {
            let handled = right_class
                .is_some_and(|o| o.class == "builtins.str" || catalogued(o, op.reflected_method()));
            return Ok(handled.then(left_result).flatten());
        }
        if left.class == "builtins.str"
            && let Some(o) = right_class
            && catalogued(o, op.reflected_method())
        {
            let call = Passed::positional(std::slice::from_ref(&lhs_var));
            return Ok(self.member_result(&Ty::Inst(o.clone()), op.reflected_method(), call));
        }
        let declared =
            library(left, op.method()).is_some_and(|s| stub_types::types_call(&cx.library, &s));
        let handled =
            right_class.is_some_and(|o| o.class == "builtins.str" || o.class == left.class);
        Ok((declared && handled).then(left_result).flatten())
    }

    /// [`Self::member_call`], open where a class of another `class` statement may run another
    /// method: what the definition the last statements' classes find returns is then one
    /// candidate ([`TypeCtx::alike_on_paths`]).
    fn member_result(&self, recv: &Ty, method: &str, call: Passed<'_>) -> Option<Ty> {
        let result = self.member_call(recv, method, call);
        match self.cx.alike_on_paths(recv.through_open(), method, true) {
            true => result,
            false => result.map(|t| t.opened()),
        }
    }

    /// What calling method `method` on a value of type `recv` returns: on an instance, what the
    /// return facts of every definition the call may run agree on
    /// ([`TypeCtx::dispatched_return`]), else the return annotation of the definition the
    /// receiver's MRO finds first (`Self` bound to the receiver), as for a type checker; past the
    /// project classes, what the ecosystem knowledge base says of the
    /// method of the first external base: a copy (`model_copy`, `list.copy`) and a fluent
    /// builder (`return_type = "Self"`) have their receiver's type.
    fn member_call(&self, recv: &Ty, method: &str, call: Passed<'_>) -> Option<Ty> {
        // What a call on an open value gives is open ([`Self::unlocked_from`]).
        let recv = recv.through_open();
        if let Ty::Union(os) = recv {
            return join_all(
                os.iter()
                    .map(|o| self.member_call(&Ty::Inst(o.clone()), method, call)),
            );
        }
        let cx = self.cx;
        // A field holding a named object: the call calls it, binding no receiver.
        match self.cx.field_held(recv, method) {
            Some(FieldHeld::Built(Elem::Of(t))) => return self.called(t, call),
            Some(FieldHeld::Joined(t)) => return self.called(&t, call),
            Some(FieldHeld::Built(Elem::Empty | Elem::Unknown) | FieldHeld::TooMany) => {
                return None;
            }
            None => {}
        }
        let (class, skip_self, self_ty) = self.cx.static_receiver(recv)?;
        // A name of a class, or of its member, that may hold another object: the call may run
        // that object (R1, `ProjectDecls::name_holds`).
        let on_name = matches!(recv, Ty::Ref(_));
        if on_name && !cx.project.holds_definition(class, cx.asker()) {
            return None;
        }
        // A class body binding `method` to a name (`factory = Scope`): the call calls what it
        // names, a bound method returning what the function does. Bound to different objects on
        // different paths, the call gives what one of them returns, of no one type.
        if !skip_self && let Some(alias) = cx.project.class_aliases(class, method, cx.asker()) {
            return match (&alias.names[..], alias.defined, alias.partial) {
                ([(named, is_static)], None, None) => {
                    // The instance is the first argument of a function it binds, which shifts
                    // the others: they are not followed.
                    let shifted = matches!(recv, Ty::Inst(_))
                        && !is_static
                        && cx.project.instance_binds(named);
                    let call = if shifted { Passed::unknown() } else { call };
                    self.called(&cx.named(named), call)
                }
                // Whether it binds the instance or not, the partial object calls the callable it
                // holds, which gives what it returns.
                ([], None, Some(partial)) => {
                    let callable = Ty::Partial(
                        Box::new(cx.named(&partial.callable)),
                        partial.held(),
                        partial.keywords.clone(),
                    );
                    self.called(&callable, call)
                }
                _ => None,
            };
        }
        if on_name
            && !cx
                .project
                .holds_definition(&format!("{class}.{method}"), cx.asker())
        {
            return None;
        }
        if let Some(key) = cx.project.mro_definition(class, method, skip_self) {
            if cx
                .project
                .member_rebound(class, method, skip_self, cx.asker())
            {
                return None;
            }
            // Code that binds the method again past the class bodies may make the call run
            // another object: what the definition returns is one candidate, the result open.
            let on = match recv {
                Ty::Inst(_) => LookupOn::Instance,
                _ => LookupOn::Class,
            };
            let unnamed = cx.project.binds_unnamed(class, method, skip_self, true);
            let open = (cx.project)
                .rebound_on((class, on), (skip_self, None), method, cx.asker())
                .max(unnamed.then_some(Opening::Other));
            let decl = cx.project.function_decl(&key)?;
            let result = 'definition: {
                // Calling what a property returns is calling its value, not the getter; a class
                // object holds the property object itself, which raises when called.
                if decl.reads_as_property() {
                    let on_instance = matches!(recv, Ty::Inst(_) | Ty::Super(_));
                    let value = on_instance
                        .then(|| self.cx.attribute_step(recv, method).ok().flatten())
                        .flatten();
                    break 'definition value.and_then(|v| self.called(&v, call));
                }
                if decl.returned_import.is_some() {
                    break 'definition decl
                        .declared_return(cx.project, cx.asker())
                        .map(|t| decl.call_type(t));
                }
                if !skip_self
                    && matches!(recv, Ty::Inst(_))
                    && let Some(t) = cx.dispatched_return(class, method, decl, &self_ty, |i, k| {
                        self.passed(call, i, k)
                    })
                {
                    break 'definition Some(t);
                }
                decl.return_type
                    .as_ref()
                    .and_then(|t| cx.project.declared_ty(t))
                    .and_then(|t| t.bind_self(Some(&self_ty)))
                    .map(|t| decl.call_type(t))
            };
            return result.map(|t| t.opened_as(open));
        }
        // An attribute of an instance that no class of its MRO defines a method of holds a value
        // of its declared type, and the call calls that value as a call of a parameter declared
        // alike does: a `Callable[..., T]` gives the `T` it names, a `type[C]` an instance of `C`
        // (`TypeCtx::called_member` gives the call's targets).
        if matches!(recv, Ty::Inst(_) | Ty::Super(_))
            && cx.project.is_project_class(class)
            && let Some(result) = self
                .cx
                .attribute_step(recv, method)
                .ok()
                .flatten()
                .and_then(|value| self.called(&value, call))
        {
            return Some(result);
        }
        let excluded = match recv {
            Ty::Inst(o) => &o.excluded,
            _ => Excluded::NONE,
        };
        let callee =
            (cx.project).method_targets(class, method, skip_self, excluded, cx.kb, cx.asker());
        let entry = match &callee {
            Callee::External(symbol) => cx.catalog(symbol),
            _ => None,
        };
        match (&callee, entry) {
            (_, Some(e))
                if e.copy_sanitizer.is_some()
                    || e.returns_receiver_in(e.case_for(|i, k| self.passed(call, i, k))) =>
            {
                Some(self_ty)
            }
            // The call gives a container of instances of the receiver's class (`iterdir`).
            (_, Some(e))
                if e.returns_receiver_items_in(e.case_for(|i, k| self.passed(call, i, k))) =>
            {
                let class = e.return_type_in(e.case_for(|i, k| self.passed(call, i, k)))?;
                Some(Ty::container(class, Args::items(Elem::Of(self_ty))))
            }
            _ => cx
                .callee_result(&callee, |i, k| self.passed(call, i, k))
                .or_else(|| {
                    let Callee::External(symbol) = &callee else {
                        return None;
                    };
                    let on_instance = matches!(recv, Ty::Inst(_) | Ty::Super(_));
                    // An instance of a project class deriving from a library container: the
                    // library method gives what it gives on the instance the class is. Through
                    // `super()`, one reading the stored items is the one past the class, whatever
                    // the class binds.
                    let asker = cx.asker();
                    let reached = matches!(recv, Ty::Super(_)).then(|| {
                        let past = ReachedMethod::PastClass;
                        cx.project.reached_view(class, past, method, asker)
                    });
                    let view = reached.flatten().or_else(|| {
                        (on_instance)
                            .then(|| cx.project.library_view(class, method, asker))
                            .flatten()
                    });
                    if let Some(item) = view
                        .as_ref()
                        .and_then(|v| self.container_method(v, method, call))
                    {
                        return match item {
                            Elem::Of(t) => Some(t),
                            Elem::Empty | Elem::Unknown => None,
                        };
                    }
                    stub_types::method_result(
                        &cx.library,
                        symbol,
                        &self_ty,
                        view.as_ref(),
                        on_instance,
                        call.overloads(),
                    )
                }),
        }
    }

    /// What calling a value of type `callee` returns: a partial object calls what it wraps, a
    /// `Callable[..., T]` gives the `T` it names ([`Args::Returns`]), any other instance calls
    /// its `__call__`.
    fn called(&self, callee: &Ty, call: Passed<'_>) -> Option<Ty> {
        // What calling an open value gives is open, also where no variable holds the callee
        // for [`Self::unlocked_from`] to read (a class body binding a name read through an
        // import name that may hold another object, `Client = backend.Backend`).
        if let Ty::Open(callee) = callee {
            return (self.called(&callee.0, call)).map(|t| t.opened_as(Some(callee.1)));
        }
        if let Some(result) = callee.returned() {
            return Some(result.clone());
        }
        let named = |fqn: &str, through| {
            self.cx
                .call_result(fqn, through, |i, k| self.passed(call, i, k))
        };
        match callee {
            Ty::Ref(fqn) => named(fqn, CalledThrough::Name),
            Ty::Class(fqn) => named(fqn, CalledThrough::ClassObject),
            // What the partial object binds shifts the arguments: they are not followed.
            Ty::Partial(inner, ..) => self.called(inner, Passed::unknown()),
            Ty::OneOf(fqns) => join_all(fqns.iter().map(|fqn| named(fqn, CalledThrough::Name))),
            other => {
                let depth = self.call_depth.get();
                if depth >= MAX_CALL_DEPTH {
                    return None;
                }
                self.call_depth.set(depth + 1);
                let result = self.member_result(other, "__call__", call);
                self.call_depth.set(depth);
                result
            }
        }
    }

    /// The type the type expression in `var` names (`typing.cast`'s first argument): what its
    /// text names as an annotation (a string, `list[Model]`, `Model | None`, an alias), or else
    /// a class object (`Exception`, a local bound to a class, an item of a tuple of classes). A
    /// subscript of a builtin container class whose text names nothing (`list[kind]`) names no
    /// type, though it is an alias of its class.
    fn type_form(&self, var: VarId) -> Option<Ty> {
        let cx = self.cx;
        let named = resolver::type_expression_text(self.shape, cx.module, var)
            .and_then(|text| cx.module.resolve_annotation_ty(&text))
            .and_then(|t| cx.project.declared_ty(&t))
            .and_then(|t| t.bind_self(self.self_ty.as_ref()));
        if named.is_some() {
            return named;
        }
        let subscripted_class = match self.shape.inst(self.shape.copy_root(var)).map(|i| &i.kind) {
            Some(InstKind::SubscriptLoad { obj, .. }) => {
                matches!(self.fact(*obj), Fact::Known(Ty::Ref(class)) if crate::types::runtime_generic(&class))
            }
            _ => false,
        };
        if subscripted_class {
            return None;
        }
        match self.fact(var) {
            Fact::Known(Ty::Ref(class) | Ty::Class(class)) => Some(Ty::inst(class)),
            _ => None,
        }
    }

    /// What a method of a container with known arguments returns: the views and values of a
    /// mapping, and the item `pop` removes.
    fn container_method(&self, o: &Obj, method: &str, call: Passed<'_>) -> Option<Elem> {
        let view = |class: &str, item: Elem| Elem::Of(Ty::container(class, Args::items(item)));
        // A `None` default adds nothing.
        let or_default = |v: &Elem| match (v, self.passed_default(call, 1, Some("default"))) {
            (Elem::Of(a), Elem::Of(b)) => Elem::of(self.cx.join(a, &b)),
            (v, default) => v.join(&default),
        };
        Some(match (&o.args, method) {
            (Args::Map(k, v), "items") => {
                view("typing.ItemsView", pair((**k).clone(), (**v).clone()))
            }
            (Args::Map(_, v), "values") => view("typing.ValuesView", (**v).clone()),
            (Args::Map(k, _), "keys") => view("typing.KeysView", (**k).clone()),
            (Args::Map(_, v), "get" | "pop" | "setdefault") => or_default(v),
            (Args::Map(k, v), "popitem") => pair((**k).clone(), (**v).clone()),
            (Args::Items(e), "pop") => (**e).clone(),
            _ => return None,
        })
    }
}

/// Whether `call` unpacks arguments (`*args`, `**kwargs`), which may bind parameters heki does not
/// see.
fn unpacks(call: &Passed<'_>) -> bool {
    call.star_from.is_some() || call.kwargs.iter().any(|(k, _)| k.is_none())
}

mod open_values;
#[cfg(test)]
mod tests;
