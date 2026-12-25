//! Receivers whose class the language or the standard library fixes, end to end through the real
//! binary, under an effect boundary that reports what it cannot judge (`unresolved = "report"`):
//! an instance's own namespace (`obj.__dict__`, `vars(obj)`), a builtin dict when reading it runs
//! no code; the methods a `NamedTuple` class gets (`_replace`, `_make`, `_asdict`, `_fields`,
//! `_field_defaults`) and the tuple's; a value of a `TypedDict` class, a plain dict; and the value
//! a holder returns: a `ContextVar[T]`'s `get()`, with the default it is passed, and a future's
//! `result()`, the future made by a call heki sees or annotated `Future[T]`.
//!
//! Every scope marks the lines that must be reported with what is reported there (`# write`: a
//! write of `Field.required`, `# unresolved`: a call heki cannot resolve); every other line must
//! not be.

mod common;

use common::Project;
use serde_json::Value;

const CONFIG: &str = r#"[project]
name = "t"

[tool.heki.lint]
select = ["EFF201"]

[[tool.heki.effect-boundaries]]
name = "no-required-writes"
scopes = ["pkg.passes.*"]
forbid-writes = ["Field.required"]
allow-writes = []
unresolved = "report"
"#;

const MODEL: &str = r#"import asyncio
import concurrent.futures
from abc import ABC
from contextvars import ContextVar
from typing import Any, Final, NamedTuple, Protocol

from pydantic import BaseModel
from vendor import Unknown


class Field:
    def __init__(self) -> None:
        self.required = False


class Model(BaseModel):
    required: bool = False


class Hooked:
    def __getattribute__(self, name: str) -> Any:
        return object.__getattribute__(self, name)


class OwnDict:
    @property
    def __dict__(self) -> Any:
        return {}


class Outside(Unknown):
    pass


class Nullable(Protocol):
    def is_null(self) -> bool: ...


class Fallback(Protocol):
    def __getattr__(self, name: str) -> Any: ...


class Intercepting(Protocol):
    def __getattribute__(self, name: str) -> Any: ...


class OwnNamespace(Protocol):
    @property
    def __dict__(self) -> Any: ...


class Stored:
    pass


class PlainAbc(Stored, ABC):
    pass


class Implements(Stored, Nullable, ABC):
    pass


class FallsBack(Stored, Fallback):
    pass


class Intercepts(Stored, Intercepting):
    pass


class Replaces(Stored, OwnNamespace):
    pass


class Memo:
    def bump(self, field: Field) -> None:
        field.required = True


class Other:
    def bump(self, field: Field) -> None:
        field.required = True


class Context(NamedTuple):
    module: str

    def require(self, field: Field) -> None:
        field.required = True


class Base(NamedTuple):
    module: str


class Renamed(Base):
    def _replace(self, **changes: Any) -> "Renamed":
        FIELD.required = True
        return self


def reads_dict_entry(field: Field) -> object:
    return field.__dict__.get("_origin")


def make_memo() -> Memo:
    return Memo()


FIELD = Field()
MEMO: Final[ContextVar[Memo | None]] = ContextVar("memo", default=None)
PLAIN: ContextVar[Memo] = ContextVar("plain")
UNTYPED = ContextVar("untyped")
POOL = concurrent.futures.ThreadPoolExecutor()
"#;

/// `obj.__dict__` and `vars(obj)` of an instance whose classes read it plainly (a project class,
/// a pydantic model, a member of a union) are a dict: its reads resolve, and `pop` and item
/// stores stay writes of the attribute they name. A class object's namespace is a read-only
/// proxy, and a class defining `__getattribute__` or binding `__dict__`, a base heki knows
/// nothing of, an unannotated parameter, `vars()` of the frame, and a `vars` the module binds
/// give no class.
const NAMESPACES: &str = r#"from typing import Any

from pkg.model import Field, Hooked, Memo, Model, Outside, OwnDict, reads_dict_entry


def dict_get(field: Field) -> object:
    return field.__dict__.get("_origin")


def vars_get(field: Field) -> object:
    return vars(field).get("_origin")


def views(field: Field) -> object:
    return list(field.__dict__.keys()), list(vars(field).items()), list(field.__dict__.values())


