//! Library calls that build an instance of a project class without naming the class, end to
//! end through the real binary: `copy.copy` and `copy.deepcopy`, `dataclasses.replace` and
//! `copy.replace`, and the builders of a pydantic model make an instance of their argument's or
//! receiver's class, so a `call-owners` class target counts each as a construction of it.

mod common;

use common::Project;
use serde_json::Value;

type Report = (String, u64, u64, String, String);

/// `(path, line, column, code, message)` of every report of `p`, sorted.
fn reports(p: &Project) -> Vec<Report> {
    let (code, stdout, stderr) = p.check(&["--output-format", "json"]);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let mut out: Vec<Report> = diags
        .iter()
        .map(|d| {
            (
                d["path"].as_str().unwrap().replace('\\', "/"),
                d["line"].as_u64().unwrap(),
                d["column"].as_u64().unwrap(),
                d["rule_code"].as_str().unwrap().to_owned(),
                d["message"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    out.sort();
    out
}

/// The `MUT204` report of `func` constructing `target` outside the call owners of `contract`.
fn built(
    path: &str,
    (line, column): (u64, u64),
    func: &str,
    target: &str,
    contract: &str,
) -> Report {
    (
        path.to_owned(),
        line,
        column,
        "MUT204".to_owned(),
        format!("`{func}` constructs `{target}` outside the call owners of `{contract}`"),
    )
}

/// A project of `files` under one `call-owners` contract per `(name, targets)` of `contracts`.
fn project(name: &str, contracts: &[(&str, &str)], files: &[(&str, &str)]) -> Project {
    let mut config =
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT204\"]\n".to_owned();
    for (contract, targets) in contracts {
        config.push_str(&format!(
            "\n[[tool.heki.call-owners]]\nname = \"{contract}\"\ntargets = [{targets}]\n"
        ));
    }
    let p = Project::new(name);
    p.write("pyproject.toml", &config)
        .write("pkg/__init__.py", "");
    for (path, text) in files {
        p.write(path, text);
    }
    p
}

const COPIED: &str = r#"import copy


class Ref:
    def __init__(self, name: str) -> None:
        self.name = name


class Hooked:
    def __init__(self, name: str) -> None:
        self.name = name

    def __copy__(self) -> "Hooked":
        return self

    def __deepcopy__(self, memo: dict) -> "Hooked":
        return self


def duplicate(ref: Ref) -> Ref:
    return copy.copy(ref)


def duplicate_deep(ref: Ref) -> Ref:
    return copy.deepcopy(ref)


def duplicate_hooked(item: Hooked) -> Hooked:
    return copy.copy(item)


def duplicate_hooked_deep(item: Hooked) -> Hooked:
    return copy.deepcopy(item)


def duplicate_anything(value):
    return copy.copy(value)


def duplicate_list(names: list[str]) -> list[str]:
    return copy.deepcopy(names)


def duplicate_by_keyword(ref: Ref) -> Ref:
    return copy.copy(x=ref)


def duplicate_with_memo(ref: Ref, memo: dict) -> Ref:
    return copy.deepcopy(ref, memo)


def duplicate_with_memo_keyword(ref: Ref, memo: dict) -> Ref:
    return copy.deepcopy(ref, memo=memo)


def duplicate_unpacked(refs: list[Ref]) -> Ref:
    return copy.copy(*refs)


class Items:
    def __init__(self, names: list[str]) -> None:
        self.names = names

    def __iter__(self):
        return iter(self.names)


def listed(items: Items) -> list[str]:
    return list(items)


def duplicate_class() -> type[Ref]:
    return copy.copy(Ref)
"#;

/// `copy.copy` and `copy.deepcopy` make a new instance of their argument's class where the copy
/// protocol copies its attributes: a class target counts them as constructions. A class whose
/// own copy hook decides the copy, a value of no class heki knows, a library class, a deep copy
/// handed a `memo` (which may already hold the copy), `*` unpacking, a container built from an
/// instance's items, and a copy of a class object (which is the class itself) are no
/// construction of a project class.
#[test]
fn a_copy_constructs_its_arguments_class() {
    let p = project(
        "library_constructions_copies",
        &[(
            "refs",
            "\"pkg.models.Ref\", \"pkg.models.Hooked\", \"pkg.models.Items\"",
        )],
        &[("pkg/models.py", COPIED)],
    );
    let refs =
        |line: u64, func: &str| built("pkg/models.py", (line, 12), func, "pkg.models.Ref", "refs");
    assert_eq!(
        reports(&p),
        vec![
            refs(21, "duplicate"),
            refs(25, "duplicate_deep"),
            refs(45, "duplicate_by_keyword"),
        ]
    );
}

const REPLACED: &str = r#"import copy
import dataclasses
from dataclasses import dataclass, replace
from typing import NamedTuple


@dataclass(frozen=True)
class Ref:
    name: str
    kind: bool = False


class Pair(NamedTuple):
    left: int
    right: int


@dataclass
class Own:
    name: str

    def __replace__(self, **changes) -> "Own":
        return self


class Plain:
    def __init__(self, name: str) -> None:
        self.name = name


def renamed(ref: Ref) -> Ref:
    return replace(ref, name="x")


def kind(ref: Ref) -> Ref:
    return dataclasses.replace(ref, kind=True)


def copied(ref: Ref) -> Ref:
    return copy.replace(ref, name="x")


def pair(p: Pair) -> Pair:
    return copy.replace(p, left=1)


def own(o: Own) -> Own:
    return copy.replace(o, name="x")


def own_by_dataclasses(o: Own) -> Own:
    return replace(o, name="x")


def plain(p: Plain) -> Plain:
    return replace(p, name="x")


def plain_copy(p: Plain) -> Plain:
    return copy.replace(p, name="x")


def anything(value):
    return replace(value, name="x")


def unpacked(refs: list[Ref]) -> Ref:
    return replace(*refs)


def of_class() -> Ref:
    return replace(Ref, name="x")
"#;

/// `dataclasses.replace` and `copy.replace` call the class of their original with the changes:
/// a class target counts them as constructions. `copy.replace` runs the `__replace__` a
/// dataclass or a named tuple gets, and a class's own `__replace__` decides what it returns
/// (`dataclasses.replace` does not call it). A replace of an instance of a plain class raises,
/// and one of a class object, of a value of no class heki knows, or one `*` unpacking passes,
/// builds nothing heki claims.
#[test]
fn a_replace_constructs_its_arguments_class() {
    let p = project(
        "library_constructions_replaces",
        &[(
            "refs",
            "\"pkg.models.Ref\", \"pkg.models.Pair\", \"pkg.models.Own\", \"pkg.models.Plain\"",
        )],
        &[("pkg/models.py", REPLACED)],
    );
    let refs = |line: u64, func: &str, class: &str| {
        let target = format!("pkg.models.{class}");
        built("pkg/models.py", (line, 12), func, &target, "refs")
    };
    assert_eq!(
        reports(&p),
        vec![
            refs(32, "renamed", "Ref"),
            refs(36, "kind", "Ref"),
            refs(40, "copied", "Ref"),
            refs(44, "pair", "Pair"),
            refs(52, "own_by_dataclasses", "Own"),
        ]
    );
}

const MODELS: &str = r#"from pydantic import BaseModel


class DataType(BaseModel):
    is_dict: bool = False
    is_list: bool = False


class MapType(DataType):
    @classmethod
    def of_map(cls) -> "MapType":
        return cls.model_construct(is_dict=True)


class Reference(BaseModel):
    path: str = ""
"#;

/// Pydantic's builders of a model: `model_construct` with a keyword, a
/// mapping, another keyword, and through `cls`; `model_validate` of a display, by keyword, with
/// another value, of a parameter annotated `dict`, of an unannotated one, and of an instance;
/// `model_copy` with `update` and without, on a value of either of two models; and
/// `model_construct` of the library's class.
const MODEL_USE: &str = r#"from pydantic import BaseModel

from pkg.models import DataType, Reference


def construct():
    return DataType.model_construct(is_dict=True)


def construct_from_a_mapping():
    flags = {"is_dict": True}
    return DataType.model_construct(**flags)


def construct_other():
    return DataType.model_construct(is_list=True)


def validate():
    return DataType.model_validate({"is_dict": True})


def validate_by_keyword():
    return DataType.model_validate(obj={"is_dict": True})


def validate_other():
    return DataType.model_validate({"is_dict": False})


def validate_a_dict(data: dict):
    return Reference.model_validate(data)


def validate_anything(data):
    return Reference.model_validate(data)


def validate_an_instance(ref: Reference):
    return Reference.model_validate(ref)


def copy_with_update(data_type: DataType):
    return data_type.model_copy(update={"is_dict": True})


def copy_without(data_type: DataType):
    return data_type.model_copy()


def copy_reference(ref: Reference):
    return ref.model_copy()


def copy_either(model: DataType | Reference):
    return model.model_copy()


def library_class():
    return BaseModel.model_construct()
"#;

/// The catalog's builders of a pydantic model (Layer 2 `builds_receiver`) construct the class of
/// their receiver from the field values they take: `model_construct` from its keywords,
/// `model_validate` from the dict it is passed (given anything else, it may return an instance
/// as it is, and builds nothing heki claims), and `model_copy` from its receiver and `update`. A
/// class target counts each of them as a construction. Called on a value of one of two models,
/// or on the library's own class, they construct no project class.
#[test]
fn a_pydantic_builder_constructs_its_receivers_class() {
    let p = project(
        "library_constructions_pydantic",
        &[
            ("types", "\"pkg.models.DataType\""),
            ("references", "\"pkg.models.Reference\""),
        ],
        &[("pkg/models.py", MODELS), ("pkg/use.py", MODEL_USE)],
    );
    let types = |line: u64, func: &str| {
        built(
            "pkg/use.py",
            (line, 12),
            func,
            "pkg.models.DataType",
            "types",
        )
    };
    let reference = |line: u64, func: &str| {
        built(
            "pkg/use.py",
            (line, 12),
            func,
            "pkg.models.Reference",
            "references",
        )
    };
    assert_eq!(
        reports(&p),
        vec![
            built(
                "pkg/models.py",
                (12, 16),
                "MapType.of_map",
                "pkg.models.DataType",
                "types"
            ),
            types(7, "construct"),
            types(12, "construct_from_a_mapping"),
            types(16, "construct_other"),
            types(20, "validate"),
            types(24, "validate_by_keyword"),
            types(28, "validate_other"),
            reference(32, "validate_a_dict"),
            types(44, "copy_with_update"),
            types(48, "copy_without"),
            reference(52, "copy_reference"),
        ]
    );
}

/// The builders that take a text or strings, and so no instance of the class, make a new one whatever
/// they are passed.
#[test]
fn a_pydantic_builder_from_a_text_constructs_its_receivers_class() {
    let uses = "from pkg.models import Reference\n\n\ndef of_json(data):\n    return Reference.model_validate_json(data)\n\n\ndef of_strings(data):\n    return Reference.model_validate_strings(data)\n";
    let p = project(
        "library_constructions_pydantic_texts",
        &[("references", "\"pkg.models.Reference\"")],
        &[("pkg/models.py", MODELS), ("pkg/use.py", uses)],
    );
    let of = |line: u64, func: &str| {
        let target = "pkg.models.Reference";
        built("pkg/use.py", (line, 12), func, target, "references")
    };
    assert_eq!(reports(&p), vec![of(5, "of_json"), of(9, "of_strings")]);
}

/// The methods of pydantic 1, which pydantic 2 keeps, build an instance too: `parse_obj` from a
/// dict, or of version 1 from any object, `parse_raw` and `parse_file` from a text, `from_orm` from
/// the attributes of an object, `construct` from its keywords, and `copy` from its receiver.
#[test]
fn a_method_of_pydantic_1_constructs_its_receivers_class() {
    let models = "from pydantic import BaseModel\nfrom pydantic.v1 import BaseModel as OldModel\n\n\nclass User(BaseModel):\n    email: str = \"\"\n\n\nclass Old(OldModel):\n    email: str = \"\"\n";
    let uses = r#"from pkg.models import Old, User


def of_a_dict(value):
    return User.parse_obj({"email": value})  # built


def of_a_text(text):
    return User.parse_raw(text)  # built


def of_a_file(path):
    return User.parse_file(path)  # built


def of_anything(value):
    return User.parse_obj(value)


def old_of_a_dict(value):
    return Old.parse_obj({"email": value})  # built


def old_of_anything(value):
    return Old.parse_obj(value)  # built


def old_of_a_text(text):
    return Old.parse_raw(text)  # built


def old_of_a_file(path):
    return Old.parse_file(path)  # built


def of_an_object(row):
    return User.from_orm(row)  # built


def unchecked(value):
    return User.construct(email=value)  # built


def copied(user: User):
    return user.copy(update={"email": ""})  # built


def old_of_an_object(row):
    return Old.from_orm(row)  # built


def old_unchecked(value):
    return Old.construct(email=value)  # built


def old_copied(old: Old):
    return old.copy(update={"email": ""})  # built


def copied_mapping(rows: dict):
    return rows.copy()
"#;
    check_built("library_constructions_pydantic_old", models, uses);
}

/// `parse_obj` and `parse_raw` call `cls.model_validate`, and `parse_file` calls `cls.parse_obj`, as
/// `parse_raw` does where pydantic 1 is installed: a class that defines one of them, takes it from a
/// base of the project before pydantic's, or binds its name to another callable, may return an
/// object it kept, and so may a subclass that a value may be.
#[test]
fn a_class_with_a_method_of_its_own_below_a_builder_decides_what_it_returns() {
    let models = r#"from pydantic import BaseModel
from pydantic.v1 import BaseModel as OldModel

KEPT = {}


class ByValidate:
    @classmethod
    def model_validate(cls, obj):
        return KEPT[cls]


class ByParse:
    @classmethod
    def parse_obj(cls, obj):
        return KEPT[cls]


class User(ByValidate, BaseModel):
    email: str = ""


class Parsed(BaseModel):
    email: str = ""

    @classmethod
    def parse_obj(cls, obj):
        return KEPT[cls]


class Old(ByParse, OldModel):
    email: str = ""


class OldUser(ByValidate, OldModel):
    email: str = ""


class Bound(BaseModel):
    model_validate = staticmethod(dict)


class Shadowed(BaseModel):
    parse_obj = staticmethod(dict)


class Mixed(BaseModel, ByValidate):
    email: str = ""


class Open(BaseModel):
    email: str = ""


class Below(Open, ByValidate):
    @classmethod
    def model_validate(cls, obj):
        return KEPT[cls]
"#;
    let uses = r#"from pkg.models import Bound, Mixed, Old, OldUser, Open, Parsed, Shadowed, User


def of_a_dict(value):
    return User.parse_obj({"email": value})


def of_a_text(text):
    return User.parse_raw(text), Old.parse_raw(text)


def of_a_text_by_another_parse_obj(text):
    return Parsed.parse_raw(text)


def bound(text):
    return Bound.parse_raw(text), Bound.parse_file(text), Bound.parse_obj({})


def of_a_file(path):
    return User.parse_file(path), Parsed.parse_file(path), Old.parse_file(path)


def of_an_object(row):
    return User.from_orm(row)


def of_json(text):
    return User.model_validate_json(text)  # built


def old_of_a_dict(value):
    return OldUser.parse_obj({"email": value})  # built


def shadowed(value):
    return Shadowed.parse_obj({"email": value}), Shadowed.parse_file(value), Old.parse_obj({})


def mixed(text):
    return Mixed.parse_raw(text)  # built


def of_the_class(text):
    return Open.parse_raw(text)  # built


def of_any_class(kind: type[Open], text):
    return kind.parse_raw(text)
"#;
    check_built("library_constructions_pydantic_own", models, uses);
}

/// The call contract on every class of `models` reports the lines of `uses` marked `# built` alone.
fn check_built(name: &str, models: &str, uses: &str) {
    let targets: Vec<String> = (models.lines())
        .filter_map(|line| line.strip_prefix("class ")?.split(['(', ':']).next())
        .map(|class| format!("\"pkg.models.{class}\""))
        .collect();
    let contract = format!(
        "[lint]\nselect = [\"MUT204\"]\n\n[[call-owners]]\nname = \"models\"\ntargets = [{}]\nallowed-callers = [\"pkg.models\"]\n",
        targets.join(", ")
    );
    let p = Project::new(name);
    p.write("pkg/__init__.py", "")
        .write("pkg/models.py", models)
        .write("pkg/use.py", uses)
        .write("heki.toml", &contract);
    let at: Vec<u64> = (reports(&p).iter()).map(|(_, line, ..)| *line).collect();
    let built: Vec<u64> = (uses.lines().zip(1..))
        .filter(|(line, _)| line.ends_with("# built"))
        .map(|(_, at)| at)
        .collect();
    assert_eq!(at, built, "{name}");
}
