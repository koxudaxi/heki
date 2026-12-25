//! What the rules find in a project whose index is built, and what `pure` finds of functions.

use super::{Indexed, ParsedFile};
use crate::allowance_uses::AllowanceUses;
use crate::eff_rules::Purities;
use crate::{
    CheckExtras, ModuleUnit, ProjectLayout, RuleConfigError, RuleSelection, check_project,
};
use heki_diagnostics::Diagnostic;
use heki_effect::{FuncKey, ProjectIndex};
use heki_env::HekiConfig;
use rustc_hash::FxHashMap;
use std::path::Path;
use std::sync::Arc;

impl Indexed {
    /// What `pure` forbids of what each of the functions `keys` of the files `units` does: the
    /// search of an effect boundary over an index with the facts of [`Facts::Inspect`].
    pub fn purities(
        &self,
        units: &[ModuleUnit<'_>],
        keys: impl IntoIterator<Item = FuncKey>,
    ) -> Result<Purities, RuleConfigError> {
        let env = &self.project.env;
        let (cfg, selection) = crate::eff_rules::pure_check(&env.cfg);
        let keys = Arc::new(keys.into_iter().collect());
        self.with_extras((None, None), false, |extras| {
            let shared = crate::ProjectShared::default();
            let state = (&*self.decls, &shared);
            let (kb, index) = (&env.kb, &self.index);
            let cx = crate::check_context(units, &cfg, kb, index, &selection, extras, state);
            crate::eff_rules::purities(&cx, &keys)
        })
    }

    /// [`Self::reports`] of the rules `selection` with the contracts of `cfg` over `index` and
    /// shared judgments.
    pub(crate) fn reports_with(
        &self,
        (cfg, selection): (&HekiConfig, &RuleSelection),
        index: &ProjectIndex,
        shared: (Option<&AllowanceUses>, Option<&crate::ProjectShared>),
        units: &[ModuleUnit<'_>],
        open_premises: bool,
    ) -> Result<Vec<Diagnostic>, RuleConfigError> {
        self.with_extras(shared, open_premises, |extras| {
            let kb = &self.project.env.kb;
            check_project(units, cfg, kb, index, selection, extras)
        })
    }

    /// `run` with what a check of the project takes besides its files and its configuration.
    fn with_extras<T>(
        &self,
        (allowance_uses, project_shared): (Option<&AllowanceUses>, Option<&crate::ProjectShared>),
        open_premises: bool,
        run: impl FnOnce(&CheckExtras<'_>) -> T,
    ) -> T {
        let env = &self.project.env;
        let sources: FxHashMap<&Path, &str> = self
            .project
            .files
            .iter()
            .map(|f| (f.path.as_path(), f.source.as_str()))
            .collect();
        let text_of = |p: &Path| sources.get(p).map(|t| (*t).to_owned());
        let texts = crate::RunTexts::new(&text_of);
        let scope = self.project.scope();
        let run_covers = scope.covered();
        let part = !run_covers("");
        let extras = CheckExtras {
            soundness_kb: &env.soundness_kb,
            snapshot: self.snapshot.as_ref(),
            covered: part.then_some(&run_covers as &(dyn Fn(&str) -> bool + Sync)),
            decls: Some(&self.decls),
            project_patches_builtins: Some(
                self.project.files.iter().any(ParsedFile::patches_builtins),
            ),
            texts: Some(&texts),
            open_premises,
            layout: ProjectLayout {
                root: &env.root,
                modules: &env.layout,
            },
            runtime: env.runtime,
            allowance_uses,
            project_shared,
            tables: None,
            must_explainer: None,
        };
        run(&extras)
    }
}
