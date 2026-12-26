//! The line of a text run of `heki check` on the imports heki does not follow because the files
//! they name are below directories that are no source root (docs/configuration.md, "Module names
//! follow the source roots"), and its annotation in the `github` format.

mod common;

use common::{Project, heki_command, output};

const NEXT: &str = "Next: `heki check --select ALL`";
const BACKEND: &str = "10 import(s) name files below `backend`, which is no source root, so heki did not follow \
     them: set `src = [\"backend\"]` in `heki.toml`, or under `[tool.heki]` in \
     `pyproject.toml`\n";
const PLACE: &str = " in `heki.toml`, or under `[tool.heki]` in `pyproject.toml`";
const RATES: &str = "import requests


def fetch_rate(currency: str) -> float:
    return requests.get(f\"https://rates.example/{currency}\", timeout=5).json()[\"rate\"]
";
const ROUTE: &str = "from shop.rates import fetch_rate


async def quote(amount: float, currency: str) -> float:
    return amount * fetch_rate(currency)
";

/// An application in `backend/` whose files import its package `shop` as a top-level one, with
/// `routes` such imports.
fn shop(name: &str, routes: usize) -> Project {
    let p = Project::new(name);
    p.write("backend/shop/__init__.py", "")
        .write("backend/shop/rates.py", RATES);
    for i in 0..routes {
        p.write(&format!("backend/shop/route_{i}.py"), ROUTE);
    }
    p
}

/// The last lines of stderr after the summary, of a run that shows no report.
fn notes(err: &str) -> &str {
    err.split_once("no reports.\n").expect(err).1
}

#[test]
fn a_run_names_the_src_key_that_makes_heki_follow_the_imports() {
    let p = shop("missed_roots_backend", 10);
    // Cold, then from the cache.
    let (code, out, err) = p.heki(&["check"]);
    assert_eq!((code, out.as_str(), notes(&err)), (0, "", BACKEND));
    // The key the line gives: heki follows the imports, and the line is gone.
    p.write("heki.toml", "src = [\"backend\"]\n");
    let (code, out, err) = p.heki(&["check", "--output-format", "concise"]);
    assert_eq!((code, out.matches("EFF101").count()), (1, 10), "{out}");
    assert!(!err.contains("source root"), "{err}");
}

/// One warning at no file, which leaves the exit code as it is, also from the cache.
#[test]
fn the_github_format_has_the_line_as_a_warning() {
    let p = shop("missed_roots_github", 10);
    let annotation = format!("::warning title=heki::{BACKEND}");
    let github = ["check", "--output-format", "github"];
    for _ in 0..2 {
        assert_eq!(p.heki(&github), (0, annotation.clone(), String::new()));
    }
    let (code, _, _) = p.heki(&[&github[..], &["--fail-on", "warning"]].concat());
    assert_eq!(code, 0);
    // After the reports.
    p.write(
        "job.py",
        "import time\n\n\nasync def job() -> None:\n    time.sleep(1)\n",
    );
    let (code, out, _) = p.heki(&github);
    assert_eq!(code, 1, "{out}");
    let (report, line) = out.split_once('\n').expect(&out);
    assert!(report.starts_with("::error file=job.py,line=5,"), "{out}");
    assert_eq!(line, annotation);
    p.write("heki.toml", "src = [\"backend\"]\n");
    let (_, out, _) = p.heki(&github);
    assert!(!out.contains("source root"), "{out}");
}

#[test]
fn the_line_comes_with_reports_and_in_a_configured_project() {
    let p = shop("missed_roots_reports", 10);
    p.write("heki.toml", "").write(
        "job.py",
        "import time\n\n\nasync def job() -> None:\n    time.sleep(1)\n",
    );
    let (code, out, err) = p.heki(&["check"]);
    assert_eq!((code, out.matches("EFF101").count()), (1, 1), "{out}");
    // Its settings are in one file, so the line names none.
    let line = BACKEND.replace(PLACE, "");
    assert!(err.contains(&format!("\n\n{line}")), "{err}");
    assert!(!err.contains(NEXT), "{err}");
    // Files to report on: heki analyzes the whole project all the same.
    let (_, _, err) = p.heki(&["check", "--touched", "job.py"]);
    assert!(err.contains(&line), "{err}");
    let (_, _, err) = p.heki(&["check", "job.py"]);
    assert!(err.contains(&line), "{err}");
    // The settings of another file, and those of a table.
    std::fs::remove_file(p.dir.join("heki.toml")).unwrap();
    p.write("ci.toml", "");
    let (_, _, err) = p.heki(&["check", "--config", "ci.toml"]);
    assert!(err.contains(&line), "{err}");
    p.write("pyproject.toml", "[tool.heki.lint]\n");
    let (_, _, err) = p.heki(&["check"]);
    assert!(err.contains(&line), "{err}");
    // A `pyproject.toml` without heki settings.
    p.write("pyproject.toml", "[project]\nname = \"t\"\n");
    let (_, _, err) = p.heki(&["check"]);
    assert!(err.contains(BACKEND), "{err}");
}

#[test]
fn runs_that_say_nothing_of_missed_source_roots() {
    let p = shop("missed_roots_silent", 10);
    let (_, out, err) = p.heki(&["check", "--output-format", "json"]);
    assert_eq!((out.trim(), err.as_str()), ("[]", ""));
    let (_, out, err) = p.heki(&["check", "--output-format", "sarif"]);
    assert!(!out.contains("source root") && err.is_empty(), "{out}{err}");
    // A count of part of the project.
    p.write("tool.py", "import os\n");
    let (_, _, err) = p.heki(&["check", "backend"]);
    assert!(!err.contains("source root"), "{err}");

    // Ten of 1,010 imports.
    let rare = shop("missed_roots_rare", 10);
    rare.write("util.py", "x = 1\n")
        .write("many.py", &"from util import x\n".repeat(1_000));
    let (_, _, err) = rare.heki(&["check"]);
    assert!(notes(&err).starts_with(NEXT), "{err}");

    let top = Project::new("missed_roots_top");
    top.write("shop/__init__.py", "")
        .write("shop/rates.py", "def fetch_rate() -> int:\n    return 1\n");
    for i in 0..10 {
        let route = "from shop.rates import fetch_rate\n";
        top.write(&format!("shop/route_{i}.py"), route);
    }
    let (_, _, err) = top.heki(&["check"]);
    assert!(notes(&err).starts_with(NEXT), "{err}");
}

/// Adds `count` services that each hold a `utils.py`, which `files` files beside it import as
/// `utils`.
fn add_services(p: &Project, count: usize, files: usize) {
    for s in 0..count {
        p.write(&format!("svc_{s}/utils.py"), "x = 1\n");
        for i in 0..files {
            p.write(&format!("svc_{s}/job_{s}_{i}.py"), "from utils import x\n");
        }
    }
}

#[test]
fn a_directory_heki_recommend_refuses_is_named_with_its_reason() {
    // Contracts name the module of the one directory.
    let p = shop("missed_roots_refused", 10);
    p.write(
        "heki.toml",
        "[[effect-boundaries]]\nname = \"rates\"\nscopes = [\"backend.shop.rates\"]\nforbid = [\"blocking-db\"]\n",
    );
    let (_, _, err) = p.heki(&["check"]);
    let line = "10 import(s) name files below `backend`, which is no source root, so heki did not \
                follow them. `heki recommend` keeps `backend` out of `src`: ";
    let (_, reason) = notes(&err).split_once(line).expect(&err);
    let (_, advice, _) = p.heki(&["recommend", "--all"]);
    let reason = reason.trim_end();
    assert!(!reason.contains('\n'), "{err}");
    assert!(
        advice.contains(&format!("stays out: {reason}\n")),
        "{advice}"
    );
}

#[test]
fn directories_that_spell_the_same_name_get_no_key() {
    let p = Project::new("missed_roots_services");
    add_services(&p, 4, 3);
    let (_, _, err) = p.heki(&["check"]);
    assert_eq!(
        notes(&err),
        "12 import(s) name files below `svc_0`, `svc_1`, `svc_2`, ..., which are no source \
         roots, so heki did not follow them. `heki recommend` keeps `svc_0` out of `src`: \
         `utils.x` in svc_1/job_1_0.py would name `x` of svc_0/utils.py below source root \
         `svc_0`, not the one of svc_1/job_1_0.py: heki cannot tell it is the file meant\n"
    );
    // Beside a directory that may enter `src`.
    let p = shop("missed_roots_some_refused", 10);
    add_services(&p, 2, 3);
    let (_, _, err) = p.heki(&["check"]);
    let more = "6 more name files below `svc_0`, `svc_1`, which `heki recommend` keeps out of \
                `src`";
    assert_eq!(notes(&err), format!("{}. {more}\n", BACKEND.trim_end()));
}

#[test]
fn several_directories_are_one_line_with_the_largest_first() {
    let p = shop("missed_roots_several", 10);
    p.write("src/acme/__init__.py", "")
        .write("tools/lib/a.py", "x = 1\n");
    for i in 0..4 {
        p.write(&format!("tools/run_{i}.py"), "from lib.a import x\n");
    }
    let (_, _, err) = p.heki(&["check"]);
    // The source root heki detects stays in the key, as `src` turns the detection off.
    assert_eq!(
        notes(&err),
        "14 import(s) name files below `backend`, `tools`, which are no source roots, so heki did \
         not follow them: set `src = [\"src\", \"backend\", \"tools\"]` in `heki.toml`, or under \
         `[tool.heki]` in `pyproject.toml`\n"
    );
}

/// The trial tries the first eight directories by imports.
#[test]
fn a_directory_past_those_tried_stays_out_of_the_key() {
    let p = Project::new("missed_roots_past_the_trials");
    for i in 0..9 {
        p.write(&format!("d{i}/mod_{i}.py"), "x = 1\n");
        for name in ["run", "go"] {
            let text = format!("from mod_{i} import x\n");
            p.write(&format!("d{i}/{name}_{i}.py"), &text);
        }
    }
    let (_, _, err) = p.heki(&["check"]);
    assert_eq!(
        notes(&err),
        "16 import(s) name files below `d0`, `d1`, `d2`, ..., which are no source roots, so heki \
         did not follow them: set `src = [\"d0\", \"d1\", \"d2\", \"d3\", \"d4\", \"d5\", \"d6\", \
         \"d7\"]` in `heki.toml`, or under `[tool.heki]` in `pyproject.toml`. 2 more name files \
         below `d8`, which `heki recommend` keeps out of `src`\n"
    );
}

/// Each edit against the cache the runs before it left: [`Project::heki_incrementally`] compares
/// the output with that of a run without a cache.
#[test]
fn a_warm_run_prints_the_line_a_cold_run_prints() {
    let p = shop("missed_roots_warm", 10);
    let cache = p.dir.join(".heki_cache");
    let run = |way: &str, line: &str| {
        let ((_, _, err), took) = p.heki_incrementally(&cache, &["check"]);
        assert!(took.starts_with(way), "{took}");
        assert!(err.contains(line), "{line}: {err}");
    };
    let count = |n: usize| format!("{n} import(s) name files below `backend`, which is");
    run("cold", &count(10));
    run("hit", &count(10));
    // The imports stay as they were.
    p.write("backend/shop/route_0.py", &format!("# a note\n{ROUTE}"));
    run("warm", &count(10));
    p.write(
        "backend/shop/route_0.py",
        &format!("import shop.rates\n{ROUTE}"),
    );
    run("warm", &count(11));
    p.write("backend/shop/route_10.py", ROUTE);
    run("warm", &count(12));
    p.write("backend/shop/route_10.py", "def broken(:\n");
    run("warm", &count(11));
    // A file heki can read no longer.
    std::fs::write(p.dir.join("backend/shop/route_9.py"), b"\xff\xfe\xff").unwrap();
    run("warm", &count(10));
    // The files that import, without those they name.
    for gone in ["__init__.py", "rates.py", "route_9.py", "route_10.py"] {
        std::fs::remove_file(p.dir.join("backend/shop").join(gone)).unwrap();
    }
    run("warm", NEXT);
}

/// A contract that names a definition by the directory's name keeps the directory out in a warm
/// run too, whether the definition is there or not.
#[test]
fn a_warm_run_judges_the_names_of_contracts_again() {
    let p = shop("missed_roots_warm_contract", 10);
    p.write(
        "heki.toml",
        "[[write-owners]]\nname = \"rates\"\ntargets = [\"backend.shop.rates.Rate.value\"]\nallowed-writers = []\n",
    );
    let cache = p.dir.join(".heki_cache");
    let class = format!(
        "{RATES}\n\nclass Rate:\n    def __init__(self) -> None:\n        self.value = 1\n"
    );
    for (rates, way) in [(RATES, "cold"), (class.as_str(), "warm"), (RATES, "warm")] {
        p.write("backend/shop/rates.py", rates);
        let ((_, _, err), took) = p.heki_incrementally(&cache, &["check"]);
        assert!(took.starts_with(way), "{took}");
        assert!(
            err.contains("10 import(s) name files below `backend`"),
            "{err}"
        );
    }
}

#[test]
fn a_first_run_that_shows_nothing_prints_at_most_three_lines() {
    let p = shop("missed_roots_three_lines", 10);
    // A heuristic report, which the run counts and does not show.
    p.write(
        "delays.py",
        "import time\n\n\nasync def handler(delay: float) -> None:\n    time.sleep(delay)\n",
    );
    let (code, out, err) = output(heki_command().arg("check").current_dir(&p.dir));
    assert_eq!((code, out.as_str()), (0, ""));
    let lines: Vec<&str> = err.lines().collect();
    assert_eq!(lines.len(), 3, "{err}");
    assert!(
        lines[1].starts_with("Not shown: 1 heuristic report(s)"),
        "{err}"
    );
    assert_eq!(format!("{}\n", lines[2]), BACKEND);
}

/// One import that heki does not follow is a line in a project with few imports of its own.
#[test]
fn one_missed_import_in_a_small_project() {
    let p = shop("missed_roots_one", 1);
    let (_, _, err) = p.heki(&["check"]);
    assert_eq!(notes(&err), BACKEND.replacen("10", "1", 1));
}

/// A project whose code in `src/`, no package, is imported by its path from the project root,
/// `routes` times.
fn by_path(name: &str, routes: usize) -> Project {
    let p = Project::new(name);
    p.write("src/shop/__init__.py", "")
        .write("src/shop/rates.py", RATES);
    for i in 0..routes {
        p.write(
            &format!("src/shop/route_{i}.py"),
            &ROUTE.replace("shop.rates", "src.shop.rates"),
        );
    }
    p
}

/// What heki says of `count` such imports, with where the key goes.
fn by_path_line(count: usize, place: &str) -> String {
    format!(
        "{count} import(s) name files below `src` by their path from the project root \
         (`src.shop.rates`), and heki does not follow them. With `src = [\".\"]`{place} it does, \
         and names every module by that path: `shop.rates` is then `src.shop.rates`, also in \
         contracts and baselines"
    )
}

/// heki names the files below `src` from there. Where imports name them from the project root, each
/// command says so and what the setting does that names them so, and none proposes it.
#[test]
fn imports_by_the_path_from_the_project_root() {
    let p = by_path("missed_by_path", 3);
    let (code, out, err) = p.heki(&["check"]);
    let line = format!("{}\n", by_path_line(3, &format!("{PLACE},")));
    assert_eq!((code, out.as_str(), notes(&err)), (0, "", line.as_str()));
    let line = by_path_line(3, "");
    let (_, advice, _) = p.heki(&["recommend", "--all"]);
    assert!(advice.contains(&format!("\n  {line}\n")), "{advice}");
    // `src` in the block, or as a directory tried.
    assert!(!advice.contains("\nsrc = "), "{advice}");
    assert!(!advice.contains("source root `"), "{advice}");
    let (_, out, _) = p.heki(&["recommend", "--output-format", "json"]);
    let report: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(
        report["blind_spots"]["imports_by_path"],
        serde_json::json!({
            "imports": 3,
            "directories": ["src"],
            "example": "src.shop.rates",
            "named_now": "shop.rates",
            "no_longer_followed": 0,
        })
    );
    // The names are of the project, not of a library `src`.
    assert_eq!(report["blind_spots"]["uncatalogued"], serde_json::json!([]));
    let (code, out, err) = p.heki(&["init", "--yes"]);
    assert_eq!(code, 0, "{err}");
    assert!(format!("{out}{err}").contains(&line), "{out}{err}");
    let written = std::fs::read_to_string(p.dir.join("heki.toml")).unwrap();
    assert!(!written.contains("src = "), "{written}");
    // A configured project, then the setting: heki follows the imports.
    p.write("heki.toml", "");
    let (_, _, err) = p.heki(&["check"]);
    assert_eq!(notes(&err), format!("{line}\n"));
    p.write("heki.toml", "src = [\".\"]\n");
    let (code, out, err) = p.heki(&["check", "--output-format", "concise"]);
    assert_eq!((code, out.matches("EFF101").count()), (1, 3), "{out}");
    assert!(!err.contains("import(s)"), "{err}");
}

/// Where the project writes both spellings, the line says how many imports the key would lose, and
/// they are the ones heki no longer follows with it.
#[test]
fn the_imports_the_key_would_stop_following() {
    let p = by_path("missed_by_path_lost", 3);
    p.write("heki.toml", "")
        .write("src/shop/late_0.py", ROUTE)
        .write("src/shop/late_1.py", ROUTE);
    let reports = |p: &Project| {
        let (_, out, err) = p.heki(&["check", "--output-format", "concise"]);
        let count = |file: &str| (out.lines().filter(|l| l.starts_with(file))).count();
        (count("src/shop/route_"), count("src/shop/late_"), err)
    };
    let line = format!(
        "\n{}. It then no longer follows the 2 import(s) that name files from their source root\n",
        by_path_line(3, "")
    );
    let (by_path, from_root, err) = reports(&p);
    assert_eq!((by_path, from_root), (0, 2), "{err}");
    assert!(err.ends_with(&line), "{err}");
    let (_, out, _) = p.heki(&["recommend", "--output-format", "json"]);
    let report: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(
        report["blind_spots"]["imports_by_path"]["no_longer_followed"],
        2
    );
    p.write("heki.toml", "src = [\".\"]\n");
    let (by_path, from_root, err) = reports(&p);
    assert_eq!((by_path, from_root), (3, 0), "{err}");
    // An import that names a file under both names, a relative one, one of the standard library
    // and one of nothing in the project are not lost.
    p.write("heki.toml", "")
        .write("src/shop/late_1.py", "import shop\nfrom shop.rates import *\n")
        .write("src/json.py", "")
        .write("tools.py", "")
        .write("src/tools.py", "")
        .write(
            "src/shop/late_0.py",
            "import json\nimport tools\nimport requests\nfrom . import rates\nfrom .rates import *\n",
        );
    let (_, _, err) = reports(&p);
    assert!(err.ends_with(&line), "{err}");
    // Lost is an import whose module is another file or none with the key, also where a package of
    // the same name stays. One of a module that is missing already and of the root's own
    // `__init__.py` is not.
    p.write("shop/__init__.py", "")
        .write("src/shop/late_1.py", "from shop.rates import *\n")
        .write("__init__.py", "")
        .write(
            "src/shop/late_0.py",
            "import shop.missing\nimport __init__\nfrom shop.rates import *\n",
        );
    let (_, _, err) = reports(&p);
    assert!(err.ends_with(&line), "{err}");
}

/// Beside files below another directory that imports name from there, each has its sentence.
#[test]
fn imports_by_path_beside_a_missed_directory() {
    let p = by_path("missed_by_path_beside", 1);
    p.write("backend/lib.py", "x = 1\n")
        .write("backend/run.py", "import lib\n");
    let (_, _, err) = p.heki(&["check"]);
    let below = "1 import(s) name files below `backend`, which is no source root, so heki did not \
                 follow them: set `src = [\"src\", \"backend\"]`";
    let by_path = by_path_line(1, &format!("{PLACE},"));
    assert_eq!(notes(&err), format!("{below}{PLACE}. {by_path}\n"));
}

/// An import counts where the module it names is a file: `(imports, count)`.
#[test]
fn imports_by_path_name_a_file() {
    let p = Project::new("missed_by_path_shapes");
    p.write("src/pkg/__init__.py", "")
        .write("src/pkg/db.py", "x = 1\n")
        .write("src/ns/a.py", "")
        .write("python/b.py", "")
        .write("top.py", "");
    for (imports, count) in [
        ("import src.pkg.db", 1),
        ("import src.pkg.db as db", 1),
        ("import src.pkg", 1),
        ("import src.pkg.db, src.pkg", 2),
        ("from src.pkg import db", 1),
        ("from src.pkg.db import x", 1),
        ("from src.pkg.db import *", 1),
        ("from src.ns import a", 1),
        (
            "import src.a\nfrom src.pkg.none import x\nfrom src.ns import b",
            0,
        ),
        ("import src\nimport src.ns\nfrom src import pkg", 1),
        ("import pkg.db\nfrom pkg.db import *\nimport top", 0),
        ("from .src.pkg import db\nfrom .src.pkg.db import *", 0),
    ] {
        p.write("use.py", &format!("{imports}\n"));
        let (_, _, err) = p.heki(&["check"]);
        let says = "import(s) name files below `src` by their path from the project root";
        let found = err.split_once(says).map_or(0, |(head, _)| {
            let count = head.trim_end().rsplit([' ', '\n']).next();
            count.unwrap().parse().unwrap()
        });
        assert_eq!(found, count, "{imports}: {err}");
    }
    // The file `src.py` is the module `src` then, which holds none of them.
    p.write("src.py", "").write("use.py", "import src.pkg.db\n");
    let (_, _, err) = p.heki(&["check"]);
    assert!(!err.contains("by their path"), "{err}");
    std::fs::remove_file(p.dir.join("src.py")).unwrap();
    // Each source root the files are below.
    p.write(
        "use.py",
        "import src.ns.a\nimport python.b\nimport src.ns.a\n",
    );
    let (_, _, err) = p.heki(&["check"]);
    let says = "3 import(s) name files below `src`, `python` by their path from the project root \
                (`src.ns.a`), and";
    assert!(notes(&err).starts_with(says), "{err}");
}

/// What a run says of these imports is what a run without a cache says after an edit of one kind of
/// import, and after a file they name comes and goes.
#[test]
fn a_warm_run_counts_the_imports_by_path_again() {
    let p = by_path("missed_by_path_warm", 1);
    p.write("use.py", "");
    let cache = p.dir.join(".heki_cache");
    let run = |way: &str, count: usize| {
        let ((_, _, err), took) = p.heki_incrementally(&cache, &["check"]);
        assert!(took.starts_with(way), "{took}");
        let line = by_path_line(count, &format!("{PLACE},"));
        assert_eq!(notes(&err), format!("{line}\n"));
    };
    run("cold", 1);
    p.write("use.py", "from src.shop.rates import *\n");
    run("warm", 2);
    p.write("use.py", "from src.shop.more import *\n");
    run("warm", 1);
    p.write("src/shop/more.py", "");
    run("warm", 2);
    std::fs::remove_file(p.dir.join("src/shop/more.py")).unwrap();
    run("warm", 1);
}

/// `src` takes no path with a character of the glob syntax: such a directory stays out.
#[test]
fn a_directory_src_cannot_name_stays_out() {
    let p = Project::new("missed_roots_brackets");
    p.write("folder[0]/helpers.py", "")
        .write("folder[0]/main.py", "import helpers\n");
    let reason = "`src` would read `folder[0]` as a glob";
    let (_, _, err) = p.heki(&["check"]);
    assert!(
        err.ends_with(&format!("keeps `folder[0]` out of `src`: {reason}\n")),
        "{err}"
    );
    let (code, advice, err) = p.heki(&["recommend", "--all"]);
    assert_eq!(code, 0, "{err}");
    assert!(
        advice.contains(&format!("stays out: {reason}\n")),
        "{advice}"
    );
}

/// A directory whose files a layer can name, by the old name or by the new one, stays out.
#[test]
fn a_directory_that_moves_a_module_between_layers_stays_out() {
    let p = Project::new("missed_roots_layers");
    p.write("backend/worker.py", "import helper\nimport frontend\n")
        .write("backend/helper.py", "")
        .write("frontend.py", "")
        .write("other/worker.py", "");
    for (key, layer, stays_out) in [
        ("\"*.worker\"", true),
        ("{ modules = [\"backend.w*\", \"other.*\"] }", true),
        ("{ modules = [\"other.*\", \"worker\"] }", true),
        ("{ modules = [\"backend.worker\", \"worker\"] }", true),
        ("{ modules = [\"other.*\", \"works\"] }", false),
    ]
    .into_iter()
    .flat_map(|(layer, stays_out)| ["layers", "independent"].map(|key| (key, layer, stays_out)))
    {
        p.write(
            "heki.toml",
            &format!("[[import-boundaries]]\nname = \"c\"\n{key} = [\"frontend\", {layer}]\n"),
        );
        let (_, _, err) = p.heki(&["check"]);
        let entry = format!("`{}` ({key})", layer.trim_matches('"'));
        let says = if stays_out {
            kept_out(&entry, "import-boundaries")
        } else {
            "so heki did not follow them: set `src = [\"backend\"]`".to_owned()
        };
        assert!(err.contains(&says), "{key} {layer}: {err}");
    }
}

/// `from m import *` is one of the project's own imports: it counts beside those heki does not
/// follow, and a source root may not change what it names.
#[test]
fn followed_star_imports_are_kept() {
    let p = Project::new("missed_roots_stars");
    p.write("src/util.py", "x = 1\n")
        .write("one.py", "import src.util\n");
    let line = "1 import(s) name files below `src` by their path";
    for (stars, told) in [(99, true), (100, false)] {
        p.write("use.py", &"from util import *\n".repeat(stars));
        let (_, _, err) = p.heki(&["check"]);
        assert_eq!(err.contains(line), told, "{stars}: {err}");
    }
    let p = Project::new("missed_roots_star_kept");
    p.write("backend/helper.py", "x = 1\n")
        .write("backend/main.py", "import helper\n")
        .write("other.py", "from backend.helper import *\n")
        .write("broken.py", "def broken(:\n");
    let reason = "would name no project module, not backend/helper.py";
    let (_, _, err) = p.heki(&["check"]);
    assert!(
        err.contains("keeps `backend` out of `src`: `backend.helper` in other.py")
            && err.contains(reason),
        "{err}"
    );
    // The advice on one directory reads the files outside it too.
    let (_, advice, err) = p.heki(&["recommend", "backend", "--all"]);
    assert!(advice.contains(reason), "{advice}{err}");
}

/// `backend` with modules `jobs` has too.
fn backend_beside_jobs(name: &str) -> Project {
    let p = Project::new(name);
    p.write("backend/main.py", "from helper import h\n\nh()\n")
        .write("backend/helper.py", "def h(doc=None):\n    return 1\n")
        .write("backend/worker.py", "")
        .write("backend/app/__init__.py", "")
        .write("backend/app/db.py", "def q():\n    return 1\n")
        .write("backend/core/store.py", "")
        .write("jobs/worker.py", "def run(doc):\n    return 1\n")
        .write("jobs/app/__init__.py", "")
        .write(
            "jobs/app/model.py",
            "class Order:\n    def __init__(self) -> None:\n        self.status = \"new\"\n",
        );
    p
}

/// What `heki check` says of `backend` where `entry` of the `kind` contract `c` can name code of it.
fn kept_out(entry: &str, kind: &str) -> String {
    format!(
        "`heki recommend` keeps `backend` out of `src`: {entry} of the {kind} contract `c` may \
         name other code with it. To add it all the same, set `src = [\"backend\"]` and compare \
         `heki inspect --contracts` before and after\n"
    )
}

/// A directory stays out where an entry of a contract can name code of a file it renames, by the
/// old name or by the new one: the text before the first wildcard decides, whatever the key.
#[test]
fn an_entry_that_reaches_a_renamed_module_keeps_a_directory_out() {
    let p = backend_beside_jobs("missed_roots_reached");
    let checked = |kind: &str, keys: &str| {
        p.write("heki.toml", &format!("[[{kind}]]\nname = \"c\"\n{keys}\n"));
        p.heki(&["check"]).2
    };
    for (kind, before, entry, after) in [
        (
            "import-boundaries",
            "importers = [",
            "\"*.jobs\"",
            "]\nforbid-imports = [\"os\"]",
        ),
        (
            "import-boundaries",
            "importers = [",
            "\"backend.app.__init__\"",
            "]\nforbid-imports = [\"os\"]",
        ),
        (
            "import-boundaries",
            "forbid-imports = [",
            "\"backend.app.db.q\"",
            "]",
        ),
        ("import-boundaries", "allow-imports = [", "\"app.*\"", "]"),
        (
            "import-boundaries",
            "exclude = [",
            "\"work*\"",
            "]\nforbid-imports = [\"os\"]",
        ),
        (
            "import-boundaries",
            "exclude = [",
            "{ importer = \"worker\", imported = \"os\" }",
            "]\nforbid-imports = [\"os\"]",
        ),
        (
            "import-boundaries",
            "exclude = [",
            "{ importer = \"jobs.*\", imported = \"app.db\" }",
            "]\nforbid-imports = [\"os\"]",
        ),
        (
            "import-boundaries",
            "relative-imports = [",
            "\"backend\"",
            "]",
        ),
        ("import-boundaries", "entry-packages = [", "\"app\"", "]"),
        // The name has no value now, and would have `db`.
        (
            "import-boundaries",
            "importers = [",
            "\"app.{part}.*\"",
            "]\nforbid-imports = [\"os\"]",
        ),
        // The modules below a package without an `__init__.py` belong to the entry.
        (
            "import-boundaries",
            "entry-packages = [",
            "\"backend.core.__init__\"",
            "]",
        ),
        (
            "write-owners",
            "targets = [",
            "{ modules = [\"app.*\"], names = [\"q\"] }",
            "]",
        ),
        (
            "write-owners",
            "targets = [",
            "{ classes = { modules = [\"backend.*\"] }, attributes = \"status\" }",
            "]",
        ),
        (
            "write-owners",
            "targets = [",
            "{ classes = \"jobs.app.model.Order\", attributes = \"*\", exclude = [\"app.model.Order.status\"] }",
            "]",
        ),
        (
            "write-owners",
            "targets = [\"Order.status\"]\nguarded-by = ",
            "\"backend.app.db.LOCK\"",
            "",
        ),
        (
            "write-owners",
            "targets = [\"Order.status\"]\nallowed-protocols = [",
            "{ modules = [\"jobs.*\"], subclasses-of = [\"helper.Base\"] }",
            "]",
        ),
        (
            "write-owners",
            "targets = [\"Order.status\"]\nallowed-writers = [",
            "{ modules = [\"jobs.*\"], decorated-with = [\"helper.h\"] }",
            "]",
        ),
        // A table without `modules` selects code of every module.
        ("call-owners", "targets = [", "{ names = [\"run\"] }", "]"),
        (
            "effect-boundaries",
            "forbid = [\"blocking\"]\nscopes = [",
            "{ passed-to = \"backend.helper.h\", parameter = \"run\" }",
            "]",
        ),
        (
            "walk-mirrors",
            "mirrors = [\"jobs.worker.run\"]\nhome = ",
            "\"backend.helper.h\"",
            "",
        ),
    ] {
        let keys = format!("{before}{entry}{after}");
        let key = before
            .rsplit('\n')
            .next()
            .unwrap()
            .split(' ')
            .next()
            .unwrap();
        let why = kept_out(&format!("`{}` ({key})", entry.trim_matches('"')), kind);
        let err = checked(kind, &keys);
        assert!(err.contains(&why), "{keys}: {err}");
    }
    // Code of another package, a name without a module, and what goes by no name of a module.
    for (kind, keys) in [
        (
            "import-boundaries",
            "importers = [\"jobs.*\"]\nforbid-imports = [\"requests.*\", \"<private>\"]",
        ),
        (
            "write-owners",
            "targets = [\"Order.status\"]\nallowed-writers = [{ modules = [\"jobs.*\"] }, \"<tests>\"]",
        ),
    ] {
        let err = checked(kind, keys);
        assert!(err.contains("set `src = [\"backend\"]`"), "{keys}: {err}");
    }
    for (keys, entry) in [
        (
            "passed-to = \"backend.helper.h\"\nparameter = \"doc\"\nclasses = [\"jobs.app.model.Order\"]",
            "`backend.helper.h` (passed-to)",
        ),
        (
            "passed-to = \"jobs.worker.run\"\nparameter = \"doc\"\nclasses = [\"app.Order\"]",
            "`app.Order` (classes)",
        ),
    ] {
        p.write("heki.toml", &format!("[[lambda-parameters]]\n{keys}\n"));
        let (_, _, err) = p.heki(&["check"]);
        let why = format!("keeps `backend` out of `src`: {entry} of the lambda-parameters table `");
        assert!(err.contains(&why), "{keys}: {err}");
    }
}

/// Entries that name code by more than the name of its module: a module filter beside a base class,
/// a call by a name another module hands on, and a name a star import hands on. The report each
/// gives goes with the source root set by hand.
#[test]
fn a_directory_whose_source_root_takes_reports_away_stays_out() {
    let p = Project::new("missed_roots_filtered_subclass");
    p.write("base.py", "class Base:\n    pass\n")
        .write(
            "model.py",
            "class Order:\n    def __init__(self) -> None:\n        self.status = \"new\"\n",
        )
        .write("backend/helper.py", "def h():\n    return 1\n")
        .write("backend/start.py", "from helper import h\n\nh()\n")
        .write(
            "backend/worker.py",
            "from base import Base\nfrom model import Order\n\n\nclass Job(Base):\n    \
             def run(self, o: Order) -> None:\n        o.status = \"done\"\n",
        );
    let writers = "{ modules = [\"worker\", \"other\"], subclasses-of = [\"base.Base\"] }";
    let write_owners = format!("targets = [\"model.Order.status\"]\nallowed-writers = [{writers}]");

    let q = backend_beside_jobs("missed_roots_handed_on");
    q.write("backend/app/entry.py", "from .db import q as command\n")
        .write(
            "backend/app/use.py",
            "from . import entry\n\n\ndef go():\n    entry.command()\n",
        )
        .write("jobs/app/entry.py", "def command():\n    return 1\n");

    let r = Project::new("missed_roots_star_handed_on");
    r.write("pyproject.toml", "[project]\nname = \"app\"\n")
        .write("backend/app/__init__.py", "")
        .write("backend/app/constants.py", "status = 1\n")
        .write("backend/app/db.py", "from .constants import *\n")
        .write("backend/app/web.py", "from .db import status\n")
        .write("jobs/start.py", "from app.web import status\n");

    for (p, kind, keys, entry, rule) in [
        (
            &p,
            "write-owners",
            &*write_owners,
            format!("`{writers}` (allowed-writers)"),
            "MUT201",
        ),
        (
            &q,
            "call-owners",
            "targets = [\"*.app.entry.command\"]\nallowed-callers = []",
            "`*.app.entry.command` (targets)".to_owned(),
            "MUT204",
        ),
        (
            &r,
            "import-boundaries",
            "forbid-imports = [\"*.app.db.status\"]",
            "`*.app.db.status` (forbid-imports)".to_owned(),
            "IMP201",
        ),
    ] {
        let table = format!("[[{kind}]]\nname = \"c\"\n{keys}\n");
        p.write("heki.toml", &table);
        let (_, _, err) = p.heki(&["check"]);
        assert!(err.contains(&kept_out(&entry, kind)), "{err}");
        let reports = || {
            let (_, out, _) = p.heki(&["check", "--select", rule, "--output-format", "concise"]);
            out.matches(rule).count()
        };
        assert_eq!(reports(), 1, "{keys}");
        p.write("heki.toml", &format!("src = [\"backend\"]\n{table}"));
        assert_eq!(reports(), 0, "{keys}");
    }
}

/// The source-root candidates of `heki recommend`, and the `src` it proposes.
fn proposed(p: &Project) -> (serde_json::Value, serde_json::Value) {
    let (code, out, err) = p.heki(&["recommend", "--output-format", "json"]);
    assert_eq!(code, 0, "{err}");
    let report: serde_json::Value = serde_json::from_str(&out).unwrap();
    (
        report["blind_spots"]["source_roots"].clone(),
        report["config"]["src"].clone(),
    )
}

/// The catalog covers `sqlalchemy`. In the repository of that library, the name is its own code.
#[test]
fn a_library_in_lib_is_named_as_it_is_imported() {
    let p = Project::new("missed_roots_library");
    p.write("pyproject.toml", "[project]\nname = \"SQLAlchemy\"\n")
        .write("lib/sqlalchemy/__init__.py", "")
        .write(
            "lib/sqlalchemy/engine.py",
            "def connect():\n    return None\n",
        )
        .write(
            "tests/test_engine.py",
            "from sqlalchemy.engine import connect\n\n\ndef test_connect():\n    connect()\n",
        );
    let (roots, src) = proposed(&p);
    assert_eq!(src, serde_json::json!(["lib"]), "{roots}");
    assert_eq!(
        (&roots[0]["imports"], &roots[0]["holds"]),
        (&1.into(), &"sqlalchemy".into())
    );
    let (_, _, err) = p.heki(&["check"]);
    assert!(
        err.contains("1 import(s) name files below `lib`, which is no source root"),
        "{err}"
    );
    // In another project, the name is the library's.
    p.write("pyproject.toml", "[project]\nname = \"t\"\n");
    assert_eq!(
        proposed(&p),
        (serde_json::json!([]), serde_json::Value::Null)
    );

    // Only relative imports: the build settings say where the package is.
    let p = Project::new("missed_roots_build");
    let build = "[project]\nname = \"t\"\n\n[tool.setuptools.packages.find]\nwhere = [\"lib\"]\n";
    p.write("pyproject.toml", build)
        .write("lib/acme/__init__.py", "")
        .write("lib/acme/core/__init__.py", "")
        .write("lib/acme/core/a.py", "from ..web.m1 import f1\n")
        .write("lib/acme/core/b.py", "from acme.web.m1 import f1\n")
        .write("lib/acme/web/__init__.py", "")
        .write("lib/acme/web/m1.py", "def f1():\n    return 1\n");
    p.write("lib/acme/core/b.py", "");
    let (roots, src) = proposed(&p);
    assert_eq!(src, serde_json::json!(["lib"]), "{roots}");
    assert_eq!(
        roots,
        serde_json::json!([{
            "directory": "lib", "imports": 0, "examples": [], "holds": "acme", "in_block": true,
            "reason": "it holds the project's own package, and no import, contract, or baseline \
                       entry loses its module",
        }])
    );
    let (_, out, _) = p.heki(&["recommend", "--all"]);
    assert!(
        out.contains(
            "  source root `lib`: the project's own package `acme` is below it: in the block\n"
        ),
        "{out}"
    );
    // No import is missed, so `heki check` has nothing to say.
    let (_, _, err) = p.heki(&["check"]);
    assert!(!err.contains("source root"), "{err}");
    // With the key, the relative import and the absolute one both cross the wall.
    p.write("lib/acme/core/b.py", "from acme.web.m1 import f1\n")
        .write(
            "pyproject.toml",
            &format!(
                "{build}\n[tool.heki]\nsrc = [\"lib\"]\n\n[[tool.heki.import-boundaries]]\n\
             name = \"core\"\nimporters = [\"acme.core.*\"]\nforbid-imports = [\"acme.web.*\"]\n"
            ),
        );
    let (_, out, _) = p.heki(&["check", "--output-format", "concise"]);
    assert_eq!(out.matches("IMP201").count(), 2, "{out}");
    // A `src` the configuration sets is a decision.
    p.write("lib/acme/core/b.py", "").write(
        "pyproject.toml",
        &format!("{build}\n[tool.heki]\nsrc = [\".\"]\n"),
    );
    assert_eq!(proposed(&p).0, serde_json::json!([]));
}

/// `from m import *` loads a module as any import does.
#[test]
fn star_imports_are_followed_as_the_others() {
    // The name of a standard library module, in a directory that holds the project's package.
    let p = Project::new("missed_roots_star_stdlib");
    p.write("pyproject.toml", "[project]\nname = \"app\"\n")
        .write("lib/app/__init__.py", "")
        .write("lib/typing.py", "def block():\n    return 1\n")
        .write("main.py", "from typing import *\n");
    let (roots, src) = proposed(&p);
    assert_eq!(src, serde_json::Value::Null, "{roots}");
    assert_eq!(
        roots[0]["reason"],
        "`typing` in main.py would name lib/typing.py below source root `lib`, not the one of \
         main.py: heki cannot tell it is the file meant"
    );
    // The name of the project's package, from another directory.
    let p = shop("missed_roots_star_package", 1);
    p.write("scripts/load.py", "import json\nfrom shop.rates import *\n");
    let (roots, src) = proposed(&p);
    assert_eq!(src, serde_json::json!(["backend"]), "{roots}");
    assert_eq!(
        roots[0]["examples"],
        serde_json::json!([
            {"path": "backend/shop/route_0.py", "line": 1, "name": "shop.rates.fetch_rate"},
            {"path": "scripts/load.py", "line": 2, "name": "shop.rates"},
        ])
    );
}

/// The build settings say under which name a package is installed; the project's name only
/// guesses it.
#[test]
fn a_directory_is_named_by_the_name_its_package_is_installed_under() {
    for (name, settings) in [
        (
            "found",
            "[tool.setuptools.packages.find]\nwhere = [\"src\"]\ninclude = [\"acme*\"]\n",
        ),
        (
            "listed",
            "[tool.setuptools]\npackages = [\"acme.core\"]\npackage-dir = { \"\" = \"src\" }\n",
        ),
        (
            "moved",
            "[tool.setuptools]\npackage-dir = { \"acme.core\" = \"src/acme/core\" }\n",
        ),
    ] {
        let p = Project::new(&format!("missed_roots_installed_{name}"));
        p.write(
            "pyproject.toml",
            &format!("[project]\nname = \"core\"\n\n{settings}"),
        )
        .write("src/acme/core/__init__.py", "")
        .write("src/acme/core/job.py", "def run():\n    return 1\n");
        assert_eq!(
            proposed(&p),
            (serde_json::json!([]), serde_json::Value::Null),
            "{name}"
        );
    }

    // `package-dir` says which of two directories of the name it is.
    let p = Project::new("missed_roots_installed_from");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"app\"\n\n[tool.setuptools]\npackages = [\"app\", \"app.db\"]\n\
         package-dir = { app = \"./lib/app\" }\n",
    )
    .write("archive/app/__init__.py", "")
    .write("archive/app/db/__init__.py", "")
    .write("lib/app/__init__.py", "")
    .write("lib/app/db/__init__.py", "");
    let (roots, src) = proposed(&p);
    assert_eq!(src, serde_json::json!(["lib"]), "{roots}");
    assert_eq!(roots.as_array().unwrap().len(), 1, "{roots}");

    // The key `""` places every package, and the project root is a place too.
    for (name, settings, held, expected) in [
        (
            "default",
            "packages = [\"my_app\"]\n",
            "lib/my_app",
            Some("lib"),
        ),
        ("unnamed", "", "lib/my_app", Some("lib")),
        ("root", "packages = [\"my_app\"]\n", "my_app", None),
    ] {
        let p = Project::new(&format!("missed_roots_installed_in_{name}"));
        let dir = expected.unwrap_or(".");
        p.write(
            "pyproject.toml",
            &format!(
                "[project]\nname = \"my-app\"\n\n[tool.setuptools]\n{settings}\
                 package-dir = {{ \"\" = \"{dir}\" }}\n"
            ),
        )
        .write("archive/my_app/__init__.py", "")
        .write(&format!("{held}/__init__.py"), "");
        let (roots, src) = proposed(&p);
        let expected = expected.map_or(serde_json::Value::Null, |dir| serde_json::json!([dir]));
        assert_eq!(src, expected, "{name}: {roots}");
    }

    // The package of a fork has the name of a library, not of the distribution.
    let p = Project::new("missed_roots_installed_fork");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"my-fork\"\n\n[tool.setuptools.packages.find]\nwhere = [\"lib\"]\n\
         include = [\"sqlalchemy*\"]\n",
    )
    .write("lib/sqlalchemy/__init__.py", "")
    .write(
        "lib/sqlalchemy/engine.py",
        "def connect():\n    return None\n",
    )
    .write(
        "tests/test_engine.py",
        "from sqlalchemy.engine import connect\n\n\ndef test_connect():\n    connect()\n",
    );
    let (roots, src) = proposed(&p);
    assert_eq!(src, serde_json::json!(["lib"]), "{roots}");
    assert_eq!(
        (&roots[0]["imports"], &roots[0]["holds"]),
        (&1.into(), &"sqlalchemy".into())
    );
}

