//! `DATA102` (`merged-json-kinds`) and `DATA103` (`json-falsy-as-absent`) end to end. Each
//! fixture marks the lines it expects a report on with a trailing `# DATA102` or `# DATA103`
//! comment (`heuristic` after it for a report with an open premise): every other line must stay
//! quiet. A code generator's toy project with its two catalog rows, each site kind (displays, `add`,
//! `dict.fromkeys`, subscripts, `append`, `insert` of a value (not of an index), `in`, `==`, `!=`,
//! a project callee, `functools` caches with and without `typed=True` or a size), kind tests on
//! every path and in the same
//! condition, constants and `str` values that never merge, a call heki cannot resolve
//! (`unresolved-call`), truthiness of loaded values and of a callee's parameter, a declared
//! container, and the default run, which computes nothing. What a project function returns keeps
//! its kind in the caller: a sequence built of data values, or a value out of a call heki cannot
//! resolve, whether the function builds it of its own value or of the one it is passed.

mod common;

use common::Project;
use serde_json::Value;

const TOY: &str = r#""""Request 1: Python equality merges a JSON boolean with a JSON number (True == 1 == 1.0, hash(True) == hash(1))."""

import json
from pathlib import Path
from typing import Any, TypeAlias

Scalar: TypeAlias = bool | int | float | str | None


def members(enum: list[Scalar]) -> set[Scalar]:
    return set(enum)  # report: `true` and `1` become one member


def tag_table(tags: list[Scalar], models: list[str]) -> dict[Scalar, str]:
    return dict(zip(tags, models, strict=True))  # report: the model of tag `1` replaces the model of tag `true`


def same_rules(a: tuple[Scalar, ...], b: tuple[Scalar, ...]) -> bool:
    return a == b  # report: `(1,) == (True,)` (dcg #7067)


def is_zero(value: Scalar) -> bool:
    return value == 0  # report: `false` is zero too


def loaded_members(path: Path) -> set[Any]:
    return set(json.loads(path.read_text())["enum"])  # report: a JSON loader's values (zero-config source)


class Schema:
    def __init__(self, raw: dict[str, Any]) -> None:
        self.default: Any = raw.get("default")  # a JSON value source (configured: `Schema.default`)


def write_default(schema: Schema) -> str:
    return f" = {schema.default!r}" if schema.default else ""  # report (1b): `false`, `0`, `""` are written as no default


def key(value: Scalar) -> tuple[str, Scalar]:
    """The project's key function: a bool is keyed under its own kind."""
    return ("bool" if isinstance(value, bool) else "number" if isinstance(value, (int, float)) else "other", value)


def fine_names(names: list[str]) -> set[str]:
    return set(names)  # no report: a str is equal only to a str


def fine_numbers(bounds: list[int | float]) -> set[int | float]:
    return set(bounds)  # no report: 1 and 1.0 are one JSON number


def fine_keyed(enum: list[Scalar]) -> set[tuple[str, Scalar]]:
    return {key(v) for v in enum}  # no report: keyed through the key function (configured as a sanitizer)


def fine_guarded(a: Scalar, b: Scalar) -> bool:
    return isinstance(a, bool) == isinstance(b, bool) and a == b  # no report: the kinds are compared first


def fine_presence(schema: Schema) -> str:
    return "" if schema.default is None else f" = {schema.default!r}"  # no report
"#;

const TOY_ROWS: &str = r#"[project]
name = "repro42"

[tool.heki.lint]
select = ["DATA102", "DATA103"]

[[tool.heki.ecosystem]]
symbol = "pkg.kinds.Schema.default"
data-value = "json"

[[tool.heki.ecosystem]]
symbol = "pkg.kinds.key"
data-key = true

[[tool.heki.ecosystem]]
symbol = "pkg.attrs.Doc.enum"
data-value = "json"
"#;

const ATTRS: &str = r#"from typing import Any


class Doc:
    def __init__(self, raw: dict[str, Any]) -> None:
        self.enum: list[Any] = raw.get("enum", [])


def has_enum(doc: Doc) -> bool:
    return bool(doc.enum)


def enum_members(doc: Doc) -> set[Any]:
    return set(doc.enum)  # DATA102


def typed_truth(v: bool | int) -> bool:
    return not v
"#;

const SITES: &str = r#"import functools
import json
from functools import cache, lru_cache
from typing import Any


def load(path):
    return json.loads(path.read_text())


def displays(path):
    doc = load(path)
    v = doc["const"]
    a = {v}  # DATA102
    b = {v: 1}  # DATA102
    c = dict.fromkeys(doc["enum"])  # DATA102
    return a, b, c


def stores(path, table: dict[Any, str]):
    doc = json.loads(path.read_text())
    seen = set()
    for v in doc["enum"]:
        seen.add(v)  # DATA102
        table[v] = "x"  # DATA102
    return table[doc["const"]], seen  # DATA102


def appended(path):
    out = []
    for v in json.loads(path.read_text()):
        out.append(v)
    return set(out)  # DATA102