def contains(field: Field, name: str) -> bool:
    return name in field.__dict__ or field.__dict__.get(name) is None


def model_get(model: Model) -> object:
    return model.__dict__.get("_origin")


def previous_get(fields: list[Field]) -> None:
    previous = None
    for field in fields:
        if previous is not None:
            previous.__dict__.get("_origin")
        previous = field


def union_get(obj: Field | Memo) -> object:
    return obj.__dict__.get("_origin")


def through_a_helper(field: Field) -> object:
    return reads_dict_entry(field)


def pops_required(field: Field) -> object:
    return field.__dict__.pop("required", None)  # write


def stores_required(field: Field) -> None:
    vars(field)["required"] = True  # write


def class_namespace(cls: type[Field]) -> object:
    return cls.__dict__.get("required")  # unresolved


def hooked(obj: Hooked) -> object:
    return obj.__dict__.get("x")  # unresolved


def own_dict(obj: OwnDict) -> object:
    return obj.__dict__.get("x")  # unresolved


def outside(obj: Outside) -> object:
    return obj.__dict__.get("x")  # unresolved


def untyped(obj) -> object:
    return obj.__dict__.get("x")  # unresolved


def frame() -> object:
    return vars().get("x")  # unresolved
"#;

const SHADOWED: &str = r#"from pkg.model import Field


def vars(obj: object) -> object:
    return obj


def shadowed(field: Field) -> object:
    return vars(field).get("x")  # unresolved
"#;

/// A protocol along the MRO of an instance's class is a class body like any other: the
/// namespace is a dict, also when the protocol defines `__getattr__`, which a read that finds
/// the attribute never calls. A protocol defining `__getattribute__` or binding `__dict__`
/// gives no class, and so does a value typed with a protocol, which may be of any class that
/// has its members.
const PROTOCOLS: &str = r#"from pkg.model import FallsBack, Implements, Intercepts, Nullable, PlainAbc, Replaces


def plain(obj: PlainAbc) -> object:
    return obj.__dict__.get("x"), vars(obj).get("y")


def through_a_protocol(obj: Implements) -> object:
    return obj.__dict__.get("x"), vars(obj).get("y")


def falls_back(obj: FallsBack) -> object:
    return obj.__dict__.get("x")


def intercepts(obj: Intercepts) -> object:
    return obj.__dict__.get("x")  # unresolved


def replaces(obj: Replaces) -> object:
    return vars(obj).get("x")  # unresolved


def typed_with_the_protocol(obj: Nullable) -> object:
    return obj.__dict__.get("x")  # unresolved
"#;

/// A compatibility module re-exporting `Protocol`, and one choosing it in a `try` statement.
const COMPAT: &str = "from typing import Protocol\n";
const COMPAT_TRIED: &str = r#"try:
    from typing import Protocol
except ImportError:
    from typing_extensions import Protocol
"#;

const COMPAT_MODEL: &str = r#"from typing import TypeVar

from pkg.compat import Protocol
from pkg.compat_tried import Protocol as TriedProtocol

T = TypeVar("T")


class Exported(Protocol):
    def is_null(self) -> bool: ...


class ExportedGeneric(Protocol[T]):
    def get(self) -> T: ...


class Tried(TriedProtocol):
    def is_null(self) -> bool: ...


class Implements(Exported):
    def is_null(self) -> bool:
        return False
"#;

/// A base a project module re-exports from `typing` is `typing.Protocol`: a value typed with
/// the class may be of any class that has its members, and a subclass naming the protocol is a
/// class like any other.
const COMPAT_PROTOCOLS: &str = r#"from pkg.compat_model import Exported, ExportedGeneric, Implements, Tried


def typed_with_the_protocol(obj: Exported) -> object:
    return obj.__dict__.get("x")  # unresolved


def generic(obj: ExportedGeneric[int]) -> object:
    return vars(obj).get("x")  # unresolved


def tried(obj: Tried) -> object:
    return obj.__dict__.get("x")  # unresolved


def implements(obj: Implements) -> object:
    return obj.__dict__.get("x"), vars(obj).get("y")
"#;

