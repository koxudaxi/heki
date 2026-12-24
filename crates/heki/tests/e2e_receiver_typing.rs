//! Receiver typing end to end through the real binary: which writes and reads of guarded
//! attributes (`MUT201` / `MUT203`) heki sees through receivers whose class comes from
//! annotations, the items of containers, return types, what calling a `Callable[..., T]` gives,
//! flow, structural typing, the closure cells of enclosing functions, and `type(obj)`, and the
//! blocking call (`EFF101`) on a value an identity test with an `object()` sentinel narrows, or
//! that a `finally` body reads on every way out of its `try`.

mod common;

use common::Project;
use serde_json::Value;
use std::collections::BTreeSet;

const CONFIG: &str = r#"[project]
name = "t"

[tool.heki]
target-version = "py311"

[tool.heki.lint]
select = ["MUT201", "MUT203"]
ignore = ["MUT205", "MUT206"]

[[tool.heki.write-owners]]
name = "store"
targets = ["Model.fields", "Model.name", "Node.kwargs", "Node.children_types"]
allowed-writers = ["pkg.store.*", { methods = "__deepcopy__" }]
# The shapes type the objects a function creates too; whether such a write constructs its
# object is `fresh-objects`' concern.
fresh-objects = "report"

[[tool.heki.read-owners]]
name = "kids"
targets = ["Ref.children"]
allowed-readers = ["pkg.store.*"]
"#;

const MODEL: &str = r#"from __future__ import annotations

from typing import Any, Optional

from pydantic import BaseModel


class Model:
    def __init__(self, name: str) -> None:
        self.name = name
        self.fields: list[str] = []

    def clone(self) -> "Model":
        return Model(self.name)

    @property
    def twin(self) -> "Model":
        return self

    @classmethod
    def make(cls) -> "Model":
        return cls("x")


class Node(BaseModel):
    kwargs: Optional[dict[str, Any]] = None
    children_types: list["Node"] = []


class Ref:
    def __init__(self) -> None:
        self.children: list[Any] = []


def make_model() -> Model:
    return Model("m")


def make_untyped():
    return Model("m")


def copied_node(node: Node) -> Node:
    return Node.model_construct(**node.__dict__)
"#;

const STORE: &str = r#"from __future__ import annotations

from pkg.model import Model


class Store:
    def set_fields(self, model: Model, fields: list[str]) -> None:
        model.fields = fields
"#;

/// Ways a function gets hold of a guarded object before writing it, and two reads.
const CASES: &str = r#"from __future__ import annotations

import copy
from copy import deepcopy
from typing import Any, Optional, Union

from pkg.model import Model, Node, Ref, copied_node, make_model, make_untyped


class Holder:
    model: Model

    def __init__(self, model: Model, models: list[Model]) -> None:
        self.m2 = model
        self.models = models
        self.by_name: dict[str, Model] = {}


def annotated_param(model: Model) -> None:
    model.fields = []


def unannotated_param(model) -> None:
    model.fields = []


def local_ctor() -> None:
    m = Model("a")
    m.fields = ["x"]


def return_annotation() -> None:
    m = make_model()
    m.fields = ["x"]


def untyped_return() -> None:
    m = make_untyped()
    m.fields = ["x"]


def method_return(model: Model) -> None:
    m = model.clone()
    m.fields = ["x"]


def classmethod_return() -> None:
    m = Model.make()
    m.fields = ["x"]


def property_read(model: Model) -> None:
    model.twin.fields = ["x"]


def copy_copy(model: Model) -> None:
    m = copy.copy(model)
    m.fields = ["x"]


def deep_copy(model: Model) -> None:
    m = deepcopy(model)
    m.fields = ["x"]


def model_copy(node: Node) -> None:
    n = node.model_copy()
    n.kwargs = {"a": 1}


def project_copy_fn(node: Node) -> None:
    n = copied_node(node)
    n.children_types = []


def for_loop(models: list[Model]) -> None:
    for m in models:
        m.fields = []


def dict_subscript(models: dict[str, Model]) -> None:
    models["a"].fields = []


def list_subscript(models: list[Model]) -> None:
    models[0].fields.append("x")


def optional(model: Optional[Model]) -> None:
    if model is not None:
        model.fields = []


def union(model: Union[Model, None]) -> None:
    if model:
        model.fields.append("x")


def pep604(model: Model | None) -> None:
    assert model is not None
    model.fields.clear()


def isinstance_check(obj: Any) -> None:
    if isinstance(obj, Model):
        obj.fields = []


def self_attr_init(h: Holder) -> None:
    h.m2.fields = []


def self_attr_class_annotation(h: Holder) -> None:
    h.model.fields = []


def self_list_attr(h: Holder) -> None:
    for m in h.models:
        m.fields.append("x")


def self_dict_attr(h: Holder) -> None:
    h.by_name["a"].fields = []


def tuple_unpack(pair: tuple[Model, int]) -> None:
    m, _ = pair
    m.fields = []


def walrus(models: list[Model]) -> None:
    if (m := models[0]) is not None:
        m.fields = []


def comprehension(models: list[Model]) -> None:
    [m.fields.clear() for m in models]


def setattr_const(model: Model) -> None:
    setattr(model, "fields", [])


def dunder_dict(model: Model) -> None:
    model.__dict__["fields"] = []


KEY = "fields"


def dunder_dict_const_name(model: Model) -> None:
    model.__dict__[KEY] = []


def dunder_dict_computed_name(model: Model, name: str) -> None:
    model.__dict__[name] = []


def alias_then_helper(model: Model) -> None:
    fields = model.fields
    _extend(fields)


def _extend(fields: list[str]) -> None:
    fields.append("id")


def dict_get(models: dict[str, Model]) -> None:
    m = models.get("a")
    if m is not None:
        m.fields = []


def items_loop(models: dict[str, Model]) -> None:
    for _, m in models.items():
        m.fields = []


def values_loop(models: dict[str, Model]) -> None:
    for m in models.values():
        m.fields = []


def enumerate_loop(models: list[Model]) -> None:
    for _, m in enumerate(models):
        m.fields = []


def iter_param(models: "Iterable[Model]") -> None:
    for m in models:
        m.fields = []


def nested_attr_write(node: Node) -> None:
    node.children_types[0].kwargs = {}


def subclass_instance() -> None:
    class Sub(Model):
        pass

    s = Sub("x")
    s.fields = []


def augassign(model: Model) -> None:
    model.fields += ["x"]


def delete_item(model: Model) -> None:
    del model.fields[0]


def lambda_callback(models: list[Model]) -> None:
    list(map(lambda m: m.fields.clear(), models))


def read_attr(ref: Ref) -> list[Any]:
    return ref.children


def read_in_generator(refs: list[Ref]) -> int:
    return sum(len(r.children) for r in refs)
"#;

/// The shapes of the store examples, the wrapping builtins, displays, comprehension scopes, and
/// declarations in other modules.
const MORE: &str = r#"from __future__ import annotations

import itertools
from itertools import chain
from typing import Iterator, Mapping, Sequence

from pkg.model import Model, Node
from pkg.shelf import Shelf, walk


def b_loop(models: list[Model]) -> None:
    for model in models:
        model.fields = []


def e_read(models: list[Model]) -> list[str]:
    return [m.name for m in models]


def zipped(models: list[Model], names: list[str]) -> None:
    for name, model in zip(names, models):
        model.fields = [name]


def reversed_sorted(models: Sequence[Model]) -> None:
    for model in reversed(models):
        model.fields = []
    for model in sorted(models, key=id):
        model.fields = []


def chained(first: Model, rest: list[Model], groups: list[list[Model]]) -> None:
    for model in chain((first,), rest):
        model.fields = []
    for model in itertools.chain.from_iterable(groups):
        model.fields = []


def stepped(models: Iterator[Model]) -> None:
    model = next(models, None)
    if model is not None:
        model.fields = []


def starred(first: Model, rest: list[Model]) -> None:
    for model in (first, *rest):
        model.fields = []


def appended(source: Mapping[str, Model]) -> None:
    picked = []
    for key in source:
        picked.append(source[key])
    for model in picked:
        model.fields = []


def generated(models: list[Model]) -> None:
    for model in (m for m in models if m.name):
        model.fields = []


def listed(models: list[Model]) -> None:
    for model in [m for m in models if m.name]:
        model.fields = []


def nested_views(by_group: dict[str, dict[str, Model]]) -> None:
    for group in by_group.values():
        for name, model in group.items():
            model.fields = [name]


def shelved(shelf: Shelf) -> None:
    for model in shelf.models:
        model.fields = []
    for model in walk(shelf):
        model.fields = []


def varargs(*models: Model) -> None:
    for model in models:
        model.fields = []


def nodes(node: Node) -> None:
    for child in node.children_types:
        child.kwargs = {}


def mixed(model: Model, node: Node) -> None:
    for item in (model, node):
        item.fields = []


def shifted(trio: tuple[str, Model, Model]) -> None:
    *_, last = trio
    last.fields = []


def strings(names: list[str]) -> None:
    for name in names:
        name.fields = []


def untyped(models) -> None:
    for model in models:
        model.fields = []


def extended(source: Mapping[str, Model]) -> None:
    picked = []
    picked += [source[key] for key in source]
    for model in picked:
        model.fields = []


def extended_then_appended(source: Mapping[str, Model]) -> None:
    picked = []
    picked += []
    picked.append(source["a"])
    for model in picked:
        model.fields = []


def subtracted(source: Mapping[str, Model]) -> None:
    picked = [source["a"]]
    picked -= []
    for model in picked:
        model.fields = []


class Replacement:
    def __ror__(self, other):
        return []


def replaced(source: Mapping[str, Model]) -> None:
    picked = []
    kept = picked
    kept += []
    kept |= Replacement()
    kept.append(source["a"])
    for model in picked:
        model.fields = []
"#;

const SHELF: &str = r#"from __future__ import annotations

from functools import cached_property
from typing import Iterator, Self

from pkg.model import Model


class Shelf:
    models: list[Model]
    parent: Self | None = None

    @property
    def all_models(self) -> list[Model]:
        return list(self.models)

    @cached_property
    def first(self) -> Model:
        return self.models[0]

    @property
    def loose(self):
        return self.models[0]

    def picked(self) -> Model:
        return self.models[0]

    def renamed(self, name: str) -> Self:
        return self


class Wall(Shelf):
    def picked(self) -> Model:
        return Model("w")


def walk(shelf: Shelf) -> Iterator[Model]:
    yield from shelf.models
"#;

/// Flow: variables rebound in loops, a walrus inside `and` / `or`, unions, `isinstance`.
const FLOW: &str = r#"from __future__ import annotations

from typing import Optional, Union

from pkg.model import Model, Node, Ref


class Other:
    def __init__(self) -> None:
        self.fields: list[str] = []


class Chain:
    model: Model
    parent: Optional[Chain] = None


def rebound(chain: Chain) -> None:
    current: Chain | None = chain
    while current is not None:
        current.model.fields = []
        current = current.parent


def walrus_and(by_name: dict[str, Model], flag: bool) -> None:
    if flag and (model := by_name.get("a")):
        model.fields = []


def assigned_on_one_path(flag: bool) -> None:
    if flag:
        model = Model("a")
    model.fields = []


def union_param(value: Model | Other) -> None:
    value.fields = []


def union_typing(value: Union[Other, Model, None]) -> None:
    value.fields.append("x")


def narrowed_out(value: Model | Other) -> None:
    if isinstance(value, Other):
        value.fields = []


def narrowed_in(value: Model | Other) -> None:
    if not isinstance(value, Model):
        return
    value.fields = []


def narrowed_loop(values: list[Model | Other]) -> None:
    for value in values:
        if isinstance(value, Other) or not value.name:
            continue
        value.fields = []


def narrowed_any(value: object) -> None:
    if isinstance(value, Model):
        value.fields = []


def four_classes(value: Model | Other | Ref | Node) -> None:
    value.fields = []


class First:
    pass


class Second:
    pass


class Third:
    pass


class Fourth:
    pass


def too_many(value: Model | Other | Ref | Node | Chain | First | Second | Third | Fourth) -> None:
    value.fields = []
"#;

/// Return types: properties, methods along the MRO, `Self`, copies, partial objects, casts (which
/// type what nothing else types, as an annotation of a local does).
const RETURNS: &str = r#"from __future__ import annotations

import dataclasses
import functools
from dataclasses import dataclass
from typing import Any, cast

import typing_extensions

from pkg.model import Model, make_model
from pkg.shelf import Shelf, Wall


@dataclass
class Box:
    model: Model


def property_loop(shelf: Shelf) -> None:
    for model in shelf.all_models:
        model.fields = []


def cached(shelf: Shelf) -> None:
    shelf.first.fields = []


def overridden(shelf: Shelf) -> None:
    shelf.picked().fields = []


def self_chain(wall: Wall) -> None:
    for model in wall.renamed("x").models:
        model.fields = []


def self_attr(shelf: Shelf) -> None:
    parent = shelf.parent
    if parent is not None:
        parent.first.fields = []


def replaced(box: Box) -> None:
    dataclasses.replace(box).model.fields = []


def partial_call() -> None:
    make = functools.partial(make_model)
    make().fields = []


def partial_ctor() -> None:
    functools.partial(Model, "x")().fields = []


def cast_str(obj: object) -> None:
    cast("Model", obj).fields = []


def cast_class(obj: object) -> None:
    cast(Model, obj).fields = []


def loose(shelf: Shelf) -> None:
    shelf.loose.fields = []


def cast_any(obj: object) -> None:
    cast(Any, obj).fields = []


def cast_any_of_model(model: Model) -> None:
    cast(Any, model).fields = []