def inserted(path):
    out = []
    for v in json.loads(path.read_text()):
        out.insert(0, v)
    return set(out)  # DATA102


def inserted_at(path):
    doc = json.loads(path.read_text())
    out = []
    out.insert(doc["at"], "x")
    return set(out)


def compared(path, name: str):
    v = json.loads(path.read_text())
    if v in (0, 1):  # DATA102
        return 1
    if v in ("a", "b"):
        return 2
    if v == 200:
        return 3
    if v == name:
        return 4
    if v != True:  # DATA102
        return 5
    return 6


def hashes(v):
    return {v}


def passes(path):
    return hashes(json.loads(path.read_text()))  # DATA102


@lru_cache
def cached(v):
    return v


@lru_cache(maxsize=None, typed=True)
def typed_cached(v):
    return v


@lru_cache(maxsize=0)
def uncached(v):
    return v


@functools.cache
def plain_cached(v):
    return v


@cache
def bare_cached(v):
    return v


def calls_caches(path):
    v = json.loads(path.read_text())
    a = cached(v)  # DATA102
    b = typed_cached(v)
    c = uncached(v)
    d = plain_cached(v)  # DATA102
    e = bare_cached(v)  # DATA102
    return a, b, c, d, e


def guarded(path):
    v = json.loads(path.read_text())
    if isinstance(v, bool):
        return None
    return v == 1


def guarded_by_type(path):
    v = json.loads(path.read_text())
    return type(v) is bool or v == 1


def through_unknown(path, transform):
    v = json.loads(path.read_text())
    return {transform(v)}  # DATA102 heuristic


def numbers(values: list[int | float]) -> set[int | float]:
    return set(values)


def truthiness(path):
    v = json.loads(path.read_text())
    if not v:  # DATA103
        return bool(v["flag"])  # DATA103
    if v is None:
        return None
    return v["name"] or "default"  # DATA103


def flag_of(v):
    return "yes" if v else "no"


def passes_flag(path):
    return flag_of(json.loads(path.read_text())["flag"])  # DATA103


def unknown_truth(path, check):
    v = json.loads(path.read_text())
    return 1 if check(v) else 2


class Options:
    flag: bool | int
    flags: list[bool | int]
    name: str | int


def typed_attribute(o: Options):
    return {o.flag}  # DATA102


def typed_sequence_attribute(o: Options):
    return set(o.flags)  # DATA102


def untyped_attribute(o: Options):
    return {o.name}

"#;

const SELECTED: &str =
    "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"DATA102\", \"DATA103\"]\n";

/// The reports a fixture's markers ask for, as `path:line CODE` (with ` heuristic`).
fn marked(rel: &str, src: &str, codes: &[&str]) -> Vec<String> {
    let mut out = Vec::new();
    for (i, line) in src.lines().enumerate() {
        let Some((_, comment)) = line.split_once("# ") else {
            continue;
        };
        let words: Vec<&str> = comment.split_whitespace().collect();
        if let Some(code) = words.first().filter(|c| codes.contains(c)) {
            let open = if words.get(1) == Some(&"heuristic") {
                " heuristic"
            } else {
                ""
            };
            out.push(format!("{rel}:{} {code}{open}", i + 1));
        }
    }
    out
}

/// The `DATA102` / `DATA103` reports of a run as `path:line CODE`, ` heuristic` after a report
/// with an open premise (`heki dump-open-premises`, which also lists every report).
fn found(p: &Project, extra: &[&str]) -> Vec<String> {
    let mut args = vec!["dump-open-premises"];
    args.extend_from_slice(extra);
    args.push(".");
    let (code, stdout, stderr) = p.heki(&args);
    assert_eq!(code, 0, "{stderr}");
    let out: Value = serde_json::from_str(&stdout).unwrap();
    let mut found: Vec<String> = (out["reports"].as_array().unwrap().iter())
        .filter(|r| r["rule"].as_str().is_some_and(|c| c.starts_with("DATA10")))
        .map(|r| {
            let open = r["open_premises"].as_array().unwrap();
            if !open.is_empty() {
                assert_eq!(open[0]["cause"], "unresolved-call", "{r}");
            }
            format!(
                "{}:{} {}{}",
                r["path"].as_str().unwrap(),
                r["line"],
                r["rule"].as_str().unwrap(),
                if open.is_empty() { "" } else { " heuristic" }
            )
        })
        .collect();
    found.sort();
    found
}

fn sorted(mut v: Vec<String>) -> Vec<String> {
    v.sort();
    v
}

