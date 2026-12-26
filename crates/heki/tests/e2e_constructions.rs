//! What building an instance of a project class runs, and which calls build one, end to end
//! through the real binary: an effect boundary follows the `__new__`, `__init__`, `__post_init__`
//! and validators each way of building runs, and call owners count each of them. The expectations
//! of what runs were checked with pydantic 2.14.4 and CPython 3.15.

mod common;

use common::Project;
use serde_json::Value;

/// The contracts `config` report, on `core.py`, which uses the classes of `models.py`, the lines
/// whose comment names the rule alone, and nothing else, all heuristic.
fn check(name: &str, config: &str, (models, core): (&str, &str)) {
    let p = Project::new(&format!("constructions_{name}"));
    p.write("models.py", models)
        .write("core.py", core)
        .write("heki.toml", config);
    let (_, stdout, stderr) = p.check(&["--output-format", "json"]);
    let found: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let mut at: Vec<(u64, String)> = (found.iter())
        .map(|d| {
            assert_eq!(d["path"], "core.py", "{stdout}");
            assert_eq!(d["certainty"], "heuristic", "{stdout}");
            let code = d["rule_code"].as_str().unwrap().to_owned();
            (d["line"].as_u64().unwrap(), code)
        })
        .collect();
    at.sort();
    let marked: Vec<(u64, String)> = (core.lines().zip(1..))
        .filter_map(|(line, at)| Some((line.split_once("  # ")?.1, at)))
        .flat_map(|(codes, at)| codes.split(' ').map(move |code| (at, code.to_owned())))
        .collect();
    assert_eq!(at, marked, "{stdout}{stderr}");
}

/// An effect boundary around `core.py` that forbids `requests.get`, which the marked code runs.
const NET: &str = r#"[lint]
select = ["EFF201"]

[[effect-boundaries]]
name = "net"
scopes = ["core"]
forbid-calls = ["requests.get"]
"#;

/// Validating a dict or a text, and a method of pydantic 1 that calls the class, run the
/// `__init__` of the model's own, as `User(...)` does, and the validators only where it calls
/// pydantic's. An object whose attributes are read, `model_construct` and a copy run no
/// `__init__`, and each way runs `__new__`.
#[test]
fn a_method_of_the_library_runs_the_init_of_the_model() {
    let models = r#"from typing import TypedDict

import requests
from pydantic import BaseModel, field_validator
from pydantic.v1 import BaseModel as OldModel


class Row:
    email: str = ""


class RowDict(TypedDict):
    email: str


class User(BaseModel):
    email: str = ""

    def __init__(self, **data):
        requests.get("https://example.com/", timeout=5)
        super().__init__(**data)


class Alone(BaseModel):
    email: str = ""

    def __init__(self, **data):
        pass

    @field_validator("email")
    @classmethod
    def check(cls, value):
        requests.get("https://example.com/", timeout=5)
        return value


class Base(BaseModel):
    email: str = ""


class Below(Base):
    def __init__(self, **data):
        requests.get("https://example.com/", timeout=5)
        super().__init__(**data)


class Validating(User):
    @classmethod
    def model_validate(cls, obj):
        return None


class OldUser(OldModel):
    email: str = ""

    def __init__(self, **data):
        requests.get("https://example.com/", timeout=5)
        super().__init__(**data)


class New(BaseModel):
    email: str = ""

    def __new__(cls, **data):
        requests.get("https://example.com/", timeout=5)
        return super().__new__(cls)
"#;
    let core = r#"import copy
from concurrent.futures import ThreadPoolExecutor

from pydantic import BaseModel

from models import Alone, Base, New, OldUser, Row, RowDict, User, Validating


def called(row):
    return User(email=row)  # EFF201


def validated(row):
    return User.model_validate({"email": row})  # EFF201


def from_json(text):
    return User.model_validate_json(text)  # EFF201


def from_strings(row):
    return User.model_validate_strings({"email": row})  # EFF201


def of_a_typed_dict(row: RowDict):
    return User.model_validate(row)  # EFF201


def of_anything(row):
    return User.model_validate(row)  # EFF201


def of_an_object(row: Row):
    return User.model_validate(row)


def of_a_model(row: BaseModel):
    return User.model_validate(row)


def deprecated(text):
    return User.parse_obj({}), text  # EFF201


def deprecated_text(text):
    return User.parse_raw(text)  # EFF201


def deprecated_file(path):
    return User.parse_file(path)  # EFF201


def from_orm(row):
    return User.from_orm(row)


def constructed(row):
    return User.model_construct(email=row), User.construct(email=row)


def copied(user: User):
    return user.model_copy(), user.copy(), copy.copy(user)


def on_a_pool(pool: ThreadPoolExecutor, text):
    return pool.submit(User.model_validate_json, text)  # EFF201


def on_an_instance(user: User, text):
    return user.model_validate_json(text)  # EFF201


def of_the_base(text):
    return Base.model_validate_json(text)


def of_any_class(kind: type[Base], text):
    return kind.model_validate_json(text)  # EFF201


def by_a_helper(kind: type[Base], rows):
    return list(map(kind, rows)), list(map(Base, rows))  # EFF201


def alone(text):
    return Alone.model_validate_json(text)


def alone_of_an_object(row: Row):
    return Alone.model_validate(row)  # EFF201


def through_a_method_of_the_project(text):
    return Validating.parse_raw(text)


def old(text):
    return OldUser.parse_raw(text)  # EFF201


def old_of_an_object(row):
    return OldUser.from_orm(row)


def new(text):
    return New.model_validate_json(text)  # EFF201


def new_constructed():
    return New.model_construct()  # EFF201


def new_copied(new: New):
    return copy.copy(new)  # EFF201


def new_of_an_object(row):
    return New.from_orm(row)  # EFF201
"#;
    check("init_of_a_model", NET, (models, core));
}

