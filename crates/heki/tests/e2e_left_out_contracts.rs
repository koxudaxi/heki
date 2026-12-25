//! What an import contract reports of the import of a project module that `exclude` or an ignore file
//! leaves out of the run: what it reports while the module is analyzed, or, when the contract only
//! lists what it allows, what it reports while the module has no file.

mod common;

use common::{Project, fresh_dir, init_repository};
use serde_json::Value;
use std::process::Command;

const CHECK: [&str; 3] = ["check", "--output-format", "json"];

fn records(p: &Project) -> Vec<Value> {
    let (code, out, err) = p.heki(&CHECK);
    assert!(code == 0 || code == 1, "{code}: {err}");
    common::of_rules(serde_json::from_str(&out).unwrap())
}

/// The records of `heki check`, without what a module that no file heki read defines cannot have:
/// the proof of what its import loads.
fn reports(p: &Project) -> Vec<Value> {
    let mut found = records(p);
    for record in &mut found {
        let record = record.as_object_mut().unwrap();
        record.remove("certainty");
        record.remove("premises");
    }
    found
}

/// Leave `files` out of the run by an ignore file, or by `extend-exclude` before `config`.
fn leave_out(p: &Project, files: &[&str], by_exclude: bool, config: &str) {
    let ignored = files.iter().filter(|_| !by_exclude);
    p.write(
        ".hekiignore",
        &ignored.map(|f| format!("/{f}\n")).collect::<String>(),
    );
    let excluded = files.iter().filter(|_| by_exclude);
    let excluded: Vec<String> = excluded.map(|f| format!("\"{f}\"")).collect();
    let exclude = format!("extend-exclude = [{}]\n", excluded.join(", "));
    p.write("heki.toml", &format!("{exclude}{config}"));
}

/// The reports of `config`, the same while `files` are analyzed and while they are left out.
fn alike(p: &Project, files: &[&str], config: &str, what: &str) -> Vec<Value> {
    leave_out(p, &[], false, config);
    let analyzed = reports(p);
    for by_exclude in [false, true] {
        leave_out(p, files, by_exclude, config);
        let left_out = reports(p);
        assert_eq!(left_out, analyzed, "{what}\n{config}");
    }
    analyzed
}

/// The reports of `config`, whose contracts only list what they allow, the same while `files` are
/// left out and while they are gone, as they are then.
fn as_without(p: &Project, files: &[&str], config: &str, what: &str) -> Vec<Value> {
    leave_out(p, files, false, config);
    let left_out = records(p);
    for file in files.iter().map(|file| p.dir.join(file)) {
        let gone = match file.is_dir() {
            true => std::fs::remove_dir_all(file),
            false => std::fs::remove_file(file),
        };
        gone.unwrap();
    }
    assert_eq!(left_out, records(p), "{what}\n{config}");
    left_out
}

fn messages(records: &[Value]) -> Vec<&str> {
    let message = |r: &Value| (r["rule_code"] == "IMP201").then_some(());
    assert!(records.iter().all(|r| message(r).is_some()), "{records:#?}");
    (records.iter())
        .map(|r| r["message"].as_str().unwrap())
        .collect()
}

const UNMATCHED: &str = "[lint]\nunmatched-contract-entries = \"ignore\"\n\n";

/// What each part of a contract says of `from pkg import sub` and `import pkg.sub.deep` holds
/// without the file: an accepted pair, the walk past an allowed module, a package above the module
/// named, and a layer.
#[test]
fn each_part_of_a_contract_holds_for_a_module_left_out() {
    let p = Project::new("left_out_parts");
    p.write("web.py", "")
        .write("low.py", "from pkg import api\n")
        .write("pkg/__init__.py", "")
        .write("pkg/api.py", "")
        .write("pkg/sub.py", "")
        .write("pkg/within/__init__.py", "")
        .write("pkg/within/deep.py", "");
    let left_out = ["pkg/api.py", "pkg/sub.py", "pkg/within"];
    let found = |app: &str, init: &str, keys: &str| {
        p.write("app.py", app).write("pkg/__init__.py", init);
        let config = format!("[[import-boundaries]]\nname = \"w\"\n{keys}\n");
        let records = alike(&p, &left_out, &config, app);
        messages(&records).join("\n")
    };
    let pair = "importers = [\"app\"]\nforbid-imports = [\"pkg.*\"]\nexclude = [{ importer = \"app\", imported = \"pkg.sub\" }]\nreach = \"all\"";
    assert_eq!(found("from pkg import sub\n", "", pair), "");
    let past = "importers = [\"app\"]\nforbid-imports = [\"web\"]\nallow-imports = [\"pkg.sub\"]\nreach = \"all\"";
    let init = "import web\nfrom . import sub\n";
    let walked = found("from pkg import sub\n", init, past);
    assert!(
        walked.contains("imports `pkg.sub` while `app` loads, and `web` through it"),
        "{walked}"
    );
    let above = "importers = [\"app\"]\nforbid-imports = [\"pkg.within\"]\nreach = \"all\"";
    let named = found("import pkg.within.deep\n", "", above);
    assert!(
        named.contains("imports `pkg.within` while `app` loads"),
        "{named}"
    );
    let layered = found("", "", "layers = [\"*.api\", \"low\"]");
    assert!(
        layered.contains("imports `pkg.api` while `low` loads, in the layer `*.api` above `low`"),
        "{layered}"
    );
}

