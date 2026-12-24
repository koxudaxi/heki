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

/// A contract that names a definition by the directory's name: an edit of a file that imports
/// nothing new may decide whether the directory enters `src`.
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

/// A directory that as a source root would take a module out of a layer, or into one, stays out.
#[test]
fn a_directory_that_moves_a_module_between_layers_stays_out() {
    let p = Project::new("missed_roots_layers");
    p.write("backend/worker.py", "import helper\nimport frontend\n")
        .write("backend/helper.py", "")
        .write("frontend.py", "")
        .write("other/worker.py", "");
    for (key, layer, change) in [
        (
            "\"*.worker\"",
            Some("names module `backend.worker`, and would not name it as module `worker`"),
        ),
        (
            "{ modules = [\"backend.w*\", \"other.*\"] }",
            Some("names module `backend.worker`, and would not name it as module `worker`"),
        ),
        (
            "{ modules = [\"other.*\", \"worker\"] }",
            Some(
                "would name module `backend.worker` as module `worker`, which it does not name now",
            ),
        ),
        ("{ modules = [\"backend.worker\", \"worker\"] }", None),
    ]
    .into_iter()
    .flat_map(|(layer, change)| ["layers", "independent"].map(|key| (key, layer, change)))
    {
        p.write(
            "heki.toml",
            &format!("[[import-boundaries]]\nname = \"app\"\n{key} = [\"frontend\", {layer}]\n"),
        );
        let (_, _, err) = p.heki(&["check"]);
        let says = change.map_or("so heki did not follow them: set `src = [\"backend\"]`".to_owned(), |change| {
            format!(
                "`heki recommend` keeps `backend` out of `src`: `{}` ({key}) of the import-boundaries contract `app` {change}\n",
                layer.trim_matches('"')
            )
        });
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
