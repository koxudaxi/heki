//! `heki check --since <ref>`: diff-only PR gate backed by full-project analysis.
//!
//! Collects changed/added `.py`/`.pyi` files and 1-based added/modified line ranges from git,
//! activates `lint.inline-suppressions = { deny = "all" }` on diff lines unless explicitly set to
//! `"allow"`, and filters reported diagnostics to added/modified lines, touched functions, or
//! call-chain hops introduced by the diff.

use crate::OutputFormat;
use crate::check::{log_line, shown_text};
use anyhow::Result;
use heki_ast::raw_ast::{ExceptHandler, Stmt};
use heki_ast::{LineIndex, Ranged, Span};
use heki_diagnostics::Diagnostic;
use heki_env::problem::INVALID_SYNTAX;
use heki_env::{
    DeniedTools, Docs, EveryTool, InlineSuppressionTable, InlineSuppressionWord,
    InlineSuppressions, LintConfig, Problem,
};
use heki_rules::project::{FileError, Project, canonical, is_suppression_report};
use heki_rules::recommend;
use rustc_hash::{FxHashMap, FxHashSet};
use std::path::{Path, PathBuf};
use std::process::Command;

/// 1-based line ranges added or modified in one file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum LineSet {
    /// Every line is new (an untracked Python file).
    All,
    /// Inclusive 1-based `(start, end)` added or modified line ranges.
    Ranges(Vec<(u32, u32)>),
}

impl LineSet {
    pub(crate) fn overlaps(&self, start: u32, end: u32) -> bool {
        match self {
            Self::All => true,
            Self::Ranges(ranges) => ranges.iter().any(|&(s, e)| start <= e && s <= end),
        }
    }
}

/// Changed and untracked Python files collected from git before project discovery.
#[derive(Debug, Clone)]
pub(crate) struct SinceDiff {
    pub(crate) git_ref: String,
    /// Keyed by canonical path on disk.
    files: FxHashMap<PathBuf, LineSet>,
}

impl SinceDiff {
    pub(crate) fn is_empty(&self) -> bool {
        self.files.is_empty()
    }
}

/// Emit empty output when `--since` finds zero changed or untracked Python files.
pub(crate) fn finish_empty(
    git_ref: &str,
    args: &crate::CheckArgs,
    styles: &heki_diagnostics::Stylesheet,
) -> Result<std::process::ExitCode> {
    let format = crate::check::format_of(args.output_format);
    match args.output_format {
        OutputFormat::Full | OutputFormat::Concise => {
            let notes = crate::color::stderr_styles(args.color);
            eprintln!(
                "{}",
                notes.heading(format_args!("No changed Python files since {git_ref}."))
            );
        }
        OutputFormat::Json | OutputFormat::Github | OutputFormat::Sarif => {
            print!(
                "{}",
                heki_diagnostics::render(&[], &[], format, styles, &|_, _| None)
            );
        }
    }
    Ok(std::process::ExitCode::SUCCESS)
}

impl SinceDiff {
    /// Resolve the git diff against the files that `project` actually analyzes (or failed to
    /// parse), keying entries by `ProjectFile::path` so filtering diagnostics is O(1).
    pub(crate) fn resolve<T, C>(&self, project: &Project<T, C>) -> ResolvedSince {
        let mut files: FxHashMap<PathBuf, FileDiffInfo> = FxHashMap::default();
        for file in &project.files {
            let Ok(canon) = canonical(&file.path) else {
                continue;
            };
            let Some(lines) = self.files.get(&canon) else {
                continue;
            };
            let line_index = LineIndex::from_source(&file.source);
            let touched_functions = match lines {
                LineSet::All => FxHashSet::default(),
                LineSet::Ranges(_) => touched_functions_in(&file.source, &line_index, lines),
            };
            files.insert(
                file.path.clone(),
                FileDiffInfo {
                    lines: lines.clone(),
                    line_index: Some(line_index),
                    touched_functions,
                },
            );
        }
        for err in &project.errors {
            let Ok(canon) = canonical(&err.path) else {
                continue;
            };
            let Some(lines) = self.files.get(&canon) else {
                continue;
            };
            files
                .entry(err.path.clone())
                .or_insert_with(|| FileDiffInfo {
                    lines: lines.clone(),
                    line_index: None,
                    touched_functions: FxHashSet::default(),
                });
        }
        ResolvedSince {
            git_ref: self.git_ref.clone(),
            files,
        }
    }
}

