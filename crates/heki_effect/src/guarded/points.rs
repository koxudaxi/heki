//! The thread locks a function certainly holds at each of its instructions ([`LockPoints`]).

use super::origin::{Origin, Origins, Root};
use super::{LockKey, NAMED_LOCKS, lock_key, thread_lock};
use crate::guards::tested::edges_finding_true;
use crate::held::{self, Acquisitions, Change, HeldSet};
use crate::locks::{Acquisition, acquisition};
use crate::resolver::{Symbol, Val};
use crate::{ContractClass, Contracts};
use heki_ir::walk::{And, Budget, Facts, FnShape, Sparse, Visit, fixpoint, reach};
use heki_ir::{BlockId, Inst, InstKind, Terminator, VarId};
use rustc_hash::{FxHashMap, FxHashSet};
use std::collections::BTreeSet;
use std::rc::Rc;

/// An instruction, by its block and its index there.
type At = (BlockId, usize);

/// How an instruction takes or gives back a thread lock.
enum Step {
    /// `with lock:`, by its manager.
    Enter(VarId),
    /// An `acquire()` that waits for the lock.
    Take(VarId),
    /// `lock.acquire(timeout=1)`: the lock, and the result that says whether it was taken.
    TakeIf(VarId, VarId),
    Release(VarId),
    Exit(VarId),
}

/// The class of the thread lock `var` is. The attribute a contract names as its lock is one
/// while its type is not known (`self._lock = lock or threading.Lock()`).
fn lock_class<'a>(
    origins: &Origins<'a, '_, '_>,
    contracts: Option<&dyn Contracts>,
    var: VarId,
) -> Option<&'a str> {
    let (project, types) = (origins.tcx.project, origins.types);
    let untyped = match types.get(&var) {
        None | Some(Val::Open(_)) => true,
        // An attribute read through its class (`cls._lock`) is known by its name.
        Some(Val::Ref(name)) => matches!(project.symbol(name), Symbol::Unknown),
        Some(_) => false,
    };
    let Some(contracts) = contracts.filter(|_| untyped) else {
        return thread_lock(origins.tcx, types, var);
    };
    let read = &origins.shape.inst(origins.shape.copy_root(var))?.kind;
    if let InstKind::AttrLoad { obj, attr, .. } = read
        && let Val::Inst(owner, _) | Val::Ref(owner) | Val::Class(owner) = types.get(obj)?.closed()
        && contracts.names_lock(&ContractClass::lineage(project, owner), attr)
    {
        return Some("threading.Lock");
    }
    None
}

fn step(
    origins: &Origins<'_, '_, '_>,
    contracts: Option<&dyn Contracts>,
    kind: &InstKind,
) -> Option<Step> {
    match kind {
        InstKind::EnterWith {
            mgr,
            is_async: false,
            ..
        } => lock_class(origins, contracts, *mgr).map(|_| Step::Enter(*mgr)),
        InstKind::ExitWith { mgr, .. } => Some(Step::Exit(*mgr)),
        InstKind::MethodCall {
            dst,
            recv,
            method,
            args,
            kwargs,
            is_awaited: false,
            star_from,
            ..
        } if matches!(method.as_str(), "acquire" | "release") => {
            let class = lock_class(origins, contracts, *recv)?;
            // What the arguments of a lock class the configuration adds mean is not known.
            let taken = match class.starts_with("threading.") {
                true => {
                    let def = |v| origins.shape.inst(v);
                    acquisition(class, &def, (args, *star_from), kwargs)
                }
                false => Acquisition::Waits,
            };
            Some(match taken {
                _ if method == "release" => Step::Release(*recv),
                Acquisition::Waits => Step::Take(*recv),
                Acquisition::MayFail => Step::TakeIf(*recv, *dst),
            })
        }
        _ => None,
    }
}

/// A thread lock a function holds.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct Held {
    key: LockKey,
    /// The object the function read the lock from, and the attribute (`cache.lock`).
    of: Option<(Origin, String)>,
}

impl Held {
    fn read(origins: &Origins<'_, '_, '_>, lock: VarId) -> Rc<Self> {
        Rc::new(Self {
            key: lock_key(origins.tcx, origins.shape, origins.types, lock),
            of: origins.attribute(lock),
        })
    }

