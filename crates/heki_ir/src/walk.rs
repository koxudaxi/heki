//! Bounded walks over graphs of IR ids: values, blocks, functions, and classes.
//!
//! Walks of the analyses go through these engines, so that the rules of `docs/development.md`
//! ("Analysis cost") hold by construction:
//!
//! - [`Memo`] keeps each answer per key, a node and a question: a walk through the inputs of a
//!   phi or both operands of an expression decides each node once.
//! - [`Recursion`] decides the questions of a memo written by hand, whose decisions ask each
//!   other on the native stack, a bounded depth at a time, with the answers of the whole
//!   recursion, and what it decides again on one budget of the owner.
//! - [`Closure`] joins the facts of every node a node reaches (the members of a cycle share one
//!   fact), and [`fixpoint`] joins the facts of nodes that read each other, visiting a node again
//!   only when a fact it reads grows, up to a visit limit. Neither ever replaces a fact.
//! - [`reach`] walks with a visited set, so it ends on every cycle, depth first, and
//!   [`reach_breadth_first`] nearest first.
//! - A [`Budget`] per owner (a rule run on one function, the summary of one function) bounds
//!   the steps of all the owner's walks, and the facts they keep.
//! - [`FnShape`] holds the tables of one function that walks read in place of linear scans:
//!   definitions, readers, copy roots, predecessors, reverse postorder, dominators, and loops.
//! - [`SharedMemo`] keeps answers over the project declarations across functions, replaying
//!   what deciding each one read so that the recorded dependencies stay complete.
//! - [`Metered`] holds the tables of the project-wide indexes and counts the entries each read
//!   hands out into the table's tally ([`Tallied`]), so a loop that scans a table once per item
//!   counts like a walk that takes a step per entry.
//!
//! [`Answer`] is heki's one type for an answer that is established or unknown: a walk that could
//! not decide its question (a cycle in a [`Memo`], a [`fixpoint`] past its visit limit, any walk
//! of an owner whose [`Budget`] is spent), a capacity the code does not fix, a premise nothing
//! establishes. What an unknown answer means belongs to the consumer, not to the question: a
//! missing trip count means "no rewrite" to an `OPT` rule and "unbounded loop" to `EFF102`. So
//! every use states it, with [`Answer::open_means`] or a `match`, and docs/scope.md ("When heki
//! cannot tell") holds the choices: a rewrite takes an open answer as "no rewrite", an exact report
//! as "no finding", and a heuristic report states its own choice where it reads the answer.
//!
//! `Memo`, `Recursion`, `Closure`, and `Budget` are `!Sync`: they live in their owner for one
//! analysis, never in the shared project index, which must be `Sync`.

pub mod dominators;
mod join;
mod metered;
mod shape;

pub use join::{And, BitSet, Fallible, Greatest, Join, JoinMap, KeySet, Min, Or};
pub use metered::{Counted, Entries, Metered, Tallied};
pub use shape::{Def, FnShape, Use};

use crate::IrFunction;
use rustc_hash::{FxHashMap, FxHashSet};
use serde::{Deserialize, Serialize};
use std::cell::{Cell, OnceCell, RefCell};
use std::cmp::Reverse;
use std::collections::{BinaryHeap, VecDeque};
use std::hash::Hash;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError, RwLock};
use std::time::{Duration, Instant};

// ---------------------------------------------------------------------------------- answers

/// An answer that is established ([`Self::Known`]) or unknown ([`Self::Open`]). It has no
/// default and no conversion to `Option`, so that an open answer is never read as a value by
/// accident.
#[must_use]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Answer<A> {
    Known(A),
    Open,
}

impl<A> Answer<A> {
    /// The answer, `open` standing for an open one: what this consumer acts on when the answer
    /// is unknown.
    pub fn open_means(self, open: A) -> A {
        match self {
            Self::Known(a) => a,
            Self::Open => open,
        }
    }

    pub fn is_open(&self) -> bool {
        matches!(self, Self::Open)
    }

    pub fn as_ref(&self) -> Answer<&A> {
        match self {
            Self::Known(a) => Answer::Known(a),
            Self::Open => Answer::Open,
        }
    }

    pub fn map<B>(self, f: impl FnOnce(A) -> B) -> Answer<B> {
        match self {
            Self::Known(a) => Answer::Known(f(a)),
            Self::Open => Answer::Open,
        }
    }

    /// A further question on the answer, open when either is.
    pub fn and_then<B>(self, f: impl FnOnce(A) -> Answer<B>) -> Answer<B> {
        match self {
            Self::Known(a) => f(a),
            Self::Open => Answer::Open,
        }
    }

    /// Both answers, established only when each is.
    pub fn zip<B>(self, other: Answer<B>) -> Answer<(A, B)> {
        match (self, other) {
            (Self::Known(a), Answer::Known(b)) => Answer::Known((a, b)),
            _ => Answer::Open,
        }
    }

