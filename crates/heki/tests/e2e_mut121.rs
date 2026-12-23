//! `MUT121` (`restored-attribute-unset`) end to end: the request's toy (a `__getstate__` that
//! filters the namespace with no `__setstate__`, a `__setstate__` that sets one attribute of
//! two, and a `cls.__new__(cls)` constructor that leaves one out), copies made through
//! `Snapshot.__new__(Snapshot)` and `self.__class__.__new__(self.__class__)` in an instance
//! method and `object.__new__(Blank)` in a function of the module (one that sets every
//! attribute is not reported), a subclass of a base with the
//! restore path, a class with `__deepcopy__` (the claim names pickle only), and one class per
//! premise taken away: a later setter, a `copyreg` registration, `__reduce__`, `hasattr` and
//! `except` guards, an escape into a call, an external base, a metaclass, `__getattr__`, a
//! class-level default, a method `__init__` calls, a static method, states heki cannot list,
//! `setdefault` (also with no default) and `__init__` in `__setstate__`, a `pop` a later copy of
//! the namespace's items undoes, a deletion a call before it in a `try` may skip. The project targets Python 3.11, so a
//! comprehension filtering the namespace runs in a frame of its own (`Tally`, `FilteredBase`);
//! one building a list, keeping each item as the value, over another object's namespace, or
//! keeping every key leaves nothing out, or looping over `zip(keys, values)` (not the
//! namespace) says nothing about what the state leaves out. A store under a computed name
//! through an object of no class heki knows (a serializer's `setattr(obj, key, value)`) leaves
//! the reports as they are; a store of the attribute by name through one holds its report back.
//! The language server's step is in `lsp_oracle.rs` (`mut121`).

mod common;

use common::Project;
use serde_json::Value;

const TOY: &str = r#""""Request 53-1: a restore path (unpickling, copy, an alternate constructor) leaves state unset that a method reads.

README: every class below is restored or built without running ``__init__``:
- ``pickle``/``copy`` call ``__reduce_ex__``; the default restores ``__getstate__()`` (or ``__dict__``) through
  ``__setstate__`` (or ``__dict__.update``), so ``__init__`` does not run;
- an alternate constructor builds the object with ``cls.__new__(cls)``;
- an exception is rebuilt as ``cls(*self.args)``.

REPORT lines (heki 0.21.0 with every non-contract rule: silent on all of them):
  65  ``with self._lock`` after ``__getstate__`` dropped ``_lock`` and nothing restores it (exact)
  90  ``self._index`` that the explicit ``__setstate__`` does not assign (exact)
  109 ``self._cache`` that the ``cls.__new__`` constructor does not assign (exact)
  126 ``DecodeFailure(reason)`` is rebuilt as ``DecodeFailure()``: ``reason`` is not passed to ``super().__init__``
      (exact; copy.copy and pickle raise TypeError)
  161 ``self._base_cache``: ``__init__`` gained it after the saved snapshot, and the migrating ``__setstate__`` gives
      it no default (snapshot form; without a snapshot nothing is reported for this class)
  175 ``Ref.__setstate__`` keeps the key ``__init__`` takes from the module counter, so a restored ref and a new one
      share a key (heuristic)
