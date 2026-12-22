//! The classes and modules a store under a name heki cannot read may bind a name on
//! (`setattr(cls, name, f)` in a helper, `setattr(module, name, value)` in a loop), for the
//! readers that claim an object has no such name at all.
//!
//! R1 takes such a store to bind none of the names the resolution of a call asks about, so the
//! other facts of [`super`] note it only for the class objects heki knows. A claim that a name is
//! gone needs the opposite: every object the store may reach. An object reaches a receiver heki
//! does not know only as a value, or looked up, so the modules note the receivers of such stores
//! and the classes and modules their code hands on as values ([`UnnamedStores`]), and
//! [`UnnamedReach`] joins them.

use super::super::{
    Asker, KeyKind, ModuleDecls, ProjectDecls, TypeCtx, binding, names_in_one, tables,
};
use super::{
    AttrName, AttrOp, CLASS_FIRST_METHODS, Classifier, HandedClasses, Handovers, ParamStores, Ty,
    any_module_key, handed_to, outside_project, raw_attr_op, sees, untyped_key,
};

/// The name a store binds: one replacing the namespace or the class (`__dict__`, `__class__`)
/// stores every attribute, whichever spelling stores it.
fn replacing_all(name: AttrName<'_>) -> AttrName<'_> {
    let replaces = |n: &str| n == "__dict__" || n == "__class__";
    match name {
        AttrName::Named(n) if replaces(&n) => AttrName::Unknown,
        AttrName::OneOf(names) if names.iter().any(|n| replaces(n)) => AttrName::Unknown,
        name => name,
    }
}

fn finish_attr_op<'f>(op: AttrOp<'f>) -> Option<AttrOp<'f>> {
    match op {
        AttrOp::Store {
            obj,
            name,
            value,
            guarded,
        } => Some(AttrOp::Store {
            obj,
            name: replacing_all(name),
            value,
            guarded,
        }),
        op => Some(op),
    }
}

pub(crate) fn attr_op<'f, 'v>(
    kind: &'f InstKind,
    val: impl Fn(VarId) -> Option<&'v super::super::Val>,
    named: impl Fn(VarId) -> AttrName<'static>,
) -> Option<AttrOp<'f>> {
    finish_attr_op(raw_attr_op(kind, val, named)?)
}

/// [`attr_op`] for Advisory resolution under R1: skips non-module `__class__` stores and
/// deletions (including within finite `OneOf` name sets) before [`replacing_all`] widens
/// `__class__` to [`AttrName::Unknown`]. Project module `__class__` stores
/// (`sys.modules[__name__].__class__ = _Module`) remain tracked so `IMP107` reads `binds_unnamed`.
pub(in super::super) fn advisory_attr_op<'f, 'v>(
    kind: &'f InstKind,
    val: impl Fn(VarId) -> Option<&'v super::super::Val>,
    named: impl Fn(VarId) -> AttrName<'static>,
    is_module: impl Fn(VarId) -> bool,
) -> Option<AttrOp<'f>> {
    let drop_class = |obj: VarId, name: AttrName<'f>, allow_module: bool| -> Option<AttrName<'f>> {
        if allow_module && is_module(obj) {
            return Some(name);
        }
        match name {
            AttrName::Named(ref n) if n == "__class__" => None,
            AttrName::OneOf(mut names) => {
                names.retain(|n| n != "__class__");
                (!names.is_empty()).then_some(AttrName::OneOf(names))
            }
            name => Some(name),
        }
    };
    match raw_attr_op(kind, val, named)? {
        AttrOp::Store {
            obj,
            name,
            value,
            guarded,
        } => {
            let name = drop_class(obj, name, true)?;
            Some(AttrOp::Store {
                obj,
                name: replacing_all(name),
                value,
                guarded,
            })
        }
        AttrOp::Delete { obj, name } => {
            let name = drop_class(obj, name, false)?;
            Some(AttrOp::Delete { obj, name })
        }
        op => Some(op),
    }
}
use heki_ir::walk::{Budget, Closure, Def, FnShape, KeySet, Metered, Use, Visit, reach};
use heki_ir::{BuiltinKind, ConstLiteral, InstKind, IrFunction, ModuleIr, VarId};
use rustc_hash::{FxHashMap, FxHashSet};
use serde::{Deserialize, Serialize};
use std::cell::OnceCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

/// What holds the names a store binds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Namespace {
    Class,
    Module,
    /// The module a string names (`setattr(sys.modules[module_name], name, f)`): only a parameter
    /// is one ([`UnnamedStores::through_params`], [`UnnamedStores::looked_up_params`]).
    Named,
    /// Of what some object holds under a name the code computes (`getattr(obj, name)`): any
    /// class or module, where the object may be a module. Only a look-up gives it
    /// ([`UnnamedStores::looked_up`], [`UnnamedStores::looked_up_params`]).
    Member,
}

/// Where the name under which the code loads a module comes from ([`Objects::names`]).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) enum NameFrom {
    /// The project module the code names (`"pkg.api"`, `__name__`).
    Module(String),
    /// This parameter of the function.
    Param(VarId),
    /// An object, which says where it is from (`f.__module__`): any module.
    Object,
    /// A global or an import heki does not read: any module.
    Any,
    /// Any other value, a variable of an enclosing function and a name cut or built from another
    /// among them: a module some code hands on.
    Other,
}