#[test]
fn the_toy_reports_its_six_functions_and_none_of_the_fine_ones() {
    let p = Project::new("data102_toy");
    p.write("pyproject.toml", TOY_ROWS)
        .write("pkg/__init__.py", "")
        .write("pkg/kinds.py", TOY)
        .write("pkg/attrs.py", ATTRS);
    let mut want = vec![
        "pkg/kinds.py:11 DATA102".to_owned(), // members
        "pkg/kinds.py:15 DATA102".to_owned(), // tag_table
        "pkg/kinds.py:19 DATA102".to_owned(), // same_rules
        "pkg/kinds.py:23 DATA102".to_owned(), // is_zero
        "pkg/kinds.py:27 DATA102".to_owned(), // loaded_members
        "pkg/kinds.py:36 DATA103".to_owned(), // write_default
    ];
    want.extend(marked("pkg/attrs.py", ATTRS, &["DATA102", "DATA103"]));
    assert_eq!(found(&p, &[]), sorted(want));
}

#[test]
fn without_the_key_row_the_keyed_set_is_reported_by_its_type() {
    let p = Project::new("data102_toy_no_key");
    let rows = TOY_ROWS.replace("symbol = \"pkg.kinds.key\"\ndata-key = true\n", "");
    p.write("pyproject.toml", &rows)
        .write("pkg/__init__.py", "")
        .write("pkg/kinds.py", TOY);
    assert!(found(&p, &[]).contains(&"pkg/kinds.py:53 DATA102".to_owned()));
}

#[test]
fn each_site_kind_and_what_is_not_reported() {
    let p = Project::new("data102_sites");
    p.write("pyproject.toml", SELECTED)
        .write("pkg/__init__.py", "")
        .write("pkg/sites.py", SITES);
    assert_eq!(
        found(&p, &[]),
        sorted(marked("pkg/sites.py", SITES, &["DATA102", "DATA103"]))
    );
    // Each rule alone reports its own lines.
    assert_eq!(
        found(&p, &["--select", "DATA103"]),
        sorted(marked("pkg/sites.py", SITES, &["DATA103"]))
    );
}

#[test]
fn a_default_run_reports_nothing_of_the_pair() {
    let p = Project::new("data102_default");
    p.write("pyproject.toml", "[project]\nname = \"t\"\n")
        .write("pkg/__init__.py", "")
        .write("pkg/sites.py", SITES);
    let (code, stdout, stderr) = p.check(&["--output-format", "json"]);
    assert!(code == 0 || code == 1, "{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    assert!(
        diags
            .iter()
            .all(|d| !d["rule_code"].as_str().unwrap().starts_with("DATA10")),
        "{stdout}"
    );
    // `ALL` runs the pair and withholds its reports, which are heuristic.
    assert!(found(&p, &["--select", "ALL"]).is_empty());
    assert!(!found(&p, &["--select", "ALL", "--heuristic"]).is_empty());
}

/// Values whose kind is fixed at the site: narrowed by a test or a pattern, declared, compared
/// with a module's set of strings, or kept beside their type (also through a helper's return).
/// `isinstance(v, int)` still takes a boolean, a list's items still merge, a float or a boolean
/// still meets the other kind, `""` is falsy, `type(v) is not str` keeps the kinds apart only
/// where it is false, `type(a) is type(b)` only where it is true, and a kind test of a list says
/// nothing of its items.
const NARROWED: &str = r#"import json

VERSION = 1
PRIMITIVE = frozenset({"null", "boolean", "int"})
NAMES = ("null", "boolean")


def version_of(path):
    version = json.loads(path.read_text()).get("version")
    if type(version) is not int or version != VERSION:
        raise ValueError(path)
    return version


def unchanged(path, other):
    value = json.loads(path.read_text())
    if type(value) is not type(other):
        return False
    return value == other


def same_kind(path, other):
    value = json.loads(path.read_text())
    return type(other) is type(value) and value == other


def is_primitive(path):
    match json.loads(path.read_text()):
        case str() as name:
            return name in PRIMITIVE
    return False


def is_name(path):
    data = json.loads(path.read_text())
    if isinstance(data, str):
        return data in NAMES
    return False


def in_constant(path):
    return json.loads(path.read_text()) in PRIMITIVE


def keyed(name: str):
    return {name}


def passes_to_a_str_parameter(path):
    return keyed(json.loads(path.read_text()))


def tag_key(value):
    return (type(value), value)


def same_tag(a, b):
    return tag_key(a) == tag_key(b)


def distinct(path):
    return len({tag_key(v) for v in json.loads(path.read_text())["enum"]})


def matches(path, other):
    return same_tag(json.loads(path.read_text())["const"], other)


def members(path):
    return {(type(v).__name__, v) for v in json.loads(path.read_text())["enum"]}


def is_union(path):
    match json.loads(path.read_text()):
        case [*_] as union:
            return bool(union) and all(isinstance(x, str) for x in union)
        case {"type": _} as schema:
            return bool(schema)
    return False


def is_list(path):
    data = json.loads(path.read_text())
    if isinstance(data, list):
        return bool(data)
    return False


def a_float(path, limit):
    value = json.loads(path.read_text())
    if isinstance(value, float):
        return value == limit  # DATA102
    return False


def blank(path):
    return json.loads(path.read_text()) in (None, "")


def known(path, names: dict[str, str]):
    return json.loads(path.read_text()) in names


