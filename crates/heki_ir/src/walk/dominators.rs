//! Immediate dominators and dominator-tree preorder intervals over indexed directed graphs.
//!
//! Computes immediate dominators from node `0` via iterative Lengauer–Tarjan with path
//! compression (`O((V + E) log V)`), handling arbitrary reducible and irreducible graphs while
//! charging its work to the owner's [`Budget`].

use super::{Answer, Budget};

/// Sentinel for a node that node `0` does not reach.
pub const UNREACHED: u32 = u32::MAX;

/// Immediate dominator of each node in the graph of `preds` from node `0` (`idom[0] = 0`,
/// [`UNREACHED`] for nodes not reached from `0`). Returns [`Answer::Open`] if `budget` is
/// exhausted (including when already spent on an empty graph).
pub fn immediate_dominators<P: AsRef<[u32]>>(preds: &[P], budget: &Budget) -> Answer<Vec<u32>> {
    match immediate_dominators_inner(preds, Some(budget)) {
        Some(idom) => Answer::Known(idom),
        None => Answer::Open,
    }
}

/// Unmetered [`immediate_dominators`], for per-function tables whose caller holds no budget.
pub(crate) fn immediate_dominators_unmetered<P: AsRef<[u32]>>(preds: &[P]) -> Vec<u32> {
    immediate_dominators_inner(preds, None).expect("unmetered dominators never exhaust a budget")
}

fn immediate_dominators_inner<P: AsRef<[u32]>>(
    preds: &[P],
    budget: Option<&Budget>,
) -> Option<Vec<u32>> {
    if let Some(budget) = budget
        && budget.spent()
    {
        return None;
    }
    let n = preds.len();
    if n == 0 {
        return Some(Vec::new());
    }
    let total_edges: usize = preds.iter().map(|ps| ps.as_ref().len()).sum();
    if let Some(budget) = budget
        && !budget.take(n.saturating_add(total_edges))
    {
        return None;
    }

    // Build forward adjacency in CSR form from predecessor lists so DFS walks only reachable nodes.
    let mut succ_offsets = vec![0usize; n + 1];
    for ps in preds {
        for &p in ps.as_ref() {
            succ_offsets[p as usize + 1] += 1;
        }
    }
    for i in 1..=n {
        succ_offsets[i] += succ_offsets[i - 1];
    }
    let mut succ_edges = vec![0u32; total_edges];
    let mut write_pos = succ_offsets[..n].to_vec();
    for (v, ps) in preds.iter().enumerate() {
        for &p in ps.as_ref() {
            let slot = write_pos[p as usize];
            succ_edges[slot] = v as u32;
            write_pos[p as usize] = slot + 1;
        }
    }

    // Iterative DFS from node 0 assigning 1-based DFS numbers.
    let mut dfnum = vec![0u32; n];
    let mut vertex = Vec::with_capacity(n + 1);
    vertex.push(0);
    let mut dfs_parent = vec![0u32; 1];

    dfnum[0] = 1;
    vertex.push(0);
    dfs_parent.push(0);

    let mut dfs_stack: Vec<(u32, usize)> = Vec::with_capacity(n.min(64));
    dfs_stack.push((0, succ_offsets[0]));
    while let Some((u, idx)) = dfs_stack.last_mut() {
        let u = *u;
        let end = succ_offsets[u as usize + 1];
        if *idx < end {
            let v = succ_edges[*idx];
            *idx += 1;
            if dfnum[v as usize] == 0 {
                let num = vertex.len() as u32;
                dfnum[v as usize] = num;
                vertex.push(v);
                dfs_parent.push(dfnum[u as usize]);
                dfs_stack.push((v, succ_offsets[v as usize]));
            }
        } else {
            dfs_stack.pop();
        }
    }

    let r = vertex.len() - 1;
    if r == 1 {
        let mut idom = vec![UNREACHED; n];
        idom[0] = 0;
        return Some(idom);
    }

    // Lengauer–Tarjan arrays indexed by 1-based DFS number `1..=r`.
    let mut semi: Vec<u32> = (0..=r as u32).collect();
    let mut label: Vec<u32> = (0..=r as u32).collect();
    let mut ancestor = vec![0u32; r + 1];
    let mut dom = vec![0u32; r + 1];
    // Intrusive singly linked buckets: each vertex `w` enters at most one `bucket[semi[w]]`.
    let mut bucket_head = vec![0u32; r + 1];
    let mut bucket_next = vec![0u32; r + 1];
    let mut compress_stack: Vec<u32> = Vec::new();

    for w in (2..=r).rev() {
        let node = vertex[w] as usize;
        for &p_node in preds[node].as_ref() {
            let v = dfnum[p_node as usize];
            if v == 0 {
                continue;
            }
            let u = eval(
                v,
                &mut ancestor,
                &mut label,
                &semi,
                &mut compress_stack,
                budget,
            )?;
            let s = semi[u as usize];
            if s < semi[w] {
                semi[w] = s;
            }
        }

        let s = semi[w] as usize;
        bucket_next[w] = bucket_head[s];
        bucket_head[s] = w as u32;

        let p = dfs_parent[w];
        ancestor[w] = p;

        let mut v = bucket_head[p as usize];
        bucket_head[p as usize] = 0;
        while v != 0 {
            let next_v = bucket_next[v as usize];
            let u = eval(
                v,
                &mut ancestor,
                &mut label,
                &semi,
                &mut compress_stack,
                budget,
            )?;
            dom[v as usize] = if semi[u as usize] < semi[v as usize] {
                u
            } else {
                p
            };
            v = next_v;
        }
    }

    for w in 2..=r {
        if dom[w] != semi[w] {
            dom[w] = dom[dom[w] as usize];
        }
    }
    dom[1] = 1;

    let mut idom = vec![UNREACHED; n];
    idom[0] = 0;
    for w in 2..=r {
        idom[vertex[w] as usize] = vertex[dom[w] as usize];
    }
    Some(idom)
}

