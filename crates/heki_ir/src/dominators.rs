//! Dominance in a function's control flow, over its normal and exception edges: the immediate
//! dominators, and the dominator tree numbered in preorder so that the blocks a block dominates
//! are one range of numbers.

use crate::BlockId;
use crate::walk::FnShape;
use crate::walk::dominators::{UNREACHED, immediate_dominators_unmetered, preorder_intervals};
use smallvec::SmallVec;

/// The immediate dominator of each block the entry reaches over the edges `takes` admits
/// (`None` for the other blocks, the entry for itself).
pub fn immediate_dominators(
    shape: &FnShape<'_>,
    takes: impl Fn(BlockId, BlockId) -> bool,
) -> Vec<Option<BlockId>> {
    let n = shape.f.blocks.len();
    if n == 0 {
        return Vec::new();
    }
    let mut preds: Vec<SmallVec<[u32; 2]>> = vec![SmallVec::new(); n];
    for &b in shape.rpo() {
        let dst = &mut preds[b.0 as usize];
        for &p in shape.preds(b) {
            if takes(p, b) {
                dst.push(p.0);
            }
        }
    }
    immediate_dominators_unmetered(&preds)
        .into_iter()
        .map(|d| (d != UNREACHED).then_some(BlockId(d)))
        .collect()
}

/// The dominator tree of a function over all its edges, normal and exception ones, numbered
/// in preorder: the blocks a block dominates are the numbers from its own to the end of its
/// subtree. A block the entry does not reach dominates nothing and has no dominator.
pub struct DominatorTree {
    idom: Vec<Option<BlockId>>,
    /// Per block, its number and the end of its subtree (exclusive).
    subtree: Vec<Option<(u32, u32)>>,
}

/// The blocks a set of blocks dominates, as the sorted, disjoint ranges of their numbers in a
/// [`DominatorTree`].
pub struct Dominated(Vec<(u32, u32)>);

impl DominatorTree {
    pub fn of(shape: &FnShape<'_>) -> Self {
        Self::over(shape, |_, _| true)
    }

    /// [`Self::of`] over the edges `takes` admits: a block only the other edges lead to
    /// dominates nothing and has no dominator.
    pub fn over(shape: &FnShape<'_>, takes: impl Fn(BlockId, BlockId) -> bool) -> Self {
        let idom = immediate_dominators(shape, takes);
        let raw: Vec<u32> = idom.iter().map(|d| d.map_or(UNREACHED, |b| b.0)).collect();
        let (preorder, size) = preorder_intervals(&raw);
        let subtree = preorder
            .into_iter()
            .zip(size)
            .map(|(start, len)| (start != UNREACHED).then_some((start, start + len)))
            .collect();
        Self { idom, subtree }
    }

    /// Whether every path from the entry to `b` runs through `d` (`b` itself included): `false`
    /// when the entry does not reach one of them.
    pub fn dominates(&self, d: BlockId, b: BlockId) -> bool {
        match (self.subtree[d.0 as usize], self.subtree[b.0 as usize]) {
            (Some((start, end)), Some((at, _))) => start <= at && at < end,
            _ => false,
        }
    }

    /// The nearest block other than `b` that dominates it.
    pub fn strict_dominator(&self, b: BlockId) -> Option<BlockId> {
        self.idom[b.0 as usize].filter(|d| *d != b)
    }

    /// The number of `b` in preorder (`None` for a block the entry does not reach).
    pub fn number(&self, b: BlockId) -> Option<u32> {
        self.subtree[b.0 as usize].map(|(at, _)| at)
    }

    /// The nearest block that dominates both `a` and `b` (blocks the entry reaches).
    pub fn common(&self, a: BlockId, b: BlockId) -> BlockId {
        let at = self.number(b).expect("the entry reaches `b`");
        let mut d = a;
        loop {
            let (start, end) = self.subtree[d.0 as usize].expect("the entry reaches `a`");
            if start <= at && at < end {
                return d;
            }
            d = self
                .strict_dominator(d)
                .expect("the entry dominates every block it reaches");
        }
    }

    /// The blocks that one of `blocks` dominates (each of `blocks` included).
    pub fn dominated_by(&self, blocks: impl IntoIterator<Item = BlockId>) -> Dominated {
        let mut ranges: Vec<(u32, u32)> = blocks
            .into_iter()
            .filter_map(|b| self.subtree[b.0 as usize])
            .collect();
        ranges.sort_unstable();
        // Two subtrees are disjoint or one holds the other: keep the outermost ones.
        let mut outer: Vec<(u32, u32)> = Vec::with_capacity(ranges.len());
        for range in ranges {
            if outer.last().is_none_or(|last| range.0 >= last.1) {
                outer.push(range);
            }
        }
        Dominated(outer)
    }

    /// Whether `b` is among the blocks of `set`.
    pub fn contains(&self, set: &Dominated, b: BlockId) -> bool {
        self.subtree[b.0 as usize].is_some_and(|(at, _)| {
            let i = set.0.partition_point(|range| range.0 <= at);
            i > 0 && at < set.0[i - 1].1
        })
    }
}
