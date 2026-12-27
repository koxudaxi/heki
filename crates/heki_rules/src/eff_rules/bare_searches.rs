//! The searches past the callees the allowances of an effect boundary refuse, by the contract with
//! its allowing keys empty (`unused-allowances`). They share a budget per boundary over the files
//! of a run, and past it every entry refusing a callee counts as used, so the checks of single
//! files that make up a run leave them to it: it makes them once, in the order of its files.

use super::{Boundary, Refused, boundaries};
use crate::allowance_uses::Judging;
use crate::sites::SharedSites;
use crate::{CheckContext, ProjectShared, RuleConfigError};
use heki_effect::ProjectIndex;
use heki_ir::walk::Budget;
use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};
use std::cell::LazyCell;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock, PoisonError};

/// Whose searches share a budget over the files of a run, by the place of their contract.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Searching {
    /// Those past the allowances of an effect boundary.
    EffectBoundary(usize),
    /// Those from the importers that the `exclude` of an import contract exempts.
    ExemptImporters(usize),
}

/// What the searches of a run took of their budgets: `None` where one ran out. The marks a run
/// keeps hold for a later one only while a run from nothing would make every search as well
/// ([`Self::fit`]).
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchSteps(BTreeMap<Searching, Option<usize>>);

impl SearchSteps {
    pub(crate) fn count(&mut self, whose: Searching, steps: Option<usize>) {
        let taken = self.0.entry(whose).or_insert(Some(0));
        *taken = (taken.zip(steps)).map(|(taken, steps)| taken.saturating_add(steps));
    }

    /// Count the steps of `later` searches too.
    pub fn add(&mut self, later: &Self) {
        (later.0.iter()).for_each(|(&whose, &steps)| self.count(whose, steps));
    }

    pub fn ran_out(&self) -> bool {
        self.0.values().any(Option::is_none)
    }

    /// Whether a run over `index`, whose judgments are `shared`, makes all these searches within
    /// its budgets. A search takes the same steps whatever was searched before it, and a run
    /// searches from a node once, however many files ask: the sum is the most it takes.
    pub fn fit(&self, index: &ProjectIndex, shared: &ProjectShared) -> bool {
        let calls = LazyCell::new(|| search_budget(project_call_edges(index)));
        let imports = shared.imports.exempt_budget();
        self.0.iter().all(|(whose, steps)| {
            steps.is_some_and(|steps| match whose {
                Searching::EffectBoundary(_) => calls.fits(steps),
                Searching::ExemptImporters(_) => imports.as_ref().is_none_or(|b| b.fits(steps)),
            })
        })
    }
}

/// Count what the searches with the budgets of `boundaries` took among the steps of the run.
pub(super) fn count_steps(cx: &CheckContext<'_>, boundaries: &[Boundary]) {
    for (place, boundary) in boundaries.iter().enumerate() {
        let budget = (boundary.bare.as_deref()).and_then(|bare| bare.search_budget.as_ref());
        if let Some(budget) = budget {
            count_budget(cx, Searching::EffectBoundary(place), budget);
        }
    }
}

/// Count what the searches with `budget` took among the steps of the run.
pub(crate) fn count_budget(cx: &CheckContext<'_>, whose: Searching, budget: &Budget) {
    let taken = budget.taken();
    if let Some(uses) = cx.allowance_uses.filter(|_| taken > 0) {
        uses.count_searches(whose, (!budget.spent()).then_some(taken));
    }
}

/// The budget the searches of one boundary share, in proportion to the project's `call_edges`.
pub(super) fn search_budget(call_edges: usize) -> Budget {
    Budget::of_graph("effect_boundaries_unused_allowances", call_edges)
}

/// The project's resolved call edges.
pub(super) fn project_call_edges(index: &ProjectIndex) -> usize {
    let sites = index.files().values().flat_map(|file| &file.call_sites);
    sites.map(|site| site.project_callees().len()).sum()
}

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
    count_steps(cx, &boundaries);
    Ok(judged)
}
