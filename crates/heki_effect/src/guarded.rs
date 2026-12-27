//! Shared state and the thread locks held where it is written (`EFF117`).
//!
//! A thread lock is a value typed as an instance of a catalog class flagged `sync_lock_or_tx`
//! (`threading.Lock`, `RLock`, `Condition`, `Semaphore`); a `Condition` made on a lock heki names
//! is that lock where the facts are read ([`Conditions`]). A function holds one where every path
//! to the point took it and has not given it back ([`held::at_entry`]): by a `with` over it, by
//! an `acquire()` that waits for the lock, by one that may fail where a test found its result true
//! ([`crate::locks::acquisition`]), or by a call of a function that returns holding it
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

pub mod origin;
mod points;

pub use points::LockPoints;

use crate::readonly::ContainerKind;
use crate::resolver::{TypeCtx, Val};
use crate::{EntriesRead, FuncKey};
use heki_ast::Span;
use heki_ir::small::{Entry, SmallMap, SmallSet};
use heki_ir::walk::{Budget, FnShape, Visit, reach};
use heki_ir::{
    BlockId, CompareOpKind, ConstLiteral, FunctionKind, InstKind, IrFunction, Terminator,
    UnaryOpKind, VarId,
};
use heki_kb::LiteralValue;
use rustc_hash::{FxHashMap, FxHashSet};
use serde::{Deserialize, Serialize};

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

impl crate::ArgOrigin {
    /// [`Self::param`], where the locks the function's callers hold still count at the call.
    pub fn held_param(&self) -> Option<&(u8, Option<String>)> {
        (self.param.as_ref()).filter(|_| !self.rare().lock_given_back)
    }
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

/// An access of an attribute of a project class, or of a module's name, that a contract with
/// `guarded-by` may judge ([`GuardFacts::accesses`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LockedAccess {
    pub span: Span,
    /// The entries a use of the attribute read at `span` reads, for the access at that use, kept
    /// without a lock too; `None` for the access at `span` itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entries: Option<EntriesRead>,
    /// The named thread locks held at the access, as [`LockedWrite::locks`].
    pub locks: Vec<LockKey>,
    /// The attributes of the accessed object itself that hold a lock held there (`lock` in `with
    /// cache.lock: cache.data.append(1)`), at most [`NAMED_LOCKS`] of them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub own: Vec<String>,
    /// The parameter of the function that the object is on every path, as itself, before the
    /// function gives back a lock its callers hold.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub param: Option<u8>,
}

impl LockedAccess {
    /// Whether no lock is held at the access, as far as the function tells.
    pub(crate) fn holds_nothing(&self) -> bool {
        self.locks.is_empty() && self.own.is_empty() && self.param.is_none()
    }

    /// Keep what the access also has at `other`, another copy of its code (a `finally` body is
    /// built once per way out of its `try`) or another object it changes.
    pub(crate) fn meet(&mut self, other: &Self) {
        self.locks.retain(|lock| other.locks.contains(lock));
        self.own.retain(|attr| other.own.contains(attr));
        self.param = self.param.filter(|_| self.param == other.param);
    }
}