/// Contracts of every kind that forbids a module of [`written`] by one of its keys.
const FORBIDDING: [(&str, &str); 8] = [
    (
        "wall",
        "importers = [\"app.*\", \"free\"]\nforbid-imports = [\"pkg.*\", \"gone\"]\nallow-imports = [\"pkg.deep\"]\nexclude = [{ importer = \"app.a\", imported = \"pkg.sub\" }]",
    ),
    (
        "one",
        "importers = [\"app.*\"]\nforbid-imports = [\"pkg.deep\", \"gone\"]\ntype-checking = \"report\"\nunresolved = \"report\"",
    ),
    (
        "names",
        "importers = [\"app.*\"]\nforbid-imports = [\"pkg.sub.x\", \"pkg.deep.part.x\"]\nmodule-reads = \"report\"",
    ),
    (
        "past",
        "importers = [\"app.*\", \"free\"]\nforbid-imports = [\"low\"]\nallow-imports = [\"pkg.sub\", \"pkg.deep.part\"]",
    ),
    (
        "layers",
        "layers = [\"pkg.deep.*\", \"pkg.sub\", \"app.*\", \"low\"]",
    ),
    (
        "apart",
        "independent = [\"app.*\", \"pkg.*\", \"gone\", \"low\"]",
    ),
    ("entered", "entry-packages = [\"pkg.deep\"]"),
    (
        "relative",
        "importers = [\"pkg.*\"]\nallow-imports = [\"<stdlib>\", \"pkg.kept\", \"low\"]\nrelative-imports = [\"pkg.sub\", \"pkg.deep\"]",
    ),
];

/// Contracts that only list what they allow of the modules of [`written`].
const ALLOWING: [(&str, &str); 3] = [
    (
        "outside",
        "importers = [\"app.*\", \"free\"]\nallow-imports = [\"<stdlib>\", \"<third-party>\", \"app.*\", \"pkg.*\"]",
    ),
    (
        "listed",
        "importers = [\"app.*\", \"free\", \"pkg.*\"]\nallow-imports = [\"<stdlib>\", \"pkg\", \"pkg.sub\", \"gone\"]\nunresolved = \"report\"\nmodule-reads = \"report\"",
    ),
    ("none", "importers = [\"app.*\", \"pkg.*\"]"),
];

/// The contracts `kinds`, each with every `reach`.
fn contracts(kinds: &[(&str, &str)]) -> String {
    let mut config = String::new();
    for reach in ["statement", "import-time", "all"] {
        for (name, keys) in kinds {
            config += &format!(
                "[[import-boundaries]]\nname = \"{name}-{reach}\"\n{keys}\nreach = \"{reach}\"\n\n"
            );
        }
    }
    config
}

/// The modules the generated projects leave out, which import nothing: what they import is read by
/// no run that leaves them out.
const LEFT_OUT: [&str; 4] = ["pkg/sub.py", "pkg/deep", "gone.py", "ns/part.py"];

