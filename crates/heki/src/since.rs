//! `heki check --since <ref>`: diff-only PR gate backed by full-project analysis.
//!
//! Collects changed/added `.py`/`.pyi` files and 1-based added/modified line ranges from git,
//! denies the suppression comments of every tool there ([`apply_inline_policy`]), and filters
//! reported diagnostics to added/modified lines, touched function spans, or call-chain hops
//! introduced by the diff, less those the base of the diff had already ([`base`]).

mod base;

use crate::check::{log_line, shown_text};
use crate::{CheckArgs, OutputFormat};
use anyhow::Result;
use base::{Base, judge_all};
use heki_ast::raw_ast::{ExceptHandler, Stmt};
use heki_ast::{LineIndex, Ranged, Span};
use heki_diagnostics::{Diagnostic, FileLines, RatchetBaseline, TextEdit, UnresolvedSite};
use heki_env::problem::INVALID_SYNTAX;
use heki_env::{
    Docs, HekiConfig, InlineSuppressionTable, InlineSuppressionWord, InlineSuppressions,
    LintConfig, Problem,
};
use heki_rules::inline_policy::is_on_heki_comment;
use heki_rules::project::{
    FileError, Project, ProjectSources, canonical, is_suppression_report, regressed,
};
use heki_rules::{FoldedCount, RuleSelection, SummarySnapshot, recommend};
use rustc_hash::FxHashMap;
use std::borrow::Cow;
use std::cell::{Cell, OnceCell};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;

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
pub(crate) type SinceRun<'a> = (
    &'a ProjectSources<()>,
    &'a RuleSelection,
    Option<&'a SummarySnapshot>,
);

/// Added/modified lines and deletion boundaries recorded for one file in a git diff.
#[derive(Debug, Clone, PartialEq, Eq)]
struct FileChanges {
    added: LineSet,
    /// Sorted 1-based line numbers adjacent to pure deletions; used for touched-function detection
    /// only, never for inline-suppression matching.
    deletions: Vec<u32>,
}

impl FileChanges {
    fn all() -> Self {
        Self {
            added: LineSet::All,
            deletions: Vec::new(),
        }
    }

    /// In `git diff --unified=0`, `+N,0` denotes a deletion strictly after line `N`, so a
    /// deletion is inside a function `[start, end]` only when `start <= N < end`.
    fn deletions_overlap(&self, start: u32, end: u32) -> bool {
        let idx = self.deletions.partition_point(|&line| line < start);
        self.deletions.get(idx).is_some_and(|&line| line < end)
    }

    fn remap(&mut self, old_source: &str, edits: &[&TextEdit]) {
        let LineSet::Ranges(ranges) = &mut self.added else {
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
            for line in &mut self.deletions {
                if *line > old_end {
                    *line = shift_line(*line, delta);
                } else if *line >= old_start {
                    *line = old_start;
                }
            }
        }
        let taken = std::mem::take(ranges);
        self.added = LineSet::from_ranges(taken);
        self.deletions.sort_unstable();
        self.deletions.dedup();
    }
}

fn shift_line(line: u32, delta: i64) -> u32 {
    (i64::from(line) + delta).max(1) as u32
}

/// Changed and untracked Python files collected from git before project discovery.
#[derive(Debug, Clone)]
pub(crate) struct SinceDiff {
    pub(crate) git_ref: String,
    /// Keyed by canonical path on disk.
    files: FxHashMap<PathBuf, FileChanges>,
    base: Rc<Base>,
}

