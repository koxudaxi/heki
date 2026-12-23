//! The comparison of a run's reports with its Ratchet baseline, for `heki check` and `--watch`
//! alike, where a recorded suppression comment follows its code.

use anyhow::Result;
use heki_diagnostics::{BaselineKey, Diagnostic, Move, RatchetBaseline, RatchetComparison, Tally};
use heki_env::{Docs, Problem};
use heki_rules::inline_policy::function_names;
use heki_rules::project::{INLINE_SUPPRESSION, ProjectEnv};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// Keep the reports of `diags`, every report of a run, that the Ratchet baseline `baseline` (read
/// from `bp`) lets the run show: those of the keys past their entries and those a baseline never
/// holds. In the project `follows` names, a recorded comment follows its
/// code ([`comments_that_followed`]). Returns the comparison, with the number of reports its entries
/// hold back.
pub(crate) fn compare_with_baseline<C>(
    bp: &Path,
    baseline: &RatchetBaseline,
    diags: &mut Vec<Diagnostic>,
    key_path: &dyn Fn(&Path) -> String,
    follows: Option<&ProjectEnv<C>>,
) -> Result<(RatchetComparison, usize)> {
    never_entries_refused(bp, baseline, diags, key_path)?;
    let found = diags.len();
    let current = baseline.counts_of(diags, key_path);
    let mut cmp = baseline.compare(&current);
    if let Some(env) = follows {
        let moves = comments_that_followed(baseline, &cmp, &current, env, &|_| true);
        let followed: BTreeSet<&BaselineKey> = moves.iter().map(|m| &m.key).collect();
        cmp.regressions.retain(|r| !followed.contains(&r.key));
    }
    baseline.keep_regressed(diags, key_path, &cmp.regressions);
    Ok((cmp, found - diags.len()))
}

/// The moves of the recorded suppression comments whose function was renamed or whose file was
/// moved: an entry whose code is gone, one that `gives` accepts, gives its sites to a key of the
/// same comment that has no entry. `current` are the counts `cmp` compared.
pub(crate) fn comments_that_followed<C>(
    baseline: &RatchetBaseline,
    cmp: &RatchetComparison,
    current: &BTreeMap<BaselineKey, Tally>,
    env: &ProjectEnv<C>,
    gives: &dyn Fn(&BaselineKey) -> bool,
) -> Vec<Move> {
    let is_comment = |key: &BaselineKey| key.rule_code == INLINE_SUPPRESSION;
    let is_new = |key: &BaselineKey| is_comment(key) && !baseline.counts.contains_key(key);
    if !cmp.regressions.iter().any(|r| is_new(&r.key)) {
        return Vec::new();
    }
    let mut left: BTreeMap<&str, Vec<&BaselineKey>> = BTreeMap::new();
    for key in (cmp.stale_entries.iter().map(|e| &e.key)).filter(|k| is_comment(k) && gives(k)) {
        left.entry(&key.path).or_default().push(key);
    }
    let gone: BTreeSet<&BaselineKey> = (left.into_iter())
        .flat_map(|(path, keys)| without_code(env, path, keys))
        .collect();
    baseline.moves(cmp, current, &|key| gone.contains(key), &is_new)
}

/// The `keys`, of entries of the file `path`, whose code is gone: all of them without the file,
/// else those whose function it no longer has. A file heki cannot read or parse may have them all.
fn without_code<'k, C>(
    env: &ProjectEnv<C>,
    path: &str,
    mut keys: Vec<&'k BaselineKey>,
) -> Vec<&'k BaselineKey> {
    let file = env.root.join(path);
    if !file.exists() {
        return keys;
    }
    let source = heki_ast::read_source(&file).ok();
    let names = source.and_then(|source| function_names(&source, env.runtime));
    keys.retain(|key| (names.as_ref()).is_some_and(|names| !names.contains(&key.qualname)));
    keys
}

/// A contract with `baseline = "never"` lists every allowed site itself: a baseline entry that
/// holds only its reports of `diags` is an error.
fn never_entries_refused(
    bp: &Path,
    baseline: &RatchetBaseline,
    diags: &[Diagnostic],
    key_path: &dyn Fn(&Path) -> String,
) -> Result<()> {
    let never = baseline.never_entries(diags, key_path);
    if never.is_empty() {
        return Ok(());
    }
    let entries: Vec<String> = never
        .iter()
        .map(|k| format!("baseline entry {k}"))
        .collect();
    Err(Problem::new(format!(
        "baseline `{}` holds only reports of contracts with `baseline = \"never\"`: {}",
        bp.display(),
        entries.join("; ")
    ))
    .help("remove the entries: such a contract allows a site in its own allowance lists, and a baseline never holds its reports")
    .docs(Docs::Baselines)
    .into())
}
