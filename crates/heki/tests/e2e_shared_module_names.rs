//! What a run says when files of several source roots have one module name, and the check of one
//! source root at a time (docs/configuration.md, "One module name in several source roots").

mod common;

use common::Project;

const QUIET: &str = "def go() -> None:\n    pass\n";
const WAITS: &str = "import time\n\n\ndef go() -> None:\n    time.sleep(1)\n";
const HANDLER: &str = "from work import go\n\n\nasync def handler() -> None:\n    go()\n";
const LATE: &str = "import time\n\n\nasync def late() -> None:\n    time.sleep(1)\n";

/// `a/handler.py` calls the function of `a/work.py` when Python runs it, which does not wait.
fn two_roots(name: &str) -> Project {
    let p = Project::new(name);
    p.write("heki.toml", "src = [\"a\", \"b\"]\n")
        .write("a/work.py", QUIET)
        .write("a/handler.py", HANDLER)
        .write("b/work.py", WAITS);
    p
}

const MESSAGE: &str = "1 module name(s) belong to files of several source roots: `work` is a/work.py and b/work.py, \
     and heki takes b/work.py for every import of it, so reports on these files and on code that \
     imports them can be wrong or missing; check one source root at a time: \
     https://heki.koxudaxi.dev/configuration/#one-module-name-in-several-source-roots";

/// The exit code, the lines of the reports, and the warnings and notes of a concise run.
fn run(p: &Project, args: &[&str]) -> (i32, Vec<String>, Vec<String>) {
    let (code, out, err) = p.heki(&[&["check", "--output-format", "concise"], args].concat());
    let said = err.lines();
    let said = said.filter(|l| l.starts_with("warning: ") || l.starts_with("note: "));
    let sites = (out.lines()).filter_map(|l| Some(l.split_once(": ")?.0.to_owned()));
    (code, sites.collect(), said.map(str::to_owned).collect())
}

/// What a watched run says on stderr.
fn watched(p: &Project) -> String {
    let out = common::heki_command()
        .args(["check", "--watch"])
        .current_dir(&p.dir)
        .env("HEKI_WATCH_MAX_RUNS", "0")
        .output()
        .unwrap();
    String::from_utf8(out.stderr).unwrap()
}

#[test]
fn a_run_names_the_files_and_one_source_root_at_a_time_is_right() {
    let p = two_roots("shared_names_two_roots");
    p.write("heki-a.toml", "src = [\"a\"]\nextend-exclude = [\"./b\"]\n")
        .write("heki-b.toml", "src = [\"b\"]\nextend-exclude = [\"./a\"]\n")
        .write("a/b/late.py", LATE)
        .write("b/a/late.py", LATE);
    let sites = |sites: &[&str]| (sites.iter()).map(|&s| s.to_owned()).collect::<Vec<_>>();
    // Cold, then from the cache: the report on the handler is about the file Python does not
    // import.
    for _ in 0..2 {
        let found = sites(&["a/b/late.py:5:5", "a/handler.py:5:5", "b/a/late.py:5:5"]);
        let warning = format!("warning: {MESSAGE}");
        assert_eq!(run(&p, &[]), (1, found, vec![warning]));
    }
    let of_a = || run(&p, &["--config", "heki-a.toml"]);
    assert_eq!(of_a(), (1, sites(&["a/b/late.py:5:5"]), vec![]));
    let of_b = run(&p, &["--config", "heki-b.toml"]);
    assert_eq!(of_b, (1, sites(&["b/a/late.py:5:5"]), vec![]));
    p.write("a/work.py", WAITS).write("b/work.py", QUIET);
    let found = sites(&["a/b/late.py:5:5", "a/handler.py:5:5"]);
    assert_eq!(of_a(), (1, found, vec![]));
}

