//! The points of a cache flow: where in a block its events, its writes, and its exceptions are.

use super::{FlowBlock, SelfAttrWrite};

/// The instruction indices of the events and writes of each block, in order.
fn marks(blocks: &[FlowBlock], writes: &[SelfAttrWrite]) -> Vec<Vec<u32>> {
    let mut marks: Vec<Vec<u32>> = (blocks.iter())
        .map(|b| b.events.iter().map(|(i, _)| *i).collect())
        .collect();
    for w in writes {
        if let Some(block) = marks.get_mut(w.block.0 as usize) {
            block.push(w.index);
        }
    }
    for block in &mut marks {
        block.sort_unstable();
    }
    marks
}

/// Keeps of the exception points of each block ([`FlowBlock::raises`]) the first of each run
/// with no event or write between them.
pub(super) fn first_raise_of_each_run(blocks: &mut [FlowBlock], writes: &[SelfAttrWrite]) {
    if blocks.iter().all(|b| b.raises.len() < 2) {
        return;
    }
    let marks = marks(blocks, writes);
    for (block, marks) in blocks.iter_mut().zip(&marks) {
        // The entry holds at `r` what the points before `r` leave: a new value only when a
        // point lies between the last kept one and `r`. Both move forward only.
        let (mut last, mut mark): (Option<u32>, usize) = (None, 0);
        block.raises.retain(|&r| {
            let keep = last.is_none_or(|l| {
                while marks.get(mark).is_some_and(|&m| m < l) {
                    mark += 1;
                }
                marks.get(mark).is_some_and(|&m| m < r)
            });
            if keep {
                last = Some(r);
            }
            keep
        });
        block.raises.shrink_to_fit();
    }
}

/// Numbers the points of each block by their order, from 0, so that an instruction that is none
/// of them moves none: the facts of a method are the same with it and without. A point right
/// after another stays so, as an instruction may raise partway there
/// ([`super::through_block`]), and between two that are apart one number is left out.
pub(super) fn number_by_order(blocks: &mut [FlowBlock], writes: &mut [SelfAttrWrite]) {
    let mut numbered = marks(blocks, writes);
    for (block, points) in blocks.iter_mut().zip(&mut numbered) {
        points.extend(&block.raises);
        points.sort_unstable();
        points.dedup();
    }
    let numbers: Vec<Vec<(u32, u32)>> = numbered.iter().map(|points| in_order(points)).collect();
    let number = |block: usize, point: &mut u32| {
        let numbers = numbers.get(block).map_or(&[][..], Vec::as_slice);
        if let Ok(at) = numbers.binary_search_by_key(point, |(index, _)| *index) {
            *point = numbers[at].1;
        }
    };
    for (b, block) in blocks.iter_mut().enumerate() {
        block.events.iter_mut().for_each(|(i, _)| number(b, i));
        block.raises.iter_mut().for_each(|i| number(b, i));
    }
    for w in writes {
        number(w.block.0 as usize, &mut w.index);
    }
}

/// Each of `points`, which are in order, with its number.
fn in_order(points: &[u32]) -> Vec<(u32, u32)> {
    let mut last: Option<(u32, u32)> = None;
    (points.iter())
        .map(|&point| {
            let number = last.map_or(0, |(before, number)| number + (point - before).min(2));
            last = Some((point, number));
            (point, number)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::in_order;

    #[test]
    fn points_keep_their_order_and_their_neighbours() {
        let numbers = |points: &[u32]| Vec::from_iter(in_order(points).iter().map(|(_, n)| *n));
        assert_eq!(numbers(&[]), [0; 0]);
        assert_eq!(numbers(&[7, 8, 12, 14, 15, 90]), [0, 1, 3, 5, 6, 8]);
        assert_eq!(numbers(&[0, 1, 5, 7, 8, 9]), [0, 1, 3, 5, 6, 7]);
    }
}
