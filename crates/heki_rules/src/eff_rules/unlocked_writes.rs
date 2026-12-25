//! `EFF117` (`unlocked-write-of-guarded-state`, heuristic): shared state that a writer changes
//! holding a thread lock, changed here holding none, in code a thread heki resolves can run.
//!
//! The state and the locks are those of [`heki_effect::guarded`]. A write counts as made holding
//! a lock where the function holds one ([`LockPoints::named_at`], with the locks its callees
//! return holding), and where every call of the function is made holding one, up to
//! [`CALLER_DEPTH`] calls above it ([`GuardedView::entry_held`]): a generator expression made, or
//! a lambda called, inside `with lock:` runs holding the lock. A method of a base class also
//! counts as holding one against the writes of a subclass when every call that may run it on an
//! instance of that subclass is made holding one ([`GuardedView::held_on`]), for a write binding
//! or deleting the attribute: the two writes meet only on such an instance. Writes made only
//! while an object is built (constructors and the functions only they call before a thread
//! start, [`CallOf::after_start`]) or in a child process after a fork, and writes in test code,
//! neither count as holding a lock nor are reported.
//!
//! A thread entry is a project function handed to a catalog API running it on another thread
//! (`threading.Thread(target=f)`, `asyncio.to_thread(f)`, a thread pool's `submit`), or the
//! `run` method of a `threading.Thread` subclass; the functions it reaches over project calls
//! can run on that thread. The report needs the unlocked writer or a locked writer to be one.
//! A thread runs only after it is started, so an unlocked write in a function no thread runs,
//! before every start of the threads that run the locked writer, all made in that function
//! ([`GuardedView::started_in`], [`AfterStarts`]), meets none of them.
//!
//! Two writes meet only where two runs of their functions can overlap ([`Runs`]): on threads of
//! two entries, on a thread and outside every thread, or on two threads of one entry unless it
//! has at most one live thread for the state ([`GuardedView::single`]), and only where one can
//! lose the other's update ([`guarded::may_lose_update`]).

use crate::mut_rules::{CALLER_DEPTH, HeldLock, LockedCall, MethodsRun, every_call_holds};
use crate::{CheckContext, ModuleUnit, SitesBySpan, project};
use heki_diagnostics::Diagnostic;
use heki_effect::guarded::origin::Origins;
use heki_effect::guarded::{
    self, After, AfterStarts, Conditions, FoundDead, LockKey, LockPoints, OneThread, SelfBinding,
    StateKey, StateWrite, WriteKind, Written,
};
use heki_effect::{
    Asker, CallSite, FuncKey, ProjectDecls, ProjectIndex, TypeCtx, UnawaitedHandoff,
    anchors_call_site, code_kind, ownership,
};
use heki_env::TestFiles;
use heki_ir::walk::{Budget, Closure, FnShape, Join};
use heki_ir::{BlockId, Inst, InstKind, IrFunction, VarId};
use heki_kb::{EffectiveEcosystemKb, OffloadsTo, RunsOn};
use rustc_hash::{FxHashMap, FxHashSet};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::rc::Rc;

/// The names of the methods that build an object before anything else holds it.
const CONSTRUCTORS: &[&str] = &["__init__", "__new__", "__post_init__", "__init_subclass__"];

/// The qualified name of a module's body.
const MODULE_BODY: &str = "<module>";

/// A write of a state made holding a named lock, outside construction and tests.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Guard {
    pub writer: FuncKey,
    pub lock: LockKey,
    pub kind: WriteKind,
    pub written: Written,
    pub span: heki_ast::Span,
}

/// A guard without its place, with the threads that can run its writer
/// ([`GuardedView::unplaced_guards`]).
type UnplacedGuard<'v> = (&'v FuncKey, &'v LockKey, WriteKind, &'v Written, Runs);

/// The thread entries whose threads can run a function ([`Runs::threads`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Threads {
    #[default]
    None,
    One(FuncKey),
    Many,
}

/// Whether a function runs on a thread no entry heki resolves starts ([`Runs::off`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Off {
    /// Never: no call heki sees runs it so.
    #[default]
    None,
    /// Only in another process: handed to a process (`multiprocessing.Process(target=f)`, a
    /// process pool's `submit`), which runs it on copies sharing no memory with this one.
    Child,
    /// Only while an object is built: called on `self` in code that runs only then, before
    /// every thread start there.
    Setup,
    /// On a main thread, at any time: no project code calls it, or such code does.
    Main,
}

/// Which threads can run a function ([`GuardedView::runs`]), joined over its calls: a thread
/// entry runs on its own threads, a function handed to a process in that process, a function no
/// project code calls on a main thread, and a call runs its callee where the caller runs, except
/// a call on `self` made while the object is built and before a thread start there, which shares
/// nothing yet.
#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Runs {
    pub threads: Threads,
    pub off: Off,
}

impl Runs {
    /// The runs of a function heki finds no thread for: on a main thread.
    const MAIN: Self = Self {
        threads: Threads::None,
        off: Off::Main,
    };

    fn threaded(&self) -> bool {
        self.threads != Threads::None
    }
}

/// How many live threads of an entry there are at most one of ([`GuardedView::single`]).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Single {
    /// In the process: one start in a module body, or a start that finds the thread a global
    /// holds not alive.
    Process,
    /// For each object: one start in a constructor, or a start that finds the thread an
    /// attribute of the instance holds not alive, of a method bound to that instance.
    Object,
    /// For each instance of this `threading.Thread` subclass, whose `run` the entry is.
    Instance(String),
}

/// What an attribute a lock guards holds, for the writes that change it in place
/// ([`GuardedView::holds`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Holds {
    /// An object the instance makes: the methods bind it through `self` only to objects they
    /// make, and the class body does not bind it before a constructor does.
    Own,
    /// Possibly an object handed in (a parameter, a global), which other objects can hold.
    Handed,
    /// As [`Self::Handed`], but never `None`: the methods bind it through `self` only to objects
    /// they make and values they keep from being `None` ([`guarded::SelfBinding::Set`]), and the
    /// class body does not bind it before a constructor does.
    NeverNone,
    /// The class's: its body binds the name, and no constructor binds it through `self`, so
    /// `self.<name>` reads the object every instance shares.
    Class,
}

/// What `EFF117` reads of the whole project ([`Self::of`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GuardedView {
    /// Each state a writer changes holding a named lock, with those writes, sorted.
    pub guards: BTreeMap<StateKey, Vec<Guard>>,
    /// The functions whose runs are not [`Runs::MAIN`]: those a thread heki resolves can run, and
    /// those no main thread runs.
    pub runs: BTreeMap<FuncKey, Runs>,
    /// The thread entries with at most one live thread, for the states [`Single`] says.
    pub single: BTreeMap<FuncKey, Single>,
    /// What each guarded attribute of an instance holds, when not [`Holds::Handed`].
    pub holds: BTreeMap<StateKey, Holds>,
    /// The threaded functions whose threads heki knows every making of, each with the innermost
    /// function scope making all those threads ([`started_in`]), which starts them there or
    /// later. The others are absent.
    pub started_in: BTreeMap<FuncKey, FuncKey>,
    /// The functions every call of which is made holding a thread lock, up to [`CALLER_DEPTH`]
    /// calls above; no thread entry is one.
    pub entry_held: BTreeSet<FuncKey>,
    /// Methods of the project bases of classes with a guarded attribute, not in
    /// [`Self::entry_held`], each with those classes on whose instances every call of the method
    /// is made holding a thread lock, up to [`CALLER_DEPTH`] calls above ([`held_on`]).
    pub held_on: BTreeMap<FuncKey, BTreeSet<String>>,
    /// The after-fork handlers, and the functions only they and the constructors call, up to
    /// [`CALLER_DEPTH`] calls above; the constructors themselves are known by name
    /// ([`Self::is_setup_only`]) and not kept, as most functions of a project with classes.
    setup_only: BTreeSet<FuncKey>,
    /// The functions running only while objects are built or after a fork, and those making a
    /// thread ([`Self::started_in`]), that call a method of their `self` starting a thread, each
    /// with those calls: what they write after one is shared, and a thread they make may start
    /// there. A thread another object's construction starts (`self.journal = Journal()`) is not
    /// handed this object by that.
    start_calls: BTreeMap<FuncKey, BTreeSet<heki_ast::Span>>,
    /// The functions starting a thread themselves, each with its starts
    /// ([`guarded::GuardFacts::thread_starts`]): a start of an object loaded from a state counts
    /// where a call making one thread object keeps it there ([`guarded::holds_thread`]).
    thread_starts: BTreeMap<FuncKey, BTreeSet<heki_ast::Span>>,
    /// The guarded attributes of instances by name, each with the classes writing it.
    by_attr: BTreeMap<String, Lineage>,
}

