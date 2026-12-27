//! What a run says of the project files its files import and `exclude` or an ignore file leaves
//! out: no contract is checked in them, and an import wall still judges the import of one.

mod common;

use common::{Project, init_repository};
use std::process::Command;

/// A write-owners contract that `cogs/config.py` breaks, and a wall no file breaks.
const CONTRACTS: &str = "\
[[write-owners]]
name = \"status\"
targets = [\"app.Order.status\"]
allowed-writers = [\"app\"]

[[import-boundaries]]
name = \"app-alone\"
importers = [\"other\"]
forbid-imports = [\"cogs.*\"]
";

fn bot(name: &str, config: &str) -> Project {
    let p = Project::new(name);
    p.write(
        "app.py",
        "from cogs import config\nimport cogs.views\nimport yaml\n\n\nclass Order:\n    status = 'new'\n\n\ndef main() -> object:\n    return config, cogs.views, yaml\n",
    )
    .write("other.py", "")
    .write("cogs/__init__.py", "")
    .write("cogs/views.py", "")
    .write(
        "cogs/config.py",
        "from app import Order\n\n\ndef reset(order: Order) -> None:\n    order.status = 'new'\n",
    )
    .write("heki.toml", &format!("{config}{CONTRACTS}"));
    p
}

/// The exit code of `heki check` and the lines of stderr that name files left out.
fn told(p: &Project) -> (i32, Vec<String>) {
    let (code, out, err) = p.heki(&["check"]);
    assert_eq!(out, "", "{err}");
    let lines = err.lines().filter(|l| l.contains("left out"));
    (code, lines.map(str::to_owned).collect())
}

const BY_IGNORE_FILE: &str = "note: the analyzed files import 1 project file(s) that are left \
     out, so no contract is checked in them: `cogs.config` (cogs/config.py, by an ignore file); add \
     `!cogs/config.py` to `.hekiignore` to check one, or leave it if no contract is about it";

#[test]
fn a_run_names_the_imported_files_an_ignore_file_leaves_out() {
    let p = bot("left_out_ignored", "");
    // Analyzed, the file is a violation.
    let (code, out, _) = p.heki(&["check"]);
    assert!(code == 1 && out.contains("cogs/config.py:5:"), "{out}");

    p.write(".hekiignore", "config.py\n");
    assert_eq!(told(&p), (0, vec![BY_IGNORE_FILE.to_owned()]));
    p.write(".hekiignore", "config.py\n!cogs/config.py\n");
    assert_eq!(p.heki(&["check"]).0, 1);

    // Git's own files count inside a working tree, also for a file Git tracks.
    p.write(".hekiignore", "")
        .write(".gitignore", "config.py\n");
    init_repository(&p.dir);
    let add = ["add", "-f", "cogs/config.py"];
    let added = Command::new("git").current_dir(&p.dir).args(add).status();
    assert!(added.unwrap().success());
    assert_eq!(told(&p), (0, vec![BY_IGNORE_FILE.to_owned()]));

    // A pattern brings a file back only when no directory above it stays left out.
    p.write(".gitignore", "cogs/\n");
    let (code, lines) = told(&p);
    assert_eq!((code, lines.len()), (0, 1), "{lines:?}");
    assert!(
        lines[0].contains("import 2 project file(s)") && lines[0].contains("add `!cogs/` to"),
        "{lines:?}"
    );
    p.write(".hekiignore", "!cogs/\n");
    assert_eq!(p.heki(&["check"]).0, 1);
}

#[test]
fn a_run_names_the_imported_files_exclude_leaves_out() {
    let line = "note: the analyzed files import 1 project file(s) that are left out, so no contract \
         is checked in them: `cogs.config` (cogs/config.py, by `exclude`); change `exclude` or \
         `extend-exclude` (Ruff's count where heki sets no `exclude`) to check one, or leave it if \
         no contract is about it";
    for (i, exclude) in [
        "extend-exclude = [\"cogs/config.py\"]",
        "exclude = [\"./cogs/config.py\"]",
    ]
    .iter()
    .enumerate()
    {
        let p = bot(&format!("left_out_exclude_{i}"), &format!("{exclude}\n"));
        assert_eq!(told(&p), (0, vec![line.to_owned()]), "{exclude}");
    }
    // Ruff's lists are inherited.
    let p = bot("left_out_ruff", "");
    p.write(
        "pyproject.toml",
        "[tool.ruff]\nextend-exclude = [\"cogs/config.py\"]\n",
    );
    assert_eq!(told(&p), (0, vec![line.to_owned()]));
    // One way for each kind, three examples, and the count of all.
    p.write("pyproject.toml", "")
        .write(
            "heki.toml",
            &format!("extend-exclude = [\"cogs/config.py\"]\n{CONTRACTS}"),
        )
        .write(".hekiignore", "gen_*.py\n")
        .write("other.py", "import gen_a\nimport gen_b\nimport gen_c\n");
    for name in ["gen_a.py", "gen_b.py", "gen_c.py"] {
        p.write(name, "");
    }
    let (_, lines) = told(&p);
    assert!(
        lines[0].contains("import 4 project file(s)")
            && lines[0].contains("`gen_b` (gen_b.py, by an ignore file), ...; add `!gen_a.py` to `.hekiignore`, or change `exclude`"),
        "{lines:?}"
    );
}

/// A run that names no contract, a file the analyzed code does not import, one that defines
/// another module than the import asks for, and a run told not to look say nothing.
#[test]
fn files_no_contract_could_be_about_are_not_named() {
    let p = bot("left_out_quiet", "");
    p.write(".hekiignore", "config.py\n").write("heki.toml", "");
    assert_eq!(told(&p), (0, vec![]));
    p.write(
        "heki.toml",
        &format!("[lint]\nunchecked-contracts = \"ignore\"\n\n{CONTRACTS}"),
    );
    assert_eq!(told(&p), (0, vec![]));
    // The import of `yaml` finds the library, not a file no source root holds.
    p.write(".hekiignore", "tools/\nunused.py\n")
        .write("cogs/config.py", "")
        .write("heki.toml", CONTRACTS)
        .write("unused.py", "")
        .write("tools/yaml.py", "");
    assert_eq!(told(&p), (0, vec![]));
    // A file only the paths leave out has a note of its own.
    p.write("shell/run.py", "import app\n");
    let (code, _, err) = p.heki(&["check", "shell"]);
    assert!(
        code == 0
            && err.contains("that PATHS leave out")
            && !err.contains("no contract is checked"),
        "{err}"
    );
}

#[test]
fn unchecked_contracts_makes_a_left_out_file_fail_the_run() {
    let p = bot(
        "left_out_strict",
        "[lint]\nunchecked-contracts = \"error\"\n\n",
    );
    p.write(".hekiignore", "config.py\n");
    let (code, out, err) = p.heki(&["check", "--output-format", "json"]);
    let records: serde_json::Value = serde_json::from_str(&out).unwrap();
    let place = ["rule_code", "path", "severity"].map(|key| records[0][key].as_str().unwrap());
    assert_eq!(
        (code, records.as_array().unwrap().len(), place),
        (1, 1, ["unchecked-contracts", "cogs/config.py", "error"]),
        "{err}"
    );
}

/// Source roots and packages of workspace members are where imports find their modules. A
/// directory of data beside `gen.pyi` is no package that hides it.
#[test]
fn a_left_out_file_is_found_below_each_source_root() {
    let p = bot("left_out_roots", "src = [\"src\", \"lib\"]\n");
    p.write("src/one/__init__.py", "import two.gen\nimport two.made\n")
        .write("lib/two/__init__.py", "")
        .write("lib/two/gen.pyi", "")
        .write("lib/two/made/__init__.py", "")
        .write("lib/two/gen/data.json", "{}")
        .write("cogs/config.py", "")
        .write(".hekiignore", "gen.pyi\nmade/\n");
    let (_, lines) = told(&p);
    assert!(
        lines.len() == 1
            && lines[0].contains(
                "`two.gen` (lib/two/gen.pyi, by an ignore file), `two.made` \
                 (lib/two/made/__init__.py, by an ignore file)"
            ),
        "{lines:?}"
    );
}

/// The module beside a stub is the one that runs.
#[test]
fn a_stub_does_not_hide_the_left_out_module_beside_it() {
    let p = bot("left_out_stub", "");
    p.write("cogs/config.pyi", "")
        .write(".hekiignore", "config.py\n");
    assert_eq!(told(&p).1.len(), 1, "{:?}", told(&p));
    assert!(told(&p).1[0].contains("`cogs.config` (cogs/config.py, by an ignore file)"));
    for file in ["cogs/config.py", "cogs/config.pyi"] {
        std::fs::remove_file(p.dir.join(file)).unwrap();
    }
    p.write("cogs/config/__init__.pyi", "")
        .write("cogs/config/__init__.py", "")
        .write(".hekiignore", "cogs/config/__init__.py\n");
    assert!(told(&p).1[0].contains("`cogs.config` (cogs/config/__init__.py, by an ignore file)"));
}

/// The wall names a module that no analyzed file defines: the import of it breaks the wall
/// whether the module is there or not.
#[test]
fn an_import_wall_judges_the_import_of_a_file_left_out() {
    let p = Project::new("left_out_wall");
    p.write("pkg/__init__.py", "")
        .write("pkg/web/__init__.py", "")
        .write("pkg/web/views.py", "")
        .write(
            "pkg/core.py",
            "import importlib\n\nimport pkg.web.views\nfrom pkg.web.views import show\n\n\ndef load(flag: bool) -> object:\n    return importlib.import_module('pkg.web.views' if flag else 'pkg.web.gone'), show\n",
        )
        .write(".hekiignore", "views.py\n");
    let wall = |keys: &str| {
        format!("[[import-boundaries]]\nname = \"w\"\nimporters = [\"pkg.core\"]\n{keys}\n")
    };
    let found = |keys: &str| {
        p.write("heki.toml", &wall(keys));
        let (_, out, err) = p.heki(&["check", "--output-format", "concise"]);
        assert!(err.contains("no contract is checked in them"), "{err}");
        let lines = out.lines().filter(|l| l.contains(" IMP20"));
        let places = lines.map(|l| {
            let mut parts = l.splitn(3, ' ');
            (
                parts.next().unwrap().to_owned(),
                parts.next().unwrap().to_owned(),
            )
        });
        places.collect::<Vec<_>>()
    };
    let all = [
        ("pkg/core.py:3:8:".to_owned(), "IMP201".to_owned()),
        ("pkg/core.py:4:27:".to_owned(), "IMP201".to_owned()),
        ("pkg/core.py:8:12:".to_owned(), "IMP201".to_owned()),
    ];
    assert_eq!(found("forbid-imports = [\"pkg.web.*\"]"), all);
    // A walk reports a module once for each importer, the package it loads first, and the name
    // that the importer takes of the module.
    let walked = found("forbid-imports = [\"pkg.web.*\"]\nreach = \"all\"");
    assert_eq!(
        walked,
        [&all[0], &all[0], &all[1], &all[2]].map(Clone::clone)
    );
    // Neither what the contract does not name nor what it does not list as allowed is a claim
    // about a module heki does not see.
    for keys in [
        "forbid-imports = [\"pkg.db\"]",
        "allow-imports = [\"importlib\"]",
        "forbid-imports = [\"pkg.web.*\"]\nallow-imports = [\"pkg.web.*\"]",
    ] {
        assert_eq!(found(keys), [], "{keys}");
    }
    // A module allowed only through a relative import.
    let relative = found("allow-imports = [\"importlib\"]\nrelative-imports = [\"pkg.web.views\"]");
    assert_eq!(relative, all[..2]);
}

/// What a `from` import takes of a module counts for the wall as it does while the module is
/// analyzed: the names a contract allows, forbids, or excludes.
#[test]
fn a_wall_judges_the_names_an_import_takes_of_a_file_left_out() {
    let p = Project::new("left_out_names");
    p.write("pkg/__init__.py", "")
        .write("pkg/config.py", "x = 1\nsecret = 2\n")
        .write(
            "pkg/core.py",
            "from pkg.config import x\nfrom pkg.config import secret\n\nboth = [x, secret]\n",
        );
    let found = |keys: &str, ignored: &str| {
        let wall = "[[import-boundaries]]\nname = \"w\"\nimporters = [\"pkg.core\"]\n";
        p.write("heki.toml", &format!("{wall}{keys}\n"))
            .write(".hekiignore", ignored);
        let (_, out, err) = p.heki(&["check", "--output-format", "json"]);
        assert_eq!(
            err.contains("no contract is checked in them"),
            !ignored.is_empty()
        );
        let records: Vec<serde_json::Value> = serde_json::from_str(&out).unwrap();
        let of_wall = records.iter().filter(|r| r["path"] == "pkg/core.py");
        of_wall
            .map(|r| (r["rule_code"].to_string(), r["line"].as_u64().unwrap()))
            .collect::<Vec<_>>()
    };
    for keys in [
        "forbid-imports = [\"pkg.*\"]\nallow-imports = [\"pkg.config.x*\"]",
        "forbid-imports = [\"pkg.*\"]\nallow-imports = [\"pkg.config.x\"]",
        "forbid-imports = [\"pkg.config.sec*\"]",
        "forbid-imports = [\"pkg.config.secret\"]",
        "forbid-imports = [\"pkg.*\"]\nexclude = [{ importer = \"pkg.core\", imported = \"pkg.config.x*\" }]",
    ] {
        for reach in ["", "\nreach = \"all\""] {
            let keys = format!("{keys}{reach}");
            let analyzed = found(&keys, "");
            assert_eq!(analyzed, [("\"IMP201\"".to_owned(), 2)], "{keys}");
            assert_eq!(found(&keys, "config.py\n"), analyzed, "{keys}");
        }
    }
}

/// The reports of a wall on `app.py`, the same while `sub*` below `pkg` is analyzed and while it is
/// left out, where no file proves what the import loads.
fn alike(p: &Project, keys: &str, app: &str) -> Vec<String> {
    p.write("app.py", app).write(
        "heki.toml",
        &format!("[[import-boundaries]]\nname = \"w\"\nimporters = [\"app\"]\n{keys}\n"),
    );
    let [analyzed, left_out] = ["", "sub*\n"].map(|ignored| {
        p.write(".hekiignore", ignored);
        let (_, out, _) = p.heki(&["check", "--output-format", "concise"]);
        let lines = out.lines().filter(|l| l.starts_with("app.py:"));
        lines
            .map(|l| l.replace("[error, heuristic]", "[error]"))
            .collect::<Vec<_>>()
    });
    assert_eq!(left_out, analyzed, "{keys}\n{app}");
    analyzed
}

/// An entry of a submodule names it once its file is left out, whether the package imports the
/// submodule, which binds its name, or knows nothing of it.
#[test]
fn an_entry_of_a_submodule_names_the_file_left_out() {
    let p = Project::new("left_out_submodule");
    p.write("pkg/sub.py", "x = 1\n");
    for (init, app) in [
        "import pkg.sub\n",
        "from pkg import sub\n",
        "from pkg.sub import x\n",
        "import importlib\n\nsub = importlib.import_module('pkg.sub')\n",
    ]
    .iter()
    .flat_map(|app| ["from . import sub\n", ""].map(|init| (init, app)))
    {
        p.write("pkg/__init__.py", init);
        for (keys, broken) in [
            ("", true),
            ("allow-imports = [\"pkg.sub\"]", false),
            (
                "exclude = [{ importer = \"app\", imported = \"pkg.sub\" }]",
                false,
            ),
        ] {
            for (forbidden, reach) in [
                ("pkg.*", "statement"),
                ("pkg.s*", "statement"),
                ("pkg.s*", "all"),
                ("pkg.sub", "statement"),
                ("pkg.sub", "all"),
            ] {
                let keys =
                    format!("forbid-imports = [\"{forbidden}\"]\nreach = \"{reach}\"\n{keys}");
                let found = alike(&p, &keys, app);
                assert_eq!(!found.is_empty(), broken, "{keys}\n{init}\n{app}");
            }
        }
    }
}

/// Importing a module runs the packages above it first, also when its file is left out: a walk
/// follows what they import, past a file the contract allows too.
#[test]
fn a_walk_enters_the_packages_above_a_file_left_out() {
    let p = Project::new("left_out_below_a_package");
    p.write("web.py", "")
        .write("pkg/__init__.py", "import web\nfrom . import sub\n")
        .write("pkg/sub.py", "x = 1\n")
        .write("pkg/subs/__init__.py", "")
        .write("pkg/subs/deep.py", "");
    let checking = "from typing import TYPE_CHECKING\n\nif TYPE_CHECKING:\n    import pkg.sub\n";
    for reach in ["all", "import-time"] {
        for forbidden in ["web", "pkg.__init__"] {
            let keys = format!(
                "forbid-imports = [\"{forbidden}\"]\nallow-imports = [\"pkg.sub\"]\nreach = \"{reach}\""
            );
            for app in [
                "import pkg.subs.deep\n",
                "import importlib\n\nsub = importlib.import_module('pkg.sub')\n",
                "from pkg.sub import x\n",
                "import pkg.sub\n",
            ] {
                assert!(!alike(&p, &keys, app).is_empty(), "{keys}\n{app}");
            }
            assert!(alike(&p, &keys, checking).is_empty(), "{keys}");
        }
    }
}

/// A walk reports a file left out once for each importer, at the nearest import of it, as it does
/// an analyzed one. Names of it that a contract forbids are reported where an import takes them.
#[test]
fn a_walk_reports_a_file_left_out_once() {
    let p = Project::new("left_out_walk");
    p.write("pkg/__init__.py", "")
        .write("pkg/sub.py", "x = 1\ny = 2\n")
        .write("pkg/bridge.py", "import pkg.sub\n")
        .write("pkg/more.py", "from pkg.sub import y\n");
    for reach in ["all", "import-time"] {
        for (forbidden, app, lines) in [
            (
                "\"pkg.sub\"",
                "import pkg.bridge\nimport pkg.sub\n",
                &[2][..],
            ),
            ("\"pkg.sub\"", "import pkg.bridge\nimport pkg.more\n", &[1]),
            ("\"pkg.sub\"", "import pkg.more\n", &[1]),
            (
                "\"pkg.sub\"",
                "import pkg.sub\nfrom pkg.sub import x\n",
                &[1],
            ),
            (
                "\"pkg.sub.x\", \"pkg.sub.y\"",
                "import pkg.more\nfrom pkg.sub import x\nfrom pkg.sub import y\n",
                &[1, 2, 3],
            ),
        ] {
            let keys = format!("forbid-imports = [{forbidden}]\nreach = \"{reach}\"");
            let mut found: Vec<usize> = (alike(&p, &keys, app).iter())
                .map(|l| l.split(':').nth(1).unwrap().parse().unwrap())
                .collect();
            found.sort_unstable();
            assert_eq!(found, lines, "{keys}\n{app}");
        }
    }
}

/// The `IMP201` reports of the contract `keys` over `files`, the same while the files that begin
/// with `path` are analyzed and while an ignore file, `extend-exclude`, or PATHS leaves them out.
fn reported(path: &str, files: &[(&str, &str)], keys: &str) -> Vec<serde_json::Value> {
    let p = Project::new("left_out_judged");
    // A directory among PATHS: the run analyzes what they name alone.
    p.write("other/__init__.py", "");
    for (path, text) in files {
        p.write(path, text);
    }
    let contract = format!("[[import-boundaries]]\nname = \"w\"\n{keys}\n");
    let reports = |ignored: &str, setting: &str, paths: &[&str]| {
        p.write(".hekiignore", ignored)
            .write("heki.toml", &format!("{setting}{contract}"));
        let check = ["check", "--select", "IMP201", "--output-format", "json"];
        let (code, out, err) = p.heki(&[&check[..], paths].concat());
        let mut records: Vec<serde_json::Value> = serde_json::from_str(&out).expect(&err);
        let error = |r: &serde_json::Value| r["severity"] == "error";
        assert_eq!(code, i32::from(records.iter().any(error)), "{err}");
        // The others are of entries that name no analyzed module.
        records.retain(|r| r["rule_code"] == "IMP201");
        let exact = records.iter().any(|r| r["certainty"] == "exact");
        for record in &mut records {
            for key in ["certainty", "premises"] {
                record.as_object_mut().unwrap().remove(key);
            }
        }
        (records, exact)
    };
    let excluding = |path: &str| format!("extend-exclude = [\"{path}\"]\n");
    let (analyzed, _) = reports("", &excluding("none"), &[]);
    let kept = files.iter().map(|&(path, _)| path);
    let kept: Vec<&str> = (["other"].into_iter())
        .chain(kept.filter(|kept| !kept.starts_with(path)))
        .collect();
    for (way, (found, exact)) in [
        (
            "an ignore file",
            reports(&format!("/{path}*\n"), &excluding("none"), &[]),
        ),
        (
            "`extend-exclude`",
            reports("", &excluding(&format!("{path}*")), &[]),
        ),
        ("PATHS", reports("", &excluding("none"), &kept)),
    ] {
        assert_eq!(found, analyzed, "{way}\n{keys}\n{files:?}");
        // No code of a file left out proves what the import loads.
        assert!(!exact, "{way}\n{keys}\n{files:?}");
    }
    analyzed
}

/// The messages of [`reported`] without the files below `pkg/sub`.
fn judged(files: &[(&str, &str)], keys: &str) -> Vec<String> {
    (reported("pkg/sub", files, keys).iter())
        .map(|r| r["message"].as_str().unwrap().to_owned())
        .collect()
}

/// `from pkg import sub` loads the module `pkg.sub` for every part of a contract, whether or not
/// the run analyzes it.
#[test]
fn every_part_of_a_contract_judges_a_from_import_of_a_module_left_out() {
    let importing = |init| {
        [
            ("web.py", ""),
            ("pkg/__init__.py", init),
            ("pkg/sub.py", "x = 1\n"),
            ("app.py", "from pkg import sub\n"),
        ]
    };
    let own = "`<module>` imports `pkg.sub` while `app` loads";
    let forbidden = &format!("{own}, a forbidden import of `w`");
    let through = &format!("{own}, and `web` through it, a forbidden import of `w`");
    let above = &format!("{own}, in the layer `*.sub` above `app`, a forbidden import of `w`");
    let apart =
        &format!("{own}, in `pkg.*`, which is independent of `app`, a forbidden import of `w`");
    let inside = &format!(
        "{own}, inside `pkg`, which is entered through `pkg` only, a forbidden import of `w`"
    );
    let app = |keys: &str| format!("importers = [\"app\"]\n{keys}");
    let walked = "import web\nfrom . import sub\n";
    for (init, keys, message) in [
        ("", app("forbid-imports = [\"pkg.sub\"]"), Some(forbidden)),
        (
            "from . import sub\n",
            app("forbid-imports = [\"pkg.sub\"]"),
            Some(forbidden),
        ),
        // An import pair accepts the module as it accepts an analyzed one.
        (
            "",
            app(
                "forbid-imports = [\"pkg.*\"]\nexclude = [{ importer = \"app\", imported = \"pkg.sub\" }]",
            ),
            None,
        ),
        // An allowed module does not stop a walk through the package that loads before it.
        (
            walked,
            app("forbid-imports = [\"web\"]\nallow-imports = [\"pkg.sub\"]"),
            None,
        ),
        ("", "layers = [\"*.sub\", \"app\"]".to_owned(), Some(above)),
        (
            "",
            "independent = [\"pkg.*\", \"app\"]".to_owned(),
            Some(apart),
        ),
        ("", "entry-packages = [\"pkg\"]".to_owned(), Some(inside)),
    ] {
        for reach in ["statement", "import-time", "all"] {
            let walks = init == walked && reach != "statement";
            let found = judged(&importing(init), &format!("{keys}\nreach = \"{reach}\""));
            let message = if walks { Some(through) } else { message };
            // Entered from `app`, the package itself is a module of the other entry.
            let of_sub = found
                .iter()
                .filter(|m| !keys.contains("independent") || *m == apart);
            assert_eq!(
                of_sub.collect::<Vec<_>>(),
                Vec::from_iter(message),
                "{keys}"
            );
        }
    }
}

/// An import of `pkg.sub.deep` loads `pkg.sub` first, which a walk judges by its own name: not as
/// one the import spells, and not past a pair that accepts the import.
#[test]
fn a_walk_judges_a_package_left_out_above_the_module_imported() {
    let files = |app| {
        [
            ("pkg/__init__.py", ""),
            ("pkg/sub/__init__.py", ""),
            ("pkg/sub/deep.py", "x = 1\n"),
            ("app.py", app),
            ("way.py", "import pkg.sub.deep\n"),
        ]
    };
    let forbidden = "importers = [\"app\"]\nforbid-imports = [\"pkg.sub\"]\nreach = \"all\"";
    for (app, message) in [
        (
            "import pkg.sub.deep\n",
            "imports `pkg.sub` while `app` loads",
        ),
        (
            "from pkg.sub.deep import x\n",
            "imports `pkg.sub` while `app` loads",
        ),
        (
            "import way\n",
            "imports `way` while `app` loads, and `pkg.sub` through it",
        ),
    ] {
        // Also while the package alone is left out, above a module that is analyzed. A pair that
        // accepts the package is not one of the import, which names the module.
        let unused = "exclude = [{ importer = \"*\", imported = \"pkg.sub\" }]";
        for path in ["pkg/sub", "pkg/sub/__init__.py"] {
            for keys in [forbidden, &format!("{forbidden}\n{unused}")] {
                let found = reported(path, &files(app), keys);
                let told = found[0]["message"].as_str().unwrap();
                assert!(found.len() == 1 && told.contains(message), "{found:?}");
            }
        }
    }
    let statement = "importers = [\"app\"]\nforbid-imports = [\"pkg.sub\"]";
    let accepted =
        format!("{forbidden}\nexclude = [{{ importer = \"app\", imported = \"pkg.sub.deep\" }}]");
    for keys in [statement, &accepted] {
        assert!(
            judged(&files("import pkg.sub.deep\n"), keys).is_empty(),
            "{keys}"
        );
    }
    let relative = "importers = [\"app\"]\nforbid-imports = [\"web\"]\nrelative-imports = [\"pkg.sub\"]\nreach = \"all\"";
    assert!(judged(&files("import pkg.sub.deep\n"), relative).is_empty());
}

/// A step that only may take a module left out does not repeat the report of the importer's own
/// import of it.
#[test]
fn a_module_left_out_that_a_step_may_take_is_told_once() {
    let files = [
        ("pkg/__init__.py", "from . import sub\nfrom .sub import *\n"),
        ("pkg/sub.py", "x = 1\n"),
        ("app.py", "from pkg.sub import x\n"),
    ];
    let keys = "importers = [\"app\"]\nforbid-imports = [\"pkg.sub.*\"]\nreach = \"all\"";
    let told = "`<module>` imports `pkg.sub.x` while `app` loads, a forbidden import of `w`";
    assert_eq!(judged(&files, keys), [told]);
}

/// The name that a package binds is what `from pkg import sub` takes, whatever file beside it the
/// run leaves out: the contract judges the import as without the file.
#[test]
fn a_name_the_package_binds_is_no_module_left_out() {
    for binding in ["sub = 1\n", "from other import sub\n"] {
        for (keys, reported) in [
            ("forbid-imports = [\"pkg.sub\"]", 1),
            (
                "forbid-imports = [\"pkg\"]\nallow-imports = [\"pkg.sub\"]",
                0,
            ),
        ] {
            for reach in ["statement", "all"] {
                let p = Project::new("left_out_bound");
                p.write("pkg/__init__.py", binding)
                    .write("other.py", "sub = 1\n")
                    .write("app.py", "from pkg import sub\n")
                    .write(".hekiignore", "/pkg/sub.py\n")
                    .write(
                        "heki.toml",
                        &format!("[[import-boundaries]]\nname = \"w\"\nimporters = [\"app\"]\n{keys}\nreach = \"{reach}\"\n"),
                    );
                let reports = || p.heki(&["check", "--output-format", "concise"]).1;
                let without = reports();
                assert_eq!(without.matches("IMP201").count(), reported, "{without}");
                p.write("pkg/sub.py", "");
                assert_eq!(reports(), without, "{binding}{keys}");
            }
        }
    }
}

/// Only a file that an import finds is a module: no source of an extension module, and none in a
/// package that looks elsewhere. A package that adds a directory to its path looks in its own
/// first. A snapshot that records the module, which `IMP107` compares with, changes nothing.
#[test]
fn a_module_left_out_is_a_file_an_import_finds() {
    let added = "from pkgutil import extend_path\n\n__path__ = extend_path(__path__, __name__)\n";
    for (package, file, found) in [
        ("", "sub.py", true),
        ("", "sub/__init__.py", true),
        ("", "sub.cpython-315-x86_64-linux-gnu.so", true),
        ("", "sub.cp315-win_amd64.pyd", true),
        ("", "sub.pyx", false),
        ("", "sub.cpp", false),
        (added, "sub.py", true),
        ("__path__ = [\"elsewhere\"]\n", "sub.py", false),
    ] {
        let p = Project::new("left_out_kinds");
        p.write(
            "pyproject.toml",
            "[project]\nname = \"pkg\"\n\n[tool.heki.lint]\nextend-select = [\"IMP107\"]\n\n[[tool.heki.import-boundaries]]\nname = \"w\"\nlayers = [\"*.sub\", \"app\"]\n",
        )
        .write("pkg/__init__.py", package)
        .write("pkg/sub.py", "x = 1\n")
        .write("app.py", "from pkg import sub\n");
        assert_eq!(p.heki(&["snapshot", "--write"]).0, 0);
        std::fs::remove_file(p.dir.join("pkg/sub.py")).unwrap();
        p.write(".hekiignore", "/pkg/sub*\n")
            .write(&format!("pkg/{file}"), "");
        let judged = || {
            let (_, out, _) = p.heki(&["check", "--output-format", "concise"]);
            out.contains("IMP201")
        };
        assert_eq!(judged(), found, "{package}{file} with the snapshot");
        std::fs::remove_file(p.dir.join(".heki-summary-snapshot.json")).unwrap();
        assert_eq!(judged(), found, "{package}{file}");
    }
}

/// heki does not know the names of a module left out. A walk reports a forbidden one once, and a
/// name that a step takes only where the contract forbids that name alone. The report of the
/// importer's own import shows the first name it takes.
#[test]
fn a_walk_reports_no_name_taken_of_a_forbidden_module_left_out() {
    let p = Project::new("left_out_names");
    p.write(".hekiignore", "/pkg/sub.py\n")
        .write("pkg/__init__.py", "")
        .write("pkg/sub.py", "x = 1\ny = 2\n")
        .write("via.py", "from pkg.sub import x, y\n");
    let through = |name: &str| {
        format!(
            "`<module>` imports `via` while `app` loads, and `{name}` through it, a forbidden import of `w`"
        )
    };
    let own = |name: &str| {
        format!("`<module>` imports `{name}` while `app` loads, a forbidden import of `w`")
    };
    for (forbidden, app, told) in [
        ("pkg.sub.*", "import via\n", vec![through("pkg.sub")]),
        ("pkg.sub.y", "import via\n", vec![through("pkg.sub.y")]),
        (
            "pkg.sub.*",
            "import via\nfrom pkg.sub import x, y\n",
            vec![own("pkg.sub.x")],
        ),
        (
            "pkg.sub.*",
            "import pkg.sub.deep\nfrom pkg.sub import x, y\n",
            vec![own("pkg.sub"), own("pkg.sub.deep"), own("pkg.sub.x")],
        ),
    ] {
        p.write("app.py", app).write(
            "heki.toml",
            &format!("[[import-boundaries]]\nname = \"w\"\nimporters = [\"app\"]\nforbid-imports = [\"{forbidden}\"]\nreach = \"all\"\n"),
        );
        let (_, out, err) = p.heki(&["check", "--output-format", "json"]);
        let records: Vec<serde_json::Value> = serde_json::from_str(&out).expect(&err);
        let found: Vec<&str> = (records.iter().map(|r| r["message"].as_str().unwrap())).collect();
        assert_eq!(found, told, "{forbidden}\n{app}");
    }
}

/// Each module that an import by name may take is one the import names, also a package above
/// another of them.
#[test]
fn each_module_an_import_by_name_may_take_is_judged() {
    let files = [
        ("pkg/__init__.py", ""),
        ("pkg/sub/__init__.py", ""),
        ("pkg/sub/deep.py", ""),
        (
            "app.py",
            "import sys\nfrom importlib import import_module\n\nimport_module(\"pkg.sub\" if sys.argv else \"pkg.sub.deep\")\n",
        ),
    ];
    let message = "`<module>` imports `pkg.sub` or `pkg.sub.deep` by name while `app` loads, which `w` allows only through a relative import";
    for reach in ["statement", "all"] {
        for (relative, told) in [("pkg.sub.*", vec![message]), ("pkg.sub.deep", vec![])] {
            let keys = format!(
                "importers = [\"app\"]\nrelative-imports = [\"{relative}\"]\nallow-imports = [\"<stdlib>\", \"pkg.sub\"]\nreach = \"{reach}\""
            );
            assert_eq!(judged(&files, &keys), told, "{keys}");
        }
    }
}

/// The steps of a chain name the module left out that an import loads, not its package, and so
/// does the help on where to cut the chain.
#[test]
fn a_chain_names_the_module_left_out_it_passes() {
    let files = [
        ("web.py", ""),
        ("wide.py", "import web\n"),
        ("pkg/__init__.py", "import web\nimport wide\n"),
        ("pkg/sub.py", ""),
        ("via.py", "from pkg import sub\n"),
        ("app.py", "import via\n"),
    ];
    let keys = "importers = [\"app\"]\nforbid-imports = [\"web\"]\nreach = \"import-time\"";
    let found = reported("pkg/sub", &files, keys);
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(
        found[0]["related"][0]["message"],
        "`via` imports `pkg.sub` while it loads, which loads its package `pkg` first"
    );
    assert_eq!(
        found[0]["help"],
        "every chain of imports from `app` to `web` goes through the import of `pkg.sub` in `via`: move it into the functions of `via` that use it"
    );
}

/// Nothing is claimed of a name that the package binds to something else, that its
/// `__getattr__` gives, or that no file has.
#[test]
fn a_name_that_is_no_module_left_out_breaks_no_layer() {
    let p = Project::new("left_out_no_module");
    p.write("app.py", "from pkg import sub\n")
        .write(".hekiignore", "sub.py\n")
        .write(
            "heki.toml",
            "[[import-boundaries]]\nname = \"w\"\nlayers = [\"*.sub\", \"app\"]\n",
        );
    let hook = "def __getattr__(name: str) -> object:\n    if name == \"sub\":\n        return 1\n    raise AttributeError(name)\n";
    for (init, file, breaks) in [
        ("", false, false),
        ("", true, true),
        ("sub = 1\n", true, false),
        ("def sub() -> None: ...\n", true, false),
        ("from .sub import sub\n", true, false),
        (hook, true, false),
    ] {
        p.write("pkg/__init__.py", init);
        if file {
            p.write("pkg/sub.py", "def sub() -> None: ...\n");
        }
        let (code, out, err) = p.heki(&["check", "--output-format", "concise"]);
        assert_eq!(code, i32::from(breaks), "{init}: {out}{err}");
        assert_eq!(
            out.contains("IMP201 [error, heuristic]"),
            breaks,
            "{init}: {out}"
        );
    }
}

/// `sys.modules["pkg.sub"]` is the module of that name, whatever object of it the package binds the
/// name to.
#[test]
fn a_read_of_sys_modules_names_the_module_of_its_key() {
    let files = [
        ("pkg/__init__.py", "from pkg.sub import sub\n"),
        ("pkg/sub.py", "def sub() -> None: ...\n"),
        (
            "app.py",
            "import sys\n\n\ndef f() -> object:\n    return sys.modules[\"pkg.sub\"]\n",
        ),
    ];
    let above = ", in the layer `pkg.sub` above `app`";
    for (keys, why) in [
        ("importers = [\"app\"]\nforbid-imports = [\"pkg.*\"]", ""),
        (
            "importers = [\"app\"]\nforbid-imports = [\"<project>\"]",
            "",
        ),
        ("layers = [\"pkg.sub\", \"app\"]", above),
    ] {
        let found = judged(&files, &format!("{keys}\nmodule-reads = \"report\""));
        let read = format!("`f` reads `pkg.sub` by value{why}, a forbidden import of `w`");
        assert_eq!(found, [read], "{keys}");
    }
}

/// A name the package binds itself is that name, whatever file of the same name is beside it; an
/// analyzed stub is not the implementation, whose code no run checked; and a directory is no file.
#[test]
fn only_a_file_an_import_loads_is_named() {
    let p = bot("left_out_resolved", "");
    p.write(".hekiignore", "config.py\n")
        .write("cogs/__init__.py", "config = 42\n");
    assert_eq!(told(&p), (0, vec![]));
    // A name it binds for type checkers alone is the submodule when the code runs.
    p.write(
        "cogs/__init__.py",
        "from typing import TYPE_CHECKING\n\nif TYPE_CHECKING:\n    from . import config\n",
    );
    assert_eq!(told(&p), (0, vec![BY_IGNORE_FILE.to_owned()]));
    p.write("cogs/__init__.py", "config = 42\n");
    // The import inside a function loads the submodule all the same.
    p.write(
        "more.py",
        "def load() -> object:\n    import cogs.config\n\n    return cogs\n",
    );
    assert_eq!(told(&p), (0, vec![BY_IGNORE_FILE.to_owned()]));

    p.write("more.py", "import gen\nimport generated\n")
        .write(".hekiignore", "gen.py\ngenerated.py\n")
        .write("cogs/config.py", "")
        .write("gen.pyi", "")
        .write("gen.py", "")
        .write("generated.py/data.txt", "");
    let (code, lines) = told(&p);
    assert!(
        code == 0
            && lines.len() == 1
            && lines[0].contains("import 1 project file(s)")
            && lines[0].contains("`gen` (gen.py, by an ignore file)"),
        "{lines:?}"
    );
}

/// A project whose root is a package imports its modules from there.
#[test]
fn a_left_out_file_beside_the_init_file_of_the_root_is_named() {
    let p = bot("left_out_root_package", "");
    p.write("__init__.py", "from . import gen\n")
        .write("gen.py", "")
        .write(".hekiignore", "gen.py\ncogs\n");
    let (code, lines) = told(&p);
    assert!(
        code == 0 && lines.len() == 1 && lines[0].contains("`gen` (gen.py, by an ignore file)"),
        "{lines:?}"
    );
}

/// The imports by name are looked up whatever rules run, in a run the cache answers too.
#[test]
fn a_left_out_file_an_import_by_name_loads_fails_the_run() {
    let p = Project::new("left_out_by_name");
    p.write(
        "app.py",
        "import importlib\n\n\nclass Order:\n    status = 'new'\n\n\ndef load() -> object:\n    return importlib.import_module('generated')\n",
    )
    .write("generated.py", "")
    .write(".hekiignore", "generated.py\n")
    .write(
        "heki.toml",
        "[lint]\nunchecked-contracts = \"error\"\n\n[[write-owners]]\nname = \"status\"\ntargets = [\"app.Order.status\"]\nallowed-writers = [\"app\"]\n",
    );
    for args in [&["check"][..], &["check", "--select", "IMP101"]] {
        let (code, _, err) = p.heki(args);
        assert!(
            code == 1 && err.contains("error: the analyzed files import 1 project file(s)"),
            "{args:?}: {err}"
        );
    }
}

/// A preview and a baseline update say what the run did not check, and fail for none of it.
#[test]
fn a_preview_and_an_update_name_the_files_left_out() {
    let p = bot(
        "left_out_preview",
        "[lint]\nunchecked-contracts = \"error\"\n\n",
    );
    p.write(".hekiignore", "config.py\n");
    let said = BY_IGNORE_FILE.replacen("note", "warning", 1);
    for args in [
        &["check", "--diff"][..],
        &["check", "--baseline", "b.toml", "--update-baseline"],
    ] {
        let (code, _, err) = p.heki(args);
        assert_eq!(
            (code, err.matches(&said).count()),
            (0, 1),
            "{args:?}: {err}"
        );
    }
    assert_eq!(p.heki(&["check"]).0, 1);
}

/// The lookups are bounded by the imports and the source roots, not by their product, where the
/// roots share the packages the imports name, and a run that stops there says so.
#[test]
fn a_run_that_cannot_look_up_every_import_says_so() {
    let p = Project::new("left_out_bound");
    let roots: Vec<String> = (0..210).map(|i| format!("root_{i}")).collect();
    let listed: Vec<String> = roots.iter().map(|root| format!("\"{root}\"")).collect();
    let imports: String = (0..210).map(|i| format!("import ns.gone_{i}\n")).collect();
    for root in &roots {
        p.write(&format!("{root}/ns/{root}_module.py"), "");
    }
    p.write(".hekiignore", "gone_*.py\n")
        .write(
            "heki.toml",
            &format!("src = [{}]\n{CONTRACTS}", listed.join(", ")),
        )
        .write(
            "app.py",
            &format!("class Order:\n    status = 'new'\n\n\n{imports}"),
        )
        .write("other.py", "")
        .write("cogs/__init__.py", "")
        .write("cogs/views.py", "");
    let stopped = "the imports of the analyzed files name more modules than heki looks up, so \
                   files left out may be missing here";
    let note = |p: &Project| told(p).1.join("\n");
    assert_eq!(note(&p), format!("note: {stopped}"));
    // The files found before are named.
    p.write("root_0/ns/gone_0.py", "");
    let said = note(&p);
    assert!(
        said.contains("`ns.gone_0` (root_0/ns/gone_0.py, by an ignore file)")
            && said.ends_with(stopped),
        "{said}"
    );
}