/// What a module's code tells of the stores under a name heki cannot read whose receiver heki
/// does not know ([`super::StoresElsewhere::unnamed_stores`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnnamedStores {
    /// The own parameters of functions that are no methods it stores through, as `(function,
    /// position)`, with what the store may bind a name on: `cls` of `def install(cls, name):
    /// setattr(cls, name, f)`, and the parameter naming the module in
    /// `setattr(sys.modules[module_name], name, f)`.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub through_params: BTreeSet<(String, u8, Namespace)>,
    /// What any other receiver of one may be: an object some code handed on.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub untied: BTreeSet<Namespace>,
    /// What a receiver its code looks up may be: any class (`type(obj)`,
    /// `Base.__subclasses__()`, `getattr(module, name)`), or the module of any object
    /// (`sys.modules[f.__module__]`), which no code needs to hand on.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub looked_up: BTreeSet<Namespace>,
    /// The project modules it stores on under their names (`setattr(sys.modules["pkg.api"], name,
    /// f)`).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub tied: BTreeSet<String>,
    /// The project classes and modules, by fqn, its code hands on as values: passes to a call
    /// that does not only inspect them, returns, or keeps in a container, an attribute, or a
    /// default ([`Objects::hands_on`]).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub handed_on: BTreeSet<String>,
    /// The parameters of project functions a call hands the name of a project module, or the
    /// module's own object (`export(__name__, "fetch", f)`, `export("pkg.api", "fetch", f)`,
    /// `export(sys.modules[__name__], "fetch", f)`), as `(callee, position, module)`.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub module_params: BTreeSet<(String, u8, String)>,
    /// The parameters of project functions a call hands an object it looks up
    /// (`install(type(obj), "close")`), or the name of the module some object is from
    /// (`export(f.__module__, "fetch")`), as `(callee, position)`, with what it may be.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub looked_up_params: BTreeSet<(String, u8, Namespace)>,
    /// The globals it binds by name through its own module object, which no statement of it
    /// names (`sys.modules[__name__].fetch = f`).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub own_globals: BTreeSet<String>,
    /// The modules whose `__all__` it binds or changes through a module object or its namespace,
    /// by name, and [`ANY_MODULE`] for one heki does not know
    /// (`sys.modules[f.__module__].__all__.append(f.__name__)`,
    /// `f.__globals__["__all__"].append(f.__name__)`). Another module whose attribute it changes
    /// is in [`super::StoresElsewhere::globals`].
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub listing: BTreeSet<String>,
    /// It binds or changes the item `"__all__"` of a mapping heki does not know
    /// (`table["__all__"].append(name)`): data of the project, unless some code hands it the
    /// namespace of a module ([`Self::namespaces`]).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub lists_in_mapping: bool,
    /// The modules whose namespace its code hands on as a value (`add(f.__globals__, name)`,
    /// `return vars(module)`), by name, and [`ANY_MODULE`].
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub namespaces: BTreeSet<String>,
}

/// The name standing for any module in [`UnnamedStores::listing`] and
/// [`UnnamedStores::namespaces`]: no module's name is empty.
pub(super) const ANY_MODULE: &str = "";

impl UnnamedStores {
    pub(in super::super) fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    pub(super) fn extend(&mut self, other: Self) {
        self.through_params.extend(other.through_params);
        self.untied.extend(other.untied);
        self.looked_up.extend(other.looked_up);
        self.tied.extend(other.tied);
        self.handed_on.extend(other.handed_on);
        self.module_params.extend(other.module_params);
        self.looked_up_params.extend(other.looked_up_params);
        self.own_globals.extend(other.own_globals);
        self.listing.extend(other.listing);
        self.lists_in_mapping |= other.lists_in_mapping;
        self.namespaces.extend(other.namespaces);
    }
}

/// What an instruction does with an object it reads ([`Objects::kept`]).
enum Kept {
    /// It only inspects, calls, or names it.
    No,
    /// Other code gets it, or may read it later.
    Yes,
    /// A tuple or a list display holds it, whose readers decide (`isinstance(obj, (A, B))`,
    /// `Callable[[A], None]`).
    In(VarId),
}

/// The attributes giving a class, classes, or the classes of annotations of the object they are
/// read on.
const CLASS_ATTRIBUTES: &[&str] = &[
    "__annotations__",
    "__base__",
    "__bases__",
    "__class__",
    "__mro__",
];

/// The methods of a class object listing classes.
const CLASS_LISTING_METHODS: &[&str] = &["__subclasses__", "mro"];

/// The library functions giving classes no code hands them.
const CLASS_LOOKUPS: &[&str] = &[
    "builtins.globals",
    "inspect.getmembers",
    "typing.get_type_hints",
    "typing_extensions.get_type_hints",
];

/// The builtins whose result holds the items of their first argument.
pub(super) const ITERATING_BUILTINS: &[&str] = &[
    "builtins.dict",
    "builtins.enumerate",
    "builtins.iter",
    "builtins.list",
    "builtins.next",
    "builtins.reversed",
    "builtins.set",
    "builtins.sorted",
    "builtins.tuple",
];

/// The methods of a container whose result holds its items, or is one of them.
const ITEM_METHODS: &[&str] = &["copy", "get", "items", "pop", "values"];

/// The functions storing an attribute under the name they get.
const STORING_FUNCTIONS: &[&str] = &[
    "builtins.setattr",
    "builtins.object.__setattr__",
    "builtins.type.__setattr__",
];

/// A call by what it calls: the dotted name, the positional arguments, and the first of them
/// unpacked.
struct NamedCall<'f> {
    symbol: String,
    args: &'f [VarId],
    kwargs: &'f [(Option<String>, VarId)],
    star_from: Option<u8>,
}

