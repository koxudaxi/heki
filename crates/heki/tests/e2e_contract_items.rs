//! Targets naming the items of the instances of a project class deriving from a builtin `dict`,
//! `list`, or `set` (`Class[*]`, `Class["key"]`), end to end through the real binary: item
//! stores and deletions, the mutating methods the class inherits, changes in place of an item,
//! a helper handed the instance, an attribute holding one, `write-owners` and effect boundaries,
//! and what stays unreported (a value of unknown class, a class replacing the item store).

mod common;

use common::Project;
use serde_json::Value;

fn diagnostics(p: &Project) -> Vec<Value> {
    let (code, stdout, stderr) = p.check(&["--output-format", "json"]);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    serde_json::from_str(&stdout).unwrap()
}

/// `(path, line, code, qualname, target)` of every diagnostic.
fn found(diags: &[Value]) -> Vec<(String, u64, String, String, String)> {
    diags
        .iter()
        .map(|d| {
            (
                d["path"].as_str().unwrap().to_owned(),
                d["line"].as_u64().unwrap(),
                d["rule_code"].as_str().unwrap().to_owned(),
                d["qualname"].as_str().unwrap().to_owned(),
                d["target"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

fn d(
    path: &str,
    line: u64,
    code: &str,
    qualname: &str,
    target: &str,
) -> (String, u64, String, String, String) {
    (
        path.into(),
        line,
        code.into(),
        qualname.into(),
        target.into(),
    )
}

fn message_at<'d>(diags: &'d [Value], path: &str, line: u64) -> &'d str {
    diags
        .iter()
        .find(|x| x["path"] == path && x["line"] == line)
        .unwrap_or_else(|| panic!("no diagnostic at {path}:{line}: {diags:#?}"))["message"]
        .as_str()
        .unwrap()
}

const CONTAINERS: &str = r#"from collections import defaultdict


class Imports(defaultdict[str, set[str]]):
    def add_from(self, module: str, name: str) -> None:
        self[module].add(name)


class Names(list[str]):
    pass


class Checked(dict[str, int]):
    def __setitem__(self, key: str, value: int) -> None:
        super().__setitem__(key, value)


class Plain:
    pass
"#;

const MODEL: &str = r#"from pkg.containers import Imports


class Model:
    def __init__(self) -> None:
        self.imports: Imports = Imports(set)
"#;

const RUN: &str = r#"from pkg.containers import Checked, Imports, Names
from pkg.model import Model


def run(imports: Imports) -> None:
    imports["typing"].add("Any")
    imports.setdefault("os", set()).add("path")
    del imports["sys"]


def store(imports: Imports, key: str) -> None:
    imports[key] = set()


def clear(imports: Imports) -> None:
    imports.clear()


def append(names: Names) -> None:
    names.append("x")


def through_attribute(model: Model) -> None:
    model.imports["typing"].add("Any")


def fill(target) -> None:
    target["k"] = {"v"}


def hand(imports: Imports) -> None:
    fill(imports)


def checked(c: Checked) -> None:
    c["k"] = 1


def untyped(d) -> None:
    d["typing"].add("Any")


def read(imports: Imports) -> int:
    return len(imports["typing"])


def computed(imports: Imports) -> None:
    imports[str(len(imports))] = set()
"#;

const HAND: &str = r#"from pkg.containers import Imports
from pkg.model import Model
from pkg.run import fill


def hand_attribute(model: Model) -> None:
    fill(model.imports)


def build() -> Imports:
    imports = Imports(set)
    fill(imports)
    return imports


def build_directly() -> Imports:
    imports = Imports(set)
    imports["k"] = {"v"}
    return imports


def either_entry(model: Model, flag: bool) -> None:
    names = model.imports["typing"] if flag else model.imports["os"]
    names.add("x")


def named_at_run_time(model: Model, name: str) -> None:
    setattr(model.imports, name, set())


def outer(model: Model) -> None:
    names = model.imports["typing"]

    def add() -> None:
        names.add("x")

    add()
"#;

fn items_project(name: &str, contracts: &str) -> Project {
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        &format!(
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT201\", \"MUT203\", \"EFF201\"]\n\n\
             {contracts}"
        ),
    )
    .write("pkg/__init__.py", "")
    .write("pkg/containers.py", CONTAINERS)
    .write("pkg/model.py", MODEL)
    .write("pkg/run.py", RUN);
    p
}

/// `Class[*]` names every item of the instances of the class: item stores and deletions, the
/// mutating methods the class inherits, changes in place of an item (also of the entry a
/// `setdefault` returns), a helper handed the instance (reported at the call), and an attribute
/// holding an instance. The class's own methods are writers like any other. A value of unknown
/// class, a read, and a class whose own `__setitem__` replaces the store write nothing here.
#[test]
fn an_items_target_names_every_change_of_an_item() {
    let contract = "[[tool.heki.write-owners]]\nname = \"imports\"\n\
         targets = [\"pkg.containers.Imports[*]\", \"pkg.containers.Names[*]\", \
         \"pkg.containers.Checked[*]\"]\nallowed-writers = [\"pkg.containers.*\"]\n";
    let p = items_project("items_all", contract);
    let diags = diagnostics(&p);
    let r = "pkg/run.py";
    let imports = "pkg.containers.Imports[*]";
    assert_eq!(
        found(&diags),
        vec![
            d(r, 6, "MUT201", "run", imports),
            d(r, 7, "MUT201", "run", imports),
            d(r, 8, "MUT201", "run", imports),
            d(r, 12, "MUT201", "store", imports),
            d(r, 16, "MUT201", "clear", imports),
            d(r, 20, "MUT201", "append", "pkg.containers.Names[*]"),
            d(r, 24, "MUT201", "through_attribute", imports),
            d(r, 32, "MUT201", "hand", imports),
            d(r, 48, "MUT201", "computed", imports),
        ]
    );
    assert_eq!(
        message_at(&diags, r, 6),
        "`run` writes `pkg.containers.Imports[*]` (in place inside an item) outside the write owners of `imports`"
    );
}

/// `Class["key"]` names the entry of that constant key, as `Class.attr["key"]` does: not a
/// write under another or a computed key, nor of every item at once. A class's own methods
/// are writers like any other, also the `__setitem__` replacing the item store.
#[test]
fn an_entry_target_names_one_item_and_own_methods_are_writers() {
    let contract = "[[tool.heki.write-owners]]\nname = \"typing\"\n\
         targets = ['pkg.containers.Imp*[\"typing\"]']\nallowed-writers = [\"pkg.model.*\"]\n\n\
         [[tool.heki.write-owners]]\nname = \"checked\"\n\
         targets = [\"pkg.containers.Checked[*]\"]\nallowed-writers = [\"pkg.run.*\"]\n";
    let p = items_project("items_entry", contract);
    let diags = diagnostics(&p);
    let (c, r) = ("pkg/containers.py", "pkg/run.py");
    let typing = "pkg.containers.Imp*[\"typing\"]";
    assert_eq!(
        found(&diags),
        vec![
            d(
                c,
                15,
                "MUT201",
                "Checked.__setitem__",
                "pkg.containers.Checked[*]"
            ),
            d(r, 6, "MUT201", "run", typing),
            d(r, 24, "MUT201", "through_attribute", typing),
        ]
    );
    // A glob target's report names the entry it matched.
    assert!(
        message_at(&diags, r, 6).starts_with("`run` writes `pkg.containers.Imports[\"typing\"]`"),
        "{diags:#?}"
    );
}

/// A helper that never sees the class changes the items of the instance it is handed, also of
/// one an attribute holds (`fill(model.imports)`, a change of the attribute too), reported at
/// the call; a new instance the caller hands over and the helper does not keep is under
/// construction, as for a store of the caller's own (`fresh-objects = "allow"`). An entry read
/// through either of two loads of the attribute, or through a closure cell, is one of the
/// items, and an attribute named at run time is no item, so `MUT205` cannot mistake it for
/// one. The items are no `invalidation` target: the helper call writes the attribute only.
#[test]
fn helpers_merged_entries_and_computed_names_of_an_instance_holding_items() {
    let p = items_project("items_helpers", "");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\n\
         select = [\"MUT201\", \"MUT205\", \"MUT208\"]\n\n\
         [[tool.heki.write-owners]]\nname = \"imports\"\n\
         targets = [\"pkg.containers.Imports[*]\"]\nallowed-writers = [\"pkg.containers.*\"]\n\
         fresh-objects = \"allow\"\nunresolved = \"report\"\n\n\
         [[tool.heki.invalidation]]\nname = \"model\"\ntargets = [\"pkg.model.Model.imports\"]\n\
         invalidators = [\"pkg.run.read\"]\n",
    )
    .write("pkg/hand.py", HAND);
    let diags = diagnostics(&p);
    let (h, imports) = ("pkg/hand.py", "pkg.containers.Imports[*]");
    let in_hand = |code: &str| -> Vec<_> {
        (found(&diags).into_iter())
            .filter(|(path, _, c, ..)| path == h && c == code)
            .collect()
    };
    assert_eq!(
        in_hand("MUT201"),
        vec![
            d(h, 7, "MUT201", "hand_attribute", imports),
            d(h, 24, "MUT201", "either_entry", imports),
            d(h, 35, "MUT201", "outer.<locals>.add", imports),
        ]
    );
    assert!(in_hand("MUT205").is_empty(), "{diags:#?}");
    let at_call: Vec<_> = (diags.iter())
        .filter(|x| x["path"] == h && x["line"] == 7 && x["rule_code"] == "MUT208")
        .map(|x| x["message"].as_str().unwrap())
        .collect();
    assert_eq!(at_call.len(), 1, "{diags:#?}");
    assert!(
        at_call[0].contains("`pkg.model.Model.imports`"),
        "{at_call:?}"
    );
    let helper_write = diags
        .iter()
        .find(|x| x["path"] == h && x["line"] == 7 && x["rule_code"] == "MUT201")
        .unwrap()["message"]
        .as_str()
        .unwrap();
    assert_eq!(
        helper_write,
        "`hand_attribute` writes `pkg.containers.Imports[*]` (through a helper) via `pkg.run.fill` outside the write owners of `imports`"
    );
}

/// An effect boundary's `write-targets`, `write-universe`, and `allow-writes` take the same
/// entries: an attribute pattern (`Model.*`) never names the items, an items entry of the
/// universe reports them under its text, and a write under a key heki cannot tell names the
/// items of the class as the container.
#[test]
fn effect_boundaries_take_items_entries() {
    let contracts = "[[tool.heki.effect-boundaries]]\nname = \"imports-fixed\"\n\
         scopes = [\"pkg.run.run\", \"pkg.run.hand\"]\nforbid = [\"writes-targets\"]\n\
         write-targets = [\"Imports[*]\"]\n\n\
         [[tool.heki.effect-boundaries]]\nname = \"model-only\"\n\
         scopes = [\"pkg.run.through_attribute\"]\n\
         write-universe = [\"pkg.model.Model.*\"]\nallow-writes = [\"pkg.model.Model.imports\"]\n\n\
         [[tool.heki.effect-boundaries]]\nname = \"with-items\"\n\
         scopes = [\"pkg.run.through_attribute\", \"pkg.run.clear\"]\n\
         write-universe = [\"pkg.model.Model.*\", \"pkg.containers.Imports[*]\"]\n\
         allow-writes = [\"pkg.model.Model.imports\"]\n\n\
         [[tool.heki.effect-boundaries]]\nname = \"typing-fixed\"\n\
         scopes = [\"pkg.run.computed\"]\nforbid = [\"writes-targets\"]\n\
         write-targets = ['Imports[\"typing\"]']\n";
    let p = items_project("items_boundaries", contracts);
    let diags = diagnostics(&p);
    let (r, items) = ("pkg/run.py", "pkg.containers.Imports[*]");
    assert_eq!(
        found(&diags),
        vec![
            d(r, 7, "EFF201", "run", "imports-fixed:Imports[*]"),
            d(r, 16, "EFF201", "clear", &format!("with-items:{items}")),
            d(
                r,
                24,
                "EFF201",
                "through_attribute",
                &format!("with-items:{items}")
            ),
            d(r, 32, "EFF201", "hand", "imports-fixed:Imports[*]"),
            d(r, 48, "EFF201", "computed", "typing-fixed:Imports[?]"),
        ]
    );
    assert_eq!(
        message_at(&diags, r, 24),
        "`through_attribute` writes `pkg.containers.Imports[*]` (in place inside an item), which effect boundary `with-items` does not allow"
    );
    assert_eq!(
        message_at(&diags, r, 48),
        "`computed` writes an entry of `Imports` under a key heki cannot tell (in place), where effect boundary `typing-fixed` names some of its entries"
    );
}

/// An items entry names something when a class of its family holds items; a read target
/// naming items is a configuration error, as an entry target is.
#[test]
fn items_entries_are_judged_and_write_targets_only() {
    let contract = "[[tool.heki.write-owners]]\nname = \"imports\"\n\
         targets = [\"pkg.containers.Imports[*]\", \"pkg.model.Model[*]\", \
         \"pkg.containers.Nope[*]\"]\nallowed-writers = [\"pkg.containers.*\"]\n";
    let p = items_project("items_unmatched", contract);
    let (code, stdout, stderr) = p.check(&[]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    let warned = |entry: &str, names_no: &str| {
        format!(
            "warning: `targets` entry `{entry}` of write-owners `imports` (from pyproject.toml:9; \
             contract at pyproject.toml:7) names no {names_no} in the analyzed files\n"
        )
    };
    assert!(
        stderr.contains(&warned(
            "pkg.model.Model[*]",
            "items of `pkg.model.Model`, a class deriving from no builtin `dict`, `list`, or `set`,"
        )),
        "{stderr}"
    );
    assert!(
        stderr.contains(&warned("pkg.containers.Nope[*]", "class")),
        "{stderr}"
    );
    assert!(!stderr.contains("Imports[*]`"), "{stderr}");
    let p = items_project(
        "items_no_class",
        "[[tool.heki.write-owners]]\nname = \"imports\"\ntargets = [\"[*]\"]\n",
    );
    let (code, stdout, stderr) = p.check(&[]);
    assert_eq!(code, 2, "{stdout}{stderr}");
    assert!(
        stderr.contains("invalid write-owners target `[*]`"),
        "{stderr}"
    );
    let p = items_project(
        "items_read",
        "[[tool.heki.read-owners]]\nname = \"r\"\ntargets = [\"pkg.containers.Imports[*]\"]\n",
    );
    let (code, stdout, stderr) = p.check(&[]);
    assert_eq!(code, 2, "{stdout}{stderr}");
    assert!(
        stderr.contains(
            "invalid read-owners target `pkg.containers.Imports[*]`: a container entry (`Class.attr[\"key\"]`) or the items of a class (`Class[*]`) is a write target only"
        ),
        "{stderr}"
    );
    assert!(
        stderr.contains(
            "= help: a read target is `Class.attr`: name an attribute of the class, or make the entry a `write-owners` target"
        ),
        "{stderr}"
    );
}

const OWN: &str = r#"from pkg.containers import Imports


def fill(target) -> None:
    target["k"] = {"v"}


class Own(Imports):
    def either(self, other: "Own", flag: bool) -> None:
        fill(self if flag else other)

    def others(self, one: "Own", two: "Own", flag: bool) -> None:
        fill(one if flag else two)


class Holder:
    def __init__(self) -> None:
        self.imports: Imports = Imports(set)

    def either(self, other: "Holder", flag: bool) -> None:
        fill(self.imports if flag else other.imports)

    def others(self, one: "Holder", two: "Holder", flag: bool) -> None:
        fill(one.imports if flag else two.imports)
"#;

/// With `own-receiver = "allow"`, a helper handed what may be the method's own `self` writes
/// through the receiver, whether the argument is the instance holding the items or the object
/// holding the attribute (`fill(self if flag else other)`, `fill(self.imports if flag else
/// other.imports)`), as a change the method makes itself does; an argument that can only be
/// another object is reported at the call.
#[test]
fn a_helper_handed_what_may_be_the_receiver_writes_through_it() {
    let contracts = "[[tool.heki.write-owners]]\nname = \"own\"\n\
         targets = [\"pkg.own.Own[*]\"]\nallowed-writers = [\"pkg.containers.*\"]\n\
         own-receiver = \"allow\"\n\n\
         [[tool.heki.write-owners]]\nname = \"holder\"\n\
         targets = [\"pkg.own.Holder.imports\"]\nallowed-writers = [\"pkg.containers.*\"]\n\
         own-receiver = \"allow\"\n";
    let p = items_project("items_own_receiver", contracts);
    p.write("pkg/own.py", OWN);
    let diags = diagnostics(&p);
    let o = "pkg/own.py";
    assert_eq!(
        found(&diags),
        vec![
            d(o, 13, "MUT201", "Own.others", "pkg.own.Own[*]"),
            d(o, 24, "MUT201", "Holder.others", "pkg.own.Holder.imports"),
        ]
    );
}

const KEYS: &str = r#"from pkg.containers import Imports


def either_key(imports: Imports, flag: bool) -> None:
    names = imports["typing"] if flag else imports["os"]
    names.add("x")


def same_key(imports: Imports, flag: bool) -> None:
    names = imports["typing"] if flag else imports["typing"]
    names.add("x")


def other_key(imports: Imports, flag: bool) -> None:
    names = imports["os"] if flag else imports["os"]
    names.add("x")


def every_entry(imports: Imports) -> None:
    for names in imports.values():
        names.add("x")


def add_to(imports: Imports, module: str) -> None:
    imports[module].add("x")


def adds_typing(imports: Imports) -> None:
    add_to(imports, "typing")


def adds_os(imports: Imports) -> None:
    add_to(imports, "os")


def adds_in_closure(imports: Imports, module: str) -> None:
    names = imports[module]

    def add(name: str, key: str) -> None:
        names.add(name)

    add("x", "typing")
"#;

/// An entry changed in place has the key it was read under: an entry read under one of two
/// keys, or taken from a view, has a key heki cannot tell, which an effect boundary naming an
/// entry reports; an entry read under the same key on every path keeps it; an entry read under
/// a parameter is the one each call passes, as for an item store. A nested function changing
/// such an entry through a closure cell cannot tell the key: the parameter is the enclosing
/// function's, not the nested one's at the same position.
#[test]
fn an_entry_changed_in_place_has_the_key_it_was_read_under() {
    let contracts = "[[tool.heki.write-owners]]\nname = \"typing\"\n\
         targets = ['pkg.containers.Imports[\"typing\"]']\n\
         allowed-writers = [\"pkg.containers.*\"]\n\n\
         [[tool.heki.effect-boundaries]]\nname = \"typing-fixed\"\n\
         scopes = [\"pkg.keys.either_key\", \"pkg.keys.same_key\", \"pkg.keys.other_key\", \
         \"pkg.keys.every_entry\", \"pkg.keys.adds_typing\", \"pkg.keys.adds_os\", \
         \"pkg.keys.adds_in_closure\"]\n\
         forbid = [\"writes-targets\"]\nwrite-targets = ['Imports[\"typing\"]']\n";
    let p = items_project("items_entry_keys", contracts);
    p.write("pkg/keys.py", KEYS);
    let diags = diagnostics(&p);
    let k = "pkg/keys.py";
    let typing = "pkg.containers.Imports[\"typing\"]";
    let fixed = "typing-fixed:Imports[\"typing\"]";
    let unknown = "typing-fixed:Imports[?]";
    let mut in_keys: Vec<_> = (found(&diags).into_iter())
        .filter(|(path, ..)| path == k)
        .collect();
    in_keys.sort();
    assert_eq!(
        in_keys,
        vec![
            d(k, 6, "EFF201", "either_key", unknown),
            d(k, 11, "EFF201", "same_key", fixed),
            d(k, 11, "MUT201", "same_key", typing),
            d(k, 21, "EFF201", "every_entry", unknown),
            d(k, 29, "EFF201", "adds_typing", fixed),
            d(k, 29, "MUT201", "adds_typing", typing),
            d(k, 40, "EFF201", "adds_in_closure.<locals>.add", unknown),
        ]
    );
}

const TYPED: &str = r#"from pkg.containers import Imports


def add_typing(imports: Imports, name: str) -> None:
    imports["typing"].add(name)


def every_item(imports: Imports) -> None:
    for names in imports.values():
        names.discard("x")


def entry_returned(imports: Imports) -> None:
    imports.get("typing", set()).add("x")
"#;

/// With the items of the class typed by its base's arguments (`set[str]`), the change of an
/// entry through a method of the item's class resolves, and stays a write of the entry it was
/// read under: an effect boundary reporting unresolved calls names it, and reports no call. An
/// entry `get` returns is the one of its key; one `values` hands out has a key heki cannot
/// tell.
#[test]
fn a_typed_item_changed_in_place_is_a_write_of_its_entry() {
    let contracts = "[[tool.heki.write-owners]]\nname = \"typing\"\n\
         targets = ['pkg.containers.Imports[\"typing\"]']\n\
         allowed-writers = [\"pkg.containers.*\"]\n\n\
         [[tool.heki.effect-boundaries]]\nname = \"typing-fixed\"\n\
         scopes = [\"pkg.typed.*\"]\nforbid = [\"writes-targets\"]\n\
         write-targets = ['Imports[\"typing\"]']\nunresolved = \"report\"\n";
    let p = items_project("items_typed", contracts);
    p.write("pkg/typed.py", TYPED);
    let diags = diagnostics(&p);
    let t = "pkg/typed.py";
    let mut in_typed: Vec<_> = (found(&diags).into_iter())
        .filter(|(path, ..)| path == t)
        .collect();
    in_typed.sort();
    let unknown = "typing-fixed:Imports[?]";
    assert_eq!(
        in_typed,
        vec![
            d(
                t,
                5,
                "EFF201",
                "add_typing",
                "typing-fixed:Imports[\"typing\"]"
            ),
            d(
                t,
                5,
                "MUT201",
                "add_typing",
                "pkg.containers.Imports[\"typing\"]"
            ),
            d(t, 10, "EFF201", "every_item", unknown),
            d(
                t,
                14,
                "EFF201",
                "entry_returned",
                "typing-fixed:Imports[\"typing\"]"
            ),
            d(
                t,
                14,
                "MUT201",
                "entry_returned",
                "pkg.containers.Imports[\"typing\"]"
            ),
        ]
    );
    assert_eq!(
        message_at(&diags, t, 5),
        "`add_typing` writes `Imports[\"typing\"]` (in place inside an item), which effect boundary `typing-fixed` forbids"
    );
}

const OPERATORS: &str = r#"from typing import Dict

from pkg.containers import Imports, Names
from pkg.model import Model


class Tags(set[str]):
    pass


class Legacy(Dict[str, int]):
    pass


class Merging(dict[str, int]):
    def __ior__(self, other):
        return self


def merge(target: Imports, other: Imports) -> None:
    target |= other


def extend(names: Names) -> None:
    names += ["x"]


def tags(t: Tags) -> None:
    t -= {"x"}
    t &= {"y"}
    t ^= {"z"}


def legacy(table: Legacy, other: Legacy) -> None:
    table |= other


def own(m: Merging, other: Merging) -> None:
    m |= other


def through_attribute(model: Model, other: Imports) -> None:
    model.imports |= other


def plain(target: dict[str, set[str]], other: dict[str, set[str]]) -> None:
    target |= other


def hand(imports: Imports) -> None:
    plain(imports, {})


def joined(t: Tags) -> set[str]:
    return t | {"x"}
"#;

/// An in-place operator on an instance of a class deriving from a builtin container changes its
/// items as `update` does, where the class inherits the in-place method (`|=` of a `dict` or a
/// `typing.Dict` subclass, `+=` of a list, `-=`, `&=`, `^=` of a set), also when the instance is
/// stored back to the attribute holding it. A class defining the method itself writes nothing
/// at the operator, nor does the plain operator. A helper taking a builtin container changes
/// the items of the instance a caller hands it, reported at the call.
#[test]
fn in_place_operators_change_the_items_of_a_subclass_instance() {
    let contract = "[[tool.heki.write-owners]]\nname = \"items\"\n\
         targets = [\"pkg.containers.Imports[*]\", \"pkg.containers.Names[*]\", \
         \"pkg.operators.*[*]\"]\nallowed-writers = [\"pkg.containers.*\"]\n";
    let p = items_project("items_operators", contract);
    p.write("pkg/operators.py", OPERATORS);
    let diags = diagnostics(&p);
    let o = "pkg/operators.py";
    let in_operators: Vec<_> = (found(&diags).into_iter())
        .filter(|(path, ..)| path == o)
        .collect();
    let (imports, tags) = ("pkg.containers.Imports[*]", "pkg.operators.*[*]");
    assert_eq!(
        in_operators,
        vec![
            d(o, 21, "MUT201", "merge", imports),
            d(o, 25, "MUT201", "extend", "pkg.containers.Names[*]"),
            d(o, 29, "MUT201", "tags", tags),
            d(o, 30, "MUT201", "tags", tags),
            d(o, 31, "MUT201", "tags", tags),
            d(o, 35, "MUT201", "legacy", tags),
            d(o, 43, "MUT201", "through_attribute", imports),
            d(o, 51, "MUT201", "hand", imports),
        ]
    );
    assert_eq!(
        message_at(&diags, o, 21),
        "`merge` writes `pkg.containers.Imports[*]` (in place) outside the write owners of `items`"
    );
}

const UNKNOWN: &str = r#"from pkg.containers import Imports


def helper(holder) -> None:
    holder.imports["x"] = {"y"}


def change(box) -> None:
    box["k"] = {"v"}
    del box["k2"]
    box["k3"] |= {"w"}
    box["k4"].add("x")
    box.update({})
    box |= {}


def session_add(session, obj) -> None:
    session.add(obj)


def tied(box) -> None:
    box["k"] = {"v"}


def caller(imports: Imports) -> None:
    tied(imports)
"#;

/// An item stored or deleted with the subscript syntax on an object of unknown class may change
/// the items of an instance of an items target: `MUT205` and an effect boundary's
/// `unresolved-writes` report it, also on an attribute of such an object, which writes the
/// attribute too; the boundary reports the first of them in its scope. A method named like a
/// container's is no such change (`box["k4"].add(x)`, a call the boundary cannot resolve,
/// `box.update({})`, `session.add(obj)`), nor is an in-place operator on the object. When every
/// caller types the object, `MUT201` reports the callers instead.
#[test]
fn an_item_changed_on_an_object_of_unknown_class_cannot_be_told() {
    let p = items_project("items_unknown", "");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\n\
         select = [\"MUT201\", \"MUT205\", \"EFF201\"]\n\n\
         [[tool.heki.write-owners]]\nname = \"imports\"\n\
         targets = [\"pkg.containers.Imports[*]\"]\nallowed-writers = [\"pkg.containers.*\"]\n\
         unresolved = \"report\"\n\n\
         [[tool.heki.write-owners]]\nname = \"model\"\n\
         targets = [\"pkg.model.Model.imports\"]\nallowed-writers = [\"pkg.model.*\"]\n\
         unresolved = \"report\"\n\n\
         [[tool.heki.effect-boundaries]]\nname = \"fixed\"\n\
         scopes = [\"pkg.unknown.change\"]\nforbid = [\"writes-targets\"]\n\
         write-targets = [\"Imports[*]\"]\nunresolved = \"report\"\n",
    )
    .write("pkg/unknown.py", UNKNOWN);
    let diags = diagnostics(&p);
    let u = "pkg/unknown.py";
    let mut in_unknown: Vec<_> = (found(&diags).into_iter())
        .filter(|(path, ..)| path == u)
        .collect();
    in_unknown.sort();
    let (items, fixed) = ("[*]", "fixed:unresolved-writes:[*]");
    assert_eq!(
        in_unknown,
        vec![
            d(u, 5, "MUT205", "helper", items),
            d(u, 5, "MUT205", "helper", "imports"),
            d(u, 9, "EFF201", "change", fixed),
            d(u, 9, "MUT205", "change", items),
            d(u, 10, "MUT205", "change", items),
            d(u, 11, "MUT205", "change", items),
            d(u, 12, "EFF201", "change", "fixed:unresolved-calls"),
            d(u, 26, "MUT201", "caller", "pkg.containers.Imports[*]"),
        ]
    );
    let message = |code: &str| {
        (diags.iter())
            .find(|x| x["path"] == u && x["line"] == 9 && x["rule_code"] == code)
            .unwrap()["message"]
            .as_str()
            .unwrap()
    };
    assert_eq!(
        message("MUT205"),
        "`change` changes an item (in place) of an object of unknown class outside the write owners of `imports`: heki cannot tell whether it writes `pkg.containers.Imports[*]`"
    );
    assert!(
        message("EFF201")
            .starts_with("`change` writes an item on an object of unknown class (in place)"),
        "{}",
        message("EFF201")
    );
}

const UNKNOWN_KEYS: &str = r#"def change(box, name) -> None:
    box["os"] = 1
    box["typing"] = 2
    box[name] = 3
    del box["os"]
    box["os"] += 1
    box["typing"] += 1
"#;

/// An item changed on an object of unknown class names the key it is written under: an entry
/// target `Class["key"]` is reported for that key and for a key heki cannot read, not for another
/// constant key; a `Class[*]` target is reported for every key.
#[test]
fn an_item_changed_on_an_object_of_unknown_class_keeps_its_key() {
    let p = items_project("items_unknown_keys", "");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT205\"]\n\n\
         [[tool.heki.write-owners]]\nname = \"entry\"\n\
         targets = [\"pkg.containers.Imports[\\\"typing\\\"]\"]\n\
         allowed-writers = [\"pkg.containers.*\"]\nunresolved = \"report\"\n",
    )
    .write("pkg/keys.py", UNKNOWN_KEYS);
    let diags = diagnostics(&p);
    let mut lines: Vec<u64> = (found(&diags).into_iter())
        .filter(|(path, ..)| path == "pkg/keys.py")
        .map(|(_, line, ..)| line)
        .collect();
    lines.sort_unstable();
    assert_eq!(lines, vec![3, 4, 7], "{diags:#?}");
}
