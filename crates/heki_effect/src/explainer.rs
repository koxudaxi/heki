//! Lazy, memoized must-fact gap explanations for heuristic reports (`MustExplainer`).

use crate::callgraph::{HopGap, MustGap, site_must_steps};
use crate::{CallHop, CallSite, CallTarget, DeclKeys, FileSummary, FuncKey, ProjectIndex};
use heki_ast::Span;
use heki_ir::walk::SharedMemo;
use heki_kb::ExecEffectKind;
use rustc_hash::{FxHashMap, FxHashSet};
use std::iter::once;
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

type FileSites = FxHashMap<(FuncKey, Span), Vec<usize>>;
/// Whether a call is made on some returns only, and its gaps.
type HopStep = (bool, Arc<[MustGap]>);

/// Why must-facts do not hold for heuristic reports: each file's call sites, the gaps of each
/// call, and the steps of each rest of a chain below a report's own call are found once and
/// shared across the reports of every check.
pub struct MustExplainer<'i> {
    index: &'i ProjectIndex,
    sites: Mutex<FxHashMap<PathBuf, Arc<FileSites>>>,
    gaps: SharedMemo<(usize, ExecEffectKind), Arc<[MustGap]>, DeclKeys>,
    steps: SharedMemo<(Vec<CallHop>, ExecEffectKind), Arc<[HopStep]>, DeclKeys>,
}

fn lock_unpoisoned<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl<'i> MustExplainer<'i> {
    pub fn new(index: &'i ProjectIndex) -> Self {
        Self {
            index,
            sites: Mutex::default(),
            gaps: SharedMemo::new(),
            steps: SharedMemo::new(),
        }
    }

    fn file_sites(&self, path: &Path, file: &FileSummary) -> Arc<FileSites> {
        if let Some(kept) = lock_unpoisoned(&self.sites).get(path).cloned() {
            return kept;
        }
        let mut by_key: FileSites = FxHashMap::default();
        for (i, s) in file.call_sites.iter().enumerate() {
            by_key
                .entry((s.caller.clone(), s.span))
                .or_default()
                .push(i);
        }
        let built = Arc::new(by_key);
        Arc::clone(
            lock_unpoisoned(&self.sites)
                .entry(path.to_path_buf())
                .or_insert(built),
        )
    }

    /// The call site a chain's hop stands for: the call of its callee its caller makes there.
    pub fn site_of(&self, hop: &CallHop) -> Option<&'i CallSite> {
        let file = self.index.code_of(&hop.path, &hop.caller)?;
        let table = self.file_sites(&hop.path, file);
        let calls = |site: &&CallSite| match &site.target {
            CallTarget::Layer2 { symbol, .. } => *symbol == hop.callee,
            CallTarget::Project(callees) => callees.iter().any(|bc| bc.callee.fqn() == hop.callee),
        };
        table
            .get(&(hop.caller.clone(), hop.span))?
            .iter()
            .filter_map(|&i| file.call_sites.get(i))
            .find(calls)
    }

    /// The gaps of [`site_must_steps`] at `site` for `e`, each told once.
    fn site_gaps(&self, path: &Path, site: &CallSite, e: ExecEffectKind) -> Arc<[MustGap]> {
        let key = (std::ptr::from_ref(site) as usize, e);
        self.gaps.ask(self.index, key, || {
            let mut gaps = Vec::new();
            site_must_steps(self.index, path, site, e, &mut |gap| {
                gaps.push(gap);
                ControlFlow::Continue(())
            });
            gaps.into()
        })
    }

    /// The step at each of `hops`, those of a chain past its first, up to the first in a caller
    /// that makes `e` on every return whichever way it takes, or whose call the index has not.
    fn steps_of(&self, hops: &[CallHop], e: ExecEffectKind) -> Arc<[HopStep]> {
        self.steps.ask(self.index, (hops.to_vec(), e), || {
            let step = |hop: &CallHop| {
                let caller = self.index.summary(&hop.caller);
                let must = caller.and_then(|c| c.must_exec.as_deref()?.chain(e));
                let site = must.is_none().then(|| self.site_of(hop)).flatten()?;
                let gaps = self.site_gaps(&hop.path, site, e);
                Some((!site.made_on_every_return(e), gaps))
            };
            hops.iter().map_while(step).collect()
        })
    }

    /// Gaps along `chain` explaining why `site` in `path` has not established `e` on every return.
    pub fn gaps_along(
        &self,
        path: &Path,
        site: &CallSite,
        e: ExecEffectKind,
        chain: &[CallHop],
    ) -> Vec<HopGap> {
        let Some((_, below)) = chain.split_first() else {
            return Vec::new();
        };
        let mut out: Vec<HopGap> = Vec::new();
        let mut entered_gaps: Vec<(usize, usize)> = Vec::new();
        let own = (false, self.site_gaps(path, site, e));
        let below = self.steps_of(below, e);
        for (hop, (not_on_every_return, gaps)) in once(&own).chain(&*below).enumerate() {
            if *not_on_every_return {
                out.push(HopGap {
                    hop,
                    gap: MustGap::NotOnEveryReturn,
                });
            }
            let entered = chain.get(hop + 1).map(|h| &h.caller);
            for gap in gaps.iter() {
                if matches!(gap, MustGap::WithoutTheFact(k) if Some(k) == entered) {
                    entered_gaps.push((hop, out.len()));
                }
                out.push(HopGap {
                    hop,
                    gap: gap.clone(),
                });
            }
        }
        let deepest = out.last().map_or(0, |g| g.hop);
        let replaced: FxHashSet<usize> = entered_gaps
            .into_iter()
            .filter(|&(hop, _)| deepest > hop)
            .map(|(_, i)| i)
            .collect();
        let unlocked_at = (out.iter())
            .filter(|g| g.gap == MustGap::UnlockedLibraryType)
            .map(|g| g.hop)
            .max();
        out.into_iter()
            .enumerate()
            .filter(|(i, g)| {
                !replaced.contains(i)
                    && (g.gap != MustGap::UnlockedLibraryType || Some(g.hop) == unlocked_at)
            })
            .map(|(_, g)| g)
            .collect()
    }
}
