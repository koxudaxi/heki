//! Which arguments a call of a decorated function hands the definition. `@d def f` is
//! `f = d(f)`: a call of `f` calls what `d` returned, which may call the definition with other
//! arguments (`fn(Session(), *args, **kwargs)`). Pass 1 records the decorators of each function
//! that decide it ([`CallArguments`]) and, of each project function, whether it hands the
//! arguments on as a decorator ([`HandsCallOn`]). [`ProjectDecls::binds_call_arguments`] reads
//! the two through the project, wherever the decorator is defined. Whether a call through the
//! decorators runs the definition at all is a fact of its own ([`TypeCtx::through_decorators`]).
//! It records the decorators of each definition of a name too ([`decorator_objects`]).

use super::forwarded::Cells;
use super::{
    FunctionDecl, ModuleDecls, ProjectDecls, Symbol, TypeCtx, decorator_parts,
    is_called_as_defined, is_overload, is_summarized_function,
};
use crate::ThroughDecorators;
use crate::decorators;
use crate::types::Ty;
use heki_ir::walk::{Budget, FnShape, Use};
use heki_ir::{
    BlockId, FnIndex, FunctionId, FunctionKind, GlobalStores, InstKind, IrFunction, ModuleIr,
    PathReader, Paths, Progress, Terminator, VarId,
};
use rustc_hash::{FxHashMap, FxHashSet};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// The methods of a dict that change it in place: a wrapper calling one on its `**kwargs`
/// hands the function other keywords than the call's.
const DICT_CHANGES: &[&str] = &[
    "pop",
    "popitem",
    "setdefault",
    "update",
    "clear",
    "__setitem__",
    "__delitem__",
];

/// The objects one definition's decorators are bound to ([`FunctionDecl::decorator_objects`]).
pub type DecoratorObjects = Box<[Box<str>]>;

/// [`FunctionDecl::decorator_objects`] of the names some definition of which has one. The
/// `typing.overload` signatures before a function and the accessors after a property's getter
/// are one definition with it, which has the decorators of all of them, or none when one of them
/// has none.
pub(super) fn decorator_objects<'i>(
    ir: &'i ModuleIr,
    decls: &ModuleDecls,
) -> FxHashMap<&'i str, Vec<DecoratorObjects>> {
    let mut out: FxHashMap<&str, Vec<DecoratorObjects>> = FxHashMap::default();
    let mut signed: FxHashSet<&str> = FxHashSet::default();
    for f in ir.functions.iter().filter(|f| is_summarized_function(f)) {
        let objects: DecoratorObjects = (f.decorators.iter())
            .filter(|d| !decorators::is(d, decls, |k| k.keeps_call))
            .filter_map(|d| decls.resolve_dotted(decorator_parts(d).0, false))
            .map(Box::from)
            .collect();
        let definitions = out.entry(&f.qualname).or_default();
        let continues = signed.remove(f.qualname.as_str())
            || f.decorators.iter().any(|d| is_own_accessor(f, d));
        match definitions.last_mut().filter(|_| continues) {
            Some(all) if all.is_empty() || objects.is_empty() => *all = Box::default(),
            Some(all) => *all = [&**all, &*objects].concat().into(),
            None => definitions.push(objects),
        }
        if is_overload(f) {
            signed.insert(&f.qualname);
        }
    }
    out.retain(|_, definitions| definitions.iter().any(|d| !d.is_empty()));
    out
}

/// Whether `decorator`, on `f`, names an accessor of the property of its own name (`@x.setter`
/// on `def x`).
pub(super) fn is_own_accessor(f: &IrFunction, decorator: &str) -> bool {
    (decorator_parts(decorator).0.strip_prefix(f.name.as_str()))
        .and_then(|rest| rest.strip_prefix('.'))
        .is_some_and(|a| matches!(a, "setter" | "deleter" | "getter"))
}

/// Which arguments a call of a function hands its definition, through the decorators of every
/// definition ([`FunctionDecl::call_arguments`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum CallArguments {
    /// The call's own: every decorator keeps them ([`decorators::keeps_arguments`]).
    #[default]
    AsWritten,
    /// The call's own when each of these decorators, outside the table, is a project function
    /// handing them on ([`HandsCallOn`]).
    Through(Box<[DecoratorUse]>),
    /// Unknown: a decorator heki cannot name may pass any.
    Unknown,
}