/// The classes that hold something under one attribute name. Those related to another class
/// (in its MRO, or holding it in theirs) are found from its MRO and an index of the MROs of the
/// classes held, so an unrelated class is never read: an attribute name many unrelated classes
/// share costs one MRO per class, not one per class and state.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Lineage {
    classes: BTreeSet<String>,
    /// Each class in the MRO of one of `classes`, with those of `classes` whose MRO holds it.
    below: BTreeMap<String, Vec<String>>,
}

impl Lineage {
    fn new(decls: &ProjectDecls, classes: impl IntoIterator<Item = String>) -> Self {
        let classes: BTreeSet<String> = classes.into_iter().collect();
        let mut below: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for class in &classes {
            for base in decls.mro_of(class) {
                below.entry(base).or_default().push(class.clone());
            }
        }
        Self { classes, below }
    }

    /// The classes of `self` in `mro`, the MRO of `class`, or holding `class` in theirs, sorted.
    fn related(&self, class: &str, mro: &[String]) -> BTreeSet<&String> {
        let bases = mro.iter().filter_map(|base| self.classes.get(base));
        let subclasses = self.below.get(class).into_iter().flatten();
        bases.chain(subclasses).collect()
    }
}

/// Whether a call runs its project callees in another process (a process pool's worker), on
/// copies of the caller's state, not where the caller runs: its handoff makes them functions of
/// that process ([`Off::Child`]).
fn in_another_process(site: &CallSite) -> bool {
    site.runner.on_worker() && site.offloads_to == OffloadsTo::Process
}

/// Whether handing the function to a thread runs its body: a coroutine function or a generator
/// function only creates the object.
fn runs_body(index: &ProjectIndex, f: &FuncKey) -> bool {
    index
        .summary(f)
        .is_none_or(|s| !s.is_async && !s.is_generator)
}

/// Whether the function is a constructor, by its name.
fn is_constructor(f: &FuncKey) -> bool {
    CONSTRUCTORS.contains(&f.qualname.rsplit('.').next().unwrap_or_default())
}

impl GuardedView {
    /// The view of the project at `root`, whose files are classified by their paths below it
    /// (`tests`: the test files its pytest settings name).
    pub fn of(index: &ProjectIndex, decls: &ProjectDecls, root: &Path, tests: &TestFiles) -> Self {
        // Without a write made holding a lock nothing is guarded, and nothing is reported.
        let writes_locked = (index.files().values())
            .flat_map(|file| file.functions.values())
            .any(|s| {
                s.guarded
                    .as_ref()
                    .is_some_and(|g| !g.locked_writes.is_empty())
            });
        if !writes_locked {
            return Self::default();
        }
        let mut callers: FxHashMap<&FuncKey, Vec<CallOf<'_>>> = FxHashMap::default();
        let mut entries: FxHashSet<&FuncKey> = FxHashSet::default();
        let mut forks: FxHashSet<&FuncKey> = FxHashSet::default();
        // The functions handed to a process, which runs them on copies of the parent's state.
        let mut children: FxHashSet<&FuncKey> = FxHashSet::default();
        // Each thread entry with where its threads are made, and how many each making makes.
        let mut starts: FxHashMap<&FuncKey, Starts> = FxHashMap::default();
        let mut made: FxHashMap<&FuncKey, Vec<Option<OneStart<'_>>>> = FxHashMap::default();
        // The project functions each function calls, and those handing one to a thread.
        let mut callees: FxHashMap<&FuncKey, Vec<&FuncKey>> = FxHashMap::default();
        // The states a call making one thread object keeps it in.
        let mut kept: Vec<&StateKey> = Vec::new();
        for file in index.files().values() {
            for site in (file.call_sites.iter()).filter(|site| !in_another_process(site)) {
                let calls = callees.entry(&site.caller).or_default();
                calls.extend(site.project_callees().iter().map(|bc| &bc.callee));
            }
            for (caller, handoffs) in file.unawaited_handoffs() {
                for handoff in handoffs {
                    match handoff.runs_on {
                        Some(RunsOn::Thread) => {
                            let one = one_start(index, caller, handoff);
                            kept.extend(
                                (handoff.one_thread.as_deref()).and_then(|t| t.kept_in.as_ref()),
                            );
                            for c in handoff.callees.iter().filter(|c| runs_body(index, c)) {
                                entries.insert(c);
                                (starts.entry(c).or_default()).join(&Starts::In(caller.clone()));
                                made.entry(c).or_default().push(one.clone());
                            }
                        }
                        Some(RunsOn::ForkChild) => forks.extend(&handoff.callees),
                        Some(RunsOn::Process) => children
                            .extend((handoff.callees.iter()).filter(|c| runs_body(index, c))),
                        None => {}
                    }
                }
            }
            for key in file.functions.keys() {
                if let Some(class) = key.qualname.strip_suffix(".run") {
                    let fqn = format!("{}.{class}", key.module);
                    if decls.mro_of(&fqn).iter().any(|c| c == "threading.Thread")
                        && runs_body(index, key)
                    {
                        // heki does not know where the thread object is started.
                        entries.insert(key);
                        starts.insert(key, Starts::Unknown);
                        made.entry(key).or_default().push(Some(OneStart {
                            single: Single::Instance(fqn),
                            tested: None,
                        }));
                    }
                }
            }
        }
        let holds_thread = |state: &StateKey| {
            guarded::holds_thread(state, kept.iter().copied(), &|c| decls.mro_of(c))
        };
        let mut thread_starts: BTreeMap<FuncKey, BTreeSet<heki_ast::Span>> = BTreeMap::new();
        let mut starters: FxHashSet<&FuncKey> = FxHashSet::default();
        for (key, s) in index.files().values().flat_map(|file| &file.functions) {
            let own = (s.guarded.iter().flat_map(|g| &g.thread_starts))
                .filter(|t| t.state.as_ref().is_none_or(holds_thread))
                .map(|t| t.span);
            let own: BTreeSet<heki_ast::Span> = own.collect();
            if !own.is_empty() {
                starters.insert(key);
                thread_starts.insert(key.clone(), own);
            }
        }
        // Index walks expand each function once per run: counted, never limited.
        let steps = Budget::unmetered("heki_rules::eff_rules::unlocked_writes::GuardedView");
        let starts_thread = starts_thread(&callees, &starters, &steps);
        for file in index.files().values() {
            for site in (file.call_sites.iter()).filter(|site| !in_another_process(site)) {
                let after_start = match site.after.as_deref() {
                    None => false,
                    Some(After::Start) => true,
                    Some(After::Calls { calls, started }) => {
                        started.iter().any(holds_thread)
                            || calls.iter().any(|&i| {
                                (file.call_sites.get(i as usize)).is_none_or(|before| {
                                    (before.project_callees().iter())
                                        .any(|bc| starts_thread(&bc.callee))
                                })
                            })
                    }
                };
                let caller_is_method =
                    (index.summary(&site.caller)).is_some_and(|s| s.owner_class_qualname.is_some());
                for bc in site.project_callees() {
                    callers.entry(&bc.callee).or_default().push(CallOf {
                        call: LockedCall {
                            caller: &site.caller,
                            held: site.locks.thread(),
                            locks: site.held_locks.as_deref().unwrap_or_default(),
                            passes_self: guarded::passes_own_self(caller_is_method, bc),
                        },
                        on_self: site.recv_is_self,
                        after_start,
                    });
                }
            }
        }
        let is_setup = |f: &FuncKey| forks.contains(f) || is_constructor(f);
        let setup = Walk {
            setup: &is_setup,
            entries: &entries,
        };
        let (setup_callers, held_callers) = (
            setup.by_callers(&callers, &steps),
            every_call_holds(&callers, &entries, HeldLock::Any, &steps),
        );
        let (mut setup_only, mut entry_held) = (BTreeSet::new(), BTreeSet::new());
        for file in index.files().values() {
            for f in file.functions.keys() {
                steps.take(1);
                if !is_constructor(f) && setup.answers(f, &setup_callers) {
                    setup_only.insert(f.clone());
                }
                if held_callers.contains(f) {
                    entry_held.insert(f.clone());
                }
            }
        }
        let functions = index
            .files()
            .values()
            .flat_map(|file| file.functions.keys());
        let built = |f: &FuncKey| is_constructor(f) || setup_only.contains(f);
        let (runs, started_in) =
            started_in(functions, (&starts, &children), &callers, &built, &steps);
        let scopes: FxHashSet<&FuncKey> = started_in.values().collect();
        let mut start_calls: BTreeMap<FuncKey, BTreeSet<heki_ast::Span>> = BTreeMap::new();
        for site in index.files().values().flat_map(|file| &file.call_sites) {
            if site.recv_is_self
                && (built(&site.caller) || scopes.contains(&site.caller))
                && (site.project_callees().iter()).any(|bc| starts_thread(&bc.callee))
            {
                (start_calls.entry(site.caller.clone()).or_default()).insert(site.span);
            }
        }
        let single = (made.into_iter())
            .filter_map(|(entry, made)| Some((entry.clone(), single(made)?)))
            .collect();
        let mut guards: BTreeMap<StateKey, Vec<Guard>> = BTreeMap::new();
        let conditions = Conditions::of(index);
        for file in index.files().values() {
            let mut rel_path = None;
            for (key, s) in &file.functions {
                let Some(facts) = s.guarded.as_ref().filter(|g| !g.locked_writes.is_empty()) else {
                    continue;
                };
                if is_constructor(key) || setup_only.contains(key) {
                    continue;
                }
                let rel_path = rel_path.get_or_insert_with(|| project::rel_posix(&file.path, root));
                if code_kind::is_test_module(rel_path, tests) {
                    continue;
                }
                for w in &facts.locked_writes {
                    // The report names the outermost lock, a condition by the lock it is made on.
                    let class = match &w.state {
                        StateKey::Attr { class, .. } => Some(class.clone()),
                        StateKey::Global(_) | StateKey::Process(_) => guarded::defining_class(key),
                    };
                    let lock = conditions.lock_of(decls, class.as_deref(), &w.locks[0]);
                    guards.entry(w.state.clone()).or_default().push(Guard {
                        writer: key.clone(),
                        lock,
                        kind: w.kind,
                        written: w.written.clone(),
                        span: w.span,
                    });
                }
            }
        }
        for g in guards.values_mut() {
            g.sort();
        }
        let held_on = held_on(
            index,
            decls,
            &guards,
            &callers,
            &entries,
            &entry_held,
            &steps,
        );
        let mut classes_of: BTreeMap<&str, Vec<String>> = BTreeMap::new();
        for state in guards.keys() {
            if let StateKey::Attr { class, attr } = state {
                classes_of.entry(attr).or_default().push(class.clone());
            }
        }
        let by_attr: BTreeMap<String, Lineage> = (classes_of.into_iter())
            .map(|(attr, classes)| (attr.to_owned(), Lineage::new(decls, classes)))
            .collect();
        let holds = holds(index, decls, &by_attr, &guards);
        Self {
            guards,
            runs,
            single,
            holds,
            started_in,
            entry_held,
            held_on,
            setup_only,
            start_calls,
            thread_starts,
            by_attr,
        }
    }