/// The `__init__` that `@dataclass` generates calls `__post_init__`: the one a class inherits, and
/// that of a base for a subclass with no decorator or with `init=False`. A class with an
/// `__init__` of its own runs none unless that calls it or the generated one, and neither does a
/// class generated before a subclass added the method, a class that is no dataclass, or a copy.
#[test]
fn building_a_dataclass_runs_its_post_init() {
    let models = r#"from dataclasses import InitVar, dataclass

import requests
from pydantic.dataclasses import dataclass as checked

from registry import register


@dataclass
class Point:
    x: int = 0
    y: InitVar[int] = 0

    def __post_init__(self, y) -> None:
        requests.get("https://example.com/", timeout=5)


@dataclass
class Decorated(Point):
    z: int = 0


class Inherits(Point):
    pass


@dataclass(init=False)
class NoInit(Point):
    pass


@dataclass
class Own(Point):
    def __init__(self, x):
        self.x = x


class HandsOn(Point):
    def __init__(self, x):
        super().__init__(x)


@dataclass
class Overrides(Point):
    def __post_init__(self, y) -> None:
        self.x = y


@checked
class Checked:
    x: int = 0

    def __post_init__(self) -> None:
        requests.get("https://example.com/", timeout=5)


@register
@dataclass
class Registered:
    x: int = 0

    def __post_init__(self) -> None:
        requests.get("https://example.com/", timeout=5)


@dataclass
class Bare:
    x: int = 0


class Late(Bare):
    def __post_init__(self) -> None:
        requests.get("https://example.com/", timeout=5)


class Plain:
    def __post_init__(self) -> None:
        requests.get("https://example.com/", timeout=5)
"#;
    let core = r#"import asyncio
import copy
import dataclasses
from concurrent.futures import ThreadPoolExecutor

import models
from models import Point


def point():
    return Point(1)  # EFF201


def decorated():
    return models.Decorated(1)  # EFF201


def inherits():
    return models.Inherits(1)  # EFF201


def no_init():
    return models.NoInit(1)  # EFF201


def own():
    return models.Own(1)


def hands_on():
    return models.HandsOn(1)  # EFF201


def overrides():
    return models.Overrides(1)


def checked():
    return models.Checked()  # EFF201


def registered():
    return models.Registered()  # EFF201


def bare():
    return models.Bare(), models.Late()


def plain():
    return models.Plain()


def replaced(point: Point):
    return dataclasses.replace(point, x=2)  # EFF201


def copied(point: Point):
    return copy.copy(point)


def on_a_pool(pool: ThreadPoolExecutor):
    return pool.submit(Point, 1)  # EFF201


def of_each(pool: ThreadPoolExecutor, rows):
    return list(pool.map(Point, rows))  # EFF201


async def on_a_thread():
    return await asyncio.to_thread(Point, 1)  # EFF201


async def never_run():
    asyncio.to_thread(Point, 1)
"#;
    check("post_init", NET, (models, core));
}

