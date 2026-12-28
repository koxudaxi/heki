//! `heki check --since <ref>`: the reports of a project that it did not have at a git ref.
//!
//! The run analyzes the whole project and compares every report with those of the base of the
//! diff ([`base`]), wherever they are: a change breaks files it does not touch. The lines git
//! shows as added decide only about suppression comments: such a run denies there those that hide
//! heki's reports, or what the configuration says ([`SinceDiff::apply_inline_policy`]).

mod base;
pub(crate) mod contracts;
pub(crate) mod kept;
mod locked;
mod walls;

use crate::check::{RunBaseline, project_wide_files};
use crate::{CheckArgs, OutputFormat};
use anyhow::{Result, bail};
use base::{Base, BaseReports, Reports};
use contracts::{Contracts, Which, by_contract};
use heki_ast::LineIndex;
use heki_diagnostics::{Diagnostic, FileLines, RatchetBaseline, TextEdit};
use heki_env::{
    Docs, HekiConfig, InlineSuppressionWord, InlineSuppressions, LintConfig, Problem,
    settings_files::{self, Source},
};
use heki_rules::inline_policy::is_on_heki_comment;
use heki_rules::project::{
    FileError, IGNORE_FILES, INLINE_SUPPRESSION, Project, ProjectSources, canonical, own_path,
    rel_posix,
};
use heki_rules::recommend::option_arg;
use heki_rules::{FoldedCount, RuleSelection, SNAPSHOT_RULES, SummarySnapshot};
use kept::KeptRun;
use locked::IgnoreFiles;
use rustc_hash::FxHashMap;
use std::borrow::Cow;
use std::cell::{Cell, OnceCell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;
use std::sync::Arc;
use walls::WallChanges;

/// 1-based line ranges added or modified in one file, kept sorted and merged for O(log N) lookup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum LineSet {
    /// Every line is covered (an untracked Python file).
    All,
    /// Sorted, non-overlapping inclusive 1-based `(start, end)` ranges.
    Ranges(Vec<(u32, u32)>),
}

impl LineSet {
    fn from_ranges(mut ranges: Vec<(u32, u32)>) -> Self {
        ranges.sort_unstable();
        let mut merged: Vec<(u32, u32)> = Vec::with_capacity(ranges.len());
        for (start, end) in ranges {
            if let Some(last) = merged.last_mut()
                && start <= last.1.saturating_add(1)
            {
                last.1 = last.1.max(end);
            } else {
                merged.push((start, end));
            }
        }
        Self::Ranges(merged)
    }

    pub(crate) fn overlaps(&self, start: u32, end: u32) -> bool {
        match self {
            Self::All => true,
            Self::Ranges(ranges) => {
                let idx = ranges.partition_point(|&(_, e)| e < start);
                ranges.get(idx).is_some_and(|&(s, _)| s <= end)
            }
        }
    }
}

/// The project of a run, its rules and its summary snapshot: the base is checked by the same.
#[derive(Clone, Copy)]
pub(crate) struct SinceRun<'a> {
    pub project: &'a ProjectSources<()>,
    pub selection: &'a RuleSelection,
    pub snapshot: Option<&'a SummarySnapshot>,
    /// What the run keeps, when its base may come from the cache.
    pub kept: Option<KeptRun<'a>>,
}

impl LineSet {
    /// The same lines after `edits` of `old_source`, the text they are of.
    fn remap(&mut self, old_source: &str, edits: &[&TextEdit]) {
        let Self::Ranges(ranges) = self else {
            return;
        };
        let index = LineIndex::from_source(old_source);
        let mut ordered: Vec<&TextEdit> = edits.to_vec();
        ordered.sort_unstable_by_key(|e| e.span.start);
        for edit in ordered.into_iter().rev() {
            let old_start = index.line(edit.span.start);
            let end_byte = edit.span.end.saturating_sub(1).max(edit.span.start);
            let old_end = index.line(end_byte);
            let old_slice = &old_source[edit.span.start as usize..edit.span.end as usize];
            let old_nl = old_slice.bytes().filter(|&b| b == b'\n').count() as i64;
            let new_nl = edit.replacement.bytes().filter(|&b| b == b'\n').count() as i64;
            let delta = new_nl - old_nl;
            if delta == 0 {
                continue;
            }
            let new_end = shift_line(old_end, delta).max(old_start);
            for (s, e) in ranges.iter_mut() {
                if *s > old_end {
                    *s = shift_line(*s, delta);
                    *e = shift_line(*e, delta);
                } else if *e >= old_start {
                    if *s >= old_start {
                        *s = old_start;
                    }
                    *e = if *e <= old_end {
                        new_end
                    } else {
                        shift_line(*e, delta).max(*s)
                    };
                }
            }
        }
        *self = Self::from_ranges(std::mem::take(ranges));
    }
}