/// A decorator outside the table: the object its head names, and whether the decorator calls it
/// (`@retry(times=3)` decorates with what calling `retry` returns).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DecoratorUse {
    pub object: Box<str>,
    pub called: bool,
}

impl CallArguments {
    pub(crate) fn is_as_written(&self) -> bool {
        matches!(self, Self::AsWritten)
    }

    /// What the decorators of `f`, one definition of the module `decls` describes, make of the
    /// arguments.
    pub(super) fn of(f: &IrFunction, decls: &ModuleDecls) -> Self {
        if decls.rebinds_decorator(f) {
            return Self::Unknown;
        }
        let mut uses = Vec::new();
        for d in (f.decorators.iter()).filter(|d| !decorators::keeps_arguments(d, decls)) {
            // The expression's own structure: only a call binds arguments through the called
            // factory, and a conditional expression decorates with either branch, one of
            // another kind with what heki does not know.
            for branch in heki_ast::decorator_uses(d) {
                let Some((head, called, branch)) = branch else {
                    return Self::Unknown;
                };
                // A branch the table keeps the arguments of binds them itself.
                if decorators::keeps_arguments(&branch, decls) {
                    continue;
                }
                // A module global the module binds itself (`tracer = trace.get_tracer(...)`)
                // decorates with what its object is where the call binds
                // ([`ProjectDecls::binds_call_arguments`]).
                let own_global = || {
                    (decls.unknown_globals.contains(first_name(&head)))
                        .then(|| format!("{}.{head}", decls.module_name))
                };
                let Some(object) = decls.resolve_dotted(&head, false).or_else(own_global) else {
                    return Self::Unknown;
                };
                uses.push(DecoratorUse {
                    object: object.into(),
                    called,
                });
            }
        }
        if uses.is_empty() {
            Self::AsWritten
        } else {
            Self::Through(uses.into_boxed_slice())
        }
    }

    /// What two definitions of one name make of the arguments: a call runs either.
    pub(super) fn joined(self, other: Self) -> Self {
        match (self, other) {
            (Self::Unknown, _) | (_, Self::Unknown) => Self::Unknown,
            (Self::AsWritten, kept) | (kept, Self::AsWritten) => kept,
            (Self::Through(a), Self::Through(b)) => {
                let mut uses = a.into_vec();
                for u in b.into_vec() {
                    if !uses.contains(&u) {
                        uses.push(u);
                    }
                }
                Self::Through(uses.into_boxed_slice())
            }
        }
    }
}

/// Records [`super::SparseDecls::rebound_decorators`]: the functions of `ir`, whose module
/// stores `stores`, one of whose decorators names something the module binds more than once, or
/// not the module's binding. The scope holding a `def` evaluates its decorators: it reads the
/// module's binding of a name only where it loads the global, so a class body or a function around
/// it that binds the name gives another object.
pub(super) fn record_rebound_decorators(
    ir: &ModuleIr,
    stores: &GlobalStores<'_>,
    decls: &mut ModuleDecls,
) {
    let decorated = || ir.functions.iter().filter(|f| !f.decorators.is_empty());
    let around: FxHashSet<FunctionId> = decorated().filter_map(|f| f.enclosing).collect();
    let mut loads: BTreeSet<(FunctionId, &str, u32)> = BTreeSet::new();
    for s in (ir.functions.iter()).filter(|s| around.contains(&s.id) && !s.is_module_body) {
        for inst in s.blocks.iter().flat_map(|b| &b.insts) {
            if let InstKind::LoadGlobal { name, .. } = &inst.kind {
                loads.insert((s.id, name, inst.span.start));
            }
        }
    }
    let rebound = |f: &&IrFunction| {
        let scope = f.enclosing.filter(|id| !ir.function(*id).is_module_body);
        let mut written = f.decorators.iter().zip(&f.decorator_spans);
        written.any(|(text, span)| {
            // Each name before a `.`, without the keywords and the words of a string.
            let is_end = |c: char| !c.is_alphanumeric() && c != '_' && c != '.';
            let names = (text.split_inclusive(is_end))
                .filter(|word| !word.ends_with(['=', '"', '\'']))
                .map(|word| first_name(word.trim_end_matches(is_end)))
                .filter(|name| !name.is_empty());
            let reads_module = |name| {
                scope.is_none_or(|s| {
                    let inside = (s, name, span.start)..(s, name, span.end);
                    loads.range(inside).next().is_some()
                })
            };
            !is_own_accessor(f, text)
                && names.enumerate().any(|(at, name)| {
                    let bound = stores.binds(name);
                    bound && !stores.once(name) || (bound || at == 0) && !reads_module(name)
                })
        })
    };
    let found: BTreeSet<&str> = (decorated().filter(rebound))
        .map(|f| f.qualname.as_str())
        .collect();
    if !found.is_empty() {
        let sparse = decls.sparse.get_or_insert_with(Box::default);
        sparse.rebound_decorators = found.into_iter().map(Box::from).collect();
    }
}

