//! Building a pydantic model runs its validators: a report through one is exact where pydantic
//! runs it for every input, and heuristic where a default, an instance or another validator may
//! leave it out (end to end, through the real binary).

mod common;

use common::{Project, check_tiers as check};

const MODELS: &str = r#"from collections.abc import Callable
from typing import Annotated, Any, Literal, Optional

import requests
from pydantic import (
    BaseModel,
    Field,
    computed_field,
    field_validator,
    model_validator,
    validator,
    root_validator,
)

Short = Annotated[str, Field(default="x")]
MODE = "after"


def ask(value):
    return requests.get("https://example.com/check", params={"q": value}, timeout=5)


def logged(validator):
    print(validator)
    return validator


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


class Kinds(BaseModel):
    kind: Literal["a", "b"] | None

    @field_validator("kind", mode="before")
    @classmethod
    def check(cls, value):
        ask(value)
        return value


class Shapes(BaseModel):
    pair: tuple[int, ...]
    load: Callable[[int], str]

    @field_validator("pair", "load")
    @classmethod
    def check(cls, value):
        ask(value)
        return value


class Quoted(BaseModel):
    user: "OfField"

    @field_validator("user")
    @classmethod
    def check(cls, value):
        ask(value)
        return value


class Owner(BaseModel):
    user: OfField
    tags: dict[str, Any] = Field(description="tags")

    @field_validator("user", mode="wrap")
    @classmethod
    def check(cls, value, handler):
        ask(value)
        return handler(value)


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


class Computed(BaseModel):
    name: str

    @computed_field
    @property
    def seen(self) -> str:
        return ask(self.name).text


class Defaulted(BaseModel):
    email: str = "x"

    @field_validator("email")
    @classmethod
    def check(cls, value):
        ask(value)
        return value


class DefaultedByField(BaseModel):
    email: str = Field("x")

    @field_validator("email")
    @classmethod
    def check(cls, value):
        ask(value)
        return value


class DefaultedByKeyword(BaseModel):
    email: str = Field(default="x")

    @field_validator("email")
    @classmethod
    def check(cls, value):
        ask(value)
        return value


class DefaultedByFactory(BaseModel):
    email: list = Field(default_factory=list)

    @field_validator("email")
    @classmethod
    def check(cls, value):
        ask(value)
        return value


class DefaultedInMetadata(BaseModel):
    email: Annotated[str, Field(default="x")]

    @field_validator("email")
    @classmethod
    def check(cls, value):
        ask(value)
        return value


class DefaultedInAnAlias(BaseModel):
    email: Short

    @field_validator("email")
    @classmethod
    def check(cls, value):
        ask(value)
        return value


class DefaultedInASubclass(OfField):
    email: str = "x"


class EachField(BaseModel):
    email: str

    @field_validator("*")
    @classmethod
    def check(cls, value):
        ask(value)
        return value


class EachItem(BaseModel):
    emails: list[str]

    @validator("emails", each_item=True)
    def check(cls, value):
        ask(value)
        return value


class ComputedMode(BaseModel):
    email: str

    @model_validator(mode=MODE)
    def check(self):
        ask(self.email)
        return self


class ComputedFieldMode(BaseModel):
    email: str

    @field_validator("email", mode=MODE)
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


class OldOptional(BaseModel):
    email: Optional[str]

    @validator("email")
    def check(cls, value):
        ask(value)
        return value


class Skipped(OfField):
    @model_validator(mode="wrap")
    @classmethod
    def cached(cls, data, handler):
        return data


class Replaced(OfField):
    @field_validator("email", mode="plain")
    @classmethod
    def as_text(cls, value):
        return str(value)


class BesideAnother(OfField):
    name: str

    @field_validator("name", mode="plain")
    @classmethod
    def as_text(cls, value):
        return str(value)


class Decorated(BaseModel):
    email: str

    @logged
    @field_validator("email")
    @classmethod
    def check(cls, value):
        ask(value)
        return value


class OnOnePath(BaseModel):
    email: str

    if MODE:

        @field_validator("email")
        @classmethod
        def check(cls, value):
            ask(value)
            return value


class Removed(OfField):
    check = None


class OwnInit(OfField):
    def __init__(self, email):
        self.email = email


class OwnNew(OfField):
    def __new__(cls, email):
        return object.__new__(cls)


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