def cast_any_text_of_model(model: Model) -> None:
    cast("Any", model).fields = []


def cast_object_of_model(model: Model) -> None:
    typing_extensions.cast(object, model).fields = []


def cast_any_of_any(obj: Any) -> None:
    cast(Any, obj).fields = []


def bound_method(shelf: Shelf) -> None:
    shelf.picked.fields = []
"#;

fn project(name: &str) -> Project {
    let p = Project::new(name);
    p.write("pyproject.toml", CONFIG)
        .write("pkg/__init__.py", "")
        .write("pkg/model.py", MODEL)
        .write("pkg/store.py", STORE)
        .write("pkg/cases.py", CASES)
        .write("pkg/more.py", MORE)
        .write("pkg/shelf.py", SHELF)
        .write("pkg/returns.py", RETURNS)
        .write("pkg/flow.py", FLOW);
    p
}

/// `(qualname, rule)` of every diagnostic of `file`.
fn reported(p: &Project, args: &[&str], file: &str) -> BTreeSet<(String, String)> {
    let mut all = vec!["--output-format", "json"];
    all.extend_from_slice(args);
    let (code, stdout, stderr) = p.check(&all);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    diags
        .iter()
        .filter(|d| d["path"].as_str().unwrap().ends_with(file))
        .map(|d| {
            (
                d["qualname"].as_str().unwrap().to_owned(),
                common::tiered_code(d).to_owned(),
            )
        })
        .collect()
}

fn names(found: &BTreeSet<(String, String)>) -> BTreeSet<String> {
    found.iter().map(|(q, _)| q.clone()).collect()
}

/// The shapes reported for every target version, and the ones that stay silent.
const REPORTED_SHAPES: &[&str] = &[
    "lambda_callback",
    "annotated_param",
    "local_ctor",
    "return_annotation",
    "method_return",
    "classmethod_return",
    "property_read",
    "copy_copy",
    "deep_copy",
    "model_copy",
    "project_copy_fn",
    "for_loop",
    "dict_subscript",
    "list_subscript",
    "optional",
    "union",
    "pep604",
    "isinstance_check",
    "self_attr_init",
    "self_attr_class_annotation",
    "self_list_attr",
    "self_dict_attr",
    "tuple_unpack",
    "walrus",
    "comprehension",
    "setattr_const",
    "dunder_dict",
    "alias_then_helper",
    "dict_get",
    "items_loop",
    "values_loop",
    "enumerate_loop",
    "iter_param",
    "nested_attr_write",
    "subclass_instance",
    "augassign",
    "delete_item",
    "read_attr",
    "read_in_generator",
    "dunder_dict_const_name",
    // `make_untyped` has no return annotation, and its one return constructs a `Model`.
    "untyped_return",
];

/// Silent: an unannotated parameter (no class to go by) and names computed at run time.
const SILENT_SHAPES: &[&str] = &["unannotated_param", "dunder_dict_computed_name"];

#[test]
fn shapes_of_annotated_and_derived_receivers() {
    let p = project("receiver_shapes");
    for version in ["py311", "py312"] {
        let found = names(&reported(
            &p,
            &["--target-version", version],
            "pkg/cases.py",
        ));
        for name in REPORTED_SHAPES {
            assert!(
                found.contains(*name),
                "{name} not reported for {version}: {found:?}"
            );
        }
        for name in SILENT_SHAPES {
            assert!(!found.contains(*name), "{name} reported for {version}");
        }
        // The comprehension writes inside its own scope (Python 3.11) or in the function
        // (3.12): the report is the function's either way.
        assert!(!found.iter().any(|q| q.contains("<listcomp>")), "{found:?}");
    }
}

#[test]
fn items_of_wrapping_builtins_displays_scopes_and_other_modules() {
    let p = project("more_items");
    for version in ["py311", "py312"] {
        let found = names(&reported(&p, &["--target-version", version], "pkg/more.py"));
        for name in [
            "b_loop",
            "zipped",
            "reversed_sorted",
            "chained",
            "stepped",
            "starred",
            "appended",
            "generated",
            "listed",
            "nested_views",
            "shelved",
            "varargs",
            "nodes",
            "mixed",
            "shifted",
            "extended",
            "extended_then_appended",
        ] {
            assert!(
                found.contains(name),
                "{name} not reported for {version}: {found:?}"
            );
        }
        // A read; items of `str`; an untyped parameter; `-=` on a list, which does not change
        // it in place (so it gives no list heki knows), and `|=` on one after a `+=` that does
        // (it gives what `Replacement.__ror__` returns, so the item goes to another list). (A
        // starred target before the written one leaves its position untrusted: any item of the
        // tuple may be there.)
        for name in ["e_read", "strings", "untyped", "subtracted", "replaced"] {
            assert!(!found.contains(name), "{name} reported for {version}");
        }
    }
}

#[test]
fn return_types_of_properties_methods_self_copies_partials_and_casts() {
    let p = project("returns");
    for version in ["py311", "py312"] {
        let found = names(&reported(
            &p,
            &["--target-version", version],
            "pkg/returns.py",
        ));
        for name in [
            "property_loop",
            "cached",
            "overridden",
            "self_chain",
            "self_attr",
            "replaced",
            "partial_call",
            "partial_ctor",
            "cast_str",
            "cast_class",
            "cast_any_of_model",
            "cast_any_text_of_model",
            "cast_object_of_model",
        ] {
            assert!(
                found.contains(name),
                "{name} not reported for {version}: {found:?}"
            );
        }
        // A getter without a return annotation, a cast to `Any` of a value nothing else types,
        // and a bound method read as an attribute name no class. A cast to a broader type keeps
        // the class its value is known to have.
        for name in ["loose", "cast_any", "cast_any_of_any", "bound_method"] {
            assert!(!found.contains(name), "{name} reported for {version}");
        }
    }
}

/// The call-owners shape of a cast: `typing.cast` returns its value unchanged, so a cast to
/// `Any` keeps the class its value is known to have, as an annotated local does; a value only an
/// annotation of `Any` types stays unresolved.
const CAST_CALLS: &str = r#"from typing import Any, cast

from pkg.imports import Imports


class Parser:
    def __init__(self) -> None:
        self.imports = Imports()


def direct(parser: Parser) -> None:
    parser.imports.append("a")


def through_cast_any(parser: Parser) -> None:
    cast("Any", parser).imports.append("b")


def through_cast_any_name(parser: Parser) -> None:
    cast(Any, parser).imports.append("c")


def through_local_any(parser: Parser) -> None:
    p: Any = parser
    p.imports.append("e")


def through_parameter_any(parser: Any) -> None:
    cast(Any, parser).imports.append("f")
"#;

