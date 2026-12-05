//! Lambdas as effect-boundary scopes ([`heki_env::LambdaScope`]): the module-level value whose
//! displays hold each lambda, the parameter of a callable each is passed to, and the types of the
//! parameters of the lambdas a lambda scope selects. Every lambda of one function shares
//! one key (`<module>.<locals>.<lambda>`), so a lambda is told apart by its definition's span.

use crate::resolver::{ArgSlot, ModuleDecls, ProjectDecls, TypeCtx};
use crate::types::Elem;
use crate::types::Ty;
use heki_ast::Span;
use heki_env::{CallConstants, LambdaScope, PassedTo};
use heki_ir::walk::FnShape;
use heki_ir::{BuiltinKind, DictEntry, FunctionId, InstKind, IrFunction, VarId};
use rustc_hash::FxHashMap;
use std::rc::Rc;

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
/// the lambda through nested displays, and the parameter it is passed to ([`passed_arguments`]).
#[derive(Debug, Clone)]
pub struct HeldLambda {
    pub func: FunctionId,
    pub span: Span,
    pub holder: Option<(String, Vec<Step>)>,
    /// The callee's fqn, the parameter's name, and the string constants of the call, for each
    /// call passing the lambda to a parameter.
    pub passed: Vec<(String, String, Rc<CallConstants>)>,
}

impl HeldLambda {
    pub fn holder_name(&self) -> Option<&str> {
        self.holder.as_ref().map(|(name, _)| name.as_str())
    }

    /// Whether the lambda scope `scope` selects the lambda, of the module `module_name`, which
    /// `module` declares.
    pub fn selected_by(
        &self,
        scope: &LambdaScope,
        project: &ProjectDecls,
        (module_name, module): (&str, Option<&ModuleDecls>),
    ) -> bool {
        if scope.module != module_name {
            return false;
        }
        match &scope.passed_to {
            Some(to) => {
                let callable = scope_callable(project, module, to);
                (self.passed.iter()).any(|(callee, param, constants)| {
                    *param == to.param && *callee == callable && to.keeps(constants)
                })
            }
            None => scope.holder.is_none() || scope.holder.as_deref() == self.holder_name(),
        }
    }
}

/// The fqn of the callable `to` names, as `module` names it or by its full dotted name.
pub fn scope_callable(
    project: &ProjectDecls,
    module: Option<&ModuleDecls>,
    to: &PassedTo,
) -> String {
    let named = module.and_then(|m| m.resolve_dotted(&to.callable, true));
    project.canonical(named.as_deref().unwrap_or(&to.callable))
}

/// The entry [`crate::FileSummary::lambda_parameters`] keeps for a lambda passed to `param` of
/// `callee`.
pub fn passed_entry(callee: &str, param: &str) -> String {
    format!("{callee}({param})")
}

/// The global holding a value, and the steps from it to the value.
type Holder<'m> = Option<(&'m str, Vec<Step>)>;

/// Every lambda of the module `cx` types, in function order, with what holds it: a lambda in a
/// tuple, list, set, or dict display (nested ones included) that the module body binds to a
/// global is held by that global; the first binding holds it. Each comes with the parameters it
/// is passed to ([`passed_arguments`]).
pub fn held_lambdas<'m>(cx: &TypeCtx<'m>) -> Vec<HeldLambda> {
    let ir = cx.ir();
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
    let mut passed: FxHashMap<FunctionId, Vec<(String, String, Rc<CallConstants>)>> =
        FxHashMap::default();
    let passed_lambdas = (passed_arguments(cx, false).into_iter()).filter_map(|argument| {
        let entry = (argument.callee, argument.param, argument.constants);
        Some((argument.lambda?, entry))
    });
    for (lambda, entry) in passed_lambdas {
        let found = passed.entry(lambda).or_default();
        if !found.contains(&entry) {
            found.push(entry);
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
            passed: passed.remove(&f.id).unwrap_or_default(),
        })
        .collect()
}

/// An argument a call of the module passes to a parameter of a callable ([`passed_arguments`]).
#[derive(Debug, Clone)]
pub struct PassedArgument {
    /// The function making the call.
    pub caller: FunctionId,
    /// The callee's fqn and the parameter's name ([`passed_entry`]).
    pub callee: String,
    pub param: String,
    pub value: VarId,
    /// The lambda the value is, through copies.
    pub lambda: Option<FunctionId>,
    /// The string constants the call passes, shared by every argument of the call.
    pub constants: Rc<CallConstants>,
}