/// The walks of [`Objects`] over the values of one function, each value expanded once: what a
/// value may be looked up as ([`Objects::looked_up`]), whether a display is handed on
/// ([`Objects::hands_on`]), and where the name of a module comes from ([`Objects::names`]).
pub(super) struct Walks {
    budget: Budget,
    looked_up: Closure<VarId, KeySet<Namespace>>,
    handed_on: Closure<VarId, bool>,
    names: Closure<VarId, KeySet<NameFrom>>,
    /// By the function or class object each closure makes, the values it holds otherwise than
    /// as a base or an annotation.
    held: OnceCell<FxHashMap<VarId, FxHashSet<VarId>>>,
}

impl Walks {
    pub fn of(f: &IrFunction) -> Self {
        Self {
            budget: Budget::of_function("heki_effect::resolver::stores::unnamed", f),
            looked_up: Closure::new(),
            handed_on: Closure::new(),
            names: Closure::new(),
            held: OnceCell::new(),
        }
    }
}

/// What the variables of a function tell of class and module objects, without inferring types.
pub(super) struct Objects<'a, 'f> {
    pub cx: &'a TypeCtx<'a>,
    pub f: &'f IrFunction,
    pub shape: &'a FnShape<'f>,
    pub walks: &'a Walks,
    /// The dotted name of the object a variable names.
    pub symbol: &'a dyn Fn(VarId) -> Option<String>,
}