fn shift_line(line: u32, delta: i64) -> u32 {
    (i64::from(line) + delta).max(1) as u32
}

/// What differs from the base of a diff, collected from git before project discovery.
#[derive(Debug, Clone)]
pub(crate) struct SinceDiff {
    pub(crate) git_ref: String,
    /// The changed, renamed and untracked Python files with their added lines, by canonical path.
    files: FxHashMap<PathBuf, LineSet>,
    /// Every file that differs, whatever its kind, the ones only one side has included.
    changed: Rc<BTreeSet<PathBuf>>,
    /// Whether one of them is gone or was something else, such as a submodule.
    loses_files: bool,
    base: Rc<Base>,
    /// What the change does to the walls of the base ([`walls`]), when the run denies it.
    wall_changes: Rc<OnceCell<WallChanges>>,
    /// `lint.inline-suppressions` as the run read it, before [`Self::apply_inline_policy`].
    inline_suppressions: OnceCell<Option<InlineSuppressions>>,
}

impl SinceDiff {
    /// The diff `--since` of `args` asks for.
    pub(crate) fn of(args: &CheckArgs, analyzed_paths: &[PathBuf]) -> Result<Option<Self>> {
        let Some(git_ref) = &args.since else {
            return Ok(None);
        };
        if args.update_baseline && args.record_contract.is_empty() {
            return Err(Problem::new(
                "`--since` and `--update-baseline` go together only to record a contract",
            )
            .help(format!("name the contract, as in `heki check --since {git_ref} --update-baseline --record-contract <name>`, or leave out `--since`: a baseline records the reports of the whole project"))
            .docs(Docs::Baselines)
            .into());
        }
        let mut base = base_of(git_ref, analyzed_paths)?;
        if args.locked_config || args.deny_wall_changes {
            base.ignore_files = IgnoreFiles::of(base.commit()?)?.map(Rc::new);
        }
        let since = collect(git_ref, base)?;
        if args.locked_config {
            locked::lock(since.commit()?, since.base.ignore_files.as_deref())?;
        }
        Ok(Some(since))
    }

    /// The diff of the files as they are now, against the same base, of the project at `root`.
    /// A fix may change which files git takes for renamed, and the reports of the base are kept
    /// under the names of the files then: they are kept while the renames are the same.
    pub(crate) fn again(&self, root: &Path) -> Result<Self> {
        let mut base = Base::new(self.base.repo_root.clone(), self.base.oid.clone());
        base.ignore_files.clone_from(&self.base.ignore_files);
        let now = collect(&self.git_ref, base)?;
        if let Some(configuration) = self.base.configuration.get() {
            _ = now.base.configuration.set(configuration.clone());
        }
        if let Some(recorded) = self.base.recorded.get() {
            _ = now.base.recorded.set(recorded.clone());
        }
        let base = Rc::clone(match self.base.renamed.get() {
            Some(renamed) if now.base.renamed_files(root)? != *renamed => &now.base,
            _ => &self.base,
        });
        let wall_changes = Rc::clone(&self.wall_changes);
        Ok(Self {
            base,
            wall_changes,
            ..now
        })
    }

    /// Whether the run may have a report the base did not have: a Python file, one a link of the
    /// project leads to, a submodule with files, an ignore file or a settings file
    /// ([`project_wide_files`]) changed or moved, or any file is gone: only the base knows whether
    /// it was, say, the manifest of a workspace member. A run also has a report of its own when it
    /// compares a snapshot or judges the entries of contracts. Says whose settings the run uses
    /// ([`Self::note_settings`]), and reads the contracts of the base. An update of the baseline
    /// records what the code of the base has under the contracts of the run, so it uses no other
    /// settings.
    pub(crate) fn moves_reports<C>(
        &self,
        args: &CheckArgs,
        project: &ProjectSources<C>,
        selection: &RuleSelection,
        baseline: &RunBaseline,
    ) -> Result<bool> {
        let compares_snapshot = SNAPSHOT_RULES.iter().any(|code| selection.is_enabled(code));
        let env = &project.env;
        let mut edits_settings = false;
        if !args.update_baseline && self.changed.iter().any(|path| !is_python_path(path)) {
            edits_settings = self.note_settings(args, project, compares_snapshot)?;
            // The settings of a locked run are those of the base already.
            let then = Source::Commit(Arc::clone(self.commit()?) as _);
            if !args.locked_config
                && let Some(read) = self.settings_from(then, args, project)
            {
                let read = read.map(|(_, _, cfg)| cfg).map_err(|e| e.to_string());
                _ = self.base.configuration.set(read);
            }
            if args.deny_wall_changes {
                self.find_wall_changes(args, project, compares_snapshot, baseline)?;
            }
        }
        let mut settings = project_wide_files(&args.analysis, env).into_iter();
        // The first file `testpaths` find makes the files elsewhere no test code.
        let root = canonical(&env.root).unwrap_or_else(|_| env.root.clone());
        let starts_tests = |path: &PathBuf| {
            path.starts_with(&root) && (env.cfg.test_files).starts_at(&rel_posix(path, &root))
        };
        let moves = |path: &PathBuf| {
            is_python_path(path) || is_ignore_file(path) || path.is_dir() || starts_tests(path)
        };
        let mut read = (project.files.iter().map(|file| &file.path))
            .chain(project.errors.iter().map(|error| &error.path));
        let moves_reports = compares_snapshot
            || self.wall_changes.get().is_some_and(WallChanges::any)
            || env.cfg.declares_contracts()
            || self.loses_files
            || edits_settings
            || settings.any(|path| locked::changed_place(&self.changed, &path).is_some())
            || self.changed.iter().any(moves)
            || !self.changed.is_empty()
                && read.any(|path| canonical(path).is_ok_and(|at| self.changed.contains(&at)));
        Ok(moves_reports)
    }