#[test]
fn every_format_has_the_warning() {
    let p = two_roots("shared_names_formats");
    for (format, record) in [
        ("json", String::new()),
        ("github", format!("::warning title=heki::{MESSAGE}\n")),
        ("sarif", format!("\"text\": \"{MESSAGE}\"")),
    ] {
        let (_, out, err) = p.heki(&["check", "--output-format", format]);
        assert!(out.contains(&record), "{format}: {out}");
        assert_eq!(err.matches(MESSAGE).count(), 1, "{format}: {err}");
    }
    let err = watched(&p);
    assert_eq!(err.matches(MESSAGE).count(), 1, "{err}");
}

/// The other file is the one Python imports where only its source root is on the path, also when
/// heki cannot parse it.
#[test]
fn the_other_file_is_the_one_that_defines_the_module_of_its_source_root() {
    let p = two_roots("shared_names_other");
    p.write("a/work/__init__.py", "def go(:\n")
        .write("b/work/__init__.py", WAITS);
    let named = "`work` is a/work/__init__.py and b/work/__init__.py, and heki takes b/work/__init__.py for";
    let (_, _, said) = run(&p, &[]);
    assert!(said.iter().any(|line| line.contains(named)), "{said:?}");
    let err = watched(&p);
    assert!(err.contains(named), "{err}");
}

/// The file heki takes is the one its import graph takes, also where it cannot parse that file.
#[test]
fn a_file_with_a_syntax_error_is_named_as_the_one_heki_takes() {
    let p = two_roots("shared_names_unread");
    p.write("b/work.py", "def go(:\n");
    let takes = |path: &str| {
        let (_, _, said) = run(&p, &[]);
        let named = format!("and heki takes {path} for every import of it");
        assert!(said.iter().any(|line| line.contains(&named)), "{said:?}");
        let (_, out, _) = p.heki(&["inspect", "--imports", "work", "--output-format", "json"]);
        assert!(out.contains(&format!("\"{path}\"")), "{out}");
    };
    takes("b/work.py");
    p.write("heki.toml", "src = [\"a\", \"b\", \"c\"]\n")
        .write("b/work.py", QUIET)
        .write("c/work.py", "def go(:\n");
    takes("c/work.py");
}

/// The source root of a file is the one its module name is made from: that of a package at the
/// root of one, which has no name below it, and the project root beside a detected `src`.
#[test]
fn the_source_roots_are_those_of_the_module_names() {
    let p = Project::new("shared_names_layout");
    p.write("heki.toml", "src = [\"a\", \"b\"]\n")
        .write("a/__init__.py", QUIET)
        .write("b/__init__.py", WAITS);
    let said = |start: &str| {
        let (_, _, said) = run(&p, &[]);
        assert_eq!(said.len(), 1, "{said:?}");
        assert!(said[0].starts_with(start), "{said:?}");
    };
    said(
        "warning: 1 module name(s) belong to files of several source roots: `__init__` is a/__init__.py and b/__init__.py",
    );
    std::fs::remove_dir_all(p.dir.join("a")).unwrap();
    std::fs::remove_dir_all(p.dir.join("b")).unwrap();
    p.write("heki.toml", "")
        .write("handler.py", HANDLER)
        .write("work.py", WAITS)
        .write("src/handler.py", HANDLER)
        .write("src/work.py", QUIET);
    said(
        "warning: 2 module name(s) belong to files of several source roots: `handler` is handler.py and src/handler.py, and heki takes src/handler.py for",
    );
}

/// Python imports one file of these whatever its import path is.
#[test]
fn files_of_one_source_root_and_stubs_are_no_doubt() {
    let p = Project::new("shared_names_one_root");
    p.write("heki.toml", "src = [\"a\", \"b\"]\n")
        .write("a/work.py", QUIET)
        .write("a/work/__init__.py", WAITS)
        .write("a/pkg/__init__.py", "")
        .write("a/pkg/io.py", WAITS)
        .write("a/pkg/io.pyi", QUIET)
        .write("a/pkg.io.py", QUIET)
        .write("a/conftest.py", "")
        .write("b/conftest.py", "")
        .write("b/pkg/io.pyi", QUIET)
        .write("b/typed.pyi", QUIET)
        .write("a/typed.pyi", QUIET);
    assert_eq!(run(&p, &[]), (0, vec![], vec![]));
}