/// More directories that hold the project's package than heki lists, and one that imports name.
#[test]
fn a_missed_import_is_told_past_the_directories_of_the_package() {
    let p = shop("missed_roots_crowded", 1);
    p.write("pyproject.toml", "[project]\nname = \"pkg\"\n");
    for i in 0..50 {
        p.write(&format!("d{i:02}/pkg/__init__.py"), "");
    }
    let (code, _, err) = p.heki(&["check"]);
    assert_eq!(code, 0, "{err}");
    assert!(
        err.contains("1 import(s) name files below `backend`"),
        "{err}"
    );
}

/// The share of the imports heki does not follow counts those of every directory, not only those
/// of the directories the advice lists.
#[test]
fn the_share_of_missed_imports_counts_every_directory() {
    let p = Project::new("missed_roots_share");
    for i in 0..60 {
        p.write(&format!("d{i:02}/part{i:02}/x.py"), "V = 1\n")
            .write(
                &format!("d{i:02}/use{i:02}.py"),
                &format!("from part{i:02}.x import V\n"),
            );
    }
    p.write("own/v.py", "V = 1\n");
    for i in 0..51 {
        p.write(
            &format!("own/m{i:02}.py"),
            &"from own.v import V\n".repeat(100),
        );
    }
    let (_, _, err) = p.heki(&["check"]);
    assert!(
        err.contains("8 import(s) name files below `d00`, `d01`, `d02`, ..."),
        "{err}"
    );
}

