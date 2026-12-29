//! Python semantics the IR models, end to end through the real binary: each shape is checked by
//! the rule that reads the fact (a report where CPython runs the effect, none where it does not)
//! and, where the rules cannot show it, by the IR itself (`heki dump-ir`). The Soundness lane's
//! counterexamples of the same shapes are in `e2e_soundness.rs`
//! (`tests/difftest/ir_counterexamples.py`).

mod common;

use common::Project;
use serde_json::Value;

/// `heki check --output-format json <args>` of the project.
fn diagnostics(p: &Project, args: &[&str]) -> Vec<Value> {
    let mut all = vec!["--output-format", "json"];
    all.extend_from_slice(args);
    let (code, stdout, stderr) = p.check(&all);
    assert!(code == 0 || code == 1, "exit {code}: {stderr}");
    serde_json::from_str(&stdout).unwrap_or_else(|e| panic!("{e}: {stdout}"))
}

/// The `(qualname, rule)` pairs `rules` report on the single module `source`: a code selects
/// every report of its rule, and `EFF101 [heuristic]` only the heuristic ones of `EFF101`
/// ([`common::with_tier`]).
fn reports(name: &str, source: &str, rules: &str) -> Vec<(String, String)> {
    let p = Project::new(name);
    p.write("case.py", source);
    let one_tier = rules != common::code_of(rules);
    diagnostics(&p, &["--select", common::code_of(rules)])
        .iter()
        .filter(|d| !one_tier || common::tiered_code(d) == rules)
        .map(|d| {
            (
                d["qualname"].as_str().unwrap().to_owned(),
                common::tiered_code(d).to_owned(),
            )
        })
        .collect()
}

fn pairs(expected: &[(&str, &str)]) -> Vec<(String, String)> {
    expected
        .iter()
        .map(|(q, c)| ((*q).to_owned(), (*c).to_owned()))
        .collect()
}

/// `heki dump-ir` of `source` for Python `version`.
fn dump_ir(name: &str, source: &str, version: &str) -> Value {
    let p = Project::new(name);
    p.write("m.py", source);
    let (code, stdout, stderr) = p.heki(&["dump-ir", "m.py", "--target-version", version]);
    assert_eq!(code, 0, "{stderr}");
    serde_json::from_str(&stdout).unwrap()
}

fn function<'a>(ir: &'a Value, qualname: &str) -> &'a Value {
    ir["functions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["qualname"] == qualname)
        .unwrap_or_else(|| panic!("no function `{qualname}`"))
}

// ======================================================================= replacement fields

#[test]
fn a_yield_in_a_replacement_field_makes_a_generator() {
    let src = "\
import time


def rows():
    f\"{(yield 1)}\"
    time.sleep(1)


async def creates():
    rows()


async def iterates():
    for _ in rows():
        pass
";
    let ir = dump_ir("ir_fstring_yield", src, "py315");
    assert_eq!(function(&ir, "rows")["kind"], "generator");
    // Calling a generator function only creates the generator; iterating it runs the body.
    assert_eq!(
        reports("ir_fstring_yield", src, "EFF101 [heuristic]"),
        pairs(&[("iterates", "EFF101 [heuristic]")])
    );
}

#[test]
fn a_call_in_a_replacement_field_or_a_specification_runs_with_the_string() {
    let src = "\
import time


def slow():
    time.sleep(1)
    return 1


async def field():
    return f\"{slow()!r}\"


async def spec(x):
    return f\"{x:>{slow()}}\"


async def template_spec(x):
    return t\"{x:{slow()!s}}\"
";
    assert_eq!(
        reports("ir_fstring_calls", src, "EFF101"),
        pairs(&[
            ("field", "EFF101"),
            ("spec", "EFF101"),
            ("template_spec", "EFF101")
        ])
    );
}

#[test]
fn a_replacement_field_is_converted_before_its_specification_is_evaluated() {
    let src = "\
def show(a, b, c, d):
    return f\"{a()!r:>{b()!s}}-{c()!a}\", f\"{d}\"
";
    let ir = dump_ir("ir_fstring_order", src, "py315");
    let f = function(&ir, "show");
    let steps: Vec<String> = f["blocks"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|b| b["insts"].as_array().unwrap())
        .filter_map(|i| {
            let (kind, payload) = i["kind"].as_object()?.iter().next()?;
            match kind.as_str() {
                "Call" => Some(format!("call {}", payload["callee"].as_str()?)),
                "Convert" => Some(format!("convert {}", payload["conversion"].as_str()?)),
                "Format" if payload["spec"].is_null() => Some("format".to_owned()),
                "Format" => Some("format spec".to_owned()),
                "BuildString" => Some(format!("join {}", payload["parts"].as_array()?.len())),
                _ => None,
            }
        })
        .collect();
    // As CPython's `CONVERT_VALUE`, `FORMAT_SIMPLE` / `FORMAT_WITH_SPEC`, and `BUILD_STRING`:
    // `a()` is converted before `b()` is called for its specification, each field is formatted
    // where it stands, and the parts are joined once; a field alone (`f"{d}"`) is its own
    // result.
    assert_eq!(
        steps,
        [
            "call a",
            "convert repr",
            "call b",
            "convert str",
            "format",
            "join 1",
            "format spec",
            "call c",
            "convert ascii",
            "format",
            "join 2",
            "format",
        ]
    );
}

// ======================================================================== scopes and frames

#[test]
fn a_yield_in_a_definition_header_makes_the_enclosing_function_a_generator() {
    let src = "\
import time


def rows():
    def unused(x=(yield)):
        pass
    time.sleep(1)


async def creates():
    rows()
";
    let ir = dump_ir("ir_header_yield", src, "py315");
    assert_eq!(function(&ir, "rows")["kind"], "generator");
    assert_eq!(function(&ir, "rows.<locals>.unused")["kind"], "sync");
    assert!(reports("ir_header_yield", src, "EFF101").is_empty());
}

#[test]
fn scopes_nested_in_a_comprehension_read_its_iteration_variable() {
    let src = "\
import time


def item():
    time.sleep(1)


async def generator_in_comprehension(items):
    return [list(item() for _ in (0,)) for item in items]


async def lambda_in_comprehension(items):
    return [(lambda: item())() for item in items]


async def module_function(items):
    return [list(item() for _ in (0,)) for other in items]
";
    // Inside the comprehension `item` is its iteration variable (a cell of the frame), not
    // the module's blocking function.
    assert_eq!(
        reports("ir_comprehension_cells", src, "EFF101 [heuristic]"),
        pairs(&[("module_function", "EFF101 [heuristic]")])
    );
    let ir = dump_ir("ir_comprehension_cells", src, "py315");
    let captured = function(&ir, "lambda_in_comprehension")["captured_vars"].clone();
    assert_eq!(captured.as_array().unwrap().len(), 1, "{captured}");
    assert!(
        captured[0].as_str().unwrap().ends_with("_item"),
        "{captured}"
    );
}