    /// The answer over two cases (two paths, two callees), `join` combining two established
    /// ones: open when either is, since one unknown case leaves the whole unknown.
    pub fn join_with(self, other: Self, join: impl FnOnce(A, A) -> A) -> Self {
        self.zip(other).map(|(a, b)| join(a, b))
    }
}

/// The answers of every item, established only when each is.
impl<A, C: FromIterator<A>> FromIterator<Answer<A>> for Answer<C> {
    fn from_iter<I: IntoIterator<Item = Answer<A>>>(answers: I) -> Self {
        let mut open = false;
        let known = answers
            .into_iter()
            .map_while(|a| match a {
                Answer::Known(a) => Some(a),
                Answer::Open => {
                    open = true;
                    None
                }
            })
            .collect();
        if open { Self::Open } else { Self::Known(known) }
    }
}

// ----------------------------------------------------------------------------------- budget

/// The steps one owner's walks may take for one function. Once a walk needs more, the budget is
/// spent: from then on every walk of the owner answers [`Answer::Open`], and the owner reports
/// nothing for the function.
pub struct Budget {
    owner: &'static str,
    /// `None`: no limit ([`Self::unmetered`]).
    limit: Option<usize>,
    left: Cell<usize>,
    taken: Cell<usize>,
    spent: Cell<bool>,
    /// The function's qualified name and span start, kept only while [`record_steps`] is on.
    function: Option<(String, u32)>,
}

impl Budget {
    /// Steps per IR unit (a block, a phi, an instruction) of the function.
    pub const STEPS_PER_UNIT: usize = 64;
    pub const MIN_STEPS: usize = 4096;

    /// [`Self::STEPS_PER_UNIT`] per IR unit of `f`, at least [`Self::MIN_STEPS`].
    pub fn of_function(owner: &'static str, f: &IrFunction) -> Self {
        Self::new(owner, Some(Self::steps_of([f])), Some(f))
    }

    /// [`Self::of_function`] of the functions `fs` together, for a walk whose nodes are
    /// functions of one module.
    pub fn of_functions<'f>(
        owner: &'static str,
        fs: impl IntoIterator<Item = &'f IrFunction>,
    ) -> Self {
        Self::new(owner, Some(Self::steps_of(fs)), None)
    }

    fn steps_of<'f>(fs: impl IntoIterator<Item = &'f IrFunction>) -> usize {
        let units: usize = fs
            .into_iter()
            .flat_map(|f| &f.blocks)
            .map(|b| 1 + b.phis.len() + b.insts.len())
            .sum();
        (units * Self::STEPS_PER_UNIT).max(Self::MIN_STEPS)
    }

    /// `per_byte` steps per byte of `f`'s source, clamped to `min..=max`: the budgets some walks
    /// are bounded by in source bytes (the cells of lazy-initialization regions, origin steps,
    /// kept pairs), so that such a walk moved here spends exactly as it did.
    pub fn per_source_byte(
        owner: &'static str,
        f: &IrFunction,
        per_byte: usize,
        min: usize,
        max: usize,
    ) -> Self {
        let bytes = f.span.end.saturating_sub(f.span.start) as usize;
        Self::new(
            owner,
            Some(bytes.saturating_mul(per_byte).clamp(min, max)),
            Some(f),
        )
    }

    /// For walks over the project index or the declarations, which expand each node once per
    /// rule run: their cost is linear in what they walk, and a budget spent in a different order
    /// by `heki check` (every file) and by the language server (one file) would make the two
    /// disagree.
    pub fn unmetered(owner: &'static str) -> Self {
        Self::new(owner, None, None)
    }

    /// [`Self::STEPS_PER_UNIT`] per node and edge of a project graph built per check (the
    /// import graph), at least [`Self::MIN_STEPS`]. Its walks ask in the order of the graph's
    /// nodes, which `heki check` and the language server build alike, so they spend it alike.
    pub fn of_graph(owner: &'static str, units: usize) -> Self {
        Self::new(
            owner,
            Some((units.saturating_mul(Self::STEPS_PER_UNIT)).max(Self::MIN_STEPS)),
            None,
        )
    }

    fn new(owner: &'static str, limit: Option<usize>, f: Option<&IrFunction>) -> Self {
        let function = f
            .filter(|_| RECORDING.load(Ordering::Relaxed))
            .map(|f| (f.qualname.clone(), f.span.start));
        Self {
            owner,
            limit,
            left: Cell::new(limit.unwrap_or(usize::MAX)),
            taken: Cell::new(0),
            spent: Cell::new(false),
            function,
        }
    }

    /// Take `n` steps: `false` once the budget is spent, and from then on.
    pub fn take(&self, n: usize) -> bool {
        if self.spent.get() {
            return false;
        }
        self.taken.set(self.taken.get().saturating_add(n));
        if self.limit.is_none() {
            return true;
        }
        match self.left.get().checked_sub(n) {
            Some(left) => {
                self.left.set(left);
                true
            }
            None => {
                self.spent.set(true);
                false
            }
        }
    }

    /// Spend what is left: a walk that cannot go on (past the nesting guard) leaves the owner
    /// nothing to report from. An unmetered budget is spent too.
    pub fn spend(&self) {
        self.spent.set(true);
    }

    pub fn spent(&self) -> bool {
        self.spent.get()
    }

    /// Whether a take of `n` more steps would leave the budget unspent.
    pub fn fits(&self, n: usize) -> bool {
        !self.spent.get() && self.limit.is_none_or(|_| n <= self.left.get())
    }

    /// The steps taken so far, including those of the take that spent the budget.
    pub fn taken(&self) -> usize {
        self.taken.get()
    }
}

