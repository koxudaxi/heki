//! Size and lifetime facts both lanes share, decided from the code (Profitability and Advisory
//! noise only, NEVER a Soundness premise): how many items a container can hold for its whole
//! life, how many times a loop runs, what a loop's own test caps, and whether a value outlives
//! one iteration of a loop.
//!
//! - A container is *small* when every object a variable may hold comes from a display (list,
//!   tuple, set, or dict literal without `*` / `**` unpacking), a string constant, a builtin
//!   constructor (`list`, `tuple`, `set`, `frozenset`, `dict`, `sorted`) of an iterable the code
//!   fixes, a slice with constant bounds (`xs[:3]`), a comprehension, or a module constant bound
//!   to one ([`ModuleConstants::displays`]), holding at most [`SMALL_MAX`] items, and nothing can
//!   grow it past that: no alias of it is grown in place, stored, captured, returned, or passed
//!   to code other than read-only builtins (a `*x` argument passes its items), except by adding
//!   items to a new object a fixed number of times (`out.append(x)` in a loop over a small
//!   display, as a comprehension does). Shrinking it (`pop`, `remove`, `del x[i]`, `x[1:]`)
//!   keeps it small; tuples and strings are fixed whatever their uses.
//! - A loop's trip count is fixed by the code when its iterable is small, `range(...)` of
//!   integer constants (module constants included), or `enumerate` / `zip` / `reversed` /
//!   `sorted` / `list` / `map` / `.items()` / ... of such iterables ([`FnIndex::iter_bound`]),
//!   or when a test every path to the loop passes caps the iterable's length
//!   (`if len(cards) > 6: raise ...`, `if tuple(ops) != NAMES: raise ...`,
//!   [`FnIndex::guarded_len`]). A `range` or slice stop that `min` caps with a constant
//!   (`rows[:min(n, 3)]`) only caps the count.
//! - `while len(acc) < N` (also one `and` operand) with a constant `N` of at most
//!   [`LEN_CAP_MAX`] caps `acc` ([`crate::NaturalLoop::len_caps`]).

mod origin;
mod paths;

pub use origin::{Carries, ItemOrigin, ItemOrigins, ItemSource};
pub use paths::{Decided, ModuleBindings, Must, PathReader, Paths, Progress};

use crate::walk::{
    Answer, Budget, Def, Facts, FnShape, Recursion, Sparse, Use, Visit, fixpoint, reach,
};
use crate::{
    BinOpKind, BlockId, BuiltinKind, CompareOpKind, ConstLiteral, DictEntry, FunctionId,
    FunctionKind, Inst, InstKind, IrFunction, LenCap, LoopBound, NaturalLoop, Terminator,
    UnaryOpKind, VarId,
};
use heki_ast::Span;
use rustc_hash::{FxHashMap, FxHashSet};
use serde::{Deserialize, Serialize};
use std::cell::{Cell, OnceCell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::hash::Hash;
use std::rc::Rc;
use std::sync::Arc;

/// The most items a container display, or a loop's fixed trip count, may have to count as
/// small: enough for the tables code spells out by hand (the months, the HTTP methods, a list
/// of operation names), so that a loop over one is not data-sized and a scan of one costs a
/// fixed factor.
pub const SMALL_MAX: u32 = 16;

/// The largest constant `N` of a `while len(acc) < N` test that caps `acc` (one page: the
/// accumulator never re-copies more than that).
pub const LEN_CAP_MAX: u32 = 4096;

/// The length a check constructing an instance caps a list at (a pydantic `Field(max_length=N)`,
/// a `__post_init__` raising above `N` items), as the declarations record it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CheckedLen {
    /// The cap's value: an integer literal, or a module constant ([`ModuleConstants::ints`]).
    At(u32),
    /// A cap whose value heki does not read (a name bound more than once or imported, an
    /// attribute, a call): it may be [`SMALL_MAX`] or fewer as well as more.
    Unread,
}

impl CheckedLen {
    /// The cap when it is [`SMALL_MAX`] or fewer.
    pub fn small(self) -> Option<u32> {
        match self {
            Self::At(n) if n <= SMALL_MAX => Some(n),
            _ => None,
        }
    }

    /// Where the cap stands for the question whether the list holds [`SMALL_MAX`] items or
    /// fewer: a small cap by its value, then an unread one, then a larger one by its value.
    fn rank(self) -> (u8, u32) {
        match (self, self.small()) {
            (_, Some(n)) => (0, n),
            (Self::Unread, None) => (1, 0),
            (Self::At(n), None) => (2, n),
        }
    }

    /// The cap two checks of one list give together: the tighter (an unread cap beside a
    /// larger one may be small).
    pub fn both(self, other: Self) -> Self {
        std::cmp::min_by_key(self, other, |c| c.rank())
    }

    /// The cap a list checked by one of two checks has: the looser (an unread cap beside a
    /// small one may be larger).
    pub fn either(self, other: Self) -> Self {
        std::cmp::max_by_key(self, other, |c| c.rank())
    }
}

/// Builtins that only read a container passed to them (iterate it, measure it, copy it): an
/// argument of theirs is not grown.
const READ_ONLY_BUILTINS: &[&str] = &[
    "all",
    "any",
    "ascii",
    "bool",
    "dict",
    "enumerate",
    "filter",
    "format",
    "frozendict",
    "frozenset",
    "hash",
    "id",
    "isinstance",
    "iter",
    "len",
    "list",
    "map",
    "max",
    "min",
    "print",
    "range",
    "repr",
    "reversed",
    "set",
    "sorted",
    "str",
    "sum",
    "tuple",
    "type",
    "zip",
];

/// The names Python 3.11 binds in `builtins` (every later version binds them too), sorted,
/// without the module attributes every module binds for itself (`__name__`, `__doc__`,
/// `__package__`, `__loader__`, `__spec__`).
const BUILTIN_NAMES: &[&str] = &[
    "ArithmeticError",
    "AssertionError",
    "AttributeError",
    "BaseException",
    "BaseExceptionGroup",
    "BlockingIOError",
    "BrokenPipeError",
    "BufferError",
    "BytesWarning",
    "ChildProcessError",
    "ConnectionAbortedError",
    "ConnectionError",
    "ConnectionRefusedError",
    "ConnectionResetError",
    "DeprecationWarning",
    "EOFError",
    "Ellipsis",
    "EncodingWarning",
    "EnvironmentError",
    "Exception",
    "ExceptionGroup",
    "False",
    "FileExistsError",
    "FileNotFoundError",
    "FloatingPointError",
    "FutureWarning",
    "GeneratorExit",
    "IOError",
    "ImportError",
    "ImportWarning",
    "IndentationError",
    "IndexError",
    "InterruptedError",
    "IsADirectoryError",
    "KeyError",
    "KeyboardInterrupt",
    "LookupError",
    "MemoryError",
    "ModuleNotFoundError",
    "NameError",
    "None",
    "NotADirectoryError",
    "NotImplemented",
    "NotImplementedError",
    "OSError",
    "OverflowError",
    "PendingDeprecationWarning",
    "PermissionError",
    "ProcessLookupError",
    "RecursionError",
    "ReferenceError",
    "ResourceWarning",
    "RuntimeError",
    "RuntimeWarning",
    "StopAsyncIteration",
    "StopIteration",
    "SyntaxError",
    "SyntaxWarning",
    "SystemError",
    "SystemExit",
    "TabError",
    "TimeoutError",
    "True",
    "TypeError",
    "UnboundLocalError",
    "UnicodeDecodeError",
    "UnicodeEncodeError",
    "UnicodeError",
    "UnicodeTranslateError",
    "UnicodeWarning",
    "UserWarning",
    "ValueError",
    "Warning",
    "ZeroDivisionError",
    "__build_class__",
    "__debug__",
    "__import__",
    "abs",
    "aiter",
    "all",
    "anext",
    "any",
    "ascii",
    "bin",
    "bool",
    "breakpoint",
    "bytearray",
    "bytes",
    "callable",
    "chr",
    "classmethod",
    "compile",
    "complex",
    "copyright",
    "credits",
    "delattr",
    "dict",
    "dir",
    "divmod",
    "enumerate",
    "eval",
    "exec",
    "exit",
    "filter",
    "float",
    "format",
    "frozendict",
    "frozenset",
    "getattr",
    "globals",
    "hasattr",
    "hash",
    "help",
    "hex",
    "id",
    "input",
    "int",
    "isinstance",
    "issubclass",
    "iter",
    "len",
    "license",
    "list",
    "locals",
    "map",
    "max",
    "memoryview",
    "min",
    "next",
    "object",
    "oct",
    "open",
    "ord",
    "pow",
    "print",
    "property",
    "quit",
    "range",
    "repr",
    "reversed",
    "round",
    "set",
    "setattr",
    "slice",
    "sorted",
    "staticmethod",
    "str",
    "sum",
    "super",
    "tuple",
    "type",
    "vars",
    "zip",
];

/// Whether Python binds `name` in `builtins` (`len`, `ValueError`), unlike a name a module
/// loads that nothing heki sees binds (one a star import or `globals()` may bind).
pub fn is_builtin_name(name: &str) -> bool {
    BUILTIN_NAMES.binary_search(&name).is_ok()
}

/// Whether the builtin function or type `name` only reads a container passed to it
/// (`READ_ONLY_BUILTINS`): it keeps no reference through which the container changes later.
pub fn is_read_only_builtin(name: &str) -> bool {
    READ_ONLY_BUILTINS.contains(&name)
}

/// Methods of the builtin containers that read their receiver or return a new object.
const READING_METHODS: &[&str] = &[
    "__contains__",
    "__getitem__",
    "__iter__",
    "__len__",
    "copy",
    "count",
    "difference",
    "get",
    "index",
    "intersection",
    "isdisjoint",
    "issubset",
    "issuperset",
    "items",
    "keys",
    "symmetric_difference",
    "union",
    "values",
];

/// Methods of the builtin containers that change their receiver without adding an item to it
/// (they remove items or reorder them).
const SHRINKING_METHODS: &[&str] = &[
    "clear",
    "difference_update",
    "discard",
    "intersection_update",
    "pop",
    "popitem",
    "remove",
    "reverse",
    "sort",
];

/// Methods of the builtin containers that may add an item to their receiver.
const GROWING_METHODS: &[&str] = &[
    "__iadd__",
    "__init__",
    "__ior__",
    "__ixor__",
    "__setitem__",
    "add",
    "append",
    "appendleft",
    "extend",
    "extendleft",
    "insert",
    "setdefault",
    "symmetric_difference_update",
    "update",
];

/// `method` of a builtin container never adds an item to its receiver.
fn non_growing(method: &str) -> bool {
    READING_METHODS.contains(&method) || SHRINKING_METHODS.contains(&method)
}

/// Builtins whose result yields at most the items of their one iterable argument.
const SAME_ITEMS: &[&str] = &[
    "reversed",
    "iter",
    "list",
    "tuple",
    "set",
    "frozendict",
    "frozenset",
    "dict",
];

/// The most times a loop runs, as the code bounds it ([`FnIndex::fixed_trips`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Trips {
    /// The code fixes the count, whatever the input: its iterable is built from constants
    /// (`range(1000)`, a display, a string constant), a test pins its length (`len(x) == 40`),
    /// or a counter the code starts and steps runs it. The loop may still leave earlier.
    Fixed(u32),
    /// A constant only caps what may be input: a length test (`if len(x) > 1000: raise`), a
    /// slice (`rows[:100]`), a `zip` with an iterable the code does not bound. An upper bound,
    /// not a fixed count.
    Capped(u32),
    /// The code may fix a small count, or none: a slice ends at a small cap that may be negative
    /// (`rows[:min(n, 3)]` holds all but the last row for `n = -1`).
    MayBeSmall,
}

impl Trips {
    fn of(n: u32, fixed: bool) -> Self {
        if fixed {
            Self::Fixed(n)
        } else {
            Self::Capped(n)
        }
    }

    /// The most times the loop runs, when the code bounds it.
    pub fn at_most(self) -> Option<u32> {
        match self {
            Self::Fixed(n) | Self::Capped(n) => Some(n),
            Self::MayBeSmall => None,
        }
    }
}

/// A read down attributes and constant keys from a root ([`FnIndex::access_path`]).
#[derive(Debug, Clone, PartialEq, Eq)]
struct AccessPath {
    root: VarId,
    /// From the value up to the root.
    keys: Vec<PathKey>,
    /// The default of a last read by `get(key, default)`.
    default: Option<VarId>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum PathKey {
    Attr(String),
    Str(String),
    Int(i64),
}

/// How many reads an access path may chain.
const MAX_ACCESS_STEPS: u32 = 8;

/// The key a subscript or `get` reads: its string constant, or an integer the code fixes.
fn path_key(key_const: Option<&str>, index: Option<paths::Scalar<'_>>) -> Option<PathKey> {
    match (key_const, index) {
        (Some(k), _) | (None, Some(paths::Scalar::Str(k))) => Some(PathKey::Str(k.to_owned())),
        (None, Some(paths::Scalar::Int(n))) => Some(PathKey::Int(n)),
        _ => None,
    }
}

/// What a builtin wrapper of iterables yields ([`FnIndex::item_step`]).
#[derive(Debug, Clone, PartialEq, Eq)]
enum ItemStep {
    /// `range(...)` of these (unstarred) arguments.
    Range(Vec<VarId>),
    /// The items of one iterable, or pairs holding them: `list`, `tuple`, `set`, `frozenset`,
    /// `dict`, `iter`, `reversed`, `sorted`, `enumerate`, and `.items()` / `.keys()` /
    /// `.values()`.
    Same(VarId),
    /// Some of the items of one iterable: `filter`.
    Kept(VarId),
    /// One result per item of one iterable: `map` of one.
    Mapped(VarId),
    /// Tuples of the items of these (unstarred) iterables, as many as the shortest yields: `zip`.
    Zip(Vec<VarId>),
}

/// Whether the iterable a copy root defines yields an item ([`FnIndex::yields_an_item`]).
#[derive(Debug, Clone, Copy)]
struct RootItems {
    yields: bool,
    /// A list, set, or dict display: the answer holds only for an iteration that is its one
    /// reader, so that nothing changes it first.
    changeable: bool,
}

/// A display (or several, merged by control flow) that nothing grows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SmallDisplay {
    /// The builtin kinds of the displays (sorted).
    pub kinds: Vec<BuiltinKind>,
    /// The most items any of them holds.
    pub len: u32,
}

impl SmallDisplay {
    /// Every display is of one of `kinds`.
    pub fn is_of(&self, kinds: &[BuiltinKind]) -> bool {
        self.kinds.iter().all(|k| kinds.contains(k))
    }

    /// Every display is a tuple or a string: no use of one can change its size.
    pub fn is_immutable(&self) -> bool {
        !self.kinds.is_empty() && self.kinds.iter().all(|k| is_immutable_kind(*k))
    }
}

fn is_immutable_kind(kind: BuiltinKind) -> bool {
    matches!(kind, BuiltinKind::Tuple | BuiltinKind::Str)
}

/// The names of the objects that tables of a module hold, or are copies of
/// ([`ModuleConstants::copied_tables`]). The names of an object are kept once, however many
/// tables hold it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SharedNames {
    /// By table, the places in [`Self::objects`] of the objects it is bound to or views.
    tables: BTreeMap<String, Vec<usize>>,
    /// By table, the places of the displays it copies.
    #[serde(default)]
    copies: BTreeMap<String, Vec<usize>>,
    /// By object, every name bound to it.
    objects: Vec<Vec<String>>,
}

impl SharedNames {
    pub const fn new() -> Self {
        Self {
            tables: BTreeMap::new(),
            copies: BTreeMap::new(),
            objects: Vec::new(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.tables.is_empty() && self.copies.is_empty()
    }

    /// The names other than `table` of the objects `table` holds or copies.
    pub fn others<'a>(&'a self, table: &'a str) -> impl Iterator<Item = &'a str> {
        let objects = [&self.tables, &self.copies]
            .into_iter()
            .filter_map(|places| places.get(table))
            .flatten();
        (objects.flat_map(|&object| &self.objects[object]))
            .map(String::as_str)
            .filter(move |name| *name != table)
    }

    /// The names other than `table` of the objects `table` is bound to or views: not of the
    /// display it copies (`HANDLERS = list(_d)` is another object than `_d`).
    pub fn aliases<'a>(&'a self, table: &'a str) -> impl Iterator<Item = &'a str> {
        let objects = self.tables.get(table).into_iter().flatten();
        (objects.flat_map(|&object| &self.objects[object]))
            .map(String::as_str)
            .filter(move |name| *name != table)
    }

    /// The same for the tables `keep` holds for.
    pub fn for_tables(&self, keep: impl Fn(&str) -> bool) -> Self {
        let mut kept = self.clone();
        kept.tables.retain(|table, _| keep(table));
        kept.copies.retain(|table, _| keep(table));
        if kept.is_empty() {
            kept.objects.clear();
        }
        kept
    }
}

/// Module-level names the code fixes: bound once, by the module body, outside loops, and
/// never rebound (no other store, `del`, `global` assignment, later star import, or dynamic
/// globals). A change through `globals()` that binds only names the namespace lacks (a module
/// `__getattr__` caching `globals()[name] = value`) leaves the names the body binds on every
/// path.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleConstants {
    /// Integer constants (`ATTEMPTS = 5`, `LIMIT = BASE * 2`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub ints: BTreeMap<String, i64>,
    /// Small displays that no function of the module grows ([`FnIndex::container_bound`]'s
    /// conditions, over every load of the name; tuples and strings whatever their uses).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub displays: BTreeMap<String, SmallDisplay>,
    /// What a comprehension lowered as a function of its own returns (before 3.12, a
    /// `__comp_<id>` call), by that function's id, when the code fixes its size.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub comprehensions: BTreeMap<u32, SmallDisplay>,
    /// String constants (`SCHEMA = "CREATE TABLE ..."`). A string is immutable, so the name
    /// holds this text whatever the code does with it. A name bound to another (`OLD =
    /// SCHEMA`) shares its text.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub strs: BTreeMap<String, Arc<str>>,
    /// Tuple displays of string constants, their items in order (`STATEMENTS = ("CREATE ...",
    /// ...)`): a tuple is immutable too. Aliases and items share the texts.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub str_tuples: BTreeMap<String, Arc<[Arc<str>]>>,
    /// The values of the [`Self::tables`] bound to a dict display, or a mapping proxy of one,
    /// whose every value is a string constant, in the order of its entries (`_LOADERS = {"enum":
    /// ".enum"}`): what reading an item of the table gives, whatever the key.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub str_tables: BTreeMap<String, Arc<[Arc<str>]>>,
    /// Boolean constants (`_IS_SYNC = False`), and `typing.TYPE_CHECKING`, which is false
    /// whenever the code runs: a name bound to it by `from typing import TYPE_CHECKING`, and
    /// `t.TYPE_CHECKING` for a name `t` bound to `import typing` (the dotted key).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub bools: BTreeMap<String, bool>,
    /// Float constants (`DELAY = 0.5`), the text of their literal.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub floats: BTreeMap<String, String>,
    /// Names fixed as those of the tables above are, bound to what another module binds, which
    /// only the declarations resolve: an import or an attribute of one (`KEY = OTHER` after
    /// `from pkg.keys import OTHER`, `KEY = keys.OTHER`), or a tuple display holding one
    /// (`RECORDS = (OTHER, "_number")`).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub imported: BTreeSet<String>,
    /// Names fixed as those of the tables above are, bound by an import to
    /// `types.MappingProxyType` (`false`) or to the module `types` (`true`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub proxy_imports: BTreeMap<String, bool>,
    /// Names fixed as those of the tables above are, bound on every path that finishes the module
    /// body to a tuple, list, set, or dict display (`FACTS = (Fact("a", 1), Fact("b", 2))`), to a
    /// `frozenset`, `set`, `tuple`, or `list` call of a tuple, list, or set display, or to
    /// `types.MappingProxyType` of a dict display, that nothing in the module changes, through
    /// any name bound to it (an item added, removed or replaced, the order changed): the
    /// display's items are what the name holds.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub tables: BTreeSet<String>,
    /// Names fixed as those of the tables above are (bound once, on every path that finishes the
    /// module body), bound to a dict display or a conditional expression of dict displays
    /// (`OPTIONS = {"slots": True} if new else {}`), that nothing in the module changes, each with
    /// the string keys any of the displays holds, sorted: a `**` unpacking of the name passes no
    /// other keyword. A display with another kind of key, a `**` entry, or a branch that is no
    /// display leaves the name out ([`ModuleConstants::mapping_keys`]).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub dict_keys: BTreeMap<String, Vec<String>>,
    /// The names the module body binds to an object other names hold (`_registry = _LAZY`, also
    /// on one path only, `_LAZY if ready else {}`), and the tables that show one through a
    /// mapping proxy or copy one (`_LAZY = frozenset(_names)`), each with those names: another
    /// module may change the object through them, for a copy in code that runs before it is made.
    #[serde(default, skip_serializing_if = "SharedNames::is_empty")]
    pub copied_tables: SharedNames,
    /// Names of the builtins the module may rebind: those it stores or deletes as globals, and
    /// all of them when it has a star import.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub shadowed: BTreeSet<String>,
    /// Module globals may be bound behind the IR (`exec`, or a change through the dict
    /// `globals()` returns: [`globals_writes`]): no builtin is trusted, and the tables above are
    /// empty, except where every such change binds only names the namespace lacks, which leaves
    /// the names the body binds on every path.
    /// (A `from m import *` only rebinds the public names bound before it, and the builtins.)
    #[serde(default)]
    pub dynamic: bool,
    /// The names the body binds stay fixed past the module's `__getattr__` only because Python
    /// alone calls it, for a missing name: it binds the global its argument names
    /// (`globals()[name] = value`), so a call by another module (`keys.__getattr__("KEY")`) may
    /// rebind any of them, also one declared `Final`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub getattr_rebinds: bool,
}

impl ModuleConstants {
    /// The keys the dict the module global `name` holds may have ([`Self::dict_keys`]).
    pub fn mapping_keys(&self, name: &str) -> Option<&[String]> {
        self.dict_keys.get(name).map(Vec::as_slice)
    }

    /// A global load of the builtin `name` in any code of the module finds the real builtin.
    pub fn trusts_builtin(&self, name: &str) -> bool {
        !self.dynamic && !self.shadowed.contains(name)
    }
}

/// Syntax-level loop facts the builder records for [`refine_loops`].
#[derive(Debug, Clone, Default)]
pub(crate) struct LoopHint {
    /// A `for` loop whose body is a retry body (a `try` that leaves the loop on success or
    /// sleeps in a handler): a fixed trip count makes it a retry loop.
    pub retry_body: bool,
    /// Spans of the `len(x) < N`-shaped comparisons a `while` test requires (the test itself
    /// or its `and` operands).
    pub cap_tests: Vec<Span>,
    /// The loop does not step through items: a `while` loop, or a `for` loop whose body never
    /// reads its target (`for _ in range(30):`). When every iteration of such a loop waits, it
    /// polls or retries, and when every iteration enters an `except` clause, it retries.
    pub repeats: bool,
    /// `while True:`: a loop that waits on every iteration is a resident one, not a retry.
    pub forever: bool,
}

/// The facts above for one function, computed on demand.
pub struct FnIndex<'a> {
    pub f: &'a IrFunction,
    /// The tables of `f` the facts' walks read, for the owner's other walks too.
    pub shape: FnShape<'a>,
    module: &'a ModuleConstants,
    /// [`Self::container_bound`] of each value asked so far. A value whose answer is being
    /// decided reads as not fixed: a size that depends on itself is not fixed by the code.
    bounds: RefCell<FxHashMap<VarId, Option<u32>>>,
    /// [`Self::trip_count`] of each loop (by its index in `f.loops`) asked so far, in the same
    /// way.
    trips: RefCell<FxHashMap<usize, Option<u32>>>,
    /// [`Self::display_at`] of each value and sink asked so far, in the same way: two lists that
    /// extend each other hold no display the code fixes.
    sink_displays: RefCell<FxHashMap<(VarId, Sink), Option<SmallDisplay>>>,
    /// Whether the walk of [`Self::fixed_trips`] took a slice's size only as one it may have.
    may_be_small: Cell<bool>,
    /// The questions of the three memos above being decided. Their decisions ask each other (the
    /// size of a list asks for the size of each list extending it) as deep as chains in the code
    /// go, which this keeps to a bounded depth on the native stack.
    sizes: Recursion<SizeQuestion>,
    /// The values whose length a test of `f` can cap (after copies): those it passes to `len()`
    /// and the operands of its equalities ([`Self::measured_by`]).
    measured: OnceCell<FxHashSet<VarId>>,
    /// The length caps the branches of `f` establish ([`Self::guarded_len`]).
    guards: OnceCell<Vec<LenGuard>>,
    /// The values its caller knows to be builtin containers ([`Self::with_containers`]).
    containers: FxHashSet<VarId>,
    /// The branches the code of `f` decides ([`Self::decided`]).
    decided: OnceCell<Decided>,
    /// The blocks every path to another block passes, over the path facts' graph
    /// ([`Self::every_path_passes`]); `None` past the budget of the walk.
    block_dominators: OnceCell<Option<paths::BlockDominators>>,
    /// The edges whose test leaves a value at 0 or more ([`Self::sign_tests`]); `None` past the
    /// budget of the walk.
    sign_tests: OnceCell<Option<FxHashMap<VarId, Vec<BlockId>>>>,
    /// The fixed trip counts `f.loops` record were decided with these constants (see
    /// [`Self::redeciding_trips`]).
    recorded_trips: bool,
    /// A length test against an integer the code does not fix reads it as [`SMALL_MAX`] (`if
    /// len(self.tags) > LIMIT: raise` with `LIMIT` imported): what
    /// [`Self::attr_len_caps_at_returns`] asks to tell whether such a test may cap a length at
    /// [`SMALL_MAX`] or fewer ([`Self::len_bound`]).
    unfixed_bound_small: bool,
}

/// The objects a variable may hold ([`FnIndex::origins`]).
#[derive(Default, Clone)]
struct Origins {
    len: u32,
    kinds: Vec<BuiltinKind>,
    /// The variables whose definition creates (or loads) one of the objects.
    roots: Vec<VarId>,
    /// The variables whose objects are collected (phis may share inputs: each is resolved
    /// once).
    resolved: FxHashSet<VarId>,
    /// Some object is a slice of a container of unknown kind (`xs[:3]`): its size is known,
    /// its kind is not.
    opaque: bool,
    /// Some object is not one this function makes for itself (a module constant's, which
    /// every call shares, or one it is handed): adding to it adds up beyond what this function
    /// counts.
    shared: bool,
}

impl Origins {
    fn add(&mut self, root: VarId, kind: BuiltinKind, len: usize) {
        self.len = self.len.max(u32::try_from(len).unwrap_or(u32::MAX));
        if !self.kinds.contains(&kind) {
            self.kinds.push(kind);
            self.kinds.sort_by_key(|k| *k as u8);
        }
        self.roots.push(root);
    }

    fn add_display(&mut self, root: VarId, d: &SmallDisplay) {
        for k in &d.kinds {
            self.add(root, *k, d.len as usize);
        }
        self.roots.dedup();
    }

    /// Tuples and strings only: nothing can change their size.
    fn immutable(&self) -> bool {
        !self.opaque && !self.kinds.is_empty() && self.kinds.iter().all(|k| is_immutable_kind(*k))
    }
}

/// `len(var) <= bound` on every path through the edge into `edge_to` (its one predecessor
/// branches on the test `cond`, which is `holds` on that edge, implying it).
#[derive(Debug, Clone, Copy)]
struct LenGuard {
    edge_to: BlockId,
    var: VarId,
    bound: u32,
    cond: VarId,
    holds: bool,
}

/// One cap per measured value, its smallest: the caps of one list all hold at once. Keeping
/// one per value bounds every list by the values the function measures, however often tests
/// repeat the same caps.
fn tightest(mut caps: Vec<(VarId, u32)>) -> Vec<(VarId, u32)> {
    caps.sort_unstable();
    caps.dedup_by_key(|(var, _)| *var);
    caps
}

