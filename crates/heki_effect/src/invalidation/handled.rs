//! Changes an exception after them skips the announcement of (`MUT208`): between a write and the
//! call that announces it, a call of a project function or one the catalog knows to raise on some
//! runs, an `await`, a subscript, or a `raise` in the way of a handler of the function that takes
//! any exception, from which a normal return is reached.
//!
//! A function's flow keeps, for each point that matters, the handlers an exception may reach
//! before the function announces the change itself ([`Taken`]), up to the first project call:
//! what that call announces is only known once its callees are, so [`super::CoveredAfter`]
//! follows the handlers along the chain of the next calls during propagation and in the rule. A
//! call of an invalidator that speaks for the object is the announcement, also when it raises. A
//! helper announces on its normal returns only. Nothing is followed past a branch on a flag
//! ([`super::Flags`]), where the way taken depends on the way there.

use super::{Events, Exceptions, Invalidator, NormalFlow, backward};
use crate::handlers::{WithExit, clause_chain, with_exit};
use heki_ast::Span;
use heki_ir::walk::{Def, FnShape, Or};
use heki_ir::{BlockId, InstKind, Terminator};
use rustc_hash::{FxHashMap, FxHashSet};
use serde::{Deserialize, Serialize};

/// The most handlers of a function told apart (one bit each); an exception that goes to a later
/// one is not followed.
const MAX_HANDLERS: usize = 63;

/// The bit of [`Taken`] for a project call reached before the change is announced.
const TO_CALL: u64 = 1 << MAX_HANDLERS;

/// Where the normal flow may be left after a point, by contracts (each in one entry at most):
/// the handlers (bits, by index in [`super::FuncFlow::handlers`]) an exception may reach before the
/// function's own invalidators announce the change and before a project call runs, and
/// [`TO_CALL`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Taken(Vec<(u64, u64)>);

impl Taken {
    pub(super) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The contracts a project call is reached with before they are announced.
    pub(super) fn before_call(&self) -> u64 {
        let reaching = self.0.iter().filter(|(_, to)| to & TO_CALL != 0);
        reaching.fold(0, |all, (contracts, _)| all | contracts)
    }

    /// The handlers an exception reaches with `contract` (a bit) unannounced.
    pub(super) fn handlers_of(&self, contract: u64) -> impl Iterator<Item = u32> + '_ {
        let to = self.0.iter().find(|(c, _)| c & contract != 0);
        let to = to.map_or(0, |(_, to)| *to);
        (0..64).filter(move |h| to & !TO_CALL & 1 << h != 0)
    }

    /// The contracts an exception reaches a handler with that does not announce them, by what
    /// each handler announces.
    pub(super) fn lost(&self, announced: &[u64]) -> u64 {
        self.0.iter().fold(0, |lost, (contracts, to)| {
            let reached = (announced.iter().enumerate()).filter(|(h, _)| to & 1 << h != 0);
            reached.fold(lost, |lost, (_, announced)| lost | contracts & !announced)
        })
    }
}

/// An instruction that leaves the normal flow, or announces a change.
#[derive(Default)]
struct Step {
    at: usize,
    /// The function's invalidators called there, by index in [`Events::invalidators`].
    invalidators: Vec<usize>,
    calls_project: bool,
    raises: bool,
}

/// The handlers of one function, and what may reach them.
pub(super) struct Exits {
    /// The block each starts at.
    pub starts: Vec<BlockId>,
    /// By block: the bit of the handler its exceptions go to, 0 for none.
    to: Vec<u64>,
    steps: Vec<Vec<Step>>,
    /// By solution of the flow.
    columns: Vec<Vec<Column>>,
}

/// What some contracts, all announced by the same calls, reach unannounced ([`Taken`]).
struct Column {
    contracts: u64,
    /// By block: before each of its steps, and at its end.
    before: Vec<Vec<u64>>,
}

impl Exits {
    /// What each set of the function's invalidators of `counted` leaves to be followed. `None`
    /// where no exception is handled in the function, or past the budget.
    pub(super) fn of(
        normal: &NormalFlow<'_, '_>,
        events: &Events,
        counted: &[Vec<bool>],
        known: Exceptions<'_>,
    ) -> Option<Self> {
        let shape = normal.shape;
        let mut starts: Vec<BlockId> = Vec::new();
        let mut bits: FxHashMap<BlockId, u64> = FxHashMap::default();
        let to: Vec<u64> = (shape.f.blocks.iter())
            .map(|bb| {
                let Some(start) = handler_of(shape, bb.id, known.suppresses) else {
                    return 0;
                };
                *bits.entry(start).or_insert_with(|| {
                    if starts.len() == MAX_HANDLERS {
                        return 0;
                    }
                    starts.push(start);
                    1 << (starts.len() - 1)
                })
            })
            .collect();
        if starts.is_empty() {
            return None;
        }
        let steps = steps(shape, events, known.may_raise);
        let mut exits = Self {
            starts,
            to,
            steps,
            columns: Vec::new(),
        };
        let alike = announced_alike(&events.invalidators, normal.all);
        for counts in counted {
            // The contracts of `events.invalidators` that count, by their place there.
            let announces: Vec<u64> = (events.invalidators.iter().zip(counts))
                .map(|(i, counts)| if *counts { i.contracts } else { 0 })
                .collect();
            let columns = alike.iter().map(|c| exits.column(normal, &announces, *c));
            let columns = columns.collect::<Option<_>>()?;
            exits.columns.push(columns);
        }
        Some(exits)
    }

