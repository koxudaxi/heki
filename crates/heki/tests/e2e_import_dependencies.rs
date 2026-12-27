//! `IMP104` and `IMP302` end to end: package code importing development code, and a
//! distribution declared only in extras loaded while a base module loads. Each is reported once
//! at its import, in a src and a flat layout, and each premise broken alone silences it.

mod common;

use common::Project;
use serde_json::Value;

const RULES: &str = "IMP104,IMP302";

/// The reports of the two rules, as JSON.
fn diagnostics(p: &Project) -> Vec<Value> {
    let (code, out, err) = p.check(&["--select", RULES, "--output-format", "json"]);
    assert!((0..=1).contains(&code), "{code}: {out}\n{err}");
    serde_json::from_str(&out).unwrap_or_else(|e| panic!("{e}: {out}"))
}

/// Each report as `path:line CODE [target]`.
fn reports(p: &Project) -> Vec<String> {
    (diagnostics(p).iter())
        .map(|d| {
            format!(
                "{}:{} {} [{}]",
                d["path"].as_str().unwrap(),
                d["line"],
                d["rule_code"].as_str().unwrap(),
                d["target"].as_str().unwrap(),
            )
        })
        .collect()
}

/// The one report at `path`, with its related locations as `path:line message`.
fn report_at(p: &Project, path: &str) -> (String, Vec<String>) {
    let found: Vec<Value> = (diagnostics(p).into_iter())
        .filter(|d| d["path"] == path)
        .collect();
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

fn project(name: &str, pyproject: &str, files: &[(&str, &str)]) -> Project {
    let p = Project::new(name);
    p.write("pyproject.toml", pyproject);
    for (path, text) in files {
        p.write(path, text);
    }
    p
}

const SRC_PYPROJECT: &str = r#"[project]
name = "acme"
dependencies = ["httpx", "psycopg2-binary", "opencv-python-headless"]

[project.optional-dependencies]
redis = ["redis"]
yaml = ["PyYAML"]

[project.scripts]
acme-serve = "acme.serve:main"

[dependency-groups]
test = ["pytest", "freezegun", "httpx", "opencv-python", "psycopg2"]
"#;

/// A src layout: the package `acme` under `src`, its tests and scripts beside it.
fn src_layout() -> Project {
    project(
        "import_dependencies_src",
        SRC_PYPROJECT,
        &[
            (
                "src/acme/__init__.py",
                "from acme.cache import Cache\nfrom acme import clock, guarded, lazy, typed\n",
            ),
            (
                "src/acme/cache.py",
                "import redis\n\n\nclass Cache:\n    pass\n",
            ),
            (
                "src/acme/clock.py",
                "from freezegun import freeze_time, tick\n",
            ),
            // Loaded by no base module: the extra is the price of importing it.
            ("src/acme/contrib.py", "import redis\nimport yaml\n"),
            (
                "src/acme/serve.py",
                "import yaml\n\n\ndef main():\n    pass\n",
            ),
            (
                "src/acme/guarded.py",
                "try:\n    import pytest\n    import redis\nexcept ImportError:\n    pytest = redis = None\n",
            ),
            (
                "src/acme/lazy.py",
                "def run():\n    import freezegun\n    import redis\n\n    return freezegun, redis\n",
            ),
            (
                "src/acme/typed.py",
                "from typing import TYPE_CHECKING\n\nif TYPE_CHECKING:\n    import pytest\n    import redis\n    from tests import factories\n",
            ),
            // Also a dependency, or provided by one.
            (
                "src/acme/installed.py",
                "import httpx\nimport psycopg2\nimport cv2\n",
            ),
            (
                "src/acme/report.py",
                "from tests.factories import make_order, make_user\n\n\ndef sample():\n    import scripts.seed\n\n    return make_order(), scripts.seed\n",
            ),
            (
                "src/acme/optional_tests.py",
                "try:\n    from tests import factories\nexcept ImportError:\n    factories = None\n",
            ),
            // Named like a test module, in the package's tree: it installs with the package.
            (
                "src/acme/runner.py",
                "from acme.test_runners import discover\nfrom acme.tests import helpers\n",
            ),
            (
                "src/acme/test_runners.py",
                "import pytest\n\n\ndef discover():\n    pass\n",
            ),
            ("src/acme/tests/__init__.py", ""),
            ("src/acme/tests/helpers.py", "import pytest\n"),
            ("tests/__init__.py", ""),
            (
                "tests/factories.py",
                "def make_order():\n    pass\n\n\ndef make_user():\n    pass\n",
            ),
            (
                "tests/test_cache.py",
                "import pytest\nfrom tests.factories import make_order\n",
            ),
            ("scripts/__init__.py", ""),
            ("scripts/seed.py", "import pytest\n"),
        ],
    )
}

#[test]
fn each_rule_reports_its_imports_in_a_src_layout() {
    let p = src_layout();
    assert_eq!(
        reports(&p),
        [
            "src/acme/cache.py:1 IMP302 [redis]",
            "src/acme/report.py:1 IMP104 [tests.factories]",
            "src/acme/report.py:5 IMP104 [scripts.seed]",
            "src/acme/serve.py:1 IMP302 [pyyaml]",
        ]
    );
    let found = diagnostics(&p);
    assert_eq!(found[0]["certainty"], "heuristic");
    assert_eq!(found[0]["severity"], "warning");
    let (message, related) = report_at(&p, "src/acme/cache.py");
    assert_eq!(
        message,
        "`<module>` imports `redis` while `acme.cache` loads, which importing `acme` loads, and \
         the project declares `redis`, which provides it, only in the extra `redis`: `import acme` \
         needs it"
    );
    assert_eq!(
        related,
        ["src/acme/__init__.py:1 `acme` imports `acme.cache` while it loads"]
    );
    // An entry point's module is a base module.
    let (message, related) = report_at(&p, "src/acme/serve.py");
    assert_eq!(
        message,
        "`<module>` imports `yaml` while `acme.serve` loads, and the project declares `pyyaml`, \
         which provides it, only in the extra `yaml`: `import acme.serve` needs it"
    );
    assert!(related.is_empty(), "{related:?}");
    let report = (found.iter())
        .find(|d| d["target"] == "scripts.seed")
        .unwrap();
    assert_eq!(
        report["message"],
        "`sample` imports `scripts.seed` when it runs, a module outside the source \
         roots (`scripts/seed.py`) that the installed package does not include"
    );
    let report = (found.iter())
        .find(|d| d["target"] == "tests.factories")
        .unwrap();
    assert_eq!(
        report["message"],
        "`<module>` imports `tests.factories` while `acme.report` loads, test code outside the \
         package (`tests/factories.py`) that the installed package does not include"
    );
}

/// The rules are experimental: `ALL` and a prefix do not run them.
#[test]
fn only_their_codes_select_them() {
    let p = src_layout();
    for select in ["ALL", "IMP"] {
        let (_, out, _) = p.check(&["--select", select, "--output-format", "json"]);
        let found: Vec<Value> = serde_json::from_str(&out).unwrap();
        assert!(
            !found
                .iter()
                .any(|d| { ["IMP104", "IMP302"].contains(&d["rule_code"].as_str().unwrap()) }),
            "{select}: {found:#?}"
        );
    }
}

/// `IMP301` (`development-dependency-at-import-time`) is no rule: a selector naming it is read
/// like any unknown code, a suppression naming it suppresses nothing, and a baseline entry of it
/// matches no report.
#[test]
fn the_removed_development_dependency_rule_names_no_rule() {
    let p = src_layout();
    for selector in ["IMP301", "development-dependency-at-import-time"] {
        let (code, _, stderr) = p.check(&["--select", selector]);
        assert_eq!(code, 2, "{stderr}");
        assert!(
            stderr.contains(&format!("unknown rule selector `{selector}` in `--select`")),
            "{stderr}"
        );
    }
    p.write(
        "src/acme/cache.py",
        "import redis  # heki: ignore[IMP301]\n\n\nclass Cache:\n    pass\n",
    );
    let found = reports(&p);
    assert!(
        found.contains(&"src/acme/cache.py:1 IMP302 [redis]".to_owned()),
        "{found:#?}"
    );
    let (code, _, stderr) = p.check(&[
        "--select",
        RULES,
        "--baseline",
        "b.toml",
        "--update-baseline",
    ]);
    assert_eq!(code, 0, "{stderr}");
    let recorded = p.read("b.toml");
    p.write(
        "b.toml",
        &recorded.replace(
            "entries = [\n",
            "entries = [\n  { rule_code = \"IMP301\", path = \"src/acme/clock.py\", qualname = \"<module>\", target = \"freezegun\", heuristic = 1 },\n",
        ),
    );
    let (code, _, stderr) = p.check(&["--select", RULES, "--baseline", "b.toml"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(
        stderr.contains(
            "baseline entry src/acme/clock.py::<module> IMP301 `freezegun` can shrink 1 -> 0"
        ),
        "{stderr}"
    );
}

/// `module-distributions` decides which distributions provide a module: `cv2` comes from the
/// extra's `opencv-python` alone, not also from the dependency `opencv-python-headless`, and
/// `yaml` from a dependency.
#[test]
fn the_users_map_decides_the_distribution() {
    let p = src_layout();
    let pyproject = SRC_PYPROJECT.replace(
        "yaml = [\"PyYAML\"]",
        "yaml = [\"PyYAML\"]\ngui = [\"opencv-python\"]",
    );
    p.write("pyproject.toml", &pyproject);
    p.write(
        "src/acme/__init__.py",
        "from acme.cache import Cache\nfrom acme import clock, guarded, installed, lazy, typed\n",
    );
    assert!(
        !reports(&p).iter().any(|r| r.contains("installed.py")),
        "{:#?}",
        reports(&p)
    );
    p.write(
        "pyproject.toml",
        &format!(
            "{pyproject}\n[tool.heki.imports]\nmodule-distributions = {{ cv2 = [\"opencv-python\"], yaml = [\"httpx\"] }}\n"
        ),
    );
    assert_eq!(
        reports(&p),
        [
            "src/acme/cache.py:1 IMP302 [redis]",
            "src/acme/installed.py:3 IMP302 [opencv-python]",
            "src/acme/report.py:1 IMP104 [tests.factories]",
            "src/acme/report.py:5 IMP104 [scripts.seed]",
        ]
    );
}

/// Dependencies a build backend computes, or no declarations at all: nothing is known about
/// what installing the package installs.
#[test]
fn unknown_dependencies_give_no_dependency_report() {
    let p = src_layout();
    for pyproject in [
        SRC_PYPROJECT.replace(
            "dependencies = [\"httpx\", \"psycopg2-binary\", \"opencv-python-headless\"]",
            "dynamic = [\"dependencies\"]",
        ),
        "[tool.ruff]\nline-length = 100\n".to_owned(),
    ] {
        p.write("pyproject.toml", &pyproject);
        let found = reports(&p);
        assert!(
            !found.iter().any(|r| r.contains("IMP302")),
            "{pyproject}: {found:#?}"
        );
    }
}

/// A distribution in a development group and an extra is an extra's.
#[test]
fn a_distribution_in_an_extra_and_a_group_is_an_extras() {
    let p = src_layout();
    p.write(
        "pyproject.toml",
        &SRC_PYPROJECT.replace("redis = [\"redis\"]", "redis = [\"redis\", \"freezegun\"]"),
    );
    let found = reports(&p);
    assert!(
        found.contains(&"src/acme/clock.py:1 IMP302 [freezegun]".to_owned()),
        "{found:#?}"
    );
}

/// A distribution a dependency installs with it, as the catalog's `requires` rows list it
/// (`pymatgen-core` requires `numpy` and `pandas`), is installed with the package: `IMP302` does
/// not report a module it provides, and reports it once the dependency is gone. Without a lock
/// file, every report leaves "Not installed otherwise" open.
#[test]
fn a_distribution_a_dependency_installs_is_no_failure() {
    let pyproject = r#"[project]
name = "acme"
dependencies = ["pymatgen-core>=2026.9.23"]

[project.optional-dependencies]
numpy-v1 = ["numpy<2"]
plot = ["seaborn"]
"#;
    let p = project(
        "import_dependencies_installed_with",
        pyproject,
        &[("src/acme/__init__.py", "import numpy\nimport seaborn\n")],
    );
    assert_eq!(reports(&p), ["src/acme/__init__.py:2 IMP302 [seaborn]"]);
    assert_eq!(
        open_premises(&p, "IMP302"),
        ["src/acme/__init__.py:2 [Not installed otherwise: no-lock]"]
    );
    p.write(
        "pyproject.toml",
        &pyproject.replace("pymatgen-core>=2026.9.23", "requests"),
    );
    assert_eq!(
        reports(&p),
        [
            "src/acme/__init__.py:1 IMP302 [numpy]",
            "src/acme/__init__.py:2 IMP302 [seaborn]",
        ],
    );
    // A rule `per-file-ignores` turns off in the file reports nothing there.
    p.write(
        "pyproject.toml",
        &format!(
            "{}\n[tool.heki.lint]\nper-file-ignores = {{ \"src/acme/__init__.py\" = [\"IMP302\"] }}\n",
            pyproject.replace("pymatgen-core>=2026.9.23", "requests")
        ),
    );
    assert_eq!(reports(&p), Vec::<String>::new());
}

/// A module that is not installed raises `ModuleNotFoundError`: a handler taking it gives the
/// package a fallback, and neither rule reports the import. A handler of other classes, one of
/// every exception that raises again, and a `finally` body leave every report. A handler of the
/// `try` around a nested one takes what the nested one passes on. A handler of an import error
/// that raises again, or raises an install hint of its own, means the failure: `IMP302` leaves
/// it, and `IMP104` still reports test code.
#[test]
fn a_handler_taking_the_missing_module_silences_the_rules() {
    let p = src_layout();
    // `import acme.extras` loads the submodule; `from acme import extras` may take a name the
    // package binds instead.
    p.write("src/acme/__init__.py", "import acme.extras\n");
    let wrapped = |import: &str, handler: &str| format!("try:\n    {import}\n{handler}");
    let nested = |import: &str, inner: &str, outer: &str| {
        format!("try:\n    try:\n        {import}\n{inner}{outer}")
    };
    type Shape = Box<dyn Fn(&str) -> String>;
    let reported = ["IMP104 [tests.factories]", "IMP302 [redis]"];
    let meant = ["IMP104 [tests.factories]"];
    let cases: Vec<(&str, Shape, &[&str])> = vec![
        (
            "a handler of the missing module",
            Box::new(move |i| wrapped(i, "except ModuleNotFoundError:\n    fallback = None\n")),
            &[],
        ),
        (
            "a tuple holding it",
            Box::new(move |i| {
                wrapped(
                    i,
                    "except (ModuleNotFoundError, OSError):\n    fallback = None\n",
                )
            }),
            &[],
        ),
        (
            "an import error handler",
            Box::new(move |i| wrapped(i, "except ImportError:\n    fallback = None\n")),
            &[],
        ),
        (
            "a handler of other classes",
            Box::new(move |i| wrapped(i, "except (KeyError, OSError):\n    fallback = None\n")),
            &reported,
        ),
        (
            "a handler that raises it again",
            Box::new(move |i| wrapped(i, "except ModuleNotFoundError:\n    raise\n")),
            &meant,
        ),
        (
            "a handler that raises an install hint",
            Box::new(move |i| {
                wrapped(
                    i,
                    "except ImportError as e:\n    raise ImportError(\"pip install acme[redis]\") from e\n",
                )
            }),
            &meant,
        ),
        (
            "a hint after a handler of other classes",
            Box::new(move |i| {
                wrapped(
                    i,
                    "except KeyError:\n    fallback = None\nexcept (OSError, builtins.ImportError):\n    raise ModuleNotFoundError(\"install the extra\") from None\n",
                )
            }),
            &meant,
        ),
        (
            "a handler that raises another error",
            Box::new(move |i| {
                wrapped(
                    i,
                    "except ImportError as e:\n    raise RuntimeError(\"install the extra\") from e\n",
                )
            }),
            &meant,
        ),
        (
            "a handler of every exception that raises it again",
            Box::new(move |i| wrapped(i, "except Exception:\n    log(i)\n    raise\n")),
            &reported,
        ),
        (
            "one naming besides an import error the module may bind",
            Box::new(move |i| {
                wrapped(
                    i,
                    "except (ImportError, Exception):\n    raise\nif log:\n    ImportError = OSError\n",
                )
            }),
            &reported,
        ),
        (
            "a handler that may match first and raises it again",
            Box::new(move |i| {
                wrapped(
                    i,
                    "except errors.Missing:\n    raise\nexcept ImportError:\n    raise\n",
                )
            }),
            &reported,
        ),
        (
            "a `finally` body",
            Box::new(move |i| wrapped(i, "finally:\n    fallback = None\n")),
            &reported,
        ),
        (
            "the outer handler takes what the nested one passes on",
            Box::new(move |i| {
                nested(
                    i,
                    "    except OSError:\n        fallback = None\n",
                    "except ModuleNotFoundError:\n    fallback = None\n",
                )
            }),
            &[],
        ),
        (
            "the outer handler takes what the nested one raises again",
            Box::new(move |i| {
                nested(
                    i,
                    "    except ModuleNotFoundError:\n        raise\n",
                    "except ImportError:\n    fallback = None\n",
                )
            }),
            &[],
        ),
        (
            "an outer hint after a nested handler of other classes",
            Box::new(move |i| {
                nested(
                    i,
                    "    except KeyError:\n        fallback = None\n",
                    "except ImportError as e:\n    raise ImportError(\"pip install acme[redis]\") from e\n",
                )
            }),
            &meant,
        ),
        (
            "an outer hint after a nested `finally` body",
            Box::new(move |i| {
                nested(
                    i,
                    "    finally:\n        cleanup()\n",
                    "except ImportError as e:\n    raise ImportError(\"pip install acme[redis]\") from e\n",
                )
            }),
            &meant,
        ),
        (
            "a nested import error handler under an outer hint",
            Box::new(move |i| {
                nested(
                    i,
                    "    except ImportError:\n        fallback = None\n",
                    "except ImportError as e:\n    raise ImportError(\"pip install acme[redis]\") from e\n",
                )
            }),
            &[],
        ),
        (
            "neither handler takes it",
            Box::new(move |i| {
                nested(
                    i,
                    "    except KeyError:\n        fallback = None\n",
                    "except OSError:\n    fallback = None\n",
                )
            }),
            &reported,
        ),
    ];
    let modules = [
        ("src/acme/extras.py", "import redis"),
        ("src/acme/optional_tests.py", "from tests import factories"),
    ];
    for (why, shape, expected) in &cases {
        for (path, import) in modules {
            p.write(path, &shape(import));
        }
        let mut found: Vec<String> = (diagnostics(&p).iter())
            .filter(|d| modules.iter().any(|(path, _)| d["path"] == *path))
            .map(|d| {
                format!(
                    "{} [{}]",
                    d["rule_code"].as_str().unwrap(),
                    d["target"].as_str().unwrap()
                )
            })
            .collect();
        found.sort();
        assert_eq!(found, *expected, "{why}");
    }
    // In a function, a handler that returns gives the caller a fallback.
    for (handler, reported) in [("ModuleNotFoundError", false), ("KeyError", true)] {
        p.write(
            "src/acme/optional_tests.py",
            &format!(
                "def sample():\n    try:\n        from tests import factories\n    except {handler}:\n        return None\n    return factories\n"
            ),
        );
        let found = reports(&p);
        assert_eq!(
            found.contains(&"src/acme/optional_tests.py:3 IMP104 [tests.factories]".to_owned()),
            reported,
            "{handler}: {found:#?}"
        );
    }
}

/// A handler around an import on the way from the base module: importing it does not fail.
#[test]
fn a_handled_import_on_the_way_breaks_the_chain() {
    let p = src_layout();
    p.write(
        "src/acme/__init__.py",
        "try:\n    from acme.cache import Cache\nexcept Exception:\n    Cache = None\n",
    );
    let found = reports(&p);
    assert!(!found.iter().any(|r| r.contains("cache.py")), "{found:#?}");
    // A handler of the missing module below it gives `Cache` a fallback, and one raising it
    // again or with an install hint means the failure; a handler of every exception that
    // raises it again does not.
    for (handler, reported) in [
        ("except ModuleNotFoundError:\n    Cache = None\n", false),
        ("except ModuleNotFoundError:\n    raise\n", false),
        (
            "except ImportError as e:\n    raise ImportError(str(e) + \" Install acme[redis].\") from e\n",
            false,
        ),
        ("except BaseException:\n    raise\n", true),
    ] {
        p.write(
            "src/acme/__init__.py",
            &format!("try:\n    from acme.cache import Cache\n{handler}"),
        );
        let found = reports(&p);
        assert_eq!(
            found.contains(&"src/acme/cache.py:1 IMP302 [redis]".to_owned()),
            reported,
            "{handler}: {found:#?}"
        );
    }
    // On one branch only, it need not run.
    p.write(
        "src/acme/__init__.py",
        "import sys\n\nif sys.platform == \"win32\":\n    from acme.cache import Cache\n",
    );
    let found = reports(&p);
    assert!(!found.iter().any(|r| r.contains("cache.py")), "{found:#?}");
}

const FLAT_PYPROJECT: &str = r#"[project]
name = "acme"
dependencies = []

[project.optional-dependencies]
redis = ["redis"]

[tool.poetry.group.dev.dependencies]
pytest = "*"
"#;

/// A flat layout: the package `acme` named like the project, a top-level module beside it, and
/// tests.
fn flat_layout() -> Project {
    project(
        "import_dependencies_flat",
        FLAT_PYPROJECT,
        &[
            (
                "acme/__init__.py",
                "import helpers\nfrom acme import store\n",
            ),
            (
                "acme/store.py",
                "import redis\nfrom tests import conftest\n",
            ),
            ("helpers.py", "import redis\n"),
            ("other/__init__.py", "import redis\nimport tests.conftest\n"),
            ("tests/__init__.py", ""),
            ("tests/conftest.py", "import redis\n"),
        ],
    )
}

/// A module of the project that is not package code is judged when a base module loads it:
/// the report names that module, with the import leading there. Test code stops the chain: an
/// installed package does not have `tests.conftest`, so its import of `redis` never runs there.
/// Without its `__init__.py`, `tests` is a namespace package, whose test module `from tests
/// import conftest` loads all the same.
#[test]
fn each_rule_reports_its_imports_in_a_flat_layout() {
    let p = flat_layout();
    let expected = [
        "acme/store.py:1 IMP302 [redis]",
        "acme/store.py:2 IMP104 [tests.conftest]",
        "helpers.py:1 IMP302 [redis]",
    ];
    assert_eq!(reports(&p), expected);
    std::fs::remove_file(p.dir.join("tests/__init__.py")).unwrap();
    assert_eq!(reports(&p), expected);
    p.write("tests/__init__.py", "");
    let (message, related) = report_at(&p, "helpers.py");
    assert_eq!(
        message,
        "`<module>` imports `redis` while `helpers` loads, which importing `acme` loads, and \
         the project declares `redis`, which provides it, only in the extra `redis`: `import \
         acme` needs it"
    );
    assert_eq!(
        related,
        ["acme/__init__.py:1 `acme` imports `helpers` while it loads"]
    );
}

/// A flat layout whose package is named nowhere heki reads: no module is package code.
#[test]
fn package_code_heki_cannot_name_gives_no_report() {
    let p = flat_layout();
    p.write(
        "pyproject.toml",
        &FLAT_PYPROJECT.replace("\"acme\"", "\"acme-dist\""),
    );
    assert_eq!(reports(&p), Vec::<String>::new());
}

/// Several declared distributions may provide one module, or one sits in several groups or
/// extras: the report names them all.
#[test]
fn several_distributions_and_places_are_named() {
    let p = project(
        "import_dependencies_several",
        r#"[project]
name = "acme"
dependencies = []

[project.optional-dependencies]
cv = ["opencv-python"]
headless = ["opencv-python-headless"]
test = ["pytest", "ruamel", "ruamel.yaml"]
lint = ["pytest"]
"#,
        &[(
            "acme/__init__.py",
            "import cv2\nimport pytest\nimport ruamel.yaml\n",
        )],
    );
    let messages: Vec<String> = (diagnostics(&p).iter())
        .map(|d| d["message"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(
        messages,
        [
            "`<module>` imports `cv2` while `acme` loads, and the project declares \
             `opencv-python` and `opencv-python-headless`, which may provide it, only in the \
             extras `cv` and `headless`: `import acme` needs one of them",
            "`<module>` imports `pytest` while `acme` loads, and the project declares `pytest`, \
             which provides it, only in the extras `lint` and `test`: `import acme` needs it",
            "`<module>` imports `ruamel.yaml` while `acme` loads, and the project declares \
             `ruamel` and `ruamel-yaml`, which may provide it, only in the extra `test`: `import \
             acme` needs one of them",
        ]
    );
}

/// A test module in the package's tree installs with it: importing it is no import of
/// development code, and what its load loads is judged with the package module loading it.
#[test]
fn test_modules_in_the_package_install_with_it() {
    let p = src_layout();
    p.write("src/acme/__init__.py", "from acme import runner\n")
        .write(
            "src/acme/test_runners.py",
            "import redis\n\n\ndef discover():\n    pass\n",
        );
    let (message, related) = report_at(&p, "src/acme/test_runners.py");
    assert_eq!(
        message,
        "`<module>` imports `redis` while `acme.test_runners` loads, which importing `acme` \
         loads, and the project declares `redis`, which provides it, only in the extra `redis`: \
         `import acme` needs it"
    );
    assert_eq!(
        related,
        [
            "src/acme/__init__.py:1 `acme` imports `acme.runner` while it loads",
            "src/acme/runner.py:1 `acme.runner` imports `acme.test_runners` while it loads"
        ]
    );
    let found = reports(&p);
    assert!(!found.iter().any(|r| r.contains("runner.py")), "{found:#?}");
}

/// The project's own name in an extra adds the extras it names, no distribution, and a copy of a
/// module the project holds in a directory that is no package (a vendored package the code may
/// put on `sys.path`) may be the one an import finds: neither gives a report. `acme` is a
/// namespace package whose `acme.plugins` another distribution provides.
#[test]
fn the_projects_own_name_and_copies_provide_nothing() {
    let p = project(
        "import_dependencies_own",
        r#"[project]
name = "acme"
dependencies = []

[project.optional-dependencies]
redis = ["redis"]
test = ["acme[redis]", "packaging", "pytest"]

[project.scripts]
acme-core = "acme.core:main"
"#,
        &[
            (
                "acme/core.py",
                "import acme.plugins\nimport packaging\nimport pytest\n",
            ),
            ("acme/_vendor/packaging/__init__.py", ""),
        ],
    );
    assert_eq!(reports(&p), ["acme/core.py:3 IMP302 [pytest]"]);
}

/// The rule judges only what the load of a base module runs: a package module that only a user
/// imports (an integration, a helper for pytest suites or property tests, a type checker's
/// plugin) or that a function imports when it runs gives no report. A script's module is a base
/// module, with the packages holding it.
#[test]
fn only_what_a_base_module_loads_is_judged() {
    let p = project(
        "import_dependencies_base_modules",
        r#"[project]
name = "acme"
dependencies = []

[project.optional-dependencies]
dev = ["pytest", "mypy", "sqlalchemy", "jinja2", "hypothesis", "azure-storage-blob"]

[project.scripts]
acme-gen = "acme.tools.gen:main"
"#,
        &[
            ("acme/__init__.py", "from acme import scheduler\n"),
            (
                "acme/scheduler.py",
                "def history():\n    from acme import db_history\n\n    return db_history\n",
            ),
            ("acme/db_history.py", "import sqlalchemy\n"),
            ("acme/contrib/__init__.py", ""),
            ("acme/contrib/azureblob.py", "import azure.storage.blob\n"),
            ("acme/testing/__init__.py", ""),
            ("acme/testing/fixtures.py", "import pytest\n"),
            ("acme/testing/strategies.py", "import hypothesis\n"),
            ("acme/mypy.py", "import mypy\n"),
            ("acme/tools/__init__.py", ""),
            (
                "acme/tools/gen.py",
                "import jinja2\n\n\ndef main():\n    pass\n",
            ),
        ],
    );
    assert_eq!(reports(&p), ["acme/tools/gen.py:1 IMP302 [jinja2]"]);
    let (message, related) = report_at(&p, "acme/tools/gen.py");
    assert_eq!(
        message,
        "`<module>` imports `jinja2` while `acme.tools.gen` loads, and the project declares \
         `jinja2`, which provides it, only in the extra `dev`: `import acme.tools.gen` needs it"
    );
    assert!(related.is_empty(), "{related:?}");
    let help = help_at(&p, "IMP302", "acme/tools/gen.py", &[]);
    assert_eq!(
        help,
        "import `jinja2` only inside the functions that use it, where a handler of its \
         `ImportError` can name the extra to install, or declare `jinja2` in `[project] \
         dependencies`"
    );
    // The package loads the helper module: `import acme` needs pytest.
    p.write(
        "acme/__init__.py",
        "from acme import scheduler\nfrom acme.testing import fixtures\n",
    );
    assert_eq!(
        reports(&p),
        [
            "acme/testing/fixtures.py:1 IMP302 [pytest]",
            "acme/tools/gen.py:1 IMP302 [jinja2]",
        ]
    );
}

const PLUGINS_PYPROJECT: &str = r#"[project]
name = "acme"
dependencies = []

[project.optional-dependencies]
array = ["numpy"]
pytest = ["pytest"]
cli = ["click"]
yaml = ["PyYAML"]

[project.gui-scripts]
acme-gui = "acme.gui:main"

[project.entry-points.pytest11]
acme = "_acme_pytestplugin"

[project.entry-points."acme.array.backends"]
cupy = "acme.array.cupy_entry_point:CupyBackend"

[project.entry-points."acme.self"]
own = "acme"

[dependency-groups]
docs = ["mkdocs"]
"#;

/// A plugin entry point names a module its host loads, with what the host installs: neither
/// that module, the packages holding it, nor a top-level module only plugins name starts a
/// walk. A script entry point does, and a plugin naming the project's own package leaves it a
/// base module.
#[test]
fn plugin_entry_points_start_no_walk() {
    let p = project(
        "import_dependencies_plugins",
        PLUGINS_PYPROJECT,
        &[
            ("src/acme/__init__.py", "import yaml\n"),
            (
                "src/acme/gui.py",
                "import click\n\n\ndef main():\n    pass\n",
            ),
            ("src/acme/array/__init__.py", "import numpy\n"),
            (
                "src/acme/array/cupy_entry_point.py",
                "class CupyBackend:\n    pass\n",
            ),
            ("src/acme/render_swagger.py", "import mkdocs\n"),
            ("src/_acme_pytestplugin.py", "import pytest\n"),
        ],
    );
    let p = p.write(
        "pyproject.toml",
        &PLUGINS_PYPROJECT.replace(
            "[dependency-groups]",
            "[project.entry-points.\"mkdocs.plugins\"]\nswagger = \"acme.render_swagger:Swagger\"\n\n[dependency-groups]",
        ),
    );
    assert_eq!(
        reports(p),
        [
            "src/acme/__init__.py:1 IMP302 [pyyaml]",
            "src/acme/gui.py:1 IMP302 [click]",
        ]
    );
    // A script naming the plugin's module makes it a base module.
    p.write(
        "pyproject.toml",
        &PLUGINS_PYPROJECT.replace(
            "[project.entry-points.pytest11]",
            "[project.scripts]\nacme-plugin = \"_acme_pytestplugin:main\"\n\n[project.entry-points.pytest11]",
        ),
    );
    assert_eq!(
        reports(p),
        [
            "src/_acme_pytestplugin.py:1 IMP302 [pytest]",
            "src/acme/__init__.py:1 IMP302 [pyyaml]",
            "src/acme/gui.py:1 IMP302 [click]",
        ]
    );
}

#[test]
fn a_base_module_another_base_module_imports_stays_a_start() {
    let p = project(
        "import_dependencies_start_hop",
        PLUGINS_PYPROJECT,
        &[
            ("src/acme/__init__.py", "from acme import gui\n"),
            (
                "src/acme/gui.py",
                "import click\n\n\ndef main():\n    pass\n",
            ),
        ],
    );
    assert_eq!(reports(&p), ["src/acme/gui.py:1 IMP302 [click]"]);
}

/// The help of the one report of `code` at `path`, under `args`.
fn help_at(p: &Project, code: &str, path: &str, args: &[&str]) -> String {
    let mut all = vec!["--select", RULES, "--output-format", "json"];
    all.extend_from_slice(args);
    let (status, out, err) = p.check(&all);
    assert!((0..=1).contains(&status), "{status}: {out}\n{err}");
    let found: Vec<Value> = serde_json::from_str(&out).unwrap_or_else(|e| panic!("{e}: {out}"));
    let found: Vec<&Value> = (found.iter())
        .filter(|d| d["path"] == path && d["rule_code"] == code)
        .collect();
    assert_eq!(found.len(), 1, "{found:#?}");
    found[0]["help"].as_str().unwrap().to_owned()
}

/// The one import every chain from the judged modules goes through is named, nearest the
/// reported import, once one search showed that no chain is left without it: moved into a
/// function, or made lazy on Python 3.15, it takes the report away.
#[test]
fn the_import_every_chain_to_the_module_goes_through_is_named() {
    let p = flat_layout();
    assert_eq!(
        help_at(&p, "IMP302", "helpers.py", &[]),
        "every chain of imports from a top-level package or an entry point's module to \
         `helpers` goes through the import of `helpers` in `acme`: move it into the functions \
         of `acme` that use it"
    );
    let py315 = ["--target-version", "py315"];
    assert_eq!(
        help_at(&p, "IMP302", "acme/store.py", &py315),
        "every chain of imports from a top-level package or an entry point's module to \
         `acme.store` goes through the import of `acme.store` in `acme`: move it into the \
         functions of `acme` that use it, or make it `lazy`"
    );
    p.write(
        "acme/__init__.py",
        "lazy from acme import store\n\n\ndef helpers_path():\n    import helpers\n\n    return helpers\n",
    );
    assert_eq!(reports(&p), ["acme/store.py:2 IMP104 [tests.conftest]"]);
}

/// Two chains lead from the package to `acme.store`: no one import carries both, and the help
/// stays the one of the reported import.
#[test]
fn a_module_loaded_through_two_chains_keeps_the_help_of_its_import() {
    let p = flat_layout();
    p.write("acme/__init__.py", "from acme import api, store\n")
        .write("acme/api.py", "from acme import store\n");
    assert_eq!(
        help_at(
            &p,
            "IMP302",
            "acme/store.py",
            &["--target-version", "py315"]
        ),
        "import `redis` only inside the functions that use it, where a handler of its \
         `ImportError` can name the extra to install, or declare `redis` in `[project] \
         dependencies`"
    );
}

/// Each `IMP104` report as [`open_premises`] gives it.
fn imp104_open_premises(p: &Project) -> Vec<String> {
    open_premises(p, "IMP104")
}

/// Each report of the rule `code` as `path:line [open premises]` (`heki dump-open-premises`): a
/// report with none open is in the exact tier.
fn open_premises(p: &Project, code: &str) -> Vec<String> {
    let (code, stdout, stderr) = p.heki(&["dump-open-premises", "--select", code, "."]);
    assert_eq!(code, 0, "{stderr}");
    let out: Value = serde_json::from_str(&stdout).unwrap();
    let mut found: Vec<String> = (out["reports"].as_array().unwrap().iter())
        .map(|r| {
            let open: Vec<String> = (r["open_premises"].as_array().unwrap().iter())
                .map(|o| {
                    format!(
                        "{}: {}",
                        o["premise"].as_str().unwrap(),
                        o["cause"].as_str().unwrap()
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

/// A src layout whose package imports test code under `if __name__ == "__main__":` (also
/// written the other way round, and nested in another statement there), on a branch of a
/// module body, in a module body on every path, and in a function.
fn timing_layout() -> Project {
    project(
        "import_dependencies_timing",
        "[project]\nname = \"acme\"\nversion = \"0\"\n",
        &[
            ("src/acme/__init__.py", ""),
            (
                "src/acme/mainguard.py",
                "def main() -> None:\n    print(\"run\")\n\n\nif __name__ == \"__main__\":\n    \
                 from tests.helpers import helper\n\n    helper()\n    main()\n",
            ),
            (
                "src/acme/branch.py",
                "import os\n\nif os.environ.get(\"ACME_DEBUG\"):\n    from tests.helpers import helper\n",
            ),
            (
                "src/acme/loader.py",
                "from tests.helpers import helper\n\n\ndef run():\n    from tests.factories import \
                 make\n\n    return make(helper)\n",
            ),
            // A lazy import a function the module body calls reads: it may load there.
            (
                "src/acme/lazy_init.py",
                "lazy from tests.helpers import helper\n\n\ndef _init():\n    return \
                 helper()\n\n\nVALUE = _init()\n",
            ),
            (
                "src/acme/reversed.py",
                "if \"__main__\" == __name__:\n    if True:\n        import tests.helpers\n",
            ),
            ("tests/__init__.py", ""),
            ("tests/helpers.py", "def helper():\n    return 1\n"),
            ("tests/factories.py", "def make(f):\n    return f()\n"),
        ],
    )
}

/// An import under `if __name__ == "__main__":` never runs when the module is imported: no
/// report. One on a branch of the module body may not run while the module loads, and its
/// message does not say it does.
#[test]
fn a_main_guard_import_gives_no_report_and_a_branch_says_it_may_run() {
    let p = timing_layout();
    assert_eq!(
        reports(&p),
        [
            "src/acme/branch.py:4 IMP104 [tests.helpers]",
            "src/acme/lazy_init.py:1 IMP104 [tests.helpers]",
            "src/acme/loader.py:1 IMP104 [tests.helpers]",
            "src/acme/loader.py:5 IMP104 [tests.factories]",
        ]
    );
    let (message, _) = report_at(&p, "src/acme/branch.py");
    assert_eq!(
        message,
        "`<module>` imports `tests.helpers` in code that may run while `acme.branch` loads, test \
         code outside the package (`tests/helpers.py`) that the installed package does not \
         include"
    );
}

/// The exact tier: an import that importing the package module runs on every load leaves no
/// premise open; one in a function or on a branch leaves "Runs on load" open.
#[test]
fn only_imports_that_run_on_load_leave_no_premise_open() {
    let p = timing_layout();
    assert_eq!(
        imp104_open_premises(&p),
        [
            "src/acme/branch.py:4 [Runs on load: not-run-on-load]",
            "src/acme/lazy_init.py:1 [Runs on load: not-run-on-load]",
            "src/acme/loader.py:1 []",
            "src/acme/loader.py:5 [Runs on load: not-run-on-load]",
        ]
    );
}

/// A flat layout whose package imports its test helpers, with or without a `setup.py`.
fn setup_script_layout(name: &str, setup_script: bool) -> Project {
    let p = project(
        name,
        "[project]\nname = \"acme\"\nversion = \"0\"\n\n[build-system]\nrequires = \
         [\"setuptools\"]\nbuild-backend = \"setuptools.build_meta\"\n",
        &[
            (
                "acme/__init__.py",
                "from tests.helpers import helper\n\nVALUE = helper()\n",
            ),
            ("tests/__init__.py", ""),
            ("tests/helpers.py", "def helper():\n    return 1\n"),
        ],
    );
    if setup_script {
        p.write(
            "setup.py",
            "from setuptools import find_packages, setup\n\nsetup(name=\"acme\", version=\"0\", \
             packages=find_packages())\n",
        );
    }
    p
}

/// A `setup.py` at the project root decides what the distribution ships, and heki does not
/// read it (`packages=find_packages()` ships `tests/`): no claim that the installed package
/// lacks the module.
#[test]
fn a_setup_script_leaves_the_shipped_files_unknown() {
    let without = setup_script_layout("import_dependencies_no_setup", false);
    assert_eq!(
        reports(&without),
        ["acme/__init__.py:1 IMP104 [tests.helpers]"]
    );
    let with = setup_script_layout("import_dependencies_setup", true);
    assert_eq!(reports(&with), Vec::<String>::new());
}

/// `package-dir` says where a package is, and `packages` which ones ship.
#[test]
fn package_dir_alone_ships_no_package() {
    for (packages, directory, expected) in [
        ("app", "./app", &["app/dev.py:1 IMP104 [tests.helpers]"][..]),
        // heki reads no build that takes a package from elsewhere.
        ("app", "lib/app", &["app/dev.py:1 IMP104 [tests.helpers]"]),
        (
            "acme",
            "lib/app",
            &["acme/__init__.py:1 IMP104 [tests.helpers]"],
        ),
    ] {
        let p = setup_script_layout("import_dependencies_package_dir", false);
        p.write(
            "pyproject.toml",
            &format!(
                "[project]\nname = \"dist\"\nversion = \"0\"\n\n[tool.setuptools]\n\
                 packages = [\"{packages}\"]\npackage-dir = {{ app = \"{directory}\" }}\n"
            ),
        );
        p.write("app/__init__.py", "");
        p.write("app/dev.py", "from tests.helpers import helper\n");
        assert_eq!(reports(&p), expected, "{packages} {directory}");
    }
}

/// `[tool.setuptools.packages.find]` decides what ships, as setuptools does: every directory
/// below `where` is a package unless `include` leaves it out or `exclude` takes it, matched over
/// its whole dotted name, and with `namespaces = false` only a directory with an `__init__.py`.
/// A `tests/` setuptools ships is no development code, and a package `include` adds imports
/// test code it does not ship.
#[test]
fn setuptools_find_decides_the_shipped_files() {
    let reported = &["acme/__init__.py:1 IMP104 [tests.helpers]"][..];
    let find = "\n[tool.setuptools.packages.find]\n";
    let cases: &[(&str, &str, &[&str])] = &[
        ("every directory of the root", "", &[]),
        (
            "`include` leaving tests out",
            "include = [\"acme*\"]\n",
            reported,
        ),
        (
            "`exclude` taking tests",
            "exclude = [\"tests*\"]\n",
            reported,
        ),
        (
            "`exclude` naming the package",
            "exclude = [\"tests\"]\n",
            reported,
        ),
        (
            "`exclude` naming another one",
            "exclude = [\"test\"]\n",
            &[],
        ),
        ("a package `__init__.py` marks", "namespaces = false\n", &[]),
        ("`where` naming the root", "where = [\".\"]\n", &[]),
    ];
    for (why, keys, expected) in cases {
        let p = setup_script_layout("import_dependencies_find", false);
        let pyproject = std::fs::read_to_string(p.dir.join("pyproject.toml")).unwrap();
        p.write("pyproject.toml", &format!("{pyproject}{find}{keys}"));
        assert_eq!(reports(&p), *expected, "{why}");
    }
    // Without its `__init__.py`, `tests/` ships only as a namespace package.
    for (keys, expected) in [("", &[][..]), ("namespaces = false\n", reported)] {
        let p = setup_script_layout("import_dependencies_find_namespaces", false);
        std::fs::remove_file(p.dir.join("tests/__init__.py")).unwrap();
        let pyproject = std::fs::read_to_string(p.dir.join("pyproject.toml")).unwrap();
        p.write("pyproject.toml", &format!("{pyproject}{find}{keys}"));
        assert_eq!(reports(&p), expected, "{keys}");
    }
    // `include` ships `scripts/`, which imports test code it does not ship, and a module at the
    // root, which setuptools does not find, is development code.
    let p = setup_script_layout("import_dependencies_find_scripts", false);
    let pyproject = std::fs::read_to_string(p.dir.join("pyproject.toml")).unwrap();
    p.write(
        "pyproject.toml",
        &format!("{pyproject}{find}include = [\"acme*\", \"scripts*\"]\n"),
    );
    p.write("acme/__init__.py", "import tool\n");
    p.write("tool.py", "VALUE = 1\n");
    p.write("scripts/run.py", "from tests.helpers import helper\n");
    assert_eq!(
        reports(&p),
        [
            "acme/__init__.py:1 IMP104 [tool]",
            "scripts/run.py:1 IMP104 [tests.helpers]",
        ]
    );
    let (message, _) = report_at(&p, "acme/__init__.py");
    assert_eq!(
        message,
        "`<module>` imports `tool` while `acme` loads, a module outside the packages setuptools \
         finds (`tool.py`) that the installed package does not include"
    );
}

/// `where` decides where setuptools looks, and `py-modules` ships modules outside the packages,
/// below the one `where` directory: the module shipped is package code whose imports count.
#[test]
fn setuptools_where_and_py_modules_decide_the_shipped_files() {
    let pyproject = |extra: &str| {
        format!(
            "[project]\nname = \"acme\"\nversion = \"0\"\n\n[build-system]\nrequires = \
             [\"setuptools\"]\nbuild-backend = \"setuptools.build_meta\"\n{extra}"
        )
    };
    let files = [
        ("src/acme/__init__.py", "VALUE = 1\n"),
        ("src/tool.py", "from tests.helpers import helper\n"),
        ("tests/__init__.py", ""),
        ("tests/helpers.py", "def helper():\n    return 1\n"),
    ];
    for (extra, expected) in [
        (
            "[tool.setuptools.packages.find]\nwhere = [\"src\"]\n",
            &[][..],
        ),
        (
            "[tool.setuptools]\npy-modules = [\"tool\"]\n[tool.setuptools.packages.find]\nwhere = [\"src\"]\n",
            &["src/tool.py:1 IMP104 [tests.helpers]"][..],
        ),
        (
            "[tool.setuptools]\npy-modules = [\"tool\"]\n[tool.setuptools.packages.find]\nwhere = [\"src\", \".\"]\n",
            &[][..],
        ),
    ] {
        let p = project("import_dependencies_where", &pyproject(extra), &files);
        assert_eq!(reports(&p), expected, "{extra}");
    }
    // Below `lib`, no source root, setuptools installs `lib/acme/` as `acme` while heki names it
    // `lib.acme`: heki cannot tell that it is the package and gives no report.
    let p = project(
        "import_dependencies_where_lib",
        &pyproject("[tool.setuptools.packages.find]\nwhere = [\"lib\"]\n"),
        &[
            ("lib/acme/__init__.py", "from tests.helpers import helper\n"),
            ("tests/__init__.py", ""),
            ("tests/helpers.py", "def helper():\n    return 1\n"),
        ],
    );
    assert_eq!(reports(&p), Vec::<String>::new());
}

/// A workspace member is a distribution of its own, which the root's `packages.find` does not
/// build: the root's package imports it without a report, and still gets one for test code.
#[test]
fn setuptools_find_leaves_workspace_members_to_their_own_build() {
    let p = project(
        "import_dependencies_find_workspace",
        "[project]\nname = \"acme\"\nversion = \"0\"\n\n[build-system]\nrequires = \
         [\"setuptools\"]\nbuild-backend = \"setuptools.build_meta\"\n\n\
         [tool.setuptools.packages.find]\nwhere = [\"src\"]\n\n\
         [tool.uv.workspace]\nmembers = [\"packages/*\"]\n",
        &[
            (
                "src/acme/__init__.py",
                "from beta.io import VALUE\nfrom tests.helpers import helper\n",
            ),
            ("packages/b/pyproject.toml", "[project]\nname = \"beta\"\n"),
            ("packages/b/src/beta/__init__.py", ""),
            ("packages/b/src/beta/io.py", "VALUE = 1\n"),
            ("tests/__init__.py", ""),
            ("tests/helpers.py", "def helper():\n    return 1\n"),
        ],
    );
    assert_eq!(
        reports(&p),
        ["src/acme/__init__.py:2 IMP104 [tests.helpers]"]
    );
}

/// A file the rule is ignored for gives no IMP104 report, while the same import in another file
/// still does.
#[test]
fn a_per_file_ignore_silences_the_report_of_that_file_only() {
    let p = project(
        "import_dependencies_per_file_ignore",
        "[project]\nname = \"acme\"\nversion = \"0\"\n\n[tool.heki.lint]\nper-file-ignores = { \
         \"src/acme/quiet.py\" = [\"IMP104\"] }\n",
        &[
            ("src/acme/__init__.py", ""),
            ("src/acme/quiet.py", "from tests.helpers import helper\n"),
            ("src/acme/loud.py", "from tests.helpers import helper\n"),
            ("tests/__init__.py", ""),
            ("tests/helpers.py", "def helper():\n    return 1\n"),
        ],
    );
    assert_eq!(reports(&p), ["src/acme/loud.py:1 IMP104 [tests.helpers]"]);
}

/// A runtime dependency whose environment marker is false on every Python `requires-python`
/// admits installs nothing there, so the extra is all that declares it. A marker
/// that holds on some supported Python, or that depends on anything but the Python version,
/// keeps it declared.
#[test]
fn a_dependency_whose_marker_never_holds_is_not_declared() {
    let report = |dependency: &str| {
        let p = project(
            "marker",
            &format!(
                "[project]\nname = \"acme\"\nrequires-python = \">=3.12\"\ndependencies = [\"{dependency}\"]\n\n[project.optional-dependencies]\ncompat = [\"typing-extensions\"]\n"
            ),
            &[("src/acme/__init__.py", "import typing_extensions\n")],
        );
        reports(&p)
    };
    assert_eq!(
        report("typing-extensions; python_version < '3.12'"),
        ["src/acme/__init__.py:1 IMP302 [typing-extensions]"]
    );
    for dropped in [
        "typing-extensions @ https://example.com/t.whl ; python_version < '3.12'",
        "typing-extensions @ https://example.com/t.whl\\t; python_version < '3.12'",
    ] {
        assert_eq!(
            report(dropped),
            ["src/acme/__init__.py:1 IMP302 [typing-extensions]"],
            "{dropped}"
        );
    }
    for kept in [
        "typing-extensions",
        "typing-extensions; python_version < '3.13'",
        "typing-extensions; sys_platform == 'win32'",
        "typing-extensions; python_version < '3.12' or sys_platform == 'win32'",
    ] {
        assert_eq!(report(kept), Vec::<String>::new(), "{kept}");
    }
}

/// A marker is dropped only when no release `requires-python` admits can satisfy it: a release
/// between the patch levels it names counts, and a clause with a pre-release or local suffix, or
/// a release that is not well formed, leaves the marker undecided. A pre-release interpreter
/// (`3.13.0rc1`) passes `requires-python` on its release segments.
#[test]
fn a_marker_is_dropped_only_when_no_supported_release_satisfies_it() {
    let report = |requires_python: &str, marker: &str| {
        let p = project(
            "marker_range",
            &format!(
                "[project]\nname = \"acme\"\nrequires-python = \"{requires_python}\"\ndependencies = [\"typing-extensions; {marker}\"]\n\n[project.optional-dependencies]\ncompat = [\"typing-extensions\"]\n"
            ),
            &[("src/acme/__init__.py", "import typing_extensions\n")],
        );
        reports(&p)
    };
    for (requires_python, marker) in [
        (">=3.10", "python_version < '3.8'"),
        (">=3.9,<3.10", "python_full_version >= '3.10'"),
        (">=3.12", "python_version == '3.11.*'"),
    ] {
        assert_eq!(
            report(requires_python, marker),
            ["src/acme/__init__.py:1 IMP302 [typing-extensions]"],
            "{requires_python} {marker}"
        );
    }
    for (requires_python, marker) in [
        (">=3.9,<3.10", "python_full_version > '3.9.20'"),
        (">=3.12,<3.13", "python_full_version != '3.12.0rc1'"),
        (">=3.12,<3.13", "python_version < '3.12.'"),
        (
            ">=3.12,!=3.12.0rc1,<3.13",
            "python_full_version == '3.12.0'",
        ),
        (">=3.12.,<3.13", "python_version < '3.12'"),
        (">=3.12,!=3.13.0", "python_full_version == '3.13.0'"),
        ("==3.12.4", "python_full_version != '3.12.4'"),
    ] {
        assert_eq!(
            report(requires_python, marker),
            Vec::<String>::new(),
            "{requires_python} {marker}"
        );
    }
}

/// The settings are in `heki.toml`: an unknown key in the unused `[tool.heki]` of the project's
/// `pyproject.toml` does not remove its packaging metadata, so `IMP302` still reports.
#[test]
fn an_unused_tool_heki_table_never_removes_the_packaging_metadata() {
    let pyproject = "[project]\nname = \"acme\"\ndependencies = []\n\n[project.optional-dependencies]\
                     \ntest = [\"freezegun\"]\n";
    let files: &[(&str, &str)] = &[
        ("heki.toml", "[lint]\nselect = [\"IMP302\"]\n"),
        ("src/acme/__init__.py", "import freezegun\n"),
    ];
    let clean = project("import_dependencies_unused_clean", pyproject, files);
    let expected = ["src/acme/__init__.py:1 IMP302 [freezegun]"];
    assert_eq!(reports(&clean), expected);
    for (name, table) in [
        ("unknown", "[tool.heki.lint]\nno-such-key = 1\n"),
        ("wrong_type", "[tool.heki]\nexclude = 3\n"),
    ] {
        let p = project(
            &format!("import_dependencies_unused_{name}"),
            &format!("{pyproject}\n{table}"),
            files,
        );
        assert_eq!(reports(&p), expected, "{table}");
    }
}

/// A `pyproject.toml` that is not TOML is reported, also when the settings are in `heki.toml`.
#[test]
fn a_pyproject_that_is_not_toml_is_reported_beside_a_heki_toml() {
    let p = project(
        "import_dependencies_broken_pyproject",
        "[project\nname = \"acme\"\n",
        &[
            ("heki.toml", "[lint]\nselect = [\"IMP302\"]\n"),
            ("src/acme/__init__.py", "import freezegun\n"),
        ],
    );
    let (code, stdout, stderr) = p.check(&["--select", RULES]);
    assert_eq!(code, 2, "{stdout}{stderr}");
    assert!(
        stderr.contains("pyproject.toml:1:") && stderr.contains("not valid TOML"),
        "{stderr}"
    );
}

/// Which build ships the files decides the premises a report leaves open. heki reads
/// setuptools (also when no backend is named), Hatch, uv and Flit: their reports leave none
/// open. Another backend, or a setting of one of them that heki does not know, may ship the module imported or leave out the one importing it ("Development code":
/// `unread-build`). Without packaging metadata nothing
/// says that a distribution ships the package and leaves the rest out ("Package code":
/// `no-distribution`).
#[test]
fn the_build_decides_the_premises_a_report_leaves_open() {
    let files = [
        ("src/acme/__init__.py", "from tests.helpers import helper\n"),
        ("tests/__init__.py", ""),
        ("tests/helpers.py", "def helper():\n    return 1\n"),
    ];
    let built = |backend: &str, extra: &str| {
        format!(
            "[project]\nname = \"acme\"\nversion = \"0\"\n\n[build-system]\nrequires = \
             [\"backend\"]\nbuild-backend = \"{backend}\"\n{extra}"
        )
    };
    let exact = "src/acme/__init__.py:1 []";
    let unread = "src/acme/__init__.py:1 [Development code: unread-build]";
    // (case, pyproject.toml, other files, expected premises)
    type Case<'a> = (&'a str, String, &'a [(&'a str, &'a str)], &'a str);
    let cases: &[Case] = &[
        (
            "no backend named",
            "[project]\nname = \"acme\"\n".to_owned(),
            &[],
            exact,
        ),
        ("setuptools", built("setuptools.build_meta", ""), &[], exact),
        ("Hatch", built("hatchling.build", ""), &[], exact),
        ("uv", built("uv_build", ""), &[], exact),
        ("Flit", built("flit_core.buildapi", ""), &[], exact),
        ("Poetry", built("poetry.core.masonry.api", ""), &[], unread),
        ("PDM", built("pdm.backend", ""), &[], unread),
        (
            "setuptools' package-dir",
            built(
                "setuptools.build_meta",
                "[tool.setuptools.package-dir]\n\"\" = \"src\"\n",
            ),
            &[],
            exact,
        ),
        (
            "a package-dir that is no source root",
            built(
                "setuptools.build_meta",
                "[tool.setuptools.package-dir]\n\"\" = \"lib\"\n",
            ),
            &[],
            unread,
        ),
        (
            "the directory of one package",
            built(
                "setuptools.build_meta",
                "[tool.setuptools.package-dir]\nacme = \"src/acme\"\n",
            ),
            &[],
            unread,
        ),
        (
            "data that is no Python file",
            built(
                "setuptools.build_meta",
                "[tool.setuptools.package-data]\nacme = [\"py.typed\", \"data/*.json\"]\n",
            ),
            &[],
            exact,
        ),
        (
            "data that may be a module",
            built(
                "setuptools.build_meta",
                "[tool.setuptools.package-data]\nacme = [\"py.typed\", \"sub/*.py\"]\n",
            ),
            &[],
            unread,
        ),
        (
            "data of any name",
            built(
                "setuptools.build_meta",
                "[tool.setuptools.package-data]\nacme = [\"sub/*\"]\n",
            ),
            &[],
            unread,
        ),
        (
            "data a manifest lists",
            built(
                "setuptools.build_meta",
                "[tool.setuptools]\ninclude-package-data = true\n",
            ),
            &[],
            unread,
        ),
        (
            "a second source root",
            built("setuptools.build_meta", ""),
            &[("python/devtool/__init__.py", "")],
            unread,
        ),
        (
            "a second source root beside the one of the build",
            built(
                "setuptools.build_meta",
                "[tool.setuptools.package-dir]\n\"\" = \"src\"\n",
            ),
            &[("python/devtool/__init__.py", "")],
            unread,
        ),
        (
            "setuptools' cmdclass",
            built(
                "setuptools.build_meta",
                "[tool.setuptools.cmdclass]\nbuild_py = \"build.Build\"\n",
            ),
            &[],
            unread,
        ),
        (
            "Hatch's version hook",
            built(
                "hatchling.build",
                "[tool.hatch.build.hooks.vcs]\nversion-file = \"src/acme/_version.py\"\n",
            ),
            &[],
            exact,
        ),
        (
            "a directory Hatch ships beside the source root",
            built(
                "hatchling.build",
                "[tool.hatch.build.targets.wheel]\npackages = [\"src/acme\", \"tests\"]\n",
            ),
            &[],
            unread,
        ),
        (
            "a hook of the project's own",
            built(
                "hatchling.build",
                "[tool.hatch.build.targets.wheel.hooks.custom]\npath = \"build.py\"\n",
            ),
            &[],
            unread,
        ),
        (
            "a setup.cfg that configures setuptools",
            built("setuptools.build_meta", ""),
            &[(
                "setup.cfg",
                "# coding: cp1252\n[options]\npackages = find:\n",
            )],
            unread,
        ),
        (
            "a setup.cfg of other tools",
            built("setuptools.build_meta", ""),
            &[("setup.cfg", "[flake8]\nmax-line-length = 100\n")],
            exact,
        ),
        (
            "a setup.cfg beside another backend",
            built("hatchling.build", ""),
            &[("setup.cfg", "[options]\npackages = find:\n")],
            exact,
        ),
        (
            "Hatch's force-include",
            built(
                "hatchling.build",
                "[tool.hatch.build.targets.wheel.force-include]\n\"tests\" = \"tests\"\n",
            ),
            &[],
            unread,
        ),
        (
            "Hatch's only-include for every target",
            built(
                "hatchling.build",
                "[tool.hatch.build]\nonly-include = [\"src/acme\", \"tests\"]\n",
            ),
            &[],
            unread,
        ),
        (
            "Hatch's build settings in hatch.toml",
            built("hatchling.build", ""),
            &[("hatch.toml", "[build.targets.wheel]\nsources = [\"src\"]\n")],
            unread,
        ),
        (
            "a hatch.toml of environments only",
            built("hatchling.build", ""),
            &[(
                "hatch.toml",
                "[envs.default]\ndependencies = [\"pytest\"]\n",
            )],
            exact,
        ),
        (
            "uv's site-packages data",
            built(
                "uv_build",
                "[tool.uv.build-backend.data]\npurelib = \"extra\"\n",
            ),
            &[],
            unread,
        ),
        (
            "Hatch's exclude",
            built(
                "hatchling.build",
                "[tool.hatch.build]\nexclude = [\"src/acme/dev\"]\n",
            ),
            &[],
            unread,
        ),
        (
            "uv's wheel-exclude",
            built(
                "uv_build",
                "[tool.uv.build-backend]\nwheel-exclude = [\"dev\"]\n",
            ),
            &[],
            unread,
        ),
        (
            "uv's scripts data",
            built(
                "uv_build",
                "[tool.uv.build-backend.data]\nscripts = \"bin\"\n",
            ),
            &[],
            exact,
        ),
    ];
    for (why, pyproject, extra, expected) in cases {
        let p = project("import_dependencies_build", pyproject, &files);
        for (path, text) in *extra {
            p.write(path, text);
        }
        assert_eq!(imp104_open_premises(&p), [*expected], "{why}");
    }
    // The backend's premise and "Runs on load" are both open for an import in a function.
    let p = project(
        "import_dependencies_build_function",
        &built("poetry.core.masonry.api", ""),
        &files,
    );
    p.write(
        "src/acme/__init__.py",
        "def run():\n    from tests.helpers import helper\n\n    return helper()\n",
    );
    assert_eq!(
        imp104_open_premises(&p),
        ["src/acme/__init__.py:2 [Development code: unread-build, Runs on load: not-run-on-load]"]
    );
}

/// PEP 810 lazy imports in each form the code can take, checked on CPython 3.15: an installation
/// holding only the package then imports `acme.report`. The reported import made `lazy`, or
/// listed in its module's `__lazy_modules__` for a target of 3.15, does not run on load. Every
/// import switched to a lazy one by the package (`sys.set_lazy_imports("all")`), a filter
/// deciding which are, and any other dynamic loading the package may run, such as a store into
/// `sys.modules` that may give the import a module, leave "No dynamic loading" open, also beside
/// a build heki does not read. Reading the mode leaves the claim exact, and so does a switch in a
/// test module the package never imports, which counts as the interpreter's setting.
#[test]
fn lazy_imports_and_dynamic_loading_leave_the_claim_open() {
    const PY315: &str =
        "[project]\nname = \"acme\"\nversion = \"0\"\nrequires-python = \">=3.15\"\n";
    let files = [
        ("src/acme/__init__.py", ""),
        ("src/acme/report.py", "from tests.helpers import helper\n"),
        ("tests/__init__.py", ""),
        ("tests/helpers.py", "def helper():\n    return 1\n"),
    ];
    let exact = "src/acme/report.py:1 []";
    let not_on_load =
        |line: u32| format!("src/acme/report.py:{line} [Runs on load: not-run-on-load]");
    let dynamic = "src/acme/report.py:1 [No dynamic loading: dynamic-loading]";
    let cases: &[(&str, (&str, &str), String)] = &[
        (
            "the import made lazy",
            (
                "src/acme/report.py",
                "lazy from tests.helpers import helper\n",
            ),
            not_on_load(1),
        ),
        (
            "the import listed in __lazy_modules__",
            (
                "src/acme/report.py",
                "__lazy_modules__ = [\"tests.helpers\"]\nfrom tests.helpers import helper\n",
            ),
            not_on_load(2),
        ),
        (
            "every import switched to a lazy one",
            (
                "src/acme/__init__.py",
                "import sys\n\nsys.set_lazy_imports(\"all\")\n",
            ),
            dynamic.to_owned(),
        ),
        (
            "a filter of lazy imports set",
            (
                "src/acme/__init__.py",
                "import sys\n\nsys.set_lazy_imports_filter(None)\n",
            ),
            dynamic.to_owned(),
        ),
        (
            "an entry of sys.modules stored",
            (
                "src/acme/__init__.py",
                "import sys\nimport types\n\nsys.modules.setdefault(\"tests.helpers\", types.ModuleType(\"tests.helpers\"))\n",
            ),
            dynamic.to_owned(),
        ),
        (
            "the mode read",
            (
                "src/acme/__init__.py",
                "import sys\n\nMODE = sys.get_lazy_imports()\n",
            ),
            exact.to_owned(),
        ),
        (
            "a switch in a test module the package never imports",
            (
                "tests/conftest.py",
                "import sys\n\nsys.set_lazy_imports(\"all\")\n",
            ),
            exact.to_owned(),
        ),
    ];
    for (why, (path, text), expected) in cases {
        let p = project("import_dependencies_lazy", PY315, &files);
        p.write(path, text);
        assert_eq!(imp104_open_premises(&p), [expected.as_str()], "{why}");
    }
    // Both premises are open for a switch beside a build heki does not read.
    let p = project(
        "import_dependencies_lazy_unread",
        &format!(
            "{PY315}\n[build-system]\nrequires = [\"pdm-backend\"]\nbuild-backend = \"pdm.backend\"\n"
        ),
        &files,
    );
    p.write(
        "src/acme/__init__.py",
        "import sys\n\nsys.set_lazy_imports(\"all\")\n",
    );
    assert_eq!(
        imp104_open_premises(&p),
        [
            "src/acme/report.py:1 [Development code: unread-build, No dynamic loading: dynamic-loading]"
        ]
    );
}

/// Python before 3.15 ignores `__lazy_modules__`, and code for an older target may also run on
/// 3.15, where the imports the list names are lazy: whether they run on load is open. The
/// `IMP104` report of a listed import leaves "Runs on load" open, and `IMP302` judges no listed
/// import.
#[test]
fn a_lazy_modules_list_for_an_older_target_leaves_the_claims_open() {
    let p = src_layout();
    p.write(
        "pyproject.toml",
        &SRC_PYPROJECT.replace(
            "name = \"acme\"\n",
            "name = \"acme\"\nrequires-python = \">=3.10\"\n",
        ),
    )
    .write(
        "src/acme/cache.py",
        "__lazy_modules__ = [\"redis\"]\nimport redis\n\n\nclass Cache:\n    pass\n",
    )
    .write(
        "src/acme/clock.py",
        "__lazy_modules__ = [\"freezegun\"]\nfrom freezegun import freeze_time, tick\n",
    )
    .write(
        "src/acme/report.py",
        "__lazy_modules__ = [\"tests.factories\"]\nfrom tests.factories import make_order\n",
    );
    assert_eq!(
        reports(&p),
        [
            "src/acme/report.py:2 IMP104 [tests.factories]",
            "src/acme/serve.py:1 IMP302 [pyyaml]",
        ]
    );
    assert_eq!(
        imp104_open_premises(&p),
        ["src/acme/report.py:2 [Runs on load: not-run-on-load]"]
    );
}

/// A `src/` or `python/` tree without packaging metadata: no `pyproject.toml` (or one that only
/// configures tools), `setup.py` or `setup.cfg` that configures setuptools. heki still names
/// the modules below the source root, and the report leaves "Package code" open.
#[test]
fn a_tree_without_packaging_metadata_leaves_package_code_open() {
    let undeclared =
        |root: &str| format!("{root}/pkg/__init__.py:1 [Package code: no-distribution]");
    for root in ["src", "python"] {
        let p = Project::new("import_dependencies_undeclared");
        std::fs::remove_file(p.dir.join("pyproject.toml")).unwrap();
        p.write(
            &format!("{root}/pkg/__init__.py"),
            "from scripts.tool import run\n",
        )
        .write("scripts/__init__.py", "")
        .write("scripts/tool.py", "def run():\n    return 1\n");
        assert_eq!(imp104_open_premises(&p), [undeclared(root)], "{root}");
        // A `pyproject.toml` of tool settings is no packaging metadata.
        p.write("pyproject.toml", "[tool.ruff]\nline-length = 100\n");
        assert_eq!(imp104_open_premises(&p), [undeclared(root)], "{root}");
        // A `setup.cfg` that configures setuptools may ship the scripts.
        p.write(
            "setup.cfg",
            "[metadata]\nname = acme\n\n[options.packages.find]\nwhere = .\n",
        );
        assert_eq!(
            imp104_open_premises(&p),
            [format!(
                "{root}/pkg/__init__.py:1 [Development code: unread-build]"
            )],
            "{root}"
        );
    }
}

/// A module below a source root that the build leaves out is no package code: `IMP104` and
/// `IMP302` give no report in it, or by its load, as no wheel holds it.
#[test]
fn a_module_the_build_leaves_out_gives_no_report() {
    let files = [
        ("src/acme.py", ""),
        ("src/tool.py", "import redis\nimport tests.helpers\n"),
        ("tests/helpers.py", ""),
    ];
    let pyproject = |modules: &str| {
        format!(
            "[project]\nname = \"acme\"\nversion = \"0\"\ndependencies = []\n\n\
             [project.optional-dependencies]\nredis = [\"redis\"]\n\n\
             [tool.setuptools]\npackage-dir = {{ \"\" = \"src\" }}\npy-modules = [{modules}]\n"
        )
    };
    let p = project(
        "import_dependencies_left_out",
        &pyproject("\"acme\", \"tool\""),
        &files,
    );
    assert_eq!(
        reports(&p),
        [
            "src/tool.py:1 IMP302 [redis]",
            "src/tool.py:2 IMP104 [tests.helpers]"
        ]
    );
    p.write("pyproject.toml", &pyproject("\"acme\""));
    assert_eq!(reports(&p), Vec::<String>::new());
}

/// Hatch's `packages` for every target, and Flit's module name, name the package as the wheel's
/// own `packages` and uv's `module-name` do.
#[test]
fn hatch_build_packages_and_flit_module_names_are_read() {
    let files = [
        ("acme_lib/__init__.py", "from tests.helpers import helper\n"),
        ("tests/__init__.py", ""),
        ("tests/helpers.py", "def helper():\n    return 1\n"),
    ];
    let built = |backend: &str, extra: &str| {
        format!(
            "[project]\nname = \"acme\"\nversion = \"0\"\n\n[build-system]\nrequires = \
             [\"backend\"]\nbuild-backend = \"{backend}\"\n{extra}"
        )
    };
    let reported = &["acme_lib/__init__.py:1 []"][..];
    for (pyproject, expected) in [
        (built("flit_core.buildapi", ""), &[][..]),
        (
            built(
                "flit_core.buildapi",
                "[tool.flit.module]\nname = \"acme_lib\"\n",
            ),
            reported,
        ),
        (
            built(
                "hatchling.build",
                "[tool.hatch.build]\npackages = [\"acme_lib\"]\n",
            ),
            reported,
        ),
        // `tests` ships too.
        (
            built(
                "hatchling.build",
                "[tool.hatch.build]\npackages = [\"acme_lib\", \"tests\"]\n",
            ),
            &[],
        ),
        // The wheel's own `packages` takes the place of the global one: `tests` ships only in
        // the other targets.
        (
            built(
                "hatchling.build",
                "[tool.hatch.build]\npackages = [\"acme_lib\", \"tests\"]\n\n\
                 [tool.hatch.build.targets.wheel]\npackages = [\"acme_lib\"]\n",
            ),
            reported,
        ),
    ] {
        let p = project("import_dependencies_named", &pyproject, &files);
        assert_eq!(imp104_open_premises(&p), expected, "{pyproject}");
    }
}

const LOCKED: &str = r#"[project]
name = "acme"
version = "0"
requires-python = ">=3.12"
dependencies = ["httpx"]

[project.optional-dependencies]
redis = ["redis"]
"#;

/// The `uv.lock` of a project `acme` with the extra `redis`: its dependencies as resolved
/// (`required`) and as uv read them from `pyproject.toml` (`read`), then the other packages, each
/// with the lines of its entry after the name.
fn uv_lock(required: &str, read: &str, packages: &[(&str, &str)]) -> String {
    let mut lock = format!(
        "version = 1\nrevision = 3\nrequires-python = \">=3.12\"\n\n\
         [[package]]\nname = \"acme\"\nversion = \"0\"\nsource = {{ editable = \".\" }}\n\
         dependencies = [{required}]\n\n[package.optional-dependencies]\n\
         redis = [{{ name = \"redis\" }}]\n\n[package.metadata]\n\
         requires-dist = [{read}, {{ name = \"redis\", marker = \"extra == 'redis'\" }}]\n"
    );
    for (name, lines) in packages {
        lock.push_str(&format!(
            "\n[[package]]\nname = \"{name}\"\nversion = \"1\"\n\
             source = {{ registry = \"https://pypi.org/simple\" }}\n{lines}\n"
        ));
    }
    lock
}

const NO_LOCK: &str = "Not installed otherwise: no-lock";
const OTHER_BUILD: &str = "Not installed otherwise: other-build";
const OF_A_COMMAND: &str = "Base module: command-module";

/// The one import of `redis` in `acme/__init__.py`: the report, exact or with what it leaves open.
fn redis_report(open: &str) -> Vec<String> {
    vec![format!("acme/__init__.py:1 [{open}]")]
}

/// The project's `uv.lock` says what installing its dependencies installs: a distribution that any
/// way through the lock reaches is no failure, and one that none reaches is an exact report.
#[test]
fn a_lock_says_whether_a_dependency_installs_the_distribution_of_an_extra() {
    let httpx = "{ name = \"httpx\" }";
    let redis = ("redis", "");
    let requires = |lines: &'static str| [("httpx", lines), redis];
    // What the lock holds, the dependencies in `pyproject.toml`, the lock, and whether the import
    // fails without the extra.
    let shapes: Vec<(&str, &str, String, bool)> = vec![
        (
            "a dependency that requires nothing",
            "\"httpx\"",
            uv_lock(httpx, httpx, &requires("")),
            true,
        ),
        (
            "the files of a dependency, as uv lists them and otherwise",
            "\"httpx\"",
            uv_lock(
                httpx,
                httpx,
                &requires(
                    "sdist = { url = \"https://a.b/c.tar.gz\", size = 1 }\nwheels = [\n    \
                     { url = \"https://a.b/c.whl\", size = 1 },\n    { url = \"https://a.b/d.whl\", \
                     hash = [\n    ] },\n]\ndependencies = [{ name = \"redis\" }]",
                ),
            ),
            false,
        ),
        (
            "a dependency of a dependency",
            "\"httpx\"",
            uv_lock(
                httpx,
                httpx,
                &[
                    ("httpx", "dependencies = [{ name = \"idna\" }]"),
                    (
                        "idna",
                        "dependencies = [{ name = \"redis\" }, { name = \"httpx\" }]",
                    ),
                    redis,
                ],
            ),
            false,
        ),
        (
            "an extra a dependency has and no one asks for",
            "\"httpx\"",
            uv_lock(
                httpx,
                httpx,
                &requires("[package.optional-dependencies]\ncache = [{ name = \"redis\" }]"),
            ),
            true,
        ),
        (
            "an extra the project asks of a dependency",
            "\"httpx[cache]\"",
            uv_lock(
                "{ name = \"httpx\", extra = [\"cache\"] }",
                "{ name = \"httpx\", extras = [\"cache\"] }",
                &requires("[package.optional-dependencies]\ncache = [{ name = \"redis\" }]"),
            ),
            false,
        ),
        (
            "an extra of the project that is a dependency of it",
            "\"httpx\", \"acme[redis]\"",
            uv_lock(
                "{ name = \"httpx\" }, { name = \"redis\" }",
                "{ name = \"httpx\" }, { name = \"acme\", extras = [\"redis\"] }",
                &requires(""),
            ),
            false,
        ),
        (
            "a requirement on some platforms",
            "\"httpx\"",
            uv_lock(
                httpx,
                httpx,
                &requires(
                    "dependencies = [{ name = \"redis\", marker = \"sys_platform == 'win32'\" }]",
                ),
            ),
            false,
        ),
        (
            "one of two versions requires it",
            "\"httpx\"",
            uv_lock(
                httpx,
                httpx,
                &[
                    ("httpx", ""),
                    ("httpx", "dependencies = [{ name = \"redis\" }]"),
                    redis,
                ],
            ),
            false,
        ),
        (
            "a dependency of an environment the lock leaves out",
            "\"httpx\", \"redis; sys_platform == 'win32'\"",
            uv_lock(
                httpx,
                "{ name = \"httpx\" }, { name = \"redis\", marker = \"sys_platform == 'win32'\" }",
                &requires(""),
            ),
            false,
        ),
        (
            "a dependency no supported Python installs",
            "\"httpx\", \"tomli; python_version < '3.11'\"",
            uv_lock(
                httpx,
                "{ name = \"httpx\" }, { name = \"tomli\", marker = \"python_full_version < '3.11'\" }",
                &requires(""),
            ),
            true,
        ),
    ];
    for (how, dependencies, lock, fails) in &shapes {
        let pyproject = LOCKED.replace("\"httpx\"", dependencies);
        for source in ["editable", "virtual", "directory"] {
            let lock = lock.replace("editable", source);
            let files = [("acme/__init__.py", "import redis\n"), ("uv.lock", &lock)];
            let p = project("import_dependencies_lock", &pyproject, &files);
            let expected = if *fails { redis_report("") } else { Vec::new() };
            assert_eq!(open_premises(&p, "IMP302"), expected, "{how} ({source})");
        }
    }
}

/// A lock heki cannot use, or that is not of this `pyproject.toml`, says nothing: the report stays
/// heuristic. Without dependencies nothing else is installed, and no lock is needed.
#[test]
fn a_report_without_a_lock_of_the_project_is_exact_only_without_dependencies() {
    let httpx = "{ name = \"httpx\" }";
    let good = uv_lock(httpx, httpx, &[("httpx", ""), ("redis", "")]);
    let own_extra = LOCKED.replace("\"httpx\"", "\"httpx\", \"acme[redis]\"");
    let of_the_extra = uv_lock(
        "{ name = \"httpx\" }",
        "{ name = \"httpx\" }, { name = \"acme\", extras = [\"redis\"] }",
        &[("httpx", "")],
    );
    let without = LOCKED.replace("\"httpx\"", "");
    let any_python = LOCKED.replace("requires-python = \">=3.12\"\n", "");
    assert_ne!(any_python, LOCKED);
    let (exact, open) = (redis_report(""), redis_report(NO_LOCK));
    let asks = |terms: &str| {
        let httpx = "requires-dist = [{ name = \"httpx\"";
        good.replace(httpx, &format!("{httpx}, {terms}"))
    };
    let unread: &[(&str, &str, Option<String>, &[String])] = &[
        (
            "the lock of the project",
            LOCKED,
            Some(good.clone()),
            &exact,
        ),
        ("no lock", LOCKED, None, &open),
        ("no TOML", LOCKED, Some("version = \n".to_owned()), &open),
        (
            "a later format",
            LOCKED,
            Some(good.replacen("version = 1", "version = 2", 1)),
            &open,
        ),
        (
            "the lock of a workspace the project is a member of",
            LOCKED,
            Some(good.replace("editable = \".\"", "editable = \"packages/acme\"")),
            &open,
        ),
        (
            "the lock of another project",
            LOCKED,
            Some(good.replace("name = \"acme\"", "name = \"other\"")),
            &open,
        ),
        (
            "a package the lock does not hold",
            LOCKED,
            Some(uv_lock(httpx, httpx, &[("redis", "")])),
            &open,
        ),
        (
            "a dependency added since",
            &LOCKED.replace("\"httpx\"", "\"httpx\", \"attrs\""),
            Some(good.clone()),
            &open,
        ),
        (
            "an extra the project depends on, changed since",
            &own_extra.replace("redis = [\"redis\"]", "redis = [\"redis\", \"hiredis\"]"),
            Some(of_the_extra.clone()),
            &open,
        ),
        (
            "an extra asked of a dependency since",
            &LOCKED.replace("\"httpx\"", "\"httpx[cache]\""),
            Some(good.clone()),
            &open,
        ),
        (
            "a dependency no longer from a URL",
            LOCKED,
            Some(asks("url = \"https://a.b/httpx-1.tar.gz\"")),
            &open,
        ),
        (
            "a marker taken out since",
            LOCKED,
            Some(asks("marker = \"sys_platform == 'win32'\"")),
            &open,
        ),
        (
            "a marker, as uv writes it",
            &LOCKED.replace(
                "\"httpx\"",
                "\"httpx; (python_version >= \\\"3.13\\\" and 'win32' == sys_platform)\"",
            ),
            Some(asks(
                "marker = \"python_full_version >= '3.13' and sys_platform == 'win32'\"",
            )),
            &exact,
        ),
        (
            "a marker of a later Python since",
            &LOCKED.replace("\"httpx\"", "\"httpx; python_version >= '3.14'\""),
            Some(asks("marker = \"python_full_version >= '3.13'\"")),
            &open,
        ),
        (
            "a marker heki does not compare",
            &LOCKED.replace("\"httpx\"", "\"httpx; os_name == 'a' or os_name == 'b'\""),
            Some(asks("marker = \"os_name == 'a' or os_name == 'b'\"")),
            &open,
        ),
        (
            "a dependency from Git",
            &format!("{LOCKED}\n[tool.uv.sources]\nhttpx = {{ git = \"https://a.b/httpx\" }}\n"),
            Some(asks("git = \"https://a.b/httpx\"")),
            &open,
        ),
        (
            "a dependency from Git since",
            &format!("{LOCKED}\n[tool.uv.sources]\nHTTPX = {{ git = \"https://a.b/httpx\" }}\n"),
            Some(good.clone()),
            &open,
        ),
        (
            "a dependency no longer from Git",
            LOCKED,
            Some(asks("git = \"https://a.b/httpx\"")),
            &open,
        ),
        (
            "a dependency for other environments since",
            &format!("{LOCKED}\n[tool.uv]\nenvironments = [\"sys_platform == 'linux'\"]\n"),
            Some(good.clone()),
            &open,
        ),
        (
            "an environment the lock is required to have since",
            &format!("{LOCKED}\n[tool.uv]\nrequired-environments = [\"os_name == 'nt'\"]\n"),
            Some(good.clone()),
            &open,
        ),
        (
            "a lock for some environments",
            LOCKED,
            Some(good.replacen(
                "version = 1\n",
                "version = 1\nsupported-markers = [\"sys_platform == 'linux'\"]\n",
                1,
            )),
            &open,
        ),
        (
            "no Python named",
            &any_python,
            Some(good.clone()),
            &exact,
        ),
        (
            "no Python named and a marker of it",
            &any_python.replace("\"httpx\"", "\"httpx\", \"tomli; python_version < '3.11'\""),
            Some(good.clone()),
            &open,
        ),
        (
            "an extra asked for by a dependency's own marker since",
            &LOCKED.replace("\"httpx\"", "\"httpx; extra == 'redis'\""),
            Some(good.clone()),
            &open,
        ),
        (
            "an override since",
            &format!("{LOCKED}\n[tool.uv]\noverride-dependencies = [\"anyio>=4\"]\n"),
            Some(good.clone()),
            &open,
        ),
        (
            "an override taken out since",
            LOCKED,
            Some(format!("{good}\n[manifest]\noverrides = [{{ name = \"anyio\" }}]\n")),
            &open,
        ),
        (
            "an extra a dependency is no longer asked for",
            LOCKED,
            Some(good.replace(
                "requires-dist = [{ name = \"httpx\" }",
                "requires-dist = [{ name = \"httpx\", extras = [\"cache\"] }",
            )),
            &open,
        ),
        (
            "an extra asked of a dependency, and its versions, as uv writes them",
            &LOCKED.replace(
                "\"httpx\"",
                "\"httpx [Http_2, cache] (>= 1, <2) ; os_name != ''\"",
            ),
            Some(good.replace(
                "requires-dist = [{ name = \"httpx\" }",
                "requires-dist = [{ name = \"httpx\", extras = [\"cache\", \"http-2\"], marker = \"os_name != ''\", specifier = \">=1,<2\" }",
            )),
            &exact,
        ),
        (
            "another version asked of a dependency since",
            &LOCKED.replace("\"httpx\"", "\"httpx>=2\""),
            Some(good.replace(
                "requires-dist = [{ name = \"httpx\" }",
                "requires-dist = [{ name = \"httpx\", specifier = \">=1\" }",
            )),
            &open,
        ),
        (
            "a dependency at a URL",
            &LOCKED.replace("\"httpx\"", "\"httpx @ https://a.b/httpx-1.tar.gz\""),
            Some(good.replace(
                "requires-dist = [{ name = \"httpx\" }",
                "requires-dist = [{ name = \"httpx\", url = \"https://a.b/httpx-1.tar.gz\" }",
            )),
            &open,
        ),
        (
            "another Python supported since",
            &LOCKED.replace(">=3.12", ">=3.10"),
            Some(good.clone()),
            &open,
        ),
        (
            "a distribution moved to another extra the project depends on",
            &own_extra.replace(
                "redis = [\"redis\"]",
                "redis = []\nother = [\"redis\"]",
            ),
            Some(of_the_extra.clone()),
            &open,
        ),
        ("no dependencies and no lock", &without, None, &exact),
        (
            "no name",
            &LOCKED.replace("name = \"acme\"", ""),
            Some(good),
            &open,
        ),
    ];
    for (how, pyproject, lock, expected) in unread {
        let p = project(
            "import_dependencies_no_lock",
            pyproject,
            &[("src/acme/__init__.py", "import redis\n")],
        );
        if let Some(lock) = lock {
            p.write("uv.lock", lock);
        }
        let expected: Vec<String> = expected.iter().map(|r| format!("src/{r}")).collect();
        assert_eq!(open_premises(&p, "IMP302"), expected, "{how}");
    }
}

/// An installed distribution named after the extra's may be another build of it, with the same
/// modules, so its report stays heuristic. The catalog knows some builds, whose module is then
/// installed, and the user's map settles any other.
#[test]
fn another_build_of_the_distribution_of_an_extra_may_provide_its_module() {
    let read = "{ name = \"httpx\" }";
    let lock = |installed: &str| {
        let requires = format!("dependencies = [{{ name = \"{installed}\" }}]");
        uv_lock(read, read, &[("httpx", &requires), (installed, "")])
    };
    let map = |listed: &str| {
        format!("{LOCKED}\n[tool.heki.imports]\nmodule-distributions = {{ redis = [{listed}] }}\n")
    };
    let cases = [
        ("redis-lite", LOCKED.to_owned(), redis_report(OTHER_BUILD)),
        ("my-redis", LOCKED.to_owned(), redis_report(OTHER_BUILD)),
        ("redislite", LOCKED.to_owned(), redis_report("")),
        ("redis-lite", map("\"redis\""), redis_report("")),
        ("redis-lite", map("\"redis\", \"redis-lite\""), Vec::new()),
    ];
    for (installed, pyproject, expected) in cases {
        let lock = lock(installed);
        let files = [("acme/__init__.py", "import redis\n"), ("uv.lock", &lock)];
        let p = project("import_dependencies_builds", &pyproject, &files);
        assert_eq!(
            open_premises(&p, "IMP302"),
            expected,
            "{installed}: {pyproject}"
        );
    }
    // Two modules of one distribution are one report, also when only one of them is settled.
    let settled = format!(
        "{LOCKED}\n[tool.heki.imports]\nmodule-distributions = {{ \"redis.asyncio\" = [\"redis\"] }}\n"
    );
    let files = [
        ("acme/__init__.py", "import redis\nimport redis.asyncio\n"),
        ("uv.lock", &lock("redis-lite")),
    ];
    let p = project("import_dependencies_one_report", &settled, &files);
    assert_eq!(open_premises(&p, "IMP302"), redis_report(OTHER_BUILD));
    // The catalog: `cv2` comes from `opencv-python` or its headless build, `pynvml` from
    // `nvidia-ml-py`.
    for (extra, installed, module) in [
        ("opencv-python", "opencv-python-headless", "cv2"),
        ("pynvml", "nvidia-ml-py", "pynvml"),
    ] {
        let pyproject = LOCKED.replace("[\"redis\"]", &format!("[\"{extra}\"]"));
        let (import, lock) = (format!("import {module}\n"), lock(installed));
        let p = project(
            "import_dependencies_catalog_builds",
            &pyproject,
            &[("acme/__init__.py", &import), ("uv.lock", &lock)],
        );
        assert_eq!(
            open_premises(&p, "IMP302"),
            Vec::<String>::new(),
            "{module}"
        );
        p.write("uv.lock", &uv_lock(read, read, &[("httpx", "")]));
        assert_eq!(open_premises(&p, "IMP302"), redis_report(""), "{module}");
    }
}

/// A command may be one of the extra, which `pyproject.toml` does not say: a report only the load
/// of a command's module, or of a package holding it, runs into stays heuristic. One the import of
/// the project's own package runs into too does not, and shows the chain from there.
#[test]
fn a_report_only_a_command_runs_into_stays_heuristic() {
    let pyproject = |name: &str, script: &str| {
        format!(
            "[project]\nname = \"{name}\"\nversion = \"0\"\ndependencies = []\n\n\
             [project.optional-dependencies]\nredis = [\"redis\"]\n\n\
             [project.scripts]\nrun = \"{script}\"\n"
        )
    };
    let import = "import redis\n";
    type Files<'a> = &'a [(&'a str, &'a str)];
    let shapes: &[(&str, &str, &str, Files<'_>, &str)] = &[
        (
            "the command's module",
            "acme",
            "acme.cli:main",
            &[("src/acme/__init__.py", ""), ("src/acme/cli.py", import)],
            OF_A_COMMAND,
        ),
        (
            "a module only the command's loads",
            "acme",
            "acme.cli:main",
            &[
                ("src/acme/__init__.py", ""),
                ("src/acme/cli.py", "import acme.serve\n"),
                ("src/acme/serve.py", import),
            ],
            OF_A_COMMAND,
        ),
        (
            "a package the project is not named like, which holds the command's module",
            "acme-tools",
            "acme.cli:main",
            &[("src/acme/__init__.py", import), ("src/acme/cli.py", "")],
            OF_A_COMMAND,
        ),
        (
            "the same package, where heki has no file of the command's module",
            "acme-tools",
            "acme.cli:main",
            &[("src/acme/__init__.py", import)],
            OF_A_COMMAND,
        ),
        (
            "the same package without a command",
            "acme-tools",
            "other:main",
            &[("src/acme/__init__.py", import), ("src/acme/cli.py", "")],
            "",
        ),
        (
            "a top-level module of the command",
            "acme",
            "serve:main",
            &[("src/acme/__init__.py", ""), ("src/serve.py", import)],
            OF_A_COMMAND,
        ),
        (
            "the project's own package",
            "acme",
            "acme.cli:main",
            &[("src/acme/__init__.py", import), ("src/acme/cli.py", "")],
            "",
        ),
    ];
    for (how, name, script, files, open) in shapes {
        let p = project(
            "import_dependencies_command",
            &pyproject(name, script),
            files,
        );
        let found = open_premises(&p, "IMP302");
        assert_eq!(found.len(), 1, "{how}: {found:?}");
        assert!(
            found[0].ends_with(&format!(" [{open}]")),
            "{how}: {found:?}"
        );
    }
    let p = project(
        "import_dependencies_command_too",
        &pyproject("acme", "acme.cli:main"),
        &[
            ("src/acme/__init__.py", "import acme.core\n"),
            ("src/acme/core.py", "import acme.cache\n"),
            ("src/acme/cache.py", import),
            ("src/acme/cli.py", "import acme.cache\n"),
        ],
    );
    assert_eq!(open_premises(&p, "IMP302"), ["src/acme/cache.py:1 []"]);
    let (message, related) = report_at(&p, "src/acme/cache.py");
    assert!(message.contains("importing `acme` loads"), "{message}");
    assert_eq!(related.len(), 2, "{related:?}");
    // A report may leave both open.
    p.write(
        "pyproject.toml",
        &pyproject("acme", "acme.cli:main")
            .replace("dependencies = []", "dependencies = [\"httpx\"]"),
    );
    p.write("src/acme/__init__.py", "");
    assert_eq!(
        open_premises(&p, "IMP302"),
        [format!("src/acme/cache.py:1 [{OF_A_COMMAND}, {NO_LOCK}]")]
    );
}

const EARLIER_REFUSAL: &str = "Not refused before: earlier-refusal";

/// A project may check an extra with a message of its own, and end the load there: an import after
/// that is one no user meets. One after a check that surely ends the load gives no report, and one
/// after any import that may be a check, of whatever distribution, no exact one.
#[test]
fn an_import_after_a_check_of_an_extra_is_no_exact_report() {
    const PYPROJECT: &str = r#"[project]
name = "acme"
version = "0"
dependencies = []

[project.optional-dependencies]
cli = ["typer", "rich"]
gui = ["opencv-python"]
headless = ["opencv-python-headless"]
redis = ["redis"]
yaml = ["PyYAML"]
other = ["toolkit-ext"]

[tool.heki.imports]
module-distributions = { toolkit = ["typer"], "toolkit.ext" = ["toolkit-ext"] }
"#;
    type Files = &'static [(&'static str, &'static str)];
    let shapes: &[(&str, Files, &str, &str)] = &[
        (
            "the package checks, and its modules import the distribution",
            &[
                (
                    "acme/__init__.py",
                    "try:\n    import cv2\nexcept ModuleNotFoundError as e:\n    if e.name != \"cv2\":\n        raise\n    raise ImportError(\"install it\") from e\n\nfrom .show import View\n",
                ),
                ("acme/show.py", "import cv2\n"),
            ],
            "",
            "gone",
        ),
        (
            "a module loaded before checks for another distribution of the extra",
            &[
                (
                    "acme/__init__.py",
                    "from .app import app\nfrom . import show\n",
                ),
                (
                    "acme/app.py",
                    "try:\n    import typer\nexcept ImportError:\n    print(\"install it\")\n    raise SystemExit(1)\n",
                ),
                ("acme/show.py", "import logging\n\nimport rich\n"),
            ],
            "",
            "gone",
        ),
        (
            "a module checks through another one",
            &[
                ("acme/__init__.py", "from . import app\nimport rich\n"),
                ("acme/app.py", "from . import show\n"),
                (
                    "acme/show.py",
                    "try:\n    import typer\nexcept ImportError as e:\n    raise ImportError(\"install acme[cli]\") from e\n",
                ),
            ],
            "",
            "gone",
        ),
        (
            "another module of the distribution",
            &[(
                "acme/__init__.py",
                "try:\n    from redis.client import Redis\nexcept ImportError:\n    raise\nfrom redis.asyncio import Redis as Later\n",
            )],
            "",
            "gone",
        ),
        (
            "an error of another class",
            &[(
                "acme/__init__.py",
                "try:\n    import typer\nexcept ModuleNotFoundError as e:\n    raise RuntimeError(\"install it\") from e\nfrom rich import print\n",
            )],
            "",
            "gone",
        ),
        (
            "a package above the module checks",
            &[
                ("acme/__init__.py", "from .ui.show import View\n"),
                (
                    "acme/ui/__init__.py",
                    "try:\n    import typer\nexcept ImportError as e:\n    raise ImportError(\"install acme[cli]\") from e\n",
                ),
                ("acme/ui/show.py", "import rich\n"),
            ],
            "",
            "gone",
        ),
        (
            "a name of a package that is another distribution's module",
            &[(
                "acme/__init__.py",
                "try:\n    from toolkit import ext\nexcept ImportError:\n    raise\nimport rich\n",
            )],
            "",
            "gone",
        ),
        (
            "the handler ends the process",
            &[(
                "acme/__init__.py",
                "import sys\ntry:\n    import typer\nexcept ImportError:\n    sys.exit(1)\nfrom typer import Typer\n",
            )],
            "acme/__init__.py:6",
            "open",
        ),
        (
            "a handler around it takes the exit",
            &[(
                "acme/__init__.py",
                "import sys\ntry:\n    try:\n        import typer\n    except ImportError:\n        sys.exit(1)\nexcept SystemExit:\n    pass\nimport rich\n",
            )],
            "acme/__init__.py:9",
            "open",
        ),
        (
            "a handler around it takes another error",
            &[(
                "acme/__init__.py",
                "try:\n    try:\n        import typer\n    except ImportError:\n        raise RuntimeError(\"install it\")\nexcept KeyError:\n    pass\nimport rich\n",
            )],
            "acme/__init__.py:8",
            "open",
        ),
        (
            "one clause ends the process, and one goes on",
            &[(
                "acme/__init__.py",
                "import sys\ntry:\n    import typer\nexcept ModuleNotFoundError:\n    sys.exit(1)\nexcept ImportError:\n    typer = None\nimport rich\n",
            )],
            "acme/__init__.py:8",
            "open",
        ),
        (
            "the handler goes on to a check",
            &[(
                "acme/__init__.py",
                "import os\ntry:\n    import typer\nexcept ImportError:\n    if \"ACME\" in os.environ:\n        raise\nimport rich\n",
            )],
            "acme/__init__.py:7",
            "open",
        ),
        (
            "a `with` block around it",
            &[(
                "acme/__init__.py",
                "from acme.app import needs\nwith needs():\n    import typer\nimport rich\n",
            )],
            "acme/__init__.py:4",
            "open",
        ),
        (
            "the module importing the one that checks takes its error",
            &[
                (
                    "acme/__init__.py",
                    "try:\n    from . import app\nexcept RuntimeError:\n    app = None\nimport rich\n",
                ),
                (
                    "acme/app.py",
                    "try:\n    import typer\nexcept ImportError:\n    raise RuntimeError(\"install it\")\n",
                ),
            ],
            "acme/__init__.py:5",
            "open",
        ),
        (
            "the package's own module, which imports the distribution",
            &[
                (
                    "acme/__init__.py",
                    "try:\n    from . import app\nexcept ImportError:\n    raise\nimport rich\n",
                ),
                ("acme/app.py", "import typer\n"),
            ],
            "acme/__init__.py:5",
            "open",
        ),
        (
            "a function",
            &[(
                "acme/__init__.py",
                "def needs():\n    try:\n        import typer\n    except ImportError:\n        raise SystemExit(1)\n\nneeds()\nimport rich\n",
            )],
            "acme/__init__.py:8",
            "open",
        ),
        (
            "a class body, with a handler around its statement",
            &[(
                "acme/__init__.py",
                "try:\n    class Cli:\n        import typer\nexcept ImportError:\n    raise RuntimeError(\"install it\")\nimport rich\n",
            )],
            "acme/__init__.py:6",
            "open",
        ),
        (
            "on a branch",
            &[
                (
                    "acme/__init__.py",
                    "import os\nif os.environ.get(\"ACME\"):\n    from . import app\nimport rich\n",
                ),
                (
                    "acme/app.py",
                    "try:\n    import typer\nexcept ImportError as e:\n    raise ImportError(\"install acme[cli]\") from e\n",
                ),
            ],
            "acme/__init__.py:4",
            "open",
        ),
        (
            "one of two names",
            &[(
                "acme/__init__.py",
                "import importlib\nimport os\ntry:\n    importlib.import_module(\"yaml\" if os.environ.get(\"ACME\") else \"typer\")\nexcept ImportError:\n    raise\nimport rich\n",
            )],
            "acme/__init__.py:7",
            "open",
        ),
        (
            "a name heki cannot read",
            &[(
                "acme/__init__.py",
                "import importlib\nimport os\nimportlib.import_module(os.environ[\"ACME\"])\nimport rich\n",
            )],
            "acme/__init__.py:4",
            "open",
        ),
        (
            "a name that starts like the package's",
            &[(
                "acme/__init__.py",
                "import importlib\nimport os\nimportlib.import_module(f\"acme{os.environ['ACME']}\")\nimport rich\n",
            )],
            "acme/__init__.py:4",
            "open",
        ),
        (
            "a package above a module the project's files lack",
            &[
                ("acme/__init__.py", "import acme.app._speed\nimport rich\n"),
                (
                    "acme/app/__init__.py",
                    "try:\n    import typer\nexcept ImportError:\n    raise\n",
                ),
            ],
            "acme/__init__.py:2",
            "open",
        ),
        (
            "a check of another extra",
            &[
                ("acme/__init__.py", "from . import app\nimport rich\n"),
                (
                    "acme/app.py",
                    "try:\n    import yaml\nexcept ImportError:\n    raise\n",
                ),
            ],
            "acme/__init__.py:2",
            "open",
        ),
        (
            "a copy of the distribution the path may not have",
            &[
                (
                    "acme/__init__.py",
                    "try:\n    import typer\nexcept ImportError as e:\n    raise ImportError(\"install acme[cli]\") from e\nimport rich\n",
                ),
                ("vendor/typer.py", ""),
            ],
            "acme/__init__.py:5",
            "open",
        ),
        (
            "a submodule `__all__` lists",
            &[
                (
                    "acme/__init__.py",
                    "__all__ = [\"app\"]\nfrom . import *\nimport rich\n",
                ),
                (
                    "acme/app.py",
                    "try:\n    import typer\nexcept ImportError as e:\n    raise ImportError(\"install acme[cli]\") from e\n",
                ),
            ],
            "acme/__init__.py:3",
            "open",
        ),
        (
            "a module of an import cycle checks after its import",
            &[
                ("acme/__init__.py", "from . import app\n"),
                (
                    "acme/app.py",
                    "from . import show\nimport rich\ntry:\n    import typer\nexcept ImportError as e:\n    raise ImportError(\"install acme[cli]\") from e\n",
                ),
                ("acme/show.py", "from . import app\n"),
            ],
            "acme/app.py:2",
            "open",
        ),
        (
            "an import listed as lazy",
            &[(
                "acme/__init__.py",
                "__lazy_modules__ = [\"typer\"]\nimport typer\nimport rich\n",
            )],
            "acme/__init__.py:3",
            "open",
        ),
        (
            "a `raise` after a look for the module",
            &[(
                "acme/__init__.py",
                "from importlib.util import find_spec\nif find_spec(\"typer\") is None:\n    raise ImportError(\"install acme[cli]\")\nimport rich\n",
            )],
            "acme/__init__.py:4",
            "open",
        ),
        (
            "a `raise` after a name the handler binds",
            &[(
                "acme/__init__.py",
                "try:\n    import typer\nexcept ImportError:\n    typer = None\nif typer is None:\n    raise ImportError(\"install acme[cli]\")\nimport rich\n",
            )],
            "acme/__init__.py:7",
            "open",
        ),
        (
            "an `assert` in a module loaded before",
            &[
                ("acme/__init__.py", "from . import app\nimport rich\n"),
                (
                    "acme/app.py",
                    "import importlib.util\nassert importlib.util.find_spec(\"typer\"), \"install acme[cli]\"\n",
                ),
            ],
            "acme/__init__.py:2",
            "open",
        ),
        (
            "the process ends after a look for the module",
            &[(
                "acme/__init__.py",
                "import importlib.util\nimport sys\nif importlib.util.find_spec(\"typer\") is None:\n    sys.exit(\"install acme[cli]\")\nimport rich\n",
            )],
            "acme/__init__.py:5",
            "open",
        ),
        (
            "a `raise` in a class body",
            &[(
                "acme/__init__.py",
                "from importlib.util import find_spec\nclass Needs:\n    if find_spec(\"typer\") is None:\n        raise ImportError(\"install acme[cli]\")\nimport rich\n",
            )],
            "acme/__init__.py:5",
            "open",
        ),
        (
            "a handler around a call",
            &[(
                "acme/__init__.py",
                "def load():\n    import typer\n\ntry:\n    load()\nexcept ImportError as e:\n    raise ImportError(\"install acme[cli]\") from e\nimport rich\n",
            )],
            "acme/__init__.py:8",
            "open",
        ),
        (
            "a handler around a call in a function",
            &[
                (
                    "acme/__init__.py",
                    "from .app import load\n\ndef needs():\n    try:\n        load()\n    except ModuleNotFoundError:\n        print(\"install acme[cli]\")\n        raise\n\nneeds()\nimport rich\n",
                ),
                ("acme/app.py", "def load():\n    import typer\n"),
            ],
            "acme/__init__.py:11",
            "open",
        ),
        (
            "an import by name in a class body",
            &[(
                "acme/__init__.py",
                "import importlib\ntry:\n    class Cli:\n        typer = importlib.import_module(\"typer\")\nexcept ImportError:\n    raise RuntimeError(\"install it\")\nimport rich\n",
            )],
            "acme/__init__.py:7",
            "open",
        ),
        (
            "an import by name in a class body, below a handler of any exception",
            &[(
                "acme/__init__.py",
                "import importlib\nimport sys\ntry:\n    class Cli:\n        typer = importlib.import_module(\"typer\")\nexcept Exception:\n    sys.exit(\"install it\")\nimport rich\n",
            )],
            "acme/__init__.py:8",
            "open",
        ),
        (
            "a `TYPE_CHECKING` under another name, which may be true",
            &[
                (
                    "acme/__init__.py",
                    "from typing import TYPE_CHECKING as flag\ndef check(flag):\n    if flag:\n        from . import app\n\ncheck(True)\nimport rich\n",
                ),
                (
                    "acme/app.py",
                    "try:\n    import typer\nexcept ImportError as e:\n    raise ImportError(\"install acme[cli]\") from e\n",
                ),
            ],
            "acme/__init__.py:7",
            "open",
        ),
        (
            "the test of a clause runs code",
            &[(
                "acme/__init__.py",
                "import sys\ndef missing():\n    sys.exit(\"install it\")\n\ntry:\n    import typer\nexcept missing():\n    pass\nimport rich\n",
            )],
            "acme/__init__.py:9",
            "open",
        ),
        (
            "the check comes later",
            &[
                ("acme/__init__.py", "import rich\nfrom . import app\n"),
                (
                    "acme/app.py",
                    "try:\n    import typer\nexcept ImportError as e:\n    raise ImportError(\"install acme[cli]\") from e\n",
                ),
            ],
            "acme/__init__.py:1",
            "exact",
        ),
        (
            "the check comes later in the module itself",
            &[(
                "acme/__init__.py",
                "import rich\ntry:\n    import typer\nexcept ImportError as e:\n    raise ImportError(\"install acme[cli]\") from e\n",
            )],
            "acme/__init__.py:1",
            "exact",
        ),
        (
            "the import loads before the check on the longer chain",
            &[
                (
                    "acme/__init__.py",
                    "from . import app\nfrom . import show\n",
                ),
                (
                    "acme/app.py",
                    "from . import show\ntry:\n    import typer\nexcept ImportError as e:\n    raise ImportError(\"install acme[cli]\") from e\n",
                ),
                ("acme/show.py", "import rich\n"),
            ],
            "acme/show.py:1",
            "exact",
        ),
        (
            "the handler goes on",
            &[(
                "acme/__init__.py",
                "try:\n    import typer\nexcept ImportError:\n    typer = None\nimport rich\n",
            )],
            "acme/__init__.py:5",
            "exact",
        ),
        (
            "a function the module calls looks for the extra and raises",
            &[(
                "acme/__init__.py",
                "import importlib.util\n\ndef needs(name):\n    if importlib.util.find_spec(name) is None:\n        raise RuntimeError(\"install acme[cli]\")\n\nneeds(\"typer\")\nimport rich\n",
            )],
            "acme/__init__.py:8",
            "open",
        ),
        (
            "a function of another module looks, and one of a third raises",
            &[
                (
                    "acme/__init__.py",
                    "from .app import needs\nneeds()\nimport rich\n",
                ),
                (
                    "acme/app.py",
                    "from .show import has\n\ndef needs():\n    if not has(\"typer\"):\n        raise RuntimeError(\"install acme[cli]\")\n",
                ),
                (
                    "acme/show.py",
                    "from importlib.util import find_spec as look\n\ndef has(name):\n    return look(name) is not None\n",
                ),
            ],
            "acme/__init__.py:3",
            "open",
        ),
        (
            "a function asks for the version of the distribution",
            &[(
                "acme/__init__.py",
                "from importlib import metadata\n\ndef needs(name):\n    if not metadata.version(name).startswith(\"1.\"):\n        raise RuntimeError(\"install acme[cli]\")\n\nneeds(\"typer\")\nimport rich\n",
            )],
            "acme/__init__.py:8",
            "open",
        ),
        (
            "a method of a class asks for the distribution",
            &[(
                "acme/__init__.py",
                "from importlib.metadata import distribution\n\nclass Needs:\n    def __init__(self, name):\n        self.found = distribution(name)\n\nNeeds(\"typer\")\nimport rich\n",
            )],
            "acme/__init__.py:8",
            "open",
        ),
        (
            "a function looks for the loader of the module",
            &[(
                "acme/__init__.py",
                "import pkgutil\n\ndef needs(name):\n    if pkgutil.find_loader(name) is None:\n        raise RuntimeError(\"install acme[cli]\")\n\nneeds(\"typer\")\nimport rich\n",
            )],
            "acme/__init__.py:8",
            "open",
        ),
        (
            "a function raises on the name a handler stored",
            &[(
                "acme/__init__.py",
                "try:\n    import typer\nexcept ImportError:\n    typer = None\n\ndef needs():\n    if typer is None:\n        raise RuntimeError(\"install acme[cli]\")\n\nneeds()\nimport rich\n",
            )],
            "acme/__init__.py:11",
            "open",
        ),
        (
            "a function of a module loaded before ends the process on a flag",
            &[
                (
                    "acme/__init__.py",
                    "from .app import needs\nneeds()\nimport rich\n",
                ),
                (
                    "acme/app.py",
                    "import sys\ntry:\n    import typer\n    more = True\nexcept ModuleNotFoundError:\n    more = False\n\ndef needs():\n    if not more:\n        sys.exit(\"install acme[cli]\")\n",
                ),
            ],
            "acme/__init__.py:3",
            "open",
        ),
        (
            "a method asserts what a handler stored",
            &[(
                "acme/__init__.py",
                "try:\n    import typer\nexcept ImportError:\n    typer = None\n\nclass Needs:\n    def __init__(self):\n        assert typer, \"install acme[cli]\"\n\nNeeds()\nimport rich\n",
            )],
            "acme/__init__.py:11",
            "open",
        ),
        (
            "a star import may bind the error the handler names",
            &[
                (
                    "acme/__init__.py",
                    "try:\n    import typer\nexcept ImportError:\n    typer = None\n\ndef needs():\n    if typer is None:\n        raise SystemExit(\"install acme[cli]\")\n\nneeds()\nimport rich\nfrom .app import *\n",
                ),
                ("acme/app.py", "ONE = 1\n"),
            ],
            "acme/__init__.py:11",
            "open",
        ),
        (
            "the module may bind the error the handler names, and the handler prints a hint",
            &[(
                "acme/__init__.py",
                "import os\n\ndef load():\n    return 1\n\ntry:\n    load()\nexcept (KeyError, ModuleNotFoundError):\n    print(\"install acme[cli]\")\nimport rich\nif \"ACME\" in os.environ:\n    ModuleNotFoundError = OSError\n",
            )],
            "acme/__init__.py:10",
            "open",
        ),
        (
            "the module may bind an error of another handler",
            &[(
                "acme/__init__.py",
                "import os\ntry:\n    size = int(\"1\")\nexcept ValueError:\n    size = 0\n\ndef needs():\n    if size == 0:\n        raise RuntimeError(\"no size\")\n\nneeds()\nimport rich\nif \"ACME\" in os.environ:\n    ValueError = OSError\n",
            )],
            "acme/__init__.py:12",
            "exact",
        ),
        (
            "a function asks the backport for the version",
            &[(
                "acme/__init__.py",
                "from importlib_metadata import version\n\ndef needs(name):\n    return version(name)\n\nneeds(\"typer\")\nimport rich\n",
            )],
            "acme/__init__.py:7",
            "open",
        ),
        (
            "a function requires the distribution",
            &[(
                "acme/__init__.py",
                "import pkg_resources\n\ndef needs(name):\n    pkg_resources.require(name)\n\nneeds(\"typer\")\nimport rich\n",
            )],
            "acme/__init__.py:7",
            "open",
        ),
        (
            "a function answers what a handler stored, and none raises",
            &[(
                "acme/__init__.py",
                "try:\n    import typer\nexcept ImportError:\n    typer = None\n\ndef has():\n    return typer is not None\n\nhas()\nimport rich\n",
            )],
            "acme/__init__.py:10",
            "exact",
        ),
        (
            "a look comes later",
            &[(
                "acme/__init__.py",
                "import rich\nfrom importlib.util import find_spec\nHAS_TYPER = find_spec(\"typer\") is not None\n",
            )],
            "acme/__init__.py:1",
            "exact",
        ),
        (
            "a function of the project has the name of a look",
            &[
                (
                    "acme/__init__.py",
                    "from .app import find_spec, version\nfind_spec(\"typer\")\nversion(\"typer\")\nimport rich\n",
                ),
                (
                    "acme/app.py",
                    "def find_spec(name):\n    return name\n\ndef version(name):\n    return name\n",
                ),
            ],
            "acme/__init__.py:4",
            "exact",
        ),
        (
            "a function raises",
            &[(
                "acme/__init__.py",
                "def color(name):\n    if name not in (\"red\", \"blue\"):\n        raise ValueError(name)\n\nimport rich\n",
            )],
            "acme/__init__.py:5",
            "exact",
        ),
        (
            "a `raise` comes later",
            &[(
                "acme/__init__.py",
                "import rich\nif rich is None:\n    raise ImportError(\"install acme[cli]\")\n",
            )],
            "acme/__init__.py:1",
            "exact",
        ),
        (
            "a handler around a call goes on",
            &[(
                "acme/__init__.py",
                "def load():\n    import typer\n\ntry:\n    load()\nexcept ImportError:\n    typer = None\nimport rich\n",
            )],
            "acme/__init__.py:8",
            "exact",
        ),
        (
            "a function's handler goes on",
            &[(
                "acme/__init__.py",
                "def color():\n    try:\n        import typer\n    except ImportError:\n        return None\n    return typer\n\nimport rich\n",
            )],
            "acme/__init__.py:8",
            "exact",
        ),
        (
            "no module the load enters checks",
            &[
                ("acme/__init__.py", "import rich\n"),
                (
                    "acme/app.py",
                    "try:\n    import typer\nexcept ImportError as e:\n    raise ImportError(\"install acme[cli]\") from e\n",
                ),
            ],
            "acme/__init__.py:1",
            "exact",
        ),
        (
            "only a type checker reads it",
            &[
                (
                    "acme/__init__.py",
                    "from typing import TYPE_CHECKING\nif TYPE_CHECKING:\n    from . import app\nimport rich\n",
                ),
                (
                    "acme/app.py",
                    "try:\n    import typer\nexcept ImportError as e:\n    raise ImportError(\"install acme[cli]\") from e\n",
                ),
            ],
            "acme/__init__.py:4",
            "exact",
        ),
        (
            "a test module checks",
            &[
                ("acme/__init__.py", "import tests\nimport rich\n"),
                (
                    "tests/__init__.py",
                    "try:\n    import typer\nexcept ImportError as e:\n    raise ImportError(\"install acme[cli]\") from e\n",
                ),
            ],
            "acme/__init__.py:2",
            "exact",
        ),
        (
            "the names of the import's own statement",
            &[(
                "acme/__init__.py",
                "try:\n    from typer import Typer, Option\nexcept Exception:\n    raise\n",
            )],
            "acme/__init__.py:2",
            "exact",
        ),
    ];
    for (how, files, at, kind) in shapes {
        let p = project("import_dependencies_refused", PYPROJECT, files);
        let expected = match *kind {
            "gone" => Vec::new(),
            "open" => vec![format!("{at} [{EARLIER_REFUSAL}]")],
            _ => vec![format!("{at} []")],
        };
        assert_eq!(open_premises(&p, "IMP302"), expected, "{how}");
    }
}

/// An import whose own handler is one of any exception has its report, and is no check of itself, but
/// one for the imports after it. So does one on the way to the reported import.
#[test]
fn an_import_is_no_earlier_refusal_of_itself() {
    let own = "try:\n    import typer\nexcept Exception as e:\n    raise RuntimeError(\"install it\") from e\nimport rich\n";
    let through = "try:\n    from . import app\nexcept Exception as e:\n    raise RuntimeError(\"install it\") from e\nimport rich\n";
    for (init, first) in [
        (own, "acme/__init__.py:2 []"),
        (through, "acme/app.py:1 []"),
    ] {
        let p = project(
            "import_dependencies_refused_itself",
            "[project]\nname = \"acme\"\nversion = \"0\"\ndependencies = []\n\n[project.optional-dependencies]\ncli = [\"typer\", \"rich\"]\n",
            &[
                ("acme/__init__.py", init),
                ("acme/app.py", "import typer\n"),
            ],
        );
        let mut expected = [
            first.to_owned(),
            format!("acme/__init__.py:5 [{EARLIER_REFUSAL}]"),
        ];
        expected.sort();
        assert_eq!(open_premises(&p, "IMP302"), expected);
    }
}

/// A dependency may install the distribution a check looks for: without a lock that says what the
/// dependencies install, the check may pass, and the import after it keeps its report.
#[test]
fn a_check_of_a_distribution_that_may_be_installed_ends_no_load() {
    let pyproject = "[project]\nname = \"acme\"\nversion = \"0\"\ndependencies = [\"requests\"]\n\n\
        [project.optional-dependencies]\ncli = [\"typer\", \"rich\"]\n";
    let init = "try:\n    import typer\nexcept ImportError:\n    raise\nimport rich\n";
    let p = project(
        "import_dependencies_refused_unsettled",
        pyproject,
        &[("acme/__init__.py", init)],
    );
    let expected = format!("acme/__init__.py:5 [{EARLIER_REFUSAL}, {NO_LOCK}]");
    assert_eq!(open_premises(&p, "IMP302"), [expected]);
}

/// A lazy import loads where its name is first read, maybe below a handler.
#[test]
fn a_report_after_a_lazy_import_stays_heuristic() {
    let pyproject = "[project]\nname = \"acme\"\nversion = \"0\"\nrequires-python = \">=3.15\"\ndependencies = []\n\n\
        [project.optional-dependencies]\ncli = [\"typer\", \"rich\"]\n";
    let init = "lazy import typer\ntry:\n    typer.Typer\nexcept ImportError:\n    raise RuntimeError(\"install it\")\nimport rich\n";
    let p = project(
        "import_dependencies_refused_lazy",
        pyproject,
        &[("acme/__init__.py", init)],
    );
    let expected = format!("acme/__init__.py:6 [{EARLIER_REFUSAL}]");
    assert_eq!(open_premises(&p, "IMP302"), [expected]);
}

/// The packages holding a command's module load first, and may check too.
#[test]
fn a_package_holding_a_command_may_refuse_to_load() {
    let pyproject = "[project]\nname = \"acme\"\nversion = \"0\"\ndependencies = []\n\n\
        [project.optional-dependencies]\ncli = [\"typer\", \"rich\"]\n\n\
        [project.scripts]\nrun = \"acme.cli.app:main\"\n";
    let files = [
        ("acme/__init__.py", ""),
        (
            "acme/cli/__init__.py",
            "try:\n    import typer\nexcept ImportError:\n    raise SystemExit(1)\n",
        ),
        ("acme/cli/app.py", "import rich\n"),
    ];
    let p = project("import_dependencies_refused_command", pyproject, &files);
    let expected = format!("acme/cli/app.py:1 [{OF_A_COMMAND}, {EARLIER_REFUSAL}]");
    assert_eq!(open_premises(&p, "IMP302"), [expected]);
}

/// An installation may lack a module on the way, or give the import a module: such a report stays
/// heuristic. Another import that fails before it leaves the claim true.
#[test]
fn an_import_an_installation_may_not_reach_leaves_a_premise_open() {
    const NOT_SHIPPED: &str = "Load chain: not-package-module";
    const CHANGED: &str = "Unchanged imports: changed-imports";
    let listed = |packages: &str| {
        format!(
            "[build-system]\nrequires = []\nbuild-backend = \"setuptools.build_meta\"\n\n\
             [tool.setuptools]\npackages = [{packages}]\n"
        )
    };
    let hatch = |setting: &str| {
        format!(
            "[build-system]\nrequires = []\nbuild-backend = \"hatchling.build\"\n\n\
             [tool.hatch.build]\n{setting}\n"
        )
    };
    let sub = [
        ("acme/__init__.py", "import acme.sub\n"),
        ("acme/sub/__init__.py", "import redis\n"),
    ];
    let init = |text: &'static str| vec![("acme/__init__.py", text)];
    type Shape<'a> = (&'a str, String, Vec<(&'a str, &'a str)>, Vec<String>);
    let at = |path: &str, line: u32, open: &str| format!("{path}:{line} [{open}]");
    let first = |line: u32, open: &str| at("acme/__init__.py", line, open);
    let shapes: Vec<Shape> = vec![
        (
            "a module on the way that the build leaves out",
            listed("\"acme\""),
            sub.to_vec(),
            vec![at("acme/sub/__init__.py", 1, NOT_SHIPPED)],
        ),
        (
            "a module on the way that the build ships",
            listed("\"acme\", \"acme.sub\""),
            sub.to_vec(),
            vec![at("acme/sub/__init__.py", 1, "")],
        ),
        (
            "a setting that may leave out a module",
            hatch("exclude = [\"sub\"]"),
            sub.to_vec(),
            vec![at("acme/sub/__init__.py", 1, NOT_SHIPPED)],
        ),
        (
            "a longer way through modules the build ships",
            listed("\"acme\""),
            vec![
                ("acme/__init__.py", "import acme.a\nimport acme.sub\n"),
                ("acme/a.py", "import acme.b\n"),
                ("acme/b.py", "import acme.c\n"),
                ("acme/c.py", "import redis\n"),
                ("acme/sub/__init__.py", "import acme.c\n"),
            ],
            vec![at("acme/c.py", 1, "")],
        ),
        (
            "imports that fail too before it, which each have to be mended",
            String::new(),
            vec![
                (
                    "acme/__init__.py",
                    "import acme._speed\nimport pytest\nimport yaml\nimport redis\nimport acme.a\n",
                ),
                ("acme/a.py", "import yaml\n"),
            ],
            vec![first(3, ""), first(4, ""), at("acme/a.py", 1, "")],
        ),
        (
            "imports switched to lazy ones",
            String::new(),
            init("import sys\n\nsys.set_lazy_imports(\"all\")\nimport redis\n"),
            vec![first(4, CHANGED)],
        ),
    ];
    for (how, settings, files, expected) in shapes {
        let pyproject = format!(
            "[project]\nname = \"acme\"\nversion = \"0\"\n\n[project.optional-dependencies]\n\
             redis = [\"redis\"]\nyaml = [\"PyYAML\"]\n\n[dependency-groups]\ntest = [\"pytest\"]\n\n{settings}"
        );
        let p = project("import_dependencies_reached", &pyproject, &files);
        assert_eq!(open_premises(&p, "IMP302"), expected, "{how}");
    }
}

/// Code of a module an installation has may give the import a module or make it wait. A load by a
/// name heki cannot read may do neither, also under a handler that names the extra, and development
/// code is not installed.
#[test]
fn only_a_change_of_what_the_import_finds_leaves_the_premise_open() {
    let of = |code: &str| {
        let extras =
            "[project]\nname = \"acme\"\n\n[project.optional-dependencies]\nredis = [\"redis\"]\n";
        let files = [
            ("acme/__init__.py", "import redis\n"),
            ("acme/plugins.py", code),
        ];
        project("import_dependencies_changed", extras, &files)
    };
    let function = |body: &str| {
        format!(
            "import builtins, importlib, importlib.machinery, importlib.util, runpy, site, sys\n\n\n\
             def run(name, value, use):\n    {body}\n"
        )
    };
    for body in [
        "sys.modules[name] = value",
        "sys.modules = {**sys.modules, name: value}",
        "use(sys.modules)",
        "use(sys)",
        "sys.path.insert(0, name)",
        "sys.meta_path.append(value)",
        "sys.path_hooks.append(value)",
        "sys.path_importer_cache.clear()",
        "use.__path__.append(name)",
        "use.__path__ = [name]",
        "builtins.__import__ = use",
        "site.addsitedir(name)",
        "use(site.addsitedir)",
        "sys.set_lazy_imports(name)",
        "use(sys.set_lazy_imports_filter)",
        "importlib.machinery.SourceFileLoader(name, name).load_module()",
        "runpy.run_path(name)",
        "exec(name)",
    ] {
        assert_eq!(
            open_premises(&of(&function(body)), "IMP302"),
            ["acme/__init__.py:1 [Unchanged imports: changed-imports]"],
            "{body}"
        );
    }
    for body in [
        "return importlib.import_module(name)",
        "try:\n        return importlib.import_module(name)\n    except ImportError as e:\n        raise ImportError(f\"acme[{name}]\") from e",
        "return __import__(name)",
        "use(importlib.import_module)",
        "return importlib.util.find_spec(name)",
        "return importlib.util.module_from_spec(importlib.util.spec_from_file_location(name, name))",
        "return importlib.reload(value)",
        "return runpy.run_module(name)",
        "value.__class__ = use",
        "setattr(value, name, use)",
        "return [use(module) for module in list(sys.modules.values())]",
        "return sys.modules.get(name)",
    ] {
        assert_eq!(
            open_premises(&of(&function(body)), "IMP302"),
            ["acme/__init__.py:1 []"],
            "{body}"
        );
    }
    let p = of(&function("return importlib.import_module(name)"));
    p.write(
        "tests/conftest.py",
        "import sys\n\nsys.modules[\"redis\"] = None\n",
    );
    assert_eq!(open_premises(&p, "IMP302"), ["acme/__init__.py:1 []"]);
}

/// The message names the lock its claim follows.
#[test]
fn a_report_by_the_lock_says_so() {
    let httpx = "{ name = \"httpx\" }";
    let lock = uv_lock(httpx, httpx, &[("httpx", "")]);
    let files = [("acme/__init__.py", "import redis\n"), ("uv.lock", &lock)];
    let p = project("import_dependencies_lock_message", LOCKED, &files);
    let start = "`<module>` imports `redis` while `acme` loads, and the project declares ";
    assert_eq!(
        report_at(&p, "acme/__init__.py").0,
        format!(
            "{start}`redis`, which provides it, only in the extra `redis`: `import acme` needs \
             it, and an installation without extras has no such distribution, as `uv.lock` resolves"
        )
    );
    p.write(
        "pyproject.toml",
        &format!(
            "{}\n[tool.heki.imports]\nmodule-distributions = {{ redis = [\"redis\", \"valkey\"] }}\n",
            LOCKED.replace("[\"redis\"]", "[\"redis\", \"valkey\"]")
        ),
    );
    assert_eq!(
        report_at(&p, "acme/__init__.py").0,
        format!(
            "{start}`redis` and `valkey`, which may provide it, only in the extra `redis`: \
             `import acme` needs one of them, and an installation without extras has no such \
             distribution, as `uv.lock` resolves"
        )
    );
}

/// The lock is part of what a cached run rests on, `--touched` takes it for a file that may change
/// any report while the rule runs, and `heki recommend`, which runs every rule, reads it whatever
/// the configuration selects.
#[test]
fn a_change_of_the_lock_reaches_every_run() {
    let httpx = "{ name = \"httpx\" }";
    let installs = |lines: &str| uv_lock(httpx, httpx, &[("httpx", lines), ("redis", "")]);
    let fails = installs("");
    let files = [("acme/__init__.py", "import redis\n"), ("uv.lock", &fails)];
    let p = project("import_dependencies_lock_runs", LOCKED, &files);
    let cached = |args: &[&str]| {
        let args = [
            &[
                "check",
                "--cache-dir",
                ".cache",
                "--output-format",
                "concise",
            ],
            args,
        ];
        p.heki(&args.concat()).1.contains(" IMP302 ")
    };
    let selected = ["--select", "IMP302", "."];
    let touched = ["--select", "IMP302", "--touched", "uv.lock", "."];
    let unselected = ["--select", "IMP104", "--touched", "uv.lock", "."];
    // The pre-commit hook passes the lock also where no rule reads it.
    let (_, _, err) = p.heki(&[&["check"], &unselected[..]].concat());
    assert!(!err.contains("uv.lock"), "{err}");
    for _ in 0..2 {
        assert!(cached(&selected));
        assert!(cached(&touched));
        assert!(!cached(&unselected));
    }
    let advice = || {
        p.heki(&[
            "recommend",
            "--cache-dir",
            ".cache",
            "--output-format",
            "json",
            ".",
        ])
        .1
    };
    assert!(!advice().contains("no-lock"), "{}", advice());
    p.write(
        "uv.lock",
        &installs("dependencies = [{ name = \"redis\" }]"),
    );
    for _ in 0..2 {
        assert!(!cached(&selected));
    }
    std::fs::remove_file(p.dir.join("uv.lock")).unwrap();
    assert!(cached(&selected));
    assert!(advice().contains("no-lock"), "{}", advice());
}