const NO_MODULE: &str = "would name no project module, not api/svc/db.py";

/// A function that waits.
const DB: &str = "import time\n\n\ndef load() -> int:\n    time.sleep(1)\n    return 1\n";

fn project(name: &str, files: &[(&str, &str)]) -> Project {
    let p = Project::new(name);
    for (path, text) in files {
        p.write(path, text);
    }
    p
}

/// `api`, whose files import each other from it, beside `files`.
fn api_beside(name: &str, files: &[(&str, &str)]) -> Project {
    let main = "from svc.db import load\n\nX = load\n";
    let api = [("api/main.py", main), ("api/svc/db.py", DB)];
    project(name, &[&api, files].concat())
}

/// What both commands say of the one directory they may propose: `None` when it is in the block.
fn kept_out_for(p: &Project, directory: &str) -> Option<String> {
    let (roots, src) = proposed(p);
    let (_, _, err) = p.heki(&["check"]);
    if roots[0]["in_block"] == true {
        assert_eq!(src, serde_json::json!([directory]), "{roots}");
        assert!(
            err.contains(&format!("set `src = [\"{directory}\"]`")),
            "{err}"
        );
        return None;
    }
    assert_eq!(src, serde_json::Value::Null, "{roots}");
    let reason = roots[0]["reason"].as_str().unwrap().to_owned();
    let says = format!("keeps `{directory}` out of `src`: {reason}\n");
    assert!(err.contains(&says) && !err.contains("set `src"), "{err}");
    Some(reason)
}