/// The arguments the calls of the module `cx` types pass, with the callee's fqn, the parameter
/// each binds, and the string constants of the call; with `every` unset, only the lambdas, made
/// in the function making the call (or a copy of one). A call counts when it names the callee by a module-level name or an attribute of one
/// (`PassSpec(...)`, `specs.PassSpec(...)`), or by a subscript of a class naming it
/// ([`subscripted_class`]); an argument counts by keyword, or at a position the callee's
/// signature binds ([`ProjectDecls::callable_parameter`]). A keyword binding no parameter heki
/// knows names itself (a callable outside the project, `**kwargs`).
pub fn passed_arguments(cx: &TypeCtx<'_>, every: bool) -> Vec<PassedArgument> {
    let (ir, project, module) = (cx.ir(), cx.project, cx.module);
    let mut out = Vec::new();
    for f in &ir.functions {
        let insts = || f.blocks.iter().flat_map(|b| &b.insts);
        let mut made: FxHashMap<VarId, FunctionId> = FxHashMap::default();
        for inst in insts() {
            match &inst.kind {
                InstKind::MakeClosure {
                    dst,
                    func_id: Some(id),
                    ..
                } if ir.function(*id).name == "<lambda>" => {
                    made.insert(*dst, *id);
                }
                InstKind::Copy { dst, src } => {
                    if let Some(&lambda) = made.get(src) {
                        made.insert(*dst, lambda);
                    }
                }
                _ => {}
            }
        }
        if made.is_empty() && !every {
            continue;
        }
        let shape = FnShape::new(f);
        let module_body = f.id == ir.module_fn;
        for inst in insts() {
            let (callee, method, args, kwargs, star_from) = match &inst.kind {
                InstKind::Call {
                    callee_var: Some(callee),
                    args,
                    kwargs,
                    star_from,
                    ..
                } => (*callee, None, args, kwargs, star_from),
                InstKind::MethodCall {
                    recv,
                    method,
                    args,
                    kwargs,
                    star_from,
                    ..
                } => (*recv, Some(method), args, kwargs, star_from),
                _ => continue,
            };
            let slots = (args.iter().enumerate())
                .filter(|(i, _)| star_from.is_none_or(|s| *i < usize::from(s)))
                .map(|(i, v)| (ArgSlot::Position(i), *v))
                .chain(
                    (kwargs.iter())
                        .filter_map(|(k, v)| Some((ArgSlot::Keyword(k.as_deref()?), *v))),
                );
            let counted = |v: &VarId| every || made.contains_key(v);
            let mut values = slots.clone().filter(|(_, v)| counted(v)).peekable();
            if values.peek().is_none() {
                continue;
            }
            let subscripted = method
                .is_none()
                .then(|| subscripted_class(&shape, module_body, callee, (project, module)));
            let named = || {
                let name = dotted_name(&shape, module_body, callee)?;
                let name = match method {
                    Some(method) => format!("{name}.{method}"),
                    None => name,
                };
                Some(project.canonical(&module.resolve_dotted(&name, true)?))
            };
            let Some(callee) = subscripted.flatten().or_else(named) else {
                continue;
            };
            let parameter = |slot: ArgSlot<'_>| {
                let keyword = match slot {
                    ArgSlot::Keyword(name) => Some(name.to_owned()),
                    ArgSlot::Position(_) => None,
                };
                let bound = project.callable_parameter(&callee, slot);
                bound.map(|(name, _)| name).or(keyword)
            };
            let def = |v: VarId| shape.inst(v);
            let constants: Rc<CallConstants> = Rc::new(
                (slots.clone())
                    .filter_map(|(slot, v)| {
                        let text = cx.str_constant_with(v, &def, &FxHashMap::default())?;
                        Some((parameter(slot)?, text))
                    })
                    .collect(),
            );
            for (slot, value) in values {
                let Some(param) = parameter(slot) else {
                    continue;
                };
                out.push(PassedArgument {
                    caller: f.id,
                    callee: callee.clone(),
                    param,
                    value,
                    lambda: made.get(&value).copied(),
                    constants: Rc::clone(&constants),
                });
            }
        }
    }
    out
}