    /// The spans of the thread starts `key` or a scope nested in it makes
    /// ([`Self::thread_starts`]), and of its calls of a method of its `self` starting one
    /// ([`Self::start_calls`]).
    fn starts_in(&self, key: &FuncKey) -> Vec<heki_ast::Span> {
        (self.thread_starts.iter())
            .filter(|(scope, _)| encloses(key, scope))
            .flat_map(|(_, spans)| spans.iter().copied())
            .chain(self.start_calls.get(key).into_iter().flatten().copied())
            .collect()
    }

    /// Whether the function runs only while objects are built or after a fork.
    pub fn is_setup_only(&self, key: &FuncKey) -> bool {
        is_constructor(key) || self.setup_only.contains(key)
    }

    /// Which threads can run `f`.
    pub fn runs(&self, f: &FuncKey) -> Runs {
        self.runs.get(f).cloned().unwrap_or(Runs::MAIN)
    }

    /// Whether a run of a function (`f`) and one of another (`g`), writing `state`, can overlap:
    /// on threads of two entries, on a thread and on a main thread, or on two threads of one
    /// entry unless it has at most one live thread for the state ([`Self::single`]). Runs only on
    /// main threads, or only while objects are built, are not told apart from one thread.
    fn overlap(
        &self,
        decls: &ProjectDecls,
        (f, g): (&Runs, &Runs),
        state: &StateKey,
        both_change: bool,
    ) -> bool {
        let threads = match (&f.threads, &g.threads) {
            (Threads::None, _) | (_, Threads::None) => false,
            (Threads::One(a), Threads::One(b)) => {
                a != b || !self.single_for(decls, a, state, both_change)
            }
            _ => true,
        };
        threads || (f.threaded() && g.off == Off::Main) || (f.off == Off::Main && g.threaded())
    }

    /// Whether two writes changing in place the object `state` holds (`both_change`) can meet
    /// on it from two instances: unless the instance makes it ([`Holds::Own`]), the class or the
    /// code that handed it in can share it.
    fn instances_share(&self, state: &StateKey, both_change: bool) -> bool {
        both_change && self.holds.get(state).copied().unwrap_or(Holds::Handed) != Holds::Own
    }

    /// Whether the entry has at most one live thread writing `state`: in the process for any
    /// state, or for each object for an attribute, under the premise that threads started for
    /// two objects write two instances; for each instance of a `threading.Thread` subclass, for
    /// an attribute of that instance. Two writes changing in place the object an attribute holds
    /// (`both_change`) meet on that object, which every instance shares when it is the class's
    /// ([`Holds::Class`]), and two thread objects share when it is handed to both: for such
    /// writes, the run of a `threading.Thread` subclass needs an object the instance makes
    /// ([`Holds::Own`]), and another start one that is not the class's.
    fn single_for(
        &self,
        decls: &ProjectDecls,
        entry: &FuncKey,
        state: &StateKey,
        both_change: bool,
    ) -> bool {
        let holds = self.holds.get(state).copied().unwrap_or(Holds::Handed);
        match (self.single.get(entry), state) {
            (Some(Single::Process), _) => true,
            (Some(Single::Object), StateKey::Attr { .. }) => !both_change || holds != Holds::Class,
            (Some(Single::Instance(own)), StateKey::Attr { class, .. }) => {
                (decls.mro_of(class).contains(own) || decls.mro_of(own).contains(class))
                    && (!both_change || holds == Holds::Own)
            }
            _ => false,
        }
    }

