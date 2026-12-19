//! Stores a function makes only when tests of its parameters pass (`fresh-objects = "allow"`),
//! end to end through the real binary: a call whose arguments fail the tests keeps nothing, so
//! the object it returns, or the object it is handed, stays new; a test on the caller's own
//! parameter is the caller's callers' to decide.

mod common;

use common::Project;
use serde_json::Value;

/// A tree copy that registers each copy into an older object unless told not to, and the
/// functions using it.
const TREE: &str = r#"from __future__ import annotations

from copy import deepcopy


class Ref:
    def __init__(self) -> None:
        self.children: list[DT] = []


class DT:
    def __init__(self, ref: Ref | None = None) -> None:
        self.ref = ref
        self.is_list = False
        self.members: list[DT] = []

    def register(self) -> None:
        if self.ref:
            self.ref.children.append(self)

    def model_copy(self) -> DT:
        return deepcopy(self)


def copy_node(dt: DT) -> DT:
    copied = dt.model_copy()
    copied.members = []
    return copied


def copy_tree(dt: DT, *, register: bool = True) -> DT:
    copied = copy_node(dt)
    copied.members = [copy_tree(member, register=register) for member in dt.members]
    if register:
        copied.register()
    return copied


def copy_tree_plain(dt: DT) -> DT:
    copied = copy_node(dt)
    copied.members = [copy_tree_plain(member) for member in dt.members]
    return copied


def register_tree(dt: DT) -> None:
    for member in dt.members:
        register_tree(member)
    dt.register()


def merge(new: DT, flag: bool) -> None:
    new.is_list = flag


def a_flag_false_then_register(dt: DT) -> DT:
    copied = copy_tree(dt, register=False)
    merge(copied, flag=True)
    register_tree(copied)
    return copied


def b_plain_then_register(dt: DT) -> DT:
    copied = copy_tree_plain(dt)
    merge(copied, flag=True)
    register_tree(copied)
    return copied


def c_flag_true(dt: DT) -> DT:
    copied = copy_tree(dt)
    merge(copied, flag=True)
    return copied


def e_plain_direct(dt: DT) -> DT:
    copied = copy_tree_plain(dt)
    copied.is_list = True
    register_tree(copied)
    return copied
"#;

const TREE_CONFIG: &str = r#"[project]
name = "t"

[tool.heki.lint]
select = ["EFF201"]

[[tool.heki.effect-boundaries]]
name = "tree-passes"
scopes = ["pkg.core.a_*", "pkg.core.b_*", "pkg.core.c_*", "pkg.core.e_*"]
forbid-writes = ["DT.is_list"]
allow-writes = []
"#;

/// Helpers that keep what they make or what they are handed only under tests of their
/// parameters.
const MODEL: &str = r#"from __future__ import annotations

import copy


class Node:
    def __init__(self) -> None:
        self.flag = False
        self.parent: Node | None = None
        self.children: list[Node] = []

    def adopt(self) -> None:
        if self.parent is not None:
            self.parent.children.append(self)


KEPT: list[Node] = []


def copy_node(node: Node) -> Node:
    return copy.deepcopy(node)


def copy_registered(node: Node, *, register: bool = True) -> Node:
    copied = copy_node(node)
    if register:
        copied.adopt()
    return copied


def copy_quietly(node: Node, *, register: bool = False) -> Node:
    copied = copy_node(node)
    if register:
        KEPT.append(copied)
    return copied


def copy_into(node: Node, registry: list[Node] | None = None) -> Node:
    copied = copy_node(node)
    if registry is not None:
        registry.append(copied)
    return copied


def copy_if_flags(node: Node, flags: list[int]) -> Node:
    copied = copy_node(node)
    if flags:
        KEPT.append(copied)
    return copied


def copy_after_changing_flags_here(node: Node, flags: list[int]) -> Node:
    copied = copy_node(node)
    flags.append(1)
    if flags:
        KEPT.append(copied)
    return copied


def relay_after_changing_flags(node: Node, flags: list[int]) -> Node:
    flags.append(1)
    return copy_if_flags(node, flags)


def copy_kept_twice(node: Node, *, first: bool = False, second: bool = False) -> Node:
    copied = copy_node(node)
    if first:
        KEPT.append(copied)
    if second:
        copied.adopt()
    return copied


def copy_relayed(node: Node, *, register: bool = True) -> Node:
    return copy_registered(node, register=register)


