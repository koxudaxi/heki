//! The fields the generated constructor of a `typing.NamedTuple`, a stdlib `@dataclass`, or a
//! class a PEP 681 `dataclass_transform` builds binds ([`super::ClassDecl::init_fields`],
//! [`ProjectDecls::constructor_fields`]), and what an instance such a call makes holds in them
//! ([`crate::types::Args::Fields`]): the argument of each field's position or keyword, or its
//! default. Storing a field of a named tuple or a frozen dataclass raises (`AttributeError`,
//! `FrozenInstanceError`), so it holds that value while it lives, unless code stores it through
//! `object.__setattr__`, which the stores of its class show; a field of any other such class
//! holds it while no code of the project stores it ([`ProjectDecls::field_holds_given`]).

use super::binding::{self, Arguments, Bound};
use super::sentinels::{init_left_on, module_read, named_value};
use super::stores::{AttrName, AttrOp, attr_op};
use super::{
    Asker, CHA_CANDIDATE_LIMIT, CallableAnnotation, CallableSite, ClassBinding, FunctionDecl,
    KeyKind, ModuleDecls, NAMED_TUPLE_BASES, PLAIN_BASES, ProjectDecls, ReadOnlyKind, Symbol,
    TypeCtx, dataclass_args, decorator_parts, qualifiers, unquote,
};
use crate::ModuleInput;
use crate::infer::Inferred;
use crate::readonly::ContainerFamily;
use crate::types::Ty;
use heki_ir::walk::{Answer, Budget, FnShape, Visit, reach};
use heki_ir::{ConstLiteral, GlobalStores, InstKind, IrFunction, LastBindings, VarId};
use heki_kb::LiteralValue;
use rustc_hash::{FxHashMap, FxHashSet};
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet};

/// The owner of the budget of resolving the parameters the join names
/// ([`ProjectDecls::resolve_passed`]).
const OWNER: &str = "heki_effect::resolver::fields";

/// The owner of the walk over the modules a module's star imports read
/// ([`star_reached_outside`]).
const STAR_OWNER: &str = "heki_effect::resolver::fields::star_reached_outside";

/// The parameters the generated constructor of a class takes for its own fields, in order
/// ([`super::ClassDecl::init_fields`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InitFields {
    pub by: Generated,
    pub fields: Box<[InitField]>,
}

/// What generates the constructor of a class with [`InitFields`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Generated {
    /// `typing.NamedTuple`: the fields are the tuple's items, and storing one raises.
    NamedTuple,
    /// A stdlib `@dataclass`, whose constructor also takes the fields of its dataclass bases
    /// first; storing a field of a frozen one raises.
    Dataclass { frozen: bool },
    /// A PEP 681 `dataclass_transform` of the project, where one builds the class
    /// ([`ProjectDecls::constructor_fields`]): the constructor binds each field as a dataclass
    /// does (R8), keyword-only as the transform and the class say (`ProjectDecls::built`), and
    /// nothing guards a field against stores.
    Transform,
}

/// One field a generated constructor binds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InitField {
    pub name: Box<str>,
    /// Only a keyword binds it (`kw_only=True` on the class or the field, or after `KW_ONLY`).
    /// Of a class a transform builds, [`ProjectDecls::constructor_fields`] decides.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub kw_only: bool,
    pub default: FieldDefault,
    /// Of a class a transform builds, the field specifier call the class body binds the field
    /// to, which [`ProjectDecls::constructor_fields`] reads when the transform lists its callee.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub specifier: Option<Box<Specifier>>,
}

impl InitField {
    /// The keyword binding the field: its `alias=`, or its name.
    pub fn keyword(&self) -> &str {
        (self.specifier.as_ref())
            .and_then(|s| s.alias.as_deref())
            .unwrap_or(&self.name)
    }
}

/// A PEP 681 field specifier call (`model_field(default=noop, alias="hook")`) passed only the
/// keywords that say how the generated constructor binds the field.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Specifier {
    /// The callee, by the fqn its module gives it.
    pub callee: Box<str>,
    /// The `init=` literal it passes (`False` leaves the class without fields: never here).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub init: Option<bool>,
    /// The `kw_only=` literal it passes, which wins over the class's setting.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kw_only: Option<bool>,
    /// The `alias=` string literal it passes: the keyword binding the field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alias: Option<Box<str>>,
}

/// The literal defaults a field specifier's signature gives `init` and `kw_only`
/// ([`ProjectDecls::specifier_defaults`]).
#[derive(Debug, Clone, Copy, Default)]
struct OmittedFlags {
    init: Option<bool>,
    kw_only: Option<bool>,
}

/// The keywords of a field specifier call heki reads; any other (`converter=`) may change what
/// the field holds, so the class gets no fields.
const SPECIFIER_KEYWORDS: &[&str] = &[
    "default",
    "default_factory",
    "factory",
    "init",
    "kw_only",
    "alias",
];

/// What a field holds when the call binds nothing to it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum FieldDefault {
    /// It has no default: a call leaving it unbound raises `TypeError`.
    Required,
    /// `None`.
    None,
    /// The module-level name the class body binds it to, by the fqn its module gives it
    /// (`run: Callable[[], None] = noop`, `field(default=noop)`).
    Named(Box<str>),
    /// A literal, a display, or what a default factory makes: a value of no named object, and
    /// no descriptor the class would hold.
    Value,
    /// Any other value, which the class of a dataclass holds and which may be a descriptor that
    /// reading the field runs.
    Other,
}

/// [`super::ClassDecl::init_fields`] of the module's classes: a `NamedTuple` class, a
/// `@dataclass` that leaves `init` on, and a class a `dataclass_transform` of the project may
/// build ([`Generated::Transform`]), each defining none of the methods that would make or change
/// an instance otherwise (`__init__`, `__new__`, `__post_init__`, `__setattr__`) or hook its
/// reads (`__getattr__`, `__getattribute__`). A class statement under `if TYPE_CHECKING:` never
/// runs: where another statement of the class runs, the fields are that one's.
pub(super) fn init_fields(input: &ModuleInput<'_>, decls: &mut ModuleDecls) {
    let stores = GlobalStores::of(&input.ir.functions);
    let bodies = || input.ir.functions.iter().filter(|f| f.is_class_body);
    let runs = |body: &IrFunction| !input.semantic.in_type_checking(body.span.start);
    let running: FxHashSet<&str> = (bodies().filter(|b| runs(b)))
        .map(|b| b.qualname.as_str())
        .collect();
    let found: Vec<(String, InitFields, Vec<CallableAnnotation>)> = bodies()
        .filter(|body| runs(body) || !running.contains(body.qualname.as_str()))
        .filter_map(|body| {
            let (fields, callable) = class_fields(body, decls, &stores)?;
            Some((body.qualname.clone(), fields, callable))
        })
        .collect();
    // The `Callable[[A, B], R]` fields of the definition whose fields the class keeps.
    let mut callable_fields = BTreeMap::new();
    for (qualname, fields, callable) in found {
        if let Some(c) = decls.classes.get_mut(&qualname) {
            c.init_fields = Some(Box::new(fields));
            callable_fields.insert(qualname, callable);
        }
    }
    decls.add_callable_annotations(callable_fields.into_values().flatten());
    init_params(input, decls);
}

/// [`super::ClassDecl::init_params`] of the module's classes: each store through `self` in
/// `__init__`, by attribute; an attribute counts when its one such store runs on every path
/// that returns and binds a parameter's value as passed. The stores of other code join in
/// where the construction join reads it ([`field_values`]).
fn init_params(input: &ModuleInput<'_>, decls: &mut ModuleDecls) {
    let mut found: BTreeMap<&str, BTreeMap<&str, Option<u8>>> = BTreeMap::new();
    // Every attribute name the module stores (or deletes) through some receiver, with the
    // count of such stores: an `__init__` store of a parameter is the only one when its name
    // counts once.
    let mut stored: FxHashMap<&str, usize> = FxHashMap::default();
    for inst in (input.ir.functions.iter()).flat_map(|f| f.blocks.iter().flat_map(|b| &b.insts)) {
        if let InstKind::AttrStore { attr, .. } | InstKind::AttrDelete { attr, .. } = &inst.kind {
            *stored.entry(attr.as_str()).or_default() += 1;
        }
    }
    let inits = (input.ir.functions.iter())
        .filter(|f| !f.is_class_body && !f.is_module_body && f.name == "__init__")
        .filter(|f| !f.has_decorator(&["staticmethod", "classmethod"], heki_ast::Branches::Any));
    for f in inits {
        let (Some(class), Some(receiver)) = (f.owner_class_qualname.as_deref(), f.params.first())
        else {
            continue;
        };
        let shape = FnShape::new(f);
        let last = LastBindings::of(&shape);
        let receivers = super::self_aliases(f, receiver.var);
        let stores = found.entry(class).or_default();
        let insts = (f.blocks.iter()).flat_map(|b| b.insts.iter().map(move |i| (b.id, i)));
        for (block, inst) in insts {
            let InstKind::AttrStore { obj, attr, value } = &inst.kind else {
                continue;
            };
            if !receivers.contains(obj) {
                continue;
            }
            let root = shape.copy_root(*value);
            // A store on one branch leaves the attribute to the class or a base on the others.
            let param = last
                .always_runs(&shape, block)
                .then(|| (f.params.iter().skip(1)).position(|p| p.var == root))
                .flatten()
                .filter(|&i| !f.params[i + 1].is_vararg && !f.params[i + 1].is_kwarg);
            let at = param.and_then(|i| u8::try_from(i + 1).ok());
            match stores.entry(attr.as_str()) {
                Entry::Vacant(e) => {
                    e.insert(at);
                }
                Entry::Occupied(mut e) => {
                    e.insert(None);
                }
            }
        }
    }
    for (class, stores) in found {
        let params: Box<[(Box<str>, u8)]> = (stores.into_iter())
            .filter_map(|(attr, at)| Some((Box::from(attr), at?)))
            .collect();
        if let Some(c) = decls.classes.get_mut(class)
            && !params.is_empty()
        {
            c.init_alone = (params.iter())
                .filter(|(attr, _)| stored.get(&**attr) == Some(&1))
                .map(|(attr, _)| attr.clone())
                .collect();
            c.init_params = params;
        }
    }
}

/// The methods whose definition in the class makes its constructor bind something other than
/// its fields, or its instances hold something else in them.
const CONSTRUCTION_HOOKS: &[&str] = &[
    "__init__",
    "__new__",
    "__post_init__",
    "__setattr__",
    "__getattr__",
    "__getattribute__",
];

/// The fields of the class whose body is `body`, when a generated constructor binds them
/// ([`init_fields`]).
fn class_fields(
    body: &IrFunction,
    decls: &ModuleDecls,
    stores: &GlobalStores<'_>,
) -> Option<(InitFields, Vec<CallableAnnotation>)> {
    let resolve = |name: &str| decls.resolve_dotted(name, true);
    let class = decls.classes.get(&body.qualname)?;
    let named_tuple = class
        .bases
        .iter()
        .any(|b| NAMED_TUPLE_BASES.contains(&b.as_str()));
    let decorator = (body.decorators.iter()).find_map(|d| dataclass_args(d, &resolve));
    let mut kw_only = false;
    let by = match (named_tuple, decorator) {
        (true, None) => Generated::NamedTuple,
        (false, Some(args)) => {
            // `init` left on: no `init=` other than `True`, and without one no `**` mapping.
            if args.flag("init", true) != Some(true) {
                return None;
            }
            kw_only = args.flag("kw_only", false)?;
            Generated::Dataclass {
                frozen: args.flag("frozen", false) == Some(true),
            }
        }
        // Which decorator, base or metaclass carries a transform, and so whether the fields are
        // keyword-only, only the project decides.
        (false, None) if may_be_transformed(class, body) => {
            let init_on = (body.decorators.iter()).all(|d| init_left_on(decorator_parts(d).1))
                && class.init_keyword.or(Some(true)) == Some(true);
            if !init_on {
                return None;
            }
            Generated::Transform
        }
        _ => return None,
    };
    if CONSTRUCTION_HOOKS
        .iter()
        .any(|m| class.members.contains(*m))
    {
        return None;
    }
    let shape = FnShape::new(body);
    let mut bound: FxHashMap<&str, Vec<VarId>> = FxHashMap::default();
    for inst in body.blocks.iter().flat_map(|b| &b.insts) {
        if let Some(name) = inst.kind.dst().and_then(|d| body.var_name(d)) {
            let value = match &inst.kind {
                InstKind::Copy { src, .. } => Some(*src),
                _ => None,
            };
            bound.entry(name).or_default().extend(value);
        }
    }
    let mut fields: Vec<InitField> = Vec::new();
    let mut callable = Vec::new();
    for ann in &body.local_annotations {
        if ann.target.contains('.') {
            continue;
        }
        let (q, _) = qualifiers(&ann.annotation, &resolve);
        if q.class_var {
            continue;
        }
        if q.pseudo_field {
            // The fields after `_: KW_ONLY` take keywords only; an `InitVar` is a parameter
            // that is no field.
            let text = unquote(&ann.annotation).trim();
            let sentinel = resolve(text).as_deref() == Some("dataclasses.KW_ONLY");
            if !matches!(by, Generated::Dataclass { .. }) || !sentinel {
                return None;
            }
            kw_only = true;
            continue;
        }
        if fields.iter().any(|f| *f.name == *ann.target) {
            return None;
        }
        let values = bound
            .get(ann.target.as_str())
            .map_or(&[][..], Vec::as_slice);
        let (default, field_kw_only, specifier) = match values {
            [] if bound.contains_key(ann.target.as_str()) => return None,
            [] => (FieldDefault::Required, false, None),
            [value] => field_value(&shape, *value, decls, stores, by)?,
            _ => return None,
        };
        fields.push(InitField {
            name: ann.target.as_str().into(),
            kw_only: kw_only || field_kw_only,
            default,
            specifier,
        });
        if let Some(classes) = decls.callable_classes(&ann.annotation) {
            callable.push(CallableAnnotation {
                site: CallableSite::Field,
                owner: body.qualname.as_str().into(),
                name: ann.target.as_str().into(),
                classes,
            });
        }
    }
    let fields = InitFields {
        by,
        fields: fields.into_boxed_slice(),
    };
    Some((fields, callable))
}

/// Whether a `dataclass_transform` may build the class `class` (whose body is `body`): it has
/// a decorator, a base other than the plain ones, or a metaclass, or carries a transform for the
/// classes deriving from it. A protocol, which makes no instances, is told only across modules
/// ([`ProjectDecls::constructor_fields`]).
fn may_be_transformed(class: &super::ClassDecl, body: &IrFunction) -> bool {
    let based = (class.bases.iter()).any(|b| !PLAIN_BASES.contains(&b.as_str()));
    !body.decorators.is_empty() || based || class.metaclass.is_some() || class.transform.is_some()
}