    fn column(
        &self,
        normal: &NormalFlow<'_, '_>,
        announces: &[u64],
        contracts: u64,
    ) -> Option<Column> {
        // What the contracts reach from before a step of block `b`, `later` from after it.
        let reaches = |b: usize, step: &Step, later: u64| {
            if (step.invalidators.iter()).any(|k| announces[*k] & contracts != 0) {
                return 0;
            }
            let onward = if step.calls_project { TO_CALL } else { later };
            onward | if step.raises { self.to[b] } else { 0 }
        };
        let start = |b: usize, end: u64| {
            (self.steps[b].iter().rev()).fold(end, |later, s| reaches(b, s, later))
        };
        let end = |b: usize, from: &dyn Fn(usize) -> u64| match &normal.succ[b] {
            _ if normal.conds.tested[b] => 0,
            Some(succ) if !succ.is_empty() => succ.iter().fold(0, |all, s| all | from(*s)),
            _ => match normal.shape.f.blocks[b].terminator {
                Terminator::Raise(_) => self.to[b],
                _ => 0,
            },
        };
        let solved = backward(normal, |b, facts| {
            Or(start(b, end(b, &|s| facts(s).map_or(0, |o: &Or| o.0))))
        });
        let from = solved.map(Some).open_means(None)?;
        let from = |b: usize| from[b].map_or(0, |o| o.0);
        let before = (0..self.steps.len())
            .map(|b| {
                let mut before = vec![end(b, &from)];
                for s in self.steps[b].iter().rev() {
                    let later = before[before.len() - 1];
                    before.push(reaches(b, s, later));
                }
                before.reverse();
                before
            })
            .collect();
        Some(Column { contracts, before })
    }

    /// Where the flow after instruction `after` of block `b` may go (`None`: from its start), in
    /// one solution.
    pub(super) fn after(&self, solution: usize, b: usize, after: Option<usize>) -> Taken {
        let step = after.map_or(0, |a| self.steps[b].partition_point(|s| s.at <= a));
        let to = (self.columns[solution].iter()).map(|c| (c.contracts, c.before[b][step]));
        Taken(to.filter(|(_, to)| *to != 0).collect())
    }
}

/// The contracts of `all`, those one set of the function's invalidator calls announces together.
fn announced_alike(invalidators: &[Invalidator], all: u64) -> Vec<u64> {
    let calls = invalidators.iter().map(|i| i.contracts);
    calls.fold(vec![all], |alike, call| {
        let split = alike.into_iter().flat_map(|c| [c & call, c & !call]);
        split.filter(|c| *c != 0).collect()
    })
}

fn steps(
    shape: &FnShape<'_>,
    events: &Events,
    may_raise: &dyn Fn(&InstKind) -> bool,
) -> Vec<Vec<Step>> {
    let mut announced: FxHashMap<(BlockId, usize), Vec<usize>> = FxHashMap::default();
    for (k, i) in events.invalidators.iter().enumerate() {
        announced.entry(i.at).or_default().push(k);
    }
    let project: FxHashSet<(BlockId, usize)> = events.calls.iter().map(|c| c.at).collect();
    let mut step = |b: BlockId, at: usize, kind: &InstKind| {
        let calls_project = project.contains(&(b, at));
        let step = Step {
            at,
            invalidators: announced.remove(&(b, at)).unwrap_or_default(),
            calls_project,
            raises: match kind {
                InstKind::Call { .. } | InstKind::MethodCall { .. } => {
                    calls_project || may_raise(kind)
                }
                // What awaiting a project call raises, the call does.
                InstKind::Await { value, .. } => !matches!(
                    shape.def(*value),
                    Def::Inst(b, i) if project.contains(&(b, i as usize))
                ),
                InstKind::SubscriptLoad { .. } => true,
                _ => false,
            },
        };
        (!step.invalidators.is_empty() || step.calls_project || step.raises).then_some(step)
    };
    (shape.f.blocks.iter())
        .map(|bb| {
            let insts = bb.insts.iter().enumerate();
            insts
                .filter_map(|(i, inst)| step(bb.id, i, &inst.kind))
                .collect()
        })
        .collect()
}

/// Where the handler of an exception block `b` raises starts: past the `with` statements none of
/// whose managers is known to suppress it.
fn handler_of(
    shape: &FnShape<'_>,
    b: BlockId,
    suppresses: &dyn Fn(&WithExit<'_>) -> bool,
) -> Option<BlockId> {
    let mut to = shape.f.block(b).exc_target?;
    // Each step goes out to an enclosing statement, so there are fewer than the blocks.
    for _ in 0..shape.f.blocks.len() {
        match with_exit(shape, to) {
            Some(exit) if !suppresses(&exit) => to = exit.onward?,
            _ => break,
        }
    }
    Some(to)
}

/// The span of the handler starting at `b`, for a report that names its line: of its clause that
/// takes any exception, where it has clauses.
pub(super) fn handler_span(shape: &FnShape<'_>, b: BlockId) -> Span {
    let (clauses, _) = clause_chain(shape, b);
    let taking = clauses.iter().find(|clause| clause.takes_any());
    let first = || shape.f.block(b).insts.first().map(|inst| inst.span);
    (taking.map(|clause| clause.span))
        .or_else(first)
        .unwrap_or_default()
}
