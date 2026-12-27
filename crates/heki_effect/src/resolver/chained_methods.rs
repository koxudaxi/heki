//! The methods of a class body that call the next definition of their name along the MRO on
//! every path to a return ([`super::ClassDecl::chains_to_next`]), for the names the ecosystem
//! catalog lists as methods through which a library call has its effect
//! (`heki_kb::EcosystemEntry::effect_methods`: a model's `save`, which `QuerySet.create` runs),
//! and for a metaclass's `__call__`, which then runs `type.__call__` and so the `__init__` of the
//! class it makes. Such an override still runs the next method each time it returns. Also the methods that
//! may call the next definition of their name on some path ([`super::ClassDecl::may_chain_to_next`]),
//! for every name: along the MRO of an instance, that is the definition after their class.

use super::{LocalNames, ModuleDecls, NameBinding, is_summarized_function};
use crate::ModuleInput;
use crate::paths::own_lasting_constants;
use heki_ir::walk::{Answer, Budget, Def, FnShape, Visit, reach};
use heki_ir::{
    BlockId, FnIndex, FunctionKind, InstKind, IrFunction, PathReader, Paths, Progress, VarId,
};
use heki_kb::EffectiveEcosystemKb;
use rustc_hash::FxHashMap;

/// [`super::ClassDecl::chains_to_next`] and [`super::ClassDecl::may_chain_to_next`] of the
/// module's classes, in a module that binds no `super` of its own. `chains_to_next` takes only a
/// plain method (no decorator, which may replace it), the only binding of its name in the class
/// body.
pub(super) fn chained_methods(
    input: &ModuleInput<'_>,
    decls: &mut ModuleDecls,
    kb: &EffectiveEcosystemKb,
) {
    if decls.star_imports.is_some()
        || !matches!(
            decls.lookup("super", false, &LocalNames::default()),
            NameBinding::Unbound
        )
    {
        return;
    }
    let names = &kb.effect_method_names;
    let chained = |name: &str| name == "__call__" || names.contains(name);
    let functions = &input.ir.functions;
    // How many times each class body binds each of the names (a second `def`, an assignment).
    let mut bindings: FxHashMap<(&str, &str), usize> = FxHashMap::default();
    for body in functions.iter().filter(|f| f.is_class_body) {
        for inst in body.blocks.iter().flat_map(|b| &b.insts) {
            if let Some(name) = inst.kind.dst().and_then(|d| body.var_name(d))
                && chained(name)
            {
                *bindings.entry((body.qualname.as_str(), name)).or_default() += 1;
            }
        }
    }
    let constants = std::cell::OnceCell::new();
    for f in functions {
        let (Some(owner), Some(this)) = (&f.owner_class_qualname, f.params.first()) else {
            continue;
        };
        if f.qualname != format!("{owner}.{}", f.name)
            || this.is_vararg
            || this.is_kwarg
            || this.kw_only
            || !calls_own_name(f)
        {
            continue;
        }
        let constants = constants.get_or_init(|| own_lasting_constants(decls, input.ir));
        let ix = FnIndex::new(f, constants);
        let calls = calls_of_next(&ix.shape, f, owner);
        if calls.is_empty() {
            continue;
        }
        let chains = chained(&f.name)
            && bindings.get(&(owner.as_str(), f.name.as_str())) == Some(&1)
            && f.kind == FunctionKind::Sync
            && is_summarized_function(f)
            && f.decorators.is_empty()
            && calls_next_on_every_return(&ix, &calls, this.var);
        for class in decls.classes.get_mut(owner).into_iter() {
            class.may_chain_to_next.insert(f.name.clone());
            if chains {
                class.chains_to_next.insert(f.name.clone());
            }
        }
    }
}

/// Whether the method `f` calls a method of its own name on any object.
fn calls_own_name(f: &IrFunction) -> bool {
    (f.blocks.iter().flat_map(|b| &b.insts))
        .any(|inst| matches!(&inst.kind, InstKind::MethodCall { method, .. } if *method == f.name))
}