impl Drop for Budget {
    fn drop(&mut self) {
        if RECORDING.load(Ordering::Relaxed) {
            let record = StepRecord {
                owner: self.owner,
                function: self.function.as_ref().map(|(name, _)| name.clone()),
                start: self.function.as_ref().map(|(_, start)| *start),
                limit: self.limit,
                taken: self.taken.get(),
                spent: self.spent.get(),
            };
            RECORDS
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(record);
        }
    }
}

/// What [`record_steps`] keeps of one [`Budget`] when it is dropped (`heki check --walk-steps`):
/// the step counts a shape check compares across sizes, without timing noise.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct StepRecord {
    pub owner: &'static str,
    /// The function's qualified name (`None`: an unmetered budget, over a whole rule run).
    pub function: Option<String>,
    /// The start of the function's span.
    pub start: Option<u32>,
    /// `None`: unmetered.
    pub limit: Option<usize>,
    pub taken: usize,
    pub spent: bool,
}

static RECORDING: AtomicBool = AtomicBool::new(false);
static RECORDS: Mutex<Vec<StepRecord>> = Mutex::new(Vec::new());

/// Keep a [`StepRecord`] of every budget created from now on, for [`recorded_steps`].
pub fn record_steps() {
    RECORDING.store(true, Ordering::Relaxed);
}

/// The records kept so far (they are removed), with one for the tally of each metered
/// table ([`Tallied`]), sorted: the order budgets are dropped in depends on the threads.
pub fn recorded_steps() -> Vec<StepRecord> {
    let mut records = std::mem::take(&mut *RECORDS.lock().unwrap_or_else(PoisonError::into_inner));
    records.extend(metered::recorded_tallies());
    records.sort();
    records
}

// ---------------------------------------------------------------------------------- phases

/// The time one phase of a run took (`HEKI_TIMING=1 heki check`), kept by [`record_phases`]:
/// where a run spends its wall time, and how much of it runs on one thread (CPU time close to
/// the wall time).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhaseRecord {
    pub name: &'static str,
    /// How many phases were open when this one started: a phase run inside another (the index a
    /// rule builds again) is part of that one's time too.
    pub depth: usize,
    pub wall: Duration,
    /// The CPU time of the whole process (user and system, every thread) during the phase.
    /// `None` where the operating system does not tell it through `/proc`.
    pub cpu: Option<Duration>,
}

static TIMING: AtomicBool = AtomicBool::new(false);
static OPEN_PHASES: AtomicUsize = AtomicUsize::new(0);
static PHASES: Mutex<Vec<PhaseRecord>> = Mutex::new(Vec::new());

/// Keep a [`PhaseRecord`] of every [`phase`] started from now on, for [`recorded_phases`].
pub fn record_phases() {
    TIMING.store(true, Ordering::Relaxed);
}

/// The phases kept so far (they are removed), in the order they started.
pub fn recorded_phases() -> Vec<PhaseRecord> {
    std::mem::take(&mut *PHASES.lock().unwrap_or_else(PoisonError::into_inner))
}

/// One phase of a run, timed until it is dropped, when [`record_phases`] was called. Phases are
/// started on the thread that runs the passes in order, never inside a parallel pass.
#[must_use]
pub struct Phase(Option<(usize, Instant, Option<Duration>)>);

/// Start the phase `name` ([`Phase`]). Without [`record_phases`] it records nothing.
pub fn phase(name: &'static str) -> Phase {
    if !TIMING.load(Ordering::Relaxed) {
        return Phase(None);
    }
    let depth = OPEN_PHASES.fetch_add(1, Ordering::Relaxed);
    let mut phases = PHASES.lock().unwrap_or_else(PoisonError::into_inner);
    phases.push(PhaseRecord {
        name,
        depth,
        wall: Duration::ZERO,
        cpu: None,
    });
    Phase(Some((phases.len() - 1, Instant::now(), process_cpu())))
}