/// A project whose module `importer` holds `imports`.
fn written(p: &Project, imports: &[(&str, String)]) {
    let of = |module: &str| -> String {
        (imports.iter())
            .filter(|(importer, _)| *importer == module)
            .map(|(_, text)| text.as_str())
            .collect()
    };
    p.write("app/__init__.py", "")
        .write("app/a.py", &of("app.a"))
        .write("app/b.py", &of("app.b"))
        .write("free.py", &of("free"))
        .write("low.py", &of("low"))
        .write("pkg/__init__.py", &of("pkg"))
        .write("pkg/kept.py", &of("pkg.kept"))
        .write("pkg/sub.py", "x = 1\n")
        .write("pkg/deep/__init__.py", "")
        .write("pkg/deep/part.py", "x = 1\n")
        .write("gone.py", "x = 1\n")
        .write("ns/part.py", "x = 1\n");
}

/// The modules an import of [`written`] may name, each with its package.
const NAMED: [(&str, &str); 8] = [
    ("", "gone"),
    ("", "free"),
    ("", "low"),
    ("pkg", "sub"),
    ("pkg", "kept"),
    ("pkg", "deep"),
    ("pkg.deep", "part"),
    ("ns", "part"),
];

/// The spellings of an import of the module `name` of `package`, in the package `of`.
fn spellings((package, name): (&str, &str), of: &str) -> Vec<String> {
    let dot = if package.is_empty() { "" } else { "." };
    let full = format!("{package}{dot}{name}");
    let mut out = vec![
        format!("import {full}\n"),
        format!("import {full} as other\n\nprint(other)\n"),
        format!("try:\n    import {full}\nexcept ImportError:\n    pass\n"),
        format!("lazy import {full}\n"),
        format!("def load():\n    import {full}\n\n    return {full}\n"),
        format!("import importlib\n\nfound = importlib.import_module('{full}')\n"),
        format!("from typing import TYPE_CHECKING\n\nif TYPE_CHECKING:\n    import {full}\n"),
    ];
    if !matches!(name, "free" | "low" | "kept" | "deep") {
        out.push(format!("from {full} import x\n"));
        out.push(format!("from {full} import *\n"));
        out.push(format!("import {full}\n\nprint({full}.x)\n"));
    }
    if !package.is_empty() {
        out.push(format!("from {package} import {name}\n"));
        out.push(format!("lazy from {package} import {name}\n"));
        out.push(format!(
            "def take():\n    from {package} import {name}\n\n    return {name}\n"
        ));
    }
    if of == "pkg"
        && let Some(below) = package.strip_prefix("pkg")
    {
        let below = below.trim_start_matches('.');
        out.push(format!("from .{below} import {name}\n"));
    }
    out
}

/// Each spelling of the import of a module left out, by itself, gives a contract that forbids the
/// reports it gives while the module is analyzed, and one that only allows those without its file.
#[test]
fn every_spelling_gives_the_reports_of_the_analyzed_module() {
    let p = Project::new("left_out_spellings");
    let [forbidding, allowing] =
        [&FORBIDDING[..], &ALLOWING].map(|kinds| format!("{UNMATCHED}{}", contracts(kinds)));
    let (mut reported, mut not_allowed) = (0, 0);
    for named in NAMED
        .into_iter()
        .filter(|(_, name)| !["free", "low", "kept"].contains(name))
    {
        for (importer, of) in [("app.a", "app"), ("app.b", "app"), ("pkg.kept", "pkg")] {
            for text in spellings(named, of) {
                written(&p, &[(importer, text.clone())]);
                let what = format!("{importer}: {text}");
                reported += alike(&p, &LEFT_OUT, &forbidding, &what).len();
                not_allowed += as_without(&p, &LEFT_OUT, &allowing, &what).len();
            }
        }
    }
    assert!(
        reported > 150 && not_allowed > 150,
        "{reported} {not_allowed}"
    );
}