#[test]
fn a_comprehension_target_binds_only_in_the_comprehension() {
    let src = "\
import time


def rest():
    time.sleep(1)


async def starred_target(pairs):
    heads = [h for h, *rest in pairs]
    rest()
    return heads


async def attribute_target(pairs, holder):
    [0 for holder.last in pairs]
    rest()
";
    // `rest` after the comprehension is the module's function in both.
    for version in ["py311", "py315"] {
        let p = Project::new(&format!("ir_comprehension_targets_{version}"));
        p.write("case.py", src);
        let got: Vec<String> =
            diagnostics(&p, &["--select", "EFF101", "--target-version", version])
                .iter()
                .map(|d| d["qualname"].as_str().unwrap().to_owned())
                .collect();
        assert_eq!(got, ["starred_target", "attribute_target"], "{version}");
    }
}

// =================================================================== evaluation order

#[test]
fn a_chained_comparison_evaluates_each_operand_once_and_stops_at_a_false_link() {
    let src = "def chain(a, b, c):\n    return a < (b) <= c\n";
    let ir = dump_ir("ir_chained_compare", src, "py315");
    let f = function(&ir, "chain");
    let compares: Vec<&Value> = f["blocks"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|b| b["insts"].as_array().unwrap())
        .filter(|i| i["kind"].get("Compare").is_some())
        .collect();
    let text = |i: &Value| {
        let (s, e) = (
            i["span"]["start"].as_u64().unwrap(),
            i["span"]["end"].as_u64().unwrap(),
        );
        &src[s as usize..e as usize]
    };
    assert_eq!(
        compares.iter().map(|i| text(i)).collect::<Vec<_>>(),
        ["a < (b", "b) <= c"]
    );
    // `b` is evaluated once: the second comparison reads the first one's right operand.
    assert_eq!(
        compares[0]["kind"]["Compare"]["rhs"],
        compares[1]["kind"]["Compare"]["lhs"]
    );
    // The first comparison's block branches to the second or to the result.
    let first_block = f["blocks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|b| {
            b["insts"]
                .as_array()
                .unwrap()
                .iter()
                .any(|i| i == compares[0])
        })
        .unwrap();
    assert!(
        first_block["terminator"].get("Branch").is_some(),
        "{first_block:#}"
    );
}

// ============================================================================ match patterns

const INVALIDATION: &str = "[project]\nname = \"t\"\n\n[[tool.heki.invalidation]]\nname = \"m\"\ntargets = [\"Model.value\"]\ninvalidators = [\"case.notify\"]\n";

const MODEL: &str =
    "class Model:\n    def __init__(self):\n        self.value = 0\n\n\ndef notify():\n    pass\n";

#[test]
fn a_refutable_case_may_not_match() {
    let src = format!(
        "{MODEL}\n\ndef value_case(model: Model, code):\n    model.value = 1\n    match code:\n        case 0:\n            notify()\n\n\ndef class_case(model: Model, code):\n    model.value = 1\n    match code:\n        case int():\n            notify()\n\n\ndef wildcard(model: Model, code):\n    model.value = 1\n    match code:\n        case 0:\n            notify()\n        case _:\n            notify()\n\n\ndef capture(model: Model, code):\n    model.value = 1\n    match code:\n        case found:\n            notify()\n"
    );
    let p = Project::new("ir_refutable_cases");
    p.write("pyproject.toml", INVALIDATION)
        .write("case.py", &src);
    let got: Vec<String> = diagnostics(&p, &["--select", "MUT208"])
        .iter()
        .map(|d| d["qualname"].as_str().unwrap().to_owned())
        .collect();
    // A path where `code` matches no case returns without the invalidator; a wildcard or
    // capture pattern always matches.
    assert_eq!(got, ["value_case", "class_case"]);
}

/// A mapping pattern reads its value by the subject's `get`: a class's own `get` handing back the
/// stored client gives the value the class its annotation names, so the blocking call through it
/// runs on the event loop, as through `clients.get(key)`.
#[test]
fn a_mapping_pattern_reads_its_value_by_the_subjects_own_get() {
    let src = "import time\n\n\nclass Client:\n    def fetch(self):\n        time.sleep(1)\n\n\nclass Clients(dict[str, Client]):\n    def get(self, key, default: Client | None = None) -> Client | None:\n        return super().get(key.lower(), default)\n\n\nasync def refresh(clients: Clients):\n    match clients:\n        case {\"Primary\": client}:\n            client.fetch()\n";
    assert_eq!(
        reports("ir_mapping_pattern_own_get", src, "EFF101"),
        pairs(&[("refresh", "EFF101")])
    );
}

/// A class's own `get` without a return annotation handing back `super().get(key, default)` gives
/// the stored client to a direct call and to a mapping pattern alike: the blocking call through
/// either runs on the event loop.
#[test]
fn an_own_get_handing_on_its_default_gives_the_stored_value() {
    let src = "import time\n\n\nclass Client:\n    def fetch(self):\n        time.sleep(1)\n\n\nclass Clients(dict[str, Client]):\n    def get(self, key, default=None):\n        return super().get(key.lower(), default)\n\n\nasync def direct(clients: Clients):\n    clients.get(\"Primary\").fetch()\n\n\nasync def refresh(clients: Clients):\n    match clients:\n        case {\"Primary\": client}:\n            client.fetch()\n";
    assert_eq!(
        reports("ir_own_get_handing_on", src, "EFF101"),
        pairs(&[("direct", "EFF101"), ("refresh", "EFF101")])
    );
}