NOT REPORTED: 47 (getstate drops and setstate rebuilds), 69 (getattr default), 89 (class-level default), 115 (a
new-constructor that sets every attribute), 135 (an exception that passes its argument on), 156-160 (attributes the
snapshot already had, or that __setstate__ defaults).
"""

from __future__ import annotations

import itertools
import threading
from typing import Any

_KEYS = itertools.count()


class Counter:
    """getstate drops the lock and setstate builds a new one: fine."""

    def __init__(self) -> None:
        self._lock = threading.Lock()
        self.counts: dict[str, int] = {}

    def __getstate__(self) -> dict[str, Any]:
        state = self.__dict__.copy()
        del state["_lock"]
        return state

    def __setstate__(self, state: dict[str, Any]) -> None:
        self.__dict__.update(state)
        self._lock = threading.Lock()  # not reported: restored here

    def add(self, key: str) -> None:
        with self._lock:
            self.counts[key] = self.counts.get(key, 0) + 1


class Tally:
    """getstate drops the lock; the default restore never builds it again."""

    def __init__(self) -> None:
        self._lock = threading.Lock()
        self.counts: dict[str, int] = {}

    def __getstate__(self) -> dict[str, Any]:
        return {k: v for k, v in self.__dict__.items() if k != "_lock"}

    def add(self, key: str) -> None:
        with self._lock:  # report: unpickled or copied Tally has no _lock (AttributeError)
            self.counts[key] = self.counts.get(key, 0) + 1

    def peek(self, key: str) -> int:
        lock = getattr(self, "_lock", None)  # not reported: read with a default
        return self.counts.get(key, 0) if lock is None else self.counts[key]


class Index:
    """setstate assigns attributes one by one and forgets the index."""

    _hits: int = 0  # class-level default: a restored Index reads 0, not reported

    def __init__(self, names: list[str]) -> None:
        self.names = names
        self._index = {name: i for i, name in enumerate(names)}

    def __getstate__(self) -> dict[str, Any]:
        return {"names": self.names}

    def __setstate__(self, state: dict[str, Any]) -> None:
        self.names = state["names"]

    def position(self, name: str) -> int:
        self._hits += 1  # not reported: class-level default
        return self._index[name]  # report: __setstate__ leaves _index unset


class Table:
    """An alternate constructor that skips __init__."""

    def __init__(self, name: str, rows: list[str]) -> None:
        self.name = name
        self._cache: dict[str, int] = {}
        self.rows = rows

    @classmethod
    def from_rows(cls, name: str, rows: list[str]) -> Table:
        table = cls.__new__(cls)
        table.name = name
        table.rows = rows
        return table

    def lookup(self, row: str) -> int:
        if row not in self._cache:  # report: from_rows leaves _cache unset
            self._cache[row] = self.rows.index(row)
        return self._cache[row]

    @classmethod
    def copy_of(cls, other: Table) -> Table:
        table = cls.__new__(cls)  # not reported: every attribute __init__ sets is set here
        table.name = other.name
        table._cache = {}
        table.rows = list(other.rows)
        return table


class DecodeFailure(Exception):
    """copy/pickle rebuild an exception as cls(*self.args); args is () here."""

    def __init__(self, reason: str, *, offset: int = 0) -> None:
        super().__init__()
        self.reason = reason  # report at the class: copy.copy / pickle raise TypeError (reason missing)
        self.offset = offset


class ParseFailure(Exception):
    """Passes its argument on: cls(*self.args) works. Not reported."""

    def __init__(self, reason: str) -> None:
        super().__init__(reason)
        self.reason = reason


class Resolver:
    """A resolver that accepts pickles of earlier releases (its __setstate__ migrates them).

    The saved snapshot (`heki snapshot --write` on the previous release) had every attribute below except
    ``_base_cache``.
    """

    def __init__(self, root: str) -> None:
        self.root = root
        self.names: dict[str, str] = {}
        self._seen: set[str] = set()
        self._base_cache: str | None = None  # new since the snapshot

    def __setstate__(self, state: dict[str, Any]) -> None:
        if "field_names" in state:  # a key an earlier release wrote
            state["names"] = state.pop("field_names")
        self.__dict__.update(state)
        self.__dict__.setdefault("_seen", set())  # not reported: defaulted

    def resolve(self, name: str) -> str:
        if name in self._seen:  # not reported
            return self.names[name]  # not reported: in the snapshot
        if self._base_cache is None:  # report (snapshot form): a pickle of the previous release has no _base_cache
            self._base_cache = self.root.rstrip("/")
        self._seen.add(name)
        return f"{self._base_cache}/{name}"


class Ref:
    """__init__ takes a process-wide key; the default restore keeps the key of the pickling process."""

    def __init__(self, path: str) -> None:
        self.path = path
        self.key = next(_KEYS)

    def __setstate__(self, state: dict[str, Any]) -> None:
        self.__dict__.update(state)  # report (heuristic): key is not taken again, unlike __init__


def index_by_key(refs: list[Ref]) -> dict[int, Ref]:
    return {ref.key: ref for ref in refs}
"#;

const SHAPES: &str = r#"import copyreg
import threading


def make_state(obj):
    return {}


def setup(obj):
    obj.ready = True


class Base:
    def __init__(self) -> None:
        self._lock = threading.Lock()

    def __getstate__(self):
        return {}


class Child(Base):
    def use(self) -> None:
        with self._lock:  # MUT121
            pass


class LaterSetter:
    def __init__(self) -> None:
        self._lock = threading.Lock()

    def __getstate__(self):
        return {}

    def reset(self) -> None:
        self._lock = threading.Lock()

    def use(self) -> None:
        with self._lock:
            pass


class Registered:
    def __init__(self) -> None:
        self._lock = threading.Lock()

    def __getstate__(self):
        return {}

    def use(self) -> None:
        with self._lock:
            pass


def rebuild(obj):
    return Registered, ()


copyreg.pickle(Registered, rebuild)


class Reducing:
    def __init__(self) -> None:
        self._lock = threading.Lock()

    def __getstate__(self):
        return {}

    def __reduce__(self):
        return Reducing, ()

    def use(self) -> None:
        with self._lock:
            pass


class Guarded:
    def __init__(self) -> None:
        self._lock = threading.Lock()

    def __getstate__(self):
        return {}

    def use(self) -> None:
        if hasattr(self, "_lock"):
            with self._lock:
                pass

    def other(self) -> None:
        try:
            print(self._lock)
        except AttributeError:
            pass


class Escaping:
    def __init__(self) -> None:
        self.ready = False
        self._cache = {}

    @classmethod
    def build(cls):
        obj = cls.__new__(cls)
        setup(obj)
        return obj

    def lookup(self) -> None:
        print(self._cache)


class External(dict):
    def __init__(self) -> None:
        self._lock = threading.Lock()

    def __getstate__(self):
        return {}

    def use(self) -> None:
        with self._lock:
            pass


class Meta(type):
    pass


class WithMeta(metaclass=Meta):
    def __init__(self) -> None:
        self._lock = threading.Lock()

    def __getstate__(self):
        return {}

    def use(self) -> None:
        with self._lock:
            pass


class Answering:
    def __init__(self) -> None:
        self._lock = threading.Lock()

    def __getstate__(self):
        return {}

    def __getattr__(self, name):
        return None

    def use(self) -> None:
        with self._lock:
            pass


class Defaulted:
    _lock = None

    def __init__(self) -> None:
        self._lock = threading.Lock()

    def __getstate__(self):
        return {}

    def use(self) -> None:
        print(self._lock)


class InitHelper:
    def __init__(self) -> None:
        self._lock = threading.Lock()
        self._setup()

    def __getstate__(self):
        return {}

    def _setup(self) -> None:
        print(self._lock)

    @staticmethod
    def helper(obj) -> None:
        print(obj._lock)


class DeepCopied:
    def __init__(self) -> None:
        self._lock = threading.Lock()

    def __getstate__(self):
        return {}

    def __deepcopy__(self, memo):
        return DeepCopied()

    def use(self) -> None:
        with self._lock:  # MUT121
            pass


class RaisingState:
    def __init__(self) -> None:
        self._lock = threading.Lock()

    def __getstate__(self):
        raise TypeError("not picklable")

    def use(self) -> None:
        with self._lock:
            pass


class CopiedNamespace:
    def __init__(self) -> None:
        self._lock = threading.Lock()

    def __getstate__(self):
        return self.__dict__.copy()

    def use(self) -> None:
        with self._lock:
            pass


class ComputedKey:
    def __init__(self, name: str) -> None:
        self._lock = threading.Lock()
        self.name = name

    def __getstate__(self):
        return {self.name: self.name}

    def use(self) -> None:
        with self._lock:
            pass


class BuiltState:
    def __init__(self) -> None:
        self._lock = threading.Lock()

    def __getstate__(self):
        return make_state(self)

    def use(self) -> None:
        with self._lock:
            pass


class Defaulting:
    def __init__(self) -> None:
        self._lock = threading.Lock()

    def __getstate__(self):
        return {}

    def __setstate__(self, state) -> None:
        state.setdefault("_lock", None)
        self.__dict__.update(state)

    def use(self) -> None:
        print(self._lock)


class Reinit:
    def __init__(self) -> None:
        self._lock = threading.Lock()

    def __getstate__(self):
        return {}

    def __setstate__(self, state) -> None:
        self.__init__()

    def use(self) -> None:
        with self._lock:
            pass


class Updated:
    def __init__(self) -> None:
        self._lock = threading.Lock()
        self.counts = {}

    def __getstate__(self):
        return {"counts": self.counts}

    def __setstate__(self, state) -> None:
        self.__dict__.update(state)

    def use(self) -> None:
        def helper():
            pass

        print(self.counts)
        with self._lock:  # MUT121
            pass


class Unread:
    def __init__(self) -> None:
        self._lock = threading.Lock()

    def __getstate__(self):
        return {}


class AllDefaulted:
    _lock = None

    def __init__(self) -> None:
        self._lock = threading.Lock()

    def __getstate__(self):
        return {}


class NoParams:
    def __init__(self) -> None:
        self._lock = threading.Lock()

    def __getstate__(self):
        return {}

    def bare():
        pass

    def use(self) -> None:
        print(self._lock)  # MUT121


class FilteredBase:
    def __init__(self) -> None:
        self._lock = threading.Lock()
        self.counts = {}

    def __getstate__(self):
        return {k: v for k, v in self.__dict__.items() if k not in ("_lock", "_spare")}


class FilteredChild(FilteredBase):
    def use(self) -> None:
        with self._lock:  # MUT121
            pass


class ItemsListed:
    """The state is a list of the namespace's items, which no default restore takes."""

    def __init__(self) -> None:
        self._lock = threading.Lock()

    def __getstate__(self):
        return [(k, v) for k, v in self.__dict__.items() if k != "_lock"]

    def use(self) -> None:
        with self._lock:
            pass