/// The default of a field whose class body binds it to `value`, and whether a field
/// specifier makes it keyword-only (`field(kw_only=True)`). `None` for a field the constructor
/// does not take (`field(init=False)`) or a specifier heki does not read. A class a transform
/// builds takes its own specifiers, which may drop, rename, reorder or convert the parameter: a
/// field bound to any call is one ([`Specifier`]), whose callee the transform must list.
fn field_value(
    shape: &FnShape<'_>,
    value: VarId,
    decls: &ModuleDecls,
    stores: &GlobalStores<'_>,
    by: Generated,
) -> Option<(FieldDefault, bool, Option<Box<Specifier>>)> {
    let root = shape.inst(shape.copy_root(value)).map(|i| &i.kind);
    let (callee, args, kwargs, star_from) = match root {
        Some(InstKind::Call {
            callee,
            args,
            kwargs,
            star_from,
            ..
        }) => (decls.resolve_dotted(callee, true), args, kwargs, star_from),
        // `fields.model_field(...)`, `pkg.fields.model_field(...)`: a function of a module.
        Some(InstKind::MethodCall {
            recv,
            method,
            args,
            kwargs,
            star_from,
            ..
        }) => (
            module_function(shape, *recv, method, decls),
            args,
            kwargs,
            star_from,
        ),
        _ => {
            let default = default_of(shape, value, decls, stores);
            let read = by != Generated::Transform || default != FieldDefault::Other;
            return read.then_some((default, false, None));
        }
    };
    let transformed = by == Generated::Transform;
    let dataclass_field = callee.as_deref() == Some("dataclasses.field");
    if !transformed && !dataclass_field {
        return Some((default_of(shape, value, decls, stores), false, None));
    }
    if matches!(by, Generated::NamedTuple) || !args.is_empty() || star_from.is_some() {
        return None;
    }
    let keyword = |key: &str| {
        kwargs
            .iter()
            .find_map(|(k, v)| (k.as_deref() == Some(key)).then_some(*v))
    };
    let flag = |key: &str| match keyword(key) {
        None => Some(None),
        Some(v) => shape.bool_const(v).map(Some),
    };
    let named = kwargs.iter().all(|(k, _)| {
        k.as_deref()
            .is_some_and(|k| !transformed || SPECIFIER_KEYWORDS.contains(&k))
    });
    let (init, kw_only) = (flag("init")?, flag("kw_only")?);
    if !named || init == Some(false) {
        return None;
    }
    // `factory` is the PEP 681 name of `default_factory`.
    let factory = keyword("default_factory").or(keyword("factory").filter(|_| transformed));
    let default = match (keyword("default"), factory) {
        (Some(default), _) => default_of(shape, default, decls, stores),
        (None, Some(_)) => FieldDefault::Value,
        (None, None) => FieldDefault::Required,
    };
    if !transformed {
        return Some((default, kw_only == Some(true), None));
    }
    let alias = match keyword("alias") {
        Some(v) => Some(shape.str_const(v)?.into()),
        None => None,
    };
    let specifier = Specifier {
        callee: callee?.into(),
        init,
        kw_only,
        alias,
    };
    Some((default, false, Some(Box::new(specifier))))
}

/// The fqn of the function `method` of the module the global `recv` (a name or an attribute
/// chain of one) an import binds names (`fields.model_field`, `pkg.fields.model_field`). Whether
/// that is a module, and the function a project one, is for the readers of the fqn to say.
fn module_function(
    shape: &FnShape<'_>,
    recv: VarId,
    method: &str,
    decls: &ModuleDecls,
) -> Option<String> {
    let mut attrs = Vec::new();
    let mut at = recv;
    while let Some(InstKind::AttrLoad { obj, attr, .. }) =
        shape.inst(shape.copy_root(at)).map(|i| &i.kind)
    {
        attrs.push(attr.as_str());
        at = *obj;
    }
    let mut fqn = decls.fixed_import(module_read(shape, at)?)?.clone();
    for part in attrs.iter().rev().copied().chain([method]) {
        fqn.push('.');
        fqn.push_str(part);
    }
    Some(fqn)
}

/// What a field defaulting to `value` holds: `None`, a module-level name, a literal or a
/// display, or another value.
fn default_of(
    shape: &FnShape<'_>,
    value: VarId,
    decls: &ModuleDecls,
    stores: &GlobalStores<'_>,
) -> FieldDefault {
    match shape.inst(shape.copy_root(value)).map(|i| &i.kind) {
        Some(InstKind::Const {
            literal: ConstLiteral::None,
            ..
        }) => return FieldDefault::None,
        Some(
            InstKind::Const { .. } | InstKind::AllocBuiltin { .. } | InstKind::DictLiteral { .. },
        ) => {
            return FieldDefault::Value;
        }
        _ => {}
    }
    match named_value(shape, value, decls, stores) {
        Some(name) => FieldDefault::Named(name.into()),
        None => FieldDefault::Other,
    }
}

impl ProjectDecls {
    /// The fields calling exactly the class `class` binds, in the order its positions bind
    /// them, the keyword-only ones after them: a `NamedTuple` class's own, or those of a
    /// dataclass and its dataclass bases, or of a class a `dataclass_transform` builds
    /// (`ProjectDecls::built`) and its bases it builds, a base's first and a field the class declares
    /// again keeping the base's place ([`super::ClassDecl::init_fields`]). Each class's own
    /// fields are keyword-only as its own setting says, a base's whatever the class's. The class
    /// carrying a transform for the classes deriving from it adds no fields, and has none of its
    /// own. A field bound to a field specifier call ([`Specifier`]) is one where the transform
    /// building its class lists the callee: its `kw_only=` wins over the class's setting, and its
    /// `alias=` is the keyword binding it. `None` when another constructor runs: a base that is
    /// no such class or plain base, or a metaclass other than one carrying the transform
    /// ([`Self::metaclass_runs_code`]); when whether a built class's fields are keyword-only is
    /// not known; for a specifier the transform does not list, whose signature heki does not read
    /// or leaves the field out of the constructor ([`Self::specifier_defaults`]), or two fields
    /// one keyword binds;
    /// and for a protocol, which makes no instances.
    pub(crate) fn constructor_fields(&self, class: &str) -> Option<Vec<Cow<'_, InitField>>> {
        let class = self.canonical(class);
        self.read(|k| k.note(KeyKind::ClassFact, &class));
        let decl = self.class(&class)?;
        let own = decl.init_fields.as_deref()?;
        let unbuilt = own.by == Generated::Transform && !self.built.contains_key(&class);
        if self.metaclass_runs_code(decl) || unbuilt || self.is_protocol(&class) {
            return None;
        }
        if own.by == Generated::NamedTuple {
            let plain = decl
                .bases
                .iter()
                .all(|b| PLAIN_BASES.contains(&self.canonical(b).as_str()));
            return plain.then(|| own.fields.iter().map(Cow::Borrowed).collect());
        }
        let mut out: Vec<Cow<'_, InitField>> = Vec::new();
        for c in self.mro(&class).iter().rev() {
            if PLAIN_BASES.contains(&c.as_str()) && !NAMED_TUPLE_BASES.contains(&c.as_str()) {
                continue;
            }
            self.read(|k| k.note(KeyKind::ClassFact, c));
            let d = self.class(c)?;
            let fields = d.init_fields.as_deref()?;
            let joins = match (own.by, fields.by) {
                (Generated::Dataclass { .. }, Generated::Dataclass { .. }) => true,
                (Generated::Transform, Generated::Transform) => {
                    self.built.contains_key(c.as_str())
                        || d.transform.is_some() && fields.fields.is_empty()
                }
                _ => false,
            };
            if !joins || self.metaclass_runs_code(d) {
                return None;
            }
            let built = match fields.by {
                Generated::Transform if !fields.fields.is_empty() => Some(self.built.get(c)?),
                _ => None,
            };
            for f in &fields.fields {
                let f = match built {
                    Some(built) => {
                        let (mut init, mut kw_only) = (None, None);
                        if let Some(s) = f.specifier.as_deref() {
                            let callee = self.canonical(&s.callee);
                            if built.field_specifiers.binary_search(&callee).is_err() {
                                return None;
                            }
                            let omitted = self.specifier_defaults(&callee)?;
                            init = s.init.or(omitted.init);
                            kw_only = s.kw_only.or(omitted.kw_only);
                        }
                        if init == Some(false) {
                            return None;
                        }
                        let kw_only = match kw_only {
                            Some(kw_only) => kw_only,
                            None => built.kw_only?,
                        };
                        if kw_only == f.kw_only {
                            Cow::Borrowed(f)
                        } else {
                            Cow::Owned(InitField {
                                kw_only,
                                ..f.clone()
                            })
                        }
                    }
                    None => Cow::Borrowed(f),
                };
                match out.iter_mut().find(|o| o.name == f.name) {
                    Some(o) => *o = f,
                    None => out.push(f),
                }
            }
        }
        let mut keywords: Vec<&str> = out.iter().map(|f| f.keyword()).collect();
        keywords.sort_unstable();
        if keywords.windows(2).any(|w| w[0] == w[1]) {
            return None;
        }
        let (positional, keyword): (Vec<_>, Vec<_>) = out.into_iter().partition(|f| !f.kw_only);
        Some(positional.into_iter().chain(keyword).collect())
    }

    /// What the signature of the field specifier `callee` makes of a call omitting `init=` or
    /// `kw_only=`: the `True` / `False` literal default of its parameter of that name, as PEP 681
    /// lets a signature say (else the field is a parameter, keyword-only as the class says).
    /// `None` where heki does not read the signature: a project function with `typing.overload`
    /// signatures (the one a call matches decides), definitions that differ or have other
    /// literal `init` / `kw_only` defaults ([`FunctionDecl::flag_defaults_differ`]), a decorator
    /// that may replace it, or a method (a specifier called through a class or an object); a class; and a callable outside the project other than
    /// `dataclasses.field`, whose `kw_only` default is no literal.
    fn specifier_defaults(&self, callee: &str) -> Option<OmittedFlags> {
        let decl = match self.symbol(callee) {
            Symbol::Function(_, decl) => decl,
            Symbol::External if callee == "dataclasses.field" => {
                return Some(OmittedFlags::default());
            }
            _ => return None,
        };
        if decl.overloaded
            || decl.definitions_differ
            || decl.flag_defaults_differ
            || decl.is_method
            || !decl.called_as_defined
        {
            return None;
        }
        let literal = |name: &str| {
            let at = decl.keyword_param(name)?;
            let (_, fact) = (decl.defaults.iter()).find(|(i, _)| usize::from(*i) == at)?;
            match fact.literal {
                Some(LiteralValue::Bool(flag)) => Some(flag),
                _ => None,
            }
        };
        Some(OmittedFlags {
            init: literal("init"),
            kw_only: literal("kw_only"),
        })
    }

    /// Whether an instance of exactly the class `class` holds in its field `attr` what the call
    /// constructing it bound ([`Self::constructor_fields`]): the field is one; along the MRO,
    /// every class binding the name binds it as a field of its own, to a default that is no
    /// descriptor reading it would run (a named tuple's fields are its items whatever their
    /// defaults); no code of the class's module stores it on an instance of such a class
    /// (through `object.__setattr__`, which a plain store would not get past) or stores
    /// attributes heki cannot name there, and, of a frozen dataclass, no code of another module
    /// stores it that way through a receiver of a class along the MRO or of no class heki knows
    /// ([`Self::attr_stored_past_guard`]; a named tuple's field refuses every store); no module binds it on a class; and reading it runs no
    /// hook. Where a plain store does get past (the class is no named tuple and no frozen
    /// stdlib dataclass: a transform's decorator is not known to guard its fields), no code of
    /// the project stores the field at all ([`Self::stored_outside_constructor`]).
    pub(crate) fn field_holds_given(&self, class: &str, attr: &str) -> bool {
        self.field_binds(class, attr, OtherStores::None) || self.init_holds_given(class, attr)
    }

    /// [`Self::field_holds_given`], where `others` says which stores outside the constructor
    /// leave the field what a construction bound.
    fn field_binds(&self, class: &str, attr: &str, others: OtherStores) -> bool {
        let class = self.canonical(class);
        let is_field = self
            .constructor_fields(&class)
            .is_some_and(|fields| fields.iter().any(|f| &*f.name == attr));
        if !is_field || self.field_read_runs_hook(&class, attr) {
            return false;
        }
        let by = (self.class(&class).and_then(|d| d.init_fields.as_deref())).map(|f| f.by);
        // A named tuple's field is a descriptor refusing every store, and its instance has no
        // namespace; `object.__setattr__` gets past a frozen dataclass's `__setattr__`.
        let past_guard_changes = by == Some(Generated::Dataclass { frozen: true });
        let guarded = past_guard_changes || by == Some(Generated::NamedTuple);
        let rejected = match others {
            OtherStores::None if past_guard_changes => {
                self.attr_stored_past_guard(attr)
                    || (self.mro(&class).iter())
                        .any(|c| self.attr_stored_elsewhere_past_guard(c, attr))
            }
            OtherStores::None if guarded => false,
            OtherStores::None => self.stored_outside_constructor(&class, attr),
            OtherStores::Joined => self.attr_stored_untyped(attr),
        };
        if rejected {
            return false;
        }
        self.mro(&class).iter().all(|c| {
            self.read(|k| k.note(KeyKind::ClassFact, c));
            let Some(d) = self.class(c) else {
                return true;
            };
            let binding_is_field = || {
                d.init_fields.as_deref().is_some_and(|own| {
                    own.fields.iter().any(|f| {
                        &*f.name == attr
                            && (own.by == Generated::NamedTuple
                                || self.default_runs_nothing(&f.default))
                    })
                })
            };
            // A store on the class object goes through a receiver of no class heki knows.
            let stored = others == OtherStores::None
                && (d.rebound_attrs.contains(attr) || self.attr_store(c, d, attr).is_some());
            (!d.members.contains(attr) || !d.properties.contains(attr) && binding_is_field())
                && !stored
                && !self.stores_any_attr(c, d)
                // Built once for every reader of the declarations: asks as production code.
                && !self.rebound_elsewhere(&format!("{c}.{attr}"), super::Asker::Production)
        })
    }

    /// Whether reading the field `attr` on an instance of `class` may run a hook
    /// ([`super::AttrRead::runs_hook`]), where a metaclass carrying the transform that builds
    /// the class installs no descriptor for it ([`Self::metaclass_runs_code`]).
    fn field_read_runs_hook(&self, class: &str, attr: &str) -> bool {
        let read = self.attr_read(class, attr);
        let metaclass_runs_code = || {
            (self.value_classes(class).iter())
                .any(|c| self.class(c).is_some_and(|d| self.metaclass_runs_code(d)))
        };
        read.getattribute || read.custom_metaclass && metaclass_runs_code()
    }

    /// Whether code of the project other than the constructor may store `attr` on an instance
    /// of exactly `class`, beyond the stores of an attribute without a declared type that
    /// [`Self::field_holds_given`] reads from each class along the MRO ([`Self::attr_store`]):
    /// a store through a receiver of no class heki knows (or a deletion, where the class binds
    /// the name at class level), through a receiver of a class along the MRO in another module, or in its module of an attribute it declares a type for
    /// (`Callable[...]`, [`super::ClassDecl::annotated_stores`]).
    pub(super) fn stored_outside_constructor(&self, class: &str, attr: &str) -> bool {
        let deleted_untyped = || {
            self.attr_deleted_untyped(attr) && self.class_binding(class, attr) != ClassBinding::None
        };
        self.attr_stored_untyped(attr)
            || deleted_untyped()
            || self.mro(class).iter().any(|c| {
                self.read(|k| k.note(KeyKind::ClassFact, c));
                self.attr_stored_elsewhere(c, attr)
                    || (self.class(c)).is_some_and(|d| {
                        (d.annotated_stores.binary_search_by(|a| (**a).cmp(attr))).is_ok()
                    })
            })
    }

    /// Whether a dataclass whose field defaults to `default` holds no descriptor of the field
    /// that reading it on an instance would run: none, `None`, a literal, a display, a default
    /// factory's result, or a project function or class, which no instance's own value is
    /// read through.
    fn default_runs_nothing(&self, default: &FieldDefault) -> bool {
        match default {
            FieldDefault::Required | FieldDefault::None | FieldDefault::Value => true,
            FieldDefault::Named(name) => matches!(
                self.symbol(&self.object_named(name, super::Asker::Production)),
                super::Symbol::Function(..) | super::Symbol::Class(_)
            ),
            FieldDefault::Other => false,
        }
    }
}