/// The caps of [`FnIndex::implied_caps`] decided so far: per value and outcome (one being
/// decided implies nothing), and per block for the tests on the single-predecessor way into it.
#[derive(Default)]
struct CapWalk {
    values: FxHashMap<(VarId, bool), Vec<(VarId, u32)>>,
    blocks: FxHashMap<BlockId, Vec<(VarId, u32)>>,
}

/// Where a container's object may go without it counting as grown ([`FnIndex::growth`]):
/// the store that binds it (a module global or an attribute), or the function's return
/// (the result of a comprehension function).
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Sink {
    Store(BlockId, usize),
    Return,
}

/// A question of [`FnIndex`] whose answer is kept: [`FnIndex::container_bound`] of a value
/// asked at a depth, [`FnIndex::display_at`] of a value and a sink, and
/// [`FnIndex::trip_count`] of a loop.
#[derive(Clone, Copy)]
enum SizeQuestion {
    Bound(VarId, u32),
    Display(VarId, Sink),
    Trips(usize),
}

/// How [`FnIndex::non_negative`] decides an integer: a constant, `len(...)`, `max(...)` or
/// `min(...)` of the builtin over operands it decides in turn, or a test on the paths to it.
enum SignShape<'a> {
    Fixed(i64),
    Len,
    Max(&'a [VarId]),
    Min(&'a [VarId]),
    Tested,
}

/// The stop [`FnIndex::int_cap`] caps: a negative `range` stop gives no items, a negative slice
/// stop counts from the end (of the container the slice reads, which may be empty there).
#[derive(Clone, Copy)]
enum CappedStop {
    Range,
    /// A slice of the container `of`. `may_be_negative`: a cap of [`SMALL_MAX`] or fewer counts
    /// even when an operand may be negative (the slice may then hold more items), for the
    /// question whether the code may fix the count ([`FnIndex::fixed_trips`]).
    Slice {
        of: VarId,
        may_be_negative: bool,
    },
}

/// The walk of [`FnIndex::lives_across`]: the phis it reached, and the answer of each
/// instruction.
#[derive(Default)]
struct Lifetimes {
    seen: FxHashSet<VarId>,
    answered: FxHashMap<VarId, (bool, bool)>,
}

/// The changes in place a function makes itself ([`FnIndex::changes_in_place`]).
#[derive(Default)]
pub struct InPlaceChanges<'a> {
    /// Each variable whose object a change may change, with the variables aliasing it in one
    /// step (a copy of it, a phi it enters) whose object a change may change too: a change of
    /// one of those changes the variable's object.
    pub aliased_by: FxHashMap<VarId, Vec<VarId>>,
    /// The changes that may add items, by the variable each changes the object of. A change
    /// that adds none (`del xs[k]`, `xs.remove(x)`) makes its variable one of `aliased_by` and
    /// is listed under no variable here.
    pub by_receiver: FxHashMap<VarId, Vec<&'a Inst>>,
}

/// What a walk for changes in place looks for ([`FnIndex::changed_vars`]).
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Change {
    /// A change that may add items: what a size bound must survive.
    Growth,
    /// Any change of the items, one that removes or reorders them too: what the rows of a
    /// table ([`ModuleConstants::tables`]) must survive.
    Contents,
    /// The object, a builtin container, gets to code heki does not follow, which may add items
    /// to it: every use [`Self::Growth`] looks for but the change an instruction makes itself
    /// ([`in_place_receiver`]), which heki reads ([`FnIndex::changes_in_place`]), and the read of
    /// an attribute that is no method changing it ([`reads_attribute`]).
    HandedOn,
}

/// The variable whose object `inst` changes in place itself, by a change that may add items: an
/// item store, a method that may grow its receiver, an in-place operator.
pub fn in_place_receiver(inst: &Inst) -> Option<VarId> {
    match &inst.kind {
        InstKind::SubscriptStore { obj, .. } => Some(*obj),
        InstKind::MethodCall { recv, method, .. } if !non_growing(method) => Some(*recv),
        InstKind::BinOp {
            lhs,
            in_place: true,
            ..
        } => Some(*lhs),
        _ => None,
    }
}

/// `inst` reads an attribute that is no method changing the object, a builtin container. A saved
/// one that gives its items (`get = table.get`) is a view of them ([`FnIndex::views`]).
fn reads_attribute(inst: &Inst) -> bool {
    let changing = [
        GROWING_METHODS,
        SHRINKING_METHODS,
        &["__delitem__", "popleft"],
    ];
    matches!(&inst.kind, InstKind::AttrLoad { attr, .. }
        if !changing.iter().any(|methods| methods.contains(&attr.as_str())))
}

/// The operand a change that adds no item changes: the container of a deleted item
/// (`del xs[k]`), the receiver of a method that removes or reorders items (`clear`, `pop`,
/// `sort`).
fn shrunk_operand(inst: &Inst) -> Option<VarId> {
    match &inst.kind {
        InstKind::SubscriptDelete { obj, .. } => Some(*obj),
        InstKind::MethodCall { recv, method, .. }
            if SHRINKING_METHODS.contains(&method.as_str()) =>
        {
            Some(*recv)
        }
        _ => None,
    }
}

/// Methods that add at most one item to the builtin container they are called on.
const ONE_ITEM_METHODS: &[(&str, usize)] = &[
    ("append", 1),
    ("add", 1),
    ("appendleft", 1),
    ("insert", 2),
    ("setdefault", 1),
    ("setdefault", 2),
];

/// The methods of a container that give one of its items, or a view of them.
const ITEM_METHODS: &[&str] = &["get", "items", "pop", "popitem", "setdefault", "values"];

/// What follows the name of a place in [`handed_on`] for the containers inside its container, once
/// for each level down to the first of them.
pub const INNER: &str = "[]";

/// Methods that add the items of their one argument.
const ITEMS_METHODS: &[&str] = &["extend", "update"];

/// The methods of a builtin container that only read the items of their arguments: they copy
/// them into the container or a new one, or compare them.
const COPYING_METHODS: &[&str] = &[
    "difference",
    "difference_update",
    "extend",
    "extendleft",
    "intersection",
    "intersection_update",
    "isdisjoint",
    "issubset",
    "issuperset",
    "symmetric_difference",
    "symmetric_difference_update",
    "union",
    "update",
];

/// How deep [`FnIndex::container_bound`] and [`FnIndex::iter_bound`] may ask each other
/// (`list(sorted(set(...)))` and the like); past it a size is not fixed.
const MAX_NESTED_SIZES: u32 = 16;

/// What one instruction adds to a grown value ([`FnIndex::growth_by`]): `None` when it adds nothing,
/// `Some(Some(n))` a fixed number, `Some(None)` a number the code does not fix.
type AddedBy<'a> =
    dyn FnMut(&Inst, (BlockId, usize), &FxHashSet<VarId>) -> Option<Option<u32>> + 'a;

impl<'a> FnIndex<'a> {
    pub fn new(f: &'a IrFunction, module: &'a ModuleConstants) -> Self {
        Self::with_shape(FnShape::new(f), module)
    }

    /// The facts of the function whose tables an owner built before.
    pub fn with_shape(shape: FnShape<'a>, module: &'a ModuleConstants) -> Self {
        Self {
            f: shape.f,
            shape,
            module,
            bounds: RefCell::default(),
            trips: RefCell::default(),
            sink_displays: RefCell::default(),
            may_be_small: Cell::new(false),
            sizes: Recursion::default(),
            measured: OnceCell::new(),
            guards: OnceCell::new(),
            containers: FxHashSet::default(),
            decided: OnceCell::new(),
            block_dominators: OnceCell::new(),
            sign_tests: OnceCell::new(),
            recorded_trips: true,
            unfixed_bound_small: false,
        }
    }

    /// This index where the values of `containers` are lists, deques, sets, or dicts, by their
    /// inferred types.
    pub fn with_containers(mut self, containers: FxHashSet<VarId>) -> Self {
        self.containers = containers;
        self
    }

    /// This index with the fixed trip counts `f.loops` record decided again from its
    /// constants, which lack some display the recorded counts may rest on.
    pub fn redeciding_trips(mut self) -> Self {
        self.recorded_trips = false;
        self
    }

