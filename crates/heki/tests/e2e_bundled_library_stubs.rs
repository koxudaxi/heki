//! The declared results of calls into the libraries whose typeshed stubs heki bundles
//! (`kb/ecosystem/typeshed_thirdparty.tsv`): a call on the result of a library call, or on a
//! value annotated with a library class, resolves, end to end through the binary. An effect
//! boundary reporting unresolved calls marks each call heki still cannot resolve. A project
//! module of the library's name, and a catalog row for the library's function, answer first.

mod common;

use common::Project;
use serde_json::Value;

const CONFIG: &str = r#"[project]
name = "pkg"
version = "0"

[[tool.heki.effect-boundaries]]
name = "no-required"
scopes = ["pkg.m.*"]
forbid = ["writes-targets"]
write-targets = ["Field.required"]
unresolved = "report"
"#;

/// A function's result (`dateutil.parser.isoparse`, re-exported from a submodule), a module
/// function of a library re-exporting a builtin's type (`six.ensure_str`), a method's result
/// and a property its base class declares (`Workbook.copy_worksheet(...).title`), and an
/// attribute of a value annotated with a library class (`ValidationError.message`).
const SHAPES: &str = r#"import six
from dateutil import parser
from jsonschema import ValidationError
from openpyxl import load_workbook
from openpyxl.worksheet.worksheet import Worksheet


def stamp(text: str) -> str:
    return parser.isoparse(text).isoformat()


def text(value: bytes) -> str:
    return six.ensure_str(value).upper()


def sheet_title(path: str, sheet: Worksheet) -> str:
    book = load_workbook(path)
    return book.copy_worksheet(sheet).title.upper()


def describe(error: ValidationError) -> str:
    return error.message.upper()
"#;

/// A project package named `dateutil` is the module the import binds: its untyped function
/// says nothing of its result, whatever the bundled stubs declare for the library's.
const SHADOWED: &str = r#"from dateutil import parser


def stamp(text: str) -> str:
    return parser.isoparse(text).isoformat()  # unresolved
"#;

const SHADOWING_PARSER: &str = r#"LOADERS = {}


def isoparse(text):
    return LOADERS[text]()
"#;

/// A catalog row typing the library function's result answers before its stubs: the call on
/// the result runs the catalog class's method, with its effect, where the stubs' `datetime`
/// has no such method.
const CATALOG_CONFIG: &str = r#"
[[tool.heki.ecosystem]]
symbol = "dateutil.parser.isoparse"
return-type = "sqlite3.Connection"
"#;

const CATALOGED: &str = r#"from dateutil import parser


async def rows(text: str) -> None:
    parser.isoparse(text).execute("select 1")
"#;

/// The diagnostics of a project of `files` under `config`.
fn diagnostics(config: &str, files: &[(&str, &str)], name: &str) -> Vec<Value> {
    let p = Project::new(name);
    p.write("pyproject.toml", config);
    p.write("pkg/__init__.py", "");
    for (path, text) in files {
        p.write(path, text);
    }
    let (code, stdout, stderr) = p.check(&["--output-format", "json"]);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    serde_json::from_str(&stdout).unwrap()
}

/// The lines of `pkg/m.py` with a call the boundary reports heki cannot resolve.
fn unresolved_lines(config: &str, files: &[(&str, &str)], name: &str) -> Vec<u64> {
    let diags = diagnostics(config, files, name);
    let mut lines: Vec<u64> = diags
        .iter()
        .filter(|d| d["rule_code"] == "EFF201")
        .map(|d| {
            let message = d["message"].as_str().unwrap();
            assert!(message.contains("a call heki cannot resolve"), "{message}");
            d["line"].as_u64().unwrap()
        })
        .collect();
    lines.sort_unstable();
    lines
}

fn marked(source: &str) -> Vec<u64> {
    (source.lines().enumerate())
        .filter(|(_, line)| line.trim_end().ends_with("# unresolved"))
        .map(|(i, _)| i as u64 + 1)
        .collect()
}

#[test]
fn calls_on_bundled_library_types_resolve() {
    assert_eq!(
        unresolved_lines(CONFIG, &[("pkg/m.py", SHAPES)], "bundled_stubs"),
        Vec::<u64>::new()
    );
}

#[test]
fn a_project_module_of_the_library_name_answers_first() {
    let files = [
        ("pkg/m.py", SHADOWED),
        ("dateutil/__init__.py", ""),
        ("dateutil/parser.py", SHADOWING_PARSER),
    ];
    assert_eq!(
        unresolved_lines(CONFIG, &files, "bundled_stubs_shadowed"),
        marked(SHADOWED)
    );
}

#[test]
fn a_catalog_row_answers_before_the_bundled_stubs() {
    let files = [("pkg/m.py", CATALOGED)];
    let blocking = |config: &str, name| {
        (diagnostics(config, &files, name).iter())
            .filter(|d| d["rule_code"] == "EFF101")
            .map(|d| d["message"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        blocking(CONFIG, "bundled_stubs_uncataloged"),
        Vec::<String>::new()
    );
    let cataloged = blocking(
        &format!("{CONFIG}{CATALOG_CONFIG}"),
        "bundled_stubs_cataloged",
    );
    assert_eq!(cataloged.len(), 1, "{cataloged:?}");
    assert!(
        cataloged[0].contains("`sqlite3.Connection.execute`"),
        "{cataloged:?}"
    );
}
