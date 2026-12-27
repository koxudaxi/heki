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

/// The classes of the objects the rules below read, and the contracts naming one.
const ITEM_CLASSES: &str = r#"import copy
import threading
from dataclasses import dataclass, field
from functools import cached_property


class Job:
    limit = 3

    def __init__(self):
        self.n = 0

    @cached_property
    def total(self):
        return self.n + 1

    def go(self):
        self.n += 1


@dataclass(frozen=True)
class Config:
    tags: list[str] = field(default_factory=list)


MISSING = object()


@dataclass
class Field:
    default: object = MISSING


def has_default(f: Field):
    return f.default is not MISSING


def poke(job):
    job.n = 3


class Tag:
    def __eq__(self, other):
        return self is other


async def step():
    pass
"#;

/// A table of such objects, which its module hands on.
const ITEMS: &str = r#"

ITEMS = {
    "job": Job(),
    "job_class": Job,
    "config": Config(),
    "field": Field(),
    "names": ["a"],
    "lock": threading.Lock(),
    "tag": Tag(),
    "name": "a",
}


def items():
    return ITEMS
"#;

const OWNERS: &str = r#"[project]
name = "t"

[[tool.heki.write-owners]]
name = "writers"
targets = ["model.Job.n", "model.Job.limit"]
allowed-writers = ["model.Job.*"]

[[tool.heki.read-owners]]
name = "readers"
targets = ["model.Job.n"]
allowed-readers = ["model.*"]

[[tool.heki.call-owners]]
name = "callers"
targets = ["model.Job"]
allowed-callers = ["model.*"]
"#;

/// What a rule reports of an object heki knows it reports of one that is a candidate, an item of a
/// table its module hands on, as a heuristic report. A property value a `__getattribute__` may replace is open for more than its
/// class, so the rules that ask which object it is, the contracts among them, leave it out.
#[test]
fn a_rule_reports_of_a_candidate_what_it_reports_of_a_known_object() {
    let source = |hook: &str| {
        format!(
            r#"import copy
import threading

from model import Config, Field, Job, Tag, has_default, poke, step


class Shop:
    def {hook}(self, name):
        return super().__getattribute__(name)

    @property
    def job(self) -> Job:
        return self._job

    @property
    def job_class(self) -> type[Job]:
        return self._job_class

    @property
    def config(self) -> Config:
        return self._config

    @property
    def field(self) -> Field:
        return self._field

    @property
    def names(self) -> list[str]:
        return self._names

    @property
    def lock(self) -> threading.Lock:
        return self._lock

    @property
    def tag(self) -> Tag:
        return self._tag

    @property
    def name(self) -> str:
        return self._name


def mut108(shop: Shop):
    shop.config.tags.append("a")


def mut111(shop: Shop):
    return shop.job.total


def mut118(shop: Shop):
    return has_default(copy.deepcopy(shop.field))


def mut119(shop: Shop):
    shop.names.copy().append("a")


def mut201(shop: Shop):
    shop.job.n = 3


def mut201_through_a_helper(shop: Shop):
    poke(shop.job)


def mut201_of_the_class(shop: Shop):
    shop.job_class.limit = 4


def mut203(shop: Shop):
    return shop.job.n


def mut204(shop: Shop):
    return shop.job_class()


def opt111(shops: list[Shop]):
    tags = []
    for shop in shops:
        tag = shop.tag
        if tag not in tags:
            tags.append(tag)
    return tags


def opt111_of_names(shops: list[Shop]):
    names = []
    for shop in shops:
        name = shop.name
        if name not in names:
            names.append(name)
    return names


def opt112(shop: Shop, names):
    return [shop.names.index(name) for name in names]


async def eff106(shop: Shop):
    with shop.lock:
        await step()
"#
        )
    };
    let mut candidate = source("get").replace("from model import ", "from model import ITEMS, ");
    // The longer names first: `shop.job_class` before `shop.job`.
    for name in [
        "job_class",
        "job",
        "config",
        "field",
        "names",
        "name",
        "lock",
        "tag",
    ] {
        candidate = candidate.replace(&format!("shop.{name}"), &format!("ITEMS[\"{name}\"]"));
    }
    let p = Project::new("rules_of_candidates");
    p.write("pyproject.toml", OWNERS)
        .write("model.py", &format!("{ITEM_CLASSES}{ITEMS}"))
        .write("known.py", &source("get"))
        .write("candidate.py", &candidate)
        .write("hooked.py", &source("__getattribute__"));
    let select = "MUT108,MUT111,MUT118,MUT119,MUT201,MUT203,MUT204,OPT111,OPT112,EFF106";
    let (_, stdout, stderr) = p.check(&["--select", select, "--output-format", "json"]);
    let diags: Vec<Value> = serde_json::from_str(&stdout).expect(&stderr);
    let of = |path: &str| -> Vec<(&str, &str)> {
        (diags.iter().filter(|d| d["path"] == path))
            .map(|d| {
                let function = d["qualname"].as_str().unwrap();
                let rule = d["rule_code"].as_str().unwrap();
                assert!(function.starts_with(&rule.to_lowercase()), "{d:#}");
                (function, d["certainty"].as_str().unwrap())
            })
            .collect()
    };
    let known = of("known.py");
    assert_eq!(known.len(), 13, "{known:#?}");
    let all: Vec<_> = known.iter().map(|(f, _)| (*f, "heuristic")).collect();
    assert_eq!(of("candidate.py"), all);
    let hooked = [
        "mut119",
        "mut204",
        "opt111",
        "opt111_of_names",
        "opt112",
        "eff106",
    ];
    let hooked = hooked.map(|f| (f, "heuristic"));
    assert_eq!(of("hooked.py"), hooked);
    // A candidate warns of objects that do not hash, and does not say that objects do.
    let advice = |function: &str, path: &str, says: &str| {
        (diags.iter())
            .filter(|d| d["path"] == path && d["qualname"] == function)
            .any(|d| d["help"].as_str().unwrap().contains(says))
    };
    for (function, says, of_candidate) in [
        ("opt111", "no `set` can hold", true),
        ("opt111_of_names", "are `str` instances", false),
    ] {
        assert!(advice(function, "known.py", says), "{function}");
        assert_eq!(advice(function, "hooked.py", says), of_candidate);
        assert_eq!(advice(function, "candidate.py", says), of_candidate);
    }
}

