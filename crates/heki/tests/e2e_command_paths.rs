//! What the paths of `heki check` name. A file is checked in its project: the run analyzes the
//! project root heki finds for it and shows, fixes, and fails on the reports that touch the file,
//! as `--touched` does. Directories are analyzed as given, and a run over part of the project
//! leaves the baseline entries of the other files as they are and notes the project modules its
//! files import that it left out.

mod common;

use common::Project;
use std::path::Path;

const USERS: &str = "import requests\n\n\ndef fetch_name(user_id):\n    return requests.get(f\"https://api.example.com/users/{user_id}\", timeout=5).text\n\n\ndef load_user(user_id):\n    return {\"id\": user_id, \"name\": fetch_name(user_id)}\n";
const API: &str = "from app.users import load_user\n\n\nasync def get_user(user_id):\n    return load_user(user_id)\n";
const BLOCKING: &str = "import time\n\n\nasync def handler():\n    time.sleep(1)\n";

/// `heki check --output-format concise <args>` run in `dir`: the exit code, the `path:line:col`
/// of each report, and stderr.
fn concise_in(dir: &Path, args: &[&str]) -> (i32, Vec<String>, String) {
    let out = common::heki_command()
        .args(["check", "--output-format", "concise"])
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    let stdout = String::from_utf8(out.stdout).unwrap();
    let sites = stdout
        .lines()
        .map(|l| l.split_once(": ").map_or(l, |(site, _)| site).to_owned())
        .collect();
    let stderr = String::from_utf8(out.stderr).unwrap();
    (out.status.code().unwrap(), sites, stderr)
}

fn concise(p: &Project, args: &[&str]) -> (i32, Vec<String>, String) {
    concise_in(&p.dir, args)
}

/// `app/api.py` blocks on `requests.get` two helpers down in `app/users.py`; `app/jobs.py` blocks
/// on its own. Warnings fail the run.
fn app(name: &str) -> Project {
    let p = Project::new(name);
    p.write("heki.toml", "[lint]\nfail-on = \"warning\"\n")
        .write("app/__init__.py", "")
        .write("app/users.py", USERS)
        .write("app/api.py", API)
        .write("app/jobs.py", BLOCKING);
    p
}