def a_bool(path):
    match json.loads(path.read_text()):
        case bool() as flag:
            return flag == 1  # DATA102
    return False


def differs(path, other):
    value = json.loads(path.read_text())
    return type(value) is not type(other)


def logged(path):
    value = json.loads(path.read_text())
    if type(value) is not int:
        print(value)
    return str(value)


def favorite(path):
    flag = json.loads(path.read_text()).get("favorite")
    return bool(flag) if isinstance(flag, bool) else None


def all_flags(path):
    flags = json.loads(path.read_text())
    if type(flags) is not list:
        raise ValueError(path)
    return True in flags  # DATA102


def equivalent(path, expected):
    value = json.loads(path.read_text())
    if type(expected) is type(value) and isinstance(value, str):
        return value.casefold() == expected.casefold()
    return value == expected  # DATA102


def not_a_string(path):
    value = json.loads(path.read_text())
    if type(value) is not str:
        return value == 1  # DATA102
    return False


def an_int(path):
    value = json.loads(path.read_text())
    if isinstance(value, int):
        return value == 1  # DATA102
    return False


def a_list(path, other):
    data = json.loads(path.read_text())
    if isinstance(data, list):
        return data == other  # DATA102
    return False


def a_string(path):
    data = json.loads(path.read_text())
    if isinstance(data, str):
        return "set" if data else "empty"  # DATA103
    return None


def labelled(path):
    return {("value", v) for v in json.loads(path.read_text())["enum"]}  # DATA102


def whole(path):
    data = json.loads(path.read_text())
    if not data:  # DATA103
        return False
    return isinstance(data, dict)
"#;

#[test]
fn a_value_narrowed_declared_or_kept_beside_its_type_is_no_site() {
    let p = Project::new("data102_narrowed");
    p.write("pyproject.toml", SELECTED)
        .write("pkg/__init__.py", "")
        .write("pkg/narrowed.py", NARROWED);
    assert_eq!(
        found(&p, &[]),
        sorted(marked("pkg/narrowed.py", NARROWED, &["DATA102", "DATA103"]))
    );
}

/// Callees whose own JSON or typed value is independent of a parameter: `passes_on` hands its
/// parameter only back, `tests_typed` tests only a typed value of its own, and `returns_typed`
/// returns one. A JSON value passed to them reaches no site through them.
const INDEPENDENT: &str = r#"import json
from typing import TypeAlias

Scalar: TypeAlias = bool | int | str


def load(path):
    with open(path) as fh:
        return json.load(fh)


def keyed(v):
    return {v: 1}


def passes_on(x):
    keyed(load("a.json"))  # DATA102
    return x


def caller(path):
    with open(path) as fh:
        return passes_on(json.load(fh))


class Box:
    value: Scalar


def typed(box: Box):
    return box.value


def tests_typed(x):
    if typed(Box()):
        pass
    return x


def caller_truth(path):
    with open(path) as fh:
        return tests_typed(json.load(fh))


def record(v):
    return v


def returns_typed(x):
    record(x)
    return typed(Box())


def caller_returns(path):
    with open(path) as fh:
        value = returns_typed(json.load(fh))
    if value:
        pass
"#;

#[test]
fn a_callees_own_value_does_not_tie_its_parameters_to_sites() {
    let p = Project::new("data102_independent");
    p.write("pyproject.toml", SELECTED)
        .write("pkg/__init__.py", "")
        .write("pkg/independent.py", INDEPENDENT);
    assert_eq!(
        found(&p, &[]),
        sorted(marked(
            "pkg/independent.py",
            INDEPENDENT,
            &["DATA102", "DATA103"]
        ))
    );
}

const RETURNS: &str = r#"import json


def wrap(text):
    return [json.loads(text)]


def tests_the_list(text):
    if wrap(text):
        return 1
    return 0


def tests_an_item(text):
    for x in wrap(text):
        if x:  # DATA103
            return 1
    return 0


def nested(text):
    return wrap(text)


def tests_a_list_returned_on(text):
    if nested(text):
        return 1
    return 0


def opened(text):
    return mystery(json.loads(text))


def tests_an_opened_value(text):
    if opened(text):
        return 1
    return {opened(text)}  # DATA102 heuristic


def as_list(x):
    return [x]


def tests_a_list_of_the_argument(text):
    if as_list(json.loads(text)):
        return 1
    return 0


def opens(x):
    return mystery(x)


def tests_what_an_unknown_call_makes_of_the_argument(text):
    if opens(json.loads(text)):
        return 1
    return 0


def ident(x):
    return x


def tests_the_argument(text):
    if ident(json.loads(text)):  # DATA103
        return 1
    return 0


def first(xs):
    return xs[0]


def tests_an_item_of_a_list(text):
    if first(wrap(text)):  # DATA103
        return 1
    return 0


def plain(text):
    return json.loads(text)


def tests_a_returned_value(text):
    if plain(text):  # DATA103
        return 1
    return 0


