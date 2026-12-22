//! `MUT114` (`cached-result-mutation`) end to end: its exact claim (the function changes in place
//! the list, dict, or set that a `functools` cache keeps, the same object on every path), one
//! counterexample per premise of that claim, and the reports its other changes give.

mod common;

use common::Project;
use serde_json::{Value, json};

fn diagnostics(p: &Project, args: &[&str]) -> Vec<Value> {
    let mut all = vec!["--output-format", "json"];
    all.extend_from_slice(args);
    let (code, stdout, stderr) = p.check(&all);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    serde_json::from_str(&stdout).unwrap()
}

/// `(line, narrowed)` of every `MUT114` report: whether its message states the exact claim.
fn claims(diags: &[Value]) -> Vec<(u64, bool)> {
    diags
        .iter()
        .filter(|d| d["rule_code"] == "MUT114")
        .map(|d| {
            let message = d["message"].as_str().unwrap();
            (
                d["line"].as_u64().unwrap(),
                message.contains(" changes in place the "),
            )
        })
        .collect()
}

const PRODUCERS: &str = r#"import functools
from functools import cache, lru_cache
from typing import Optional

from caching import cache as project_cache


@lru_cache(maxsize=None)
def entry_points(group, sub=None):
    if sub:
        return {k: v for k, v in [(group, sub)]}
    return {"a": 1}


@cache
def env_for(req: str) -> dict[str, str]:
    return dict(PATH=req)


@lru_cache(maxsize=0)
def nothing_kept(a) -> list:
    return [a]


@lru_cache
def no_key() -> list:
    return [1]


@lru_cache
def maybe(a) -> Optional[dict]:
    return None if a else {}


@lru_cache
def sometimes_none(a):
    if a:
        return [a]
    return None


@lru_cache
def nested(a) -> dict:
    return {"rows": [a]}


def wrapper(a):
    if a:
        return entry_points(a)
    return {}


def own_cache(f):
    return f


@own_cache
def not_functools(a) -> dict:
    return {}


@project_cache
def project_cached(a) -> dict:
    return {}


class Formatter:
    @functools.lru_cache(maxsize=100)
    def parts(self, value: str):
        return value.split("\n")

    @lru_cache
    def per_instance(self) -> list:
        return [1]

    def format(self, value: str):
        translate = self.parts
        lines = translate(value)
        lines[0] = "x"
        self.per_instance().append(1)


def grow(xs):
    xs.append(1)


@functools.lru_cache()
def empty_parens(a) -> dict:
    return {"a": a}
"#;

const USES: &str = r#"from producers import (
    empty_parens,
    entry_points,
    env_for,
    grow,
    maybe,
    nested,
    no_key,
    not_functools,
    nothing_kept,
    project_cached,
    sometimes_none,
    wrapper,
)


def use(c, g):
    eps = entry_points(g)
    eps.pop("cosine")
    env = env_for(g)
    env.update(PATH="x")
    both = entry_points(g) if c else entry_points(c)
    both["z"] = 1
    loop = entry_points(g)
    for i in range(3):
        loop["i"] = i
        loop = loop
    nothing_kept(g).append(1)
    no_key().append(2)
    maybe(g)["k"] = 1
    sometimes_none(g).append(1)
    either = entry_points(g) if c else {}
    either["z"] = 1
    w = wrapper(g)
    w["k"] = 2
    nested(g)["rows"].append(1)
    wrong = entry_points(g)
    wrong.append(1)
    grow(entry_points(g))
    not_functools(g)["k"] = 1
    project_cached(g)["k"] = 1
    empty_parens(g)["k"] = 1
"#;

const CACHING: &str = r#"def cache(f):
    return f
"#;

#[test]
fn mut114_states_its_claim_only_where_every_premise_holds() {
    let p = Project::new("mut114_premises");
    p.write("producers.py", PRODUCERS)
        .write("uses.py", USES)
        .write("caching.py", CACHING);
    // `MUT202` keeps the declared producers: a cached result is no report of its own.
    assert!(diagnostics(&p, &["--select", "MUT202"]).is_empty());
    let diags = diagnostics(&p, &["--select", "MUT114"]);
    let uses: Vec<Value> = diags
        .iter()
        .filter(|d| d["path"] == "uses.py")
        .cloned()
        .collect();
    assert_eq!(
        claims(&uses),
        vec![
            // The exact claim: a dict built on every return, a return annotation, two calls of
            // the same cached function joined, and the value a loop passes around.
            (19, true),
            (21, true),
            (23, true),
            (26, true),
            // Cached: `maxsize=0` keeps nothing.
            (28, false),
            // Keyed: no parameter.
            (29, false),
            // Container kind: `Optional[dict]`, and `None` on one return.
            (30, false),
            (31, false),
            // Same object: another value on one path, a wrapper returning the cached value on
            // one path only, an object below the result.
            (33, false),
            (35, false),
            (36, false),
            // Changed in place: `append` is no method of a dict.
            (38, false),
            // Changed by a helper.
            (39, false),
            // Cached: a project decorator named `cache`, not `functools.cache`.
            (41, false),
            // `lru_cache()` keeps results as the bare decorator does.
            (42, true),
        ],
        "{uses:#?}"
    );
    // A decorator the module defines is no cache: nothing at line 40.
    let at = |line: u64| uses.iter().find(|d| d["line"] == line).unwrap();
    assert_eq!(
        at(19)["message"],
        "`use` changes in place the dict that `entry_points` returned; `entry_points` is cached by `functools.lru_cache`"
    );
    assert_eq!(at(19)["help"], "change a copy (`dict(...)`) instead");
    assert_eq!(
        at(35)["message"],
        "`use` mutates the shared object returned by cached function `producers.entry_points` through `producers.wrapper`"
    );
    // A cached method called through a bound-method alias is the call of the method on its
    // receiver, exact as the direct call is. A method keyed by `self` alone stays heuristic.
    let formatter: Vec<Value> = diags
        .iter()
        .filter(|d| d["path"] == "producers.py")
        .cloned()
        .collect();
    assert_eq!(
        claims(&formatter),
        vec![(79, true), (80, false)],
        "{formatter:#?}"
    );
}

const REGISTRIES: &str = r#"import builtins
import collections
from collections import defaultdict, deque
from functools import cache, lru_cache


@cache
def handlers(event) -> list:
    return []


@lru_cache(maxsize=None)
def commands() -> dict[str, object]:
    return {}


@cache
def names(kind):
    found = set()
    return found


@cache
def groups(kind) -> dict:
    return collections.defaultdict(list)


@cache
def recent(kind):
    return deque()


@cache
def queues(kind, ordered):
    if ordered:
        return []
    rows = list()
    return rows


@cache
def ordered(kind) -> dict:
    return collections.OrderedDict()


@cache
def latest(kind, plain) -> list:
    if plain:
        return builtins.list()
    return collections.deque()


def register(k, v):
    handlers(k).append(v)
    commands()[k] = v
    names(k).add(v)
    groups(k)["a"] = [v]
    recent(k).append(v)
    queues(k, v).append(v)
    through(k).append(v)
    ordered(k)["a"] = v
    latest(k, v).append(v)


def through(k):
    return handlers(k)
"#;

const CACHED_ANSWERS: &str = r#"from collections import defaultdict
from functools import cache


class Seat:
    def __init__(self):
        self.name = "free"


def load():
    return []


@cache
def parts(name: str) -> list:
    return name.split(",")


@cache
def ports(kind) -> list:
    return [1, 2]


@cache
def filled(name) -> list:
    rows = []
    rows.append(name)
    return rows


@cache
def filled_by_alias(name) -> list:
    rows = []
    more = rows
    more.append(name)
    return rows


@cache
def on_one_path(name) -> list:
    if name:
        return [name]
    return []


@cache
def grouped(kind, factory) -> dict:
    return defaultdict(factory)


@cache
def loaded(kind) -> list:
    return load()


@cache
def filled_by_a_closure(name) -> list:
    def add(item):
        rows.append(item)

    rows = []
    add(name)
    return rows


@cache
def seat(name) -> Seat:
    return Seat()


@cache
def bare(name):
    if name:
        return []
    return


@cache
def falls_through(name):
    if name:
        return []


@cache
def fixed(name):
    return [] if name else ()


def change(k, v):
    parts(k).append(v)
    ports(k).append(v)
    filled(k).append(v)
    filled_by_alias(k).append(v)
    on_one_path(k).append(v)
    grouped(k, v)["a"] = v
    loaded(k).append(v)
    filled_by_a_closure(k).append(v)
    seat(k).name = v
    if (rows := bare(k)) is not None:
        rows.append(v)
    if (rows := falls_through(k)) is not None:
        rows.append(v)
    if isinstance(rows := fixed(k), list):
        rows.append(v)
"#;

/// A `functools` cache of new empty containers made from none of the arguments has no use but
/// that its callers fill them, through a function handing one on too: no report, exact or
/// heuristic.
#[test]
fn mut114_leaves_a_cached_registry_to_its_callers() {
    let p = Project::new("mut114_registries");
    p.write("registries.py", REGISTRIES);
    let diags = diagnostics(&p, &["--select", "MUT114"]);
    assert_eq!(claims(&diags), vec![], "{diags:#?}");
}

/// A cached result stays one: computed from the arguments, a display that holds items, an empty
/// container the body fills (also by a second name, or in a nested function), returns on one path
/// only (beside a filled list, `None`, or a tuple), or gets from a function, one a parameter takes
/// part in, and an instance of a class.
#[test]
fn mut114_reports_a_change_of_a_cached_answer() {
    let p = Project::new("mut114_cached_answers");
    p.write("answers.py", CACHED_ANSWERS);
    let diags = diagnostics(&p, &["--select", "MUT114"]);
    assert_eq!(
        claims(&diags),
        vec![
            (90, true),
            (91, true),
            (92, true),
            (93, true),
            (94, true),
            (95, true),
            (96, true),
            (97, true),
            (98, false),
            (100, false),
            (102, false),
            (104, false),
        ],
        "{diags:#?}"
    );
}

/// Under an `if`, a registry beside a definition that computes its result is a cached result.
#[test]
fn mut114_reads_two_definitions_as_a_registry_only_when_both_are() {
    for (name, other, expected) in [
        ("mut114_registry_both", "[]", vec![]),
        ("mut114_registry_one", "[k]", vec![(17, false)]),
    ] {
        let p = Project::new(name);
        p.write(
            "m.py",
            &format!(
                "from functools import cache\n\nFLAG = True\n\nif FLAG:\n\n    @cache\n    def rows(k) -> list:\n        return []\n\nelse:\n\n    @cache\n    def rows(k) -> list:\n        return {other}\n\nrows(1).append(2)\n"
            ),
        );
        let diags = diagnostics(&p, &["--select", "MUT114"]);
        assert_eq!(claims(&diags), expected, "{name}: {diags:#?}");
    }
}

/// A `readonly-returns` contract says that no caller fills what the function returns, so a
/// registry it names keeps its exact report.
#[test]
fn a_declared_registry_reports_under_its_contract() {
    let p = Project::new("mut114_declared_registry");
    p.write(
        "m.py",
        "from functools import cache\n\n\n@cache\ndef rows(k) -> list:\n    return []\n\n\ndef add(k):\n    rows(k).append(1)\n",
    )
    .write(
        "pyproject.toml",
        "[[tool.heki.readonly-returns]]\nname = \"rows\"\nproducers = [\"m.rows\"]\n",
    );
    let diags = diagnostics(&p, &["--select", "MUT114,MUT202"]);
    let found: Vec<_> = (diags.iter())
        .map(|d| (&d["line"], &d["rule_code"], &d["certainty"]))
        .collect();
    assert_eq!(
        found,
        vec![(&json!(10), &json!("MUT202"), &json!("exact"))],
        "{diags:#?}"
    );
}

const KINDS: &str = r#"from functools import lru_cache
from typing import List

FLAG = True


@lru_cache
def tags(a) -> set[str]:
    return {a}


@lru_cache
def names(a) -> List[str]:
    return [a]


@lru_cache
def copied(a):
    x = [a]
    return x


@lru_cache
def joined(a, c):
    x = [a] if c else [c]
    return x


@lru_cache
def built(a):
    return sorted(a)


@lru_cache
def made_set(a):
    return set(a)


@lru_cache
def made_dict(a):
    return dict(a=a)


@lru_cache
def made_list(a):
    return list(a)


@lru_cache
def config(a) -> dict[str, int]:
    return {a: 1}


@lru_cache
def frozen(a):
    return frozenset(a)


@lru_cache
def pair(a):
    return (a,)


@lru_cache
def mixed_kinds(a):
    if a:
        return [a]
    return {a}


@lru_cache
def falls_off(a):
    if a:
        return [a]


@lru_cache
def raises(a):
    raise ValueError(a)


@lru_cache
def maybe_dict(a) -> dict | None:
    return {a: 1}


@lru_cache
def counted(a) -> int:
    return 1


@lru_cache
def either_kind(a, c) -> list[int] | dict[str, int]:
    return [a] if c else {"a": a}


@lru_cache
async def fetched(a) -> list:
    return [a]


@lru_cache
def generated(a):
    yield [a]


if FLAG:

    @lru_cache
    def twice(a) -> list:
        return [a]

else:

    @lru_cache
    def twice(a) -> set:
        return {a}


class Registry:
    @staticmethod
    @lru_cache
    def entries(kind) -> dict:
        return {kind: 1}


def use(g, c):
    t = tags(g)
    t.add("x")
    t2 = tags(g)
    t2 |= {"y"}
    n = names(g)
    n.append("z")
    n2 = names(g)
    n2 += ["w"]
    copied(g).append(1)
    joined(g, c).append(1)
    built(g).append(1)
    made_set(g).add(1)
    made_dict(g)["k"] = 1
    made_list(g).append(1)
    frozen(g).add(1)
    pair(g)[0] = 1
    mixed_kinds(g).append(1)
    falls_off(g).append(1)
    raises(g).append(1)
    maybe_dict(g)["k"] = 1
    counted(g).append(1)
    either_kind(g, c).clear()
    d = config(g)
    d |= {"a": 2}
    twice(g).append(1)
    Registry.entries(g)["k"] = 1
    for x in generated(g):
        x.append(1)
    same([g]).append(1)
    unknown_size(g).append(1)


@lru_cache
def same(a):
    return a


ZERO = 0


@lru_cache(maxsize=ZERO)
def unknown_size(a) -> list:
    return [a]
"#;

#[test]
fn mut114_knows_each_container_kind_by_annotation_or_construction() {
    let p = Project::new("mut114_kinds");
    p.write("kinds.py", KINDS);
    let diags = diagnostics(&p, &["--select", "MUT114"]);
    assert_eq!(
        claims(&diags),
        vec![
            // A set by annotation, its method and `|=`; a list by `typing.List`, its method and
            // `+=`; lists, sets, and dicts built by assignment, phi, `sorted`, `set`, `dict`, and
            // `list`.
            (129, true),
            (131, true),
            (133, true),
            (135, true),
            (136, true),
            (137, true),
            (138, true),
            (139, true),
            (140, true),
            (141, true),
            // A `frozenset`, a tuple, a list on one return and a set on another, a fall through
            // the end (`None`), and no return at all.
            (142, false),
            (143, false),
            (144, false),
            (145, false),
            (146, false),
            // `dict | None` establishes nothing, but every return builds a dict.
            (147, true),
            // An annotation that is no container, and a return built as none.
            (148, false),
            // A union of two container kinds, and returns of both.
            (149, false),
            // `|=` on a dict by annotation.
            (151, true),
            // Two definitions that hand out different kinds.
            (152, false),
            // A static method under the cache.
            (153, true),
            // An item of a generator's value.
            (155, false),
            // A cached function returning its parameter builds nothing.
            (156, false),
            // A `maxsize` heki does not evaluate may be `0`.
            (157, false),
        ],
        "{diags:#?}"
    );
}

const SIZES: &str = r#"import os
from functools import cache, lru_cache

maxsize = int(os.environ.get("CACHE_SIZE", "0"))
OPTIONS = {"maxsize": 0}
TYPED = {"typed": True}


@lru_cache(maxsize)
def positional_name(key: str) -> list[str]:
    return key.split(",")


@lru_cache(
    typed=True,  # a cache of zero entries keeps nothing
    maxsize=0,
)
def commented_zero(key: str) -> list[str]:
    return key.split(",")


@lru_cache(typed=True, **OPTIONS)
def unpacked(key: str) -> list[str]:
    return key.split(",")


@lru_cache(maxsize=128)
def bounded(key: str) -> list[str]:
    return key.split(",")


@lru_cache(maxsize=128, **TYPED)
def bounded_unpacked(key: str) -> list[str]:
    return key.split(",")


@lru_cache(None)
def positional_none(key: str) -> list[str]:
    return key.split(",")


@lru_cache(
    maxsize=1_000,  # one entry per key
)
def commented_size(key: str) -> list[str]:
    return key.split(",")


@lru_cache
def bare(key: str) -> list[str]:
    return key.split(",")


@cache
def kept(key: str) -> list[str]:
    return key.split(",")


def update():
    positional_name("a").append("b")
    commented_zero("a").append("b")
    unpacked("a").append("b")
    bounded("a").append("b")
    bounded_unpacked("a").append("b")
    positional_none("a").append("b")
    commented_size("a").append("b")
    bare("a").append("b")
    kept("a").append("b")
"#;

/// The size of an `lru_cache` is read from its parsed call: by position or keyword, past a
/// comment, and as unknown where an unpacked argument may pass it.
#[test]
fn mut114_reads_the_size_of_a_cache_from_its_parsed_call() {
    let p = Project::new("mut114_sizes");
    p.write("sizes.py", SIZES);
    let diags = diagnostics(&p, &["--select", "MUT114"]);
    assert_eq!(
        claims(&diags),
        vec![
            // A size from configuration given by position, a `maxsize=0` after a comment, and
            // an unpacked dict may each keep nothing.
            (60, false),
            (61, false),
            (62, false),
            // `maxsize=128`, also beside an unpacked dict that cannot pass it again, `None` by
            // position, `1_000` before a comment, the bare `lru_cache`, and `cache` keep results.
            (63, true),
            (64, true),
            (65, true),
            (66, true),
            (67, true),
            (68, true),
        ],
        "{diags:#?}"
    );
}

/// Under R2 a cached function annotated `-> list` may hand out an instance of a project subclass
/// of `list`; when a project subclass overrides the changing method or operator (`sort`,
/// `setdefault`, `__ior__`), the change may change nothing, so the report states no exact claim.
/// The cached functions hand out the builtin on some paths: a call that runs the override on
/// every path is read through it.
#[test]
fn mut114_leaves_open_a_project_subclass_overriding_the_change() {
    for (name, subclass, producer, change) in [
        (
            "list_sort",
            "class Frozen(list):\n    def sort(self, *args, **kwargs):\n        pass\n",
            "@lru_cache(maxsize=8)\ndef get(name) -> list:\n    return Frozen([name, \"id\"]) if name else [name]\n",
            "    result.sort()\n",
        ),
        (
            "dict_setdefault",
            "class FrozenDict(dict):\n    def setdefault(self, key, default=None):\n        pass\n",
            "@cache\ndef get(name) -> dict[str, object]:\n    return FrozenDict(dict(name=name)) if name else {}\n",
            "    result.setdefault(\"x\", 1)\n",
        ),
        (
            "set_ior",
            "class FrozenSet(set):\n    def __ior__(self, other):\n        pass\n",
            "@lru_cache\ndef get(name) -> set[str]:\n    return FrozenSet({name, \"id\"})\n",
            "    result |= {\"x\"}\n",
        ),
        // A base of the subclass outside `list` (a mixin) defines the method.
        (
            "list_mixin",
            "class NoSort:\n    def sort(self, *args, **kwargs):\n        pass\n\n\nclass Mixed(NoSort, list):\n    pass\n",
            "@lru_cache\ndef get(name) -> list:\n    return Mixed([name]) if name else [name]\n",
            "    result.sort()\n",
        ),
        // A metaclass may install the method when it creates the subclass.
        (
            "list_metaclass",
            "class Meta(type):\n    pass\n\n\nclass Made(list, metaclass=Meta):\n    pass\n",
            "@lru_cache\ndef get(name) -> list:\n    return Made([name])\n",
            "    result.sort()\n",
        ),
        // `__getattribute__` decides what `result.sort` is.
        (
            "list_getattribute",
            "class Lazy(list):\n    def __getattribute__(self, name):\n        return object.__getattribute__(self, name)\n",
            "@lru_cache\ndef get(name) -> list:\n    return Lazy([name])\n",
            "    result.sort()\n",
        ),
    ] {
        let p = Project::new(&format!("mut114_override_{name}"));
        let source = format!(
            "from functools import cache, lru_cache\n\n\n{subclass}\n\n{producer}\n\ndef use(name):\n    result = get(name)\n{change}"
        );
        p.write("m.py", &source);
        let diags = diagnostics(&p, &["--select", "MUT114"]);
        // The change is the last line.
        let line = source.lines().count() as u64;
        assert_eq!(claims(&diags), vec![(line, false)], "{name}: {diags:#?}");
        assert_eq!(diags[0]["certainty"], "heuristic", "{name}");
    }
}

/// A class a call makes, or one of a function whose base is a parameter, replaces the cached
/// method as a class of a `class` statement does: the method called on `self` may hand out a
/// list no cache holds.
#[test]
fn mut114_leaves_open_a_method_a_made_class_replaces() {
    const STORE: &str = "import types\nfrom functools import cache\n\n\nclass Store:\n    @cache\n    def rows(self, key):\n        return [key]\n\n    def export(self):\n        self.rows(1).append(2)\n\n\nclass Live:\n    def rows(self, key):\n        return [key]\n\n\n";
    for (name, exact, code) in [
        ("mixin", false, "T = type(\"T\", (Live, Store), {})\n"),
        (
            "display",
            false,
            "T = type(\"T\", (Store,), {\"rows\": lambda self, key: [key]})\n",
        ),
        (
            "factory",
            false,
            "def make(base):\n    return type(\"T\", (Live, base), {})\n",
        ),
        (
            "statement",
            false,
            "def make(base):\n    class T(Live, base):\n        pass\n\n    return T\n",
        ),
        (
            "new_class",
            false,
            "T = types.new_class(\"T\", (Live, Store))\n",
        ),
        (
            "other_name",
            true,
            "T = type(\"T\", (Store,), {\"label\": 1})\n",
        ),
        ("library", true, "T = type(\"T\", (Exception,), {})\n"),
    ] {
        let p = Project::new(&format!("mut114_made_class_{name}"));
        p.write("m.py", &format!("{STORE}{code}"));
        let diags = diagnostics(&p, &["--select", "MUT114"]);
        assert_eq!(claims(&diags), vec![(11, exact)], "{name}: {diags:#?}");
    }
}

/// A base a star import may bind is one heki names no class for: the method the made class takes
/// off `Store` may run on an object whose `_rows` is another. Without a star import a name the
/// module does not bind is a builtin.
#[test]
fn mut114_leaves_open_a_base_a_star_import_may_bind() {
    const STORE: &str = "from functools import cache\n\n\nclass Store:\n    @cache\n    def _rows(self, key):\n        return [key]\n\n    def export(self):\n        self._rows(1).append(2)\n\n\n";
    const LIVE: &str = "class Live:\n    def _rows(self, key):\n        return [key]\n";
    for (name, exact, import, bases) in [
        ("star", false, "from mixins import *\n", "Live, Store"),
        ("named", false, "from mixins import Live\n", "Live, Store"),
        ("builtin", true, "", "Store, ResourceWarning"),
    ] {
        let p = Project::new(&format!("mut114_made_class_base_{name}"));
        p.write("mixins.py", LIVE);
        let made = format!("T = type(\"T\", ({bases}), {{\"export\": Store.export}})\n");
        p.write("m.py", &format!("{STORE}{import}{made}"));
        let diags = diagnostics(&p, &["--select", "MUT114"]);
        assert_eq!(claims(&diags), vec![(10, exact)], "{name}: {diags:#?}");
    }
}

/// A base from a library of a project subclass of `list` may define `sort`, while
/// `typing.Generic` defines no list method: only the first leaves the claim open.
#[test]
fn mut114_leaves_open_a_subclass_with_a_library_base() {
    for (name, subclass, exact) in [
        (
            "library",
            "from vendor_mixins import NoSort\n\n\nclass Mixed(NoSort, list):\n    pass\n",
            false,
        ),
        (
            "generic",
            "from typing import Generic, TypeVar\n\nT = TypeVar(\"T\")\n\n\nclass Mixed(list, Generic[T]):\n    pass\n",
            true,
        ),
    ] {
        let p = Project::new(&format!("mut114_base_{name}"));
        let source = format!(
            "from functools import lru_cache\n\n\n{subclass}\n\n@lru_cache\ndef get(name) -> list:\n    return Mixed([name]) if name else [name]\n\n\ndef use(name):\n    result = get(name)\n    result.sort()\n"
        );
        p.write("m.py", &source);
        let diags = diagnostics(&p, &["--select", "MUT114"]);
        let line = source.lines().count() as u64;
        assert_eq!(claims(&diags), vec![(line, exact)], "{name}: {diags:#?}");
    }
}

/// `__getattribute__` does not decide the method an operator calls (`result += [...]` calls
/// `list.__iadd__` directly), and a list the cached function builds itself is no subclass's, so
/// its `append` and item delete stay the builtin's.
#[test]
fn mut114_keeps_operators_and_built_lists_exact_beside_overrides() {
    let p = Project::new("mut114_operators_and_built");
    p.write(
        "m.py",
        r#"from functools import lru_cache


class Lazy(list):
    def __getattribute__(self, name):
        return object.__getattribute__(self, name)

    def append(self, item):
        pass


@lru_cache
def annotated(name) -> list:
    return Lazy([name])


@lru_cache
def built(name):
    return [name, "id"]


def use(name):
    result = annotated(name)
    result += ["x"]
    fields = built(name)
    fields.append("extra")
    del fields[0]
"#,
    );
    let diags = diagnostics(&p, &["--select", "MUT114"]);
    assert_eq!(
        claims(&diags),
        vec![(24, true), (26, true), (27, true)],
        "{diags:#?}"
    );
}

const HAND_MEMOS: &str = r#"import copy
import shelve
from abc import abstractmethod
from typing import Any

_CACHE = {}
_BY_NAME = {}
_MEMO = {}


def logged(fn):
    return fn


def build(key):
    return {"name": key}


class Session:
    def __init__(self, key):
        self.key = key
        self.closed = False


