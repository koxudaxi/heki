//! Code families in a Ratchet baseline end to end through the real binary: a report heki could
//! not resolve and the report it becomes once resolved (`MUT207` and `MUT204`, `MUT206` and
//! `MUT203`) match each other's entries at one site, in both directions, and the entries of a
//! family at one site share their allowance. A report at another site, of another target, or of
//! another family is still a regression.

mod common;

use common::Project;
use serde_json::Value;

const STORE: &str = "\
class Store:
    def __init__(self) -> None:
        self.data = {}

    def save(self) -> None:
        pass

    def load(self, force: bool = False) -> None:
        pass


class Cache:
    def save(self) -> None:
        pass
";

/// `run` calls `save` and reads `data` on an object of unknown class (`MUT207`, `MUT206`).
const UNRESOLVED: &str = "def run(x):\n    x.save()\n    return x.data\n";

/// The same call and read on a `Store`, which heki resolves (`MUT204`, `MUT203`).
const RESOLVED: &str =
    "from pkg.store import Store\n\n\ndef run(x: Store):\n    x.save()\n    return x.data\n";

/// `run` calls `load(force=True)`, which a target requires, on an object of unknown class.
const FORCED: &str = "def run(x):\n    x.load(force=True)\n";

/// The same call on a `Store`.
const FORCED_RESOLVED: &str =
    "from pkg.store import Store\n\n\ndef run(x: Store):\n    x.load(force=True)\n";

/// A project with strict `call-owners` and `read-owners` contracts on the methods and the data of
/// `pkg/store.py`, and `pkg/use.py` holding `use_py`.
fn project(name: &str, use_py: &str) -> Project {
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki]\nbaseline = \"base.toml\"\n\n\
         [tool.heki.lint]\nselect = [\"MUT203\", \"MUT204\", \"MUT206\", \"MUT207\"]\n\n\
         [[tool.heki.call-owners]]\nname = \"saves\"\n\
         targets = [\"pkg.store.Store.save\", \"pkg.store.Store.load(force=True)\", \"pkg.store.Cache.save\"]\n\
         allowed-callers = [\"pkg.store.*\"]\nunresolved = \"report\"\n\n\
         [[tool.heki.read-owners]]\nname = \"reads\"\ntargets = [\"Store.data\"]\n\
         allowed-readers = [\"pkg.store.*\"]\nunresolved = \"report\"\n",
    )
    .write("pkg/__init__.py", "")
    .write("pkg/store.py", STORE)
    .write("pkg/use.py", use_py);
    p
}

/// Record the reports of the project in its baseline.
fn record(p: &Project) {
    let (code, stdout, stderr) = p.check(&["--update-baseline"]);
    assert_eq!(code, 0, "{stdout}{stderr}");
}

/// The reports `heki check` keeps against the baseline (`path::function CODE target`), sorted,
/// and what it says besides them.
fn kept(p: &Project) -> (Vec<String>, String) {
    let (code, stdout, stderr) = p.check(&["--output-format", "json"]);
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    assert_eq!(code, i32::from(!diags.is_empty()), "{stdout}{stderr}");
    let field = |d: &Value, name: &str| d[name].as_str().unwrap().to_owned();
    let mut out: Vec<String> = (diags.iter())
        .map(|d| {
            format!(
                "{}::{} {} {}",
                field(d, "path"),
                field(d, "qualname"),
                field(d, "rule_code"),
                field(d, "target")
            )
        })
        .collect();
    out.sort();
    (out, stderr)
}

