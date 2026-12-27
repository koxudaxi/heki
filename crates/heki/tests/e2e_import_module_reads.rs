//! `module-reads = "report"` on `import-boundaries` contracts end to end: a module an importer
//! reaches by value without importing it (a submodule read through its package, a constant
//! `getattr`, a constant key of `sys.modules`, a module object handed on, a name of another module
//! holding it) counts as an import of that module under `IMP201`, with the module as the target, so
//! an import and a read of one module in one function share one baseline entry. A name read of a
//! module through its object (`m._f()`) counts as the import `from m import _f`.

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
        "[project]\nname = \"t\"\nrequires-python = \">=3.11\"\n\n[[tool.heki.import-boundaries]]\nname = \"no-private\"\nforbid-imports = [\"pkg._[!_]*\"]\nimporters = [\"tests.*\"]\n{key}"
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
    let boundary = "\n[[tool.heki.effect-boundaries]]\nname = \"env\"\nscopes = [\"tests.*\"]\nforbid = [\"reads-environment\", \"import-probes\"]\n";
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
        recorded.contains("qualname = \"f\", target = \"pkg._impl\", count = 2"),
        "{recorded}"
    );
    assert_eq!(recorded.matches("rule_code").count(), 1, "{recorded}");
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

/// A project of `pkg.plain`, with private names, and `pkg.again`, which gives it and one of its
/// names another name; the test module holds `source`, and `contract` is what the contract sets
/// besides counting reads.
fn names_project(name: &str, contract: &str, source: &str) -> Project {
    let p = Project::new(name);
    p.write(
        "heki.toml",
        &format!("[[import-boundaries]]\nname = \"no-private\"\nimporters = [\"tests.*\"]\nmodule-reads = \"report\"\n{contract}"),
    )
    .write("pkg/__init__.py", "from . import plain\n\n_own = 1\n")
    .write(
        "pkg/plain.py",
        "public = 1\n_secret = 1\n_box = []\n\n\ndef _helper():\n    return 1\n\n\nclass _Hidden:\n    pass\n",
    )
    .write(
        "pkg/again.py",
        "from pkg import plain as other\nfrom pkg.plain import _secret\n",
    )
    .write("tests/__init__.py", "")
    .write("tests/test_a.py", source);
    p
}

const PRIVATE_NAMES: &str = "forbid-imports = [\"pkg._[!_]*\", \"pkg.*._[!_]*\"]\n";

const NAME_FORMS: &str = r#"import sys

import pkg
import pkg.plain as p
from pkg import again, plain


def attribute():
    return plain._secret


def call():
    plain._helper()


def through_package():
    pkg.plain._helper()


def renamed():
    p._Hidden()


def held_elsewhere():
    again.other._secret


def reexported():
    again._secret


def by_getattr():
    getattr(plain, "_helper")()


def by_namespace():
    vars(plain)["_secret"]


def by_key():
    sys.modules["pkg.plain"]._secret


def of_package():
    pkg._own


def changed_in_place():
    plain._box.append(1)


def public():
    plain.public
    plain.__name__


def written():
    plain._secret = 2
    setattr(plain, "_secret", 3)
    del plain._secret


def annotated(x: plain._Hidden):
    pass


def by_builtins():
    import builtins

    builtins.getattr(plain, "_secret")


def by_get():
    vars(plain).get("_box")
    vars(plain).pop("_box")
"#;

/// Each form reads a private name of a module as `from module import name` takes it, once,
/// whatever name the module has there. A public name, a dunder name, and a write are none.
#[test]
fn a_name_read_of_a_module_counts_as_its_import() {
    let p = names_project("imp_name_reads_forms", PRIVATE_NAMES, NAME_FORMS);
    assert_eq!(
        reports(&p),
        [
            "tests/test_a.py:9 IMP201 attribute pkg.plain._secret",
            "tests/test_a.py:13 IMP201 call pkg.plain._helper",
            "tests/test_a.py:17 IMP201 through_package pkg.plain._helper",
            "tests/test_a.py:21 IMP201 renamed pkg.plain._Hidden",
            "tests/test_a.py:25 IMP201 held_elsewhere pkg.plain._secret",
            "tests/test_a.py:29 IMP201 reexported pkg.again._secret",
            "tests/test_a.py:33 IMP201 by_getattr pkg.plain._helper",
            "tests/test_a.py:37 IMP201 by_namespace pkg.plain._secret",
            "tests/test_a.py:41 IMP201 by_key pkg.plain._secret",
            "tests/test_a.py:45 IMP201 of_package pkg._own",
            "tests/test_a.py:49 IMP201 changed_in_place pkg.plain._box",
            "tests/test_a.py:63 IMP201 <module> pkg.plain._Hidden",
            "tests/test_a.py:70 IMP201 by_builtins pkg.plain._secret",
            "tests/test_a.py:74 IMP201 by_get pkg.plain._box",
        ]
    );
    let (_, out, _) = p.check(&["--output-format", "concise"]);
    assert!(
        out.contains(
            "`attribute` reads `pkg.plain._secret` by value, a forbidden import of `no-private`"
        ),
        "{out}"
    );
}

