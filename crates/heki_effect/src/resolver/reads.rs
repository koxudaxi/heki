//! What an analysis reads of the project declarations and of the functions of the index, noted
//! where it is read: an update reaches the analyses that read a key it changed.

use super::ProjectDecls;
use crate::{FuncKey, ProjectIndex};
use heki_ir::walk::ReadLog;
use rustc_hash::FxHashSet;
use serde::{Deserialize, Serialize};
use std::cell::RefCell;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

/// The kinds of keys into the project declarations and the functions of the index
/// ([`DeclKeys`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum KeyKind {
    /// A module name looked up, whether or not such a module exists (one that appears or
    /// disappears answers differently, also when it is the first or the last one below the name,
    /// or when its directory starts or stops holding other files, [`ProjectDecls::module_found`]).
    Module,
    /// A class whose direct project subclasses were listed (class hierarchy analysis).
    Subclasses,
    /// An attribute name looked up among the project's property getter names, or the full name of
    /// a property whose setter or deleter a write runs ([`ProjectDecls::accessor`]).
    PropertyName,
    /// A name looked up among the names of the project functions returning a parameter or an
    /// attribute of one (`FunctionDecl::returns_param`), or what calls return
    /// (`FunctionDecl::forwards`).
    ReturningName,
    /// A name looked up among the names of the project functions whose calls the private-class
    /// join reads ([`ProjectDecls::bound_params`]).
    BindingName,
    /// An attribute name looked up among the names class bodies bind to a module-level name
    /// (`ClassDecl::named_attrs`, [`ProjectDecls::class_alias`]).
    AliasName,
    /// A class whose project-wide derived facts were looked up: whether it is frozen (a
    /// `dataclass_transform` or a base in another module can make it so), a `TypedDict`, or a
    /// protocol (a module re-exporting `Protocol` can make it one).
    ClassFact,
    /// A protocol whose structural implementations were listed (a class in any module can
    /// start or stop satisfying one).
    Protocol,
    /// A module global asked whether another module may grow it (a module can start or stop
    /// growing any module's global).
    GrownGlobal,
    /// A package asked how a module changes its `__path__`, or the path of a package under it
    /// (a module can start or stop changing any package's, and a package can appear under
    /// another): a change of one package's is a change of the package and of each package above
    /// it.
    PackagePath,
    /// A name looked up among the names the modules' pytest declarations mention (a module can
    /// start or stop defining a fixture of any name, [`ProjectDecls::pytest_modules`]).
    PytestName,
    /// A project class asked whether code outside its body may bind a name on it: a lookup
    /// along an MRO asks of each class it passes, and names a key per name only for a class
    /// some module binds a name on ([`ProjectDecls::lookup_rebound`]).
    ReboundOwner,
    /// A module whose definitions were asked for the public paths that reach them, or whose
    /// exports were asked for (a module can start or stop exporting any module's definitions,
    /// [`ProjectDecls::public_paths`], [`ProjectDecls::public_module`]).
    Public,
    /// A method name looked up among the names class bodies read off a class to bind
    /// ([`ProjectDecls::bound_elsewhere`]).
    TakenMember,
    /// A function whose own code was read: its local summary, its call and reference sites, and
    /// the other facts of its file by function.
    FunctionBody,
    /// A function whose callers were listed.
    FunctionCallers,
    /// A function whose final facts were read, or the file defining it.
    FunctionFacts,
    /// A function whose references handing it on were listed.
    FunctionHandOns,
    /// A class whose methods in every file defining it were listed.
    ClassMethods,
    /// A name asked whether some function removes the value an object keeps under it.
    KeptRemoval,
    /// A class whose place in the families of the classes with methods was asked for
    /// ([`crate::ClassFamilies`]).
    ClassFamilies,
}

