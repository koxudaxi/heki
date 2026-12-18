//! Shared state and the thread locks held where it is written (`EFF117`).
//!
//! A thread lock is a value typed as an instance of a catalog class flagged `sync_lock_or_tx`
//! (`threading.Lock`, `RLock`, `Condition`, `Semaphore`); a `Condition` made on a lock heki names
//! is that lock where the facts are read ([`Conditions`]). A function holds one where every path
//! to the point took it and has not given it back ([`held::at_entry`]): by a `with` over it, by
//! an `acquire()` (with any arguments: code that goes on after a failed timed acquisition is
//! not told apart), or by a call of a function that returns holding it
//! ([`GuardFacts::returns_holding`], joined at the call through the binding of `self`). It
//! also holds one where every path from the point on gives it back by `release()` before taking
//! it again: code that releases a lock it did not take itself took it through a helper, or was
//! called holding it.
//!
//! Shared state is an attribute of the instance a method runs on, a module global, or an
//! attribute of a class or module, assigned, or changed in place where heki knows it holds a
//! builtin container (an item store or delete, a mutating method of the container's class).
//! An attribute read with `getattr` and a constant name is that attribute, a lock too.
//! Attributes of a `threading.local` are no shared state: every thread sees its own. A write
//! also keeps the constant key of the dict item it changes and the constant it stores
//! ([`Written`]), which tell apart two writes of one state that cannot lose each other's update
//! ([`may_lose_update`]).

use crate::FuncKey;
use crate::held::{self, Acquisitions, Change};
use crate::readonly::ContainerKind;
use crate::resolver::{TypeCtx, Val};
use heki_ast::Span;
use heki_ir::walk::{And, Budget, Facts, FnShape, Sparse, Visit, fixpoint, reach};
use heki_ir::{
    BlockId, CompareOpKind, ConstLiteral, FunctionKind, Inst, InstKind, IrFunction, Terminator,
    UnaryOpKind, VarId,
};
use heki_kb::LiteralValue;
use rustc_hash::{FxHashMap, FxHashSet};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// A thread lock as the code names it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LockKey {
    /// `self.<attr>` of the instance a method runs on (also read in a scope nested in it).
    SelfAttr(String),
    /// A module global, or an attribute of a class or module, fully qualified.
    Global(String),
    /// A lock heki cannot name the same way in another function (a local, another object's).
    Unnamed,
}

impl LockKey {
    /// How a report names the lock; `None` for one heki cannot name.
    pub fn name(&self) -> Option<String> {
        match self {
            Self::SelfAttr(attr) => Some(format!("self.{attr}")),
            Self::Global(fqn) => Some(fqn.clone()),
            Self::Unnamed => None,
        }
    }

    /// The lock in the names of the function on the other side of a call: a lock of `self` is
    /// the same lock there only when the call binds the callee's `self` to the caller's
    /// (`passes_self`, [`passes_own_self`]); a global is the same lock everywhere.
    pub fn across_call(&self, passes_self: bool) -> Self {
        match self {
            Self::SelfAttr(_) if passes_self => self.clone(),
            Self::Global(_) => self.clone(),
            _ => Self::Unnamed,
        }
    }
}

/// Whether a call binds the callee's first parameter to the caller's own `self`: the caller is
/// a method (`caller_is_method`) and passes its first parameter itself there.
pub fn passes_own_self(caller_is_method: bool, bc: &crate::BoundCallee) -> bool {
    caller_is_method && bc.params.first().and_then(|p| p.param.as_ref()) == Some(&(0, None))
}

/// State that outlives the calls of the functions writing it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StateKey {
    /// The attribute `attr` of an instance, written by a method of `class` (fully qualified) on
    /// the instance it runs on.
    Attr { class: String, attr: String },
    /// A module global, or an attribute of a class or module, fully qualified.
    Global(String),
    /// A piece of state of the process, which every thread shares.
    Process(ProcessState),
}

impl StateKey {
    /// How a report names the state in its target.
    pub fn display(&self) -> String {
        match self {
            Self::Attr { attr, .. } => format!("self.{attr}"),
            Self::Global(fqn) => fqn.clone(),
            Self::Process(state) => state.name().0,
        }
    }

    /// How a report's text names the state: code in backticks, a piece of the process that no
    /// module attribute holds in words (`fd 2`, `the working directory`).
    pub fn in_text(&self) -> String {
        match self {
            Self::Process(state) if state.attribute().is_none() => state.name().0,
            _ => format!("`{}`", self.display()),
        }
    }
}

/// A piece of state of the process that every thread shares, written through the functions and
/// module attributes the ecosystem catalog tags `process_state` or `environment_write`
/// ([`process_written`]). Each piece is its own state: two threads changing the environment
/// variables and fd 2 do not lose each other's update.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProcessState {
    /// The environment variables (`os.environ`, `os.putenv`).
    Environ,
    /// The file descriptor of this number (`os.dup2(fd, 2)`).
    Fd(i64),
    /// The standard stream `sys.<name>`.
    Stream(String),
    Cwd,
    SysPath,
    SysModules,
    WarningFilters,
    Umask,
    Locale,
}

impl ProcessState {
    /// How a report names the piece, and whether the name is the module attribute holding it.
    fn name(&self) -> (String, bool) {
        let held = |fqn: &str| (fqn.to_owned(), true);
        let words = |text: &str| (text.to_owned(), false);
        match self {
            Self::Environ => held("os.environ"),
            Self::Fd(fd) => (format!("fd {fd}"), false),
            Self::Stream(name) => (format!("sys.{name}"), true),
            Self::Cwd => words("the working directory"),
            Self::SysPath => held("sys.path"),
            Self::SysModules => held("sys.modules"),
            Self::WarningFilters => words("the warning filters"),
            Self::Umask => words("the umask"),
            Self::Locale => words("the locale"),
        }
    }

    /// The module attribute holding the piece (`sys.path`), fully qualified.
    pub fn attribute(&self) -> Option<String> {
        let (name, held) = self.name();
        held.then_some(name)
    }
}

/// How code reaches a symbol of the catalog ([`written_process_state`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Access<'k> {
    /// Calls the function.
    Call,
    /// Binds or deletes the module attribute.
    Bind,
    /// Stores or deletes an item of the container the module attribute holds, or, with the
    /// method's name, calls a method on it.
    Change(Option<&'k str>),
}

/// The piece of process state that `access` of the catalogued symbol `fqn` writes: a call of a
/// function tagged `environment_write = "call"` or with a `process_state` a call writes, a
/// change of an entry of a mapping tagged `environment_write = "items"`, a binding of a module
/// attribute tagged `stream`, `sys_path` or `sys_modules`, and a change in place of the list
/// (`sys_path`) or dict (`sys_modules`) such an attribute holds, by an item store or delete or
/// one of the container's mutating methods. Binding another mapping to `os.environ` changes no
/// variable. `fd` gives the descriptor a call passes at a slot, if it is a constant, and `sets`
/// whether it passes a value other than `None` there: `locale.setlocale(category)` and
/// `locale.setlocale(category, None)` read the locale.
fn written_process_state(
    entry: &heki_kb::EcosystemEntry,
    fqn: &str,
    access: Access<'_>,
    fd: impl FnOnce(&heki_kb::ArgSlot) -> Option<i64>,
    sets: impl FnOnce(&heki_kb::ArgSlot) -> bool,
) -> Option<ProcessState> {
    use heki_kb::ProcessStateWrite as W;
    let changes = |kind: ContainerKind| match access {
        Access::Change(None) => true,
        Access::Change(Some(method)) => kind.mutators().contains(&method),
        Access::Call | Access::Bind => false,
    };
    if let Some(write) = entry.environment_write() {
        let writes = match write {
            heki_kb::EnvironmentWrite::Call => access == Access::Call,
            heki_kb::EnvironmentWrite::Items => changes(ContainerKind::Dict),
        };
        return writes.then_some(ProcessState::Environ);
    }
    let write = entry.process_state()?;
    let writes = match write {
        W::Stream => access == Access::Bind,
        W::SysPath => access == Access::Bind || changes(ContainerKind::List),
        W::SysModules => access == Access::Bind || changes(ContainerKind::Dict),
        W::Fd(_) | W::Cwd | W::Umask | W::WarningFilters => access == Access::Call,
        W::Locale(slot) => access == Access::Call && sets(slot),
    };
    if !writes {
        return None;
    }
    Some(match write {
        W::Fd(slot) => ProcessState::Fd(fd(slot)?),
        W::Cwd => ProcessState::Cwd,
        W::Umask => ProcessState::Umask,
        W::Locale(_) => ProcessState::Locale,
        W::WarningFilters => ProcessState::WarningFilters,
        W::Stream => ProcessState::Stream(fqn.rsplit('.').next().unwrap_or(fqn).to_owned()),
        W::SysPath => ProcessState::SysPath,
        W::SysModules => ProcessState::SysModules,
    })
}