impl<'f> Objects<'_, 'f> {
    fn defined(&self, value: VarId) -> Option<&'f InstKind> {
        let inst = self.shape.inst(self.shape.copy_root(value))?;
        Some(&inst.kind)
    }

    fn call(&self, kind: &'f InstKind) -> Option<NamedCall<'f>> {
        let (symbol, args, kwargs, star_from) = match kind {
            InstKind::Call {
                callee_var: Some(callee),
                args,
                kwargs,
                star_from,
                ..
            } => ((self.symbol)(*callee)?, args, kwargs, star_from),
            InstKind::MethodCall {
                recv,
                method,
                args,
                kwargs,
                star_from,
                ..
            } => (
                format!("{}.{method}", (self.symbol)(*recv)?),
                args,
                kwargs,
                star_from,
            ),
            _ => return None,
        };
        Some(NamedCall {
            symbol,
            args,
            kwargs,
            star_from: *star_from,
        })
    }

    /// Whether the instruction `reader` of `ir`'s function hands on the object `value` holds.
    pub fn hands_on(&self, ir: &ModuleIr, reader: &'f InstKind, value: VarId) -> bool {
        let display = match self.kept(ir, reader, value) {
            Kept::No => return false,
            Kept::Yes => return true,
            Kept::In(display) => display,
        };
        // An item, a loop, and an operator give what the display holds.
        let readers = |v: VarId| {
            self.shape.readers(v).iter().map(move |u| match *u {
                Use::Inst(block, i) => match &self.f.block(block).insts[i as usize].kind {
                    InstKind::Copy { dst, .. } if !self.f.is_class_body => Kept::In(*dst),
                    InstKind::SubscriptLoad { obj: of, .. }
                    | InstKind::MethodCall { recv: of, .. }
                        if *of == v =>
                    {
                        Kept::Yes
                    }
                    InstKind::MakeIter { .. } | InstKind::BinOp { .. } => Kept::Yes,
                    reader => self.kept(ir, reader, v),
                },
                _ => Kept::Yes,
            })
        };
        let next = |v: VarId, out: &mut Vec<VarId>| {
            out.extend(readers(v).filter_map(|k| match k {
                Kept::In(outer) => Some(outer),
                _ => None,
            }));
        };
        let own = |v: VarId| readers(v).any(|k| matches!(k, Kept::Yes));
        let Walks {
            budget, handed_on, ..
        } = self.walks;
        *(handed_on.ask(budget, display, own, next)).open_means(Rc::new(true))
    }

    fn kept(&self, ir: &ModuleIr, reader: &'f InstKind, value: VarId) -> Kept {
        // An operand is the callee, the receiver, or an argument.
        let passed = |called: VarId, args: &[VarId], kwargs: &[(Option<String>, VarId)]| {
            value != called || args.contains(&value) || kwargs.iter().any(|(_, a)| *a == value)
        };
        let inspected = || self.call(reader).is_some_and(|call| call.inspects(value));
        let kept = match reader {
            // A name of a class body is an attribute of the class; any other copy is read in
            // turn.
            InstKind::Copy { .. } => self.f.is_class_body,
            // A subscript names its index in a type expression (`dict[str, Client]`) or looks
            // it up, and an operator makes a union of it.
            InstKind::AttrLoad { .. }
            | InstKind::AttrDelete { .. }
            | InstKind::Compare { .. }
            | InstKind::BinOp { .. }
            | InstKind::UnaryOp { .. }
            | InstKind::Convert { .. }
            | InstKind::Format { .. }
            | InstKind::SubscriptLoad { .. }
            | InstKind::SubscriptDelete { .. }
            | InstKind::MakeIter { .. }
            | InstKind::IterNext { .. }
            | InstKind::CatchException { .. } => false,
            // A module-level name the declarations resolve names the object wherever it is read.
            InstKind::StoreGlobal { name, .. } => !matches!(
                self.cx.global(name).through_open(),
                Ty::Ref(_) | Ty::OneOf(_)
            ),
            InstKind::AttrStore { value: stored, .. } => *stored == value,
            InstKind::AllocBuiltin {
                dst,
                kind: BuiltinKind::Tuple | BuiltinKind::List,
                ..
            } => return Kept::In(*dst),
            // `super().__new__(cls)` makes an instance.
            InstKind::MethodCall {
                recv,
                method,
                args,
                kwargs,
                ..
            } => passed(*recv, args, kwargs) && method != "__new__" && !inspected(),
            InstKind::Call {
                callee_var,
                args,
                kwargs,
                ..
            } => callee_var.is_none_or(|c| passed(c, args, kwargs)) && !inspected(),
            InstKind::MakeClosure { dst, .. } => {
                (self.walks.held.get_or_init(|| self.held(ir)).get(dst))
                    .is_some_and(|held| held.contains(&value))
            }
            _ => true,
        };
        match kept {
            true => Kept::Yes,
            false => Kept::No,
        }
    }

    /// [`Walks::held`] of the function.
    fn held(&self, ir: &ModuleIr) -> FxHashMap<VarId, FxHashSet<VarId>> {
        let bases: FxHashSet<(VarId, VarId)> = ir
            .class_base_values(self.shape)
            .map(|b| (b.class, b.value))
            .collect();
        let closures = super::insts(self.f).filter_map(|inst| match &inst.kind {
            InstKind::MakeClosure { dst, captured, .. } => Some((*dst, captured, inst.span)),
            _ => None,
        });
        closures
            .map(|(dst, captured, span)| {
                let mut times: FxHashMap<VarId, usize> = FxHashMap::default();
                for v in captured {
                    *times.entry(*v).or_default() += 1;
                }
                let annotations = ir.annotation_values(self.f.id, captured, span);
                let based = captured.iter().collect::<FxHashSet<_>>();
                let bases = based.into_iter().filter(|v| bases.contains(&(dst, **v)));
                for v in annotations.iter().chain(bases) {
                    if let Some(n) = times.get_mut(v) {
                        *n = n.saturating_sub(1);
                    }
                }
                let held = times.into_iter().filter(|(_, n)| *n > 0);
                (dst, held.map(|(v, _)| v).collect())
            })
            .collect()
    }

    /// Whether `value` is one of [`STORING_FUNCTIONS`], read as itself or under another name of
    /// the module (`put = setattr`).
    pub fn stores_attributes(&self, value: VarId) -> bool {
        let may_be = match self.defined(value) {
            Some(InstKind::AttrLoad { attr, .. }) => attr == "__setattr__",
            Some(InstKind::LoadGlobal { name, .. } | InstKind::LoadName { name, .. }) => {
                name == "setattr" || self.cx.module.aliases.contains_key(name)
            }
            _ => false,
        };
        may_be && (self.symbol)(value).is_some_and(|s| STORING_FUNCTIONS.contains(&s.as_str()))
    }

    /// The class, by fqn, whose class object `value` is in one of its methods: `cls` of a class
    /// method or of one Python hands a class first, `type(self)`, or `self.__class__`. It may be
    /// the object of a subclass, whose MRO holds the class.
    pub fn own_class(&self, value: VarId) -> Option<String> {
        let class = self.f.owner_class_qualname.as_deref()?;
        let first = self.f.params.first()?.var;
        let is_first = |v: VarId| self.shape.copy_root(v) == first;
        let takes_class = CLASS_FIRST_METHODS.contains(&self.f.name.as_str())
            || (self.f).has_decorator(&["classmethod"], heki_ast::Branches::Any);
        let of_self = match self.defined(value) {
            Some(InstKind::AttrLoad { obj, attr, .. }) => attr == "__class__" && is_first(*obj),
            Some(kind @ InstKind::Call { .. }) => self.call(kind).is_some_and(|call| {
                call.symbol == "builtins.type" && matches!(call.args, [obj] if is_first(*obj))
            }),
            _ => takes_class && is_first(value),
        };
        let project = self.cx.project;
        of_self.then(|| project.canonical(&format!("{}.{class}", self.cx.module_name())))
    }

    /// The name under which `value` is read from `sys.modules` (`sys.modules[name]`,
    /// `sys.modules.get(name)`) or imported (`importlib.import_module(name)`).
    pub fn loaded_name(&self, value: VarId) -> Option<VarId> {
        let kind = self.defined(value)?;
        if let Some(call) = self.call(kind)
            && call.symbol == "importlib.import_module"
        {
            let named =
                |(k, v): &(Option<String>, VarId)| (k.as_deref() == Some("name")).then_some(*v);
            return (call.args.first().copied()).or_else(|| call.kwargs.iter().find_map(named));
        }
        let (modules, name) = match kind {
            InstKind::SubscriptLoad { obj, index, .. } => (*obj, *index),
            InstKind::MethodCall {
                recv, method, args, ..
            } if method == "get" => (*recv, *args.first()?),
            _ => return None,
        };
        self.is_loaded_modules(modules).then_some(name)
    }

    /// Whether `value` is `sys.modules`.
    pub fn is_loaded_modules(&self, value: VarId) -> bool {
        (self.symbol)(value).as_deref() == Some("sys.modules")
    }

    /// Whether `value` is the module's own `__name__`.
    pub fn names_itself(&self, value: VarId) -> bool {
        let def = self.shape.inst(self.shape.copy_root(value));
        self.cx.own_name(def) == Some(self.cx.module_name())
    }

    /// Whether `value` is the module's own object, `sys.modules[__name__]`.
    pub fn own_module(&self, value: VarId) -> bool {
        self.loaded_name(value)
            .is_some_and(|name| self.names_itself(name))
    }

    /// Whether `value` is the name of the module some object is from (`f.__module__`), which may
    /// be any.
    pub fn names_any_module(&self, value: VarId) -> bool {
        self.names(value).contains(&NameFrom::Object)
    }

    /// The project modules `value` is, read from `sys.modules` or imported, or whose names it
    /// gives.
    pub fn modules_given(&self, value: VarId) -> Vec<String> {
        let names = self.names(self.loaded_name(value).unwrap_or(value));
        let modules = names.iter().filter_map(|name| match name {
            NameFrom::Module(module) => Some(module.clone()),
            _ => None,
        });
        modules.collect()
    }

    /// Where `name`, under which the function loads a module, comes from, through copies,
    /// choices, loops, and the items of displays. Past the budget it may be any module's.
    pub fn names(&self, name: VarId) -> Rc<KeySet<NameFrom>> {
        let root = self.shape.copy_root(name);
        if matches!(self.shape.def(root), Def::Param) {
            return Rc::new(self.name_from(root).into_iter().collect());
        }
        let next = |v: VarId, out: &mut Vec<VarId>| {
            if let Def::Phi(block, i) = self.shape.def(v) {
                let phi = &self.f.block(block).phis[i as usize];
                out.extend(phi.incoming.iter().map(|(_, x)| *x));
                return;
            }
            match self.shape.inst(v).map(|i| &i.kind) {
                Some(
                    InstKind::Copy { src: from, .. }
                    | InstKind::IterNext { iter: from, .. }
                    | InstKind::MakeIter { iterable: from, .. }
                    | InstKind::SubscriptLoad { obj: from, .. },
                ) => out.push(*from),
                Some(InstKind::AllocBuiltin { elems, .. }) => out.extend(elems),
                _ => {}
            }
        };
        let own = |v: VarId| self.name_from(v).into_iter().collect();
        let Walks { budget, names, .. } = self.walks;
        (names.ask(budget, root, own, next))
            .open_means(Rc::new([NameFrom::Any].into_iter().collect()))
    }

    /// Where the name `value` holds comes from, when no other value gives it; `None` for one that
    /// does, and for a string naming no project module.
    fn name_from(&self, value: VarId) -> Option<NameFrom> {
        if binding::own_param(self.f, value).is_some() {
            return Some(NameFrom::Param(value));
        }
        if self.names_itself(value) {
            return Some(NameFrom::Module(self.cx.module_name().to_owned()));
        }
        let module = |name: &str| {
            let module = self.cx.project.module(name)?;
            Some(NameFrom::Module(module.module_name.clone()))
        };
        match self.shape.inst(value).map(|i| &i.kind) {
            None if matches!(self.shape.def(value), Def::Phi(..)) => None,
            Some(
                InstKind::Copy { .. }
                | InstKind::IterNext { .. }
                | InstKind::MakeIter { .. }
                | InstKind::SubscriptLoad { .. }
                | InstKind::AllocBuiltin { .. },
            ) => None,
            Some(InstKind::Const {
                literal: ConstLiteral::Str(name),
                ..
            }) => module(name),
            Some(InstKind::LoadGlobal { .. } | InstKind::Import { .. }) => {
                match (self.cx).str_constant_in(self.shape, value, &FxHashMap::default()) {
                    Some(name) => module(&name),
                    None => Some(NameFrom::Any),
                }
            }
            Some(InstKind::AttrLoad { attr, .. }) if attr == "__module__" => Some(NameFrom::Object),
            Some(kind)
                if self.call(kind).is_some_and(|call| {
                    call.symbol == "builtins.getattr"
                        && matches!(call.args, [_, name, ..]
                        if self.shape.str_const(self.shape.copy_root(*name)) == Some("__module__"))
                }) =>
            {
                Some(NameFrom::Object)
            }
            _ => Some(NameFrom::Other),
        }
    }

    /// What `value` may be when the function looks it up instead of getting it handed: a class
    /// read from an instance, from its base, from a module by a computed name or a listing, or
    /// from annotations, or a module by a name that may be any module's ([`NameFrom::Any`],
    /// [`NameFrom::Object`]). Followed through copies, choices, loops, and the items of what they
    /// read. Past the budget it may be either.
    pub fn looked_up(&self, value: VarId) -> Rc<KeySet<Namespace>> {
        let root = self.shape.copy_root(value);
        if matches!(self.shape.def(root), Def::Param) {
            return Rc::default();
        }
        let next = |v: VarId, out: &mut Vec<VarId>| {
            if !self.looks_up(v).is_empty() {
                return;
            }
            if let Def::Phi(block, i) = self.shape.def(v) {
                let phi = &self.f.block(block).phis[i as usize];
                out.extend(phi.incoming.iter().map(|(_, x)| *x));
                return;
            }
            let Some(kind) = self.shape.inst(v).map(|i| &i.kind) else {
                return;
            };
            out.extend(match kind {
                InstKind::Copy { src: from, .. }
                | InstKind::IterNext { iter: from, .. }
                | InstKind::MakeIter { iterable: from, .. }
                | InstKind::SubscriptLoad { obj: from, .. } => Some(*from),
                InstKind::MethodCall { recv, method, .. } => {
                    ITEM_METHODS.contains(&method.as_str()).then_some(*recv)
                }
                InstKind::Call { .. } => (self.call(kind))
                    .filter(|call| ITERATING_BUILTINS.contains(&call.symbol.as_str()))
                    .and_then(|call| call.args.first().copied()),
                _ => None,
            });
        };
        let own = |v: VarId| self.looks_up(v).iter().copied().collect();
        let Walks {
            budget, looked_up, ..
        } = self.walks;
        let either = [Namespace::Class, Namespace::Module];
        (looked_up.ask(budget, root, own, next)).open_means(Rc::new(either.into_iter().collect()))
    }

    fn looks_up(&self, value: VarId) -> &'static [Namespace] {
        const CLASS: &[Namespace] = &[Namespace::Class];
        const MODULE: &[Namespace] = &[Namespace::Module];
        if let Some(name) = self.loaded_name(value) {
            let names = self.names(name);
            let any = names.contains(&NameFrom::Any) || names.contains(&NameFrom::Object);
            return if any { MODULE } else { &[] };
        }
        let Some(kind) = self.shape.inst(value).map(|i| &i.kind) else {
            return &[];
        };
        let class = match kind {
            InstKind::AttrLoad { obj, attr, .. } if attr == "__dict__" => {
                return self.member_of(*obj);
            }
            InstKind::AttrLoad { attr, .. } => CLASS_ATTRIBUTES.contains(&attr.as_str()),
            InstKind::MethodCall { method, .. }
                if CLASS_LISTING_METHODS.contains(&method.as_str()) =>
            {
                true
            }
            _ => {
                let Some(call) = self.call(kind) else {
                    return &[];
                };
                match (call.symbol.as_str(), call.args) {
                    ("inspect.getmodule", _) => return MODULE,
                    ("builtins.type", [_]) => true,
                    ("builtins.getattr" | "builtins.vars", [of, ..]) => {
                        return self.member_of(*of);
                    }
                    (symbol, _) => CLASS_LOOKUPS.contains(&symbol),
                }
            }
        };
        if class { CLASS } else { &[] }
    }

    /// What an object read from `of` by a computed name may be: any class or module when `of` is
    /// a module the function names, imports, or reads from `sys.modules`, and
    /// [`Namespace::Member`] when it is an object the code does not name, other than a method's
    /// own.
    fn member_of(&self, of: VarId) -> &'static [Namespace] {
        const HELD: &[Namespace] = &[Namespace::Class, Namespace::Module];
        if self.loaded_name(of).is_some() {
            return HELD;
        }
        if let Some(named) = (self.symbol)(of) {
            let module = self.cx.project.module(&named).is_some();
            return if module { HELD } else { &[] };
        }
        let own = self.f.owner_class_qualname.is_some()
            && (self.f.params.first()).is_some_and(|p| p.var == self.shape.copy_root(of));
        if own { &[] } else { &[Namespace::Member] }
    }
}