/// What `__post_init__` changes of `self` is the new object's, and what it changes of a value of the
/// module is not.
#[test]
fn a_post_init_changes_the_new_object() {
    let models = r#"from dataclasses import dataclass, field

BUILT = []


@dataclass
class Fills:
    rows: list = field(default_factory=list)
    x: int = 0

    def __post_init__(self) -> None:
        self.rows.append(self.x)
        self.x = 1


@dataclass
class Keeps:
    x: int = 0

    def __post_init__(self) -> None:
        BUILT.append(self.x)
"#;
    let core = r#"from models import Fills, Keeps


def fills():
    return Fills(x=1)


def keeps():
    return Keeps(1)  # EFF201
"#;
    let state = NET.replace(
        "forbid-calls = [\"requests.get\"]",
        "forbid = [\"global-state\"]",
    );
    check("post_init_of_self", &state, (models, core));
}

/// `heki inspect` gives the function that builds the object the effects of its `__post_init__`.
#[test]
fn inspect_shows_what_a_post_init_does() {
    let p = Project::new("constructions_inspect");
    p.write(
        "app.py",
        "from dataclasses import dataclass\n\n\n@dataclass\nclass Point:\n    x: int\n\n    def __post_init__(self) -> None:\n        print(self.x)\n\n\n@dataclass\nclass Bare:\n    x: int\n\n\ndef point() -> Point:\n    return Point(1)\n\n\ndef bare() -> Bare:\n    return Bare(1)\n",
    )
    .write("heki.toml", "");
    let effects = |function: &str| {
        let (_, stdout, stderr) = p.heki(&["inspect", function, "--output-format", "json"]);
        let shown: Value = serde_json::from_str(&stdout).unwrap_or_else(|_| panic!("{stderr}"));
        shown["purity"]["because"].clone()
    };
    assert_eq!(effects("app.point"), serde_json::json!(["output"]));
    assert_eq!(effects("app.bare"), serde_json::json!([]));
}

/// Call owners and an effect boundary on the classes of `models.py`, for code outside it.
const OWNERS: &str = r#"[lint]
select = ["EFF201", "MUT204"]

[[call-owners]]
name = "models"
targets = ["models.User", "models.Plain", "models.Point", "models.Model"]
allowed-callers = ["models"]
"#;

