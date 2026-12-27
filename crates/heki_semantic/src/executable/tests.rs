//! The lines are those of CPython's code objects (`co_lines`), but where a test says otherwise.

use super::*;
use crate::analyze_module;
use heki_ast::parse_module;
use heki_env::PythonVersion;

/// Leaves out what has the comment `excl`, and the branches of what has the comment `nobr`.
fn read(source: &str, version: PythonVersion) -> ExecutableCode {
    let module = parse_module(source).unwrap();
    let lines = LineIndex::from_source(source);
    let profile = RuntimeProfile::from(version);
    let model = analyze_module(&module, source, profile);
    let holds = |comment: &str, first: u32, last: u32| {
        let lines = source.lines().skip(first as usize - 1);
        (lines.take((last - first + 1) as usize)).any(|line| line.contains(comment))
    };
    model.executable_code_with(
        &module,
        &lines,
        profile,
        &|first, last| holds("# excl", first, last),
        &|first, last| holds("# nobr", first, last),
    )
}

fn lines(source: &str) -> Vec<u32> {
    let code = read(source, PythonVersion::PY315);
    code.statements.iter().map(|stmt| stmt.line).collect()
}

/// Each branch with the lines its ways out lead to.
fn branches(source: &str) -> Vec<(u32, Vec<i32>)> {
    let code = read(source, PythonVersion::PY315);
    (code.branches.iter())
        .map(|branch| {
            let targets = branch.targets.iter().map(BranchTarget::expected_line);
            (branch.decision_line, targets.collect())
        })
        .collect()
}

#[test]
fn what_has_no_instructions_is_no_statement() {
    let source = "\
\"\"\"Docstring.\"\"\"
x: int
(y): int
x.a: int
class C:
    \"\"\"Docstring.\"\"\"
    a: int
    (b): int
    c: int = 1
    if x:
        d: int
def f(v):
    \"\"\"Docstring.\"\"\"
    global x
    a: int
    v.b: int
    'no docstring'
    return v
";
    for (version, expected) in [
        (
            PythonVersion::PY313,
            &[2, 4, 5, 7, 9, 10, 11, 12, 16, 17, 18][..],
        ),
        (PythonVersion::PY315, &[2, 4, 5, 9, 10, 11, 12, 16, 17, 18]),
    ] {
        let code = read(source, version);
        let found: Vec<u32> = code.statements.iter().map(|stmt| stmt.line).collect();
        assert_eq!(found, expected, "{version:?}");
    }
    let postponed = "from __future__ import annotations\nclass C:\n    a: int\n";
    assert_eq!(lines(postponed), [1, 2, 3]);
}

#[test]
fn a_definition_runs_on_the_lines_of_its_decorators_and_its_keyword() {
    let source = "\
@one
@two(
    1,
)
# comment
def f(
    a=1,
):
    return (
        a
    )
@one
class C(
    object,
): pass
";
    let code = read(source, PythonVersion::PY315);
    let found: Vec<_> = code.statements.iter().map(|stmt| stmt.hit_lines).collect();
    assert_eq!(
        found,
        [
            (1, 1),
            (2, 4),
            (6, 8),
            (9, 11),
            (12, 12),
            (13, 15),
            (15, 15)
        ]
    );
}

#[test]
fn the_body_of_an_overload_is_left_out() {
    let source = "\
import typing
from typing_extensions import overload as ov
@ov
def f(v: int) -> int: ...
@typing.overload
def f(v: str) -> str:
    \"\"\"Docstring.\"\"\"
    pass
@ov
def f(v: bytes) -> bytes:
    return v
@other
def g():
    pass
";
    assert_eq!(lines(source), [1, 2, 3, 4, 5, 6, 9, 10, 11, 12, 13, 14]);
}

#[test]
fn code_the_compiler_drops_is_no_statement() {
    for (source, expected) in [
        (
            "if False:\n    a\nelif 0:\n    b\nelse:\n    c\n",
            &[1, 3, 6][..],
        ),
        (
            "if x:\n    a\nelif True:\n    b\nelif y:\n    c\nelse:\n    d\ne\n",
            &[1, 2, 3, 4, 9],
        ),
        ("if not '':\n    a\nelse:\n    b\n", &[1, 2]),
        ("if __debug__ and 1:\n    a\nelse:\n    b\n", &[1, 2]),
        ("if x and None:\n    a\nb\n", &[1, 3]),
        ("if x or ...:\n    a\nelse:\n    b\n", &[1, 2]),
        ("if x or 0.0 or 0j or b'':\n    a\nb\n", &[1, 2, 3]),
        ("while 0:\n    a\nelse:\n    b\nc\n", &[1, 4, 5]),
        ("while True:\n    a\nelse:\n    b\nc\n", &[1, 2]),
        ("while True:\n    break\nelse:\n    b\nc\n", &[1, 2, 5]),
        (
            "while True:\n    for y in x:\n        break\nc\n",
            &[1, 2, 3],
        ),
        ("def f():\n    return\n    a\nb\n", &[1, 2, 4]),
        ("def f():\n    assert False, x\n    a\nb\n", &[1, 2, 4]),
        ("def f():\n    assert True\n    a\n", &[1, 2, 3]),
        (
            "def f():\n    if x:\n        return\n    else:\n        raise\n    a\n",
            &[1, 2, 3, 5],
        ),
        (
            "def f():\n    try:\n        return\n    finally:\n        a\n    b\n",
            &[1, 2, 3, 5],
        ),
        (
            "def f():\n    try:\n        return\n    except E:\n        a\n    b\n",
            &[1, 2, 3, 4, 5, 6],
        ),
        (
            "def f():\n    try:\n        return\n    except E:\n        a\n    else:\n        c\n",
            &[1, 2, 3, 4, 5],
        ),
        (
            "def f():\n    with x:\n        return\n    a\n",
            &[1, 2, 3, 4],
        ),
        (
            "def f():\n    match x:\n        case 1:\n            return\n        case _:\n            raise\n    a\n",
            &[1, 2, 3, 4, 5, 6],
        ),
        ("for x in y:\n    continue\n    a\nb\n", &[1, 2, 4]),
    ] {
        assert_eq!(lines(source), expected, "{source}");
    }
}