#[test]
fn a_cast_keeps_the_class_its_value_is_known_to_have() {
    let p = Project::new("receiver_casts");
    p.write(
        "pyproject.toml",
        r#"[project]
name = "t"

[tool.heki.lint]
select = ["MUT204", "MUT207"]

[[tool.heki.call-owners]]
name = "imports"
targets = ["pkg.imports.Imports.append"]
allowed-callers = ["pkg.imports"]
unresolved = "report"
"#,
    )
    .write("pkg/__init__.py", "")
    .write(
        "pkg/imports.py",
        "class Imports:\n    def __init__(self) -> None:\n        self.items: list[str] = []\n\n\n\
         \x20   def append(self, name: str) -> None:\n        self.items.append(name)\n",
    )
    .write("pkg/parser.py", CAST_CALLS);
    let (code, stdout, stderr) = p.check(&["--output-format", "json"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let found: Vec<(u64, &str)> = diags
        .iter()
        .map(|d| {
            (
                d["line"].as_u64().unwrap(),
                d["rule_code"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        found,
        vec![
            (12, "MUT204"),
            (16, "MUT204"),
            (20, "MUT204"),
            (25, "MUT204"),
            (29, "MUT207"),
        ]
    );
}

const HELPERS_CONFIG: &str = r#"[project]
name = "t"

[tool.heki]
target-version = "py311"

[tool.heki.lint]
select = ["MUT201"]

[[tool.heki.write-owners]]
name = "store"
targets = ["DataType.alias", "DataType.items", "Field.data_type"]
allowed-writers = ["pkg.store.*"]
"#;

const HELPERS_STORE: &str = r#"from __future__ import annotations


class DataType:
    def __init__(self) -> None:
        self.alias: str | None = None
        self.items: list[str] = []


class BaseClassDataType(DataType):
    pass


class Field:
    def __init__(self, data_type: DataType) -> None:
        self.data_type = data_type


class Store:
    def name(self, data_type: DataType, alias: str) -> None:
        data_type.alias = alias


class Builder:
    def __init__(self, store: Store) -> None:
        self._store = store

    def name(self, data_type: DataType, alias: str) -> None:
        self._store.name(data_type, alias)
"#;

const HELPERS_USE: &str = r#"from __future__ import annotations

from typing import Protocol

from pkg.store import BaseClassDataType, Builder, DataType, Field


class Host(Protocol):
    @property
    def builder(self) -> Builder: ...


def rename(host: Host, data_type: DataType) -> None:
    host.builder.name(data_type, "x")


def rename_bases(host: Host, bases: list[BaseClassDataType]) -> None:
    for base in bases:
        rename(host, base)


def rename_fields(host: Host, fields: list[Field]) -> None:
    for field in fields:
        rename(host, field.data_type)


def set_alias(data_type: DataType) -> None:
    data_type.alias = "y"


def set_base_alias(base: BaseClassDataType) -> None:
    set_alias(base)


def _untyped(value) -> None:
    value.alias = "z"


def untyped_helper(base: BaseClassDataType) -> None:
    _untyped(base)


def _extend(items: list[str]) -> None:
    items.append("w")


def extend_items(data_type: DataType) -> None:
    _extend(data_type.items)
"#;

#[test]
fn helpers_typing_their_parameter_report_their_own_writes() {
    let p = Project::new("typed_helpers");
    p.write("pyproject.toml", HELPERS_CONFIG)
        .write("pkg/__init__.py", "")
        .write("pkg/store.py", HELPERS_STORE)
        .write("pkg/use.py", HELPERS_USE);
    let found = reported(&p, &[], "pkg/use.py");
    let expected: BTreeSet<(String, String)> = [
        // A helper typing its parameter reports its own write, which a caller passing a
        // subclass instance does not repeat.
        "set_alias",
        // An untyped helper's change is its caller's, which knows the class.
        "untyped_helper",
        // A helper changing the value of a guarded attribute in place.
        "extend_items",
    ]
    .iter()
    .map(|q| ((*q).to_owned(), "MUT201".to_owned()))
    .collect();
    // A write routed through the store's operations (`rename`) stays allowed for callers passing
    // a subclass instance or the value of a guarded attribute, whose own attributes it writes.
    assert_eq!(found, expected);
}

#[test]
fn flow_rebinding_walrus_unions_and_isinstance() {
    let p = project("flow");
    for version in ["py311", "py312"] {
        let found = names(&reported(&p, &["--target-version", version], "pkg/flow.py"));
        for name in [
            "rebound",
            "walrus_and",
            "assigned_on_one_path",
            "union_param",
            "union_typing",
            "narrowed_in",
            "narrowed_loop",
            "narrowed_any",
            "four_classes",
        ] {
            assert!(
                found.contains(name),
                "{name} not reported for {version}: {found:?}"
            );
        }
        // An `isinstance` check leaving only an unguarded class; more classes than a declared
        // union keeps (eight).
        for name in ["narrowed_out", "too_many"] {
            assert!(!found.contains(name), "{name} reported for {version}");
        }
    }
}

const SENTINEL_JOBS: &str = r#"from collections import ChainMap
from time import sleep

MISSING = object()


class Job:
    def run(self):
        sleep(1)


async def keyword(jobs: ChainMap[str, Job], key: str):
    job = jobs.get(key, default=MISSING)
    if job is not MISSING:
        job.run()


async def positional(jobs: ChainMap[str, Job], key: str):
    job = jobs.get(key, MISSING)
    if job is not MISSING:
        job.run()


async def keyword_returned(jobs: ChainMap[str, Job], key: str):
    job = jobs.get(key, default=MISSING)
    if job is MISSING:
        return
    job.run()


async def positional_returned(jobs: ChainMap[str, Job], key: str):
    job = jobs.get(key, MISSING)
    if job is MISSING:
        return
    job.run()


async def held(jobs: ChainMap[str, Job], key: str):
    job = jobs.get(key, default=MISSING)
    if job is MISSING:
        job.run()
"#;

/// A `ChainMap.get` given an `object()` sentinel, by keyword or by position, gives the stored
/// job or the sentinel. Where `is not MISSING` holds, or past `if job is MISSING: return`, the
/// value is the job, so `job.run()` runs its blocking call, exact. Where the test holds the
/// value is the sentinel, which has no `run`.
#[test]
fn a_failed_sentinel_test_leaves_the_stored_job() {
    let p = Project::new("sentinel_jobs");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"EFF101\"]\n",
    )
    .write("pkg/__init__.py", "")
    .write("pkg/jobs.py", SENTINEL_JOBS);
    let found = reported(&p, &[], "pkg/jobs.py");
    let expected: BTreeSet<(String, String)> = [
        "keyword",
        "positional",
        "keyword_returned",
        "positional_returned",
    ]
    .into_iter()
    .map(|name| (name.to_owned(), "EFF101".to_owned()))
    .collect();
    assert_eq!(found, expected);
}

/// A class called through a module makes an instance of exactly that class where the function
/// imports the module itself, so `load()` runs the class's own method, which does not wait. A
/// module an enclosing function binds is read from its closure cell: the instance may be of the
/// subclass whose `load` waits.
#[test]
fn a_class_of_a_captured_module_may_make_a_subclass_instance() {
    let p = Project::new("captured_module");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"EFF101\"]\n",
    )
    .write("pkg/__init__.py", "")
    .write(
        "pkg/models.py",
        r#"import time


class Reader:
    def load(self) -> int:
        return 1


class SlowReader(Reader):
    def load(self) -> int:
        time.sleep(1)
        return 2
"#,
    )
    .write(
        "pkg/use.py",
        r#"async def direct() -> int:
    import pkg.models as models

    return models.Reader().load()


def outer():
    import pkg.models as models

    async def inner() -> int:
        return models.Reader().load()

    return inner
"#,
    );
    let found = reported(&p, &[], "pkg/use.py");
    let expected = [(
        "outer.<locals>.inner".to_owned(),
        "EFF101 [heuristic]".to_owned(),
    )];
    assert_eq!(found, BTreeSet::from(expected));
}

const FINALLY_JOBS: &str = r#"from time import sleep

MISSING = object()


class Job:
    def close(self):
        sleep(1)

    @property
    def status(self):
        sleep(1)
        return "done"


class Backup(Job):
    def close(self):
        sleep(2)


class NullJob:
    status = "missing"

    def close(self):
        pass


async def rebound_on_return(jobs: dict[str, Job], key: str):
    job = jobs.get(key)
    try:
        if job is None:
            job = NullJob()
            return
        print(job)
    finally:
        job.close()


async def rebound_on_sentinel_return(jobs: dict[str, Job], key: str):
    job = jobs.get(key, MISSING)
    try:
        if job is MISSING:
            job = NullJob()
            return
        print(job)
    finally:
        job.close()


async def rebound_on_break(jobs: dict[str, Job], keys: list[str]):
    for key in keys:
        job = jobs.get(key)
        try:
            if job is None:
                job = NullJob()
                break
            print(job)
        finally:
            job.close()


async def rebound_status(jobs: dict[str, Job], key: str):
    job = jobs.get(key)
    try:
        if job is None:
            job = NullJob()
            return
        print(job)
    finally:
        print(job.status)


async def kept_on_every_way(jobs: dict[str, Job], key: str):
    job = jobs[key]
    try:
        if key == "x":
            return
        print(job)
    finally:
        job.close()


def pending():
    sleep(1)
    return ["done"]


async def iterated_on_every_way(work):
    try:
        await work()
    finally:
        for item in pending():
            print(item)


async def rebound_to_a_subclass(job: Job | None):
    try:
        if job is None:
            job = Backup()
            return
        print(job)
    finally:
        job.close()
"#;

/// A `finally` body runs on every way out of its `try`. Where a way out rebinds the job to a
/// `NullJob` (before a `return` or a `break`, past an `is None` or a sentinel test that narrows
/// it to the stored job on the other ways), the call in the `finally` body may run
/// `NullJob.close`, which does not wait, and reading `job.status` may run no getter: heuristic.
/// Where every way out holds the stored job, or one way rebinds it to a `Backup` whose `close`
/// waits too, the call runs a `close` that waits, exact, as a call whose result a `finally` body
/// iterates is.
#[test]
fn a_finally_body_joins_the_job_of_every_way_out() {
    let p = Project::new("finally_jobs");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"EFF101\"]\n",
    )
    .write("pkg/__init__.py", "")
    .write("pkg/jobs.py", FINALLY_JOBS);
    let found = reported(&p, &[], "pkg/jobs.py");
    let expected: BTreeSet<(String, String)> = [
        ("rebound_on_return", "EFF101 [heuristic]"),
        ("rebound_on_sentinel_return", "EFF101 [heuristic]"),
        ("rebound_on_break", "EFF101 [heuristic]"),
        ("rebound_status", "EFF101 [heuristic]"),
        ("kept_on_every_way", "EFF101"),
        ("iterated_on_every_way", "EFF101"),
        ("rebound_to_a_subclass", "EFF101"),
    ]
    .into_iter()
    .map(|(name, code)| (name.to_owned(), code.to_owned()))
    .collect();
    assert_eq!(found, expected);
}

const PROTOCOL_CONFIG: &str = r#"[project]
name = "t"

[tool.heki]
target-version = "py311"

[tool.heki.lint]
select = ["MUT201", "EFF101"]

[[tool.heki.write-owners]]
name = "store"
targets = ["Field.data_type", "Field.name"]
allowed-writers = ["pkg.store.*"]
"#;

const PROTOCOL_VIEWS: &str = r#"from __future__ import annotations

from typing import Protocol


class FieldView(Protocol):
    data_type: str

    def rename(self, name: str) -> None: ...


class Pauser(Protocol):
    def pause(self) -> None: ...


class Named(Protocol):
    name: str


def write_view(view: FieldView) -> None:
    view.data_type = "y"


def extend_view(views: list[FieldView]) -> None:
    for view in views:
        view.data_type = "z"


async def run(pauser: Pauser) -> None:
    pauser.pause()


def rename_named(named: Named) -> None:
    named.name = "n"
"#;

const PROTOCOL_IMPLS: &str = r#"from __future__ import annotations

import time


class Field:
    def __init__(self) -> None:
        self.data_type = "x"
        self.name = ""

    def rename(self, name: str) -> None:
        self.name = name


class SubField(Field):
    pass


class Unrelated:
    def rename(self, name: str) -> None:
        pass


class Sleepy:
    def pause(self) -> None:
        time.sleep(1)
"#;

/// Classes that all have a `name`: more than the candidate limit implement `Named`.
fn many_named() -> String {
    (0..9)
        .map(|i| {
            format!(
                "class Named{i}:\n    def __init__(self) -> None:\n        self.name = \"\"\n\n\n"
            )
        })
        .collect()
}

#[test]
fn protocol_receivers_dispatch_to_the_classes_implementing_them() {
    let p = Project::new("protocols");
    p.write("pyproject.toml", PROTOCOL_CONFIG)
        .write("pkg/__init__.py", "")
        .write("pkg/views.py", PROTOCOL_VIEWS)
        .write("pkg/impls.py", PROTOCOL_IMPLS)
        .write("pkg/named.py", &many_named());
    let found = reported(&p, &[], "pkg/views.py");
    let expected: BTreeSet<(String, String)> = [
        // `Field` has every member of `FieldView` (`SubField` is reached through it, `Unrelated`
        // lacks `data_type`).
        ("write_view", "MUT201"),
        ("extend_view", "MUT201"),
        // `Sleepy.pause` blocks; a protocol's implementations are never complete (heuristic).
        ("run", "EFF101 [heuristic]"),
    ]
    .iter()
    .map(|(q, r)| ((*q).to_owned(), (*r).to_owned()))
    .collect();
    // `Named` has more implementations than the candidate limit: nothing is dispatched.
    assert_eq!(found, expected);
}

/// Protocol-typed objects handed to helpers that do not type them, and protocols whose
/// implementations heki cannot list.
const PROTOCOL_HANDED: &str = r#"from __future__ import annotations

from typing import Any, Protocol

from pkg.views import FieldView, Named


class Marker(Protocol):
    pass


def rewrite(field: Any) -> None:
    field.data_type = "w"


def rename(obj) -> None:
    obj.name = "m"


class Writer:
    def write(self, view: FieldView) -> None:
        rewrite(view)


def rename_named(named: Named) -> None:
    rename(named)


def mark(marker: Marker) -> None:
    marker.name = "k"
"#;

#[test]
fn a_protocol_typed_argument_ties_a_helper_write_to_the_implementations() {
    let p = Project::new("protocols_handed");
    p.write(
        "pyproject.toml",
        &format!("{PROTOCOL_CONFIG}unresolved = \"report\"\n").replace(
            "select = [\"MUT201\", \"EFF101\"]",
            "select = [\"MUT201\", \"MUT205\"]",
        ),
    )
    .write("pkg/__init__.py", "")
    .write("pkg/views.py", PROTOCOL_VIEWS)
    .write("pkg/impls.py", PROTOCOL_IMPLS)
    .write("pkg/named.py", &many_named())
    .write("pkg/handed.py", PROTOCOL_HANDED);
    let expected: BTreeSet<(String, String)> = [
        // `FieldView` is `Field`: the helper's write is the caller's, and no caller leaves the
        // helper's object unknown.
        ("Writer.write", "MUT201"),
        // `Named` has more implementations than the candidate limit and `Marker` no member:
        // their objects are of unknown class, handed on or written directly.
        ("rename", "MUT205"),
        ("mark", "MUT205"),
    ]
    .iter()
    .map(|(q, r)| ((*q).to_owned(), (*r).to_owned()))
    .collect();
    assert_eq!(reported(&p, &[], "pkg/handed.py"), expected);
    let views: BTreeSet<(String, String)> = [
        ("write_view", "MUT201"),
        ("extend_view", "MUT201"),
        ("rename_named", "MUT205"),
    ]
    .iter()
    .map(|(q, r)| ((*q).to_owned(), (*r).to_owned()))
    .collect();
    assert_eq!(reported(&p, &[], "pkg/views.py"), views);
}

/// Helpers that do not type their parameter, handed objects typed with a protocol (whose
/// implementations heki lists or not) and with one of its implementations.
const PROTOCOL_TARGET_HANDED: &str = r#"from __future__ import annotations

from pkg.impls import Field
from pkg.views import FieldView, Named


def retype(obj) -> None:
    obj.data_type = "w"


def rename(obj) -> None:
    obj.name = "m"


def through_view(view: FieldView) -> None:
    retype(view)


def through_named(named: Named) -> None:
    rename(named)


def through_field(field: Field) -> None:
    retype(field)
"#;

/// A target on a protocol covers the writes through an object typed with it, made directly or
/// by a helper the object is handed to: the object is an instance of the protocol as well as
/// of its implementations. An object typed with an implementation is no instance of the
/// protocol's class family.
#[test]
fn a_protocol_target_covers_the_writes_of_helpers_handed_a_protocol_typed_object() {
    let p = Project::new("protocol_targets_handed");
    p.write(
        "pyproject.toml",
        &PROTOCOL_CONFIG
            .replace("select = [\"MUT201\", \"EFF101\"]", "select = [\"MUT201\"]")
            .replace(
                "targets = [\"Field.data_type\", \"Field.name\"]",
                "targets = [\"FieldView.data_type\", \"Named.name\"]",
            ),
    )
    .write("pkg/__init__.py", "")
    .write("pkg/views.py", PROTOCOL_VIEWS)
    .write("pkg/impls.py", PROTOCOL_IMPLS)
    .write("pkg/named.py", &many_named())
    .write("pkg/handed.py", PROTOCOL_TARGET_HANDED);
    let mut expected: BTreeSet<(String, String)> = [
        ("write_view", "MUT201"),
        ("extend_view", "MUT201"),
        ("rename_named", "MUT201"),
    ]
    .iter()
    .map(|(q, r)| ((*q).to_owned(), (*r).to_owned()))
    .collect();
    assert_eq!(reported(&p, &[], "pkg/views.py"), expected);
    expected = [("through_view", "MUT201"), ("through_named", "MUT201")]
        .iter()
        .map(|(q, r)| ((*q).to_owned(), (*r).to_owned()))
        .collect();
    assert_eq!(reported(&p, &[], "pkg/handed.py"), expected);
}

const CELLS_CONFIG: &str = r#"[project]
name = "t"

[tool.heki.lint]
select = ["MUT203", "MUT204", "MUT206", "MUT207"]

[[tool.heki.read-owners]]
name = "given"
targets = ["pkg.model.Model._given"]
forbidden-readers = ["pkg.cells"]
unresolved = "report"

[[tool.heki.call-owners]]
name = "private"
targets = ["pkg.model.Model._*", "pkg.model.Schema._*"]
forbidden-callers = ["pkg.cells", "pkg.classes"]
unresolved = "report"
"#;

const CELLS_MODEL: &str = r#"from __future__ import annotations


class Model:
    def __init__(self) -> None:
        self._given = {"a"}

    def _takes(self, name: str) -> bool:
        return bool(name)


class Other:
    def __init__(self) -> None:
        self._given = {"b"}


class Factory:
    def build(self, name: str) -> Model:
        return Model()


class Schema:
    @classmethod
    def _first_typed(cls, value: object) -> object:
        return value


class SubSchema(Schema):
    @classmethod
    def _first_typed(cls, value: object) -> object:
        return value


class Plain:
    pass


def untyped():
    return object()
"#;

/// Variables of an enclosing function read by the scopes nested in it, through their closure
/// cells: `self` of a class with no target, a parameter typed with the target's class, and
/// cells that hold more than one binding.
const CELLS: &str = r#"from __future__ import annotations

from pkg.model import Factory, Model, Other, untyped


class Allocation:
    def __init__(self) -> None:
        self._given: set[str] = set()

    def _takes(self, name: str) -> bool:
        return name in self._given

    def listcomp(self, names: list[str]) -> list[str]:
        return [n for n in names if n in self._given]

    def setcomp(self, names: list[str]) -> set[str]:
        return {n for n in names if self._takes(n)}

    def dictcomp(self, names: list[str]) -> dict[str, bool]:
        return {n: n in self._given for n in names}

    def genexpr(self, names: list[str]) -> bool:
        return any(n in self._given for n in names)

    def lambda_(self, names: list[str]) -> list[str]:
        return list(filter(lambda n: self._takes(n), names))

    def nested_def(self, names: list[str]) -> list[str]:
        def keep(n: str) -> bool:
            return n in self._given

        return [n for n in names if keep(n)]

    def nested_comprehensions(self, groups: list[list[str]]) -> list[list[str]]:
        return [[n for n in group if n in self._given] for group in groups]

    def genexpr_in_listcomp(self, groups: list[list[str]]) -> list[bool]:
        return [any(self._takes(n) for n in group) for group in groups]


def listcomp(model: Model, names: list[str]) -> list[str]:
    return [n for n in names if n in model._given]


def setcomp(model: Model, names: list[str]) -> set[str]:
    return {n for n in names if model._takes(n)}


def dictcomp(model: Model, names: list[str]) -> dict[str, bool]:
    return {n: n in model._given for n in names}


def genexpr(model: Model, names: list[str]) -> list[object]:
    return list(model._given for _ in names)


def lambda_(model: Model) -> object:
    return lambda: model._given


def nested_def(model: Model) -> object:
    def inner() -> object:
        return model._given

    return inner


def two_levels(model: Model) -> object:
    def outer() -> list[str]:
        return [n for n in "ab" if n in model._given]

    return outer


def class_body(model: Model) -> object:
    class Local:
        seen = model._given

    return Local


def iteration_variable(models: list[Model]) -> list[object]:
    return [lambda: m._given for m in models]


def generator_in_comprehension(models: list[Model], names: list[str]) -> list[bool]:
    return [any(n in m._given for n in names) for m in models]


def same_name(model: Model, others: list[Other]) -> object:
    readers = [lambda: model._given for model in others]
    return readers, lambda: model._given


def bound_later() -> object:
    f = lambda: m._given
    m = Model()
    return f


def rebound_known(model: Model) -> object:
    f = lambda: model._given
    model = Other()
    return f


def outputs(factory: Factory, names: list[str]) -> None:
    for built in [factory.build(n) for n in names]:
        print(built._given)


def bound_after_generator(names: list[str]) -> object:
    gen = (factory.build(n) for n in names)
    factory = Factory()
    return next(gen)._given


def declared_bound_before_generator(names: list[str]) -> object:
    factory: object = Factory()
    gen = (factory.build(n) for n in names)
    return next(gen)._given


def declared_bound_after_generator(names: list[str]) -> object:
    gen = (factory.build(n) for n in names)
    factory: object = Factory()
    return next(gen)._given


def rebound_unknown(model: Model) -> object:
    f = lambda: model._given
    model = untyped()
    return f


def nonlocal_store(model: Model) -> object:
    def reset() -> None:
        nonlocal model
        model = untyped()

    reset()
    return lambda: model._given, list(model._given for _ in "ab")


def walrus(names: list[str]) -> object:
    found = Model()
    [(found := untyped()) for _ in names]
    return lambda: found._given


def shadowed(model: Model, models: list[Model]) -> object:
    readers = [lambda: model for model in models]

    def reset() -> None:
        nonlocal model
        model = untyped()

    reset()
    return readers, lambda: model._given
"#;

/// A function whose nested function is too large to model and rebinds a variable of the
/// function through `nonlocal`: nothing heki sees creates that nested function.
fn unmodeled_rebinding() -> String {
    let mut lines = vec![
        "def unmodeled(model: Model) -> object:".to_owned(),
        "    def huge(xs):".to_owned(),
        "        def reset() -> None:".to_owned(),
        "            nonlocal model".to_owned(),
        "            model = untyped()".to_owned(),
        String::new(),
        "        reset()".to_owned(),
    ];
    let mut pad = "        ".to_owned();
    for i in 0..14 {
        lines.push(format!("{pad}try:"));
        lines.push(format!("{pad}    if xs:"));
        lines.push(format!("{pad}        return {i}"));
        lines.push(format!("{pad}    print(xs)"));
        lines.push(format!("{pad}finally:"));
        pad.push_str("    ");
    }
    lines.push(format!("{pad}print(xs)"));
    lines.push(String::new());
    lines.push("    return huge, lambda: model._given".to_owned());
    format!("\n\n{}\n", lines.join("\n"))
}

/// `type(obj)` and the objects whose class it cannot tie to one class.
const CLASS_OF: &str = r#"from __future__ import annotations

from typing import Protocol

from pkg.model import Plain, Schema


class HasFirst(Protocol):
    def _first_typed(self, value: object) -> object: ...


class Bare:
    pass


def call(schema: Schema) -> object:
    return type(schema)._first_typed(schema)


def constructed(schema: Schema) -> object:
    return type(schema)()._first_typed(schema)


def protocol(value: HasFirst) -> object:
    return type(value)._first_typed(value)


def union(value: Schema | Plain) -> object:
    return type(value)._first_typed(value)


def neither(value: Bare | Plain) -> object:
    return type(value)._first_typed(value)


def unknown(value) -> object:
    return type(value)._first_typed(value)


def created(value: Schema) -> object:
    return type("Made", (Schema,), {})._first_typed(value)
"#;

fn cells_project(name: &str) -> Project {
    let p = Project::new(name);
    p.write("pyproject.toml", CELLS_CONFIG)
        .write("pkg/__init__.py", "")
        .write("pkg/model.py", CELLS_MODEL)
        .write("pkg/cells.py", &format!("{CELLS}{}", unmodeled_rebinding()))
        .write("pkg/classes.py", CLASS_OF);
    p
}

fn pairs(items: &[(&str, &str)]) -> BTreeSet<(String, String)> {
    items
        .iter()
        .map(|(q, r)| ((*q).to_owned(), (*r).to_owned()))
        .collect()
}

/// A closure cell holds every value the function owning it binds to it: a scope nested in a
/// function (a comprehension or generator expression with a scope of its own, a lambda, a
/// nested function or class) reads `self` and the function's other variables with their
/// class, in a comprehension before 3.12 as in an inlined one. A variable a nested scope
/// rebinds, or bound to a value of unknown class, stays of unknown class.
#[test]
fn closure_cells_hold_the_values_the_enclosing_function_binds() {
    let p = cells_project("closure_cells");
    for version in ["py311", "py312"] {
        let mut expected = pairs(&[
            // `self` is an `Allocation`, which has no target: no shape reports.
            ("listcomp", "MUT203"),
            ("setcomp", "MUT204"),
            ("dictcomp", "MUT203"),
            ("genexpr", "MUT203"),
            ("lambda_.<locals>.<lambda>", "MUT203"),
            ("nested_def.<locals>.inner", "MUT203"),
            ("two_levels.<locals>.outer", "MUT203"),
            ("class_body", "MUT203"),
            // A comprehension's iteration variable, in a comprehension's own scope before 3.12
            // and a cell of the function from 3.12, read by the scopes nested in the
            // comprehension; the function's own variable of the name, read by a scope outside
            // it.
            ("generator_in_comprehension", "MUT203"),
            ("same_name.<locals>.<lambda>", "MUT203"),
            // Read once bound, whenever the lambda runs.
            ("bound_later.<locals>.<lambda>", "MUT203"),
            // A `Model` or an `Other`.
            ("rebound_known.<locals>.<lambda>", "MUT203"),
            // What the comprehension builds, and the generator yields from a cell bound after
            // the generator is made: `Model`s.
            ("outputs", "MUT203"),
            ("bound_after_generator", "MUT203"),
            // A declared variable holds the narrower value bound to it; the declaration stands
            // for a binding not computed yet when the generator is made.
            ("declared_bound_before_generator", "MUT203"),
            ("declared_bound_after_generator", "MUT206"),
            // `untyped` has no return annotation, and its one return constructs an `object`,
            // which has no `_given`: the cell holds a `Model` or an `object`.
            ("rebound_unknown.<locals>.<lambda>", "MUT203"),
            ("nonlocal_store.<locals>.<lambda>", "MUT206"),
            ("nonlocal_store.<locals>.<genexpr>", "MUT206"),
            // `reset` rebinds the function's `model`, not the comprehension's.
            ("shadowed.<locals>.<lambda>", "MUT206"),
            ("unmodeled.<locals>.<lambda>", "MUT206"),
        ]);
        // The lambda is nested in the comprehension's own scope before 3.12. The walrus binds
        // `found` from the comprehension's own scope before 3.12, a nested scope rebinding it;
        // from 3.12 the function binds it to a `Model` or the `object` `untyped` constructs.
        expected.extend(pairs(&if version == "py311" {
            [
                (
                    "iteration_variable.<locals>.<listcomp>.<locals>.<lambda>",
                    "MUT203",
                ),
                ("walrus.<locals>.<lambda>", "MUT206"),
            ]
        } else {
            [
                ("iteration_variable.<locals>.<lambda>", "MUT203"),
                ("walrus.<locals>.<lambda>", "MUT203"),
            ]
        }));
        assert_eq!(
            reported(&p, &["--target-version", version], "pkg/cells.py"),
            expected,
            "{version}"
        );
    }
}

/// `type(obj)` of an instance of a project class is a class object that may be a subclass, as
/// `cls` in a class method is: calling a method on it dispatches to the overrides too. For a
/// protocol it is one of the classes implementing it, for a union one of its classes (a class
/// without the method adds no target); it is unknown for an object of unknown class and a class
/// `type` creates.
#[test]
fn type_of_an_instance_is_its_class_or_a_subclass() {
    let p = cells_project("type_of_instance");
    let expected = pairs(&[
        ("call", "MUT204"),
        ("constructed", "MUT204"),
        ("protocol", "MUT204"),
        ("union", "MUT204"),
        ("unknown", "MUT207"),
        ("created", "MUT207"),
    ]);
    assert_eq!(reported(&p, &[], "pkg/classes.py"), expected);
    let (_, stdout, _) = p.check(&["--output-format", "concise"]);
    assert!(
        stdout.contains(
            "`call` calls `pkg.model.Schema._first_typed` or `pkg.model.SubSchema._first_typed`"
        ),
        "{stdout}"
    );
    assert!(
        stdout.contains(
            "`union` calls `pkg.model.Schema._first_typed` or `pkg.model.SubSchema._first_typed`"
        ),
        "{stdout}"
    );
}

const CLASS_OBJECT_CONFIG: &str = r#"[project]
name = "t"

[tool.heki.lint]
select = ["MUT203", "MUT204", "EFF201"]

[[tool.heki.call-owners]]
name = "data-types"
targets = ["pkg.types.DataType"]
forbidden-callers = ["pkg.uses"]

[[tool.heki.call-owners]]
name = "private"
targets = ["pkg.types.DataType._*", "pkg.types.Handler.__call__"]
forbidden-callers = ["pkg.uses"]

[[tool.heki.read-owners]]
name = "members"
targets = ["pkg.types.DataType.HOLDS_MEMBERS"]
forbidden-readers = ["pkg.uses"]

[[tool.heki.effect-boundaries]]
name = "pure"
scopes = ["pkg.uses.class_attribute", "pkg.uses.named_class"]
forbid-reads = ["pkg.types.DataType.HOLDS_MEMBERS"]
"#;

const CLASS_OBJECT_TYPES: &str = r#"from __future__ import annotations

from typing import Protocol


class DataType:
    HOLDS_MEMBERS = True

    def __init__(self, *, is_dict: bool = False, is_list: bool = False) -> None:
        self.is_dict = is_dict
        self.is_list = is_list

    @classmethod
    def _of(cls, flag: bool) -> DataType:
        return cls(is_list=flag)


class Leaf(DataType):
    pass


class Other:
    HOLDS_MEMBERS = False

    def __init__(self, *, is_dict: bool = False) -> None:
        self.is_dict = is_dict


class Members(Protocol):
    HOLDS_MEMBERS: bool

    def __init__(self, *, is_dict: bool = False) -> None: ...


class Handler:
    def __call__(self, value: object) -> None:
        print(value)
"#;

/// Values typed `type[C]` (a parameter, a property, a return, the items of a container, a
/// local, an attribute) and the class objects that read class attributes.
const CLASS_OBJECT_USES: &str = r#"from __future__ import annotations

import typing
from typing import Any, Optional, Type, Union

from pkg import types
from pkg.types import DataType, Handler, Leaf, Members, Other


class Config:
    kind: type[DataType] = DataType


class Parser:
    def __init__(self, data_type: type[DataType]) -> None:
        self._data_type = data_type

    @property
    def data_type(self) -> type[DataType]:
        return self._data_type

    @property
    def maybe_type(self) -> Optional[type[DataType]]:
        return self._data_type

    @property
    def untyped(self):
        return self._data_type

    @property
    def handler(self) -> Handler:
        return Handler()

    def property_call(self) -> DataType:
        return self.data_type(is_dict=True)

    def property_other_arguments(self) -> DataType:
        return self.data_type(is_list=True)

    def optional_property(self) -> DataType | None:
        maybe = self.maybe_type
        return maybe(is_dict=True) if maybe else None

    def property_alias(self) -> DataType:
        factory = self.data_type
        return factory(is_dict=True)

    def untyped_property(self) -> object:
        return self.untyped(is_dict=True)

    def property_instance(self) -> None:
        self.handler(1)

    def stored_attribute(self) -> DataType:
        factory = self._data_type
        return factory(is_dict=True)


class Child(Parser):
    def super_property(self) -> DataType:
        return super().data_type(is_dict=True)


def parameter(factory: type[DataType]) -> DataType:
    return factory(is_dict=True)


def typing_type(factory: Type[DataType]) -> DataType:
    return factory(is_dict=True)


def typing_module(factory: typing.Type[DataType]) -> DataType:
    return factory(is_dict=True)


def optional(factory: Optional[type[DataType]]) -> DataType | None:
    return factory(is_dict=True) if factory else None


def pep604(factory: type[DataType] | None) -> DataType | None:
    return factory(is_dict=True) if factory else None


def string(factory: "type[DataType]") -> DataType:
    return factory(is_dict=True)


def string_argument(factory: type["DataType"]) -> DataType:
    return factory(is_dict=True)


def subclass(factory: type[Leaf]) -> DataType:
    return factory(is_dict=True)


def module_attribute(factory: type[types.DataType]) -> DataType:
    return factory(is_dict=True)


def other_arguments(factory: type[DataType]) -> DataType:
    return factory(is_list=True)


def union(factory: type[DataType] | type[Other]) -> object:
    return factory(is_dict=True)


def union_argument(factory: type[Union[DataType, Other]]) -> object:
    return factory(is_dict=True)


def protocol(factory: type[Members]) -> object:
    return factory(is_dict=True)


def any_class(factory: type[Any]) -> object:
    return factory(is_dict=True)


def returned() -> type[DataType]:
    return DataType


def return_annotation() -> DataType:
    return returned()(is_dict=True)


def items(kinds: list[type[DataType]]) -> None:
    for kind in kinds:
        kind(is_dict=True)


def registry(by_name: dict[str, type[DataType]], name: str) -> DataType:
    return by_name[name](is_dict=True)


def local_annotation(name: str) -> DataType:
    kind: type[DataType] = Leaf if name else DataType
    return kind(is_dict=True)


def lookup(name: str) -> object:
    return name


def narrower_class(leaf: Leaf) -> DataType:
    kind: type[DataType] = type(leaf)
    return kind(is_dict=True)


def declared_over_other(name: str) -> DataType:
    kind: type[DataType] = lookup(name)
    return kind(is_dict=True)


DEFAULT_KIND: type[DataType] = Leaf


def module_default() -> DataType:
    return DEFAULT_KIND(is_dict=True)


def class_attribute_annotation(config: Config) -> DataType:
    kind = config.kind
    return kind(is_dict=True)


def class_method(model_type: type[DataType]) -> DataType:
    return model_type._of(True)


def class_attribute(model_type: type[DataType]) -> bool:
    return model_type.HOLDS_MEMBERS


def named_class() -> bool:
    return DataType.HOLDS_MEMBERS


def through_module() -> bool:
    return types.DataType.HOLDS_MEMBERS


def type_of(data: DataType) -> bool:
    return type(data).HOLDS_MEMBERS


def getattr_class(model_type: type[DataType]) -> bool:
    return getattr(model_type, "HOLDS_MEMBERS")


def other_class(model_type: type[Other]) -> bool:
    return model_type.HOLDS_MEMBERS


def protocol_class(model_type: type[Members]) -> bool:
    return model_type.HOLDS_MEMBERS


def instance(data: DataType) -> bool:
    return data.HOLDS_MEMBERS


class Builder(DataType):
    @classmethod
    def own_class(cls) -> bool:
        return cls.HOLDS_MEMBERS
"#;

/// A value typed `type[C]` / `typing.Type[C]` (also optional, quoted, or inside a container) is
/// the class object of `C` or a subclass, as `cls` is: calling it constructs `C`, a class method
/// called on it runs `C`'s, and reading an attribute through it reads `C`'s class attribute, as a
/// read through any class object does (for `read-owners` and an effect boundary's
/// `forbid-reads`). A call of a property's value (`self.data_type(...)`) calls what the
/// property's annotation says it returns. A class object of a protocol, of `Any`, or of either of
/// two classes is of no known class.
#[test]
fn class_object_annotations_construct_call_and_read_their_class() {
    let p = Project::new("class_objects");
    p.write("pyproject.toml", CLASS_OBJECT_CONFIG)
        .write("pkg/__init__.py", "")
        .write("pkg/types.py", CLASS_OBJECT_TYPES)
        .write("pkg/uses.py", CLASS_OBJECT_USES);
    let expected = pairs(&[
        ("Parser.property_call", "MUT204"),
        ("Parser.property_other_arguments", "MUT204"),
        ("Parser.optional_property", "MUT204"),
        ("Parser.property_alias", "MUT204"),
        ("Parser.property_instance", "MUT204"),
        ("Parser.stored_attribute", "MUT204"),
        ("Child.super_property", "MUT204"),
        ("parameter", "MUT204"),
        ("typing_type", "MUT204"),
        ("typing_module", "MUT204"),
        ("other_arguments", "MUT204"),
        ("optional", "MUT204"),
        ("pep604", "MUT204"),
        ("string", "MUT204"),
        ("string_argument", "MUT204"),
        ("subclass", "MUT204"),
        ("module_attribute", "MUT204"),
        ("return_annotation", "MUT204"),
        ("items", "MUT204"),
        ("registry", "MUT204"),
        ("local_annotation", "MUT204"),
        ("narrower_class", "MUT204"),
        ("declared_over_other", "MUT204"),
        ("module_default", "MUT204"),
        ("class_attribute_annotation", "MUT204"),
        ("class_method", "MUT204"),
        ("class_attribute", "MUT203"),
        ("class_attribute", "EFF201"),
        ("named_class", "MUT203"),
        ("named_class", "EFF201"),
        ("through_module", "MUT203"),
        ("type_of", "MUT203"),
        ("getattr_class", "MUT203"),
        ("instance", "MUT203"),
        ("Builder.own_class", "MUT203"),
    ]);
    assert_eq!(reported(&p, &[], "pkg/uses.py"), expected);
}

/// Factories annotated with the callable they return, an attribute and a property holding one,
/// and aliases of the types they give, in another module than the calls.
const CALLABLE_FACTORIES: &str = r#"from __future__ import annotations

import typing
from collections.abc import Callable
from typing import Annotated, Any, Optional, TypeVar, Union

from pkg.model import Model, Ref

T = TypeVar("T")
M = TypeVar("M", bound=Model)
MaybeModel = Optional[Model]
Models = list[Model]


def model_factory() -> Callable[..., Model]: ...


def model_maker() -> typing.Callable[[str], "Model"]: ...


def bound_factory() -> Callable[..., M]: ...


def list_factory() -> Callable[..., Models]: ...


def nested_factory() -> Callable[..., Callable[..., Model]]: ...


def _load() -> Any: ...


FACTORY: Callable[..., Model] = _load()


def maybe_factory() -> Callable[..., Model | None]: ...


def optional_factory() -> Callable[..., Optional[Model]]: ...


def union_none_factory() -> Callable[..., Union[Model, None]]: ...


def alias_factory() -> Callable[..., MaybeModel]: ...


def either_factory() -> Callable[..., Model | Ref]: ...


def either_callable() -> Callable[..., Model] | Callable[..., Ref]: ...


def annotated_factory() -> Callable[..., Annotated[Model, "made"]]: ...


def annotated_none_factory() -> Callable[..., Annotated[Model | None, "maybe"]]: ...


def typevar_factory() -> Callable[..., T]: ...


def any_factory() -> Callable[..., Any]: ...


def object_factory() -> Callable[..., object]: ...


def bare_factory() -> Callable: ...


class Settings:
    factory: Callable[..., Model]
    maybe: Callable[..., Model | None]

    @property
    def maker(self) -> Callable[[str], Model]: ...
"#;

/// Calls of the values the factories return. Each function writes `Model.fields` on what the
/// call gives: reported when the call gives a `Model`.
const CALLABLE_CALLS: &str = r#"from __future__ import annotations

from collections.abc import Callable

from pkg.factories import (
    FACTORY,
    MaybeModel,
    Models,
    Settings,
    alias_factory,
    annotated_factory,
    annotated_none_factory,
    any_factory,
    bare_factory,
    bound_factory,
    either_callable,
    either_factory,
    list_factory,
    maybe_factory,
    model_factory,
    model_maker,
    nested_factory,
    object_factory,
    optional_factory,
    typevar_factory,
    union_none_factory,
)
from pkg.model import Model


class LocalModel(Model):
    pass


class Builder:
    def _model_class(self) -> Callable[..., Model]:
        return LocalModel

    def __init__(self) -> None:
        self.model = self._model_class()()

    def built(self) -> None:
        self.model.fields = []


def function_factory() -> None:
    model_factory()().fields = []


def typing_callable() -> None:
    model_maker()("x").fields = []


def parameter(make: Callable[[str], Model]) -> None:
    make("x").fields = []


def local_value() -> None:
    make = model_factory()
    made = make()
    made.fields = []


def bound_typevar() -> None:
    bound_factory()().fields = []


def alias_items() -> None:
    list_factory()()[0].fields = []


def imported_alias(make: Callable[..., Models]) -> None:
    make()[0].fields = []


def nested() -> None:
    nested_factory()()().fields = []


def annotated() -> None:
    annotated_factory()().fields = []


def imported_global() -> None:
    FACTORY().fields = []


def attribute(s: Settings) -> None:
    s.factory().fields = []


def property_value(s: Settings) -> None:
    s.maker("x").fields = []


def maybe_none() -> None:
    maybe_factory()().fields = []


def optional() -> None:
    optional_factory()().fields = []


def union_none() -> None:
    union_none_factory()().fields = []


def optional_alias() -> None:
    alias_factory()().fields = []


def imported_optional_alias(make: Callable[..., MaybeModel]) -> None:
    make().fields = []


def either() -> None:
    either_factory()().fields = []


def either_of_two_callables() -> None:
    either_callable()().fields = []


def annotated_none() -> None:
    annotated_none_factory()().fields = []


def unbound_typevar() -> None:
    typevar_factory()().fields = []


def any_result() -> None:
    any_factory()().fields = []


def object_result() -> None:
    object_factory()().fields = []


def bare_callable() -> None:
    bare_factory()().fields = []


def attribute_maybe(s: Settings) -> None:
    s.maybe().fields = []
"#;

/// A call of a value annotated `Callable[..., T]` (or `Callable[[...], T]`) gives a `T` when `T`
/// is one class: a factory method of the class itself, a function, a parameter, a global, an
/// attribute, and a property of another module, a type variable bound to a class, an alias of a
/// container of one class (in the module or imported), `Annotated[T, ...]`, and another
/// `Callable`. The call stays of no known class when `T` may be `None` (`| None`, `Optional`,
/// `Union[..., None]`, inside `Annotated`, an alias of such a type in the module or imported), is
/// a union of classes, an unbound type variable, `Any` or `object`, for a bare `Callable`, and
/// for either of two callables giving different classes.
#[test]
fn calling_a_callable_value_gives_the_one_class_it_returns() {
    let p = Project::new("callable_results");
    p.write("pyproject.toml", CONFIG)
        .write("pkg/__init__.py", "")
        .write("pkg/model.py", MODEL)
        .write("pkg/store.py", STORE)
        .write("pkg/factories.py", CALLABLE_FACTORIES)
        .write("pkg/callables.py", CALLABLE_CALLS);
    let expected = pairs(&[
        ("Builder.built", "MUT201"),
        ("function_factory", "MUT201"),
        ("typing_callable", "MUT201"),
        ("parameter", "MUT201"),
        ("local_value", "MUT201"),
        ("bound_typevar", "MUT201"),
        ("alias_items", "MUT201"),
        ("imported_alias", "MUT201"),
        ("nested", "MUT201"),
        ("annotated", "MUT201"),
        ("imported_global", "MUT201"),
        ("attribute", "MUT201"),
        ("property_value", "MUT201"),
    ]);
    assert_eq!(reported(&p, &[], "pkg/callables.py"), expected);
}

const REFUSED_CONFIG: &str = r#"[project]
name = "t"

[tool.heki.lint]
select = ["MUT201"]
ignore = ["MUT205"]

[[tool.heki.write-owners]]
name = "values"
targets = [
    "Amount.value",
    "Frozen.value",
    "Frozen.items",
    "Settings.debug",
    "Settings.limit",
    "Settings._cache",
    "Base.debug",
    "Thawed.value",
    "Counter.value",
    "Settings.total",
    "Pinned.value",
    "Loose.value",
    "Thawable.debug",
    "Frozen.pending",
    "Frozen.parts",
    "Frozen.mixed",
    "Made.value",
]
allowed-writers = ["pkg.refusing.*"]
"#;

const REFUSING: &str = r#"import collections
import dataclasses
import functools
from typing import TYPE_CHECKING, NamedTuple

from pydantic import BaseModel, ConfigDict, Field


class Amount(NamedTuple):
    value: int


@dataclasses.dataclass(frozen=True)
class Frozen:
    value: int = 0
    items: list[int] = dataclasses.field(default_factory=list)
    pending: list[int] | collections.deque[int] = dataclasses.field(default_factory=list)
    parts: tuple[int, ...] = ()
    mixed: list[int] | tuple[int, ...] = ()


class Settings(BaseModel):
    model_config = ConfigDict(frozen=True)
    debug: bool = False
    limit: int = Field(default=0)
    _cache: int = 0

    @functools.cached_property
    def total(self) -> int:
        return 1


class Base(BaseModel):
    model_config = ConfigDict(frozen=True)
    debug: bool = False


class Open(Base):
    model_config = ConfigDict(frozen=False)


@dataclasses.dataclass(frozen=True)
class Thawed:
    value: int = 0


class Thawing(Thawed):
    def __setattr__(self, name: str, value: object) -> None:
        object.__setattr__(self, name, value)


class Counter:
    def __init__(self) -> None:
        self.value = 0


if TYPE_CHECKING:

    @dataclasses.dataclass(frozen=True)
    class Pinned:
        value: int = 0

else:

    @dataclasses.dataclass
    class Pinned:
        value: int = 0


if TYPE_CHECKING:

    @dataclasses.dataclass(frozen=True)
    class Loose:
        value: int = 0

else:

    class Loose:
        value: int = 0


if TYPE_CHECKING:

    @dataclasses.dataclass(frozen=True)
    class Made:
        value: int = 0

else:
    Made = dataclasses.make_dataclass("Made", [("value", int, 0)])


class Thawable(BaseModel):
    model_config = ConfigDict(frozen=True)
    debug: bool = False


Thawable.model_config = ConfigDict(frozen=False)
"#;

const REFUSED: &str = r#"import argparse

from pkg.refusing import (
    Amount,
    Base,
    Counter,
    Frozen,
    Loose,
    Made,
    Pinned,
    Settings,
    Thawable,
    Thawed,
)


def stores_a_named_tuple_field(a: Amount) -> None:
    a.value = 1


def stores_a_frozen_field(f: Frozen) -> None:
    f.value = 1


def deletes_a_frozen_field(f: Frozen) -> None:
    del f.value


def sets_a_frozen_field(f: Frozen) -> None:
    setattr(f, "value", 1)


def deletes_with_delattr(f: Frozen) -> None:
    delattr(f, "value")


def stores_on_a_frozen_model(s: Settings) -> None:
    s.debug = True


def stores_a_frozen_model_field_with_a_specifier(s: Settings) -> None:
    s.limit = 1


def stores_on_a_frozen_model_or_none(s: Settings | None) -> None:
    s.debug = True


def stores_on_a_library_object(ns: argparse.Namespace) -> None:
    ns.value = 1


def stores_on_an_untyped_object(obj) -> None:
    obj.value = 1


def changes_a_container_in_a_frozen_field(f: Frozen) -> None:
    f.items.append(1)


def stores_past_the_guard(f: Frozen) -> None:
    object.__setattr__(f, "value", 1)


def stores_a_private_name(s: Settings) -> None:
    s._cache = 1


def stores_on_a_model_a_subclass_unfreezes(b: Base) -> None:
    b.debug = True


def stores_on_a_class_a_subclass_hooks(t: Thawed) -> None:
    t.value = 1


def stores_on_a_plain_class(c: Counter) -> None:
    c.value = 1


def extends_a_list_in_a_frozen_field(f: Frozen) -> None:
    f.items += [1]


def invalidates_a_cached_property(s: Settings) -> None:
    del s.total


def stores_on_a_class_frozen_for_type_checkers(p: Pinned) -> None:
    p.value = 1


def stores_on_a_model_unfrozen_after_its_body(t: Thawable) -> None:
    t.debug = True


def stores_on_a_plain_class_frozen_for_type_checkers(o: Loose) -> None:
    o.value = 1


def extends_a_list_or_deque_in_a_frozen_field(f: Frozen) -> None:
    f.pending += [1]


def extends_a_tuple_in_a_frozen_field(f: Frozen) -> None:
    f.parts += (1,)


def extends_a_list_or_tuple_in_a_frozen_field(f: Frozen) -> None:
    f.mixed += (1,)


def stores_on_a_class_made_at_run_time(m: Made) -> None:
    m.value = 1
"#;

/// A store or deletion the class refuses raises and writes nothing: a field of a `NamedTuple`
/// or of a frozen dataclass (also through `setattr` and `delattr`), a public field of a frozen
/// pydantic model, also one given by `Field(...)`, and `+=` on a frozen tuple field, which makes
/// a new tuple. A change in place of a container a frozen field holds (also by `+=` on a list or a
/// deque, which changes it before the store raises), a store past the class's
/// `__setattr__`, a private name and a `cached_property` of a model, a store on a class a
/// subclass unfreezes or gives a `__setattr__`, on a class frozen only for type checkers (a
/// dataclass, a plain class or a `make_dataclass` class at run time), `+=` on a field that may
/// hold a list or a tuple, and a store on a model whose configuration is replaced after its body
/// are writes.
#[test]
fn a_store_the_class_refuses_writes_nothing() {
    let p = Project::new("refused_stores");
    p.write("pyproject.toml", REFUSED_CONFIG)
        .write("pkg/__init__.py", "")
        .write("pkg/refusing.py", REFUSING)
        .write("pkg/refused.py", REFUSED);
    let expected: BTreeSet<(String, String)> = [
        "changes_a_container_in_a_frozen_field",
        "stores_past_the_guard",
        "stores_a_private_name",
        "stores_on_a_model_a_subclass_unfreezes",
        "stores_on_a_class_a_subclass_hooks",
        "stores_on_a_plain_class",
        "extends_a_list_in_a_frozen_field",
        "invalidates_a_cached_property",
        "stores_on_a_class_frozen_for_type_checkers",
        "stores_on_a_model_unfrozen_after_its_body",
        "stores_on_a_plain_class_frozen_for_type_checkers",
        "extends_a_list_or_deque_in_a_frozen_field",
        "extends_a_list_or_tuple_in_a_frozen_field",
        "stores_on_a_class_made_at_run_time",
    ]
    .into_iter()
    .map(|q| (q.to_owned(), "MUT201".to_owned()))
    .collect();
    assert_eq!(reported(&p, &[], "pkg/refused.py"), expected);
}

/// A module of `allowed-writers` with classes that refuse a store, each with the code that lets
/// it through again, or that looks as if it did.
const LETTING: &str = r#"import sys
from collections.abc import Sequence
from dataclasses import dataclass
from typing import TYPE_CHECKING, NamedTuple

from pydantic import BaseModel, ConfigDict
from vendor import Recorder


class Hidden(NamedTuple):
    value: int


class Hiding(Hidden):
    value = 0


class Mixed(NamedTuple):
    value: int


class Mixin:
    value = 0


class Mixing(Mixin, Mixed):
    pass


class Kept(NamedTuple):
    value: int


class Annotating(Kept):
    value: int


class Slotted(Kept):
    __slots__ = ()
    value = 0


class Listed(Kept, Sequence):
    __slots__ = ()
    value = 0


class Slots(NamedTuple):
    value: int


class Sometimes(Slots):
    if sys.version_info < (3, 11):
        __slots__ = ()
    value = 0


class Checked(Kept):
    if TYPE_CHECKING:
        value = 0


class Behind(Kept, Mixin):
    pass


class Item(BaseModel):
    model_config = ConfigDict(frozen=True)
    value: int = 0


Item.model_config["frozen"] = False


class Popped(BaseModel):
    model_config = ConfigDict(frozen=True)
    value: int = 0

    @classmethod
    def thaw(cls) -> None:
        config = cls.model_config
        config.pop("frozen")


class Updated(BaseModel):
    model_config = ConfigDict(frozen=True)
    value: int = 0


Updated.model_config.update({"frozen": False})


class Handed(BaseModel):
    model_config = ConfigDict(frozen=True)
    value: int = 0


def thaw(config: ConfigDict) -> None:
    config["frozen"] = False


thaw(Handed.model_config)


class InBody(BaseModel):
    model_config = ConfigDict(frozen=True)
    model_config["frozen"] = False
    value: int = 0


class Elsewhere(BaseModel):
    model_config = ConfigDict(frozen=True)
    value: int = 0


class Titled(BaseModel):
    model_config = ConfigDict(frozen=True)
    model_config["title"] = "titled"
    model_config.update({"title": "titled"})
    value: int = 0


Titled.model_config["title"] = "Titled"
Titled.model_config.update(title="titled", frozen=True)
Titled.model_config["frozen"] = True
Titled.model_config.setdefault("frozen", False)
OPEN = dict(Titled.model_config)
OPEN["frozen"] = False
OPEN.update(Titled.model_config)


@dataclass(frozen=True)
class Batch:
    count: list[int]
    value: int = 0


class Counted(Sequence, Batch):
    def __len__(self) -> int:
        return len(self.count)

    def __getitem__(self, i: int) -> int:
        return self.count[i]


class Valued(Mixin, Batch):
    pass


class Storing:
    def __setattr__(self, name: str, value: object) -> None:
        object.__setattr__(self, name, value)


class Stored(Storing, Batch):
    pass


class Recorded(Recorder, Batch):
    pass
"#;

/// Another module changing the configuration of a model in place.
const THAWING: &str = r#"from pkg.letting import Elsewhere

Elsewhere.model_config["frozen"] = False
"#;

const LET: &str = r#"from pkg.letting import (
    Behind,
    Counted,
    Elsewhere,
    Handed,
    Hidden,
    InBody,
    Item,
    Kept,
    Mixed,
    Popped,
    Recorded,
    Slots,
    Stored,
    Titled,
    Updated,
    Valued,
)


def stores_a_field_a_subclass_hides(h: Hidden) -> None:
    h.value = 1


def sets_a_field_a_subclass_hides(h: Hidden) -> None:
    setattr(h, "value", 1)


def stores_a_field_a_mixin_hides(m: Mixed) -> None:
    m.value = 1


def stores_a_field_a_subclass_hides_on_some_versions(s: Slots) -> None:
    s.value = 1


def stores_a_field_no_subclass_hides(k: Kept) -> None:
    k.value = 1


def stores_a_field_a_mixin_after_the_tuple_names(b: Behind) -> None:
    b.value = 1


def stores_on_a_model_thawed_by_key(i: Item) -> None:
    i.value = 1


def deletes_from_a_model_thawed_by_key(i: Item) -> None:
    del i.value


def stores_on_a_model_thawed_through_an_alias(p: Popped) -> None:
    p.value = 1


def stores_on_a_model_thawed_by_an_update(u: Updated) -> None:
    u.value = 1


def stores_on_a_model_thawed_by_a_helper(h: Handed) -> None:
    h.value = 1


def stores_on_a_model_thawed_in_its_body(i: InBody) -> None:
    i.value = 1


def stores_on_a_model_thawed_by_another_module(e: Elsewhere) -> None:
    e.value = 1


def stores_on_a_model_that_stays_frozen(t: Titled) -> None:
    t.value = 1


def stores_a_frozen_field_a_library_class_names(c: Counted) -> None:
    c.count = []


def extends_a_frozen_field_a_library_class_names(c: Counted) -> None:
    c.count += [2]


def stores_a_frozen_field_a_mixin_names(v: Valued) -> None:
    v.value = 1


def stores_past_a_frozen_class_through_a_mixin(s: Stored) -> None:
    s.value = 1


def stores_past_a_frozen_class_through_an_unknown_class(r: Recorded) -> None:
    r.value = 1
"#;

/// A class that refuses a store may let it through again: a class before the `NamedTuple` along
/// the MRO binds the field to a value, which hides the tuple's read-only descriptor, or code
/// changes `frozen` in the configuration of a pydantic model in place, which each store reads.
/// The store is then a write. It stays none where the subclass only annotates the field, binds
/// it for type checkers alone, has no `__dict__` to keep it in, or names the mixin after the
/// tuple, and where the code reads or copies the configuration, changes another key of it, or
/// sets `frozen` to `True`. A frozen dataclass refuses the store in its `__setattr__`, so a class
/// before it lets the store through only with a `__setattr__` of its own, which a class heki does
/// not know may have: one that only has an attribute of the field's name changes nothing, and
/// `+=` on the list the field holds changes that list in place.
#[test]
fn a_store_a_class_lets_through_again_is_a_write() {
    let targets = [
        "Hidden",
        "Mixed",
        "Kept",
        "Item",
        "Popped",
        "Updated",
        "Handed",
        "InBody",
        "Elsewhere",
        "Titled",
        "Slots",
        "Valued",
        "Stored",
        "Recorded",
    ]
    .map(|class| format!("\"{class}.value\""))
    .into_iter()
    .chain(["\"Counted.count\"".to_owned()])
    .collect::<Vec<_>>()
    .join(", ");
    let config = format!(
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT201\"]\n\n\
         [[tool.heki.write-owners]]\nname = \"values\"\ntargets = [{targets}]\n\
         allowed-writers = [\"pkg.letting.*\"]\n"
    );
    let p = Project::new("let_through_stores");
    p.write("pyproject.toml", &config)
        .write("pkg/__init__.py", "")
        .write("pkg/letting.py", LETTING)
        .write("pkg/thawing.py", THAWING)
        .write("pkg/let.py", LET);
    let expected: BTreeSet<(String, String)> = [
        "stores_a_field_a_subclass_hides",
        "sets_a_field_a_subclass_hides",
        "stores_a_field_a_mixin_hides",
        "stores_a_field_a_subclass_hides_on_some_versions",
        "stores_on_a_model_thawed_by_key",
        "deletes_from_a_model_thawed_by_key",
        "stores_on_a_model_thawed_through_an_alias",
        "stores_on_a_model_thawed_by_an_update",
        "stores_on_a_model_thawed_by_a_helper",
        "stores_on_a_model_thawed_in_its_body",
        "stores_on_a_model_thawed_by_another_module",
        "extends_a_frozen_field_a_library_class_names",
        "stores_past_a_frozen_class_through_a_mixin",
        "stores_past_a_frozen_class_through_an_unknown_class",
    ]
    .into_iter()
    .map(|q| (q.to_owned(), "MUT201".to_owned()))
    .collect();
    assert_eq!(reported(&p, &[], "pkg/let.py"), expected);
    let in_place: BTreeSet<(String, String)> = BTreeSet::from([(
        "extends_a_frozen_field_a_library_class_names".to_owned(),
        "MUT108".to_owned(),
    )]);
    assert_eq!(
        reported(
            &p,
            &["--select", "MUT108", "--ignore", "MUT201"],
            "pkg/let.py"
        ),
        in_place
    );
}

/// What code may do with the configuration of the frozen pydantic model `M`, and whether the
/// model may take a store of its field after it: it may once the configuration is in a container
/// or among `*args`, where heki does not follow it.
const CONFIG_USES: &[(&str, bool)] = &[
    ("M.model_config.clear()", true),
    ("del M.model_config[\"frozen\"]", true),
    ("M.model_config.update(OPEN)", true),
    ("M.model_config.update(OPTIONS)", true),
    ("M.model_config.update(**OPEN)", true),
    (
        "CONFIG_M = M.model_config\nCONFIG_M[\"frozen\"] = False",
        true,
    ),
    (
        "def merge_M() -> None:\n    config = M.model_config\n    config |= {\"frozen\": False}\n\n\nmerge_M()",
        true,
    ),
    (
        "def extend_M() -> None:\n    config = M.model_config\n    config |= OPEN\n\n\nextend_M()",
        true,
    ),
    (
        "def title_M() -> None:\n    config = M.model_config\n    config |= {\"title\": \"m\"}\n\n\ntitle_M()",
        false,
    ),
    (
        "for model in (M,):\n    model.model_config = ConfigDict(frozen=False)",
        true,
    ),
    ("thaw(\"m\", config=M.model_config)", true),
    ("pass_on(M.model_config)", true),
    ("Tool().thaw(M.model_config)", true),
    ("describe(M.model_config)", false),
    ("copied(M.model_config)", false),
    ("shown(M.model_config)", false),
    ("wide = {**M.model_config}\nwide[\"frozen\"] = False", false),
    ("kept = [M.model_config]\nkept[0][\"frozen\"] = False", true),
    (
        "kept = dict(m=M.model_config)\nkept[\"m\"][\"frozen\"] = False",
        true,
    ),
    ("thaw_each(M.model_config)", true),
    ("run(thaw_one, M.model_config)", true),
    (
        "def apply_M(callback) -> None:\n    callback(M.model_config)\n\n\napply_M(thaw_one)",
        true,
    ),
    ("BaseModel.model_config.clear()", false),
    (
        "for key in (\"title\", \"frozen\"):\n    M.model_config[key] = False",
        true,
    ),
    (
        "for key in (\"title\", \"extra\"):\n    M.model_config[key] = \"m\"",
        false,
    ),
    ("M.model_config[f\"fro{SUFFIX}\"] = False", true),
    ("M.model_config[f\"title{SUFFIX}\"] = \"m\"", false),
    ("describe(config_of(M))", false),
    ("M.model_config.update(ConfigDict(title=\"m\"))", false),
    (
        "M.model_config.update(dict(title=\"m\", frozen=True))",
        false,
    ),
    ("M.model_config.update(ConfigDict(frozen=False))", true),
    ("M.model_config.update(dict(OPEN))", true),
    ("describe(config=M.model_config)", false),
    ("describe(**M.model_config)", false),
    ("copy.deepcopy(M.model_config)[\"frozen\"] = False", false),
    ("MERGED_M = M.model_config | OPEN", false),
    ("CONFIGS_M = [M.model_config]", true),
];

const CONFIG_HELPERS: &str = r#"import copy

from pydantic import BaseModel, ConfigDict

OPEN: dict[str, bool] = {"frozen": False}
OPTIONS = {"frozen": False, "title": "open"}
SUFFIX = str("zen")


def thaw(title: str, *, config: ConfigDict) -> None:
    config["frozen"] = False


def pass_on(config: ConfigDict) -> None:
    thaw("passed", config=config)


def describe(config: ConfigDict | None = None, **options: object) -> str:
    known = config if config is not None else {}
    return str(known.get("title"))


def config_of(model: type[BaseModel]) -> ConfigDict:
    return model.model_config


def shown(config) -> None:
    for key in config:
        print(key)


def thaw_one(config) -> None:
    config["frozen"] = False


def run(callback, config: ConfigDict) -> None:
    callback(config)


def thaw_each(*configs) -> None:
    for config in configs:
        config["frozen"] = False


def copied(config) -> dict[str, object]:
    print(len(config))
    return dict(config)


class Tool:
    def thaw(self, config: ConfigDict) -> None:
        config["frozen"] = False


def fill(engine, values: dict[str, object]) -> None:
    for key, value in values.items():
        engine.model_config[key] = value
    engine.model_config.update(values)
"#;

/// Each use of a model's configuration in [`CONFIG_USES`] makes a store on the model a write
/// exactly where the configuration may no longer be frozen after it. A helper handed the
/// configuration counts by what it does with that parameter, and code changing keys heki cannot
/// read of the `model_config` of an object of no known class changes no model.
#[test]
fn a_use_of_a_configuration_thaws_the_model_it_may_change() {
    let mut models = CONFIG_HELPERS.to_owned();
    let mut uses = String::from("from pkg import models\n");
    let mut targets = Vec::new();
    let mut expected = BTreeSet::new();
    for (i, (code, thaws)) in CONFIG_USES.iter().enumerate() {
        let model = format!("M{i}");
        models.push_str(&format!(
            "\n\nclass {model}(BaseModel):\n    model_config = ConfigDict(frozen=True)\n    value: int = 0\n\n\n{}\n",
            code.replace("M.", &format!("{model}.")).replace("_M", &format!("_{i}")).replace("(M,", &format!("({model},")).replace("(M)", &format!("({model})"))
        ));
        uses.push_str(&format!(
            "\n\ndef use_{i}(m: models.{model}) -> None:\n    m.value = 1\n"
        ));
        targets.push(format!("\"{model}.value\""));
        if *thaws {
            expected.insert((format!("use_{i}"), "MUT201".to_owned()));
        }
    }
    let p = Project::new("configuration_uses");
    p.write(
        "pyproject.toml",
        &format!(
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT201\"]\n\n\
             [[tool.heki.write-owners]]\nname = \"values\"\ntargets = [{}]\n\
             allowed-writers = [\"pkg.models.*\"]\n",
            targets.join(", ")
        ),
    )
    .write("pkg/__init__.py", "")
    .write("pkg/models.py", &models)
    .write("pkg/uses.py", &uses);
    assert_eq!(reported(&p, &[], "pkg/uses.py"), expected, "{models}");
}

/// A function taking any pydantic model by its annotation may change the configuration of every
/// model of the project, also under a key heki cannot read or in a helper it hands the
/// configuration to. One that only reads it there changes none.
#[test]
fn a_function_taking_any_model_thaws_every_model_it_may_change() {
    let cases = [
        ("cls.model_config.clear()", true),
        ("thaw(cls.model_config)", true),
        ("model.model_config.clear()", true),
        ("thaw(model.model_config)", true),
        ("title(model.model_config)", false),
        ("cls.model_config[title(cls.model_config)] = False", true),
        ("title(cls.model_config)", false),
        ("cls.model_config.update(title=\"m\")", false),
    ];
    for (i, (code, thaws)) in cases.into_iter().enumerate() {
        let p = Project::new(&format!("any_model_configured_{i}"));
        p.write(
            "pyproject.toml",
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT201\"]\n\n[[tool.heki.write-owners]]\nname = \"value\"\ntargets = [\"Row.value\"]\nallowed-writers = [\"models.*\"]\n",
        )
        .write("models.py", &format!("from pydantic import BaseModel, ConfigDict\n\n\nclass Row(BaseModel):\n    model_config = ConfigDict(frozen=True)\n    value: int = 0\n\n\ndef thaw(config) -> None:\n    config[\"frozen\"] = False\n\n\ndef title(config) -> str:\n    return str(config.get(\"title\"))\n\n\ndef configure(cls: type[BaseModel], model: BaseModel) -> None:\n    {code}\n"))
        .write("use.py", "from models import Row\n\n\ndef store(row: Row) -> None:\n    row.value = 1\n");
        assert_eq!(!reported(&p, &[], "use.py").is_empty(), thaws, "{code}");
    }
}

/// Each row is a pydantic model `{C}` (and what it needs), the receiver `{R}` a function stores
/// through and the store, and whether the model takes it. Python's answer to each row is
/// checked by running it with pydantic 2.
const FIELD_ROWS: &[(&str, &str, &str, bool)] = &[
    // The metadata of a type inside the field's type belongs to that type.
    (
        "class {C}(BaseModel):\n    number: list[Annotated[int, Field(frozen=True)]] = []\n",
        "{C}",
        "s.number = []",
        true,
    ),
    // pydantic copies the field from the first base, not from the MRO: a plain mixin gives none.
    (
        "class {D}(BaseModel):\n    number: int = 0\n\n\nclass E{D}(BaseModel):\n    number: int = Field(default=0, frozen=True)\n\n\nclass {C}({D}, E{D}):\n    pass\n",
        "{C}",
        "s.number = 1",
        true,
    ),
    (
        "class {D}(BaseModel):\n    number: int = Field(default=0, frozen=True)\n\n\nclass {E}({D}):\n    pass\n\n\nclass E{D}({D}):\n    number: int = 0\n\n\nclass {C}({E}, E{D}):\n    pass\n",
        "{C}",
        "s.number = 1",
        false,
    ),
    (
        "class {D}:\n    number: Annotated[int, Field(frozen=True)]\n\n\nclass {E}(BaseModel):\n    number: int = 0\n\n\nclass {C}({D}, {E}):\n    pass\n",
        "{C}",
        "s.number = 1",
        true,
    ),
    (
        "class {D}(BaseModel):\n    number: int = 0\n\n\nclass {C}({D}):\n    if TYPE_CHECKING:\n        number: int = Field(default=0, frozen=True)\n",
        "{C}",
        "s.number = 1",
        true,
    ),
    (
        "class {C}(BaseModel):\n    number: Annotated[int, Field(frozen=True)] = default\n",
        "{C}",
        "s.number = 1",
        true,
    ),
    (
        "class {C}(BaseModel):\n    number: Annotated[\n        int,\n        Field(frozen=True),\n    ] = 0\n",
        "{C}",
        "s.number = 1",
        false,
    ),
    // The branch that does not freeze the field may be the one that runs, whatever the order.
    (
        "class {C}(BaseModel):\n    if len('a') == 2:\n        number: int = 0\n    else:\n        number: int = Field(default=0, frozen=True)\n",
        "{C}",
        "s.number = 1",
        true,
    ),
    (
        "class {C}(BaseModel):\n    if len('a') == 2:\n        number: int = Field(default=0, frozen=True)\n    else:\n        number: int = 0\n",
        "{C}",
        "s.number = 1",
        true,
    ),
    // Where no statement of the body replaces the field on the other paths, a base keeps it.
    (
        "class {D}(BaseModel):\n    number: int = 0\n\n\nclass {C}({D}):\n    if len('a') == 2:\n        number: int = Field(default=0, frozen=True)\n",
        "{C}",
        "s.number = 1",
        true,
    ),
    (
        "class {D}(BaseModel):\n    number: int = 0\n\n\nclass {C}({D}):\n    if len('a') == 2:\n        number: Annotated[int, Field(frozen=True)]\n",
        "{C}",
        "s.number = 1",
        true,
    ),
    // The value bound last is the field's.
    (
        "class {C}(BaseModel):\n    number: int = Field(default=0, frozen=True)\n    number = Field(default=0, frozen=False)\n",
        "{C}",
        "s.number = 1",
        true,
    ),
    // The annotation written last is the field's.
    (
        "class {C}(BaseModel):\n    number: Annotated[int, Field(frozen=True)]\n    number: int\n",
        "{C}",
        "s.number = 1",
        true,
    ),
    // With its value deleted the field is a plain `int`.
    (
        "class {C}(BaseModel):\n    number: int = Field(default=0, frozen=True)\n    del number\n",
        "{C}",
        "s.number = 1",
        true,
    ),
    (
        "class {C}(BaseModel):\n    number: int = Field(default=0, frozen=True)\n    note = Field(default='', frozen=False)\n    note: str\n",
        "{C}",
        "s.number = 1",
        false,
    ),
    (
        "class {C}(BaseModel):\n    number: int = Field(default=0, frozen=True)\n    note: str = ''\n",
        "{C}",
        "s.number = 1",
        false,
    ),
    (
        "class {C}(BaseModel):\n    number: int = Field(default=0, frozen=True)\n    note: str = ''\n",
        "{C}",
        "s.note = 'x'",
        true,
    ),
    (
        "class {C}(BaseModel):\n    number: int = Field(0, frozen=True)\n",
        "{C}",
        "del s.number",
        false,
    ),
    (
        "class {C}(BaseModel):\n    number: int = Field(default=0, frozen=True)\n",
        "{C}",
        "setattr(s, 'number', 1)",
        false,
    ),
    (
        "class {C}(BaseModel):\n    number: Annotated[int, Field(frozen=True)] = 0\n",
        "{C}",
        "s.number = 1",
        false,
    ),
    (
        "class {C}(BaseModel):\n    number: Annotated[int, 'kg', Field(frozen=True), AfterValidator(abs)]\n",
        "{C}",
        "s.number = 1",
        false,
    ),
    (
        "class {C}(BaseModel):\n    number: Annotated[int, Field(frozen=False)] = 0\n",
        "{C}",
        "s.number = 1",
        true,
    ),
    (
        "class {C}(BaseModel):\n    number: int = Field(default=0, frozen=False)\n",
        "{C}",
        "s.number = 1",
        true,
    ),
    // The value's own setting wins over the metadata's.
    (
        "class {C}(BaseModel):\n    number: Annotated[int, Field(frozen=True)] = Field(default=0, frozen=False)\n",
        "{C}",
        "s.number = 1",
        true,
    ),
    // A later metadata item may be a field specifier that thaws it, or its setting is no literal.
    (
        "OFF = Field(frozen=False)\n\n\nclass {C}(BaseModel):\n    number: Annotated[int, Field(frozen=True), OFF] = 0\n",
        "{C}",
        "s.number = 1",
        true,
    ),
    (
        "FLAG = bool(len('a'))\n\n\nclass {C}(BaseModel):\n    number: int = Field(default=0, frozen=FLAG)\n",
        "{C}",
        "s.number = 1",
        true,
    ),
    // Only the top-level `Annotated` is the field's own.
    (
        "class {C}(BaseModel):\n    number: Annotated[int, Field(frozen=True)] | None = None\n",
        "{C}",
        "s.number = 1",
        true,
    ),
    (
        "class {C}(BaseModel):\n    number: int = Field(default=0, frozen=True)\n\n\nclass {D}({C}):\n    pass\n",
        "{D}",
        "s.number = 1",
        false,
    ),
    (
        "class {C}(BaseModel):\n    number: int = Field(default=0, frozen=True)\n\n\nclass {D}({C}):\n    number: int = 0\n",
        "{D}",
        "s.number = 1",
        true,
    ),
    (
        "class {C}(BaseModel):\n    number: int = Field(default=0, frozen=True)\n\n\nclass {D}({C}):\n    number: int\n",
        "{D}",
        "s.number = 1",
        true,
    ),
    (
        "class {C}(BaseModel):\n    number: int = Field(default=0, frozen=True)\n\n\nclass {D}({C}):\n    number: Any\n",
        "{D}",
        "s.number = 1",
        true,
    ),
    // A store through the parent may reach the subclass.
    (
        "class {C}(BaseModel):\n    number: int = Field(default=0, frozen=True)\n\n\nclass {D}({C}):\n    number: int = 0\n",
        "{C}",
        "s.number = 1",
        true,
    ),
    (
        "class {C}(BaseModel):\n    number: int = Field(default=0, frozen=True)\n\n\nclass {D}({C}):\n    number: int = Field(default=0, frozen=True)\n",
        "{C}",
        "s.number = 1",
        false,
    ),
    (
        "class {C}(BaseModel):\n    number: int = Field(default=0, frozen=True)\n\n\nclass {D}:\n    number: int = 0\n\n\nclass {E}({D}, {C}):\n    pass\n",
        "{E}",
        "s.number = 1",
        true,
    ),
    (
        "class {C}(BaseModel):\n    number: int = Field(default=0, frozen=True)\n\n\nclass {D}({C}):\n    def __setattr__(self, name: str, value: object) -> None:\n        object.__setattr__(self, name, value)\n",
        "{D}",
        "s.number = 1",
        true,
    ),
    (
        "class {C}(BaseModel):\n    number: int = Field(default=0, frozen=True)\n",
        "{C}",
        "object.__setattr__(s, 'number', 1)",
        true,
    ),
    // `+=` changes a list in place before the store raises.
    (
        "class {C}(BaseModel):\n    number: list[int] = Field(default_factory=list, frozen=True)\n",
        "{C}",
        "s.number += [1]",
        true,
    ),
    // Pydantic does not enforce `frozen` of a field in a dataclass.
    (
        "@dataclass\nclass {C}:\n    number: int = Field(default=0, frozen=True)\n",
        "{C}",
        "s.number = 1",
        true,
    ),
    // A field of the model's configuration, which a change of the configuration does not undo.
    (
        "class {C}(BaseModel):\n    number: int = Field(default=0, frozen=True)\n\n\n{C}.model_config['frozen'] = False\n",
        "{C}",
        "s.number = 1",
        false,
    ),
    (
        "def {C}_made(): return 0\n\n\nclass {C}(BaseModel):\n    number: int = Field(default=0, frozen=True)\n\n\n{C}.__setattr__ = {C}_made\n",
        "{C}",
        "s.number = 1",
        true,
    ),
];

/// A project of `header` and one class family per row of `rows` (code, receiver, store,
/// whether the store is a write), with a function storing through the receiver of each; the
/// functions reported are those of the rows that write.
fn check_store_rows(name: &str, header: &str, fields: &[&str], rows: &[(&str, &str, &str, bool)]) {
    let mut models = header.to_owned();
    let mut uses = String::from("from pkg import models\n");
    let mut expected = BTreeSet::new();
    let mut targets = Vec::new();
    for (i, (code, receiver, store, writes)) in rows.iter().enumerate() {
        let fill = |text: &str| {
            ["C", "D", "E"].iter().fold(text.to_owned(), |t, l| {
                t.replace(&format!("{{{l}}}"), &format!("{l}{i}"))
            })
        };
        models.push_str(&format!("\n\n{}", fill(code)));
        uses.push_str(&format!(
            "\n\ndef use_{i}(s: models.{}) -> None:\n    {store}\n",
            fill(receiver)
        ));
        for letter in ["C", "D", "E"] {
            targets.extend(fields.iter().map(|f| format!("\"{letter}{i}.{f}\"")));
        }
        if *writes {
            expected.insert((format!("use_{i}"), "MUT201".to_owned()));
        }
    }
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        &format!(
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT201\"]\n\n\
             [[tool.heki.write-owners]]\nname = \"values\"\ntargets = [{}]\n\
             allowed-writers = [\"pkg.models.*\"]\n",
            targets.join(", ")
        ),
    )
    .write("pkg/__init__.py", "")
    .write("pkg/models.py", &models)
    .write("pkg/uses.py", &uses);
    assert_eq!(reported(&p, &[], "pkg/uses.py"), expected, "{models}");
}