/// A class an API calls, once or once per item, or a function of the project does, is constructed
/// where it is handed over, whether or not it has an `__init__` of its own, for both contracts and
/// for the call owners alone. A class that is only named, or handed to a lazy `map` nothing
/// iterates, is not.
#[test]
fn a_class_handed_to_an_api_is_constructed() {
    let models = r#"from dataclasses import dataclass

from pydantic import BaseModel


class Plain:
    pass


class User:
    def __init__(self, email=""):
        self.email = email


@dataclass
class Point:
    x: int = 0


class Model(BaseModel):
    x: int = 0


def build(factory):
    return factory()
"#;
    let core = r#"import asyncio
from concurrent.futures import ThreadPoolExecutor
from functools import partial

from models import Model, Plain, Point, User, build


def submitted(pool: ThreadPoolExecutor, row):
    a = pool.submit(User, row)  # MUT204
    b = pool.submit(Plain)  # MUT204
    c = pool.submit(Point, row)  # MUT204
    d = pool.submit(Model.model_validate_json, row)  # MUT204
    return a, b, c, d


async def on_a_thread(row):
    return await asyncio.to_thread(User, row)  # MUT204


def mapped(pool: ThreadPoolExecutor, rows):
    a = pool.map(User, rows)  # MUT204
    b = pool.map(Plain, rows)  # MUT204
    c = pool.map(Point, rows)  # MUT204
    d = pool.map(Model.model_validate_json, rows)  # MUT204
    return a, b, c, d


def of_each(rows):
    return list(map(User, rows)), rows  # MUT204


def by_a_helper():
    a = build(User)  # MUT204
    b = build(Point)  # MUT204
    return a, b


def held(pool: ThreadPoolExecutor, row):
    a = pool.submit(partial(User, row))  # MUT204
    b = pool.submit(partial(Point, x=row))  # MUT204
    c = pool.map(partial(Plain), row)  # MUT204
    return a, b, c


def named(rows):
    map(User, rows)
    return User, [Plain]
"#;
    check("handed_classes", OWNERS, (models, core));
    let both = format!(
        "{OWNERS}\n[[effect-boundaries]]\nname = \"core\"\nscopes = [\"core\"]\nforbid-calls = [\"models.User\", \"models.Plain\", \"models.Point\", \"models.Model\"]\n"
    );
    let marked = core.replace("# MUT204", "# EFF201 MUT204");
    check("handed_classes_both", &both, (models, &marked));
}

/// A `functools.partial` runs on the worker it is handed to, with the arguments it holds before
/// those the call passes, and what `*` unpacks at no known position.
#[test]
fn a_worker_runs_the_function_a_partial_holds() {
    let models = r#"import requests


def fetch(url, timeout=5):
    return requests.get(url, timeout=timeout)


def size(url):
    return len(url)
"#;
    let core = r#"import asyncio
import functools
from concurrent.futures import ThreadPoolExecutor

from models import fetch, size


async def direct(loop: asyncio.AbstractEventLoop, url):
    return await loop.run_in_executor(None, fetch, url)  # EFF201


async def held(loop: asyncio.AbstractEventLoop, url):
    return await loop.run_in_executor(None, functools.partial(fetch, url))  # EFF201


def submitted(pool: ThreadPoolExecutor, url):
    return pool.submit(functools.partial(fetch, timeout=1), url)  # EFF201


async def on_a_thread(url):
    step = functools.partial(fetch, url)
    return await asyncio.to_thread(step)  # EFF201


async def never_run(url):
    asyncio.to_thread(functools.partial(fetch, url))


async def pure(loop: asyncio.AbstractEventLoop, url):
    return await loop.run_in_executor(None, functools.partial(size, url))
"#;
    check("partial_on_a_worker", NET, (models, core));
    let models = r#"def fill(first, second=None, third=None):
    second.append(first)
"#;
    let core = r#"from concurrent.futures import ThreadPoolExecutor
from functools import partial

from models import fill

SHARED = []


def in_the_call(pool: ThreadPoolExecutor):
    pool.submit(partial(fill, 1), SHARED)  # EFF201


def in_the_partial(pool: ThreadPoolExecutor):
    pool.submit(partial(fill, 1, SHARED), [])  # EFF201


def elsewhere(pool: ThreadPoolExecutor):
    pool.submit(partial(fill, SHARED), [])


def by_keyword(pool: ThreadPoolExecutor):
    pool.submit(partial(fill, second=[]), SHARED)


def past_what_it_unpacks(pool: ThreadPoolExecutor, rest):
    pool.submit(partial(fill, 1, []), *rest, SHARED)
"#;
    let state = NET.replace(
        "forbid-calls = [\"requests.get\"]",
        "forbid = [\"global-state\"]",
    );
    check("arguments_of_a_partial", &state, (models, core));
}