#[test]
fn a_branch_leads_into_its_clause_or_past_it() {
    for (source, expected) in [
        ("if x:\n    a\nb\n", vec![(1, vec![2, 3])]),
        ("if x:\n    a\n", vec![(1, vec![2, -1])]),
        ("if x:\n    a\nelse:\n    b\n", vec![(1, vec![2, 4])]),
        (
            "if x:\n    a\nelif y:\n    b\nelse:\n    c\n",
            vec![(1, vec![2, 3]), (3, vec![4, 6])],
        ),
        (
            "@d\ndef f():\n    if x:\n        a\n",
            vec![(3, vec![4, -1])],
        ),
        (
            "for x in y:\n    if x:\n        a\nb\n",
            vec![(1, vec![2, 4]), (2, vec![3, 1])],
        ),
        ("while x:\n    a\nelse:\n    b\n", vec![(1, vec![2, 4])]),
        (
            "try:\n    if x:\n        a\nexcept E:\n    b\nelse:\n    c\nfinally:\n    d\n",
            vec![(2, vec![3, 7])],
        ),
        (
            "try:\n    if x:\n        a\nfinally:\n    d\n",
            vec![(2, vec![3, 5])],
        ),
        (
            "match x:\n    case 1:\n        a\n    case 2:\n        b\nc\n",
            vec![(1, vec![3, 5, 6])],
        ),
        (
            "match x:\n    case 1:\n        a\n    case -1 | _:\n        b\nc\n",
            vec![(1, vec![3, 5])],
        ),
        (
            "match x:\n    case 1:\n        a\n    case y if y:\n        b\n",
            vec![(1, vec![3, 5, -1])],
        ),
        ("match x:\n    case _:\n        a\n", vec![]),
        // One way only.
        ("if True:\n    a\nelse:\n    b\n", vec![]),
        (
            "if x:\n    a\nelif True:\n    b\nelse:\n    c\n",
            vec![(1, vec![2, 3])],
        ),
        ("while True:\n    a\n", vec![]),
        ("def f():\n    if x:\n        a: int\n", vec![]),
        // Left out by the caller.
        ("if x:  # nobr\n    a\nb\n", vec![]),
        ("match x:  # nobr\n    case 1:\n        a\n", vec![]),
        (
            "if x:  # excl\n    a\nelif y:\n    b\n",
            vec![(3, vec![4, -1])],
        ),
        ("if x:\n    a\nelse:  # excl\n    b\n", vec![]),
        (
            "if x:\n    a\nif y:  # excl\n    b\nelse:\n    c\n",
            vec![(1, vec![2, 6])],
        ),
        (
            "if x:\n    a\nif y:  # excl\n    b\nelif z:\n    c\n",
            vec![(1, vec![2, 5]), (5, vec![6, -1])],
        ),
        (
            "for x in y:\n    a\nelse:  # excl\n    b\nc\n",
            vec![(1, vec![2, 5])],
        ),
        (
            "match x:\n    case 1:\n        a\n    case _:  # excl\n        b\nc\n",
            vec![(1, vec![3, 6])],
        ),
    ] {
        assert_eq!(branches(source), expected, "{source}");
    }
}

#[test]
fn a_step_of_a_run_is_matched_with_the_way_it_takes() {
    let source = "if (\n    x\n):\n    a\n    b\nc\n";
    let code = read(source, PythonVersion::PY315);
    let [branch] = &code.branches[..] else {
        panic!("one branch")
    };
    let [into, past] = &branch.targets[..] else {
        panic!("two ways")
    };
    for (from, to, is_into, is_past) in [
        (1, 4, true, false),
        (2, 5, true, false),
        (2, 6, false, true),
        (3, -1, false, true),
        // Inside the header, and from elsewhere.
        (1, 2, false, false),
        (4, 6, false, false),
    ] {
        assert_eq!(branch.matches_arc(into, from, to), is_into, "{from} {to}");
        assert_eq!(branch.matches_arc(past, from, to), is_past, "{from} {to}");
    }
}

#[test]
fn what_is_left_out_is_told() {
    let source = "\
from typing import TYPE_CHECKING
if TYPE_CHECKING:
    import a
else:
    a = None
@one  # excl
def f():
    b
def g():  # excl
    b
try:  # excl
    c
except E:
    d
else:
    e
with x:  # excl
    f
for y in x:  # excl
    g
match x:
    case 1:  # excl
        h
try:
    i
except E:  # excl
    j
finally:  # excl
    k
l  # excl
m
";
    let code = read(source, PythonVersion::PY315);
    let expected = [
        2, 3, 6, 7, 8, 9, 10, 11, 12, 13, 14, 16, 17, 18, 19, 20, 22, 23, 26, 27, 29, 30,
    ];
    assert_eq!(code.excluded_lines, expected);
    let found: Vec<u32> = code.statements.iter().map(|stmt| stmt.line).collect();
    assert_eq!(found, [1, 5, 21, 24, 25, 31]);
}
