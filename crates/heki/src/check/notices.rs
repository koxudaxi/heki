//! The notices of a run besides its reports: what the configuration and the baseline hold that a
//! setting judges, and what the run leaves unchecked.

use super::{Analyzed, Touched, log_line, output_base, shown_dir, shown_path_from};
use crate::{OutputFormat, failure};
use anyhow::Result;
use heki_diagnostics::{NoticeKind, RunNotice};
use heki_env::{EntryPlace, HekiConfig, Problem, Severity, UnmatchedEntries};
use heki_rules::allowance_uses::Unchecked;
use heki_rules::project::{
    Facts, IgnoredBy, IgnoredImport, LeftOutImport, Project, ProjectEnv, ProjectSources, canonical,
    ignored_imports, loaded_left_out, paths_leave_out, rel_posix, shared_names_message,
};
use heki_rules::{RuleSelection, UnjudgedImporters, contracts_off, recommend};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// The notices of a run besides its file errors: the configuration and baseline entries its
/// settings judge, and a refused baseline update. Each is written to stderr as it is found, in
/// every format; GitHub and SARIF output carry them too, and an `error` among them fails the run.
pub(crate) struct Notices {
    pub(super) format: OutputFormat,
    /// The directory the notices' paths are relative to ([`output_base`]).
    base: PathBuf,
    pub(crate) found: Vec<RunNotice>,
}

impl Notices {
    pub(crate) fn new(format: OutputFormat) -> Self {
        Self {
            format,
            base: output_base(format),
            found: Vec::new(),
        }
    }

    /// A notice of an entry `setting` judges, at the entry's `place` (relative to `root`).
    fn entry(
        &mut self,
        setting: &'static str,
        level: Severity,
        place: Option<(&Path, &str, u32)>,
        message: String,
    ) {
        self.at(NoticeKind::Configuration(setting), level, place, message);
    }

    /// A notice at `place` in the configuration (relative to `root`).
    fn at(
        &mut self,
        kind: NoticeKind,
        level: Severity,
        place: Option<(&Path, &str, u32)>,
        message: String,
    ) {
        let notice = RunNotice {
            kind,
            level,
            path: place.map(|(root, file, _)| shown_path_from(&root.join(file), &self.base)),
            position: place.map(|(_, _, line)| (line, 1)),
            message,
        };
        log_line(self.format, &notice.line());
        self.found.push(notice);
    }

    /// A notice of a baseline entry `setting` judges, in the baseline file at `path`.
    pub(super) fn baseline_entry(&mut self, setting: &'static str, path: &Path, message: String) {
        let notice = RunNotice {
            kind: NoticeKind::Configuration(setting),
            level: Severity::Error,
            path: Some(shown_path_from(path, &self.base)),
            position: None,
            message,
        };
        log_line(self.format, &notice.line());
        self.found.push(notice);
    }

    /// The notices of what the run does not check. A line of the log that `said` holds, from an
    /// earlier result of the same settings, is not written again unless it fails the run. A run
    /// that `only_warns` (a preview, a baseline update) fails for none of them.
    pub(crate) fn not_checked(
        &mut self,
        root: &Path,
        found: Vec<NotChecked>,
        only_warns: bool,
        said: &mut BTreeSet<String>,
    ) {
        for item in found {
            let level = (item.level).map(|level| match only_warns {
                true => Severity::Warning,
                false => level,
            });
            let fails = level == Some(Severity::Error);
            let word = level.map_or("note", Severity::word);
            let line = format!("{word}: {}", item.message);
            if said.insert(line.clone()) || fails {
                log_line(self.format, &line);
            }
            let Some(level) = level else {
                continue;
            };
            let place = item.place.as_ref();
            self.found.push(RunNotice {
                // A notice that fails the run names the setting that makes it fail.
                kind: if fails { UNCHECKED } else { item.kind },
                level,
                path: place.map(|(file, _)| shown_path_from(&root.join(file), &self.base)),
                position: place.map(|(_, line)| (*line, 1)),
                message: item.message,
            });
        }
    }

    /// Whether one of them fails the run.
    pub(crate) fn fail(&self) -> bool {
        self.found.iter().any(RunNotice::fails)
    }
}

/// A `--update-baseline` the run refused: it fails whatever the reports' severity.
pub(super) fn refuse_update(
    fmt: OutputFormat,
    notices: &mut Notices,
    baseline: &Path,
    refused: &Problem,
) {
    failure::print(fmt, refused);
    notices.found.push(RunNotice {
        kind: NoticeKind::BaselineUpdate,
        level: Severity::Error,
        path: Some(shown_path_from(baseline, &notices.base)),
        position: None,
        message: refused.message.clone(),
    });
}

