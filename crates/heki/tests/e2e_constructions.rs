//! What building an instance of a project class runs that the code does not write, end to end
//! through the real binary: the `__init__` a method of a pydantic model calls, and the
//! `__post_init__` a generated `__init__` calls. The expectations of what runs were checked with
//! pydantic 2.14.4 and CPython 3.15.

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
/// `__init__` of the model's own and its `__new__`, as `User(...)` does. A value that may be an
/// instance is handed back as it is, and an object that is no dict gives its attributes, so
/// neither runs there. Neither is followed where a subclass the receiver may be replaces it, past
/// the library's class, or where a metaclass decides what a call of the class gives.
#[test]
fn a_method_of_the_library_runs_the_init_of_the_model() {
    let models = r#"import requests
from pydantic import BaseModel
from pydantic.v1 import BaseModel as OldModel


class User(BaseModel):
    email: str = ""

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


class Replaced(User):
    pass


class Quiet(Replaced):
    def __init__(self, **data):
        pass


class NewReplaced(New):
    pass


class NewQuiet(NewReplaced):
    def __new__(cls, **data):
        return object.__new__(cls)


class Mixin:
    def __init__(self, **data):
        requests.get("https://example.com/", timeout=5)


class MixedIn(Mixin, BaseModel):
    pass


class PastTheLibrary(BaseModel, Mixin):
    pass


class Meta(type(BaseModel)):
    def __call__(cls, **data):
        return cls.model_construct()


class ByMeta(User, metaclass=Meta):
    pass


class NewByMeta(New, metaclass=Meta):
    pass


class InheritsMeta(ByMeta):
    pass
"#;
    let core = r#"import copy
from concurrent.futures import ThreadPoolExecutor
from types import SimpleNamespace

import models
from models import New, NewReplaced, OldUser, Quiet, Replaced, User, Validating


def called(row):
    return User(email=row)  # EFF201


def validated(row):
    return User.model_validate({"email": row})  # EFF201


def from_json(text):
    return User.model_validate_json(text)  # EFF201


def from_strings(row):
    return User.model_validate_strings({"email": row})  # EFF201


def deprecated(row):
    return User.parse_obj({"email": row})  # EFF201


def deprecated_text(text):
    return User.parse_raw(text)  # EFF201


def deprecated_file(path):
    return User.parse_file(path)  # EFF201


def old(row):
    return OldUser.parse_obj(row)  # EFF201


def old_text(text):
    return OldUser.parse_raw(text)  # EFF201


def old_file(path):
    return OldUser.parse_file(path)  # EFF201


def new(text):
    return New.model_validate_json(text)  # EFF201


def on_a_pool(pool: ThreadPoolExecutor, text):
    return pool.submit(User.model_validate_json, text)  # EFF201


def of_anything(row):
    return User.model_validate(row), New.model_validate(row)


def of_an_instance(user: User, made: New):
    return User.model_validate(user), New.model_validate(made)


def of_an_object(email):
    row = SimpleNamespace(email=email)
    return User.model_validate(row, from_attributes=True)


def through_a_method_of_the_project(text):
    return Validating.parse_raw(text)


def on_an_instance(user: Validating, text):
    return user.model_validate_json(text)  # EFF201


def on_any_class(kind: type[Validating], text):
    return kind.model_validate_json(text)  # EFF201


def on_any_replaced(kind: type[Replaced], new: type[NewReplaced], text):
    return kind.model_validate_json(text), new.model_validate_json(text)


def on_any_replaced_instance(user: Replaced, text):
    return user.model_validate_json(text)


def on_exactly_one_class(text):
    return Replaced.model_validate_json(text)  # EFF201


def new_on_exactly_one_class(text):
    return NewReplaced.model_validate_json(text)  # EFF201


def on_an_instance_that_is_not_quiet(user: Replaced, text):
    if isinstance(user, Quiet):
        return None
    return user.model_validate_json(text)  # EFF201


def mixed_in(text):
    return models.MixedIn.model_validate_json(text)  # EFF201


def past_the_library(text):
    return models.PastTheLibrary.model_validate_json(text)


def by_a_metaclass(text):
    return (
        models.ByMeta.model_validate_json(text),
        models.NewByMeta.model_validate_json(text),
        models.InheritsMeta.model_validate_json(text),
    )


def without_validation(row, user: User):
    return User.model_construct(email=row), user.model_copy(), copy.copy(user)
"#;
    check("init_of_a_model", NET, (models, core));
}

/// An `__init__` that calls no next one keeps a call of the class from the validators, and no
/// method of the library.
#[test]
fn a_method_of_the_library_runs_the_validators_around_any_init() {
    let models = r#"import requests
from pydantic import BaseModel, model_validator


class Alone(BaseModel):
    email: str = ""

    def __init__(self, **data):
        pass

    @model_validator(mode="after")
    def check(self):
        requests.get("https://example.com/", timeout=5)
        return self
"#;
    let core = r#"from models import Alone


def called():
    return Alone()


def validated():
    return Alone.model_validate({})  # EFF201


def from_json():
    return Alone.model_validate_json("{}")  # EFF201


def of_anything(row):
    return Alone.model_validate(row)  # EFF201
"#;
    check("validators_around_an_init", NET, (models, core));
}