/// Which stores of a field outside the constructor [`ProjectDecls::field_binds`] lets past.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OtherStores {
    /// None: the field holds what the construction in view bound.
    None,
    /// Those whose values join what the constructions bind ([`FieldValues::held`]): every
    /// store through a receiver of a class heki knows.
    Joined,
}

/// What a module's calls bind to the fields of the instances they make
/// ([`super::ModuleDecls::field_values`]), by the class the call makes (or may make a subclass
/// of), then the field. A copy of an object of unknown class, or a call of a callee of unknown
/// value, binds under [`ANY_CLASS`] the fields it names, or [`ANY_FIELD`] when it unpacks them.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FieldValues {
    /// Of a read-only container field: whether a value bound there may be changed in place.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub bound: BTreeMap<String, BTreeMap<Box<str>, Changeable>>,
    /// Of an attribute of a private class that its constructor binds to an argument
    /// ([`HeldParam`]): the objects the module's constructions and other stores bind there
    /// ([`Values::other_stores`]); [`ANY_FIELD`] `Open` for a class a public name of the module
    /// binds ([`reached_outside`]).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub held: BTreeMap<String, BTreeMap<Box<str>, BoundObjects>>,
    /// What the module's calls pass for the parameters of project functions whose calls the
    /// join reads ([`ProjectDecls::bound_params`]), by the function's fqn, then the position;
    /// [`ANY_PARAM`] `Open` for a function the module may call where heki does not see it (a
    /// reference other than a call's callee, a public name of a public module bound to it, a
    /// call through a receiver of unknown class, `getattr` with a computed name).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub passed: BTreeMap<String, BTreeMap<u8, BoundObjects>>,
}

/// The objects the calls of the project bind to one attribute, as far as calling it runs them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum BoundObjects {
    /// The named objects (functions, classes) by fqn, and the parameters of project functions
    /// (by fqn and position) whose arguments the values are, which the join replaces with what
    /// every call passes there ([`ProjectDecls::joined_field_values`]); `None`, which a call
    /// cannot run, adds none.
    Named {
        names: BTreeSet<Box<str>>,
        #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
        params: Params,
    },
    /// A value of no named object, or one heki does not see.
    Open,
}

impl BoundObjects {
    /// No object: what `None` or a call raising `TypeError` binds.
    fn nothing() -> Self {
        Self::of(BTreeSet::new())
    }

    fn of(names: BTreeSet<Box<str>>) -> Self {
        Self::Named {
            names,
            params: BTreeSet::new(),
        }
    }

    fn join(&mut self, other: BoundObjects) {
        match (&mut *self, other) {
            (BoundObjects::Open, _) => {}
            (_, BoundObjects::Open) => *self = BoundObjects::Open,
            (
                BoundObjects::Named { names, params },
                BoundObjects::Named {
                    names: more,
                    params: more_params,
                },
            ) => {
                names.extend(more);
                params.extend(more_params);
            }
        }
    }

    /// The parameters whose arguments the value is; `None` for an open value.
    fn params(&self) -> Option<&Params> {
        match self {
            BoundObjects::Named { params, .. } => Some(params),
            BoundObjects::Open => None,
        }
    }
}

/// Whether the values a module binds to one field may be changed in place.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Changeable {
    /// Every one is an instance of a class rejecting every change of its container family
    /// ([`ContainerFamily::rejects_changes`]).
    No,
    /// One is a mutable container, a value of a class heki does not know, or a default.
    Maybe,
}

impl FieldValues {
    fn bind(&mut self, class: &str, field: &str, value: Changeable) {
        let fields = self.bound.entry(class.to_owned()).or_default();
        let joined = fields.entry(field.into()).or_insert(value);
        *joined = (*joined).max(value);
    }

    fn hold(&mut self, class: &str, attr: &str, value: BoundObjects) {
        let attrs = self.held.entry(class.to_owned()).or_default();
        match attrs.entry(attr.into()) {
            Entry::Vacant(e) => {
                e.insert(value);
            }
            Entry::Occupied(mut e) => e.get_mut().join(value),
        }
    }

    fn pass(&mut self, function: &str, param: u8, value: BoundObjects) {
        let params = self.passed.entry(function.to_owned()).or_default();
        match params.entry(param) {
            Entry::Vacant(e) => {
                e.insert(value);
            }
            Entry::Occupied(mut e) => e.get_mut().join(value),
        }
    }

    fn is_empty(&self) -> bool {
        self.bound.is_empty() && self.held.is_empty() && self.passed.is_empty()
    }
}

/// [`super::ModuleDecls::field_values`] of a module: what each call making an instance of a
/// project class whose generated constructor binds read-only container fields
/// ([`ProjectDecls::constructor_fields`], [`ProjectDecls::readonly_attr`]) binds to them, by the
/// class's own call (`Segment(...)`), a class object that may be a subclass (`cls(...)`), or a
/// copy with fields replaced (`dataclasses.replace(segment, meta=...)`,
/// `segment._replace(meta=...)`). A call that may bind fields heki does not see (`*` or `**`
/// unpacking, a replacement by position) binds a value that may change to each of them.
///
/// It also records what the module's other stores bind to the attributes of private classes
/// their constructors bind ([`Values::other_stores`]).
///
/// It also records what the module's calls pass for the parameters whose calls the join reads,
/// and the functions it may call unseen ([`FieldValues::passed`]).
///
/// Only a function that may make such a call ([`may_make_instances`]), such a store
/// ([`StoreScope::of`]), or such a call ([`may_pass_params`]) is inferred.
pub(super) fn field_values(
    input: &ModuleInput<'_>,
    cx: &TypeCtx<'_>,
    decls: &ModuleDecls,
) -> Option<Box<FieldValues>> {
    let mut out = FieldValues::default();
    let mut tracked: FxHashMap<String, Tracked> = FxHashMap::default();
    let held_names = held_names_stored_elsewhere(cx, decls, &mut tracked);
    star_reached_outside(cx.project, decls, &mut out);
    decorated_reached_outside(cx, decls, &mut out);
    for f in &input.ir.functions {
        let makes = may_make_instances(f, cx, &mut tracked);
        let stores = StoreScope::of(f, cx, &held_names, &mut tracked);
        let passes = may_pass_params(f, input.ir, cx);
        let hands_on = may_hand_on_classes(f, input.ir, cx);
        if !makes && stores.is_none() && !passes && !hands_on {
            continue;
        }
        let types = cx.infer_types(f);
        let module = cx.module_name();
        let values = Values {
            cx,
            types: &types,
            ir: input.ir,
            f,
            shape: FnShape::new(f),
            fqn: (cx.project).canonical(&format!("{module}.{}", super::func_qualname(f))),
        };
        if let Some(scope) = &stores {
            values.other_stores(f, scope, &mut tracked, &mut out);
        }
        if passes {
            values.passed(&mut out);
        }
        if hands_on {
            values.handed_on_classes(&mut out);
        }
        if !makes {
            continue;
        }
        for inst in f.blocks.iter().flat_map(|b| &b.insts) {
            match &inst.kind {
                InstKind::Call {
                    callee_var,
                    args,
                    kwargs,
                    star_from,
                    ..
                } => {
                    let target = match callee_var.and_then(|c| types.ty(c)) {
                        Some(Ty::Ref(fqn)) => Target::Named(fqn.clone()),
                        Some(Ty::Class(class)) => Target::Class(class.clone()),
                        Some(_) => Target::Other,
                        None => Target::Unknown,
                    };
                    values.call(target, args, kwargs, *star_from, &mut tracked, &mut out);
                }
                InstKind::MethodCall {
                    recv,
                    method,
                    args,
                    kwargs,
                    star_from,
                    ..
                } if method == "_replace" => {
                    let replaced = Replaced {
                        original: *recv,
                        by_position: !args.is_empty() || star_from.is_some(),
                        kwargs,
                    };
                    values.replaced(&replaced, &mut tracked, &mut out);
                }
                // `C.__init__(obj, ...)` reads as the function `C.__init__` below.
                InstKind::MethodCall { recv, method, .. }
                    if method == "__init__" && !matches!(types.ty(*recv), Some(Ty::Ref(_))) =>
                {
                    values.init_called_on(types.ty(*recv), &mut tracked, &mut out);
                }
                InstKind::MethodCall {
                    recv,
                    method,
                    args,
                    kwargs,
                    star_from,
                    ..
                } => {
                    // `module.Class(...)` and `module.replace(...)` read as a method of the
                    // module object.
                    let target = match types.ty(*recv) {
                        Some(Ty::Ref(module)) => {
                            Target::Named(cx.project.canonical(&format!("{module}.{method}")))
                        }
                        Some(_) => Target::Other,
                        None => Target::Unknown,
                    };
                    values.call(target, args, kwargs, *star_from, &mut tracked, &mut out);
                }
                _ => {}
            }
        }
    }
    (!out.is_empty()).then(|| Box::new(out))
}

/// The attributes the module's code stores or deletes through a receiver other than `self` of a
/// class whose instances may hold them from a construction ([`tracks`]), as the store pass found
/// them ([`super::ClassDecl::unowned_attrs`], [`super::ModuleDecls::stores_elsewhere`]): a
/// function storing or deleting one of them through such a receiver is inferred
/// ([`StoreScope::of`]).
fn held_names_stored_elsewhere<'d>(
    cx: &TypeCtx<'_>,
    decls: &'d ModuleDecls,
    tracked: &mut FxHashMap<String, Tracked>,
) -> BTreeSet<&'d str> {
    let mut out = BTreeSet::new();
    let module = cx.module_name();
    for (qualname, class) in &decls.classes {
        let fqn = format!("{module}.{qualname}");
        for attr in &class.unowned_attrs {
            if tracks(cx.project, &fqn, attr, tracked) {
                out.insert(&**attr);
            }
        }
    }
    let foreign = decls.stores_elsewhere.as_deref().map(|e| &e.attrs);
    for (class, attrs) in foreign.into_iter().flatten() {
        for attr in attrs.keys() {
            if tracks(cx.project, class, attr, tracked) {
                out.insert(attr.as_str());
            }
        }
    }
    out
}

/// Whether an instance a receiver of the class `class` holds may be of a class whose
/// constructor binds `attr` ([`HeldParam`]): it or a project subclass.
fn tracks(
    project: &ProjectDecls,
    class: &str,
    attr: &str,
    tracked: &mut FxHashMap<String, Tracked>,
) -> bool {
    let classes = held_instance_classes(project, class, tracked);
    (classes.iter()).any(|c| tracked_fields(project, c, tracked).binds_attr(attr))
}

/// What [`Values::other_stores`] reads of a function that may store an attribute a construction
/// binds.
struct StoreScope<'f> {
    /// The class, by fqn, whose instance the function stores into as `self`, and the variables
    /// holding it ([`super::stores::self_of`]).
    selfs: Option<(String, FxHashSet<VarId>)>,
    /// Of `__init__`: the attributes its one store through `self` binds to a parameter
    /// ([`super::ClassDecl::init_params`]), which the constructions join.
    init_params: Vec<&'f str>,
    /// The attributes a store through another receiver may bind
    /// ([`held_names_stored_elsewhere`], with those `self` may hold).
    names: BTreeSet<&'f str>,
}

impl<'f> StoreScope<'f> {
    /// The scope of `f` when it may store or delete such an attribute: through `self` of a
    /// class whose instances may hold it, through another receiver one of `held_names`, or
    /// otherwise than by `obj.attr = v` (`setattr`, `__setattr__`, `delattr`, a namespace).
    fn of(
        f: &'f IrFunction,
        cx: &'f TypeCtx<'_>,
        held_names: &BTreeSet<&'f str>,
        tracked: &mut FxHashMap<String, Tracked>,
    ) -> Option<Self> {
        let selfs = (super::is_summarized_function(f))
            .then(|| super::stores::self_of(cx, f))
            .flatten();
        let selfs = selfs.map(|(qualname, vars)| {
            let class = cx
                .project
                .canonical(&format!("{}.{qualname}", cx.module_name()));
            (class, vars)
        });
        let mut names = held_names.clone();
        let mut held_by_self = false;
        let mut stores_named = false;
        for inst in f.blocks.iter().flat_map(|b| &b.insts) {
            let (obj, attr) = match &inst.kind {
                InstKind::AttrStore { obj, attr, .. } | InstKind::AttrDelete { obj, attr } => {
                    (obj, attr)
                }
                _ => continue,
            };
            match &selfs {
                Some((class, vars)) if vars.contains(obj) => {
                    if tracks(cx.project, class, attr, tracked) {
                        names.insert(attr.as_str());
                        held_by_self = true;
                    }
                }
                _ => stores_named |= held_names.contains(attr.as_str()),
            }
        }
        let self_holds = selfs.as_ref().is_some_and(|(class, _)| {
            !held_instance_classes(cx.project, class, tracked).is_empty()
        });
        let otherwise =
            (self_holds || !held_names.is_empty()) && super::stores::may_store_otherwise(cx, f);
        if !(held_by_self || stores_named || otherwise) {
            return None;
        }
        let init_params = match (&selfs, f.name.as_str()) {
            (Some((class, _)), "__init__") if f.owner_class_qualname.is_some() => {
                let decl = cx.project.class(class);
                (decl.into_iter().flat_map(|d| d.init_params.iter()))
                    .map(|(attr, _)| &**attr)
                    .collect()
            }
            _ => Vec::new(),
        };
        Some(StoreScope {
            selfs,
            init_params,
            names,
        })
    }
}