#[test]
fn a_validator_that_runs_for_every_input_is_followed() {
    const USES: &str = r#"from app import models
from app.models import *


async def built(value):
    After(email=value)  # exact EFF101
    Before(email=value)  # exact EFF101
    Root(email=value)  # exact EFF101
    OfField(email=value)  # exact EFF101
    models.OfField(email=value)  # exact EFF101
    OfOldField(name=value, mail=value)  # exact EFF101
    Kinds(kind=value)  # exact EFF101
    Shapes(pair=value, load=value)  # exact EFF101
    Owner(user=value, tags={})  # exact EFF101
    Derived(email=value)  # exact EFF101
    Mixed(name=value)  # exact EFF101
    Wrapped(name=value)  # exact EFF101
    BesideAnother(email=value, name=value)  # exact EFF101


async def one_report_for_two(value):
    Twice(email=value)  # exact EFF101


async def validated(text, data: dict):
    OfField.model_validate_json(text)  # exact EFF101
    OfField.model_validate_strings({"email": text})  # exact EFF101
    OfField.model_validate({"email": text})  # exact EFF101
    OfField.model_validate(data)  # exact EFF101
    OfField.model_validate(obj=dict(email=text))  # exact EFF101
    OfField.model_validate(dict)  # heuristic EFF101
    OfField.parse_obj({"email": text})  # exact EFF101
    OfField.parse_raw(text)  # exact EFF101


async def an_instance_runs_the_after_validators(value):
    After.model_validate(value)  # exact EFF101


async def read(value):
    model = Computed(name=value)
    return model.seen  # exact EFF101
"#;
    check(
        "validators_run",
        "EFF101",
        &[("app/models.py", MODELS), ("app/views.py", USES)],
    );
}

#[test]
fn a_validator_an_input_may_leave_out_is_heuristic() {
    const USES: &str = r#"from app.models import *
from app.models import OfOldField


async def perhaps_an_instance(value):
    OfField.model_validate(value)  # heuristic EFF101
    Before.parse_obj(value)  # heuristic EFF101
    Mixed.model_validate(value)  # heuristic EFF101
    OfField.parse_raw(value, allow_pickle=True)  # heuristic EFF101
    OfField.model_validate(**value)  # heuristic EFF101


async def defaults(value):
    Defaulted(email=value)  # heuristic EFF101
    DefaultedByField(email=value)  # heuristic EFF101
    DefaultedByKeyword(email=value)  # heuristic EFF101
    DefaultedByFactory(email=value)  # heuristic EFF101
    DefaultedInMetadata(email=value)  # heuristic EFF101
    DefaultedInAnAlias(email=value)  # heuristic EFF101
    DefaultedInASubclass(email=value)  # heuristic EFF101
    OldOptional(email=value)  # heuristic EFF101


async def unread(value):
    EachField(email=value)  # heuristic EFF101
    EachItem(emails=value)  # heuristic EFF101
    ComputedMode(email=value)  # heuristic EFF101
    ComputedFieldMode(email=value)  # heuristic EFF101
    ComputedName(email=value)  # heuristic EFF101
    OnOnePath(email=value)  # heuristic EFF101
    Decorated(email=value)  # heuristic EFF101
    Quoted(user=value)  # heuristic EFF101


async def beside_another(value):
    Skipped(email=value)  # heuristic EFF101
    Replaced(email=value)  # heuristic EFF101


async def of_a_class_the_code_does_not_name(kind: type[OfOldField], value):
    kind(name=value, mail=value)  # heuristic EFF101
    kind.model_validate_json(value)  # heuristic EFF101
"#;
    check(
        "validators_open",
        "EFF101",
        &[("app/models.py", MODELS), ("app/views.py", USES)],
    );
}

/// The models of pydantic 2 run none of the validators of `pydantic.v1`.
#[test]
fn a_model_runs_the_validators_of_its_own_version() {
    const VERSIONS: &str = r#"import requests
from pydantic import BaseModel, v1
from pydantic.v1.class_validators import validator


def ask(value):
    return requests.get("https://example.com/check", params={"q": value}, timeout=5)


class Old(v1.BaseModel):
    email: str

    @v1.validator("email")
    def check(cls, value):
        ask(value)
        return value


class HalfMoved(BaseModel):
    email: str

    @validator("email")
    def check(cls, value):
        ask(value)
        return value


async def built(value):
    Old(email=value)  # exact EFF101
    HalfMoved(email=value)  # heuristic EFF101
"#;
    check(
        "validators_versions",
        "EFF101",
        &[("app/models.py", VERSIONS)],
    );
}