/// Keys into the project declarations and the functions of the index: what one analysis read of
/// them ([`ProjectDecls::record`], [`ProjectDecls::record_check`]), or what an update changed in
/// them ([`super::DeclPasses`], [`crate::IncrementalUpdate::functions`]). An analysis that read a
/// key an update changed may come out differently: incremental re-analysis goes by this.
///
/// A key is kept as the hash of its kind and name ([`key_hash`]), so recording a read takes no
/// allocation and a summary holds eight bytes per key. Two keys share a hash only by chance, and
/// then an update reaches an analysis that read the other one: more than it needs, never less.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeclKeys {
    /// Sorted, each once.
    hashes: Vec<u64>,
}

/// The hash a key of `kind` named by `parts` is kept as ([`DeclKeys`]), never zero
/// ([`ReadKeys::note`]).
pub(crate) fn key_hash<const N: usize>(kind: KeyKind, parts: [&str; N]) -> u64 {
    use std::hash::Hasher;
    let mut hasher = rustc_hash::FxHasher::default();
    hasher.write_u8(kind as u8);
    for part in parts {
        hasher.write(part.as_bytes());
    }
    hasher.finish().max(1)
}

pub(crate) fn function_hash(kind: KeyKind, func: &FuncKey) -> u64 {
    key_hash(kind, [&func.module, &func.qualname])
}

impl DeclKeys {
    /// The keys of these hashes ([`Self::hashes`]).
    pub fn from_hashes(mut hashes: Vec<u64>) -> Self {
        hashes.sort_unstable();
        hashes.dedup();
        Self { hashes }
    }

    /// The hashes of the keys, sorted.
    pub fn hashes(&self) -> &[u64] {
        &self.hashes
    }

    /// The hash a key of `kind` named `key` is kept as, among [`Self::hashes`].
    pub fn hash_of(kind: KeyKind, key: &str) -> u64 {
        key_hash(kind, [key])
    }

    pub fn insert(&mut self, kind: KeyKind, key: &str) {
        self.insert_hash(key_hash(kind, [key]));
    }

    /// The keys of the code and of the final facts of `functions`.
    pub fn of_functions<'f>(functions: impl Iterator<Item = &'f FuncKey>) -> Self {
        let kinds = [KeyKind::FunctionBody, KeyKind::FunctionFacts];
        let hashes = functions.flat_map(|func| kinds.map(|kind| function_hash(kind, func)));
        Self::from_hashes(hashes.collect())
    }

    /// The key of `kind` of the function `func`.
    pub(crate) fn insert_function(&mut self, kind: KeyKind, func: &FuncKey) {
        self.insert_hash(function_hash(kind, func));
    }

    pub(crate) fn insert_hash(&mut self, hash: u64) {
        if let Err(at) = self.hashes.binary_search(&hash) {
            self.hashes.insert(at, hash);
        }
    }

    pub fn is_empty(&self) -> bool {
        self.hashes.is_empty()
    }

    pub fn extend(&mut self, other: Self) {
        if other.hashes.is_empty() {
            return;
        }
        if self.hashes.is_empty() {
            self.hashes = other.hashes;
            return;
        }
        self.hashes.extend(other.hashes);
        self.hashes.sort_unstable();
        self.hashes.dedup();
    }

    /// Whether the two share a key (an analysis that read `self` is affected by the change
    /// `other`).
    pub fn intersects(&self, other: &Self) -> bool {
        let (small, large) = if self.hashes.len() <= other.hashes.len() {
            (&self.hashes, &other.hashes)
        } else {
            (&other.hashes, &self.hashes)
        };
        small.iter().any(|h| large.binary_search(h).is_ok())
    }
}

/// What a recording has read so far ([`ProjectDecls::read`]).
#[derive(Debug, Default)]
pub struct ReadKeys {
    hashes: FxHashSet<u64>,
    /// The latest keys noted, each in the slot its hash picks: an analysis reads a few keys
    /// again and again, and finds them here without a lookup in the set. An empty slot holds
    /// zero, which no key hashes to ([`key_hash`]).
    recent: [u64; 32],
}

impl ReadKeys {
    /// Note that the key `key` of `kind` was read.
    pub(crate) fn note(&mut self, kind: KeyKind, key: &str) {
        self.note_hash(key_hash(kind, [key]));
    }

    fn note_hash(&mut self, hash: u64) {
        let slot = &mut self.recent[(hash >> 59) as usize];
        if *slot != hash {
            *slot = hash;
            self.hashes.insert(hash);
        }
    }
}

