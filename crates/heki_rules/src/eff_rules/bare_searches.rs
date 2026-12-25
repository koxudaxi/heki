//! The searches past the callees the allowances of an effect boundary refuse, by the contract with
//! its allowing keys empty (`unused-allowances`). They share a budget per boundary over the files
//! of a run, and past it every entry refusing a callee counts as used, so the checks of single
//! files that make up a run leave them to it: it makes them once, in the order of its files.

use super::{Boundary, Refused, boundaries};
use crate::allowance_uses::Judging;
use crate::sites::SharedSites;
use crate::{CheckContext, RuleConfigError};
use rustc_hash::FxHashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock, PoisonError};

/// A judgment of a bare contract ([`Boundary::judge_refused`]) of the boundary at `place`.
pub(super) struct Later {
    pub(super) place: usize,
    pub(super) refused: Vec<Refused>,
}

/// What the checks of a run's files leave of these searches, by file.
#[derive(Default)]
pub(crate) struct LeftSearches(Mutex<FxHashMap<PathBuf, Vec<Later>>>);

/// The searches of the file at `path`, whose scope functions reach the callees of `later`: made
/// now with the budgets of `boundaries`, or left to the run.
pub(super) fn judge_or_leave(
    cx: &CheckContext<'_>,
    (boundaries, sites): (&[Boundary], &SharedSites<'_>),
    path: &Path,
    mut later: Vec<Later>,
) {
    if let Some(LeftSearches(left)) = cx.left_to_run() {
        later.retain(|later| !later.refused.is_empty());
        if !later.is_empty() {
            let mut left = left.lock().unwrap_or_else(PoisonError::into_inner);
            left.insert(path.to_path_buf(), later);
        }
        return;
    }
    let _judging = Judging::file(path);
    for Later { place, refused } in later {
        boundaries[place].judge_refused(cx, sites, &refused);
    }
}

/// Make the searches the checks left, in the order of the units of `cx`: the files they are of.
pub(crate) fn judge_left(cx: &CheckContext<'_>) -> Result<Vec<PathBuf>, RuleConfigError> {
    let Some(LeftSearches(left)) = cx.left_to_run() else {
        return Ok(Vec::new());
    };
    let mut left = std::mem::take(&mut *left.lock().unwrap_or_else(PoisonError::into_inner));
    if left.is_empty() {
        return Ok(Vec::new());
    }
    let boundaries = boundaries(cx, &OnceLock::new())?;
    let sites = cx.searched_sites();
    let mut judged = Vec::new();
    for unit in cx.units {
        let Some((path, later)) = left.remove_entry(&unit.input.path) else {
            continue;
        };
        let _judging = Judging::file(&path);
        for Later { place, refused } in later {
            boundaries[place].judge_refused(cx, &sites, &refused);
        }
        judged.push(path);
    }
    Ok(judged)
}