/// Whether `f` may make an instance [`field_values`] records: it calls a name the module binds to
/// a class with tracked fields ([`tracked_fields`]) or to a copy the catalog lists
/// (`dataclasses.replace`), a name the module does not bind (a parameter such as `cls`, a local
/// alias, a local import), or a `_replace` method.
fn may_make_instances(
    f: &IrFunction,
    cx: &TypeCtx<'_>,
    tracked: &mut FxHashMap<String, Tracked>,
) -> bool {
    let defs: FxHashMap<VarId, &InstKind> = (f.blocks.iter().flat_map(|b| &b.insts))
        .filter_map(|i| Some((i.kind.dst()?, &i.kind)))
        .collect();
    f.blocks
        .iter()
        .flat_map(|b| &b.insts)
        .any(|inst| match &inst.kind {
            InstKind::Call { callee, .. } => match cx.module.resolve_dotted(callee, false) {
                None => true,
                Some(fqn) => {
                    let fqn = cx.project.canonical(&fqn);
                    !tracked_fields(cx.project, &fqn, tracked).is_empty()
                        || cx.catalog(&fqn).is_some_and(|e| e.copy_sanitizer.is_some())
                }
            },
            // `C.__init__(obj, ...)` binds what a construction of `C` binds.
            InstKind::MethodCall { recv, method, .. } => {
                matches!(method.as_str(), "_replace" | "__init__")
                    || may_name_instances(&defs, *recv, method, cx, tracked)
            }
            _ => false,
        })
}

/// Whether `f` may call, name or bind to a global a project function whose calls the join reads
/// ([`ProjectDecls::bound_params`]), or `getattr`: a name read by its last name
/// ([`ProjectDecls::may_bind_params`]) or by the objects it resolves to at module scope (an
/// import under another name, a re-export, a module alias, `builtins.getattr`), and a call of
/// a callee the module does not bind (a local alias, a parameter), which may be either.
fn may_pass_params(f: &IrFunction, ir: &heki_ir::ModuleIr, cx: &TypeCtx<'_>) -> bool {
    let project = cx.project;
    let defs: FxHashMap<VarId, &InstKind> = (f.blocks.iter().flat_map(|b| &b.insts))
        .filter_map(|i| Some((i.kind.dst()?, &i.kind)))
        .collect();
    let binds = |fqn: &str| {
        (objects_named(project, fqn).iter())
            .any(|fqn| fqn == GETATTR || project.bound_params(fqn).is_some())
    };
    let resolves = |text: &str| cx.module.resolve_dotted(text, false);
    let names = |text: &str| {
        let last = text.rsplit('.').next().unwrap_or(text);
        project.may_bind_params(last) || resolves(text).is_some_and(|fqn| binds(&fqn))
    };
    (f.blocks.iter().flat_map(|b| &b.insts)).any(|inst| match &inst.kind {
        InstKind::Call { callee, .. } => resolves(callee).is_none_or(|fqn| binds(&fqn)),
        InstKind::MakeClosure {
            func_id: Some(id), ..
        } => project.may_bind_params(&super::mangling::member_name(&ir.function(*id).qualname)),
        InstKind::MethodCall {
            recv: obj,
            method: name,
            ..
        }
        | InstKind::AttrLoad {
            obj, attr: name, ..
        } => {
            project.may_bind_params(name)
                || dotted_text(&defs, *obj).is_some_and(|text| names(&format!("{text}.{name}")))
        }
        // An import binds a module global to the function without loading it.
        InstKind::StoreGlobal { name, .. }
        | InstKind::LoadGlobal { name, .. }
        | InstKind::LoadName { name, .. }
        | InstKind::LoadDeref { name, .. } => names(name),
        _ => false,
    })
}

/// Whether `f` may hold a private project class object [`Values::handed_on_classes`] reads: a
/// load of a name or an attribute chain resolving to one at module scope, a cell, an import, a
/// class statement of one, a class method or `__init_subclass__` (whose first parameter is a
/// class object), or a call of `type`.
fn may_hand_on_classes(f: &IrFunction, ir: &heki_ir::ModuleIr, cx: &TypeCtx<'_>) -> bool {
    let project = cx.project;
    let private = |text: &str| {
        (cx.module.resolve_dotted(text, false)).is_some_and(|fqn| {
            (objects_named(project, &fqn).iter()).any(|o| private_project_class(project, o))
        })
    };
    let class_method = f.owner_class_qualname.is_some()
        && (f.name == "__init_subclass__"
            || f.has_decorator(&["classmethod"], heki_ast::Branches::Any));
    let defs: FxHashMap<VarId, &InstKind> = (f.blocks.iter().flat_map(|b| &b.insts))
        .filter_map(|i| Some((i.kind.dst()?, &i.kind)))
        .collect();
    class_method
        || (f.blocks.iter().flat_map(|b| &b.insts)).any(|inst| match &inst.kind {
            InstKind::LoadGlobal { name, .. } | InstKind::LoadName { name, .. } => private(name),
            InstKind::LoadDeref { .. } | InstKind::Import { .. } => true,
            InstKind::AttrLoad { obj, attr, .. } => {
                dotted_text(&defs, *obj).is_some_and(|text| private(&format!("{text}.{attr}")))
            }
            InstKind::MakeClosure {
                func_id: Some(id), ..
            } => {
                let made = ir.function(*id);
                made.is_class_body
                    && private_project_class(
                        project,
                        &format!("{}.{}", cx.module_name(), made.qualname),
                    )
            }
            InstKind::Call { callee, .. } => callee == "type",
            _ => false,
        })
}

/// Record that code heki does not see may reach each private project class of the module
/// `decls` a decorator receives ([`reached_outside`]): one other than a decorator of the table
/// ([`crate::decorators`]: `dataclass`, `total_ordering`, ...) that does not hand it on, or a
/// project function carrying a `dataclass_transform`, which build the class and keep it to
/// themselves.
fn decorated_reached_outside(cx: &TypeCtx<'_>, decls: &ModuleDecls, out: &mut FieldValues) {
    let project = cx.project;
    let builds = |dec: &super::ClassDecorator| {
        crate::decorators::of_symbol(&dec.head).is_some_and(|d| !d.hands_on)
            || matches!(
                project.symbol(&project.canonical(&dec.head)),
                Symbol::Function(_, d) if d.transform.is_some()
            )
    };
    for (qualname, class) in &decls.classes {
        if !class.decorators.iter().all(builds) {
            reached_outside(project, &format!("{}.{qualname}", cx.module_name()), out);
        }
    }
}

/// The named objects a value of type `t` may be: the one of `Ty::Ref`, each of `Ty::OneOf`.
fn named_objects(t: &Ty) -> &[String] {
    match t {
        Ty::Ref(fqn) => std::slice::from_ref(fqn),
        Ty::OneOf(fqns) => fqns,
        _ => &[],
    }
}

/// The objects the name `fqn` may stand for at module scope: each one its module binds it to
/// on different paths ([`ProjectDecls::named_on_paths`]), else the one through re-exports and
/// module aliases ([`ProjectDecls::object_named`]).
fn objects_named(project: &ProjectDecls, fqn: &str) -> Vec<String> {
    match project.named_on_paths(fqn, super::Asker::Production) {
        Some(t) => named_objects(&t).to_vec(),
        None => vec![project.object_named(fqn, super::Asker::Production)],
    }
}

/// The builtin whose call with a computed name may load any method (`getattr(obj, name)`).
const GETATTR: &str = "builtins.getattr";

/// Whether `recv.method(...)` may call a class with tracked fields or a copy the catalog lists:
/// the dotted name it reads resolves to one, or a name the module does not bind; a receiver
/// that no instruction of the function defines (a parameter) may be anything.
fn may_name_instances(
    defs: &FxHashMap<VarId, &InstKind>,
    recv: VarId,
    method: &str,
    cx: &TypeCtx<'_>,
    tracked: &mut FxHashMap<String, Tracked>,
) -> bool {
    let Some(text) = dotted_text(defs, recv) else {
        return !defs.contains_key(&recv);
    };
    match cx.module.resolve_dotted(&format!("{text}.{method}"), false) {
        None => true,
        Some(fqn) => {
            let fqn = cx.project.canonical(&fqn);
            !tracked_fields(cx.project, &fqn, tracked).is_empty()
                || cx.catalog(&fqn).is_some_and(|e| e.copy_sanitizer.is_some())
        }
    }
}

/// The dotted name a chain of attribute reads of a name spells (`pkg.model`).
fn dotted_text(defs: &FxHashMap<VarId, &InstKind>, v: VarId) -> Option<String> {
    let mut attrs: Vec<&str> = Vec::new();
    let mut at = v;
    // Each step reads the object an earlier definition made, so the chain ends.
    loop {
        match defs.get(&at)? {
            InstKind::LoadGlobal { name, .. }
            | InstKind::LoadName { name, .. }
            | InstKind::LoadDeref { name, .. } => {
                attrs.push(name);
                attrs.reverse();
                return Some(attrs.join("."));
            }
            InstKind::AttrLoad { obj, attr, .. } => {
                attrs.push(attr);
                at = *obj;
            }
            _ => return None,
        }
    }
}

/// What [`field_values`] records of the calls making instances of one project class.
#[derive(Default)]
struct Tracked {
    /// The read-only container fields ([`ProjectDecls::readonly_attr`]: of a frozen class, or
    /// declared `Final` / `ReadOnly`) the generated constructor binds.
    readonly: Vec<Box<str>>,
    /// The parameters binding attributes of a private class ([`held_params`]).
    held: Vec<HeldParam>,
    /// The classes an instance of the class may be of with such parameters
    /// ([`held_instance_classes`]), once asked.
    held_instances: Option<Box<[String]>>,
}

impl Tracked {
    fn is_empty(&self) -> bool {
        self.readonly.is_empty() && self.held.is_empty()
    }

    /// Whether the constructor binds `attr` to an argument ([`HeldParam`]).
    fn binds_attr(&self, attr: &str) -> bool {
        self.held.iter().any(|p| &*p.attr == attr)
    }
}

/// [`Tracked`] of the project class `class`, kept by class.
fn tracked_fields<'t>(
    project: &ProjectDecls,
    class: &str,
    tracked: &'t mut FxHashMap<String, Tracked>,
) -> &'t Tracked {
    tracked.entry(class.to_owned()).or_insert_with(|| {
        let readonly = (project.constructor_fields(class).unwrap_or_default().iter())
            .filter(|f| {
                project.readonly_attr(class, &f.name).is_some_and(|ro| {
                    ro.holds_container
                        && matches!(ro.kind, ReadOnlyKind::Frozen | ReadOnlyKind::Declared)
                })
            })
            .map(|f| f.name.clone())
            .collect();
        Tracked {
            readonly,
            held: held_params(project, class),
            held_instances: None,
        }
    })
}

/// A parameter of the constructor of a private project class that binds an attribute of the
/// new instance to the argument as passed: a field of a generated constructor, or a parameter
/// `__init__` stores ([`super::ClassDecl::init_params`]).
pub(crate) struct HeldParam {
    pub(crate) attr: Box<str>,
    /// The keyword binding it, if a keyword can.
    pub(crate) keyword: Option<Box<str>>,
    /// The position binding it, the receiver not counted, if a position can.
    pub(crate) position: Option<usize>,
    /// What the attribute holds when the call binds nothing to the parameter.
    unbound: BoundObjects,
}

/// The [`HeldParam`]s of the private project class `class`.
fn held_params(project: &ProjectDecls, class: &str) -> Vec<HeldParam> {
    if !is_private_class(class) {
        return Vec::new();
    }
    if let Some(fields) = project.constructor_fields(class) {
        let positional = fields.iter().filter(|f| !f.kw_only).count();
        return (fields.iter().enumerate())
            .map(|(i, f)| HeldParam {
                attr: f.name.clone(),
                keyword: Some(f.keyword().into()),
                position: (i < positional).then_some(i),
                unbound: unbound_field(project, &f.default),
            })
            .collect();
    }
    let Some((_, decl, init)) = project.constructor_init(class) else {
        return Vec::new();
    };
    init_held_params(decl, init, |_| true)
}

/// The [`HeldParam`]s of the attributes of `decl` its `__init__` (`init`) stores a parameter in
/// ([`super::ClassDecl::init_params`]) that `keep` keeps.
fn init_held_params(
    decl: &super::ClassDecl,
    init: &FunctionDecl,
    keep: impl Fn(&str) -> bool,
) -> Vec<HeldParam> {
    (decl.init_params.iter())
        .filter(|(attr, _)| keep(attr))
        .filter_map(|(attr, at)| {
            let i = usize::from(*at);
            let name = init.param_names.get(i)?;
            let positional = i < usize::from(init.positional_params);
            let required = if positional {
                i < usize::from(init.required_positional)
            } else {
                let bit = i - usize::from(init.positional_params);
                bit < 8 && init.required_keyword_only >> bit & 1 == 1
            };
            Some(HeldParam {
                attr: attr.clone(),
                keyword: (i >= usize::from(init.positional_only)).then(|| name.as_str().into()),
                position: positional.then(|| i - 1),
                // A required parameter left unbound raises `TypeError`; a default may be any
                // value.
                unbound: if required {
                    BoundObjects::nothing()
                } else {
                    BoundObjects::Open
                },
            })
        })
        .collect()
}

/// The classes an instance of the class `class` may be of (a value of `type[class]`, an object
/// typed `class`), it and its project subclasses, that have [`HeldParam`]s; kept by class, since
/// a class object of a common base may stand for many.
fn held_instance_classes(
    project: &ProjectDecls,
    class: &str,
    tracked: &mut FxHashMap<String, Tracked>,
) -> Box<[String]> {
    if let Some(kept) = tracked_fields(project, class, tracked)
        .held_instances
        .clone()
    {
        return kept;
    }
    let mut classes = project.subclasses_of(class, Asker::Tests);
    classes.push(project.canonical(class));
    classes.retain(|c| !tracked_fields(project, c, tracked).held.is_empty());
    let classes: Box<[String]> = classes.into();
    if let Some(t) = tracked.get_mut(class) {
        t.held_instances = Some(classes.clone());
    }
    classes
}

/// What a field defaulting to `default` holds when a call binds nothing to it.
fn unbound_field(project: &ProjectDecls, default: &FieldDefault) -> BoundObjects {
    match default {
        // The call raises `TypeError`, or the field holds `None`.
        FieldDefault::Required | FieldDefault::None => BoundObjects::nothing(),
        FieldDefault::Named(name) => BoundObjects::of(BTreeSet::from([project
            .object_named(name, super::Asker::Production)
            .into()])),
        FieldDefault::Value | FieldDefault::Other => BoundObjects::Open,
    }
}