#[test]
fn a_site_heki_resolves_or_no_longer_resolves_matches_its_entry() {
    for (name, before, after, written, gone) in [
        (
            "cf_resolves",
            UNRESOLVED,
            RESOLVED,
            &["MUT204", "MUT203"][..],
            &["MUT207", "MUT206"][..],
        ),
        (
            "cf_unresolves",
            RESOLVED,
            UNRESOLVED,
            &["MUT207", "MUT206"],
            &["MUT204", "MUT203"],
        ),
        // A target that requires an argument: the member is the name before the arguments.
        (
            "cf_arguments",
            FORCED,
            FORCED_RESOLVED,
            &["MUT204"],
            &["MUT207"],
        ),
    ] {
        let p = project(name, before);
        record(&p);
        p.write("pkg/use.py", after);
        let (reports, said) = kept(&p);
        assert!(reports.is_empty(), "{name}: {reports:?}");
        assert!(!said.contains("baseline entry"), "{name}: {said}");
        // `--update-baseline` writes the codes of the reports.
        record(&p);
        let file = p.read("base.toml");
        for code in written {
            assert!(file.contains(&format!("\"{code}\"")), "{name}: {file}");
        }
        for code in gone {
            assert!(!file.contains(&format!("\"{code}\"")), "{name}: {file}");
        }
    }
}

#[test]
fn the_entries_of_a_family_at_one_site_share_their_allowance() {
    let both =
        "from pkg.store import Store\n\n\ndef run(x, s: Store):\n    x.save()\n    s.save()\n";
    let p = project("cf_shared", both);
    record(&p);
    let file = p.read("base.toml");
    assert!(
        file.contains("\"MUT207\"") && file.contains("\"MUT204\""),
        "{file}"
    );
    // The second call is resolved too: two `MUT204` reports, one entry of each code.
    p.write(
        "pkg/use.py",
        &both.replace("def run(x, s", "def run(x: Store, s"),
    );
    let (reports, said) = kept(&p);
    assert!(reports.is_empty(), "{reports:?}");
    assert!(!said.contains("baseline entry"), "{said}");
    // Two resolved targets with one member: the call that heki no longer resolves takes the
    // entry its own reports leave room in.
    let two = "from pkg.store import Cache, Store\n\n\ndef run(a: Store, b: Cache):\n    a.save()\n    b.save()\n";
    let p = project("cf_shared_targets", two);
    record(&p);
    p.write("pkg/use.py", &two.replace("run(a: Store", "run(a"));
    let (reports, said) = kept(&p);
    assert!(reports.is_empty(), "{reports:?}");
    assert!(!said.contains("baseline entry"), "{said}");
}