    fn phi_incoming(&self, b: BlockId, i: u32) -> &'a [(BlockId, VarId)] {
        &self.f.block(b).phis[i as usize].incoming
    }

    /// The builtin a call names, when it is one of the read-only builtins these facts know and
    /// the real one: a global load of the callee's name that the module never rebinds.
    pub fn builtin(&self, callee_var: Option<VarId>, callee: &str) -> Option<&'a str> {
        match &self.shape.inst(callee_var?)?.kind {
            InstKind::LoadGlobal {
                name,
                is_lazy_import: false,
                ..
            } if name == callee
                && READ_ONLY_BUILTINS.contains(&name.as_str())
                && self.module.trusts_builtin(name) =>
            {
                Some(name.as_str())
            }
            _ => None,
        }
    }

    // ------------------------------------------------------------------------- containers

    /// An upper bound on the items `v` holds for its whole life, when it is small (see the
    /// module documentation): `None` when `v` may hold a container the code does not fix or
    /// that something may grow.
    pub fn container_bound(&self, v: VarId) -> Option<u32> {
        self.container_bound_nested(v, 0)
    }

    fn container_bound_nested(&self, v: VarId, depth: u32) -> Option<u32> {
        let q = SizeQuestion::Bound(v, depth);
        self.kept(&self.bounds, v, q, || self.decide_bound(v, depth))
    }

    /// The answer `memo` keeps for `key`, decided by `decide` the first time it is asked, as the
    /// question `q` of [`Self::sizes`]. A key asked while it is being decided reads as `None`.
    fn kept<K: Clone + Eq + Hash, A: Clone>(
        &self,
        memo: &RefCell<FxHashMap<K, Option<A>>>,
        key: K,
        q: SizeQuestion,
        decide: impl FnOnce() -> Option<A>,
    ) -> Option<A> {
        if let Some(known) = memo.borrow().get(&key) {
            return known.clone();
        }
        if self.sizes.outermost() {
            let replays = || Budget::of_function("heki_ir::facts::FnIndex::sizes", self.f);
            self.sizes.settle(q, replays, |q| self.ask_again(q));
            return memo.borrow().get(&key).cloned().flatten();
        }
        if !self.sizes.enter(q) {
            return None;
        }
        memo.borrow_mut().insert(key.clone(), None);
        let answer = decide();
        if !self.sizes.leave() {
            return None;
        }
        memo.borrow_mut().insert(key, answer.clone());
        answer
    }

    /// `walk` with the budget of one walk of a size decision, named `owner`: its own, or the one
    /// of the decisions run after a question waited ([`Recursion::replays`]).
    fn with_walk_budget<T>(&self, owner: &'static str, walk: impl FnOnce(&Budget) -> T) -> T {
        match self.sizes.replays() {
            Some(replays) => walk(replays),
            None => walk(&Budget::of_function(owner, self.f)),
        }
    }

    /// Ask `q` as [`Recursion::settle`] does: an open question's mark is removed first.
    fn ask_again(&self, q: SizeQuestion) {
        match q {
            SizeQuestion::Bound(v, depth) => {
                self.bounds.borrow_mut().remove(&v);
                self.container_bound_nested(v, depth);
            }
            SizeQuestion::Display(value, sink) => {
                self.sink_displays.borrow_mut().remove(&(value, sink));
                self.display_at(value, sink);
            }
            SizeQuestion::Trips(li) => {
                self.trips.borrow_mut().remove(&li);
                self.trip_count(li);
            }
        }
    }

    fn decide_bound(&self, v: VarId, depth: u32) -> Option<u32> {
        let mut origins = Origins::default();
        if !self.origins(v, &mut origins, &mut Vec::new(), depth)
            || origins.roots.is_empty()
            || origins.len > SMALL_MAX
        {
            return None;
        }
        let added = if origins.immutable() {
            0
        } else {
            self.growth(&origins, None, None)?
        };
        origins.len.checked_add(added).filter(|n| *n <= SMALL_MAX)
    }

    /// The display `value` holds when it is stored by the instruction at `sink` (a module
    /// global or an attribute), small and grown by nothing in this function besides that store
    /// and the items the function adds to it a fixed number of times.
    pub fn stored_display(&self, value: VarId, sink: (BlockId, usize)) -> Option<SmallDisplay> {
        self.display_at(value, Sink::Store(sink.0, sink.1))
    }

    /// What a comprehension function returns, when it is small: its accumulator, which its one
    /// `return` gives.
    fn returned_display(&self) -> Option<SmallDisplay> {
        let returned = self.f.blocks.iter().find_map(|bb| match bb.terminator {
            Terminator::Return(value) => value,
            _ => None,
        })?;
        self.display_at(returned, Sink::Return)
    }

    fn display_at(&self, value: VarId, sink: Sink) -> Option<SmallDisplay> {
        let q = SizeQuestion::Display(value, sink);
        self.kept(&self.sink_displays, (value, sink), q, || {
            self.decide_display(value, sink)
        })
    }

    fn decide_display(&self, value: VarId, sink: Sink) -> Option<SmallDisplay> {
        let mut origins = Origins::default();
        let loads = |o: &Origins| {
            o.roots.iter().any(|r| {
                matches!(
                    self.shape.inst(*r).map(|i| &i.kind),
                    Some(InstKind::LoadGlobal { .. })
                )
            })
        };
        if !self.origins(value, &mut origins, &mut Vec::new(), 0)
            || origins.roots.is_empty()
            || origins.opaque
            || origins.len > SMALL_MAX
            || loads(&origins)
        {
            return None;
        }
        let added = if origins.immutable() {
            0
        } else {
            self.growth(&origins, Some(sink), None)?
        };
        let len = origins.len.checked_add(added).filter(|n| *n <= SMALL_MAX)?;
        Some(SmallDisplay {
            kinds: origins.kinds,
            len,
        })
    }

    /// Nothing in this function grows the container a load (of a global or an attribute)
    /// produces, nor lets other code grow it.
    pub fn load_unchanged(&self, load: VarId) -> bool {
        !self.grows(&[load], &[], None)
    }

    /// Collect the objects `v` may hold into `out`: `false` when one of them is not a small
    /// display, a slice of one, or a small module constant. `stack`: the variables being
    /// resolved (a cycle through phis adds nothing). `depth`: how deep the size questions this
    /// one is part of already are.
    fn origins(&self, v: VarId, out: &mut Origins, stack: &mut Vec<VarId>, depth: u32) -> bool {
        if stack.contains(&v) || out.resolved.contains(&v) {
            return true;
        }
        if stack.len() > 32 {
            return false;
        }
        stack.push(v);
        let ok = match self.shape.def(v) {
            Def::Phi(b, i) => self
                .phi_incoming(b, i)
                .iter()
                .all(|&(_, x)| self.origins(x, out, stack, depth)),
            Def::Inst(b, i) => {
                self.inst_origins(v, &self.f.block(b).insts[i as usize], out, stack, depth)
            }
            Def::Param | Def::None => false,
        };
        stack.pop();
        // A variable that fails fails the whole walk: only resolved ones are kept.
        if ok {
            out.resolved.insert(v);
        }
        ok
    }

    fn inst_origins(
        &self,
        v: VarId,
        inst: &Inst,
        out: &mut Origins,
        stack: &mut Vec<VarId>,
        depth: u32,
    ) -> bool {
        match &inst.kind {
            InstKind::Copy { src, .. } => self.origins(*src, out, stack, depth),
            InstKind::AllocBuiltin {
                dst,
                kind:
                    kind @ (BuiltinKind::List
                    | BuiltinKind::Tuple
                    | BuiltinKind::Set
                    | BuiltinKind::Dict),
                elems,
            } if !self.f.starred.iter().any(|(d, _)| d == dst) => {
                out.add(v, *kind, elems.len());
                true
            }
            InstKind::DictLiteral { entries, .. }
                if entries
                    .iter()
                    .all(|e| matches!(e, DictEntry::KeyValue { .. })) =>
            {
                out.add(v, BuiltinKind::Dict, entries.len());
                true
            }
            InstKind::Const {
                literal: ConstLiteral::Str(s),
                ..
            } => {
                out.add(v, BuiltinKind::Str, s.chars().count());
                true
            }
            InstKind::Call {
                dst,
                callee_var,
                callee,
                args,
                kwargs,
                ..
            } => {
                if let Some(d) = comprehension_id(*callee_var, callee)
                    .and_then(|id| self.module.comprehensions.get(&id))
                {
                    out.add_display(v, d);
                    return true;
                }
                match self.constructed(*dst, *callee_var, callee, args, kwargs, depth) {
                    Some((kind, len)) => {
                        out.add(v, kind, len as usize);
                        true
                    }
                    None => false,
                }
            }
            // A slice is a new, smaller container of the same kind; with constant bounds it
            // holds at most as many items as they span, whatever it slices and however that
            // grows.
            InstKind::SubscriptLoad {
                obj,
                index,
                is_slice: true,
                ..
            } => match self.slice_len(*obj, *index, false) {
                Some(n) => {
                    match self.made_kind(*obj) {
                        Some(kind) => out.add(v, kind, n as usize),
                        None => {
                            out.opaque = true;
                            out.len = out.len.max(n);
                            out.roots.push(v);
                        }
                    }
                    true
                }
                None => {
                    out.roots.push(v);
                    self.origins(*obj, out, stack, depth)
                }
            },
            InstKind::LoadGlobal {
                name,
                is_lazy_import: false,
                ..
            } => match self.module.displays.get(name) {
                Some(d) => {
                    out.add_display(v, d);
                    out.shared = true;
                    true
                }
                None => false,
            },
            _ => false,
        }
    }

    /// The builtin kind of the container the instruction defining `v` (after copies) makes: a
    /// list, tuple, or set display, a string constant or an f-string that joins text, or a
    /// builtin constructor call (what a slice can slice).
    fn made_kind(&self, v: VarId) -> Option<BuiltinKind> {
        match &self.shape.inst(self.shape.copy_root(v))?.kind {
            InstKind::AllocBuiltin { kind, .. } => Some(*kind),
            InstKind::Const {
                literal: ConstLiteral::Str(_),
                ..
            }
            | InstKind::BuildString { .. } => Some(BuiltinKind::Str),
            InstKind::Call {
                callee_var, callee, ..
            } => match self.builtin(*callee_var, callee)? {
                "list" | "sorted" => Some(BuiltinKind::List),
                "tuple" => Some(BuiltinKind::Tuple),
                "set" | "frozenset" => Some(BuiltinKind::Set),
                "dict" => Some(BuiltinKind::Dict),
                _ => None,
            },
            _ => None,
        }
    }

    /// The kind and the most items of the new container a builtin constructor call builds:
    /// `list()`, `dict()`, or `list(x)` / `tuple(x)` / `set(x)` / `frozenset(x)` / `dict(x)` /
    /// `sorted(x)` of an iterable the code fixes.
    fn constructed(
        &self,
        dst: VarId,
        callee_var: Option<VarId>,
        callee: &str,
        args: &[VarId],
        kwargs: &[(Option<String>, VarId)],
        depth: u32,
    ) -> Option<(BuiltinKind, u32)> {
        let (name, kind) = self.constructor(dst, callee_var, callee, kwargs)?;
        let [arg] = args else {
            return (args.is_empty() && name != "sorted").then_some((kind, 0));
        };
        let n = self.iter_bound_depth(*arg, &mut |_| None, depth + 1, SMALL_MAX, &mut false)?;
        Some((kind, n))
    }

    /// The name and the kind of the builtin constructor a call `dst = callee(...)` makes a new
    /// container with, when it passes only the keywords the constructor takes (`key` and
    /// `reverse` to `sorted`, none to the others) and no starred first argument.
    fn constructor(
        &self,
        dst: VarId,
        callee_var: Option<VarId>,
        callee: &str,
        kwargs: &[(Option<String>, VarId)],
    ) -> Option<(&'a str, BuiltinKind)> {
        let name = self.builtin(callee_var, callee)?;
        let kind = self.made_kind(dst)?;
        let keywords_ok = match name {
            "sorted" => kwargs
                .iter()
                .all(|(k, _)| matches!(k.as_deref(), Some("key" | "reverse"))),
            _ => kwargs.is_empty(),
        };
        (keywords_ok && !self.f.is_starred(dst, 0)).then_some((name, kind))
    }

    /// The most items a slice of `obj` by the constant bounds `index` holds, whatever the length
    /// of `obj`: `[:k]`, `[a:b]`, `[-k:]`, `[-a:-b]` (a positive step divides them), also with a
    /// stop the code caps and cannot be negative (`[:min(3, k)]`, [`Self::int_cap`]).
    fn slice_len(&self, obj: VarId, index: VarId, may_be_negative: bool) -> Option<u32> {
        // A slice passes the tuple of its three bounds (`None` where one is left out).
        let parts: [VarId; 3] = self.shape.inst(index)?.kind.operands().try_into().ok()?;
        let bound = |v: VarId, int: &dyn Fn(VarId) -> Option<i64>| -> Result<Option<i64>, ()> {
            match &self.shape.inst(self.shape.copy_root(v)).map(|i| &i.kind) {
                Some(InstKind::Const {
                    literal: ConstLiteral::None,
                    ..
                }) => Ok(None),
                _ => int(v).map(Some).ok_or(()),
            }
        };
        let fixed = |v: VarId| self.fixed_int(v);
        let [lower, upper, step] = parts;
        let (lower, upper, step) = (
            bound(lower, &fixed),
            bound(upper, &|v| {
                self.int_cap(
                    v,
                    CappedStop::Slice {
                        of: obj,
                        may_be_negative,
                    },
                )
            }),
            bound(step, &fixed),
        );
        // A start the code does not fix leaves a stop that may be capped small.
        let lower = match lower {
            Err(()) if may_be_negative => None,
            lower => lower.ok()?,
        };
        let (upper, step) = (upper.ok()?, step.ok()?);
        let step = match step {
            None => 1,
            Some(s) if s > 0 => s,
            Some(_) => return None,
        };
        // A stop from the start caps the slice past its start; a start from the end caps it
        // before its stop (or the end).
        let from_start = upper
            .filter(|hi| *hi >= 0)
            .map(|hi| hi - lower.unwrap_or(0).max(0));
        let from_end = lower.filter(|lo| *lo < 0).map(|lo| {
            lo.saturating_neg()
                .saturating_add(upper.filter(|hi| *hi < 0).unwrap_or(0))
        });
        let span = from_start.into_iter().chain(from_end).min()?.max(0);
        let n = span.checked_add(step - 1)? / step;
        u32::try_from(n).ok()
    }

    /// The most items `origins` gain in this function besides their own: `None` when some
    /// alias of them may be grown without a fixed count (see [`Self::grows`]). A new object
    /// may gain items a fixed number of times: an `append` (`add`, `insert`, ...) or an
    /// item store into a dict counts once per run of its block, `extend(x)` / `update(x)` as
    /// many as `x` yields, and a block runs once per iteration of each loop around it that the
    /// object outlives ([`Self::runs`]). A shared object (a module constant's) gains none.
    /// `within`: the blocks to look at (by block id), all when `None`.
    fn growth(
        &self,
        origins: &Origins,
        sink: Option<Sink>,
        within: Option<&[bool]>,
    ) -> Option<u32> {
        // The methods of a container of unknown kind may add any number of items.
        if origins.shared || origins.opaque {
            return self.growth_by(origins, sink, within, &mut |_, _, _| None);
        }
        let kinds = &origins.kinds;
        let dict_only = !kinds.is_empty() && kinds.iter().all(|k| *k == BuiltinKind::Dict);
        self.growth_by(origins, sink, within, &mut |inst, at, alias| {
            let items = self.items_added(inst, at, alias, dict_only)?;
            let runs = self.runs(at.0, &origins.roots, alias);
            Some(runs.zip(items).and_then(|(runs, n)| n.checked_mul(runs)))
        })
    }

    /// [`Self::growth`], with the items each instruction reading an alias adds counted by
    /// `added_by` (`None`: the instruction adds none it counts, and is judged as any other
    /// reader; `Some(None)`: it adds a number the code does not fix). A question that counts
    /// nothing ([`Self::grows`]) passes one that never counts, and so asks none of the
    /// questions counting asks.
    fn growth_by(
        &self,
        origins: &Origins,
        sink: Option<Sink>,
        within: Option<&[bool]>,
        added_by: &mut AddedBy<'_>,
    ) -> Option<u32> {
        // Aliases past the walk's budget may be grown any number of times. A step per alias and
        // per instruction reading one is at most three per IR unit, which the budget of one walk
        // counts without ever reaching.
        let (alias, reading) =
            self.with_walk_budget("heki_ir::facts::FnIndex::growth", |budget| {
                let alias = self
                    .aliases(&origins.roots, budget)
                    .map(Some)
                    .open_means(None)?;
                if self.captured(&alias) {
                    return None;
                }
                // Only what reads an alias can grow it.
                let reading = self.reading(&alias, within);
                budget.take(reading.len()).then_some((alias, reading))
            })?;
        let kinds = &origins.kinds;
        let list_only =
            !origins.opaque && !kinds.is_empty() && kinds.iter().all(|k| *k == BuiltinKind::List);
        let mut added: u32 = 0;
        let mut ops = Vec::new();
        for (b, at) in reading {
            let bb = self.f.block(b);
            let Some(i) = at else {
                match &bb.terminator {
                    Terminator::Return(Some(v))
                        if sink == Some(Sink::Return) && alias.contains(v) => {}
                    Terminator::Return(Some(v)) | Terminator::Raise(Some(v))
                        if alias.contains(v) =>
                    {
                        return None;
                    }
                    _ => {}
                }
                continue;
            };
            let inst = &bb.insts[i];
            if sink == Some(Sink::Store(b, i)) {
                continue;
            }
            if let Some(items) = added_by(inst, (b, i), &alias) {
                added = added.checked_add(items?)?;
                if added > SMALL_MAX {
                    return None;
                }
                continue;
            }
            ops.clear();
            self.grown_operands(inst, list_only, &mut ops);
            if ops.iter().any(|v| alias.contains(v)) {
                return None;
            }
        }
        Some(added)
    }

    /// Whether some alias of `roots` (through copies and phis) may be grown: grown in place,
    /// stored, captured, returned, yielded, or passed to code other than read-only builtins.
    /// `kinds` are the containers' kinds (an element store keeps a list's size); `sink` is a
    /// store that is allowed (the global or attribute the display is bound to).
    fn grows(
        &self,
        roots: &[VarId],
        kinds: &[BuiltinKind],
        sink: Option<(BlockId, usize)>,
    ) -> bool {
        let origins = Origins {
            kinds: kinds.to_vec(),
            roots: roots.to_vec(),
            shared: true,
            ..Origins::default()
        };
        let sink = sink.map(|(b, i)| Sink::Store(b, i));
        (self.growth_by(&origins, sink, None, &mut |_, _, _| None)).is_none()
    }

    /// The instructions (`Some` index) and terminators (`None`) reading one of `alias`, in the
    /// blocks of `within` (by block id, all when `None`), in block order: the questions they
    /// ask keep the order of a scan of the function.
    fn reading(
        &self,
        alias: &FxHashSet<VarId>,
        within: Option<&[bool]>,
    ) -> Vec<(BlockId, Option<usize>)> {
        let mut reading: Vec<(BlockId, Option<usize>)> = (alias.iter())
            .flat_map(|v| self.shape.readers(*v))
            .filter_map(|u| match *u {
                Use::Inst(b, i) => Some((b, Some(i as usize))),
                Use::Terminator(b) => Some((b, None)),
                Use::Phi(..) => None,
            })
            .filter(|(b, _)| within.is_none_or(|w| w.get(b.0 as usize).copied().unwrap_or(false)))
            .collect();
        // A block's terminator comes after its instructions.
        reading.sort_unstable_by_key(|(b, i)| (*b, i.is_none(), *i));
        reading.dedup();
        reading
    }

    /// The variables that may hold the objects of `roots`: they, and the copies and phis of
    /// them (and `min` / `max` of several, which return one). Open past the walk's budget.
    fn aliases(&self, roots: &[VarId], budget: &Budget) -> Answer<FxHashSet<VarId>> {
        let f = self.f;
        let mut alias: FxHashSet<VarId> = FxHashSet::default();
        // A `min` of many aliases is reached once per argument: its arguments are indexed once,
        // not scanned at each. Only they are sources, not the callee or a keyword value.
        let mut arguments: FxHashMap<(BlockId, u32), FxHashSet<VarId>> = FxHashMap::default();
        let holders = |v: VarId, out: &mut Vec<VarId>| {
            for u in self.shape.readers(v) {
                match *u {
                    Use::Phi(b, k) => out.push(f.block(b).phis[k as usize].dst),
                    Use::Inst(b, k) => {
                        let Some((dst, sources)) =
                            self.alias_of_operands(&f.block(b).insts[k as usize])
                        else {
                            continue;
                        };
                        let source = match sources {
                            [only] => *only == v,
                            _ => (arguments.entry((b, k)))
                                .or_insert_with(|| sources.iter().copied().collect())
                                .contains(&v),
                        };
                        if source {
                            out.push(dst);
                        }
                    }
                    Use::Terminator(_) => {}
                }
            }
        };
        let walked = reach(budget, roots.iter().copied(), holders, |v| {
            alias.insert(v);
            Visit::<()>::Expand
        });
        walked.map(|_| alias)
    }

    /// Some of `alias` is a name a closure captures: anything may happen to it.
    fn captured(&self, alias: &FxHashSet<VarId>) -> bool {
        alias.iter().any(|v| {
            self.f
                .var_name(*v)
                .is_some_and(|n| self.f.captured_vars.iter().any(|c| c == n))
        })
    }

    /// The items `inst` (at `at`) adds to a container among `alias` that it is called on
    /// (`Some(None)`: a number the code does not fix), when it adds items and lets no alias go
    /// anywhere else; `None` when `inst` is no such addition (`dict_only`: the containers are
    /// dicts, so an item store adds at most one key).
    fn items_added(
        &self,
        inst: &Inst,
        at: (BlockId, usize),
        alias: &FxHashSet<VarId>,
        dict_only: bool,
    ) -> Option<Option<u32>> {
        match &inst.kind {
            InstKind::MethodCall {
                dst,
                recv,
                method,
                args,
                kwargs,
                ..
            } if alias.contains(recv)
                && kwargs.is_empty()
                && !args.iter().any(|a| alias.contains(a))
                && !(0..args.len()).any(|i| self.f.is_starred(*dst, i)) =>
            {
                if ONE_ITEM_METHODS.contains(&(method.as_str(), args.len())) {
                    Some(Some(1))
                } else if ITEMS_METHODS.contains(&method.as_str()) && args.len() == 1 {
                    // The argument is only read here (`extend([a, b])`, `update({"k": v})`).
                    Some(self.iter_bound(args[0], &mut |_| None).or_else(|| {
                        self.display_at(args[0], Sink::Store(at.0, at.1))
                            .map(|d| d.len)
                    }))
                } else {
                    None
                }
            }
            InstKind::SubscriptStore {
                obj, index, value, ..
            } if dict_only
                && alias.contains(obj)
                && !alias.contains(index)
                && !alias.contains(value) =>
            {
                Some(Some(1))
            }
            _ => None,
        }
    }

    /// How many times the block `b` runs for one object of `roots`: the product of the trip
    /// counts of the loops around `b` that some root is made outside of, or that carry an
    /// object of `alias` from one iteration to the next (a phi of the loop's header holds
    /// it). `None` when one of them is not fixed.
    fn runs(&self, b: BlockId, roots: &[VarId], alias: &FxHashSet<VarId>) -> Option<u32> {
        let made_in = |lp: &NaturalLoop| {
            roots.iter().all(|r| {
                let def = self.shape.def(*r);
                matches!(def, Def::Inst(rb, _) | Def::Phi(rb, _) if self.shape.in_body(lp, rb))
            })
        };
        let carried = |lp: &NaturalLoop| {
            self.f
                .block(lp.header)
                .phis
                .iter()
                .any(|p| alias.contains(&p.dst))
        };
        let mut n: u32 = 1;
        for (li, lp) in self.f.loops.iter().enumerate() {
            if self.shape.in_loop(li, b) && (!made_in(lp) || carried(lp)) {
                n = n.checked_mul(self.trip_count(li)?)?;
            }
        }
        Some(n)
    }

    /// The result of `inst` when it may be one of the objects of some of its operands: a
    /// copy, or `min` / `max` of several arguments, which returns one of them.
    fn alias_of_operands<'i>(&self, inst: &'i Inst) -> Option<(VarId, &'i [VarId])> {
        match &inst.kind {
            InstKind::Copy { dst, src } => Some((*dst, std::slice::from_ref(src))),
            InstKind::Call {
                dst,
                callee_var,
                callee,
                args,
                ..
            } if matches!(self.builtin(*callee_var, callee), Some("min" | "max")) => {
                Some((*dst, args))
            }
            _ => None,
        }
    }

    /// Whether the one instruction reading the value `v` is a call: a display written in it.
    fn only_called_with(&self, v: VarId) -> bool {
        matches!(self.shape.readers(v), [Use::Inst(b, i)]
            if matches!(self.f.block(*b).insts[*i as usize].kind, InstKind::Call { .. }))
    }

    /// Whether `v` is a builtin container: a display, a call of the builtin that makes one, or
    /// one of [`Self::with_containers`].
    fn is_container(&self, v: VarId) -> bool {
        self.containers.contains(&v)
            || match self.source(v).map(|i| &i.kind) {
                Some(InstKind::AllocBuiltin { .. } | InstKind::DictLiteral { .. }) => true,
                Some(InstKind::Call {
                    callee_var, callee, ..
                }) => matches!(
                    self.builtin(*callee_var, callee),
                    Some("dict" | "frozenset" | "list" | "set")
                ),
                _ => false,
            }
    }

    /// Whether `v` is an object this function makes, whichever path gives it: a container, what
    /// `sorted` or `dir` gives, a comprehension, or the result of an operator.
    fn is_new(&self, v: VarId) -> bool {
        let budget = Budget::of_function("heki_ir::facts::FnIndex::is_new", self.f);
        let made = |v: VarId| match self.shape.inst(v).map(|i| &i.kind) {
            Some(InstKind::Copy { .. } | InstKind::BinOp { .. }) => true,
            Some(InstKind::Call {
                callee_var, callee, ..
            }) if matches!(
                self.builtin(*callee_var, callee),
                Some("sorted" | "dir" | "tuple")
            ) =>
            {
                true
            }
            Some(kind) => kind.comprehension_operands().is_some() || self.is_container(v),
            None => matches!(self.shape.def(v), Def::Phi(..)),
        };
        self.alias_sources(&budget, vec![v], Change::Contents)
            .into_iter()
            .all(made)
    }

    /// Whether the call of `method` on `recv` only reads the items of its positional argument `i`
    /// ([`COPYING_METHODS`], `dict.fromkeys(names)`, which keeps its second argument as the value
    /// of every key).
    fn copies_argument(&self, recv: VarId, method: &str, i: usize) -> bool {
        match method {
            "fromkeys" => i == 0 && self.builtin(Some(recv), "dict").is_some(),
            _ => COPYING_METHODS.contains(&method) && self.is_container(recv),
        }
    }

    /// Push the operands of `inst` that it may grow or hand to code that may grow them
    /// (`list_only`: the containers are lists, so an element store by a constant index keeps
    /// their size).
    fn grown_operands(&self, inst: &Inst, list_only: bool, out: &mut Vec<VarId>) {
        let starred = |dst: VarId, i: usize| self.f.is_starred(dst, i);
        // A comprehension only iterates its outermost iterable; the others are the names its
        // body reads.
        if let Some((_, captured)) = inst.kind.comprehension_operands() {
            out.extend(captured);
            return;
        }
        match &inst.kind {
            InstKind::Copy { .. }
            | InstKind::MakeIter { .. }
            | InstKind::MakeGenExpr { .. }
            | InstKind::IterNext { .. }
            | InstKind::Compare { .. }
            | InstKind::UnaryOp { .. }
            | InstKind::Convert { .. }
            | InstKind::Format { .. }
            | InstKind::BuildString { .. }
            | InstKind::SubscriptLoad { .. }
            | InstKind::SubscriptDelete { .. }
            | InstKind::AttrDelete { .. }
            | InstKind::Delete { .. }
            | InstKind::YieldFrom { .. }
            | InstKind::Const { .. }
            | InstKind::LoadGlobal { .. }
            | InstKind::LoadDeref { .. }
            | InstKind::LoadCell { .. }
            | InstKind::LoadName { .. }
            | InstKind::CatchException { .. }
            | InstKind::Import { .. } => {}
            InstKind::AttrStore { value, .. } => out.push(*value),
            InstKind::SubscriptStore {
                obj, index, value, ..
            } => {
                out.push(*value);
                let item_store = list_only && self.is_int_constant(*index);
                if !item_store {
                    out.push(*obj);
                }
            }
            InstKind::BinOp {
                lhs, rhs, in_place, ..
            } => {
                if *in_place {
                    out.push(*lhs);
                    out.extend((!self.is_container(*lhs)).then_some(*rhs));
                }
            }
            // A mapping proxy has no method that changes the dict it shows.
            InstKind::Call { dst, .. } | InstKind::MethodCall { dst, .. }
                if self.proxied(*dst).is_some() => {}
            InstKind::MethodCall {
                dst,
                recv,
                method,
                args,
                kwargs,
                ..
            } => {
                if !non_growing(method) {
                    out.push(*recv);
                }
                let str_recv = matches!(
                    self.shape.inst(*recv).map(|i| &i.kind),
                    Some(InstKind::Const {
                        literal: ConstLiteral::Str(_) | ConstLiteral::Bytes,
                        ..
                    })
                );
                if !str_recv {
                    out.extend(
                        args.iter()
                            .enumerate()
                            .filter(|(i, _)| !starred(*dst, *i))
                            .filter(|(i, _)| !self.copies_argument(*recv, method, *i))
                            .map(|(_, a)| *a),
                    );
                }
                // A `**mapping` is copied into the callee's keywords, as a `*items` is into its
                // arguments: the callee gets no way to change it.
                out.extend(kwargs.iter().filter(|(k, _)| k.is_some()).map(|(_, v)| *v));
            }
            InstKind::Call {
                dst,
                callee_var,
                callee,
                args,
                kwargs,
                ..
            } => {
                let reads_only = self
                    .builtin(*callee_var, callee)
                    .is_some_and(|n| READ_ONLY_BUILTINS.contains(&n));
                if !reads_only {
                    out.extend(
                        args.iter()
                            .enumerate()
                            .filter(|(i, _)| !starred(*dst, *i))
                            .map(|(_, a)| *a),
                    );
                }
                // A `**mapping` is copied into the callee's keywords, as a `*items` is into its
                // arguments: the callee gets no way to change it.
                out.extend(kwargs.iter().filter(|(k, _)| k.is_some()).map(|(_, v)| *v));
            }
            InstKind::AllocBuiltin { dst, elems, .. } => out.extend(
                elems
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| !starred(*dst, *i))
                    .map(|(_, e)| *e),
            ),
            InstKind::DictLiteral { entries, .. } => {
                for e in entries {
                    if let DictEntry::KeyValue { key, value } = e {
                        out.extend([*key, *value]);
                    }
                }
            }
            InstKind::MakeClosure { captured, .. } => out.extend(captured),
            // Binding a module constant: every load of it was checked (`module_constants`). An
            // import binding its name is another name of the imported global, not a new place
            // it escapes to.
            InstKind::StoreGlobal { name, value } => {
                let import_binding = matches!(
                    self.shape.inst(*value).map(|i| &i.kind),
                    Some(InstKind::Import { .. })
                ) && self.f.var_name(*value) == Some(name.as_str());
                if !self.module.displays.contains_key(name) && !import_binding {
                    out.push(*value);
                }
            }
            // A bound method (`f = xs.append`), a closure cell, a sent or awaited value, a
            // context manager: anything may happen to it.
            InstKind::AttrLoad { obj: v, .. }
            | InstKind::StoreDeref { value: v, .. }
            | InstKind::Await { value: v, .. }
            | InstKind::EnterWith { mgr: v, .. }
            | InstKind::ExitWith { mgr: v, .. } => out.push(*v),
            InstKind::Yield { value, .. } => out.extend(*value),
        }
    }

    /// [`Self::grown_operands`], and for [`Change::Contents`] the operands a change that adds
    /// no item changes too: the container of a deleted item (`del xs[k]`), the receiver of a
    /// method that removes or reorders items (`clear`, `pop`, `sort`). For [`Change::HandedOn`]
    /// without the receiver of the instruction's own change.
    fn changed_operands(&self, inst: &Inst, change: Change, out: &mut Vec<VarId>) {
        let start = out.len();
        self.grown_operands(inst, false, out);
        match change {
            Change::Growth => {}
            Change::Contents => out.extend(shrunk_operand(inst)),
            Change::HandedOn if reads_attribute(inst) => out.truncate(start),
            // Once: `xs.append(xs)` hands the list on too.
            Change::HandedOn => {
                let at = in_place_receiver(inst)
                    .and_then(|recv| out[start..].iter().position(|v| *v == recv));
                if let Some(at) = at {
                    out.remove(start + at);
                }
            }
        }
    }

    /// `v` is an integer literal (an item store `xs[0] = v` keeps a list's size).
    fn is_int_constant(&self, v: VarId) -> bool {
        let kind = self.shape.inst(v).map(|i| &i.kind);
        matches!(
            kind,
            Some(InstKind::Const {
                literal: ConstLiteral::Int(_),
                ..
            })
        )
    }

    /// The variables whose object something in this function may grow, directly or through an
    /// alias (copies and phis), for loads of several globals or attributes at once.
    pub fn grown_vars(&self) -> FxHashSet<VarId> {
        self.grown_vars_returning(true)
    }

    /// [`Self::grown_vars`], where a returned object counts as grown by the caller only when
    /// `returned_grows`: what a caller does with what it is handed back is the caller's.
    pub fn grown_vars_returning(&self, returned_grows: bool) -> FxHashSet<VarId> {
        self.changed_vars(returned_grows, Change::Growth)
    }

    /// The variables whose object something in this function may change as `change` says,
    /// directly or through an alias (copies and phis), where a returned object counts only
    /// when `returned_grows`.
    pub fn changed_vars(&self, returned_grows: bool, change: Change) -> FxHashSet<VarId> {
        let ops = self.escaping_operands(returned_grows, &FxHashSet::default(), change);
        let budget = Budget::of_function("heki_ir::facts::FnIndex::grown_vars", self.f);
        self.alias_sources(&budget, ops, change)
    }

    /// [`Self::changed_vars`] with every value bound to a name of the function: the attributes a
    /// class body binds. A binding is the named copy the builder makes of the value it stores
    /// (`handlers = HANDLERS`), or the read of a name the body binds itself before it binds it
    /// (`LoadName`), which a binding of the same name keeps (`HANDLERS = HANDLERS`). A load of
    /// a global is named for what it reads, and a new object built from it (`handlers =
    /// {**HANDLERS}`, `HANDLERS.copy()`) is no alias of it.
    pub fn changed_or_bound_vars(&self, change: Change) -> FxHashSet<VarId> {
        let mut ops = self.escaping_operands(true, &FxHashSet::default(), change);
        let f = self.f;
        ops.extend(
            (0..f.var_names.len())
                .map(|i| VarId(i as u32))
                .filter(|&v| {
                    f.var_name(v).is_some()
                        && matches!(
                            self.shape.inst(v).map(|i| &i.kind),
                            Some(InstKind::Copy { .. } | InstKind::LoadName { .. })
                        )
                }),
        );
        let budget = Budget::of_function("heki_ir::facts::FnIndex::grown_vars", self.f);
        self.alias_sources(&budget, ops, change)
    }

    /// Which of `targets` the function may change as `change` says (asked of them alone), where
    /// a store binding one of the names `bound` is no place its value escapes to: the
    /// caller checks every load of those names ([`ModuleConstants::tables`]). Only an operand
    /// that is one of `targets` or an alias (a copy or a phi) can lead to one, so the walk
    /// starts from those and its steps follow the aliases of the targets, not every value the
    /// body hands on (a module listing thousands of strings walks none of them).
    pub fn changed_of(
        &self,
        bound: &FxHashSet<&str>,
        targets: &FxHashSet<VarId>,
        change: Change,
    ) -> FxHashSet<VarId> {
        let mut ops = self.escaping_operands(true, bound, change);
        let mut sources = Vec::new();
        ops.retain(|v| {
            sources.clear();
            self.object_sources_of(*v, change, &mut sources);
            targets.contains(v) || !sources.is_empty()
        });
        let budget = Budget::of_function("heki_ir::facts::FnIndex::grown_vars", self.f);
        let mut grown = self.alias_sources(&budget, ops, change);
        grown.retain(|v| targets.contains(v));
        grown
    }

    /// The values this function changes or hands to code that may change them as `change` says
    /// ([`Self::changed_operands`]), what it returns when `returned_grows`, what it raises, and
    /// its captured variables. A store binding one of the names `bound` is left out, and one
    /// giving an attribute its own object back hands nothing on ([`Self::stored_elsewhere`]).
    fn escaping_operands(
        &self,
        returned_grows: bool,
        bound: &FxHashSet<&str>,
        change: Change,
    ) -> Vec<VarId> {
        let f = self.f;
        let mut ops = Vec::new();
        let budget = OnceCell::new();
        let budget =
            || budget.get_or_init(|| Budget::of_function("heki_ir::facts::stored_elsewhere", f));
        for bb in &f.blocks {
            for inst in &bb.insts {
                match &inst.kind {
                    InstKind::StoreGlobal { name, .. } if bound.contains(name.as_str()) => {}
                    InstKind::AttrStore { obj, attr, value } if change == Change::HandedOn => {
                        self.stored_elsewhere(budget(), (*obj, attr, *value), &mut ops);
                    }
                    _ => self.changed_operands(inst, change, &mut ops),
                }
            }
            match &bb.terminator {
                Terminator::Return(Some(v)) if returned_grows => ops.push(*v),
                Terminator::Raise(Some(v)) => ops.push(*v),
                _ => {}
            }
        }
        let captured: FxHashSet<&str> = f.captured_vars.iter().map(String::as_str).collect();
        for (i, name) in f.var_names.iter().enumerate() {
            if name.as_deref().is_some_and(|n| captured.contains(n)) {
                ops.push(VarId(i as u32));
            }
        }
        ops
    }

    /// The changes this function itself makes in place: an item store (`xs[k] = v`), a call of
    /// a method that may add items (`append`, `update`, `setdefault`), or an in-place operator
    /// (`xs += ys`, which also binds its result again), on a variable or on an alias of it
    /// (copies and phis), and a change that adds no item (`del xs[k]`, `xs.remove(x)`,
    /// [`InPlaceChanges::by_receiver`]). What code the object is handed to or returned to does
    /// is not followed. `Open` past the budget: any change may change any variable.
    pub fn changes_in_place(&self) -> Answer<InPlaceChanges<'a>> {
        let mut by_receiver: FxHashMap<VarId, Vec<&'a Inst>> = FxHashMap::default();
        for inst in self.f.blocks.iter().flat_map(|b| &b.insts) {
            if let Some(recv) = in_place_receiver(inst) {
                by_receiver.entry(recv).or_default().push(inst);
            }
        }
        let shrunk: Vec<VarId> = (self.f.blocks.iter().flat_map(|b| &b.insts))
            .filter_map(shrunk_operand)
            .collect();
        let budget = Budget::of_function("heki_ir::facts::FnIndex::changes_in_place", self.f);
        let mut aliased_by: FxHashMap<VarId, Vec<VarId>> = FxHashMap::default();
        let mut sources = Vec::new();
        let walked = reach(
            &budget,
            by_receiver.keys().copied().chain(shrunk),
            |v, out| self.alias_sources_of(v, out),
            |v| {
                aliased_by.entry(v).or_default();
                sources.clear();
                self.alias_sources_of(v, &mut sources);
                for &source in &sources {
                    aliased_by.entry(source).or_default().push(v);
                }
                Visit::<()>::Expand
            },
        );
        walked.map(|_| InPlaceChanges {
            aliased_by,
            by_receiver,
        })
    }

    /// The variables `v` aliases in one step: the incoming values of a phi, the source of a copy.
    fn alias_sources_of(&self, v: VarId, out: &mut Vec<VarId>) {
        let f = self.f;
        match self.shape.def(v) {
            Def::Phi(b, k) => {
                out.extend(f.block(b).phis[k as usize].incoming.iter().map(|(_, x)| *x));
            }
            Def::Inst(b, k) => {
                if let Some((_, sources)) = self.alias_of_operands(&f.block(b).insts[k as usize]) {
                    out.extend(sources);
                }
            }
            Def::Param | Def::None => {}
        }
    }

    /// [`Self::alias_sources_of`], and for [`Change::HandedOn`] the object an in-place operator
    /// gives back (`t |= more`, then `return t`): its own change of it hands nothing on.
    fn object_sources_of(&self, v: VarId, change: Change, out: &mut Vec<VarId>) {
        self.alias_sources_of(v, out);
        if change == Change::HandedOn
            && let Some(InstKind::BinOp {
                lhs,
                in_place: true,
                ..
            }) = self.shape.inst(v).map(|i| &i.kind)
        {
            out.push(*lhs);
        }
    }

    /// [`Self::choices`], without what no code changes (a constant, an import, a function).
    fn objects(&self, budget: &Budget, value: VarId, out: &mut Vec<VarId>) -> bool {
        let all = self.choices(budget, value, out);
        out.retain(|v| {
            !matches!(
                self.shape.inst(*v).map(|i| &i.kind),
                Some(
                    InstKind::Const { .. } | InstKind::Import { .. } | InstKind::MakeClosure { .. }
                )
            )
        });
        all
    }

    /// Adds to `out` the objects `value` may be, by the instructions making or loading them: one
    /// for a name (`_d`), those of every path for a choice (`_d if ready else {}`). `false` when
    /// the choice has more than [`Self::MAX_CHOICE`] steps: `out` then has the objects of the
    /// first ones.
    fn choices(&self, budget: &Budget, value: VarId, out: &mut Vec<VarId>) -> bool {
        let root = self.shape.copy_root(value);
        let mut first = Vec::new();
        self.object_sources_of(root, Change::HandedOn, &mut first);
        if first.is_empty() {
            out.push(root);
            return true;
        }
        let sources = |v: VarId, next: &mut Vec<VarId>| {
            self.object_sources_of(v, Change::HandedOn, next);
            out.extend(next.is_empty().then_some(v));
        };
        let mut steps = 0;
        let walked = reach(budget, first, sources, |_| {
            steps += 1;
            match steps > Self::MAX_CHOICE {
                true => Visit::Stop(()),
                false => Visit::Expand,
            }
        });
        matches!(walked, Answer::Known(None))
    }

    /// What storing `value` in the attribute `attr` of `obj` hands on: not the object loaded
    /// from there, which only goes back (`self.rows += xs`, `self.rows = self.rows or []`).
    fn stored_elsewhere(
        &self,
        budget: &Budget,
        (obj, attr, value): (VarId, &str, VarId),
        out: &mut Vec<VarId>,
    ) {
        let holder = self.shape.copy_root(obj);
        let back = |v: &VarId| {
            matches!(
                self.shape.inst(*v).map(|i| &i.kind),
                Some(InstKind::AttrLoad { obj, attr: a, .. })
                    if a == attr && self.shape.copy_root(*obj) == holder
            )
        };
        let mut choices = Vec::new();
        match self.choices(budget, value, &mut choices) && choices.iter().any(back) {
            true => out.extend(choices.into_iter().filter(|v| !back(v))),
            false => out.push(value),
        }
    }

    /// The most steps [`Self::choices`] follows a choice: a chain of merges, each adding an
    /// object to those of the merge before it, would list every object for every merge.
    const MAX_CHOICE: usize = 32;

    /// The container `v` is an item of, or a view of its items: `TABLE` for `TABLE["a"]`,
    /// `TABLE.get("a")`, `TABLE.values()`, and `t` in `for _, t in TABLE.items()`.
    fn item_of(&self, v: VarId) -> Option<VarId> {
        let kind = |v: VarId| Some(&self.shape.inst(self.shape.copy_root(v))?.kind);
        // What an iterator goes over, and whether it gives pairs of a key and an item.
        let over = |iter: VarId| {
            let mut of = iter;
            if let Some(InstKind::MakeIter { iterable, .. }) = kind(iter) {
                of = *iterable;
            }
            match kind(of) {
                Some(InstKind::MethodCall { recv, method, .. })
                    if ["items", "values"].contains(&method.as_str()) =>
                {
                    (*recv, method == "items")
                }
                _ => (of, false),
            }
        };
        match kind(v)? {
            InstKind::SubscriptLoad { obj, .. } => Some(match kind(*obj) {
                Some(InstKind::IterNext { iter, .. }) if over(*iter).1 => over(*iter).0,
                _ => *obj,
            }),
            InstKind::IterNext { iter, .. } => Some(over(*iter).0),
            InstKind::MethodCall { recv, method, .. } => {
                ITEM_METHODS.contains(&method.as_str()).then_some(*recv)
            }
            _ => None,
        }
    }

    /// The mapping the mapping proxy `v` shows.
    fn proxied(&self, v: VarId) -> Option<VarId> {
        let (arg, wrapper) = table_wrapper(self, v)?;
        (wrapper == TableWrapper::MappingProxy).then_some(arg)
    }

    /// The container whose items `v` gives without a way to change it: the mapping a proxy shows,
    /// or the container of a saved method (`get = table.get`).
    fn shown(&self, v: VarId) -> Option<VarId> {
        match &self.source(v)?.kind {
            InstKind::AttrLoad { obj, attr, .. }
                if ITEM_METHODS.contains(&attr.as_str())
                    || ["__getitem__", "__iter__", "copy"].contains(&attr.as_str()) =>
            {
                Some(*obj)
            }
            _ => self.proxied(v),
        }
    }

    /// The views of a container the function makes ([`Self::shown`]): whoever gets one may change
    /// a container inside that one ([`Self::holding`]), which the view gives as it is
    /// (`view["a"]["run"] = run`).
    pub fn views(&self) -> impl Iterator<Item = VarId> {
        let insts = self.f.blocks.iter().flat_map(|b| &b.insts);
        (insts.filter_map(|inst| inst.kind.dst())).filter(|v| self.shown(*v).is_some())
    }

    /// The containers one of the objects `changed` is inside of, or a view of, with how many levels
    /// down it changes, the least of them: 1 for `TABLE` in `TABLE["a"]["run"] = run`, 2 for
    /// `MappingProxyType(TABLE["a"])`. Past the budget, every variable no level before had.
    pub fn holding(&self, changed: impl IntoIterator<Item = VarId>) -> FxHashMap<VarId, usize> {
        let held = |v: VarId| self.item_of(v).or_else(|| self.shown(v));
        let mut from: Vec<_> = changed.into_iter().filter_map(held).collect();
        let budget = Budget::of_function("heki_ir::facts::FnIndex::holding", self.f);
        let mut holding = FxHashMap::default();
        for depth in 1.. {
            let mut found = self.alias_sources(&budget, from, Change::Contents);
            found.retain(|v| !holding.contains_key(v));
            if found.is_empty() {
                break;
            }
            from = found.iter().filter_map(|v| self.item_of(*v)).collect();
            holding.extend(found.into_iter().map(|v| (v, depth)));
        }
        holding
    }

    /// `ops` and the variables they alias ([`Self::object_sources_of`], transitively): every
    /// variable when the walk runs past `budget`.
    fn alias_sources(&self, budget: &Budget, ops: Vec<VarId>, change: Change) -> FxHashSet<VarId> {
        let f = self.f;
        let mut grown: FxHashSet<VarId> = FxHashSet::default();
        // An alias's growth is its source's.
        let sources = |v: VarId, out: &mut Vec<VarId>| self.object_sources_of(v, change, out);
        let walked = reach(budget, ops, sources, |v| {
            grown.insert(v);
            Visit::<()>::Expand
        });
        // Past the budget, anything may be grown.
        match walked {
            Answer::Known(_) => grown,
            Answer::Open => (0..f.var_names.len()).map(|i| VarId(i as u32)).collect(),
        }
    }

    // ------------------------------------------------------------------------------ loops

    /// An upper bound on the items iterating `v` yields, when the code fixes it: a small
    /// container ([`Self::container_bound`], short strings and constant slices included),
    /// `range(...)` of integer constants, or a builtin wrapper of one (`enumerate`, `zip` of at least one, `reversed`,
    /// `sorted`, `list`, `tuple`, `set`, `frozenset`, `dict`, `iter`, `map` / `filter` of one
    /// iterable, `.items()` / `.keys()` / `.values()`). `leaf` decides a load of a global or an
    /// attribute this module's constants do not cover (the Advisory lane knows other modules),
    /// and what a call gives at most (the catalog knows library calls).
    pub fn iter_bound(&self, v: VarId, leaf: &mut dyn FnMut(&Inst) -> Option<u32>) -> Option<u32> {
        self.iter_bound_depth(v, leaf, 0, SMALL_MAX, &mut false)
    }

    /// [`Self::iter_bound`] as an index that has answered nothing yet gives it: the answers kept
    /// for earlier questions are dropped, the function's tables stay. An owner asking the
    /// function one question for each of its child scopes (the iterable each receives from it)
    /// builds the tables once and answers each as if it asked first, which an answer kept from
    /// another question may not: a size first reached past [`MAX_NESTED_SIZES`], or inside a
    /// cycle of sizes, is kept as not fixed.
    pub fn iter_bound_alone(
        &self,
        v: VarId,
        leaf: &mut dyn FnMut(&Inst) -> Option<u32>,
    ) -> Option<u32> {
        self.bounds.take();
        self.trips.take();
        self.sink_displays.take();
        self.iter_bound(v, leaf)
    }

    /// [`Self::iter_bound`] up to `cap` items. Past [`SMALL_MAX`] it also counts what holds any
    /// number of items the code fixes: a slice by constant bounds, a tuple display, a list or set
    /// display nothing grows, and a module's string and string-tuple constants. `capped` is set
    /// when the bound only caps what may be input (a slice, a `zip` with an iterable it does not
    /// bound) instead of coming from collections the code fixes.
    fn iter_bound_depth(
        &self,
        v: VarId,
        leaf: &mut dyn FnMut(&Inst) -> Option<u32>,
        depth: u32,
        cap: u32,
        capped: &mut bool,
    ) -> Option<u32> {
        if depth > MAX_NESTED_SIZES {
            return None;
        }
        if let Some(n) = self.container_bound_nested(v, depth) {
            return Some(n);
        }
        let inst = self.shape.inst(v)?;
        let within = |n: usize| u32::try_from(n).ok().filter(|n| *n <= cap);
        if let Some((step, built)) = self.item_step(inst) {
            if let (Some(constructor), Some(dst)) = (built, inst.kind.dst()) {
                self.not_grown(dst, constructor)?;
            }
            return match step {
                ItemStep::Range(args) => {
                    let (n, fixed) = self.range_items(&args)?;
                    *capped |= !fixed;
                    within(n as usize)
                }
                ItemStep::Same(x) | ItemStep::Kept(x) | ItemStep::Mapped(x) => {
                    self.iter_bound_depth(x, leaf, depth + 1, cap, capped)
                }
                ItemStep::Zip(args) => {
                    let bounds: Vec<Option<u32>> = args
                        .into_iter()
                        .map(|a| self.iter_bound_depth(a, leaf, depth + 1, cap, capped))
                        .collect();
                    *capped |= bounds.iter().any(Option::is_none);
                    bounds.into_iter().flatten().min()
                }
            };
        }
        let past_small = cap > SMALL_MAX;
        match &inst.kind {
            InstKind::Copy { src, .. } => self.iter_bound_depth(*src, leaf, depth + 1, cap, capped),
            InstKind::Const {
                literal: ConstLiteral::Str(s),
                ..
            } => within(s.chars().count()),
            InstKind::SubscriptLoad {
                obj,
                index,
                is_slice: true,
                ..
            } if past_small && !self.grows(&[v], &[], None) => {
                *capped = true;
                let n = self.slice_len(*obj, *index, true);
                let bound = n.is_none() || self.slice_len(*obj, *index, false).is_some();
                self.may_be_small.update(|was| was || !bound);
                n
            }
            InstKind::AllocBuiltin { dst, kind, elems }
                if past_small
                    && (0..elems.len()).all(|i| !self.f.is_starred(*dst, i))
                    && (is_immutable_kind(*kind) || !self.grows(&[v], &[*kind], None)) =>
            {
                within(elems.len())
            }
            InstKind::LoadGlobal {
                name,
                is_lazy_import: false,
                ..
            } if past_small
                && (self.module.strs.contains_key(name)
                    || self.module.str_tuples.contains_key(name)) =>
            {
                let n = self.module.strs.get(name).map_or_else(
                    || self.module.str_tuples.get(name).map_or(0, |t| t.len()),
                    |s| s.chars().count(),
                );
                within(n)
            }
            // A module body reads an imported name as a copy of its `Import`.
            InstKind::LoadGlobal { .. }
            | InstKind::LoadName { .. }
            | InstKind::AttrLoad { .. }
            | InstKind::Import { .. } => leaf(inst).filter(|n| *n <= cap),
            // What a call gives, when the reader sizes it, caps what may be input
            // (`fetchmany(3)` gives at most three rows).
            InstKind::Call { .. } | InstKind::MethodCall { .. } => {
                let n = leaf(inst).filter(|n| *n <= cap);
                *capped |= n.is_some();
                n
            }
            _ => None,
        }
    }

    /// Whether the iterable `v` yields an item, when that holds whatever the input, through
    /// copies: a tuple display or a string constant, a module's string or string-tuple constant,
    /// `range` of constants, or a list, set, or dict display that nothing reads but the
    /// iteration, so that nothing changes it first. The answer of each copy root is kept in
    /// `kept`: loops over one display ask it once, a step per operand of the root's definition
    /// taken from `budget`.
    fn yields_an_item(
        &self,
        v: VarId,
        kept: &mut FxHashMap<VarId, Option<RootItems>>,
        budget: &Budget,
    ) -> Option<bool> {
        let root = self.shape.copy_root(v);
        let items = *kept
            .entry(root)
            .or_insert_with(|| self.root_items(root, budget))
            .as_ref()?;
        (!items.changeable || root == v && self.shape.readers(root).len() == 1)
            .then_some(items.yields)
    }

    /// [`Self::yields_an_item`] of the definition of the copy root `root`. A display yields none
    /// when it has no item, and an item when one is not unpacked (`*rest`, `**more` may hold
    /// none). The upper bounds above say neither: a container they bound may be emptied, or
    /// grown elsewhere.
    fn root_items(&self, root: VarId, budget: &Budget) -> Option<RootItems> {
        let inst = self.shape.inst(root)?;
        budget.take(1 + inst.kind.operands().len()).then_some(())?;
        let of_display = |items: usize, plain: bool, changeable: bool| {
            let yields = plain.then_some(true).or((items == 0).then_some(false))?;
            Some(RootItems { yields, changeable })
        };
        let unchanging = |yields: bool| RootItems {
            yields,
            changeable: false,
        };
        match &inst.kind {
            InstKind::AllocBuiltin {
                dst,
                kind:
                    kind @ (BuiltinKind::Tuple
                    | BuiltinKind::List
                    | BuiltinKind::Set
                    | BuiltinKind::Dict),
                elems,
            } => {
                let plain = (0..elems.len()).any(|i| !self.shape.is_starred(*dst, i));
                of_display(elems.len(), plain, *kind != BuiltinKind::Tuple)
            }
            InstKind::DictLiteral { entries, .. } => {
                let plain = entries
                    .iter()
                    .any(|e| matches!(e, DictEntry::KeyValue { .. }));
                of_display(entries.len(), plain, true)
            }
            InstKind::Const {
                literal: ConstLiteral::Str(s),
                ..
            } => Some(unchanging(!s.is_empty())),
            InstKind::LoadGlobal {
                name,
                is_lazy_import: false,
                ..
            } => self
                .module
                .strs
                .get(name)
                .map(|s| !s.is_empty())
                .or_else(|| self.module.str_tuples.get(name).map(|t| !t.is_empty()))
                .map(unchanging),
            _ => match self.item_step(inst) {
                Some((ItemStep::Range(args), _)) => {
                    let ints: Vec<i64> = args
                        .iter()
                        .map(|a| self.fixed_int(*a))
                        .collect::<Option<_>>()?;
                    range_len(&ints).map(|n| unchanging(n > 0))
                }
                _ => None,
            },
        }
    }

    /// The builtin wrapper `inst` calls on iterables, with what it takes of them: the builtin
    /// that the module does not rebind, called in a form whose items the result follows. The
    /// constructor named second builds a new container whose items stay its input's only while
    /// nothing grows it ([`Self::not_grown`]).
    fn item_step(&self, inst: &Inst) -> Option<(ItemStep, Option<&'static str>)> {
        match &inst.kind {
            InstKind::Call {
                dst,
                callee_var,
                callee,
                args,
                kwargs,
                ..
            } => {
                let name = self.builtin(*callee_var, callee)?;
                let plain = |i: usize| {
                    args.get(i)
                        .copied()
                        .filter(|_| !self.shape.is_starred(*dst, i))
                };
                let keywords = |allowed: &[&str]| {
                    kwargs
                        .iter()
                        .all(|(k, _)| k.as_deref().is_some_and(|k| allowed.contains(&k)))
                };
                let step = match name {
                    "range" if kwargs.is_empty() && (1..=3).contains(&args.len()) => {
                        ItemStep::Range((0..args.len()).map(plain).collect::<Option<_>>()?)
                    }
                    "enumerate" if args.len() <= 2 && keywords(&["start"]) => {
                        ItemStep::Same(plain(0)?)
                    }
                    "sorted" if args.len() == 1 && keywords(&["key", "reverse"]) => {
                        return Some((ItemStep::Same(plain(0)?), Some("sorted")));
                    }
                    n if SAME_ITEMS.contains(&n) && args.len() == 1 && kwargs.is_empty() => {
                        let constructor = SAME_ITEMS.iter().find(|c| **c == n).copied();
                        return Some((ItemStep::Same(plain(0)?), constructor));
                    }
                    "map" if args.len() == 2 && kwargs.is_empty() => ItemStep::Mapped(plain(1)?),
                    "filter" if args.len() == 2 && kwargs.is_empty() => ItemStep::Kept(plain(1)?),
                    "zip" if keywords(&["strict"]) => {
                        ItemStep::Zip((0..args.len()).filter_map(plain).collect())
                    }
                    _ => return None,
                };
                Some((step, None))
            }
            InstKind::MethodCall {
                recv,
                method,
                args,
                kwargs,
                ..
            } if args.is_empty()
                && kwargs.is_empty()
                && matches!(method.as_str(), "items" | "keys" | "values") =>
            {
                Some((ItemStep::Same(*recv), None))
            }
            _ => None,
        }
    }

    /// `Some` unless `built`, the result of the builtin `constructor`, is a new mutable
    /// container that something may grow (`xs = list(src)` then `xs.extend(more)`): its
    /// items are then no longer its input's.
    fn not_grown(&self, built: VarId, constructor: &str) -> Option<()> {
        let kind = match constructor {
            "list" | "sorted" => BuiltinKind::List,
            "set" => BuiltinKind::Set,
            "dict" => BuiltinKind::Dict,
            // Immutable, or an iterator over its input.
            _ => return Some(()),
        };
        (!self.grows(&[built], &[kind], None)).then_some(())
    }

    /// The instruction defining the value `v` holds, through copies.
    fn source(&self, v: VarId) -> Option<&'a Inst> {
        self.shape.inst(self.shape.copy_root(v))
    }

    /// The value of an integer expression the code fixes: a literal, a module constant, or
    /// `+`, `-`, `*` and negation of them.
    pub fn fixed_int(&self, v: VarId) -> Option<i64> {
        self.fixed_int_with(v, &|inst| match &inst.kind {
            InstKind::LoadGlobal {
                name,
                is_lazy_import: false,
                ..
            } => self.module.ints.get(name).copied(),
            _ => None,
        })
    }

    /// The most the integer expression `v` can be, when the code caps it: a value
    /// [`Self::fixed_int`] fixes, or `min(...)` of the builtin with such an operand (`min(count,
    /// MAX_PER_RUN)`). The cap holds for the stop of a `range` whatever the other operands are,
    /// as a negative stop gives no items. A slice stop counts from the end when it is negative,
    /// so for one the cap holds only when every operand is 0 or more where the `min` runs
    /// ([`Self::non_negative`]), or on each path where it may not be, the container the slice
    /// reads is empty ([`Self::empty_where_negative`]).
    fn int_cap(&self, v: VarId, stop: CappedStop) -> Option<i64> {
        if let Some(n) = self.fixed_int(v) {
            return Some(n);
        }
        let InstKind::Call {
            dst,
            callee_var,
            callee,
            args,
            kwargs,
            ..
        } = &self.source(v)?.kind
        else {
            return None;
        };
        (args.len() >= 2
            && kwargs.is_empty()
            && (0..args.len()).all(|i| !self.f.is_starred(*dst, i))
            && self.builtin(*callee_var, callee) == Some("min"))
        .then_some(())?;
        let at = self.shape.defining(self.shape.copy_root(v)).map(|(b, _)| b);
        let counts_from_end = match stop {
            CappedStop::Range => false,
            CappedStop::Slice { of, .. } => !args.iter().all(|a| {
                self.non_negative(*a, at) || {
                    let budget = Budget::of_function(
                        "heki_ir::facts::FnIndex::empty_where_negative",
                        self.f,
                    );
                    self.empty_where_negative(*a, of, &budget)
                }
            }),
        };
        let cap = args.iter().filter_map(|a| self.fixed_int(*a)).min()?;
        let maybe = matches!(
            stop,
            CappedStop::Slice {
                may_be_negative: true,
                ..
            }
        ) && (0..=i64::from(SMALL_MAX)).contains(&cap);
        (!counts_from_end || maybe).then_some(cap)
    }

    /// Whether the integer `v` is 0 or more wherever the block `at` runs (`None`: no test
    /// counts): a constant of 0 or more, `len(...)` of the builtin, `max(...)` of the builtin
    /// with such an operand, `min(...)` of the builtin with only such operands, or a value a
    /// test on every path to `at` finds above -1 ([`Self::tested_non_negative`]: `if n <= 0:
    /// return`, a body under `if n > 0:`).
    ///
    /// The operands of nested `max` and `min` calls are decided once each, in one fixpoint over
    /// the values they reach, on a budget of the function: open past it, which is no.
    fn non_negative(&self, v: VarId, at: Option<BlockId>) -> bool {
        let budget = Budget::of_function("heki_ir::facts::FnIndex::non_negative", self.f);
        let operands = |x: VarId| match self.sign_shape(x) {
            SignShape::Max(args) | SignShape::Min(args) => args,
            _ => &[],
        };
        // The values `v` reaches through the operands of `max` and `min`, `v` first.
        let mut nodes: Vec<VarId> = Vec::new();
        let walked = reach(
            &budget,
            [v],
            |x, out: &mut Vec<VarId>| out.extend(operands(x)),
            |x| {
                nodes.push(x);
                Visit::<()>::Expand
            },
        );
        if walked.is_open() {
            return false;
        }
        let index: FxHashMap<VarId, usize> =
            (nodes.iter().enumerate()).map(|(i, x)| (*x, i)).collect();
        let mut readers: Vec<Vec<usize>> = vec![Vec::new(); nodes.len()];
        for (i, x) in nodes.iter().enumerate() {
            for a in operands(*x) {
                readers[index[a]].push(i);
            }
        }
        // A node is visited again only when an operand becomes 0 or more, once each.
        let spec = Sparse {
            nodes: nodes.len(),
            readers: &|i, out| out.extend(&readers[i]),
            max_visits: u32::try_from(nodes.len() + 1).unwrap_or(u32::MAX),
        };
        let facts = fixpoint(&budget, spec, |i, facts: &Facts<bool>| {
            let holds = |a: &VarId| facts.get(index[a]).is_some_and(|known| *known);
            let decided = match self.sign_shape(nodes[i]) {
                SignShape::Fixed(n) => n >= 0,
                SignShape::Len => true,
                SignShape::Max(args) => args.iter().any(holds),
                SignShape::Min(args) => args.iter().all(holds),
                SignShape::Tested => at.is_some_and(|at| self.tested_non_negative(nodes[i], at)),
            };
            decided.then_some(true)
        });
        (facts.map(|f| f.get(0).is_some_and(|known| *known))).open_means(false)
    }

    /// The shape [`Self::non_negative`] decides `v` by.
    fn sign_shape(&self, v: VarId) -> SignShape<'a> {
        if let Some(n) = self.fixed_int(v) {
            return SignShape::Fixed(n);
        }
        if let Some(InstKind::Call {
            dst,
            callee_var,
            callee,
            args,
            kwargs,
            ..
        }) = self.source(v).map(|i| &i.kind)
            && kwargs.is_empty()
            && (0..args.len()).all(|i| !self.f.is_starred(*dst, i))
        {
            match self.builtin(*callee_var, callee) {
                // CPython's `len` refuses a negative `__len__`.
                Some("len") if args.len() == 1 => return SignShape::Len,
                Some("max") if args.len() >= 2 => return SignShape::Max(args),
                Some("min") if args.len() >= 2 => return SignShape::Min(args),
                _ => {}
            }
        }
        SignShape::Tested
    }

    /// Whether each value the container `of` may hold is an empty display nothing grows
    /// ([`Self::empty_display`]) or reaches `of` only along paths where the integer `n` is 0 or
    /// more ([`Self::non_negative`]): through the phis `of` joins, each incoming value with the
    /// paths to its edge (`dates = []` then `if n > 0: dates = load()`), so a slice of `of` with
    /// a stop `min(n, C)` holds at most `C` items whatever `n` is. The phis are walked with `walk::reach`,
    /// each once: a phi met again holds only what its other incoming values bring. Past
    /// `budget`, not.
    fn empty_where_negative(&self, n: VarId, of: VarId, budget: &Budget) -> bool {
        // A test of `n` at the end of a predecessor speaks of the value the slice reads only when
        // `n` keeps it from there on: its definition runs before the phi's block on every path
        // and never again after it, outside every loop through that block. A phi of the same
        // block, or a value a loop through it defines again (`while n > 0: rows = pending; n =
        // -1`), may hold another value at the slice than at the test.
        let defined_in = match self.shape.def(self.shape.copy_root(n)) {
            Def::Inst(b, _) | Def::Phi(b, _) => Some((b, self.reaching(b))),
            Def::Param | Def::None => None,
        };
        let kept_past = |b: BlockId| {
            defined_in.as_ref().is_none_or(|(d, reaching)| {
                *d != b && self.shape.dominators().dominates(*d, b) && !reaching[b.0 as usize]
            })
        };
        // Only a phi `visit` expands has successors: it hands them over here.
        let expanded = std::cell::Cell::new(None);
        let next = |_: VarId, out: &mut Vec<VarId>| {
            let incoming = (expanded.take().into_iter()).flat_map(|(b, i)| {
                let kept = kept_past(b);
                (self.phi_incoming(b, i).iter())
                    .filter(move |(pred, _)| !(kept && self.non_negative(n, Some(*pred))))
            });
            out.extend(incoming.map(|(_, x)| self.shape.copy_root(*x)));
        };
        let visit = |x: VarId| {
            if self.empty_display(x) {
                return Visit::Prune;
            }
            let Def::Phi(b, i) = self.shape.def(x) else {
                return Visit::Stop(());
            };
            // Each edge may scan the blocks for a test of `n`.
            match budget.take(self.phi_incoming(b, i).len() * (1 + self.f.blocks.len())) {
                true => {
                    expanded.set(Some((b, i)));
                    Visit::Expand
                }
                false => Visit::Stop(()),
            }
        };
        let walked = reach(budget, [self.shape.copy_root(of)], next, visit);
        matches!(walked, Answer::Known(None))
    }

    /// Whether the copy root `v` is a new empty container nothing grows: an empty display (`[]`,
    /// `()`) or a builtin constructor call with no argument (`list()`).
    fn empty_display(&self, v: VarId) -> bool {
        let kind = match self.shape.inst(v).map(|i| &i.kind) {
            Some(InstKind::AllocBuiltin { kind, elems, .. }) if elems.is_empty() => *kind,
            Some(InstKind::Call {
                dst,
                callee_var,
                callee,
                args,
                kwargs,
                ..
            }) if args.is_empty() => match self.constructor(*dst, *callee_var, callee, kwargs) {
                Some((name, kind)) if name != "sorted" => kind,
                _ => return false,
            },
            _ => return false,
        };
        is_immutable_kind(kind) || !self.grows(&[v], &[kind], None)
    }

    /// Whether every path to the block `at` passes the edge into a block whose one predecessor
    /// branches on a test of `v` whose outcome on that edge leaves `v` at 0 or more
    /// ([`Self::sign_tests`]).
    fn tested_non_negative(&self, v: VarId, at: BlockId) -> bool {
        let v = self.shape.copy_root(v);
        let Some(tests) = self.sign_tests() else {
            return false;
        };
        (tests.get(&v).into_iter().flatten().copied())
            .any(|to| to == at || self.every_path_passes(to, at))
    }

    /// The edges whose test leaves a value at 0 or more, by that value (after copies): the block
    /// each edge goes to, when that block has the branching block as its one predecessor.
    /// Decided once for the function, each test once for each outcome, on one budget of the
    /// function: `None` past it, where no test counts.
    fn sign_tests(&self) -> Option<&FxHashMap<VarId, Vec<BlockId>>> {
        let tests = self.sign_tests.get_or_init(|| {
            let budget =
                Budget::of_function("heki_ir::facts::FnIndex::implies_non_negative", self.f);
            let mut decided: FxHashMap<(VarId, bool), Answer<Vec<VarId>>> = FxHashMap::default();
            let mut edges: Vec<(VarId, bool, BlockId)> = Vec::new();
            for bb in &self.f.blocks {
                let Terminator::Branch {
                    cond,
                    then_bb,
                    else_bb,
                } = bb.terminator
                else {
                    continue;
                };
                for (to, holds) in [(then_bb, true), (else_bb, false)] {
                    if self.shape.preds(to) != [bb.id] {
                        continue;
                    }
                    (decided.entry((cond, holds)))
                        .or_insert_with(|| self.implies_non_negative(cond, holds, &budget));
                    edges.push((cond, holds, to));
                }
            }
            let decided: Answer<FxHashMap<(VarId, bool), Vec<VarId>>> = (decided.into_iter())
                .map(|(k, a)| a.map(|v| (k, v)))
                .collect();
            // Past the budget no test counts.
            decided
                .map(|decided| {
                    let mut tests: FxHashMap<VarId, Vec<BlockId>> = FxHashMap::default();
                    for (cond, holds, to) in edges {
                        for v in &decided[&(cond, holds)] {
                            tests.entry(*v).or_default().push(to);
                        }
                    }
                    Some(tests)
                })
                .open_means(None)
        });
        tests.as_ref()
    }

    /// The values `cond` being `holds` leaves at 0 or more: those a comparison with a constant
    /// bounds (`v > N` for `N` of -1 or more, `v >= N` for `N` of 0 or more, either side,
    /// negated when the test fails), also through `not` and a name the test is bound to.
    /// Open past `budget`.
    fn implies_non_negative(
        &self,
        cond: VarId,
        holds: bool,
        budget: &Budget,
    ) -> Answer<Vec<VarId>> {
        // The test a name or a `not` stands for, with the outcome it has there.
        let stands_for = |(test, holds): (VarId, bool)| match self.shape.inst(test).map(|i| &i.kind)
        {
            Some(InstKind::Copy { src, .. }) => Some((*src, holds)),
            Some(InstKind::UnaryOp {
                op: UnaryOpKind::Not,
                operand,
                ..
            }) => Some((*operand, !holds)),
            _ => None,
        };
        let next = |test, out: &mut Vec<(VarId, bool)>| out.extend(stands_for(test));
        let visit = |(test, holds): (VarId, bool)| match stands_for((test, holds)) {
            Some(_) => Visit::Expand,
            None => Visit::Stop(self.compared_non_negative(test, holds)),
        };
        reach(budget, [(cond, holds)], next, visit).map(|found| found.unwrap_or_default())
    }

    /// [`Self::implies_non_negative`] of a test `cond` that is a comparison: each side compared
    /// with a constant that the outcome leaves at 0 or more (after copies).
    fn compared_non_negative(&self, cond: VarId, holds: bool) -> Vec<VarId> {
        use CompareOpKind::{Gt, GtE, Lt, LtE};
        let Some(InstKind::Compare { op, lhs, rhs, .. }) = self.shape.inst(cond).map(|i| &i.kind)
        else {
            return Vec::new();
        };
        // As `v <op> n`: a constant on the left mirrors the operator.
        [(*lhs, *op, *rhs), (*rhs, mirrored(*op), *lhs)]
            .into_iter()
            .filter(|(_, op, n)| {
                // `v > n` leaves `v >= n + 1`, `v >= n` leaves `v >= n`.
                let past = match (op, holds) {
                    (Gt, true) | (LtE, false) => 1,
                    (GtE, true) | (Lt, false) => 0,
                    _ => return false,
                };
                self.fixed_int(*n)
                    .and_then(|n| n.checked_add(past))
                    .is_some_and(|least| least >= 0)
            })
            .map(|(v, _, _)| self.shape.copy_root(v))
            .collect()
    }

    /// The most items `range(args)` yields, and whether the code fixes that count: every
    /// argument a constant, or a stop the code caps ([`Self::int_cap`]) with a constant start
    /// and a positive constant step, which only bounds it (`range(min(n, 5))`).
    fn range_items(&self, args: &[VarId]) -> Option<(i64, bool)> {
        let ints: Option<Vec<i64>> = args.iter().map(|a| self.fixed_int(*a)).collect();
        if let Some(ints) = ints {
            return Some((range_len(&ints)?, true));
        }
        let stop = usize::from(args.len() > 1);
        let mut ints = Vec::with_capacity(args.len());
        for (i, a) in args.iter().enumerate() {
            ints.push(if i == stop {
                self.int_cap(*a, CappedStop::Range)?
            } else {
                self.fixed_int(*a)?
            });
        }
        (ints.get(2).is_none_or(|step| *step > 0)).then_some(())?;
        Some((range_len(&ints)?, false))
    }

    /// [`Self::fixed_int`] with `operand` giving the value of each operand that is no literal,
    /// copy, or arithmetic of them (a global read).
    pub fn fixed_int_with(&self, v: VarId, operand: &dyn Fn(&Inst) -> Option<i64>) -> Option<i64> {
        self.const_int_depth(v, 0, operand)
    }

    fn const_int_depth(
        &self,
        v: VarId,
        depth: u32,
        operand: &dyn Fn(&Inst) -> Option<i64>,
    ) -> Option<i64> {
        if depth > 16 {
            return None;
        }
        let inst = self.shape.inst(v)?;
        match &inst.kind {
            InstKind::Const {
                literal: ConstLiteral::Int(n),
                ..
            } => Some(*n),
            InstKind::Copy { src, .. } => self.const_int_depth(*src, depth + 1, operand),
            InstKind::UnaryOp {
                op: UnaryOpKind::USub,
                operand: of,
                ..
            } => self.const_int_depth(*of, depth + 1, operand)?.checked_neg(),
            InstKind::UnaryOp {
                op: UnaryOpKind::UAdd,
                operand: of,
                ..
            } => self.const_int_depth(*of, depth + 1, operand),
            InstKind::BinOp {
                op,
                lhs,
                rhs,
                in_place: false,
                ..
            } => {
                let (a, b) = (
                    self.const_int_depth(*lhs, depth + 1, operand)?,
                    self.const_int_depth(*rhs, depth + 1, operand)?,
                );
                match op {
                    BinOpKind::Add => a.checked_add(b),
                    BinOpKind::Sub => a.checked_sub(b),
                    BinOpKind::Mult => a.checked_mul(b),
                    _ => None,
                }
            }
            _ => operand(inst),
        }
    }

    /// The bound a length test compares with: [`Self::fixed_int`], or [`SMALL_MAX`] for any
    /// other value when [`Self::unfixed_bound_small`] asks.
    fn len_bound(&self, v: VarId) -> Option<i64> {
        (self.fixed_int(v)).or_else(|| self.unfixed_bound_small.then_some(i64::from(SMALL_MAX)))
    }

    /// The comparison `lhs <op> rhs` of a `while` test as a cap: `len(x) < N` (`N > len(x)`,
    /// `<=`, `>=`) gives `x` and the bound `len(x)` stays below while it holds, when `N` is a
    /// constant of at most [`LEN_CAP_MAX`].
    fn len_cap(&self, op: CompareOpKind, lhs: VarId, rhs: VarId) -> Option<LenCap> {
        let (measured, bound, inclusive) = match op {
            CompareOpKind::Lt => (lhs, rhs, false),
            CompareOpKind::LtE => (lhs, rhs, true),
            CompareOpKind::Gt => (rhs, lhs, false),
            CompareOpKind::GtE => (rhs, lhs, true),
            _ => return None,
        };
        let var = self.len_argument(measured)?;
        let n = self.len_bound(bound)?.checked_add(i64::from(inclusive))?;
        let limit = u32::try_from(n).ok().filter(|n| *n <= LEN_CAP_MAX)?;
        Some(LenCap { var, limit })
    }

    /// How many times the `while` loop `lp` runs at most when it counts with an integer the code
    /// fixes, if at most `cap` times: its test compares the counter with a constant
    /// (`while i < 6:`, `while 0 <= n:`) or tests the counter itself (`while tries:`, counting
    /// down to zero), the counter starts at a constant, and every iteration that goes on steps it
    /// by one constant (`i += 1` on each path back to the test). The test's false side leaves the
    /// loop, so an operand of `and` bounds the loop and one of `or` does not.
    pub fn counted_trips(&self, lp: &NaturalLoop, cap: u32) -> Option<u32> {
        let header = self.f.block(lp.header);
        let cond = match header.terminator {
            Terminator::Branch {
                cond,
                then_bb,
                else_bb,
            } if self.shape.in_body(lp, then_bb) && !self.shape.in_body(lp, else_bb) => cond,
            _ => return None,
        };
        // The test as `(counter, limit)` and whether it holds for their order.
        let (counter, limit, op, counter_first) = match self.shape.def(cond) {
            Def::Phi(..) => (cond, 0, CompareOpKind::NotEq, true),
            Def::Inst(b, i) if b == lp.header => match header.insts[i as usize].kind {
                InstKind::Compare { op, lhs, rhs, .. } => match self.fixed_int(rhs) {
                    Some(n) => (lhs, n, op, true),
                    None => (rhs, self.fixed_int(lhs)?, op, false),
                },
                _ => return None,
            },
            _ => return None,
        };
        let body: FxHashSet<BlockId> = lp.body.iter().copied().collect();
        let (start, step) = self.counter(&body, lp.header, counter)?;
        let mut value = start;
        // Run the test and the step as the loop does, up to one trip past a small count.
        for trips in 0..=SMALL_MAX {
            let order = if counter_first {
                value.cmp(&limit)
            } else {
                limit.cmp(&value)
            };
            if !compare_holds(op, order)? {
                return Some(trips);
            }
            value = value.checked_add(step)?;
        }
        if cap <= SMALL_MAX {
            return None;
        }
        // The counter as the left operand: `limit < i` tests `i > limit`.
        let op = if counter_first { op } else { mirrored(op) };
        counted_trips_past(start, step, limit, op).filter(|n| *n <= cap)
    }

    /// The start and the step of the counter `v` of the loop with `header` and `body`: a phi of
    /// the header whose input from before the loop is an integer constant and whose input along
    /// every path back is `v` plus (or minus) one integer constant.
    fn counter(&self, body: &FxHashSet<BlockId>, header: BlockId, v: VarId) -> Option<(i64, i64)> {
        let Def::Phi(b, i) = self.shape.def(v) else {
            return None;
        };
        if b != header {
            return None;
        }
        let mut start = None;
        let mut step = None;
        for &(pred, x) in self.phi_incoming(b, i) {
            // The value that enters the loop (the header's only predecessor outside it).
            if !body.contains(&pred) {
                start = Some(self.fixed_int(x)?);
                continue;
            }
            let this = match &self.source(x)?.kind {
                InstKind::BinOp {
                    op: BinOpKind::Add,
                    lhs,
                    rhs,
                    ..
                } if *lhs == v => self.fixed_int(*rhs)?,
                InstKind::BinOp {
                    op: BinOpKind::Add,
                    lhs,
                    rhs,
                    ..
                } if *rhs == v => self.fixed_int(*lhs)?,
                InstKind::BinOp {
                    op: BinOpKind::Sub,
                    lhs,
                    rhs,
                    ..
                } if *lhs == v => self.fixed_int(*rhs)?.checked_neg()?,
                _ => return None,
            };
            if this == 0 || step.is_some_and(|s| s != this) {
                return None;
            }
            step = Some(this);
        }
        Some((start?, step?))
    }

    /// The iterable of the `for` loop (or comprehension clause) `lp`: the operand of the
    /// `MakeIter` its header's `IterNext` advances (`None` for a `while` loop).
    pub fn loop_iterable(&self, lp: &NaturalLoop) -> Option<VarId> {
        let first = self.f.block(lp.header).insts.first()?;
        let InstKind::IterNext { dst, .. } = first.kind else {
            return None;
        };
        self.shape.iterated_by(dst)
    }

    /// How many times the loop `f.loops[li]` runs at most, when the code fixes it: its
    /// recorded bound, else what its iterable yields or a test before it caps
    /// ([`Self::fixed_trip`]).
    fn trip_count(&self, li: usize) -> Option<u32> {
        let lp = self.f.loops.get(li)?;
        match lp.bound {
            LoopBound::ConstSmall(n) if self.recorded_trips => Some(n),
            LoopBound::DaemonPolling => None,
            // A retry loop over a fixed range records no count.
            LoopBound::ConstSmall(_) | LoopBound::RetryPattern | LoopBound::Unbounded => {
                let q = SizeQuestion::Trips(li);
                self.kept(&self.trips, li, q, || {
                    self.fixed_trip(lp, &mut |_| None, SMALL_MAX)
                })
            }
        }
    }

    /// The trip count the code fixes for the `for` loop `lp`, up to `cap`: what its iterable
    /// yields ([`Self::iter_bound`], `leaf` deciding loads of globals and attributes, and calls), or the
    /// length a test every path to the loop passes caps it at ([`Self::guarded_len`]).
    pub fn fixed_trip(
        &self,
        lp: &NaturalLoop,
        leaf: &mut dyn FnMut(&Inst) -> Option<u32>,
        cap: u32,
    ) -> Option<u32> {
        let iterable = self.loop_iterable(lp)?;
        let made_iter = self.f.block(lp.header).insts.first()?.kind.operands();
        // The `MakeIter` of the header's `IterNext`, before the loop.
        let (at, _) = self.shape.defining(*made_iter.first()?)?;
        self.iter_bound_depth(iterable, leaf, 0, cap, &mut false)
            .or_else(|| self.guarded_len(iterable, at, &lp.body, cap, &mut false))
    }

    /// The most times the loop `lp` runs, when something the code states bounds it at any count
    /// ([`Trips`]): what its iterable yields (past [`SMALL_MAX`] too: `range(1000)`, a display or
    /// string constant of any length, `rows[:100]`, `zip(rows, range(50))`), a length test every
    /// path to the loop passes, on the iterable or on the same access path (up to
    /// [`LEN_CAP_MAX`]), or the counter a `while` loop steps ([`Self::counted_trips`]). `Open`
    /// when nothing these facts read bounds it. No claim rests on a size: an open count only
    /// leaves the loop data-sized to the rules that read it so. `leaf` decides loads of globals
    /// and attributes, and calls.
    pub fn fixed_trips(
        &self,
        lp: &NaturalLoop,
        leaf: &mut dyn FnMut(&Inst) -> Option<u32>,
    ) -> Answer<Trips> {
        let Some(iterable) = self.loop_iterable(lp) else {
            return self
                .counted_trips(lp, u32::MAX)
                .map_or(Answer::Open, |n| Answer::Known(Trips::Fixed(n)));
        };
        let mut capped = false;
        self.may_be_small.set(false);
        if let Some(n) = self.iter_bound_depth(iterable, leaf, 0, u32::MAX, &mut capped) {
            return Answer::Known(match self.may_be_small.get() {
                true => Trips::MayBeSmall,
                false => Trips::of(n, !capped),
            });
        }
        // The `MakeIter` of the header's `IterNext`, before the loop.
        let made = self
            .f
            .block(lp.header)
            .insts
            .first()
            .map(|i| i.kind.operands());
        let at = made
            .and_then(|m| m.first().copied())
            .and_then(|m| self.shape.defining(m))
            .map(|(b, _)| b);
        let mut pinned = false;
        let guarded =
            at.and_then(|at| self.guarded_len(iterable, at, &lp.body, LEN_CAP_MAX, &mut pinned));
        match (guarded, lp.bound) {
            (Some(n), _) => Answer::Known(Trips::of(n, pinned)),
            // A count the IR records without saying where it comes from (the iterable a
            // generator expression's creator passes): only a bound.
            (None, LoopBound::ConstSmall(n)) if self.recorded_trips => {
                Answer::Known(Trips::Capped(n))
            }
            (None, _) => Answer::Open,
        }
    }

    /// Whether the function returns `None` only after it entered one of its own `except`
    /// clauses: it is no generator, it returns `None` somewhere (`return`, `return None`, the
    /// end of its body, or a value only copies and joins make of the constant), and every path
    /// to such a return passes one of its `except` clauses, one walk back from those returns
    /// over the path facts ([`paths::Paths::on_every_path_to_passes_one_of`]): a function of many
    /// handlers and returns costs one walk, not one per pair. A call of it that gives `None`
    /// reports a failed attempt,
    /// as a caught exception does ([`NaturalLoop::none_retries`]). A value of another kind (a
    /// call's result, an attribute) counts as not `None`: the fact is for Profitability only.
    pub fn returns_none_only_after_a_catch(&self) -> bool {
        let f = self.f;
        if !matches!(f.kind, FunctionKind::Sync | FunctionKind::Async) {
            return false;
        }
        let catches: Vec<(BlockId, usize)> = (f.blocks.iter())
            .flat_map(|bb| {
                (bb.insts.iter().enumerate())
                    .filter(|(_, i)| matches!(i.kind, InstKind::CatchException { .. }))
                    .map(move |(k, _)| (bb.id, k))
            })
            .collect();
        if catches.is_empty() {
            return false;
        }
        let budget = Budget::of_function(
            "heki_ir::facts::FnIndex::returns_none_only_after_a_catch",
            f,
        );
        let nones = self.none_constants(&budget);
        let none_returns: Vec<BlockId> = (f.blocks.iter())
            .filter(|bb| self.shape.reachable(bb.id))
            .filter(|bb| match bb.terminator {
                Terminator::Return(None) => true,
                // Past the budget, any value returned may be `None`.
                Terminator::Return(Some(v)) => nones.as_ref().is_none_or(|n| n.contains(&v)),
                _ => false,
            })
            .map(|bb| bb.id)
            .collect();
        let paths = paths::Paths::new(self, &paths::PathReader::ir(), &budget);
        !none_returns.is_empty()
            && paths.on_every_path_to_passes_one_of(&none_returns, &catches, Progress::Called)
                == Answer::Known(true)
    }

    /// The values that may be the constant `None`: the constants, and the copies and joins
    /// (phis) made of one, found by one walk forward from the constants. `None` past `budget`.
    fn none_constants(&self, budget: &Budget) -> Option<FxHashSet<VarId>> {
        let constants = self
            .f
            .blocks
            .iter()
            .flat_map(|bb| &bb.insts)
            .filter_map(|i| match i.kind {
                InstKind::Const {
                    dst,
                    literal: ConstLiteral::None,
                } => Some(dst),
                _ => None,
            });
        let mut found: FxHashSet<VarId> = FxHashSet::default();
        let made_of = |v: VarId, next: &mut Vec<VarId>| {
            next.extend(self.shape.readers(v).iter().filter_map(|u| match *u {
                Use::Inst(b, i) => match &self.f.block(b).insts[i as usize].kind {
                    InstKind::Copy { dst, .. } => Some(*dst),
                    _ => None,
                },
                Use::Phi(b, i) => Some(self.f.block(b).phis[i as usize].dst),
                Use::Terminator(_) => None,
            }));
        };
        let walked = reach(budget, constants, made_of, |v| {
            found.insert(v);
            Visit::<()>::Expand
        });
        matches!(walked, Answer::Known(_)).then_some(found)
    }

    /// Whether every path from the entry to block `at` passes block `through`, over the graph of
    /// the path facts (`paths::Paths`): a branch the module's constants decide is not taken, and
    /// a block raises into its handler only where an instruction of it may raise. Past the
    /// budget of that walk, the dominator tree of every edge answers.
    fn every_path_passes(&self, through: BlockId, at: BlockId) -> bool {
        let dominators = self.block_dominators.get_or_init(|| {
            let budget = Budget::of_function("heki_ir::facts::FnIndex::every_path_passes", self.f);
            match paths::Paths::new(self, &paths::PathReader::ir(), &budget).block_dominators() {
                Answer::Known(d) => Some(d),
                Answer::Open => None,
            }
        });
        match dominators {
            Some(d) => d.passes(through, at),
            None => !self.shape.reachable(at) || self.shape.dominators().dominates(through, at),
        }
    }

    /// The most items `v` holds in the block `at`, and while the blocks `during` run, by the
    /// tests before it: the smallest `N` of a `len(v) <= N` (or `< N + 1`, `== N`, the negation
    /// of `>` / `>=`) that every path to `at` passes, also through `not`, `and`, `or`, and
    /// comparison chains (`if not 1 <= len(v) <= 6: raise ...`), when nothing on the way to `at`
    /// or in `during` (a loop over `v`, whose iterator sees what the body appends) grows `v`;
    /// what happens to it after (`return {"cards": cards}`) leaves the length there as it is.
    fn guarded_len(
        &self,
        v: VarId,
        at: BlockId,
        during: &[BlockId],
        cap: u32,
        pinned: &mut bool,
    ) -> Option<u32> {
        let v = self.shape.copy_root(v);
        let measured = self.measured.get_or_init(|| {
            self.f
                .blocks
                .iter()
                .flat_map(|b| &b.insts)
                .flat_map(|i| self.measured_by(i).into_iter().flatten())
                .map(|x| self.shape.copy_root(x))
                .collect()
        });
        let path = self.access_path(v);
        if !measured.contains(&v) && path.is_none() {
            return None;
        }
        // Every path from the entry to `at` runs through the guarded edge: also when no path from
        // the entry reaches `at`, since none avoids the edge either.
        let guards_at = |to: BlockId| to == at || self.every_path_passes(to, at);
        let mut on_the_way = self.reaching(at);
        for b in during {
            on_the_way[b.0 as usize] = true;
        }
        let unchanged = |values: Vec<VarId>| {
            let origins = Origins {
                roots: values,
                shared: true,
                ..Origins::default()
            };
            self.growth(&origins, None, Some(&on_the_way)).is_some()
        };
        let guards: Vec<&LenGuard> = self
            .len_guards()
            .iter()
            .filter(|g| g.bound <= cap && guards_at(g.edge_to))
            .collect();
        // A test of the value itself holds while nothing on the way grows it.
        let same: Vec<&LenGuard> = guards.iter().copied().filter(|g| g.var == v).collect();
        let mut tested: Vec<&LenGuard> = if !same.is_empty() && unchanged(vec![v]) {
            same
        } else {
            Vec::new()
        };
        // A test of another read of the same access path from the same root (`if
        // len(report.get("runs", [])) != 40: raise`, then `for run in report["runs"]`), whose
        // `get` default the test rejects so that the key is there, holds while nothing on the
        // way grows the reads or changes the root: a store into it, a deletion from it, or a call
        // it is passed to (reading it is what the path does).
        if let Some(p) = &path {
            let linked: Vec<&LenGuard> = guards
                .iter()
                .copied()
                .filter(|g| {
                    g.var != v
                        && self.access_path(g.var).is_some_and(|q| {
                            q.root == p.root
                                && q.keys == p.keys
                                && q.default.is_none_or(|d| {
                                    self.rejects_length(d, g.bound, self.pins_len(g))
                                })
                        })
                })
                .collect();
            let mut ops = Vec::new();
            // A root whose aliases are past the walk's budget may be changed on the way. A step
            // per alias is at most one per IR unit, which the budget of one walk counts without
            // ever reaching.
            let root_changed = self
                .with_walk_budget("heki_ir::facts::FnIndex::guarded_len", |budget| {
                    self.aliases(&[p.root], budget)
                })
                .map(|root| {
                    self.f
                        .blocks
                        .iter()
                        .filter(|bb| on_the_way[bb.id.0 as usize])
                        .flat_map(|bb| &bb.insts)
                        .any(|i| match &i.kind {
                            InstKind::AttrLoad { .. } => false,
                            InstKind::AttrStore { obj, .. }
                            | InstKind::AttrDelete { obj, .. }
                            | InstKind::SubscriptDelete { obj, .. }
                                if root.contains(obj) =>
                            {
                                true
                            }
                            _ => {
                                ops.clear();
                                self.grown_operands(i, false, &mut ops);
                                ops.iter().any(|o| root.contains(o))
                            }
                        })
                });
            let root_changed = root_changed.open_means(true);
            let mut values = vec![v];
            values.extend(linked.iter().map(|g| g.var));
            if !linked.is_empty() && !root_changed && unchanged(values) {
                tested.extend(linked);
            }
        }
        let bound = tested.iter().map(|g| g.bound).min()?;
        *pinned = tested.iter().any(|g| g.bound == bound && self.pins_len(g));
        Some(bound)
    }

    /// The attributes of `receiver` (a method's first parameter) whose length a test caps at
    /// every return of the function (`if len(self.nodes) > 3: raise`), each with the largest cap
    /// a return sees ([`Self::guarded_len`], up to [`LEN_CAP_MAX`]), sorted: what the function
    /// leaves in them when it returns, where nothing after the test grows them. A function that
    /// never returns caps none. A test against an integer the code does not fix (`if
    /// len(self.nodes) > LIMIT: raise` with `LIMIT` imported) gives [`CheckedLen::Unread`] where
    /// the cap may then be [`SMALL_MAX`] or fewer: reading every such integer as [`SMALL_MAX`]
    /// gives a cap of [`SMALL_MAX`] or fewer, and the integers the code fixes give another
    /// (or none). A cap read past [`SMALL_MAX`] that way rests on no such test.
    pub fn attr_len_caps_at_returns(&self, receiver: VarId) -> Vec<(String, CheckedLen)> {
        let fixed = self.caps_at_returns(receiver);
        let unfixed_small = Self {
            unfixed_bound_small: true,
            ..Self::new(self.f, self.module)
        };
        (unfixed_small.caps_at_returns(receiver).into_iter())
            .map(|(attr, cap)| {
                let read = cap > SMALL_MAX || fixed.contains(&(attr.clone(), cap));
                (
                    attr,
                    if read {
                        CheckedLen::At(cap)
                    } else {
                        CheckedLen::Unread
                    },
                )
            })
            .collect()
    }

    /// [`Self::attr_len_caps_at_returns`] with the integers its tests compare with read as
    /// [`Self::len_bound`] reads them.
    fn caps_at_returns(&self, receiver: VarId) -> Vec<(String, u32)> {
        let returns: Vec<BlockId> = (self.f.blocks.iter())
            .filter(|b| matches!(b.terminator, Terminator::Return(_)))
            .map(|b| b.id)
            .collect();
        let receiver = self.shape.copy_root(receiver);
        let mut caps: Vec<(String, u32)> = Vec::new();
        for g in self.len_guards() {
            let attr = self
                .access_path(g.var)
                .and_then(|p| match p.keys.as_slice() {
                    [PathKey::Attr(attr)] if p.root == receiver && p.default.is_none() => {
                        Some(attr.clone())
                    }
                    _ => None,
                });
            let Some(attr) = attr.filter(|a| caps.iter().all(|(c, _)| c != a)) else {
                continue;
            };
            let mut pinned = false;
            let at_returns = (returns.iter())
                .map(|&at| self.guarded_len(g.var, at, &[], LEN_CAP_MAX, &mut pinned))
                .collect::<Option<Vec<u32>>>();
            if let Some(cap) = at_returns.and_then(|caps| caps.into_iter().max()) {
                caps.push((attr, cap));
            }
        }
        caps.sort();
        caps
    }

    /// The access path `v` is read down: its root and the attributes and constant keys from
    /// it (`report["runs"]`, `cfg.items`, `report.get("runs", [])`, whose default it keeps).
    fn access_path(&self, v: VarId) -> Option<AccessPath> {
        let shape = &self.shape;
        let mut keys = Vec::new();
        let mut default = None;
        let mut cur = shape.copy_root(v);
        for step in 0..MAX_ACCESS_STEPS {
            let key = match shape.inst(cur).map(|i| &i.kind) {
                Some(InstKind::AttrLoad { obj, attr, .. }) => {
                    cur = shape.copy_root(*obj);
                    PathKey::Attr(attr.clone())
                }
                Some(InstKind::SubscriptLoad {
                    obj,
                    index,
                    key_const,
                    is_slice: false,
                    ..
                }) => {
                    let key = path_key(key_const.as_deref(), paths::scalar(self, *index))?;
                    cur = shape.copy_root(*obj);
                    key
                }
                // Only the last read may be a `get`: a missing key gives the default there.
                Some(InstKind::MethodCall {
                    recv,
                    method,
                    args,
                    kwargs,
                    star_from: None,
                    ..
                }) if step == 0
                    && method == "get"
                    && kwargs.is_empty()
                    && matches!(args.len(), 1 | 2) =>
                {
                    let key = path_key(None, paths::scalar(self, args[0]))?;
                    default = args.get(1).copied();
                    cur = shape.copy_root(*recv);
                    key
                }
                _ => break,
            };
            keys.push(key);
        }
        (!keys.is_empty()).then_some(AccessPath {
            root: cur,
            keys,
            default,
        })
    }

    /// Whether the test giving `g` fixes the length at its bound (`len(x) == N`, or `!= N`
    /// leaving), not only caps it.
    fn pins_len(&self, g: &LenGuard) -> bool {
        let shape = &self.shape;
        // Each `not` around the comparison flips the outcome the edge gives it.
        let not_of = |&(v, holds): &(VarId, bool)| match shape.inst(v).map(|i| &i.kind) {
            Some(InstKind::UnaryOp {
                op: UnaryOpKind::Not,
                operand,
                ..
            }) => Some((shape.copy_root(*operand), !holds)),
            _ => None,
        };
        let start = (shape.copy_root(g.cond), g.holds);
        let (v, holds) = std::iter::successors(Some(start), not_of)
            .take(MAX_ACCESS_STEPS as usize)
            .fold(start, |_, step| step);
        let Some(InstKind::Compare { op, lhs, rhs, .. }) = shape.inst(v).map(|i| &i.kind) else {
            return false;
        };
        let equal = matches!(
            (op, holds),
            (CompareOpKind::Eq, true) | (CompareOpKind::NotEq, false)
        );
        let bound =
            |x: VarId| paths::scalar(self, x) == Some(paths::Scalar::Int(i64::from(g.bound)));
        let measures = |x: VarId| self.len_argument(x).is_some();
        equal && ((measures(*lhs) && bound(*rhs)) || (measures(*rhs) && bound(*lhs)))
    }

    /// Whether a test that the length is at most `bound` (exactly `bound` when `pinned`) fails
    /// for the value `default`: `None` has no length, and a literal one whose length breaks it.
    fn rejects_length(&self, default: VarId, bound: u32, pinned: bool) -> bool {
        let shape = &self.shape;
        let len = match shape.inst(shape.copy_root(default)).map(|i| &i.kind) {
            Some(InstKind::Const {
                literal: ConstLiteral::None,
                ..
            }) => return true,
            Some(InstKind::Const {
                literal: ConstLiteral::Str(text),
                ..
            }) => text.chars().count(),
            Some(InstKind::AllocBuiltin { dst, elems, .. })
                if shape.first_starred(*dst).is_none() =>
            {
                elems.len()
            }
            _ => return false,
        };
        let len = u32::try_from(len).unwrap_or(u32::MAX);
        len > bound || (pinned && len != bound)
    }

    /// Membership (by block id) of the blocks from which `b` can be reached (normal and
    /// exception edges), `b` included.
    fn reaching(&self, b: BlockId) -> Vec<bool> {
        let mut seen = vec![false; self.f.blocks.len()];
        let mut stack = vec![b];
        while let Some(cur) = stack.pop() {
            if !std::mem::replace(&mut seen[cur.0 as usize], true) {
                stack.extend(self.shape.preds(cur).iter().copied());
            }
        }
        seen
    }

    /// The length caps of `f`'s branches: for each edge into a block whose one predecessor
    /// branches on a test, the `len(x) <= N` facts the test's outcome on that edge implies.
    fn len_guards(&self) -> &[LenGuard] {
        self.guards.get_or_init(|| {
            let mut walk = CapWalk::default();
            let mut out = Vec::new();
            for bb in &self.f.blocks {
                let Terminator::Branch {
                    cond,
                    then_bb,
                    else_bb,
                } = bb.terminator
                else {
                    continue;
                };
                for (to, holds) in [(then_bb, true), (else_bb, false)] {
                    if self.shape.preds(to) != [bb.id] {
                        continue;
                    }
                    for (var, bound) in self.implied_caps(cond, holds, &mut walk) {
                        out.push(LenGuard {
                            edge_to: to,
                            var,
                            bound,
                            cond,
                            holds,
                        });
                    }
                }
            }
            out
        })
    }

    /// The `(x, N)` with `len(x) <= N` that `v` being `holds` implies. A short-circuit `and` /
    /// `or` or a comparison chain is a phi of the values its
    /// operands give on the edges into it: an operand the edge already decided otherwise
    /// cannot be the outcome, and every other one implies a cap with the tests on the way to
    /// its edge (`len(x) > 5 or flag` is false only when `flag` is, after `len(x) > 5` was
    /// false).
    fn implied_caps(&self, v: VarId, holds: bool, walk: &mut CapWalk) -> Vec<(VarId, u32)> {
        if let Some(known) = walk.values.get(&(v, holds)) {
            return known.clone();
        }
        walk.values.insert((v, holds), Vec::new());
        let caps = match self.shape.def(v) {
            Def::Inst(..) => match self.shape.inst(v).map(|i| &i.kind) {
                Some(InstKind::Copy { src, .. }) => self.implied_caps(*src, holds, walk),
                Some(InstKind::UnaryOp {
                    op: UnaryOpKind::Not,
                    operand,
                    ..
                }) => self.implied_caps(*operand, !holds, walk),
                Some(InstKind::Compare { op, lhs, rhs, .. }) => self
                    .compared_len(*op, *lhs, *rhs, holds)
                    .into_iter()
                    .collect(),
                _ => Vec::new(),
            },
            Def::Phi(b, i) => {
                let mut common: Option<Vec<(VarId, u32)>> = None;
                for &(pred, x) in self.phi_incoming(b, i) {
                    // The value `x` has on the edge from a block branching on it.
                    let decided = match self.f.block(pred).terminator {
                        Terminator::Branch {
                            cond,
                            then_bb,
                            else_bb,
                        } if cond == x && (then_bb == b) != (else_bb == b) => Some(then_bb == b),
                        _ => None,
                    };
                    if decided.is_some_and(|value| value != holds) {
                        continue;
                    }
                    let mut caps = self.implied_caps(x, holds, walk);
                    caps.extend(self.caps_on_the_way(pred, walk));
                    common = Some(match common {
                        None => caps,
                        Some(before) => before
                            .into_iter()
                            .filter_map(|(var, n)| {
                                caps.iter()
                                    .find(|(w, _)| *w == var)
                                    .map(|(_, m)| (var, n.max(*m)))
                            })
                            .collect(),
                    });
                }
                common.unwrap_or_default()
            }
            Def::Param | Def::None => Vec::new(),
        };
        let caps = tightest(caps);
        walk.values.insert((v, holds), caps.clone());
        caps
    }

    /// The caps the tests on the straight way into the end of block `b` imply: the branches
    /// into it and into its single-predecessor ancestors.
    fn caps_on_the_way(&self, b: BlockId, walk: &mut CapWalk) -> Vec<(VarId, u32)> {
        let single_pred = |blk: BlockId| match self.shape.preds(blk) {
            &[p] if p != blk => Some(p),
            _ => None,
        };
        // The way up to the first block answered already or without a single predecessor (a
        // cycle of such blocks is dead code).
        let mut way = Vec::new();
        let mut on_way = FxHashSet::default();
        let mut cur = b;
        let mut caps = loop {
            if let Some(known) = walk.blocks.get(&cur) {
                break known.clone();
            }
            match single_pred(cur) {
                Some(p) if on_way.insert(cur) => {
                    way.push((cur, p));
                    cur = p;
                }
                _ => break Vec::new(),
            }
        };
        for &(blk, p) in way.iter().rev() {
            if let Terminator::Branch {
                cond,
                then_bb,
                else_bb,
            } = self.f.block(p).terminator
                && then_bb != else_bb
            {
                caps.extend(self.implied_caps(cond, then_bb == blk, walk));
                caps = tightest(caps);
            }
            walk.blocks.insert(blk, caps.clone());
        }
        caps
    }

    /// `(x, N)` when `lhs <op> rhs` being `holds` means `len(x) <= N` for a constant `N`.
    fn compared_len(
        &self,
        op: CompareOpKind,
        lhs: VarId,
        rhs: VarId,
        holds: bool,
    ) -> Option<(VarId, u32)> {
        use CompareOpKind::{Eq, Gt, GtE, Lt, LtE, NotEq};
        let op = match (op, holds) {
            (op, true) => op,
            (Lt, false) => GtE,
            (LtE, false) => Gt,
            (Gt, false) => LtE,
            (GtE, false) => Lt,
            (NotEq, false) => Eq,
            _ => return None,
        };
        if op == Eq {
            return self
                .equal_len(lhs, rhs)
                .or_else(|| self.equal_len(rhs, lhs));
        }
        let cap = self.len_cap(op, lhs, rhs)?;
        Some((self.shape.copy_root(cap.var), cap.limit.checked_sub(1)?))
    }

    /// `(x, N)` when `measured == other` holds only with `len(x) == N`: `len(x)` equal to a
    /// constant `N`, or `x` (also `tuple(x)`, `list(x)`, `sorted(x)`) equal to a value of at
    /// most `N` items (`if tuple(ops) != NAMES: raise`, [`Self::compared_value_len`]).
    fn equal_len(&self, measured: VarId, other: VarId) -> Option<(VarId, u32)> {
        if let Some(x) = self.len_argument(measured) {
            let n = u32::try_from(self.len_bound(other)?).ok()?;
            return Some((self.shape.copy_root(x), n));
        }
        let n = self.compared_value_len(other)?;
        Some((self.shape.copy_root(self.same_count_argument(measured)), n))
    }

    /// The most items `v` holds where an equality reads it: a tuple display without `*`, or
    /// another display the equality is the only reader of (`list(ops) != ["a", "b"]`), a string
    /// constant, or a module's small tuple or string constant. The length tests read it
    /// without asking whether a container grows, which asks the trip counts that read the tests.
    fn compared_value_len(&self, v: VarId) -> Option<u32> {
        let root = self.shape.copy_root(v);
        let n = match &self.shape.inst(root)?.kind {
            InstKind::AllocBuiltin { dst, kind, elems }
                if (is_immutable_kind(*kind) || root == v && self.shape.readers(v).len() == 1)
                    && (0..elems.len()).all(|i| !self.f.is_starred(*dst, i)) =>
            {
                elems.len()
            }
            InstKind::Const {
                literal: ConstLiteral::Str(s),
                ..
            } => s.chars().count(),
            // A module's small displays include its tuples and strings.
            InstKind::LoadGlobal {
                name,
                is_lazy_import: false,
                ..
            } => {
                let d = self.module.displays.get(name)?;
                let immutable = d.kinds.iter().all(|k| is_immutable_kind(*k));
                return immutable.then_some(d.len);
            }
            _ => return None,
        };
        u32::try_from(n).ok()
    }

    /// `x` when `v` is `len(x)` of the builtin.
    fn len_argument(&self, v: VarId) -> Option<VarId> {
        self.builtin_argument(v, &["len"])
    }

    /// `x` when `v` is `x`, or a copy of its items in the same number (`tuple(x)`, `list(x)`,
    /// `sorted(x)`): equal to a value of `N` items, `x` yields `N` items (a set or a dict would
    /// drop repeated ones).
    fn same_count_argument(&self, v: VarId) -> VarId {
        self.builtin_argument(v, &["tuple", "list", "sorted"])
            .unwrap_or(v)
    }

    /// `x` when `v` is a call of one of the builtins `names` with the one argument `x`.
    fn builtin_argument(&self, v: VarId, names: &[&str]) -> Option<VarId> {
        let InstKind::Call {
            dst,
            callee_var,
            callee,
            args,
            kwargs,
            ..
        } = &self.shape.inst(v)?.kind
        else {
            return None;
        };
        match args.as_slice() {
            [x] if kwargs.is_empty()
                && !self.f.is_starred(*dst, 0)
                && self
                    .builtin(*callee_var, callee)
                    .is_some_and(|name| names.contains(&name)) =>
            {
                Some(*x)
            }
            _ => None,
        }
    }

    /// The values whose length `inst` tests: `x` of `len(x)`, and the operands of an equality
    /// as [`Self::equal_len`] reads them.
    fn measured_by(&self, inst: &Inst) -> [Option<VarId>; 2] {
        match &inst.kind {
            InstKind::Compare {
                op: CompareOpKind::Eq | CompareOpKind::NotEq,
                lhs,
                rhs,
                ..
            } => [*lhs, *rhs].map(|x| Some(self.same_count_argument(x))),
            _ => [inst.kind.dst().and_then(|v| self.len_argument(v)), None],
        }
    }

    // --------------------------------------------------------------------------- lifetimes

    /// Whether the object `v` holds outlives one iteration of `lp`: through `Copy`, `AttrLoad`,
    /// and `SubscriptLoad` by a loop-invariant index, its base object is a parameter, a global,
    /// defined before the loop, a loop-carried phi of the loop header, or a phi merging only
    /// such objects. A list built in the iteration (`parts = [...]` inside the loop), the loop
    /// element, or an object created from it (`row.cells`, `make(row)`) does not.
    pub fn lives_across(&self, lp: &NaturalLoop, v: VarId) -> bool {
        self.lives_across_seen(lp, v, &mut Lifetimes::default()).0
    }

    /// [`Self::lives_across`], and whether the answer reached a phi of the loop body (a phi
    /// reached again answers no). An instruction reached again answers as before without the
    /// walk: what it did, and no if it reached such a phi, which is now seen (the answer is a
    /// conjunction: once one part says no, the whole does).
    fn lives_across_seen(&self, lp: &NaturalLoop, v: VarId, walk: &mut Lifetimes) -> (bool, bool) {
        match self.shape.def(v) {
            Def::Phi(b, i) if b != lp.header && self.shape.in_body(lp, b) => {
                let lives = walk.seen.insert(v)
                    && self
                        .phi_incoming(b, i)
                        .iter()
                        .all(|&(_, x)| self.lives_across_seen(lp, x, walk).0);
                (lives, true)
            }
            Def::Inst(b, i) if self.shape.in_body(lp, b) => {
                if let Some(&(lives, phi)) = walk.answered.get(&v) {
                    return (lives && !phi, phi);
                }
                let answer = match &self.f.block(b).insts[i as usize].kind {
                    InstKind::Copy { src: x, .. } | InstKind::AttrLoad { obj: x, .. } => {
                        self.lives_across_seen(lp, *x, walk)
                    }
                    InstKind::SubscriptLoad { obj, index, .. } => {
                        let (obj_lives, obj_phi) = self.lives_across_seen(lp, *obj, walk);
                        if obj_lives {
                            let (index_lives, index_phi) = self.lives_across_seen(lp, *index, walk);
                            (index_lives, obj_phi || index_phi)
                        } else {
                            (false, obj_phi)
                        }
                    }
                    InstKind::LoadGlobal { .. }
                    | InstKind::LoadDeref { .. }
                    | InstKind::LoadCell { .. }
                    | InstKind::LoadName { .. }
                    | InstKind::Const { .. } => (true, false),
                    _ => (false, false),
                };
                walk.answered.insert(v, answer);
                answer
            }
            // A parameter, a loop-carried phi of the header, or defined before the loop.
            _ => (true, false),
        }
    }
}

