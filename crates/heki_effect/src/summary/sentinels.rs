//! The local facts `MUT118` joins across the project: comparisons by identity of an attribute
//! with an `object()` sentinel, and `copy.deepcopy` calls of an object of a project class.

use super::{Extractor, Passed};
use crate::resolver::{Callee, Val};
use crate::{DeepCopySite, SentinelTest};
use heki_ast::Span;
use heki_ir::{InstKind, VarId};

impl<'a> Extractor<'a> {
    /// Record `obj.attr is S` (or `is not`), where `attr_value` holds `obj.attr` and `other`
    /// the `object()` sentinel `S` ([`crate::EffectSummary::sentinel_tests`]): one test per
    /// project class `obj` may be an instance of.
    pub(super) fn sentinel_test(&mut self, attr_value: VarId, other: VarId, span: Span) {
        let Some(InstKind::AttrLoad { obj, attr, .. }) = self.root_def(attr_value) else {
            return;
        };
        let Some(sentinel) = self
            .global_name(other)
            .and_then(|fqn| self.cx.project.object_sentinel(&fqn))
        else {
            return;
        };
        let classes = self.project_classes(*obj);
        if classes.is_empty() {
            return;
        }
        let only = self.one_class(*obj);
        let tests = self.summary.sentinel_tests.get_or_insert_with(Box::default);
        for class_qualname in classes {
            tests.insert(SentinelTest {
                class_qualname,
                attr: attr.clone(),
                sentinel: sentinel.clone(),
                only,
                span,
            });
        }
    }

    /// Record a call of `callee` that is `copy.deepcopy` with one positional argument and no
    /// `memo` (no keyword held either), of an object of a project class ([`crate::EffectSummary::deep_copies`]).
    pub(super) fn deep_copy(&mut self, callee: &Callee, passed: Passed<'_>, span: Span) {
        if !matches!(callee, Callee::External(fqn) if fqn == "copy.deepcopy") {
            return;
        }
        let ([arg], [], None, true) = (
            passed.args,
            passed.kwargs,
            passed.star_from,
            passed.held.is_empty(),
        ) else {
            return;
        };
        let mut classes = self.project_classes(*arg);
        let items = classes.is_empty();
        if items {
            classes = self.item_classes(*arg);
        }
        if classes.is_empty() {
            return;
        }
        let only = self.one_class(*arg);
        self.summary
            .deep_copies
            .get_or_insert_with(Box::default)
            .insert(DeepCopySite {
                classes,
                only,
                items,
                span,
            });
    }

    /// The project classes the items of `var` may be instances of, when it holds a generic
    /// container, as for an attribute of its type
    /// ([`crate::resolver::ProjectDecls::classes_in_container`]): by the members of its type that
    /// its value, narrowed by the checks, may still be.
    fn item_classes(&self, var: VarId) -> Vec<String> {
        let classes: &[String] = match self.val(var) {
            Some(Val::Inst(c, _)) => std::slice::from_ref(c),
            Some(Val::Union(cs)) => cs,
            _ => &[],
        };
        let Some(ty) = self.inferred.ty(var) else {
            return Vec::new();
        };
        let keep = |class: &str| classes.iter().any(|c| c == class);
        self.cx
            .project
            .classes_in_container(ty, keep, self.cx.asker())
    }

    /// Whether `var`'s object is an instance of one project class or, under R2, of a project
    /// subclass (by construction or annotation): no union, and no protocol, whose
    /// implementations are listed structurally.
    fn one_class(&self, var: VarId) -> bool {
        let project = self.cx.project;
        matches!(self.val(var), Some(Val::Inst(c, _))
            if project.is_project_class(c) && project.protocol_implementers(c, self.cx.asker()).is_none())
    }

    /// The instruction defining the value `var` copies, through copies (`FnShape::copy_root`,
    /// a table built once per function).
    fn root_def(&self, var: VarId) -> Option<&'a InstKind> {
        let shape: &'a heki_ir::walk::FnShape<'a> = self.shape;
        shape.inst(shape.copy_root(var)).map(|i| &i.kind)
    }

    /// The fqn of the module-level name `var` holds: a global of the module, a name one of its
    /// imports binds (and nothing in the module binds again), or a member of a module
    /// (`sentinels.MISSING`).
    fn global_name(&self, var: VarId) -> Option<String> {
        match self.root_def(var)? {
            InstKind::LoadGlobal { name, .. } => match self.cx.module.imports.get(name) {
                Some(_) => self.cx.module.fixed_import(name).cloned(),
                None => Some(format!("{}.{name}", self.cx.module.module_name)),
            },
            InstKind::AttrLoad { obj, attr, .. } => match self.val(*obj)? {
                Val::Ref(module) => Some(format!("{module}.{attr}")),
                _ => None,
            },
            _ => None,
        }
    }
}