/// Iterating a class that takes `__iter__` from `Sequence` runs its `__getitem__` for each item:
/// an unpacking, also with a star, a sequence pattern, a `for` loop, and a comprehension reach the
/// blocking call there. A class with its own `__iter__`, and a `list` subclass, whose `__iter__`
/// yields the stored items, run no `__getitem__` there.
#[test]
fn iterating_a_sequence_subclass_runs_its_getitem() {
    let src = r#"import time
from collections.abc import Iterator, Sequence


class Pages(Sequence[str]):
    def __init__(self, names: list[str]) -> None:
        self.names = names

    def __len__(self) -> int:
        return len(self.names)

    def __getitem__(self, i: int) -> str:
        time.sleep(0.1)
        return self.names[i]


class Listed(Sequence[str]):
    def __init__(self, names: list[str]) -> None:
        self.names = names

    def __len__(self) -> int:
        return len(self.names)

    def __getitem__(self, i: int) -> str:
        time.sleep(0.1)
        return self.names[i]

    def __iter__(self) -> Iterator[str]:
        return iter(self.names)


class Kept(list[str]):
    def __getitem__(self, i: int) -> str:
        time.sleep(0.1)
        return super().__getitem__(i)


async def unpacked(pages: Pages) -> str:
    first, second = pages
    return first


async def starred(pages: Pages) -> str:
    first, *rest = pages
    return first


async def matched(pages: Pages) -> str:
    match pages:
        case [first, second]:
            return first
    return ""


async def looped(pages: Pages) -> str:
    for page in pages:
        return page
    return ""


async def comprehension(pages: Pages) -> list[str]:
    return [page for page in pages]


async def own_iter(pages: Listed) -> str:
    first, second = pages
    return first


async def own_iter_matched(pages: Listed) -> str:
    match pages:
        case [first, second]:
            return first
    return ""


async def stored(pages: Kept) -> str:
    for page in pages:
        return page
    return ""


async def stored_unpacked(pages: Kept) -> str:
    first, second = pages
    return first
"#;
    assert_eq!(
        reports("ir_sequence_iteration", src, "EFF101"),
        pairs(&[
            ("unpacked", "EFF101 [heuristic]"),
            ("unpacked", "EFF101 [heuristic]"),
            ("starred", "EFF101 [heuristic]"),
            ("matched", "EFF101 [heuristic]"),
            ("matched", "EFF101 [heuristic]"),
            ("looped", "EFF101 [heuristic]"),
            ("comprehension", "EFF101 [heuristic]"),
        ])
    );
}

#[test]
fn patterns_bind_the_matched_items() {
    let src = "def items(subject):\n    match subject:\n        case [first, *middle, last]:\n            return first, middle, last\n        case {\"k\": value, **rest}:\n            return value, rest\n        case [only] | (only, 0):\n            return only\n";
    let ir = dump_ir("ir_pattern_items", src, "py315");
    let f = function(&ir, "items");
    let insts: Vec<&Value> = f["blocks"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|b| b["insts"].as_array().unwrap())
        .collect();
    let def_of = |var: &Value| {
        insts
            .iter()
            .find(|i| i["kind"].as_object().unwrap().values().next().unwrap()["dst"] == *var)
            .map(|i| i["kind"].clone())
    };
    let copy_of = |name: &str| -> Value {
        let idx = f["var_names"]
            .as_array()
            .unwrap()
            .iter()
            .position(|n| n == name)
            .unwrap();
        def_of(&Value::from(idx)).unwrap()["Copy"]["src"].clone()
    };
    let subscript_index = |name: &str| {
        let load = def_of(&copy_of(name)).unwrap();
        let index = &load["SubscriptLoad"]["index"];
        def_of(index).unwrap()["Const"]["literal"]["int"]
            .as_i64()
            .unwrap()
    };
    assert_eq!(subscript_index("first"), 0);
    assert_eq!(subscript_index("last"), -1);
    assert!(def_of(&copy_of("middle")).unwrap()["AllocBuiltin"]["kind"] == "list");
    assert!(
        def_of(&copy_of("rest"))
            .unwrap()
            .get("DictLiteral")
            .is_some()
    );
    // Each alternative of an or-pattern binds `only` to its own item.
    let only = phi_inputs(f, &copy_of("only")).expect("a phi");
    assert_eq!(only.len(), 2);
    assert!(
        only.iter()
            .all(|v| def_of(v).unwrap().get("SubscriptLoad").is_some())
    );
    let value = def_of(&copy_of("value")).unwrap();
    assert_eq!(value["SubscriptLoad"]["key_const"], "k");
}

// ===================================================================== frame introspection

#[test]
fn a_reference_to_an_introspection_function_is_an_a1_hazard() {
    let src = "\
import gc
import inspect as ins
from inspect import currentframe
from builtins import locals as snap_import

snap = locals
frame_of = currentframe


def alias(items):
    snapshot = locals
    return snapshot()


def module_alias():
    return snap()


def module_import_alias():
    return frame_of()


def heap():
    return gc.get_objects()


def heap_of(runtime):
    return runtime.gc.get_objects()


def imported():
    return currentframe(), snap_import()


def module_attribute():
    frame = ins.currentframe
    return frame()


def passed(codes):
    return list(map(eval, codes))


def vars_alias():
    v = vars
    return v()


def local_named_locals():
    locals = {}
    return locals


def vars_of(obj):
    return vars(obj)


def local_import():
    from builtins import locals as here
    return here()


def unrelated_here():
    return here()
";
    let p = Project::new("ir_a1_references");
    p.write("m.py", src);
    let (_, stdout, _) = p.heki(&["assumptions", "."]);
    let hazards: Vec<String> = (stdout.lines())
        .map(|l| match l.split_whitespace().collect::<Vec<_>>()[..] {
            [_, kind, "in", function] => format!("[{function}] A1 hazard: {kind}"),
            _ => panic!("{l}"),
        })
        .collect();
    // A variable named `locals`, `vars(obj)`, and another function's local `here` read no
    // frame.
    assert_eq!(
        hazards,
        [
            "[<module>] A1 hazard: locals",
            "[<module>] A1 hazard: inspect.currentframe",
            "[alias] A1 hazard: locals",
            "[module_alias] A1 hazard: locals",
            "[module_import_alias] A1 hazard: inspect.currentframe",
            "[heap] A1 hazard: gc.get_objects",
            "[heap_of] A1 hazard: gc.get_objects",
            "[imported] A1 hazard: inspect.currentframe",
            "[imported] A1 hazard: locals",
            "[module_attribute] A1 hazard: inspect.currentframe",
            "[passed] A1 hazard: eval",
            "[vars_alias] A1 hazard: vars()",
            "[local_import] A1 hazard: locals",
        ],
        "{stdout}"
    );
}

// ================================================================================== del