impl SinceDiff {
    /// The diff of the files as they are now, against the same base, of the project at `root`.
    /// A fix may change which files git takes for renamed, and the reports of the base are kept
    /// under the names of the files then: they are kept while the renames are the same.
    pub(crate) fn again(&self, analyzed_paths: &[PathBuf], root: &Path) -> Result<Self> {
        let now = collect(&self.git_ref, analyzed_paths)?;
        let base = Rc::clone(match self.base.renamed.get() {
            Some(renamed) if now.base.renamed_files(root)? != *renamed => &now.base,
            _ => &self.base,
        });
        Ok(Self { base, ..now })
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    /// Remap a file's recorded diff ranges after an in-memory fix pass changes line numbers.
    pub(crate) fn remap_file(&mut self, path: &Path, old_source: &str, edits: Vec<&TextEdit>) {
        if let Ok(canon) = canonical(path)
            && let Some(changes) = self.files.get_mut(&canon)
        {
            changes.remap(old_source, &edits);
        }
    }

    /// Resolve the git diff against the files that `project` actually analyzes (or failed to
    /// parse), keying entries by `ProjectFile::path` so filtering diagnostics is O(1).
    pub(crate) fn resolve<T, C>(&self, project: &Project<T, C>) -> ResolvedSince {
        let mut files: FxHashMap<PathBuf, FileDiffInfo> = FxHashMap::default();
        for file in &project.files {
            let Some(changes) = canonical(&file.path)
                .ok()
                .and_then(|canon| self.files.get(&canon))
            else {
                continue;
            };
            let line_index = LineIndex::from_source(&file.source);
            let touched_function_spans = match &changes.added {
                LineSet::All => LineSet::All,
                LineSet::Ranges(_) => touched_function_spans_in(&file.source, &line_index, changes),
            };
            files.insert(
                file.path.clone(),
                FileDiffInfo {
                    added: changes.added.clone(),
                    line_index: Some(line_index),
                    touched_function_spans,
                },
            );
        }
        for err in &project.errors {
            let Some(changes) = canonical(&err.path)
                .ok()
                .and_then(|canon| self.files.get(&canon))
            else {
                continue;
            };
            files
                .entry(err.path.clone())
                .or_insert_with(|| FileDiffInfo {
                    added: changes.added.clone(),
                    line_index: None,
                    touched_function_spans: LineSet::Ranges(Vec::new()),
                });
        }
        ResolvedSince {
            git_ref: self.git_ref.clone(),
            files,
            base: Rc::clone(&self.base),
            left_out: Cell::default(),
        }
    }
}

/// Emit empty output when `--since` finds zero changed or untracked Python files.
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

/// Diff metadata for one analyzed (or unparseable) file in a `--since` run.
struct FileDiffInfo {
    added: LineSet,
    line_index: Option<LineIndex>,
    touched_function_spans: LineSet,
}

impl FileDiffInfo {
    fn end_line(&self, line: u32, span: Span) -> u32 {
        match &self.line_index {
            Some(index) if span.end > span.start => index.line(span.end - 1).max(line),
            _ => line,
        }
    }

    fn added_overlaps(&self, line: u32, span: Span) -> bool {
        self.added.overlaps(line, self.end_line(line, span))
    }

    fn function_overlaps(&self, line: u32, span: Span) -> bool {
        self.touched_function_spans
            .overlaps(line, self.end_line(line, span))
    }
}

/// Resolved diff scope for filtering diagnostics, fixes, and file errors of a `--since` run.
pub(crate) struct ResolvedSince {
    pub(crate) git_ref: String,
    files: FxHashMap<PathBuf, FileDiffInfo>,
    base: Rc<Base>,
    /// How many reports of the changes [`Self::keep`] left out, as the base had them.
    left_out: Cell<usize>,
}

impl ResolvedSince {
    /// The git ref and the number of changed files, as the last line of a text run names them.
    pub(crate) fn summary(&self) -> (&str, usize) {
        (&self.git_ref, self.files.len())
    }

    pub(crate) fn contains_file(&self, path: &Path) -> bool {
        self.files.contains_key(path)
    }

