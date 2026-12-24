//! Functions and lambdas passed to a parameter of a callable, which the passed-to tables of
//! effect boundaries select ([`heki_env::PassedTo`]): the parameters each lambda of a module is
//! passed to, and the types of the parameters of the lambdas a passed-to table selects. Every
//! lambda of one function shares one key (`<module>.<locals>.<lambda>`), so a lambda is told
//! apart by its definition's span.

use crate::FuncKey;
use crate::resolver::{ArgSlot, ModuleDecls, ProjectDecls, TypeCtx, Val};
use crate::types::Elem;
use crate::types::Ty;
use heki_ast::Span;
use heki_env::PassedTo;
use heki_ir::walk::{self, Budget, FnShape, Visit};
use heki_ir::{FunctionId, InstKind, IrFunction, VarId};
use heki_kb::EffectiveEcosystemKb;
use rustc_hash::{FxHashMap, FxHashSet};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// What the calls of one module pass to one parameter of a callable, besides lambdas
/// ([`crate::OptInTables::passed_functions`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PassedFunctions {
    /// The functions calling a passed value runs.
    pub functions: BTreeSet<FuncKey>,
    /// How many arguments hold values heki cannot tie to a function.
    pub untied: u32,
}

/// A lambda of a module and the parameters it is passed to ([`passed_arguments`]).
#[derive(Debug, Clone)]
pub struct PassedLambda {
    pub func: FunctionId,
    pub span: Span,
    /// The callee's fqn and the parameter's name, for each call passing the lambda to a
    /// parameter.
    pub passed: Vec<(String, String)>,
}

impl PassedLambda {
    /// Whether the passed-to table `to` selects the lambda: a call passes it to the parameter
    /// the table names of the callable the table names, in any module.
    pub fn selected_by(&self, to: &PassedTo, project: &ProjectDecls) -> bool {
        let callable = project.canonical(&to.passed_to);
        (self.passed.iter()).any(|(callee, param)| *param == to.parameter && *callee == callable)
    }
}

/// The values each key reaches in a function: the key's own value, its copies and the joins of
/// branches (`(lambda x: x.a()) if debug else (lambda x: x.b())`), found by one bounded walk per
/// key.
pub struct Reaching<K> {
    pub at: FxHashMap<VarId, Vec<K>>,
    /// The values some key reaches through the join of branches: they may hold another value
    /// than a key (`(lambda x: x.a()) if debug else named`).
    pub joined: FxHashSet<VarId>,
    /// The keys whose walk ran out of steps: where they flow is not known.
    pub open: Vec<K>,
}

/// The values the `starts` reach in `f` through copies and the joins of branches.
pub fn reaching<K: Copy + PartialEq>(
    f: &IrFunction,
    starts: impl IntoIterator<Item = (VarId, K)>,
) -> Reaching<K> {
    let starts: Vec<(VarId, K)> = starts.into_iter().collect();
    let mut out = Reaching {
        at: FxHashMap::default(),
        joined: FxHashSet::default(),
        open: Vec::new(),
    };
    if starts.is_empty() {
        return out;
    }
    // The values a value flows into: copies and the joins of branches.
    // Each with whether it is a join.
    let mut flows: FxHashMap<VarId, Vec<(VarId, bool)>> = FxHashMap::default();
    for block in &f.blocks {
        for phi in &block.phis {
            for (_, src) in &phi.incoming {
                flows.entry(*src).or_default().push((phi.dst, true));
            }
        }
        for inst in &block.insts {
            if let InstKind::Copy { dst, src } = &inst.kind {
                flows.entry(*src).or_default().push((*dst, false));
            }
        }
    }
    let budget = Budget::of_function("lambdas::reaching", f);
    for (start, key) in starts {
        let mut reached: Vec<(VarId, bool)> = Vec::new();
        let walked = walk::reach(
            &budget,
            [(start, false)],
            |(v, joined), next| {
                let onward = flows.get(&v).into_iter().flatten();
                next.extend(onward.map(|(w, join)| (*w, joined || *join)));
            },
            |v| {
                reached.push(v);
                Visit::<()>::Expand
            },
        );
        if walked.is_open() {
            out.open.push(key);
        }
        for (v, joined) in reached {
            out.at.entry(v).or_default().push(key);
            if joined {
                out.joined.insert(v);
            }
        }
    }
    out
}

