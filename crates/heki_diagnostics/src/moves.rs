//! Exact move planning for `heki check --update-baseline --accept-moves`.

use crate::{BaselineKey, Move, RatchetBaseline, RatchetComparison, Tally};
use std::cmp::Reverse;
use std::collections::{BTreeMap, BinaryHeap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};

/// Upper bound on recursive search nodes per `(rule_code, target)` partition before falling back
/// to the maximal non-destructive pass.
const MAX_SEARCH_STEPS: usize = 4_096;

/// Maximum distinct-capacity candidates buffered per DFS frame per scan before refilling in
/// ascending `(exact_spill, group)` order on backtrack. Since DFS depth is bounded by
/// [`MAX_SEARCH_STEPS`], `cand_pool` holds at most `32_768` entries (256 KiB on 64-bit) without
/// discarding viable candidates.
const FRAME_BATCH_CAP: usize = 8;

/// Remaining site capacity of one baseline group pool. Invariant: `exact <= count`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct Cap {
    count: u64,
    exact: u64,
}

impl Cap {
    fn fits(self, need: Need) -> bool {
        u64::from(need.count) <= self.count && u64::from(need.exact) <= self.exact
    }

    fn consume(self, need: Need) -> Self {
        let count = self.count - u64::from(need.count);
        let exact = (self.exact - u64::from(need.exact)).min(count);
        Self { count, exact }
    }

    /// Extra exact sites consumed to cover heuristic sites of `need`.
    fn exact_spill(self, need: Need) -> u64 {
        let next = self.consume(need);
        (self.exact - next.exact) - u64::from(need.exact)
    }

    fn has_heuristic(self) -> bool {
        self.count > self.exact
    }

    /// Upper bound on how many copies of `need` can fit simultaneously in this group.
    fn max_copies(self, need: Need) -> u64 {
        let by_count = self.count / u64::from(need.count);
        if need.exact == 0 {
            by_count
        } else {
            by_count.min(self.exact / u64::from(need.exact))
        }
    }
}

/// Site requirement of one move-eligible regression. Invariant: `0 < count && exact <= count`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Need {
    count: u32,
    exact: u32,
}

struct GroupPool<'a> {
    group: Option<&'a String>,
    earliest: &'a BaselineKey,
    entries: Vec<(&'a BaselineKey, Tally)>,
    cap: Cap,
}

struct Reg<'a> {
    key: &'a BaselineKey,
    need: Need,
    /// `Some(group)` when an existing entry or family supplier already fixes this key's group;
    /// `None` when it may take sites from any one group.
    fixed: Option<Option<&'a String>>,
}

