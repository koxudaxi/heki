//! Whether `heki baseline upgrade` may rewrite a baseline.

use super::{Unparsed, selection, shown_text};
use anyhow::Result;
use heki_diagnostics::{BaselineKey, RatchetBaseline, Release};
use heki_env::{Docs, Problem, settings_files};
use heki_rules::project::{Project, RulesRun};
use heki_rules::{SNAPSHOT_FILE, SNAPSHOT_RULES, Selectors, SummarySnapshot, recommend};
use std::collections::BTreeSet;
use std::path::Path;

/// The refusal of an upgrade that would stamp this release on entries it does not judge: the
/// first [`recommend::MAX_EXAMPLES`] of `entries` are named, and `cause` says what leaves them
/// out.
fn leaves_out(path: &Path, entries: &[&BaselineKey], cause: &str, help: &str) -> Problem {
    let mut named: Vec<String> = (entries.iter().take(recommend::MAX_EXAMPLES))
        .map(|key| key.to_string())
        .collect();
    if entries.len() > recommend::MAX_EXAMPLES {
        named.push("...".to_owned());
    }
    Problem::new(format!(
        "baseline `{}` has {} entry(ies) {cause}: {}",
        shown_text(path),
        entries.len(),
        named.join("; ")
    ))
    .help(help)
    .docs(Docs::Baselines)
}

/// The entries of `baseline` that a command line which narrows the rules keeps this run from
/// judging: the configuration alone (no `--select`, `--ignore`, `--no-heuristic` or
/// `--snapshot`) runs their rule on all their files, and `run` does not. The upgrade would remove
/// them as matching no report. An entry the configuration itself turns off (`select`,
/// `per-file-ignores`, `lint.heuristic`) and one of a rule heki does not have are judged by no
/// run: they go as before.
fn narrowed_out<'b, T, C>(
    baseline: &'b RatchetBaseline,
    project: &Project<T, C>,
    run: RulesRun<'_>,
) -> Result<Vec<&'b BaselineKey>> {
    let configured = selection(&Selectors::default(), project)?;
    let path = project.env.root.join(SNAPSHOT_FILE);
    let scope = project.scope();
    let judged = |key: &BaselineKey| run.runs_entry_rule(key, &scope.entry_files(key).0);
    // The snapshot of the project says something only on an entry this run leaves unjudged.
    let compares = (baseline.counts.keys()).any(|key| {
        let is_snapshot_rule = SNAPSHOT_RULES.iter().any(|code| key.rule_code == *code);
        is_snapshot_rule && configured.is_enabled(&key.rule_code) && !judged(key)
    });
    let saved = (compares && settings_files::is_file(&path))
        .then(|| SummarySnapshot::load(&path))
        .transpose()?;
    let configured = RulesRun {
        selection: &configured,
        snapshot: saved.as_ref(),
        lint: run.lint,
    };
    Ok((baseline.counts.keys())
        .filter(|key| !judged(key) && configured.runs_entry_rule(key, &scope.entry_files(key).0))
        .collect())
}

/// Whether `heki baseline upgrade` may rewrite `baseline`, recorded at `path`, from the run
/// `run` over `project`: an older heki wrote it, or it does not say, the paths of the run cover
/// every entry ([`Project::covers_entry`]), the run runs the rule of every entry that the
/// configuration runs ([`narrowed_out`]), and no entry waits for a file that does not parse
/// (`unparsed`). The upgraded file names this heki as the writer of every entry, so it holds no
/// entry the run did not see. A project that checks part of its tree upgrades its baseline over
/// that part.
pub(super) fn upgradable<T, C>(
    path: &Path,
    baseline: &RatchetBaseline,
    project: &Project<T, C>,
    unparsed: &Unparsed,
    run: RulesRun<'_>,
) -> Result<()> {
    if let Some(writer) = baseline.written_by.filter(|_| !baseline.upgradable()) {
        return Err(Problem::new(format!(
            "baseline `{}` was written by heki {writer}, and this is heki {}: there is nothing to upgrade",
            shown_text(path),
            Release::RUNNING
        ))
        .help("run `heki baseline upgrade` once right after upgrading heki, before the baseline is written again. After that, `heki check --update-baseline --accept-moves` records sites that moved, and `--record-contract <name>` the findings of a new contract")
        .docs(Docs::Baselines)
        .into());
    }
    let covered = project.scope().covers_entry();
    let left_out: Vec<&BaselineKey> = (baseline.counts.keys()).filter(|k| !covered(k)).collect();
    if !left_out.is_empty() {
        return Err(leaves_out(
            path,
            &left_out,
            "the paths of this run leave out",
            "`heki baseline upgrade` rewrites every entry: give it the paths the baseline was recorded over, or none for the whole project",
        )
        .into());
    }
    let narrowed = narrowed_out(baseline, project, run)?;
    if !narrowed.is_empty() {
        return Err(leaves_out(
            path,
            &narrowed,
            "of rules this run leaves out",
            "`heki baseline upgrade` rewrites every entry: run it with the rules the configuration runs, without a `--select`, `--ignore` or `--no-heuristic` that leaves out the rule of an entry, or a `--snapshot` without what the rule compares with",
        )
        .into());
    }
    let waiting: BTreeSet<&str> = (baseline.counts.keys())
        .flat_map(|key| unparsed.files_of(key))
        .collect();
    if !waiting.is_empty() {
        let files: Vec<String> = waiting.iter().map(|f| format!("`{f}`")).collect();
        return Err(Problem::new(format!(
            "baseline `{}` has entries in {} file(s) that do not parse or decode: {}",
            shown_text(path),
            waiting.len(),
            files.join(", ")
        ))
        .help("`heki baseline upgrade` upgrades the entries of the files it analyzes: repair these files, which `heki check` reports as `invalid-syntax`, and run it again")
        .docs(Docs::Baselines)
        .into());
    }
    Ok(())
}
