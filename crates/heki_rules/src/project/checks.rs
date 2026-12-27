//! What the rules find in a project whose index is built, and what `pure` finds of functions.

use super::check_reads::CheckReads;
use super::{Indexed, KeptState, Project};
use crate::allowance_uses::{AllowanceUses, par};
use crate::eff_rules::{LeftSearches, Purities, judge_left};
use crate::imp_rules::mark_left_walks;
use crate::{
    CheckExtras, ModuleUnit, ProjectLayout, RuleConfigError, RuleSelection, SharedTables,
    check_project,
};
use heki_diagnostics::Diagnostic;
use heki_effect::{FuncKey, ProjectIndex};
use heki_env::HekiConfig;
use rustc_hash::FxHashMap;
use std::borrow::Cow;
use std::path::Path;
use std::sync::Arc;

impl Project {
    /// The files that may patch `builtins` when they run: the modules that do
    /// ([`super::ParsedFile::patches_builtins`]), and those heki cannot read
    /// ([`super::FileError::may_patch_builtins`]).
    pub fn patching_builtins(&self) -> impl Iterator<Item = &Path> {
        let read = (self.files.iter()).filter(|f| f.patches_builtins());
        let unread = (self.errors.iter()).filter(|e| e.may_patch_builtins());
        (read.map(|f| f.path.as_path())).chain(unread.map(|e| e.path.as_path()))
    }
}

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

    /// Every report of the selected rules in `units`, before inline suppressions and the
    /// heuristic reports the selection withholds.
    pub(crate) fn reports(
        &self,
        units: &[ModuleUnit<'_>],
        open_premises: bool,
    ) -> Result<Vec<Diagnostic>, RuleConfigError> {
        if let Some(kept) = &self.kept {
            return self.reports_by_file(kept, units, open_premises);
        }
        let run = (&self.project.env.cfg, &self.selection);
        let shared = (self.allowance_uses.as_ref(), None);
        self.reports_with(run, &self.index, shared, units, open_premises)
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

    /// [`Self::reports`] of a run that keeps its analysis (`kept`). Each file is checked by
    /// itself ([`checked_together`]), as the language server's engine checks it, so that the run
    /// keeps what the check read: a later run checks the file again only when an edit changes some
    /// of it. What one check of all files judges with a budget over them is judged once, apart from
    /// the checks: with the state ([`crate::ProjectShared::judge`]), or after them
    /// ([`SharedTables::left`]). A rule option that fails a check is reported as a check
    /// of all files reports it, also where there is no file to check.
    fn reports_by_file(
        &self,
        kept: &KeptState,
        units: &[ModuleUnit<'_>],
        open_premises: bool,
    ) -> Result<Vec<Diagnostic>, RuleConfigError> {
        let (cfg, kb) = (&self.project.env.cfg, &self.project.env.kb);
        let (index, decls, selection) = (&self.index, &*self.decls, &self.selection);
        let shared = (self.allowance_uses.as_ref(), Some(&kept.shared));
        self.with_extras(shared, open_premises, |extras| {
            (kept.shared).judge(units, cfg, kb, index, selection, extras);
            let tables = SharedTables {
                left: self.allowance_uses.is_some().then(LeftSearches::default),
                ..SharedTables::of(index, decls, cfg, selection)
            };
            let explainer = heki_effect::MustExplainer::new(index);
            let of_file = CheckExtras {
                tables: Some(&tables),
                must_explainer: Some(&explainer),
                ..*extras
            };
            let mut reads = CheckReads::default();
            let groups = checked_together(units);
            let checked = par::each(&groups, |group| {
                let (found, read) = decls
                    .record_check(|| check_project(group, cfg, kb, index, selection, &of_file));
                Ok((found?, reads.intern(&read)))
            });
            let checked: Result<Vec<_>, RuleConfigError> = checked.into_iter().collect();
            let checked = match checked {
                Ok(checked) if !checked.is_empty() => checked,
                _ => return check_project(units, cfg, kb, index, selection, extras),
            };
            let mut out = Vec::new();
            for (group, (found, read)) in groups.iter().zip(checked) {
                for unit in &**group {
                    reads.insert(unit.input.path.clone(), read.clone());
                }
                out.extend(found);
            }
            let state = (decls, &kept.shared);
            let cx = crate::check_context(units, cfg, kb, index, selection, &of_file, state);
            for judge in [judge_left, mark_left_walks] {
                let (judged, read) = decls.record_check(|| judge(&cx));
                let read = reads.intern(&read);
                for path in judged? {
                    reads.extend(&path, &read);
                }
            }
            heki_diagnostics::sort_diagnostics(&mut out);
            // A second look at the same index reads the same.
            let _ = kept.reads.set(reads);
            Ok(out)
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
            project_patches_builtins: Some(self.project.patching_builtins().next().is_some()),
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

/// `units` as a run that checks files by themselves takes them: one at a time, but the files that
/// define one module at once. Their functions have the same keys, and a check of all files reports
/// what it finds in functions of one key in one of the files.
fn checked_together<'u, 'a>(units: &'u [ModuleUnit<'a>]) -> Vec<Cow<'u, [ModuleUnit<'a>]>> {
    let mut groups: Vec<Cow<'u, [ModuleUnit<'a>]>> = Vec::with_capacity(units.len());
    let mut of_module: FxHashMap<&str, usize> = FxHashMap::default();
    for unit in units {
        let next = groups.len();
        let at = *of_module.entry(&unit.input.module_name).or_insert(next);
        match groups.get_mut(at) {
            Some(group) => group.to_mut().push(unit.clone()),
            None => groups.push(Cow::Borrowed(std::slice::from_ref(unit))),
        }
    }
    groups
}
