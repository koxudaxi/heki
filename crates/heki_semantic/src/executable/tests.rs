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
            "if x:\n    a\nif y:  # excl\n    b\nelif z:  # excl\n    c\nelse:\n    d\n",
            vec![(1, vec![2, 8])],
        ),
        // The test of an `elif` that is left out is run.
        (
            "if x:\n    a\nelif y:  # excl\n    b\nelse:\n    c\n",
            vec![(1, vec![2, 3])],
        ),
        (
            "if x:\n    a\nelif y:  # excl\n    b\nc\n",
            vec![(1, vec![2, 3])],
        ),
        (
            "if x:\n    a\nelif y:  # excl\n    b\nelse:  # excl\n    c\n",
            vec![],
        ),
        // An `else` with nothing to run.
        (
            "def f():\n    if x:\n        a\n    else:\n        b: int\n    c\n",
            vec![(2, vec![3, 6])],
        ),
        (
            "for x in y:\n    a\nelse:  # excl\n    b\nc\n",
            vec![(1, vec![2, 5])],
        ),
        (
            "match x:\n    case 1:\n        a\n    case _:  # excl\n        b\nc\n",
            vec![],
        ),
        (
            "match x:\n    case 1:\n        a\n    case 2:  # excl\n        b\nc\n",
            vec![(1, vec![3, 6])],
        ),
        (
            "match x:\n    case 1: a\n    case 2:\n        b\nc\n",
            vec![],
        ),
    ] {
        assert_eq!(branches(source), expected, "{source}");
    }
}

#[test]
fn a_suite_on_the_line_of_its_header_is_told_by_where_it_leads() {
    for (suite, expected) in [
        ("if x: return 1\n    b\n", vec![(2, vec![-1, 3])]),
        ("if x: a; raise E\n    b\n", vec![(2, vec![-1, 3])]),
        ("if x: a\n    else: b\n    c\n", vec![(2, vec![4, 3])]),
        (
            "for y in x:\n        if y: continue\n        a\n",
            vec![(2, vec![3, -1]), (3, vec![2, 4])],
        ),
        (
            "while x:\n        if y: break\n        a\n    b\n",
            vec![(2, vec![3, 5]), (3, vec![5, 4])],
        ),
        (
            "with x:\n        if y: return\n        a\n",
            vec![(3, vec![2, 4])],
        ),
        (
            "try:\n        if x: raise E\n        if y: return\n        a\n    except E:\n        b\n",
            vec![(3, vec![6, 4]), (4, vec![-1, 5])],
        ),
        (
            "try:\n        if y: return\n        a\n    finally:\n        b\n",
            vec![(3, vec![6, 4])],
        ),
        // Both ways lead to one line, or the lines of the suite are more.
        ("if x: a\n    b\n", vec![]),
        ("if x: return\n", vec![]),
        ("if x: a(\n        b)\n    c\n", vec![]),
        ("for y in x: a\n    b\n", vec![]),
        (
            "for y in x:\n        if y: continue\n",
            vec![(2, vec![3, -1])],
        ),
    ] {
        let source = format!("def f():\n    {suite}");
        assert_eq!(branches(&source), expected, "{source}");
    }
}

#[test]
fn the_end_of_a_with_leads_to_its_last_item() {
    let source = "def f():\n    with (\n        x,\n        y,\n    ):\n        if a:\n            b\n    c\n";
    assert_eq!(branches(source), [(6, vec![7, 4])]);
}

#[test]
fn a_step_of_a_run_is_matched_with_the_way_it_takes() {
    let steps = |source: &str, expected: &[(u32, i32, Option<usize>)]| {
        let code = read(source, PythonVersion::PY315);
        let [branch] = &code.branches[..] else {
            panic!("one branch")
        };
        for (from, to, way) in expected {
            let found: Vec<bool> = (branch.targets.iter())
                .map(|target| branch.matches_arc(target, *from, *to))
                .collect();
            let expected: Vec<bool> = (0..found.len()).map(|i| Some(i) == *way).collect();
            assert_eq!(found, expected, "{from} {to}");
        }
    };
    steps(
        "if (\n    x\n):\n    a\n    b\nc\n",
        &[
            (1, 4, Some(0)),
            (2, 5, Some(0)),
            (2, 6, Some(1)),
            (3, -1, Some(1)),
            // Inside the header, and from elsewhere.
            (1, 2, None),
            (4, 6, None),
        ],
    );
    steps(
        "def f():\n    if x: return 1\n    return 0\n",
        &[(2, -1, Some(0)), (2, 3, Some(1)), (3, -1, None)],
    );
    steps(
        "match x:\n    case 1:\n        a\n    case 2:\n        b\nc\n",
        &[
            (2, 3, Some(0)),
            (4, 5, Some(1)),
            (4, 6, Some(2)),
            // To the next case, and out of a body.
            (2, 4, None),
            (3, 6, None),
            (5, -1, None),
        ],
    );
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
