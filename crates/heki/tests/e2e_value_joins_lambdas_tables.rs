//! Calls through values heki joins or types from their context, end to end through an effect
//! boundary that reports what it cannot resolve: a local bound to a callable chosen by an
//! if-expression, `or`, or a walrus is each of its values; the parameter of an unannotated
//! lambda has the class the callee passes (`sorted`, `map`, `filter`, `min`, `max` over a typed
//! iterable, a parameter annotated `Callable`) or its default's class; a constant table built
//! by a dict spread or `MappingProxyType` (also as `types.MappingProxyType`) keeps the rows of
//! what it spreads or wraps.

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
forbid-writes = ["Node.flag"]

[[tool.heki.effect-boundaries]]
name = "f"
scopes = ["pkg.m.f*", "pkg.m:f*.<locals>.<lambda>"]
allow-writes = []
"#;

const MODEL: &str = r#"class Node:
    def __init__(self) -> None:
        self.flag = False

    def mark(self, other: "Node | None" = None) -> None:
        return None

    def poke(self) -> bool:
        return self.flag


class Marker:
    def poke(self) -> bool:
        Node().flag = True
        return True


def keep(node: Node) -> None:
    return None


def keep_too(node: Node) -> None:
    return None


def mutate(node: Node) -> None:
    node.flag = True
"#;

const USE: &str = r#"import types
from collections.abc import Callable
from types import MappingProxyType
from typing import Any, Final, Mapping

from pkg.model import Marker, Node, keep, keep_too, mutate


def f01_conditional_function_and_method(node: Node, deep: bool) -> None:
    step = keep if deep else Node().mark
    step(node)


def f02_conditional_unbound_builtin_methods(a: frozenset[int], b: frozenset[int], first: bool) -> object:
    combine = frozenset.union if first else frozenset.intersection
    return combine(a, b)


def f03_conditional_builtin_classes(items: list[int], as_frozen: bool) -> object:
    make = frozenset if as_frozen else set
    return make(items)


def f04_or_of_functions(node: Node) -> None:
    dump = keep or keep_too
    dump(node)


def f05_walrus_of_a_conditional(node: Node, deep: bool) -> None:
    if (step := keep if deep else Node().mark) is not None:
        step(node)


def f06_walrus_of_or(node: Node) -> None:
    if (dump := keep or keep_too):
        dump(node)


def f07_conditional_with_an_unknown_branch(node: Node, deep: bool, other) -> None:
    step = keep if deep else other
    step(node)  # unknown


def f08_conditional_with_a_writer(node: Node, deep: bool) -> None:
    step = keep if deep else mutate
    step(node)  # write


def f09_or_with_an_unknown_operand(node: Node, other) -> None:
    dump = other or keep
    dump(node)  # unknown


def f10_conditional_in_a_loop(nodes: list[Node], deep: bool) -> None:
    step = keep
    for node in nodes:
        step = keep_too if deep else step
        step(node)


def f11_conditional_value_of_a_conditional(node: Node, a: bool, b: bool) -> None:
    step = keep if a else (keep_too if b else Node().mark)
    step(node)


def f20_lambda_over_a_typed_list(nodes: list[Node]) -> list[Node]:
    return sorted(nodes, key=lambda n: n.poke())


def f21_lambda_in_map(nodes: list[Node]) -> list[bool]:
    return list(map(lambda n: n.poke(), nodes))


def f22_lambda_in_filter(nodes: list[Node]) -> list[Node]:
    return list(filter(lambda n: n.poke(), nodes))


def f23_lambda_in_min(nodes: list[Node]) -> Node:
    return min(nodes, key=lambda n: n.poke())


def f24_lambda_in_max(nodes: list[Node]) -> Node:
    return max(nodes, key=lambda n: n.poke())


def f25_lambda_over_a_stdlib_class(paths: list[Any]) -> list[Any]:
    return sorted(paths, key=lambda path: path.poke())  # unknown


def f26_lambda_over_an_untyped_iterable(nodes) -> list[Any]:
    return sorted(nodes, key=lambda n: n.poke())  # unknown


