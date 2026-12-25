//! The default factories of the fields of dataclasses and pydantic models ([`InitField::factory`])
//! and the ones a call of the class runs ([`ProjectDecls::factories_run`]).

use super::{Generated, InitField, InitFields};
use crate::ModuleInput;
use crate::lambdas::dotted_name;
use crate::resolver::sentinels::module_read;
use crate::resolver::{
    Chase, ClassDecl, KeyKind, MODEL_BASES, ModuleDecls, PLAIN_BASES, ProjectDecls, member_fqn,
    models::PYDANTIC_FIELDS,
};
use heki_ir::walk::FnShape;
use heki_ir::{InstKind, VarId};
use rustc_hash::{FxHashMap, FxHashSet};

/// The default factory the field specifier call `value` of a class body passes, by its fqn: a
/// lambda, or a function or a class it names, also a builtin one. `None` for a call of another
/// specifier than the one of the class `by` generates the constructor of: `dataclasses.field` of a
/// dataclass, pydantic's `Field` of another class.
pub(super) fn passed_factory(
    shape: &FnShape<'_>,
    value: VarId,
    (input, decls): (&ModuleInput<'_>, &ModuleDecls),
    by: Generated,
) -> Option<Box<str>> {
    let (specifier, kwargs) = match &shape.inst(shape.copy_root(value))?.kind {
        InstKind::Call { callee, kwargs, .. } => (decls.resolve_dotted(callee, true)?, kwargs),
        InstKind::MethodCall {
            recv,
            method,
            kwargs,
            ..
        } => (module_function(shape, *recv, method, decls)?, kwargs),
        _ => return None,
    };
    let passed =
        |(k, v): &(Option<String>, VarId)| (k.as_deref()? == "default_factory").then_some(*v);
    let factory = kwargs.iter().find_map(passed)?;
    let reads = match by {
        Generated::Dataclass { .. } => specifier == "dataclasses.field",
        Generated::Transform => PYDANTIC_FIELDS.contains(&&*specifier.replacen(".v1.", ".", 1)),
        Generated::NamedTuple => false,
    };
    let fqn = match &shape.inst(shape.copy_root(factory))?.kind {
        InstKind::MakeClosure { func_id, .. } => {
            member_fqn(&decls.module_name, &input.ir.function((*func_id)?).qualname)
        }
        _ => {
            let name = dotted_name(shape, false, factory)?;
            let builtin = || (decls.reads_builtin(&name)).then(|| member_fqn("builtins", &name));
            decls.resolve_dotted(&name, false).or_else(builtin)?
        }
    };
    reads.then(|| fqn.into())
}

/// Whether the call `value` leaves its field out of the constructor (`field(init=False)`).
pub(super) fn left_out(shape: &FnShape<'_>, value: VarId) -> bool {
    let kind = shape.inst(shape.copy_root(value)).map(|i| &i.kind);
    let Some(InstKind::Call { kwargs, .. } | InstKind::MethodCall { kwargs, .. }) = kind else {
        return false;
    };
    let init = |(name, v): &(Option<String>, VarId)| {
        name.as_deref() == Some("init") && shape.bool_const(*v) == Some(false)
    };
    kwargs.iter().any(init) && kwargs.iter().all(|(name, _)| name.is_some())
}

/// The fqn of the function `method` of the module the global `recv` (a name or an attribute
/// chain of one) an import binds names (`fields.model_field`, `pkg.fields.model_field`). Whether
/// that is a module, and the function a project one, is for the readers of the fqn to say.
pub(super) fn module_function(
    shape: &FnShape<'_>,
    recv: VarId,
    method: &str,
    decls: &ModuleDecls,
) -> Option<String> {
    let mut attrs = Vec::new();
    let mut at = recv;
    while let Some(InstKind::AttrLoad { obj, attr, .. }) =
        shape.inst(shape.copy_root(at)).map(|i| &i.kind)
    {
        attrs.push(attr.as_str());
        at = *obj;
    }
    let mut fqn = decls.fixed_import(module_read(shape, at)?)?.clone();
    for part in attrs.iter().rev().copied().chain([method]) {
        fqn.push('.');
        fqn.push_str(part);
    }
    Some(fqn)
}

impl ClassDecl {
    /// [`Self::init_fields`] of a class whose instances hold in them what the call binds.
    pub(in crate::resolver) fn bound_fields(&self) -> Option<&InitFields> {
        self.init_fields.as_deref().filter(|f| !f.open)
    }
}

impl ProjectDecls {
    /// The default factories a call of the class `class` runs, passing `positions` arguments by
    /// position and the keywords `named`: those of the fields it leaves out, of a stdlib
    /// dataclass or a pydantic model. None where the class has an `__init__` of its own, or heki
    /// does not read which parameters the generated one takes.
    pub(crate) fn factories_run(
        &self,
        class: &str,
        positions: usize,
        named: &FxHashSet<&str>,
    ) -> Vec<&str> {
        let order = self.kept_mro(class, Chase::Reexports).order;
        let base = (order.iter()).position(|c| MODEL_BASES.contains(&c.as_str()));
        let fields = match base {
            Some(base) if positions == 0 => self.model_factories(&order[..base], named),
            Some(_) => None,
            None => self.initializer_fields(&order),
        };
        let mut free = positions;
        let (passed, left): (Vec<_>, Vec<_>) =
            (fields.unwrap_or_default().into_iter()).partition(|f| {
                let by_position = !f.kw_only && free > 0;
                free -= usize::from(by_position);
                by_position || named.contains(&*f.name)
            });
        // The lambdas of a class body share one name, and so the facts of them all.
        let passed: FxHashSet<&str> = (passed.into_iter())
            .filter_map(|f| f.factory.as_deref())
            .filter(|name| name.ends_with("<lambda>"))
            .collect();
        (left.into_iter())
            .filter_map(|f| f.factory.as_deref())
            .filter(|name| !passed.contains(name))
            .collect()
    }

    /// The parameters of the initializer the stdlib `@dataclass` generates for the first class of
    /// the MRO `order`, a base's first, a field declared again in the place of the first.
    fn initializer_fields(&self, order: &[String]) -> Option<Vec<&InitField>> {
        let generated = |class: &String| {
            self.read(|k| k.note(KeyKind::ClassFact, class));
            let decl = self.class(class)?;
            Some((decl.dataclass.is_some(), decl.init_fields.as_deref()))
        };
        if !generated(order.first()?)?.0 {
            return None;
        }
        let (mut places, mut out) = (FxHashMap::default(), Vec::new());
        for class in (order.iter().rev()).filter(|c| !PLAIN_BASES.contains(&c.as_str())) {
            let (true, fields) = generated(class)? else {
                continue;
            };
            for field in &fields?.fields {
                let place = *places.entry(&*field.name).or_insert(out.len());
                match out.get_mut(place) {
                    Some(replaced) => *replaced = field,
                    None => out.push(field),
                }
            }
        }
        Some(out)
    }

    /// The fields with a default factory of the first of the model classes `order`, of which no
    /// class before binds the name. `None` with a keyword of `named` that no class binds, which
    /// may be another name of a field (`alias=`).
    fn model_factories(
        &self,
        order: &[String],
        named: &FxHashSet<&str>,
    ) -> Option<Vec<&InitField>> {
        let (mut bound, mut out) = (FxHashSet::default(), Vec::new());
        for class in order {
            self.read(|k| k.note(KeyKind::ClassFact, class));
            let decl = self.class(class)?;
            if decl.members.contains("__init__") {
                return None;
            }
            let own = (decl.init_fields.iter()).flat_map(|f| &f.fields);
            out.extend(own.filter(|f| f.factory.is_some() && !bound.contains(&*f.name)));
            bound.extend(decl.members.iter().map(String::as_str));
        }
        named.iter().all(|name| bound.contains(name)).then_some(out)
    }
}