impl Drop for Phase {
    fn drop(&mut self) {
        let Some((at, start, cpu)) = self.0.take() else {
            return;
        };
        let wall = start.elapsed();
        let cpu = cpu
            .zip(process_cpu())
            .map(|(from, to)| to.saturating_sub(from));
        OPEN_PHASES.fetch_sub(1, Ordering::Relaxed);
        let mut phases = PHASES.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(record) = phases.get_mut(at) {
            record.wall = wall;
            record.cpu = cpu;
        }
    }
}

/// The CPU time the process has used, where `/proc/self/stat` tells it ([`cpu_of_stat`]).
fn process_cpu() -> Option<Duration> {
    cpu_of_stat(&std::fs::read_to_string("/proc/self/stat").ok()?)
}

/// The CPU time, user and system, a `/proc/<pid>/stat` line gives: fields 14 and 15, in clock
/// ticks of 10 ms (`USER_HZ`, 100 on every Linux).
fn cpu_of_stat(stat: &str) -> Option<Duration> {
    // The command name (field 2) is in parentheses and may hold spaces: count after it.
    let mut after_name = stat.rsplit_once(')')?.1.split_whitespace();
    let user: u64 = after_name.nth(11)?.parse().ok()?;
    let system: u64 = after_name.next()?.parse().ok()?;
    Some(Duration::from_millis((user + system) * 10))
}

// --------------------------------------------------------------------------------- nesting

/// How many [`Memo::ask`] calls may be nested on one thread. Deciding an answer can ask others
/// on the native stack, so a chain longer than this would overflow it; past it the walk answers
/// open and its owner's budget is spent.
pub const MAX_NESTED_ASKS: usize = 512;

thread_local! {
    static NESTED_ASKS: Cell<usize> = const { Cell::new(0) };
}

/// One level of [`NESTED_ASKS`], given back when dropped (also when the decision unwinds).
struct Nested;

impl Nested {
    fn enter() -> Option<Self> {
        NESTED_ASKS.with(|n| {
            let depth = n.get();
            (depth < MAX_NESTED_ASKS).then(|| {
                n.set(depth + 1);
                Self
            })
        })
    }
}

impl Drop for Nested {
    fn drop(&mut self) {
        NESTED_ASKS.with(|n| n.set(n.get() - 1));
    }
}

// ------------------------------------------------------------------------------------ memo

enum Slot<A> {
    Deciding,
    Known(A),
}

/// One question over keys, each answer decided once (one step). A key asked again while it is
/// being decided answers open: inside a cycle, the answers then depend on which key was asked
/// first. They are deterministic all the same, and the same in `heki check` and the language
/// server, which both analyze a whole function. A question that joins facts (a union, a may-set)
/// uses [`Closure`] or [`fixpoint`] instead, whose answers do not depend on the order.
///
/// A depth-limited question keeps the remaining depth in its key: a node first reached near the
/// limit must not answer for a caller asking it from the top. An answer is cloned on every ask
/// that finds it: keep a large one behind an `Rc`.
pub struct Memo<K, A> {
    slots: RefCell<FxHashMap<K, Slot<A>>>,
}

impl<K, A> Default for Memo<K, A> {
    fn default() -> Self {
        Self {
            slots: RefCell::default(),
        }
    }
}

impl<K: Clone + Eq + Hash, A: Clone> Memo<K, A> {
    pub fn new() -> Self {
        Self::default()
    }

    /// The answer for `key`, from `decide` the first time. `decide` may ask this memo again.
    pub fn ask(&self, budget: &Budget, key: K, decide: impl FnOnce() -> A) -> Answer<A> {
        if budget.spent() {
            return Answer::Open;
        }
        match self.slots.borrow().get(&key) {
            Some(Slot::Known(a)) => return Answer::Known(a.clone()),
            Some(Slot::Deciding) => return Answer::Open,
            None => {}
        }
        let Some(nested) = Nested::enter() else {
            budget.spend();
            return Answer::Open;
        };
        if !budget.take(1) {
            return Answer::Open;
        }
        self.slots.borrow_mut().insert(key.clone(), Slot::Deciding);
        let answer = decide();
        drop(nested);
        // An answer decided while the budget ran out may rest on open answers taken as facts.
        if budget.spent() {
            return Answer::Open;
        }
        self.slots
            .borrow_mut()
            .insert(key, Slot::Known(answer.clone()));
        Answer::Known(answer)
    }

    /// The answer decided for `key`, without deciding it: `None` while it is undecided or being
    /// decided. A walk along a chain of keys reads it to stop at the first key decided before,
    /// then asks the keys above it from the bottom up, so that a chain as long as the source
    /// never nests its asks.
    pub fn known(&self, key: &K) -> Option<A> {
        match self.slots.borrow().get(key) {
            Some(Slot::Known(a)) => Some(a.clone()),
            Some(Slot::Deciding) | None => None,
        }
    }
}