    /// The functions whose membership in a set of `self` and `other` differs, whose runs
    /// differ, and those a thread of an entry whose [`Self::single`] differs runs.
    pub fn moved_functions<'v>(&'v self, other: &'v Self) -> impl Iterator<Item = &'v FuncKey> {
        let diff = |a: &'v BTreeSet<FuncKey>, b: &'v BTreeSet<FuncKey>| a.symmetric_difference(b);
        let runs = |a: &'v Self, b: &'v Self| {
            (a.runs.iter())
                .filter(|(f, runs)| b.runs.get(*f) != Some(*runs))
                .map(|(f, _)| f)
        };
        let single = |a: &'v Self, b: &'v Self| {
            let changed: BTreeSet<&FuncKey> = (a.single.iter())
                .filter(|(e, single)| b.single.get(*e) != Some(*single))
                .map(|(e, _)| e)
                .collect();
            (a.runs.iter())
                .filter(move |(_, runs)| matches!(&runs.threads, Threads::One(e) if changed.contains(e)))
                .map(|(f, _)| f)
        };
        let held_on = |a: &'v Self, b: &'v Self| {
            (a.held_on.iter())
                .filter(|(f, classes)| b.held_on.get(*f) != Some(*classes))
                .map(|(f, _)| f)
        };
        let start_calls = |a: &'v Self, b: &'v Self| {
            let changed = |of: fn(&'v Self) -> &'v BTreeMap<FuncKey, BTreeSet<heki_ast::Span>>| {
                (of(a).iter())
                    .filter(move |(f, calls)| of(b).get(*f) != Some(*calls))
                    .map(|(f, _)| f)
            };
            changed(|v| &v.start_calls).chain(changed(|v| &v.thread_starts))
        };
        // A write is judged against the scope a guarding writer's threads are made in, in that
        // scope's module.
        let scopes = |a: &'v Self, b: &'v Self| {
            (a.started_in.iter())
                .filter(|(f, scope)| b.started_in.get(*f) != Some(*scope))
                .map(|(_, scope)| scope)
        };
        runs(self, other)
            .chain(runs(other, self))
            .chain(single(self, other))
            .chain(single(other, self))
            .chain(scopes(self, other))
            .chain(scopes(other, self))
            .chain(diff(&self.entry_held, &other.entry_held))
            .chain(diff(&self.setup_only, &other.setup_only))
            .chain(held_on(self, other))
            .chain(held_on(other, self))
            .chain(start_calls(self, other))
            .chain(start_calls(other, self))
    }

    /// Whether what a write in any file is reported against differs between `self` and `other`
    /// ([`Self::unplaced_guards`]), or what a guarded attribute holds ([`Self::holds`]).
    pub fn guards_differ(&self, other: &Self) -> bool {
        self.unplaced_guards() != other.unplaced_guards() || self.holds != other.holds
    }

    /// The states guarded, each with its writers, their locks and kinds of write, and which
    /// threads can run them (a write is reported only against a writer whose runs can overlap
    /// its own): what a write in any file is reported against, but where.
    fn unplaced_guards(&self) -> BTreeMap<&StateKey, BTreeSet<UnplacedGuard<'_>>> {
        (self.guards.iter())
            .map(|(state, guards)| {
                let writes = guards
                    .iter()
                    .map(|g| (&g.writer, &g.lock, g.kind, &g.written, self.runs(&g.writer)));
                (state, writes.collect())
            })
            .collect()
    }

    /// Whether every call of `f` that may run a write of `kind` in it where it meets a write of
    /// `state` holds a thread lock, up to [`CALLER_DEPTH`] calls above. A method of a base held
    /// on the instances of `state`'s class ([`Self::held_on`]) answers only for a write that
    /// binds or deletes the attribute, which is the instance's own: a change in place changes the
    /// container the attribute holds, which instances of other classes can share (a class
    /// attribute of the base, `items: list[int] = []`, or a value handed to each of them).
    fn entry_held_for(&self, f: &FuncKey, kind: WriteKind, state: &StateKey) -> bool {
        self.entry_held.contains(f)
            || (kind == WriteKind::Assigns
                && matches!(state, StateKey::Attr { class, .. }
                    if self.held_on.get(f).is_some_and(|classes| classes.contains(class))))
    }

    /// The last names of the states guarded: an attribute's, a global's, and for a piece of
    /// the process, those of the catalog's symbols that write one.
    fn state_names<'s>(&'s self, kb: &'s EffectiveEcosystemKb) -> FxHashSet<&'s str> {
        let last = |fqn: &'s str| fqn.rsplit('.').next().unwrap_or(fqn);
        let mut names = FxHashSet::default();
        for state in self.guards.keys() {
            match state {
                StateKey::Attr { attr, .. } => names.insert(attr.as_str()),
                StateKey::Global(fqn) => names.insert(last(fqn)),
                StateKey::Process(_) => {
                    let writers = (kb.entries.values())
                        .filter(|e| e.process_state().is_some() || e.environment_write().is_some());
                    names.extend(writers.map(|e| last(&e.symbol)));
                    continue;
                }
            };
        }
        names
    }

    /// The guarding writes of `state`, each with the state it writes: of the same name, and for
    /// an attribute of an instance, written by a method of the same class, a base, or a subclass.
    fn guards_of<'v>(
        &'v self,
        decls: &ProjectDecls,
        state: &StateKey,
    ) -> Vec<(&'v StateKey, &'v Guard)> {
        match state {
            StateKey::Global(_) | StateKey::Process(_) => {
                (self.guards.get_key_value(state).into_iter())
                    .flat_map(|(state, guards)| guards.iter().map(move |g| (state, g)))
                    .collect()
            }
            StateKey::Attr { class, attr } => {
                let related =
                    (self.by_attr.get(attr)).map(|c| c.related(class, &decls.mro_of(class)));
                (related.into_iter().flatten())
                    .flat_map(|c| {
                        let state = StateKey::Attr {
                            class: c.clone(),
                            attr: attr.clone(),
                        };
                        (self.guards.get_key_value(&state).into_iter())
                            .flat_map(|(state, guards)| guards.iter().map(move |g| (state, g)))
                    })
                    .collect()
            }
        }
    }
}

/// The bindings of an attribute by the class of the method: whether it is a constructor, and
/// the weakest of what the bindings there hold.
type Bindings = BTreeMap<String, Vec<(bool, SelfBinding)>>;

/// [`GuardedView::holds`]: for each guarded attribute of an instance, from the bindings the
/// methods of its class, its bases, and its subclasses make through `self`
/// ([`guarded::GuardFacts::self_stores`]), and the names the class bodies along its MRO bind.
fn holds(
    index: &ProjectIndex,
    decls: &ProjectDecls,
    by_attr: &BTreeMap<String, Lineage>,
    guards: &BTreeMap<StateKey, Vec<Guard>>,
) -> BTreeMap<StateKey, Holds> {
    // Each guarded attribute's bindings.
    let mut stored: FxHashMap<&str, Bindings> = FxHashMap::default();
    for file in index.files().values() {
        for (key, s) in &file.functions {
            let Some(facts) = s.guarded.as_ref() else {
                continue;
            };
            let Some((class, _)) = key.qualname.rsplit_once('.') else {
                continue;
            };
            for (attr, &binding) in &facts.self_stores {
                if let Some((attr, _)) = by_attr.get_key_value(attr) {
                    let class = format!("{}.{class}", key.module);
                    (stored.entry(attr).or_default().entry(class).or_default())
                        .push((is_constructor(key), binding));
                }
            }
        }
    }
    let mut stores = FxHashMap::default();
    for (attr, by_class) in stored {
        let lineage = Lineage::new(decls, by_class.keys().cloned());
        stores.insert(attr, (by_class, lineage));
    }
    let mut out = BTreeMap::new();
    for state in guards.keys() {
        let StateKey::Attr { class, attr } = state else {
            continue;
        };
        let mro = decls.mro_of(class);
        let stores: Vec<(&String, bool, SelfBinding)> = (stores.get(attr.as_str()).into_iter())
            .flat_map(|(by_class, lineage)| {
                (lineage.related(class, &mro).into_iter()).flat_map(|c| {
                    (by_class[c].iter()).map(move |&(ctor, binding)| (c, ctor, binding))
                })
            })
            .collect();
        let in_constructor =
            (stores.iter()).any(|(c, constructor, _)| *constructor && mro.contains(c));
        let in_body = mro.iter().any(|c| {
            (decls.class_decl(c))
                .is_some_and(|d| d.body_attrs.binary_search_by(|a| (**a).cmp(attr)).is_ok())
        });
        let weakest = stores.iter().map(|&(.., binding)| binding).min();
        let holds = if in_body && !in_constructor {
            Holds::Class
        } else if weakest == Some(SelfBinding::Made) {
            Holds::Own
        } else if weakest == Some(SelfBinding::Set) {
            Holds::NeverNone
        } else {
            continue;
        };
        out.insert(state.clone(), holds);
    }
    out
}

