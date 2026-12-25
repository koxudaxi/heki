//! The attribute stores as Advisory resolution reads them, and what a module's code tells of the
//! `__all__` lists it changes through a module object or a namespace ([`UnnamedStores`]).

use super::super::{Asker, KeyKind, ModuleDecls, ProjectDecls, names_in_one, tables};
use super::{AttrName, AttrOp, Classifier, Ty, raw_attr_op, sees};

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
use heki_ir::small::SmallSet;
use heki_ir::walk::Metered;
use heki_ir::{InstKind, VarId};
use rustc_hash::FxHashSet;
use serde::{Deserialize, Serialize};

/// What a module's code binds through a module object or its namespace
/// ([`super::StoresElsewhere::unnamed_stores`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnnamedStores {
    /// The globals it binds by name through its own module object, which no statement of it
    /// names (`sys.modules[__name__].fetch = f`).
    #[serde(default, skip_serializing_if = "SmallSet::is_empty")]
    pub own_globals: SmallSet<String>,
    /// The modules whose `__all__` it binds or changes through a module object or its namespace,
    /// by name, and [`ANY_MODULE`] for one heki does not know
    /// (`sys.modules[f.__module__].__all__.append(f.__name__)`,
    /// `f.__globals__["__all__"].append(f.__name__)`). Another module whose attribute it changes
    /// is in [`super::StoresElsewhere::globals`].
    #[serde(default, skip_serializing_if = "SmallSet::is_empty")]
    pub listing: SmallSet<String>,
    /// It binds or changes the item `"__all__"` of a mapping heki does not know
    /// (`table["__all__"].append(name)`): data of the project, unless some code hands it the
    /// namespace of a module ([`Self::namespaces`]).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub lists_in_mapping: bool,
    /// The modules whose namespace its code hands on as a value (`add(f.__globals__, name)`,
    /// `return vars(module)`), by name, and [`ANY_MODULE`].
    #[serde(default, skip_serializing_if = "SmallSet::is_empty")]
    pub namespaces: SmallSet<String>,
}

/// The name standing for any module in [`UnnamedStores::listing`] and
/// [`UnnamedStores::namespaces`]: no module's name is empty.
pub(super) const ANY_MODULE: &str = "";

impl UnnamedStores {
    pub(in super::super) fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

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

/// [`UnnamedStores`] of every module but the test modules, joined.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub(super) struct UnnamedReach {
    /// [`UnnamedStores::listing`] of every module, and the namespaces some code hands on where
    /// some code changes the `"__all__"` of a mapping heki does not know.
    listing: Metered<FxHashSet<String>, tables::UnnamedListing>,
}

/// The key an answer about `fqn` notes: the fqn after an ampersand, which no fqn starts with.
fn reach_key(fqn: &str) -> String {
    format!("&{fqn}")
}

impl UnnamedReach {
    /// The keys whose answers differ in `after`.
    pub fn changes(&self, after: &Self, out: &mut SmallSet<String>) {
        out.extend(names_in_one(&self.listing, &after.listing).map(|fqn| reach_key(fqn)));
    }
}

impl ProjectDecls {
    /// [`UnnamedReach`] of the project.
    pub(super) fn unnamed_reach(&self) -> UnnamedReach {
        let mut listing: FxHashSet<String> = FxHashSet::default();
        let mut namespaces: FxHashSet<String> = FxHashSet::default();
        let mut lists_in_mapping = false;
        for m in self.modules.values().filter(|m| !m.test_module) {
            let Some(stores) = m.stores_elsewhere.as_deref().map(|s| &s.unnamed_stores) else {
                continue;
            };
            listing.extend(stores.listing.iter().cloned());
            lists_in_mapping |= stores.lists_in_mapping;
            namespaces.extend(stores.namespaces.iter().cloned());
        }
        if lists_in_mapping {
            listing.extend(namespaces);
        }
        UnnamedReach {
            listing: Metered::new(listing),
        }
    }

    /// Whether production code may bind a global heki cannot name in the project module `m`
    /// through the module object, by the module's name.
    pub(in super::super) fn binds_unnamed_global(&self, m: &ModuleDecls) -> bool {
        let module = m.module_name.as_str();
        self.read(|k| k.note(KeyKind::GrownGlobal, module));
        self.elsewhere.unnamed.contains_key(module)
    }

    /// Whether production code may bind or change the `__all__` of the project module `m` through
    /// a module object ([`UnnamedStores::listing`]) or an import of it, so that it lists other
    /// names than the module's own statements give it.
    pub(in super::super) fn listing_changed(&self, m: &ModuleDecls) -> bool {
        let module = m.module_name.as_str();
        let all = format!("{module}.__all__");
        self.read(|k| k.note(KeyKind::GrownGlobal, &all));
        self.read(|k| k.note(KeyKind::GrownGlobal, &reach_key(module)));
        self.read(|k| k.note(KeyKind::GrownGlobal, &reach_key(ANY_MODULE)));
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
    /// the module object: another module by name (`pkg.fetch = f`), or any code through a
    /// receiver that may be any module. The module's own such stores decide
    /// [`ModuleDecls::binds_unnamed`].
    pub fn bound_after_module_body(&self, module: &str, name: &str) -> bool {
        let module = (self.module(module)).map_or(module, |m| m.module_name.as_str());
        self.read(|k| k.note(KeyKind::GrownGlobal, module));
        self.read(|k| k.note(KeyKind::GrownGlobal, &super::any_module_key(name)));
        let stored = |by: Option<&Asker>| by.is_some_and(|by| sees(*by, Asker::Production));
        self.rebound_elsewhere(&format!("{module}.{name}"), Asker::Production)
            || stored(self.elsewhere.any_module_globals.get(name))
            || self.elsewhere.unnamed.contains_key(module)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::super::super::{DeclPasses, StoresElsewhere};
    use super::*;

    /// An answer about the `__all__` of a module depends on the code that changes the list of a
    /// module heki does not know, wherever that code is.
    #[test]
    fn an_answer_about_a_listing_notes_changes_of_any_module() {
        let module = |name: &str, listing: &[&str]| {
            let stores = UnnamedStores {
                listing: listing.iter().map(|m| (*m).to_owned()).collect(),
                ..UnnamedStores::default()
            };
            Arc::new(ModuleDecls {
                module_name: name.to_owned(),
                stores_elsewhere: (!listing.is_empty()).then(|| {
                    Box::new(StoresElsewhere {
                        unnamed_stores: stores,
                        ..StoresElsewhere::default()
                    })
                }),
                ..ModuleDecls::default()
            })
        };
        for listed in [ANY_MODULE, "pkg"] {
            let mut passes = DeclPasses::new([module("pkg", &[]), module("tools", &[])]);
            let (changed, reads) = {
                let project = passes.completed();
                project.record(|| project.listing_changed(project.module("pkg").unwrap()))
            };
            assert!(!changed);
            let (structure, completed) = passes.known(module("tools", &[listed]));
            let changes = passes.restructure([&structure].into_iter());
            let (changes, _) =
                passes.put_completed([(&structure, &completed)].into_iter(), changes);
            let project = passes.completed();
            assert!(project.listing_changed(project.module("pkg").unwrap()));
            assert!(reads.intersects(&changes), "{listed:?}");
        }
    }
}