/// Whether code outside the checked files cannot name the class `class` (R5): its name, or a
/// module along its dotted name, is private.
pub(crate) fn is_private_class(class: &str) -> bool {
    class.split('.').any(crate::callgraph::is_private_name)
}

/// Whether code outside the project may read the module global `name` of `module` (R5): a
/// public name of a module whose dotted name has no private part. An object bound to one (`from
/// ._impl import _make as make`, `Store = _Store`, a star import of a private module) may be
/// called, constructed, or have its methods called with anything ([`reached_outside`]).
fn read_outside(module: &str, name: &str) -> bool {
    !crate::callgraph::is_private_name(name) && !private_module(module)
}

/// Whether a part of the dotted name of the module `module` is private (R5).
fn private_module(module: &str) -> bool {
    module.split('.').any(crate::callgraph::is_private_name)
}

/// The reads of a value [`Values::reaches`] looks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reach {
    /// Any read other than as a call's callee.
    HandedOn,
    /// Of a class object: any read other than as a call's callee or one that only inspects it
    /// ([`Values::only_inspects_class`]).
    ClassHandedOn,
}

/// Whether `fqn` names a project class code outside the project cannot name by its dotted name
/// ([`is_private_class`]).
fn private_project_class(project: &ProjectDecls, fqn: &str) -> bool {
    let class = project.canonical(fqn);
    is_private_class(&class) && project.is_project_class(&class)
}

/// Record that code outside the project may reach the object `fqn`: a project function whose
/// calls the join reads ([`ProjectDecls::bound_params`]) may be called with anything; a private
/// project class may be constructed with anything (each attribute the join reads, through
/// [`ANY_FIELD`]), and each method along its MRO whose calls the join reads called with
/// anything, also through a subclass defined outside.
fn reached_outside(project: &ProjectDecls, fqn: &str, out: &mut FieldValues) {
    let fqn = project.canonical(fqn);
    if project.bound_params(&fqn).is_some() {
        out.pass(&fqn, ANY_PARAM, BoundObjects::Open);
        return;
    }
    if !private_project_class(project, &fqn) {
        return;
    }
    out.hold(&fqn, ANY_FIELD, BoundObjects::Open);
    for c in project.mro(&fqn).iter() {
        let Some(d) = project.class(c) else {
            continue;
        };
        for name in &d.members {
            let method = project.own_method(c, name).map(|k| k.fqn());
            if let Some(method) = method.filter(|m| project.bound_params(m).is_some()) {
                out.pass(&method, ANY_PARAM, BoundObjects::Open);
            }
        }
    }
}

/// The objects the star imports of the public module `decls` bind public names to, which no
/// instruction of the module binds ([`read_outside`]): each name the namespace of a star
/// imported private project module holds by `__all__` or by its own bindings, through the star
/// imports of private modules it makes in turn, as [`ProjectDecls::star_binding`] reads it; where that is open (an
/// `__all__` heki cannot read, a choice between star imports), the object each of those modules
/// binds the name to.
fn star_reached_outside(project: &ProjectDecls, decls: &ModuleDecls, out: &mut FieldValues) {
    let module = decls.module_name.as_str();
    if decls.star_imports.is_none() || private_module(module) {
        return;
    }
    let mut names: BTreeSet<&str> = BTreeSet::new();
    let mut sources: Vec<&ModuleDecls> = Vec::new();
    // What a public module's namespace holds under a public name, which is all a star import
    // of it binds here, that module's own scan records: only private ones are read through.
    // Unmetered: the walk ends, visiting each private project module once.
    let _ = reach(
        &Budget::unmetered(STAR_OWNER),
        private_star_sources(decls),
        |source, out| {
            out.extend(
                project
                    .module(source)
                    .into_iter()
                    .flat_map(private_star_sources),
            );
        },
        |source| {
            if let Some(s) = project.module(source) {
                match s.exports.as_deref() {
                    Some(listed) => names.extend(listed.iter().map(String::as_str)),
                    None => names.extend(own_bindings(s)),
                }
                sources.push(s);
            }
            Visit::<()>::Expand
        },
    );
    for name in names.into_iter().filter(|n| read_outside(module, n)) {
        let origins: Vec<String> = match project.star_binding(decls, name) {
            super::StarBinding::Bound { origin, .. } => vec![origin],
            super::StarBinding::BoundOrUnbound { .. } | super::StarBinding::Open => (sources
                .iter())
            .filter(|s| s.binds(name))
            .map(|s| format!("{}.{name}", s.module_name))
            .collect(),
            super::StarBinding::Unbound => Vec::new(),
        };
        for fqn in origins.iter().flat_map(|o| objects_named(project, o)) {
            reached_outside(project, &fqn, out);
        }
    }
}

/// The private modules the star imports of the module `m` import.
fn private_star_sources(m: &ModuleDecls) -> impl Iterator<Item = &str> {
    (m.star_imports.iter().flatten())
        .map(String::as_str)
        .filter(|s| private_module(s))
}

/// The names the statements of the module `m` bind at module level ([`ModuleDecls::binds`]).
fn own_bindings(m: &ModuleDecls) -> impl Iterator<Item = &str> {
    let top = |q: &&String| !q.contains('.');
    (m.imports.keys())
        .chain(m.aliases.keys())
        .chain(m.classes.keys().filter(top))
        .chain(m.functions.keys().filter(top))
        .chain(m.unknown_globals.iter().filter(|name| m.binds(name)))
        .map(String::as_str)
}

/// A copy of `original` with the fields `kwargs` names replaced, or (`by_position`) fields heki
/// cannot name.
struct Replaced<'i> {
    original: VarId,
    by_position: bool,
    kwargs: &'i [(Option<String>, VarId)],
}

/// The values one function's calls bind, by its inferred types.
struct Values<'v, 'a> {
    cx: &'v TypeCtx<'a>,
    types: &'v Inferred,
    ir: &'v heki_ir::ModuleIr,
    f: &'v IrFunction,
    shape: FnShape<'v>,
    /// The function's fqn, which names its parameters ([`Self::held`]).
    fqn: String,
}

/// What a call's callee is, by the types of the function.
enum Target {
    /// A named object: a class, a function, a module attribute.
    Named(String),
    /// A class object that may be a subclass (`cls`).
    Class(String),
    /// Something heki types, that is no class object or named object.
    Other,
    /// Nothing heki knows: it may be a class of the project.
    Unknown,
}

impl Values<'_, '_> {
    /// What a call binds to the tracked fields, by its callee.
    fn call(
        &self,
        target: Target,
        args: &[VarId],
        kwargs: &[(Option<String>, VarId)],
        star_from: Option<u8>,
        tracked: &mut FxHashMap<String, Tracked>,
        out: &mut FieldValues,
    ) {
        let project = self.cx.project;
        if let Target::Named(fqn) = &target
            && let Some(class) = fqn.strip_suffix(".__init__")
            && project.is_project_class(class)
        {
            self.reinitialized(class, tracked, out);
            return;
        }
        match target {
            Target::Named(fqn) if project.is_project_class(&fqn) => {
                let fields = tracked_fields(project, &fqn, tracked);
                self.constructed(&fqn, &fields.readonly, args, kwargs, star_from, out);
                self.held_bound(&fqn, &fields.held, args, kwargs, star_from, out);
            }
            Target::Class(fqn) => {
                if project.is_project_class(&fqn) {
                    let fields = tracked_fields(project, &fqn, tracked);
                    self.constructed(&fqn, &fields.readonly, args, kwargs, star_from, out);
                }
                // Each class the class object may be binds the arguments by its own
                // constructor.
                for class in held_instance_classes(project, &fqn, tracked) {
                    let fields = tracked_fields(project, &class, tracked);
                    self.held_bound(&class, &fields.held, args, kwargs, star_from, out);
                }
            }
            Target::Named(fqn)
                if !args.is_empty()
                    && self
                        .cx
                        .catalog(&fqn)
                        .is_some_and(|e| e.copy_sanitizer.is_some()) =>
            {
                let replaced = Replaced {
                    original: args[0],
                    by_position: args.len() > 1 || star_from.is_some(),
                    kwargs,
                };
                self.replaced(&replaced, tracked, out);
            }
            Target::Unknown => self.unreadable(kwargs, star_from, out),
            _ => {}
        }
    }

    /// `obj.__init__(...)` on an object of type `ty`: it stores into an existing instance of its
    /// class what no construction binds. `super().__init__(...)` runs within a construction,
    /// whose class's own `__init__` decides what it binds
    /// ([`ProjectDecls::binds_from_constructor`]); an object of no class heki knows may be of
    /// any class.
    fn init_called_on(
        &self,
        ty: Option<&Ty>,
        tracked: &mut FxHashMap<String, Tracked>,
        out: &mut FieldValues,
    ) {
        let classes: Vec<String> = match ty {
            Some(Ty::Super(_)) => return,
            Some(Ty::Class(class)) => vec![class.clone()],
            Some(t) if !t.members().is_empty() => {
                t.members().iter().map(|o| o.class.clone()).collect()
            }
            _ => {
                out.hold(ANY_CLASS, ANY_FIELD, BoundObjects::Open);
                return;
            }
        };
        for class in classes {
            self.reinitialized(&class, tracked, out);
        }
    }

    /// `__init__` of the class `class` run again on an existing object, which may be of a
    /// subclass: what it stores there is no construction's.
    fn reinitialized(
        &self,
        class: &str,
        tracked: &mut FxHashMap<String, Tracked>,
        out: &mut FieldValues,
    ) {
        let project = self.cx.project;
        for c in held_instance_classes(project, class, tracked) {
            for p in &tracked_fields(project, &c, tracked).held {
                out.hold(&c, &p.attr, BoundObjects::Open);
            }
        }
    }

    /// A call of a callee heki does not know, which may make an instance of any class: what it
    /// binds by keyword may change the field of that name, and a `*` or `**` unpacking, any
    /// field. Positions given to a callee heki cannot name at all are not read: that is a
    /// callback or a function far more often than a class.
    fn unreadable(
        &self,
        kwargs: &[(Option<String>, VarId)],
        star_from: Option<u8>,
        out: &mut FieldValues,
    ) {
        let unpacked = star_from.is_some() || kwargs.iter().any(|(k, _)| k.is_none());
        if unpacked {
            out.bind(ANY_CLASS, ANY_FIELD, Changeable::Maybe);
            out.hold(ANY_CLASS, ANY_FIELD, BoundObjects::Open);
        }
        for (k, v) in kwargs {
            let Some(field) = k else { continue };
            if self.changeable(*v) == Changeable::Maybe {
                out.bind(ANY_CLASS, field, Changeable::Maybe);
            }
            out.hold(ANY_CLASS, field, self.held(*v));
        }
    }

    /// What the stores of `f` other than a construction's bind to the attributes of the
    /// instances of private classes that constructions bind ([`HeldParam`]): a store through a
    /// receiver of a class (a method's `self` among them) binds its value under each class an
    /// instance of it may be of; one under a name heki cannot read, or a namespace of such an
    /// instance (`vars(obj)`, `obj.__dict__`), may bind any value to any attribute. A store
    /// through a receiver of no class heki knows may bind any value to the attribute of any
    /// class. A deletion through such a receiver of a class leaves a read to find what each
    /// class binds at class level ([`ProjectDecls::deleted_value`]), under a name heki cannot
    /// read of any attribute. The one store `__init__` makes of a parameter through `self` is
    /// the construction's ([`super::ClassDecl::init_params`]).
    fn other_stores(
        &self,
        f: &IrFunction,
        scope: &StoreScope<'_>,
        tracked: &mut FxHashMap<String, Tracked>,
        out: &mut FieldValues,
    ) {
        let project = self.cx.project;
        let vals = self.types.vals();
        let shape = &self.shape;
        let selfs = scope.selfs.as_ref();
        let is_self = |v: VarId| selfs.is_some_and(|(_, vars)| vars.contains(&v));
        for inst in f.blocks.iter().flat_map(|b| &b.insts) {
            if let InstKind::AttrStore { obj, attr, .. } = &inst.kind
                && is_self(*obj)
                && scope.init_params.contains(&attr.as_str())
            {
                continue;
            }
            let key_name =
                |v: VarId| super::stores::key_name(self.cx, f, v, &|x| shape.inst(x), &vals);
            let (obj, names, value, deletes) = match attr_op(&inst.kind, |v| vals.get(&v), key_name)
            {
                Some(AttrOp::Store {
                    obj, name, value, ..
                }) => (obj, name, Some(value), false),
                Some(AttrOp::Delete { obj, name }) => (obj, name, None, true),
                Some(AttrOp::Namespace { obj, .. }) => (obj, AttrName::Unknown, None, false),
                None => continue,
            };
            let named: Vec<&str> = match &names {
                AttrName::Named(n) => vec![n.as_ref()],
                AttrName::OneOf(ns) => ns.iter().map(String::as_str).collect(),
                AttrName::KeyOf(_) | AttrName::Built { .. } | AttrName::Unknown => Vec::new(),
            };
            let Some(classes) = self.receiver_classes(obj, selfs) else {
                // Such a store under a name heki cannot read, or through a namespace, leaves
                // every attribute open by the store pass's own facts
                // ([`ProjectDecls::attr_stored_untyped`]), and each class decides what a
                // deletion leaves ([`ProjectDecls::attr_deleted_untyped`]).
                if deletes {
                    continue;
                }
                for attr in named.into_iter().filter(|a| scope.names.contains(a)) {
                    out.hold(ANY_CLASS, attr, BoundObjects::Open);
                }
                continue;
            };
            if deletes {
                for class in classes {
                    for c in held_instance_classes(project, &class, tracked) {
                        let fields = tracked_fields(project, &c, tracked);
                        // A deletion under a name heki cannot read may delete any of them.
                        let deleted: Vec<Box<str>> = (fields.held.iter())
                            .map(|p| p.attr.clone())
                            .filter(|attr| named.is_empty() || named.contains(&&**attr))
                            .collect();
                        for attr in deleted {
                            out.hold(&c, &attr, project.deleted_value(&c, &attr));
                        }
                    }
                }
                continue;
            }
            let held = match value {
                Some(v) if !named.is_empty() => self.held(v),
                _ => BoundObjects::Open,
            };
            for class in classes {
                for c in held_instance_classes(project, &class, tracked) {
                    if named.is_empty() {
                        out.hold(&c, ANY_FIELD, BoundObjects::Open);
                    }
                    for &attr in &named {
                        if tracked_fields(project, &c, tracked).binds_attr(attr) {
                            out.hold(&c, attr, held.clone());
                        }
                    }
                }
            }
        }
    }

