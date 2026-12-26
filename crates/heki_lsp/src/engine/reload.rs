//! When a workspace is loaded again instead of taking an edit.

use super::Workspace;
use heki_effect::ProjectTree;
use heki_effect::resolver::ModuleLayout;
use heki_env::{Explain, Problem};

impl Workspace {
    /// Why the workspace no longer stands for the project and is loaded again: a switch of the
    /// module layout (`src/__init__.py` appearing or disappearing changes every module name
    /// under it, a root `__init__.py` what the imports of the project resolve to), other test
    /// files ([`heki_env::TestFiles::moved`]), or other contracts ([`Self::contracts_moved`]).
    pub fn reload_cause(&self) -> Option<&'static str> {
        if ModuleLayout::detect(&self.env.root, &self.env.cfg) != self.env.layout {
            return Some("the module layout changed");
        }
        if (self.env.cfg.test_files).moved(&self.env.root, ProjectTree::disk()) {
            return Some("what pytest's `testpaths` find changed");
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
