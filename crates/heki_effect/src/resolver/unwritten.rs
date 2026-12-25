//! What a call of a class or a function of the project runs that neither the call nor the
//! callee's body names: the default factories of the class's fields (`tags: list[str] =
//! field(default_factory=load)`), and the implementations registered with a
//! `functools.singledispatch` function.

use super::{
    CHA_CANDIDATE_LIMIT, Callee, Chase, InitStep, KeyKind, ModuleDecls, ProjectDecls,
    decorator_parts, member_fqn,
};
use crate::lambdas::dotted_name;
use crate::{FuncKey, ModuleInput};
use heki_ast::Branches;
use heki_ir::small::SmallMap;
use heki_ir::walk::FnShape;
use heki_ir::{InstKind, IrFunction, VarId};

/// The fqn of the callable that gives each field its value where a construction passes none.
pub type DefaultFactories = SmallMap<Box<str>, Box<str>>;

/// Find [`super::SparseDecls::default_factories`] and [`super::SparseDecls::registered`].
pub(super) fn record(input: &ModuleInput<'_>, decls: &mut ModuleDecls) {
    let functions = &input.ir.functions;
    let factories: SmallMap<Box<str>, _> = (functions.iter().filter(|f| f.is_class_body))
        .map(|f| {
            (
                f.qualname.as_str().into(),
                default_factories(input, f, decls),
            )
        })
        .filter(|(_, factories)| !factories.is_empty())
        .collect();
    let dispatches = |name: &str| {
        let names = &["singledispatch", "singledispatchmethod"];
        let mut defined = functions.iter().filter(|f| f.qualname == name);
        defined.any(|f| (f.decorators.iter()).any(|d| decls.decorator_is(d, names, Branches::Any)))
    };
    let mut registered: SmallMap<Box<str>, Vec<Box<str>>> = SmallMap::new();
    for f in functions {
        for function in f.decorators.iter().filter_map(|d| registering(f, d)) {
            if registered.contains_key(function.as_str()) || dispatches(&function) {
                let all = registered.entry(function.into()).or_default();
                // Several are named `_` as a rule: one summary has the facts of them all.
                if all.iter().all(|name| **name != *f.qualname) {
                    all.push(f.qualname.as_str().into());
                }
            }
        }
    }
    if !factories.is_empty() || !registered.is_empty() {
        let sparse = decls.sparse.get_or_insert_with(Box::default);
        (sparse.default_factories, sparse.registered) = (factories, registered);
    }
}

/// The function whose `register` the decorator `text` of `f` names (`shown` of
/// `@shown.register(int)`), by its qualname where the scope of `f` defines it.
fn registering(f: &IrFunction, text: &str) -> Option<String> {
    let function = decorator_parts(text).0.strip_suffix(".register")?;
    Some(match f.qualname.rsplit_once('.') {
        Some((scope, _)) => member_fqn(scope, function),
        None => function.to_owned(),
    })
}

/// Whether every decorator of `f` registers it with a dispatching function of the module, which
/// gives `f` back and hands it the arguments of the call.
pub(super) fn only_registered(f: &IrFunction, decls: &ModuleDecls) -> bool {
    let registered = decls.sparse.as_deref().map(|s| &s.registered);
    let known = |name: String| registered.is_some_and(|r| r.contains_key(name.as_str()));
    (f.decorators.iter()).all(|d| registering(f, d).is_some_and(known))
}

