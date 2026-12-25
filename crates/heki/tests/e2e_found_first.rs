//! Imports that Python may find another file for than the one heki names: a module beside the
//! script it runs, beside a test or a `conftest.py`, or in the directory that holds the importing
//! package.

mod common;

use common::{Project, tiered_code};

const WAITS: &str = "import time\n\n\ndef load():\n    time.sleep(1)\n";
const QUIET: &str = "def load():\n    print(\"quiet\")\n";
const RUN: &str = "from store import load\n\n\nasync def handler():\n    load()\n";

/// A project that checks test code as other code.
fn project(name: &str, files: &[(&str, &str)]) -> Project {
    let p = Project::new(name);
    p.write("heki.toml", "[lint]\nrelax-async-in-tests = false\n");
    for (rel, text) in files {
        p.write(rel, text);
    }
    p
}

/// The reports of `heki check` with `args`, the heuristic ones too: `path:line CODE`.
fn reports(p: &Project, args: &[&str]) -> Vec<String> {
    let args = [&["check", "--heuristic", "--output-format", "json"], args].concat();
    let (_, out, err) = p.heki(&args);
    let found: Vec<serde_json::Value> = serde_json::from_str(&out).expect(&err);
    let report = |d: &serde_json::Value| {
        let path = d["path"].as_str().unwrap();
        format!("{path}:{} {}", d["line"], tiered_code(d))
    };
    found.iter().map(report).collect()
}