/// The lambdas of the module that are an argument of a call in the function that makes them,
/// themselves or through copies and the joins of branches (`(lambda x: x.a()) if debug else
/// (lambda x: x.b())`). A lambda that is not (returned, stored, called in place) is passed to no
/// callable, so neither the callable's parameter nor a `lambda-parameters` table can type it.
/// One walk per function answers for all its lambdas.
pub fn call_argument_lambdas(ir: &heki_ir::ModuleIr) -> FxHashSet<FunctionId> {
    let mut passed = FxHashSet::default();
    for f in &ir.functions {
        let mut expanded = FxHashSet::default();
        let insts = || f.blocks.iter().flat_map(|b| &b.insts);
        let made = insts().filter_map(|inst| match &inst.kind {
            InstKind::MakeClosure {
                dst,
                func_id: Some(id),
                ..
            } if ir.function(*id).name == "<lambda>" => Some((*dst, *id)),
            _ => None,
        });
        let found = reaching(f, made);
        // A walk that ran out of steps does not know: the lambda counts as passed.
        passed.extend(found.open.iter().copied());
        for inst in insts() {
            if let InstKind::Call { args, kwargs, .. } | InstKind::MethodCall { args, kwargs, .. } =
                &inst.kind
            {
                let arguments = args.iter().chain(kwargs.iter().map(|(_, v)| v));
                let new = arguments.filter(|v| expanded.insert(**v));
                passed.extend(new.filter_map(|v| found.at.get(v)).flatten().copied());
            }
        }
    }
    passed
}

/// The fqns of the callables the passed-to tables `scopes` name.
pub fn passed_callees<'s>(
    project: &ProjectDecls,
    scopes: impl IntoIterator<Item = &'s PassedTo>,
) -> FxHashSet<String> {
    (scopes.into_iter())
        .map(|to| project.canonical(&to.passed_to))
        .collect()
}

/// The entry [`crate::FileSummary::lambda_parameters`] keeps for a lambda passed to `param` of
/// `callee`.
pub fn passed_entry(callee: &str, param: &str) -> String {
    format!("{callee}({param})")
}