/// Iterative path-compressing `EVAL` for Lengauer–Tarjan: returns the vertex `u` with minimum
/// `semi[u]` on the path from `v` up to (excluding) the root of `v`'s forest tree.
fn eval(
    v: u32,
    ancestor: &mut [u32],
    label: &mut [u32],
    semi: &[u32],
    stack: &mut Vec<u32>,
    budget: Option<&Budget>,
) -> Option<u32> {
    if ancestor[v as usize] == 0 {
        return Some(v);
    }
    stack.clear();
    let mut curr = v;
    while ancestor[ancestor[curr as usize] as usize] != 0 {
        stack.push(curr);
        curr = ancestor[curr as usize];
    }
    if !stack.is_empty()
        && let Some(budget) = budget
        && !budget.take(stack.len())
    {
        return None;
    }
    while let Some(u) = stack.pop() {
        let a = ancestor[u as usize];
        if semi[label[a as usize] as usize] < semi[label[u as usize] as usize] {
            label[u as usize] = label[a as usize];
        }
        ancestor[u as usize] = ancestor[a as usize];
    }
    Some(label[v as usize])
}

/// Preorder numbers and subtree sizes of the dominator tree `idom` rooted at `0`.
///
/// Works for any node numbering (does not assume `idom[x] < x`). Unreached nodes get
/// `preorder[x] == UNREACHED` and `subtree[x] == 0`.
pub fn preorder_intervals(idom: &[u32]) -> (Vec<u32>, Vec<u32>) {
    let n = idom.len();
    if n == 0 {
        return (Vec::new(), Vec::new());
    }
    let mut preorder = vec![UNREACHED; n];
    let mut subtree = vec![0u32; n];
    debug_assert_eq!(idom[0], 0);

    let mut first_child = vec![UNREACHED; n];
    let mut next_sibling = vec![UNREACHED; n];
    for (x, &parent) in idom.iter().enumerate().skip(1) {
        if parent != UNREACHED && parent as usize != x {
            next_sibling[x] = first_child[parent as usize];
            first_child[parent as usize] = x as u32;
        }
    }

    let mut next = 0u32;
    let mut stack: Vec<(u32, bool)> = Vec::with_capacity(n.min(64));
    stack.push((0, false));
    while let Some((node, done)) = stack.pop() {
        if done {
            subtree[node as usize] = next - preorder[node as usize];
            continue;
        }
        preorder[node as usize] = next;
        next += 1;
        stack.push((node, true));
        let mut child = first_child[node as usize];
        while child != UNREACHED {
            stack.push((child, false));
            child = next_sibling[child as usize];
        }
    }
    (preorder, subtree)
}

#[cfg(test)]
mod tests {
    use super::*;
    use smallvec::{SmallVec, smallvec};