// ------------------------------------------------------------------------------- recursion

/// How many questions a [`Recursion`] decides nested on the native stack at a time.
pub const MAX_NATIVE_NESTING: usize = 64;

/// The questions of a memo whose decisions ask each other on the native stack (its owner keeps
/// the answers, and a question asked again while it is being decided reads as its mark there),
/// decided at most [`MAX_NATIVE_NESTING`] deep at a time. The depth of such a recursion follows
/// chains in the source (thousands of lists extending each other), past any thread's stack.
///
/// A question asked deeper waits: the decisions under way unwind, recording nothing and deciding
/// nothing new, and their questions stay open, marked. The waiting question is then decided
/// with the same questions open, and the open ones are asked again from the innermost, each
/// finding the answers below it recorded. Every question is so decided with the same questions
/// open and the same answers recorded as in the unbounded recursion: the answers are the
/// recursion's, also those inside a cycle, which depend on the question asked first. A decision
/// may run more than once, so it changes nothing besides the answers its owner records.
///
/// A question with many questions below it, each asked too deep, is decided again after each of
/// them, so its work counts once per such question. From the first wait of a settle on, the
/// decisions therefore take their steps from one budget of the owner, kept for every settle
/// ([`Self::replays`]), and each question asked again takes a step of it. Past it the settle
/// stops, and the questions still open keep their marks: unknown, as any answer of an owner past
/// its budget.
pub struct Recursion<Q> {
    /// The questions being decided, outermost first: those whose decisions gave way to a deeper
    /// question, then those being decided on the native stack.
    open: RefCell<Vec<Q>>,
    /// Where the questions being decided on the native stack start in `open`.
    base: Cell<usize>,
    /// The question asked too deep, while the decisions on the native stack unwind.
    waiting: Cell<Option<Q>>,
    /// Whether the outermost question is being decided.
    settling: Cell<bool>,
    /// Whether a question has waited in the settle under way.
    waited: Cell<bool>,
    /// The budget of the decisions after a wait, made at the first one.
    replays: OnceCell<Budget>,
}

impl<Q> Default for Recursion<Q> {
    fn default() -> Self {
        Self {
            open: RefCell::default(),
            base: Cell::new(0),
            waiting: Cell::new(None),
            settling: Cell::new(false),
            waited: Cell::new(false),
            replays: OnceCell::new(),
        }
    }
}

impl<Q: Copy> Recursion<Q> {
    /// Whether a question asked now, with no answer recorded, is the outermost: its owner decides
    /// it with [`Self::settle`].
    pub fn outermost(&self) -> bool {
        !self.settling.get()
    }

    /// Start deciding `q`: `false` when it is not decided now and its asker reads it as unknown,
    /// while the decisions under way unwind (`q` is then the question asked too deep, or one
    /// asked after it).
    pub fn enter(&self, q: Q) -> bool {
        if self.waiting.get().is_some() {
            return false;
        }
        let mut open = self.open.borrow_mut();
        if open.len() - self.base.get() >= MAX_NATIVE_NESTING {
            self.waiting.set(Some(q));
            return false;
        }
        open.push(q);
        true
    }

    /// End the decision entered last: `true` when its answer stands and the owner records it,
    /// `false` when it gave way to a deeper question and stays open, its mark kept.
    pub fn leave(&self) -> bool {
        if self.waiting.get().is_some() {
            return false;
        }
        self.open.borrow_mut().pop();
        true
    }

    /// The budget the owner's walks take their steps from while the decisions after a wait run,
    /// `None` before the first wait of a settle: each decision then has its own.
    pub fn replays(&self) -> Option<&Budget> {
        self.replays.get().filter(|_| self.waited.get())
    }

    /// Decide the outermost question `q`, and every question asked too deep under it, with `ask`:
    /// it asks a question as the owner does, removing its mark first when it is open. `budget`
    /// makes the owner's budget of [`Self::replays`], at the first wait.
    pub fn settle(&self, q: Q, budget: impl Fn() -> Budget, mut ask: impl FnMut(Q)) {
        self.settling.set(true);
        let mut next = Some(q);
        while let Some(q) = next {
            self.base.set(self.open.borrow().len());
            ask(q);
            next = match self.waiting.take() {
                Some(deeper) => Some(deeper),
                // `q` is decided: the innermost open question, which asked it, goes on.
                None => self.open.borrow_mut().pop(),
            };
            // Only a wait leaves a question to ask: every one from the first wait on runs again,
            // or under one that does.
            if next.is_some() {
                self.waited.set(true);
                if !self.replays.get_or_init(&budget).take(1) {
                    self.open.borrow_mut().clear();
                    break;
                }
            }
        }
        self.base.set(0);
        self.waited.set(false);
        self.settling.set(false);
    }
}

// --------------------------------------------------------------------------------- closure