/// The write of process state `kind` makes in the function of `shape`
/// ([`written_process_state`]): a call of a function outside the project by name
/// (`os.chdir(p)`), a binding of a module attribute (`sys.stdout = f`), or a change of the
/// container one holds (`os.environ[k] = v`, `sys.path.insert(0, p)`).
fn process_written(
    tcx: &TypeCtx<'_>,
    shape: &FnShape<'_>,
    types: &FxHashMap<VarId, Val>,
    kind: &InstKind,
) -> Option<(StateKey, WriteKind, Written)> {
    let named = |var: VarId| match types.get(&shape.copy_root(var)) {
        Some(Val::Ref(fqn)) => Some(fqn.as_str()),
        _ => None,
    };
    type Slot<'s, T> = &'s dyn Fn(&heki_kb::ArgSlot) -> T;
    let state = |fqn: &str, access, fd: Slot<'_, Option<i64>>, sets: Slot<'_, bool>| {
        let entry = tcx.catalog(fqn)?;
        written_process_state(entry, fqn, access, fd, sets).map(StateKey::Process)
    };
    let called = |fqn: &str, args: &[VarId], kwargs: &[(Option<String>, VarId)], star| {
        let fd = |slot: &heki_kb::ArgSlot| {
            let at = (slot.arg, slot.param.as_deref());
            let var = crate::resolver::passed_var(args, kwargs, star, at)?;
            tcx.int_constant_in(shape, var, types)
        };
        let sets = |slot: &heki_kb::ArgSlot| {
            let at = (slot.arg, slot.param.as_deref());
            let var = crate::resolver::passed_var(args, kwargs, star, at);
            var.is_some_and(|v| !is_none(shape, v))
        };
        state(fqn, Access::Call, &fd, &sets)
    };
    let no_fd = |_: &heki_kb::ArgSlot| None;
    let no_sets = |_: &heki_kb::ArgSlot| false;
    // The value a binding or an item store stores. A delete stores none.
    let value = match kind {
        InstKind::AttrStore { value, .. } | InstKind::SubscriptStore { value, .. } => Some(*value),
        _ => None,
    };
    let stores = |item: bool| (value.filter(|_| item)).and_then(|v| stored(tcx, shape, types, v));
    match kind {
        InstKind::Call {
            callee_var: Some(f),
            args,
            kwargs,
            star_from,
            ..
        } => {
            let state = called(named(*f)?, args, kwargs, *star_from)?;
            Some((state, WriteKind::Changes, Written::default()))
        }
        InstKind::MethodCall {
            recv,
            method,
            args,
            kwargs,
            star_from,
            ..
        } => {
            let owner = named(*recv)?;
            let state = called(&format!("{owner}.{method}"), args, kwargs, *star_from)
                .or_else(|| state(owner, Access::Change(Some(method)), &no_fd, &no_sets))?;
            Some((state, WriteKind::Changes, Written::default()))
        }
        InstKind::SubscriptStore { obj, index, .. }
        | InstKind::SubscriptDelete { obj, index, .. } => {
            let state = state(named(*obj)?, Access::Change(None), &no_fd, &no_sets)?;
            let item = tcx
                .str_constant_in(shape, *index, types)
                .map(LiteralValue::Str);
            let stores = stores(item.is_some());
            Some((state, WriteKind::Changes, Written { item, stores }))
        }
        InstKind::AttrStore { obj, attr, .. } | InstKind::AttrDelete { obj, attr } => {
            let fqn = format!("{}.{attr}", named(*obj)?);
            let state = state(&fqn, Access::Bind, &no_fd, &no_sets)?;
            let stores = stores(true);
            Some((state, WriteKind::Assigns, Written { item: None, stores }))
        }
        _ => None,
    }
}

/// How a write changes the state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WriteKind {
    /// Binds or deletes the name or attribute (`self.n += 1`, `self.cache = {}`).
    Assigns,
    /// Changes the container it holds in place (`self.d[k] = v`, `self.items.append(x)`).
    Changes,
}

impl WriteKind {
    pub fn verb(self) -> &'static str {
        match self {
            Self::Assigns => "assigns",
            Self::Changes => "changes",
        }
    }
}

/// A constant a write stores ([`Written::stores`]).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stored {
    None,
    Literal(LiteralValue),
}

/// What a write does inside its state, where heki tells two writes of one state apart
/// ([`may_lose_update`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Written {
    /// The constant key of the item of a dict the write stores or deletes
    /// (`self.stats["leases"] += 1`): a string or an integer. A key heki cannot tell (a
    /// parameter, `True`, a float), an item of another container (`l[-1]` can be `l[2]`), a
    /// binding, and a method call (`clear()`) write the whole state.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item: Option<LiteralValue>,
    /// The constant the write stores in the attribute or global it binds, or in the item of
    /// [`Self::item`]: `None`, a literal, or a module constant bound once.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stores: Option<Stored>,
}

/// Whether two writes of one state can lose each other's update. Writes of two items of a dict
/// under different constant keys change different entries. Two stores of one constant in one
/// place (both bind the attribute or global, or both store under one key) read nothing of the
/// state, so every order of the two leaves that constant.
pub fn may_lose_update(a: &Written, b: &Written) -> bool {
    if let (Some(x), Some(y)) = (&a.item, &b.item)
        && x != y
    {
        return false;
    }
    a.stores.is_none() || a != b
}

/// One write of shared state by a function's own body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StateWrite {
    pub state: StateKey,
    pub kind: WriteKind,
    pub written: Written,
    pub span: Span,
    /// The writing instruction: its block and index.
    pub at: (BlockId, usize),
}

/// What of its caller can run before a call with project callees ([`crate::CallSite::after`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum After {
    /// These calls of the caller with project callees, by their index among the file's call
    /// sites (`calls`), and of the caller's thread starts only those of thread objects loaded
    /// from these states (`started`, [`ThreadStart::state`]).
    Calls {
        calls: Box<[u32]>,
        #[serde(default, skip_serializing_if = "<[_]>::is_empty")]
        started: Box<[StateKey]>,
    },
    /// A thread start of the caller that is one whatever a state holds, or one of more calls
    /// and starts than [`ORDERED_EVENTS`].
    Start,
}

/// How many calls and thread starts of a function [`calls_after`] orders: past that, every call
/// may come after a start.
pub const ORDERED_EVENTS: usize = 64;

/// A thread start [`calls_after`] orders: its instruction when heki places it, and
/// [`ThreadStart::state`].
pub type PlacedStart<'s> = (Option<(BlockId, usize)>, Option<&'s StateKey>);

