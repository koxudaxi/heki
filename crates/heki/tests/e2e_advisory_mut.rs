//! Mutation rules end to end: `MUT101` filters (aliases, deletions, memo caches, `__dict__`
//! invalidation, overriding properties, `per-file-ignores`), `MUT201` write owners (helpers,
//! cycles, shortest chains, `setattr`, deletions, phis), and `MUT114` / `MUT202` shared values
//! (unpacking, properties, phis, in-place operators, helper calls, shallow copies).

mod common;

use common::Project;
use serde_json::Value;

fn diagnostics(p: &Project, args: &[&str]) -> Vec<Value> {
    let mut all = vec!["--output-format", "json"];
    all.extend_from_slice(args);
    let (code, stdout, stderr) = p.check(&all);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    serde_json::from_str(&stdout).unwrap()
}

/// `(path, line, rule, qualname)` of every diagnostic.
fn found(diags: &[Value]) -> Vec<(String, u64, String, String)> {
    diags
        .iter()
        .map(|d| {
            (
                d["path"].as_str().unwrap().to_owned(),
                d["line"].as_u64().unwrap(),
                d["rule_code"].as_str().unwrap().to_owned(),
                d["qualname"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

fn d(path: &str, line: u64, rule: &str, qualname: &str) -> (String, u64, String, String) {
    (path.into(), line, rule.into(), qualname.into())
}

const CART: &str = r#"from functools import cached_property


class Cart:
    def __init__(self):
        self.items = []
        self._cache = {}
        self.meta = {}

    @cached_property
    def total(self):
        return len(self.items) + len(self._cache) + len(self.meta)

    def add(self, x):
        items = self.items
        items.append(x)

    def drop(self):
        del self.items

    def pop_first(self):
        del self.items[0]

    def remember(self, k, v):
        self._cache[k] = v

    def reset(self):
        self.items.clear()
        del self.__dict__["total"]

    def rename(self, name, v):
        self.__dict__[name] = v
        self.__dict__.pop(name)
        self.__dict__.update({})
        d = self.__dict__
        d.pop("total")
        self.meta["k"] = v


class SpecialCart(Cart):
    @cached_property
    def total(self):
        return len(self.items)

    def grow(self, x):
        self.items.append(x)


class Ledger:
    def __init__(self):
        self.rows = []
        self.index = {}

    @cached_property
    def size(self):
        return len(self.rows) + len(self.index)

    def append(self, row):
        self._push(row)
        del self.size

    def _push(self, row):
        self.rows.append(row)

    def _orphan(self, row):
        self.rows.append(row)

    def lookup(self, k):
        if k not in self.index:
            self.index[k] = k
        return self.index[k]
"#;

#[test]
fn mut101_filters_aliases_deletions_and_overriding_properties() {
    let p = Project::new("mut101_edges");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nper-file-ignores = { \"legacy.py\" = [\"MUT101\"] }\n",
    )
    .write("cart.py", CART)
    .write("legacy.py", CART);
    let diags = diagnostics(&p, &["--select", "MUT101"]);
    let c = "cart.py";
    // Reported: a write through a local alias, `del self.items`, `del self.items[0]`, and a
    // subclass method (once, although `SpecialCart.total` overrides `Cart.total`). Not
    // reported: the memo cache `_cache`, and methods that invalidate `total` through
    // `self.__dict__` (`del self.__dict__["total"]`, `d = self.__dict__; d.pop("total")`).
    // A private helper whose every caller invalidates `size` is covered (`Ledger._push`), one
    // without callers is not (`Ledger._orphan`). A store under `if k not in self.index:`
    // adds a key, which changes `len(self.index)` that `size` read (`Ledger.lookup`).
    // `legacy.py` is ignored for `MUT101`.
    assert_eq!(
        found(&diags),
        vec![
            d(c, 16, "MUT101", "Cart.add"),
            d(c, 19, "MUT101", "Cart.drop"),
            d(c, 22, "MUT101", "Cart.pop_first"),
            d(c, 46, "MUT101", "SpecialCart.grow"),
            d(c, 66, "MUT101", "Ledger._orphan"),
            d(c, 70, "MUT101", "Ledger.lookup"),
        ],
        "{diags:#?}"
    );
    assert_eq!(diags[0]["target"], "Cart.items->total");
}

/// `name_k = name_(k-1)` copies of the attribute name, then `setattr(m, name_last, [])`.
fn setattr_through(copies: usize, name: &str) -> String {
    let mut body = format!("def {name}(m: Model):\n    a0 = \"fields\"\n");
    for k in 1..copies {
        body.push_str(&format!("    a{k} = a{}\n", k - 1));
    }
    body.push_str(&format!("    setattr(m, a{}, [])\n", copies - 1));
    body
}

#[test]
fn mut201_follows_helpers_cycles_and_attribute_aliases() {
    let p = Project::new("mut201_edges");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[[tool.heki.write-owners]]\nname = \"store\"\ntargets = [\"Model.fields\", \"Model.a*\"]\nallowed-writers = [\"Store.*\"]\n",
    )
    .write(
        "app.py",
        &format!(
            r#"class Model:
    def __init__(self):
        self.fields = []
        self.inner = None
        self.a1 = 0
        self.a2 = 0


class Store:
    def add(self, m: Model, f):
        m.fields.append(f)


def _write(m: Model):
    m.fields.append(1)


def _via(m: Model):
    _write(m)


def longer_first(m: Model):
    _via(m)
    _write(m)


def shorter_first(m: Model):
    _write(m)
    _via(m)


def ping(m: Model, n):
    m.fields.append(n)
    if n:
        pong(m, n - 1)


def pong(m: Model, n):
    ping(m, n)


def add_field(fields):
    fields.append(1)


def build():
    m = Model()
    add_field(m.fields)
    return m


def _set_two(m: Model):
    m.a1 = 1
    m.a2 = 2


def two(m: Model):
    _set_two(m)


def named(m: Model):
    name = "fields"
    setattr(m, name, [])
    setattr(m, compute(), [])


def compute():
    return "fields"


def deep_write(m: Model):
    m.inner.x = 1


def remove(m: Model):
    del m.fields[0]


def choose(a: Model, b: Model, flag):
    if flag:
        fs = a.fields
    else:
        fs = b.fields
    fs.append(1)


{}

{}"#,
            setattr_through(15, "chain_ok"),
            setattr_through(16, "chain_long"),
        ),
    );
    let diags = diagnostics(&p, &["--select", "MUT201"]);
    let a = "app.py";
    assert_eq!(
        found(&diags),
        vec![
            // The shortest chain wins wherever it is found (`_write` directly).
            d(a, 24, "MUT201", "longer_first"),
            d(a, 28, "MUT201", "shorter_first"),
            // A recursion cycle: `ping` reports its own write; `pong` reaches it through a
            // public function, which reports for itself.
            d(a, 33, "MUT201", "ping"),
            // A helper mutating the field of a local `Model`.
            d(a, 48, "MUT201", "build"),
            // Two writes behind one call under one target pattern: one report.
            d(a, 58, "MUT201", "two"),
            // `setattr` with a constant name bound to a local.
            d(a, 63, "MUT201", "named"),
            d(a, 76, "MUT201", "remove"),
            d(a, 84, "MUT201", "choose"),
            // The name is followed through 15 copies, not through 16.
            d(a, 103, "MUT201", "chain_ok"),
        ],
        "{diags:#?}"
    );
    let kinds: Vec<&str> = diags
        .iter()
        .map(|x| x["message"].as_str().unwrap())
        .filter_map(|m| m.split('(').nth(1)?.split(')').next())
        .collect();
    assert_eq!(
        kinds,
        vec![
            "in place",
            "in place",
            "in place",
            "through a helper",
            "by attribute",
            "with `setattr`",
            "in place",
            "in place through an alias",
            "with `setattr`",
        ]
    );
    // `deep_write` mutates `m.inner`, not a guarded field.
    let (_, stdout, _) = p.heki(&["snapshot"]);
    let snap: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(
        snap["functions"]["app:deep_write"]["mutates_params"],
        serde_json::json!(["m"])
    );
}

const IN_PLACE: &str = r#"class Field:
    def __init__(self) -> None:
        self.extras: dict[str, object] = {}
        self.items: list[list[int]] = []
        self.tags: set[str] = set()
        self.count: int = 0


def merge(f: Field) -> None:
    extras = f.extras
    extras |= {}
    extras["init"] = 1


def extend(f: Field) -> None:
    items = f.items
    items += []
    items[0].append(1)


def narrow(f: Field) -> None:
    tags = f.tags
    tags -= set()
    tags &= {"a"}
    tags ^= set()
    tags.add("b")


def union(f: Field) -> None:
    extras = f.extras
    extras = extras | {}
    extras["init"] = 1


def bump(f: Field) -> int:
    count = f.count
    count += 1
    return count
"#;

#[test]
fn mut201_keeps_the_alias_an_in_place_operator_changes() {
    let p = Project::new("mut201_in_place");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[[tool.heki.write-owners]]\nname = \"fields\"\ntargets = ['Field.extras[\"init\"]', \"Field.items\", \"Field.tags\", \"Field.count\"]\n",
    )
    .write("app.py", IN_PLACE);
    let diags = diagnostics(&p, &["--select", "MUT201"]);
    let a = "app.py";
    // An augmented assignment on a built-in container changes it in place and gives the
    // container itself, so the name still holds the guarded container: the entry written after
    // `|=`, the item changed after `+=`, and every set operator after the first are writes of
    // it. A binary operator builds a new container, and `+=` on an int binds a new int.
    assert_eq!(
        found(&diags),
        vec![
            d(a, 12, "MUT201", "merge"),
            d(a, 17, "MUT201", "extend"),
            d(a, 18, "MUT201", "extend"),
            d(a, 23, "MUT201", "narrow"),
            d(a, 24, "MUT201", "narrow"),
            d(a, 25, "MUT201", "narrow"),
            d(a, 26, "MUT201", "narrow"),
        ],
        "{diags:#?}"
    );
}

const BOTH: &str = r#"class Model:
    def __init__(self, other: "Model") -> None:
        self.items: list[int] = []
        _both(self, other.items)


def _both(m: Model, xs) -> None:
    m.items = []
    xs.append(1)


def same(m: Model) -> None:
    _both(m, m.items)
"#;

#[test]
fn mut201_tells_apart_the_objects_a_helper_writes_through_its_arguments() {
    let p = Project::new("mut201_written_objects");
    p.write(
        "pyproject.toml",
        "[[tool.heki.write-owners]]\nname = \"store\"\ntargets = [\"Model.items\"]\nallowed-writers = [\"Store.*\"]\n",
    )
    .write("app.py", BOTH);
    let diags = diagnostics(&p, &["--select", "MUT201"]);
    // The initializer's own `self.items` is its construction; `other.items`, changed through
    // the helper's untyped parameter, is another object's field. When both arguments are one
    // object's (`same`), the helper's typed write of the field is that write: one site.
    assert_eq!(
        found(&diags),
        vec![
            d("app.py", 4, "MUT201", "Model.__init__"),
            d("app.py", 13, "MUT201", "same"),
        ],
        "{diags:#?}"
    );
    assert!(
        diags[0]["message"]
            .as_str()
            .unwrap()
            .contains("(through a helper) via `app._both`"),
        "{diags:#?}"
    );
    assert!(diags.iter().all(|x| x.get("sites").is_none()), "{diags:#?}");
}

#[test]
fn mut201_forbids_cached_properties_on_guarded_classes_and_their_subclasses() {
    let p = Project::new("mut201_cached");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[[tool.heki.write-owners]]\nname = \"store\"\ntargets = [\"Model.fields\"]\nforbid-cached-property-on = [\"Model\"]\n",
    )
    .write(
        "app.py",
        r#"from functools import cached_property


class Model:
    def __init__(self):
        self.fields = []

    @cached_property
    def size(self):
        return len(self.fields)


class Sub(Model):
    @cached_property
    def first(self):
        return self.fields[0]


class Other:
    @cached_property
    def size(self):
        return 0
"#,
    );
    let diags = diagnostics(&p, &["--select", "MUT201"]);
    assert_eq!(
        found(&diags),
        vec![
            d("app.py", 8, "MUT201", "Model.size"),
            d("app.py", 14, "MUT201", "Sub.first"),
        ],
        "{diags:#?}"
    );
    assert_eq!(
        diags[0]["message"],
        "`@cached_property` `size` is defined on `Model`, which `store` forbids caching on"
    );
    assert_eq!(diags[1]["target"], "Sub.first");
}

#[test]
fn mut201_rejects_an_invalid_forbid_cached_property_on_pattern() {
    let p = Project::new("mut201_cached_bad_pattern");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[[tool.heki.write-owners]]\nname = \"store\"\ntargets = [\"Model.fields\"]\nforbid-cached-property-on = [\":Model\"]\n",
    )
    .write("app.py", "class Model:\n    fields = []\n");
    let (code, stdout, stderr) = p.check(&["--select", "MUT201"]);
    assert_eq!(code, 2, "{stdout}{stderr}");
    assert!(
        stderr.contains("write-owners.forbid-cached-property-on"),
        "{stderr}"
    );
}

const READONLY: &str = r#"import copy
from functools import lru_cache
from typing import *

class Schema:
    def __init__(self):
        self.fields = []
        self.extra = {}

    def reset(self):
        self.fields = []


class Mutator:
    def apply(self, items):
        items.append(1)


class Factory:
    @classmethod
    def create(cls, n):
        return cls()

    def again(self):
        return self.create(1)


@lru_cache
def load() -> list:
    return []


@lru_cache
def load_pair():
    return [], []


@lru_cache
def load_schema() -> Schema:
    return Schema()


def mutate(items):
    items.append(1)


def mutate_attr(s):
    s.fields.append(1)


def touch(items, **kw):
    return len(items)


def unpack():
    a, b = load_pair()
    a.append(1)


def prop(s: Schema):
    s.fields.append(1)


def phi(flag):
    if flag:
        x = load()
    else:
        x = []
    x.append(1)


def delete():
    s = load_schema()
    del s.extra


def inplace():
    items = load()
    items += [1]


def via_method(m: Mutator):
    m.apply(load())


def via_bound():
    s = load_schema()
    s.reset()


def via_kwargs():
    mutate(items=load())


def shallow():
    s = load_schema()
    c = copy.copy(s)
    mutate_attr(c)
    mutate(c)


def harmless():
    touch(load(), extra=1)


import typing

from settings_lib import get_settings



@lru_cache
def load_rows():
    return []


@lru_cache
def load_table():
    return {}


def typed_alias():
    rows: typing.List[int] = load_rows()
    rows += [1]


def typed_star():
    table: Dict[str, int] = load_table()
    table |= {"k": 1}


def external():
    s = get_settings()
    s.debug = True
    s["k"] = 1


def scaled(items, factor):
    return len(items) * factor


def harmless_scaled():
    return scaled(load(), 0.5)
"#;

#[test]
fn mut202_tracks_read_only_values_through_unpacking_phis_and_calls() {
    let p = Project::new("mut202_edges");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[[tool.heki.readonly-returns]]\nname = \"schema\"\nproducers = [\"Schema.fields\", \"settings_lib.get_settings\"]\n",
    )
    .write("ro.py", READONLY);
    let diags = diagnostics(&p, &["--select", "MUT202,MUT114"]);
    let r = "ro.py";
    // Not reported: mutating the top level of a shallow copy (`mutate(c)`), and passing a
    // read-only value to a function that does not mutate it (`touch`, and `scaled` with a
    // float beside it). In-place operators on values annotated `typing.List[...]` or
    // `Dict[...]` (a star import from `typing`, before the definitions: one after them may bind
    // their names) mutate a mutable builtin; attribute and item stores mutate an external
    // producer's value.
    assert_eq!(
        found(&diags),
        vec![
            d(r, 57, "MUT114", "unpack"),
            d(r, 61, "MUT202", "prop"),
            d(r, 69, "MUT114", "phi"),
            d(r, 74, "MUT114", "delete"),
            d(r, 79, "MUT114", "inplace"),
            d(r, 83, "MUT114", "via_method"),
            d(r, 88, "MUT114", "via_bound"),
            d(r, 92, "MUT114", "via_kwargs"),
            d(r, 98, "MUT114", "shallow"),
            d(r, 124, "MUT114", "typed_alias"),
            d(r, 129, "MUT114", "typed_star"),
            d(r, 134, "MUT202", "external"),
            d(r, 135, "MUT202", "external"),
        ],
        "{diags:#?}"
    );
    let producers: Vec<&str> = diags
        .iter()
        .map(|x| x["target"].as_str().unwrap())
        .collect();
    assert_eq!(producers[1], "ro.Schema.fields");
    assert!(
        producers[..11]
            .iter()
            .enumerate()
            .all(|(i, t)| i == 1 || t.starts_with("ro.load"))
    );
    assert_eq!(
        producers[11..],
        ["settings_lib.get_settings", "settings_lib.get_settings"]
    );
    // Calls through a project function carry the hop to it.
    assert_eq!(
        diags[5]["related"][0]["message"],
        "`via_method` calls `ro.Mutator.apply`"
    );
}

