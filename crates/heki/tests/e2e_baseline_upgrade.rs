//! `heki baseline upgrade` end to end through the real binary: on unchanged code, an entry that
//! matched nothing takes the key of the one report without an allowance that differs from it in
//! its function or its target in the same file, and keeps its group; two candidates, another
//! file, or a report with more sites never pair. The other reports the release adds are recorded
//! in the group `heki-<version>`, and the entries that match nothing go. A plain `heki check`
//! stays strict, the upgrade runs once per release, and baselines of versions 1 to 7 upgrade to
//! version 8, which names its writer and the contracts of the entries.

mod common;

use common::Project;
use serde_json::Value;

/// This heki: the workspace shares one version.
const RUNNING: &str = env!("CARGO_PKG_VERSION");

const STORE: &str = "\
class Store:
    def save(self) -> None:
        pass

    def load(self) -> None:
        pass
";

/// `run` calls `Store.save` and `walk` calls `Store.load` (`MUT204` each).
const USE: &str = "\
from pkg.store import Store


def run(x: Store):
    x.save()


def walk(x: Store):
    x.load()
";

/// A project with a strict `call-owners` contract on the methods of `pkg/store.py`, whose
/// baseline is `base.toml`, `pkg/use.py` holding `use_py`.
/// `stderr` with the spaces of each line collapsed: the rows of the changes are aligned.
fn flat(stderr: &str) -> String {
    (stderr.lines())
        .map(|line| line.split_whitespace().collect::<Vec<_>>().join(" ") + "\n")
        .collect()
}

fn project(name: &str, use_py: &str, lint: &str) -> Project {
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        &format!(
            "[project]\nname = \"t\"\n\n[tool.heki]\nbaseline = \"base.toml\"\n\n\
             [tool.heki.lint]\nselect = [\"EFF101\", \"MUT204\", \"MUT207\", \"IMP101\"]\nfail-on = \"warning\"\n{lint}\n\
             [[tool.heki.call-owners]]\nname = \"saves\"\n\
             targets = [\"pkg.store.Store.save\", \"pkg.store.Store.load\"]\n\
             allowed-callers = [\"pkg.store.*\"]\nunresolved = \"report\"\n"
        ),
    )
    .write("pkg/__init__.py", "")
    .write("pkg/store.py", STORE)
    .write("pkg/other.py", "")
    .write("pkg/use.py", use_py);
    p
}

/// The `MUT204` entry of `pkg/use.py` for `count` heuristic sites, in `group` (`, group =
/// "legacy"`, or empty for none), as an inline file writes it.
fn call(function: &str, method: &str, count: u32, group: &str) -> String {
    let count = match count {
        1 => ", heuristic = 1".to_owned(),
        n => format!(", count = {n}, heuristic = {n}"),
    };
    format!(
        "  {{ rule_code = \"MUT204\", path = \"pkg/use.py\", qualname = \"{function}\", \
         target = \"pkg.store.Store.{method}\"{count}{group} }},\n"
    )
}

/// [`call`] as the upgrade writes it: the entry names its contract, `saves`.
fn recorded_call(function: &str, method: &str, count: u32, group: &str) -> String {
    call(
        function,
        method,
        count,
        &format!(", contracts = [\"saves\"]{group}"),
    )
}

/// A baseline of `version` (and `written-by` line) with the group `legacy` and `entries`.
fn baseline(header: &str, entries: &[String]) -> String {
    format!(
        "{header}\ngroups = [\n  {{ name = \"legacy\", reason = \"known calls\" }},\n]\n\
         entries = [\n{}]\n",
        entries.concat()
    )
}

/// `heki baseline upgrade <args>` in `p`.
fn upgrade(p: &Project, args: &[&str]) -> (i32, String, String) {
    let mut all = vec!["baseline", "upgrade"];
    all.extend_from_slice(args);
    p.heki(&all)
}

/// The exit code of a plain `heki check` (which fails on warnings), and its stderr.
fn check(p: &Project) -> (i32, String) {
    let (code, _, stderr) = p.heki(&["check"]);
    (code, stderr)
}

const LEGACY: &str = ", group = \"legacy\"";