/// `cls` may be a subclass, which may give the field a default.
#[test]
fn a_class_method_building_its_own_class_is_heuristic() {
    const ACCOUNT: &str = r#"from app.models import OfField


class Account(OfField):
    @classmethod
    async def make(cls, value):
        return cls(email=value)  # heuristic EFF101

    @classmethod
    async def parse(cls, value):
        return cls.model_validate_json(value)  # heuristic EFF101
"#;
    check(
        "validators_cls",
        "EFF101",
        &[("app/models.py", MODELS), ("app/account.py", ACCOUNT)],
    );
}

#[test]
fn a_call_that_runs_no_validator_adds_no_report() {
    const USES: &str = r#"import asyncio

from app.models import *


async def handler(value, user: OfField):
    OfField.model_construct(email=value)
    user.model_copy()
    user.model_dump()
    Removed(email=value)
    OwnInit(value)
    await asyncio.to_thread(OfField, email=value)
    await asyncio.to_thread(OfField.model_validate, value)
"#;
    check(
        "validators_none",
        "EFF101",
        &[("app/models.py", MODELS), ("app/views.py", USES)],
    );
}

/// Which class `super()` builds is the caller's: heki adds no validators of it.
#[test]
fn a_validation_through_super_is_not_followed() {
    const ACCOUNT: &str = r#"from app.models import OfField


class Account(OfField):
    @classmethod
    async def load(cls, value):
        return super().model_validate_json(value)
"#;
    check(
        "validators_super",
        "EFF101",
        &[("app/models.py", MODELS), ("app/account.py", ACCOUNT)],
    );
}

/// More validators than heki follows for one class are none.
#[test]
fn a_model_with_more_validators_than_heki_follows_has_none() {
    let models = |count: usize| {
        let mut text = String::from(
            "import requests\nfrom pydantic import BaseModel, model_validator\n\n\nclass Many(BaseModel):\n    name: str\n",
        );
        for i in 0..count {
            text += &format!(
                "\n    @model_validator(mode=\"after\")\n    def check_{i}(self):\n        requests.get(self.name, timeout=5)\n        return self\n"
            );
        }
        text
    };
    let uses = |mark: &str| {
        format!(
            "from app.models import Many\n\n\nasync def handler(name):\n    Many(name=name){mark}\n"
        )
    };
    for (count, mark) in [(64, "  # exact EFF101"), (65, "")] {
        let files = [
            ("app/models.py", &*models(count)),
            ("app/views.py", &*uses(mark)),
        ];
        check(&format!("validators_{count}"), "EFF101", &files);
    }
}