/// Whether every iteration of `f.loops[li]` that completes runs a call that waits (a sleep, or
/// a wait with a timeout) to its return: the loop is paced by time, as a poll or a retry is, and
/// the data decides nothing about how often it runs. The iterations are those of the path facts
/// (the function's, which `paths` gives once a loop waits at all,
/// [`Paths::on_every_iteration_passes_one_of`]): a branch the module's constants decide is not
/// taken, and an exception raised before the wait returns skips it.
fn waits_every_iteration<'q, 'r, 's>(
    ix: &FnIndex<'_>,
    li: usize,
    lp: &NaturalLoop,
    paths: impl FnOnce() -> &'q Paths<'r, 's>,
) -> bool
where
    'r: 'q,
    's: 'r,
{
    every_iteration_passes(
        ix,
        li,
        lp,
        |i| waits_for_time(&ix.shape, i),
        Progress::Returned,
        paths,
    )
}

/// Whether every iteration of `f.loops[li]` that completes enters an `except` clause of the
/// loop's body: the loop goes round again only after a statement raised, as a retry does, and
/// its normal paths leave it (`return`, `break`). The data decides nothing about how often it
/// runs.
fn repeats_only_after_a_catch<'q, 'r, 's>(
    ix: &FnIndex<'_>,
    li: usize,
    lp: &NaturalLoop,
    paths: impl FnOnce() -> &'q Paths<'r, 's>,
) -> bool
where
    'r: 'q,
    's: 'r,
{
    every_iteration_passes(
        ix,
        li,
        lp,
        |i| matches!(i.kind, InstKind::CatchException { .. }),
        Progress::Called,
        paths,
    )
}