    /// Whether `d` belongs to the changes introduced since `git_ref`:
    /// - inline suppression reports match strictly on added/modified lines so legacy suppressions
    ///   even in the same function remain clean;
    /// - `invalid-syntax` reports match whenever the file itself is in the diff;
    /// - other diagnostics match when their primary span, a call-chain hop (`related`), or a
    ///   touched named function's source range overlaps the diff.
    pub(crate) fn matches(&self, d: &Diagnostic) -> bool {
        if is_suppression_report(&d.rule_code) {
            return self
                .files
                .get(&d.path)
                .is_some_and(|info| info.added_overlaps(d.line, d.span));
        }
        if d.rule_code == INVALID_SYNTAX {
            return self.files.contains_key(&d.path);
        }
        if let Some(info) = self.files.get(&d.path)
            && (info.added_overlaps(d.line, d.span)
                || (d.qualname != "<module>" && info.function_overlaps(d.line, d.span)))
        {
            return true;
        }
        d.related.iter().any(|r| {
            self.files
                .get(&r.path)
                .is_some_and(|info| info.added_overlaps(r.line, r.span))
        }) || d.unresolved_sites.iter().any(|site| {
            let (path, line, span) = unresolved_site_place(site);
            self.files
                .get(path)
                .is_some_and(|info| info.added_overlaps(line, span))
        })
    }

    /// Whether `diags`, or the files of `project` that do not parse, have a report of the changes
    /// that the base may have had.
    pub(crate) fn compares(&self, diags: &[Diagnostic], project: &ProjectSources<()>) -> bool {
        (diags.iter()).any(|d| !is_on_heki_comment(d) && self.matches(d))
            || (project.errors.iter()).any(|e| self.files.contains_key(&e.path))
    }

    /// Keep the reports of `diags`, the ones of `all` that a baseline leaves in their order,
    /// that belong to the changes and that the base did not have. `all` is every report of the
    /// run: what a baseline or a line outside the changes holds back takes its part of what the
    /// base had. The base is analyzed only when a report is left to compare, and only its changed
    /// files when each is on a suppression comment.
    pub(crate) fn keep(&self, diags: &mut Vec<Diagnostic>, all: &[Diagnostic], run: SinceRun<'_>) {
        diags.retain(|d| self.matches(d));
        if diags.iter().all(is_on_heki_comment) {
            return;
        }
        let comments = (diags.iter()).all(|d| is_suppression_report(&d.rule_code));
        let comments = comments.then(|| self.base.analyze(run, Some(self)).ok());
        if let Some([old, _]) = (comments.flatten().as_ref()).or_else(|| self.base.reports(run)) {
            let there = leave_out(diags, all, old, run.0);
            self.left_out.set(FoldedCount::of(there.iter()).shown());
        }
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
        self.keep(&mut new, &all, run);
        self.left_out.set(of_rules + self.left_out.get());
        errors.retain(|e| !e.kind.is_report() || new.iter().any(|d| d.path == e.path));
        self.note(format);
    }

    /// Say how many reports of the changes were left out as the base had them, or why none was.
    pub(crate) fn note(&self, format: OutputFormat) {
        let (git_ref, left_out) = (&self.git_ref, self.left_out.get());
        if let Some(Err(cause)) = self.base.reports.get() {
            log!(
                format,
                "note: heki could not analyze the project at `{git_ref}` ({cause}), so a report may have been there already"
            );
        } else if left_out > 0 {
            log!(
                format,
                "note: {left_out} report(s) in the changed code were there at `{git_ref}` and do not fail this run"
            );
        }
    }

    /// How many of `withheld`, which the run of `all` withholds, belong to the changes, counted as
    /// output prints them: without those the base had, if it was analyzed for other reports. Empty
    /// when the run does not print the count (`told`).
    pub(crate) fn withheld(
        &self,
        withheld: &[Diagnostic],
        all: &[Diagnostic],
        project: &ProjectSources<()>,
        told: bool,
    ) -> FoldedCount {
        let mut new = withheld.to_vec();
        new.retain(|d| told && self.matches(d));
        if !new.is_empty()
            && let Some(Ok([_, old])) = self.base.reports.get()
        {
            leave_out(&mut new, &[all, withheld].concat(), old, project);
        }
        FoldedCount::of(new.iter())
    }