    /// The project classes, by fqn, whose instance the receiver `obj` of a store holds, as the
    /// store pass reads it ([`super::stores`]'s holders): `self` and `super()` of a method, or
    /// an instance of a project class that is no protocol (whose implementations need not be
    /// its subclasses). None for a module; `None` for a receiver of no class heki knows.
    fn receiver_classes(
        &self,
        obj: VarId,
        selfs: Option<&(String, FxHashSet<VarId>)>,
    ) -> Option<Vec<String>> {
        let own = || selfs.map(|(class, _)| vec![class.clone()]);
        if selfs.is_some_and(|(_, vars)| vars.contains(&obj)) {
            return own();
        }
        let project = self.cx.project;
        match self.types.ty(obj) {
            Some(Ty::Super(_)) => own(),
            Some(Ty::Ref(m)) if project.module(m).is_some() => Some(Vec::new()),
            Some(t @ (Ty::Inst(_) | Ty::Union(_))) => {
                let classes: Vec<String> = (t.members().iter())
                    .filter(|o| project.is_project_class(&o.class))
                    .filter(|o| project.protocol(&o.class).is_none())
                    .map(|o| project.canonical(&o.class))
                    .collect();
                (!classes.is_empty()).then_some(classes)
            }
            _ => None,
        }
    }

    /// What the value `v` holds for a call of it: the named objects its type gives, or the
    /// parameter of the function it is (what every call passes there, which the join reads),
    /// through copies and one choice, a literal `None` adding nothing (a call of it raises);
    /// else nothing heki can name.
    fn held(&self, v: VarId) -> BoundObjects {
        let mut out = BoundObjects::nothing();
        for x in binding::choices(&self.shape, self.f, v) {
            out.join(self.held_as_itself(x));
        }
        out
    }

    /// [`Self::held`] of a value no copy or choice defines.
    fn held_as_itself(&self, v: VarId) -> BoundObjects {
        if let Some(InstKind::Const {
            literal: ConstLiteral::None,
            ..
        }) = self.shape.inst(v).map(|i| &i.kind)
        {
            return BoundObjects::nothing();
        }
        let names: Vec<&String> = match self.types.ty(v) {
            Some(Ty::Ref(fqn)) => vec![fqn],
            Some(Ty::OneOf(fqns)) => fqns.iter().collect(),
            _ => {
                return match self.param_of(v) {
                    Some(i) => BoundObjects::Named {
                        names: BTreeSet::new(),
                        params: BTreeSet::from([(Box::from(self.fqn.as_str()), i)]),
                    },
                    None => BoundObjects::Open,
                };
            }
        };
        let project = self.cx.project;
        BoundObjects::of(
            names
                .into_iter()
                .map(|f| project.canonical(f).into())
                .collect(),
        )
    }

    /// The position of the parameter of the function `v` is, other than `*args`, `**kwargs`,
    /// and a method's receiver (which no argument of a call binds).
    fn param_of(&self, v: VarId) -> Option<u8> {
        let i = binding::own_param(self.f, v)?;
        let receiver = i == 0
            && self.f.owner_class_qualname.is_some()
            && !self
                .f
                .has_decorator(&["staticmethod"], heki_ast::Branches::Any);
        (!receiver).then_some(i)
    }

    /// What the function's calls pass for the parameters whose calls the join reads
    /// ([`ProjectDecls::bound_params`]): by name, on a module, on a class object (the receiver
    /// passed first), or on an instance, `self` or `super()` (every project implementation the
    /// receiver's classes and their subclasses may run); and the functions it may call where
    /// heki does not see the call ([`ANY_PARAM`]): one named other than as a call's callee
    /// (bound to a public name of a public module among them), a method called or named through
    /// a receiver of unknown class, or `getattr`.
    fn passed(&self, out: &mut FieldValues) {
        let project = self.cx.project;
        for inst in self.f.blocks.iter().flat_map(|b| &b.insts) {
            match &inst.kind {
                InstKind::Call {
                    callee_var: Some(callee),
                    args,
                    kwargs,
                    star_from,
                    ..
                } => {
                    let call = Passing {
                        receiver_bound: false,
                        args,
                        kwargs,
                        star_from: *star_from,
                    };
                    let objects = self.types.ty(*callee).map_or(&[][..], named_objects);
                    self.call_objects(objects, &call, out);
                }
                // A function of a module binds no receiver (`builtins.getattr(obj, name)`).
                InstKind::MethodCall {
                    recv,
                    method,
                    args,
                    kwargs,
                    star_from,
                    ..
                } if let Some(objects) = self.module_objects(*recv, method) => {
                    let call = Passing {
                        receiver_bound: false,
                        args,
                        kwargs,
                        star_from: *star_from,
                    };
                    self.call_objects(&objects, &call, out);
                }
                InstKind::MethodCall {
                    recv,
                    method,
                    args,
                    kwargs,
                    star_from,
                    ..
                } if project.may_bind_params(method) => match self.implementations(*recv, method) {
                    Some((found, receiver_bound)) => {
                        let call = Passing {
                            receiver_bound,
                            args,
                            kwargs,
                            star_from: *star_from,
                        };
                        for fqn in found {
                            self.pass_to(&fqn, &call, out);
                        }
                    }
                    None => out.pass(&any_named(method), ANY_PARAM, BoundObjects::Open),
                },
                InstKind::AttrLoad { obj, attr, .. } if project.may_bind_params(attr) => {
                    self.named(*obj, attr, out);
                }
                _ => {}
            }
            // A function defined, imported, or loaded by name or on its module, that is no
            // call's callee hands it on (`register(_handler)`, `HANDLERS = [_handler]`).
            let loads = matches!(
                inst.kind,
                InstKind::LoadGlobal { .. }
                    | InstKind::LoadName { .. }
                    | InstKind::LoadDeref { .. }
                    | InstKind::LoadCell { .. }
                    | InstKind::AttrLoad { .. }
                    | InstKind::MakeClosure { .. }
                    | InstKind::Import { .. }
            );
            let Some(dst) = inst.kind.dst().filter(|_| loads) else {
                continue;
            };
            let objects = self.types.ty(dst).map_or(&[][..], named_objects);
            // A function named other than as a call's callee may be called with anything.
            let functions: Vec<&String> = (objects.iter())
                .filter(|fqn| project.bound_params(fqn).is_some())
                .collect();
            if !functions.is_empty() && self.reaches(dst, Reach::HandedOn) {
                for fqn in functions {
                    reached_outside(project, fqn, out);
                }
            }
        }
    }

    /// The private project classes `f` hands to code heki does not follow, which may construct
    /// them or call their methods with anything ([`reached_outside`]): a value of such a class
    /// object whose reads [`Reach::ClassHandedOn`] finds. A value is a load of the class (a
    /// global, a name, a cell, an attribute, an import, its class statement) outside the
    /// annotations `f` evaluates, or a class object that may be a subclass (`cls` of a class
    /// method, the class `__init_subclass__` is called for, `type(obj)`), which stands for
    /// each project subclass too. A class object a declaration types (`factory: type[C]`) was
    /// handed on where it was made.
    fn handed_on_classes(&self, out: &mut FieldValues) {
        let project = self.cx.project;
        let family = |class: &str| {
            let mut classes = project.subclasses_of(class, Asker::Tests);
            classes.push(project.canonical(class));
            classes
        };
        let mut hand_on = |classes: Vec<String>, v: VarId| {
            if !classes.is_empty() && self.reaches(v, Reach::ClassHandedOn) {
                for class in classes {
                    reached_outside(project, &class, out);
                }
            }
        };
        let subclassed = (self.f.owner_class_qualname.as_deref())
            .filter(|_| self.f.name == "__init_subclass__")
            .map(|q| (project).canonical(&format!("{}.{q}", self.cx.module_name())));
        for (i, p) in self.f.params.iter().enumerate() {
            let classes = match (self.types.ty(p.var), &subclassed) {
                (Some(Ty::Class(class)), _) => family(class),
                (_, Some(class)) if i == 0 => project.subclasses_of(class, Asker::Tests),
                _ => continue,
            };
            hand_on(classes, p.var);
        }
        for inst in self.f.blocks.iter().flat_map(|b| &b.insts) {
            let Some(dst) = inst.kind.dst() else {
                continue;
            };
            let classes = match (&inst.kind, self.types.ty(dst)) {
                (InstKind::Call { .. }, Some(Ty::Class(class))) => family(class),
                (
                    InstKind::LoadGlobal { .. }
                    | InstKind::LoadName { .. }
                    | InstKind::LoadDeref { .. }
                    | InstKind::LoadCell { .. }
                    | InstKind::AttrLoad { .. }
                    | InstKind::MakeClosure { .. }
                    | InstKind::Import { .. },
                    Some(t),
                ) if !self.ir.in_annotation(self.f.id, inst.span) => (named_objects(t).iter())
                    .filter(|fqn| private_project_class(project, fqn))
                    .cloned()
                    .collect(),
                _ => continue,
            };
            hand_on(classes, dst);
        }
    }

    /// Whether `kind` reads the class object `x` without handing it on: as the receiver of an
    /// attribute read or a method call not also passing it (a class method's `cls` is a value
    /// of its own, [`Self::handed_on_classes`]), as an operand of a comparison, as an argument
    /// of a call that only names or inspects it (`isinstance`, `super`,
    /// [`crate::summary::names_only_symbol`]) or the type of a `typing.cast`, in a tuple display
    /// only such calls read (`isinstance(obj, (A, B))`, an `except` clause), as a base of a
    /// class statement, or as an annotation a `def` evaluates (the function object keeps it in
    /// `__annotations__`, as a postponed one is kept as text).
    fn only_inspects_class(&self, kind: &InstKind, x: VarId) -> bool {
        let passes = |args: &[VarId], kwargs: &[(Option<String>, VarId)]| {
            args.contains(&x) || kwargs.iter().any(|(_, a)| *a == x)
        };
        match kind {
            InstKind::AttrLoad { .. } | InstKind::Compare { .. } => true,
            InstKind::MethodCall { args, kwargs, .. } => !passes(args, kwargs),
            InstKind::Call { .. } => self.names_class(kind, x),
            InstKind::AllocBuiltin {
                dst,
                kind: heki_ir::BuiltinKind::Tuple,
                ..
            } => self.shape.readers(*dst).iter().all(|u| match u {
                heki_ir::walk::Use::Inst(block, i) => {
                    self.names_class(&self.f.block(*block).insts[*i as usize].kind, *dst)
                }
                _ => false,
            }),
            InstKind::MakeClosure { dst, captured, .. } => {
                let bases = (self.ir.class_base_values(&self.shape))
                    .filter(|b| b.class == *dst && b.value == x)
                    .count();
                let annotations = (self.shape.inst(*dst)).map_or(&[][..], |made| {
                    (self.ir).annotation_values(self.f.id, captured, made.span)
                });
                let annotated = annotations.iter().filter(|v| **v == x).count();
                bases + annotated == captured.iter().filter(|v| **v == x).count()
            }
            _ => false,
        }
    }

    /// Whether the call `kind` passes `x` only to a library function that names or inspects
    /// it ([`crate::summary::names_only_symbol`]), or as the type of a `typing.cast`
    /// ([`crate::ownership::handed_back`]); `x` is not its callee.
    fn names_class(&self, kind: &InstKind, x: VarId) -> bool {
        let InstKind::Call {
            callee_var: Some(callee),
            args,
            kwargs,
            star_from,
            ..
        } = kind
        else {
            return false;
        };
        let objects = self.types.ty(*callee).map_or(&[][..], named_objects);
        *callee != x
            && !objects.is_empty()
            && objects.iter().all(|fqn| {
                crate::summary::names_only_symbol(fqn)
                    || crate::ownership::handed_back(fqn, args, *star_from)
                        .is_some_and(|value| value != x && !kwargs.iter().any(|(_, a)| *a == x))
            })
    }

    /// A call of one of `objects` (a name bound to different functions on different paths
    /// calls one of them): of `getattr`, as [`Self::got`] reads it; of a project function,
    /// with what `call` passes.
    fn call_objects(&self, objects: &[String], call: &Passing<'_>, out: &mut FieldValues) {
        for fqn in objects {
            if fqn == GETATTR {
                self.got(call.args, call.star_from, out);
            } else {
                self.pass_to(&self.cx.project.canonical(fqn), call, out);
            }
        }
    }

    /// The project functions `recv.method(...)` may run, and whether the call binds the
    /// receiver itself (a method of an instance, `self`, `super()`) rather than passing it (a
    /// class object, whose method takes it as its first argument; a module's function). The
    /// class itself runs the definition its MRO finds; a class object that may be a subclass
    /// (`cls`) or an instance also a subclass's override. `None` for a receiver of unknown
    /// class, or typed with a protocol, whose implementations need not be its subclasses.
    fn implementations(&self, recv: VarId, method: &str) -> Option<(Vec<String>, bool)> {
        let project = self.cx.project;
        let fqns = |keys: Vec<super::FuncKey>| -> Vec<String> {
            keys.into_iter().map(|k| k.fqn()).collect()
        };
        let along = |class: &str, overrides: bool| -> Vec<String> {
            let class = project.canonical(class);
            let overrides = overrides.then_some(Asker::Tests);
            fqns(project.definitions(&class, method, false, overrides, |_| true))
        };
        match self.types.ty(recv)? {
            Ty::Ref(m) if project.module(m).is_some() => {
                Some((objects_named(project, &format!("{m}.{method}")), false))
            }
            Ty::Ref(c) if project.is_project_class(c) => Some((along(c, false), false)),
            Ty::Class(c) if project.is_project_class(c) => Some((along(c, true), false)),
            Ty::Super(c) => Some((
                fqns(project.super_definitions(c, method, Asker::Tests)?),
                true,
            )),
            t @ (Ty::Inst(_) | Ty::Union(_)) => {
                let mut found = Vec::new();
                for o in t.members() {
                    let any = matches!(
                        o.class.as_str(),
                        "typing.Any" | "typing_extensions.Any" | "builtins.object"
                    );
                    if any || project.protocol(&o.class).is_some() {
                        return None;
                    }
                    found.extend(along(&o.class, true));
                }
                Some((found, true))
            }
            Ty::Ref(_) => Some((Vec::new(), false)),
            _ => None,
        }
    }

    /// Whether `recv.name` may be a project function whose calls the join reads: by its name
    /// ([`ProjectDecls::may_bind_params`]), or, on a module, by an object it resolves to (a
    /// re-export or a module alias under another name).
    fn may_bind(&self, recv: VarId, name: &str) -> bool {
        let project = self.cx.project;
        project.may_bind_params(name)
            || (self.module_objects(recv, name).into_iter().flatten())
                .any(|f| project.bound_params(&f).is_some())
    }

    /// The objects `recv.name` may read when `recv` is a module (a project one, or
    /// `builtins`), as [`objects_named`] gives them.
    fn module_objects(&self, recv: VarId, name: &str) -> Option<Vec<String>> {
        let project = self.cx.project;
        match self.types.ty(recv)? {
            Ty::Ref(m) if project.module(m).is_some() || m == "builtins" => {
                Some(objects_named(project, &format!("{m}.{name}")))
            }
            _ => None,
        }
    }