/// The keys analyses read while [`ProjectDecls::record`] runs. Each thread keeps its own
/// recordings, so files checked side by side each get their own reads; a recording therefore
/// runs no work on other threads.
#[derive(Debug, Default)]
pub(super) struct Recorder {
    /// The recordings running on any thread: without one, a read looks up no thread's
    /// recordings.
    active: AtomicUsize,
}

/// A recording running on a thread.
struct Recording {
    /// The address of its recorder.
    of: usize,
    /// It takes what is read of the functions of the index too ([`ProjectDecls::record_check`]).
    functions: bool,
    recorded: Recorded,
}

thread_local! {
    /// The recordings running on this thread, innermost last.
    static RECORDINGS: RefCell<Vec<Recording>> = const { RefCell::new(Vec::new()) };
}

/// The recordings that take functions running on any thread: without one, a read of the index
/// looks up no thread's recordings.
static CHECKS: AtomicUsize = AtomicUsize::new(0);

/// Whether the innermost recording of this thread takes what is read of functions.
pub(crate) fn recording_functions() -> bool {
    CHECKS.load(Ordering::Relaxed) != 0
        && RECORDINGS.with_borrow(|running| running.last().is_some_and(|r| r.functions))
}

/// Note that the innermost recording of this thread read `kind` of `func`, if it takes functions.
#[inline]
pub(crate) fn note_function(kind: KeyKind, func: &FuncKey) {
    note_indexed(kind, [&func.module, &func.qualname]);
}

/// [`note_function`] of the key of `kind` named by `parts`.
#[inline]
pub(crate) fn note_indexed<const N: usize>(kind: KeyKind, parts: [&str; N]) {
    if CHECKS.load(Ordering::Relaxed) != 0 {
        with_check(|recorded| recorded.keys.note_hash(key_hash(kind, parts)));
    }
}

/// `f` on the innermost recording of this thread, if it takes functions.
fn with_check<T>(f: impl FnOnce(&mut Recorded) -> T) -> Option<T> {
    RECORDINGS.with_borrow_mut(|running| {
        let running = running.last_mut().filter(|r| r.functions)?;
        Some(f(&mut running.recorded))
    })
}

impl Recorder {
    fn id(&self) -> usize {
        std::ptr::from_ref(self) as usize
    }

    /// Whether a recording of this recorder runs on this thread.
    pub(super) fn on(&self) -> bool {
        self.with(|_| ()).is_some()
    }

    /// `f` on this thread's recording of this recorder, if one runs.
    pub(super) fn with<T>(&self, f: impl FnOnce(&mut Recorded) -> T) -> Option<T> {
        if self.active.load(Ordering::Relaxed) == 0 {
            return None;
        }
        RECORDINGS.with_borrow_mut(|running| {
            (running.iter_mut().rev())
                .find(|recording| recording.of == self.id())
                .map(|recording| f(&mut recording.recorded))
        })
    }

    /// Put `with` in place of what this thread's running recording read so far.
    pub(super) fn swap(&self, with: Recorded) -> Recorded {
        self.with(|recorded| std::mem::replace(recorded, with))
            .expect("only called while a recording runs on this thread")
    }

    fn record<T>(&self, functions: bool, f: impl FnOnce() -> T) -> (T, Recorded) {
        RECORDINGS.with_borrow_mut(|running| {
            running.push(Recording {
                of: self.id(),
                functions,
                recorded: Recorded::default(),
            });
        });
        self.active.fetch_add(1, Ordering::SeqCst);
        CHECKS.fetch_add(usize::from(functions), Ordering::SeqCst);
        let mut recorded = None;
        let out = {
            let _running = Running {
                recorder: self,
                recorded: &mut recorded,
            };
            f()
        };
        (out, recorded.expect("taken when the recording ended"))
    }
}

/// Ends a recording of this thread when its work returns, and also when it unwinds: the thread
/// keeps no recording of declarations that may be gone.
struct Running<'r> {
    recorder: &'r Recorder,
    recorded: &'r mut Option<Recorded>,
}

