//! `IMP102` end to end: a `from M import name` that raises `ImportError` when a module of its
//! import cycle is imported first is reported once, naming those modules, with the imports that
//! lead to it. Each premise broken alone silences it. `tests/import_verify/` checks the same
//! shapes against CPython.

mod common;

use common::Project;
use serde_json::Value;
use std::collections::BTreeSet;

/// The `IMP102` reports of `heki check --select IMP102`, as JSON.
fn diagnostics(p: &Project) -> Vec<Value> {
    let (code, out, err) = p.check(&["--select", "IMP102", "--output-format", "json"]);
    // 2: a file heki could not read.
    assert!((0..=2).contains(&code), "{code}: {out}\n{err}");
    let all: Vec<Value> = serde_json::from_str(&out).unwrap_or_else(|e| panic!("{e}: {out}"));
    (all.into_iter())
        .filter(|d| d["rule_code"] == "IMP102")
        .collect()
}

/// Each report as `path:line [target] entries`, the entries being the backticked names of the
/// message's "importing ... before" clause.
fn reports(p: &Project) -> Vec<String> {
    (diagnostics(p).iter())
        .map(|d| {
            let message = d["message"].as_str().unwrap();
            let entries = message.split(": importing ").nth(1).unwrap();
            let entries = entries.split(" while no module").next().unwrap();
            let entries: Vec<&str> = entries.split('`').skip(1).step_by(2).collect();
            format!(
                "{}:{} [{}] {}",
                d["path"].as_str().unwrap(),
                d["line"],
                d["target"].as_str().unwrap(),
                entries.join(" ")
            )
        })
        .collect()
}

/// The message of the one report and its related locations as `path:line message`.
fn the_report(p: &Project) -> (String, Vec<String>) {
    let found = diagnostics(p);
    assert_eq!(found.len(), 1, "{found:#?}");
    let related = (found[0]["related"].as_array().unwrap().iter())
        .map(|r| {
            format!(
                "{}:{} {}",
                r["path"].as_str().unwrap(),
                r["line"],
                r["message"].as_str().unwrap()
            )
        })
        .collect();
    (found[0]["message"].as_str().unwrap().to_owned(), related)
}

fn project(name: &str, files: &[(&str, &str)]) -> Project {
    let p = Project::new(name);
    for (path, text) in files {
        p.write(path, text);
    }
    p
}

const H7_A: &str = "from pkg.b import helper_b


def helper_a() -> int:
    return helper_b() + 1
";
const H7_B: &str = "from pkg.a import helper_a


def helper_b() -> int:
    return 1


def uses_a() -> int:
    return helper_a()
";
const H7_C: &str = "def helper_c() -> int:
    from pkg.d import helper_d

    return helper_d()
";
const H7_D: &str = "from pkg.c import helper_c


def helper_d() -> int:
    return 1


def uses_c() -> int:
    return helper_c()
";

fn h7() -> Project {
    project(
        "circular_imports_h7",
        &[
            ("pkg/__init__.py", ""),
            ("pkg/a.py", H7_A),
            ("pkg/b.py", H7_B),
            ("pkg/c.py", H7_C),
            ("pkg/d.py", H7_D),
        ],
    )
}

/// The H7 request: importing `pkg.a` first fails in `pkg/b.py`, importing `pkg.b` first fails
/// in `pkg/a.py`. `pkg.c` imports `pkg.d` only inside a function: no cycle loads.
#[test]
fn each_module_of_a_cycle_imported_first_fails_at_the_other() {
    let p = h7();
    assert_eq!(
        reports(&p),
        [
            "pkg/a.py:1 [pkg.b.helper_b] pkg.b",
            "pkg/b.py:1 [pkg.a.helper_a] pkg.a"
        ]
    );
    let found = diagnostics(&p);
    assert_eq!(found[1]["severity"], "warning");
    assert_eq!(found[1]["certainty"], "heuristic");
    assert_eq!(
        found[1]["message"],
        "`<module>` imports `helper_a` from `pkg.a` while `pkg.a` is still loading, at its import \
         of `pkg.b`, and has not bound it: importing `pkg.a` while no module of the import \
         cycle has loaded raises `ImportError` here"
    );
    assert_eq!(
        found[1]["related"][0]["message"],
        "`pkg.a` imports `pkg.b` while it loads"
    );
    assert_eq!(found[1]["related"][0]["path"], "pkg/a.py");
}

/// `per-file-ignores` silences the report of one file; the other file's report stays.
#[test]
fn a_per_file_ignore_silences_one_files_report_only() {
    let p = h7();
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nper-file-ignores = { \"pkg/a.py\" = [\"IMP102\"] }\n",
    );
    assert_eq!(reports(&p), ["pkg/b.py:1 [pkg.a.helper_a] pkg.a"]);
}

/// `--select ALL` and a prefix never run an experimental rule.
#[test]
fn only_its_code_selects_the_rule() {
    let p = h7();
    for select in ["ALL", "IMP"] {
        let (_, out, err) = p.heki(&["check", "--select", select, "--output-format", "json"]);
        let all: Vec<Value> = serde_json::from_str(&out).unwrap_or_else(|e| panic!("{e}: {err}"));
        assert!(all.iter().all(|d| d["rule_code"] != "IMP102"), "{all:#?}");
    }
}

/// A ring of three: importing `ring.a` first reaches `ring.c` while `ring.a` is paused, with the
/// two imports of the chain related; importing `ring.b` or `ring.c` first loads `ring.a` whole
/// before `ring.c` asks it.
#[test]
fn only_the_entries_whose_chain_reaches_the_import_paused_fail() {
    let p = project(
        "circular_imports_ring",
        &[
            ("ring/__init__.py", ""),
            (
                "ring/a.py",
                "import ring.b\n\n\ndef helper_a():\n    return 1\n",
            ),
            ("ring/b.py", "import ring.c\n"),
            ("ring/c.py", "from ring.a import helper_a\n"),
        ],
    );
    let (message, related) = the_report(&p);
    assert!(message.contains("importing `ring.a` while"), "{message}");
    assert_eq!(
        related,
        [
            "ring/a.py:1 `ring.a` imports `ring.b` while it loads",
            "ring/b.py:1 `ring.b` imports `ring.c` while it loads"
        ]
    );
}

/// A package importing a module that imports a name the package binds after: importing the
/// package or any of its modules loads the package first, so each of them fails there.
#[test]
fn an_entry_through_its_parent_package_fails_where_the_package_does() {
    let p = project(
        "circular_imports_parent",
        &[
            ("pkg/__init__.py", "from pkg.a import VALUE\n"),
            ("pkg/a.py", "import pkg.b\n\nVALUE = 1\n"),
            ("pkg/b.py", "from pkg import VALUE\n"),
        ],
    );
    assert_eq!(reports(&p), ["pkg/b.py:1 [pkg.VALUE] pkg pkg.a pkg.b"]);
    let (message, related) = the_report(&p);
    assert!(
        message.contains("importing `pkg`, `pkg.a`, or `pkg.b` while no module"),
        "{message}"
    );
    assert_eq!(
        related,
        [
            "pkg/__init__.py:1 `pkg` imports `pkg.a` while it loads",
            "pkg/a.py:1 `pkg.a` imports `pkg.b` while it loads"
        ]
    );
}

/// `from . import b` of a submodule takes it from `sys.modules` while it loads: no failure.
#[test]
fn a_from_import_of_a_submodule_does_not_fail() {
    let p = project(
        "circular_imports_submodules",
        &[
            ("pkg/__init__.py", ""),
            ("pkg/a.py", "from . import b\n"),
            ("pkg/b.py", "from . import a\n"),
        ],
    );
    assert_eq!(reports(&p), Vec::<String>::new());
}

/// A package outside the cycle whose `__init__` imports a module of it: importing the package,
/// or any of its modules, loads the cycle in the order the package does, so all of them fail
/// at the same import.
#[test]
fn a_package_loading_the_cycle_is_imported_first_too() {
    let p = project(
        "circular_imports_outer_package",
        &[
            ("pkg/__init__.py", "from pkg.core import Core\n"),
            (
                "pkg/core.py",
                "from pkg.util import helper\n\n\nclass Core:\n    pass\n",
            ),
            (
                "pkg/util.py",
                "from pkg.core import Core\n\n\ndef helper():\n    return 1\n",
            ),
        ],
    );
    assert_eq!(
        reports(&p),
        ["pkg/util.py:1 [pkg.core.Core] pkg pkg.core pkg.util"]
    );
    // The package may load the cycle on a branch only: it may have loaded before without it.
    p.write(
        "pkg/__init__.py",
        "import os\n\nif os.environ.get(\"X\"):\n    from pkg.core import Core\n",
    );
    assert_eq!(reports(&p), Vec::<String>::new());
}

/// `import M` takes the module while it loads; only `from M import name` asks it for a name.
#[test]
fn an_import_of_the_module_does_not_fail() {
    let p = project(
        "circular_imports_import_form",
        &[
            ("pkg/__init__.py", ""),
            (
                "pkg/a.py",
                "import pkg.b\n\n\ndef helper_a():\n    return 1\n",
            ),
            (
                "pkg/b.py",
                "import pkg.a\n\n\ndef uses_a():\n    return pkg.a.helper_a()\n",
            ),
        ],
    );
    assert_eq!(reports(&p), Vec::<String>::new());
    p.write("pkg/b.py", "from pkg.a import helper_a\n");
    assert_eq!(reports(&p), ["pkg/b.py:1 [pkg.a.helper_a] pkg.a"]);
}

/// `except` clauses that pass an `ImportError` on, `ModuleNotFoundError` (a subclass) among
/// them, leave the report.
#[test]
fn a_handler_of_other_exceptions_leaves_the_report() {
    let p = project(
        "circular_imports_other_handlers",
        &[
            ("pkg/__init__.py", ""),
            (
                "pkg/a.py",
                "from pkg.b import helper_b\n\n\ndef helper_a():\n    return 1\n",
            ),
            (
                "pkg/b.py",
                "try:\n    from pkg.a import helper_a\nexcept (KeyError, ModuleNotFoundError):\n    helper_a = None\n",
            ),
        ],
    );
    assert_eq!(reports(&p), ["pkg/b.py:2 [pkg.a.helper_a] pkg.a"]);
}

/// The name a partly loaded module lacks raises a plain `ImportError`: only a handler taking
/// any import error, and whose body does not raise again, takes it. A handler of a missing
/// module, one that raises again, and a `finally` body leave the report; a handler of the
/// `try` around a nested one takes what the nested one passes on, and may take what a handler
/// nested in its clause raises again, which is that handler's exception, not the import's.
#[test]
fn only_a_handler_of_any_import_error_takes_the_failure() {
    const A: &str = "from pkg.b import helper_b\n\n\ndef helper_a():\n    return 1\n";
    let wrapped = |handler: &str| {
        format!(
            "def helper_b():\n    return 2\n\n\ntry:\n    from pkg.a import helper_a\n{handler}"
        )
    };
    let nested = |inner: &str, outer: &str| {
        format!(
            "def helper_b():\n    return 2\n\n\ntry:\n    try:\n        from pkg.a import helper_a\n{inner}{outer}"
        )
    };
    let reported = ["pkg/b.py:6 [pkg.a.helper_a] pkg.a"];
    let nested_reported = ["pkg/b.py:7 [pkg.a.helper_a] pkg.a"];
    let cases: &[(&str, String, &[&str])] = &[
        (
            "a handler of a missing module",
            wrapped("except ModuleNotFoundError:\n    helper_a = None\n"),
            &reported,
        ),
        (
            "a tuple of a missing module and another class",
            wrapped("except (ModuleNotFoundError, OSError):\n    helper_a = None\n"),
            &reported,
        ),
        (
            "an import error handler",
            wrapped("except ImportError:\n    helper_a = None\n"),
            &[],
        ),
        (
            "a tuple holding the import error",
            wrapped("except (OSError, ImportError):\n    helper_a = None\n"),
            &[],
        ),
        (
            "a handler that raises it again",
            wrapped("except ImportError:\n    raise\n"),
            &reported,
        ),
        (
            "a handler that raises another error",
            wrapped("except ImportError as e:\n    raise ImportError(\"no helper\") from e\n"),
            &reported,
        ),
        (
            "a handler that raises again on one branch only",
            wrapped(
                "except ImportError:\n    if helper_b():\n        raise\n    helper_a = None\n",
            ),
            &[],
        ),
        (
            "a `finally` body",
            wrapped("finally:\n    pass\n"),
            &reported,
        ),
        (
            "a `finally` body that branches",
            wrapped("finally:\n    if helper_b():\n        pass\n"),
            &reported,
        ),
        (
            "a clause that certainly matches hides the later ones",
            wrapped("except ImportError:\n    raise\nexcept Exception:\n    helper_a = None\n"),
            &reported,
        ),
        (
            "the outer handler takes what the nested one passes on",
            nested(
                "    except ModuleNotFoundError:\n        helper_a = None\n",
                "except ImportError:\n    helper_a = None\n",
            ),
            &[],
        ),
        (
            "the outer handler takes what the nested one raises again",
            nested(
                "    except ImportError:\n        raise\n",
                "except Exception:\n    helper_a = None\n",
            ),
            &[],
        ),
        (
            "an outer handler of a missing module",
            nested(
                "    except OSError:\n        helper_a = None\n",
                "except ModuleNotFoundError:\n    helper_a = None\n",
            ),
            &nested_reported,
        ),
        (
            "an outer handler of what a handler nested in the clause raises again",
            nested(
                "    except ImportError:\n        try:\n            raise ModuleNotFoundError(\"no helper\")\n        except ModuleNotFoundError:\n            raise\n",
                "except ModuleNotFoundError:\n    helper_a = None\n",
            ),
            &[],
        ),
        (
            "an outer handler of a missing module, past a clause raising its own exception again",
            nested(
                "    except ImportError:\n        if helper_b():\n            raise\n        raise\n",
                "except ModuleNotFoundError:\n    helper_a = None\n",
            ),
            &nested_reported,
        ),
        (
            "an except* clause of other exceptions",
            wrapped("except* ValueError:\n    helper_a = None\n"),
            &reported,
        ),
        (
            "an except* clause of import errors",
            wrapped("except* ImportError:\n    helper_a = None\n"),
            &[],
        ),
        (
            "a later except* clause, past one raising the import error again",
            wrapped("except* ImportError:\n    raise\nexcept* ImportError:\n    helper_a = None\n"),
            &reported,
        ),
        (
            "the outer handler takes what nested except* clauses pass on",
            nested(
                "    except* ValueError:\n        helper_a = None\n",
                "except ImportError:\n    helper_a = None\n",
            ),
            &[],
        ),
        (
            "an outer handler of a missing module, past nested except* clauses",
            nested(
                "    except* ValueError:\n        helper_a = None\n",
                "except ModuleNotFoundError:\n    helper_a = None\n",
            ),
            &nested_reported,
        ),
    ];
    for (why, b, expected) in cases {
        let p = project(
            "circular_imports_handled_failures",
            &[("pkg/__init__.py", ""), ("pkg/a.py", A), ("pkg/b.py", b)],
        );
        assert_eq!(reports(&p), *expected, "{why}");
    }
}