/// A container inside a table, which other code gets through a saved method of the table or a
/// read-only proxy of it, and a table another module gets by a star import: what is read out of it
/// is one candidate. A saved method that gives no item and a proxy of no table leave it exact.
#[test]
fn a_container_inside_a_table_handed_on_gives_no_exact_report() {
    let groups = |member: &str| {
        format!(
            "{SLOW}class Registry:\n    def __init__(self):\n        self.groups = {{\"a\": {{\"run\": slow}}}}\n\n{member}\n\nhub = Registry()\n\n\nasync def main():\n    hub.groups[\"a\"][\"run\"]()\n"
        )
    };
    let view = "    def view(self):\n        return MappingProxyType(self.groups)\n";
    let own = view.replace(
        "return",
        "from types import MappingProxyType\n\n        return",
    );
    let keys = "    def view(self):\n        return MappingProxyType({\"a\": len(self.groups)})\n";
    let table = format!(
        "{SLOW}HANDLERS = {{\"run\": slow}}\n\n\nasync def main():\n    HANDLERS[\"run\"]()\n"
    );
    let shown = format!(
        "{SLOW}GROUPS = {{\"a\": {{\"run\": slow}}}}\n\n\ndef view():\n    return MappingProxyType(GROUPS)\n\n\nasync def main():\n    GROUPS[\"a\"][\"run\"]()\n"
    );
    let own_groups = |more: &str| {
        format!(
            "{SLOW}GROUPS = {{\"a\": {{\"run\": slow}}}}\n{more}\n\n\nasync def main():\n    GROUPS[\"a\"][\"run\"]()\n"
        )
    };
    let nested = |more: &str| {
        own_groups(more)
            .replace(
                "{\"a\": {\"run\": slow}}",
                "{\"a\": {\"b\": {\"run\": slow}}}",
            )
            .replace("[\"a\"][\"run\"]()", "[\"a\"][\"b\"][\"run\"]()")
    };
    let view_of = |item: &str| format!("\n\ndef view():\n    return MappingProxyType({item})");
    let rows = [
        (
            "get",
            groups(""),
            "get = reg.hub.groups.get\nput(get(\"a\"))",
            "heuristic",
        ),
        (
            "values",
            groups(""),
            "values = reg.hub.groups.values\nput(next(iter(values())))",
            "heuristic",
        ),
        (
            "copy",
            groups(""),
            "copy = reg.hub.groups.copy\nput(copy()[\"a\"])",
            "heuristic",
        ),
        (
            "keys",
            groups(""),
            "keys = reg.hub.groups.keys\nprint(list(keys()))",
            "exact",
        ),
        (
            "contains",
            groups(""),
            "has = reg.hub.groups.__contains__\nprint(has(\"a\"))",
            "exact",
        ),
        ("proxy", groups(view), "", "heuristic"),
        ("proxy_imported_here", groups(&own), "", "heuristic"),
        ("proxy_of_another", groups(keys), "", "exact"),
        ("proxy_of_a_global", shown, "", "heuristic"),
        (
            "proxy_of_a_flat_global",
            table.replace(
                "\n\n\nasync",
                "\n\n\ndef view():\n    return MappingProxyType(HANDLERS)\n\n\nasync",
            ),
            "",
            "exact",
        ),
        (
            "own_get",
            own_groups("get = GROUPS.get"),
            "put(reg.get(\"a\"))",
            "heuristic",
        ),
        (
            "own_keys",
            own_groups("keys = GROUPS.keys"),
            "print(list(reg.keys()))",
            "exact",
        ),
        (
            "own_proxy",
            own_groups("SHOWN = MappingProxyType(GROUPS)"),
            "print(reg.SHOWN[\"a\"])",
            "exact",
        ),
        (
            "proxy_of_an_item",
            nested(&view_of("GROUPS[\"a\"]")),
            "put(reg.view()[\"b\"])",
            "heuristic",
        ),
        (
            "bound_proxy_of_an_item",
            nested("SHOWN = MappingProxyType(GROUPS.get(\"a\"))"),
            "put(reg.SHOWN[\"b\"])",
            "heuristic",
        ),
        (
            "proxy_of_an_item_elsewhere",
            nested(""),
            "from types import MappingProxyType\n\nput(MappingProxyType(reg.GROUPS[\"a\"])[\"b\"])",
            "heuristic",
        ),
        (
            "proxy_of_a_star_item",
            nested(""),
            "from types import MappingProxyType\nfrom reg_proxy_of_a_star_item import *\n\nget = MappingProxyType(GROUPS[\"a\"]).get\nput(get(\"b\"))",
            "heuristic",
        ),
        (
            "proxy_of_an_item_star_first",
            nested(""),
            "from reg_proxy_of_an_item_star_first import *\nfrom types import MappingProxyType\n\nget = MappingProxyType(GROUPS[\"a\"]).get\nput(get(\"b\"))",
            "heuristic",
        ),
        (
            "store_in_an_item_of_an_item",
            nested("\n\ndef reset():\n    GROUPS[\"a\"][\"b\"][\"run\"] = print"),
            "reg.reset()",
            "heuristic",
        ),
        // The item holds functions alone, which the proxy protects.
        (
            "proxy_of_a_flat_item",
            own_groups(&view_of("GROUPS[\"a\"]")),
            "print(reg.view()[\"run\"])",
            "exact",
        ),
        (
            "proxy_of_a_flat_item_inside",
            nested(&view_of("GROUPS[\"a\"][\"b\"]")),
            "print(reg.view()[\"run\"])",
            "exact",
        ),
        (
            "class_body",
            own_groups("class Plugin:\n    handlers = GROUPS[\"a\"]"),
            "reg.Plugin.handlers[\"run\"] = print",
            "heuristic",
        ),
        (
            "class_body_text",
            own_groups("class Plugin:\n    label = str(GROUPS[\"a\"])"),
            "print(reg.Plugin.label)",
            "exact",
        ),
        (
            "star",
            table.clone(),
            "from reg_star import *\n\npending = [print]\nHANDLERS[\"run\"] = pending.pop()",
            "heuristic",
        ),
        (
            "star_read",
            table,
            "from reg_star_read import *\n\npending = [print]\npending.pop()\nprint(HANDLERS[\"run\"])",
            "exact",
        ),
    ];
    let modules: Vec<_> = (rows.iter())
        .map(|(name, source, other, _)| (*name, source.clone(), *other))
        .collect();
    let found = certainties_of_tables("inside_tables", &modules);
    for ((name, .., certainty), found) in rows.iter().zip(found) {
        assert_eq!(found, [*certainty], "{name}");
    }
}