def f27_lambda_with_a_default_function(nodes: list[Node]) -> list[bool]:
    return [(lambda n, run=keep: run(n))(node) for node in nodes]


def apply_to_each(nodes: list[Node], fn: Callable[[Node], bool]) -> list[bool]:
    return [fn(node) for node in nodes]


def f28_lambda_passed_to_an_annotated_parameter(nodes: list[Node]) -> list[bool]:
    return apply_to_each(nodes, lambda n: n.poke())


def apply_untyped(nodes: list[Node], fn) -> list[Any]:
    return [fn(node) for node in nodes]


def f29_lambda_passed_to_an_unannotated_parameter(nodes: list[Node]) -> list[Any]:
    return apply_untyped(nodes, lambda n: n.poke())  # unknown


def f30_lambda_default_object(nodes: list[Node]) -> None:
    probe = lambda n, helper=Node(): helper.poke()
    probe(nodes[0])


def f31_lambda_default_without_the_argument(node: Node) -> None:
    probe = lambda helper=Node(): helper.poke()
    probe()


def f32_lambda_default_given_another_value(node: Node) -> None:
    probe = lambda helper=Node(): helper.poke()
    probe(Marker())  # unknown


def f33_lambda_default_given_another_value_by_keyword(node: Node) -> None:
    probe = lambda helper=Node(): helper.poke()
    probe(helper=Marker())  # unknown


def f34_lambda_default_of_a_returned_lambda(node: Node) -> Callable[..., bool]:
    return lambda helper=Node(): helper.poke()  # unknown


def f35_lambda_default_given_a_function(node: Node) -> None:
    probe = lambda n, run=keep: run(n)  # unknown
    probe(node, mutate)  # write


def f36_lambda_default_in_a_key(nodes: list[Node]) -> list[Node]:
    return sorted(nodes, key=lambda n, helper=Node(): helper.poke())


def f37_lambda_default_passed_on(nodes: list[Node], other: Callable[..., Any]) -> None:
    other(lambda helper=Node(): helper.poke())  # unknown


def f38_lambda_default_in_a_sort_key(nodes: list[Node]) -> None:
    nodes.sort(key=lambda n, helper=Node(): helper.poke())


def f39_lambda_default_given_a_dict_of_keywords(kwargs: dict[str, Any]) -> None:
    probe = lambda helper=Node(): helper.poke()
    probe(**kwargs)  # unknown


def f48_lambda_passed_by_keyword(nodes: list[Node]) -> list[bool]:
    return apply_to_each(nodes, fn=lambda n: n.poke())


def f49_project_and_library_functions_joined(node: Node, deep: bool) -> None:
    step = keep if deep else len
    step(node)


def f50_proxy_of_unpacked_arguments(arguments: list[Any], kind: str, node: Node) -> None:
    MappingProxyType(*arguments)[kind](node)  # unknown


def f51_lambda_collecting_items_of_two_iterables(nodes: list[Node]) -> list[Any]:
    return list(map(lambda *values: values, nodes, nodes))


def f52_lambda_reused_over_different_classes(nodes: list[Node], markers: list[Marker]) -> None:
    key = lambda item: item.poke()  # unknown
    sorted(nodes, key=key)
    sorted(markers, key=key)


def f53_project_method_and_library_function_joined(node: Node, deep: bool) -> bool:
    step = node.poke if deep else len
    return step()  # unknown


_BASE: Final = {"int": int, "str": str}
_SPREAD: Final[Mapping[str, Callable[[Any], object]]] = {**_BASE, "bytes": bytes}
_PROXY: Final[Mapping[str, Callable[[Any], object]]] = MappingProxyType(
    {"int": int.__int__, "str": str.__str__}
)
_HANDLERS: Final = {"keep": keep, "other": keep_too}
_MORE_HANDLERS: Final = {**_HANDLERS, "mutate": mutate}
_FROZEN_HANDLERS: Final = MappingProxyType(_HANDLERS)
_MODULE_PROXY: Final = types.MappingProxyType(_HANDLERS)
_NESTED_SPREAD: Final = {**_MORE_HANDLERS, "other": keep}