def attach(node: Node, *, keep: bool = True) -> None:
    if keep:
        KEPT.append(node)


def attach_relayed(node: Node, keep: bool) -> None:
    attach(node, keep=keep)


def set_flag(node: Node) -> None:
    node.flag = True


def make_holder(*, keep: bool = False) -> Node:
    holder = Node()
    if keep:
        KEPT.append(holder)
    return holder


def copy_held(node: Node, *, keep: bool = False, link: bool = False) -> Node:
    copied = copy_node(node)
    holder = make_holder(keep=keep)
    if link:
        holder.parent = copied
    return copied
"#;

/// The scope functions: those whose names end in `_kept` are reported at their `set_flag` call.
const PASSES: &str = r#"from __future__ import annotations

from pkg.model import (
    Node,
    attach,
    attach_relayed,
    copy_after_changing_flags_here,
    copy_held,
    copy_if_flags,
    copy_into,
    copy_kept_twice,
    copy_node,
    copy_quietly,
    copy_registered,
    copy_relayed,
    relay_after_changing_flags,
    set_flag,
)


def flag_false(node: Node) -> Node:
    copied = copy_registered(node, register=False)
    set_flag(copied)
    return copied


def flag_default_kept(node: Node) -> Node:
    copied = copy_registered(node)
    set_flag(copied)
    return copied


def flag_true_kept(node: Node) -> Node:
    copied = copy_registered(node, register=True)
    set_flag(copied)
    return copied


def flag_of_the_caller_kept(node: Node, register: bool) -> Node:
    copied = copy_registered(node, register=register)
    set_flag(copied)
    return copied


def flag_of_the_caller_tested_first(node: Node, register: bool) -> Node | None:
    if not register:
        copied = copy_registered(node, register=register)
        set_flag(copied)
        return copied
    return None


def flag_of_a_variable_kept(node: Node) -> Node:
    register = bool(node.children)
    copied = copy_registered(node, register=register)
    set_flag(copied)
    return copied


def default_false(node: Node) -> Node:
    copied = copy_quietly(node)
    set_flag(copied)
    return copied


def default_false_passed_true_kept(node: Node) -> Node:
    copied = copy_quietly(node, register=True)
    set_flag(copied)
    return copied


def registry_left_out(node: Node) -> Node:
    copied = copy_into(node)
    set_flag(copied)
    return copied


def registry_none(node: Node) -> Node:
    copied = copy_into(node, None)
    set_flag(copied)
    return copied


def registry_passed_kept(node: Node, items: list[Node]) -> Node:
    copied = copy_into(node, items)
    set_flag(copied)
    return copied


def empty_flags_unchanged(node: Node) -> Node:
    copied = copy_if_flags(node, [])
    set_flag(copied)
    return copied


def empty_flags_changed_here_kept(node: Node) -> Node:
    copied = copy_after_changing_flags_here(node, [])
    set_flag(copied)
    return copied


def empty_flags_changed_by_the_relay_kept(node: Node) -> Node:
    copied = relay_after_changing_flags(node, [])
    set_flag(copied)
    return copied


def neither_store(node: Node) -> Node:
    copied = copy_kept_twice(node)
    set_flag(copied)
    return copied


def first_store_kept(node: Node) -> Node:
    copied = copy_kept_twice(node, first=True)
    set_flag(copied)
    return copied


def second_store_kept(node: Node) -> Node:
    copied = copy_kept_twice(node, second=True)
    set_flag(copied)
    return copied


def relayed_false(node: Node) -> Node:
    copied = copy_relayed(node, register=False)
    set_flag(copied)
    return copied


def relayed_default_kept(node: Node) -> Node:
    copied = copy_relayed(node)
    set_flag(copied)
    return copied


def attach_without_keeping(node: Node) -> Node:
    copied = copy_node(node)
    attach(copied, keep=False)
    set_flag(copied)
    return copied


def attach_keeping_kept(node: Node) -> Node:
    copied = copy_node(node)
    attach(copied)
    set_flag(copied)
    return copied


def attach_relayed_without_keeping(node: Node) -> Node:
    copied = copy_node(node)
    attach_relayed(copied, False)
    set_flag(copied)
    return copied


def attach_relayed_keeping_kept(node: Node, keep: bool) -> Node:
    copied = copy_node(node)
    attach_relayed(copied, keep)
    set_flag(copied)
    return copied