    /// Whether giving `other` back may give this lock back: not where the function read the two
    /// from different attributes or objects.
    fn may_be(&self, other: &Self) -> bool {
        let (Some((object, attr)), Some((from, name))) = (&self.of, &other.of) else {
            return self.key == other.key;
        };
        let joined = |o: &Origin| matches!(o.root, Root::Joined(_));
        attr == name && (object == from || joined(object) || joined(from))
    }
}

/// Where a function certainly holds thread locks, and which ([`Self::named_at`]).
pub struct LockPoints {
    /// The locks held while each instruction runs, the outermost first, where one is.
    held: FxHashMap<At, Vec<Rc<Held>>>,
    /// The named locks the function took itself and holds on every normal return.
    returns_holding: BTreeSet<LockKey>,
    /// The instructions that run after a `release()` of a lock the function does not take
    /// itself on every path (one its callers hold), where one is.
    released_entry: FxHashSet<At>,
}

impl LockPoints {
    /// The thread lock steps of the function of `origins`, with the locks the calls at each
    /// instruction take for it (`taken_by_call`: the callees' [`GuardFacts::returns_holding`] in
    /// its names; nothing while the callees' facts are not known), and as a lock an attribute of
    /// unknown type one of `contracts` names. One pass over the instructions after the
    /// dataflows, which keep a bit per acquisition and per lock released.
    ///
    /// [`GuardFacts::returns_holding`]: super::GuardFacts::returns_holding
    pub fn of(
        origins: &Origins<'_, '_, '_>,
        live: &crate::ownership::Live,
        contracts: Option<&dyn Contracts>,
        taken_by_call: &dyn Fn(BlockId, usize, &Inst) -> Vec<LockKey>,
    ) -> Self {
        let shape = origins.shape;
        let f = shape.f;
        let mut taken: Acquisitions<Rc<Held>> = Acquisitions::default();
        let mut changes: FxHashMap<At, Change> = FxHashMap::default();
        let mut steps: Vec<(At, Step)> = Vec::new();
        for bb in f.blocks.iter().filter(|b| live.block(b.id)) {
            for (i, inst) in bb.insts.iter().enumerate() {
                if let Some(s) = step(origins, contracts, &inst.kind) {
                    steps.push(((bb.id, i), s));
                    continue;
                }
                // One acquisition per instruction: the first lock its calls take.
                if let Some(key) = taken_by_call(bb.id, i, inst).into_iter().next() {
                    let k = taken.add(inst.span, None, Rc::new(Held { key, of: None }));
                    changes.insert((bb.id, i), Change::Take(k));
                }
            }
        }
        // The `acquire()` calls of one lock heki names are one acquisition, which a `release()`
        // gives back whichever call took it: `if not lock.acquire(blocking=False):
        // lock.acquire()` holds the lock on both paths.
        let mut acquired: FxHashMap<Rc<Held>, usize> = FxHashMap::default();
        let mut attempts: Vec<Attempt> = Vec::new();
        let results = Budget::of_function("acquire() results", f);
        for (at, s) in &steps {
            let (lock, with) = match s {
                Step::Enter(lock) => (*lock, true),
                Step::Take(lock) | Step::TakeIf(lock, _) => (*lock, false),
                Step::Release(_) | Step::Exit(_) => continue,
            };
            let held = Held::read(origins, lock);
            let span = f.block(at.0).insts[at.1].span;
            let k = match acquired.get(&held) {
                Some(k) if !with => *k,
                _ => taken.add(span, with.then_some(lock), Rc::clone(&held)),
            };
            if !with && (held.key != LockKey::Unnamed || held.of.is_some()) {
                acquired.insert(held, k);
            }
            if let Step::TakeIf(_, result) = s {
                attempts.push(Attempt {
                    at: *at,
                    acquisition: k,
                    found_true: edges_finding_true(shape, *result, &results),
                });
            } else {
                changes.insert(*at, Change::Take(k));
            }
        }
        let mut releases: Vec<(At, Rc<Held>)> = Vec::new();
        for (at, s) in &steps {
            match s {
                Step::Exit(mgr) => {
                    let span = f.block(at.0).insts[at.1].span;
                    changes.insert(*at, Change::Give(taken.exited(*mgr, span)));
                }
                Step::Release(lock) => {
                    let given = Held::read(origins, *lock);
                    changes.insert(*at, Change::Give(taken.released(|h| h.may_be(&given))));
                    releases.push((*at, given));
                }
                Step::Enter(_) | Step::Take(_) | Step::TakeIf(..) => {}
            }
        }
        let attempted = Attempted::of(shape, &taken, &attempts, &releases);
        // The `release()` of a lock the function tried to take tells nothing: the lock is held
        // where a test of the attempt says so.
        releases.retain(|(at, _)| !attempted.releases.contains(at));
        let mut held: FxHashMap<At, Vec<Rc<Held>>> = if releases.is_empty() {
            FxHashMap::default()
        } else {
            let steps = Budget::unmetered("heki_effect::guarded::released_later");
            released_later(shape, &taken, &changes, &releases, &steps)
        };
        let mut returns_holding: Option<BTreeSet<LockKey>> = None;
        if !taken.is_empty() {
            let entry = held::at_entry_by_edges(
                shape,
                HeldSet::first(0, taken.len()),
                |b, i| changes.get(&(b, i)),
                |from, to| attempted.taken.get(&(from, to)),
            );
            for (b, state) in entry.into_iter().enumerate() {
                let Some(mut state) = state else { continue };
                let bb = &f.blocks[b];
                for i in 0..bb.insts.len() {
                    let mut here: Vec<(u32, Rc<Held>)> = (state.ones())
                        .map(|k| (taken.span(k).start, Rc::clone(taken.item(k))))
                        .collect();
                    if !here.is_empty() {
                        here.sort();
                        let later = held.entry((bb.id, i)).or_default();
                        let mut ordered: Vec<Rc<Held>> = here.into_iter().map(|(_, h)| h).collect();
                        for h in std::mem::take(later) {
                            if !ordered.iter().any(|o| o.may_be(&h)) {
                                ordered.push(h);
                            }
                        }
                        *later = ordered;
                    }
                    state.apply(changes.get(&(bb.id, i)));
                }
                if matches!(bb.terminator, Terminator::Return(_)) {
                    let named: BTreeSet<LockKey> = (state.ones())
                        .map(|k| taken.item(k).key.clone())
                        .filter(|k| *k != LockKey::Unnamed)
                        .collect();
                    returns_holding = Some(match returns_holding {
                        Some(prev) => prev.intersection(&named).cloned().collect(),
                        None => named,
                    });
                }
            }
        }
        Self {
            held,
            returns_holding: returns_holding.unwrap_or_default(),
            released_entry: attempted.released_entry,
        }
    }