/// A module of a project package that the project lacks raises `ModuleNotFoundError`, and a
/// relative import climbing past its top-level package a plain `ImportError`: a handler taking
/// what the import raises lets the module body go on to the import that fails, and without one
/// the module stops there.
#[test]
fn a_missing_module_a_handler_takes_lets_the_run_go_on() {
    const A: &str = "from pkg.b import helper_b\n\n\ndef helper_a():\n    return 1\n";
    let b = |import: &str, handler: &str| {
        format!(
            "def helper_b():\n    return 2\n\n\ntry:\n    {import}\n{handler}from pkg.a import helper_a\n"
        )
    };
    let reported = &["pkg/b.py:9 [pkg.a.helper_a] pkg.a"][..];
    let missing = "from pkg._speedups import fast";
    let past_the_top = "from ... import fast";
    for (import, handler, expected) in [
        (
            missing,
            "except ModuleNotFoundError:\n    fast = None\n",
            reported,
        ),
        (missing, "finally:\n    pass\n", &[][..]),
        (
            past_the_top,
            "except ImportError:\n    fast = None\n",
            reported,
        ),
        (
            past_the_top,
            "except ModuleNotFoundError:\n    fast = None\n",
            &[][..],
        ),
    ] {
        let p = project(
            "circular_imports_missing_handled",
            &[
                ("pkg/__init__.py", ""),
                ("pkg/a.py", A),
                ("pkg/b.py", &b(import, handler)),
            ],
        );
        assert_eq!(reports(&p), expected, "{import} {handler}");
    }
}

/// A function that loads a module of the cycle, called before a module of the cycle imports
/// the cycle: importing `pkg.e` first loads `pkg.x` out of the order the imports show, which
/// works, so only `pkg.m` imported first fails. Without the function's import the call loads
/// nothing, and `pkg.e` imported first fails too.
#[test]
fn code_that_may_load_the_cycle_out_of_order_stops_a_run() {
    let p = project(
        "circular_imports_late",
        &[
            ("pkg/__init__.py", ""),
            ("pkg/loader.py", "def load():\n    import pkg.x\n"),
            (
                "pkg/e.py",
                "from pkg.loader import load\n\nload()\nimport pkg.m\n",
            ),
            (
                "pkg/m.py",
                "import pkg.x\n\n\ndef name():\n    return 1\n\n\nimport pkg.e\n",
            ),
            ("pkg/x.py", "from pkg.m import name\n"),
        ],
    );
    assert_eq!(reports(&p), ["pkg/x.py:1 [pkg.m.name] pkg.m"]);
    p.write("pkg/loader.py", "def load():\n    pass\n");
    assert_eq!(reports(&p), ["pkg/x.py:1 [pkg.m.name] pkg.e pkg.m"]);
}

/// `from pkg import b`, where the package binds `b` after importing its submodule `pkg.b`
/// (`from pkg.b import b`): while the package is still loading the import takes the submodule,
/// and does not fail.
#[test]
fn a_name_the_package_binds_from_its_submodule_does_not_fail() {
    let p = project(
        "circular_imports_submodule_attribute",
        &[
            (
                "pkg/__init__.py",
                "from pkg.a import value\nfrom pkg.b import b\n",
            ),
            ("pkg/a.py", "from pkg import b\n\nvalue = 1\n"),
            ("pkg/b.py", "def b():\n    return 1\n"),
        ],
    );
    assert_eq!(reports(&p), Vec::<String>::new());
    let (code, out, err) = p.heki(&[
        "inspect",
        "--imports",
        "pkg.a",
        "--output-format",
        "json",
        ".",
    ]);
    assert_eq!(code, 0, "{err}");
    let report: Value = serde_json::from_str(&out).unwrap();
    let site = &report["modules"][0]["imports"][0];
    assert_eq!(site["target"], "pkg");
    assert_eq!(site["may_load"], serde_json::json!(["pkg.b"]));
}

/// The H7 shape where `pkg.a` runs `prefix` before its import of `pkg.b`.
fn h7_with_prefix(name: &str, prefix: &str) -> Project {
    project(
        name,
        &[
            ("pkg/__init__.py", ""),
            (
                "pkg/a.py",
                &format!(
                    "{prefix}\nfrom pkg.b import helper_b\n\n\ndef helper_a():\n    return 1\n"
                ),
            ),
            (
                "pkg/b.py",
                "def helper_b():\n    return 2\n\n\nfrom pkg.a import helper_a\n",
            ),
            ("pkg/other.py", ""),
            ("pkg/plugins/__init__.py", ""),
            ("pkg/plugins/x.py", "import pkg.b\n"),
        ],
    )
}

/// What may load a module of the cycle before the import that pauses `pkg.a` stops the run of
/// `pkg.a` imported first: an import heki cannot name (also in a module outside the cycle that
/// `pkg.a` loads), one of several or under a package, a module it could not read, and an import
/// that raises whenever it runs. Others do not.
#[test]
fn imports_the_run_cannot_place_stop_it() {
    let stopping = [
        "import importlib\nimport os\nimportlib.import_module(os.environ[\"M\"])",
        "import importlib\nimport os\nimportlib.import_module(\"pkg.b\" if os.environ.get(\"X\") else \"json\")",
        "import importlib\nimport os\nimportlib.import_module(f\"pkg.plugins.{os.environ['P']}\")",
        "import pkg.broken",
        "from pkg.missing import gone",
    ];
    for (i, prefix) in stopping.iter().enumerate() {
        let p = h7_with_prefix(&format!("circular_imports_unplaced_{i}"), prefix);
        p.write("pkg/broken.py", "def broken(:\n");
        assert_eq!(reports(&p), Vec::<String>::new(), "{prefix}");
    }
    // A module outside the cycle whose load imports a module heki cannot name.
    let p = h7_with_prefix("circular_imports_unplaced_outside", "import pkg.other");
    p.write(
        "pkg/other.py",
        "import importlib\nimport os\n\nimportlib.import_module(os.environ[\"M\"])\n",
    );
    assert_eq!(reports(&p), Vec::<String>::new());
    let passing = [
        "import json\nimport pkg.other",
        "import importlib\nimportlib.import_module(\"pkg.other\")",
    ];
    for (i, prefix) in passing.iter().enumerate() {
        let p = h7_with_prefix(&format!("circular_imports_placed_{i}"), prefix);
        assert_eq!(
            reports(&p),
            ["pkg/b.py:5 [pkg.a.helper_a] pkg.a"],
            "{prefix}"
        );
    }
}

/// When a function of the project may load a module of the cycle, code `pkg.a` runs before its
/// import of `pkg.b` may call it, and stops the run; what runs no code does not.
#[test]
fn code_that_may_call_a_loading_function_stops_the_run() {
    let loader = "def load():\n    import pkg.b\n";
    let silent = [
        "S = {1, 2}",
        "D = {\"a\": 1}",
        "class C:\n    pass",
        "import os\nif os.environ.get(\"X\"):\n    raise RuntimeError(\"no\")",
        "import os\nPATH = os.sep",
        "import os\nX = len(os.sep)",
    ];
    for (i, prefix) in silent.iter().enumerate() {
        let p = h7_with_prefix(&format!("circular_imports_code_{i}"), prefix);
        p.write("pkg/loader.py", loader);
        assert_eq!(reports(&p), Vec::<String>::new(), "{prefix}");
    }
    // A function importing a module heki cannot name may load one of the cycle too.
    let p = h7_with_prefix("circular_imports_code_any", silent[0]);
    p.write(
        "pkg/loader.py",
        "import importlib\n\n\ndef load(name):\n    return importlib.import_module(name)\n",
    );
    assert_eq!(reports(&p), Vec::<String>::new());
    let inert = [
        "__all__ = [\"helper_a\"]\nVALUE = (1, 2)\nNOTHING = {}",
        "from typing import TYPE_CHECKING\nif TYPE_CHECKING:\n    import json",
        "FLAG = None\nFLAG is None",
        "def helper():\n    return 1",
    ];
    for (i, prefix) in inert.iter().enumerate() {
        let p = h7_with_prefix(&format!("circular_imports_inert_{i}"), prefix);
        p.write("pkg/loader.py", loader);
        assert_eq!(
            reports(&p),
            ["pkg/b.py:5 [pkg.a.helper_a] pkg.a"],
            "{prefix}"
        );
    }
    // `TYPE_CHECKING` a star import of `typing` binds, read as a global by `pkg.b` before its
    // failing import (in `pkg.a`, the star import may bind `helper_a`), also when `pkg.b`
    // deletes the name at its end.
    for (i, end) in ["", "\ndel TYPE_CHECKING\n"].iter().enumerate() {
        let p = h7_with_prefix(&format!("circular_imports_inert_star_{i}"), "");
        p.write("pkg/loader.py", loader);
        p.write(
            "pkg/b.py",
            &format!(
                "from typing import *\n\nif TYPE_CHECKING:\n    import json\n\n\ndef helper_b():\n    return 2\n\n\nfrom pkg.a import helper_a\n{end}"
            ),
        );
        assert_eq!(reports(&p), ["pkg/b.py:11 [pkg.a.helper_a] pkg.a"], "{end}");
    }
}

/// A module of the cycle that loads whole before the failing import runs its code after its
/// last import: with a function that may load the cycle, that stops the run too.
#[test]
fn code_after_the_last_import_of_a_module_loaded_whole_stops_the_run() {
    let p = project(
        "circular_imports_code_after",
        &[
            ("pkg/__init__.py", ""),
            (
                "pkg/a.py",
                "import pkg.b\nimport pkg.c\n\n\ndef f():\n    return 1\n",
            ),
            ("pkg/b.py", "import pkg.a\n\nprint(\"loaded\")\n"),
            ("pkg/c.py", "from pkg.a import f\n"),
        ],
    );
    assert_eq!(reports(&p), ["pkg/c.py:1 [pkg.a.f] pkg.a pkg.b"]);
    // Importing `pkg.b` first fails before `pkg.b` runs its code.
    p.write("pkg/loader.py", "def load():\n    import pkg.c\n");
    assert_eq!(reports(&p), ["pkg/c.py:1 [pkg.a.f] pkg.b"]);
}

/// `from pkg import b`, where the package binds `b` and has a module `pkg.b`: the import may load
/// the submodule, a module of the cycle that has not loaded, which stops the run.
#[test]
fn a_submodule_a_from_import_may_load_stops_the_run() {
    let p = project(
        "circular_imports_maybe_submodule",
        &[
            ("pkg/__init__.py", "b = None\n"),
            (
                "pkg/a.py",
                "from pkg import b\nimport pkg.b\n\n\ndef helper_a():\n    return 1\n",
            ),
            ("pkg/b.py", "from pkg.a import helper_a\n"),
        ],
    );
    assert_eq!(reports(&p), Vec::<String>::new());
    p.write("pkg/__init__.py", "");
    assert_eq!(reports(&p), ["pkg/b.py:1 [pkg.a.helper_a] pkg.a"]);
}

/// The help of each report, in the order of the reports.
fn helps(p: &Project, args: &[&str]) -> Vec<String> {
    let mut all = vec!["--select", "IMP102", "--output-format", "json"];
    all.extend_from_slice(args);
    let (code, out, err) = p.check(&all);
    assert!(code == 0 || code == 1, "{code}: {out}\n{err}");
    let found: Vec<Value> = serde_json::from_str(&out).unwrap_or_else(|e| panic!("{e}: {out}"));
    (found.iter())
        .map(|d| d["help"].as_str().unwrap().to_owned())
        .collect()
}

/// The ring of three of `ring.a`, `ring.b` and `ring.c`, which fails at `ring/c.py`, with
/// `extra` added to the files.
fn failing_ring(name: &str, extra: &[(&str, &str)]) -> Project {
    let mut files = vec![
        ("ring/__init__.py", ""),
        (
            "ring/a.py",
            "import ring.b\n\n\ndef helper_a():\n    return 1\n",
        ),
        ("ring/b.py", "import ring.c\n"),
        ("ring/c.py", "from ring.a import helper_a\n"),
    ];
    files.extend_from_slice(extra);
    project(name, &files)
}

/// Every import cycle of the group goes through the failing import: the help names it, and
/// made lazy on Python 3.15 (or moved into a function) it leaves no cycle and no failure.
#[test]
fn a_failing_import_on_every_cycle_is_named() {
    let p = failing_ring("circular_imports_cut_here", &[]);
    let py315 = ["--target-version", "py315"];
    assert_eq!(
        helps(&p, &py315),
        [
            "every import cycle of these modules goes through this import: move it into the \
          functions that use it, or make it `lazy`"
        ]
    );
    p.write(
        "ring/c.py",
        "lazy from ring.a import helper_a\n\n\ndef use():\n    return helper_a()\n",
    );
    assert!(helps(&p, &py315).is_empty());
}