/// The first name of the dotted name `head`.
fn first_name(head: &str) -> &str {
    head.split('.').next().unwrap_or(head)
}

impl ModuleDecls {
    /// Whether a decorator of `f` may be another object than the one binding the module has for
    /// its name ([`record_rebound_decorators`]).
    fn rebinds_decorator(&self, f: &IrFunction) -> bool {
        let found = self.sparse.as_deref().map(|s| &s.rebound_decorators);
        found.is_some_and(|all| all.binary_search_by(|q| (**q).cmp(&f.qualname)).is_ok())
    }
}

/// What every definition of a project function does as a decorator
/// ([`FunctionDecl::as_decorator`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AsDecorator {
    /// How it hands the function it decorates the arguments of every call.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hands_on: Option<HandsCallOn>,
    /// It gives one wrapper, a call of which that ends normally has run a plain function to its
    /// normal end, during the call and on its thread.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub runs_plain: bool,
    /// The same for a coroutine function: the call gives an awaitable, and once awaiting that
    /// ends normally the coroutine was awaited to its normal end, in the same task.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub runs_coroutine: bool,
}

impl AsDecorator {
    pub(super) fn is_none(&self) -> bool {
        *self == Self::default()
    }

    /// What `f`, a function of `ir` in the module `decls` describes, does as a decorator.
    pub(super) fn of<'i>(
        f: &'i IrFunction,
        ir: &'i ModuleIr,
        decls: &ModuleDecls,
        cells: &mut Cells<'i>,
    ) -> Self {
        let (runs_plain, runs_coroutine) = wrapper_of(f, ir, cells)
            .map_or((false, false), |(w, name)| runs_wrapped(w, name, ir, decls));
        Self {
            hands_on: HandsCallOn::of(f, ir, decls),
            runs_plain,
            runs_coroutine,
        }
    }

    /// What two definitions of one name do alike.
    pub(super) fn joined(self, other: Self) -> Self {
        Self {
            hands_on: self.hands_on.filter(|h| Some(*h) == other.hands_on),
            runs_plain: self.runs_plain && other.runs_plain,
            runs_coroutine: self.runs_coroutine && other.runs_coroutine,
        }
    }
}

/// The one function the module's function `f` gives, one it defines, and the name under which
/// that reads the function `f` decorates.
fn wrapper_of<'i>(
    f: &'i IrFunction,
    ir: &'i ModuleIr,
    cells: &mut Cells<'i>,
) -> Option<(&'i IrFunction, &'i str)> {
    let (decorated, all) = returned(f, ir).filter(|_| f.owner_class_qualname.is_none())?;
    let ([Returned::Defined(w)], Some(decorated)) = (&all[..], decorated) else {
        return None;
    };
    let (object, _) = cells.binding(w, &decorated.name)?;
    (object == decorated.var).then_some((w, &decorated.name))
}

