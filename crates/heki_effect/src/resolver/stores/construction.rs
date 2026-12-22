//! What the module's code tells of how the instances of its classes are made
//! ([`ModuleDecls::construction`]).

use super::{AttrName, AttrOp, attr_op, insts, key_name, self_of};
use crate::ModuleInput;
use crate::resolver::init_containers::Paths;
use crate::resolver::{
    ConstructionFacts, ConstructionSite, ModuleDecls, TypeCtx, is_summarized_function,
};
use crate::types::Ty;
use heki_ir::walk::{Budget, FnShape, Use, Visit, reach};
use heki_ir::{InstKind, Terminator, VarId};
use rustc_hash::FxHashSet;
use std::collections::BTreeSet;

/// Whether `kind` may be a `__new__` call or a store of an attribute ([`attr_op`]), by its form
/// alone: only the functions with one are inferred. A call of `setattr` or `object.__setattr__`
/// takes three positional arguments, and its callee may be any value but a global that holds
/// another object.
fn may_construct_or_store(cx: &TypeCtx<'_>, shape: &FnShape<'_>, kind: &InstKind) -> bool {
    match kind {
        InstKind::AttrStore { .. } => true,
        InstKind::MethodCall { method, .. } => {
            matches!(method.as_str(), "__new__" | "__setattr__" | "setattr")
        }
        InstKind::Call {
            callee_var: Some(callee),
            args,
            kwargs,
            star_from: None,
            ..
        } if args.len() == 3 && kwargs.is_empty() => {
            match shape.inst(shape.copy_root(*callee)).map(|inst| &inst.kind) {
                Some(InstKind::LoadGlobal { name, .. }) => matches!(
                    cx.global(name).through_open(),
                    Ty::Ref(held) if super::STORE_BUILTINS.contains(&held.as_str())
                ),
                _ => true,
            }
        }
        _ => false,
    }
}