def unknown_table() -> dict[str, Any]:
    return {}


_OPAQUE: Final = {**unknown_table(), "int": int}


def f40_spread_table(kind: str, value: object) -> object:
    return _SPREAD[kind](value)


def f41_proxy_table(kind: str, value: object) -> object:
    return _PROXY[kind](value)


def f42_spread_of_project_functions(kind: str, node: Node) -> None:
    _MORE_HANDLERS[kind](node)  # write


def f43_proxy_of_a_named_table(kind: str, node: Node) -> None:
    _FROZEN_HANDLERS[kind](node)


def f44_spread_of_a_spread(kind: str, node: Node) -> None:
    _NESTED_SPREAD[kind](node)  # write


def f45_spread_of_an_unknown_call(kind: str, value: object) -> object:
    return _OPAQUE[kind](value)  # unknown


def f46_constant_key_of_a_spread(node: Node) -> None:
    _MORE_HANDLERS["keep"](node)


def f47_proxy_of_a_parameter(table: dict[str, Any], kind: str, node: Node) -> None:
    MappingProxyType(table)[kind](node)  # unknown


def f54_proxy_made_through_the_types_module(kind: str, node: Node) -> None:
    _MODULE_PROXY[kind](node)
"#;

fn diagnostics(p: &Project) -> Vec<Value> {
    let (code, stdout, stderr) = p.check(&["--output-format", "json"]);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    serde_json::from_str(&stdout).unwrap()
}

