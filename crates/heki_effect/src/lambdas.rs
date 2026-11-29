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

/// The global holding a value, and the steps from it to the value.
type Holder<'m> = Option<(&'m str, Vec<Step>)>;

/// Every lambda of the module, in function order, with what holds it: a lambda in a tuple, list,
/// set, or dict display (nested ones included) that the module body binds to a global is held by
/// that global; the first binding holds it.
pub fn held_lambdas<'m>(ir: &'m ModuleIr) -> Vec<HeldLambda> {
    let module = ir.function(ir.module_fn);
    let shape = FnShape::new(module);
    let is_lambda = |id: &FunctionId| ir.function(*id).name == "<lambda>";
    // The global each value is bound to (its first binding), and the value each lambda is made
    // as.
    let mut bound_to: FxHashMap<VarId, &'m str> = FxHashMap::default();
    let mut made_as: FxHashMap<FunctionId, VarId> = FxHashMap::default();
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
            _ => {}
        }
    }
    // The value holding each value and the steps to it: the global it is bound to, else what
    // holds the first display holding it. A display follows its elements in the module body, so
    // in reverse it comes first and its own answer is known when its elements take theirs; each
    // display is visited once.
    let mut held_by: FxHashMap<VarId, Holder<'m>> = FxHashMap::default();
    let holder_of = |held_by: &FxHashMap<VarId, Holder<'m>>, v: VarId| -> Holder<'m> {
        match bound_to.get(&v) {
            Some(&name) => Some((name, Vec::new())),
            None => held_by.get(&v).cloned().flatten(),
        }
    };
    let reversed = module
        .blocks
        .iter()
        .rev()
        .flat_map(|b| b.insts.iter().rev());
    for inst in reversed {
        let mut elems: Vec<(VarId, Step)> = Vec::new();
        let display = match &inst.kind {
            InstKind::AllocBuiltin {
                dst,
                kind,
                elems: of,
            } => {
                // Only tuple, list, and set displays have elements.
                let tuple = matches!(kind, BuiltinKind::Tuple);
                let mut starred = false;
                for (i, &e) in of.iter().enumerate() {
                    starred |= shape.f.is_starred(*dst, i);
                    let step = if tuple {
                        Step::Position((!starred).then_some(i))
                    } else {
                        Step::Item
                    };
                    elems.push((e, step));
                }
                *dst
            }
            InstKind::DictLiteral { dst, entries } => {
                for entry in entries {
                    if let DictEntry::KeyValue { key, value } = entry {
                        elems.extend([(*key, Step::Key), (*value, Step::Value)]);
                    }
                }
                *dst
            }
            _ => continue,
        };
        let holder = holder_of(&held_by, display);
        // In reverse, the first display holding a value is the last to write it.
        for &(e, step) in elems.iter().rev() {
            let held = holder.clone().map(|(name, mut path)| {
                path.push(step);
                (name, path)
            });
            held_by.insert(shape.copy_root(e), held);
        }
    }
    (ir.functions.iter())
        .filter(|f| is_lambda(&f.id))
        .map(|f| HeldLambda {
            func: f.id,
            span: f.span,
            holder: (made_as.get(&f.id))
                .and_then(|&made| holder_of(&held_by, made))
                .map(|(name, path)| (name.to_owned(), path)),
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