/// Whether the wrapper `w`, whose cell `name` holds the function it wraps, runs a plain one, and
/// a coroutine function: a plain `def` that has called it on every path to a `return` runs a
/// plain function, one each `return` of which gives what the call returns a coroutine function,
/// and an `async def` that has awaited what the call returns on every path a coroutine function.
/// Another callable `w` hands the function to (`executor.submit(fn)`) may run it on another
/// thread or not at all, and so may a call past the budget.
fn runs_wrapped(w: &IrFunction, name: &str, ir: &ModuleIr, decls: &ModuleDecls) -> (bool, bool) {
    if !is_called_as_defined(w, decls) {
        return (false, false);
    }
    let ix = FnIndex::new(w, &ir.constants);
    let shape = &ix.shape;
    let is_call = |v: VarId| {
        matches!(shape.inst(shape.copy_root(v)).map(|i| &i.kind), Some(InstKind::Call {
            callee_var: Some(callee), ..
        }) if matches!(shape.inst(shape.copy_root(*callee)).map(|i| &i.kind),
            Some(InstKind::LoadDeref { name: n, .. }) if n == name))
    };
    let on_every_return = |runs: &dyn Fn(&InstKind) -> bool| {
        let at = |b: &heki_ir::BasicBlock| {
            let found = (0..b.insts.len()).filter(|i| runs(&b.insts[*i].kind));
            found.map(|i| (b.id, i)).collect::<Vec<_>>()
        };
        let points: Vec<(BlockId, usize)> = w.blocks.iter().flat_map(at).collect();
        let budget = Budget::of_function("resolver::decorated", w);
        !points.is_empty()
            && Paths::new(&ix, &PathReader::ir(), &budget)
                .on_every_return_passes_one_of(&points, Progress::Returned)
                .open_means(false)
    };
    match w.kind {
        FunctionKind::Sync => {
            let gives_call = |b: &heki_ir::BasicBlock| match b.terminator {
                Terminator::Return(value) => value.is_some_and(is_call),
                _ => true,
            };
            let plain =
                on_every_return(&|k| matches!(k, InstKind::Call { dst, .. } if is_call(*dst)));
            (plain, plain && w.blocks.iter().all(gives_call))
        }
        FunctionKind::Async => (
            false,
            on_every_return(&|k| matches!(k, InstKind::Await { value, .. } if is_call(*value))),
        ),
        FunctionKind::Generator | FunctionKind::AsyncGenerator => (false, false),
    }
}

/// How a project function hands on the arguments of a call as a decorator
/// ([`AsDecorator::hands_on`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum HandsCallOn {
    /// `@d`: every `return` of `d` gives its first parameter itself (a registration), or a
    /// function defined in `d` that calls that parameter only with its own arguments as it
    /// received them ([`hands_on_arguments`]).
    Decorator,
    /// `@d(...)`: every `return` of `d` gives a function defined in it that is such a decorator.
    Factory,
    /// `@d(...)` where `d` is a generator function that `contextmanager` decorates
    /// ([`decorators::makes_context_manager`]): calling `d` returns a
    /// `contextlib.ContextDecorator`, which runs the function it decorates with the call's
    /// arguments inside a fresh copy of the manager.
    ContextManager,
}

impl HandsCallOn {
    /// What `f`, a function of `ir` in the module `decls` describes, does as a decorator. A
    /// factory's decorator is a decorator, never a factory again.
    pub(super) fn of(f: &IrFunction, ir: &ModuleIr, decls: &ModuleDecls) -> Option<Self> {
        if decorators::makes_context_manager(f, decls) {
            return Some(Self::ContextManager);
        }
        if decorates(f, ir, decls) {
            return Some(Self::Decorator);
        }
        let factory = (returned(f, ir)?.1.iter())
            .all(|r| matches!(r, Returned::Defined(g) if decorates(g, ir, decls)));
        factory.then_some(Self::Factory)
    }
}

/// What one `return` of a function gives ([`returned`]).
enum Returned<'i> {
    /// The function's first parameter, the function it decorates.
    Decorated,
    /// A function it defines.
    Defined(&'i IrFunction),
}