/// `import store` and what it holds, `files` written: whether heki follows it into the waiting
/// `store` of the source root, from each importer.
#[test]
fn an_import_two_files_answer_names_none() {
    type Shape<'a> = (&'a str, &'a [(&'a str, &'a str)], &'a [&'a str]);
    let shapes: &[Shape<'_>] = &[
        (
            "a module beside the script",
            &[
                ("src/store.py", WAITS),
                ("scripts/store.py", QUIET),
                ("scripts/run.py", RUN),
                ("src/other.py", RUN),
                ("top.py", RUN),
            ],
            &["src/other.py:5 EFF101", "top.py:5 EFF101"],
        ),
        (
            "a package beside the script",
            &[
                ("src/store.py", WAITS),
                ("scripts/store/__init__.py", QUIET),
                ("scripts/run.py", RUN),
            ],
            &[],
        ),
        (
            "a script in a directory below the one with the module",
            &[
                ("src/store.py", WAITS),
                ("scripts/store.py", QUIET),
                ("scripts/daily/run.py", RUN),
            ],
            &["scripts/daily/run.py:5 EFF101"],
        ),
        (
            "a plain directory, which yields to the package of the source root",
            &[
                ("src/store/__init__.py", WAITS),
                ("scripts/store/notes.py", QUIET),
                ("scripts/run.py", RUN),
            ],
            &["scripts/run.py:5 EFF101"],
        ),
        (
            "a stub beside the script, which Python does not run",
            &[
                ("src/store.py", WAITS),
                ("scripts/store.pyi", "def load() -> None: ...\n"),
                ("scripts/run.py", RUN),
            ],
            &["scripts/run.py:5 EFF101"],
        ),
        (
            "a module without the submodule the import names",
            &[
                ("src/store/db.py", WAITS),
                ("scripts/store.py", QUIET),
                ("scripts/run.py", &RUN.replace("store", "store.db")),
            ],
            &["scripts/run.py:5 EFF101"],
        ),
        (
            "directories without `__init__.py` on both sides",
            &[
                ("src/store/db.py", WAITS),
                ("scripts/store/db.py", QUIET),
                ("scripts/run.py", &RUN.replace("store", "store.db")),
                (
                    "scripts/late.py",
                    "from store import db\n\n\nasync def handler():\n    db.load()\n",
                ),
            ],
            &[],
        ),
        (
            "two files of one name, each found by the scripts beside it",
            &[
                ("store.py", WAITS),
                ("run.py", RUN),
                ("src/store.py", QUIET),
                ("src/run_in_src.py", RUN),
                ("scripts/run_elsewhere.py", RUN),
            ],
            &["run.py:5 EFF101"],
        ),
        (
            "two files of one name, the nearer one in a plain directory that yields to a package",
            &[
                ("pkg/store/__init__.py", WAITS),
                ("src/pkg/__init__.py", ""),
                ("src/pkg/store.py", QUIET),
                ("run.py", &RUN.replace("store", "pkg.store")),
            ],
            &[],
        ),
        (
            "two files of one name, both in plain directories",
            &[
                ("pkg/store/__init__.py", WAITS),
                ("src/pkg/store.py", QUIET),
                ("run.py", &RUN.replace("store", "pkg.store")),
            ],
            &["run.py:5 EFF101"],
        ),
        (
            "a test beside the module",
            &[
                ("src/store.py", WAITS),
                ("tests/store.py", QUIET),
                ("tests/test_load.py", RUN),
                ("tests/unit/test_load.py", RUN),
            ],
            &["tests/unit/test_load.py:5 EFF101"],
        ),
        (
            "a test below the directory of a `conftest.py`",
            &[
                ("src/store.py", WAITS),
                ("tests/store.py", QUIET),
                ("tests/conftest.py", ""),
                ("tests/unit/test_load.py", RUN),
            ],
            &[],
        ),
        (
            "a package of the same name below another directory",
            &[
                ("app/__init__.py", ""),
                ("app/store.py", WAITS),
                ("app/views.py", &RUN.replace("store", "app.store")),
                ("services/pay/app/__init__.py", ""),
                ("services/pay/app/store.py", QUIET),
                (
                    "services/pay/app/views.py",
                    &RUN.replace("store", "app.store"),
                ),
                ("services/pay/app/api/__init__.py", ""),
                (
                    "services/pay/app/api/views.py",
                    &RUN.replace("store", "app.store"),
                ),
            ],
            &["app/views.py:5 EFF101"],
        ),
        (
            "a package with a module of the name",
            &[
                ("src/store.py", WAITS),
                ("src/pkg/__init__.py", ""),
                ("src/pkg/store.py", QUIET),
                ("src/pkg/views.py", RUN),
            ],
            &["src/pkg/views.py:5 EFF101"],
        ),
    ];
    for (i, (shape, files, expected)) in shapes.iter().enumerate() {
        let p = project(&format!("found_first_{i}"), files);
        assert_eq!(reports(&p, &[]), *expected, "{shape}");
    }
}

/// Every form of the import, and every use of what it binds.
#[test]
fn no_form_of_the_import_is_followed() {
    let store = "import time\n\n\nclass Store:\n    def load(self):\n        time.sleep(1)\n\n\n\
                 def load():\n    time.sleep(1)\n\n\nSTORE = Store()\n";
    let p = project("found_first_forms", &[("src/store.py", store)]);
    let run = |body: &str| format!("{body}\n");
    for (import, call) in [
        ("import store", "store.load()"),
        ("import store as s", "s.load()"),
        ("from store import load", "load()"),
        ("from store import *", "load()"),
        ("from store import Store", "Store().load()"),
        ("from store import STORE", "STORE.load()"),
        (
            "from store import Store\n\n\nclass Own(Store):\n    pass",
            "Own().load()",
        ),
    ] {
        let text = run(&format!("{import}\n\n\nasync def handler():\n    {call}"));
        p.write("scripts/run.py", &text);
        assert_eq!(reports(&p, &[]).len(), 1, "{import}");
        p.write("scripts/store.py", store);
        assert_eq!(reports(&p, &[]), [""; 0], "{import}");
        std::fs::remove_file(p.dir.join("scripts/store.py")).unwrap();
    }
    p.write("scripts/store.py", store);
    for text in [
        // In a function, and in an annotation.
        "async def handler():\n    from store import load\n\n    load()\n",
        "from store import Store\n\n\nasync def handler(store: Store):\n    store.load()\n",
    ] {
        p.write("scripts/run.py", text);
        assert_eq!(reports(&p, &[]), [""; 0], "{text}");
    }
    // Whichever file it is, the function loads a module of this name.
    p.write("scripts/run.py", "def handler():\n    import store\n");
    let (_, out, err) = p.heki(&["inspect", "scripts/run.py::handler"]);
    assert!(out.contains("sys.modules[\"store\"]"), "{out}{err}");
    // The name shadows the builtin all the same.
    p.write("src/files.py", "def open(name):\n    return name\n")
        .write("scripts/files.py", "def open(name):\n    return name\n");
    for import in ["from files import open", "from files import *"] {
        let text = format!("{import}\n\n\nasync def handler():\n    open(\"a\").read()\n");
        p.write("scripts/run.py", &text);
        assert_eq!(reports(&p, &[]), [""; 0], "{import}");
    }
}

/// A contract on the class of the source root says nothing of the class such an import names, and
/// one on the import itself reports it as before, without certainty.
#[test]
fn contracts_take_the_import_as_unproved() {
    let store = "class Store:\n    def __init__(self):\n        self.items = {}\n\n    def put(self, key):\n        self.items[key] = 1\n";
    let p = project(
        "found_first_contracts",
        &[
            ("src/store.py", store),
            (
                "scripts/run.py",
                "from store import Store\n\nstore = Store()\nstore.items[\"a\"] = 1\n",
            ),
        ],
    );
    p.write(
        "heki.toml",
        "[[write-owners]]\nname = \"items\"\ntargets = [\"store.Store.items\"]\nallowed-writers = [\"store.Store.*\"]\n\n\
         [[import-boundaries]]\nname = \"no-store\"\nimporters = [\"scripts.*\"]\nforbid-imports = [\"store\"]\n",
    );
    let tiers = |p: &Project| {
        let (_, out, err) = p.heki(&["check", "--output-format", "json"]);
        let found: Vec<serde_json::Value> = serde_json::from_str(&out).expect(&err);
        let label = |d: &serde_json::Value| format!("{} {}", d["rule_code"], d["certainty"]);
        found.iter().map(label).collect::<Vec<_>>()
    };
    assert_eq!(
        tiers(&p),
        ["\"IMP201\" \"exact\"", "\"MUT201\" \"heuristic\""]
    );
    p.write("scripts/store.py", store);
    assert_eq!(tiers(&p), ["\"IMP201\" \"heuristic\""]);
}

/// The answer changes with the files of the project: a warm run judges the script again when the
/// module beside it comes or goes.
#[test]
fn a_warm_run_judges_the_script_again() {
    let p = project(
        "found_first_warm",
        &[("src/store.py", WAITS), ("scripts/run.py", RUN)],
    );
    let cache = p.dir.join(".heki_cache");
    let run = |way: &str, count: usize| {
        let args = ["check", "--output-format", "concise"];
        let ((_, out, err), took) = p.heki_incrementally(&cache, &args);
        assert!(took.starts_with(way), "{took}");
        assert_eq!(out.matches("EFF101").count(), count, "{out}{err}");
    };
    run("cold", 1);
    p.write("scripts/store.py", QUIET);
    run("cold", 0);
    std::fs::remove_file(p.dir.join("scripts/store.py")).unwrap();
    run("hit", 1);
}