    /// Read `lint.inline-suppressions` as `"report"` where the configuration does not set it: a
    /// new comment that hides a report of heki would pass the run unseen.
    pub(crate) fn apply_inline_policy(&self, lint: &mut LintConfig) {
        _ = (self.inline_suppressions).set(lint.inline_suppressions.clone());
        (lint.inline_suppressions)
            .get_or_insert(InlineSuppressions::Word(InlineSuppressionWord::Report));
    }

    /// Remap a file's added lines after an in-memory fix pass changes line numbers.
    pub(crate) fn remap_file(&mut self, path: &Path, old_source: &str, edits: Vec<&TextEdit>) {
        if let Ok(canon) = canonical(path)
            && let Some(added) = self.files.get_mut(&canon)
        {
            added.remap(old_source, &edits);
        }
    }

    /// The diff by the paths `project` gives its files, those that do not parse included.
    pub(crate) fn resolve<T, C>(&self, project: &Project<T, C>) -> ResolvedSince {
        let paths = (project.files.iter().map(|file| &file.path))
            .chain(project.errors.iter().map(|error| &error.path));
        let files = paths.filter_map(|path| {
            let added = self.files.get(&canonical(path).ok()?)?;
            Some((path.clone(), added.clone()))
        });
        ResolvedSince {
            git_ref: self.git_ref.clone(),
            files: files.collect(),
            base: Rc::clone(&self.base),
            wall_changes: Rc::clone(&self.wall_changes),
            of_comments: OnceCell::new(),
            left_out: Cell::default(),
            added_contracts: RefCell::default(),
        }
    }
}

/// An error when a locked run has not read a settings file the base has.
pub(crate) fn settings_were_read() -> Result<()> {
    match settings_files::unreadable() {
        Some(cause) => bail!("`--locked-config`: {cause}"),
        None => Ok(()),
    }
}

/// The one path of a file that may be gone, by which git's list of changed files knows it.
fn own_place(path: &Path) -> PathBuf {
    own_path(&std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf()))
}

fn is_ignore_file(path: &Path) -> bool {
    (path.file_name()).is_some_and(|name| IGNORE_FILES.iter().any(|file| name == *file))
}

/// Emit empty output when nothing `--since` compares differs from the base.
pub(crate) fn finish_empty(
    git_ref: &str,
    args: &CheckArgs,
    styles: &heki_diagnostics::Stylesheet,
) -> Result<std::process::ExitCode> {
    match args.output_format {
        OutputFormat::Full | OutputFormat::Concise => {
            let notes = crate::color::stderr_styles(args.color);
            eprintln!(
                "{}",
                notes.heading(format_args!("No changed Python files since {git_ref}."))
            );
        }
        OutputFormat::Json | OutputFormat::Github | OutputFormat::Sarif => {
            let (sources, cfg) = (FileLines::default(), HekiConfig::default());
            crate::output::print_reports(args, &[], &[], styles, &sources, &cfg);
        }
    }
    Ok(std::process::ExitCode::SUCCESS)
}

