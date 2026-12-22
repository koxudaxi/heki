//! The values that are an instance of exactly their class, and those whose class the code at
//! hand states.

use super::Fact;
use crate::resolver::{self, ProjectDecls, TypeCtx, class_read, module_receiver_read};
use crate::types::{Obj, Ty};
use heki_ir::walk::{And, Budget, Def, Facts, FnShape, Sparse, Use, fixpoint};
use heki_ir::{InstKind, IrFunction, VarId};
use rustc_hash::{FxHashMap, FxHashSet};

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
pub(super) fn exact_instances(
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
        let (InstKind::Call {
            dst,
            is_awaited: false,
            ..
        }
        | InstKind::MethodCall {
            dst,
            is_awaited: false,
            ..
        }) = &inst.kind
        else {
            continue;
        };
        // Most calls give no instance of one class: neither set takes their results.
        let Some(class) = instance_class(*dst) else {
            continue;
        };
        let read = match &inst.kind {
            InstKind::Call {
                callee_var: Some(c),
                ..
            } => {
                if named(*c).is_none_or(|fqn| project.canonical(fqn) != class) {
                    continue;
                }
                if !project.is_project_class(class) {
                    foreign.insert(*dst);
                }
                class_read(cx, shape, *c, named)
            }
            InstKind::MethodCall { recv, method, .. } => {
                if let Some(module) = named(*recv)
                    && !project.is_project_class(class)
                    && project.canonical(&resolver::member_fqn(module, method)) == class
                {
                    foreign.insert(*dst);
                }
                (module_named(*recv))
                    .and_then(|_| module_receiver_read(cx, shape, *recv))
                    .map(|(base, form)| (resolver::member_fqn(&base, method), form))
            }
            _ => None,
        };
        if read
            .is_some_and(|(read, form)| project.names_class_exactly(&read, form, class, cx.asker()))
        {
            made.insert(*dst, class);
        }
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
pub(super) struct ExactInstances {
    pub(super) vars: FxHashSet<VarId>,
    /// The classes of the union a variable holds that it holds an instance of exactly
    /// ([`Inferred::exact_members`]).
    pub(super) members: FxHashMap<VarId, Box<[String]>>,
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

/// The owner of the walk of [`established_values`].
const ESTABLISHED_OWNER: &str = "heki_effect::infer::exact::established_values";

/// The variables of `f` whose class the code at hand states, never what the inference takes to
/// have flowed into a value: the parameters of `stated` ([`super::Inferred::stated`]), a module,
/// class or function a name reads and a name read from one, an instance the function constructs
/// by calling its class by name (`exact`, also an `operator` getter), `super()`, and a copy or a
/// phi of such values alone. What decides the class of any other value (an item of a container,
/// an attribute, what another call returns, a closure cell, a global holding an instance) is
/// code that hands values on, which heki may not follow in full. The greatest such set: a loop
/// passing a value around keeps it. Past the budget only the values decided at once are. Sorted.
pub(super) fn established_values(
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