/// A second cycle through `ring.b`, `ring.c` and `ring.d` leaves the failing import off it: the
/// help names the one import both cycles go through, which moved into a function ends both.
#[test]
fn the_import_every_cycle_of_the_failure_goes_through_is_named() {
    let p = failing_ring(
        "circular_imports_cut_elsewhere",
        &[
            ("ring/c.py", "from ring.a import helper_a\nimport ring.d\n"),
            ("ring/d.py", "import ring.b\n"),
        ],
    );
    assert_eq!(reports(&p), ["ring/c.py:1 [ring.a.helper_a] ring.a"]);
    assert_eq!(
        helps(&p, &[]),
        [
            "every import cycle of these modules goes through the import of `ring.c` in `ring.b`: \
          move it into the functions of `ring.b` that use it"
        ]
    );
    p.write(
        "ring/b.py",
        "def load():\n    import ring.c\n\n    return ring.c\n",
    );
    assert!(reports(&p).is_empty());
}

/// When no one import is on every cycle of the group, the help lists the ways out of the
/// failure itself.
#[test]
fn a_failure_without_one_import_on_every_cycle_keeps_its_help() {
    let p = failing_ring(
        "circular_imports_no_cut",
        &[
            ("ring/c.py", "from ring.a import helper_a\nimport ring.d\n"),
            ("ring/d.py", "import ring.c\n"),
        ],
    );
    assert_eq!(reports(&p), ["ring/c.py:1 [ring.a.helper_a] ring.a"]);
    assert_eq!(
        helps(&p, &["--target-version", "py315"]),
        [
            "import `helper_a` inside the function that uses it, import the module `ring.a` and \
          read `ring.a.helper_a` where it is used, or bind `helper_a` in `ring.a` before it \
          imports `ring.b`"
        ]
    );
}

/// The `IMP102` reports of `heki dump-open-premises`, as `path:line [premise: cause, ...]`, each
/// cause with the module it is in where it names one.
fn open_premises(p: &Project) -> Vec<String> {
    let (code, stdout, stderr) = p.heki(&["dump-open-premises", "--select", "IMP102", "."]);
    assert_eq!(code, 0, "{stderr}");
    let out: Value = serde_json::from_str(&stdout).unwrap();
    let mut found: Vec<String> = (out["reports"].as_array().unwrap().iter())
        .map(|r| {
            let open: Vec<String> = (r["open_premises"].as_array().unwrap().iter())
                .map(|o| {
                    let of = o["detail"].as_str().map(|of| format!(" ({of})"));
                    format!(
                        "{}: {}{}",
                        o["premise"].as_str().unwrap(),
                        o["cause"].as_str().unwrap(),
                        of.unwrap_or_default()
                    )
                })
                .collect();
            format!(
                "{}:{} [{}]",
                r["path"].as_str().unwrap(),
                r["line"],
                open.join(", ")
            )
        })
        .collect();
    found.sort();
    found
}

const PACKAGE_PYPROJECT: &str = "[project]\nname = \"pkg\"\nversion = \"0\"\n";
const TIER_A: &str = "from pkg.b import helper_b\n\n\ndef helper_a():\n    return 1\n";
const TIER_B: &str = "def helper_b():\n    return 2\n\n\nfrom pkg.a import helper_a\n";

/// The package `pkg` of a project named `pkg` whose `pkg.a`, imported first, fails in
/// `pkg/b.py`, with `extra` files.
fn tier_project(extra: &[(&str, &str)]) -> Project {
    let p = project(
        "circular_imports_tier",
        &[
            ("pyproject.toml", PACKAGE_PYPROJECT),
            ("pkg/__init__.py", ""),
            ("pkg/a.py", TIER_A),
            ("pkg/b.py", TIER_B),
        ],
    );
    for (path, text) in extra {
        p.write(path, text);
    }
    p
}

/// A failure among modules of the package the project names leaves no premise open; the same
/// modules in a distribution of another package leave "Installed names" open.
#[test]
fn a_failure_in_package_code_leaves_no_premise_open() {
    assert_eq!(open_premises(&tier_project(&[])), ["pkg/b.py:5 []"]);
    let other = project(
        "circular_imports_tier_other",
        &[
            (
                "pyproject.toml",
                "[project]\nname = \"other\"\nversion = \"0\"\n",
            ),
            ("pkg/__init__.py", ""),
            ("pkg/a.py", TIER_A),
            ("pkg/b.py", TIER_B),
        ],
    );
    assert_eq!(
        open_premises(&other),
        ["pkg/b.py:5 [Installed names: not-package-code]"]
    );
    // A suppressed failure is not reported, so it has no premises to list.
    let suppressed = tier_project(&[(
        "pkg/b.py",
        "def helper_b():\n    return 2\n\n\nfrom pkg.a import helper_a  # heki: ignore[IMP102]\n",
    )]);
    assert!(open_premises(&suppressed).is_empty());
}

/// A run without a selection reports a failure that leaves no premise open as an error, and
/// withholds one that leaves some, which `--heuristic` and the rule's code show as a warning.
/// `ignore` and `per-file-ignores` turn the rule off, and `severity` makes a warning of its errors.
#[test]
fn a_default_run_reports_the_failures_it_establishes() {
    let found = |p: &Project, args: &[&str]| -> (i32, Vec<String>) {
        let all = [&["check", "--output-format", "json"][..], args].concat();
        let (code, out, err) = p.heki(&all);
        let reports: Vec<Value> =
            serde_json::from_str(&out).unwrap_or_else(|e| panic!("{e}: {err}"));
        let shown = ["path", "rule_code", "certainty", "severity"];
        let line = |d: &Value| shown.map(|key| d[key].as_str().unwrap()).join(" ");
        (code, reports.iter().map(line).collect())
    };
    let exact = |severity: &str| vec![format!("pkg/b.py IMP102 exact {severity}")];
    let p = tier_project(&[]);
    assert_eq!(found(&p, &[]), (1, exact("error")));
    assert_eq!(found(&p, &["--select", "IMP"]), (1, exact("error")));
    assert_eq!(found(&p, &["--ignore", "IMP102"]), (0, Vec::new()));
    let lint = |setting: &str| format!("{PACKAGE_PYPROJECT}\n[tool.heki.lint]\n{setting}\n");
    p.write("pyproject.toml", &lint("ignore = [\"IMP102\"]"));
    assert_eq!(found(&p, &[]), (0, Vec::new()));
    let in_package = "per-file-ignores = { \"pkg/**\" = [\"IMP102\"] }";
    p.write("pyproject.toml", &lint(in_package));
    assert_eq!(found(&p, &[]), (0, Vec::new()));
    p.write(
        "pyproject.toml",
        &lint("severity = { IMP102 = \"warning\" }"),
    );
    assert_eq!(found(&p, &[]), (0, exact("warning")));
    // The build of a project of another name leaves out the package.
    p.write("pyproject.toml", "[project]\nname = \"other\"\n");
    assert_eq!(found(&p, &[]), (0, Vec::new()));
    let (_, _, stderr) = p.heki(&["check"]);
    assert!(
        stderr.contains("Not shown: 1 heuristic report(s)"),
        "{stderr}"
    );
    let heuristic = vec!["pkg/b.py IMP102 heuristic warning".to_owned()];
    assert_eq!(found(&p, &["--heuristic"]), (0, heuristic.clone()));
    assert_eq!(found(&p, &["--select", "IMP102"]), (0, heuristic));
}

/// The premises a report always establishes, each stripped from the exact report of
/// [`tier_project`] by one file: no report is left, and one is once heki takes the premise as
/// established. In CPython `import pkg.a` then completes, but for "Not loaded before", which heki
/// takes as open wherever a function of the project imports the cycle. The other premises of the
/// claim leave a heuristic report when they are open, which the tests below strip.
#[test]
fn a_premise_every_report_establishes_leaves_no_report_when_it_is_stripped() {
    const CAN_BE_OPEN: [&str; 4] = [
        "Plain run",
        "Installed names",
        "Spelled names",
        "No dynamic loading",
    ];
    let before = |statements: &str| format!("{statements}\n{TIER_A}");
    let b = |statements: &str| format!("def helper_b():\n    return 2\n\n\n{statements}\n");
    // The premise, how it is stripped, and the file that does it.
    let strips: Vec<(&str, &str, &str, String)> = vec![
        (
            "Chain",
            "a function imports the name",
            "pkg/b.py",
            b("def use():\n    from pkg.a import helper_a\n\n    return helper_a()"),
        ),
        (
            "Chain",
            "a function runs the import that pauses the module",
            "pkg/a.py",
            "def load():\n    from pkg.b import helper_b\n\n    return helper_b()\n\n\ndef helper_a():\n    return 1\n"
                .to_owned(),
        ),
        (
            "Chain",
            "the import that pauses the module is on a branch",
            "pkg/a.py",
            "import os\n\nif os.environ.get(\"X\"):\n    from pkg.b import helper_b\n\n\ndef helper_a():\n    return 1\n"
                .to_owned(),
        ),
        (
            "Chain",
            "the statement is on a branch",
            "pkg/b.py",
            b("import os\n\nif os.environ.get(\"X\"):\n    from pkg.a import helper_a"),
        ),
        (
            "Not loaded before",
            "a function may import the cycle while the package that loads it is loading",
            "pkg/__init__.py",
            "def load():\n    from pkg import b\n\n    return b\n\n\nfrom pkg import a\n"
                .to_owned(),
        ),
        (
            "No ImportError handler",
            "a handler around the statement",
            "pkg/b.py",
            b("try:\n    from pkg.a import helper_a\nexcept ImportError:\n    helper_a = None"),
        ),
        (
            "No ImportError handler",
            "a handler of every exception",
            "pkg/b.py",
            b("try:\n    from pkg.a import helper_a\nexcept Exception:\n    helper_a = None"),
        ),
        (
            "No ImportError handler",
            "a `with` block that suppresses it",
            "pkg/b.py",
            b("import contextlib\n\nwith contextlib.suppress(ImportError):\n    from pkg.a import helper_a"),
        ),
        (
            "No ImportError handler",
            "a handler around the import that pauses the module",
            "pkg/a.py",
            "try:\n    from pkg.b import helper_b\nexcept ImportError:\n    helper_b = None\n\n\ndef helper_a():\n    return 1\n"
                .to_owned(),
        ),
        (
            "Not a submodule",
            "the package has a module of the name",
            "pkg/a/helper_a.py",
            String::new(),
        ),
        (
            "Not a submodule",
            "the import system sets the name",
            "pkg/b.py",
            b("from pkg.a import __name__ as name_a"),
        ),
        (
            "Not bound yet",
            "the module defines the name first",
            "pkg/a.py",
            before("def helper_a():\n    return 0\n\n"),
        ),
        (
            "Not bound yet",
            "the module binds the name on a branch first",
            "pkg/a.py",
            before("import os\n\nif not os.environ.get(\"X\"):\n    helper_a = None"),
        ),
        (
            "Not bound yet",
            "a star import may bind the name",
            "pkg/a.py",
            before("from pkg.common import *"),
        ),
        (
            "Not bound yet",
            "the module's `__getattr__` gives the name",
            "pkg/a.py",
            before("def __getattr__(name):\n    return len\n\n"),
        ),
        (
            "Not bound yet",
            "the module binds the name through `globals()`",
            "pkg/a.py",
            before("globals()[\"helper_a\"] = len"),
        ),
        (
            "Not bound yet",
            "a function binds the name under `global`",
            "pkg/a.py",
            before("def setup():\n    global helper_a\n    helper_a = len\n\n\nsetup()"),
        ),
        (
            "Nothing else loads the cycle",
            "a function called first imports the other module",
            "pkg/a.py",
            before("def load():\n    import pkg.b\n\n\nload()"),
        ),
        (
            "Not bound elsewhere",
            "the other module stores the name into the module",
            "pkg/b.py",
            b("import pkg.a as _a\n\n_a.helper_a = len\nfrom pkg.a import helper_a"),
        ),
        (
            "Not bound elsewhere",
            "the other module stores a name heki cannot read",
            "pkg/b.py",
            b("import pkg.a as _a\n\nname = \"_\".join([\"helper\", \"a\"])\nsetattr(_a, name, len)\nfrom pkg.a import helper_a"),
        ),
    ];
    // The files every shape has, and the package `pkg.a` in place of the module.
    let common = ("pkg/common.py", "def helper_a():\n    return 1\n");
    let as_package = |p: &Project| {
        p.write("pkg/a/__init__.py", TIER_A);
        std::fs::remove_file(p.dir.join("pkg/a.py")).unwrap();
    };
    let base = tier_project(&[common]);
    assert_eq!(open_premises(&base), [EXACT_TIER]);
    as_package(&base);
    assert_eq!(
        open_premises(&base),
        ["pkg/b.py:5 [Plain run: run-not-plain (pkg.b), Not a submodule: may-be-directory]"]
    );
    for (premise, how, path, text) in &strips {
        let p = tier_project(&[common, (path, text)]);
        if path.starts_with("pkg/a/") {
            as_package(&p);
        }
        assert_eq!(open_premises(&p), Vec::<String>::new(), "{premise}: {how}");
    }
    let (_, out, _) = tier_project(&[]).heki(&["rule", "IMP102", "--output-format", "json"]);
    let rule: Value = serde_json::from_str(&out).unwrap();
    let claimed: BTreeSet<&str> = (rule["premises"].as_array().unwrap().iter())
        .map(|premise| premise["name"].as_str().unwrap())
        .collect();
    let stripped: BTreeSet<&str> = (strips.iter().map(|strip| strip.0))
        .chain(CAN_BE_OPEN)
        .collect();
    assert_eq!(claimed, stripped);
}