/// A declared producer's value of a class heki does not know changes as a builtin container only
/// through a call the builtin's method takes: `list.reverse()` takes no argument, and
/// `dict.update` takes keywords.
#[test]
fn mut202_reads_a_call_no_builtin_container_takes_as_no_container_change() {
    let p = Project::new("mut202_container_call_arguments");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[[tool.heki.readonly-returns]]\nname = \"settings\"\nproducers = [\"settings_lib.get_settings\"]\n",
    )
    .write(
        "ro.py",
        "from settings_lib import get_settings\n\n\ndef use(name):\n    s = get_settings()\n    s.reverse(name)\n    s.update(name=name)\n",
    );
    let diags = diagnostics(&p, &["--select", "MUT202"]);
    assert_eq!(
        found(&diags),
        vec![d("ro.py", 7, "MUT202", "use")],
        "{diags:#?}"
    );
}

/// An invalidation before a `try` covers the write in its body; a key computed at run time
/// (`f"_{name}_cache"`) names no cached property, so the path popping it leaves `total` stale.
const CART_RELOADS: &str = r#"from functools import cached_property


class Cart:
    def __init__(self):
        self.items = []

    @cached_property
    def total(self):
        return len(self.items)

    def retitle(self, rows, name, full):
        self.items = list(rows)
        if full:
            del self.total
        else:
            self.__dict__.pop(f"_{name}_cache", None)

    def reload(self, load):
        del self.total
        try:
            self.items = load()
        finally:
            print("reloaded")