#[test]
fn update_baseline_keeps_the_group_of_the_entry_that_supplied_the_allowance() {
    let two = "from pkg.store import Cache, Store\n\n\ndef run(a: Store, b: Cache):\n    a.save()\n    b.save()\n";
    let p = project("cf_groups", two);
    record(&p);
    // Each resolved target is in a group of its own.
    let entry = |target: &str, group: &str| {
        format!(
            "  {{ rule_code = \"MUT204\", path = \"pkg/use.py\", qualname = \"run\", target = \"{target}\", heuristic = 1, group = \"{group}\" }},\n"
        )
    };
    let grouped = format!(
        "version = 5\nentries = [\n{}{}]\n\n[[groups]]\nname = \"ga\"\nreason = \"A.\"\n\n[[groups]]\nname = \"gb\"\nreason = \"B.\"\n",
        entry("pkg.store.Cache.save", "ga"),
        entry("pkg.store.Store.save", "gb"),
    );
    p.write("base.toml", &grouped);
    // The `Store` call is no longer resolved: its report takes the room `Store.save` leaves.
    p.write("pkg/use.py", &two.replace("run(a: Store", "run(a"));
    let (code, stdout, stderr) = p.check(&["--update-baseline"]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    let written = p.read("base.toml");
    let unresolved = written
        .lines()
        .find(|entry| entry.contains("MUT207"))
        .unwrap();
    assert!(unresolved.contains("group = \"gb\""), "{written}");
}

#[test]
fn a_report_the_family_does_not_hold_is_a_regression() {
    let header = "from pkg.store import Cache, Store\n\n\n";
    for (name, before, after, expected) in [
        (
            "cf_on_top",
            UNRESOLVED.to_owned(),
            format!(
                "{header}def run(x, s: Store):\n    x.save()\n    s.save()\n    return x.data\n"
            ),
            &["pkg/use.py::run MUT204 pkg.store.Store.save"][..],
        ),
        (
            "cf_member",
            UNRESOLVED.to_owned(),
            format!("{header}def run(x: Store):\n    x.load(force=True)\n    return x.data\n"),
            &["pkg/use.py::run MUT204 pkg.store.Store.load(force=True)"][..],
        ),
        (
            "cf_function",
            UNRESOLVED.to_owned(),
            format!("{header}{UNRESOLVED}\n\ndef other(s: Store):\n    s.save()\n"),
            &["pkg/use.py::other MUT204 pkg.store.Store.save"][..],
        ),
        (
            "cf_function_unresolved",
            RESOLVED.to_owned(),
            format!("{RESOLVED}\n\ndef other(y):\n    y.save()\n"),
            &["pkg/use.py::other MUT207 save"][..],
        ),
        (
            "cf_targets",
            format!("{header}def run(a: Store, b: Cache):\n    a.save()\n    b.save()\n"),
            format!("{header}def run(a: Store, b: Store):\n    a.save()\n    b.save()\n"),
            &[
                "pkg/use.py::run MUT204 pkg.store.Store.save",
                "pkg/use.py::run MUT204 pkg.store.Store.save",
            ][..],
        ),
        (
            // The unresolved entry holds one call resolved to another class, not a second one.
            "cf_other_class",
            format!("{header}def run(x, b: Cache):\n    x.save()\n    b.save()\n"),
            format!("{header}def run(x: Store, b: Store):\n    x.save()\n    b.save()\n"),
            &[
                "pkg/use.py::run MUT204 pkg.store.Store.save",
                "pkg/use.py::run MUT204 pkg.store.Store.save",
            ][..],
        ),
    ] {
        let p = project(name, &before);
        record(&p);
        p.write("pkg/use.py", &after);
        assert_eq!(kept(&p).0, expected, "{name}");
    }
}

#[test]
fn an_entry_holds_no_report_of_another_file_or_another_family() {
    // The same function in another file.
    let p = project("cf_file", UNRESOLVED);
    record(&p);
    p.write("pkg/more.py", RESOLVED);
    assert_eq!(
        kept(&p).0,
        [
            "pkg/more.py::run MUT203 Store.data",
            "pkg/more.py::run MUT204 pkg.store.Store.save"
        ]
    );
    // An entry of the read family whose target is the called method's name.
    let p = project("cf_family", RESOLVED);
    p.write(
        "base.toml",
        "version = 5\nentries = [\n  { rule_code = \"MUT203\", path = \"pkg/use.py\", qualname = \"run\", target = \"Store.data\", heuristic = 1 },\n  { rule_code = \"MUT206\", path = \"pkg/use.py\", qualname = \"run\", target = \"save\", heuristic = 1 },\n]\n",
    );
    assert_eq!(kept(&p).0, ["pkg/use.py::run MUT204 pkg.store.Store.save"]);
}

/// `--update-baseline` with `--select` of the resolved codes writes what an update of every
/// code writes: the entry of the unresolved code whose allowance the resolved report took goes,
/// and the entry of a call heki still cannot resolve, a code the run left out, stays.
#[test]
fn an_update_selecting_the_resolved_codes_keeps_only_what_they_left() {
    let other = "\n\ndef other(y):\n    y.save()\n";
    let p = project("families_select_update", &format!("{UNRESOLVED}{other}"));
    record(&p);
    p.write("pkg/use.py", &format!("{RESOLVED}{other}"));
    let (code, stdout, stderr) = p.check(&["--select", "MUT203,MUT204", "--update-baseline"]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    let selected = p.read("base.toml");
    assert!(selected.contains("MUT207"), "{selected}");
    record(&p);
    assert_eq!(selected, p.read("base.toml"));
    assert_eq!(kept(&p), (Vec::new(), String::new()));
}
