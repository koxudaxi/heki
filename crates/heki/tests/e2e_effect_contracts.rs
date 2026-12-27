//! What the rest of heki makes of the reports of an effect boundary that forbids what functions
//! do: the numbers of `heki inspect --contracts`, a boundary for each value of a name, the keys
//! that speak to a reader, `--select`, the baseline of a new contract, and the wall check.

mod common;

use common::Project;
use serde_json::{Value, json};
use std::process::Command;

const CORE: &str = r#"import threading

import somelib

SEEN: list[str] = []


def fills(names: list[str]) -> None:
    names.append("a")
    names.clear()


def keeps(name: str) -> None:
    SEEN.append(name)
    SEEN.clear()


def starts() -> None:
    threading.Thread(target=print).start()


def prints(name: str) -> None:
    print(name)
    print(name)


def asks(name: str) -> object:
    somelib.run(name)
    return somelib.run(name)


def runs(step) -> None:
    step()
    step()


def adds(n: int) -> int:
    return abs(n) + 1


def everything(names: list[str], step) -> None:
    fills(names)
    keeps("a")
    asks("a")
    step()
    adds(1)
"#;

fn project(name: &str, config: &str) -> Project {
    let p = Project::new(name);
    p.write("app/__init__.py", "")
        .write("app/core.py", CORE)
        .write("heki.toml", config);
    p
}

fn boundary(name: &str, scope: &str, forbid: &str, more: &str) -> String {
    format!(
        "[[effect-boundaries]]\nname = \"{name}\"\nscopes = [\"{scope}\"]\nforbid = [\"{forbid}\"]\n{more}\n"
    )
}

fn reports(p: &Project, args: &[&str]) -> Vec<Value> {
    let (code, out, err) = p.check(&[&["--output-format", "json"], args].concat());
    assert!(code == 0 || code == 1, "{code}: {out}\n{err}");
    serde_json::from_str(&out).unwrap_or_else(|e| panic!("{e}: {out}"))
}

fn contracts(p: &Project) -> Vec<Value> {
    let (code, out, err) = p.heki(&["inspect", "--contracts", "--output-format", "json"]);
    assert_eq!(code, 0, "{out}{err}");
    let report: Value = serde_json::from_str(&out).unwrap();
    report["contracts"].as_array().unwrap().clone()
}

/// `[checked, unresolved, violations]` of the only contract.
fn counted(p: &Project) -> [u64; 3] {
    let [contract] = &contracts(p)[..] else {
        panic!("one contract")
    };
    ["checked_sites", "unresolved_sites", "violations"].map(|key| contract[key].as_u64().unwrap())
}

/// The places the reports stand for: those of an effect, and those heki cannot tell.
fn reported(p: &Project) -> [u64; 2] {
    let mut out = [0, 0];
    for report in reports(p, &[]) {
        let target = report["target"].as_str().unwrap();
        let open = target.contains(":unresolved-calls") || target.contains(":unknown:");
        out[usize::from(open)] += report.get("sites").map_or(1, |s| s.as_u64().unwrap());
    }
    out
}

/// A report of an effect counts among the violations, one of a call of which heki does not know
/// what it does among the unresolved places, each with the places it stands for.
#[test]
fn the_numbers_of_a_boundary_agree_with_its_reports() {
    let p = project("effect_contract_numbers", "");
    for (function, forbid, expected) in [
        ("fills", "pure", [2, 0, 2]),
        ("fills", "mutates-params", [2, 0, 2]),
        ("keeps", "pure", [2, 0, 2]),
        ("keeps", "global-state", [2, 0, 2]),
        ("starts", "spawns", [1, 0, 1]),
        ("starts", "pure", [2, 0, 2]),
        ("prints", "pure", [2, 0, 2]),
        ("asks", "pure", [0, 2, 0]),
        ("asks", "unknown", [0, 2, 0]),
        ("runs", "pure", [0, 2, 0]),
        ("adds", "pure", [0, 0, 0]),
        ("everything", "pure", [8, 3, 4]),
    ] {
        let scope = format!("app.core.{function}");
        p.write("heki.toml", &boundary("b", &scope, forbid, ""));
        let [checked, unresolved, violations] = counted(&p);
        let told = format!("{function} {forbid}");
        assert_eq!([checked, unresolved, violations], expected, "{told}");
        assert_eq!(reported(&p), [violations, unresolved], "{told}");
    }
}