/// The certainties of the `EFF101` reports of each module of `modules` (a name, its source, and
/// the source of a module importing it as `reg`), checked as one project.
fn certainties_of_tables(project: &str, modules: &[(&str, String, &str)]) -> Vec<Vec<String>> {
    let p = Project::new(project);
    p.write("pyproject.toml", "[project]\nname = \"t\"\n");
    for (name, source, other) in modules {
        p.write(&format!("reg_{name}.py"), source).write(
            &format!("app_{name}.py"),
            &format!("import reg_{name} as reg\n\n\ndef put(table):\n    table[\"run\"] = print\n\n\n{other}\n"),
        );
    }
    let (code, stdout, stderr) = p.check(&["--select", "EFF101", "--output-format", "json"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let of = |name: &str| {
        let path = format!("reg_{name}.py");
        (diags.iter().filter(|d| d["path"] == path.as_str()))
            .map(|d| d["certainty"].as_str().unwrap().to_owned())
            .collect()
    };
    modules.iter().map(|(name, ..)| of(name)).collect()
}

const SLOW: &str = "import sys\nimport time\nfrom types import MappingProxyType\n\n\ndef slow():\n    time.sleep(0.3)\n\n\n";

/// A table its own module or another one hands to code heki does not follow, which may put
/// another function into it: what is read out of it is one candidate, so the report stays and is
/// heuristic. A use that only reads the table, and a change heki reads itself, leave it exact.
#[test]
fn a_table_handed_on_gives_no_exact_report() {
    let table = "HANDLERS = {\"run\": slow}\n";
    let main = "\n\nasync def main():\n    HANDLERS[\"run\"]()\n";
    let own = |more: &str| format!("{SLOW}{table}{more}{main}");
    let bound = |binding: &str| format!("{SLOW}{binding}{main}");
    // More functions than one joined item type keeps as candidates.
    let others: String = (0..12)
        .map(|i| format!("def f{i}():\n    pass\n\n\n"))
        .collect();
    let entries: String = (0..12).map(|i| format!("\"k{i}\": f{i}, ")).collect();
    let merges: String = (0..40)
        .map(|i| format!("HANDLERS = HANDLERS if len(sys.argv) > {i} else {{\"run\": slow}}\n"))
        .collect();
    let handed_on = [
        (
            "class_attr",
            own("\n\nclass R:\n    handlers = HANDLERS\n"),
            "",
        ),
        (
            "inst_attr",
            own("\n\nclass R:\n    def __init__(self):\n        self.handlers = HANDLERS\n"),
            "",
        ),
        (
            "ctor_arg",
            own(
                "\n\nclass R:\n    def __init__(self, handlers):\n        self.handlers = handlers\n\n\nregistry = R(HANDLERS)\n",
            ),
            "",
        ),
        (
            "returned",
            own("\n\ndef handlers():\n    return HANDLERS\n"),
            "",
        ),
        (
            "own_passed",
            own(
                "\n\ndef put(table):\n    table[\"run\"] = print\n\n\ndef fill():\n    put(HANDLERS)\n",
            ),
            "",
        ),
        ("in_list", own("\nALL = [HANDLERS]\n"), ""),
        ("in_dict", own("\nALL = {\"a\": HANDLERS}\n"), ""),
        (
            "func_global",
            own(
                "\n_shared = None\n\n\ndef expose():\n    global _shared\n    _shared = HANDLERS\n",
            ),
            "",
        ),
        (
            "default_arg",
            own("\n\ndef register(f, table=HANDLERS):\n    table[\"run\"] = f\n"),
            "",
        ),
        ("bound_method", own("\nupdate = HANDLERS.update\n"), ""),
        (
            "yielded",
            own("\n\ndef handlers():\n    yield HANDLERS\n"),
            "",
        ),
        (
            "self_import",
            format!(
                "import reg_self_import as me\n{SLOW}{table}\n\ndef handlers():\n    return me.HANDLERS\n{main}"
            ),
            "",
        ),
        (
            "copied",
            bound(
                "_BASE = {\"run\": slow}\nHANDLERS = _BASE.copy()\n\n\ndef handlers():\n    return HANDLERS\n",
            ),
            "",
        ),
        (
            "shown",
            bound(
                "_d = {\"run\": slow}\nHANDLERS = MappingProxyType(_d)\n\n\ndef handlers():\n    return _d\n",
            ),
            "",
        ),
        (
            "choice",
            bound("HANDLERS = {\"run\": slow}\nOTHER = HANDLERS if sys.argv else {}\n"),
            "reg.OTHER[\"run\"] = print",
        ),
        (
            "two_names",
            bound("_BASE = {\"run\": slow}\nHANDLERS = OTHER = _BASE.copy()\n"),
            "reg.OTHER[\"run\"] = print",
        ),
        (
            "bound_there",
            bound(
                "HANDLERS = OTHER = {\"run\": slow}\n\n\ndef reset():\n    global HANDLERS, OTHER\n    HANDLERS = OTHER = {\"run\": slow}\n",
            ),
            "",
        ),
        (
            "bound_returned",
            bound(
                "HANDLERS = {\"run\": slow}\n\n\ndef reset():\n    global HANDLERS\n    table = {\"run\": slow}\n    HANDLERS = table\n    return table\n",
            ),
            "",
        ),
        ("passed", own(""), "put(reg.HANDLERS)"),
        (
            "from_passed",
            own(""),
            "from reg_from_passed import HANDLERS\n\nput(HANDLERS)",
        ),
        (
            "star_passed",
            own(""),
            "from reg_star_passed import *\n\nput(HANDLERS)",
        ),
        (
            "star_changed",
            own(""),
            "from reg_star_changed import *\n\nHANDLERS[\"run\"] = print",
        ),
        (
            "star_in_place",
            own(""),
            "from reg_star_in_place import *\n\nHANDLERS |= {\"run\": print}",
        ),
        (
            "star_maybe",
            own("\n__all__ = [name for name in dir() if name.isupper()]\n"),
            "from reg_star_maybe import *\n\nput(HANDLERS)",
        ),
        // More objects than heki lists for one name.
        (
            "many",
            bound(&format!("HANDLERS = {{\"run\": slow}}\n{merges}")),
            "",
        ),
        ("held", own(""), "class R:\n    handlers = reg.HANDLERS"),
        (
            "other_entry",
            bound("HANDLERS = {\"run\": print, \"live\": slow}\n"),
            "put(reg.HANDLERS)",
        ),
        (
            "twelve",
            format!(
                "{SLOW}{others}HANDLERS = {{\"run\": slow, {entries}}}\n\n\ndef handlers():\n    return HANDLERS\n{main}"
            ),
            "",
        ),
    ];
    let read = [
        (
            "read",
            own(
                "\n\ndef names():\n    return sorted(HANDLERS), len(HANDLERS), \"run\" in HANDLERS, {**HANDLERS}\n",
            ),
            "print(*reg.HANDLERS, len(reg.HANDLERS), [k for k in reg.HANDLERS])",
        ),
        (
            "star_len",
            own(""),
            "from reg_star_len import *\n\nprint(len(HANDLERS), sorted(HANDLERS), list(HANDLERS))",
        ),
        (
            "item",
            own("\n\ndef find(name):\n    return HANDLERS.get(name) or HANDLERS[name]\n"),
            "put({\"a\": reg.HANDLERS[\"run\"]})",
        ),
        (
            "stored",
            own("\n\ndef register():\n    HANDLERS[\"b\"] = slow\n    HANDLERS.update(c=slow)\n"),
            "",
        ),
        ("same_added", own(""), "reg.HANDLERS[\"b\"] = reg.slow"),
        (
            "same_added_by_two_names",
            bound("HANDLERS = OTHER = {\"run\": slow}\n"),
            "reg.HANDLERS[\"b\"] = reg.slow\nreg.OTHER[\"c\"] = reg.slow",
        ),
        (
            "generator",
            own(
                "\n\ndef known(rows):\n    return all(HANDLERS.get(name) is not None for name, _ in rows)\n",
            ),
            "",
        ),
        (
            "in_place",
            bound("HANDLERS = {\"run\": slow}\nHANDLERS |= {\"b\": slow}\n"),
            "",
        ),
        (
            "rebound_there",
            own("\n\ndef reset():\n    global HANDLERS\n    HANDLERS = {\"run\": slow}\n"),
            "",
        ),
        (
            "either",
            bound("HANDLERS = {\"run\": slow} if sys.argv else {\"run\": slow, \"b\": slow}\n"),
            "",
        ),
        (
            "proxy",
            bound(
                "HANDLERS = MappingProxyType({\"run\": slow})\n\n\ndef handlers():\n    return HANDLERS\n",
            ),
            "put(reg.HANDLERS)",
        ),
    ];
    let found = certainties_of_tables("tables_handed_on", &handed_on);
    for ((name, ..), found) in handed_on.iter().zip(found) {
        assert_eq!(found, ["heuristic"], "{name}");
    }
    let found = certainties_of_tables("tables_read", &read);
    for ((name, ..), found) in read.iter().zip(found) {
        assert_eq!(found, ["exact"], "{name}");
    }
}

/// Every way to read an item of a table that is handed on gives one candidate, and so does an
/// instance read out of it and kept in an attribute or a global; a tuple holds what it held.
#[test]
fn items_of_a_table_handed_on_are_candidates_however_they_are_read() {
    let dict = "{\"run\": slow}";
    let readers = [
        ("get", dict, "HANDLERS.get(\"run\")()"),
        ("any_key", dict, "HANDLERS[sys.argv[0]]()"),
        (
            "values",
            dict,
            "for handler in HANDLERS.values():\n        handler()",
        ),
        (
            "items",
            dict,
            "for _, handler in HANDLERS.items():\n        handler()",
        ),
        ("list", "[slow]", "HANDLERS[0]()"),
        (
            "loop",
            "[slow]",
            "for handler in HANDLERS:\n        handler()",
        ),
        (
            "set",
            "{slow}",
            "for handler in HANDLERS:\n        handler()",
        ),
        (
            "comprehension",
            "[slow]",
            "[handler() for handler in HANDLERS]",
        ),
        ("class", "{\"run\": Job}", "HANDLERS[\"run\"]().go()"),
        ("instance", "{\"run\": Job()}", "HANDLERS[\"run\"].go()"),
        ("kept", "{\"run\": Job()}", "Keeper().job.go()"),
        (
            "kept_global",
            "{\"run\": Job()}",
            "JOB.go()\n\n\ndef keep():\n    global JOB\n    JOB = HANDLERS[\"run\"]\n\n\nJOB = Job()",
        ),
    ];
    // One of several objects no one callee covers: each is asked for.
    let several = [
        (
            "function",
            "{\"run\": slow, \"b\": print}",
            "HANDLERS[sys.argv[0]]()",
        ),
        (
            "loop",
            "{\"run\": slow, \"b\": dict}",
            "for handler in HANDLERS.values():\n        handler()",
        ),
        (
            "method",
            "{\"run\": Job(), \"b\": threading.Event()}",
            "HANDLERS[sys.argv[0]].wait()",
        ),
        (
            "module",
            "{\"run\": time, \"b\": sys}",
            "HANDLERS[sys.argv[0]].sleep(1)",
        ),
    ];
    let source = |items: &str, read: &str, more: &str| {
        format!(
            "import threading\n{SLOW}class Job:\n    def go(self):\n        time.sleep(0.3)\n\n    def wait(self):\n        time.sleep(0.3)\n\n\nHANDLERS = {items}\n\n\nclass Keeper:\n    def __init__(self):\n        self.job = HANDLERS[\"run\"]\n{more}\n\nasync def main():\n    {read}\n"
        )
    };
    let returned = "\n\ndef handlers():\n    return HANDLERS\n";
    let routes = [
        ("alone", "", "", "exact"),
        ("returned", returned, "", "heuristic"),
        ("passed", "", "put(reg.HANDLERS)", "heuristic"),
    ];
    for (route, more, other, certainty) in routes {
        let modules: Vec<_> = (readers.iter())
            .map(|(name, items, read)| (*name, source(items, read, more), other))
            .collect();
        let found = certainties_of_tables(&format!("table_readers_{route}"), &modules);
        for ((name, ..), found) in readers.iter().zip(found) {
            assert_eq!(found, [certainty], "{route}: {name}");
        }
        let modules: Vec<_> = (several.iter())
            .map(|(name, items, read)| (*name, source(items, read, more), other))
            .collect();
        let found = certainties_of_tables(&format!("several_{route}"), &modules);
        for ((name, ..), found) in several.iter().zip(found) {
            let heuristic = found.iter().all(|certainty| certainty == "heuristic");
            assert!(heuristic && !found.is_empty(), "{route}: {name} {found:?}");
        }
        let tuple = [("tuple", source("(slow,)", "HANDLERS[0]()", more), other)];
        let found = certainties_of_tables(&format!("tuple_{route}"), &tuple);
        assert_eq!(found, [["exact"]], "{route}: a tuple");
    }
}

/// Every rule that reads the class of an item reports it of a table handed on as of one that is
/// not: the report may turn heuristic, it does not go away.
#[test]
fn reports_of_the_items_of_a_table_stay_when_it_is_handed_on() {
    let rows = [
        (
            "MUT108",
            "Config()",
            "def use():\n    T[\"k\"].tags.append(1)",
        ),
        ("MUT111", "Job()", "def use():\n    return T[\"k\"].total"),
        (
            "MUT118",
            "Field()",
            "def use():\n    return has_default(copy.deepcopy(T[\"k\"]))",
        ),
        (
            "MUT112",
            "[1]",
            "def use(k, xs):\n    t = T[\"k\"] if k else []\n    t += xs\n    return t",
        ),
        (
            "MUT115",
            "{1}",
            "def use(xs):\n    c = dict(T)\n    c[\"k\"] |= xs\n    return c",
        ),
        ("MUT119", "[1]", "def use():\n    T[\"k\"].copy().append(1)"),
        ("MUT119", "list", "def use():\n    T[\"k\"]().append(1)"),
        (
            "MUT119",
            "list",
            "def make():\n    return T[\"k\"]()\n\n\ndef use():\n    make().append(1)",
        ),
        ("MUT201", "Job()", "def use():\n    T[\"k\"].n = 3"),
        ("MUT201", "Job()", "def use():\n    poke(T[\"k\"])"),
        ("MUT201", "Job", "def use():\n    T[\"k\"].limit = 4"),
        ("MUT203", "Job()", "def use():\n    return T[\"k\"].n"),
        ("MUT204", "Job", "def use():\n    return T[\"k\"]()"),
        (
            "OPT112",
            "list(\"abc\")",
            "def use(xs):\n    return [T[\"k\"].index(x) for x in xs]",
        ),
        (
            "EFF106",
            "threading.Lock()",
            "async def use():\n    with T[\"k\"]:\n        await step()",
        ),
    ];
    // An object the function builds is its own, whichever class of the table it calls.
    let built = "def use():\n    job = T[\"k\"]()\n    job.n = 3\n    return job";
    for (route, more, other) in [
        ("alone", "", ""),
        ("returned", "\n\ndef table():\n    return T\n", ""),
        ("passed", "", "put(reg.T)"),
    ] {
        let p = Project::new(&format!("table_rules_{route}"));
        p.write("pyproject.toml", OWNERS)
            .write("model.py", ITEM_CLASSES);
        let tables = (rows.iter().map(|(_, item, read)| (*item, *read))).chain([("Job", built)]);
        for (i, (item, read)) in tables.enumerate() {
            let source = format!(
                "import copy\nimport threading\n\nfrom model import Config, Field, Job, has_default, poke, step\n\nT = {{\"k\": {item}}}\n\n\n{read}\n{more}"
            );
            p.write(&format!("reg_{i}.py"), &source).write(
                &format!("app_{i}.py"),
                &format!("import reg_{i} as reg\n\n\ndef put(table):\n    table[\"k\"] = print\n\n\n{other}\n"),
            );
        }
        let mut select: Vec<&str> = rows.iter().map(|(rule, ..)| *rule).collect();
        select.dedup();
        let select = select.join(",");
        let (_, stdout, stderr) = p.check(&["--select", &select, "--output-format", "json"]);
        let diags: Vec<Value> = serde_json::from_str(&stdout).expect(&stderr);
        // The module body builds the items on line 6, outside the owners too.
        let of = |i: usize| -> Vec<(&str, &str)> {
            let path = format!("reg_{i}.py");
            (diags.iter())
                .filter(|d| d["path"] == path.as_str() && d["line"].as_u64() > Some(6))
                .map(|d| {
                    (
                        d["rule_code"].as_str().unwrap(),
                        d["certainty"].as_str().unwrap(),
                    )
                })
                .collect()
        };
        for (i, (rule, item, read)) in rows.iter().enumerate() {
            let exact = ["MUT111", "MUT119"].contains(rule) && route == "alone";
            let certainty = if exact { "exact" } else { "heuristic" };
            assert_eq!(of(i), [(*rule, certainty)], "{route}: {item} {read}");
        }
        assert_eq!(
            of(rows.len()),
            [("MUT204", "heuristic")],
            "{route}: {built}"
        );
    }
}

/// An annotation types the items of a table whoever adds one, so a table handed on keeps its
/// exact report where the stores say no more than the annotation does. Where they say which
/// function a `Callable` is, or the annotation names no item type, the item is one candidate.
#[test]
fn items_an_annotation_types_stay_exact_when_the_table_is_handed_on() {
    let tables = [
        (
            "job",
            "dict[str, Job] = {\"run\": Job()}",
            "T[\"run\"].go()",
            "exact",
        ),
        ("list", "list[Job] = [Job()]", "T[0].go()", "exact"),
        (
            "class",
            "dict[str, type[Job]] = {\"run\": Job}",
            "T[\"run\"]().go()",
            "exact",
        ),
        (
            "bare",
            "dict = {\"run\": Job()}",
            "T[\"run\"].go()",
            "heuristic",
        ),
        (
            "callable",
            "dict[str, Callable[[], None]] = {\"run\": slow}",
            "T[\"run\"]()",
            "heuristic",
        ),
        // The keys of a mapping against the key type, the values against the value type.
        (
            "keys",
            "dict[Job, str] = {Job(): \"run\"}",
            "for job in T:\n        job.go()",
            "exact",
        ),
        (
            "bare_keys",
            "dict = {Job(): \"run\"}",
            "for job in T:\n        job.go()",
            "heuristic",
        ),
    ];
    for (route, more, other) in [
        ("returned", "\n\ndef table():\n    return T\n", ""),
        ("passed", "", "put(reg.T)"),
    ] {
        let modules: Vec<_> = (tables.iter())
            .map(|(name, table, read, _)| {
                let source = format!(
                    "from collections.abc import Callable\n{SLOW}class Job:\n    def go(self):\n        time.sleep(0.3)\n\n\nT: {table}\n{more}\n\nasync def main():\n    {read}\n"
                );
                (*name, source, other)
            })
            .collect();
        let found = certainties_of_tables(&format!("tables_annotated_{route}"), &modules);
        for ((name, .., certainty), found) in tables.iter().zip(found) {
            assert_eq!(found, [*certainty], "{route}: {name}");
        }
    }
}

/// A table an attribute holds, which another module changes through a receiver heki types late or
/// not at all, or hands on: what is read out of it is one candidate. A use that only reads it
/// leaves the report exact, as does a table an annotation types.
#[test]
fn a_table_an_attribute_holds_gives_no_exact_report_once_handed_on() {
    let source = |table: &str, read: &str| {
        format!(
            "{SLOW}class Job:\n    def go(self):\n        time.sleep(0.3)\n\n\nclass Hub:\n    def __init__(self):\n        self.handlers{table}\n\n    def call(self):\n        self.handlers[\"run\"]()\n\n\nhub = Hub()\n\n\nasync def main():\n    {read}\n"
        )
    };
    let (plain, item) = (" = {\"run\": slow}", "hub.handlers[\"run\"]()");
    let typed = ": dict[str, Job] = {\"run\": Job()}";
    let rows = [
        ("none", plain, item, "", "exact"),
        (
            "read",
            plain,
            item,
            "print(len(reg.hub.handlers), [k for k in reg.hub.handlers])",
            "exact",
        ),
        (
            "typed",
            typed,
            "hub.handlers[\"run\"].go()",
            "put(reg.hub.handlers)",
            "exact",
        ),
        (
            "changed",
            plain,
            item,
            "reg.hub.handlers[\"run\"] = print",
            "heuristic",
        ),
        ("passed", plain, item, "put(reg.hub.handlers)", "heuristic"),
        ("held", plain, item, "ALL = [reg.hub.handlers]", "heuristic"),
        (
            "parameter",
            plain,
            item,
            "def fill(h):\n    h.handlers[\"run\"] = print\n\n\nfill(reg.hub)",
            "heuristic",
        ),
        (
            "method",
            plain,
            "hub.call()",
            "put(reg.hub.handlers)",
            "heuristic",
        ),
        (
            "get",
            plain,
            "hub.handlers.get(\"run\")()",
            "put(reg.hub.handlers)",
            "heuristic",
        ),
    ];
    let modules: Vec<_> = (rows.iter())
        .map(|(name, table, read, other, _)| (*name, source(table, read), *other))
        .collect();
    for (row, module) in rows.iter().zip(modules) {
        let found = certainties_of_tables(&format!("attribute_tables_{}", row.0), &[module]);
        assert_eq!(found, [[row.4]], "{}", row.0);
    }
}

/// A table inside a table or a tuple, which the project changes through an item of the outer one
/// or hands on: what is read out of it is one candidate. The items of the outer one are what they
/// were, so a table of functions whose item is passed on keeps its exact report.
#[test]
fn a_table_inside_a_table_gives_no_exact_report_once_changed() {
    let (nested, call) = ("{\"a\": {\"run\": slow}}", "TABLE[\"a\"][\"run\"]()");
    let (paired, first) = ("({\"run\": slow}, 1)", "TABLE[0][\"run\"]()");
    let rows = [
        (
            "in_a_tuple",
            paired,
            "",
            first,
            "reg.TABLE[0][\"run\"] = print",
            "heuristic",
        ),
        (
            "in_a_tuple_passed",
            paired,
            "",
            first,
            "put(reg.TABLE)",
            "heuristic",
        ),
        (
            "in_a_tuple_read",
            paired,
            "",
            first,
            "print(len(reg.TABLE[0]))",
            "exact",
        ),
        (
            "tuple_passed",
            "(slow, 1)",
            "",
            "TABLE[0]()",
            "put(reg.TABLE)",
            "exact",
        ),
        ("none", nested, "", call, "", "exact"),
        (
            "read",
            nested,
            "",
            call,
            "print(len(reg.TABLE[\"a\"]), [k for t in reg.TABLE.values() for k in t])",
            "exact",
        ),
        (
            "item",
            "{\"run\": slow}",
            "",
            "TABLE[\"run\"]()",
            "put({\"x\": reg.TABLE[\"run\"]})",
            "exact",
        ),
        (
            "changed",
            nested,
            "",
            call,
            "reg.TABLE[\"a\"][\"run\"] = print",
            "heuristic",
        ),
        (
            "taken",
            nested,
            "",
            call,
            "t = reg.TABLE[\"a\"]\nt[\"run\"] = print",
            "heuristic",
        ),
        (
            "passed",
            nested,
            "",
            call,
            "put(reg.TABLE[\"a\"])",
            "heuristic",
        ),
        (
            "got",
            nested,
            "",
            call,
            "put(reg.TABLE.get(\"a\"))",
            "heuristic",
        ),
        (
            "looped",
            nested,
            "",
            call,
            "for _, t in reg.TABLE.items():\n    t.update(run=print)",
            "heuristic",
        ),
        (
            "own",
            nested,
            "\n\ndef inner():\n    return TABLE[\"a\"]\n",
            call,
            "",
            "heuristic",
        ),
    ];
    let modules: Vec<_> = (rows.iter())
        .map(|(name, table, more, read, other, _)| {
            let source =
                format!("{SLOW}TABLE = {table}\n{more}\n\nasync def main():\n    {read}\n");
            (*name, source, *other)
        })
        .collect();
    let found = certainties_of_tables("inner_tables", &modules);
    for (row, found) in rows.iter().zip(found) {
        assert_eq!(found, [row.5], "{}", row.0);
    }
}

/// The annotation of a tuple says of the container at each place what the annotation of the
/// container alone does, whoever changes it, also of a tuple in a table.
#[test]
fn the_annotation_of_a_tuple_keeps_the_items_of_its_containers() {
    let job = "\n\nclass Job:\n    def run(self):\n        slow()\n\n\n";
    let (alone, in_table) = ("TABLE[0][0]", "TABLE[\"run\"][0][0]");
    let rows = [
        ("fixed", ": tuple[list[Job], int]", "([Job()], 1)", alone),
        ("repeated", ": tuple[list[Job], ...]", "([Job()],)", alone),
        (
            "table_fixed",
            ": dict[str, tuple[list[Job], int]]",
            "{\"run\": ([Job()], 1)}",
            in_table,
        ),
        (
            "table_repeated",
            ": dict[str, tuple[list[Job], ...]]",
            "{\"run\": ([Job()],)}",
            in_table,
        ),
        ("table_alone", "", "{\"run\": ([Job()],)}", in_table),
    ];
    let changes = rows.map(|(.., read)| format!("reg.{read} = print"));
    let modules: Vec<_> = (rows.iter().zip(&changes))
        .map(|((name, annotation, value, read), change)| {
            let source = format!(
                "{SLOW}{job}TABLE{annotation} = {value}\n\n\nasync def main():\n    {read}.run()\n"
            );
            (*name, source, change.as_str())
        })
        .collect();
    let found = certainties_of_tables("annotated_tuples", &modules);
    let expected = ["exact", "exact", "exact", "exact", "heuristic"];
    assert_eq!(found, expected.map(|tier| [tier]));
}

/// A table changed through a name that holds it or another object, or by a function through a
/// second name of it: what is read out of it is one candidate, in the module body and in a
/// function that makes the table itself. The report stays, whatever the change adds.
#[test]
fn a_table_changed_through_a_join_gives_no_exact_report() {
    let fast = "def fast():\n    return None\n\n\n";
    let table = "{\"run\": slow, \"other\": slow}";
    let module = |change: &str| {
        format!(
            "{SLOW}{fast}HANDLERS = {table}\nOTHER = {{\"run\": slow}}\n{change}\n\n\nasync def main():\n    HANDLERS[\"run\"]()\n"
        )
    };
    let local = |change: &str| {
        format!("{SLOW}{fast}async def main():\n    t = {table}\n    {change}\n    t[\"run\"]()\n")
    };
    let wire = "\n\n\ndef wire():\n    h[\"run\"] = fast";
    let changed = [
        ("or", module("h = HANDLERS or {}\nh[\"run\"] = fast")),
        (
            "conditional",
            module("h = HANDLERS if OTHER else {}\nh[\"run\"] = fast"),
        ),
        (
            "branches",
            module("if OTHER:\n    h = HANDLERS\nelse:\n    h = {}\nh[\"run\"] = fast"),
        ),
        (
            "nested",
            module(
                "if OTHER:\n    if HANDLERS:\n        h = HANDLERS\n    else:\n        h = {}\nelse:\n    h = OTHER\nh.update(run=fast)",
            ),
        ),
        (
            "loop",
            module("h = {}\nfor _ in range(2):\n    h[\"run\"] = fast\n    h = HANDLERS"),
        ),
        (
            "operator",
            module("h = HANDLERS or {}\nh |= {\"x\": slow}\nh[\"run\"] = fast"),
        ),
        ("second_name", module(&format!("h = HANDLERS{wire}"))),
        (
            "joined_name",
            module(&format!("h = HANDLERS or {{}}{wire}")),
        ),
        // The report stays where the change adds an item of another kind.
        ("version", module("h = HANDLERS or {}\nh[\"version\"] = 1")),
        (
            "second_name_version",
            module("h = HANDLERS\n\n\ndef wire():\n    h[\"version\"] = 1"),
        ),
        ("local_or", local("h = t or {}\n    h[\"run\"] = fast")),
        (
            "local_version",
            local("h = t or {}\n    h[\"version\"] = 1"),
        ),
        ("local_update", local("(t or {}).update(run=fast)")),
        ("elsewhere", module("h = HANDLERS if OTHER else {}")),
        (
            "elsewhere_operator",
            module("h = HANDLERS if OTHER else {}"),
        ),
        (
            "elsewhere_handed_on",
            module("h = HANDLERS if OTHER else {}"),
        ),
        (
            "elsewhere_the_table",
            module("h = HANDLERS if OTHER else {}"),
        ),
    ];
    let kept = [
        ("read", module("h = HANDLERS or {}\nprint(h[\"run\"])")),
        ("other", module("h = OTHER or {}\nh[\"run\"] = fast")),
        (
            "copy",
            module("h = dict(HANDLERS) if OTHER else {}\nh[\"run\"] = fast"),
        ),
        (
            "rebound",
            module("h = HANDLERS or {}\nh = {}\nh[\"run\"] = fast"),
        ),
        (
            "second_name_copied",
            module(&format!("h = dict(HANDLERS){wire}")),
        ),
        ("local_read", local("h = t or {}\n    print(h[\"run\"])")),
        (
            "local_other",
            local("h = {\"run\": slow} or {}\n    h[\"run\"] = fast"),
        ),
        // Binding the other name again leaves the table as it is.
        ("elsewhere_rebound", module("h = HANDLERS if OTHER else {}")),
        ("elsewhere_second_name_rebound", module("h = HANDLERS")),
    ];
    let elsewhere = |name: &str| match name {
        "elsewhere" => "reg.h[\"run\"] = print",
        "elsewhere_operator" => "reg.h |= {\"run\": print}",
        "elsewhere_handed_on" => "put(reg.h)",
        "elsewhere_the_table" => "reg.HANDLERS = {\"run\": print}",
        "elsewhere_rebound" | "elsewhere_second_name_rebound" => "reg.h = {}",
        _ => "",
    };
    let modules: Vec<_> = (changed.iter().chain(&kept))
        .map(|(name, source)| (*name, source.clone(), elsewhere(name)))
        .collect();
    let found = certainties_of_tables("joined_tables", &modules);
    for (i, ((name, ..), found)) in modules.iter().zip(found).enumerate() {
        let certainty = if i < changed.len() {
            "heuristic"
        } else {
            "exact"
        };
        assert_eq!(found, [certainty], "{name}");
    }
}

/// A table an attribute holds that any module hands out, the class's own module too: returned by
/// a method, a property or a function, kept in another object, or passed on from a holder the
/// code gets through a parameter, an attribute, a call or a loop. What is read out of it is one
/// candidate. A copy, an item, a use that only reads it and the table of another class leave it
/// exact.
#[test]
fn a_table_an_attribute_holds_gives_no_exact_report_once_its_module_hands_it_out() {
    let property = "    @property\n    def table(self):\n        return self.handlers\n";
    let method = "    def table(self):\n        return self.handlers\n";
    let pass = |holder: &str| format!("def wire{holder}:\n    put(h.handlers)");
    let other = "class Other:\n    def __init__(self):\n        self.handlers = {\"run\": slow}\n\n    def table(self):\n        return self.handlers\n";
    let heuristic = [
        ("method", method, "", String::new()),
        (
            "changed_too",
            "    def table(self):\n        h = self.handlers\n        h[\"other\"] = slow\n        return h\n",
            "",
            String::new(),
        ),
        (
            "added_to_and_returned",
            "    def table(self):\n        self.handlers |= {\"more\": slow}\n        return self.handlers\n",
            "",
            String::new(),
        ),
        (
            "shared_by_a_choice",
            "    def share(self, other: \"Hub\"):\n        self.handlers = self.handlers or other.handlers\n",
            "",
            String::new(),
        ),
        ("property", property, "", String::new()),
        ("local", "    def table(self):\n        h = self.handlers\n        return h or {}\n", "", String::new()),
        ("closure", "    def table(self):\n        return lambda: self.handlers\n", "", String::new()),
        ("updater", "    def table(self):\n        return self.handlers.update\n", "", String::new()),
        ("saved_clear", "    def reset(self):\n        clear = self.handlers.clear\n        clear()\n", "", String::new()),
        ("proxy_and_table", "    def table(self):\n        return MappingProxyType(self.handlers), self.handlers\n", "", String::new()),
        ("attribute_of_no_type", "", "class Plugins:\n    def __init__(self):\n        self.handlers = {}\n\n\nclass App:\n    def __init__(self, plugins):\n        self.plugins = plugins\n\n    def export(self):\n        return self.plugins.handlers\n", String::new()),
        ("attribute_of_no_type_changed", "", "class Plugins:\n    def __init__(self):\n        self.handlers = {}\n\n\nclass App:\n    def __init__(self, plugins):\n        self.plugins = plugins\n\n    def export(self):\n        self.plugins.handlers[\"run\"] = print\n", String::new()),
        ("passed_on", "    def wire(self, put):\n        put(self.handlers)\n", "", String::new()),
        ("second_attribute", "    def wire(self):\n        self.table = self.handlers\n", "", String::new()),
        ("function", "", "def table():\n    return hub.handlers\n", String::new()),
        ("list", "", "ALL = [hub.handlers]\n", String::new()),
        ("name", "", "TABLE = hub.handlers\n", String::new()),
        ("view", "", "class View:\n    def __init__(self, table):\n        self.table = table\n\n\nview = View(hub.handlers)\n", String::new()),
        ("parameter", "", "", pass("(h: reg.Hub)")),
        ("optional", "", "", "def wire(h: reg.Hub | None):\n    if h is not None:\n        put(h.handlers)".to_owned()),
        ("untyped", "", "", pass("(h)")),
        ("attribute", "", "", "class App:\n    def __init__(self, hub: reg.Hub):\n        self.hub = hub\n\n    def wire(self):\n        put(self.hub.handlers)".to_owned()),
        ("call", "", "", "def get() -> reg.Hub:\n    return reg.hub\n\n\nput(get().handlers)".to_owned()),
        ("loop", "", "", "for h in [reg.hub]:\n    put(h.handlers)".to_owned()),
        ("narrowed", "", "", "def wire(h):\n    if isinstance(h, reg.Hub):\n        put(h.handlers)".to_owned()),
        ("subclass", "", "", "class Sub(reg.Hub):\n    def table(self):\n        return self.handlers".to_owned()),
    ];
    let exact = [
        ("none", "", "", String::new()),
        (
            "copy",
            "    def table(self):\n        return dict(self.handlers)\n",
            "",
            String::new(),
        ),
        (
            "unpacked",
            "    def table(self):\n        return {**self.handlers}\n",
            "",
            String::new(),
        ),
        (
            "item",
            "    def one(self, k):\n        return self.handlers[k]\n",
            "",
            String::new(),
        ),
        // The table goes back where it came from.
        (
            "added_to",
            "    def add(self):\n        self.handlers |= {\"more\": slow}\n",
            "",
            String::new(),
        ),
        (
            "kept",
            "    def keep(self):\n        t = self.handlers\n        t[\"more\"] = slow\n        self.handlers = t or {}\n",
            "",
            String::new(),
        ),
        (
            "class_name",
            "    def kind(self):\n        return self.handlers.__class__.__name__\n",
            "",
            String::new(),
        ),
        (
            "size",
            "    def size(self):\n        return len(self.handlers)\n",
            "",
            String::new(),
        ),
        ("other_class", "", other, String::new()),
        // It gives items, and here no item is a container.
        (
            "saved_get",
            "    def one(self, key):\n        get = self.handlers.get\n        return get(key)\n",
            "",
            String::new(),
        ),
        (
            "saved_keys",
            "    def names(self):\n        keys = self.handlers.keys\n        return list(keys())\n",
            "",
            String::new(),
        ),
        (
            "proxy",
            "    def table(self):\n        return MappingProxyType(self.handlers)\n",
            "",
            String::new(),
        ),
        // The stores of the module type the receiver after the first look at the function.
        (
            "attribute_typed_by_a_store",
            "",
            "class Plugins:\n    def __init__(self):\n        self.handlers = {}\n\n\nclass App:\n    def __init__(self):\n        self.plugins = Plugins()\n\n    def export(self):\n        return self.plugins.handlers\n",
            String::new(),
        ),
        (
            "attribute_typed_by_a_store_changed",
            "",
            "class Plugins:\n    def __init__(self):\n        self.handlers = {}\n\n\nclass App:\n    def __init__(self):\n        self.plugins = Plugins()\n\n    def export(self):\n        self.plugins.handlers[\"run\"] = print\n",
            String::new(),
        ),
        (
            "attributes_typed_by_stores",
            "",
            "class Plugins:\n    def __init__(self):\n        self.handlers = {}\n\n\nclass Box:\n    def __init__(self):\n        self.plugins = Plugins()\n\n\nclass App:\n    def __init__(self):\n        self.box = Box()\n\n    def export(self):\n        return self.box.plugins.handlers\n",
            String::new(),
        ),
        (
            "typed_copy",
            "",
            "",
            "def wire(h: reg.Hub):\n    t = dict(h.handlers)\n    t[\"run\"] = print".to_owned(),
        ),
    ];
    let rows = (heuristic.iter().map(|row| (row, "heuristic")))
        .chain(exact.iter().map(|row| (row, "exact")));
    for ((name, member, after, app), certainty) in rows {
        let source = format!(
            "{SLOW}class Hub:\n    def __init__(self):\n        self.handlers = {{\"run\": slow, \"other\": slow}}\n\n{member}\n\nhub = Hub()\n\n\n{after}\n\nasync def main():\n    hub.handlers[\"run\"]()\n"
        );
        let found = certainties_of_tables(
            &format!("handed_out_{name}"),
            &[(*name, source, app.as_str())],
        );
        assert_eq!(found, [[certainty]], "{name}");
    }
}