/// A store or deletion a pydantic model refuses for a field given `Field(frozen=True)` (in the
/// value or in the metadata of the annotation) writes nothing: the model's other fields take it.
/// It is a write again where the field is frozen at none of the places pydantic reads, a subclass
/// annotates the field again (also through a parent the receiver is typed as), code binds
/// `__setattr__` or goes past it with `object.__setattr__`, the value changes in place before the
/// store raises (`+=` on a list), or heki cannot read the setting.
#[test]
fn a_field_a_model_freezes_takes_no_store() {
    check_store_rows(
        "model_fields_frozen",
        "from typing import TYPE_CHECKING, Annotated, Any\n\nfrom pydantic import AfterValidator, BaseModel, Field\nfrom pydantic.dataclasses import dataclass\n\ndefault = Field(0, frozen=False)\n",
        &["number", "note"],
        FIELD_ROWS,
    );
}

/// Each row is a class made from `namedtuple("Point", "x y")`, as `FIELD_ROWS`.
const TUPLE_ROWS: &[(&str, &str, &str, bool)] = &[
    (
        "class {C}(namedtuple('Point', 'x y')):\n    __slots__ = ()\n",
        "{C}",
        "s.x = 1",
        false,
    ),
    (
        "class {C}(namedtuple('Point', 'x y')):\n    __slots__ = ()\n",
        "{C}",
        "s.y = 1",
        false,
    ),
    (
        "class {C}(namedtuple('Point', 'x y')):\n    __slots__ = ()\n",
        "{C}",
        "del s.x",
        false,
    ),
    (
        "class {C}(namedtuple('Point', 'x y')):\n    __slots__ = ()\n",
        "{C}",
        "setattr(s, 'x', 1)",
        false,
    ),
    // The field stays a read-only descriptor where the class has a `__dict__`, which takes
    // other names.
    (
        "class {C}(namedtuple('Point', 'x y')):\n    pass\n",
        "{C}",
        "s.x = 1",
        false,
    ),
    (
        "class {C}(namedtuple('Point', 'x y')):\n    pass\n",
        "{C}",
        "s.note = 1",
        true,
    ),
    (
        "class {C}(namedtuple('Point', ['x', 'y'])):\n    __slots__ = ()\n",
        "{C}",
        "s.y = 1",
        false,
    ),
    (
        "class {C}(namedtuple('Point', 'x, y')):\n    __slots__ = ()\n",
        "{C}",
        "s.y = 1",
        false,
    ),
    (
        "class {C}(namedtuple('Point', 'x y', defaults=(0,))):\n    __slots__ = ()\n",
        "{C}",
        "s.x = 1",
        false,
    ),
    // A field name other than those the call lists, and a call heki does not read.
    (
        "class {C}(namedtuple('Point', 'x y')):\n    __slots__ = ()\n",
        "{C}",
        "s.z = 1",
        true,
    ),
    (
        "class {C}(namedtuple('Point', 'x y', rename=True)):\n    __slots__ = ()\n",
        "{C}",
        "s.x = 1",
        true,
    ),
    (
        "FIELDS = 'x y'\n\n\nclass {C}(namedtuple('Point', FIELDS)):\n    __slots__ = ()\n",
        "{C}",
        "s.x = 1",
        true,
    ),
    // A class body that binds the field hides the descriptor where the instance has a
    // `__dict__` to keep it in.
    (
        "class {C}(namedtuple('Point', 'x y')):\n    __slots__ = ()\n    x = 0\n",
        "{C}",
        "s.x = 1",
        false,
    ),
    (
        "class {C}(namedtuple('Point', 'x y')):\n    x = 0\n",
        "{C}",
        "s.x = 1",
        true,
    ),
    (
        "class {D}(namedtuple('Point', 'x y')):\n    __slots__ = ()\n\n\nclass {C}({D}):\n    x = 0\n",
        "{C}",
        "s.x = 1",
        true,
    ),
    (
        "class {D}(namedtuple('Point', 'x y')):\n    __slots__ = ()\n\n\nclass {C}({D}):\n    __slots__ = ()\n",
        "{C}",
        "s.x = 1",
        false,
    ),
    (
        "class {D}:\n    x = 0\n\n\nclass {C}({D}, namedtuple('Point', 'x y')):\n    pass\n",
        "{C}",
        "s.x = 1",
        true,
    ),
    (
        "class {D}:\n    x = 0\n\n\nclass {C}(namedtuple('Point', 'x y'), {D}):\n    pass\n",
        "{C}",
        "s.x = 1",
        false,
    ),
    (
        "class {C}(namedtuple('Point', 'x y')):\n    pass\n\n\n{C}.x = 0\n",
        "{C}",
        "s.x = 1",
        true,
    ),
    (
        "class {C}(namedtuple('Point', 'x y')):\n    __slots__ = ()\n\n    def __setattr__(self, name, value):\n        object.__setattr__(self, name, value)\n",
        "{C}",
        "s.x = 1",
        true,
    ),
    // Not made by `namedtuple`.
    (
        "class {C}(make_tuple('Point', 'x y')):\n    __slots__ = ()\n",
        "{C}",
        "s.x = 1",
        true,
    ),
];

