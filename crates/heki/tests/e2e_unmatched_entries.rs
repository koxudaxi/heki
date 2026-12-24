//! Contract entries that match nothing in the analyzed files, end to end through the real
//! binary: what `heki check` reports (`lint.unmatched-contract-entries`), the names it
//! offers instead, and what counts as matching for each kind of entry.

mod common;

use common::Project;

const REPRO_MODEL: &str = "\
class Field:
    def __init__(self) -> None:
        self.kind = \"str\"

    def replace_type(self, kind: str) -> None:
        self.kind = kind
";

const REPRO_STORE: &str = "\
from pkg.model import Field

TYPE_CACHE_KEY = \"_type_cache\"


def cache_type(field: Field) -> None:
    field.__dict__[TYPE_CACHE_KEY] = field.kind
    field.replace_type(\"int\")
";

/// The project of the request: a `__dict__` key some code writes, one no code writes or reads,
/// an attribute that does not exist, a method that exists, and one that does not; `lint` holds
/// the rest of the `[tool.heki.lint]` table.
fn repro(name: &str, lint: &str) -> Project {
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        &format!(
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT201\", \"MUT204\"]\n{lint}\n\
             [[tool.heki.write-owners]]\nname = \"field-caches\"\n\
             targets = [\"pkg.model.Field._type_cache\", \"pkg.model.Field._gone_cache\", \
             \"pkg.model.Field.renamed_attribute\"]\n\
             allowed-writers = [\"pkg.store\"]\n\n\
             [[tool.heki.call-owners]]\nname = \"store-calls\"\n\
             targets = [\"pkg.model.Field.replace_type\", \"pkg.model.Field.removed_method\"]\n\
             allowed-callers = [\"pkg.store\"]\n"
        ),
    )
    .write("pkg/__init__.py", "")
    .write("pkg/model.py", REPRO_MODEL)
    .write("pkg/store.py", REPRO_STORE);
    p
}

const REPRO_ENTRIES: [&str; 3] = [
    "`targets` entry `pkg.model.Field._gone_cache` of write-owners `field-caches` names no attribute, method, or `__dict__` key of `pkg.model.Field` in the analyzed files; `pkg.model.Field._type_cache` exists",
    "`targets` entry `pkg.model.Field.renamed_attribute` of write-owners `field-caches` names no attribute, method, or `__dict__` key of `pkg.model.Field` in the analyzed files",
    "`targets` entry `pkg.model.Field.removed_method` of call-owners `store-calls` names no function, method, or class in the analyzed files",
];

/// The warning about an entry written in a form that will be removed, which
/// `e2e_contract_pattern_meaning` tests: the entries here keep the forms they judge.
const OLD_FORM: &str = "is written in a form that will be removed";

/// The lines of `stderr` that start with `prefix`, without it and without the places of the
/// entry and its contracts (`a_report_names_where_the_entry_and_its_contracts_are`).
fn lines(stderr: &str, prefix: &str) -> Vec<String> {
    stderr
        .lines()
        .filter(|l| !l.contains(OLD_FORM))
        .filter_map(|l| l.strip_prefix(prefix))
        .map(|l| match (l.find(" (from "), l.find(") ")) {
            (Some(start), Some(end)) if start < end => format!("{}{}", &l[..start], &l[end + 1..]),
            _ => l.to_owned(),
        })
        .collect()
}

/// The lines of `stderr` about entries, errors and warnings alike, in their order, as [`lines`]
/// gives them.
fn reported(stderr: &str) -> Vec<String> {
    (stderr.lines())
        .filter_map(|l| {
            l.strip_prefix("error: ")
                .or_else(|| l.strip_prefix("warning: "))
        })
        .flat_map(|l| lines(l, ""))
        .collect()
}

/// The lines of `stderr` that start with `prefix`, without it, as written.
fn lines_as_written<'s>(stderr: &'s str, prefix: &str) -> Vec<&'s str> {
    stderr
        .lines()
        .filter(|l| !l.contains(OLD_FORM))
        .filter_map(|l| l.strip_prefix(prefix))
        .collect()
}

/// A report names where the entry is written and where its contract is.
#[test]
fn a_report_names_where_the_entry_and_its_contracts_are() {
    let p = repro("unmatched_places", "");
    let (_, stdout, stderr) = p.heki(&["check"]);
    let warned = lines_as_written(&stderr, "error: ");
    assert_eq!(
        warned[2],
        "`targets` entry `pkg.model.Field.removed_method` of call-owners `store-calls` (from pyproject.toml:14; contract at pyproject.toml:12) names no function, method, or class in the analyzed files",
        "{stdout}{stderr}"
    );
}