/// The number of waiting calls reported now, and with `directory` in `src`.
fn reports_without_and_with(p: &Project, directory: &str) -> (usize, usize) {
    let reports = || {
        let (_, out, _) = p.heki(&["check", "--output-format", "concise"]);
        out.matches("EFF101").count()
    };
    let now = reports();
    p.write("heki.toml", &format!("src = [\"{directory}\"]\n"));
    (now, reports())
}

/// The code calls `load` of the module `import` names from an event loop.
fn job(import: &str) -> String {
    format!(
        "from importlib import import_module\n\n\nasync def handler() -> int:\n    \
         return {import}.load()\n"
    )
}

/// An import by a text or a star names a module by its path from the project root. With the key,
/// the report goes, so the directory stays out.
#[test]
fn a_directory_that_an_import_by_name_reaches_from_the_root_stays_out() {
    let star = "from api.svc.db import *\n\n\nasync def handler() -> int:\n    return load()\n";
    let constant = job("import_module(NAME)").replace("\n\n\n", "\nfrom keys import NAME\n\n\n");
    let hyphen = "`api.svc.db-v2` in job.py would name no project module, not api/svc/db-v2.py";
    for (case, files, by) in [
        (
            "text",
            vec![("job.py", &*job("import_module(\"api.svc.db\")"))],
            "`api.svc.db` in job.py",
        ),
        ("star", vec![("job.py", star)], "`api.svc.db` in job.py"),
        (
            "constant",
            vec![
                ("job.py", &*constant),
                ("keys.py", "NAME = \"api.svc.db\"\n"),
            ],
            "`api.svc.db` in keys.py",
        ),
        (
            "package",
            vec![("job.py", &*job("import_module(\".db\", \"api.svc\")"))],
            "`api.svc` in job.py",
        ),
        (
            "hyphen",
            vec![
                ("job.py", &*job("import_module(\"api.svc.db-v2\")")),
                ("api/svc/db-v2.py", DB),
            ],
            hyphen,
        ),
    ] {
        let p = api_beside(&format!("missed_roots_by_{case}"), &files);
        let reason = if by == hyphen {
            by.to_owned()
        } else {
            format!("{by} {NO_MODULE}")
        };
        assert_eq!(kept_out_for(&p, "api"), Some(reason), "{case}");
        assert_eq!(reports_without_and_with(&p, "api"), (1, 0), "{case}");
    }
    // The modules below the start of a name, the module itself, and a file the paths leave out.
    for (case, start) in [("package", "api.svc."), ("module", "api.svc.db.")] {
        let plugin = format!(
            "import importlib\n\n\ndef load(name):\n    \
             return importlib.import_module(f\"{start}{{name}}\")\n"
        );
        let p = api_beside(
            &format!("missed_roots_below_{case}"),
            &[("job.py", &plugin)],
        );
        let reason = format!("`{start}` in job.py {NO_MODULE}");
        assert_eq!(kept_out_for(&p, "api"), Some(reason), "{case}");
        let (_, advice, err) = p.heki(&["recommend", "api", "--all"]);
        assert!(advice.contains(NO_MODULE), "{advice}{err}");
    }
}