/// The project class a call through a subscript of it constructs (`PassSpec[Parser, State](...)`
/// constructs `PassSpec`): a class's subscript is its generic alias, while a subscript of
/// anything else (`HANDLERS[kind](...)`) calls an item of it.
///
/// Python looks a class's subscript up on its metaclass first, then as `__class_getitem__`;
/// either may return another class, so the alias is taken only when neither is code of the
/// project (`Generic`'s `__class_getitem__` keeps the class).
fn subscripted_class(
    shape: &FnShape<'_>,
    module_body: bool,
    v: VarId,
    (project, module): (&ProjectDecls, &ModuleDecls),
) -> Option<String> {
    let Some(InstKind::SubscriptLoad {
        obj,
        is_slice: false,
        ..
    }) = shape.inst(shape.copy_root(v)).map(|i| &i.kind)
    else {
        return None;
    };
    let name = module.resolve_dotted(&dotted_name(shape, module_body, *obj)?, true)?;
    let class = project.canonical(&name);
    let alias = project.class_decl(&class).is_some()
        && project.method_not_overridden(&class, "__class_getitem__", false);
    alias.then_some(class)
}

/// The most names a callee is read through (`pkg.sub.module.Class`): a longer chain of
/// attributes is no name a module declares, and reading it for each call would cost the chain's
/// length per call.
const MAX_CALLEE_NAMES: usize = 16;

/// The dotted name the value `v` of the function `shape` reads: a name it loads as a global (or
/// as a name of a class body), a variable of the module body, whose variables are its globals,
/// and attributes of one, at most [`MAX_CALLEE_NAMES`] of them.
pub(crate) fn dotted_name(shape: &FnShape<'_>, module_body: bool, v: VarId) -> Option<String> {
    let mut attrs: Vec<&str> = Vec::new();
    let mut v = v;
    loop {
        if attrs.len() >= MAX_CALLEE_NAMES {
            return None;
        }
        let root = shape.copy_root(v);
        match shape.inst(root).map(|i| &i.kind) {
            Some(InstKind::LoadGlobal { name, .. } | InstKind::LoadName { name, .. }) => {
                attrs.push(name);
                break;
            }
            Some(InstKind::AttrLoad { obj, attr, .. }) => {
                attrs.push(attr);
                v = *obj;
            }
            _ if module_body => {
                attrs.push(shape.f.var_name(v).or_else(|| shape.f.var_name(root))?);
                break;
            }
            _ => return None,
        }
    }
    attrs.reverse();
    Some(attrs.join("."))
}

/// The types of the parameters of each lambda of the module that a lambda scope of `scopes`
/// selects, by position: the first selecting scope's classes ([`parameter_type`]), and for the
/// first parameter that they leave as it is, the parameter the annotation of the holding value
/// gives the lambda's place (`GATES: tuple[Callable[[Parser], bool], ...]`), read as an
/// annotation ([`named_class`]): its `[` subscripts a type, where an entry's starts a glob.
/// Each type says whether heki guessed its classes (an entry's) or an annotation states them.
pub(crate) fn lambda_param_types(
    cx: &TypeCtx<'_>,
    held: &[HeldLambda],
    scopes: &[(LambdaScope, Vec<String>)],
) -> FxHashMap<(FunctionId, usize), (Ty, bool)> {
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
        let Some((scope, classes)) = (scopes.iter())
            .find(|(s, _)| lambda.selected_by(s, cx.project, (module_name, Some(cx.module))))
        else {
            continue;
        };
        for (i, entry) in classes.iter().enumerate() {
            if let Some(ty) = parameter_type(cx.project, cx.module, entry) {
                out.insert((lambda.func, i), (ty, true));
            }
        }
        if out.contains_key(&(lambda.func, 0)) || scope.passed_to.is_some() {
            continue;
        }
        let held_type = (lambda.holder.as_ref())
            .and_then(|(holder, path)| cx.module.callable_params(annotation(holder)?, path))
            .and_then(|params| params.first().copied())
            .and_then(|t| named_class(cx.project, cx.module, t));
        if let Some(ty) = held_type {
            out.insert((lambda.func, 0), (ty, false));
        }
    }
    out
}

