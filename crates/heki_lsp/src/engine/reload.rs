//! When a workspace is loaded again instead of taking an edit.

use super::{EngineError, Facts, ProjectOptions, Selectors, Workspace};
use heki_effect::resolver::ModuleLayout;
use heki_effect::{ProjectDecls, ProjectIndex, ProjectTree};
use heki_env::{Explain, Problem};
use heki_rules::outside_names::modules_outside;
use heki_rules::project::{FileError, ProjectEnv};
use heki_rules::{RuleSelection, RunTexts};
use std::collections::BTreeSet;
use std::path::Path;

/// Read the contracts of `env` as the run that kept the summaries of `index` did: which modules
/// are outside the project follows from them.
pub(super) fn settle_restored(
    env: &mut ProjectEnv,
    index: &mut ProjectIndex,
    decls: &ProjectDecls,
    selection: &RuleSelection,
) -> Result<(), EngineError> {
    let outside = modules_outside(env, index, decls, selection, None);
    if !outside.is_empty() {
        env.cfg.sources.modules_outside = outside;
        index.contracts =
            heki_rules::summary_contracts(&env.cfg, &env.kb).map_err(EngineError::Rules)?;
    }
    Ok(())
}

impl Workspace {
    /// Index every Python file under `paths` (each file's IR is dropped once its summary is made,
    /// before propagation). `overrides` replaces the disk text of open documents. `baseline`
    /// replaces the Ratchet baseline of the configuration (`--baseline`). `facts`:
    /// [`Facts::Editor`] for the language server, [`Facts::Check`] for `heki check --watch`.
    /// The files are read again when they tell of other modules outside the project than foreseen
    /// ([`heki_rules::project::Project::take_modules_outside`]).
    pub fn load(
        opts: &ProjectOptions<'_>,
        selectors: &Selectors,
        baseline: Option<&Path>,
        facts: Facts,
        texts: &RunTexts<'_>,
    ) -> Result<(Self, Vec<FileError>), EngineError> {
        let load = |outside| Self::load_with(opts, selectors, baseline, facts, texts, outside);
        let loaded = load(None)?;
        let outside = loaded.0.modules_outside();
        if outside == loaded.0.env.cfg.sources.modules_outside {
            return Ok(loaded);
        }
        drop(loaded);
        load(Some(outside))
    }

    /// The modules outside the project that the contracts name, as the files tell now.
    fn modules_outside(&self) -> BTreeSet<String> {
        let (index, decls) = (&self.index, self.decls.completed());
        let shared = Some(&self.project_shared);
        modules_outside(&self.env, index, decls, &self.selection, shared)
    }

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
        (self.contracts_moved()).then_some("the contracts stand for other code")
    }

    /// Whether the contracts stand for other ones than those loaded: a module came or went at the
    /// place of a name of a table (`org.{domain}.model`), or the first name of an entry the
    /// summaries match became that of a module outside the project, or is no longer.
    pub fn contracts_moved(&self) -> bool {
        let modules = || Vec::from_iter(self.modules().map(|(_, module, _)| module));
        self.env.cfg.holds_names() && self.env.cfg.names_moved(&modules())
            || self.modules_outside() != self.env.cfg.sources.modules_outside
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
