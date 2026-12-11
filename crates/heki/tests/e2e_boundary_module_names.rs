//! Effect-boundary read entries naming names of a project module's namespace end to end
//! through the real binary: a dotted name (`pkg.tables.REGISTRY`) or `module:name`, and
//! `module:*`, read by a lambda passed to a function of the module binding the name (a
//! `passed-to` scope), by a function of that module, through an import,
//! or through the module object, judged by `forbid-reads` and `allow-reads`. Also the reads
//! that are none (a local of the same name, a name only called, the same name of another
//! module), `read-owners` leaving the module's own reads alone, and an entry naming nothing.

mod common;

use common::Project;
use serde_json::Value;

const TABLES: &str = "\
REGISTRY: dict[str, int] = {}
LIMIT = 3


def run_pass(name):
    REGISTRY[name] = 1


def gate(name, check):
    return check


GATES = (
    gate(\"registry\", lambda self, _: bool(REGISTRY)),
    gate(\"limit\", lambda self, _: LIMIT > 1),
)


def fill(name):
    run_pass(name)
    return len(REGISTRY)


def shadowed():
    REGISTRY = {}
    return REGISTRY
";

const RUN: &str = "\
from pkg import other, tables
from pkg.tables import REGISTRY


def gate(name):
    if name in REGISTRY:
        return tables.LIMIT
    return helper() + len(other.REGISTRY)


def helper():
    return len(tables.REGISTRY)


def outside():
    return tables.REGISTRY
";

fn project(name: &str, boundary: &str, extra: &str) -> Project {
    let config = format!(
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"EFF201\", \"MUT203\"]\n\n[[tool.heki.effect-boundaries]]\nname = \"gate\"\n{boundary}\n{extra}"
    );
    let p = Project::new(name);
    p.write("pyproject.toml", &config)
        .write("pkg/__init__.py", "")
        .write("pkg/tables.py", TABLES)
        .write("pkg/other.py", "REGISTRY = {}\n")
        .write("pkg/run.py", RUN);
    p
}

/// `(rule, file, line, target, sites)` of a report.
type Report = (String, String, u64, String, u64);

/// Every report, and the warnings.
fn reports(p: &Project) -> (Vec<Report>, Vec<String>) {
    let (code, stdout, stderr) = p.check(&["--output-format", "json"]);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let found = (diags.iter())
        .map(|d| {
            let file = d["path"].as_str().unwrap().replace('\\', "/");
            let file = file
                .rsplit_once("pkg/")
                .map_or(file.clone(), |(_, f)| f.to_owned());
            (
                d["rule_code"].as_str().unwrap().to_owned(),
                file,
                d["line"].as_u64().unwrap(),
                d["target"].as_str().unwrap_or_default().to_owned(),
                d["sites"].as_u64().unwrap_or(1),
            )
        })
        .collect();
    let warnings = (stderr.lines())
        .filter_map(|l| l.strip_prefix("warning: "))
        .map(str::to_owned)
        .collect();
    (found, warnings)
}

fn eff(file: &str, line: u64, target: &str, sites: u64) -> Report {
    let target = format!("gate:{target}");
    ("EFF201".to_owned(), file.to_owned(), line, target, sites)
}

/// A lambda the module binding `REGISTRY` passes to its `gate` reads it: the dotted entry names
/// the module's name, and `allow-reads` lets the other lambda read `LIMIT`.
#[test]
fn a_lambda_reading_its_modules_variable_is_reported_unless_allowed() {
    let p = project(
        "boundary_module_names_lambda",
        "scopes = [{ passed-to = \"pkg.tables.gate\", parameter = \"check\" }]\nforbid-reads = [\"pkg.tables.REGISTRY\", \"pkg.tables.LIMIT\"]\nallow-reads = [\"pkg.tables.LIMIT\"]",
        "",
    );
    let (found, warnings) = reports(&p);
    assert_eq!(
        found,
        [eff("tables.py", 14, "reads:pkg.tables.REGISTRY", 1)]
    );
    assert!(warnings.is_empty(), "{warnings:?}");

    // The read entries of docs/contracts/effects.md's example.
    let documented = project(
        "boundary_module_names_lambda_documented",
        "scopes = [{ passed-to = \"pkg.tables.gate\", parameter = \"check\" }]\nforbid-reads = [\"pkg.tables.*\"]\nallow-reads = [\"pkg.tables.LIMIT\"]",
        "",
    );
    let (found, warnings) = reports(&documented);
    assert_eq!(
        found,
        [eff("tables.py", 14, "reads:pkg.tables.REGISTRY", 1)]
    );
    assert!(warnings.is_empty(), "{warnings:?}");

    let allowed = project(
        "boundary_module_names_lambda_allowed",
        "scopes = [{ passed-to = \"pkg.tables.gate\", parameter = \"check\" }]\nforbid-reads = [\"pkg.tables.*\"]\nallow-reads = [\"pkg.tables.REGISTRY\", \"pkg.tables.LIMIT\"]",
        "",
    );
    assert_eq!(reports(&allowed), (Vec::new(), Vec::new()));
}

/// A function scope reads `REGISTRY` through an import and, in the helper it calls, through the
/// module object: `pkg.tables.*` reports them under the name read, `LIMIT` is allowed, and
/// `other.REGISTRY` is another module's. A function of the module itself reads `REGISTRY` in
/// `fill` and in `run_pass`, which it calls (loading the name to store an item reads it; a
/// name only called is no read), and none in `shadowed`, whose `REGISTRY` is a local.
#[test]
fn a_module_wildcard_judges_function_scopes_through_imports_and_the_module() {
    let p = project(
        "boundary_module_names_functions",
        "scopes = [\"pkg.run.gate\", \"pkg.tables.fill\", \"pkg.tables.shadowed\"]\nforbid-reads = [\"pkg.tables.*\"]\nallow-reads = [\"pkg.tables.LIMIT\"]",
        "",
    );
    let (found, warnings) = reports(&p);
    assert_eq!(
        found,
        [
            eff("run.py", 6, "reads:pkg.tables.REGISTRY", 2),
            eff("tables.py", 21, "reads:pkg.tables.REGISTRY", 2),
        ]
    );
    assert!(warnings.is_empty(), "{warnings:?}");
}

/// `forbid-reads` takes a dotted module name too. `read-owners` keeps judging only reads from
/// other modules, also where a boundary keeps the module's own reads.
#[test]
fn read_targets_name_module_names_and_read_owners_skip_the_modules_own_reads() {
    let p = project(
        "boundary_module_names_targets",
        "scopes = [{ passed-to = \"pkg.tables.gate\", parameter = \"check\" }]\nforbid-reads = [\"pkg.tables.REGISTRY\"]",
        "[[tool.heki.read-owners]]\nname = \"registry\"\ntargets = [\"pkg.tables.REGISTRY\"]\nforbidden-readers = [\"pkg.*\"]\n",
    );
    let (found, warnings) = reports(&p);
    let rules: Vec<(&str, &str, u64)> = (found.iter())
        .map(|(rule, file, line, _, _)| (rule.as_str(), file.as_str(), *line))
        .collect();
    assert_eq!(
        rules,
        [
            ("MUT203", "run.py", 2),
            ("MUT203", "run.py", 6),
            ("MUT203", "run.py", 12),
            ("MUT203", "run.py", 16),
            ("EFF201", "tables.py", 14),
        ],
        "{found:?}"
    );
    assert!(found[4].3.ends_with("pkg.tables.REGISTRY"), "{found:?}");
    assert!(warnings.is_empty(), "{warnings:?}");
}

/// A dotted entry whose part before the last name is a project module names a name of that
/// module (Python's reading), which the module does not bind: the warning says so. One whose part
/// before the last name is no module names a class's attribute, which no class has: the warning
/// is the one of any `Class.attr` entry. Nothing is judged by either.
#[test]
fn a_dotted_entry_naming_no_module_name_is_warned() {
    let p = project(
        "boundary_module_names_unmatched",
        "scopes = [{ passed-to = \"pkg.tables.gate\", parameter = \"check\" }]\nforbid-reads = [\"pkg.tables.MISSING\", \"pkg.gone.REGISTRY\", \"pkg.zz.*:REGISTRY\"]",
        "",
    );
    let (found, warnings) = reports(&p);
    assert_eq!(found, []);
    assert_eq!(
        warnings,
        [
            "`forbid-reads` entry `pkg.tables.MISSING` of effect-boundaries `gate` (from pyproject.toml:10; contract at pyproject.toml:7) names no name of `pkg.tables` in the analyzed files",
            "`forbid-reads` entry `pkg.gone.REGISTRY` of effect-boundaries `gate` (from pyproject.toml:10; contract at pyproject.toml:7) names no class in the analyzed files",
            "`forbid-reads` entry `pkg.zz.*:REGISTRY` of effect-boundaries `gate` (from pyproject.toml:10; contract at pyproject.toml:7) names no project module in the analyzed files",
        ]
    );
}

/// A module importing a name and then assigning its own value reads its own global: the boundary
/// reports the read in a function of the module.
#[test]
fn a_rebound_import_is_the_modules_own_variable() {
    let p = project(
        "boundary_module_names_rebound",
        "scopes = [\"pkg.rebound.scoped\"]\nforbid-reads = [\"pkg.rebound.REGISTRY\"]",
        "",
    );
    p.write("pkg/defaults.py", "REGISTRY = {1: 1}\n").write(
        "pkg/rebound.py",
        "from pkg.defaults import REGISTRY\n\nREGISTRY = {}\n\n\ndef scoped():\n    return len(REGISTRY)\n",
    );
    let (found, warnings) = reports(&p);
    assert_eq!(
        found,
        [eff("rebound.py", 7, "reads:pkg.rebound.REGISTRY", 1)]
    );
    assert!(warnings.is_empty(), "{warnings:?}");
}

/// A glob in the module part of an entry reports each module's name on its own.
#[test]
fn a_module_part_glob_reports_each_modules_name_separately() {
    let p = project(
        "boundary_module_names_module_glob",
        "scopes = [\"pkg.run.gate\"]\nforbid-reads = [\"pkg.*:REGISTRY\"]",
        "",
    );
    let (found, warnings) = reports(&p);
    let targets: Vec<&str> = found.iter().map(|r| r.3.as_str()).collect();
    assert_eq!(
        targets,
        [
            "gate:reads:pkg.tables.REGISTRY",
            "gate:reads:pkg.other.REGISTRY"
        ],
        "{found:?}"
    );
    assert!(warnings.is_empty(), "{warnings:?}");
}

/// With `unused-allowances` on, the `allow-reads` entries a read used are marked, and one no
/// read used is reported.
#[test]
fn allow_reads_naming_module_names_are_marked_when_used() {
    let used = project(
        "boundary_module_names_marks_used",
        "scopes = [{ passed-to = \"pkg.tables.gate\", parameter = \"check\" }]\nforbid-reads = [\"pkg.tables.*\"]\nallow-reads = [\"pkg.tables.REGISTRY\", \"pkg.tables.LIMIT\"]\nunused-allowances = \"error\"",
        "",
    );
    assert_eq!(reports(&used), (Vec::new(), Vec::new()));

    let unused = project(
        "boundary_module_names_marks_unused",
        "scopes = [{ passed-to = \"pkg.tables.gate\", parameter = \"check\" }]\nforbid-reads = [\"pkg.tables.*\"]\nallow-reads = [\"pkg.tables.REGISTRY\", \"pkg.tables.LIMIT\", \"pkg.other.REGISTRY\"]\nunused-allowances = \"warning\"",
        "",
    );
    let (found, warnings) = reports(&unused);
    assert!(found.is_empty(), "{found:?}");
    assert!(
        warnings.iter().any(|w| w.contains("pkg.other")),
        "{warnings:?}"
    );
}
