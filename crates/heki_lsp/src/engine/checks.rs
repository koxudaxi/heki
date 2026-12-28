//! The check of files against the engine's current state.

use super::*;
use heki_rules::SearchSteps;

impl Checked {
    /// What a check of the file at `path` that found `diags` and withheld `withheld` (both before
    /// the Ratchet baseline) keeps, having read `reads`. Output shows the places of `diags` in other
    /// files. Of the withheld reports it shows how many there are, folded by their places
    /// ([`heki_diagnostics::FoldKey`]), when it `counts_withheld`.
    pub(super) fn of(
        path: &Path,
        (diags, withheld): (Vec<Diagnostic>, Vec<Diagnostic>),
        reads: KeySet,
        counts_withheld: bool,
    ) -> Self {
        let found = || diags.iter().chain(&withheld);
        let examples = found().any(|d| EXAMPLE_RULES.contains(&d.rule_code.as_str()));
        let related = diags.iter().flat_map(|d| &d.related).map(|r| &r.path);
        let counted = counts_withheld.then_some(&withheld);
        let folded = (counted.into_iter().flatten()).filter_map(|d| d.fold_key.as_ref());
        let folded = folded.flat_map(|key| &key.places).map(|place| &place.path);
        let shown = (related.chain(folded).filter(|of| *of != path))
            .cloned()
            .collect();
        Self {
            diags,
            reads,
            examples,
            withheld,
            shown,
            failure: None,
        }
    }
}

/// What the checks of one state share, when their caller made it for them.
pub(super) type Given<'s, 'a> = (
    Option<&'s SharedTables<'a>>,
    Option<&'s heki_effect::MustExplainer<'a>>,
);

impl Workspace {
    /// Whether a run from nothing makes the searches that took `steps` ([`SearchSteps::fit`]).
    pub fn makes_all(&self, steps: &SearchSteps) -> bool {
        steps.fit(&self.index, &self.project_shared)
    }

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

    /// Say how many reports the checks from now on withhold: each file is checked again when a
    /// place its withheld reports fold by moves. Not for output that shows no count.
    pub fn count_withheld(&mut self) {
        self.counts_withheld = self.selection.counts_withheld();
    }

    /// What a check that found `diags` in the file `parsed` keeps of it.
    fn checked_file(
        &self,
        parsed: &ParsedFile,
        mut diags: Vec<Diagnostic>,
        (reads, failure): (KeySet, Option<heki_rules::RuleConfigError>),
    ) -> Checked {
        let withheld = self.selection.take_heuristic(&mut diags);
        let mut checked = Checked::of(&parsed.path, (diags, withheld), reads, self.counts_withheld);
        checked.failure = failure;
        // Baseline keys name the file, so the counts of one file are the counts of its keys.
        if let Some(baseline) = self.file_baseline() {
            baseline.keep_file_regressions(&mut checked.diags, &|_| parsed.rel.clone());
        }
        checked
    }

    /// Keep what a check of `path` found and return its shown and withheld diagnostics.
    pub(super) fn take_check(
        &mut self,
        path: &Path,
        checked: Checked,
    ) -> (Vec<Diagnostic>, Vec<Diagnostic>) {
        if checked.examples {
            self.example_reports.insert(path.to_path_buf());
        } else {
            self.example_reports.remove(path);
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