/// For each call of a function with project callees (`calls`: the index [`After::Calls`] names
/// it by, and its instruction when heki places it), what can run before it ([`After`]): the
/// other such calls and the thread starts (`starts`, each with [`ThreadStart::state`]) from
/// which a path reaches it. A call or start heki does not place may run before any. Each call
/// or start is one walk over the blocks, and there are at most [`ORDERED_EVENTS`] of them.
pub fn calls_after(
    shape: &FnShape<'_>,
    calls: &[(u32, Option<(BlockId, usize)>)],
    starts: &[PlacedStart<'_>],
) -> Vec<Option<After>> {
    if calls.len() + starts.len() > ORDERED_EVENTS {
        return vec![Some(After::Start); calls.len()];
    }
    let reach_of = |at: &Option<(BlockId, usize)>| at.map(|at| AfterStarts::of(shape, &[at]));
    let from_calls: Vec<Option<AfterStarts>> = calls.iter().map(|(_, at)| reach_of(at)).collect();
    let from_starts: Vec<Option<AfterStarts>> = starts.iter().map(|(at, _)| reach_of(at)).collect();
    let reaches = |from: &Option<AfterStarts>, to: Option<(BlockId, usize)>| match (from, to) {
        (Some(from), Some((b, i))) => from.after(b, i),
        _ => true,
    };
    (calls.iter())
        .map(|&(_, at)| {
            let mut started: Vec<StateKey> = Vec::new();
            for ((_, state), from) in starts.iter().zip(&from_starts) {
                match state {
                    _ if !reaches(from, at) => {}
                    None => return Some(After::Start),
                    Some(state) => started.push((*state).clone()),
                }
            }
            let before: Vec<u32> = (calls.iter().zip(&from_calls))
                .filter(|(_, from)| reaches(from, at))
                .map(|(&(index, _), _)| index)
                .collect();
            (!before.is_empty() || !started.is_empty()).then(|| After::Calls {
                calls: before.into_boxed_slice(),
                started: started.into_boxed_slice(),
            })
        })
        .collect()
}

/// A thread start of a function ([`GuardFacts::thread_starts`]): a handoff that starts its
/// thread at the call (a pool's `submit`, `asyncio.to_thread`), or a `start()` call on a thread
/// object. Making a `threading.Thread` or `threading.Timer` starts nothing: no other thread
/// sees what the function does before the `start()`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ThreadStart {
    pub span: Span,
    /// The state the started object is loaded from (`self._t.start()`): a thread start where a
    /// call making one thread object keeps it in that state ([`OneThread::kept_in`]). `None`
    /// for a handoff and for the object a call of the function made
    /// (`threading.Thread(...).start()`, `t = threading.Timer(...)` then `t.start()`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<StateKey>,
}

/// The thread starts of the function of `shape` on the thread objects one of its calls making
/// one gives (`made`), through copies, or on one loaded from a state ([`ThreadStart::state`]),
/// each at its instruction: its `start()` calls (no arguments, not awaited), and its calls with
/// project callees (`calls`, at their instructions) handed a made object it starts nowhere
/// itself. A thread object starts once, so such a callee may be where its thread starts
/// (`def _begin(self, t): t.start()`).
pub fn object_starts(
    tcx: &TypeCtx<'_>,
    shape: &FnShape<'_>,
    types: &FxHashMap<VarId, Val>,
    made: &[VarId],
    calls: &[(BlockId, usize)],
) -> Vec<(ThreadStart, (BlockId, usize))> {
    let mut out = Vec::new();
    let mut started: FxHashSet<VarId> = FxHashSet::default();
    for bb in &shape.f.blocks {
        for (i, inst) in bb.insts.iter().enumerate() {
            let Some(recv) = started_object(&inst.kind) else {
                continue;
            };
            let root = shape.copy_root(recv);
            let state = if made.contains(&root) {
                started.insert(root);
                None
            } else {
                let Some(state) = state_of(tcx, shape, types, recv) else {
                    continue;
                };
                Some(state)
            };
            out.push((
                ThreadStart {
                    span: inst.span,
                    state,
                },
                (bb.id, i),
            ));
        }
    }
    let handed = |v: &VarId| {
        let root = shape.copy_root(*v);
        made.contains(&root) && !started.contains(&root)
    };
    for &(b, i) in calls {
        let inst = &shape.f.block(b).insts[i];
        if inst.kind.operands().iter().any(handed) {
            let start = ThreadStart {
                span: inst.span,
                state: None,
            };
            out.push((start, (b, i)));
        }
    }
    out
}

/// The receiver of a `start()` call of a thread object: no arguments, not awaited.
fn started_object(kind: &InstKind) -> Option<VarId> {
    let InstKind::MethodCall {
        recv,
        method,
        args,
        kwargs,
        is_awaited: false,
        ..
    } = kind
    else {
        return None;
    };
    (method == heki_kb::THREAD_START && args.is_empty() && kwargs.is_empty()).then_some(*recv)
}

/// Whether a thread object loaded from `state` is one a call making one thread object keeps
/// there (`kept`, [`OneThread::kept_in`]): the same global, or the same attribute of a class
/// and a class in its MRO (`mro_of`), which name the instance's attribute differently.
pub fn holds_thread<'k>(
    state: &StateKey,
    mut kept: impl Iterator<Item = &'k StateKey>,
    mro_of: &dyn Fn(&str) -> Vec<String>,
) -> bool {
    kept.any(|k| match (state, k) {
        (StateKey::Attr { class: a, attr: x }, StateKey::Attr { class: b, attr: y }) => {
            x == y && (a == b || mro_of(a).contains(b) || mro_of(b).contains(a))
        }
        _ => state == k,
    })
}

/// How many of the named thread locks held at a write ([`LockedWrite::locks`]) or a call
/// (`CallSite::held_locks`) the facts keep: the outermost ones. A lock past them counts as not
/// held there.
pub const NAMED_LOCKS: usize = 8;

/// A write of shared state made holding a lock heki names ([`GuardFacts::locked_writes`]).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct LockedWrite {
    pub state: StateKey,
    /// The named thread locks held at the write, the outermost first, at most [`NAMED_LOCKS`]
    /// of them; never empty. Nested `with a: with b:` holds both.
    pub locks: Vec<LockKey>,
    pub kind: WriteKind,
    #[serde(default)]
    pub written: Written,
    pub span: Span,
}

/// A write of a project class's attribute through an object that is no shared state heki names
/// (`cache._entries = {}` of a parameter `cache: Cache`), made holding a named thread lock
/// ([`GuardFacts::locked_field_writes`]): `guarded-by` of a `write-owners` contract compares the
/// lock it names with these.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct LockedFieldWrite {
    /// The named thread locks held at the write, as in [`LockedWrite::locks`].
    pub locks: Vec<LockKey>,
    pub span: Span,
}

/// A read a `read-owners` contract with `guarded-by` may judge, made holding a lock heki names
/// ([`GuardFacts::locked_reads`]).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct LockedRead {
    pub span: Span,
    /// The named thread locks held at the read, as [`LockedWrite::locks`].
    pub locks: Vec<LockKey>,
}

/// A function's `EFF117` facts (`EffectSummary::guarded`; computed only while the rule runs,
/// `OptInFacts::guarded`). Local facts: callers read them at their calls of the function.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GuardFacts {
    /// The named thread locks the function holds on every normal return, which it took itself:
    /// a helper taking a lock for its caller (`def _acquire(self): self._lock.acquire()`).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub returns_holding: BTreeSet<LockKey>,
    /// The function's own writes of shared state made holding a named thread lock, each with
    /// the named locks held there.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub locked_writes: Vec<LockedWrite>,
    /// The function's own writes of project class attributes ([`crate::TypedFieldWriteSite`])
    /// that are no write of [`Self::locked_writes`], made holding a named thread lock.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub locked_field_writes: Vec<LockedFieldWrite>,
    /// The function's reads of an attribute or a module's name a `read-owners` contract with
    /// `guarded-by` names, made holding a named thread lock, each with the named locks held
    /// there (`Contracts::guarded_read`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub locked_reads: Vec<LockedRead>,
    /// The locks the function binds to a `threading.Condition` made on a named thread lock
    /// ([`condition_bindings`]), each with that lock, or `None` where it also binds the name to
    /// something else. Taking such a condition takes its lock ([`Conditions::lock_of`]).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub conditions: BTreeMap<LockKey, Option<LockKey>>,
    /// The state every return of the function tests for a live thread: a live thread there
    /// makes every value it returns true (`return self._t is not None and self._t.is_alive()`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub returns_alive: Option<StateKey>,
    /// The attributes a method binds through `self`, each with the weakest of what those
    /// bindings hold ([`SelfBinding`]).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub self_stores: BTreeMap<String, SelfBinding>,
    /// The function's own thread starts.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub thread_starts: Vec<ThreadStart>,
}

/// What a binding of an attribute through `self` holds ([`GuardFacts::self_stores`]), from the
/// weakest kind to the strongest.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum SelfBinding {
    /// Any value, `None` too.
    Any,
    /// A value that is never `None`: a parameter whose annotation names one class and leaves
    /// `None` out, with no `None` default, or a join of such values and objects the method makes,
    /// each taken where a test of it finds it set (`given or {}`, the fall-through past
    /// `if given is None: given = {}`).
    Set,
    /// An object the method makes itself (a new container, an instance a class call makes).
    Made,
}