/// The diff of a `--since` run by the files the run analyzed, and the base it compares with.
pub(crate) struct ResolvedSince {
    pub(crate) git_ref: String,
    /// The added lines of each changed file.
    files: FxHashMap<PathBuf, LineSet>,
    base: Rc<Base>,
    wall_changes: Rc<OnceCell<WallChanges>>,
    /// The reports of the changed files of the base, when the run compares nothing but suppression
    /// comments ([`Self::base_reports`]); `None` inside when those files do not analyze alone.
    of_comments: OnceCell<Option<BaseReports>>,
    /// How many reports [`Self::keep`] left out, as the base had them.
    left_out: Cell<usize>,
    /// The contracts the base did not have whose reports [`Self::keep`] kept in code that is not
    /// new, each with whether a baseline may hold one.
    added_contracts: RefCell<BTreeMap<String, bool>>,
}

impl ResolvedSince {
    /// The git ref and the number of changed files, as the last line of a text run names them.
    pub(crate) fn summary(&self) -> (&str, usize) {
        (&self.git_ref, self.files.len())
    }

    pub(crate) fn contains_file(&self, path: &Path) -> bool {
        self.files.contains_key(path)
    }

    /// Whether `d` is on a line the change adds or modifies.
    fn on_added_line(&self, d: &Diagnostic) -> bool {
        (self.files.get(&d.path)).is_some_and(|added| added.overlaps(d.line, d.line))
    }

    /// Whether `d` is compared with the base. A comment `lint.inline-suppressions` denies counts
    /// only on a line of the change: one more in a function would show the old ones beside it.
    fn compares_report(&self, d: &Diagnostic) -> bool {
        d.rule_code != INLINE_SUPPRESSION || self.on_added_line(d)
    }

    /// Whether `d` is new whatever the base had: on a line of the change, a comment heki obeys
    /// can hide a new report.
    fn always_new(&self, d: &Diagnostic) -> bool {
        is_on_heki_comment(d) && self.on_added_line(d)
    }

    /// Whether `d` is in a file of the change, or names one it goes through.
    fn in_changed_files(&self, d: &Diagnostic) -> bool {
        let related = d.related.iter().map(|r| r.path.as_path());
        std::iter::once(d.path.as_path())
            .chain(related)
            .any(|path| self.contains_file(path))
    }

    /// Whether one of `diags` is in or through a file of the change.
    pub(crate) fn changes_any(&self, diags: &[Diagnostic]) -> bool {
        diags.iter().any(|d| self.in_changed_files(d))
    }

    /// Whether the run needs the analysis of the base: `diags`, or the files of `project` that do
    /// not parse, have a report it may have had, a baseline entry may be one of its own, or one of
    /// the withheld reports `counted` is of the change ([`Self::withheld`]).
    pub(crate) fn compares(
        &self,
        diags: &[Diagnostic],
        counted: &[Diagnostic],
        project: &ProjectSources<()>,
    ) -> bool {
        self.base.recorded.get().is_some()
            || self.changes_any(counted)
            || (diags.iter()).any(|d| self.compares_report(d) && !self.always_new(d))
            || project.errors.iter().any(|e| e.kind.is_report())
    }

    /// What the base had, to compare `diags` with and then the withheld reports the run counts
    /// ([`Self::withheld`]), when `counts` says there are some to compare: the analysis one of them
    /// needs serves the other. The changed files are enough for the reports on suppression
    /// comments. They also serve these when the analysis for the count fails, as a count changes
    /// no report the run shows.
    fn base_reports(
        &self,
        diags: &[Diagnostic],
        counts: &dyn Fn() -> bool,
        run: SinceRun<'_>,
    ) -> Option<&BaseReports> {
        if diags.iter().all(|d| d.rule_code == INLINE_SUPPRESSION) {
            let whole = (self.base).reports_to_count(counts(), run);
            let of_changed = || self.base.analyze(run, Some(self)).ok();
            let old = whole.or_else(|| self.of_comments.get_or_init(of_changed).as_ref());
            if old.is_some() {
                return old;
            }
        }
        self.base.reports(run)
    }

    /// Keep the reports of `diags`, the ones of `all` that a baseline leaves in their order,
    /// that the base did not have. `all` is every report of the run: what a baseline holds back
    /// takes its part of what the base had. The base is analyzed only when a report is left to
    /// compare ([`Self::base_reports`]).
    pub(crate) fn keep(
        &self,
        diags: &mut Vec<Diagnostic>,
        all: &[Diagnostic],
        counts: &dyn Fn() -> bool,
        run: SinceRun<'_>,
    ) {
        diags.retain(|d| self.compares_report(d));
        if diags.iter().all(|d| self.always_new(d)) {
            return;
        }
        if let Some(old) = self.base_reports(diags, counts, run) {
            let there = self.leave_out(diags, all, (&old.shown, &old.contracts), run.project);
            self.left_out.set(FoldedCount::of(there.iter()).shown());
            for d in diags.iter().filter(|d| !self.on_added_line(d)) {
                for written in heki_rules::contracts_of(&run.project.env.cfg, d) {
                    let contract = written.contract;
                    if !old.tables.contains(&contract) {
                        let mut added = self.added_contracts.borrow_mut();
                        *added.entry(contract.name).or_default() |= !d.baseline_never;
                    }
                }
            }
        }
    }

