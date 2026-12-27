//! The `__test__` attributes that tell pytest what to collect ([`PytestDecls::test_flags`]).

use super::{PytestDecls, ReadNames};
use crate::resolver::{Asker, ModuleDecls, TypeCtx};
use heki_ir::{ConstLiteral, InstKind, IrFunction, VarId};
use rustc_hash::FxHashMap;

/// The attribute of a module, class, or function that tells pytest whether to collect it.
pub(super) const TEST_FLAG: &str = "__test__";

/// The `__test__` of the module `m` (`place` `""`) or of its function `place` is set false.
pub(super) fn opted_out(m: &ModuleDecls, place: &str) -> bool {
    let flags = m.pytest.as_deref().map(|d| &d.test_flags);
    flags.and_then(|flags| flags.get(place)) == Some(&false)
}

impl PytestDecls {
    /// The literal `__test__` values `body` sets ([`Self::test_flags`]): a class body's own, and
    /// for a module body its own and those it sets on its functions and classes.
    pub(super) fn read_test_flags(
        &mut self,
        body: &IrFunction,
        defs: &FxHashMap<VarId, &InstKind>,
        read_names: &mut ReadNames<'_>,
    ) {
        let mut found: Vec<(String, VarId)> = Vec::new();
        for i in body.blocks.iter().flat_map(|b| &b.insts) {
            match &i.kind {
                InstKind::StoreGlobal { name, value } if name == TEST_FLAG => {
                    found.push((String::new(), *value));
                }
                InstKind::AttrStore { obj, attr, value } if attr == TEST_FLAG => {
                    found.push((read_names.dotted(*obj).unwrap_or_default(), *value));
                }
                kind if body.is_class_body => {
                    let named = kind.dst().filter(|&d| body.var_name(d) == Some(TEST_FLAG));
                    found.extend(named.map(|d| (body.qualname.clone(), d)));
                }
                _ => {}
            }
        }
        for (place, var) in found {
            match defs.get(&read_names.shape.copy_root(var)) {
                Some(InstKind::Const {
                    literal: ConstLiteral::Bool(set),
                    ..
                }) => self.test_flags.insert(place, *set),
                // A value heki cannot read: pytest's default holds as far as heki knows.
                _ => self.test_flags.remove(&place),
            };
        }
    }
}

impl TypeCtx<'_> {
    /// The `__test__` pytest reads of the project class `class` (fqn): its own, or that of the
    /// first base setting one ([`PytestDecls::test_flags`]). `None` where none does, and where
    /// heki cannot read the value.
    pub(super) fn test_flag(&self, class: &str) -> Option<bool> {
        (self.project.mro_of(class).iter())
            .filter(|c| self.project.is_project_class(c))
            .find_map(|c| {
                let (module, decls) = self.project_module_of(c)?;
                let qualname = c[module.len()..].strip_prefix('.')?;
                let pytest = decls.pytest.as_deref();
                let set = pytest.and_then(|d| d.test_flags.get(qualname).copied());
                let own = decls.classes.get(qualname);
                let sets = set.is_some() || own.is_some_and(|d| d.body_binds(TEST_FLAG));
                sets.then_some(set)
            })
            .flatten()
    }

    /// Whether pytest may collect the tests the project class `class` (fqn) defines: on the
    /// class, or on a subclass that sets the `__test__` it inherits to another value.
    pub(super) fn may_collect(&self, class: &str) -> bool {
        let on = |class: &str| self.test_flag(class) != Some(false);
        on(class) || (self.project.subclasses_of(class, Asker::Tests).iter()).any(|sub| on(sub))
    }
}