/// The default factories of the class whose body is `body`: what the call bound to a field
/// passes by the keyword `default_factory`, whichever field specifier is called (PEP 681 gives
/// the keyword its meaning). One of a builtin (`list`) runs no code of the project.
fn default_factories(
    input: &ModuleInput<'_>,
    body: &IrFunction,
    decls: &ModuleDecls,
) -> DefaultFactories {
    let factory = |kind: &InstKind| match kind {
        InstKind::Call { kwargs, .. } | InstKind::MethodCall { kwargs, .. } => (kwargs.iter())
            .find_map(|(name, v)| (name.as_deref()? == "default_factory").then_some(*v)),
        _ => None,
    };
    let insts = || body.blocks.iter().flat_map(|b| &b.insts);
    if !insts().any(|i| factory(&i.kind).is_some()) {
        return DefaultFactories::new();
    }
    let shape = FnShape::new(body);
    let field = |kind: &InstKind| {
        // A class body binds a name as a named copy.
        let InstKind::Copy { dst, .. } = kind else {
            return None;
        };
        let value = factory(&shape.inst(shape.copy_root(*dst))?.kind)?;
        let callable = callable_name(input, &shape, value, decls)?;
        let builtin = callable.starts_with("builtins.");
        (!builtin).then_some((body.var_name(*dst)?.into(), callable.into()))
    };
    insts().filter_map(|i| field(&i.kind)).collect()
}

/// The fqn of the callable `value` holds in the class body `shape`: a function the body or a
/// lambda defines, a name of the module, or what a `functools.partial` of one calls.
fn callable_name(
    input: &ModuleInput<'_>,
    shape: &FnShape<'_>,
    value: VarId,
    decls: &ModuleDecls,
) -> Option<String> {
    let resolve = |name: &str| decls.resolve_dotted(name, false);
    let named = |v| resolve(&dotted_name(shape, false, v)?);
    let (called, args) = match shape.inst(shape.copy_root(value)).map(|i| &i.kind) {
        Some(InstKind::MakeClosure { func_id, .. }) => {
            let function = input.ir.function((*func_id)?);
            return Some(member_fqn(&decls.module_name, &function.qualname));
        }
        Some(InstKind::Call { callee, args, .. }) => (resolve(callee)?, args),
        Some(InstKind::MethodCall {
            recv, method, args, ..
        }) => (format!("{}.{method}", named(*recv)?), args),
        _ => return named(value),
    };
    (called == "functools.partial").then(|| named(*args.first()?))?
}

impl ProjectDecls {
    /// The fields of the project class `class` with a default factory, each with the factory, as
    /// a construction passing none of them runs it, along the MRO: none where an `__init__` that
    /// calls no other builds the instance, and none of a field a class before binds again.
    pub(crate) fn default_factories(&self, class: &str) -> Vec<(&str, &str)> {
        let order = self.kept_mro(class, Chase::Reexports).order;
        let mut found = Vec::new();
        for (at, class) in order.iter().enumerate() {
            self.read(|k| k.note(KeyKind::ClassFact, class));
            let decl = self.class(class);
            if decl.and_then(|d| d.init_step.as_deref()) == Some(&InitStep::Own) {
                break;
            }
            let own = self
                .split_module(class)
                .and_then(|(module, name)| (module.sparse.as_deref()?.default_factories).get(name));
            let bound_before = |field: &str| {
                let mut before = order[..at].iter().filter_map(|c| self.class(c));
                before.any(|c| c.members.contains(field))
            };
            let own = own.into_iter().flatten().map(|(f, c)| (&**f, &**c));
            found.extend(own.filter(|(field, _)| !bound_before(field)));
        }
        found
    }

    /// What a call of the functions `callees` may run in their place: the implementations
    /// registered with them, `None` for functions with none.
    pub(crate) fn registered_with(&self, callees: &[FuncKey], binds_recv: bool) -> Option<Callee> {
        let mut found = Vec::new();
        for key in callees {
            let sparse = (self.module(&key.module)).and_then(|m| m.sparse.as_deref());
            let all = sparse.and_then(|s| s.registered.get(key.qualname.as_str()));
            found.extend(all.into_iter().flatten().map(|name| FuncKey {
                module: key.module.clone(),
                qualname: name.to_string(),
            }));
        }
        match found.len() {
            0 => None,
            n if n > CHA_CANDIDATE_LIMIT => Some(Callee::TooMany(Some(found.into()))),
            _ => Some(Callee::Project(found, binds_recv)),
        }
    }
}