/// Every lambda of the module `cx` types that its calls pass to a parameter of one of
/// `callees`, in function order, with the parameters it is passed to ([`passed_arguments`]).
pub fn passed_lambdas(cx: &TypeCtx<'_>, callees: &FxHashSet<String>) -> Vec<PassedLambda> {
    let ir = cx.ir();
    let mut passed: FxHashMap<FunctionId, Vec<(String, String)>> = FxHashMap::default();
    // Without `every`, each argument is a lambda.
    let arguments = passed_arguments(cx, callees, false).into_iter();
    for (lambda, argument) in arguments.filter_map(|a| Some((a.lambda?, a))) {
        let found = passed.entry(lambda).or_default();
        let entry = (argument.callee, argument.param);
        if !found.contains(&entry) {
            found.push(entry);
        }
    }
    (ir.functions.iter())
        .filter_map(|f| {
            Some(PassedLambda {
                func: f.id,
                span: f.span,
                passed: passed.remove(&f.id)?,
            })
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
    /// The lambda the value is, through copies and the joins of branches (one argument for each).
    pub lambda: Option<FunctionId>,
}

/// The arguments the calls of the module `cx` types pass to the callables `callees`, with the
/// callee's fqn and the parameter each binds. With `every` unset, only the lambdas, made in the
/// function making the call (or a copy of one). A call counts when it names the callee by a
/// module-level name or an attribute of one (`PassSpec(...)`, `specs.PassSpec(...)`), or by a
/// subscript of a class naming it ([`subscripted_class`]). An argument counts for the parameter
/// the callee's signature binds it to ([`ProjectDecls::callable_parameter`]): by keyword a
/// parameter that is not positional-only, by position one that is not keyword-only. An
/// argument the signature binds to no parameter (one landing in `*args` or `**kwargs`) counts
/// for none: a passed-to table names a parameter of the signature.
///
/// A callee naming a method through its class (`pkg.events.Registry.register`,
/// [`ProjectDecls::class_and_method`]) is called by a call of a method of that name on a
/// receiver whose type ([`receiver_members`]) is the class, a project subclass of it, or an
/// instance of one. Its argument counts for the parameter every method the call runs on such a
/// receiver ([`TypeCtx::resolve_method_of`], each member of a union apart when only some
/// select the callee) binds it to, past the receiver the call binds
/// ([`ProjectDecls::bound_parameter`]), when the method the callee names has that parameter.
pub fn passed_arguments(
    cx: &TypeCtx<'_>,
    callees: &FxHashSet<String>,
    every: bool,
) -> Vec<PassedArgument> {
    let (ir, project, module) = (cx.ir(), cx.project, cx.module);
    let mut out = Vec::new();
    if callees.is_empty() {
        return out;
    }
    // The callees naming a method through its class, by the method's name and the class.
    let mut methods: MethodTables<'_> = FxHashMap::default();
    for callee in callees {
        if let Some((class, method)) = project.class_and_method(callee) {
            let params = project.parameter_names(callee).unwrap_or_default();
            let tables = methods.entry(method).or_default().entry(class).or_default();
            tables.push(MethodTable { callee, params });
        }
    }
    // What each receiver class gives the calls of each method, found once per module.
    let mut receivers: ReceiverTables<'_, '_> = FxHashMap::default();
    for f in &ir.functions {
        let insts = || f.blocks.iter().flat_map(|b| &b.insts);
        // The lambdas each value is, through copies and the joins of branches.
        let reached = reaching(
            f,
            insts().filter_map(|inst| match &inst.kind {
                InstKind::MakeClosure {
                    dst,
                    func_id: Some(id),
                    ..
                } if ir.function(*id).name == "<lambda>" => Some((*dst, *id)),
                _ => None,
            }),
        );
        let (made, joined) = (reached.at, reached.joined);
        if made.is_empty() && !every {
            continue;
        }
        let shape = FnShape::new(f);
        let module_body = f.id == ir.module_fn;
        // The types of `f`'s variables, inferred for its first call of a method a passed-to table
        // names.
        let mut types = None;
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
                .then(|| subscripted_class(&shape, module_body, callee, (project, module, cx.kb)));
            let named = || {
                let name = dotted_name(&shape, module_body, callee)?;
                let name = match method {
                    Some(method) => format!("{name}.{method}"),
                    None => name,
                };
                Some(project.canonical(&module.resolve_dotted(&name, true)?))
            };
            let mut push = |callee: &str, param: &str, value: VarId| {
                // One argument per lambda the value may be, and the value itself where it may hold
                // another one too.
                let mut lambdas: Vec<Option<FunctionId>> = (made.get(&value).into_iter().flatten())
                    .map(|l| Some(*l))
                    .collect();
                if lambdas.is_empty() || joined.contains(&value) {
                    lambdas.push(None);
                }
                for lambda in lambdas {
                    out.push(PassedArgument {
                        caller: f.id,
                        callee: callee.to_owned(),
                        param: param.to_owned(),
                        value,
                        lambda,
                    });
                }
            };
            let named = subscripted.flatten().or_else(named);
            if let Some(named) = named.filter(|n| callees.contains(n)) {
                for (slot, value) in values.clone() {
                    if let Some((param, _)) = project.callable_parameter(&named, slot) {
                        push(&named, &param, value);
                    }
                }
            }
            let Some((&method, by_class)) = method.and_then(|m| methods.get_key_value(m.as_str()))
            else {
                continue;
            };
            let types = types.get_or_insert_with(|| cx.infer_types(f));
            let ty = types.ty(callee);
            let (classes, members) = ty.map_or_else(Default::default, receiver_members);
            let classes: Vec<String> = classes.into_iter().map(|c| project.canonical(c)).collect();
            let selected = receivers.entry(method).or_default();
            let tied = tied_tables(project, by_class, selected, &classes);
            if tied.is_empty() {
                continue;
            }
            // A call heki does not resolve to project functions (past the candidates it follows)
            // binds nothing it can read, as for every rule.
            let resolved = cx.resolve_method_of(types.seen_val(callee).as_ref(), ty, method);
            let Some(whole) = resolved.into_project() else {
                continue;
            };
            // Where some receivers select a table and others do not, what the call runs on each,
            // as the resolver takes the members of a union one by one.
            let partial = (tied.iter()).any(|(_, selecting)| selecting.len() < classes.len());
            let on_member: Vec<Option<(Vec<FuncKey>, bool)>> = if partial {
                (members.iter())
                    .map(|m| cx.resolve_method(Some(m), method).into_project())
                    .collect()
            } else {
                Vec::new()
            };
            for (table, selecting) in tied {
                let runs: Vec<&(Vec<FuncKey>, bool)> = if selecting.len() == classes.len() {
                    vec![&whole]
                } else {
                    selecting
                        .iter()
                        .filter_map(|&i| on_member[i].as_ref())
                        .collect()
                };
                for (slot, value) in values.clone() {
                    if let Some(param) = agreed_parameter(project, &runs, slot, &table.params) {
                        push(table.callee, param, value);
                    }
                }
            }
        }
    }
    out
}

/// The tables naming a method through the class of one of a call's receivers (`classes`) or a
/// base of one, each once, with the receivers that select it, by position. What a receiver
/// class selects is found once per module and kept in `selected`.
fn tied_tables<'t, 'c>(
    project: &ProjectDecls,
    by_class: &'t FxHashMap<String, Vec<MethodTable<'c>>>,
    selected: &mut FxHashMap<String, Vec<&'t MethodTable<'c>>>,
    classes: &[String],
) -> Vec<(&'t MethodTable<'c>, Vec<usize>)> {
    let mut tied: Vec<(&MethodTable<'_>, Vec<usize>)> = Vec::new();
    let mut at: FxHashMap<&str, usize> = FxHashMap::default();
    for (i, class) in classes.iter().enumerate() {
        if !selected.contains_key(class) {
            let tables = (project.mro_of(class).iter())
                .filter_map(|c| by_class.get(c.as_str()))
                .flatten()
                .collect();
            selected.insert(class.clone(), tables);
        }
        for &table in &selected[class] {
            let t = *at.entry(table.callee).or_insert_with(|| {
                tied.push((table, Vec::new()));
                tied.len() - 1
            });
            tied[t].1.push(i);
        }
    }
    tied
}

/// The parameter every method in `runs` binds the argument at `slot` to, past the receiver
/// where the call binds it ([`ProjectDecls::bound_parameter`]), when the method a table names
/// has that parameter (`params`).
fn agreed_parameter<'p>(
    project: &'p ProjectDecls,
    runs: &[&(Vec<FuncKey>, bool)],
    slot: ArgSlot<'_>,
    params: &[String],
) -> Option<&'p str> {
    let mut bound = (runs.iter()).flat_map(|(keys, binds_recv)| {
        (keys.iter()).map(|k| project.bound_parameter(k, *binds_recv, slot))
    });
    let first = bound.next()??;
    (bound.all(|p| p == Some(first)) && params.iter().any(|p| p == first)).then_some(first)
}