def held_but_not_linked(node: Node) -> Node:
    copied = copy_held(node, keep=True)
    set_flag(copied)
    return copied


def linked_but_not_held(node: Node) -> Node:
    copied = copy_held(node, link=True)
    set_flag(copied)
    return copied


def held_and_linked_kept(node: Node) -> Node:
    copied = copy_held(node, keep=True, link=True)
    set_flag(copied)
    return copied
"#;

const CONFIG: &str = r#"[project]
name = "t"

[tool.heki.lint]
select = ["EFF201"]

[[tool.heki.effect-boundaries]]
name = "no-node-writes"
scopes = ["pkg.passes"]
forbid-writes = ["Node.flag"]
"#;

fn diagnostics(p: &Project) -> Vec<Value> {
    let (code, stdout, stderr) = p.check(&["--output-format", "json"]);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    serde_json::from_str(&stdout).unwrap()
}

/// `(qualname, line)` of every report in `path`.
fn reports(diags: &[Value], path: &str) -> Vec<(String, u64)> {
    let mut out: Vec<(String, u64)> = diags
        .iter()
        .filter(|d| d["path"] == path)
        .map(|d| {
            (
                d["qualname"].as_str().unwrap().to_owned(),
                d["line"].as_u64().unwrap(),
            )
        })
        .collect();
    out.sort();
    out
}

/// The line of the first line of `text` holding `needle` after the definition of `func`.
fn line_of(source: &str, func: &str, needle: &str) -> u64 {
    let lines: Vec<&str> = source.lines().collect();
    let def = lines
        .iter()
        .position(|l| l.starts_with(&format!("def {func}(")))
        .unwrap_or_else(|| panic!("no {func}"));
    let at = (lines[def..].iter())
        .position(|l| l.contains(needle))
        .unwrap_or_else(|| panic!("no {needle} in {func}"));
    u64::try_from(def + at + 1).unwrap()
}

#[test]
fn a_copy_made_with_its_registration_turned_off_stays_new() {
    let p = Project::new("guarded_keeps_tree");
    p.write("pyproject.toml", TREE_CONFIG)
        .write("pkg/__init__.py", "")
        .write("pkg/core.py", TREE);
    let found = reports(&diagnostics(&p), "pkg/core.py");
    let at = |func: &str, text: &str| (func.to_owned(), line_of(TREE, func, text));
    // The copy is registered before the write only where the call leaves `register` true.
    assert_eq!(found, vec![at("c_flag_true", "merge(copied")]);
}

#[test]
fn a_call_failing_the_tests_of_a_store_keeps_nothing() {
    let p = Project::new("guarded_keeps");
    p.write("pyproject.toml", CONFIG)
        .write("pkg/__init__.py", "")
        .write("pkg/model.py", MODEL)
        .write("pkg/passes.py", PASSES);
    let found = reports(&diagnostics(&p), "pkg/passes.py");
    let mut expected: Vec<(String, u64)> = PASSES
        .lines()
        .filter_map(|l| l.strip_prefix("def ")?.split_once('('))
        .map(|(func, _)| func)
        .filter(|func| func.ends_with("_kept"))
        .map(|func| (func.to_owned(), line_of(PASSES, func, "set_flag(copied)")))
        .collect();
    expected.sort();
    assert_eq!(found, expected);
}

/// Helpers that store the node they are handed only when a flag is true, then write it: in the
/// helper itself, and through a relay handing the flag on.
const WRITING_HELPERS: &str = r#"from __future__ import annotations


class Node:
    def __init__(self) -> None:
        self.parent: Node | None = None


KEPT: list[Node] = []


def add_child(parent: Node, child: Node, *, register: bool = True) -> None:
    if register:
        KEPT.append(child)
    child.parent = parent


def _add_child(parent: Node, child: Node, *, register: bool = True) -> None:
    if register:
        KEPT.append(child)
    child.parent = parent


def relay(parent: Node, child: Node, register: bool) -> None:
    add_child(parent, child, register=register)


def validate(child: Node, errors: list[str]) -> None:
    if child.parent is None:
        errors.append("no parent")


def add_checked(parent: Node, child: Node, errors: list[str]) -> None:
    validate(child, errors)
    if errors:
        KEPT.append(child)
    child.parent = parent


def add_checked_after(parent: Node, child: Node, errors: list[str]) -> None:
    if errors:
        KEPT.append(child)
    child.parent = parent
    validate(child, errors)


