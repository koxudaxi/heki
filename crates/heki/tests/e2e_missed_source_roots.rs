//! The line of a text run of `heki check` on the imports heki does not follow because the files
//! they name are below directories that are no source root (docs/configuration.md, "Module names
//! follow the source roots"), and its annotation in the `github` format.

mod common;

use common::{Project, heki_command, output};

const NEXT: &str = "Next: `heki recommend`";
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
    let (_, advice, _) = p.heki(&["recommend"]);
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

const BY_PATH: &str = "3 import(s) name files below `src` by their path from the project root \
     (`src.shop.rates`), so heki did not follow them";

/// heki names the files below `src` from there. Where the imports name them from the project root,
/// the project root alone is the source root they need: the line gives the key, `heki recommend`
/// lists it as it lists a directory, and heki follows the imports with it.
#[test]
fn imports_through_the_name_of_a_source_root() {
    let p = by_path("missed_by_path", 3);
    let (code, out, err) = p.heki(&["check"]);
    let line = format!("{BY_PATH}: set `src = [\".\"]`{PLACE}\n");
    assert_eq!((code, out.as_str(), notes(&err)), (0, "", line.as_str()));
    let (_, advice, _) = p.heki(&["recommend"]);
    assert!(
        advice.contains(
            "source root `.`: 3 import(s) name its files (src.shop.rates.fetch_rate): in the block"
        ),
        "{advice}"
    );
    assert!(
        advice.contains(
            "Add src = [\".\"] (in the keys at the end): 3 import(s) name their files by the path \
             from the project root, as heki does not."
        ),
        "{advice}"
    );
    p.write("heki.toml", "src = [\".\"]\n");
    let (code, out, err) = p.heki(&["check", "--output-format", "concise"]);
    assert_eq!((code, out.matches("EFF101").count()), (1, 3), "{out}");
    assert!(!err.contains("import(s)"), "{err}");

    // More imports name files below another directory: that line is the one.
    let p = by_path("missed_by_path_less", 1);
    for i in 0..2 {
        p.write(&format!("backend/lib_{i}.py"), "x = 1\n")
            .write(&format!("backend/run_{i}.py"), &format!("import lib_{i}\n"));
    }
    let (_, _, err) = p.heki(&["check"]);
    assert!(
        notes(&err).starts_with("2 import(s) name files below `backend`"),
        "{err}"
    );
}

/// The project root is not tried either when the paths given leave out more files than heki reads,
/// since it renames what those import.
#[test]
fn imports_by_path_are_not_tried_over_files_left_out() {
    let p = by_path("missed_by_path_left_out", 3);
    for i in 0..55 {
        p.write(&format!("tests/test_{i}.py"), "");
    }
    let (_, out, _) = p.heki(&["recommend", "src", "--output-format", "json"]);
    let report: serde_json::Value = serde_json::from_str(&out).unwrap();
    let root = &report["blind_spots"]["source_roots"][0];
    assert_eq!(
        (&root["directory"], &root["in_block"]),
        (&".".into(), &false.into())
    );
    let reason = root["reason"].as_str().unwrap();
    assert!(
        reason.starts_with("not tried: the paths given leave out more Python files"),
        "{reason}"
    );
}

/// The project root as the source root would rename the files below `src`: heki does not propose it
/// where an import it follows now, or a contract, names them as they are named now.
#[test]
fn imports_by_path_get_no_key_when_a_name_would_change() {
    let p = by_path("missed_by_path_followed", 3);
    p.write("src/shop/job.py", "import shop.rates\n");
    // Directories below which other imports name files are still tried.
    p.write("tools/lib.py", "x = 1\n")
        .write("tools/run.py", "import lib\n");
    let refused = "`shop.rates` in src/shop/job.py would name no project module, not \
                   src/shop/rates.py";
    let (_, _, err) = p.heki(&["check"]);
    assert_eq!(
        notes(&err),
        format!("{BY_PATH}. `heki recommend` does not propose `src = [\".\"]`: {refused}\n")
    );
    let (_, advice, _) = p.heki(&["recommend"]);
    assert!(
        advice.contains(&format!("stays out: {refused}\n")),
        "{advice}"
    );
    assert!(
        advice.contains("source root `tools`: 1 import(s)"),
        "{advice}"
    );
    assert!(advice.contains("src = [\"src\", \"tools\"]"), "{advice}");

    let p = by_path("missed_by_path_contract", 3);
    p.write("tools/lib.py", "x = 1\n")
        .write("tools/run.py", "import lib\n")
        .write(
            "heki.toml",
            "[[effect-boundaries]]\nname = \"rates\"\nscopes = [\"shop.rates\"]\nforbid = [\"blocking-db\"]\n",
        );
    let (_, _, err) = p.heki(&["check"]);
    assert!(
        notes(&err).starts_with(&format!("{BY_PATH}. `heki recommend` does not propose")),
        "{err}"
    );
    assert!(err.contains("shop.rates"), "{err}");
    // Without the contract the project root is taken, and no directory beside it is tried.
    p.write("heki.toml", "");
    let (_, advice, _) = p.heki(&["recommend"]);
    assert!(
        advice.contains(
            "source root `tools`: 1 import(s) name its files (lib): stays out: not tried: the \
             project root is the only source root of the block"
        ),
        "{advice}"
    );
}

