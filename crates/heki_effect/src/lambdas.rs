//! Lambdas as effect-boundary scopes ([`heki_env::LambdaScope`]): the module-level value whose
//! displays hold each lambda, and the type of the first parameter of the lambdas a lambda scope
//! selects. Every lambda of one function shares one key (`<module>.<locals>.<lambda>`), so a
//! lambda is told apart by its definition's span.

use crate::resolver::{ModuleDecls, ProjectDecls, TypeCtx};
use crate::types::Elem;
use crate::types::Ty;
use heki_ast::Span;
use heki_env::LambdaScope;
use heki_ir::walk::FnShape;
use heki_ir::{BuiltinKind, DictEntry, FunctionId, InstKind, IrFunction, ModuleIr, VarId};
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

/// The types the context of the lambda `f` gives its parameters, by position: the class of the
/// value each default holds where no use of the lambda in its creator passes another
/// ([`supplied_arguments`]), and, for a lambda passed to a builtin that calls it with the items
/// of an iterable it gets (`sorted`, `min`, `max` and `list.sort` by `key`, `map`, `filter`), or to
/// a function of the module whose parameter is annotated `Callable[[T], ...]`, the class of the
/// item or `T`.
pub(crate) fn context_params(
    cx: &TypeCtx<'_>,
    f: &IrFunction,
    (creator, made, captured): &(FunctionId, VarId, Vec<VarId>),
    types: &crate::infer::Inferred,
) -> Vec<(usize, Ty)> {
    let creator = cx.ir().function(*creator);
    let mut copies = rustc_hash::FxHashSet::default();
    copies.insert(*made);
    for inst in creator.blocks.iter().flat_map(|b| &b.insts) {
        if let InstKind::Copy { dst, src } = &inst.kind
            && copies.contains(src)
        {
            copies.insert(*dst);
        }
    }
    let items = |v: VarId| match types.ty(v)? {
        Ty::Inst(o) => match o.args.item() {
            Elem::Of(t) => Some(t),
            _ => None,
        },
        _ => None,
    };
    let is_lambda = |v: VarId| copies.contains(&v);
    let mut out: Vec<(usize, Ty)> = Vec::new();
    let mut contexts: Vec<(usize, Ty)> = Vec::new();
    for inst in creator.blocks.iter().flat_map(|b| &b.insts) {
        match &inst.kind {
            InstKind::Call {
                callee_var: Some(callee),
                args,
                kwargs,
                star_from: None,
                ..
            } => {
                let Some(Ty::Ref(fqn)) = types.ty(*callee) else {
                    continue;
                };
                let keyed = kwargs
                    .iter()
                    .any(|(k, v)| k.as_deref() == Some("key") && is_lambda(*v));
                match fqn.as_str() {
                    "builtins.sorted" | "builtins.min" | "builtins.max"
                        if keyed && args.len() == 1 =>
                    {
                        out.extend(items(args[0]).map(|t| (0, t)));
                    }
                    "builtins.filter" if args.len() == 2 && is_lambda(args[0]) => {
                        out.extend(items(args[1]).map(|t| (0, t)));
                    }
                    "builtins.map" if args.len() >= 2 && is_lambda(args[0]) => {
                        let rest = args[1..].iter().enumerate();
                        out.extend(rest.filter_map(|(i, a)| Some((i, items(*a)?))));
                    }
                    _ => {
                        let at = args.iter().position(|a| is_lambda(*a));
                        let by_name = kwargs.iter().find(|(_, v)| is_lambda(*v));
                        out.extend(callable_param(
                            cx,
                            fqn,
                            at,
                            by_name.and_then(|(k, _)| k.as_deref()),
                        ));
                    }
                }
            }
            InstKind::MethodCall {
                recv,
                method,
                kwargs,
                ..
            } if method == "sort"
                && kwargs
                    .iter()
                    .any(|(k, v)| k.as_deref() == Some("key") && is_lambda(*v)) =>
            {
                out.extend(items(*recv).map(|t| (0, t)));
            }
            _ => {}
        }
        contexts.append(&mut out);
    }
    // A lambda used by several callbacks keeps a parameter's class only where they agree.
    for (i, t) in &contexts {
        let agree = contexts.iter().filter(|(j, _)| j == i).all(|(_, u)| u == t);
        if agree && !out.iter().any(|(j, _)| j == i) {
            out.push((*i, t.clone()));
        }
    }
    // Only a declared parameter takes a class: a `*values` collects, and extra items go to it.
    out.retain(|(i, _)| {
        (f.params.get(*i)).is_some_and(|p| !p.is_vararg && !p.is_kwarg && !p.kw_only)
    });
    let supplied = supplied_arguments(creator, &copies, types);
    let defaulted: Vec<usize> = (f.params.iter().enumerate())
        .filter(|(i, p)| {
            p.has_default && *i >= supplied.positional && !supplied.keywords.contains(&p.name)
        })
        .map(|(i, _)| i)
        .collect();
    // The values a lambda captures for its defaults come last, in order.
    for (i, v) in defaulted.iter().rev().zip(captured.iter().rev()) {
        if let Some(t) = types.ty(*v)
            && !out.iter().any(|(j, _)| j == i)
        {
            out.push((*i, t.clone()));
        }
    }
    out
}