/// The most `None` arms [`none_retries`] reads in one loop: past it the loop keeps its verdict.
const NONE_ARMS_MAX: usize = 8;

/// The results of the calls whose `None` arms make `f.loops[li]` go round without entering an
/// `except` clause of its body ([`NaturalLoop::none_retries`]): with the head of each such arm
/// counted as a catch, every iteration that completes passes one
/// ([`Paths::on_every_iteration_passes_one_of`]). An arm is the branch of an `is None` (or the
/// other one of an `is not None`) test of the result of a call the body makes, or of awaiting
/// it, and a block only that branch enters. Only the arms the iterations need are kept. Empty when the arms do not
/// cover every iteration, or past [`NONE_ARMS_MAX`] of them.
fn none_retries<'q, 'r, 's>(
    ix: &FnIndex<'_>,
    li: usize,
    lp: &NaturalLoop,
    paths: impl FnOnce() -> &'q Paths<'r, 's>,
) -> Vec<VarId>
where
    'r: 'q,
    's: 'r,
{
    let f = ix.f;
    let shape = &ix.shape;
    let is_none = |v: VarId| {
        matches!(
            shape.inst(v).map(|i| &i.kind),
            Some(InstKind::Const {
                literal: ConstLiteral::None,
                ..
            })
        )
    };
    // The call making `v` in the body, through copies (`if (x := attempt()) is None:`), or the
    // `await` of one (`if (x := await attempt()) is None:`), which gives what the coroutine
    // returns.
    let call_in_body = |v: VarId| {
        let copied = |&v: &VarId| match shape.defining(v) {
            Some((
                _,
                Inst {
                    kind: InstKind::Copy { src, .. },
                    ..
                },
            )) => Some(*src),
            _ => None,
        };
        let made = std::iter::successors(Some(v), copied)
            .take(NONE_ARMS_MAX)
            .last()?;
        let (b, i) = shape.defining(made)?;
        let (b, i) = match i.kind {
            InstKind::Await { value, .. } => shape.defining(shape.copy_root(value))?,
            _ => (b, i),
        };
        let call = matches!(i.kind, InstKind::Call { .. } | InstKind::MethodCall { .. });
        (call && shape.in_body(lp, b)).then_some(made)
    };
    let mut arms: Vec<(BlockId, VarId)> = Vec::new();
    for &b in &lp.body {
        let Terminator::Branch {
            cond,
            then_bb,
            else_bb,
        } = f.block(b).terminator
        else {
            continue;
        };
        let Some(InstKind::Compare { op, lhs, rhs, .. }) = shape.inst(cond).map(|i| &i.kind) else {
            continue;
        };
        let arm = match op {
            CompareOpKind::Is => then_bb,
            CompareOpKind::IsNot => else_bb,
            _ => continue,
        };
        let tested = match (is_none(*lhs), is_none(*rhs)) {
            (false, true) => *lhs,
            (true, false) => *rhs,
            _ => continue,
        };
        if let Some(call) = call_in_body(tested)
            && shape.in_body(lp, arm)
            && shape.preds(arm) == [b]
        {
            arms.push((arm, call));
        }
    }
    if arms.is_empty() || arms.len() > NONE_ARMS_MAX {
        return Vec::new();
    }
    let catches: Vec<(BlockId, usize)> = lp
        .body
        .iter()
        .flat_map(|&b| {
            f.block(b)
                .insts
                .iter()
                .enumerate()
                .filter(|(_, i)| matches!(i.kind, InstKind::CatchException { .. }))
                .map(move |(k, _)| (b, k))
        })
        .collect();
    let paths = paths();
    let covered = |kept: &[(BlockId, VarId)]| {
        let points: Vec<(BlockId, usize)> = catches
            .iter()
            .copied()
            .chain(kept.iter().map(|&(arm, _)| (arm, 0)))
            .collect();
        paths.on_every_iteration_passes_one_of(li, &points, Progress::Called) == Answer::Known(true)
    };
    if !covered(&arms) {
        return Vec::new();
    }
    // Leave out each arm the others and the catches cover without it.
    let mut k = 0;
    while k < arms.len() {
        let mut without = arms.clone();
        without.remove(k);
        if covered(&without) {
            arms = without;
        } else {
            k += 1;
        }
    }
    let mut calls: Vec<VarId> = arms.into_iter().map(|(_, call)| call).collect();
    calls.dedup();
    calls
}