    /// Whether the function holds no thread lock anywhere, nor when it returns.
    pub fn is_empty(&self) -> bool {
        self.held.is_empty() && self.returns_holding.is_empty()
    }

    fn held_at(&self, b: BlockId, i: usize) -> &[Rc<Held>] {
        self.held.get(&(b, i)).map_or(&[], Vec::as_slice)
    }

    /// Whether a thread lock is certainly held while instruction `i` of block `b` runs.
    pub fn holds_at(&self, b: BlockId, i: usize) -> bool {
        !self.held_at(b, i).is_empty()
    }

    /// The attributes of the object `of` that hold a lock held while instruction `i` of block
    /// `b` runs, the outermost first, at most [`NAMED_LOCKS`] of them.
    pub(crate) fn own_at(&self, (b, i): At, of: Option<&Origin>) -> Vec<String> {
        let Some(of) = of else { return Vec::new() };
        let mut own: Vec<String> = Vec::new();
        for (object, attr) in self.held_at(b, i).iter().filter_map(|h| h.of.as_ref()) {
            if object == of && !own.contains(attr) && own.len() < NAMED_LOCKS {
                own.push(attr.clone());
            }
        }
        own
    }

    /// The named thread locks certainly held while instruction `i` of block `b` runs, the
    /// outermost first, at most [`NAMED_LOCKS`] of them.
    pub fn named_at(&self, b: BlockId, i: usize) -> Vec<LockKey> {
        (self.held_at(b, i).iter())
            .map(|h| &h.key)
            .filter(|k| k.name().is_some())
            .take(NAMED_LOCKS)
            .cloned()
            .collect()
    }

    /// Whether instruction `i` of block `b` runs after every path gave back a lock the function
    /// does not take itself: one its callers hold on entry.
    pub fn released_entry_at(&self, b: BlockId, i: usize) -> bool {
        self.released_entry.contains(&(b, i))
    }

    /// The named locks held on every normal return that the function took itself.
    pub fn returns_holding(&self) -> &BTreeSet<LockKey> {
        &self.returns_holding
    }
}