/// Diff metadata for one analyzed (or unparseable) file in a `--since` run.
struct FileDiffInfo {
    lines: LineSet,
    line_index: Option<LineIndex>,
    touched_functions: FxHashSet<String>,
}

impl FileDiffInfo {
    fn span_overlaps(&self, line: u32, span: Span) -> bool {
        let end_line = match &self.line_index {
            Some(index) if span.end > span.start => index.line(span.end - 1).max(line),
            _ => line,
        };
        self.lines.overlaps(line, end_line)
    }
}

/// Resolved diff scope for filtering diagnostics, fixes, and file errors of a `--since` run.
pub(crate) struct ResolvedSince {
    pub(crate) git_ref: String,
    files: FxHashMap<PathBuf, FileDiffInfo>,
}

impl ResolvedSince {
    pub(crate) fn file_count(&self) -> usize {
        self.files.len()
    }

    pub(crate) fn contains_file(&self, path: &Path) -> bool {
        self.files.contains_key(path)
    }

    /// Whether `d` belongs to the changes introduced since `git_ref`:
    /// - inline suppression reports match strictly on added/modified lines so legacy suppressions
    ///   even in the same function remain clean;
    /// - `invalid-syntax` reports match whenever the file itself is in the diff;
    /// - other diagnostics match when their primary span, a call-chain hop (`related`), or a
    ///   named enclosing function overlaps an added/modified line.
    pub(crate) fn matches(&self, d: &Diagnostic) -> bool {
        if is_suppression_report(&d.rule_code) {
            return self
                .files
                .get(&d.path)
                .is_some_and(|info| info.span_overlaps(d.line, d.span));
        }
        if d.rule_code == INVALID_SYNTAX {
            return self.files.contains_key(&d.path);
        }
        if let Some(info) = self.files.get(&d.path)
            && (info.span_overlaps(d.line, d.span)
                || (d.qualname != "<module>" && info.touched_functions.contains(&d.qualname)))
        {
            return true;
        }
        d.related.iter().any(|r| {
            self.files
                .get(&r.path)
                .is_some_and(|info| info.span_overlaps(r.line, r.span))
        })
    }

    pub(crate) fn keep(&self, diags: &mut Vec<Diagnostic>) {
        diags.retain(|d| self.matches(d));
    }

    /// Keep only file errors belonging to changed files and log a single note for untouched files
    /// that could not be analyzed.
    pub(crate) fn filter_errors<'e>(
        &self,
        errors: &'e [FileError],
        format: OutputFormat,
    ) -> Vec<&'e FileError> {
        let (shown, others): (Vec<&FileError>, Vec<&FileError>) = errors
            .iter()
            .partition(|e| self.files.contains_key(&e.path));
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