    /// Take out of `diags`, some of `all` in their order, those that `old`, the reports of the
    /// base with the contracts of the run as they name them, holds of all of them.
    fn leave_out(
        &self,
        diags: &mut Vec<Diagnostic>,
        all: &[Diagnostic],
        old: (&Reports, &Contracts),
        project: &ProjectSources<()>,
    ) -> Vec<Diagnostic> {
        let new = self.are_new(all, old, project);
        let mut all = all.iter().zip(new);
        let mut is_new = |d: &Diagnostic| all.find(|(of, _)| *of == d).is_some_and(|(_, new)| new);
        let (new, there) = diags.drain(..).partition(|d| is_new(d));
        *diags = new;
        there
    }

    /// For each of `all`, every report of the run, whether `old` ([`Self::leave_out`]) lacks it
    /// under one of its contracts.
    fn are_new(
        &self,
        all: &[Diagnostic],
        (old, contracts): (&Reports, &Contracts),
        project: &ProjectSources<()>,
    ) -> Vec<bool> {
        let (none, key_path) = (RatchetBaseline::default(), project.baseline_key());
        let then = |of: &Option<Which>| old.get(of).unwrap_or(&none);
        let mut are_new: Vec<bool> = all.iter().map(|d| self.always_new(d)).collect();
        let diags = (all.iter().enumerate()).filter(|(_, d)| !self.always_new(d));
        for (contract, (counts, reports)) in by_contract(contracts, diags, then, &key_path) {
            for grown in then(&contract).compare(&counts).regressions {
                (reports[&grown.key].iter()).for_each(|at| are_new[*at] = true);
            }
        }
        are_new
    }

    /// For each of `all`, every report of a run that updates the baseline, whether the base had
    /// it: none when it could not be analyzed, which a note says.
    pub(crate) fn had(
        &self,
        all: &[Diagnostic],
        run: SinceRun<'_>,
        format: OutputFormat,
    ) -> Vec<bool> {
        let none = (Reports::default(), contracts::each(&run.project.env.cfg));
        let old = self.base.reports(run);
        let old = old.map_or((&none.0, &none.1), |old| (&old.shown, &old.contracts));
        self.note(format, &|_| false);
        let new = self.are_new(all, old, run.project).into_iter();
        new.map(|new| !new).collect()
    }

    /// Keep the `errors` of a preview, which shows no other report, whose report the base did not
    /// have, and say how many reports it had ([`Self::note`]).
    pub(crate) fn keep_errors(
        &self,
        errors: &mut Vec<&FileError>,
        format: OutputFormat,
        run: SinceRun<'_>,
    ) {
        let all: Vec<Diagnostic> = errors.iter().filter_map(|e| e.diagnostic()).collect();
        let (mut new, of_rules) = (all.clone(), self.left_out.take());
        self.keep(&mut new, &all, &|| false, run);
        self.left_out.set(of_rules + self.left_out.get());
        errors.retain(|e| !e.kind.is_report() || new.iter().any(|d| d.path == e.path));
        self.note(format, &|_| false);
    }

    /// Say how many reports were left out as the base had them, or why none was, and why old code
    /// has new reports of contracts. `records` says whether the baseline takes them once an update
    /// names those contracts.
    pub(crate) fn note(&self, format: OutputFormat, records: &dyn Fn(Vec<String>) -> bool) {
        let (git_ref, left_out) = (&self.git_ref, self.left_out.get());
        if let Some(Err(cause)) = self.base.reports.get() {
            log!(
                format,
                "note: heki could not analyze the project at `{git_ref}` ({cause}), so it shows every report, also those that were there already"
            );
        } else if left_out > 0 {
            log!(
                format,
                "note: {left_out} report(s) were there at `{git_ref}` and do not fail this run"
            );
        }
        let added = self.added_contracts.borrow();
        if let Some(Err(cause)) = self.base.configuration.get().filter(|_| !added.is_empty()) {
            log!(
                format,
                "note: heki could not read the contracts of `{git_ref}` ({cause}), so it shows every report of a contract, also those that were there already"
            );
            return;
        }
        let (contracts, their) = match added.len() {
            0 => return,
            1 => ("contract", "its"),
            _ => ("contracts", "their"),
        };
        let names = (added.iter()).filter(|(_, may_be_recorded)| **may_be_recorded);
        let names: Vec<String> = names.map(|(name, _)| name.clone()).collect();
        let options = (names.iter()).map(|name| option_arg(" --record-contract", name));
        let options: String = options.collect();
        let which = if names.len() == added.len() {
            "them"
        } else {
            "those a baseline may hold"
        };
        let records = if !names.is_empty() && records(names) {
            format!("; `--update-baseline{options}` records {which}")
        } else {
            String::new()
        };
        log!(
            format,
            "note: `{git_ref}` has no {contracts} {}, so {their} reports in code this change does not touch are shown too{records}",
            contracts::listed(added.keys())
        );
    }