#[test]
fn an_entry_takes_the_key_of_the_report_one_part_away_and_keeps_its_group() {
    let p = project("up_rekey", USE, "");
    p.write(
        "base.toml",
        &baseline(
            "version = 5",
            &[
                call("run_old", "save", 1, LEGACY),
                call("walk", "load_old", 1, LEGACY),
            ],
        ),
    );
    let (code, stderr) = check(&p);
    assert_eq!(code, 1, "a plain check stays strict:\n{stderr}");

    let (code, stdout, stderr) = upgrade(&p, &[]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    assert!(
        stderr.contains(&format!(
            "Upgraded Ratchet baseline base.toml to {RUNNING} (2 entries)."
        )),
        "{stderr}"
    );
    assert!(
        flat(&stderr).contains("re-keyed, function changed: MUT204 1\n"),
        "{stderr}"
    );
    assert!(
        flat(&stderr).contains("re-keyed, target changed: MUT204 1\n"),
        "{stderr}"
    );
    assert!(
        !stderr.contains("recorded"),
        "nothing is recorded:\n{stderr}"
    );
    let written = p.read("base.toml");
    let expected = format!(
        "version = 8\nwritten-by = \"{RUNNING}\"\ngroups = [\n  {{ name = \"legacy\", reason = \"known calls\" }},\n]\n\
         entries = [\n{}{}]\n",
        recorded_call("run", "save", 1, LEGACY),
        recorded_call("walk", "load", 1, LEGACY)
    );
    assert!(written.ends_with(&expected), "{written}");
    let (code, stderr) = check(&p);
    assert_eq!(code, 0, "{stderr}");

    // The upgrade runs once: the file now names this heki.
    let (code, _, stderr) = upgrade(&p, &[]);
    assert_eq!(code, 2, "{stderr}");
    assert!(
        stderr.contains(&format!(
            "baseline `base.toml` was written by heki {RUNNING}, and this is heki {RUNNING}: there is nothing to upgrade"
        )),
        "{stderr}"
    );
}

#[test]
fn what_the_release_adds_is_recorded_in_its_group_and_stale_entries_go() {
    let code = "\
from pkg.store import Store


def run(x: Store):
    x.save()
    x.save()


def walk(x: Store):
    x.load()


def stay(x: Store):
    x.load()


def fresh(x: Store):
    x.save()
";
    let p = project("up_record", code, "baseline-reasons = \"required\"\n");
    p.write(
        "base.toml",
        &baseline(
            "version = 6\nwritten-by = \"0.0.1\"",
            &[
                call("run", "save", 1, LEGACY),
                call("walk", "load", 1, LEGACY),
                call("stay", "load", 3, LEGACY),
                call("gone", "other", 1, LEGACY),
                // Recorded as heuristic, exact now.
                "  { rule_code = \"EFF101\", path = \"pkg/io.py\", qualname = \"handler\", \
                 target = \"time.sleep\", heuristic = 1, group = \"legacy\" },\n"
                    .to_owned(),
            ],
        ),
    );
    p.write(
        "pkg/io.py",
        "import time\n\n\nasync def handler():\n    time.sleep(1)\n",
    );
    // Colored as `heki check` colors its summary: the count line in bold, the codes in red.
    let (code, stdout, colored) = upgrade(&p, &["--color", "always"]);
    for styled in [
        "\x1b[1mUpgraded Ratchet baseline base.toml from heki 0.0.1",
        ":  \x1b[1m\x1b[31mMUT204\x1b[0m  1",
    ] {
        assert!(colored.contains(styled), "{styled:?} in\n{colored}");
    }
    let stderr = common::uncolored(&colored);
    assert_eq!(code, 0, "{stdout}{stderr}");
    for line in [
        format!("Upgraded Ratchet baseline base.toml from heki 0.0.1 to {RUNNING} (5 entries)."),
        "  recorded, new report: MUT204 1".to_owned(),
        "  recorded, more sites: MUT204 1".to_owned(),
        "  recorded, more exact sites: EFF101 1".to_owned(),
        "  count changed: MUT204 1".to_owned(),
        "  removed, matched no report: MUT204 1".to_owned(),
        format!("The recorded reports are in group `heki-{RUNNING}`"),
    ] {
        assert!(
            flat(&stderr).contains(line.trim_start()),
            "{line:?} in\n{stderr}"
        );
    }
    let group = format!(", group = \"heki-{RUNNING}\"");
    let expected = format!(
        "groups = [\n  {{ name = \"heki-{RUNNING}\", reason = \"recorded by the upgrade from heki 0.0.1 to {RUNNING}\" }},\n  \
         {{ name = \"legacy\", reason = \"known calls\" }},\n]\nentries = [\n  \
         {{ rule_code = \"EFF101\", path = \"pkg/io.py\", qualname = \"handler\", target = \"time.sleep\"{group} }},\n\
         {}{}{}{}]\n",
        recorded_call("fresh", "save", 1, &group),
        recorded_call("run", "save", 2, &group),
        recorded_call("stay", "load", 1, LEGACY),
        recorded_call("walk", "load", 1, LEGACY),
    );
    let written = p.read("base.toml");
    assert!(written.ends_with(&expected), "{written}");
    // Every entry is in a group (`baseline-reasons = "required"`).
    let (code, stderr) = check(&p);
    assert_eq!(code, 0, "{stderr}");
}

#[test]
fn two_candidates_another_file_another_code_or_more_sites_never_pair() {
    let two_reports = "\
from pkg.store import Store


def run(x: Store):
    x.save()


def run2(x: Store):
    x.save()
";
    let twice = "\
from pkg.store import Store


def run(x: Store):
    x.save()
    x.save()
";
    let other_file = "  { rule_code = \"MUT204\", path = \"pkg/other.py\", qualname = \"run\", \
                      target = \"pkg.store.Store.save\", heuristic = 1, group = \"legacy\" },\n"
        .to_owned();
    // `MUT203` and `MUT204` are not one family.
    let other_code = "  { rule_code = \"MUT203\", path = \"pkg/use.py\", qualname = \"run\", \
                      target = \"pkg.store.Store.save\", heuristic = 1, group = \"legacy\" },\n"
        .to_owned();
    // A heuristic site recorded in another function: the report is exact now.
    let heuristic_handler =
        "  { rule_code = \"EFF101\", path = \"pkg/io.py\", qualname = \"old_handler\", \
                             target = \"time.sleep\", heuristic = 1, group = \"legacy\" },\n"
            .to_owned();
    let both = || {
        vec![
            call("run", "save", 1, LEGACY),
            call("walk", "load", 1, LEGACY),
        ]
    };
    let mut exact = both();
    exact.push(heuristic_handler);
    let mut other_code_entries = vec![other_code];
    other_code_entries.push(call("walk", "load", 1, LEGACY));
    for (name, code, entries, recorded, removed) in [
        // One entry, two reports one part away from it.
        (
            "up_two_reports",
            two_reports,
            vec![call("run_old", "save", 1, LEGACY)],
            "MUT204 2",
            "MUT204 1",
        ),
        // One report, two entries one part away from it.
        (
            "up_two_entries",
            USE,
            vec![
                call("run", "save_old", 1, LEGACY),
                call("run_old", "save", 1, LEGACY),
                call("walk", "load", 1, LEGACY),
            ],
            "MUT204 1",
            "MUT204 2",
        ),
        // The same function and target in another file.
        (
            "up_other_file",
            USE,
            vec![other_file, call("walk", "load", 1, LEGACY)],
            "MUT204 1",
            "MUT204 1",
        ),
        // The same function and target, of a code outside the report's family.
        (
            "up_other_code",
            USE,
            other_code_entries,
            "MUT204 1",
            "MUT203 1",
        ),
        // Fewer exact sites than the report has.
        ("up_more_exact", USE, exact, "EFF101 1", "EFF101 1"),
        // More sites than the entry allows.
        (
            "up_more_sites",
            twice,
            vec![call("run_old", "save", 1, LEGACY)],
            "MUT204 1",
            "MUT204 1",
        ),
    ] {
        let p = project(name, code, "");
        if name == "up_more_exact" {
            p.write(
                "pkg/io.py",
                "import time\n\n\nasync def handler():\n    time.sleep(1)\n",
            );
        }
        p.write("base.toml", &baseline("version = 5", &entries));
        let (code, stdout, stderr) = upgrade(&p, &[]);
        assert_eq!(code, 0, "{name}: {stdout}{stderr}");
        assert!(!stderr.contains("re-keyed"), "{name}:\n{stderr}");
        assert!(
            flat(&stderr).contains(&format!("recorded, new report: {recorded}\n")),
            "{name}:\n{stderr}"
        );
        assert!(
            flat(&stderr).contains(&format!("removed, matched no report: {removed}\n")),
            "{name}:\n{stderr}"
        );
    }
}

#[test]
fn an_entry_of_the_other_code_of_a_family_passes_to_the_report_with_its_group() {
    let p = project("up_family", USE, "");
    let unresolved = "  { rule_code = \"MUT207\", path = \"pkg/use.py\", qualname = \"run\", \
                      target = \"save\", group = \"legacy\" },\n"
        .to_owned();
    p.write(
        "base.toml",
        &baseline(
            "version = 5",
            &[unresolved, call("walk", "load", 1, LEGACY)],
        ),
    );
    let (code, stdout, stderr) = upgrade(&p, &[]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    assert!(
        flat(&stderr).contains("re-keyed, code changed: MUT204 1\n"),
        "{stderr}"
    );
    let written = p.read("base.toml");
    assert!(
        written.contains(&recorded_call("run", "save", 1, LEGACY)),
        "{written}"
    );
}

#[test]
fn a_group_entry_passes_to_the_smaller_group_of_its_modules() {
    let p = project("up_group", "", "");
    p.write("pkg/a.py", "from pkg import b\n")
        .write("pkg/b.py", "from pkg import a\n")
        .write("pkg/c.py", "");
    p.write(
        "base.toml",
        "version = 5\nentries = [\n  { rule_code = \"IMP101\", target = \"pkg.a, pkg.b, pkg.c\", heuristic = 1 },\n]\n",
    );
    let (code, stdout, stderr) = upgrade(&p, &["--heuristic"]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    assert!(
        flat(&stderr).contains("re-keyed, target changed: IMP101 1\n"),
        "{stderr}"
    );
    let written = p.read("base.toml");
    assert!(
        written
            .contains("  { rule_code = \"IMP101\", target = \"pkg.a, pkg.b\", heuristic = 1 },\n"),
        "{written}"
    );
}

#[test]
fn baselines_of_versions_1_to_6_upgrade_to_version_7() {
    for version in [
        "",
        "version = 2\n",
        "version = 3\n",
        "version = 4\n",
        "version = 5\n",
        "version = 6\n",
    ] {
        let p = project("up_versions", USE, "");
        p.write(
            "base.toml",
            &format!(
                "{version}\n[[entries]]\npath = \"pkg/use.py\"\nqualname = \"run_old\"\n\
                 rule_code = \"MUT204\"\ntarget = \"pkg.store.Store.save\"\ncount = 1\n\n\
                 [[entries]]\npath = \"pkg/use.py\"\nqualname = \"walk\"\n\
                 rule_code = \"MUT204\"\ntarget = \"pkg.store.Store.load\"\ncount = 1\n"
            ),
        );
        let (code, stdout, stderr) = upgrade(&p, &[]);
        assert_eq!(code, 0, "{version}: {stdout}{stderr}");
        assert!(
            flat(&stderr).contains("re-keyed, function changed: MUT204 1\n"),
            "{version}:\n{stderr}"
        );
        let written = p.read("base.toml");
        let expected = format!(
            "version = 8\nwritten-by = \"{RUNNING}\"\nentries = [\n{}{}]\n",
            recorded_call("run", "save", 1, ""),
            recorded_call("walk", "load", 1, "")
        );
        assert!(written.ends_with(&expected), "{version}:\n{written}");
    }
}

#[test]
fn the_json_output_lists_each_change_by_its_schema() {
    let p = project("up_json", USE, "");
    p.write(
        "base.toml",
        &baseline(
            "version = 5",
            &[
                call("run_old", "save", 1, LEGACY),
                call("walk", "load_old", 1, LEGACY),
            ],
        ),
    );
    let (code, stdout, stderr) = upgrade(&p, &["--output-format", "json"]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    let upgrade: Value = serde_json::from_str(&stdout).unwrap();
    let (_, schema, _) = p.heki(&["check", "--output-format-json-schema", "baseline-upgrade-1"]);
    let schema: Value = serde_json::from_str(&schema).unwrap();
    assert_eq!(
        common::schema::errors(&schema, &upgrade),
        Vec::<String>::new()
    );
    assert!(upgrade.get("from").is_none(), "{upgrade}");
    assert_eq!(upgrade["to"], RUNNING);
    let causes: Vec<&str> = (upgrade["changes"].as_array().unwrap().iter())
        .map(|c| c["cause"].as_str().unwrap())
        .collect();
    assert_eq!(causes, ["rekeyed-function", "rekeyed-target"]);
    assert_eq!(upgrade["changes"][0]["entry"]["qualname"], "run_old");
    assert_eq!(upgrade["changes"][0]["key"]["qualname"], "run");
}

#[test]
fn an_upgrade_is_refused_where_it_cannot_tell() {
    let entries = [call("run", "save", 1, "")];
    let header = |head: &str| format!("{head}\nentries = [\n{}]\n", entries.concat());
    for (name, file, args, message) in [
        (
            "up_newer",
            Some(header("version = 6\nwritten-by = \"99.0.0\"")),
            &[][..],
            format!("baseline `base.toml` was written by heki 99.0.0, and this is heki {RUNNING}"),
        ),
        (
            "up_writer_v5",
            Some(header("version = 5\nwritten-by = \"0.0.1\"")),
            &[],
            "the baseline names the heki that wrote it, which version 5 does not".to_owned(),
        ),
        (
            "up_writer_text",
            Some(header("version = 6\nwritten-by = \"1.2\"")),
            &[],
            "the baseline has `written-by = \"1.2\"`, which is no heki release".to_owned(),
        ),
        ("up_missing", None, &[], "cannot read the baseline".to_owned()),
        (
            "up_part",
            Some(header("version = 5")),
            &["pkg/sub"],
            "baseline `base.toml` has 1 entry(ies) the paths of this run leave out: pkg/use.py::run MUT204 `pkg.store.Store.save`".to_owned(),
        ),
        (
            "up_file",
            Some(header("version = 5")),
            &["pkg/use.py"],
            "`heki baseline upgrade` records the reports of directories, and `pkg/use.py` is a file".to_owned(),
        ),
    ] {
        let p = project(name, USE, "");
        p.write("pkg/sub/__init__.py", "");
        if let Some(file) = &file {
            p.write("base.toml", file);
        }
        let (code, stdout, stderr) = upgrade(&p, args);
        assert_eq!(code, 2, "{name}: {stdout}{stderr}");
        assert!(stderr.contains(&message), "{name}: {message:?} in\n{stderr}");
    }
    let p = Project::new("up_unset");
    p.write("m.py", "");
    let (code, _, stderr) = upgrade(&p, &[]);
    assert_eq!(code, 2, "{stderr}");
    assert!(
        stderr.contains("`heki baseline upgrade` needs a baseline file"),
        "{stderr}"
    );
}

/// A project that checks part of its tree upgrades its baseline over that part: the paths cover
/// the file of every entry and every module of a group entry, and the reports of the files they
/// leave out are not recorded. Paths that leave out one module of a group entry are refused.
#[test]
fn an_upgrade_over_paths_that_cover_every_entry_runs() {
    let p = project("up_partial", USE, "");
    p.write(
        "tests/test_use.py",
        "import time\n\n\nasync def test_run():\n    time.sleep(1)\n",
    )
    .write("lib/__init__.py", "")
    .write("lib/b.py", "from pkg import a\n")
    .write("pkg/a.py", "from lib import b\n");
    let entries = [
        call("run", "save", 1, LEGACY),
        call("walk", "load", 1, LEGACY),
    ];
    p.write("base.toml", &baseline("version = 5", &entries));
    let (code, stdout, stderr) = upgrade(&p, &["pkg"]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    assert!(
        stderr.contains(&format!(
            "Upgraded Ratchet baseline base.toml to {RUNNING} (2 entries)."
        )),
        "{stderr}"
    );
    let written = p.read("base.toml");
    assert!(
        written.contains(&recorded_call("run", "save", 1, LEGACY))
            && !written.contains("EFF101")
            && !written.contains("IMP101"),
        "{written}"
    );

    let group = "  { rule_code = \"IMP101\", target = \"lib.b, pkg.a\", heuristic = 1 },\n";
    p.write(
        "base.toml",
        &baseline("version = 5", &[entries.concat(), group.to_owned()]),
    );
    let (code, stdout, stderr) = upgrade(&p, &["pkg", "--heuristic"]);
    assert_eq!(code, 2, "{stdout}{stderr}");
    assert!(
        stderr.contains(
            "baseline `base.toml` has 1 entry(ies) the paths of this run leave out: IMP101 `lib.b, pkg.a`"
        ),
        "{stderr}"
    );
    let (code, stdout, stderr) = upgrade(&p, &["pkg", "lib", "--heuristic"]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    assert!(!p.read("base.toml").contains("EFF101"));

    // The message names the first three entries left out.
    let tests: Vec<String> = (0..4)
        .map(|i| {
            format!(
                "  {{ rule_code = \"EFF101\", path = \"tests/test_use.py\", qualname = \"f{i}\", target = \"time.sleep\" }},\n"
            )
        })
        .collect();
    p.write("base.toml", &baseline("version = 5", &tests));
    let (code, stdout, stderr) = upgrade(&p, &["pkg"]);
    assert_eq!(code, 2, "{stdout}{stderr}");
    assert!(
        stderr.contains(
            "has 4 entry(ies) the paths of this run leave out: tests/test_use.py::f0 EFF101 \
             `time.sleep`; tests/test_use.py::f1 EFF101 `time.sleep`; tests/test_use.py::f2 \
             EFF101 `time.sleep`; ...\n"
        ),
        "{stderr}"
    );
}

/// A project whose baseline `base.toml` (written before version 6) holds `entries`, with `lint`
/// under `[tool.heki.lint]`. `a.py` has an `EFF101` report in `handler`.
fn ruled(name: &str, lint: &str, entries: &[String]) -> Project {
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        &format!(
            "[project]\nname = \"t\"\n\n[tool.heki]\nbaseline = \"base.toml\"\n\n\
             [tool.heki.lint]\n{lint}\n"
        ),
    )
    .write(
        "a.py",
        "import time\n\n\nasync def handler() -> None:\n    time.sleep(1)\n",
    )
    .write("b.py", "")
    .write("base.toml", &baseline("version = 5", entries));
    p
}

/// The entry of `rule` for `time.sleep` in `qualname` of `file`.
fn sleeping(rule: &str, file: &str, qualname: &str) -> String {
    format!(
        "  {{ rule_code = \"{rule}\", path = \"{file}\", qualname = \"{qualname}\", \
         target = \"time.sleep\" }},\n"
    )
}

/// A `--select` or `--ignore` that leaves out a rule the configuration runs would remove the
/// entries of that rule as matching no report: the upgrade is refused, naming them. A selection
/// that leaves out nothing the configuration runs, or widens it, upgrades.
#[test]
fn an_upgrade_is_refused_where_the_selection_leaves_out_rules_the_configuration_runs() {
    let entries = [
        sleeping("EFF101", "a.py", "handler"),
        sleeping("EFF102", "a.py", "f"),
    ];
    let p = ruled("up_select", "select = [\"EFF101\", \"EFF102\"]", &entries);
    let file = p.read("base.toml");
    let refused = "baseline `base.toml` has 1 entry(ies) of rules this run leaves out: \
                   a.py::f EFF102 `time.sleep`\n";
    for args in [
        &["--select", "EFF101"][..],
        &["--ignore", "EFF102"],
        &["--select", "EFF101", "--ignore", "EFF102"],
    ] {
        let (code, stdout, stderr) = upgrade(&p, args);
        assert_eq!(code, 2, "{args:?}: {stdout}{stderr}");
        assert!(stderr.contains(refused), "{args:?}: {stderr}");
        assert!(
            stderr.contains("without a `--select`, `--ignore`"),
            "{stderr}"
        );
        assert_eq!(p.read("base.toml"), file, "{args:?}");
    }
    for args in [
        &[][..],
        &["--select", "EFF101,EFF102"],
        &["--select", "EFF101,EFF102,MUT204"],
        &["--extend-select", "MUT204"],
    ] {
        p.write("base.toml", &file);
        let (code, stdout, stderr) = upgrade(&p, args);
        assert_eq!(code, 0, "{args:?}: {stdout}{stderr}");
        assert!(
            flat(&stderr).contains("removed, matched no report: EFF102 1"),
            "{args:?}: {stderr}"
        );
    }

    // The message names the first three entries, over every file the run reads.
    let many: Vec<String> = (0..4)
        .map(|i| sleeping("EFF102", "a.py", &format!("f{i}")))
        .collect();
    p.write("base.toml", &baseline("version = 5", &many));
    let (code, stdout, stderr) = upgrade(&p, &["--select", "EFF101"]);
    assert_eq!(code, 2, "{stdout}{stderr}");
    assert!(
        stderr.contains(
            "has 4 entry(ies) of rules this run leaves out: a.py::f0 EFF102 `time.sleep`; \
             a.py::f1 EFF102 `time.sleep`; a.py::f2 EFF102 `time.sleep`; ...\n"
        ),
        "{stderr}"
    );
}

/// The configuration runs `MUT103` where the saved snapshot holds the effect summaries it compares
/// with, so its entries are refused there. Without them no run judges the rule.
#[test]
fn an_upgrade_reads_whether_the_saved_snapshot_holds_what_mut103_compares_with() {
    for (name, written_with, refused) in [
        ("up_snapshot_effects", "MUT103", true),
        ("up_snapshot_api_only", "EFF101", false),
    ] {
        let p = ruled(
            name,
            "select = [\"EFF101\", \"MUT103\"]",
            &[sleeping("MUT103", "a.py", "handler")],
        );
        let config = p.read("pyproject.toml");
        p.write(
            "pyproject.toml",
            &config.replace("\"MUT103\"", &format!("\"{written_with}\"")),
        );
        assert_eq!(p.heki(&["snapshot", "--write"]).0, 0);
        p.write("pyproject.toml", &config);
        let (code, stdout, stderr) = upgrade(&p, &["--select", "EFF101"]);
        assert_eq!(code, if refused { 2 } else { 0 }, "{stdout}{stderr}");
        let named = "of rules this run leaves out: a.py::handler MUT103 `time.sleep`\n";
        assert_eq!(stderr.contains(named), refused, "{stderr}");
    }
}

/// `--snapshot` names what this run compares with, not what the configuration alone does: a file
/// without effect summaries leaves the entries of `MUT103` unjudged, whatever else is selected.
#[test]
fn an_upgrade_with_a_snapshot_without_effects_is_refused_for_the_entries_of_mut103() {
    let p = ruled(
        "up_snapshot_named",
        "select = [\"MUT103\", \"IMP107\"]",
        &[sleeping("MUT103", "a.py", "handler")],
    );
    let saved = ".heki-summary-snapshot.json";
    assert_eq!(p.heki(&["snapshot", "--write"]).0, 0);
    let mut api: Value = serde_json::from_str(&p.read(saved)).unwrap();
    p.write("effects.json", &p.read(saved));
    api.as_object_mut().unwrap().remove("functions").unwrap();
    p.write("api.json", &api.to_string());
    let file = p.read("base.toml");
    for args in [
        &["--select", "IMP107"][..],
        &["--select", "IMP107", "--snapshot", "api.json"],
        &["--select", "IMP107", "--snapshot", "effects.json"],
        &["--snapshot", "api.json"],
    ] {
        let (code, stdout, stderr) = upgrade(&p, args);
        assert_eq!(code, 2, "{args:?}: {stdout}{stderr}");
        assert!(
            stderr.contains("of rules this run leaves out: a.py::handler MUT103 `time.sleep`\n")
                && stderr.contains("or a `--snapshot` without what the rule compares with"),
            "{args:?}: {stderr}"
        );
        assert_eq!(p.read("base.toml"), file, "{args:?}");
    }
    // The saved snapshot is not read when the named one judges every entry.
    let own = p.read(saved);
    p.write(saved, "{\"version\": 999}");
    let (code, stdout, stderr) = upgrade(&p, &["--snapshot", "effects.json"]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    p.write(saved, &own);
    // A run that compares the effects judges the entry, with either file of them. So does none
    // where the project has saved no snapshot: the configuration alone does not judge it.
    for (args, gone) in [
        (&["--snapshot", "effects.json"][..], false),
        (&[], false),
        (&["--snapshot", "api.json"], true),
    ] {
        if gone {
            std::fs::remove_file(p.dir.join(saved)).unwrap();
        }
        p.write("base.toml", &file);
        let (code, stdout, stderr) = upgrade(&p, args);
        assert_eq!(code, 0, "{args:?}: {stdout}{stderr}");
    }
}

/// A group entry is refused where `--select` leaves its rule out. A rule the configuration turns
/// off for one module of the group never judged the entry as a whole, and it goes as before.
#[test]
fn an_import_cycle_group_entry_is_refused_where_the_selection_leaves_out_its_rule() {
    let group = "  { rule_code = \"IMP101\", target = \"a, b\", heuristic = 1 },\n".to_owned();
    let entries = [sleeping("EFF101", "a.py", "handler"), group];
    let p = ruled(
        "up_select_group",
        "select = [\"EFF101\", \"IMP101\"]\nheuristic = true",
        &entries,
    );
    p.write(
        "a.py",
        "import time\nimport b\n\n\nasync def handler() -> None:\n    time.sleep(1)\n",
    )
    .write("b.py", "import a\n");
    let file = p.read("base.toml");
    let (code, stdout, stderr) = upgrade(&p, &["--select", "EFF101"]);
    assert_eq!(code, 2, "{stdout}{stderr}");
    assert!(
        stderr.contains("has 1 entry(ies) of rules this run leaves out: IMP101 `a, b`"),
        "{stderr}"
    );
    assert_eq!(p.read("base.toml"), file);
    let (code, stdout, stderr) = upgrade(&p, &["--select", "EFF101,IMP101"]);
    assert_eq!(code, 0, "{stdout}{stderr}");

    // The configuration turns the rule off in one module of the group: it never ran there as a
    // whole, and the entry goes as it does without the option.
    let p = ruled(
        "up_select_group_ignored",
        "select = [\"EFF101\", \"IMP101\"]\nheuristic = true\n\
         per-file-ignores = { \"b.py\" = [\"IMP101\"] }",
        &entries,
    );
    p.write("b.py", "import a\n");
    for args in [&[][..], &["--select", "EFF101"]] {
        p.write("base.toml", &file);
        let (code, stdout, stderr) = upgrade(&p, args);
        assert_eq!(code, 0, "{args:?}: {stdout}{stderr}");
        assert!(
            flat(&stderr).contains("removed, matched no report: IMP101 1"),
            "{stderr}"
        );
    }
}

/// What the configuration itself runs no rule for goes whatever the command line says: the rules
/// `select` leaves out, a file `per-file-ignores` turns a rule off in, and a rule heki does not
/// have.
#[test]
fn entries_the_configuration_turns_off_or_that_name_no_rule_go_as_before() {
    let entries = [
        sleeping("EFF101", "a.py", "handler"),
        sleeping("EFF102", "b.py", "f"),
        sleeping("EFF103", "a.py", "f"),
        sleeping("GONE101", "a.py", "f"),
    ];
    let p = ruled(
        "up_select_off",
        "select = [\"EFF101\", \"EFF102\"]\nper-file-ignores = { \"b.py\" = [\"EFF102\"] }",
        &entries,
    );
    let file = p.read("base.toml");
    for args in [&[][..], &["--select", "EFF101"], &["--ignore", "EFF102"]] {
        p.write("base.toml", &file);
        let (code, stdout, stderr) = upgrade(&p, args);
        assert_eq!(code, 0, "{args:?}: {stdout}{stderr}");
        assert!(
            flat(&stderr).contains("removed, matched no report: EFF102 1 EFF103 1 GONE101 1"),
            "{args:?}: {stderr}"
        );
    }
}

/// `--ignore` over a configuration that names a rule leaves the rule out as `--select` does: its
/// entry is refused. `--no-heuristic` leaves out no rule, since `lint.heuristic` runs none.
#[test]
fn an_upgrade_is_refused_where_ignore_leaves_out_a_rule_the_configuration_runs() {
    let entries = [
        sleeping("EFF101", "a.py", "handler"),
        sleeping("OPT112", "a.py", "f"),
    ];
    let p = ruled(
        "up_no_heuristic",
        "heuristic = true\nextend-select = [\"OPT112\"]",
        &entries,
    );
    let file = p.read("base.toml");
    let (code, stdout, stderr) = upgrade(&p, &["--ignore", "OPT112"]);
    assert_eq!(code, 2, "{stdout}{stderr}");
    assert!(
        stderr.contains(
            "has 1 entry(ies) of rules this run leaves out: a.py::f OPT112 `time.sleep`\n"
        ),
        "{stderr}"
    );
    assert!(
        stderr.contains("`--ignore` or `--no-heuristic` that leaves out"),
        "{stderr}"
    );
    assert_eq!(p.read("base.toml"), file);
    for args in [&[][..], &["--no-heuristic"]] {
        p.write("base.toml", &file);
        let (code, stdout, stderr) = upgrade(&p, args);
        assert_eq!(code, 0, "{args:?}: {stdout}{stderr}");
        assert!(
            flat(&stderr).contains("removed, matched no report: OPT112 1"),
            "{args:?}: {stderr}"
        );
    }

    // The configuration does not name the rule: nothing to leave out.
    let p = ruled("up_no_heuristic_off", "heuristic = true", &entries);
    let (code, stdout, stderr) = upgrade(&p, &["--no-heuristic"]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    assert!(
        flat(&stderr).contains("removed, matched no report: OPT112 1"),
        "{stderr}"
    );
}

#[test]
fn an_upgrade_is_refused_while_a_file_with_entries_does_not_parse() {
    let p = project("up_unparsed", "def f(:\n", "");
    let file = baseline(
        "version = 5",
        &[
            call("run", "save", 1, LEGACY),
            call("walk", "load", 1, LEGACY),
        ],
    );
    p.write("base.toml", &file);
    // Upgraded without a read of the file, its entries would carry this heki as their writer
    // and keep the keys of the heki that wrote them.
    let (code, stdout, stderr) = upgrade(&p, &[]);
    assert_eq!(code, 2, "{stdout}{stderr}");
    assert!(
        stderr.contains(
            "baseline `base.toml` has entries in 1 file(s) that do not parse or decode: `pkg/use.py`"
        ),
        "{stderr}"
    );
    assert_eq!(p.read("base.toml"), file);
    p.write("pkg/use.py", USE);
    let (code, stdout, stderr) = upgrade(&p, &[]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    let (code, stderr) = check(&p);
    assert_eq!(code, 0, "{stderr}");

    // A group entry holds the reports of each of its modules.
    let p = project("up_unparsed_group", "", "");
    p.write("pkg/a.py", "from pkg import b\n")
        .write("pkg/b.py", "def f(:\n");
    let file = "version = 5\nentries = [\n  { rule_code = \"IMP101\", target = \"pkg.a, pkg.b\", heuristic = 1 },\n  \
                { rule_code = \"invalid-syntax\", path = \"pkg/b.py\", target = \"\" },\n]\n";
    p.write("base.toml", file);
    let (code, stdout, stderr) = upgrade(&p, &["--heuristic"]);
    assert_eq!(code, 2, "{stdout}{stderr}");
    assert!(
        stderr.contains(
            "baseline `base.toml` has entries in 1 file(s) that do not parse or decode: `pkg/b.py`"
        ),
        "{stderr}"
    );
    assert_eq!(p.read("base.toml"), file);

    // A file kept broken on purpose has no entry but its own report: the upgrade runs.
    let p = project("up_broken_data", USE, "");
    p.write("pkg/data.py", "def f(:\n").write(
        "base.toml",
        &baseline(
            "version = 5",
            &[
                call("run", "save", 1, LEGACY),
                call("walk", "load", 1, LEGACY),
                "  { rule_code = \"invalid-syntax\", path = \"pkg/data.py\", target = \"\", group = \"legacy\" },\n".to_owned(),
            ],
        ),
    );
    let (code, stdout, stderr) = upgrade(&p, &[]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    assert!(!stderr.contains("removed"), "{stderr}");
    assert!(
        p.read("base.toml").contains(
            "  { rule_code = \"invalid-syntax\", path = \"pkg/data.py\", target = \"\", group = \"legacy\" },\n"
        ),
        "{}",
        p.read("base.toml")
    );
    let (code, stderr) = check(&p);
    assert_eq!(code, 0, "{stderr}");
}

#[test]
fn an_entry_of_a_report_withheld_by_the_heuristic_setting_stays() {
    // A heuristic `EFF101` report at the call in `handler`, which a run without
    // `lint.heuristic` withholds.
    let p = Project::new("up_withheld");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki]\nbaseline = \"base.toml\"\n",
    )
    .write(
        "a.py",
        "import subprocess\n\n\ndef run_tool(flag: bool) -> None:\n    if flag:\n        \
             subprocess.run([\"true\"])\n\n\nasync def handler() -> None:\n    run_tool(True)\n",
    );
    let entry = "  { rule_code = \"EFF101\", path = \"a.py\", qualname = \"handler\", \
                 target = \"subprocess.run\", heuristic = 1 },\n";
    p.write(
        "base.toml",
        &format!("version = 5\nentries = [\n{entry}]\n"),
    );
    let (code, stdout, stderr) = upgrade(&p, &[]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    assert!(!stderr.contains("removed"), "{stderr}");
    let written = p.read("base.toml");
    assert!(
        written.ends_with(&format!(
            "written-by = \"{RUNNING}\"\nentries = [\n{entry}]\n"
        )),
        "{written}"
    );
}

/// A project whose baseline is `base.toml`, with `boundaries` as its effect boundaries: `page`
/// in `pkg/render.py` calls `Store.save` and `Store.load`, and so does `keep` in `pkg/other.py`.
fn boundary_project(name: &str, boundaries: &str) -> Project {
    let p = Project::new(name);
    let calls = "from pkg.store import Store\n\n\ndef {f}(store: Store) -> None:\n    store.save()\n    store.load()\n";
    p.write(
        "pyproject.toml",
        &format!(
            "[project]\nname = \"t\"\n\n[tool.heki]\nbaseline = \"base.toml\"\n\n\
             [tool.heki.lint]\nselect = [\"EFF201\"]\n\n{boundaries}"
        ),
    )
    .write("pkg/__init__.py", "")
    .write("pkg/store.py", STORE)
    .write("pkg/render.py", &calls.replace("{f}", "page"))
    .write("pkg/other.py", &calls.replace("{f}", "keep"));
    p
}

/// The `EFF201` entry of `page` for the call of `Store.<method>`, with `rest` before its closing
/// brace: under the target `target` an older file keys it by (`:calls:Store.save`, as the
/// configuration spells the method), or with `target` empty, keyed by the method the call runs
/// as version 8 keys it.
fn page_entry(target: &str, method: &str, rest: &str) -> String {
    let called = match target {
        "" => format!("calls:pkg.store.Store.{method}"),
        _ => format!("{target}calls:Store.{method}"),
    };
    format!(
        "  {{ rule_code = \"EFF201\", path = \"pkg/render.py\", qualname = \"page\", \
         target = \"{called}\", heuristic = 1{rest} }},\n"
    )
}

const RENDER_BOUNDARY: &str = "\
[[tool.heki.effect-boundaries]]
scopes = [\"pkg.render\"]
forbid-calls = [\"Store.save\", \"Store.load\"]
";

#[test]
fn the_entries_of_an_effect_boundary_without_a_name_move_to_its_name() {
    // An older heki named the boundary by its position: its targets started with an empty name,
    // and its entries named it by position 2. Version 8 keys every entry by the method its call
    // runs.
    let named = "[[tool.heki.effect-boundaries]]\nname = \"other\"\nscopes = [\"pkg.other\"]\nforbid-calls = [\"Store.save\", \"Store.load\"]\n\n";
    let p = boundary_project("up_unnamed_boundary", &format!("{named}{RENDER_BOUNDARY}"));
    let other = |method: &str| {
        format!(
            "  {{ rule_code = \"EFF201\", path = \"pkg/other.py\", qualname = \"keep\", \
             target = \"other:calls:Store.{method}\", heuristic = 1, contracts = [\"other\"] }},\n"
        )
    };
    p.write(
        "base.toml",
        &baseline(
            "version = 7\nwritten-by = \"0.28.0\"",
            &[
                other("load"),
                other("save"),
                page_entry(":", "load", ", contracts = [2], group = \"legacy\""),
                page_entry(":", "save", ", contracts = [2], group = \"legacy\""),
            ],
        ),
    );
    let (code, _, stderr) = p.heki(&["check"]);
    assert_eq!(code, 1, "the new keys are new findings:\n{stderr}");
    let (code, stdout, stderr) = upgrade(&p, &[]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    assert!(
        flat(&stderr).contains("re-keyed, target changed: EFF201 4\n"),
        "{stderr}"
    );
    assert!(!stderr.contains("recorded"), "{stderr}");
    let written = p.read("base.toml");
    let expected = format!(
        "{}{}{}{}]\n",
        other("load").replace("other:calls:Store", "calls:pkg.store.Store"),
        other("save").replace("other:calls:Store", "calls:pkg.store.Store"),
        page_entry(
            "",
            "load",
            ", contracts = [\"pkg.render\"], group = \"legacy\""
        ),
        page_entry(
            "",
            "save",
            ", contracts = [\"pkg.render\"], group = \"legacy\""
        ),
    );
    assert!(written.ends_with(&expected), "{written}");
    let (code, stderr) = check(&p);
    assert_eq!(code, 0, "{stderr}");

    // A file before version 7 names no contract: the one boundary without a name takes them.
    p.write(
        "base.toml",
        &baseline(
            "version = 5",
            &[
                page_entry(":", "load", LEGACY),
                page_entry(":", "save", LEGACY),
                other("load").replace(", contracts = [\"other\"]", ""),
                other("save").replace(", contracts = [\"other\"]", ""),
            ],
        ),
    );
    let (code, stdout, stderr) = upgrade(&p, &[]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    assert!(
        flat(&stderr).contains("re-keyed, target changed: EFF201 4\n"),
        "{stderr}"
    );
    assert!(
        p.read("base.toml").ends_with(&expected),
        "{}",
        p.read("base.toml")
    );
}

#[test]
fn entries_of_one_of_two_boundaries_without_a_name_in_an_older_file_are_recorded_again() {
    // Without the contracts of the entries, two boundaries without a name leave the boundary of
    // an entry open, and two reports one target away leave its report open.
    let p = boundary_project(
        "up_two_unnamed",
        &format!(
            "{RENDER_BOUNDARY}\n[[tool.heki.effect-boundaries]]\nscopes = [\"pkg.other\"]\nforbid-calls = [\"Store.save\"]\n"
        ),
    );
    p.write(
        "base.toml",
        &baseline(
            "version = 5",
            &[
                page_entry(":", "load", LEGACY),
                page_entry(":", "save", LEGACY),
            ],
        ),
    );
    let (code, stdout, stderr) = upgrade(&p, &[]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    assert!(!stderr.contains("re-keyed"), "{stderr}");
    assert!(
        flat(&stderr).contains("recorded, new report: EFF201 3\n"),
        "{stderr}"
    );
    assert!(
        flat(&stderr).contains("removed, matched no report: EFF201 2\n"),
        "{stderr}"
    );
}

#[test]
fn an_entry_of_two_boundaries_without_a_name_forbidding_one_call_moves_to_both() {
    // Two boundaries without a name both forbid `Store.save` in `page`: an older heki gave the
    // two reports one key, its entry naming both positions. Each boundary has a name now, and
    // the entry passes to the one report that stands for both, keyed by the call, with its
    // group. The second boundary is named by its scope, or by the `name` it needs when its
    // scope would give it the first one's name. The entry of a named boundary that is gone
    // moves nowhere.
    let forbid = "forbid-calls = [\"Store.save\"]\n";
    for (case, inner, second) in [
        (
            "derived",
            format!("[[tool.heki.effect-boundaries]]\nscopes = [\"pkg.render.page\"]\n{forbid}"),
            "pkg.render.page",
        ),
        (
            "named",
            format!(
                "[[tool.heki.effect-boundaries]]\nname = \"views\"\nscopes = [\"pkg.render\"]\n{forbid}"
            ),
            "views",
        ),
    ] {
        let p = boundary_project(
            &format!("up_two_boundaries_one_call_{case}"),
            &format!("{RENDER_BOUNDARY}\n{inner}"),
        );
        p.write(
            "base.toml",
            &baseline(
                "version = 7\nwritten-by = \"0.28.0\"",
                &[
                    page_entry(":", "load", ", contracts = [1], group = \"legacy\""),
                    page_entry(":", "save", ", contracts = [1, 2], group = \"legacy\""),
                    page_entry(
                        "old:",
                        "save",
                        ", contracts = [\"old\"], group = \"legacy\"",
                    ),
                ],
            ),
        );
        let (code, stdout, stderr) = upgrade(&p, &[]);
        assert_eq!(code, 0, "{case}: {stdout}{stderr}");
        assert!(
            flat(&stderr).contains("re-keyed, target changed: EFF201 2\n"),
            "{case}: {stderr}"
        );
        assert!(
            flat(&stderr).contains("removed, matched no report: EFF201 1\n"),
            "{case}: {stderr}"
        );
        assert!(!stderr.contains("recorded"), "{case}: {stderr}");
        let written = p.read("base.toml");
        for (contracts, method) in [
            ("\"pkg.render\"".to_owned(), "load"),
            (format!("\"pkg.render\", \"{second}\""), "save"),
        ] {
            let rest = format!(", contracts = [{contracts}], group = \"legacy\"");
            let entry = page_entry("", method, &rest);
            assert!(written.contains(&entry), "{case}: {entry}\n{written}");
        }
        let (code, stderr) = check(&p);
        assert_eq!(code, 0, "{case}: {stderr}");
    }
}

#[test]
fn entries_of_targets_written_with_a_colon_move_to_their_tables() {
    // An older heki read `pkg.*:LIMIT` and keyed its reports by that text. The table that writes
    // it now is the target of the reports, and both entries of `gate`, a target apart from both
    // new keys, pass to the table that writes their own name, and from it to the name the code
    // reads, which version 8 keys by. The entry of a name the code no longer reads moves
    // nowhere.
    let p = Project::new("up_names_tables");
    let table = |name: &str| format!("{{ modules = [\"pkg.*\"], names = [\"{name}\"] }}");
    p.write(
        "pyproject.toml",
        &format!(
            "[project]\nname = \"t\"\n\n[tool.heki]\nbaseline = \"base.toml\"\n\n\
             [tool.heki.lint]\nselect = [\"MUT203\"]\n\n[[tool.heki.read-owners]]\n\
             name = \"policy\"\ntargets = [{}, {}]\n",
            table("LIMIT"),
            table("REGISTRY")
        ),
    )
    .write("pkg/__init__.py", "")
    .write("pkg/api.py", "LIMIT = 3\nREGISTRY = {}\n")
    .write(
        "pkg/run.py",
        "from pkg import api\n\n\ndef gate():\n    return api.LIMIT, api.REGISTRY\n",
    );
    let entry = |target: &str| {
        format!(
            "  {{ rule_code = \"MUT203\", path = \"pkg/run.py\", qualname = \"gate\", \
             target = {target}, heuristic = 1, contracts = [\"policy\"], group = \"legacy\" }},\n"
        )
    };
    p.write(
        "base.toml",
        &baseline(
            "version = 7\nwritten-by = \"0.28.0\"",
            &[
                entry("\"pkg.*:GONE\""),
                entry("\"pkg.*:LIMIT\""),
                entry("\"pkg.*:REGISTRY\""),
            ],
        ),
    );
    let (code, stdout, stderr) = upgrade(&p, &[]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    assert!(
        flat(&stderr).contains("re-keyed, target changed: MUT203 2\n"),
        "{stderr}"
    );
    assert!(
        flat(&stderr).contains("removed, matched no report: MUT203 1\n"),
        "{stderr}"
    );
    assert!(!stderr.contains("recorded"), "{stderr}");
    let written = p.read("base.toml");
    let expected = format!(
        "{}{}]\n",
        entry("\"pkg.api.LIMIT\""),
        entry("\"pkg.api.REGISTRY\"")
    );
    assert!(written.ends_with(&expected), "{written}");
    let (code, stderr) = check(&p);
    assert_eq!(code, 0, "{stderr}");
}

/// A project whose baseline is `base.toml`, with the `write-owners` contracts `contracts` over
/// `pkg/store.py`, which holds `Local`, `Remote` and `Other` with `_items` and `Store` with `_a`
/// and `_b`, and `pkg/api.py` holding `api`.
fn members_project(name: &str, contracts: &str, api: &str) -> Project {
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        &format!(
            "[project]\nname = \"t\"\n\n[tool.heki]\nbaseline = \"base.toml\"\n\n\
             [tool.heki.lint]\nselect = [\"MUT201\"]\n\n{contracts}"
        ),
    )
    .write("pkg/__init__.py", "")
    .write(
        "pkg/store.py",
        "class Local:\n    _items: list[str]\n\n\nclass Remote:\n    _items: list[str]\n\n\n\
         class Other:\n    _items: list[str]\n\n\nclass Store:\n    _a: list[str]\n    _b: list[str]\n",
    )
    .write("pkg/api.py", api);
    p
}

/// A `write-owners` contract named `name` over `targets` that only `pkg.store` may write.
fn owners(name: &str, targets: &str) -> String {
    format!(
        "[[tool.heki.write-owners]]\nname = \"{name}\"\ntargets = [{targets}]\n\
         allowed-writers = [\"pkg.store.*\"]\n\n"
    )
}

/// The `MUT201` entry of `qualname` in `pkg/api.py` for `target`, with `rest` (its counts,
/// contracts, and group) before its closing brace.
fn write_entry(qualname: &str, target: &str, rest: &str) -> String {
    format!(
        "  {{ rule_code = \"MUT201\", path = \"pkg/api.py\", qualname = \"{qualname}\", \
         target = \"{target}\"{rest} }},\n"
    )
}

/// The rows of the changes in `stderr` of `heki baseline upgrade`, spaces collapsed.
fn change_rows(stderr: &str) -> Vec<String> {
    (flat(stderr).lines())
        .filter(|line| line.contains(": MUT"))
        .map(str::to_owned)
        .collect()
}

/// A version 8 baseline keys the site that may reach either of several members once, naming
/// them joined by `|`, and a release can join the members of a site another way: an entry of
/// joined members moves to the key of each member the reports of its function name, and the
/// entries of the members one report key joins all move to it, each with its group and its
/// reason. What an entry allows beyond what it still matches moves too, and an entry one part
/// apart from one report takes its key as before. A member whose new reports have more sites
/// than its entries allow, also where another of its reports names a member no entry names,
/// and a report of another function stay recorded in the group of the release.
#[test]
fn entries_of_joined_members_move_to_the_keys_naming_them() {
    let update = "from pkg.store import Store\n\n\n\
                  def run(s: Store) -> None:\n    vars(s).update(_a=[], _b=[])\n";
    let fresh = format!("{update}\n\ndef fresh(s: Store) -> None:\n    vars(s).update(_a=[])\n");
    let header = "from pkg.store import Local, Other, Remote\n\n\n";
    let writes = |params: &str, body: &str| format!("{header}def clear({params}) -> None:\n{body}");
    let union = writes("s: Local | Remote", "    s._items = []\n");
    let twice = writes(
        "s: Local | Remote, t: Local | Remote",
        "    s._items = []\n    t._items = []\n",
    );
    let beside = writes(
        "s: Local | Remote, l: Local",
        "    s._items = []\n    l._items = []\n",
    );
    let other = writes(
        "s: Local | Remote, t: Local | Other",
        "    s._items = []\n    t._items = []\n",
    );
    let helper = format!(
        "{header}def _touch(s: Local | Remote, l: Local) -> None:\n    s._items = []\n    \
         l._items.append(\"x\")\n\n\ndef clear(s: Local | Remote, l: Local) -> None:\n    _touch(s, l)\n"
    );
    let (a, b) = ("pkg.store.Store._a", "pkg.store.Store._b");
    let (local, remote) = ("pkg.store.Local._items", "pkg.store.Remote._items");
    let local_remote = format!("{local}|{remote}");
    let both = owners("private", &format!("\"{a}\", \"{b}\""));
    let pair = owners("private", &format!("\"{local}\", \"{remote}\""));
    let split = owners("local", &format!("\"{local}\""))
        + &owners("remote", &format!("\"{remote}\""))
        + &owners("other", "\"pkg.store.Other._items\"");
    let (h1, h2) = (", heuristic = 1", ", count = 2, heuristic = 2");
    let recorded = format!(", group = \"heki-{RUNNING}\"");
    let private = |tally: &str, group: &str| format!("{tally}, contracts = [\"private\"]{group}");
    let local_c = |tally: &str| format!("{tally}, contracts = [\"local\"]{LEGACY}");
    let remote_c = format!("{h1}, contracts = [\"remote\"]{LEGACY}");
    let of_two = |names: &str, tally: &str, group: &str| {
        format!("{tally}, contracts = [\"{names}\"]{group}")
    };
    let joined = write_entry("run", &format!("{a}|{b}"), &private(h1, LEGACY));
    let split_entries = format!(
        "{}{}",
        write_entry("run", a, &private(h1, LEGACY)),
        write_entry("run", b, &private(h1, LEGACY))
    );
    let apart = vec![
        write_entry("clear", local, &local_c(h1)),
        write_entry("clear", remote, &remote_c),
    ];
    let rekeyed = |n: u32| format!("re-keyed, target changed: MUT201 {n}");
    let recounted = || "count changed: MUT201 1".to_owned();
    let new_reports = |n: u32| format!("recorded, new report: MUT201 {n}");
    let removed = || "removed, matched no report: MUT201 2".to_owned();
    for (name, contracts, api, entries, rows, expected) in [
        // One entry of two members, now a key for each.
        (
            "up_members_split",
            &both,
            update,
            vec![joined.clone()],
            vec![rekeyed(2)],
            split_entries.clone(),
        ),
        // Two entries of one member each, now one key joining both.
        (
            "up_members_joined",
            &split,
            union.as_str(),
            apart.clone(),
            vec![rekeyed(2)],
            write_entry(
                "clear",
                &local_remote,
                &of_two("local\", \"remote", h1, LEGACY),
            ),
        ),
        // Of the two sites of an entry, one now has a key of one member.
        (
            "up_members_beyond",
            &pair,
            beside.as_str(),
            vec![write_entry("clear", &local_remote, &private(h2, LEGACY))],
            vec![rekeyed(1), recounted()],
            format!(
                "{}{}",
                write_entry("clear", local, &private(h1, LEGACY)),
                write_entry("clear", &local_remote, &private(h1, LEGACY))
            ),
        ),
        // The entry one part apart from the one report left takes its key.
        (
            "up_members_one_part",
            &split,
            helper.as_str(),
            vec![
                write_entry("clear", local, &local_c(h2)),
                write_entry("clear", remote, &remote_c),
            ],
            vec![rekeyed(1), recounted()],
            format!(
                "{}{}",
                write_entry("clear", local, &local_c(h1)),
                write_entry(
                    "clear",
                    &local_remote,
                    &of_two("local\", \"remote", h1, LEGACY)
                )
            ),
        ),
        // The same in another function is new.
        (
            "up_members_fresh",
            &both,
            fresh.as_str(),
            vec![joined.clone()],
            vec![rekeyed(2), new_reports(1)],
            format!(
                "{}{split_entries}",
                write_entry("fresh", a, &private(h1, &recorded))
            ),
        ),
        // Two sites where the entries allow one.
        (
            "up_members_more_sites",
            &split,
            twice.as_str(),
            apart.clone(),
            vec![new_reports(1), removed()],
            write_entry(
                "clear",
                &local_remote,
                &of_two("local\", \"remote", h2, &recorded),
            ),
        ),
        // Two sites of `Local` where the entries allow one, the second beside `Other`.
        (
            "up_members_unnamed",
            &split,
            other.as_str(),
            apart.clone(),
            vec![new_reports(2), removed()],
            format!(
                "{}{}",
                write_entry(
                    "clear",
                    &format!("{local}|pkg.store.Other._items"),
                    &of_two("local\", \"other", h1, &recorded)
                ),
                write_entry(
                    "clear",
                    &local_remote,
                    &of_two("local\", \"remote", h1, &recorded)
                )
            ),
        ),
    ] {
        let p = members_project(name, contracts, api);
        p.write(
            "base.toml",
            &baseline("version = 8\nwritten-by = \"0.31.0\"", &entries),
        );
        let (code, stdout, stderr) = upgrade(&p, &[]);
        assert_eq!(code, 0, "{name}: {stdout}{stderr}");
        assert_eq!(change_rows(&stderr), rows, "{name}:\n{stderr}");
        let written = p.read("base.toml");
        assert!(
            written.ends_with(&format!("{expected}]\n")),
            "{name}:\n{written}"
        );
        let reason = "{ name = \"legacy\", reason = \"known calls\" }";
        assert_eq!(
            written.contains(reason),
            expected.contains(LEGACY),
            "{name}:\n{written}"
        );
        let (code, _, stderr) = p.heki(&["check"]);
        assert_eq!(code, 0, "{name}: {stderr}");
    }
}