def count(errors: list[str]) -> int:
    return len(errors)


def add_counted(parent: Node, child: Node, errors: list[str]) -> None:
    count(errors)
    if errors:
        KEPT.append(child)
    child.parent = parent


def register_failed(child: Node, errors: list[str]) -> None:
    if errors:
        KEPT.append(child)


def add_registered(parent: Node, child: Node, errors: list[str]) -> None:
    validate(child, errors)
    register_failed(child, errors)
    child.parent = parent


class Validator:
    def __init__(self, errors: list[str]) -> None:
        self.errors = errors

    def check(self, child: Node) -> None:
        if child.parent is None:
            self.errors.append("no parent")


def add_validated(parent: Node, child: Node, errors: list[str]) -> None:
    Validator(errors).check(child)
    if errors:
        KEPT.append(child)
    child.parent = parent


def add_flagged(parent: Node, child: Node, *, errors: list[str]) -> None:
    if errors:
        KEPT.append(child)
    child.parent = parent


def checked_relay(parent: Node, child: Node, errors: list[str]) -> None:
    validate(child, errors)
    add_flagged(parent, child, errors=errors)


def relay_checking_after(parent: Node, child: Node, errors: list[str]) -> None:
    add_flagged(parent, child, errors=errors)
    validate(child, errors)


def relay_testing_first(parent: Node, child: Node, errors: list[str]) -> None:
    if errors:
        return
    validate(child, errors)
    add_flagged(parent, child, errors=errors)


def recorded_before_the_fill(parent: Node, child: Node, errors: list[str]) -> None:
    if errors:
        return
    register_failed(child, errors)
    validate(child, errors)
    child.parent = parent


class Linker:
    def check(self, child: Node) -> None:
        if child.parent is None:
            self.errors.append("no parent")

    def link(self, parent: Node, child: Node, errors: list[str]) -> None:
        if errors:
            return
        self.errors = errors
        self.check(child)
        add_flagged(parent, child, errors=errors)


def pages(rows: list[str]) -> int:
    return len(rows) // 50


def wide(rows: list[str]) -> bool:
    return len(rows) > 10


def capped(rows: list[str]) -> bool:
    return len(rows) >= 1000


def register_empty(child: Node, rows: list[str]) -> None:
    if not rows:
        KEPT.append(child)


def read_four_times(parent: Node, child: Node, rows: list[str]) -> None:
    if rows:
        count(rows)
        pages(rows)
        wide(rows)
        capped(rows)
        register_empty(child, rows)
    child.parent = parent
"#;

/// The functions handing those helpers a node they make: those whose names end in `_kept` are
/// reported at their call of the helper.
const WRITING_PASSES: &str = r#"from pkg.model import (
    Linker,
    Node,
    _add_child,
    add_checked,
    add_checked_after,
    add_child,
    add_counted,
    add_flagged,
    add_registered,
    add_validated,
    checked_relay,
    read_four_times,
    recorded_before_the_fill,
    relay,
    relay_checking_after,
    relay_testing_first,
    validate,
)


def registration_off(parent: Node) -> Node:
    child = Node()
    add_child(parent, child, register=False)
    return child


def registration_by_default_kept(parent: Node) -> Node:
    child = Node()
    add_child(parent, child)
    return child


def registration_on_kept(parent: Node) -> Node:
    child = Node()
    add_child(parent, child, register=True)
    return child


def relayed_off(parent: Node) -> Node:
    child = Node()
    relay(parent, child, False)
    return child


def relayed_on_kept(parent: Node) -> Node:
    child = Node()
    relay(parent, child, True)
    return child


def tested_first(parent: Node, register: bool) -> Node:
    child = Node()
    if not register:
        add_child(parent, child, register=register)
    return child


def flag_of_the_caller_kept(parent: Node, register: bool) -> Node:
    child = Node()
    add_child(parent, child, register=register)
    return child


def private_off(parent: Node) -> Node:
    child = Node()
    _add_child(parent, child, register=False)
    return child


def private_by_default_kept(parent: Node) -> Node:
    child = Node()
    _add_child(parent, child)
    return child


def errors_filled_before_the_test_kept(parent: Node) -> Node:
    child = Node()
    add_checked(parent, child, [])
    return child


def errors_filled_after_the_write(parent: Node) -> Node:
    child = Node()
    add_checked_after(parent, child, [])
    return child