/// What the uses of a lambda in its creator pass it: a parameter keeps its default's class only
/// when no use may bind it to another value.
struct Supplied {
    /// The number of leading parameters some use binds by position (`usize::MAX`: any).
    positional: usize,
    keywords: Vec<String>,
}

/// The arguments the lambda (and its copies) gets in `creator`. A call of the lambda supplies
/// what it passes; `sorted`, `min`, `max` and `list.sort` by `key`, and `filter` pass one
/// item, `map` one per iterable; every other use (stored, returned, joined, passed to another
/// function, called with `*` or `**`) may pass anything.
fn supplied_arguments(
    creator: &IrFunction,
    copies: &rustc_hash::FxHashSet<VarId>,
    types: &crate::infer::Inferred,
) -> Supplied {
    let is_lambda = |v: &VarId| copies.contains(v);
    let mut supplied = Supplied {
        positional: 0,
        keywords: Vec::new(),
    };
    for block in &creator.blocks {
        let held = match &block.terminator {
            heki_ir::Terminator::Return(Some(v)) | heki_ir::Terminator::Raise(Some(v)) => {
                is_lambda(v)
            }
            heki_ir::Terminator::Branch { cond, .. } => is_lambda(cond),
            _ => false,
        } || block
            .phis
            .iter()
            .any(|p| p.incoming.iter().any(|(_, v)| is_lambda(v)));
        if held {
            supplied.positional = usize::MAX;
        }
        for inst in &block.insts {
            if matches!(&inst.kind, InstKind::Copy { src, .. } if is_lambda(src))
                || !inst.kind.operands().iter().any(is_lambda)
            {
                continue;
            }
            match &inst.kind {
                InstKind::Call {
                    callee_var: Some(callee),
                    args,
                    kwargs,
                    star_from: None,
                    ..
                } if is_lambda(callee)
                    && !args.iter().any(is_lambda)
                    && !kwargs.iter().any(|(_, v)| is_lambda(v)) =>
                {
                    supplied.positional = supplied.positional.max(args.len());
                    for (name, _) in kwargs {
                        match name {
                            Some(name) => supplied.keywords.push(name.clone()),
                            None => supplied.positional = usize::MAX,
                        }
                    }
                }
                InstKind::Call {
                    callee_var: Some(callee),
                    args,
                    kwargs,
                    star_from: None,
                    ..
                } => {
                    let by_key = |only: &[VarId]| {
                        !only.iter().any(is_lambda)
                            && kwargs.iter().filter(|(_, v)| is_lambda(v)).count() == 1
                            && kwargs
                                .iter()
                                .any(|(k, v)| k.as_deref() == Some("key") && is_lambda(v))
                    };
                    let by_first = |args: &[VarId]| {
                        is_lambda(&args[0])
                            && !args[1..].iter().any(is_lambda)
                            && !kwargs.iter().any(|(_, v)| is_lambda(v))
                    };
                    let items = match types.ty(*callee) {
                        Some(Ty::Ref(fqn)) => match fqn.as_str() {
                            "builtins.sorted" | "builtins.min" | "builtins.max" if by_key(args) => {
                                1
                            }
                            "builtins.filter" if args.len() == 2 && by_first(args) => 1,
                            "builtins.map" if args.len() >= 2 && by_first(args) => args.len() - 1,
                            _ => usize::MAX,
                        },
                        _ => usize::MAX,
                    };
                    supplied.positional = supplied.positional.max(items);
                }
                InstKind::MethodCall {
                    method,
                    args,
                    kwargs,
                    star_from: None,
                    ..
                } if method == "sort"
                    && !args.iter().any(is_lambda)
                    && kwargs
                        .iter()
                        .all(|(k, v)| !is_lambda(v) || k.as_deref() == Some("key")) =>
                {
                    supplied.positional = supplied.positional.max(1);
                }
                _ => supplied.positional = usize::MAX,
            }
        }
    }
    supplied
}

/// The type the first parameter of a lambda has where it is passed to the function `fqn` of
/// the module, at position `at` or by keyword `name`, whose parameter is annotated
/// `Callable[[T], ...]`.
fn callable_param(
    cx: &TypeCtx<'_>,
    fqn: &str,
    at: Option<usize>,
    name: Option<&str>,
) -> Option<(usize, Ty)> {
    let local = fqn.strip_prefix(cx.module_name())?.strip_prefix('.')?;
    let callee = cx
        .ir()
        .functions
        .iter()
        .find(|g| g.owner_class.is_none() && crate::resolver::func_qualname(g) == local)?;
    let param = match (at, name) {
        (Some(i), _) => callee.params.get(i)?,
        (None, Some(n)) => callee.params.iter().find(|p| p.name == n)?,
        (None, None) => return None,
    };
    let text = cx
        .module
        .callable_first_param(param.annotation.as_deref()?, &[])?;
    Some((0, self_type_class(cx.project, cx.module, text)?))
}