    /// Reference dominator sets via standard iterative dataflow over `0..n` from node `0`.
    fn reference_doms(preds: &[SmallVec<[u32; 2]>]) -> Vec<Option<Vec<bool>>> {
        let n = preds.len();
        if n == 0 {
            return Vec::new();
        }
        let mut succs: Vec<Vec<usize>> = vec![Vec::new(); n];
        for (v, ps) in preds.iter().enumerate() {
            for &p in ps {
                succs[p as usize].push(v);
            }
        }
        let mut reached = vec![false; n];
        let mut q = vec![0usize];
        reached[0] = true;
        while let Some(u) = q.pop() {
            for &v in &succs[u] {
                if !reached[v] {
                    reached[v] = true;
                    q.push(v);
                }
            }
        }

        let mut dom: Vec<Option<Vec<bool>>> = (0..n)
            .map(|v| {
                if !reached[v] {
                    None
                } else if v == 0 {
                    let mut s = vec![false; n];
                    s[0] = true;
                    Some(s)
                } else {
                    Some(reached.clone())
                }
            })
            .collect();

        loop {
            let mut changed = false;
            for v in 1..n {
                if !reached[v] {
                    continue;
                }
                let mut next = vec![true; n];
                for &p in &preds[v] {
                    if let Some(pd) = &dom[p as usize] {
                        for i in 0..n {
                            next[i] &= pd[i];
                        }
                    }
                }
                next[v] = true;
                if dom[v].as_ref() != Some(&next) {
                    dom[v] = Some(next);
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
        dom
    }

    fn verify_against_reference(preds: &[SmallVec<[u32; 2]>]) {
        let budget = Budget::unmetered("dominators_test");
        let ans = immediate_dominators(preds, &budget);
        assert!(!ans.is_open(), "unmetered budget returned Open");
        let idom = ans.open_means(Vec::new());
        let (preorder, subtree) = preorder_intervals(&idom);
        let ref_dom = reference_doms(preds);
        let n = preds.len();
        assert_eq!(idom.len(), n);
        for v in 0..n {
            match &ref_dom[v] {
                None => {
                    assert_eq!(idom[v], UNREACHED, "node {v} should be unreached");
                    assert_eq!(preorder[v], UNREACHED);
                    assert_eq!(subtree[v], 0);
                }
                Some(doms) => {
                    assert_ne!(idom[v], UNREACHED, "node {v} should be reached");
                    // Walk idom chain up to 0 and check it equals the reference dominator set.
                    let mut chain = vec![false; n];
                    let mut cur = v as u32;
                    for _ in 0..=n {
                        chain[cur as usize] = true;
                        if cur == 0 {
                            break;
                        }
                        cur = idom[cur as usize];
                    }
                    assert_eq!(cur, 0, "idom chain from {v} did not reach 0");
                    assert_eq!(&chain, doms, "dominators mismatch at node {v}");

                    // Check preorder intervals match dominance exactly.
                    for d in 0..n {
                        let by_interval = preorder[d] != UNREACHED
                            && (preorder[d]..preorder[d] + subtree[d]).contains(&preorder[v]);
                        assert_eq!(
                            by_interval, doms[d],
                            "interval mismatch for {d} dominating {v}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn empty_and_single_node() {
        verify_against_reference(&[]);
        verify_against_reference(&[smallvec![]]);
        verify_against_reference(&[smallvec![0]]);
    }

    #[test]
    fn chains_and_reverse_numbering() {
        // 0 -> 1 -> 2 -> 3 -> 4
        verify_against_reference(&[
            smallvec![],
            smallvec![0],
            smallvec![1],
            smallvec![2],
            smallvec![3],
        ]);
        // 0 -> 4 -> 3 -> 2 -> 1 (idom[x] > x for nodes 1..=3)
        verify_against_reference(&[
            smallvec![],
            smallvec![2],
            smallvec![3],
            smallvec![4],
            smallvec![0],
        ]);
    }

    #[test]
    fn diamonds_and_loops() {
        // Diamond: 0 -> {1, 2} -> 3
        verify_against_reference(&[smallvec![], smallvec![0], smallvec![0], smallvec![1, 2]]);
        // Loop with continue and early exits:
        // 0 -> 1 (header), 1 -> {2, 5}, 2 -> {3, 4}, 3 -> 1, 4 -> {1, 5}, 5 -> 6 (sink)
        verify_against_reference(&[
            smallvec![],
            smallvec![0, 3, 4],
            smallvec![1],
            smallvec![2],
            smallvec![2],
            smallvec![1, 4],
            smallvec![5],
        ]);
    }

    #[test]
    fn irreducible_cfgs() {
        // Classic two-entry loop: 0 -> {1, 2}, 1 <-> 2, {1, 2} -> 3
        verify_against_reference(&[
            smallvec![],
            smallvec![0, 2],
            smallvec![0, 1],
            smallvec![1, 2],
        ]);
        // Deeper irreducible cycle with side exit:
        // 0 -> {1, 2}, 1 -> 3 -> 2 -> 4 -> 1, 3 -> 5, 4 -> 5
        verify_against_reference(&[
            smallvec![],
            smallvec![0, 4],
            smallvec![0, 3],
            smallvec![1],
            smallvec![2],
            smallvec![3, 4],
        ]);
    }

    #[test]
    fn disconnected_and_dead_predecessors() {
        // Nodes 3 and 4 form an unreachable cycle with edges into reachable node 2.
        verify_against_reference(&[
            smallvec![],
            smallvec![0],
            smallvec![1, 3, 4],
            smallvec![4],
            smallvec![3],
        ]);
    }

    #[test]
    fn many_early_returns_stays_near_linear() {
        // Chain 0 -> 1 -> ... -> n-1, each node also edges to sink n.
        let n = 2_000usize;
        let mut preds: Vec<SmallVec<[u32; 2]>> = vec![SmallVec::new(); n + 1];
        for (i, slot) in preds.iter_mut().enumerate().take(n).skip(1) {
            slot.push((i - 1) as u32);
        }
        for i in 0..n {
            preds[n].push(i as u32);
        }
        let budget = Budget::of_graph("dominators_linear", n);
        let ans = immediate_dominators(&preds, &budget);
        assert!(!ans.is_open(), "expected linear budget to succeed");
        let idom = ans.open_means(Vec::new());
        assert_eq!(idom[n], 0);
        for (i, &dom) in idom.iter().enumerate().take(n).skip(1) {
            assert_eq!(dom, (i - 1) as u32);
        }
        assert!(budget.taken() < 16 * n);
    }

    #[test]
    fn exhausted_budget_returns_open_including_on_empty_graph() {
        let preds: Vec<SmallVec<[u32; 2]>> = vec![smallvec![], smallvec![0], smallvec![1]];
        let budget = Budget::of_graph("dominators_spent", 1);
        budget.spend();
        assert!(immediate_dominators(&preds, &budget).is_open());
        let empty: Vec<SmallVec<[u32; 2]>> = Vec::new();
        assert!(immediate_dominators(&empty, &budget).is_open());
    }

    #[test]
    fn compression_and_bucket_budget_exhaustion_return_open() {
        // Deep chain with cross/back edges that force non-empty path compression in both the
        // predecessor `eval` and the bucket `eval`, including `label` updates where an ancestor's
        // semidominator is strictly smaller.
        // 0 -> 1 -> 2 -> ... -> 10, plus 10 -> 4, 9 -> 3, 8 -> 2, 7 -> 1, 6 -> 10, 5 -> 9.
        let n = 11usize;
        let mut preds: Vec<SmallVec<[u32; 2]>> = vec![SmallVec::new(); n];
        for (i, slot) in preds.iter_mut().enumerate().skip(1) {
            slot.push((i - 1) as u32);
        }
        preds[4].push(10);
        preds[3].push(9);
        preds[2].push(8);
        preds[1].push(7);
        preds[10].push(6);
        preds[9].push(5);
        verify_against_reference(&preds);

        // Find exact total steps taken with a fresh budget, then test every smaller limit down
        // to `n + total_edges` so both `eval` call sites hit budget exhaustion during compression.
        let full = Budget::of_graph("dominators_compress_full", n);
        let ans = immediate_dominators(&preds, &full);
        assert!(!ans.is_open(), "expected full budget to succeed");
        let full_idom = ans.open_means(Vec::new());
        let needed = full.taken();
        let upfront = n + preds.iter().map(SmallVec::len).sum::<usize>();
        assert!(
            needed > upfront,
            "expected path compression steps beyond upfront cost"
        );
        for allow in upfront..needed {
            let tight = Budget::of_graph("dominators_compress_tight", 1);
            assert!(tight.take(Budget::MIN_STEPS - allow));
            assert!(
                immediate_dominators(&preds, &tight).is_open(),
                "expected Open with remaining budget {allow} < {needed}"
            );
        }
        let exact = Budget::of_graph("dominators_compress_exact", 1);
        assert!(exact.take(Budget::MIN_STEPS - needed));
        assert_eq!(
            immediate_dominators(&preds, &exact),
            Answer::Known(full_idom)
        );
    }
}
