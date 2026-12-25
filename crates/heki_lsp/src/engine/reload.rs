//! What a workspace asks the disk again, and when it is loaded again instead of taking an edit.

use super::{Workspace, modules_of};
use heki_effect::resolver::ModuleLayout;
use heki_effect::{DeclKeys, LeftOutModules, ProjectTree};
use heki_env::{Explain, Problem};
use heki_rules::project::data_directories;
use std::path::PathBuf;
use std::sync::Arc;

impl Workspace {
    /// Look again, with `tree`, for the directories that `IMP107` may read as namespace packages
    /// ([`data_directories`]) and for the modules left out, which a change of files that are no
    /// modules, or the deletion of a module, can change. Returns the files whose checks that affects.
    pub fn note_data_directories(&mut self, tree: &ProjectTree) -> Vec<PathBuf> {
        let (selection, snapshot) = (&self.selection, self.snapshot.as_ref());
        let files = modules_of(&self.files);
        let held = data_directories(&self.env.root, selection, snapshot, files, tree);
        let left_out = LeftOutModules::new(&self.env.root, &self.env.layout, tree);
        let mut change = left_out.moved_since(&self.env.left_out.asked());
        self.env.left_out = Arc::new(left_out);
        change.extend((self.decls).set_data_directories(held, &self.env.left_out));
        self.note_left_out(&change)
    }

    /// Drop what the state holds of the modules `moved`, which no analyzed file defines; returns the
    /// files whose latest checks asked for one.
    pub fn note_left_out(&mut self, moved: &DeclKeys) -> Vec<PathBuf> {
        if !moved.is_empty() {
            self.unjudge_shared();
        }
        self.check_reads.reading(moved).cloned().collect()
    }

    /// Why the workspace no longer stands for the project and is loaded again: a switch of the
    /// module layout (`src/__init__.py` appearing or disappearing changes every module name
    /// under it, a root `__init__.py` what the imports of the project resolve to), or other
    /// contracts ([`Self::contracts_moved`]).
    pub fn reload_cause(&self) -> Option<&'static str> {
        if ModuleLayout::detect(&self.env.root, &self.env.cfg) != self.env.layout {
            return Some("the module layout changed");
        }
        (self.contracts_moved()).then_some("the values of the names in contract tables changed")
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