/// A contract on the class counts a method of the library as a call of it only where the input
/// is certainly no instance, whether or not the class has an `__init__`.
#[test]
fn an_init_a_library_may_run_is_no_call_of_the_class() {
    let models = r#"from pydantic import BaseModel
from pydantic.v1 import BaseModel as OldModel


class User(BaseModel):
    email: str = ""

    def __init__(self, **data):
        super().__init__(**data)


class OldUser(OldModel):
    email: str = ""
"#;
    let core = r#"from models import OldUser, User


def of_anything(row):
    return User.model_validate(row)


def of_a_dict():
    return User.model_validate({})  # EFF201 MUT204


def old_text(text):
    return OldUser.parse_raw(text)  # EFF201 MUT204


def old_file(path):
    return OldUser.parse_file(path)  # EFF201 MUT204
"#;
    let config = r#"[lint]
select = ["EFF201", "MUT204"]

[[call-owners]]
name = "models"
targets = ["models.User", "models.OldUser"]
allowed-callers = ["models"]

[[effect-boundaries]]
name = "core"
scopes = ["core"]
forbid-calls = ["models.User", "models.OldUser"]
"#;
    check("calls_of_the_class", config, (models, core));
}

/// The `__init__` that `@dataclass` generates calls `__post_init__`: the one a class inherits, and
/// that of a base for a subclass with no decorator or with `init=False`. An `__init__` of a
/// class's own runs one where it calls the generated one through `super()`. Where heki does not
/// know the `__init__` or which method it finds, where the decorated class had none, and where the
/// call of the method runs none of its body, none is followed.
#[test]
fn building_a_dataclass_runs_its_post_init() {
    let models = r#"import enum
from dataclasses import InitVar, dataclass

import requests
from pydantic.dataclasses import dataclass as checked

from registry import Outside, register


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


class BelowHandsOn(HandsOn):
    def __init__(self, x):
        super().__init__(x)


class HandsOnToEither(Point):
    def __init__(self, x):
        super().__init__(x)


class Quieter(HandsOnToEither):
    def __post_init__(self, y) -> None:
        pass


class HandsOnToBeside(Point):
    def __init__(self, x):
        super().__init__(x)


class Beside(Point):
    def __init__(self, x):
        self.x = x


class Both(HandsOnToBeside, Beside):
    pass


class SkipsIt(Point):
    def __init__(self):
        object.__init__(self)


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
class Registered(Point):
    pass


@register
@dataclass(init=False)
class RegisteredWithoutInit(Point):
    pass


class FromOutside(Outside, Point):
    pass


class Member(Point, enum.Enum):
    ONE = 1


@dataclass
class Bare:
    x: int = 0


class Late(Bare):
    def __post_init__(self) -> None:
        requests.get("https://example.com/", timeout=5)


class Plain:
    def __post_init__(self) -> None:
        requests.get("https://example.com/", timeout=5)


class Meta(type):
    def __call__(cls, *args):
        return object.__new__(cls)


@dataclass
class ByMeta(Point, metaclass=Meta):
    pass


class InheritsMeta(ByMeta):
    pass


@dataclass
class Awaited:
    async def __post_init__(self) -> None:
        requests.get("https://example.com/", timeout=5)


@dataclass
class Iterated:
    def __post_init__(self):
        yield requests.get("https://example.com/", timeout=5)
"#;
    let core = r#"import asyncio
import copy
import dataclasses
from concurrent.futures import ThreadPoolExecutor

import models
from models import Point


def point():
    return Point(1)  # EFF201


def point_of_the_module():
    return models.Point(1)  # EFF201


def of_any_class(kind: type[models.Checked]):
    return kind()  # EFF201


class Making(Point):
    @classmethod
    def make(cls):
        return cls(1)  # EFF201


class Replaced(Point):
    @classmethod
    def make(cls):
        return cls(1)


class Replacing(Replaced):
    def __post_init__(self, y) -> None:
        pass


def of_any_replaced(kind: type[Replaced]):
    return kind(1)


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


def below_hands_on():
    return models.BelowHandsOn(1)  # EFF201


def hands_on_to_either():
    return models.HandsOnToEither(1), models.Quieter(1)


def hands_on_to_beside():
    return models.HandsOnToBeside(1), models.Both(1)


def skips_it():
    return models.SkipsIt()


def overrides():
    return models.Overrides(1)


def checked():
    return models.Checked()  # EFF201


def unknown_decorator():
    return models.Registered(), models.RegisteredWithoutInit()


def unknown_base():
    return models.FromOutside()


def member():
    return models.Member(1)


def bare():
    return models.Bare(), models.Late()


def plain():
    return models.Plain()


def by_a_metaclass():
    return models.ByMeta(1), models.InheritsMeta(1)


def whose_body_runs_later():
    return models.Awaited(), models.Iterated()


def copied(point: Point):
    return copy.copy(point), dataclasses.replace(point, x=2)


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

/// A class statement of `core.py` builds an object, and an `__init__` there calls the generated
/// one, on its own `self`.
#[test]
fn a_post_init_runs_where_the_class_is_built() {
    let models = r#"from dataclasses import dataclass, field

import requests


@dataclass
class Point:
    x: int = 0
    rows: list = field(default_factory=list)

    def __post_init__(self) -> None:
        requests.get("https://example.com/", timeout=5)
        self.rows.append(self.x)
"#;
    let core = r#"from models import Point


class Holder:
    origin = Point()  # EFF201


class Named(Point):
    def __init__(self, name):
        super().__init__(1)  # EFF201
        self.name = name
"#;
    check("post_init_in_a_class", NET, (models, core));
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


class Hands(Fills):
    def __init__(self) -> None:
        super().__init__(x=1)


@dataclass
class Keeps:
    x: int = 0

    def __post_init__(self) -> None:
        BUILT.append(self.x)
"#;
    let core = r#"from models import Fills, Hands, Keeps


def fills():
    return Fills(x=1), Hands()


def keeps():
    return Keeps(1)  # EFF201
"#;
    let state = NET.replace(
        "forbid-calls = [\"requests.get\"]",
        "forbid = [\"global-state\", \"mutates-params\"]",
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