/// Per node, its own fact joined with the facts of every node it reaches. The members of a cycle
/// share one fact: the one a visited-set walk from any of them finds. Each node is expanded once
/// per `Closure`, however many starts are asked, for one step and the [`Join::weight`] of its
/// own fact. A component's fact joins its members' own facts and, once each, the facts of the
/// components they reach, whose weights it takes too: the work and the memory of the facts are
/// those steps, whatever the shape of the graph.
pub struct Closure<K, S> {
    component_of: RefCell<FxHashMap<K, usize>>,
    facts: RefCell<Vec<Rc<S>>>,
}

impl<K, S> Default for Closure<K, S> {
    fn default() -> Self {
        Self {
            component_of: RefCell::default(),
            facts: RefCell::default(),
        }
    }
}

/// A node of the walk of [`Closure::ask`]: its key, its own fact, and the nodes it reaches in
/// one step. Nodes are numbered in the order the walk finds them, which is their Tarjan index.
struct Expanded<K, S> {
    key: K,
    own: S,
    next: Vec<K>,
    low: usize,
    on_stack: bool,
}

impl<K: Copy + Eq + Hash, S: Join + Default> Closure<K, S> {
    pub fn new() -> Self {
        Self::default()
    }

    /// The fact of `start`: `own` of every node it reaches, `next` listing the nodes one step
    /// from a node. Neither may ask this closure again. The members of a component share one
    /// fact, so it is handed out behind an `Rc`.
    pub fn ask(
        &self,
        budget: &Budget,
        start: K,
        mut own: impl FnMut(K) -> S,
        mut next: impl FnMut(K, &mut Vec<K>),
    ) -> Answer<Rc<S>> {
        if budget.spent() {
            return Answer::Open;
        }
        if let Some(&c) = self.component_of.borrow().get(&start) {
            return Answer::Known(Rc::clone(&self.facts.borrow()[c]));
        }
        // Iterative Tarjan: the frames hold each node of the current path and its next
        // successor; the stack holds the nodes whose component is not complete yet.
        let mut nodes: Vec<Expanded<K, S>> = Vec::new();
        let mut index: FxHashMap<K, usize> = FxHashMap::default();
        let mut stack: Vec<usize> = Vec::new();
        let mut frames: Vec<(usize, usize)> = Vec::new();
        let mut expand = |key: K, nodes: &mut Vec<Expanded<K, S>>| {
            let own = own(key);
            if !budget.take(1 + own.weight()) {
                return None;
            }
            let id = nodes.len();
            let mut successors = Vec::new();
            next(key, &mut successors);
            nodes.push(Expanded {
                key,
                own,
                next: successors,
                low: id,
                on_stack: true,
            });
            Some(id)
        };
        let Some(root) = expand(start, &mut nodes) else {
            return Answer::Open;
        };
        index.insert(start, root);
        stack.push(root);
        frames.push((root, 0));
        while let Some(&mut (v, ref mut at)) = frames.last_mut() {
            if let Some(&w) = nodes[v].next.get(*at) {
                *at += 1;
                if self.component_of.borrow().contains_key(&w) {
                    continue;
                }
                match index.get(&w) {
                    Some(&wi) => {
                        if nodes[wi].on_stack {
                            nodes[v].low = nodes[v].low.min(wi);
                        }
                    }
                    None => {
                        let Some(wi) = expand(w, &mut nodes) else {
                            return Answer::Open;
                        };
                        index.insert(w, wi);
                        stack.push(wi);
                        frames.push((wi, 0));
                    }
                }
                continue;
            }
            frames.pop();
            if let Some(&(parent, _)) = frames.last() {
                nodes[parent].low = nodes[parent].low.min(nodes[v].low);
            }
            if nodes[v].low == v && !self.complete(budget, &mut nodes, &mut stack, v) {
                return Answer::Open;
            }
        }
        let c = self.component_of.borrow()[&start];
        Answer::Known(Rc::clone(&self.facts.borrow()[c]))
    }

    /// Pop the component `root` heads off `stack` and keep its fact: the own facts of its
    /// members and the facts of the components they reach. `false` once the budget is spent.
    fn complete(
        &self,
        budget: &Budget,
        nodes: &mut [Expanded<K, S>],
        stack: &mut Vec<usize>,
        root: usize,
    ) -> bool {
        let at = stack
            .iter()
            .rposition(|&x| x == root)
            .expect("a component's root is on the stack");
        let members = stack.split_off(at);
        let mut component_of = self.component_of.borrow_mut();
        let mut facts = self.facts.borrow_mut();
        let c = facts.len();
        for &m in &members {
            nodes[m].on_stack = false;
            component_of.insert(nodes[m].key, c);
        }
        let mut reached: Vec<usize> = members
            .iter()
            .flat_map(|&m| nodes[m].next.iter().map(|w| component_of[w]))
            .filter(|&cw| cw != c)
            .collect();
        reached.sort_unstable();
        reached.dedup();
        if !budget.take(reached.iter().map(|&cw| facts[cw].weight()).sum()) {
            return false;
        }
        let mut fact = S::default();
        for &m in &members {
            fact.join(&nodes[m].own);
        }
        for &cw in &reached {
            fact.join(&facts[cw]);
        }
        facts.push(Rc::new(fact));
        true
    }
}