    /// `obj.name` loaded, or `getattr(obj, "name")`: the methods it may name are handed on.
    fn named(&self, obj: VarId, name: &str, out: &mut FieldValues) {
        match self.implementations(obj, name) {
            Some((found, _)) => {
                for fqn in found {
                    out.pass(&fqn, ANY_PARAM, BoundObjects::Open);
                }
            }
            None => out.pass(&any_named(name), ANY_PARAM, BoundObjects::Open),
        }
    }

    /// `getattr(obj, name, ...)`: with a constant name, as `obj.name`; with a computed one, or
    /// where a `*` unpacking gives the object or the name (`getattr(*pair)`), any function may
    /// be handed on.
    fn got(&self, args: &[VarId], star_from: Option<u8>, out: &mut FieldValues) {
        if star_from.is_some_and(|at| at < 2) {
            out.pass(&any_named(ANY_FIELD), ANY_PARAM, BoundObjects::Open);
            return;
        }
        let name = args.get(1).map(|name| self.shape.str_const(*name));
        match (args.first(), name) {
            (Some(obj), Some(Some(name))) if self.may_bind(*obj, name) => {
                self.named(*obj, name, out);
            }
            (Some(_), Some(None)) => out.pass(&any_named(ANY_FIELD), ANY_PARAM, BoundObjects::Open),
            // A constant name no function whose calls the join reads has, or fewer than two
            // arguments.
            _ => {}
        }
    }

    /// Whether a read of `v`, through copies, is one `stop` names: for [`Reach::HandedOn`],
    /// any read other than as the callee of a call that does not also pass it, a copy, or a
    /// store binding a name whose loads are read in turn (a cell, or a module global no code
    /// outside the project reads, [`read_outside`]); for [`Reach::ClassHandedOn`], also no
    /// read that only inspects the class object ([`Self::only_inspects_class`]).
    fn reaches(&self, v: VarId, stop: Reach) -> bool {
        let reader = |u: &heki_ir::walk::Use| match u {
            heki_ir::walk::Use::Inst(block, i) => {
                Some(&self.f.block(*block).insts[*i as usize].kind)
            }
            _ => None,
        };
        let module = self.cx.module_name();
        let budget = Budget::of_function(OWNER, self.f);
        let walked = reach(
            &budget,
            [v],
            |x, out| {
                for kind in self.shape.readers(x).iter().filter_map(reader) {
                    if let InstKind::Copy { dst, .. } = kind {
                        out.push(*dst);
                    }
                }
            },
            |x| {
                let found = self.shape.readers(x).iter().any(|u| match reader(u) {
                    Some(InstKind::StoreGlobal { name, .. }) => read_outside(module, name),
                    Some(InstKind::Copy { .. } | InstKind::StoreDeref { .. }) => false,
                    Some(kind)
                        if stop == Reach::ClassHandedOn && self.only_inspects_class(kind, x) =>
                    {
                        false
                    }
                    Some(InstKind::Call {
                        callee_var: Some(c),
                        args,
                        kwargs,
                        ..
                    }) => *c != x || args.contains(&x) || kwargs.iter().any(|(_, a)| *a == x),
                    _ => true,
                });
                if found {
                    Visit::Stop(())
                } else {
                    Visit::Expand
                }
            },
        );
        !matches!(walked, Answer::Known(None))
    }

    /// What `call` passes for the parameters of `fqn` whose calls the join reads: the value of
    /// the argument [`Arguments::bound`] binds to each, as [`Self::held`] reads it; a `*` or `**`
    /// unpacking may pass anything, as a default other than `None` may; a required parameter
    /// left unbound raises `TypeError`.
    fn pass_to(&self, fqn: &str, call: &Passing<'_>, out: &mut FieldValues) {
        let Some((mask, _, decl)) = self.cx.project.bound_params(fqn) else {
            return;
        };
        let unpacked = call.star_from.is_some() || call.kwargs.iter().any(|(k, _)| k.is_none());
        let before_star = call
            .star_from
            .map_or(call.args.len(), |s| call.args.len().min(usize::from(s)));
        let arguments = Arguments {
            positional: before_star,
            first: u8::from(call.receiver_bound),
            keywords: call.kwargs,
            unpacked,
        };
        for k in (0..64u8).filter(|k| mask & (1u64 << k) != 0) {
            let value = match arguments.bound(decl, k) {
                _ if unpacked => BoundObjects::Open,
                Bound::Position(p) => self.held(call.args[p]),
                Bound::Keyword(i) => self.held(call.kwargs[i].1),
                // The call raises `TypeError`.
                Bound::Twice => continue,
                Bound::Unbound | Bound::Unpacked => default_passed(decl, k),
            };
            out.pass(fqn, k, value);
        }
    }

    /// A call of the private class `class` (or of a subclass, through a class object), whose
    /// constructor binds the attributes `params` name to its arguments.
    fn held_bound(
        &self,
        class: &str,
        params: &[HeldParam],
        args: &[VarId],
        kwargs: &[(Option<String>, VarId)],
        star_from: Option<u8>,
        out: &mut FieldValues,
    ) {
        let unpacked = star_from.is_some() || kwargs.iter().any(|(k, _)| k.is_none());
        for p in params {
            let by_keyword = (p.keyword.as_deref()).and_then(|name| {
                (kwargs.iter()).find_map(|(k, v)| (k.as_deref() == Some(name)).then_some(*v))
            });
            let at = p.position.and_then(|i| args.get(i));
            let held = match (by_keyword, at) {
                _ if unpacked => BoundObjects::Open,
                (Some(v), None) | (None, Some(&v)) => self.held(v),
                (None, None) => p.unbound.clone(),
                // Bound twice: the call raises `TypeError`.
                (Some(_), Some(_)) => continue,
            };
            out.hold(class, &p.attr, held);
        }
    }

    /// Whether the value `v` may be changed in place.
    fn changeable(&self, v: VarId) -> Changeable {
        let fixed = match self.types.ty(v) {
            Some(t @ (Ty::Inst(_) | Ty::Union(_))) => {
                (t.members().iter()).all(|o| ContainerFamily::rejects_changes(&o.class))
            }
            _ => false,
        };
        if fixed {
            Changeable::No
        } else {
            Changeable::Maybe
        }
    }

    /// A call of the class `class` (or of a subclass, through a class object), whose generated
    /// constructor binds the read-only container fields `fields`.
    fn constructed(
        &self,
        class: &str,
        fields: &[Box<str>],
        args: &[VarId],
        kwargs: &[(Option<String>, VarId)],
        star_from: Option<u8>,
        out: &mut FieldValues,
    ) {
        if fields.is_empty() {
            return;
        }
        let order = self
            .cx
            .project
            .constructor_fields(class)
            .unwrap_or_default();
        let positional: Vec<&str> = order
            .iter()
            .filter(|f| !f.kw_only)
            .map(|f| &*f.name)
            .collect();
        let unpacked = star_from.is_some() || kwargs.iter().any(|(k, _)| k.is_none());
        for field in fields {
            let keyword =
                (order.iter().find(|f| f.name == *field)).map_or(&**field, |f| f.keyword());
            let by_keyword = kwargs
                .iter()
                .find_map(|(k, v)| (k.as_deref() == Some(keyword)).then_some(*v));
            let at = positional.iter().position(|p| *p == &**field);
            let value = match (by_keyword, at.and_then(|i| args.get(i))) {
                _ if unpacked => Changeable::Maybe,
                (Some(v), None) | (None, Some(&v)) => self.changeable(v),
                // A default, or a call raising `TypeError`.
                _ => Changeable::Maybe,
            };
            out.bind(class, field, value);
        }
    }

    /// A copy of an instance of a project class with tracked fields, which makes an instance of
    /// the original's class holding the replaced fields' new values.
    fn replaced(
        &self,
        r: &Replaced<'_>,
        tracked: &mut FxHashMap<String, Tracked>,
        out: &mut FieldValues,
    ) {
        let unpacked = r.by_position || r.kwargs.iter().any(|(k, _)| k.is_none());
        let Some(original) = self
            .types
            .ty(r.original)
            .filter(|t| !t.members().is_empty())
        else {
            // A copy of an object of no class heki knows may be one of any class: what it
            // binds may change the field of that name of any class.
            if unpacked {
                out.bind(ANY_CLASS, ANY_FIELD, Changeable::Maybe);
                out.hold(ANY_CLASS, ANY_FIELD, BoundObjects::Open);
            }
            for (k, v) in r.kwargs {
                let Some(field) = k else { continue };
                if self.changeable(*v) == Changeable::Maybe {
                    out.bind(ANY_CLASS, field, Changeable::Maybe);
                }
                out.hold(ANY_CLASS, field, self.held(*v));
            }
            return;
        };
        let project = self.cx.project;
        for o in original.members() {
            let class = project.canonical(&o.class);
            // The original may be of a subclass, whose copy is of that subclass.
            for copied in held_instance_classes(project, &class, tracked) {
                let fields = tracked_fields(project, &copied, tracked);
                for p in fields.held.iter().filter(|p| p.keyword.is_some()) {
                    let named = (r.kwargs.iter())
                        .find_map(|(k, v)| (k.as_deref() == p.keyword.as_deref()).then_some(*v));
                    match named {
                        _ if unpacked => out.hold(&copied, &p.attr, BoundObjects::Open),
                        Some(v) => out.hold(&copied, &p.attr, self.held(v)),
                        // The copy holds the original's value.
                        None => {}
                    }
                }
            }
            let fields = tracked_fields(project, &class, tracked);
            let order = (!fields.readonly.is_empty())
                .then(|| project.constructor_fields(&class))
                .flatten()
                .unwrap_or_default();
            for field in &fields.readonly {
                let keyword =
                    (order.iter().find(|f| f.name == *field)).map_or(&**field, |f| f.keyword());
                let named = r
                    .kwargs
                    .iter()
                    .find_map(|(k, v)| (k.as_deref() == Some(keyword)).then_some(*v));
                let value = match named {
                    _ if unpacked => Changeable::Maybe,
                    Some(v) => self.changeable(v),
                    // The copy holds the original's value.
                    None => continue,
                };
                out.bind(&class, field, value);
            }
        }
    }
}

impl ProjectDecls {
    /// What the attribute `attr` of an instance of exactly the project class `class` holds for
    /// a call once a deletion removes the instance's own attribute: the class-level binding's
    /// objects ([`Self::class_binding`]), none where the read raises.
    fn deleted_value(&self, class: &str, attr: &str) -> BoundObjects {
        match self.class_binding(class, attr) {
            ClassBinding::None => BoundObjects::nothing(),
            ClassBinding::Objects(objects) => BoundObjects::of(objects),
            ClassBinding::Unknown => BoundObjects::Open,
        }
    }

    /// Whether the field `attr` of an instance of the project class `class` holds an object
    /// that rejects every in-place change (`MUT108`): `class` and each of its subclasses hold in
    /// it what their constructions bind ([`Self::field_holds_given`]), some module makes an
    /// instance of one of them, and every value any module binds there
    /// ([`ModuleDecls::field_values`], also through a copy or a class object of a base class)
    /// rejects the changes ([`Changeable::No`]).
    pub fn field_rejects_changes(&self, class: &str, attr: &str) -> bool {
        let class = self.canonical(class);
        let mut family = self.subclasses_of(&class, Asker::Tests);
        family.push(class.clone());
        if !family.iter().all(|c| self.field_holds_given(c, attr)) {
            return false;
        }
        let bound = |c: &str| {
            self.read(|k| k.note(KeyKind::ClassFact, &field_key(c, attr)));
            self.field_values
                .get(&(c.to_owned(), attr.to_owned()))
                .copied()
        };
        let mut made = false;
        for c in &family {
            match bound(c) {
                Some(Changeable::Maybe) => return false,
                Some(Changeable::No) => made = true,
                None => {}
            }
        }
        let bases = self.ancestors_of(&class);
        let any = || {
            self.read(|k| k.note(KeyKind::ClassFact, &field_key(ANY_CLASS, attr)));
            self.read(|k| k.note(KeyKind::ClassFact, &field_key(ANY_CLASS, ANY_FIELD)));
            let by = |field: &str| {
                (self.field_values).contains_key(&(ANY_CLASS.to_owned(), field.to_owned()))
            };
            by(attr) || by(ANY_FIELD)
        };
        made && bases.iter().all(|c| bound(c) != Some(Changeable::Maybe)) && !any()
    }

    /// [`Self::field_values`] and [`Self::held_values`]: what every module binds to each
    /// read-only container field, and to each attribute of a private class its constructor
    /// binds, a parameter's value replaced by what every call passes there
    /// ([`Self::resolve_passed`]).
    pub(super) fn joined_field_values(&self) -> (JoinedBound, JoinedHeld) {
        let mut out: JoinedBound = FxHashMap::default();
        let mut held: JoinedHeld = FxHashMap::default();
        let mut passed: FxHashMap<(Box<str>, u8), BoundObjects> = FxHashMap::default();
        for v in self
            .modules
            .values()
            .filter_map(|m| m.field_values.as_deref())
        {
            for (class, fields) in &v.bound {
                for (field, value) in fields {
                    let key = (self.canonical(class), field.to_string());
                    let joined = out.entry(key).or_insert(*value);
                    *joined = (*joined).max(*value);
                }
            }
            for (class, attrs) in &v.held {
                for (attr, value) in attrs {
                    let key = (self.canonical(class), attr.to_string());
                    match held.entry(key) {
                        std::collections::hash_map::Entry::Vacant(e) => {
                            e.insert(value.clone());
                        }
                        std::collections::hash_map::Entry::Occupied(mut e) => {
                            e.get_mut().join(value.clone());
                        }
                    }
                }
            }
            for (function, params) in &v.passed {
                let function: Box<str> = match function.strip_prefix(ANY_CLASS) {
                    Some(_) => function.as_str().into(),
                    None => self.canonical(function).into(),
                };
                for (param, value) in params {
                    match passed.entry((function.clone(), *param)) {
                        std::collections::hash_map::Entry::Vacant(e) => {
                            e.insert(value.clone());
                        }
                        std::collections::hash_map::Entry::Occupied(mut e) => {
                            e.get_mut().join(value.clone());
                        }
                    }
                }
            }
        }
        let held = self.resolve_passed(held, &passed);
        (out, held)
    }