/// A boundary whose table holds a name is one for each value: its reports say which, and its
/// numbers are those of the table.
#[test]
fn a_boundary_for_each_package_judges_its_own_scopes() {
    let config = boundary(
        "quiet",
        "org.{domain}.core.*",
        "pure",
        "rationale = \"why\"",
    );
    let p = project("effect_contract_names", &config);
    p.write("org/__init__.py", "");
    for domain in ["bill", "ship"] {
        p.write(&format!("org/{domain}/__init__.py"), "").write(
            &format!("org/{domain}/core.py"),
            "import somelib\n\nSEEN: list[str] = []\n\n\ndef keeps(name: str) -> None:\n    SEEN.append(name)\n\n\ndef fills(names: list[str]) -> None:\n    names.append(\"a\")\n\n\ndef asks() -> None:\n    somelib.run()\n",
        );
    }
    let found = reports(&p, &[]);
    let said: Vec<(&str, &str)> = (found.iter())
        .map(|d| {
            (
                d["target"].as_str().unwrap(),
                d["message"].as_str().unwrap(),
            )
        })
        .collect();
    let mut expected = Vec::new();
    for domain in ["bill", "ship"] {
        let forbids = format!("which effect boundary `quiet[{domain}]` forbids");
        expected.push((
            "quiet:global-state",
            format!("`keeps` changes global state (`SEEN`), {forbids}"),
        ));
        expected.push((
            "quiet:mutates-params",
            format!("`fills` mutates its parameters (`names`), {forbids}"),
        ));
        expected.push((
            "quiet:unknown:somelib",
            format!("`asks` reaches a call of `somelib` whose effects the ecosystem catalog does not give (`somelib.run`), {forbids}"),
        ));
    }
    let expected: Vec<(&str, &str)> = (expected.iter()).map(|(t, m)| (*t, m.as_str())).collect();
    assert_eq!(said, expected);
    for d in &found {
        let of = json!([{"kind": "effect-boundaries", "name": "quiet", "rationale": "why"}]);
        assert_eq!(d["contracts"], of, "{d}");
    }
    assert_eq!(counted(&p), [4, 2, 4]);
    // The verdict of `heki inspect` stands on a boundary of its own beside this table.
    let (code, out, err) = p.heki(&["inspect", "org.ship.core.keeps", "--output-format", "json"]);
    assert_eq!(code, 0, "{err}");
    let said: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(said["purity"]["because"], json!(["global-state"]), "{out}");
}

/// Each report carries what the contract says of itself, and one in test code the help for tests.
#[test]
fn a_report_of_an_effect_says_whom_to_ask() {
    let more = "message = \"return the value\"\ntest-message = \"use a new list\"\nrationale = \"The core computes.\"\nowner = \"core\"\nfail = true";
    let p = project(
        "effect_contract_reader",
        &boundary("b", "*.test_core.*", "pure", more).replace(
            "scopes = [",
            "scopes = [\"app.core.fills\", \"app.core.keeps\", \"app.core.asks\", ",
        ),
    );
    p.write("tests/__init__.py", "").write(
        "tests/test_core.py",
        "def test_fills(names: list[str]) -> None:\n    names.append(\"a\")\n",
    );
    let found = reports(&p, &[]);
    let said: Vec<_> = (found.iter())
        .map(|d| (d["target"].as_str().unwrap(), d["help"].as_str().unwrap()))
        .collect();
    assert_eq!(
        said,
        [
            ("b:mutates-params", "return the value"),
            ("b:global-state", "return the value"),
            (
                "b:unknown:somelib",
                "return the value; say what it does in `[[tool.heki.ecosystem]]` (`effects = []` for nothing), or allow the library with `allow-calls = [\"somelib.*\"]`",
            ),
            ("b:mutates-params", "use a new list"),
        ]
    );
    for d in &found {
        let of = &d["contracts"][0];
        assert_eq!(of["rationale"], "The core computes.", "{d}");
        assert_eq!(of["owner"], "core", "{d}");
    }
}