/// Over projects drawn from a seed, every contract that forbids reports in the files that stay what
/// it reports while the run leaves no file out, and every contract that only allows what it reports
/// without the files left out. A run that keeps the analysis of the one before, of another project or
/// of this one with its imports a line higher, reports the same as one that keeps nothing.
#[test]
fn drawn_projects_give_the_reports_of_the_whole_project() {
    let p = Project::new("left_out_drawn");
    let [forbidding, allowing] =
        [&FORBIDDING[..], &ALLOWING].map(|kinds| format!("{UNMATCHED}{}", contracts(kinds)));
    let both = format!("{forbidding}{}", contracts(&ALLOWING));
    let cache = fresh_dir("cache");
    let (mut reported, mut not_allowed) = (0, 0);
    for seed in 0..24_u64 {
        let mut state = seed;
        let mut below = |n: usize| {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1);
            (state >> 33) as usize % n
        };
        let mut imports = Vec::new();
        for _ in 0..4 + below(8) {
            let importer = ["app.a", "app.b", "free", "low", "pkg", "pkg.kept"][below(6)];
            let named = NAMED[below(NAMED.len())];
            let of = importer.split('.').next().unwrap();
            let spelled = spellings(named, of);
            imports.push((importer, spelled[below(spelled.len())].clone()));
        }
        let what = format!("{seed}: {imports:#?}");
        for above in ["", "# A comment above the imports.\n"] {
            let mut imports = imports.clone();
            for importer in ["app.a", "app.b", "free", "low", "pkg", "pkg.kept"] {
                imports.insert(0, (importer, above.to_owned()));
            }
            written(&p, &imports);
            leave_out(&p, &LEFT_OUT, false, &both);
            let (_, way) = p.heki_incrementally(&cache, &CHECK);
            assert!(above.is_empty() || way.starts_with("warm"), "{way}: {what}");
        }
        reported += alike(&p, &LEFT_OUT, &forbidding, &what).len();
        not_allowed += as_without(&p, &LEFT_OUT, &allowing, &what).len();
    }
    std::fs::remove_dir_all(cache).unwrap();
    assert!(
        reported > 200 && not_allowed > 100,
        "{reported} {not_allowed}"
    );
}

/// A contract that only lists the modules it allows sees the analyzed files alone: `from pkg import
/// sub` counts as an import of `pkg`, whose own imports are not what loading `pkg.sub` adds, a module
/// left out below no package is a third-party one, and a read of a module names it as an import does.
/// A `relative-imports` entry makes the contract judge the modules left out.
#[test]
fn a_list_of_allowed_modules_sees_the_analyzed_files_alone() {
    let p = Project::new("left_out_allowed");
    p.write("pkg/__init__.py", "import web\n")
        .write("pkg/sub.py", "")
        .write("web.py", "")
        .write("gone.py", "")
        .write(".hekiignore", "sub.py\ngone.py\n");
    let relative = "\"<stdlib>\", \"pkg\"]\nrelative-imports = [\"other\"";
    for (app, allowed, expected) in [
        ("from pkg import sub\n", "\"pkg\"", None),
        ("from pkg import sub\n", "\"pkg.*\"", None),
        ("from pkg import sub\n", "", Some("imports `pkg.sub` while")),
        ("import pkg.sub\n", "\"web\"", None),
        ("import gone\n", "\"<third-party>\"", None),
        ("import gone\n", "", Some("imports `gone` while")),
        (
            "import sys\n\nfound = sys.modules[\"pkg.sub\"]\n",
            "\"<stdlib>\", \"<third-party>\"",
            None,
        ),
        (
            "import pkg.sub\n",
            relative,
            Some("imports `pkg.sub` while"),
        ),
        (
            "import sys\n\nfound = sys.modules[\"pkg.sub\"]\n",
            relative,
            Some("reads `pkg.sub`"),
        ),
    ] {
        p.write("app.py", app).write(
            "heki.toml",
            &format!("[[import-boundaries]]\nname = \"w\"\nimporters = [\"app\"]\nallow-imports = [{allowed}]\nmodule-reads = \"report\"\n"),
        );
        let found = reports(&p);
        let found = messages(&found);
        assert_eq!(
            found.len(),
            usize::from(expected.is_some()),
            "{app}{found:?}"
        );
        assert!(expected.is_none_or(|e| found[0].contains(e)), "{found:?}");
    }
}

/// An entry of a contract that names a module left out and another object of its package names both,
/// as it does while the module is analyzed. For a contract that only lists what it allows, it names
/// the object.
#[test]
fn an_entry_that_names_a_module_left_out_and_an_object_is_an_error() {
    let p = Project::new("left_out_two_readings");
    p.write("pkg/__init__.py", "sub = 42\n")
        .write("pkg/sub.py", "")
        .write("app.py", "from pkg import sub\n");
    for (keys, is_error) in [
        ("forbid-imports = [\"pkg.sub\"]", true),
        ("allow-imports = [\"pkg.sub\"]", false),
    ] {
        for (ignored, is_error) in [("", true), ("sub.py\n", is_error)] {
            p.write(".hekiignore", ignored).write(
                "heki.toml",
                &format!("[[import-boundaries]]\nname = \"w\"\nimporters = [\"app\"]\n{keys}\n"),
            );
            let (code, out, err) = p.heki(&["check"]);
            assert_eq!(
                code,
                if is_error { 2 } else { 0 },
                "{keys} {ignored}: {out}{err}"
            );
            assert_eq!(
                err.contains("names both the module"),
                is_error,
                "{keys} {ignored}: {err}"
            );
        }
    }
}