#[test]
fn only_deleting_the_global_unfixes_a_module_constant() {
    let src = "\
import httpx

N = 2
M = 2


def unrelated(N):
    del N


def rebinds():
    global M
    del M


def fixed():
    for _ in range(N):
        httpx.Client()


def unfixed():
    for _ in range(M):
        httpx.Client()
";
    assert_eq!(
        reports("ir_local_del", src, "EFF102"),
        pairs(&[("unfixed", "EFF102")])
    );
}

// ============================================================================== robustness

#[test]
fn many_sequential_branches_do_not_exhaust_the_stack() {
    // The first read of `x` looks through one merge per `if` before it.
    let src = format!(
        "def f(x):\n{}    return x\n",
        "    if True:\n        pass\n".repeat(60_000)
    );
    let p = Project::new("ir_deep_merges");
    p.write("case.py", &src);
    let (code, _, stderr) = p.check(&[]);
    assert_eq!(code, 0, "{stderr}");
}

#[test]
fn a_length_cap_beyond_i64_is_no_cap() {
    let src = "def f(xs):\n    while len(xs) <= 9223372036854775807:\n        break\n";
    let ir = dump_ir("ir_huge_len_cap", src, "py315");
    assert!(function(&ir, "f")["loops"][0].get("len_caps").is_none());
}

// ============================================================================ loop sizes

#[test]
fn a_loop_is_fixed_only_when_the_code_fixes_its_iterable() {
    let src = "\
import httpx


def shadowed_range(range):
    for _ in range(1):
        httpx.Client()


def builtin_range():
    for _ in range(1):
        httpx.Client()


def grown_constructor(items):
    xs = list(\"a\")
    xs.extend(items)
    for x in xs:
        httpx.Client()


def returned_alias(items):
    xs = []
    other = min(xs, xs)
    other.extend(items)
    for x in xs:
        httpx.Client()


def drained_queue(inactive_users):
    while inactive_users:
        inactive_users.pop()
        httpx.Client()


def drained_by_index(active_jobs):
    while active_jobs:
        del active_jobs[0]
        httpx.Client()


def batches(active_jobs, more):
    while active_jobs:
        client = httpx.Client()
        for job in active_jobs:
            client.send(job)
        active_jobs = more()


def flag(active):
    while active:
        httpx.Client()


class Worker:
    def serve(self):
        while self._running:
            httpx.Client()
";
    assert_eq!(
        reports("ir_loop_sizes", src, "EFF102"),
        pairs(&[
            ("shadowed_range", "EFF102"),
            ("grown_constructor", "EFF102"),
            ("returned_alias", "EFF102"),
            ("drained_queue", "EFF102"),
            ("drained_by_index", "EFF102"),
            ("batches", "EFF102"),
        ])
    );
}

#[test]
fn unpacking_reads_every_item_before_it_writes_a_target() {
    let src =
        "def f(xs):\n    xs[1], x = xs\n    head, *rest, last = xs\n    return x, rest, last\n";
    let ir = dump_ir("ir_unpacking", src, "py315");
    let f = function(&ir, "f");
    let kinds: Vec<String> = f["blocks"][0]["insts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| {
            i["kind"]
                .as_object()
                .unwrap()
                .keys()
                .next()
                .unwrap()
                .clone()
        })
        .collect();
    // `xs[1], x = xs`: both items are read, then `xs[1]` is stored, then `x` is bound.
    let first_store = kinds.iter().position(|k| k == "SubscriptStore").unwrap();
    let loads_before = kinds[..first_store]
        .iter()
        .filter(|k| *k == "SubscriptLoad")
        .count();
    assert_eq!(loads_before, 2, "{kinds:?}");
    // `*rest` is a new list; `last` is item -1.
    let insts = f["blocks"][0]["insts"].as_array().unwrap();
    let ints: Vec<i64> = insts
        .iter()
        .filter_map(|i| i["kind"]["Const"]["literal"]["int"].as_i64())
        .collect();
    // Items 0 and 1, the store's index 1, then items 0 and -1.
    assert_eq!(ints, [0, 1, 1, 0, -1]);
    assert!(
        insts
            .iter()
            .any(|i| i["kind"]["AllocBuiltin"]["kind"] == "list"),
        "{insts:#?}"
    );
}

#[test]
fn an_unpacking_comprehension_consumes_each_iterable() {
    let src = "\
import time


def rows():
    time.sleep(1)
    yield 1


async def flattened(items):
    return [*rows() for _ in items]


async def flattened_set(items):
    return {*rows() for _ in items}


async def yielded_from(items):
    return list(*rows() for _ in items)


async def appended(items):
    return [rows() for _ in items]


def merged(maps):
    return {**m for m in maps}
";
    // PEP 798: `[*it for ...]` extends the list with each `it`, `(*it for ...)` yields from it;
    // a plain element only holds the generator.
    assert_eq!(
        reports("ir_unpacking_comprehensions", src, "EFF101 [heuristic]"),
        pairs(&[
            ("flattened", "EFF101 [heuristic]"),
            ("flattened_set", "EFF101 [heuristic]"),
            ("yielded_from", "EFF101 [heuristic]"),
        ])
    );
    let ir = dump_ir("ir_unpacking_comprehensions", src, "py315");
    let methods: Vec<String> = function(&ir, "merged")["blocks"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|b| b["insts"].as_array().unwrap())
        .filter_map(|i| {
            i["kind"]["MethodCall"]["method"]
                .as_str()
                .map(str::to_owned)
        })
        .collect();
    assert_eq!(methods, ["update"]);
}

// ============================================================================ suspensions

#[test]
fn async_iteration_and_async_with_suspend_while_a_lock_is_held() {
    let src = "\
import asyncio
import threading


async def iterates(stream):
    with threading.Lock():
        async for item in stream:
            pass


async def comprehension(stream):
    with threading.Lock():
        return [x async for x in stream]


async def enters(session):
    with threading.Lock():
        async with session:
            pass


async def after_release(stream):
    with threading.Lock():
        pass
    async for item in stream:
        pass


async def async_lock(stream):
    async with asyncio.Lock():
        async for item in stream:
            pass
";
    assert_eq!(
        reports("ir_async_suspensions", src, "EFF106"),
        pairs(&[
            ("iterates", "EFF106"),
            ("comprehension", "EFF106"),
            ("enters", "EFF106"),
        ])
    );
}