/// The innermost function scope holding both `a` and `b`, whose names nest a scope as
/// `<function>.<locals>.<name>`: `None` when they share none.
fn common_scope(a: &FuncKey, b: &FuncKey) -> Option<FuncKey> {
    const NESTED: &str = ".<locals>.";
    if a.module != b.module {
        return None;
    }
    let shared = (a.qualname.split(NESTED).zip(b.qualname.split(NESTED)))
        .take_while(|(x, y)| x == y)
        .count();
    (shared > 0).then(|| FuncKey {
        module: a.module.clone(),
        qualname: a
            .qualname
            .split(NESTED)
            .take(shared)
            .collect::<Vec<_>>()
            .join(NESTED),
    })
}

/// Whether `inner` is the function `outer` or a scope nested in it: code there runs only after
/// `outer` made it.
fn encloses(outer: &FuncKey, inner: &FuncKey) -> bool {
    outer.module == inner.module
        && (inner.qualname.strip_prefix(outer.qualname.as_str()))
            .is_some_and(|rest| rest.is_empty() || rest.starts_with(".<locals>."))
}

/// Where the threads reaching a function are made ([`started_in`]): none reaches it, all are made
/// in one function scope or the scopes nested in it, or heki does not know.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
enum Starts {
    #[default]
    NoThread,
    In(FuncKey),
    Unknown,
}

impl Join for Starts {
    fn join(&mut self, other: &Self) -> bool {
        let joined = match (&*self, other) {
            (s, Self::NoThread) => s.clone(),
            (Self::NoThread, s) => s.clone(),
            (Self::In(a), Self::In(b)) => common_scope(a, b).map_or(Self::Unknown, Self::In),
            _ => Self::Unknown,
        };
        let grew = joined != *self;
        *self = joined;
        grew
    }
}

/// What the walk up the callers of a function finds ([`started_in`]): where the threads reaching
/// it start, and which threads run it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Reached {
    starts: Starts,
    runs: Runs,
}

impl Join for Reached {
    fn join(&mut self, other: &Self) -> bool {
        let threads = match (&self.runs.threads, &other.runs.threads) {
            (t, Threads::None) | (Threads::None, t) => t.clone(),
            (Threads::One(a), Threads::One(b)) if a == b => Threads::One(a.clone()),
            _ => Threads::Many,
        };
        let off = self.runs.off.max(other.runs.off);
        let grew = self.starts.join(&other.starts)
            | (threads != self.runs.threads)
            | (off != self.runs.off);
        self.runs = Runs { threads, off };
        grew
    }
}

/// [`GuardedView::runs`] and [`GuardedView::started_in`]: for each function, the [`Runs`] and
/// the starts of every thread entry reaching it over project calls (`entries`), joined over
/// its callers ([`Closure`]: each function expanded once). A function handed to a process
/// (`children`) runs there. A call on `self` in a function that runs only while objects are
/// built (`built`), made before every thread start there, runs the callee then too, and goes
/// no further.
fn started_in<'k>(
    functions: impl Iterator<Item = &'k FuncKey>,
    (entries, children): (&FxHashMap<&'k FuncKey, Starts>, &FxHashSet<&'k FuncKey>),
    callers: &FxHashMap<&'k FuncKey, Vec<CallOf<'k>>>,
    built: &dyn Fn(&FuncKey) -> bool,
    steps: &Budget,
) -> (BTreeMap<FuncKey, Runs>, BTreeMap<FuncKey, FuncKey>) {
    let closure: Closure<&'k FuncKey, Reached> = Closure::new();
    let (mut runs, mut started_in) = (BTreeMap::new(), BTreeMap::new());
    let in_setup = |c: &CallOf<'_>| c.on_self && built(c.caller()) && !c.after_start;
    for f in functions {
        let own = |g: &FuncKey| {
            let calls = callers.get(g).map_or(&[][..], Vec::as_slice);
            let starts = entries.get(g).cloned();
            let off = if calls.iter().any(in_setup) {
                Off::Setup
            } else if children.contains(g) {
                Off::Child
            } else if calls.is_empty() && starts.is_none() {
                Off::Main
            } else {
                Off::None
            };
            let threads = starts
                .as_ref()
                .map_or(Threads::None, |_| Threads::One(g.clone()));
            Reached {
                starts: starts.unwrap_or_default(),
                runs: Runs { threads, off },
            }
        };
        let next = |g: &'k FuncKey, out: &mut Vec<&'k FuncKey>| {
            let calls = callers.get(g).into_iter().flatten();
            out.extend(calls.filter(|c| !in_setup(c)).map(CallOf::caller));
        };
        // An open answer leaves where the threads start unknown, and which run it: the writes
        // stay reported.
        let open = Reached {
            starts: Starts::Unknown,
            runs: Runs {
                threads: Threads::Many,
                off: Off::Main,
            },
        };
        let reached = (closure.ask(steps, f, own, next)).open_means(Rc::new(open));
        let mut f_runs = reached.runs.clone();
        // A function no run reaches may run from outside the project (a cycle no root calls).
        if f_runs == Runs::default() {
            f_runs.off = Off::Main;
        }
        if f_runs != Runs::MAIN {
            runs.insert(f.clone(), f_runs);
        }
        if let Starts::In(scope) = &reached.starts {
            started_in.insert(f.clone(), scope.clone());
        }
    }
    (runs, started_in)
}

/// Whether a function, or a project function it calls, hands a function to a thread
/// ([`starts_thread`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct StartsThread(bool);

impl Join for StartsThread {
    fn join(&mut self, other: &Self) -> bool {
        let grew = other.0 && !self.0;
        self.0 |= other.0;
        grew
    }
}

/// Whether a function starts a thread, itself (`starters`) or through the project functions it
/// calls (`callees`), joined over its callees ([`Closure`]: each function expanded once). An
/// open answer may start one.
fn starts_thread<'k>(
    callees: &'k FxHashMap<&'k FuncKey, Vec<&'k FuncKey>>,
    starters: &'k FxHashSet<&'k FuncKey>,
    steps: &'k Budget,
) -> impl Fn(&'k FuncKey) -> bool {
    let closure: Closure<&'k FuncKey, StartsThread> = Closure::new();
    move |f| {
        let own = |g: &'k FuncKey| StartsThread(starters.contains(g));
        let next = |g: &'k FuncKey, out: &mut Vec<&'k FuncKey>| {
            out.extend(callees.get(g).into_iter().flatten().copied());
        };
        (closure.ask(steps, f, own, next))
            .open_means(Rc::new(StartsThread(true)))
            .0
    }
}

/// A start of a thread entry that makes at most one live thread ([`one_start`]).
#[derive(Debug, Clone)]
struct OneStart<'k> {
    single: Single,
    /// The state the start finds no live thread in, when that makes it single.
    tested: Option<&'k StateKey>,
}

/// What the thread start `handoff` in `caller` makes ([`GuardedView::single`]): a call making
/// one thread object, outside every loop, in a module body or in a constructor (of a method
/// bound to the instance), or after finding no live thread in the state it stores the thread in.
fn one_start<'k>(
    index: &ProjectIndex,
    caller: &FuncKey,
    handoff: &'k UnawaitedHandoff,
) -> Option<OneStart<'k>> {
    let thread: &OneThread = handoff.one_thread.as_deref().filter(|t| !t.in_loop)?;
    let tested = |state: &StateKey| match thread.found_dead.as_ref() {
        Some(FoundDead::Test) => true,
        Some(FoundDead::Calls(callees)) => callees.iter().all(|c| {
            (index.summary(c).and_then(|s| s.guarded.as_ref()))
                .and_then(|g| g.returns_alive.as_ref())
                .is_some_and(|alive| guarded::same_state(alive, state))
        }),
        None => false,
    };
    if let Some(state) = thread.kept_in.as_ref().filter(|state| tested(state)) {
        let single = match state {
            StateKey::Global(_) | StateKey::Process(_) => Single::Process,
            StateKey::Attr { .. } => thread.on_self.then_some(Single::Object)?,
        };
        return Some(OneStart {
            single,
            tested: Some(state),
        });
    }
    let single = if caller.qualname == MODULE_BODY {
        Single::Process
    } else {
        (thread.on_self && is_constructor(caller)).then_some(Single::Object)?
    };
    Some(OneStart {
        single,
        tested: None,
    })
}