/// The body of a package may load a module left out, which may import a name of the package before its
/// `__getattr__` is bound: the import is one of the submodule, as while the module is analyzed.
#[test]
fn a_module_left_out_may_load_before_the_hook_of_a_package() {
    let p = Project::new("left_out_hook");
    let hook = "def __getattr__(name):\n    if name == \"sub\":\n        return 1\n    raise AttributeError(name)\n";
    p.write("app.py", "from pkg import sub\n")
        .write("pkg/sub.py", "")
        .write("pkg/other.py", "");
    for first in ["sub", "other"] {
        p.write(
            "pkg/__init__.py",
            &format!("from . import {first}\n\n{hook}"),
        );
        for keys in ["", "reach = \"all\"\n"] {
            let config = format!(
                "[[import-boundaries]]\nname = \"w\"\nimporters = [\"app\"]\nforbid-imports = [\"pkg.sub\"]\n{keys}"
            );
            let found = alike(&p, &[&format!("pkg/{first}.py")], &config, first);
            assert_eq!(found.len(), 1, "{first}: {found:#?}");
        }
    }
}

/// A rule without a contract has no module left out in its import graph: heki knows no file of one.
#[test]
fn a_rule_without_a_contract_does_not_see_a_module_left_out() {
    let p = Project::new("left_out_graph_rules");
    p.write(
        "src/pkg/__init__.py",
        "from pkg import config\nimport tests.tools\n",
    )
    .write("src/pkg/config.py", "")
    .write("tests/tools.py", "")
    .write(".hekiignore", "config.py\ntools.py\n")
    .write("pyproject.toml", "[project]\nname = \"pkg\"\n");
    for selected in ["IMP104", "ALL"] {
        for contract in [
            "",
            "[[import-boundaries]]\nname = \"w\"\nimporters = [\"pkg\"]\nforbid-imports = [\"other\"]\nreach = \"all\"\n",
        ] {
            p.write("heki.toml", &format!("{UNMATCHED}{contract}"));
            let args = ["check", "--select", selected];
            let (code, out, err) = p.heki(&args);
            assert!(code < 2 && !out.contains("IMP104"), "{code}: {out}{err}");
        }
    }
}

/// An import that loads a file heki did not read is not proved: neither a package above the module
/// that is left out, nor a submodule its package may hand out itself.
#[test]
fn no_report_through_a_module_left_out_is_exact() {
    let p = Project::new("left_out_proof");
    let config = |keys: &str| {
        format!(
            "src = [\"one\", \"two\"]\n\n[[import-boundaries]]\nname = \"w\"\nimporters = [\"app\"]\n{keys}\n"
        )
    };
    let certainties = || -> Vec<String> {
        let (_, out, err) = p.heki(&["check", "--heuristic", "--output-format", "json"]);
        let found: Vec<Value> = serde_json::from_str(&out).expect(&err);
        assert!(!found.is_empty(), "{err}");
        let certainty = |r: &Value| r["certainty"].as_str().unwrap().to_owned();
        found.iter().map(certainty).collect()
    };
    let hook = "def __getattr__(name):\n    if name == \"child\":\n        return 1\n    raise AttributeError(name)\n";
    for (left_out, analyzed, app, keys) in [
        (
            "one/pkg/__init__.pyi",
            ("one/pkg/child.py", ""),
            "import pkg.child\n",
            "forbid-imports = [\"pkg\"]\nreach = \"all\"",
        ),
        (
            "one/pkg/__init__.py",
            ("two/pkg/child.py", ""),
            "import pkg.child\n",
            "forbid-imports = [\"pkg\"]\nreach = \"all\"",
        ),
        (
            "one/pkg/__init__.py",
            ("one/pkg/child.py", "import low\n"),
            "from pkg.child import run\n",
            "forbid-imports = [\"low\"]\nreach = \"all\"",
        ),
        (
            "one/pkg/child.py",
            ("one/pkg/__init__.py", hook),
            "from pkg import child\n",
            "forbid-imports = [\"pkg\"]",
        ),
    ] {
        p.write("low.py", "").write("app.py", app);
        p.write("heki.toml", &config(keys));
        p.write(left_out, "").write(analyzed.0, analyzed.1);
        p.write(".hekiignore", &format!("/{left_out}\n"));
        let found = certainties();
        assert!(
            found.iter().all(|c| c == "heuristic"),
            "{left_out}: {app}{found:?}"
        );
        std::fs::remove_file(p.dir.join(analyzed.0)).unwrap();
        std::fs::remove_file(p.dir.join(left_out)).unwrap();
    }
    // Without such a file, the import of the module is proved.
    p.write("one/pkg/child.py", "")
        .write(".hekiignore", "")
        .write("app.py", "import pkg.child\n")
        .write("heki.toml", &config("forbid-imports = [\"pkg.child\"]"));
    assert_eq!(certainties(), ["exact"]);
}

