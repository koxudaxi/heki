//! Building a pydantic model may run its validators: heki follows each one the class has, and
//! makes no exact claim through any, for the input, a default, or another validator may leave it
//! out (end to end, through the real binary).

mod common;

use common::{Project, check_tiers as check};

const MODELS: &str = r#"import requests
from pydantic import (
    BaseModel,
    Field,
    OnErrorOmit,
    field_validator,
    model_validator,
    root_validator,
    validator,
)

from app.helpers import skip_empty


def ask(value):
    return requests.get("https://example.com/check", params={"q": value}, timeout=5)


class After(BaseModel):
    email: str = ""

    @model_validator(mode="after")
    def check(self):
        ask(self.email)
        return self


class Before(BaseModel):
    email: str = ""

    @model_validator(mode="before")
    @classmethod
    def check(cls, data):
        ask(data)
        return data


class Root(BaseModel):
    email: str = ""

    @root_validator(pre=True)
    def check(cls, values):
        ask(values)
        return values


class PostRoot(BaseModel):
    email: str = ""

    @root_validator
    def check(cls, values):
        ask(values)
        return values


class OfField(BaseModel):
    email: str

    @field_validator("email")
    @classmethod
    def check(cls, value):
        ask(value)
        return value


class OfOldField(BaseModel):
    name: str
    email: list[str] = Field(..., alias="mail")

    @validator("name", "email", pre=True, each_item=False)
    def check(cls, value):
        ask(value)
        return value


class Derived(OfField):
    name: str = ""


class Checks:
    @model_validator(mode="after")
    def check(self):
        ask("mixin")
        return self


class Mixed(Checks, BaseModel):
    name: str


class Wrapped(BaseModel):
    name: str

    @model_validator(mode="wrap")
    @classmethod
    def check(cls, data, handler):
        ask(data)
        return handler(data)


class Defaulted(BaseModel):
    email: str = "x"

    @field_validator("email")
    @classmethod
    def check(cls, value):
        ask(value)
        return value


class ComputedName(BaseModel):
    email: str

    @field_validator(*["email"])
    @classmethod
    def check(cls, value):
        ask(value)
        return value


class OmittedOnError(BaseModel):
    count: OnErrorOmit[int]

    @field_validator("count")
    @classmethod
    def check(cls, value):
        ask(value)
        return value


class OmittedByAHelper(BaseModel):
    email: str

    @field_validator("email")
    @classmethod
    def check(cls, value):
        skip_empty(value)
        ask(value)
        return value


class Skipped(OfField):
    @model_validator(mode="wrap")
    @classmethod
    def cached(cls, data, handler):
        return data


class Removed(OfField):
    check = None


class OwnInit(OfField):
    def __init__(self, email):
        self.email = email


class HandsOn(OfField):
    def __init__(self, **data):
        super().__init__(**data)


class HandsOnOther(HandsOn):
    def __init__(self, address):
        BaseModel.__init__(self, email=address)


class Inheriting(HandsOn):
    pass


class OnOwnInit(OwnInit):
    def __init__(self, email):
        super().__init__(email)


class Twice(BaseModel):
    email: str

    @field_validator("email")
    @classmethod
    def check(cls, value):
        ask(value)
        return value

    @model_validator(mode="after")
    def check_again(self):
        ask(self.email)
        return self
"#;

const HELPERS: &str = "from pydantic_core import PydanticOmit\n\n\ndef skip_empty(value):\n    if not value:\n        raise PydanticOmit()\n";

fn check_uses(name: &str, uses: &str) {
    let files = [
        ("app/helpers.py", HELPERS),
        ("app/models.py", MODELS),
        ("app/views.py", uses),
    ];
    check(name, "EFF101", &files);
}

#[test]
fn a_validator_of_the_model_is_followed_and_never_exact() {
    const USES: &str = r#"from app import models
from app.models import *
from app.models import OfField, OfOldField


async def built(value):
    After(email=value)  # heuristic EFF101
    Before(email=value)  # heuristic EFF101
    Root(email=value)  # heuristic EFF101
    PostRoot(email=value)  # heuristic EFF101
    OfField(email=value)  # heuristic EFF101
    models.OfField(email=value)  # heuristic EFF101
    OfOldField(name=value, mail=value)  # heuristic EFF101
    Derived(email=value)  # heuristic EFF101
    Mixed(name=value)  # heuristic EFF101
    Wrapped(name=value)  # heuristic EFF101
    Defaulted(email=value)  # heuristic EFF101
    ComputedName(email=value)  # heuristic EFF101
    OmittedOnError(count=value)  # heuristic EFF101
    OmittedByAHelper(email=value)  # heuristic EFF101
    Skipped(email=value)  # heuristic EFF101
    HandsOn(email=value)  # heuristic EFF101
    HandsOnOther(value)  # heuristic EFF101
    Inheriting(email=value)  # heuristic EFF101


async def one_report_for_two(value):
    Twice(email=value)  # heuristic EFF101


async def validated(text, value):
    OfField.model_validate_json(text)  # heuristic EFF101
    OfField.model_validate_strings({"email": text})  # heuristic EFF101
    OfField.model_validate({"email": text})  # heuristic EFF101
    OfField.model_validate(value)  # heuristic EFF101
    OfField.model_validate(**value)  # heuristic EFF101
    OfField.parse_obj({"email": text})  # heuristic EFF101
    OfField.parse_raw(text)  # heuristic EFF101
    OfField.parse_file(text)  # heuristic EFF101


async def of_a_class_the_code_does_not_name(kind: type[OfOldField], value):
    kind(name=value, mail=value)  # heuristic EFF101
    kind.model_validate_json(value)  # heuristic EFF101


class Account(OfField):
    @classmethod
    async def make(cls, value):
        return cls(email=value)  # heuristic EFF101
"#;
    check_uses("validators_run", USES);
}