/// `allow-calls` names a property as it does a function: its accesses are judged then. More
/// functions than heki lists are none it can name.
#[test]
fn a_property_is_allowed_by_its_name() {
    let property = "    @property\n    def note(self) -> str:\n        return \"\"\n\n    @note.setter\n    def note(self, value: str) -> None:\n        print(value)\n";
    let mut core = format!("class Order:\n{property}\n\nclass Many:\n{property}\n\n");
    for i in 0..8 {
        core.push_str(&format!("class Many{i}(Many):\n{property}\n\n"));
    }
    core.push_str("def one(order: Order) -> str:\n    return order.note\n\n\ndef many(order: Many) -> str:\n    return order.note\n");
    let p = project("effect_contract_property", "");
    p.write("app/core.py", &core);
    let open = |allow: &str| {
        let more = format!("unresolved = \"report\"\nallow-calls = [{allow}]");
        let scopes = "app.core.one\", \"app.core.many";
        p.write("heki.toml", &boundary("b", scopes, "io", &more));
        let found = reports(&p, &[]);
        let functions = found.iter().map(|d| d["qualname"].as_str().unwrap());
        assert!(found.iter().all(|d| d["target"] == "b:unresolved-calls"));
        for d in &found {
            let call = &d["unresolved_sites"][0];
            assert_eq!(call["callee"], "note", "{d}");
            assert_eq!(call["reason"], "attribute-access", "{d}");
        }
        functions.map(str::to_owned).collect::<Vec<_>>()
    };
    assert_eq!(open(""), ["one", "many"]);
    assert_eq!(open("\"app.core.Order.note\""), ["many"]);
    assert_eq!(open("\"app.core.*.note\""), ["many"]);
}

/// heki does not follow a read of a property with a setter, as its getter and its setter share one
/// summary: a boundary says so where the getter may write or read an attribute the boundary
/// names. What the setter stores is no write of a function that reads the property.
#[test]
fn a_getter_with_a_setter_that_uses_a_named_attribute_is_open() {
    let store = "self.kept = value";
    let accessors = [
        ("writes", "self.kept = \"\"", store),
        ("fills", "self.items[\"a\"] = 1", store),
        ("reads", "print(self.secret)", store),
        ("quiet", "print(self.other)", store),
        ("declared", "print(self.part.secret)", store),
        (
            "computed",
            "print(self.other)",
            "setattr(self, self.key, value)",
        ),
    ];
    let mut core = String::from(
        "from typing import Protocol\n\n\nclass Part(Protocol):\n    secret: str\n\n\nclass Bolt:\n    def __init__(self) -> None:\n        self.secret = \"\"\n\n\nclass Nut:\n    def __init__(self) -> None:\n        self.secret = \"\"\n\n\nclass Order:\n    def __init__(self, part: Part, key: str) -> None:\n        self.kept = \"\"\n        self.items = {}\n        self.secret = \"\"\n        self.other = \"\"\n        self.part = part\n        self.key = key\n",
    );
    for (name, getter, setter) in accessors {
        core.push_str(&format!("\n    @property\n    def {name}(self) -> str:\n        {getter}\n        return \"\"\n\n    @{name}.setter\n    def {name}(self, value: str) -> None:\n        {setter}\n"));
    }
    for (name, ..) in accessors {
        core.push_str(&format!(
            "\n\ndef read_{name}(order: Order) -> str:\n    return order.{name}\n"
        ));
    }
    let p = project("effect_contract_getters", "");
    p.write("app/core.py", &core);
    let read = |lists: &str| {
        let more = format!("unresolved = \"report\"\n{lists}");
        p.write(
            "heki.toml",
            &format!(
                "[[effect-boundaries]]\nname = \"b\"\nscopes = [\"app.core.read_*\"]\n{more}\n"
            ),
        );
        let found = reports(&p, &[]);
        assert!(
            (found.iter()).all(|d| d["target"] == "b:unresolved-calls"),
            "{found:?}"
        );
        let functions = found.iter().map(|d| d["qualname"].as_str().unwrap());
        functions.map(str::to_owned).collect::<Vec<_>>()
    };
    assert_eq!(
        read("forbid-writes = [\"app.core.Order.kept\", \"app.core.Order.items\"]"),
        ["read_writes", "read_fills"]
    );
    assert_eq!(
        read("forbid-reads = [\"app.core.Order.secret\"]"),
        ["read_reads"]
    );
    // A read through a protocol two classes implement is one of the protocol.
    let none: [&str; 0] = [];
    assert_eq!(read("forbid-reads = [\"app.core.Bolt.secret\"]"), none);
    // An access the boundary allows is none, and an access of an attribute only another boundary
    // names is that one's.
    let secret = "forbid-reads = [\"app.core.Order.secret\"]\nallow-reads = [\"app.core.Order.*\"]";
    assert_eq!(read(secret), none);
    let kept = "forbid-writes = [\"app.core.Order.*\"]\nallow-writes = [\"app.core.Order.kept\", \"app.core.Order.items\"]";
    assert_eq!(read(kept), none);
    let beside = "forbid-writes = [\"app.core.Order.items\"]\n\n[[effect-boundaries]]\nname = \"beside\"\nscopes = [\"app.core.read_quiet\"]\nforbid-writes = [\"app.core.Order.kept\"]\nunresolved = \"report\"";
    assert_eq!(read(beside), ["read_fills"]);
}