/// [`ModuleDecls::construction`]: per function, the `__new__` calls making an instance of a
/// class without its `__init__` ([`ConstructionSite`]), each followed forward through copies
/// to the stores into the object and its `return`s; and the attribute stores of the module's
/// code through the one recognition of stores ([`attr_op`]), by receiver.
pub(super) fn record(input: &ModuleInput<'_>, cx: &TypeCtx<'_>, decls: &mut ModuleDecls) {
    let mut facts = ConstructionFacts::default();
    let mut sites: Vec<ConstructionSite> = Vec::new();
    for f in &input.ir.functions {
        let shape = FnShape::new(f);
        if !(insts(f).any(|inst| may_construct_or_store(cx, &shape, &inst.kind))) {
            continue;
        }
        let types = cx.infer_types(f);
        let vals = types.vals();
        let def = |v: VarId| shape.inst(v);
        let key = |v: VarId| key_name(cx, f, v, &def, &vals);
        // A class object: `cls`, `type(self)`, a class by its name (`Pool`, `object`), or
        // `self.__class__` where reading it gives the instance's class
        // (`ProjectDecls::reads_own_class`).
        let class_of = |v: VarId| match types.ty(v) {
            Some(Ty::Class(c) | Ty::Ref(c)) => Some(cx.project.canonical(c)),
            _ => match def(shape.copy_root(v)).map(|i| &i.kind) {
                Some(InstKind::AttrLoad { obj, attr, .. }) if attr == "__class__" => types
                    .ty(*obj)
                    .and_then(Ty::obj)
                    .filter(|o| cx.project.reads_own_class(&o.class, cx.kb, cx.asker()))
                    .map(|o| cx.project.canonical(&o.class)),
                _ => None,
            },
        };
        let budget = Budget::of_function("construction sites", f);
        let mut own: FxHashSet<VarId> = FxHashSet::default();
        for inst in insts(f) {
            let InstKind::MethodCall {
                dst,
                recv,
                method,
                args,
                kwargs,
                star_from: None,
                ..
            } = &inst.kind
            else {
                continue;
            };
            let class = (method == "__new__" && f.name != "__new__" && args.len() == 1)
                .then(|| class_of(args[0]))
                .flatten()
                .filter(|c| {
                    kwargs.is_empty()
                        && class_of(*recv).is_some_and(|r| r == *c || r == "builtins.object")
                });
            let Some(class) = class else {
                continue;
            };
            // A set: each store asks whether its value is one of the copies. The order the copies
            // are read in decides nothing.
            let mut held: FxHashSet<VarId> = FxHashSet::default();
            let next = |v: VarId, out: &mut Vec<VarId>| {
                for u in shape.readers(v) {
                    if let Use::Inst(b, i) = *u
                        && let InstKind::Copy { dst, .. } =
                            &f.blocks[b.0 as usize].insts[i as usize].kind
                    {
                        out.push(*dst);
                    }
                }
            };
            let complete = reach(&budget, [*dst], next, |v| {
                held.insert(v);
                Visit::<()>::Expand
            });
            let mut escapes = complete.is_open();
            let mut stores: BTreeSet<Box<str>> = BTreeSet::new();
            for &v in &held {
                for u in shape.readers(v) {
                    let (b, i) = match *u {
                        Use::Inst(b, i) => (b, i),
                        Use::Terminator(b) => {
                            let returned =
                                matches!(f.blocks[b.0 as usize].terminator, Terminator::Return(_));
                            escapes |= !returned;
                            continue;
                        }
                        Use::Phi(..) => {
                            escapes = true;
                            continue;
                        }
                    };
                    match &f.blocks[b.0 as usize].insts[i as usize].kind {
                        InstKind::Copy { .. } => {}
                        InstKind::AttrStore { obj, attr, value }
                            if *obj == v && !held.contains(value) =>
                        {
                            stores.insert(Box::from(attr.as_str()));
                        }
                        _ => escapes = true,
                    }
                }
            }
            own.extend(held);
            sites.push(ConstructionSite {
                function: Box::from(f.qualname.as_str()),
                class: class.into(),
                span: inst.span,
                stores: stores.into_iter().collect(),
                escapes,
            });
        }
        let selfs = is_summarized_function(f)
            .then(|| self_of(cx, f))
            .flatten()
            .filter(|_| f.owner_class_qualname.is_some());
        let constructing = f.name == "__init__" || f.name == "__post_init__";
        // Past the budget no store is known to run on every path.
        let paths = (constructing && selfs.is_some())
            .then(|| Paths::of(&shape, &budget).map(Some).open_means(None))
            .flatten();
        for (b, i, inst) in (f.blocks.iter())
            .flat_map(|bb| (bb.insts.iter().enumerate()).map(move |(i, inst)| (bb.id, i, inst)))
        {
            let Some(AttrOp::Store { obj, name, .. }) = attr_op(&inst.kind, |v| vals.get(&v), key)
            else {
                continue;
            };
            if own.contains(&obj) {
                continue;
            }
            let always = match (&name, &paths) {
                (AttrName::Named(attr), Some(p)) if p.on_every_return((b, i)) => {
                    Some(attr.to_string())
                }
                _ => None,
            };
            let names: Vec<String> = match name {
                AttrName::Named(attr) => vec![attr.to_string()],
                AttrName::OneOf(attrs) => attrs.iter().map(|a| a.to_string()).collect(),
                _ => vec!["*".to_owned()],
            };
            let receiver = match &selfs {
                Some((class, selfs)) if selfs.contains(&obj) => {
                    if constructing {
                        if let Some(attr) = always {
                            let key = format!("{class}.{}", f.name);
                            facts.init_always.entry(key).or_default().insert(attr);
                        }
                        let init = facts.init.entry((*class).to_owned()).or_default();
                        init.extend(names);
                        continue;
                    }
                    if f.name == "__setstate__" {
                        continue;
                    }
                    cx.project
                        .canonical(&format!("{}.{class}", input.module_name))
                }
                _ => match types.ty(obj) {
                    Some(Ty::Inst(o)) => cx.project.canonical(&o.class),
                    _ => "*".to_owned(),
                },
            };
            facts.later.entry(receiver).or_default().extend(names);
        }
    }
    facts.sites = sites.into();
    decls.construction = (facts != ConstructionFacts::default()).then(|| Box::new(facts));
}