/// Whether the starts of an entry (`made`) leave at most one live thread, and for which states:
/// one start, or several each finding no live thread in the same state.
fn single(made: Vec<Option<OneStart<'_>>>) -> Option<Single> {
    let made: Vec<OneStart<'_>> = made.into_iter().collect::<Option<_>>()?;
    let tested = made.first().and_then(|s| s.tested);
    let same = |s: &OneStart<'_>| {
        (s.tested.zip(tested)).is_some_and(|(a, b)| guarded::same_state(a, b))
            && !matches!(s.single, Single::Instance(_))
    };
    if made.len() > 1 && !made.iter().all(same) {
        return None;
    }
    // An object's start leaves one thread per object, also beside a process's.
    made.into_iter().map(|s| s.single).max()
}

/// The walk up the callers of a function asking whether it runs only while objects are built
/// ([`Walk::by_callers`]): a function `setup` accepts, or one every call of which is made there
/// before a thread start; a thread entry (among `entries`) does not, whoever else calls it.
struct Walk<'w, 'k> {
    setup: &'w dyn Fn(&FuncKey) -> bool,
    entries: &'w FxHashSet<&'k FuncKey>,
}

/// A call of a project function, as the walks up its callers read it.
#[derive(Debug, Clone, Copy)]
struct CallOf<'k> {
    /// The caller and the locks it holds at the call ([`every_call_holds`]).
    call: LockedCall<'k>,
    /// The receiver is the calling method's `self`: the callee runs on the instance the caller
    /// runs on.
    on_self: bool,
    /// A thread start of the caller, made there or in a project function it calls, can run
    /// before the call: the object the caller builds may be shared with that thread by then.
    after_start: bool,
}

impl<'k> AsRef<LockedCall<'k>> for CallOf<'k> {
    fn as_ref(&self) -> &LockedCall<'k> {
        &self.call
    }
}

impl<'k> CallOf<'k> {
    fn caller(&self) -> &'k FuncKey {
        self.call.caller
    }
}

impl<'k> Walk<'_, 'k> {
    /// The answer of `f` whatever its callers are.
    fn own(&self, f: &FuncKey) -> Option<bool> {
        if self.entries.contains(f) {
            return Some(false);
        }
        (self.setup)(f).then_some(true)
    }

    /// Whether `f` answers the walk: by its own answer, or by its callers' (`by_callers`).
    fn answers(&self, f: &FuncKey, by_callers: &FxHashSet<&FuncKey>) -> bool {
        self.own(f).unwrap_or_else(|| by_callers.contains(f))
    }

    /// The functions without an answer of their own that answer the walk by their callers,
    /// looking at most [`CALLER_DEPTH`] calls above: each has callers, and each call is made
    /// before every thread start of a function answering one call further up. The depth grows
    /// by one with each call up, so the answers are found one depth at a time from the deepest,
    /// a step per call site and depth.
    fn by_callers(
        &self,
        callers: &FxHashMap<&'k FuncKey, Vec<CallOf<'k>>>,
        steps: &Budget,
    ) -> FxHashSet<&'k FuncKey> {
        // At the depth past the last one looked at, a function answers only by its own.
        let mut above: FxHashSet<&'k FuncKey> = FxHashSet::default();
        for _ in 0..CALLER_DEPTH {
            let call_answers = |call: &CallOf<'_>| {
                steps.take(1);
                !call.after_start && self.answers(call.caller(), &above)
            };
            above = (callers.iter())
                .filter(|(f, calls)| self.own(f).is_none() && calls.iter().all(call_answers))
                .map(|(f, _)| *f)
                .collect();
        }
        above
    }
}

/// The calls of a method of a project base of a guarded class, read once by [`held_on`]. A call
/// is held when it is made holding a thread lock or in a function [`GuardedView::entry_held`]
/// holds.
struct BaseMethodCalls<'k> {
    /// The method's class, as [`ProjectDecls::ancestors_of`] names it.
    class: String,
    /// A call that may run the method on any instance (on a receiver other than the caller's
    /// `self`, or in a function of no class heki knows) is not held.
    open: bool,
    /// Such a call is held.
    held_anywhere: bool,
    /// The calls on the caller's `self`, by the caller's class, each with the callers of those
    /// not held.
    on_self: FxHashMap<String, Vec<&'k FuncKey>>,
}

