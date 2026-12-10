//! `exempt-decorators` on the contracts that are no owner contracts (`effect-boundaries`,
//! `import-boundaries`, `invalidation`), end to end through the real binary, and what every
//! kind's decorators hid: `--report-suppressed` lists those reports (`directive.kind =
//! "decorator"`), `lint.report-unused-suppressions` reports a decorator that hid none, and
//! `heki inspect` shows the role of a decorated function.

mod common;

use common::Project;
use serde_json::Value;

/// A project with `contract` and `lint` (lines of `[tool.heki.lint]`), and `tests/test_x.py`
/// holding `source`.
fn project(name: &str, contract: &str, lint: &str, source: &str) -> Project {
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        &format!("[project]\nname = \"t\"\n\n[tool.heki.lint]\n{lint}\n\n{contract}"),
    )
    .write("tests/__init__.py", "")
    .write("tests/test_x.py", source);
    p
}

/// Each report of `heki check` as (line, rule code, function), and its standard error.
fn check(p: &Project, args: &[&str]) -> (i32, Vec<(u64, String, String)>, String) {
    let mut all = vec!["check", "--output-format", "json"];
    all.extend(args);
    let (code, stdout, stderr) = p.heki(&all);
    let reports: Vec<Value> =
        serde_json::from_str(&stdout).unwrap_or_else(|e| panic!("{e}: {stdout}"));
    let found = (reports.iter())
        .map(|d| {
            (
                d["line"].as_u64().unwrap(),
                d["rule_code"].as_str().unwrap().to_owned(),
                d["qualname"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    (code, found, stderr)
}

fn report(line: u64, code: &str, func: &str) -> (u64, String, String) {
    (line, code.to_owned(), func.to_owned())
}

const BOUNDARY: &str = "\
[[tool.heki.effect-boundaries]]
name = \"no-post\"
scopes = [\"tests.*\"]
forbid = [\"calls\"]
call-targets = [\"tests.ops.post\"]
exempt-decorators = [{ name = \"pytest.mark.allow_post\" }]
";

const OPS: &str = "def post():\n    pass\n";

const BOUNDARY_SOURCE: &str = "\
import pytest

from tests.ops import post


@pytest.mark.allow_post(\"posting is the subject\")
def test_posts():
    post()

    def again():
        post()

    again()


@pytest.mark.allow_post(\"posts for the tests\")
def poster():
    post()


@pytest.mark.allow_post
def bare_poster():
    post()


def test_through_poster():
    poster()


def test_through_bare():
    bare_poster()


def test_plain():
    post()
";

#[test]
fn an_effect_boundary_skips_a_decorated_scope_and_takes_a_decorated_callee_as_allowed() {
    let p = project("exempt_boundary", BOUNDARY, "", BOUNDARY_SOURCE);
    p.write("tests/ops.py", OPS);
    let (code, found, stderr) = check(&p, &[]);
    assert_eq!(code, 1, "{stderr}");
    assert_eq!(
        found,
        vec![
            report(21, "exemption-without-reason", "bare_poster"),
            report(23, "EFF201", "bare_poster"),
            report(35, "EFF201", "test_plain"),
        ],
        "{stderr}"
    );
}

const IMPORTS: &str = "\
[[tool.heki.import-boundaries]]
name = \"no-json\"
importers = [\"tests.*\"]
forbidden-imports = [\"json\", \"csv\"]
exempt-decorators = [{ name = \"pytest.mark.allow_json\" }, { name = \"pytest.mark.allow_csv\" }]
unused-allowances = \"error\"
";

const IMPORTS_SOURCE: &str = "\
import pytest


@pytest.mark.allow_json(\"reads a fixture file\")
def test_reads():
    import json

    def inner():
        import json

        return json

    return json, inner


def test_plain():
    import json

    return json
";

#[test]
fn an_import_boundary_accepts_the_imports_of_a_decorated_function() {
    let p = project("exempt_imports", IMPORTS, "", IMPORTS_SOURCE);
    let (code, found, stderr) = check(&p, &[]);
    assert_eq!(code, 1, "{stderr}");
    assert_eq!(found, vec![report(17, "IMP201", "test_plain")], "{stderr}");
    let unused: Vec<&str> = (stderr.lines())
        .filter(|l| l.contains("allowed no access"))
        .collect();
    assert_eq!(unused.len(), 1, "{stderr}");
    assert!(
        unused[0].starts_with(
            "error: `exempt-decorators` entry `pytest.mark.allow_csv` of import-boundaries `no-json`"
        ),
        "{stderr}"
    );
}

const MODULE_READS: &str = "\
[[tool.heki.import-boundaries]]
name = \"no-db\"
importers = [\"tests.*\"]
forbidden-imports = [\"pkg.db\"]
module-reads = \"report\"
exempt-decorators = [{ name = \"pytest.mark.allow_db\" }]
unused-allowances = \"error\"
";

const MODULE_READS_SOURCE: &str = "\
import pytest

import pkg


@pytest.mark.allow_db(\"checks the store\")
def test_reads():
    return pkg.db


def test_plain():
    return pkg.db
";

#[test]
fn an_import_boundary_accepts_the_module_reads_of_a_decorated_function() {
    let p = project("exempt_module_reads", MODULE_READS, "", MODULE_READS_SOURCE);
    p.write("pkg/__init__.py", "from . import db\n")
        .write("pkg/db.py", "");
    let (code, found, stderr) = check(&p, &["--fail-on", "warning"]);
    assert_eq!(code, 1, "{stderr}");
    assert_eq!(found, vec![report(12, "IMP201", "test_plain")], "{stderr}");
    assert!(!stderr.contains("allowed no access"), "{stderr}");
}

const INVALIDATION: &str = "\
[[tool.heki.invalidation]]
name = \"sizes\"
targets = [\"Model.size\"]
invalidators = [\"Model.changed\"]
exempt-decorators = [{ name = \"pytest.mark.allow_write\" }, { name = \"pytest.mark.unused\" }]
unused-allowances = \"warning\"
";

const INVALIDATION_SOURCE: &str = "\
import pytest


class Model:
    def __init__(self):
        self.size = 0

    def changed(self):
        pass


@pytest.mark.allow_write(\"the test writes on purpose\")
def test_bulk(m: Model):
    m.size = 1


def test_plain(m: Model):
    m.size = 2
";

#[test]
fn an_invalidation_contract_takes_a_decorated_function_as_an_exempt_writer() {
    let p = project("exempt_invalidation", INVALIDATION, "", INVALIDATION_SOURCE);
    let (_, found, stderr) = check(&p, &[]);
    assert_eq!(found, vec![report(18, "MUT208", "test_plain")], "{stderr}");
    let unused: Vec<&str> = (stderr.lines())
        .filter(|l| l.contains("allowed no access"))
        .collect();
    assert_eq!(unused.len(), 1, "{stderr}");
    assert!(
        unused[0].starts_with(
            "warning: `exempt-decorators` entry `pytest.mark.unused` of invalidation `sizes`"
        ),
        "{stderr}"
    );
}

const CALLS: &str = "\
[[tool.heki.call-owners]]
name = \"no-pytest-fail\"
targets = [\"pytest.fail\"]
forbidden-callers = [\"tests.*\"]
exempt-decorators = [{ name = \"pytest.mark.allow_fail\" }]
";

const CALLS_SOURCE: &str = "\
import pytest


def helper():
    pytest.fail(\"x\")


@pytest.mark.allow_fail(\"checks the failure report\")
def test_fails():
    helper()


@pytest.mark.allow_fail(\"nothing fails here\")
def test_quiet():
    pass
";

#[test]
fn report_suppressed_lists_what_a_decorator_hid() {
    let contracts = format!("{CALLS}\n{BOUNDARY}");
    let p = project("exempt_report_suppressed", &contracts, "", CALLS_SOURCE);
    p.write("tests/ops.py", OPS);
    let (code, _, stderr) = check(&p, &["--report-suppressed", "hidden.json"]);
    assert_eq!(code, 0, "{stderr}");
    let text = p.read("hidden.json");
    let document: Value = serde_json::from_str(&text).unwrap();
    let entries: Vec<(String, String, u64, String, u64)> = (document["suppressed"].as_array())
        .unwrap()
        .iter()
        .map(|e| {
            let d = &e["directive"];
            (
                e["code"].as_str().unwrap().to_owned(),
                e["function"].as_str().unwrap().to_owned(),
                e["line"].as_u64().unwrap(),
                d["kind"].as_str().unwrap().to_owned(),
                d["line"].as_u64().unwrap(),
            )
        })
        .collect();
    let hidden = |code: &str, function: &str, line, kind: &str, at| {
        (
            code.to_owned(),
            function.to_owned(),
            line,
            kind.to_owned(),
            at,
        )
    };
    assert_eq!(
        entries,
        vec![hidden("MUT204", "helper", 5, "decorator", 8)],
        "{text}"
    );
    // The unused decorator is judged only with `report-unused-suppressions`.
    assert!(!stderr.contains("exempted no report"), "{stderr}");
}

#[test]
fn report_unused_suppressions_reports_a_decorator_that_hid_nothing() {
    let lint = "report-unused-suppressions = true";
    let p = project("exempt_unused_decorator", CALLS, lint, CALLS_SOURCE);
    p.write("pkg/__init__.py", "")
        .write("pkg/other.py", "def run():\n    pass\n");
    let (code, found, stderr) = check(&p, &[]);
    assert_eq!(code, 1, "{stderr}");
    assert!(found.is_empty(), "{found:?}");
    let unused: Vec<&str> = (stderr.lines())
        .filter(|l| l.contains("exempted no report"))
        .collect();
    assert_eq!(
        unused,
        vec![
            "error: `pytest.mark.allow_fail` at tests/test_x.py:13:2 exempted no report of a contract that lists it (`lint.report-unused-suppressions`)"
        ],
        "{stderr}"
    );
    // A run over part of the project cannot tell: the report may be in a file it leaves out.
    let (_, _, stderr) = check(&p, &["tests"]);
    assert!(!stderr.contains("exempted no report"), "{stderr}");
}

#[test]
fn inspect_shows_the_role_of_a_decorated_function() {
    let contracts = format!("{CALLS}\n{BOUNDARY}\n{IMPORTS}\n{INVALIDATION}");
    let source = "\
import pytest


@pytest.mark.allow_fail(\"a\")
@pytest.mark.allow_post(\"b\")
@pytest.mark.allow_json(\"c\")
@pytest.mark.allow_write(\"d\")
def test_all():
    pass
";
    let p = project("exempt_inspect", &contracts, "", source);
    p.write("tests/ops.py", OPS);
    let (code, stdout, stderr) = p.heki(&[
        "inspect",
        "tests.test_x.test_all",
        "--output-format",
        "json",
    ]);
    assert_eq!(code, 0, "{stderr}");
    let report: Value = serde_json::from_str(&stdout).unwrap();
    let decorated: Vec<&str> = (report["contracts"].as_array().unwrap().iter())
        .filter(|c| (c["roles"].as_array().unwrap().iter()).any(|r| r == "exempt-by-decorator"))
        .map(|c| c["kind"].as_str().unwrap())
        .collect();
    assert_eq!(
        decorated,
        vec![
            "call-owners",
            "effect-boundaries",
            "invalidation",
            "import-boundaries"
        ],
        "{stdout}"
    );
}

const CALL_AND_IMPORT: &str = "\
[[tool.heki.call-owners]]
name = \"no-pytest-fail\"
targets = [\"pytest.fail\"]
forbidden-callers = [\"tests.*\"]
exempt-decorators = [{ name = \"pytest.mark.allow_fail\" }]

[[tool.heki.import-boundaries]]
name = \"no-json\"
importers = [\"tests.*\"]
forbidden-imports = [\"json\"]
exempt-decorators = [{ name = \"pytest.mark.allow_json\" }]
";

/// A decorator is credited with the reports of the contracts that list it, not those of another
/// kind: `allow_fail` is listed by a call contract only, so the import report hidden in the same
/// function is `allow_json`'s, and `allow_fail` hid nothing.
#[test]
fn a_decorator_is_credited_only_with_the_reports_of_contracts_that_list_it() {
    let lint = "report-unused-suppressions = true";
    let source = "\
import pytest


@pytest.mark.allow_fail(\"checks the failure report\")
@pytest.mark.allow_json(\"reads a fixture file\")
def test_reads():
    import json

    return json
";
    let p = project("exempt_decorator_kinds", CALL_AND_IMPORT, lint, source);
    let (code, found, stderr) = check(&p, &["--report-suppressed", "hidden.json"]);
    assert_eq!(code, 1, "{stderr}");
    assert!(found.is_empty(), "{found:?}");
    let document: Value = serde_json::from_str(&p.read("hidden.json")).unwrap();
    let entries: Vec<(&str, u64)> = (document["suppressed"].as_array())
        .unwrap()
        .iter()
        .map(|e| {
            let d = &e["directive"];
            (e["code"].as_str().unwrap(), d["line"].as_u64().unwrap())
        })
        .collect();
    assert_eq!(entries, vec![("IMP201", 5)]);
    let unused: Vec<&str> = (stderr.lines())
        .filter(|l| l.contains("exempted no report"))
        .collect();
    assert_eq!(
        unused,
        vec![
            "error: `pytest.mark.allow_fail` at tests/test_x.py:4:2 exempted no report of a contract that lists it (`lint.report-unused-suppressions`)"
        ],
        "{stderr}"
    );
}

/// An import chain follows imports, not calls: a decorated function of an imported module that
/// nothing calls hid the report at its importer, so its decorator is used.
#[test]
fn a_decorator_in_an_imported_module_is_used_by_the_chain_it_cuts() {
    let contract = "\
[[tool.heki.import-boundaries]]
name = \"no-json\"
importers = [\"tests.test_x\"]
forbidden-imports = [\"json\"]
reach = \"all\"
exempt-decorators = [{ name = \"pytest.mark.allow_json\" }]
";
    let lint = "report-unused-suppressions = true";
    let p = project(
        "exempt_decorator_chain",
        contract,
        lint,
        "import tests.lib\n",
    );
    p.write(
        "tests/lib.py",
        "import pytest\n\n\n@pytest.mark.allow_json(\"reads a fixture file\")\ndef read():\n    import json\n\n    return json\n",
    );
    let (code, found, stderr) = check(&p, &["--report-suppressed", "hidden.json"]);
    assert_eq!((code, &found[..]), (0, &[][..]), "{stderr}");
    let document: Value = serde_json::from_str(&p.read("hidden.json")).unwrap();
    let hidden: Vec<(&str, u64)> = (document["suppressed"].as_array())
        .unwrap()
        .iter()
        .map(|e| {
            let d = &e["directive"];
            (d["kind"].as_str().unwrap(), d["line"].as_u64().unwrap())
        })
        .collect();
    assert_eq!(hidden, vec![("decorator", 4)], "{stderr}");
    assert!(!stderr.contains("exempted no report"), "{stderr}");
}

/// A report in a function nested in a decorated one is put down to its decorator, beside a
/// report no decorator hides; an entry no function carries (the import contract's) hides
/// nothing.
#[test]
fn a_report_in_a_nested_function_is_put_down_to_the_decorator_of_the_function_around_it() {
    let source = "\
import pytest


@pytest.mark.allow_fail(\"checks the failure report\")
def test_nested():
    def inner():
        pytest.fail(\"x\")

    inner()


def test_plain():
    pytest.fail(\"x\")
";
    let p = project("exempt_decorator_nested", CALL_AND_IMPORT, "", source);
    let (code, found, stderr) = check(&p, &["--report-suppressed", "hidden.json"]);
    // The call contract fails by default.
    assert_eq!(code, 1, "{stderr}");
    assert_eq!(found, vec![report(13, "MUT204", "test_plain")], "{stderr}");
    let document: Value = serde_json::from_str(&p.read("hidden.json")).unwrap();
    let hidden: Vec<(&str, &str, u64)> = (document["suppressed"].as_array())
        .unwrap()
        .iter()
        .map(|e| {
            let d = &e["directive"];
            (
                e["function"].as_str().unwrap(),
                d["kind"].as_str().unwrap(),
                d["line"].as_u64().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        hidden,
        vec![("test_nested.<locals>.inner", "decorator", 4)],
        "{stderr}"
    );
}