/// The classes the type `ty` of a method call's receiver gives the call, and, for several, the
/// value of each, as the resolver takes them one by one: the class of an instance (each member
/// of a union), or of a class object (each of several named objects). Any other receiver
/// (`super()`, a `functools.partial` object) is no instance of a class a passed-to table names.
fn receiver_members(ty: &Ty) -> (Vec<&str>, Vec<Val>) {
    match ty.through_open() {
        Ty::Inst(o) => (vec![o.class.as_str()], Vec::new()),
        Ty::Union(members) => (members.iter())
            .filter_map(|o| Some((o.class.as_str(), Ty::Inst(o.clone()).val()?)))
            .unzip(),
        Ty::Ref(class) | Ty::Class(class) => (vec![class.as_str()], Vec::new()),
        Ty::OneOf(named) => (named.iter())
            .map(|name| (name.as_str(), Val::Ref(name.clone())))
            .unzip(),
        _ => Default::default(),
    }
}

/// The passed-to tables naming a method through its class, by the method's name and the class.
type MethodTables<'c> = FxHashMap<&'c str, FxHashMap<String, Vec<MethodTable<'c>>>>;

/// A passed-to table naming a method through its class: the callee as the table writes it, and
/// the parameters the method takes ([`ProjectDecls::parameter_names`]).
struct MethodTable<'c> {
    callee: &'c str,
    params: Vec<String>,
}

/// The passed-to tables each receiver class gives the calls of a method: those naming it through
/// the class or a base of it, by the method's name and the class.
type ReceiverTables<'t, 'c> = FxHashMap<&'c str, FxHashMap<String, Vec<&'t MethodTable<'c>>>>;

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
    (project, module, kb): (&ProjectDecls, &ModuleDecls, &EffectiveEcosystemKb),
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
        && project.method_not_overridden(&class, "__class_getitem__", false, kb);
    alias.then_some(class)
}

/// The most names a callee is read through (`pkg.sub.module.Class`): a longer chain of
/// attributes is no name a module declares, and reading it for each call would cost the chain's
/// length per call.
const MAX_CALLEE_NAMES: usize = 16;

/// The value the attributes `v` is read through start from, and those attributes in the order
/// they are read, none for a value that is no attribute: fewer than [`MAX_CALLEE_NAMES`].
pub(crate) fn name_path<'f>(shape: &FnShape<'f>, v: VarId) -> Option<(VarId, Vec<&'f str>)> {
    let mut attrs = Vec::new();
    let mut v = v;
    while let Some(InstKind::AttrLoad { obj, attr, .. }) =
        shape.inst(shape.copy_root(v)).map(|i| &i.kind)
    {
        attrs.push(attr.as_str());
        v = *obj;
        if attrs.len() >= MAX_CALLEE_NAMES {
            return None;
        }
    }
    attrs.reverse();
    Some((v, attrs))
}