/// `(function, kind)` of every report, where `kind` is `unknown` for a call heki cannot
/// resolve and `write` for a write of `Node.flag`; the function is the first name the message
/// quotes, without `.<locals>.<lambda>`.
fn reported(diags: &[Value]) -> Vec<(String, &'static str)> {
    let mut out: Vec<(String, &'static str)> = diags
        .iter()
        .map(|d| {
            let message = d["message"].as_str().unwrap();
            let function = message.split('`').nth(1).unwrap_or_default();
            let function = function.split(".<locals>").next().unwrap().to_owned();
            let kind = if message.contains("cannot resolve") {
                "unknown"
            } else {
                assert!(message.contains("writes `Node.flag`"), "{message}");
                "write"
            };
            (function, kind)
        })
        .collect();
    out.sort();
    out.dedup();
    out
}

/// The `(function, kind)` every function of `USE` whose line ends in `# unknown` or `# write`
/// must be reported with, and none else.
fn expected() -> Vec<(String, &'static str)> {
    let mut out = Vec::new();
    let mut current = String::new();
    for line in USE.lines() {
        if let Some(rest) = line.strip_prefix("def f") {
            current = format!("f{}", rest.split('(').next().unwrap());
        }
        for kind in ["unknown", "write"] {
            if line.ends_with(&format!("# {kind}")) {
                out.push((current.clone(), kind));
            }
        }
    }
    out.sort();
    out.dedup();
    out
}

#[test]
fn joined_values_typed_lambdas_and_spread_tables_resolve() {
    let p = Project::new("value_joins_lambdas_tables");
    p.write("pyproject.toml", CONFIG)
        .write("pkg/__init__.py", "")
        .write("pkg/model.py", MODEL)
        .write("pkg/m.py", USE);
    let diags = diagnostics(&p);
    assert_eq!(reported(&diags), expected(), "{diags:#?}");
}

/// A call of a callable joined from two (`client.request if client is not None else
/// httpx.request`) runs one of them: a loop over the call is not an exact report of the effect
/// of either, and a call heki cannot bind to the one that runs stays a heuristic report.
#[test]
fn a_joined_callable_gives_no_exact_report_of_either_alternative() {
    let p = Project::new("joined_callable_not_exact");
    p.write("pyproject.toml", "[project]\nname = \"t\"\n")
        .write(
            "app.py",
            r#"import httpx


def send(client: httpx.Client | None, url: str):
    sender = client.request if client is not None else httpx.request
    return sender("GET", url)


def with_none(urls: list[str]):
    for url in urls:
        send(None, url)


def with_client(client: httpx.Client, urls: list[str]):
    for url in urls:
        send(client, url)


def with_either(client: httpx.Client | None, urls: list[str]):
    for url in urls:
        send(client, url)
"#,
        );
    let (code, stdout, stderr) = p.check(&["--select", "EFF102", "--output-format", "json"]);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    assert!(
        diags.iter().all(|d| d["certainty"] == "heuristic"),
        "{diags:#?}"
    );
    let mut loops: Vec<&str> = diags
        .iter()
        .map(|d| d["qualname"].as_str().unwrap())
        .collect();
    loops.sort_unstable();
    assert_eq!(
        loops,
        ["with_client", "with_either", "with_none"],
        "{diags:#?}"
    );
}

/// Another module changes a table in place through a second name of it (`reg._d["run"] = fast`
/// after `HANDLERS = _d = {...}`), so a read of `HANDLERS` is no exact report of `slow`; a
/// table another name only copies (`dict(_d)`) is another object, and stays exact.
#[test]
fn a_table_changed_through_another_name_gives_no_exact_report() {
    let head = "import time\nfrom types import MappingProxyType\n\n\ndef slow():\n    time.sleep(0.3)\n\n\n";
    let reads = "\n\nasync def main():\n    HANDLERS[\"run\"]()\n\n\nasync def looped():\n    for handler in HANDLERS.values():\n        handler()\n";
    let list_reads = reads.replace("[\"run\"]", "[0]").replace(".values()", "");
    let cases = [
        (
            "chain",
            "HANDLERS = _d = {\"run\": slow}",
            "reg._d[\"run\"] = fast",
            "heuristic",
        ),
        (
            "copy",
            "_d = {\"run\": slow}\nHANDLERS = _d",
            "reg._d[\"run\"] = fast",
            "heuristic",
        ),
        (
            "proxy",
            "_d = {\"run\": slow}\nHANDLERS = MappingProxyType(_d)",
            "reg._d[\"run\"] = fast",
            "heuristic",
        ),
        (
            "list",
            "HANDLERS = _d = [slow]",
            "reg._d[0] = fast",
            "heuristic",
        ),
        (
            "listcopy",
            "_d = [slow]\nHANDLERS = list(_d)",
            "reg._d[0] = fast",
            "exact",
        ),
        (
            "both",
            "HANDLERS = _d = {\"run\": slow}",
            "reg._d[\"run\"] = fast\nreg.HANDLERS[\"x\"] = fast",
            "heuristic",
        ),
        (
            "update",
            "HANDLERS = _d = {\"run\": slow}",
            "reg._d.update(run=fast)",
            "heuristic",
        ),
        (
            "newdict",
            "_d = {\"run\": slow}\nHANDLERS = dict(_d)",
            "reg._d[\"run\"] = fast",
            "exact",
        ),
        (
            "rebound",
            "HANDLERS = _d = {\"run\": slow}",
            "reg._d = {}",
            "exact",
        ),
    ];
    for (name, binding, store, certainty) in cases {
        let p = Project::new(&format!("table_through_name_{name}"));
        p.write("pyproject.toml", "[project]\nname = \"t\"\n")
            .write(
                "reg/__init__.py",
                &match name {
                    "list" | "listcopy" => format!("{head}{binding}{list_reads}"),
                    _ => format!("{head}{binding}{reads}"),
                },
            )
            .write(
                "app.py",
                &format!("import reg\n\n\ndef fast():\n    pass\n\n\n{store}\n"),
            );
        let (code, stdout, stderr) = p.check(&["--select", "EFF101", "--output-format", "json"]);
        assert!(code == 0 || code == 1, "{name}: {stdout}{stderr}");
        let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
        let exact = diags.iter().filter(|d| d["certainty"] == "exact").count();
        assert_eq!(exact > 0, certainty == "exact", "{name}: {diags:#?}");
    }
}