// ----------------------------------------------------------------------------------- reach

/// What [`reach`] does at a node it visits.
pub enum Visit<T> {
    /// Go on to the nodes one step from it.
    Expand,
    /// Go on, but not through it.
    Prune,
    /// End the walk with this answer.
    Stop(T),
}

/// Walk from `starts` (visited in their order) over `next`, each node visited once (one step),
/// depth first: the answer of the first [`Visit::Stop`], or `None` when the walk ends without
/// one.
pub fn reach<K: Copy + Eq + Hash, T>(
    budget: &Budget,
    starts: impl IntoIterator<Item = K>,
    mut next: impl FnMut(K, &mut Vec<K>),
    mut visit: impl FnMut(K) -> Visit<T>,
) -> Answer<Option<T>> {
    if budget.spent() {
        return Answer::Open;
    }
    let mut stack: Vec<K> = starts.into_iter().collect();
    stack.reverse();
    let mut seen: FxHashSet<K> = FxHashSet::default();
    let mut successors = Vec::new();
    while let Some(k) = stack.pop() {
        if !seen.insert(k) {
            continue;
        }
        if !budget.take(1) {
            return Answer::Open;
        }
        match visit(k) {
            Visit::Stop(t) => return Answer::Known(Some(t)),
            Visit::Prune => {}
            Visit::Expand => {
                successors.clear();
                next(k, &mut successors);
                stack.extend(successors.iter().rev().filter(|w| !seen.contains(w)));
            }
        }
    }
    Answer::Known(None)
}

/// [`reach`] breadth first: the nodes in the order of their distance from `starts`, each visited
/// once (one step). A node is first listed by `next` of the nearest node visited before it, so a
/// walk keeping that node's parent keeps a shortest path to it.
pub fn reach_breadth_first<K: Copy + Eq + Hash, T>(
    budget: &Budget,
    starts: impl IntoIterator<Item = K>,
    mut next: impl FnMut(K, &mut Vec<K>),
    mut visit: impl FnMut(K) -> Visit<T>,
) -> Answer<Option<T>> {
    if budget.spent() {
        return Answer::Open;
    }
    let mut seen: FxHashSet<K> = FxHashSet::default();
    let mut queue: VecDeque<K> = starts.into_iter().filter(|k| seen.insert(*k)).collect();
    let mut successors = Vec::new();
    while let Some(k) = queue.pop_front() {
        if !budget.take(1) {
            return Answer::Open;
        }
        match visit(k) {
            Visit::Stop(t) => return Answer::Known(Some(t)),
            Visit::Prune => {}
            Visit::Expand => {
                successors.clear();
                next(k, &mut successors);
                queue.extend(successors.iter().filter(|w| seen.insert(**w)));
            }
        }
    }
    Answer::Known(None)
}

// -------------------------------------------------------------------------------- fixpoint

/// The nodes `0..nodes` of a [`fixpoint`]: `readers(i, out)` lists the nodes whose transfer
/// reads the fact of `i`, and `max_visits` bounds the visits of one node (the height of the
/// facts' lattice is enough for a monotone transfer).
pub struct Sparse<'s> {
    pub nodes: usize,
    pub readers: &'s dyn Fn(usize, &mut Vec<usize>),
    pub max_visits: u32,
}

/// The facts of a [`fixpoint`], by node (`None`: no fact).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Facts<L>(Vec<Option<L>>);

impl<L> Facts<L> {
    pub fn get(&self, i: usize) -> Option<&L> {
        self.0.get(i).and_then(Option::as_ref)
    }

    pub fn into_vec(self) -> Vec<Option<L>> {
        self.0
    }
}

