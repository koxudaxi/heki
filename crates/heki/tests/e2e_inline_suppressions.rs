//! `lint.inline-suppressions` as a table: the inline suppression comments of every tool `deny`
//! covers are reported (`inline-suppression`), except where an allow table allows them.

mod common;

use common::Project;
use serde_json::Value;

/// A project whose package `pkg` holds `files`, with `lint` after `[tool.heki.lint]`.
fn project(name: &str, lint: &str, files: &[(&str, &str)]) -> Project {
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        &format!("[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = []\n{lint}"),
    );
    p.write("pkg/__init__.py", "");
    for (rel, text) in files {
        p.write(rel, text);
    }
    p
}

fn reports(p: &Project) -> Vec<Value> {
    let (_, stdout, stderr) = p.heki(&["check", "--output-format", "json"]);
    serde_json::from_str(&stdout).unwrap_or_else(|e| panic!("{e}: {stdout} {stderr}"))
}

/// `(line, target, qualname)` of each report.
fn found(reports: &[Value]) -> Vec<(u64, String, String)> {
    reports
        .iter()
        .map(|d| {
            assert_eq!(d["rule_code"], "inline-suppression", "{d}");
            (
                d["line"].as_u64().unwrap(),
                d["target"].as_str().unwrap().to_owned(),
                d["qualname"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

/// The lines of the reports.
fn lines(reports: &[Value]) -> Vec<u64> {
    reports
        .iter()
        .map(|d| d["line"].as_u64().unwrap())
        .collect()
}

/// One comment of each tool.
const FORMS: &str = r#"# pyright: basic
# mypy: allow-untyped-defs
# flake8: noqa
"""Forms of every tool."""
import os  # noqa: F401
import sys  # noqa : F401 because it is re-exported
import json  # ruff: ignore[F401]
import re  # pylint: disable=unused-import
import ast  # nosec B403
import yaml  # type: ignore[import-untyped]
import toml  # pyright: ignore[reportMissingImports]
import tomllib  # ty: ignore[unresolved-import]
import attr  # pyrefly: ignore[missing-import]
import abc  # heki: ignore[EFF101]


def load():  # pragma: no cover
    return 1
"#;

/// The lines of `FORMS` that hold each tool's comment.
const TOOL_LINES: &[(&str, &[u64])] = &[
    ("heki", &[14]),
    ("noqa", &[5, 6]),
    ("ruff", &[7]),
    ("flake8", &[3]),
    ("pylint", &[8]),
    ("bandit", &[9]),
    ("type-ignore", &[10]),
    ("mypy", &[2]),
    ("pyright", &[1, 11]),
    ("ty", &[12]),
    ("pyrefly", &[13]),
    ("coverage", &[17]),
    ("linters", &[3, 5, 6, 7, 8, 9]),
    ("type-checkers", &[1, 2, 10, 11, 12, 13]),
    ("all", &[1, 2, 3, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 17]),
];

#[test]
fn every_tool_s_comment_is_reported_and_an_allow_table_of_the_tool_allows_it() {
    let denied = "[tool.heki.lint.inline-suppressions]\ndeny = \"all\"\n";
    let p = project("inline_forms", denied, &[("pkg/forms.py", FORMS)]);
    let all = reports(&p);
    let module = |line: u64, target: &str| (line, target.to_owned(), "<module>".to_owned());
    assert_eq!(
        found(&all),
        [
            module(1, "# pyright: basic"),
            module(2, "# mypy: allow-untyped-defs"),
            module(3, "# flake8: noqa"),
            module(5, "# noqa: F401"),
            module(6, "# noqa: F401"),
            module(7, "# ruff: ignore[F401]"),
            module(8, "# pylint: disable=unused-import"),
            module(9, "# nosec B403"),
            module(10, "# type: ignore[import-untyped]"),
            module(11, "# pyright: ignore[reportMissingImports]"),
            module(12, "# ty: ignore[unresolved-import]"),
            module(13, "# pyrefly: ignore[missing-import]"),
            module(14, "# heki: ignore[EFF101]"),
            (17, "# pragma: no cover".to_owned(), "load".to_owned()),
        ]
    );
    let message = |line: u64| {
        let d = all.iter().find(|d| d["line"] == line).unwrap();
        (d["message"].as_str().unwrap(), d["help"].as_str().unwrap())
    };
    assert_eq!(
        message(1),
        (
            "`# pyright: basic` suppresses type checker errors in the whole file",
            "fix the type error, or ask a maintainer to allow this comment in `lint.inline-suppressions`"
        )
    );
    assert_eq!(
        message(5),
        (
            "`# noqa: F401` suppresses linter reports inline",
            "fix what the linter reports, or ask a maintainer to allow this comment in `lint.inline-suppressions`"
        )
    );
    assert_eq!(
        message(17),
        (
            "`# pragma: no cover` excludes code from coverage",
            "test the code, or ask a maintainer to allow this comment in `lint.inline-suppressions`"
        )
    );
    assert_eq!(
        message(14),
        (
            "`# heki: ignore[EFF101]` suppresses heki rules inline",
            "fix what heki reports, or ask a maintainer to allow this comment in `lint.inline-suppressions`"
        )
    );
    assert!(all.iter().all(|d| d["rule_slug"] == "inline-suppressions"
        && d["severity"] == "error"
        && d["certainty"] == "exact"
        && d["fix"].is_null()));

    let every: Vec<u64> = lines(&all);
    for (name, its_lines) in TOOL_LINES {
        let allowed = format!(
            "{denied}\n[[tool.heki.lint.inline-suppressions.allow]]\ntools = [\"{name}\"]\n"
        );
        let p = project("inline_allowed", &allowed, &[("pkg/forms.py", FORMS)]);
        let left: Vec<u64> = (every.iter().copied())
            .filter(|l| !its_lines.contains(l))
            .collect();
        assert_eq!(lines(&reports(&p)), left, "{name}");
        let only = format!("[tool.heki.lint.inline-suppressions]\ndeny = [\"{name}\"]\n");
        let p = project("inline_denied", &only, &[("pkg/forms.py", FORMS)]);
        assert_eq!(lines(&reports(&p)), *its_lines, "{name}");
    }
}

/// `"report"` is the table `deny = ["heki"]`, and `"allow"` and no setting report nothing.
#[test]
fn report_is_the_table_that_denies_heki_s_comments() {
    let run = |lint: &str| {
        let p = project("inline_words", lint, &[("pkg/forms.py", FORMS)]);
        p.heki(&["check", "--output-format", "json"])
    };
    let word = run("inline-suppressions = \"report\"\n");
    let table = run("[tool.heki.lint.inline-suppressions]\ndeny = [\"heki\"]\n");
    assert_eq!(word, table);
    let found = found(&serde_json::from_str::<Vec<Value>>(&word.1).unwrap());
    assert_eq!(
        found,
        [(
            14,
            "# heki: ignore[EFF101]".to_owned(),
            "<module>".to_owned()
        )]
    );
    for lint in ["", "inline-suppressions = \"allow\"\n"] {
        let (code, stdout, stderr) = run(lint);
        assert_eq!((code, stdout.trim()), (0, "[]"), "{lint}: {stderr}");
    }
}

/// Comment tokens only: the same text in a string, a docstring, or an f-string is no comment.
#[test]
fn text_in_strings_and_docstrings_is_never_a_comment() {
    let source = "\"\"\"Module docstring with # noqa: E501 and # type: ignore.\"\"\"\nTEXT = \"# pragma: no cover\"\nSQL = '''\n# pylint: disable=all\n'''\nx = f\"{1}  # nosec\"\n\n\ndef f():\n    \"\"\"# mypy: ignore-errors\"\"\"\n    return 1  # type: ignore\n";
    let p = project(
        "inline_strings",
        "[tool.heki.lint.inline-suppressions]\n",
        &[("pkg/strings.py", source)],
    );
    assert_eq!(
        found(&reports(&p)),
        [(11, "# type: ignore".to_owned(), "f".to_owned())]
    );
}

/// The code of each report is the scope of the code its comment silences, and an allow table's
/// `scopes` hold what a contract's `allowed-*` entries name: a function with what is nested in
/// it, a class with its methods, a module with its body.
#[test]
fn a_comment_is_judged_in_the_scope_it_silences() {
    let source = "\
import os  # noqa: F401


@decorate  # noqa: B008
def load(
    path,  # noqa: ARG001
):
    value = 1  # noqa: E501
    fn = lambda: 1  # noqa: E731

    def inner():
        return 2  # noqa: E501
    return value
    # noqa: E501 at the end


class Store:
    limit = 1  # noqa: E501

    def save(self):
        return 1  # noqa: E501
";
    let scoped = |scopes: &str| {
        let lint = format!(
            "[tool.heki.lint.inline-suppressions]\n\n[[tool.heki.lint.inline-suppressions.allow]]\ntools = [\"linters\"]\nscopes = [{scopes}]\n"
        );
        let p = project("inline_scopes", &lint, &[("pkg/places.py", source)]);
        reports(&p)
    };
    let all = scoped("\"pkg.other\"");
    let at = |line: u64, qualname: &str| (line, qualname.to_owned());
    assert_eq!(
        found(&all)
            .into_iter()
            .map(|(l, _, q)| (l, q))
            .collect::<Vec<_>>(),
        [
            at(1, "<module>"),
            at(4, "load"),
            at(6, "load"),
            at(8, "load"),
            at(9, "load.<locals>.<lambda>"),
            at(12, "load.<locals>.inner"),
            at(14, "<module>"),
            at(18, "Store"),
            at(21, "Store.save"),
        ]
    );
    assert_eq!(lines(&scoped("\"pkg.places.load\"")), [1, 14, 18, 21]);
    assert_eq!(
        lines(&scoped("\"pkg.places.Store\"")),
        [1, 4, 6, 8, 9, 12, 14]
    );
    assert_eq!(
        lines(&scoped(
            "\"pkg.places.Store.save\", \"pkg.places.<module>\""
        )),
        [4, 6, 8, 9, 12, 18]
    );
    assert_eq!(lines(&scoped("\"pkg.places\"")), [0; 0]);
    assert_eq!(lines(&scoped("\"pkg.*\"")), [0; 0]);
}

/// A `scopes` entry that names nothing allows the comments nowhere. It is reported as a contract
/// entry that names nothing is: a warning at the `scopes` of each table listing it, from a
/// pattern or a table, which `unmatched-contract-entries` makes an error. An entry that holds
/// some comment's code says nothing: a class body, or the functions nested in one.
#[test]
fn a_scope_that_names_nothing_is_reported() {
    let source = "\
class Store:
    size: int = None  # type: ignore[assignment]

    def put(self):
        def inner():
            return 1  # noqa: E501

        return inner
";
    let allow = |scopes: &str| {
        format!(
            "\n[[tool.heki.lint.inline-suppressions.allow]]\ntools = [\"all\"]\nscopes = [{scopes}]\n"
        )
    };
    let run = |lint: &str, tables: &str| {
        let lint = format!("{lint}[tool.heki.lint.inline-suppressions]\ndeny = \"all\"\n{tables}");
        let p = project("inline_scopes_unmatched", &lint, &[("pkg/repo.py", source)]);
        let (code, stdout, stderr) = p.heki(&["check"]);
        let notes = (stderr.lines())
            .filter(|l| l.contains("of `lint.inline-suppressions.allow`"))
            .map(str::to_owned)
            .collect::<Vec<_>>();
        (code, notes, format!("{stdout}{stderr}"))
    };
    // The first table's scopes hold the comments: a class body by a table, and the functions
    // nested in a method by `<locals>`. The second's name nothing, each at its own table, and
    // `repo`, in both, at both.
    let used = allow("\"repo\", { names = [\"Store\"] }, \"pkg.repo.Store.put.<locals>\"");
    let stale = allow("\"repo\", { modules = [\"pkg.gone\"] }, \"{gone,lost}\"");
    let (code, notes, out) = run("", &format!("{used}{stale}"));
    assert_eq!(code, 0, "{out}");
    assert_eq!(
        notes,
        [
            "warning: `scopes` entry `repo` of `lint.inline-suppressions.allow` (from pyproject.toml:11, pyproject.toml:15) names no function or method in the analyzed files",
            "warning: `scopes` entry `{ modules = [\"pkg.gone\"] }` of `lint.inline-suppressions.allow` (from pyproject.toml:15) selects no function: `modules = pkg.gone` names none",
            "warning: `scopes` entry `{gone,lost}` of `lint.inline-suppressions.allow` (from pyproject.toml:15) lists `gone` and `lost`, which name no function or method in the analyzed files",
        ],
        "{out}"
    );
    let (code, notes, out) = run(
        "unmatched-contract-entries = \"error\"\n",
        &allow("\"repo\", \"Store\""),
    );
    assert_eq!((code, notes.len()), (1, 1), "{out}");
    assert!(
        notes[0].starts_with("error: `scopes` entry `repo`"),
        "{out}"
    );
    let (code, notes, out) = run("", &allow("\"pkg.repo\", \"Store\""));
    assert_eq!((code, notes.len()), (0, 0), "{out}");
}

/// A function table in `scopes` holds what it selects with what is nested in it, as in a
/// contract's `allowed-*` entries: every function of a module but its body, the code of the
/// functions a glob names in several modules, and its `exclude` taken out again at any depth.
/// `subclasses-of` and `methods`, which read the project's classes, are an error there.
#[test]
fn a_function_table_in_scopes_holds_what_it_selects() {
    let core = "\
import os  # noqa: F401


def top():
    x = 1  # noqa: E501

    def inner():
        return 2  # noqa: E501

    return inner, x


class C:
    size = 1  # noqa: E501

    def meth(self):
        return 3  # noqa: E501


f = lambda: 4  # noqa: E731
";
    let other = "import os  # noqa: F401\n\n\ndef top():\n    return 1  # noqa: E501\n";
    let files = [("pkg/core.py", core), ("pkg/other.py", other)];
    let lint = |scopes: &str| {
        format!(
            "[tool.heki.lint.inline-suppressions]\n\n[[tool.heki.lint.inline-suppressions.allow]]\ntools = [\"linters\"]\nscopes = [{scopes}]\n"
        )
    };
    let scoped = |scopes: &str| {
        let p = project("inline_scope_tables", &lint(scopes), &files);
        reports(&p)
            .iter()
            .map(|d| {
                (
                    d["path"].as_str().unwrap().to_owned(),
                    d["line"].as_u64().unwrap(),
                )
            })
            .collect::<Vec<_>>()
    };
    let at = |path: &str, line: u64| (format!("pkg/{path}.py"), line);
    assert_eq!(
        scoped("{ modules = [\"pkg.core\"], exclude = [\"pkg.core.<module>\"] }"),
        [
            at("core", 1),
            at("core", 20),
            at("other", 1),
            at("other", 5)
        ]
    );
    assert_eq!(
        scoped("{ modules = [\"pkg.*\"], names = [\"top\"] }"),
        [
            at("core", 1),
            at("core", 14),
            at("core", 17),
            at("core", 20),
            at("other", 1)
        ]
    );
    assert_eq!(
        scoped(
            "{ modules = [\"pkg.core\"], exclude = [{ names = [\"C\"], exclude = [\"C.meth\"] }] }"
        ),
        [at("core", 14), at("other", 1), at("other", 5)]
    );
    // The error points at the key, as a table is no text of the file. `<tests>` stands for a
    // table selecting the test modules by the project's files.
    for (table, written) in [
        ("{ subclasses-of = [\"pkg.core.C\"] }", None),
        ("{ methods = \"meth\" }", None),
        ("{ decorated-with = [\"pkg.core.mark\"] }", None),
        (
            "{ modules = [\"pkg\"], exclude = [{ methods = \"meth\" }] }",
            None,
        ),
        ("\"<tests>\"", Some("<tests>")),
    ] {
        let p = project("inline_scope_table_errors", &lint(table), &files);
        let (code, _, stderr) = p.heki(&["check"]);
        assert_eq!(code, 2, "{table}: {stderr}");
        assert!(
            stderr.contains(&format!(
                "pyproject.toml:10:1: a table in the `scopes` of `lint.inline-suppressions.allow` takes `modules`, `names`, and `exclude`, not `subclasses-of`, `decorated-with`, `methods`, or `<tests>`, as the comments of a file are judged without the declarations of the project: `{}`",
                written.unwrap_or(table)
            )),
            "{table}: {stderr}"
        );
    }
}

/// A next-line comment is judged at the code below it, a range in a module body by the
/// definitions it reaches too, and a file-level comment at the module wherever it is written.
#[test]
fn next_line_range_and_file_level_comments_are_judged_where_they_reach() {
    let ranges = "# pylint: disable=missing-docstring\nimport os\n\n\n# pylint: disable-next=too-many-locals\ndef build():\n    return os\n";
    let tail = "import os\n# pylint: disable=unused-import\nimport re\n";
    let file_level = "def f():\n    # pylint: skip-file\n    return 1\n";
    let files = [
        ("pkg/ranges.py", ranges),
        ("pkg/tail.py", tail),
        ("pkg/file_level.py", file_level),
    ];
    let scoped = |scopes: &str| {
        let lint = format!(
            "[tool.heki.lint.inline-suppressions]\ndeny = [\"pylint\"]\n\n[[tool.heki.lint.inline-suppressions.allow]]\ntools = [\"pylint\"]\nscopes = [{scopes}]\n"
        );
        let p = project("inline_reach", &lint, &files);
        reports(&p)
            .iter()
            .map(|d| {
                (
                    d["path"].as_str().unwrap().to_owned(),
                    d["line"].as_u64().unwrap(),
                    d["qualname"].as_str().unwrap().to_owned(),
                )
            })
            .collect::<Vec<_>>()
    };
    let at = |path: &str, line: u64, qualname: &str| {
        (format!("pkg/{path}.py"), line, qualname.to_owned())
    };
    assert_eq!(
        scoped("\"pkg.other\""),
        [
            at("file_level", 2, "<module>"),
            at("ranges", 1, "<module>"),
            at("ranges", 5, "build"),
            at("tail", 2, "<module>"),
        ]
    );
    // A module-level range reaches `build`, which `<module>` does not hold.
    assert_eq!(
        scoped("\"pkg.ranges.<module>\", \"pkg.tail.<module>\", \"pkg.file_level.f\""),
        [
            at("file_level", 2, "<module>"),
            at("ranges", 1, "<module>"),
            at("ranges", 5, "build"),
        ]
    );
    assert_eq!(
        scoped("\"pkg.ranges.build\", \"pkg.file_level.<module>\""),
        [at("ranges", 1, "<module>"), at("tail", 2, "<module>")]
    );
    assert_eq!(
        scoped("\"pkg.ranges\", \"pkg.tail\", \"pkg.file_level\""),
        []
    );
}

/// A range in a module body reaches the definitions up to the comment that ends it: Ruff's
/// `enable` with its codes, or pylint's `enable` of its messages. pylint's `disable-next` silences
/// the line below it whatever it holds, and its `disable=all` skips the whole file.
#[test]
fn ranges_end_at_their_enable_and_pylint_reads_the_next_line_and_the_file() {
    let closed = "# ruff: disable[E402]\nimport os\n# ruff: enable[E402]\n# pylint: disable=wrong-import-position\nimport re\n# pylint: enable=wrong-import-position\n\n\ndef build():\n    return os, re\n";
    let open = "# ruff: disable[E402]\nimport os\n\n\ndef build():\n    return os\n";
    let below = "# pylint: disable-next=too-many-locals\n\ndef build():\n    return 1\n";
    let whole = "def f():\n    x = 1  # pylint: disable=all\n    return x\n";
    let files = [
        ("pkg/closed.py", closed),
        ("pkg/open.py", open),
        ("pkg/below.py", below),
        ("pkg/whole.py", whole),
    ];
    let scoped = |scopes: &str| {
        let lint = format!(
            "[tool.heki.lint.inline-suppressions]\ndeny = [\"linters\"]\n\n[[tool.heki.lint.inline-suppressions.allow]]\ntools = [\"linters\"]\nscopes = [{scopes}]\n"
        );
        let p = project("inline_range_ends", &lint, &files);
        reports(&p)
    };
    let shown = |reports: &[Value]| -> Vec<(String, u64, String)> {
        (reports.iter())
            .map(|d| {
                (
                    d["path"].as_str().unwrap().to_owned(),
                    d["line"].as_u64().unwrap(),
                    d["qualname"].as_str().unwrap().to_owned(),
                )
            })
            .collect()
    };
    let at = |path: &str, line: u64| (format!("pkg/{path}.py"), line, "<module>".to_owned());
    let modules = scoped(
        "\"pkg.closed.<module>\", \"pkg.open.<module>\", \"pkg.below.build\", \"pkg.whole.f\"",
    );
    // The closed ranges reach no definition. The open one reaches `build`, the `disable-next`
    // the blank line below it, and `disable=all` the whole file.
    assert_eq!(
        shown(&modules),
        [at("below", 1), at("open", 1), at("whole", 2)]
    );
    let messages: Vec<&Value> = modules.iter().map(|d| &d["message"]).collect();
    assert_eq!(
        messages,
        [
            "`# pylint: disable-next=too-many-locals` suppresses linter reports inline",
            "`# ruff: disable[E402]` suppresses linter reports on the lines below it",
            "`# pylint: disable=all` suppresses linter reports in the whole file",
        ]
    );
    assert_eq!(
        shown(&scoped(
            "\"pkg.closed.<module>\", \"pkg.open.<module>\", \"pkg.open.build\", \"pkg.below.<module>\", \"pkg.whole.<module>\""
        )),
        []
    );
}

/// pylint applies a `disable` on its own line to the rest of the block it is written in: in a
/// `try` clause or an `if` branch of the module body, it reaches no definition below the
/// statement. One below the statement reaches the function under it.
#[test]
fn a_pylint_range_in_a_block_of_the_module_body_ends_with_the_block() {
    let guarded = "try:\n    # pylint: disable=import-error\n    import fastjson as json\nexcept ImportError:\n    import json\n\n\ndef load(text):\n    return json.loads(text)\n";
    let branch = "import sys\n\nif sys.platform == \"win32\":\n    # pylint: disable=import-error\n    import winreg\nelse:\n    winreg = None\n\n\ndef read():\n    return winreg\n";
    let below = "if True:\n    pass\n# pylint: disable=import-error\nimport json\n\n\ndef load(text):\n    return json.loads(text)\n";
    // A loop's body and its `else`, a `with` body, and a `case`.
    let blocks = "import contextlib\n\nwhile True:\n    # pylint: disable=import-error\n    import fastjson\n    break\nfor name in ():\n    pass\nelse:\n    # pylint: disable=import-error\n    import ujson\nwith contextlib.suppress(ImportError):\n    # pylint: disable=import-error\n    import orjson\nmatch name:\n    case \"a\":\n        # pylint: disable=import-error\n        import simplejson\n\n\ndef load():\n    return None\n";
    let lint = "[tool.heki.lint.inline-suppressions]\ndeny = [\"pylint\"]\n\n[[tool.heki.lint.inline-suppressions.allow]]\ntools = [\"pylint\"]\nscopes = [\"pkg.guarded.<module>\", \"pkg.branch.<module>\", \"pkg.below.<module>\", \"pkg.blocks.<module>\"]\n";
    let p = project(
        "inline_pylint_blocks",
        lint,
        &[
            ("pkg/guarded.py", guarded),
            ("pkg/branch.py", branch),
            ("pkg/below.py", below),
            ("pkg/blocks.py", blocks),
        ],
    );
    let shown: Vec<(String, u64)> = (reports(&p).iter())
        .map(|d| {
            (
                d["path"].as_str().unwrap().to_owned(),
                d["line"].as_u64().unwrap(),
            )
        })
        .collect();
    assert_eq!(shown, [("pkg/below.py".to_owned(), 3)]);
}

/// pylint ends a range of a message about lines, such as `line-too-long`, with the statement
/// holding the comment, an `except` clause or a `case` (the innermost node of Python's `ast`),
/// and one about nodes with the block. A pragma naming both reaches as far as either. A comment
/// below the last statement of a block is not in it, and its range runs on. Each comment is
/// what pylint 4.1.5 does with a long line or an unresolved import in the definition.
#[test]
fn a_pylint_range_of_a_message_about_lines_ends_with_its_statement() {
    // `hidden` keeps `line-too-long` off: reported.
    let statement = "import sys\n\nif sys.platform == \"win32\":\n    # pylint: disable=line-too-long\n    pass\nelse:\n\n    def hidden():\n        return 1\n";
    // `load` reports a long line: not reported.
    let handler = "try:\n    import fastjson as json\nexcept ImportError:\n    # pylint: disable=line-too-long\n    json = None\nelse:\n\n    def load(text):\n        return json.loads(text)\n";
    // `read` reports both messages: not reported.
    let mixed = "import sys\n\nif sys.platform == \"win32\":\n    # pylint: disable=line-too-long,import-error\n    import winreg\n    # pylint: enable=line-too-long\nelse:\n\n    def read():\n        import winreg\n        return winreg\n";
    // `read` keeps `import-error` off: reported.
    let trailing = "import sys\n\nif sys.platform == \"win32\":\n    import winreg\n    # pylint: disable=import-error\n\n\ndef read():\n    return winreg\n";
    let lint = "[tool.heki.lint.inline-suppressions]\ndeny = [\"pylint\"]\n\n[[tool.heki.lint.inline-suppressions.allow]]\ntools = [\"pylint\"]\nscopes = [\"pkg.statement.<module>\", \"pkg.handler.<module>\", \"pkg.mixed.<module>\", \"pkg.trailing.<module>\"]\n";
    let p = project(
        "inline_pylint_line_messages",
        lint,
        &[
            ("pkg/statement.py", statement),
            ("pkg/handler.py", handler),
            ("pkg/mixed.py", mixed),
            ("pkg/trailing.py", trailing),
        ],
    );
    let shown: Vec<(String, u64, String)> = (reports(&p).iter())
        .map(|d| {
            (
                d["path"].as_str().unwrap().to_owned(),
                d["line"].as_u64().unwrap(),
                d["target"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    let at = |path: &str, line, target: &str| (format!("pkg/{path}.py"), line, target.to_owned());
    assert_eq!(
        shown,
        [
            at("statement", 4, "# pylint: disable=line-too-long"),
            at("trailing", 5, "# pylint: disable=import-error"),
        ]
    );
}

/// pylint ends a range of a message about nodes opened inside an expression with the expression,
/// and one opened after the body of a branch, a loop or a `try` where its node ends it: an `else`
/// that opens with a compound statement measures from that statement, a `try` without an `else`
/// takes no line there, and a `finally` reaches its first statement from the line right above it
/// only. A `case` is one block. Each definition pylint 4.1.5 reports `import-error` in is out of
/// reach. pylint stops on a file whose `else` opens with a `with` and has a range in it: heki reads
/// the `with` as a statement without an `else`.
#[test]
fn a_pylint_range_ends_where_pylint_ends_the_part_of_the_node_holding_it() {
    // `load` reports: in reach of no comment.
    let expr = "__all__ = [\n    # pylint: disable=import-error\n    \"load\",\n]\nSETTINGS = dict(\n    paths=[\n        # pylint: disable=import-error\n        \"a\",\n    ],\n)\nNAMES = [\n    name\n    for name in __all__\n    # pylint: disable=import-error\n    if name\n]\n\n\ndef load():\n    import missing_module\n\n    return missing_module, SETTINGS, NAMES\n";
    // `load`, `read` and `write` report: no comment reaches them.
    let orelse = "import sys\n\nif sys.platform == \"win32\":\n    pass\nelse:\n    try:\n        import json\n    except ImportError:\n        json = None\n    # pylint: disable=import-error\n\n    def load():\n        import missing_module\n\n        return missing_module, json\n\n\nif sys.platform == \"linux\":\n    pass\nelse:\n    if sys.platform == \"darwin\":\n        pass\n    # pylint: disable=import-error\n\n    def read():\n        import missing_module\n\n        return missing_module\n\n\nif sys.platform == \"cygwin\":\n    pass\nelse:\n    while False:\n        pass\n    # pylint: disable=import-error\n\n    def write():\n        import missing_module\n\n        return missing_module\n";
    // `load` reports, `close` and `Closer` do not.
    let last = "try:\n    pass\nfinally:\n    # pylint: disable=import-error\n    import json\n\n    def load():\n        # the module is optional\n        import missing_module\n\n        return missing_module, json\n\n\ntry:\n    pass\nfinally:\n    # pylint: disable=import-error\n    def close():\n        import missing_module\n\n        return missing_module\n\n\ntry:\n    pass\nfinally:\n    # pylint: disable=import-error\n    class Closer:\n        import missing_module\n";
    // `second` and `fourth` report, `first`, `third` and `fifth` do not.
    let reach = "import sys\n\nif sys.platform == \"win32\":\n    pass\nelse:\n    # pylint: disable=import-error\n    for name in (\"a\",):\n\n        def first():\n            import missing_module\n\n            return missing_module\n\n    else:\n\n        def second():\n            import missing_module\n\n            return missing_module\n\n\nif sys.platform == \"win32\":\n    pass\n    # pylint: disable=import-error\nelif sys.platform == \"darwin\":\n\n    def third():\n        import missing_module\n\n        return missing_module\n\nelse:\n\n    def fourth():\n        import missing_module\n\n        return missing_module\n\n\nmatch sys.platform:\n    case \"linux\":\n        if sys.maxsize:\n            # pylint: disable=import-error\n            pass\n\n        def fifth():\n            import missing_module\n\n            return missing_module\n";
    let guard = "import contextlib\nimport sys\n\nif sys.platform == \"win32\":\n    pass\nelse:\n    # pylint: disable=import-error\n    with contextlib.suppress(ImportError):\n\n        def load():\n            import missing_module\n\n            return missing_module\n\n    def read():\n        import missing_module\n\n        return missing_module\n";
    let lint = "[tool.heki.lint.inline-suppressions]\ndeny = [\"pylint\"]\n\n[[tool.heki.lint.inline-suppressions.allow]]\ntools = [\"pylint\"]\nscopes = [\"pkg.expr.<module>\", \"pkg.orelse.<module>\", \"pkg.last.<module>\", \"pkg.reach.<module>\", \"pkg.reach.first\", \"pkg.reach.third\", \"pkg.guard.<module>\", \"pkg.guard.load\"]\n";
    let p = project(
        "inline_pylint_node_parts",
        lint,
        &[
            ("pkg/expr.py", expr),
            ("pkg/orelse.py", orelse),
            ("pkg/last.py", last),
            ("pkg/reach.py", reach),
            ("pkg/guard.py", guard),
        ],
    );
    let shown: Vec<(String, u64)> = (reports(&p).iter())
        .map(|d| {
            (
                d["path"].as_str().unwrap().to_owned(),
                d["line"].as_u64().unwrap(),
            )
        })
        .collect();
    let at = |path: &str, line| (format!("pkg/{path}.py"), line);
    assert_eq!(shown, [at("last", 17), at("last", 27), at("reach", 43)]);
}

/// pylint applies the actions of one pragma in order: `enable=all` before a `disable` closes
/// nothing that is open after it, and after it closes the range it just opened.
#[test]
fn the_actions_of_one_pylint_pragma_apply_in_order() {
    let before = "# pylint: enable=all disable=missing-function-docstring


def build():
    return 1
";
    let after = "# pylint: disable=missing-function-docstring enable=all


def build():
    return 1
";
    let lint = "[tool.heki.lint.inline-suppressions]\ndeny = [\"pylint\"]\n\n[[tool.heki.lint.inline-suppressions.allow]]\ntools = [\"pylint\"]\nscopes = [\"pkg.before.<module>\", \"pkg.after.<module>\"]\n";
    let p = project(
        "inline_pylint_order",
        lint,
        &[("pkg/before.py", before), ("pkg/after.py", after)],
    );
    let shown: Vec<(String, String)> = (reports(&p).iter())
        .map(|d| {
            (
                d["path"].as_str().unwrap().to_owned(),
                d["qualname"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    // The range opened by `disable` reaches `build` in the first file, and in the second the
    // `enable=all` that follows it closes it on its own line.
    assert_eq!(shown, [("pkg/before.py".to_owned(), "<module>".to_owned())]);
}

/// pylint turns a message back on by any name it takes for it: its id or its symbol, an old
/// name, its category, or its checker. A range in a module body ends there, and an allow table
/// names a message by any of them too.
#[test]
fn a_pylint_message_is_the_same_under_each_of_its_names() {
    let range = |enable: &str| {
        format!(
            "# pylint: disable=unused-import\nimport os\n# pylint: enable={enable}\n\n\ndef build():\n    return 1\n"
        )
    };
    let (by_id, other, category, checker) = (
        range("W0611"),
        range("W0612"),
        range("W"),
        range("variables"),
    );
    let old_name = "# pylint: disable=missing-docstring\nimport os\n# pylint: enable=C0114,C0115,missing-function-docstring\n\n\ndef build():\n    return 1\n";
    let files = [
        ("pkg/by_id.py", by_id.as_str()),
        ("pkg/other.py", other.as_str()),
        ("pkg/category.py", category.as_str()),
        ("pkg/checker.py", checker.as_str()),
        ("pkg/old_name.py", old_name),
    ];
    let lint = "[tool.heki.lint.inline-suppressions]\ndeny = [\"pylint\"]\n\n[[tool.heki.lint.inline-suppressions.allow]]\ntools = [\"pylint\"]\nscopes = [\"pkg.by_id.<module>\", \"pkg.other.<module>\", \"pkg.category.<module>\", \"pkg.checker.<module>\", \"pkg.old_name.<module>\"]\n";
    let p = project("inline_pylint_names", lint, &files);
    let shown: Vec<(String, u64)> = (reports(&p).iter())
        .map(|d| {
            (
                d["path"].as_str().unwrap().to_owned(),
                d["line"].as_u64().unwrap(),
            )
        })
        .collect();
    // Only `W0612`, another message, leaves the range open over `build`.
    assert_eq!(shown, [("pkg/other.py".to_owned(), 1)]);

    let source = "import os  # pylint: disable=W0611\nimport re  # pylint: disable=C0111\nx = 1  # pylint: disable=unused-variable\n";
    let codes = "[tool.heki.lint.inline-suppressions]\ndeny = [\"pylint\"]\n\n[[tool.heki.lint.inline-suppressions.allow]]\ntools = [\"pylint\"]\ncodes = [\"unused-import\", \"W0611\", \"missing-docstring\"]\n";
    let p = project("inline_pylint_codes", codes, &[("pkg/codes.py", source)]);
    let left = reports(&p);
    assert_eq!(lines(&left), [3]);
    // The help offers a message once, under the first name a table gives it.
    assert_eq!(
        left[0]["help"],
        "here only `unused-import`, `missing-docstring` are allowed: `# pylint: disable=unused-import, missing-docstring`"
    );

    // A name of several messages is allowed when the tables allow each of them.
    let source = "import os  # pylint: disable=missing-docstring\nimport re  # pylint: disable=unused-import\nx = 1  # pylint: disable=C\n";
    let codes = "[tool.heki.lint.inline-suppressions]\ndeny = [\"pylint\"]\n\n[[tool.heki.lint.inline-suppressions.allow]]\ntools = [\"pylint\"]\ncodes = [\"C0114\", \"C0115\", \"C0116\", \"W\"]\n";
    let p = project(
        "inline_pylint_messages",
        codes,
        &[("pkg/messages.py", source)],
    );
    assert_eq!(lines(&reports(&p)), [3]);
}

/// bandit reads a test by its id or its name and drops the other words, a note: a comment that
/// keeps no test is bare.
#[test]
fn a_nosec_comment_names_the_tests_bandit_reads_in_it() {
    let source = "\
def check(value):
    assert value  # nosec B101 this is intentional
    result = eval(value)  # nosec eval
    return result  # nosec this is intentional
";
    let lint = "[tool.heki.lint.inline-suppressions]\ndeny = [\"bandit\"]\n\n[[tool.heki.lint.inline-suppressions.allow]]\ntools = [\"bandit\"]\ncodes = [\"assert_used\", \"B307\"]\n";
    let p = project("inline_nosec_tests", lint, &[("pkg/check.py", source)]);
    let left = reports(&p);
    assert_eq!(
        found(&left),
        [(4, "# nosec".to_owned(), "check".to_owned())]
    );
    assert_eq!(
        left[0]["help"],
        "here only `assert_used`, `B307` are allowed: `# nosec assert_used, B307`"
    );
}

/// mypy reads `no-x` and `allow-x` as the inverse of `x` and `disallow-x`, so these spellings
/// are judged as the flag they turn off.
#[test]
fn mypy_inverse_spellings_are_judged_as_the_flag_they_relax() {
    let source = "\
# mypy: disallow-untyped-defs=False
# mypy: no-disallow-incomplete-defs
# mypy: no_warn_unused_ignores
# mypy: warn-return-any=False
# mypy: strict-optional=false
# mypy: no-implicit-reexport=False
# mypy: allow-untyped-calls
# mypy: allow-untyped-decorators=False
# mypy: no-disallow-any-generics=False
";
    let lint = "[tool.heki.lint.inline-suppressions]\ndeny = [\"mypy\"]\n";
    let p = project("inline_mypy_inverse", lint, &[("pkg/m.py", source)]);
    let shown: Vec<(u64, String)> = (reports(&p).iter())
        .map(|d| {
            (
                d["line"].as_u64().unwrap(),
                d["target"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    assert_eq!(
        shown,
        [
            (1, "# mypy: allow-untyped-defs".to_owned()),
            (2, "# mypy: allow-incomplete-defs".to_owned()),
            (3, "# mypy: no-warn-unused-ignores".to_owned()),
            (4, "# mypy: no-warn-return-any".to_owned()),
            (5, "# mypy: no-strict-optional".to_owned()),
            (6, "# mypy: implicit-reexport".to_owned()),
            (7, "# mypy: allow-untyped-calls".to_owned()),
        ]
    );
    // An allow table of the flag allows each spelling of it.
    let allowed = format!(
        "{lint}\n[[tool.heki.lint.inline-suppressions.allow]]\ntools = [\"mypy\"]\ncodes = [\"allow-untyped-defs\"]\n"
    );
    let p = project(
        "inline_mypy_inverse_allow",
        &allowed,
        &[("pkg/m.py", source)],
    );
    assert_eq!(lines(&reports(&p)), [2, 3, 4, 5, 6, 7]);

    // mypy reads a boolean value as configparser does (`yes`, `on`, `1`), in any case.
    let values = "# mypy: ignore-errors=yes\n# mypy: allow-untyped-calls=On, warn-return-any=0\n# mypy: ignore-errors=no\n";
    let p = project("inline_mypy_values", lint, &[("pkg/m.py", values)]);
    let shown: Vec<(u64, String)> = (reports(&p).iter())
        .map(|d| {
            (
                d["line"].as_u64().unwrap(),
                d["target"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    assert_eq!(
        shown,
        [
            (1, "# mypy: ignore-errors".to_owned()),
            (2, "# mypy: allow-untyped-calls".to_owned()),
            (2, "# mypy: no-warn-return-any".to_owned()),
        ]
    );

    // The comment the help offers sets each allowed code as mypy reads it: a flag that takes a
    // value with one, and the error codes in `disable-error-code`.
    let allowed = format!(
        "{lint}\n[[tool.heki.lint.inline-suppressions.allow]]\ntools = [\"mypy\"]\ncodes = [\"follow_imports\", \"attr-defined\"]\n"
    );
    let p = project(
        "inline_mypy_example",
        &allowed,
        &[("pkg/m.py", "# mypy: ignore-missing-imports\n")],
    );
    let left = reports(&p);
    assert_eq!(lines(&left), [1]);
    assert_eq!(
        left[0]["help"],
        "here only `follow-imports`, `attr-defined` are allowed: `# mypy: follow-imports=silent, disable-error-code=\"attr-defined\"`"
    );
}

/// The spellings another tool reads that differ from the common ones: a blank before the colon
/// of `# noqa`, Ruff codes written together, pylint pragmas with several actions or after
/// another directive, and bandit tests followed by punctuation. `# heki: ignore[*]` is bare.
#[test]
fn every_spelling_a_tool_reads_is_judged_with_the_codes_it_reads() {
    let source = "\
# ruff: noqa: F401F841
import os  # noqa : F401
import re  # pylint: enable=unused-variable disable=unused-import
import ast  # type: ignore  pylint: enable=unused-import
import sys  # noqa: F401F841
import abc  # nosec B403: imported for the test
x = 1  # heki: ignore[*]
";
    let denied = "[tool.heki.lint.inline-suppressions]\n";
    let p = project("inline_spellings", denied, &[("pkg/spell.py", source)]);
    let module = |line: u64, target: &str| (line, target.to_owned(), "<module>".to_owned());
    assert_eq!(
        found(&reports(&p)),
        [
            module(1, "# ruff: noqa: F401, F841"),
            module(2, "# noqa: F401"),
            module(3, "# pylint: disable=unused-import"),
            module(4, "# type: ignore"),
            module(5, "# noqa: F401F841"),
            module(6, "# nosec B403"),
            module(7, "# heki: ignore[*]"),
        ]
    );
    let tables = "\
[[tool.heki.lint.inline-suppressions.allow]]
tools = [\"linters\"]
codes = [\"F401\", \"unused-import\"]

[[tool.heki.lint.inline-suppressions.allow]]
tools = [\"linters\"]
codes = [\"f841\", \"b403\"]

[[tool.heki.lint.inline-suppressions.allow]]
tools = [\"heki\"]
codes = [\"*\"]

[[tool.heki.lint.inline-suppressions.allow]]
tools = [\"type-ignore\"]
codes = [\"Import-Untyped\"]
";
    let p = project(
        "inline_spellings_allowed",
        &format!("{denied}\n{tables}"),
        &[("pkg/spell.py", source)],
    );
    let left = reports(&p);
    assert_eq!(lines(&left), [4, 7]);
    // A code in the help is written as its tool reads it, and `*` is no code a comment names.
    assert_eq!(
        left[0]["help"],
        "here only `import-untyped` is allowed: `# type: ignore[import-untyped]`"
    );
    assert_eq!(
        left[1]["help"],
        "fix what heki reports, or ask a maintainer to allow this comment in `lint.inline-suppressions`"
    );
    let bandit =
        "[[tool.heki.lint.inline-suppressions.allow]]\ntools = [\"bandit\"]\ncodes = [\"b101\"]\n";
    let p = project(
        "inline_spellings_bandit",
        &format!("{denied}deny = [\"bandit\"]\n\n{bandit}"),
        &[("pkg/spell.py", source)],
    );
    let left = reports(&p);
    assert_eq!(lines(&left), [6]);
    assert_eq!(
        left[0]["help"],
        "here only `B101` is allowed: `# nosec B101`"
    );
    // bandit names its tests in lower case and reads a comment naming a test it does not match
    // as bare: the help writes a test the table names by its name and its id once, by its name
    // in lower case.
    let bandit = "[[tool.heki.lint.inline-suppressions.allow]]\ntools = [\"bandit\"]\ncodes = [\"ASSERT_USED\", \"B101\"]\n";
    let p = project(
        "inline_spellings_bandit_name",
        &format!("{denied}deny = [\"bandit\"]\n\n{bandit}"),
        &[("pkg/spell.py", source)],
    );
    let left = reports(&p);
    assert_eq!(lines(&left), [6]);
    assert_eq!(
        left[0]["help"],
        "here only `assert_used` is allowed: `# nosec assert_used`"
    );
}

/// `codes`: a comment is allowed when the tables allowing its tool there allow every code it
/// names, and a bare one only by a table without `codes`; the help names what is allowed.
#[test]
fn codes_allow_the_comments_that_name_only_them() {
    let source = "\
import yaml  # type: ignore[import-untyped]
import toml  # type: ignore
import ujson  # type: ignore[import-untyped, misc]
import os  # noqa: E501, F401
import re  # noqa: E501
import ast  # noqa: F401, W291
x = 1  # heki: ignore[EFF101]
y = 2  # heki: ignore
z = 3  # noqa: EFF101
w = 4  # type: ignore[misc]  # noqa: E501
";
    let tables = "\
[tool.heki.lint.inline-suppressions]
message = \"fix the code\"

[[tool.heki.lint.inline-suppressions.allow]]
tools = [\"type-checkers\"]
codes = [\"import-untyped\"]

[[tool.heki.lint.inline-suppressions.allow]]
tools = [\"linters\"]
codes = [\"E501\"]

[[tool.heki.lint.inline-suppressions.allow]]
tools = [\"noqa\"]
codes = [\"f401\"]

[[tool.heki.lint.inline-suppressions.allow]]
tools = [\"heki\"]
codes = [\"async-blocking-call\"]
";
    let p = project("inline_codes", tables, &[("pkg/codes.py", source)]);
    let found = reports(&p);
    let shown: Vec<(u64, &str, &str)> = (found.iter())
        .map(|d| {
            (
                d["line"].as_u64().unwrap(),
                d["target"].as_str().unwrap(),
                d["help"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        shown,
        [
            (
                2,
                "# type: ignore",
                "fix the code (here only `import-untyped` is allowed: `# type: ignore[import-untyped]`)"
            ),
            (
                3,
                "# type: ignore[import-untyped, misc]",
                "fix the code (here only `import-untyped` is allowed: `# type: ignore[import-untyped]`)"
            ),
            (
                6,
                "# noqa: F401, W291",
                "fix the code (here only `E501`, `F401` are allowed: `# noqa: E501, F401`)"
            ),
            (
                8,
                "# heki: ignore",
                "fix the code (here only `async-blocking-call` is allowed: `# heki: ignore[async-blocking-call]`)"
            ),
            (
                10,
                "# type: ignore[misc]",
                "fix the code (here only `import-untyped` is allowed: `# type: ignore[import-untyped]`)"
            ),
        ]
    );
    // Without `message`, the help is what is allowed.
    let p = project(
        "inline_codes_help",
        &tables.replace("message = \"fix the code\"\n", ""),
        &[("pkg/codes.py", source)],
    );
    assert_eq!(
        reports(&p)[0]["help"],
        "here only `import-untyped` is allowed: `# type: ignore[import-untyped]`"
    );
}

/// A file-level comment's codes are the names of the flags and rules it turns off, a mypy flag
/// written with `_` or `-` (the help writes it with `-`, as mypy's error codes are). A comment
/// that names no code gets no hint of the codes allowed.
#[test]
fn file_level_comments_name_flags_and_rules_as_codes() {
    let source = "\
# mypy: allow-untyped-defs, ignore_missing_imports
# pyright: reportPrivateUsage=false, reportMissingImports=none


def f():
    return 1  # pragma: no cover
";
    let tables = "\
[tool.heki.lint.inline-suppressions]

[[tool.heki.lint.inline-suppressions.allow]]
tools = [\"mypy\"]
codes = [\"allow_untyped_defs\"]

[[tool.heki.lint.inline-suppressions.allow]]
tools = [\"pyright\"]
codes = [\"reportprivateusage\"]

[[tool.heki.lint.inline-suppressions.allow]]
scopes = [\"pkg.files.f\"]
tools = [\"all\"]
codes = [\"E501\"]
";
    let p = project("inline_file_codes", tables, &[("pkg/files.py", source)]);
    let found = reports(&p);
    let shown: Vec<(u64, &str, &str, &str)> = (found.iter())
        .map(|d| {
            (
                d["line"].as_u64().unwrap(),
                d["target"].as_str().unwrap(),
                d["qualname"].as_str().unwrap(),
                d["help"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        shown,
        [
            (
                1,
                "# mypy: ignore-missing-imports",
                "<module>",
                "here only `allow-untyped-defs` is allowed: `# mypy: allow-untyped-defs`"
            ),
            (
                2,
                "# pyright: reportMissingImports=none",
                "<module>",
                "here only `reportprivateusage` is allowed: `# pyright: reportprivateusage=false`"
            ),
            (
                6,
                "# pragma: no cover",
                "f",
                "test the code, or ask a maintainer to allow this comment in `lint.inline-suppressions`"
            ),
        ]
    );
    assert_eq!(
        found[0]["message"],
        "`# mypy: ignore-missing-imports` suppresses type checker errors in the whole file"
    );
}

/// A baseline records the comments the configuration denies, so only a new one fails the run,
/// and the entry of a removed one matches nothing.
#[test]
fn a_baseline_records_denied_comments_and_a_new_one_fails() {
    let lint = "report-unused-suppressions = true\n\n[tool.heki.lint.inline-suppressions]\ndeny = [\"linters\", \"type-checkers\"]\n";
    let p = project(
        "inline_baseline",
        lint,
        &[("pkg/a.py", "import os  # noqa: F401\n")],
    );
    let (code, _, stderr) = p.heki(&["check", "--baseline", "b.toml", "--update-baseline"]);
    assert_eq!(code, 0, "{stderr}");
    let recorded = p.read("b.toml");
    assert!(
        recorded.contains("{ rule_code = \"inline-suppression\", path = \"pkg/a.py\", qualname = \"<module>\", target = \"# noqa: F401\" }"),
        "{recorded}"
    );
    let (code, _, stderr) = p.heki(&["check", "--baseline", "b.toml"]);
    assert_eq!(code, 0, "{stderr}");

    p.write(
        "pkg/a.py",
        "import os  # noqa: F401\nimport re  # type: ignore\n",
    );
    let (code, stdout, stderr) =
        p.heki(&["check", "--baseline", "b.toml", "--output-format", "json"]);
    assert_eq!(code, 1, "{stderr}");
    let new: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    assert_eq!(
        found(&new),
        [(2, "# type: ignore".to_owned(), "<module>".to_owned())]
    );

    p.write("pkg/a.py", "import os\n");
    let (code, _, stderr) = p.heki(&["check", "--baseline", "b.toml"]);
    assert_eq!(code, 1, "{stderr}");
    assert!(
        stderr.contains("pkg/a.py::<module> inline-suppression `# noqa: F401` matched no report"),
        "{stderr}"
    );
}

/// SARIF carries the reports with their message, as the other output formats do.
#[test]
fn sarif_carries_the_reports() {
    let p = project(
        "inline_sarif",
        "[tool.heki.lint.inline-suppressions]\n",
        &[("pkg/a.py", "import os  # pragma: no cover\n")],
    );
    let (code, sarif, stderr) = p.heki(&["check", "--output-format", "sarif"]);
    assert_eq!(code, 1, "{stderr}");
    let sarif: Value = serde_json::from_str(&sarif).unwrap();
    let result = &sarif["runs"][0]["results"][0];
    assert_eq!(result["ruleId"], "inline-suppression");
    assert_eq!(
        result["message"]["text"]
            .as_str()
            .unwrap()
            .lines()
            .next()
            .unwrap(),
        "`# pragma: no cover` excludes code from coverage"
    );
}

/// A `github` annotation has the help after the message, a `message` of several lines too.
#[test]
fn a_github_annotation_says_how_to_go_on() {
    let source = [("pkg/a.py", "import os  # noqa: F401\n")];
    let table = "[tool.heki.lint.inline-suppressions]\n";
    let own = format!("{table}message = \"\"\"fix it,\nor ask @team\"\"\"\n");
    let default = "fix what the linter reports, or ask a maintainer to allow this comment in \
                   `lint.inline-suppressions`";
    for (lint, help) in [(table, default), (&own, "fix it,%0Aor ask @team")] {
        let p = project("inline_github", lint, &source);
        let message = reports(&p)[0]["message"].as_str().unwrap().to_owned();
        let (code, stdout, stderr) = p.heki(&["check", "--output-format", "github"]);
        assert_eq!(code, 1, "{stderr}");
        assert_eq!(
            stdout,
            format!(
                "::error file=pkg/a.py,line=1,col=12,title=heki inline-suppression::{message}%0Ahelp: {help}\n"
            )
        );
    }
}

/// Each configuration error is exit code 2 at the key, with what the key takes.
#[test]
fn configuration_errors_name_the_key_and_what_it_takes() {
    let names = "`heki`, `noqa`, `ruff`, `flake8`, `pylint`, `bandit`, `type-ignore`, `mypy`, `pyright`, `ty`, `pyrefly`, `coverage`, `linters`, `type-checkers`, `all`";
    let allow = "[[tool.heki.lint.inline-suppressions.allow]]\n";
    let cases = [
        (
            "deny = [\"linterz\"]\n".to_owned(),
            "pyproject.toml:7:9:",
            format!("unknown variant `linterz`, expected one of {names}"),
        ),
        (
            format!("{allow}tools = [\"lint\"]\n"),
            "pyproject.toml:8:10:",
            format!("unknown variant `lint`, expected one of {names}"),
        ),
        (
            "deny = 5\n".to_owned(),
            "pyproject.toml:7:8:",
            "invalid type: integer `5`, expected `\"all\"` or a list of tools and groups"
                .to_owned(),
        ),
        (
            "denny = \"all\"\n".to_owned(),
            "pyproject.toml:7:1:",
            "unknown key `denny` in [tool.heki.lint.inline-suppressions]".to_owned(),
        ),
        (
            format!("{allow}tools = [\"ruff\"]\ncode = [\"E501\"]\n"),
            "pyproject.toml:9:1:",
            "unknown key `code` in [[tool.heki.lint.inline-suppressions.allow]]".to_owned(),
        ),
        (
            format!("{allow}scopes = [\"pkg\"]\n"),
            "pyproject.toml:7:1:",
            "missing field `tools`".to_owned(),
        ),
        (
            format!("{allow}tools = [\"ruff\"]\nscopes = []\n"),
            "pyproject.toml:9:1:",
            "`scopes = []` allows the comments nowhere".to_owned(),
        ),
        (
            format!("{allow}tools = [\"ruff\"]\ncodes = []\n"),
            "pyproject.toml:9:1:",
            "`codes = []` allows no comment".to_owned(),
        ),
        (
            format!("{allow}tools = [\"coverage\", \"flake8\"]\ncodes = [\"E501\"]\n"),
            "pyproject.toml:9:1:",
            "`coverage` and `flake8` comments name no code".to_owned(),
        ),
        (
            format!("deny = [\"heki\"]\n\n{allow}tools = [\"linters\"]\n"),
            "pyproject.toml:10:1:",
            "`deny` denies none of `linters`, so the table allows nothing".to_owned(),
        ),
        (
            format!("{allow}tools = []\n"),
            "pyproject.toml:8:1:",
            "the table names no tool, so the table allows nothing".to_owned(),
        ),
        (
            format!("{allow}tools = [\"ruff\"]\nscopes = [\"pkg.[x\"]\n"),
            "pyproject.toml:9:11:",
            "invalid glob `pkg.[x` in `scopes` of `lint.inline-suppressions.allow`".to_owned(),
        ),
        (
            format!("{allow}tools = [\"ruff\"]\nscopes = [\"pkg:a:b\"]\n"),
            "pyproject.toml:9:11:",
            "invalid pattern `pkg:a:b`".to_owned(),
        ),
    ];
    for (table, at, message) in cases {
        let p = Project::new("inline_config_errors");
        p.write(
            "pyproject.toml",
            &format!(
                "[project]\nname = \"t\"\n\n[tool.heki.lint]\n\n[tool.heki.lint.inline-suppressions]\n{table}"
            ),
        );
        p.write("a.py", "x = 1\n");
        let (code, _, stderr) = p.heki(&["check"]);
        assert_eq!(code, 2, "{table}: {stderr}");
        assert!(stderr.contains(at), "{table}: {stderr}");
        assert!(stderr.contains(&message), "{table}: {stderr}");
        assert!(
            stderr.contains("https://heki.koxudaxi.dev/configuration/#denying-inline-suppressions"),
            "{table}: {stderr}"
        );
    }
}

#[test]
fn heki_inline_suppression_help_never_suggests_update_baseline() {
    let source = "import time\n\n\nasync def handler():\n    time.sleep(1)  # heki: ignore[EFF101]\n    time.sleep(2)  # noqa\n";
    for lint in [
        "inline-suppressions = \"report\"\n",
        "[tool.heki.lint.inline-suppressions]\ndeny = \"all\"\n",
        "[tool.heki.lint.inline-suppressions]\ndeny = [\"heki\"]\n",
    ] {
        let p = project(
            "inline_no_update_baseline_help",
            lint,
            &[("pkg/a.py", source)],
        );
        let found = reports(&p);
        assert!(!found.is_empty(), "{lint}");
        for d in &found {
            let help = d["help"].as_str().unwrap();
            assert!(
                !help.contains("--update-baseline"),
                "{lint}: help suggested `--update-baseline`: {help}"
            );
        }
    }
}
