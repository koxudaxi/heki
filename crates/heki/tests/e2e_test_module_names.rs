//! The modules heki counts as test code besides pytest's default names: an app's `tests.py`
//! (Django's test runner, and pytest-django's usual `python_files`), and the files the
//! `python_files` setting of the pytest settings file in use names, below its `testpaths` when
//! one of them finds something. The rules that leave test code alone skip them, and `heki
//! recommend` lists them with the test code. A module whose name only looks like one stays
//! production code.

mod common;

use common::Project;
use serde_json::Value;
use std::collections::BTreeSet;

const BLOCKING: &str = "import time\n\n\nasync def poll():\n    time.sleep(1)\n";

/// The files a run of `args` reports `code` in, with `files` written.
fn reported(name: &str, code: &str, files: &[(&str, &str)], args: &[&str]) -> BTreeSet<String> {
    let p = Project::new(name);
    for (path, text) in files {
        p.write(path, text);
    }
    let mut all = vec!["--output-format", "json"];
    all.extend_from_slice(args);
    let (status, stdout, stderr) = p.check(&all);
    assert!(status == 0 || status == 1, "{stdout}{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    (diags.iter())
        .filter(|d| d["rule_code"] == code)
        .map(|d| d["path"].as_str().unwrap().to_owned())
        .collect()
}

fn set(paths: &[&str]) -> BTreeSet<String> {
    paths.iter().map(|p| (*p).to_owned()).collect()
}

#[test]
fn an_apps_tests_py_is_test_code_and_look_alikes_are_not() {
    let eff117 = "import threading


class Stats:
    def __init__(self) -> None:
        self._lock = threading.Lock()
        self.received = 0

    def start(self) -> None:
        threading.Thread(target=self._read, daemon=True).start()

    def _read(self) -> None:
        with self._lock:
            self.received += 1

    def reset(self) -> None:
        self.received = 0
";
    let eff118 = "import anyio


def _delete(name: str) -> None:
    print(\"deleting\", name)


async def run(name: str) -> None:
    try:
        await anyio.sleep(10)
    finally:
        await anyio.to_thread.run_sync(_delete, name)
";
    let eff106 = "import asyncio\nimport threading\n\n_lock = threading.Lock()\n\n\n\
                  async def fixture():\n    with _lock:\n        await asyncio.sleep(1)\n";
    let places = [
        "tests.py",
        "shop/tests.py",
        "shop/contests.py",
        "shop/tests_utils.py",
        "shop/testing.py",
    ];
    for (code, source, args) in [
        ("EFF101", BLOCKING, &[][..]),
        ("EFF106", eff106, &["--select", "EFF106"][..]),
        ("EFF117", eff117, &["--extend-select", "EFF117"][..]),
        ("EFF118", eff118, &["--extend-select", "EFF118"][..]),
    ] {
        let mut files = vec![("shop/__init__.py", "")];
        files.extend(places.iter().map(|p| (*p, source)));
        assert_eq!(
            reported(&format!("tests_py_{code}"), code, &files, args),
            set(&["shop/contests.py", "shop/testing.py", "shop/tests_utils.py"]),
            "{code}"
        );
    }
}

#[test]
fn relax_async_in_tests_off_checks_tests_py() {
    let files = [
        (
            "pyproject.toml",
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nrelax-async-in-tests = false\n",
        ),
        ("shop/__init__.py", ""),
        ("shop/tests.py", BLOCKING),
    ];
    assert_eq!(
        reported("tests_py_unrelaxed", "EFF101", &files, &[]),
        set(&["shop/tests.py"])
    );
}

#[test]
fn production_code_calling_into_tests_py_is_still_checked() {
    let files = [
        ("shop/__init__.py", ""),
        (
            "shop/tests.py",
            "import time\n\n\ndef slow():\n    time.sleep(1)\n",
        ),
        (
            "shop/views.py",
            "from shop.tests import slow\n\n\nasync def handler():\n    slow()\n",
        ),
    ];
    assert_eq!(
        reported("tests_py_called", "EFF101", &files, &[]),
        set(&["shop/views.py"])
    );
}

#[test]
fn python_files_of_every_pytest_settings_file() {
    for (i, (file, settings)) in [
        (
            "pyproject.toml",
            "[tool.pytest.ini_options]\npython_files = [\"check_*.py\"]\n",
        ),
        (
            "pyproject.toml",
            "[tool.pytest]\npython_files = \"check_*.py\"\n",
        ),
        ("pytest.toml", "[pytest]\npython_files = [\"check_*.py\"]\n"),
        (".pytest.toml", "[pytest]\npython_files = \"check_*.py\"\n"),
        ("pytest.ini", "[pytest]\npython_files = check_*.py\n"),
        (
            "pytest.ini",
            "[pytest] # discovery settings\npython_files = check_*.py\n",
        ),
        (
            "tox.ini",
            "[tox]\nenvlist = py\n\n[pytest] ; note\npython_files = check_*.py\n",
        ),
        (".pytest.ini", "[pytest]\npython_files = check_*.py\n"),
        (
            "tox.ini",
            "[tox]\nenvlist = py\n\n[pytest]\npython_files =\n    check_*.py\n",
        ),
        (
            "setup.cfg",
            "[metadata]\nname = t\n\n[tool:pytest]\npython_files: check_*.py\n",
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let files = [
            (file, settings),
            ("check_io.py", BLOCKING),
            ("shop/check_db.py", BLOCKING),
            ("checker.py", BLOCKING),
        ];
        assert_eq!(
            reported(&format!("python_files_{i}"), "EFF101", &files, &[]),
            set(&["checker.py"]),
            "{file}"
        );
    }
}

#[test]
fn python_files_count_only_below_testpaths() {
    let settings = "[tool.pytest.ini_options]\npython_files = [\"*.py\", \"suite/*_spec.py\"]\n\
                    testpaths = [\"suite\", \"specs\"]\n";
    let files = [
        ("pyproject.toml", settings),
        ("suite/io.py", BLOCKING),
        ("specs/suite/db_spec.py", BLOCKING),
        ("shop/models.py", BLOCKING),
        ("shop/suite/db_spec.py", BLOCKING),
    ];
    assert_eq!(
        reported("python_files_testpaths", "EFF101", &files, &[]),
        set(&["shop/models.py", "shop/suite/db_spec.py"])
    );
}

#[test]
fn testpaths_that_find_nothing_leave_the_whole_project_to_python_files() {
    for (i, (testpaths, reports)) in [
        ("[\"nonexistent_*\"]", &[][..]),
        // pytest imports the packages `--pyargs` names and searches nothing else.
        (
            "[\"suite.deep\"]\naddopts = [\"--pyargs\"]",
            &[
                "shop/check_db.py",
                "suite/check_io.py",
                "suite/deep/check_net.py",
            ],
        ),
        ("[\"nowhere\", \"shop/nowhere\", \"**/nowhere\"]", &[]),
        ("[\"nonexistent_*\", \"su*e\"]", &["shop/check_db.py"]),
        ("[\"**/deep\"]", &["shop/check_db.py", "suite/check_io.py"]),
    ]
    .into_iter()
    .enumerate()
    {
        let settings =
            format!("[tool.pytest]\npython_files = [\"check_*.py\"]\ntestpaths = {testpaths}\n");
        let files = [
            ("pyproject.toml", settings.as_str()),
            ("shop/check_db.py", BLOCKING),
            ("suite/check_io.py", BLOCKING),
            ("suite/deep/check_net.py", BLOCKING),
        ];
        assert_eq!(
            reported(&format!("testpaths_{i}"), "EFF101", &files, &[]),
            set(reports),
            "{testpaths}"
        );
    }
}

#[test]
fn python_files_are_read_as_pytest_reads_them() {
    // An array element stays whole, a string is split like a shell does, and an indented `[ab]`
    // continues `testpaths` instead of starting a section.
    for (i, (file, settings, test_code)) in [
        (
            "pyproject.toml",
            "[tool.pytest]\npython_files = [\"check *.py\"]\n",
            "check io.py",
        ),
        (
            "pytest.ini",
            "[pytest]\npython_files = \"check *.py\" other_*.py\n",
            "check io.py",
        ),
        (
            "pytest.ini",
            "[pytest]\npython_files = *.py\ntestpaths =\n    [ab]\n",
            "a/io.py",
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let files = [
            (file, settings),
            (test_code, BLOCKING),
            ("service.py", BLOCKING),
        ];
        assert_eq!(
            reported(&format!("python_files_read_{i}"), "EFF101", &files, &[]),
            set(&["service.py"]),
            "{file}"
        );
    }
}

#[test]
fn an_empty_native_pytest_table_leaves_the_choice_to_the_next_file() {
    let files = [
        ("pyproject.toml", "[tool.pytest]\n"),
        ("tox.ini", "[pytest]\npython_files = check_*.py\n"),
        ("check_io.py", BLOCKING),
        ("service.py", BLOCKING),
    ];
    assert_eq!(
        reported("python_files_empty_native", "EFF101", &files, &[]),
        set(&["service.py"])
    );
}

#[test]
fn only_the_settings_file_pytest_uses_counts() {
    // pytest takes `pytest.ini` even without a `[pytest]` section, and `pytest.ini` before
    // `pyproject.toml`.
    for (i, (first, settings)) in [
        ("pytest.ini", "# no section\n"),
        ("pytest.toml", ""),
        (
            ".pytest.toml",
            "[pytest]\npython_files = [\"other_*.py\"]\n",
        ),
        ("pytest.ini", "[pytest]\npython_files = other_*.py\n"),
        (
            "pyproject.toml",
            "[tool.pytest.ini_options]\npython_files = [\"other_*.py\"]\n",
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let files = [
            (first, settings),
            ("setup.cfg", "[tool:pytest]\npython_files = check_*.py\n"),
            ("check_io.py", BLOCKING),
        ];
        assert_eq!(
            reported(&format!("python_files_first_{i}"), "EFF101", &files, &[]),
            set(&["check_io.py"]),
            "{first}"
        );
    }
}

#[test]
fn recommend_lists_tests_py_and_configured_files_with_the_test_code() {
    let p = Project::new("tests_py_recommend");
    let call = "async def fixture(client):\n    client.run()\n    client.stop()\n";
    p.write(
        "pyproject.toml",
        "[tool.pytest.ini_options]\npython_files = [\"check_*.py\"]\n",
    )
    .write("shop/__init__.py", "")
    .write("shop/tests.py", call)
    .write("shop/contests.py", call)
    .write("check_io.py", call);
    let (_, out, err) = p.heki(&["recommend", "--all"]);
    let rows: Vec<&str> = (out.lines())
        .skip_while(|l| !l.starts_with("  calls heki does not resolve: "))
        .skip(2)
        .take_while(|l| l.starts_with("    "))
        .collect();
    assert_eq!(rows.len(), 2, "{out}{err}");
    assert!(
        rows[0].trim_start().starts_with("shop.contests.fixture"),
        "{out}{err}"
    );
    assert_eq!(
        rows[1],
        "    2 row(s) in tests, samples or vendored code (check_io.fixture, shop.tests.fixture)",
        "{out}{err}"
    );
}