/// Whether the body of `f.loops[li]` has an instruction `marks` picks and every iteration that
/// completes passes one of them, to `progress` ([`Paths::on_every_iteration_passes_one_of`]).
fn every_iteration_passes<'q, 'r, 's>(
    ix: &FnIndex<'_>,
    li: usize,
    lp: &NaturalLoop,
    marks: impl Fn(&Inst) -> bool,
    progress: Progress,
    paths: impl FnOnce() -> &'q Paths<'r, 's>,
) -> bool
where
    'r: 'q,
    's: 'r,
{
    let f = ix.f;
    let points: Vec<(BlockId, usize)> = lp
        .body
        .iter()
        .flat_map(|&b| {
            f.block(b)
                .insts
                .iter()
                .enumerate()
                .filter(|(_, i)| marks(i))
                .map(move |(k, _)| (b, k))
        })
        .collect();
    if points.is_empty() {
        return false;
    }
    paths().on_every_iteration_passes_one_of(li, &points, progress) == Answer::Known(true)
}

/// A call that waits before the program goes on: a sleep of a duration other than a literal
/// zero (`time.sleep(5)`, `await asyncio.sleep(delay)`; `sleep(0)` only yields), or a wait
/// with a timeout that is not a literal zero (`stop.wait(1)`, `event.wait(timeout=delay)`;
/// `wait(timeout=0)` returns at once), awaited in a coroutine. A `wait` given anything else
/// may wait for futures that are done already (`asyncio.wait(tasks)`).
fn waits_for_time(shape: &FnShape<'_>, inst: &Inst) -> bool {
    let f = shape.f;
    let (name, args, kwargs, is_awaited) = match &inst.kind {
        InstKind::Call {
            callee,
            args,
            kwargs,
            is_awaited,
            ..
        } => (
            callee.rsplit('.').next().unwrap_or(callee),
            args,
            kwargs,
            *is_awaited,
        ),
        InstKind::MethodCall {
            method,
            args,
            kwargs,
            is_awaited,
            ..
        } => (method.as_str(), args, kwargs, *is_awaited),
        _ => return false,
    };
    // In a coroutine, a call it does not await may only build the coroutine of a wait that
    // runs elsewhere (`asyncio.create_task(asyncio.sleep(1))`).
    let coroutine = matches!(f.kind, FunctionKind::Async | FunctionKind::AsyncGenerator);
    if coroutine && !is_awaited {
        return false;
    }
    let seconds = |v: VarId| match shape.inst(v).map(|i| &i.kind) {
        Some(InstKind::Const {
            literal: ConstLiteral::Int(n),
            ..
        }) => Some(*n as f64),
        Some(InstKind::Const {
            literal: ConstLiteral::Float(x),
            ..
        }) => x.parse::<f64>().ok(),
        _ => None,
    };
    match name {
        "sleep" => args
            .first()
            .or(kwargs.first().map(|(_, v)| v))
            .is_some_and(|v| seconds(*v) != Some(0.0)),
        "wait" => {
            kwargs.iter().any(|(k, t)| {
                k.as_deref() == Some("timeout") && seconds(*t).is_none_or(|s| s > 0.0)
            }) || matches!(args.as_slice(), [t] if seconds(*t).is_some_and(|s| s > 0.0))
        }
        _ => false,
    }
}

/// Whether integers in `order` pass the comparison `op` (`None` for a test of identity or
/// membership).
/// The operator that tests `b <op'> a` exactly when `a <op> b` holds.
fn mirrored(op: CompareOpKind) -> CompareOpKind {
    match op {
        CompareOpKind::Lt => CompareOpKind::Gt,
        CompareOpKind::LtE => CompareOpKind::GtE,
        CompareOpKind::Gt => CompareOpKind::Lt,
        CompareOpKind::GtE => CompareOpKind::LtE,
        symmetric => symmetric,
    }
}

/// How many times a test `i <op> limit` holds for `i` = `start`, `start + step`, ... before it
/// first fails, when the counter moves towards the limit so that it fails once and for all:
/// `None` when it never fails or the operator does not order the counter.
fn counted_trips_past(start: i64, step: i64, limit: i64, op: CompareOpKind) -> Option<u32> {
    let (start, step, limit) = (i128::from(start), i128::from(step), i128::from(limit));
    // The trips while `distance` stays at least zero, shrinking by `by` (> 0) per trip.
    let while_non_negative = |distance: i128, by: i128| {
        if distance < 0 { 0 } else { distance / by + 1 }
    };
    let trips = match op {
        CompareOpKind::Lt if step > 0 => while_non_negative(limit - 1 - start, step),
        CompareOpKind::LtE if step > 0 => while_non_negative(limit - start, step),
        CompareOpKind::Gt if step < 0 => while_non_negative(start - limit - 1, -step),
        CompareOpKind::GtE if step < 0 => while_non_negative(start - limit, -step),
        CompareOpKind::NotEq if (limit - start) % step == 0 && (limit - start) / step >= 0 => {
            (limit - start) / step
        }
        _ => return None,
    };
    u32::try_from(trips).ok()
}

fn compare_holds(op: CompareOpKind, order: std::cmp::Ordering) -> Option<bool> {
    Some(match op {
        CompareOpKind::Eq => order.is_eq(),
        CompareOpKind::NotEq => order.is_ne(),
        CompareOpKind::Lt => order.is_lt(),
        CompareOpKind::LtE => order.is_le(),
        CompareOpKind::Gt => order.is_gt(),
        CompareOpKind::GtE => order.is_ge(),
        _ => return None,
    })
}

/// The number of items `range(*args)` yields (`None` for a zero step).
fn range_len(args: &[i64]) -> Option<i64> {
    let (start, stop, step) = match *args {
        [stop] => (0, stop, 1),
        [start, stop] => (start, stop, 1),
        [start, stop, step] => (start, stop, step),
        _ => return None,
    };
    let span = if step > 0 {
        stop.checked_sub(start)?
    } else if step < 0 {
        start.checked_sub(stop)?
    } else {
        return None;
    };
    let step = step.checked_abs()?;
    Some(if span <= 0 {
        0
    } else {
        span.checked_add(step - 1)? / step
    })
}

// ---------------------------------------------------------------------------- module pass

/// The size of a string or a tuple of `len` items, when it is small.
fn immutable_display(kind: BuiltinKind, len: usize) -> Option<SmallDisplay> {
    let len = u32::try_from(len).ok().filter(|n| *n <= SMALL_MAX)?;
    Some(SmallDisplay {
        kinds: vec![kind],
        len,
    })
}

/// The texts of a module's string constants and tuples of them ([`ModuleConstants::strs`],
/// [`ModuleConstants::str_tuples`]), one allocation per string or tuple the module writes: a
/// name bound to another (`S1 = S0`) and a tuple item share it, so the tables grow with the
/// source, not with its aliases.
#[derive(Default)]
struct SharedTexts {
    /// By the string's `Const`.
    texts: FxHashMap<VarId, Arc<str>>,
    /// By the tuple's display.
    tuples: FxHashMap<VarId, Arc<[Arc<str>]>>,
}

impl SharedTexts {
    /// The string constant `v` holds.
    fn text(&mut self, ix: &FnIndex<'_>, v: VarId) -> Option<Arc<str>> {
        match &ix.source(v)?.kind {
            InstKind::Const {
                dst,
                literal: ConstLiteral::Str(s),
            } => Some(
                self.texts
                    .entry(*dst)
                    .or_insert_with(|| Arc::from(s.as_str()))
                    .clone(),
            ),
            _ => None,
        }
    }

    /// The items of the tuple display of string constants `v` holds.
    fn tuple(&mut self, ix: &FnIndex<'_>, v: VarId) -> Option<Arc<[Arc<str>]>> {
        let InstKind::AllocBuiltin {
            dst,
            kind: BuiltinKind::Tuple,
            elems,
        } = &ix.source(v)?.kind
        else {
            return None;
        };
        if let Some(items) = self.tuples.get(dst) {
            return Some(items.clone());
        }
        let items: Arc<[Arc<str>]> = (elems.iter().enumerate())
            .map(|(i, e)| self.text(ix, *e).filter(|_| !ix.f.is_starred(*dst, i)))
            .collect::<Option<_>>()?;
        self.tuples.insert(*dst, items.clone());
        Some(items)
    }

    /// The values of the dict display of string constants `v` holds, also through a mapping
    /// proxy of it, in the order of its entries.
    fn dict_values(&mut self, ix: &FnIndex<'_>, v: VarId) -> Option<Arc<[Arc<str>]>> {
        let shown = match table_wrapper(ix, v) {
            Some((arg, TableWrapper::MappingProxy)) => arg,
            _ => v,
        };
        let InstKind::DictLiteral { entries, .. } = &ix.source(shown)?.kind else {
            return None;
        };
        (entries.iter())
            .map(|entry| match entry {
                DictEntry::KeyValue { value, .. } => self.text(ix, *value),
                DictEntry::Unpack { .. } => None,
            })
            .collect()
    }
}

/// The id of the comprehension function a call runs (`__comp_<id>`, a comprehension before
/// 3.12, called with the iterable of its first `for` clause).
pub fn comprehension_id(callee_var: Option<VarId>, callee: &str) -> Option<u32> {
    match callee_var {
        None => callee.strip_prefix("__comp_")?.parse().ok(),
        Some(_) => None,
    }
}

/// Methods of the dict of module globals that change nothing (`globals().get(name)`).
const READING_DICT_METHODS: &[&str] = &[
    "get",
    "keys",
    "values",
    "items",
    "copy",
    "__getitem__",
    "__contains__",
    "__len__",
    "__iter__",
];

/// Builtins that only read the dict they are handed as their first argument (`len(globals())`,
/// `sorted(globals())`).
const READING_BUILTINS: &[&str] = &[
    "len",
    "list",
    "tuple",
    "sorted",
    "dict",
    "set",
    "frozendict",
    "frozenset",
    "iter",
    "repr",
    "str",
    "bool",
];

/// Which module globals the code may bind behind the IR through the dict `globals()` returns
/// ([`globals_writes`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum GlobalsWrites {
    None,
    /// Only names missing from the namespace when the change runs ([`binds_only_missing`]).
    Missing,
    Any,
}

/// How `f` may bind module globals behind the IR through the dict `globals()` returns (`vars()`
/// and `locals()` are A1 hazards of their own), when the builtins `module` trusts are the real
/// ones. Storing or deleting an item, calling a method that changes the dict, or handing it on
/// where other code may change it (a stored, returned, or merged value, an argument of a call
/// other than the object a real reading builtin reads, or an operand whose operation runs
/// another object's method) may bind any name, also one declared `Final`, which the runtime does
/// not enforce, unless the change binds only a missing name ([`binds_only_missing`]). Reading
/// the dict (`globals().get(name)`, `globals()[name]`, `name in globals()`, iterating it, also
/// as the outermost iterable of a comprehension or unpacked into a display) binds nothing. The builtin `globals` itself handed on (`g = globals`) may be called anywhere, and a
/// call of whatever the code binds to that name may return the dict. `missing_name`: the
/// parameter of the module's `__getattr__` when `f` is that hook ([`missing_name_param`]).
fn globals_writes(
    f: &IrFunction,
    module: &ModuleConstants,
    missing_name: Option<VarId>,
) -> GlobalsWrites {
    namespace_writes(f, module, &["globals"], missing_name)
}

/// Whether the class body `body` of a module with the constants `module` may bind names its
/// statements do not spell: it runs `exec`, or changes the dict `locals()` or `vars()` returns
/// there, its namespace, or hands it on ([`namespace_writes`]). A body that only reads the dict
/// (`NAMES = [n for n in locals()]`) binds what its statements say.
pub fn class_body_binds_unread(body: &IrFunction, module: &ModuleConstants) -> bool {
    const NAMESPACE: &[&str] = &["locals", "vars"];
    let reads = (body.blocks.iter().flat_map(|b| &b.insts))
        .filter(|i| namespace_call(&i.kind, NAMESPACE).is_some())
        .count();
    // Every other hazard is `exec`, a frame, or the builtin under a name this does not read.
    body.a1_hazards.len() != reads
        || namespace_writes(body, module, NAMESPACE, None) != GlobalsWrites::None
}

/// The dict the call `kind` of one of the builtins `calls` without arguments returns.
fn namespace_call(kind: &InstKind, calls: &[&str]) -> Option<VarId> {
    match kind {
        InstKind::Call {
            dst,
            callee,
            callee_var: Some(_),
            args,
            kwargs,
            ..
        } if args.is_empty() && kwargs.is_empty() && calls.contains(&callee.as_str()) => Some(*dst),
        _ => None,
    }
}

