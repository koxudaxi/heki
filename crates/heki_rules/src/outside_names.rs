//! What says that the name of a contract entry is outside the project: the modules the project
//! defines at its top level and those its files import from outside it, once per state of the
//! index, for the matchers of the entries and for the warnings about entries naming nothing.

use crate::{CheckContext, DottedPattern, has_glob_syntax};
use heki_effect::ProjectIndex;
use heki_effect::imports::Named;
use heki_ir::walk::Answer;
use rustc_hash::FxHashSet;
use std::sync::{Arc, OnceLock};

/// The holder standing for every module and class outside the project (`<external>._*`).
pub(crate) const EXTERNAL: &str = "<external>";

/// What an entry of a key naming callees names outside the project, and nothing in it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum OutsideOnly {
    /// `<external>.<name>`: the symbols of this last name, whatever module or class holds them.
    AnyHolder(DottedPattern),
    /// The members of the module outside the project that the entry starts with
    /// ([`CheckContext::names_module_outside`]).
    Module,
}

/// Whether `name` is public API although it starts with an underscore: a dunder (`__len__`) or
/// sunder (`_missing_`) name, or a member of the `collections.namedtuple` API (`_replace`). A
/// glob under [`EXTERNAL`] leaves these out of the private members it names.
pub(crate) fn is_public_underscore_name(name: &str) -> bool {
    // The names ruff's `flake8-self` (`SLF001`) does not report: dunder and sunder names, and
    // the default of its `ignore-names` setting, whose `_name_` and `_value_` are sunder names.
    const NAMEDTUPLE_API: [&str; 5] =
        ["_asdict", "_field_defaults", "_fields", "_make", "_replace"];
    let inner = name.strip_prefix('_').and_then(|n| n.strip_suffix('_'));
    inner.is_some_and(|n| !n.is_empty()) || NAMEDTUPLE_API.contains(&name)
}

/// The part of `entry` before its first dot or colon.
pub(crate) fn first_name(entry: &str) -> &str {
    entry.split(['.', ':']).next().unwrap_or(entry)
}

/// The first names of the modules of the project, and of those its files import from outside it.
#[derive(Default)]
pub(crate) struct TopLevelModules {
    project: FxHashSet<String>,
    /// Read from every import of the project, so only when an entry asks for it.
    resolved: OnceLock<FxHashSet<String>>,
    /// Read from every file, as `resolved` is.
    written: OnceLock<FxHashSet<String>>,
}

impl TopLevelModules {
    /// Those of the state of `cx`, shared by its contracts ([`CheckContext::name_tables`]).
    pub(crate) fn of(cx: &CheckContext<'_>) -> Arc<Self> {
        let build = || {
            let project = first_names(cx.index.files().values().map(|f| f.module_name.as_str()));
            Arc::new(Self {
                project,
                ..Self::default()
            })
        };
        Arc::clone(cx.name_tables().top_level.get_or_init(build))
    }

    pub(crate) fn in_project(&self, first: &str) -> bool {
        self.project.contains(first)
    }

    /// Whether `first` surely names a module outside the project: one of the standard library, or
    /// one that an import of `index` resolves to. The imports of a stub never run, and what a
    /// file past the limits of the analysis imports is not resolved.
    fn is_outside(&self, index: &ProjectIndex, first: &str) -> bool {
        let resolved = || {
            let imports = index.files().values().filter_map(|f| f.imports());
            let sites = imports.flat_map(|i| &i.sites);
            let named = sites.filter_map(|site| match &site.modules {
                Answer::Known(named) => Some(named.iter()),
                Answer::Open => None,
            });
            first_names(named.flatten().filter_map(|named| match named {
                Named::Module(module) => Some(module.as_str()),
                Named::Under(head) => head.contains('.').then_some(head.as_str()),
            }))
        };
        heki_env::is_stdlib_module(first)
            || !self.in_project(first) && self.resolved.get_or_init(resolved).contains(first)
    }

    /// Whether `first` may name a module outside the project: [`Self::is_outside`], or a name an
    /// import of any file of `index` is written with, whatever it is there.
    pub(crate) fn may_be_outside(&self, index: &ProjectIndex, first: &str) -> bool {
        let written = || {
            let imports = index
                .files()
                .values()
                .flat_map(|f| f.decls.imports.values());
            first_names(imports.map(String::as_str))
        };
        self.is_outside(index, first)
            || !self.in_project(first) && self.written.get_or_init(written).contains(first)
    }
}

/// The parts of the dotted names `names` before their first dots.
fn first_names<'a>(names: impl Iterator<Item = &'a str>) -> FxHashSet<String> {
    let first: FxHashSet<&str> = names.map(first_name).collect();
    first.into_iter().map(str::to_owned).collect()
}

impl CheckContext<'_> {
    /// Whether `entry`, of a key naming callees, names members of a module outside the project
    /// (`resource.*`) and no code of the project: a dotted name whose first name is such a module
    /// and that of no module or class of the project. The dotted suffixes of the project's names
    /// (`Planner.resource`) are then no names it could mean. [`EXTERNAL`] is no module, though
    /// an import by name may be given that text.
    pub(crate) fn names_module_outside(&self, entry: &str) -> bool {
        let first = first_name(entry);
        let dotted = entry[first.len()..].starts_with('.');
        if !dotted || has_glob_syntax(first) || first == EXTERNAL {
            return false;
        }
        let modules = TopLevelModules::of(self);
        !modules.in_project(first)
            && (crate::mut_rules::project_classes(self).ending_in(first))
                .next()
                .is_none()
            && modules.is_outside(self.index, first)
    }
}