/// A write a getter makes to an object nobody else holds is part of constructing it, as one a
/// method makes is: read where the object is made, in its own constructor, or by a helper every
/// call hands a new one. An object a list holds, or the caller's, is none.
#[test]
fn a_getter_that_writes_to_a_new_object_is_judged() {
    const CORE: &str = r#"class Order:
    def __init__(self) -> None:
        self.kept = ""
        print(self.note)

    @property
    def note(self) -> str:
        self.kept = "read"
        return ""

    @note.setter
    def note(self, value: str) -> None:
        self.kept = value


KEPT: list[Order] = []


def always_new(order: Order) -> str:
    return order.note


def either(order: Order) -> str:
    return order.note


def read_new() -> str:
    return Order().note


def read_held() -> str:
    order = Order()
    KEPT.append(order)
    return order.note


def read_given(order: Order) -> str:
    return order.note


def read_new_in_helper() -> str:
    return always_new(Order())


def read_given_in_helper(order: Order) -> str:
    return either(order)
"#;
    let p = project("effect_contract_new_objects", "");
    p.write("app/core.py", CORE);
    let read = |fresh: &str| {
        p.write(
            "heki.toml",
            &format!(
                "[[effect-boundaries]]\nname = \"b\"\nscopes = [\"app.core.read_*\"]\nunresolved = \"report\"\nforbid-writes = [\"app.core.Order.kept\"]\nfresh-objects = \"{fresh}\"\n"
            ),
        );
        let found = reports(&p, &[]);
        let open = (found.iter()).filter(|d| d["target"] == "b:unresolved-calls");
        open.map(|d| d["qualname"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        read("allow"),
        ["read_held", "read_given", "read_given_in_helper"]
    );
    assert_eq!(
        read("report"),
        [
            "read_new",
            "read_held",
            "read_given",
            "read_new_in_helper",
            "read_given_in_helper"
        ]
    );
}

/// An assignment to a property runs its setter alone, so what the getter writes or reads is not
/// judged there. An augmented assignment reads the property first.
#[test]
fn an_assignment_to_a_property_runs_no_getter() {
    const CORE: &str = r#"class Order:
    def __init__(self) -> None:
        self.kept = ""
        self.secret = ""
        self.other = ""

    @property
    def note(self) -> str:
        self.kept = self.secret
        return self.other

    @note.setter
    def note(self, value: str) -> None:
        self.other = value


def read(order: Order) -> str:
    return order.note


def store(order: Order) -> None:
    order.note = "x"


def add(order: Order) -> None:
    order.note += "x"
"#;
    let p = project("effect_contract_property_stores", "");
    p.write("app/core.py", CORE);
    for forbid in [
        "forbid-writes = [\"app.core.Order.kept\"]",
        "forbid-reads = [\"app.core.Order.secret\"]",
    ] {
        p.write(
            "heki.toml",
            &format!(
                "[[effect-boundaries]]\nname = \"b\"\nscopes = [\"app.core.read\", \"app.core.store\", \"app.core.add\"]\nunresolved = \"report\"\n{forbid}\n"
            ),
        );
        let found = reports(&p, &[]);
        let functions = found.iter().map(|d| d["qualname"].as_str().unwrap());
        assert_eq!(functions.collect::<Vec<_>>(), ["read", "add"], "{forbid}");
    }
}

/// A contract is judged whatever rules `--select` names, one that forbids an effect too.
#[test]
fn a_boundary_runs_whatever_is_selected() {
    let p = project(
        "effect_contract_selected",
        &boundary("b", "app.core.keeps", "global-state", ""),
    );
    for args in [&[][..], &["--select", "MUT101"], &["--select", "EFF201"]] {
        let found = reports(&p, args);
        let targets: Vec<_> = found.iter().map(|d| d["target"].as_str()).collect();
        assert_eq!(targets, [Some("b:global-state")], "{args:?}");
    }
}

/// `--record-contract` records the reports of a new boundary by their targets, and the baseline
/// then holds them, while a new effect of a recorded function fails the run.
#[test]
fn a_baseline_holds_each_effect_of_a_function() {
    let kept = boundary("kept", "app.core.adds", "pure", "");
    let p = project(
        "effect_contract_recorded",
        &format!("baseline = \"base.toml\"\n\n{kept}"),
    );
    assert_eq!(p.check(&["--update-baseline"]).0, 0);
    let more = boundary("b", "app.core.everything", "pure", "");
    p.write("heki.toml", &format!("{}\n{more}", p.read("heki.toml")));
    let (code, _, stderr) = p.check(&["--update-baseline", "--record-contract", "b"]);
    assert_eq!(code, 0, "{stderr}");
    let recorded: Vec<&str> = (stderr.lines())
        .filter_map(|l| l.strip_prefix("recorded: app/core.py::everything EFF201 "))
        .collect();
    assert_eq!(
        recorded,
        [
            "`global-state` (2 site(s)) of `b`",
            "`mutates-params` (2 site(s)) of `b`",
            "`unknown:somelib` (2 site(s)) of `b`",
            "`unresolved-calls` (1 site(s)) of `b`",
        ]
    );
    assert_eq!(reports(&p, &[]), Vec::<Value>::new());
    p.write(
        "app/core.py",
        &CORE.replace("    adds(1)\n", "    prints(\"a\")\n"),
    );
    let found = reports(&p, &[]);
    let targets: Vec<_> = found.iter().map(|d| d["target"].as_str()).collect();
    assert_eq!(targets, [Some("b:output")]);
}

/// The wall check names an edit of what a boundary forbids.
#[test]
fn an_edit_of_what_a_boundary_forbids_is_a_wall_change() {
    let config = boundary("b", "app.core.adds", "pure", "");
    let p = project("effect_contract_wall", &config);
    let git = |args: &[&str]| {
        let out = Command::new("git")
            .args(["-c", "user.name=Test", "-c", "user.email=test@example.com"])
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .current_dir(&p.dir)
            .output()
            .expect("run git");
        assert!(out.status.success(), "git {args:?}");
    };
    git(&["init", "-q", "-b", "main"]);
    git(&["add", "-A"]);
    git(&["commit", "-q", "-m", "base"]);
    let denied = || p.check(&["--since", "HEAD", "--deny-wall-changes"]);
    p.write("heki.toml", &config.replace("pure", "io"));
    let (code, _, stderr) = denied();
    assert_eq!(code, 1, "{stderr}");
    assert!(stderr.contains("effect-boundaries"), "{stderr}");
    let added = boundary("c", "app.core.adds", "global-state", "");
    p.write("heki.toml", &format!("{config}\n{added}"));
    let (code, stdout, stderr) = denied();
    assert_eq!(code, 0, "{stdout}{stderr}");
}
