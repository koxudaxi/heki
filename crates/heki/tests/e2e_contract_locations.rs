//! Where a contract report points in the configuration (`contract_locations`): the contract
//! table and the entry the report names, written in the main file, in an included file, or in a
//! group. SARIF gives the same places as related locations, and the places leave a baseline as
//! it was (end to end, through the real binary).

mod common;

use common::Project;
use serde_json::{Value, json};
use std::time::Duration;

const MODEL: &str = "\
class Model:
    def __init__(self) -> None:
        self.fields: list[int] = []


def outside(m: Model) -> None:
    m.fields = [1]
";

/// A project of `pkg/m.py` with `config` after the `[project]` table of its `pyproject.toml`
/// (3 lines).
fn project(name: &str, config: &str) -> Project {
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        &format!("[project]\nname = \"t\"\n\n{config}"),
    )
    .write("pkg/__init__.py", "")
    .write("pkg/m.py", MODEL);
    p
}

/// `contract_locations` of the one `MUT201` report, as `(path, line, column, message)`.
fn locations(p: &Project) -> Vec<(String, u64, u64, String)> {
    let (code, stdout, stderr) = p.check(&["--select", "MUT201", "--output-format", "json"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let [d] = diags.as_slice() else {
        panic!("{stdout}")
    };
    (d["contract_locations"].as_array().unwrap().iter())
        .map(|c| {
            (
                c["path"].as_str().unwrap().to_owned(),
                c["line"].as_u64().unwrap(),
                c["column"].as_u64().unwrap(),
                c["message"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

fn at(path: &str, line: u64, column: u64, message: &str) -> (String, u64, u64, String) {
    (path.to_owned(), line, column, message.to_owned())
}

const OWNER: &str = "\
[[tool.heki.write-owners]]
name = \"fields\"
targets = [\"pkg.m.Model.fields\"]
allowed-writers = [\"pkg.store.*\"]
";

#[test]
fn a_report_points_at_its_contract_and_the_entry_it_names() {
    let p = project("locations_main", OWNER);
    assert_eq!(
        locations(&p),
        [
            at("pyproject.toml", 4, 1, "write-owners contract `fields`"),
            at(
                "pyproject.toml",
                6,
                12,
                "`targets` entry `pkg.m.Model.fields`"
            ),
        ]
    );
    // A contract without a name is named by its first target.
    let p = project(
        "locations_unnamed",
        &OWNER.replace("name = \"fields\"\n", ""),
    );
    assert_eq!(
        locations(&p)[0],
        at(
            "pyproject.toml",
            4,
            1,
            "write-owners contract `pkg.m.Model.fields`"
        )
    );
}

#[test]
fn a_report_points_into_the_included_file_and_the_group() {
    let main = "[tool.heki]\ninclude = [\"contracts/fields.toml\"]\n";
    let p = project("locations_included", main);
    p.write(
        "contracts/fields.toml",
        "[groups]\nfields = [\"pkg.m.Model.fields\"]\n\n[[write-owners]]\nname = \"fields\"\ntargets = [\"@fields\"]\nallowed-writers = [\"pkg.store.*\"]\n",
    );
    assert_eq!(
        locations(&p),
        [
            at(
                "contracts/fields.toml",
                4,
                1,
                "write-owners contract `fields`"
            ),
            at(
                "contracts/fields.toml",
                2,
                11,
                "`targets` entry `pkg.m.Model.fields` from group `fields`"
            ),
        ]
    );
}

#[test]
fn a_report_names_the_reason_of_the_group_its_entry_comes_from() {
    let groups = "[tool.heki.groups]\nfields = { reason = \"The store owns them.\", entries = [\"pkg.m.Model.fields\"] }\n\n[[tool.heki.write-owners]]\nname = \"fields\"\ntargets = [\"@fields\"]\nallowed-writers = [\"pkg.store.*\"]\n";
    assert_eq!(
        locations(&project("locations_reason", groups))[1],
        at(
            "pyproject.toml",
            5,
            56,
            "`targets` entry `pkg.m.Model.fields` from group `fields`, reason \"The store owns them.\""
        )
    );
}

#[test]
fn sarif_gives_the_places_as_related_locations() {
    let p = project("locations_sarif", OWNER);
    let (code, stdout, stderr) = p.check(&["--select", "MUT201", "--output-format", "sarif"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    let sarif: Value = serde_json::from_str(&stdout).unwrap();
    let related = &sarif["runs"][0]["results"][0]["relatedLocations"];
    let place = |id: u64, line: u64, column: u64, text: &str| {
        json!({
            "id": id,
            "physicalLocation": {
                "artifactLocation": { "uri": "pyproject.toml", "uriBaseId": "%SRCROOT%" },
                "region": { "startLine": line, "startColumn": column }
            },
            "message": { "text": text }
        })
    };
    assert_eq!(
        related,
        &json!([
            place(0, 4, 1, "write-owners contract `fields`"),
            place(1, 6, 12, "`targets` entry `pkg.m.Model.fields`"),
        ])
    );
}

#[test]
fn the_places_leave_the_baseline_as_it_was() {
    let update = ["--baseline", "heki-baseline.toml", "--update-baseline"];
    let plain = project("locations_baseline_plain", OWNER);
    plain.check(&update);
    let reasoned = OWNER.replace(
        "targets = [\"pkg.m.Model.fields\"]",
        "targets = [\"@fields\"]",
    );
    let reasoned = format!(
        "[tool.heki.groups]\nfields = {{ reason = \"The store owns them.\", entries = [\"pkg.m.Model.fields\"] }}\n\n{reasoned}"
    );
    let with_reason = project("locations_baseline_reasoned", &reasoned);
    with_reason.check(&update);
    assert_eq!(
        with_reason.read("heki-baseline.toml"),
        plain.read("heki-baseline.toml")
    );
    let (code, stdout, stderr) = with_reason.check(&["--baseline", "heki-baseline.toml"]);
    assert_eq!(code, 0, "{stdout}{stderr}");
}

/// An entry that matches nothing is reported once, with each place it is written and the place
/// of its contract, also when the contract holds it twice.
#[test]
fn a_report_names_every_place_of_the_entry() {
    let config = "\
[tool.heki.groups]
more = [\"pkg.m.Model.gone\"]

[[tool.heki.write-owners]]
name = \"fields\"
targets = [\"pkg.m.Model.gone\", \"@more\"]
allowed-writers = [\"pkg.m.outside\"]
";
    let (_, stdout, stderr) = project("locations_unmatched", config).check(&[]);
    let warned: Vec<&str> = (stderr.lines())
        .filter_map(|l| l.strip_prefix("error: "))
        .collect();
    let [only] = warned.as_slice() else {
        panic!("{stdout}{stderr}")
    };
    assert!(
        only.starts_with("`targets` entry `pkg.m.Model.gone` of write-owners `fields` (from pyproject.toml:9, group `more` at pyproject.toml:5; contract at pyproject.toml:7) names no "),
        "{stdout}{stderr}"
    );
}

/// A write-owners contract of `entries` targets, one per line, in the main file (`included`
/// false) or in an included file.
fn many_entries(name: &str, entries: usize, included: bool) -> Project {
    let list: String = (0..entries)
        .map(|k| format!("    \"pkg.m.Model.field_{k:06}\",\n"))
        .collect();
    let table = if included {
        "write-owners"
    } else {
        "tool.heki.write-owners"
    };
    let owner = format!(
        "[[{table}]]\nname = \"fields\"\ntargets = [\n{list}]\nallowed-writers = [\"pkg.m.outside\"]\n"
    );
    let p = Project::new(name);
    p.write("pkg/__init__.py", "").write("pkg/m.py", MODEL);
    if included {
        p.write("heki-owners.toml", &owner).write(
            "pyproject.toml",
            "[project]\nname = \"t\"\n\n[tool.heki]\ninclude = [\"heki-owners.toml\"]\n",
        );
    } else {
        p.write(
            "pyproject.toml",
            &format!("[project]\nname = \"t\"\n\n{owner}"),
        );
    }
    p
}

fn check_time(p: &Project) -> ((), Duration) {
    // The entries name nothing, which fails the run, but the configuration reads.
    let ((code, stdout, stderr), took) = common::timed(|| p.check(&["--select", "MUT201"]));
    assert_eq!(code, 1, "{stdout}{stderr}");
    ((), took)
}

/// No walk counts the places loaded: each size is the least time of three runs.
#[test]
fn loading_the_places_of_many_entries_takes_linear_time() {
    for included in [false, true] {
        let small = many_entries("locations_scale_small", 5_000, included);
        let large = many_entries("locations_scale_large", 40_000, included);
        let ((), small) = common::least_time(|| check_time(&small));
        // Eight times the entries: linear growth is about 8, quadratic about 64. The floor keeps
        // a fast small run from making the ratio noisy.
        let limit = small.max(Duration::from_millis(250)) * 24;
        let ((), large) = common::least_time_below(limit, || check_time(&large));
        assert!(
            large < limit,
            "included {included}: {small:?} for 5000 entries, {large:?} for 40000"
        );
    }
}

#[test]
fn contracts_of_one_name_each_get_their_place_in_the_warning() {
    let config = "\
[[tool.heki.write-owners]]
name = \"fields\"
targets = [\"pkg.m.Model.gone\"]
allowed-writers = [\"pkg.m.outside\"]

[[tool.heki.write-owners]]
name = \"fields\"
targets = [\"pkg.m.Model.gone\"]
allowed-writers = [\"pkg.m.outside\"]
";
    let (_, stdout, stderr) = project("locations_same_name", config).check(&[]);
    assert!(
        stderr.contains("contracts at pyproject.toml:4, pyproject.toml:9)"),
        "{stdout}{stderr}"
    );
}

/// `contract_locations` of each `code` report of `p`, in report order, after the first (the
/// contract table, asserted to be at `table`), as `(path, line, column, message)`.
fn entry_locations(
    p: &Project,
    code: &str,
    table: (&str, u64),
) -> Vec<Vec<(String, u64, u64, String)>> {
    let (status, stdout, stderr) = p.check(&["--select", code, "--output-format", "json"]);
    assert_eq!(status, 1, "{stdout}{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    assert!(!diags.is_empty(), "{stdout}{stderr}");
    (diags.iter())
        .map(|d| {
            let places: Vec<(String, u64, u64, String)> = (d["contract_locations"].as_array())
                .unwrap_or_else(|| panic!("{stdout}"))
                .iter()
                .map(|c| {
                    (
                        c["path"].as_str().unwrap().to_owned(),
                        c["line"].as_u64().unwrap(),
                        c["column"].as_u64().unwrap(),
                        c["message"].as_str().unwrap().to_owned(),
                    )
                })
                .collect();
            let (path, line, _, _) = &places[0];
            assert_eq!((path.as_str(), *line), table, "{stdout}");
            places[1..].to_vec()
        })
        .collect()
}

/// A project of `files`, with `config` after the `[project]` table of its `pyproject.toml` (3
/// lines).
fn project_of(name: &str, config: &str, files: &[(&str, &str)]) -> Project {
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        &format!("[project]\nname = \"t\"\n\n{config}"),
    )
    .write("pkg/__init__.py", "");
    for (path, text) in files {
        p.write(path, text);
    }
    p
}

/// `pyproject.toml` including `contracts/rules.toml`, which holds `table`.
fn including(name: &str, table: &str, files: &[(&str, &str)]) -> Project {
    let p = project_of(
        name,
        "[tool.heki]\ninclude = [\"contracts/rules.toml\"]\n",
        files,
    );
    p.write("contracts/rules.toml", table);
    p
}

const SCOPED: &str = "\
import time


def other() -> None:
    pass


def helper() -> None:
    pass


def scope() -> None:
    helper()
    other()
    time.sleep(1)
";

/// An effect boundary report points at the call target the call matched, by its glob or its
/// name (a call matching two targets is one report, at the first), and at the `forbid` token
/// forbidding the effect it reaches.
#[test]
fn an_effect_boundary_report_points_at_the_entry_it_matched() {
    let boundary = "\
name = \"pure\"
scopes = [\"pkg.m.scope\"]
forbid = [\"blocking\"]
forbid-calls = [\"pkg.m.other\", \"pkg.m.help*\", \"pkg.m.helper\"]
";
    let files = [("pkg/m.py", SCOPED)];
    let config = format!("[[tool.heki.effect-boundaries]]\n{boundary}");
    let p = project_of("locations_eff201_main", &config, &files);
    assert_eq!(
        entry_locations(&p, "EFF201", ("pyproject.toml", 4)),
        [
            vec![at(
                "pyproject.toml",
                8,
                32,
                "`forbid-calls` entry `pkg.m.help*`"
            )],
            vec![at(
                "pyproject.toml",
                8,
                17,
                "`forbid-calls` entry `pkg.m.other`"
            )],
            vec![at("pyproject.toml", 7, 11, "`forbid` entry `blocking`")],
        ]
    );
    let table = format!(
        "[groups]\nhelpers = [\"pkg.m.help*\"]\n\n[[effect-boundaries]]\n{}",
        boundary.replace("\"pkg.m.help*\", ", "\"@helpers\", ")
    );
    let p = including("locations_eff201_included", &table, &files);
    assert_eq!(
        entry_locations(&p, "EFF201", ("contracts/rules.toml", 4)),
        [
            vec![at(
                "contracts/rules.toml",
                2,
                12,
                "`forbid-calls` entry `pkg.m.help*` from group `helpers`"
            )],
            vec![at(
                "contracts/rules.toml",
                8,
                17,
                "`forbid-calls` entry `pkg.m.other`"
            )],
            vec![at(
                "contracts/rules.toml",
                7,
                11,
                "`forbid` entry `blocking`"
            )],
        ]
    );
}

const INVALIDATED: &str = "\
class Model:
    def __init__(self) -> None:
        self.items: list[int] = []
        self.fields: list[int] = []

    def refresh(self) -> None:
        pass


def outside(m: Model) -> None:
    m.fields = [1]
";

/// An invalidation report points at the target the write matched by its glob.
#[test]
fn an_invalidation_report_points_at_the_entry_it_matched() {
    let contract = "\
name = \"cache\"
targets = [\"pkg.m.Model.items\", \"pkg.m.Model.f*\", \"pkg.m.Model.fields\"]
invalidators = [\"pkg.m.Model.refresh\"]
";
    let files = [("pkg/m.py", INVALIDATED)];
    let config = format!("[[tool.heki.invalidation]]\n{contract}");
    let p = project_of("locations_mut208_main", &config, &files);
    assert_eq!(
        entry_locations(&p, "MUT208", ("pyproject.toml", 4)),
        [vec![at(
            "pyproject.toml",
            6,
            33,
            "`targets` entry `pkg.m.Model.f*`"
        )]]
    );
    let table = format!("[[invalidation]]\n{contract}");
    let p = including("locations_mut208_included", &table, &files);
    assert_eq!(
        entry_locations(&p, "MUT208", ("contracts/rules.toml", 1)),
        [vec![at(
            "contracts/rules.toml",
            3,
            33,
            "`targets` entry `pkg.m.Model.f*`"
        )]]
    );
}

/// An import boundary report points at the forbidden pattern the import matched, and at the
/// `relative-imports` entry of a module imported by its full name.
#[test]
fn an_import_boundary_report_points_at_the_entry_it_matched() {
    let contract = "\
name = \"layers\"
importers = [\"pkg.m\"]
forbidden-imports = [\"pkg.db\", \"pkg.st*\", \"pkg.store\"]
relative-imports = [\"pkg.near\"]
";
    let files = [
        ("pkg/m.py", "import pkg.store\nimport pkg.near\n"),
        ("pkg/db.py", ""),
        ("pkg/store.py", ""),
        ("pkg/near.py", ""),
    ];
    let config = format!("[[tool.heki.import-boundaries]]\n{contract}");
    let p = project_of("locations_imp201_main", &config, &files);
    assert_eq!(
        entry_locations(&p, "IMP201", ("pyproject.toml", 4)),
        [
            vec![at(
                "pyproject.toml",
                7,
                32,
                "`forbidden-imports` entry `pkg.st*`"
            )],
            vec![at(
                "pyproject.toml",
                8,
                21,
                "`relative-imports` entry `pkg.near`"
            )],
        ]
    );
    let table = format!("[[import-boundaries]]\n{contract}");
    let p = including("locations_imp201_included", &table, &files);
    assert_eq!(
        entry_locations(&p, "IMP201", ("contracts/rules.toml", 1)),
        [
            vec![at(
                "contracts/rules.toml",
                4,
                32,
                "`forbidden-imports` entry `pkg.st*`"
            )],
            vec![at(
                "contracts/rules.toml",
                5,
                21,
                "`relative-imports` entry `pkg.near`"
            )],
        ]
    );
}

const SCOPED_WRITES: &str = "\
import os


class Model:
    def __init__(self) -> None:
        self.items: list[int] = []
        self.fields: list[int] = []


def scope(m: Model) -> None:
    m.fields = [1]
    os.getenv(\"HOME\")
";

/// The other entries an effect boundary report matches: the `forbid-writes` glob of a write
/// it forbids, and the `forbid` tokens of changed parameters and environment reads.
#[test]
fn an_effect_boundary_report_points_at_each_kind_of_entry() {
    let config = "\
[[tool.heki.effect-boundaries]]
name = \"pure\"
scopes = [\"pkg.m.scope\"]
forbid = [\"mutates-params\", \"reads-environment\"]
forbid-writes = [\"pkg.m.Model.items\", \"pkg.m.Model.f*\"]
";
    let p = project_of(
        "locations_eff201_kinds",
        config,
        &[("pkg/m.py", SCOPED_WRITES)],
    );
    assert_eq!(
        entry_locations(&p, "EFF201", ("pyproject.toml", 4)),
        [
            vec![at(
                "pyproject.toml",
                7,
                11,
                "`forbid` entry `mutates-params`"
            )],
            vec![at(
                "pyproject.toml",
                8,
                39,
                "`forbid-writes` entry `pkg.m.Model.f*`"
            )],
            vec![at(
                "pyproject.toml",
                7,
                29,
                "`forbid` entry `reads-environment`"
            )],
        ]
    );
}

/// A project of a `heki.toml` of `main` and the files `files`, with a module `pkg.A`.
fn toml_project(name: &str, main: &str, files: &[(&str, &str)]) -> Project {
    let p = Project::new(name);
    p.write("heki.toml", main).write(
        "pkg/__init__.py",
        "class A:\n    def _m(self):\n        return 1\n",
    );
    for (path, text) in files {
        p.write(path, text);
    }
    p
}

/// The error line of a `check` that fails to read its configuration: its first line and the
/// line the source snippet quotes.
fn configuration_error(p: &Project) -> (String, String) {
    let (code, stdout, stderr) = p.check(&["--no-cache"]);
    assert_eq!(code, 2, "{stdout}{stderr}");
    // Without the keys the table takes, which the message lists after a semicolon.
    let first = stderr
        .lines()
        .next()
        .unwrap()
        .split("; it takes")
        .next()
        .unwrap()
        .to_owned();
    let quoted = (stderr.lines())
        .find_map(|l| l.split_once("| ").map(|(_, text)| text.to_owned()))
        .unwrap_or_default();
    (first, quoted)
}

const PRIVATE_GROUP: &str =
    "[groups]\nprivate = [{ classes = { modules = [\"pkg\"] }, attributes = \"_[!_]*\" }]\n";

const PRIVATE_TARGETS: &str = "[[call-owners]]\nname = \"second\"\ntargets = [\"pkg.A._m\"]\nallowed-callers = [\"@private\"]\n";

const TARGETS_ERROR: &str = "invalid `allowed-callers` in [[call-owners]]: a function table does not take `attributes`, a key of attribute tables";

#[test]
fn an_error_of_a_group_entry_names_the_file_and_line_of_the_entry() {
    let main = "include = [\"contracts/a.toml\", \"contracts/b.toml\"]\n";
    let a = "[[call-owners]]\nname = \"first\"\ntargets = [\"pkg.A._m\"]\nallowed-callers = [\"pkg.A\"]\n";
    // The group is defined in one included file and used in the other, below a comment that
    // the folded text does not have.
    let b = format!("# one\n# two\n\n{PRIVATE_GROUP}\n{PRIVATE_TARGETS}");
    let p = toml_project(
        "locations_group_error_included",
        main,
        &[("contracts/a.toml", a), ("contracts/b.toml", &b)],
    );
    let (first, quoted) = configuration_error(&p);
    assert_eq!(
        first,
        format!("error: contracts/b.toml:5:12: {TARGETS_ERROR}")
    );
    assert!(quoted.starts_with("private = "), "{quoted}");
    // The group in the main file, used in an included one: the main file's line.
    let p = toml_project(
        "locations_group_error_main",
        &format!("include = [\"contracts/a.toml\"]\n\n\n{PRIVATE_GROUP}"),
        &[("contracts/a.toml", PRIVATE_TARGETS)],
    );
    let (first, _) = configuration_error(&p);
    assert_eq!(first, format!("error: heki.toml:5:12: {TARGETS_ERROR}"));
    // The group of an included file, used in the defaults table of the main file.
    let p = toml_project(
        "locations_group_error_defaults",
        "include = [\"contracts/a.toml\"]\n\n[call-owners-defaults]\nallowed-callers = [\"@private\"]\n",
        &[("contracts/a.toml", &format!("\n{PRIVATE_GROUP}"))],
    );
    let (first, _) = configuration_error(&p);
    assert_eq!(
        first,
        "error: contracts/a.toml:3:12: invalid `allowed-callers` in [call-owners-defaults]: a function table does not take `attributes`, a key of attribute tables"
    );
    // The arrow shorthand in a group of an included file, used in an import boundary's
    // `exclude`, which takes module patterns and import pair tables.
    let p = toml_project(
        "locations_group_error_arrow",
        "include = [\"contracts/a.toml\"]\n",
        &[(
            "contracts/a.toml",
            "# one\n\n[groups]\npairs = [\"pkg.cli -> pkg.db\"]\n\n[[import-boundaries]]\nname = \"i\"\nimporters = [\"pkg.*\"]\nexclude = [\"@pairs\"]\n",
        )],
    );
    let (first, quoted) = configuration_error(&p);
    assert_eq!(
        first,
        "error: contracts/a.toml:4:10: invalid `exclude` in [[import-boundaries]]: the arrow shorthand `pkg.cli -> pkg.db` is removed: write the pair as a table, `{ importer = \"pkg.cli\", imported = \"pkg.db\" }`"
    );
    assert!(quoted.starts_with("pairs = "), "{quoted}");
    // A table of module names in a group of an included file: `targets` takes it, and a table
    // the list does not read is said at the group's entry, also in the read and write lists of
    // an effect boundary and their defaults table.
    let names = |name: &str, contracts: &str| {
        toml_project(
            name,
            "include = [\"contracts/a.toml\"]\n",
            &[(
                "contracts/a.toml",
                &format!(
                    "# one\n\n[groups]\nstate = [{{ modules = [\"pkg\"], names = [\"A\"] }}]\nwrong = [{{ modules = [\"pkg\"], names = [\"A.x\"] }}]\nmember = [{{ classes = \"pkg.A\", attributes = \"x\" }}]\n\n{contracts}"
                ),
            )],
        )
    };
    let p = names(
        "locations_group_names_taken",
        "[[write-owners]]\nname = \"w\"\ntargets = [\"@state\"]\nallowed-writers = [\"pkg.run\"]\n",
    );
    let (code, stdout, stderr) = p.check(&["--no-cache"]);
    assert_ne!(code, 2, "{stdout}{stderr}");
    let p = names(
        "locations_group_names_error",
        "[[write-owners]]\nname = \"w\"\ntargets = [\"@wrong\"]\nallowed-writers = [\"pkg.run\"]\n",
    );
    let (first, _) = configuration_error(&p);
    assert_eq!(
        first,
        "error: contracts/a.toml:5:10: invalid `targets` in [[write-owners]]: `names` of a table of module names holds a name in the namespace of the modules, without a dot, as `A.x` is no such name"
    );
    // A write list of a boundary takes a group of attribute tables as `targets` does, and says
    // a bad table of a group at its entry.
    let p = names(
        "locations_group_names_boundary",
        "[effect-boundaries-defaults]\nforbid-writes = [\"@member\"]\n\n[[effect-boundaries]]\nscopes = [\"pkg.run\"]\n",
    );
    let (code, stdout, stderr) = p.check(&["--no-cache"]);
    assert_ne!(code, 2, "{stdout}{stderr}");
    let p = names(
        "locations_group_names_boundary_error",
        "[effect-boundaries-defaults]\nforbid-writes = [\"@wrong\"]\n\n[[effect-boundaries]]\nscopes = [\"pkg.run\"]\n",
    );
    let (first, _) = configuration_error(&p);
    assert_eq!(
        first,
        "error: contracts/a.toml:5:10: invalid `forbid-writes` in [effect-boundaries-defaults]: `names` of a table of module names holds a name in the namespace of the modules, without a dot, as `A.x` is no such name"
    );
}

#[test]
fn an_error_in_an_included_file_names_that_file_and_line() {
    let cases = [
        (
            "bogus = 1\ntargets = [\"pkg.A._m\"]",
            "contracts/b.toml:5:1: unknown key `bogus` in [[call-owners]]",
        ),
        (
            "targets = [\"@nogroup\"]",
            "contracts/b.toml:5:12: `@nogroup` names no group",
        ),
        (
            "targets = [\"pkg.A:_m\"]",
            "contracts/b.toml:5:1: 1 configuration entry is written in a form heki no longer reads",
        ),
        (
            "targets = 5",
            "contracts/b.toml:5:11: invalid `targets` in [[call-owners]]",
        ),
    ];
    for (i, (line, said)) in cases.iter().enumerate() {
        let b = format!(
            "# one\n\n[[call-owners]]\nname = \"second\"\n{line}\nallowed-callers = [\"pkg.A\"]\n"
        );
        let p = toml_project(
            &format!("locations_included_error_{i}"),
            "include = [\"contracts/b.toml\"]\n",
            &[("contracts/b.toml", &b)],
        );
        let (first, _) = configuration_error(&p);
        assert!(first.contains(said), "{first}");
    }
}

/// A boundary report that `per-file-ignores` turns off in its file is no report, and points at
/// no entry: the `EFF101` report of the same call shows, as where the boundary's rule does not
/// run.
#[test]
fn a_boundary_report_a_file_ignores_leaves_the_blocking_call_report() {
    let p = project_of(
        "locations_eff201_file_ignored",
        "[tool.heki.lint]\nper-file-ignores = { \"pkg/handlers.py\" = [\"EFF201\"] }\n\n[[tool.heki.effect-boundaries]]\nname = \"no-sleep\"\nscopes = [\"pkg.handlers.*\"]\nforbid = [\"blocking\"]\n",
        &[(
            "pkg/handlers.py",
            "import time\n\n\nasync def handler() -> None:\n    time.sleep(1)\n",
        )],
    );
    let (code, out, err) = p.check(&["--no-cache", "--output-format", "concise"]);
    assert_eq!(code, 1, "{out}{err}");
    let reports: Vec<&str> = out.lines().filter(|l| l.starts_with("pkg/")).collect();
    assert_eq!(
        reports,
        [
            "pkg/handlers.py:5:5: EFF101 [error] `handler` runs the waiting call `time.sleep` on the event loop"
        ]
    );
}