class ItemsKept:
    """Each item of the namespace is the value under its key: the state holds `_lock`."""

    def __init__(self) -> None:
        self._lock = threading.Lock()

    def __getstate__(self):
        return {k: (k, v) for k, v in self.__dict__.items() if k != "_lock"}

    def use(self) -> None:
        with self._lock:
            pass


class OtherItems:
    """The comprehension filters another object's namespace."""

    def __init__(self, other) -> None:
        self._lock = threading.Lock()
        self.other = other

    def __getstate__(self):
        return {k: v for k, v in self.other.__dict__.items() if k != "_lock"}

    def use(self) -> None:
        with self._lock:
            pass


class AllItems:
    """The comprehension keeps every key of the namespace."""

    def __init__(self) -> None:
        self._lock = threading.Lock()

    def __getstate__(self):
        return {k: v for k, v in self.__dict__.items()}

    def use(self) -> None:
        with self._lock:
            pass


class ZippedState:
    """The loop's iterable is not a method call, so its keys are not the namespace's."""

    def __init__(self) -> None:
        self._lock = threading.Lock()

    def __getstate__(self):
        keys = ["a", "b"]
        values = [1, 2]
        return {k: v for k, v in zip(keys, values)}

    def use(self) -> None:
        with self._lock:
            pass


