//! `DATA104` (`invalid-regex-pattern`) end to end: a pydantic field's `pattern` literal that the
//! Rust `regex` engine refuses. Each arm through the binary: `Field`, `StringConstraints` in an
//! annotation, `pydantic.Field` through a module import and `constr`; the engine chosen by the
//! model's merged configuration (a `ConfigDict` call, a dict display, a class keyword, a nested
//! `Config` class, a base in another module, `typing.Generic` along the MRO); the
//! `config-unread` cause (a base heki cannot read, a library base, a `Config` class with a base,
//! a `Config` bound to a call heki does not read, unpacked keywords, a keyword that is no
//! literal); and what is not reported (a pattern the engine reads, `python-re`, an unknown
//! engine, no model, a name the class body binds, a callee the catalog does not list, a callee no import binds).
//! Several bases merge in pydantic's order, a later base overriding an earlier one, and a
//! standard library base carries no configuration.

mod common;

use common::Project;
use serde_json::Value;

const BASE: &str = r#"from pydantic import BaseModel, ConfigDict


class PythonBase(BaseModel):
    model_config = ConfigDict(regex_engine="python-re")


def make():
    return {}


class Unread(BaseModel):
    model_config = make()


def helper(pattern):
    return pattern
"#;

const MODELS: &str = r#"from __future__ import annotations

from abc import ABC
from typing import Annotated, ClassVar, Generic, TypeVar

import pydantic
from mixins import Tagged
from pydantic import BaseModel, ConfigDict, Field, StringConstraints, constr
from sqlmodel import SQLModel

from pkg.base import PythonBase, Unread, helper, make

T = TypeVar("T")
ENGINE = "rust-regex"
opts = {}


class Release(BaseModel):
    tag: str = Field(pattern=r"^(?!draft-)")
    name: Annotated[str, StringConstraints(pattern=r"^(\w)\1$")]
    word: str = Field(pattern=r"^\p{L}+$")
    code: str = pydantic.Field(pattern="(a")
    short: constr(pattern=r"\y")
    other: str = Field(description="pattern")
    passed: str = helper(pattern="(")
    kept: ClassVar[object] = Field(pattern=r"(?=kept)")


class ReleasePython(BaseModel):
    model_config = ConfigDict(regex_engine="python-re")

    tag: str = Field(pattern=r"^(?!draft-)")


class Child(PythonBase):
    tag: str = Field(pattern=r"^(?!a)")


class Rust(PythonBase, regex_engine="rust-regex"):
    tag: str = Field(pattern=r"^(?!b)")


class Display(BaseModel):
    model_config = {"regex_engine": "rust-regex", "frozen": True}

    tag: str = Field(pattern=r"^(?!c)")


class Perl(BaseModel):
    model_config = ConfigDict(regex_engine="perl")

    tag: str = Field(pattern=r"^(?!d)")


class Mixin(Generic[T]):
    pass


class Mixed(Mixin[int], BaseModel):
    tag: str = Field(pattern=r"^(?!e)")


class FromUnread(Unread):
    tag: str = Field(pattern=r"^(?!f)")


class Table(SQLModel):
    tag: str = Field(pattern=r"^(?!g)")


class Legacy(BaseModel):
    class Config:
        frozen = True

    tag: str = Field(pattern=r"^(?!h)")


class LegacyPython(BaseModel):
    class Config:
        regex_engine = "python-re"

    tag: str = Field(pattern=r"^(?!n)")


class SharedConfig:
    regex_engine = "python-re"


class LegacyShared(BaseModel):
    class Config(SharedConfig):
        frozen = True

    tag: str = Field(pattern=r"^(?!o)")


class Made(BaseModel):
    Config = make()

    tag: str = Field(pattern=r"^(?!p)")


class Keywords(BaseModel, **opts):
    tag: str = Field(pattern=r"^(?!i)")


class Named(BaseModel, regex_engine=ENGINE):
    tag: str = Field(pattern=r"^(?!j)")


class Plain:
    tag: str = Field(pattern=r"^(?!k)")