impl GuardFacts {
    pub fn is_empty(&self) -> bool {
        self.thread_starts.is_empty()
            && self.returns_holding.is_empty()
            && self.locked_writes.is_empty()
            && self.locked_field_writes.is_empty()
            && self.locked_reads.is_empty()
            && self.returns_alive.is_none()
            && self.self_stores.is_empty()
            && self.conditions.is_empty()
    }

    /// Copy with every source location zeroed (Early Cutoff).
    pub(crate) fn without_locations(&self) -> Self {
        let mut out = self.clone();
        for w in &mut out.locked_writes {
            w.span = Span { start: 0, end: 0 };
        }
        for w in &mut out.locked_field_writes {
            w.span = Span { start: 0, end: 0 };
        }
        for r in &mut out.locked_reads {
            r.span = Span { start: 0, end: 0 };
        }
        for t in &mut out.thread_starts {
            t.span = Span { start: 0, end: 0 };
        }
        out
    }
}

/// What the receiver of a function's code is, for a name it reads.
enum Receiver {
    /// The instance a method of the class (fully qualified) runs on.
    Instance(String),
    /// A class or module, fully qualified.
    Named(String),
}

/// Where the function of `shape` (or the method a scope nested in it reads `self` from) runs on
/// an instance: the class, fully qualified, when `var` copies that method's first parameter.
fn receiver(
    tcx: &TypeCtx<'_>,
    shape: &FnShape<'_>,
    types: &FxHashMap<VarId, Val>,
    var: VarId,
) -> Option<Receiver> {
    let (f, var) = (shape.f, shape.copy_root(var));
    let method = |g: &IrFunction, param: u8| {
        let class = g.owner_class_qualname.as_ref()?;
        let fqn = format!("{}.{class}", tcx.module_name());
        let any = heki_ast::Branches::Any;
        let named = g.has_decorator(&["classmethod", "staticmethod"], any);
        match (param, named) {
            (0, false) => Some(Receiver::Instance(fqn)),
            (0, true) if g.has_decorator(&["classmethod"], any) => Some(Receiver::Named(fqn)),
            _ => None,
        }
    };
    if f.params.first().is_some_and(|p| p.var == var) {
        return method(f, 0);
    }
    match shape.inst(var).map(|i| &i.kind) {
        Some(InstKind::LoadDeref { name, .. }) => {
            let (g, param) = tcx.captured_param(f, name)?;
            method(g, param)
        }
        _ => match types.get(&var) {
            Some(Val::Ref(fqn)) => Some(Receiver::Named(tcx.project.canonical(fqn))),
            _ => None,
        },
    }
}

/// Whether the class (fully qualified) keeps its instances' attributes per thread.
fn thread_local_class(tcx: &TypeCtx<'_>, class: &str) -> bool {
    let local = |c: &str| heki_kb::THREAD_LOCAL_CLASSES.contains(&c);
    local(class) || tcx.project.mro_of(class).iter().any(|c| local(c))
}

/// The object `var` reaches as shared state: an attribute of the method's instance, of a class,
/// or of a module ([`attribute_got`] included), or a module global (through copies).
fn state_of(
    tcx: &TypeCtx<'_>,
    shape: &FnShape<'_>,
    types: &FxHashMap<VarId, Val>,
    var: VarId,
) -> Option<StateKey> {
    match &shape.inst(shape.copy_root(var))?.kind {
        InstKind::AttrLoad { obj, attr, .. } => attr_state(tcx, shape, types, *obj, attr),
        InstKind::LoadGlobal { name, .. } => Some(StateKey::Global(tcx.global_fqn(name))),
        kind => {
            let (obj, attr) = attribute_got(tcx, shape, types, kind)?;
            attr_state(tcx, shape, types, obj, &attr)
        }
    }
}

/// The object and the attribute a call of the builtin `getattr` reads, under a constant name
/// ([`TypeCtx::str_constant_in`]): `getattr(obj, NAME)`, or `getattr(obj, NAME, None)`, whose
/// value is the attribute wherever code entering it or calling its methods goes on (`None` has
/// neither `__enter__` nor `append`).
fn attribute_got(
    tcx: &TypeCtx<'_>,
    shape: &FnShape<'_>,
    types: &FxHashMap<VarId, Val>,
    kind: &InstKind,
) -> Option<(VarId, String)> {
    let (_, _, args) = crate::resolver::plain_call(kind, &["builtins.getattr"], |v| types.get(&v))?;
    let (obj, name) = match *args {
        [obj, name] => (obj, name),
        [obj, name, default] if is_none(shape, default) => (obj, name),
        _ => return None,
    };
    Some((obj, tcx.str_constant_in(shape, name, types)?))
}

/// Whether `var` is the constant `None` (through copies).
pub(crate) fn is_none(shape: &FnShape<'_>, var: VarId) -> bool {
    shape.inst(shape.copy_root(var)).is_some_and(|i| {
        matches!(
            i.kind,
            InstKind::Const {
                literal: ConstLiteral::None,
                ..
            }
        )
    })
}

/// The constant `var` holds ([`Written::stores`]).
fn stored(
    tcx: &TypeCtx<'_>,
    shape: &FnShape<'_>,
    types: &FxHashMap<VarId, Val>,
    var: VarId,
) -> Option<Stored> {
    if is_none(shape, var) {
        return Some(Stored::None);
    }
    tcx.literal_in(shape, var, types).map(Stored::Literal)
}

/// The constant key `index` gives an item of the container `obj` ([`Written::item`]).
fn item_key(
    tcx: &TypeCtx<'_>,
    shape: &FnShape<'_>,
    types: &FxHashMap<VarId, Val>,
    obj: VarId,
    index: VarId,
) -> Option<LiteralValue> {
    if container(types, shape.copy_root(obj)) != Some(ContainerKind::Dict) {
        return None;
    }
    (tcx.str_constant_in(shape, index, types)
        .map(LiteralValue::Str))
    .or_else(|| {
        tcx.int_constant_in(shape, index, types)
            .map(LiteralValue::Int)
    })
}

/// The attribute `attr` of `obj` as shared state.
fn attr_state(
    tcx: &TypeCtx<'_>,
    shape: &FnShape<'_>,
    types: &FxHashMap<VarId, Val>,
    obj: VarId,
    attr: &str,
) -> Option<StateKey> {
    match receiver(tcx, shape, types, obj)? {
        Receiver::Instance(class) if !thread_local_class(tcx, &class) => Some(StateKey::Attr {
            class,
            attr: attr.to_owned(),
        }),
        Receiver::Instance(_) => None,
        Receiver::Named(fqn) => Some(StateKey::Global(
            tcx.project.canonical(&format!("{fqn}.{attr}")),
        )),
    }
}

/// The builtin container kind of a value heki types as one, also as one candidate
/// ([`Val::closed`]).
fn container(types: &FxHashMap<VarId, Val>, var: VarId) -> Option<ContainerKind> {
    match types.get(&var).map(Val::closed) {
        Some(Val::Inst(class, _)) => ContainerKind::of_class(class),
        _ => None,
    }
}

/// The write of shared state `kind` makes in the function of `shape`: a write of process state
/// ([`process_written`]), an assignment or deletion
/// of an attribute of the instance, a class, or a module, or of a global the function declares
/// `global`; an item store or delete, or a mutating method call, on a builtin container such
/// state holds. With it, what the write does inside the state ([`Written`]).
pub fn state_written(
    tcx: &TypeCtx<'_>,
    shape: &FnShape<'_>,
    types: &FxHashMap<VarId, Val>,
    kind: &InstKind,
) -> Option<(StateKey, WriteKind, Written)> {
    if let Some(write) = process_written(tcx, shape, types, kind) {
        return Some(write);
    }
    let changed = |obj: VarId, written: Written| {
        container(types, shape.copy_root(obj))?;
        Some((
            state_of(tcx, shape, types, obj)?,
            WriteKind::Changes,
            written,
        ))
    };
    // The value a binding or an item store stores. A delete stores none.
    let value = match kind {
        InstKind::AttrStore { value, .. }
        | InstKind::StoreGlobal { value, .. }
        | InstKind::SubscriptStore { value, .. } => Some(*value),
        _ => None,
    };
    let binds = || Written {
        item: None,
        stores: value.and_then(|v| stored(tcx, shape, types, v)),
    };
    // A slice is no constant, so a slice store has no key.
    let item = |obj: VarId, index: VarId| {
        let item = item_key(tcx, shape, types, obj, index);
        let stores = (item.as_ref().zip(value)).and_then(|(_, v)| stored(tcx, shape, types, v));
        Written { item, stores }
    };
    match kind {
        InstKind::AttrStore { obj, attr, .. } | InstKind::AttrDelete { obj, attr } => {
            if matches!(types.get(&shape.copy_root(*obj)), Some(Val::Inst(c, _)) if thread_local_class(tcx, c))
            {
                return None;
            }
            Some((
                attr_state(tcx, shape, types, *obj, attr)?,
                WriteKind::Assigns,
                binds(),
            ))
        }
        InstKind::StoreGlobal { name, .. }
        | InstKind::Delete {
            name, global: true, ..
        } if !shape.f.is_module_body => Some((
            StateKey::Global(tcx.global_fqn(name)),
            WriteKind::Assigns,
            binds(),
        )),
        InstKind::SubscriptStore { obj, index, .. }
        | InstKind::SubscriptDelete { obj, index, .. } => changed(*obj, item(*obj, *index)),
        InstKind::MethodCall { recv, method, .. } => {
            let kind = container(types, shape.copy_root(*recv))?;
            if !kind.mutators().contains(&method.as_str()) {
                return None;
            }
            changed(*recv, Written::default())
        }
        _ => None,
    }
}

