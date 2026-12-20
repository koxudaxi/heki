//! Three-layer Knowledge Base with startup projection (Materialization).
//!
//! Architecture Invariant:
//! - `EffectiveSoundnessKB` (Layer 1) contains ZERO advisory effect fields.
//!   Any entry whose `verified_max_python < target_python` is automatically downgraded
//!   to `Unknown` during materialization.
//! - `EffectiveEcosystemKB` (Layer 2) holds all Execution Effect sources, `async_safe`,
//!   `offloads_blocking_arg`, `excluded` (logging), `copy_sanitizer` (MUT202), and
//!   `opaque_to_layer3 = true` (preventing Layer 3 from descending into stdlib/Layer 2), and the
//!   tables beside the entries: `[[invokes]]`, `[[cached_properties]]`, `[[calls_unawaited]]`
//!   (EFF115), `[[declared_fields]]`, and `[[annotation_readers]]`.
//!
//! The built-in TOML files under `kb/` are embedded with `include_str!`; every struct they
//! deserialize into uses `#[serde(deny_unknown_fields)]`, so an advisory field written into
//! a Layer 1 file (or a Layer 1 field written into a Layer 2 file) fails to load.

use heki_env::{
    ContextTokenSetting, CopySanitizerSetting, DataValueSetting, Docs, EcosystemOverride, Explain,
    NondeterminismSetting, Problem, PythonVersion, Setting,
};
use serde::de::IntoDeserializer;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use thiserror::Error;

pub mod environment_rows;
pub mod sqlite;
pub mod stubs;
pub use environment_rows::{EnvironmentReads, EnvironmentRows, Seen};
pub use stubs::{
    OwnedStubTable, StubCall, StubKind, StubLayers, StubMember, StubRows, StubSource, StubTable,
    TypeOrigin,
};

/// Embedded Layer 1 files (`kb/soundness/*.toml`): `(path relative to the repository, contents)`.
const SOUNDNESS_KB_FILES: &[(&str, &str)] = &[(
    "kb/soundness/builtins.toml",
    include_str!("../../../kb/soundness/builtins.toml"),
)];

/// Embedded Layer 2 files (`kb/ecosystem/*.toml`): `(path relative to the repository, contents)`.
const ECOSYSTEM_KB_FILES: &[(&str, &str)] = &[
    (
        "kb/ecosystem/stdlib.toml",
        include_str!("../../../kb/ecosystem/stdlib.toml"),
    ),
    (
        "kb/ecosystem/web_db_data.toml",
        include_str!("../../../kb/ecosystem/web_db_data.toml"),
    ),
];

/// Fingerprint of both embedded catalog layers and their stub tables, without parsing them.
pub fn builtin_digest() -> blake3::Hash {
    static DIGEST: std::sync::OnceLock<blake3::Hash> = std::sync::OnceLock::new();
    *DIGEST.get_or_init(|| {
        let mut hash = blake3::Hasher::new();
        let catalogs = SOUNDNESS_KB_FILES
            .iter()
            .chain(ECOSYSTEM_KB_FILES)
            .map(|(_, text)| *text);
        for text in catalogs.chain(StubTable::texts()) {
            hash.update(&(text.len() as u64).to_le_bytes());
            hash.update(text.as_bytes());
        }
        hash.finalize()
    })
}

#[derive(Debug, Error)]
pub enum KbError {
    #[error("failed to parse embedded KB TOML `{file}`: {cause}")]
    Toml {
        file: &'static str,
        cause: toml::de::Error,
    },
    #[error("invalid effect kind `{0}` in user ecosystem override")]
    InvalidEffect(String),
    #[error("invalid copy-sanitizer `{0}` in user ecosystem override (`shallow` or `deep`)")]
    InvalidCopyDepth(String),
    #[error(
        "invalid one-at-a-time `{0}` in user ecosystem override (`always`, `when_unbound`, or `unbinds`)"
    )]
    InvalidOneAtATime(String),
    #[error(
        "`attribute-type` in the user ecosystem override of `{0}` takes no other key: it describes reading an attribute, not calling it"
    )]
    AttributeTypeWithCallKeys(String),
    #[error(
        "invalid context-token reset `{0}` in user ecosystem override (a method name or a dotted function path)"
    )]
    InvalidTokenReset(String),
    #[error("invalid data-value `{0}` in user ecosystem override (`\"json\"` or `false`)")]
    InvalidDataValue(String),
    #[error(
        "invalid nondeterminism `{0}` in user ecosystem override (`\"clock\"`, `\"random\"`, or `false`)"
    )]
    InvalidNondeterminism(String),
}

impl Explain for KbError {
    fn explain(&self) -> Problem {
        let problem = Problem::new(self.to_string()).docs(Docs::Ecosystem);
        let entry = |key: &str, value: &str| Setting {
            table: "ecosystem".to_owned(),
            key: Some(key.to_owned()),
            value: Some(value.to_owned()),
            ..Setting::default()
        };
        match self {
            Self::Toml { .. } => Problem::new(self.to_string()).help(format!(
                "heki's own catalog did not load: this is a bug of heki, please report it at {}",
                heki_env::problem::ISSUES
            )),
            Self::InvalidEffect(name) => {
                let names: Vec<&'static str> =
                    ExecEffectKind::ALL.iter().map(|e| e.name()).collect();
                problem
                    .one_of(name, &names)
                    .setting(entry("effects", name))
            }
            Self::InvalidCopyDepth(depth) => problem
                .one_of(depth, &["shallow", "deep"])
                .setting(entry("copy-sanitizer", depth)),
            Self::InvalidOneAtATime(value) => problem
                .one_of(value, &["always", "when_unbound", "unbinds"])
                .setting(entry("one-at-a-time", value)),
            Self::InvalidTokenReset(reset) => problem
                .help("name the method of the same receiver that takes the token (`reset = \"reset\"`), or the function by its module (`reset = \"opentelemetry.context.detach\"`)")
                .setting(Setting {
                    table: "ecosystem.context-token".to_owned(),
                    key: Some("reset".to_owned()),
                    value: Some(reset.clone()),
                    ..Setting::default()
                }),
            // `true` is no string the value lookup can find: the report points at the key.
            Self::InvalidDataValue(value) => problem.one_of(value, &["json"]).setting(Setting {
                value: (value != "true").then(|| value.clone()),
                ..entry("data-value", value)
            }),
            Self::InvalidNondeterminism(value) => problem
                .one_of(value, &["clock", "random"])
                .setting(Setting {
                    value: (value != "true").then(|| value.clone()),
                    ..entry("nondeterminism", value)
                }),
            Self::AttributeTypeWithCallKeys(symbol) => problem
                .help("describe reading the attribute and calling what it gives in two entries: one with `attribute-type`, one with the call's keys for the class it names")
                .setting(entry("symbol", symbol)),
        }
    }
}

/// Layer 1 parameter effect (no advisory I/O effects): the Soundness lane's specification, which
/// the Advisory lane also reads for the arguments a call only reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SoundnessParamEffect {
    ReadOnly,
    Mutated,
    /// Return value retains an internal reference / view / iterator to this parameter
    /// (e.g., `iter`, `enumerate`, `zip`, `map`, `filter`, `reversed`, `dict.keys`, `memoryview`).
    RetainedInReturn,
    Escaped,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SoundnessEntry {
    pub symbol: String,
    pub return_exact_type: Option<String>,
    pub param_effects: Vec<SoundnessParamEffect>,
    pub verified_max_python: PythonVersion,
}

/// On-disk shape of one `kb/soundness/*.toml` file.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct SoundnessKbFile {
    #[serde(default)]
    entries: Vec<SoundnessEntry>,
}

fn parse_soundness_file(file: &'static str, text: &str) -> Result<Vec<SoundnessEntry>, KbError> {
    toml::from_str::<SoundnessKbFile>(text)
        .map(|parsed| parsed.entries)
        .map_err(|cause| KbError::Toml { file, cause })
}

/// Materialized Layer 1 KB exposed exclusively to `heki_soundness`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct EffectiveSoundnessKb {
    pub entries: BTreeMap<String, SoundnessEntry>,
    pub digest: String,
}

impl EffectiveSoundnessKb {
    /// Materialize Layer 1 entries for `target_python`, dropping entries past `verified_max_python`.
    pub fn materialize(raw: Vec<SoundnessEntry>, target_python: PythonVersion) -> Self {
        let mut entries = BTreeMap::new();
        for entry in raw {
            if entry.verified_max_python >= target_python {
                entries.insert(entry.symbol.clone(), entry);
            }
        }
        let digest = blake3::hash(
            serde_json::to_string(&entries)
                .unwrap_or_default()
                .as_bytes(),
        )
        .to_hex()
        .to_string();
        Self { entries, digest }
    }

    /// Embed `kb/soundness/*.toml` via `include_str!` and project for `target_python`.
    /// Entries with `verified_max_python < target_python` are dropped (downgraded to Unknown).
    pub fn load_builtin(target_python: PythonVersion) -> Result<Self, KbError> {
        let mut raw = Vec::new();
        for &(file, text) in SOUNDNESS_KB_FILES {
            raw.extend(parse_soundness_file(file, text)?);
        }
        Ok(Self::materialize(raw, target_python))
    }

    pub fn lookup(&self, symbol: &str) -> Option<&SoundnessEntry> {
        self.entries.get(symbol)
    }
}

/// Classes whose instances are futures, never coroutines: `asyncio.create_task` rejects them, and
/// `asyncio.ensure_future` returns an `asyncio` one unchanged and rejects a
/// `concurrent.futures.Future` (`EFF107`: no new task). A `return_type` may name one without
/// catalogued methods: the class itself is the fact.
pub const FUTURE_CLASSES: &[&str] = &[
    "asyncio.Future",
    "asyncio.Task",
    "asyncio.futures.Future",
    "asyncio.tasks.Task",
    "concurrent.futures.Future",
];

/// The classes whose instances keep their attributes per thread (`threading.local`, which is
/// `_thread._local` at run time): each thread sees its own, so they are no state threads share
/// (`EFF117`). The class is the fact: a `return_type` may name it with no member catalogued.
pub const THREAD_LOCAL_CLASSES: &[&str] = &[
    "threading.local",
    "_thread._local",
    "_threading_local.local",
];

/// The attributes of the library classes that keep the objects their methods run in a container,
/// by the class: a session sends through the adapter under the longest prefix of the URL, a client
/// through the transport of the pattern the URL matches. Code changing the container changes what
/// the methods run, as a store of the attribute does ([`EcosystemEntry::delegates_to`]).
const DELEGATE_CONTAINERS: &[(&str, &str)] = &[
    ("httpx.Client", "_mounts"),
    ("requests.Session", "adapters"),
];

/// The library classes that keep the objects their methods run in a container under `attr`
/// (`requests.Session` for `adapters`).
pub fn keeping_delegates_in(attr: &str) -> impl Iterator<Item = &'static str> {
    (DELEGATE_CONTAINERS.iter())
        .filter(move |(_, name)| *name == attr)
        .map(|(class, _)| *class)
}

/// The collection ABCs of `collections.abc` and their `typing` aliases, which a class statement
/// puts in the MRO in their place. They define no `__new__`, so a subclass's instance is made by
/// `object.__new__`, and the catalog's `<class>.__setattr__` rows say that storing an attribute
/// on an instance stores it on the instance (`Lib/_collections_abc.py`, CPython 3.9 to 3.15).
pub const CONTAINER_ABCS: &[&str] = &[
    "collections.abc.Collection",
    "collections.abc.Container",
    "collections.abc.Hashable",
    "collections.abc.Iterable",
    "collections.abc.Iterator",
    "collections.abc.Mapping",
    "collections.abc.MutableMapping",
    "collections.abc.MutableSequence",
    "collections.abc.MutableSet",
    "collections.abc.Reversible",
    "collections.abc.Sequence",
    "collections.abc.Set",
    "collections.abc.Sized",
    "typing.AbstractSet",
    "typing.Collection",
    "typing.Container",
    "typing.Hashable",
    "typing.Iterable",
    "typing.Iterator",
    "typing.Mapping",
    "typing.MutableMapping",
    "typing.MutableSequence",
    "typing.MutableSet",
    "typing.Reversible",
    "typing.Sequence",
    "typing.Sized",
];

/// The method of `threading.Thread` telling whether the thread an object made still runs: false
/// before `start()` and after the thread ends (`EFF117`).
pub const THREAD_IS_ALIVE: &str = "is_alive";

/// The method of `threading.Thread` starting the thread an object made: making the object
/// starts nothing (`EFF117`).
pub const THREAD_START: &str = "start";

/// Execution Effect tags owned exclusively by Layer 2 (`heki_effect`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExecEffectKind {
    BlockingNet,
    BlockingDb,
    BlockingSubprocess,
    BlockingSync,
    Sleep,
    BlockingFs,
    UnpooledClientAlloc,
    DbQuery,
    QuadraticRealloc,
    /// An await where a cancelled AnyIO or Trio scope raises its cancellation (`EFF118`): kept
    /// only on an awaited call, and only while a rule reading it runs.
    Checkpoint,
    /// A write to the program's output: a warning, a log record, `print`, a write to
    /// `sys.stdout` or `sys.stderr`. Kept only while a reader of it runs (`heki inspect`).
    Output,
    /// A start of a child process or a program in place of this one (`[[starts]]` with
    /// `party = "process"`). Kept only while a reader of it runs (`heki inspect`). No catalog
    /// entry names it among its `effects`.
    ProcessStart,
    /// A start of a thread, or of a worker thread of a pool (`[[starts]]` with
    /// `party = "thread"`). Kept as [`Self::ProcessStart`] is.
    ThreadStart,
}

impl ExecEffectKind {
    /// The effects that wait on the calling thread (`EFF101` / `EFF105` / `EFF106`), as opposed
    /// to the loop-sensitive costs `EFF102` / `EFF103` / `DATA101` count.
    pub const BLOCKING: &[Self] = &[
        Self::BlockingNet,
        Self::BlockingDb,
        Self::BlockingSubprocess,
        Self::BlockingSync,
        Self::Sleep,
        Self::BlockingFs,
    ];

    /// The effects a catalog entry or `[[tool.heki.ecosystem]]` names among its `effects`: every
    /// kind but the starts, which the `[[starts]]` rows give.
    pub const ALL: &[Self] = &[
        Self::BlockingNet,
        Self::BlockingDb,
        Self::BlockingSubprocess,
        Self::BlockingSync,
        Self::Sleep,
        Self::BlockingFs,
        Self::UnpooledClientAlloc,
        Self::DbQuery,
        Self::QuadraticRealloc,
        Self::Checkpoint,
        Self::Output,
    ];

    /// The effect's name in the catalogs and in `[[tool.heki.ecosystem]]` (`blocking_net`).
    pub const fn name(self) -> &'static str {
        match self {
            Self::BlockingNet => "blocking_net",
            Self::BlockingDb => "blocking_db",
            Self::BlockingSubprocess => "blocking_subprocess",
            Self::BlockingSync => "blocking_sync",
            Self::Sleep => "sleep",
            Self::BlockingFs => "blocking_fs",
            Self::UnpooledClientAlloc => "unpooled_client_alloc",
            Self::DbQuery => "db_query",
            Self::QuadraticRealloc => "quadratic_realloc",
            Self::Checkpoint => "checkpoint",
            Self::Output => "output",
            Self::ProcessStart => "process_start",
            Self::ThreadStart => "thread_start",
        }
    }

    /// Whether the effect is a start of a party ([`Self::ProcessStart`], [`Self::ThreadStart`]).
    pub const fn is_start(self) -> bool {
        matches!(self, Self::ProcessStart | Self::ThreadStart)
    }

    /// Whether the effect is one of [`Self::BLOCKING`].
    pub fn blocks(self) -> bool {
        Self::BLOCKING.contains(&self)
    }

    /// Whether a catalog call with the effect has had it once it was made, also when it raised:
    /// a blocking call has waited and a statement has gone out before the call fails, and a
    /// checkpoint is where the cancellation is raised. A constructor that raised may have made
    /// no client, a reallocation that raised has copied nothing, and a write to the output that
    /// raised may have written nothing.
    pub const fn had_when_raised(self) -> bool {
        match self {
            Self::BlockingNet
            | Self::BlockingDb
            | Self::BlockingSubprocess
            | Self::BlockingSync
            | Self::Sleep
            | Self::BlockingFs
            | Self::DbQuery
            | Self::Checkpoint => true,
            Self::UnpooledClientAlloc
            | Self::QuadraticRealloc
            | Self::Output
            | Self::ProcessStart
            | Self::ThreadStart => false,
        }
    }

    /// What a blocking effect waits for; `None` for the loop-sensitive costs.
    pub const fn wait_kind(self) -> Option<WaitKind> {
        match self {
            Self::BlockingNet
            | Self::BlockingDb
            | Self::BlockingSubprocess
            | Self::Sleep
            | Self::BlockingFs => Some(WaitKind::Io),
            Self::BlockingSync => Some(WaitKind::Thread),
            Self::UnpooledClientAlloc
            | Self::DbQuery
            | Self::QuadraticRealloc
            | Self::Checkpoint
            | Self::Output
            | Self::ProcessStart
            | Self::ThreadStart => None,
        }
    }

    /// Parse an effect name spelled as in `kb/ecosystem/*.toml` (snake_case, e.g. `"blocking_net"`).
    pub fn from_kb_name(name: &str) -> Result<Self, KbError> {
        let de: serde::de::value::StrDeserializer<'_, serde::de::value::Error> =
            name.into_deserializer();
        Self::deserialize(de)
            .ok()
            .filter(|e| Self::ALL.contains(e))
            .ok_or_else(|| KbError::InvalidEffect(name.to_owned()))
    }
}

/// How a method of a class lets tasks call it on one object at a time (`EFF110`): a second task
/// calling one while another task is inside one of them raises.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OneAtATime {
    /// Always (`asyncio.StreamReader.readline`, asyncpg's `Connection.fetch`).
    Always,
    /// While the object holds no connection: before its first operation, and after one that
    /// gives the connection back (SQLAlchemy's `AsyncSession.execute`).
    WhenUnbound,
    /// As [`Self::WhenUnbound`], and the object holds no connection after it
    /// (`AsyncSession.commit`).
    Unbinds,
}

impl OneAtATime {
    /// The setting's name in `[[tool.heki.ecosystem]]`.
    pub fn from_name(name: &str) -> Result<Self, KbError> {
        match name {
            "always" => Ok(Self::Always),
            "when_unbound" => Ok(Self::WhenUnbound),
            "unbinds" => Ok(Self::Unbinds),
            _ => Err(KbError::InvalidOneAtATime(name.to_owned())),
        }
    }
}

/// What a blocking call waits for ([`ExecEffectKind::wait_kind`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WaitKind {
    /// Input or output the call performs: the network, a database, a child process, a sleep,
    /// the file system. The call waits whatever other threads do.
    Io,
    /// Another thread's progress (`blocking_sync`: a lock, an event, a condition, a barrier, a
    /// thread, a queue, a future). The call returns at once when that thread has already done
    /// its part, which is state at run time.
    Thread,
}

/// When a call does its effects ([`EcosystemEntry::emits`]): for a database call, when it sends a
/// statement or otherwise waits on the database; for a file system call, whether it can do its
/// work without the file system; for any call, whether the library's configuration can make it
/// skip them.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "kebab-case")]
pub enum Emits {
    /// On every call.
    #[default]
    Always,
    /// Only when the session's identity map does not hold the object (`Session.get`).
    OnIdentityMapMiss,
    /// Only when the session or connection holds pending changes or an open transaction
    /// (`Session.flush`, a driver's `commit()`).
    IfPending,
    /// Only when the receiver has not loaded its results (Django's `QuerySet.count()` on an
    /// evaluated query set counts its cache; a database cursor that is exhausted returns nothing
    /// without a query).
    UnlessCached,
    /// Only when no open connection is at hand (a pool checkout, Django's
    /// `connection.cursor()`).
    UnlessConnected,
    /// Its waits (`blocking_db`) only when the connection's database is on disk, which heki did
    /// not see opened: one opened from a parameter (`sqlite3.connect(path)` with
    /// `path=":memory:"` passed in) or only named by an annotation may be in memory. It sends
    /// its statements either way.
    IfOnDisk,
    /// Every effect of the call, unless the library is configured otherwise: it can be set up so
    /// the call does not do them (Celery's `task_always_eager` runs the task in the caller, and
    /// kombu's in-memory transport publishes without the network). The configuration is not
    /// visible at the call, so no effect is certain and the call only supports heuristic reports.
    UnlessConfiguredOtherwise,
    /// Its file system I/O (`blocking_fs`) only in a state, on a platform, or through a backend
    /// the call does not show: a file object's member that its buffer, the memory it wraps, or
    /// its closed state can answer; a result that does its work only once it is iterated
    /// (`Path.iterdir` before Python 3.13); a test with no file system on POSIX
    /// (`os.path.isjunction`); a library that reads the file system on some platforms only, or
    /// through a backend that may be memory or the network; a reader whose source may be a URL.
    /// Its other effects keep their own condition.
    MayAvoidTheFileSystem,
}

/// What the items of a call's result are when the environment decides how many there are
/// ([`EcosystemEntry::items`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResultItems {
    /// The rows of a query.
    Rows,
    /// The lines of a file or of a child process's output.
    Lines,
    /// The entries of a directory.
    Entries,
    /// Text read from a file or a child process: the pieces `str.splitlines` cuts are its
    /// lines (iterated as it is, a string gives characters).
    Text,
}

/// How much of its operand a copy sanitizer copies (`MUT202`): the object only, so the values
/// below it stay shared (`copy.copy`), or everything below it too (`copy.deepcopy`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CopyDepth {
    Shallow,
    Deep,
}

/// How a call sets a context variable (a value of the current `contextvars.Context`) for the code
/// that runs after it in the same context (`context_token`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ContextToken {
    /// A `with` over the result of the call, or over an instance of the class, sets it on entry,
    /// and its exit takes it back in the context that runs the exit (`use_span`,
    /// `start_as_current_span`). Written `true`.
    Scoped,
    /// The call sets it and returns a token. The value stays set until the token is handed to
    /// the reset (`ContextVar.set`, `opentelemetry.context.attach`). Written `{ reset = ... }`.
    Reset(TokenReset),
}

/// What takes back the token of a [`ContextToken::Reset`] call.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum TokenReset {
    /// The method of this name on the call's receiver, handed the token (`ContextVar.reset`).
    Method(String),
    /// The function at this dotted path, handed the token (`opentelemetry.context.detach`).
    Function(String),
}

impl TokenReset {
    /// The reset `name` names: a method by a bare name, a function by a dotted path. `None` when
    /// a part of it is no Python identifier.
    pub fn parse(name: &str) -> Option<Self> {
        let identifier = |part: &str| {
            let mut chars = part.chars();
            chars.next().is_some_and(|c| c == '_' || c.is_alphabetic())
                && chars.all(|c| c == '_' || c.is_alphanumeric())
        };
        if !name.split('.').all(identifier) {
            return None;
        }
        Some(if name.contains('.') {
            Self::Function(name.to_owned())
        } else {
            Self::Method(name.to_owned())
        })
    }

    fn name(&self) -> &str {
        match self {
            Self::Method(name) | Self::Function(name) => name,
        }
    }
}

/// The catalog's spelling of a [`ContextToken`]: `true`, or a table naming the reset.
#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum ContextTokenText {
    Scoped(bool),
    Reset(ResetText),
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ResetText {
    reset: String,
}

impl Serialize for ContextToken {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Scoped => ContextTokenText::Scoped(true),
            Self::Reset(reset) => ContextTokenText::Reset(ResetText {
                reset: reset.name().to_owned(),
            }),
        }
        .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for ContextToken {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        use serde::de::Error;
        match ContextTokenText::deserialize(deserializer)? {
            ContextTokenText::Scoped(true) => Ok(Self::Scoped),
            ContextTokenText::Scoped(false) => Err(D::Error::custom(
                "`context_token = false` sets nothing in the catalog: leave the key out",
            )),
            ContextTokenText::Reset(ResetText { reset }) => TokenReset::parse(&reset)
                .map(Self::Reset)
                .ok_or_else(|| D::Error::custom(format!("invalid context_token reset `{reset}`"))),
        }
    }
}

/// The kind of data value a loader builds (`EcosystemEntry::data_value`). A JSON value is
/// `None`, a `bool`, an `int`, a `float`, a `str`, a `list` of JSON values, or a `dict` from `str`
/// to JSON values: `true` and `1` stay apart in the data and merge in Python (`True == 1`, one
/// hash). YAML and TOML loaders build the same kinds (TOML adds dates and times).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DataKind {
    Json,
}

impl DataKind {
    /// The kind `name` spells (`"json"`), as the catalog and `data-value` write it.
    pub fn from_name(name: &str) -> Option<Self> {
        (name == "json").then_some(Self::Json)
    }
}

/// An exception a catalogued call raises by design, as the library's documentation says.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RaisesRow {
    /// The class, as the typeshed class rows or one of their aliases spell it.
    pub class: String,
    /// What makes the call raise it.
    pub on: RaisesOn,
    /// The first Python version that no longer raises it from this call (`"3.13"`), when one
    /// does not.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<String>,
    /// The parameters that cause the class, when the call's other values do not (an unknown
    /// `encoding` raises `LookupError` whatever text is encoded). The row counts where one of
    /// these is given a value that is no constant; a parameter left out takes its default,
    /// which is one. Empty: every value the call is given counts.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub arguments: Vec<RaisesArgument>,
    /// The flags that rule the class out: the call does not raise it where one of these is given
    /// the constant `True` (`Path.unlink(missing_ok=True)` raises no `FileNotFoundError`). A
    /// `*args` or `**kwargs` may carry the flag, so the row stays.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unless: Vec<RaisesArgument>,
}

/// A parameter of a call, as it is passed: by keyword `name`, or by position `index` among the
/// positional arguments after the receiver.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RaisesArgument {
    pub name: String,
    pub index: u8,
}

/// What makes a call raise an exception of a [`RaisesRow`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RaisesOn {
    /// A value the call is given: text it parses, a number it converts, an encoding it looks up.
    Input,
    /// The machine the program runs on: a file that is missing, a permission it lacks.
    Environment,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct EcosystemEntry {
    pub symbol: String,
    pub effects: Vec<ExecEffectKind>,
    pub async_safe: bool,
    pub offloads_blocking_arg: Option<u8>,
    /// With [`Self::offloads_blocking_arg`]: the worker calls the callable once per item of the
    /// positional arguments after it, one item of each per call, as `map` does, instead of once
    /// with them (`Executor.map(fn, *iterables)`).
    pub offloads_per_item: bool,
    /// With [`Self::offloads_blocking_arg`]: where the worker runs the callable, when that is
    /// not a thread of the caller's process ([`OffloadsTo`]).
    pub offloads_to: OffloadsTo,
    /// With [`Self::offloads_blocking_arg`]: the position of the argument naming the executor
    /// that runs the callable (`loop.run_in_executor(executor, f)`): `None` names the loop's
    /// default executor, a thread pool; an executor runs it as the `submit` entry of its class
    /// says.
    pub offloads_executor_arg: Option<u8>,
    /// The object the call returns gives, awaited or by its `result()`, what a call of a
    /// callable it is handed returns (`asyncio.to_thread(f, *args, **kwargs)`,
    /// `loop.run_in_executor(executor, f, *args)`, `executor.submit(f, *args, **kwargs)`): it is
    /// the future the entry's `return_type` names, or the coroutine of an `async def` without
    /// one.
    pub result_of: Option<ResultOf>,
    pub excluded: bool,
    /// The call returns a copy of its operand (`MUT202`), this deep.
    pub copy_sanitizer: Option<CopyDepth>,
    /// The method is a class's `__setattr__` or `__delattr__` that stores the value (or deletes
    /// the attribute) on the instance itself, as its own attribute, or raises: it hands the
    /// value to no other object. The class installs no descriptor for such an attribute and
    /// defines no `__getattribute__`, so reading the attribute back finds the stored value. The
    /// value stored may be a validated conversion, and validators of the project may run
    /// (`pydantic.BaseModel` with `validate_assignment`).
    pub stores_on_instance: bool,
    /// The class is a base whose instances keep what their code stores in an attribute in their
    /// own `__dict__`: neither the class nor its metaclass defines `__setattr__`,
    /// `__delattr__`, `__getattribute__`, or `__getattr__`, the metaclass keeps a class-body
    /// object of no class it knows as it is (a `cached_property` stays one), and the class binds
    /// no data descriptor but the names listed (`django.db.models.Model`: its `pk` property).
    /// `None` when the catalog does not say. A name a subclass's body binds is that class's own.
    pub plain_attributes_except: Option<Vec<String>>,
    /// The names the class annotates `ClassVar` in its body (`pydantic.BaseModel`:
    /// `model_config`). A subclass that binds one binds the class variable again, and no
    /// instance sets it, so the name is the base's, not the subclass's own attribute. For a
    /// package the analysis does not read (`opaque_to_layer3`).
    pub class_vars: Vec<String>,
    /// The names of an instance that the methods the catalog lists for the class look up on
    /// it, which a subclass may bind (Django's `Manager`: its query methods call
    /// `self.get_queryset()`, which builds `self._queryset_class`); on a method's row, the names
    /// that method looks up besides (`QuerySet.acount` calls `self.count`). A method's row
    /// describes a call on an instance of a subclass only when no class before this one along
    /// the subclass's MRO binds one of them; otherwise the call runs what the subclass binds.
    pub delegates_to: Vec<String>,
    /// The method may give its receiver a state the catalog rows of the receiver's class do not
    /// describe (`requests.Session.mount` mounts an adapter that sends the requests of its
    /// prefix): `Some` with the cases of the arguments that keep the state (an adapter heki
    /// establishes as the one the class mounts itself), empty when none does. A row of the
    /// class describes a call on an instance of the class, or of a project subclass, only while
    /// no code heki reads calls the method on one.
    pub sets_receiver_state: Option<Vec<ArgCase>>,
    /// The method's parameters after the receiver, in order (`prefix`, `adapter` of
    /// `requests.Session.mount`): a call whose receiver heki cannot type is taken for one of the
    /// method's [`Self::sets_receiver_state`] only when its arguments bind to them.
    pub params: Vec<String>,
    /// Other names an import gives the class by (a re-export: `django.db.models.QuerySet` of
    /// `django.db.models.query.QuerySet`): a project class deriving from one derives from this
    /// class ([`EffectiveEcosystemKb::class_aliases`]).
    pub aliases: Vec<String>,
    /// The library base whose [`Self::effect_methods`] the call runs on an instance of a
    /// subclass it makes, for what they do (Django's `QuerySet.create` saves a new instance of
    /// the queryset's model): the row describes the call only while every project class
    /// deriving from the base binds those names, if at all, as methods calling the next
    /// definition along the MRO on every path to a return.
    pub effect_through: Option<String>,
    /// The methods of the class through which the rows naming it in [`Self::effect_through`]
    /// have their effect, with the names those methods look up on the instance
    /// (`django.db.models.Model`: `save`, `save_base`, `_save_table`, ...).
    pub effect_methods: Vec<String>,
    /// An instance of this class built without a value for a field starts from the field's
    /// default itself when the default is hashable, and from a deep copy of an unhashable one
    /// (pydantic 2's `BaseModel`, through `pydantic-core`). A field that validates its default
    /// (`validate_default=True`, or the model's `validate_default` setting) then holds what the
    /// validation returns, which need not be that object.
    pub keeps_hashable_defaults: bool,
    /// The exceptions the call raises by design ([`RaisesRow`]), for the may-raise facts of the
    /// effect summary.
    pub raises: Vec<RaisesRow>,
    pub opaque_to_layer3: bool,
    /// Optional instance class returned by a factory function or method
    /// (e.g. `sqlite3.connect` -> `sqlite3.Connection`, `sqlite3.Connection.cursor` -> `sqlite3.Cursor`),
    /// or [`SELF_RETURN_TYPE`] for a method returning an instance of its receiver's class.
    pub return_type: Option<String>,
    /// `EFF106`: a `with` block over an instance of this class (a synchronous `threading` lock)
    /// or over the result of this call (a DB transaction starter such as
    /// `sqlalchemy.orm.Session.begin`) holds a lock or a transaction. Async locks are never
    /// flagged.
    pub sync_lock_or_tx: bool,
    /// `EFF109`: an instance of this class is a lock its holder cannot take again: acquiring it
    /// while the same thread or task holds it waits forever (`threading.Lock`, `asyncio.Lock`).
    pub non_reentrant_lock: bool,
    /// `EFF110`: tasks may not be inside this method on one object at once (`async for` over an
    /// instance runs its class's `__anext__`).
    pub one_at_a_time: Option<OneAtATime>,
    /// What the call does instead when an argument is known (the first case that holds).
    pub cases: Vec<ArgCase>,
    /// Index of a callable argument the call runs on the calling thread, handing it a
    /// synchronous facade over an async database connection as its first argument
    /// (SQLAlchemy's `AsyncSession.run_sync(fn)`): the database I/O through the facade is
    /// awaited for it, its other blocking calls block.
    pub sync_facade_arg: Option<u8>,
    /// The call waits until its receiver, a future, is done: on one known to be done (under
    /// `if f.done():`, or after `await asyncio.wrap_future(f)`), it returns at once and does
    /// not block (`concurrent.futures.Future.result`).
    pub waits_until_done: bool,
    /// Awaiting the object the call returns completes only once the future passed at this
    /// position is done (`asyncio.wrap_future(f)`).
    pub done_when_awaited: Option<u8>,
    /// When the call's database effects (`blocking_db`, `db_query`) and its file system I/O
    /// (`blocking_fs`) happen: on every call, or only in a state of the session, connection, or
    /// receiver the call does not show.
    pub emits: Emits,
    /// What the items of the call's result are, when the environment decides how many there
    /// are (the origin of a loop's items: `EFF103`).
    pub items: Option<ResultItems>,
    /// The call gives at most as many of its [`Self::items`] as the integer passed here
    /// (`fetchmany(size)`): a count the code passes fixes how many there are.
    pub items_up_to: Option<ArgSlot>,
    /// The call returns the value passed here without the items its other arguments select
    /// (`numpy.delete(arr, obj)`): a new value holding some of that value's items and no other.
    pub drops_items_of: Option<ArgSlot>,
    /// `EFF118`: the call makes a cancel scope, or the class is one (`anyio.CancelScope`,
    /// `trio.move_on_after`): a `with` over it shields what runs inside from the cancellation
    /// of the scopes around it when the argument at this slot is true (`shield=True`).
    pub cancel_scope: Option<ArgSlot>,
    /// A `with` over the result of the call, or over an instance of the class, holds a cancel
    /// scope of the task that enters it until the `with` exits: a task group, a nursery, a
    /// timeout, a cancel scope (`asyncio.timeout`, `anyio.create_task_group`,
    /// `trio.open_nursery`). A cancellation of the scope cancels that task.
    pub task_scope: bool,
    /// The call turns the generator function passed at this slot into a context manager, which
    /// runs the generator to its first `yield` on entry and resumes it on exit
    /// (`contextlib.contextmanager(f)`, `fastapi.Depends(f)`, `pytest.fixture(f)`, Starlette's
    /// `lifespan=`).
    pub wraps_generator: Option<ArgSlot>,
    /// The call sets a context variable for the code that runs after it in the same context:
    /// until a `with` over its result exits (`opentelemetry.trace.use_span`), or until the token
    /// it returns is handed to its reset (`contextvars.ContextVar.set`, `opentelemetry.context.attach`).
    /// A generator suspended at a `yield` in between leaves it set for the code iterating it.
    pub context_token: Option<ContextToken>,
    /// The call returns a data value of this kind, or reading the attribute `symbol` gives one
    /// (`json.loads`, `yaml.safe_load`, `tomllib.load`, a project's declared schema field).
    pub data_value: Option<DataKind>,
    /// The call's result keeps a data value's kinds apart: a key or comparator function that
    /// tells `true` from `1` (a project's `key(v)` returning `(type(v).__name__, v)`).
    pub data_key: bool,
    /// The library API a method of a catalog class is, as reports name it: the class of what a
    /// call returns in one case (`sqlite3.connect(":memory:")`) has the methods of a library
    /// class (`sqlite3.Connection.execute`).
    pub api: Option<String>,
    /// Whether a `with` statement over an instance of this class, or over the result of this
    /// call, can suppress the exception its body raises: `Some(false)` when `__exit__` /
    /// `__aexit__` returns a false value on every path, `Some(true)` when it can return a true
    /// one (`contextlib.suppress`), `None` when the catalog does not say.
    pub exit_suppresses: Option<bool>,
    /// Calling the symbol (`os.getenv`) or reading it (`sys.platform`) depends on the
    /// environment the program runs in: the `reads-environment` effect boundaries forbid it.
    pub environment: Option<EnvironmentAccess>,
    /// What [`Self::environment`] reads is the environment variables of the process
    /// (`os.getenv`, `os.environ`): the `reads-environment-variables` effect boundaries forbid
    /// it too.
    pub environment_variables: bool,
    /// Calling the symbol (`os.putenv`) or changing its entries (`os.environ`) changes the
    /// environment variables of the process: the `writes-environment-variables` effect
    /// boundaries forbid it.
    pub environment_write: Option<EnvironmentWrite>,
    /// Calling the function gives a value that changes from call to call or from run to run on
    /// the same machine: the time of the call (`time.time`) or a random value (`uuid.uuid4`).
    /// The effect boundaries forbidding `nondeterminism` forbid it.
    pub nondeterminism: Option<Nondeterminism>,
    /// Calling the function (`os.chdir`), binding the module attribute (`sys.stdout`), or
    /// changing in place the container it holds (`sys.path`) writes a piece of state that every
    /// thread of the process shares, which `EFF117` keys as one shared state. Changes of the
    /// environment variables come from [`Self::environment_write`].
    pub process_state: Option<ProcessStateWrite>,
    /// An instance of this class is a queue that the argument passed here bounds
    /// (`queue.Queue(maxsize)`): a positive integer limits how many items it holds; leaving it
    /// out, zero, or a negative integer leaves it unbounded.
    pub bounded_by: Option<ArgSlot>,
    /// The call waits only while its receiver, a queue, is full, which only a bounded one can be
    /// (`queue.Queue.put`): it blocks only where the receiver is known to be bounded
    /// ([`Self::bounded_by`]).
    pub waits_while_full: bool,
    /// `EFF112`: the call writes an argument, or serializes it into text, in the order of its
    /// elements (`json.dumps`, `pathlib.Path.write_text`, `print`).
    pub writes_in_order: Option<OrderedOutput>,
    /// The call builds a new instance of its receiver's class (the class a class method is
    /// called on, the class of the instance an instance method is called on) without running
    /// the class's `__init__`, its fields set from these values: a call contract sees it as
    /// constructing the class (`pydantic.BaseModel.model_construct`, `model_validate`,
    /// `model_copy`).
    pub builds_receiver: Option<FieldValues>,
    /// Calling the function imports the module its arguments name, with its parent packages
    /// (`importlib.import_module`, `__import__`): an import site of the caller
    /// (`heki_effect::imports`). `importlib.util.find_spec` only finds one. Boxed: a few of the
    /// catalog's entries have one, and every entry holds the field.
    pub loads_module: Option<Box<LoadsModule>>,
    /// The method returns the value its receiver holds ([`HeldValue`]): what a holder class's
    /// type argument names (`ContextVar[T].get()`), or the result a future was given
    /// (`concurrent.futures.Future.result`).
    pub returns_held: Option<HeldValue>,
    /// The call opens a file as `io.open` does: the class of the file object it returns
    /// follows the `mode` and `buffering` it passes ([`FileArgs::class`]). Boxed: three
    /// entries have one, and every entry holds the field.
    pub file_object: Option<Box<FileArgs>>,
    /// What the call does to the file or directory a path names, and where it takes the path.
    /// Boxed: few entries have one.
    pub path_access: Option<Box<PathAccess>>,
    /// The call opens a handle that holds the file or directory a path names until the handle
    /// is closed. Boxed: few entries have one.
    pub holds_path: Option<Box<HoldsPath>>,
    /// The paths the call renames, replaces or deletes. Boxed: few entries have one.
    pub changes_paths: Option<Box<ChangesPaths>>,
}

/// The operation of a call on the path it is given (`EcosystemEntry::path_access`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PathOp {
    /// Reads the file's contents (`open` in a reading mode, `Path.read_text`).
    Read,
    /// Copies the file or the tree (`shutil.copy`, `shutil.copytree`): the path is the source.
    Copy,
    /// Lists the directory (`os.listdir`, `Path.glob`).
    List,
}

/// The operation of a call and the argument naming its path. Unset `path`: the receiver
/// (`pathlib.Path.read_text`). A call that also has `file_object` reads only in a mode that
/// reads.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PathAccess {
    pub op: PathOp,
    #[serde(default)]
    pub path: ArgSlot,
}

/// What the handle a call opens holds until it is closed (`EcosystemEntry::holds_path`): Windows
/// refuses to rename, replace or delete a held file or directory, or a directory above it,
/// unless the handle shares delete.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct HoldsPath {
    /// The argument naming the path. Unset: the receiver (`pathlib.Path.open`), or, with
    /// [`Self::attr`], the handle itself.
    pub path: ArgSlot,
    /// The path is this attribute of the handle the call returns (`name` of a
    /// `tempfile.NamedTemporaryFile`), not an argument.
    pub attr: Option<String>,
    /// The call opens the file only at its first use when this argument is true
    /// (`logging.FileHandler(delay=True)`).
    pub delayed_by: Option<ArgSlot>,
    /// The handle shares delete on Windows (`O_TEMPORARY`: the file may be renamed or deleted
    /// while it is open) unless one of these arguments is false. Each is true when left out.
    pub shares_delete_unless_false: Vec<ArgSlot>,
    /// The call opens no handle on the path when one of these arguments is passed as anything
    /// but `None`: it works on the file object given (`tarfile.open(fileobj=...)`), or a
    /// function of the caller opens the file (`open(opener=...)`).
    pub unless_passed: Vec<ArgSlot>,
    /// Iterating the handle to its end closes it (an `os.scandir` iterator).
    pub closes_when_exhausted: bool,
}

/// The paths a call renames, replaces or deletes (`EcosystemEntry::changes_paths`). An unset
/// argument names the receiver (`pathlib.Path.unlink`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ChangesPaths {
    /// The paths that no longer name what they named: the source of a rename, a move or a
    /// replace, and what a deletion deletes, with everything below a directory among them.
    pub removes: Vec<ArgSlot>,
    /// The path a rename or a replace takes the place of.
    pub replaces: Option<ArgSlot>,
}

/// Where a call opening a file as `io.open` does (`EcosystemEntry::file_object`) takes its
/// `mode` and its `buffering`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct FileArgs {
    /// The file argument. Unset: the file is the receiver (`pathlib.Path.open`), a path.
    pub file: ArgSlot,
    pub mode: ArgSlot,
    pub buffering: ArgSlot,
}

/// The file classes `io.open` returns: text, binary read, binary write (also append and
/// exclusive creation), binary read and write (`+`), and unbuffered binary.
pub const FILE_CLASSES: &[&str] = &[
    "io.TextIOWrapper",
    "io.BufferedReader",
    "io.BufferedWriter",
    "io.BufferedRandom",
    "io.FileIO",
];

/// The class of a file object `io.open` returns with a mode or a buffering heki does not
/// know: its members are those every class of [`FILE_CLASSES`] has.
pub const ANY_FILE_CLASS: &str = "io.open()";

impl FileArgs {
    /// The class of the file object the call returns, `arg` telling what it passes as for
    /// [`EcosystemEntry::case_for`]. An argument it leaves out takes `io.open`'s default
    /// (`mode="r"`, `buffering=-1`).
    pub fn class(
        &self,
        mut arg: impl FnMut(Option<u8>, Option<&str>) -> Option<ArgFact>,
    ) -> &'static str {
        let mut at = |slot: &ArgSlot| arg(slot.arg, slot.param.as_deref());
        let names_path = (self.file == ArgSlot::default())
            || at(&self.file).is_some_and(|fact| fact.is_path_like());
        let mode = match at(&self.mode) {
            None => Some("r".to_owned()),
            Some(fact) => match fact.literal {
                Some(LiteralValue::Str(mode)) => Some(mode),
                _ => None,
            },
        };
        let buffering = match at(&self.buffering) {
            None => Some(-1),
            Some(fact) => match fact.literal {
                Some(LiteralValue::Int(n)) => Some(n),
                Some(LiteralValue::Bool(b)) => Some(i64::from(b)),
                _ => None,
            },
        };
        match file_class(mode.as_deref(), buffering) {
            // `open` never sets `O_NONBLOCK` on a path it opens, so only an integer file
            // descriptor can give a binary read that returns `None` instead of bytes.
            "io.BufferedReader" | "io.BufferedRandom" if !names_path => ANY_FILE_CLASS,
            class => class,
        }
    }
}

/// The class of the file object `io.open(file, mode, buffering)` returns, as CPython decides
/// it (`None`: an argument heki does not know). Unbuffered I/O is binary only, so a call with
/// `buffering=0` that returns gives a raw file whatever its mode; a mode CPython rejects
/// raises, and one only an older version accepts (`"U"`) gives [`ANY_FILE_CLASS`].
fn file_class(mode: Option<&str>, buffering: Option<i64>) -> &'static str {
    if buffering == Some(0) {
        return "io.FileIO";
    }
    let Some(mode) = mode.filter(|m| is_open_mode(m)) else {
        return ANY_FILE_CLASS;
    };
    if !mode.contains('b') {
        return "io.TextIOWrapper";
    }
    match buffering {
        None => ANY_FILE_CLASS,
        Some(_) if mode.contains('+') => "io.BufferedRandom",
        Some(_) if mode.contains('r') => "io.BufferedReader",
        Some(_) => "io.BufferedWriter",
    }
}

/// Whether `io.open` accepts `mode`: each of `rwxab+t` at most once, exactly one of `rwxa`,
/// and not both `t` and `b`.
fn is_open_mode(mode: &str) -> bool {
    let mut seen = BTreeSet::new();
    let known = mode
        .chars()
        .all(|c| "rwxab+t".contains(c) && seen.insert(c));
    let kinds = mode.chars().filter(|c| "rwxa".contains(*c)).count();
    known && kinds == 1 && !(seen.contains(&'t') && seen.contains(&'b'))
}

/// What a method returning the value its receiver holds returns
/// (`EcosystemEntry::returns_held`): that value, or, with `default`, the argument at that
/// position (the receiver not counted) when the call passes one and the receiver holds no value
/// (`ContextVar.get(default)`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct HeldValue {
    pub default: Option<u8>,
}

/// Where a call building an instance of its receiver's class takes the values of the fields
/// from (`EcosystemEntry::builds_receiver`): the keywords it is passed (`keywords`), or the
/// entries of the mapping at position `arg` (the receiver not counted) or passed by the keyword
/// `param`. With `only_from_dict`, the call builds an instance only when that argument is a
/// dict: given another value, it may return the value itself (`model_validate` of an instance).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct FieldValues {
    pub keywords: bool,
    pub arg: Option<u8>,
    pub param: Option<String>,
    pub only_from_dict: bool,
}

/// Where a call that imports a module by name takes the name from
/// (`EcosystemEntry::loads_module`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LoadsModule {
    /// The module's name.
    pub name: ArgSlot,
    /// The package a name starting with a dot is anchored at, one package up for each further
    /// dot (`importlib.import_module(name, package)`).
    pub package: Option<ArgSlot>,
    /// How many packages up from the caller's a relative name starts (`__import__`'s `level`):
    /// the name is absolute only where this is not passed or is `0`.
    pub level: Option<ArgSlot>,
    /// The names to take from the module (`__import__`'s `fromlist`): the call gives the
    /// top-level package of the name unless this is passed and not empty, and the module named
    /// then. Without it, the call gives the module named.
    pub fromlist: Option<ArgSlot>,
}

/// The modules a distribution installs whose names are not its own (`[[provides]]`): `PyYAML`
/// installs `yaml`, `Pillow` installs `PIL`. A dependency's modules are otherwise the ones whose
/// top-level name, normalized as PEP 503 normalizes distribution names, equals its own.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Provides {
    /// The name on PyPI.
    pub distribution: String,
    /// The top-level modules and packages it installs (`google.protobuf` for a namespace
    /// package's portion).
    pub modules: Vec<String>,
}

/// The distributions installing a distribution always installs with it (`[[requires]]`): each
/// release `verified` admits requires them without an extra, on every platform and every Python
/// version the release supports, which `tests/sentinel/verify_ecosystem_kb.py` checks against
/// the release's metadata. A row may leave some of them out. The analysis never reads the
/// project's versions.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Requires {
    /// The name on PyPI.
    pub distribution: String,
    /// The names on PyPI of what it requires.
    pub distributions: Vec<String>,
    /// A PEP 440 version specifier (`>=2026.2.24`).
    pub verified: String,
}

/// `EFF115` (`[[calls_unawaited]]`): the callable argument the call of `symbol` calls as a plain
/// function, now or later, on this thread or another, and never awaits what it returns
/// (`threading.Thread(target=f)`, `atexit.register(f)`, `filter(f, xs)`): the one at position
/// `arg` (the receiver not counted), or passed by the keyword `param`. A table beside the
/// entries, so that the entries without one, nearly all, keep no word for it; the call has an
/// entry too ([`EffectiveEcosystemKb::unawaited_callable`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct UnawaitedCall {
    pub symbol: String,
    pub arg: Option<u8>,
    pub param: Option<String>,
    /// The call tests what the callable returns for truth (`filter`, `itertools.takewhile`).
    pub tests_result: bool,
    /// The call gives what the callable returns back to its caller (`executor.submit(f)`'s
    /// future, `executor.map`'s results, a `weakref.finalize` object called by hand), where it
    /// may still be iterated or awaited (`EFF116`).
    pub hands_back: bool,
    /// Where the call runs the callable when that is not the caller's own thread (`EFF117`). An
    /// offloading API runs it where its entry offloads to ([`EcosystemEntry::offloads_to`]), and
    /// one naming its executor ([`EcosystemEntry::offloads_executor_arg`]) where that executor
    /// runs it: a call handing the callable to a process pool runs it in another process.
    pub runs_on: Option<RunsOn>,
    /// The call makes one thread object running the callable once it is started, and a second
    /// `start()` of that object raises (`threading.Thread`, `threading.Timer`; not a pool's
    /// `submit`, whose workers run many calls) (`EFF117`).
    pub one_thread: bool,
}

/// Where an offloading API's worker runs the callable it is handed
/// ([`EcosystemEntry::offloads_to`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum OffloadsTo {
    /// On a thread of the caller's process, which shares the caller's objects
    /// (`asyncio.to_thread`, a `ThreadPoolExecutor`).
    #[default]
    Thread,
    /// In another process or interpreter, on copies of the arguments made by pickling, with
    /// module state of its own: what it changes of them stays there (a `ProcessPoolExecutor`,
    /// `anyio.to_process.run_sync`).
    Process,
    /// On a thread or in a process, which the API does not tell (`concurrent.futures.Executor`,
    /// the base of both pools).
    ThreadOrProcess,
}

impl OffloadsTo {
    pub fn is_thread(&self) -> bool {
        *self == Self::Thread
    }

    /// Where a worker runs that may be either of `self` and `other` (two pools a value may be).
    pub fn join(self, other: Self) -> Self {
        if self == other {
            self
        } else {
            Self::ThreadOrProcess
        }
    }
}

/// Where a call runs a callable it is handed ([`UnawaitedCall::runs_on`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RunsOn {
    /// On another thread of the process, beside the caller's (`threading.Thread(target=f)`,
    /// `asyncio.to_thread(f)`, a thread pool's `submit(f)`).
    Thread,
    /// In the child process right after a `fork`, before any other thread runs there
    /// (`os.register_at_fork(after_in_child=f)`).
    ForkChild,
    /// In another process, on copies of what it is handed: it shares no memory with the
    /// caller's threads (`multiprocessing.Process(target=f)`, a process pool's `submit(f)`).
    Process,
}

/// A library call that starts a party beside the code calling it (`[[starts]]`): a child
/// process, a program in place of the running one, a thread, or the workers of a pool. The row
/// says where the call takes what it hands the party (its command line, environment, working
/// directory, or the callable it runs) and which object ends the party. A table beside the
/// entries: the call needs no entry, and only the readers of starts look it up
/// (`heki inspect`), so a row changes nothing `heki check` computes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Starts {
    /// The callable, as call resolution names it (`subprocess.Popen`, `threading.Thread.start`).
    pub symbol: String,
    pub party: Party,
    /// The argument giving the program and its arguments, or the command a shell runs.
    #[serde(default)]
    pub argv: Option<ArgSlot>,
    /// The argument giving the party's environment variables.
    #[serde(default)]
    pub env: Option<ArgSlot>,
    /// The argument giving the party's working directory.
    #[serde(default)]
    pub cwd: Option<ArgSlot>,
    /// The argument giving the callable the party runs (`executor.submit(fn)`). A thread or
    /// process object runs the callable its construction is handed (`[[calls_unawaited]]`).
    #[serde(default)]
    pub target: Option<ArgSlot>,
    /// The call itself waits for the party to end (`subprocess.run`, `os.system`).
    #[serde(default)]
    pub waits: bool,
    /// For a call that waits, the argument limiting how long it waits
    /// ([`EcosystemEntry::timeout_slot`] where the entry has no case of it).
    #[serde(default)]
    pub timeout: Option<ArgSlot>,
    /// The call returns a coroutine that starts the party when it runs
    /// (`asyncio.create_subprocess_exec`): only an awaited call starts it where it is made.
    #[serde(default)]
    pub when_awaited: bool,
    /// The object whose methods end the party, when heki follows one: none for a process id
    /// (`os.fork`).
    #[serde(default)]
    pub handle: Option<PartyHandle>,
    /// The methods of [`Self::handle`] that end the party (`wait`, `join`); `__exit__` stands
    /// for the end of a `with` statement over it.
    #[serde(default)]
    pub ends: Vec<String>,
    /// Where the call gives what the party wrote to its standard output, when it waits for the
    /// party and hands it back.
    #[serde(default)]
    pub stdout: Option<StdoutAt>,
}

/// Where a [`Starts`] call gives the party's standard output.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum StdoutAt {
    /// The call returns it (`subprocess.check_output`).
    Result,
    /// The `stdout` attribute of what the call returns holds it (`subprocess.run`).
    ResultAttribute,
}

impl Starts {
    /// The effects a call of the row has ([`ExecEffectKind::is_start`]).
    pub fn effects(&self) -> &'static [ExecEffectKind] {
        match self.party {
            Party::Process => &[ExecEffectKind::ProcessStart],
            Party::Thread => &[ExecEffectKind::ThreadStart],
            Party::ThreadOrProcess => &[ExecEffectKind::ThreadStart, ExecEffectKind::ProcessStart],
        }
    }
}

/// What a call of a [`Starts`] row starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Party {
    /// A child process, or a program in place of the running one (`os.execv`).
    Process,
    /// A thread of the process, or a worker thread of a pool.
    Thread,
    /// A worker of a pool that may run threads or processes (`concurrent.futures.Executor`,
    /// the base of both pools).
    ThreadOrProcess,
}

/// The object whose methods end the party a [`Starts`] call starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PartyHandle {
    /// What the call returns, awaited when the call is (`subprocess.Popen`,
    /// `asyncio.create_subprocess_exec`).
    Result,
    /// The object whose method the call is (`Thread.start`, `executor.submit`).
    Receiver,
}

/// The call whose result a call hands back (`EcosystemEntry::result_of`): of the callable at
/// position `arg` (the receiver not counted), with the positional arguments after it and, with
/// `keywords`, the call's keyword arguments (`asyncio.to_thread` passes them on;
/// `anyio.to_thread.run_sync` takes its own).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ResultOf {
    pub arg: u8,
    pub keywords: bool,
}

/// What a call writes in the order of its elements (`EcosystemEntry::writes_in_order`): a
/// mapping's keys and a sequence's items in their iteration order, text as it is.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct OrderedOutput {
    /// The argument written: at position `arg` (the receiver not counted), or passed by the
    /// keyword `param`; with neither, every positional argument (`print`).
    pub arg: Option<u8>,
    pub param: Option<String>,
    /// The keyword argument that sorts the keys of the mappings it writes first (`sort_keys`,
    /// `sort_dicts`).
    pub sorted_by: Option<String>,
    /// The call sorts them when it is not passed `sorted_by`.
    pub sorted_by_default: bool,
}

/// How a symbol tagged `environment` reads the environment (`EcosystemEntry::environment`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EnvironmentAccess {
    /// Calling the function reads it (`os.getenv`, `platform.system`).
    Call,
    /// Reading the module attribute does (`os.environ`, `sys.platform`).
    Read,
    /// Calling the function imports or finds the module its argument `name` (position 0) names,
    /// a relative name anchored at its argument `package` (position 1), as
    /// `importlib.import_module` does: it reads the environment unless the module is the
    /// project's own.
    Import,
}

/// What a call of a symbol tagged `nondeterminism` gives (`EcosystemEntry::nondeterminism`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Nondeterminism {
    /// The time of the call (`time.time`, `datetime.datetime.now`, `uuid.uuid1`).
    Clock,
    /// A value drawn from a generator the process seeded, or from the operating system
    /// (`random.random`, `secrets.token_hex`, `uuid.uuid4`).
    Random,
}

impl Nondeterminism {
    /// The kind `name` spells (`"clock"`, `"random"`), as the catalog and `nondeterminism` write
    /// it.
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "clock" => Some(Self::Clock),
            "random" => Some(Self::Random),
            _ => None,
        }
    }
}

/// How a symbol tagged `environment_write` changes the environment variables of the process
/// (`EcosystemEntry::environment_write`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EnvironmentWrite {
    /// Calling the function does (`os.putenv`, `os.unsetenv`).
    Call,
    /// Storing, deleting, or changing in place an entry of the mapping does (`os.environ`).
    Items,
}

/// The piece of process state a symbol tagged `process_state` writes
/// (`EcosystemEntry::process_state`): calling a function tagged with one of the first five,
/// binding a module attribute tagged with one of the last three or, for `sys_path` and
/// `sys_modules`, changing the container it holds in place.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProcessStateWrite {
    /// The file descriptor the argument at this slot numbers (`os.dup2(fd, fd2)`).
    Fd(ArgSlot),
    /// The working directory (`os.chdir`).
    Cwd,
    /// The file mode creation mask (`os.umask`).
    Umask,
    /// The locale (`locale.setlocale(category, locale)`), which a call sets only when it
    /// passes a value other than `None` at this slot: without one it reads the locale.
    Locale(ArgSlot),
    /// The warning filters (`warnings.simplefilter`).
    WarningFilters,
    /// The standard stream the module attribute is (`sys.stdout`).
    Stream,
    /// The module search path (`sys.path`).
    SysPath,
    /// The table of loaded modules (`sys.modules`).
    SysModules,
}

/// An argument of a catalogued call: the one at position `arg` (the receiver not counted), or
/// the one passed by the keyword `param`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ArgSlot {
    pub arg: Option<u8>,
    pub param: Option<String>,
}

/// One case of an entry (`EcosystemEntry::cases`): when the argument at position `arg` (the
/// receiver not counted), or passed by the keyword `param`, passes every test the case sets,
/// the call has the case's `effects` and `return_type` (those it sets) instead of the entry's.
/// An argument the call does not pass, or may pass through `*` / `**` unpacking, passes no
/// test, so the entry's own facts are those of the unknown argument.
#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ArgCase {
    pub arg: Option<u8>,
    pub param: Option<String>,
    /// A literal equal to this one (`false`; `0`, which a float `0.0` equals too).
    pub equals: Option<ArgLiteral>,
    /// A string literal starting with one of these prefixes.
    pub prefix: Vec<String>,
    /// A string literal that is not empty.
    pub nonempty: bool,
    /// An instance of one of these classes.
    pub instance_of: Vec<String>,
    /// An integer that sets one of these named flags: the flag itself, or a `|` with it as an
    /// operand (`socket.AI_PASSIVE | socket.AI_NUMERICHOST`).
    pub flag: Vec<String>,
    /// A string literal equal to one of these.
    pub one_of: Vec<String>,
    /// A string literal that is an IPv4 address in dotted-decimal form or an IPv6 address.
    pub numeric_address: bool,
    /// A string literal containing one of these.
    pub contains: Vec<String>,
    /// A value established to name a file ([`ArgFact::names_file`]).
    pub names_file: bool,
    /// Any value: after the cases that test the values heki can tell, the case of the others.
    pub passed: bool,
    /// A database name `sqlite3.connect` opens there ([`sqlite::sqlite_opens`]): a string
    /// literal, or for `disk` also a value established to name a file.
    pub sqlite_database: Option<sqlite::SqliteOpens>,
    /// The keyword whose argument turns URI names on for `sqlite_database`
    /// ([`sqlite::uri_flag`]).
    pub uri: Option<String>,
    /// An integer literal, or a string literal of decimal digits only.
    pub numeric: bool,
    /// Another argument of the same call that must pass its tests too (its own `also` is not
    /// read).
    pub also: Option<Box<ArgCase>>,
    pub effects: Option<Vec<ExecEffectKind>>,
    pub return_type: Option<String>,
    /// When the call waits in this case, instead of the entry's `emits`.
    pub emits: Option<Emits>,
}

/// A literal `ArgCase::equals` compares with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ArgLiteral {
    Bool(bool),
    Int(i64),
}

/// What the analysis knows of an argument a call passes ([`EcosystemEntry::case_for`]), or of
/// the value a call binds to a parameter of a project function, which the callee's tests of
/// the parameter are decided by.
#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct ArgFact {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub literal: Option<LiteralValue>,
    /// The value is established to name a file: a literal or a module constant bound once that
    /// names a database file by itself ([`sqlite::part_names_file`]), `__file__`, or a path built
    /// only from such parts.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub names_file: bool,
    /// The class of the value, when it is an instance of a known one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub class: Option<String>,
    /// The named constants the value sets with `|` (one name alone sets itself): each flag is
    /// set whatever the other operands are.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub flags: Vec<String>,
    /// `class` is the value's own class, which no instance of a subclass can stand for: a
    /// constant, a display or comprehension, or a buffer the code constructs.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub exact: bool,
    /// Whether the value is true, when the analysis knows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub truthy: Option<bool>,
}

impl ArgFact {
    /// The value is known to be a path (a string, bytes, or a path object) and so no integer
    /// file descriptor.
    pub fn is_path_like(&self) -> bool {
        self.names_file
            || matches!(self.literal, Some(LiteralValue::Str(_)))
            || self.class.as_deref().is_some_and(|c| {
                matches!(
                    c,
                    "builtins.str"
                        | "builtins.bytes"
                        | "os.PathLike"
                        | "pathlib.Path"
                        | "pathlib.PurePath"
                        | "pathlib.PosixPath"
                        | "pathlib.WindowsPath"
                )
            })
    }
}

/// A constant argument.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum LiteralValue {
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(String),
}

// No literal is a NaN, the one float unequal to itself.
impl Eq for LiteralValue {}

impl PartialOrd for LiteralValue {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

/// By kind, then by value: floats compare as numbers, which orders every literal since none
/// is a NaN, and agrees with `==` on `0.0` and `-0.0`.
impl Ord for LiteralValue {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        let kind = |v: &Self| match v {
            Self::Bool(_) => 0,
            Self::Int(_) => 1,
            Self::Float(_) => 2,
            Self::Str(_) => 3,
        };
        match (self, other) {
            (Self::Bool(a), Self::Bool(b)) => a.cmp(b),
            (Self::Int(a), Self::Int(b)) => a.cmp(b),
            (Self::Float(a), Self::Float(b)) => {
                a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal)
            }
            (Self::Str(a), Self::Str(b)) => a.cmp(b),
            _ => kind(self).cmp(&kind(other)),
        }
    }
}

impl std::hash::Hash for LiteralValue {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        std::mem::discriminant(self).hash(state);
        match self {
            Self::Bool(b) => b.hash(state),
            Self::Int(n) => n.hash(state),
            // `0.0 == -0.0`.
            Self::Float(x) => (if *x == 0.0 { 0 } else { x.to_bits() }).hash(state),
            Self::Str(s) => s.hash(state),
        }
    }
}

impl ArgCase {
    /// What the call passing `arg` says about reading `file:` names as URIs, by the keyword
    /// the case names.
    pub fn uri_flag(
        &self,
        mut arg: impl FnMut(Option<u8>, Option<&str>) -> Option<ArgFact>,
    ) -> sqlite::UriFlag {
        let fact = self
            .uri
            .as_deref()
            .and_then(|keyword| arg(None, Some(keyword)));
        sqlite::uri_flag(fact.as_ref())
    }

    /// Whether the call's arguments pass the case's tests, those of its `also` argument too.
    fn selected_by(
        &self,
        arg: &mut impl FnMut(Option<u8>, Option<&str>) -> Option<ArgFact>,
    ) -> bool {
        let mut passes = |case: &Self| {
            let uri = case.uri_flag(&mut *arg);
            arg(case.arg, case.param.as_deref()).is_some_and(|fact| case.holds(&fact, uri))
        };
        passes(self) && self.also.as_deref().is_none_or(passes)
    }

    /// Whether an argument `fact` describes passes every test the case sets, on a call whose
    /// `uri` argument is `uri`.
    pub fn holds(&self, fact: &ArgFact, uri: sqlite::UriFlag) -> bool {
        let literal = fact.literal.as_ref();
        let text = match literal {
            Some(LiteralValue::Str(s)) => Some(s.as_str()),
            _ => None,
        };
        let equals = self.equals.is_none_or(|want| match (want, literal) {
            (ArgLiteral::Bool(b), Some(LiteralValue::Bool(v))) => b == *v,
            (ArgLiteral::Int(n), Some(LiteralValue::Int(v))) => n == *v,
            (ArgLiteral::Int(n), Some(LiteralValue::Float(v))) => n as f64 == *v,
            _ => false,
        });
        let prefix = self.prefix.is_empty()
            || text.is_some_and(|t| self.prefix.iter().any(|p| t.starts_with(p.as_str())));
        let nonempty = !self.nonempty || text.is_some_and(|t| !t.is_empty());
        let instance = self.instance_of.is_empty()
            || fact
                .class
                .as_ref()
                .is_some_and(|c| self.instance_of.contains(c));
        let flag = self.flag.is_empty() || fact.flags.iter().any(|f| self.flag.contains(f));
        let one_of =
            self.one_of.is_empty() || text.is_some_and(|t| self.one_of.iter().any(|o| o == t));
        let contains = self.contains.is_empty()
            || text.is_some_and(|t| self.contains.iter().any(|c| t.contains(c.as_str())));
        let file = !self.names_file || fact.names_file;
        let address =
            !self.numeric_address || text.is_some_and(|t| t.parse::<std::net::IpAddr>().is_ok());
        let database = self.sqlite_database.is_none_or(|opens| match text {
            Some(t) => sqlite::sqlite_opens(t, uri == sqlite::UriFlag::On) == opens,
            // A name heki cannot read as one literal is composed of parts. One built only from
            // parts that name files ([`sqlite::part_names_file`]) holds no URI query, so its
            // plain reading and its URI reading both open a file, whatever `uri` says.
            None => opens == sqlite::SqliteOpens::Disk && fact.names_file,
        });
        let number = !self.numeric
            || matches!(literal, Some(LiteralValue::Int(_)))
            || text.is_some_and(|t| !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit()));
        equals
            && prefix
            && nonempty
            && instance
            && flag
            && one_of
            && address
            && number
            && contains
            && file
            && database
    }
}

/// The keyword of the argument limiting how long a call waits, as the catalog's cases and
/// `[[starts]]` rows name it.
pub const TIMEOUT_PARAM: &str = "timeout";

impl EcosystemEntry {
    /// The argument limiting how long the call waits: the slot of its first case that tests the
    /// `timeout` argument (`threading.Lock.acquire`, `queue.Queue.get`).
    pub fn timeout_slot(&self) -> Option<(Option<u8>, Option<&str>)> {
        (self.cases.iter())
            .flat_map(|c| std::iter::once(c).chain(c.also.as_deref()))
            .find(|c| c.param.as_deref() == Some(TIMEOUT_PARAM))
            .map(|c| (c.arg, c.param.as_deref()))
    }

    /// The entry as the analyses read it: an `async_safe` API never blocks the event loop, so
    /// it keeps only its loop-sensitive effects (`db_query`, `unpooled_client_alloc`).
    fn normalized(mut self) -> Self {
        if self.async_safe {
            self.effects.retain(|e| !e.blocks());
            for case in &mut self.cases {
                if let Some(effects) = &mut case.effects {
                    effects.retain(|e| !e.blocks());
                }
            }
        }
        self
    }

    /// The first case the call's arguments select: `arg(position, keyword)` tells what the
    /// call passes there (`None`: nothing; an argument `*` / `**` unpacking may pass is one
    /// nothing is known of).
    pub fn case_for(
        &self,
        mut arg: impl FnMut(Option<u8>, Option<&str>) -> Option<ArgFact>,
    ) -> Option<&ArgCase> {
        self.cases.iter().find(|case| case.selected_by(&mut arg))
    }

    /// How calling or reading the symbol reads the environment, as `reads-environment`
    /// boundaries forbid it: never for an `excluded` entry, which is never reported.
    pub fn environment_access(&self) -> Option<EnvironmentAccess> {
        self.environment.filter(|_| !self.excluded)
    }

    /// Whether calling or reading the symbol reads the environment variables, as
    /// `reads-environment-variables` boundaries forbid it: never for an `excluded` entry.
    pub fn reads_environment_variables(&self) -> bool {
        self.environment_variables && self.environment_access().is_some()
    }

    /// How calling the symbol or changing its entries changes the environment variables, as
    /// `writes-environment-variables` boundaries forbid it: never for an `excluded` entry.
    pub fn environment_write(&self) -> Option<EnvironmentWrite> {
        self.environment_write.filter(|_| !self.excluded)
    }

    /// What calling the symbol gives that changes from run to run, as `nondeterminism`
    /// boundaries forbid it: never for an `excluded` entry.
    pub fn nondeterminism(&self) -> Option<Nondeterminism> {
        self.nondeterminism.filter(|_| !self.excluded)
    }

    /// The piece of process state calling, binding, or changing the symbol writes, as `EFF117`
    /// keys it: never for an `excluded` entry.
    pub fn process_state(&self) -> Option<&ProcessStateWrite> {
        self.process_state.as_ref().filter(|_| !self.excluded)
    }

    /// The position and keyword every case tests, when they test one argument.
    pub fn case_slot(&self) -> Option<(Option<u8>, Option<&str>)> {
        let mut slots = self.cases.iter().map(|c| (c.arg, c.param.as_deref()));
        let first = slots.next()?;
        slots.all(|s| s == first).then_some(first)
    }

    pub fn effects_in<'e>(&'e self, case: Option<&'e ArgCase>) -> &'e [ExecEffectKind] {
        case.and_then(|c| c.effects.as_deref())
            .unwrap_or(&self.effects)
    }

    /// When the call waits: its case's `emits`, or the entry's.
    pub fn emits_in(&self, case: Option<&ArgCase>) -> Emits {
        case.and_then(|c| c.emits).unwrap_or(self.emits)
    }

    /// The call returns the coroutine of an `async def` that hands back what the callable it is
    /// handed returns ([`Self::result_of`] without a future's `return_type`): what it does with
    /// that callable happens once the coroutine runs (`asyncio.to_thread(f)`), not at the call.
    pub fn returns_coroutine(&self) -> bool {
        self.result_of.is_some() && self.return_type.is_none()
    }

    /// The class of what the call returns, when the catalog names one.
    pub fn return_type_in<'e>(&'e self, case: Option<&'e ArgCase>) -> Option<&'e str> {
        self.declared_return_in(case)
            .filter(|t| *t != SELF_RETURN_TYPE)
            .map(|t| split_items(t).0)
    }

    /// The class of what a call passing `arg` (as for [`Self::case_for`]) returns: its
    /// case's or its own, or that of the file object a call opening a file returns.
    pub fn result_class(
        &self,
        mut arg: impl FnMut(Option<u8>, Option<&str>) -> Option<ArgFact>,
    ) -> Option<&str> {
        self.return_type_in(self.case_for(&mut arg))
            .or_else(|| Some(self.file_object.as_ref()?.class(arg)))
    }

    /// Whether the items of what the call returns are instances of its receiver's class
    /// ([`SELF_ITEMS_SUFFIX`]).
    pub fn returns_receiver_items_in(&self, case: Option<&ArgCase>) -> bool {
        self.declared_return_in(case)
            .is_some_and(|t| split_items(t).1 == RowItems::Receiver)
    }

    /// Whether the method returns an instance of its receiver's class ([`SELF_RETURN_TYPE`]).
    pub fn returns_receiver_in(&self, case: Option<&ArgCase>) -> bool {
        self.declared_return_in(case) == Some(SELF_RETURN_TYPE)
    }

    fn declared_return_in<'e>(&'e self, case: Option<&'e ArgCase>) -> Option<&'e str> {
        case.and_then(|c| c.return_type.as_deref())
            .or(self.return_type.as_deref())
    }
}

/// The `return_type` of a method returning an instance of its receiver's class: a fluent
/// builder (`openai.OpenAI.with_options`) called on an instance of a project subclass returns
/// one of that subclass.
pub const SELF_RETURN_TYPE: &str = "Self";

/// What a `return_type` or an `[[attributes]]` `type` ends with when the items of the value are
/// instances of the receiver's class: `typing.Iterator[Self]` (`Path.iterdir`),
/// `typing.Sequence[Self]` (`Path.parents`).
pub const SELF_ITEMS_SUFFIX: &str = "[Self]";

/// What the items of the value a `return_type` or an attribute `type` names are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowItems<'a> {
    /// The row does not say.
    Untracked,
    /// Instances of the receiver's class ([`SELF_ITEMS_SUFFIX`]).
    Receiver,
    /// Instances of the class in the brackets (`builtins.tuple[builtins.str]`); only an
    /// attribute `type` names one.
    Of(&'a str),
}

impl<'a> RowItems<'a> {
    /// The class the row names for the items ([`RowItems::Of`]).
    pub fn named(self) -> Option<&'a str> {
        match self {
            Self::Of(class) => Some(class),
            Self::Untracked | Self::Receiver => None,
        }
    }
}

/// The class a `return_type` or an attribute `type` names, and what its items are.
pub fn split_items(class: &str) -> (&str, RowItems<'_>) {
    if let Some(container) = class.strip_suffix(SELF_ITEMS_SUFFIX) {
        return (container, RowItems::Receiver);
    }
    match class.strip_suffix(']').and_then(|c| c.split_once('[')) {
        Some((container, item)) => (container, RowItems::Of(item)),
        None => (class, RowItems::Untracked),
    }
}

/// A validated `[[tool.heki.ecosystem]]` entry: the keys it sets on the entry for `symbol`
/// (`None`: left out, the built-in value stays).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EcosystemPatch {
    pub symbol: String,
    pub effects: Option<Vec<ExecEffectKind>>,
    pub async_safe: Option<bool>,
    pub offloads_blocking_arg: Option<u8>,
    pub excluded: Option<bool>,
    /// `Some(None)`: no copy sanitizer.
    pub copy_sanitizer: Option<Option<CopyDepth>>,
    pub return_type: Option<String>,
    pub sync_lock_or_tx: Option<bool>,
    pub non_reentrant_lock: Option<bool>,
    pub one_at_a_time: Option<OneAtATime>,
    pub writes_in_order: Option<OrderedOutput>,
    pub task_scope: Option<bool>,
    pub wraps_generator: Option<ArgSlot>,
    /// `Some(None)`: the call sets no context variable.
    pub context_token: Option<Option<ContextToken>>,
    /// `Some(None)`: the symbol gives no data value.
    pub data_value: Option<Option<DataKind>>,
    pub data_key: Option<bool>,
    /// `Some(None)`: the call gives no value that changes from run to run.
    pub nondeterminism: Option<Option<Nondeterminism>>,
    /// The `[[attributes]]` row of `symbol` ([`AttributeType`]); a patch setting it sets
    /// nothing else.
    pub attribute_type: Option<String>,
}

impl EcosystemPatch {
    fn apply(&self, entry: &mut EcosystemEntry) {
        if let Some(effects) = &self.effects {
            entry.effects.clone_from(effects);
        }
        if let Some(v) = self.async_safe {
            entry.async_safe = v;
        }
        if let Some(k) = self.offloads_blocking_arg {
            entry.offloads_blocking_arg = Some(k);
        }
        if let Some(v) = self.excluded {
            entry.excluded = v;
        }
        if let Some(depth) = self.copy_sanitizer {
            entry.copy_sanitizer = depth;
        }
        if let Some(t) = &self.return_type {
            entry.return_type = Some(t.clone());
        }
        if let Some(v) = self.sync_lock_or_tx {
            entry.sync_lock_or_tx = v;
        }
        if let Some(v) = self.non_reentrant_lock {
            entry.non_reentrant_lock = v;
        }
        if let Some(v) = self.one_at_a_time {
            entry.one_at_a_time = Some(v);
        }
        if let Some(v) = &self.writes_in_order {
            entry.writes_in_order = Some(v.clone());
        }
        if let Some(v) = self.task_scope {
            entry.task_scope = v;
        }
        if let Some(v) = &self.wraps_generator {
            entry.wraps_generator = Some(v.clone());
        }
        if let Some(v) = &self.context_token {
            entry.context_token.clone_from(v);
        }
        if let Some(v) = self.data_value {
            entry.data_value = v;
        }
        if let Some(v) = self.data_key {
            entry.data_key = v;
        }
        if let Some(v) = self.nondeterminism {
            entry.nondeterminism = v;
        }
    }
}

/// Validate a `[[tool.heki.ecosystem]]` override (its effect names).
impl TryFrom<&EcosystemOverride> for EcosystemPatch {
    type Error = KbError;

    fn try_from(value: &EcosystemOverride) -> Result<Self, KbError> {
        let effects = value
            .effects
            .as_ref()
            .map(|names| {
                names
                    .iter()
                    .map(|name| ExecEffectKind::from_kb_name(name))
                    .collect::<Result<Vec<_>, _>>()
            })
            .transpose()?;
        let copy_sanitizer = match &value.copy_sanitizer {
            None => None,
            Some(CopySanitizerSetting::Flag(false)) => Some(None),
            Some(CopySanitizerSetting::Flag(true)) => Some(Some(CopyDepth::Shallow)),
            Some(CopySanitizerSetting::Depth(depth)) => Some(Some(match depth.as_str() {
                "shallow" => CopyDepth::Shallow,
                "deep" => CopyDepth::Deep,
                _ => return Err(KbError::InvalidCopyDepth(depth.clone())),
            })),
        };
        let context_token = match &value.context_token {
            None => None,
            Some(ContextTokenSetting::Flag(false)) => Some(None),
            Some(ContextTokenSetting::Flag(true)) => Some(Some(ContextToken::Scoped)),
            Some(ContextTokenSetting::Reset(r)) => Some(Some(ContextToken::Reset(
                TokenReset::parse(&r.reset)
                    .ok_or_else(|| KbError::InvalidTokenReset(r.reset.clone()))?,
            ))),
        };
        let data_value = match &value.data_value {
            None => None,
            Some(DataValueSetting::Flag(false)) => Some(None),
            Some(DataValueSetting::Flag(true)) => {
                return Err(KbError::InvalidDataValue("true".to_owned()));
            }
            Some(DataValueSetting::Kind(name)) => Some(Some(
                DataKind::from_name(name).ok_or_else(|| KbError::InvalidDataValue(name.clone()))?,
            )),
        };
        let nondeterminism = match &value.nondeterminism {
            None => None,
            Some(NondeterminismSetting::Flag(false)) => Some(None),
            Some(NondeterminismSetting::Flag(true)) => {
                return Err(KbError::InvalidNondeterminism("true".to_owned()));
            }
            Some(NondeterminismSetting::Kind(name)) => {
                Some(Some(Nondeterminism::from_name(name).ok_or_else(|| {
                    KbError::InvalidNondeterminism(name.clone())
                })?))
            }
        };
        let patch = Self {
            symbol: value.symbol.clone(),
            effects,
            async_safe: value.async_safe,
            offloads_blocking_arg: value.offloads_blocking_arg,
            excluded: value.excluded,
            copy_sanitizer,
            return_type: value.return_type.clone(),
            sync_lock_or_tx: value.sync_lock_or_tx,
            non_reentrant_lock: value.non_reentrant_lock,
            one_at_a_time: value
                .one_at_a_time
                .as_deref()
                .map(OneAtATime::from_name)
                .transpose()?,
            writes_in_order: value.writes_in_order.as_ref().map(|w| OrderedOutput {
                arg: w.arg,
                param: w.param.clone(),
                sorted_by: w.sorted_by.clone(),
                sorted_by_default: w.sorted_by_default,
            }),
            task_scope: value.task_scope,
            wraps_generator: value.wraps_generator.as_ref().map(|w| ArgSlot {
                arg: w.arg,
                param: w.param.clone(),
            }),
            context_token,
            data_value,
            data_key: value.data_key,
            nondeterminism,
            attribute_type: value.attribute_type.clone(),
        };
        // `data-value` also describes reading an attribute, so it may stand beside
        // `attribute-type`.
        let sets_call_keys = Self {
            symbol: String::new(),
            attribute_type: None,
            data_value: None,
            ..patch.clone()
        } != Self::default();
        if patch.attribute_type.is_some() && sets_call_keys {
            return Err(KbError::AttributeTypeWithCallKeys(patch.symbol));
        }
        Ok(patch)
    }
}

/// What a library call runs of the values it is handed (`[[invokes]]`): an entry lists each
/// argument the call runs code of; an argument it does not list runs nothing there. The code a
/// value runs is its class's: the special methods named (looked up on the metaclass for a class
/// object), its items' special methods, or the value itself when the call calls it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Invokes {
    pub symbol: String,
    /// The call returns an iterator that runs what `values` names again while it is iterated
    /// (`enumerate`, `map`).
    pub lazy: bool,
    pub values: Vec<InvokedValue>,
}

/// One argument of an [`Invokes`] entry and what the call runs of it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct InvokedValue {
    /// The argument at this position (the receiver not counted), or at any position from it on
    /// with `rest`.
    pub arg: Option<u8>,
    pub rest: bool,
    /// The argument passed by this keyword (`"*"`: by any keyword).
    pub param: Option<String>,
    /// The receiver of a method.
    pub receiver: bool,
    /// The special methods the call runs on the value's class; `"*"`: any attribute of it (a
    /// read by a name the call is handed).
    pub methods: Vec<String>,
    /// The special methods the call runs on the class of each item the value holds.
    pub item_methods: Vec<String>,
    /// The call calls the value itself.
    pub calls: bool,
    /// The call returns what it reads of the value (`itemgetter(k)(obj)` returns `obj[k]`), or a
    /// tuple of what it reads: what is below a value shared with other callers stays shared.
    pub returns_read: bool,
}

impl InvokedValue {
    /// Whether this entry names the argument at `position` (`None`: passed by keyword
    /// `keyword`).
    pub fn names(&self, position: Option<u8>, keyword: Option<&str>) -> bool {
        match (position, keyword) {
            (Some(i), _) => self.arg.is_some_and(|a| a == i || (self.rest && i > a)),
            (None, Some(k)) => matches!(self.param.as_deref(), Some(p) if p == k || p == "*"),
            (None, None) => false,
        }
    }
}

/// A cached-property decorator the catalog lists as keeping the getter's value in the instance
/// `__dict__` under the property's name (`[[cached_properties]]`): a later read returns it until
/// something removes it, and `del obj.<name>` or a removal from `obj.__dict__` makes the next read
/// run the getter again. Only a decorator listed here makes a cached property an exact claim's;
/// any other `cached_property` is one by its name only (R3).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CachedPropertyDecorator {
    /// The implementation's qualified name, as an import resolves it.
    pub symbol: String,
    /// The versions whose source the entry was checked against.
    pub versions: String,
    /// Why the value is kept in the instance `__dict__`.
    pub keeps: String,
    /// How `del obj.<name>` and `obj.__dict__.pop(<name>)` act on the kept value.
    pub invalidation: String,
    /// Where an instance without a `__dict__` keeps the value instead (a slot), if anywhere;
    /// without this the decorator keeps nothing on such an instance.
    #[serde(default)]
    pub slot: Option<String>,
}

/// Where a library keeps the fields a class declares (`[[declared_fields]]`): the names the
/// bodies of the class and its bases declare as fields, which the library collects as it builds
/// the class. The `attributes` are those of the classes deriving from one of the library classes
/// `bases` or built by one of the class `decorators`, and of their subclasses, read on the class
/// or on an instance; the `functions` return the fields of the class passed first, or of the
/// class of the instance passed first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeclaredFields {
    #[serde(default)]
    pub bases: Vec<String>,
    #[serde(default)]
    pub decorators: Vec<String>,
    #[serde(default)]
    pub attributes: Vec<String>,
    #[serde(default)]
    pub functions: Vec<String>,
    pub items: FieldItems,
    /// The versions whose source the row was checked against.
    pub versions: String,
}

/// Library code that reads annotations at run time (`[[annotation_readers]]`): what an edit of
/// an annotation changes the behaviour of. The `decorators` read the annotations of the function
/// or class they decorate, the `bases` those of the classes deriving from them (fields and
/// method signatures), and the `functions` those of the object passed first (`get_type_hints`
/// and the like): `heki recommend` suggests no annotation they read, and says where a project
/// calls the functions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AnnotationReaders {
    #[serde(default)]
    pub bases: Vec<String>,
    #[serde(default)]
    pub decorators: Vec<String>,
    #[serde(default)]
    pub functions: Vec<String>,
    pub reads: AnnotationsRead,
    /// When the `decorators` read them: as the decorator runs (the default), or later, when the
    /// function it registered is used (`call`: Typer reads a command's annotations as the
    /// application runs). Either way the annotations are evaluated at run time. The second
    /// reads them while the module loads only where code running then calls the object the
    /// decorator was called on, or hands it to a call.
    #[serde(default, skip_serializing_if = "AnnotationsWhen::is_decoration")]
    pub when: AnnotationsWhen,
    /// The `bases` read the annotations only of a class naming one of them among its own bases,
    /// none of a class deriving from that class: the class they make keeps no metaclass that
    /// reads them again (`NamedTuple` makes a plain `tuple` subclass). Without the key, every
    /// class deriving from a base reads them as it is created (`TypedDict`, a pydantic model).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub direct_bases_only: bool,
    /// How the decorators and bases read a string annotation (one written as a string, or any
    /// under `from __future__ import annotations`), on the rows whose readers read the
    /// annotations when they are applied or the class is created: absent where the catalog
    /// does not say, and then any name the string spells may be read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub strings: Option<StringAnnotations>,
    /// The versions whose source the row was checked against.
    pub versions: String,
}

/// How a row of [`AnnotationReaders`] reads a string annotation ([`AnnotationReaders::strings`]),
/// from the reader that reads least to the one that reads most.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StringAnnotations {
    /// Not at all: it keeps the string, or a forward reference to it (`NamedTuple`,
    /// `TypedDict`).
    Kept,
    /// The leading name only (`V` of `"V"` and `"V[int]"`, `mod` of `"mod.V"`), and the name
    /// after it when that leading name is `typing` or `dataclasses`: what the standard library
    /// `dataclass` looks up to tell a `ClassVar` or an `InitVar` field.
    LeadingName,
    /// As an expression, the strings nested in it included (`typing.get_type_hints`).
    Evaluated,
}

/// When the decorators of a row of [`AnnotationReaders`] read the annotations
/// ([`AnnotationReaders::when`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AnnotationsWhen {
    /// As the decorator runs.
    #[default]
    Decoration,
    /// When the registered function is used, after the decorator has run.
    Call,
}

impl AnnotationsWhen {
    fn is_decoration(&self) -> bool {
        *self == Self::Decoration
    }
}

/// Which annotations a row of [`AnnotationReaders`] reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AnnotationsRead {
    /// Those of functions: the decorated function, the methods of the classes deriving from a
    /// base or built by a decorator, the function passed to a function.
    Functions,
    /// Only the class-body annotations of the classes (their fields), none of their methods',
    /// read when the class is created.
    Fields,
}

/// How a value holding the fields of a class holds each field's name ([`DeclaredFields`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FieldItems {
    /// As a key of a mapping (`model_fields`, `__dataclass_fields__`).
    Keys,
    /// As the `name` attribute of each object of a sequence (`dataclasses.fields(obj)`).
    Names,
}

/// What reading an attribute on an instance of a library class gives (`[[attributes]]`): in
/// every release the distribution's `verified` range admits ([`Distribution`]), the value read
/// has the catalogued members of the class `type`. It says nothing of the value's identity or
/// of what the read runs, so a plain attribute, a property, and a cached property are alike to
/// it. A separate table from `[[entries]]`, which describe calls: an attribute is no method a
/// class takes from its base.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AttributeType {
    /// `package.module.Class.attribute`, the class named as an import, a constructor call, a
    /// `return_type`, or another row's `type` names it.
    pub symbol: String,
    #[serde(rename = "type")]
    pub class: String,
}

/// A library object whose class serves attribute names through `__getattr__`
/// (`[[getattr_objects]]`): `pytest.mark`, a `MarkGenerator`, makes a `MarkDecorator` for any
/// name, so `pytest.mark.skip` is no attribute any class declares. Reading such a name runs the
/// hook, which makes the object a call of it then calls: the read is one even when the name is
/// only called ([`EffectiveEcosystemKb::getattr_object_serves`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GetattrObject {
    /// The object, as an import names it (`pytest.mark`).
    pub symbol: String,
    /// Its class, which defines `__getattr__`.
    pub class: String,
}

/// A library call that replaces an attribute or an item of another object (`[[patches]]`):
/// pytest's `MonkeyPatch.setattr`, `unittest.mock.patch`, pytest-mock's `MockerFixture.spy`. The
/// row says which arguments name what it replaces; the call is then a write of it, as
/// `setattr(obj, name, value)` or `obj[key] = value` is.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct Patch {
    /// The callable, as call resolution names it (`pytest.MonkeyPatch.setattr`).
    pub symbol: String,
    pub writes: PatchWrites,
    /// It deletes what it names instead of replacing it (`MonkeyPatch.delattr`).
    #[serde(default)]
    pub deletes: bool,
    /// The position of the object whose attribute it replaces, or of the container whose items
    /// it changes.
    #[serde(default)]
    pub object: Option<usize>,
    /// The library container whose item it replaces or deletes, by its dotted name, when the
    /// call takes no container argument (`MonkeyPatch.setenv` changes `os.environ`).
    #[serde(default)]
    pub container: Option<String>,
    /// The position of the attribute name or of the item key.
    #[serde(default)]
    pub name: Option<usize>,
    /// The position of the value it stores (of the mapping `patch.dict` updates the container
    /// from). Without a value the call stores an object of a class heki cannot name (a
    /// `MagicMock`, a spy).
    #[serde(default)]
    pub value: Option<usize>,
    /// The names of its positional parameters, in order, so that an argument passed by keyword
    /// takes its position (`mock.patch(target="pkg.api.run", new=f)`).
    #[serde(default)]
    pub parameters: Vec<String>,
    /// The spelling naming the target by a dotted string, used when the argument at its
    /// `target` is a string (`monkeypatch.setattr("pkg.api.run", f)`).
    #[serde(default)]
    pub dotted: Option<DottedPatch>,
    /// The call makes a patcher, which replaces the target where it is applied: in a `with`, in
    /// the function it decorates, or from `start()` (`unittest.mock.patch`).
    #[serde(default)]
    pub patcher: bool,
    /// The keywords configuring the call, which name no attribute it replaces where `writes` is
    /// `attributes` (`create`, `spec` of `patch.multiple`).
    #[serde(default)]
    pub options: Vec<String>,
    /// What the library undoes of the call when the test or the `with` block ends. Only the
    /// rows of `pytest.MonkeyPatch` and the restore scopes of pytest say it.
    #[serde(default)]
    pub undo: Option<PatchUndo>,
    /// The process state a [`PatchWrites::State`] row changes (`sys.path`, `cwd`).
    #[serde(default)]
    pub state: Option<String>,
    /// The position of the `raising` parameter. A delete with `raising=False` of a name that is
    /// absent records nothing, so [`PatchUndo::IfPresent`] has nothing to restore.
    #[serde(default)]
    pub raising: Option<usize>,
}

/// What undoing a [`Patch`] call puts back.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PatchUndo {
    /// The old value, or that the name was absent, is recorded whatever it was
    /// (`MonkeyPatch.setattr`, `setitem`, `setenv`, `chdir`).
    OldValue,
    /// The old value is recorded only when the name is present: a delete with `raising=False`
    /// of an absent name records nothing (`MonkeyPatch.delattr`, `delitem`, `delenv`).
    IfPresent,
    /// The whole container is restored, whatever the call or the code under test added
    /// (`MonkeyPatch.syspath_prepend`, `SysModulesSnapshot`, pytest's `warnings` restore).
    Whole,
    /// Every call made on the object the scope yields is undone when it exits
    /// (`MonkeyPatch.context`).
    Scope,
}

impl PatchUndo {
    /// The name `heki inspect` shows.
    pub fn name(self) -> &'static str {
        match self {
            PatchUndo::OldValue => "old-value",
            PatchUndo::IfPresent => "if-present",
            PatchUndo::Whole => "whole",
            PatchUndo::Scope => "scope",
        }
    }
}

/// What a [`Patch`] replaces.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PatchWrites {
    /// One attribute: the object and the name, or a dotted string naming both.
    #[default]
    Attribute,
    /// The attributes named by the keywords of the call (`patch.multiple(obj, a=1, b=2)`).
    Attributes,
    /// One item of a container: the container (an argument, or the row's `container`) and the
    /// key.
    Item,
    /// Items of a container it updates in place (`patch.dict(d, values)`).
    Items,
    /// No attribute or item of an object: it changes the process state its row's `state` names
    /// (`MonkeyPatch.syspath_prepend`, `chdir`), or a scope of the library undoes the calls.
    State,
}

/// The dotted-string spelling of a [`Patch`]: the string names the object by the longest prefix
/// that is a module, then attributes, as pytest and `mock` resolve it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct DottedPatch {
    /// The position of the string.
    pub target: usize,
    /// The position of the value in this spelling.
    #[serde(default)]
    pub value: Option<usize>,
}

/// What reading an attribute on a class object deriving from a library base gives
/// (`[[class_attributes]]`): the base keeps, for each of its subclasses, instances of the
/// library class `type` as class attributes. Reading `attribute` on a subclass gives an instance
/// of `type` when no class along its MRO binds the name, nor binds another name in its body to
/// an instance of `type` or of a subclass of it (the base then makes none); a name a subclass's
/// body binds to an instance of a project subclass of `type` gives, read on the class, an
/// instance of that class (Django's `ModelBase` adds a `Manager` as `objects` to a model that
/// declares no manager, and its `ManagerDescriptor` gives a copy of the manager a model
/// declares). An instance of the subclass has no such attribute, so a read on one is not typed.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClassAttribute {
    /// The library base, as an import names it (`django.db.models.Model`).
    pub base: String,
    pub attribute: String,
    #[serde(rename = "type")]
    pub class: String,
    /// The versions whose source the row was checked against.
    pub versions: String,
}

/// Library parameters that take a regular expression (`[[pattern_parameters]]`): a string
/// literal passed as `parameter` to one of `symbols` is compiled by the engine `engine` names.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PatternParameter {
    /// The callables, as imports name them (`pydantic.Field`).
    pub symbols: Vec<String>,
    pub parameter: String,
    pub engine: PatternEngine,
    /// The library bases whose subclasses choose the engine ([`PatternEngine::PydanticModel`]).
    #[serde(default)]
    pub model_bases: Vec<String>,
    /// The versions whose source the row was checked against.
    pub versions: String,
}

/// The engine that compiles a pattern parameter ([`PatternParameter`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PatternEngine {
    /// The one the pydantic model whose class body holds the call configures with its
    /// `regex_engine` setting: Rust's `regex` crate unless it is `"python-re"`.
    PydanticModel,
}

/// A class a library function holds as an attribute (`[[held_classes]]`): in every release the
/// distribution's `verified` range admits ([`Distribution`]), reading `symbol` gives the class
/// object `class` itself, not an instance of it (pytest's `fail` keeps the class it raises as
/// `fail.Exception`, `_pytest.outcomes.Failed`). An `[[attributes]]` row types an instance an
/// attribute holds, and an entry's `aliases` are the names an import gives a class.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HeldClass {
    /// The attribute, through the function as an import names it (`pytest.fail.Exception`).
    pub symbol: String,
    /// The class, by the name an import of its defining module gives it.
    pub class: String,
}

/// A fixture pytest or a plugin provides to every test (`[[fixtures]]`): in every release the
/// distribution's `verified` range admits ([`Distribution`]), a test or fixture requesting the
/// fixture `name` by a parameter receives an instance of the class `type` (`monkeypatch`, a
/// `pytest.MonkeyPatch`). A plugin's rows hold for a project only when it declares the
/// plugin's distribution ([`PytestSetup`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FixtureRow {
    pub name: String,
    /// The class, by the name an annotation would give it (`pytest.MonkeyPatch`).
    #[serde(rename = "type")]
    pub class: String,
    /// The distribution providing it (`pytest` for pytest's own, `pytest-mock`).
    pub distribution: String,
}

/// What the project's files say of how pytest runs its tests, which the `[[fixtures]]` rows a
/// project reaches depend on ([`EffectiveEcosystemKb::with_pytest`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PytestSetup {
    /// The distributions the project declares (dependencies, extras, development groups),
    /// normalized: a plugin's fixtures exist only where its distribution is installed.
    pub declared: BTreeSet<String>,
    /// A pytest setting heki does not read changes discovery or loads plugins
    /// (`python_files`, `python_classes`, `python_functions`, `addopts` with `-p`): heki cannot
    /// tell which functions pytest calls with fixtures.
    pub discovery_open: bool,
    /// The settings turn off collecting the functions and classes a test file imports
    /// (`collect_imported_tests = false`).
    pub skips_imported_tests: bool,
}

/// A distribution whose catalog rows were checked against its releases
/// (`[[distributions]]`): every entry and attribute row under `packages` holds in each release
/// `verified` admits, which `tests/sentinel/verify_ecosystem_kb.py` checks on the oldest, the
/// newest, and the first and last of each major release. The analysis never reads the project's
/// versions.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Distribution {
    /// The name on PyPI (`google-genai`).
    pub name: String,
    /// The import packages whose rows it covers (`google.genai`).
    pub packages: Vec<String>,
    /// A PEP 440 version specifier (`>=1.66,<3`).
    pub verified: String,
}

/// On-disk shape of one `kb/ecosystem/*.toml` file.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct EcosystemKbFile {
    #[serde(default)]
    opaque_packages: Vec<String>,
    #[serde(default)]
    distributions: Vec<Distribution>,
    #[serde(default)]
    provides: Vec<Provides>,
    #[serde(default)]
    requires: Vec<Requires>,
    #[serde(default)]
    entries: Vec<EcosystemEntry>,
    #[serde(default)]
    attributes: Vec<AttributeType>,
    #[serde(default)]
    class_attributes: Vec<ClassAttribute>,
    #[serde(default)]
    pattern_parameters: Vec<PatternParameter>,
    #[serde(default)]
    held_classes: Vec<HeldClass>,
    #[serde(default)]
    fixtures: Vec<FixtureRow>,
    #[serde(default)]
    getattr_objects: Vec<GetattrObject>,
    #[serde(default)]
    patches: Vec<Patch>,
    #[serde(default)]
    invokes: Vec<Invokes>,
    #[serde(default)]
    cached_properties: Vec<CachedPropertyDecorator>,
    #[serde(default)]
    calls_unawaited: Vec<UnawaitedCall>,
    #[serde(default)]
    declared_fields: Vec<DeclaredFields>,
    #[serde(default)]
    annotation_readers: Vec<AnnotationReaders>,
    #[serde(default)]
    starts: Vec<Starts>,
}

fn parse_ecosystem_file(file: &'static str, text: &str) -> Result<EcosystemKbFile, KbError> {
    toml::from_str(text).map_err(|cause| KbError::Toml { file, cause })
}

/// Top-level package of a dotted symbol (`"requests.Session.get"` -> `"requests"`).
fn top_level_package(symbol: &str) -> &str {
    symbol.split_once('.').map_or(symbol, |(head, _)| head)
}

/// Materialized Layer 2 KB exposed exclusively to `heki_effect`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct EffectiveEcosystemKb {
    pub entries: BTreeMap<String, EcosystemEntry>,
    pub opaque_packages: Vec<String>,
    /// The symbols `[[tool.heki.ecosystem]]` names ([`Self::declared`]).
    pub user_symbols: BTreeSet<String>,
    /// What each listed library call runs of the values it is handed ([`Invokes`]).
    pub invokes: BTreeMap<String, Invokes>,
    /// The cached-property decorators known to keep the value in the instance `__dict__`
    /// ([`CachedPropertyDecorator`]).
    pub cached_properties: BTreeMap<String, CachedPropertyDecorator>,
    /// The callable each listed library call calls without awaiting it ([`UnawaitedCall`]).
    pub calls_unawaited: BTreeMap<String, UnawaitedCall>,
    /// Where libraries keep the fields a class declares ([`DeclaredFields`]).
    pub declared_fields: Vec<DeclaredFields>,
    /// The library code that reads annotations at run time ([`AnnotationReaders`]).
    pub annotation_readers: Vec<AnnotationReaders>,
    /// `Class.attribute` -> the class of what reading it on an instance gives
    /// ([`AttributeType`]), the built-in rows and the users' `attribute-type`.
    pub attributes: BTreeMap<String, String>,
    /// The attributes library bases give the class objects deriving from them
    /// ([`ClassAttribute`]).
    #[serde(default)]
    pub class_attributes: Vec<ClassAttribute>,
    /// The library parameters that take a regular expression ([`PatternParameter`]).
    #[serde(default)]
    pub pattern_parameters: Vec<PatternParameter>,
    /// The attribute of a library function -> the class it holds ([`HeldClass`]).
    #[serde(default)]
    pub held_classes: BTreeMap<String, String>,
    /// Every `[[fixtures]]` row ([`FixtureRow`]); [`Self::fixture_class`] answers from those
    /// the project reaches ([`Self::with_pytest`]).
    #[serde(default)]
    pub fixture_rows: Vec<FixtureRow>,
    /// The fixtures the project's tests reach, by name -> class ([`Self::with_pytest`]); `None`
    /// when heki cannot tell which functions pytest calls with fixtures.
    #[serde(default)]
    pub fixtures: Option<BTreeMap<String, String>>,
    /// Whether pytest leaves out the functions and classes a test file imports
    /// ([`PytestSetup::skips_imported_tests`]). Only the test listing of `heki inspect` reads
    /// it, so the digest does not key it.
    #[serde(default)]
    pub skips_imported_tests: bool,
    /// The library objects serving attribute names through `__getattr__`, by symbol, with
    /// their classes ([`GetattrObject`]).
    #[serde(default)]
    pub getattr_objects: BTreeMap<String, String>,
    /// The library calls replacing an attribute or an item, by symbol ([`Patch`]).
    #[serde(default)]
    pub patches: BTreeMap<String, Patch>,
    /// The library calls starting a process or a thread, by symbol ([`Starts`]).
    #[serde(default)]
    pub starts: BTreeMap<String, Starts>,
    /// The releases each distribution's rows were checked against ([`Distribution`]); the
    /// analysis never reads them.
    pub distributions: Vec<Distribution>,
    /// The modules distributions install under other names than their own ([`Provides`]).
    pub provides: Vec<Provides>,
    /// What installing a distribution installs with it ([`Requires`]).
    pub requires: Vec<Requires>,
    /// The last name of every symbol with a [`EcosystemEntry::result_of`] (`to_thread`,
    /// `run_in_executor`), so a call of another name is known to hand nothing back without
    /// resolving it ([`Self::may_hand_back`]).
    pub result_of_names: BTreeSet<String>,
    /// The last name of every symbol with a [`EcosystemEntry::loads_module`] (`import_module`,
    /// `__import__`), so a call of that name is known to be one that may import a module by name
    /// ([`Self::may_load_module`]).
    #[serde(default)]
    pub loads_module_names: BTreeSet<String>,
    /// Catalog class -> the library class whose methods it has, by the [`EcosystemEntry::api`]
    /// of its methods' entries ([`Self::api_class`]).
    pub api_classes: BTreeMap<String, String>,
    /// Another import name of a catalog class -> the class ([`EcosystemEntry::aliases`]).
    #[serde(default)]
    pub class_aliases: BTreeMap<String, String>,
    /// Every name some class's [`EcosystemEntry::effect_methods`] lists.
    #[serde(default)]
    pub effect_method_names: BTreeSet<String>,
    /// The last name of every method with an [`EcosystemEntry::sets_receiver_state`] (`mount`),
    /// and the parameters the cases of a class with states test to pick one (`transport`): a
    /// call passing none of them, through a name heki cannot type, sets no state
    /// ([`Self::may_set_state`]).
    #[serde(default)]
    pub state_names: BTreeSet<String>,
    /// A class some case keeping a receiver's state tests an argument for
    /// ([`EcosystemEntry::sets_receiver_state`]: `requests.adapters.HTTPAdapter` of
    /// `requests.Session.mount`), or a case of the constructor of a class with states
    /// (`httpx.HTTPTransport` of `httpx.Client`) -> the classes whose state such an argument
    /// keeps ([`Self::state_keepers`]).
    #[serde(default)]
    pub kept_states: BTreeMap<String, BTreeSet<String>>,
    /// A name a catalog row looks up on an instance of its class ([`Self::replaceable_names`])
    /// -> the classes whose rows look it up ([`Self::classes_looking_up`]): the row's symbol and
    /// the symbol's class, as [`Self::rows_of`] gives the row for both.
    #[serde(default)]
    pub looked_up_by: BTreeMap<String, BTreeSet<String>>,
    /// The classes and the flags some case tests an argument for ([`ArgCase::instance_of`],
    /// [`ArgCase::flag`]), with the catalog classes of [`Self::api_classes`]: what of an
    /// argument's class and flags can decide a case or a method ([`Self::decides_class`]).
    pub case_classes: BTreeSet<String>,
    pub case_flags: BTreeSet<String>,
    pub digest: String,
    /// The rows of the Python environment library types are read from
    /// (`[tool.heki.library-types]`), `None` when the project reads none.
    #[serde(skip)]
    pub environment: Option<std::sync::Arc<dyn EnvironmentRows>>,
}

impl EffectiveEcosystemKb {
    pub fn materialize(raw: Vec<EcosystemEntry>, opaque_packages: Vec<String>) -> Self {
        let mut entries = BTreeMap::new();
        for entry in raw {
            entries.insert(entry.symbol.clone(), entry.normalized());
        }
        let digest = blake3::hash(
            format!(
                "{}|{}",
                serde_json::to_string(&entries).unwrap_or_default(),
                opaque_packages.join(",")
            )
            .as_bytes(),
        )
        .to_hex()
        .to_string();
        let result_of_names = entries
            .values()
            .filter(|e| e.result_of.is_some())
            .map(|e| e.symbol.rsplit('.').next().unwrap_or(&e.symbol).to_owned())
            .collect();
        let loads_module_names = entries
            .values()
            .filter(|e| e.loads_module.is_some())
            .map(|e| e.symbol.rsplit('.').next().unwrap_or(&e.symbol).to_owned())
            .collect();
        let api_classes = entries
            .values()
            .filter_map(|e| {
                let (class, method) = e.symbol.rsplit_once('.')?;
                let (api_class, api_method) = e.api.as_deref()?.rsplit_once('.')?;
                (method == api_method).then(|| (class.to_owned(), api_class.to_owned()))
            })
            .collect::<BTreeMap<String, String>>();
        let cases = || entries.values().flat_map(|e| &e.cases);
        let case_classes = cases()
            .flat_map(|c| {
                c.instance_of
                    .iter()
                    .chain(c.also.iter().flat_map(|a| &a.instance_of))
            })
            .cloned()
            .chain(api_classes.keys().cloned())
            .collect();
        let case_flags = cases()
            .flat_map(|c| c.flag.iter().chain(c.also.iter().flat_map(|a| &a.flag)))
            .cloned()
            .collect();
        let class_aliases = (entries.values())
            .flat_map(|e| (e.aliases.iter()).map(|alias| (alias.clone(), e.symbol.clone())))
            .collect();
        let effect_method_names = (entries.values())
            .flat_map(|e| e.effect_methods.iter().cloned())
            .collect();
        let has_states = |symbol: &String| api_classes.values().any(|l| l == symbol);
        let state_names = (entries.values())
            .flat_map(|e| {
                let method = (e.sets_receiver_state.as_ref())
                    .map(|_| e.symbol.rsplit('.').next().unwrap_or(&e.symbol).to_owned());
                let params = (e.cases.iter())
                    .filter(|c| c.return_type.is_some() && has_states(&e.symbol))
                    .filter_map(|c| c.param.clone());
                method.into_iter().chain(params)
            })
            .collect();
        let mut kept_states: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for e in entries.values() {
            let class = (e.symbol.rsplit_once('.')).map_or(e.symbol.as_str(), |(class, _)| class);
            let receiver = (e.sets_receiver_state.iter().flatten()).map(|c| (c, class));
            // A constructor's case picking a state of its class keeps that state with the
            // argument it tests (a client's transport).
            let constructed = (e.cases.iter())
                .filter(|c| c.return_type.is_some() && has_states(&e.symbol))
                .map(|c| (c, e.symbol.as_str()));
            for (case, class) in receiver.chain(constructed) {
                let tested =
                    (case.instance_of.iter()).chain(case.also.iter().flat_map(|a| &a.instance_of));
                for arg in tested {
                    (kept_states.entry(arg.clone()).or_default()).insert(class.to_owned());
                }
            }
        }
        let mut kb = Self {
            class_aliases,
            effect_method_names,
            state_names,
            kept_states,
            looked_up_by: BTreeMap::new(),
            entries,
            opaque_packages,
            user_symbols: BTreeSet::new(),
            invokes: BTreeMap::new(),
            cached_properties: BTreeMap::new(),
            calls_unawaited: BTreeMap::new(),
            declared_fields: Vec::new(),
            annotation_readers: Vec::new(),
            attributes: BTreeMap::new(),
            class_attributes: Vec::new(),
            pattern_parameters: Vec::new(),
            held_classes: BTreeMap::new(),
            fixture_rows: Vec::new(),
            fixtures: None,
            skips_imported_tests: false,
            getattr_objects: BTreeMap::new(),
            patches: BTreeMap::new(),
            starts: BTreeMap::new(),
            distributions: Vec::new(),
            provides: Vec::new(),
            requires: Vec::new(),
            result_of_names,
            loads_module_names,
            api_classes,
            case_classes,
            case_flags,
            digest,
            environment: None,
        };
        let mut looked_up_by: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for symbol in kb.entries.keys() {
            // The row is one of its own symbol's and of its class's.
            let class = symbol.rsplit_once('.').map(|(class, _)| class);
            for name in kb.replaceable_names(symbol) {
                let classes = looked_up_by.entry(name.to_owned()).or_default();
                classes.extend(
                    std::iter::once(symbol.as_str())
                        .chain(class)
                        .map(str::to_owned),
                );
            }
        }
        kb.looked_up_by = looked_up_by;
        kb
    }

    /// Embed `kb/ecosystem/*.toml` via `include_str!` and merge user `overrides`, in order:
    /// each sets the keys it lists on the entry for its `symbol` (a built-in one, or a new
    /// one). A new entry inside an opaque package is `opaque_to_layer3`.
    pub fn load_builtin(overrides: &[EcosystemPatch]) -> Result<Self, KbError> {
        let mut raw: BTreeMap<String, EcosystemEntry> = BTreeMap::new();
        let mut opaque_packages = Vec::new();
        let mut invokes = BTreeMap::new();
        let mut cached_properties = BTreeMap::new();
        let mut calls_unawaited = BTreeMap::new();
        let mut declared_fields = Vec::new();
        let mut annotation_readers = Vec::new();
        let mut attributes = BTreeMap::new();
        let mut class_attributes = Vec::new();
        let mut pattern_parameters = Vec::new();
        let mut held_classes = BTreeMap::new();
        let mut fixture_rows = Vec::new();
        let mut getattr_objects = BTreeMap::new();
        let mut patches = BTreeMap::new();
        let mut starts = BTreeMap::new();
        let mut distributions = Vec::new();
        let mut provides = Vec::new();
        let mut requires = Vec::new();
        for &(file, text) in ECOSYSTEM_KB_FILES {
            let parsed = parse_ecosystem_file(file, text)?;
            distributions.extend(parsed.distributions);
            provides.extend(parsed.provides);
            requires.extend(parsed.requires);
            raw.extend(parsed.entries.into_iter().map(|e| (e.symbol.clone(), e)));
            attributes.extend(parsed.attributes.into_iter().map(|a| (a.symbol, a.class)));
            class_attributes.extend(parsed.class_attributes);
            pattern_parameters.extend(parsed.pattern_parameters);
            held_classes.extend(parsed.held_classes.into_iter().map(|h| (h.symbol, h.class)));
            fixture_rows.extend(parsed.fixtures);
            getattr_objects.extend(
                parsed
                    .getattr_objects
                    .into_iter()
                    .map(|o| (o.symbol, o.class)),
            );
            patches.extend(parsed.patches.into_iter().map(|p| (p.symbol.clone(), p)));
            starts.extend(parsed.starts.into_iter().map(|s| (s.symbol.clone(), s)));
            opaque_packages.extend(parsed.opaque_packages);
            invokes.extend(parsed.invokes.into_iter().map(|i| (i.symbol.clone(), i)));
            cached_properties.extend(
                parsed
                    .cached_properties
                    .into_iter()
                    .map(|c| (c.symbol.clone(), c)),
            );
            calls_unawaited.extend(
                parsed
                    .calls_unawaited
                    .into_iter()
                    .map(|c| (c.symbol.clone(), c)),
            );
            declared_fields.extend(parsed.declared_fields);
            annotation_readers.extend(parsed.annotation_readers);
        }
        opaque_packages.sort();
        opaque_packages.dedup();
        for patch in overrides {
            if let Some(class) = &patch.attribute_type {
                attributes.insert(patch.symbol.clone(), class.clone());
                // `data-value` is the one entry key that may stand beside it (what reading the
                // attribute gives).
                if patch.data_value.is_none() {
                    continue;
                }
            }
            let package = top_level_package(&patch.symbol);
            let entry = raw
                .entry(patch.symbol.clone())
                .or_insert_with(|| EcosystemEntry {
                    symbol: patch.symbol.clone(),
                    opaque_to_layer3: opaque_packages.iter().any(|p| p == package),
                    ..EcosystemEntry::default()
                });
            patch.apply(entry);
        }
        let mut kb = Self::materialize(raw.into_values().collect(), opaque_packages);
        let listed = serde_json::to_string(&invokes).unwrap_or_default();
        let caches = serde_json::to_string(&cached_properties).unwrap_or_default();
        let unawaited = serde_json::to_string(&calls_unawaited).unwrap_or_default();
        let fields = serde_json::to_string(&declared_fields).unwrap_or_default();
        let readers = serde_json::to_string(&annotation_readers).unwrap_or_default();
        let read = serde_json::to_string(&attributes).unwrap_or_default();
        let class_read = serde_json::to_string(&class_attributes).unwrap_or_default();
        let patterns = serde_json::to_string(&pattern_parameters).unwrap_or_default();
        let held = serde_json::to_string(&held_classes).unwrap_or_default();
        let fixtures = serde_json::to_string(&fixture_rows).unwrap_or_default();
        let served = serde_json::to_string(&getattr_objects).unwrap_or_default();
        let patched = serde_json::to_string(&patches).unwrap_or_default();
        let started = serde_json::to_string(&starts).unwrap_or_default();
        let provided = serde_json::to_string(&provides).unwrap_or_default();
        let required = serde_json::to_string(&requires).unwrap_or_default();
        let mut stub_digest = blake3::Hasher::new();
        for text in StubTable::texts() {
            stub_digest.update(text.as_bytes());
        }
        let stubs = stub_digest.finalize().to_hex();
        kb.digest = blake3::hash(
            format!(
                "{}|{listed}|{caches}|{unawaited}|{fields}|{readers}|{read}|{class_read}|{patterns}|{held}|{fixtures}|{served}|{patched}|{started}|{provided}|{required}|{stubs}",
                kb.digest
            )
            .as_bytes(),
        )
        .to_hex()
        .to_string();
        kb.invokes = invokes;
        kb.cached_properties = cached_properties;
        kb.calls_unawaited = calls_unawaited;
        kb.declared_fields = declared_fields;
        kb.annotation_readers = annotation_readers;
        kb.attributes = attributes;
        kb.class_attributes = class_attributes;
        kb.pattern_parameters = pattern_parameters;
        kb.held_classes = held_classes;
        kb.fixture_rows = fixture_rows;
        kb.getattr_objects = getattr_objects;
        kb.patches = patches;
        kb.starts = starts;
        kb.distributions = distributions;
        kb.provides = provides;
        kb.requires = requires;
        kb.user_symbols = overrides
            .iter()
            .filter(|p| p.attribute_type.is_none())
            .map(|p| p.symbol.clone())
            .collect();
        if !kb.user_symbols.is_empty() {
            let users: Vec<&str> = kb.user_symbols.iter().map(String::as_str).collect();
            let keyed = format!("{}|{}", kb.digest, users.join(","));
            kb.digest = blake3::hash(keyed.as_bytes()).to_hex().to_string();
        }
        Ok(kb)
    }

    /// The entry of `symbol` when the project's configuration names it: a declaration of one
    /// of the project's own functions. A function the project defines is followed through its
    /// body otherwise, also when the built-in catalog lists its name (a package's own source).
    pub fn declared(&self, symbol: &str) -> Option<&EcosystemEntry> {
        self.user_symbols
            .contains(symbol)
            .then(|| self.entries.get(symbol))
            .flatten()
    }

    /// The other dotted names of what `name`, a library class or a member of one, names: the
    /// class under each other name an import gives it ([`EcosystemEntry::aliases`], and the
    /// alias rows of the bundled stubs), with the rest of `name` as written, a glob included
    /// (`json.JSONDecoder.*` of `json.decoder.JSONDecoder.*`). Sorted.
    pub fn other_names(&self, name: &str) -> Vec<String> {
        let a_class = |end: &usize| stubs::names_a_class(&name[..*end]);
        let ends = std::iter::once(name.len()).chain(name.rmatch_indices('.').map(|(at, _)| at));
        for end in ends.filter(a_class) {
            let (class, member) = name.split_at(end);
            let mut names = self.stubs().class_names(class);
            let listed = (self.class_aliases.get(class)).map_or(class, String::as_str);
            let aliases = (self.class_aliases.iter()).filter(|(_, of)| *of == listed);
            names.extend(aliases.flat_map(|(alias, of)| [alias.clone(), of.clone()]));
            names.sort_unstable();
            names.dedup();
            names.retain(|n| n != class && stubs::names_a_class(n));
            if !names.is_empty() {
                return names.iter().map(|n| format!("{n}{member}")).collect();
            }
        }
        Vec::new()
    }

    pub fn lookup(&self, symbol: &str) -> Option<&EcosystemEntry> {
        self.entries.get(symbol)
    }

    /// Whether any row of the catalog names the library name `symbol`: an entry, or a row of
    /// one of the tables keyed by symbol ([`Patch`], [`Starts`], [`Invokes`],
    /// [`CachedPropertyDecorator`], [`UnawaitedCall`], [`HeldClass`]).
    pub fn names_symbol(&self, symbol: &str) -> bool {
        self.entries.contains_key(symbol)
            || self.patches.contains_key(symbol)
            || self.starts.contains_key(symbol)
            || self.invokes.contains_key(symbol)
            || self.cached_properties.contains_key(symbol)
            || self.calls_unawaited.contains_key(symbol)
            || self.held_classes.contains_key(symbol)
    }

    pub fn is_opaque_to_layer3(&self, top_level_package: &str) -> bool {
        self.opaque_packages.iter().any(|p| p == top_level_package)
    }

    /// What the call of `symbol` runs of the values it is handed, when the catalog lists it
    /// ([`Invokes`]).
    pub fn invoked(&self, symbol: &str) -> Option<&Invokes> {
        self.invokes.get(symbol)
    }

    /// The catalog's entry for the cached-property decorator `symbol`, when it lists it as
    /// keeping the value in the instance `__dict__` ([`CachedPropertyDecorator`]).
    pub fn cached_property(&self, symbol: &str) -> Option<&CachedPropertyDecorator> {
        self.cached_properties.get(symbol)
    }

    /// Whether a row of `[[declared_fields]]` lists an attribute named `attr`.
    pub fn keeps_fields_in(&self, attr: &str) -> bool {
        (self.declared_fields.iter()).any(|row| row.attributes.iter().any(|a| a == attr))
    }

    /// Whether the library class `class` is a base whose subclasses get attributes holding the
    /// fields they declare ([`DeclaredFields`]).
    pub fn is_fields_base(&self, class: &str) -> bool {
        (self.declared_fields.iter()).any(|row| row.bases.iter().any(|b| b == class))
    }

    /// What the library class `class` reads of the annotations of the classes deriving from it
    /// at run time, when the catalog lists it ([`AnnotationReaders`]).
    pub fn base_reads_annotations(&self, class: &str) -> Option<AnnotationsRead> {
        self.annotations_read(|row| row.bases.iter().any(|b| b == class))
    }

    /// Whether the library class `class` reads the annotations only of a class naming it among
    /// its own bases: every row listing it says so ([`AnnotationReaders::direct_bases_only`]).
    pub fn reads_direct_subclasses_only(&self, class: &str) -> bool {
        let mut rows =
            (self.annotation_readers.iter()).filter(|row| row.bases.iter().any(|b| b == class));
        let first = rows.next();
        first.is_some_and(|row| row.direct_bases_only) && rows.all(|row| row.direct_bases_only)
    }

    /// What the library decorator `decorator` reads of the annotations of the function or class
    /// it decorates at run time, when the catalog lists it ([`AnnotationReaders`]).
    pub fn decorator_reads_annotations(&self, decorator: &str) -> Option<AnnotationsRead> {
        self.annotations_read(|row| row.decorators.iter().any(|d| d == decorator))
    }

    /// Whether the catalog says the library decorator `decorator` reads the annotations only
    /// when the function it registered is used ([`AnnotationsWhen::Call`]), not as it runs.
    pub fn decorator_reads_at_call(&self, decorator: &str) -> bool {
        (self.annotation_readers.iter()).any(|row| {
            row.when == AnnotationsWhen::Call && row.decorators.iter().any(|d| d == decorator)
        })
    }

    /// How the library decorator or base `symbol` reads a string annotation, when the catalog
    /// says ([`AnnotationReaders::strings`]): the most any row listing it reads.
    pub fn annotation_strings(&self, symbol: &str) -> Option<StringAnnotations> {
        (self.annotation_readers.iter())
            .filter(|row| row.decorators.iter().chain(&row.bases).any(|s| s == symbol))
            .filter_map(|row| row.strings)
            .max()
    }

    /// Whether the library function `symbol` reads the annotations of what it is passed
    /// ([`AnnotationReaders`]).
    pub fn reads_passed_annotations(&self, symbol: &str) -> bool {
        (self.annotation_readers.iter()).any(|row| row.functions.iter().any(|f| f == symbol))
    }

    fn annotations_read(
        &self,
        lists: impl Fn(&AnnotationReaders) -> bool,
    ) -> Option<AnnotationsRead> {
        let mut rows = self.annotation_readers.iter().filter(|row| lists(row));
        // A row reading functions' annotations reads more than one reading fields only.
        rows.clone()
            .find(|row| row.reads == AnnotationsRead::Functions)
            .or_else(|| rows.next())
            .map(|row| row.reads)
    }

    /// How the attribute `attr` of the classes deriving from the library class `base` holds
    /// the fields they declare, when the catalog lists it ([`DeclaredFields`]).
    pub fn base_fields(&self, base: &str, attr: &str) -> Option<FieldItems> {
        self.fields_attribute(attr, |row| row.bases.iter().any(|b| b == base))
    }

    /// How the attribute `attr` of the classes the class decorator `decorator` builds holds the
    /// fields they declare, when the catalog lists it ([`DeclaredFields`]).
    pub fn decorator_fields(&self, decorator: &str, attr: &str) -> Option<FieldItems> {
        self.fields_attribute(attr, |row| row.decorators.iter().any(|d| d == decorator))
    }

    fn fields_attribute(
        &self,
        attr: &str,
        source: impl Fn(&DeclaredFields) -> bool,
    ) -> Option<FieldItems> {
        (self.declared_fields.iter())
            .find(|row| source(row) && row.attributes.iter().any(|a| a == attr))
            .map(|row| row.items)
    }

    /// How what the function `symbol` returns holds the fields of the class passed first, or of
    /// the class of the instance passed first, when the catalog lists it ([`DeclaredFields`]).
    pub fn function_fields(&self, symbol: &str) -> Option<FieldItems> {
        (self.declared_fields.iter())
            .find(|row| row.functions.iter().any(|f| f == symbol))
            .map(|row| row.items)
    }

    /// The distributions the catalog lists as installing the module `module` under another
    /// name ([`Provides`]): those listing it or a package holding it.
    pub fn distributions_providing(&self, module: &str) -> impl Iterator<Item = &str> {
        self.provides
            .iter()
            .filter(move |p| {
                p.modules.iter().any(|m| {
                    module
                        .strip_prefix(m.as_str())
                        .is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
                })
            })
            .map(|p| p.distribution.as_str())
    }

    /// The callable argument the call of `entry` calls without awaiting what it returns
    /// (`EFF115`, `EFF116`): the one `[[calls_unawaited]]` lists for it, or an offloading API's,
    /// which a worker thread calls and whose result the call hands back as it is.
    pub fn unawaited_callable(&self, entry: &EcosystemEntry) -> Option<UnawaitedCall> {
        self.calls_unawaited
            .get(&entry.symbol)
            .cloned()
            .or_else(|| {
                entry.offloads_blocking_arg.map(|k| UnawaitedCall {
                    symbol: entry.symbol.clone(),
                    arg: Some(k),
                    hands_back: true,
                    ..UnawaitedCall::default()
                })
            })
    }

    /// Whether a call of a function or method named `name` may be one of an entry with a
    /// [`EcosystemEntry::result_of`].
    pub fn may_hand_back(&self, name: &str) -> bool {
        self.result_of_names.contains(name)
    }

    /// Whether a call of a method named `name`, or one passing an argument named `name`, may set
    /// the state of a catalog class's instance ([`Self::state_names`]).
    pub fn may_set_state(&self, name: &str) -> bool {
        self.state_names.contains(name)
    }

    /// The class, the cases keeping the state, and the parameters of each method named `name`
    /// that sets its receiver's state ([`EcosystemEntry::sets_receiver_state`],
    /// [`EcosystemEntry::params`]), whatever its class.
    pub fn receiver_state_rows<'k>(
        &'k self,
        name: &'k str,
    ) -> impl Iterator<Item = (&'k str, &'k [ArgCase], &'k [String])> {
        (self.entries.values()).filter_map(move |e| {
            let (class, method) = e.symbol.rsplit_once('.')?;
            let kept = e.sets_receiver_state.as_deref()?;
            (method == name).then_some((class, kept, &e.params[..]))
        })
    }

    /// Whether a call of a function or method named `name` may be one of an entry with a
    /// [`EcosystemEntry::loads_module`] (`importlib.import_module`, `__import__`).
    pub fn may_load_module(&self, name: &str) -> bool {
        self.loads_module_names.contains(name)
    }

    /// The library class whose methods the catalog class `class` has
    /// (`sqlite3.connect(file).cursor()` -> `sqlite3.Cursor`): an instance of `class` is an
    /// instance of that class in a state the catalog knows (on a file, in memory).
    pub fn api_class(&self, class: &str) -> Option<&str> {
        self.api_classes.get(class).map(String::as_str)
    }

    /// The catalog classes of the library class `library`: its instances in the states the
    /// catalog knows ([`Self::api_class`]).
    pub fn states_of<'k>(&'k self, library: &'k str) -> impl Iterator<Item = &'k str> + 'k {
        self.api_classes
            .iter()
            .filter(move |(_, l)| *l == library)
            .map(|(class, _)| class.as_str())
    }

    /// The catalog classes the library class `class` may be: itself when it has rows, else those
    /// of its package and its name, as it may be one of them under another import path
    /// (`requests.sessions.Session` is `requests.Session`, never `requests.Response`).
    pub fn classes_named(&self, class: &str) -> BTreeSet<String> {
        if self.rows_of(class).next().is_some() {
            return BTreeSet::from([class.to_owned()]);
        }
        let Some((package, _)) = class.split_once('.') else {
            return BTreeSet::new();
        };
        let name = class.rsplit('.').next();
        let within = |s: &str| (s.strip_prefix(package)).is_some_and(|rest| rest.starts_with('.'));
        let from = (
            std::ops::Bound::Included(package),
            std::ops::Bound::Unbounded,
        );
        (self.entries.range::<str, _>(from))
            .map(|(symbol, _)| symbol.as_str())
            .take_while(|symbol| symbol.starts_with(package))
            .flat_map(|symbol| [symbol, symbol.rsplit_once('.').map_or("", |(c, _)| c)])
            .filter(|c| within(c) && c.rsplit('.').next() == name)
            .map(str::to_owned)
            .collect()
    }

    /// The classes with an argument of which a case of the rows of `class` keeps its state
    /// ([`Self::kept_states`]: a
    /// `requests.Session`'s mounted `requests.adapters.HTTPAdapter`, an `httpx.Client`'s
    /// `httpx.HTTPTransport`).
    pub fn state_keepers<'k>(&'k self, class: &'k str) -> impl Iterator<Item = &'k str> + 'k {
        (self.kept_states.iter())
            .filter(move |(_, kept)| kept.contains(class))
            .map(|(keeper, _)| keeper.as_str())
    }

    /// The names the rows of the [`Self::state_keepers`] of `class` look up
    /// ([`Self::replaceable_names`]): a session's mounted adapter's `send`, a client's
    /// transport's `handle_request`.
    pub fn keepers_looked_up<'k>(&'k self, class: &'k str) -> impl Iterator<Item = &'k str> + 'k {
        self.state_keepers(class)
            .flat_map(|keeper| self.looked_up(keeper))
    }

    /// The names the rows of the catalog class `class` look up ([`Self::replaceable_names`]).
    pub fn looked_up<'k>(&'k self, class: &'k str) -> impl Iterator<Item = &'k str> + 'k {
        (self.rows_of(class)).flat_map(|symbol| self.replaceable_names(symbol))
    }

    /// The symbols of the rows of the catalog class `class`: its own and its methods'
    /// (`requests.Session`, `requests.Session.get`).
    pub fn rows_of<'k>(&'k self, class: &'k str) -> impl Iterator<Item = &'k str> + 'k {
        let method = move |s: &str| {
            (s.strip_prefix(class).and_then(|m| m.strip_prefix('.')))
                .is_some_and(|m| !m.contains('.'))
        };
        let from = (std::ops::Bound::Included(class), std::ops::Bound::Unbounded);
        (self.entries.range::<str, _>(from))
            .map(|(s, _)| s.as_str())
            .take_while(move |s| s.starts_with(class))
            .filter(move |s| *s == class || method(s))
    }

    /// Whether an argument's class can select a case, or a method of a catalog class.
    pub fn decides_class(&self, class: &str) -> bool {
        self.case_classes.contains(class)
    }

    /// Whether an argument setting the flag `name` can select a case.
    pub fn decides_flag(&self, name: &str) -> bool {
        self.case_flags.contains(name)
    }

    /// Whether a row of the catalog types an attribute named `attr`, on any class.
    pub fn types_attribute_named(&self, attr: &str) -> bool {
        self.attributes.keys().any(|symbol| {
            symbol
                .rsplit_once('.')
                .is_some_and(|(_, name)| name == attr)
        })
    }

    /// The types the stubs of the standard library and of the bundled libraries declare for call
    /// results and attribute reads (Layer 2 only: the Soundness lane never reaches this table).
    pub fn stubs(&self) -> &'static StubTable {
        StubTable::embedded()
    }

    /// The class of what reading `attr` on an instance of exactly the library class `class`
    /// gives, when the catalog lists it ([`AttributeType`]).
    pub fn attribute_type(&self, class: &str, attr: &str) -> Option<&str> {
        self.attributes
            .get(&format!("{class}.{attr}"))
            .map(String::as_str)
    }

    /// Whether storing `attr` on an instance of a subclass of the library base `base` stores
    /// it in the instance as far as `base` goes ([`EcosystemEntry::plain_attributes_except`]).
    pub fn stores_plainly(&self, base: &str, attr: &str) -> bool {
        (self
            .lookup(base)
            .and_then(|e| e.plain_attributes_except.as_ref()))
        .is_some_and(|except| !except.iter().any(|name| name == attr))
    }

    /// The names the catalogued method `symbol` of a library class looks up on the instance: its
    /// class's and its own ([`EcosystemEntry::delegates_to`]).
    pub fn delegates_of(&self, symbol: &str) -> impl Iterator<Item = &String> {
        let class = symbol.rsplit_once('.').map_or(symbol, |(class, _)| class);
        let names = |s: &str| {
            self.lookup(s)
                .map_or(&[][..], |e| e.delegates_to.as_slice())
        };
        names(class).iter().chain(names(symbol))
    }

    /// The names a project class deriving from a library class replaces what the library method
    /// `symbol` runs by binding: those the catalog says the method looks up on the instance
    /// ([`Self::delegates_of`]), and, where the catalog tells states of the class apart (a
    /// client's transport, [`Self::states_of`]), the constructor, which sets the state with
    /// arguments heki does not read, and the method itself, whose override runs the library's
    /// through `super()` on such an instance.
    pub fn replaceable_names<'k>(&'k self, symbol: &'k str) -> Vec<&'k str> {
        let mut names: Vec<&str> = self.delegates_of(symbol).map(String::as_str).collect();
        if let Some((library, method)) = symbol.rsplit_once('.')
            && self.states_of(library).next().is_some()
        {
            names.extend(["__init__", "__new__", method]);
        }
        names
    }

    /// The classes whose rows ([`Self::rows_of`]) look up `name` on an instance
    /// ([`Self::replaceable_names`], [`Self::looked_up_by`]).
    pub fn classes_looking_up<'k>(&'k self, name: &str) -> impl Iterator<Item = &'k str> + 'k {
        (self.looked_up_by.get(name).into_iter().flatten()).map(String::as_str)
    }

    /// Whether the library methods that look `name` up on an instance call it (`request` of a
    /// `requests.Session`): a class whose rows look it up has a row for its method of that name.
    /// They read any other name as a state (`adapters`).
    pub fn calls_looked_up(&self, name: &str) -> bool {
        (self.classes_looking_up(name))
            .any(|class| self.lookup(&format!("{class}.{name}")).is_some())
    }

    /// The library base whose methods the call of `symbol` runs on an instance it makes, and
    /// those methods ([`EcosystemEntry::effect_through`], [`EcosystemEntry::effect_methods`]).
    pub fn effect_through(&self, symbol: &str) -> Option<(&str, &[String])> {
        let base = self.lookup(symbol)?.effect_through.as_deref()?;
        Some((base, self.lookup(base)?.effect_methods.as_slice()))
    }

    /// The row of the library call `symbol` when it replaces an attribute or an item
    /// ([`Patch`]).
    pub fn patch(&self, symbol: &str) -> Option<&Patch> {
        self.patches.get(symbol)
    }

    /// The row of the library call `symbol` when it starts a process or a thread.
    pub fn starts(&self, symbol: &str) -> Option<&Starts> {
        self.starts.get(symbol)
    }

    /// The catalog under the project's pytest setup: the fixtures of pytest's own rows and of
    /// the plugins whose distribution the project declares, none at all when the setup leaves
    /// discovery open. The digest keeps the setup.
    pub fn with_pytest(mut self, setup: &PytestSetup) -> Self {
        let reached = (!setup.discovery_open).then(|| {
            (self.fixture_rows.iter())
                .filter(|row| {
                    row.distribution == "pytest" || setup.declared.contains(&row.distribution)
                })
                .map(|row| (row.name.clone(), row.class.clone()))
                .collect::<BTreeMap<_, _>>()
        });
        let keyed = format!(
            "{}|pytest|{}",
            self.digest,
            serde_json::to_string(&reached).unwrap_or_default()
        );
        self.digest = blake3::hash(keyed.as_bytes()).to_hex().to_string();
        self.fixtures = reached;
        self.skips_imported_tests = setup.skips_imported_tests;
        self
    }

    /// Whether heki can tell which functions pytest calls with fixtures ([`Self::with_pytest`]).
    pub fn pytest_discovery_known(&self) -> bool {
        self.fixtures.is_some()
    }

    /// The class of the catalog's fixture `name` the project reaches ([`Self::with_pytest`]).
    pub fn fixture_class(&self, name: &str) -> Option<&str> {
        self.fixtures.as_ref()?.get(name).map(String::as_str)
    }

    /// The class the attribute `symbol` of a library function holds, when the catalog lists it
    /// ([`HeldClass`]).
    pub fn held_class(&self, symbol: &str) -> Option<&str> {
        self.held_classes.get(symbol).map(String::as_str)
    }

    /// Whether the `__getattr__` of the library object `object` serves its attribute `name`
    /// ([`GetattrObject`]): `skip` of `pytest.mark`. A name starting with an underscore is left
    /// to the class's own attributes: Python looks dunder names up on the class, and
    /// `MarkGenerator` raises for a private one.
    pub fn getattr_object_serves(&self, object: &str, name: &str) -> bool {
        !name.starts_with('_') && self.getattr_objects.contains_key(object)
    }

    /// The `[[pattern_parameters]]` row that lists `symbol` ([`PatternParameter`]).
    pub fn pattern_parameter(&self, symbol: &str) -> Option<&PatternParameter> {
        (self.pattern_parameters.iter()).find(|row| row.symbols.iter().any(|s| s == symbol))
    }

    /// The rows of `[[class_attributes]]` for the library base `base` ([`ClassAttribute`]).
    pub fn class_attributes_of(&self, base: &str) -> impl Iterator<Item = &ClassAttribute> {
        (self.class_attributes.iter()).filter(move |row| row.base == base)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ExecEffectKind::*;
    use SoundnessParamEffect::*;
    use std::collections::BTreeSet;

    const PY316: PythonVersion = PythonVersion {
        major: 3,
        minor: 16,
    };

    #[test]
    fn literals_order_by_kind_then_value_and_agree_with_equality() {
        use LiteralValue::{Bool, Float, Int, Str};
        let mut literals = vec![
            Str("b".into()),
            Float(1.5),
            Int(2),
            Bool(true),
            Str("a".into()),
            Float(-0.5),
            Int(-1),
            Bool(false),
        ];
        literals.sort();
        assert_eq!(
            literals,
            [
                Bool(false),
                Bool(true),
                Int(-1),
                Int(2),
                Float(-0.5),
                Float(1.5),
                Str("a".into()),
                Str("b".into()),
            ]
        );
        assert_eq!(Float(0.0).cmp(&Float(-0.0)), std::cmp::Ordering::Equal);
        assert_eq!(Float(0.0), Float(-0.0));
    }

    #[test]
    fn layer1_downgrades_entries_past_verified_max_python() {
        let kb = EffectiveSoundnessKb::materialize(
            vec![
                SoundnessEntry {
                    symbol: "builtins.iter".into(),
                    return_exact_type: None,
                    param_effects: vec![SoundnessParamEffect::RetainedInReturn],
                    verified_max_python: PythonVersion::PY315,
                },
                SoundnessEntry {
                    symbol: "builtins.old_only".into(),
                    return_exact_type: None,
                    param_effects: vec![SoundnessParamEffect::ReadOnly],
                    verified_max_python: PythonVersion::PY312,
                },
            ],
            PythonVersion::PY315,
        );
        assert!(kb.entries.contains_key("builtins.iter"));
        assert!(!kb.entries.contains_key("builtins.old_only"));
    }

    /// `builtins.str` / `builtins.bytes` carry no
    /// `return_exact_type`: `__str__` / `__bytes__` may return a subclass that CPython passes
    /// through (witnessed by `tests/sentinel/verify_soundness_kb.py`).
    const LAYER1_REQUIRED: &[(&str, Option<&str>, &[SoundnessParamEffect])] = &[
        ("builtins.iter", None, &[RetainedInReturn]),
        ("builtins.enumerate", None, &[RetainedInReturn]),
        ("builtins.zip", None, &[RetainedInReturn]),
        ("builtins.map", None, &[RetainedInReturn, RetainedInReturn]),
        (
            "builtins.filter",
            None,
            &[RetainedInReturn, RetainedInReturn],
        ),
        ("builtins.reversed", None, &[RetainedInReturn]),
        ("builtins.memoryview", None, &[RetainedInReturn]),
        ("builtins.dict.keys", None, &[RetainedInReturn]),
        ("builtins.dict.values", None, &[RetainedInReturn]),
        ("builtins.dict.items", None, &[RetainedInReturn]),
        ("builtins.len", Some("int"), &[ReadOnly]),
        ("builtins.bool", Some("bool"), &[ReadOnly]),
        ("builtins.int", Some("int"), &[ReadOnly]),
        ("builtins.float", Some("float"), &[ReadOnly]),
        ("builtins.str", None, &[ReadOnly]),
        ("builtins.bytes", None, &[ReadOnly]),
        ("builtins.range", None, &[ReadOnly]),
        ("builtins.sorted", None, &[ReadOnly]),
        ("builtins.any", None, &[ReadOnly]),
        ("builtins.all", None, &[ReadOnly]),
        ("builtins.frozenset", None, &[ReadOnly]),
        ("builtins.frozendict", None, &[ReadOnly]),
        ("builtins.sum", None, &[ReadOnly, Escaped]),
        ("builtins.min", None, &[Escaped]),
        ("builtins.max", None, &[Escaped]),
        ("builtins.list", Some("list"), &[ReadOnly]),
        ("builtins.set", Some("set"), &[ReadOnly]),
        ("builtins.dict", Some("dict"), &[ReadOnly]),
        ("builtins.tuple", Some("tuple"), &[ReadOnly]),
        ("builtins.list.append", None, &[Mutated, Escaped]),
        ("builtins.list.extend", None, &[Mutated, ReadOnly]),
        ("builtins.list.insert", None, &[Mutated, ReadOnly, Escaped]),
        ("builtins.list.pop", None, &[Mutated, ReadOnly]),
        ("builtins.list.clear", None, &[Mutated]),
        ("builtins.list.reverse", None, &[Mutated]),
        ("builtins.list.sort", None, &[Mutated]),
        ("builtins.list.remove", None, &[Mutated, Escaped]),
        ("builtins.set.add", None, &[Mutated, Escaped]),
        ("builtins.set.update", None, &[Mutated, ReadOnly]),
        ("builtins.set.discard", None, &[Mutated, Escaped]),
        ("builtins.set.remove", None, &[Mutated, Escaped]),
        ("builtins.set.clear", None, &[Mutated]),
        ("builtins.dict.update", None, &[Mutated, ReadOnly]),
        (
            "builtins.dict.pop",
            None,
            &[Mutated, Escaped, RetainedInReturn],
        ),
        (
            "builtins.dict.setdefault",
            None,
            &[Mutated, Escaped, Escaped],
        ),
        ("builtins.dict.clear", None, &[Mutated]),
        ("builtins.list.copy", Some("list"), &[ReadOnly]),
        ("builtins.set.copy", Some("set"), &[ReadOnly]),
        ("builtins.dict.copy", Some("dict"), &[ReadOnly]),
    ];

    #[test]
    fn layer1_load_builtin_contains_every_required_entry() {
        let kb = EffectiveSoundnessKb::load_builtin(PythonVersion::PY315).unwrap();
        for &(symbol, ret, effects) in LAYER1_REQUIRED {
            let expected = SoundnessEntry {
                symbol: symbol.into(),
                return_exact_type: ret.map(str::to_owned),
                param_effects: effects.to_vec(),
                verified_max_python: PythonVersion::PY315,
            };
            assert_eq!(kb.lookup(symbol), Some(&expected), "{symbol}");
        }
        assert_eq!(kb.entries.len(), LAYER1_REQUIRED.len());
        assert_eq!(kb.lookup("builtins.print"), None);
        assert_eq!(kb.digest.len(), 64);
    }

    #[test]
    fn layer1_load_builtin_projects_by_target_python() {
        let py312 = EffectiveSoundnessKb::load_builtin(PythonVersion::PY312).unwrap();
        let py315 = EffectiveSoundnessKb::load_builtin(PythonVersion::PY315).unwrap();
        assert_eq!(py312.entries, py315.entries);
        // Nothing is verified past 3.15: a newer target downgrades every entry to Unknown.
        let py316 = EffectiveSoundnessKb::load_builtin(PY316).unwrap();
        assert!(py316.entries.is_empty());
        assert_eq!(py316.lookup("builtins.iter"), None);
        assert_ne!(py316.digest, py315.digest);
    }

    #[test]
    fn layer1_rejects_advisory_fields() {
        for field in [
            "effects = [\"blocking_net\"]",
            "async_safe = true",
            "offloads_blocking_arg = 0",
            "excluded = true",
            "copy_sanitizer = true",
            "opaque_to_layer3 = true",
            "sync_lock_or_tx = true",
        ] {
            let text = format!(
                "[[entries]]\nsymbol = \"builtins.len\"\nparam_effects = [\"read_only\"]\n\
                 verified_max_python = {{ major = 3, minor = 15 }}\n{field}\n"
            );
            let err = parse_soundness_file("test.toml", &text).unwrap_err();
            assert!(
                matches!(
                    err,
                    KbError::Toml {
                        file: "test.toml",
                        ..
                    }
                ),
                "{field}"
            );
            assert!(err.to_string().contains("unknown field"), "{field}: {err}");
        }
        let err =
            parse_soundness_file("test.toml", "opaque_packages = [\"builtins\"]\n").unwrap_err();
        assert!(err.to_string().contains("unknown field"), "{err}");
    }

    #[test]
    fn layer1_rejects_unknown_param_effect() {
        let text = "[[entries]]\nsymbol = \"builtins.len\"\nparam_effects = [\"blocking_net\"]\n\
                    verified_max_python = { major = 3, minor = 15 }\n";
        assert!(parse_soundness_file("test.toml", text).is_err());
    }

    fn entry(effects: &[ExecEffectKind]) -> EcosystemEntry {
        EcosystemEntry {
            effects: effects.to_vec(),
            opaque_to_layer3: true,
            ..EcosystemEntry::default()
        }
    }

    /// `e` typing its result as an instance of `class` (factories).
    fn returning(class: &str, e: EcosystemEntry) -> EcosystemEntry {
        EcosystemEntry {
            return_type: Some(class.into()),
            ..e
        }
    }

    /// `e` with tasks kept to one at a time in it (`EFF110`).
    fn one_at_a_time(kind: OneAtATime, e: EcosystemEntry) -> EcosystemEntry {
        EcosystemEntry {
            one_at_a_time: Some(kind),
            ..e
        }
    }

    /// `methods` of each of `classes`.
    fn with_prefix_all(classes: &[&str], methods: &[&str]) -> Vec<String> {
        classes
            .iter()
            .flat_map(|c| with_prefix(c, methods))
            .collect()
    }

    /// The methods tasks may call on one object one at a time (`EFF110`), and the factories
    /// typing those objects.
    fn one_at_a_time_apis() -> Vec<(Vec<String>, EcosystemEntry)> {
        let always = || one_at_a_time(OneAtATime::Always, async_safe(entry(&[])));
        let asyncio_websockets = [
            "websockets.ClientConnection",
            "websockets.ServerConnection",
            "websockets.asyncio.client.ClientConnection",
            "websockets.asyncio.server.ServerConnection",
        ];
        let legacy_websockets = [
            "websockets.WebSocketClientProtocol",
            "websockets.WebSocketServerProtocol",
            "websockets.legacy.protocol.WebSocketCommonProtocol",
        ];
        vec![
            (
                [
                    with_prefix(
                        "asyncio.StreamReader",
                        &["read", "readline", "readexactly", "readuntil", "__anext__"],
                    ),
                    with_prefix_all(ASYNCPG_CONNECTIONS, ASYNCPG_BULK),
                    with_prefix_all(ASYNCPG_CONNECTIONS, &["prepare"]),
                    with_prefix_all(
                        &asyncio_websockets,
                        &["recv", "recv_streaming", "__anext__"],
                    ),
                    with_prefix_all(&legacy_websockets, &["recv", "__anext__"]),
                    with_prefix_all(
                        &[
                            "aiohttp.ClientWebSocketResponse",
                            "aiohttp.web.WebSocketResponse",
                        ],
                        &[
                            "receive",
                            "receive_str",
                            "receive_bytes",
                            "receive_json",
                            "__anext__",
                        ],
                    ),
                ]
                .concat(),
                always(),
            ),
            (
                with_prefix_all(ASYNCPG_CONNECTIONS, ASYNCPG_QUERIES),
                one_at_a_time(OneAtATime::Always, async_safe(entry(&[DbQuery]))),
            ),
            (
                s(&["asyncpg.connect"]),
                async_safe(returning(
                    "asyncpg.Connection",
                    entry(&[UnpooledClientAlloc]),
                )),
            ),
            (
                s(&["anyio.create_task_group"]),
                EcosystemEntry {
                    task_scope: true,
                    ..async_safe(returning("anyio.abc.TaskGroup", entry(&[])))
                },
            ),
            (
                s(&["anyio.abc.TaskGroup.start_soon"]),
                async_safe(entry(&[])),
            ),
            (
                s(&["websockets.connect", "websockets.asyncio.client.connect"]),
                async_safe(returning(
                    "websockets.asyncio.client.ClientConnection",
                    entry(&[]),
                )),
            ),
            (
                s(&["aiohttp.ClientSession.ws_connect"]),
                async_safe(returning("aiohttp.ClientWebSocketResponse", entry(&[]))),
            ),
        ]
    }

    fn async_safe(e: EcosystemEntry) -> EcosystemEntry {
        EcosystemEntry {
            async_safe: true,
            ..e
        }
    }

    fn with_prefix(prefix: &str, names: &[&str]) -> Vec<String> {
        names.iter().map(|n| format!("{prefix}.{n}")).collect()
    }

    fn s(names: &[&str]) -> Vec<String> {
        names.iter().map(|n| (*n).to_owned()).collect()
    }

    const BLOCKING: &[ExecEffectKind] = ExecEffectKind::BLOCKING;

    const VERBS8: &[&str] = &[
        "get", "post", "put", "delete", "patch", "head", "options", "request",
    ];
    /// Request methods of `httpx.Client` / `httpx.AsyncClient`.
    const HTTPX_CLIENT_VERBS: &[&str] = &[
        "get", "post", "put", "delete", "patch", "head", "options", "request", "send", "stream",
    ];
    const HTTPX_LOCAL_CLASSES: &[&str] = &[
        "httpx.WSGITransport",
        "httpx.ASGITransport",
        "httpx.MockTransport",
    ];
    const HTTPX_LOCAL_TRANSPORT: &str = "httpx.Client(local transport)";
    const HTTPX_OTHER_TRANSPORT: &str = "httpx.Client(other transport)";
    const SQLITE3_EXECUTES: &[&str] = &["execute", "executemany", "executescript"];
    /// DB-API cursor methods that send a statement.
    const DBAPI_EXECUTES: &[&str] = &["execute", "executemany", "callproc"];
    const COMMIT_ROLLBACK: &[&str] = &["commit", "rollback"];
    const SA_CONNECTION_QUERIES: &[&str] = &["execute", "exec_driver_sql", "scalar", "scalars"];
    const SA_SESSION_QUERIES: &[&str] = &[
        "execute", "scalars", "scalar", "get", "get_one", "refresh", "commit", "flush",
    ];
    /// `sqlalchemy.orm.Query` methods that run the query (iterating it included).
    const SA_QUERY_RUNS: &[&str] = &[
        "all",
        "first",
        "one",
        "one_or_none",
        "scalar",
        "count",
        "get",
        "update",
        "delete",
        "__iter__",
    ];
    /// `sqlalchemy.orm.Query` methods that only build another `Query`.
    const SA_QUERY_BUILDERS: &[&str] = &[
        "filter",
        "filter_by",
        "where",
        "join",
        "outerjoin",
        "order_by",
        "group_by",
        "having",
        "limit",
        "offset",
        "slice",
        "distinct",
        "options",
        "with_entities",
        "add_columns",
        "select_from",
        "execution_options",
        "populate_existing",
        "with_for_update",
        "params",
        "yield_per",
        "union",
        "union_all",
        "correlate",
        "enable_eagerloads",
        "from_statement",
        "with_parent",
    ];
    const SA_ASYNC_SESSION_QUERIES: &[&str] = &[
        "execute",
        "scalars",
        "scalar",
        "get",
        "get_one",
        "refresh",
        "commit",
        "flush",
        "stream",
        "stream_scalars",
    ];
    const SQLMODEL_SESSION_QUERIES: &[&str] = &[
        "exec", "execute", "scalars", "scalar", "get", "get_one", "refresh", "commit", "flush",
    ];
    /// The async session classes (`EFF110`: one operation at a time while unbound).
    const ASYNC_SESSIONS: &[&str] = &[
        "sqlalchemy.ext.asyncio.AsyncSession",
        "sqlmodel.ext.asyncio.session.AsyncSession",
    ];
    const DJANGO_QUERYSET: &str = "django.db.models.query.QuerySet";
    /// Django `QuerySet` methods that run the query (their `a*` variants are coroutines).
    const QUERYSET_RUNS: &[&str] = &[
        "get",
        "first",
        "last",
        "exists",
        "count",
        "create",
        "update",
        "delete",
        "get_or_create",
        "update_or_create",
        "aggregate",
    ];
    /// The names each Django `QuerySet` method looks up on the queryset besides
    /// [`QUERYSET_READS`] (`EcosystemEntry::delegates_to`); an `a*` method looks up its
    /// synchronous method and what that looks up.
    const QUERYSET_DELEGATES: &[(&str, &[&str])] = &[
        (
            "aggregate",
            &[
                "_iterable_class",
                "_query",
                "_validate_values_are_expressions",
                "db",
                "query",
            ],
        ),
        (
            "all",
            &[
                "__init__",
                "_chain",
                "_clone",
                "_cloning_enabled",
                "_defer_next_filter",
                "_deferred_filter",
                "_fetch_mode",
                "_fields",
                "_iterable_class",
                "_known_related_objects",
                "_prefetch_done",
                "_prefetch_related_lookups",
                "_query",
                "_result_cache",
                "_sticky_filter",
                "query",
            ],
        ),
        (
            "bulk_create",
            &[
                "_batched_insert",
                "_check_bulk_create_options",
                "_handle_order_with_respect_to",
                "_insert",
                "_prepare_for_bulk_create",
                "db",
            ],
        ),
        (
            "count",
            &["_iterable_class", "_query", "_result_cache", "db", "query"],
        ),
        ("create", &["_fetch_mode", "db"]),
        (
            "delete",
            &[
                "__bool__",
                "__getitem__",
                "__init__",
                "__iter__",
                "_chain",
                "_clone",
                "_cloning_enabled",
                "_defer_next_filter",
                "_deferred_filter",
                "_fetch_all",
                "_fetch_mode",
                "_fields",
                "_iterable_class",
                "_known_related_objects",
                "_not_support_combined_queries",
                "_prefetch_done",
                "_prefetch_related_lookups",
                "_prefetch_related_objects",
                "_query",
                "_raw_delete",
                "_result_cache",
                "_sticky_filter",
                "db",
                "only",
                "query",
            ],
        ),
        (
            "exclude",
            &[
                "__init__",
                "_chain",
                "_clone",
                "_cloning_enabled",
                "_defer_next_filter",
                "_deferred_filter",
                "_fetch_mode",
                "_fields",
                "_filter_or_exclude",
                "_filter_or_exclude_inplace",
                "_iterable_class",
                "_known_related_objects",
                "_not_support_combined_queries",
                "_prefetch_done",
                "_prefetch_related_lookups",
                "_query",
                "_result_cache",
                "_sticky_filter",
                "query",
            ],
        ),
        (
            "exists",
            &["_iterable_class", "_query", "_result_cache", "db", "query"],
        ),
        (
            "filter",
            &[
                "__init__",
                "_chain",
                "_clone",
                "_cloning_enabled",
                "_defer_next_filter",
                "_deferred_filter",
                "_fetch_mode",
                "_fields",
                "_filter_or_exclude",
                "_filter_or_exclude_inplace",
                "_iterable_class",
                "_known_related_objects",
                "_not_support_combined_queries",
                "_prefetch_done",
                "_prefetch_related_lookups",
                "_query",
                "_result_cache",
                "_sticky_filter",
                "query",
            ],
        ),
        (
            "first",
            &[
                "__getitem__",
                "__init__",
                "__iter__",
                "_chain",
                "_check_ordering_first_last_queryset_aggregation",
                "_clone",
                "_cloning_enabled",
                "_defer_next_filter",
                "_deferred_filter",
                "_fetch_all",
                "_fetch_mode",
                "_fields",
                "_iterable_class",
                "_known_related_objects",
                "_prefetch_done",
                "_prefetch_related_lookups",
                "_prefetch_related_objects",
                "_query",
                "_result_cache",
                "_sticky_filter",
                "db",
                "order_by",
                "ordered",
                "query",
            ],
        ),
        (
            "get",
            &[
                "__init__",
                "__len__",
                "_chain",
                "_clone",
                "_cloning_enabled",
                "_defer_next_filter",
                "_deferred_filter",
                "_fetch_all",
                "_fetch_mode",
                "_fields",
                "_filter_or_exclude",
                "_filter_or_exclude_inplace",
                "_iterable_class",
                "_known_related_objects",
                "_not_support_combined_queries",
                "_prefetch_done",
                "_prefetch_related_lookups",
                "_prefetch_related_objects",
                "_query",
                "_result_cache",
                "_sticky_filter",
                "db",
                "filter",
                "order_by",
                "query",
            ],
        ),
        (
            "get_or_create",
            &[
                "__init__",
                "__len__",
                "_chain",
                "_clone",
                "_cloning_enabled",
                "_defer_next_filter",
                "_deferred_filter",
                "_extract_model_params",
                "_fetch_all",
                "_fetch_mode",
                "_fields",
                "_filter_or_exclude",
                "_filter_or_exclude_inplace",
                "_iterable_class",
                "_known_related_objects",
                "_not_support_combined_queries",
                "_prefetch_done",
                "_prefetch_related_lookups",
                "_prefetch_related_objects",
                "_query",
                "_result_cache",
                "_sticky_filter",
                "create",
                "db",
                "filter",
                "get",
                "order_by",
                "query",
            ],
        ),
        (
            "in_bulk",
            &[
                "__init__",
                "__iter__",
                "_annotate",
                "_chain",
                "_clone",
                "_cloning_enabled",
                "_defer_next_filter",
                "_deferred_filter",
                "_fetch_all",
                "_fetch_mode",
                "_fields",
                "_filter_or_exclude",
                "_filter_or_exclude_inplace",
                "_iterable_class",
                "_known_related_objects",
                "_not_support_combined_queries",
                "_prefetch_done",
                "_prefetch_related_lookups",
                "_prefetch_related_objects",
                "_query",
                "_result_cache",
                "_sticky_filter",
                "_validate_values_are_expressions",
                "_values",
                "annotate",
                "db",
                "filter",
                "order_by",
                "query",
                "values",
                "values_list",
            ],
        ),
        (
            "last",
            &[
                "__getitem__",
                "__init__",
                "__iter__",
                "_chain",
                "_check_ordering_first_last_queryset_aggregation",
                "_clone",
                "_cloning_enabled",
                "_defer_next_filter",
                "_deferred_filter",
                "_fetch_all",
                "_fetch_mode",
                "_fields",
                "_iterable_class",
                "_known_related_objects",
                "_prefetch_done",
                "_prefetch_related_lookups",
                "_prefetch_related_objects",
                "_query",
                "_result_cache",
                "_sticky_filter",
                "db",
                "order_by",
                "ordered",
                "query",
                "reverse",
            ],
        ),
        (
            "order_by",
            &[
                "__init__",
                "_chain",
                "_clone",
                "_cloning_enabled",
                "_defer_next_filter",
                "_deferred_filter",
                "_fetch_mode",
                "_fields",
                "_iterable_class",
                "_known_related_objects",
                "_prefetch_done",
                "_prefetch_related_lookups",
                "_query",
                "_result_cache",
                "_sticky_filter",
                "query",
            ],
        ),
        (
            "update",
            &[
                "_iterable_class",
                "_not_support_combined_queries",
                "_query",
                "_result_cache",
                "db",
                "query",
            ],
        ),
        (
            "update_or_create",
            &[
                "__init__",
                "__len__",
                "_chain",
                "_clone",
                "_cloning_enabled",
                "_defer_next_filter",
                "_deferred_filter",
                "_extract_model_params",
                "_fetch_all",
                "_fetch_mode",
                "_fields",
                "_filter_or_exclude",
                "_filter_or_exclude_inplace",
                "_iterable_class",
                "_known_related_objects",
                "_not_support_combined_queries",
                "_prefetch_done",
                "_prefetch_related_lookups",
                "_prefetch_related_objects",
                "_query",
                "_result_cache",
                "_sticky_filter",
                "create",
                "db",
                "filter",
                "get",
                "get_or_create",
                "order_by",
                "query",
                "select_for_update",
            ],
        ),
    ];
    /// What `send` of `httpx.Client` looks up on the client, through the methods it runs to the
    /// transport of the request's URL (httpx 0.28, `_client.py`): the methods and the transports
    /// a subclass may bind.
    const HTTPX_SEND_READS: &[&str] = &[
        "_build_auth",
        "_build_redirect_request",
        "_build_request_auth",
        "_mounts",
        "_redirect_headers",
        "_redirect_method",
        "_redirect_stream",
        "_redirect_url",
        "_send_handling_auth",
        "_send_handling_redirects",
        "_send_single_request",
        "_set_timeout",
        "_transport",
        "_transport_for_url",
    ];
    /// What `request` and `stream` of `httpx.Client` look up besides `send`'s.
    const HTTPX_REQUEST_READS: &[&str] = &[
        "_merge_cookies",
        "_merge_headers",
        "_merge_queryparams",
        "_merge_url",
        "build_request",
        "send",
    ];
    /// What the constructor of `httpx.Client` looks up to make the transports it keeps.
    const HTTPX_INIT_READS: [&str; 2] = ["_init_proxy_transport", "_init_transport"];
    /// What `send` of `requests.Session` looks up on the session, through the redirects it
    /// follows, to the adapter of the URL (requests 2.34, `sessions.py`).
    const REQUESTS_SEND_READS: &[&str] = &[
        "adapters",
        "get_adapter",
        "get_redirect_target",
        "rebuild_auth",
        "rebuild_method",
        "rebuild_proxies",
        "resolve_redirects",
        "should_strip_auth",
    ];
    /// What `request` of `requests.Session` looks up besides `send`'s.
    const REQUESTS_REQUEST_READS: &[&str] =
        &["merge_environment_settings", "prepare_request", "send"];
    /// The `delegates_to` of the catalog row of `httpx.Client`, or of a request method of it or
    /// `requests.Session`: `send` reads its own names, `request` (and `stream`) those and its
    /// own, and a verb (`get`) calls `request`.
    fn client_delegates(symbol: &str) -> Option<Vec<String>> {
        if symbol == "httpx.Client" {
            return Some(HTTPX_INIT_READS.map(str::to_owned).to_vec());
        }
        let (class, method) = symbol.rsplit_once('.')?;
        let (send, request): (&[&str], &[&str]) = match class {
            "httpx.Client" => (HTTPX_SEND_READS, HTTPX_REQUEST_READS),
            "requests.Session" => (REQUESTS_SEND_READS, REQUESTS_REQUEST_READS),
            _ => return None,
        };
        let reads: &[&[&str]] = match method {
            "send" => &[send],
            "request" | "stream" => &[send, request],
            m if VERBS8.contains(&m) => &[send, request, &["request"]],
            _ => return None,
        };
        let mut out: Vec<String> = reads.concat().into_iter().map(str::to_owned).collect();
        out.sort();
        Some(out)
    }
    /// What every Django `QuerySet` method reads of the queryset.
    const QUERYSET_READS: &[&str] = &["_db", "_for_write", "_hints", "model"];
    /// The `delegates_to` of the catalog row of `symbol` ([`QUERYSET_DELEGATES`]).
    fn queryset_delegates(symbol: &str) -> Option<Vec<String>> {
        let method = symbol.strip_prefix(&format!("{DJANGO_QUERYSET}."))?;
        let find = |m: &str| QUERYSET_DELEGATES.iter().find(|(name, _)| *name == m);
        let (sync, names) = match find(method) {
            Some((_, names)) => (None, names),
            None => {
                let sync = method.strip_prefix('a')?;
                (Some(sync), &find(sync)?.1)
            }
        };
        let mut out: Vec<String> = names
            .iter()
            .copied()
            .chain(sync)
            .map(str::to_owned)
            .collect();
        out.sort();
        Some(out)
    }
    /// The rows saving a new instance of the queryset's model (`EcosystemEntry::effect_through`).
    const SAVES_THROUGH_MODEL: &[&str] = &[
        "django.db.models.query.QuerySet.create",
        "django.db.models.query.QuerySet.acreate",
        "django.db.models.Manager.create",
        "django.db.models.Manager.acreate",
    ];
    /// Django `QuerySet` and pymongo `Collection` bulk APIs: many rows in one statement.
    const QUERYSET_BULK: &[&str] = &["bulk_create", "in_bulk"];
    const DJANGO_MANAGER: &str = "django.db.models.Manager";
    /// What a Django manager copies of [`QUERYSET_RUNS`]: all but the `queryset_only` `delete`.
    fn manager_runs() -> Vec<&'static str> {
        (QUERYSET_RUNS.iter().copied())
            .filter(|m| *m != "delete")
            .collect()
    }
    const MONGO_BULK: &[&str] = &["insert_many", "bulk_write"];
    const REDIS_COMMANDS: &[&str] = &[
        "get",
        "set",
        "setex",
        "mget",
        "mset",
        "delete",
        "exists",
        "expire",
        "ttl",
        "incr",
        "decr",
        "hget",
        "hset",
        "hmget",
        "hgetall",
        "hdel",
        "lpush",
        "rpush",
        "lpop",
        "rpop",
        "lrange",
        "sadd",
        "srem",
        "smembers",
        "zadd",
        "zrange",
        "publish",
        "keys",
        "eval",
        "incrby",
        "incrbyfloat",
        "decrby",
        "getset",
        "getdel",
        "setnx",
        "expireat",
        "pexpire",
        "persist",
        "pttl",
        "unlink",
        "rename",
        "hincrby",
        "hexists",
        "hkeys",
        "hvals",
        "hlen",
        "hsetnx",
        "llen",
        "lindex",
        "lrem",
        "lset",
        "ltrim",
        "blpop",
        "brpop",
        "sismember",
        "smismember",
        "scard",
        "spop",
        "srandmember",
        "zrem",
        "zscore",
        "zincrby",
        "zcard",
        "zcount",
        "zrank",
        "zrangebyscore",
        "zrevrange",
        "zrevrangebyscore",
        "zremrangebyscore",
        "xadd",
        "xread",
        "xreadgroup",
        "xrange",
        "xrevrange",
        "xlen",
        "xack",
        "xdel",
        "xtrim",
        "evalsha",
    ];
    /// asyncpg methods that send one statement, and those that send many rows at once.
    const ASYNCPG_QUERIES: &[&str] = &["execute", "fetch", "fetchrow", "fetchval"];
    const ASYNCPG_BULK: &[&str] = &[
        "executemany",
        "fetchmany",
        "copy_from_table",
        "copy_from_query",
        "copy_to_table",
        "copy_records_to_table",
    ];
    /// The spellings of asyncpg's connection and pool classes (re-exported at the top level).
    const ASYNCPG_CONNECTIONS: &[&str] = &["asyncpg.Connection", "asyncpg.connection.Connection"];
    const ASYNCPG_POOLS: &[&str] = &["asyncpg.Pool", "asyncpg.pool.Pool"];
    const MOTOR: &str = "motor.motor_asyncio";
    const MONGO_COLLECTION_OPS: &[&str] = &[
        "find_one",
        "insert_one",
        "update_one",
        "update_many",
        "replace_one",
        "delete_one",
        "delete_many",
        "count_documents",
        "estimated_document_count",
        "distinct",
        "aggregate",
        "find_one_and_update",
        "find_one_and_replace",
        "find_one_and_delete",
    ];
    /// `boto3.client` operations that are network calls only.
    const BOTO3_CLIENT_CALLS: &[&str] = &[
        "get_object",
        "put_object",
        "delete_object",
        "delete_objects",
        "head_object",
        "copy_object",
        "list_objects",
        "list_objects_v2",
        "list_buckets",
        "upload_file",
        "download_file",
        "upload_fileobj",
        "download_fileobj",
        "create_multipart_upload",
        "upload_part",
        "complete_multipart_upload",
        "batch_get_item",
        "batch_write_item",
        "transact_get_items",
        "transact_write_items",
        "send_message",
        "send_message_batch",
        "receive_message",
        "delete_message",
        "delete_message_batch",
        "publish",
        "invoke",
        "assume_role",
        "get_caller_identity",
        "get_secret_value",
        "get_parameter",
        "get_parameters",
        "get_parameters_by_path",
        "encrypt",
        "decrypt",
        "put_record",
        "put_records",
        "put_record_batch",
        "put_events",
        "send_email",
        // DynamoDB reads that page through results in loops by design.
        "query",
        "scan",
    ];
    /// DynamoDB item reads and writes (client operations and `Table` actions).
    const DYNAMODB_ITEM_CALLS: &[&str] = &["get_item", "put_item", "update_item", "delete_item"];
    /// pandas readers of a URL or a buffer, with the name of their source parameter.
    const PANDAS_URL_READERS: &[(&str, &str)] = &[
        ("read_csv", "filepath_or_buffer"),
        ("read_table", "filepath_or_buffer"),
        ("read_fwf", "filepath_or_buffer"),
        ("read_excel", "io"),
        ("read_json", "path_or_buf"),
        ("read_parquet", "path"),
        ("read_feather", "path"),
        ("read_orc", "path"),
        ("read_pickle", "filepath_or_buffer"),
        ("read_xml", "path_or_buffer"),
        ("read_stata", "filepath_or_buffer"),
    ];
    const PANDAS_URL_SCHEMES: &[&str] = &[
        "http://", "https://", "ftp://", "s3://", "gs://", "gcs://", "az://", "abfs://",
        "abfss://", "hdfs://", "sftp://",
    ];

    /// The source of a reader is a URL to download (`effects`) or a buffer to parse.
    /// The classes of a value that is a path, not a file object.
    const PATH_CLASSES: &[&str] = &[
        "builtins.str",
        "pathlib.Path",
        "pathlib.PosixPath",
        "pathlib.WindowsPath",
    ];

    /// The cases of an argument that is a path or a file object where heki establishes a path
    /// (a `names_file` value, a string, or a path object): only these touch the file system on
    /// every call, any other file object may be a buffer in memory.
    fn path_cases(arg: u8, param: &str, return_type: Option<&str>) -> [ArgCase; 2] {
        let opens = |case: ArgCase| ArgCase {
            arg: Some(arg),
            param: Some(param.into()),
            emits: Some(Emits::Always),
            return_type: return_type.map(Into::into),
            ..case
        };
        [
            opens(ArgCase {
                names_file: true,
                ..ArgCase::default()
            }),
            opens(ArgCase {
                instance_of: s(PATH_CLASSES),
                ..ArgCase::default()
            }),
        ]
    }

    /// [`path_cases`] of a source a string may also name as a URL: a file name or a path object
    /// establishes a local path, any other string does not.
    fn local_path_cases(arg: u8, param: &str) -> [ArgCase; 2] {
        path_cases(arg, param, None).map(|case| ArgCase {
            instance_of: (case.instance_of.into_iter())
                .filter(|class| class != "builtins.str")
                .collect(),
            ..case
        })
    }

    fn source_case(param: &str, url: bool) -> ArgCase {
        ArgCase {
            arg: Some(0),
            param: Some(param.into()),
            prefix: if url {
                s(PANDAS_URL_SCHEMES)
            } else {
                Vec::new()
            },
            instance_of: if url {
                Vec::new()
            } else {
                s(&["io.StringIO", "io.BytesIO"])
            },
            effects: Some(if url { vec![BlockingNet] } else { Vec::new() }),
            ..ArgCase::default()
        }
    }

    /// `cursor(name)` with a name returns a server-side cursor of `class`.
    fn named_cursor(class: &str) -> ArgCase {
        ArgCase {
            arg: Some(0),
            param: Some("name".into()),
            nonempty: true,
            return_type: Some(class.into()),
            ..ArgCase::default()
        }
    }

    /// An LLM SDK client built over an `httpx` client made elsewhere shares that client's pool.
    fn shared_http_client() -> ArgCase {
        ArgCase {
            param: Some("http_client".into()),
            instance_of: s(&[
                "httpx.Client",
                HTTPX_LOCAL_TRANSPORT,
                HTTPX_OTHER_TRANSPORT,
                "httpx.AsyncClient",
            ]),
            effects: Some(vec![]),
            ..ArgCase::default()
        }
    }

    fn with_cases(cases: Vec<ArgCase>, e: EcosystemEntry) -> EcosystemEntry {
        EcosystemEntry { cases, ..e }
    }

    /// The `str` path classes a function of `os.path` makes a `str` of.
    const STR_PATHS: &[&str] = &[
        "builtins.str",
        "pathlib.Path",
        "pathlib.PurePath",
        "pathlib.PosixPath",
        "pathlib.WindowsPath",
        "pathlib.PurePosixPath",
        "pathlib.PureWindowsPath",
    ];

    /// The cases of a call returning a path of the kind of the one it is passed: `str` for one
    /// of `strs`, `bytes` for `bytes`.
    fn path_kind(arg: Option<u8>, param: Option<&str>, strs: &[&str]) -> Vec<ArgCase> {
        [
            (strs, "builtins.str"),
            (&["builtins.bytes"][..], "builtins.bytes"),
        ]
        .into_iter()
        .map(|(given, class)| ArgCase {
            arg,
            param: param.map(Into::into),
            instance_of: s(given),
            return_type: Some(class.into()),
            ..ArgCase::default()
        })
        .collect()
    }

    /// Every Layer 2 entry, as `(symbols, expected
    /// entry without symbol)`.
    /// The calls opening a file as `io.open` does, and the members of the classes of the file
    /// objects they return.
    fn file_objects() -> Vec<(Vec<String>, EcosystemEntry)> {
        let opening = |file: Option<u8>, mode: u8| EcosystemEntry {
            file_object: Some(Box::new(FileArgs {
                file: ArgSlot {
                    arg: file,
                    param: file.map(|_| "file".into()),
                },
                mode: ArgSlot {
                    arg: Some(mode),
                    param: Some("mode".into()),
                },
                buffering: ArgSlot {
                    arg: Some(mode + 1),
                    param: Some("buffering".into()),
                },
            })),
            ..entry(&[BlockingFs])
        };
        let mut out = vec![
            (s(&["builtins.open", "io.open"]), opening(Some(0), 1)),
            (s(&["pathlib.Path.open"]), opening(None, 0)),
        ];
        for class in FILE_CLASSES.iter().copied().chain([ANY_FILE_CLASS]) {
            let reads = class != "io.BufferedWriter";
            let writes = class != "io.BufferedReader";
            let flushes = !matches!(class, "io.BufferedReader" | "io.FileIO");
            let tell_flushes = matches!(class, "io.TextIOWrapper" | ANY_FILE_CLASS);
            let line = match class {
                "io.TextIOWrapper" => Some("builtins.str"),
                "io.BufferedWriter" | ANY_FILE_CLASS => None,
                _ => Some("builtins.bytes"),
            };
            let int = Some("builtins.int");
            let bool = Some("builtins.bool");
            let members = [
                ("read", reads, line.filter(|_| class != "io.FileIO")),
                ("readline", reads, line),
                ("readlines", reads, reads.then_some("builtins.list")),
                (
                    "write",
                    writes,
                    int.filter(|_| writes && !matches!(class, "io.FileIO" | ANY_FILE_CLASS)),
                ),
                ("writelines", writes, None),
                ("seek", true, int),
                ("tell", tell_flushes, int),
                ("truncate", writes, int.filter(|_| writes)),
                ("flush", flushes, None),
                ("close", true, None),
                ("fileno", false, int),
                ("readable", false, bool),
                ("writable", false, bool),
                ("seekable", false, bool),
                ("isatty", false, bool),
                ("__iter__", reads, Some(SELF_RETURN_TYPE)),
                ("__next__", reads, line),
                ("__enter__", false, Some(SELF_RETURN_TYPE)),
                ("__exit__", true, None),
            ];
            for (member, waits, returns) in members {
                let effects: &[ExecEffectKind] = if waits { &[BlockingFs] } else { &[] };
                let e = EcosystemEntry {
                    return_type: returns.map(Into::into),
                    ..entry(effects)
                };
                out.push((vec![format!("{class}.{member}")], e));
            }
        }
        out
    }

    fn layer2_required() -> Vec<(Vec<String>, EcosystemEntry)> {
        [
            one_at_a_time_apis(),
            standard_library(),
            file_objects(),
            http_clients(),
            boto3_clients(),
            sync_databases(),
            async_databases(),
            data_libraries(),
            locks_and_transactions(),
            context_tokens(),
            data_loaders(),
            pandas_url_readers(),
            synchronous_waits(),
            lazy_iterators(),
            environment_reads(),
            nondeterministic_calls(),
            process_state_writes(),
            ordered_outputs(),
            output_writes(),
            unawaited_calls(),
            pydantic_models(),
            container_abcs(),
            llm_requests(),
            file_process_and_network_rows(),
            cancellation_rows(),
            generator_wrappers(),
            library_context_managers(),
            sync_clients_recall(),
            argument_and_api_leaves(),
            path_holders(),
        ]
        .into_iter()
        .flatten()
        .collect()
    }

    /// The AnyIO and Trio awaits that check for cancellation (`checkpoint`), and the cancel
    /// scopes that shield from it (`EFF118`). An entry of a class with `fast_acquire=True` is a
    /// method of the library class (`api`) that takes no checkpoint while uncontended.
    fn cancellation_rows() -> Vec<(Vec<String>, EcosystemEntry)> {
        let checkpoint = || async_safe(entry(&[Checkpoint]));
        let fast_acquire = |class: &str| ArgCase {
            param: Some("fast_acquire".into()),
            equals: Some(ArgLiteral::Bool(true)),
            return_type: Some(format!("{class}(fast_acquire=True)")),
            ..ArgCase::default()
        };
        let scope = |arg: Option<u8>| EcosystemEntry {
            cancel_scope: Some(ArgSlot {
                arg,
                param: Some("shield".into()),
            }),
            task_scope: true,
            ..entry(&[])
        };
        let task_scope = || EcosystemEntry {
            task_scope: true,
            ..entry(&[])
        };
        vec![
            (
                s(&[
                    "asyncio.TaskGroup",
                    "asyncio.taskgroups.TaskGroup",
                    "asyncio.timeout",
                    "asyncio.timeout_at",
                    "asyncio.timeouts.timeout",
                    "asyncio.timeouts.timeout_at",
                    "anyio._core._tasks.create_task_group",
                    "trio.open_nursery",
                    "trio._core.open_nursery",
                    "trio._core._run.open_nursery",
                    "async_timeout.timeout",
                    "async_timeout.timeout_at",
                ]),
                task_scope(),
            ),
            (s(ANYIO_CHECKPOINTS), checkpoint()),
            (s(TRIO_CHECKPOINTS), checkpoint()),
            // Awaiting it gives the process it started.
            (
                s(&["anyio.open_process"]),
                EcosystemEntry {
                    return_type: Some("anyio.abc.Process".into()),
                    ..checkpoint()
                },
            ),
            (
                s(&["anyio.Lock"]),
                EcosystemEntry {
                    cases: vec![fast_acquire("anyio.Lock")],
                    ..entry(&[])
                },
            ),
            (
                s(&["anyio.Semaphore"]),
                EcosystemEntry {
                    cases: vec![fast_acquire("anyio.Semaphore")],
                    ..entry(&[])
                },
            ),
            (
                [FAST_ACQUIRE_LOCK, FAST_ACQUIRE_SEMAPHORE]
                    .iter()
                    .flat_map(|class| with_prefix(class, &["acquire", "__aenter__"]))
                    .collect(),
                async_safe(entry(&[])),
            ),
            (
                s(&[
                    "anyio.CancelScope",
                    "anyio._core._tasks.CancelScope",
                    "trio.CancelScope",
                    "trio._core.CancelScope",
                    "trio._core._run.CancelScope",
                ]),
                scope(None),
            ),
            (
                with_prefix_all(
                    &["anyio", "anyio._core._tasks"],
                    &["move_on_after", "fail_after", "move_on_at", "fail_at"],
                ),
                scope(Some(1)),
            ),
            (
                with_prefix_all(
                    &["trio", "trio._timeouts"],
                    &["move_on_after", "fail_after", "move_on_at", "fail_at"],
                ),
                scope(None),
            ),
        ]
    }

    /// The library context managers that hold a cancel scope of the entering task across their
    /// `yield` (`EFF119`), each checked by `tests/sentinel/task_scope_rows.py`.
    fn library_context_managers() -> Vec<(Vec<String>, EcosystemEntry)> {
        vec![(
            s(&[
                "pydantic_ai.Agent.iter",
                "pydantic_ai.agent.Agent.iter",
                "pydantic_ai.Agent.run_stream",
                "pydantic_ai.agent.Agent.run_stream",
                "mcp.stdio_client",
                "mcp.client.stdio.stdio_client",
                "mcp.client.sse.sse_client",
                "mcp.client.streamable_http.streamablehttp_client",
                "mcp.client.streamable_http.streamable_http_client",
                "mcp.ClientSession",
                "mcp.client.session.ClientSession",
                "trio_websocket.open_websocket",
                "trio_websocket.open_websocket_url",
            ]),
            EcosystemEntry {
                task_scope: true,
                ..entry(&[])
            },
        )]
    }

    /// The calls that set a context variable for the code after them: until a `with` over their
    /// result exits, or until their token is reset.
    fn context_tokens() -> Vec<(Vec<String>, EcosystemEntry)> {
        let scoped = || EcosystemEntry {
            context_token: Some(ContextToken::Scoped),
            ..entry(&[])
        };
        let reset = |function: &str| EcosystemEntry {
            context_token: Some(ContextToken::Reset(TokenReset::Function(function.into()))),
            ..entry(&[])
        };
        vec![
            (
                s(&["opentelemetry.context.attach"]),
                reset("opentelemetry.context.detach"),
            ),
            (
                s(&[
                    "opentelemetry.trace.use_span",
                    "opentelemetry.trace.Tracer.start_as_current_span",
                    "opentelemetry.trace.ProxyTracer.start_as_current_span",
                    "opentelemetry.trace.NoOpTracer.start_as_current_span",
                    "opentelemetry.sdk.trace.Tracer.start_as_current_span",
                    "structlog.contextvars.bound_contextvars",
                    "sentry_sdk.new_scope",
                    "sentry_sdk.isolation_scope",
                    "sentry_sdk.api.new_scope",
                    "sentry_sdk.api.isolation_scope",
                    "sentry_sdk.scope.new_scope",
                    "sentry_sdk.scope.isolation_scope",
                    "sentry_sdk.scope.use_scope",
                    "sentry_sdk.scope.use_isolation_scope",
                    "logfire.span",
                    "logfire.Logfire.span",
                    "logfire._internal.main.Logfire.span",
                ]),
                scoped(),
            ),
            (
                s(&["structlog.contextvars.bind_contextvars"]),
                reset("structlog.contextvars.reset_contextvars"),
            ),
            (
                s(&["opentelemetry.trace.get_tracer"]),
                returning("opentelemetry.trace.Tracer", entry(&[])),
            ),
        ]
    }

    /// The loaders whose result is a JSON value: the JSON, YAML and TOML parsers.
    fn data_loaders() -> Vec<(Vec<String>, EcosystemEntry)> {
        vec![(
            s(&[
                "json.load",
                "json.loads",
                "tomllib.load",
                "tomllib.loads",
                "yaml.safe_load",
                "yaml.load",
                "yaml.full_load",
                "yaml.unsafe_load",
                "orjson.loads",
            ]),
            EcosystemEntry {
                data_value: Some(DataKind::Json),
                ..entry(&[])
            },
        )]
    }

    /// The calls that turn a generator function they are handed into a context manager.
    fn generator_wrappers() -> Vec<(Vec<String>, EcosystemEntry)> {
        let wraps = |arg: Option<u8>, param: &str| EcosystemEntry {
            wraps_generator: Some(ArgSlot {
                arg,
                param: Some(param.into()),
            }),
            ..entry(&[])
        };
        vec![
            (
                s(&[
                    "contextlib.contextmanager",
                    "contextlib.asynccontextmanager",
                ]),
                wraps(Some(0), "func"),
            ),
            (
                with_prefix_all(
                    &["fastapi", "fastapi.param_functions"],
                    &["Depends", "Security"],
                ),
                wraps(Some(0), "dependency"),
            ),
            (
                s(&[
                    "starlette.applications.Starlette",
                    "starlette.routing.Router",
                    "fastapi.FastAPI",
                    "fastapi.applications.FastAPI",
                    "fastapi.APIRouter",
                    "fastapi.routing.APIRouter",
                ]),
                wraps(None, "lifespan"),
            ),
        ]
    }

    /// The synchronous clients of an Xinference server and of supabase-py / postgrest: every
    /// listed call sends a request and waits; building a request waits for nothing.
    fn sync_clients_recall() -> Vec<(Vec<String>, EcosystemEntry)> {
        const XINFERENCE_CLIENTS: &[&str] = &[
            "xinference_client.RESTfulClient",
            "xinference_client.client.restful.restful_client.Client",
        ];
        const XINFERENCE_MODULE: &str = "xinference_client.client.restful.restful_client";
        const XINFERENCE_REQUESTS: &[&str] = &[
            "vllm_models",
            "login",
            "list_models",
            "launch_model",
            "get_autostart_config",
            "get_autostart_model_summary",
            "upsert_autostart_model",
            "remove_autostart_model",
            "reload_model",
            "get_model_runtime_info",
            "get_model_reload_status",
            "get_model_reload_config",
            "terminate_model",
            "add_model_replica",
            "terminate_model_replica",
            "get_launch_model_progress",
            "cancel_launch_model",
            "get_instance_info",
            "describe_model",
            "register_model",
            "unregister_model",
            "list_model_registrations",
            "list_cached_models",
            "list_deletable_models",
            "confirm_and_remove_model",
            "get_model_registration",
            "query_engine_by_model_name",
            "abort_request",
            "get_workers_info",
            "check_component_update",
            "relaunch_api",
            "get_api_relaunch",
            "list_api_relaunches",
            "relaunch_supervisor",
            "get_supervisor_relaunch",
            "list_supervisor_relaunches",
            "relaunch_worker",
            "get_worker_relaunch",
            "list_worker_relaunches",
            "get_supervisor_info",
            "get_progress",
            "abort_cluster",
        ];
        const XINFERENCE_HANDLES: &[(&str, &[&str])] = &[
            (
                "RESTfulEmbeddingModelHandle",
                &["create_embedding", "convert_ids_to_tokens"],
            ),
            ("RESTfulRerankModelHandle", &["rerank"]),
            (
                "RESTfulImageModelHandle",
                &[
                    "text_to_image",
                    "image_to_image",
                    "image_edit",
                    "inpainting",
                    "ocr",
                ],
            ),
            (
                "RESTfulVideoModelHandle",
                &["text_to_video", "image_to_video", "flf_to_video"],
            ),
            ("RESTfulWorldModelHandle", &["generate"]),
            ("RESTfulGenerateModelHandle", &["generate"]),
            ("RESTfulChatModelHandle", &["chat", "generate"]),
            (
                "RESTfulAudioModelHandle",
                &[
                    "create_embedding",
                    "transcriptions",
                    "translations",
                    "speech",
                ],
            ),
            ("RESTfulFlexibleModelHandle", &["infer"]),
        ];
        const SUPABASE_CLIENTS: &[&str] = &["supabase.Client", "supabase._sync.client.Client"];
        const POSTGREST_CLIENTS: &[&str] = &[
            "postgrest.SyncPostgrestClient",
            "postgrest._sync.client.SyncPostgrestClient",
        ];
        const POSTGREST_CLIENT: &str = "postgrest._sync.client.SyncPostgrestClient";
        const FILTERS: &[&str] = &[
            "filter",
            "eq",
            "neq",
            "gt",
            "gte",
            "lt",
            "lte",
            "is_",
            "like",
            "like_all_of",
            "like_any_of",
            "ilike_all_of",
            "ilike_any_of",
            "ilike",
            "or_",
            "fts",
            "plfts",
            "phfts",
            "wfts",
            "in_",
            "cs",
            "cd",
            "contains",
            "contained_by",
            "ov",
            "sl",
            "sr",
            "nxl",
            "nxr",
            "adj",
            "range_gt",
            "range_gte",
            "range_lt",
            "range_lte",
            "range_adjacent",
            "overlaps",
            "match",
            "max_affected",
        ];
        // The filter builder has no sorting or paging methods.
        const SELECT_MODIFIERS: &[&str] = &["order", "limit", "offset", "range", "strip_nulls"];
        let handle = format!("{XINFERENCE_MODULE}.RESTfulModelHandle");
        let builder = |name: &str| format!("postgrest._sync.request_builder.{name}");
        let (select, filter, query, single, maybe_single, rpc, table) = (
            builder("SyncSelectRequestBuilder"),
            builder("SyncFilterRequestBuilder"),
            builder("SyncQueryRequestBuilder"),
            builder("SyncSingleRequestBuilder"),
            builder("SyncMaybeSingleRequestBuilder"),
            builder("SyncRPCFilterRequestBuilder"),
            builder("SyncRequestBuilder"),
        );
        let waits = || entry(&[BlockingNet]);
        let mut handle_methods: Vec<&str> = Vec::new();
        for (_, methods) in XINFERENCE_HANDLES {
            for method in *methods {
                if !handle_methods.contains(method) {
                    handle_methods.push(method);
                }
            }
        }
        let mut rows = vec![
            (
                s(XINFERENCE_CLIENTS),
                entry(&[BlockingNet, UnpooledClientAlloc]),
            ),
            (
                with_prefix_all(XINFERENCE_CLIENTS, XINFERENCE_REQUESTS),
                waits(),
            ),
            (
                with_prefix_all(XINFERENCE_CLIENTS, &["get_model"]),
                returning(&handle, waits()),
            ),
            (with_prefix(&handle, &handle_methods), waits()),
            (
                [SUPABASE_CLIENTS, POSTGREST_CLIENTS]
                    .concat()
                    .iter()
                    .map(|c| (*c).to_owned())
                    .collect(),
                entry(&[UnpooledClientAlloc]),
            ),
            (
                s(&[
                    "supabase.create_client",
                    "supabase._sync.client.create_client",
                ]),
                returning("supabase.Client", entry(&[UnpooledClientAlloc])),
            ),
            (
                with_prefix_all(SUPABASE_CLIENTS, &["table", "from_"]),
                returning(&table, entry(&[])),
            ),
            (
                [
                    with_prefix_all(SUPABASE_CLIENTS, &["schema"]),
                    with_prefix_all(POSTGREST_CLIENTS, &["schema"]),
                ]
                .concat(),
                returning(POSTGREST_CLIENT, entry(&[])),
            ),
            (
                [
                    with_prefix_all(SUPABASE_CLIENTS, &["rpc"]),
                    with_prefix_all(POSTGREST_CLIENTS, &["rpc"]),
                ]
                .concat(),
                returning(&rpc, entry(&[])),
            ),
            (
                with_prefix_all(POSTGREST_CLIENTS, &["table", "from_", "from_table"]),
                returning(&table, entry(&[])),
            ),
            (
                with_prefix(&table, &["select", "insert", "upsert", "update", "delete"]),
                returning(&select, entry(&[])),
            ),
            (
                [&select, &filter, &rpc]
                    .iter()
                    .flat_map(|class| {
                        let modifiers = if **class == filter {
                            &[][..]
                        } else {
                            SELECT_MODIFIERS
                        };
                        with_prefix(class, &[FILTERS, modifiers, &["select"][..]].concat())
                    })
                    .collect(),
                returning(SELF_RETURN_TYPE, entry(&[])),
            ),
            (
                vec![
                    format!("{select}.text_search"),
                    format!("{rpc}.single"),
                    format!("{rpc}.csv"),
                ],
                returning(SELF_RETURN_TYPE, entry(&[])),
            ),
            (
                vec![format!("{select}.single"), format!("{select}.csv")],
                returning(&single, entry(&[])),
            ),
            (
                vec![
                    format!("{select}.maybe_single"),
                    format!("{rpc}.maybe_single"),
                ],
                returning(&maybe_single, entry(&[])),
            ),
            (
                [&select, &filter, &query, &single, &maybe_single, &rpc]
                    .iter()
                    .map(|class| format!("{class}.execute"))
                    .collect(),
                entry(&[BlockingNet, DbQuery]),
            ),
        ];
        for (class, methods) in XINFERENCE_HANDLES {
            rows.push((
                with_prefix(&format!("{XINFERENCE_MODULE}.{class}"), methods),
                waits(),
            ));
        }
        rows
    }

    const FAST_ACQUIRE_LOCK: &str = "anyio.Lock(fast_acquire=True)";
    /// A zip archive over an `io.BytesIO` buffer, whose members are in memory.
    const ZIP_BUFFER: &str = "zipfile.ZipFile(io.BytesIO)";
    /// A zip archive over a path heki establishes, whose members are in the file.
    const ZIP_PATH: &str = "zipfile.ZipFile(path)";
    const FAST_ACQUIRE_SEMAPHORE: &str = "anyio.Semaphore(fast_acquire=True)";

    /// The AnyIO awaits that check for cancellation; `to_thread.run_sync` and its siblings carry
    /// the effect beside offloading.
    const ANYIO_CHECKPOINTS: &[&str] = &[
        "anyio.sleep",
        "anyio.sleep_forever",
        "anyio.sleep_until",
        "anyio.lowlevel.checkpoint",
        "anyio.lowlevel.checkpoint_if_cancelled",
        "anyio.run_process",
        "anyio.open_file",
        "anyio.connect_tcp",
        "anyio.connect_unix",
        "anyio.getaddrinfo",
        "anyio.wait_readable",
        "anyio.wait_writable",
        "anyio.Event.wait",
        "anyio.Lock.acquire",
        "anyio.Lock.__aenter__",
        "anyio.Semaphore.acquire",
        "anyio.Semaphore.__aenter__",
        "anyio.CapacityLimiter.acquire",
        "anyio.CapacityLimiter.acquire_on_behalf_of",
        "anyio.CapacityLimiter.__aenter__",
        "anyio.Condition.acquire",
        "anyio.Condition.__aenter__",
        "anyio.Condition.wait",
        "anyio.streams.memory.MemoryObjectSendStream.send",
        "anyio.streams.memory.MemoryObjectReceiveStream.receive",
        "anyio.abc.Process.wait",
    ];

    /// The Trio awaits that check for cancellation.
    const TRIO_CHECKPOINTS: &[&str] = &[
        "trio.sleep",
        "trio.sleep_forever",
        "trio.sleep_until",
        "trio.lowlevel.checkpoint",
        "trio.lowlevel.checkpoint_if_cancelled",
        "trio.open_file",
        "trio.open_tcp_stream",
        "trio.open_unix_socket",
        "trio.run_process",
        "trio.Event.wait",
        "trio.Lock.acquire",
        "trio.Lock.__aenter__",
        "trio.Semaphore.acquire",
        "trio.Semaphore.__aenter__",
        "trio.CapacityLimiter.acquire",
        "trio.CapacityLimiter.acquire_on_behalf_of",
        "trio.CapacityLimiter.__aenter__",
        "trio.Condition.acquire",
        "trio.Condition.__aenter__",
        "trio.Condition.wait",
        "trio.MemorySendChannel.send",
        "trio.MemoryReceiveChannel.receive",
    ];

    /// The awaits an earlier catalog had as checkpoints, and the remedies: none is one. A
    /// subprocess of `asyncio` is no AnyIO object, `aclose_forcefully` and
    /// `cancel_shielded_checkpoint` close or yield under a shield, and AnyIO's `AsyncFile`
    /// closes under its own.
    #[test]
    fn layer2_checkpoints_leave_out_the_remedies_and_native_asyncio() {
        let kb = EffectiveEcosystemKb::load_builtin(&[]).unwrap();
        for symbol in [
            "asyncio.subprocess.Process.wait",
            "anyio.aclose_forcefully",
            "anyio.lowlevel.cancel_shielded_checkpoint",
            "anyio.AsyncFile.aclose",
            "trio.lowlevel.cancel_shielded_checkpoint",
            "asyncio.sleep",
            "asyncio.Lock.acquire",
        ] {
            assert!(
                kb.lookup(symbol)
                    .is_none_or(|e| !e.effects.contains(&Checkpoint)),
                "{symbol}"
            );
        }
        let checkpoints: BTreeSet<&str> = (kb.entries.values())
            .filter(|e| e.effects.contains(&Checkpoint))
            .map(|e| e.symbol.as_str())
            .collect();
        // Every checkpoint is an AnyIO or Trio await, or Starlette's offloading call.
        for symbol in &checkpoints {
            let e = kb.lookup(symbol).unwrap();
            assert!(e.async_safe, "{symbol}");
            assert!(
                ["anyio.", "trio.", "starlette.", "fastapi."]
                    .iter()
                    .any(|p| symbol.starts_with(p)),
                "{symbol}"
            );
        }
        assert_eq!(
            checkpoints.len(),
            ANYIO_CHECKPOINTS.len() + TRIO_CHECKPOINTS.len() + 7
        );
    }

    /// The file system, process, and network calls the catalog lists by module, and the
    /// environment reads among them.
    fn file_process_and_network_rows() -> Vec<(Vec<String>, EcosystemEntry)> {
        let timeout_zero = |arg: u8| ArgCase {
            arg: Some(arg),
            param: Some("timeout".into()),
            equals: Some(ArgLiteral::Int(0)),
            effects: Some(Vec::new()),
            ..ArgCase::default()
        };
        let wnohang = |arg: u8| ArgCase {
            arg: Some(arg),
            param: Some("options".into()),
            flag: s(&["os.WNOHANG"]),
            effects: Some(Vec::new()),
            ..ArgCase::default()
        };
        let mut rows = vec![
            (
                s(&[
                    "fsspec.AbstractFileSystem.cat",
                    "fsspec.AbstractFileSystem.cat_file",
                    "fsspec.AbstractFileSystem.cat_ranges",
                    "fsspec.AbstractFileSystem.checksum",
                    "fsspec.AbstractFileSystem.copy",
                    "fsspec.AbstractFileSystem.cp",
                    "fsspec.AbstractFileSystem.cp_file",
                    "fsspec.AbstractFileSystem.created",
                    "fsspec.AbstractFileSystem.download",
                    "fsspec.AbstractFileSystem.du",
                    "fsspec.AbstractFileSystem.exists",
                    "fsspec.AbstractFileSystem.find",
                    "fsspec.AbstractFileSystem.get",
                    "fsspec.AbstractFileSystem.get_file",
                    "fsspec.AbstractFileSystem.glob",
                    "fsspec.AbstractFileSystem.head",
                    "fsspec.AbstractFileSystem.info",
                    "fsspec.AbstractFileSystem.isdir",
                    "fsspec.AbstractFileSystem.isfile",
                    "fsspec.AbstractFileSystem.ls",
                    "fsspec.AbstractFileSystem.makedirs",
                    "fsspec.AbstractFileSystem.mkdir",
                    "fsspec.AbstractFileSystem.modified",
                    "fsspec.AbstractFileSystem.move",
                    "fsspec.AbstractFileSystem.mv",
                    "fsspec.AbstractFileSystem.open",
                    "fsspec.AbstractFileSystem.pipe",
                    "fsspec.AbstractFileSystem.pipe_file",
                    "fsspec.AbstractFileSystem.put",
                    "fsspec.AbstractFileSystem.put_file",
                    "fsspec.AbstractFileSystem.read_text",
                    "fsspec.AbstractFileSystem.rm",
                    "fsspec.AbstractFileSystem.rm_file",
                    "fsspec.AbstractFileSystem.rmdir",
                    "fsspec.AbstractFileSystem.size",
                    "fsspec.AbstractFileSystem.tail",
                    "fsspec.AbstractFileSystem.touch",
                    "fsspec.AbstractFileSystem.upload",
                    "fsspec.AbstractFileSystem.walk().__iter__",
                    "fsspec.AbstractFileSystem.write_text",
                    "fsspec.core.OpenFile.__enter__",
                    "fsspec.core.OpenFile.open",
                    "fsspec.open_files",
                    "fsspec.open_local",
                    "glob.iglob().__iter__",
                    "os.access",
                    "os.chmod",
                    "os.chown",
                    "os.fdatasync",
                    "os.fsync",
                    "os.getxattr",
                    "os.lchown",
                    "os.link",
                    "os.listxattr",
                    "os.makedirs",
                    "os.mkdir",
                    "os.mkfifo",
                    "os.mknod",
                    "os.open",
                    "os.path.getatime",
                    "os.path.getctime",
                    "os.path.getmtime",
                    "os.path.getsize",
                    "os.path.isjunction",
                    "os.path.islink",
                    "os.path.ismount",
                    "os.path.lexists",
                    "os.path.samefile",
                    "os.readlink",
                    "os.remove",
                    "os.removedirs",
                    "os.removexattr",
                    "os.rename",
                    "os.renames",
                    "os.replace",
                    "os.rmdir",
                    "os.setxattr",
                    "os.statvfs",
                    "os.symlink",
                    "os.truncate",
                    "os.unlink",
                    "os.utime",
                    "pathlib.Path.chmod",
                    "pathlib.Path.copy",
                    "pathlib.Path.copy_into",
                    "pathlib.Path.glob().__iter__",
                    "pathlib.Path.group",
                    "pathlib.Path.hardlink_to",
                    "pathlib.Path.is_block_device",
                    "pathlib.Path.is_char_device",
                    "pathlib.Path.is_fifo",
                    "pathlib.Path.is_junction",
                    "pathlib.Path.is_mount",
                    "pathlib.Path.is_socket",
                    "pathlib.Path.is_symlink",
                    "pathlib.Path.lchmod",
                    "pathlib.Path.mkdir",
                    "pathlib.Path.move",
                    "pathlib.Path.move_into",
                    "pathlib.Path.owner",
                    "pathlib.Path.readlink",
                    "pathlib.Path.rename",
                    "pathlib.Path.replace",
                    "pathlib.Path.rglob().__iter__",
                    "pathlib.Path.rmdir",
                    "pathlib.Path.samefile",
                    "pathlib.Path.symlink_to",
                    "pathlib.Path.touch",
                    "pathlib.Path.unlink",
                    "pathlib.Path.walk().__iter__",
                    "psutil.Process",
                    "psutil.Process.as_dict",
                    "psutil.Process.children",
                    "psutil.Process.cmdline",
                    "psutil.Process.connections",
                    "psutil.Process.cpu_times",
                    "psutil.Process.create_time",
                    "psutil.Process.cwd",
                    "psutil.Process.environ",
                    "psutil.Process.exe",
                    "psutil.Process.io_counters",
                    "psutil.Process.is_running",
                    "psutil.Process.kill",
                    "psutil.Process.memory_full_info",
                    "psutil.Process.memory_info",
                    "psutil.Process.memory_percent",
                    "psutil.Process.name",
                    "psutil.Process.net_connections",
                    "psutil.Process.nice",
                    "psutil.Process.num_fds",
                    "psutil.Process.num_threads",
                    "psutil.Process.open_files",
                    "psutil.Process.parent",
                    "psutil.Process.parents",
                    "psutil.Process.ppid",
                    "psutil.Process.resume",
                    "psutil.Process.status",
                    "psutil.Process.suspend",
                    "psutil.Process.terminate",
                    "psutil.Process.threads",
                    "psutil.Process.username",
                    "psutil.boot_time",
                    "psutil.cpu_count",
                    "psutil.cpu_stats",
                    "psutil.cpu_times",
                    "psutil.disk_io_counters",
                    "psutil.disk_partitions",
                    "psutil.disk_usage",
                    "psutil.net_connections",
                    "psutil.net_if_addrs",
                    "psutil.net_if_stats",
                    "psutil.net_io_counters",
                    "psutil.pid_exists",
                    "psutil.pids",
                    "psutil.process_iter().__iter__",
                    "psutil.sensors_battery",
                    "psutil.sensors_temperatures",
                    "psutil.swap_memory",
                    "psutil.users",
                    "psutil.virtual_memory",
                    "shutil.chown",
                    "shutil.copyfile",
                    "shutil.copymode",
                    "shutil.copystat",
                    "shutil.disk_usage",
                    "shutil.make_archive",
                    "shutil.move",
                    "shutil.unpack_archive",
                    "tempfile.mkdtemp",
                    "tempfile.mkstemp",
                    "tempfile.mktemp",
                ]),
                entry(&[BlockingFs]),
            ),
            (
                s(&[
                    "tempfile.NamedTemporaryFile",
                    "tempfile.TemporaryDirectory",
                    "tempfile.TemporaryFile",
                ]),
                entry(&[BlockingFs]),
            ),
            (s(&["glob.glob"]), entry(&[BlockingFs])),
            (
                s(&[
                    "os.system",
                    "os.wait",
                    "subprocess.getoutput",
                    "subprocess.getstatusoutput",
                ]),
                entry(&[BlockingSubprocess]),
            ),
            (
                s(&[
                    "psutil.wait_procs",
                    "signal.pause",
                    "signal.sigwait",
                    "signal.sigwaitinfo",
                ]),
                entry(&[BlockingSync]),
            ),
            (
                s(&[
                    "os.spawnl",
                    "os.spawnle",
                    "os.spawnlp",
                    "os.spawnlpe",
                    "os.spawnv",
                    "os.spawnve",
                    "os.spawnvp",
                    "os.spawnvpe",
                ]),
                with_cases(
                    vec![ArgCase {
                        arg: Some(0),
                        param: Some("mode".into()),
                        flag: s(&["os.P_WAIT"]),
                        effects: Some(vec![BlockingSubprocess]),
                        ..ArgCase::default()
                    }],
                    entry(&[]),
                ),
            ),
            (
                s(&["os.waitpid", "os.wait4"]),
                with_cases(vec![wnohang(1)], entry(&[BlockingSubprocess])),
            ),
            (
                s(&["os.wait3"]),
                with_cases(vec![wnohang(0)], entry(&[BlockingSubprocess])),
            ),
            (
                s(&["os.waitid"]),
                with_cases(vec![wnohang(2)], entry(&[BlockingSubprocess])),
            ),
            (
                s(&["signal.sigtimedwait"]),
                with_cases(vec![timeout_zero(1)], entry(&[BlockingSync])),
            ),
            (
                s(&["psutil.Process.wait"]),
                with_cases(vec![timeout_zero(0)], entry(&[BlockingSync])),
            ),
            (
                s(&[
                    "ftplib.FTP.abort",
                    "ftplib.FTP.connect",
                    "ftplib.FTP.cwd",
                    "ftplib.FTP.delete",
                    "ftplib.FTP.dir",
                    "ftplib.FTP.login",
                    "ftplib.FTP.mkd",
                    "ftplib.FTP.mlsd().__iter__",
                    "ftplib.FTP.nlst",
                    "ftplib.FTP.pwd",
                    "ftplib.FTP.quit",
                    "ftplib.FTP.rename",
                    "ftplib.FTP.retrbinary",
                    "ftplib.FTP.retrlines",
                    "ftplib.FTP.rmd",
                    "ftplib.FTP.sendcmd",
                    "ftplib.FTP.size",
                    "ftplib.FTP.storbinary",
                    "ftplib.FTP.storlines",
                    "ftplib.FTP.voidcmd",
                    "ftplib.FTP_TLS.abort",
                    "ftplib.FTP_TLS.connect",
                    "ftplib.FTP_TLS.cwd",
                    "ftplib.FTP_TLS.delete",
                    "ftplib.FTP_TLS.dir",
                    "ftplib.FTP_TLS.login",
                    "ftplib.FTP_TLS.mkd",
                    "ftplib.FTP_TLS.mlsd().__iter__",
                    "ftplib.FTP_TLS.nlst",
                    "ftplib.FTP_TLS.pwd",
                    "ftplib.FTP_TLS.quit",
                    "ftplib.FTP_TLS.rename",
                    "ftplib.FTP_TLS.retrbinary",
                    "ftplib.FTP_TLS.retrlines",
                    "ftplib.FTP_TLS.rmd",
                    "ftplib.FTP_TLS.sendcmd",
                    "ftplib.FTP_TLS.size",
                    "ftplib.FTP_TLS.storbinary",
                    "ftplib.FTP_TLS.storlines",
                    "ftplib.FTP_TLS.voidcmd",
                    "urllib3.connectionpool.HTTPConnectionPool.request",
                    "urllib3.connectionpool.HTTPConnectionPool.urlopen",
                    "urllib3.connectionpool.HTTPSConnectionPool.request",
                    "urllib3.connectionpool.HTTPSConnectionPool.urlopen",
                    "urllib3.poolmanager.PoolManager.request",
                    "urllib3.poolmanager.PoolManager.urlopen",
                    "urllib3.poolmanager.ProxyManager.request",
                    "urllib3.poolmanager.ProxyManager.urlopen",
                ]),
                entry(&[BlockingNet]),
            ),
            (
                s(&[
                    "urllib3.connectionpool.HTTPConnectionPool",
                    "urllib3.connectionpool.HTTPSConnectionPool",
                    "urllib3.poolmanager.PoolManager",
                    "urllib3.poolmanager.ProxyManager",
                ]),
                entry(&[UnpooledClientAlloc]),
            ),
            (
                s(&["ftplib.FTP", "ftplib.FTP_TLS"]),
                with_cases(
                    vec![ArgCase {
                        arg: Some(0),
                        param: Some("host".into()),
                        nonempty: true,
                        effects: Some(vec![BlockingNet, UnpooledClientAlloc]),
                        ..ArgCase::default()
                    }],
                    entry(&[UnpooledClientAlloc]),
                ),
            ),
            (
                s(&["os.path.expandvars"]),
                EcosystemEntry {
                    environment: Some(EnvironmentAccess::Call),
                    ..entry(&[])
                },
            ),
            (
                s(&["os.getcwd"]),
                EcosystemEntry {
                    environment: Some(EnvironmentAccess::Call),
                    ..returning("builtins.str", entry(&[]))
                },
            ),
            (
                s(&["os.getcwdb"]),
                EcosystemEntry {
                    environment: Some(EnvironmentAccess::Call),
                    ..returning("builtins.bytes", entry(&[]))
                },
            ),
            (
                s(&["os.path.abspath", "os.path.expanduser", "os.path.relpath"]),
                EcosystemEntry {
                    environment: Some(EnvironmentAccess::Call),
                    ..with_cases(path_kind(Some(0), Some("path"), STR_PATHS), entry(&[]))
                },
            ),
            (
                s(&["pathlib.Path.absolute", "pathlib.Path.expanduser"]),
                EcosystemEntry {
                    environment: Some(EnvironmentAccess::Call),
                    ..returning(SELF_RETURN_TYPE, entry(&[]))
                },
            ),
            (
                s(&["pathlib.Path.cwd", "pathlib.Path.home"]),
                EcosystemEntry {
                    environment: Some(EnvironmentAccess::Call),
                    ..returning("pathlib.Path", entry(&[]))
                },
            ),
            (
                s(&[
                    "urllib3.PoolManager.connection_from_context",
                    "urllib3.PoolManager.connection_from_host",
                    "urllib3.PoolManager.connection_from_pool_key",
                    "urllib3.PoolManager.connection_from_pool_kwargs",
                    "urllib3.PoolManager.connection_from_url",
                    "urllib3.ProxyManager.connection_from_context",
                    "urllib3.ProxyManager.connection_from_host",
                    "urllib3.ProxyManager.connection_from_pool_key",
                    "urllib3.ProxyManager.connection_from_pool_kwargs",
                    "urllib3.ProxyManager.connection_from_url",
                ]),
                returning("urllib3.HTTPConnectionPool", entry(&[])),
            ),
            (
                with_prefix_all(
                    &[
                        "urllib3.poolmanager.PoolManager",
                        "urllib3.poolmanager.ProxyManager",
                    ],
                    &[
                        "connection_from_context",
                        "connection_from_host",
                        "connection_from_pool_key",
                        "connection_from_pool_kwargs",
                        "connection_from_url",
                    ],
                ),
                returning("urllib3.HTTPConnectionPool", entry(&[])),
            ),
            (
                s(&["fsspec.filesystem"]),
                returning(
                    "fsspec.AbstractFileSystem",
                    with_cases(
                        vec![ArgCase {
                            arg: Some(0),
                            param: Some("protocol".into()),
                            one_of: s(&["ftp", "sftp", "ssh"]),
                            effects: Some(vec![BlockingNet]),
                            ..ArgCase::default()
                        }],
                        entry(&[]),
                    ),
                ),
            ),
            (
                s(&[
                    "urllib3.poolmanager.proxy_from_url",
                    "urllib3.proxy_from_url",
                ]),
                returning("urllib3.ProxyManager", entry(&[UnpooledClientAlloc])),
            ),
            (
                s(&["urllib3.connectionpool.connection_from_url"]),
                returning("urllib3.HTTPConnectionPool", entry(&[UnpooledClientAlloc])),
            ),
        ];
        // A generator reads the directories while its result is iterated.
        for call in [
            "pathlib.Path.glob",
            "pathlib.Path.rglob",
            "pathlib.Path.walk",
            "glob.iglob",
            "psutil.process_iter",
            "ftplib.FTP.mlsd",
            "ftplib.FTP_TLS.mlsd",
            "fsspec.AbstractFileSystem.walk",
        ] {
            // The items of `glob` and `rglob` are paths of the receiver's class.
            let items = if call.starts_with("pathlib.Path.") && call.ends_with("glob") {
                SELF_ITEMS_SUFFIX
            } else {
                ""
            };
            rows.push((
                s(&[call]),
                returning(&format!("{call}(){items}"), entry(&[])),
            ));
        }
        rows.push((
            s(&["pathlib.Path.iterdir"]),
            returning(
                &format!("typing.Iterator{SELF_ITEMS_SUFFIX}"),
                entry(&[BlockingFs]),
            ),
        ));
        // A path made from a path has the receiver's class, and reads no file.
        rows.push((
            s(&[
                "pathlib.Path.joinpath",
                "pathlib.Path.with_name",
                "pathlib.Path.with_stem",
                "pathlib.Path.with_suffix",
                "pathlib.Path.relative_to",
                "pathlib.Path.__truediv__",
                "pathlib.Path.__rtruediv__",
            ]),
            returning(SELF_RETURN_TYPE, entry(&[])),
        ));
        rows.push((
            s(&["fsspec.open"]),
            returning("fsspec.core.OpenFile", entry(&[])),
        ));
        // An instance keeping its attributes per thread (`EFF117`).
        rows.push((
            s(&["threading.local"]),
            returning("threading.local", entry(&[])),
        ));
        rows
    }

    /// The requests of the LLM SDKs, reached through the clients' attributes, and the builders
    /// returning a client of the receiver's class.
    fn llm_requests() -> Vec<(Vec<String>, EcosystemEntry)> {
        const BUILDERS: &[&str] = &["with_options", "copy"];
        vec![
            (
                with_prefix_all(
                    &["openai.OpenAI", "openai.AzureOpenAI", "anthropic.Anthropic"],
                    BUILDERS,
                ),
                returning(SELF_RETURN_TYPE, entry(&[])),
            ),
            (
                with_prefix_all(
                    &[
                        "openai.AsyncOpenAI",
                        "openai.AsyncAzureOpenAI",
                        "anthropic.AsyncAnthropic",
                    ],
                    BUILDERS,
                ),
                async_safe(returning(SELF_RETURN_TYPE, entry(&[]))),
            ),
            (
                s(&[
                    "openai.resources.chat.Completions.create",
                    "openai.resources.responses.Responses.create",
                    "openai.resources.Embeddings.create",
                    "anthropic.resources.Messages.create",
                    "google.genai.models.Models.generate_content",
                    "google.genai.models.Models.embed_content",
                ]),
                entry(&[BlockingNet]),
            ),
            (
                s(&[
                    "openai.resources.chat.AsyncCompletions.create",
                    "openai.resources.responses.AsyncResponses.create",
                    "openai.resources.AsyncEmbeddings.create",
                    "anthropic.resources.AsyncMessages.create",
                    "google.genai.models.AsyncModels.generate_content",
                    "google.genai.models.AsyncModels.embed_content",
                ]),
                async_safe(entry(&[])),
            ),
        ]
    }

    /// How an instance of a class deriving from a collection ABC stores its attributes.
    fn container_abcs() -> Vec<(Vec<String>, EcosystemEntry)> {
        vec![(
            with_prefix_all(CONTAINER_ABCS, &["__setattr__"]),
            EcosystemEntry {
                stores_on_instance: true,
                ..entry(&[])
            },
        )]
    }

    /// How a pydantic model stores and deletes its attributes, and what a field left out at
    /// construction holds.
    fn pydantic_models() -> Vec<(Vec<String>, EcosystemEntry)> {
        vec![
            (
                with_prefix("pydantic.BaseModel", &["__setattr__", "__delattr__"]),
                EcosystemEntry {
                    stores_on_instance: true,
                    ..entry(&[])
                },
            ),
            (
                s(&["pydantic.BaseModel"]),
                EcosystemEntry {
                    keeps_hashable_defaults: true,
                    class_vars: vec!["model_config".to_owned()],
                    ..entry(&[])
                },
            ),
            (
                s(&["pydantic.BaseModel.model_copy"]),
                EcosystemEntry {
                    copy_sanitizer: Some(CopyDepth::Shallow),
                    builds_receiver: Some(FieldValues {
                        param: Some("update".into()),
                        ..FieldValues::default()
                    }),
                    ..entry(&[])
                },
            ),
            (
                s(&["pydantic.BaseModel.model_construct"]),
                EcosystemEntry {
                    builds_receiver: Some(FieldValues {
                        keywords: true,
                        ..FieldValues::default()
                    }),
                    ..returning(SELF_RETURN_TYPE, entry(&[]))
                },
            ),
            (
                s(&["pydantic.BaseModel.model_validate"]),
                EcosystemEntry {
                    builds_receiver: Some(FieldValues {
                        arg: Some(0),
                        param: Some("obj".into()),
                        only_from_dict: true,
                        ..FieldValues::default()
                    }),
                    ..returning(SELF_RETURN_TYPE, entry(&[]))
                },
            ),
            (
                s(&[
                    "pydantic.BaseModel.model_validate_json",
                    "pydantic.BaseModel.model_validate_strings",
                    "pydantic.BaseModel.parse_obj",
                    "pydantic.BaseModel.parse_raw",
                    "pydantic.BaseModel.parse_file",
                ]),
                returning(SELF_RETURN_TYPE, entry(&[])),
            ),
        ]
    }

    /// `EFF112`: the calls writing an argument in the order of its elements, with no other fact
    /// (the file writes of `pathlib` are in [`ORDERED_OUTPUTS`] too).
    fn ordered_outputs() -> Vec<(Vec<String>, EcosystemEntry)> {
        vec![
            (
                s(&["builtins.print", "pprint.pprint", "pprint.pp"]),
                entry(&[Output]),
            ),
            (
                s(&["json.dump", "pprint.pformat", "yaml.dump", "yaml.safe_dump"]),
                entry(&[]),
            ),
            (s(&["json.dumps"]), returning("builtins.str", entry(&[]))),
            (
                // The JSON and TOML parsers are pinned with the data loaders.
                s(&["builtins.str.encode", "builtins.bytes.decode"]),
                entry(&[]),
            ),
        ]
    }

    /// The warnings and traceback printing that write to the output (`output`). A write to
    /// `sys.stdout` or `sys.stderr` resolves through the stream class its stub declares, a blocking
    /// write.
    fn output_writes() -> Vec<(Vec<String>, EcosystemEntry)> {
        vec![(
            s(&[
                "warnings.warn",
                "warnings.warn_explicit",
                "traceback.print_exc",
                "traceback.print_exception",
                "traceback.print_stack",
            ]),
            entry(&[Output]),
        )]
    }

    /// The calls `nondeterminism` effect boundaries forbid. They carry no other fact.
    fn nondeterministic_calls() -> Vec<(Vec<String>, EcosystemEntry)> {
        const RANDOM: &[&str] = &[
            "random",
            "randint",
            "randrange",
            "choice",
            "choices",
            "shuffle",
            "sample",
            "uniform",
            "triangular",
            "getrandbits",
            "randbytes",
            "gauss",
            "normalvariate",
            "lognormvariate",
            "expovariate",
            "vonmisesvariate",
            "gammavariate",
            "betavariate",
            "paretovariate",
            "weibullvariate",
            "binomialvariate",
            "SystemRandom",
        ];
        const SECRETS: &[&str] = &[
            "token_bytes",
            "token_hex",
            "token_urlsafe",
            "choice",
            "randbelow",
            "randbits",
            "SystemRandom",
        ];
        let tagged = |kind| EcosystemEntry {
            nondeterminism: Some(kind),
            ..entry(&[])
        };
        vec![
            (
                [
                    s(&[
                        "time.time",
                        "time.time_ns",
                        "time.monotonic",
                        "time.monotonic_ns",
                        "time.perf_counter",
                        "time.perf_counter_ns",
                        "time.process_time",
                        "time.process_time_ns",
                        "time.thread_time",
                        "time.thread_time_ns",
                        "time.clock_gettime",
                        "time.clock_gettime_ns",
                        "datetime.datetime.now",
                        "datetime.datetime.utcnow",
                        "datetime.datetime.today",
                        "datetime.date.today",
                    ]),
                    s(&["uuid.uuid1", "uuid.uuid6", "uuid.uuid7"]),
                ]
                .concat(),
                tagged(Nondeterminism::Clock),
            ),
            (
                [
                    with_prefix("random", RANDOM),
                    with_prefix("secrets", SECRETS),
                    s(&["os.urandom", "os.getrandom", "uuid.uuid4"]),
                ]
                .concat(),
                tagged(Nondeterminism::Random),
            ),
        ]
    }

    /// The calls and module attributes `reads-environment` effect boundaries forbid, the
    /// environment variables among them (`reads-environment-variables`). They carry no other
    /// fact.
    fn environment_reads() -> Vec<(Vec<String>, EcosystemEntry)> {
        const PLATFORM: &[&str] = &[
            "architecture",
            "machine",
            "node",
            "platform",
            "processor",
            "python_build",
            "python_compiler",
            "python_branch",
            "python_implementation",
            "python_revision",
            "python_version",
            "python_version_tuple",
            "release",
            "system",
            "version",
            "uname",
            "win32_ver",
            "win32_edition",
            "win32_is_iot",
            "mac_ver",
            "libc_ver",
            "freedesktop_os_release",
            "android_ver",
            "ios_ver",
        ];
        let tagged = |access| EcosystemEntry {
            environment: Some(access),
            ..entry(&[])
        };
        let variables = |access| EcosystemEntry {
            environment_variables: true,
            ..tagged(access)
        };
        vec![
            (
                s(&["os.getenv", "os.getenvb"]),
                variables(EnvironmentAccess::Call),
            ),
            (
                [
                    with_prefix("platform", PLATFORM),
                    s(&[
                        "importlib.metadata.version",
                        "importlib.metadata.distribution",
                        "shutil.which",
                        "sysconfig.get_config_var",
                    ]),
                ]
                .concat(),
                tagged(EnvironmentAccess::Call),
            ),
            (
                s(&["os.environ", "os.environb"]),
                EcosystemEntry {
                    environment_write: Some(EnvironmentWrite::Items),
                    ..variables(EnvironmentAccess::Read)
                },
            ),
            (
                s(&["os.putenv", "os.unsetenv"]),
                EcosystemEntry {
                    environment_write: Some(EnvironmentWrite::Call),
                    ..entry(&[])
                },
            ),
            (
                s(&[
                    "os.name",
                    "sys.platform",
                    "sys.version",
                    "sys.version_info",
                    "sys.hexversion",
                    "sys.implementation",
                    "sys.flags",
                ]),
                tagged(EnvironmentAccess::Read),
            ),
            (
                s(&["importlib.util.find_spec"]),
                tagged(EnvironmentAccess::Import),
            ),
            (
                s(&["importlib.import_module"]),
                EcosystemEntry {
                    loads_module: Some(Box::new(LoadsModule {
                        name: slot(0, "name"),
                        package: Some(slot(1, "package")),
                        level: None,
                        fromlist: None,
                    })),
                    ..returning("types.ModuleType", tagged(EnvironmentAccess::Import))
                },
            ),
            (
                s(&["builtins.__import__"]),
                EcosystemEntry {
                    loads_module: Some(Box::new(LoadsModule {
                        name: slot(0, "name"),
                        package: None,
                        level: Some(slot(4, "level")),
                        fromlist: Some(slot(3, "fromlist")),
                    })),
                    ..entry(&[])
                },
            ),
        ]
    }

    /// The calls and module attributes that write a piece of process state (`EFF117`).
    fn process_state_writes() -> Vec<(Vec<String>, EcosystemEntry)> {
        let tagged = |write| EcosystemEntry {
            process_state: Some(write),
            ..entry(&[])
        };
        vec![
            (
                s(&["os.dup2"]),
                tagged(ProcessStateWrite::Fd(slot(1, "fd2"))),
            ),
            (
                s(&["os.chdir", "contextlib.chdir"]),
                tagged(ProcessStateWrite::Cwd),
            ),
            (s(&["os.umask"]), tagged(ProcessStateWrite::Umask)),
            (
                s(&["locale.setlocale"]),
                tagged(ProcessStateWrite::Locale(slot(1, "locale"))),
            ),
            (
                s(&[
                    "warnings.simplefilter",
                    "warnings.filterwarnings",
                    "warnings.resetwarnings",
                ]),
                tagged(ProcessStateWrite::WarningFilters),
            ),
            (
                s(&["sys.stdin", "sys.stdout", "sys.stderr"]),
                tagged(ProcessStateWrite::Stream),
            ),
            (s(&["sys.path"]), tagged(ProcessStateWrite::SysPath)),
            (s(&["sys.modules"]), tagged(ProcessStateWrite::SysModules)),
        ]
    }

    fn slot(arg: u8, param: &str) -> ArgSlot {
        ArgSlot {
            arg: Some(arg),
            param: Some(param.to_owned()),
        }
    }

    fn standard_library() -> Vec<(Vec<String>, EcosystemEntry)> {
        let offload = |arg| EcosystemEntry {
            offloads_blocking_arg: Some(arg),
            ..async_safe(entry(&[]))
        };
        let excluded = EcosystemEntry {
            excluded: true,
            ..entry(&[])
        };
        let copy_sanitizer = |depth| EcosystemEntry {
            copy_sanitizer: Some(depth),
            ..entry(&[])
        };
        // The case of an argument that ends the wait at once.
        let ends_wait = |arg: u8, param: Option<&str>, case: ArgCase| ArgCase {
            arg: Some(arg),
            param: param.map(Into::into),
            effects: Some(Vec::new()),
            ..case
        };
        let zero = ArgCase {
            equals: Some(ArgLiteral::Int(0)),
            ..ArgCase::default()
        };
        let local_host = |param: Option<&str>| {
            vec![
                ends_wait(
                    0,
                    param,
                    ArgCase {
                        numeric_address: true,
                        ..ArgCase::default()
                    },
                ),
                ends_wait(
                    0,
                    param,
                    ArgCase {
                        one_of: s(&["localhost"]),
                        ..ArgCase::default()
                    },
                ),
            ]
        };
        vec![
            (
                s(&["time.sleep"]),
                with_cases(vec![ends_wait(0, None, zero.clone())], entry(&[Sleep])),
            ),
            (
                with_prefix("subprocess", &["call", "check_call", "check_output"]),
                entry(&[BlockingSubprocess]),
            ),
            (
                s(&["subprocess.Popen.communicate"]),
                with_cases(
                    vec![ArgCase {
                        arg: Some(1),
                        param: Some("timeout".into()),
                        emits: Some(Emits::UnlessConfiguredOtherwise),
                        ..zero.clone()
                    }],
                    entry(&[BlockingSubprocess]),
                ),
            ),
            (
                s(&["subprocess.run"]),
                returning("subprocess.CompletedProcess", entry(&[BlockingSubprocess])),
            ),
            (
                s(&["subprocess.CompletedProcess.check_returncode"]),
                entry(&[]),
            ),
            (
                s(&["subprocess.Popen.wait"]),
                with_cases(
                    vec![ends_wait(0, Some("timeout"), zero)],
                    entry(&[BlockingSubprocess]),
                ),
            ),
            (
                s(&["contextlib.suppress"]),
                EcosystemEntry {
                    exit_suppresses: Some(true),
                    ..entry(&[])
                },
            ),
            (unittest_symbols(UNITTEST_PLAIN), entry(&[])),
            (
                unittest_symbols(UNITTEST_RAISES),
                EcosystemEntry {
                    exit_suppresses: Some(true),
                    ..entry(&[])
                },
            ),
            (
                unittest_symbols(UNITTEST_WATCHES),
                EcosystemEntry {
                    exit_suppresses: Some(false),
                    ..entry(&[])
                },
            ),
            (
                s(&[
                    "unittest.IsolatedAsyncioTestCase.asyncSetUp",
                    "unittest.IsolatedAsyncioTestCase.asyncTearDown",
                    "unittest.IsolatedAsyncioTestCase.addAsyncCleanup",
                    "unittest.IsolatedAsyncioTestCase.enterAsyncContext",
                ]),
                entry(&[]),
            ),
            (
                s(&[
                    "pathlib.Path.write_text",
                    "pathlib.Path.write_bytes",
                    "os.listdir",
                    "os.scandir",
                    "os.walk().__iter__",
                    "shutil.rmtree",
                    "os.path.exists",
                    "os.path.isfile",
                    "os.path.isdir",
                    "pathlib.Path.exists",
                    "pathlib.Path.is_file",
                    "pathlib.Path.is_dir",
                    "starlette.staticfiles.StaticFiles.lookup_path",
                ]),
                entry(&[BlockingFs]),
            ),
            (
                s(&["pathlib.Path.read_text"]),
                returning("builtins.str", entry(&[BlockingFs])),
            ),
            (
                s(&["pathlib.Path.read_bytes"]),
                returning("builtins.bytes", entry(&[BlockingFs])),
            ),
            (
                s(&[
                    "os.stat",
                    "os.lstat",
                    "pathlib.Path.stat",
                    "pathlib.Path.lstat",
                ]),
                returning("os.stat_result", entry(&[BlockingFs])),
            ),
            (
                s(&["os.path.realpath"]),
                with_cases(path_kind(Some(0), None, STR_PATHS), entry(&[BlockingFs])),
            ),
            (
                s(&["shutil.copy", "shutil.copy2"]),
                with_cases(
                    path_kind(Some(1), Some("dst"), &["builtins.str"]),
                    entry(&[BlockingFs]),
                ),
            ),
            (
                s(&["shutil.copytree"]),
                with_cases(
                    [
                        path_kind(Some(1), Some("dst"), &["builtins.str"]),
                        vec![ArgCase {
                            arg: Some(1),
                            param: Some("dst".into()),
                            instance_of: s(&["pathlib.Path"]),
                            return_type: Some("pathlib.Path".into()),
                            ..ArgCase::default()
                        }],
                    ]
                    .concat(),
                    entry(&[BlockingFs]),
                ),
            ),
            (
                s(&["pathlib.Path.resolve"]),
                returning(SELF_RETURN_TYPE, entry(&[BlockingFs])),
            ),
            (s(&["socket.getfqdn"]), entry(&[BlockingNet])),
            (
                s(&["socket.gethostbyname"]),
                with_cases(local_host(None), entry(&[BlockingNet])),
            ),
            // A numeric host is parsed, never resolved.
            (
                s(&["socket.getaddrinfo"]),
                with_cases(
                    [
                        local_host(Some("host")),
                        [
                            ArgCase {
                                numeric: true,
                                ..ArgCase::default()
                            },
                            ArgCase {
                                instance_of: s(&["builtins.NoneType"]),
                                ..ArgCase::default()
                            },
                        ]
                        .map(|port| {
                            let mut case = ends_wait(
                                0,
                                Some("host"),
                                ArgCase {
                                    instance_of: s(&["builtins.NoneType"]),
                                    ..ArgCase::default()
                                },
                            );
                            case.also = Some(Box::new(ArgCase {
                                arg: Some(1),
                                param: Some("port".into()),
                                ..port
                            }));
                            case
                        })
                        .to_vec(),
                        vec![ArgCase {
                            arg: Some(5),
                            param: Some("flags".into()),
                            flag: s(&[
                                "socket.AI_NUMERICHOST",
                                "socket.AddressInfo.AI_NUMERICHOST",
                            ]),
                            effects: Some(Vec::new()),
                            ..ArgCase::default()
                        }],
                    ]
                    .concat(),
                    entry(&[BlockingNet]),
                ),
            ),
            (
                with_prefix("asyncio", &["StreamWriter.write", "sleep", "wait_for"]),
                async_safe(entry(&[])),
            ),
            (
                s(&["asyncio.gather"]),
                returning("asyncio.Future", async_safe(entry(&[]))),
            ),
            (
                s(&[
                    "asyncio.to_thread",
                    "asgiref.sync.sync_to_async",
                    "asyncer.asyncify",
                    "channels.db.database_sync_to_async",
                ]),
                offload(0),
            ),
            // They check for cancellation before the callable starts (`EFF118`).
            (
                s(&[
                    "anyio.to_thread.run_sync",
                    "trio.to_thread.run_sync",
                    "starlette.concurrency.run_in_threadpool",
                    "fastapi.concurrency.run_in_threadpool",
                ]),
                EcosystemEntry {
                    effects: vec![Checkpoint],
                    ..offload(0)
                },
            ),
            // A process or an interpreter runs the callable on copies of its arguments.
            (
                s(&["anyio.to_process.run_sync", "anyio.to_interpreter.run_sync"]),
                EcosystemEntry {
                    effects: vec![Checkpoint],
                    offloads_to: OffloadsTo::Process,
                    ..offload(0)
                },
            ),
            // The executor the first argument names runs the callable.
            (
                with_prefix(
                    "asyncio",
                    &[
                        "AbstractEventLoop.run_in_executor",
                        "BaseEventLoop.run_in_executor",
                    ],
                ),
                returning(
                    "asyncio.Future",
                    EcosystemEntry {
                        offloads_executor_arg: Some(0),
                        ..offload(1)
                    },
                ),
            ),
            (
                [
                    with_prefix(
                        "logging.Logger",
                        &[
                            "debug",
                            "info",
                            "warning",
                            "warn",
                            "error",
                            "critical",
                            "exception",
                            "log",
                        ],
                    ),
                    with_prefix(
                        "logging.LoggerAdapter",
                        &[
                            "debug",
                            "info",
                            "warning",
                            "warn",
                            "error",
                            "critical",
                            "exception",
                            "log",
                        ],
                    ),
                    with_prefix(
                        "logging",
                        &[
                            "debug",
                            "info",
                            "warning",
                            "warn",
                            "error",
                            "critical",
                            "exception",
                            "log",
                        ],
                    ),
                ]
                .concat(),
                EcosystemEntry {
                    effects: vec![Output],
                    ..excluded
                },
            ),
            (
                s(&["copy.deepcopy", "pydantic.BaseModel.__deepcopy__"]),
                copy_sanitizer(CopyDepth::Deep),
            ),
            // `MUT114`: `html.escape(text).split("\n")` is a list by construction.
            (s(&["html.escape"]), returning("builtins.str", entry(&[]))),
            (
                // `model_copy(deep=True)` copies deeply (`heki_effect::readonly`).
                s(&[
                    "copy.copy",
                    "copy.replace",
                    "dataclasses.replace",
                    "pydantic.BaseModel.__copy__",
                    "typing.NamedTuple._replace",
                    "builtins.dict.copy",
                    "builtins.list.copy",
                    "builtins.set.copy",
                    "builtins.dict",
                    "builtins.list",
                    "builtins.tuple",
                    "builtins.set",
                    "builtins.frozenset",
                    "builtins.frozendict",
                    "builtins.bytearray",
                    "collections.OrderedDict",
                    "collections.deque",
                ]),
                copy_sanitizer(CopyDepth::Shallow),
            ),
            (
                s(&["typing.NamedTuple"]),
                EcosystemEntry {
                    aliases: vec!["typing_extensions.NamedTuple".to_owned()],
                    ..entry(&[])
                },
            ),
            (
                s(&["typing.NamedTuple._make"]),
                returning(SELF_RETURN_TYPE, entry(&[])),
            ),
            (
                s(&["typing.NamedTuple._asdict"]),
                returning("builtins.dict", entry(&[])),
            ),
            (
                s(&["contextvars.ContextVar.set"]),
                EcosystemEntry {
                    context_token: Some(ContextToken::Reset(TokenReset::Method("reset".into()))),
                    ..returning("contextvars.Token", entry(&[]))
                },
            ),
            // What the methods returning the value their receiver holds return is pinned by
            // `RETURNS_HELD`.
            (
                s(&["contextvars.ContextVar.get", "asyncio.Future.result"]),
                entry(&[]),
            ),
            // `MUT119`: `os.environ.copy()` is `dict(os.environ)`, a new dict.
            (
                s(&["os.environ.copy", "os.environb.copy"]),
                returning("builtins.dict", copy_sanitizer(CopyDepth::Shallow)),
            ),
            (
                with_prefix(
                    "asyncio",
                    &["get_running_loop", "get_event_loop", "new_event_loop"],
                ),
                returning("asyncio.AbstractEventLoop", entry(&[])),
            ),
            // A module made from a spec: `types.ModuleType` says nothing of the names it binds.
            (
                s(&["importlib.util.module_from_spec"]),
                returning("types.ModuleType", entry(&[])),
            ),
            (
                s(&["logging.getLogger"]),
                returning("logging.Logger", entry(&[])),
            ),
            (
                s(&["threading.current_thread", "threading.main_thread"]),
                returning("threading.Thread", entry(&[])),
            ),
            (s(&["re.compile"]), returning("re.Pattern", entry(&[]))),
            (
                with_prefix("re.Pattern", &["match", "search", "fullmatch", "finditer"]),
                entry(&[]),
            ),
            (
                with_prefix("re.Pattern", &["findall", "split"]),
                returning("builtins.list", entry(&[])),
            ),
            (
                s(&["urllib.parse.urlparse"]),
                with_cases(
                    [
                        ("builtins.str", "urllib.parse.ParseResult"),
                        ("builtins.bytes", "urllib.parse.ParseResultBytes"),
                    ]
                    .into_iter()
                    .map(|(given, class)| ArgCase {
                        arg: Some(0),
                        param: Some("url".into()),
                        instance_of: s(&[given]),
                        return_type: Some(class.into()),
                        ..ArgCase::default()
                    })
                    .collect(),
                    entry(&[]),
                ),
            ),
            (
                s(&["urllib.parse.ParseResult.geturl"]),
                returning("builtins.str", entry(&[])),
            ),
            (
                s(&["urllib.parse.ParseResultBytes.geturl"]),
                returning("builtins.bytes", entry(&[])),
            ),
            (
                with_prefix(
                    "asyncio",
                    &[
                        "AbstractEventLoop.create_future",
                        "BaseEventLoop.create_future",
                    ],
                ),
                returning("asyncio.Future", entry(&[])),
            ),
            (
                s(&["sqlite3.connect"]),
                with_cases(
                    {
                        let in_memory = |case: ArgCase| ArgCase {
                            arg: Some(0),
                            param: Some("database".into()),
                            effects: Some(vec![UnpooledClientAlloc]),
                            return_type: Some(SQLITE3_MEMORY.into()),
                            ..case
                        };
                        vec![
                            in_memory(ArgCase {
                                sqlite_database: Some(sqlite::SqliteOpens::Memory),
                                uri: Some("uri".into()),
                                ..ArgCase::default()
                            }),
                            ArgCase {
                                arg: Some(0),
                                param: Some("database".into()),
                                sqlite_database: Some(sqlite::SqliteOpens::Disk),
                                uri: Some("uri".into()),
                                return_type: Some(SQLITE3_FILE.into()),
                                emits: Some(Emits::Always),
                                ..ArgCase::default()
                            },
                        ]
                    },
                    returning(
                        "sqlite3.Connection",
                        entry(&[BlockingDb, UnpooledClientAlloc]),
                    ),
                ),
            ),
            // The connections of an in-memory database and of one named by a parameter.
            (
                [
                    with_prefix(SQLITE3_MEMORY, SQLITE3_EXECUTES),
                    with_prefix(&format!("{SQLITE3_MEMORY}.cursor()"), SQLITE3_EXECUTES),
                ]
                .concat(),
                returning(&format!("{SQLITE3_MEMORY}.cursor()"), entry(&[DbQuery])),
            ),
            (
                s(&[&format!("{SQLITE3_MEMORY}.cursor")]),
                returning(&format!("{SQLITE3_MEMORY}.cursor()"), entry(&[])),
            ),
            (
                [
                    with_prefix(SQLITE3_FILE, SQLITE3_EXECUTES),
                    with_prefix(&format!("{SQLITE3_FILE}.cursor()"), SQLITE3_EXECUTES),
                ]
                .concat(),
                returning(
                    &format!("{SQLITE3_FILE}.cursor()"),
                    entry(&[BlockingDb, DbQuery]),
                ),
            ),
            (
                s(&[&format!("{SQLITE3_FILE}.cursor")]),
                returning(&format!("{SQLITE3_FILE}.cursor()"), entry(&[])),
            ),
            (
                [
                    with_prefix(SQLITE3_FILE, COMMIT_ROLLBACK),
                    with_prefix(
                        &format!("{SQLITE3_FILE}.cursor()"),
                        &["fetchone", "fetchmany", "fetchall"],
                    ),
                ]
                .concat(),
                entry(&[BlockingDb]),
            ),
            (
                s(&["sqlite3.Connection.cursor"]),
                returning("sqlite3.Cursor", entry(&[])),
            ),
            (
                [
                    with_prefix("sqlite3.Connection", SQLITE3_EXECUTES),
                    with_prefix("sqlite3.Cursor", SQLITE3_EXECUTES),
                ]
                .concat(),
                returning("sqlite3.Cursor", entry(&[BlockingDb, DbQuery])),
            ),
            (
                // Reading further rows of an executed statement is not a new query.
                [
                    with_prefix("sqlite3.Connection", COMMIT_ROLLBACK),
                    with_prefix("sqlite3.Cursor", &["fetchone", "fetchmany", "fetchall"]),
                ]
                .concat(),
                entry(&[BlockingDb]),
            ),
        ]
    }

    fn http_clients() -> Vec<(Vec<String>, EcosystemEntry)> {
        let transport = |classes: &[&str], return_type: &str| ArgCase {
            param: Some("transport".into()),
            instance_of: s(classes),
            return_type: Some(return_type.into()),
            ..ArgCase::default()
        };
        vec![
            (
                [
                    s(&["httpx.stream"]),
                    with_prefix("requests", VERBS8),
                    with_prefix("httpx", VERBS8),
                ]
                .concat(),
                entry(&[BlockingNet, UnpooledClientAlloc]),
            ),
            // A `data:` URL is decoded in memory.
            (
                s(&["urllib.request.urlopen"]),
                with_cases(
                    vec![ArgCase {
                        arg: Some(0),
                        param: Some("url".into()),
                        prefix: s(&["data:"]),
                        effects: Some(Vec::new()),
                        ..ArgCase::default()
                    }],
                    entry(&[BlockingNet, UnpooledClientAlloc]),
                ),
            ),
            (
                [
                    with_prefix("requests.Session", VERBS8),
                    s(&["requests.Session.send", "urllib3.request"]),
                    with_prefix("httpx.Client", HTTPX_CLIENT_VERBS),
                    with_prefix("urllib3.PoolManager", &["request", "urlopen"]),
                    with_prefix("urllib3.ProxyManager", &["request", "urlopen"]),
                    with_prefix("urllib3.HTTPConnectionPool", &["request", "urlopen"]),
                    with_prefix("urllib3.HTTPSConnectionPool", &["request", "urlopen"]),
                    s(&[
                        "celery.Celery.send_task",
                        "celery.Task.delay",
                        "celery.Task.apply_async",
                    ]),
                ]
                .concat(),
                entry(&[BlockingNet]),
            ),
            // The names `HTTPAdapter.send` looks up on the adapter while a session sends through
            // it: a store of one replaces what the session's requests run.
            (
                s(&["requests.adapters.HTTPAdapter"]),
                EcosystemEntry {
                    delegates_to: s(&[
                        "add_headers",
                        "build_connection_pool_key_attributes",
                        "build_response",
                        "cert_verify",
                        "get_connection_with_tls_context",
                        "proxy_headers",
                        "proxy_manager_for",
                        "request_url",
                        "send",
                    ]),
                    ..entry(&[])
                },
            ),
            // The names a client's requests look up on an `HTTPTransport` it sends through.
            (
                s(&["httpx.HTTPTransport"]),
                EcosystemEntry {
                    delegates_to: s(&["_pool", "handle_request"]),
                    ..entry(&[])
                },
            ),
            // Mounting an adapter gives the session's requests of its prefix to it. The library's
            // own `HTTPAdapter` keeps what they wait on.
            (
                s(&["requests.Session.mount"]),
                EcosystemEntry {
                    sets_receiver_state: Some(vec![ArgCase {
                        arg: Some(1),
                        param: Some("adapter".into()),
                        instance_of: s(&["requests.adapters.HTTPAdapter"]),
                        ..ArgCase::default()
                    }]),
                    params: s(&["prefix", "adapter"]),
                    ..entry(&[])
                },
            ),
            (
                // Constructors that do no I/O until the client is used.
                s(&[
                    "requests.Session",
                    "urllib3.PoolManager",
                    "urllib3.ProxyManager",
                    "urllib3.HTTPConnectionPool",
                    "urllib3.HTTPSConnectionPool",
                    "boto3.client",
                    "boto3.resource",
                    "redis.Redis",
                    "redis.StrictRedis",
                    "redis.ConnectionPool",
                    "redis.BlockingConnectionPool",
                    "redis.ConnectionPool.from_url",
                    "redis.BlockingConnectionPool.from_url",
                    "psycopg_pool.ConnectionPool",
                    "google.genai.Client",
                ]),
                entry(&[UnpooledClientAlloc]),
            ),
            (
                s(&["httpx.Client"]),
                with_cases(
                    vec![
                        ArgCase {
                            param: Some("mounts".into()),
                            passed: true,
                            return_type: Some(HTTPX_OTHER_TRANSPORT.into()),
                            ..ArgCase::default()
                        },
                        transport(&["httpx.HTTPTransport"], "httpx.Client"),
                        ArgCase {
                            param: Some("proxy".into()),
                            nonempty: true,
                            also: Some(Box::new(ArgCase {
                                return_type: None,
                                ..transport(HTTPX_LOCAL_CLASSES, "")
                            })),
                            return_type: Some("httpx.Client".into()),
                            ..ArgCase::default()
                        },
                        ArgCase {
                            param: Some("proxy".into()),
                            passed: true,
                            also: Some(Box::new(ArgCase {
                                return_type: None,
                                ..transport(HTTPX_LOCAL_CLASSES, "")
                            })),
                            return_type: Some(HTTPX_OTHER_TRANSPORT.into()),
                            ..ArgCase::default()
                        },
                        transport(HTTPX_LOCAL_CLASSES, HTTPX_LOCAL_TRANSPORT),
                        ArgCase {
                            passed: true,
                            ..transport(&[], HTTPX_OTHER_TRANSPORT)
                        },
                    ],
                    entry(&[UnpooledClientAlloc]),
                ),
            ),
            (
                with_prefix(HTTPX_LOCAL_TRANSPORT, HTTPX_CLIENT_VERBS),
                entry(&[]),
            ),
            (
                with_prefix(HTTPX_OTHER_TRANSPORT, HTTPX_CLIENT_VERBS),
                entry(&[BlockingNet]),
            ),
            (
                s(&["openai.OpenAI", "openai.AzureOpenAI", "anthropic.Anthropic"]),
                with_cases(vec![shared_http_client()], entry(&[UnpooledClientAlloc])),
            ),
            (
                // `connect=True` (the default) resolves a `mongodb+srv://` URI at once.
                s(&["pymongo.MongoClient"]),
                with_cases(
                    vec![
                        ArgCase {
                            arg: Some(4),
                            param: Some("connect".into()),
                            equals: Some(ArgLiteral::Bool(false)),
                            effects: Some(vec![UnpooledClientAlloc]),
                            ..ArgCase::default()
                        },
                        ArgCase {
                            arg: Some(0),
                            param: Some("host".into()),
                            prefix: s(&["mongodb+srv://"]),
                            effects: Some(vec![BlockingNet, UnpooledClientAlloc]),
                            ..ArgCase::default()
                        },
                    ],
                    entry(&[UnpooledClientAlloc]),
                ),
            ),
            (
                s(&["requests.session"]),
                returning("requests.Session", entry(&[UnpooledClientAlloc])),
            ),
            (
                s(&["urllib3.connection_from_url"]),
                returning("urllib3.HTTPConnectionPool", entry(&[UnpooledClientAlloc])),
            ),
            (
                s(&[
                    "httpx.AsyncClient",
                    "aiohttp.ClientSession",
                    "aiohttp.request",
                    "redis.asyncio.Redis",
                    "redis.asyncio.ConnectionPool",
                    "redis.asyncio.BlockingConnectionPool",
                    "redis.asyncio.ConnectionPool.from_url",
                    "redis.asyncio.BlockingConnectionPool.from_url",
                    "pymongo.AsyncMongoClient",
                    "psycopg_pool.AsyncConnectionPool",
                    "motor.motor_asyncio.AsyncIOMotorClient",
                ]),
                async_safe(entry(&[UnpooledClientAlloc])),
            ),
            (
                s(&[
                    "openai.AsyncOpenAI",
                    "openai.AsyncAzureOpenAI",
                    "anthropic.AsyncAnthropic",
                ]),
                async_safe(with_cases(
                    vec![shared_http_client()],
                    entry(&[UnpooledClientAlloc]),
                )),
            ),
            (
                [
                    with_prefix("httpx.AsyncClient", HTTPX_CLIENT_VERBS),
                    with_prefix("aiohttp.ClientSession", VERBS8),
                    s(&["redis.asyncio.Redis.scan"]),
                ]
                .concat(),
                async_safe(entry(&[])),
            ),
        ]
    }

    fn boto3_clients() -> Vec<(Vec<String>, EcosystemEntry)> {
        vec![
            (
                s(&["boto3.Session.client"]),
                returning("boto3.client", entry(&[UnpooledClientAlloc])),
            ),
            (
                s(&["boto3.Session.resource"]),
                returning("boto3.resource", entry(&[UnpooledClientAlloc])),
            ),
            (
                [
                    with_prefix("boto3.client", BOTO3_CLIENT_CALLS),
                    with_prefix(
                        "boto3.resource.Bucket",
                        &[
                            "put_object",
                            "upload_file",
                            "download_file",
                            "upload_fileobj",
                            "download_fileobj",
                        ],
                    ),
                    with_prefix(
                        "boto3.resource.Object",
                        &[
                            "get",
                            "put",
                            "delete",
                            "load",
                            "upload_file",
                            "download_file",
                        ],
                    ),
                    with_prefix("boto3.resource.Table", &["query", "scan"]),
                ]
                .concat(),
                entry(&[BlockingNet]),
            ),
            (
                [
                    with_prefix("boto3.client", DYNAMODB_ITEM_CALLS),
                    with_prefix("boto3.resource.Table", DYNAMODB_ITEM_CALLS),
                ]
                .concat(),
                entry(&[BlockingNet, DbQuery]),
            ),
        ]
    }

    fn sync_databases() -> Vec<(Vec<String>, EcosystemEntry)> {
        vec![
            (
                [
                    with_prefix("sqlalchemy.engine.Connection", SA_CONNECTION_QUERIES),
                    with_prefix("sqlalchemy.orm.Session", SA_SESSION_QUERIES),
                    with_prefix("sqlalchemy.orm.Query", SA_QUERY_RUNS),
                    with_prefix("sqlmodel.Session", SQLMODEL_SESSION_QUERIES),
                    s(&["psycopg.Cursor.executemany"]),
                    with_prefix("psycopg2.extensions.cursor", DBAPI_EXECUTES),
                    with_prefix("pymysql.cursors.Cursor", DBAPI_EXECUTES),
                    with_prefix("django.db.backends.utils.CursorWrapper", DBAPI_EXECUTES),
                    with_prefix(DJANGO_QUERYSET, QUERYSET_RUNS),
                    with_prefix(DJANGO_MANAGER, &manager_runs()),
                    s(&[
                        "redis.client.Pipeline.execute",
                        "redis.client.Pipeline.watch",
                    ]),
                    with_prefix("redis.Redis", REDIS_COMMANDS),
                    s(&["pymongo.database.Database.command"]),
                    with_prefix("pymongo.collection.Collection", MONGO_COLLECTION_OPS),
                    with_prefix("pandas", &["read_sql", "read_sql_query", "read_sql_table"]),
                ]
                .concat(),
                entry(&[BlockingDb, DbQuery]),
            ),
            (
                [
                    with_prefix("sqlalchemy.engine.Connection", COMMIT_ROLLBACK),
                    with_prefix("psycopg.Connection", COMMIT_ROLLBACK),
                    with_prefix("psycopg2.extensions.connection", COMMIT_ROLLBACK),
                    with_prefix("pymysql.connections.Connection", COMMIT_ROLLBACK),
                    // Connects a `defer_connect=True` connection.
                    s(&["pymysql.connections.Connection.connect"]),
                    // A cursor loop or a bulk API by design: blocking, but no N+1 query.
                    s(&["redis.Redis.scan", "pandas.DataFrame.to_sql"]),
                    with_prefix(DJANGO_QUERYSET, QUERYSET_BULK),
                    with_prefix(DJANGO_MANAGER, QUERYSET_BULK),
                    with_prefix("pymongo.collection.Collection", MONGO_BULK),
                ]
                .concat(),
                entry(&[BlockingDb]),
            ),
            (
                s(&["sqlalchemy.create_engine", "sqlmodel.create_engine"]),
                returning("sqlalchemy.engine.Engine", entry(&[UnpooledClientAlloc])),
            ),
            (
                s(&["sqlalchemy.engine.Engine.connect"]),
                returning("sqlalchemy.engine.Connection", entry(&[BlockingDb])),
            ),
            (
                s(&["sqlalchemy.engine.Engine.begin"]),
                EcosystemEntry {
                    sync_lock_or_tx: true,
                    ..returning("sqlalchemy.engine.Connection", entry(&[BlockingDb]))
                },
            ),
            (
                // Its sessions stay untyped: `class_=AsyncSession` would make them async.
                s(&["sqlalchemy.orm.sessionmaker"]),
                returning("sqlalchemy.orm.sessionmaker", entry(&[])),
            ),
            (
                // Lazy: they only build a `Query`, which runs when executed or iterated.
                [
                    s(&["sqlalchemy.orm.Session.query"]),
                    with_prefix("sqlalchemy.orm.Query", SA_QUERY_BUILDERS),
                ]
                .concat(),
                returning("sqlalchemy.orm.Query", entry(&[])),
            ),
            (
                s(&["psycopg.connect", "psycopg.Connection.connect"]),
                returning(
                    "psycopg.Connection",
                    entry(&[BlockingDb, UnpooledClientAlloc]),
                ),
            ),
            (
                s(&["psycopg.Connection.cursor"]),
                with_cases(
                    vec![named_cursor("psycopg.ServerCursor")],
                    returning("psycopg.Cursor", entry(&[])),
                ),
            ),
            (
                s(&["psycopg.ServerCursor.execute"]),
                returning("psycopg.ServerCursor", entry(&[BlockingDb, DbQuery])),
            ),
            (
                s(&["psycopg.ServerCursor.executemany"]),
                entry(&[BlockingDb, DbQuery]),
            ),
            (
                // Each fetch sends `FETCH` for rows of the declared statement.
                with_prefix(
                    "psycopg.ServerCursor",
                    &["fetchone", "fetchmany", "fetchall", "scroll", "__iter__"],
                ),
                entry(&[BlockingDb]),
            ),
            (
                // A new cursor, or the cursor itself, holding the result.
                s(&["psycopg.Connection.execute", "psycopg.Cursor.execute"]),
                returning("psycopg.Cursor", entry(&[BlockingDb, DbQuery])),
            ),
            (
                s(&["psycopg_pool.ConnectionPool.connection"]),
                returning("psycopg.Connection", entry(&[BlockingDb])),
            ),
            (
                s(&["psycopg2.connect"]),
                returning(
                    "psycopg2.extensions.connection",
                    entry(&[BlockingDb, UnpooledClientAlloc]),
                ),
            ),
            (
                s(&["psycopg2.extensions.connection.cursor"]),
                returning("psycopg2.extensions.cursor", entry(&[])),
            ),
            (
                s(&["pymysql.connect"]),
                with_cases(
                    vec![ArgCase {
                        param: Some("defer_connect".into()),
                        equals: Some(ArgLiteral::Bool(true)),
                        effects: Some(vec![UnpooledClientAlloc]),
                        ..ArgCase::default()
                    }],
                    returning(
                        "pymysql.connections.Connection",
                        entry(&[BlockingDb, UnpooledClientAlloc]),
                    ),
                ),
            ),
            (
                s(&["pymysql.connections.Connection.cursor"]),
                returning("pymysql.cursors.Cursor", entry(&[])),
            ),
            (
                s(&["django.db.connection.cursor"]),
                returning(
                    "django.db.backends.utils.CursorWrapper",
                    entry(&[BlockingDb]),
                ),
            ),
            (
                // Lazy: they only build another QuerySet.
                with_prefix_all(
                    &[DJANGO_QUERYSET, DJANGO_MANAGER],
                    &["filter", "exclude", "all", "order_by"],
                ),
                returning(DJANGO_QUERYSET, entry(&[])),
            ),
            (
                s(&["django.db.models.Model"]),
                EcosystemEntry {
                    plain_attributes_except: Some(vec!["pk".to_owned()]),
                    effect_methods: [
                        "save",
                        "save_base",
                        "_save_parents",
                        "_save_table",
                        "_do_insert",
                        "_do_update",
                        "_prepare_related_fields_for_save",
                        "_get_pk_val",
                        "_is_pk_set",
                        "_assign_returned_values",
                        "_parse_save_params",
                        "_validate_force_insert",
                        "get_deferred_fields",
                    ]
                    .map(str::to_owned)
                    .to_vec(),
                    ..entry(&[])
                },
            ),
            (
                s(&[DJANGO_QUERYSET]),
                EcosystemEntry {
                    aliases: vec!["django.db.models.QuerySet".to_owned()],
                    delegates_to: QUERYSET_READS.iter().map(|n| (*n).to_owned()).collect(),
                    ..entry(&[])
                },
            ),
            (
                s(&[DJANGO_MANAGER]),
                EcosystemEntry {
                    aliases: vec!["django.db.models.manager.Manager".to_owned()],
                    delegates_to: [
                        "__init__",
                        "get_queryset",
                        "_queryset_class",
                        "model",
                        "_db",
                        "_hints",
                    ]
                    .map(str::to_owned)
                    .to_vec(),
                    ..entry(&[])
                },
            ),
            (
                s(&["redis.from_url", "redis.Redis.from_url"]),
                returning("redis.Redis", entry(&[UnpooledClientAlloc])),
            ),
            (
                // Only buffers commands until `execute()`; a buffered command returns the pipeline.
                [
                    s(&["redis.Redis.pipeline"]),
                    with_prefix("redis.client.Pipeline", REDIS_COMMANDS),
                ]
                .concat(),
                returning("redis.client.Pipeline", entry(&[])),
            ),
            (
                with_prefix(
                    "pymongo.MongoClient",
                    &["get_database", "get_default_database"],
                ),
                returning("pymongo.database.Database", entry(&[])),
            ),
            (
                s(&["pymongo.database.Database.get_collection"]),
                returning("pymongo.collection.Collection", entry(&[])),
            ),
            // An in-process database that may be in memory: its statements wait on nothing known.
            (
                s(&["duckdb.connect"]),
                returning("duckdb.DuckDBPyConnection", entry(&[UnpooledClientAlloc])),
            ),
            (
                s(&["duckdb.DuckDBPyConnection.execute", "duckdb.execute"]),
                returning("duckdb.DuckDBPyConnection", entry(&[DbQuery])),
            ),
            (
                s(&["duckdb.DuckDBPyConnection.cursor"]),
                returning("duckdb.DuckDBPyConnection", entry(&[])),
            ),
        ]
    }

    fn async_databases() -> Vec<(Vec<String>, EcosystemEntry)> {
        let async_queryset_runs: Vec<String> = QUERYSET_RUNS
            .iter()
            .map(|m| format!("{DJANGO_QUERYSET}.a{m}"))
            .chain(
                manager_runs()
                    .iter()
                    .map(|m| format!("{DJANGO_MANAGER}.a{m}")),
            )
            .collect();
        vec![
            (
                [
                    with_prefix(
                        "sqlalchemy.ext.asyncio.AsyncConnection",
                        SA_CONNECTION_QUERIES,
                    ),
                    s(&["sqlalchemy.ext.asyncio.AsyncConnection.stream"]),
                    s(&["psycopg.AsyncCursor.executemany"]),
                    async_queryset_runs,
                    s(&[
                        "redis.asyncio.client.Pipeline.execute",
                        "redis.asyncio.client.Pipeline.watch",
                    ]),
                    with_prefix("redis.asyncio.Redis", REDIS_COMMANDS),
                    s(&["pymongo.asynchronous.database.AsyncDatabase.command"]),
                    with_prefix(
                        "pymongo.asynchronous.collection.AsyncCollection",
                        MONGO_COLLECTION_OPS,
                    ),
                ]
                .concat(),
                async_safe(entry(&[DbQuery])),
            ),
            (
                [
                    [DJANGO_QUERYSET, DJANGO_MANAGER]
                        .iter()
                        .flat_map(|c| QUERYSET_BULK.iter().map(move |m| format!("{c}.a{m}")))
                        .collect(),
                    with_prefix(
                        "pymongo.asynchronous.collection.AsyncCollection",
                        MONGO_BULK,
                    ),
                ]
                .concat(),
                async_safe(entry(&[])),
            ),
            (
                [
                    with_prefix(
                        "sqlalchemy.ext.asyncio.AsyncSession",
                        SA_ASYNC_SESSION_QUERIES,
                    ),
                    with_prefix(
                        "sqlmodel.ext.asyncio.session.AsyncSession",
                        SQLMODEL_SESSION_QUERIES,
                    ),
                ]
                .concat()
                .into_iter()
                .filter(|q| !q.ends_with(".commit"))
                .collect(),
                one_at_a_time(OneAtATime::WhenUnbound, async_safe(entry(&[DbQuery]))),
            ),
            (
                with_prefix_all(ASYNC_SESSIONS, &["commit"]),
                one_at_a_time(OneAtATime::Unbinds, async_safe(entry(&[DbQuery]))),
            ),
            (
                with_prefix_all(ASYNC_SESSIONS, &["rollback", "close"]),
                one_at_a_time(OneAtATime::Unbinds, async_safe(entry(&[]))),
            ),
            (
                // `fn(sync_session, *args)` runs on the loop's thread through a greenlet.
                s(&["sqlalchemy.ext.asyncio.AsyncConnection.run_sync"]),
                EcosystemEntry {
                    sync_facade_arg: Some(0),
                    ..async_safe(entry(&[]))
                },
            ),
            (
                with_prefix_all(ASYNC_SESSIONS, &["run_sync"]),
                EcosystemEntry {
                    sync_facade_arg: Some(0),
                    ..one_at_a_time(OneAtATime::WhenUnbound, async_safe(entry(&[])))
                },
            ),
            (
                s(&["sqlalchemy.ext.asyncio.create_async_engine"]),
                async_safe(returning(
                    "sqlalchemy.ext.asyncio.AsyncEngine",
                    entry(&[UnpooledClientAlloc]),
                )),
            ),
            (
                with_prefix("sqlalchemy.ext.asyncio.AsyncEngine", &["connect", "begin"]),
                async_safe(returning(
                    "sqlalchemy.ext.asyncio.AsyncConnection",
                    entry(&[]),
                )),
            ),
            (
                s(&["sqlalchemy.ext.asyncio.async_sessionmaker"]),
                async_safe(returning(
                    "sqlalchemy.ext.asyncio.async_sessionmaker",
                    entry(&[]),
                )),
            ),
            (
                with_prefix(
                    "sqlalchemy.ext.asyncio.async_sessionmaker",
                    &["__call__", "begin"],
                ),
                async_safe(returning("sqlalchemy.ext.asyncio.AsyncSession", entry(&[]))),
            ),
            (
                s(&["psycopg.AsyncConnection.connect"]),
                async_safe(returning(
                    "psycopg.AsyncConnection",
                    entry(&[UnpooledClientAlloc]),
                )),
            ),
            (
                s(&["psycopg.AsyncConnection.cursor"]),
                with_cases(
                    vec![named_cursor("psycopg.AsyncServerCursor")],
                    async_safe(returning("psycopg.AsyncCursor", entry(&[]))),
                ),
            ),
            (
                s(&["psycopg.AsyncServerCursor.execute"]),
                async_safe(returning("psycopg.AsyncServerCursor", entry(&[DbQuery]))),
            ),
            (
                s(&["psycopg.AsyncServerCursor.executemany"]),
                async_safe(entry(&[DbQuery])),
            ),
            (
                s(&[
                    "psycopg.AsyncConnection.execute",
                    "psycopg.AsyncCursor.execute",
                ]),
                async_safe(returning("psycopg.AsyncCursor", entry(&[DbQuery]))),
            ),
            (
                s(&["psycopg_pool.AsyncConnectionPool.connection"]),
                async_safe(returning("psycopg.AsyncConnection", entry(&[]))),
            ),
            (
                s(&["redis.asyncio.from_url", "redis.asyncio.Redis.from_url"]),
                async_safe(returning(
                    "redis.asyncio.Redis",
                    entry(&[UnpooledClientAlloc]),
                )),
            ),
            (
                [
                    s(&["redis.asyncio.Redis.pipeline"]),
                    with_prefix("redis.asyncio.client.Pipeline", REDIS_COMMANDS),
                ]
                .concat(),
                async_safe(returning("redis.asyncio.client.Pipeline", entry(&[]))),
            ),
            (
                with_prefix(
                    "pymongo.AsyncMongoClient",
                    &["get_database", "get_default_database"],
                ),
                async_safe(returning(
                    "pymongo.asynchronous.database.AsyncDatabase",
                    entry(&[]),
                )),
            ),
            (
                s(&["pymongo.asynchronous.database.AsyncDatabase.get_collection"]),
                async_safe(returning(
                    "pymongo.asynchronous.collection.AsyncCollection",
                    entry(&[]),
                )),
            ),
            (
                s(&["asyncpg.create_pool"]),
                async_safe(returning("asyncpg.Pool", entry(&[UnpooledClientAlloc]))),
            ),
            (
                // Each query checks a connection out for itself: tasks may share the pool.
                with_prefix_all(ASYNCPG_POOLS, ASYNCPG_QUERIES),
                async_safe(entry(&[DbQuery])),
            ),
            (
                with_prefix_all(ASYNCPG_POOLS, ASYNCPG_BULK),
                async_safe(entry(&[])),
            ),
            (
                with_prefix_all(ASYNCPG_POOLS, &["acquire"]),
                async_safe(returning("asyncpg.Connection", entry(&[]))),
            ),
            (
                with_prefix(
                    &format!("{MOTOR}.AsyncIOMotorClient"),
                    &["get_database", "get_default_database", "__getitem__"],
                ),
                async_safe(returning(
                    &format!("{MOTOR}.AsyncIOMotorDatabase"),
                    entry(&[]),
                )),
            ),
            (
                with_prefix(
                    &format!("{MOTOR}.AsyncIOMotorDatabase"),
                    &["get_collection", "__getitem__"],
                ),
                async_safe(returning(
                    &format!("{MOTOR}.AsyncIOMotorCollection"),
                    entry(&[]),
                )),
            ),
            (
                [
                    s(&[&format!("{MOTOR}.AsyncIOMotorDatabase.command")]),
                    with_prefix(
                        &format!("{MOTOR}.AsyncIOMotorCollection"),
                        &MONGO_COLLECTION_OPS
                            .iter()
                            .copied()
                            .filter(|m| *m != "aggregate")
                            .collect::<Vec<_>>(),
                    ),
                ]
                .concat(),
                async_safe(entry(&[DbQuery])),
            ),
            (
                with_prefix(&format!("{MOTOR}.AsyncIOMotorCollection"), MONGO_BULK),
                async_safe(entry(&[])),
            ),
        ]
    }

    /// Zip archives over a path or a buffer, curl_cffi and Playwright by API, anyio's memory
    /// streams and process handles, loguru and rich as logging, and pydantic's dumps.
    fn argument_and_api_leaves() -> Vec<(Vec<String>, EcosystemEntry)> {
        const VERBS: &[&str] = &[
            "get", "post", "put", "delete", "patch", "head", "options", "request",
        ];
        const LOG_LEVELS: &[&str] = &[
            "trace",
            "debug",
            "info",
            "success",
            "warning",
            "error",
            "critical",
            "exception",
            "log",
        ];
        let excluded = EcosystemEntry {
            excluded: true,
            ..entry(&[])
        };
        let in_memory = |param: &str, classes: &[&str], return_type: Option<&str>| ArgCase {
            arg: Some(0),
            param: Some(param.into()),
            instance_of: s(classes),
            effects: Some(Vec::new()),
            return_type: return_type.map(Into::into),
            ..ArgCase::default()
        };
        let zip_members = ["read", "open", "writestr", "testzip"];
        let zip_disk = ["extract", "extractall", "write"];
        let mut out = vec![
            (
                s(&["zipfile.ZipFile"]),
                EcosystemEntry {
                    cases: [in_memory("file", &["io.BytesIO"], Some(ZIP_BUFFER))]
                        .into_iter()
                        .chain(path_cases(0, "file", Some(ZIP_PATH)))
                        .collect(),
                    exit_suppresses: Some(false),
                    ..entry(&[BlockingFs])
                },
            ),
            (
                with_prefix("zipfile.ZipFile", &["open", "writestr", "testzip"]),
                entry(&[BlockingFs]),
            ),
            (
                s(&["zipfile.ZipFile.read"]),
                returning("builtins.bytes", entry(&[BlockingFs])),
            ),
            (
                with_prefix("zipfile.ZipFile", &zip_disk),
                entry(&[BlockingFs]),
            ),
            (
                with_prefix("curl_cffi.requests", VERBS),
                entry(&[BlockingNet, UnpooledClientAlloc]),
            ),
            (
                s(&["curl_cffi.requests.Session"]),
                EcosystemEntry {
                    exit_suppresses: Some(false),
                    ..entry(&[UnpooledClientAlloc])
                },
            ),
            (
                with_prefix("curl_cffi.requests.Session", VERBS),
                entry(&[BlockingNet]),
            ),
            (
                s(&["curl_cffi.requests.AsyncSession"]),
                EcosystemEntry {
                    exit_suppresses: Some(false),
                    ..async_safe(entry(&[UnpooledClientAlloc]))
                },
            ),
            (
                with_prefix("curl_cffi.requests.AsyncSession", VERBS),
                async_safe(entry(&[])),
            ),
            (
                s(&[
                    "anyio.create_memory_object_stream",
                    "anyio.streams.memory.MemoryObjectSendStream.send_nowait",
                    "anyio.streams.memory.MemoryObjectSendStream.close",
                    "anyio.streams.memory.MemoryObjectReceiveStream.receive_nowait",
                    "anyio.streams.memory.MemoryObjectReceiveStream.close",
                    "anyio.abc.Process.terminate",
                    "anyio.abc.Process.kill",
                    "anyio.abc.Process.send_signal",
                ]),
                entry(&[]),
            ),
            (
                s(&["anyio.streams.memory.MemoryObjectSendStream.clone"]),
                returning("anyio.streams.memory.MemoryObjectSendStream", entry(&[])),
            ),
            (
                s(&["anyio.streams.memory.MemoryObjectReceiveStream.clone"]),
                returning("anyio.streams.memory.MemoryObjectReceiveStream", entry(&[])),
            ),
            (
                with_prefix("rich", &["print", "print_json"]),
                excluded.clone(),
            ),
            (
                with_prefix(
                    "rich.console.Console",
                    &["print", "log", "print_json", "rule", "out"],
                ),
                excluded.clone(),
            ),
            (
                with_prefix(
                    "rich.console.Console",
                    &["save_html", "save_text", "save_svg"],
                ),
                entry(&[BlockingFs]),
            ),
            (
                s(&["pydantic.BaseModel.model_dump"]),
                returning("builtins.dict", entry(&[])),
            ),
            (
                s(&["pydantic.BaseModel.model_dump_json"]),
                returning("builtins.str", entry(&[])),
            ),
        ];
        // The members of the archives over a buffer and over a path are the archive's, under
        // their own names.
        for method in zip_members.into_iter().chain(zip_disk) {
            for (class, in_memory) in [(ZIP_BUFFER, true), (ZIP_PATH, false)] {
                let effects: &[ExecEffectKind] = if in_memory && !zip_disk.contains(&method) {
                    &[]
                } else {
                    &[BlockingFs]
                };
                let e = EcosystemEntry {
                    return_type: (method == "read").then(|| "builtins.bytes".into()),
                    ..entry(effects)
                };
                out.push((vec![format!("{class}.{method}")], e));
            }
        }
        for logger in ["loguru.logger", "loguru._logger.Logger"] {
            out.push((with_prefix(logger, LOG_LEVELS), excluded.clone()));
            out.push((
                with_prefix(logger, &["bind", "opt", "patch"]),
                returning("loguru._logger.Logger", entry(&[])),
            ));
            let streams = [
                "typing.TextIO",
                "io.TextIOWrapper",
                "io.StringIO",
                "logging.Handler",
                "logging.StreamHandler",
            ];
            out.push((
                s(&[&format!("{logger}.add")]),
                EcosystemEntry {
                    cases: [in_memory("sink", &streams, None)]
                        .into_iter()
                        .chain(path_cases(0, "sink", None))
                        .collect(),
                    ..entry(&[BlockingFs])
                },
            ));
        }
        for (api, waits) in [("sync_api", true), ("async_api", false)] {
            let call = |effects: &[ExecEffectKind]| {
                if waits {
                    entry(effects)
                } else {
                    async_safe(entry(&[]))
                }
            };
            let class = |name: &str| format!("playwright.{api}.{name}");
            let manager = class("_context_manager.PlaywrightContextManager");
            let enter = if waits { "__enter__" } else { "__aenter__" };
            let start = if waits {
                "sync_playwright"
            } else {
                "async_playwright"
            };
            out.push((s(&[&class(start)]), returning(&manager, entry(&[]))));
            out.push((
                with_prefix(&manager, &[enter, "start"]),
                returning(&class("Playwright"), call(&[BlockingSubprocess])),
            ));
            for (method, result) in [
                ("BrowserType.launch", "Browser"),
                ("BrowserType.connect", "Browser"),
                ("BrowserType.launch_persistent_context", "BrowserContext"),
                ("Browser.new_context", "BrowserContext"),
                ("Browser.new_page", "Page"),
                ("BrowserContext.new_page", "Page"),
            ] {
                out.push((
                    s(&[&class(method)]),
                    returning(&class(result), call(&[BlockingSubprocess])),
                ));
            }
            let waiting = [
                "Playwright.stop",
                "Browser.close",
                "BrowserContext.close",
                "Page.goto",
                "Page.reload",
                "Page.set_content",
                "Page.content",
                "Page.title",
                "Page.click",
                "Page.fill",
                "Page.evaluate",
                "Page.screenshot",
                "Page.wait_for_selector",
                "Page.wait_for_load_state",
                "Page.close",
                "Locator.click",
                "Locator.fill",
                "Locator.text_content",
                "Locator.inner_text",
                "Locator.count",
                "Locator.wait_for",
            ];
            out.push((
                waiting.iter().map(|m| class(m)).collect(),
                call(&[BlockingSubprocess]),
            ));
            out.push((s(&[&class("Page.wait_for_timeout")]), call(&[Sleep])));
            out.push((
                s(&[&class("Page.locator")]),
                returning(&class("Locator"), entry(&[])),
            ));
        }
        out
    }

    fn data_libraries() -> Vec<(Vec<String>, EcosystemEntry)> {
        // polars downloads an `http(s)://` source itself; other URL schemes are not listed.
        let polars_url = ArgCase {
            prefix: s(&["http://", "https://"]),
            ..source_case("source", true)
        };
        // Raw `bytes` and in-memory buffers are parsed without I/O.
        let polars_data = ArgCase {
            instance_of: s(&["builtins.bytes", "io.StringIO", "io.BytesIO"]),
            ..source_case("source", false)
        };
        // A connection opened in memory sends the query without waiting; one only annotated as
        // a `sqlite3.Connection` waits only on disk, as `sqlite3` calls do.
        let polars_connection = |class: &str| ArgCase {
            arg: Some(1),
            param: Some("connection".into()),
            instance_of: s(&[class]),
            ..ArgCase::default()
        };
        let buffer = |arg: u8| ArgCase {
            arg: Some(arg),
            param: Some("f".into()),
            instance_of: s(&["io.BytesIO"]),
            effects: Some(Vec::new()),
            ..ArgCase::default()
        };
        vec![
            (
                with_prefix(
                    "polars",
                    &[
                        "read_csv",
                        "read_parquet",
                        "read_json",
                        "read_ndjson",
                        "read_ipc",
                        "read_avro",
                        "read_excel",
                        "read_ods",
                    ],
                ),
                with_cases(vec![polars_url, polars_data], entry(&[BlockingFs])),
            ),
            (
                s(&["polars.read_database"]),
                with_cases(
                    vec![
                        ArgCase {
                            effects: Some(vec![DbQuery]),
                            ..polars_connection("sqlite3.connect(\":memory:\")")
                        },
                        ArgCase {
                            emits: Some(Emits::IfOnDisk),
                            ..polars_connection("sqlite3.Connection")
                        },
                    ],
                    entry(&[BlockingDb, DbQuery]),
                ),
            ),
            (
                s(&["polars.read_database_uri"]),
                entry(&[BlockingDb, DbQuery]),
            ),
            (
                s(&["polars.DataFrame.write_database"]),
                entry(&[BlockingDb]),
            ),
            (
                s(&["torch.load"]),
                with_cases(
                    [buffer(0)]
                        .into_iter()
                        .chain(path_cases(0, "f", None))
                        .collect(),
                    entry(&[BlockingFs]),
                ),
            ),
            (
                s(&["torch.save"]),
                with_cases(
                    [buffer(1)]
                        .into_iter()
                        .chain(path_cases(1, "f", None))
                        .collect(),
                    entry(&[BlockingFs]),
                ),
            ),
            (
                // Local paths only.
                with_prefix("pandas", &["read_hdf", "read_spss"]),
                entry(&[BlockingFs]),
            ),
            (
                s(&["pandas.read_sas"]),
                with_cases(
                    [
                        source_case("filepath_or_buffer", true),
                        source_case("filepath_or_buffer", false),
                    ]
                    .into_iter()
                    .chain(local_path_cases(0, "filepath_or_buffer"))
                    .collect(),
                    entry(&[BlockingFs]),
                ),
            ),
            (
                [
                    s(&["pandas.concat"]),
                    // The subscript is the call.
                    s(&["numpy.r_.__getitem__", "numpy.c_.__getitem__"]),
                    with_prefix(
                        "numpy",
                        &[
                            "vstack",
                            "hstack",
                            "dstack",
                            "column_stack",
                            "concatenate",
                            "append",
                            "insert",
                        ],
                    ),
                    with_prefix(
                        "torch",
                        &[
                            "cat",
                            "concat",
                            "concatenate",
                            "vstack",
                            "hstack",
                            "dstack",
                            "column_stack",
                            "row_stack",
                        ],
                    ),
                ]
                .concat(),
                entry(&[QuadraticRealloc]),
            ),
            // No effect: what DATA101 reads of its result (`drops_items_of`).
            (s(&["numpy.delete"]), entry(&[])),
        ]
    }

    fn locks_and_transactions() -> Vec<(Vec<String>, EcosystemEntry)> {
        vec![
            (
                // `sqlalchemy.engine.Engine.begin` (`sync_databases`) also connects and types its result.
                [LOCK_CLASSES, TRANSACTION_STARTERS]
                    .concat()
                    .iter()
                    .filter(|n| {
                        **n != "sqlalchemy.engine.Engine.begin"
                            && !SAVEPOINTS.contains(*n)
                            && !NON_REENTRANT_LOCKS.contains(*n)
                    })
                    .map(|n| (*n).to_owned())
                    .collect(),
                EcosystemEntry {
                    sync_lock_or_tx: true,
                    ..entry(&[])
                },
            ),
            (
                s(&["threading.Lock"]),
                EcosystemEntry {
                    sync_lock_or_tx: true,
                    non_reentrant_lock: true,
                    ..entry(&[])
                },
            ),
            (
                s(&["asyncio.Lock", "asyncio.Condition", "multiprocessing.Lock"]),
                EcosystemEntry {
                    non_reentrant_lock: true,
                    ..entry(&[])
                },
            ),
            (
                s(SAVEPOINTS),
                EcosystemEntry {
                    sync_lock_or_tx: true,
                    ..entry(&[BlockingDb])
                },
            ),
        ]
    }

    fn pandas_url_readers() -> Vec<(Vec<String>, EcosystemEntry)> {
        PANDAS_URL_READERS
            .iter()
            .map(|&(reader, param)| {
                (
                    vec![format!("pandas.{reader}")],
                    with_cases(
                        vec![source_case(param, true), source_case(param, false)],
                        entry(&[BlockingFs]),
                    ),
                )
            })
            .collect()
    }

    /// Calls returning an iterator that does the I/O while it is iterated.
    fn lazy_iterators() -> Vec<(Vec<String>, EcosystemEntry)> {
        const CURSOR_BUILDERS: &[&str] = &[
            "sort",
            "limit",
            "skip",
            "batch_size",
            "hint",
            "max_time_ms",
            "max_await_time_ms",
            "where",
            "collation",
            "comment",
            "allow_disk_use",
            "min",
            "max",
            "add_option",
            "remove_option",
            "rewind",
            "clone",
        ];
        const CURSOR_RUNS: &[&str] = &["to_list", "distinct", "explain"];
        let cursor = "pymongo.cursor.Cursor";
        let async_cursor = "pymongo.asynchronous.cursor.AsyncCursor";
        let motor_cursor = format!("{MOTOR}.AsyncIOMotorCursor");
        let motor_command_cursor = format!("{MOTOR}.AsyncIOMotorLatentCommandCursor");
        vec![
            (s(&["os.walk"]), returning("os.walk()", entry(&[]))),
            (
                [
                    s(&["pymongo.collection.Collection.find"]),
                    with_prefix(cursor, CURSOR_BUILDERS),
                ]
                .concat(),
                returning(cursor, entry(&[])),
            ),
            (
                [
                    s(&[&format!("{cursor}.__iter__")]),
                    with_prefix(cursor, CURSOR_RUNS),
                ]
                .concat(),
                entry(&[BlockingDb, DbQuery]),
            ),
            (
                [
                    s(&["pymongo.asynchronous.collection.AsyncCollection.find"]),
                    with_prefix(async_cursor, CURSOR_BUILDERS),
                ]
                .concat(),
                async_safe(returning(async_cursor, entry(&[]))),
            ),
            (
                [
                    s(&[&format!("{async_cursor}.__aiter__")]),
                    with_prefix(async_cursor, CURSOR_RUNS),
                ]
                .concat(),
                async_safe(entry(&[DbQuery])),
            ),
            // Motor's `aggregate()` returns a lazy command cursor, unlike pymongo's async one.
            (
                [
                    s(&[&format!("{MOTOR}.AsyncIOMotorCollection.find")]),
                    with_prefix(&motor_cursor, CURSOR_BUILDERS),
                ]
                .concat(),
                async_safe(returning(&motor_cursor, entry(&[]))),
            ),
            (
                s(&[&format!("{MOTOR}.AsyncIOMotorCollection.aggregate")]),
                async_safe(returning(&motor_command_cursor, entry(&[]))),
            ),
            (
                [
                    s(&[&format!("{motor_cursor}.__aiter__")]),
                    with_prefix(&motor_cursor, CURSOR_RUNS),
                    with_prefix(&motor_command_cursor, &["__aiter__", "to_list"]),
                ]
                .concat(),
                async_safe(entry(&[DbQuery])),
            ),
        ]
    }

    /// Waits on the calling thread, with the arguments that make them return at once.
    fn synchronous_waits() -> Vec<(Vec<String>, EcosystemEntry)> {
        let zero = |arg, param: &str| ArgCase {
            arg: Some(arg),
            param: Some(param.into()),
            equals: Some(ArgLiteral::Int(0)),
            effects: Some(Vec::new()),
            ..ArgCase::default()
        };
        let off = |arg, param: &str| ArgCase {
            equals: Some(ArgLiteral::Bool(false)),
            ..zero(arg, param)
        };
        let waits = |cases: Vec<ArgCase>| with_cases(cases, entry(&[BlockingSync]));
        let queues = ["queue.Queue", "queue.LifoQueue", "queue.PriorityQueue"];
        // A pool's `submit` runs the callable with the arguments after it, its `map` once per
        // item of them, on a worker where the pool runs it.
        let pool = |offloads_to, offloads_per_item| EcosystemEntry {
            offloads_blocking_arg: Some(0),
            offloads_per_item,
            offloads_to,
            ..entry(&[])
        };
        let executors = [
            "concurrent.futures.ThreadPoolExecutor",
            "concurrent.futures.ProcessPoolExecutor",
        ];
        vec![
            (
                LOCK_CLASSES
                    .iter()
                    .map(|c| format!("{c}.acquire"))
                    .collect(),
                waits(vec![off(0, "blocking"), zero(1, "timeout")]),
            ),
            (
                s(&[
                    "threading.Condition.wait",
                    "threading.Event.wait",
                    "threading.Barrier.wait",
                    "threading.Thread.join",
                ]),
                waits(vec![zero(0, "timeout")]),
            ),
            (
                s(&[
                    "concurrent.futures.Future.result",
                    "concurrent.futures.Future.exception",
                ]),
                EcosystemEntry {
                    waits_until_done: true,
                    ..waits(vec![zero(0, "timeout")])
                },
            ),
            (
                s(&["asyncio.wrap_future"]),
                EcosystemEntry {
                    done_when_awaited: Some(0),
                    ..returning("asyncio.Future", entry(&[]))
                },
            ),
            (
                s(&["threading.Condition.wait_for", "concurrent.futures.wait"]),
                waits(vec![zero(1, "timeout")]),
            ),
            (
                [
                    queues.iter().map(|q| format!("{q}.get")).collect(),
                    s(&["queue.SimpleQueue.get"]),
                ]
                .concat(),
                waits(vec![off(0, "block"), zero(1, "timeout")]),
            ),
            (
                queues.iter().map(|q| (*q).to_owned()).collect(),
                EcosystemEntry {
                    bounded_by: Some(ArgSlot {
                        arg: Some(0),
                        param: Some("maxsize".into()),
                    }),
                    ..entry(&[])
                },
            ),
            (
                queues.iter().map(|q| format!("{q}.put")).collect(),
                EcosystemEntry {
                    waits_while_full: true,
                    ..waits(vec![off(1, "block"), zero(2, "timeout")])
                },
            ),
            (
                queues.iter().map(|q| format!("{q}.join")).collect(),
                entry(&[BlockingSync]),
            ),
            (
                executors.iter().map(|e| format!("{e}.shutdown")).collect(),
                waits(vec![off(0, "wait")]),
            ),
            (
                s(&["concurrent.futures.ThreadPoolExecutor.submit"]),
                returning("concurrent.futures.Future", pool(OffloadsTo::Thread, false)),
            ),
            (
                s(&["concurrent.futures.ProcessPoolExecutor.submit"]),
                returning(
                    "concurrent.futures.Future",
                    pool(OffloadsTo::Process, false),
                ),
            ),
            (
                s(&["concurrent.futures.Executor.submit"]),
                pool(OffloadsTo::ThreadOrProcess, false),
            ),
            (
                s(&["concurrent.futures.ThreadPoolExecutor.map"]),
                pool(OffloadsTo::Thread, true),
            ),
            (
                s(&["concurrent.futures.ProcessPoolExecutor.map"]),
                pool(OffloadsTo::Process, true),
            ),
            (
                s(&["concurrent.futures.Executor.map"]),
                pool(OffloadsTo::ThreadOrProcess, true),
            ),
        ]
    }

    /// `EFF106` synchronous locks (instances held by `with`).
    const LOCK_CLASSES: &[&str] = &[
        "threading.Lock",
        "threading.RLock",
        "threading.Semaphore",
        "threading.BoundedSemaphore",
        "threading.Condition",
    ];
    /// `EFF109` locks the holder cannot take again (instances held by `with` / `async with` or
    /// a blocking `acquire()`).
    const NON_REENTRANT_LOCKS: &[&str] = &[
        "threading.Lock",
        "asyncio.Lock",
        "asyncio.Condition",
        "multiprocessing.Lock",
    ];
    /// Transaction starters that send `SAVEPOINT` (or flush the session) at the call.
    const SAVEPOINTS: &[&str] = &[
        "sqlalchemy.orm.Session.begin_nested",
        "sqlalchemy.engine.Connection.begin_nested",
        "sqlmodel.Session.begin_nested",
    ];
    /// `EFF106` DB transaction starters (call results held by `with`).
    const TRANSACTION_STARTERS: &[&str] = &[
        "sqlalchemy.orm.Session.begin",
        "sqlalchemy.orm.Session.begin_nested",
        "sqlalchemy.orm.sessionmaker.begin",
        "sqlalchemy.engine.Connection.begin",
        "sqlalchemy.engine.Connection.begin_nested",
        "sqlalchemy.engine.Engine.begin",
        "sqlmodel.Session.begin",
        "sqlmodel.Session.begin_nested",
        "django.db.transaction.atomic",
        "psycopg.Connection.transaction",
    ];

    #[test]
    fn layer2_flags_exactly_the_synchronous_locks_and_transaction_starters() {
        let kb = EffectiveEcosystemKb::load_builtin(&[]).unwrap();
        let flagged: BTreeSet<&str> = kb
            .entries
            .values()
            .filter(|e| e.sync_lock_or_tx)
            .map(|e| e.symbol.as_str())
            .collect();
        let expected: BTreeSet<&str> = [LOCK_CLASSES, TRANSACTION_STARTERS]
            .concat()
            .into_iter()
            .collect();
        assert_eq!(flagged, expected);
        // Async locks never hold the event loop's thread: none is flagged (async transaction
        // starters such as `AsyncEngine.begin` only type their results).
        for symbol in [
            "asyncio.Lock",
            "asyncio.Semaphore",
            "asyncio.BoundedSemaphore",
            "asyncio.Condition",
            "anyio.Lock",
            "anyio.Semaphore",
            "sqlalchemy.ext.asyncio.AsyncSession.begin",
            "psycopg.AsyncConnection.transaction",
        ] {
            assert!(
                kb.lookup(symbol).is_none_or(|e| !e.sync_lock_or_tx),
                "{symbol}"
            );
        }
    }

    #[test]
    fn layer2_flags_exactly_the_non_reentrant_locks() {
        let kb = EffectiveEcosystemKb::load_builtin(&[]).unwrap();
        let flagged: BTreeSet<&str> = kb
            .entries
            .values()
            .filter(|e| e.non_reentrant_lock)
            .map(|e| e.symbol.as_str())
            .collect();
        assert_eq!(flagged, NON_REENTRANT_LOCKS.iter().copied().collect());
        // A reentrant lock, a condition over one by default, and semaphores, whose count the
        // class does not say, are not.
        for symbol in [
            "threading.RLock",
            "threading.Condition",
            "threading.Semaphore",
            "asyncio.Semaphore",
        ] {
            assert!(
                kb.lookup(symbol).is_none_or(|e| !e.non_reentrant_lock),
                "{symbol}"
            );
        }
    }

    const REQUIRED_OPAQUE: &[&str] = &[
        "asyncio",
        "socket",
        "ssl",
        "subprocess",
        "time",
        "io",
        "os",
        "pathlib",
        "shutil",
        "sqlite3",
        "urllib",
        "http",
        "logging",
        "copy",
        "functools",
        "itertools",
        "collections",
        "threading",
        "multiprocessing",
        "concurrent",
        "dataclasses",
        "queue",
        "atexit",
        "signal",
        "weakref",
        "datetime",
        "random",
        "secrets",
        "uuid",
        "requests",
        "httpx",
        "aiohttp",
        "urllib3",
        "sqlalchemy",
        "sqlmodel",
        "django",
        "psycopg",
        "psycopg_pool",
        "psycopg2",
        "pymysql",
        "redis",
        "pymongo",
        "boto3",
        "botocore",
        "grpc",
        "pandas",
        "numpy",
        "pydantic",
        "anyio",
        "trio",
        "starlette",
        "fastapi",
        "asgiref",
        "asyncer",
        "channels",
    ];

    /// The classes of the connections `sqlite3.connect` opens on an in-memory database and on
    /// one a parameter names.
    const SQLITE3_MEMORY: &str = "sqlite3.connect(\":memory:\")";
    const SQLITE3_FILE: &str = "sqlite3.connect(file)";

    /// Whether the file system call `symbol` (`expected`) may do its work without the file
    /// system: a file object's member, `Path.iterdir` (a generator before Python 3.13), the
    /// junction tests (no I/O on POSIX), psutil (`/proc` on Linux only, values kept in a
    /// `Process`), fsspec (a backend that may be memory or the network), and a reader whose
    /// source may be a URL.
    fn may_avoid_the_file_system(symbol: &str, expected: &EcosystemEntry) -> bool {
        let file_member = FILE_CLASSES
            .iter()
            .chain(&[ANY_FILE_CLASS])
            .any(|class| symbol.starts_with(&format!("{class}.")));
        let reads_urls = expected
            .cases
            .iter()
            .any(|c| c.effects.as_ref().is_some_and(|e| e.contains(&BlockingNet)));
        expected.effects.contains(&BlockingFs)
            && (file_member
                || [
                    "pathlib.Path.iterdir",
                    "os.path.isjunction",
                    "pathlib.Path.is_junction",
                    "loguru.logger.add",
                    "loguru._logger.Logger.add",
                    "zipfile.ZipFile",
                    "zipfile.ZipFile.read",
                    "zipfile.ZipFile.open",
                    "zipfile.ZipFile.writestr",
                    "zipfile.ZipFile.testzip",
                    "torch.load",
                    "torch.save",
                    "pandas.read_sas",
                ]
                .contains(&symbol)
                || symbol.starts_with("psutil.")
                || symbol.starts_with("fsspec.")
                || reads_urls)
    }

    /// The database calls that wait only in a state the call does not show.
    const CONDITIONAL_EMITTERS: &[(Emits, &[&str])] = &[
        (
            Emits::OnIdentityMapMiss,
            &[
                "sqlalchemy.orm.Session.get",
                "sqlalchemy.orm.Session.get_one",
                "sqlalchemy.orm.Query.get",
                "sqlalchemy.ext.asyncio.AsyncSession.get",
                "sqlalchemy.ext.asyncio.AsyncSession.get_one",
                "sqlmodel.Session.get",
                "sqlmodel.Session.get_one",
                "sqlmodel.ext.asyncio.session.AsyncSession.get",
                "sqlmodel.ext.asyncio.session.AsyncSession.get_one",
            ],
        ),
        (
            Emits::IfPending,
            &[
                "sqlalchemy.orm.Session.flush",
                "sqlalchemy.orm.Session.commit",
                "sqlalchemy.ext.asyncio.AsyncSession.flush",
                "sqlalchemy.ext.asyncio.AsyncSession.commit",
                "sqlmodel.Session.flush",
                "sqlmodel.Session.commit",
                "sqlmodel.ext.asyncio.session.AsyncSession.flush",
                "sqlmodel.ext.asyncio.session.AsyncSession.commit",
                "sqlalchemy.engine.Connection.commit",
                "sqlalchemy.engine.Connection.rollback",
                "sqlite3.Connection.commit",
                "sqlite3.Connection.rollback",
                "psycopg.Connection.commit",
                "psycopg.Connection.rollback",
                "psycopg2.extensions.connection.commit",
                "psycopg2.extensions.connection.rollback",
                "sqlite3.connect(file).commit",
                "sqlite3.connect(file).rollback",
            ],
        ),
        (
            Emits::IfOnDisk,
            &[
                "sqlite3.connect",
                "sqlite3.Connection.execute",
                "sqlite3.Connection.executemany",
                "sqlite3.Connection.executescript",
                "sqlite3.Cursor.execute",
                "sqlite3.Cursor.executemany",
                "sqlite3.Cursor.executescript",
                "sqlite3.Cursor.fetchone",
                "sqlite3.Cursor.fetchmany",
                "sqlite3.Cursor.fetchall",
            ],
        ),
        (
            Emits::UnlessCached,
            &[
                "django.db.models.query.QuerySet.first",
                "django.db.models.query.QuerySet.last",
                "django.db.models.query.QuerySet.exists",
                "django.db.models.query.QuerySet.count",
                "django.db.models.query.QuerySet.afirst",
                "django.db.models.query.QuerySet.alast",
                "django.db.models.query.QuerySet.aexists",
                "django.db.models.query.QuerySet.acount",
                "pymongo.cursor.Cursor.__iter__",
                "pymongo.cursor.Cursor.to_list",
                "pymongo.asynchronous.cursor.AsyncCursor.__aiter__",
                "pymongo.asynchronous.cursor.AsyncCursor.to_list",
                "motor.motor_asyncio.AsyncIOMotorCursor.__aiter__",
                "motor.motor_asyncio.AsyncIOMotorCursor.to_list",
                "motor.motor_asyncio.AsyncIOMotorLatentCommandCursor.__aiter__",
                "motor.motor_asyncio.AsyncIOMotorLatentCommandCursor.to_list",
            ],
        ),
        (
            Emits::UnlessConfiguredOtherwise,
            &[
                "celery.Celery.send_task",
                "celery.Task.delay",
                "celery.Task.apply_async",
                "httpx.Client(other transport).get",
                "httpx.Client(other transport).post",
                "httpx.Client(other transport).put",
                "httpx.Client(other transport).delete",
                "httpx.Client(other transport).patch",
                "httpx.Client(other transport).head",
                "httpx.Client(other transport).options",
                "httpx.Client(other transport).request",
                "httpx.Client(other transport).send",
                "httpx.Client(other transport).stream",
            ],
        ),
        (
            Emits::UnlessConnected,
            &[
                "sqlalchemy.engine.Engine.connect",
                "sqlalchemy.engine.Engine.begin",
                "psycopg_pool.ConnectionPool.connection",
                "django.db.connection.cursor",
            ],
        ),
    ];

    /// One row of [`UNAWAITED_CALLS`]: `(arg, param, tests_result, hands_back, symbols)`.
    type UnawaitedCallRow = (
        Option<u8>,
        Option<&'static str>,
        bool,
        bool,
        &'static [&'static str],
    );

    /// `EFF115`, `EFF116`: the callable argument each call calls without awaiting what it
    /// returns.
    /// The calls of [`UNAWAITED_CALLS`] that run the callable off the caller's thread.
    const RUNS_ON: &[(&str, RunsOn)] = &[
        ("threading.Thread", RunsOn::Thread),
        ("threading.Timer", RunsOn::Thread),
        ("concurrent.futures.Executor.submit", RunsOn::Thread),
        ("concurrent.futures.Executor.map", RunsOn::Thread),
        (
            "concurrent.futures.ThreadPoolExecutor.submit",
            RunsOn::Thread,
        ),
        ("concurrent.futures.ThreadPoolExecutor.map", RunsOn::Thread),
        ("asyncio.to_thread", RunsOn::Thread),
        ("asyncio.AbstractEventLoop.run_in_executor", RunsOn::Thread),
        ("asyncio.BaseEventLoop.run_in_executor", RunsOn::Thread),
        ("anyio.to_thread.run_sync", RunsOn::Thread),
        ("trio.to_thread.run_sync", RunsOn::Thread),
        ("starlette.concurrency.run_in_threadpool", RunsOn::Thread),
        ("fastapi.concurrency.run_in_threadpool", RunsOn::Thread),
        ("os.register_at_fork", RunsOn::ForkChild),
        ("multiprocessing.Process", RunsOn::Process),
    ];

    /// The calls of [`RUNS_ON`] that make one thread object.
    const ONE_THREAD: &[&str] = &["threading.Thread", "threading.Timer"];

    const UNAWAITED_CALLS: &[UnawaitedCallRow] = &[
        (
            Some(1),
            Some("target"),
            false,
            false,
            &["threading.Thread", "multiprocessing.Process"],
        ),
        (
            Some(1),
            Some("function"),
            false,
            false,
            &["threading.Timer"],
        ),
        (
            Some(0),
            None,
            false,
            true,
            &[
                "concurrent.futures.Executor.submit",
                "concurrent.futures.ThreadPoolExecutor.submit",
                "concurrent.futures.ProcessPoolExecutor.submit",
                "asyncio.to_thread",
                "anyio.to_thread.run_sync",
                "trio.to_thread.run_sync",
                "starlette.concurrency.run_in_threadpool",
                "fastapi.concurrency.run_in_threadpool",
            ],
        ),
        (
            Some(1),
            None,
            false,
            true,
            &[
                "asyncio.AbstractEventLoop.run_in_executor",
                "asyncio.BaseEventLoop.run_in_executor",
            ],
        ),
        (
            None,
            Some("after_in_child"),
            false,
            false,
            &["os.register_at_fork"],
        ),
        (
            Some(0),
            None,
            false,
            false,
            &[
                "asyncio.AbstractEventLoop.call_soon",
                "asyncio.BaseEventLoop.call_soon",
                "asyncio.AbstractEventLoop.call_soon_threadsafe",
                "asyncio.BaseEventLoop.call_soon_threadsafe",
                "atexit.register",
                "contextlib.ExitStack.callback",
                "contextlib.AsyncExitStack.callback",
                "unittest.TestCase.addCleanup",
                "unittest.TestCase.addClassCleanup",
                "unittest.IsolatedAsyncioTestCase.addClassCleanup",
            ],
        ),
        (
            Some(0),
            Some("fn"),
            false,
            true,
            &[
                "concurrent.futures.Executor.map",
                "concurrent.futures.ThreadPoolExecutor.map",
                "concurrent.futures.ProcessPoolExecutor.map",
            ],
        ),
        (
            Some(1),
            None,
            false,
            false,
            &[
                "asyncio.AbstractEventLoop.call_later",
                "asyncio.BaseEventLoop.call_later",
                "asyncio.AbstractEventLoop.call_at",
                "asyncio.BaseEventLoop.call_at",
                "signal.signal",
            ],
        ),
        (Some(1), None, false, true, &["weakref.finalize"]),
        (
            Some(0),
            None,
            true,
            false,
            &[
                "builtins.filter",
                "itertools.filterfalse",
                "itertools.takewhile",
                "itertools.dropwhile",
            ],
        ),
    ];

    /// `EFF115`: the calls of [`UNAWAITED_CALLS`] with no other fact.
    fn unawaited_calls() -> Vec<(Vec<String>, EcosystemEntry)> {
        // Their entries carry other facts: the executors' `submit` and `map`, and the offloading
        // APIs.
        let others = [
            "concurrent.futures.Executor.submit",
            "concurrent.futures.ThreadPoolExecutor.submit",
            "concurrent.futures.ProcessPoolExecutor.submit",
            "concurrent.futures.Executor.map",
            "concurrent.futures.ThreadPoolExecutor.map",
            "concurrent.futures.ProcessPoolExecutor.map",
            "asyncio.to_thread",
            "asyncio.AbstractEventLoop.run_in_executor",
            "asyncio.BaseEventLoop.run_in_executor",
            "anyio.to_thread.run_sync",
            "trio.to_thread.run_sync",
            "starlette.concurrency.run_in_threadpool",
            "fastapi.concurrency.run_in_threadpool",
        ];
        let symbols = UNAWAITED_CALLS
            .iter()
            .flat_map(|(.., symbols)| symbols.iter())
            .filter(|symbol| !others.contains(symbol))
            .map(|symbol| (*symbol).to_owned())
            .collect();
        vec![(symbols, entry(&[]))]
    }

    /// One row of [`ORDERED_OUTPUTS`]: `(arg, param, sorted_by, sorted_by_default, symbols)`.
    type OrderedOutputRow = (
        Option<u8>,
        Option<&'static str>,
        Option<&'static str>,
        bool,
        &'static [&'static str],
    );

    /// `EFF112`: what each call writes in the order of its elements.
    const ORDERED_OUTPUTS: &[OrderedOutputRow] = &[
        (None, None, None, false, &["builtins.print"]),
        (
            Some(0),
            Some("data"),
            None,
            false,
            &["pathlib.Path.write_text", "pathlib.Path.write_bytes"],
        ),
        (
            Some(0),
            Some("obj"),
            Some("sort_keys"),
            false,
            &["json.dumps", "json.dump"],
        ),
        (
            Some(0),
            Some("object"),
            Some("sort_dicts"),
            true,
            &["pprint.pprint", "pprint.pformat"],
        ),
        (
            Some(0),
            Some("object"),
            Some("sort_dicts"),
            false,
            &["pprint.pp"],
        ),
        (
            Some(0),
            Some("data"),
            Some("sort_keys"),
            true,
            &["yaml.dump", "yaml.safe_dump"],
        ),
    ];

    /// The calls whose results' items the environment decides the number of.
    const RESULT_ITEMS: &[(ResultItems, &[&str])] = &[
        (
            ResultItems::Rows,
            &[
                "sqlite3.Connection.execute",
                "sqlite3.Cursor.execute",
                "sqlite3.Cursor.fetchall",
                "sqlite3.Cursor.fetchmany",
                "sqlalchemy.orm.Session.execute",
                "sqlalchemy.orm.Session.scalars",
                "sqlalchemy.orm.Query.all",
                "sqlalchemy.engine.Connection.execute",
                "sqlalchemy.engine.Connection.scalars",
                "sqlalchemy.ext.asyncio.AsyncSession.execute",
                "sqlalchemy.ext.asyncio.AsyncSession.scalars",
                "sqlmodel.Session.exec",
                "sqlmodel.Session.execute",
                "sqlmodel.Session.scalars",
                "psycopg.Connection.execute",
                "psycopg.Cursor.execute",
                "asyncpg.Connection.fetch",
                "asyncpg.connection.Connection.fetch",
                "asyncpg.Pool.fetch",
                "asyncpg.pool.Pool.fetch",
                "pymongo.collection.Collection.find",
                "pymongo.collection.Collection.aggregate",
                "sqlite3.connect(\":memory:\").execute",
                "sqlite3.connect(\":memory:\").executemany",
                "sqlite3.connect(\":memory:\").executescript",
                "sqlite3.connect(\":memory:\").cursor().execute",
                "sqlite3.connect(\":memory:\").cursor().executemany",
                "sqlite3.connect(\":memory:\").cursor().executescript",
                "sqlite3.connect(file).execute",
                "sqlite3.connect(file).executemany",
                "sqlite3.connect(file).executescript",
                "sqlite3.connect(file).cursor().execute",
                "sqlite3.connect(file).cursor().executemany",
                "sqlite3.connect(file).cursor().executescript",
                "sqlite3.connect(file).cursor().fetchmany",
                "sqlite3.connect(file).cursor().fetchall",
            ],
        ),
        (
            ResultItems::Lines,
            &[
                "builtins.open",
                "io.open",
                "pathlib.Path.open",
                "io.TextIOWrapper.readlines",
                "io.BufferedReader.readlines",
                "io.BufferedRandom.readlines",
                "io.FileIO.readlines",
                "io.open().readlines",
            ],
        ),
        (
            ResultItems::Text,
            &["pathlib.Path.read_text", "io.TextIOWrapper.read"],
        ),
        (
            ResultItems::Entries,
            &[
                "os.listdir",
                "os.scandir",
                "os.walk",
                "pathlib.Path.iterdir",
                "pathlib.Path.glob",
                "pathlib.Path.rglob",
                "pathlib.Path.walk",
                "glob.iglob",
                "psutil.process_iter",
                "glob.glob",
                "ftplib.FTP.mlsd",
                "ftplib.FTP_TLS.mlsd",
                "fsspec.AbstractFileSystem.walk",
            ],
        ),
    ];

    /// The calls giving at most as many items as the integer an argument passes
    /// (`EcosystemEntry::items_up_to`): `(arg, param, symbols)`.
    const ITEMS_UP_TO: &[(u8, &str, &[&str])] = &[(
        0,
        "size",
        &[
            "sqlite3.Cursor.fetchmany",
            "sqlite3.connect(file).cursor().fetchmany",
        ],
    )];

    /// The calls returning a value without the items their other arguments select
    /// (`EcosystemEntry::drops_items_of`): `(arg, param, symbols)`.
    const DROPS_ITEMS_OF: &[(u8, &str, &[&str])] = &[(0, "arr", &["numpy.delete"])];

    /// The calls handing back what a callable they are handed returns: `(arg, keywords,
    /// symbols)` of [`ResultOf`].
    /// The methods returning the value their receiver holds, by the position of the default
    /// they return instead ([`HeldValue`]).
    const RETURNS_HELD: &[(Option<u8>, &[&str])] = &[
        (
            None,
            &["asyncio.Future.result", "concurrent.futures.Future.result"],
        ),
        (Some(0), &["contextvars.ContextVar.get"]),
    ];

    /// The documented exceptions of a catalogued call: `(class, on, before)` of each [`RaisesRow`].
    type RaisesRows = &'static [(&'static str, RaisesOn, Option<&'static str>)];

    /// `(name, index)` of a [`RaisesArgument`].
    type RaisesParam = (&'static str, u8);

    /// `(call, class, (name, index) of the parameters that cause it)` of the [`RaisesRow`]s with
    /// `arguments`.
    const RAISES_ARGUMENTS: &[(&str, &str, &[RaisesParam])] = &[
        (
            "builtins.str.encode",
            "builtins.LookupError",
            &[("encoding", 0), ("errors", 1)],
        ),
        (
            "builtins.bytes.decode",
            "builtins.LookupError",
            &[("encoding", 0), ("errors", 1)],
        ),
    ];

    /// `(call, class, (name, index) of the flag that rules it out)` of the [`RaisesRow`]s with
    /// `unless`: `shutil.rmtree(ignore_errors=True)` raises nothing, `Path.unlink(missing_ok=True)`
    /// no `FileNotFoundError` (`os.unlink` has no such flag). The index counts after the receiver,
    /// or after the first argument of a module function: `rmtree(path, ignore_errors)` is 0.
    const RAISES_UNLESS: &[(&str, &str, RaisesParam)] = &[
        (
            "shutil.rmtree",
            "builtins.FileNotFoundError",
            ("ignore_errors", 0),
        ),
        (
            "shutil.rmtree",
            "builtins.PermissionError",
            ("ignore_errors", 0),
        ),
        ("shutil.rmtree", "builtins.OSError", ("ignore_errors", 0)),
        (
            "pathlib.Path.unlink",
            "builtins.FileNotFoundError",
            ("missing_ok", 0),
        ),
    ];

    /// The calls with a `raises` column, as the documentation of each says.
    const RAISES: &[(&str, RaisesRows)] = &[
        (
            "time.sleep",
            &[
                ("builtins.ValueError", RaisesOn::Input, None),
                ("builtins.OverflowError", RaisesOn::Input, None),
            ],
        ),
        (
            "builtins.open",
            &[
                ("builtins.FileNotFoundError", RaisesOn::Environment, None),
                ("builtins.IsADirectoryError", RaisesOn::Environment, None),
                ("builtins.PermissionError", RaisesOn::Environment, None),
            ],
        ),
        (
            "pathlib.Path.open",
            &[
                ("builtins.FileNotFoundError", RaisesOn::Environment, None),
                ("builtins.IsADirectoryError", RaisesOn::Environment, None),
                ("builtins.PermissionError", RaisesOn::Environment, None),
            ],
        ),
        (
            "pathlib.Path.read_bytes",
            &[
                ("builtins.FileNotFoundError", RaisesOn::Environment, None),
                ("builtins.IsADirectoryError", RaisesOn::Environment, None),
                ("builtins.PermissionError", RaisesOn::Environment, None),
            ],
        ),
        (
            "pathlib.Path.read_text",
            &[
                ("builtins.FileNotFoundError", RaisesOn::Environment, None),
                ("builtins.IsADirectoryError", RaisesOn::Environment, None),
                ("builtins.PermissionError", RaisesOn::Environment, None),
                ("builtins.UnicodeDecodeError", RaisesOn::Input, None),
            ],
        ),
        (
            "pathlib.Path.write_text",
            &[
                ("builtins.FileNotFoundError", RaisesOn::Environment, None),
                ("builtins.IsADirectoryError", RaisesOn::Environment, None),
                ("builtins.PermissionError", RaisesOn::Environment, None),
                ("builtins.OSError", RaisesOn::Environment, None),
            ],
        ),
        (
            "pathlib.Path.write_bytes",
            &[
                ("builtins.FileNotFoundError", RaisesOn::Environment, None),
                ("builtins.IsADirectoryError", RaisesOn::Environment, None),
                ("builtins.PermissionError", RaisesOn::Environment, None),
                ("builtins.OSError", RaisesOn::Environment, None),
            ],
        ),
        (
            "os.replace",
            &[
                ("builtins.FileNotFoundError", RaisesOn::Environment, None),
                ("builtins.PermissionError", RaisesOn::Environment, None),
                ("builtins.OSError", RaisesOn::Environment, None),
            ],
        ),
        (
            "os.rename",
            &[
                ("builtins.FileNotFoundError", RaisesOn::Environment, None),
                ("builtins.PermissionError", RaisesOn::Environment, None),
                ("builtins.OSError", RaisesOn::Environment, None),
            ],
        ),
        (
            "pathlib.Path.replace",
            &[
                ("builtins.FileNotFoundError", RaisesOn::Environment, None),
                ("builtins.PermissionError", RaisesOn::Environment, None),
                ("builtins.OSError", RaisesOn::Environment, None),
            ],
        ),
        (
            "pathlib.Path.rename",
            &[
                ("builtins.FileNotFoundError", RaisesOn::Environment, None),
                ("builtins.PermissionError", RaisesOn::Environment, None),
                ("builtins.OSError", RaisesOn::Environment, None),
            ],
        ),
        (
            "pathlib.Path.unlink",
            &[
                ("builtins.FileNotFoundError", RaisesOn::Environment, None),
                ("builtins.PermissionError", RaisesOn::Environment, None),
                ("builtins.OSError", RaisesOn::Environment, None),
            ],
        ),
        (
            "os.unlink",
            &[
                ("builtins.FileNotFoundError", RaisesOn::Environment, None),
                ("builtins.PermissionError", RaisesOn::Environment, None),
                ("builtins.OSError", RaisesOn::Environment, None),
            ],
        ),
        (
            "os.remove",
            &[
                ("builtins.FileNotFoundError", RaisesOn::Environment, None),
                ("builtins.PermissionError", RaisesOn::Environment, None),
                ("builtins.OSError", RaisesOn::Environment, None),
            ],
        ),
        (
            "os.rmdir",
            &[
                ("builtins.FileNotFoundError", RaisesOn::Environment, None),
                ("builtins.PermissionError", RaisesOn::Environment, None),
                ("builtins.OSError", RaisesOn::Environment, None),
            ],
        ),
        (
            "pathlib.Path.rmdir",
            &[
                ("builtins.FileNotFoundError", RaisesOn::Environment, None),
                ("builtins.PermissionError", RaisesOn::Environment, None),
                ("builtins.OSError", RaisesOn::Environment, None),
            ],
        ),
        (
            "shutil.rmtree",
            &[
                ("builtins.FileNotFoundError", RaisesOn::Environment, None),
                ("builtins.PermissionError", RaisesOn::Environment, None),
                ("builtins.OSError", RaisesOn::Environment, None),
            ],
        ),
        (
            "shutil.move",
            &[
                ("builtins.FileNotFoundError", RaisesOn::Environment, None),
                ("builtins.PermissionError", RaisesOn::Environment, None),
                ("builtins.OSError", RaisesOn::Environment, None),
            ],
        ),
        (
            "pathlib.Path.resolve",
            &[("builtins.RuntimeError", RaisesOn::Environment, Some("3.13"))],
        ),
        (
            "pathlib.Path.expanduser",
            &[("builtins.RuntimeError", RaisesOn::Input, None)],
        ),
        (
            "tomllib.load",
            &[("tomllib.TOMLDecodeError", RaisesOn::Input, None)],
        ),
        (
            "tomllib.loads",
            &[("tomllib.TOMLDecodeError", RaisesOn::Input, None)],
        ),
        (
            "json.load",
            &[("json.JSONDecodeError", RaisesOn::Input, None)],
        ),
        (
            "json.loads",
            &[("json.JSONDecodeError", RaisesOn::Input, None)],
        ),
        (
            "builtins.str.encode",
            &[
                ("builtins.UnicodeError", RaisesOn::Input, None),
                ("builtins.LookupError", RaisesOn::Input, None),
            ],
        ),
        (
            "builtins.bytes.decode",
            &[
                ("builtins.UnicodeError", RaisesOn::Input, None),
                ("builtins.LookupError", RaisesOn::Input, None),
            ],
        ),
    ];

    /// `(op, the argument naming the path or none for the receiver, symbols)` of [`PathAccess`].
    type PathAccessRow = (PathOp, Option<(u8, &'static str)>, &'static [&'static str]);

    /// The calls reading, copying, or listing what a path names.
    const PATH_ACCESSES: &[PathAccessRow] = &[
        (
            PathOp::Read,
            Some((0, "file")),
            &["builtins.open", "io.open"],
        ),
        (
            PathOp::Read,
            None,
            &[
                "pathlib.Path.read_text",
                "pathlib.Path.read_bytes",
                "pathlib.Path.open",
            ],
        ),
        (
            PathOp::List,
            Some((0, "path")),
            &["os.listdir", "os.scandir"],
        ),
        (PathOp::List, Some((0, "top")), &["os.walk"]),
        (
            PathOp::List,
            Some((0, "pathname")),
            &["glob.glob", "glob.iglob"],
        ),
        (
            PathOp::List,
            None,
            &[
                "pathlib.Path.iterdir",
                "pathlib.Path.glob",
                "pathlib.Path.rglob",
                "pathlib.Path.walk",
            ],
        ),
        (
            PathOp::Copy,
            Some((0, "src")),
            &[
                "shutil.copy",
                "shutil.copy2",
                "shutil.copyfile",
                "shutil.copytree",
            ],
        ),
        (
            PathOp::Copy,
            None,
            &["pathlib.Path.copy", "pathlib.Path.copy_into"],
        ),
    ];

    /// The calls returning a handle that holds a path until it is closed ([`HoldsPath`]).
    fn holds_paths() -> Vec<(&'static str, HoldsPath)> {
        let at = |arg: u8, param: &str| HoldsPath {
            path: slot(arg, param),
            ..HoldsPath::default()
        };
        let opener = |holds: HoldsPath| HoldsPath {
            unless_passed: vec![slot(7, "opener")],
            ..holds
        };
        let delayed = |delay: u8| HoldsPath {
            delayed_by: Some(slot(delay, "delay")),
            ..at(0, "filename")
        };
        vec![
            ("builtins.open", opener(at(0, "file"))),
            ("io.open", opener(at(0, "file"))),
            ("pathlib.Path.open", HoldsPath::default()),
            (
                "os.scandir",
                HoldsPath {
                    closes_when_exhausted: true,
                    ..at(0, "path")
                },
            ),
            ("zipfile.ZipFile", at(0, "file")),
            (
                "tarfile.open",
                HoldsPath {
                    unless_passed: vec![slot(2, "fileobj")],
                    ..at(0, "name")
                },
            ),
            ("sqlite3.connect", at(0, "database")),
            ("mmap.mmap", at(0, "fileno")),
            ("logging.FileHandler", delayed(3)),
            ("logging.handlers.RotatingFileHandler", delayed(5)),
            ("logging.handlers.TimedRotatingFileHandler", delayed(5)),
            ("logging.handlers.WatchedFileHandler", delayed(3)),
            (
                "tempfile.NamedTemporaryFile",
                HoldsPath {
                    attr: Some("name".into()),
                    shares_delete_unless_false: vec![
                        slot(7, "delete"),
                        ArgSlot {
                            param: Some("delete_on_close".into()),
                            ..ArgSlot::default()
                        },
                    ],
                    ..HoldsPath::default()
                },
            ),
        ]
    }

    /// The calls renaming, replacing or deleting a path ([`ChangesPaths`]).
    fn changes_paths() -> Vec<(&'static str, ChangesPaths)> {
        // The receiver for `None`.
        let at = |a: Option<(u8, &str)>| a.map_or_else(ArgSlot::default, |(a, p)| slot(a, p));
        let removes = |a: Option<(u8, &str)>| ChangesPaths {
            removes: vec![at(a)],
            replaces: None,
        };
        let renames = |src: Option<(u8, &str)>, (a, p): (u8, &str)| ChangesPaths {
            removes: vec![at(src)],
            replaces: Some(slot(a, p)),
        };
        vec![
            ("os.replace", renames(Some((0, "src")), (1, "dst"))),
            ("os.rename", renames(Some((0, "src")), (1, "dst"))),
            ("pathlib.Path.replace", renames(None, (0, "target"))),
            ("pathlib.Path.rename", renames(None, (0, "target"))),
            ("shutil.move", removes(Some((0, "src")))),
            ("os.remove", removes(Some((0, "path")))),
            ("os.unlink", removes(Some((0, "path")))),
            ("pathlib.Path.unlink", removes(None)),
            ("os.rmdir", removes(Some((0, "path")))),
            ("pathlib.Path.rmdir", removes(None)),
            ("shutil.rmtree", removes(Some((0, "path")))),
        ]
    }

    /// The entries that only hold a path (`tarfile.open`, `logging.FileHandler`): no effect.
    fn path_holders() -> Vec<(Vec<String>, EcosystemEntry)> {
        vec![(
            s(&[
                "tarfile.open",
                "mmap.mmap",
                "logging.FileHandler",
                "logging.handlers.RotatingFileHandler",
                "logging.handlers.TimedRotatingFileHandler",
                "logging.handlers.WatchedFileHandler",
            ]),
            entry(&[]),
        )]
    }

    const RESULTS_OF: &[(u8, bool, &[&str])] = &[
        (
            0,
            true,
            &[
                "asyncio.to_thread",
                "starlette.concurrency.run_in_threadpool",
                "fastapi.concurrency.run_in_threadpool",
                "concurrent.futures.ThreadPoolExecutor.submit",
                "concurrent.futures.ProcessPoolExecutor.submit",
            ],
        ),
        (
            0,
            false,
            &[
                "anyio.to_thread.run_sync",
                "anyio.to_process.run_sync",
                "anyio.to_interpreter.run_sync",
                "trio.to_thread.run_sync",
            ],
        ),
        (
            1,
            false,
            &[
                "asyncio.AbstractEventLoop.run_in_executor",
                "asyncio.BaseEventLoop.run_in_executor",
            ],
        ),
    ];

    /// The classes and factories whose context manager's exit returns a false value on every
    /// path.
    /// The members of `unittest.TestCase` the catalog lists, which no effect belongs to.
    const UNITTEST_PLAIN: &[&str] = &[
        "assertEqual",
        "assertNotEqual",
        "assertTrue",
        "assertFalse",
        "assertIs",
        "assertIsNot",
        "assertIsNone",
        "assertIsNotNone",
        "assertIn",
        "assertNotIn",
        "assertIsInstance",
        "assertNotIsInstance",
        "assertAlmostEqual",
        "assertNotAlmostEqual",
        "assertGreater",
        "assertGreaterEqual",
        "assertLess",
        "assertLessEqual",
        "assertRegex",
        "assertNotRegex",
        "assertCountEqual",
        "assertMultiLineEqual",
        "assertSequenceEqual",
        "assertListEqual",
        "assertTupleEqual",
        "assertSetEqual",
        "assertDictEqual",
        "fail",
        "skipTest",
        "id",
        "shortDescription",
        "setUp",
        "tearDown",
        "setUpClass",
        "tearDownClass",
        "subTest",
        "addCleanup",
        "addClassCleanup",
        "enterContext",
        "enterClassContext",
    ];
    /// The context managers of the class whose exit swallows the exception it expects.
    const UNITTEST_RAISES: &[&str] = &["assertRaises", "assertRaisesRegex"];
    /// The context managers of the class whose exit lets every exception through.
    const UNITTEST_WATCHES: &[&str] = &[
        "assertWarns",
        "assertWarnsRegex",
        "assertLogs",
        "assertNoLogs",
    ];

    /// `members` of both `unittest.TestCase` and `unittest.IsolatedAsyncioTestCase`, which the
    /// catalog lists one by one for each.
    fn unittest_symbols(members: &[&str]) -> Vec<String> {
        ["TestCase", "IsolatedAsyncioTestCase"]
            .iter()
            .flat_map(|class| members.iter().map(move |m| format!("unittest.{class}.{m}")))
            .collect()
    }

    const EXITS_NEVER_SUPPRESS: &[&str] = &[
        "tempfile.TemporaryFile",
        "tempfile.NamedTemporaryFile",
        "tempfile.TemporaryDirectory",
        "ftplib.FTP",
        "ftplib.FTP_TLS",
        "urllib3.connectionpool.HTTPConnectionPool",
        "urllib3.connectionpool.HTTPSConnectionPool",
        "urllib3.poolmanager.PoolManager",
        "urllib3.poolmanager.ProxyManager",
        "builtins.open",
        "threading.Lock",
        "threading.RLock",
        "threading.Semaphore",
        "threading.BoundedSemaphore",
        "threading.Condition",
        "urllib.request.urlopen",
        "sqlite3.connect",
        "requests.Session",
        "httpx.Client",
        "httpx.AsyncClient",
        "aiohttp.ClientSession",
        "urllib3.PoolManager",
        "urllib3.ProxyManager",
        "urllib3.HTTPConnectionPool",
        "urllib3.HTTPSConnectionPool",
        "psycopg_pool.ConnectionPool",
        "psycopg_pool.AsyncConnectionPool",
        "redis.Redis",
        "redis.StrictRedis",
        "redis.asyncio.Redis",
        "pymongo.MongoClient",
        "pymongo.AsyncMongoClient",
        "psycopg.connect",
        "psycopg2.connect",
        "pymysql.connect",
        "sqlalchemy.engine.Engine.connect",
        "sqlalchemy.engine.Engine.begin",
        "sqlalchemy.orm.Session.begin",
        "psycopg_pool.ConnectionPool.connection",
    ];

    #[test]
    fn layer2_load_builtin_contains_exactly_the_required_entries() {
        let kb = EffectiveEcosystemKb::load_builtin(&[]).unwrap();
        let mut required = BTreeSet::new();
        for (symbols, expected) in layer2_required() {
            for symbol in symbols {
                let emits = CONDITIONAL_EMITTERS
                    .iter()
                    .find(|(_, symbols)| symbols.contains(&symbol.as_str()))
                    .map_or_else(
                        || {
                            if may_avoid_the_file_system(&symbol, &expected) {
                                Emits::MayAvoidTheFileSystem
                            } else {
                                Emits::Always
                            }
                        },
                        |(emits, _)| *emits,
                    );
                let exit_suppresses = if EXITS_NEVER_SUPPRESS.contains(&symbol.as_str()) {
                    Some(false)
                } else {
                    expected.exit_suppresses
                };
                let items = RESULT_ITEMS
                    .iter()
                    .find(|(_, symbols)| symbols.contains(&symbol.as_str()))
                    .map(|(items, _)| *items);
                let items_up_to = ITEMS_UP_TO
                    .iter()
                    .find(|(.., symbols)| symbols.contains(&symbol.as_str()))
                    .map(|(arg, param, _)| ArgSlot {
                        arg: Some(*arg),
                        param: Some((*param).to_owned()),
                    });
                let drops_items_of = DROPS_ITEMS_OF
                    .iter()
                    .find(|(.., symbols)| symbols.contains(&symbol.as_str()))
                    .map(|(arg, param, _)| ArgSlot {
                        arg: Some(*arg),
                        param: Some((*param).to_owned()),
                    });
                let result_of = RESULTS_OF
                    .iter()
                    .find(|(.., symbols)| symbols.contains(&symbol.as_str()))
                    .map(|(arg, keywords, _)| ResultOf {
                        arg: *arg,
                        keywords: *keywords,
                    });
                let returns_held = RETURNS_HELD
                    .iter()
                    .find(|(_, symbols)| symbols.contains(&symbol.as_str()))
                    .map(|(default, _)| HeldValue { default: *default });
                // The methods of the classes of what `sqlite3.connect` returns are the library's,
                // and so are those of a lock made with `fast_acquire=True`.
                let api = [SQLITE3_MEMORY, SQLITE3_FILE]
                    .iter()
                    .find_map(|class| {
                        let method = symbol.strip_prefix(&format!("{class}."))?;
                        Some(match method.strip_prefix("cursor().") {
                            Some(m) => format!("sqlite3.Cursor.{m}"),
                            None => format!("sqlite3.Connection.{method}"),
                        })
                    })
                    .or_else(|| {
                        [FAST_ACQUIRE_LOCK, FAST_ACQUIRE_SEMAPHORE]
                            .iter()
                            .find_map(|class| {
                                let method = symbol.strip_prefix(&format!("{class}."))?;
                                let library = class.strip_suffix("(fast_acquire=True)")?;
                                Some(format!("{library}.{method}"))
                            })
                    })
                    .or_else(|| {
                        [ZIP_BUFFER, ZIP_PATH].iter().find_map(|class| {
                            let method = symbol.strip_prefix(&format!("{class}."))?;
                            Some(format!("zipfile.ZipFile.{method}"))
                        })
                    })
                    .or_else(|| {
                        [HTTPX_LOCAL_TRANSPORT, HTTPX_OTHER_TRANSPORT]
                            .iter()
                            .find_map(|class| {
                                let method = symbol.strip_prefix(&format!("{class}."))?;
                                Some(format!("httpx.Client.{method}"))
                            })
                    });
                let writes_in_order = ORDERED_OUTPUTS
                    .iter()
                    .find(|(.., symbols)| symbols.contains(&symbol.as_str()))
                    .map(
                        |(arg, param, sorted_by, sorted_by_default, _)| OrderedOutput {
                            arg: *arg,
                            param: param.map(Into::into),
                            sorted_by: sorted_by.map(Into::into),
                            sorted_by_default: *sorted_by_default,
                        },
                    );
                let raises = RAISES
                    .iter()
                    .find(|(row, _)| *row == symbol.as_str())
                    .map_or_else(Vec::new, |(_, rows)| {
                        rows.iter()
                            .map(|(class, on, before)| RaisesRow {
                                class: (*class).to_owned(),
                                on: *on,
                                before: before.map(str::to_owned),
                                arguments: RAISES_ARGUMENTS
                                    .iter()
                                    .filter(|(row, c, _)| *row == symbol.as_str() && c == class)
                                    .flat_map(|(.., args)| args.iter())
                                    .map(|(name, index)| RaisesArgument {
                                        name: (*name).to_owned(),
                                        index: *index,
                                    })
                                    .collect(),
                                unless: RAISES_UNLESS
                                    .iter()
                                    .filter(|(row, c, _)| *row == symbol.as_str() && c == class)
                                    .map(|(.., (name, index))| RaisesArgument {
                                        name: (*name).to_owned(),
                                        index: *index,
                                    })
                                    .collect(),
                            })
                            .collect()
                    });
                let path_access = PATH_ACCESSES
                    .iter()
                    .find(|(.., symbols)| symbols.contains(&symbol.as_str()))
                    .map(|(op, path, _)| {
                        Box::new(PathAccess {
                            op: *op,
                            path: path.map_or_else(ArgSlot::default, |(arg, param)| ArgSlot {
                                arg: Some(arg),
                                param: Some(param.to_owned()),
                            }),
                        })
                    });
                let holds_path = (holds_paths().into_iter())
                    .find(|(row, _)| *row == symbol.as_str())
                    .map(|(_, holds)| Box::new(holds));
                let changes_paths = (changes_paths().into_iter())
                    .find(|(row, _)| *row == symbol.as_str())
                    .map(|(_, changes)| Box::new(changes));
                let delegates_to = queryset_delegates(&symbol)
                    .or_else(|| client_delegates(&symbol))
                    .unwrap_or_else(|| expected.delegates_to.clone());
                let effect_through = (SAVES_THROUGH_MODEL.contains(&symbol.as_str()))
                    .then(|| "django.db.models.Model".to_owned());
                let expected = EcosystemEntry {
                    symbol: symbol.clone(),
                    delegates_to,
                    effect_through,
                    emits,
                    exit_suppresses,
                    items,
                    items_up_to,
                    drops_items_of,
                    api,
                    writes_in_order,
                    result_of,
                    returns_held,
                    path_access,
                    holds_path,
                    changes_paths,
                    raises,
                    ..expected.clone()
                };
                assert_eq!(kb.lookup(&symbol), Some(&expected), "{symbol}");
                required.insert(symbol);
            }
        }
        // Every entry is pinned: the catalog is the only source of library effects.
        let unpinned: Vec<&String> = kb
            .entries
            .keys()
            .filter(|k| !required.contains(*k))
            .collect();
        assert!(unpinned.is_empty(), "{unpinned:?}");
        assert_eq!(kb.digest.len(), 64);
    }

    /// Every method a catalog class lists is the method of the same name of one library class,
    /// the class [`EffectiveEcosystemKb::api_class`] gives: an instance of the catalog class is
    /// one of that class.
    #[test]
    fn a_catalog_class_has_the_methods_of_one_library_class() {
        let kb = EffectiveEcosystemKb::load_builtin(&[]).unwrap();
        for entry in kb.entries.values() {
            let Some(api) = &entry.api else {
                continue;
            };
            let (class, method) = entry.symbol.rsplit_once('.').unwrap();
            let (api_class, api_method) = api.rsplit_once('.').unwrap();
            assert_eq!((kb.api_class(class), api_method), (Some(api_class), method));
        }
        let file_cursor = format!("{SQLITE3_FILE}.cursor()");
        assert_eq!(kb.api_class(&file_cursor), Some("sqlite3.Cursor"));
        assert_eq!(kb.api_class(SQLITE3_MEMORY), Some("sqlite3.Connection"));
        assert_eq!(kb.api_class("sqlite3.Connection"), None);
    }

    /// The class of the file object `io.open` returns, by its mode and its buffering as CPython
    /// decides them; an argument left out takes its default, one heki does not know gives the
    /// class of the members every file class has.
    #[test]
    fn a_file_class_follows_the_mode_and_the_buffering() {
        const RAW: &str = "io.FileIO";
        const TEXT: &str = "io.TextIOWrapper";
        const READER: &str = "io.BufferedReader";
        const WRITER: &str = "io.BufferedWriter";
        const RANDOM: &str = "io.BufferedRandom";
        for (mode, buffering, class) in [
            (Some("r"), Some(-1), TEXT),
            (Some("rt"), None, TEXT),
            (Some("tr"), Some(1), TEXT),
            (Some("w+"), Some(4096), TEXT),
            (Some("a"), Some(-1), TEXT),
            (Some("x"), Some(-1), TEXT),
            (Some("rb"), Some(-1), READER),
            (Some("br"), Some(8192), READER),
            (Some("wb"), Some(-1), WRITER),
            (Some("ab"), Some(1), WRITER),
            (Some("xb"), Some(-1), WRITER),
            (Some("r+b"), Some(-1), RANDOM),
            (Some("wb+"), Some(-1), RANDOM),
            (Some("+ab"), Some(-1), RANDOM),
            (Some("rb"), Some(0), RAW),
            (Some("w+b"), Some(0), RAW),
            (None, Some(0), RAW),
            (Some("rb"), None, ANY_FILE_CLASS),
            (None, Some(-1), ANY_FILE_CLASS),
            (Some("rU"), Some(-1), ANY_FILE_CLASS),
            (Some("rw"), Some(-1), ANY_FILE_CLASS),
            (Some("rbt"), Some(-1), ANY_FILE_CLASS),
            (Some("rr"), Some(-1), ANY_FILE_CLASS),
            (Some(""), Some(-1), ANY_FILE_CLASS),
        ] {
            assert_eq!(file_class(mode, buffering), class, "{mode:?} {buffering:?}");
        }
        let args = FileArgs {
            file: ArgSlot {
                arg: Some(0),
                param: Some("file".into()),
            },
            mode: ArgSlot {
                arg: Some(1),
                param: Some("mode".into()),
            },
            buffering: ArgSlot {
                arg: Some(2),
                param: Some("buffering".into()),
            },
        };
        let lit = |v| ArgFact {
            literal: Some(v),
            ..ArgFact::default()
        };
        let path = lit(LiteralValue::Str("x.bin".into()));
        let call_on = |file: ArgFact, mode: Option<ArgFact>, buffering: Option<ArgFact>| {
            args.class(|i, _| match i {
                Some(0) => Some(file.clone()),
                Some(1) => mode.clone(),
                _ => buffering.clone(),
            })
        };
        let call = |mode: Option<ArgFact>, buffering: Option<ArgFact>| {
            call_on(path.clone(), mode, buffering)
        };
        let rb = || Some(lit(LiteralValue::Str("rb".into())));
        assert_eq!(call_on(ArgFact::default(), rb(), None), ANY_FILE_CLASS);
        assert_eq!(
            call_on(lit(LiteralValue::Int(3)), rb(), None),
            ANY_FILE_CLASS
        );
        assert_eq!(call_on(lit(LiteralValue::Int(3)), None, None), TEXT);
        assert_eq!(
            call_on(
                lit(LiteralValue::Int(3)),
                rb(),
                Some(lit(LiteralValue::Int(0)))
            ),
            RAW
        );
        assert_eq!(call(None, None), TEXT);
        assert_eq!(
            call(Some(lit(LiteralValue::Str("rb".into()))), None),
            READER
        );
        assert_eq!(
            call(
                Some(lit(LiteralValue::Str("rb".into()))),
                Some(lit(LiteralValue::Bool(false)))
            ),
            RAW
        );
        assert_eq!(call(Some(ArgFact::default()), None), ANY_FILE_CLASS);
        assert_eq!(
            call(
                Some(lit(LiteralValue::Str("wb".into()))),
                Some(ArgFact::default())
            ),
            ANY_FILE_CLASS
        );
        assert_eq!(
            call(None, Some(lit(LiteralValue::Float(0.0)))),
            TEXT,
            "a float buffering raises"
        );
    }

    /// No async API can fire `EFF101`: async APIs are often called without a direct `await`
    /// (`async with`, `asyncio.gather(...)`, `asyncio.wait_for(...)`), where the `is_awaited`
    /// filter does not apply, so an `async_safe` entry never carries a blocking effect and every
    /// entry of an async namespace is `async_safe`.
    #[test]
    fn layer2_async_apis_carry_no_blocking_effect() {
        const ASYNC_NAMESPACES: &[&str] = &[
            "httpx.AsyncClient",
            "aiohttp.",
            "redis.asyncio.",
            "sqlalchemy.ext.asyncio.",
            "sqlmodel.ext.asyncio.",
            "psycopg.Async",
            "psycopg_pool.Async",
            "pymongo.Async",
            "pymongo.asynchronous.",
            "asyncpg.",
            "websockets.",
            "motor.motor_asyncio.",
            "openai.Async",
            "anthropic.Async",
        ];
        let kb = EffectiveEcosystemKb::load_builtin(&[]).unwrap();
        let mut seen = BTreeSet::new();
        for (symbol, e) in &kb.entries {
            if e.async_safe {
                assert!(
                    !e.effects.iter().any(|x| BLOCKING.contains(x)),
                    "{symbol}: {:?}",
                    e.effects
                );
            }
            if let Some(ns) = ASYNC_NAMESPACES.iter().find(|ns| symbol.starts_with(**ns)) {
                assert!(e.async_safe, "{symbol}");
                seen.insert(*ns);
            }
        }
        assert_eq!(seen.len(), ASYNC_NAMESPACES.len(), "{seen:?}");
    }

    /// Whether a result of `class` is typed: the class has catalogued members (methods, or
    /// attributes it types), is itself the fact, or is a builtin type.
    fn types_a_result(kb: &EffectiveEcosystemKb, class: &str) -> bool {
        let members = format!("{class}.");
        kb.entries.keys().any(|k| k.starts_with(&members))
            || kb.attributes.keys().any(|k| k.starts_with(&members))
            || FUTURE_CLASSES.contains(&class)
            || THREAD_LOCAL_CLASSES.contains(&class)
            || class.starts_with("builtins.")
            // Any module: the class says nothing of the names a value binds, and a call on one
            // is unresolved by design (`resolver::is_any_module`).
            || class == "types.ModuleType"
    }

    /// A `return_type` naming a class without catalogued members (methods, or attributes it
    /// types) would leave the factory's result unresolved without any sign (a typo, or a class
    /// spelled another way), unless the class itself is the fact ([`FUTURE_CLASSES`]) or a
    /// builtin type, whose methods the receiver typing knows. A call of a capitalized name is typed as
    /// an instance of that name (`TypeCtx::call_result`), so a `return_type` there would be
    /// ignored: aliases such as `redis.StrictRedis` cannot be declared this way.
    #[test]
    fn layer2_return_types_name_catalogued_classes() {
        let kb = EffectiveEcosystemKb::load_builtin(&[]).unwrap();
        for (symbol, e) in &kb.entries {
            if let Some(class) = e.return_type_in(None) {
                assert!(types_a_result(&kb, class), "{symbol} -> {class}");
                let name = symbol.rsplit('.').next().unwrap_or(symbol);
                assert!(!name.starts_with(char::is_uppercase), "{symbol}");
            }
            // Only an attribute `type` names the class of its items: no call reads one.
            let cases = e.cases.iter().flat_map(|c| &c.return_type);
            for t in e.return_type.iter().chain(cases) {
                assert_eq!(split_items(t).1.named(), None, "{symbol} -> {t}");
            }
        }
    }

    /// Every class a `raises` row names is an exception class of the typeshed class rows (its
    /// MRO ends in `BaseException`), and a version a row stops at is a Python 3 release.
    #[test]
    fn layer2_raises_rows_name_exception_classes() {
        let kb = EffectiveEcosystemKb::load_builtin(&[]).unwrap();
        let mut rows = 0;
        for (symbol, e) in &kb.entries {
            for row in &e.raises {
                rows += 1;
                let mro = kb.stubs().class_mro(&row.class);
                assert_eq!(
                    mro.and_then(|m| m.last().copied()),
                    Some("builtins.BaseException"),
                    "{symbol}: {}",
                    row.class
                );
                let minor = row.before.as_deref().map(|v| v.strip_prefix("3."));
                assert!(
                    minor.is_none_or(|m| m.is_some_and(|m| m.parse::<u8>().is_ok())),
                    "{symbol}: {:?}",
                    row.before
                );
            }
        }
        assert!(rows > 0);
        let e = &kb.entries["pathlib.Path.resolve"];
        assert_eq!(
            e.raises,
            [RaisesRow {
                class: "builtins.RuntimeError".to_owned(),
                on: RaisesOn::Environment,
                before: Some("3.13".to_owned()),
                arguments: Vec::new(),
                unless: Vec::new(),
            }]
        );
        let wrong = "[[entries]]\nsymbol = \"m.f\"\nraises = [{ class = \"builtins.ValueError\", on = \"user\" }]\n";
        let err = toml::from_str::<EcosystemKbFile>(wrong).unwrap_err();
        assert!(err.to_string().contains("unknown variant `user`"), "{err}");
    }

    /// A call handing back what its callable returns returns a future holding it, or is an
    /// `async def` returning it (no `return_type`, and no case naming another class); an
    /// offloading API hands back what the callable it offloads returns.
    #[test]
    fn layer2_results_of_come_in_a_future_or_a_coroutine() {
        let kb = EffectiveEcosystemKb::load_builtin(&[]).unwrap();
        for (symbol, e) in &kb.entries {
            let Some(of) = e.result_of else {
                continue;
            };
            assert!(
                e.return_type_in(None)
                    .is_none_or(|class| FUTURE_CLASSES.contains(&class)),
                "{symbol}"
            );
            assert!(e.cases.iter().all(|c| c.return_type.is_none()), "{symbol}");
            assert!(
                e.offloads_blocking_arg.is_none_or(|k| k == of.arg),
                "{symbol}"
            );
            assert!(
                kb.may_hand_back(symbol.rsplit('.').next().unwrap()),
                "{symbol}"
            );
        }
        assert!(!kb.may_hand_back("execute"));
    }

    /// Every case names its argument, tests it, and changes something; a case's return type
    /// names a catalogued class, as an entry's does.
    #[test]
    fn layer2_cases_test_a_named_argument() {
        let kb = EffectiveEcosystemKb::load_builtin(&[]).unwrap();
        for (symbol, e) in &kb.entries {
            for case in &e.cases {
                assert!(case.arg.is_some() || case.param.is_some(), "{symbol}");
                assert!(
                    case.equals.is_some()
                        || !case.prefix.is_empty()
                        || case.nonempty
                        || !case.instance_of.is_empty()
                        || !case.flag.is_empty()
                        || !case.one_of.is_empty()
                        || case.numeric_address
                        || case.numeric
                        || !case.contains.is_empty()
                        || case.names_file
                        || case.sqlite_database.is_some()
                        || case.passed,
                    "{symbol}"
                );
                assert!(
                    case.uri.is_none() || case.sqlite_database.is_some(),
                    "{symbol}"
                );
                assert!(
                    case.effects.is_some() || case.return_type.is_some() || case.emits.is_some(),
                    "{symbol}"
                );
                if let Some(class) = &case.return_type {
                    assert!(types_a_result(&kb, class), "{symbol} -> {class}");
                }
            }
        }
    }

    /// The thread waits are told apart from input and output by their effect; the database
    /// calls that wait only in a state the call does not show say so, and so do the context
    /// managers whose exit never suppresses an exception.
    #[test]
    fn layer2_wait_kinds_emitters_and_exits() {
        let kb = EffectiveEcosystemKb::load_builtin(&[]).unwrap();
        assert_eq!(BlockingSync.wait_kind(), Some(WaitKind::Thread));
        for e in [
            BlockingNet,
            BlockingDb,
            BlockingSubprocess,
            Sleep,
            BlockingFs,
        ] {
            assert_eq!(e.wait_kind(), Some(WaitKind::Io), "{e:?}");
        }
        for e in [UnpooledClientAlloc, DbQuery, QuadraticRealloc, Checkpoint] {
            assert_eq!(e.wait_kind(), None, "{e:?}");
        }
        assert!(
            ExecEffectKind::BLOCKING
                .iter()
                .all(|e| e.wait_kind().is_some())
        );
        let emits = |symbol: &str| kb.lookup(symbol).unwrap().emits;
        assert_eq!(emits("sqlalchemy.orm.Session.execute"), Emits::Always);
        assert_eq!(
            emits("sqlalchemy.orm.Session.get"),
            Emits::OnIdentityMapMiss
        );
        assert_eq!(emits("sqlalchemy.orm.Session.flush"), Emits::IfPending);
        assert_eq!(emits("sqlite3.Connection.commit"), Emits::IfPending);
        assert_eq!(
            emits("pymysql.connections.Connection.commit"),
            Emits::Always
        );
        assert_eq!(
            emits("django.db.models.query.QuerySet.count"),
            Emits::UnlessCached
        );
        assert_eq!(emits("django.db.models.query.QuerySet.get"), Emits::Always);
        assert_eq!(
            emits("sqlalchemy.engine.Engine.connect"),
            Emits::UnlessConnected
        );
        assert_eq!(emits("celery.Task.delay"), Emits::UnlessConfiguredOtherwise);
        // Only database calls carry a condition on their database effects, only file system
        // calls one on their file system I/O, and a call whose configuration can switch its
        // effects off carries any.
        assert_eq!(emits("io.TextIOWrapper.read"), Emits::MayAvoidTheFileSystem);
        assert_eq!(emits("builtins.open"), Emits::Always);
        for (symbol, e) in &kb.entries {
            if e.emits == Emits::MayAvoidTheFileSystem {
                assert!(e.effects.contains(&BlockingFs), "{symbol}");
                continue;
            }
            if !matches!(e.emits, Emits::Always | Emits::UnlessConfiguredOtherwise) {
                assert!(
                    e.effects.iter().any(|k| matches!(k, BlockingDb | DbQuery)),
                    "{symbol}"
                );
            }
        }
        let exits = |symbol: &str| kb.lookup(symbol).unwrap().exit_suppresses;
        assert_eq!(exits("contextlib.suppress"), Some(true));
        assert_eq!(exits("builtins.open"), Some(false));
        assert_eq!(exits("threading.Lock"), Some(false));
        assert_eq!(exits("sqlite3.connect"), Some(false));
        assert_eq!(exits("requests.Session"), Some(false));
        assert_eq!(exits("sqlite3.Connection.execute"), None);
    }

    /// A wait the arguments end at once: no sleep, a polled child, a numeric or local host, a
    /// `data:` URL.
    #[test]
    fn layer2_waits_that_arguments_end_at_once() {
        let kb = EffectiveEcosystemKb::load_builtin(&[]).unwrap();
        let text = |t: &str| ArgFact {
            literal: Some(LiteralValue::Str(t.into())),
            ..ArgFact::default()
        };
        let zero = ArgFact {
            literal: Some(LiteralValue::Int(0)),
            ..ArgFact::default()
        };
        for (symbol, fact, waits) in [
            ("time.sleep", zero.clone(), false),
            ("time.sleep", ArgFact::default(), true),
            ("subprocess.Popen.wait", zero.clone(), false),
            ("socket.getaddrinfo", text("127.0.0.1"), false),
            ("socket.getaddrinfo", text("localhost"), false),
            ("socket.getaddrinfo", text("example.com"), true),
            ("socket.gethostbyname", text("::1"), false),
            ("socket.gethostbyname", text("example.com"), true),
            ("urllib.request.urlopen", text("data:,hello"), false),
            ("urllib.request.urlopen", text("https://example.com"), true),
        ] {
            let e = kb.lookup(symbol).unwrap();
            let case = e.case_for(|i, _| (i == Some(0)).then(|| fact.clone()));
            assert_eq!(!e.effects_in(case).is_empty(), waits, "{symbol} {fact:?}");
        }
    }

    #[test]
    fn layer2_getaddrinfo_without_host_waits_unless_the_port_is_a_number() {
        let kb = EffectiveEcosystemKb::load_builtin(&[]).unwrap();
        let e = kb.lookup("socket.getaddrinfo").unwrap();
        let none = ArgFact {
            class: Some("builtins.NoneType".into()),
            ..ArgFact::default()
        };
        let lit = |l| ArgFact {
            literal: Some(l),
            ..ArgFact::default()
        };
        for (port, waits) in [
            (Some(lit(LiteralValue::Int(80))), false),
            (Some(lit(LiteralValue::Str("80".into()))), false),
            (Some(none.clone()), false),
            (Some(lit(LiteralValue::Str("http".into()))), true),
            (Some(lit(LiteralValue::Str("".into()))), true),
            (Some(ArgFact::default()), true),
            (None, true),
        ] {
            let case = e.case_for(|i, _| match i {
                Some(0) => Some(none.clone()),
                Some(1) => port.clone(),
                _ => None,
            });
            assert_eq!(!e.effects_in(case).is_empty(), waits, "{port:?}");
        }
    }

    #[test]
    fn layer2_does_not_register_popen_spawn() {
        let kb = EffectiveEcosystemKb::load_builtin(&[]).unwrap();
        assert_eq!(kb.lookup("subprocess.Popen"), None);
        assert!(kb.lookup("subprocess.Popen.wait").is_some());
    }

    /// Calls that do no I/O, or whose effect depends on what the catalog cannot see, are left
    /// out: client-side cursors already hold their rows, boto3 signs URLs locally,
    /// `to_csv()` without a path returns a string, `read_html` parses text as
    /// often as it fetches, and `sessionmaker()` builds `AsyncSession`s with `class_=AsyncSession`.
    #[test]
    fn layer2_leaves_local_and_undecidable_calls_unregistered() {
        let kb = EffectiveEcosystemKb::load_builtin(&[]).unwrap();
        for symbol in [
            "psycopg.Cursor.fetchone",
            "psycopg.Cursor.fetchall",
            "psycopg.AsyncCursor.fetchall",
            "psycopg2.extensions.cursor.fetchall",
            "pymysql.cursors.Cursor.fetchall",
            "boto3.client.generate_presigned_url",
            "boto3.client.get_paginator",
            "httpx.Client.build_request",
            "httpx.AsyncClient.build_request",
            "pandas.DataFrame.to_csv",
            // A session only holds configuration; its `client()` / `resource()` allocate.
            "boto3.Session",
            "pandas.read_html",
            "sqlalchemy.orm.sessionmaker.__call__",
        ] {
            assert_eq!(kb.lookup(symbol), None, "{symbol}");
        }
    }

    #[test]
    fn layer2_calls_unawaited_are_exactly_the_required_ones_each_with_an_entry() {
        let kb = EffectiveEcosystemKb::load_builtin(&[]).unwrap();
        let required: BTreeMap<String, UnawaitedCall> = UNAWAITED_CALLS
            .iter()
            .flat_map(|(arg, param, tests_result, hands_back, symbols)| {
                symbols.iter().map(move |symbol| UnawaitedCall {
                    symbol: (*symbol).to_owned(),
                    arg: *arg,
                    param: param.map(Into::into),
                    tests_result: *tests_result,
                    hands_back: *hands_back,
                    runs_on: (RUNS_ON.iter()).find(|(s, _)| s == symbol).map(|(_, r)| *r),
                    one_thread: ONE_THREAD.contains(symbol),
                })
            })
            .map(|call| (call.symbol.clone(), call))
            .collect();
        assert_eq!(kb.calls_unawaited, required);
        for symbol in kb.calls_unawaited.keys() {
            assert!(kb.lookup(symbol).is_some(), "{symbol}");
        }
    }

    #[test]
    fn an_offloading_api_calls_its_callable_without_awaiting_it() {
        let kb = EffectiveEcosystemKb::load_builtin(&[]).unwrap();
        let unawaited = |symbol: &str| {
            kb.lookup(symbol)
                .and_then(|entry| kb.unawaited_callable(entry))
        };
        for (symbol, arg) in [
            ("asyncio.to_thread", 0),
            ("asyncio.AbstractEventLoop.run_in_executor", 1),
            ("anyio.to_thread.run_sync", 0),
        ] {
            assert_eq!(
                unawaited(symbol),
                Some(UnawaitedCall {
                    symbol: symbol.to_owned(),
                    arg: Some(arg),
                    hands_back: true,
                    runs_on: Some(RunsOn::Thread),
                    ..UnawaitedCall::default()
                }),
                "{symbol}"
            );
        }
        assert_eq!(
            unawaited("threading.Thread"),
            Some(UnawaitedCall {
                symbol: "threading.Thread".into(),
                arg: Some(1),
                param: Some("target".into()),
                tests_result: false,
                hands_back: false,
                runs_on: Some(RunsOn::Thread),
                one_thread: true,
            })
        );
        assert_eq!(
            unawaited("anyio.to_process.run_sync").and_then(|c| c.runs_on),
            None
        );
        assert_eq!(unawaited("builtins.map"), None);
    }

    #[test]
    fn layer2_opaque_packages_cover_stdlib_and_every_registered_package() {
        let kb = EffectiveEcosystemKb::load_builtin(&[]).unwrap();
        for package in REQUIRED_OPAQUE {
            assert!(kb.is_opaque_to_layer3(package), "{package}");
        }
        for (symbol, entry) in &kb.entries {
            assert!(entry.opaque_to_layer3, "{symbol}");
            assert!(
                kb.is_opaque_to_layer3(top_level_package(symbol)),
                "{symbol}: package not listed in opaque_packages"
            );
        }
        assert!(!kb.is_opaque_to_layer3("mypkg"));
        // Only exact top-level package names match.
        assert!(!kb.is_opaque_to_layer3("asyncio.subprocess"));
        assert!(!kb.is_opaque_to_layer3("request"));
    }

    #[test]
    fn layer2_rejects_unknown_and_layer1_fields() {
        for field in [
            "param_effects = [\"read_only\"]",
            "return_exact_type = \"int\"",
            "verified_max_python = { major = 3, minor = 15 }",
        ] {
            let text = format!("[[entries]]\nsymbol = \"time.sleep\"\n{field}\n");
            let err = parse_ecosystem_file("test.toml", &text).unwrap_err();
            assert!(err.to_string().contains("unknown field"), "{field}: {err}");
        }
        let text = "[[entries]]\nsymbol = \"time.sleep\"\neffects = [\"sleeep\"]\n";
        assert!(parse_ecosystem_file("test.toml", text).is_err());
    }

    /// `context_token` is `true` or a table naming the reset; `false`, a reset that is no name,
    /// and another key fail to load. An entry writes back as it was read.
    #[test]
    fn layer2_context_token_reads_true_or_a_reset() {
        let read = |value: &str| {
            let text = format!("[[entries]]\nsymbol = \"m.f\"\ncontext_token = {value}\n");
            parse_ecosystem_file("test.toml", &text).map(|f| f.entries[0].context_token.clone())
        };
        assert_eq!(read("true").unwrap(), Some(ContextToken::Scoped));
        assert_eq!(
            read(r#"{ reset = "reset" }"#).unwrap(),
            Some(ContextToken::Reset(TokenReset::Method("reset".into())))
        );
        assert_eq!(
            read(r#"{ reset = "m.detach" }"#).unwrap(),
            Some(ContextToken::Reset(TokenReset::Function("m.detach".into())))
        );
        for bad in [
            "false",
            r#"{ reset = "m.detach()" }"#,
            r#"{ reset = "detach", arg = 0 }"#,
            "1",
        ] {
            assert!(read(bad).is_err(), "{bad}");
        }
        for token in [
            ContextToken::Scoped,
            ContextToken::Reset(TokenReset::Function("m.detach".into())),
        ] {
            let text = serde_json::to_string(&token).unwrap();
            assert_eq!(serde_json::from_str::<ContextToken>(&text).unwrap(), token);
        }
    }

    /// `data_value` is a kind name and `data_key` a flag; another kind fails to load.
    #[test]
    fn layer2_data_value_reads_a_kind() {
        let read = |key: &str, value: &str| {
            let text = format!("[[entries]]\nsymbol = \"m.f\"\n{key} = {value}\n");
            parse_ecosystem_file("test.toml", &text).map(|f| f.entries[0].clone())
        };
        assert_eq!(
            read("data_value", "\"json\"").unwrap().data_value,
            Some(DataKind::Json)
        );
        assert!(read("data_key", "true").unwrap().data_key);
        for bad in ["\"yaml\"", "true", "1"] {
            assert!(read("data_value", bad).is_err(), "{bad}");
        }
        assert_eq!(DataKind::from_name("json"), Some(DataKind::Json));
        assert_eq!(DataKind::from_name("toml"), None);
    }

    #[test]
    fn builtin_files_have_no_duplicate_symbols() {
        let mut seen = BTreeSet::new();
        for &(file, text) in SOUNDNESS_KB_FILES {
            for e in parse_soundness_file(file, text).unwrap() {
                assert!(
                    seen.insert(e.symbol.clone()),
                    "{file}: duplicate {}",
                    e.symbol
                );
            }
        }
        let mut seen = BTreeSet::new();
        for &(file, text) in ECOSYSTEM_KB_FILES {
            for e in parse_ecosystem_file(file, text).unwrap().entries {
                assert!(
                    seen.insert(e.symbol.clone()),
                    "{file}: duplicate {}",
                    e.symbol
                );
            }
        }
    }

    /// A case holds when the argument passes every test it sets; the first case that holds
    /// decides the effects and the return type, and an unknown argument selects none.
    #[test]
    fn argument_cases_select_by_literal_prefix_class_and_flag() {
        let lit = |v: LiteralValue| ArgFact {
            literal: Some(v),
            ..ArgFact::default()
        };
        let inst = |c: &str| ArgFact {
            class: Some(c.into()),
            ..ArgFact::default()
        };
        let off = ArgCase {
            arg: Some(0),
            param: Some("timeout".into()),
            equals: Some(ArgLiteral::Int(0)),
            effects: Some(Vec::new()),
            ..ArgCase::default()
        };
        let no_wait = ArgCase {
            param: Some("block".into()),
            equals: Some(ArgLiteral::Bool(false)),
            effects: Some(Vec::new()),
            ..ArgCase::default()
        };
        let url = ArgCase {
            arg: Some(0),
            prefix: s(&["https://"]),
            effects: Some(vec![BlockingNet]),
            ..ArgCase::default()
        };
        let named = ArgCase {
            arg: Some(0),
            nonempty: true,
            return_type: Some("m.Named".into()),
            ..ArgCase::default()
        };
        let buffer = ArgCase {
            arg: Some(0),
            instance_of: s(&["io.StringIO"]),
            effects: Some(Vec::new()),
            ..ArgCase::default()
        };
        let numeric = ArgCase {
            arg: Some(5),
            param: Some("flags".into()),
            flag: s(&["socket.AI_NUMERICHOST"]),
            effects: Some(Vec::new()),
            ..ArgCase::default()
        };
        let flags = |names: &[&str]| ArgFact {
            flags: s(names),
            ..ArgFact::default()
        };
        let local = ArgCase {
            arg: Some(0),
            one_of: s(&["localhost"]),
            effects: Some(Vec::new()),
            ..ArgCase::default()
        };
        let marked = ArgCase {
            arg: Some(0),
            contains: s(&["mode=memory"]),
            effects: Some(Vec::new()),
            ..ArgCase::default()
        };
        let address = ArgCase {
            arg: Some(0),
            numeric_address: true,
            effects: Some(Vec::new()),
            ..ArgCase::default()
        };
        let text = |t: &str| lit(LiteralValue::Str(t.into()));
        for (case, fact, holds) in [
            (&local, text("localhost"), true),
            (&local, text("localhost.example.com"), false),
            (&local, inst("builtins.str"), false),
            (&marked, text("x.db?mode=memory"), true),
            (&marked, text("x.db"), false),
            (&marked, inst("builtins.str"), false),
            (&address, text("127.0.0.1"), true),
            (&address, text("::1"), true),
            (&address, text("2001:db8::8a2e:370:7334"), true),
            (&address, text("example.com"), false),
            (&address, text("10.0.0"), false),
            (&address, lit(LiteralValue::Int(0)), false),
            (&off, lit(LiteralValue::Int(0)), true),
            (&off, lit(LiteralValue::Float(0.0)), true),
            (&off, lit(LiteralValue::Int(1)), false),
            (&off, lit(LiteralValue::Bool(false)), false),
            (&off, inst("builtins.int"), false),
            (&no_wait, lit(LiteralValue::Bool(false)), true),
            (&no_wait, lit(LiteralValue::Int(0)), false),
            (&url, lit(LiteralValue::Str("https://x".into())), true),
            (&url, lit(LiteralValue::Str("rows.csv".into())), false),
            (&url, inst("builtins.str"), false),
            (&named, lit(LiteralValue::Str("export".into())), true),
            (&named, lit(LiteralValue::Str(String::new())), false),
            (&buffer, inst("io.StringIO"), true),
            (&buffer, inst("io.BytesIO"), false),
            (&numeric, flags(&["socket.AI_NUMERICHOST"]), true),
            (
                &numeric,
                flags(&["socket.AI_PASSIVE", "socket.AI_NUMERICHOST"]),
                true,
            ),
            (&numeric, flags(&["socket.AI_PASSIVE"]), false),
            (&numeric, lit(LiteralValue::Int(4)), false),
        ] {
            assert_eq!(
                case.holds(&fact, sqlite::UriFlag::Off),
                holds,
                "{case:?} {fact:?}"
            );
        }
        let e = EcosystemEntry {
            cases: vec![off.clone(), url.clone()],
            ..returning("m.Default", entry(&[BlockingSync]))
        };
        let pick = |facts: &[(Option<u8>, Option<&str>, ArgFact)]| {
            e.case_for(|i, k| {
                facts
                    .iter()
                    .find(|(fi, fk, _)| (fi.is_some() && *fi == i) || (fk.is_some() && *fk == k))
                    .map(|(_, _, f)| f.clone())
            })
            .cloned()
        };
        assert_eq!(pick(&[]), None);
        assert_eq!(
            pick(&[(None, Some("timeout"), lit(LiteralValue::Int(0)))]),
            Some(off.clone())
        );
        let chosen = pick(&[(Some(0), None, lit(LiteralValue::Str("https://x".into())))]);
        assert_eq!(chosen, Some(url.clone()));
        assert_eq!(e.effects_in(chosen.as_ref()), &[BlockingNet]);
        assert_eq!(e.effects_in(None), &[BlockingSync]);
        assert_eq!(e.return_type_in(chosen.as_ref()), Some("m.Default"));
        let named_entry = EcosystemEntry {
            cases: vec![named.clone()],
            ..e.clone()
        };
        assert_eq!(named_entry.return_type_in(Some(&named)), Some("m.Named"));
        assert_eq!(named_entry.effects_in(Some(&named)), &[BlockingSync]);
    }

    #[test]
    fn layer2_user_overrides_set_only_the_keys_they_list() {
        let builtin = EffectiveEcosystemKb::load_builtin(&[]).unwrap();
        let patch = |symbol: &str| EcosystemPatch {
            symbol: symbol.into(),
            ..EcosystemPatch::default()
        };
        let overrides = [
            EcosystemPatch {
                excluded: Some(true),
                ..patch("time.sleep")
            },
            // The factory keeps the return type the override does not mention.
            EcosystemPatch {
                effects: Some(vec![BlockingDb]),
                ..patch("sqlite3.connect")
            },
            // A project-local symbol is added and is not opaque.
            EcosystemPatch {
                effects: Some(vec![BlockingNet]),
                ..patch("mypkg.http.fetch")
            },
            EcosystemPatch {
                return_type: Some("sqlite3.Connection".into()),
                ..patch("mypkg.db.open")
            },
            EcosystemPatch {
                sync_lock_or_tx: Some(true),
                ..patch("mypkg.db.open")
            },
            EcosystemPatch {
                non_reentrant_lock: Some(true),
                ..patch("mypkg.sync.Mutex")
            },
            EcosystemPatch {
                writes_in_order: Some(OrderedOutput {
                    sorted_by: Some("sort_keys".into()),
                    ..OrderedOutput::default()
                }),
                ..patch("json.dumps")
            },
            // An async-safe API keeps only its loop-sensitive effects.
            EcosystemPatch {
                async_safe: Some(true),
                effects: Some(vec![BlockingNet, DbQuery]),
                ..patch("vendor.fetch")
            },
            EcosystemPatch {
                async_safe: Some(true),
                ..patch("requests.get")
            },
            // Also the effects of its argument cases (an SRV lookup of a `mongodb+srv://` host).
            EcosystemPatch {
                async_safe: Some(true),
                ..patch("pymongo.MongoClient")
            },
            // An attribute row, which adds no entry.
            EcosystemPatch {
                attribute_type: Some("vendor.Chat".into()),
                ..patch("vendor.Client.chat")
            },
            // A project class entering a task group by hand, and a library call taken off the
            // task scopes; a wrapper of generators, and a built-in one moved to a keyword.
            EcosystemPatch {
                task_scope: Some(true),
                ..patch("mypkg.tasks.Session")
            },
            EcosystemPatch {
                task_scope: Some(false),
                ..patch("asyncio.timeout")
            },
            EcosystemPatch {
                wraps_generator: Some(ArgSlot {
                    arg: Some(0),
                    param: None,
                }),
                ..patch("mypkg.web.provide")
            },
            EcosystemPatch {
                wraps_generator: Some(ArgSlot {
                    arg: None,
                    param: Some("dependency".into()),
                }),
                ..patch("fastapi.Depends")
            },
            // A project manager setting a context variable, and a library call taken off the
            // context tokens.
            EcosystemPatch {
                context_token: Some(Some(ContextToken::Scoped)),
                ..patch("mypkg.trace.span")
            },
            EcosystemPatch {
                context_token: Some(None),
                ..patch("opentelemetry.context.attach")
            },
            // A project attribute and key function of data values, and a loader taken off them.
            EcosystemPatch {
                data_value: Some(Some(DataKind::Json)),
                ..patch("mypkg.kinds.Schema.default")
            },
            EcosystemPatch {
                data_key: Some(true),
                ..patch("mypkg.kinds.key")
            },
            EcosystemPatch {
                data_value: Some(None),
                ..patch("json.loads")
            },
            // A library attribute of a declared class whose value is also a data value.
            EcosystemPatch {
                attribute_type: Some("builtins.dict".into()),
                data_value: Some(Some(DataKind::Json)),
                ..patch("vendor.Event.payload")
            },
        ];
        let kb = EffectiveEcosystemKb::load_builtin(&overrides).unwrap();
        let got = |symbol: &str| kb.lookup(symbol).cloned().unwrap();
        assert_eq!(
            got("mypkg.trace.span").context_token,
            Some(ContextToken::Scoped)
        );
        assert_eq!(
            got("opentelemetry.context.attach"),
            EcosystemEntry {
                context_token: None,
                ..builtin
                    .lookup("opentelemetry.context.attach")
                    .cloned()
                    .unwrap()
            }
        );
        assert_eq!(
            got("mypkg.kinds.Schema.default").data_value,
            Some(DataKind::Json)
        );
        assert!(got("mypkg.kinds.key").data_key);
        assert_eq!(
            builtin.lookup("json.loads").unwrap().data_value,
            Some(DataKind::Json)
        );
        assert_eq!(got("json.loads").data_value, None);
        assert_eq!(got("vendor.Event.payload").data_value, Some(DataKind::Json));
        assert_eq!(
            kb.attribute_type("vendor.Event", "payload"),
            Some("builtins.dict")
        );
        assert!(builtin.lookup("asyncio.timeout").unwrap().task_scope);
        assert_eq!(
            got("asyncio.timeout"),
            EcosystemEntry {
                task_scope: false,
                ..builtin.lookup("asyncio.timeout").cloned().unwrap()
            }
        );
        assert_eq!(
            got("mypkg.tasks.Session"),
            EcosystemEntry {
                symbol: "mypkg.tasks.Session".into(),
                task_scope: true,
                ..EcosystemEntry::default()
            }
        );
        assert_eq!(
            got("mypkg.web.provide").wraps_generator,
            Some(ArgSlot {
                arg: Some(0),
                param: None,
            })
        );
        assert_eq!(
            got("fastapi.Depends"),
            EcosystemEntry {
                wraps_generator: Some(ArgSlot {
                    arg: None,
                    param: Some("dependency".into()),
                }),
                ..builtin.lookup("fastapi.Depends").cloned().unwrap()
            }
        );
        assert_eq!(
            got("time.sleep"),
            EcosystemEntry {
                excluded: true,
                ..builtin.lookup("time.sleep").cloned().unwrap()
            }
        );
        assert_eq!(
            got("sqlite3.connect"),
            EcosystemEntry {
                effects: vec![BlockingDb],
                ..builtin.lookup("sqlite3.connect").cloned().unwrap()
            }
        );
        assert_eq!(
            got("mypkg.http.fetch"),
            EcosystemEntry {
                symbol: "mypkg.http.fetch".into(),
                effects: vec![BlockingNet],
                ..EcosystemEntry::default()
            }
        );
        // Later overrides of a symbol add to the earlier ones.
        assert_eq!(
            got("mypkg.db.open"),
            EcosystemEntry {
                symbol: "mypkg.db.open".into(),
                return_type: Some("sqlite3.Connection".into()),
                sync_lock_or_tx: true,
                ..EcosystemEntry::default()
            }
        );
        assert_eq!(
            got("mypkg.sync.Mutex"),
            EcosystemEntry {
                symbol: "mypkg.sync.Mutex".into(),
                non_reentrant_lock: true,
                ..EcosystemEntry::default()
            }
        );
        // A project may describe another sorting switch of a library call.
        assert_eq!(
            got("json.dumps").writes_in_order,
            Some(OrderedOutput {
                sorted_by: Some("sort_keys".into()),
                ..OrderedOutput::default()
            })
        );
        assert_eq!(
            got("vendor.fetch"),
            EcosystemEntry {
                symbol: "vendor.fetch".into(),
                effects: vec![DbQuery],
                async_safe: true,
                ..EcosystemEntry::default()
            }
        );
        assert_eq!(
            got("requests.get"),
            EcosystemEntry {
                symbol: "requests.get".into(),
                ..async_safe(entry(&[UnpooledClientAlloc]))
            }
        );
        let mongo = got("pymongo.MongoClient");
        assert!(mongo.async_safe);
        assert_eq!(
            mongo
                .cases
                .iter()
                .map(|c| c.effects.clone().unwrap_or_default())
                .collect::<Vec<_>>(),
            [vec![UnpooledClientAlloc], vec![UnpooledClientAlloc]]
        );
        assert_eq!(kb.entries.len(), builtin.entries.len() + 10);
        assert_eq!(
            kb.attribute_type("vendor.Client", "chat"),
            Some("vendor.Chat")
        );
        assert_eq!(kb.attributes.len(), builtin.attributes.len() + 2);
        assert!(kb.types_attribute_named("chat") && !kb.types_attribute_named("Client"));
        assert_eq!(kb.declared("vendor.Client.chat"), None);
        assert_eq!(kb.declared("vendor.Event.payload"), None);
        // Only what the configuration names is a declaration of project code.
        assert!(kb.declared("mypkg.db.open").is_some());
        assert!(kb.declared("time.sleep").is_some());
        assert_eq!(kb.declared("sqlite3.Connection.execute"), None);
        assert_eq!(builtin.declared("time.sleep"), None);
        assert_eq!(kb.opaque_packages, builtin.opaque_packages);
        assert_ne!(kb.digest, builtin.digest);
    }

    /// Every attribute row names a class with catalogued members, or a builtin type, and is no
    /// entry (an attribute is not a method the class defines), and the releases of its package
    /// that the row was checked against are listed ([`Distribution`]); a row of the standard
    /// library is checked on the running interpreter (`tests/sentinel/verify_stdlib_kb.py`).
    #[test]
    fn attribute_rows_name_catalogued_classes_in_verified_distributions() {
        let kb = EffectiveEcosystemKb::load_builtin(&[]).unwrap();
        let distributions = &kb.distributions;
        let operators = ["~=", "==", "!=", "<=", ">=", "<", ">"];
        for d in distributions {
            assert!(!d.name.is_empty() && !d.packages.is_empty(), "{d:?}");
            for clause in d.verified.split(',') {
                let version = operators
                    .iter()
                    .find_map(|op| clause.trim().strip_prefix(op))
                    .unwrap_or_else(|| panic!("{}: {clause}", d.name));
                assert!(version.starts_with(|c: char| c.is_ascii_digit()), "{d:?}");
            }
        }
        let under = |symbol: &str, package: &str| {
            symbol
                .strip_prefix(package)
                .is_some_and(|rest| rest.starts_with('.'))
        };
        for (symbol, t) in &kb.attributes {
            let (class, items) = split_items(t);
            let known = |class: &str| {
                let members = format!("{class}.");
                class == SELF_RETURN_TYPE
                    || kb.entries.keys().any(|k| k.starts_with(&members))
                    || kb.attributes.keys().any(|k| k.starts_with(&members))
                    || kb.patches.keys().any(|k| k.starts_with(&members))
                    || class.starts_with("builtins.")
            };
            assert!(known(class), "{symbol} -> {class}");
            assert!(items.named().is_none_or(known), "{symbol} -> {t}");
            assert_eq!(kb.lookup(symbol), None, "{symbol}");
            let package = symbol.split('.').next().unwrap_or(symbol);
            assert!(
                heki_env::is_stdlib_module(package)
                    || distributions
                        .iter()
                        .any(|d| d.packages.iter().any(|p| under(symbol, p))),
                "{symbol}"
            );
        }
        // From the class an async-safe constructor builds, no attribute row or result reaches
        // a call that blocks: the asynchronous client's resources are classes of their own.
        let mut reached: Vec<String> = kb
            .entries
            .iter()
            .filter(|(s, e)| {
                e.async_safe
                    && s.rsplit('.')
                        .next()
                        .is_some_and(|n| n.starts_with(char::is_uppercase))
            })
            .map(|(s, _)| s.clone())
            .collect();
        let mut seen = BTreeSet::new();
        while let Some(class) = reached.pop() {
            if !seen.insert(class.clone()) {
                continue;
            }
            let members = format!("{class}.");
            for (symbol, e) in kb.entries.range(members.clone()..) {
                let Some(member) = symbol.strip_prefix(&members) else {
                    break;
                };
                assert!(
                    !e.effects.iter().any(|x| x.blocks()),
                    "{symbol}, reached from an async-safe constructor"
                );
                reached.extend(
                    e.return_type_in(None)
                        .filter(|_| !member.contains('.'))
                        .map(str::to_owned),
                );
            }
            for (symbol, t) in kb.attributes.range(members.clone()..) {
                if !symbol.starts_with(&members) {
                    break;
                }
                let (class, items) = split_items(t);
                reached.extend([class].into_iter().chain(items.named()).map(str::to_owned));
            }
        }
    }

    /// `return_type = "Self"`: an instance of the receiver's class, never a class of that name.
    #[test]
    fn self_return_type_is_the_receivers_class() {
        let builder = EcosystemEntry {
            return_type: Some(SELF_RETURN_TYPE.into()),
            ..EcosystemEntry::default()
        };
        assert!(builder.returns_receiver_in(None));
        assert_eq!(builder.return_type_in(None), None);
        let factory = EcosystemEntry {
            return_type: Some("sqlite3.Connection".into()),
            ..EcosystemEntry::default()
        };
        assert!(!factory.returns_receiver_in(None));
        assert_eq!(factory.return_type_in(None), Some("sqlite3.Connection"));
    }

    #[test]
    fn invokes_and_cached_property_entries_are_described_and_part_of_the_digest() {
        let kb = EffectiveEcosystemKb::load_builtin(&[]).unwrap();
        let isinstance = kb.invoked("builtins.isinstance").expect("listed");
        assert!(!isinstance.lazy);
        assert_eq!(
            isinstance.values[0].methods,
            ["__class__", "__getattribute__"]
        );
        assert!(isinstance.values[1].names(Some(1), None));
        assert!(!isinstance.values[1].names(Some(2), None));
        assert!(
            kb.invoked("builtins.id")
                .is_some_and(|e| e.values.is_empty())
        );
        let map = kb.invoked("builtins.map").expect("listed");
        assert!(map.lazy && map.values[0].calls);
        // `rest`: every position from the argument on.
        assert!(map.values[1].names(Some(1), None) && map.values[1].names(Some(4), None));
        let sorted = kb.invoked("builtins.sorted").expect("listed");
        assert!(sorted.values[1].names(None, Some("key")));
        assert!(!sorted.values[1].names(None, Some("reverse")));
        let format = kb.invoked("builtins.str.format").expect("listed");
        assert!(format.values[1].names(None, Some("anything")));
        assert_eq!(kb.invoked("time.sleep"), None);
        // Cached-property decorators: each entry says which source it was read against, why the
        // value is in the instance `__dict__`, and how removing it acts.
        assert!(kb.cached_property("functools.cached_property").is_some());
        let werkzeug = kb
            .cached_property("werkzeug.utils.cached_property")
            .expect("listed");
        assert!(werkzeug.slot.is_some());
        assert_eq!(kb.cached_property("cached_property"), None);
        assert!(kb.cached_properties.values().all(|c| {
            !c.versions.is_empty() && !c.keeps.is_empty() && !c.invalidation.is_empty()
        }));
        // The table is no entry of the catalog: other facts never see it.
        assert_eq!(kb.lookup("builtins.isinstance"), None);
        // Where libraries keep the fields a class declares: attributes of the classes deriving
        // from a base or built by a decorator, and functions given the class.
        assert!(kb.keeps_fields_in("model_fields"));
        assert!(!kb.keeps_fields_in("model_computed_fields"));
        let keys = Some(FieldItems::Keys);
        assert_eq!(kb.base_fields("pydantic.BaseModel", "model_fields"), keys);
        assert_eq!(
            kb.base_fields("pydantic.BaseModel", "__dataclass_fields__"),
            None
        );
        assert_eq!(kb.base_fields("pydantic.RootModel", "model_fields"), None);
        assert!(kb.is_fields_base("pydantic.BaseModel"));
        assert!(!kb.is_fields_base("dataclasses.dataclass"));
        let dataclass = kb.decorator_fields("dataclasses.dataclass", "__dataclass_fields__");
        assert_eq!(dataclass, keys);
        assert_eq!(
            kb.decorator_fields("dataclasses.dataclass", "model_fields"),
            None
        );
        let names = Some(FieldItems::Names);
        assert_eq!(kb.function_fields("dataclasses.fields"), names);
        assert_eq!(kb.function_fields("attrs.fields_dict"), keys);
        assert_eq!(kb.function_fields("dataclasses.replace"), None);
        assert!(kb.declared_fields.iter().all(|row| {
            let attributes = !row.bases.is_empty() || !row.decorators.is_empty();
            attributes != row.attributes.is_empty()
                && (attributes || !row.functions.is_empty())
                && !row.versions.is_empty()
        }));
        // Annotation readers: validation and dependency injection read a function's
        // annotations, a model's metaclass and `dataclass` only its fields.
        let functions = Some(AnnotationsRead::Functions);
        let fields = Some(AnnotationsRead::Fields);
        assert_eq!(
            kb.decorator_reads_annotations("pydantic.validate_call"),
            functions
        );
        assert_eq!(
            kb.decorator_reads_annotations("dataclasses.dataclass"),
            fields
        );
        assert_eq!(kb.decorator_reads_annotations("attrs.define"), fields);
        assert_eq!(kb.decorator_reads_annotations("functools.lru_cache"), None);
        assert_eq!(kb.base_reads_annotations("pydantic.BaseModel"), fields);
        assert_eq!(kb.base_reads_annotations("builtins.object"), None);
        assert_eq!(kb.base_reads_annotations("typing.NamedTuple"), fields);
        // How the readers that read annotations as they are applied read a string one.
        let strings = |symbol| kb.annotation_strings(symbol);
        assert_eq!(
            strings("dataclasses.dataclass"),
            Some(StringAnnotations::LeadingName)
        );
        assert_eq!(strings("typing.TypedDict"), Some(StringAnnotations::Kept));
        assert_eq!(
            strings("functools.singledispatch.register"),
            Some(StringAnnotations::Evaluated)
        );
        assert_eq!(strings("typing_extensions.TypedDict"), None);
        assert_eq!(strings("attrs.define"), None);
        assert!(kb.reads_passed_annotations("typing.get_type_hints"));
        assert!(kb.reads_passed_annotations("fastapi.Depends"));
        assert!(!kb.reads_passed_annotations("builtins.map"));
        assert!(kb.annotation_readers.iter().all(|row| {
            let lists = [&row.bases, &row.decorators, &row.functions];
            lists.iter().any(|l| !l.is_empty()) && !row.versions.is_empty()
        }));
        // `direct_bases_only` is about bases: a row with it lists only bases.
        assert!(kb.annotation_readers.iter().all(|row| {
            !row.direct_bases_only
                || (!row.bases.is_empty() && row.decorators.is_empty() && row.functions.is_empty())
        }));
        assert!(kb.reads_direct_subclasses_only("typing.NamedTuple"));
        assert!(kb.reads_direct_subclasses_only("typing_extensions.NamedTuple"));
        assert!(!kb.reads_direct_subclasses_only("typing.TypedDict"));
        assert!(!kb.reads_direct_subclasses_only("pydantic.BaseModel"));
        assert!(!kb.reads_direct_subclasses_only("builtins.object"));
        let empty = EffectiveEcosystemKb::materialize(
            kb.entries.values().cloned().collect(),
            kb.opaque_packages.clone(),
        );
        assert_ne!(kb.digest, empty.digest);
        // A value no entry names, by neither position nor keyword.
        assert!(!InvokedValue::default().names(None, None));
    }

    #[test]
    fn user_override_config_converts_to_patch() {
        let ok = EcosystemOverride {
            symbol: "mypkg.workers.in_thread".into(),
            effects: Some(vec!["unpooled_client_alloc".into()]),
            async_safe: Some(true),
            offloads_blocking_arg: Some(0),
            excluded: Some(false),
            copy_sanitizer: Some(CopySanitizerSetting::Depth("deep".into())),
            return_type: Some("mypkg.workers.Handle".into()),
            sync_lock_or_tx: Some(false),
            non_reentrant_lock: Some(true),
            one_at_a_time: Some("when_unbound".into()),
            writes_in_order: Some(heki_env::OrderedOutputSetting {
                arg: None,
                param: Some("payload".into()),
                sorted_by: Some("sort_keys".into()),
                sorted_by_default: true,
            }),
            task_scope: Some(true),
            wraps_generator: Some(heki_env::ArgSlotSetting {
                arg: Some(1),
                param: Some("factory".into()),
            }),
            context_token: Some(ContextTokenSetting::Flag(true)),
            data_value: Some(DataValueSetting::Kind("json".into())),
            data_key: Some(true),
            nondeterminism: Some(NondeterminismSetting::Kind("clock".into())),
            attribute_type: None,
        };
        assert_eq!(
            EcosystemPatch::try_from(&ok).unwrap(),
            EcosystemPatch {
                symbol: "mypkg.workers.in_thread".into(),
                effects: Some(vec![UnpooledClientAlloc]),
                async_safe: Some(true),
                offloads_blocking_arg: Some(0),
                excluded: Some(false),
                copy_sanitizer: Some(Some(CopyDepth::Deep)),
                return_type: Some("mypkg.workers.Handle".into()),
                sync_lock_or_tx: Some(false),
                non_reentrant_lock: Some(true),
                one_at_a_time: Some(OneAtATime::WhenUnbound),
                writes_in_order: Some(OrderedOutput {
                    arg: None,
                    param: Some("payload".into()),
                    sorted_by: Some("sort_keys".into()),
                    sorted_by_default: true,
                }),
                task_scope: Some(true),
                wraps_generator: Some(ArgSlot {
                    arg: Some(1),
                    param: Some("factory".into()),
                }),
                context_token: Some(Some(ContextToken::Scoped)),
                data_value: Some(Some(DataKind::Json)),
                data_key: Some(true),
                nondeterminism: Some(Some(Nondeterminism::Clock)),
                attribute_type: None,
            }
        );
        // An attribute's type is a row of its own: it takes no key of a call.
        let read = EcosystemOverride {
            symbol: "vendor.Client.chat".into(),
            attribute_type: Some("vendor.Chat".into()),
            ..EcosystemOverride::default()
        };
        assert_eq!(
            EcosystemPatch::try_from(&read).unwrap(),
            EcosystemPatch {
                symbol: "vendor.Client.chat".into(),
                attribute_type: Some("vendor.Chat".into()),
                ..EcosystemPatch::default()
            }
        );
        let mixed = EcosystemOverride {
            effects: Some(vec!["blocking_net".into()]),
            ..read.clone()
        };
        assert!(matches!(
            EcosystemPatch::try_from(&mixed),
            Err(KbError::AttributeTypeWithCallKeys(s)) if s == "vendor.Client.chat"
        ));
        // What reading the attribute gives may also be a data value.
        let data = EcosystemOverride {
            data_value: Some(DataValueSetting::Kind("json".into())),
            ..read.clone()
        };
        assert_eq!(
            EcosystemPatch::try_from(&data).unwrap().data_value,
            Some(Some(DataKind::Json))
        );
        // `false` takes a data value off; `true` and another kind name none.
        let data_value = |setting: DataValueSetting| EcosystemOverride {
            symbol: "json.loads".into(),
            data_value: Some(setting),
            ..EcosystemOverride::default()
        };
        assert_eq!(
            EcosystemPatch::try_from(&data_value(DataValueSetting::Flag(false)))
                .unwrap()
                .data_value,
            Some(None)
        );
        for (setting, shown) in [
            (DataValueSetting::Flag(true), "true"),
            (DataValueSetting::Kind("yaml".into()), "yaml"),
        ] {
            assert!(matches!(
                EcosystemPatch::try_from(&data_value(setting)),
                Err(KbError::InvalidDataValue(v)) if v == shown
            ));
        }
        // `false` takes a built-in row off; `true` and another word name nothing.
        let nondeterminism = |setting: NondeterminismSetting| EcosystemOverride {
            symbol: "uuid.uuid4".into(),
            nondeterminism: Some(setting),
            ..EcosystemOverride::default()
        };
        assert_eq!(
            EcosystemPatch::try_from(&nondeterminism(NondeterminismSetting::Flag(false)))
                .unwrap()
                .nondeterminism,
            Some(None)
        );
        assert_eq!(
            EcosystemPatch::try_from(&nondeterminism(NondeterminismSetting::Kind(
                "random".into()
            )))
            .unwrap()
            .nondeterminism,
            Some(Some(Nondeterminism::Random))
        );
        for (setting, shown) in [
            (NondeterminismSetting::Flag(true), "true"),
            (NondeterminismSetting::Kind("time".into()), "time"),
        ] {
            assert!(matches!(
                EcosystemPatch::try_from(&nondeterminism(setting)),
                Err(KbError::InvalidNondeterminism(v)) if v == shown
            ));
        }
        for (name, kind) in [
            ("always", OneAtATime::Always),
            ("unbinds", OneAtATime::Unbinds),
        ] {
            let cfg = EcosystemOverride {
                symbol: "mypkg.Channel.recv".into(),
                one_at_a_time: Some(name.into()),
                ..EcosystemOverride::default()
            };
            assert_eq!(
                EcosystemPatch::try_from(&cfg).unwrap().one_at_a_time,
                Some(kind)
            );
        }
        let cfg = EcosystemOverride {
            symbol: "mypkg.Channel.recv".into(),
            one_at_a_time: Some("sometimes".into()),
            ..EcosystemOverride::default()
        };
        assert!(matches!(
            EcosystemPatch::try_from(&cfg),
            Err(KbError::InvalidOneAtATime(v)) if v == "sometimes"
        ));
        // `true` is a shallow copy (the values below stay protected), `false` none.
        for (setting, depth) in [
            (CopySanitizerSetting::Flag(true), Some(CopyDepth::Shallow)),
            (CopySanitizerSetting::Flag(false), None),
            (
                CopySanitizerSetting::Depth("shallow".into()),
                Some(CopyDepth::Shallow),
            ),
        ] {
            let cfg = EcosystemOverride {
                symbol: "mypkg.f".into(),
                copy_sanitizer: Some(setting),
                ..EcosystemOverride::default()
            };
            assert_eq!(
                EcosystemPatch::try_from(&cfg).unwrap().copy_sanitizer,
                Some(depth)
            );
        }
        let cfg = EcosystemOverride {
            symbol: "mypkg.f".into(),
            copy_sanitizer: Some(CopySanitizerSetting::Depth("full".into())),
            ..EcosystemOverride::default()
        };
        assert!(matches!(
            EcosystemPatch::try_from(&cfg),
            Err(KbError::InvalidCopyDepth(d)) if d == "full"
        ));
        // `false` sets none; a reset is a method of the receiver by a bare name, a function by a
        // dotted path, and nothing else.
        let reset = |name: &str| {
            ContextTokenSetting::Reset(heki_env::ContextTokenReset { reset: name.into() })
        };
        for (setting, token) in [
            (ContextTokenSetting::Flag(false), None),
            (
                reset("reset"),
                Some(ContextToken::Reset(TokenReset::Method("reset".into()))),
            ),
            (
                reset("mypkg.trace.détacher"),
                Some(ContextToken::Reset(TokenReset::Function(
                    "mypkg.trace.détacher".into(),
                ))),
            ),
        ] {
            let cfg = EcosystemOverride {
                symbol: "mypkg.f".into(),
                context_token: Some(setting),
                ..EcosystemOverride::default()
            };
            assert_eq!(
                EcosystemPatch::try_from(&cfg).unwrap().context_token,
                Some(token)
            );
        }
        for bad in [
            "",
            "mypkg..detach",
            "mypkg.detach()",
            "1reset",
            "mypkg.trace.",
        ] {
            let cfg = EcosystemOverride {
                symbol: "mypkg.f".into(),
                context_token: Some(reset(bad)),
                ..EcosystemOverride::default()
            };
            assert!(
                matches!(EcosystemPatch::try_from(&cfg), Err(KbError::InvalidTokenReset(r)) if r == bad),
                "{bad}"
            );
        }
        // Keys left out stay unset.
        let bare = EcosystemOverride {
            symbol: "mypkg.f".into(),
            ..EcosystemOverride::default()
        };
        assert_eq!(
            EcosystemPatch::try_from(&bare).unwrap(),
            EcosystemPatch {
                symbol: "mypkg.f".into(),
                ..EcosystemPatch::default()
            }
        );
        for bad in ["blocking-net", "BlockingNet", "network", ""] {
            let cfg = EcosystemOverride {
                symbol: "mypkg.f".into(),
                effects: Some(vec!["sleep".into(), bad.into()]),
                ..EcosystemOverride::default()
            };
            let result = EcosystemPatch::try_from(&cfg);
            assert!(
                matches!(&result, Err(KbError::InvalidEffect(name)) if name == bad),
                "{bad}: {result:?}"
            );
        }
    }

    /// The calls that import a module by name, and the distributions installing modules under
    /// other names, as the built-in catalog lists them.
    #[test]
    fn module_loads_and_providing_distributions() {
        let kb = EffectiveEcosystemKb::load_builtin(&[]).unwrap();
        let loads = |symbol: &str| {
            kb.lookup(symbol)
                .and_then(|e| e.loads_module.as_deref().cloned())
        };
        assert_eq!(
            loads("importlib.import_module"),
            Some(LoadsModule {
                name: slot(0, "name"),
                package: Some(slot(1, "package")),
                level: None,
                fromlist: None,
            })
        );
        assert_eq!(
            loads("builtins.__import__"),
            Some(LoadsModule {
                name: slot(0, "name"),
                package: None,
                level: Some(slot(4, "level")),
                fromlist: Some(slot(3, "fromlist")),
            })
        );
        assert_eq!(loads("importlib.util.find_spec"), None);
        assert!(kb.may_load_module("import_module") && kb.may_load_module("__import__"));
        assert!(!kb.may_load_module("find_spec"));
        for (module, distributions) in [
            ("yaml", vec!["PyYAML"]),
            ("yaml.loader", vec!["PyYAML"]),
            ("yamlish", vec![]),
            ("cv2", vec!["opencv-python", "opencv-python-headless"]),
            ("google.protobuf.message", vec!["protobuf"]),
            ("google", vec![]),
            ("requests", vec![]),
        ] {
            assert_eq!(
                kb.distributions_providing(module).collect::<Vec<_>>(),
                distributions,
                "{module}"
            );
        }
    }

    /// heki's own catalogs not loading is a bug of heki: the help says where to report it.
    #[test]
    fn a_catalog_that_does_not_parse_asks_for_a_report() {
        let error = KbError::Toml {
            file: "kb/x.toml",
            cause: toml::from_str::<toml::Table>("x").unwrap_err(),
        };
        let problem = error.explain();
        assert_eq!(problem.docs, None);
        assert!(
            problem.help[0].ends_with(heki_env::problem::ISSUES),
            "{problem:?}"
        );
    }

    #[test]
    fn every_effect_name_parses_back() {
        for kind in ExecEffectKind::ALL {
            assert_eq!(ExecEffectKind::from_kb_name(kind.name()).ok(), Some(*kind));
        }
        // The starts come from `[[starts]]` rows, never from a list of effects.
        for kind in [ExecEffectKind::ProcessStart, ExecEffectKind::ThreadStart] {
            assert!(
                ExecEffectKind::from_kb_name(kind.name()).is_err(),
                "{kind:?}"
            );
        }
    }

    /// A `[[starts]]` row names the methods ending its party exactly when it names the object
    /// they are called on, and a call waiting for its party names neither.
    #[test]
    fn a_start_row_names_its_ends_with_its_object() {
        let kb = EffectiveEcosystemKb::load_builtin(&[]).unwrap();
        assert!(kb.starts("subprocess.Popen").is_some());
        for row in kb.starts.values() {
            assert_eq!(row.handle.is_some(), !row.ends.is_empty(), "{}", row.symbol);
            assert!(!(row.waits && row.handle.is_some()), "{}", row.symbol);
        }
    }
}
