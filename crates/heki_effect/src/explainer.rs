//! Lazy, memoized must-fact gap explanations for heuristic reports (`MustExplainer`).

use crate::callgraph::{HopGap, MustGap, site_must_steps};
use crate::{CallHop, CallSite, CallTarget, FileSummary, FuncKey, ProjectIndex};
use heki_ast::Span;
use heki_kb::ExecEffectKind;
use rustc_hash::{FxHashMap, FxHashSet};
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

type FileSites = FxHashMap<(FuncKey, Span), Vec<usize>>;
type SiteGaps = FxHashMap<(usize, ExecEffectKind), Arc<[MustGap]>>;
type HopKey = (PathBuf, FuncKey, Span, String, ExecEffectKind);
type HopStep = Option<(bool, Arc<[MustGap]>)>;

/// Why must-facts do not hold for heuristic reports: each file's call sites, each unique hop's
/// gaps, and each entered caller's must-status are queried from `ProjectIndex` at most once and
/// shared across every report whose chain passes them.
pub struct MustExplainer<'i> {
    index: &'i ProjectIndex,
    sites: Mutex<FxHashMap<PathBuf, Arc<FileSites>>>,
    gaps: Mutex<SiteGaps>,
    hop_steps: Mutex<FxHashMap<HopKey, HopStep>>,
    has_must: Mutex<FxHashMap<(FuncKey, ExecEffectKind), bool>>,
}

fn lock_unpoisoned<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl<'i> MustExplainer<'i> {
    pub fn new(index: &'i ProjectIndex) -> Self {
        Self {
            index,
            sites: Mutex::default(),
            gaps: Mutex::default(),
            hop_steps: Mutex::default(),
            has_must: Mutex::default(),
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
        let file = self.index.files.get(&hop.path)?;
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
        if let Some(kept) = lock_unpoisoned(&self.gaps).get(&key).cloned() {
            return kept;
        }
        let mut gaps = Vec::new();
        site_must_steps(self.index, path, site, e, &mut |gap| {
            gaps.push(gap);
            ControlFlow::Continue(())
        });
        let gaps: Arc<[MustGap]> = gaps.into();
        lock_unpoisoned(&self.gaps).insert(key, Arc::clone(&gaps));
        gaps
    }

    /// Cached `(not_on_every_return, site_gaps)` for a downstream hop (`hop > 0`), avoiding
    /// repeated `ProjectIndex::files` lookups across shared chains.
    fn hop_step(&self, hop: &CallHop, e: ExecEffectKind) -> HopStep {
        let key = (
            hop.path.clone(),
            hop.caller.clone(),
            hop.span,
            hop.callee.clone(),
            e,
        );
        if let Some(kept) = lock_unpoisoned(&self.hop_steps).get(&key).cloned() {
            return kept;
        }
        let step = self.site_of(hop).map(|site| {
            (
                !site.made_on_every_return(e),
                self.site_gaps(hop.path.as_path(), site, e),
            )
        });
        lock_unpoisoned(&self.hop_steps).insert(key, step.clone());
        step
    }

    /// Cached check of whether `caller` already establishes `e` on every return, avoiding repeated
    /// `ProjectIndex::func_files` lookups across shared chains.
    fn caller_has_must(&self, caller: &FuncKey, e: ExecEffectKind) -> bool {
        let key = (caller.clone(), e);
        if let Some(&kept) = lock_unpoisoned(&self.has_must).get(&key) {
            return kept;
        }
        let has = self
            .index
            .summary(caller)
            .and_then(|c| c.must_exec.as_deref()?.chain(e))
            .is_some();
        lock_unpoisoned(&self.has_must).insert(key, has);
        has
    }

    /// Gaps along `chain` explaining why `site` in `path` has not established `e` on every return.
    pub fn gaps_along(
        &self,
        path: &Path,
        site: &CallSite,
        e: ExecEffectKind,
        chain: &[CallHop],
    ) -> Vec<HopGap> {
        let mut out: Vec<HopGap> = Vec::new();
        let mut entered_gaps: Vec<(usize, usize)> = Vec::new();
        let mut step = Some((false, self.site_gaps(path, site, e)));
        for hop in 0..chain.len() {
            let Some((not_on_every_return, gaps)) = step.take() else {
                break;
            };
            if not_on_every_return {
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
            let Some(next) = chain.get(hop + 1) else {
                break;
            };
            if !self.caller_has_must(&next.caller, e) {
                step = self.hop_step(next, e);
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
