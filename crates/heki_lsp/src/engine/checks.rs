//! The check of files against the engine's current state.

use super::*;

/// What the checks of one state share, when their caller made it for them.
pub(super) type Given<'s, 'a> = (
    Option<&'s SharedTables<'a>>,
    Option<&'s heki_effect::MustExplainer<'a>>,
);

impl Workspace {
    /// Diagnostics of one parsed file against the current index and baseline.
    pub(super) fn check(&mut self, parsed: &ParsedFile, texts: &RunTexts<'_>) -> Vec<Diagnostic> {
        let checked = self.checked(parsed, texts, (None, None));
        self.take_check(&parsed.path, checked).0
    }

    /// Parallel-safe check of `parsed` against the current state, sharing `given`.
    pub(super) fn checked(
        &self,
        parsed: &ParsedFile,
        texts: &RunTexts<'_>,
        given: Given<'_, '_>,
    ) -> Checked {
        let mut checked = self.checked_together(std::slice::from_ref(parsed), texts, given);
        checked.pop().expect("one file is checked")
    }

    /// [`Self::checked`] of `files` at once, for each of them: the files that define one module,
    /// whose functions have the same keys, get the reports a check of all files gives them
    /// ([`heki_rules::project`]).
    pub(super) fn checked_together(
        &self,
        files: &[ParsedFile],
        texts: &RunTexts<'_>,
        (tables, must_explainer): Given<'_, '_>,
    ) -> Vec<Checked> {
        let units: Vec<ModuleUnit<'_>> = files.iter().map(ParsedFile::unit).collect();
        self.judge_shared(&units, texts);
        let extras = CheckExtras {
            tables,
            must_explainer,
            ..self.check_extras(texts)
        };
        let (checked, reads) = self.decls.completed().record_check(|| {
            let mut diags = check_project(
                &units,
                &self.env.cfg,
                &self.env.kb,
                &self.index,
                &self.selection,
                &extras,
            )?;
            retain_unsuppressed(&mut diags, files, &self.rules_run());
            Ok(diags)
        });
        let (mut diags, failure) = match checked {
            Ok(diags) => (diags, None),
            Err(e) => (Vec::new(), Some(e)),
        };
        let reads = self.check_reads.intern(&reads);
        let mut of_file = |parsed: &ParsedFile| {
            let own = diags.extract_if(.., |d| d.path == parsed.path).collect();
            self.checked_file(parsed, own, (reads.clone(), failure.clone()))
        };
        files.iter().map(&mut of_file).collect()
    }

    /// What a check that found `diags` in the file `parsed` keeps of it.
    fn checked_file(
        &self,
        parsed: &ParsedFile,
        mut diags: Vec<Diagnostic>,
        (reads, failure): (KeySet, Option<heki_rules::RuleConfigError>),
    ) -> Checked {
        // A withheld report counts: an edit to its call chain can make it exact.
        let chains = diags
            .iter()
            .any(|d| CHAIN_RULES.contains(&d.rule_code.as_str()));
        let examples = diags
            .iter()
            .any(|d| EXAMPLE_RULES.contains(&d.rule_code.as_str()));
        let withheld = self.selection.take_heuristic(&mut diags);
        let shown = diags
            .iter()
            .flat_map(|d| &d.related)
            .filter(|r| r.path != parsed.path)
            .map(|r| r.path.clone())
            .collect();
        // Baseline keys name the file, so the counts of one file are the counts of its keys.
        if let Some(baseline) = self.file_baseline() {
            baseline.keep_file_regressions(&mut diags, &|_| parsed.rel.clone());
        }
        Checked {
            diags,
            reads,
            chains,
            examples,
            withheld,
            shown,
            failure,
        }
    }

    /// Keep what a check of `path` found and return its shown and withheld diagnostics.
    pub(super) fn take_check(
        &mut self,
        path: &Path,
        checked: Checked,
    ) -> (Vec<Diagnostic>, Vec<Diagnostic>) {
        for (set, flag) in [
            (&mut self.chain_reports, checked.chains),
            (&mut self.example_reports, checked.examples),
        ] {
            if flag {
                set.insert(path.to_path_buf());
            } else {
                set.remove(path);
            }
        }
        // Most files withhold nothing: they keep no entry.
        if checked.withheld.is_empty() {
            self.withheld.remove(path);
        } else {
            self.withheld
                .insert(path.to_path_buf(), FoldedCount::of(&checked.withheld));
        }
        if let Some(kept) = &mut self.baseline_withheld {
            if checked.withheld.is_empty() {
                kept.remove(path);
            } else {
                kept.insert(path.to_path_buf(), checked.withheld.clone());
            }
        }
        self.shown.insert(path.to_path_buf(), checked.shown);
        self.check_reads.insert(path.to_path_buf(), checked.reads);
        if let Some(e) = checked.failure {
            self.check_failures.insert(path.to_path_buf(), e);
        } else {
            self.check_failures.remove(path);
        }
        (checked.diags, checked.withheld)
    }

    /// The files whose module is one of `modules`. A check finds in the files of one module what
    /// the functions they share the names of do in all of them, so when one of the files
    /// changes, comes, or goes, the others are checked again.
    pub(super) fn defining(&self, modules: &FxHashSet<String>) -> Vec<PathBuf> {
        (self.files.iter())
            .filter(|(_, meta)| modules.contains(&meta.module_name))
            .map(|(path, _)| path.clone())
            .collect()
    }

    /// `paths` with the other files of their modules, which a check takes together.
    pub(super) fn with_module_files<'p>(
        &self,
        paths: impl Iterator<Item = &'p PathBuf>,
    ) -> Vec<PathBuf> {
        let modules = paths.filter_map(|path| Some(self.files.get(path)?.module_name.clone()));
        self.defining(&modules.collect())
    }

    /// Whether some module's references passed their budget, which leaves open for `EFF119`
    /// whether anything hands on any generator of the project.
    pub(super) fn hand_ons_open(&self) -> bool {
        self.selection.is_enabled("EFF119") && self.index.references_open()
    }
}