/// The contract entries that match nothing in the analyzed files, and the groups and defaults
/// tables no contract uses, as `lint.unmatched-contract-entries` says, each at the place it is
/// written ([`heki_rules::unmatched_severity`]).
pub(super) fn report_unmatched_entries(analyzed: &Analyzed, notices: &mut Notices) {
    let env = &analyzed.project.env;
    let configured = env.cfg.lint.unmatched_contract_entries;
    if configured == Some(UnmatchedEntries::Ignore) {
        return;
    }
    let root = env.root.as_path();
    const SETTING: &str = "unmatched-contract-entries";
    // A table no contract uses is unused whatever the paths are.
    for (file, line, message) in heki_rules::unused_tables(&env.cfg.sources) {
        let severity = heki_rules::unmatched_severity(&env.cfg, false);
        notices.entry(SETTING, severity, Some((root, file, line)), message);
    }
    for entry in analyzed.found.unmatched_entries.iter().flatten() {
        let at = entry.entry_at.iter().chain(&entry.contracts_at).next();
        let place = at.map(|at| (root, at.file.as_str(), at.line));
        let severity = heki_rules::unmatched_severity(&env.cfg, entry.fails_by_default());
        notices.entry(SETTING, severity, place, entry.message());
    }
}

impl Analyzed {
    /// What the run does not check of the declared contracts ([`not_checked`]). A `scoped`
    /// `--touched` run counts only the importers it reports on.
    pub(super) fn not_checked(&self, scoped: bool) -> Result<Vec<NotChecked>> {
        let (project, found) = (&self.project, &self.found);
        let only = Touched::selecting(self.touched.as_ref()).filter(|_| scoped);
        let unjudged = UnjudgedImporters::messages_for_project(
            &found.unjudged_importers,
            project,
            only.map(|touched| &touched.files),
        );
        let read = (project.files.iter()).map(|f| (&*f.path, &*f.module_name, true));
        let unread = (project.unread.iter()).map(|f| (&*f.path, &*f.module_name, false));
        // Code the paths leave out may hold what a contract checks.
        let nothing = (found.checking_nothing.iter()).filter(|_| self.whole_project);
        not_checked(
            &project.env,
            &self.selection,
            read.chain(unread),
            &found.imports,
            (nothing, unjudged),
        )
    }
}

/// Something a run does not check of the contracts the configuration declares.
pub(crate) struct NotChecked {
    kind: NoticeKind,
    /// `None`: a note, which only the log has.
    level: Option<Severity>,
    /// The file (relative to the root) and the line it is about.
    place: Option<(String, u32)>,
    message: String,
}

/// What a run of the rules `selection` over `files`, each with its module and whether heki could
/// read it, may judge wrong as files of several source roots have one name
/// ([`shared_names_message`]), and what it does not check of the
/// contracts `env` declares, as `lint.unchecked-contracts` says: the contracts `ignore` turns off
/// ([`contracts_off`]), those that judged `nothing` of what they passed over, the importers that
/// the walks of a contract left (`unjudged`, each where its contract is written), and the files of
/// the modules `imports` that `exclude` or an ignore file leaves out ([`ignored_imports`]). Every
/// command that checks contracts shows this list ([`Notices::not_checked`]).
pub(crate) fn not_checked<'f, C>(
    env: &ProjectEnv<C>,
    selection: &RuleSelection,
    files: impl IntoIterator<Item = (&'f Path, &'f str, bool)>,
    imports: &[Vec<String>],
    (nothing, unjudged): (
        impl IntoIterator<Item = &'f Unchecked>,
        Vec<(Option<&EntryPlace>, String)>,
    ),
) -> Result<Vec<NotChecked>> {
    let files = Vec::from_iter(files);
    let all = Vec::from_iter(files.iter().map(|&(path, module, _)| (path, module)));
    let shared = shared_names_message(env, &all, shown_dir).map(|message| NotChecked {
        kind: NoticeKind::Execution,
        level: Some(Severity::Warning),
        place: None,
        message,
    });
    let mut found = Vec::from_iter(shared);
    let configured = match env.cfg.lint.unchecked_contracts {
        None => None,
        Some(UnmatchedEntries::Warning) => Some(Severity::Warning),
        Some(UnmatchedEntries::Error) => Some(Severity::Error),
        Some(UnmatchedEntries::Ignore) => return Ok(found),
    };
    if !env.cfg.declares_contracts() {
        return Ok(found);
    }
    let written = |kind, at: Option<&EntryPlace>, message| NotChecked {
        kind,
        level: configured.or(Some(Severity::Warning)),
        place: at.map(|at| (at.file.clone(), at.line)),
        message,
    };
    let off = contracts_off(&env.cfg, selection).into_iter();
    found.extend(off.map(|off| written(UNCHECKED, off.at.map(|at| &at.place), off.message)));
    let nothing = nothing.into_iter();
    found.extend(nothing.map(|(at, message)| written(UNCHECKED, at.as_ref(), message.clone())));
    let unjudged = unjudged.into_iter();
    found.extend(unjudged.map(|(at, message)| written(NoticeKind::Execution, at, message)));
    let read = (files.iter()).filter_map(|&(path, module, read)| read.then_some((path, module)));
    let (ignored, complete) = ignored_imports(env, read, imports)?;
    found.extend(
        ignored_imports_message(&ignored, complete).map(|message| NotChecked {
            kind: UNCHECKED,
            // Most of them are generated.
            level: configured,
            place: ignored.first().map(|file| (file.rel.clone(), 1)),
            message,
        }),
    );
    Ok(found)
}