"#;

#[test]
fn mut101_covers_writes_in_a_try_after_an_invalidation_but_not_a_computed_key() {
    let p = Project::new("mut101_reloads");
    p.write("cart.py", CART_RELOADS);
    let diags = diagnostics(&p, &["--select", "MUT101"]);
    assert_eq!(
        found(&diags),
        vec![d("cart.py", 13, "MUT101", "Cart.retitle")],
        "{diags:#?}"
    );
}

/// A method call under an `isinstance` check of its receiver mutates what the methods of the
/// receiver's declared class and its subclasses mutate.
const NARROWED_RECEIVERS: &str = r#"import functools


@functools.cache
def cached():
    return [1, 2]


class Base:
    def clear(self, xs):
        xs.clear()


class Sub(Base):
    def clear(self, xs):
        xs.clear()


def narrowed(b: Base):
    if isinstance(b, Sub):
        b.clear(cached())
"#;

#[test]
fn mut114_follows_a_call_on_a_narrowed_receiver() {
    let p = Project::new("mut114_narrowed");
    p.write("app.py", NARROWED_RECEIVERS);
    let diags = diagnostics(&p, &["--select", "MUT114"]);
    assert_eq!(
        found(&diags),
        vec![d("app.py", 21, "MUT114", "narrowed")],
        "{diags:#?}"
    );
}