class PoppedBeforeTheCopy:
    """The loop copies `_lock` back after the pop."""

    def __init__(self) -> None:
        self._lock = threading.Lock()

    def __getstate__(self):
        state = {}
        state.pop("_lock", None)
        for k, v in self.__dict__.items():
            state[k] = v
        return state

    def use(self) -> None:
        with self._lock:
            pass


class PoppedAfterTheCopy:
    def __init__(self) -> None:
        self._lock = threading.Lock()

    def __getstate__(self):
        state = {}
        for k, v in self.__dict__.items():
            state[k] = v
        state.pop("_lock", None)
        return state

    def use(self) -> None:
        with self._lock:  # MUT121
            pass


class DeletedAfterACallInATry:
    """`before_save` raises into the handler before the deletion, which leaves `_lock` in."""

    def __init__(self) -> None:
        self._lock = threading.Lock()

    def before_save(self) -> None:
        raise ValueError

    def __getstate__(self):
        state = self.__dict__.copy()
        try:
            self.before_save()
            del state["_lock"]
        except ValueError:
            pass
        return state

    def use(self) -> None:
        with self._lock:
            pass


class DeletedFirstInATry:
    def __init__(self) -> None:
        self._lock = threading.Lock()

    def __getstate__(self):
        state = self.__dict__.copy()
        try:
            del state["_lock"]
        except KeyError:
            pass
        return state

    def use(self) -> None:
        with self._lock:  # MUT121
            pass