/// Plan exact moves for `--update-baseline --accept-moves`, partitioned independently by
/// `(rule_code, target)`.
pub(crate) fn plan(
    baseline: &RatchetBaseline,
    cmp: &RatchetComparison,
    supplier: &BTreeMap<BaselineKey, BaselineKey>,
    gives: &dyn Fn(&BaselineKey) -> bool,
    takes: &dyn Fn(&BaselineKey) -> bool,
) -> Vec<Move> {
    let group_of = |key: &BaselineKey| baseline.groups.of.get(key);

    type SpareByGroup<'a> = BTreeMap<Option<&'a String>, Vec<(&'a BaselineKey, Tally)>>;
    let mut spare_by_target: BTreeMap<(&str, &str), SpareByGroup<'_>> = BTreeMap::new();
    for e in (cmp.stale_entries.iter()).filter(|e| !e.key.is_group() && gives(&e.key)) {
        let count = e.allowed.count.saturating_sub(e.found.count);
        let exact = (e.allowed.exact().saturating_sub(e.found.exact())).min(count);
        if count > 0 {
            let left = Tally {
                count,
                heuristic: count - exact,
            };
            let of_target = spare_by_target
                .entry((e.key.rule_code.as_str(), e.key.target.as_str()))
                .or_default();
            of_target
                .entry(group_of(&e.key))
                .or_default()
                .push((&e.key, left));
        }
    }

    let mut regs_by_target: BTreeMap<(&str, &str), Vec<Reg<'_>>> = BTreeMap::new();
    for r in (cmp.regressions.iter()).filter(|r| !r.key.is_group() && takes(&r.key)) {
        let need_count = r.found.count.saturating_sub(r.allowed.count);
        let need_exact = r.found.exact().saturating_sub(r.allowed.exact());
        // A move transfers `need_count` sites, at most `need_count` of which can be exact.
        if need_count == 0 || need_exact > need_count {
            continue;
        }
        let supplied = match baseline.counts.contains_key(&r.key) {
            true => Some(&r.key),
            false => supplier.get(&r.key),
        };
        let fixed = supplied.map(group_of);
        regs_by_target
            .entry((r.key.rule_code.as_str(), r.key.target.as_str()))
            .or_default()
            .push(Reg {
                key: &r.key,
                need: Need {
                    count: need_count,
                    exact: need_exact,
                },
                fixed,
            });
    }

    let mut merged: BTreeMap<(&BaselineKey, &BaselineKey), Tally> = BTreeMap::new();
    for (target_key, mut regs) in regs_by_target {
        let Some(spare_groups) = spare_by_target.remove(&target_key) else {
            continue;
        };
        regs.sort_by_key(|r| r.key);

        let mut groups: Vec<GroupPool<'_>> = spare_groups
            .into_iter()
            .filter_map(|(group, mut entries)| {
                entries.sort_by_key(|(k, _)| *k);
                let earliest = entries.first()?.0;
                let count: u64 = entries.iter().map(|(_, t)| u64::from(t.count)).sum();
                let exact: u64 = entries.iter().map(|(_, t)| u64::from(t.exact())).sum();
                Some(GroupPool {
                    group,
                    earliest,
                    entries,
                    cap: Cap { count, exact },
                })
            })
            .collect();
        groups.sort_by_key(|g| g.earliest);

        let group_idx: BTreeMap<Option<&String>, usize> = groups
            .iter()
            .enumerate()
            .map(|(i, g)| (g.group, i))
            .collect();

        let assignment = pass_one(&groups, &group_idx, &regs)
            .unwrap_or_else(|| pass_two(&groups, &group_idx, &regs));

        let mut per_group: Vec<Vec<&Reg<'_>>> = vec![Vec::new(); groups.len()];
        for (reg, chosen) in regs.iter().zip(assignment) {
            if let Some(g) = chosen {
                per_group[g].push(reg);
            }
        }
        for (pool, assigned_regs) in groups.iter().zip(per_group) {
            if !assigned_regs.is_empty() {
                materialize_group(&pool.entries, &assigned_regs, &mut merged);
            }
        }
    }

    merged
        .into_iter()
        .map(|((key, entry), sites)| Move {
            entry: entry.clone(),
            key: key.clone(),
            sites,
        })
        .collect()
}

/// Pass 1: find a complete group assignment covering every eligible regression in the partition.
fn pass_one(
    groups: &[GroupPool<'_>],
    group_idx: &BTreeMap<Option<&String>, usize>,
    regs: &[Reg<'_>],
) -> Option<Vec<Option<usize>>> {
    let mut caps: Vec<Cap> = groups.iter().map(|g| g.cap).collect();
    let mut assignment = vec![None; regs.len()];

    for (i, reg) in regs.iter().enumerate() {
        let Some(req) = reg.fixed else {
            continue;
        };
        let &g = group_idx.get(&req)?;
        if !caps[g].fits(reg.need) {
            return None;
        }
        caps[g] = caps[g].consume(reg.need);
        assignment[i] = Some(g);
    }

    let mut multi = Vec::new();
    let mut units = Vec::new();
    for (i, reg) in regs.iter().enumerate() {
        if reg.fixed.is_some() {
            continue;
        }
        if reg.need.count > 1 {
            multi.push(i);
        } else {
            units.push(i);
        }
    }

    let rem_count: u64 = caps.iter().map(|c| c.count).sum();
    let rem_exact: u64 = caps.iter().map(|c| c.exact).sum();
    let free_count: u64 = multi
        .iter()
        .chain(&units)
        .map(|&i| u64::from(regs[i].need.count))
        .sum();
    let free_exact: u64 = multi
        .iter()
        .chain(&units)
        .map(|&i| u64::from(regs[i].need.exact))
        .sum();
    if free_count > rem_count || free_exact > rem_exact {
        return None;
    }

    if multi.is_empty() {
        return assign_units(&mut caps, &units, regs, &mut assignment).then_some(assignment);
    }

    if groups.len() == 1 {
        for &i in &multi {
            caps[0] = caps[0].consume(regs[i].need);
            assignment[i] = Some(0);
        }
        return assign_units(&mut caps, &units, regs, &mut assignment).then_some(assignment);
    }

    // Fast non-destructive complete-pairing passes: handles 1-to-1 file renames and large group
    // counts in linear space before invoking backtracking search.
    if let Some(found) = try_complete_order(&caps, &assignment, &multi, &units, regs, false) {
        return Some(found);
    }
    let mut exact_first = multi.clone();
    exact_first.sort_by_key(|&i| (regs[i].need.exact == 0, i));
    if exact_first != multi
        && let Some(found) =
            try_complete_order(&caps, &assignment, &exact_first, &units, regs, false)
    {
        return Some(found);
    }

    multi.sort_by_key(|&i| (Reverse((regs[i].need.count, regs[i].need.exact)), i));
    for best_fit in [false, true] {
        if let Some(found) = try_complete_order(&caps, &assignment, &multi, &units, regs, best_fit)
        {
            return Some(found);
        }
    }

    let mut suffix_exact = vec![0u64; multi.len() + 1];
    suffix_exact[multi.len()] = units.iter().map(|&i| u64::from(regs[i].need.exact)).sum();
    for d in (0..multi.len()).rev() {
        suffix_exact[d] = suffix_exact[d + 1] + u64::from(regs[multi[d]].need.exact);
    }
    let run_len = compute_run_lengths(&multi, regs);

    let mut search = Search {
        regs,
        multi: &multi,
        units: &units,
        suffix_exact,
        run_len,
        steps: 0,
        scratch: vec![Cap { count: 0, exact: 0 }; caps.len()],
        failed: HashSet::new(),
        cand_pool: Vec::new(),
        seen_caps: HashSet::new(),
        batch_heap: BinaryHeap::with_capacity(FRAME_BATCH_CAP),
        #[cfg(test)]
        refills: 0,
    };
    search
        .run(&mut caps, rem_exact, &mut assignment)
        .then_some(assignment)
}

/// Length of the contiguous run of identical needs starting at each position in sorted `multi`.
fn compute_run_lengths(multi: &[usize], regs: &[Reg<'_>]) -> Vec<u64> {
    let mut run_len = vec![1u64; multi.len()];
    for d in (0..multi.len().saturating_sub(1)).rev() {
        if regs[multi[d]].need == regs[multi[d + 1]].need {
            run_len[d] = run_len[d + 1] + 1;
        }
    }
    run_len
}

/// Try to place `order` greedily (first-fit or best-fit, minimizing exact spill) and then cover
/// `units`. Never mutates `base_caps` or `base_assignment`.
fn try_complete_order(
    base_caps: &[Cap],
    base_assignment: &[Option<usize>],
    order: &[usize],
    units: &[usize],
    regs: &[Reg<'_>],
    best_fit: bool,
) -> Option<Vec<Option<usize>>> {
    let mut caps = base_caps.to_vec();
    let mut assignment = base_assignment.to_vec();
    for &idx in order {
        let need = regs[idx].need;
        let chosen = (caps.iter().enumerate())
            .filter(|(_, cap)| cap.fits(need))
            .min_by_key(|&(g, cap)| {
                let slack = if best_fit {
                    cap.count - u64::from(need.count)
                } else {
                    0
                };
                (cap.exact_spill(need), slack, g)
            })
            .map(|(g, _)| g)?;
        caps[chosen] = caps[chosen].consume(need);
        assignment[idx] = Some(chosen);
    }
    assign_units(&mut caps, units, regs, &mut assignment).then_some(assignment)
}

struct Frame {
    depth: usize,
    rem_exact: u64,
    state: (u64, u64),
    cand_start: usize,
    cand_cursor: usize,
    /// Last `(exact_spill, group)` emitted by the current batch when more eligible distinct
    /// capacities remain to be scanned on backtrack.
    refill_after: Option<(u64, usize)>,
    chosen: Option<(usize, Cap)>,
}

struct Search<'a, 'b> {
    regs: &'b [Reg<'a>],
    multi: &'b [usize],
    units: &'b [usize],
    suffix_exact: Vec<u64>,
    run_len: Vec<u64>,
    steps: usize,
    /// Single reusable buffer for canonicalizing `caps` before hashing failed states.
    scratch: Vec<Cap>,
    /// 128-bit fingerprints of exhausted `(depth, sorted_caps)` states, keeping memoization
    /// memory O(MAX_SEARCH_STEPS) regardless of group count.
    failed: HashSet<(u64, u64)>,
    /// Shared flat candidate stack across all active frames, truncated on pop.
    cand_pool: Vec<usize>,
    /// Reusable per-frame deduplication set for identical group capacities.
    seen_caps: HashSet<Cap>,
    /// Reusable bounded max-heap selecting the next [`FRAME_BATCH_CAP`] candidates in scan order.
    batch_heap: BinaryHeap<(u64, usize)>,
    #[cfg(test)]
    refills: usize,
}

/// Total upper bound on how many copies of `need` fit simultaneously across `caps`.
fn total_copies(caps: &[Cap], need: Need) -> u128 {
    caps.iter()
        .map(|cap| u128::from(cap.max_copies(need)))
        .sum()
}

impl Search<'_, '_> {
    fn state_fingerprint(&mut self, depth: usize, caps: &[Cap]) -> (u64, u64) {
        self.scratch.copy_from_slice(caps);
        self.scratch.sort_unstable();
        let mut h1 = DefaultHasher::new();
        0u64.hash(&mut h1);
        depth.hash(&mut h1);
        self.scratch.hash(&mut h1);
        let mut h2 = DefaultHasher::new();
        0x9e37_79b9_7f4a_7c15u64.hash(&mut h2);
        depth.hash(&mut h2);
        self.scratch.hash(&mut h2);
        (h1.finish(), h2.finish())
    }

    /// Append the next up to [`FRAME_BATCH_CAP`] eligible distinct-capacity groups after `after`
    /// in ascending `(exact_spill, group)` order, returning the batch tail when more remain.
    fn fill_batch(
        &mut self,
        depth: usize,
        rem_exact: u64,
        caps: &[Cap],
        after: Option<(u64, usize)>,
    ) -> Option<(u64, usize)> {
        let need = self.regs[self.multi[depth]].need;
        let min_child_exact = self.suffix_exact[depth + 1];
        let child_depth = depth + 1;
        let child_run = (child_depth < self.multi.len()).then(|| {
            let child_need = self.regs[self.multi[child_depth]].need;
            (
                total_copies(caps, child_need),
                child_need,
                u128::from(self.run_len[child_depth]),
            )
        });
        self.seen_caps.clear();
        self.batch_heap.clear();
        let mut has_more = false;
        for (g, &cap) in caps.iter().enumerate() {
            if !cap.fits(need) {
                continue;
            }
            let next = cap.consume(need);
            let spent_exact = cap.exact - next.exact;
            if rem_exact - spent_exact < min_child_exact {
                continue;
            }
            if let Some((total, child_need, required)) = child_run {
                let loss = u128::from(cap.max_copies(child_need) - next.max_copies(child_need));
                if total - loss < required {
                    continue;
                }
            }
            if !self.seen_caps.insert(cap) {
                continue;
            }
            let key = (cap.exact_spill(need), g);
            if after.is_some_and(|prev| key <= prev) {
                continue;
            }
            if self.batch_heap.len() < FRAME_BATCH_CAP {
                self.batch_heap.push(key);
            } else {
                has_more = true;
                if let Some(&worst) = self.batch_heap.peek()
                    && key < worst
                {
                    self.batch_heap.pop();
                    self.batch_heap.push(key);
                }
            }
        }

        let start = self.cand_pool.len();
        let mut last = None;
        while let Some(key) = self.batch_heap.pop() {
            if last.is_none() {
                last = Some(key);
            }
            self.cand_pool.push(key.1);
        }
        self.cand_pool[start..].reverse();
        if has_more { last } else { None }
    }

    fn push_frame(
        &mut self,
        stack: &mut Vec<Frame>,
        depth: usize,
        rem_exact: u64,
        state: (u64, u64),
        caps: &[Cap],
    ) {
        let cand_start = self.cand_pool.len();
        let refill_after = self.fill_batch(depth, rem_exact, caps, None);
        stack.push(Frame {
            depth,
            rem_exact,
            state,
            cand_start,
            cand_cursor: cand_start,
            refill_after,
            chosen: None,
        });
    }

    /// Iterative bounded DFS mutating `caps` and `assignment` in place with O(1) call stack,
    /// ascending `(exact_spill, group)` branching order, O(1) capacity deduplication, and bounded
    /// heap memory.
    fn run(&mut self, caps: &mut [Cap], rem_exact: u64, assignment: &mut [Option<usize>]) -> bool {
        let root_need = self.regs[self.multi[0]].need;
        if rem_exact < self.suffix_exact[0]
            || total_copies(caps, root_need) < u128::from(self.run_len[0])
        {
            return false;
        }
        let root_state = self.state_fingerprint(0, caps);
        self.steps = 1;
        let mut stack = Vec::new();
        self.push_frame(&mut stack, 0, rem_exact, root_state, caps);

        while let Some(frame) = stack.last_mut() {
            let depth = frame.depth;
            let idx = self.multi[depth];
            if let Some((prev_g, prev_cap)) = frame.chosen.take() {
                assignment[idx] = None;
                caps[prev_g] = prev_cap;
            }

            let need = self.regs[idx].need;
            let mut next_child = None;

            loop {
                while frame.cand_cursor < self.cand_pool.len() {
                    let g = self.cand_pool[frame.cand_cursor];
                    frame.cand_cursor += 1;

                    let prev = caps[g];
                    let next = prev.consume(need);
                    let spent_exact = prev.exact - next.exact;
                    let child_rem_exact = frame.rem_exact - spent_exact;

                    caps[g] = next;
                    assignment[idx] = Some(g);
                    let child_depth = depth + 1;
                    if child_depth == self.multi.len() {
                        // `rem_count >= unit_count` and `rem_exact >= unit_exact` guarantee
                        // `assign_units` succeeds at a leaf.
                        return assign_units(caps, self.units, self.regs, assignment);
                    }
                    if self.steps >= MAX_SEARCH_STEPS {
                        return false;
                    }

                    let child_state = self.state_fingerprint(child_depth, caps);
                    if self.failed.contains(&child_state) {
                        assignment[idx] = None;
                        caps[g] = prev;
                        continue;
                    }

                    self.steps += 1;
                    frame.chosen = Some((g, prev));
                    next_child = Some((child_depth, child_rem_exact, child_state));
                    break;
                }

                if next_child.is_some() {
                    break;
                }
                let Some(after) = frame.refill_after else {
                    break;
                };
                #[cfg(test)]
                {
                    self.refills += 1;
                }
                self.cand_pool.truncate(frame.cand_start);
                frame.cand_cursor = frame.cand_start;
                frame.refill_after = self.fill_batch(depth, frame.rem_exact, caps, Some(after));
            }

            if let Some((child_depth, child_rem_exact, child_state)) = next_child {
                self.push_frame(&mut stack, child_depth, child_rem_exact, child_state, caps);
            } else if let Some(done) = stack.pop() {
                self.cand_pool.truncate(done.cand_start);
                self.failed.insert(done.state);
            }
        }

        false
    }
}

/// Assign unit regressions (`need.count == 1`) in O(groups + units): exact units first, then
/// heuristic units preferring groups with non-exact spare capacity.
fn assign_units(
    caps: &mut [Cap],
    units: &[usize],
    regs: &[Reg<'_>],
    assignment: &mut [Option<usize>],
) -> bool {
    let mut exact_cursor = 0;
    for &idx in units {
        if regs[idx].need.exact == 0 {
            continue;
        }
        while exact_cursor < caps.len() && caps[exact_cursor].exact == 0 {
            exact_cursor += 1;
        }
        if exact_cursor == caps.len() {
            return false;
        }
        caps[exact_cursor] = caps[exact_cursor].consume(regs[idx].need);
        assignment[idx] = Some(exact_cursor);
    }

    let mut heur_cursor = 0;
    let mut any_cursor = 0;
    for &idx in units {
        if regs[idx].need.exact > 0 {
            continue;
        }
        while heur_cursor < caps.len() && !caps[heur_cursor].has_heuristic() {
            heur_cursor += 1;
        }
        let chosen = if heur_cursor < caps.len() {
            heur_cursor
        } else {
            while any_cursor < caps.len() && caps[any_cursor].count == 0 {
                any_cursor += 1;
            }
            if any_cursor == caps.len() {
                return false;
            }
            any_cursor
        };
        caps[chosen] = caps[chosen].consume(regs[idx].need);
        assignment[idx] = Some(chosen);
    }
    true
}

/// Pass 2: maximal non-destructive fallback when no complete pairing exists. Capacity is updated
/// only when a regression fits, placing fixed-group regressions first and preferring non-exact
/// spare capacity for heuristic needs.
fn pass_two(
    groups: &[GroupPool<'_>],
    group_idx: &BTreeMap<Option<&String>, usize>,
    regs: &[Reg<'_>],
) -> Vec<Option<usize>> {
    let mut caps: Vec<Cap> = groups.iter().map(|g| g.cap).collect();
    let mut assignment = vec![None; regs.len()];

    for (i, reg) in regs.iter().enumerate() {
        let Some(req) = reg.fixed else {
            continue;
        };
        if let Some(&g) = group_idx.get(&req)
            && caps[g].fits(reg.need)
        {
            caps[g] = caps[g].consume(reg.need);
            assignment[i] = Some(g);
        }
    }

    for (i, reg) in regs.iter().enumerate() {
        if reg.fixed.is_some() {
            continue;
        }
        let chosen = (caps.iter().enumerate())
            .filter(|(_, cap)| cap.fits(reg.need))
            .min_by_key(|&(g, cap)| (cap.exact_spill(reg.need), g))
            .map(|(g, _)| g);
        if let Some(g) = chosen {
            caps[g] = caps[g].consume(reg.need);
            assignment[i] = Some(g);
        }
    }

    assignment
}

/// Materialize per-entry moves for one group: exact needs first from entries with exact spare
/// capacity, then heuristic needs from heuristic spare capacity first and remaining exact sites
/// second, merging transfers between the same `(entry, key)` pair.
fn materialize_group<'a>(
    entries: &[(&'a BaselineKey, Tally)],
    assigned_regs: &[&Reg<'a>],
    merged: &mut BTreeMap<(&'a BaselineKey, &'a BaselineKey), Tally>,
) {
    let mut left: Vec<(&'a BaselineKey, Tally)> = entries.to_vec();

    let mut exact_cursor = 0;
    for reg in assigned_regs {
        let mut need_exact = reg.need.exact;
        while need_exact > 0 {
            while left[exact_cursor].1.exact() == 0 {
                exact_cursor += 1;
            }
            let (entry, tally) = &mut left[exact_cursor];
            let take = need_exact.min(tally.exact());
            tally.count -= take;
            need_exact -= take;
            let slot = merged.entry((reg.key, *entry)).or_default();
            *slot = *slot
                + Tally {
                    count: take,
                    heuristic: 0,
                };
        }
    }

    let mut heur_cursor = 0;
    let mut spill_cursor = 0;
    for reg in assigned_regs {
        let mut need_heur = reg.need.count - reg.need.exact;
        while need_heur > 0 {
            while heur_cursor < left.len() && left[heur_cursor].1.heuristic == 0 {
                heur_cursor += 1;
            }
            if heur_cursor < left.len() {
                let (entry, tally) = &mut left[heur_cursor];
                let take = need_heur.min(tally.heuristic);
                tally.count -= take;
                tally.heuristic -= take;
                need_heur -= take;
                let slot = merged.entry((reg.key, *entry)).or_default();
                *slot = *slot
                    + Tally {
                        count: take,
                        heuristic: take,
                    };
            } else {
                while left[spill_cursor].1.exact() == 0 {
                    spill_cursor += 1;
                }
                let (entry, tally) = &mut left[spill_cursor];
                let take = need_heur.min(tally.exact());
                tally.count -= take;
                need_heur -= take;
                let slot = merged.entry((reg.key, *entry)).or_default();
                *slot = *slot
                    + Tally {
                        count: take,
                        heuristic: 0,
                    };
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{BaselineGroups, BaselineVersion};

    fn k(path: &str, qualname: &str) -> BaselineKey {
        BaselineKey {
            path: path.to_owned(),
            qualname: qualname.to_owned(),
            rule_code: "EFF101".to_owned(),
            target: "time.sleep".to_owned(),
        }
    }

    fn tally(count: u32, heuristic: u32) -> Tally {
        Tally { count, heuristic }
    }

    fn baseline_with(entries: &[(&str, &str, Tally, Option<&str>)]) -> RatchetBaseline {
        let mut counts = BTreeMap::new();
        let mut groups = BaselineGroups::default();
        for &(path, qualname, t, group) in entries {
            let key = k(path, qualname);
            counts.insert(key.clone(), t);
            if let Some(name) = group {
                groups
                    .reasons
                    .entry(name.to_owned())
                    .or_insert_with(|| format!("reason for {name}"));
                groups.of.insert(key, name.to_owned());
            }
        }
        RatchetBaseline {
            counts,
            version: BaselineVersion::V8,
            written_by: None,
            groups,
            contracts: BTreeMap::new(),
            families: Default::default(),
        }
    }

    fn run_moves(
        baseline: &RatchetBaseline,
        current: &[(&str, &str, Tally)],
    ) -> (RatchetComparison, Vec<Move>) {
        let current_map: BTreeMap<BaselineKey, Tally> = current
            .iter()
            .map(|&(path, qualname, t)| (k(path, qualname), t))
            .collect();
        let cmp = baseline.compare(&current_map);
        let planned = baseline.moves(&cmp, &current_map, &|_| true, &|_| true);
        (cmp, planned)
    }

    /// Every regression in `cmp` has a matching move covering its required count and exact sites,
    /// from entries belonging to a single group, without exceeding any entry's spare capacity.
    fn assert_all_satisfied(baseline: &RatchetBaseline, cmp: &RatchetComparison, moves: &[Move]) {
        let mut by_key: BTreeMap<&BaselineKey, (Tally, Option<&String>)> = BTreeMap::new();
        let mut spent: BTreeMap<&BaselineKey, Tally> = BTreeMap::new();
        for m in moves {
            let entry_group = baseline.groups.of.get(&m.entry);
            let slot = by_key
                .entry(&m.key)
                .or_insert((Tally::default(), entry_group));
            assert_eq!(
                slot.1, entry_group,
                "key {} mixed groups {:?} and {:?}",
                m.key, slot.1, entry_group
            );
            slot.0 = slot.0 + m.sites;
            let s = spent.entry(&m.entry).or_default();
            *s = *s + m.sites;
        }
        for r in &cmp.regressions {
            let need_count = r.found.count.saturating_sub(r.allowed.count);
            let need_exact = r.found.exact().saturating_sub(r.allowed.exact());
            let (got, group) = by_key
                .get(&r.key)
                .unwrap_or_else(|| panic!("regression {} was not covered: {moves:?}", r.key));
            assert_eq!(got.count, need_count, "count mismatch for {}", r.key);
            let got_exact = got.exact();
            assert!(
                got_exact >= need_exact,
                "exact mismatch for {}: got {got_exact}, need {need_exact}",
                r.key,
            );
            if baseline.counts.contains_key(&r.key) {
                assert_eq!(*group, baseline.groups.of.get(&r.key));
            }
        }
        for e in &cmp.stale_entries {
            let spare_count = e.allowed.count.saturating_sub(e.found.count);
            let spare_exact = (e.allowed.exact().saturating_sub(e.found.exact())).min(spare_count);
            let used = spent.get(&e.key).copied().unwrap_or_default();
            assert!(
                used.count <= spare_count && used.exact() <= spare_exact,
                "overspent {}: used {used:?}, spare ({spare_count}, {spare_exact})",
                e.key
            );
        }
    }

    #[test]
    fn free_regression_before_fixed_regression_does_not_steal_fixed_group() {
        let base = baseline_with(&[
            ("a.py", "old_a", tally(1, 1), Some("g1")),
            ("b.py", "old_b", tally(1, 1), Some("g2")),
            ("z.py", "fixed", tally(1, 1), Some("g1")),
        ]);
        let (cmp, moves) = run_moves(
            &base,
            &[
                ("a.py", "new_free", tally(1, 1)),
                ("z.py", "fixed", tally(2, 2)),
            ],
        );
        assert_all_satisfied(&base, &cmp, &moves);
        assert_eq!(
            moves,
            vec![
                Move {
                    entry: k("b.py", "old_b"),
                    key: k("a.py", "new_free"),
                    sites: tally(1, 1),
                },
                Move {
                    entry: k("a.py", "old_a"),
                    key: k("z.py", "fixed"),
                    sites: tally(1, 1),
                },
            ]
        );
    }

    #[test]
    fn exact_and_heuristic_regressions_pair_across_groups() {
        let base = baseline_with(&[
            ("a.py", "old_exact", tally(1, 0), Some("g1")),
            ("b.py", "old_heur", tally(1, 1), Some("g2")),
        ]);
        let (cmp, moves) = run_moves(
            &base,
            &[
                ("a.py", "new_heur", tally(1, 1)),
                ("b.py", "new_exact", tally(1, 0)),
            ],
        );
        assert_all_satisfied(&base, &cmp, &moves);
        assert_eq!(
            moves,
            vec![
                Move {
                    entry: k("b.py", "old_heur"),
                    key: k("a.py", "new_heur"),
                    sites: tally(1, 1),
                },
                Move {
                    entry: k("a.py", "old_exact"),
                    key: k("b.py", "new_exact"),
                    sites: tally(1, 0),
                },
            ]
        );
    }

    #[test]
    fn exact_and_heuristic_regressions_pair_within_one_group() {
        let base = baseline_with(&[
            ("a.py", "old_exact", tally(1, 0), Some("g1")),
            ("b.py", "old_heur", tally(1, 1), Some("g1")),
        ]);
        let (cmp, moves) = run_moves(
            &base,
            &[
                ("a.py", "new_heur", tally(1, 1)),
                ("b.py", "new_exact", tally(1, 0)),
            ],
        );
        assert_all_satisfied(&base, &cmp, &moves);
        assert_eq!(
            moves,
            vec![
                Move {
                    entry: k("b.py", "old_heur"),
                    key: k("a.py", "new_heur"),
                    sites: tally(1, 1),
                },
                Move {
                    entry: k("a.py", "old_exact"),
                    key: k("b.py", "new_exact"),
                    sites: tally(1, 0),
                },
            ]
        );
    }

    #[test]
    fn multi_site_and_single_site_regressions_fit_their_groups() {
        let base = baseline_with(&[
            ("a.py", "old_two", tally(2, 2), Some("g1")),
            ("b.py", "old_one", tally(1, 1), Some("g2")),
        ]);
        let (cmp, moves) = run_moves(
            &base,
            &[
                ("a.py", "new_one", tally(1, 1)),
                ("b.py", "new_two", tally(2, 2)),
            ],
        );
        assert_all_satisfied(&base, &cmp, &moves);
        assert_eq!(
            moves,
            vec![
                Move {
                    entry: k("b.py", "old_one"),
                    key: k("a.py", "new_one"),
                    sites: tally(1, 1),
                },
                Move {
                    entry: k("a.py", "old_two"),
                    key: k("b.py", "new_two"),
                    sites: tally(2, 2),
                },
            ]
        );
    }

    #[test]
    fn heuristic_regression_spills_into_exact_spare_sites_when_needed() {
        let base = baseline_with(&[("a.py", "old_exact", tally(2, 0), Some("g1"))]);
        let (cmp, moves) = run_moves(
            &base,
            &[
                ("a.py", "new_heur", tally(1, 1)),
                ("b.py", "new_exact", tally(1, 0)),
            ],
        );
        assert_all_satisfied(&base, &cmp, &moves);
        assert_eq!(
            moves,
            vec![
                Move {
                    entry: k("a.py", "old_exact"),
                    key: k("a.py", "new_heur"),
                    sites: tally(1, 0),
                },
                Move {
                    entry: k("a.py", "old_exact"),
                    key: k("b.py", "new_exact"),
                    sites: tally(1, 0),
                },
            ]
        );
    }

    #[test]
    fn backtracking_finds_partition_where_largest_first_greedy_fails() {
        // Capacities 5 and 6; demands 4, 3, 2, 2. Putting 4 into the 5-group leaves 1 and strands
        // a 2-site regression; backtracking puts (3, 2) in 5 and (4, 2) in 6.
        let base = baseline_with(&[
            ("a.py", "pool_5", tally(5, 5), Some("g5")),
            ("b.py", "pool_6", tally(6, 6), Some("g6")),
        ]);
        let (cmp, moves) = run_moves(
            &base,
            &[
                ("r1.py", "f4", tally(4, 4)),
                ("r2.py", "f3", tally(3, 3)),
                ("r3.py", "f2a", tally(2, 2)),
                ("r4.py", "f2b", tally(2, 2)),
            ],
        );
        assert_all_satisfied(&base, &cmp, &moves);
    }

    #[test]
    fn failed_regression_preserves_spare_capacity_for_smaller_regression() {
        let base = baseline_with(&[("a.py", "old_one", tally(1, 1), Some("g1"))]);
        let (_, moves) = run_moves(
            &base,
            &[
                ("a.py", "new_too_big", tally(2, 2)),
                ("b.py", "new_fits", tally(1, 1)),
            ],
        );
        assert_eq!(
            moves,
            vec![Move {
                entry: k("a.py", "old_one"),
                key: k("b.py", "new_fits"),
                sites: tally(1, 1),
            }]
        );
    }

    #[test]
    fn impossible_exact_upgrade_is_skipped_and_preserves_spare_sites() {
        let base = baseline_with(&[
            ("a.py", "old_exact", tally(1, 0), Some("g1")),
            // Existing entry allows 2 heuristic (0 exact).
            ("b.py", "upgraded", tally(2, 2), Some("g1")),
            // Existing entry allows 1 heuristic (0 exact).
            ("c.py", "same_count_exact", tally(1, 1), Some("g1")),
        ]);
        // `upgraded` now has count=3, heuristic=1 (2 exact): need_count=1 < need_exact=2.
        // `same_count_exact` now has count=1, heuristic=0 (1 exact): need_count=0, need_exact=1.
        // Neither can be satisfied by moving sites, so `d.py::new_exact` still gets `old_exact`.
        let (_, moves) = run_moves(
            &base,
            &[
                ("b.py", "upgraded", tally(3, 1)),
                ("c.py", "same_count_exact", tally(1, 0)),
                ("d.py", "new_exact", tally(1, 0)),
            ],
        );
        assert_eq!(
            moves,
            vec![Move {
                entry: k("a.py", "old_exact"),
                key: k("d.py", "new_exact"),
                sites: tally(1, 0),
            }]
        );
    }

    #[test]
    fn eighteen_function_file_rename_across_six_groups_retains_complete_pairing() {
        let mut counts = BTreeMap::new();
        let mut groups = BaselineGroups::default();
        let mut current = BTreeMap::new();
        let sizes = [6u32, 7, 8];
        for i in 0..18usize {
            let group = format!("g{}", i / 3);
            let func = format!("f{i:02}");
            let count = sizes[i % 3];
            let old_key = k("old.py", &func);
            counts.insert(old_key.clone(), tally(count, count));
            groups
                .reasons
                .entry(group.clone())
                .or_insert_with(|| format!("reason for {group}"));
            groups.of.insert(old_key, group);
            current.insert(k("new.py", &func), tally(count, count));
        }
        let base = RatchetBaseline {
            counts,
            version: BaselineVersion::V8,
            written_by: None,
            groups,
            contracts: BTreeMap::new(),
            families: Default::default(),
        };
        let cmp = base.compare(&current);
        let moves = base.moves(&cmp, &current, &|_| true, &|_| true);
        assert_all_satisfied(&base, &cmp, &moves);
    }

    #[test]
    fn large_distinct_group_search_completes_within_linear_memory_and_step_budget() {
        // 1. Solvable: 4,096 distinct 2-site groups moving 1-to-1.
        let mut counts = BTreeMap::new();
        let mut groups = BaselineGroups::default();
        let mut current = BTreeMap::new();
        for i in 0..4_096usize {
            let group = format!("g{i:04}");
            let func = format!("f{i:04}");
            let old_key = k("old.py", &func);
            counts.insert(old_key.clone(), tally(2, 2));
            groups
                .reasons
                .insert(group.clone(), format!("reason for {group}"));
            groups.of.insert(old_key, group);
            current.insert(k("new.py", &func), tally(2, 2));
        }
        let base = RatchetBaseline {
            counts,
            version: BaselineVersion::V8,
            written_by: None,
            groups,
            contracts: BTreeMap::new(),
            families: Default::default(),
        };
        let cmp = base.compare(&current);
        let moves = base.moves(&cmp, &current, &|_| true, &|_| true);
        assert_eq!(moves.len(), 4_096);

        // 2. Unsolvable DFS stress: 4,096 distinct group capacities (4096..8191), 4,097 demands of
        // 4,096 sites each. Passes sum check, fails fast passes, descends in DFS to
        // MAX_SEARCH_STEPS with zero per-depth Vec allocations, and falls back cleanly to pass 2.
        let mut counts = BTreeMap::new();
        let mut groups = BaselineGroups::default();
        let mut current = BTreeMap::new();
        for i in 0..4_096u32 {
            let group = format!("g{i:04}");
            let old_key = k("old.py", &format!("f{i:04}"));
            counts.insert(old_key.clone(), tally(4_096 + i, 4_096 + i));
            groups
                .reasons
                .insert(group.clone(), format!("reason for {group}"));
            groups.of.insert(old_key, group);
        }
        for i in 0..4_097u32 {
            current.insert(k("new.py", &format!("r{i:04}")), tally(4_096, 4_096));
        }
        let base = RatchetBaseline {
            counts,
            version: BaselineVersion::V8,
            written_by: None,
            groups,
            contracts: BTreeMap::new(),
            families: Default::default(),
        };
        let cmp = base.compare(&current);
        let moves = base.moves(&cmp, &current, &|_| true, &|_| true);
        assert_eq!(moves.len(), 4_096);
    }

    #[test]
    fn aggregate_group_capacity_handles_u32_max_plus_one_without_overflow() {
        let base = baseline_with(&[
            ("a.py", "huge", tally(u32::MAX, 0), Some("g1")),
            ("b.py", "extra", tally(1, 0), Some("g1")),
        ]);
        let (cmp, moves) = run_moves(
            &base,
            &[
                ("c.py", "take_huge", tally(u32::MAX, 0)),
                ("d.py", "take_one", tally(1, 0)),
            ],
        );
        assert_all_satisfied(&base, &cmp, &moves);
    }

    #[test]
    fn ascending_exact_spill_order_solves_fifteen_key_partition() {
        let counts_by_group = [10u32, 9, 9, 10, 18, 13, 14];
        let heur_by_group = [0u32, 0, 0, 1, 1, 1, 1];
        let demands = [8u32, 8, 7, 7, 6, 6, 5, 5, 5, 5, 5, 5, 4, 4, 3];

        // Case 1: `[0, 0, 0, 1, 1, 1, 1]` heuristic allowances (all heuristic demands, forcing
        // spill = 7 vs spill = 8 ordering to find the exact 83-site partition).
        let mut counts = BTreeMap::new();
        let mut groups = BaselineGroups::default();
        for (i, (&c, &h)) in counts_by_group.iter().zip(&heur_by_group).enumerate() {
            let group = format!("g{i}");
            let key = k("old.py", &format!("pool{i}"));
            counts.insert(key.clone(), tally(c, h));
            groups
                .reasons
                .insert(group.clone(), format!("reason for {group}"));
            groups.of.insert(key, group);
        }
        let base = RatchetBaseline {
            counts,
            version: BaselineVersion::V8,
            written_by: None,
            groups,
            contracts: BTreeMap::new(),
            families: Default::default(),
        };
        let current: BTreeMap<BaselineKey, Tally> = demands
            .iter()
            .enumerate()
            .map(|(i, &d)| (k("new.py", &format!("f{i:02}")), tally(d, d)))
            .collect();
        let cmp = base.compare(&current);
        let moves = base.moves(&cmp, &current, &|_| true, &|_| true);
        assert_all_satisfied(&base, &cmp, &moves);

        // Case 2: `[0, 0, 0, 1, 1, 1, 1]` exact allowances with 4 exact-needing demands.
        let mut counts = BTreeMap::new();
        let mut groups = BaselineGroups::default();
        for (i, (&c, &e)) in counts_by_group.iter().zip(&heur_by_group).enumerate() {
            let group = format!("g{i}");
            let key = k("old.py", &format!("pool{i}"));
            counts.insert(key.clone(), tally(c, c - e));
            groups
                .reasons
                .insert(group.clone(), format!("reason for {group}"));
            groups.of.insert(key, group);
        }
        let base = RatchetBaseline {
            counts,
            version: BaselineVersion::V8,
            written_by: None,
            groups,
            contracts: BTreeMap::new(),
            families: Default::default(),
        };
        let current: BTreeMap<BaselineKey, Tally> = demands
            .iter()
            .enumerate()
            .map(|(i, &d)| {
                let exact = u32::from(i < 4);
                (k("new.py", &format!("f{i:02}")), tally(d, d - exact))
            })
            .collect();
        let cmp = base.compare(&current);
        let moves = base.moves(&cmp, &current, &|_| true, &|_| true);
        assert_all_satisfied(&base, &cmp, &moves);
    }

    #[test]
    fn identical_three_site_groups_deduplicate_in_constant_time() {
        let mut counts = BTreeMap::new();
        let mut groups = BaselineGroups::default();
        let mut current = BTreeMap::new();
        for i in 0..3_072usize {
            let group = format!("g{i:04}");
            let old_key = k("old.py", &format!("f{i:04}"));
            counts.insert(old_key.clone(), tally(3, 3));
            groups
                .reasons
                .insert(group.clone(), format!("reason for {group}"));
            groups.of.insert(old_key, group);
        }
        for i in 0..3_073usize {
            current.insert(k("new.py", &format!("r{i:04}")), tally(2, 2));
        }
        let base = RatchetBaseline {
            counts,
            version: BaselineVersion::V8,
            written_by: None,
            groups,
            contracts: BTreeMap::new(),
            families: Default::default(),
        };
        let cmp = base.compare(&current);
        let moves = base.moves(&cmp, &current, &|_| true, &|_| true);
        assert_eq!(moves.len(), 3_072);
    }

    #[test]
    fn refills_candidates_past_first_batch_on_backtrack() {
        let mut caps: Vec<Cap> = (19..=26u64).map(|count| Cap { count, exact: 3 }).collect();
        caps.push(Cap {
            count: 27,
            exact: 2,
        });
        caps.push(Cap {
            count: 28,
            exact: 2,
        });
        let mut keys: Vec<BaselineKey> = (0..2usize)
            .map(|i| k("new.py", &format!("b{i:03}")))
            .collect();
        keys.extend((0..8usize).map(|i| k("new.py", &format!("c{i:03}"))));
        let regs: Vec<Reg<'_>> = keys
            .iter()
            .enumerate()
            .map(|(i, key)| Reg {
                key,
                need: if i < 2 {
                    Need {
                        count: 17,
                        exact: 1,
                    }
                } else {
                    Need {
                        count: 16,
                        exact: 3,
                    }
                },
                fixed: None,
            })
            .collect();
        let multi: Vec<usize> = (0..regs.len()).collect();
        let mut suffix_exact = vec![0u64; multi.len() + 1];
        for d in (0..multi.len()).rev() {
            suffix_exact[d] = suffix_exact[d + 1] + u64::from(regs[multi[d]].need.exact);
        }
        let rem_exact: u64 = caps.iter().map(|c| c.exact).sum();
        let run_len = compute_run_lengths(&multi, &regs);
        let mut assignment = vec![None; regs.len()];
        let mut search = Search {
            regs: &regs,
            multi: &multi,
            units: &[],
            suffix_exact,
            run_len,
            steps: 0,
            scratch: vec![Cap { count: 0, exact: 0 }; caps.len()],
            failed: HashSet::new(),
            cand_pool: Vec::new(),
            seen_caps: HashSet::new(),
            batch_heap: BinaryHeap::with_capacity(FRAME_BATCH_CAP),
            refills: 0,
        };

        assert!(search.run(&mut caps, rem_exact, &mut assignment));
        assert!(search.refills > 0);
        assert!(assignment.iter().all(Option::is_some));
    }

    #[test]
    fn prunes_impossible_repeated_demand_run_before_refilling() {
        let mut counts = BTreeMap::new();
        let mut groups = BaselineGroups::default();
        let mut idx = 0usize;
        let mut add_pool = |count: u32, exact: u32| {
            let group = format!("g{idx:03}");
            let key = k("old.py", &format!("p{idx:03}"));
            counts.insert(key.clone(), tally(count, count - exact));
            groups
                .reasons
                .insert(group.clone(), format!("reason for {group}"));
            groups.of.insert(key, group);
            idx += 1;
        };

        for c in 27..=42u32 {
            for e in 1..=16u32 {
                add_pool(c, e);
            }
        }
        add_pool(19, 3);
        for e in 3..=14u32 {
            add_pool(16, e);
        }
        add_pool(17, 2);

        let mut current = BTreeMap::new();
        for i in 0..256usize {
            current.insert(k("new.py", &format!("a{i:03}")), tally(27, 26));
        }
        current.insert(k("new.py", "b000"), tally(17, 16));
        for i in 0..13usize {
            current.insert(k("new.py", &format!("c{i:03}")), tally(16, 13));
        }

        let base = RatchetBaseline {
            counts,
            version: BaselineVersion::V8,
            written_by: None,
            groups,
            contracts: BTreeMap::new(),
            families: Default::default(),
        };
        let cmp = base.compare(&current);
        let moves = base.moves(&cmp, &current, &|_| true, &|_| true);
        assert_all_satisfied(&base, &cmp, &moves);
    }

    #[test]
    fn bounded_candidate_pool_capacity_stays_within_budget() {
        let group_count = 4_096usize;
        let reg_count = 8_192usize;
        let keys: Vec<BaselineKey> = (0..reg_count)
            .map(|i| k("new.py", &format!("r{i:04}")))
            .collect();
        let regs: Vec<Reg<'_>> = keys
            .iter()
            .map(|key| Reg {
                key,
                need: Need {
                    count: 4_096,
                    exact: 0,
                },
                fixed: None,
            })
            .collect();
        let multi: Vec<usize> = (0..reg_count).collect();
        let mut caps: Vec<Cap> = (0..group_count)
            .map(|i| Cap {
                count: 8_192 + i as u64,
                exact: 0,
            })
            .collect();
        let rem_exact = 0;
        let mut assignment = vec![None; reg_count];
        let run_len = compute_run_lengths(&multi, &regs);
        let mut search = Search {
            regs: &regs,
            multi: &multi,
            units: &[],
            suffix_exact: vec![0; reg_count + 1],
            run_len,
            steps: 0,
            scratch: vec![Cap { count: 0, exact: 0 }; group_count],
            failed: HashSet::new(),
            cand_pool: Vec::new(),
            seen_caps: HashSet::new(),
            batch_heap: BinaryHeap::with_capacity(FRAME_BATCH_CAP),
            refills: 0,
        };

        assert!(!search.run(&mut caps, rem_exact, &mut assignment));
        assert_eq!(search.steps, MAX_SEARCH_STEPS);
        assert!(search.cand_pool.capacity() <= MAX_SEARCH_STEPS * FRAME_BATCH_CAP);
    }

    #[test]
    fn distinct_group_run_filtering_avoids_cubic_probe_cost() {
        let mut caps = Vec::new();
        for c in 34..=65u64 {
            for e in 1..=32u64 {
                caps.push(Cap { count: c, exact: e });
            }
        }
        let keys: Vec<BaselineKey> = (0..4usize).map(|i| k("new.py", &format!("r{i}"))).collect();
        let regs: Vec<Reg<'_>> = keys
            .iter()
            .enumerate()
            .map(|(i, key)| Reg {
                key,
                need: if i < 2 {
                    Need {
                        count: 34,
                        exact: 1,
                    }
                } else {
                    Need {
                        count: 33,
                        exact: 33,
                    }
                },
                fixed: None,
            })
            .collect();
        let multi: Vec<usize> = (0..regs.len()).collect();
        let mut suffix_exact = vec![0u64; multi.len() + 1];
        for d in (0..multi.len()).rev() {
            suffix_exact[d] = suffix_exact[d + 1] + u64::from(regs[multi[d]].need.exact);
        }
        let rem_exact: u64 = caps.iter().map(|c| c.exact).sum();
        let run_len = compute_run_lengths(&multi, &regs);
        let mut assignment = vec![None; regs.len()];
        let mut search = Search {
            regs: &regs,
            multi: &multi,
            units: &[],
            suffix_exact,
            run_len,
            steps: 0,
            scratch: vec![Cap { count: 0, exact: 0 }; caps.len()],
            failed: HashSet::new(),
            cand_pool: Vec::new(),
            seen_caps: HashSet::new(),
            batch_heap: BinaryHeap::with_capacity(FRAME_BATCH_CAP),
            refills: 0,
        };

        assert!(!search.run(&mut caps, rem_exact, &mut assignment));
        assert!(
            search.refills <= 256,
            "unexpectedly high refill count: {}",
            search.refills
        );
    }

    #[test]
    fn fixed_regression_exceeding_group_falls_back_to_pass_two() {
        let base = baseline_with(&[
            ("a.py", "old_a", tally(2, 2), None),
            ("b.py", "ok_fixed", tally(1, 1), Some("g1")),
            ("b.py", "old_g1", tally(1, 1), Some("g1")),
            ("c.py", "over_fixed", tally(1, 1), Some("g2")),
            ("c.py", "old_g2", tally(1, 1), Some("g2")),
        ]);
        let (_, moves) = run_moves(
            &base,
            &[
                ("b.py", "ok_fixed", tally(2, 2)),
                ("c.py", "over_fixed", tally(4, 4)),
            ],
        );
        assert_eq!(moves.len(), 1);
        assert_eq!(moves[0].key.qualname, "ok_fixed");
    }

    #[test]
    fn exact_first_and_descending_orders_cover_fragmented_partitions() {
        let exact_base = baseline_with(&[
            ("a.py", "p0", tally(3, 1), Some("g0")),
            ("b.py", "p1", tally(2, 1), Some("g1")),
        ]);
        let (cmp, moves) = run_moves(
            &exact_base,
            &[("n.py", "a", tally(2, 2)), ("n.py", "b", tally(2, 0))],
        );
        assert_all_satisfied(&exact_base, &cmp, &moves);

        let desc_base = baseline_with(&[
            ("a.py", "p0", tally(6, 6), Some("g0")),
            ("b.py", "p1", tally(4, 4), Some("g1")),
        ]);
        let (cmp, moves) = run_moves(
            &desc_base,
            &[
                ("n.py", "a", tally(2, 2)),
                ("n.py", "b", tally(3, 3)),
                ("n.py", "c", tally(3, 3)),
                ("n.py", "d", tally(2, 2)),
            ],
        );
        assert_all_satisfied(&desc_base, &cmp, &moves);
    }

    #[test]
    fn assign_units_and_materialize_advance_past_exhausted_slots() {
        let k0 = k("a.py", "u0");
        let k1 = k("a.py", "u1");
        let exact_regs = [
            Reg {
                key: &k0,
                need: Need { count: 1, exact: 1 },
                fixed: None,
            },
            Reg {
                key: &k1,
                need: Need { count: 1, exact: 1 },
                fixed: None,
            },
        ];
        let mut caps = [Cap { count: 1, exact: 0 }, Cap { count: 1, exact: 1 }];
        let mut assignment = [None; 2];
        assert!(!assign_units(
            &mut caps,
            &[0, 1],
            &exact_regs,
            &mut assignment
        ));

        let heur_regs = [
            Reg {
                key: &k0,
                need: Need { count: 1, exact: 0 },
                fixed: None,
            },
            Reg {
                key: &k1,
                need: Need { count: 1, exact: 0 },
                fixed: None,
            },
        ];
        let mut caps = [Cap { count: 0, exact: 0 }, Cap { count: 1, exact: 1 }];
        let mut assignment = [None; 2];
        assert!(!assign_units(
            &mut caps,
            &[0, 1],
            &heur_regs,
            &mut assignment
        ));

        let spill_base = baseline_with(&[
            ("a.py", "old_h", tally(1, 1), Some("g0")),
            ("b.py", "old_e", tally(1, 0), Some("g0")),
        ]);
        let (cmp, moves) = run_moves(&spill_base, &[("n.py", "r", tally(2, 2))]);
        assert_all_satisfied(&spill_base, &cmp, &moves);
    }

    #[test]
    fn fill_batch_skips_candidate_that_leaves_insufficient_exact_sites() {
        let keys: Vec<BaselineKey> = (0..2usize).map(|i| k("n.py", &format!("r{i}"))).collect();
        let unit_key = k("n.py", "u");
        let regs = [
            Reg {
                key: &keys[0],
                need: Need { count: 2, exact: 0 },
                fixed: None,
            },
            Reg {
                key: &keys[1],
                need: Need { count: 2, exact: 2 },
                fixed: None,
            },
            Reg {
                key: &unit_key,
                need: Need { count: 1, exact: 1 },
                fixed: None,
            },
        ];
        let multi = [0usize, 1usize];
        let caps = [Cap { count: 2, exact: 2 }, Cap { count: 3, exact: 2 }];
        let mut search = Search {
            regs: &regs,
            multi: &multi,
            units: &[2],
            suffix_exact: vec![3, 3, 1],
            run_len: vec![1, 1],
            steps: 0,
            scratch: vec![Cap { count: 0, exact: 0 }; caps.len()],
            failed: HashSet::new(),
            cand_pool: Vec::new(),
            seen_caps: HashSet::new(),
            batch_heap: BinaryHeap::with_capacity(FRAME_BATCH_CAP),
            refills: 0,
        };
        assert_eq!(search.fill_batch(0, 4, &caps, None), None);
        assert_eq!(search.cand_pool, [1]);
    }
}