/// The calls in the method `f` of the class `owner` of the method of its own name on `super()`
/// or on `super(Owner, obj)`, each with the `obj` it names (`None` for `super()`): along the MRO
/// of the object's class, each runs the definition after `owner`.
fn calls_of_next(
    shape: &FnShape<'_>,
    f: &IrFunction,
    owner: &str,
) -> Vec<(BlockId, usize, Option<VarId>)> {
    let names_owner = |v: VarId| matches!(shape.inst(v).map(|i| &i.kind), Some(InstKind::LoadGlobal { name, .. }) if name == owner);
    let super_of = |recv: VarId| match shape.inst(shape.copy_root(recv)).map(|i| &i.kind) {
        Some(InstKind::Call {
            callee,
            callee_var: Some(called),
            args,
            kwargs,
            star_from: None,
            ..
        }) if callee == "super"
            && kwargs.is_empty()
            && matches!(
                shape.inst(*called).map(|i| &i.kind),
                Some(InstKind::LoadGlobal { name, .. }) if name == "super"
            )
            && (args.is_empty() || matches!(args[..], [class, _] if names_owner(class))) =>
        {
            Some(args.get(1).copied())
        }
        _ => None,
    };
    (f.blocks.iter())
        .flat_map(|b| (b.insts.iter().enumerate()).map(move |(i, inst)| (b.id, i, inst)))
        .filter_map(|(b, i, inst)| match &inst.kind {
            InstKind::MethodCall { recv, method, .. } if *method == f.name => {
                super_of(*recv).map(|obj| (b, i, obj))
            }
            _ => None,
        })
        .collect()
}

/// Whether every path from the entry of the method `ix.f` to a normal return passes one of the
/// `calls` of the next definition ([`calls_of_next`]), which returned, on `super()` or on
/// `super(Owner, self)` with `this` the instance: one call need not be on every path (a `return
/// super().save(...)` on each side of a branch). Past the budget, it is not known to.
fn calls_next_on_every_return(
    ix: &FnIndex<'_>,
    calls: &[(BlockId, usize, Option<VarId>)],
    this: VarId,
) -> bool {
    let budget = Budget::of_function("resolver::chained_methods", ix.f);
    let on_self: Vec<(BlockId, usize)> = (calls.iter())
        .filter(|(_, _, obj)| {
            obj.is_none_or(|obj| holds_only(&ix.shape, &budget, obj, this).open_means(false))
        })
        .map(|(b, i, _)| (*b, *i))
        .collect();
    // An override that never calls the next definition on the instance runs none of the
    // library's method.
    !on_self.is_empty()
        && Paths::new(ix, &PathReader::ir(), &budget)
            .on_every_return_passes_one_of(&on_self, Progress::Returned)
            .open_means(false)
}

/// Whether `v` holds the value `this` whenever it is read: every value it copies, or a phi of it
/// joins, back to where it is made, is `this`. Open past the budget.
fn holds_only(shape: &FnShape<'_>, budget: &Budget, v: VarId, this: VarId) -> Answer<bool> {
    let f = shape.f;
    let sources = |x: VarId, out: &mut Vec<VarId>| match shape.def(x) {
        Def::Phi(b, i) => {
            out.extend(f.block(b).phis[i as usize].incoming.iter().map(|(_, s)| *s));
        }
        _ => out.push(shape.copy_root(x)),
    };
    let other = reach(budget, [v], sources, |x| {
        let passes_on = matches!(shape.def(x), Def::Phi(..))
            || matches!(shape.inst(x).map(|i| &i.kind), Some(InstKind::Copy { .. }));
        if x == this {
            Visit::Prune
        } else if passes_on {
            Visit::Expand
        } else {
            Visit::Stop(())
        }
    });
    other.map(|made_elsewhere| made_elsewhere.is_none())
}