#[test]
fn a_saved_coroutine_counts_where_it_is_made() {
    let src = "\
import asyncio
import time


async def child():
    time.sleep(1)


async def saved():
    pending = child()
    await pending


async def merged(flag):
    pending = child() if flag else asyncio.sleep(0)
    await pending


async def scheduled():
    task = asyncio.ensure_future(child())
    return task


async def created():
    return child()
";
    let p = Project::new("ir_saved_coroutine");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[[tool.heki.effect-boundaries]]\nname = \"b\"\nscopes = [\"case.saved\", \"case.merged\", \"case.created\"]\nforbid = [\"sleep\"]\n",
    )
    .write("case.py", src);
    let got: Vec<String> = diagnostics(&p, &["--select", "EFF201"])
        .iter()
        .map(|d| d["qualname"].as_str().unwrap().to_owned())
        .collect();
    // One created and returned runs for whoever gets it.
    assert_eq!(got, ["saved", "merged", "created"]);
}

// ============================================================================ exceptions

/// The instructions of `f` with the phi (if any) defining `var`'s incoming values.
fn phi_inputs(f: &Value, var: &Value) -> Option<Vec<Value>> {
    f["blocks"].as_array().unwrap().iter().find_map(|b| {
        b["phis"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["dst"] == *var)
            .map(|p| {
                p["incoming"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|i| i[1].clone())
                    .collect()
            })
    })
}

#[test]
fn a_handler_sees_the_bindings_of_every_point_that_may_raise() {
    let src = "\
import time


async def rebound_after(check):
    action = time.sleep
    try:
        1 // 0
        action = abs
    except ZeroDivisionError:
        action(1)


async def raises_after_rebinding(check):
    action = time.sleep
    try:
        1 // 0
        action = abs
        check()
    except ZeroDivisionError:
        action(1)
";
    // Only `1 // 0` raises in `rebound_after`: its handler sees `time.sleep`.
    let got = reports("ir_handler_bindings", src, "EFF101");
    assert!(
        got.contains(&("rebound_after".to_owned(), "EFF101".to_owned())),
        "{got:?}"
    );
    // `check()` raises after the rebinding too: the handler merges both bindings.
    let ir = dump_ir("ir_handler_bindings", src, "py315");
    let f = function(&ir, "raises_after_rebinding");
    let call = f["blocks"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|b| b["insts"].as_array().unwrap())
        .find(|i| i["kind"]["Call"]["callee"] == "action")
        .unwrap();
    let inputs = phi_inputs(f, &call["kind"]["Call"]["callee_var"]).expect("a phi");
    let names: Vec<&str> = inputs
        .iter()
        .map(|v| {
            f["var_names"][v.as_u64().unwrap() as usize]
                .as_str()
                .unwrap()
        })
        .collect();
    assert_eq!(names, ["action", "action"]);
    assert_ne!(inputs[0], inputs[1]);
}

#[test]
fn reading_a_lazy_import_at_module_level_may_raise() {
    let src = "lazy import optional_backend\n\ntry:\n    optional_backend\nexcept ImportError:\n    optional_backend = None\n";
    let ir = dump_ir("ir_lazy_first_use", src, "py315");
    let module = &ir["functions"][0];
    let load = module["blocks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|b| {
            b["insts"].as_array().unwrap().iter().any(|i| {
                i["kind"]["LoadGlobal"]["name"] == "optional_backend"
                    && i["kind"]["LoadGlobal"]["is_lazy_import"] == true
            })
        })
        .expect("the read loads the lazy global");
    // PEP 810: the module is imported at the first use, which raises into the handler.
    assert!(load["exc_target"].is_u64(), "{load:#}");
}