class Unimported(BaseModel):
    tag: str = unknown_field(pattern=r"^(?!m)")


class Rebound(BaseModel):
    Field = staticmethod(helper)

    tag: str = Field(pattern=r"^(?!l)")


class RustBase(BaseModel):
    model_config = ConfigDict(regex_engine="rust-regex")


class LaterPython(RustBase, PythonBase):
    tag: str = Field(pattern=r"^(?!q)")


class LaterRust(PythonBase, RustBase):
    tag: str = Field(pattern=r"^(?!r)")


class InheritsRust(RustBase):
    pass


class DeepPython(InheritsRust, PythonBase):
    tag: str = Field(pattern=r"^(?!s)")


class InheritsPython(PythonBase):
    pass


class DiamondRust(InheritsPython, RustBase):
    tag: str = Field(pattern=r"^(?!t)")


class NoEngine(BaseModel):
    model_config = ConfigDict(frozen=True)


class KeepsPython(PythonBase, NoEngine):
    tag: str = Field(pattern=r"^(?!u)")


class Abstract(BaseModel, ABC):
    tag: str = Field(pattern=r"^(?!v)")


class AfterLibrary(BaseModel, Tagged):
    tag: str = Field(pattern=r"^(?!w)")
"#;

fn project() -> Project {
    let p = Project::new("data104");
    p.write("pkg/__init__.py", "")
        .write("pkg/base.py", BASE)
        .write("pkg/models.py", MODELS);
    p
}

/// Each `DATA104` report as `line [premise: cause, ...]` (`heki dump-open-premises`).
fn open_premises(p: &Project) -> Vec<String> {
    let (code, stdout, stderr) = p.heki(&["dump-open-premises", "--select", "DATA104", "."]);
    assert_eq!(code, 0, "{stderr}");
    let out: Value = serde_json::from_str(&stdout).unwrap();
    (out["reports"].as_array().unwrap().iter())
        .map(|r| {
            let open: Vec<String> = (r["open_premises"].as_array().unwrap().iter())
                .map(|o| {
                    format!(
                        "{}: {}",
                        o["premise"].as_str().unwrap(),
                        o["cause"].as_str().unwrap()
                    )
                })
                .collect();
            format!(
                "{}:{} [{}]",
                r["path"].as_str().unwrap(),
                r["line"],
                open.join(", ")
            )
        })
        .collect()
}

/// The line of `MODELS` holding `needle`.
fn line_of(needle: &str) -> usize {
    MODELS.lines().position(|l| l.contains(needle)).unwrap() + 1
}

#[test]
fn reports_patterns_the_default_engine_refuses() {
    let p = project();
    let established = [
        r"(?!draft-)",
        r"\1$",
        "\"(a\"",
        r"\y",
        "(?!b)",
        "(?!c)",
        "(?!e)",
        "(?!h)",
        "(?!r)",
        "(?!t)",
        "(?!v)",
    ];
    let unread = [
        "(?!f)", "(?!g)", "(?!i)", "(?!j)", "(?!o)", "(?!p)", "(?!w)",
    ];
    let mut expected: Vec<(usize, String)> = (established.iter())
        .map(|n| (line_of(n), format!("pkg/models.py:{} []", line_of(n))))
        .chain(unread.iter().map(|n| {
            let at = line_of(n);
            (
                at,
                format!("pkg/models.py:{at} [Default engine: config-unread]"),
            )
        }))
        .collect();
    expected.sort();
    let expected: Vec<String> = expected.into_iter().map(|(_, s)| s).collect();
    let mut found = open_premises(&p);
    found.sort_by_key(|r| {
        r.split([':', ' '])
            .nth(1)
            .unwrap()
            .parse::<usize>()
            .unwrap()
    });
    assert_eq!(found, expected);
    let (code, stdout, stderr) = p.check(&["--select", "DATA104"]);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    assert!(
        stdout.contains(
            "the pattern `^(?!draft-)` passed to `pydantic.Field` does not compile in pydantic's \
             default regex engine (Rust's `regex` crate): look-around, including look-ahead and \
             look-behind, is not supported; building the model `Release` raises `SchemaError`"
        ),
        "{stdout}"
    );
}