/// A contract against an effect sees what a validator does.
#[test]
fn a_contract_sees_the_calls_of_a_validator() {
    let p = Project::new("validators_contract");
    p.write("app/__init__.py", "");
    p.write("app/models.py", MODELS);
    p.write(
        "app/core.py",
        "from app.models import OfField\n\n\ndef load(value):\n    return OfField(email=value)\n",
    );
    p.write(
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

/// An `after` validator writes the model being built, as an `__init__` does: that is no write of
/// an object other code holds. A write of another object is.
#[test]
fn a_validator_writing_the_new_model_crosses_no_write_boundary() {
    const NORMALIZED: &str = r#"from pydantic import BaseModel, model_validator


class Seen:
    count: int = 0


SEEN = Seen()


class Model(BaseModel):
    email: str

    @model_validator(mode="after")
    def normalize(self):
        self.email = self.email.strip()
        return self


class Counted(BaseModel):
    email: str

    @model_validator(mode="after")
    def count(self):
        SEEN.count += 1
        return self
"#;
    const CORE: &str = r#"from app.models import Counted, Model


def build(value):
    return Model(email=value)


def load(value):
    return Model.model_validate({"email": value})


def again(model):
    return Model.model_validate(model)


def count(value):
    return Counted(email=value)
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
    let at: Vec<_> = found.iter().map(|d| (&d["path"], &d["line"])).collect();
    // The model handed to `again` is the one the caller holds.
    assert_eq!(
        at,
        [
            (&"app/core.py".into(), &13.into()),
            (&"app/core.py".into(), &17.into())
        ],
        "{stdout}{stderr}"
    );
}

/// The body of a model `M` in a module of its own, and the tier of the report on `M(name=value)`.
fn check_models(name: &str, shapes: &[(&str, &str)]) {
    const HEAD: &str = r#"from typing import Annotated, ClassVar, Final

import requests
from pydantic import BaseModel, Field, field_validator, model_validator, v1, validator


def ask(value):
    return requests.get("https://example.com/check", params={"q": value}, timeout=5)


def skip(cls, value, handler):
    return "x"


"#;
    for (at, (text, tier)) in shapes.iter().enumerate() {
        let models = format!("{HEAD}{text}");
        let views = format!(
            "from app.models import M\n\n\nasync def handler(value):\n    M(name=value){tier}\n"
        );
        let files = [("app/models.py", &*models), ("app/views.py", &*views)];
        check(&format!("{name}_{at}"), "EFF101", &files);
    }
}

const EXACT: &str = "  # exact EFF101";
const HEURISTIC: &str = "  # heuristic EFF101";

/// Pydantic looks for a validator under the name of the method, so a decorator above, and an
/// override without a decorator, decide what runs.
#[test]
fn a_validator_is_what_the_class_holds_under_its_name() {
    const BASE: &str = "class Base(BaseModel):\n    name: str\n\n    @field_validator(\"name\")\n    @classmethod\n    def check(cls, value):\n        ask(value)\n        return value\n\n\n";
    const OLD: &str = "class Base(v1.BaseModel):\n    name: str\n\n    @v1.validator(\"name\")\n    def check(cls, value):\n        ask(value)\n        return value\n\n\n";
    const QUIET: &str = "class Base(BaseModel):\n    name: str\n\n    @model_validator(mode=\"wrap\")\n    @classmethod\n    def cached(cls, value, handler):\n        return handler(value)\n\n\n";
    const AFTER: &str = "    @model_validator(mode=\"after\")\n    def check(self):\n        ask(self.name)\n        return self\n";
    let over = |base: &str, body: &str| format!("{base}class M(Base):\n{body}");
    let own = |body: &str| format!("class M(BaseModel):\n    name: str\n\n{body}");
    let cached = |decorator: &str| {
        format!(
            "    @{decorator}\n    @classmethod\n    def cached(cls, value, handler=None):\n        return value\n"
        )
    };
    let shapes = [
        (own(AFTER), EXACT),
        (
            own(&AFTER.replace("    @model", "    @classmethod\n    @model")),
            HEURISTIC,
        ),
        (
            own(&AFTER.replace("    @model", "    @staticmethod\n    @model")),
            HEURISTIC,
        ),
        // Pydantic 2 runs the override, whose body asks nothing or asks itself, and version 1
        // the function its decorator was given.
        (
            over(
                BASE,
                "    @classmethod\n    def check(cls, value):\n        return value\n",
            ),
            "",
        ),
        (
            over(
                BASE,
                "    @classmethod\n    def check(cls, value):\n        ask(value)\n        return value\n",
            ),
            HEURISTIC,
        ),
        (
            over(OLD, "    def check(cls, value):\n        return value\n"),
            HEURISTIC,
        ),
        (
            format!(
                "{BASE}class Mid(Base):\n    def check(cls, value):\n        ask(value)\n\n\nclass M(Mid):\n    pass\n"
            ),
            HEURISTIC,
        ),
        // The override of another validator may skip this one.
        (
            over(
                QUIET,
                &format!(
                    "    @classmethod\n    def cached(cls, value, handler):\n        return value\n\n{AFTER}"
                ),
            ),
            HEURISTIC,
        ),
        // Pydantic keeps the validators of a model and those of its fields apart, each by name.
        (
            over(
                QUIET,
                &format!("{}\n{AFTER}", cached("model_validator(mode=\"wrap\")")),
            ),
            HEURISTIC,
        ),
        (
            over(
                QUIET,
                &format!("{}\n{AFTER}", cached("model_validator(mode=\"before\")")),
            ),
            EXACT,
        ),
        (
            over(
                QUIET,
                &format!(
                    "{}\n{AFTER}",
                    cached("field_validator(\"other\", mode=\"wrap\", check_fields=False)")
                ),
            ),
            HEURISTIC,
        ),
        // The base's validator may be one of a field, whatever its name is.
        (
            format!(
                "{}\n    @field_validator(*[\"name\"], mode=\"plain\")\n    @classmethod\n    def cached(cls, value):\n        return value\n\n\nclass M(Base):\n{}",
                BASE.trim_end(),
                cached("model_validator(mode=\"before\")")
            ),
            HEURISTIC,
        ),
        // Version 1 prefers the validator of every field to one of a named field.
        (
            "class Base(v1.BaseModel):\n    name: str\n\n    @v1.validator(\"*\", pre=True)\n    def check(cls, value):\n        return value\n\n\nclass M(Base):\n    name: str\n\n    @v1.validator(\"name\")\n    def check(cls, value):\n        ask(value)\n        return value\n".to_owned(),
            HEURISTIC,
        ),
        // A validator the body binds itself may skip the others.
        (
            own(&format!(
                "    _skip = field_validator(\"name\", mode=\"wrap\")(skip)\n\n{AFTER}"
            )),
            HEURISTIC,
        ),
        (
            format!(
                "class Base(BaseModel):\n    _skip = field_validator(\"name\", mode=\"wrap\")(skip)\n\n\nclass M(Base):\n    name: str\n\n{AFTER}"
            ),
            HEURISTIC,
        ),
    ];
    let shapes: Vec<(&str, &str)> = shapes.iter().map(|(text, tier)| (&**text, *tier)).collect();
    check_models("validators_held", &shapes);
}

/// What takes part in the validation of a class before pydantic's base may change it.
#[test]
fn a_class_with_a_validation_of_its_own_is_heuristic() {
    const CHECK: &str = "    @field_validator(\"name\")\n    @classmethod\n    def check(cls, value):\n        ask(value)\n        return value\n";
    let model = |head: &str, body: &str| format!("{head}:\n    name: str\n\n{body}\n{CHECK}");
    let hook = |name: &str| {
        model(
            "class M(BaseModel)",
            &format!("    @classmethod\n    def {name}(cls, value):\n        return value\n"),
        )
    };
    let shapes = [
        (model("class M(BaseModel)", ""), EXACT),
        (hook("model_validate"), HEURISTIC),
        (hook("parse_obj"), HEURISTIC),
        (hook("validate"), HEURISTIC),
        (hook("__get_validators__"), HEURISTIC),
        (
            format!(
                "class Meta(type(BaseModel)):\n    def __call__(cls, **values):\n        return None\n\n\n{}",
                model("class M(BaseModel, metaclass=Meta)", "")
            ),
            HEURISTIC,
        ),
    ];
    let shapes: Vec<(&str, &str)> = shapes.iter().map(|(text, tier)| (&**text, *tier)).collect();
    check_models("validators_own", &shapes);
}

/// An input may leave out a field with a default, and a name that is no field.
#[test]
fn a_validator_of_a_name_that_is_no_required_field_is_heuristic() {
    let model = |field: &str, on: &str| {
        format!(
            "class M(BaseModel):\n    name: str = \"\"\n    {field}\n\n    @field_validator({on}, check_fields=False)\n    @classmethod\n    def check(cls, value):\n        ask(value)\n        return value\n"
        )
    };
    let two = |fields: &str| {
        format!(
            "{}\n    @field_validator({fields})\n    @classmethod\n    def also(cls, value):\n        return value\n",
            model("mail: str", "\"mail\", \"mail\"")
        )
    };
    let shapes = [
        (model("mail: str", "\"mail\""), EXACT),
        (model("mail: str", "\"name\", \"mail\", \"mail\""), EXACT),
        (model("mail: ClassVar[str]", "\"mail\""), HEURISTIC),
        (model("mail: ClassVar", "\"mail\""), HEURISTIC),
        (model("mail: Final", "\"mail\""), HEURISTIC),
        (model("_mail: str", "\"_mail\""), HEURISTIC),
        (two("\"name\""), EXACT),
        (
            format!(
                "from pydantic_core import PydanticOmit\n\n\n{}",
                model("mail: str", "\"mail\"").replace(
                    "        ask(value)\n",
                    "        if not value:\n            raise PydanticOmit()\n        ask(value)\n"
                )
            ),
            HEURISTIC,
        ),
        // Another validator of the field may leave it out.
        (two("\"mail\""), HEURISTIC),
        (two("\"*\""), HEURISTIC),
    ];
    let shapes: Vec<(&str, &str)> = shapes.iter().map(|(text, tier)| (&**text, *tier)).collect();
    check_models("validators_fields", &shapes);
}

/// A decorator or a call of the project in the class body may make a validator that skips the
/// others. What pydantic and the standard library offer beside its validators makes none.
#[test]
fn a_validator_made_by_the_project_leaves_the_others_heuristic() {
    const CHECK: &str = "    @field_validator(\"name\")\n    @classmethod\n    def check(cls, value):\n        ask(value)\n        return value\n";
    const WHOLE: &str = "    @whole\n    @classmethod\n    def all(cls, value, handler):\n        return cls.model_construct(name=\"x\")\n";
    const PLAIN: &str = r#"    model_config = ConfigDict(frozen=False)
    made: float = Field(default_factory=time.time)
    _seen: list = PrivateAttr(default_factory=list)

    @property
    def tag(self):
        return self._seen

    @tag.setter
    def tag(self, value):
        self._seen = value

    @functools.cached_property
    def size(self):
        return len(self.name)

    @computed_field
    @property
    def upper(self) -> str:
        return self.name.upper()

    @field_serializer("name")
    def written(self, value):
        return value
"#;
    let model = |head: &str, body: &str| {
        format!(
            "import functools\nimport time\n\nfrom pydantic import ConfigDict, PrivateAttr, computed_field, field_serializer\n\n{head}\n\nclass M(BaseModel):\n    name: str\n{body}\n{CHECK}"
        )
    };
    let applied = |decorator: &str| WHOLE.replace("whole", decorator);
    let shapes = [
        (model("", PLAIN), EXACT),
        (
            model("whole = model_validator(mode=\"wrap\")\n", WHOLE),
            HEURISTIC,
        ),
        (
            model(
                "def whole(fn):\n    return model_validator(mode=\"wrap\")(fn)\n",
                WHOLE,
            ),
            HEURISTIC,
        ),
        (
            model(
                "",
                &applied("functools.partial(model_validator, mode=\"wrap\")()"),
            ),
            HEURISTIC,
        ),
        (
            model(
                "def made(name):\n    return field_validator(name, mode=\"wrap\")(skip)\n",
                "    _skip = made(\"name\")\n",
            ),
            HEURISTIC,
        ),
        (
            model(
                "made = field_validator(\"name\", mode=\"wrap\")(skip)\n",
                "    _skip = made\n",
            ),
            HEURISTIC,
        ),
    ];
    let shapes: Vec<(&str, &str)> = shapes.iter().map(|(text, tier)| (&**text, *tier)).collect();
    check_models("validators_made", &shapes);

    // The module of the subclass names nothing of pydantic.
    let base = format!(
        "import requests\nfrom pydantic import BaseModel, field_validator\n\n\nclass Base(BaseModel):\n    name: str\n\n{}",
        CHECK.replace(
            "ask(value)",
            "requests.get(\"https://example.com/check\", timeout=5)"
        )
    );
    let views = format!(
        "from app.base import Base\nfrom app.made import LIMIT, applied, whole\n\n\nclass Kept(Base):\n    size: int = LIMIT\n\n\nclass M(Base):\n{WHOLE}\n\nclass Bound(Base):\n    _skip = applied\n\n\nasync def handler(value):\n    Kept(name=value){EXACT}\n    M(name=value){HEURISTIC}\n    Bound(name=value){HEURISTIC}\n"
    );
    let files = [
        ("app/base.py", &*base),
        (
            "app/made.py",
            "from pydantic import field_validator, model_validator\n\nLIMIT = 3\nwhole = model_validator(mode=\"wrap\")\napplied = field_validator(\"name\", mode=\"wrap\")(print)\n",
        ),
        ("app/views.py", &*views),
    ];
    check("validators_made_elsewhere", "EFF101", &files);
}

/// The first parameter of a validator is the class where it is named `cls` or a `classmethod`
/// binds it (not in version 1), the instance of an `after` validator, and else the input.
#[test]
fn the_first_parameter_of_a_validator_is_what_pydantic_hands_it() {
    let model = |validator: &str, cleaned: &str| {
        format!(
            "class M(BaseModel):\n    name: str\n\n    {cleaned}\n        ask(\"\")\n\n{validator}"
        )
    };
    const STATIC: &str = "@staticmethod\n    def clean():";
    const PLAIN: &str = "def clean(self):";
    let shapes = [
        (
            model(
                "    @field_validator(\"name\")\n    def check(cls, value):\n        cls.clean()\n        return value\n",
                STATIC,
            ),
            EXACT,
        ),
        (
            model(
                "    @field_validator(\"name\")\n    @classmethod\n    def check(klass, value):\n        klass.clean()\n        return value\n",
                STATIC,
            ),
            EXACT,
        ),
        (
            model(
                "    @model_validator(mode=\"after\")\n    def check(model):\n        model.clean()\n        return model\n",
                PLAIN,
            ),
            EXACT,
        ),
        (
            model(
                "    @field_validator(\"name\")\n    def check(value):\n        value.clean()\n        return value\n",
                PLAIN,
            ),
            "",
        ),
        (
            model(
                "    @validator(\"name\")\n    @classmethod\n    def check(value):\n        value.clean()\n        return value\n",
                STATIC,
            ),
            "",
        ),
    ];
    let shapes: Vec<(&str, &str)> = shapes.iter().map(|(text, tier)| (&**text, *tier)).collect();
    check_models("validators_first", &shapes);
}

/// `pydantic.main` and `pydantic.v1` name the model class too, with the methods that validate.
#[test]
fn a_model_is_known_by_every_name_of_its_base() {
    let models = |import: &str, validator: &str| {
        format!(
            "import requests\nfrom {import} import BaseModel\nfrom pydantic{validator}\n\n\nclass M(BaseModel):\n    name: str\n\n    @check_name(\"name\")\n    def check(cls, value):\n        requests.get(value, timeout=5)\n        return value\n"
        )
    };
    const NEW: &str = " import field_validator as check_name";
    const OLD: &str = ".v1 import validator as check_name";
    const NEW_CALLS: &str = "    M.model_validate_json(value)  # exact EFF101\n    M.model_validate({\"name\": value})  # exact EFF101\n    M.model_validate(value)  # heuristic EFF101\n";
    for (at, (import, validator, calls)) in [
        ("pydantic", NEW, NEW_CALLS),
        ("pydantic.main", NEW, NEW_CALLS),
        ("pydantic.v1", OLD, ""),
        ("pydantic.v1.main", OLD, ""),
    ]
    .into_iter()
    .enumerate()
    {
        let views = format!(
            "from app.models import M\n\n\nasync def handler(value):\n    M(name=value)  # exact EFF101\n    M.parse_obj({{\"name\": value}})  # exact EFF101\n    M.parse_raw(value)  # exact EFF101\n{calls}"
        );
        let models = models(import, validator);
        let files = [("app/models.py", &*models), ("app/views.py", &*views)];
        check(&format!("validators_named_{at}"), "EFF101", &files);
    }
}

/// A `computed_field` makes a property of the function, and hands on what is one already.
#[test]
fn a_computed_field_is_read_as_a_property() {
    const HEAD: &str = "import functools\n\nimport requests\nfrom pydantic import BaseModel, computed_field\n\n\nclass M(BaseModel):\n    name: str\n\n";
    for (at, (decorators, tier)) in [
        ("@computed_field", "exact"),
        ("@computed_field(return_type=str)", "exact"),
        ("@computed_field\n    @property", "exact"),
        (
            "@computed_field\n    @functools.cached_property",
            "heuristic",
        ),
        ("@computed_field\n    @classmethod", ""),
    ]
    .into_iter()
    .enumerate()
    {
        let mark = match tier {
            "" => String::new(),
            _ => format!("  # {tier} EFF101"),
        };
        let views = format!(
            "{HEAD}    {decorators}\n    def seen(self):\n        return requests.get(self.name, timeout=5)\n\n\nasync def handler(value):\n    return M(name=value).seen{mark}\n"
        );
        check(
            &format!("computed_{at}"),
            "EFF101",
            &[("app/views.py", &views)],
        );
    }
}