def load_all(lines):
    out = []
    for line in lines:
        out.append(json.loads(line))
    return out


def first_set(xs):
    for x in xs:
        if x:
            return x
    return None


def tests_items_of_a_returned_list(lines):
    return first_set(load_all(lines))  # DATA103


def nonempty(xs):
    return bool(xs)


def tests_a_returned_list_in_a_callee(lines):
    return nonempty(load_all(lines))


def handed_on(xs):
    return first_set(xs)


def tests_items_through_a_helper(lines):
    return handed_on(load_all(lines))  # DATA103


def nonzero(x):
    return bool(x)


def head_flag(xs):
    return nonzero(xs[0])


def tests_the_head_through_a_helper(text):
    return head_flag(wrap(text))  # DATA103
"#;

/// A list of JSON values a callee returns is tested as one by a callee testing the list
/// (`bool(xs)`), and as JSON values by one testing its items, also through another call.
#[test]
fn a_returned_sequence_or_opened_value_keeps_its_kind_in_the_caller() {
    let p = Project::new("data103_returns");
    p.write("pyproject.toml", SELECTED)
        .write("pkg/__init__.py", "")
        .write("pkg/returns.py", RETURNS);
    assert_eq!(
        found(&p, &[]),
        sorted(marked("pkg/returns.py", RETURNS, &["DATA102", "DATA103"]))
    );
}

/// A parameter reaching a site that the function's own JSON value also reaches is reported
/// there, once, and adds nothing for the callers, also when the own value reaches the site as
/// an item of a sequence (`for value in load(...)`) and the parameter reaches it as passed.
const REACHED_ALSO_BY_OWN: &str = r#"import json


def load(path):
    with open(path) as fh:
        return json.load(fh)


def find(message_id):
    for value in load("a.json"):
        if value == message_id:  # DATA102
            return value
    return None


def last_or(default):
    found = default
    for value in load("a.json"):
        found = value
    if found:  # DATA103
        return found
    return None


def caller(path):
    with open(path) as fh:
        message = json.load(fh)
    find(message["id"])
    return last_or(message["flag"])
"#;

#[test]
fn a_parameter_reaching_a_site_of_an_own_item_adds_nothing_for_callers() {
    let p = Project::new("data102_reached_by_own");
    p.write("pyproject.toml", SELECTED)
        .write("pkg/__init__.py", "")
        .write("pkg/reached.py", REACHED_ALSO_BY_OWN);
    assert_eq!(
        found(&p, &[]),
        sorted(marked(
            "pkg/reached.py",
            REACHED_ALSO_BY_OWN,
            &["DATA102", "DATA103"]
        ))
    );
}

/// A comprehension and a generator expression run their code on the value the function iterates,
/// whatever the target: before 3.12 a comprehension is a scope of its own that the function hands
/// the iterable, as a generator expression is in every version. Their sites are reported in place
/// (also in a comprehension nested in another, and over a declared attribute), what one builds of
/// the value is a sequence of JSON values to its readers, and a parameter iterated by one reaches
/// the site for the callers. A display holding the value's type and a value declared `str` are no
/// site there either.
const COMPREHENSIONS: &str = r#"import json
from typing import Any


class Doc:
    def __init__(self, raw: dict[str, Any]) -> None:
        self.enum: list[Any] = raw.get("enum", [])


def setcomp(text):
    return {v for v in json.loads(text)}  # DATA102


def dictcomp(text):
    return {v: 1 for v in json.loads(text)}  # DATA102


def listcomp_eq(text):
    return [v == 1 for v in json.loads(text)]  # DATA102


def filtered(text, wanted):
    return [v for v in json.loads(text) if v == wanted]  # DATA102


def nested_clauses(text):
    return {w for row in json.loads(text) for w in row}  # DATA102


def inner_comprehension(text):
    return [{w for w in row} for row in json.loads(text)]  # DATA102


def built_then_hashed(text):
    return set([v for v in json.loads(text)])  # DATA102


def from_attribute(doc: Doc):
    return {v for v in doc.enum}  # DATA102


def any_equal(text):
    return any(v == 1 for v in json.loads(text))  # DATA102


def truthy(text):
    return [not v for v in json.loads(text)]  # DATA103


def through_param(values):
    return {v for v in values}


def caller(text):
    return through_param(json.loads(text))  # DATA102


def kept_apart(text):
    return {(type(v).__name__, v) for v in json.loads(text)}


def names_only(names: list[str]):
    return {n for n in names}


def compared_with_text(names: list[str]):
    return [n for n in names if n == 1]


def parsed_lines(lines: list[str]):
    return set([json.loads(line) for line in lines])  # DATA102


def first_flag(text):
    return not [v for v in json.loads(text)][0]  # DATA103


def counted(text):
    values = [v for v in json.loads(text)]
    seen = set(values)  # DATA102
    return seen, frozenset(values)  # DATA102
"#;