/// The key renames only some of the modules the names lead through, moves the file that imports,
/// or turns the detection of a workspace member off.
#[test]
fn a_directory_whose_key_moves_an_end_of_an_import_by_name_stays_out() {
    let uv = "[project]\nname = \"root\"\n\n[tool.uv.workspace]\nmembers = [\"packages/*\"]\n";
    let member = "[project]\nname = \"acme-api\"\n";
    let below = job("import_module(\".db\", \"api.svc\")");
    let own =
        job("import_module(\"..db\", __package__)").replace("\n\n\n", "\n\nimport helper\n\n\n");
    let of_member = job("import_module(\"acme_api\")");
    for (case, files, directory, reason) in [
        (
            "parent_that_stays",
            vec![
                ("api/__init__.py", ""),
                ("api/svc/db.py", DB),
                ("api/svc/main.py", "import db\n"),
                ("job.py", &*below),
            ],
            "api/svc",
            "`api.svc` in job.py would name `svc` of api/__init__.py, not api/svc/db.py",
        ),
        (
            "importer_that_moves",
            vec![
                ("api/db.py", DB),
                ("api/svc/helper.py", ""),
                ("api/svc/run.py", &*own),
            ],
            "api/svc",
            "`..db` in api/svc/run.py would name no project module, not api/db.py",
        ),
        (
            "member",
            vec![
                ("pyproject.toml", uv),
                ("packages/api/pyproject.toml", member),
                ("packages/api/acme_api/__init__.py", DB),
                ("tools/helper.py", ""),
                ("tools/main.py", "import helper\n"),
                ("job.py", &*of_member),
            ],
            "tools",
            "`acme_api` in job.py would name no project module, not \
             packages/api/acme_api/__init__.py",
        ),
        (
            "start",
            vec![
                ("a/first.py", ""),
                ("a/b/c.py", ""),
                ("a/b/run.py", "import c\n"),
                (
                    "job.py",
                    "from importlib import import_module\n\nX = import_module(f\"a.b.{Y}\")\n",
                ),
            ],
            "a/b",
            "`a.b.` in job.py would name no project module, not a/b/c.py",
        ),
    ] {
        let p = project(&format!("missed_roots_moved_{case}"), &files);
        assert_eq!(
            kept_out_for(&p, directory).as_deref(),
            Some(reason),
            "{case}"
        );
        let lost = if case == "start" { (0, 0) } else { (1, 0) };
        assert_eq!(reports_without_and_with(&p, directory), lost, "{case}");
    }
}