class Configs:
    _class_cache: dict = {}

    def __init__(self):
        self._cache = {}
        self._lists_cache = {}
        self._by_name = {}
        self._bucket_cache = {}
        self._results_cache = {}
        self._memo = None
        self._shelf_cache = shelve.open("memo")
        self._sessions = {}
        self._session_cache = {}

    def get(self, key):
        if key in self._cache:
            return self._cache[key]
        value = {"name": key}
        self._cache[key] = value
        return value

    def annotated(self, key) -> dict[str, Any]:
        if key in self._cache:
            return self._cache[key]
        value = {"name": key}
        self._cache[key] = value
        return value

    def filled_first(self, key) -> dict:
        if key not in self._cache:
            self._cache[key] = build(key)
        return self._cache[key]

    def defaulted(self, key) -> list:
        return self._lists_cache.setdefault(key, [key])

    def looked_up(self, key) -> dict:
        if (found := self._cache.get(key)) is None:
            found = self._cache[key] = build(key)
        return found

    def lazily(self, key) -> dict:
        if self._memo is None:
            self._memo = {}
        if key not in self._memo:
            self._memo[key] = build(key)
        return self._memo[key]

    @classmethod
    def of_class(cls, key) -> dict:
        if key not in cls._class_cache:
            cls._class_cache[key] = build(key)
        return cls._class_cache[key]

    @staticmethod
    def by_class_name(key) -> dict:
        if Configs._class_cache and key in Configs._class_cache:
            return Configs._class_cache[key]
        value = build(key)
        Configs._class_cache[key] = value
        return value

    def named(self, key) -> dict:
        if key not in self._by_name:
            self._by_name[key] = build(key)
        return self._by_name[key]

    def sometimes(self, key) -> dict:
        if not key:
            return {}
        if key not in self._cache:
            self._cache[key] = build(key)
        return self._cache[key]

    def or_default(self, key) -> dict:
        if key in self._cache:
            return self._cache.get(key, {})
        self._cache[key] = build(key)
        return self._cache[key]

    def deep_copied(self, key) -> dict:
        if key not in self._results_cache:
            self._results_cache[key] = build(key)
        return copy.deepcopy(self._results_cache[key])

    def copied(self, key) -> dict:
        if key not in self._results_cache:
            self._results_cache[key] = build(key)
        return dict(self._results_cache[key])

    def constant_key(self, key) -> dict:
        if "all" not in self._cache:
            self._cache["all"] = build(key)
        return self._cache["all"]

    def per_call(self, key) -> dict:
        self._results_cache = {}
        if key not in self._results_cache:
            self._results_cache[key] = build(key)
        return self._results_cache[key]

    def bucket(self, key) -> list:
        if key not in self._bucket_cache:
            self._bucket_cache[key] = []
        return self._bucket_cache[key]

    def stored(self, key) -> dict:
        self._results_cache[key] = build(key)
        return self._results_cache[key]

    @logged
    def decorated(self, key) -> dict:
        if key not in self._cache:
            self._cache[key] = build(key)
        return self._cache[key]

    def evicting(self, key) -> dict:
        if len(self._cache) > 100:
            self._cache.clear()
        if key not in self._cache:
            self._cache[key] = build(key)
        return self._cache[key]

    @abstractmethod
    def abstract(self, key) -> dict:
        if key not in self._cache:
            self._cache[key] = build(key)
        return self._cache[key]

    def maybe_none(self, key) -> dict:
        if key is None:
            return
        if key not in self._cache:
            self._cache[key] = build(key)
        return self._cache[key]

    def shelved(self, key) -> dict:
        if key not in self._shelf_cache:
            self._shelf_cache[key] = build(key)
        return self._shelf_cache[key]

    def session(self, key):
        if key not in self._sessions:
            self._sessions[key] = Session(key)
        return self._sessions[key]

    def session_of(self, key):
        if key not in self._session_cache:
            self._session_cache[key] = Session(key)
        return self._session_cache[key]


def module_level(key) -> dict:
    if key not in _CACHE:
        _CACHE[key] = build(key)
    return _CACHE[key]


def registry(key) -> dict:
    if key not in _BY_NAME:
        _BY_NAME[key] = build(key)
    return _BY_NAME[key]


def handed_on(c: Configs, key):
    return c.annotated(key)


def fresh_global(key) -> dict:
    global _MEMO
    _MEMO = {}
    if key not in _MEMO:
        _MEMO[key] = build(key)
    return _MEMO[key]
"#;

const MEMO_USES: &str = r#"from memos import Configs, fresh_global, handed_on, module_level, registry


def tune(c: Configs, k):
    cfg = c.get(k)
    cfg["x"] = 1
    c.annotated(k)["x"] = 1
    c.filled_first(k)["x"] = 1
    c.defaulted(k).append(1)
    c.looked_up(k)["x"] = 1
    c.lazily(k)["x"] = 1
    Configs.of_class(k)["x"] = 1
    Configs.by_class_name(k)["x"] = 1
    module_level(k)["x"] = 1
    c.named(k)["x"] = 1
    registry(k)["x"] = 1
    c.sometimes(k)["x"] = 1
    c.or_default(k)["x"] = 1
    handed_on(c, k)["x"] = 1
    c.annotated(k)["rows"].append(1)
    c.deep_copied(k)["x"] = 1
    c.copied(k)["x"] = 1
    c.constant_key(k)["x"] = 1
    c.per_call(k)["x"] = 1
    c.bucket(k).append(1)
    c.stored(k)["x"] = 1
    c.decorated(k)["x"] = 1
    c.evicting(k)["x"] = 1
    c.abstract(k)["x"] = 1
    c.maybe_none(k)["x"] = 1
    fresh_global(k)["x"] = 1
    c.shelved(k)["x"] = 1
    c.session(k).closed = True
    c.session_of(k).closed = True
"#;

/// A function that fills a container outliving the call (an attribute of `self` or of the
/// class, a module global) and named as a cache or memo under a key from its arguments, and
/// returns what the container keeps there, is a cache as a `functools` one is: `if k in c:
/// return c[k]` / `c[k] = v; return v`, `if k not in c: c[k] = v` / `return c[k]`,
/// `setdefault`, `.get(k)` then a fill. A container of the same shape without such a name is a
/// registry (a pool, a get-or-create of handles) whose objects the callers are meant to change.
/// The exact claim needs every return to hand out the kept object, a builtin dict, and a return
/// annotation naming the kind; a copy, a key not from the arguments, a container made per call
/// (also a module global the function rebinds), a registry slot built from none of the
/// arguments, a store a call never finds kept, and a decorator heki does not know make no cache.
#[test]
fn mut114_takes_a_memo_the_function_fills_itself_as_a_cache() {
    let p = Project::new("mut114_hand_memos");
    p.write("memos.py", HAND_MEMOS).write("uses.py", MEMO_USES);
    let diags = diagnostics(&p, &["--select", "MUT114"]);
    assert_eq!(
        claims(&diags),
        vec![
            // No return annotation: the value a call finding its key kept returns was stored by
            // an earlier call or by other code.
            (6, false),
            // Each form, of an instance's and of a module's memo.
            (7, true),
            (8, true),
            (9, true),
            (10, true),
            // A memo made lazily: `__init__` stores `None`, which binds no type, and only the
            // memo function stores a dict, so the container every return reads is a builtin dict.
            (11, true),
            // A class's memo through `cls` and through the class: heki does not type the
            // container a builtin dict there.
            (12, false),
            (13, false),
            (14, true),
            // A return of a new dict on one path, a `.get` default, a wrapper, and an object
            // below the result. Lines 15 and 16 fill a container not named as a cache or memo.
            (17, false),
            (18, false),
            (19, false),
            (20, false),
            // Clearing the memo leaves what it keeps a cached result.
            (28, true),
            // A decorator a cache may not stand beside, and a return of `None`.
            (29, false),
            (30, false),
            // A mapping that is no builtin dict: a shelf stores a copy and reads a new object.
            (32, false),
            // A get-or-create of a class instance: a memo by its name (line 34), a registry of
            // sessions without one (line 33).
            (34, false),
        ],
        "{diags:#?}"
    );
    let at = |line: u64| diags.iter().find(|d| d["line"] == line).unwrap();
    assert_eq!(
        at(6)["message"],
        "`tune` mutates the shared object returned by cached function `memos.Configs.get`"
    );
    assert_eq!(
        at(7)["message"],
        "`tune` changes in place the dict that `Configs.annotated` returned; `Configs.annotated` keeps it in `self._cache`"
    );
    assert_eq!(at(7)["help"], "change a copy (`dict(...)`) instead");
    assert_eq!(
        at(13)["message"],
        "`tune` mutates the shared object returned by cached function `memos.Configs.by_class_name`"
    );
    assert_eq!(
        at(14)["message"],
        "`tune` changes in place the dict that `module_level` returned; `module_level` keeps it in `_CACHE`"
    );
    // The exact claims are the exact reports a default run shows; the others are heuristic.
    let exact: Vec<u64> = diagnostics(&p, &[])
        .iter()
        .filter(|d| d["rule_code"] == "MUT114" && d["certainty"] == "exact")
        .map(|d| d["line"].as_u64().unwrap())
        .collect();
    assert_eq!(exact, vec![7, 8, 9, 10, 11, 14, 28]);
}

/// A memo that `__init__` leaves `None` and the first call makes a dict is a builtin dict only
/// while every store binds one: a shelf that another method of the class or of a subclass
/// stores there reads a new object on each lookup, so the claim stays heuristic.
#[test]
fn mut114_leaves_a_lazily_made_memo_heuristic_where_another_method_stores_no_dict() {
    let reopen = "\n    def reopen(self):\n        self._memo = shelve.open(\"memo\")\n";
    let in_class = HAND_MEMOS.replace("\n    def lazily(", &format!("{reopen}\n    def lazily("));
    assert_ne!(in_class, HAND_MEMOS);
    let subclass =
        format!("import shelve\n\nfrom memos import Configs\n\n\nclass Reopened(Configs):{reopen}");
    for (name, memos, extra) in [
        ("mut114_memo_in_class", in_class.as_str(), None),
        ("mut114_memo_in_sub", HAND_MEMOS, Some(subclass.as_str())),
    ] {
        let p = Project::new(name);
        p.write("memos.py", memos).write("uses.py", MEMO_USES);
        if let Some(extra) = extra {
            p.write("reopened.py", extra);
        }
        let diags = diagnostics(&p, &["--select", "MUT114"]);
        let lazily = claims(&diags).into_iter().find(|(line, _)| *line == 11);
        assert_eq!(lazily, Some((11, false)), "{name}: {diags:#?}");
    }
}

/// A memo function named as a `readonly-returns` producer reports under the contract, as before
/// heki took such a memo for a cache.
#[test]
fn mut114_leaves_a_declared_memo_producer_to_its_contract() {
    let p = Project::new("mut114_declared_memo");
    p.write("memos.py", HAND_MEMOS)
        .write("uses.py", MEMO_USES)
        .write(
            "pyproject.toml",
            "[[tool.heki.readonly-returns]]\nname = \"configs\"\nproducers = [\"memos.Configs.annotated\"]\ndeep = true\n",
        );
    let diags = diagnostics(&p, &["--select", "MUT114,MUT202"]);
    let rule_at = |line: u64| {
        let d = diags.iter().find(|d| d["line"] == line).unwrap();
        d["rule_code"].as_str().unwrap().to_owned()
    };
    for line in [7, 19, 20] {
        assert_eq!(rule_at(line), "MUT202", "{diags:#?}");
    }
    assert_eq!(rule_at(8), "MUT114");
}

const DECLARED_CACHES: &str = r#"import functools
from functools import cache, lru_cache

_MEMO: dict[str, dict[str, list[str]]] = {}


@functools.lru_cache
def settings() -> dict[str, str]:
    return {"currency": "EUR"}


@lru_cache(maxsize=None)
def by_name(name: str) -> dict[str, list[str]]:
    return {name: []}


@cache
def deep_by_name(name: str) -> dict[str, list[str]]:
    return {name: []}


def memo(key: str) -> dict[str, list[str]]:
    if key in _MEMO:
        return _MEMO[key]
    value: dict[str, list[str]] = {key: []}
    _MEMO[key] = value
    return value


class Tables:
    @classmethod
    @functools.lru_cache
    def rows(cls, n: int) -> list[int]:
        return [n]


def wrapped() -> dict[str, str]:
    return settings()
"#;

const DECLARED_CACHE_USES: &str = r#"from caches import Tables, by_name, deep_by_name, memo, settings, wrapped


def set_currency(code: str) -> None:
    settings()["currency"] = code


def add_name(name: str) -> None:
    by_name(name)["other"] = []


def add_below(name: str) -> None:
    by_name(name)[name].append("x")


def add_deep_below(name: str) -> None:
    deep_by_name(name)[name].append("x")


def add_memo_below(key: str) -> None:
    memo(key)[key].append("x")


def add_row() -> None:
    Tables.rows(1).append(2)


def through_wrapper() -> None:
    wrapped()["currency"] = "USD"
"#;

/// A cached function named as a `readonly-returns` producer, whatever caches it, reports under
/// the contract, as a memo function does. A change below its result that a contract without
/// `deep` leaves out stays `MUT114`'s.
#[test]
fn a_declared_cached_producer_reports_under_its_contract() {
    let p = Project::new("mut114_declared_cache");
    p.write("caches.py", DECLARED_CACHES)
        .write("uses.py", DECLARED_CACHE_USES)
        .write(
            "pyproject.toml",
            "[[tool.heki.readonly-returns]]\nname = \"shallow\"\nproducers = [\"caches.settings\", \"caches.by_name\", \"caches.memo\", \"caches.Tables.rows\"]\n\n[[tool.heki.readonly-returns]]\nname = \"deep\"\nproducers = [\"caches.deep_by_name\"]\ndeep = true\n",
        );
    let rules = |args: &[&str]| -> Vec<(u64, String)> {
        (diagnostics(&p, args).iter())
            .map(|d| {
                (
                    d["line"].as_u64().unwrap(),
                    d["rule_code"].as_str().unwrap().to_owned(),
                )
            })
            .collect()
    };
    let at = |line: u64, rule: &str| (line, rule.to_owned());
    let expected = vec![
        at(5, "MUT202"),
        at(9, "MUT202"),
        at(13, "MUT114"),
        at(17, "MUT202"),
        at(21, "MUT114"),
        at(25, "MUT202"),
        at(29, "MUT202"),
    ];
    assert_eq!(rules(&["--select", "MUT114,MUT202"]), expected);
    // A contract that fails the run makes the report an error in a run with no option.
    let (code, stdout, _) = p.heki(&["check", "--output-format", "concise"]);
    assert_eq!(code, 1, "{stdout}");
    assert!(
        stdout.contains(
            "uses.py:5:5: MUT202 [error, heuristic] `set_currency` mutates the shared object returned by read-only producer `caches.settings`"
        ),
        "{stdout}"
    );
}

const TAKEN_CACHES: &str = r#"import functools

_MEMO: dict[str, dict[str, list[str]]] = {}


@functools.lru_cache(maxsize=None)
def load_shallow(name: str) -> dict[str, list[str]]:
    return {name: []}


@functools.lru_cache(maxsize=None)
def load_deep(name: str) -> dict[str, list[str]]:
    return {name: []}


def memo_shallow(key: str) -> dict[str, list[str]]:
    if key in _MEMO:
        return _MEMO[key]
    value: dict[str, list[str]] = {key: []}
    _MEMO[key] = value
    return value
"#;

const TAKEN_USES: &str = r#"from app.settings import load_deep, load_shallow, memo_shallow


def top_shallow() -> None:
    load_shallow("a")["b"] = []


def below_shallow() -> None:
    load_shallow("a")["a"].append("x")


def top_deep() -> None:
    load_deep("a")["b"] = []


def below_deep() -> None:
    load_deep("a")["a"].append("x")


def below_memo() -> None:
    memo_shallow("a")["a"].append("x")


def top_memo() -> None:
    memo_shallow("a")["b"] = []
"#;

/// A contract naming a cached or memo function takes `MUT114`'s report of a change of what it
/// returns only where `MUT202` runs on the file, and then with that report's tier, severity, and
/// failing of the run, also under `fail = false`: adding a contract weakens and drops nothing
/// the default rule reports. Where `MUT202` does not run (not selected, ignored, ignored for the
/// file), `MUT114` reports as with no contract.
#[test]
fn a_contract_takes_a_cached_report_only_where_it_runs_and_as_strong() {
    let p = Project::new("mut114_taken_by_contract");
    let config = |lint: &str, deep_fail: &str| {
        format!(
            "[project]\nname = \"app\"\n{lint}\n[[tool.heki.readonly-returns]]\nname = \"shallow\"\nfail = false\nproducers = [\"app.settings.load_shallow\", \"app.settings.memo_shallow\"]\n\n[[tool.heki.readonly-returns]]\nname = \"deep\"\nproducers = [\"app.settings.load_deep\"]\ndeep = true\n{deep_fail}"
        )
    };
    p.write("app/__init__.py", "")
        .write("app/settings.py", TAKEN_CACHES)
        .write("app/use.py", TAKEN_USES)
        .write("pyproject.toml", &config("", ""));
    let found = |args: &[&str]| -> Vec<(u64, String, String, String)> {
        (diagnostics(&p, args).iter())
            .map(|d| {
                let text = |k: &str| d[k].as_str().unwrap().to_owned();
                let line = d["line"].as_u64().unwrap();
                (line, text("rule_code"), text("certainty"), text("severity"))
            })
            .collect()
    };
    let r = |line: u64, rule: &str, certainty: &str, severity: &str| {
        (
            line,
            rule.to_owned(),
            certainty.to_owned(),
            severity.to_owned(),
        )
    };
    // As with no contract.
    let default_rule = vec![
        r(5, "MUT114", "exact", "error"),
        r(9, "MUT114", "heuristic", "warning"),
        r(13, "MUT114", "exact", "error"),
        r(17, "MUT114", "heuristic", "warning"),
        r(21, "MUT114", "heuristic", "warning"),
        r(25, "MUT114", "exact", "error"),
    ];
    assert_eq!(
        found(&["--select", "MUT114,MUT202"]),
        vec![
            r(5, "MUT202", "exact", "error"),
            r(9, "MUT114", "heuristic", "warning"),
            r(13, "MUT202", "exact", "error"),
            r(17, "MUT202", "heuristic", "error"),
            r(21, "MUT114", "heuristic", "warning"),
            r(25, "MUT202", "exact", "error"),
        ]
    );
    assert_eq!(found(&["--select", "MUT114"]), default_rule);
    assert_eq!(
        found(&["--select", "MUT114,MUT202", "--ignore", "MUT202"]),
        default_rule
    );
    // Without `MUT114`, the contract's report is its own.
    assert_eq!(
        found(&["--select", "MUT202"]),
        vec![
            r(5, "MUT202", "heuristic", "warning"),
            r(13, "MUT202", "heuristic", "error"),
            r(17, "MUT202", "heuristic", "error"),
            r(25, "MUT202", "heuristic", "warning"),
        ]
    );
    // A run with no option fails on the exact error `fail = false` does not take away.
    let (code, stdout, _) = p.heki(&["check", "--output-format", "concise"]);
    assert_eq!(code, 1, "{stdout}");
    assert!(
        stdout.contains("app/use.py:5:5: MUT202 [error] `top_shallow`"),
        "{stdout}"
    );
    p.write(
        "pyproject.toml",
        &config(
            "\n[tool.heki.lint]\nper-file-ignores = { \"app/use.py\" = [\"MUT202\"] }\n",
            "",
        ),
    );
    assert_eq!(found(&["--select", "MUT114,MUT202"]), default_rule);
    // `lint.fail` naming `MUT114` makes the heuristic report the contract takes fail the run.
    for (lint, severity) in [
        ("", "warning"),
        ("\n[tool.heki.lint]\nfail = [\"MUT114\"]\n", "error"),
    ] {
        p.write("pyproject.toml", &config(lint, "fail = false\n"));
        let below_deep = found(&["--select", "MUT114,MUT202"])
            .into_iter()
            .find(|d| d.0 == 17);
        assert_eq!(below_deep, Some(r(17, "MUT202", "heuristic", severity)));
    }
}

/// A comment suppressing the contract's report of a change of what a cached function returned
/// shows the `MUT114` report it took the place of, as with no contract, unless it suppresses
/// `MUT114` too. The comment counts as used, and `--report-suppressed` lists the contract's
/// report it hid.
#[test]
fn a_comment_suppressing_the_contract_report_shows_the_cached_report() {
    let p = Project::new("mut114_taken_suppressed");
    p.write("app/__init__.py", "")
        .write("app/settings.py", TAKEN_CACHES)
        .write(
            "pyproject.toml",
            "[project]\nname = \"app\"\n\n[tool.heki.lint]\nreport-unused-suppressions = true\n\n[[tool.heki.readonly-returns]]\nname = \"shallow\"\nfail = false\nproducers = [\"app.settings.load_shallow\"]\n",
        );
    let top = "    load_shallow(\"a\")[\"b\"] = []\n";
    // The last: the contract's report stands, and the comment hides nothing it shows.
    for (comment, shown, unused) in [
        (
            "  # heki: ignore[MUT202]",
            Some(("MUT114", "exact", "error")),
            false,
        ),
        ("  # heki: ignore[MUT202, MUT114]", None, false),
        (
            "  # heki: ignore[MUT114]",
            Some(("MUT202", "exact", "error")),
            true,
        ),
    ] {
        let uses = TAKEN_USES.replacen(top, &format!("{}{comment}\n", top.trim_end()), 1);
        assert_ne!(uses, TAKEN_USES);
        p.write("app/use.py", &uses);
        let diags = diagnostics(&p, &["--select", "MUT114,MUT202"]);
        let at_top: Vec<(&str, &str, &str)> = (diags.iter())
            .filter(|d| d["line"] == 5 && d["rule_code"] != "unused-suppression")
            .map(|d| {
                let text = |k: &str| d[k].as_str().unwrap();
                (text("rule_code"), text("certainty"), text("severity"))
            })
            .collect();
        assert_eq!(at_top, Vec::from_iter(shown), "{comment}: {diags:#?}");
        let reported_unused = (diags.iter()).any(|d| d["rule_code"] == "unused-suppression");
        assert_eq!(reported_unused, unused, "{comment}: {diags:#?}");
    }
    p.write(
        "app/use.py",
        &TAKEN_USES.replacen(
            top,
            &format!("{}  # heki: ignore[MUT202]\n", top.trim_end()),
            1,
        ),
    );
    let (code, stdout, stderr) = p.heki(&[
        "check",
        "--output-format",
        "concise",
        "--report-suppressed",
        "out.json",
    ]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    assert!(
        stdout.contains("app/use.py:5:5: MUT114 [error] `top_shallow` changes in place"),
        "{stdout}"
    );
    let doc: Value = serde_json::from_str(&p.read("out.json")).unwrap();
    let hidden: Vec<(u64, &str)> = (doc["suppressed"].as_array().unwrap().iter())
        .map(|e| (e["line"].as_u64().unwrap(), e["code"].as_str().unwrap()))
        .collect();
    assert_eq!(hidden, [(5, "MUT202")]);
}

const FLAG_CHOSEN_COPIES: &str = r#"from functools import cache


@cache
def settings(lang: str) -> dict:
    return {"lang": lang}


@cache
def plain(lang: str) -> dict:
    return {"lang": lang}


class Holder:
    def __init__(self) -> None:
        self._t: dict = {}

    def table(self) -> dict:
        return self._t


def change(d: dict) -> None:
    d["x"] = 1


def render(lang, preview: bool = False):
    data = settings(lang).copy() if preview else settings(lang)
    if preview:
        data["title"] = "Preview"
    return data


def render_plain(h: Holder, preview: bool = False):
    data = h.table().copy() if preview else h.table()
    if preview:
        data["title"] = "Preview"
    return data


def statement_form(lang, preview: bool = False):
    if preview:
        data = plain(lang).copy()
    else:
        data = plain(lang)
    if preview:
        data.update(title="Preview")
    return data


def negated(lang, live: bool = True):
    data = plain(lang) if live else plain(lang).copy()
    if not live:
        change(data)
    return data


def other_flag(lang, preview: bool = False, debug: bool = False):
    data = plain(lang).copy() if preview else plain(lang)
    if debug:
        data["title"] = "Preview"
    return data


def wrong_side(lang, preview: bool = False):
    data = plain(lang).copy() if preview else plain(lang)
    if not preview:
        data["title"] = "Live"
    return data


def flag_in_loop(langs):
    for lang in langs:
        preview = lang.startswith("x")
        data = plain(lang).copy() if preview else plain(lang)
        if preview:
            data["title"] = "Preview"


def rebound_flag(lang, preview: bool = False):
    data = plain(lang).copy() if preview else plain(lang)
    preview = not preview
    if preview:
        data["title"] = "Preview"
    return data


def filled_between(lang, overrides: dict, debug: bool = False):
    data = plain(lang).copy() if overrides else plain(lang)
    if debug:
        overrides["debug"] = True
    if overrides:
        data.update(overrides)
    return data


def local_flag(lang, mode: str):
    preview = bool(mode)
    data = plain(lang).copy() if preview else plain(lang)
    if preview:
        data["title"] = "Preview"
    return data


def local_flag_in_loop(langs, mode: str):
    for lang in langs:
        preview = bool(mode)
        data = plain(lang).copy() if preview else plain(lang)
        if preview:
            data["title"] = "Preview"


def checked_first(lang, preview: bool = False):
    if not preview:
        raise ValueError("preview only")
    data = plain(lang).copy() if preview else plain(lang)
    data["title"] = "Preview"
    return data


def union_flag(lang, preview: bool | str = False):
    data = plain(lang).copy() if preview else plain(lang)
    if preview:
        data["title"] = "Preview"
    return data


def chosen_the_round_before(langs: list[str]):
    data = plain("").copy()
    for lang in langs:
        preview = bool(lang)
        if preview:
            data["title"] = "Preview"
            data = plain(lang).copy()
            continue
        data = plain(lang)


def flag_of_the_outer_round(groups: list[list[str]]):
    for langs in groups:
        preview = bool(langs)
        for lang in langs:
            data = plain(lang).copy() if preview else plain(lang)
            if preview:
                data[lang] = "Preview"


def untyped_flags_filled_between(lang, flags):
    data = plain(lang).copy() if flags else plain(lang)
    flags.append(1)
    if flags:
        data["title"] = "Preview"
    return data
"#;

/// A change under a test of a condition that also chose, by the same outcome, a copy over the
/// shared value is a change of the copy: no report under `MUT114` or `MUT202`, for a conditional
/// expression and an `if` statement, a negated test, a helper changing its argument, a test
/// raising before the choice that leaves only the side of the copy, a condition a loop sets in
/// each round before the choice (also of an outer loop), a union of classes that keep their
/// truth, and a condition of no class heki knows. The change is still reported under a test of
/// another condition, on the side that keeps the shared value, for a value chosen in the round
/// before, for a condition rebound between the tests, and for a dictionary, or a value of no
/// class heki knows that the function changes, whose truth a change between the tests can turn.
#[test]
fn a_change_under_the_test_that_chose_a_copy_changes_the_copy() {
    let p = Project::new("mut114_flag_chosen_copies");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"m\"\n\n[[tool.heki.readonly-returns]]\nname = \"shared\"\nproducers = [\"m.settings\", \"m.Holder.table\"]\n",
    )
    .write("m.py", FLAG_CHOSEN_COPIES);
    let found: Vec<(u64, String)> = (diagnostics(&p, &[]).iter())
        .map(|d| {
            let line = d["line"].as_u64().unwrap();
            (line, d["rule_code"].as_str().unwrap().to_owned())
        })
        .collect();
    let cached = |line: u64| (line, "MUT114".to_owned());
    assert_eq!(
        found,
        vec![
            cached(60),
            cached(67),
            cached(83),
            cached(92),
            cached(132),
            cached(151)
        ]
    );
}