/// The own writes of shared state of the function of `shape` in the blocks a run reaches
/// (`live`).
pub fn state_writes(
    tcx: &TypeCtx<'_>,
    shape: &FnShape<'_>,
    types: &FxHashMap<VarId, Val>,
    live: &crate::ownership::Live,
) -> Vec<StateWrite> {
    let f = shape.f;
    if f.is_module_body || f.is_class_body {
        return Vec::new();
    }
    let mut out = Vec::new();
    for bb in f.blocks.iter().filter(|b| live.block(b.id)) {
        for (i, inst) in bb.insts.iter().enumerate() {
            if let Some((state, kind, written)) = state_written(tcx, shape, types, &inst.kind) {
                out.push(StateWrite {
                    state,
                    kind,
                    written,
                    span: inst.span,
                    at: (bb.id, i),
                });
            }
        }
    }
    out
}

/// The lazy initialization branches of the function of `shape` that no run on a built instance
/// takes ([`crate::guards::lazy_init_branches`]), as the edges from each test to the block only
/// its "unset" outcome leads to: a `None` or presence test of an attribute of the instance a
/// method runs on, where `holds_value` says what the attribute holds is never `None` (the
/// types leave `None` out) and every instance holds it once built
/// ([`crate::resolver::ProjectDecls::held_once_built`]). Code that also runs while the
/// instance is built may take them: the caller asks only for code that does not.
pub fn untaken_lazy_inits(
    tcx: &TypeCtx<'_>,
    shape: &FnShape<'_>,
    types: &FxHashMap<VarId, Val>,
    holds_value: impl Fn(&StateKey) -> bool,
) -> Vec<(BlockId, BlockId)> {
    use crate::guards::Unset;
    let held = |obj: VarId, attr: &str| match receiver(tcx, shape, types, obj) {
        Some(Receiver::Instance(class)) => {
            let state = StateKey::Attr {
                class: class.clone(),
                attr: attr.to_owned(),
            };
            holds_value(&state) && tcx.project.held_once_built(&class, attr)
        }
        _ => false,
    };
    (crate::guards::lazy_init_branches(shape).into_iter())
        .filter(|b| matches!(b.unset, Unset::None | Unset::Missing) && held(b.obj, &b.attr))
        .map(|b| (b.test, b.init))
        .collect()
}

/// Whether `var` is a thread lock: typed as an instance of a catalog class flagged
/// `sync_lock_or_tx`, also as one candidate ([`Val::closed`]). A variable a closure reads is typed
/// so when the enclosing function binds it to one and no nested scope rebinds it.
fn is_thread_lock(tcx: &TypeCtx<'_>, types: &FxHashMap<VarId, Val>, var: VarId) -> bool {
    match types.get(&var).map(Val::closed) {
        Some(Val::Inst(class, _)) => tcx.catalog(class).is_some_and(|e| e.sync_lock_or_tx),
        _ => false,
    }
}

/// How the function of `shape` names the lock `var`.
fn lock_key(
    tcx: &TypeCtx<'_>,
    shape: &FnShape<'_>,
    types: &FxHashMap<VarId, Val>,
    var: VarId,
) -> LockKey {
    let state = state_of(tcx, shape, types, var);
    match state {
        Some(StateKey::Attr { attr, .. }) => LockKey::SelfAttr(attr),
        Some(StateKey::Global(fqn)) => LockKey::Global(fqn),
        Some(StateKey::Process(_)) | None => LockKey::Unnamed,
    }
}

/// [`GuardFacts::conditions`] of the function of `shape`: each attribute of the instance a
/// method runs on, and each global, it binds to `threading.Condition(lock)` of a thread lock it
/// names (`self._cond = threading.Condition(self._lock)`), with that lock's key, or `None` where
/// it binds the same name to anything else too. A module body's other bindings of globals and a
/// method's other bindings through `self` are not kept: the global is no condition of the
/// module's, and [`GuardFacts::self_stores`] holds the attribute. A global another function
/// binds after `global name` is kept with what it binds.
pub fn condition_bindings(
    tcx: &TypeCtx<'_>,
    shape: &FnShape<'_>,
    types: &FxHashMap<VarId, Val>,
) -> BTreeMap<LockKey, Option<LockKey>> {
    let f = shape.f;
    let globals = std::cell::OnceCell::new();
    let mut found: BTreeMap<LockKey, Vec<Option<LockKey>>> = BTreeMap::new();
    for inst in f.blocks.iter().flat_map(|b| &b.insts) {
        let (target, value) = match &inst.kind {
            InstKind::AttrStore { obj, attr, value } => {
                match attr_state(tcx, shape, types, *obj, attr) {
                    Some(StateKey::Attr { .. }) => (LockKey::SelfAttr(attr.clone()), *value),
                    _ => continue,
                }
            }
            InstKind::StoreGlobal { name, value } => {
                (LockKey::Global(tcx.global_fqn(name)), *value)
            }
            _ => continue,
        };
        let lock = condition_lock(tcx, shape, types, value, &globals);
        found.entry(target).or_default().push(lock);
    }
    (found.into_iter())
        .filter(|(target, locks)| {
            let other_global = matches!(target, LockKey::Global(_)) && !f.is_module_body;
            other_global || locks.iter().any(Option::is_some)
        })
        .map(|(target, locks)| {
            let first = locks[0].clone();
            let lock = first.filter(|l| locks.iter().all(|x| x.as_ref() == Some(l)));
            (target, lock)
        })
        .collect()
}

/// The named thread lock `var` holds a `threading.Condition` made on: the value of
/// `threading.Condition(lock)` with `lock` a thread lock [`lock_key`] names. `globals`: the
/// module body's [`BodyGlobals`], indexed at its first use.
fn condition_lock<'f>(
    tcx: &TypeCtx<'_>,
    shape: &FnShape<'f>,
    types: &FxHashMap<VarId, Val>,
    var: VarId,
    globals: &std::cell::OnceCell<BodyGlobals<'f>>,
) -> Option<LockKey> {
    let made = shape.inst(shape.copy_root(var))?;
    let (_, _, args) =
        crate::resolver::plain_call(&made.kind, &["threading.Condition"], |v| types.get(&v))?;
    let [lock] = *args else {
        return None;
    };
    if !is_thread_lock(tcx, types, lock) {
        return None;
    }
    match lock_key(tcx, shape, types, lock) {
        LockKey::Unnamed if shape.f.is_module_body => (globals
            .get_or_init(|| BodyGlobals::of(shape)))
        .bound_once(shape, lock)
        .map(|name| LockKey::Global(tcx.global_fqn(name))),
        LockKey::Unnamed => None,
        key => Some(key),
    }
}

/// The globals a module body binds, indexed once per body: a body binding many conditions
/// looks up each one's lock here instead of scanning its stores again.
struct BodyGlobals<'f> {
    /// By the object a store binds (its copy root), the first global bound to it.
    first: FxHashMap<VarId, &'f str>,
    /// How many stores bind each global.
    stores: FxHashMap<&'f str, usize>,
}