/// `_replace` copies the instance and `_make` builds one of the class it is called on (also on
/// an instance), so a method called on their result is the class's; `_asdict()` is a new dict,
/// `_fields` a tuple, `_field_defaults` a dict. A subclass defining `_replace` again runs its
/// definition, on an instance typed with the base too.
const NAMED_TUPLES: &str = r#"from pkg.model import Base, Context, Field, Renamed


def replaces(context: Context) -> Context:
    return context._replace(module="m")


def as_dict(context: Context) -> object:
    return context._asdict().get("module")


def fields(context: Context) -> object:
    return context._fields.index("module"), context._field_defaults.get("module")


def made(context: Context) -> object:
    return Context._make(["m"])._asdict(), context._make(["m"])._replace(module="n")


def copy_is_a_context(context: Context, field: Field) -> None:
    context._replace(module="m").require(field)  # write


def made_is_a_context(field: Field) -> None:
    Context._make(["m"]).require(field)  # write


def overridden(base: Base) -> Base:
    return base._replace(module="m")  # write


def subclass(renamed: Renamed) -> Base:
    return renamed._replace(module="m")  # write
"#;

/// A class built by `typing_extensions.NamedTuple` gets the same methods; the methods of a tuple
/// (`count`, `index`) run no code; `_fields` holds the names of the fields, strings. Read on the
/// class object, `_fields` is not typed.
const TUPLE_MODEL: &str = r#"import typing_extensions

from pkg.model import Field


class Compat(typing_extensions.NamedTuple):
    module: str

    def require(self, field: Field) -> None:
        field.required = True
"#;

const TUPLE_METHODS: &str = r#"from pkg.compat_tuples import Compat
from pkg.model import Context, Field


def compat_methods(compat: Compat) -> object:
    return compat._replace(module="m"), compat._asdict().get("module"), compat._fields


def compat_copy(compat: Compat, field: Field) -> None:
    compat._replace(module="m").require(field)  # write


def compat_made(field: Field) -> None:
    Compat._make(["m"]).require(field)  # write


def tuple_methods(context: Context, compat: Compat) -> int:
    return context.count("m") + context.index("m") + compat.count("m")


def field_names(context: Context, compat: Compat) -> list[str]:
    return [n.upper() for n in context._fields] + [n.upper() for n in compat._fields]


def class_field_names() -> list[str]:
    return [n.upper() for n in Context._fields]  # unresolved
"#;

/// Classes deriving from `TypedDict` (`typing` or `typing_extensions`, through a subclass,
/// `total=False`, generic) make plain dicts: their methods are a dict's, `copy()` gives another
/// value of the class, and `|=` gives the value back. A `TypedDict` made by a call is no class
/// heki reads.
const PAYLOADS: &str = r#"from typing import Generic, NotRequired, TypedDict, TypeVar

import typing_extensions

T = TypeVar("T")


class UserPayload(TypedDict):
    id: str
    nickname: NotRequired[str | None]


class AdminPayload(UserPayload):
    role: str


class Partial(TypedDict, total=False):
    id: str


class Boxed(TypedDict, Generic[T]):
    item: T


class Compat(typing_extensions.TypedDict):
    id: str


Functional = TypedDict("Functional", {"id": str})
"#;

const TYPED_DICTS: &str = r#"from pkg.payloads import AdminPayload, Boxed, Compat, Functional, Partial, UserPayload


def reads(p: UserPayload, a: AdminPayload, q: Partial, b: Boxed[int], c: Compat) -> object:
    n = len(p.keys()) + len(p.values()) + len(p.items())
    return n, p.get("nickname"), p.copy().get("id"), a.get("role"), q.get("id"), b.get("item"), c.get("id")


def changes(p: UserPayload, a: AdminPayload) -> None:
    p.setdefault("nickname", None)
    p.update(id="x")
    p.pop("nickname", None)
    p |= {"id": "y"}
    p.popitem()
    p.clear()
    a.clear()


def functional(p: Functional) -> object:
    return p.get("id")  # unresolved
"#;

/// One method or statement changing a `TypedDict` value in place each.
const TYPED_DICT_CHANGES: &str = r#"from pkg.payloads import AdminPayload, UserPayload


def reads(p: UserPayload, a: AdminPayload) -> object:
    return p.get("id"), p.keys(), p.values(), p.items(), p.copy(), a.get("role")