/// A run over the whole project reports the entries that name nothing. A `__dict__` key some
/// code writes on an object of the class and a method that exists name something. An entry of
/// `targets`, a target renamed or removed, is an error that fails the run, and an entry of the
/// other keys a warning. `"warning"` makes every entry a warning, `"error"` every entry an
/// error, and `"ignore"` drops them. The contracts whose rules do not run are not judged.
#[test]
fn a_run_reports_the_entries_that_match_nothing() {
    let p = repro("unmatched_default", "");
    let (code, stdout, stderr) = p.heki(&["check"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    assert_eq!(lines(&stderr, "error: "), REPRO_ENTRIES, "{stderr}");
    // A run these errors fail does not say that all checks passed.
    assert!(!stderr.contains(": no reports"), "{stderr}");
    assert!(
        stderr.contains("; the errors above fail the run."),
        "{stderr}"
    );

    let p = repro(
        "unmatched_warning",
        "unmatched-contract-entries = \"warning\"\n",
    );
    let (code, stdout, stderr) = p.heki(&["check"]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    assert_eq!(lines(&stderr, "warning: "), REPRO_ENTRIES, "{stderr}");
    assert!(stderr.contains(": no reports."), "{stderr}");
    assert!(!stderr.contains("errors above"), "{stderr}");

    // An entry of an allowing key that names nothing only warns.
    let p = repro("unmatched_allowing", "");
    let config = p.read("pyproject.toml");
    p.write(
        "pyproject.toml",
        &config
            .replace(
                ", \"pkg.model.Field._gone_cache\", \"pkg.model.Field.renamed_attribute\"",
                "",
            )
            .replace(", \"pkg.model.Field.removed_method\"", "")
            .replace(
                "allowed-writers = [\"pkg.store\"]",
                "allowed-writers = [\"pkg.store\", \"pkg.gone\"]",
            ),
    );
    let (code, stdout, stderr) = p.heki(&["check"]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    assert!(lines(&stderr, "error: ").is_empty(), "{stderr}");
    let warned = lines(&stderr, "warning: ");
    assert_eq!(warned.len(), 1, "{stderr}");
    assert!(
        warned[0].starts_with("`allowed-writers` entry `pkg.gone` "),
        "{stderr}"
    );

    let p = repro(
        "unmatched_error",
        "unmatched-contract-entries = \"error\"\n",
    );
    let (code, stdout, stderr) = p.heki(&["check"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    assert_eq!(lines(&stderr, "error: "), REPRO_ENTRIES, "{stderr}");

    let p = repro(
        "unmatched_ignore",
        "unmatched-contract-entries = \"ignore\"\n",
    );
    let (code, stdout, stderr) = p.heki(&["check"]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    assert!(lines(&stderr, "warning: ").is_empty(), "{stderr}");

    // A contract whose rules do not run is not judged.
    let p = repro("unmatched_rules_off", "");
    let (_, _, stderr) = p.heki(&["check", "--ignore", "MUT201,MUT205"]);
    assert_eq!(lines(&stderr, "error: "), REPRO_ENTRIES[2..], "{stderr}");

    let p = repro(
        "unmatched_bad_value",
        "unmatched-contract-entries = \"report\"\n",
    );
    let (code, _, stderr) = p.heki(&["check"]);
    assert_eq!(code, 2, "{stderr}");
    assert!(stderr.contains("unmatched-contract-entries"), "{stderr}");
}

const REPRO_COPY: &str = "

def copy_field(field: Field) -> Field:
    new = Field()
    for key, value in field.__dict__.items():
        new.__dict__[key] = value
    return new
";

/// A copy of the entries an instance has already (a `__deepcopy__` writing each key of
/// `self.__dict__` into the new object's) adds no attribute: the entries naming nothing are
/// reported as they are without the copy.
#[test]
fn a_copy_of_the_namespace_hides_no_entry() {
    let p = repro(
        "unmatched_namespace_copy",
        "unmatched-contract-entries = \"error\"\n",
    );
    p.write("pkg/store.py", &format!("{REPRO_STORE}{REPRO_COPY}"));
    let (code, stdout, stderr) = p.heki(&["check"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    assert_eq!(lines(&stderr, "error: "), REPRO_ENTRIES, "{stderr}");
}

const KEYS_MODEL: &str = "\
class Field:
    kind: str = \"str\"

    def __deepcopy__(self, memo: dict) -> \"Field\":
        new = Field()
        for key, value in self.__dict__.items():
            new.__dict__[key] = value
        return new


class Through:
    kind: str = \"str\"


class Base:
    kind: str = \"str\"


class Sub(Base):
    extra: int = 0


class Named:
    kind: str = \"str\"


class Removed:
    kind: str = \"str\"


class Computed:
    kind: str = \"str\"


class Other:
    kind: str = \"str\"


class FromBase:
    kind: str = \"str\"


class Narrow(FromBase):
    extra: int = 0
";

const KEYS_COPIES: &str = "\
from pkg.model import Base, Computed, FromBase, Named, Narrow, Other, Removed, Sub, Through


def keys(new: Through, old: Through) -> None:
    for key in old.__dict__.keys():
        new.__dict__[key] = old.__dict__[key]


def through_vars(new: Through, old: Through) -> None:
    for key in vars(old):
        setattr(new, key, getattr(old, key))


def listed_items(new: Through, old: Through) -> None:
    for key, value in list(vars(old).items()):
        object.__setattr__(new, key, value)


def copied_items(new: Through, old: Through) -> None:
    for key, value in old.__dict__.copy().items():
        new.__dict__.setdefault(key, value)


def updated(new: Through, old: Through) -> None:
    new.__dict__.update(old.__dict__)


def from_a_subclass(new: Base, old: Sub) -> None:
    for key, value in old.__dict__.items():
        new.__dict__[key] = value


def constants(new: Named) -> None:
    for key in (\"_first\", \"_second\"):
        setattr(new, key, None)


def removals(old: Removed, name: str) -> None:
    del old.__dict__[name]
    old.__dict__.pop(name, None)
    old.__dict__.clear()


def computed(new: Computed, name: str) -> None:
    new.__dict__[name] = 1


def from_another_class(new: Computed, old: Other) -> None:
    for key, value in old.__dict__.items():
        new.__dict__[key] = value


def from_a_base(new: Narrow, old: FromBase) -> None:
    for key, value in old.__dict__.items():
        new.__dict__[key] = value
";

/// The classes of [`KEYS_MODEL`].
const KEYS_CLASSES: [&str; 10] = [
    "Field", "Through", "Base", "Sub", "Named", "Removed", "Computed", "Other", "FromBase",
    "Narrow",
];

/// A project whose contract names a stale attribute `gone` of each of `classes`, which `model`
/// defines and `copies` writes, and the attributes `extra`; `lint` holds the rest of the
/// `[tool.heki.lint]` table.
fn stale_project(
    name: &str,
    lint: &str,
    (model, copies): (&str, &str),
    classes: &[&str],
    extra: &[&str],
) -> Project {
    let targets: Vec<String> = (classes.iter().map(|c| format!("pkg.model.{c}.gone")))
        .chain(extra.iter().map(|t| (*t).to_owned()))
        .map(|t| format!("\"{t}\""))
        .collect();
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        &format!(
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT201\"]\n{lint}\n\
             [[tool.heki.write-owners]]\nname = \"stale\"\ntargets = [{}]\n\
             allowed-writers = [\"pkg.*\"]\n",
            targets.join(", ")
        ),
    )
    .write("pkg/__init__.py", "")
    .write("pkg/model.py", model)
    .write("pkg/copies.py", copies);
    p
}

/// The message of the entry naming nothing of `class`, with `suffix`.
fn stale(class: &str, suffix: &str) -> String {
    format!(
        "`targets` entry `pkg.model.{class}.gone` of write-owners `stale` names no attribute, \
         method, or `__dict__` key of `pkg.model.{class}` in the analyzed files{suffix}"
    )
}

/// The entries of a [`stale_project`] naming nothing: under `"warning"` and without the key
/// (as errors) those of the classes outside `named_at_run_time` (the classes the code gives
/// attributes named at run time), under `"error"` every one, those of `named_at_run_time` as
/// ones that may name nothing.
fn assert_stale(
    name: &str,
    files: (&str, &str),
    (classes, extra): (&[&str], &[&str]),
    named_at_run_time: &[&str],
) {
    let lint = "unmatched-contract-entries = \"warning\"\n";
    let p = stale_project(&format!("{name}_warning"), lint, files, classes, extra);
    let (code, stdout, stderr) = p.heki(&["check"]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    let known = classes.iter().filter(|c| !named_at_run_time.contains(c));
    let expected: Vec<String> = known.map(|c| stale(c, "")).collect();
    assert_eq!(lines(&stderr, "warning: "), expected, "{stderr}");

    let p = stale_project(&format!("{name}_default"), "", files, classes, extra);
    let (code, stdout, stderr) = p.heki(&["check"]);
    assert_eq!(code, i32::from(!expected.is_empty()), "{stdout}{stderr}");
    assert_eq!(lines(&stderr, "error: "), expected, "{stderr}");

    let lint = "unmatched-contract-entries = \"error\"\n";
    let p = stale_project(&format!("{name}_error"), lint, files, classes, extra);
    let (code, stdout, stderr) = p.heki(&["check"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    let suffix = |c: &str| match named_at_run_time.contains(&c) {
        true => ", unless it is one the code names at run time",
        false => "",
    };
    let expected: Vec<String> = classes.iter().map(|c| stale(c, suffix(c))).collect();
    assert_eq!(lines(&stderr, "error: "), expected, "{stderr}");
}

/// A key a store takes from the namespace of an instance of the class or a subclass names an
/// attribute the instance has already: through `items()`, `keys()`, iterating the namespace or
/// `vars(obj)`, a `list` or a copy of them, and `update`, stored through the namespace,
/// `setattr`, or `object.__setattr__`, also in the class's own module. A key a loop takes from
/// a tuple of string constants names those constants, and a deletion adds no attribute. A key
/// heki cannot trace (a parameter, one of another class's namespace or of a base's) may name
/// anything: the entries naming nothing else of its class family are reported only under
/// `"error"`, as ones that may name nothing.
#[test]
fn only_a_key_heki_cannot_trace_may_name_anything() {
    assert_stale(
        "unmatched_keys",
        (KEYS_MODEL, KEYS_COPIES),
        (
            &KEYS_CLASSES,
            &["pkg.model.Named._first", "pkg.model.Named._second"],
        ),
        &["Computed", "FromBase", "Narrow"],
    );
}

const FIELDS_MODEL: &str = r#"import copy
import dataclasses

import attrs
from pydantic import BaseModel, v1


class DataType(BaseModel):
    kind: str = "str"

    def __deepcopy__(self, memo: dict) -> "DataType":
        new_obj = self.__class__.__new__(self.__class__)
        for field_name in self.__class__.model_fields:
            object.__setattr__(new_obj, field_name, copy.deepcopy(getattr(self, field_name), memo))
        return new_obj


class Leaves(BaseModel):
    kind: str = "str"

    def __deepcopy__(self, memo: dict) -> "Leaves":
        cls = self.__class__
        model_fields = cls.model_fields
        new_obj: Leaves = cls.model_construct()
        for field_name in model_fields:
            object.__setattr__(new_obj, field_name, getattr(self, field_name))
        for key, value in self.__dict__.items():
            if key not in model_fields:
                new_obj.__dict__[key] = value
        return new_obj


class ByType(BaseModel):
    kind: str = "str"


class ByInstance(BaseModel):
    kind: str = "str"


class ByClass(BaseModel):
    kind: str = "str"

    @classmethod
    def blank(cls, old: "ByClass") -> "ByClass":
        new = cls.model_construct()
        for name, info in cls.__pydantic_fields__.items():
            new.__dict__[name] = getattr(old, name)
        return new


class Named(BaseModel):
    kind: str = "str"


class Legacy(v1.BaseModel):
    kind: str = "str"


@dataclasses.dataclass
class Point:
    x: int = 0


@dataclasses.dataclass
class Plain:
    x: int = 0


class SubPlain(Plain):
    y: int = 0


@attrs.define
class Pair:
    a: int = 0


class Target(BaseModel):
    kind: str = "str"


class Source(BaseModel):
    other: str = "str"


class Shadowing(BaseModel):
    kind: str = "str"
    model_fields = {"anything": None}


class Proxied(BaseModel):
    kind: str = "str"

    @property
    def __class__(self):
        return Source
"#;

const FIELDS_COPIES: &str = r#"import dataclasses
from dataclasses import fields

import attrs

from pkg.model import (
    ByInstance, ByType, Legacy, Named, Pair, Plain, Point, Proxied, Shadowing, Source,
    SubPlain, Target,
)


def by_type(new: ByType, old: ByType) -> None:
    for name in type(old).model_fields.keys():
        setattr(new, name, getattr(old, name))


def by_instance(new: ByInstance, old: ByInstance) -> None:
    new.__dict__.update(old.model_fields)


def named(new: Named, old: Named) -> None:
    for name in list(Named.__fields__):
        setattr(new, name, getattr(old, name))


def legacy(new: Legacy, old: Legacy) -> None:
    for name in old.__fields__:
        setattr(new, name, getattr(old, name))


def point(new: Point, old: Point) -> None:
    for field in dataclasses.fields(old):
        setattr(new, field.name, getattr(old, field.name))


def plain(new: Plain, old: Plain | SubPlain) -> None:
    for field in fields(old):
        object.__setattr__(new, field.name, getattr(old, field.name))
    for name in old.__dataclass_fields__:
        new.__dict__[name] = getattr(old, name)


def pair(new: Pair, old: Pair) -> None:
    for a in attrs.fields(type(old)):
        setattr(new, a.name, getattr(old, a.name))
    for a in old.__attrs_attrs__:
        setattr(new, a.name, getattr(old, a.name))


def from_another_class(new: Target, old: Source) -> None:
    for name in Source.model_fields:
        setattr(new, name, getattr(old, name))


def shadowing(new: Shadowing) -> None:
    for name in Shadowing.model_fields:
        setattr(new, name, None)


def proxied(new: Proxied, old: Proxied) -> None:
    for name in old.__class__.model_fields:
        setattr(new, name, None)
"#;

/// The classes of [`FIELDS_MODEL`].
const FIELDS_CLASSES: [&str; 15] = [
    "DataType",
    "Leaves",
    "ByType",
    "ByInstance",
    "ByClass",
    "Named",
    "Legacy",
    "Point",
    "Plain",
    "SubPlain",
    "Pair",
    "Target",
    "Source",
    "Shadowing",
    "Proxied",
];

/// A key taken from the fields a class or a subclass declares names an attribute the class
/// declares, as the catalog keeps them (`[[declared_fields]]`): a pydantic model's
/// `model_fields`, `__pydantic_fields__`, and `__fields__` (also pydantic 1's), read on the
/// class (named, `cls`, `type(obj)`, `obj.__class__`) or an instance, their keys or pairs, and
/// `update` with them; a dataclass's `__dataclass_fields__` and the `name` of each of
/// `dataclasses.fields(obj)`, a subclass's too; an attrs class's `__attrs_attrs__` and
/// `attrs.fields(cls)`. The `__deepcopy__` of the request reports its class's stale entries
/// plainly. Another class's fields, a class binding `model_fields` itself, and a class whose
/// `__class__` may be another class may still give any name.
#[test]
fn a_key_from_the_fields_a_class_declares_names_an_attribute() {
    assert_stale(
        "unmatched_fields",
        (FIELDS_MODEL, FIELDS_COPIES),
        (&FIELDS_CLASSES, &[]),
        &["Target", "Shadowing", "Proxied"],
    );
}

const WRAPPED_MODEL: &str = r#"class Config:
    timeout = 1


class Dicted:
    kind: str = "str"


class DictPairs:
    kind: str = "str"


class Updated:
    kind: str = "str"


class Values:
    kind: str = "str"


class FromClass:
    kind: str = "str"


class Copied:
    kind: str = "str"


class ListCopied:
    kind: str = "str"


class Wrapped:
    kind: str = "str"


class Picked:
    kind: str = "str"
"#;

const WRAPPED_COPIES: &str = r#"from pkg.model import (
    Config, Copied, DictPairs, Dicted, FromClass, ListCopied, Picked, Updated, Values, Wrapped,
)


def dicted(new: Dicted, old: Dicted) -> None:
    for name in dict(vars(old)):
        setattr(new, name, getattr(old, name))


def dict_pairs(new: DictPairs, old: DictPairs) -> None:
    for name in dict(old.__dict__.items()):
        setattr(new, name, getattr(old, name))


def updated(new: Updated, old: Updated) -> None:
    new.__dict__.update(dict(vars(old)))


def values(new: Values, old: Values) -> None:
    for name in vars(old).values():
        setattr(new, name, None)


def from_class(new: FromClass) -> None:
    for name in vars(Config):
        setattr(new, name, getattr(Config, name))


def copied(new: Copied) -> None:
    for name in ["kind"].copy():
        setattr(new, name, None)


def list_copied(new: ListCopied) -> None:
    for name in list(("kind",)).copy():
        setattr(new, name, None)


def wrapped(new: Wrapped, old: Wrapped) -> None:
    for name in list(list(list(list(list(vars(old)))))):
        setattr(new, name, getattr(old, name))


def picked(new: Picked, old: Picked) -> None:
    pair = next(iter(vars(old).items()))
    setattr(new, pair[0], pair[1])
"#;

/// The classes of [`WRAPPED_MODEL`] the contract names.
const WRAPPED_CLASSES: [&str; 9] = [
    "Dicted",
    "DictPairs",
    "Updated",
    "Values",
    "FromClass",
    "Copied",
    "ListCopied",
    "Wrapped",
    "Picked",
];

/// A `dict` of the namespace of an instance or of its pairs gives its keys, to a loop and to
/// `update`. The values of a namespace, the namespace of a class object, a copy of a display of
/// constants or of a `list` of one (only the keys of a namespace or a mapping go through
/// `copy()`), more than four wrappers around a namespace, and the first of a pair no loop takes
/// may give any name.
#[test]
fn a_dict_of_a_namespace_gives_its_keys() {
    assert_stale(
        "unmatched_wrapped",
        (WRAPPED_MODEL, WRAPPED_COPIES),
        (&WRAPPED_CLASSES, &[]),
        &[
            "Values",
            "FromClass",
            "Copied",
            "ListCopied",
            "Wrapped",
            "Picked",
        ],
    );
}

/// Without the key, a run over some files of the project judges nothing, and does not fail on
/// the entries: an entry naming code in a file the paths leave out would look unmatched. With
/// the key, the files given are the project. A file given alone is checked in its project,
/// which the run analyzes whole.
#[test]
fn a_run_over_some_files_judges_only_with_the_key() {
    let p = repro("unmatched_some_files", "");
    p.write("pkg/stores/__init__.py", "")
        .write("pkg/stores/store.py", &p.read("pkg/store.py"));
    let (_, _, stderr) = p.heki(&["check", "pkg/stores"]);
    assert!(lines(&stderr, "warning: ").is_empty(), "{stderr}");
    assert!(lines(&stderr, "error: ").is_empty(), "{stderr}");
    assert!(
        !stderr.contains("the errors above fail the run"),
        "{stderr}"
    );
    let (code, _, stderr) = p.heki(&["check", "."]);
    assert_eq!(code, 1, "{stderr}");
    assert_eq!(lines(&stderr, "error: ").len(), 3, "{stderr}");
    let (code, _, stderr) = p.heki(&["check", "pkg/store.py"]);
    assert_eq!(code, 1, "{stderr}");
    assert_eq!(lines(&stderr, "error: ").len(), 3, "{stderr}");

    let p = repro(
        "unmatched_some_files_set",
        "unmatched-contract-entries = \"warning\"\n",
    );
    p.write("pkg/stores/__init__.py", "")
        .write("pkg/stores/store.py", &p.read("pkg/store.py"));
    let (_, _, stderr) = p.heki(&["check", "pkg/stores"]);
    let warned = lines(&stderr, "warning: ");
    assert!(
        warned.iter().any(|w| w == "`targets` entry `pkg.model.Field.replace_type` of call-owners `store-calls` names no function, method, or class in the analyzed files"),
        "{stderr}"
    );
}

/// A project whose `plug/plugins/__init__.py` holds `init`, with a module below the package
/// importing the loader the import boundary forbids.
fn plugins(name: &str, init: &str, entry: &str) -> Project {
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        &format!(
            "[project]\nname = \"t\"\n\n\
             [[tool.heki.import-boundaries]]\nname = \"plugins\"\nimporters = [\"{entry}\"]\n\
             forbid-imports = [\"plug.loader\"]\n\n\
             [[tool.heki.effect-boundaries]]\nname = \"pure\"\nscopes = [\"{entry}\"]\n\
             forbid = [\"reads-environment\"]\n\n\
             [[tool.heki.call-owners]]\nname = \"load\"\ntargets = [\"plug.loader.load\"]\n\
             allowed-callers = [\"{entry}\"]\n"
        ),
    )
    .write("plug/__init__.py", "")
    .write("plug/plugins/__init__.py", init)
    .write(
        "plug/loader.py",
        "import os\n\n\ndef load() -> str:\n    return os.environ.get(\"X\", \"\")\n",
    )
    .write(
        "plug/plugins/a.py",
        "from plug.loader import load\n\n\ndef run() -> str:\n    return load()\n",
    );
    p
}

/// An entry naming only a package whose `__init__.py` holds no code (empty, or a docstring)
/// names nothing: it leaves out the modules below the package. Of a contract's subject it is an
/// error, of an allowed list a warning. `plug.plugins.*`, and a package whose `__init__.py`
/// imports a module below it, name something. A run over part of the project judges nothing.
#[test]
fn an_entry_naming_only_an_empty_package_names_nothing() {
    let only = "names only the package `plug.plugins`, whose `__init__.py` holds no code: \
                `plug.plugins.*` names the package and the modules below it";
    for (name, init) in [
        ("unmatched_empty_package", ""),
        ("unmatched_docstring_package", "\"\"\"Plugins.\"\"\"\n"),
    ] {
        let p = plugins(name, init, "plug.plugins");
        let (code, stdout, stderr) = p.heki(&["check"]);
        assert_eq!(code, 1, "{stdout}{stderr}");
        assert_eq!(
            lines(&stderr, "error: "),
            [
                format!("`scopes` entry `plug.plugins` of effect-boundaries `pure` {only}"),
                format!("`importers` entry `plug.plugins` of import-boundaries `plugins` {only}"),
            ],
            "{stderr}"
        );
        assert_eq!(
            lines(&stderr, "warning: "),
            [format!(
                "`allowed-callers` entry `plug.plugins` of call-owners `load` {only}"
            )],
            "{stderr}"
        );
        let (_, _, stderr) = p.heki(&["check", "plug/plugins"]);
        assert!(reported(&stderr).is_empty(), "{stderr}");
    }
    // A package with no module below it: the report offers no other form.
    let p = Project::new("unmatched_empty_package_alone");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[[tool.heki.import-boundaries]]\nname = \"empty\"\n\
         importers = [\"plug.empty\"]\nforbid-imports = [\"plug.loader\"]\n",
    )
    .write("plug/__init__.py", "")
    .write("plug/empty/__init__.py", "")
    .write("plug/loader.py", "def load() -> None:\n    pass\n");
    let (code, stdout, stderr) = p.heki(&["check"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    assert_eq!(
        lines(&stderr, "error: "),
        [
            "`importers` entry `plug.empty` of import-boundaries `empty` names only the package \
          `plug.empty`, whose `__init__.py` holds no code"
        ],
        "{stderr}"
    );
    let p = plugins("unmatched_package_star", "", "plug.plugins.*");
    let (_, _, stderr) = p.heki(&["check"]);
    assert!(lines(&stderr, "error: ").is_empty(), "{stderr}");
    assert!(lines(&stderr, "warning: ").is_empty(), "{stderr}");
    let p = plugins(
        "unmatched_package_imports",
        "from plug.plugins.a import run\n\n__all__ = [\"run\"]\n",
        "plug.plugins",
    );
    let (_, _, stderr) = p.heki(&["check"]);
    assert!(lines(&stderr, "error: ").is_empty(), "{stderr}");
    let warned = lines(&stderr, "warning: ");
    let of = ["`scopes` entry", "`importers` entry"];
    assert_eq!(warned.len(), of.len(), "{stderr}");
    for (warning, entry) in warned.iter().zip(of) {
        assert!(
            warning.starts_with(entry)
                && warning
                    .contains("names only `plug/plugins/__init__.py`, not the module below it"),
            "{stderr}"
        );
    }
}

/// Packages with modules below them: `shop.api` and `shop.db`, whose `__init__.py` holds code,
/// `shop.empty`, whose `__init__.py` holds none, the namespace package `shop.ns`, and `shop.one`
/// with one module. `lint` is the rest of the `lint` table, `contracts` the contracts.
fn shop(name: &str, lint: &str, contracts: &str) -> Project {
    let p = Project::new(name);
    p.write(
        "heki.toml",
        &format!(
            "[lint]\nselect = [\"IMP201\", \"EFF201\", \"MUT201\", \"MUT204\", \"MUT206\"]\n{lint}\n{contracts}"
        ),
    )
    .write("shop/__init__.py", "")
    .write("shop/api/__init__.py", "VERSION = 1\n")
    .write(
        "shop/api/views.py",
        "from shop.db import engine\nfrom shop.db.tables import rows\n\n\n\
         def show() -> object:\n    return engine, rows()\n",
    )
    .write("shop/api/admin.py", "import os\n\nHOME = os.sep\n")
    .write("shop/db/__init__.py", "engine = 1\n")
    .write("shop/db/tables.py", "def rows() -> int:\n    return 1\n")
    .write("shop/one/__init__.py", "ONE = 1\n")
    .write("shop/one/only.py", "TWO = 2\n")
    .write("shop/empty/__init__.py", "")
    .write("shop/empty/a.py", "THREE = 3\n")
    .write("shop/ns/a.py", "FOUR = 4\n")
    .write(
        "shop/model.py",
        "class Order:\n    def __init__(self) -> None:\n        self.kind = 1\n\n    \
         def pay(self) -> None:\n        self.kind = 2\n",
    );
    p
}

const NO_DB: &str = "[[import-boundaries]]\nname = \"no-db\"\n";

/// Contracts naming a package alone in every key where that leaves reports out.
const ALONE: &str = r#"
[[import-boundaries]]
name = "no-db"
importers = ["shop.api"]
forbid-imports = ["shop.db", "shop.ns"]

[[import-boundaries]]
name = "relative"
importers = ["shop.model"]
relative-imports = ["shop.one"]

[[effect-boundaries]]
name = "pure"
scopes = ["shop.{api,db}"]
forbid = ["reads-environment"]

[[write-owners]]
name = "kind"
targets = ["shop.model.Order.kind"]
forbidden-writers = ["shop.api"]

[[read-owners]]
name = "kind"
targets = ["shop.model.Order.kind"]
forbidden-readers = ["shop.api"]

[[call-owners]]
name = "pay"
targets = ["shop.model.Order.pay"]
forbidden-callers = ["shop.api"]
"#;

/// An entry that names a package alone, whose `__init__.py` holds code, names something, and
/// leaves out the modules below the package: in the keys where that leaves reports out, it is a
/// warning that says what it names, how to name the modules, and how to say that the package is
/// meant. `unmatched-contract-entries` makes it an error or leaves it out.
#[test]
fn a_bare_package_with_modules_below_is_named() {
    let p = shop("alone_warned", "", ALONE);
    let (code, stdout, stderr) = p.heki(&["check"]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    let api = "names only `shop/api/__init__.py`, not the 2 modules below it: write `shop.api.*` for all of them";
    let module = "or `shop.api.__init__` if only the package is meant";
    let code_of = "or `{ modules = [\"shop.api\"] }` if only the package is meant";
    let expected = [
        format!("`forbidden-writers` entry `shop.api` of write-owners `kind` {api}, {code_of}"),
        format!("`forbidden-readers` entry `shop.api` of read-owners `kind` {api}, {code_of}"),
        format!("`forbidden-callers` entry `shop.api` of call-owners `pay` {api}, {code_of}"),
        format!("`scopes` entry `shop.{{api,db}}` of effect-boundaries `pure` {api}, {code_of}"),
        "`scopes` entry `shop.{api,db}` of effect-boundaries `pure` names only `shop/db/__init__.py`, not the module below it: write `shop.db.*` for both, or `{ modules = [\"shop.db\"] }` if only the package is meant".to_owned(),
        format!("`importers` entry `shop.api` of import-boundaries `no-db` {api}, {module}"),
        "`forbid-imports` entry `shop.db` of import-boundaries `no-db` names only `shop/db/__init__.py`, not the module below it: write `shop.db.*` for both, or `shop.db.__init__` if only the package is meant".to_owned(),
        "`forbid-imports` entry `shop.ns` of import-boundaries `no-db` names only the package `shop.ns`, not the module below it: write `shop.ns.*` for both".to_owned(),
        "`relative-imports` entry `shop.one` of import-boundaries `relative` names only `shop/one/__init__.py`, not the module below it: write `shop.one.*` for both, or `shop.one.__init__` if only the package is meant".to_owned(),
    ];
    assert_eq!(lines(&stderr, "warning: "), expected, "{stdout}{stderr}");
    assert!(lines(&stderr, "error: ").is_empty(), "{stderr}");
    assert!(
        stderr.contains(
            "`importers` entry `shop.api` of import-boundaries `no-db` (from heki.toml:7; contract at heki.toml:5) names only"
        ),
        "{stderr}"
    );
    let (_, _, stderr) = p.heki(&["check", "shop/api"]);
    assert!(reported(&stderr).is_empty(), "{stderr}");

    let p = shop(
        "alone_error",
        "unmatched-contract-entries = \"error\"\n",
        ALONE,
    );
    let (code, stdout, stderr) = p.heki(&["check"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    assert_eq!(lines(&stderr, "error: "), expected, "{stdout}{stderr}");
    let p = shop(
        "alone_ignored",
        "unmatched-contract-entries = \"ignore\"\n",
        ALONE,
    );
    let (code, stdout, stderr) = p.heki(&["check"]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    assert!(reported(&stderr).is_empty(), "{stderr}");
}

/// Contracts of one name and one entry are one line.
#[test]
fn a_bare_package_many_contracts_hold_is_one_line() {
    let one = "importers = [\"shop.api\"]\nforbid-imports = [\"shop.model\"]\n";
    let p = shop(
        "alone_many",
        "",
        &format!("{NO_DB}{one}\n[[import-boundaries]]\nname = \"other\"\n{one}"),
    );
    let (_, _, stderr) = p.heki(&["check"]);
    let warned = lines(&stderr, "warning: ");
    assert_eq!(warned.len(), 1, "{stderr}");
    assert!(
        warned[0].starts_with(
            "`importers` entry `shop.api` of import-boundaries `no-db` and `other` names only"
        ),
        "{stderr}"
    );
}

/// A package named alone is meant, and not reported, when its list names a module below it too
/// (also in a selector table), when another key of the contract names the package with its
/// modules, and when it is written as its `__init__` or in a table. A package without a module
/// below it, a module, and an entry of a key that allows leave no report out.
#[test]
fn a_bare_package_is_quiet_when_its_modules_are_named_or_it_is_meant() {
    let boundary = |keys: &str| format!("{NO_DB}{keys}\n");
    let effects = |scopes: &str| {
        format!(
            "[[effect-boundaries]]\nname = \"pure\"\nscopes = {scopes}\nforbid = [\"reads-environment\"]\n"
        )
    };
    let contracts = [
        boundary("importers = [\"shop.api\", \"shop.api.*\"]\nforbid-imports = [\"shop.model\"]"),
        boundary("importers = [\"shop.api\", \"shop.api.views\"]\nforbid-imports = [\"shop.model\"]"),
        boundary("importers = [\"shop.db.*\"]\nforbid-imports = [\"shop.db\"]"),
        boundary("importers = [\"shop.api.__init__\"]\nforbid-imports = [\"shop.db.__init__\"]"),
        boundary("importers = [\"shop.model\"]\nallow-imports = [\"shop.db\", \"shop.ns\"]"),
        boundary("importers = [\"shop.model\"]\nforbid-imports = [\"shop.db\", \"<project>\"]"),
        effects("[\"shop.api\", { modules = [\"shop.api.views\"] }]"),
        effects("[{ modules = [\"shop.api\"] }]"),
        "[[write-owners]]\nname = \"kind\"\ntargets = [\"shop.model.Order.kind\"]\nallowed-writers = [\"shop.api\", \"shop.model\"]\n".to_owned(),
    ];
    for contract in contracts {
        let p = shop(
            "alone_quiet",
            "unmatched-contract-entries = \"error\"\n",
            &contract,
        );
        let (code, stdout, stderr) = p.heki(&["check"]);
        assert!(reported(&stderr).is_empty(), "{contract}: {stderr}");
        assert_eq!(code, 0, "{contract}: {stdout}{stderr}");
    }
}

/// The modules a package named alone leaves out are those of the files below it that no other entry
/// of its list names, however that entry is written.
#[test]
fn a_bare_package_leaves_out_the_modules_no_other_entry_names() {
    let both = "the 2 modules below it: write `shop.api.*` for all of them, or";
    let one =
        "the module below it that no other entry names: write `shop.api.*` for all below it, or";
    for (others, left) in [
        ("shop.db.*", Some(both)),
        ("shop.*.views", Some(one)),
        ("shop.*.views\", \"*.admin", None),
        ("shop.?pi.*", None),
        ("shop.*", None),
    ] {
        for contract in [
            format!("{NO_DB}importers = [\"shop.api\", \"{others}\"]\nforbid-imports = [\"os\"]\n"),
            format!(
                "[[effect-boundaries]]\nname = \"pure\"\nscopes = [\"shop.api\", \"{others}\"]\nforbid = [\"reads-environment\"]\n"
            ),
        ] {
            let p = shop("alone_left_out", "", &contract);
            let (_, _, stderr) = p.heki(&["check"]);
            let warned = lines(&stderr, "warning: ");
            assert_eq!(
                warned.len(),
                usize::from(left.is_some()),
                "{contract}: {stderr}"
            );
            if let (Some(left), [line]) = (left, &warned[..]) {
                assert!(
                    line.contains(&format!("`shop/api/__init__.py`, not {left}")),
                    "{line}"
                );
            }
        }
    }
    // Each contract has its own list.
    let of =
        |importers: &str| format!("{NO_DB}importers = [{importers}]\nforbid-imports = [\"os\"]\n");
    let two = of("\"shop.api\", \"shop.*.views\"") + "\n" + &of("\"shop.api\"");
    let (_, _, stderr) = shop("alone_two_lists", "", &two).heki(&["check"]);
    let warned = lines(&stderr, "warning: ");
    assert_eq!(warned.len(), 2, "{stderr}");
    assert!(
        warned[0].contains(one) && warned[1].contains(both),
        "{stderr}"
    );
    // A package without a file is none of them.
    let p = Project::new("alone_namespace");
    p.write("pkg/__init__.py", "X = 1\n")
        .write("pkg/ns/a.py", "")
        .write(
            "heki.toml",
            "[[import-boundaries]]\nname = \"c\"\nimporters = [\"pkg\"]\nforbid-imports = [\"os\"]\n",
        );
    let (_, _, stderr) = p.heki(&["check"]);
    assert!(
        stderr.contains("not the module below it: write `pkg.*` for both, or"),
        "{stderr}"
    );
}

/// The reports of a check as `line path module`, sorted.
fn import_reports(p: &Project) -> Vec<String> {
    let (_, stdout, stderr) = p.heki(&["check", "--output-format", "concise"]);
    let mut out: Vec<String> = (stdout.lines())
        .filter(|l| l.contains("IMP201"))
        .map(str::to_owned)
        .collect();
    out.sort();
    assert!(!out.is_empty(), "{stdout}{stderr}");
    out
}

/// `package.__init__` in a key of module patterns is the package alone, as the bare name is:
/// the same reports. A name of a module is none written so, and a glob before it names nothing.
#[test]
fn package_init_names_the_package_alone() {
    for (key, bare, rest) in [
        ("importers", "shop.api", "forbid-imports = [\"os\"]"),
        ("forbid-imports", "shop.db", "importers = [\"shop.api.*\"]"),
        ("allow-imports", "shop.db", "importers = [\"shop.api.*\"]"),
        ("entry-packages", "shop.db", "importers = [\"shop.api.*\"]"),
        (
            "exclude",
            "shop.api.views",
            "importers = [\"shop.api.*\"]\nforbid-imports = [\"*\"]",
        ),
    ] {
        let reports = |entry: &str| {
            let contract = format!("{NO_DB}{key} = [\"{entry}\"]\n{rest}\n");
            let p = shop("package_init", "", &contract);
            p.write("shop/api/__init__.py", "import os\n\nSEP = os.sep\n");
            let (_, _, stderr) = p.heki(&["check"]);
            assert!(lines(&stderr, "error: ").is_empty(), "{contract}: {stderr}");
            import_reports(&p)
        };
        assert_eq!(reports(bare), reports(&format!("{bare}.__init__")), "{key}");
    }
    let p = shop(
        "package_init_pair",
        "",
        &format!(
            "{NO_DB}importers = [\"shop.api.*\"]\nforbid-imports = [\"shop.db.*\"]\n\
             exclude = [{{ importer = \"shop.api.views\", imported = \"shop.db.__init__\" }}]\n"
        ),
    );
    let reports = import_reports(&p);
    assert_eq!(reports.len(), 1, "{reports:?}");
    assert!(reports[0].contains("shop.db.tables"), "{reports:?}");
    let p = shop(
        "package_init_nothing",
        "",
        &format!(
            "{NO_DB}importers = [\"shop.*.__init__\"]\n\
             forbid-imports = [\"shop.model.Order.__init__\"]\n"
        ),
    );
    let (code, _, stderr) = p.heki(&["check"]);
    assert_eq!(code, 1, "{stderr}");
    assert_eq!(
        reported(&stderr),
        [
            "`importers` entry `shop.*.__init__` of import-boundaries `no-db` names no module in the analyzed files",
            "`forbid-imports` entry `shop.model.Order.__init__` of import-boundaries `no-db` names no module in the analyzed files",
        ],
        "{stderr}"
    );
}

/// An entry of `importers` or `entry-packages` can name project code only, so one whose first
/// name no module has is an error, as one of `scopes` is, and names the modules like it. So is
/// one name of a `{...}` group. A first name with a glob may match a module to come, a group with
/// an empty alternative is one name, a namespace package and a package below a source root are
/// modules, and a run over a part of the project judges nothing.
#[test]
fn an_importer_outside_the_project_is_an_error() {
    let importers = |entry: &str| {
        shop(
            "importer_outside",
            "",
            &format!("{NO_DB}importers = [\"{entry}\"]\nforbid-imports = [\"os.path\"]\n"),
        )
    };
    let of = "of import-boundaries `no-db`";
    for (entry, text) in [
        (
            "shoop.api.*",
            "names no module in the analyzed files; `shop.api.*` exists",
        ),
        (
            "{shop,gen}.api.*",
            "lists `gen.api.*`, which names no module in the analyzed files",
        ),
        ("gen{,_x}.*", "names no module in the analyzed files"),
    ] {
        let p = importers(entry);
        let (code, stdout, stderr) = p.heki(&["check"]);
        assert_eq!(code, 1, "{stdout}{stderr}");
        assert_eq!(
            lines(&stderr, "error: "),
            [format!("`importers` entry `{entry}` {of} {text}")],
            "{stderr}"
        );
        let (code, _, stderr) = p.heki(&["check", "shop/api"]);
        assert_eq!(code, 0, "{stderr}");
        assert!(reported(&stderr).is_empty(), "{stderr}");
    }
    for entry in ["*_x.*", "shop.ns.*", "shop{,_gen}.*"] {
        let p = importers(entry);
        let (code, stdout, stderr) = p.heki(&["check"]);
        assert_eq!(code, 0, "{stdout}{stderr}");
        assert!(reported(&stderr).is_empty(), "{entry}: {stderr}");
    }
    let p = shop(
        "entry_package_outside",
        "",
        &format!("{NO_DB}entry-packages = [\"shoop.api\"]\n"),
    );
    let (code, _, stderr) = p.heki(&["check"]);
    assert_eq!(code, 1, "{stderr}");
    assert_eq!(
        lines(&stderr, "error: "),
        [format!(
            "`entry-packages` entry `shoop.api` {of} names no package with modules below it in the analyzed files; `shop.api` exists"
        )],
        "{stderr}"
    );
    let p = Project::new("importer_src_layout");
    p.write(
        "heki.toml",
        &format!("{NO_DB}importers = [\"app.web.*\"]\nforbid-imports = [\"os\"]\n"),
    )
    .write("pyproject.toml", "[project]\nname = \"app\"\n")
    .write("src/app/__init__.py", "")
    .write("src/app/web/views.py", "X = 1\n");
    let (code, stdout, stderr) = p.heki(&["check"]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    assert!(reported(&stderr).is_empty(), "{stderr}");
}

/// A module pattern that names nothing comes with the patterns like it that name something: with
/// a name misspelt at any place, and below the package that holds the modules of its name, where
/// the source root is missing. A scope gets them when no function is like it.
#[test]
fn a_module_entry_names_the_modules_like_it() {
    let nearest = |p: &Project| -> Vec<String> {
        let (_, _, stderr) = p.heki(&["check"]);
        (reported(&stderr).iter())
            .map(|l| l.split_once("in the analyzed files").unwrap().1.to_owned())
            .collect()
    };
    let p = shop(
        "modules_alike",
        "",
        &format!(
            "{NO_DB}importers = [\"shoop.api.*\", \"shop.apii.*\", \"shop.api.viewz\", \"zzz.api.*\", \
             \"shoop.zzz\"]\nforbid-imports = [\"shop.dbb.engine\", \"shop.dbb.zzz\"]\n\
             entry-packages = [\"*.zzz\"]\n\n\
             [[effect-boundaries]]\nname = \"pure\"\nscopes = [\"shoop.api.*\", \"zzz.api.*\", \"shoop.db\"]\n\
             forbid = [\"reads-environment\"]\n"
        ),
    );
    assert_eq!(
        nearest(&p),
        [
            "; `shop.api.*` exists",
            "",
            "; `shop.db` exists",
            "; `shop.api.*` exists",
            "; `shop.api.*` exists",
            "; `shop.api.views` exists",
            "",
            "",
            "; `shop.db.engine` exists",
            "",
            "",
        ]
    );
    let p = Project::new("modules_alike_below");
    p.write(
        "heki.toml",
        &format!("{NO_DB}importers = [\"shop.api.*\"]\nforbid-imports = [\"os\"]\n"),
    )
    .write("backend/__init__.py", "")
    .write("backend/shop/api/views.py", "X = 1\n")
    .write("other/shop/api/views.py", "X = 1\n")
    .write("other/myshop/api/views.py", "X = 1\n");
    assert_eq!(
        nearest(&p),
        ["; `backend.shop.api.*` or `other.shop.api.*` exist"]
    );
    // A directory whose name is no pattern is no suggestion, and no invalid configuration.
    let p = Project::new("modules_alike_broken");
    p.write(
        "heki.toml",
        "[[import-boundaries]]\nname = \"abs\"\nrelative-imports = [\"shop.api.*\"]\n\n\
         [[effect-boundaries]]\nname = \"pure\"\nscopes = [\"shop.api.*\"]\n\
         forbid = [\"reads-environment\"]\n",
    )
    .write("broken[/shop/api/views.py", "X = 1\n")
    .write("other/shop/api/views.py", "X = 1\n");
    assert_eq!(nearest(&p), ["; `other.shop.api.*` exists"; 2]);
}

/// A namespace package has no code of its own: named alone where a contract lists the code it
/// judges or allows, it names nothing.
#[test]
fn a_namespace_package_alone_guards_nothing() {
    let p = shop(
        "namespace_alone",
        "",
        &format!(
            "{NO_DB}importers = [\"shop.ns\"]\nforbid-imports = [\"os\"]\n\n\
             [[effect-boundaries]]\nname = \"pure\"\nscopes = [\"shop.ns\"]\n\
             forbid = [\"reads-environment\"]\n"
        ),
    );
    let (code, _, stderr) = p.heki(&["check"]);
    assert_eq!(code, 1, "{stderr}");
    let only = "names only the package `shop.ns`, which has no `__init__.py` in the analyzed files: `shop.ns.*` names the package and the modules below it";
    assert_eq!(
        lines(&stderr, "error: "),
        [
            format!("`scopes` entry `shop.ns` of effect-boundaries `pure` {only}"),
            format!("`importers` entry `shop.ns` of import-boundaries `no-db` {only}"),
        ],
        "{stderr}"
    );
}

/// An entry naming an empty package names something still when it names other code too: a
/// function of that name, which a short entry names in any module. A module of
/// `relative-imports` is one the code imports, which an empty package is as much as any.
#[test]
fn an_empty_package_entry_naming_a_function_too_names_it() {
    let p = Project::new("unmatched_empty_package_function");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n\
         [[tool.heki.effect-boundaries]]\nname = \"pure\"\nscopes = [\"app\"]\n\
         forbid = [\"reads-environment\"]\n\n\
         [[tool.heki.write-owners]]\nname = \"debug\"\ntargets = [\"main.Settings.debug\"]\n\
         allowed-writers = [\"app\"]\n\n\
         [[tool.heki.import-boundaries]]\nname = \"local\"\nimporters = [\"main\"]\n\
         allow-imports = [\"os\"]\nrelative-imports = [\"app\"]\n",
    )
    .write("app/__init__.py", "")
    .write(
        "main.py",
        "import os\n\n\nclass Settings:\n    debug = False\n\n\n\
         def app(settings: Settings) -> None:\n    settings.debug = bool(os.environ.get(\"DEBUG\"))\n",
    );
    let (_, stdout, stderr) = p.heki(&["check", "--output-format", "concise"]);
    assert!(reported(&stderr).is_empty(), "{stderr}");
    // The scope holds `app`, which reads the environment.
    assert!(stdout.contains("main.py:9:27: EFF201"), "{stdout}");
    assert!(!stdout.contains("MUT201"), "{stdout}");
}

const SHAPES_MODEL: &str = "\
from typing import Protocol


class Base:
    def __init__(self) -> None:
        self.base_attr = 1


class Field(Base):
    kind: str = \"str\"

    def replace_type(self, kind: str) -> None:
        self.kind = kind

    def __deepcopy__(self, memo: dict) -> \"Field\":
        return self


class Dynamic:
    def __init__(self, **values: object) -> None:
        for name, value in values.items():
            setattr(self, name, value)


class Host(Protocol):
    def run(self) -> None: ...


def helper() -> None:
    pass
";

const SHAPES_STORE: &str = "\
from pkg.model import Field

KEY = \"_cache\"


def save(field: Field) -> None:
    field.__dict__[KEY] = 1


def peek(field: Field) -> object:
    return field.__dict__.get(\"_peeked\")


def save_all(fields: list) -> None:
    for field in fields:
        save(field)


def touch(obj) -> None:
    obj.__dict__[\"_touched\"] = 1


def fill(obj, name: str) -> None:
    setattr(obj, name, 1)
";

const SHAPES_CONFIG: &str = r#"[project]
name = "t"

[[tool.heki.write-owners]]
name = "writes"
targets = [
    "pkg.model.Field.kind",
    "pkg.model.Field.base_attr",
    "pkg.model.Field._cache",
    "pkg.model.Field._peeked",
    "pkg.model.Field._touched",
    "pkg.model.Field._*",
    "pkg.model.Dynamic.anything",
    'pkg.model.Field.extras["k"]',
    "pkg.model.F*.kind",
    "pkg.model.*Store._x",
    "pkg.model.Field.gone",
    "pkg.models.Field.kind",
    "pkg.gone.*Store._x",
]
allowed-writers = [
    "pkg.store",
    "pkg.store.save",
    "pkg.model.Field",
    "pkg.model.helper.*",
    "pkg.*.helper_*",
    "pkg.store.sav",
    "pkg.gone",
    "pkg.*.gone_function",
    { methods = "__deepcopy__" },
    { methods = "__*__" },
    { methods = "__deep_copy__" },
    "Field.__deep_copy__",
]
allowed-protocols = ["pkg.model.Host", "pkg.model.Hots", "pkg.model.Field", "pkg.model.Gone"]

[[tool.heki.read-owners]]
name = "reads"
targets = ["pkg.model.Field.kind"]
allowed-readers = ["pkg.store"]
forbidden-readers = ["pkg.model.*", "pkg.views.*"]

[[tool.heki.call-owners]]
targets = [
    "pkg.model.Field.replace_type",
    "pkg.model.Field",
    "pkg.model.Field.removed_method",
]
allowed-callers = ["pkg.store"]

[[tool.heki.effect-boundaries]]
name = "pure"
scopes = ["pkg.store", "pkg.render"]
forbid-writes = ["pkg.model.Field.kind", "pkg.model.Field.nope"]

[[tool.heki.invalidation]]
name = "announce"
targets = ["pkg.model.Field.kind"]
invalidators = ["pkg.model.Field.replace_type", "pkg.model.Field.announce"]
allowed-writers = ["pkg.store.save"]

[[tool.heki.write-owners]]
name = "again"
targets = ["pkg.model.Field.gone"]
allowed-writers = ["pkg.store"]
"#;

/// Each kind of entry is judged by what its rule matches. Not reported: an attribute the class
/// body declares, one a project base sets on `self`, a constant `__dict__` key the code writes
/// on an object of the class (a key it only reads is reported), a name written on an object heki cannot type, any name
/// of a class that stores attributes named at run time, a glob attribute of a class that exists,
/// a glob class in a module that exists, a function, a class, the functions a glob names inside
/// a function that exists, a glob held by a glob, a module scope, and an allowed method name or
/// method name glob. A name computed at run time on an object heki
/// cannot type gives no class any name. Reported once per
/// key and text, naming every contract that holds it (an unnamed one by its position), with the
/// names one part of the entry away: the same holder and a like last part, or the same last part
/// and a like holder.
#[test]
fn each_kind_of_entry_is_judged_by_what_its_rule_matches() {
    let p = Project::new("unmatched_shapes");
    p.write("pyproject.toml", SHAPES_CONFIG)
        .write("pkg/__init__.py", "")
        .write("pkg/model.py", SHAPES_MODEL)
        .write("pkg/store.py", SHAPES_STORE);
    let (_, stdout, stderr) = p.heki(&["check"]);
    assert_eq!(
        reported(&stderr),
        [
            "`targets` entry `pkg.model.Field._peeked` of write-owners `writes` names no attribute, method, or `__dict__` key of `pkg.model.Field` in the analyzed files",
            "`targets` entry `pkg.model.Field.extras[\"k\"]` of write-owners `writes` names no attribute, method, or `__dict__` key of `pkg.model.Field` in the analyzed files",
            "`targets` entry `pkg.model.Field.gone` of write-owners `writes` and `again` names no attribute, method, or `__dict__` key of `pkg.model.Field` in the analyzed files",
            "`targets` entry `pkg.models.Field.kind` of write-owners `writes` names no class in the analyzed files; `pkg.model.Field.kind` exists",
            "`targets` entry `pkg.gone.*Store._x` of write-owners `writes` names no class in the analyzed files",
            "`allowed-writers` entry `pkg.store.sav` of write-owners `writes` names no function or method in the analyzed files; `pkg.store.save` or `pkg.store.save_all` exist",
            "`allowed-writers` entry `pkg.gone` of write-owners `writes` names no function or method in the analyzed files",
            "`allowed-writers` entry `pkg.*.gone_function` of write-owners `writes` names no function or method in the analyzed files",
            "`allowed-writers` entry `{ methods = \"__deep_copy__\" }` of write-owners `writes` selects no function: `methods = __deep_copy__` names none",
            "`allowed-writers` entry `Field.__deep_copy__` of write-owners `writes` names no function or method in the analyzed files; `Field.__deepcopy__` exists",
            "`allowed-protocols` entry `pkg.model.Hots` of write-owners `writes` names no class in the analyzed files; `pkg.model.Host` exists",
            "`allowed-protocols` entry `pkg.model.Gone` of write-owners `writes` names no class in the analyzed files",
            "`forbidden-readers` entry `pkg.views.*` of read-owners `reads` names no function or method in the analyzed files",
            "`targets` entry `pkg.model.Field.removed_method` of call-owners `pkg.model.Field.replace_type +2` names no function, method, or class in the analyzed files",
            "`scopes` entry `pkg.render` of effect-boundaries `pure` names no module, class, or function in the analyzed files",
            "`forbid-writes` entry `pkg.model.Field.nope` of effect-boundaries `pure` names no attribute, method, or `__dict__` key of `pkg.model.Field` in the analyzed files",
            "`invalidators` entry `pkg.model.Field.announce` of invalidation `announce` names no function or method in the analyzed files",
        ],
        "{stdout}{stderr}"
    );
}

/// An entry of a key whose entries name classes is judged by the classes it matches, a glob
/// one too: a glob no class matches names no class, also where its module holds other
/// classes or a function the glob matches, or where no part is written out before it.
#[test]
fn a_glob_class_entry_is_judged_by_the_classes_it_matches() {
    let p = Project::new("unmatched_class_globs");
    p.write(
        "pyproject.toml",
        r#"[project]
name = "t"

[[tool.heki.write-owners]]
name = "fields"
targets = ["pkg.model.Field.x"]
allowed-writers = ["*"]
allowed-protocols = ["pkg.model.Absent*", "pkg.*.Field", "pkg.*.Nothing*", "pkg.model.Missing*", "pkg.model.Gone", "pkg.model.F*", "pkg.model.help*", "pkg.model.Nothing*", "*Field"]

[[tool.heki.read-owners]]
name = "reads"
targets = ["pkg.model.Field.x"]
allowed-readers = ["*"]
allowed-protocols = ["*Absent"]
"#,
    )
    .write("pkg/__init__.py", "")
    .write(
        "pkg/model.py",
        "class Field:\n    x = 1\n\n\ndef helper() -> None:\n    pass\n",
    );
    let (_, stdout, stderr) = p.heki(&["check"]);
    assert_eq!(
        lines(&stderr, "warning: "),
        [
            "`allowed-protocols` entry `pkg.model.Absent*` of write-owners `fields` names no class in the analyzed files",
            "`allowed-protocols` entry `pkg.*.Nothing*` of write-owners `fields` names no class in the analyzed files",
            "`allowed-protocols` entry `pkg.model.Missing*` of write-owners `fields` names no class in the analyzed files",
            "`allowed-protocols` entry `pkg.model.Gone` of write-owners `fields` names no class in the analyzed files",
            "`allowed-protocols` entry `pkg.model.help*` of write-owners `fields` names no class in the analyzed files",
            "`allowed-protocols` entry `pkg.model.Nothing*` of write-owners `fields` names no class in the analyzed files",
            "`allowed-protocols` entry `*Absent` of read-owners `reads` names no class in the analyzed files",
        ],
        "{stdout}{stderr}"
    );
}

/// A `{...}` group in the holder of a `Class.attr` target may hold dotted alternatives, as a
/// module glob can: `pkg.{a.Base,a.Sub}.only_sub` names the attribute of both classes (of
/// `Base` through its subclass) and is no error, while each alternative that is no class is
/// one.
#[test]
fn a_holder_brace_may_hold_dotted_alternatives() {
    let p = Project::new("unmatched_dotted_brace_holder");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT203\"]\n\
         unmatched-contract-entries = \"error\"\n\n\
         [[tool.heki.read-owners]]\nname = \"dotted\"\n\
         targets = [\"pkg.{a.Base,a.Sub}.only_sub\"]\nallowed-readers = [\"pkg.a\"]\n\n\
         [[tool.heki.read-owners]]\nname = \"gone\"\n\
         targets = [\"pkg.{a.Gone,a.Nope}.only_sub\"]\nallowed-readers = [\"pkg.a\"]\n",
    )
    .write("pkg/__init__.py", "")
    .write(
        "pkg/a.py",
        "class Base:\n    pass\n\n\nclass Sub(Base):\n    only_sub = 1\n",
    )
    .write(
        "pkg/b.py",
        "from pkg.a import Sub\n\n\ndef read(s: Sub) -> int:\n    return s.only_sub\n",
    );
    let (code, stdout, stderr) = p.heki(&["check"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    assert_eq!(
        lines(&stderr, "error: "),
        [
            "`targets` entry `pkg.{a.Gone,a.Nope}.only_sub` of read-owners `gone` lists `pkg.a.Gone.only_sub` and `pkg.a.Nope.only_sub`, which name no class in the analyzed files"
        ],
        "{stdout}{stderr}"
    );
    assert!(
        stdout.contains("outside the read owners of `dotted`"),
        "{stdout}{stderr}"
    );
}

const BRACES_STORE: &str = "\
class Base:
    a = 1
    b = 2

    def op(self) -> None:
        pass


def run(base: Base) -> None:
    base.op()


def outer() -> None:
    def inner() -> None:
        pass

    inner()
";

/// A project of `pkg.store`, a class `pkg.dyn:Dyn` the code gives attributes named at run time,
/// and a namespace package `pkg.zz` (no `__init__.py`) with a module below it, judging the
/// contracts `contracts` under `unmatched-contract-entries = "error"`.
fn braces_project(name: &str, select: &str, contracts: &str) -> Project {
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        &format!(
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = {select}\n\
             unmatched-contract-entries = \"error\"\n\n{contracts}"
        ),
    )
    .write("pkg/__init__.py", "")
    .write("pkg/store.py", BRACES_STORE)
    .write(
        "pkg/dyn.py",
        "class Dyn:\n    def __init__(self, name: str) -> None:\n        setattr(self, name, 1)\n",
    )
    .write("pkg/zz/mod.py", "def f() -> None:\n    pass\n");
    p
}

const BRACES_CONTRACTS: &str = r#"
[[tool.heki.write-owners]]
name = "writes"
targets = ["pkg.store.Base.{a,zz}[\"k\"]"]
allowed-writers = ["pkg.store.run"]

[[tool.heki.read-owners]]
name = "reads"
targets = ["pkg.store.Base.{a,c}", "pkg.{store,gone}.Base.{a,zz}", "pkg.dyn.Dyn.{x,y}"]
allowed-readers = ["pkg.store.run"]

[[tool.heki.call-owners]]
name = "calls"
targets = ["pkg.store.Base.op", "pkg.store.{run,gone}"]
allowed-callers = [
    "pkg.store.outer.*",
    "pkg{,.zz.mod}.f",
    "pkg.zz.*",
    "pkg.store.missing{,_too}",
    "pkg.gone.*",
    "pkg.store.Base.{c,d}",
    "pkg.store.{outr,outter}",
    "pkg.store.{run,gone_a,gone_b,gone_c,gone_d}",
]
"#;

/// Braces are taken first. A group without an empty alternative lists names, each judged
/// (in a `Class.attr` target without its key):
/// the error lists those naming nothing, one line per what they name none of. A group with an
/// empty alternative is one name with its extensions, which names something when one of them
/// does: `pkg.f` or `pkg.zz.mod.f`. `pkg.zz.*` names the modules below the namespace package
/// `pkg.zz`.
#[test]
fn braces_list_names_or_extend_one() {
    let p = braces_project(
        "unmatched_braces",
        "[\"MUT201\", \"MUT203\", \"MUT204\"]",
        BRACES_CONTRACTS,
    );
    let (code, stdout, stderr) = p.heki(&["check"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    assert_eq!(
        lines(&stderr, "error: "),
        [
            "`targets` entry `pkg.store.Base.{a,zz}[\"k\"]` of write-owners `writes` lists `pkg.store.Base.zz[\"k\"]`, which names no attribute, method, or `__dict__` key of `pkg.store.Base` in the analyzed files",
            "`targets` entry `pkg.store.Base.{a,c}` of read-owners `reads` lists `pkg.store.Base.c`, which names no attribute, method, or `__dict__` key of `pkg.store.Base` in the analyzed files",
            "`targets` entry `pkg.{store,gone}.Base.{a,zz}` of read-owners `reads` lists `pkg.store.Base.zz`, which names no attribute, method, or `__dict__` key of `pkg.store.Base` in the analyzed files",
            "`targets` entry `pkg.{store,gone}.Base.{a,zz}` of read-owners `reads` lists `pkg.gone.Base.a` and `pkg.gone.Base.zz`, which name no class in the analyzed files; `pkg.store.Base.a` exists",
            "`targets` entry `pkg.dyn.Dyn.{x,y}` of read-owners `reads` lists `pkg.dyn.Dyn.x` and `pkg.dyn.Dyn.y`, which name no attribute, method, or `__dict__` key of `pkg.dyn.Dyn` in the analyzed files, unless they are ones the code names at run time",
            "`targets` entry `pkg.store.{run,gone}` of call-owners `calls` lists `pkg.store.gone`, which names no function, method, or class in the analyzed files",
            "`allowed-callers` entry `pkg.store.missing{,_too}` of call-owners `calls` names no function or method in the analyzed files",
            "`allowed-callers` entry `pkg.gone.*` of call-owners `calls` names no function or method in the analyzed files",
            "`allowed-callers` entry `pkg.store.Base.{c,d}` of call-owners `calls` lists `pkg.store.Base.c` and `pkg.store.Base.d`, which name no function or method in the analyzed files",
            "`allowed-callers` entry `pkg.store.{outr,outter}` of call-owners `calls` lists `pkg.store.outr` and `pkg.store.outter`, which name no function or method in the analyzed files; `pkg.store.outer` exists",
            "`allowed-callers` entry `pkg.store.{run,gone_a,gone_b,gone_c,gone_d}` of call-owners `calls` lists `pkg.store.gone_a`, `pkg.store.gone_b`, `pkg.store.gone_c`, and 1 more, which name no function or method in the analyzed files",
        ],
        "{stdout}{stderr}"
    );
}

/// A glob holder is judged by the parts written out before its first glob: `pkg.zz.*` needs
/// a module `pkg.zz` or one below it (the namespace package has one), and `pkg.*.run_*` needs
/// `pkg`. A glob without a written-out part (`*_helper`, `*.run_*`) is not judged, and a glob in
/// the last part needs what holds it.
#[test]
fn a_glob_holder_is_judged_by_its_written_out_prefix() {
    let contracts = r#"
[[tool.heki.call-owners]]
name = "calls"
targets = ["pkg.store.Base.op"]
allowed-callers = [
    "pkg.zz.*",
    "pkg.*.run_*",
    "*_helper",
    "*.run_*",
    "pkg.store.Base.*",
    "pkg.gone.*",
    "gone.*.x*",
    "pkg.store.Gone.*",
]
"#;
    let p = braces_project("unmatched_glob_holder", "[\"MUT204\"]", contracts);
    let (code, stdout, stderr) = p.heki(&["check"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    assert_eq!(
        lines(&stderr, "error: "),
        [
            "`allowed-callers` entry `pkg.gone.*` of call-owners `calls` names no function or method in the analyzed files",
            "`allowed-callers` entry `gone.*.x*` of call-owners `calls` names no function or method in the analyzed files",
            "`allowed-callers` entry `pkg.store.Gone.*` of call-owners `calls` names no function or method in the analyzed files",
        ],
        "{stdout}{stderr}"
    );
}

const FOLDED_MAIN: &str = r#"[project]
name = "t"

[tool.heki]
include = ["contracts/more.toml"]

[tool.heki.lint]
select = ["MUT204", "IMP201"]
unmatched-contract-entries = "error"

[tool.heki.groups]
callers = ["pkg.store.outer.*", "pkg.store.{outr,outter}", "pkg.zz.*", "pkg.gone.*"]

[[tool.heki.call-owners]]
name = "main"
targets = ["pkg.store.Base.op"]
allowed-callers = ["pkg.store.run", "@callers"]
"#;

const FOLDED_INCLUDED: &str = r#"[groups]
stale = ["pkg.store.{run,gone}"]
more-callers = [
    "pkg.{store,gone}.run",
    "pkg.zz.*",
    "pkg.gone_dir.*",
]
modules = ["pkg.{store,gone_m}", "pkg.gone_pkg.*"]

[[call-owners]]
name = "included"
targets = ["pkg.store.{run,gone}"]
allowed-callers = ["pkg.store.Base.{op,c}", "pkg.zz.*", "pkg.gone_too.*", "@more-callers"]

[[import-boundaries]]
name = "imports"
importers = ["@modules"]
allow-imports = ["os"]
"#;

/// An entry a group or an included file writes into a contract is judged as one written in the
/// contract: its braces taken first, a glob holder by its written-out prefix, a module pattern
/// by its first name. The line names the group and the file and line of the entry, and a group
/// no contract uses is reported without judging its entries.
#[test]
fn entries_from_groups_and_included_files_are_judged_alike() {
    let p = braces_project("unmatched_folded", "[]", "");
    p.write("pyproject.toml", FOLDED_MAIN)
        .write("contracts/more.toml", FOLDED_INCLUDED);
    let (code, stdout, stderr) = p.heki(&["check"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    assert_eq!(
        lines_as_written(&stderr, "error: "),
        [
            "the group `stale` (contracts/more.toml:2) is used by no contract",
            "`allowed-callers` entry `pkg.store.{outr,outter}` of call-owners `main` (from group `callers` at pyproject.toml:12; contract at pyproject.toml:14) lists `pkg.store.outr` and `pkg.store.outter`, which name no function or method in the analyzed files; `pkg.store.outer` exists",
            "`allowed-callers` entry `pkg.gone.*` of call-owners `main` (from group `callers` at pyproject.toml:12; contract at pyproject.toml:14) names no function or method in the analyzed files",
            "`targets` entry `pkg.store.{run,gone}` of call-owners `included` (from contracts/more.toml:12; contract at contracts/more.toml:10) lists `pkg.store.gone`, which names no function, method, or class in the analyzed files",
            "`allowed-callers` entry `pkg.store.Base.{op,c}` of call-owners `included` (from contracts/more.toml:13; contract at contracts/more.toml:10) lists `pkg.store.Base.c`, which names no function or method in the analyzed files",
            "`allowed-callers` entry `pkg.gone_too.*` of call-owners `included` (from contracts/more.toml:13; contract at contracts/more.toml:10) names no function or method in the analyzed files",
            "`allowed-callers` entry `pkg.{store,gone}.run` of call-owners `included` (from group `more-callers` at contracts/more.toml:4; contract at contracts/more.toml:10) lists `pkg.gone.run`, which names no function or method in the analyzed files; `pkg.store.run` exists",
            "`allowed-callers` entry `pkg.gone_dir.*` of call-owners `included` (from group `more-callers` at contracts/more.toml:6; contract at contracts/more.toml:10) names no function or method in the analyzed files",
            "`importers` entry `pkg.{store,gone_m}` of import-boundaries `imports` (from group `modules` at contracts/more.toml:8; contract at contracts/more.toml:15) lists `pkg.gone_m`, which names no module in the analyzed files",
            "`importers` entry `pkg.gone_pkg.*` of import-boundaries `imports` (from group `modules` at contracts/more.toml:8; contract at contracts/more.toml:15) names no module in the analyzed files",
        ],
        "{stdout}{stderr}"
    );
    let (code, json, stderr) = p.heki(&["recommend", "--output-format", "json"]);
    assert_eq!(code, 0, "{json}{stderr}");
    let report: serde_json::Value = serde_json::from_str(&json).unwrap();
    let entry = (report["unmatched_entries"].as_array().unwrap().iter())
        .find(|e| e["entry"] == "pkg.{store,gone}.run")
        .unwrap_or_else(|| panic!("{json}"));
    assert_eq!(entry["alternatives"], serde_json::json!(["pkg.gone.run"]));
    assert_eq!(
        entry["written_at"],
        serde_json::json!([{"file": "contracts/more.toml", "line": 4, "group": "more-callers"}])
    );
}

const PROJECT_FIRST_CONTRACTS: &str = r#"
[[tool.heki.effect-boundaries]]
name = "pure"
scopes = ["pkg.store"]
forbid-reads = ["pkg.store.Base.a", "sys.platform", "Absent.nothing", "pkg.store.Base.gone"]
forbid-calls = ["pkg.store.run", "os.getenv", "pkg.store.gone"]
allow-calls = ["pkg.store", "json.*", "pkg.gone"]

[[tool.heki.readonly-returns]]
name = "shared"
producers = [
    "pkg.store.run",
    "pkg.store.Base.a",
    "json.loads",
    "Absent.whatever",
    "pkg.store.Base.gone",
    "pkg.gone",
    "pkg.store.gone",
    "pkg.store",
    "pkg",
]

[[tool.heki.import-boundaries]]
name = "imports"
importers = ["pkg.store", "pkg.zz", "tests.*", "pkg.gone"]
exclude = [
    "pkg.dyn",
    "pkg.gone_exempt",
    { importer = "pkg.store", imported = "os" },
    { importer = "tests", imported = "pkg.store" },
    { importer = "pkg.store", imported = "pkg.gone_pair" },
    { importer = "pkg.gone_importer", imported = "os" },
    { importer = "pkg.store", imported = "pkg.gone_table" },
]
allow-imports = ["<stdlib>", "os", "pkg.store.Base", "pkg.zz.mod", "pkg.*", "pkg.gone_module.Name"]
relative-imports = ["pkg.store", "pkg.gone_relative.*"]

[[tool.heki.import-boundaries]]
name = "forbidden"
forbid-imports = ["pkg.store", "pkg.gone_forbidden", "requests.sessions"]
entry-packages = ["pkg", "pkg.zz", "pkg.store", "pkg.gone_entry.*"]
"#;

/// The keys that may name code outside the project by its full name are judged when an entry's
/// first name is a module of the project: an effect boundary's read and call targets and
/// allowed callees, the producers of `readonly-returns` (a function or an attribute), and the
/// imported modules of `import-boundaries` (each side of an import pair of `exclude`, a namespace
/// package naming a module). `sys.platform`, `Absent.nothing`, `<stdlib>`, and a forbidden
/// third-party module the project never imports are not judged. An `importers` entry is judged
/// whatever its first name (`tests.*`), and a namespace package named alone there has no code of
/// its own. An `entry-packages` entry is judged whatever its first name too, as a package with a
/// module below it: a package or a namespace package with a module below it is one, a module is
/// not. A baseline records none of them and hides none.
#[test]
fn entries_whose_first_name_is_a_project_module_are_judged() {
    let p = braces_project(
        "unmatched_project_first",
        "[\"EFF201\", \"MUT202\", \"IMP201\"]",
        PROJECT_FIRST_CONTRACTS,
    );
    let expected = [
        "`forbid-reads` entry `pkg.store.Base.gone` of effect-boundaries `pure` names no attribute, method, or `__dict__` key of `pkg.store.Base` in the analyzed files",
        "`forbid-calls` entry `pkg.store.gone` of effect-boundaries `pure` names no function, method, or class in the analyzed files",
        "`allow-calls` entry `pkg.gone` of effect-boundaries `pure` names no module, class, or function in the analyzed files",
        "`producers` entry `pkg.store.Base.gone` of readonly-returns `shared` names no function, method, or attribute in the analyzed files",
        "`producers` entry `pkg.gone` of readonly-returns `shared` names no function, method, or attribute in the analyzed files",
        "`producers` entry `pkg.store.gone` of readonly-returns `shared` names no function, method, or attribute in the analyzed files",
        "`producers` entry `pkg.store` of readonly-returns `shared` names no function, method, or attribute in the analyzed files",
        "`producers` entry `pkg` of readonly-returns `shared` names no function, method, or attribute in the analyzed files",
        "`importers` entry `pkg.zz` of import-boundaries `imports` names only the package `pkg.zz`, which has no `__init__.py` in the analyzed files: `pkg.zz.*` names the package and the modules below it",
        "`importers` entry `tests.*` of import-boundaries `imports` names no module in the analyzed files",
        "`importers` entry `pkg.gone` of import-boundaries `imports` names no module in the analyzed files",
        "`exclude` entry `pkg.gone_exempt` of import-boundaries `imports` names no module in the analyzed files",
        "`exclude` entry `{ importer = \"pkg.store\", imported = \"pkg.gone_pair\" }` of import-boundaries `imports` names no module in the analyzed files",
        "`exclude` entry `{ importer = \"pkg.gone_importer\", imported = \"os\" }` of import-boundaries `imports` names no module in the analyzed files",
        "`exclude` entry `{ importer = \"pkg.store\", imported = \"pkg.gone_table\" }` of import-boundaries `imports` names no module in the analyzed files",
        "`allow-imports` entry `pkg.gone_module.Name` of import-boundaries `imports` names no module in the analyzed files",
        "`relative-imports` entry `pkg.gone_relative.*` of import-boundaries `imports` names no module in the analyzed files",
        "`forbid-imports` entry `pkg.gone_forbidden` of import-boundaries `forbidden` names no module in the analyzed files",
        "`entry-packages` entry `pkg.store` of import-boundaries `forbidden` names no package with modules below it in the analyzed files",
        "`entry-packages` entry `pkg.gone_entry.*` of import-boundaries `forbidden` names no package with modules below it in the analyzed files",
    ];
    let (code, stdout, stderr) = p.heki(&["check"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    assert_eq!(lines(&stderr, "error: "), expected, "{stdout}{stderr}");

    let baseline = ["--baseline", "heki-baseline.toml"];
    let (code, stdout, stderr) = p.heki(&[&["check", "--update-baseline"][..], &baseline].concat());
    assert_eq!(code, 0, "{stdout}{stderr}");
    assert!(
        !p.read("heki-baseline.toml").contains("gone"),
        "{stdout}{stderr}"
    );
    let (code, stdout, stderr) = p.heki(&[&["check"][..], &baseline].concat());
    assert_eq!(code, 1, "{stdout}{stderr}");
    assert_eq!(lines(&stderr, "error: "), expected, "{stdout}{stderr}");
}

const SHORT_STORE: &str = "\
class Base:
    a = 1

    def op(self) -> None:
        pass


class Outer:
    class Inner:
        def run(self) -> None:
            pass


def run(base: Base) -> None:
    base.op()
";

const SHORT_CONTRACTS: &str = r#"
[[tool.heki.effect-boundaries]]
name = "pure"
scopes = ["pkg.store"]
forbid-reads = ["Base.a", "Base.nothing", "Outer.Inner.nothing", "Absent.nothing"]
forbid-calls = ["Base.op", "Base.gone", "Outer.Inner.run", "Outer.Inner.gone", "Absent.gone"]
allow-calls = ["Base.op", "Base.gone", "store.run", "store.gone", "Absent.gone"]

[[tool.heki.readonly-returns]]
name = "shared"
producers = [
    "Base.op",
    "Base.a",
    "Base.gone",
    "Base.nope_attr",
    "Outer.Inner.run",
    "Outer.Inner.gone",
    "Inner.run",
    "Inner.gone",
    "store.Base.op",
    "store.Base.gone",
    "Base.*",
    "Base.g*",
    "run",
    "gone",
    "Absent.method",
    "*.gone",
    "json.loads",
]

[[tool.heki.import-boundaries]]
name = "imports"
importers = ["store", "Base.gone"]
"#;

/// A short entry, written without its module (`Class.method`, `Outer.Inner.method`), is judged
/// like the full name when its first name is a class of the project: it names no method or
/// attribute of any project class, or it names one. A dotted name is read from its top-level
/// module, so one starting at a module below the top level (`store.run`, `store.Base.op`) names
/// nothing. A short name whose first name exists nowhere in the project (`gone`,
/// `Absent.method`), a glob first name, and a standard library name (`json.loads`, also where
/// the project has a module `json`) may name code outside the project and are not judged. The
/// `importers` of `import-boundaries` name modules of the project only, by their full names.
#[test]
fn short_class_entries_are_judged_like_full_names() {
    let p = Project::new("unmatched_short_forms");
    p.write(
        "pyproject.toml",
        &format!(
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\n\
             select = [\"EFF201\", \"MUT202\", \"IMP201\"]\n\
             unmatched-contract-entries = \"error\"\n\n{SHORT_CONTRACTS}"
        ),
    )
    .write("pkg/__init__.py", "")
    .write("pkg/store.py", SHORT_STORE)
    .write("pkg/json.py", "def dumps() -> None:\n    pass\n");
    let (code, stdout, stderr) = p.heki(&["check"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    assert_eq!(
        lines(&stderr, "error: "),
        [
            "`forbid-reads` entry `Base.nothing` of effect-boundaries `pure` names no attribute, method, or `__dict__` key of `Base` in the analyzed files",
            "`forbid-reads` entry `Outer.Inner.nothing` of effect-boundaries `pure` names no attribute, method, or `__dict__` key of `Outer.Inner` in the analyzed files",
            "`forbid-calls` entry `Base.gone` of effect-boundaries `pure` names no function, method, or class in the analyzed files",
            "`forbid-calls` entry `Outer.Inner.gone` of effect-boundaries `pure` names no function, method, or class in the analyzed files",
            "`allow-calls` entry `Base.gone` of effect-boundaries `pure` names no module, class, or function in the analyzed files",
            "`allow-calls` entry `store.run` of effect-boundaries `pure` names no module, class, or function in the analyzed files",
            "`allow-calls` entry `store.gone` of effect-boundaries `pure` names no module, class, or function in the analyzed files",
            "`producers` entry `Base.gone` of readonly-returns `shared` names no function, method, or attribute in the analyzed files",
            "`producers` entry `Base.nope_attr` of readonly-returns `shared` names no function, method, or attribute in the analyzed files; `Base.op` exists",
            "`producers` entry `Outer.Inner.gone` of readonly-returns `shared` names no function, method, or attribute in the analyzed files",
            "`producers` entry `Inner.gone` of readonly-returns `shared` names no function, method, or attribute in the analyzed files",
            "`producers` entry `store.Base.op` of readonly-returns `shared` names no function, method, or attribute in the analyzed files; `pkg.store.Base.op` exists",
            "`producers` entry `store.Base.gone` of readonly-returns `shared` names no function, method, or attribute in the analyzed files",
            "`importers` entry `store` of import-boundaries `imports` names no module in the analyzed files; `pkg.store` exists",
            "`importers` entry `Base.gone` of import-boundaries `imports` names no module in the analyzed files",
        ],
        "{stdout}{stderr}"
    );
}

/// An `invalidators` entry names a call outside the project as a `call-owners` target does: a
/// function of the standard library (`importlib.invalidate_caches`) announces the change and is
/// not judged, while a misspelled project function (`pkg.store.refrsh`) still names nothing, and
/// so does `<external>.invalidate_caches`, a form of the owner targets that no call announces.
#[test]
fn an_invalidator_outside_the_project_names_its_calls() {
    let p = Project::new("unmatched_outside_invalidator");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT208\"]\n\n\
         [[tool.heki.invalidation]]\nname = \"finder\"\ntargets = [\"Finder.paths\"]\n\
         invalidators = [\"importlib.invalidate_caches\", \"pkg.store.refrsh\", \
         \"<external>.invalidate_caches\"]\n",
    )
    .write("pkg/__init__.py", "")
    .write(
        "pkg/store.py",
        "import importlib\n\n\nclass Finder:\n    def __init__(self) -> None:\n        self.paths: list[str] = []\n\n\n\
         def refresh() -> None:\n    pass\n\n\n\
         def add(f: Finder) -> None:\n    f.paths.append(\"x\")\n    importlib.invalidate_caches()\n\n\n\
         def add_silently(f: Finder) -> None:\n    f.paths.append(\"y\")\n",
    );
    let (code, stdout, stderr) = p.heki(&["check", "--output-format", "concise"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    assert_eq!(
        lines(&stderr, "warning: "),
        [
            "`invalidators` entry `pkg.store.refrsh` of invalidation `finder` names no function or method in the analyzed files; `pkg.store.refresh` exists",
            "`invalidators` entry `<external>.invalidate_caches` of invalidation `finder` names no function or method in the analyzed files",
        ],
        "{stdout}{stderr}"
    );
    assert!(
        stdout.contains("`add_silently` writes `Finder.paths`"),
        "{stdout}"
    );
    assert!(!stdout.contains("`add` writes"), "{stdout}");
}

/// An entry many contracts hold is one line, naming the first three contracts and counting the
/// others.
#[test]
fn an_entry_many_contracts_hold_is_one_line() {
    let p = Project::new("unmatched_many_contracts");
    let mut config = String::from("[project]\nname = \"t\"\n");
    for name in ["a", "b", "c", "d", "e"] {
        config.push_str(&format!(
            "\n[[tool.heki.call-owners]]\nname = \"{name}\"\ntargets = [\"pkg.model.helper\"]\n\
             allowed-callers = [\"pkg.store.gone\"]\n"
        ));
    }
    p.write("pyproject.toml", &config)
        .write("pkg/__init__.py", "")
        .write("pkg/model.py", "def helper() -> None:\n    pass\n")
        .write("pkg/store.py", "def save() -> None:\n    pass\n");
    let (_, _, stderr) = p.heki(&["check"]);
    assert_eq!(
        lines(&stderr, "warning: "),
        [
            "`allowed-callers` entry `pkg.store.gone` of call-owners `a`, `b`, `c`, and 2 more names no function or method in the analyzed files"
        ],
        "{stderr}"
    );
}

const PRIVATE_MODEL: &str = "\
class Parser:
    def __init__(self) -> None:
        self.items = []

    def __postprocess(self) -> None:
        pass

    def __run(self) -> None:
        def step() -> None:
            self.__postprocess()

        step()


class Outer:
    class __Inner:
        value = 0

        def run(self) -> None:
            pass
";

const PRIVATE_CONFIG: &str = r#"[project]
name = "t"

[[tool.heki.call-owners]]
name = "private"
targets = [
    "pkg.base.Parser._Parser__postprocess",
    "pkg.base.Parser.__postprocess",
    "pkg.base.Parser._Parser__gone",
    "pkg.base.Parser._Other__postprocess",
    "pkg.base.Outer._Outer__Inner.run",
]
allowed-callers = [
    "pkg.base.Parser._Parser__run",
    "pkg.base.Parser._Parser__run.*",
    "pkg.base.Parser._Parser__walk",
]

[[tool.heki.write-owners]]
name = "items"
targets = [
    "pkg.base.Parser.items",
    "pkg.base.Outer._Outer__Inner.value",
    "pkg.base.Outer._Outer__Inner.gone",
]
allowed-writers = ["pkg.base.Parser._Parser__run", "pkg.base.Parser._Parser__*", "Parser._Parser__postprocess", { methods = "_Parser__postprocess" }]
allowed-protocols = ["pkg.base.Outer._Outer__Inner", "pkg.base.Outer.__Inner"]

[[tool.heki.effect-boundaries]]
name = "pure"
scopes = ["pkg.base.Parser._Parser__run", "pkg.base.Outer._Outer__Inner"]
forbid-writes = ["pkg.base.Parser.items"]
"#;

/// A private member is named in either spelling the contracts accept, as written in its class
/// (`Parser.__postprocess`) or as the class holds it (`Parser._Parser__postprocess`): by a call
/// target, a function pattern and the functions a glob names inside it, a class and the
/// attributes of a target, and a scope.
/// The held spelling of a member or attribute that does not exist, or with another class's
/// prefix, names nothing, and a `methods` table names a method by the name its class holds it
/// under (`_Parser__postprocess`).
/// A scope names what holds a function in every form: a module, a suffix, a module part
/// (literal or a glob), a glob before a literal last part, a nested class, and a character
/// class. A package whose `__init__.py` holds no code holds no function: its name names nothing.
#[test]
fn a_private_member_is_named_in_either_spelling() {
    let p = Project::new("unmatched_private_members");
    p.write("pyproject.toml", PRIVATE_CONFIG)
        .write("pkg/__init__.py", "")
        .write("pkg/base.py", PRIVATE_MODEL);
    let (_, stdout, stderr) = p.heki(&["check"]);
    assert_eq!(
        reported(&stderr),
        [
            "`targets` entry `pkg.base.Outer._Outer__Inner.gone` of write-owners `items` names no attribute, method, or `__dict__` key of `pkg.base.Outer._Outer__Inner` in the analyzed files",
            "`targets` entry `pkg.base.Parser._Parser__gone` of call-owners `private` names no function, method, or class in the analyzed files",
            "`targets` entry `pkg.base.Parser._Other__postprocess` of call-owners `private` names no function, method, or class in the analyzed files; `pkg.base.Parser.__postprocess` exists",
            "`allowed-callers` entry `pkg.base.Parser._Parser__walk` of call-owners `private` names no function or method in the analyzed files",
        ],
        "{stdout}{stderr}"
    );
    p.write("pyproject.toml", SCOPE_FORMS_CONFIG);
    let (_, stdout, stderr) = p.heki(&["check"]);
    assert_eq!(
        reported(&stderr),
        [
            "`scopes` entry `pkg` of effect-boundaries `forms` names only the package `pkg`, whose `__init__.py` holds no code: `pkg.*` names the package and the modules below it",
            "`scopes` entry `pkg.base.Parser.gone` of effect-boundaries `forms` names no module, class, or function in the analyzed files",
            "`scopes` entry `pkg.*.Outer.__Inner.gone` of effect-boundaries `forms` names no module, class, or function in the analyzed files",
            "`scopes` entry `pkg.*.Parser._Other__run` of effect-boundaries `forms` names no module, class, or function in the analyzed files",
            "`scopes` entry `pkg.base.[OQ]*.__run` of effect-boundaries `forms` names no module, class, or function in the analyzed files",
        ],
        "{stdout}{stderr}"
    );
}

const SCOPE_FORMS_CONFIG: &str = r#"[project]
name = "t"

[[tool.heki.effect-boundaries]]
name = "forms"
scopes = [
    "pkg",
    "pkg.base",
    "Parser.__run",
    "pkg.base.Parser.__run",
    "pkg.base.Parser._Parser__run",
    "pkg.base.Outer.__Inner.run",
    "pkg.base.Outer._Outer__Inner.run",
    "pkg.*.Outer.__Inner",
    "pkg.*.Parser.__run",
    "p?g.base.Outer",
    "pkg.base.[OP]*.__run",
    "pkg.base.Parser.gone",
    "pkg.*.Outer.__Inner.gone",
    "pkg.*.Parser._Other__run",
    "pkg.base.[OQ]*.__run",
]
forbid-writes = ["pkg.base.Parser.items"]
"#;

/// A `__dict__` key target the code only reads names nothing: a class declares no such key, so
/// only a write of it (an item store, `setdefault`, construction) makes it exist. An
/// attribute the class declares stays named by its declaration, also when only read through the
/// namespace.
#[test]
fn a_dict_key_only_read_names_nothing() {
    let p = Project::new("unmatched_read_only_key");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT201\"]\n\
         unmatched-contract-entries = \"error\"\n\n\
         [[tool.heki.write-owners]]\nname = \"field-cache\"\n\
         targets = [\"pkg.model.Field._cache\", \"pkg.model.Field._gone\", \
         \"pkg.model.Field._stored\", \"pkg.model.Field._updated\", \"pkg.model.Field.kind\"]\n\
         allowed-writers = [\"pkg.store\"]\n",
    )
    .write("pkg/__init__.py", "")
    .write(
        "pkg/model.py",
        "class Field:\n    def __init__(self) -> None:\n        self.kind = \"str\"\n",
    )
    .write(
        "pkg/reader.py",
        "from pkg.model import Field\n\nKEY = \"_cache\"\n\n\n\
         def read(field: Field) -> object:\n    return field.__dict__.get(KEY)\n\n\n\
         def read_item(field: Field) -> object:\n    return field.__dict__[\"_stored\"], field.__dict__[\"kind\"]\n",
    )
    .write(
        "pkg/store.py",
        "from pkg.model import Field\n\n\ndef write(field: Field) -> None:\n    \
         field.__dict__[\"_stored\"] = 1\n    field.__dict__.setdefault(\"_updated\", 1)\n",
    );
    let (code, stdout, stderr) = p.heki(&["check"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    assert_eq!(
        lines(&stderr, "error: "),
        [
            "`targets` entry `pkg.model.Field._cache` of write-owners `field-cache` names no attribute, method, or `__dict__` key of `pkg.model.Field` in the analyzed files",
            "`targets` entry `pkg.model.Field._gone` of write-owners `field-cache` names no attribute, method, or `__dict__` key of `pkg.model.Field` in the analyzed files",
        ],
        "{stderr}"
    );
}

/// The same read-only key of a read-owners target exists: a read of it is what the contract
/// guards, so the target matches however the key is read, and a write-owners target of the key
/// stays unmatched.
#[test]
fn a_dict_key_only_read_names_a_read_owners_target() {
    let p = Project::new("unmatched_read_only_key_read_owners");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT201\", \"MUT203\"]\n\
         unmatched-contract-entries = \"error\"\n\n\
         [[tool.heki.write-owners]]\nname = \"field-cache-writes\"\n\
         targets = [\"pkg.model.Field._cache\"]\nallowed-writers = [\"pkg.reader\"]\n\n\
         [[tool.heki.read-owners]]\nname = \"field-cache-reads\"\n\
         targets = [\"pkg.model.Field._cache\", \"pkg.model.Field._gone\"]\n\
         allowed-readers = [\"pkg.reader\"]\n",
    )
    .write("pkg/__init__.py", "")
    .write(
        "pkg/model.py",
        "class Field:\n    def __init__(self) -> None:\n        self.kind = \"str\"\n",
    )
    .write(
        "pkg/reader.py",
        "from pkg.model import Field\n\n\n\
         def read(field: Field) -> object:\n    return field.__dict__.get(\"_cache\")\n",
    );
    let (code, stdout, stderr) = p.heki(&["check"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    assert_eq!(
        lines(&stderr, "error: "),
        [
            "`targets` entry `pkg.model.Field._cache` of write-owners `field-cache-writes` names no attribute, method, or `__dict__` key of `pkg.model.Field` in the analyzed files",
            "`targets` entry `pkg.model.Field._gone` of read-owners `field-cache-reads` names no attribute, method, or `__dict__` key of `pkg.model.Field` in the analyzed files",
        ],
        "{stderr}"
    );
}

const INHERITED_MODEL: &str = "\
class Base:
    def __init__(self) -> None:
        self.name = \"\"
        self.kind = \"\"


class Child(Base):
    def __init__(self) -> None:
        super().__init__()
        self.kind = \"child\"


class Leaf(Child):
    pass
";

fn inherited(name: &str, targets: &str) -> Project {
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        &format!(
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT201\"]\n\n\
             [[tool.heki.write-owners]]\nname = \"names\"\ntargets = [{targets}]\n\
             allowed-writers = [\"pkg.store\"]\n"
        ),
    )
    .write("pkg/__init__.py", "")
    .write("pkg/model.py", INHERITED_MODEL)
    // A class of the same name in another module is no candidate of the entries naming `Child`.
    .write("pkg/other.py", "class Child:\n    pass\n")
    .write("pkg/store.py", "");
    p
}

/// A `Class.attr` entry names the attribute a base declares as well: only an entry that names
/// no attribute at all is reported.
#[test]
fn an_entry_declared_only_on_a_base_names_the_inherited_attribute() {
    let targets = "\"pkg.model.Child.name\", \"pkg.model.Child.kind\", \"pkg.model.Base.name\", \
                   \"pkg.model.Leaf.name\", \"pkg.model.Child.na*\", \"pkg.model.Child.nothing\"";
    let p = inherited("inherited_off", targets);
    let (code, stdout, stderr) = p.heki(&["check"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    assert_eq!(
        lines(&stderr, "error: "),
        vec![
            "`targets` entry `pkg.model.Child.nothing` of write-owners `names` names no attribute, method, or `__dict__` key of `pkg.model.Child` in the analyzed files"
        ],
        "{stderr}"
    );
}

/// A target naming a submodule of a package (`pkg.api`) names it: an import binds the submodule
/// on its package, so it is a name the package holds. A name that is neither a submodule nor
/// defined is still reported, and a dotted name whose first name is no project module names a
/// class's attribute.
#[test]
fn a_package_target_names_its_submodules() {
    let p = Project::new("namespace_target");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT201\"]\n\
         unmatched-contract-entries = \"error\"\n\n\
         [[tool.heki.write-owners]]\nname = \"limits\"\n\
         targets = [\"pkg.api\", \"pkg.sub.leaf\", \"pkg.missing\", \"gone.api\"]\n\
         allowed-writers = [\"pkg.store\"]\n",
    )
    .write("pkg/__init__.py", "")
    .write("pkg/api.py", "LIMIT = 1\n")
    .write("pkg/sub/__init__.py", "")
    .write("pkg/sub/leaf.py", "VALUE = 1\n")
    .write("pkg/store.py", "");
    let (code, stdout, stderr) = p.heki(&["check"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    assert_eq!(
        lines(&stderr, "error: "),
        vec![
            "`targets` entry `pkg.missing` of write-owners `limits` names no name of `pkg` in the analyzed files",
            "`targets` entry `gone.api` of write-owners `limits` names no class in the analyzed files",
        ],
        "{stderr}"
    );
}

#[test]
fn absolute_config_outside_root_prints_single_leading_slash() {
    let p = Project::new("unmatched_abs_config_proj");
    let cfg_dir = Project::new("unmatched_abs_config_cfg");
    p.write("shop/__init__.py", "").write(
        "shop/order.py",
        "class Order:\n    def __init__(self) -> None:\n        self.status = 0\n\ndef cancel(o: Order) -> None:\n    o.status = 1\n",
    );
    cfg_dir.write(
        "c.toml",
        "[[write-owners]]\nname = \"order-status\"\ntargets = [\"shop.order.Order.status\"]\nallowed-writers = [\"repo\", \"shop.order.cancel\"]\n",
    );
    let abs = cfg_dir.dir.join("c.toml");
    let abs_str = abs.to_str().unwrap();
    let shown = common::report_path(&abs);
    let (code, stdout, stderr) = p.heki(&[
        "check",
        ".",
        "--config",
        abs_str,
        "--output-format",
        "concise",
    ]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    let expected = format!("from {shown}:4; contract at {shown}:1");
    assert!(stderr.contains(&expected), "{stderr}");
    assert!(!stderr.contains(&format!("/{shown}")), "{stderr}");
}