impl<'f> BodyGlobals<'f> {
    fn of(shape: &FnShape<'f>) -> Self {
        let mut out = Self {
            first: FxHashMap::default(),
            stores: FxHashMap::default(),
        };
        for inst in shape.f.blocks.iter().flat_map(|b| &b.insts) {
            if let InstKind::StoreGlobal { name, value } = &inst.kind {
                out.first
                    .entry(shape.copy_root(*value))
                    .or_insert(name.as_str());
                *out.stores.entry(name.as_str()).or_default() += 1;
            }
        }
        out
    }

    /// The global the body binds once to the object `var` holds: the body reads a global it
    /// has bound as the value it stored (`_COND = threading.Condition(_LOCK)` hands the
    /// `threading.Lock()` the body bound to `_LOCK`).
    fn bound_once(&self, shape: &FnShape<'f>, var: VarId) -> Option<&'f str> {
        let name = *self.first.get(&shape.copy_root(var))?;
        (self.stores[&name] == 1).then_some(name)
    }
}

/// The conditions of the project's classes and modules ([`GuardFacts::conditions`], joined by
/// [`Self::of`]): a lock that is a `threading.Condition` made on another names that lock.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Conditions {
    /// By the class (fully qualified) whose methods bind the attribute through `self`, then the
    /// attribute: the lock every such binding makes the condition on, or `None` where a binding
    /// is anything else or another lock, also for a class binding such an attribute only
    /// otherwise.
    attrs: BTreeMap<(String, String), Option<LockKey>>,
    /// By the global's fqn, likewise for the functions binding it.
    globals: BTreeMap<String, Option<LockKey>>,
}

impl Conditions {
    /// The conditions of the project's functions: a method's bindings count for the class it is
    /// defined in, and any binding through `self` of the attribute in a method of that class that
    /// is no such condition ([`GuardFacts::self_stores`]) leaves the attribute its own lock.
    pub fn of(index: &crate::ProjectIndex) -> Self {
        let mut out = Self::default();
        let functions = || index.files.values().flat_map(|f| &f.functions);
        for (key, facts) in functions().filter_map(|(k, s)| Some((k, s.guarded.as_ref()?))) {
            // A binding through `self` is made in a method: its class is never empty.
            let class = defining_class(key).unwrap_or_default();
            for (target, lock) in &facts.conditions {
                match target {
                    LockKey::SelfAttr(attr) => {
                        join_lock(out.attrs.entry((class.clone(), attr.clone())), lock);
                    }
                    _ => join_lock(out.globals.entry(target.name().unwrap_or_default()), lock),
                }
            }
        }
        if out.attrs.is_empty() {
            return out;
        }
        let names: BTreeSet<String> = out.attrs.keys().map(|(_, a)| a.clone()).collect();
        // A class binding one of those attributes otherwise: the attribute is its own lock there,
        // in the class and in its subclasses.
        for (key, facts) in functions().filter_map(|(k, s)| Some((k, s.guarded.as_ref()?))) {
            let class = defining_class(key).unwrap_or_default();
            for attr in (facts.self_stores.keys()).filter(|a| names.contains(*a)) {
                if !facts
                    .conditions
                    .contains_key(&LockKey::SelfAttr(attr.clone()))
                {
                    out.attrs.insert((class.clone(), attr.clone()), None);
                }
            }
        }
        out
    }

    /// The lock `key` takes, in the names of a method of `class` (fully qualified, `None` outside
    /// a class): the lock of a condition the class, or the first class along its MRO binding the
    /// attribute, or the global's module, makes on one; else `key` itself.
    pub fn lock_of(
        &self,
        decls: &crate::ProjectDecls,
        class: Option<&str>,
        key: &LockKey,
    ) -> LockKey {
        let found = match key {
            LockKey::SelfAttr(attr) => class.and_then(|class| {
                (decls.mro_of(class).into_iter()).find_map(|c| self.attrs.get(&(c, attr.clone())))
            }),
            _ => key.name().and_then(|fqn| self.globals.get(&fqn)),
        };
        found.cloned().flatten().unwrap_or_else(|| key.clone())
    }
}

/// The class (fully qualified) a function defined in a class body is defined in: the qualified
/// name without its last part, in the function's module. `None` for a function of the module.
pub fn defining_class(key: &FuncKey) -> Option<String> {
    (key.qualname.rsplit_once('.')).map(|(c, _)| format!("{}.{c}", key.module))
}

/// Join one more binding's lock into what the bindings of one name found so far make it.
fn join_lock(
    entry: std::collections::btree_map::Entry<'_, impl Ord, Option<LockKey>>,
    lock: &Option<LockKey>,
) {
    use std::collections::btree_map::Entry;
    match entry {
        Entry::Vacant(v) => {
            v.insert(lock.clone());
        }
        Entry::Occupied(mut o) => {
            if o.get() != lock {
                o.insert(None);
            }
        }
    }
}

/// How an instruction takes or gives back a thread lock.
enum Step {
    Take(VarId, bool),
    Release(LockKey),
    Exit(VarId),
}

fn step(
    tcx: &TypeCtx<'_>,
    shape: &FnShape<'_>,
    types: &FxHashMap<VarId, Val>,
    kind: &InstKind,
) -> Option<Step> {
    match kind {
        InstKind::EnterWith {
            mgr,
            is_async: false,
            ..
        } if is_thread_lock(tcx, types, *mgr) => Some(Step::Take(*mgr, true)),
        InstKind::ExitWith { mgr, .. } => Some(Step::Exit(*mgr)),
        InstKind::MethodCall {
            recv,
            method,
            is_awaited: false,
            ..
        } if is_thread_lock(tcx, types, *recv) => match method.as_str() {
            "acquire" => Some(Step::Take(*recv, false)),
            "release" => Some(Step::Release(lock_key(tcx, shape, types, *recv))),
            _ => None,
        },
        _ => None,
    }
}

/// Where a function certainly holds thread locks, and which ([`Self::held_at`]).
pub struct LockPoints {
    /// The locks held while each instruction runs, the outermost first, where one is.
    held: FxHashMap<(BlockId, usize), Vec<LockKey>>,
    /// The named locks the function took itself and holds on every normal return.
    returns_holding: BTreeSet<LockKey>,
    /// The instructions that run after a `release()` of a lock the function does not take
    /// itself on every path (one its callers hold), where one is.
    released_entry: FxHashSet<(BlockId, usize)>,
}