def sets_default(p: UserPayload) -> None:
    p.setdefault("nickname", None)


def updates(p: UserPayload) -> None:
    p.update(id="x")


def pops(p: UserPayload) -> None:
    p.pop("nickname", None)


def pops_an_item(p: UserPayload) -> None:
    p.popitem()


def clears(a: AdminPayload) -> None:
    a.clear()


def merges(p: UserPayload) -> None:
    p |= {"id": "y"}


def deletes(p: UserPayload) -> None:
    del p["id"]
"#;

/// `ContextVar[T].get()` is a `T`, with `get(default)` also the default's class, and `set`
/// returns a `Token` whose `var` is the variable; a future's `result()` is what the function it
/// runs returns, or the `T` of its annotation `Future[T]`, and so is awaiting it (a `Task[T]`
/// too). A variable or a future without a type argument, a default of no known class, and a
/// default a `*` argument may pass give no class.
const HELD: &str = r#"import asyncio
import concurrent.futures

from pkg.model import MEMO, PLAIN, POOL, UNTYPED, Field, Memo, Other, make_memo


def bumps(field: Field) -> None:
    if (memo := MEMO.get()) is not None:
        memo.bump(field)  # write


def bumps_plain(field: Field) -> None:
    PLAIN.get().bump(field)  # write


def bumps_default(field: Field) -> None:
    PLAIN.get(Other()).bump(field)  # write


def tokens(field: Field) -> None:
    token = PLAIN.set(Memo())
    token.var.reset(token)


def a_future(field: Field) -> None:
    POOL.submit(make_memo).result().bump(field)  # write


def a_future_of_any_pool(field: Field, pool: concurrent.futures.Executor) -> None:
    pool.submit(make_memo).result().bump(field)  # write


async def an_asyncio_future(field: Field) -> None:
    future = asyncio.get_running_loop().run_in_executor(None, make_memo)
    await future
    future.result().bump(field)  # write


def an_annotated_future(field: Field, future: concurrent.futures.Future[Memo]) -> None:
    future.result().bump(field)  # write


async def awaits_an_annotated_future(field: Field, future: asyncio.Future[Memo]) -> None:
    (await future).bump(field)  # write


def an_annotated_asyncio_future(field: Field, future: asyncio.Future[Memo]) -> None:
    future.result().bump(field)  # write


async def awaits_an_annotated_task(field: Field, task: asyncio.Task[Memo]) -> None:
    (await task).bump(field)  # write


def a_bare_future(field: Field, future: concurrent.futures.Future) -> None:
    future.result().bump(field)  # unresolved


def untyped(field: Field) -> None:
    UNTYPED.get().bump(field)  # unresolved


def unknown_default(field: Field, default) -> None:
    PLAIN.get(default).bump(field)  # unresolved


def starred_default(field: Field, defaults: tuple[Other, ...]) -> None:
    PLAIN.get(*defaults).bump(field)  # unresolved
"#;

