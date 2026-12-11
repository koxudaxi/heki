//! What `type(obj)` and `getattr(obj, "name"[, default])` give, end to end through an effect
//! boundary that reports what it cannot resolve: `type` of a value narrowed by a `match` over
//! several classes, or typed with a protocol, is one of the class objects it may be; `getattr`
//! with a constant name reads the attribute, and with a default gives either of them, or the
//! default alone where no class the value may be has the attribute.

mod common;

use common::Project;
use serde_json::Value;

const CONFIG: &str = r#"[project]
name = "t"

[tool.heki.lint]
select = ["EFF201"]

[tool.heki.effect-boundaries-defaults]
unresolved = "report"
fail = true
write-universe = ["Node.flag"]

[[tool.heki.effect-boundaries]]
name = "f"
scopes = ["pkg.m.f*"]
allow-writes = []
"#;

const MODEL: &str = r#"from typing import Any, Protocol


class Node:
    def __init__(self) -> None:
        self.flag = False
        self.extra: dict[str, int] = {}
        self.label = ""

    @property
    def touched(self) -> dict[str, int]:
        self.flag = True
        return self.extra


class Left(Node):
    pass


class Right(Node):
    pass


_SHARED = Node()


class Deep(Left):
    def __init__(self) -> None:
        super().__init__()
        _SHARED.flag = True


class NodeHost(Protocol):
    @classmethod
    def build(cls) -> Node: ...


class Host:
    @classmethod
    def build(cls) -> Node:
        return Node()


class OtherHost:
    @classmethod
    def build(cls) -> Node:
        node = Node()
        return node


class Unimplemented(Protocol):
    def nothing_has_this(self) -> None: ...


class Lazy:
    def __getattr__(self, name: str) -> Any:
        return object()


class Declared:
    label: str

    def __getattr__(self, name: str) -> Any:
        return object()


class Sized(Protocol):
    size: str


class Measured:
    @property
    def size(self) -> str:
        return ""


class Widget:
    pass


class Plug(Widget):
    def __init__(self) -> None:
        self.missing = object()
"#;

const USE: &str = r#"from pkg.model import (
    Declared,
    Deep,
    Lazy,
    Left,
    Node,
    NodeHost,
    Right,
    Sized,
    Unimplemented,
    Widget,
)


def f01_type_of_match_union(node: Node) -> Node:
    match node:
        case Left() | Right():
            return type(node)()
    return node


def f02_type_of_protocol(host: NodeHost) -> Node:
    return type(host).build()


def f03_getattr_declared(node: Node) -> object:
    return getattr(node, "extra", {}).get("x")


def f04_getattr_undeclared(node: Node) -> object:
    return getattr(node, "missing", {}).get("x")


def f05_getattr_two_arguments(node: Node) -> object:
    return getattr(node, "label").upper()


def f06_type_of_protocol_nothing_implements(x: Unimplemented) -> object:
    return type(x)()


def f07_getattr_through_hook(lazy: Lazy) -> object:
    return getattr(lazy, "missing", {}).get("x")


def f08_getattr_bound_in_a_subclass(w: Widget) -> object:
    return getattr(w, "missing", {}).get("x")


def f09_getattr_of_a_property(node: Node) -> object:
    return getattr(node, "touched", {}).get("x")



def f10_getattr_of_a_declared_attribute_a_hook_may_supply(d: Declared) -> object:
    return getattr(d, "label").upper()


def f11_getattr_of_a_protocol_field_an_implementation_binds_to_a_property(s: Sized) -> object:
    return getattr(s, "size").upper()
"#;

fn diagnostics(p: &Project) -> Vec<Value> {
    let (code, stdout, stderr) = p.check(&["--output-format", "json"]);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    serde_json::from_str(&stdout).unwrap()
}

/// `(function, message)` of every report: the boundary's function is the first name the
/// message quotes.
fn reported(diags: &[Value]) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = diags
        .iter()
        .map(|d| {
            let message = d["message"].as_str().unwrap().to_owned();
            let function = message.split('`').nth(1).unwrap_or_default().to_owned();
            (function, message)
        })
        .collect();
    out.sort();
    out
}

fn functions(diags: &[Value]) -> Vec<String> {
    reported(diags).into_iter().map(|(f, _)| f).collect()
}

#[test]
fn type_of_a_union_or_a_protocol_and_getattr_with_a_constant_name_resolve() {
    let p = Project::new("type_and_getattr_results");
    p.write("pyproject.toml", CONFIG)
        .write("pkg/__init__.py", "")
        .write("pkg/model.py", MODEL)
        .write("pkg/m.py", USE);
    let diags = diagnostics(&p);
    let all = reported(&diags);
    // `type(node)()` under `case Left() | Right():` constructs `Left`, `Right`, or `Deep` (a
    // subclass of `Left`), whose initializer writes `Node.flag` of a shared node: the write is
    // reported, not an unresolved call.
    assert!(
        all.iter().any(|(f, m)| f == "f01_type_of_match_union"
            && m.contains("writes `Node.flag`")
            && m.contains("Deep.__init__")),
        "{all:#?}"
    );
    // Resolved: the protocol's implementations, the declared attribute or the default, and the
    // attribute read by `getattr` without a default.
    for resolved in [
        "f02_type_of_protocol",
        "f03_getattr_declared",
        "f04_getattr_undeclared",
        "f05_getattr_two_arguments",
    ] {
        assert!(
            !functions(&diags).iter().any(|f| f == resolved),
            "{resolved}: {all:#?}"
        );
    }
    // Still unresolved: a protocol nothing implements, an attribute a hook or a subclass may
    // supply (also a declared one the instance may not hold), a property `getattr` reads (whose
    // getter the call does not run), and a protocol field an implementation may bind to one.
    for unresolved in [
        "f06_type_of_protocol_nothing_implements",
        "f07_getattr_through_hook",
        "f08_getattr_bound_in_a_subclass",
        "f09_getattr_of_a_property",
        "f10_getattr_of_a_declared_attribute_a_hook_may_supply",
        "f11_getattr_of_a_protocol_field_an_implementation_binds_to_a_property",
    ] {
        assert!(
            all.iter()
                .any(|(f, m)| f == unresolved && m.contains("cannot resolve")),
            "{unresolved}: {all:#?}"
        );
    }
}
