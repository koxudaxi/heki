//! What a store's receiver may be, as far as inference tells.

use heki_ir::VarId;

use super::{CLASS_FIRST_METHODS, Classifier, is_any_callable, of_any_class};
use crate::types::{Obj, Opening, Ty};

impl Classifier<'_, '_> {
    /// Whether the receiver `obj` is established as the class object of project classes, or of
    /// their subclasses, and of nothing else ([`Self::class_objects`]): a class's name, `cls`
    /// of a class method, or `self` of a method Python hands a class first.
    pub(super) fn known_class_objects(&self, obj: VarId) -> bool {
        let selfs = self.s.selfs.as_ref();
        if selfs.is_some_and(|(_, selfs)| selfs.contains(&obj)) {
            return true;
        }
        let project = self.cx.project;
        match self.types.ty(obj) {
            Some(Ty::Ref(c) | Ty::Class(c)) => project.is_project_class(c),
            Some(Ty::OneOf(names)) => names.iter().all(|c| project.is_project_class(c)),
            _ => false,
        }
    }

    /// Whether the receiver `obj` may be a class object: any value heki does not establish as
    /// an instance. `self` of a method (and `super()` there) is one, except in the methods
    /// Python hands a class first ([`CLASS_FIRST_METHODS`]), and so is a value of a class (what
    /// calling it makes, a parameter or an attribute annotated with it) unless the class may
    /// hold class objects: `type` and `abc.ABCMeta`, `Any`, `object`, and `Callable`
    /// ([`of_any_class`], [`is_any_callable`]), and a project protocol, which a class object
    /// may implement. A project module is none.
    pub(super) fn may_be_class(&self, obj: VarId) -> bool {
        let selfs = self.s.selfs.as_ref();
        if selfs.is_some_and(|(_, selfs)| selfs.contains(&obj)) {
            // Inference types the first parameter of a class method as the class object.
            return CLASS_FIRST_METHODS.contains(&self.s.f.name.as_str());
        }
        let project = self.cx.project;
        let holds_classes = |o: &Obj| {
            matches!(o.class.as_str(), "builtins.type" | "abc.ABCMeta")
                || of_any_class(&o.class)
                || is_any_callable(&o.class)
                || project.protocol(&o.class).is_some()
        };
        match self.types.ty(obj) {
            Some(Ty::Super(_)) => selfs.is_none(),
            Some(Ty::Ref(m)) => project.module(m).is_none(),
            Some(t) if !t.members().is_empty() => t.members().iter().any(holds_classes),
            _ => true,
        }
    }

    /// Whether inference gives the receiver `obj` no class (a parameter without an annotation),
    /// or one any object is of (`object`, `Any`): it may be any class or any instance.
    pub(super) fn of_no_class(&self, obj: VarId) -> bool {
        self.is_candidate(obj)
            || (self.types.ty(obj)).is_none_or(|t| t.obj().is_some_and(|o| of_any_class(&o.class)))
    }

    /// Whether the class of the receiver `obj` is one candidate ([`Opening::Candidate`]), as a
    /// call's argument names it. A store through it is one on that class, and one through a
    /// receiver of no class, as another class's claim that no code stores the name rests on it.
    pub(super) fn is_candidate(&self, obj: VarId) -> bool {
        self.types.ty(obj).and_then(Ty::opening) == Some(Opening::Candidate)
    }

    /// Whether the receiver `obj`, which holds no instance of a class whose stores are joined
    /// ([`Self::holders`]), may hold an instance: inference gives it no class (a parameter
    /// without an annotation), or classes outside the project (`object` and `Any` too, which any
    /// object is of) or protocols. A store through it may bind on an instance of any class.
    pub(super) fn of_no_project_class(&self, obj: VarId) -> bool {
        (self.types.ty(obj)).is_none_or(|t| !t.members().is_empty())
    }

    /// The classes outside the project the receiver `obj` is an instance of, when inference
    /// types it as an instance of such classes and nothing else (`threading.local()`,
    /// `types.SimpleNamespace()`, an `argparse.Namespace` parameter) and it is at hand
    /// ([`Self::at_hand`]) or read from one attribute or global ([`Self::one_load`]): no class
    /// of any object (`Any`, `object`), no value whose class may be another (an open value:
    /// [`Ty::is_open`]), and no value that may be a class object ([`Self::may_be_class`]:
    /// `type`, `Callable`, a protocol). A store through it binds on an object of those classes,
    /// which is an instance of a project class only where
    /// [`ProjectDecls::library_object_may_be`] says one may be; `None` binds none (the store
    /// raises).
    pub(super) fn library_instance(&self, obj: VarId) -> Option<Vec<String>> {
        let project = self.cx.project;
        let t = self.types.ty(obj).filter(|t| !t.is_open())?;
        let outside = |o: &Obj| !project.is_project_class(&o.class) && !of_any_class(&o.class);
        let members = t.members();
        let classes: Vec<String> = (members.iter())
            .filter(|o| o.class != "builtins.NoneType")
            .map(|o| o.class.clone())
            .collect();
        let known = !classes.is_empty()
            && members.iter().all(outside)
            && !self.may_be_class(obj)
            && (self.at_hand(obj) || self.one_load(obj).is_some());
        known.then_some(classes)
    }
}