/// Names that the key leaves as they are, and texts no import takes.
#[test]
fn a_directory_no_import_by_name_loses_is_proposed() {
    for (case, text) in [
        ("text", &*job("import_module(\"svc.db\")")),
        ("star", "from svc.db import *\n"),
        (
            "local",
            "def f(show):\n    name = \"api.svc.db\"\n    return show(name)\n",
        ),
        ("words", "NAMES = [\"api\", \".svc.db\"]\n"),
        (
            "dots",
            "import importlib\n\nJSON = importlib.import_module(\"json\")\nPARTS = \"a.b\".split(\".\")\n\
             NAMES = [\"\", \"...\", \"api\", \"api.toml\", \".toml\", \"see api.svc.db\"]\n",
        ),
    ] {
        let p = api_beside(&format!("missed_roots_kept_{case}"), &[("job.py", text)]);
        assert_eq!(kept_out_for(&p, "api"), None, "{case}");
    }
    // A text that names a package above the directory says nothing of its files.
    let above = [
        ("lib/api/first.py", "NAME = \"lib.api\"\n"),
        ("lib/api/svc/db.py", ""),
        ("lib/api/svc/run.py", "import db\n"),
    ];
    let p = project("missed_roots_kept_above", &above);
    assert_eq!(kept_out_for(&p, "lib/api/svc"), None);
}