    /// Keep only file errors belonging to changed files and log a single note for untouched files
    /// that could not be analyzed.
    pub(crate) fn filter_errors<'e>(
        &self,
        errors: &'e [FileError],
        format: OutputFormat,
    ) -> Vec<&'e FileError> {
        let (shown, others): (Vec<&FileError>, Vec<&FileError>) = errors.iter().partition(|e| {
            self.files.contains_key(&e.path)
                || e.kind == heki_rules::project::FileErrorKind::ChangedWhileFixing
        });
        if !others.is_empty() {
            let mut paths: Vec<String> = others
                .iter()
                .take(recommend::MAX_EXAMPLES)
                .map(|e| format!("`{}`", shown_text(&e.path)))
                .collect();
            if others.len() > recommend::MAX_EXAMPLES {
                paths.push("...".to_owned());
            }
            log_line(
                format,
                &format!(
                    "note: {} unchanged file(s) could not be analyzed: {}; excluded from `--since {}`",
                    others.len(),
                    paths.join(", "),
                    self.git_ref
                ),
            );
        }
        shown
    }
}

/// Take out of `diags`, some of `all` in their order, those that `old`, the reports of the base,
/// holds of all of them.
fn leave_out(
    diags: &mut Vec<Diagnostic>,
    all: &[Diagnostic],
    old: &RatchetBaseline,
    project: &ProjectSources<()>,
) -> Vec<Diagnostic> {
    let mut judged = all.to_vec();
    judge_all(&mut judged);
    let new = regressed(old, &judged, &project.baseline_key());
    let mut all = all.iter().zip(new);
    let mut is_new = |d: &Diagnostic| all.find(|(of, _)| *of == d).is_some_and(|(_, new)| new);
    let (new, there) = diags.drain(..).partition(|d| is_new(d));
    *diags = new;
    there
}

/// Read `lint.inline-suppressions` under `--since` as the table that denies the comments of every
/// tool, unless the configuration sets it to `"allow"` or to a table of its own: an agent silences
/// another tool as readily as heki.
pub(crate) fn apply_inline_policy(lint: &mut LintConfig) {
    use InlineSuppressions::{Table, Word};
    if let None | Some(Word(InlineSuppressionWord::Report)) = lint.inline_suppressions {
        lint.inline_suppressions = Some(Table(InlineSuppressionTable::default()));
    }
}