impl NamedCall<'_> {
    /// Whether the call hands its argument `value` to no other code: it only names or inspects
    /// what it gets, `value` is the type of a `typing.cast`, or the object an attribute is bound
    /// on, which the facts of the stores read.
    fn inspects(&self, value: VarId) -> bool {
        let symbol = self.symbol.as_str();
        if STORING_FUNCTIONS.contains(&symbol) {
            return self.star_from.is_none() && self.args.get(2) != Some(&value);
        }
        symbol == "builtins.delattr"
            || crate::summary::names_only_symbol(symbol)
            || crate::ownership::handed_back(symbol, self.args, self.star_from)
                .is_some_and(|back| back != value)
    }
}

impl Classifier<'_, '_> {
    /// Whether `name` is one of a function `obj` has already: listed of the same object, or of
    /// the same class read again by name.
    pub(super) fn names_function(&self, name: &AttrName<'_>, obj: VarId) -> bool {
        let (root, ty) = (|v| self.s.shape.copy_root(v), |v| self.types.ty(v));
        let class = matches!(ty(obj), Some(Ty::Ref(c)) if self.cx.project.is_project_class(c));
        matches!(name, AttrName::FunctionOf(of)
            if root(*of) == root(obj) || class && ty(*of) == ty(obj))
    }
}

