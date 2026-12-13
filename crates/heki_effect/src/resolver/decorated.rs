//! Which arguments a call of a decorated function hands the definition. `@d def f` is
//! `f = d(f)`: a call of `f` calls what `d` returned, which may call the definition with other
//! arguments (`fn(Session(), *args, **kwargs)`). Pass 1 records the decorators of each function
//! that decide it ([`CallArguments`]) and, of each project function, whether it hands the
//! arguments on as a decorator ([`HandsCallOn`]). [`ProjectDecls::binds_call_arguments`] reads
//! the two through the project, wherever the decorator is defined.

use super::{
    FunctionDecl, ModuleDecls, ProjectDecls, Symbol, bound_name, decorator_parts,
    is_called_as_defined,
};
use crate::decorators;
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

    /// What the decorators of `f`, one definition of `ir`, the module `decls` describes, make of
    /// the arguments ([`ClassNames`] of `ir`).
    pub(super) fn of(
        f: &IrFunction,
        ir: &ModuleIr,
        decls: &ModuleDecls,
        class_names: &ClassNames<'_>,
    ) -> Self {
        let mut uses = Vec::new();
        for d in (f.decorators.iter()).filter(|d| !decorators::keeps_arguments(d, decls)) {
            let (head, _) = decorator_parts(d);
            let first = head.split('.').next().unwrap_or(head);
            let named = (decls.resolve_dotted(head, false))
                .filter(|_| class_names.reads_global(f, ir, first));
            let Some(object) = named else {
                return Self::Unknown;
            };
            uses.push(DecoratorUse {
                object: object.into(),
                called: d.contains('('),
            });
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

/// The names each class body of a module binds itself.
pub(super) struct ClassNames<'i>(FxHashMap<FunctionId, FxHashSet<&'i str>>);

impl<'i> ClassNames<'i> {
    pub(super) fn of(ir: &'i ModuleIr) -> Self {
        let bodies = ir.functions.iter().filter(|f| f.is_class_body);
        let names = |f: &'i IrFunction| {
            let insts = f.blocks.iter().flat_map(|b| &b.insts);
            insts.filter_map(|i| bound_name(f, &i.kind)).collect()
        };
        Self(bodies.map(|f| (f.id, names(f))).collect())
    }

    /// Whether a decorator of `f`, one function of `ir`, reads the module's binding of `name`.
    /// The scope holding the `def` evaluates the decorator: a class body binding the name
    /// itself shadows the module's, and what a function's local holds is not named here.
    fn reads_global(&self, f: &IrFunction, ir: &ModuleIr, name: &str) -> bool {
        let scope = f.enclosing.map(|id| ir.function(id));
        scope.is_none_or(|s| {
            let class_body = s.is_class_body && !f.qualname.contains("<locals>");
            let shadows = self.0.get(&s.id).is_some_and(|names| names.contains(name));
            s.is_module_body || (class_body && !shadows)
        })
    }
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
}

impl HandsCallOn {
    /// What `f`, a function of `ir` in the module `decls` describes, does as a decorator. A
    /// factory's decorator is a decorator, never a factory again.
    pub(super) fn of(f: &IrFunction, ir: &ModuleIr, decls: &ModuleDecls) -> Option<Self> {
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
/// function defined in `f` reads the name when it runs.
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

impl ProjectDecls {
    /// Whether a call of `decl` hands the definition the call's own arguments, so that each
    /// binds the parameter `decl` lists for it: every decorator keeps them, a project one by
    /// handing them on wherever it is defined ([`CallArguments`], [`HandsCallOn`]). A decorator
    /// that is also decorated by one replacing it, or that has definitions binding otherwise,
    /// may hand any.
    pub fn binds_call_arguments(&self, decl: &FunctionDecl) -> bool {
        let uses = match &decl.call_arguments {
            CallArguments::AsWritten => return true,
            CallArguments::Unknown => return false,
            CallArguments::Through(uses) => uses,
        };
        uses.iter().all(|u| {
            let Symbol::Function(_, d) = self.symbol(&self.canonical(&u.object)) else {
                return false;
            };
            let wanted = if u.called {
                HandsCallOn::Factory
            } else {
                HandsCallOn::Decorator
            };
            d.hands_call_on == Some(wanted) && d.called_as_defined && !d.definitions_differ
        })
    }
}