/// Which class `super()` builds is the caller's: heki adds no validators of it.
#[test]
fn a_call_that_runs_no_validator_adds_no_report() {
    const USES: &str = r#"import asyncio

from app.models import OfField, OnOwnInit, OwnInit, Removed


class Account(OfField):
    @classmethod
    async def load(cls, value):
        return super().model_validate_json(value)


async def handler(value, user: OfField):
    OfField.model_construct(email=value)
    user.model_copy()
    user.model_dump()
    object.__new__(OfField)
    OfField.__new__(OfField)
    Removed(email=value)
    OwnInit(value)
    OnOwnInit(value)
    await asyncio.to_thread(OfField, email=value)
    await asyncio.to_thread(OfField.model_validate, value)
"#;
    check_uses("validators_none", USES);
}

/// Of a class with many validators, heki follows the first 64.
#[test]
fn a_model_with_many_validators_is_followed_up_to_a_limit() {
    for (asking, mark) in [(63, "  # heuristic EFF101"), (64, "")] {
        let mut models = String::from(
            "import requests\nfrom pydantic import BaseModel, model_validator\n\n\nclass Many(BaseModel):\n    name: str\n",
        );
        for i in 0..70 {
            let body = if i == asking {
                "requests.get(self.name, timeout=5)"
            } else {
                "print(self.name)"
            };
            models += &format!(
                "\n    @model_validator(mode=\"after\")\n    def check_{i}(self):\n        {body}\n        return self\n"
            );
        }
        let views = format!(
            "from app.models import Many\n\n\nasync def handler(name):\n    Many(name=name){mark}\n"
        );
        let files = [("app/models.py", &*models), ("app/views.py", &*views)];
        check(&format!("validators_at_{asking}"), "EFF101", &files);
    }
}