/// [`globals_writes`] for the dict the builtins `calls` return in `f`.
fn namespace_writes(
    f: &IrFunction,
    module: &ModuleConstants,
    calls: &[&str],
    missing_name: Option<VarId>,
) -> GlobalsWrites {
    let insts = || f.blocks.iter().flat_map(|b| &b.insts);
    let dicts: FxHashSet<VarId> = insts()
        .filter_map(|i| namespace_call(&i.kind, calls))
        .collect();
    let names_globals = |kind: &InstKind| match kind {
        InstKind::LoadGlobal { name, .. } | InstKind::LoadName { name, .. } => {
            calls.contains(&name.as_str())
        }
        _ => false,
    };
    if dicts.is_empty() && !insts().any(|i| names_globals(&i.kind)) {
        return GlobalsWrites::None;
    }
    let ix = FnIndex::new(f, module);
    let is_dict = |v: VarId| dicts.contains(&ix.shape.copy_root(v));
    let callees: FxHashSet<VarId> = insts()
        .filter_map(|i| match &i.kind {
            InstKind::Call {
                callee_var: Some(c),
                ..
            } => Some(*c),
            _ => None,
        })
        .collect();
    let reads_only = |kind: &InstKind| match kind {
        InstKind::Copy { .. } | InstKind::MakeIter { .. } => true,
        // A comprehension iterates its outermost iterable; what its body does with the values it
        // captures is the child function's own.
        _ if let Some((_, captured)) = kind.comprehension_operands() => {
            !captured.iter().any(|v| is_dict(*v))
        }
        // `obj[d]` hands the dict to `obj.__getitem__`.
        InstKind::SubscriptLoad { obj, .. } => is_dict(*obj),
        // `[*d, *other]` iterates the dict: the display holds its keys, not the dict.
        InstKind::AllocBuiltin { dst, elems, .. } => {
            (elems.iter().enumerate()).all(|(i, e)| !is_dict(*e) || ix.shape.is_starred(*dst, i))
        }
        // `d in obj` runs `obj.__contains__(d)`, and a rich comparison runs the other operand's
        // method (reflected, when the dict's own returns `NotImplemented`) unless that is the
        // dict too.
        InstKind::Compare { op, lhs, rhs, .. } => match op {
            CompareOpKind::Is | CompareOpKind::IsNot => true,
            CompareOpKind::In | CompareOpKind::NotIn => is_dict(*rhs),
            _ => is_dict(*lhs) && is_dict(*rhs),
        },
        InstKind::MethodCall {
            recv,
            method,
            args,
            kwargs,
            ..
        } => {
            is_dict(*recv)
                && READING_DICT_METHODS.contains(&method.as_str())
                && !args
                    .iter()
                    .chain(kwargs.iter().map(|(_, v)| v))
                    .any(|v| is_dict(*v))
        }
        // Past the first argument the dict is no object read: `iter(f, d)` compares every item
        // `f` returns with it, through the item's `__eq__`.
        InstKind::Call {
            callee,
            callee_var,
            args,
            kwargs,
            ..
        } => {
            ix.builtin(*callee_var, callee)
                .is_some_and(|b| READING_BUILTINS.contains(&b))
                && kwargs.is_empty()
                && !args.iter().skip(1).any(|a| is_dict(*a))
        }
        _ => false,
    };
    let handed_on = |bb: &crate::BasicBlock| {
        bb.phis
            .iter()
            .any(|phi| phi.incoming.iter().any(|(_, v)| is_dict(*v)))
            || match bb.terminator {
                Terminator::Return(Some(v)) | Terminator::Raise(Some(v)) => is_dict(v),
                _ => false,
            }
    };
    let write = |inst: &Inst| {
        if names_globals(&inst.kind) && inst.kind.dst().is_some_and(|d| !callees.contains(&d)) {
            GlobalsWrites::Any
        } else if !inst.kind.operands().into_iter().any(is_dict) || reads_only(&inst.kind) {
            GlobalsWrites::None
        } else if binds_only_missing(&inst.kind, &is_dict, |v| {
            missing_name.is_some_and(|p| ix.shape.copy_root(v) == p)
        }) {
            GlobalsWrites::Missing
        } else {
            GlobalsWrites::Any
        }
    };
    let mut out = GlobalsWrites::None;
    for bb in &f.blocks {
        if handed_on(bb) {
            return GlobalsWrites::Any;
        }
        for inst in &bb.insts {
            out = out.max(write(inst));
            if out == GlobalsWrites::Any {
                return out;
            }
        }
    }
    out
}

/// Whether the change `kind` makes to the dict of module globals (`is_dict`) binds only a name
/// missing from it when the change runs, so it never rebinds one the module body has bound:
/// `globals().setdefault(key, value)`, or `globals()[name] = value` in the module's
/// `__getattr__`, which Python calls only for a name the namespace lacks, the key being the
/// parameter that name arrives in (`is_missing_name`). Any other change, through a helper of
/// the hook too, may bind any name, and so does a value that hands the dict on.
fn binds_only_missing(
    kind: &InstKind,
    is_dict: &dyn Fn(VarId) -> bool,
    is_missing_name: impl Fn(VarId) -> bool,
) -> bool {
    match kind {
        InstKind::SubscriptStore {
            obj, index, value, ..
        } => is_dict(*obj) && !is_dict(*value) && is_missing_name(*index),
        InstKind::MethodCall {
            recv,
            method,
            args,
            kwargs,
            star_from: None,
            ..
        } => {
            is_dict(*recv)
                && method == "setdefault"
                && kwargs.is_empty()
                && matches!(args.as_slice(), [key, value] if !is_dict(*key) && !is_dict(*value))
        }
        _ => false,
    }
}

/// The parameter Python passes the missing name in when `f` is the module's `__getattr__` (PEP
/// 562): a plain function the module body defines under that name, undecorated (a decorator may
/// call the function it receives), which no function of the module (`functions`) loads, so only
/// Python calls it, and only for a name the module's namespace lacks; a call from another module
/// is the declarations' to see ([`ModuleConstants::getattr_rebinds`]). A coroutine or generator
/// body runs later, when the name may be bound.
fn missing_name_param(
    f: &IrFunction,
    module_fn: FunctionId,
    functions: &[IrFunction],
) -> Option<VarId> {
    let hook = f.qualname == "__getattr__"
        && f.enclosing == Some(module_fn)
        && f.kind == FunctionKind::Sync
        && f.decorators.is_empty();
    let first = f.params.first().filter(|_| hook)?;
    let loads_hook = |kind: &InstKind| {
        matches!(kind, InstKind::LoadGlobal { name, .. } | InstKind::LoadName { name, .. }
            if name == "__getattr__")
    };
    let hook_loaded = (functions.iter())
        .flat_map(|g| g.blocks.iter().flat_map(|b| &b.insts))
        .any(|i| loads_hook(&i.kind));
    (!first.is_vararg && !first.is_kwarg && !first.kw_only && !hook_loaded).then_some(first.var)
}

/// The module's `__getattr__` that only Python calls, for a name the namespace lacks, and the
/// parameter that name arrives in ([`missing_name_param`]), when it is the module's only `def`
/// of that name: of two, the hook is whichever ran last.
pub fn module_getattr_hook(module: &crate::ModuleIr) -> Option<(&IrFunction, VarId)> {
    let mut named = (module.functions.iter())
        .filter(|f| f.qualname == "__getattr__" && f.enclosing == Some(module.module_fn));
    let hook = named.next()?;
    if named.next().is_some() {
        return None;
    }
    let name = missing_name_param(hook, module.module_fn, &module.functions)?;
    Some((hook, name))
}

/// How a module's code binds each module global: the stores in the module body or in a
/// function after `global name`, and the deletions (`del NAME` at module level or after
/// `global NAME`). The one count every view of a module name bound once reads: the constants
/// ([`ModuleConstants`]), the bindings the path facts trust ([`ModuleBindings`]), and the
/// declarations of the effect lane.
#[derive(Debug, Default)]
pub struct GlobalStores<'a> {
    stores: FxHashMap<&'a str, u32>,
    deleted: FxHashSet<&'a str>,
}

impl<'a> GlobalStores<'a> {
    pub fn of(functions: &'a [IrFunction]) -> Self {
        let mut out = Self::default();
        for inst in functions
            .iter()
            .flat_map(|f| f.blocks.iter().flat_map(|b| &b.insts))
        {
            match &inst.kind {
                InstKind::StoreGlobal { name, .. } => *out.stores.entry(name).or_default() += 1,
                InstKind::Delete {
                    name, global: true, ..
                } => {
                    out.deleted.insert(name);
                }
                _ => {}
            }
        }
        out
    }

    /// Stored exactly once and never deleted.
    pub fn once(&self, name: &str) -> bool {
        self.exactly(name, 1)
    }

    /// Stored exactly `times` times and never deleted.
    pub fn exactly(&self, name: &str, times: u32) -> bool {
        self.stores.get(name) == Some(&times) && !self.deleted.contains(name)
    }

    /// Stored or deleted somewhere.
    pub fn binds(&self, name: &str) -> bool {
        self.stores.contains_key(name) || self.deleted.contains(name)
    }

    /// The globals stored or deleted somewhere.
    pub fn names(&self) -> impl Iterator<Item = &'a str> + '_ {
        self.stores.keys().copied().chain(
            self.deleted
                .iter()
                .copied()
                .filter(|n| !self.stores.contains_key(n)),
        )
    }
}

/// Where a module or class body binds a name for good: what a star import before the store binds
/// is then not what the name holds once the module is loaded ([`Self::overrides`]), and an
/// earlier binding is not what the name holds once the body has run ([`Self::last_of`]).
#[derive(Debug, Clone, Copy)]
pub struct LastBindings {
    /// The nearest block dominating every return of the body that runs (`None`: none does).
    end: Option<BlockId>,
}

impl LastBindings {
    /// Of the module or class body `shape`.
    pub fn of(shape: &FnShape<'_>) -> Self {
        let tree = shape.dominators();
        let end = shape
            .f
            .blocks
            .iter()
            .filter(|b| matches!(b.terminator, Terminator::Return(_)) && shape.reachable(b.id))
            .map(|b| b.id)
            .reduce(|a, b| tree.common(a, b));
        Self { end }
    }

    /// Whether every path to the end of the body `shape` runs `block` once: outside a loop, in a
    /// block that dominates the end. A store on one branch (`if flag: name = ...`, or in an
    /// `except` clause) leaves the name unbound, or bound by something else, on the others.
    pub fn always_runs(&self, shape: &FnShape<'_>, block: BlockId) -> bool {
        shape.loop_depth(block) == 0
            && self
                .end
                .is_some_and(|end| shape.dominators().dominates(block, end))
    }

    /// Whether the store `store` in `block` of the module body `shape` binds its name after the
    /// star import ending at `star_end` on every path through both: it follows the import, in a
    /// block every path runs ([`Self::always_runs`]). A store on one branch
    /// (`if flag: from m import *` / `else: name = ...`) leaves the name to what the import binds
    /// on the others.
    pub fn overrides(
        &self,
        shape: &FnShape<'_>,
        block: BlockId,
        store: &Inst,
        star_end: u32,
    ) -> bool {
        store.span.start >= star_end && self.always_runs(shape, block)
    }

    /// Of the bindings of one name in the body `shape` (a module or class body), each by its
    /// block and the start of its statement, the indexes of those the name may hold once the body
    /// has run, and whether one of them runs on every path. The last one every path runs
    /// ([`Self::always_runs`]) replaces those before it, and the reachable ones after it run on
    /// some paths only (`if flag: name = other`); outside a loop, a statement starting later runs
    /// later. When none runs on every path, each reachable one may be the last, and the name may
    /// also be unbound.
    pub fn last_of(&self, shape: &FnShape<'_>, bindings: &[(BlockId, u32)]) -> (Vec<usize>, bool) {
        let last = bindings
            .iter()
            .filter(|(block, _)| self.always_runs(shape, *block))
            .map(|&(_, start)| start)
            .max();
        let reaching = (0..bindings.len())
            .filter(|&i| last.is_none_or(|last| bindings[i].1 >= last))
            .filter(|&i| shape.reachable(bindings[i].0))
            .collect();
        (reaching, last.is_some())
    }
}

/// The constants of a module (see [`ModuleConstants`]), knowing what its comprehension
/// functions return (`comprehensions`). `star_imports`: the end of each star import the module
/// runs (not one under `if TYPE_CHECKING:`).
fn module_constants(
    functions: &[IrFunction],
    module_fn: FunctionId,
    star_imports: &[u32],
    comprehensions: BTreeMap<u32, SmallDisplay>,
) -> ModuleConstants {
    let module = &functions[module_fn.0 as usize];
    let stores = GlobalStores::of(functions);
    // A star import binds the names the imported module exports, which heki does not read, so
    // it may bind the name of any builtin. Builtins are trusted per module, not per statement:
    // a function may run after the import wherever the import stands.
    let star_import = !star_imports.is_empty();
    let shadowed: BTreeSet<String> = BUILTIN_NAMES
        .iter()
        .filter(|b| star_import || stores.binds(b))
        .map(|b| (*b).to_owned())
        .collect();
    let mut out = ModuleConstants {
        shadowed,
        comprehensions,
        ..ModuleConstants::default()
    };
    // A builtin the module does not rebind is the real one unless some function changes the
    // globals behind the IR, which is what this decides: when no function does so with the
    // builtins taken as real, none does.
    let writes = (functions.iter())
        .map(|f| globals_writes(f, &out, missing_name_param(f, module_fn, functions)))
        .max()
        .unwrap_or(GlobalsWrites::None);
    out.dynamic = !module.a1_hazards.is_empty() || writes != GlobalsWrites::None;
    if !module.a1_hazards.is_empty() || writes == GlobalsWrites::Any {
        return out;
    }
    // A hook whose change binds only a missing name because Python alone calls it.
    out.getattr_rebinds = writes == GlobalsWrites::Missing
        && functions.iter().any(|f| {
            missing_name_param(f, module_fn, functions).is_some()
                && globals_writes(f, &out, None) == GlobalsWrites::Any
        });
    // A hook that keeps what it serves binds a global only under a name code asks the module for,
    // and a load of a builtin asks it for none: the code below reads the real builtins
    // (`_LAZY = frozenset({...})`, `set(_LAZY)` in `__dir__`).
    let real_builtins = (out.getattr_rebinds).then(|| ModuleConstants {
        dynamic: false,
        ..out.clone()
    });
    let trusting = real_builtins.as_ref().unwrap_or(&out);
    // Ints first: displays and later ints may use them (`range(N)` only through loads).
    let ix = FnIndex::new(module, trusting);
    // Whether a store binds its name after every star import depends on the last one only. A
    // change through `globals()` that binds only missing names acts as one at the start of the
    // body: it may bind a name the body does not bind on every path, but none the body binds on
    // every path once the module has loaded. A module still loading (`from m import NAME` in an
    // import cycle) may run its `__getattr__` for a name the body binds later; the body's store
    // then replaces what the hook bound, so the name holds the body's value after the load.
    let missing = (writes == GlobalsWrites::Missing).then_some(0);
    let last_star = (star_imports.iter().copied().chain(missing)).max();
    let mut ints = BTreeMap::new();
    let mut strs = BTreeMap::new();
    let mut str_tuples = BTreeMap::new();
    let mut bools = BTreeMap::new();
    let mut floats = BTreeMap::new();
    let mut imported = BTreeSet::new();
    let mut proxy_imports = BTreeMap::new();
    let mut shared = SharedTexts::default();
    let mut candidates: Vec<(String, SmallDisplay)> = Vec::new();
    // Tables by name, with the value stored and whether the display is a list or dict, which
    // the module may change.
    let mut tables: Vec<(String, VarId, bool)> = Vec::new();
    let mut str_tables = BTreeMap::new();
    let bound_always = std::cell::OnceCell::new();
    let past_checking = std::cell::OnceCell::new();
    let always_runs = |block: BlockId| {
        let last = bound_always.get_or_init(|| LastBindings::of(&ix.shape));
        last.always_runs(&ix.shape, block)
            || past_checking
                .get_or_init(|| past_type_checking(&ix, last))
                .contains(&block)
    };
    let mut dict_displays = DictDisplays::new(&ix);
    // Names bound to dict displays by one conditional expression or more, with the displays.
    let mut keyed: Vec<(String, VarId, Rc<DisplayKeys>)> = Vec::new();
    for bb in &module.blocks {
        if ix.shape.loop_depth(bb.id) > 0 {
            continue;
        }
        for (i, inst) in bb.insts.iter().enumerate() {
            let InstKind::StoreGlobal { name, value } = &inst.kind else {
                continue;
            };
            // A star import binds the public names of its module, or those its `__all__` lists,
            // which may start with an underscore.
            let star_rebinds =
                last_star.is_some_and(|end| inst.span.start < end || !always_runs(bb.id));
            if !stores.once(name) || star_rebinds {
                continue;
            }
            if holds_imported(&ix, *value) {
                imported.insert(name.clone());
            }
            if let Some(module) = proxy_import(&ix, *value) {
                proxy_imports.insert(name.clone(), module);
            }
            // A string constant, or a tuple of them, is one entry: its text, whose length is its
            // size (both are immutable, whatever their uses).
            if let Some(n) = ix.fixed_int(*value) {
                ints.insert(name.clone(), n);
            } else if let Some((key, b)) = bool_constant(&ix, name, *value) {
                bools.insert(key, b);
            } else if let Some(InstKind::Const {
                literal: ConstLiteral::Float(text),
                ..
            }) = ix.source(*value).map(|i| &i.kind)
            {
                floats.insert(name.clone(), text.clone());
            } else if let Some(text) = shared.text(&ix, *value) {
                candidates.extend(
                    immutable_display(BuiltinKind::Str, text.chars().count())
                        .map(|d| (name.clone(), d)),
                );
                strs.insert(name.clone(), text);
            } else if let Some(items) = shared.tuple(&ix, *value) {
                candidates.extend(
                    immutable_display(BuiltinKind::Tuple, items.len()).map(|d| (name.clone(), d)),
                );
                str_tuples.insert(name.clone(), items);
            } else if let Some(d) = ix.stored_display(*value, (bb.id, i)) {
                candidates.push((name.clone(), d));
            }
            // A table is bound on every path that finishes the body
            // ([`LastBindings::always_runs`]): each read of it the body makes later is the value
            // stored. Bound on some paths only, a read after they join may find no binding.
            if let Some(grows) = table_display(&ix, *value)
                && always_runs(bb.id)
            {
                tables.push((name.clone(), *value, grows));
                if let Some(values) = shared.dict_values(&ix, *value) {
                    str_tables.insert(name.clone(), values);
                }
            }
            if let Some(found) = dict_displays.of(*value)
                && always_runs(bb.id)
            {
                keyed.push((name.clone(), *value, found));
            }
        }
    }
    // The store binding a list or dict table is no place it escapes to: the uses of its value
    // are checked below, in the body and in the module's functions.
    let bound: FxHashSet<&str> = (tables.iter())
        .filter(|(_, _, grows)| *grows)
        .map(|(name, _, _)| name.as_str())
        .collect();
    // The displays tables copy, which the body may change before it copies them
    // (`_names.add("close")`, then `_LAZY = frozenset(_names)`).
    let copied: FxHashSet<VarId> = (tables.iter())
        .filter_map(|(_, value, _)| copied_display(&ix, *value))
        .filter(|display| !ix.only_called_with(*display))
        .collect();
    // The tables' values: the body's reads of a table are its value.
    let targets: FxHashSet<VarId> = (tables.iter())
        .filter(|(_, _, grows)| *grows)
        .map(|(_, value, _)| *value)
        .chain(copied.iter().copied())
        .collect();
    let grown = match targets.is_empty() {
        true => FxHashSet::default(),
        false => ix.changed_of(&bound, &targets, Change::Contents),
    };
    let grown_tables: FxHashSet<&str> = (tables.iter())
        .filter(|(_, value, grows)| *grows && grown.contains(value))
        .map(|(name, _, _)| name.as_str())
        .collect();
    let mutable: FxHashSet<&str> = (tables.iter())
        .filter(|(name, _, grows)| *grows && !grown_tables.contains(name.as_str()))
        .map(|(name, _, _)| name.as_str())
        .collect();
    let changed = match mutable.is_empty() {
        true => FxHashSet::default(),
        false => grown_by_functions(functions, module_fn, trusting, &mutable, Change::Contents),
    };
    // Names bound to one display (`FACTS = ALIAS = [...]`) hold one object: a change through
    // one of them changes the rows of each, of a mapping proxy of it, and of a later copy.
    let changed_objects: FxHashSet<VarId> = (tables.iter())
        .filter(|(name, _, _)| grown_tables.contains(name.as_str()) || changed.contains(name))
        .map(|(_, value, _)| rows_object(&ix, *value))
        .chain(
            copied
                .iter()
                .copied()
                .filter(|display| grown.contains(display)),
        )
        .collect();
    let dict_keys = fixed_dict_keys(&ix, functions, module_fn, trusting, keyed);
    let fixed: BTreeSet<String> = (tables.iter())
        .filter(|(_, value, _)| !changed_objects.contains(&rows_object(&ix, *value)))
        .filter(|(_, value, _)| {
            copied_display(&ix, *value).is_none_or(|display| !changed_objects.contains(&display))
        })
        .map(|(name, _, _)| name.clone())
        .collect();
    let shared_names = shared_names(&ix, &tables);
    out.tables = fixed;
    out.copied_tables = shared_names;
    str_tables.retain(|name, _| out.tables.contains(name));
    out.dict_keys = dict_keys;
    out.ints = ints;
    out.strs = strs;
    out.str_tuples = str_tuples;
    out.str_tables = str_tables;
    out.bools = bools;
    out.floats = floats;
    out.imported = imported;
    out.proxy_imports = proxy_imports;
    if candidates.is_empty() {
        return out;
    }
    // A display constant is small only if no function grows what its loads give (nothing
    // can grow a tuple or a string).
    let names: FxHashSet<&str> = candidates
        .iter()
        .filter(|(_, d)| !d.is_immutable())
        .map(|(n, _)| n.as_str())
        .collect();
    let changed = grown_by_functions(functions, module_fn, &out, &names, Change::Growth);
    out.displays = candidates
        .into_iter()
        .filter(|(n, _)| !changed.contains(n))
        .collect();
    out
}

/// The names the module body (`ix`) binds to one object, and the objects the `tables` view or copy
/// ([`ModuleConstants::copied_tables`]).
fn shared_names(ix: &FnIndex<'_>, tables: &[(String, VarId, bool)]) -> SharedNames {
    let budget = Budget::of_function("heki_ir::facts::shared_names", ix.f);
    // By object, each name bound to it.
    let mut bound: Vec<(VarId, &str)> = Vec::new();
    let mut objects = Vec::new();
    for inst in ix.f.blocks.iter().flat_map(|b| &b.insts) {
        if let InstKind::StoreGlobal { name, value } = &inst.kind {
            objects.clear();
            ix.objects(&budget, *value, &mut objects);
            bound.extend(objects.iter().map(|object| (*object, name.as_str())));
        }
    }
    bound.sort_unstable();
    bound.dedup();
    let others = tables.iter().flat_map(|(name, value, _)| {
        let viewed = Some(rows_object(ix, *value)).filter(|o| *o != ix.shape.copy_root(*value));
        let copied = copied_display(ix, *value);
        (viewed.map(|o| (o, name.as_str(), false)).into_iter())
            .chain(copied.map(|o| (o, name.as_str(), true)))
    });
    let mut shared = SharedNames::new();
    let mut places: FxHashMap<VarId, usize> = FxHashMap::default();
    for (object, name, copy) in (bound.iter().map(|(o, name)| (*o, *name, false))).chain(others) {
        let names = &bound[bound.partition_point(|(o, _)| *o < object)..];
        let names = names.iter().take_while(|(o, _)| *o == object);
        if names.clone().all(|(_, other)| *other == name) {
            continue;
        }
        let place = *places.entry(object).or_insert(shared.objects.len());
        if place == shared.objects.len() {
            (shared.objects).push(names.map(|(_, n)| (*n).to_owned()).collect());
        }
        let by_table = match copy {
            true => &mut shared.copies,
            false => &mut shared.tables,
        };
        by_table.entry(name.to_owned()).or_default().push(place);
    }
    shared
}

/// The module globals of `names` (containers) whose object the module hands to code heki does not
/// follow, which may change it ([`Change::HandedOn`]): through a value of the name in the module
/// body, a load of it in a function, or a value a function binds it to. A class body hands on
/// what it binds to a name ([`FnIndex::changed_or_bound_vars`]). Two names the module body binds
/// to one object are no place it is handed to ([`ModuleConstants::copied_tables`] keeps them, and
/// a reader asks for each); a function doing so (`global _shared`, then `_shared = HANDLERS`)
/// hands the object on.
///
/// A name with [`INNER`] after it (`TABLE[]`) is one whose items, or theirs, the module changes or
/// hands on (`TABLE["a"]["run"] = run`): heki reads no change of a container inside another. Each
/// [`INNER`] more leaves out one level of them ([`FnIndex::holding`]).
pub fn handed_on(
    functions: &[IrFunction],
    module_fn: FunctionId,
    constants: &ModuleConstants,
    names: &FxHashSet<&str>,
) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for f in functions {
        let mut held: Vec<(&str, VarId)> = Vec::new();
        let mut stores: Vec<(&str, VarId)> = Vec::new();
        for inst in f.blocks.iter().flat_map(|b| &b.insts) {
            match &inst.kind {
                InstKind::StoreGlobal { name, value } if names.contains(name.as_str()) => {
                    stores.push((name, *value));
                }
                InstKind::LoadGlobal { dst, name, .. } | InstKind::LoadName { dst, name }
                    if names.contains(name.as_str()) =>
                {
                    held.push((name, *dst));
                }
                _ => {}
            }
        }
        if stores.is_empty() && held.is_empty() {
            continue;
        }
        let ix = FnIndex::new(f, constants);
        let budget = Budget::of_function("heki_ir::facts::handed_on", f);
        let loads: FxHashSet<VarId> = held.iter().map(|(_, dst)| *dst).collect();
        let mut objects = Vec::new();
        for (name, value) in stores {
            objects.clear();
            let all = ix.objects(&budget, value, &mut objects);
            out.extend((!all).then(|| name.to_owned()));
            held.extend(objects.iter().map(|object| (name, *object)));
        }
        let mut handed = match f.is_class_body {
            true => ix.changed_or_bound_vars(Change::HandedOn),
            false => {
                let targets = held.iter().map(|(_, object)| *object).collect();
                ix.changed_of(names, &targets, Change::HandedOn)
            }
        };
        let items: FxHashSet<VarId> = (0..f.var_names.len())
            .map(|i| VarId(i as u32))
            .filter(|v| ix.item_of(*v).is_some())
            .collect();
        let mut changed = match f.is_class_body {
            _ if items.is_empty() => FxHashSet::default(),
            true => ix.changed_or_bound_vars(Change::Contents),
            false => ix.changed_of(&FxHashSet::default(), &items, Change::Contents),
        };
        // A proxy of a table the module body binds is another name of the table
        // ([`ModuleConstants::copied_tables`]).
        let other = |v: &VarId| {
            f.id != module_fn || ix.proxied(*v).is_none_or(|of| ix.item_of(of).is_some())
        };
        changed.extend(ix.views().filter(other));
        let holding = ix.holding(changed);
        out.extend(held.iter().filter_map(|(name, object)| {
            let depth = *holding.get(object)?;
            Some((*name).to_owned() + &INNER.repeat(depth))
        }));
        let mut first: FxHashMap<VarId, &str> = FxHashMap::default();
        for &(name, object) in &held {
            let kept = f.id == module_fn && !loads.contains(&object);
            if *first.entry(object).or_insert(name) != name && !kept {
                handed.insert(object);
            }
        }
        let names = held.iter().filter(|(_, object)| handed.contains(object));
        out.extend(names.map(|(name, _)| (*name).to_owned()));
    }
    out
}