/// A module the build leaves out of the distribution is no package code: a report that names it
/// leaves "Installed names" open, below a source root and in a flat layout. Named by the build,
/// or found by setuptools, it is.
#[test]
fn a_module_the_build_leaves_out_leaves_installed_names_open() {
    const LEFT_OUT: &str = "Installed names: not-package-code";
    let built = |backend: &str, settings: &str| {
        format!(
            "[build-system]\nrequires = [\"backend\"]\nbuild-backend = \"{backend}\"\n\n\
             [project]\nname = \"entry\"\nversion = \"0\"\n{settings}"
        )
    };
    let (setuptools, uv) = ("setuptools.build_meta", "uv_build");
    for (backend, settings, open) in [
        (setuptools, "", ""),
        (
            setuptools,
            "\n[tool.setuptools]\npackage-dir = { \"\" = \"src\" }\npy-modules = [\"entry\", \"helper\"]\n",
            "",
        ),
        (
            setuptools,
            "\n[tool.setuptools]\npackage-dir = { \"\" = \"src\" }\npy-modules = [\"entry\"]\n",
            LEFT_OUT,
        ),
        (
            setuptools,
            "\n[tool.setuptools]\npackages = [\"entry\"]\n",
            LEFT_OUT,
        ),
        (
            uv,
            "\n[tool.uv.build-backend]\nmodule-name = [\"entry\", \"helper\"]\n",
            "",
        ),
        (
            uv,
            "\n[tool.uv.build-backend]\nmodule-name = [\"entry\", \"helper\"]\nwheel-exclude = [\"helper.py\"]\n",
            LEFT_OUT,
        ),
        (uv, "", LEFT_OUT),
        // Another backend may leave out or rename what heki takes for package code.
        ("poetry.core.masonry.api", "", LEFT_OUT),
    ] {
        let pyproject = built(backend, settings);
        let p = project(
            "circular_imports_left_out",
            &[
                ("pyproject.toml", pyproject.as_str()),
                (
                    "src/entry.py",
                    "from helper import show\n\n\ndef run():\n    return show()\n",
                ),
                (
                    "src/helper.py",
                    "from entry import run\n\n\ndef show():\n    return run\n",
                ),
            ],
        );
        let expected = ["entry", "helper"].map(|name| format!("src/{name}.py:1 [{open}]"));
        assert_eq!(open_premises(&p), expected, "{backend}: {settings}");
    }
    // A subpackage that setuptools is given no name of is in no wheel.
    let settings = "\n[tool.setuptools]\npackages = [\"pkg\"]\n";
    let pyproject = built(setuptools, settings).replace("\"entry\"", "\"pkg\"");
    let cycle = [
        ("pyproject.toml", pyproject.as_str()),
        ("pkg/__init__.py", ""),
        ("pkg/sub/__init__.py", ""),
        (
            "pkg/sub/a.py",
            "from pkg.sub.b import helper_b\n\n\ndef helper_a():\n    return 1\n",
        ),
        (
            "pkg/sub/b.py",
            "def helper_b():\n    return 2\n\n\nfrom pkg.sub.a import helper_a\n",
        ),
    ];
    let p = project("circular_imports_left_out_package", &cycle);
    assert_eq!(open_premises(&p), [format!("pkg/sub/b.py:5 [{LEFT_OUT}]")]);
    p.write(
        "pyproject.toml",
        &pyproject.replace("[\"pkg\"]", "[\"pkg\", \"pkg.sub\"]"),
    );
    assert_eq!(open_premises(&p), ["pkg/sub/b.py:5 []"]);
}

/// `from pkg import settings` of a name the package's `__getattr__` returns loads no submodule,
/// so no chain reaches the import in `pkg/settings.py` that would fail while `pkg.client` loads.
/// A hook that raises for the name leaves the chain and the failure.
#[test]
fn a_hook_returning_the_name_leaves_no_chain_to_a_failing_import() {
    let serves = "def __getattr__(name):\n    if name == \"settings\":\n        return {}\n    raise AttributeError(name)\n";
    let p = project(
        "circular_imports_hook",
        &[
            ("pyproject.toml", PACKAGE_PYPROJECT),
            ("pkg/__init__.py", serves),
            ("pkg/client.py", "from pkg import settings\n\nDEBUG = 1\n"),
            ("pkg/settings.py", "from pkg.client import DEBUG\n"),
        ],
    );
    assert_eq!(reports(&p), Vec::<String>::new());
    p.write(
        "pkg/__init__.py",
        "def __getattr__(name):\n    raise AttributeError(name)\n",
    );
    assert_eq!(
        reports(&p),
        ["pkg/settings.py:1 [pkg.client.DEBUG] pkg.client"]
    );
}