class DefaultedToNone:
    """`setdefault` with no default sets the missing key to `None`."""

    def __init__(self) -> None:
        self._lock = threading.Lock()

    def __getstate__(self):
        return {k: v for k, v in self.__dict__.items() if k != "_lock"}

    def __setstate__(self, state) -> None:
        self.__dict__.update(state)
        self.__dict__.setdefault("_lock")

    def use(self) -> None:
        print(self._lock)


class DefaultedUnderAComputedName:
    def __init__(self) -> None:
        self._lock = threading.Lock()

    def __getstate__(self):
        return {k: v for k, v in self.__dict__.items() if k != "_lock"}

    def __setstate__(self, state) -> None:
        self.__dict__.update(state)
        self.__dict__.setdefault(self.key())

    def key(self) -> str:
        return "other"

    def use(self) -> None:
        print(self._lock)  # MUT121


class LockedBase:
    def __init__(self) -> None:
        self._lock = threading.Lock()


class ReinitByBase(LockedBase):
    """`__setstate__` runs the base class's `__init__` through the class: not reported."""

    def __init__(self, name: str) -> None:
        LockedBase.__init__(self)
        self.name = name

    def __getstate__(self):
        return {"name": self.name}

    def __setstate__(self, state) -> None:
        LockedBase.__init__(self)
        self.name = state["name"]

    def use(self) -> None:
        with self._lock:
            pass


class UpdatedAndSet:
    """The restore puts the whole state back, and another store may give any name: not reported."""

    def __init__(self) -> None:
        self._lock = threading.Lock()

    def __getstate__(self):
        return self.__dict__.copy()

    def __setstate__(self, state) -> None:
        self.__dict__.update(state)
        setattr(self, state["name"], 1)

    def use(self) -> None:
        with self._lock:
            pass


class Snapshot:
    """A copy an instance method makes through the class's own `__new__`: reported."""

    def __init__(self) -> None:
        self.items: list[str] = []

    def copy(self) -> "Snapshot":
        new = Snapshot.__new__(Snapshot)
        return new

    def size(self) -> int:
        return len(self.items)  # MUT121


class Mirror:
    """A copy made through `self.__class__.__new__(self.__class__)`: reported."""

    def __init__(self) -> None:
        self.items: list[str] = []

    def copy(self) -> "Mirror":
        new = self.__class__.__new__(self.__class__)
        return new

    def size(self) -> int:
        return len(self.items)  # MUT121


class Blank:
    """An instance a function of the module makes through `object.__new__`: reported."""

    def __init__(self) -> None:
        self.items: list[str] = []

    def size(self) -> int:
        return len(self.items)  # MUT121


def blank() -> Blank:
    return object.__new__(Blank)


def clone_of(other):
    """The class of an object of no known class makes no copy heki can attribute."""
    return other.__class__.__new__(other.__class__)


def bare(kind):
    return object.__new__(kind)


class Duplicate:
    """A copy through the class's own `__new__` that sets every attribute: not reported."""

    def __init__(self) -> None:
        self.items: list[str] = []

    def copy(self) -> "Duplicate":
        new = Duplicate.__new__(Duplicate)
        new.items = list(self.items)
        return new

    def size(self) -> int:
        return len(self.items)
"#;

/// A serializer and a lazy module in another module of the project: both store under a name heki
/// cannot read through an object of no class heki knows.
const COMPUTED_NAME_STORES: &str = r#"import importlib
import sys


def load_into(obj, data: dict) -> None:
    for key, value in data.items():
        setattr(obj, key, value)


def __getattr__(name: str):
    value = importlib.import_module(f"pkg.{name}")
    setattr(sys.modules[__name__], name, value)
    return value
"#;

/// A store of `_index` by name through a parameter of no class heki knows, in another module.
const BY_NAME_STORE: &str = r#"def reset(thing) -> None:
    thing._index = {}
"#;

fn mut121(p: &Project) -> Vec<Value> {
    let (code, stdout, stderr) = p.check(&["--output-format", "json"]);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    let all: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    all.into_iter()
        .filter(|d| d["rule_code"] == "MUT121")
        .collect()
}

