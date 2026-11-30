//! The members a project class inherits from a standard-library base, end to end through the
//! real binary, under an effect boundary that reports what it cannot judge (`unresolved =
//! "report"`): a base whose stubs root it at a builtin container (`OrderedDict`, `Counter`)
//! gives its own members (`move_to_end`, `popitem`, `most_common`) when no class an instance may
//! be overrides a member the base declares or binds a name starting with an underscore (a
//! special method a builtin calls back, a private helper the library calls). Any other
//! base keeps them unknown: a library method resolved from the stubs carries no effects, so a
//! base whose code may call the project's overrides (`Thread.start` runs `run`,
//! `NodeVisitor.visit` a `visit_*` method), a base the stubs do not root at a builtin, a
//! bundled third-party base, and a base heki cannot read stay unresolved.
//!
//! Every scope marks the lines that must be reported (`# unresolved`: a call heki cannot
//! resolve); every other line must not be.

mod common;

use common::Project;
use serde_json::Value;

const CONFIG: &str = r#"[project]
name = "t"

[tool.heki.lint]
select = ["EFF201"]

[[tool.heki.effect-boundaries]]
name = "no-flag-writes"
scopes = ["pkg.passes.*"]
write-universe = ["Node.flag"]
allow-writes = []
unresolved = "report"
"#;

const MODEL: &str = r#"from collections import Counter, OrderedDict


class Node:
    flag: bool = False


class Cache(OrderedDict[str, int]):
    def touch(self, key: str) -> None:
        self.move_to_end(key)

    def drop_oldest(self) -> None:
        self.popitem(last=False)


class Plain(OrderedDict):
    def touch(self, key: str) -> None:
        self.move_to_end(key)


class Deep(Cache):
    def again(self, key: str) -> None:
        self.move_to_end(key, last=False)


class Tally(Counter[str]):
    def top(self) -> list[tuple[str, int]]:
        return self.most_common(1)
"#;

const RESOLVED: &str = r#"from pkg.model import Cache, Deep, Plain, Tally


def touch(cache: Cache) -> None:
    cache.touch("a")


def drop(cache: Cache) -> None:
    cache.drop_oldest()


def pop_direct(cache: Cache) -> int:
    return cache.popitem()[1].bit_length()


def plain(p: Plain) -> None:
    p.touch("a")
    p.move_to_end("b")


def deep(d: Deep) -> None:
    d.again("a")
    d.move_to_end("b")


def tally(t: Tally) -> None:
    t.top()
    t.most_common(2)
"#;

const OVERRIDES: &str = r#"import traceback
from collections import OrderedDict


class Fallback(OrderedDict[str, int]):
    def __missing__(self, key: str) -> int:
        return 0


class Logged(OrderedDict[str, int]):
    def __setitem__(self, key: str, value: int) -> None:
        super().__setitem__(key, value)


class Base(OrderedDict[str, int]):
    pass


class Sub(Base):
    def __getitem__(self, key: str) -> int:
        return 0


class Own(OrderedDict[str, int]):
    def popitem(self, last: bool = True) -> tuple[str, int]:
        return ("a", 1)


class Frames(traceback.StackSummary):
    def _should_show_carets(self, start: int, end: int, lines: list[str]) -> bool:
        return True


class Hooked(OrderedDict[str, int]):
    _hook = None


class Patched(OrderedDict[str, int]):
    pass


def hook(self: Patched) -> None:
    pass


Patched._finish = hook
"#;

const KEPT_UNKNOWN: &str = r#"import traceback

from pkg.passes.overrides import Base, Fallback, Frames, Hooked, Logged, Own, Patched


def fallback(f: Fallback) -> None:
    f.move_to_end("a")  # unresolved


def logged(l: Logged) -> None:
    l.popitem()  # unresolved


def a_subclass_overrides(b: Base) -> None:
    b.move_to_end("a")  # unresolved


def private_helper_override(f: Frames, frame: traceback.FrameSummary) -> None:
    f.format_frame_summary(frame)  # unresolved