/// Python finds a module built into it before it looks in a directory, whether or not the project
/// imports it, and a file named like another standard library module before that module.
#[test]
fn a_directory_that_hides_a_built_in_module_stays_out() {
    let sleep = "def sleep(n: float) -> None:\n    return None\n";
    let find_spec = "import time\n\n\ndef find_spec(name: str) -> None:\n    time.sleep(1)\n";
    let calling = |imports: &str, call: &str| {
        format!("{imports}\n\nimport helper\n\n\nasync def main() -> None:\n    {call}\n")
    };
    let statement = calling("import time", "time.sleep(1)");
    let by_name = calling(
        "from importlib import import_module",
        "import_module(\"time\").sleep(1)",
    );
    let from_package = calling("from time import sleep", "sleep(1)");
    let frozen = calling("import importlib.util", "importlib.util.find_spec(\"x\")");
    for (case, path, text, main, name, reports) in [
        ("import", "time.py", sleep, &*statement, "time", (1, 0)),
        ("by_name", "time.py", sleep, &*by_name, "time", (1, 0)),
        (
            "package",
            "time/sleep.py",
            sleep,
            &*from_package,
            "time.sleep",
            (1, 0),
        ),
        (
            "frozen",
            "importlib/util.py",
            find_spec,
            &*frozen,
            "importlib.util",
            (0, 1),
        ),
        (
            "no_import",
            "time.py",
            sleep,
            "import helper\n",
            "time",
            (0, 0),
        ),
        (
            "logging",
            "logging.py",
            sleep,
            "import helper\n",
            "",
            (0, 0),
        ),
    ] {
        let file = format!("backend/{path}");
        let files = [
            ("backend/helper.py", ""),
            ("backend/main.py", main),
            (&*file, text),
        ];
        let p = project(&format!("missed_roots_built_in_{case}"), &files);
        let reason = format!("{file} would be named `{name}`, which Python finds in itself first");
        let reason = (!name.is_empty()).then_some(reason);
        assert_eq!(kept_out_for(&p, "backend"), reason, "{case}");
        assert_eq!(reports_without_and_with(&p, "backend"), reports, "{case}");
    }
}

/// A text that comes to name a module changes the line of a warm run.
#[test]
fn a_warm_run_reads_the_imports_by_name_again() {
    let p = api_beside(
        "missed_roots_warm_by_name",
        &[("job.py", "NAME = \"json\"\n")],
    );
    let cache = p.dir.join(".heki_cache");
    let whole = "NAME = \"api.svc.db\"\n";
    let shown = "def f(show):\n    return show(\"api.svc.db\")\n";
    let imported = &*job("import_module(\"api.svc.db\")");
    for (text, way, says) in [
        ("NAME = \"json\"\n", "cold", "set `src = [\"api\"]`"),
        (whole, "warm", NO_MODULE),
        ("NAME = \"svc.db\"\n", "warm", "set `src = [\"api\"]`"),
        (shown, "warm", "set `src = [\"api\"]`"),
        (imported, "warm", NO_MODULE),
    ] {
        p.write("job.py", text);
        let ((_, _, err), took) = p.heki_incrementally(&cache, &["check"]);
        assert!(took.starts_with(way), "{took}");
        assert!(err.contains(says), "{text}: {err}");
    }
}