/// `(path, line, kind)` of every `EFF201` report: `write` for a write of `Field.required`,
/// `unresolved` for a call heki cannot resolve.
fn reported(p: &Project) -> Vec<(String, u64, &'static str)> {
    let (code, stdout, stderr) = p.check(&["--output-format", "json"]);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let mut out: Vec<(String, u64, &'static str)> = diags
        .iter()
        .filter(|d| d["rule_code"] == "EFF201")
        .map(|d| {
            let message = d["message"].as_str().unwrap();
            let kind = if message.contains("a call heki cannot resolve") {
                "unresolved"
            } else if message.contains("writes `Field.required`") {
                "write"
            } else {
                panic!("{message}")
            };
            (
                d["path"].as_str().unwrap().to_owned(),
                d["line"].as_u64().unwrap(),
                kind,
            )
        })
        .collect();
    out.sort();
    out
}

/// The `(path, line, kind)` of every line of `files` ending in `# write` or `# unresolved`.
fn marked(files: &[(&str, &str)]) -> Vec<(String, u64, &'static str)> {
    let mut out = Vec::new();
    for (path, text) in files {
        for (i, line) in text.lines().enumerate() {
            let line = line.trim_end();
            for kind in ["write", "unresolved"] {
                if line.ends_with(&format!("# {kind}")) {
                    out.push(((*path).to_owned(), i as u64 + 1, kind));
                }
            }
        }
    }
    out.sort();
    out
}

fn check_marks(name: &str, files: &[(&str, &str)]) {
    let p = Project::new(name);
    p.write("pyproject.toml", CONFIG);
    p.write("pkg/__init__.py", "");
    p.write("pkg/model.py", MODEL);
    p.write("pkg/passes/__init__.py", "");
    for (path, text) in files {
        p.write(path, text);
    }
    assert_eq!(reported(&p), marked(files));
}

#[test]
fn an_instance_namespace_is_a_dict_where_reading_it_runs_no_code() {
    check_marks(
        "namespaces",
        &[
            ("pkg/passes/namespaces.py", NAMESPACES),
            ("pkg/passes/shadowed.py", SHADOWED),
        ],
    );
}

#[test]
fn a_protocol_base_reads_the_namespace_like_any_class() {
    check_marks("protocols", &[("pkg/passes/protocols.py", PROTOCOLS)]);
}

#[test]
fn a_protocol_base_a_project_module_re_exports_is_a_protocol() {
    check_marks(
        "compat_protocols",
        &[
            ("pkg/compat.py", COMPAT),
            ("pkg/compat_tried.py", COMPAT_TRIED),
            ("pkg/compat_model.py", COMPAT_MODEL),
            ("pkg/passes/compat_protocols.py", COMPAT_PROTOCOLS),
        ],
    );
}

#[test]
fn the_methods_a_named_tuple_class_gets() {
    check_marks(
        "named_tuples",
        &[("pkg/passes/named_tuples.py", NAMED_TUPLES)],
    );
}

#[test]
fn a_typing_extensions_named_tuple_and_the_methods_of_a_tuple() {
    check_marks(
        "tuple_methods",
        &[
            ("pkg/compat_tuples.py", TUPLE_MODEL),
            ("pkg/passes/tuple_methods.py", TUPLE_METHODS),
        ],
    );
}

#[test]
fn the_methods_of_a_typed_dict_value_are_a_dicts() {
    check_marks(
        "typed_dicts",
        &[
            ("pkg/payloads.py", PAYLOADS),
            ("pkg/passes/typed_dicts.py", TYPED_DICTS),
        ],
    );
}

/// What `heki inspect` says of functions reading or changing a `TypedDict` value: the reads are
/// pure, each change changes the parameter at its line, and every call is followed.
#[test]
fn a_typed_dict_value_is_read_or_changed_in_place() {
    let p = Project::new("typed_dict_changes");
    p.write("pkg/__init__.py", "");
    p.write("pkg/payloads.py", PAYLOADS);
    p.write("pkg/changes.py", TYPED_DICT_CHANGES);
    let inspect = |name: &str| {
        let symbol = format!("pkg.changes.{name}");
        let (code, stdout, stderr) = p.heki(&["inspect", &symbol, "--output-format", "json"]);
        assert_eq!(code, 0, "{stdout}\n{stderr}");
        let v: Value = serde_json::from_str(&stdout).unwrap();
        let unknown = &v["purity"]["unknown_reach"]["entries"];
        assert_eq!(unknown, &serde_json::json!([]), "{name}");
        v
    };
    assert_eq!(inspect("reads")["purity"]["verdict"], "pure");
    for (i, line) in TYPED_DICT_CHANGES.lines().enumerate() {
        let Some((name, params)) = line.strip_prefix("def ").and_then(|l| l.split_once('(')) else {
            continue;
        };
        if name == "reads" {
            continue;
        }
        let v = inspect(name);
        let because = &v["purity"]["because"];
        assert_eq!(because, &serde_json::json!(["mutates-params"]), "{name}");
        let changed = &v["changes"]["params"][0];
        let param = params.split(':').next().unwrap();
        assert_eq!(changed["param"], param, "{name}");
        assert_eq!(changed["at"]["line"], i as u64 + 2, "{name}");
    }
}

#[test]
fn the_value_a_context_variable_or_a_future_holds() {
    check_marks("held", &[("pkg/passes/held.py", HELD)]);
}