#[test]
fn a_return_break_or_continue_runs_the_finally_body() {
    let src = format!(
        "{MODEL}\n\ndef returns(model: Model):\n    try:\n        model.value = 1\n        return\n    finally:\n        notify()\n\n\ndef breaks(model: Model, items):\n    for _ in items:\n        try:\n            model.value = 1\n            break\n        finally:\n            notify()\n\n\ndef continues(model: Model, items):\n    for _ in items:\n        try:\n            model.value = 1\n            continue\n        finally:\n            notify()\n\n\ndef forgets(model: Model):\n    try:\n        model.value = 1\n        return\n    finally:\n        pass\n"
    );
    let p = Project::new("ir_finally_paths");
    p.write("pyproject.toml", INVALIDATION)
        .write("case.py", &src);
    let got: Vec<String> = diagnostics(&p, &["--select", "MUT208"])
        .iter()
        .map(|d| d["qualname"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(got, ["forgets"]);
}

#[test]
fn a_jump_out_of_a_with_block_exits_it() {
    let src = "\
import asyncio
import threading


async def breaks(items):
    for _ in items:
        with threading.Lock():
            break
    else:
        return
    await asyncio.sleep(0)


async def returns(flag):
    with threading.Lock():
        if flag:
            return
    await asyncio.sleep(0)


async def holds(items):
    for _ in items:
        with threading.Lock():
            await asyncio.sleep(0)
";
    assert_eq!(
        reports("ir_with_exits", src, "EFF106"),
        pairs(&[("holds", "EFF106")])
    );
}

#[test]
fn a_finally_body_a_return_runs_on_its_way_out_of_a_loop_runs_once() {
    // The `finally` body around a loop runs once when a `return` leaves the loop, and on every
    // iteration when the `try` is in the loop. A `continue` in a `finally` body (a
    // `SyntaxWarning` since Python 3.14) goes on with the loop around the `try`, also when a
    // `return` in a loop inside it ran the body.
    let src = "\
import sqlite3

import pandas as pd
import requests


def query_after(xs, cursor: sqlite3.Cursor):
    try:
        for x in xs:
            if x:
                return x
    finally:
        cursor.execute(\"SELECT 1\")


def ping_after(xs):
    try:
        for x in xs:
            if x:
                return x
    finally:
        requests.get(\"https://example.com/ping\")


def grow_after(xs, chunk):
    df = pd.DataFrame()
    try:
        for x in xs:
            if x:
                return df
            df = df.head(1)
    finally:
        df = pd.concat([df, chunk])


def query_each(xs, cursor: sqlite3.Cursor):
    for x in xs:
        try:
            if x:
                return x
        finally:
            cursor.execute(\"SELECT 1\")


def ping_each(xs):
    for x in xs:
        try:
            if x:
                return x
        finally:
            requests.get(\"https://example.com/ping\")


def grow_each(xs, chunk):
    df = pd.DataFrame()
    for x in xs:
        try:
            if x:
                return df
            df = df.head(1)
        finally:
            df = pd.concat([df, chunk])


def grow_resumed(xs, ys, chunk):
    df = pd.DataFrame()
    for x in xs:
        try:
            for y in ys:
                if y:
                    return df
        finally:
            df = pd.concat([df, chunk])
            continue
";
    assert_eq!(
        reports("ir_finally_loop_exits", src, "EFF102,EFF103,DATA101"),
        pairs(&[
            ("query_each", "EFF103"),
            ("ping_each", "EFF102"),
            ("grow_each", "DATA101"),
            ("grow_resumed", "DATA101"),
        ])
    );
}

#[test]
fn every_except_star_clause_may_run() {
    let src = "\
def star(it):
    it = iter(it)
    try:
        raise ExceptionGroup(\"g\", [ValueError(), KeyError()])
    except* ValueError:
        list(it)
    except* KeyError:
        list(it)


def plain(it):
    it = iter(it)
    try:
        raise ValueError
    except ValueError:
        list(it)
    except KeyError:
        list(it)
";
    // An exception group can match both clauses; plain clauses are exclusive.
    assert_eq!(
        reports("ir_except_star", src, "MUT106"),
        pairs(&[("star", "MUT106")])
    );
}

#[test]
fn a_generator_expression_starts_its_first_iteration_where_it_is_created() {
    let src = "\
import sqlalchemy.orm


async def later_async_clause(query: sqlalchemy.orm.Query, stream):
    async for y in (y for row in query async for y in stream):
        pass


async def plain(query: sqlalchemy.orm.Query):
    return (row for row in query)
";
    // `iter(query)` runs when the generator expression is created, whatever its later
    // clauses are: the query executes on the event loop.
    assert_eq!(
        reports("ir_genexpr_first_iteration", src, "EFF101 [heuristic]"),
        pairs(&[
            ("later_async_clause", "EFF101 [heuristic]"),
            ("plain", "EFF101 [heuristic]")
        ])
    );
}

#[test]
fn unreachable_code_gives_no_value_to_a_merge() {
    let src = "\
import httpx


class Pool:
    def open(self):
        return httpx.Client()


def first_open(pool: Pool, hosts):
    for host in hosts:
        try:
            return pool.open()
        except OSError:
            print(host)
            continue


def after_continue(pool: Pool, hosts):
    for _ in hosts:
        pool.open()
        continue
        pool = None
";
    // No path reaches the end of the `try` or the code after `continue`: the loop header
    // merges nothing from there, so `pool` keeps its type and both calls are resolved.
    assert_eq!(
        reports("ir_dead_code_merges", src, "EFF102"),
        pairs(&[("first_open", "EFF102"), ("after_continue", "EFF102")])
    );
    let ir = dump_ir("ir_dead_code_merges", src, "py315");
    for name in ["first_open", "after_continue"] {
        let header = function(&ir, name)["loops"][0]["header"].as_u64().unwrap();
        let phis = &function(&ir, name)["blocks"][header as usize]["phis"];
        assert_eq!(phis.as_array().unwrap().len(), 0, "{name}: {phis}");
    }
}

/// A loop no path enters takes its values only from its back edges: a value it computes from
/// itself is defined through the header's phi, so a walk along definitions ends.
#[test]
fn a_loop_no_path_enters_defines_its_values_through_phis() {
    let src = "\
def attr_after_return(d):
    return
    while 1:
        d.remove(1)
        d = d.x


def subscript_after_return(xs, d, adj):
    return d
    for x in xs:
        if x in adj[d]:
            adj[d].remove(x)
        d = d[d[:, 0] != x]


def after_break(rows, d):
    while True:
        break
        for r in rows:
            d.index(r)
            d = d.parent
    return d


def unpacking(xs, d):
    return
    for x in xs:
        _, d = d
        d.remove(x)


def walrus(d):
    return
    while (d := d.next):
        d.remove(1)


def live_handler(d):
    try:
        g()
        return
        while 1:
            d = d.x
            d.remove(1)
    except OSError:
        d.remove(2)


def finally_after_returns(xs, d):
    try:
        return g()
    finally:
        return
        for x in xs:
            d.remove(x)
            d = d.x


raise SystemExit
while 1:
    d = d.x
    d.remove(1)
";
    let p = Project::new("ir_dead_loop_cycles");
    p.write("m.py", src);
    for version in ["py311", "py315"] {
        let (code, _, stderr) = p.check(&["--select", "ALL", "--target-version", version]);
        assert!(code == 0 || code == 1, "{version}: exit {code}: {stderr}");
    }
    let ir = dump_ir("ir_dead_loop_cycles", src, "py315");
    let f = function(&ir, "attr_after_return");
    let header = f["loops"][0]["header"].as_u64().unwrap() as usize;
    let phis = f["blocks"][header]["phis"].as_array().unwrap();
    assert_eq!(phis.len(), 1, "{phis:?}");
    let loads: Vec<&Value> = f["blocks"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|b| b["insts"].as_array().unwrap())
        .filter_map(|i| i["kind"].get("AttrLoad"))
        .collect();
    assert_eq!(loads.len(), 1, "{loads:?}");
    assert_eq!(loads[0]["obj"], phis[0]["dst"]);
}

#[test]
fn a_definition_in_a_finally_body_is_one_function() {
    let src = "def run(items):\n    try:\n        if items:\n            return 1\n    finally:\n        def cleanup():\n            return 2\n        cleanup()\n";
    let ir = dump_ir("ir_finally_definition", src, "py315");
    let qualnames: Vec<&str> = ir["functions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["qualname"].as_str().unwrap())
        .collect();
    assert_eq!(qualnames, ["<module>", "run", "run.<locals>.cleanup"]);
    // Every copy of the body (return, exception) makes the same function; the fall-through no
    // path reaches has no copy.
    let made: Vec<&Value> = function(&ir, "run")["blocks"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|b| b["insts"].as_array().unwrap())
        .filter_map(|i| i["kind"].get("MakeClosure"))
        .map(|m| &m["func_id"])
        .collect();
    assert_eq!(made.len(), 2, "{made:?}");
    assert!(made.iter().all(|id| *id == made[0]), "{made:?}");
}

/// A file that is one definition or one expression with nothing after it: the scope spans the
/// whole source, as the module body does, and is still a function of its own.
#[test]
fn a_scope_spanning_the_whole_file_is_its_own_function() {
    let cases = [
        ("def run(xs):\n    return xs", "py315", "run"),
        ("@cache\ndef run(xs):\n    return xs", "py315", "run"),
        ("class Box:\n    size = 1", "py315", "Box"),
        ("lambda: 1", "py315", "<module>.<locals>.<lambda>"),
        ("(x for x in xs)", "py315", "<module>.<locals>.<genexpr>"),
        (
            "(x async for x in xs)",
            "py315",
            "<module>.<locals>.<genexpr>",
        ),
        ("[x for x in xs]", "py311", "<module>.<locals>.<listcomp>"),
    ];
    for (i, (src, version, qualname)) in cases.into_iter().enumerate() {
        let ir = dump_ir(&format!("ir_whole_file_scope_{i}"), src, version);
        let qualnames: Vec<&str> = ir["functions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| f["qualname"].as_str().unwrap())
            .collect();
        assert_eq!(qualnames, ["<module>", qualname], "{src:?}");
        let p = Project::new(&format!("ir_whole_file_scope_check_{i}"));
        p.write("m.py", src);
        let (code, _, stderr) = p.check(&["--target-version", version]);
        assert_eq!(code, 0, "{src:?}: {stderr}");
    }
    let src = "def positions(names: list[str], wanted):\n    out = []\n    for w in wanted:\n        out.append(names.index(w))\n    return out";
    assert_eq!(
        reports("ir_whole_file_function", src, "OPT112"),
        pairs(&[("positions", "OPT112")])
    );
}

#[test]
fn a_literal_default_keeps_its_sign() {
    let src = "def defaults(a=+1, b=-2, c=1j, d=0.5):\n    return a, b, c, d\n";
    let ir = dump_ir("ir_literal_defaults", src, "py315");
    let defaults: Vec<Value> = function(&ir, "defaults")["params"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["default"].clone())
        .collect();
    // The IR records no complex literal.
    assert_eq!(
        defaults,
        [
            serde_json::json!({"int": 1}),
            serde_json::json!({"int": -2}),
            Value::Null,
            serde_json::json!({"float": "0.5"}),
        ]
    );
}

#[test]
fn a_comprehension_walrus_binds_where_its_function_binds_the_name() {
    let src = "\
latest = None


def track(values):
    global latest
    return next((latest := v) for v in values)


def cell(values):
    found = None
    next((found := v) for v in values)
    return found
";
    let ir = dump_ir("ir_comprehension_walrus_global", src, "py315");
    let stores = |qualname: &str, kind: &str| -> Vec<String> {
        function(&ir, qualname)["blocks"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|b| b["insts"].as_array().unwrap())
            .filter_map(|i| i["kind"][kind]["name"].as_str().map(str::to_owned))
            .collect()
    };
    assert_eq!(
        stores("track.<locals>.<genexpr>", "StoreGlobal"),
        ["latest"]
    );
    assert_eq!(stores("cell.<locals>.<genexpr>", "StoreDeref"), ["found"]);
}

// ======================================================================== across modules

#[test]
fn a_module_display_another_module_grows_is_not_fixed() {
    let cfg = "import httpx\n\nQUEUE = []\nHOSTS = [\"a\", \"b\"]\n\n\ndef run():\n    for item in QUEUE:\n        httpx.Client()\n\n\ndef each_host():\n    for host in HOSTS:\n        httpx.Client()\n";
    let reports_with = |name: &str, user: &str| -> Vec<(String, String)> {
        let p = Project::new(name);
        p.write("pkg/__init__.py", "")
            .write("pkg/cfg.py", cfg)
            .write("pkg/user.py", user);
        diagnostics(&p, &["--select", "EFF102"])
            .iter()
            .map(|d| {
                (
                    d["path"].as_str().unwrap().to_owned(),
                    d["qualname"].as_str().unwrap().to_owned(),
                )
            })
            .collect()
    };
    let run = vec![("pkg/cfg.py".to_owned(), "run".to_owned())];
    for (name, user) in [
        (
            "ir_foreign_extend",
            "from pkg import cfg\n\n\ndef feed(items):\n    cfg.QUEUE.extend(items)\n",
        ),
        (
            "ir_foreign_append",
            "from pkg.cfg import QUEUE\n\nQUEUE.append(1)\n",
        ),
        (
            "ir_foreign_rebind",
            "from pkg import cfg\n\n\ndef reset(items):\n    cfg.QUEUE = list(items)\n",
        ),
    ] {
        assert_eq!(reports_with(name, user), run, "{name}");
    }
    // Reading the list (and growing another module's other list) leaves both fixed.
    assert!(
        reports_with(
            "ir_foreign_read",
            "from pkg import cfg\n\n\ndef peek():\n    return len(cfg.QUEUE), sorted(cfg.HOSTS)\n",
        )
        .is_empty()
    );
}

// ======================================================================= what a library caller asks

/// The instructions of `kind` in the function, in block order.
fn insts<'a>(f: &'a Value, kind: &str) -> Vec<&'a Value> {
    (f["blocks"].as_array().unwrap().iter())
        .flat_map(|b| b["insts"].as_array().unwrap())
        .filter_map(|i| i["kind"].get(kind))
        .collect()
}

/// The free variables of the objects `maker` makes of the function `made`, one entry per object:
/// each variable with `enclosing`, or the name it has in `maker` and the name of its capture.
fn cells(ir: &Value, maker: &str, made: &str) -> Vec<Vec<(String, String)>> {
    let f = function(ir, maker);
    let id = &function(ir, made)["id"];
    let objects: Vec<&Value> = (["MakeClosure", "MakeGenExpr"].iter())
        .flat_map(|kind| insts(f, kind))
        .filter(|i| i["func_id"] == *id)
        .map(|i| &i["dst"])
        .collect();
    assert!(!objects.is_empty(), "`{maker}` makes no `{made}`");
    let none = Value::Array(Vec::new());
    let recorded = ir.get("object_cells").unwrap_or(&none).as_array().unwrap();
    let source = |cell: &Value| match cell.get("own") {
        None => cell.as_str().unwrap().to_owned(),
        Some(own) => {
            let captured = own["captured"].as_u64();
            let value = captured.map_or(&Value::Null, |v| &f["var_names"][v as usize]);
            format!("{} = {value}", own["name"]).replace('"', "")
        }
    };
    (objects.iter())
        .map(|object| {
            (recorded.iter())
                .filter(|c| c["function"] == f["id"] && c["object"] == **object)
                .flat_map(|c| c["free_vars"].as_array().unwrap())
                .map(|v| (v["name"].as_str().unwrap().to_owned(), source(&v["cell"])))
                .collect()
        })
        .collect()
}

/// A closure captures the values the making function has bound its cells to. Its free variables
/// are all of its cells: also one bound later, and one the making function only hands on.
#[test]
fn the_cells_of_an_object_are_all_free_variables_of_its_scope() {
    let src = "\
def outer(a, rows):
    total = 0
    def middle():
        def inner():
            nonlocal total
            total += a
            return late
        return inner, (a for _ in rows)
    late = 1
    return middle, any((hit := row) for row in rows), hit
";
    let ir = dump_ir("ir_object_cells", src, "py315");
    let one = |maker: &str, made: &str| {
        let [cells] = cells(&ir, maker, made).try_into().unwrap();
        cells
    };
    let middle = "outer.<locals>.middle";
    assert_eq!(
        one("outer", middle),
        pairs(&[
            ("a", "a = a"),
            ("late", "late = null"),
            ("rows", "rows = rows"),
            ("total", "total = total"),
        ])
    );
    let inner = format!("{middle}.<locals>.inner");
    assert_eq!(
        one(middle, &inner),
        pairs(&[
            ("a", "enclosing"),
            ("late", "enclosing"),
            ("total", "enclosing"),
        ])
    );
    assert_eq!(
        one(middle, &format!("{middle}.<locals>.<genexpr>")),
        pairs(&[("a", "enclosing")])
    );
    assert_eq!(
        one("outer", "outer.<locals>.<genexpr>"),
        pairs(&[("hit", "hit = null")])
    );
    // None of them is among the captures, which hold values only.
    for made in ["MakeClosure", "MakeGenExpr"] {
        assert!(
            (insts(function(&ir, middle), made).iter())
                .all(|i| i["captured"].as_array().unwrap().is_empty())
        );
    }
}

/// The target of a comprehension Python 3.12 inlines is a variable of the frame holding it, under
/// a name of its own; before, the comprehension is a function, whose variable it is.
#[test]
fn a_comprehension_target_is_a_cell_of_the_scope_running_it() {
    let src = "def f(xs):\n    return [lambda: x for x in xs]\n";
    let inlined = dump_ir("ir_cells_inlined", src, "py312");
    let [cell] = &cells(&inlined, "f", "f.<locals>.<lambda>")[0][..] else {
        panic!()
    };
    assert_eq!(cell.0, "x");
    assert!(cell.1.starts_with(".comp"), "{cell:?}");
    let own_scope = dump_ir("ir_cells_own_scope", src, "py311");
    let comprehension = "f.<locals>.<listcomp>";
    assert_eq!(
        cells(
            &own_scope,
            comprehension,
            &format!("{comprehension}.<locals>.<lambda>")
        ),
        [pairs(&[("x", "x = x")])]
    );
}

/// A definition in a `finally` body is one function, made once per way out of the `try` with
/// captures of its own; a class body takes the cells its methods read.
#[test]
fn each_object_of_a_scope_has_cells_of_its_own() {
    let src = "\
def run(items):
    try:
        if items:
            state = 1
            return state
    finally:
        def cleanup():
            return state
        class Log:
            state = 0
            def last(self):
                return state
        cleanup(Log)
";
    let ir = dump_ir("ir_cells_finally", src, "py315");
    let own = |cells: Vec<Vec<(String, String)>>| {
        assert_eq!(cells.len(), 2, "{cells:?}");
        for object in cells {
            assert_eq!(object.len(), 1, "{object:?}");
            assert!(object[0].1.starts_with("state = "), "{object:?}");
        }
    };
    own(cells(&ir, "run", "run.<locals>.cleanup"));
    own(cells(&ir, "run", "run.<locals>.Log"));
    assert_eq!(
        cells(&ir, "run.<locals>.Log", "run.<locals>.Log.last"),
        [pairs(&[("state", "enclosing")])]
    );
}

/// A PEP 695 type parameter hides the variable of an enclosing function with its name in all of
/// its definition: no scope in there takes the variable's cell.
#[test]
fn a_type_parameter_hides_the_cell_of_an_enclosing_variable() {
    let src = "\
def outer(T):
    def generic[T]():
        return lambda: T
    class Box[T]:
        def get(self):
            return T
    def plain():
        return lambda: T
    return generic, Box, plain
";
    let ir = dump_ir("ir_cells_type_parameter", src, "py315");
    let locals = "outer.<locals>";
    let none = [Vec::new()];
    let generic = format!("{locals}.generic");
    let lambda = format!("{generic}.<locals>.<lambda>");
    assert_eq!(cells(&ir, "outer", &generic), none);
    assert_eq!(cells(&ir, &generic, &lambda), none);
    let class = format!("{locals}.Box");
    assert_eq!(cells(&ir, "outer", &class), none);
    assert_eq!(cells(&ir, &class, &format!("{class}.get")), none);
    let plain = format!("{locals}.plain");
    assert_eq!(cells(&ir, "outer", &plain), [pairs(&[("T", "T = T")])]);
    assert_eq!(
        cells(&ir, &plain, &format!("{plain}.<locals>.<lambda>")),
        [pairs(&[("T", "enclosing")])]
    );
}

/// The value an `except` clause compares the exception with, also when no instruction next to the
/// test gives it: a class a local name holds.
#[test]
fn an_except_clause_names_the_value_it_tests() {
    let src = "\
def load(text):
    from json import JSONDecodeError
    try:
        return parse(text)
    except JSONDecodeError as error:
        return error
    except (OSError, ValueError):
        return None
    except:
        raise

def quiet():
    try:
        pass
    except ValueError:
        pass
";
    let ir = dump_ir("ir_except_tests", src, "py315");
    // Nothing in the `try` raises, so no path reaches the clause and no block tests it.
    assert!(function(&ir, "quiet").get("except_tests").is_none());
    let f = function(&ir, "load");
    let tests = f["except_tests"].as_array().unwrap();
    let types: Vec<&Value> = tests.iter().map(|t| &t["types"]).collect();
    let imported = &f["var_names"][types[0].as_u64().unwrap() as usize];
    assert_eq!(imported, "JSONDecodeError");
    assert_eq!(*types[1], insts(f, "AllocBuiltin")[0]["dst"]);
    // The bare clause tests nothing. Each test is what a block branches on.
    assert_eq!(tests.len(), 2, "{tests:?}");
    for test in tests {
        assert!(
            (f["blocks"].as_array().unwrap().iter())
                .any(|b| b["terminator"]["Branch"]["cond"] == test["test"]),
            "{test}"
        );
    }
}