/// An entry that names a module left out matches the imports of it, so it is none that matches
/// nothing. One that names no file is.
#[test]
fn an_entry_of_a_module_left_out_names_a_module() {
    let p = Project::new("left_out_entries");
    p.write("pkg/__init__.py", "")
        .write("pkg/within/__init__.py", "")
        .write("pkg/within/deep.py", "")
        .write("app.py", "import pkg.within.deep\n")
        .write(".hekiignore", "within/\n");
    for (entry, matches) in [
        ("pkg.within", true),
        ("pkg.within.deep", true),
        ("pkg.within.*", true),
        ("pkg.gone", false),
        ("pkg.gone.*", false),
    ] {
        p.write(
            "heki.toml",
            &format!("[[import-boundaries]]\nname = \"w\"\nimporters = [\"app\"]\nforbid-imports = [\"{entry}\"]\n"),
        );
        let (_, _, err) = p.heki(&["check"]);
        assert_eq!(!err.contains("no module"), matches, "{entry}: {err}");
    }
    // The importers of `exclude` are modules a contract judges, which one left out is not.
    let pair = |importer: &str, imported: &str| {
        format!("{{ importer = \"{importer}\", imported = \"{imported}\" }}")
    };
    for (excluded, matches) in [
        ("\"pkg.within\"".to_owned(), false),
        (pair("pkg.within.deep", "pkg"), false),
        (pair("app", "pkg.within.deep"), true),
        (pair("app", "pkg.within.__init__"), true),
        (pair("app", "pkg.gone"), false),
    ] {
        p.write(
            "heki.toml",
            &format!("[[import-boundaries]]\nname = \"w\"\nimporters = [\"app\", \"pkg\"]\nforbid-imports = [\"pkg.*\"]\nexclude = [{excluded}]\n"),
        );
        let (_, _, err) = p.heki(&["check"]);
        assert_eq!(!err.contains("no module"), matches, "{excluded}: {err}");
    }
}

/// `--since` judges the base with the files its commit has: a module that came since is new to an
/// import of it, though the run leaves its file out.
#[test]
fn the_base_of_a_comparison_has_the_files_of_its_commit() {
    let p = Project::new("left_out_since");
    p.write("pkg/__init__.py", "")
        .write("low.py", "from pkg import api\n")
        .write(".hekiignore", "api.py\n")
        .write(
            "heki.toml",
            "[lint]\nunmatched-contract-entries = \"ignore\"\n\n[[import-boundaries]]\nname = \"w\"\nlayers = [\"*.api\", \"low\"]\n",
        );
    let git = |args: &[&str]| {
        let done = Command::new("git").current_dir(&p.dir).args(args).status();
        assert!(done.unwrap().success(), "{args:?}");
    };
    let commit = |message: &str| {
        git(&["add", "-A"]);
        let user = ["-c", "user.name=t", "-c", "user.email=t@example.com"];
        git(&[&user[..], &["commit", "-q", "-m", message]].concat());
    };
    init_repository(&p.dir);
    commit("before");
    let since = || p.heki(&["check", "--since", "HEAD"]);
    assert_eq!(since().0, 0);
    p.write("pkg/api.py", "");
    let (code, out, err) = since();
    assert!(code == 1 && out.contains("imports `pkg.api`"), "{out}{err}");
    commit("after");
    assert_eq!(since().0, 0);
}
