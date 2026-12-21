//! Per-folder pending-dependent and retained-timer recheck bookkeeping for the LSP server.

use rustc_hash::FxHashMap;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};

/// FIFO queue of retained-timer rechecks for one workspace folder, coalescing repeated
/// invalidations and draining summary-affecting files before check-only files.
#[derive(Default)]
pub(crate) struct RecheckQueue {
    seq: u64,
    affected: VecDeque<(PathBuf, u64)>,
    affected_seq: FxHashMap<PathBuf, u64>,
    rechecked: VecDeque<(PathBuf, u64)>,
    rechecked_seq: FxHashMap<PathBuf, u64>,
}

impl RecheckQueue {
    pub(crate) fn clear(&mut self) {
        self.affected.clear();
        self.affected_seq.clear();
        self.rechecked.clear();
        self.rechecked_seq.clear();
    }

    pub(crate) fn remove(&mut self, path: &Path) -> bool {
        let a = self.affected_seq.remove(path).is_some();
        let r = self.rechecked_seq.remove(path).is_some();
        a || r
    }

    pub(crate) fn push_affected(&mut self, path: &Path) {
        if !self.affected_seq.contains_key(path) {
            self.seq += 1;
            let owned = path.to_path_buf();
            self.affected_seq.insert(owned.clone(), self.seq);
            self.affected.push_back((owned, self.seq));
        }
    }

    pub(crate) fn push_rechecked(&mut self, path: &Path) {
        if !self.rechecked_seq.contains_key(path) {
            self.seq += 1;
            let owned = path.to_path_buf();
            self.rechecked_seq.insert(owned.clone(), self.seq);
            self.rechecked.push_back((owned, self.seq));
        }
    }

    pub(crate) fn pop_affected(&mut self) -> Option<PathBuf> {
        while let Some((path, seq)) = self.affected.pop_front() {
            if self.affected_seq.get(&path) == Some(&seq) {
                self.affected_seq.remove(&path);
                self.rechecked_seq.remove(&path);
                return Some(path);
            }
        }
        None
    }

    pub(crate) fn pop_rechecked(&mut self) -> Option<PathBuf> {
        while let Some((path, seq)) = self.rechecked.pop_front() {
            if self.rechecked_seq.get(&path) == Some(&seq) {
                self.rechecked_seq.remove(&path);
                return Some(path);
            }
        }
        None
    }
}

/// Compact event graph tracking which deferred edits still have queued dependents in a folder
/// (`pending` or `rechecked`) without expanding the transitive closure on every edit.
///
/// Summary-affecting dependents (`pending`) forward their upstream edit events to the next edit's
/// dependents; check-only dependents (`rechecked`) consume their upstream events without
/// forwarding them.
#[derive(Default)]
pub(crate) struct DirtyDeps {
    source_events: FxHashMap<PathBuf, Vec<usize>>,
    pending_producers: FxHashMap<PathBuf, Vec<usize>>,
    rechecked_producers: FxHashMap<PathBuf, Vec<usize>>,
    event_children: Vec<Vec<usize>>,
    live_outputs: Vec<usize>,
}

impl DirtyDeps {
    pub(crate) fn clear(&mut self) {
        self.source_events.clear();
        self.pending_producers.clear();
        self.rechecked_producers.clear();
        self.event_children.clear();
        self.live_outputs.clear();
    }

    /// Consume queued pending and check-only slots for `path`, returning the upstream event ids
    /// that queued `path` for summary reanalysis (`pending`).
    pub(crate) fn consume(&mut self, path: &Path) -> Vec<usize> {
        let pending = self.pending_producers.remove(path).unwrap_or_default();
        for &id in &pending {
            self.live_outputs[id] -= 1;
        }
        if let Some(rechecked) = self.rechecked_producers.remove(path) {
            for id in rechecked {
                self.live_outputs[id] -= 1;
            }
        }
        pending
    }

    /// Record the outputs of a deferred edit of `path`, forwarding `inherited` summary-affecting
    /// origins to the new event.
    pub(crate) fn record(
        &mut self,
        path: &Path,
        inherited: Vec<usize>,
        affected: &[PathBuf],
        rechecked: &[PathBuf],
    ) {
        let outputs = affected.len() + rechecked.len();
        if outputs == 0 {
            if self.pending_producers.is_empty() && self.rechecked_producers.is_empty() {
                self.clear();
            }
            return;
        }
        let id = self.live_outputs.len();
        self.live_outputs.push(outputs);
        self.event_children.push(Vec::new());
        push_event(&mut self.source_events, path, id);
        for parent in inherited {
            let children = &mut self.event_children[parent];
            if children.last() != Some(&id) {
                children.push(id);
            }
        }
        for dep in affected {
            push_event(&mut self.pending_producers, dep, id);
        }
        for dep in rechecked {
            push_event(&mut self.rechecked_producers, dep, id);
        }
    }