const UNCHECKED: NoticeKind = NoticeKind::Configuration("unchecked-contracts");

/// The contracts `ignore` turns off ([`contracts_off`]), as warnings of a command that checks
/// none (`heki inspect`).
pub(crate) fn warn_contracts_off(
    cfg: &HekiConfig,
    selection: &RuleSelection,
    format: OutputFormat,
) {
    if cfg.lint.unchecked_contracts != Some(UnmatchedEntries::Ignore) {
        let off = contracts_off(cfg, selection).into_iter();
        super::warn_each(format, off.map(|off| off.message).collect());
    }
}

/// What a run says about the files `ignored`, `complete` when it looked up every import; `None`
/// when there is nothing to say.
fn ignored_imports_message(ignored: &[IgnoredImport], complete: bool) -> Option<String> {
    let stopped = "the imports of the analyzed files name more modules than heki looks up, so files left out may be missing here";
    if ignored.is_empty() {
        return (!complete).then(|| stopped.to_owned());
    }
    let shown = ignored.iter().take(recommend::MAX_EXAMPLES).map(|file| {
        let by = match file.by {
            IgnoredBy::Exclude => "`exclude`",
            IgnoredBy::IgnoreFile(_) => "an ignore file",
        };
        format!("`{}` ({}, by {by})", file.module, file.rel)
    });
    let mut shown: Vec<String> = shown.collect();
    if ignored.len() > recommend::MAX_EXAMPLES {
        shown.push("...".to_owned());
    }
    let mut ways = Vec::new();
    let named = ignored.iter().find_map(|file| match &file.by {
        IgnoredBy::IgnoreFile(path) => Some(path),
        IgnoredBy::Exclude => None,
    });
    if let Some(path) = named {
        ways.push(format!("add `!{path}` to `.hekiignore`"));
    }
    if ignored.iter().any(|file| file.by == IgnoredBy::Exclude) {
        ways.push(
            "change `exclude` or `extend-exclude` (Ruff's count where heki sets no `exclude`)"
                .to_owned(),
        );
    }
    let mut message = format!(
        "the analyzed files import {} project file(s) that are left out, so no contract is checked in them: {}; {} to check one, or leave it if no contract is about it",
        ignored.len(),
        shown.join(", "),
        ways.join(", or ")
    );
    if !complete {
        message = format!("{message}; {stopped}");
    }
    Some(message)
}

/// The allowance entries that allowed no access (`unused-allowances`), in a run over the whole
/// project only: a file the paths leave out may hold the access an entry allows, or change what
/// the analyzed code reaches. Another run says in a note that it judged none.
pub(super) fn report_unused_allowances(analyzed: &Analyzed, notices: &mut Notices) -> Result<()> {
    let Some(unused) = &analyzed.found.unused_allowances else {
        return Ok(());
    };
    let project = &analyzed.project;
    let max = recommend::MAX_CENSUS_ENTRIES;
    let (left_out, complete) = paths_leave_out(project, recommend::MAX_EXAMPLES + 1, max)?;
    if !left_out.is_empty() || !complete {
        note_allowances_unjudged(project, &left_out, notices.format);
        return Ok(());
    }
    let root = analyzed.project.env.root.as_path();
    for entry in unused {
        let severity = if entry.error {
            Severity::Error
        } else {
            Severity::Warning
        };
        let at = entry.entry_at.as_ref().or(entry.contract_at.as_ref());
        let place = at.map(|at| (root, at.file.as_str(), at.line));
        notices.entry("unused-allowances", severity, place, entry.message());
    }
    Ok(())
}