/// Collect changed and untracked Python files relative to `git_ref` from the git repository
/// containing `analyzed_paths`.
pub(crate) fn collect(git_ref: &str, analyzed_paths: &[PathBuf]) -> Result<SinceDiff> {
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
        &base_oid,
        "--",
        "*.py",
        "*.pyi",
    ];
    let diff_out = run_git(&repo_root, &diff_args)?;
    let mut raw_files = parse_unified_zero_diff(&diff_out);
    let ls_args = [
        "ls-files",
        "--others",
        "--exclude-standard",
        "-z",
        "--",
        "*.py",
        "*.pyi",
    ];
    let untracked = run_git(&repo_root, &ls_args)?;
    for entry in untracked.split('\0').filter(|s| !s.is_empty()) {
        let rel = Path::new(entry);
        if is_python_path(rel) {
            raw_files.insert(rel.to_path_buf(), FileChanges::all());
        }
    }
    let mut files = FxHashMap::default();
    for (rel, changes) in raw_files {
        let abs = repo_root.join(rel);
        // Never follow symlinks onto an unchanged target file: git's diff for a symlink records
        // the link destination, not edits to the target Python source.
        let regular_file = std::fs::symlink_metadata(&abs).is_ok_and(|m| m.file_type().is_file());
        if regular_file && let Ok(canon) = canonical(&abs) {
            files.insert(canon, changes);
        }
    }
    let base = Rc::new(Base {
        repo_root,
        oid: base_oid,
        reports: OnceCell::new(),
        renamed: OnceCell::new(),
    });
    Ok(SinceDiff {
        git_ref: git_ref.to_owned(),
        files,
        base,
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

fn git_output(dir: &Path, args: &[&str]) -> Result<std::process::Output> {
    // A diff refreshes the index file unless it is told not to.
    let reads_only = ["-c", "diff.autoRefreshIndex=false", "-C"];
    let mut git = Command::new("git");
    Ok(git.args(reads_only).arg(dir).args(args).output()?)
}

fn is_python_path(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext == "py" || ext == "pyi")
}

/// One parsed `@@ ... @@` hunk header on the new-file side.
enum HunkRange {
    Added(u32, u32),
    Deleted(u32),
}

#[derive(Default)]
struct RawFileHunks {
    added: Vec<(u32, u32)>,
    deletions: Vec<u32>,
}

/// Parse `git diff --unified=0 --inter-hunk-context=0 --no-color --diff-filter=ACMR` output into
/// per-file added line ranges and deletion boundaries.
fn parse_unified_zero_diff(diff: &str) -> FxHashMap<PathBuf, FileChanges> {
    let mut raw: FxHashMap<PathBuf, RawFileHunks> = FxHashMap::default();
    let mut current: Option<PathBuf> = None;
    let mut in_hunk = false;
    for line in diff.lines() {
        if line.starts_with("diff --git ") {
            current = None;
            in_hunk = false;
        } else if !in_hunk && let Some(rest) = line.strip_prefix("+++ ") {
            current = parse_diff_path(rest);
        } else if let Some(path) = &current
            && let Some(hunk) = parse_hunk_new_range(line)
        {
            in_hunk = true;
            let entry = raw.entry(path.clone()).or_default();
            match hunk {
                HunkRange::Added(start, end) => entry.added.push((start, end)),
                HunkRange::Deleted(at) => entry.deletions.push(at),
            }
        }
    }
    raw.into_iter()
        .map(|(path, mut hunks)| {
            hunks.deletions.sort_unstable();
            hunks.deletions.dedup();
            (
                path,
                FileChanges {
                    added: LineSet::from_ranges(hunks.added),
                    deletions: hunks.deletions,
                },
            )
        })
        .collect()
}

fn parse_diff_path(rest: &str) -> Option<PathBuf> {
    let rest = rest.trim_end_matches('\r');
    // Git appends a trailing tab to `+++` headers for unquoted paths containing spaces.
    let rest = rest.strip_suffix('\t').unwrap_or(rest);
    let unquoted = if rest.starts_with('"') && rest.ends_with('"') && rest.len() >= 2 {
        Cow::Owned(unescape_git_quoted(&rest[1..rest.len() - 1]))
    } else {
        Cow::Borrowed(rest)
    };
    let rel = unquoted.strip_prefix("b/")?;
    let path = Path::new(rel);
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

fn unresolved_site_place(site: &UnresolvedSite) -> (&Path, u32, Span) {
    match site {
        UnresolvedSite::Call(c) => (&c.path, c.line, c.span),
        UnresolvedSite::Read(r) => (&r.path, r.line, r.span),
        UnresolvedSite::Write(w) => (&w.path, w.line, w.span),
    }
}

fn parse_hunk_new_range(line: &str) -> Option<HunkRange> {
    let header = line.strip_prefix("@@ ")?.split(" @@").next()?;
    let new_part = header
        .split_whitespace()
        .find_map(|tok| tok.strip_prefix('+'))?;
    let (start, count) = match new_part.split_once(',') {
        Some((s, c)) => (s.parse::<u32>().ok()?, c.parse::<u32>().ok()?),
        None => (new_part.parse::<u32>().ok()?, 1),
    };
    if count == 0 {
        Some(HunkRange::Deleted(start.max(1)))
    } else {
        (start > 0).then(|| HunkRange::Added(start, start.saturating_add(count - 1)))
    }
}

/// Collect line spans of function and method definitions in `source` that overlap `changes`.
fn touched_function_spans_in(
    source: &str,
    line_index: &LineIndex,
    changes: &FileChanges,
) -> LineSet {
    let Ok(parsed) = heki_ast::parse_module(source) else {
        return LineSet::Ranges(Vec::new());
    };
    let mut spans: Vec<(u32, u32)> = Vec::new();
    let mut stack: Vec<&[Stmt]> = vec![parsed.suite()];
    while let Some(stmts) = stack.pop() {
        for stmt in stmts {
            match stmt {
                Stmt::FunctionDef(f) => {
                    let range = f.range();
                    let start = line_index.line(range.start().to_u32());
                    let end_byte = range
                        .end()
                        .to_u32()
                        .saturating_sub(1)
                        .max(range.start().to_u32());
                    let end = line_index.line(end_byte);
                    if changes.added.overlaps(start, end) || changes.deletions_overlap(start, end) {
                        spans.push((start, end));
                    }
                    stack.push(&f.body);
                }
                Stmt::ClassDef(c) => stack.push(&c.body),
                Stmt::If(s) => {
                    stack.push(&s.body);
                    for clause in &s.elif_else_clauses {
                        stack.push(&clause.body);
                    }
                }
                Stmt::For(s) => {
                    stack.push(&s.body);
                    stack.push(&s.orelse);
                }
                Stmt::While(s) => {
                    stack.push(&s.body);
                    stack.push(&s.orelse);
                }
                Stmt::With(s) => stack.push(&s.body),
                Stmt::Try(s) => {
                    stack.push(&s.body);
                    for ExceptHandler::ExceptHandler(h) in &s.handlers {
                        stack.push(&h.body);
                    }
                    stack.push(&s.orelse);
                    stack.push(&s.finalbody);
                }
                Stmt::Match(s) => {
                    for case in &s.cases {
                        stack.push(&case.body);
                    }
                }
                _ => {}
            }
        }
    }
    LineSet::from_ranges(spans)
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let app = parsed.get(Path::new("has spaces/app.py")).unwrap();
        assert_eq!(app.added, LineSet::Ranges(vec![(11, 13), (23, 23)]));
        assert_eq!(app.deletions, vec![32]);
        assert!(app.added.overlaps(10, 11));
        assert!(app.added.overlaps(13, 15));
        assert!(!app.added.overlaps(14, 22));
        assert!(app.added.overlaps(23, 23));
        assert!(app.deletions_overlap(30, 35));
        assert!(!app.deletions_overlap(30, 32));
        assert!(!app.deletions_overlap(1, 31));
        assert!(parse_hunk_new_range("@@ -1 +0,1 @@").is_none());
        assert!(LineSet::All.overlaps(1, 1));
        assert!(parsed.contains_key(Path::new("tab\tname.py")));
        assert_eq!(unescape_git_quoted(r#"a\nb\rc\\d\"e\x"#), "a\nb\rc\\d\"ex");
        let info = FileDiffInfo {
            added: app.added.clone(),
            line_index: None,
            touched_function_spans: LineSet::Ranges(Vec::new()),
        };
        assert!(info.added_overlaps(12, Span { start: 0, end: 0 }));
        assert!(!info.added_overlaps(15, Span { start: 0, end: 0 }));
    }

    #[test]
    fn collects_touched_function_spans_and_distinguishes_same_qualname_definitions() {
        let source = "\
class Foo:
    @property
    def x(self):
        return self._x

    @x.setter
    def x(self, val):
        if True:
            def nested():
                return val
        else:
            pass
        for _ in range(1):
            pass
        while False:
            pass
        with ctx():
            pass
        try:
            pass
        except Exception:
            pass
        match val:
            case 1:
                def in_match():
                    return 3
";
        let index = LineIndex::from_source(source);
        // Edit only inside the setter (line 10 and line 26): getter (lines 3-4) stays untouched.
        let changes = FileChanges {
            added: LineSet::from_ranges(vec![(10, 10), (26, 26)]),
            deletions: Vec::new(),
        };
        let spans = touched_function_spans_in(source, &index, &changes);
        assert!(!spans.overlaps(3, 4));
        assert!(spans.overlaps(7, 26));
        assert_eq!(
            touched_function_spans_in("def broken(:", &index, &changes),
            LineSet::Ranges(Vec::new())
        );
    }

    #[test]
    fn remaps_diff_ranges_when_edits_add_or_remove_lines() {
        let source = "x = 0\na = 1\nb = 2\nc = 3\nd = 4\ne = 5\n";
        let mut changes = FileChanges {
            added: LineSet::from_ranges(vec![(1, 1), (3, 3), (6, 6)]),
            deletions: vec![1, 3, 5],
        };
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
        changes.remap(source, &[&edit, &noop]);
        assert_eq!(changes.added, LineSet::Ranges(vec![(1, 2), (4, 4)]));
        assert_eq!(changes.deletions, vec![1, 2, 3]);

        // A range starting before and extending past the edit shrinks its end by delta.
        let mut spanning = FileChanges {
            added: LineSet::from_ranges(vec![(1, 6)]),
            deletions: Vec::new(),
        };
        spanning.remap(source, &[&edit]);
        assert_eq!(spanning.added, LineSet::Ranges(vec![(1, 4)]));

        // `LineSet::All` stays `All` without modification.
        let mut all = FileChanges::all();
        all.remap(source, &[&edit]);
        assert_eq!(all.added, LineSet::All);

        // All three `UnresolvedSite` variants resolve to their file, line, and span.
        let span = Span { start: 0, end: 1 };
        let call = UnresolvedSite::Call(heki_diagnostics::UnresolvedCall {
            path: PathBuf::from("a.py"),
            line: 2,
            column: 1,
            function: "f".to_owned(),
            callee: None,
            reason: "r".to_owned(),
            parameter: None,
            span,
        });
        let read = UnresolvedSite::Read(heki_diagnostics::UnresolvedRead {
            path: PathBuf::from("b.py"),
            line: 3,
            column: 1,
            function: "f".to_owned(),
            attribute: None,
            kind: "get_attr".to_owned(),
            access: heki_diagnostics::ReadAccess::Read,
            span,
        });
        let write = UnresolvedSite::Write(heki_diagnostics::UnresolvedWrite {
            path: PathBuf::from("c.py"),
            line: 4,
            column: 1,
            function: "f".to_owned(),
            attribute: None,
            kind: "set_attr".to_owned(),
            span,
        });
        assert_eq!(unresolved_site_place(&call), (Path::new("a.py"), 2, span));
        assert_eq!(unresolved_site_place(&read), (Path::new("b.py"), 3, span));
        assert_eq!(unresolved_site_place(&write), (Path::new("c.py"), 4, span));

        // `ResolvedSince::matches` checks `unresolved_sites` on aggregated contract diagnostics.
        let mut resolved_files = FxHashMap::default();
        resolved_files.insert(
            PathBuf::from("a.py"),
            FileDiffInfo {
                added: LineSet::from_ranges(vec![(2, 2)]),
                line_index: None,
                touched_function_spans: LineSet::Ranges(Vec::new()),
            },
        );
        let resolved = ResolvedSince {
            git_ref: "HEAD".to_owned(),
            files: resolved_files,
            base: Rc::new(Base {
                repo_root: PathBuf::new(),
                oid: String::new(),
                reports: OnceCell::new(),
                renamed: OnceCell::new(),
            }),
            left_out: Cell::default(),
        };
        let diag = Diagnostic {
            path: PathBuf::from("caller.py"),
            line: 1,
            column: 1,
            span,
            qualname: "f".to_owned(),
            rule_code: "EFF201".to_owned(),
            rule_slug: "effect-boundary".to_owned(),
            target: Default::default(),
            severity: heki_env::Severity::Error,
            certainty: heki_diagnostics::Certainty::Exact,
            consequence: None,
            message: Default::default(),
            help: None,
            evidence: None,
            blocker: None,
            related: Vec::new(),
            contract_locations: Vec::new(),
            fix: None,
            sites: 1,
            unresolved_sites: vec![call],
            fold_key: None,
            open_records: Vec::new(),
            heuristic_reason: None,
            contracts: Vec::new(),
            contract_entries: Vec::new(),
            allowed_examples: Vec::new(),
            group: false,
            key_target: None,
            key_module: None,
            reached: Vec::new(),
            key_qualname: None,
            folded: Vec::new(),
            fails_run_by_config: false,
            baseline_never: false,
        };
        assert!(resolved.matches(&diag));
    }
}