/// A shape: what it is, its files, and what its one report leaves open.
type OpenShape<'a> = (&'a str, &'a [(&'a str, &'a str)], &'a [&'a str]);

/// The `shapes`, each with the files `common` to all, whose one report, at `place`, leaves open
/// something else than they say.
fn wrongly_open(common: &[(&str, &str)], place: &str, shapes: &[OpenShape<'_>]) -> Vec<String> {
    let mut wrong = Vec::new();
    for (shape, files, open) in shapes {
        let p = project("circular_imports_assumed", common);
        for (path, text) in *files {
            p.write(path, text);
        }
        let found = open_premises(&p);
        if found != [format!("{place} [{}]", open.join(", "))] {
            wrong.push(format!("{shape}: {found:?}"));
        }
    }
    wrong
}

/// A run is plain while each module it executes does nothing at its imports but load the one
/// module each names: anything else leaves the premise open in the module that does it, whether or
/// not it loads the cycle early. In most of these projects it does, by a way that no import of
/// the graph shows, and importing `pkg.a` first completes.
#[test]
fn a_step_that_is_no_plain_import_leaves_the_plain_run_open() {
    const THING: &str = "from pkg.other import thing\n";
    const HOOK: &str =
        "def __getattr__(name):\n    import pkg.b\n\n    raise AttributeError(name)\n";
    let common = [
        (
            "pyproject.toml",
            "[project]\nname = \"pkg\"\nversion = \"0\"\nrequires-python = \">=3.15\"\n",
        ),
        ("pkg/__init__.py", "import pkg.other\n"),
        ("pkg/other.py", "thing = 1\n"),
        ("pkg/a.py", "from pkg.b import ready\n\nx = 1\n"),
        ("pkg/b.py", "ready = 1\nfrom pkg.a import x\n"),
    ];
    let in_package = &["Plain run: run-not-plain (pkg)"][..];
    let in_other = &["Plain run: run-not-plain (pkg.other)"][..];
    let in_hooks = &["Plain run: run-not-plain (pkg.hooks)"][..];
    let in_a = &["Plain run: run-not-plain (pkg.a)"][..];
    let shapes: &[OpenShape<'_>] = &[
        ("plain imports", &[], &[]),
        (
            "plain imports in other forms, and a name written like one Python sets",
            &[
                (
                    "pkg/__init__.py",
                    "import json\nfrom os import path\nimport pkg.other as other\nfrom pkg.other import thing, __version__\n",
                ),
                ("pkg/other.py", "thing = 1\n__version__ = \"1\"\n"),
            ],
            &[],
        ),
        (
            "a star import of a list of submodules",
            &[
                ("pkg/__init__.py", "from pkg.plugins import *\n"),
                ("pkg/plugins/__init__.py", "__all__ = [\"first\"]\n"),
                ("pkg/plugins/first.py", "import pkg.b\n"),
            ],
            in_package,
        ),
        (
            "a star import of a library, which may bind a hook",
            &[("pkg/other.py", "from library import *\n")],
            in_other,
        ),
        (
            "an import by a constant name",
            &[(
                "pkg/__init__.py",
                "import importlib\n\nimportlib.import_module(\"pkg.other\")\n",
            )],
            in_package,
        ),
        (
            "an import in the arguments of one by name",
            &[(
                "pkg/__init__.py",
                "from importlib import import_module\n\nimport_module(\"pkg.a\", import_module(\"pkg.b\").__name__)\n",
            )],
            in_package,
        ),
        (
            "`__import__` with the submodules it takes",
            &[("pkg/__init__.py", "__import__(\"pkg\", fromlist=[\"b\"])\n")],
            in_package,
        ),
        (
            "a lazy import that a read in another module runs",
            &[
                ("pkg/__init__.py", "from pkg.other import thing\n"),
                ("pkg/other.py", "lazy import pkg.b as thing\n"),
            ],
            in_other,
        ),
        (
            "an import that may be lazy by a list heki does not read",
            &[(
                "pkg/other.py",
                "NAMES = [\"json\"]\n__lazy_modules__ = [n for n in NAMES]\nimport json\n",
            )],
            in_other,
        ),
        (
            "a hook that loads the cycle, for a name bound for type checkers",
            &[
                ("pkg/__init__.py", THING),
                (
                    "pkg/other.py",
                    &format!(
                        "from typing import TYPE_CHECKING\n\nif TYPE_CHECKING:\n    thing = 1\n\n\n{HOOK}"
                    ),
                ),
            ],
            in_other,
        ),
        (
            "a hook that Python asks for `__path__`, though the name is bound",
            &[
                ("pkg/__init__.py", THING),
                ("pkg/other.py", &format!("thing = 1\n\n\n{HOOK}")),
            ],
            in_other,
        ),
        (
            "a hook of another module",
            &[
                ("pkg/other.py", "from pkg.hooks import __getattr__\n"),
                ("pkg/hooks.py", HOOK),
            ],
            in_other,
        ),
        (
            "a hook another module stores",
            &[(
                "pkg/a.py",
                "import pkg.other\n\npkg.other.__getattr__ = str\nfrom pkg.b import ready\n\nx = 1\n",
            )],
            in_other,
        ),
        (
            "a package named otherwise for its relative imports",
            &[
                (
                    "pkg/a.py",
                    "__package__ = \"other\"\nfrom .b import ready\n\nx = 1\n",
                ),
                ("other/__init__.py", ""),
                ("other/b.py", "ready = 1\n"),
            ],
            in_a,
        ),
        (
            "a package named otherwise for the submodules taken from it",
            &[
                (
                    "pkg/__init__.py",
                    "__name__ = \"other\"\nfrom . import extra\n",
                ),
                ("pkg/extra.py", ""),
                ("other/__init__.py", ""),
                ("other/extra.py", "import pkg.b\n"),
            ],
            in_package,
        ),
        (
            "a name every module has, for a submodule",
            &[
                ("pkg/__init__.py", ""),
                (
                    "pkg/a.py",
                    "from pkg import __name__\nfrom pkg.b import ready\n\nx = 1\n",
                ),
                ("pkg/__name__.py", ""),
            ],
            in_a,
        ),
        (
            "such a name the package binds later",
            &[
                ("pkg/__init__.py", "import pkg.a\nfrom . import __doc__\n"),
                (
                    "pkg/a.py",
                    "from pkg import __doc__\nfrom pkg.b import ready\n\nx = 1\n",
                ),
                ("pkg/__doc__.py", ""),
            ],
            in_a,
        ),
        (
            "a name the package binds after a compiled module may have loaded under it",
            &[(
                "pkg/__init__.py",
                "from . import _speedups as impl\n\n_speedups = impl\n",
            )],
            in_package,
        ),
        (
            "a module whose name Python mangles in a class",
            &[
                (
                    "pkg/__init__.py",
                    "class C:\n    from .__warm import thing\n",
                ),
                ("pkg/__warm.py", "thing = 1\n"),
                ("pkg/_C__warm.py", "import pkg.b\n\nthing = 1\n"),
            ],
            in_package,
        ),
        (
            "a statement whose handler raises another exception",
            &[
                (
                    "pkg/a.py",
                    "try:\n    import pkg.b\nexcept RuntimeError:\n    pass\n\nx = 1\n",
                ),
                (
                    "pkg/b.py",
                    "try:\n    from pkg.a import x\nexcept ImportError as error:\n    raise RuntimeError from error\n",
                ),
            ],
            &["Plain run: run-not-plain (pkg.b)"],
        ),
        (
            "a statement whose handler tests what a call gives, which may raise",
            &[
                (
                    "pkg/a.py",
                    "try:\n    import pkg.b\nexcept StopIteration:\n    pass\n\nx = 1\n",
                ),
                (
                    "pkg/b.py",
                    "try:\n    from pkg.a import x\nexcept next(iter(())):\n    raise\n",
                ),
            ],
            &["Plain run: run-not-plain (pkg.b)"],
        ),
        (
            "an import of the chain whose second handler raises another exception",
            &[(
                "pkg/a.py",
                "try:\n    try:\n        import pkg.b\n    except ImportError:\n        raise\nexcept Exception:\n    raise SystemExit(1)\n\nx = 1\n",
            )],
            in_a,
        ),
        (
            "a statement whose `finally` body runs before the error goes on",
            &[
                ("pkg/a.py", "import pkg.b\n\nx = 1\n"),
                (
                    "pkg/b.py",
                    "try:\n    from pkg.a import x\nfinally:\n    ready = 1\n",
                ),
            ],
            &["Plain run: run-not-plain (pkg.b)"],
        ),
        (
            "handlers that raise the error again or never take it, and one off the chain",
            &[
                (
                    "pkg/other.py",
                    "try:\n    import json\nexcept ImportError:\n    raise RuntimeError\n\nthing = 1\n",
                ),
                (
                    "pkg/a.py",
                    "try:\n    import pkg.b\nexcept ValueError:\n    raise RuntimeError\n\nx = 1\n",
                ),
                (
                    "pkg/b.py",
                    "try:\n    from pkg.a import x\nexcept (OSError, ImportError):\n    raise\n",
                ),
            ],
            &[],
        ),
        (
            "names stored through `globals()`",
            &[(
                "pkg/other.py",
                "for key in (\"thing\",):\n    globals()[key] = {}\n",
            )],
            in_other,
        ),
        (
            "a module the project's files lack, taken with a handler",
            &[(
                "pkg/__init__.py",
                "try:\n    from pkg import _speedups\nexcept ImportError:\n    _speedups = None\n",
            )],
            in_package,
        ),
        (
            "a module that loads one that is not plain, on a branch",
            &[
                (
                    "pkg/__init__.py",
                    "import sys\n\nif sys.version_info:\n    import pkg.other\n",
                ),
                ("pkg/other.py", "import pkg.hooks\n"),
                (
                    "pkg/hooks.py",
                    "def __getattr__(name):\n    raise AttributeError(name)\n",
                ),
            ],
            in_hooks,
        ),
        (
            "a call that may run a function importing by name",
            &[
                (
                    "pkg/other.py",
                    "def load():\n    __import__(\"pkg\", fromlist=[\"b\"])\n",
                ),
                (
                    "pkg/a.py",
                    "from pkg.other import load\n\nload()\nfrom pkg.b import ready\n\nx = 1\n",
                ),
            ],
            in_a,
        ),
        (
            "such a function that no code calls before the import that fails",
            &[(
                "pkg/other.py",
                "def load():\n    __import__(\"pkg\", fromlist=[\"b\"])\n",
            )],
            &[],
        ),
        (
            "a step after the import a module is paused at",
            &[(
                "pkg/__init__.py",
                "import pkg.a\n\n__import__(\"pkg\", fromlist=[\"b\"])\n",
            )],
            &[],
        ),
    ];
    let wrong = wrongly_open(&common, "pkg/b.py:2", shapes);
    assert!(wrong.is_empty(), "{wrong:#?}");
    let decorated = project("circular_imports_decorated", &common);
    decorated
        .write(
            "pkg/__init__.py",
            "from pkg.load import warm\n\n\n@warm\ndef use():\n    return None\n",
        )
        .write(
            "pkg/load.py",
            "def warm(f):\n    import pkg.b\n\n    return f\n",
        );
    assert_eq!(open_premises(&decorated), Vec::<String>::new());
}

/// An import under a test spelled `TYPE_CHECKING` never runs. Under a test of the flag by another
/// name, which may hold something else by then, it may run: `pkg.b` then loads before `pkg.a`, and
/// importing `pkg.a` completes.
#[test]
fn an_import_under_another_name_of_the_type_checking_flag_may_run() {
    let common = [
        ("pyproject.toml", PACKAGE_PYPROJECT),
        ("pkg/a.py", "from pkg.b import ready\n\nx = 1\n"),
        ("pkg/b.py", "ready = 1\nfrom pkg.a import x\n"),
        ("pkg/other.py", ""),
    ];
    let in_package = &["Plain run: run-not-plain (pkg)"][..];
    let shapes: &[OpenShape<'_>] = &[
        (
            "the flag, and as an attribute",
            &[(
                "pkg/__init__.py",
                "import typing\nfrom typing import TYPE_CHECKING\n\nif TYPE_CHECKING:\n    import pkg.b\nif typing.TYPE_CHECKING:\n    import pkg.b\n",
            )],
            &[],
        ),
        (
            "a name bound again before a second pass of the loop",
            &[(
                "pkg/__init__.py",
                "from typing import TYPE_CHECKING as flag\n\nfor _ in (1, 2):\n    if flag:\n        import pkg.b\n    flag = True\n",
            )],
            in_package,
        ),
        (
            "a parameter of the name, in a function the package calls",
            &[(
                "pkg/__init__.py",
                "from typing import TYPE_CHECKING as flag\n\n\ndef warm(flag):\n    if flag:\n        import pkg.other\n\n\nwarm(True)\n",
            )],
            in_package,
        ),
    ];
    let wrong = wrongly_open(&common, "pkg/b.py:2", shapes);
    assert!(wrong.is_empty(), "{wrong:#?}");
    let loads_the_cycle = project("circular_imports_flag", &common);
    loads_the_cycle.write(
        "pkg/__init__.py",
        "from typing import TYPE_CHECKING as flag\n\n\ndef warm(flag):\n    if flag:\n        import pkg.b\n\n\nwarm(True)\n",
    );
    assert_eq!(open_premises(&loads_the_cycle), Vec::<String>::new());
}

/// A module the project's files lack below a directory of theirs without `__init__.py` is no
/// library: it may be a compiled one that loads `pkg.sub.b`, and importing `pkg.sub.a` completes.
#[test]
fn a_module_missing_below_a_namespace_package_leaves_the_plain_run_open() {
    let common = [
        ("pyproject.toml", PACKAGE_PYPROJECT),
        ("pkg/sub/a.py", "from pkg.sub.b import ready\n\nx = 1\n"),
        ("pkg/sub/b.py", "ready = 1\nfrom pkg.sub.a import x\n"),
    ];
    let in_sub = &["Plain run: run-not-plain (pkg.sub)"][..];
    let shapes: &[OpenShape<'_>] = &[
        (
            "a library",
            &[("pkg/sub/__init__.py", "from json import _speedups\n")],
            &[],
        ),
        (
            "taken from the directory",
            &[("pkg/sub/__init__.py", "from pkg import _speedups\n")],
            in_sub,
        ),
        (
            "named whole",
            &[("pkg/sub/__init__.py", "import pkg.vendor._speedups\n")],
            in_sub,
        ),
    ];
    let wrong = wrongly_open(&common, "pkg/sub/b.py:2", shapes);
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Two entries fail at one statement, `pkg.c` through a `json.py` the build leaves out: with
/// Python's `json` in its place, importing `pkg.c` completes. The chain shown is that of `pkg.a`,
/// which goes through package code alone.
#[test]
fn a_module_on_the_chain_of_a_later_entry_leaves_installed_names_open() {
    let p = project(
        "circular_imports_later_entry",
        &[
            (
                "pyproject.toml",
                "[build-system]\nrequires = [\"setuptools\"]\nbuild-backend = \"setuptools.build_meta\"\n\n[project]\nname = \"pkg\"\nversion = \"0\"\n\n[tool.setuptools]\npackages = [\"pkg\"]\n",
            ),
            ("pkg/__init__.py", ""),
            ("pkg/a.py", "import pkg.b\n\nx = 1\nimport pkg.c\n"),
            ("pkg/b.py", "from pkg.a import x\n"),
            ("pkg/c.py", "import json\nimport pkg.b\n"),
            ("json.py", "import pkg.c\nimport pkg.a\n"),
        ],
    );
    assert_eq!(
        open_premises(&p),
        ["pkg/b.py:1 [Installed names: not-package-code]"]
    );
    p.write("pkg/c.py", "import pkg.b\n");
    assert_eq!(open_premises(&p), ["pkg/b.py:1 []"]);
}

/// `from pkg import settings` in the chain takes the submodule only where nothing gives the
/// package another object of the name: `pkg.settings` is then not loaded, and `import
/// pkg.client` completes. A store on the package, wherever it is and also of `None`, leaves the
/// plain run open, and so do a binding of the name in the package, also by its own import of the
/// submodule, and a package without `__init__.py`, whose stores heki does not read.
/// `import pkg.settings`, which takes no attribute, stays plain.
#[test]
fn a_submodule_the_package_may_give_another_object_for_leaves_the_plain_run_open() {
    let common = [
        ("pyproject.toml", PACKAGE_PYPROJECT),
        ("pkg/__init__.py", ""),
        ("pkg/client.py", "from pkg import settings\n\nDEBUG = 1\n"),
        ("pkg/settings.py", "from pkg.client import DEBUG\n"),
    ];
    let in_client = &["Plain run: run-not-plain (pkg.client)"][..];
    let shapes: &[OpenShape<'_>] = &[
        ("a package that gives no name", &[], &[]),
        (
            "a name another module stores, for an import that takes no attribute",
            &[(
                "pkg/client.py",
                "import pkg\n\npkg.settings = None\nimport pkg.settings as settings\n\nDEBUG = 1\n",
            )],
            &[],
        ),
        (
            "a name another module stores",
            &[(
                "pkg/client.py",
                "import pkg\n\npkg.settings = {}\nfrom pkg import settings\n\nDEBUG = 1\n",
            )],
            in_client,
        ),
        (
            "a name another module binds to `None`",
            &[(
                "pkg/client.py",
                "import pkg\n\npkg.settings = None\nfrom pkg import settings\n\nDEBUG = 1\n",
            )],
            in_client,
        ),
        (
            "a name a function handed the package stores",
            &[
                (
                    "pkg/client.py",
                    "import pkg\nfrom pkg.stores import put\n\nput(pkg)\nfrom pkg import settings\n\nDEBUG = 1\n",
                ),
                (
                    "pkg/stores.py",
                    "def put(module):\n    module.settings = None\n",
                ),
            ],
            in_client,
        ),
        (
            "a name the package stores on itself",
            &[("pkg/__init__.py", "import pkg\n\npkg.settings = {}\n")],
            in_client,
        ),
        (
            "a name the package binds before the import of the submodule that binds it last",
            &[(
                "pkg/__init__.py",
                "settings = None\nimport pkg.client\nfrom pkg import settings\n",
            )],
            in_client,
        ),
        (
            "a name the package binds after an import of the submodule for type checkers only",
            &[(
                "pkg/__init__.py",
                "from typing import TYPE_CHECKING\n\nif TYPE_CHECKING:\n    import pkg.settings\nsettings = None\nimport pkg.client\nfrom pkg import settings\n",
            )],
            in_client,
        ),
        (
            "such a name in the package's own import",
            &[
                ("pkg/__init__.py", "extra = None\nfrom pkg import extra\n"),
                ("pkg/extra.py", ""),
            ],
            &["Plain run: run-not-plain (pkg)"],
        ),
        (
            "a submodule the package binds by its import alone, which heki does not tell apart",
            &[
                ("pkg/__init__.py", "from pkg import extra\n"),
                ("pkg/extra.py", ""),
            ],
            &["Plain run: run-not-plain (pkg)"],
        ),
        (
            "submodules the package loads by `import`",
            &[
                (
                    "pkg/__init__.py",
                    "import pkg.extra\nimport pkg.more as other\n",
                ),
                ("pkg/extra.py", ""),
                ("pkg/more.py", "from pkg import extra\n"),
            ],
            &[],
        ),
    ];
    let mut wrong = wrongly_open(&common, "pkg/settings.py:1", shapes);
    let namespace = project("circular_imports_namespace", &common);
    namespace.write(
        "pkg/deep/client.py",
        "from pkg.deep import settings\n\nDEBUG = 1\n",
    );
    namespace.write(
        "pkg/deep/settings.py",
        "from pkg.deep.client import DEBUG\n",
    );
    wrong.extend((open_premises(&namespace).into_iter()).filter(|report| {
        report != "pkg/settings.py:1 []"
            && report != "pkg/deep/settings.py:1 [Plain run: run-not-plain (pkg.deep.client)]"
    }));
    assert!(wrong.is_empty(), "{wrong:#?}");
    assert_eq!(open_premises(&namespace).len(), 2);
}

/// A directory without `__init__.py` is a module to Python, also one of data files alone, which
/// heki does not look for: a name taken from a package leaves "Not a submodule" open, with or
/// without the directory, and "Plain run", since a compiled submodule may have the name. One taken
/// from a module that is no package leaves neither open. A module that
/// binds `__path__`, which leaves "Plain run" and "No dynamic loading" open, may be one to the
/// import system.
#[test]
fn a_name_a_directory_may_have_leaves_not_a_submodule_open() {
    const MAY_BE_SUBMODULE: &[&str] = &[
        "Plain run: run-not-plain (pkg.a)",
        "Not a submodule: may-be-directory",
    ];
    let common = [
        ("pyproject.toml", PACKAGE_PYPROJECT),
        ("pkg/__init__.py", "import pkg.a\n\ndata = 42\n"),
        ("pkg/a.py", "from pkg import data\n"),
    ];
    let package: &[OpenShape<'_>] = &[
        ("no directory", &[], MAY_BE_SUBMODULE),
        (
            "a directory of modules",
            &[("pkg/data/table.py", "")],
            MAY_BE_SUBMODULE,
        ),
        (
            "a directory of data files",
            &[("pkg/data/table.json", "{}\n")],
            MAY_BE_SUBMODULE,
        ),
    ];
    let mut wrong = wrongly_open(&common, "pkg/a.py:1", package);
    let ring = [
        ("pyproject.toml", PACKAGE_PYPROJECT),
        ("pkg/__init__.py", ""),
        ("pkg/b.py", TIER_B),
        ("pkg/a/helper_a/table.json", "{}\n"),
    ];
    let with_path = format!("__path__ = []\n{TIER_A}");
    let module: &[OpenShape<'_>] = &[
        ("a module that is no package", &[("pkg/a.py", TIER_A)], &[]),
        (
            "a module that binds `__path__`",
            &[("pkg/a.py", &with_path)],
            &[
                "Plain run: run-not-plain (pkg.a)",
                "No dynamic loading: dynamic-loading",
            ],
        ),
    ];
    wrong.extend(wrongly_open(&ring, "pkg/b.py:5", module));
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// An application: a project without packaging metadata, its root marked by an empty
/// `heki.toml`, with `files`.
fn application(name: &str, files: &[(&str, &str)]) -> Project {
    let p = project(name, files);
    std::fs::remove_file(p.dir.join("pyproject.toml")).unwrap();
    p.write("heki.toml", "");
    p
}

/// In an application (no packaging metadata), heki's names are the ones a run gives the modules
/// when the project's own absolute imports name them: an absolute import of a module of the
/// package, from the directory heki names it from, anywhere in the project (relative imports in
/// the package then keep those names). The report stays heuristic ("Spelled names") when
/// nothing imports the package by an absolute name, when an import names a module by another
/// directory of its path (a script inside the package importing a neighbour by its short
/// name, or the package under the directory holding it), when a test module takes part, and,
/// as in a distribution, when code of the named modules may load modules dynamically. A
/// standard-library name, by-name imports of names no module path has, and dynamic loading in
/// a script nothing imports leave it exact.
#[test]
fn a_failure_in_an_application_is_exact_when_its_own_imports_name_the_modules() {
    const EXACT: &str = "pkg/b.py:5 []";
    const NOT_SPELLED: &str = "pkg/b.py:5 [Spelled names: not-spelled]";
    const REL_A: &str = "from .b import helper_b\n\n\ndef helper_a():\n    return 1\n";
    const REL_B: &str = "def helper_b():\n    return 2\n\n\nfrom .a import helper_a\n";
    // A shape: what it is, its files besides `pkg/__init__.py`, and the report it leaves.
    type Shape<'a> = (&'a str, &'a [(&'a str, &'a str)], &'a str);
    let shapes: &[Shape<'_>] = &[
        (
            "the cycle written by absolute names",
            &[("pkg/a.py", TIER_A), ("pkg/b.py", TIER_B)],
            EXACT,
        ),
        (
            "relative imports only",
            &[("pkg/a.py", REL_A), ("pkg/b.py", REL_B)],
            NOT_SPELLED,
        ),
        (
            "relative imports, the package imported by its name from a script",
            &[
                ("pkg/a.py", REL_A),
                ("pkg/b.py", REL_B),
                ("main.py", "from pkg import a\n"),
            ],
            EXACT,
        ),
        (
            "a script in the package importing a neighbour by its short name",
            &[
                ("pkg/a.py", TIER_A),
                ("pkg/b.py", TIER_B),
                ("pkg/run.py", "import b\n"),
            ],
            NOT_SPELLED,
        ),
        (
            "a standard-library name a module of the package has",
            &[
                ("pkg/a.py", TIER_A),
                ("pkg/b.py", &format!("import json\n{TIER_B}")),
                ("pkg/json.py", ""),
            ],
            "pkg/b.py:6 []",
        ),
        (
            "by-name imports in a script the run does not load",
            &[
                ("pkg/a.py", TIER_A),
                ("pkg/b.py", TIER_B),
                (
                    "tools/load.py",
                    "import importlib\nimport sys\n\nimportlib.import_module(sys.argv[1])\nimportlib.import_module(f\"plugins.{sys.argv[2]}\")\n",
                ),
            ],
            EXACT,
        ),
        (
            "dynamic loading in a module of the package",
            &[
                ("pkg/a.py", TIER_A),
                ("pkg/b.py", TIER_B),
                (
                    "pkg/registry.py",
                    "import sys\n\n\ndef register(name, module):\n    sys.modules[name] = module\n",
                ),
            ],
            "pkg/b.py:5 [No dynamic loading: dynamic-loading]",
        ),
        (
            "dynamic loading in a script nothing imports",
            &[
                ("pkg/a.py", TIER_A),
                ("pkg/b.py", TIER_B),
                ("manage.py", "import sys\n\nsys.path.insert(0, \"lib\")\n"),
            ],
            EXACT,
        ),
    ];
    let mut wrong = Vec::new();
    for (shape, files, expected) in shapes {
        let p = application("circular_imports_application", &[("pkg/__init__.py", "")]);
        for (path, text) in *files {
            p.write(path, text);
        }
        let found = open_premises(&p);
        if found != [*expected] {
            wrong.push(format!("{shape}: {found:?}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

const TWO_ROOTS: &str = "src = [\"a\", \"b\"]\n";
const APP: &str = "from work import go\n\nX = 1\n";
const WORK: &str = "from app import X\n\n\ndef go() -> None:\n    print(X)\n";
const QUIET: &str = "def go() -> None:\n    pass\n";

/// Whether `import module` completes in CPython with the directories `roots` of `p` on its path.
fn imports(p: &Project, roots: [&str; 2], module: &str) -> bool {
    let path = std::env::join_paths(roots.map(|root| p.dir.join(root))).unwrap();
    let out = std::process::Command::new(common::python())
        .args(["-B", "-c", &format!("import {module}")])
        .env("PYTHONPATH", path)
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success() || err.contains("partially initialized module"),
        "{err}"
    );
    out.status.success()
}

/// `work` is a module of two source roots, and Python takes the one its path names first: with
/// the order of `src`, no import fails. The failure of the other order is no exact report, and
/// does not fail a run.
#[test]
fn a_module_of_two_source_roots_leaves_the_plain_run_open() {
    let files = [("a/app.py", APP), ("a/work.py", QUIET), ("b/work.py", WORK)];
    let p = application("circular_imports_two_roots", &files);
    p.write("heki.toml", TWO_ROOTS);
    for module in ["app", "work"] {
        assert!(imports(&p, ["a", "b"], module), "{module}");
        assert!(!imports(&p, ["b", "a"], module), "{module}");
    }
    assert_eq!(
        open_premises(&p),
        [
            "a/app.py:1 [Plain run: shared-module-name (work)]",
            "b/work.py:1 [Plain run: shared-module-name (work)]"
        ]
    );
    let (code, out, _) = p.heki(&["check"]);
    assert_eq!((code, out.as_str()), (0, ""));
}

/// The premise is open for each module a run executes or loads, and only for these: a name two
/// source roots have elsewhere in the project, or two files of one root, changes no run.
#[test]
fn only_a_run_through_a_module_of_two_source_roots_leaves_its_premise_open() {
    type Files = Vec<(&'static str, &'static str)>;
    const SHARED: &[&str] = &["Plain run: shared-module-name (work)"];
    let common = [("heki.toml", TWO_ROOTS), ("a/pkg/__init__.py", "")];
    let ring = |a: &'static str| [("a/pkg/a.py", a), ("a/pkg/b.py", TIER_B)];
    let through = "import work\nfrom pkg.b import helper_b\n\n\ndef helper_a():\n    return 1\n";
    let behind = "import behind\nfrom pkg.b import helper_b\n\n\ndef helper_a():\n    return 1\n";
    let called = "from behind import load\n\nload()\nfrom pkg.b import helper_b\n\n\ndef helper_a():\n    return 1\n";
    let shapes: &[(&str, Files, &[&str])] = &[
        (
            "a shared name the run does not load",
            [
                &ring(TIER_A)[..],
                &[
                    ("a/work.py", QUIET),
                    ("b/work.py", QUIET),
                    ("a/main.py", "import work\n"),
                ],
            ]
            .concat(),
            &[],
        ),
        (
            "a module the run loads",
            [
                &ring(through)[..],
                &[("a/work.py", QUIET), ("b/work.py", QUIET)],
            ]
            .concat(),
            SHARED,
        ),
        (
            "a module whose other file does not parse",
            [
                &ring(through)[..],
                &[("a/work.py", "def go(:\n"), ("b/work.py", QUIET)],
            ]
            .concat(),
            SHARED,
        ),
        (
            "a module that one of them loads",
            [
                &ring(behind)[..],
                &[
                    ("a/behind.py", "import work\n"),
                    ("a/work.py", QUIET),
                    ("b/work.py", QUIET),
                ],
            ]
            .concat(),
            SHARED,
        ),
        (
            "a module that a function the run may call loads",
            [
                &ring(called)[..],
                &[
                    ("a/behind.py", "def load():\n    import work\n"),
                    ("a/work.py", QUIET),
                    ("b/work.py", QUIET),
                ],
            ]
            .concat(),
            &["Plain run: run-not-plain (pkg.a)"],
        ),
        (
            "a package above the modules of the cycle",
            [&ring(TIER_A)[..], &[("b/pkg/__init__.py", "")]].concat(),
            &["Plain run: shared-module-name (pkg)"],
        ),
        (
            "a module beside its package in one root",
            [
                &ring(through)[..],
                &[("a/work.py", WORK), ("a/work/__init__.py", QUIET)],
            ]
            .concat(),
            &[],
        ),
        (
            "a stub in the other root",
            [
                &ring(through)[..],
                &[("a/work.py", QUIET), ("b/work.pyi", QUIET)],
            ]
            .concat(),
            &[],
        ),
    ];
    let mut wrong = Vec::new();
    for (shape, files, open) in shapes {
        let p = application("circular_imports_shared_names", &common);
        for (path, text) in common.iter().chain(files) {
            p.write(path, text);
        }
        let found = open_premises(&p);
        if found != [format!("a/pkg/b.py:5 [{}]", open.join(", "))] {
            wrong.push(format!("{shape}: {found:?}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// In a project root that is a package, an import by the root's own name loads the module under
/// that longer name, a second copy beside the one a bare name loads: the cycle the two names
/// close does not fail for certain. The same cycle by bare names does.
#[test]
fn an_import_by_the_name_of_a_root_package_leaves_spelled_names_open() {
    let p = application(
        "circular_imports_root_package",
        &[
            ("__init__.py", ""),
            (
                "a.py",
                "from b import helper_b\n\n\ndef helper_a():\n    return 1\n",
            ),
            (
                "b.py",
                "def helper_b():\n    return 2\n\n\nfrom a import helper_a\n",
            ),
        ],
    );
    assert_eq!(open_premises(&p), ["b.py:5 []"]);
    let own = p.dir.file_name().unwrap().to_str().unwrap();
    p.write(
        "b.py",
        &format!("def helper_b():\n    return 2\n\n\nfrom {own}.a import helper_a\n"),
    );
    assert_eq!(open_premises(&p), ["b.py:5 [Spelled names: not-spelled]"]);
}

/// The package under the directory holding it is a second name of its files, and a test
/// module of the failure may get a name from the test runner: both leave "Spelled names" open.
/// Two shapes of applications whose modules fail when one is imported first, written by
/// absolute names through nested packages, leave it established: a package whose `__init__`
/// imports a module that imports back into a module importing below the package, and two packages
/// whose `__init__` files import their classes by relative names while the classes import each
/// other (either package imported first fails, one at a name of the other package, which may
/// have a directory of that name).
#[test]
fn application_names_a_run_may_change_leave_their_premise_open() {
    let nested = application(
        "circular_imports_application_nested",
        &[
            ("lib/__init__.py", ""),
            ("lib/pkg/__init__.py", ""),
            (
                "lib/pkg/a.py",
                "from lib.pkg.b import helper_b\n\n\ndef helper_a():\n    return 1\n",
            ),
            (
                "lib/pkg/b.py",
                "def helper_b():\n    return 2\n\n\nfrom lib.pkg.a import helper_a\n",
            ),
        ],
    );
    assert_eq!(open_premises(&nested), ["lib/pkg/b.py:5 []"]);
    nested.write("tools/report.py", "from pkg.a import helper_a\n");
    assert_eq!(
        open_premises(&nested),
        ["lib/pkg/b.py:5 [Spelled names: not-spelled]"]
    );
    let tests = application(
        "circular_imports_application_tests",
        &[
            ("tests/__init__.py", ""),
            (
                "tests/a.py",
                "from tests.b import helper_b\n\n\ndef helper_a():\n    return 1\n",
            ),
            (
                "tests/b.py",
                "def helper_b():\n    return 2\n\n\nfrom tests.a import helper_a\n",
            ),
        ],
    );
    assert_eq!(
        open_premises(&tests),
        ["tests/b.py:5 [Spelled names: test-module]"]
    );
    // The package's `__init__` imports every router, a router imports a use case, and the use
    // case imports a repository below the package: importing the use case first enters the
    // package's `__init__` while the use case has bound nothing.
    let routers = application(
        "circular_imports_application_routers",
        &[
            ("app/__init__.py", ""),
            (
                "app/modules/__init__.py",
                "from app.modules.category import router\n",
            ),
            ("app/modules/category/__init__.py", ""),
            (
                "app/modules/category/router.py",
                "from app.application.create_category import create\n",
            ),
            (
                "app/modules/category/repository.py",
                "class Repository:\n    pass\n",
            ),
            ("app/application/__init__.py", ""),
            (
                "app/application/create_category.py",
                "from app.modules.category.repository import Repository\n\n\ndef create():\n    return Repository()\n",
            ),
            ("app/main.py", "from app import modules\n"),
        ],
    );
    assert_eq!(
        open_premises(&routers),
        ["app/modules/category/router.py:1 []"]
    );
    let models = application(
        "circular_imports_application_models",
        &[
            ("src/__init__.py", ""),
            ("src/models/__init__.py", ""),
            (
                "src/models/projects/__init__.py",
                "from .project import Project\n",
            ),
            (
                "src/models/projects/project.py",
                "from src.models.processing.lifecycle import advance\n\n\nclass Project:\n    pass\n",
            ),
            (
                "src/models/processing/__init__.py",
                "from .lifecycle import advance\n",
            ),
            (
                "src/models/processing/lifecycle.py",
                "from src.models.projects import Project\n\n\ndef advance(p: Project):\n    return p\n",
            ),
        ],
    );
    assert_eq!(
        open_premises(&models),
        [
            "src/models/processing/lifecycle.py:1 [Plain run: run-not-plain (src.models.processing.lifecycle), Not a submodule: may-be-directory]",
            "src/models/projects/project.py:1 [Plain run: run-not-plain (src.models.processing.lifecycle)]"
        ]
    );
}

/// A module below the package that the project's files lack, imported before the failing
/// statement, may be a compiled extension (`pkg/_speedups.pyx` built to a `.so`) that loads
/// `pkg.b` first, and importing `pkg.a` then works. The run that imports it is not plain, in each
/// form that may: from the package or a module the run loads, handled or not, by a name built
/// under a package, and from a function called before the cycle's import. The same import of
/// a module the package has, one after the failing statement, one after the import that fails
/// (in the package, or in a module it imports first), and one in a module the run never loads
/// leave the claim exact. A stub of the module stops the run, as for any module heki has no
/// import facts of.
#[test]
fn a_module_the_project_files_lack_leaves_its_premise_open() {
    const PACKAGE: &str = "pkg/b.py:5 [Plain run: run-not-plain (pkg)]";
    const A: &str = "pkg/b.py:5 [Plain run: run-not-plain (pkg.a)]";
    const EXACT: &str = "pkg/b.py:5 []";
    let a_after = |prefix: &str| format!("{prefix}\n{TIER_A}");
    // A shape: what it is, the files it adds to the package, and the report it leaves.
    type Shape<'a> = (&'a str, &'a [(&'a str, &'a str)], &'a str);
    let shapes: &[Shape<'_>] = &[
        (
            "the package importing a compiled module",
            &[
                ("pkg/__init__.py", "from pkg import _speedups\n"),
                ("pkg/_speedups.pyx", "import pkg.b\n\nFAST = 1\n"),
            ],
            PACKAGE,
        ),
        (
            "the package importing it with a fallback",
            &[(
                "pkg/__init__.py",
                "try:\n    from pkg import _speedups\nexcept ImportError:\n    _speedups = None\n",
            )],
            PACKAGE,
        ),
        (
            "a module of the cycle importing it relatively",
            &[("pkg/a.py", &a_after("from . import _speedups"))],
            A,
        ),
        (
            "a name of it imported with a handler",
            &[(
                "pkg/a.py",
                &a_after(
                    "try:\n    from pkg._speedups import fast\nexcept ImportError:\n    fast = None",
                ),
            )],
            A,
        ),
        (
            "a module named by text built under a package",
            &[
                (
                    "pkg/a.py",
                    &a_after(
                        "import importlib\nimport os\n\nimportlib.import_module(f\"pkg.plugins.{os.environ['P']}\")",
                    ),
                ),
                ("pkg/plugins/__init__.py", ""),
                ("pkg/plugins/x.py", "X = 1\n"),
            ],
            A,
        ),
        (
            "a function importing it, called before the cycle's import",
            &[
                ("pkg/accel.py", "def load():\n    import pkg._speedups\n"),
                ("pkg/a.py", &a_after("from pkg.accel import load\n\nload()")),
            ],
            A,
        ),
        (
            "the package importing it before the cycle's import",
            &[(
                "pkg/__init__.py",
                "from pkg import _speedups\nimport pkg.a\n",
            )],
            PACKAGE,
        ),
        (
            "a module the package has",
            &[
                ("pkg/__init__.py", "import pkg._speedups\n"),
                ("pkg/_speedups.py", "FAST = 1\n"),
            ],
            EXACT,
        ),
        (
            "the package importing it after the cycle's import, which fails first",
            &[(
                "pkg/__init__.py",
                "import pkg.a\nfrom pkg import _speedups\n",
            )],
            EXACT,
        ),
        (
            "a module the package imports first importing it after the cycle's import",
            &[
                ("pkg/__init__.py", "import pkg.api\n"),
                ("pkg/api.py", "import pkg.a\nfrom pkg import _speedups\n"),
            ],
            EXACT,
        ),
        (
            "an import of it after the failing statement",
            &[(
                "pkg/b.py",
                &format!(
                    "{TIER_B}\ntry:\n    from pkg import _speedups\nexcept ImportError:\n    pass\n"
                ),
            )],
            EXACT,
        ),
        (
            "an import of it in a module the run does not load",
            &[("pkg/other.py", "from pkg import _speedups\n")],
            EXACT,
        ),
    ];
    let mut wrong = Vec::new();
    for (shape, extra, expected) in shapes {
        let found = open_premises(&tier_project(extra));
        if found != [*expected] {
            wrong.push(format!("{shape}: {found:?}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    let stub = tier_project(&[
        ("pkg/__init__.py", "from pkg import _speedups\n"),
        ("pkg/_speedups.pyi", "FAST: int\n"),
    ]);
    assert!(open_premises(&stub).is_empty());
}

/// Code of the package, or of a module it may import, that may change what imports find leaves
/// "No dynamic loading" open, written in any module and in any form: a table of the import
/// system changed, or handed to code heki does not follow (an argument, an alias the module
/// binds, a default, a class attribute, `sys` itself), the import function replaced, a loader
/// called or handed on, or code run by `exec`. Reads of the tables, a copy of one changed, by-name imports heki
/// follows, and such code in a test module the package never imports, or imports only for type
/// checking, leave the claim exact.
#[test]
fn dynamic_loading_the_package_may_run_leaves_its_premise_open() {
    const OPEN: &str = "pkg/b.py:5 [No dynamic loading: dynamic-loading]";
    const NOT_PLAIN: &str =
        "pkg/b.py:5 [Plain run: run-not-plain (pkg), No dynamic loading: dynamic-loading]";
    const EXACT: &str = "pkg/b.py:5 []";
    // A shape: what it is, the files it adds to the package, and the report it leaves.
    type Shape<'a> = (&'a str, &'a [(&'a str, &'a str)], &'a str);
    let shapes: &[Shape<'_>] = &[
        (
            "an entry stored in a function of another module",
            &[(
                "pkg/registry.py",
                "import sys\n\n\ndef register(name, module):\n    sys.modules[name] = module\n",
            )],
            OPEN,
        ),
        (
            "an entry deleted",
            &[(
                "pkg/registry.py",
                "import sys\n\n\ndef forget(name):\n    del sys.modules[name]\n",
            )],
            OPEN,
        ),
        (
            "a method that changes it",
            &[(
                "pkg/registry.py",
                "import sys\n\n\ndef add(name, module):\n    sys.modules.setdefault(name, module)\n",
            )],
            OPEN,
        ),
        (
            "an update through the name imported from `sys`",
            &[(
                "pkg/registry.py",
                "from sys import modules\n\n\ndef add(table):\n    modules.update(table)\n",
            )],
            OPEN,
        ),
        (
            "an entry stored through another name",
            &[(
                "pkg/registry.py",
                "import sys\n\n\ndef add(name, module):\n    table = sys.modules\n    table[name] = module\n",
            )],
            OPEN,
        ),
        (
            "a patch of it",
            &[(
                "pkg/registry.py",
                "import sys\nfrom unittest import mock\n\n\ndef stubbed():\n    return mock.patch.dict(sys.modules, {\"pkg.a\": None})\n",
            )],
            OPEN,
        ),
        (
            "a patch of it by its dotted name",
            &[(
                "pkg/registry.py",
                "from unittest import mock\n\n\ndef stubbed():\n    return mock.patch.dict(\"sys.modules\", {\"pkg.a\": None})\n",
            )],
            OPEN,
        ),
        (
            "the table replaced",
            &[(
                "pkg/registry.py",
                "import sys\n\n\ndef reset():\n    sys.modules = {}\n",
            )],
            OPEN,
        ),
        (
            "a patch of it decorating a function",
            &[(
                "pkg/registry.py",
                "from unittest.mock import patch\n\n\n@patch.dict(\"sys.modules\", {\"pkg.a\": None})\ndef stubbed():\n    pass\n",
            )],
            OPEN,
        ),
        (
            "a patch of it by its holder decorating a function",
            &[(
                "pkg/registry.py",
                "import sys\nfrom unittest import mock\n\n\n@mock.patch.object(sys, \"modules\", {})\ndef stubbed():\n    pass\n",
            )],
            OPEN,
        ),
        (
            "an attribute of `sys` heki cannot name stored",
            &[(
                "pkg/registry.py",
                "import sys\n\n\ndef replace(name, value):\n    setattr(sys, name, value)\n",
            )],
            OPEN,
        ),
        (
            "a class set on a module by a name heki cannot read",
            &[(
                "pkg/registry.py",
                "import pkg\n\n\ndef retype(name, cls):\n    setattr(pkg, name, cls)\n",
            )],
            NOT_PLAIN,
        ),
        (
            "the namespace of `sys` cleared",
            &[(
                "pkg/registry.py",
                "import sys\n\n\ndef reset():\n    sys.__dict__.clear()\n",
            )],
            OPEN,
        ),
        (
            "the parent package of a missing module, run by its import",
            &[
                (
                    "pkg/probe.py",
                    "def probe():\n    try:\n        import tests.missing\n    except ModuleNotFoundError:\n        pass\n",
                ),
                (
                    "tests/__init__.py",
                    "import sys\n\nsys.modules[\"pkg.a\"] = None\n",
                ),
            ],
            OPEN,
        ),
        (
            "a module given another class",
            &[(
                "pkg/lazy.py",
                "import sys\nimport types\n\n\nclass Lazy(types.ModuleType):\n    pass\n\n\nsys.modules[__name__].__class__ = Lazy\n",
            )],
            OPEN,
        ),
        (
            "a module reloaded",
            &[(
                "pkg/reload.py",
                "import importlib\n\n\ndef again(module):\n    return importlib.reload(module)\n",
            )],
            OPEN,
        ),
        (
            "a module loaded from a file path",
            &[(
                "pkg/plugins.py",
                "from importlib import util\n\n\ndef load(path):\n    spec = util.spec_from_file_location(\"plugin\", path)\n    module = util.module_from_spec(spec)\n    spec.loader.exec_module(module)\n    return module\n",
            )],
            OPEN,
        ),
        (
            "a test module a function of the package imports",
            &[
                (
                    "pkg/debug.py",
                    "def stub():\n    from tests import stubs\n\n    return stubs\n",
                ),
                ("tests/__init__.py", ""),
                (
                    "tests/stubs.py",
                    "import sys\n\nsys.modules[\"pkg.a\"] = None\n",
                ),
            ],
            OPEN,
        ),
        (
            "a by-name import of a name heki cannot read, with a test module changing it",
            &[
                (
                    "pkg/debug.py",
                    "import importlib\n\n\ndef load(name):\n    return importlib.import_module(name)\n",
                ),
                ("tests/__init__.py", ""),
                (
                    "tests/stubs.py",
                    "import sys\n\nsys.modules[\"pkg.a\"] = None\n",
                ),
            ],
            OPEN,
        ),
        (
            "a test module the package never imports",
            &[
                ("tests/__init__.py", ""),
                (
                    "tests/stubs.py",
                    "import sys\n\nsys.modules[\"pkg.a\"] = None\n",
                ),
            ],
            EXACT,
        ),
        (
            "another attribute of `sys` replaced, and a decorator patching another table",
            &[(
                "pkg/registry.py",
                "import sys\nfrom unittest.mock import patch\n\n\ndef reset():\n    sys.argv = []\n\n\n@patch.dict(\"os.environ\", {\"PKG\": \"1\"})\ndef stubbed():\n    pass\n",
            )],
            EXACT,
        ),
        (
            "a test module the package imports lazily only for type checking",
            &[
                (
                    "pkg/probe.py",
                    "from typing import TYPE_CHECKING\n\nif TYPE_CHECKING:\n    lazy import tests.stubs\n",
                ),
                ("tests/__init__.py", ""),
                (
                    "tests/stubs.py",
                    "import sys\n\nsys.modules[\"pkg.a\"] = None\n",
                ),
            ],
            EXACT,
        ),
        (
            "a test module the package imports only for type checking",
            &[
                (
                    "pkg/probe.py",
                    "from typing import TYPE_CHECKING\n\nif TYPE_CHECKING:\n    import tests.stubs\n",
                ),
                ("tests/__init__.py", ""),
                (
                    "tests/stubs.py",
                    "import sys\n\nsys.modules[\"pkg.a\"] = None\n",
                ),
            ],
            EXACT,
        ),
        (
            "an entry stored by a helper the table is handed to",
            &[(
                "pkg/registry.py",
                "import sys\n\n\ndef _store(table, name, module):\n    table[name] = module\n\n\ndef register(name, module):\n    _store(sys.modules, name, module)\n",
            )],
            OPEN,
        ),
        (
            "an entry stored through an alias the module binds",
            &[(
                "pkg/registry.py",
                "import sys\n\nMODULES = sys.modules\n\n\ndef register(name, module):\n    MODULES[name] = module\n",
            )],
            OPEN,
        ),
        (
            "an entry stored through a default argument",
            &[(
                "pkg/registry.py",
                "import sys\n\n\ndef register(name, module, table=sys.modules):\n    table[name] = module\n",
            )],
            OPEN,
        ),
        (
            "an entry stored through a class attribute",
            &[(
                "pkg/registry.py",
                "import sys\n\n\nclass Registry:\n    table = sys.modules\n\n    def add(self, name, module):\n        self.table[name] = module\n",
            )],
            OPEN,
        ),
        (
            "`sys` handed to a helper storing an entry",
            &[(
                "pkg/registry.py",
                "import sys\n\n\ndef _install(system, name, module):\n    system.modules[name] = module\n\n\ndef register(name, module):\n    _install(sys, name, module)\n",
            )],
            OPEN,
        ),
        (
            "a finder put first on the meta path",
            &[(
                "pkg/registry.py",
                "import sys\n\n\nclass Finder:\n    pass\n\n\nsys.meta_path.insert(0, Finder())\n",
            )],
            OPEN,
        ),
        (
            "a directory put first on the path",
            &[(
                "pkg/registry.py",
                "import os\nimport sys\n\nsys.path.insert(0, os.path.dirname(__file__))\n",
            )],
            OPEN,
        ),
        (
            "the import function replaced",
            &[(
                "pkg/registry.py",
                "import builtins\n\n_original = builtins.__import__\n\n\ndef _traced(*args, **kwargs):\n    return _original(*args, **kwargs)\n\n\nbuiltins.__import__ = _traced\n",
            )],
            OPEN,
        ),
        (
            "a loader handed on",
            &[(
                "pkg/registry.py",
                "import importlib\n\n\ndef reload_all(modules):\n    return list(map(importlib.reload, modules))\n",
            )],
            OPEN,
        ),
        (
            "the import function replaced through the module `sys.modules` holds",
            &[(
                "pkg/registry.py",
                "import sys\n\n\ndef replace(importer):\n    sys.modules[\"builtins\"].__import__ = importer\n",
            )],
            OPEN,
        ),
        (
            "a package extending its search path",
            &[(
                "pkg/extra.py",
                "import pkgutil\n\n__path__ = pkgutil.extend_path(__path__, __name__)\n",
            )],
            OPEN,
        ),
        (
            "a package path appended to",
            &[(
                "pkg/extra.py",
                "def add(pkg, directory):\n    pkg.__path__.append(directory)\n",
            )],
            OPEN,
        ),
        (
            "the same list, on the package's spec",
            &[(
                "pkg/extra.py",
                "def add(directory):\n    __spec__.submodule_search_locations.append(directory)\n",
            )],
            OPEN,
        ),
        (
            "a copy of sys.modules whose module is replaced",
            &[(
                "pkg/registry.py",
                "import sys\n\n\ndef patch(replacement):\n    copied = dict(sys.modules)\n    copied[\"builtins\"].__import__ = replacement\n",
            )],
            OPEN,
        ),
        (
            "a method copy of sys.modules whose module is replaced",
            &[(
                "pkg/registry.py",
                "import sys\n\n\ndef patch(replacement):\n    sys.modules.copy()[\"builtins\"].__import__ = replacement\n",
            )],
            OPEN,
        ),
        (
            "a comprehension copy of sys.modules whose module is replaced",
            &[(
                "pkg/registry.py",
                "import sys\n\n\ndef patch(replacement):\n    copied = {k: v for k, v in sys.modules.items()}\n    copied[\"builtins\"].__import__ = replacement\n",
            )],
            OPEN,
        ),
        (
            "a module taken by the dunder lookup and replaced",
            &[(
                "pkg/registry.py",
                "import sys\n\n\ndef patch(replacement):\n    sys.modules.__getitem__(\"builtins\").__import__ = replacement\n",
            )],
            OPEN,
        ),
        (
            "a package path set by name",
            &[(
                "pkg/hooks.py",
                "def redirect(package, directory):\n    setattr(package, \"__path__\", [directory])\n",
            )],
            OPEN,
        ),
        (
            "a merge of sys.modules whose module is replaced",
            &[(
                "pkg/registry.py",
                "import sys\n\n\ndef patch(replacement):\n    copied = sys.modules | {}\n    copied[\"builtins\"].__import__ = replacement\n",
            )],
            OPEN,
        ),
        (
            "a copy of sys.modules returned",
            &[(
                "pkg/registry.py",
                "import sys\n\n\ndef snapshot():\n    return dict(sys.modules)\n",
            )],
            OPEN,
        ),
        (
            "a copy of sys.modules kept in a global",
            &[(
                "pkg/registry.py",
                "import sys\n\nSAVED = sys.modules.copy()\n",
            )],
            OPEN,
        ),
        (
            "a module looked up among the values of sys.modules",
            &[(
                "pkg/registry.py",
                "import sys\n\n\ndef loaded(module):\n    return module in sys.modules.values()\n",
            )],
            EXACT,
        ),
        (
            "a package path stored through the namespace of the package",
            &[(
                "pkg/hooks.py",
                "import pkg\n\n\ndef redirect(directory):\n    pkg.__dict__[\"__path__\"] = [directory]\n",
            )],
            NOT_PLAIN,
        ),
        (
            "a package path patched by a decorator",
            &[(
                "pkg/hooks.py",
                "from unittest import mock\n\n\n@mock.patch(\"pkg.__path__\", [])\ndef run():\n    pass\n",
            )],
            NOT_PLAIN,
        ),
        (
            "a package path patched in a call",
            &[(
                "pkg/hooks.py",
                "from unittest import mock\n\nimport pkg\n\n\ndef run(directory):\n    with mock.patch.object(pkg, \"__path__\", [directory]):\n        pass\n",
            )],
            NOT_PLAIN,
        ),
        (
            "a class attribute patched by a decorator",
            &[(
                "pkg/hooks.py",
                "from unittest import mock\n\n\nclass Thing:\n    size = 1\n\n\n@mock.patch(\"pkg.hooks.Thing.size\", 2)\ndef run():\n    pass\n",
            )],
            EXACT,
        ),
        (
            "a search path joined into a new list",
            &[(
                "pkg/registry.py",
                "import sys\n\n\ndef paths(extra):\n    return sys.path + [extra]\n",
            )],
            EXACT,
        ),
        (
            "sys.modules handed to a callable instance",
            &[(
                "pkg/registry.py",
                "import sys\n\n\nclass Hook:\n    def __call__(self, table):\n        return table\n\n\ndef run():\n    hook = Hook()\n    return hook(sys.modules)\n",
            )],
            OPEN,
        ),
        (
            "a copy of sys.modules only read",
            &[(
                "pkg/registry.py",
                "import sys\n\n\ndef names():\n    copied = dict(sys.modules)\n    return len(copied), copied.get(\"os\") is None, [name for name in list(sys.modules)]\n",
            )],
            EXACT,
        ),
        (
            "a package path only read",
            &[(
                "pkg/extra.py",
                "def first(pkg):\n    return pkg.__path__[0], len(__path__)\n",
            )],
            EXACT,
        ),
        (
            "code run by `exec`",
            &[(
                "pkg/registry.py",
                "def install(source):\n    exec(source)\n",
            )],
            OPEN,
        ),
        (
            "reads of every table, an alias read, and attributes of `sys`",
            &[(
                "pkg/registry.py",
                "import sys\n\n\ndef loaded(prefix):\n    modules = sys.modules\n    names = [name for name in sys.modules if name.startswith(prefix)]\n    first = sys.path[0] if sys.path else None\n    finders = len(sys.meta_path) + len(sys.path_hooks)\n    frozen = getattr(sys, \"frozen\", False) or hasattr(sys, \"ps1\")\n    kind = type(sys), sys.modules[\"os\"]\n    sys.argv = []\n    return modules.get(prefix), names, first, finders, frozen, kind, \"pkg\" not in sys.modules\n",
            )],
            EXACT,
        ),
        (
            "reads of it",
            &[(
                "pkg/registry.py",
                "import sys\n\n\ndef find(name):\n    if name in sys.modules:\n        return sys.modules[name]\n    return sys.modules.get(name)\n",
            )],
            EXACT,
        ),
        (
            "a copy of it changed",
            &[(
                "pkg/registry.py",
                "import sys\n\n\ndef snapshot(name, module):\n    table = dict(sys.modules)\n    table[name] = module\n    del table[\"os\"]\n    table.update(extra=module)\n    return len(table)\n",
            )],
            EXACT,
        ),
        (
            "a by-name import heki follows, and the distribution's version",
            &[(
                "pkg/version.py",
                "import importlib\nimport importlib.metadata\n\nVERSION = importlib.metadata.version(\"pkg\")\n\n\ndef a():\n    return importlib.import_module(\"pkg.a\")\n",
            )],
            EXACT,
        ),
    ];
    let mut wrong = Vec::new();
    for (shape, extra, expected) in shapes {
        let found = open_premises(&tier_project(extra));
        if found != [*expected] {
            wrong.push(format!("{shape}: {found:?}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

const OPEN_DYNAMIC: &str = "pkg/b.py:5 [No dynamic loading: dynamic-loading]";
const EXACT_TIER: &str = "pkg/b.py:5 []";

/// PEP 810 lazy imports in each form the code can take, checked on CPython 3.15. The import
/// `pkg.a` pauses at made `lazy`, or listed in its `__lazy_modules__` for a target of 3.15, is no
/// import of the chain, and the report goes. So does one listed for an older target: Python
/// before 3.15 ignores the list, but the code may also run on 3.15. Every import of the package switched to a lazy one
/// (`sys.set_lazy_imports("all")`) or a filter deciding which are, called or handed on by the
/// package in any spelling, leaves "No dynamic loading" open: importing `pkg.a` first then
/// works. Reading the mode leaves the claim exact, and so does a switch in a test module the
/// package never imports, which counts as the interpreter's setting.
#[test]
fn lazy_imports_in_every_form_leave_no_exact_claim() {
    let py315 = (
        "pyproject.toml",
        "[project]\nname = \"pkg\"\nversion = \"0\"\nrequires-python = \">=3.15\"\n",
    );
    let lazy_a = format!("lazy {TIER_A}");
    let listed_a = format!("__lazy_modules__ = [\"pkg.b\"]\n{TIER_A}");
    for (form, a) in [
        ("the lazy keyword", &lazy_a),
        ("__lazy_modules__", &listed_a),
    ] {
        let found = open_premises(&tier_project(&[py315, ("pkg/a.py", a.as_str())]));
        assert!(found.is_empty(), "{form}: {found:?}");
    }
    let py310 = (
        "pyproject.toml",
        "[project]\nname = \"pkg\"\nversion = \"0\"\nrequires-python = \">=3.10\"\n",
    );
    let older = open_premises(&tier_project(&[py310, ("pkg/a.py", listed_a.as_str())]));
    assert!(older.is_empty(), "{older:?}");
    assert_import_system_forms(
        &[py315],
        &[
            (
                "every import switched to a lazy one",
                "import sys\n\nsys.set_lazy_imports(\"all\")\n",
                OPEN_DYNAMIC,
            ),
            (
                "a filter of lazy imports set",
                "import sys\n\n\ndef keep(importer, name, fromlist):\n    return True\n\n\nsys.set_lazy_imports_filter(keep)\n",
                OPEN_DYNAMIC,
            ),
            (
                "the switch imported from `sys`",
                "from sys import set_lazy_imports\n\nset_lazy_imports(\"all\")\n",
                OPEN_DYNAMIC,
            ),
            (
                "the filter imported from `sys`, in a function",
                "from sys import set_lazy_imports_filter\n\n\ndef install(keep):\n    set_lazy_imports_filter(keep)\n",
                OPEN_DYNAMIC,
            ),
            (
                "the switch handed on",
                "import sys\n\n\ndef modes(register):\n    register(sys.set_lazy_imports)\n",
                OPEN_DYNAMIC,
            ),
            (
                "the mode and the filter read",
                "import sys\n\n\ndef mode():\n    return sys.get_lazy_imports(), sys.get_lazy_imports_filter()\n",
                EXACT_TIER,
            ),
        ],
    );
    let outside = tier_project(&[
        py315,
        ("tests/__init__.py", ""),
        (
            "tests/conftest.py",
            "import sys\n\nsys.set_lazy_imports(\"all\")\n",
        ),
    ]);
    assert_eq!(open_premises(&outside), [EXACT_TIER]);
}

/// The forms a use of the import system takes, each in a module beside the failing cycle: the
/// ones that only read or leave imports finding the same modules keep the claim exact, the ones
/// that hand the value on or change what imports find open the premise. `files` adds to the
/// package, and an entry of `pyproject.toml` there replaces the package's.
fn assert_import_system_forms(files: &[(&str, &str)], shapes: &[(&str, &str, &str)]) {
    let mut wrong = Vec::new();
    for (shape, source, expected) in shapes {
        let mut extra = files.to_vec();
        extra.push(("pkg/forms.py", source));
        let found = open_premises(&tier_project(&extra));
        if found != [*expected] {
            wrong.push(format!("{shape}: {found:?}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
fn forms_of_using_the_import_system_decide_the_premise() {
    assert_import_system_forms(
        &[],
        &[
            (
                "a store in the attributes of importlib",
                "import importlib\n\n\ndef patch(f):\n    importlib.import_module = f\n",
                OPEN_DYNAMIC,
            ),
            (
                "an importer handed to a call",
                "import importlib\n\n\ndef run(register):\n    register(importlib.import_module)\n",
                OPEN_DYNAMIC,
            ),
            (
                "an import module used as an index",
                "import sys\n\n\ndef lookup():\n    return {}[sys]\n",
                OPEN_DYNAMIC,
            ),
            (
                "the values of sys.modules iterated by a generator",
                "import sys\n\n\ndef any_loaded():\n    return any(m for m in sys.modules.values())\n",
                OPEN_DYNAMIC,
            ),
            (
                "a copy of sys.modules handed to a function that replaces a module",
                "import sys\n\n\ndef apply(modules, loader):\n    modules[\"builtins\"].__import__ = loader\n\n\ndef replace(loader):\n    apply(sys.modules.copy(), loader)\n",
                OPEN_DYNAMIC,
            ),
            (
                "the builtins read by name",
                "def first():\n    return __builtins__.len\n",
                EXACT_TIER,
            ),
            (
                "an import module deleted",
                "def drop():\n    import sys\n    del sys\n",
                EXACT_TIER,
            ),
            (
                "the keys of sys.modules",
                "import sys\n\n\ndef names():\n    return sys.modules.keys()\n",
                EXACT_TIER,
            ),
            (
                "sys.modules compared and merged",
                "import sys\n\n\ndef same():\n    return sys.modules == {}, len(sys.modules | {})\n",
                EXACT_TIER,
            ),
            (
                "the names of sys.modules in a generator",
                "import sys\n\n\ndef any_loaded():\n    return any(name for name in sys.modules)\n",
                EXACT_TIER,
            ),
            (
                "a method of sys.modules taken without a call",
                "import sys\n\n\ndef getter():\n    return sys.modules.get\n",
                EXACT_TIER,
            ),
            (
                "an attribute of sys deleted or set by name",
                "import sys\n\n\ndef reset():\n    del sys.argv\n    setattr(sys, \"argv\", [])\n",
                EXACT_TIER,
            ),
            (
                "sys indexed, tested, and negated",
                "import sys\n\n\ndef odd():\n    return sys[\"x\"], sys is None, not sys\n",
                EXACT_TIER,
            ),
        ],
    );
}

/// An import by the path of a source root loads the module under that longer name too: the cycle
/// does not fail for certain, also where another module of the source root is named so.
#[test]
fn an_import_by_the_path_of_a_source_root_leaves_spelled_names_open() {
    let p = application(
        "circular_imports_source_root_path",
        &[
            (
                "src/a.py",
                "from b import helper_b\n\n\ndef helper_a():\n    return 1\n",
            ),
            (
                "src/b.py",
                "def helper_b():\n    return 2\n\n\nfrom a import helper_a\n",
            ),
            ("src/other.py", ""),
        ],
    );
    assert_eq!(open_premises(&p), ["src/b.py:5 []"]);
    for import in ["import src.a\n", "import src.other\n"] {
        p.write("main.py", import);
        assert_eq!(
            open_premises(&p),
            ["src/b.py:5 [Spelled names: not-spelled]"],
            "{import}"
        );
    }
}

/// Before Python 3.12 a comprehension is a function of its own, which receives the iterable.
#[test]
fn a_comprehension_over_the_values_of_sys_modules_opens_the_premise_before_python_312() {
    let pyproject = (
        "pyproject.toml",
        "[project]\nname = \"pkg\"\nversion = \"0\"\nrequires-python = \">=3.11\"\n",
    );
    assert_import_system_forms(
        &[pyproject],
        &[
            (
                "the values of sys.modules in a comprehension",
                "import sys\n\n\ndef modules():\n    return [m for m in sys.modules.values()]\n",
                OPEN_DYNAMIC,
            ),
            (
                "the names of sys.modules in a comprehension",
                "import sys\n\n\ndef names():\n    return [name for name in sys.modules]\n",
                EXACT_TIER,
            ),
        ],
    );
}