fn comprehensions_project(name: &str, requires: &str) -> Project {
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        &format!(
            "[project]\nname = \"t\"\nrequires-python = \"{requires}\"\n\n[tool.heki.lint]\nselect = [\"DATA102\", \"DATA103\"]\n\n[[tool.heki.ecosystem]]\nsymbol = \"pkg.comp.Doc.enum\"\ndata-value = \"json\"\n"
        ),
    )
    .write("pkg/__init__.py", "")
    .write("pkg/comp.py", COMPREHENSIONS);
    p
}

#[test]
fn a_site_in_a_comprehension_or_generator_expression_is_reported_in_place_in_every_version() {
    let want = sorted(marked(
        "pkg/comp.py",
        COMPREHENSIONS,
        &["DATA102", "DATA103"],
    ));
    for (name, requires) in [
        ("data102_comprehensions_311", ">=3.11"),
        ("data102_comprehensions_312", ">=3.12"),
    ] {
        let p = comprehensions_project(name, requires);
        assert_eq!(found(&p, &[]), want, "{requires}");
    }
    // A report names the function the comprehension is written in and the value's source, also
    // for what a comprehension builds of it, as the comprehension run in place does.
    let p = comprehensions_project("data102_comprehensions_message", ">=3.11");
    let (_, stdout, stderr) = p.check(&["--output-format", "json"]);
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap_or_else(|_| panic!("{stderr}"));
    for (line, qualname) in [
        (11, "setcomp"),
        (35, "built_then_hashed"),
        (71, "parsed_lines"),
        (80, "counted"),
        (81, "counted"),
    ] {
        let d = (diags.iter())
            .find(|d| d["line"] == line)
            .unwrap_or_else(|| panic!("{stdout}"));
        assert_eq!(d["qualname"], qualname, "{d}");
        assert_eq!(d["target"], "json.loads", "{d}");
        assert!(
            (d["message"].as_str().unwrap())
                .starts_with("a JSON value from `json.loads` is hashed here"),
            "{d}"
        );
    }
}

/// A row on a field holds on an instance the model's other validating class methods build
/// (`model_validate_json`, pydantic 1's `parse_raw`), and on a subclass's instance, unless the
/// subclass declares the field again or stores the attribute itself. A field no row names is no
/// source.
const DECLARED_SUBCLASSES: &str = r#"import json
from typing import Any

from pydantic import BaseModel


class Schema(BaseModel):
    enum: list[Any] = []
    title: str = ""


class Sub(Schema):
    pass


class Narrowed(Schema):
    enum: list[str] = []


def via_json(a: str, b: str) -> bool:
    return Schema.model_validate_json(a).enum == Schema.model_validate_json(b).enum  # DATA102


def via_parse_raw(a: str, b: str) -> bool:
    return Schema.parse_raw(a).enum == Schema.parse_raw(b).enum  # DATA102


def via_validate(a: str, b: str) -> bool:
    return Schema.model_validate(json.loads(a)).enum == Schema.model_validate(json.loads(b)).enum  # DATA102


def via_sub(a: str, b: str) -> bool:
    return Sub.model_validate_json(a).enum == Sub.model_validate_json(b).enum  # DATA102


def via_narrowed(a: str, b: str) -> bool:
    return Narrowed.model_validate_json(a).enum == Narrowed.model_validate_json(b).enum


def titles(a: str, b: str) -> bool:
    return Schema.model_validate_json(a).title == Schema.model_validate_json(b).title


class Doc:
    def __init__(self, raw: dict[str, Any]) -> None:
        self.enum = raw.get("enum", [])


class SubDoc(Doc):
    pass


class OwnDoc(Doc):
    def __init__(self, raw: dict[str, Any]) -> None:
        super().__init__(raw)
        self.enum = ["a"]


def sub_members(doc: SubDoc) -> set[Any]:
    return set(doc.enum)  # DATA102


def own_members(doc: OwnDoc) -> set[Any]:
    return set(doc.enum)
"#;

#[test]
fn a_declared_field_holds_on_validated_instances_and_subclasses() {
    let p = Project::new("data102_declared_subclasses");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"DATA102\", \"DATA103\"]\n\n[[tool.heki.ecosystem]]\nsymbol = \"pkg.m.Schema.enum\"\ndata-value = \"json\"\n\n[[tool.heki.ecosystem]]\nsymbol = \"pkg.m.Doc.enum\"\ndata-value = \"json\"\n",
    )
    .write("pkg/__init__.py", "")
    .write("pkg/m.py", DECLARED_SUBCLASSES);
    assert_eq!(
        found(&p, &[]),
        sorted(marked(
            "pkg/m.py",
            DECLARED_SUBCLASSES,
            &["DATA102", "DATA103"]
        ))
    );
}

/// A generator returns what it yields, held as a list holds its items: a generator function, a
/// generator expression, `yield from`, also through `next()` of one. The `== 1` on
/// `Selector.first` was reported while the model's instance was unknown and is kept now that
/// `model_validate_json` gives the instance. Names and lengths yielded are no JSON values, a
/// display holding the value's class keeps the kinds apart, and two generator expressions of
/// one function, which share one summary, take nothing from each other.
const GENERATORS: &str = r#"import json