/// Activate `lint.inline-suppressions = { deny = "all" }` under `--since` unless the
/// configuration explicitly sets `inline-suppressions = "allow"` or supplies a custom table.
pub(crate) fn apply_inline_policy(lint: &mut LintConfig) {
    match lint.inline_suppressions {
        Some(InlineSuppressions::Word(InlineSuppressionWord::Allow))
        | Some(InlineSuppressions::Table(_)) => {}
        None | Some(InlineSuppressions::Word(InlineSuppressionWord::Report)) => {
            lint.inline_suppressions = Some(InlineSuppressions::Table(InlineSuppressionTable {
                deny: Some(DeniedTools::All(EveryTool::All)),
                ..InlineSuppressionTable::default()
            }));
        }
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
    let diff_out = run_git(
        &repo_root,
        &[
            "-c",
            "core.quotepath=false",
            "-c",
            "diff.noprefix=false",
            "-c",
            "diff.mnemonicPrefix=false",
            "diff",
            "--unified=0",
            "--no-color",
            "--diff-filter=ACMR",
            &base_oid,
            "--",
        ],
    )?;
    let mut raw_files: FxHashMap<PathBuf, LineSet> = parse_unified_zero_diff(&diff_out)
        .into_iter()
        .map(|(path, ranges)| (path, LineSet::Ranges(ranges)))
        .collect();
    let untracked = run_git(
        &repo_root,
        &["ls-files", "--others", "--exclude-standard", "-z"],
    )?;
    for entry in untracked.split('\0').filter(|s| !s.is_empty()) {
        let rel = Path::new(entry);
        if is_python_path(rel) {
            raw_files.insert(rel.to_path_buf(), LineSet::All);
        }
    }
    let mut files = FxHashMap::default();
    for (rel, line_set) in raw_files {
        let abs = repo_root.join(rel);
        if let Ok(canon) = canonical(&abs) {
            files.insert(canon, line_set);
        }
    }
    Ok(SinceDiff {
        git_ref: git_ref.to_owned(),
        files,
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
    Ok(PathBuf::from(String::from_utf8_lossy(&out.stdout).trim()))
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
    Ok(Command::new("git").arg("-C").arg(dir).args(args).output()?)
}

fn is_python_path(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext == "py" || ext == "pyi")
}

/// Parse `git diff --unified=0 --no-color --diff-filter=ACMR` output into added/modified 1-based
/// line ranges per Python file.
fn parse_unified_zero_diff(diff: &str) -> FxHashMap<PathBuf, Vec<(u32, u32)>> {
    let mut files: FxHashMap<PathBuf, Vec<(u32, u32)>> = FxHashMap::default();
    let mut current: Option<PathBuf> = None;
    for line in diff.lines() {
        if line.starts_with("diff --git ") {
            current = None;
        } else if let Some(rest) = line.strip_prefix("+++ ") {
            current = parse_diff_path(rest);
        } else if let Some(path) = &current
            && let Some(range) = parse_hunk_new_range(line)
        {
            files.entry(path.clone()).or_default().push(range);
        }
    }
    files
}

fn parse_diff_path(rest: &str) -> Option<PathBuf> {
    let rest = rest.trim_end_matches('\r');
    let rel = rest.strip_prefix("b/")?;
    let path = Path::new(rel);
    is_python_path(path).then(|| path.to_path_buf())
}

fn parse_hunk_new_range(line: &str) -> Option<(u32, u32)> {
    let header = line.strip_prefix("@@ ")?.split(" @@").next()?;
    let new_part = header
        .split_whitespace()
        .find_map(|tok| tok.strip_prefix('+'))?;
    let (start, count) = match new_part.split_once(',') {
        Some((s, c)) => (s.parse::<u32>().ok()?, c.parse::<u32>().ok()?),
        None => (new_part.parse::<u32>().ok()?, 1),
    };
    (count > 0 && start > 0).then(|| (start, start.saturating_add(count - 1)))
}

/// Collect qualified names of functions and methods in `source` whose line span overlaps `lines`.
fn touched_functions_in(
    source: &str,
    line_index: &LineIndex,
    lines: &LineSet,
) -> FxHashSet<String> {
    let Ok(parsed) = heki_ast::parse_module(source) else {
        return FxHashSet::default();
    };
    let mut touched = FxHashSet::default();
    let mut stack: Vec<(String, bool, &[Stmt])> = vec![(String::new(), false, parsed.suite())];
    while let Some((prefix, in_fn, stmts)) = stack.pop() {
        for stmt in stmts {
            match stmt {
                Stmt::FunctionDef(f) => {
                    let qualname = join_qualname(&prefix, in_fn, f.name.as_str());
                    let range = f.range();
                    let start = line_index.line(range.start().to_u32());
                    let end_byte = range
                        .end()
                        .to_u32()
                        .saturating_sub(1)
                        .max(range.start().to_u32());
                    let end = line_index.line(end_byte);
                    if lines.overlaps(start, end) {
                        touched.insert(qualname.clone());
                    }
                    stack.push((qualname, true, &f.body));
                }
                Stmt::ClassDef(c) => {
                    let qualname = join_qualname(&prefix, in_fn, c.name.as_str());
                    stack.push((qualname, false, &c.body));
                }
                Stmt::If(s) => {
                    stack.push((prefix.clone(), in_fn, &s.body));
                    for clause in &s.elif_else_clauses {
                        stack.push((prefix.clone(), in_fn, &clause.body));
                    }
                }
                Stmt::For(s) => {
                    stack.push((prefix.clone(), in_fn, &s.body));
                    stack.push((prefix.clone(), in_fn, &s.orelse));
                }
                Stmt::While(s) => {
                    stack.push((prefix.clone(), in_fn, &s.body));
                    stack.push((prefix.clone(), in_fn, &s.orelse));
                }
                Stmt::With(s) => {
                    stack.push((prefix.clone(), in_fn, &s.body));
                }
                Stmt::Try(s) => {
                    stack.push((prefix.clone(), in_fn, &s.body));
                    for ExceptHandler::ExceptHandler(h) in &s.handlers {
                        stack.push((prefix.clone(), in_fn, &h.body));
                    }
                    stack.push((prefix.clone(), in_fn, &s.orelse));
                    stack.push((prefix.clone(), in_fn, &s.finalbody));
                }
                Stmt::Match(s) => {
                    for case in &s.cases {
                        stack.push((prefix.clone(), in_fn, &case.body));
                    }
                }
                _ => {}
            }
        }
    }
    touched
}

fn join_qualname(prefix: &str, in_fn: bool, name: &str) -> String {
    if prefix.is_empty() {
        name.to_owned()
    } else if in_fn {
        format!("{prefix}.<locals>.{name}")
    } else {
        format!("{prefix}.{name}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_unified_zero_diff_hunks_and_filters_non_python_and_deletions() {
        let diff = "\
diff --git a/README.md b/README.md
--- a/README.md
+++ b/README.md
@@ -1 +1 @@
-old
+new
diff --git a/pkg/app.py b/pkg/app.py
--- a/pkg/app.py
+++ b/pkg/app.py
@@ -10,0 +11,3 @@ def foo():
+a = 1
+b = 2
+c = 3
@@ -20 +23 @@ def bar():
-old
+new
@@ -30,2 +32,0 @@ def baz():
-gone1
-gone2
diff --git a/pkg/deleted.py b/pkg/deleted.py
--- a/pkg/deleted.py
+++ /dev/null
@@ -1,2 +0,0 @@
-x = 1
-y = 2
";
        let parsed = parse_unified_zero_diff(diff);
        assert_eq!(parsed.len(), 1);
        let app = LineSet::Ranges(parsed.get(Path::new("pkg/app.py")).unwrap().clone());
        assert_eq!(app, LineSet::Ranges(vec![(11, 13), (23, 23)]));
        assert!(app.overlaps(10, 11));
        assert!(app.overlaps(13, 15));
        assert!(!app.overlaps(14, 22));
        assert!(app.overlaps(23, 23));
        assert!(LineSet::All.overlaps(1, 1));
        let info = FileDiffInfo {
            lines: app,
            line_index: None,
            touched_functions: FxHashSet::default(),
        };
        assert!(info.span_overlaps(12, Span { start: 0, end: 0 }));
        assert!(!info.span_overlaps(15, Span { start: 0, end: 0 }));
    }

    #[test]
    fn collects_touched_functions_across_compound_statements_and_nesting() {
        let source = "\
def untouched():
    return 1

class Service:
    def method(self):
        if True:
            def nested():
                return 2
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
        match x:
            case 1:
                def in_match():
                    return 3
";
        let index = LineIndex::from_source(source);
        // Line 8 is inside `Service.method.<locals>.nested`, line 24 inside `in_match`.
        let lines = LineSet::Ranges(vec![(8, 8), (24, 24)]);
        let touched = touched_functions_in(source, &index, &lines);
        assert!(!touched.contains("untouched"));
        assert!(touched.contains("Service.method"));
        assert!(touched.contains("Service.method.<locals>.nested"));
        assert!(touched.contains("Service.method.<locals>.in_match"));
        assert!(touched_functions_in("def broken(:", &index, &lines).is_empty());
    }

    #[test]
    fn apply_inline_policy_enables_deny_all_unless_explicitly_allowed_or_configured() {
        let mut unset = LintConfig::default();
        apply_inline_policy(&mut unset);
        assert!(matches!(
            unset.inline_suppressions,
            Some(InlineSuppressions::Table(ref t)) if t.denied() == heki_env::ToolSet::ALL
        ));

        let mut report = LintConfig {
            inline_suppressions: Some(InlineSuppressions::Word(InlineSuppressionWord::Report)),
            ..LintConfig::default()
        };
        apply_inline_policy(&mut report);
        assert!(matches!(
            report.inline_suppressions,
            Some(InlineSuppressions::Table(ref t)) if t.denied() == heki_env::ToolSet::ALL
        ));

        let mut allow = LintConfig {
            inline_suppressions: Some(InlineSuppressions::Word(InlineSuppressionWord::Allow)),
            ..LintConfig::default()
        };
        apply_inline_policy(&mut allow);
        assert_eq!(
            allow.inline_suppressions,
            Some(InlineSuppressions::Word(InlineSuppressionWord::Allow))
        );

        let custom_table = InlineSuppressionTable {
            deny: Some(DeniedTools::Names(vec![heki_env::SuppressionTools::Heki])),
            ..InlineSuppressionTable::default()
        };
        let mut custom = LintConfig {
            inline_suppressions: Some(InlineSuppressions::Table(custom_table.clone())),
            ..LintConfig::default()
        };
        apply_inline_policy(&mut custom);
        assert_eq!(
            custom.inline_suppressions,
            Some(InlineSuppressions::Table(custom_table))
        );
    }
}
