//! `heki snapshot --write` and `MUT103` on modules with stubs and on projects that do not fully
//! parse (end to end, through the real binary).

mod common;

use common::Project;
use serde_json::Value;

fn mut103(p: &Project) -> Vec<(String, String)> {
    let (code, stdout, stderr) = p.check(&["--select", "MUT103", "--output-format", "json"]);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    diags
        .iter()
        .map(|d| {
            (
                d["path"].as_str().unwrap().to_owned(),
                d["target"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

/// A project whose configuration enables `MUT103`: `heki snapshot` writes the effect summaries
/// for it.
fn project(name: &str) -> Project {
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nextend-select = [\"MUT103\"]\n",
    );
    p
}

fn snapshot(p: &Project) -> Value {
    serde_json::from_str(&p.read(".heki-summary-snapshot.json")).unwrap()
}

#[test]
fn a_stub_naming_positional_only_parameters_differently_keeps_the_snapshot_valid() {
    let p = project("snapshot_stub_names");
    p.write("mod.py", "def fill(items, /):\n    items.append(1)\n")
        .write("mod.pyi", "def fill(buffer: list[int], /) -> None: ...\n");
    assert_eq!(p.heki(&["snapshot", "--write"]).0, 0);
    // The implementation names the parameter.
    assert_eq!(
        snapshot(&p)["functions"]["mod:fill"],
        serde_json::json!({"mutates_params": ["items"]})
    );
    assert_eq!(mut103(&p), vec![]);
    // A new effect is still a regression, reported once, in the implementation.
    p.write(
        "mod.py",
        "import time\n\n\ndef fill(items, /):\n    items.append(1)\n    time.sleep(1)\n",
    );
    assert_eq!(
        mut103(&p),
        vec![(
            "mod.py".to_owned(),
            "transitive_exec_effects:sleep".to_owned()
        )]
    );
}

#[test]
fn a_snapshot_is_not_rewritten_while_a_module_cannot_be_analyzed() {
    let p = project("snapshot_partial");
    p.write("a.py", "def fa(xs):\n    xs.append(1)\n")
        .write("b.py", "def fb(xs):\n    xs.append(1)\n");
    let (code, _, stderr) = p.heki(&["snapshot", "--write", "--color", "always"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(
        stderr.starts_with("\x1b[1mWrote summary snapshot ")
            && stderr.ends_with(" (0 public module(s), 2 function(s)).\x1b[0m\n"),
        "{stderr}"
    );
    let before = p.read(".heki-summary-snapshot.json");

    p.write("b.py", "def fb(xs:\n");
    let (code, _, stderr) = p.heki(&["snapshot", "--write"]);
    assert_eq!(code, 2);
    assert!(
        stderr.contains("summary snapshot")
            && stderr.contains("not written")
            && stderr.contains("syntax error"),
        "{stderr}"
    );
    assert_eq!(p.read(".heki-summary-snapshot.json"), before);
    let left: Vec<_> = (std::fs::read_dir(&p.dir).unwrap())
        .map(|entry| entry.unwrap().file_name())
        .filter(|name| name.to_string_lossy().ends_with(".tmp"))
        .collect();
    assert!(left.is_empty(), "{left:?}");

    // Once the module parses again, its functions are still checked against their entries.
    p.write(
        "b.py",
        "import time\n\n\ndef fb(xs):\n    xs.append(1)\n    time.sleep(1)\n",
    );
    assert_eq!(
        mut103(&p),
        vec![(
            "b.py".to_owned(),
            "transitive_exec_effects:sleep".to_owned()
        )]
    );
}

#[test]
fn printing_a_snapshot_names_a_file_that_does_not_parse_by_its_report_and_exits_with_0() {
    let p = project("snapshot_print_invalid_syntax");
    p.write("a.py", "def fa(xs):\n    xs.append(1)\n")
        .write("b.py", "def fb(xs:\n");
    let (code, stdout, stderr) = p.heki(&["snapshot"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(
        stdout.contains("\"a:fa\"") && !stdout.contains("fb"),
        "{stdout}"
    );
    assert!(
        stderr.starts_with("b.py:2:1: invalid-syntax [error] syntax error: "),
        "{stderr}"
    );
    assert!(!stderr.contains("error: b.py"), "{stderr}");
}

#[test]
fn a_refused_write_names_a_file_that_does_not_parse_by_its_report() {
    let p = project("snapshot_write_invalid_syntax");
    p.write("a.py", "def fa(xs):\n    xs.append(1)\n")
        .write("b.py", "def fb(xs:\n");
    let (code, stdout, stderr) = p.heki(&["snapshot", "--write"]);
    assert_eq!(code, 2, "{stderr}");
    assert_eq!(stdout, "");
    assert!(
        stderr.contains("not written: 1 file(s) could not be analyzed")
            && stderr.contains("b.py:2:1: invalid-syntax [error] syntax error: "),
        "{stderr}"
    );
    assert!(!p.dir.join(".heki-summary-snapshot.json").exists());
}

#[cfg(unix)]
#[test]
fn a_file_that_cannot_be_read_still_fails_a_snapshot() {
    use std::os::unix::fs::PermissionsExt as _;
    let p = project("snapshot_unreadable");
    p.write("a.py", "def fa(xs):\n    xs.append(1)\n")
        .write("locked.py", "x = 1\n");
    let locked = p.dir.join("locked.py");
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
    let (code, stdout, stderr) = p.heki(&["snapshot"]);
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(code, 2, "{stderr}");
    assert!(stdout.contains("\"a:fa\""), "{stdout}");
    assert!(stderr.starts_with("error: locked.py"), "{stderr}");
}

fn recorded(p: &Project) -> Vec<String> {
    let snapshot = snapshot(p);
    snapshot["functions"]
        .as_object()
        .unwrap()
        .keys()
        .cloned()
        .collect()
}

/// Two packages, `orders` and `billing`, each with one public function.
fn two_packages(name: &str) -> Project {
    let p = project(name);
    p.write("orders/__init__.py", "")
        .write(
            "orders/api.py",
            "def place(items):\n    items.append(1)\n\n\ndef cancel(items):\n    return len(items)\n",
        )
        .write("billing/__init__.py", "")
        .write("billing/charge.py", "def charge(amounts):\n    return sum(amounts)\n");
    p
}

#[test]
fn a_write_over_one_package_keeps_the_records_of_the_others() {
    let p = two_packages("snapshot_one_package");
    assert_eq!(p.heki(&["snapshot", "--write"]).0, 0);

    // `billing` gains an effect; `orders` gains one on purpose and loses `cancel`.
    p.write(
        "billing/charge.py",
        "def charge(amounts):\n    amounts.append(0)\n    return sum(amounts)\n",
    )
    .write(
        "orders/api.py",
        "import time\n\n\ndef place(items):\n    items.append(1)\n    time.sleep(1)\n",
    );
    let (code, _, stderr) = p.heki(&["snapshot", "./orders/", "--write"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(
        stderr.contains(
            "(0 public module(s), 2 function(s), 1 kept from modules the run did not analyze)"
        ),
        "{stderr}"
    );
    assert_eq!(recorded(&p), ["billing.charge:charge", "orders.api:place"]);
    assert_eq!(
        snapshot(&p)["functions"]["billing.charge:charge"],
        serde_json::json!({})
    );

    // The regression in `billing` still fails the check.
    let (code, stdout, _) = p.check(&["--select", "MUT103"]);
    assert_eq!(code, 1, "{stdout}");
    assert_eq!(
        mut103(&p),
        vec![(
            "billing/charge.py".to_owned(),
            "mutates_params:amounts".to_owned()
        )]
    );
}

#[test]
fn a_write_over_the_whole_project_drops_the_records_of_deleted_code() {
    let p = two_packages("snapshot_deleted_code");
    p.write("orders/old.py", "def legacy(items):\n    items.clear()\n");
    assert_eq!(p.heki(&["snapshot", "--write"]).0, 0);
    std::fs::remove_file(p.dir.join("orders/old.py")).unwrap();

    // A run over part of the project cannot tell a deleted module from one it left out.
    assert_eq!(p.heki(&["snapshot", "orders", "--write"]).0, 0);
    assert_eq!(
        recorded(&p),
        [
            "billing.charge:charge",
            "orders.api:cancel",
            "orders.api:place",
            "orders.old:legacy"
        ]
    );
    // A file names what is shown: the run still analyzes the whole project.
    let (code, _, stderr) = p.heki(&["snapshot", "orders/api.py", "--write"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(
        stderr.contains("(0 public module(s), 3 function(s))."),
        "{stderr}"
    );
    assert_eq!(
        recorded(&p),
        [
            "billing.charge:charge",
            "orders.api:cancel",
            "orders.api:place"
        ]
    );
}

#[test]
fn a_write_over_one_package_starts_the_snapshot_or_refuses_one_it_cannot_read() {
    let p = two_packages("snapshot_package_first");
    let (code, _, stderr) = p.heki(&["snapshot", "orders", "--write"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(
        stderr.contains("(0 public module(s), 2 function(s))."),
        "{stderr}"
    );
    assert_eq!(recorded(&p), ["orders.api:cancel", "orders.api:place"]);

    let unreadable = "{\"version\": 0, \"functions\": {}}\n";
    p.write(".heki-summary-snapshot.json", unreadable);
    let (code, _, stderr) = p.heki(&["snapshot", "orders", "--write"]);
    assert_eq!(code, 2, "{stderr}");
    assert!(stderr.contains("version 0"), "{stderr}");
    assert_eq!(p.read(".heki-summary-snapshot.json"), unreadable);
}

#[test]
fn a_write_over_one_package_is_refused_while_it_imports_another_left_out() {
    let p = project("snapshot_across_packages");
    p.write("billing/__init__.py", "")
        .write(
            "billing/charge.py",
            "def charge(amounts):\n    amounts.append(0)\n",
        )
        .write("orders/__init__.py", "")
        .write(
            "orders/api.py",
            "from billing.charge import charge\n\n\ndef place(items):\n    charge(items)\n",
        );
    assert_eq!(p.heki(&["snapshot", "--write"]).0, 0);
    let before = p.read(".heki-summary-snapshot.json");

    // Without `billing`, the record of `place` would lose the change of `items`.
    let (code, _, stderr) = p.heki(&["snapshot", "orders", "--write"]);
    assert_eq!(code, 2, "{stderr}");
    assert!(
        stderr.contains("not written")
            && stderr.contains("`billing.charge` (billing/charge.py)")
            && stderr.contains("name their directories too"),
        "{stderr}"
    );
    assert_eq!(p.read(".heki-summary-snapshot.json"), before);

    let (code, _, stderr) = p.heki(&["snapshot", "orders", "billing", "--write"]);
    assert_eq!(code, 0, "{stderr}");
    assert_eq!(
        snapshot(&p)["functions"]["orders.api:place"],
        serde_json::json!({"mutates_params": ["items"]})
    );
    assert_eq!(mut103(&p), vec![]);
}

#[test]
fn a_write_over_one_package_is_refused_while_it_imports_another_by_name() {
    let p = project("snapshot_across_packages_by_name");
    p.write("billing/__init__.py", "")
        .write(
            "billing/charge.py",
            "def charge(amounts):\n    amounts.append(0)\n",
        )
        .write("orders/__init__.py", "")
        .write("orders/util.py", "def f():\n    return 1\n");
    let place = |import: &str, call: &str| {
        format!("{import}\n\n\ndef place(items):\n    {call}.charge(items)\n")
    };
    let loading_billing = [
        place(
            "import importlib",
            "importlib.import_module(\"billing.charge\")",
        ),
        place(
            "import importlib as il",
            "il.import_module(\"billing.charge\")",
        ),
        place(
            "from importlib import import_module",
            "import_module(\"billing.charge\")",
        ),
        place(
            "import sys",
            "__import__(\"billing.charge\") and sys.modules[\"billing.charge\"]",
        ),
        place(
            "import importlib",
            "importlib.import_module(\".charge\", \"billing\")",
        ),
        place(
            "import importlib\n\nNAME = \"billing.charge\"",
            "importlib.import_module(NAME)",
        ),
    ];
    for source in &loading_billing {
        p.write("orders/api.py", source);
        let (code, _, stderr) = p.heki(&["snapshot", "orders", "--write"]);
        assert_eq!(code, 2, "{source}\n{stderr}");
        assert!(
            stderr.contains("not written")
                && stderr.contains("`billing.charge` (billing/charge.py)"),
            "{source}\n{stderr}"
        );
        assert!(
            !p.dir.join(".heki-summary-snapshot.json").exists(),
            "{source}"
        );
    }
    // A module of the written paths, or one outside the project, leaves nothing out. Neither
    // does a name the code does not fix (a parameter, an f-string): it may be any module.
    for argument in ["\"orders.util\"", "\"json\"", "name", "f\"billing.{name}\""] {
        let source = format!(
            "import importlib\n\n\ndef place(name):\n    return importlib.import_module({argument})\n"
        );
        p.write("orders/api.py", &source);
        let (code, _, stderr) = p.heki(&["snapshot", "orders", "--write"]);
        assert_eq!(code, 0, "{source}\n{stderr}");
    }
}

// Windows file names cannot hold `:`, so a module named with a colon exists only on Unix.
#[cfg(unix)]
#[test]
fn a_partial_write_drops_the_records_of_a_removed_function_in_a_module_named_with_a_colon() {
    let p = project("snapshot_colon_module");
    p.write("orders/__init__.py", "")
        .write("orders/a:b.py", "def cancel(xs):\n    xs.append(1)\n");
    assert_eq!(p.heki(&["snapshot", "--write"]).0, 0);
    assert!(p.read(".heki-summary-snapshot.json").contains("a:b:cancel"));

    p.write("orders/a:b.py", "def keep(xs):\n    xs.append(1)\n");
    let (code, _, stderr) = p.heki(&["snapshot", "orders", "--write"]);
    assert_eq!(code, 0, "{stderr}");
    let written = p.read(".heki-summary-snapshot.json");
    assert!(
        written.contains("a:b:keep") && !written.contains("a:b:cancel"),
        "{written}"
    );
}

#[test]
fn a_partial_write_is_refused_when_the_check_for_left_out_imports_cannot_finish() {
    let p = project("snapshot_census_stops");
    p.write("billing/__init__.py", "")
        .write(
            "billing/charge.py",
            "def charge(amounts):\n    amounts.append(0)\n",
        )
        .write("orders/__init__.py", "")
        .write(
            "orders/api.py",
            "from billing.charge import charge\n\n\ndef place(items):\n    charge(items)\n",
        );
    assert_eq!(p.heki(&["snapshot", "--write"]).0, 0);
    let before = p.read(".heki-summary-snapshot.json");

    // The walk stops in `aa_data/` after 10,000 entries, before it reaches `billing/`.
    for i in 0..10_000 {
        p.write(&format!("aa_data/f{i:05}.txt"), "");
    }
    let (code, _, stderr) = p.heki(&["snapshot", "orders", "--write"]);
    assert_eq!(code, 2, "{stderr}");
    assert!(
        stderr.contains("not written")
            && stderr.contains("could not finish")
            && stderr.contains("write from the project root"),
        "{stderr}"
    );
    assert_eq!(p.read(".heki-summary-snapshot.json"), before);
}

/// A package exporting a function and a class of a private module, whose private base and the
/// helper they share are no interface, and a test module.
fn exported_from_a_private_module(name: &str) -> Project {
    let p = project(name);
    p.write(
        "pkg/__init__.py",
        "from pkg._impl import run as run, Client as Client\n",
    )
    .write(
        "pkg/_impl.py",
        "def run(url):\n    return helper(url)\n\n\n\
         def helper(url):\n    return url.strip()\n\n\n\
         class _Base:\n    def fetch(self, url):\n        return helper(url)\n\n\n\
         class Client(_Base):\n    def __init__(self, url):\n        self.url = helper(url)\n",
    )
    .write(
        "tests/test_run.py",
        "def test_run():\n    pass\n\n\ndef make(x):\n    return x\n",
    );
    p
}

#[test]
fn the_snapshot_records_what_the_package_exports_and_the_members_of_its_classes() {
    let p = exported_from_a_private_module("snapshot_public_interface");
    assert_eq!(p.heki(&["snapshot", "--write"]).0, 0);
    // `helper` is reached by no public name; `_Base.fetch` is a method of the exported
    // `Client`, and `Client.__init__` runs when a user builds one.
    assert_eq!(
        recorded(&p),
        [
            "pkg._impl:Client.__init__",
            "pkg._impl:_Base.fetch",
            "pkg._impl:run"
        ]
    );
    assert_eq!(snapshot(&p)["version"], 2);
    assert_eq!(snapshot(&p)["heki"], env!("CARGO_PKG_VERSION"));
    p.write(
        "pkg/_impl.py",
        &p.read("pkg/_impl.py").replace(
            "    return url.strip()\n",
            "    import time\n\n    time.sleep(1)\n    return url.strip()\n",
        ),
    );
    let reported = mut103(&p);
    let mut lines: Vec<&str> = reported.iter().map(|(path, _)| path.as_str()).collect();
    lines.dedup();
    assert_eq!(lines, ["pkg/_impl.py"]);
    assert_eq!(reported.len(), 3, "{reported:?}");
}

#[test]
fn the_snapshot_reads_the_names_all_lists_in_the_forms_the_typing_specification_gives() {
    let p = project("snapshot_dunder_all");
    p.write("pkg/__init__.py", "")
        .write(
            "pkg/listed.py",
            "__all__ = [\"shown\"]\n\n\ndef shown():\n    pass\n\n\ndef hidden():\n    pass\n",
        )
        .write(
            "pkg/built.py",
            "__all__ = [\"a\"]\n__all__ += [\"b\"]\n__all__.append(\"c\")\n\
             __all__.extend([\"d\"])\n__all__.remove(\"a\")\n\n\n\
             def a():\n    pass\n\n\ndef b():\n    pass\n\n\ndef c():\n    pass\n\n\n\
             def d():\n    pass\n\n\ndef e():\n    pass\n",
        )
        .write(
            "pkg/open.py",
            "import sys\n\n__all__ = [\"a\"]\nif sys.platform == \"win32\":\n    __all__.append(\"b\")\n\n\n\
             def a():\n    pass\n\n\ndef b():\n    pass\n",
        )
        .write(
            "pkg/held.py",
            "names = [\"a\"]\nnames.append(\"b\")\n__all__ = []\n__all__.extend(names)\n\n\n\
             def a():\n    pass\n\n\ndef b():\n    pass\n",
        )
        .write(
            "pkg/inserted.py",
            "__all__ = [\"a\"]\n__all__.insert(0, \"b\")\n\n\n\
             def a():\n    pass\n\n\ndef b():\n    pass\n",
        );
    assert_eq!(p.heki(&["snapshot", "--write"]).0, 0);
    // An `__all__` changed on one branch, extended by a list changed before, or changed by a
    // method other than those, may list any name: the module's own definitions count, as
    // without one.
    assert_eq!(
        recorded(&p),
        [
            "pkg.built:b",
            "pkg.built:c",
            "pkg.built:d",
            "pkg.held:a",
            "pkg.held:b",
            "pkg.inserted:a",
            "pkg.inserted:b",
            "pkg.listed:shown",
            "pkg.open:a",
            "pkg.open:b"
        ]
    );
}

#[test]
fn a_star_import_binds_every_public_name_of_a_module_whose_all_takes_a_list_changed_before() {
    let p = Project::new("snapshot_star_held_list");
    p.write(
        "slow.py",
        "import time\n\n\ndef wait():\n    time.sleep(1)\n",
    )
    .write(
        "quick.py",
        "def wait():\n    pass\n\n\nnames = []\nnames.append(\"wait\")\n__all__ = []\n\
         __all__.extend(names)\n",
    )
    .write(
        "client.py",
        "from slow import *\nfrom quick import *\n\n\nasync def handle():\n    wait()\n",
    );
    // `wait` is `quick.wait`, which does not block.
    let (code, stdout, stderr) = p.check(&["--select", "EFF101", "--output-format", "concise"]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    // With an `__all__` listing nothing, the star import of `quick` binds nothing.
    p.write("quick.py", "def wait():\n    pass\n\n\n__all__ = []\n");
    let (code, stdout, _) = p.check(&["--select", "EFF101", "--output-format", "concise"]);
    assert_eq!(code, 1);
    assert!(stdout.contains("client.py:6:5: EFF101"), "{stdout}");
}

#[test]
fn the_snapshot_follows_classes_a_class_body_binds_and_all_of_other_modules() {
    let p = project("snapshot_public_reached");
    p.write(
        "api.py",
        "import sys\n\n__all__ = [\"Client\", \"Transport\"]\n\n\n\
         class Builder:\n    def build(self, items):\n        return items\n\n\n\
         class Client:\n    Factory = Builder\n\n\n\
         class WindowsTransport:\n    def send(self, items):\n        return items\n\n\n\
         class UnixTransport:\n    def _send(self, items):\n        return items\n\n    \
         send_now = _send\n\n\n\
         if sys.platform == \"win32\":\n    class Transport(WindowsTransport):\n        \
         class Options:\n            def apply(self, items):\n                return items\n\
         else:\n    class Transport(UnixTransport):\n        pass\n",
    )
    .write(
        "_core.py",
        "__all__ = [\"normalize\"]\n\n\ndef normalize(items):\n    return items\n\n\n\
         def helper(items):\n    return items\n",
    )
    .write(
        "facade.py",
        "import _core\nfrom _core import normalize, helper\n\n__all__ = []\n\
         __all__ += _core.__all__\n",
    );
    assert_eq!(p.heki(&["snapshot", "--write"]).0, 0);
    // `facade` lists what `_core` lists, which leaves `helper` out.
    assert_eq!(
        recorded(&p),
        [
            "_core:normalize",
            "api:Builder.build",
            "api:Transport.Options.apply",
            "api:UnixTransport._send",
            "api:WindowsTransport.send"
        ]
    );
}

#[test]
fn star_imports_and_functions_a_class_body_binds_are_followed() {
    let p = project("snapshot_star_sources");
    p.write(
        "_listed.py",
        "__all__ = [\"run\"]\n\n\ndef run(x):\n    return x\n\n\ndef hidden(x):\n    return x\n",
    )
    .write(
        "_added.py",
        "import _listed\n\n__all__ = [\"stop\"]\n__all__ += _listed.__all__\n\n\n\
         def stop(x):\n    return x\n",
    )
    .write("_helpers.py", "def fetch(self, key):\n    return key\n")
    .write("api.py", "from _listed import *\nfrom _added import *\n")
    .write(
        "methods.py",
        "\
from _helpers import fetch as _fetch


def _get(self, key):
    return key


class Client:
    get = _get
    fetch = _fetch
",
    )
    .write(
        "paths.py",
        "from os.path import *\n\n\ndef join_all(x):\n    return x\n",
    );
    assert_eq!(p.heki(&["snapshot", "--write"]).0, 0);
    // A star import binds what the module's `__all__` lists, and a module outside the project
    // leaves the module's own definitions public; a function a class body binds, defined in
    // the module or imported, is a method of the class.
    assert_eq!(
        recorded(&p),
        [
            "_helpers:fetch",
            "_listed:run",
            "methods:_get",
            "paths:join_all"
        ]
    );
}

#[test]
fn an_all_adding_one_heki_does_not_read_leaves_the_module_read_as_one_without_all() {
    let p = project("snapshot_all_from_unread");
    p.write(
        "_core.py",
        "import sys\n\n__all__ = [\"normalize\"]\nif sys.version_info >= (3, 11):\n    \
         __all__.append(\"encode\")\n\n\ndef encode(text):\n    return text.encode()\n\n\n\
         def normalize(items):\n    return sorted(items)\n",
    )
    .write(
        "api.py",
        "import _core\nfrom _core import normalize as normalize, encode as encode\n\n\
         __all__ = []\n__all__ += _core.__all__\n",
    );
    assert_eq!(p.heki(&["snapshot", "--write"]).0, 0);
    // `_core` builds its `__all__` on one branch: `api` exports what it re-exports by name.
    assert_eq!(recorded(&p), ["_core:encode", "_core:normalize"]);
}

#[test]
fn a_cached_check_follows_a_function_its_package_stops_and_starts_listing() {
    let p = Project::new("snapshot_listed_cached");
    let api = |names: &str| format!("from _core import normalize\n\n__all__ = {names}\n");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"api\"\n\n[tool.heki]\nlint.extend-select = [\"MUT103\"]\n",
    )
    .write(
        "_core.py",
        "def normalize(items):\n    return sorted(items)\n",
    )
    .write("api.py", &api(r#"["normalize"]"#));
    assert_eq!(p.heki(&["snapshot", "--write"]).0, 0);
    p.write(
        "_core.py",
        "def normalize(items):\n    items.sort()\n    return items\n",
    );
    let cache = p.dir.join(".heki_cache");
    let check = ["check", "--select", "MUT103", "--output-format", "concise"];
    let reported = |p: &Project| p.heki_incrementally(&cache, &check).0.1.contains("MUT103");
    assert!(reported(&p));
    p.write("api.py", &api("[]"));
    assert!(!reported(&p));
    p.write("api.py", &api(r#"["normalize"]"#));
    assert!(reported(&p));
}

#[test]
fn the_snapshot_follows_aliases_nested_classes_of_bases_and_classes_of_each_branch() {
    let p = project("snapshot_public_shapes");
    p.write(
        "pkg/__init__.py",
        "import sys\n\n__all__ = [\"clean\", \"Client\", \"Queue\"]\n\n\n\
         def normalize(items):\n    return sorted(items)\n\n\nclean = normalize\n\n\n\
         class Base:\n    class Builder:\n        def build(self, items):\n            return items\n\n\n\
         class Client(Base):\n    pass\n\n\n\
         if sys.platform != \"win32\":\n    class Queue:\n        def drain(self, items):\n            \
         return items\nelse:\n    class Queue:\n        def flush(self):\n            pass\n\n\n\
         def unlisted(items):\n    return items\n",
    );
    assert_eq!(p.heki(&["snapshot", "--write"]).0, 0);
    assert_eq!(
        recorded(&p),
        [
            "pkg:Base.Builder.build",
            "pkg:Queue.drain",
            "pkg:Queue.flush",
            "pkg:normalize"
        ]
    );
}

#[test]
fn a_star_import_of_a_private_module_exports_its_public_names() {
    let p = project("snapshot_star_export");
    p.write("pkg/__init__.py", "from pkg._core import *\n")
        .write(
            "pkg/_core.py",
            "def build(x):\n    return x\n\n\ndef _shape(x):\n    return x\n",
        )
        .write("pkg/_unused.py", "def other(x):\n    return x\n");
    assert_eq!(p.heki(&["snapshot", "--write"]).0, 0);
    assert_eq!(recorded(&p), ["pkg._core:build"]);
}

#[test]
fn a_check_says_once_that_another_version_of_heki_wrote_the_snapshot() {
    let p = exported_from_a_private_module("snapshot_other_version");
    assert_eq!(p.heki(&["snapshot", "--write"]).0, 0);
    let (code, _, stderr) = p.check(&["--select", "MUT103"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(!stderr.contains("wrote the summary snapshot"), "{stderr}");
    let text = p
        .read(".heki-summary-snapshot.json")
        .replace(env!("CARGO_PKG_VERSION"), "0.1.0");
    p.write(".heki-summary-snapshot.json", &text);
    let (code, _, stderr) = p.check(&["--select", "MUT103"]);
    assert_eq!(code, 0, "{stderr}");
    assert_eq!(
        stderr
            .matches("warning: heki 0.1.0 wrote the summary snapshot")
            .count(),
        1,
        "{stderr}"
    );
}