/// [`GuardedView::held_on`]: for each class a guarding write of which is made on an instance of
/// it (`self.<attr>` in its methods) and which has project bases, the methods of those bases
/// every call of which that may run on an instance of the class is held
/// ([`BaseMethodCalls`]), or is made on the caller's `self` in a method answering so for the
/// class one call up, up to [`CALLER_DEPTH`] calls above. Each has such a call. A call on the
/// caller's `self` runs on an instance of the caller's class or of a subclass: it may run on an
/// instance of the class only when one of those has the class in its MRO. A call on another
/// receiver may run on any instance.
///
/// The calls of each method are read once, and the guarded classes each caller's class may run
/// on are found once per caller's class, so a class's answer reads only the calls that may run
/// on its instances: the cost grows with the calls and the methods each class inherits, not
/// with the calls times the classes.
fn held_on<'k>(
    index: &ProjectIndex,
    decls: &ProjectDecls,
    guards: &BTreeMap<StateKey, Vec<Guard>>,
    callers: &FxHashMap<&'k FuncKey, Vec<CallOf<'k>>>,
    entries: &FxHashSet<&'k FuncKey>,
    held: &BTreeSet<FuncKey>,
    steps: &Budget,
) -> BTreeMap<FuncKey, BTreeSet<String>> {
    let class_of = |f: &FuncKey| {
        let summary = index.summary(f)?;
        Some(format!(
            "{}.{}",
            f.module,
            summary.owner_class_qualname.as_ref()?
        ))
    };
    let guarded_classes: BTreeSet<&str> = (guards.keys())
        .filter_map(|state| match state {
            StateKey::Attr { class, .. } => Some(class.as_str()),
            StateKey::Global(_) | StateKey::Process(_) => None,
        })
        .collect();
    // Each guarded class with project bases, with those bases.
    let guarded: BTreeMap<&str, FxHashSet<String>> = (guarded_classes.into_iter())
        .map(|class| (class, decls.ancestors_of(class).into_iter().collect()))
        .filter(|(_, bases): &(_, FxHashSet<String>)| !bases.is_empty())
        .collect();
    let bases: FxHashSet<&str> = (guarded.values().flatten()).map(String::as_str).collect();
    // A thread entry runs holding nothing of its callers'.
    let mut methods: FxHashMap<String, Vec<&'k FuncKey>> = FxHashMap::default();
    let mut calls_of: FxHashMap<&'k FuncKey, BaseMethodCalls<'k>> = FxHashMap::default();
    for (f, calls) in (callers.iter()).filter(|(f, _)| !held.contains(**f) && !entries.contains(*f))
    {
        steps.take(1);
        let Some(class) = class_of(f).filter(|c| bases.contains(c.as_str())) else {
            continue;
        };
        let mut read = BaseMethodCalls {
            class: class.clone(),
            open: false,
            held_anywhere: false,
            on_self: FxHashMap::default(),
        };
        for call in calls {
            steps.take(1);
            let held_call = call.call.held || held.contains(call.caller());
            match class_of(call.caller()).filter(|_| call.on_self) {
                Some(caller_class) => {
                    let unheld = read.on_self.entry(caller_class).or_default();
                    if !held_call {
                        unheld.push(call.caller());
                    }
                }
                None if held_call => read.held_anywhere = true,
                None => read.open = true,
            }
        }
        calls_of.insert(f, read);
        methods.entry(class).or_default().push(f);
    }
    // The guarded classes an instance of each caller's class or of a subclass may be.
    let mut meets: FxHashMap<&str, FxHashSet<&str>> = FxHashMap::default();
    // Each method with each guarded class one of its calls may run on an instance of, with the
    // callers of those calls not held.
    let mut unheld_on: FxHashMap<(&'k FuncKey, &str), Vec<&'k FuncKey>> = FxHashMap::default();
    for (f, calls) in calls_of.iter().filter(|(_, calls)| !calls.open) {
        for (caller_class, unheld) in &calls.on_self {
            let met = meets.entry(caller_class.as_str()).or_insert_with(|| {
                let family = std::iter::once(caller_class.clone())
                    .chain(decls.subclasses_of(caller_class, Asker::Tests));
                let mut met = FxHashSet::default();
                for c in family {
                    for m in decls.mro_of(&c) {
                        steps.take(1);
                        met.extend(guarded.get_key_value(m.as_str()).map(|(t, _)| *t));
                    }
                }
                met
            });
            // Only a method of a base of the class answers for it.
            for t in met.iter().filter(|t| guarded[**t].contains(&calls.class)) {
                steps.take(1 + unheld.len());
                unheld_on.entry((*f, *t)).or_default().extend(unheld);
            }
        }
    }
    // At the depth past the last one looked at, a method answers for no class.
    let mut above: FxHashSet<(&'k FuncKey, &str)> = FxHashSet::default();
    for _ in 0..CALLER_DEPTH {
        let mut answers = FxHashSet::default();
        for (t, bases) in &guarded {
            let inherited = (bases.iter()).flat_map(|b| methods.get(b).into_iter().flatten());
            for f in inherited {
                steps.take(1);
                let calls = &calls_of[f];
                let unheld = unheld_on.get(&(*f, *t));
                let answered = (unheld.into_iter().flatten()).all(|caller| {
                    steps.take(1);
                    above.contains(&(*caller, *t))
                });
                if !calls.open && (calls.held_anywhere || unheld.is_some()) && answered {
                    answers.insert((*f, *t));
                }
            }
        }
        above = answers;
    }
    let mut out: BTreeMap<FuncKey, BTreeSet<String>> = BTreeMap::new();
    for (f, t) in above {
        out.entry(f.clone()).or_default().insert(t.to_owned());
    }
    out
}

pub(super) fn run(
    cx: &CheckContext<'_>,
    view: &GuardedView,
    unit: &crate::UnitRun<'_, '_>,
    out: &mut Vec<Diagnostic>,
) {
    if !cx.enabled("EFF117", unit) || view.guards.is_empty() {
        return;
    }
    let names = view.state_names(cx.kb);
    let contract_covers = crate::mut_rules::guarded_by_contract(cx);
    let tcx = unit.type_ctx(cx);
    let mut sites = None;
    for f in unit.input.ir.functions.iter() {
        if f.is_class_body || f.is_module_body || !names_any(&tcx, f, &names) {
            continue;
        }
        let key = CheckContext::key(unit, f);
        if code_kind::is_test_module(&unit.input.rel_path, &cx.config.test_files) {
            continue;
        }
        // Code running only while an object is built shares it only after it starts a thread.
        let shared_after = if view.is_setup_only(&key) {
            match built_starts(view, &key, f) {
                Some(after) => Some(after),
                None => continue,
            }
        } else {
            None
        };
        let defs: FxHashMap<VarId, &Inst> = (f.blocks.iter().flat_map(|b| &b.insts))
            .filter_map(|i| Some((i.kind.dst()?, i)))
            .collect();
        let types = tcx.infer(f);
        let live = ownership::Live::of(f, &defs);
        let shape = FnShape::new(f);
        let mut writes: Vec<(StateWrite, Vec<(&StateKey, &Guard)>)> =
            guarded::state_writes(&tcx, &shape, &types, &live)
                .into_iter()
                .map(|w| {
                    let mut guards = view.guards_of(cx.decls, &w.state);
                    guards.retain(|(_, g)| guarded::may_lose_update(&w.written, &g.written));
                    (w, guards)
                })
                .filter(|(w, g)| !g.is_empty() && !contract_covers(&w.state, &w.written))
                .filter(|(w, _)| (shared_after.as_ref()).is_none_or(|a| a.after(w.at.0, w.at.1)))
                .collect();
        if writes.is_empty() {
            continue;
        }
        // No instance the threads share takes a lazy initialization of an attribute every
        // built instance holds bound to a value that is never `None`. Code running while the
        // instance is built may take it.
        let untaken = if shared_after.is_some() {
            Vec::new()
        } else {
            guarded::untaken_lazy_inits(&tcx, &shape, &types, |state| {
                matches!(view.holds.get(state), Some(Holds::Own | Holds::NeverNone))
            })
        };
        if !untaken.is_empty() {
            let live = live.without(f, untaken);
            writes.retain(|(w, _)| live.block(w.at.0));
        }
        let mut runs = view.runs(&key);
        if shared_after.is_some() {
            // It runs beside the threads it started, on the thread building the object.
            runs.off = Off::Main;
        }
        let threaded = runs.threaded();
        let mut after_starts = None;
        // The guarding writes of each state in another function whose runs can overlap this
        // one's; and not on a thread only this function starts, after this write.
        let writes: Vec<(StateWrite, Vec<(&StateKey, &Guard)>)> = (writes.into_iter())
            .filter_map(|(w, guards)| {
                let both_change =
                    |g: &Guard| w.kind == WriteKind::Changes && g.kind == WriteKind::Changes;
                let on_thread = |(state, g): &(&StateKey, &Guard)| {
                    let both_change = both_change(g);
                    g.writer != key
                        && view.overlap(
                            cx.decls,
                            (&runs, &view.runs(&g.writer)),
                            state,
                            both_change,
                        )
                };
                let mut before_start = |(_, g): &(&StateKey, &Guard)| {
                    !threaded
                        && (view.started_in.get(&g.writer)).is_some_and(|s| encloses(&key, s))
                        && !(after_starts.get_or_insert_with(|| after_starts_of(view, &key, f)))
                            .as_ref()
                            .is_none_or(|after| after.after(w.at.0, w.at.1))
                };
                let guards: Vec<_> = (guards.into_iter())
                    .filter(|g| {
                        on_thread(g)
                            && (view.instances_share(g.0, both_change(g.1))
                                || one_instance_runs_both(cx, (&key, &w.state), (&g.1.writer, g.0)))
                            && !before_start(g)
                    })
                    .collect();
                (!guards.is_empty()).then_some((w, guards))
            })
            .collect();
        if writes.is_empty() {
            continue;
        }
        let sites: &SitesBySpan<'_> = sites.get_or_insert_with(|| cx.sites_by_span(unit));
        let taken = |_, _, inst: &Inst| taken_by_call(cx, sites, &key, f, inst);
        let (none, bound) = (FxHashMap::default(), std::cell::OnceCell::new());
        let origins = Origins::new(&tcx, &shape, &types, &none, &bound);
        let points = LockPoints::of(&origins, &live, cx.index.contracts.as_deref(), &taken);
        let mut reported: FxHashSet<&StateKey> = FxHashSet::default();
        for (w, guards) in &writes {
            let (b, i) = w.at;
            if points.holds_at(b, i) {
                continue;
            }
            // Where every call that may meet the guarding write holds a lock, the function holds
            // it until it gives one back.
            let unheld = (guards.iter()).find(|(state, _)| {
                !view.entry_held_for(&key, w.kind, state) || points.released_entry_at(b, i)
            });
            if let Some((_, guard)) = unheld
                && reported.insert(&w.state)
            {
                report(cx, unit, &key, w, guard, threaded, out);
            }
        }
    }
}

/// Whether the writes of `f` (of `a`) and of `g` (of `b`) can meet on one object: always for a
/// global or a piece of process state, and for attributes of instances of a class and a class
/// derived from it, where an instance of the derived class or of a project subclass of it runs
/// both functions ([`MethodsRun::may_run`]). A method a subclass replaces without calling it
/// through `super()` does not run on that subclass's instances.
fn one_instance_runs_both(
    cx: &CheckContext<'_>,
    (f, a): (&FuncKey, &StateKey),
    (g, b): (&FuncKey, &StateKey),
) -> bool {
    let (StateKey::Attr { class: a, .. }, StateKey::Attr { class: b, .. }) = (a, b) else {
        return true;
    };
    // An instance of exactly that class runs the methods it defines.
    if a == b {
        return true;
    }
    let derived = if cx.decls.mro_of(b).contains(a) { b } else { a };
    std::iter::once(derived.clone())
        .chain(cx.decls.subclasses_of(derived, Asker::Production))
        .any(|c| {
            let runs = MethodsRun::of(cx.decls, cx.kb, &c);
            runs.may_run(cx.index, f) && runs.may_run(cx.index, g)
        })
}

/// The points of `f` after a thread it or a scope nested in it starts, or a call of a method of
/// its `self` starting one ([`GuardedView::starts_in`]; a scope nested in `f` runs only after
/// `f` made it). `None` when such a start is in no instruction of `f`.
fn after_starts_of(view: &GuardedView, key: &FuncKey, f: &IrFunction) -> Option<AfterStarts> {
    after_spans(f, &view.starts_in(key))
}

/// The points of `f` after an instruction holding one of `spans`. `None` when a span is in no
/// instruction of `f`.
fn after_spans(f: &IrFunction, spans: &[heki_ast::Span]) -> Option<AfterStarts> {
    let steps = Budget::unmetered("eff_rules::unlocked_writes::after_starts_of");
    let holding = instructions_holding(f, spans, &steps);
    if holding.iter().any(Vec::is_empty) {
        return None;
    }
    Some(AfterStarts::of(&FnShape::new(f), &holding.concat()))
}

/// The points of `f`, a function running only while objects are built or after a fork, after
/// a thread it starts: after a start it or a scope nested in it makes, or a call of a method of
/// its `self` starting one ([`GuardedView::start_calls`]), as for its calls on `self`
/// ([`CallOf::after_start`]). `None` when it starts none, or heki does not place one: what it
/// writes is not shared then.
fn built_starts(view: &GuardedView, key: &FuncKey, f: &IrFunction) -> Option<AfterStarts> {
    let spans = view.starts_in(key);
    if spans.is_empty() {
        return None;
    }
    after_spans(f, &spans)
}

/// The instructions of `f` holding each span, in the order of `spans`, each list in the order
/// of the instructions: one pass over the instructions, which look up the spans that start
/// inside them.
fn instructions_holding(
    f: &IrFunction,
    spans: &[heki_ast::Span],
    steps: &Budget,
) -> Vec<Vec<(BlockId, usize)>> {
    let mut by_start: Vec<usize> = (0..spans.len()).collect();
    by_start.sort_by_key(|&h| spans[h].start);
    let mut holding = vec![Vec::new(); spans.len()];
    for b in &f.blocks {
        for (i, inst) in b.insts.iter().enumerate() {
            steps.take(1);
            let first = by_start.partition_point(|&h| spans[h].start < inst.span.start);
            for &h in &by_start[first..] {
                let span = spans[h];
                if inst.span.end < span.start {
                    break;
                }
                steps.take(1);
                if span.end <= inst.span.end {
                    holding[h].push((b.id, i));
                }
            }
        }
    }
    holding
}

/// Whether `f` reads, stores, or deletes an attribute or a global under one of `names`, or names
/// the builtin `getattr`, which can read one under a constant name: only then can it write a
/// guarded state.
fn names_any(tcx: &TypeCtx<'_>, f: &IrFunction, names: &FxHashSet<&str>) -> bool {
    // A global is read under the name it has in this module, which an import can rename.
    let state_global = |name: &str, fqn: &str| {
        names.contains(name) || names.contains(fqn.rsplit('.').next().unwrap_or(fqn))
    };
    f.blocks
        .iter()
        .flat_map(|b| &b.insts)
        .any(|i| match &i.kind {
            InstKind::AttrStore { attr, .. } | InstKind::AttrDelete { attr, .. } => {
                names.contains(attr.as_str())
            }
            InstKind::AttrLoad { attr, .. } => names.contains(attr.as_str()) || attr == "getattr",
            InstKind::StoreGlobal { name, .. }
            | InstKind::Delete {
                name, global: true, ..
            } => state_global(name, &tcx.global_fqn(name)),
            InstKind::LoadGlobal { name, .. } => {
                let fqn = tcx.global_fqn(name);
                state_global(name, &fqn) || name == "getattr" || fqn == "builtins.getattr"
            }
            // `builtins.getattr(obj, NAME)`: the receiver is typed only by the inference. A
            // method of a module is a function writing process state (`os.chdir`).
            InstKind::MethodCall { method, .. } => {
                method == "getattr" || names.contains(method.as_str())
            }
            _ => false,
        })
}

/// The locks the calls at `inst` return holding, in the names of `f`: a lock of `self` when the
/// call binds the callee's first parameter to `f`'s own, a global as it is.
fn taken_by_call(
    cx: &CheckContext<'_>,
    sites: &SitesBySpan<'_>,
    key: &FuncKey,
    f: &IrFunction,
    inst: &Inst,
) -> Vec<LockKey> {
    if !anchors_call_site(&inst.kind) {
        return Vec::new();
    }
    let mut out = Vec::new();
    for site in sites.at(&key.qualname, inst.span) {
        // A worker thread takes what the offloaded callee returns holding, not this one.
        if site.runner.on_worker() {
            continue;
        }
        // The locks every target of the call returns holding, in the order of the first.
        let mut through: Option<Vec<LockKey>> = None;
        for bc in site.project_callees() {
            let passes_self = guarded::passes_own_self(f.owner_class_qualname.is_some(), bc);
            let returned = (cx.index.summary(&bc.callee))
                .and_then(|s| s.guarded.as_ref())
                .into_iter()
                .flat_map(|facts| &facts.returns_holding)
                .map(|lock| lock.across_call(passes_self))
                .collect::<Vec<_>>();
            through = Some(match through {
                Some(held) => held.into_iter().filter(|l| returned.contains(l)).collect(),
                None => returned,
            });
        }
        out.extend(through.unwrap_or_default());
    }
    out
}

fn report(
    cx: &CheckContext<'_>,
    unit: &ModuleUnit<'_>,
    key: &FuncKey,
    w: &StateWrite,
    guard: &Guard,
    threaded: bool,
    out: &mut Vec<Diagnostic>,
) {
    let state = w.state.in_text();
    let lock = guard.lock.name().unwrap_or_default();
    let on_thread = if threaded {
        format!("`{}` can run on another thread", key.qualname)
    } else {
        format!("`{}` can run on another thread", guard.writer.qualname)
    };
    let message = format!(
        "`{}` {} {state} where heki finds no lock held, while `{}` {} it holding `{lock}`; \
         {on_thread}, so the two writes can interleave and one can lose the other's update",
        key.qualname,
        w.kind.verb(),
        guard.writer.qualname,
        guard.kind.verb(),
    );
    let help = format!("hold `{lock}` for this write too");
    let d = cx
        .emit(
            out,
            "EFF117",
            unit,
            w.span,
            &key.qualname,
            format!("{}->{lock}", w.state.display()),
            message,
            Some(help),
            &[],
        )
        .expect("`run` checked that EFF117 runs on the unit");
    if let Some(path) = cx.index.file_of(&guard.writer) {
        d.related = vec![cx.related_at(
            path,
            guard.span,
            format!(
                "`{}` {} {state} here holding `{lock}`",
                guard.writer.qualname,
                guard.kind.verb()
            ),
        )];
    }
}