    /// How many of `past`, the reports of `withheld` no baseline entry allows, the base did not
    /// have, counted as output prints them. The run of `all` withholds `withheld`. A base that was
    /// not analyzed for other reports is analyzed when one is in or through the changed files.
    /// Empty without that analysis: the run does not know which are new.
    pub(crate) fn withheld(
        &self,
        (mut past, withheld): (Vec<Diagnostic>, &[Diagnostic]),
        all: &[Diagnostic],
        run: SinceRun<'_>,
    ) -> FoldedCount {
        let old = (self.base).reports_to_count(self.changes_any(&past), run);
        let Some(old) = old.filter(|_| !past.is_empty()) else {
            return FoldedCount::default();
        };
        let old = (&old.all, &old.contracts);
        self.leave_out(&mut past, &[all, withheld].concat(), old, run.project);
        FoldedCount::of(past.iter())
    }
}

/// The base of the diff against `git_ref` in the git repository containing `analyzed_paths`.
fn base_of(git_ref: &str, analyzed_paths: &[PathBuf]) -> Result<Base> {
    if git_ref.is_empty() || git_ref.starts_with('-') {
        return Err(
            Problem::new(format!("invalid git ref `{git_ref}` for `--since`"))
                .help("pass a commit, branch, or tag such as `--since origin/main` or `--since HEAD~1`")
                .docs(Docs::CliCheck)
                .into(),
        );
    }
    let git_dir = analyzed_paths
        .iter()
        .find(|p| p.is_dir())
        .map_or_else(|| PathBuf::from("."), PathBuf::clone);
    let repo_root = git_toplevel(&git_dir)?;
    let base_oid = resolve_base_oid(&repo_root, git_ref)?;
    Ok(Base::new(repo_root, base_oid))
}

/// Collect what differs from `base`, which `git_ref` names.
fn collect(git_ref: &str, base: Base) -> Result<SinceDiff> {
    let repo_root = &base.repo_root;
    // Restrict patch generation to Python files (`*.py`, `*.pyi`), force textual diffs (`--text`)
    // so NUL-containing or `-diff` Python files are never silently dropped, and disable
    // inter-hunk context so untouched lines between edits stay untouched.
    let diff_args = [
        "-c",
        "core.quotepath=false",
        "-c",
        "diff.renames=true",
        "-c",
        "diff.noprefix=false",
        "-c",
        "diff.mnemonicPrefix=false",
        "diff",
        "--no-ext-diff",
        "--no-textconv",
        "--text",
        "--unified=0",
        "--inter-hunk-context=0",
        "--no-color",
        "--diff-filter=ACMRT",
        &base.oid,
        "--",
        "*.py",
        "*.pyi",
    ];
    let diff_out = run_git(repo_root, &diff_args)?;
    let mut raw_files = parse_unified_zero_diff(&diff_out);
    let untracked = locked::untracked(repo_root, base.ignore_files.as_deref())?;
    let untracked = untracked.iter().map(Path::new);
    raw_files.extend(
        (untracked.clone().filter(|rel| is_python_path(rel)))
            .map(|rel| (rel.to_path_buf(), LineSet::All)),
    );
    let differing = base.differing("--no-renames --ignore-submodules=none", &[])?;
    // `:<mode of the base> <mode now> <blob of the base> <blob now> <status>`, then the path.
    let mut fields = differing.split_terminator('\0');
    let (mut paths, mut loses_files) = (Vec::new(), false);
    while let (Some(entry), Some(path)) = (fields.next(), fields.next()) {
        if base::is_empty_submodule(entry, &repo_root.join(path)) {
            continue;
        }
        loses_files |= entry.ends_with(['D', 'T']) || entry[1..].starts_with(base::SUBMODULE);
        paths.push(Path::new(path));
    }
    let changed: BTreeSet<PathBuf> = (paths.into_iter().chain(untracked))
        .map(|rel| own_path(&repo_root.join(rel)))
        .collect();
    let mut files = FxHashMap::default();
    for (rel, added) in raw_files {
        let abs = repo_root.join(rel);
        // Never follow symlinks onto an unchanged target file: git's diff for a symlink records
        // the link destination, not edits to the target Python source.
        let regular_file = std::fs::symlink_metadata(&abs).is_ok_and(|m| m.file_type().is_file());
        if regular_file && let Ok(canon) = canonical(&abs) {
            files.insert(canon, added);
        }
    }
    Ok(SinceDiff {
        git_ref: git_ref.to_owned(),
        files,
        changed: Rc::new(changed),
        loses_files,
        base: Rc::new(base),
        wall_changes: Rc::default(),
        inline_suppressions: OnceCell::new(),
    })
}

