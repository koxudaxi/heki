//! When a workspace is loaded again instead of taking an edit.

use super::Workspace;
use heki_effect::{ModuleLayout, ProjectTree};
use heki_env::{Explain, Problem};
use heki_rules::project::rel_posix;
use std::path::Path;

impl Workspace {
    /// Why the workspace no longer stands for the project and is loaded again: a switch of the
    /// module layout (`src/__init__.py` appearing or disappearing changes every module name
    /// under it, a root `__init__.py` what the imports of the project resolve to), or other
    /// contracts ([`Self::contracts_moved`]).
    pub fn reload_cause(&mut self) -> Option<&'static str> {
        if self.layout_switched(ProjectTree::disk()) || self.found_first_moved() {
            return Some("the module layout changed");
        }
        (self.contracts_moved()).then_some("the values of the names in contract tables changed")
    }

    /// Whether `tree` gives the project another module layout, the names imports find first
    /// aside ([`Self::found_first_moved`]).
    pub fn layout_switched(&self, tree: &ProjectTree) -> bool {
        let env = &self.env;
        let detected = ModuleLayout {
            found_first: env.layout.found_first.clone(),
            ..ModuleLayout::detect_in(&env.root, &env.cfg, tree)
        };
        detected != env.layout
    }

    /// Whether the files that came or went changed which imports may find another file
    /// than heki names ([`ModuleLayout::found_first`]). Then it stays so until the
    /// workspace is loaded again.
    pub fn found_first_moved(&mut self) -> bool {
        self.files_moved = self.files_moved && {
            let files = Vec::from_iter(self.files.keys().map(|p| rel_posix(p, &self.env.root)));
            let layout = &self.env.layout;
            layout.found_first_in(files.iter().map(String::as_str)) != layout.found_first
        };
        self.files_moved
    }

    /// Each file of the workspace with the module it defines, and whether it was read and
    /// parsed.
    pub fn modules(&self) -> impl Iterator<Item = (&Path, &str, bool)> {
        (self.files.iter()).map(|(path, meta)| {
            (
                path.as_path(),
                meta.module_name.as_str(),
                meta.text_digest.is_some(),
            )
        })
    }

    /// Whether the contract tables that hold names stand for other contracts than those loaded:
    /// a module came or went at the place of a name (`org.{domain}.model`).
    pub fn contracts_moved(&self) -> bool {
        let modules = || Vec::from_iter(self.modules().map(|(_, module, _)| module));
        self.env.cfg.holds_names() && self.env.cfg.names_moved(&modules())
    }

    /// Why the checks fail: a table that stands for too many contracts, or the rule option error
    /// the latest check of a file failed on (of the first such file by path), located in the
    /// configuration as `heki check` locates it. An option that names what the project no longer
    /// holds (a `lambda-parameters` pattern whose classes are gone) fails the checks of the files
    /// it reads, which then find nothing, where `heki check` fails with the error. The error
    /// lasts until the checks of those files pass again or the files leave the project.
    pub fn check_failure(&self) -> Option<Problem> {
        let names = self.env.cfg.sources.names_fault();
        let problem = (names.map(|names| names.explain()))
            .or_else(|| Some(self.check_failures.values().next()?.explain()))?;
        Some(problem.locate(self.env.config_file.as_deref()))
    }
}