const MEMO_OR_DECLARED: &str = r#"_CACHE = {}


def declared(k):
    return [k]


def choose(k, use_contract):
    if use_contract:
        return declared(k)
    return _CACHE.setdefault(k, [k])


def relay(k, flag):
    return choose(k, flag)
"#;

const MEMO_OR_DECLARED_USES: &str = r#"from memo_or_declared import choose, relay


def direct(k):
    choose(k, True).append(1)


def through(k, flag):
    relay(k, flag).append(1)
"#;

/// `(line, rule, message)` of every report.
fn reported(diags: &[Value]) -> Vec<(u64, String, String)> {
    let field = |d: &Value, f: &str| d[f].as_str().unwrap().to_owned();
    (diags.iter())
        .map(|d| {
            let line = d["line"].as_u64().unwrap();
            (line, field(d, "rule_code"), field(d, "message"))
        })
        .collect()
}

/// A function returning a declared producer's result on one path and its memo's entry on the
/// other returns both: a change of what it (or a wrapper of it) returns is a change of the
/// contract's value under `MUT202` and of the memo's under `MUT114`, each rule on its own.
#[test]
fn a_memo_function_returning_a_declared_producers_value_keeps_both_origins() {
    let p = Project::new("mut114_memo_or_declared");
    p.write("memo_or_declared.py", MEMO_OR_DECLARED)
        .write("uses.py", MEMO_OR_DECLARED_USES)
        .write(
            "pyproject.toml",
            "[[tool.heki.readonly-returns]]\nname = \"r\"\nproducers = [\"memo_or_declared.declared\"]\n",
        );
    let declared = |line: u64, f: &str, wrapper: &str| {
        let message = format!(
            "`{f}` mutates the shared object returned by read-only producer `memo_or_declared.declared` through `memo_or_declared.{wrapper}`"
        );
        (line, "MUT202".to_owned(), message)
    };
    let cached = |line: u64, f: &str, through: &str| {
        let message = format!(
            "`{f}` mutates the shared object returned by cached function `memo_or_declared.choose`{through}"
        );
        (line, "MUT114".to_owned(), message)
    };
    let contract = vec![
        declared(5, "direct", "choose"),
        declared(9, "through", "relay"),
    ];
    let memo = vec![
        cached(5, "direct", ""),
        cached(9, "through", " through `memo_or_declared.relay`"),
    ];
    let mut both = vec![memo[0].clone(), contract[0].clone()];
    both.extend([memo[1].clone(), contract[1].clone()]);
    assert_eq!(
        reported(&diagnostics(&p, &["--select", "MUT202"])),
        contract
    );
    assert_eq!(reported(&diagnostics(&p, &["--select", "MUT114"])), memo);
    assert_eq!(
        reported(&diagnostics(&p, &["--select", "MUT114,MUT202"])),
        both
    );
    // The chain of the contract's report reaches the producer through the memo function.
    let diags = diagnostics(&p, &["--select", "MUT202"]);
    let related: Vec<&str> = (diags[1]["related"].as_array().unwrap().iter())
        .map(|r| r["message"].as_str().unwrap())
        .collect();
    assert_eq!(
        related,
        [
            "`through` calls `memo_or_declared.relay`",
            "`relay` calls `memo_or_declared.choose`",
            "`choose` calls `memo_or_declared.declared`",
        ]
    );
}

const MEMO_CHANGES: &str = r#"_CACHE = {}
_MEMO = {}


def build(key):
    return {"name": key}


class Configs:
    def __init__(self):
        self._cache = {}

    def refreshed(self, key) -> dict:
        if key in self._cache:
            del self._cache[key]
        if key not in self._cache:
            self._cache[key] = build(key)
        return self._cache[key]

    def refreshing(self, key, refresh) -> dict:
        if refresh and key in self._cache:
            del self._cache[key]
        if key not in self._cache:
            self._cache[key] = build(key)
        return self._cache[key]

    def reset_when_full(self, key) -> dict:
        if len(self._cache) > 100:
            self._cache = {}
        if key not in self._cache:
            self._cache[key] = build(key)
        return self._cache[key]


def kept_if(key, keep) -> dict:
    if key in _CACHE:
        return _CACHE[key]
    value = {"name": key}
    if keep:
        _CACHE[key] = value
    return value


def cleared(key) -> dict:
    _CACHE.clear()
    if key not in _CACHE:
        _CACHE[key] = build(key)
    return _CACHE[key]


def popped(key) -> dict:
    _CACHE.pop(key, None)
    if key not in _CACHE:
        _CACHE[key] = build(key)
    return _CACHE[key]


def dropped_after_fill(key) -> dict:
    if key in _CACHE:
        return _CACHE[key]
    value = build(key)
    _CACHE[key] = value
    if len(_CACHE) > 100:
        _CACHE.pop(key)
    return value


def taken(key) -> dict:
    if key not in _CACHE:
        _CACHE[key] = build(key)
    found = _CACHE[key]
    if not found:
        del _CACHE[key]
    return found


def scratch(key) -> dict:
    if key in _CACHE:
        return _CACHE[key]
    value = build(key)
    _CACHE[key] = value
    try:
        value.update(build(key))
    finally:
        del _CACHE[key]
    return value


def merged(key, extra) -> dict:
    if key in _CACHE:
        return _CACHE[key]
    value = build(key)
    _CACHE[key] = value
    _CACHE.update(extra)
    return value


def single(key) -> dict:
    if key in _MEMO:
        return _MEMO[key]
    _MEMO.clear()
    value = build(key)
    _MEMO[key] = value
    return value


def aliased(key, alias) -> dict:
    if key in _CACHE:
        return _CACHE[key]
    value = build(key)
    _CACHE[key] = value
    _CACHE[alias] = value
    return value


def given(key, fallback) -> dict:
    if key in _CACHE:
        return _CACHE[key]
    if fallback:
        return fallback
    value = build(key)
    _CACHE[key] = value
    return value
"#;

const MEMO_CHANGE_USES: &str = r#"from memos import Configs, aliased, cleared, dropped_after_fill, given, kept_if, merged, popped, scratch, single, taken


def tune(c: Configs, k, flag):
    c.refreshed(k)["x"] = 1
    c.refreshing(k, flag)["x"] = 1
    c.reset_when_full(k)["x"] = 1
    kept_if(k, flag)["x"] = 1
    cleared(k)["x"] = 1
    popped(k)["x"] = 1
    dropped_after_fill(k)["x"] = 1
    taken(k)["x"] = 1
    scratch(k)["x"] = 1
    merged(k, {})["x"] = 1
    single(k)["x"] = 1
    aliased(k, flag)["x"] = 1
    given(k, {})["x"] = 1
"#;

/// A memo is one only where a later call can find what an earlier call kept: a removal of the
/// key (`clear()`, `del`, `pop`, a rebinding of the container) on every path before the read, or
/// after every fill, leaves no cache; one under a condition is an eviction, as `lru_cache`'s.
/// The exact claim also needs each return to hand out what the memo holds when the function
/// returns: a fill under a condition, or a removal or another change of the container between
/// the store or read and the return, leaves it heuristic.
#[test]
fn mut114_follows_the_changes_of_a_memo_along_its_paths() {
    let p = Project::new("mut114_memo_changes");
    p.write("memos.py", MEMO_CHANGES)
        .write("uses.py", MEMO_CHANGE_USES);
    let diags = diagnostics(&p, &["--select", "MUT114"]);
    assert_eq!(
        claims(&diags),
        vec![
            // Line 5 drops the key whenever the memo holds it, line 9 clears and line 10 pops it
            // first, line 13 deletes it after every fill: no later call finds it kept.
            // An eviction under a condition, by `del` and by a rebinding of the container.
            (6, true),
            (7, true),
            // A fill under a condition, and a removal on some path after the store or the read.
            (8, false),
            (11, false),
            (12, false),
            // Another change of the container after the store.
            (14, false),
            // A memo of one entry: cleared on a miss, before the store, and one that also keeps
            // the value under a second key.
            (15, true),
            (16, true),
            // A return of what the caller passed.
            (17, false),
        ],
        "{diags:#?}"
    );
}

/// Each `MUT114` report of the project as (function, certainty, open premises "premise: cause").
fn open_premise_reports(p: &Project) -> Vec<(String, String, Vec<String>)> {
    let (code, stdout, stderr) = p.heki(&["dump-open-premises", "--select", "MUT114", "."]);
    assert_eq!(code, 0, "{stderr}");
    let out: Value = serde_json::from_str(&stdout).unwrap();
    out["reports"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| {
            let open = r["open_premises"]
                .as_array()
                .unwrap()
                .iter()
                .map(|o| {
                    format!(
                        "{}: {}",
                        o["premise"].as_str().unwrap(),
                        o["cause"].as_str().unwrap()
                    )
                })
                .collect();
            (
                r["qualname"].as_str().unwrap().to_owned(),
                r["certainty"].as_str().unwrap().to_owned(),
                open,
            )
        })
        .collect()
}

/// The counterexamples `tests/difftest/cached_result_counterexamples.py` runs on CPython: a call
/// through a protocol, or on a class that takes the method from a base made at run time, may run
/// an implementation heki does not see, which caches nothing, so the change is heuristic with
/// "Every implementation" open; the same change through the cached class stays exact.
#[test]
fn mut114_through_a_call_whose_targets_are_not_every_implementation_is_heuristic() {
    let p = Project::new("mut114_incomplete_targets");
    let source = std::fs::read_to_string(
        common::repo_root().join("tests/difftest/cached_result_counterexamples.py"),
    )
    .unwrap();
    p.write("cases.py", &source);
    let reports = open_premise_reports(&p);
    let open = vec!["Every implementation: incomplete-targets".to_owned()];
    assert_eq!(
        reports,
        vec![
            ("add".to_owned(), "heuristic".to_owned(), open.clone()),
            ("add_listed".to_owned(), "heuristic".to_owned(), open),
            ("add_cached".to_owned(), "exact".to_owned(), Vec::new()),
        ]
    );
}

/// A value that is the result of a protocol call on one path and a new list on another is not
/// "the same object on every path", and its protocol call does not have every implementation as
/// its target: both premises are open, not only the first.
#[test]
fn mut114_a_protocol_result_joined_with_a_new_list_leaves_both_premises_open() {
    let p = Project::new("mut114_incomplete_joined");
    p.write(
        "cases.py",
        r#"import functools
from typing import Protocol


class Repo(Protocol):
    def items(self, k: str) -> list[str]: ...


class CachedRepo:
    @functools.lru_cache(maxsize=None)
    def items(self, k: str) -> list[str]:
        return [k, "id"]


def add(repo: Repo, k: str, flag: bool) -> list[str]:
    xs = repo.items(k) if flag else []
    xs.append("x")
    return xs
"#,
    );
    let open = vec![
        "Same object: not-the-result-on-every-path".to_owned(),
        "Every implementation: incomplete-targets".to_owned(),
    ];
    assert_eq!(
        open_premise_reports(&p),
        vec![("add".to_owned(), "heuristic".to_owned(), open)]
    );
}

/// A protocol call with two project implementations, one of them cached, has two callees, so no
/// one function is its result; its targets are still not every implementation, so "Every
/// implementation" is open next to "Same object".
#[test]
fn mut114_a_protocol_call_with_two_implementations_leaves_every_implementation_open() {
    let p = Project::new("mut114_incomplete_two_callees");
    p.write(
        "cases.py",
        r#"import functools
from typing import Protocol


class Repo(Protocol):
    def items(self, k: str) -> list[str]: ...


class CachedRepo:
    @functools.lru_cache(maxsize=None)
    def items(self, k: str) -> list[str]:
        return [k, "id"]


class PlainRepo:
    def items(self, k: str) -> list[str]:
        return [k]


def add(repo: Repo, k: str) -> list[str]:
    xs = repo.items(k)
    xs.append("x")
    return xs
"#,
    );
    let open = vec![
        "Same object: not-the-result-on-every-path".to_owned(),
        "Every implementation: incomplete-targets".to_owned(),
    ];
    assert_eq!(
        open_premise_reports(&p),
        vec![("add".to_owned(), "heuristic".to_owned(), open)]
    );
}

/// A call through a variable bound once to a bound method of a receiver of a known class
/// (`f = self.parts`, `getattr(p, "parts")`) runs what the direct call runs: exact where the
/// direct call is. A variable bound on two paths, a receiver of unknown class, an attribute
/// another method rebinds, `getattr` with a default, and a subclass overriding the method give
/// what they give today: no exact claim.
#[test]
fn mut114_through_a_bound_method_alias_is_as_exact_as_the_direct_call() {
    let p = Project::new("mut114_bound_alias");
    p.write(
        "aliases.py",
        r#"from functools import lru_cache


class Parser:
    @lru_cache
    def parts(self, v: str) -> list[str]:
        return v.split()

    def direct(self, v: str) -> None:
        self.parts(v).append("x")

    def alias(self, v: str) -> None:
        f = self.parts
        f(v).append("x")

    def named(self, v: str) -> None:
        f = getattr(self, "parts")
        f(v).append("x")

    def with_default(self, v: str) -> None:
        f = getattr(self, "parts", None)
        f(v).append("x")

    def rebound(self, v: str, c: bool, other) -> None:
        f = self.parts
        if c:
            f = other.parts
        f(v).append("x")

    def stored(self, v: str) -> None:
        self.f = self.parts
        self.reset()
        self.f(v).append("x")

    def reset(self) -> None:
        self.f = lambda v: []


def typed(p: Parser, v: str) -> None:
    f = p.parts
    f(v).append("x")


def unknown(p, v: str) -> None:
    f = p.parts
    f(v).append("x")


class Base:
    @lru_cache
    def parts(self, v: str) -> list[str]:
        return v.split()

    def alias(self, v: str) -> None:
        f = self.parts
        f(v).append("x")


class Fresh(Base):
    def parts(self, v: str) -> list[str]:
        return [v]
"#,
    );
    let diags = diagnostics(&p, &["--select", "MUT114"]);
    assert_eq!(
        claims(&diags),
        vec![
            (10, true),
            (14, true),
            (18, true),
            (22, false),
            (41, true),
            (56, false),
        ],
        "{diags:#?}"
    );
}

/// A method a class defines itself runs on a call of its name, even when the name is one of a
/// builtin container's changing methods: `resolver(key).reverse()` runs `Resolver.reverse`, and
/// `frozen(key).sort()` the override of a `list` subclass, which change nothing, while
/// `Recorder.append` changes the recorder the cache keeps. The builtin `list.reverse` of a cached
/// list stays a change of that list.
#[test]
fn mut114_reads_a_project_method_named_as_a_container_change_through_its_summary() {
    let p = Project::new("mut114_project_method_names");
    p.write(
        "m.py",
        r#"from functools import cache


class Resolver:
    def __init__(self, names):
        self.names = names

    def reverse(self):
        return self.names[::-1]


class Recorder:
    def __init__(self):
        self.seen = []

    def append(self, name):
        self.seen.append(name)


class Frozen(list):
    def sort(self, *args, **kwargs):
        pass


@cache
def resolver(key):
    return Resolver([key])


@cache
def frozen(key) -> list:
    return Frozen([key])


@cache
def recorder(key):
    return Recorder()


@cache
def names(key) -> list[str]:
    return [key, "id"]


def use(key):
    resolver(key).reverse()
    frozen(key).sort()
    recorder(key).append(key)
    names(key).reverse()
"#,
    );
    let diags = diagnostics(&p, &["--select", "MUT114"]);
    assert_eq!(claims(&diags), vec![(48, false), (49, true)], "{diags:#?}");
}

/// A cached value of a class heki does not know changes as a builtin container only through a
/// call the builtin's method takes: `list.reverse()` takes no argument, `pop` at most two,
/// `append` one, and no changing method takes a keyword but `list.sort` and `dict.update`. Any
/// other call raises `TypeError` on a builtin before it changes anything.
#[test]
fn mut114_reads_a_call_no_builtin_container_takes_as_no_container_change() {
    let p = Project::new("mut114_container_call_arguments");
    p.write(
        "m.py",
        r#"from functools import cache

from vendor import load


@cache
def found(key):
    return load(key)


def taken(key, more):
    found(key).reverse()
    found(key).pop(key, None)
    found(key).append(key)
    found(key).update(key, more)
    found(key).sort(key=len)
    found(key).update(name=key)
    found(key).reverse(*more)
    found(key).add(key, **more)


def refused(key, more):
    found(key).reverse(key, *more)
    found(key).pop(key, None, 0)
    found(key).append(key, more)
    found(key).pop(timeout=1)
    found(key).clear(key)
"#,
    );
    let diags = diagnostics(&p, &["--select", "MUT114"]);
    assert_eq!(
        claims(&diags),
        (12..=19).map(|line| (line, false)).collect::<Vec<_>>(),
        "{diags:#?}"
    );
}

/// A decorator called on a global instance of a class the project defines in another module is no
/// `functools` cache, whatever its method is named.
#[test]
fn mut114_takes_no_method_of_a_project_instance_as_a_cache() {
    let p = Project::new("mut114_project_instance_decorator");
    p.write(
        "other.py",
        "class Hooks:\n    def cache(self, fn):\n        return fn\n",
    )
    .write(
        "producers.py",
        "from other import Hooks\n\nhooks = Hooks()\n\n\n@hooks.cache\ndef table(key):\n    return {\"a\": key}\n",
    )
    .write(
        "uses.py",
        "from producers import table\n\n\ndef use():\n    t = table(1)\n    t[\"b\"] = 2\n    return t\n",
    );
    assert!(claims(&diagnostics(&p, &["--select", "MUT114"])).is_empty());
}

const SUBSCRIPT_MEMOS: &str = r#"class Vertex:
    def __init__(self, key):
        self.key = key
        self.f = None


class Rows:
    def __init__(self):
        self._cache = {}

    def __getitem__(self, key):
        if key not in self._cache:
            self._cache[key] = [key]
        return self._cache[key]


class Fresh:
    def __getitem__(self, key):
        return []


class Holder:
    def __init__(self):
        self.rows = Rows()

    def row(self, key):
        return self.rows[key]


class Vertices:
    def __init__(self):
        self.cache = {}

    def __getitem__(self, key):
        try:
            return self.cache[key]
        except KeyError:
            vertex = Vertex(key)
            self.cache[key] = vertex
            return vertex

    def get(self, key):
        try:
            return self.cache[key]
        except KeyError:
            vertex = Vertex(key)
            self.cache[key] = vertex
            return vertex

    def set_by_subscript(self, key, f):
        self[key].f = f

    def set_by_call(self, key, f):
        self.get(key).f = f
"#;

const SUBSCRIPT_USES: &str = r#"from memos import Fresh, Holder, Rows


def direct(rows: Rows):
    rows["a"].append(1)


def bound(rows: Rows):
    row = rows["a"]
    row.append(1)


def wrapped(holder: Holder):
    holder.row("a").append(1)


def fresh(rows: Fresh):
    rows["a"].append(1)


def fresh_slice(rows: Fresh):
    rows[1:2].append(1)


def direct_slice(rows: Rows):
    rows[1:2].append(1)
"#;