/// Note that the run judged no allowance: it leaves out the files `left_out` names (the first
/// [`recommend::MAX_EXAMPLES`], and one more when there are more), or its count of the files
/// stopped before it could tell.
fn note_allowances_unjudged<T, C>(
    project: &Project<T, C>,
    left_out: &[PathBuf],
    format: OutputFormat,
) {
    let root = &project.env.root;
    let why = if left_out.is_empty() {
        "the count of the files below the root stopped before its end, so the run cannot tell whether PATHS leave a file out".to_owned()
    } else {
        let mut shown: Vec<String> = (left_out.iter())
            .take(recommend::MAX_EXAMPLES)
            .map(|path| format!("`{}`", rel_posix(path, root)))
            .collect();
        if left_out.len() > recommend::MAX_EXAMPLES {
            shown.push("...".to_owned());
        }
        format!("PATHS leave out project files ({})", shown.join(", "))
    };
    log!(
        format,
        "note: `unused-allowances` judged no entry: {why}, and code there may use an entry. Check the project root `{}`, or exclude the files no contract is about (`extend-exclude`)",
        shown_root(root)
    );
}

/// Whether a run over `project` judges allowances: it analyzes every Python file of the project
/// ([`analyzes_whole_project`]). A run that does not says so in a note
/// ([`note_allowances_unjudged`]).
pub(crate) fn judges_allowances<T, C>(
    project: &Project<T, C>,
    format: OutputFormat,
) -> Result<bool> {
    let max = recommend::MAX_CENSUS_ENTRIES;
    let (left_out, complete) = paths_leave_out(project, recommend::MAX_EXAMPLES + 1, max)?;
    let whole = left_out.is_empty() && complete;
    if !whole {
        note_allowances_unjudged(project, &left_out, format);
    }
    Ok(whole)
}

/// Whether the run analyzes every Python file of the project: its paths leave none out, and
/// the census of the files saw every entry below the root (one that stops at its cap or at an
/// entry it cannot read may have missed a file the paths leave out).
pub(super) fn analyzes_whole_project<T, C>(project: &Project<T, C>) -> Result<bool> {
    let (left_out, complete) = paths_leave_out(project, 1, recommend::MAX_CENSUS_ENTRIES)?;
    Ok(left_out.is_empty() && complete)
}

/// The facts the index of a run holds. A run that leaves files out reads the import facts: the
/// modules the imports load may be among those files ([`note_imports_left_out`]).
pub(super) fn facts_of(whole_project: bool) -> Facts {
    if whole_project {
        Facts::Check
    } else {
        Facts::Imports
    }
}

/// Note the project modules the analyzed files import and the paths of the run leave out
/// ([`imports_left_out`]): reports that need their code are missing, and an exact report may
/// not hold for the project.
pub(super) fn note_imports_left_out(
    project: &ProjectSources<()>,
    imports: &[Vec<String>],
    format: OutputFormat,
) -> Result<()> {
    let (left_out, _) = loaded_left_out(project, recommend::MAX_CENSUS_ENTRIES, imports)?;
    if left_out.is_empty() {
        return Ok(());
    }
    let root = &project.env.root;
    log!(
        format,
        "note: the analyzed files import {} project module(s) that PATHS leave out: {}; reports that need their code are missing: check the project root `{}`, with `--touched` for the files to report on",
        left_out.len(),
        shown_modules(&left_out, root),
        shown_root(root)
    );
    Ok(())
}

/// The first [`recommend::MAX_EXAMPLES`] of `left_out`, each with its file.
pub(super) fn shown_modules(left_out: &[LeftOutImport], root: &Path) -> String {
    let mut modules: Vec<String> = left_out
        .iter()
        .take(recommend::MAX_EXAMPLES)
        .map(|m| format!("`{}` ({})", m.module, rel_posix(&m.path, root)))
        .collect();
    if left_out.len() > recommend::MAX_EXAMPLES {
        modules.push("...".to_owned());
    }
    modules.join(", ")
}

/// [`shown_dir`] of the project root, written `..` for each level the working directory is
/// below it.
pub(super) fn shown_root(root: &Path) -> String {
    let cwd = std::env::current_dir()
        .ok()
        .and_then(|d| canonical(&d).ok());
    let depth = cwd
        .as_deref()
        .and_then(|cwd| cwd.strip_prefix(root).ok())
        .map(|below| below.components().count());
    match depth {
        Some(depth) if depth > 0 => vec![".."; depth].join("/"),
        _ => shown_dir(root),
    }
}