fn project(name: &str) -> Project {
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        "[project]\nname = \"pkg\"\nrequires-python = \">=3.11\"\n\n[tool.heki.lint]\nselect = [\"MUT121\"]\n",
    )
    .write("pkg/__init__.py", "")
    .write("pkg/restore.py", TOY)
    .write("pkg/shapes.py", SHAPES);
    p
}

/// The lines of `SHAPES` that end with `# MUT121`.
fn marked() -> Vec<u64> {
    (SHAPES.lines().zip(1u64..))
        .filter(|(l, _)| l.ends_with("# MUT121"))
        .map(|(_, n)| n)
        .collect()
}

fn lines(found: &[Value], file: &str) -> Vec<u64> {
    let mut out: Vec<u64> = (found.iter())
        .filter(|d| d["path"].as_str().unwrap().ends_with(file))
        .map(|d| d["line"].as_u64().unwrap())
        .collect();
    out.sort_unstable();
    out
}

#[test]
fn restored_and_alternately_built_instances_lacking_an_attribute_are_reported() {
    let p = project("mut121_toy");
    let found = mut121(&p);
    assert_eq!(lines(&found, "restore.py"), [65, 90, 109], "{found:#?}");
    let marked = marked();
    assert_eq!(lines(&found, "shapes.py"), marked, "{found:#?}");
    let message = |line: u64, file: &str| {
        (found.iter())
            .find(|d| d["line"] == line && d["path"].as_str().unwrap().ends_with(file))
            .map(|d| d["message"].as_str().unwrap().to_owned())
            .unwrap()
    };
    assert_eq!(
        message(65, "restore.py"),
        "a copied or unpickled `Tally` has no `_lock`: `Tally.__getstate__` leaves it out of the \
         state, and the default restore only updates `__dict__`, and nothing sets it later. `add` \
         reads it, which raises AttributeError on such an instance"
    );
    assert_eq!(
        message(90, "restore.py"),
        "a copied or unpickled `Index` has no `_index`: `Index.__setstate__` does not set it, and \
         nothing sets it later. `position` reads it, which raises AttributeError on such an \
         instance"
    );
    assert_eq!(
        message(109, "restore.py"),
        "a `Table` made by `Table.from_rows` has no `_cache`: `Table.from_rows` makes it with \
         `__new__` at line 103 and does not set it, and nothing sets it later. `lookup` reads it, \
         which raises AttributeError on such an instance"
    );
    let deep = marked[1];
    assert!(message(deep, "shapes.py").starts_with("an unpickled `DeepCopied`"));
    assert!(
        message(marked[0], "shapes.py").contains("`Base.__getstate__` leaves it out of the state")
    );
    assert!(
        found.iter().all(|d| d["certainty"] == "heuristic"),
        "{found:#?}"
    );
}

/// A store under a name heki cannot read through an object of no class heki knows names no
/// attribute and no class, so it holds no report back (the rule is heuristic): every report of
/// the toy and the shapes stays.
#[test]
fn computed_name_stores_through_untyped_receivers_hold_no_report_back() {
    let p = project("mut121_computed_name_stores");
    p.write("pkg/serial.py", COMPUTED_NAME_STORES);
    let found = mut121(&p);
    assert_eq!(lines(&found, "restore.py"), [65, 90, 109], "{found:#?}");
    assert_eq!(lines(&found, "shapes.py"), marked(), "{found:#?}");
}

/// A store of the attribute by name through an object of no class heki knows may reach the
/// instance, so it holds the report back: `Index` (line 90) is not reported, the others are.
#[test]
fn a_by_name_store_through_an_untyped_receiver_holds_the_report_back() {
    let p = project("mut121_by_name_store");
    p.write("pkg/reset.py", BY_NAME_STORE);
    let found = mut121(&p);
    assert_eq!(lines(&found, "restore.py"), [65, 109], "{found:#?}");
    assert_eq!(lines(&found, "shapes.py"), marked(), "{found:#?}");
}

#[test]
fn the_rule_is_opt_in() {
    let p = project("mut121_opt_in");
    p.write("pyproject.toml", "[project]\nname = \"pkg\"\n");
    assert!(mut121(&p).is_empty());
    p.write(
        "pyproject.toml",
        "[project]\nname = \"pkg\"\n\n[tool.heki.lint]\nselect = [\"MUT\"]\n",
    );
    assert!(!mut121(&p).is_empty());
}