fn git_toplevel(dir: &Path) -> Result<PathBuf> {
    let out = git_output(dir, &["rev-parse", "--show-toplevel"])?;
    if !out.status.success() {
        return Err(
            Problem::new("`--since` must be run inside a git repository")
                .help("run from a git checkout, or omit `--since` to check all files")
                .docs(Docs::CliCheck)
                .into(),
        );
    }
    Ok(canonical(Path::new(
        String::from_utf8_lossy(&out.stdout).trim(),
    ))?)
}

fn resolve_base_oid(repo_root: &Path, git_ref: &str) -> Result<String> {
    let commit_spec = format!("{git_ref}^{{commit}}");
    if let Ok(oid) = run_git(
        repo_root,
        &["rev-parse", "--verify", "--quiet", &commit_spec],
    ) {
        let oid = oid.trim().to_owned();
        let base = run_git(repo_root, &["merge-base", &oid, "HEAD"])
            .ok()
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());
        return Ok(base.unwrap_or(oid));
    }
    let tree_spec = format!("{git_ref}^{{tree}}");
    if let Ok(oid) = run_git(repo_root, &["rev-parse", "--verify", "--quiet", &tree_spec]) {
        return Ok(oid.trim().to_owned());
    }
    Err(Problem::new(format!("unknown git ref `{git_ref}` for `--since`"))
        .help("pass a valid commit, branch, or tag (for example `--since origin/main` or `--since HEAD~1`); in shallow CI checkouts, fetch the base ref first")
        .docs(Docs::CliCheck)
        .into())
}

fn run_git(repo_root: &Path, args: &[&str]) -> Result<String> {
    let out = git_output(repo_root, args)?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_owned();
        return Err(Problem::new(format!("`git` failed for `--since`: {stderr}")).into());
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

pub(crate) fn git_output(dir: &Path, args: &[&str]) -> Result<std::process::Output> {
    // A diff refreshes the index file unless it is told not to.
    let reads_only = ["-c", "diff.autoRefreshIndex=false", "-C"];
    let mut git = Command::new("git");
    Ok(git.args(reads_only).arg(dir).args(args).output()?)
}

fn is_python_path(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext == "py" || ext == "pyi")
}

/// The added lines of each file in the output of `git diff --unified=0 --inter-hunk-context=0
/// --no-color --diff-filter=ACMRT`, none for one that only lost lines or its old name.
fn parse_unified_zero_diff(diff: &str) -> FxHashMap<PathBuf, LineSet> {
    let mut added: FxHashMap<PathBuf, Vec<(u32, u32)>> = FxHashMap::default();
    let mut current: Option<PathBuf> = None;
    let mut in_hunk = false;
    for line in diff.lines() {
        if line.starts_with("diff --git ") {
            current = None;
            in_hunk = false;
        } else if in_hunk || !line.starts_with(['+', 'r']) {
            if let (Some(path), Some(range)) = (&current, line.strip_prefix("@@ ")) {
                in_hunk = true;
                let ranges = added.entry(path.clone()).or_default();
                ranges.extend(parse_hunk_new_range(range));
            }
        } else if let Some(path) = (line.strip_prefix("+++ ").and_then(|to| to_path(to, "b/")))
            .or_else(|| to_path(line.strip_prefix("rename to ")?, ""))
        {
            added.entry(path.clone()).or_default();
            current = Some(path);
        }
    }
    (added.into_iter())
        .map(|(path, ranges)| (path, LineSet::from_ranges(ranges)))
        .collect()
}

/// The Python file a header line of a diff names, below its `prefix`.
fn to_path(name: &str, prefix: &str) -> Option<PathBuf> {
    let name = name.trim_end_matches('\r');
    // Git appends a trailing tab to `+++` headers for unquoted paths containing spaces.
    let name = name.strip_suffix('\t').unwrap_or(name);
    let unquoted = if name.starts_with('"') && name.ends_with('"') && name.len() >= 2 {
        Cow::Owned(unescape_git_quoted(&name[1..name.len() - 1]))
    } else {
        Cow::Borrowed(name)
    };
    let path = Path::new(unquoted.strip_prefix(prefix)?);
    is_python_path(path).then(|| path.to_path_buf())
}