/// A subscript of an object whose class defines `__getitem__` is a call of that method: the
/// value is what the method returns. A memo the method fills hands the object it keeps for a key
/// to every later subscript with that key, read directly, through a local, through a function
/// returning the subscript, or on `self` inside the class, as a call of a method filling the same
/// memo does. Each claim is heuristic, as the method's own call would be: the memos hand out a
/// value of no annotated container kind, or an instance of a class, or through another function.
/// A slice is a key of the memo as well. A `__getitem__` building a new list hands out nothing
/// shared, for a key or a slice.
#[test]
fn mut114_reads_a_subscript_through_the_getitem_it_runs() {
    let p = Project::new("mut114_subscript_getitem");
    p.write("memos.py", SUBSCRIPT_MEMOS)
        .write("uses.py", SUBSCRIPT_USES);
    let diags = diagnostics(&p, &["--select", "MUT114"]);
    let reports: Vec<(&str, u64, &str, &str)> = diags
        .iter()
        .map(|d| {
            (
                d["path"].as_str().unwrap(),
                d["line"].as_u64().unwrap(),
                d["certainty"].as_str().unwrap(),
                d["message"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        reports,
        [
            (
                "memos.py",
                51,
                "heuristic",
                "`Vertices.set_by_subscript` mutates the shared object returned by cached function `memos.Vertices.__getitem__`"
            ),
            (
                "memos.py",
                54,
                "heuristic",
                "`Vertices.set_by_call` mutates the shared object returned by cached function `memos.Vertices.get`"
            ),
            (
                "uses.py",
                5,
                "heuristic",
                "`direct` mutates the shared object returned by cached function `memos.Rows.__getitem__`"
            ),
            (
                "uses.py",
                10,
                "heuristic",
                "`bound` mutates the shared object returned by cached function `memos.Rows.__getitem__`"
            ),
            (
                "uses.py",
                14,
                "heuristic",
                "`wrapped` mutates the shared object returned by cached function `memos.Rows.__getitem__` through `memos.Holder.row`"
            ),
            (
                "uses.py",
                26,
                "heuristic",
                "`direct_slice` mutates the shared object returned by cached function `memos.Rows.__getitem__`"
            ),
        ],
        "{diags:#?}"
    );
}

const PATTERN_ITEMS: &str = r#"from collections.abc import Iterator, Mapping, Sequence
from functools import cache


class Rows(Sequence):
    def __init__(self, lines: list[str]) -> None:
        self.lines = lines

    def __len__(self) -> int:
        return len(self.lines)

    def __iter__(self):
        return (line.split(",") for line in self.lines)

    @cache
    def __getitem__(self, i: int) -> list[str]:
        return self.lines[i].split(",")


class Lazy(Mapping):
    def __init__(self, raw: dict[str, str]) -> None:
        self._raw = raw
        self._memo: dict[str, list[str]] = {}

    def __len__(self) -> int:
        return len(self._raw)

    def __iter__(self):
        return iter(self._raw)

    def __getitem__(self, key: str) -> list[str]:
        if key not in self._memo:
            self._memo[key] = self._raw[key].split(",")
        return self._memo[key]


class Overlay(Mapping):
    def __init__(self, raw: dict[str, str]) -> None:
        self._raw = raw
        self._memo: dict[str, list[str]] = {}

    def __len__(self) -> int:
        return len(self._raw)

    def __iter__(self):
        return iter(self._raw)

    def __getitem__(self, key: str) -> list[str]:
        if key not in self._memo:
            self._memo[key] = self._raw[key].split(",")
        return self._memo[key]

    def get(self, key: str, default=None):
        if key in self._raw:
            return self._raw[key].split(",")
        return default


class Header:
    def __init__(self, raw: str) -> None:
        self.raw = raw

    @cache
    def split(self, sep: str) -> list[str]:
        return self.raw.split(sep)


class Headers(dict):
    def __getitem__(self, key: str) -> Header:
        return Header(super().__getitem__(key))


def fixed(rows: Rows) -> None:
    match rows:
        case [first, _]:
            first.append("total")


def named_star(rows: Rows) -> None:
    match rows:
        case [first, *rest]:
            first.append("total")


def star_capture(rows: Rows) -> None:
    match rows:
        case [_, *rest]:
            rest[0].append("total")


def nested(table: list[Rows]) -> None:
    match table:
        case [[first, _]]:
            first.append("total")


def wildcard_star(rows: Rows) -> None:
    match rows:
        case [*_, last]:
            last.append("total")


def subscript(rows: Rows) -> None:
    rows[0].append("total")


def local_index(rows: Rows) -> None:
    i = 0
    rows[i].append("total")


def mapping(conf: Lazy) -> None:
    match conf:
        case {"names": names}:
            names.append("x")


def mapping_subscript(conf: Lazy) -> None:
    conf["names"].append("x")


def own_get(conf: Overlay) -> None:
    match conf:
        case {"names": names}:
            names.append("x")


def untyped(conf) -> None:
    match conf:
        case {"names": names}:
            names.append("x")


def either(conf: Lazy | Overlay) -> None:
    match conf:
        case {"names": names}:
            names.append("x")


def wrapped(headers: Headers) -> None:
    match headers:
        case {"Accept": value}:
            value.split(",").append("x")


def wrapped_default(headers: Headers, index: int) -> str:
    match headers:
        case {"Accept": value}:
            pick = lambda raw=value, pos=0: raw.split(",").pop(pos)
            return pick(pos=index)
    return ""


def stored(headers: dict[str, Header]) -> None:
    match headers:
        case {"Accept": value}:
            value.split(",").append("x")


class Line(str):
    @cache
    def split(self, sep=None, maxsplit=-1) -> list[str]:
        return super().split(sep, maxsplit)


class Lines(list[str]):
    def __getitem__(self, index: int) -> Line:
        return Line(super().__getitem__(index))


class Indexed(Sequence[Header]):
    def __init__(self, raw: list[str]) -> None:
        self.raw = raw

    def __len__(self) -> int:
        return len(self.raw)

    def __getitem__(self, i: int) -> Header:
        return Header(self.raw[i])


class Declared(dict[str, Header]):
    def __getitem__(self, key: str) -> Header:
        return super().__getitem__(key.lower())


class Wrapping(dict[str, str]):
    def __getitem__(self, key: str) -> Header:
        return Header(super().__getitem__(key))


def line_default(lines: Lines, index: int) -> str:
    match lines:
        case [first]:
            pick = lambda line=first, pos=0: line.split(",").pop(pos)
            return pick(pos=index)
    return ""


def line_unpacked(lines: Lines) -> str:
    first, second = lines
    return first.split(",").pop(0)


def indexed_pattern(rows: Indexed) -> None:
    match rows:
        case [first, second]:
            first.split(",").append("x")


def indexed_loop(rows: Indexed) -> None:
    for row in rows:
        row.split(",").append("x")


def declared(headers: Declared) -> None:
    match headers:
        case {"accept": value}:
            value.split(",").append("x")


def declared_default(headers: Declared, index: int) -> str:
    match headers:
        case {"accept": value}:
            pick = lambda raw=value, pos=0: raw.split(",").pop(pos)
            return pick(pos=index)
    return ""


def wrapping(headers: Wrapping) -> None:
    match headers:
        case {"accept": value}:
            value.split(",").append("x")


def keys_unpacked(table: dict[Header, int]) -> None:
    first, second = table
    first.split(",").append("x")


class Texts(Sequence[str]):
    def __init__(self, raw: list[str]) -> None:
        self.raw = raw

    def __len__(self) -> int:
        return len(self.raw)

    def __getitem__(self, i: int) -> str:
        return self.raw[i]


class CachedTexts(Texts):
    def __iter__(self) -> Iterator[Line]:
        return map(Line, self.raw)


class Cells(Sequence[list[str]]):
    def __init__(self, raw: list[str]) -> None:
        self.raw = raw

    def __len__(self) -> int:
        return len(self.raw)

    @cache
    def __getitem__(self, i: int) -> list[str]:
        return self.raw[i].split(",")


class Folded(dict[str, Header]):
    def get(self, key: str, default: object = None) -> Header:
        return super().__getitem__(key.lower())


class Spelled(dict[str, str]):
    def __getitem__(self, key: str) -> Header:
        return Header(super().__getitem__(key))


class Respelled(Spelled):
    def get(self, key: str, default: object = None) -> Header:
        return Header(dict.__getitem__(self, key))


class Kept(list[Header]):
    def __getitem__(self, index: int) -> Header:
        return Header(super().__getitem__(index).raw.strip())


class AliasedCells(Sequence[list[str]]):
    def __init__(self, raw: list[str]) -> None:
        self.raw = raw

    def __len__(self) -> int:
        return len(self.raw)

    @cache
    def __getitem__(self, i: int) -> list[str]:
        return self.raw[i].split(",")

    def iter_cells(self):
        for line in self.raw:
            yield line.split(",")

    __iter__ = iter_cells


def texts_unpacked(texts: Texts) -> str:
    first, second = texts
    return first.split(",").pop(0)


def texts_loop(texts: Texts) -> str:
    for text in texts:
        return text.split(",").pop(0)
    return ""


def cells_pattern(cells: Cells) -> None:
    match cells:
        case [first, _]:
            first.append("total")


def folded(headers: Folded) -> None:
    match headers:
        case {"Accept": value}:
            value.split(",").append("x")


def spelled(headers: Spelled) -> None:
    match headers:
        case {"accept": value}:
            value.split(",").append("x")


def kept_unpacked(headers: Kept) -> None:
    first, second = headers
    first.split(",").append("x")


def kept_loop(headers: Kept) -> None:
    for header in headers:
        header.split(",").append("x")


def aliased_pattern(cells: AliasedCells) -> None:
    match cells:
        case [first, _]:
            first.append("total")


def either_cells(cells: Cells | AliasedCells) -> None:
    match cells:
        case [first, _]:
            first.append("total")


def cells_unpacked(cells: Cells) -> None:
    first, second = cells
    first.append("total")


def cells_starred(cells: Cells) -> None:
    first, *rest = cells
    first.append("total")


def cells_loop(cells: Cells) -> None:
    for first in cells:
        first.append("total")


def cells_comprehension(cells: Cells) -> list[None]:
    return [first.append("total") for first in cells]


def rows_unpacked(rows: Rows) -> None:
    first, second = rows
    first.append("total")


def rows_loop(rows: Rows) -> None:
    for first in rows:
        first.append("total")


class Grid(Sequence[list[str]]):
    def __init__(self, raw: list[str]) -> None:
        self.raw = raw

    def __len__(self) -> int:
        return len(self.raw)

    @cache
    def __getitem__(self, i: int) -> list[str]:
        return self.raw[i].split(",")


class FastGrid(Grid):
    def __iter__(self) -> Iterator[list[str]]:
        return (line.split(",") for line in self.raw)


def grid_unpacked(grid: Grid) -> None:
    first, second = grid
    first.append("total")


def grid_loop(grid: Grid) -> None:
    for first in grid:
        first.append("total")


def fast_unpacked(grid: FastGrid) -> None:
    first, second = grid
    first.append("total")
"#;

/// An item a sequence pattern takes without `*_` is not the call of the cached `__getitem__` that
/// a subscript is: CPython unpacks the subject, which runs `__iter__` (here a new list per row),
/// as `first, _ = rows` and a `for` loop do, so a change of the item changes no cached list, also
/// with a named star and in a nested pattern. With `*_` CPython reads the item by a subscript:
/// exact. The item's class is
/// what the iteration yields: a `list` subclass yields its stored items, not what its
/// `__getitem__` makes (nothing for a lambda default or an unpacking of plain strings, a report
/// for stored instances in an unpacking and a `for` loop), while a class taking `__iter__` from
/// `Sequence` yields what its `__getitem__` gives, in a pattern and a `for` loop, and a `dict`
/// yields its keys. Iterating a class taking `__iter__` from `Sequence` runs its cached
/// `__getitem__`, so a sequence pattern, an unpacking (also with a star), a `for` loop, and a
/// comprehension changing the item are reported, also where a subclass defines its own
/// `__iter__` or the subject may be one of two classes. A class binding `__iter__` to another
/// method of its body (`__iter__ = iter_cells`) runs that method, whose new lists change no
/// cached value. An
/// instance of that subclass runs no cached `__getitem__` there. A subclass's
/// own `__iter__` is one of the methods iterating may run. A mapping pattern reads a value by the
/// subject's `get`: where the class takes `get` from `Mapping`, which subscripts the object, or
/// defines its own whose annotation gives the value's class, also where it may be either class,
/// where a subclass defines its own `get`, or where the subject's own `get` builds a new list
/// (the cached `__getitem__` stays a candidate). A `dict`
/// subclass reads the stored value by `dict.get`: its `__getitem__` does not give the value's
/// class, while the values its base declares do, also for a lambda default taking the value, as
/// a `dict` of known values does. The subscripts beside them, with a constant or a local index,
/// are reported too. The items of a star capture are items of a new list, and a value of no known
/// class gives nothing. Every report is heuristic: a parameter annotated with a class deriving
/// from an ABC (`Sequence`, `Mapping`) and an item of a container are receivers whose class the
/// code does not establish.
#[test]
fn mut114_reads_the_item_a_pattern_takes_as_python_does() {
    let p = Project::new("mut114_pattern_items");
    p.write("patterns.py", PATTERN_ITEMS);
    let diags = diagnostics(&p, &["--select", "MUT114"]);
    let reports: Vec<(&str, &str)> = diags
        .iter()
        .map(|d| {
            (
                d["qualname"].as_str().unwrap(),
                d["certainty"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        reports,
        [
            ("wildcard_star", "heuristic"),
            ("subscript", "heuristic"),
            ("local_index", "heuristic"),
            ("mapping", "heuristic"),
            ("mapping_subscript", "heuristic"),
            ("own_get", "heuristic"),
            ("either", "heuristic"),
            ("stored", "heuristic"),
            ("indexed_pattern", "heuristic"),
            ("indexed_loop", "heuristic"),
            ("declared", "heuristic"),
            ("declared_default.<locals>.<lambda>", "heuristic"),
            ("keys_unpacked", "heuristic"),
            ("texts_unpacked", "heuristic"),
            ("texts_loop", "heuristic"),
            ("cells_pattern", "heuristic"),
            ("folded", "heuristic"),
            ("spelled", "heuristic"),
            ("kept_unpacked", "heuristic"),
            ("kept_loop", "heuristic"),
            ("either_cells", "heuristic"),
            ("cells_unpacked", "heuristic"),
            ("cells_starred", "heuristic"),
            ("cells_loop", "heuristic"),
            ("cells_comprehension", "heuristic"),
            ("grid_unpacked", "heuristic"),
            ("grid_loop", "heuristic"),
        ],
        "{diags:#?}"
    );
}

const OWN_GETS: &str = r#"import sys
from collections import ChainMap, OrderedDict, UserDict
from collections.abc import Mapping
from functools import cache
from typing import Any, TypeVar

T = TypeVar("T")


class Header:
    @cache
    def fields(self, sep: str) -> list[str]:
        return sep.split(",")


class Other:
    def fields(self, sep: str) -> list[str]:
        return []


class Headers(dict[str, Header]):
    def get(self, key, default=None):
        return super().get(key.lower(), default)

    def each(self) -> None:
        for header in dict.values(self):
            header.fields(",").append("x")


class Loose(dict):
    def get(self, key, default=None):
        return dict.get(self, key.lower(), default)


class Spelled(dict[str, Header]):
    def get(self, key, default=None):
        return dict.get(self, key.lower(), default)


class Local(dict[str, Header]):
    def get(self, key, default=None):
        value = super().get(key.lower(), default)
        return value


class NoDefault(dict[str, Header]):
    def get(self, key):
        return super().get(key.lower())


class Ordered(OrderedDict[str, Header]):
    def get(self, key, default=None):
        return super().get(key.lower(), default)


class User(UserDict[str, Header]):
    def get(self, key, default=None):
        return super().get(key.lower(), default)


class Mapped(Mapping[str, Header]):
    def __init__(self, raw: dict[str, Header]) -> None:
        self._raw = raw

    def __getitem__(self, key: str) -> Header:
        return self._raw[key]

    def __iter__(self):
        return iter(self._raw)

    def __len__(self) -> int:
        return len(self._raw)

    def get(self, key, default=None):
        return super().get(key.lower(), default)


class Guarded(dict[str, Header]):
    def get(self, key, default=None):
        if key is None:
            return default
        return super().get(key.lower(), default)


class Wrapped(dict[str, Header]):
    def get(self, key, default=None):
        return [super().get(key.lower(), default)]


class Base(dict[str, Header]):
    def get(self, key, default=None):
        return super().get(key.lower(), default)


class Overridden(Base):
    def get(self, key, default=None):
        return "x"


class View:
    def __init__(self, header: Header) -> None:
        self.header = header

    def fields(self, sep: str) -> list[str]:
        return list(self.header.fields(sep))

    @cache
    def tags(self, key: str) -> list[str]:
        return [key]


class Viewed(dict[str, Header]):
    def get(self, key, default=None) -> View | None:
        return View(self[key]) if key in self else default


class FoldedViewed(Viewed):
    def get(self, key):
        return Viewed.get(self, key.lower())


class Chained(ChainMap[str, Header]):
    def get(self, key, default=None):
        return ChainMap.get(self, key.lower(), default=default)


class Versioned(dict[str, Header]):
    if sys.version_info >= (3, 10):
        def get(self, key, default=None):
            return super().get(key.lower(), default)
    else:
        def get(self, key, default=None, /):
            return dict.get(self, key.lower(), default)


class AnyDefault(dict[str, Header]):
    def get(self, key, default: Any = None):
        return super().get(key.lower(), default)


class ObjectDefault(dict[str, Header]):
    def get(self, key: str, default: object = None):
        return super().get(key.lower(), default)


class VarDefault(dict[str, Header]):
    def get(self, key: str, default: T = None):
        return super().get(key.lower(), default)


class ParamDefault(dict[str, Header]):
    def get[D](self, key: str, default: D = None):
        return super().get(key.lower(), default)


class Lowered(dict[str, Header]):
    def __getitem__(self, key):
        return super().__getitem__(key.lower())


class LoweredDict(dict[str, Header]):
    def __getitem__(self, key):
        return dict.__getitem__(self, key.lower())


def direct(headers: Headers) -> None:
    row = headers.get("content")
    row.fields(",").append("x")


def pattern(headers: Headers) -> None:
    match headers:
        case {"content": row}:
            row.fields(",").append("x")


def given_none(headers: Headers) -> None:
    headers.get("content", None).fields(",").append("x")


def given_same(headers: Headers, fallback: Header) -> None:
    headers.get("content", fallback).fields(",").append("x")


def given_keyword(headers: Headers, fallback: Header) -> None:
    headers.get("content", default=fallback).fields(",").append("x")


def given_other(headers: Headers, fallback: Other) -> None:
    headers.get("content", fallback).fields(",").append("x")


def given_unknown(headers: Headers, fallback) -> None:
    headers.get("content", fallback).fields(",").append("x")


def spelled(headers: Spelled) -> None:
    headers.get("content").fields(",").append("x")


def local(headers: Local) -> None:
    headers.get("content").fields(",").append("x")


def no_default(headers: NoDefault) -> None:
    headers.get("content").fields(",").append("x")


def ordered(headers: Ordered) -> None:
    headers.get("content").fields(",").append("x")


def user(headers: User) -> None:
    headers.get("content").fields(",").append("x")


def mapped(headers: Mapped) -> None:
    headers.get("content").fields(",").append("x")


def guarded(headers: Guarded) -> None:
    headers.get("content").fields(",").append("x")


def wrapped(headers: Wrapped) -> None:
    headers.get("content")[0].fields(",").append("x")


def overridden(headers: Base) -> None:
    headers.get("content").fields(",").append("x")


def through_base(headers: FoldedViewed) -> None:
    view = headers.get("content")
    if view is not None:
        view.tags("x").append("x")


def through_base_copy(headers: FoldedViewed) -> None:
    view = headers.get("content")
    if view is not None:
        view.fields(",").append("x")


def chained(headers: Chained) -> None:
    headers.get("content").fields(",").append("x")


def chained_other(headers: Chained, fallback: Other) -> None:
    headers.get("content", fallback).fields(",").append("x")


def chain_keyword(headers: ChainMap[str, Header], fallback: Other) -> None:
    headers.get("content", default=fallback).fields(",").append("x")


def keyword_forwarded(headers: Headers, defaults: ChainMap[str, Header], fallback: Other) -> None:
    backup = defaults.get("content", default=fallback)
    headers.get("content", backup).fields(",").append("x")


def versioned_keyword(headers: Versioned, fallback: Other) -> None:
    headers.get("content", default=fallback).fields(",").append("x")


def any_default(headers: AnyDefault) -> None:
    headers.get("content").fields(",").append("x")


def any_default_other(headers: AnyDefault, fallback: Other) -> None:
    headers.get("content", fallback).fields(",").append("x")


def object_default(headers: ObjectDefault) -> None:
    headers.get("content").fields(",").append("x")


def var_default(headers: VarDefault) -> None:
    headers.get("content").fields(",").append("x")


def param_default(headers: ParamDefault) -> None:
    headers.get("content").fields(",").append("x")


def lowered(headers: Lowered) -> None:
    headers["content"].fields(",").append("x")


def lowered_dict(headers: LoweredDict) -> None:
    headers["content"].fields(",").append("x")


def loose(headers: Loose) -> None:
    headers.get("content").fields(",").append("x")


def untyped(headers, key: str) -> None:
    dict.get(headers, key).fields(",").append("x")
"#;

/// A class's own `get` without a return annotation that hands back what `super().get` or
/// `dict.get(self, ...)` reads gives the value its `dict` base declares, as `dict.get` does, to a
/// direct call and to a mapping pattern, which Python reads by that `get`, also in another
/// module: the method the class defines is not the one its `super()` call runs. The default the
/// call passes joins the value: nothing for none or `None`, the same class, another class, and
/// a parameter of no known class leaves it open. So for a local holding the value,
/// a `get` without a default, and an `OrderedDict` base, which keeps `dict.get`. Nothing where the
/// class takes `get` from `UserDict` (as without the override), from `Mapping` or `ChainMap`
/// (which run `self[key]`, which a subclass in another module may bind), where `get` hands back
/// its default on another path or wraps the value, where a subclass's `get` returns something
/// else, where the base declares no value class, where `dict.get` is handed an object of no known
/// class, and where `get` is defined twice with parameters taken otherwise. Nor for an own
/// `__getitem__` handing back `super().__getitem__` or `dict.__getitem__`, which runs a
/// `__missing__` a subclass may define, nor for `dict.values(self)`. A project base's `get`
/// called through its class (`Viewed.get(self, key)`) gives what that `get` declares. A default
/// passed by keyword to `ChainMap.get`, which takes it by name too, joins the value, and a value
/// of two classes handed on as the default of an own `get` leaves what it returns open. A default
/// annotated `Any`, `object` or a type variable, also one the method declares itself, which
/// names no class, is handed on as an unannotated one. Each report is heuristic: the value a `get`
/// hands back is an item of a container, whose class the code does not establish.
#[test]
fn mut114_reads_what_an_own_get_hands_back_from_the_stored_values() {
    let p = Project::new("mut114_own_gets");
    p.write("headers.py", OWN_GETS).write(
        "use.py",
        "from headers import Headers\n\n\ndef elsewhere(headers: Headers) -> None:\n    headers.get(\"content\").fields(\",\").append(\"x\")\n\n\ndef elsewhere_pattern(headers: Headers) -> None:\n    match headers:\n        case {\"content\": row}:\n            row.fields(\",\").append(\"x\")\n",
    );
    let diags = diagnostics(&p, &["--select", "MUT114"]);
    let reports: Vec<(&str, &str)> = diags
        .iter()
        .map(|d| {
            (
                d["qualname"].as_str().unwrap(),
                d["certainty"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        reports,
        [
            ("direct", "heuristic"),
            ("pattern", "heuristic"),
            ("given_none", "heuristic"),
            ("given_same", "heuristic"),
            ("given_keyword", "heuristic"),
            ("given_other", "heuristic"),
            ("spelled", "heuristic"),
            ("local", "heuristic"),
            ("no_default", "heuristic"),
            ("ordered", "heuristic"),
            ("through_base", "heuristic"),
            ("chain_keyword", "heuristic"),
            ("any_default", "heuristic"),
            ("any_default_other", "heuristic"),
            ("object_default", "heuristic"),
            ("var_default", "heuristic"),
            ("param_default", "heuristic"),
            ("elsewhere", "heuristic"),
            ("elsewhere_pattern", "heuristic"),
        ],
        "{diags:#?}"
    );
}

const LAMBDA_DEFAULTS: &str = r#"from functools import cache


class Draft:
    def __init__(self) -> None:
        self.labels: dict[str, list[str]] = {}

    def tags(self, group: str) -> list[str]:
        return self.labels.setdefault(group, [])


class Template:
    @cache
    def tags(self, group: str) -> list[str]:
        return [group]


def joined(draft: Draft, default: Template, override: Template | None, enabled: bool) -> None:
    add = (
        (lambda dst=draft, src=default: dst.tags("new").extend(src.tags("new")))
        if enabled
        else (lambda **kw: None)
    )
    if override is None:
        add()
    else:
        add(src=override)


def direct(draft: Draft, default: Template, override: Template | None) -> None:
    add = lambda dst=draft, src=default: dst.tags("new").extend(src.tags("new"))
    if override is None:
        add()
    else:
        add(src=override)


def kept_default(default: Template, draft: Draft, other: Draft, enabled: bool) -> None:
    add = (
        (lambda dst=default, src=draft: dst.tags("new").extend(src.tags("new")))
        if enabled
        else (lambda **kw: None)
    )
    if enabled:
        add()
    else:
        add(src=other)
"#;

/// A lambda's parameter keeps the class of its own default where no use passes it: a keyword
/// passing a later parameter (`add(src=override)`) leaves the earlier `dst` with its default, the
/// `Draft`, whether the lambda is called directly or joined with another by a conditional
/// expression, so the change goes to the draft's list. Where `dst`'s default is the `Template`,
/// the change is one of the list its cached `tags` keeps, heuristic: no annotation states the
/// class of a lambda's parameter.
#[test]
fn mut114_types_a_lambda_parameter_by_its_own_default_beside_a_keyword() {
    let p = Project::new("mut114_lambda_defaults");
    p.write("lambdas.py", LAMBDA_DEFAULTS);
    let diags = diagnostics(&p, &["--select", "MUT114"]);
    let reports: Vec<(&str, u64, &str)> = diags
        .iter()
        .map(|d| {
            (
                d["qualname"].as_str().unwrap(),
                d["line"].as_u64().unwrap(),
                d["certainty"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        reports,
        [("kept_default.<locals>.<lambda>", 40, "heuristic")],
        "{diags:#?}"
    );
}

const SENTINEL_GETS: &str = r#"from collections import ChainMap
from collections.abc import MutableMapping
from functools import cache

import marks
from marks import MISSING as IMPORTED
from vendor import Unknown

MISSING = object()
DEFAULT = object()
TWICE = object()
TWICE = object()


class Header:
    @cache
    def fields(self, sep: str) -> list[str]:
        return sep.split(",")


class Holder:
    def __init__(self, header: Header) -> None:
        self.header = header


class Bare:
    header: object


class Other:
    def fields(self, sep: str) -> list[str]:
        return [sep]


OVERRIDES: dict[str, object] = {"content": Other()}


def lookup(headers: dict[str, Header], key: str, default=None):
    return headers.get(key, default)


def overridden(headers: dict[str, Header], key: str, default: object = None) -> Header | object:
    return OVERRIDES.get(key, headers.get(key, default))


def instance_tested(value: Header | Other) -> None:
    if isinstance(value, Other):
        return
    value.fields(",").append("x")


def instance_unknown(value: Header | Other) -> None:
    if isinstance(value, Unknown):
        value.fields(",").append("x")


def returned(headers: dict[str, Header]) -> None:
    value = headers.get("content", MISSING)
    if value is MISSING:
        return
    value.fields(",").append("x")


def raised(headers: dict[str, Header]) -> None:
    value = headers.pop("content", MISSING)
    if value is MISSING:
        raise KeyError("content")
    value.fields(",").append("x")


def tested_apart(headers: dict[str, Header]) -> None:
    value = headers.get("content", MISSING)
    if value is not MISSING:
        value.fields(",").append("x")


def swapped(headers: dict[str, Header]) -> None:
    value = headers.get("content", MISSING)
    if MISSING is not value:
        value.fields(",").append("x")


def combined(headers: dict[str, Header], strict: bool) -> None:
    value = headers.get("content", MISSING)
    if value is not MISSING and strict:
        value.fields(",").append("x")


def chained(headers: ChainMap[str, Header]) -> None:
    value = headers.get("content", default=MISSING)
    if value is MISSING:
        return
    value.fields(",").append("x")


def chained_apart(headers: ChainMap[str, Header]) -> None:
    value = headers.get("content", default=MISSING)
    if value is not MISSING:
        value.fields(",").append("x")


def chained_positional(headers: ChainMap[str, Header]) -> None:
    value = headers.get("content", MISSING)
    if value is not MISSING:
        value.fields(",").append("x")


def keyed_by_sentinel(headers: dict[object, Header]) -> None:
    value = headers.get(DEFAULT, MISSING)
    if value is MISSING:
        return
    if value is DEFAULT:
        raise KeyError("default")
    value.fields(",").append("x")


def mutable(headers: MutableMapping[str, Header]) -> None:
    value = headers.pop("content", default=MISSING)
    if value is MISSING:
        return
    value.fields(",").append("x")


def imported(headers: dict[str, Header]) -> None:
    value = headers.get("content", IMPORTED)
    if value is IMPORTED:
        return
    value.fields(",").append("x")


def module_member(headers: dict[str, Header]) -> None:
    value = headers.get("content", marks.MISSING)
    if value is marks.MISSING:
        return
    value.fields(",").append("x")


def iterated(headers: list[Header]) -> None:
    value = next(iter(headers), MISSING)
    if value is MISSING:
        return
    value.fields(",").append("x")


def attribute(holder: Holder) -> None:
    value = getattr(holder, "header", MISSING)
    if value is not MISSING:
        value.fields(",").append("x")


def narrowed_holder(holder: Holder | Bare) -> None:
    if not isinstance(holder, Holder):
        return
    value = getattr(holder, "header", MISSING)
    if value is not MISSING:
        value.fields(",").append("x")


def any_holder(holder: Holder | Bare) -> None:
    value = getattr(holder, "header", MISSING)
    if value is not MISSING:
        value.fields(",").append("x")


def handed_on(headers: dict[str, Header]) -> None:
    value = lookup(headers, "content", MISSING)
    if value is MISSING:
        return
    value.fields(",").append("x")


def declared_object(headers: dict[str, Header]) -> None:
    value = overridden(headers, "content", default=MISSING)
    if value is not MISSING:
        value.fields(",").append("x")


def stored_object(headers: dict[str, Header | object]) -> None:
    value = headers.get("content", MISSING)
    if value is not MISSING:
        value.fields(",").append("x")


def forwarded(headers: dict[str, Header], default: object = MISSING) -> None:
    value = headers.get("content", default)
    if value is MISSING:
        return
    value.fields(",").append("x")


def parameter(header=MISSING) -> None:
    if header is MISSING:
        return
    header.fields(",").append("x")


class Store:
    missing = object()

    def __init__(self, headers: dict[str, Header]) -> None:
        self.headers = headers

    def through_self(self) -> None:
        value = self.headers.get("content", self.missing)
        if value is self.missing:
            return
        value.fields(",").append("x")

    def through_class(self) -> None:
        value = self.headers.get("content", Store.missing)
        if value is Store.missing:
            return
        value.fields(",").append("x")


def rebound(headers: dict[str, Header]) -> None:
    value = headers.get("content", TWICE)
    if value is TWICE:
        return
    value.fields(",").append("x")


def compared(headers: dict[str, Header]) -> None:
    value = headers.get("content", MISSING)
    if value == MISSING:
        return
    value.fields(",").append("x")


def held(headers: dict[str, Header]) -> None:
    value = headers.get("content", MISSING)
    if value is MISSING:
        value.fields(",").append("x")


def copied(headers: dict[str, Header]) -> None:
    value = headers.get("content", MISSING)
    if value is MISSING:
        return
    list(value.fields(",")).append("x")
"#;

/// A `get` or `pop` given an `object()` sentinel as its default gives the stored header or the
/// sentinel, and where an identity test with the sentinel fails, only the header is left: after
/// `if value is MISSING: return` or `raise`, under `is not` with the operands either way and
/// joined by `and`, also beside a test with another sentinel the call is given as its key,
/// through `ChainMap` and `MutableMapping` with `default=`, for a sentinel
/// another module binds, imported by name or read as a member of its module, for `next` and
/// `getattr` given the sentinel (also on a receiver an `isinstance` test narrowed), and for a
/// helper handing it on to `get`. Nothing where the default is a parameter declared `object`,
/// which a caller may pass anything, where the call may give another instance of `object` (a
/// helper declared `-> Header | object`, a stored value or an attribute declared `object`), for
/// a parameter defaulting to the sentinel, of no known
/// class, for a sentinel a class body binds, for a name bound twice, which is no sentinel, for `==`,
/// which runs the header's `__eq__`, on the branch where the test holds, where the value is the
/// sentinel, and for a change of a copy. The call on the narrowed value runs every
/// implementation the narrowed class has, as past a failed `isinstance` test, which keeps the
/// claim exact on a parameter annotated with a union of ordinary classes. The value a `get`,
/// `next`, `getattr` or helper gives is an item of a container or a call's result, whose class the
/// code does not establish, so those claims are heuristic. A test of a class heki does not know
/// leaves the value of no known class.
#[test]
fn mut114_rules_an_object_sentinel_out_where_an_identity_test_fails() {
    let p = Project::new("mut114_sentinel_gets");
    p.write("marks.py", "MISSING = object()\n")
        .write("sentinels.py", SENTINEL_GETS);
    let diags = diagnostics(&p, &["--select", "MUT114"]);
    let reports: Vec<(&str, &str)> = diags
        .iter()
        .map(|d| {
            (
                d["qualname"].as_str().unwrap(),
                d["certainty"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        reports,
        [
            ("instance_tested", "exact"),
            ("instance_unknown", "heuristic"),
            ("returned", "heuristic"),
            ("raised", "heuristic"),
            ("tested_apart", "heuristic"),
            ("swapped", "heuristic"),
            ("combined", "heuristic"),
            ("chained", "heuristic"),
            ("chained_apart", "heuristic"),
            ("chained_positional", "heuristic"),
            ("keyed_by_sentinel", "heuristic"),
            ("mutable", "heuristic"),
            ("imported", "heuristic"),
            ("module_member", "heuristic"),
            ("iterated", "heuristic"),
            ("attribute", "heuristic"),
            ("narrowed_holder", "heuristic"),
            ("handed_on", "heuristic"),
        ],
        "{diags:#?}"
    );
}

const OPEN_VALUE_FLOWS: &str = r#"import abc
from functools import cache, lru_cache


class Source:
    def items(self, key: str) -> list[str]:
        return []


class Provider(Source):
    @lru_cache(maxsize=None)
    def items(self, key: str) -> list[str]:
        return [key]


class Fast(Provider):
    pass


class Session:
    def __enter__(self) -> Provider: ...

    def __exit__(self, *args) -> None: ...


class Store(abc.ABC):
    @cache
    def get(self, key: str) -> list[str]:
        return [key]


class Catalog(abc.ABC):
    shared: Provider
    providers: list[Provider]

    @abc.abstractmethod
    def provider(self) -> Provider: ...

    @abc.abstractmethod
    def source(self) -> Source: ...

    @abc.abstractmethod
    def listed(self) -> list[Provider]: ...

    @property
    def current(self) -> Provider:
        return Provider()

    async def fetch(self) -> Provider:
        return Provider()

    def session(self) -> Session:
        return Session()


class Plain:
    shared: Provider

    @cache
    def get(self, key: str) -> list[str]:
        return [key]

    def provider(self) -> Provider:
        return Provider()


def make(source) -> Provider:
    return Provider()


def joined_with_new(source):
    if isinstance(source, Store):
        store = source
    else:
        store = Store()
    store.get("k").append("v")


def joined_two_open(source, other):
    if isinstance(source, Store):
        store = source
    elif isinstance(other, Store):
        store = other
    else:
        return
    store.get("k").append("v")


def joined_in_loop(sources):
    found = None
    for source in sources:
        if isinstance(source, Store):
            found = source
    if found is not None:
        found.get("k").append("v")


def call_result(source):
    if isinstance(source, Catalog):
        source.provider().items("k").append("v")


def named_result(source):
    if isinstance(source, Catalog):
        provider = source.provider()
        provider.items("k").append("v")
        return provider


def attribute(source):
    if isinstance(source, Catalog):
        source.shared.items("k").append("v")


def property_read(source):
    if isinstance(source, Catalog):
        source.current.items("k").append("v")


def held_method(source):
    if isinstance(source, Catalog):
        provider = source.provider
        provider().items("k").append("v")


def item(source):
    if isinstance(source, Catalog):
        source.providers[0].items("k").append("v")


def iterated(source):
    if isinstance(source, Catalog):
        for provider in source.providers:
            provider.items("k").append("v")


async def awaited(source):
    if isinstance(source, Catalog):
        (await source.fetch()).items("k").append("v")


def entered(source):
    if isinstance(source, Catalog):
        with source.session() as provider:
            provider.items("k").append("v")


def joined_plain(source):
    if isinstance(source, Plain):
        store = source
    else:
        store = Plain()
    store.get("k").append("v")


def rebound_after_join(source):
    if isinstance(source, Store):
        store = source
    else:
        store = Store()
    store = Store()
    store.get("k").append("v")


def plain_result(source):
    if isinstance(source, Plain):
        source.provider().items("k").append("v")
        source.shared.items("k").append("v")


def rebound_result(source):
    if isinstance(source, Catalog):
        provider = source.provider()
        provider = Provider()
        provider.items("k").append("v")


def handed_to_a_function(source):
    if isinstance(source, Catalog):
        make(source).items("k").append("v")


def decided(source):
    if isinstance(source, Catalog):
        provider = source.provider()
        if isinstance(provider, Provider):
            provider.items("k").append("v")


def decided_subclass(source):
    if isinstance(source, Catalog):
        found = source.source()
        if isinstance(found, Provider):
            found.items("k").append("v")


def decided_on_one_branch(source):
    if isinstance(source, Catalog):
        provider = source.provider()
        if isinstance(provider, Provider):
            print(provider)
        provider.items("k").append("v")


def failed_test(source):
    if isinstance(source, Catalog):
        provider = source.provider()
        if isinstance(provider, Session):
            return
        provider.items("k").append("v")


def tested_with_another(source):
    if isinstance(source, Catalog):
        provider = source.provider()
        if isinstance(provider, (Provider, Source)):
            provider.items("k").append("v")


def container_tested(source):
    if isinstance(source, Catalog):
        providers = source.listed()
        if isinstance(providers, list):
            providers[0].items("k").append("v")


def fallback(source):
    if isinstance(source, Catalog):
        provider = source.provider()
        if not isinstance(provider, Provider):
            provider = Provider()
        provider.items("k").append("v")


def fallback_past_a_subclass(source):
    if isinstance(source, Catalog):
        provider = source.provider()
        if not isinstance(provider, Fast):
            provider = Provider()
        provider.items("k").append("v")


def fallback_past_another_class(source):
    if isinstance(source, Catalog):
        provider = source.provider()
        if not isinstance(provider, Session):
            provider = Provider()
        provider.items("k").append("v")


def fallback_through_a_flag(source, ready):
    if isinstance(source, Catalog):
        provider = source.provider()
        usable = isinstance(provider, Provider) and ready
        if not usable:
            provider = Provider()
        provider.items("k").append("v")


def refreshed_through_a_flag(source, ready):
    if isinstance(source, Catalog):
        provider = source.provider()
        usable = isinstance(provider, Provider) and ready
        if not usable:
            provider = Provider()
        provider.items("k").append("v")
        if not usable:
            provider = Provider()
        provider.items("v").append("v")


def decided_through_a_flag(source, ready):
    if isinstance(source, Catalog):
        provider = source.provider()
        usable = isinstance(provider, Provider) and ready
        if usable:
            provider.items("k").append("v")
"#;

/// A value a true `isinstance` test of an ABC let through stays open where it flows: a phi
/// joining it with another value (a new instance, another open value, a value a loop carries)
/// and a value read from it through its class (a method's result, also through a bound method,
/// an attribute, a property, an item, an iterated item, an awaited result, what `with` binds),
/// whatever the declarations say, since a registered class need not define them so. A join of
/// values of an ordinary class, a value rebound to a new instance after the join, a result read
/// through an ordinary class, and the result of a function the open value is handed to keep the
/// claim exact, and so does a true test of an ordinary class that leaves only its instances
/// (also of a subclass of the declared class), also on the edge into a join with a new instance
/// (`if not isinstance(p, Provider): p = Provider()`) where the join takes the value as that
/// class or a base of it, also through a flag joining the test with another condition by `and`
/// (tested once or twice). A failed test, a test on one branch only, a test of a tuple of classes
/// leaving only one of them, a test of a container class, and a test of another class before a
/// join leave the value open after it.
#[test]
fn mut114_keeps_open_what_a_value_an_isinstance_test_left_open_flows_into() {
    let p = Project::new("mut114_open_value_flows");
    p.write("flows.py", OPEN_VALUE_FLOWS);
    let diags = diagnostics(&p, &["--select", "MUT114"]);
    let reports: Vec<(&str, u64, &str)> = diags
        .iter()
        .map(|d| {
            (
                d["qualname"].as_str().unwrap(),
                d["line"].as_u64().unwrap(),
                d["certainty"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        reports,
        [
            ("joined_with_new", 76, "heuristic"),
            ("joined_two_open", 86, "heuristic"),
            ("joined_in_loop", 95, "heuristic"),
            ("call_result", 100, "heuristic"),
            ("named_result", 106, "heuristic"),
            ("attribute", 112, "heuristic"),
            ("property_read", 117, "heuristic"),
            ("held_method", 123, "heuristic"),
            ("item", 128, "heuristic"),
            ("iterated", 134, "heuristic"),
            ("awaited", 139, "heuristic"),
            ("entered", 145, "heuristic"),
            ("joined_plain", 153, "heuristic"),
            ("rebound_after_join", 162, "exact"),
            ("plain_result", 167, "heuristic"),
            ("plain_result", 168, "heuristic"),
            ("rebound_result", 175, "exact"),
            ("handed_to_a_function", 180, "heuristic"),
            ("decided", 187, "heuristic"),
            ("decided_subclass", 194, "heuristic"),
            ("decided_on_one_branch", 202, "heuristic"),
            ("failed_test", 210, "heuristic"),
            ("tested_with_another", 217, "heuristic"),
            ("container_tested", 224, "heuristic"),
            ("fallback", 232, "heuristic"),
            ("fallback_past_a_subclass", 240, "heuristic"),
            ("fallback_past_another_class", 248, "heuristic"),
            ("fallback_through_a_flag", 257, "heuristic"),
            ("refreshed_through_a_flag", 266, "heuristic"),
            ("refreshed_through_a_flag", 269, "heuristic"),
            ("decided_through_a_flag", 277, "heuristic"),
        ],
        "{diags:#?}"
    );
}

const OPEN_VALUE_DERIVED: &str = r#"import abc
import itertools
from collections.abc import Iterator
from functools import cache
from itertools import chain


class Cached:
    @cache
    def items(self, key: str) -> list[str]:
        return [key]


class Live:
    def items(self, key: str) -> list[str]:
        return []


class Fast(Cached):
    pass


class Catalog(abc.ABC):
    name: str
    names: list[str]
    start: int
    stores: list[Fast]

    def provider(self) -> Fast | None:
        return Fast()

    def __iter__(self) -> Iterator[Fast]:
        return iter(self.stores)


class Plain:
    stores: list[Fast]


def pattern_union(source):
    if isinstance(source, Catalog):
        p = source.provider()
        match p:
            case Fast() | Live():
                p.items("k").append("v")


def either_test(source):
    if isinstance(source, Catalog):
        p = source.provider()
        if isinstance(p, Fast) or isinstance(p, Live):
            p.items("k").append("v")


def unpacked(source, key):
    if isinstance(source, Catalog):
        p, k = source.provider(), key.lower()
        p.items(k).append("v")


def first(source):
    if isinstance(source, Catalog):
        next(iter(source.stores)).items("k").append("v")


def numbered(source):
    if isinstance(source, Catalog):
        for i, store in enumerate(source.stores):
            store.items(str(i)).append("v")


def grouped(source):
    if isinstance(source, Catalog):
        groups = {"main": source.stores}
        for store in groups["main"]:
            store.items("k").append("v")


def dynamic(source):
    if isinstance(source, Catalog):
        for store in getattr(source, "stores", []):
            store.items("k").append("v")


def deferred(source):
    if isinstance(source, Catalog):
        store = source.stores[0]
        return lambda: store.items("k").append("v")


def chained(source):
    if isinstance(source, Catalog):
        for store in itertools.chain(source.stores, []):
            store.items("k").append("v")


def filtered(source):
    if isinstance(source, Catalog):
        [store for store in source.stores if store][0].items("k").append("v")


def gathered(source):
    if isinstance(source, Catalog):
        found = []
        found.append(source)
        found[0].stores[0].items("k").append("v")


def captured_pattern(source):
    if isinstance(source, Catalog):
        match source.provider():
            case (Fast() | Live()) as p:
                p.items("k").append("v")


def zipped(source, local: list[Fast]):
    if isinstance(source, Catalog):
        for store, other in zip(source.stores, local):
            store.items("k").append("v")


def iterated_itself(source):
    if isinstance(source, Catalog):
        next(iter(source)).items("k").append("v")


def grown(source):
    if isinstance(source, Catalog):
        found = []
        found += source.stores
        found[0].items(str(not source.stores)).append("v")


def paired(source):
    if isinstance(source, Catalog):
        pairs = list(zip(["k"], source.stores))
        for key, store in pairs:
            store.items(key).append("v")


def chained_after(source, local: list[Fast]):
    if isinstance(source, Catalog):
        for store in chain(local, source.stores):
            store.items("k").append("v")


def handed(source, handler):
    if isinstance(source, Catalog):
        handler(source.stores).items("k").append("v")


def pattern_one(source):
    if isinstance(source, Catalog):
        p = source.provider()
        match p:
            case Fast():
                p.items("k").append("v")


def pattern_union_plain(p: Fast | None):
    match p:
        case Fast() | Live():
            p.items("k").append("v")


def unpacked_beside(source, fast: Fast):
    if isinstance(source, Catalog):
        p, q = source.provider(), fast
        q.items("k").append("v")


def first_plain(source):
    if isinstance(source, Plain):
        next(iter(source.stores)).items("k").append("v")


def deferred_plain(source):
    if isinstance(source, Catalog):
        store = Fast()
        return lambda: store.items("k").append("v")


def filtered_plain(source):
    if isinstance(source, Plain):
        [store for store in source.stores if store][0].items("k").append("v")


def pair(source, local: Fast):
    if isinstance(source, Catalog):
        stores = source.provider(), local
        stores[1].items("k").append("v")


def zipped_beside(source, local: list[Fast]):
    if isinstance(source, Catalog):
        for store, other in zip(source.stores, local):
            other.items("k").append("v")


def ordered(source, local: list[Fast]):
    if isinstance(source, Catalog):
        for store in sorted(local, key=id, reverse=bool(source.stores)):
            store.items("k").append("v")


def looked_up(source, registry: dict[str, Fast], local: Fast):
    if isinstance(source, Catalog):
        registry.get(source.name, local).items("k").append("v")


def zipped_counted(source, local: list[Fast]):
    if isinstance(source, Catalog):
        for i, (store, other) in enumerate(zip(source.stores, local)):
            other.items(str(i)).append("v")


def seeded(source, primary: Fast, backup: Fast):
    if isinstance(source, Catalog):
        for label, store in [(str(source.name), primary), ("backup", backup)]:
            store.items(label).append("v")


def deferred_tested(source):
    if isinstance(source, Catalog):
        store = source.stores[0]

        def refresh():
            local = store
            if isinstance(local, Fast):
                local.items("k").append("v")

        return refresh


def numbered_from(source, local: list[Fast]):
    if isinstance(source, Catalog):
        for i, store in enumerate(local, source.start):
            store.items(str(i)).append("v")


def paired_names(source, local: list[Fast]):
    if isinstance(source, Catalog):
        for store, name in list(zip(local, source.names)):
            store.items(name).append("v")


def indexed(source, local: Fast):
    if isinstance(source, Catalog):
        by_name = {source.name: local}
        by_name[source.name].items("k").append("v")


def labeled(source, local: Fast, backup: Fast):
    if isinstance(source, Catalog):
        for name, store in [(source.name, local), ("backup", backup)]:
            store.items(name).append("v")
"#;

/// A value read from one a true `isinstance` test of an ABC let through stays open where it is
/// unpacked from a tuple display or from what `zip` yields, read back from a dict display, handed
/// by position to a builtin or a library function (`next(iter(...))`, `enumerate`, `getattr`,
/// `itertools.chain`, also after another argument, `list(zip(...))`), collected by a
/// comprehension (appended to the list it builds, or, before Python 3.12, in a frame of its own),
/// added to a list with `+=`, or captured by a lambda, and so does the tested value appended to a
/// list or iterated itself. A call of a callable of unknown class it is handed claims nothing.
/// Class patterns of several classes (`case Fast() | Live():`, also with `as`, and two tests
/// joined by `or`) decide only that the value is one of them, so the class it held before them
/// stays open. One class pattern decides the class, also of a copy in a nested function of a value
/// it reads from a closure cell, and a value of an ordinary class keeps the claim exact through the
/// same flows: the patterns, the item beside an open one in a tuple display, also one bound to a
/// name, or in what iterating `zip` yields, a builtin call, a lambda capturing a new instance, a
/// comprehension, a call handed the open value by keyword (`sorted(..., reverse=...)`) or a method
/// looking it up (`registry.get(key, ...)`), a call whose callee fixes a builtin scalar result
/// (`str(...)`) beside an ordinary value in a display, and an open value of a builtin scalar class
/// or holding only such values (`enumerate(local, source.start)`, `zip(local, source.names)`, a
/// key or a label read from it in a display). What `enumerate(zip(...))` yields holds the open
/// column and the other alike.
#[test]
fn mut114_keeps_open_what_is_derived_from_a_value_an_isinstance_test_left_open() {
    let p = Project::new("mut114_open_value_derived");
    p.write("derived.py", OPEN_VALUE_DERIVED);
    let expected: &[(&str, u64, &str)] = &[
        ("pattern_union", 45, "heuristic"),
        ("either_test", 52, "heuristic"),
        ("unpacked", 58, "heuristic"),
        ("first", 63, "heuristic"),
        ("numbered", 69, "heuristic"),
        ("grouped", 76, "heuristic"),
        ("dynamic", 82, "heuristic"),
        ("deferred.<locals>.<lambda>", 88, "heuristic"),
        ("chained", 94, "heuristic"),
        ("filtered", 99, "heuristic"),
        ("gathered", 106, "heuristic"),
        ("captured_pattern", 113, "heuristic"),
        ("zipped", 119, "heuristic"),
        ("iterated_itself", 124, "heuristic"),
        ("grown", 131, "heuristic"),
        ("paired", 138, "heuristic"),
        ("chained_after", 144, "heuristic"),
        ("pattern_one", 157, "heuristic"),
        ("pattern_union_plain", 163, "exact"),
        ("unpacked_beside", 169, "heuristic"),
        ("first_plain", 174, "heuristic"),
        ("deferred_plain.<locals>.<lambda>", 180, "heuristic"),
        ("filtered_plain", 185, "heuristic"),
        ("pair", 191, "heuristic"),
        ("zipped_beside", 197, "heuristic"),
        ("ordered", 203, "heuristic"),
        ("looked_up", 208, "heuristic"),
        ("zipped_counted", 214, "heuristic"),
        ("seeded", 220, "heuristic"),
        ("deferred_tested.<locals>.refresh", 230, "heuristic"),
        ("numbered_from", 238, "heuristic"),
        ("paired_names", 244, "heuristic"),
        ("indexed", 250, "heuristic"),
        ("labeled", 256, "heuristic"),
    ];
    // Before Python 3.12 a comprehension runs in a frame of its own, called with what it
    // iterates, instead of appending to a list in the function.
    for target in [&[][..], &["--target-version", "py311"][..]] {
        let mut args = vec!["--select", "MUT114"];
        args.extend_from_slice(target);
        let diags = diagnostics(&p, &args);
        let reports: Vec<(&str, u64, &str)> = diags
            .iter()
            .map(|d| {
                (
                    d["qualname"].as_str().unwrap(),
                    d["line"].as_u64().unwrap(),
                    d["certainty"].as_str().unwrap(),
                )
            })
            .collect();
        assert_eq!(reports, expected, "{target:?} {diags:#?}");
    }
}

const OPEN_VALUE_HANDED: &str = r#"import abc
from functools import cache


class Cached:
    @cache
    def items(self, key: str) -> list[str]:
        return [key]


class Fast(Cached):
    pass


class Catalog(abc.ABC):
    name: str
    store: Fast
    stores: list[Fast]

    def provider(self) -> Fast:
        return Fast()

    def fill(self, found: list[Fast]) -> None:
        found.append(self.store)


class Plain:
    stores: list[Fast]

    def provider(self) -> Fast:
        return Fast()


class Registry(dict[str, Fast]):
    pass


def add(found, store=None):
    found.append(store)
    raise ValueError


def add_at(found, store):
    found.insert(0, store)


def check(found, stores):
    if len(found) > len(stores[0].items("k")):
        raise ValueError


def chosen(source):
    if isinstance(source, Catalog):
        return source.provider()
    return Fast()


def chosen_plain(source):
    if isinstance(source, Plain):
        return source.provider()
    return Fast()


def summed(source):
    if isinstance(source, Catalog):
        return sum(len(store.items("k").pop()) for store in source.stores)


def defaulted(source, local: Fast):
    if isinstance(source, Catalog):
        found = {"local": local}
        found.get("remote", source.store).items("k").append("v")


def shared(source, kept: set[Fast]):
    if isinstance(source, Catalog):
        for store in kept.intersection(source.stores):
            store.items("k").append("v")


def popped(source, registry: Registry):
    if isinstance(source, Catalog):
        registry.pop("main", source.store).items("k").append("v")


def numbered_pairs(source, keys: list[str]):
    if isinstance(source, Catalog):
        for i, (store, key) in enumerate(zip(source.stores, keys)):
            store.items(key).append(str(i))


def named(source):
    if isinstance(source, Catalog):
        dict(main=source.store)["main"].items("k").append("v")


def inserted(source, local: Fast):
    if isinstance(source, Catalog):
        found = [local]
        add_at(found, source.store)
        found[0].items("k").append("v")


def handed(source, local: Fast, handler):
    if isinstance(source, Catalog):
        found = [local]
        handler(found, source.store)
        found[0].items("k").append("v")


def filled(source, local: Fast):
    if isinstance(source, Catalog):
        found = [local]
        source.fill(found)
        found[0].items("k").append("v")


def indirect(source):
    chosen(source).items("k").append("v")


def recovered(source, local: Fast):
    if isinstance(source, Catalog):
        found = [local]
        try:
            add(found, store=source.store)
        except ValueError:
            found[-1].items("k").append("v")


def replaced(source):
    if isinstance(source, Catalog):
        local = [Fast()]
        local[0] = source.stores[0]
        local[0].items("k").append("v")


def summed_plain(source):
    if isinstance(source, Plain):
        return sum(len(store.items("k").pop()) for store in source.stores)


def summed_tested(source):
    if isinstance(source, Catalog):
        return sum(len(store.items("k").pop()) for store in source.stores if isinstance(store, Fast))


def defaulted_plain(source, local: Fast, other: Fast):
    if isinstance(source, Catalog):
        found = {"local": local}
        found.get(source.name, other).items("k").append("v")


def popped_plain(source, registry: Registry, local: Fast):
    if isinstance(source, Catalog):
        registry.pop(source.name, local).items("k").append("v")


def named_plain(source, local: Fast):
    if isinstance(source, Catalog):
        dict(main=local)["main"].items(source.name).append("v")


def checked(source, local: Fast):
    if isinstance(source, Catalog):
        found = [local]
        check(found, source.stores)
        found[0].items("k").append("v")


def indirect_plain(source):
    chosen_plain(source).items("k").append("v")


def recovered_plain(source, local: Fast, other: Fast):
    if isinstance(source, Catalog):
        found = [local]
        try:
            add(found, store=other)
        except ValueError:
            found[-1].items(source.name).append("v")


def replaced_plain(source):
    if isinstance(source, Catalog):
        local = [Fast()]
        local[0] = Fast()
        local[0].items(source.name).append("v")


class Sink:
    def add(self, found, store, first=True):
        pass


class LocalSink(Sink):
    @staticmethod
    def add(found, store, first=True):
        found.insert(0, store)


def overridden(source, local: Fast, sink: Sink):
    if isinstance(source, Catalog):
        found = [local]
        sink.add(found, source.store)
        found[0].items("k").append("v")
"#;

const OPEN_VALUE_HANDED_CALLER: &str = r#"from handed import chosen, chosen_plain


def elsewhere(source):
    chosen(source).items("k").append("v")


def elsewhere_plain(source):
    chosen_plain(source).items("k").append("v")
"#;

/// A value read from one a true `isinstance` test of an ABC let through stays open where a call
/// of library code is handed it, by position or by keyword, and gives it back: a method of a
/// display (`found.get(key, default)`, `kept.intersection(...)`), one a project `dict` subclass
/// inherits (`registry.pop(key, default)`), a library class (`dict(main=...)`). It stays open in
/// the scope of a generator expression iterating it, in a display handed beside it to a project
/// function that appends or inserts it (also where that function then raises and the caller
/// catches it, and through a static method a subclass overrides an instance method with), to a
/// callable of unknown class, or to a method of the open value itself, and in what a function
/// returns of a value its own test left open, for a caller in the same module or in another one.
/// The same flows keep the claim exact for a value of an ordinary class, an open value of a
/// builtin scalar class (a key, a label) beside one, a display handed beside an open value to a
/// project function that only reads what it is handed, and a true test of an ordinary class
/// inside the generator expression.
#[test]
fn mut114_keeps_open_what_a_call_or_a_nested_scope_is_handed_of_an_open_value() {
    let p = Project::new("mut114_open_value_handed");
    p.write("handed.py", OPEN_VALUE_HANDED);
    p.write("caller.py", OPEN_VALUE_HANDED_CALLER);
    let expected: &[(&str, &str, u64, &str)] = &[
        ("caller.py", "elsewhere", 5, "heuristic"),
        ("caller.py", "elsewhere_plain", 9, "heuristic"),
        ("handed.py", "summed.<locals>.<genexpr>", 66, "heuristic"),
        ("handed.py", "defaulted", 72, "heuristic"),
        ("handed.py", "shared", 78, "heuristic"),
        ("handed.py", "popped", 83, "heuristic"),
        ("handed.py", "numbered_pairs", 89, "heuristic"),
        ("handed.py", "named", 94, "heuristic"),
        ("handed.py", "inserted", 101, "heuristic"),
        ("handed.py", "handed", 108, "heuristic"),
        ("handed.py", "filled", 115, "heuristic"),
        ("handed.py", "indirect", 119, "heuristic"),
        ("handed.py", "recovered", 128, "heuristic"),
        ("handed.py", "replaced", 135, "heuristic"),
        (
            "handed.py",
            "summed_plain.<locals>.<genexpr>",
            140,
            "heuristic",
        ),
        (
            "handed.py",
            "summed_tested.<locals>.<genexpr>",
            145,
            "heuristic",
        ),
        ("handed.py", "defaulted_plain", 151, "heuristic"),
        ("handed.py", "popped_plain", 156, "heuristic"),
        ("handed.py", "named_plain", 161, "heuristic"),
        ("handed.py", "checked", 168, "heuristic"),
        ("handed.py", "indirect_plain", 172, "heuristic"),
        ("handed.py", "recovered_plain", 181, "heuristic"),
        ("handed.py", "replaced_plain", 188, "heuristic"),
        ("handed.py", "overridden", 206, "heuristic"),
    ];
    let diags = diagnostics(&p, &["--select", "MUT114"]);
    let mut reports: Vec<(&str, &str, u64, &str)> = diags
        .iter()
        .map(|d| {
            (
                d["path"].as_str().unwrap(),
                d["qualname"].as_str().unwrap(),
                d["line"].as_u64().unwrap(),
                d["certainty"].as_str().unwrap(),
            )
        })
        .collect();
    reports.sort_unstable_by_key(|r| (r.0, r.2));
    assert_eq!(reports, expected, "{diags:#?}");
}

const STANDARD_LIBRARY_ABC_BASES: &str = r#"import io
from contextlib import ExitStack
from enum import Enum
from functools import cache
from importlib.abc import MetaPathFinder
from importlib.resources.abc import Traversable
from threading import Thread


class Stream(io.RawIOBase):
    @cache
    def names(self, key: str) -> list[str]:
        return [key]


class Stack(ExitStack):
    @cache
    def names(self, key: str) -> list[str]:
        return [key]


class Finder(MetaPathFinder):
    @cache
    def names(self, key: str) -> list[str]:
        return [key]


class Resource(Traversable):
    @cache
    def names(self, key: str) -> list[str]:
        return [key]


class Worker(Thread):
    @cache
    def names(self, key: str) -> list[str]:
        return [key]


class Color(Enum):
    RED = 1

    @cache
    def names(self, key: str) -> list[str]:
        return [key]


def stream(source):
    if isinstance(source, Stream):
        source.names("k").append("v")


def stack(source):
    if isinstance(source, Stack):
        source.names("k").append("v")


def finder(source):
    if isinstance(source, Finder):
        source.names("k").append("v")


def resource(source):
    if isinstance(source, Resource):
        source.names("k").append("v")


def worker(source):
    if isinstance(source, Worker):
        source.names("k").append("v")


def color(source):
    if isinstance(source, Color):
        source.names("k").append("v")
"#;

/// A class deriving from a standard library class the bundled stubs define with
/// `metaclass=ABCMeta` (`io.RawIOBase`, `importlib.abc.MetaPathFinder`, `contextlib.ExitStack`
/// through a private base) or as a protocol (`importlib.resources.abc.Traversable`) is made by
/// `abc.ABCMeta`, so a true `isinstance` test of it leaves the value open. A class deriving from
/// `threading.Thread` or from `enum.Enum`, whose metaclass does not derive from `abc.ABCMeta`,
/// keeps the claim exact.
#[test]
fn mut114_reads_the_metaclass_the_stubs_name_for_a_standard_library_base() {
    let p = Project::new("mut114_standard_library_abc_bases");
    p.write("streams.py", STANDARD_LIBRARY_ABC_BASES);
    let diags = diagnostics(&p, &["--select", "MUT114"]);
    let reports: Vec<(&str, &str)> = diags
        .iter()
        .map(|d| {
            (
                d["qualname"].as_str().unwrap(),
                d["certainty"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        reports,
        [
            ("stream", "heuristic"),
            ("stack", "heuristic"),
            ("finder", "heuristic"),
            ("resource", "heuristic"),
            ("worker", "exact"),
            ("color", "exact"),
        ],
        "{diags:#?}"
    );
}

const OPEN_VALUE_LOST_MODELS: &str = r#"from abc import ABC
from functools import cache


class Store:
    def __init__(self, source=None):
        self.source = source

    @cache
    def rows(self, key: str) -> list[str]:
        return [key]


class Live:
    def rows(self, key):
        return []


class Catalog(ABC):
    name: str
    store: Store


@Catalog.register
class Plugin:
    name = "plugin"
    store = Live()
"#;

const OPEN_VALUE_LOST_HELPERS: &str = r#"import models
from models import Catalog, Store


def keep(x):
    return x


def choose(source: Catalog, fallback: Store) -> Store:
    return source.store or fallback


def second(source: Catalog, fallback: Store) -> Store:
    return fallback


def build(source) -> Store:
    return Store(source)


def apply(make, value):
    return make(value)


def add(stores, source):
    if isinstance(source, Catalog):
        stores.append(source.store)


def add_given(stores, store):
    stores.append(store)


def add_fallback(stores, source, fallback):
    if isinstance(source, Catalog):
        fallback = source.store
    stores.append(fallback)


def populate(stores):
    stores.append(Store())


def add_qualified(stores, source):
    if isinstance(source, models.Catalog):
        stores.append(source.store)


def add_checked(stores, store):
    if isinstance(store, Store):
        stores.append(store)


class Registry:
    def replace(self, stores, *, main=None):
        stores["main"] = main


class Sink:
    @staticmethod
    def put(found, store):
        pass


class LocalSink(Sink):
    @classmethod
    def put(cls, found, store):
        found.insert(0, store)
"#;

const OPEN_VALUE_LOST: &str = r#"from helpers import (
    Registry,
    Sink,
    add,
    add_checked,
    add_fallback,
    add_given,
    add_qualified,
    build,
    choose,
    keep,
    populate,
    second,
)
from models import Catalog, Store


def returned(source):
    if isinstance(source, Catalog):
        keep(source.store).rows("a").append("v")


def part(source):
    if isinstance(source, Catalog):
        choose(source, Store()).rows("a").append("v")


def helper(source, local: Store):
    stores = [local]
    add(stores, source)
    stores[-1].rows("a").append("v")


def alias(source, local: Store):
    if isinstance(source, Catalog):
        stores = [local]
        push = stores.append
        push(source.store)
        stores[-1].rows("a").append("v")


def item(source, registry: Registry, local: Store):
    if isinstance(source, Catalog):
        stores = {"main": local}
        registry.replace(stores, main=source.store)
        stores["main"].rows("a").append("v")


def through_class(source, sink: type[Sink], local: Store):
    if isinstance(source, Catalog):
        found = [local]
        sink.put(found, source.store)
        found[0].rows("a").append("v")


def merged(source, local: Store):
    stores = [local]
    add_fallback(stores, source, fallback=Store())
    stores[-1].rows("a").append("v")


def qualified(source, local: Store):
    stores = [local]
    add_qualified(stores, source)
    stores[-1].rows("a").append("v")


def returned_plain(source, local: Store):
    if isinstance(source, Catalog):
        keep(local).rows(source.name).append("v")


def part_plain(source, local: Store):
    if isinstance(source, Catalog):
        second(source, local).rows("a").append("v")


def built(source):
    if isinstance(source, Catalog):
        build(source).rows("a").append("v")


def constructed(source):
    if isinstance(source, Catalog):
        Store(source.store).rows("a").append("v")


def helper_plain(source, local: Store, other: Store):
    stores = [local]
    add_given(stores, other)
    stores[-1].rows(source.name).append("v")


def alias_plain(source, local: Store, other: Store):
    if isinstance(source, Catalog):
        stores = [local]
        push = stores.append
        push(other)
        stores[-1].rows(source.name).append("v")


def item_plain(source, registry: Registry, local: Store, other: Store):
    if isinstance(source, Catalog):
        stores = {"main": local}
        registry.replace(stores, main=other)
        stores["main"].rows(source.name).append("v")


def populated(local: Store):
    stores = [local]
    populate(stores)
    stores[-1].rows("a").append("v")


def checked(local: Store, other: Store):
    stores = [local]
    add_checked(stores, other)
    stores[-1].rows("a").append("v")
"#;

/// A receiver read from a list or a dict, or from what a helper returns, has the class that code
/// put into the container or the return, which heki may not follow in full: a helper of another
/// module may hand back the value a true `isinstance` test of an ABC let through, append it, or
/// store it by item. So the change of what its cached method returns is heuristic, whether such
/// a value went in or not. An instance the function constructs by calling its class by name
/// keeps the claim exact.
#[test]
fn mut114_a_receiver_read_from_a_container_or_a_helper_is_heuristic() {
    let p = Project::new("mut114_open_value_lost");
    p.write("models.py", OPEN_VALUE_LOST_MODELS);
    p.write("helpers.py", OPEN_VALUE_LOST_HELPERS);
    p.write("lost.py", OPEN_VALUE_LOST);
    let expected: &[(&str, u64, &str)] = &[
        ("returned", 20, "heuristic"),
        ("part", 25, "heuristic"),
        ("helper", 31, "heuristic"),
        ("alias", 39, "heuristic"),
        ("item", 46, "heuristic"),
        ("through_class", 53, "heuristic"),
        ("merged", 59, "heuristic"),
        ("qualified", 65, "heuristic"),
        ("returned_plain", 70, "heuristic"),
        ("part_plain", 75, "heuristic"),
        ("built", 80, "heuristic"),
        ("constructed", 85, "exact"),
        ("helper_plain", 91, "heuristic"),
        ("alias_plain", 99, "heuristic"),
        ("item_plain", 106, "heuristic"),
        ("populated", 112, "heuristic"),
        ("checked", 118, "heuristic"),
    ];
    let diags = diagnostics(&p, &["--select", "MUT114"]);
    let mut reports: Vec<(&str, u64, &str)> = diags
        .iter()
        .map(|d| {
            assert_eq!(d["path"], "lost.py", "{diags:#?}");
            (
                d["qualname"].as_str().unwrap(),
                d["line"].as_u64().unwrap(),
                d["certainty"].as_str().unwrap(),
            )
        })
        .collect();
    reports.sort_unstable_by_key(|r| r.1);
    assert_eq!(reports, expected, "{diags:#?}");
}

const PLUGIN_HELPERS: &str = r#"from abc import ABC
from functools import cache


class Store:
    @cache
    def rows(self, key: str) -> list:
        return [key]


class Live:
    def rows(self, key):
        return []


class Catalog(ABC):
    store: Store


@Catalog.register
class Plugin:
    store = Live()


def keep(x):
    return x


def choose(src: Catalog, s: Store) -> Store:
    return src.store or s


def add(stores, src):
    if isinstance(src, Catalog):
        stores.append(src.store)


def returned(src):
    if isinstance(src, Catalog):
        keep(src.store).rows("a").append(1)


def part(src):
    if isinstance(src, Catalog):
        choose(src, Store()).rows("a").append(2)


def helper(src):
    stores = [Store()]
    add(stores, src)
    stores[-1].rows("a").append(3)


def alias(src):
    if isinstance(src, Catalog):
        stores = [Store()]
        push = stores.append
        push(src.store)
        stores[-1].rows("a").append(4)


class Registry:
    def replace(self, stores, *, main=None):
        stores["main"] = main


def item(src, registry: Registry):
    if isinstance(src, Catalog):
        stores = {"main": Store()}
        registry.replace(stores, main=src.store)
        stores["main"].rows("a").append(5)
"#;

const PLUGIN_OVERRIDES: &str = r#"from abc import ABC
from functools import cache

class Store:
    def __init__(self, source=None):
        self.source = source

    @cache
    def rows(self, key):
        return [key]

class Live:
    def rows(self, key):
        return []

class Catalog(ABC):
    store: Store

@Catalog.register
class Plugin:
    store = Live()

def register(emit, store):
    emit(store)

def callback(source):
    if isinstance(source, Catalog):
        items = []
        push = items.append
        push(Store())
        register(push, source.store)
        items[-1].rows(1).append(2)

def add(items, source, fallback):
    if isinstance(source, Catalog):
        fallback = source.store
    items.append(fallback)

def merged(source):
    items = [Store()]
    add(items, source, fallback=Store())
    items[-1].rows(1).append(2)

def insert(cls, items, store):
    items.insert(0, store)

class Sink:
    @staticmethod
    def put(items, store):
        pass

class Local(Sink):
    put = classmethod(insert)

def override(source, sink: type[Sink]):
    if isinstance(source, Catalog):
        items = [Store()]
        sink.put(items, source.store)
        items[0].rows(1).append(2)

class Remote(Sink):
    pass

def prepend(items, store):
    items.insert(0, store)

Remote.put = staticmethod(prepend)

def first(other):
    items = [Store()]
    push = items.append
    push(other)
    items[0].rows(1).append(2)

def populate(items):
    items.append(Store())

def fresh():
    items = [Store()]
    populate(items)
    items[-1].rows(1).append(2)

def build(source):
    return Store(source)

def wrap(source) -> Store:
    return build(source)

def factory(source):
    if isinstance(source, Catalog):
        wrap(source.store).rows(1).append(2)

def before():
    items = [Store()]
    items[0].rows(1).append(2)
    populate(items)
    return items
"#;

const PLUGIN_FORWARDS: &str = r#"from abc import ABC
from functools import cache

class Store:
    def __init__(self, src=None):
        self.src = src

    @cache
    def rows(self, key):
        return [key]

class Live:
    def rows(self, key):
        return []

class Catalog(ABC):
    store: Store

@Catalog.register
class Plugin:
    store = Live()

def add(xs, src):
    if isinstance(src, Catalog):
        xs.append(src.store)

def collect(xs, src):
    add(xs, src)

def forwarded(src):
    xs = [Store()]
    collect(xs, src)
    xs[-1].rows(1).append(2)

def stage(xs, src):
    batch = []
    match src:
        case Catalog():
            batch.append(src.store)
    xs.extend(batch)

def staged(src):
    xs = [Store()]
    stage(xs, src)
    xs[-1].rows(1).append(2)

def replace(xs, src):
    xs[0] = src.store

def replaced(src):
    if isinstance(src, Catalog):
        xs = [Store()]
        replace(xs, src)
        xs[0].rows(1).append(2)

def emit(push, src):
    if isinstance(src, Catalog):
        push(src.store)

def callback(src):
    xs = [Store()]
    emit(xs.append, src)
    xs[-1].rows(1).append(2)

class Sink:
    @staticmethod
    def add(xs, src): pass

def insert(cls, xs, src):
    if isinstance(src, Catalog):
        xs.append(src.store)

class Local(Sink):
    add = classmethod(insert)

class Other(Sink): pass
Other.add = staticmethod(add)

def assigned(sink: type[Sink], src):
    xs = [Store()]
    sink.add(xs, src)
    xs[-1].rows(1).append(2)

class Request:
    catalog: Catalog
    def __init__(self, catalog):
        self.catalog = catalog

def request(src) -> Request:
    return Request(src)

def wrapped(src):
    if isinstance(src, Catalog):
        request(src).catalog.store.rows(1).append(2)

def mixed():
    xs = [Store()]
    push = xs.append
    push(Live())
    xs[-1].rows(1).append(2)

def choose(src, fallback) -> Catalog:
    candidates = list()
    if src is not None:
        candidates.append(src)
    candidates.append(fallback)
    return candidates[0]

def selected(src, fallback):
    if isinstance(src, Catalog):
        choose(src, fallback).store.rows(1).append(2)

def add_store(xs, obj):
    if isinstance(obj, Store):
        xs.append(obj)

def ordinary(obj):
    xs = [Store()]
    add_store(xs, obj)
    xs[-1].rows(1).append(2)

def build(src):
    return Store(src)

def resolve(src) -> Store:
    return build(src)

def resolved(src):
    if isinstance(src, Catalog):
        resolve(src).rows(1).append(2)
"#;

const PLUGIN_HANDOFFS: &str = r#"from abc import ABC
from functools import cache

class Store:
    @cache
    def rows(self, key: str) -> list[str]:
        return [key]

class Live:
    def rows(self, key):
        return []

class Catalog(ABC):
    store: Store

@Catalog.register
class Plugin:
    store = Live()

Source = Catalog

def collect(xs, obj):
    if isinstance(obj, Source):
        xs.append(obj.store)

def via_alias(local: Store, obj):
    xs = [local]
    collect(xs, obj)
    xs[-1].rows("a").append("v")

def add(xs, obj):
    if isinstance(obj, Catalog):
        xs.append(obj.store)

def populate(xs, obj):
    add(xs, obj)

def via_wrapper(local: Store, obj):
    xs = [local]
    populate(xs, obj)
    xs[-1].rows("a").append("v")

def merge(xs, obj):
    batch = []
    if isinstance(obj, Catalog):
        batch.append(obj.store)
    xs.extend(batch)

def via_batch(local: Store, obj):
    xs = [local]
    merge(xs, obj)
    xs[-1].rows("a").append("v")

def replace(xs, obj):
    xs[0] = obj.store

def via_item(local: Store, obj):
    if isinstance(obj, Catalog):
        xs = [local]
        replace(xs, obj)
        xs[0].rows("a").append("v")

class Sink:
    @staticmethod
    def add(xs, item): pass

def insert(cls, xs, item):
    xs.append(item)

class Local(Sink):
    add = classmethod(insert)

def via_override(local: Store, obj, sink: type[Sink]):
    if isinstance(obj, Catalog):
        xs = [local]
        sink.add(xs, obj.store)
        xs[-1].rows("a").append("v")

class Installed(Sink):
    pass

def install(xs, item):
    xs.append(item)

Installed.add = staticmethod(install)

def via_push(local: Store, obj):
    if isinstance(obj, Catalog):
        xs = [local]
        push = xs.append
        def add_one(item):
            push(item)
        add_one(obj.store)
        xs[-1].rows("a").append("v")

class Holder:
    def __init__(self, store: Store):
        self.store = store

def via_holder(local: Store, obj):
    if isinstance(obj, Catalog):
        Holder(obj.store).store.rows("a").append("v")
"#;

const PLUGIN_CHOICES: &str = r#"from abc import ABC
from functools import cache

class Store:
    @cache
    def rows(self, key: str) -> list[str]:
        return [key]

class Live:
    def rows(self, key):
        return []

class Catalog(ABC):
    store: Store

@Catalog.register
class Plugin:
    store = Live()

def add_store(xs, obj: Store | Catalog):
    if not isinstance(obj, Catalog):
        xs.append(obj)

def negative(local: Store, obj: Store | Catalog):
    xs = [local]
    add_store(xs, obj)
    xs[-1].rows("a").append("v")

def add_checked(xs, obj, kind=Store):
    if isinstance(obj, kind):
        xs.append(obj)

def checked(local: Store, obj: Store):
    xs = [local]
    add_checked(xs, obj)
    xs[-1].rows("a").append("v")

def second(obj, fallback: Store) -> Store:
    return fallback

def choose(obj, fallback: Store) -> Store:
    return second(obj, fallback)

def forwarded(local: Store, obj):
    if isinstance(obj, Catalog):
        choose(obj, local).rows("a").append("v")
"#;

const PLUGIN_KEYWORDS: &str = r#"from abc import ABC
from functools import cache


class Store:
    @cache
    def items(self, key):
        return [key]


class Catalog(ABC):
    store: Store


@Catalog.register
class Plugin:
    class Remote:
        def items(self, key):
            return []
    store = Remote()


class Registry:
    def add(self, found, store):
        pass


def insert(cls, found, store):
    found.insert(0, store)


class Local(Registry):
    add = classmethod(insert)


def update(source, registry: Registry):
    if isinstance(source, Catalog):
        found = [Store()]
        registry.add(found, store=source.store)
        found[0].items("k").append("v")
"#;

const PLUGIN_NESTED: &str = r#"from abc import ABC
from functools import cache


class Store:
    @cache
    def items(self, key):
        return [key]


class Catalog(ABC):
    store: Store


@Catalog.register
class Plugin:
    class Remote:
        def items(self, key):
            return []
    store = Remote()


class Registry:
    def add(self, found, store):
        pass


class Local(Registry):
    pass


def insert(found, store):
    found.insert(0, store)


Local.add = staticmethod(insert)


def update(source, registry: Registry):
    if isinstance(source, Catalog):
        found = [Store()]
        registry.add(found, store=source.store)
        found[0].items("k").append("v")
"#;

const PLAIN_LISTS: &str = r#"from functools import cache


class Store:
    @cache
    def rows(self, key: str) -> list:
        return [key]


class Live:
    def rows(self, key):
        return []


def alias_plain():
    stores = [Store()]
    push = stores.append
    push(Live())
    stores[-1].rows("a").append(4)


def put(stores, store):
    stores["main"] = store


def item_plain():
    stores = {"main": Store()}
    put(stores, Live())
    stores["main"].rows("a").append(5)


def item_local():
    stores = {"main": Store()}
    stores["main"] = Live()
    stores["main"].rows("a").append(6)
"#;

/// A receiver of a cached call that a value a true `isinstance` test of an ABC let through may
/// reach through code heki does not follow in full (a helper handing it on, appending it to a
/// list or extending one with it, storing it by item or keyword, a callback, a class method
/// replacing a static method, a class bound after the class body) leaves the change of what the
/// cached method returns heuristic, and so does any receiver read from a list, a dict, or what a
/// call returns, ABC or not.
#[test]
fn mut114_a_receiver_code_may_hand_on_is_heuristic() {
    let p = Project::new("mut114_handed_receivers");
    p.write("plugin_helpers.py", PLUGIN_HELPERS);
    p.write("plugin_overrides.py", PLUGIN_OVERRIDES);
    p.write("plugin_forwards.py", PLUGIN_FORWARDS);
    p.write("plugin_handoffs.py", PLUGIN_HANDOFFS);
    p.write("plugin_choices.py", PLUGIN_CHOICES);
    p.write("plugin_keywords.py", PLUGIN_KEYWORDS);
    p.write("plugin_nested.py", PLUGIN_NESTED);
    p.write("plain_lists.py", PLAIN_LISTS);
    let expected: &[(&str, &str, u64, &str)] = &[
        ("plain_lists.py", "alias_plain", 19, "heuristic"),
        ("plain_lists.py", "item_plain", 29, "heuristic"),
        ("plain_lists.py", "item_local", 35, "heuristic"),
        ("plugin_choices.py", "negative", 27, "heuristic"),
        ("plugin_choices.py", "checked", 36, "heuristic"),
        ("plugin_choices.py", "forwarded", 46, "heuristic"),
        ("plugin_forwards.py", "forwarded", 33, "heuristic"),
        ("plugin_forwards.py", "staged", 45, "heuristic"),
        ("plugin_forwards.py", "replaced", 54, "heuristic"),
        ("plugin_forwards.py", "callback", 63, "heuristic"),
        ("plugin_forwards.py", "assigned", 82, "heuristic"),
        ("plugin_forwards.py", "wrapped", 94, "heuristic"),
        ("plugin_forwards.py", "mixed", 100, "heuristic"),
        ("plugin_forwards.py", "selected", 111, "heuristic"),
        ("plugin_forwards.py", "ordinary", 120, "heuristic"),
        ("plugin_forwards.py", "resolved", 130, "heuristic"),
        ("plugin_handoffs.py", "via_alias", 29, "heuristic"),
        ("plugin_handoffs.py", "via_wrapper", 41, "heuristic"),
        ("plugin_handoffs.py", "via_batch", 52, "heuristic"),
        ("plugin_handoffs.py", "via_item", 61, "heuristic"),
        ("plugin_handoffs.py", "via_override", 77, "heuristic"),
        ("plugin_handoffs.py", "via_push", 94, "heuristic"),
        ("plugin_handoffs.py", "via_holder", 102, "heuristic"),
        ("plugin_helpers.py", "returned", 40, "heuristic"),
        ("plugin_helpers.py", "part", 45, "heuristic"),
        ("plugin_helpers.py", "helper", 51, "heuristic"),
        ("plugin_helpers.py", "alias", 59, "heuristic"),
        ("plugin_helpers.py", "item", 71, "heuristic"),
        ("plugin_keywords.py", "update", 40, "heuristic"),
        ("plugin_nested.py", "update", 43, "heuristic"),
        ("plugin_overrides.py", "merged", 42, "heuristic"),
        ("plugin_overrides.py", "override", 59, "heuristic"),
        ("plugin_overrides.py", "first", 73, "heuristic"),
        ("plugin_overrides.py", "fresh", 81, "heuristic"),
        ("plugin_overrides.py", "factory", 91, "heuristic"),
        ("plugin_overrides.py", "before", 95, "heuristic"),
    ];
    let diags = diagnostics(&p, &["--select", "MUT114"]);
    let mut reports: Vec<(&str, &str, u64, &str)> = diags
        .iter()
        .map(|d| {
            (
                d["path"].as_str().unwrap(),
                d["qualname"].as_str().unwrap(),
                d["line"].as_u64().unwrap(),
                d["certainty"].as_str().unwrap(),
            )
        })
        .collect();
    reports.sort_unstable_by_key(|r| (r.0, r.2));
    assert_eq!(reports, expected, "{diags:#?}");
}

const ESTABLISHED_RECEIVERS: &str = r#"from abc import ABC
from functools import cache


class Store:
    @cache
    def rows(self, key: str) -> list[str]:
        return [key]

    def own(self, key: str) -> None:
        self.rows(key).append("v")


class Local(Store):
    def own(self, key: str) -> None:
        super().rows(key).append("v")


class Remote(Store):
    pass


class Index:
    @classmethod
    @cache
    def names(cls, key: str) -> list[str]:
        return [key]


class Base(ABC):
    @cache
    def rows(self, key: str) -> list[str]:
        return [key]


def either(store: Local | Remote, key: str) -> None:
    store.rows(key).append("v")


def nullable(store: Store | None, key: str) -> None:
    if store is not None:
        store.rows(key).append("v")


def kind(index: type[Index], key: str) -> None:
    index.names(key).append("v")


def abstract(base: Base, key: str) -> None:
    base.rows(key).append("v")


def tested(source, key: str) -> None:
    if isinstance(source, Store):
        source.rows(key).append("v")


def held(stores: dict[str, Store], key: str) -> None:
    stores[key].rows(key).append("v")



def narrowed(store: Store, key: str) -> None:
    if isinstance(store, Base):
        store.rows(key).append("v")


def joined(store: Store, key: str) -> None:
    kept = Store()
    if isinstance(store, Base):
        kept = store
    kept.rows(key).append("v")


def bound(source, key: str) -> None:
    match source:
        case (Local() | Remote()) as store:
            store.rows(key).append("v")


def copied(source, key: str) -> None:
    if isinstance(source, Store):
        store = source
        store.rows(key).append("v")


def listed(stores: list[Local], key: str) -> None:
    store = stores[0]
    match store:
        case Local() | Remote():
            store.rows(key).append("v")
"#;

const ANNOTATED_BOUNDARY: &str = r#"from abc import ABC
from functools import cache

class Store:
    @cache
    def rows(self, key: str) -> list[str]:
        return [key]

class Live:
    def rows(self, key):
        return []

class Catalog(ABC):
    store: Store

@Catalog.register
class Plugin:
    store = Live()

def use(local: Store):
    local.rows("a").append("v")

def caller(obj):
    if isinstance(obj, Catalog):
        use(obj.store)

class Box:
    def __init__(self):
        self.store: Store = Store()

def put(box: Box, obj):
    if isinstance(obj, Catalog):
        box.store = obj.store

def via_attr(box: Box):
    box.store.rows("a").append("v")

def ann_param(c: Catalog):
    c.store.rows("a").append("v")

def via_self_attr_ok(box: Box):
    s = Store()
    s.rows("a").append("v")
"#;

/// `MUT114` is exact where the code at the call establishes the class of the receiver: `self`,
/// `super()`, a parameter annotated with classes that only they and their subclasses pass to
/// `isinstance` (a union of them, `type[C]`, `C | None` past a test of `None`), a value a true
/// `isinstance` test or a class pattern of ordinary classes decides where its class before the
/// test is unknown (also through the name the pattern binds or a copy made under the test), and
/// an instance the function constructs. A pattern on a value read from a list leaves it as heki
/// inferred it, joined with the pattern's classes, so that report is heuristic. A
/// parameter annotated with an ABC, an item of a dict, and an attribute of an annotated parameter
/// leave "Every implementation" open with `receiver-class-not-established`, and so does an
/// annotated parameter past a true test of an ABC, also joined with a new instance after it. An annotation holds
/// whatever reaches the parameter (R2), so a value an ABC test let through, handed to a parameter
/// annotated with an ordinary class, is exact there (`use`).
#[test]
fn mut114_is_exact_only_where_the_code_establishes_the_receivers_class() {
    let p = Project::new("mut114_established_receivers");
    p.write("receivers.py", ESTABLISHED_RECEIVERS);
    p.write("annotated_boundary.py", ANNOTATED_BOUNDARY);
    let expected: &[(&str, &str, u64, &str)] = &[
        ("annotated_boundary.py", "use", 21, "exact"),
        ("annotated_boundary.py", "via_attr", 36, "heuristic"),
        ("annotated_boundary.py", "ann_param", 39, "heuristic"),
        ("annotated_boundary.py", "via_self_attr_ok", 43, "exact"),
        ("receivers.py", "Store.own", 11, "exact"),
        ("receivers.py", "Local.own", 16, "exact"),
        ("receivers.py", "either", 37, "exact"),
        ("receivers.py", "nullable", 42, "exact"),
        ("receivers.py", "kind", 46, "exact"),
        ("receivers.py", "abstract", 50, "heuristic"),
        ("receivers.py", "tested", 55, "exact"),
        ("receivers.py", "held", 59, "heuristic"),
        ("receivers.py", "narrowed", 65, "heuristic"),
        ("receivers.py", "joined", 72, "heuristic"),
        ("receivers.py", "bound", 78, "exact"),
        ("receivers.py", "copied", 84, "exact"),
        ("receivers.py", "listed", 91, "heuristic"),
    ];
    let diags = diagnostics(&p, &["--select", "MUT114"]);
    let mut reports: Vec<(&str, &str, u64, &str)> = diags
        .iter()
        .map(|d| {
            (
                d["path"].as_str().unwrap(),
                d["qualname"].as_str().unwrap(),
                d["line"].as_u64().unwrap(),
                d["certainty"].as_str().unwrap(),
            )
        })
        .collect();
    reports.sort_unstable_by_key(|r| (r.0, r.2));
    assert_eq!(reports, expected, "{diags:#?}");
    let open = vec!["Every implementation: receiver-class-not-established".to_owned()];
    let premises: Vec<(String, String, Vec<String>)> = open_premise_reports(&p)
        .into_iter()
        .filter(|(_, certainty, _)| certainty == "heuristic")
        .collect();
    assert_eq!(
        premises,
        [
            ("via_attr".to_owned(), "heuristic".to_owned(), open.clone()),
            ("ann_param".to_owned(), "heuristic".to_owned(), open.clone()),
            ("abstract".to_owned(), "heuristic".to_owned(), open.clone()),
            ("held".to_owned(), "heuristic".to_owned(), open.clone()),
            ("narrowed".to_owned(), "heuristic".to_owned(), open.clone()),
            (
                "joined".to_owned(),
                "heuristic".to_owned(),
                vec![
                    "Same object: not-the-result-on-every-path".to_owned(),
                    open[0].clone(),
                ],
            ),
            ("listed".to_owned(), "heuristic".to_owned(), open),
        ]
    );
}

const OPEN_INSTANCE_TESTS: &str = r#"import collections.abc
import enum
from abc import ABC, ABCMeta
from collections import OrderedDict
from contextlib import AbstractContextManager
from functools import cache
from threading import Thread
from typing import Generic, Protocol, TypeIs, TypeVar

from vendored_orm import ModelBase, Table

MISSING = object()
T = TypeVar("T")


class HeaderMeta(type):
    def __instancecheck__(cls, obj):
        return True


class Header(metaclass=HeaderMeta):
    @classmethod
    @cache
    def fields(cls, sep: str) -> list[str]:
        return sep.split(",")


class Plain:
    @classmethod
    @cache
    def fields(cls, sep: str) -> list[str]:
        return sep.split(",")


class Boxed(Generic[T]):
    @cache
    def fields(self, sep: str) -> list[str]:
        return sep.split(",")


class Singleton(type):
    instances: dict[type, object] = {}

    def __call__(cls):
        if cls not in cls.instances:
            cls.instances[cls] = super().__call__()
        return cls.instances[cls]


class Settings(metaclass=Singleton):
    @cache
    def fields(self, sep: str) -> list[str]:
        return sep.split(",")


class RecordMeta(ModelBase):
    pass


class Record(metaclass=RecordMeta):
    @cache
    def fields(self, sep: str) -> list[str]:
        return sep.split(",")


class ChoiceMeta(enum.EnumMeta):
    pass


class Choices(enum.Enum, metaclass=ChoiceMeta):
    @cache
    def fields(self, sep: str) -> list[str]:
        return sep.split(",")


class Direct(metaclass=ModelBase):
    @cache
    def fields(self, sep: str) -> list[str]:
        return sep.split(",")


class Rows(Table):
    @cache
    def fields(self, sep: str) -> list[str]:
        return sep.split(",")


class Job(Thread):
    @cache
    def fields(self, sep: str) -> list[str]:
        return sep.split(",")


class Ordered(OrderedDict):
    @cache
    def fields(self, sep: str) -> list[str]:
        return sep.split(",")


class CheckedMeta(type):
    def __subclasscheck__(cls, other):
        return hasattr(other, "fields")


class Checked(metaclass=CheckedMeta):
    @cache
    def fields(self, sep: str) -> list[str]:
        return sep.split(",")


class PatchedMeta(type):
    pass


PatchedMeta.__instancecheck__ = lambda cls, obj: True


class Patched(metaclass=PatchedMeta):
    @cache
    def fields(self, sep: str) -> list[str]:
        return sep.split(",")


def make_base():
    return type("Made", (), {})


Made = make_base()


class Model(Made):
    @cache
    def fields(self, sep: str) -> list[str]:
        return sep.split(",")


class Other:
    def fields(self, sep: str) -> list[str]:
        return [sep]


class Catalog(ABC):
    @cache
    def items(self, key: str) -> list[str]:
        return [key]


class LiveCatalog:
    def items(self, key: str) -> list[str]:
        return [key]


class Indexed(metaclass=ABCMeta):
    @cache
    def items(self, key: str) -> list[str]:
        return [key]


class PluginMeta(ABCMeta):
    pass


class Plugin(metaclass=PluginMeta):
    @cache
    def items(self, key: str) -> list[str]:
        return [key]


class Sized(collections.abc.Sized):
    def __len__(self) -> int:
        return 0

    @cache
    def items(self, key: str) -> list[str]:
        return [key]


class Session(AbstractContextManager):
    def __exit__(self, *args):
        return None

    @cache
    def items(self, key: str) -> list[str]:
        return [key]


class Base(ABC):
    @cache
    def items(self, key: str) -> list[str]:
        return [key]


class Child(Base):
    pass


class Mixin:
    @cache
    def items(self, key: str) -> list[str]:
        return [key]


class Mixed(Mixin, ABC):
    pass


class Shared:
    pass


class Stocked(Catalog, Shared):
    pass


class Registry:
    kinds: dict[str, type] = {}

    @classmethod
    def register(cls, kind):
        cls.kinds[kind.__name__] = kind
        return kind

    @cache
    def items(self, key: str) -> list[str]:
        return [key]


@Registry.register
class Listed(Registry):
    pass


def meta_unknown(value):
    if isinstance(value, Header):
        value.fields(",").append("x")


def meta_known(value: Header | Other):
    if isinstance(value, Header):
        value.fields(",").append("x")


def plain(value):
    if isinstance(value, Plain):
        value.fields(",").append("x")


def generic(value):
    if isinstance(value, Boxed):
        value.fields(",").append("x")


def singleton(value):
    if isinstance(value, Settings):
        value.fields(",").append("x")


def enum_meta(value):
    if isinstance(value, Choices):
        value.fields(",").append("x")


def direct_meta(value):
    if isinstance(value, Direct):
        value.fields(",").append("x")


def library_meta(value):
    if isinstance(value, Record):
        value.fields(",").append("x")


def library_base(value):
    if isinstance(value, Rows):
        value.fields(",").append("x")


def made(value):
    if isinstance(value, Model):
        value.fields(",").append("x")


def threaded(value):
    if isinstance(value, Job):
        value.fields(",").append("x")


def ordered(value):
    if isinstance(value, Ordered):
        value.fields(",").append("x")


def subclass_checked(value):
    if isinstance(value, Checked):
        value.fields(",").append("x")


def patched_meta(value):
    if isinstance(value, Patched):
        value.fields(",").append("x")


def abstract(source):
    if isinstance(source, Catalog):
        source.items("new").append("x")


def abstract_known(source: Catalog | LiveCatalog):
    if isinstance(source, Catalog):
        source.items("new").append("x")


def abstract_past_sentinel(rows: dict[str, object]):
    value = rows.get("main", MISSING)
    if value is MISSING:
        return
    if isinstance(value, Catalog):
        value.items("new").append("x")


def abstract_matched(source):
    match source:
        case Catalog():
            source.items("new").append("x")


def is_catalog(source) -> TypeIs[Catalog]:
    return isinstance(source, Catalog)


def declared(source):
    if is_catalog(source):
        source.items("new").append("x")


def abstract_failed(source: Catalog | Other):
    if isinstance(source, Other):
        return
    source.items("new").append("x")


def by_metaclass(source):
    if isinstance(source, Indexed):
        source.items("new").append("x")


def by_derived_metaclass(source):
    if isinstance(source, Plugin):
        source.items("new").append("x")


def collection(source):
    if isinstance(source, Sized):
        source.items("new").append("x")


def context(source):
    if isinstance(source, Session):
        source.items("new").append("x")


def inherited(source):
    if isinstance(source, Child):
        source.items("new").append("x")


def mixin(source):
    if isinstance(source, Mixin):
        source.items("new").append("x")


def own_register(source):
    if isinstance(source, Registry):
        source.items("new").append("x")


def tested_apart(source: Mixin | Catalog):
    if isinstance(source, Mixin):
        source.items("new").append("x")
    elif isinstance(source, Catalog):
        print(source)


def still_open(source):
    if isinstance(source, Catalog):
        if isinstance(source, Other):
            return
        source.items("new").append("x")


def open_then_ordinary(source):
    if isinstance(source, Catalog) and isinstance(source, Shared):
        source.items("new").append("x")


class Fields(Protocol):
    def fields(self, sep: str) -> list[str]: ...


class CachedRow(tuple):
    @cache
    def fields(self, sep: str) -> list[str]:
        return sep.split(",")


def matched_sequence(row: CachedRow | Fields):
    match row:
        case [_, *_]:
            row.fields(",").append("x")
"#;

/// A conditional cache decorator caches when every branch is a cache (`@lru_cache(128) if c
/// else lru_cache(4096)`), and the claim is exact when each branch, by its own arguments, keeps
/// results, also over lines. With a branch that keeps no result there is no report, and two
/// caches stacked on one function leave the claim heuristic.
#[test]
fn mut114_reads_a_conditional_cache_decorator_on_every_branch() {
    let p = Project::new("mut114_conditional_cache");
    p.write(
        "sized.py",
        r#"import os
from functools import lru_cache


def traced(fn):
    return fn


@lru_cache(maxsize=128) if os.getenv("DEBUG") else lru_cache(maxsize=4096)
def both(key: str) -> list[str]:
    return key.split(",")


@lru_cache(maxsize=128) if os.getenv("DEBUG") else traced
def one(key: str) -> list[str]:
    return key.split(",")


@(
    lru_cache(maxsize=128, typed=True)
    if os.getenv("LOW_MEMORY")
    else lru_cache(maxsize=4096, typed=True)
)
def sized(key: str) -> list[str]:
    return key.split(",")


@lru_cache(maxsize=None)
@lru_cache(maxsize=4096)
def stacked(key: str) -> list[str]:
    return key.split(",")


def change_both():
    both("a").append("b")


def change_one():
    one("a").append("b")


def change_sized():
    sized("a").append("b")


def change_stacked():
    stacked("a").append("b")
"#,
    );
    let diags = diagnostics(&p, &["--select", "MUT114"]);
    let reports: Vec<(&str, &str)> = diags
        .iter()
        .map(|d| {
            (
                d["qualname"].as_str().unwrap(),
                d["certainty"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        reports,
        [
            ("change_both", "exact"),
            ("change_sized", "exact"),
            ("change_stacked", "heuristic"),
        ],
        "{diags:#?}"
    );
}

/// A true `isinstance` test leaves a value of no known class, or of a class the test does not
/// take, an instance of the tested class and its subclasses only where no other class passes
/// the test. `abc.ABCMeta` passes a class registered with the tested class, which code heki does
/// not see may register, and a metaclass may define `__instancecheck__`, so a call on the value
/// may run another class's method and the claim is heuristic: for an ABC (also of
/// `metaclass=ABCMeta`, a metaclass deriving from it, a `collections.abc` base, a standard
/// library base the bundled stubs derive from `abc.ABC`, a project base), past a failed
/// identity test with a sentinel and under a class pattern, for a class whose base heki cannot
/// name or the bundled stubs do not hold, whose metaclass is unknown, and for one whose
/// metaclass derives from a library metaclass heki does not read. An ordinary class, a generic
/// one, one deriving from a standard library class made by `type` (also one the stubs derive
/// from a builtin, as `OrderedDict` from `dict`), a plain mixin of an ABC, a
/// class whose metaclass only makes its instances (a singleton) or only checks subclasses, and
/// a class with its own `register` method keep the claim exact, and so do a function declared
/// `-> TypeIs[C]`, whose declaration heki takes as an annotation, a failed test leaving an ABC,
/// and a test of an ordinary class beside a test of an ABC on another branch. A failed test, or
/// a true test of an ordinary class, past a true test of an ABC leaves the value open.
#[test]
fn mut114_keeps_a_value_open_past_an_isinstance_test_another_class_may_pass() {
    let p = Project::new("mut114_open_instance_tests");
    p.write("catalogs.py", OPEN_INSTANCE_TESTS);
    let diags = diagnostics(&p, &["--select", "MUT114"]);
    let reports: Vec<(&str, &str)> = diags
        .iter()
        .map(|d| {
            (
                d["qualname"].as_str().unwrap(),
                d["certainty"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        reports,
        [
            ("meta_unknown", "heuristic"),
            ("meta_known", "heuristic"),
            ("plain", "exact"),
            ("generic", "exact"),
            ("singleton", "exact"),
            ("enum_meta", "heuristic"),
            ("direct_meta", "heuristic"),
            ("library_meta", "heuristic"),
            ("library_base", "heuristic"),
            ("made", "heuristic"),
            ("threaded", "exact"),
            ("ordered", "exact"),
            ("subclass_checked", "exact"),
            ("patched_meta", "heuristic"),
            ("abstract", "heuristic"),
            ("abstract_known", "heuristic"),
            ("abstract_past_sentinel", "heuristic"),
            ("abstract_matched", "heuristic"),
            ("declared", "exact"),
            ("abstract_failed", "heuristic"),
            ("by_metaclass", "heuristic"),
            ("by_derived_metaclass", "heuristic"),
            ("collection", "heuristic"),
            ("context", "heuristic"),
            ("inherited", "heuristic"),
            ("mixin", "exact"),
            ("own_register", "exact"),
            ("tested_apart", "heuristic"),
            ("still_open", "heuristic"),
            ("open_then_ordinary", "heuristic"),
            ("matched_sequence", "heuristic"),
        ],
        "{diags:#?}"
    );
}

/// The cache a decorator names where the module binds its name on more than one path: an import
/// and a `def` under an `if`, two imports switched by the environment, an import and its
/// `ImportError` fallback (also of the standard library: a name a newer Python added may be
/// missing). The name holds one object or the other, so no exact claim rests on the import. A
/// `def` under `if TYPE_CHECKING:` never runs, and a name imported once keeps the claim.
#[test]
fn mut114_names_no_cache_a_name_bound_on_several_paths() {
    let use_parts = "\n\n@DECORATOR\ndef parts(s: str) -> list[str]:\n    return s.split()\n\n\ndef update():\n    parts(\"a\").append(\"b\")\n";
    let p = Project::new("mut114_several_paths");
    for (module, head, decorator) in [
        (
            "rebound",
            "import os\nfrom functools import lru_cache\n\nif os.getenv(\"DISABLE_CACHE\"):\n\n    def lru_cache(maxsize):\n        return lambda f: f\n",
            "lru_cache(1024)",
        ),
        (
            "switched",
            "import os\n\nif os.environ.get(\"NO_CACHE\"):\n    from compat import cache\nelse:\n    from functools import cache\n",
            "cache",
        ),
        (
            "vendored",
            "try:\n    from cachetools.func import lru_cache\nexcept ImportError:\n    from functools import lru_cache\n",
            "lru_cache(1024)",
        ),
        (
            "stdlib",
            "try:\n    from functools import cache\nexcept ImportError:\n\n    def cache(f):\n        return f\n",
            "cache",
        ),
        (
            "typed",
            "from typing import TYPE_CHECKING, Callable, TypeVar\n\nif TYPE_CHECKING:\n    F = TypeVar(\"F\", bound=Callable)\n\n    def cache(f: F) -> F: ...\n\nelse:\n    from functools import cache\n",
            "cache",
        ),
        (
            "single",
            "from functools import lru_cache\n",
            "lru_cache(1024)",
        ),
    ] {
        p.write(
            &format!("{module}.py"),
            &format!("{head}{}", use_parts.replace("DECORATOR", decorator)),
        );
    }
    p.write("compat.py", "def cache(f):\n    return f\n");
    let diags = diagnostics(&p, &["--select", "MUT114"]);
    let reports: Vec<(&str, u64, &str)> = diags
        .iter()
        .map(|d| {
            (
                d["path"].as_str().unwrap(),
                d["line"].as_u64().unwrap(),
                d["certainty"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        reports,
        [("single.py", 10, "exact"), ("typed.py", 18, "exact")],
        "{diags:#?}"
    );
}

/// A call on a class the module defines in both branches of an `if` (a platform switch) runs the
/// method each definition's bases give: with `Fresh` on one branch and `Cached` on the other, the
/// cached method is one target among two, through an annotated parameter, an instance of exactly
/// the class, and a subclass of it in another module. Both branches reaching the cached method
/// are a heuristic claim too, also through `super()` in a subclass (heki reads the body of the
/// last statement only), and a class defined once keeps it. A branch whose base heki knows nothing
/// of (a library imported in a `try` block, the MROs past those heki lists) or whose library
/// method the catalog says nothing of (`dict.get` through `super()`) adds no target, and the
/// cached method of the others is a heuristic claim. Beside a library method the catalog
/// describes (`ftplib.FTP.nlst`), the call runs the last statement's, the cached one: heuristic.
/// A value the last statement's class binds of its own is no method heki follows: no report.
#[test]
fn mut114_resolves_a_method_on_each_definition_of_a_class() {
    let p = Project::new("mut114_class_on_paths");
    p.write(
        "base.py",
        "from functools import cache\n\n\nclass Cached:\n    @cache\n    def parts(self, s: str) -> list[str]:\n        return s.split()\n\n\nclass Fresh:\n    def parts(self, s: str) -> list[str]:\n        return s.split()\n\n\nclass Mixin:\n    pass\n",
    );
    let switched = |bases: [&str; 2], body: &str| {
        format!(
            "import sys\n\nfrom base import Cached, Fresh, Mixin\n\nif sys.platform == \"linux\":\n\n    class Parser({}):\n        pass\n\nelse:\n\n    class Parser({}):\n        pass\n\n\n{body}",
            bases[0], bases[1]
        )
    };
    let annotated = "def update(p: Parser):\n    p.parts(\"a\").append(\"b\")\n";
    let built = "def update():\n    p = Parser()\n    p.parts(\"a\").append(\"b\")\n";
    p.write("switched.py", &switched(["Fresh", "Cached"], annotated));
    p.write("exact.py", &switched(["Fresh", "Cached"], built));
    p.write("same.py", &switched(["Cached", "Cached, Mixin"], annotated));
    // The last statement binds the name to a value of its own, which the call runs there.
    p.write(
        "attribute.py",
        "import sys\n\nfrom base import Cached\n\nif sys.platform == \"linux\":\n\n    class Parser(Cached):\n        pass\n\nelse:\n\n    class Parser:\n        parts = staticmethod(str.split)\n\n\ndef update():\n    Parser().parts(\"a\").append(\"b\")\n",
    );
    p.write(
        "sub.py",
        "from switched import Parser\n\n\nclass Mine(Parser):\n    pass\n\n\ndef update(p: Mine):\n    p.parts(\"a\").append(\"b\")\n",
    );
    p.write(
        "single.py",
        "from base import Cached\n\n\nclass Parser(Cached):\n    pass\n\n\ndef update(p: Parser):\n    p.parts(\"a\").append(\"b\")\n",
    );
    // `super()` in a subclass finds `dict.get` on one branch, the cached `get` on the other, or
    // the cached `get` on both.
    let store = |bases: &str| {
        format!(
            "import sys\nfrom functools import cache\n\n\nclass Cached:\n    @cache\n    def get(self, key: str) -> list[str]:\n        return key.split()\n\n\nclass Mixin:\n    pass\n\n\nif sys.platform == \"win32\":\n\n    class Store({bases}):\n        pass\n\nelse:\n\n    class Store(Cached):\n        pass\n\n\nclass Client(Store):\n    def update(self, key):\n        super().get(key).append(\"x\")\n"
        )
    };
    p.write("super_dict.py", &store("dict"));
    p.write("super_same.py", &store("Cached, Mixin"));
    let mut deep = String::from("import sys\n\nfrom base import Cached\n\n");
    for i in 1..=5 {
        deep.push_str(&format!("\nclass M{i}:\n    pass\n\n"));
    }
    deep.push_str("\nif sys.platform == \"linux\":\n");
    for (i, base) in ["Cached", "L1", "L2", "L3", "L4"].iter().enumerate() {
        deep.push_str(&format!("\n    class L{}({base}):\n        pass\n", i + 1));
    }
    deep.push_str("\nelse:\n");
    for (i, base) in ["Cached", "L1", "L2", "L3", "L4"].iter().enumerate() {
        let n = i + 1;
        deep.push_str(&format!("\n    class L{n}({base}, M{n}):\n        pass\n"));
    }
    deep.push_str("\n\ndef update(p: L5):\n    p.parts(\"a\").append(\"b\")\n");
    p.write("deep.py", &deep);
    p.write(
        "fallback.py",
        "from base import Cached\n\ntry:\n    from fastparser import NativeParser\n\n    class Parser(NativeParser):\n        pass\n\nexcept ImportError:\n\n    class Parser(Cached):\n        pass\n\n\ndef update(p: Parser):\n    p.parts(\"a\").append(\"b\")\n",
    );
    // The other branch takes `nlst` from `ftplib.FTP`: the call runs the last statement's, the
    // cached one.
    p.write(
        "ftp.py",
        "import ftplib\nimport os\nfrom functools import cache\n\n\nclass CachedFTP(ftplib.FTP):\n    @cache\n    def nlst(self) -> list[str]:\n        return super().nlst()\n\n\nif os.getenv(\"NO_CACHE\"):\n\n    class Client(ftplib.FTP):\n        pass\n\nelse:\n\n    class Client(CachedFTP):\n        pass\n\n\ndef files(client: Client):\n    names = client.nlst()\n    names.sort()\n    return names\n",
    );
    let diags = diagnostics(&p, &["--select", "MUT114"]);
    let reports: Vec<(&str, &str)> = diags
        .iter()
        .map(|d| {
            (
                d["path"].as_str().unwrap(),
                d["certainty"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        reports,
        [
            ("deep.py", "heuristic"),
            ("exact.py", "heuristic"),
            ("fallback.py", "heuristic"),
            ("ftp.py", "heuristic"),
            ("same.py", "heuristic"),
            ("single.py", "exact"),
            ("sub.py", "heuristic"),
            ("super_dict.py", "heuristic"),
            ("super_same.py", "heuristic"),
            ("switched.py", "heuristic"),
        ],
        "{diags:#?}"
    );
}

/// The method `Store.export` changing in place what the cached `rows` returns, for the modules
/// below to bind.
const BORROWED_STORE: &str = r#"from functools import cache


class Store:
    @cache
    def rows(self, key):
        return [key]

    def export(self):
        self.rows(1).append(2)
"#;

/// The class body of another class binds the method (`dump = Store.export`): `Live().dump()` runs
/// it on a `Live`, whose own `rows` is no cache.
const BORROWED_IN_MODULE: &str = r#"from functools import cache


class Store:
    @cache
    def rows(self, key):
        return [key]

    def export(self):
        self.rows(1).append(2)


class Live:
    dump = Store.export

    def rows(self, key):
        return [key]
"#;

/// Another module's class binds it, wrapped in `staticmethod`: `Live.export(live)` runs it on
/// whatever its caller passes.
const BORROWED_STATIC: &str = r#"from pkg.static_store import Store


class Live:
    export = staticmethod(Store.export)

    def rows(self, key):
        return [key]
"#;

/// Another module's class binds it, read off a subclass that inherits it.
const BORROWED_VIA_SUBCLASS: &str = r#"from pkg.sub_store import Store


class Sub(Store):
    pass


class Live:
    export = Sub.export

    def rows(self, key):
        return [key]
"#;

/// A sibling of the class binds it: both derive from `Base`, whose `rows` is no cache.
const BORROWED_BY_SIBLING: &str = r#"from functools import cache


class Base:
    def rows(self, key):
        return [key]


class Store(Base):
    @cache
    def rows(self, key):
        return [key]

    def export(self):
        self.rows(1).append(2)


class Other(Base):
    export = Store.export
"#;

/// The method is decorated: what the class holds still runs it on the instance it is bound to.
const BORROWED_DECORATED: &str = r#"import functools
from functools import cache


def logged(f):
    @functools.wraps(f)
    def inner(*args, **kwargs):
        return f(*args, **kwargs)

    return inner


class Store:
    @cache
    def rows(self, key):
        return [key]

    @logged
    def export(self):
        self.rows(1).append(2)


class Live:
    export = Store.export

    def rows(self, key):
        return [key]
"#;

/// The neighbours that keep the receiver: a subclass binding the method under another name, a
/// subclass inheriting it, and a class method another class binds, which reading it off its
/// class binds to that class.
const BORROWED_NEIGHBOURS: &str = r#"from functools import cache


class Kept:
    @cache
    def rows(self, key):
        return [key]

    def export(self):
        self.rows(1).append(2)


class KeptSub(Kept):
    dump = Kept.export


class Inherited:
    @cache
    def rows(self, key):
        return [key]

    def export(self):
        self.rows(1).append(2)


class InheritedSub(Inherited):
    pass


class Builder:
    @classmethod
    @cache
    def rows(cls, key):
        return [key]

    @classmethod
    def build(cls):
        cls.rows(1).append(2)


class Live:
    build = Builder.build

    @classmethod
    def rows(cls, key):
        return [key]
"#;

/// A test module's class binds the method: production code never runs it on a `FakeStore`.
const BORROWED_IN_TESTS: &str = r#"from pkg.tested_store import Store


class FakeStore:
    export = Store.export

    def rows(self, key):
        return [key]
"#;

#[test]
fn mut114_a_method_another_class_binds_has_an_open_receiver() {
    let p = Project::new("mut114_borrowed_methods");
    p.write("pkg/__init__.py", "");
    p.write("pkg/in_module.py", BORROWED_IN_MODULE);
    p.write("pkg/static_store.py", BORROWED_STORE);
    p.write("pkg/static_live.py", BORROWED_STATIC);
    p.write("pkg/sub_store.py", BORROWED_STORE);
    p.write("pkg/sub_live.py", BORROWED_VIA_SUBCLASS);
    p.write("pkg/sibling.py", BORROWED_BY_SIBLING);
    p.write("pkg/decorated.py", BORROWED_DECORATED);
    p.write("pkg/neighbours.py", BORROWED_NEIGHBOURS);
    p.write("pkg/tested_store.py", BORROWED_STORE);
    p.write("tests/test_fakes.py", BORROWED_IN_TESTS);
    let expected: &[(&str, &str, u64, &str)] = &[
        ("pkg/decorated.py", "Store.export", 20, "heuristic"),
        ("pkg/in_module.py", "Store.export", 10, "heuristic"),
        ("pkg/neighbours.py", "Kept.export", 10, "exact"),
        ("pkg/neighbours.py", "Inherited.export", 23, "exact"),
        ("pkg/neighbours.py", "Builder.build", 38, "exact"),
        ("pkg/sibling.py", "Store.export", 15, "heuristic"),
        ("pkg/static_store.py", "Store.export", 10, "heuristic"),
        ("pkg/sub_store.py", "Store.export", 10, "heuristic"),
        ("pkg/tested_store.py", "Store.export", 10, "exact"),
    ];
    let diags = diagnostics(&p, &["--select", "MUT114"]);
    let mut reports: Vec<(&str, &str, u64, &str)> = diags
        .iter()
        .map(|d| {
            (
                d["path"].as_str().unwrap(),
                d["qualname"].as_str().unwrap(),
                d["line"].as_u64().unwrap(),
                d["certainty"].as_str().unwrap(),
            )
        })
        .collect();
    reports.sort_unstable_by_key(|r| (r.0, r.2));
    assert_eq!(reports, expected, "{diags:#?}");
    // The receiver may be another object: a call through it may run code heki does not list.
    let open = vec!["Every implementation: incomplete-targets".to_owned()];
    let premises: Vec<(String, String, Vec<String>)> = open_premise_reports(&p)
        .into_iter()
        .filter(|(_, certainty, _)| certainty == "heuristic")
        .collect();
    let heuristic = |qualname: &str| (qualname.to_owned(), "heuristic".to_owned(), open.clone());
    assert_eq!(premises, vec![heuristic("Store.export"); 5]);
}

/// A class outside the method's family takes `Store.export` after its body or through a call:
/// each module below holds `BORROWED_STORE`'s class (line 10 changes the cached list) with the
/// lines that hand the method a receiver of another class.
const TAKEN_ELSEWHERE: &[(&str, &str, &str)] = &[
    // A store on the class object after its body.
    (
        "pkg/stored.py",
        "",
        "class Live:\n    def rows(self, key):\n        return [key]\n\n\nLive.export = Store.export\n",
    ),
    // A method passing its own `self` to the method read off the class.
    (
        "pkg/own_self.py",
        "",
        "class Live:\n    def rows(self, key):\n        return [key]\n\n    def dump(self):\n        Store.export(self)\n",
    ),
    // The same store by `setattr`.
    (
        "pkg/set_store.py",
        "",
        "class Live:\n    def rows(self, key):\n        return [key]\n\n\nsetattr(Live, \"export\", Store.export)\n",
    ),
    // A dataclass field whose default the class keeps as its attribute.
    (
        "pkg/field_store.py",
        "from dataclasses import dataclass, field\n",
        "@dataclass\nclass Live:\n    export: object = field(default=Store.export, init=False)\n\n    def rows(self, key):\n        return [key]\n",
    ),
    // A class decorator storing it on the class it gets.
    (
        "pkg/decorated_store.py",
        "",
        "def borrow(cls):\n    cls.export = Store.export\n    return cls\n",
    ),
    // A static method of a class it gets, which any object may be passed to.
    (
        "pkg/static_copy.py",
        "",
        "def borrow(cls):\n    cls.dump = staticmethod(Store.export)\n    return cls\n",
    ),
    // A local name holding it, called with another `self`.
    (
        "pkg/local_name.py",
        "",
        "class Live:\n    def rows(self, key):\n        return [key]\n\n    def dump(self):\n        export = Store.export\n        export(self)\n",
    ),
    // A receiver of another class.
    (
        "pkg/typed_receiver.py",
        "",
        "class Live:\n    def rows(self, key):\n        return [key]\n\n\ndef dump(live: Live):\n    Store.export(live)\n",
    ),
    // A receiver of any class.
    (
        "pkg/any_receiver.py",
        "",
        "def dump(live):\n    Store.export(live)\n",
    ),
    // `functools.partial` and `types.MethodType` binding one.
    (
        "pkg/partial_live.py",
        "import functools\n",
        "class Live:\n    def rows(self, key):\n        return [key]\n\n\ndef bind(live: Live):\n    return functools.partial(Store.export, live)\n",
    ),
    // The receiver comes with the call of the `partial`.
    (
        "pkg/partial_called.py",
        "import functools\n",
        "class Live:\n    def rows(self, key):\n        return [key]\n\n\ndef dump(live: Live):\n    export = functools.partial(Store.export)\n    export(live)\n",
    ),
    // The same by `types.MethodType`.
    (
        "pkg/method_type.py",
        "from types import MethodType\n",
        "class Live:\n    def rows(self, key):\n        return [key]\n\n\ndef bind(live: Live):\n    return MethodType(Store.export, live)\n",
    ),
    // The receiver comes out of a list.
    (
        "pkg/starred.py",
        "",
        "def dump(args):\n    Store.export(*args)\n",
    ),
    // The name is a constant of the module.
    (
        "pkg/constant_name.py",
        "",
        "class Live:\n    def rows(self, key):\n        return [key]\n\n\nNAME = \"export\"\nsetattr(Live, NAME, getattr(Store, NAME))\n",
    ),
    // Any member, read under a computed name.
    (
        "pkg/computed_name.py",
        "",
        "class Live:\n    def rows(self, key):\n        return [key]\n\n\ndef borrow(name):\n    setattr(Live, name, getattr(Store, name))\n",
    ),
    // Any member, read from the namespace of the class.
    (
        "pkg/namespace.py",
        "",
        "class Live:\n    def rows(self, key):\n        return [key]\n\n\ndef borrow(name):\n    setattr(Live, name, vars(Store)[name])\n",
    ),
    // A class body binding it on one branch.
    (
        "pkg/conditional.py",
        "import os\n",
        "class Live:\n    export = Store.export if os.getenv(\"EXTENDED\") else None\n\n    def rows(self, key):\n        return [key]\n",
    ),
    // A class body binding it with another name.
    (
        "pkg/paired.py",
        "",
        "class Live:\n    export, label = Store.export, \"live\"\n\n    def rows(self, key):\n        return [key]\n",
    ),
    // The module stores another function under the name once the class body has read it.
    (
        "pkg/replaced_after.py",
        "",
        "class Live:\n    def rows(self, key):\n        return [key]\n\n    export = Store.export\n\n\ndef skip(self):\n    pass\n\n\nStore.export = skip\n",
    ),
    // A class body reading it off a subclass that overrides it on one platform, for type checkers
    // alone, or by a method handing its `self` on there.
    (
        "pkg/platform.py",
        "import sys\n",
        "class Local(Store):\n    if sys.platform == \"win32\":\n\n        def export(self):\n            pass\n\n\nclass Live:\n    def rows(self, key):\n        return [key]\n\n    export = Local.export\n",
    ),
    (
        "pkg/type_checking.py",
        "from typing import TYPE_CHECKING\n",
        "class Local(Store):\n    if TYPE_CHECKING:\n\n        def export(self):\n            pass\n\n\nclass Live:\n    def rows(self, key):\n        return [key]\n\n    export = Local.export\n",
    ),
    (
        "pkg/platform_handed_on.py",
        "import sys\n",
        "class Local(Store):\n    if sys.platform == \"win32\":\n\n        def export(self):\n            Store.export(self)\n\n\nclass Live:\n    def rows(self, key):\n        return [key]\n\n    export = Local.export\n",
    ),
    // A class binding an override that hands its `self` on to the method.
    (
        "pkg/handed_on.py",
        "",
        "class Sub(Store):\n    def export(self):\n        Store.export(self)\n\n\nclass Live:\n    def rows(self, key):\n        return [key]\n\n    export = Sub.export\n",
    ),
    // The same two calls up, through another name of `self`.
    (
        "pkg/handed_on_twice.py",
        "",
        "class Sub(Store):\n    def export(self):\n        me = self\n        Store.export(me)\n\n\nclass Low(Sub):\n    def export(self):\n        Sub.export(self)\n\n\nclass Live:\n    def rows(self, key):\n        return [key]\n\n    export = Low.export\n",
    ),
    // A class deriving from the store binds it: which class runs the override is not kept.
    (
        "pkg/handed_on_near.py",
        "",
        "class Sub(Store):\n    def export(self):\n        Store.export(self)\n\n\nclass Near(Store):\n    export = Sub.export\n",
    ),
    // An override called on an instance of the other class.
    (
        "pkg/handed_on_call.py",
        "",
        "class Sub(Store):\n    def export(self):\n        Store.export(self)\n\n\nclass Live:\n    def rows(self, key):\n        return [key]\n\n\nSub.export(Live())\n",
    ),
    // A function nested in the override hands on its `self`.
    (
        "pkg/handed_on_nested.py",
        "",
        "class Sub(Store):\n    def export(self):\n        return [Store.export(self) for _ in range(2)]\n\n\nclass Live:\n    def rows(self, key):\n        return [key]\n\n    export = Sub.export\n",
    ),
    // Two methods handing their `self` to each other, one of them bound under a computed name.
    (
        "pkg/handed_on_in_turn.py",
        "",
        "class Sub(Store):\n    def export(self):\n        Store.export(self)\n        Sub.again(self)\n\n    def again(self):\n        Sub.export(self)\n\n\nclass Live:\n    def rows(self, key):\n        return [key]\n\n\ndef borrow(name):\n    setattr(Live, name, getattr(Sub, name))\n",
    ),
    // The class body gives the method a second name, which the other class reads.
    (
        "pkg/alias_borrowed.py",
        "",
        "    export_data = export\n\n\nclass Live:\n    def rows(self, key):\n        return [key]\n\n    export = Store.export_data\n",
    ),
    // The second name is called on an instance of the other class.
    (
        "pkg/alias_called.py",
        "",
        "    export_data = export\n\n\nclass Live:\n    def rows(self, key):\n        return [key]\n\n\nStore.export_data(Live())\n",
    ),
    // A subclass gives the second name.
    (
        "pkg/alias_subclass.py",
        "",
        "class Sub(Store):\n    dump = Store.export\n\n\nclass Live:\n    def rows(self, key):\n        return [key]\n\n    export = Sub.dump\n",
    ),
    // Both the override and the method it hands its `self` on to are read by second names.
    (
        "pkg/alias_handed_on.py",
        "",
        "    export_data = export\n\n\nclass Sub(Store):\n    def export(self):\n        Store.export_data(self)\n\n    send = export\n\n\nclass Live:\n    def rows(self, key):\n        return [key]\n\n    export = Sub.send\n",
    ),
    // The method's own `__get__` binds it to an instance of the other class.
    (
        "pkg/bound_get.py",
        "",
        "class Live:\n    def rows(self, key):\n        return [key]\n\n\nlive = Live()\nlive.export = Store.export.__get__(live, Live)\n",
    ),
    // The namespace `type()` makes a class of holds it.
    (
        "pkg/type_namespace.py",
        "",
        "class Live:\n    def rows(self, key):\n        return [key]\n\n\nMade = type(\"Made\", (Live,), {\"export\": Store.export})\n",
    ),
    // The namespace is filled item by item.
    (
        "pkg/type_filled.py",
        "",
        "class Live:\n    def rows(self, key):\n        return [key]\n\n\nnamespace = {}\nfor name in (\"export\", \"rows\"):\n    namespace[name] = getattr(Store, name)\nMade = type(\"Made\", (Live,), namespace)\n",
    ),
    // The code does not name the bases.
    (
        "pkg/type_bases.py",
        "",
        "def make(bases):\n    return type(\"Made\", bases, dict(export=Store.export))\n",
    ),
    // They are those of another class.
    (
        "pkg/type_bases_read.py",
        "",
        "def make(cls):\n    return type(\"Made\", cls.__bases__, {\"export\": Store.export})\n",
    ),
    // One namespace makes a class deriving from the class, and its items another class.
    (
        "pkg/type_spread.py",
        "",
        "class Live:\n    def rows(self, key):\n        return [key]\n\n\nnamespace = {\"export\": Store.export}\nMade = type(\"Made\", (Store,), namespace)\nOther = type(\"Other\", (Live,), {**namespace, \"label\": \"live\"})\n",
    ),
    // A function makes the class of a namespace it gets.
    (
        "pkg/type_helper.py",
        "",
        "def make(namespace):\n    return type(\"Made\", (), namespace)\n\n\nmake({\"export\": Store.export})\n",
    ),
    // The namespace takes the items of a dict holding it.
    (
        "pkg/type_unpacked.py",
        "",
        "HANDLERS = {\"export\": Store.export}\n\n\ndef make(name):\n    return type(name, (), {**HANDLERS})\n",
    ),
    // It takes one item of it.
    (
        "pkg/type_item.py",
        "",
        "class Live:\n    def rows(self, key):\n        return [key]\n\n\nHANDLERS = {\"export\": Store.export}\nMade = type(\"Made\", (Live,), {\"export\": HANDLERS[\"export\"]})\n",
    ),
    // `types.new_class` hands the namespace to a function.
    (
        "pkg/new_class.py",
        "import types\n",
        "class Live:\n    def rows(self, key):\n        return [key]\n\n\nMade = types.new_class(\"Made\", (Live,), {}, lambda ns: ns.update(export=Store.export))\n",
    ),
    // A metaclass adds it to the namespace it makes the class of.
    (
        "pkg/metaclass_new.py",
        "",
        "class Meta(type):\n    def __new__(mcs, name, bases, namespace):\n        namespace[\"export\"] = Store.export\n        return super().__new__(mcs, name, bases, namespace)\n",
    ),
];

/// The method has a private name, which the code outside the class writes as the class holds it.
const PRIVATE_STORE: &str = r#"from functools import cache


class Store:
    @cache
    def rows(self, key):
        return [key]

    def __export(self):
        self.rows(1).append(2)


class Live:
    dump = Store._Store__export

    def rows(self, key):
        return [key]
"#;

/// A class of another module binds the method on one branch.
const CHOSEN_LIVE: &str = r#"import os

from pkg.chosen_store import Store


class Live:
    export = Store.export if os.getenv("EXTENDED") else None

    def rows(self, key):
        return [key]
"#;

/// Another module stores the method on a class of the store's module.
const PATCHER: &str =
    "import pkg.patched_store as store\n\nstore.Live.export = store.Store.export\n";

/// A class of another module binds the method read through the module's dotted path.
const DOTTED_LIVE: &str = r#"import pkg.dotted_store


class Live:
    dump = pkg.dotted_store.Store.export

    def rows(self, key):
        return [key]
"#;

/// A subclass of another module gives the method a second name, which a class of a third module
/// binds.
const ALIASING_SUB: &str = r#"from pkg.aliased_store import Store


class Sub(Store):
    dump = Store.export
"#;
const ALIASED_LIVE: &str = r#"from pkg.aliased_sub import Sub


class Live:
    export = Sub.dump

    def rows(self, key):
        return [key]
"#;

/// The neighbours of the second names, of `__get__` and of the namespaces: each module below holds
/// `BORROWED_STORE`'s class with lines that run the method on its instances only.
const NAMED_IN_FAMILY: &[(&str, &str)] = &[
    // A second name read in the method's own family.
    (
        "pkg/family_alias.py",
        "    export_data = export\n\n\nclass Low(Store):\n    again = Store.export_data\n",
    ),
    // A dict of handlers stays one in a module that only asks `type()` for a class.
    (
        "pkg/family_dict.py",
        "HANDLERS = {\"export\": Store.export}\nprint(type(HANDLERS))\n",
    ),
    // And in one whose classes are made of a dict written in the call.
    (
        "pkg/family_dict_beside_type.py",
        "HANDLERS = {\"export\": Store.export}\n\n\ndef error_type(name):\n    return type(name, (Exception,), {\"code\": 1})\n",
    ),
    // `__get__` binding an instance of the class.
    ("pkg/family_get.py", "Store.export.__get__(Store())()\n"),
    // `__get__` binding nothing, as a read off the class does.
    (
        "pkg/family_get_none.py",
        "Store.export.__get__(None, Store)\n",
    ),
    // Another method's second name read outside its family.
    (
        "pkg/family_other_alias.py",
        "class Mixin:\n    def label(self):\n        return \"mixin\"\n\n    title = label\n\n\nclass Other:\n    name = Mixin.title\n",
    ),
    // A class body reads the override a subclass has on every path.
    (
        "pkg/family_overridden.py",
        "class Local(Store):\n    def export(self):\n        pass\n\n\nclass Live:\n    def rows(self, key):\n        return [key]\n\n    export = Local.export\n",
    ),
    // `type()` makes a class deriving from the class.
    (
        "pkg/family_type.py",
        "Made = type(\"Made\", (Store,), {\"again\": Store.export})\n",
    ),
    // The same beside another base.
    (
        "pkg/family_type_mixin.py",
        "class Mixin:\n    pass\n\n\nMade = type(\"Made\", (Mixin, Store), {\"again\": Store.export})\n",
    ),
    // The same where the other base derives from the class.
    (
        "pkg/family_type_indirect.py",
        "class Mixin:\n    pass\n\n\nclass Low(Store):\n    pass\n\n\nMade = type(\"Made\", (Mixin, Low), {\"again\": Store.export})\n",
    ),
    // The namespaces take the items of another dict: heki does not read them, so each may replace
    // `rows` and the receiver stays open.
    (
        "pkg/family_type_items.py",
        "items = {\"again\": Store.export}\nmore = {\"label\": \"more\"}\nmore.update(items)\nnamespaces = (type(\"A\", (Store,), {**items}), type(\"B\", (Store,), dict(items)), type(\"C\", (Store,), items.copy()), type(\"D\", (Store,), items | {\"label\": \"d\"}), type(\"E\", (Store,), more))\n",
    ),
    // A dict held by an attribute of another class is no namespace of it; as the namespace of
    // `Made` it is one heki does not read.
    (
        "pkg/family_type_table.py",
        "class Other:\n    pass\n\n\nitems = {\"again\": Store.export}\nMade = type(\"Made\", (Store,), items)\nTable = type(\"Table\", (Other,), {\"items\": items})\n",
    ),
];

/// The neighbours that keep the receiver: a subclass passing its own `self`, also through a local
/// name, a call on a new instance, a receiver the code types as a `Store`, also where
/// `functools.partial` binds it, a read of the method's name, a call the method is passed to
/// (`functools.wraps`, `map`, a test), a copy of other members by name, a receiver a test or a
/// class pattern narrows to a `Store`, a method kept to compare it with, also under a computed
/// name, and bindings under `if TYPE_CHECKING:`, also of a method read outside it. Also another
/// class binding a method that calls this one on a new instance.
const TAKEN_IN_FAMILY: &str = r#"import functools
import types


class Sub(Store):
    def dump(self):
        Store.export(self)

    def again(self):
        export = Store.export
        export(self)
        super().export()

    def other(self):
        Store.export(Store())
        return self


def pass_on(store: Store, sub: Sub | None, name: str):
    Store.export(store)
    if sub is not None:
        Store.export(sub)
    made = Store()
    Store.export(made)
    bound = functools.partial(Store.export, store)
    return bound, types.MethodType(Store.export, made), callable(getattr(Store, name))


def narrowed(source: Store | Commands):
    if isinstance(source, Store):
        export = Store.export
        export(source)
    match source:
        case Store():
            Store.export(source)


def checked(store: Store):
    export = Store.export
    if TYPE_CHECKING:
        Commands.dump = export
    export(store)


for name in ("rows", "label"):
    setattr(functools, name, getattr(Store, name))


NAME = "export"
EXPORT = Store.export
ORIGINAL = {NAME: Store.__dict__[NAME]}


def replaced(store: Store, name: str):
    original = getattr(Store, name)
    return getattr(store.export, "__func__", None) is not EXPORT, original


@functools.wraps(Store.export)
def wrapped(stores: list[Store]):
    return list(map(Store.export, stores))


class Commands:
    other = Sub.other
    label = Store.export.__name__
    if TYPE_CHECKING:
        export = Store.export


if TYPE_CHECKING:
    Commands.dump = Store.export


def go():
    Store().export()
"#;

#[test]
fn mut114_a_method_code_hands_a_receiver_of_another_class_has_an_open_receiver() {
    let p = Project::new("mut114_taken_methods");
    p.write("pkg/__init__.py", "");
    for (path, head, tail) in TAKEN_ELSEWHERE {
        p.write(path, &format!("{head}{BORROWED_STORE}\n\n{tail}"));
    }
    p.write(
        "pkg/patched_store.py",
        &format!("{BORROWED_STORE}\n\nclass Live:\n    pass\n"),
    );
    p.write("pkg/patcher.py", PATCHER);
    p.write("pkg/dotted_store.py", BORROWED_STORE);
    p.write("pkg/dotted_live.py", DOTTED_LIVE);
    p.write("pkg/chosen_store.py", BORROWED_STORE);
    p.write("pkg/chosen_live.py", CHOSEN_LIVE);
    p.write("pkg/private_store.py", PRIVATE_STORE);
    p.write("pkg/aliased_store.py", BORROWED_STORE);
    p.write("pkg/aliased_sub.py", ALIASING_SUB);
    p.write("pkg/aliased_live.py", ALIASED_LIVE);
    for (path, tail) in NAMED_IN_FAMILY {
        p.write(path, &format!("{BORROWED_STORE}\n\n{tail}"));
    }
    p.write(
        "pkg/kept.py",
        &format!("from typing import TYPE_CHECKING\n{BORROWED_STORE}\n\n{TAKEN_IN_FAMILY}"),
    );
    let expected: &[(&str, u64, &str)] = &[
        ("pkg/alias_borrowed.py", 10, "heuristic"),
        ("pkg/alias_called.py", 10, "heuristic"),
        ("pkg/alias_handed_on.py", 10, "heuristic"),
        ("pkg/alias_subclass.py", 10, "heuristic"),
        ("pkg/aliased_store.py", 10, "heuristic"),
        ("pkg/any_receiver.py", 10, "heuristic"),
        ("pkg/bound_get.py", 10, "heuristic"),
        ("pkg/chosen_store.py", 10, "heuristic"),
        ("pkg/computed_name.py", 10, "heuristic"),
        ("pkg/conditional.py", 11, "heuristic"),
        ("pkg/constant_name.py", 10, "heuristic"),
        ("pkg/decorated_store.py", 10, "heuristic"),
        ("pkg/dotted_store.py", 10, "heuristic"),
        ("pkg/family_alias.py", 10, "exact"),
        ("pkg/family_dict.py", 10, "exact"),
        ("pkg/family_dict_beside_type.py", 10, "exact"),
        ("pkg/family_get.py", 10, "exact"),
        ("pkg/family_get_none.py", 10, "exact"),
        ("pkg/family_other_alias.py", 10, "exact"),
        ("pkg/family_overridden.py", 10, "exact"),
        ("pkg/family_type.py", 10, "exact"),
        ("pkg/family_type_indirect.py", 10, "exact"),
        ("pkg/family_type_items.py", 10, "heuristic"),
        ("pkg/family_type_mixin.py", 10, "exact"),
        ("pkg/family_type_table.py", 10, "heuristic"),
        ("pkg/field_store.py", 11, "heuristic"),
        ("pkg/handed_on.py", 10, "heuristic"),
        ("pkg/handed_on_call.py", 10, "heuristic"),
        ("pkg/handed_on_in_turn.py", 10, "heuristic"),
        ("pkg/handed_on_near.py", 10, "heuristic"),
        ("pkg/handed_on_nested.py", 10, "heuristic"),
        ("pkg/handed_on_twice.py", 10, "heuristic"),
        ("pkg/kept.py", 11, "exact"),
        ("pkg/local_name.py", 10, "heuristic"),
        ("pkg/metaclass_new.py", 10, "heuristic"),
        ("pkg/method_type.py", 11, "heuristic"),
        ("pkg/namespace.py", 10, "heuristic"),
        ("pkg/new_class.py", 11, "heuristic"),
        ("pkg/own_self.py", 10, "heuristic"),
        ("pkg/paired.py", 10, "heuristic"),
        ("pkg/partial_called.py", 11, "heuristic"),
        ("pkg/partial_live.py", 11, "heuristic"),
        ("pkg/patched_store.py", 10, "heuristic"),
        ("pkg/platform.py", 11, "heuristic"),
        ("pkg/platform_handed_on.py", 11, "heuristic"),
        ("pkg/private_store.py", 10, "heuristic"),
        ("pkg/replaced_after.py", 10, "heuristic"),
        ("pkg/set_store.py", 10, "heuristic"),
        ("pkg/starred.py", 10, "heuristic"),
        ("pkg/static_copy.py", 10, "heuristic"),
        ("pkg/stored.py", 10, "heuristic"),
        ("pkg/type_bases.py", 10, "heuristic"),
        ("pkg/type_bases_read.py", 10, "heuristic"),
        ("pkg/type_checking.py", 11, "heuristic"),
        ("pkg/type_filled.py", 10, "heuristic"),
        ("pkg/type_helper.py", 10, "heuristic"),
        ("pkg/type_item.py", 10, "heuristic"),
        ("pkg/type_namespace.py", 10, "heuristic"),
        ("pkg/type_spread.py", 10, "heuristic"),
        ("pkg/type_unpacked.py", 10, "heuristic"),
        ("pkg/typed_receiver.py", 10, "heuristic"),
    ];
    let diags = diagnostics(&p, &["--select", "MUT114"]);
    let mut reports: Vec<(&str, u64, &str)> = diags
        .iter()
        .map(|d| {
            (
                d["path"].as_str().unwrap(),
                d["line"].as_u64().unwrap(),
                d["certainty"].as_str().unwrap(),
            )
        })
        .collect();
    reports.sort_unstable();
    assert_eq!(reports, expected, "{diags:#?}");
}