/// A store or deletion the named tuple a class derives from (`class Point(namedtuple("Point",
/// "x y"))`) refuses writes nothing, also where the class has a `__dict__`: the fields are
/// read-only descriptors. A body that binds the field to a value hides the descriptor where the
/// instance has a `__dict__` to keep it in; another name, a call heki does not read or a
/// `__setattr__` is a write.
#[test]
fn a_field_of_a_named_tuple_call_takes_no_store() {
    check_store_rows(
        "tuple_call_fields",
        "from collections import namedtuple\n\nfrom elsewhere import make_tuple\n",
        &["x", "y", "z", "note"],
        TUPLE_ROWS,
    );
}

/// Classes refusing a store of `n` in three ways, and classes deriving from them by a name the
/// module may have bound to another class before the class statement.
const REFUSING_BASES: &str = r#"from collections import namedtuple
from dataclasses import dataclass

from pydantic import BaseModel, Field


class Pair(namedtuple("PairBase", "n")):
    pass


class Model(BaseModel):
    n: int = Field(0, frozen=True)


@dataclass(frozen=True)
class Frozen:
    n: int = 0
"#;
const BASES_BOUND_AGAIN: &str = r#"import importlib
import os

from pkg.refusing import Frozen, Model, Pair
from pkg.refusing import Frozen as AnyFrozen
from pkg.refusing import Model as AnyModel
from pkg.refusing import Pair as AnyPair