/// An `acquire()` that may fail.
struct Attempt {
    at: At,
    /// Its index in the function's acquisitions.
    acquisition: usize,
    /// The branch edges that find its result true ([`edges_finding_true`]).
    found_true: Vec<(BlockId, BlockId)>,
}

/// What the attempts of a function to take a lock and its releases come to.
#[derive(Default)]
struct Attempted {
    /// The locks each branch edge takes: those of the attempts whose result it finds true,
    /// where no path gave the lock back since the attempt (`if ok: lock.release()`, then `if
    /// ok:` again).
    taken: FxHashMap<(BlockId, BlockId), Change>,
    /// The releases of a lock some path to them tried to take and did not give back since.
    releases: FxHashSet<At>,
    /// [`LockPoints::released_entry`].
    released_entry: FxHashSet<At>,
}

impl Attempted {
    /// A forward must-dataflow with a bit per acquisition (not tried since it was given back
    /// last), one per attempt whose result is tested away from it (not given back since), both
    /// set from the entry on, and one for a release of a lock the function takes nowhere.
    fn of(
        shape: &FnShape<'_>,
        taken: &Acquisitions<Rc<Held>>,
        attempts: &[Attempt],
        releases: &[(At, Rc<Held>)],
    ) -> Self {
        let mut out = Self::default();
        let given: Vec<Vec<usize>> = (releases.iter())
            .map(|(_, lock)| taken.released(|h| h.may_be(lock)))
            .collect();
        if attempts.is_empty() && !given.iter().any(Vec::is_empty) {
            return out;
        }
        let releasing: FxHashSet<BlockId> = releases.iter().map(|((b, _), _)| *b).collect();
        let mut foreign = taken.len();
        let mut results: Vec<Vec<usize>> = vec![Vec::new(); taken.len()];
        let mut changes: FxHashMap<At, Change> = FxHashMap::default();
        let mut valid: Vec<Option<usize>> = Vec::new();
        for a in attempts {
            let away = releasing.contains(&a.at.0) || a.found_true.iter().any(|e| e.0 != a.at.0);
            let bit = away.then_some(foreign);
            foreign += usize::from(away);
            results[a.acquisition].extend(bit);
            let tried = Change::Swap(vec![a.acquisition], bit.into_iter().collect());
            changes.insert(a.at, tried);
            valid.push(bit);
        }
        for ((at, _), given) in releases.iter().zip(&given) {
            let results = given.iter().flat_map(|k| &results[*k]).copied().collect();
            changes.insert(
                *at,
                match given.is_empty() {
                    true => Change::Take(foreign),
                    false => Change::Swap(results, given.clone()),
                },
            );
        }
        let entry = held::at_entry_by_edges(
            shape,
            HeldSet::first(foreign, foreign + 1),
            |b, i| changes.get(&(b, i)),
            |_, _| None,
        );
        let mut ends: Vec<Option<HeldSet>> = Vec::new();
        for (bb, mut state) in shape.f.blocks.iter().zip(entry) {
            if let Some(state) = &mut state {
                for i in 0..bb.insts.len() {
                    let change = changes.get(&(bb.id, i));
                    if state.holds(foreign) {
                        out.released_entry.insert((bb.id, i));
                    }
                    if let Some(Change::Swap(_, given)) = change
                        && given.iter().any(|k| *k < taken.len() && !state.holds(*k))
                    {
                        out.releases.insert((bb.id, i));
                    }
                    state.apply(change);
                }
            }
            ends.push(state);
        }
        let mut found: FxHashMap<(BlockId, BlockId), Vec<usize>> = FxHashMap::default();
        for (a, valid) in attempts.iter().zip(valid) {
            for edge in &a.found_true {
                let end = ends[edge.0.0 as usize].as_ref();
                if end.is_some_and(|end| valid.is_none_or(|bit| end.holds(bit))) {
                    found.entry(*edge).or_default().push(a.acquisition);
                }
            }
        }
        out.taken = (found.into_iter())
            .map(|(edge, taken)| (edge, Change::Swap(Vec::new(), taken)))
            .collect();
        out
    }
}