/// A contract against an effect sees what a validator does.
#[test]
fn a_contract_sees_the_calls_of_a_validator() {
    let p = Project::new("validators_contract");
    p.write("app/__init__.py", "")
        .write("app/helpers.py", HELPERS)
        .write("app/models.py", MODELS)
        .write(
            "app/core.py",
            "from app.models import OfField\n\n\ndef load(value):\n    return OfField(email=value)\n",
        )
        .write(
            "pyproject.toml",
            "[project]\nname = \"t\"\n\n[[tool.heki.effect-boundaries]]\nname = \"core\"\nscopes = [\"app.core\"]\nforbid-calls = [\"requests.get\"]\n",
        );
    let (code, stdout, stderr) = p.check(&["--output-format", "concise"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    assert!(
        stdout.contains("app/core.py:5:") && stdout.contains("EFF201"),
        "{stdout}"
    );
}

/// Building a model is a call of its class, as with an `__init__`: only the code that names a
/// validator calls it for a contract on its callers.
#[test]
fn building_a_model_is_no_call_of_its_validators() {
    let models = "from pydantic import BaseModel, field_validator\n\n\nclass User(BaseModel):\n    email: str = \"\"\n\n    @field_validator(\"email\")\n    @classmethod\n    def _check(cls, value: str) -> str:\n        return value\n";
    let core = "from app.models import User\n\n\ndef build(value):\n    return User(email=value)\n\n\ndef load(data):\n    return User.model_validate(data)\n\n\ndef call(value):\n    return User._check(value)\n";
    for (name, contract, code) in [
        (
            "validators_call_owners",
            "[[call-owners]]\nname = \"private\"\ntargets = [\"app.models.User._check\"]\nallowed-callers = [\"app.models.*\"]\nfail = true\n",
            "MUT204",
        ),
        (
            "validators_forbid_calls",
            "[[effect-boundaries]]\nname = \"private\"\nscopes = [\"app.core\"]\nforbid-calls = [\"app.models.User._check\"]\nfail = true\n",
            "EFF201",
        ),
    ] {
        let p = Project::new(name);
        p.write("app/__init__.py", "")
            .write("app/models.py", models)
            .write("app/core.py", core)
            .write("heki.toml", contract);
        let (exit, stdout, stderr) = p.check(&["--output-format", "concise"]);
        assert_eq!(exit, 1, "{stdout}{stderr}");
        let reports: Vec<&str> = (stdout.lines())
            .filter(|line| line.starts_with("app/"))
            .collect();
        assert!(
            matches!(&reports[..], [one] if one.starts_with("app/core.py:13:") && one.contains(code)),
            "{stdout}"
        );
    }
}

/// A worker that builds a model runs its validators, which blocks no caller, and is no call of them.
#[test]
fn a_worker_that_builds_a_model_runs_its_validators() {
    let models = r#"import requests
from pydantic import BaseModel, field_validator


class User(BaseModel):
    email: str = ""

    def __init__(self, email: str) -> None:
        super().__init__(email=email)

    @field_validator("email")
    @classmethod
    def _check(cls, value: str) -> str:
        requests.get("https://example.com/" + value)
        return value
"#;
    let core = r#"import asyncio
from concurrent.futures import ThreadPoolExecutor

from app.models import User


def mapped(pool: ThreadPoolExecutor, rows):
    return list(pool.map(User, rows))


def submitted(pool: ThreadPoolExecutor, row):
    return pool.submit(User, row)


async def on_a_thread(row):
    return await asyncio.to_thread(User, row)


async def on_the_loop(row):
    return User(row)


def named(pool: ThreadPoolExecutor, rows):
    return list(pool.map(User._check, rows))
"#;
    let p = Project::new("validators_on_a_worker");
    p.write("app/__init__.py", "")
        .write("app/models.py", models)
        .write("app/core.py", core)
        .write(
            "heki.toml",
            "[lint]\nselect = [\"EFF101\"]\n\n[[call-owners]]\nname = \"private\"\ntargets = [\"app.models.User._check\"]\nallowed-callers = [\"app.models.*\"]\n\n[[effect-boundaries]]\nname = \"core\"\nscopes = [\"app.core\"]\nforbid-calls = [\"app.models.User._check\"]\n",
        );
    let (_, stdout, stderr) = p.check(&["--output-format", "concise"]);
    let mut reports: Vec<(&str, &str)> = (stdout.lines())
        .filter_map(|line| {
            let (at, rest) = line.strip_prefix("app/core.py:")?.split_once(':')?;
            Some((at, rest.split(' ').nth(1)?))
        })
        .collect();
    reports.sort_unstable();
    assert_eq!(
        reports,
        [("20", "EFF101"), ("24", "EFF201"), ("24", "MUT204")],
        "{stdout}{stderr}"
    );
}

/// An API that is handed the class, or a class method that validates, builds the model: a contract
/// sees what the validators, a `__new__` and a metaclass do there. A coroutine nothing awaits
/// builds none.
#[test]
fn a_contract_follows_the_model_an_api_is_handed_to_build() {
    let models = r#"import requests
from pydantic import BaseModel, field_validator


class User(BaseModel):
    email: str = ""

    def __init__(self, email: str) -> None:
        super().__init__(email=email)

    @field_validator("email")
    @classmethod
    def _check(cls, value: str) -> str:
        requests.get("https://example.com/" + value)
        return value


class Plain(BaseModel):
    email: str = ""

    @field_validator("email")
    @classmethod
    def _check(cls, value: str) -> str:
        requests.get("https://example.com/" + value)
        return value


class Quiet(BaseModel):
    email: str = ""


class Made:
    def __new__(cls, value):
        requests.get("https://example.com/" + value)
        return super().__new__(cls)


class Asking(type):
    def __call__(cls, value):
        requests.get("https://example.com/" + value)
        return super().__call__(value)


class Asked(metaclass=Asking):
    def __init__(self, value):
        self.value = value
"#;
    let core = r#"import asyncio
import threading
from concurrent.futures import ProcessPoolExecutor, ThreadPoolExecutor

from app.models import Asked, Made, Plain, Quiet, User


def submitted(pool: ThreadPoolExecutor, row):
    return pool.submit(User, row)  # reaches


def submitted_by_keyword(pool: ThreadPoolExecutor, row):
    return pool.submit(Plain, email=row)  # reaches


def submitted_unpacked(pool: ThreadPoolExecutor, row):
    return pool.submit(Made, *row)  # reaches


def in_a_process(pool: ProcessPoolExecutor, row):
    return pool.submit(User, row)  # reaches


async def on_a_thread(row):
    return await asyncio.to_thread(User, row)  # reaches


async def in_an_executor(loop: asyncio.AbstractEventLoop, row):
    return await loop.run_in_executor(None, User, row)  # reaches


async def from_a_text(text):
    return await asyncio.to_thread(Plain.model_validate_json, text)  # reaches


def each_from_a_dict(pool: ThreadPoolExecutor, rows):
    return list(pool.map(Plain.model_validate, rows))  # reaches


def started(row):
    threading.Thread(target=Plain, kwargs={"email": row}).start()  # reaches


def soon(loop: asyncio.AbstractEventLoop, row):
    loop.call_soon(User, row)  # reaches


def made(pool: ThreadPoolExecutor, row):
    return pool.submit(Made, row)  # reaches


def asked(pool: ThreadPoolExecutor, row):
    return pool.submit(Asked, row)  # reaches


async def never_awaited(row):
    asyncio.to_thread(User, row)


def quiet(pool: ThreadPoolExecutor, row):
    return pool.submit(Quiet, email=row)
"#;
    let calls = "forbid-calls = [\"requests.get\"]";
    check_boundary("handed_to_an_api", (models, core), calls, "reaches");
}

/// The effect boundary around `core`, which uses the models of `models`, reports the lines with
/// `mark` in their comment alone.
fn check_boundary(name: &str, (models, core): (&str, &str), forbidden: &str, mark: &str) {
    let p = Project::new(&format!("validators_{name}_{mark}"));
    p.write("app/__init__.py", "")
        .write("app/models.py", models)
        .write("app/core.py", core)
        .write(
            "heki.toml",
            &format!("[lint]\nselect = [\"EFF101\"]\n\n[[effect-boundaries]]\nname = \"core\"\nscopes = [\"app.core\"]\n{forbidden}\n"),
        );
    let (_, stdout, stderr) = p.check(&["--output-format", "json"]);
    let found: Vec<serde_json::Value> = serde_json::from_str(&stdout).unwrap();
    let at: Vec<u64> = (found.iter())
        .map(|d| {
            assert_eq!(d["rule_code"], "EFF201", "{stdout}");
            d["line"].as_u64().unwrap()
        })
        .collect();
    let marked: Vec<u64> = (core.lines().zip(1..))
        .filter(|(line, _)| {
            (line.split_once("  # ")).is_some_and(|(_, marks)| marks.split(' ').any(|m| m == mark))
        })
        .map(|(_, at)| at)
        .collect();
    assert_eq!(at, marked, "{stdout}{stderr}");
}

/// What a function of the project calls for a worker runs there: the validators of a model it is
/// handed, and a `__new__`, block no caller, and run nowhere in a coroutine nothing awaits or a
/// thread nothing starts.
#[test]
fn a_function_on_a_worker_builds_the_model_it_is_handed_there() {
    let models = r#"import requests
from pydantic import BaseModel, field_validator


class User(BaseModel):
    email: str = ""

    @field_validator("email")
    @classmethod
    def _check(cls, value: str) -> str:
        requests.get("https://example.com/" + value, timeout=5)
        return value


class Made:
    def __new__(cls, text):
        requests.get("https://example.com/" + text, timeout=5)
        return super().__new__(cls)


def run(build, text):
    return build(text)
"#;
    let core = r#"import asyncio
import threading
from concurrent.futures import ThreadPoolExecutor

from app.models import Made, User, run


async def on_a_thread(text):
    return await asyncio.to_thread(run, User.model_validate_json, text)  # reaches


async def built_on_a_thread(text):
    return await asyncio.to_thread(run, User, text)  # reaches


async def made_on_a_thread(text):
    return await asyncio.to_thread(run, Made, text)  # reaches


async def on_the_loop(text):
    return run(User.model_validate_json, text)  # reaches blocks


async def never_awaited(text):
    asyncio.to_thread(run, User.model_validate_json, text)
    asyncio.to_thread(run, User, text)


def started(text):
    threading.Thread(target=run, args=(User.model_validate_json, text)).start()  # reaches


def never_started(text):
    threading.Thread(target=run, args=(User.model_validate_json, text))


def submitted(pool: ThreadPoolExecutor, text):
    return pool.submit(run, User.model_validate_json, text)  # reaches
"#;
    let calls = "forbid-calls = [\"requests.get\"]";
    check_boundary("handed_to_a_helper", (models, core), calls, "reaches");
    let blocking = "forbid = [\"blocking\"]";
    check_boundary("handed_to_a_helper", (models, core), blocking, "blocks");
}

/// `parse_raw` and `parse_file` of a model call the `parse_obj` or `model_validate` of its class:
/// where a class of the project binds one of them, heki does not know what runs, and counts the
/// validators of `parse_raw`, but none of `parse_file`. The `parse_file` of pydantic 1 calls the
/// class, whose `__init__` may run none.
#[test]
fn a_method_of_the_project_under_a_builder_takes_no_validator_away() {
    let models = r#"import requests
from pydantic import BaseModel, model_validator
from pydantic.v1 import BaseModel as OldModel, root_validator

KEPT = {}


class Checked(BaseModel):
    email: str = ""

    @model_validator(mode="after")
    def check(self):
        requests.get("https://example.com/", timeout=5)
        return self


class Kept(Checked):
    @classmethod
    def parse_obj(cls, obj):
        return KEPT[cls]


class Base(Checked):
    @classmethod
    def model_validate(cls, obj):
        return KEPT[cls]


class Child(Base):
    @classmethod
    def model_validate(cls, obj):
        return cls(**obj)


class Passing(Checked):
    @classmethod
    def model_validate(cls, obj):
        return super().model_validate(obj)


class Bound(Checked):
    model_validate = staticmethod(dict)


class Mixin:
    @classmethod
    def model_validate(cls, obj):
        return KEPT[cls]


class Mixed(BaseModel, Mixin):
    email: str = ""

    @model_validator(mode="after")
    def check(self):
        requests.get("https://example.com/", timeout=5)
        return self


class OldOwn(OldModel):
    email: str = ""

    def __init__(self, email):
        pass

    @root_validator
    def check(cls, values):
        requests.get("https://example.com/", timeout=5)
        return values
"#;
    let core = r#"from app.models import Base, Bound, Checked, Kept, Mixed, OldOwn, Passing


def of_a_file(path):
    return Checked.parse_file(path)  # reaches


def of_a_file_kept(path):
    return Kept.parse_file(path)


def of_a_text(text):
    return Kept.parse_raw(text)  # reaches


def of_any_class(kind: type[Base], text):
    return kind.parse_raw(text)  # reaches


def of_a_file_of_any_class(kind: type[Checked], path):
    return kind.parse_file(path)


def passing(text):
    return Passing.parse_raw(text)  # reaches


def bound(text):
    return Bound.parse_raw(text)  # reaches


def mixed(text):
    return Mixed.parse_raw(text)  # reaches


def mixed_of_a_file(path):
    return Mixed.parse_file(path)  # reaches


def old(path):
    return OldOwn.parse_file(path)
"#;
    let calls = "forbid-calls = [\"requests.get\"]";
    check_boundary("under_a_builder", (models, core), calls, "reaches");
}

/// A `model_validate` of the project under `parse_obj` changes the dict the caller hands over, which
/// no contract takes for a global.
#[test]
fn a_method_of_the_project_under_a_builder_writes_no_global() {
    let models = "from pydantic import BaseModel\n\n\nclass Changing(BaseModel):\n    wait: bool = False\n\n    @classmethod\n    def model_validate(cls, obj):\n        obj[\"wait\"] = True\n        return cls(**obj)\n";
    let core = "from app.models import Changing\n\n\ndef build():\n    return Changing.parse_obj({})\n\n\ndef load(data):\n    return Changing.parse_obj(data)\n";
    let state = "forbid = [\"global-state\"]";
    check_boundary("method_that_writes", (models, core), state, "writes");
}

/// `pool.submit(User.parse_raw, text)` constructs `User` on the worker, for a contract that forbids
/// the class, as `User.parse_raw(text)` does. A coroutine nothing awaits constructs none, and
/// neither does a value that may be a `User` already.
#[test]
fn a_builder_an_api_is_handed_constructs_its_class() {
    let models = "from pydantic import BaseModel\n\n\nclass User(BaseModel):\n    email: str = \"\"\n\n\nclass Own(User):\n    @classmethod\n    def model_validate(cls, obj):\n        return None\n";
    let core = r#"import asyncio
import copy
from concurrent.futures import ProcessPoolExecutor, ThreadPoolExecutor

from app.models import Own, User


def direct(text):
    return User.parse_raw(text)  # builds


def on_a_pool(pool: ThreadPoolExecutor, text):
    return pool.submit(User.parse_raw, text)  # builds


async def on_a_thread(text):
    return await asyncio.to_thread(User.model_validate_json, text)  # builds


async def never_awaited(text):
    asyncio.to_thread(User.parse_raw, text)


def own(pool: ThreadPoolExecutor, text):
    return pool.submit(Own.parse_raw, text)


def in_a_process(pool: ProcessPoolExecutor, row):
    return pool.submit(User.model_validate, {"email": row})  # builds


def of_any_value(pool: ThreadPoolExecutor, value):
    return pool.submit(User.model_validate, value)


def copied(pool: ThreadPoolExecutor, user: User):
    return pool.submit(copy.deepcopy, user)  # builds
"#;
    let calls = "forbid-calls = [\"app.models.User\", \"app.models.Own\"]";
    check_boundary("handed_builders", (models, core), calls, "builds");
}

/// What a function hands to one `allow-calls` names is its own: the validators of a model as the
/// body of a function.
#[test]
fn a_callable_handed_to_an_allowed_function_is_the_callers() {
    let models = r#"import requests
from pydantic import BaseModel, model_validator


class User(BaseModel):
    email: str = ""

    @model_validator(mode="after")
    def check(self):
        requests.get("https://example.com/", timeout=5)
        return self


def fetch(url):
    return requests.get(url, timeout=5)


def allowed(run, text):
    return run(text)
"#;
    let core = r#"from concurrent.futures import ThreadPoolExecutor

from app.models import User, allowed, fetch


def function(pool: ThreadPoolExecutor, url):
    return pool.submit(allowed, fetch, url)  # reaches


def model(pool: ThreadPoolExecutor, text):
    return pool.submit(allowed, User.model_validate_json, text)  # reaches
"#;
    let calls = "forbid-calls = [\"requests.get\"]\nallow-calls = [\"app.models.allowed\"]";
    check_boundary("handed_to_an_allowed", (models, core), calls, "reaches");
}

/// Any pool passes the keywords of `submit` on to the class it builds: a `__new__` that changes
/// one changes the object the caller handed over.
#[test]
fn a_pool_of_either_kind_passes_its_keywords_on() {
    let models = "class Made:\n    def __new__(cls, data):\n        data[\"seen\"] = True\n        return super().__new__(cls)\n";
    let core = r#"from concurrent.futures import Executor, ThreadPoolExecutor

from app.models import Made

SHARED = {}


def on_any_pool(pool: Executor):
    data = {}
    pool.submit(Made, data=data)


def on_threads(pool: ThreadPoolExecutor):
    data = {}
    pool.submit(Made, data=data)


def shared(pool: Executor):
    pool.submit(Made, data=SHARED)  # writes
"#;
    let state = "forbid = [\"global-state\"]";
    check_boundary("keywords_of_a_pool", (models, core), state, "writes");
}

/// A contract on the callers of the class covers building the model from a text, with or without a
/// validator.
#[test]
fn building_a_model_from_a_text_is_a_call_of_its_class() {
    let models = "from pydantic import BaseModel, field_validator\n\n\nclass User(BaseModel):\n    email: str = \"\"\n\n    @field_validator(\"email\")\n    @classmethod\n    def _check(cls, value: str) -> str:\n        return value\n";
    let core = "from app.models import User\n\n\ndef load(text):\n    return User.model_validate_json(text)\n";
    let p = Project::new("validators_class_from_text");
    p.write("app/__init__.py", "")
        .write("app/models.py", models)
        .write("app/core.py", core)
        .write(
            "heki.toml",
            "[[call-owners]]\nname = \"users\"\ntargets = [\"app.models.User.*\"]\nallowed-callers = [\"app.models.*\"]\n\n[[effect-boundaries]]\nname = \"core\"\nscopes = [\"app.core\"]\nforbid-calls = [\"app.models.User.*\"]\n",
        );
    let (_, stdout, stderr) = p.check(&["--output-format", "concise"]);
    let mut codes: Vec<&str> = (stdout.lines())
        .filter(|line| line.starts_with("app/core.py:5:"))
        .filter_map(|line| line.split(' ').nth(1))
        .collect();
    codes.sort_unstable();
    assert_eq!(codes, ["EFF201", "MUT204"], "{stdout}{stderr}");
}

/// A validator that changes its input changes the object the caller handed over: a shared result
/// is reported where the model is built, and a copy of it is not.
#[test]
fn a_validator_that_changes_a_shared_result_is_reported_where_the_model_is_built() {
    let p = Project::new("validators_shared_input");
    p.write("app/__init__.py", "")
        .write(
            "app/models.py",
            "from pydantic import BaseModel, field_validator\n\n\ndef state() -> dict:\n    return {}\n\n\nclass User(BaseModel):\n    data: dict\n\n    @field_validator(\"data\", mode=\"before\")\n    @classmethod\n    def clean(cls, data):\n        data[\"name\"] = \"x\"\n        return data\n",
        )
        .write(
            "app/core.py",
            "import copy\n\nfrom app.models import User, state\n\n\ndef shared():\n    return User(data=state())\n\n\ndef copied():\n    return User(data=copy.deepcopy(state()))\n",
        )
        .write(
            "heki.toml",
            "[[readonly-returns]]\nname = \"state\"\nproducers = [\"app.models.state\"]\ndeep = true\n",
        );
    let (_, stdout, stderr) = p.check(&["--output-format", "concise"]);
    let reports: Vec<&str> = (stdout.lines())
        .filter(|line| line.starts_with("app/"))
        .collect();
    assert!(
        matches!(&reports[..], [one] if one.starts_with("app/core.py:7:") && one.contains("MUT202")),
        "{stdout}{stderr}"
    );
}

/// `heki recommend` proposes no owners of the calls of a validator, which no code calls.
#[test]
fn no_call_owners_table_is_proposed_for_a_validator() {
    let models = |call: &str| {
        format!(
            "from pydantic import BaseModel, model_validator\n\n\nclass User(BaseModel):\n    email: str\n\n    @model_validator(mode=\"after\")\n    def normalize(self):\n        return self\n\n\nclass Admin(User):\n    def normalize(self):\n        self.email = self.email.lower()\n        return self\n\n\ndef build(email: str):\n    return {call}\n"
        )
    };
    let proposed = |name: &str, call: &str| {
        let p = Project::new(name);
        p.write("app/__init__.py", "")
            .write("app/models.py", &models(call))
            .write(
                "app/views.py",
                "from app.models import Admin\n\n\ndef show(admin: Admin):\n    return admin.email\n",
            )
            .write("pyproject.toml", "[project]\nname = \"t\"\n");
        let (_, stdout, stderr) = p.heki(&["recommend", "--all"]);
        assert!(stdout.contains("contract candidates"), "{stdout}{stderr}");
        stdout.contains("app.models.Admin.normalize")
    };
    assert!(!proposed(
        "validators_recommend_built",
        "Admin(email=email)"
    ));
    assert!(proposed(
        "validators_recommend_called",
        "Admin(email=email).normalize()"
    ));
}

/// An `after` validator writes the model being built, as an `__init__` does: that is no write of
/// an object other code holds. A write of another object is, and so is one of the instance a
/// `wrap` validator of the model may hand on.
#[test]
fn a_validator_writing_the_new_model_crosses_no_write_boundary() {
    const NORMALIZED: &str = r#"from pydantic import BaseModel, model_validator


class Seen:
    count: int = 0


SEEN = Seen()
KEPT = {}


class Model(BaseModel):
    email: str

    @model_validator(mode="after")
    def normalize(self):
        self.email = self.email.strip()
        return self


class HandsOn(Model):
    def __init__(self, **data):
        super().__init__(**data)


class Loaded(Model):
    @classmethod
    def load(cls, text):
        return super().model_validate_json(text)


class Counted(BaseModel):
    email: str

    @model_validator(mode="after")
    def count(self):
        SEEN.count += 1
        return self


class Cached(Model):
    @model_validator(mode="wrap")
    @classmethod
    def cached(cls, data, handler):
        return KEPT.get(data["email"]) or handler(data)


class Reused(Model):
    def __new__(cls, **data):
        return KEPT.setdefault(data["email"], super().__new__(cls))


MODE = "wrap"


class ByName(Model):
    @model_validator(mode=MODE)
    @classmethod
    def cached(cls, data, handler):
        return KEPT.get(data["email"]) or handler(data)
"#;
    const CORE: &str = r#"from app.models import ByName, Cached, Counted, HandsOn, Loaded, Model, Reused


def build(value):
    return Model(email=value), HandsOn(email=value)


def load(value):
    return Model.model_validate({"email": value})


def load_made(value):
    return Model.model_validate(dict(email=value))


def read(text):
    return Model.model_validate_json(text), Model.parse_raw(text), Model.parse_file(text)


def load_below(text):
    return Loaded.load(text)


def load_typed(data: dict):
    return Model.model_validate(data)


def again(model):
    return Model.model_validate(model)  # written


def count(value):
    return Counted(email=value)  # written


def cached(value):
    return Cached.model_validate({"email": value})  # written


def by_name(value):
    return ByName(email=value)  # written


def reused(value):
    return Reused(email=value)  # written


def reused_later(value):
    return Reused.model_validate({"email": value})  # written
"#;
    let p = Project::new("validators_writes");
    p.write("app/__init__.py", "")
        .write("app/models.py", NORMALIZED)
        .write("app/core.py", CORE)
        .write(
            "pyproject.toml",
            "[project]\nname = \"t\"\n\n[[tool.heki.effect-boundaries]]\nname = \"core\"\nscopes = [\"app.core\"]\nforbid-writes = [\"Model.*\", \"Seen.*\"]\n",
        );
    let (_, stdout, stderr) = p.check(&["--select", "EFF201", "--output-format", "json"]);
    let found: Vec<serde_json::Value> = serde_json::from_str(&stdout).unwrap();
    let at: Vec<usize> = (found.iter())
        .map(|d| usize::try_from(d["line"].as_u64().unwrap()).unwrap())
        .collect();
    let written: Vec<usize> = (CORE.lines().zip(1..))
        .filter(|(line, _)| line.ends_with("# written"))
        .map(|(_, at)| at)
        .collect();
    assert_eq!(at, written, "{stdout}{stderr}");
}

/// A `before` validator gets the dict itself and may change it: what the function passes from it
/// afterwards is not known, nor where the class, or a subclass that a value may be, has such a
/// validator or binds a method the call looks up. Pydantic 1 may keep the dict itself as the value
/// of a `__root__`. A method that changes no input leaves it as written.
#[test]
fn a_validator_may_change_the_dict_a_model_is_built_from() {
    const MODELS: &str = r#"from typing import Any

from pydantic import BaseModel, model_validator
from pydantic.v1 import BaseModel as OldModel


class Changing(BaseModel):
    wait: bool = False

    @model_validator(mode="before")
    @classmethod
    def fill(cls, data):
        data["wait"] = True
        return data


class Plain(BaseModel):
    wait: bool = False


class Open(BaseModel):
    wait: bool = False


class Below(Open):
    @model_validator(mode="before")
    @classmethod
    def fill(cls, data):
        data["wait"] = True
        return data


class Replaced(BaseModel):
    wait: bool = False


class Replacing(Replaced):
    @classmethod
    def model_validate(cls, obj):
        obj["wait"] = True
        return cls(**obj)


class Shadowed(BaseModel):
    parse_obj = staticmethod(lambda obj: obj.update(wait=True))


class KeptRoot(OldModel):
    __root__: Any
"#;
    const VIEWS: &str = r#"import requests

from app.models import Changing, KeptRoot, Open, Plain, Replaced, Shadowed


def fetch(wait):
    if wait:
        requests.get("https://example.com", timeout=5)


async def validated():
    options = {"wait": False}
    Changing.model_validate(options)
    fetch(**options)  # heuristic EFF101


async def parsed():
    options = {"wait": False}
    Changing.parse_obj(options)
    fetch(**options)  # heuristic EFF101


async def left_alone():
    options = {"wait": False}
    Plain.model_validate(options)
    Plain.parse_obj(options)
    fetch(**options)


async def of_any_class(kind: type[Open]):
    options = {"wait": False}
    kind.model_validate(options)
    fetch(**options)  # heuristic EFF101


async def of_any_instance(one: Open):
    options = {"wait": False}
    one.parse_obj(options)
    fetch(**options)  # heuristic EFF101


async def of_any_class_with_a_method(kind: type[Replaced]):
    options = {"wait": False}
    kind.parse_obj(options)
    fetch(**options)  # heuristic EFF101


async def of_one_of_two(one: Changing | Plain):
    options = {"wait": False}
    one.model_validate(options)
    fetch(**options)  # heuristic EFF101


class Loading(Replaced):
    @classmethod
    def model_validate(cls, obj):
        obj["wait"] = True
        return cls(**obj)

    @classmethod
    async def load(cls):
        options = {"wait": False}
        super().parse_obj(options)
        fetch(**options)  # heuristic EFF101


async def of_the_class():
    options = {"wait": False}
    Open.parse_obj(options)
    Open().parse_obj(options)
    Replaced.parse_obj(options)
    fetch(**options)


async def of_a_class_with_none_below(kind: type[Plain]):
    options = {"wait": False}
    kind.parse_obj(options)
    fetch(**options)


async def of_a_class_with_another_parse_obj():
    options = {"wait": False}
    Shadowed.parse_obj(options)
    fetch(**options)  # heuristic EFF101


async def of_a_root_that_keeps_it():
    options = {"wait": False}
    kept = KeptRoot.parse_obj(options)
    kept.__root__["wait"] = True
    fetch(**options)  # heuristic EFF101
"#;
    let files = [("app/models.py", MODELS), ("app/views.py", VIEWS)];
    check("validators_change_the_input", "EFF101", &files);
}

const FOLLOWED: &str = "  # heuristic EFF101";

/// The body of a model `M` in a module of its own, and the mark of the report on
/// `M(name=value)`.
fn check_models(name: &str, shapes: &[(String, &str)]) {
    const HEAD: &str = r#"import requests
from pydantic import BaseModel, field_validator, model_validator, v1, validator

from app.pydantic_helpers import check_whole, skip_field


def ask(value):
    return requests.get("https://example.com/check", params={"q": value}, timeout=5)


"#;
    const OTHERS: &str = r#"from pydantic import field_validator, model_validator


def skip(cls, value, handler):
    return "x"


skip_field = field_validator("name", mode="wrap")(skip)


def check_whole(fn):
    return model_validator(mode="wrap")(fn)
"#;
    for (at, (text, mark)) in shapes.iter().enumerate() {
        let models = format!("{HEAD}{text}");
        let views = format!(
            "from app.models import M\n\n\nasync def handler(value):\n    M(name=value){mark}\n"
        );
        let files = [
            ("app/pydantic_helpers.py", OTHERS),
            ("app/models.py", &*models),
            ("app/views.py", &*views),
        ];
        check(&format!("{name}_{at}"), "EFF101", &files);
    }
}

/// Pydantic 2 runs what the class holds under the name of a validator, and version 1 the function
/// a class decorated, until a subclass decorates another for the same field.
#[test]
fn a_method_of_the_same_name_replaces_a_validator_of_pydantic_2_only() {
    const ASKS: &str = "        ask(value)\n        return value\n";
    const QUIET: &str = "        return value\n";
    let model = |base: &str, class: &str, method: &str| {
        format!("class {class}({base}):\n    name: str\n    age: int = 0\n\n{method}\n\n")
    };
    let new = |body| format!("    @field_validator(\"name\")\n    def check(cls, value):\n{body}");
    let old =
        |field, body| format!("    @v1.validator(\"{field}\")\n    def check(cls, value):\n{body}");
    let plain = |body| format!("    def check(cls, value):\n{body}");
    let over =
        |base: &str, below: &str, own: &str| model(base, "Base", below) + &model("Base", "M", own);
    let shapes = [
        (over("BaseModel", &new(ASKS), &new(QUIET)), ""),
        (over("BaseModel", &new(QUIET), &new(ASKS)), FOLLOWED),
        (over("BaseModel", &new(ASKS), &plain(QUIET)), ""),
        (over("BaseModel", &new(QUIET), &plain(ASKS)), FOLLOWED),
        (
            over("v1.BaseModel", &old("name", ASKS), &old("age", QUIET)),
            FOLLOWED,
        ),
        (
            over("v1.BaseModel", &old("name", QUIET), &old("age", ASKS)),
            FOLLOWED,
        ),
        (
            over("v1.BaseModel", &old("name", ASKS), &plain(QUIET)),
            FOLLOWED,
        ),
        (over("v1.BaseModel", &old("name", QUIET), &plain(ASKS)), ""),
        (
            over("v1.BaseModel", &old("name", ASKS), &old("name", QUIET)),
            "",
        ),
    ];
    check_models("validators_held", &shapes);
}

/// Another validator may leave out the one that waits, wherever it comes from.
#[test]
fn a_validator_beside_one_of_the_project_is_never_exact() {
    const CHECK: &str = "    @field_validator(\"name\")\n    @classmethod\n    def check(cls, value):\n        ask(value)\n        return value\n";
    const WHOLE: &str = "    @check_whole\n    @classmethod\n    def all(cls, value, handler):\n        return cls.model_construct(name=\"x\")\n";
    let shapes = [
        "",
        "    if ask:\n        _skip = skip_field\n",
        "    _skip = skip_field\n",
        WHOLE,
    ]
    .map(|beside| {
        let text = format!("class M(BaseModel):\n    name: str\n\n{beside}\n{CHECK}");
        (text, FOLLOWED)
    });
    check_models("validators_beside", &shapes);
}

/// The first parameter of a validator is the class where it is named `cls` or a `classmethod`
/// binds it, the instance of an `after` validator, and else the input.
#[test]
fn the_first_parameter_of_a_validator_is_what_pydantic_hands_it() {
    const STATIC: &str = "@staticmethod\n    def clean():";
    const PLAIN: &str = "def clean(self):";
    let shapes = [
        (
            "    @field_validator(\"name\")\n    def check(cls, value):\n        cls.clean()\n        return value\n",
            STATIC,
            FOLLOWED,
        ),
        (
            "    @field_validator(\"name\")\n    @classmethod\n    def check(klass, value):\n        klass.clean()\n        return value\n",
            STATIC,
            FOLLOWED,
        ),
        (
            "    @model_validator(mode=\"after\")\n    def check(model):\n        model.clean()\n        return model\n",
            PLAIN,
            FOLLOWED,
        ),
        (
            "    @field_validator(\"name\")\n    def check(value):\n        value.clean()\n        return value\n",
            PLAIN,
            "",
        ),
        (
            "    @validator(\"name\")\n    @staticmethod\n    def check(value):\n        value.clean()\n        return value\n",
            PLAIN,
            "",
        ),
    ]
    .map(|(check, cleaned, mark)| {
        let text = format!(
            "class M(BaseModel):\n    name: str\n\n    {cleaned}\n        ask(\"\")\n\n{check}"
        );
        (text, mark)
    });
    check_models("validators_first", &shapes);
}

/// A name the class body binds is no validator of pydantic: the method is an ordinary one.
#[test]
fn a_decorator_of_the_class_under_the_name_of_a_validator_registers_nothing() {
    const MODEL: &str = "import requests\nfrom pydantic import BaseModel, field_validator\n\n\nclass M(BaseModel):\n    name: str\n\n    @staticmethod\n    def field_validator(*names):\n        return lambda fn: fn\n\n    @field_validator(\"name\")\n    def check(self, value):\n        self.ask(value)\n        return value\n\n    def ask(self, value):\n        requests.get(value, timeout=5)\n";
    const VIEWS: &str = "from app.models import M\n\n\nasync def handler(value):\n    M(name=value)\n    M(name=value).check(value)  # heuristic EFF101\n";
    let files = [("app/models.py", MODEL), ("app/views.py", VIEWS)];
    check("validators_of_the_class", "EFF101", &files);
}

/// `pydantic.main` and `pydantic.v1` name the model class too, with the methods that validate.
#[test]
fn a_model_is_known_by_every_name_of_its_base() {
    const NEW: &str = " import field_validator as check_name";
    const OLD: &str = ".v1 import validator as check_name";
    for (at, (import, validator)) in [
        ("pydantic", NEW),
        ("pydantic.main", NEW),
        ("pydantic.v1", OLD),
        ("pydantic.v1.main", OLD),
    ]
    .into_iter()
    .enumerate()
    {
        let models = format!(
            "import requests\nfrom {import} import BaseModel\nfrom pydantic{validator}\n\n\nclass M(BaseModel):\n    name: str\n\n    @check_name(\"name\")\n    def check(cls, value):\n        requests.get(value, timeout=5)\n        return value\n"
        );
        let views = format!(
            "from app.models import M\n\n\nasync def handler(value):\n    M(name=value){FOLLOWED}\n    M.parse_obj({{\"name\": value}}){FOLLOWED}\n    M.parse_raw(value){FOLLOWED}\n"
        );
        let files = [("app/models.py", &*models), ("app/views.py", &*views)];
        check(&format!("validators_named_{at}"), "EFF101", &files);
    }
}

/// A `computed_field` makes a property of the function, and hands on what is one already. No
/// claim through it is exact.
#[test]
fn a_computed_field_is_read_as_a_property() {
    const HEAD: &str = "import functools\n\nimport requests\nfrom pydantic import BaseModel, computed_field\n\n\nclass M(BaseModel):\n    name: str\n\n";
    for (at, decorators) in [
        "@computed_field",
        "@computed_field(return_type=str)",
        "@computed_field\n    @property",
        "@computed_field\n    @functools.cached_property",
    ]
    .into_iter()
    .enumerate()
    {
        let views = format!(
            "{HEAD}    {decorators}\n    def seen(self):\n        return requests.get(self.name, timeout=5)\n\n\nasync def handler(value):\n    return M(name=value).seen{FOLLOWED}\n"
        );
        check(
            &format!("computed_{at}"),
            "EFF101",
            &[("app/views.py", &views)],
        );
    }
}