/// What a run says of `src = ["."]` in `p`: the reason it does not propose the key for.
fn refused_by_path(p: &Project) -> String {
    let (_, _, err) = p.heki(&["check"]);
    let does_not = "`heki recommend` does not propose `src = [\".\"]`: ";
    let (_, reason) = err.split_once(does_not).expect(&err);
    reason.trim_end().to_owned()
}

/// The project root is refused for what any other directory is: a star import heki follows now,
/// and two files of one module name.
#[test]
fn imports_by_path_get_no_key_for_a_star_import_or_two_files_of_one_name() {
    let p = by_path("missed_by_path_star", 1);
    p.write("use.py", "from shop.rates import *\n");
    assert_eq!(
        refused_by_path(&p),
        "`shop.rates` in use.py would name no project module, not src/shop/rates.py"
    );
    let p = Project::new("missed_by_path_collision");
    p.write("src/foo.py", "")
        .write("src.foo.py", "")
        .write("src/bar.py", "")
        .write("use.py", "import src.bar\n");
    assert_eq!(
        refused_by_path(&p),
        "src/foo.py and src.foo.py would each define module `src.foo`"
    );
}

/// A star import counts for a directory too: `lib` as a source root would name `tools/lib/util.py`
/// otherwise.
#[test]
fn a_directory_stays_out_for_a_star_import() {
    let p = Project::new("missed_roots_star");
    p.write("tools/lib/util.py", "x = 1\n")
        .write("tools/lib/run.py", "import util\n")
        .write("use.py", "from tools.lib.util import *\n");
    let (_, _, err) = p.heki(&["check"]);
    let reason = "keeps `tools/lib` out of `src`: `tools.lib.util` in use.py would name no project \
                  module, not tools/lib/util.py\n";
    assert!(err.contains(reason), "{err}");
}

/// A contract that names modules in any of its keys keeps the project root out, and names of code
/// outside the project do not.
#[test]
fn imports_by_path_get_no_key_when_an_entry_of_a_contract_would_name_other_modules() {
    let p = Project::new("missed_by_path_keys");
    p.write("src/pkg/api.py", "import src.pkg.db\n")
        .write("src/pkg/db.py", "class Row:\n    pass\n");
    let import = "import-boundaries";
    for (table, key, value) in [
        (import, "importers", "[\"pkg.db.__init__\"]"),
        (
            import,
            "layers",
            "[{ modules = [\"pkg.api\"] }, \"pkg.db\"]",
        ),
        (import, "entry-packages", "[\"pkg\"]"),
        (import, "relative-imports", "[\"pkg.db\"]"),
        (import, "allow-imports", "[\"<stdlib>\", \"pkg.db.Row\"]"),
        (import, "exclude", "[\"pkg.db\"]"),
        (
            import,
            "exclude",
            "[{ importer = \"pkg.api\", imported = \"os\" }]",
        ),
        (
            import,
            "exclude",
            "[{ importer = \"*\", imported = \"pkg.d*\" }]",
        ),
        (
            "effect-boundaries",
            "scopes",
            "[{ passed-to = \"pkg.db.Row\", parameter = \"when\" }]",
        ),
        (
            "walk-mirrors",
            "home",
            "\"pkg.db.rows\"\nmirrors = [\"pkg.api.rows\"]",
        ),
        (
            "write-owners",
            "targets",
            "[{ classes = { modules = [\"pkg.*\"] }, attributes = \"kind\" }]",
        ),
    ] {
        let text = format!("[[{table}]]\nname = \"c\"\n{key} = {value}\n");
        p.write("heki.toml", &text);
        let reason = refused_by_path(&p);
        assert!(
            reason.contains(&format!("({key}) of the {table} contract `c` names")),
            "{text}{reason}"
        );
    }
    p.write(
        "heki.toml",
        "[[import-boundaries]]\nname = \"c\"\nallow-imports = [\"<stdlib>\", \"*\"]\nexclude = [\"tests.*\"]\n",
    );
    let (_, _, err) = p.heki(&["check"]);
    assert!(err.contains(": set `src = [\".\"]`"), "{err}");
}

/// The line names each source root the imports are below.
#[test]
fn imports_by_path_below_several_source_roots() {
    let p = Project::new("missed_by_path_several");
    p.write("src/a.py", "")
        .write("python/b.py", "")
        .write("use.py", "import src.a\nimport python.b\nimport src.a\n");
    let (_, _, err) = p.heki(&["check"]);
    assert!(
        notes(&err).starts_with(
            "3 import(s) name files below `src`, `python` by their path from the project root \
             (`src.a`), so heki did not follow them: set `src = [\".\"]`"
        ),
        "{err}"
    );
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
    let (code, advice, err) = p.heki(&["recommend"]);
    assert_eq!(code, 0, "{err}");
    assert!(
        advice.contains(&format!("stays out: {reason}\n")),
        "{advice}"
    );
}