/// The project classes and modules, by fqn, a value of type `t` names.
pub(super) fn named_objects(project: &ProjectDecls, t: &Ty) -> Vec<String> {
    let t = t.through_open();
    let one = if let Ty::Ref(name) = t {
        Some(name)
    } else {
        None
    };
    let several = if let Ty::OneOf(names) = t {
        &names[..]
    } else {
        &[]
    };
    (one.into_iter().chain(several))
        .filter(|n| project.is_project_class(n) || project.module(n).is_some())
        .map(|n| project.canonical(n))
        .collect()
}

/// The project classes and modules production code may bind a name heki cannot read on, through
/// a receiver heki does not know ([`UnnamedStores`] of every module but the test modules).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub(super) struct UnnamedReach {
    /// By fqn: those some code gives such a store by name: a module it loads by name, and what a
    /// call hands the parameter stored through.
    tied: Metered<FxHashSet<String>, tables::UnnamedTied>,
    /// By fqn: the others such a store may reach.
    reached: Metered<FxHashSet<String>, tables::UnnamedReached>,
    /// By fqn: those some code hands on as a value.
    handed_on: Metered<FxHashSet<String>, tables::UnnamedHandedOn>,
    /// [`UnnamedStores::listing`] of every module, and the namespaces some code hands on where
    /// some code changes the `"__all__"` of a mapping heki does not know.
    listing: Metered<FxHashSet<String>, tables::UnnamedListing>,
    /// What a store reaches all of ([`UnnamedStores::looked_up`]).
    all: BTreeSet<Namespace>,
}