/// What every `return` of `f`, a function of `ir`, gives, when each gives its first parameter
/// or a function it defines, with that parameter where nothing in `f` binds its name again: a
/// function defined in `f` reads the name when it runs. Several `return`s of one function count
/// once.
fn returned<'i>(
    f: &'i IrFunction,
    ir: &'i ModuleIr,
) -> Option<(Option<&'i heki_ir::ParamInfo>, Vec<Returned<'i>>)> {
    if f.kind != FunctionKind::Sync {
        return None;
    }
    let first = (f.params.first()).filter(|p| !p.kw_only && !p.is_vararg && !p.is_kwarg);
    let returns: Vec<Option<VarId>> = (f.blocks.iter())
        .filter_map(|b| match b.terminator {
            Terminator::Return(value) => Some(value),
            _ => None,
        })
        .collect();
    // A cheap test before the walk.
    let defines = (f.blocks.iter().flat_map(|b| &b.insts)).any(|i| {
        matches!(
            i.kind,
            InstKind::MakeClosure {
                func_id: Some(_),
                ..
            }
        )
    });
    let returns_first = first.is_some_and(|p| returns.contains(&Some(p.var)));
    if returns.is_empty() || !(defines || returns_first) {
        return None;
    }
    let decorated = first.filter(|p| {
        let named = |n: &Option<String>| n.as_deref() == Some(p.name.as_str());
        f.var_names.iter().filter(|n| named(n)).count() == 1
    });
    let shape = FnShape::new(f);
    let one = |value: Option<VarId>| {
        let root = shape.copy_root(value?);
        match shape.inst(root).map(|i| &i.kind) {
            _ if decorated.is_some_and(|p| p.var == root) => Some(Returned::Decorated),
            Some(InstKind::MakeClosure {
                func_id: Some(id), ..
            }) => Some(Returned::Defined(ir.function(*id))),
            _ => None,
        }
    };
    let mut all = returns.into_iter().map(one).collect::<Option<Vec<_>>>()?;
    let mut seen = FxHashSet::default();
    all.retain(|r| !matches!(r, Returned::Defined(g) if !seen.insert(g.id)));
    Some((decorated, all))
}

/// Whether every `return` of `f` gives the function it decorates itself (a registration), or a
/// function defined in `f` that calls it only with its own arguments as it received them
/// ([`hands_on_arguments`]).
fn decorates(f: &IrFunction, ir: &ModuleIr, decls: &ModuleDecls) -> bool {
    let Some((Some(decorated), all)) = returned(f, ir) else {
        return false;
    };
    all.iter().all(|r| match r {
        Returned::Decorated => true,
        Returned::Defined(g) => hands_on_arguments(g, &decorated.name, decls),
    })
}

/// Whether `g`, a function defined in a decorator, calls the decorator's parameter `name` only
/// with its own arguments as it received them, and at least once: its parameters are those of
/// [`passing_parameters`]; each call of `name` passes the positional ones in their order, then
/// `*args` and `**kwargs` themselves, and `g` reads `name` for nothing else but its attributes
/// (`fn.__name__`), binds it nowhere, and changes its `**kwargs` dict nowhere. Every decorator of
/// `g` keeps the call (`functools.wraps(fn)`).
fn hands_on_arguments(g: &IrFunction, name: &str, decls: &ModuleDecls) -> bool {
    let Some((leading, varargs, kwargs)) =
        passing_parameters(g).filter(|_| is_called_as_defined(g, decls))
    else {
        return false;
    };
    let shape = FnShape::new(g);
    let passed_on = |args: &[VarId], keywords: &[(Option<String>, VarId)], star: Option<u8>| {
        let positions = args.iter().map(|a| shape.copy_root(*a));
        let star_at = varargs.and_then(|_| u8::try_from(leading.len()).ok());
        let keywords = keywords
            .iter()
            .map(|(k, v)| (k.as_deref(), shape.copy_root(*v)));
        positions.eq(leading.iter().copied().chain(varargs))
            && star == star_at
            && keywords.eq(kwargs.map(|k| (None::<&str>, k)))
    };
    let kind = |b: BlockId, i: u32| &g.block(b).insts[i as usize].kind;
    let hands_on = |read: VarId, reader: &Use| {
        matches!(*reader, Use::Inst(b, i) if matches!(kind(b, i), InstKind::Call {
            callee_var: Some(callee), args, kwargs, star_from, ..
        } if *callee == read && passed_on(args, kwargs, *star_from)))
    };
    let reads_attribute = |read: VarId, reader: &Use| {
        matches!(*reader, Use::Inst(b, i)
            if matches!(kind(b, i), InstKind::AttrLoad { obj, .. } if *obj == read))
    };
    let insts = || g.blocks.iter().flat_map(|b| &b.insts).map(|i| &i.kind);
    let rebinds = insts().any(|k| matches!(k, InstKind::StoreDeref { name: n, .. } if n == name));
    let mut calls = 0usize;
    let only_called = (insts())
        .filter_map(|k| match k {
            InstKind::LoadDeref { dst, name: n } if n == name => Some(*dst),
            _ => None,
        })
        .all(|read| {
            shape.readers(read).iter().all(|reader| {
                let call = hands_on(read, reader);
                calls += usize::from(call);
                call || reads_attribute(read, reader)
            })
        });
    // The dict `**kwargs` binds, or a copy of it, changed in place: what `fn(**kwargs)` then
    // binds is not what the call passed. A logging call reading it changes nothing.
    let is_kwargs = |v: VarId| kwargs.is_some_and(|k| shape.copy_root(v) == k);
    let changes_kwargs = insts().any(|k| match k {
        InstKind::SubscriptStore { obj, .. } | InstKind::SubscriptDelete { obj, .. } => {
            is_kwargs(*obj)
        }
        InstKind::MethodCall { recv, method, .. } => {
            is_kwargs(*recv) && DICT_CHANGES.contains(&method.as_str())
        }
        _ => false,
    });
    only_called && calls > 0 && !rebinds && !changes_kwargs
}