/// The module globals of `names` whose object a function of the module other than its body
/// `module_fn` may change as `change` says through a load of the name
/// ([`FnIndex::changed_vars`]), or a class body binds to one of its names: an attribute of the
/// class, which code anywhere may change through the class or an instance (`handlers =
/// HANDLERS`, then `self.handlers[kind] = run`).
pub fn grown_by_functions(
    functions: &[IrFunction],
    module_fn: FunctionId,
    constants: &ModuleConstants,
    names: &FxHashSet<&str>,
    change: Change,
) -> FxHashSet<String> {
    let mut changed: FxHashSet<String> = FxHashSet::default();
    for f in functions {
        if f.id == module_fn {
            continue;
        }
        let loads: Vec<(VarId, &str)> = f
            .blocks
            .iter()
            .flat_map(|b| &b.insts)
            .filter_map(|inst| match &inst.kind {
                InstKind::LoadGlobal { dst, name, .. } | InstKind::LoadName { dst, name }
                    if names.contains(name.as_str()) =>
                {
                    Some((*dst, name.as_str()))
                }
                _ => None,
            })
            .collect();
        if loads.is_empty() {
            continue;
        }
        let index = FnIndex::new(f, constants);
        let grown = match f.is_class_body {
            true => index.changed_or_bound_vars(change),
            false => index.changed_vars(!only_for_dir(functions, module_fn, f), change),
        };
        for (dst, name) in loads {
            if grown.contains(&dst) {
                changed.insert(name.to_owned());
            }
        }
    }
    changed
}

/// Whether each call of the module's `__dir__` gives a new object (`return sorted(__all__)`), so
/// that code changing it changes nothing of the module. `false` where the module may bind the
/// name to anything but a `def`, or a `def` may return an object something else holds.
pub fn dir_is_new(
    functions: &[IrFunction],
    module_fn: FunctionId,
    constants: &ModuleConstants,
) -> bool {
    let mut defs = functions.iter().filter(|f| f.qualname == "__dir__");
    let body = &functions[module_fn.0 as usize];
    let binds_def = |f: &IrFunction| {
        let shape = FnShape::new(f);
        (f.blocks.iter().flat_map(|b| &b.insts)).all(|i| match &i.kind {
            InstKind::StoreGlobal { name, value } if name == "__dir__" => {
                let made = shape.inst(shape.copy_root(*value)).map(|i| &i.kind);
                f.id == body.id && matches!(made, Some(InstKind::MakeClosure { .. }))
            }
            _ => true,
        })
    };
    defs.clone().next().is_some()
        && functions.iter().all(binds_def)
        && defs.all(|f| {
            let index = FnIndex::new(f, constants);
            (f.blocks.iter()).all(|b| match b.terminator {
                Terminator::Return(Some(v)) => index.is_new(v),
                _ => true,
            })
        })
}

/// Whether `f` is the module's `__dir__`, which no code of the module reads, neither by its name
/// nor as the object its `def` in the module body makes, which only the name gets: `dir(module)`
/// calls it, and copies what it returns.
fn only_for_dir(functions: &[IrFunction], module_fn: FunctionId, f: &IrFunction) -> bool {
    let named = |i: &Inst| matches!(&i.kind, InstKind::LoadGlobal { name, .. } | InstKind::LoadName { name, .. } if name == "__dir__");
    f.qualname == "__dir__"
        && !(functions.iter().flat_map(|f| &f.blocks)).any(|b| b.insts.iter().any(named))
        && (functions.iter().filter(|g| g.id == module_fn)).all(|body| {
            let shape = FnShape::new(body);
            (body.blocks.iter().flat_map(|b| &b.insts)).all(|i| match &i.kind {
                InstKind::MakeClosure { dst, func_id, .. } if *func_id == Some(f.id) => {
                    let [Use::Inst(b, i)] = shape.readers(*dst) else {
                        return false;
                    };
                    let bound = &body.block(*b).insts[*i as usize].kind;
                    matches!(bound, InstKind::StoreGlobal { .. })
                }
                _ => true,
            })
        })
}

/// The dict displays a stored value is one of, and the string keys any of them holds
/// ([`ModuleConstants::dict_keys`]), each list sorted, each item once.
struct DisplayKeys {
    displays: Vec<VarId>,
    keys: Vec<String>,
}

/// [`DisplayKeys`] of the values the module body stores, under one budget for the module.
struct DictDisplays<'i, 'a> {
    ix: &'i FnIndex<'a>,
    budget: OnceCell<Budget>,
    /// The answer of each value a walk started from (a copy root), `None` for one that is not
    /// dict displays alone. A later walk takes it instead of walking that value again, so that
    /// stores of a chain of conditional expressions (`p1 = p0 if flag else q`, `p2 = p1 if flag
    /// else q`, ...) take a step or two each, not one per link before them.
    answers: FxHashMap<VarId, Option<Rc<DisplayKeys>>>,
}

impl<'i, 'a> DictDisplays<'i, 'a> {
    fn new(ix: &'i FnIndex<'a>) -> Self {
        Self {
            ix,
            budget: OnceCell::new(),
            answers: FxHashMap::default(),
        }
    }

    /// The dict displays `value` is one of (a display, or a conditional expression of them);
    /// `None` for any other value, a display with a key that is no string literal, or one with a
    /// `**` entry.
    fn of(&mut self, value: VarId) -> Option<Rc<DisplayKeys>> {
        let ix = self.ix;
        let start = ix.shape.copy_root(value);
        if let Some(answer) = self.answers.get(&start) {
            return answer.clone();
        }
        let budget = (self.budget)
            .get_or_init(|| Budget::of_function("heki_ir::facts::FnIndex::grown_vars", ix.f));
        let answers = &self.answers;
        let mut displays = Vec::new();
        let mut keys: BTreeSet<String> = BTreeSet::new();
        let next = |v: VarId, out: &mut Vec<VarId>| ix.alias_sources_of(ix.shape.copy_root(v), out);
        let visit = |v: VarId| {
            let v = ix.shape.copy_root(v);
            if let Some(answer) = answers.get(&v) {
                return match answer {
                    Some(found) => {
                        displays.extend(&found.displays);
                        keys.extend(found.keys.iter().cloned());
                        Visit::Prune
                    }
                    None => Visit::Stop(()),
                };
            }
            match (ix.shape.def(v), ix.shape.inst(v).map(|i| &i.kind)) {
                (Def::Phi(..), _) => Visit::Expand,
                (_, Some(InstKind::DictLiteral { entries, .. })) => {
                    let literal: Option<Vec<&str>> = (entries.iter())
                        .map(|entry| match entry {
                            DictEntry::KeyValue { key, .. } => ix.shape.str_const(*key),
                            DictEntry::Unpack { .. } => None,
                        })
                        .collect();
                    match literal {
                        Some(own) => {
                            displays.push(v);
                            keys.extend(own.into_iter().map(str::to_owned));
                            Visit::Prune
                        }
                        None => Visit::Stop(()),
                    }
                }
                _ => Visit::Stop(()),
            }
        };
        let walked = reach(budget, [start], next, visit);
        let answer = matches!(walked, Answer::Known(None)).then(|| {
            displays.sort_unstable();
            displays.dedup();
            Rc::new(DisplayKeys {
                displays,
                keys: keys.into_iter().collect(),
            })
        });
        self.answers.insert(start, answer.clone());
        answer
    }
}

/// [`ModuleConstants::dict_keys`] of the names `keyed` binds (each with its stored value, its
/// displays and their keys, [`DictDisplays`]) that no code changes: neither the module body, nor
/// a function through a load of the name, nor through another name bound to the same value.
fn fixed_dict_keys(
    ix: &FnIndex<'_>,
    functions: &[IrFunction],
    module_fn: FunctionId,
    constants: &ModuleConstants,
    keyed: Vec<(String, VarId, Rc<DisplayKeys>)>,
) -> BTreeMap<String, Vec<String>> {
    if keyed.is_empty() {
        return BTreeMap::new();
    }
    let names: FxHashSet<&str> = keyed.iter().map(|(n, ..)| n.as_str()).collect();
    let targets: FxHashSet<VarId> = (keyed.iter())
        .flat_map(|(_, value, found)| found.displays.iter().chain([value]).copied())
        .collect();
    let in_body = ix.changed_of(&names, &targets, Change::Contents);
    let in_functions =
        grown_by_functions(functions, module_fn, constants, &names, Change::Contents);
    // The displays of a name a function changes, which another name bound to the same display
    // (`defaults = OPTIONS`) shares.
    let changed_displays: FxHashSet<VarId> = (keyed.iter())
        .filter(|(name, ..)| in_functions.contains(name.as_str()))
        .flat_map(|(_, _, found)| found.displays.iter().copied())
        .collect();
    (keyed.into_iter())
        .filter(|(name, value, found)| {
            !in_functions.contains(name.as_str())
                && !in_body.contains(value)
                && !(found.displays.iter())
                    .any(|d| in_body.contains(d) || changed_displays.contains(d))
        })
        .map(|(name, _, found)| (name, found.keys.clone()))
        .collect()
}

/// Whether `value` is a table display ([`ModuleConstants::tables`]), and if so whether code may
/// change it: a tuple display (no), a list, set, or dict display (yes), a call of a builtin that
/// copies a tuple, list, or set display into a new collection ([`TableWrapper::Copy`], as that
/// collection), or of `types.MappingProxyType` around a dict display (no: the proxy has no method
/// that changes the dict, and a change of the dict through another name changes the proxy's rows,
/// [`rows_object`]).
fn table_display(ix: &FnIndex<'_>, value: VarId) -> Option<bool> {
    match &ix.source(value)?.kind {
        InstKind::AllocBuiltin {
            kind: BuiltinKind::Tuple,
            ..
        } => Some(false),
        InstKind::AllocBuiltin {
            kind: BuiltinKind::List | BuiltinKind::Set,
            ..
        }
        | InstKind::DictLiteral { .. } => Some(true),
        _ => {
            let (arg, wrapper) = table_wrapper(ix, value)?;
            match (wrapper, &ix.source(arg)?.kind) {
                (
                    TableWrapper::Copy { grows },
                    InstKind::AllocBuiltin {
                        kind: BuiltinKind::Tuple | BuiltinKind::List | BuiltinKind::Set,
                        ..
                    },
                ) => Some(grows),
                (TableWrapper::MappingProxy, InstKind::DictLiteral { .. }) => Some(false),
                _ => None,
            }
        }
    }
}

/// A call [`table_display`] reads through.
#[derive(Clone, Copy, PartialEq, Eq)]
enum TableWrapper {
    /// A builtin collection made of the items its argument holds when it is called: `frozenset`
    /// or `tuple`, which no code changes, or `set` or `list`, which code may.
    Copy { grows: bool },
    /// A view of its argument.
    MappingProxy,
}

/// The one argument of the call at `value`, when it calls a builtin that copies a collection or
/// `types.MappingProxyType`, imported from `types` (`MappingProxyType({...})`) or read from the
/// module (`types.MappingProxyType({...})`).
fn table_wrapper(ix: &FnIndex<'_>, value: VarId) -> Option<(VarId, TableWrapper)> {
    match &ix.source(value)?.kind {
        InstKind::Call {
            callee_var,
            callee,
            args,
            kwargs,
            star_from: None,
            ..
        } if kwargs.is_empty() && args.len() == 1 => {
            let wrapper = match ix.builtin(*callee_var, callee) {
                Some("frozenset" | "tuple") => Some(TableWrapper::Copy { grows: false }),
                Some("set" | "list") => Some(TableWrapper::Copy { grows: true }),
                _ => (callee_var.and_then(|c| proxy_import(ix, c)) == Some(false))
                    .then_some(TableWrapper::MappingProxy),
            };
            wrapper.map(|wrapper| (args[0], wrapper))
        }
        InstKind::MethodCall {
            recv,
            method,
            args,
            kwargs,
            star_from: None,
            ..
        } if kwargs.is_empty() && args.len() == 1 && method == "MappingProxyType" => {
            (proxy_import(ix, *recv) == Some(true)).then_some((args[0], TableWrapper::MappingProxy))
        }
        _ => None,
    }
}

/// Whether `v` is the module `types` (`true`) or its `MappingProxyType` (`false`), by an import
/// of the function or of the module ([`ModuleConstants::proxy_imports`]).
fn proxy_import(ix: &FnIndex<'_>, v: VarId) -> Option<bool> {
    match &ix.source(v)?.kind {
        InstKind::Import {
            module,
            name,
            is_lazy: false,
            relative: false,
            ..
        } => match (module.as_deref(), name.as_str()) {
            (Some("types"), "MappingProxyType") => Some(false),
            (None, "types") => Some(true),
            _ => None,
        },
        InstKind::LoadGlobal { name, .. } => ix.module.proxy_imports.get(name).copied(),
        _ => None,
    }
}

/// The display the collection `value` is a copy of ([`TableWrapper::Copy`]).
fn copied_display(ix: &FnIndex<'_>, value: VarId) -> Option<VarId> {
    match table_wrapper(ix, value)? {
        (display, TableWrapper::Copy { .. }) => Some(ix.shape.copy_root(display)),
        (_, TableWrapper::MappingProxy) => None,
    }
}

/// The object whose items a table bound to `value` holds: the dict a mapping proxy shows, or
/// the value's own object (a copy is one, [`copied_display`]). Names bound to it share its changes
/// (`TABLE = MappingProxyType(backing := {...})`, then `backing.clear()`).
fn rows_object(ix: &FnIndex<'_>, value: VarId) -> VarId {
    match table_wrapper(ix, value) {
        Some((arg, TableWrapper::MappingProxy)) => ix.shape.copy_root(arg),
        _ => ix.shape.copy_root(value),
    }
}

/// Whether `value` holds what another module binds ([`ModuleConstants::imported`]): an import
/// or an attribute of one, or a tuple display holding one.
fn holds_imported(ix: &FnIndex<'_>, value: VarId) -> bool {
    // At least as many attributes as the declarations follow from an import (`a.b.c.KEY`).
    const MAX_ATTRS: usize = 16;
    let imported = |v: VarId| {
        let mut cur = v;
        for _ in 0..=MAX_ATTRS {
            match ix.source(cur).map(|i| &i.kind) {
                Some(InstKind::Import { .. }) => return true,
                Some(InstKind::AttrLoad { obj, .. }) => cur = *obj,
                _ => return false,
            }
        }
        false
    };
    match ix.source(value).map(|i| &i.kind) {
        Some(InstKind::AllocBuiltin {
            kind: BuiltinKind::Tuple,
            elems,
            ..
        }) => elems.iter().any(|e| imported(*e)),
        _ => imported(value),
    }
}

/// The entry of [`ModuleConstants::bools`] the module global `name` bound to `value` makes: a
/// `True` / `False` literal, `TYPE_CHECKING` imported from `typing` (or `typing_extensions`), or
/// the module `typing` itself, whose `TYPE_CHECKING` the dotted key holds.
fn bool_constant(ix: &FnIndex<'_>, name: &str, value: VarId) -> Option<(String, bool)> {
    const TYPING: [&str; 2] = ["typing", "typing_extensions"];
    match &ix.source(value)?.kind {
        InstKind::Const {
            literal: ConstLiteral::Bool(b),
            ..
        } => Some((name.to_owned(), *b)),
        // A package's own `typing` module (`from .typing import TYPE_CHECKING`) is not the
        // standard library's.
        InstKind::Import {
            module: Some(module),
            name: imported,
            is_lazy: false,
            relative: false,
            ..
        } if TYPING.contains(&module.as_str()) && imported == "TYPE_CHECKING" => {
            Some((name.to_owned(), false))
        }
        InstKind::Import {
            module: None,
            name: imported,
            is_lazy: false,
            relative: false,
            ..
        } if TYPING.contains(&imported.as_str()) => Some((format!("{name}.TYPE_CHECKING"), false)),
        _ => None,
    }
}

/// The first block of the side of `if TYPE_CHECKING:` that runs (its `else:`, or the body of `if
/// not TYPE_CHECKING:`), for each such test of the module body `ix` that every path runs
/// ([`LastBindings::always_runs`]): no run takes the paths around that block.
fn past_type_checking(ix: &FnIndex<'_>, last: &LastBindings) -> FxHashSet<BlockId> {
    let is_false = |test: VarId| match ix.source(test).map(|i| &i.kind) {
        Some(InstKind::AttrLoad { obj, attr, .. }) => bool_constant(ix, "", *obj)
            .is_some_and(|(key, _)| key.strip_prefix('.') == Some(attr.as_str())),
        _ => bool_constant(ix, "", test).is_some_and(|(key, value)| key.is_empty() && !value),
    };
    // A block that may raise into a handler may end before its test.
    (ix.f.blocks.iter().filter(|b| b.exc_target.is_none()))
        .filter_map(|b| {
            let Terminator::Branch {
                cond,
                then_bb,
                else_bb,
            } = b.terminator
            else {
                return None;
            };
            let (test, side) = match ix.source(cond).map(|i| &i.kind) {
                Some(InstKind::UnaryOp {
                    op: UnaryOpKind::Not,
                    operand,
                    ..
                }) => (*operand, then_bb),
                _ => (cond, else_bb),
            };
            (is_false(test) && last.always_runs(&ix.shape, b.id)).then_some(side)
        })
        .collect()
}

/// The functions that receive their first iterable from the function creating them (a
/// generator expression, a comprehension before 3.12): that creator and the iterable.
fn passed_iterables(functions: &[IrFunction]) -> FxHashMap<FunctionId, (FunctionId, VarId)> {
    let mut out = FxHashMap::default();
    for f in functions {
        for inst in f.blocks.iter().flat_map(|b| &b.insts) {
            if let Some((child, iterable)) = passed_iterable(&inst.kind) {
                out.insert(child, (f.id, iterable));
            }
        }
    }
    out
}

/// The child scope `kind` makes that receives its first iterable from the function making it
/// (a generator expression, a comprehension before 3.12), and that iterable.
pub fn passed_iterable(kind: &InstKind) -> Option<(FunctionId, VarId)> {
    match kind {
        InstKind::MakeGenExpr {
            func_id: Some(child),
            outer_iter,
            ..
        } => Some((*child, *outer_iter)),
        InstKind::Call {
            callee_var,
            callee,
            args,
            ..
        } => Some((
            FunctionId(comprehension_id(*callee_var, callee)?),
            *args.first()?,
        )),
        _ => None,
    }
}

/// How many rounds [`refine_loops`] takes at most: what a comprehension function returns can
/// bound a loop, whose comprehension's result it then bounds in turn.
const REFINE_ROUNDS: usize = 3;

/// Refine every loop's [`LoopBound`] and [`NaturalLoop::len_caps`] once the whole module is
/// lowered: names and module constants bound to small displays, `range` of constant
/// expressions, builtin wrappers, and iterables a test caps (`if len(xs) > 6: raise`) become
/// fixed trip counts; and decide what the module's comprehension functions return.
pub(crate) fn refine_loops(
    functions: &mut [IrFunction],
    module_fn: FunctionId,
    hints: &[(FunctionId, Vec<LoopHint>)],
    star_imports: &[u32],
) -> ModuleConstants {
    let passed_iterables = passed_iterables(functions);
    for (child, passed) in &passed_iterables {
        if let Some(f) = functions.get_mut(child.0 as usize) {
            f.passed_from = Some(*passed);
        }
    }
    let mut constants = module_constants(functions, module_fn, star_imports, BTreeMap::new());
    for _ in 0..REFINE_ROUNDS {
        refine_round(functions, hints, &constants);
        let returned = comprehension_results(functions, &constants);
        if returned == constants.comprehensions {
            break;
        }
        constants = module_constants(functions, module_fn, star_imports, returned);
    }
    constants
}

/// What each comprehension function returns, when the code fixes its size (its loop runs over
/// the iterable its creator passes, which [`refine_round`] bounds).
fn comprehension_results(
    functions: &[IrFunction],
    constants: &ModuleConstants,
) -> BTreeMap<u32, SmallDisplay> {
    let ids: FxHashSet<u32> = functions
        .iter()
        .flat_map(|f| f.blocks.iter().flat_map(|b| &b.insts))
        .filter_map(|inst| match &inst.kind {
            InstKind::Call {
                callee_var, callee, ..
            } => comprehension_id(*callee_var, callee),
            _ => None,
        })
        .collect();
    let mut out = BTreeMap::new();
    for id in ids {
        if let Some(d) = functions
            .get(id as usize)
            .and_then(|f| FnIndex::new(f, constants).returned_display())
        {
            out.insert(id, d);
        }
    }
    out
}

/// The bounds of the iterables functions pass to the child scopes they create (a generator
/// expression, a comprehension function before 3.12), where each creator evaluates them: one
/// index per creator and one answer per iterable, however many child scopes a function creates.
struct PassedBounds<'a> {
    functions: &'a [IrFunction],
    constants: &'a ModuleConstants,
    creators: FxHashMap<FunctionId, FnIndex<'a>>,
    bounds: FxHashMap<(FunctionId, VarId), Option<u32>>,
}

impl<'a> PassedBounds<'a> {
    fn new(functions: &'a [IrFunction], constants: &'a ModuleConstants) -> Self {
        Self {
            functions,
            constants,
            creators: FxHashMap::default(),
            bounds: FxHashMap::default(),
        }
    }

    /// The bound of `it`, when it is the iterable `f` receives as `.0` from the function
    /// creating it.
    fn of(&mut self, f: &IrFunction, it: VarId) -> Option<u32> {
        let (creator, iterable) = f.passed_from?;
        (f.var_name(it) == Some(".0")).then_some(())?;
        *self.bounds.entry((creator, iterable)).or_insert_with(|| {
            self.creators
                .entry(creator)
                .or_insert_with(|| {
                    FnIndex::new(&self.functions[creator.0 as usize], self.constants)
                })
                .iter_bound_alone(iterable, &mut |_| None)
        })
    }
}

/// One pass of [`refine_loops`] over the loops still `Unbounded` (and every loop's caps).
fn refine_round(
    functions: &mut [IrFunction],
    hints: &[(FunctionId, Vec<LoopHint>)],
    constants: &ModuleConstants,
) {
    for (fi, li, bound, caps, none_retries) in refined_loops(functions, hints, constants) {
        let lp = &mut functions[fi].loops[li];
        lp.bound = bound;
        lp.len_caps = caps;
        lp.none_retries = none_retries;
    }
}

/// A loop [`refined_loops`] changes: the index of the function and of the loop, and the new
/// bound, caps and `None` retries.
type RefinedLoop = (usize, usize, LoopBound, Vec<LenCap>, Vec<VarId>);

/// The loops of `hints` whose bound, caps or `None` retries [`refine_round`] changes.
fn refined_loops(
    functions: &[IrFunction],
    hints: &[(FunctionId, Vec<LoopHint>)],
    constants: &ModuleConstants,
) -> Vec<RefinedLoop> {
    let mut updates: Vec<RefinedLoop> = Vec::new();
    let mut passed = PassedBounds::new(functions, constants);
    for (fid, loop_hints) in hints {
        let f = &functions[fid.0 as usize];
        let needs = f
            .loops
            .iter()
            .zip(loop_hints)
            .any(|(lp, h)| lp.bound == LoopBound::Unbounded || !h.cap_tests.is_empty());
        if !needs {
            continue;
        }
        let ix = FnIndex::new(f, constants);
        // One reader and one budget for the function's loops.
        let budget = Budget::of_function("heki_ir::facts::waits_every_iteration", f);
        let paths = OnceCell::new();
        for (li, (lp, hint)) in f.loops.iter().zip(loop_hints).enumerate() {
            let mut bound = lp.bound;
            if bound == LoopBound::Unbounded
                && let Some(n) = ix
                    .fixed_trip(lp, &mut |_| None, SMALL_MAX)
                    .or_else(|| ix.loop_iterable(lp).and_then(|it| passed.of(f, it)))
            {
                bound = if hint.retry_body {
                    LoopBound::RetryPattern
                } else {
                    LoopBound::ConstSmall(n)
                };
            }
            if bound == LoopBound::Unbounded {
                bound = if let Some(n) = ix.counted_trips(lp, SMALL_MAX) {
                    LoopBound::ConstSmall(n)
                } else if hint.repeats
                    && waits_every_iteration(&ix, li, lp, || {
                        paths.get_or_init(|| Paths::new(&ix, &PathReader::ir(), &budget))
                    })
                {
                    if hint.forever {
                        LoopBound::DaemonPolling
                    } else {
                        LoopBound::RetryPattern
                    }
                } else if hint.repeats
                    && repeats_only_after_a_catch(&ix, li, lp, || {
                        paths.get_or_init(|| Paths::new(&ix, &PathReader::ir(), &budget))
                    })
                {
                    LoopBound::RetryPattern
                } else {
                    LoopBound::Unbounded
                };
            }
            let none_retries = if bound == LoopBound::Unbounded && hint.repeats {
                none_retries(&ix, li, lp, || {
                    paths.get_or_init(|| Paths::new(&ix, &PathReader::ir(), &budget))
                })
            } else {
                Vec::new()
            };
            let caps: Vec<LenCap> = if hint.cap_tests.is_empty() {
                Vec::new()
            } else {
                lp.body
                    .iter()
                    .flat_map(|b| &f.block(*b).insts)
                    .filter_map(|i| match &i.kind {
                        InstKind::Compare { op, lhs, rhs, .. }
                            if hint.cap_tests.contains(&i.span) =>
                        {
                            ix.len_cap(*op, *lhs, *rhs)
                        }
                        _ => None,
                    })
                    .collect()
            };
            if bound != lp.bound || !caps.is_empty() || none_retries != lp.none_retries {
                updates.push((fid.0 as usize, li, bound, caps, none_retries));
            }
        }
    }
    updates
}

#[cfg(test)]
mod tests {
    use super::{CompareOpKind, compare_holds, counted_trips_past, mirrored, range_len};

    #[test]
    fn range_len_matches_python() {
        for (args, n) in [
            (vec![3], 3),
            (vec![-2], 0),
            (vec![2, 5], 3),
            (vec![5, 2], 0),
            (vec![0, 10, 3], 4),
            (vec![10, 0, -3], 4),
            (vec![0, 10, -1], 0),
        ] {
            assert_eq!(range_len(&args), Some(n), "{args:?}");
        }
        assert_eq!(range_len(&[0, 1, 0]), None);
        assert_eq!(range_len(&[]), None);
    }

    #[test]
    fn a_mirrored_comparison_holds_for_the_operands_swapped() {
        use CompareOpKind::{Eq, Gt, GtE, Lt, LtE, NotEq};
        use std::cmp::Ordering::{Equal, Greater, Less};
        for op in [Lt, LtE, Gt, GtE, Eq, NotEq] {
            for order in [Less, Equal, Greater] {
                assert_eq!(
                    compare_holds(op, order),
                    compare_holds(mirrored(op), order.reverse()),
                    "{op:?} {order:?}"
                );
            }
        }
    }

    #[test]
    fn counted_trips_past_matches_running_the_loop() {
        use CompareOpKind::{Gt, GtE, Lt, LtE, NotEq};
        let run = |start: i64, step: i64, limit: i64, op: CompareOpKind| {
            let mut value = start;
            for trips in 0..10_000u32 {
                let order = value.cmp(&limit);
                if !compare_holds(op, order)? {
                    return Some(trips);
                }
                value += step;
            }
            None
        };
        for (start, step, limit, op) in [
            (0, 1, 1000, Lt),
            (0, 3, 1000, Lt),
            (5, 1, 0, Lt),
            (0, 2, 999, LtE),
            (1000, -1, 0, Gt),
            (1000, -7, 3, Gt),
            (1000, -1, 0, GtE),
            (0, 4, 1000, NotEq),
            (0, 3, 1000, NotEq),
            (0, -1, 10, NotEq),
            (0, -1, 10, Lt),
        ] {
            assert_eq!(
                counted_trips_past(start, step, limit, op),
                run(start, step, limit, op),
                "{start} {step} {limit} {op:?}"
            );
        }
    }
}