/// The key an answer about `fqn` notes: the fqn after an ampersand, which no fqn starts with.
fn reach_key(fqn: &str) -> String {
    format!("&{fqn}")
}

/// The same key for the stores reaching every class or every module: no fqn is empty.
const REACHES_ALL_KEY: &str = "&";

impl UnnamedReach {
    /// The keys whose answers differ in `after`.
    pub fn changes(&self, after: &Self, out: &mut BTreeSet<String>) {
        out.extend(names_in_one(&self.tied, &after.tied).map(|fqn| reach_key(fqn)));
        out.extend(names_in_one(&self.reached, &after.reached).map(|fqn| reach_key(fqn)));
        out.extend(names_in_one(&self.handed_on, &after.handed_on).map(|fqn| reach_key(fqn)));
        out.extend(names_in_one(&self.listing, &after.listing).map(|fqn| reach_key(fqn)));
        if self.all != after.all {
            out.insert(REACHES_ALL_KEY.to_owned());
        }
    }
}

/// What calls hand the parameters of project functions, as [`ProjectDecls::stores_elsewhere`]
/// joins it.
pub(super) struct HandedArguments<'g> {
    pub classes: &'g HandedClasses,
    pub modules: &'g HandedClasses,
    pub handovers: &'g Handovers,
    pub params: &'g ParamStores,
}

impl ProjectDecls {
    /// [`UnnamedReach`] of the project. A store through a parameter reaches the classes and the
    /// modules the calls hand it, along any chain of handovers; where a call may hand it anything
    /// else ([`Self::param_open`]), and through any other receiver heki does not know, it reaches
    /// each class or module some code hands on.
    pub(super) fn unnamed_reach(&self, handed: &HandedArguments<'_>) -> UnnamedReach {
        let mut tied: FxHashSet<String> = FxHashSet::default();
        let mut handed_on: FxHashSet<String> = FxHashSet::default();
        let mut listing: FxHashSet<String> = FxHashSet::default();
        let mut namespaces: FxHashSet<String> = FxHashSet::default();
        let mut lists_in_mapping = false;
        let mut all: BTreeSet<Namespace> = BTreeSet::new();
        let mut untied: BTreeSet<Namespace> = BTreeSet::new();
        let mut sites: BTreeMap<(String, u8), BTreeSet<Namespace>> = BTreeMap::new();
        let mut looked_up: BTreeSet<(String, u8, Namespace)> = BTreeSet::new();
        let mut given_modules: FxHashMap<(String, u8), Vec<&str>> = FxHashMap::default();
        for m in self.modules.values().filter(|m| !m.test_module) {
            let Some(stores) = m.stores_elsewhere.as_deref().map(|s| &s.unnamed_stores) else {
                continue;
            };
            for (f, k, on) in &stores.through_params {
                (sites.entry((self.canonical(f), *k)).or_default()).insert(*on);
            }
            for (f, k, on) in &stores.looked_up_params {
                looked_up.insert((self.canonical(f), *k, *on));
            }
            for (f, k, module) in &stores.module_params {
                let modules = (given_modules.entry((self.canonical(f), *k))).or_default();
                modules.push(module);
            }
            listing.extend(stores.listing.iter().cloned());
            lists_in_mapping |= stores.lists_in_mapping;
            namespaces.extend(stores.namespaces.iter().cloned());
            untied.extend(&stores.untied);
            all.extend(&stores.looked_up);
            tied.extend(stores.tied.iter().map(|c| self.canonical(c)));
            handed_on.extend(stores.handed_on.iter().map(|o| self.canonical(o)));
        }
        if lists_in_mapping {
            listing.extend(namespaces);
        }
        let budget = Budget::unmetered("heki_effect::resolver::ProjectDecls::unnamed_reach");
        let (classes, modules) = (Closure::new(), Closure::new());
        for (key, ons) in &sites {
            // The parameter, and those handed on to it.
            let mut giving: Vec<&(String, u8)> = Vec::new();
            let _ = reach::<_, ()>(
                &budget,
                [key],
                |k, out| out.extend(handed.handovers.get(k).into_iter().flatten().map(|h| h.0)),
                |k| {
                    giving.push(k);
                    Visit::Expand
                },
            );
            for on in ons {
                let (closure, got) = match on {
                    Namespace::Module | Namespace::Named => (&modules, handed.modules),
                    _ => (&classes, handed.classes),
                };
                let given = (got, handed.handovers);
                let objects = handed_to(closure, &budget, key, given, Some(Asker::Production));
                tied.extend(objects.iter().cloned());
                let reached = match on {
                    Namespace::Named => Namespace::Module,
                    on => *on,
                };
                let none = objects.is_empty() || objects.iter().any(|o| outside_project(self, o));
                if self.param_open(key, none, handed.params, handed.handovers) {
                    untied.insert(reached);
                }
                let given = |found: Namespace| {
                    (giving.iter()).any(|(f, k)| looked_up.contains(&(f.clone(), *k, found)))
                };
                if given(*on) || given(reached) {
                    all.insert(reached);
                }
                if reached == Namespace::Module {
                    let named = giving.iter().filter_map(|k| given_modules.get(*k));
                    tied.extend(named.flatten().map(|m| (*m).to_owned()));
                }
                if given(Namespace::Member) {
                    all.insert(Namespace::Member);
                }
            }
        }
        if all.remove(&Namespace::Member)
            && (all.contains(&Namespace::Module)
                || (handed_on.iter()).any(|o| self.namespace_of(o) == Namespace::Module))
        {
            all.extend([Namespace::Class, Namespace::Module]);
        }
        let reached = (handed_on.iter())
            .filter(|o| untied.contains(&self.namespace_of(o)))
            .cloned()
            .collect();
        UnnamedReach {
            tied: Metered::new(tied),
            reached: Metered::new(reached),
            handed_on: Metered::new(handed_on),
            listing: Metered::new(listing),
            all,
        }
    }