/// The locks given back by `release()` on every path from each instruction of the function
/// before they are taken again: a backward must-dataflow over the blocks, exception edges
/// included, with a bit per lock released (at most 63). A block from which no path leaves the
/// function gives back nothing.
fn released_later(
    shape: &FnShape<'_>,
    taken: &Acquisitions<Rc<Held>>,
    changes: &FxHashMap<At, Change>,
    releases: &[(At, Rc<Held>)],
    budget: &Budget,
) -> FxHashMap<At, Vec<Rc<Held>>> {
    let f = shape.f;
    let mut locks: Vec<&Rc<Held>> = releases.iter().map(|(_, lock)| lock).collect();
    locks.sort();
    locks.dedup();
    locks.truncate(63);
    let bits = |of: &dyn Fn(&Held) -> bool| {
        let ones = (locks.iter().enumerate()).filter(|(_, lock)| of(lock));
        ones.fold(0u64, |bits, (b, _)| bits | (1 << b))
    };
    let full: u64 = (1u64 << locks.len()) - 1;
    let released: FxHashMap<At, u64> = (releases.iter())
        .map(|(at, given)| (*at, bits(&|lock| *lock == **given)))
        .collect();
    // Taking a lock again ends what a later release gives back of it.
    let retaken = |at: At| match changes.get(&at) {
        Some(Change::Take(k)) => bits(&|lock| lock.may_be(taken.item(*k))),
        _ => 0,
    };
    // The nodes: the blocks from which a path leaves the function, each listed after a block it
    // has an edge to, so that a first visit mostly finds its successors' facts.
    let exits = (f.blocks.iter())
        .filter(|b| matches!(b.terminator, Terminator::Return(_) | Terminator::Raise(_)))
        .map(|b| b.id);
    let mut leaving: Vec<BlockId> = Vec::new();
    // Unmetered: the walk ends, visiting every such block.
    let _ = reach(
        budget,
        exits,
        |b, out| out.extend(shape.preds(b)),
        |b| {
            leaving.push(b);
            Visit::<()>::Expand
        },
    );
    let mut node: Vec<Option<usize>> = vec![None; f.blocks.len()];
    for (i, b) in leaving.iter().enumerate() {
        node[b.0 as usize] = Some(i);
    }
    // What a block gives back from its entry on: every lock while its fact is not known yet,
    // nothing for a block from which no path leaves.
    let entry = |facts: &Facts<And>, b: BlockId| {
        node[b.0 as usize].map_or(0, |i| facts.get(i).map_or(full, |a| a.0))
    };
    // The state before each instruction of block `b`, then after its last one.
    let before = |b: BlockId, facts: &Facts<And>| -> Vec<u64> {
        let bb = f.block(b);
        let exc = bb.exc_target.map_or(full, |e| entry(facts, e));
        let succs = bb.terminator.successors();
        let after = succs.iter().fold(full, |acc, s| acc & entry(facts, *s));
        let mut state = if succs.is_empty() { 0 } else { after & exc };
        let mut out = vec![state; bb.insts.len() + 1];
        for i in (0..bb.insts.len()).rev() {
            let at = (bb.id, i);
            state = ((state & !retaken(at)) | released.get(&at).copied().unwrap_or(0)) & exc;
            out[i] = state;
        }
        out
    };
    let readers = |i: usize, out: &mut Vec<usize>| {
        out.extend((shape.preds(leaving[i]).iter()).filter_map(|p| node[p.0 as usize]));
    };
    let transfer = |i: usize, facts: &Facts<And>| {
        let b = leaving[i];
        budget.take(f.block(b).insts.len());
        Some(And(before(b, facts)[0]))
    };
    // A block is visited once, then once per fact one of the three blocks it reads (two
    // successors and the exception target) gets or bit it loses.
    let spec = Sparse {
        nodes: leaving.len(),
        readers: &readers,
        max_visits: 1 + 3 * (1 + 63),
    };
    // Unmetered and within the visit limit, the dataflow is never open.
    fixpoint(budget, spec, transfer)
        .map(|facts| {
            let mut out = FxHashMap::default();
            for &b in &leaving {
                let states = before(b, &facts);
                for (i, state) in states[..states.len() - 1].iter().enumerate() {
                    let held: Vec<Rc<Held>> = (0..locks.len())
                        .filter(|k| state & (1u64 << k) != 0)
                        .map(|k| Rc::clone(locks[k]))
                        .collect();
                    if !held.is_empty() {
                        out.insert((b, i), held);
                    }
                }
            }
            out
        })
        .open_means(FxHashMap::default())
}