if name := os.environ.get("RECORDS"):
    AnyFrozen = importlib.import_module(name).Frozen
    AnyModel = importlib.import_module(name).Model
    AnyPair = importlib.import_module(name).Pair


class OfFrozen(Frozen):
    pass


class OfModel(Model):
    pass


class OfPair(Pair):
    pass


class OfAnyFrozen(AnyFrozen):
    pass


class OfAnyModel(AnyModel):
    pass


class OfAnyPair(AnyPair):
    pass


class Below(OfAnyPair):
    pass
"#;

/// A class whose base is one candidate may take the store the candidate refuses, and so may a
/// class below it. A value typed as the refusing class itself refuses it: one of a class the
/// candidate leads to derives from it.
#[test]
fn a_base_that_is_one_candidate_refuses_no_store() {
    let mut uses = String::from("from pkg import deriving, refusing\n");
    let (mut targets, mut expected) = (Vec::new(), BTreeSet::new());
    for (class, writes) in [
        ("refusing.Frozen", false),
        ("refusing.Model", false),
        ("refusing.Pair", false),
        ("deriving.OfFrozen", false),
        ("deriving.OfModel", false),
        ("deriving.OfPair", false),
        ("deriving.OfAnyFrozen", true),
        ("deriving.OfAnyModel", true),
        ("deriving.OfAnyPair", true),
        ("deriving.Below", true),
    ] {
        let name = class.replace('.', "_");
        uses.push_str(&format!(
            "\n\ndef use_{name}(s: {class}) -> None:\n    s.n = 1\n"
        ));
        targets.push(format!("\"pkg.{class}.n\""));
        if writes {
            expected.insert((format!("use_{name}"), "MUT201".to_owned()));
        }
    }
    let p = Project::new("candidate_bases_refuse_nothing");
    p.write(
        "pyproject.toml",
        &format!(
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT201\"]\n\n\
             [[tool.heki.write-owners]]\nname = \"values\"\ntargets = [{}]\n\
             allowed-writers = [\"pkg.deriving\"]\n",
            targets.join(", ")
        ),
    )
    .write("pkg/__init__.py", "")
    .write("pkg/refusing.py", REFUSING_BASES)
    .write("pkg/deriving.py", BASES_BOUND_AGAIN)
    .write("pkg/uses.py", &uses);
    assert_eq!(reported(&p, &[], "pkg/uses.py"), expected);
}