def private_attribute(h: Hooked) -> None:
    h.move_to_end("a")  # unresolved


def private_name_stored_on_the_class(p: Patched) -> None:
    p.popitem()  # unresolved


def own_override_wins(o: Own) -> int:
    return o.popitem()[1].bit_length()
"#;

const CALLBACKS: &str = r#"import ast
import json
import logging
import threading
from collections import UserDict, deque

import yaml
from openpyxl.utils.indexed_list import IndexedList


class Worker(threading.Thread):
    def run(self) -> None:
        pass


class Encoder(json.JSONEncoder):
    def default(self, o: object) -> object:
        return 0


class Sink(logging.Handler):
    def emit(self, record: logging.LogRecord) -> None:
        pass


class Store(UserDict):
    def __setitem__(self, key: str, value: int) -> None:
        pass


class Names(ast.NodeVisitor):
    def visit_Name(self, node: ast.Name) -> None:
        pass


class Ring(deque):
    pass


class Loader(yaml.SafeLoader):
    pass


class Rows(IndexedList):
    pass


def start(w: Worker) -> None:
    w.start()  # unresolved


def encode(e: Encoder) -> None:
    e.encode(1)  # unresolved


def handle(h: Sink, record: logging.LogRecord) -> None:
    h.handle(record)  # unresolved


def update(s: Store) -> None:
    s.update({"a": 1})  # unresolved


def visit(v: Names, tree: ast.AST) -> None:
    v.visit(tree)  # unresolved


def rotate(r: Ring) -> None:
    r.rotate(1)  # unresolved


def unread_base(l: Loader) -> None:
    l.construct_document(None)  # unresolved


def third_party_base(r: Rows) -> None:
    r.add("a")  # unresolved
"#;

/// `(path, line)` of every `EFF201` report of a call heki cannot resolve.
fn reported(p: &Project) -> Vec<(String, u64)> {
    let (code, stdout, stderr) = p.check(&["--output-format", "json"]);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let mut out: Vec<(String, u64)> = diags
        .iter()
        .filter(|d| d["rule_code"] == "EFF201")
        .map(|d| {
            let message = d["message"].as_str().unwrap();
            assert!(message.contains("a call heki cannot resolve"), "{message}");
            (
                d["path"].as_str().unwrap().to_owned(),
                d["line"].as_u64().unwrap(),
            )
        })
        .collect();
    out.sort();
    out
}

/// The `(path, line)` of every line of `files` ending in `# unresolved`.
fn marked(files: &[(&str, &str)]) -> Vec<(String, u64)> {
    let mut out = Vec::new();
    for (path, text) in files {
        for (i, line) in text.lines().enumerate() {
            if line.trim_end().ends_with("# unresolved") {
                out.push(((*path).to_owned(), i as u64 + 1));
            }
        }
    }
    out.sort();
    out
}

fn check_marks(name: &str, files: &[(&str, &str)]) {
    let p = Project::new(name);
    p.write("pyproject.toml", CONFIG);
    p.write("pkg/__init__.py", "");
    p.write("pkg/model.py", MODEL);
    p.write("pkg/passes/__init__.py", "");
    for (path, text) in files {
        p.write(path, text);
    }
    assert_eq!(reported(&p), marked(files));
}

#[test]
fn members_of_a_base_rooted_at_a_builtin_container() {
    check_marks("rooted", &[("pkg/passes/resolved.py", RESOLVED)]);
}

#[test]
fn an_override_the_base_may_call_back_keeps_them_unknown() {
    check_marks(
        "overrides",
        &[
            ("pkg/passes/overrides.py", OVERRIDES),
            ("pkg/passes/kept_unknown.py", KEPT_UNKNOWN),
        ],
    );
}

#[test]
fn bases_that_may_run_project_code_or_are_not_the_standard_library_stay_unknown() {
    check_marks("callbacks", &[("pkg/passes/callbacks.py", CALLBACKS)]);
}