/// Whether an entry of `lambda-parameters` leaves its position as it is.
pub fn leaves_parameter(entry: &str) -> bool {
    matches!(entry, "" | "_")
}

/// The type the entry `text` gives a lambda's parameter in the lambda's module: an instance of
/// one of [`parameter_classes`], as an annotation of their union declares it (none past the
/// classes such a union holds).
pub fn parameter_type(project: &ProjectDecls, module: &ModuleDecls, text: &str) -> Option<Ty> {
    let classes = parameter_classes(project, module, text);
    Ty::of_declared(classes.into_iter().filter_map(|t| t.obj().cloned()))
}

/// The instance types the entry `text` names in the lambda's module: a class as the module names
/// it, or a project class by its full dotted name, or for `MODULE.GLOB` (a glob from the first
/// name with a glob character on) every class `MODULE` declares whose name the glob matches.
/// The module is read whole, so a class it starts or stops declaring re-checks the lambdas
/// typed by it. None for an entry leaving its position as it is ([`leaves_parameter`]).
pub fn parameter_classes(project: &ProjectDecls, module: &ModuleDecls, text: &str) -> Vec<Ty> {
    if leaves_parameter(text) {
        return Vec::new();
    }
    let names: Vec<&str> = text.split('.').collect();
    let Some(glob_at) = names.iter().position(|n| n.contains(['*', '?', '[', '{'])) else {
        return named_class(project, module, text).into_iter().collect();
    };
    let (module_name, pattern) = (names[..glob_at].join("."), names[glob_at..].join("."));
    let (Some(declaring), Ok(glob)) = (
        project.module(&module_name),
        heki_env::glob::AnyGlob::new(&pattern),
    ) else {
        return Vec::new();
    };
    (declaring.classes.keys())
        .filter(|name| glob.is_match(name))
        .map(|name| Ty::inst(format!("{module_name}.{name}")))
        .collect()
}

/// The instance type `text` declares in `module`: an annotation as the module reads it
/// (`Parser`, `list[Parser]`), or a project class by its full dotted name.
fn named_class(project: &ProjectDecls, module: &ModuleDecls, text: &str) -> Option<Ty> {
    let named = (module.resolve_annotation_ty(text)).and_then(|t| declared_class(project, &t));
    named.or_else(|| project.class_decl(text).map(|_| Ty::inst(text)))
}

/// The instance type the annotation type `ty` declares, when it is one.
fn declared_class(project: &ProjectDecls, ty: &Ty) -> Option<Ty> {
    project.declared_ty(ty).filter(|t| t.obj().is_some())
}