#[test]
fn a_file_is_checked_in_its_project() {
    let p = app("paths_file");
    let (code, sites, _) = concise(&p, &[]);
    assert_eq!(
        (code, sites),
        (1, vec!["app/api.py:5:12".into(), "app/jobs.py:5:5".into()])
    );

    // The report of `app/api.py` needs `app/users.py`, which the run analyzes too.
    let (code, sites, stderr) = concise(&p, &["app/api.py"]);
    assert_eq!(
        (code, sites),
        (1, vec!["app/api.py:5:12".into()]),
        "{stderr}"
    );
    assert!(
        stderr.contains("Found 1 error(s) for 1 touched file(s) (4 file(s) analyzed)."),
        "{stderr}"
    );
    // As with `--touched`, a report whose call chain passes through the file is shown.
    let (code, sites, _) = concise(&p, &["app/users.py"]);
    assert_eq!((code, sites), (1, vec!["app/api.py:5:12".into()]));
    // Several files: one run over their project.
    let (code, sites, stderr) = concise(&p, &["app/api.py", "app/jobs.py"]);
    assert_eq!(
        (code, sites),
        (1, vec!["app/api.py:5:12".into(), "app/jobs.py:5:5".into()])
    );
    assert!(
        stderr.contains("for 2 touched file(s) (4 file(s) analyzed)"),
        "{stderr}"
    );
    // A file no report touches passes.
    let (code, sites, stderr) = concise(&p, &["app/__init__.py"]);
    assert_eq!((code, sites), (0, vec![]), "{stderr}");

    // From a directory below the root, the project is still the root's.
    let (code, sites, stderr) = concise_in(&p.dir.join("app"), &["api.py"]);
    assert_eq!((code, sites), (1, vec!["api.py:5:12".into()]), "{stderr}");
    assert!(stderr.contains("(4 file(s) analyzed)"), "{stderr}");
    // So from outside the project.
    let outside = common::fresh_dir("paths_file_outside");
    let api = p.dir.join("app/api.py");
    let (code, sites, stderr) = concise_in(&outside, &[api.to_str().unwrap()]);
    assert_eq!((code, sites.len()), (1, 1), "{stderr}");
    assert!(sites[0].ends_with("api.py:5:12"), "{sites:?}");
    assert!(stderr.contains("(4 file(s) analyzed)"), "{stderr}");
    std::fs::remove_dir_all(&outside).unwrap();

    // With directories, every path given is analyzed and every report of them is shown: a file
    // next to a directory hides none of the directory's reports.
    p.write("scripts/job.py", BLOCKING);
    let (code, sites, stderr) = concise(&p, &["app", "app/jobs.py"]);
    assert_eq!(
        (code, sites),
        (1, vec!["app/api.py:5:12".into(), "app/jobs.py:5:5".into()]),
        "{stderr}"
    );
    let (code, sites, stderr) = concise(&p, &["app", "scripts/job.py"]);
    assert_eq!(
        (code, sites),
        (
            1,
            vec![
                "app/api.py:5:12".into(),
                "app/jobs.py:5:5".into(),
                "scripts/job.py:5:5".into()
            ]
        ),
        "{stderr}"
    );
    assert!(!stderr.contains("touched"), "{stderr}");
    // A file that is no Python source changes no report of its own.
    let (code, sites, stderr) = concise(&p, &["heki.toml", "app"]);
    assert_eq!(
        (code, sites),
        (1, vec!["app/api.py:5:12".into(), "app/jobs.py:5:5".into()]),
        "{stderr}"
    );
    std::fs::remove_file(p.dir.join("scripts/job.py")).unwrap();

    // A file that the project leaves out, excluded or not a Python file, is named in a warning.
    p.write(
        "heki.toml",
        "extend-exclude = [\"generated\"]\n\n[lint]\nfail-on = \"warning\"\n",
    )
    .write("generated/g.py", BLOCKING)
    .write("tool", BLOCKING);
    let (code, sites, stderr) = concise(&p, &["generated/g.py", "tool"]);
    assert_eq!((code, sites), (0, vec![]), "{stderr}");
    assert!(stderr.contains("PATHS name 2 file(s)"), "{stderr}");
    assert!(
        stderr.contains("No reports in or through 0 touched file(s) (4 file(s) analyzed)."),
        "{stderr}"
    );
}