    /// Whether any file currently queued in `pending` or `rechecked` is transitively attributable
    /// to an earlier deferred edit of `path`, removing `path`'s source entries.
    pub(crate) fn take_has_pending_from(&mut self, path: &Path) -> bool {
        let Some(mut stack) = self.source_events.remove(path) else {
            return false;
        };
        let mut visited = vec![false; self.live_outputs.len()];
        for &id in &stack {
            visited[id] = true;
        }
        while let Some(id) = stack.pop() {
            if self.live_outputs[id] > 0 {
                return true;
            }
            for &child in &self.event_children[id] {
                if !visited[child] {
                    visited[child] = true;
                    stack.push(child);
                }
            }
        }
        false
    }
}

fn push_event(map: &mut FxHashMap<PathBuf, Vec<usize>>, path: &Path, id: usize) {
    if let Some(ids) = map.get_mut(path) {
        ids.push(id);
    } else {
        map.insert(path.to_path_buf(), vec![id]);
    }
}

#[cfg(test)]
mod tests {
    use super::{DirtyDeps, RecheckQueue};
    use std::path::PathBuf;

    #[test]
    fn recheck_queue_coalesces_and_orders_affected_before_rechecked() {
        let mut q = RecheckQueue::default();
        let a = PathBuf::from("a.py");
        let b = PathBuf::from("b.py");
        let c = PathBuf::from("c.py");
        q.push_rechecked(&c);
        q.push_rechecked(&c);
        q.push_affected(&a);
        q.push_affected(&b);
        q.push_affected(&a);
        assert!(q.remove(&a));
        // Re-enqueue `a` after removing it: the stale front entry must be skipped so `b` pops first.
        q.push_affected(&a);
        assert_eq!(q.pop_affected(), Some(b));
        assert_eq!(q.pop_affected(), Some(a));
        assert_eq!(q.pop_affected(), None);
        assert!(q.remove(&c));
        q.push_rechecked(&c);
        assert_eq!(q.pop_rechecked(), Some(c));
        assert_eq!(q.pop_rechecked(), None);
    }

    #[test]
    fn dirty_deps_forwards_pending_but_not_rechecked() {
        let mut deps = DirtyDeps::default();
        let leaf = PathBuf::from("leaf.py");
        let mid = PathBuf::from("mid.py");
        let top = PathBuf::from("top.py");

        // Summary-affecting chain: leaf -> mid -> top.
        let inherited = deps.consume(&leaf);
        deps.record(&leaf, inherited, std::slice::from_ref(&mid), &[]);
        let inherited = deps.consume(&mid);
        deps.record(&mid, inherited, &[], std::slice::from_ref(&top));
        assert!(deps.take_has_pending_from(&leaf));

        // Check-only origin: leaf ->(rechecked) mid; independent edit of mid -> top must NOT
        // attribute `top` back to `leaf`.
        deps.clear();
        let inherited = deps.consume(&leaf);
        deps.record(&leaf, inherited, &[], std::slice::from_ref(&mid));
        let inherited = deps.consume(&mid);
        deps.record(&mid, inherited, &[], std::slice::from_ref(&top));
        assert!(!deps.take_has_pending_from(&leaf));
        assert!(deps.take_has_pending_from(&mid));
    }

    #[test]
    fn dirty_deps_handles_overlapping_fanout_without_quadratic_cloning() {
        let mut deps = DirtyDeps::default();
        let mods: Vec<PathBuf> = (0..120)
            .map(|i| PathBuf::from(format!("m{i}.py")))
            .collect();
        for m in &mods {
            let inherited = deps.consume(m);
            deps.record(m, inherited, &mods, &[]);
        }
        assert!(deps.take_has_pending_from(&mods[0]));
        for m in &mods {
            deps.consume(m);
        }
        assert!(!deps.take_has_pending_from(&mods[1]));
        // Recording an empty outcome after all pending work is consumed reclaims completed events.
        deps.record(&mods[0], Vec::new(), &[], &[]);
        assert!(deps.live_outputs.is_empty());
        assert!(deps.event_children.is_empty());
    }
}