from pydantic import BaseModel


def rows_of(rows):
    for r in rows:
        yield r


def via_generator(text):
    return set(rows_of(json.loads(text)))  # DATA102


def via_generator_expression(text):
    return set(v for v in json.loads(text))  # DATA102


def first(rows, field):
    return next((r[field] for r in rows), None)


def via_first(text, field):
    return first(json.loads(text), field) == 1  # DATA102


class Selector(BaseModel):
    field: str

    def first(self, rows):
        return next((r[self.field] for r in rows), None)


def enabled(config, payload):
    selector = Selector.model_validate_json(config)
    return selector.first(json.loads(payload)) == 1  # DATA102


def items_of(text):
    yield from json.loads(text)


def via_yield_from(text):
    return set(items_of(text))  # DATA102


def lines_of(path):
    with open(path) as f:
        for line in f:
            yield json.loads(line)


def unique_lines(path):
    return set(lines_of(path))  # DATA102


def names_of(names: list[str]):
    yield from names


def unique_names(names: list[str]):
    return set(names_of(names))


def lengths(text):
    return set(len(v) for v in json.loads(text))


def kinds(text):
    return set((type(v), v) for v in json.loads(text))


def two_scans(text):
    parts = text.split("/")
    if any(parts[:index] for index in range(3)):
        return None
    return all(isinstance(p, str) for p in json.loads(text))


class Picker(BaseModel):
    field: str

    def values(self, rows):
        active = [r for r in rows if r["active"] is True]
        return [r[self.field] for r in active]

    def first(self, rows):
        primary = next((r[self.field] for r in rows if r["primary"] is True), None)
        if primary is None:
            return next((r[self.field] for r in rows), None)
        return primary


def picked(config, payload):
    picker = Picker.model_validate_json(config)
    return set(picker.values(json.loads(payload)))  # DATA102


def picked_first(config, payload):
    picker = Picker.model_validate_json(config)
    return picker.first(json.loads(payload)) == 1  # DATA102


class Checked(BaseModel):
    field: str

    def values(self, rows):
        if not all(self.field in r for r in rows):
            raise ValueError("missing field")
        return set(r[self.field] for r in rows)


def checked(config, payload):
    picker = Checked.model_validate_json(config)
    return 1 in picker.values(json.loads(payload))  # DATA102


def first_name(names: list[str], text):
    return next((n for n in names if n), json.loads(text)) == 1  # DATA102
"#;

#[test]
fn a_generator_returns_what_it_yields() {
    let want = sorted(marked("pkg/g.py", GENERATORS, &["DATA102", "DATA103"]));
    for (name, requires) in [
        ("data102_generators_311", ">=3.11"),
        ("data102_generators_312", ">=3.12"),
    ] {
        let p = Project::new(name);
        p.write(
            "pyproject.toml",
            &format!(
                "[project]\nname = \"t\"\nrequires-python = \"{requires}\"\n\n[tool.heki.lint]\nselect = [\"DATA102\", \"DATA103\"]\n"
            ),
        )
        .write("pkg/__init__.py", "")
        .write("pkg/g.py", GENERATORS);
        assert_eq!(found(&p, &[]), want, "{requires}");
    }
}

/// Each project of `fixtures` (`(path, source)`) on Python 3.11 and 3.12 gives the reports its
/// markers ask for.
fn reports_as_marked(name: &str, fixtures: &[(&str, &str)]) {
    let mut want = Vec::new();
    for (rel, src) in fixtures {
        want.extend(marked(rel, src, &["DATA102", "DATA103"]));
    }
    let want = sorted(want);
    for requires in ["3.11", "3.12"] {
        let p = Project::new(&format!("{name}_{}", requires.replace('.', "")));
        p.write(
            "pyproject.toml",
            &format!(
                "[project]\nname = \"t\"\nrequires-python = \">={requires}\"\n\n[tool.heki.lint]\nselect = [\"DATA102\", \"DATA103\"]\n"
            ),
        )
        .write("pkg/__init__.py", "");
        for (rel, src) in fixtures {
            p.write(rel, src);
        }
        assert_eq!(found(&p, &[]), want, "{requires}");
    }
}

const POSITIONS: &str = r#"import json


def indexed(text):
    out = {}
    for i, v in enumerate(json.loads(text)):
        out[i] = v
    return out


def by_item(text):
    out = {}
    for i, v in enumerate(json.loads(text)):
        out[v] = i  # DATA102
    return out


def index_set(text):
    return {i for i, v in enumerate(json.loads(text))}


def item_set(text):
    return {v for i, v in enumerate(json.loads(text))}  # DATA102


def by_position(text):
    return dict(enumerate(json.loads(text)))


def by_value(text):
    return dict(zip(json.loads(text), range(3)))  # DATA102