/// Unescape common C-escape sequences Git emits when quoting paths containing special characters.
fn unescape_git_quoted(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c == '\\'
            && let Some(next) = chars.next()
        {
            out.push(match next {
                't' => '\t',
                'n' => '\n',
                'r' => '\r',
                '\\' => '\\',
                '"' => '"',
                other => other,
            });
        } else {
            out.push(c);
        }
    }
    out
}

/// The lines the header of a hunk, after its `@@ `, adds to the new file: none for one that only
/// removes lines.
fn parse_hunk_new_range(header: &str) -> Option<(u32, u32)> {
    let (header, _) = header.split_once(" @@")?;
    let new_part = (header.split_whitespace()).find_map(|tok| tok.strip_prefix('+'))?;
    let (start, count) = new_part.split_once(',').unwrap_or((new_part, "1"));
    let (start, count): (u32, u32) = (start.parse().ok()?, count.parse().ok()?);
    (count > 0).then(|| (start, start.saturating_add(count - 1)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use heki_ast::Span;

    #[test]
    fn parses_unified_zero_diff_hunks_spaces_quotes_deletions_and_triple_plus_lines() {
        let diff = "\
diff --git a/README.md b/README.md
--- a/README.md
+++ b/README.md
@@ -1 +1 @@
-old
+new
diff --git a/has spaces/app.py b/has spaces/app.py
--- a/has spaces/app.py\t
+++ b/has spaces/app.py\t
@@ -10,0 +11,3 @@ def foo():
+++ value
+b = 2
+c = 3
@@ -20 +23 @@ def bar():
-old
+new
@@ -30,2 +32,0 @@ def baz():
-gone1
-gone2
diff --git \"a/tab\\tname.py\" \"b/tab\\tname.py\"
--- \"a/tab\\tname.py\"
+++ \"b/tab\\tname.py\"
@@ -0,0 +1,2 @@
+x = 1
+y = 2
diff --git a/pkg/deleted.py b/pkg/deleted.py
--- a/pkg/deleted.py
+++ /dev/null
@@ -1,2 +0,0 @@
-x = 1
-y = 2
";
        let parsed = parse_unified_zero_diff(diff);
        assert_eq!(parsed.len(), 2);
        let app = &parsed[Path::new("has spaces/app.py")];
        assert_eq!(*app, LineSet::Ranges(vec![(11, 13), (23, 23)]));
        assert!(app.overlaps(10, 11));
        assert!(app.overlaps(13, 15));
        assert!(!app.overlaps(14, 22));
        assert!(app.overlaps(23, 23));
        assert!(parse_hunk_new_range("-1 +0,1").is_none());
        assert!(LineSet::All.overlaps(1, 1));
        assert!(parsed.contains_key(Path::new("tab\tname.py")));
        assert_eq!(unescape_git_quoted(r#"a\nb\rc\\d\"e\x"#), "a\nb\rc\\d\"ex");
    }

    #[test]
    fn a_renamed_file_without_an_edit_has_no_added_line() {
        let diff = "\
diff --git a/core/a.py b/web/a.py
similarity index 100%
rename from core/a.py
rename to web/a.py
";
        let parsed = parse_unified_zero_diff(diff);
        assert_eq!(parsed[Path::new("web/a.py")], LineSet::Ranges(Vec::new()));
        assert_eq!(parsed.len(), 1);
    }

    #[test]
    fn remaps_added_lines_when_edits_add_or_remove_lines() {
        let source = "x = 0\na = 1\nb = 2\nc = 3\nd = 4\ne = 5\n";
        // Replace lines 2..=4 (`a = 1\nb = 2\nc = 3`) with a single line (`abc = 6`, delta = -2):
        // line 1 stays at 1, interior range `(3, 3)` maps to `(2, 2)`, and line 6 shifts to 4.
        let edit = TextEdit {
            span: Span { start: 6, end: 23 },
            replacement: "abc = 6".into(),
        };
        let noop = TextEdit {
            span: Span { start: 24, end: 29 },
            replacement: "d = 9".into(),
        };
        let remapped = |ranges, edits: &[&TextEdit]| {
            let mut added = LineSet::from_ranges(ranges);
            added.remap(source, edits);
            added
        };
        let lines = vec![(1, 1), (3, 3), (6, 6)];
        assert_eq!(
            remapped(lines, &[&edit, &noop]),
            LineSet::Ranges(vec![(1, 2), (4, 4)])
        );
        // A range starting before and extending past the edit shrinks its end by delta.
        assert_eq!(
            remapped(vec![(1, 6)], &[&edit]),
            LineSet::Ranges(vec![(1, 4)])
        );
        let mut all = LineSet::All;
        all.remap(source, &[&edit]);
        assert_eq!(all, LineSet::All);
    }
}