/// The parameters of a function that can hand its arguments on as it received them: positional
/// ones without a default, then perhaps `*args`, then perhaps `**kwargs`. A keyword-only
/// parameter takes a keyword the function then does not pass, and a default an argument the
/// call did not pass.
fn passing_parameters(g: &IrFunction) -> Option<(Vec<VarId>, Option<VarId>, Option<VarId>)> {
    let positional = |p: &&heki_ir::ParamInfo| !p.kw_only && !p.is_vararg && !p.is_kwarg;
    let leading: Vec<&heki_ir::ParamInfo> = g.params.iter().take_while(positional).collect();
    let rest = &g.params[leading.len()..];
    let varargs = rest.first().filter(|p| p.is_vararg).map(|p| p.var);
    let rest = &rest[usize::from(varargs.is_some())..];
    let kwargs = rest.first().filter(|p| p.is_kwarg).map(|p| p.var);
    let simple =
        rest.len() == usize::from(kwargs.is_some()) && leading.iter().all(|p| !p.has_default);
    simple.then(|| (leading.iter().map(|p| p.var).collect(), varargs, kwargs))
}

impl TypeCtx<'_> {
    /// What the decorators of `f`, a function of the module, leave of a call of it. A call that
    /// returns has run the body when every decorator is a row of the table that says so or a
    /// wrapper the project defines, named by an import, a `def` or a builtin the module binds
    /// nowhere else, and none is written above one that gives a descriptor. Calling a generator
    /// function runs none of its body.
    pub(crate) fn through_decorators(&self, f: &IrFunction) -> ThroughDecorators {
        let module = self.module;
        if module.rebinds_decorator(f) {
            return ThroughDecorators::MayReplace;
        }
        if decorators::keeps_returned_value(&f.decorators, module) {
            return ThroughDecorators::AsWritten;
        }
        let coroutine = f.kind == FunctionKind::Async;
        let runs = |(at, text): (usize, &String)| {
            let aliased = (module.aliases).contains_key(first_name(decorator_parts(text).0));
            !aliased
                && match decorators::entry(text, module) {
                    Some(row) => {
                        (at == 0 || !row.gives_descriptor()) && row.runs_body(text, module)
                    }
                    None => self.wrapper_runs(text, coroutine),
                }
        };
        if (coroutine || f.kind == FunctionKind::Sync) && f.decorators.iter().enumerate().all(runs)
        {
            ThroughDecorators::RunsBody
        } else {
            ThroughDecorators::MayReplace
        }
    }

    /// Whether `decorator` is the name of a project function a call through which runs a
    /// `coroutine` function, or a plain one ([`AsDecorator`]).
    fn wrapper_runs(&self, decorator: &str, coroutine: bool) -> bool {
        let Some(object) = self.module.resolve_dotted(decorator, false) else {
            return false;
        };
        let Symbol::Function(_, d) = self.project.symbol(&self.project.canonical(&object)) else {
            return false;
        };
        let runs = if coroutine {
            d.as_decorator.runs_coroutine
        } else {
            d.as_decorator.runs_plain
        };
        runs && d.called_as_defined
            && !d.definitions_differ
            && !self.project.call_rebound(&object, self.asker())
    }
}