/// The types the context of the lambda `f` gives its parameters, by position: the class of the
/// value each default holds where no use of the lambda in its creator passes another
/// ([`Supplied`]), and, for a lambda passed to a builtin that calls it with the items of an
/// iterable it gets (`sorted`, `min`, `max` and `list.sort` by `key`, `map`, `filter`), or to a
/// parameter of a project callable annotated `Callable[[A, B], R]`
/// ([`ProjectDecls::callable_parameter`]), the class of the item or of `A` and `B` by position.
pub(crate) fn context_params(
    f: &IrFunction,
    (_, made, captured): &(FunctionId, VarId, Vec<VarId>),
    uses: &LambdaUses,
    types: &crate::infer::Inferred,
) -> Vec<(usize, Ty)> {
    let unused = Uses::default();
    let uses = uses.0.get(made).unwrap_or(&unused);
    let mut out = uses.contexts.clone();
    // Only a declared parameter takes a class: a `*values` collects, and extra items go to it.
    out.retain(|(i, _)| {
        (f.params.get(*i)).is_some_and(|p| !p.is_vararg && !p.is_kwarg && !p.kw_only)
    });
    let supplied = &uses.supplied;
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

/// What the uses of each lambda a function makes give it, by the variable it is made in. One
/// pass over the function finds the uses of all its lambdas: each value is traced to the lambda
/// it copies, so a function making many lambdas is not walked once per lambda.
#[derive(Default)]
pub(crate) struct LambdaUses(FxHashMap<VarId, Uses>);

#[derive(Default)]
struct Uses {
    /// The class the callbacks taking the lambda give a parameter, by position, kept only where
    /// every such use agrees.
    contexts: Vec<(usize, Ty)>,
    supplied: Supplied,
}

/// What the uses of a lambda in its creator pass it: a parameter keeps its default's class only
/// when no use may bind it to another value.
#[derive(Default)]
struct Supplied {
    /// The number of leading parameters some use binds by position (`usize::MAX`: any).
    positional: usize,
    keywords: Vec<String>,
}

/// The uses of the lambdas `creator` makes, with `types` its variables' types.
pub(crate) fn lambda_uses(
    cx: &TypeCtx<'_>,
    creator: &IrFunction,
    types: &crate::infer::Inferred,
) -> LambdaUses {
    let insts = || creator.blocks.iter().flat_map(|b| &b.insts);
    let mut made: FxHashMap<VarId, VarId> = FxHashMap::default();
    for inst in insts() {
        match &inst.kind {
            InstKind::MakeClosure {
                dst,
                func_id: Some(id),
                ..
            } if cx.ir().function(*id).name == "<lambda>" => {
                made.insert(*dst, *dst);
            }
            InstKind::Copy { dst, src } => {
                if let Some(&lambda) = made.get(src) {
                    made.insert(*dst, lambda);
                }
            }
            _ => {}
        }
    }
    let mut uses: FxHashMap<VarId, Uses> = FxHashMap::default();
    // What each use of a lambda gives its parameters, one list per use.
    let mut callbacks: FxHashMap<VarId, Vec<Vec<(usize, Ty)>>> = FxHashMap::default();
    for block in &creator.blocks {
        let held = match &block.terminator {
            heki_ir::Terminator::Return(Some(v))
            | heki_ir::Terminator::Raise(Some(v))
            | heki_ir::Terminator::Branch { cond: v, .. } => Some(v),
            _ => None,
        };
        let incoming = (block.phis.iter()).flat_map(|p| p.incoming.iter().map(|(_, v)| v));
        for lambda in held.into_iter().chain(incoming).filter_map(|v| made.get(v)) {
            uses.entry(*lambda).or_default().supplied.positional = usize::MAX;
            callbacks.entry(*lambda).or_default().push(Vec::new());
        }
        for inst in &block.insts {
            let mut lambdas: Vec<VarId> = (inst.kind.operands().iter())
                .filter_map(|v| made.get(v).copied())
                .collect();
            lambdas.sort_unstable();
            lambdas.dedup();
            if matches!(inst.kind, InstKind::Copy { .. }) {
                continue;
            }
            for lambda in lambdas {
                let is_lambda = |v: &VarId| made.get(v) == Some(&lambda);
                let found = callbacks.entry(lambda).or_default();
                found.push(callback_contexts(cx, &inst.kind, &is_lambda, types));
                let supplied = &mut uses.entry(lambda).or_default().supplied;
                supply(supplied, &inst.kind, &is_lambda, types);
            }
        }
    }
    for (lambda, found) in callbacks {
        uses.entry(lambda).or_default().contexts = agreed(found);
    }
    LambdaUses(uses)
}

/// The classes the uses in `found` give a lambda's parameters, one list per use: a position
/// keeps its class only where every use gives it that class, so a lambda also called directly,
/// returned, stored, or passed where nothing types it keeps none.
fn agreed(found: Vec<Vec<(usize, Ty)>>) -> Vec<(usize, Ty)> {
    let mut uses = found.into_iter();
    let mut kept = uses.next().unwrap_or_default();
    for given in uses {
        kept.retain(|(i, t)| given.iter().any(|(j, u)| j == i && u == t));
    }
    kept
}

/// The classes the call `kind` gives the parameters of the lambda it takes as a callback.
fn callback_contexts(
    cx: &TypeCtx<'_>,
    kind: &InstKind,
    is_lambda: &dyn Fn(&VarId) -> bool,
    types: &crate::infer::Inferred,
) -> Vec<(usize, Ty)> {
    let items = |v: VarId| match types.ty(v)? {
        Ty::Inst(o) => match o.args.item() {
            Elem::Of(t) => Some(t),
            _ => None,
        },
        _ => None,
    };
    let keyed = |kwargs: &[(Option<String>, VarId)]| {
        (kwargs.iter()).any(|(k, v)| k.as_deref() == Some("key") && is_lambda(v))
    };
    match kind {
        InstKind::Call {
            callee_var: Some(callee),
            args,
            kwargs,
            star_from: None,
            ..
        } => {
            let Some(Ty::Ref(fqn)) = types.ty(*callee) else {
                return Vec::new();
            };
            match fqn.as_str() {
                "builtins.sorted" | "builtins.min" | "builtins.max"
                    if keyed(kwargs) && args.len() == 1 =>
                {
                    items(args[0]).map(|t| (0, t)).into_iter().collect()
                }
                "builtins.filter" if args.len() == 2 && is_lambda(&args[0]) => {
                    items(args[1]).map(|t| (0, t)).into_iter().collect()
                }
                "builtins.map" if args.len() >= 2 && is_lambda(&args[0]) => {
                    let rest = args[1..].iter().enumerate();
                    rest.filter_map(|(i, a)| Some((i, items(*a)?))).collect()
                }
                _ => passed_contexts(cx, fqn, (args, kwargs), is_lambda),
            }
        }
        InstKind::MethodCall {
            recv,
            method,
            kwargs,
            ..
        } if method == "sort" && keyed(kwargs) => {
            items(*recv).map(|t| (0, t)).into_iter().collect()
        }
        // A callable of a module named through the module (`specs.PassSpec(...)`).
        InstKind::MethodCall {
            recv,
            method,
            args,
            kwargs,
            star_from: None,
            ..
        } => {
            let Some(Ty::Ref(module)) = types.ty(*recv) else {
                return Vec::new();
            };
            if cx.project.module(module).is_none() {
                return Vec::new();
            }
            passed_contexts(cx, &format!("{module}.{method}"), (args, kwargs), is_lambda)
        }
        _ => Vec::new(),
    }
}

/// What the instruction `kind`, which uses the lambda, passes it. A call of the lambda supplies
/// what it passes; `sorted`, `min`, `max` and `list.sort` by `key`, and `filter` pass one item,
/// `map` one per iterable; every other use (stored, returned, joined, passed to another
/// function, called with `*` or `**`) may pass anything.
fn supply(
    supplied: &mut Supplied,
    kind: &InstKind,
    is_lambda: &dyn Fn(&VarId) -> bool,
    types: &crate::infer::Inferred,
) {
    match kind {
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
                    "builtins.sorted" | "builtins.min" | "builtins.max" if by_key(args) => 1,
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

/// The types the parameters of a lambda have where a call of the project callable `fqn` passes
/// it as an argument of `args` or `kwargs`, where every occurrence of the lambda in the call
/// must give a parameter the same class (`register(cb, cb)`).
fn passed_contexts(
    cx: &TypeCtx<'_>,
    fqn: &str,
    (args, kwargs): (&[VarId], &[(Option<String>, VarId)]),
    is_lambda: &dyn Fn(&VarId) -> bool,
) -> Vec<(usize, Ty)> {
    let by_position = (args.iter().enumerate())
        .filter(|(_, v)| is_lambda(v))
        .map(|(i, _)| Some(ArgSlot::Position(i)));
    // A lambda unpacked with `**` binds no parameter heki knows.
    let by_keyword = (kwargs.iter())
        .filter(|(_, v)| is_lambda(v))
        .map(|(k, _)| k.as_deref().map(ArgSlot::Keyword));
    agreed(
        (by_position.chain(by_keyword))
            .map(|slot| slot.map_or_else(Vec::new, |slot| callable_param(cx, fqn, slot)))
            .collect(),
    )
}

/// The types the parameters of a lambda have where it is passed to the project callable `fqn`
/// at `slot`, whose parameter is annotated `Callable[[A, B], R]`.
fn callable_param(cx: &TypeCtx<'_>, fqn: &str, slot: ArgSlot<'_>) -> Vec<(usize, Ty)> {
    let Some((_, classes)) = cx.project.callable_parameter(fqn, slot) else {
        return Vec::new();
    };
    (classes.iter().enumerate())
        .filter_map(|(i, t)| Some((i, declared_class(cx.project, t.as_ref()?)?)))
        .collect()
}
