//! Which arguments a call of a decorated function hands the definition. `@d def f` is
//! `f = d(f)`: a call of `f` calls what `d` returned, which may call the definition with other
//! arguments (`fn(Session(), *args, **kwargs)`). The declarations hold the decorators of each
//! function that decide it ([`DecoratorUse`]) and, of each project function, whether it hands the
//! arguments on as a decorator ([`HandsCallOn`]). [`ProjectDecls::binds_call_arguments`] reads
//! the two through the project, wherever the decorator is defined. It records the decorators of
//! each definition of a name too ([`decorator_objects`]). Whether a call through the decorators
//! runs the definition at all is a fact of its own ([`super::applied`]).

use super::{
    FunctionDecl, ModuleDecls, ProjectDecls, Symbol, decorator_parts, is_called_as_defined,
    is_overload, is_summarized_function,
};
use crate::decorators;
use crate::types::Ty;
use heki_ir::walk::{FnShape, Use};
use heki_ir::{
    BlockId, FunctionId, FunctionKind, InstKind, IrFunction, ModuleIr, Terminator, VarId,
};
use rustc_hash::{FxHashMap, FxHashSet};
use serde::{Deserialize, Serialize};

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

/// A decorator that may hand the function other arguments than the call's
/// ([`FunctionDecl::call_arguments`]): the object its name gives, `""` where heki can name none,
/// and whether the decorator calls it (`@retry(times=3)` decorates with what calling `retry`
/// returns).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DecoratorUse {
    pub object: Box<str>,
    pub called: bool,
}

/// What a project function does as a decorator ([`FunctionDecl::hands_call_on`]).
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
    fn of(f: &IrFunction, ir: &ModuleIr, decls: &ModuleDecls) -> Option<Self> {
        if decorators::makes_context_manager(f, decls) {
            return Some(Self::ContextManager);
        }
        if decorates(f, ir, decls) {
            return Some(Self::Decorator);
        }
        let mut seen = FxHashSet::default();
        let mut first_time = |id: FunctionId| seen.insert(id);
        let factory = (returned(f, ir)?.1.iter()).all(
            |r| matches!(r, Returned::Defined(g) if !first_time(g.id) || decorates(g, ir, decls)),
        );
        factory.then_some(Self::Factory)
    }
}

/// [`FunctionDecl::hands_call_on`] of the module's functions by qualname, joined over the
/// definitions of each.
pub(super) fn hands_call_on<'i>(
    ir: &'i ModuleIr,
    decls: &ModuleDecls,
) -> FxHashMap<&'i str, Option<HandsCallOn>> {
    let mut out: FxHashMap<&str, Option<HandsCallOn>> = FxHashMap::default();
    for f in (ir.functions.iter()).filter(|f| is_summarized_function(f) && !is_overload(f)) {
        let hands = HandsCallOn::of(f, ir, decls);
        (out.entry(&f.qualname))
            .and_modify(|seen| *seen = seen.filter(|s| Some(*s) == hands))
            .or_insert(hands);
    }
    out
}

/// What one `return` of a function gives ([`returned`]).
pub(super) enum Returned<'i> {
    /// The function's first parameter, the function it decorates.
    Decorated,
    /// A function it defines.
    Defined(&'i IrFunction),
}

/// What every `return` of `f`, a function of `ir`, gives, when each gives its first parameter
/// or a function it defines, with that parameter where nothing in `f` binds its name again: a
/// function defined in `f` reads the name when it runs. A class it defines is no function.
pub(super) fn returned<'i>(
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
            }) => Some(ir.function(*id))
                .filter(|g| !g.is_class_body)
                .map(Returned::Defined),
            _ => None,
        }
    };
    let all = returns.into_iter().map(one).collect::<Option<_>>()?;
    Some((decorated, all))
}

/// Whether every `return` of `f` gives the function it decorates itself (a registration), or a
/// function defined in `f` that calls it only with its own arguments as it received them
/// ([`hands_on_arguments`]).
fn decorates(f: &IrFunction, ir: &ModuleIr, decls: &ModuleDecls) -> bool {
    let Some((Some(decorated), all)) = returned(f, ir) else {
        return false;
    };
    // Several `return`s of one function it defines are judged once.
    let mut seen = FxHashSet::default();
    all.iter().all(|r| match r {
        Returned::Decorated => true,
        Returned::Defined(g) => !seen.insert(g.id) || hands_on_arguments(g, &decorated.name, decls),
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

impl ProjectDecls {
    /// Whether a call of `decl` hands the definition the call's own arguments, so that each
    /// binds the parameter `decl` lists for it: every decorator keeps them, a project one by
    /// handing them on wherever it is defined ([`DecoratorUse`], [`HandsCallOn`]), an offloading
    /// one of the catalog ([`FunctionDecl::offloaded_by`]) by running the definition with them. A
    /// decorator that is also decorated by one replacing it (but `contextmanager`, whose call
    /// is known), or that has definitions binding otherwise, may hand any.
    pub fn binds_call_arguments(&self, decl: &FunctionDecl) -> bool {
        decl.call_arguments.iter().all(|u| {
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
            let hands_on = match d.hands_call_on {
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
        !self.is_project_class(&obj.class)
            && decorators::keeps_arguments(&format!("{}.{name}", obj.class), called)
    }
}

/// The `contextlib` base whose `__call__` makes an instance a decorator handing the function the
/// call's arguments.
const CONTEXT_DECORATOR: &str = "contextlib.ContextDecorator";