impl Drop for Running<'_> {
    fn drop(&mut self) {
        let id = self.recorder.id();
        self.recorder.active.fetch_sub(1, Ordering::SeqCst);
        let ended = RECORDINGS.with_borrow_mut(|running| {
            let at = (running.iter().rposition(|recording| recording.of == id))
                .expect("the recording `Recorder::record` pushed");
            running.remove(at)
        });
        CHECKS.fetch_sub(usize::from(ended.functions), Ordering::SeqCst);
        *self.recorded = Some(ended.recorded);
    }
}

/// What a recording has read so far.
#[derive(Debug, Default)]
pub(super) struct Recorded {
    pub(super) keys: ReadKeys,
    /// What computing each kept answer read, once per time the answer is read again
    /// ([`ProjectDecls::class_str_constant`]): merged into `keys` once per answer when the
    /// recording ends, so reading an answer again copies no keys.
    pub(super) replayed: Vec<Arc<DeclKeys>>,
}

impl Recorded {
    pub(super) fn into_keys(self) -> DeclKeys {
        let mut merged = FxHashSet::default();
        let replayed = (self.replayed.iter())
            .filter(|reads| merged.insert(Arc::as_ptr(reads)))
            .flat_map(|reads| reads.hashes());
        let mut hashes: Vec<u64> = self.keys.hashes.into_iter().collect();
        hashes.extend(replayed);
        DeclKeys::from_hashes(hashes)
    }
}

impl ProjectDecls {
    /// Run `f` and return, with its result, the keys it read of these declarations (through
    /// any lookup: names, classes and their hierarchies, functions, property names).
    pub fn record<T>(&self, f: impl FnOnce() -> T) -> (T, DeclKeys) {
        let (out, recorded) = self.recorder.record(false, f);
        (out, recorded.into_keys())
    }

    /// [`Self::record`] of a check, with the keys of what it read of the functions of the index.
    /// It reads them by function, never the files of the index ([`crate::ProjectIndex::files`]).
    pub fn record_check<T>(&self, f: impl FnOnce() -> T) -> (T, DeclKeys) {
        let (out, recorded) = self.recorder.record(true, f);
        (out, recorded.into_keys())
    }

    /// Run `find`, which reads the whole index for every check of a state, apart from the check
    /// this thread records, if any: who keeps the state compares what `find` gives.
    pub fn apart<T>(&self, find: impl FnOnce() -> T) -> T {
        if self.recorder.on() {
            self.record(find).0
        } else {
            find()
        }
    }

    /// Note a key read during [`Self::record`].
    pub(super) fn read(&self, note: impl FnOnce(&mut ReadKeys)) {
        self.recorder.with(|recorded| note(&mut recorded.keys));
    }
}

/// The answers kept in a [`heki_ir::walk::SharedMemo`] over the declarations record what
/// deciding them read.
impl ReadLog for ProjectDecls {
    type Reads = DeclKeys;

    fn recording(&self) -> bool {
        self.recorder.on()
    }

    fn isolated<A>(&self, decide: impl FnOnce() -> A) -> (A, Arc<DeclKeys>) {
        let (answer, reads) = self.reads_of(decide);
        (answer, Arc::new(reads.unwrap_or_default()))
    }

    fn replay(&self, reads: Arc<DeclKeys>) {
        ProjectDecls::replay(self, reads);
    }
}

/// The answers kept over the functions of an index record what deciding them read.
impl ReadLog for ProjectIndex {
    type Reads = DeclKeys;

    fn recording(&self) -> bool {
        recording_functions()
    }

    fn isolated<A>(&self, decide: impl FnOnce() -> A) -> (A, Arc<DeclKeys>) {
        let before = with_check(std::mem::take);
        let answer = decide();
        let read = before.and_then(|before| with_check(|now| std::mem::replace(now, before)));
        (
            answer,
            Arc::new(read.map(Recorded::into_keys).unwrap_or_default()),
        )
    }

    fn replay(&self, reads: Arc<DeclKeys>) {
        with_check(|recorded| recorded.replayed.push(reads));
    }
}