    /// `held` with each parameter a value names replaced by what every call of its function
    /// passes there (`passed`, [`FieldValues::passed`]), which may name a parameter of the caller
    /// in turn: the named objects of every parameter reached, read once per set of parameters, or
    /// `Open` once one is reached whose calls heki may not see all of
    /// ([`Self::bound_params`], [`ANY_PARAM`]) or a call passes a value of no named object.
    /// Past the budget of the graph the attribute is `Open`.
    fn resolve_passed(
        &self,
        held: JoinedHeld,
        passed: &FxHashMap<(Box<str>, u8), BoundObjects>,
    ) -> JoinedHeld {
        if !(held.values()).any(|v| v.params().is_some_and(|params| !params.is_empty())) {
            return held;
        }
        let edges: usize = (passed.values())
            .map(|v| v.params().map_or(0, BTreeSet::len))
            .sum();
        let budget = Budget::of_graph(OWNER, passed.len() + edges);
        let unseen = |function: &str, param: u8| {
            let Some((mask, qualname, _)) = self.bound_params(function) else {
                return true;
            };
            // A call through a receiver of unknown class names the member as its class holds it
            // (`_Store__wire` of `def __wire`).
            let last = super::mangling::member_name(qualname);
            let open = |f: &str| {
                matches!(
                    passed.get(&(Box::from(f), ANY_PARAM)),
                    Some(BoundObjects::Open)
                )
            };
            let recorded = param < 64 && mask & (1u64 << param) != 0;
            !recorded || open(function) || open(&any_named(&last)) || open(&any_named(ANY_FIELD))
        };
        // Attributes the same parameters bind share their answer.
        let mut kept: FxHashMap<Params, Option<BTreeSet<Box<str>>>> = FxHashMap::default();
        let mut passed_to = |params: Params| -> Option<BTreeSet<Box<str>>> {
            if let Some(answer) = kept.get(&params) {
                return answer.clone();
            }
            let mut names = BTreeSet::new();
            let mut start: Vec<(&str, u8)> = Vec::new();
            let mut open = false;
            for (f, k) in &params {
                open |= unseen(f, *k);
                // No call: the function's store or call of it never runs.
                if let Some(((f, k), _)) = passed.get_key_value(&(f.clone(), *k)) {
                    start.push((&**f, *k));
                }
            }
            let walked = (!open).then(|| {
                reach(
                    &budget,
                    start,
                    |(f, k), out| {
                        let params = passed
                            .get(&(Box::from(f), k))
                            .and_then(BoundObjects::params);
                        out.extend(params.into_iter().flatten().map(|(f, k)| (&**f, *k)));
                    },
                    |(f, k)| {
                        if unseen(f, k) {
                            return Visit::Stop(());
                        }
                        match passed.get(&(Box::from(f), k)) {
                            Some(BoundObjects::Open) => Visit::Stop(()),
                            Some(BoundObjects::Named { names: more, .. }) => {
                                names.extend(more.iter().cloned());
                                Visit::Expand
                            }
                            None => Visit::Prune,
                        }
                    },
                )
            });
            let answer = matches!(walked, Some(Answer::Known(None))).then_some(names);
            kept.insert(params, answer.clone());
            answer
        };
        // The walks share the budget: which attribute turns open past it must not depend on
        // the order the map was filled in.
        let mut held: Vec<_> = held.into_iter().collect();
        held.sort_unstable_by(|(a, _), (b, _)| a.cmp(b));
        held.into_iter()
            .map(|(key, value)| {
                let BoundObjects::Named { mut names, params } = value else {
                    return (key, value);
                };
                if params.is_empty() {
                    return (key, BoundObjects::of(names));
                }
                let resolved = match passed_to(params) {
                    Some(more) => {
                        names.extend(more);
                        BoundObjects::of(names)
                    }
                    None => BoundObjects::Open,
                };
                (key, resolved)
            })
            .collect()
    }

    /// Whether code outside the checked files can name neither the class `class` nor any project
    /// subclass of it by its dotted name (R5, [`is_private_class`]), so it neither constructs
    /// one nor calls the class's methods through one. A public name bound to one of them joins
    /// in where the join reads what the class's code is passed ([`reached_outside`]). Kept per
    /// class for the life of the indexes.
    pub(super) fn family_private(&self, class: &str) -> bool {
        let class = self.canonical(class);
        if !is_private_class(&class) {
            return false;
        }
        self.kept(&self.private_families, class.clone(), || {
            self.subclasses_of(&class, Asker::Tests)
                .iter()
                .all(|c| is_private_class(c))
        })
    }

    /// What the attribute `attr` of an instance of the project class `class` holds where the
    /// call constructing the instance is not in view (a parameter, `self`): the join of what
    /// every construction of the project binds there and what every other store through a
    /// receiver of the class binds ([`FieldValues::held`]), which are all of them when the
    /// class and each of its subclasses are private under R5 ([`Self::family_private`]; a
    /// public name binding one leaves the attribute open, [`reached_outside`]) and bind the
    /// attribute from their constructors ([`Self::binds_from_constructor`]). Copies with the field replaced and
    /// calls through a class object join in under each class they may make, as does what a
    /// callee of unknown value is passed under the attribute's name, and a store through a
    /// receiver of unknown class. `None` when a value is no named object or heki does not see it, or no construction
    /// binds one; too many past [`CHA_CANDIDATE_LIMIT`] objects.
    pub(crate) fn constructed_value(&self, class: &str, attr: &str) -> Option<ConstructedValue> {
        let class = self.canonical(class);
        if !is_private_class(&class) {
            return None;
        }
        let key = (class.clone(), attr.to_owned());
        self.kept(&self.constructed_values, key, || {
            let mut family = self.subclasses_of(&class, Asker::Tests);
            family.push(class.clone());
            // A public subclass may be constructed by code heki does not check.
            let closed = self.family_private(&class)
                && (family.iter()).all(|c| self.binds_from_constructor(c, attr));
            if !closed {
                return None;
            }
            let mut named: BTreeSet<Box<str>> = BTreeSet::new();
            let mut made = false;
            let classes = family.iter().map(|c| (c.as_str(), attr));
            // A store under a name heki cannot read binds no named object.
            let unnamed = family.iter().map(|c| (c.as_str(), ANY_FIELD));
            let unknown = [(ANY_CLASS, attr), (ANY_CLASS, ANY_FIELD)];
            for (i, (c, a)) in classes.chain(unnamed).chain(unknown).enumerate() {
                self.read(|k| k.note(KeyKind::ClassFact, &held_key(c, a)));
                match self.held_values.get(&(c.to_owned(), a.to_owned())) {
                    Some(BoundObjects::Open) => return None,
                    Some(BoundObjects::Named { names, .. }) => {
                        made |= i < family.len();
                        named.extend(names.iter().cloned());
                    }
                    None => {}
                }
            }
            // A deletion through a receiver of unknown class leaves a read to find what the
            // instance's class binds.
            if self.attr_deleted_untyped(attr) {
                for c in &family {
                    match self.deleted_value(c, attr) {
                        BoundObjects::Open => return None,
                        BoundObjects::Named { names, .. } => named.extend(names),
                    }
                }
            }
            if !made || named.is_empty() {
                return None;
            }
            if named.len() > CHA_CANDIDATE_LIMIT {
                return Some(ConstructedValue::TooMany);
            }
            let mut names: Vec<String> = named.into_iter().map(String::from).collect();
            let value = match names.len() {
                1 => Ty::Ref(names.pop()?),
                _ => Ty::OneOf(names.into()),
            };
            Some(ConstructedValue::Of(value))
        })
    }

    /// The parameters of the hand-written `__init__` constructing an instance of exactly
    /// `class` whose attribute holds the argument as passed while the instance lives
    /// ([`Self::init_holds_given`]).
    pub(crate) fn injected_params(&self, class: &str) -> Vec<HeldParam> {
        let class = self.canonical(class);
        let Some((_, decl, init)) = self.constructor_init(&class) else {
            return Vec::new();
        };
        init_held_params(decl, init, |attr| self.init_holds_given(&class, attr))
    }

    /// Whether an instance of exactly the class `class` holds in `attr` what its construction
    /// passed for the parameter the `__init__` it runs stores there as passed: that store is
    /// the only one of the name in its module ([`super::ClassDecl::init_alone`]), no other class
    /// along the MRO stores it, and no other code may ([`Self::only_seen_stores`],
    /// [`Self::stored_outside_constructor`]).
    fn init_holds_given(&self, class: &str, attr: &str) -> bool {
        let class = self.canonical(class);
        let Some((owner, decl, _)) = self.constructor_init(&class) else {
            return false;
        };
        decl.init_alone.iter().any(|a| &**a == attr)
            && self.only_seen_stores(&class, &owner, attr)
            && !self.stored_outside_constructor(&class, attr)
            && self.mro(&class).iter().all(|c| {
                *c == owner || (self.class(c)).is_none_or(|d| self.attr_store(c, d, attr).is_none())
            })
    }

    /// Whether an instance of exactly the class `class` holds in `attr` what its construction
    /// bound or what another store through a receiver of a class heki knows bound, whose
    /// values join ([`FieldValues::held`]): a field of a generated constructor
    /// ([`Self::field_binds`]), or an attribute the `__init__` it runs stores a parameter in
    /// ([`super::ClassDecl::init_params`], [`Self::only_seen_stores`]).
    fn binds_from_constructor(&self, class: &str, attr: &str) -> bool {
        if self.field_binds(class, attr, OtherStores::Joined) {
            return true;
        }
        let Some((owner, decl, _)) = self.constructor_init(class) else {
            return false;
        };
        let stored = decl.init_params.iter().any(|(a, _)| &**a == attr);
        stored && self.only_seen_stores(class, &owner, attr)
    }

    /// The project class whose `__init__` constructing an instance of exactly `class` runs, its
    /// declaration, and that method: the first along the MRO defining one, past no base outside
    /// the project (`object` among them), where no project class along the MRO defines
    /// `__new__` or a metaclass, which may make the instance otherwise or run `__init__` with
    /// other arguments.
    pub(super) fn constructor_init(
        &self,
        class: &str,
    ) -> Option<(String, &super::ClassDecl, &FunctionDecl)> {
        let makes = |d: &super::ClassDecl| d.custom_metaclass || d.members.contains("__new__");
        let mro = self.mro(class);
        let decls = mro.iter().map(|c| {
            self.read(|k| k.note(KeyKind::ClassFact, c));
            (c, self.class(c))
        });
        let mut init = None;
        for (c, d) in decls {
            match d {
                Some(d) if makes(d) => return None,
                Some(d) if init.is_none() && d.members.contains("__init__") => init = Some((c, d)),
                Some(_) => {}
                None if init.is_none() => return None,
                None => {}
            }
        }
        let (c, d) = init?;
        let key = self.own_method(c, "__init__")?;
        Some((c.clone(), d, self.function_decl(&key)?))
    }

    /// Whether every store of `attr` into an instance of exactly `class` other than the one the
    /// `__init__` of `owner` makes through `self` is one whose value joins
    /// ([`FieldValues::held`]): no property or attribute hook of the name; no class whose code
    /// may store into the instance ([`Self::instance_family`]) defines `__setattr__` (which
    /// decides what a store keeps) or a method of the name, binds the name in its body, or,
    /// past `owner`, stores a parameter of its own `__init__` in it (which runs through
    /// `super().__init__(...)` with arguments no construction shows); and no store of it, or of
    /// a name heki cannot read, goes through a receiver of no class heki knows.
    fn only_seen_stores(&self, class: &str, owner: &str, attr: &str) -> bool {
        self.read(|k| k.note(KeyKind::PropertyName, attr));
        if self.property_names.contains(attr)
            || self.attr_stored_untyped(attr)
            || self.attr_read(class, attr).runs_hook(false)
        {
            return false;
        }
        self.instance_family(class).iter().all(|c| {
            self.read(|k| k.note(KeyKind::ClassFact, c));
            // A base outside the project may store the attribute itself.
            self.class(c).is_some_and(|d| {
                let base_init = c != owner && d.init_params.iter().any(|(a, _)| &**a == attr);
                !base_init
                    && !d.members.contains("__setattr__")
                    && self.own_method(c, attr).is_none()
                    && self.class_aliases(c, attr, super::Asker::Production).is_none()
                    && !self.stores_any_attr(c, d)
                    // Built once for every reader of the declarations: asks as production code.
                    && !self.rebound_elsewhere(&format!("{c}.{attr}"), super::Asker::Production)
            })
        })
    }
}

/// [`ProjectDecls::field_values`], by class and field.
pub(super) type JoinedBound = FxHashMap<(String, String), Changeable>;

/// Parameters of project functions, by the function's fqn and the position
/// ([`BoundObjects::Named`]).
type Params = BTreeSet<(Box<str>, u8)>;

/// [`ProjectDecls::held_values`], by class and attribute.
pub(super) type JoinedHeld = FxHashMap<(String, String), BoundObjects>;

/// What [`ProjectDecls::constructed_value`] finds.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum ConstructedValue {
    /// The named objects every construction binds: one name, or [`Ty::OneOf`].
    Of(Ty),
    /// More objects than a call through the attribute is resolved to.
    TooMany,
}

/// The arguments of a call [`Values::pass_to`] reads.
struct Passing<'c> {
    /// The call binds the callee's receiver (its parameter 0) itself.
    receiver_bound: bool,
    args: &'c [VarId],
    kwargs: &'c [(Option<String>, VarId)],
    star_from: Option<u8>,
}

/// What a call leaving the parameter `k` of `decl` unbound passes there: nothing for a required
/// one (the call raises `TypeError`) or a `None` default; any value for another default.
fn default_passed(decl: &FunctionDecl, k: u8) -> BoundObjects {
    let i = usize::from(k);
    let required = if i < usize::from(decl.positional_params) {
        k < decl.required_positional
    } else {
        let bit = i - usize::from(decl.positional_params);
        bit < 8 && decl.required_keyword_only >> bit & 1 == 1
    };
    let none_default = (decl.defaults.iter()).any(|(at, fact)| {
        *at == k && fact.exact && fact.class.as_deref() == Some(crate::ConstClass::None.name())
    });
    if required || none_default {
        BoundObjects::nothing()
    } else {
        BoundObjects::Open
    }
}

/// The key of [`FieldValues::passed`] standing for every project function named `name` (the last
/// name of its qualname), or every function with [`ANY_FIELD`].
fn any_named(name: &str) -> String {
    format!("{ANY_CLASS}.{name}")
}

/// The position of [`FieldValues::passed`] standing for every parameter.
const ANY_PARAM: u8 = u8::MAX;

/// The class a copy of an object of unknown class binds fields of ([`FieldValues::bound`]): any.
const ANY_CLASS: &str = "*";

/// The field such a copy binds when it unpacks a mapping of them or passes positions: any.
const ANY_FIELD: &str = "*";

/// The key of the declarations' read log ([`super::KeyKind::ClassFact`]) an answer of
/// [`ProjectDecls::field_rejects_changes`] notes for what the modules bind to the field `attr`
/// of the class `class`.
pub(super) fn field_key(class: &str, attr: &str) -> String {
    format!("{class}.{attr}")
}

/// The key an answer of [`ProjectDecls::constructed_value`] notes for what the modules'
/// constructions bind to the attribute `attr` of the class `class`: after a `=`, which no fqn
/// starts with.
pub(super) fn held_key(class: &str, attr: &str) -> String {
    format!("={class}.{attr}")
}