/// The dotted name the value `v` of the function `shape` reads: a name it loads as a global (or
/// as a name of a class body), a variable of the module body, whose variables are its globals,
/// and attributes of one ([`name_path`]).
pub(crate) fn dotted_name(shape: &FnShape<'_>, module_body: bool, v: VarId) -> Option<String> {
    let (v, attrs) = name_path(shape, v)?;
    let root = shape.copy_root(v);
    let name = match shape.inst(root).map(|i| &i.kind) {
        Some(InstKind::LoadGlobal { name, .. } | InstKind::LoadName { name, .. }) => name,
        _ if module_body => shape.f.var_name(v).or_else(|| shape.f.var_name(root))?,
        _ => return None,
    };
    Some([&[name], &attrs[..]].concat().join("."))
}

/// The types of the parameters of each lambda of `lambdas` that a passed-to table of `scopes`
/// with classes (a `lambda-parameters` table's) selects, by position: the first such table's
/// classes ([`parameter_type`]), none when it lists none. Each type says that heki guessed its
/// classes (an entry's), where an annotation would state them.
pub(crate) fn lambda_param_types(
    cx: &TypeCtx<'_>,
    lambdas: &[PassedLambda],
    scopes: &[(PassedTo, Option<Vec<String>>)],
) -> FxHashMap<(FunctionId, usize), (Ty, bool)> {
    let mut out = FxHashMap::default();
    let typing = (scopes.iter()).filter_map(|(to, classes)| Some((to, classes.as_ref()?)));
    for lambda in lambdas {
        let Some((_, classes)) =
            (typing.clone()).find(|(to, _)| lambda.selected_by(to, cx.project))
        else {
            continue;
        };
        for (i, entry) in classes.iter().enumerate() {
            if let Some(ty) = parameter_type(cx.project, cx.module, entry) {
                out.insert((lambda.func, i), (ty, true));
            }
        }
    }
    out
}

/// Whether an entry of the `classes` of a `lambda-parameters` table leaves its position as it
/// is.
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
        .filter(|(_, p)| p.has_default)
        .map(|(i, _)| i)
        .collect();
    // The values a lambda captures for its defaults come last, in the order of its parameters
    // with defaults, whether or not a use passes them.
    for (i, v) in defaulted.iter().rev().zip(captured.iter().rev()) {
        let passed = *i < supplied.positional || supplied.keywords.contains(&f.params[*i].name);
        if !passed
            && let Some(t) = types.ty(*v)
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
    // Each lambda is traced through its copies and the joins of branches: a use of the value a
    // join gives is a use of each lambda joined.
    let made = reaching(
        creator,
        insts().filter_map(|inst| match &inst.kind {
            InstKind::MakeClosure {
                dst,
                func_id: Some(id),
                ..
            } if cx.ir().function(*id).name == "<lambda>" => Some((*dst, *dst)),
            _ => None,
        }),
    );
    let mut uses: FxHashMap<VarId, Uses> = FxHashMap::default();
    // What each use of a lambda gives its parameters, one list per use.
    let mut callbacks: FxHashMap<VarId, Vec<Vec<(usize, Ty)>>> = FxHashMap::default();
    // A lambda whose walk ran out of steps may be used anywhere.
    for lambda in &made.open {
        uses.entry(*lambda).or_default().supplied.positional = usize::MAX;
        callbacks.entry(*lambda).or_default().push(Vec::new());
    }
    for block in &creator.blocks {
        let held = match &block.terminator {
            heki_ir::Terminator::Return(Some(v))
            | heki_ir::Terminator::Raise(Some(v))
            | heki_ir::Terminator::Branch { cond: v, .. } => Some(v),
            _ => None,
        };
        for lambda in held.into_iter().filter_map(|v| made.at.get(v)).flatten() {
            uses.entry(*lambda).or_default().supplied.positional = usize::MAX;
            callbacks.entry(*lambda).or_default().push(Vec::new());
        }
        for inst in &block.insts {
            let mut lambdas: Vec<VarId> = (inst.kind.operands().iter())
                .filter_map(|v| made.at.get(v))
                .flatten()
                .copied()
                .collect();
            lambdas.sort_unstable();
            lambdas.dedup();
            if matches!(inst.kind, InstKind::Copy { .. }) {
                continue;
            }
            for lambda in lambdas {
                let is_lambda = |v: &VarId| made.at.get(v).is_some_and(|l| l.contains(&lambda));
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