/// A function's `EFF117` facts (`EffectSummary::guarded`; computed only while the rule runs,
/// `OptInFacts::guarded`). Local facts: callers read them at their calls of the function.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GuardFacts {
    /// The named thread locks the function holds on every normal return, which it took itself:
    /// a helper taking a lock for its caller (`def _acquire(self): self._lock.acquire()`).
    #[serde(default, skip_serializing_if = "SmallSet::is_empty")]
    pub returns_holding: SmallSet<LockKey>,
    /// The function's own writes of shared state made holding a named thread lock, each with
    /// the named locks held there.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub locked_writes: Vec<LockedWrite>,
    /// The function's own writes of project class attributes ([`crate::TypedFieldWriteSite`]),
    /// while a `write-owners` contract has `guarded-by`, and its reads of the attributes and
    /// module names a `read-owners` contract with it names (`Contracts::guarded_read`): those
    /// made holding a named thread lock or one of the object, or of a parameter, by span.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub accesses: Vec<LockedAccess>,
    /// The locks the function binds to a `threading.Condition` made on a named thread lock
    /// ([`condition_bindings`]), each with that lock, or `None` where it also binds the name to
    /// something else. Taking such a condition takes its lock ([`Conditions::lock_of`]).
    #[serde(default, skip_serializing_if = "SmallMap::is_empty")]
    pub conditions: SmallMap<LockKey, Option<LockKey>>,
    /// The state every return of the function tests for a live thread: a live thread there
    /// makes every value it returns true (`return self._t is not None and self._t.is_alive()`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub returns_alive: Option<StateKey>,
    /// The attributes a method binds through `self`, each with the weakest of what those
    /// bindings hold ([`SelfBinding`]).
    #[serde(default, skip_serializing_if = "SmallMap::is_empty")]
    pub self_stores: SmallMap<String, SelfBinding>,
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
        let Self {
            returns_holding,
            locked_writes,
            accesses,
            conditions,
            returns_alive,
            self_stores,
            thread_starts,
        } = self;
        thread_starts.is_empty()
            && returns_holding.is_empty()
            && locked_writes.is_empty()
            && accesses.is_empty()
            && returns_alive.is_none()
            && self_stores.is_empty()
            && conditions.is_empty()
    }

    /// The access at `span` ([`Self::accesses`]).
    pub fn access(&self, span: Span) -> Option<&LockedAccess> {
        self.accesses_at(span).find(|a| a.entries.is_none())
    }

    /// What every use of the attribute read at `span` that reads entries `names` takes holds.
    pub fn entry_access(
        &self,
        span: Span,
        names: impl Fn(&EntriesRead) -> bool,
    ) -> Option<LockedAccess> {
        let uses = self.accesses_at(span);
        uses.filter(|a| a.entries.as_ref().is_some_and(&names))
            .cloned()
            .reduce(|mut held, other| {
                held.meet(&other);
                held
            })
    }

    fn accesses_at(&self, span: Span) -> impl Iterator<Item = &LockedAccess> {
        let first = self.accesses.partition_point(|a| a.span < span);
        (self.accesses[first..].iter()).take_while(move |a| a.span == span)
    }

    /// Add the facts of another definition of the function (`other`: a property's setter after
    /// its getter) to `into`: the accesses and the thread starts are those of either, and the
    /// function returns holding only what both do. What every return tests, and what the
    /// bindings of an attribute hold, stay those of the first.
    pub(crate) fn merge(into: &mut Option<Box<Self>>, other: Option<&Self>) {
        if into.is_none() && other.is_none() {
            return;
        }
        let mut merged = into.take().unwrap_or_default();
        let none = Self::default();
        let other = other.unwrap_or(&none);
        (merged.returns_holding).retain(|lock| other.returns_holding.contains(lock));
        merged
            .locked_writes
            .extend(other.locked_writes.iter().cloned());
        merged.accesses.extend(other.accesses.iter().cloned());
        merged.accesses.sort_by_key(|a| a.span);
        merged
            .thread_starts
            .extend(other.thread_starts.iter().cloned());
        *into = (!merged.is_empty()).then_some(merged);
    }

    /// Copy with every source location zeroed (Early Cutoff).
    pub(crate) fn without_locations(&self) -> Self {
        let mut out = self.clone();
        for w in &mut out.locked_writes {
            w.span = Span { start: 0, end: 0 };
        }
        for a in &mut out.accesses {
            a.span = Span { start: 0, end: 0 };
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

/// The builtin container kind of a value heki types as one.
fn container(types: &FxHashMap<VarId, Val>, var: VarId) -> Option<ContainerKind> {
    match types.get(&var) {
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

/// The class of the thread lock `var` is: typed as an instance of a catalog class flagged
/// `sync_lock_or_tx`. A variable a closure reads is typed so when the enclosing function binds it
/// to one and no nested scope rebinds it.
fn thread_lock<'t>(
    tcx: &TypeCtx<'_>,
    types: &'t FxHashMap<VarId, Val>,
    var: VarId,
) -> Option<&'t str> {
    match types.get(&var) {
        Some(Val::Inst(class, _)) => (tcx.catalog(class)?.sync_lock_or_tx).then_some(class),
        _ => None,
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
) -> SmallMap<LockKey, Option<LockKey>> {
    let f = shape.f;
    let globals = std::cell::OnceCell::new();
    let mut found: SmallMap<LockKey, Vec<Option<LockKey>>> = SmallMap::new();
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
    thread_lock(tcx, types, lock)?;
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
    attrs: SmallMap<(String, String), Option<LockKey>>,
    /// By the global's fqn, likewise for the functions binding it.
    globals: SmallMap<String, Option<LockKey>>,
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
        let names: SmallSet<String> = out.attrs.keys().map(|(_, a)| a.clone()).collect();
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
fn join_lock(entry: Entry<'_, impl Ord, Option<LockKey>>, lock: &Option<LockKey>) {
    let joined = entry.or_insert_with(|| lock.clone());
    if joined != lock {
        *joined = None;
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