/// A string constant names the cached property a method removes from `self.__dict__`, as for
/// the contracts: a module-level name declared `Final` or bound once, a `ClassVar`.
#[test]
fn mut101_follows_constants_naming_the_property() {
    let p = Project::new("mut101_final_keys");
    p.write(
        "cart.py",
        r#"from functools import cached_property
from typing import ClassVar, Final

TOTAL: Final = "total"
OTHER: Final = "other"
ONCE = "total"


class Cart:
    TOTAL_KEY: ClassVar[str] = "total"

    def __init__(self):
        self.items = []

    @cached_property
    def total(self):
        return len(self.items)

    def reset(self):
        self.items = []
        self.__dict__.pop(TOTAL, None)

    def reset_other(self):
        self.items = []
        self.__dict__.pop(OTHER, None)

    def clear(self):
        self.items = []
        del self.__dict__[TOTAL]

    def reset_once(self):
        self.items = []
        self.__dict__.pop(ONCE, None)

    def reset_class_key(self):
        self.items = []
        self.__dict__.pop(self.TOTAL_KEY, None)
"#,
    );
    let diags = diagnostics(&p, &["--select", "MUT101"]);
    assert_eq!(
        found(&diags),
        vec![d("cart.py", 24, "MUT101", "Cart.reset_other")]
    );
}