/// The lines of the reports on a test module reading `plain._secret` in line 5 after importing
/// `plain` in line 1, for each contract.
#[test]
fn the_lists_of_the_contract_judge_a_name_read() {
    let source = "from pkg import plain\n\n\ndef f():\n    return plain._secret\n";
    for (i, (contract, lines)) in [
        ("forbid-imports = [\"pkg.plain._secret\"]\n", vec![5]),
        ("forbid-imports = [\"pkg.plain.public\"]\n", vec![]),
        // The module is the name's, so the entry forbids its import.
        ("forbid-imports = [\"pkg.plain.*\"]\n", vec![1]),
        ("forbid-imports = [\"pkg.plain\"]\n", vec![1]),
        (
            "forbid-imports = [\"pkg.plain._secret\", \"pkg.plain.*\"]\n",
            vec![1],
        ),
        (
            "forbid-imports = [\"pkg.plain.*\", \"pkg.plain._secret\"]\n",
            vec![1],
        ),
        (
            "forbid-imports = [\"pkg.plain\", \"pkg.*._*\"]\n",
            vec![1],
        ),
        (
            "forbid-imports = [\"pkg.*._*\"]\nallow-imports = [\"pkg.plain._secret\"]\nunused-allowances = \"error\"\n",
            vec![],
        ),
        (
            "forbid-imports = [\"pkg.*._*\"]\nallow-imports = [\"pkg.plain\"]\nunused-allowances = \"error\"\n",
            vec![],
        ),
        (
            "forbid-imports = [\"pkg.*._*\"]\nexclude = [{ importer = \"tests.test_a\", imported = \"pkg.plain._secret\" }]\nunused-allowances = \"error\"\n",
            vec![],
        ),
        (
            "forbid-imports = [\"pkg.*._*\"]\nexclude = [\"tests.test_a\"]\nunused-allowances = \"error\"\n",
            vec![],
        ),
        // A module that is allowed is allowed with its names.
        ("allow-imports = [\"pkg.plain\"]\n", vec![]),
        ("allow-imports = [\"pkg.plain._secret\"]\n", vec![1]),
        ("forbid-imports = [\"<private>\"]\n", vec![]),
        (
            "forbid-imports = [\"pkg.*._*\"]\nreach = \"import-time\"\n",
            vec![],
        ),
        (
            "forbid-imports = [\"pkg.*._*\"]\nreach = \"all\"\n",
            vec![5],
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let p = names_project(&format!("imp_name_reads_lists_{i}"), contract, source);
        let (_, out, err) = p.check(&["--output-format", "json"]);
        let all: Vec<Value> = serde_json::from_str(&out).unwrap_or_else(|e| panic!("{e}: {out}"));
        let found: Vec<u64> = all.iter().map(|d| d["line"].as_u64().unwrap()).collect();
        assert_eq!(found, lines, "{contract}: {out}{err}");
        assert!(!err.contains("allowed no"), "{contract}: {err}");
    }
}

/// A name read of a module that is forbidden as a whole gives no report of its own, so an
/// allowance of the name allows nothing.
#[test]
fn an_allowance_of_a_name_of_a_forbidden_module_is_unused() {
    let source = "from pkg import plain\n\n\ndef f():\n    return plain._secret\n";
    let forbidden = "forbid-imports = [\"pkg.plain.*\"]\nunused-allowances = \"error\"\n";
    for (i, allowed) in [
        "allow-imports = [\"pkg.plain\", \"pkg.plain._secret\"]\n",
        "allow-imports = [\"pkg.plain\"]\nexclude = [{ importer = \"tests.test_a\", imported = \"pkg.plain._secret\" }]\n",
    ]
    .into_iter()
    .enumerate()
    {
        let contract = format!("{forbidden}{allowed}");
        let p = names_project(&format!("imp_name_reads_unused_{i}"), &contract, source);
        let (_, out, err) = p.check(&["--output-format", "concise"]);
        let unused: Vec<&str> = err.lines().filter(|l| l.contains("allowed no")).collect();
        assert!(
            matches!(unused[..], [entry] if entry.contains("pkg.plain._secret")),
            "{allowed}: {out}{err}"
        );
    }
}

/// `heki inspect --contracts` counts the names read that the contract is about: those another
/// contract forbids are none of its checked places.
#[test]
fn a_contract_counts_the_name_reads_it_judges() {
    let source = "from pkg import plain\n\n\ndef f():\n    return plain._secret, plain.public\n";
    let other = "[[import-boundaries]]\nname = \"other\"\nimporters = [\"pkg.*\"]\nmodule-reads = \"report\"\n";
    for (i, (forbidden, checked)) in [("pkg.other", 1), ("pkg.*._[!_]*", 2)]
        .into_iter()
        .enumerate()
    {
        let contract = format!("forbid-imports = [\"{forbidden}\"]\n\n{other}{PRIVATE_NAMES}");
        let p = names_project(&format!("imp_name_reads_counts_{i}"), &contract, source);
        let (_, out, err) = p.heki(&["inspect", "--contracts", "--output-format", "json"]);
        let view: Value = serde_json::from_str(&out).unwrap_or_else(|e| panic!("{e}: {out}{err}"));
        let contracts = view["contracts"].as_array().unwrap();
        let judged = (contracts.iter()).find(|c| c["name"] == "no-private");
        assert_eq!(
            judged.unwrap()["checked_sites"],
            checked,
            "{forbidden}: {out}"
        );
    }
}

/// Without `module-reads = "report"` no name read is an import, and under `if TYPE_CHECKING:` it
/// is one only with `type-checking = "report"`.
#[test]
fn a_name_read_keeps_the_timing_an_import_there_has() {
    let source = "from typing import TYPE_CHECKING\n\nfrom pkg import plain\n\nif TYPE_CHECKING:\n    Hidden = plain._Hidden\n";
    let p = names_project("imp_name_reads_timing", PRIVATE_NAMES, source);
    assert_eq!(reports(&p), Vec::<String>::new());
    let counting = format!("{PRIVATE_NAMES}type-checking = \"report\"\n");
    let p = names_project("imp_name_reads_type_checking", &counting, source);
    let (_, out, _) = p.check(&["--output-format", "concise"]);
    assert!(
        out.contains("tests/test_a.py:6:14: IMP201 [error, heuristic] `<module>` reads `pkg.plain._Hidden` by value under `TYPE_CHECKING`, a forbidden import of `no-private`"),
        "{out}"
    );
    let p = names_project("imp_name_reads_off", PRIVATE_NAMES, NAME_FORMS);
    let contract = p.read("heki.toml").replace("report", "ignore");
    p.write("heki.toml", &contract);
    assert_eq!(reports(&p), Vec::<String>::new());
}

/// An import and a read of one name in one function share one baseline entry, which counts both.
#[test]
fn an_import_and_a_read_of_a_name_share_one_baseline_entry() {
    let source = "from pkg import plain\n\n\ndef f():\n    from pkg.plain import _secret\n\n    return _secret, plain._secret\n";
    let p = names_project("imp_name_reads_baseline", PRIVATE_NAMES, source);
    assert_eq!(
        reports(&p),
        [
            "tests/test_a.py:5 IMP201 f pkg.plain._secret",
            "tests/test_a.py:7 IMP201 f pkg.plain._secret",
        ]
    );
    let ratchet = |args: &[&str]| {
        let mut all = vec!["--baseline", "b.toml"];
        all.extend_from_slice(args);
        p.check(&all).0
    };
    assert_eq!(ratchet(&["--update-baseline"]), 0);
    let recorded = p.read("b.toml");
    assert!(
        recorded.contains("target = \"pkg.plain._secret\", count = 2"),
        "{recorded}"
    );
    assert_eq!(ratchet(&[]), 0);
    p.write(
        "tests/test_a.py",
        &source.replace("plain._secret\n", "plain._secret, plain._secret\n"),
    );
    assert_eq!(ratchet(&[]), 1);
}
