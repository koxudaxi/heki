//! The class of a builtin value from the expression that makes it, end to end through the real
//! binary, under an effect boundary that reports what it cannot judge (`unresolved = "report"`):
//! what a builtin or standard-library method returns, the overload a call passing its arguments
//! by position runs (`match.group()`, `match.group(1, 2)`), a library class's type arguments
//! (`re.Match[str]`), an operator on operands of one builtin class (`"A" + s`, `n + 1`), an item of
//! a `TypedDict` at a key its class declares, a loop or comprehension variable, an unpacked tuple,
//! and `Mapping.get(key, default)`.
//!
//! Every scope marks the lines that must be reported with what is reported there (`# unresolved`:
//! a call heki cannot resolve); every other line must not be.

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
forbid-writes = ["Node.flag"]
allow-writes = []
unresolved = "report"
"#;

const MODEL: &str = r#"from typing import NotRequired, TypedDict


class Node:
    flag: bool = False


class Payload(TypedDict):
    name: str
    count: int


class Extended(Payload):
    tags: NotRequired[list[str]]


class Text:
    def __radd__(self, other: str) -> "Text":
        return self

    def lower(self) -> "Text":
        return self
"#;

const METHOD_RESULTS: &str = r#"import re
from pathlib import Path


def chained(texts: dict[str, str], match: re.Match[str]) -> bool:
    text = texts["k"]
    return text.strip().startswith("a") and match.group().lower() == "a"


def one_group(match: re.Match[str]) -> str:
    return match.group(1).lower() + match[0].lower() + match.string.lower()


def split_parts(s: str) -> list[str]:
    return [part.strip() for part in s.split(",")]


def file_lines(p: Path) -> str:
    return p.read_text().splitlines()[0].strip()


def encoded(s: str) -> str:
    return s.encode().decode().title()


# A tuple of groups has no `lower`: the call raises, running nothing.
def two_groups(match: re.Match[str]) -> str:
    return match.group(1, 2).lower()


# A group or a tuple of groups: the call runs `str.lower` or raises, running nothing.
def unpacked_groups(match: re.Match[str], names: list[str]) -> str:
    return match.group(*names).lower()


def untyped_match(match) -> str:
    return match.group().lower()  # unresolved
"#;

const OPERATORS: &str = r#"from pkg.model import Text
from vendor import Unknown


def concatenated(s: str) -> str:
    return ("A" + s).lower() + (s + s).upper()


def counted(n: int) -> str:
    return (n + 1).to_bytes(2, "big").hex() + str((n * n).bit_length())


def accumulated(values: list[int]) -> int:
    total = 0
    for v in values:
        total += v
    return total.bit_length()


def mixed_numbers(n: int, x: float) -> bool:
    return (n + x).is_integer()  # unresolved


def repeated(s: str) -> str:
    return (s * 2).upper()  # unresolved


def reflected(s: str, t: Text) -> object:
    return (s + t).lower()  # unresolved


def unknown_operand(s: str, u: Unknown) -> str:
    return (s + u).lower()  # unresolved


def untyped(n) -> int:
    return (n + 1).bit_length()  # unresolved
"#;

const TYPED_DICT_ITEMS: &str = r#"from pkg.model import Extended, Payload


def declared(p: Payload) -> str:
    return p["name"].upper() + str(p["count"].bit_length())


def inherited(p: Extended) -> str:
    return p["name"].upper() + p["tags"][0].lower()


def undeclared(p: Payload) -> str:
    return p["other"].upper()  # unresolved


def computed(p: Payload, key: str) -> str:
    return p[key].upper()  # unresolved
"#;

const BINDINGS: &str = r#"from collections.abc import Mapping


def loop_target(names: list[str]) -> list[str]:
    out = []
    for name in names:
        out.append(name.upper())
    return out


def comprehension_target(names: set[str]) -> list[str]:
    return sorted(n.lower() for n in names)


def unpacked_tuple(pair: tuple[str, int]) -> str:
    a, b = pair
    return a.upper() + str(b.bit_length())


def unpacked_items(d: dict[str, int]) -> int:
    total = 0
    for k, v in d.items():
        total += v.bit_length() + len(k.upper())
    return total


def partitioned(s: str) -> str:
    head, _, tail = s.partition(":")
    return head.strip() + tail.strip()


def mapping_default(m: Mapping[str, str], k: str) -> str:
    return m.get(k, "x").upper()


def untyped_items(items) -> list[str]:
    return [i.upper() for i in items]  # unresolved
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
fn builtin_method_results_and_the_overload_a_call_runs() {
    check_marks(
        "method_results",
        &[("pkg/passes/method_results.py", METHOD_RESULTS)],
    );
}

#[test]
fn operators_on_operands_of_one_builtin_class() {
    check_marks("operators", &[("pkg/passes/operators.py", OPERATORS)]);
}

#[test]
fn typed_dict_items_at_declared_keys() {
    check_marks(
        "typed_dict_items",
        &[("pkg/passes/typed_dict_items.py", TYPED_DICT_ITEMS)],
    );
}

#[test]
fn loop_targets_unpacked_tuples_and_mapping_defaults() {
    check_marks("bindings", &[("pkg/passes/bindings.py", BINDINGS)]);
}