/// `vars(self)` is `self.__dict__`: removing the cached value from it invalidates the property,
/// through an alias too; a name shadowing the builtin does not.
#[test]
fn mut101_invalidation_through_vars() {
    let p = Project::new("mut101_vars");
    p.write(
        "cart.py",
        r#"from functools import cached_property


class Cart:
    def __init__(self):
        self.items = []

    @cached_property
    def total(self):
        return len(self.items)

    def reset(self):
        self.items.clear()
        vars(self).pop("total", None)

    def reset_alias(self):
        self.items.clear()
        ns = vars(self)
        del ns["total"]

    def reset_none(self):
        self.items.clear()
"#,
    )
    .write(
        "shadowed.py",
        r#"from functools import cached_property


def vars(obj):
    return {}


class Cart:
    def __init__(self):
        self.items = []

    @cached_property
    def total(self):
        return len(self.items)

    def reset(self):
        self.items.clear()
        vars(self).pop("total", None)
"#,
    );
    let diags = diagnostics(&p, &["--select", "MUT101"]);
    assert_eq!(
        found(&diags),
        vec![
            d("cart.py", 22, "MUT101", "Cart.reset_none"),
            d("shadowed.py", 17, "MUT101", "Cart.reset"),
        ]
    );
}

/// A project method whose summary changes its own `self` changes in place the receiver it is
/// called on, as a builtin container's changing method does: called on a guarded attribute's
/// value, it writes the attribute at the call, whatever the contract allows of the method.
const RECEIVER_MODEL: &str = r#"class Bag(dict[str, int]):
    def add(self, name: str) -> None:
        self[name] = self.get(name, 0) + 1

    def peek(self, name: str) -> int:
        return self.get(name, 0)

    def fresh(self, name: str) -> "Bag":
        out = Bag()
        out[name] = 1
        return out

    def maybe_add(self, name: str, flag: bool) -> None:
        if flag:
            self[name] = 1

    def add_twice(self, name: str) -> None:
        self.add(name)
        self.add(name)

    @staticmethod
    def fill(other: "Bag") -> None:
        other["k"] = 1


