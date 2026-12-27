//! The fields a generated constructor binds, across the bases of its class.

use heki_kb::LiteralValue;
use std::borrow::Cow;
use std::sync::Arc;

use super::super::{
    ClassDecl, KeptAnswers, KeyKind, NAMED_TUPLE_BASES, PLAIN_BASES, ProjectDecls, Symbol,
};
use super::{ConstructedValue, Generated, InitField, InitFields};

/// The answers of [`ProjectDecls::constructor_fields`] so far, by class, and of
/// [`ProjectDecls::constructed_value`], by class and attribute.
#[derive(Debug, Default)]
pub(in crate::resolver) struct Constructions {
    pub(in crate::resolver) fields: KeptAnswers<String, Option<Arc<[InitField]>>>,
    pub(super) values: KeptAnswers<(String, String), Option<ConstructedValue>>,
}

/// The literal defaults a field specifier's signature gives `init` and `kw_only`
/// ([`ProjectDecls::specifier_defaults`]).
#[derive(Debug, Clone, Copy, Default)]
struct OmittedFlags {
    init: Option<bool>,
    kw_only: Option<bool>,
}

/// The methods whose definition in the class makes its constructor bind something other than
/// its fields, or its instances hold something else in them.
pub(super) const CONSTRUCTION_HOOKS: &[&str] = &[
    "__init__",
    "__new__",
    "__post_init__",
    "__setattr__",
    "__getattr__",
    "__getattribute__",
];

/// Whether a dataclass deriving from the undecorated class `d` has the constructor its fields
/// say: the generated `__init__` replaces the one of `d`, but runs its other hooks.
fn leaves_constructor(d: &ClassDecl) -> bool {
    let decorated = !d.decorators.is_empty() || d.unresolved_decorator || d.transform.is_some();
    let unread = d.dynamic_body || !d.other_bases.is_empty();
    let made_elsewhere = d.custom_metaclass || d.other_custom_metaclass;
    let mut hooks = CONSTRUCTION_HOOKS.iter().filter(|m| **m != "__init__");
    !(decorated || unread || made_elsewhere) && !hooks.any(|m| d.members.contains(*m))
}

impl ProjectDecls {
    /// The fields calling exactly the class `class` binds, in the order its positions bind
    /// them, the keyword-only ones after them: a `NamedTuple` class's own, or those of a
    /// dataclass and its dataclass bases, or of a class a `dataclass_transform` builds
    /// (`ProjectDecls::built`) and its bases it builds, a base's first and a field the class declares
    /// again keeping the base's place ([`ClassDecl::init_fields`]). Each class's own
    /// fields are keyword-only as its own setting says, a base's whatever the class's. The class
    /// carrying a transform for the classes deriving from it adds no fields, and has none of its
    /// own. A field bound to a field specifier call ([`super::Specifier`]) is one where the transform
    /// building its class lists the callee: its `kw_only=` wins over the class's setting, and its
    /// `alias=` is the keyword binding it. `None` when another constructor runs: a base that is
    /// no such class or plain base, or a metaclass other than one carrying the transform
    /// ([`Self::metaclass_runs_code`]); when whether a built class's fields are keyword-only is
    /// not known; for a specifier the transform does not list, whose signature heki does not read
    /// or leaves the field out of the constructor ([`Self::specifier_defaults`]), or two fields
    /// one keyword binds; for a dataclass with an undecorated project base that may change what
    /// the constructor binds ([`leaves_constructor`]), derives from a dataclass itself, or binds a
    /// name a field has, which is the default of the field; and for a protocol, which makes no
    /// instances.
    pub(crate) fn constructor_fields(&self, class: &str) -> Option<Arc<[InitField]>> {
        let class = self.canonical(class);
        self.read(|k| k.note(KeyKind::ClassFact, &class));
        let decl = self.class(&class)?;
        let own = decl.init_fields.as_deref()?;
        self.kept(&self.constructions.fields, class.clone(), || {
            self.joined_fields(&class, decl, own)
        })
    }

    /// [`Self::constructor_fields`] of `class`, declared as `decl` with the fields `own`: one
    /// pass over its MRO, which looks at what each class declares itself.
    fn joined_fields(
        &self,
        class: &str,
        decl: &ClassDecl,
        own: &InitFields,
    ) -> Option<Arc<[InitField]>> {
        let unbuilt = own.by == Generated::Transform && !self.built.contains_key(class);
        if self.metaclass_runs_code(decl) || unbuilt || self.is_protocol(class) {
            return None;
        }
        if own.by == Generated::NamedTuple {
            let plain = decl
                .bases
                .iter()
                .all(|b| PLAIN_BASES.contains(&self.canonical(b).as_str()));
            return plain.then(|| Arc::from(&*own.fields));
        }
        let mut out: Vec<Cow<'_, InitField>> = Vec::new();
        let mut plain: Vec<&ClassDecl> = Vec::new();
        for c in self.mro(class).iter().rev() {
            if PLAIN_BASES.contains(&c.as_str()) && !NAMED_TUPLE_BASES.contains(&c.as_str()) {
                continue;
            }
            self.read(|k| k.note(KeyKind::ClassFact, c));
            let d = self.class(c)?;
            if matches!(own.by, Generated::Dataclass { .. }) && leaves_constructor(d) {
                // Python reads the fields a plain class inherits again at its own place: one
                // that derives from a dataclass does so directly or through another of these.
                let adds_none = |b: &String| {
                    self.class(&self.canonical(b))
                        .is_none_or(leaves_constructor)
                };
                if !d.bases.iter().all(adds_none) {
                    return None;
                }
                plain.push(d);
                continue;
            }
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
        if (out.iter()).any(|f| plain.iter().any(|d| d.body_binds(&f.name))) {
            return None;
        }
        let mut keywords: Vec<&str> = out.iter().map(|f| f.keyword()).collect();
        keywords.sort_unstable();
        if keywords.windows(2).any(|w| w[0] == w[1]) {
            return None;
        }
        let (positional, keyword): (Vec<_>, Vec<_>) = out.into_iter().partition(|f| !f.kw_only);
        let ordered = positional.into_iter().chain(keyword);
        Some(ordered.map(Cow::into_owned).collect())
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
}