def pair(text):
    return ("chunk", json.loads(text))


def first(text):
    a, b = pair(text)
    return 1 if a else 0


def second(text):
    a, b = pair(text)
    return 1 if b else 0  # DATA103


def pairs(text):
    for v in json.loads(text):
        yield "chunk", v


def chunks(text):
    return [a for a, b in pairs(text) if a]


def chunk_values(text):
    return [b for a, b in pairs(text) if b]  # DATA103


def keys(text):
    return {k for k, v in json.loads(text).items()}


def item_values(text):
    return {v for k, v in json.loads(text).items()}  # DATA102


def zipped(names: list[str], text):
    return {n: v for v, n in zip(json.loads(text), names)}


def zipped_values(names: list[str], text):
    return {v for v, n in zip(json.loads(text), names)}  # DATA102


def retained(values):
    return [index for index, value in enumerate(values) if value is not None]


def intersect(values):
    return [values[index] for index in retained(values)]


def intersected(text):
    return intersect(json.loads(text))


def head(pair):
    a, b = pair
    return 1 if a else 0


def headed(text):
    return head(("chunk", json.loads(text)))


def tail(pair):
    a, b = pair
    return 1 if b else 0


def tailed(text):
    return tail(("chunk", json.loads(text)))  # DATA103


def counts(text):
    rows = [{"name": name, **entry} for name, entry in json.loads(text).items()]
    total = 0
    for row in rows:
        total += row.get("count") or 0  # DATA103
    return total


def fade(clip):
    start = clip.get("fade_in", 0)
    return 1 if start else 0


def faded(text):
    return fade({**json.loads(text), "at": 0})  # DATA103


def recorded(text):
    result = {"ok": True, "data": json.loads(text)}
    return 1 if result.get("ok") else 0


def sliced(text):
    first = list(enumerate(json.loads(text)))[1:][0]
    index = first[0] == 1
    return index, first[1] == 1  # DATA102


def rest(text):
    pair = ("chunk", json.loads(text))
    return pair[1:][0] == 1  # DATA102


def columns(text):
    keys, values = zip(*json.loads(text).items())
    seen = {keys[0]}
    return seen, values[0] == 1  # DATA102


def payload(record):
    return record[1:]


def sliced_on(text):
    value = payload(("event", json.loads(text)))[0]
    return value == 1  # DATA102


def zipped_after(history, text):
    before, after = zip(*history, json.loads(text).items())
    return before[-1][1] == 1  # DATA102


def fifth(text):
    return json.loads(text)[4] == 1  # DATA102


def wide(text):
    for _, _, _, _, value in zip(text, text, text, text, json.loads(text)):
        return value == 1  # DATA102
"#;

/// A tuple keeps the position of a JSON value apart from its other items: the index
/// `enumerate()` pairs with an item, the other item of a pair a function returns, yields, or is
/// handed, and the key `.items()` pairs with a value are no JSON values, also through a
/// comprehension's own scope before 3.12. The item at the value's own position still is one, and
/// so is a value read out of a copy a dict display unpacks (`{"name": name, **entry}`). A dict
/// display keeps no keys apart: `.get()` of one holding a JSON value is none. A slice holds items
/// of what it slices, also returned from a helper, and `zip(*pairs)` gives the column at the
/// value's position as its holder. Past the fourth position an item is any item.
#[test]
fn a_tuple_keeps_the_position_of_a_json_value_apart() {
    reports_as_marked("data102_positions", &[("pkg/pos.py", POSITIONS)]);
}

const LEAVING: &str = r#"import json


def name_of(text) -> str | None:
    value = json.loads(text)
    return value if isinstance(value, str) else None


def checked(text):
    value = json.loads(text)
    if isinstance(value, str):
        return value
    return None


def seen(name):
    return name in {"a": 1}


def tested(name):
    return 1 if name else 0


def use_declared(text):
    return seen(name_of(text))


def use_narrowed(text):
    return {checked(text)}


def use_raw(text):
    return seen(json.loads(text))  # DATA102


def text_passed(text):
    value = json.loads(text)
    if isinstance(value, str):
        return seen(value)
    return None


def number_passed(text):
    value = json.loads(text)
    if isinstance(value, int):
        return seen(value)  # DATA102
    return None


def empty_name(text):
    return tested(checked(text))  # DATA103


def names(text) -> list[str]:
    return list(json.loads(text))


def use_names(text):
    return set(names(text))


def numbers(text) -> list[int]:
    return list(json.loads(text))


def use_numbers(text):
    return set(numbers(text))  # DATA102
"#;

/// A value leaving a function (returned, passed on) where its type, or the declared return type,
/// holds no boolean and no number is not followed to a hashing or equality site. A truthiness
/// test still takes it (`""` reads as absent), and a value of a type admitting a number is still
/// followed.
#[test]
fn a_value_leaving_a_function_as_text_merges_nothing() {
    reports_as_marked("data102_leaving", &[("pkg/leave.py", LEAVING)]);
}