#[test]
fn not_selected_reports_nothing() {
    let p = project();
    let (_, stdout, _) = p.check(&["--output-format", "json"]);
    let found: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    assert!(
        found.iter().all(|d| d["rule_code"] != "DATA104"),
        "{stdout}"
    );
}

const MIXINS: &str = r#"from abc import ABC
from typing import ClassVar

from pydantic import BaseModel, ConfigDict, Field
from mixins import Tagged


def make():
    return {}


class StrictMixin:
    model_config = ConfigDict(strict=True)


class PythonMixin:
    model_config = ConfigDict(regex_engine="python-re")


class Combined(StrictMixin, PythonMixin):
    pass


class Reversed(PythonMixin, StrictMixin):
    pass


class Empty(ABC):
    pass


class Opaque:
    model_config = make()


class FromLibrary(Tagged):
    pass


class ShadowedByLibrary(Tagged, PythonMixin):
    pass


class StrictModel(BaseModel):
    model_config = ConfigDict(strict=True)


class PythonModel(BaseModel):
    model_config = ConfigDict(regex_engine="python-re")


class MergedModels(StrictModel, PythonModel):
    pass


class Issue(Combined, BaseModel):
    tag: str = Field(pattern=r"^(?!a)")


class ReversedMixin(Reversed, BaseModel):
    tag: str = Field(pattern=r"^(?!b)")


class OnlyPython(PythonMixin, BaseModel):
    tag: str = Field(pattern=r"^(?!c)")


class NoConfig(Empty, BaseModel):
    tag: str = Field(pattern=r"^(?!d)")


class OpaqueMixin(Opaque, BaseModel):
    tag: str = Field(pattern=r"^(?!e)")


class LibraryMixin(FromLibrary, BaseModel):
    tag: str = Field(pattern=r"^(?!f)")


class LibraryFirst(ShadowedByLibrary, BaseModel):
    tag: str = Field(pattern=r"^(?!g)")


class ModelBases(MergedModels):
    tag: str = Field(pattern=r"^(?!h)")


class MixedBases(Combined, PythonModel):
    tag: str = Field(pattern=r"^(?!i)")


class AnnotatedOnly(PythonMixin):
    model_config: dict


class SetOnInstance(PythonMixin):
    def __init__(self):
        self.model_config = {}


class AnnotatedMixin(AnnotatedOnly, BaseModel):
    tag: str = Field(pattern=r"^(?!j)")


class InstanceMixin(SetOnInstance, BaseModel):
    tag: str = Field(pattern=r"^(?!k)")


class AnnotatedPython:
    model_config: ClassVar[ConfigDict] = ConfigDict(regex_engine="python-re")


class AnnotatedValue(AnnotatedPython, BaseModel):
    tag: str = Field(pattern=r"^(?!l)")
"#;

/// Pydantic reads a plain base's `model_config` as an attribute: the first class along the
/// base's own MRO whose body binds it (an annotation alone or a store on `self` binds none), its
/// bases not merged. A model base merges its bases' settings.
#[test]
fn a_plain_base_gives_the_configuration_its_attribute_lookup_finds() {
    let p = Project::new("data104_mixins");
    p.write("m.py", MIXINS);
    let line_of = |needle: &str| MIXINS.lines().position(|l| l.contains(needle)).unwrap() + 1;
    let found = open_premises(&p);
    let reported = |n: &str, cause: &str| format!("m.py:{} [{cause}]", line_of(n));
    let mut expected = vec![
        reported("(?!a)", ""),
        reported("(?!d)", ""),
        reported("(?!e)", "Default engine: config-unread"),
        reported("(?!f)", "Default engine: config-unread"),
        reported("(?!g)", "Default engine: config-unread"),
    ];
    expected.sort();
    let mut found = found;
    found.sort();
    assert_eq!(found, expected);
}