    fn namespace_of(&self, fqn: &str) -> Namespace {
        match self.module(fqn) {
            Some(_) => Namespace::Module,
            None => Namespace::Class,
        }
    }

    /// Whether production code gives the canonical project class or module `fqn` by name to a
    /// store under a name heki cannot read ([`UnnamedReach::tied`]), which may bind another
    /// object in place of one the object has.
    pub(in super::super) fn unnamed_tied_to(&self, fqn: &str) -> bool {
        self.read(|k| k.note(KeyKind::GrownGlobal, &reach_key(fqn)));
        self.elsewhere.unnamed_reach.tied.contains(fqn)
    }

    /// Whether production code may bind a name heki cannot read on the canonical project class or
    /// module `fqn`, through a receiver heki does not know ([`UnnamedReach`]): a name the object
    /// does not have otherwise, for a claim that it has none.
    pub(in super::super) fn unnamed_may_reach(&self, fqn: &str) -> bool {
        self.read(|k| k.note(KeyKind::GrownGlobal, &reach_key(fqn)));
        self.read(|k| k.note(KeyKind::GrownGlobal, REACHES_ALL_KEY));
        let reach = &self.elsewhere.unnamed_reach;
        self.unnamed_tied_to(fqn)
            || reach.reached.contains(fqn)
            || reach.all.contains(&self.namespace_of(fqn))
    }

    /// Whether production code may bind a global heki cannot name in the project module `m`
    /// through the module object: another module's code by the module's name, or any code through
    /// a receiver heki does not know ([`Self::unnamed_may_reach`]).
    pub(in super::super) fn binds_unnamed_global(&self, m: &ModuleDecls) -> bool {
        let module = m.module_name.as_str();
        self.read(|k| k.note(KeyKind::GrownGlobal, module));
        self.elsewhere.unnamed.contains_key(module) || self.unnamed_may_reach(module)
    }

    /// Whether production code may bind or change the `__all__` of the project module `m` through
    /// a module object ([`UnnamedStores::listing`]) or an import of it, so that it lists other
    /// names than the module's own statements give it.
    pub(in super::super) fn listing_changed(&self, m: &ModuleDecls) -> bool {
        let module = m.module_name.as_str();
        let all = format!("{module}.__all__");
        self.read(|k| k.note(KeyKind::GrownGlobal, &all));
        self.read(|k| k.note(KeyKind::GrownGlobal, &reach_key(module)));
        self.read(|k| k.note(KeyKind::GrownGlobal, REACHES_ALL_KEY));
        let listing = &self.elsewhere.unnamed_reach.listing;
        listing.contains(ANY_MODULE)
            || listing.contains(module)
            || self.elsewhere.globals.contains_key(&all)
            || self.handed_on_elsewhere(&all, Asker::Production)
            || (m.binds("__dir__")
                && !m.dir_is_new
                && self.handed_on_elsewhere(&format!("{module}.__dir__"), Asker::Production))
    }

    /// Whether production code heki reads may bind `name` in the project module `module` through
    /// the module object: another module by name (`pkg.fetch = f`), any code through a receiver
    /// that may be any module, or under a name heki cannot read where the code gives the module
    /// by name ([`Self::unnamed_tied_to`]).
    /// The module's own such stores decide [`ModuleDecls::binds_unnamed`]. A receiver typed with
    /// a library class ([`super::StoresElsewhere::untyped_on`]) may hold the module too, as an
    /// annotation binds nothing at run time.
    pub fn bound_after_module_body(&self, module: &str, name: &str) -> bool {
        let module = (self.module(module)).map_or(module, |m| m.module_name.as_str());
        self.read(|k| k.note(KeyKind::GrownGlobal, module));
        self.read(|k| k.note(KeyKind::GrownGlobal, &any_module_key(name)));
        self.read(|k| k.note(KeyKind::GrownGlobal, &untyped_key(name)));
        let stored = |by: Option<&Asker>| by.is_some_and(|by| sees(*by, Asker::Production));
        let on_library = self.elsewhere.untyped_on.get(name);
        let on_library =
            on_library.is_some_and(|on| on.values().any(|seen| stored(seen.any.as_ref())));
        self.rebound_elsewhere(&format!("{module}.{name}"), Asker::Production)
            || stored(self.elsewhere.any_module_globals.get(name))
            || ((stored(self.elsewhere.untyped_attrs.get(name)) || on_library)
                && self.handed_on_as_value(module))
            || self.elsewhere.unnamed.contains_key(module)
            || self.unnamed_tied_to(module)
    }

    /// Whether production code hands on the canonical project class or module `fqn` as a value
    /// ([`UnnamedStores::handed_on`]).
    fn handed_on_as_value(&self, fqn: &str) -> bool {
        self.read(|k| k.note(KeyKind::GrownGlobal, &reach_key(fqn)));
        self.elsewhere.unnamed_reach.handed_on.contains(fqn)
    }
}
