//! `module-reads = "report"` on `import-boundaries` contracts end to end: a module an importer
//! reaches by value without importing it (a submodule read through its package, a constant
//! `getattr`, a constant key of `sys.modules`, a module object handed on, a name of another module
//! holding it) counts as an import of that module under `IMP201`, with the module as the target, so
//! an import and a read of one module in one function share one baseline entry.

mod common;

use common::Project;
use serde_json::Value;

/// `heki check --output-format json`: the `IMP` reports, each as `path:line CODE qualname
/// target`.
fn reports(p: &Project) -> Vec<String> {
    let (code, out, err) = p.check(&["--output-format", "json"]);
    assert!(code == 0 || code == 1, "{code}: {out}\n{err}");
    let all: Vec<Value> = serde_json::from_str(&out).unwrap_or_else(|e| panic!("{e}: {out}"));
    (all.iter())
        .filter(|d| {
            d["rule_code"]
                .as_str()
                .is_some_and(|c| c.starts_with("IMP"))
        })
        .map(|d| {
            format!(
                "{}:{} {} {} {}",
                d["path"].as_str().unwrap(),
                d["line"],
                d["rule_code"].as_str().unwrap(),
                d["qualname"].as_str().unwrap(),
                d["target"].as_str().unwrap()
            )
        })
        .collect()
}

fn contract(module_reads: Option<&str>) -> String {
    let key = module_reads.map_or(String::new(), |m| format!("module-reads = \"{m}\"\n"));
    format!(
        "[project]\nname = \"t\"\nrequires-python = \">=3.11\"\n\n[[tool.heki.import-boundaries]]\nname = \"no-private\"\nforbidden-imports = [\"pkg._[!_]*\"]\nimporters = [\"tests.*\"]\n{key}"
    )
}

/// A package with a private submodule `_impl`, a public one `api`, and `helpers`, which holds
/// `_impl` under another name; the test module holds `source`.
fn project(name: &str, module_reads: Option<&str>, source: &str) -> Project {
    let p = Project::new(name);
    p.write("pyproject.toml", &contract(module_reads));
    p.write("pkg/__init__.py", "from . import _impl, api\n");
    p.write("pkg/_impl.py", "def helper():\n    return 1\n");
    p.write("pkg/api.py", "def run():\n    return 1\n");
    p.write("pkg/helpers.py", "from pkg import _impl as impl\n");
    p.write("tests/__init__.py", "");
    p.write("tests/test_a.py", source);
    p
}

const FORMS: &str = r#"import importlib
import sys

import pkg


def register(m):
    return m


def through_package():
    pkg._impl.helper()


def by_getattr():
    getattr(pkg, "_impl")


def by_key():
    sys.modules["pkg._impl"]


def handed_on():
    register(pkg._impl)


def by_name():
    importlib.import_module("pkg._impl").helper()


def bound_by_name():
    m = importlib.import_module("pkg._impl")
    return m


def unused_by_name():
    importlib.import_module("pkg._impl")


def held_elsewhere():
    from pkg.helpers import impl

    return impl


def public():
    pkg.api.run()
    sys.modules["pkg.api"]
"#;

/// Each form of the issue is a read of `pkg._impl`; an import by name is the import it was, and
/// what it gives is not counted again; a public module is allowed.
#[test]
fn modules_reached_by_value_count_as_imports() {
    let p = project("imp_module_reads_forms", Some("report"), FORMS);
    assert_eq!(
        reports(&p),
        [
            "tests/test_a.py:12 IMP201 through_package pkg._impl",
            "tests/test_a.py:16 IMP201 by_getattr pkg._impl",
            "tests/test_a.py:20 IMP201 by_key pkg._impl",
            "tests/test_a.py:24 IMP201 handed_on pkg._impl",
            "tests/test_a.py:28 IMP201 by_name pkg._impl",
            "tests/test_a.py:32 IMP201 bound_by_name pkg._impl",
            "tests/test_a.py:37 IMP201 unused_by_name pkg._impl",
            "tests/test_a.py:41 IMP201 held_elsewhere pkg._impl",
        ]
    );
}

/// An import that probes whether a module is installed, kept in the same module for an effect
/// boundary reporting probes, is no read of a module.
#[test]
fn an_import_probe_is_no_module_read() {
    let p = project(
        "imp_module_reads_probe",
        Some("report"),
        r#"import pkg

try:
    import yaml
except ImportError:
    yaml = None


def through_package():
    pkg._impl.helper()
"#,
    );
    let boundary = "\n[[tool.heki.effect-boundaries]]\nname = \"env\"\nscopes = [\"tests.*\"]\nforbid = [\"reads-environment\"]\nimport-probes = \"report\"\n";
    p.write(
        "pyproject.toml",
        &format!("{}{boundary}", contract(Some("report"))),
    );
    assert_eq!(
        reports(&p),
        ["tests/test_a.py:10 IMP201 through_package pkg._impl"]
    );
}

/// Without the key, or with `"ignore"`, only the imports by name count.
#[test]
fn without_the_key_reads_are_no_imports() {
    for (name, key) in [
        ("imp_module_reads_absent", None),
        ("imp_module_reads_ignore", Some("ignore")),
    ] {
        let p = project(name, key, FORMS);
        assert_eq!(
            reports(&p),
            [
                "tests/test_a.py:28 IMP201 by_name pkg._impl",
                "tests/test_a.py:32 IMP201 bound_by_name pkg._impl",
                "tests/test_a.py:37 IMP201 unused_by_name pkg._impl",
            ]
        );
    }
}

