//! Lazy, memoized must-fact gap explanations for heuristic reports (`MustExplainer`).

use crate::callgraph::{HopGap, MustGap, site_must_steps};
use crate::{CallHop, CallSite, CallTarget, DeclKeys, FileSummary, FuncKey, ProjectIndex};
use heki_ast::Span;
use heki_ir::walk::SharedMemo;
use heki_kb::ExecEffectKind;
use rustc_hash::FxHashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

type FileSites = FxHashMap<(FuncKey, Span), Vec<usize>>;

/// Why must-facts do not hold for heuristic reports: each file's call sites, the gaps of each
/// call, and those along each rest of a chain below a report's own call are found once and shared
/// across the reports of every check.
pub struct MustExplainer<'i> {
    index: &'i ProjectIndex,
    sites: Mutex<FxHashMap<PathBuf, Arc<FileSites>>>,
    gaps: SharedMemo<(usize, ExecEffectKind), Arc<[MustGap]>, DeclKeys>,
    /// The answers of [`Self::gaps_below`], by the digest of the hops: a copy of the hops would hold
    /// one long chain again for each function calling into it.
    below: SharedMemo<(u64, ExecEffectKind), Arc<[HopGap]>, DeclKeys>,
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
            below: SharedMemo::new(),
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

    /// The gaps along `hops`, those of a chain past its first, the deepest first: up to the hop in a
    /// caller that makes `e` on every return whichever way it takes, or whose call the index has
    /// not.
    fn gaps_below(&self, hops: &[CallHop], e: ExecEffectKind) -> Arc<[HopGap]> {
        let mut digest = DefaultHasher::new();
        hops.hash(&mut digest);
        self.below.ask(self.index, (digest.finish(), e), || {
            let step = |hop: &CallHop| {
                let caller = self.index.summary(&hop.caller);
                let must = caller.and_then(|c| c.must_exec.as_deref()?.chain(e));
                let site = must.is_none().then(|| self.site_of(hop)).flatten()?;
                let sometimes = !site.made_on_every_return(e);
                Some((sometimes, self.site_gaps(&hop.path, site, e)))
            };
            let steps: Vec<_> = hops.iter().map_while(step).collect();
            let mut told = Vec::new();
            for (i, (sometimes, gaps)) in steps.iter().enumerate().rev() {
                tell(&mut told, i + 1, *sometimes, gaps, hops.get(i + 1));
            }
            told.into()
        })
    }

    /// Gaps along `chain`, whose first hop is the call `site` in `path`, explaining why `site` has
    /// not established `e` on every return.
    pub fn gaps_along(
        &self,
        path: &Path,
        site: &CallSite,
        e: ExecEffectKind,
        chain: &[CallHop],
    ) -> Vec<HopGap> {
        debug_assert!(!chain.is_empty());
        let rest = chain.get(1..).unwrap_or_default();
        let mut told = self.gaps_below(rest, e).to_vec();
        let gaps = self.site_gaps(path, site, e);
        tell(&mut told, 0, false, &gaps, rest.first());
        told.reverse();
        told
    }
}

/// Add what the call at the hop `hop` of a chain tells to `told`, the gaps below it with the
/// deepest first: `gaps`, and whether the call is made on some returns only (`sometimes`). That
/// the target of the next hop, `entered`, lacks the fact says nothing more once a gap below says
/// why, and a library type nothing pins is told where it is deepest.
fn tell(
    told: &mut Vec<HopGap>,
    hop: usize,
    sometimes: bool,
    gaps: &[MustGap],
    entered: Option<&CallHop>,
) {
    let unlocked = |gap: &MustGap| *gap == MustGap::UnlockedLibraryType;
    let explained = !told.is_empty();
    let unlocked_below = gaps.iter().any(unlocked) && told.iter().any(|g| unlocked(&g.gap));
    let repeats = |gap: &MustGap| match gap {
        MustGap::WithoutTheFact(func) => explained && entered.is_some_and(|h| h.caller == *func),
        gap => unlocked_below && unlocked(gap),
    };
    let here = gaps.iter().rev().filter(|gap| !repeats(gap)).cloned();
    let own = sometimes.then_some(MustGap::NotOnEveryReturn);
    told.extend(here.chain(own).map(|gap| HopGap { hop, gap }));
}