class SubBag(Bag):
    pass


class Counted(Bag):
    def add(self, name: str) -> None:
        super().add(name)


class Holder:
    def __init__(self) -> None:
        self.bag = Bag()
        self.items: list[int] = []
        self.sub = SubBag()
        self.counted = Counted()
        self.bag.add("init")


def ledger_add(bag: Bag, name: str) -> None:
    bag.add(name)
"#;

const RECEIVER_PASSES: &str = r#"from typing import Any, cast

from pkg.model import Bag, Holder, ledger_add


def _helper(bag: Bag) -> None:
    bag.add("y")


def run(holder: Holder, untyped: Any, rows: list[int]) -> None:
    ledger_add(holder.bag, "ok")
    holder.items.append(1)
    holder.bag.add("x")
    _helper(holder.bag)
    cast("Any", holder).bag.add("z")
    cast("Any", untyped).bag.add("w")
    untyped.add("w")
    rows.append(2)


def shapes(holder: Holder, flag: bool) -> int:
    holder.bag.fresh("x")
    holder.bag.maybe_add("x", flag)
    holder.sub.add("x")
    holder.counted.add("x")
    holder.bag.add_twice("x")
    holder.sub.fill(holder.bag)
    bag = holder.bag
    bag.add("x")
    return holder.bag.peek("x")
"#;