/// The report says it is a read.
#[test]
fn a_read_says_how_the_module_is_reached() {
    let p = project("imp_module_reads_message", Some("report"), FORMS);
    let (_, out, _) = p.check(&["--output-format", "json"]);
    let all: Vec<Value> = serde_json::from_str(&out).unwrap();
    let found: Vec<&str> = (all.iter())
        .filter(|d| d["rule_code"] == "IMP201" && d["line"] == 12)
        .map(|d| d["message"].as_str().unwrap())
        .collect();
    assert_eq!(
        found,
        ["`through_package` reads `pkg._impl` by value, a forbidden import of `no-private`"]
    );
}

/// An import and a read of one module in one function share one baseline entry, which counts
/// both: a further read is a new report.
#[test]
fn an_import_and_a_read_share_one_baseline_entry() {
    let p = project(
        "imp_module_reads_baseline",
        Some("report"),
        "def f():\n    import pkg._impl\n\n    pkg._impl.helper()\n",
    );
    let ratchet = |args: &[&str]| {
        let mut all = vec!["--select", "IMP201", "--baseline", "b.toml"];
        all.extend_from_slice(args);
        let (code, _, err) = p.check(&all);
        (code, err)
    };
    let (code, err) = ratchet(&["--update-baseline"]);
    assert_eq!(code, 0, "{err}");
    let recorded = p.read("b.toml");
    assert!(
        recorded.contains(
            "qualname = \"f\"\nrule_code = \"IMP201\"\ntarget = \"pkg._impl\"\ncount = 2\n"
        ),
        "{recorded}"
    );
    assert_eq!(recorded.matches("[[entries]]").count(), 1, "{recorded}");
    assert_eq!(ratchet(&[]).0, 0);
    p.write(
        "tests/test_a.py",
        "def f():\n    import pkg._impl\n\n    pkg._impl.helper()\n    pkg._impl.helper()\n",
    );
    let (code, err) = ratchet(&[]);
    assert_eq!(code, 1, "{err}");
}

const TIMED: &str = r#"import importlib
from typing import TYPE_CHECKING

import pkg

if TYPE_CHECKING:
    alias = pkg._impl
    importlib.import_module("pkg._impl")

loaded = pkg._impl


def f():
    if TYPE_CHECKING:
        held = pkg._impl
    return pkg._impl
"#;

/// A read, and an import by name, under `if TYPE_CHECKING:` never runs, as an import there: the
/// contract's `type-checking` decides whether it counts, and `reach = "import-time"` counts only
/// what runs while the module loads.
#[test]
fn reads_keep_the_timing_an_import_there_has() {
    let cases: [(&str, &str, &[&str]); 3] = [
        (
            "imp_module_reads_timing_default",
            "",
            &[
                "tests/test_a.py:10 IMP201 <module> pkg._impl",
                "tests/test_a.py:16 IMP201 f pkg._impl",
            ],
        ),
        (
            "imp_module_reads_timing_reported",
            "type-checking = \"report\"\n",
            &[
                "tests/test_a.py:7 IMP201 <module> pkg._impl",
                "tests/test_a.py:8 IMP201 <module> pkg._impl",
                "tests/test_a.py:10 IMP201 <module> pkg._impl",
                "tests/test_a.py:15 IMP201 f pkg._impl",
                "tests/test_a.py:16 IMP201 f pkg._impl",
            ],
        ),
        (
            "imp_module_reads_timing_import_time",
            "reach = \"import-time\"\n",
            &[
                "tests/test_a.py:4 IMP201 <module> pkg._impl",
                "tests/test_a.py:10 IMP201 <module> pkg._impl",
            ],
        ),
    ];
    for (name, key, expected) in cases {
        let p = project(name, Some("report"), TIMED);
        p.write(
            "pyproject.toml",
            &format!("{}{key}", contract(Some("report"))),
        );
        assert_eq!(reports(&p), expected, "{name}");
    }
    let p = project("imp_module_reads_timing_message", Some("report"), TIMED);
    p.write(
        "pyproject.toml",
        &format!("{}type-checking = \"report\"\n", contract(Some("report"))),
    );
    let (_, out, _) = p.check(&["--output-format", "json"]);
    let all: Vec<Value> = serde_json::from_str(&out).unwrap();
    let found: Vec<&str> = (all.iter())
        .filter(|d| d["rule_code"] == "IMP201" && d["line"] == 15)
        .map(|d| d["message"].as_str().unwrap())
        .collect();
    assert_eq!(
        found,
        [
            "`f` reads `pkg._impl` by value under `TYPE_CHECKING`, a forbidden import of `no-private`"
        ]
    );
}

/// A bad value of the key is a configuration error.
#[test]
fn the_key_takes_ignore_or_report() {
    let p = project("imp_module_reads_bad", Some("all"), FORMS);
    let (code, out, err) = p.check(&[]);
    assert_eq!(code, 2, "{out}\n{err}");
    assert!(err.contains("module-reads"), "{err}");
}