impl ProjectDecls {
    /// Whether a call of `decl` hands the definition the call's own arguments, so that each
    /// binds the parameter `decl` lists for it: every decorator keeps them, a project one by
    /// handing them on wherever it is defined ([`CallArguments`], [`HandsCallOn`]), an offloading
    /// one of the catalog ([`FunctionDecl::offloaded_by`]) by running the definition with them. A
    /// decorator that is also decorated by one replacing it (but `contextmanager`, whose call
    /// is known), or that has definitions binding otherwise, may hand any.
    pub fn binds_call_arguments(&self, decl: &FunctionDecl) -> bool {
        let uses = match &decl.call_arguments {
            CallArguments::AsWritten => return true,
            CallArguments::Unknown => return false,
            CallArguments::Through(uses) => uses,
        };
        uses.iter().all(|u| {
            let object = self.canonical(&u.object);
            // An offloading decorator of the catalog runs the definition on a worker with the
            // call's arguments (`sync_to_async`).
            let offloads = decl.offloaded_by.as_deref() == Some(object.as_str());
            let d = match self.symbol(&object) {
                Symbol::Function(_, d) => d,
                // `@traced()`: the instance a call of the class makes.
                Symbol::Class(_) => return u.called && self.is_context_decorator(&object),
                _ => return offloads || self.held_method_keeps_arguments(&object, u.called),
            };
            let hands_on = match d.as_decorator.hands_on {
                Some(HandsCallOn::Decorator) => !u.called && d.called_as_defined,
                Some(HandsCallOn::Factory) => u.called && d.called_as_defined,
                // `contextmanager` replaces the generator function with one whose call is known.
                Some(HandsCallOn::ContextManager) => u.called,
                None => false,
            };
            hands_on && !d.definitions_differ
        })
    }

    /// Whether an instance of the project class `class` decorates as a
    /// `contextlib.ContextDecorator` does: its `__call__` runs the function it decorates with the
    /// call's arguments inside a fresh copy of the manager. Every class before that base in the
    /// MRO is a project class binding no `__call__` of its own (a `def` or an assignment).
    fn is_context_decorator(&self, class: &str) -> bool {
        let mro = self.mro(class);
        let base = mro.iter().position(|c| c == CONTEXT_DECORATOR);
        base.is_some_and(|at| {
            (mro[..at].iter()).all(|c| {
                self.class(c)
                    .is_some_and(|d| !d.members.contains("__call__"))
            })
        })
    }

    /// Whether `method`, a method of the object the module global `object` names holds
    /// (`app.tracer.start_as_current_span`), is a decorator of the table that keeps the
    /// arguments, applied as written (`called`): the global holds an instance of a library class.
    fn held_method_keeps_arguments(&self, method: &str, called: bool) -> bool {
        // `method` is a dotted name under a module, so it always has a head.
        let (global, name) = method.rsplit_once('.').unwrap_or((method, ""));
        let Symbol::Global(Ty::Inst(obj)) = self.symbol(global) else {
            return false;
        };
        let row = (!self.is_project_class(&obj.class))
            .then(|| decorators::of_symbol(&format!("{}.{name}", obj.class)))
            .flatten();
        row.is_some_and(|d| d.keeps_arguments && (!called || d.takes_arguments))
    }
}

/// The `contextlib` base whose `__call__` makes an instance a decorator handing the function the
/// call's arguments.
const CONTEXT_DECORATOR: &str = "contextlib.ContextDecorator";