#[test]
fn mut201_counts_a_method_changing_its_receiver_as_an_in_place_write() {
    let p = Project::new("mut201_receiver_changes");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[[tool.heki.write-owners]]\nname = \"through-ledger\"\ntargets = [\"pkg.model.Holder.bag\", \"pkg.model.Holder.items\", \"pkg.model.Holder.sub\", \"pkg.model.Holder.counted\"]\nallowed-writers = [\"pkg.model.ledger_add\", \"pkg.model.Holder.__init__\", \"pkg.model.Bag.*\"]\nunresolved = \"report\"\n\n[[tool.heki.effect-boundaries]]\nname = \"pure\"\nscopes = [\"pkg.passes.shapes\"]\nforbid = [\"writes-targets\"]\nwrite-targets = [\"pkg.model.Holder.counted\"]\nallowed-callees = [\"pkg.model.Counted.*\"]\n",
    )
    .write("pkg/__init__.py", "")
    .write("pkg/model.py", RECEIVER_MODEL)
    .write("pkg/passes.py", RECEIVER_PASSES);
    let diags = diagnostics(&p, &["--select", "MUT201,MUT205,EFF201"]);
    let at = "pkg/passes.py";
    // The ledger is allowed; the builtin `append`, the method of the bag's class, the helper
    // calling it, the method on a cast to `Any` of a value known to be a `Holder`, and the
    // method on a receiver of unknown class write the guarded attributes. A method that reads
    // its receiver or changes only an object it builds writes nothing, the static method is a
    // helper the contract allows, and the alias holds the attribute's value.
    assert_eq!(
        found(&diags),
        vec![
            d(at, 12, "MUT201", "run"),
            d(at, 13, "MUT201", "run"),
            d(at, 14, "MUT201", "run"),
            d(at, 15, "MUT201", "run"),
            d(at, 16, "MUT205", "run"),
            d(at, 23, "MUT201", "shapes"),
            d(at, 24, "MUT201", "shapes"),
            d(at, 25, "EFF201", "shapes"),
            d(at, 25, "MUT201", "shapes"),
            d(at, 26, "MUT201", "shapes"),
            d(at, 29, "MUT201", "shapes"),
        ],
        "{diags:#?}"
    );
    let message = |line: u64, rule: &str| {
        let d = diags
            .iter()
            .find(|d| d["line"] == line && d["rule_code"] == rule)
            .unwrap();
        assert_eq!(d["certainty"], "heuristic", "{d:#?}");
        d["message"].as_str().unwrap().to_owned()
    };
    assert_eq!(
        message(13, "MUT201"),
        "`run` writes `pkg.model.Holder.bag` (in place) outside the write owners of `through-ledger`"
    );
    assert_eq!(
        message(14, "MUT201"),
        "`run` writes `pkg.model.Holder.bag` (through a helper) via `pkg.passes._helper` outside the write owners of `through-ledger`"
    );
    assert_eq!(
        message(15, "MUT201"),
        "`run` writes `pkg.model.Holder.bag` (in place) outside the write owners of `through-ledger`"
    );
    // A method changing its receiver on one path only, through a subclass's MRO, through
    // `super()`, and through its own calls on `self`.
    for line in [23, 24, 25, 26] {
        assert!(message(line, "MUT201").contains("(in place)"), "{diags:#?}");
    }
    // The method the boundary allows still changes, at the call, the attribute it is called
    // on.
    assert_eq!(
        message(25, "EFF201"),
        "`shapes` writes `pkg.model.Holder.counted` (in place), which effect boundary `pure` forbids"
    );
}

/// `MUT208` counts the same call as the caller's own in-place write of the target, also when a
/// private helper hands it to its caller.
const RECEIVER_INVALIDATION: &str = r#"class Bag(dict[str, int]):
    def add(self, name: str) -> None:
        self[name] = 1


class Holder:
    def __init__(self) -> None:
        self.bag = Bag()

    def refresh(self) -> None:
        pass


def run(h: Holder) -> None:
    h.bag.add("x")


def announced(h: Holder) -> None:
    h.bag.add("x")
    h.refresh()


def _add(h: Holder) -> None:
    h.bag.add("y")


def outer(h: Holder) -> None:
    _add(h)
"#;

#[test]
fn mut208_counts_a_method_changing_its_receiver_as_an_in_place_write() {
    let p = Project::new("mut208_receiver_changes");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[[tool.heki.invalidation]]\nname = \"index\"\ntargets = [\"Holder.bag\"]\ninvalidators = [\"Holder.refresh\"]\n",
    )
    .write("app.py", RECEIVER_INVALIDATION);
    let diags = diagnostics(&p, &["--select", "MUT208"]);
    assert_eq!(
        found(&diags),
        vec![
            d("app.py", 15, "MUT208", "run"),
            d("app.py", 28, "MUT208", "outer")
        ],
        "{diags:#?}"
    );
    let messages: Vec<&str> = diags
        .iter()
        .map(|d| d["message"].as_str().unwrap())
        .collect();
    assert_eq!(
        messages,
        [
            "`run` writes `Holder.bag` (in place) and returns on some path without calling an invalidator of `index`",
            "`outer` writes `Holder.bag` (in place) via `app._add` and returns on some path without calling an invalidator of `index`",
        ]
    );
}