def errors_read_before_the_test(parent: Node) -> Node:
    child = Node()
    add_counted(parent, child, [])
    return child


def errors_filled_before_a_helper_testing_them_kept(parent: Node) -> Node:
    child = Node()
    add_registered(parent, child, [])
    return child


def errors_kept_by_a_validator_before_the_test_kept(parent: Node) -> Node:
    child = Node()
    add_validated(parent, child, [])
    return child


def errors_filled_before_a_relayed_call_kept(parent: Node) -> Node:
    child = Node()
    checked_relay(parent, child, [])
    return child


def errors_filled_after_a_relayed_call(parent: Node) -> Node:
    child = Node()
    relay_checking_after(parent, child, [])
    return child


def errors_tested_then_filled_before_a_relayed_call_kept(parent: Node) -> Node:
    child = Node()
    relay_testing_first(parent, child, [])
    return child


def errors_filled_after_a_helper_testing_them(parent: Node) -> Node:
    child = Node()
    recorded_before_the_fill(parent, child, [])
    return child


def errors_stored_then_filled_kept(parent: Node) -> Node:
    child = Node()
    Linker().link(parent, child, [])
    return child


def rows_read_by_four_helpers(parent: Node, rows: list[str]) -> Node:
    child = Node()
    read_four_times(parent, child, rows)
    return child


def made_here_filled_before_a_helper_testing_them_kept(
    parent: Node, errors: list[str]
) -> Node | None:
    if errors:
        return None
    child = Node()
    validate(child, errors)
    add_flagged(parent, child, errors=errors)
    return child


def made_here_filled_after_a_helper_testing_them(
    parent: Node, errors: list[str]
) -> Node | None:
    if errors:
        return None
    child = Node()
    add_flagged(parent, child, errors=errors)
    validate(child, errors)
    return child
"#;

/// A helper storing its parameter only where a flag is true and writing it after the store: a
/// call passing `False`, also through a relay or behind a test of the caller's own flag, hands
/// over a node nothing kept before the write, under an effect boundary and under a
/// `write-owners` contract judging the private helper's write at its calls. An empty list a call
/// of the helper fills, or keeps where other code may fill it, before the write decides nothing,
/// also for a test a helper it calls makes, or one a helper the relay calls after the fill makes,
/// even where the relay tested the list before the fill, or kept it where a method fills it; a
/// test made before a call that only reads the list, or before the fill, still decides it;
/// one filled only after the write or the relayed call, or handed before the test to a call only
/// reading it, still decides the test. A node the caller makes after testing its own list, which a
/// call fills before the helper tests it, is kept there too.
#[test]
fn a_write_after_a_store_a_call_turns_off_constructs_what_the_call_hands_over() {
    let p = Project::new("guarded_keeps_writing_helpers");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"EFF201\", \"MUT201\"]\n\n[[tool.heki.effect-boundaries]]\nname = \"no-parent\"\nscopes = [\"pkg.passes\"]\nforbid-writes = [\"Node.parent\"]\n\n[[tool.heki.write-owners]]\nname = \"parent\"\ntargets = [\"pkg.model.Node.parent\"]\nallowed-writers = [\"pkg.model.add_child\", \"pkg.model.Node.*\"]\n",
    )
    .write("pkg/__init__.py", "")
    .write("pkg/model.py", WRITING_HELPERS)
    .write("pkg/passes.py", WRITING_PASSES);
    let diags = diagnostics(&p);
    let of = |code: &str| -> Vec<(String, u64)> {
        let mut out: Vec<(String, u64)> = (diags.iter())
            .filter(|d| d["path"] == "pkg/passes.py" && d["rule_code"] == code)
            .map(|d| {
                let func = d["qualname"].as_str().unwrap().to_owned();
                (func, d["line"].as_u64().unwrap())
            })
            .collect();
        out.sort();
        out
    };
    let at = |func: &str| {
        (
            func.to_owned(),
            line_of(WRITING_PASSES, func, "(parent, child"),
        )
    };
    let mut boundary: Vec<(String, u64)> = WRITING_PASSES
        .lines()
        .filter_map(|l| l.strip_prefix("def ")?.split_once('('))
        .map(|(func, _)| func)
        .filter(|func| func.ends_with("_kept"))
        .map(at)
        .collect();
    boundary.sort();
    assert_eq!(of("EFF201"), boundary);
    assert_eq!(of("MUT201"), vec![at("private_by_default_kept")]);
}