#[test]
fn a_file_outside_any_project_is_analyzed_alone() {
    // No configuration file and no Git working tree above it: the file is the whole program.
    let dir = common::fresh_dir("paths_no_project");
    std::fs::write(dir.join("a.py"), BLOCKING).unwrap();
    std::fs::write(dir.join("b.py"), BLOCKING).unwrap();
    std::fs::write(dir.join("tool"), BLOCKING).unwrap();
    let (code, sites, stderr) = concise_in(&dir, &["a.py", "tool"]);
    assert_eq!(
        (code, sites),
        (1, vec!["a.py:5:5".into(), "tool:5:5".into()]),
        "{stderr}"
    );
    assert!(
        stderr.contains("Found 2 error(s) in 2 file(s)."),
        "{stderr}"
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_file_outside_any_project_takes_no_baseline_update_and_no_watch() {
    let dir = common::fresh_dir("paths_no_project_flags");
    std::fs::write(dir.join("a.py"), BLOCKING).unwrap();
    for flags in [
        &["--update-baseline", "--baseline", "b.toml"][..],
        &["--watch"],
    ] {
        let args = [&["a.py"][..], flags].concat();
        let (code, sites, stderr) = concise_in(&dir, &args);
        assert_eq!((code, sites), (2, vec![]), "{flags:?}: {stderr}");
        assert!(stderr.contains("`a.py` is a file"), "{flags:?}: {stderr}");
    }
    assert!(!dir.join("b.toml").exists());
    // A plain check of the file stays valid.
    let (code, sites, stderr) = concise_in(&dir, &["a.py"]);
    assert_eq!((code, sites), (1, vec!["a.py:5:5".into()]), "{stderr}");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn an_exact_report_of_a_file_holds_for_its_project() {
    // `app/fast.py` rebinds `load`: the project run reports a heuristic `EFF101`, and so does a
    // run naming `app/api.py`, which analyzes the rebinding too; alone, the file would make an
    // exact `EFF101` "on every path".
    let p = Project::new("paths_rebound");
    p.write("app/__init__.py", "")
        .write(
            "app/api.py",
            "import time\n\n\ndef load():\n    time.sleep(1)\n\n\nasync def handler():\n    load()\n",
        )
        .write(
            "app/fast.py",
            "import app.api\n\n\ndef quick():\n    return None\n\n\napp.api.load = quick\n",
        );
    for args in [&[][..], &["app/api.py"]] {
        let (code, sites, stderr) = concise(&p, args);
        assert_eq!((code, sites), (0, vec![]), "{args:?}: {stderr}");
        let (_, stdout, _) = p.heki(
            &[
                &["check", "--heuristic", "--output-format", "concise"][..],
                args,
            ]
            .concat(),
        );
        assert!(
            stdout.starts_with("app/api.py:9:5: EFF101 [warning, heuristic] ")
                && stdout.lines().count() == 1,
            "{args:?}: {stdout}"
        );
    }
}

#[test]
fn a_file_run_judges_and_fixes_suppressions_in_the_project() {
    let p = app("paths_suppressions");
    p.write(
        "heki.toml",
        "[lint]\nfail-on = \"warning\"\nreport-unused-suppressions = true\n",
    )
    .write(
        "app/api.py",
        &API.replace(
            "load_user(user_id)\n",
            "load_user(user_id)  # heki: ignore[EFF101]\n",
        ),
    );
    let (code, sites, stderr) = concise(&p, &["app/api.py"]);
    assert_eq!((code, sites), (0, vec![]), "{stderr}");
    let (code, stdout, stderr) = p.heki(&["check", "--diff", "app/api.py"]);
    assert_eq!((code, stdout.as_str()), (0, ""), "{stderr}");
    assert!(
        stderr.contains("Would fix 0 issue(s) in 0 file(s)."),
        "{stderr}"
    );
    let (code, _, stderr) = p.heki(&["check", "--fix", "app/api.py"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(p.read("app/api.py").contains("# heki: ignore[EFF101]"));
}

#[test]
fn a_file_run_judges_only_the_baseline_entries_it_shows() {
    let p = app("paths_baseline");
    let (code, _, stderr) = p.heki(&["check", "--baseline", "b.toml", "--update-baseline"]);
    assert_eq!(code, 0, "{stderr}");
    let recorded = p.read("b.toml");
    assert_eq!(recorded.matches("rule_code").count(), 2, "{recorded}");
    // `app/jobs.py` no longer blocks: only a run that shows it says its entry can shrink.
    p.write("app/jobs.py", "async def handler():\n    return 1\n");
    let (code, sites, stderr) = concise(&p, &["--baseline", "b.toml", "app/api.py"]);
    assert_eq!((code, sites), (0, vec![]), "{stderr}");
    assert!(!stderr.contains("baseline entry"), "{stderr}");
    let (_, _, stderr) = concise(&p, &["--baseline", "b.toml"]);
    assert!(
        stderr.contains(
            "note: baseline entry app/jobs.py::handler EFF101 `time.sleep` can shrink 1 -> 0"
        ),
        "{stderr}"
    );
    // A baseline records every report of what a run covers: a file names what to show.
    let (code, stdout, stderr) = p.heki(&[
        "check",
        "--baseline",
        "b.toml",
        "--update-baseline",
        "app/api.py",
    ]);
    assert_eq!((code, stdout.as_str()), (2, ""), "{stderr}");
    assert!(
        stderr.contains(
            "error: `--update-baseline` records the reports of directories, and `app/api.py` is a file"
        ),
        "{stderr}"
    );
    assert_eq!(p.read("b.toml"), recorded);
    // `--watch` shows every report of what it analyzes.
    let (code, _, stderr) = p.heki(&["check", "--watch", "app/api.py"]);
    assert_eq!(code, 2, "{stderr}");
    assert!(
        stderr.contains("error: `--watch` watches directories, and `app/api.py` is a file"),
        "{stderr}"
    );
}

/// Two packages that do not import each other, each blocking once.
fn two_packages(name: &str) -> Project {
    let p = Project::new(name);
    for package in ["pkg_a", "pkg_b"] {
        p.write(&format!("{package}/__init__.py"), "")
            .write(&format!("{package}/api.py"), BLOCKING);
    }
    p
}

#[test]
fn a_run_over_part_of_the_project_keeps_the_entries_of_the_other_files() {
    let p = two_packages("paths_part_baseline");
    let (code, _, stderr) = p.heki(&["check", "--baseline", "b.toml", "--update-baseline"]);
    assert_eq!(code, 0, "{stderr}");
    let entry = |package: &str| format!("path = \"{package}/api.py\"");
    // `pkg_b` no longer blocks; a run over `pkg_a` neither judges nor removes its entry.
    p.write("pkg_b/api.py", "async def handler():\n    return 1\n");
    let (code, _, stderr) = concise(&p, &["--baseline", "b.toml", "pkg_a"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(!stderr.contains("baseline entry"), "{stderr}");
    let (code, _, stderr) = p.heki(&[
        "check",
        "--baseline",
        "b.toml",
        "--update-baseline",
        "pkg_a",
    ]);
    assert_eq!(code, 0, "{stderr}");
    assert!(
        stderr.contains("Wrote Ratchet baseline b.toml (2 entries, 1 diagnostic(s))."),
        "{stderr}"
    );
    let baseline = p.read("b.toml");
    assert!(
        baseline.contains(&entry("pkg_a")) && baseline.contains(&entry("pkg_b")),
        "{baseline}"
    );
    // The run over `pkg_b` removes it; the entry of `pkg_a` stays.
    let (code, _, stderr) = p.heki(&[
        "check",
        "--baseline",
        "b.toml",
        "--update-baseline",
        "pkg_b",
    ]);
    assert_eq!(code, 0, "{stderr}");
    let baseline = p.read("b.toml");
    assert!(
        baseline.contains(&entry("pkg_a")) && !baseline.contains(&entry("pkg_b")),
        "{baseline}"
    );
    // The whole project then has no regression.
    let (code, sites, stderr) = concise(&p, &["--baseline", "b.toml", "--fail-on", "warning"]);
    assert_eq!((code, sites), (0, vec![]), "{stderr}");

    // A baseline that counts diagnostics (version 1) is rewritten only whole: site counts beside
    // its entries would mix units.
    p.write(
        "b.toml",
        "[[entries]]\npath = \"pkg_a/api.py\"\nqualname = \"handler\"\nrule_code = \"EFF101\"\ntarget = \"time.sleep\"\ncount = 1\n\n[[entries]]\npath = \"pkg_b/api.py\"\nqualname = \"handler\"\nrule_code = \"EFF101\"\ntarget = \"time.sleep\"\ncount = 1\n",
    );
    let legacy = p.read("b.toml");
    let (code, _, stderr) = p.heki(&[
        "check",
        "--baseline",
        "b.toml",
        "--update-baseline",
        "pkg_a",
    ]);
    assert_eq!(code, 1, "{stderr}");
    assert!(
        stderr.contains("baseline `b.toml` not updated: it counts diagnostics (written before version 2), and this run covers part of the project"),
        "{stderr}"
    );
    assert_eq!(p.read("b.toml"), legacy);
    let (code, _, stderr) = p.heki(&["check", "--baseline", "b.toml", "--update-baseline"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(
        p.read("b.toml").starts_with("# heki Ratchet baseline"),
        "{}",
        p.read("b.toml")
    );

    // So is a version 2 file: some exact reports have other keys in version 3, and the kept
    // entries of the files the run does not cover could not be keyed again.
    p.write(
        "b.toml",
        "version = 2\n\n[[entries]]\npath = \"pkg_a/api.py\"\nqualname = \"handler\"\nrule_code = \"EFF101\"\ntarget = \"time.sleep\"\ncount = 1\n\n[[entries]]\npath = \"pkg_b/api.py\"\nqualname = \"handler\"\nrule_code = \"EFF101\"\ntarget = \"time.sleep\"\ncount = 1\n",
    );
    let legacy = p.read("b.toml");
    let (code, _, stderr) = p.heki(&[
        "check",
        "--baseline",
        "b.toml",
        "--update-baseline",
        "pkg_a",
    ]);
    assert_eq!(code, 1, "{stderr}");
    assert!(
        stderr.contains("baseline `b.toml` not updated: it was written before version 3, which keys some reports another way, and this run covers part of the project"),
        "{stderr}"
    );
    assert_eq!(p.read("b.toml"), legacy);
    let (code, _, stderr) = p.heki(&["check", "--baseline", "b.toml", "--update-baseline"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(
        p.read("b.toml").contains("version = 3"),
        "{}",
        p.read("b.toml")
    );
}

#[test]
fn a_run_covers_the_files_of_a_directory_outside_the_project_of_its_first_path() {
    // `a` holds the configuration file, so it is the project root; `b` is a directory beside it.
    let p = Project::new("paths_outside_root");
    p.write("a/heki.toml", "")
        .write("a/sub/x.py", BLOCKING)
        .write("b/y.py", BLOCKING)
        .write("b/z.py", BLOCKING);
    let entry = |path: &str| format!("path = \"{path}\"");
    let update = |paths: &[&str]| {
        let mut args = vec!["check", "--baseline", "bl.toml", "--update-baseline"];
        args.extend_from_slice(paths);
        let (code, _, stderr) = p.heki(&args);
        assert_eq!(code, 0, "{stderr}");
        p.read("bl.toml")
    };
    let baseline = update(&["a/sub", "b"]);
    for path in ["sub/x.py", "b/y.py", "b/z.py"] {
        assert!(baseline.contains(&entry(path)), "{baseline}");
    }
    let (code, sites, stderr) = concise(&p, &["--baseline", "bl.toml", "a/sub", "b"]);
    assert_eq!((code, sites), (0, vec![]), "{stderr}");
    // A run over `a/sub` says nothing about the files of `b`.
    std::fs::remove_file(p.dir.join("b/z.py")).unwrap();
    let baseline = update(&["a/sub"]);
    assert!(baseline.contains(&entry("b/z.py")), "{baseline}");
    // A run over `b` removes the entry of a file it no longer has, and one it fixed.
    p.write("b/y.py", "async def handler():\n    return 1\n");
    let baseline = update(&["a/sub", "b"]);
    assert!(baseline.contains(&entry("sub/x.py")), "{baseline}");
    assert!(
        !baseline.contains(&entry("b/z.py")) && !baseline.contains(&entry("b/y.py")),
        "{baseline}"
    );
}

#[test]
fn a_run_below_the_root_notes_the_project_modules_it_leaves_out() {
    let p = Project::new("paths_left_out_imports");
    p.write("app/__init__.py", "")
        .write(
            "app/api.py",
            "from lib.clients import fetch\n\n\nasync def handler(url):\n    return fetch(url)\n",
        )
        .write("lib/__init__.py", "")
        .write(
            "lib/clients.py",
            "import requests\n\n\ndef fetch(url):\n    return requests.get(url, timeout=5).text\n",
        )
        .write("tools/__init__.py", "")
        .write("tools/report.py", BLOCKING);
    let note = |root: &str| {
        format!(
            "note: the analyzed files import 2 project module(s) that PATHS leave out: `lib` (lib/__init__.py), `lib.clients` (lib/clients.py); reports that need their code are missing: check the project root `{root}`, with `--touched` for the files to report on"
        )
    };
    let (code, sites, stderr) = concise(&p, &["app"]);
    assert_eq!((code, sites), (0, vec![]), "{stderr}");
    assert!(stderr.contains(&note(".")), "{stderr}");
    for args in [&[][..], &["--touched", "api.py"]] {
        let (code, sites, stderr) = concise_in(&p.dir.join("app"), args);
        assert_eq!((code, sites), (0, vec![]), "{args:?}: {stderr}");
        assert!(stderr.contains(&note("..")), "{args:?}: {stderr}");
    }
    // A run over the root, or a file checked in its project, leaves nothing out.
    let (_, sites, stderr) = concise(&p, &[]);
    assert_eq!(sites, ["app/api.py:5:12", "tools/report.py:5:5"]);
    assert!(!stderr.contains("leave out"), "{stderr}");
    let (_, sites, stderr) = concise_in(&p.dir.join("app"), &["api.py"]);
    assert_eq!(sites, ["api.py:5:12"]);
    assert!(!stderr.contains("leave out"), "{stderr}");
    // A chosen set of files that imports nothing outside it is no such run.
    let (_, sites, stderr) = concise(&p, &["tools"]);
    assert_eq!(sites, ["tools/report.py:5:5"]);
    assert!(!stderr.contains("leave out"), "{stderr}");
    // An import under `if TYPE_CHECKING:` never runs.
    p.write(
        "tools/report.py",
        "from typing import TYPE_CHECKING\n\nif TYPE_CHECKING:\n    from lib.clients import fetch\n",
    );
    let (_, _, stderr) = concise(&p, &["tools"]);
    assert!(!stderr.contains("leave out"), "{stderr}");
    // A plain import, a star import, and an import in a function all run; a relative import
    // past the top-level package names nothing. The note names three modules.
    p.write("lib/a.py", "")
        .write("lib/b.py", "")
        .write("lib/c.py", "")
        .write(
            "tools/report.py",
            "import lib.a\nfrom lib.b import *\nfrom lib.clients import fetch\n\n\ndef late():\n    from lib import c\n    from ... import gone\n",
        );
    let (_, _, stderr) = concise(&p, &["tools"]);
    assert!(
        stderr.contains(
            "note: the analyzed files import 5 project module(s) that PATHS leave out: `lib` (lib/__init__.py), `lib.a` (lib/a.py), `lib.b` (lib/b.py), ...; "
        ),
        "{stderr}"
    );
}

#[test]
fn a_run_notes_the_left_out_packages_an_import_runs_first() {
    let p = Project::new("paths_left_out_packages");
    p.write("heki.toml", "")
        .write("app/__init__.py", "")
        .write("app/api/__init__.py", "")
        .write(
            "app/api/handler.py",
            "from app.api.helper import f\n\n\nasync def h():\n    return f()\n",
        )
        .write("app/api/helper.py", "def f():\n    return 1\n");
    // `app/api/helper.py` is analyzed, and Python runs `app/__init__.py` before it.
    let note = "note: the analyzed files import 1 project module(s) that PATHS leave out: `app` (app/__init__.py); reports that need their code are missing";
    let (code, sites, stderr) = concise(&p, &["app/api"]);
    assert_eq!((code, sites), (0, vec![]), "{stderr}");
    assert!(stderr.contains(note), "{stderr}");
    // The project, and the package that holds `app/__init__.py`, leave nothing out.
    for args in [&[][..], &["app"]] {
        let (_, _, stderr) = concise(&p, args);
        assert!(!stderr.contains("leave out"), "{args:?}: {stderr}");
    }
    // A directory without `__init__.py` is a namespace package: there is no file to run.
    std::fs::remove_file(p.dir.join("app/__init__.py")).unwrap();
    let (_, _, stderr) = concise(&p, &["app/api"]);
    assert!(!stderr.contains("leave out"), "{stderr}");
}

#[cfg(unix)]
#[test]
fn a_left_out_module_file_linked_to_another_is_named_by_the_file_it_links_to() {
    let p = Project::new("paths_left_out_symlink");
    p.write("heki.toml", "")
        .write(
            "app/handler.py",
            "import lib\nfrom lib.clients import get\n\n\nasync def h():\n    return get(lib)\n",
        )
        .write("lib/__init__.py", "")
        .write("lib/impl.py", "def get():\n    return 1\n");
    std::os::unix::fs::symlink(p.dir.join("lib/impl.py"), p.dir.join("lib/clients.py")).unwrap();
    // As discovery names it, `lib/clients.py` is the module of the file it links to,
    // `lib.impl`: of the modules the imports name, only the package `lib` is a file left out.
    let note = "note: the analyzed files import 1 project module(s) that PATHS leave out: `lib` (lib/__init__.py); reports that need their code are missing";
    let (code, sites, stderr) = concise(&p, &["app"]);
    assert_eq!((code, sites), (0, vec![]), "{stderr}");
    assert!(stderr.contains(note), "{stderr}");
}

#[test]
fn a_run_notes_the_project_modules_a_by_name_import_loads() {
    let p = Project::new("paths_left_out_by_name");
    p.write("heki.toml", "").write("app/__init__.py", "").write(
        "app/handler.py",
        "import importlib\n\n\nasync def h():\n    return importlib.import_module(\"lib.clients\").get()\n",
    );
    // One cache folder for every run: a stored result must not hide a module created since.
    let cache = p.dir.with_extension("cache");
    let cached = |args: &[&str]| {
        let out = common::heki_command()
            .args(["check", "--output-format", "concise"])
            .args(args)
            .current_dir(&p.dir)
            .env_remove("HEKI_NO_CACHE")
            .env("HEKI_CACHE_DIR", &cache)
            .output()
            .unwrap();
        (out.status.code(), String::from_utf8(out.stderr).unwrap())
    };
    // The run over `app` analyzes the whole project, and keeps that result.
    let (code, stderr) = cached(&["app"]);
    assert_eq!(code, Some(0), "{stderr}");
    assert!(!stderr.contains("leave out"), "{stderr}");
    // A module created since leaves files out of the same run.
    p.write("lib/__init__.py", "")
        .write("lib/clients.py", "def get():\n    return 1\n");
    let note = "note: the analyzed files import 2 project module(s) that PATHS leave out: `lib` (lib/__init__.py), `lib.clients` (lib/clients.py)";
    for _ in 0..2 {
        let (code, stderr) = cached(&["app"]);
        assert_eq!(code, Some(0), "{stderr}");
        assert!(stderr.contains(note), "{stderr}");
    }
    let (_, _, stderr) = concise(&p, &[]);
    assert!(!stderr.contains("leave out"), "{stderr}");
}

#[test]
fn other_commands_take_a_file_as_its_project() {
    let p = app("paths_commands");
    // The summaries of every function of the project, which a snapshot records with `MUT103`
    // enabled.
    let config = p.read("heki.toml");
    p.write(
        "heki.toml",
        &format!("{config}extend-select = [\"MUT103\"]\n"),
    );
    let (code, stdout, stderr) = p.heki(&["snapshot", "app/api.py"]);
    assert_eq!(code, 0, "{stderr}");
    let snapshot: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert!(
        snapshot["functions"]["app.users:fetch_name"].is_object(),
        "{stdout}"
    );
    p.write("heki.toml", &config);
    let (code, stdout, stderr) = p.heki(&["recommend", "--output-format", "json", "app/api.py"]);
    assert_eq!(code, 0, "{stderr}");
    let report: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(report["analyzed"]["files"], 4, "{stdout}");
    assert_eq!(
        report["analyzed"]["left_out"]["python_files"], 0,
        "{stdout}"
    );
    // The prompt names the file among the touched ones.
    let (code, stdout, stderr) = p.heki(&[
        "check",
        "--output-format",
        "json",
        "app/api.py",
        "--generate-prompt",
    ]);
    assert_eq!(code, 0, "{stderr}");
    let prompt: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(
        prompt["configuration"]["touched"],
        serde_json::json!(["app/api.py"])
    );
    assert_eq!(prompt["diagnostics"]["total"], 1, "{stdout}");
}