impl LockPoints {
    /// The thread lock steps of `f`, with the locks the calls at each instruction take for it
    /// (`taken_by_call`: the callees' [`GuardFacts::returns_holding`] in `f`'s names; nothing
    /// while the callees' facts are not known). One pass over the instructions after the
    /// dataflows, which keep a bit per acquisition and per lock released.
    pub fn of(
        tcx: &TypeCtx<'_>,
        shape: &FnShape<'_>,
        types: &FxHashMap<VarId, Val>,
        live: &crate::ownership::Live,
        taken_by_call: &dyn Fn(BlockId, usize, &Inst) -> Vec<LockKey>,
    ) -> Self {
        let f = shape.f;
        let mut taken: Acquisitions<LockKey> = Acquisitions::default();
        let mut changes = FxHashMap::default();
        let mut releases: Vec<((BlockId, usize), LockKey)> = Vec::new();
        let mut steps: Vec<((BlockId, usize), Step)> = Vec::new();
        for bb in f.blocks.iter().filter(|b| live.block(b.id)) {
            for (i, inst) in bb.insts.iter().enumerate() {
                if let Some(s) = step(tcx, shape, types, &inst.kind) {
                    steps.push(((bb.id, i), s));
                    continue;
                }
                // One acquisition per instruction: the first lock its calls take.
                if let Some(lock) = taken_by_call(bb.id, i, inst).into_iter().next() {
                    let k = taken.add(inst.span, None, lock);
                    changes.insert((bb.id, i), Change::Take(k));
                }
            }
        }
        for (at, s) in &steps {
            if let Step::Take(lock, with) = s {
                let key = lock_key(tcx, shape, types, *lock);
                let span = f.block(at.0).insts[at.1].span;
                let k = taken.add(span, with.then_some(*lock), key);
                changes.insert(*at, Change::Take(k));
            }
        }
        for (at, s) in &steps {
            match s {
                Step::Exit(mgr) => {
                    let span = f.block(at.0).insts[at.1].span;
                    changes.insert(*at, Change::Give(taken.exited(*mgr, span)));
                }
                Step::Release(key) => {
                    changes.insert(*at, Change::Give(taken.released(|k| k == key)));
                    releases.push((*at, key.clone()));
                }
                Step::Take(..) => {}
            }
        }
        let mut held: FxHashMap<(BlockId, usize), Vec<LockKey>> = if releases.is_empty() {
            FxHashMap::default()
        } else {
            let steps = Budget::unmetered("heki_effect::guarded::released_later");
            released_later(shape, &taken, &changes, &releases, &steps)
        };
        let released_entry = released_entry(shape, &taken, &releases);
        let mut returns_holding: Option<BTreeSet<LockKey>> = None;
        if !taken.is_empty() {
            let entry = held::at_entry(shape, taken.len(), |b, i| changes.get(&(b, i)));
            for (b, state) in entry.into_iter().enumerate() {
                let Some(mut state) = state else { continue };
                let bb = &f.blocks[b];
                for i in 0..bb.insts.len() {
                    let mut here: Vec<(u32, LockKey)> = (state.ones())
                        .map(|k| (taken.span(k).start, taken.item(k).clone()))
                        .collect();
                    if !here.is_empty() {
                        here.sort();
                        let keys = held.entry((bb.id, i)).or_default();
                        let mut ordered: Vec<LockKey> = here.into_iter().map(|(_, k)| k).collect();
                        for k in std::mem::take(keys) {
                            if !ordered.contains(&k) {
                                ordered.push(k);
                            }
                        }
                        *keys = ordered;
                    }
                    state.apply(changes.get(&(bb.id, i)));
                }
                if matches!(bb.terminator, Terminator::Return(_)) {
                    let named: BTreeSet<LockKey> = (state.ones())
                        .map(|k| taken.item(k).clone())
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
            released_entry,
        }
    }

    /// Whether the function holds no thread lock anywhere, nor when it returns.
    pub fn is_empty(&self) -> bool {
        self.held.is_empty() && self.returns_holding.is_empty()
    }

    /// The thread locks certainly held while instruction `i` of block `b` runs, the outermost
    /// first; empty when none is.
    pub fn held_at(&self, b: BlockId, i: usize) -> &[LockKey] {
        self.held.get(&(b, i)).map_or(&[], Vec::as_slice)
    }

    /// The named thread locks certainly held while instruction `i` of block `b` runs, the
    /// outermost first, at most [`NAMED_LOCKS`] of them.
    pub fn named_at(&self, b: BlockId, i: usize) -> Vec<LockKey> {
        (self.held_at(b, i).iter())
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

/// The points of a function that a path from one of its thread starts reaches, over normal and
/// exception edges ([`Self::of`]): a point no path reaches runs before every thread the function
/// starts, in the same call of the function.
#[derive(Debug, Default)]
pub struct AfterStarts {
    /// The blocks a path from a start reaches past the start's own block (a loop reaches it
    /// again).
    blocks: FxHashSet<BlockId>,
    /// The first start of each block holding one.
    first: FxHashMap<BlockId, usize>,
}

impl AfterStarts {
    /// The points after the starts at `starts` (block and instruction).
    pub fn of(shape: &FnShape<'_>, starts: &[(BlockId, usize)]) -> Self {
        let mut first: FxHashMap<BlockId, usize> = FxHashMap::default();
        for &(b, i) in starts {
            first
                .entry(b)
                .and_modify(|at| *at = (*at).min(i))
                .or_insert(i);
        }
        let mut blocks = FxHashSet::default();
        // Each block is visited once; the walk ends.
        let steps = Budget::unmetered("heki_effect::guarded::AfterStarts");
        let _ = reach(
            &steps,
            first.keys().flat_map(|&b| shape.succs(b)),
            |b, out| out.extend(shape.succs(b)),
            |b| {
                blocks.insert(b);
                Visit::<()>::Expand
            },
        );
        Self { blocks, first }
    }

    /// Whether a path from a start reaches instruction `i` of block `b`.
    pub fn after(&self, b: BlockId, i: usize) -> bool {
        self.blocks.contains(&b) || self.first.get(&b).is_some_and(|&at| at < i)
    }
}

/// The instructions every path to which passed a `release()` of a lock the function takes
/// nowhere itself (a forward must-dataflow with one bit, set by those releases).
fn released_entry(
    shape: &FnShape<'_>,
    taken: &Acquisitions<LockKey>,
    releases: &[((BlockId, usize), LockKey)],
) -> FxHashSet<(BlockId, usize)> {
    let foreign: FxHashMap<(BlockId, usize), Change> = (releases.iter())
        .filter(|(_, key)| taken.released(|k| k == key).is_empty())
        .map(|(at, _)| (*at, Change::Take(0)))
        .collect();
    let mut out = FxHashSet::default();
    if foreign.is_empty() {
        return out;
    }
    let entry = held::at_entry(shape, 1, |b, i| foreign.get(&(b, i)));
    for (b, state) in entry.into_iter().enumerate() {
        let Some(mut state) = state else { continue };
        let bb = &shape.f.blocks[b];
        for i in 0..bb.insts.len() {
            if !state.is_empty() {
                out.insert((bb.id, i));
            }
            state.apply(foreign.get(&(bb.id, i)));
        }
    }
    out
}

/// The locks given back by `release()` on every path from each instruction of the function
/// before they are taken again: a backward must-dataflow over the blocks, exception edges
/// included, with a bit per lock released (at most 63). A block from which no path leaves the
/// function gives back nothing.
fn released_later(
    shape: &FnShape<'_>,
    taken: &Acquisitions<LockKey>,
    changes: &FxHashMap<(BlockId, usize), Change>,
    releases: &[((BlockId, usize), LockKey)],
    budget: &Budget,
) -> FxHashMap<(BlockId, usize), Vec<LockKey>> {
    let f = shape.f;
    let mut keys: Vec<&LockKey> = releases.iter().map(|(_, k)| k).collect();
    keys.sort();
    keys.dedup();
    keys.truncate(63);
    let bit = |k: &LockKey| keys.iter().position(|x| *x == k).map(|b| 1u64 << b);
    let full: u64 = (1u64 << keys.len()) - 1;
    let released: FxHashMap<(BlockId, usize), u64> = (releases.iter())
        .filter_map(|(at, k)| Some((*at, bit(k)?)))
        .collect();
    // Taking a lock again ends what a later release gives back of it.
    let retaken = |at: (BlockId, usize)| match changes.get(&at) {
        Some(Change::Take(k)) => bit(taken.item(*k)).unwrap_or(0),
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
                    let held: Vec<LockKey> = (0..keys.len())
                        .filter(|k| state & (1u64 << k) != 0)
                        .map(|k| keys[k].clone())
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

/// The thread a call making one thread object makes (`heki_kb::UnawaitedCall::one_thread`), as
/// the function making it keeps and tests it ([`crate::UnawaitedHandoff::one_thread`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OneThread {
    /// The call is in a loop of the function: each pass makes a thread.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub in_loop: bool,
    /// The thread runs a method bound to the instance the function runs on.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub on_self: bool,
    /// The state the function stores the thread object in, in the block of the call.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kept_in: Option<StateKey>,
    /// How the function found no live thread in [`Self::kept_in`] on every path to the call.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub found_dead: Option<FoundDead>,
}

/// How a function found no live thread in a state before a call ([`OneThread::found_dead`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FoundDead {
    /// By its own test (`if self._t is None or not self._t.is_alive():`).
    Test,
    /// By a call on `self` that returned false, to these functions: their
    /// [`GuardFacts::returns_alive`] tell whether it tests the state.
    Calls(Vec<FuncKey>),
}

/// What the truth of a value tells of the thread a state holds ([`alive_makes`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AliveTest {
    /// A live thread in the state makes the value as asked.
    State(StateKey),
    /// The value is what a call on `self` (the receiver, and the method) returns: what its
    /// callees return tells.
    SelfCall(VarId, String),
}

/// Whether a live thread in some state makes `v` true (`truthy`) or false, read from how `v` is
/// computed: `t.is_alive()`, `t is not None`, `t` itself (a thread object is true), `not`, and
/// a phi whose every value says so of the same state (`a and b`, `a or b`). A thread object is
/// told by the state it is loaded from. Each value read takes a step of `steps`.
pub fn alive_makes(
    tcx: &TypeCtx<'_>,
    shape: &FnShape<'_>,
    types: &FxHashMap<VarId, Val>,
    v: VarId,
    truthy: bool,
    steps: &Budget,
) -> Option<AliveTest> {
    let (v, truthy) = without_not(shape, v, truthy, steps)?;
    let heki_ir::walk::Def::Phi(b, i) = shape.def(v) else {
        return alive_test(tcx, shape, types, v, truthy);
    };
    let phi = &shape.f.block(b).phis[i as usize];
    let mut answers = phi.incoming.iter().map(|(_, x)| {
        let (x, truthy) = without_not(shape, *x, truthy, steps)?;
        alive_test(tcx, shape, types, x, truthy)
    });
    let first = answers.next()??;
    answers.all(|a| a.as_ref() == Some(&first)).then_some(first)
}

/// The value `v` negates through `not`s, and whether it is asked true or false then.
fn without_not(
    shape: &FnShape<'_>,
    mut v: VarId,
    mut truthy: bool,
    steps: &Budget,
) -> Option<(VarId, bool)> {
    loop {
        steps.take(1).then_some(())?;
        v = shape.copy_root(v);
        match shape.inst(v).map(|i| &i.kind) {
            Some(InstKind::UnaryOp {
                op: UnaryOpKind::Not,
                operand,
                ..
            }) => (v, truthy) = (*operand, !truthy),
            _ => return Some((v, truthy)),
        }
    }
}

/// [`alive_makes`] of a value no phi or `not` defines.
fn alive_test(
    tcx: &TypeCtx<'_>,
    shape: &FnShape<'_>,
    types: &FxHashMap<VarId, Val>,
    v: VarId,
    truthy: bool,
) -> Option<AliveTest> {
    let none = |x: VarId| {
        matches!(
            shape.inst(shape.copy_root(x)).map(|i| &i.kind),
            Some(InstKind::Const {
                literal: ConstLiteral::None,
                ..
            })
        )
    };
    let state = |x: VarId| state_of(tcx, shape, types, x).map(AliveTest::State);
    match &shape.inst(v)?.kind {
        InstKind::Compare { op, lhs, rhs, .. }
            if matches!(op, CompareOpKind::Is | CompareOpKind::IsNot)
                && (*op == CompareOpKind::IsNot) == truthy =>
        {
            let tested = [(lhs, rhs), (rhs, lhs)]
                .into_iter()
                .find(|(_, x)| none(**x));
            tested.and_then(|(t, _)| state(*t))
        }
        InstKind::MethodCall {
            recv,
            method,
            args,
            kwargs,
            is_awaited: false,
            ..
        } if truthy && args.is_empty() && kwargs.is_empty() => {
            if method == heki_kb::THREAD_IS_ALIVE {
                state(*recv)
            } else {
                matches!(
                    receiver(tcx, shape, types, *recv),
                    Some(Receiver::Instance(_))
                )
                .then(|| AliveTest::SelfCall(*recv, method.clone()))
            }
        }
        InstKind::AttrLoad { .. } | InstKind::LoadGlobal { .. } if truthy => state(v),
        _ => None,
    }
}

/// The state every return of the function of `shape` tests for a live thread
/// ([`GuardFacts::returns_alive`]): each return gives a value a live thread there makes true,
/// none returns nothing, and a run returns at all.
pub fn returns_alive(
    tcx: &TypeCtx<'_>,
    shape: &FnShape<'_>,
    types: &FxHashMap<VarId, Val>,
    live: &crate::ownership::Live,
) -> Option<StateKey> {
    let f = shape.f;
    if f.kind != FunctionKind::Sync || f.is_module_body || f.is_class_body {
        return None;
    }
    let steps = Budget::of_function("heki_effect::guarded::returns_alive", f);
    let tested = (f.blocks.iter().filter(|b| live.block(b.id)))
        .filter_map(|bb| match bb.terminator {
            Terminator::Return(v) => Some(v),
            _ => None,
        })
        .map(
            |v| match alive_makes(tcx, shape, types, v?, true, &steps)? {
                AliveTest::State(state) => Some(state),
                AliveTest::SelfCall(..) => None,
            },
        )
        .collect::<Option<Vec<StateKey>>>()?;
    let (first, rest) = tested.split_first()?;
    rest.iter().all(|s| s == first).then(|| first.clone())
}

/// The thread the call at the end of `dst`'s definition in block `bb` makes, as the function
/// of `shape` keeps and tests it ([`OneThread`]): `bound` is the receiver the handed callable
/// is bound to. `self_calls` names the callees of a call of a method on `self`.
#[allow(clippy::too_many_arguments)]
pub fn one_thread(
    tcx: &TypeCtx<'_>,
    shape: &FnShape<'_>,
    types: &FxHashMap<VarId, Val>,
    bb: BlockId,
    dst: Option<VarId>,
    bound: Option<VarId>,
    self_calls: &dyn Fn(VarId, &str) -> Option<Vec<FuncKey>>,
    steps: &Budget,
) -> OneThread {
    let on_self = bound.is_some_and(|recv| {
        matches!(
            receiver(tcx, shape, types, recv),
            Some(Receiver::Instance(_))
        )
    });
    let kept_in = dst.and_then(|t| kept_in(tcx, shape, types, bb, t, steps));
    let found_dead =
        kept_in.as_ref().and_then(
            |state| match found_dead(tcx, shape, types, bb, state, steps)? {
                AliveTest::State(_) => Some(FoundDead::Test),
                AliveTest::SelfCall(recv, method) => {
                    self_calls(recv, &method).map(FoundDead::Calls)
                }
            },
        );
    OneThread {
        in_loop: shape.loop_depth(bb) > 0,
        on_self,
        kept_in,
        found_dead,
    }
}

/// The state an assignment in block `bb` stores the thread object `t` in, through copies
/// (`self._t = threading.Thread(...)`, `t = ...; t.start(); self._t = t`).
fn kept_in(
    tcx: &TypeCtx<'_>,
    shape: &FnShape<'_>,
    types: &FxHashMap<VarId, Val>,
    bb: BlockId,
    t: VarId,
    steps: &Budget,
) -> Option<StateKey> {
    let insts = shape.f.block(bb).insts.iter().take_while(|_| steps.take(1));
    insts.map(|inst| &inst.kind).find_map(|kind| match kind {
        InstKind::AttrStore { value, .. } | InstKind::StoreGlobal { value, .. }
            if shape.copy_root(*value) == t =>
        {
            state_written(tcx, shape, types, kind).map(|(state, ..)| state)
        }
        _ => None,
    })
}

/// How every path to block `bb` found no live thread in `state`: through an edge of a branch
/// that a live thread there never takes, from the only block with an edge to a block
/// dominating `bb`. A test of the state's thread itself comes first; otherwise the nearest
/// call on `self` returning a value tested so.
fn found_dead(
    tcx: &TypeCtx<'_>,
    shape: &FnShape<'_>,
    types: &FxHashMap<VarId, Val>,
    bb: BlockId,
    state: &StateKey,
    steps: &Budget,
) -> Option<AliveTest> {
    let dominators = shape.dominators();
    let mut call = None;
    let mut at = Some(bb);
    while let Some(c) = at.filter(|_| steps.take(1)) {
        at = dominators.strict_dominator(c);
        let &[p] = shape.preds(c) else {
            continue;
        };
        let from = shape.f.block(p);
        // An exception raised in the test reaches its handler whatever the thread is.
        let (
            Terminator::Branch {
                cond,
                then_bb,
                else_bb,
            },
            false,
        ) = (&from.terminator, from.exc_target == Some(c))
        else {
            continue;
        };
        // The edge taken when the condition is false is one a live thread never takes when it
        // makes the condition true, and the other way round.
        debug_assert!(c == *then_bb || c == *else_bb);
        match alive_makes(tcx, shape, types, *cond, c == *else_bb, steps) {
            Some(AliveTest::State(s)) if same_state(&s, state) => return Some(AliveTest::State(s)),
            Some(found @ AliveTest::SelfCall(..)) if call.is_none() => call = Some(found),
            _ => {}
        }
    }
    call
}

/// Whether two functions name the same state: an attribute of the instance by its name, since
/// a method of a base and one of a subclass name its class differently.
pub fn same_state(a: &StateKey, b: &StateKey) -> bool {
    match (a, b) {
        (StateKey::Attr { attr: x, .. }, StateKey::Attr { attr: y, .. }) => x == y,
        _ => a == b,
    }
}