/// The facts of nodes `0..spec.nodes` to a fixpoint. Each node is visited once in order, then
/// again only when a fact it reads grows, the earliest pending node first; `transfer` gives a
/// node's new fact (`None`: none yet), which is joined into the one it has, never put in its
/// place. A visit takes one step and the [`Join::weight`] of the fact it joins. A
/// must-question starts from every fact and only loses facts: its `Join` is the intersection.
/// Past `max_visits` visits of one node, or past the budget, the facts are open, and no finding
/// may come from them.
pub fn fixpoint<L: Join>(
    budget: &Budget,
    spec: Sparse<'_>,
    mut transfer: impl FnMut(usize, &Facts<L>) -> Option<L>,
) -> Answer<Facts<L>> {
    if budget.spent() {
        return Answer::Open;
    }
    let mut facts = Facts((0..spec.nodes).map(|_| None).collect());
    let mut pending: BinaryHeap<Reverse<usize>> = (0..spec.nodes).map(Reverse).collect();
    let mut queued = vec![true; spec.nodes];
    let mut visits = vec![0u32; spec.nodes];
    let mut readers = Vec::new();
    while let Some(Reverse(i)) = pending.pop() {
        queued[i] = false;
        visits[i] += 1;
        if visits[i] > spec.max_visits || !budget.take(1) {
            return Answer::Open;
        }
        let Some(new) = transfer(i, &facts) else {
            continue;
        };
        if !budget.take(new.weight()) {
            return Answer::Open;
        }
        let slot = &mut facts.0[i];
        let grew = match slot {
            Some(old) => old.join(&new),
            None => {
                *slot = Some(new);
                true
            }
        };
        if !grew {
            continue;
        }
        readers.clear();
        (spec.readers)(i, &mut readers);
        for &r in &readers {
            if !std::mem::replace(&mut queued[r], true) {
                pending.push(Reverse(r));
            }
        }
    }
    // A final transfer can spend the budget and yield no fact. No later visit
    // will check the budget before the caller sees the earlier facts.
    if budget.spent() {
        return Answer::Open;
    }
    Answer::Known(facts)
}

// ------------------------------------------------------------------------------ shared memo

crate::tally! {
    /// The answers every [`SharedMemo`] hands out.
    pub SharedAnswers = "index SharedMemo answers";
}

/// What an owner of a [`SharedMemo`] records of the declarations its analyses read (the
/// project declarations record `DeclKeys` for the language server's invalidation).
pub trait ReadLog {
    type Reads;

    /// Whether an analysis is recording what it reads.
    fn recording(&self) -> bool;

    /// Run `decide` while recording, apart from what the recording read before (which it keeps
    /// recording afterwards): its answer and what it read.
    fn isolated<A>(&self, decide: impl FnOnce() -> A) -> (A, Arc<Self::Reads>);

    /// Count `reads` as read by the recording analysis.
    fn replay(&self, reads: Arc<Self::Reads>);
}

/// Answers over declarations kept across functions and rule runs, until [`Self::clear`] (with
/// the indexes they are computed from). An answer kept while recording keeps what deciding it
/// read, and every later read of it while recording replays that, so an answer read from here
/// records the same dependencies as one decided again. The only engine shared between threads.
/// Deciding an answer must not ask for itself: there is no cycle detection across threads.
#[derive(Debug)]
pub struct SharedMemo<K, A, R> {
    slots: RwLock<FxHashMap<K, Kept<A, R>>>,
}

#[derive(Debug)]
struct Kept<A, R> {
    answer: A,
    /// `None`: decided while nothing recorded.
    reads: Option<Arc<R>>,
}

impl<K, A, R> Default for SharedMemo<K, A, R> {
    fn default() -> Self {
        Self {
            slots: RwLock::default(),
        }
    }
}

impl<K: Eq + Hash, A: Clone, R> SharedMemo<K, A, R> {
    pub fn new() -> Self {
        Self::default()
    }

    /// The answer for `key`, from `decide` the first time (and again the first time `log`
    /// records, to record what it reads). Each answer counts as an entry of a table
    /// ([`SharedAnswers`]).
    pub fn ask<L: ReadLog<Reads = R>>(&self, log: &L, key: K, decide: impl FnOnce() -> A) -> A {
        <SharedAnswers as Tallied>::count(1);
        let recording = log.recording();
        let kept = self
            .slots
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&key)
            .filter(|k| !recording || k.reads.is_some())
            .map(|k| (k.answer.clone(), k.reads.clone()));
        if let Some((answer, reads)) = kept {
            if let Some(reads) = reads.filter(|_| recording) {
                log.replay(reads);
            }
            return answer;
        }
        let (answer, reads) = if recording {
            let (answer, reads) = log.isolated(decide);
            log.replay(Arc::clone(&reads));
            (answer, Some(reads))
        } else {
            (decide(), None)
        };
        self.slots
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(
                key,
                Kept {
                    answer: answer.clone(),
                    reads,
                },
            );
        answer
    }

    pub fn clear(&mut self) {
        self.slots
            .get_mut()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod phase_tests {
    use super::cpu_of_stat;
    use std::time::Duration;

    #[test]
    fn cpu_time_is_read_after_a_command_name_holding_spaces_and_parentheses() {
        let stat = "4242 (heki (x) y) R 1 2 3 4 5 6 7 8 9 10 250 75 0 0 20 0 24";
        assert_eq!(cpu_of_stat(stat), Some(Duration::from_millis(3250)));
        assert_eq!(cpu_of_stat("4242 heki R 1"), None);
        assert_eq!(cpu_of_stat("4242 (heki) R 1 2"), None);
    }
}
