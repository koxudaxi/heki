//! Lambdas as effect-boundary scopes ([`heki_env::LambdaScope`]): the module-level value whose
//! displays hold each lambda, and the type of the first parameter of the lambdas a lambda scope
//! selects. Every lambda of one function shares one key (`<module>.<locals>.<lambda>`), so a
//! lambda is told apart by its definition's span.

use crate::resolver::{ModuleDecls, ProjectDecls, TypeCtx};
use crate::types::Ty;
use heki_ast::Span;
use heki_env::LambdaScope;
use heki_ir::walk::FnShape;
use heki_ir::{BuiltinKind, DictEntry, FunctionId, InstKind, ModuleIr};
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
/// that global.
pub fn held_lambdas(ir: &ModuleIr) -> Vec<HeldLambda> {
    let module = ir.function(ir.module_fn);
    let shape = FnShape::new(module);
    let mut holders: FxHashMap<FunctionId, (String, Vec<Step>)> = FxHashMap::default();
    for inst in module.blocks.iter().flat_map(|b| &b.insts) {
        if let InstKind::StoreGlobal { name, value } = &inst.kind {
            note_held(ir, &shape, *value, (name, &mut Vec::new()), &mut holders);
        }
    }
    (ir.functions.iter())
        .filter(|f| f.name == "<lambda>")
        .map(|f| HeldLambda {
            func: f.id,
            span: f.span,
            holder: holders.remove(&f.id),
        })
        .collect()
}

/// The lambdas the display defining `value` holds, through the displays nested in it; the
/// first binding of a lambda holds it. The walk follows the display's nesting in the source.
fn note_held(
    ir: &ModuleIr,
    shape: &FnShape<'_>,
    value: heki_ir::VarId,
    (name, path): (&str, &mut Vec<Step>),
    holders: &mut FxHashMap<FunctionId, (String, Vec<Step>)>,
) {
    let Some(def) = shape.inst(shape.copy_root(value)) else {
        return;
    };
    let mut nested = |v, step, holders: &mut FxHashMap<_, _>| {
        path.push(step);
        note_held(ir, shape, v, (name, &mut *path), holders);
        path.pop();
    };
    match &def.kind {
        InstKind::MakeClosure {
            func_id: Some(id), ..
        } if ir.function(*id).name == "<lambda>" => {
            holders
                .entry(*id)
                .or_insert_with(|| (name.to_owned(), path.clone()));
        }
        InstKind::AllocBuiltin { dst, kind, elems } => {
            let mut starred = false;
            for (i, &e) in elems.iter().enumerate() {
                starred |= shape.f.is_starred(*dst, i);
                let step = match kind {
                    BuiltinKind::Tuple => Step::Position((!starred).then_some(i)),
                    BuiltinKind::List | BuiltinKind::Set => Step::Item,
                    _ => return,
                };
                nested(e, step, holders);
            }
        }
        InstKind::DictLiteral { entries, .. } => {
            for entry in entries {
                if let DictEntry::KeyValue { key, value } = entry {
                    nested(*key, Step::Key, holders);
                    nested(*value, Step::Value, holders);
                }
            }
        }
        _ => {}
    }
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
