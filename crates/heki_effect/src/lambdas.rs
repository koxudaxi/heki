//! Lambdas as effect-boundary scopes ([`heki_env::LambdaScope`]): the module-level value whose
//! displays hold each lambda, and the type of the first parameter of the lambdas a lambda scope
//! selects. Every lambda of one function shares one key (`<module>.<locals>.<lambda>`), so a
//! lambda is told apart by its definition's span.

use crate::resolver::{ModuleDecls, ProjectDecls, TypeCtx};
use crate::types::Ty;
use heki_ast::Span;
use heki_env::LambdaScope;
use heki_ir::walk::FnShape;
use heki_ir::{BuiltinKind, DictEntry, FunctionId, InstKind, ModuleIr, VarId};
use rustc_hash::FxHashMap;

/// Where a display holds a value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// An element of a tuple display, at its position (`None` after a starred element).
    Position(Option<usize>),
    /// An element of a list or set display.
    Item,
    Key,
    Value,
}

/// A lambda of a module, with the module-level value holding it and the steps from that value to
/// the lambda through nested displays.
#[derive(Debug, Clone)]
pub struct HeldLambda {
    pub func: FunctionId,
    pub span: Span,
    pub holder: Option<(String, Vec<Step>)>,
}

impl HeldLambda {
    pub fn holder_name(&self) -> Option<&str> {
        self.holder.as_ref().map(|(name, _)| name.as_str())
    }
}

/// Every lambda of the module, in function order, with what holds it: a lambda in a tuple, list,
/// set, or dict display (nested ones included) that the module body binds to a global is held by
/// that global; the first binding holds it.
pub fn held_lambdas(ir: &ModuleIr) -> Vec<HeldLambda> {
    let module = ir.function(ir.module_fn);
    let shape = FnShape::new(module);
    let is_lambda = |id: &FunctionId| ir.function(*id).name == "<lambda>";
    // The display holding each value and the value's place in it (the first display holding
    // it), the global each value is bound to, and the value each lambda is made as.
    let mut held_in: FxHashMap<VarId, (VarId, Step)> = FxHashMap::default();
    let mut bound_to: FxHashMap<VarId, &str> = FxHashMap::default();
    let mut made_as: FxHashMap<FunctionId, VarId> = FxHashMap::default();
    let mut hold = |display: VarId, v: VarId, step| {
        held_in.entry(shape.copy_root(v)).or_insert((display, step));
    };
    for inst in module.blocks.iter().flat_map(|b| &b.insts) {
        match &inst.kind {
            InstKind::StoreGlobal { name, value } => {
                bound_to.entry(shape.copy_root(*value)).or_insert(name);
            }
            InstKind::MakeClosure {
                dst,
                func_id: Some(id),
                ..
            } if is_lambda(id) => {
                made_as.entry(*id).or_insert(*dst);
            }
            InstKind::AllocBuiltin { dst, kind, elems } => {
                let mut starred = false;
                for (i, &e) in elems.iter().enumerate() {
                    starred |= shape.f.is_starred(*dst, i);
                    let step = match kind {
                        BuiltinKind::Tuple => Step::Position((!starred).then_some(i)),
                        BuiltinKind::List | BuiltinKind::Set => Step::Item,
                        _ => break,
                    };
                    hold(*dst, e, step);
                }
            }
            InstKind::DictLiteral { dst, entries } => {
                for entry in entries {
                    if let DictEntry::KeyValue { key, value } = entry {
                        hold(*dst, *key, Step::Key);
                        hold(*dst, *value, Step::Value);
                    }
                }
            }
            _ => {}
        }
    }
    // From the lambda up through the displays holding it to the global bound to the outermost
    // one. A display is defined after its elements, so the chain has no cycle; the bound only
    // guards dead code.
    let holder = |made: VarId| {
        let (mut value, mut path) = (made, Vec::new());
        for _ in 0..=held_in.len() {
            if let Some(name) = bound_to.get(&value) {
                path.reverse();
                return Some(((*name).to_owned(), path));
            }
            let &(display, step) = held_in.get(&value)?;
            path.push(step);
            value = display;
        }
        None
    };
    (ir.functions.iter())
        .filter(|f| is_lambda(&f.id))
        .map(|f| HeldLambda {
            func: f.id,
            span: f.span,
            holder: made_as.get(&f.id).and_then(|&made| holder(made)),
        })
        .collect()
}

/// The type of the first parameter of each lambda of the module that a lambda scope of
/// `scopes` selects: the first selecting scope's `self-type`, else the parameter the annotation
/// of the holding value gives the lambda's place (`GATES: tuple[Callable[[Parser], bool], ...]`).
pub(crate) fn lambda_param_types(
    cx: &TypeCtx<'_>,
    held: &[HeldLambda],
    scopes: &[(LambdaScope, Option<String>)],
) -> FxHashMap<FunctionId, Ty> {
    let module_name = cx.module_name();
    if !scopes.iter().any(|(s, _)| s.module == module_name) {
        return FxHashMap::default();
    }
    let module_fn = cx.ir().function(cx.ir().module_fn);
    let annotation = |holder: &str| {
        (module_fn.local_annotations.iter())
            .find(|a| a.target == holder)
            .map(|a| a.annotation.as_str())
    };
    let mut out = FxHashMap::default();
    for lambda in held {
        let Some((_, self_type)) =
            (scopes.iter()).find(|(s, _)| s.selects(module_name, lambda.holder_name()))
        else {
            continue;
        };
        let text = match (self_type, &lambda.holder) {
            (Some(class), _) => Some(class.as_str()),
            (None, Some((holder, path))) => {
                annotation(holder).and_then(|a| cx.module.callable_first_param(a, path))
            }
            (None, None) => None,
        };
        if let Some(ty) = text.and_then(|t| self_type_class(cx.project, cx.module, t)) {
            out.insert(lambda.func, ty);
        }
    }
    out
}

/// The instance type `text` names in the lambda's module: a class as the module names it, or a
/// project class by its full dotted name.
pub fn self_type_class(project: &ProjectDecls, module: &ModuleDecls, text: &str) -> Option<Ty> {
    let named = (module.resolve_annotation_ty(text)).and_then(|t| project.declared_ty(&t));
    named
        .filter(|t| t.obj().is_some())
        .or_else(|| project.class_decl(text).map(|_| Ty::inst(text)))
}
