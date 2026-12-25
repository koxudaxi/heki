//! Writes of an attribute under a name heki cannot read (`setattr(obj, name, v)`).

use super::{Extractor, Owner};
use crate::imports::ImportChange;
use crate::resolver;
use crate::{ClassObjectOf, NameEnds, Unresolved, WriteKind};
use heki_ast::Span;

/// What heki knows of an attribute name it cannot read ([`crate::UnresolvedWriteSite`]).
#[derive(Debug, Clone, Default)]
pub(super) struct ComputedName {
    /// The parameter of the function the name is, as itself.
    pub(super) param: Option<u8>,
    pub(super) ends: Option<Box<NameEnds>>,
    /// [`crate::UnresolvedWriteSite::names_function`].
    pub(super) function: bool,
}

/// Which classes a write under a name heki cannot read may add an attribute to
/// ([`Unresolved::Name`] rather than [`Unresolved::Existing`]).
#[derive(Debug, Clone, Copy)]
pub(super) enum Adds<'s> {
    /// Every class: the name is computed at run time.
    Any,
    /// Those that not every one of these classes is or derives from: the name is a key of the
    /// namespace of an instance of one of them, or a field one declares
    /// ([`resolver::stores::AttrName::KeyOf`]).
    UnlessKeysOf(&'s [String]),
    /// None: the write removes the attribute.
    Nothing,
}

impl Adds<'_> {
    fn to(self, project: &resolver::ProjectDecls, class: &str) -> bool {
        match self {
            Self::Any => true,
            Self::UnlessKeysOf(sources) => {
                !(sources.iter()).all(|s| project.keys_exist_in(s, class))
            }
            Self::Nothing => false,
        }
    }
}

impl Extractor<'_> {
    /// A computed attribute name written on `owner`'s object (`setattr(obj, name, v)`,
    /// `obj.__dict__[name] = v`): unresolved when the object has a project class or is the class
    /// object of one, or when heki knows nothing of its class. `adds` tells which of the classes
    /// it may add an attribute to, and `name` what heki knows of the name.
    pub(super) fn computed_name(
        &mut self,
        owner: &Owner,
        (adds, name): (Adds<'_>, ComputedName),
        kind: WriteKind,
        span: Span,
    ) {
        // A computed name may be `__class__` of a module. `sys` itself, handed to `setattr`, is
        // followed as a value of the import system.
        if !owner.is_self {
            self.import_change |= ImportChange::Order;
        }
        if let Some(var) = owner.var {
            self.change_object(var, span);
        }
        // Any name of a project module: one of its namespace targets, which no constant names
        // here.
        let module = (owner.var.and_then(|v| self.named_holder(v)))
            .and_then(|(module, project)| project.then(|| module.to_owned()));
        let of_module = || ComputedName {
            ends: name.ends.clone(),
            ..ComputedName::default()
        };
        if let Some(module) = module {
            let what = Unresolved::Module(module);
            self.unresolved_named(what, None, (kind, span), of_module(), None, None);
        }
        // Any name of a module heki does not name.
        if owner.any_module {
            let what = Unresolved::AnyModule(None);
            self.unresolved_named(what, owner.var, (kind, span), of_module(), None, None);
        }
        // A name heki cannot read may be any attribute of the object.
        match owner.param.clone() {
            Some((i, None)) => self.mutate_param(i, crate::COMPUTED_ATTR_PATH.to_owned(), span),
            Some((i, Some(path))) => self.change_below_param_attr(i, path, span),
            None => self.change_param_element(owner.var, owner.typed_classes.is_empty(), span),
        }
        for class in &owner.typed_classes {
            let what = if adds.to(self.cx.project, class) && !self.restores_state(owner, class) {
                Unresolved::Name(class.clone())
            } else {
                Unresolved::Existing(class.clone())
            };
            self.unresolved_named(what, owner.var, (kind, span), name.clone(), None, None);
        }
        // On a class object, any attribute of the class: no instance gets one of its own. Its
        // namespace takes no store (`vars(Parser)[name] = v` raises).
        if kind != WriteKind::DictDirect
            && let Some(class) = owner.var.and_then(|v| self.named_class(v))
        {
            let what = Unresolved::Existing(class);
            self.unresolved_named(what, owner.var, (kind, span), name.clone(), None, None);
        }
        // On an object of unknown class, any attribute of any object, also when the function's
        // own parameter is declared a class object (`cls: type[T]`).
        if owner.typed_classes.is_empty() && owner.unknown_class {
            let class_object = self
                .class_object_param(owner)
                .then_some(ClassObjectOf::Unnamed);
            let what = Unresolved::Anything;
            self.unresolved_named(what, owner.var, (kind, span), name, None, class_object);
        }
    }

    /// Whether `owner`'s object is the function's own parameter, as itself, whose annotation
    /// declares a class object ([`resolver::ModuleDecls::declares_class_object`]: `type[T]`,
    /// `type[Any]`, `type`) of a class heki cannot name.
    fn class_object_param(&self, owner: &Owner) -> bool {
        let Some((i, None)) = owner.param else {
            return false;
        };
        let annotation = (self.f.params.get(usize::from(i))).and_then(|p| p.annotation.as_deref());
        owner.unknown_class
            && annotation.is_some_and(|text| self.cx.module.declares_class_object(self.f, text))
    }

    /// Whether the function is the `__setstate__` of `class` storing into its own instance, and
    /// every store under a name heki cannot read that the class's module makes is that method's
    /// restore of what an instance held ([`resolver::ProjectDecls::restores_held_state`]): it puts back the
    /// attributes an instance had when pickle or copy took the state, so it adds none.
    fn restores_state(&self, owner: &Owner, class: &str) -> bool {
        owner.is_self
            && self
                .key
                .qualname
                .strip_suffix(".__setstate__")
                .is_some_and(|q| {
                    class
                        .strip_prefix(self.key.module.as_str())
                        .and_then(|c| c.strip_prefix('.'))
                        == Some(q)
                })
            && self.cx.project.restores_held_state(class)
    }
}
