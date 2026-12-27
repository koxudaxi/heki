//! An attribute `__init__` binds to an attribute of an object of another module
//! (`self.clients = holder.clients`) holds what that attribute holds: its declared type, or what
//! the project stores there, through further attributes bound in the same way. It is no more
//! certain than the reads it goes through, and has no type where another store of the project
//! binds it too.

mod common;

use common::Project;

const HOLDER: &str = r#"from __future__ import annotations

import time
from collections.abc import Mapping, Sequence


class Client:
    def fetch(self) -> int:
        time.sleep(1)
        return 1


class Quiet:
    def fetch(self) -> int:
        return 1


def make() -> object:
    return Quiet()


class Holder:
    by_name: Mapping[str, Client]
    in_order: Sequence[Client]
    table: dict[str, Client]
    clients: list[Client]
    bare: list

    def __init__(self, flag: bool, client: Client, anything) -> None:
        self.client = client
        self.made = [Client()]
        self.paired = ([Client()], 1)
        self.fixed = (Client(), 1)
        self.bare = [Client()]
        self.anything = anything

    @property
    def current(self) -> Client:
        return self.client


class Lacking:
    client = make()

    def __init__(self, flag: bool) -> None:
        if flag:
            self.client = Client()


class Between:
    def __init__(self, holder: Holder) -> None:
        self.client = holder.client
        self.by_name = holder.by_name


class Wrapped:
    def __init__(self, holder: Holder) -> None:
        self.clients = holder.clients


class Bare:
    def __init__(self, holder: Holder) -> None:
        self.clients: list = holder.clients


class Ring:
    def __init__(self, other: Ring) -> None:
        self.client = other.client


class Node:
    def __init__(self, parent: Node, holder: Holder, top: bool) -> None:
        if top:
            self.client = holder.client
        else:
            self.client = parent.client
"#;

/// The tiers of the `EFF101` reports on `Use.run`, which calls `fetch` on `value`, where the
/// body of `Use.__init__` (its parameters `params`) is `init`, `more` follows in the module, and
/// `other` is the text of another module.
fn tier(name: &str, (params, init): (&str, &str), value: &str, more: &str, other: &str) -> String {
    let p = Project::new(&format!("attributes_read_into_{name}"));
    p.write("holder.py", HOLDER);
    p.write("other.py", other);
    p.write(
        "use.py",
        &format!(
            "from holder import Bare, Between, Client, Holder, Lacking, Node, Quiet, Ring, Wrapped\n\n\nclass Use:\n    def __init__(self, {params}) -> None:\n        {init}\n\n    async def run(self) -> int:\n        return {value}.fetch()\n{more}"
        ),
    );
    let (_, out, err) = p.check(&["--select", "EFF101", "--output-format", "json"]);
    assert!(!err.contains("error:"), "{err}");
    let found: Vec<serde_json::Value> =
        serde_json::from_str(&out).unwrap_or_else(|e| panic!("{e}: {out}"));
    let tiers = found.iter().map(|d| {
        assert_eq!(d["qualname"], "Use.run", "{d}");
        d["certainty"].as_str().unwrap()
    });
    tiers.collect::<Vec<_>>().join(" ")
}

#[test]
fn an_attribute_bound_to_an_attribute_holds_what_that_holds() {
    let of = |attr: &str| format!("self.kept = holder.{attr}");
    for (name, attr, value, expected) in [
        ("mapping", "by_name", "self.kept[\"a\"]", "exact"),
        ("mapping_get", "by_name", "self.kept.get(\"a\")", "exact"),
        ("sequence", "in_order", "self.kept[0]", "exact"),
        ("dict", "table", "self.kept[\"a\"]", "exact"),
        ("dict_get", "table", "self.kept.get(\"a\")", "exact"),
        ("bare", "bare", "self.kept[0]", "heuristic"),
        ("instance", "client", "self.kept", "exact"),
        ("property", "current", "self.kept", "exact"),
        ("inferred_items", "made", "self.kept[0]", "heuristic"),
        ("in_a_tuple", "paired", "self.kept[0][0]", "heuristic"),
        ("tuple", "fixed", "self.kept[0]", "exact"),
        ("unknown", "anything", "self.kept", ""),
        ("missing", "nothing", "self.kept", ""),
    ] {
        let found = tier(name, ("holder: Holder", &of(attr)), value, "", "");
        assert_eq!(found, expected, "{name}");
    }
}

#[test]
fn the_attribute_is_found_through_several_reads() {
    let client = "self.kept = between.client";
    let items = "self.kept = between.by_name";
    for (name, params, init, value, expected) in [
        ("two", "between: Between", client, "self.kept", "exact"),
        (
            "two_items",
            "between: Between",
            items,
            "self.kept[\"a\"]",
            "exact",
        ),
        (
            "own_attribute",
            "between: Between",
            "self.between = between; self.kept = self.between.client",
            "self.kept",
            "heuristic",
        ),
        (
            "local",
            "holder: Holder",
            "found = holder.client; self.kept = found",
            "self.kept",
            "exact",
        ),
        (
            "ring",
            "ring: Ring",
            "self.kept = ring.client",
            "self.kept",
            "",
        ),
        (
            "node",
            "node: Node",
            "self.kept = node.client",
            "self.kept",
            "exact",
        ),
        (
            "untyped",
            "holder",
            "self.kept = holder.client",
            "self.kept",
            "",
        ),
        (
            "either",
            "holder: Holder | Lacking",
            "self.kept = holder.client",
            "self.kept",
            "",
        ),
    ] {
        assert_eq!(
            tier(name, (params, init), value, "", ""),
            expected,
            "{name}"
        );
    }
}

/// A container class alone as the annotation says no more than what the attribute reads. The
/// items are certain where an annotation on the way names them alone (`Holder.clients`).
#[test]
fn a_bare_container_annotation_takes_the_items_of_the_read() {
    for (name, params, init, expected) in [
        (
            "bare_list",
            "holder: Holder",
            "self.kept: list = holder.clients",
            "exact",
        ),
        (
            "bare_other",
            "holder: Holder",
            "self.kept: list = holder.client",
            "",
        ),
        (
            "bare_twice",
            "wrapped: Wrapped",
            "self.kept: list = wrapped.clients",
            "heuristic",
        ),
        (
            "through_bare",
            "bare: Bare",
            "self.kept = bare.clients",
            "heuristic",
        ),
    ] {
        let found = tier(name, (params, init), "self.kept[0]", "", "");
        assert_eq!(found, expected, "{name}");
    }
}

/// `import pkg.holder` reads the class as an attribute of the module, which is the class unless
/// code binds another object there.
#[test]
fn the_annotation_may_name_the_class_through_its_module() {
    let check = |name: &str, annotation: &str, patch: &str| {
        let p = Project::new(&format!("attributes_read_into_{name}"));
        p.write("pkg/__init__.py", "");
        p.write("pkg/holder.py", HOLDER);
        p.write("patch.py", patch);
        p.write(
            "use.py",
            &format!(
                "import pkg.holder\nfrom pkg import holder\n\n\nclass Use:\n    def __init__(self, of: {annotation}) -> None:\n        self.kept = of.client\n\n    async def run(self) -> int:\n        return self.kept.fetch()\n"
            ),
        );
        let (_, out, _) = p.check(&["--select", "EFF101", "--output-format", "json"]);
        let found: Vec<serde_json::Value> = serde_json::from_str(&out).unwrap();
        let tiers = found.iter().map(|d| d["certainty"].as_str().unwrap());
        tiers.collect::<Vec<_>>().join(" ")
    };
    let rebound = "import pkg.holder\n\n\ndef patch() -> None:\n    pkg.holder = object()\n";
    for (name, annotation) in [("dotted", "pkg.holder.Holder"), ("module", "holder.Holder")] {
        assert_eq!(check(name, annotation, ""), "exact", "{name}");
        let name = format!("{name}_rebound");
        assert_eq!(check(&name, annotation, rebound), "heuristic", "{name}");
    }
}

/// What reads the attribute directly on an object that may lack its own value is heuristic
/// (`Lacking.client` reads what the class body binds), and so is what reads it through another
/// attribute, also where the uncertain read gives the object read.
#[test]
fn a_read_that_may_find_another_value_leaves_the_type_uncertain() {
    let lacking = "self.kept = lacking.client";
    let direct = "self.lacking = lacking";
    for (name, init, value) in [
        ("uncertain_direct", direct, "self.lacking.client"),
        ("uncertain_read", lacking, "self.kept"),
    ] {
        let found = tier(name, ("lacking: Lacking", init), value, "", "");
        assert_eq!(found, "heuristic", "{name}");
    }
}

#[test]
fn another_store_of_the_attribute_leaves_it_untyped() {
    let init = "self.kept = holder.client";
    let swap = "\n    def swap(self, quiet: Quiet) -> None:\n";
    let method = |body: &str| format!("{swap}        {body}\n");
    let subclass = "\n\nclass Child(Use):\n    def __init__(self, holder: Holder) -> None:\n        super().__init__(holder)\n        self.kept = Quiet()\n";
    for (name, more) in [
        ("method", method("self.kept = quiet")),
        ("setattr", method("setattr(self, \"kept\", quiet)")),
        ("same_type", method("self.kept = Client()")),
    ] {
        let found = tier(name, ("holder: Holder", init), "self.kept", &more, "");
        assert_eq!(found, "", "{name}");
    }
    let found = tier(
        "subclass",
        ("holder: Holder", init),
        "self.kept",
        subclass,
        "",
    );
    assert_eq!(found, "heuristic", "subclass");
    let branches = "self.kept = holder.client if holder else Quiet()";
    let found = tier(
        "branches",
        ("holder: Holder", branches),
        "self.kept",
        "",
        "",
    );
    assert_eq!(found, "", "branches");
    // The attribute is no part of the object where only another method binds it.
    let late =
        "\n    def connect(self, holder: Holder) -> None:\n        self.kept = holder.client\n";
    let found = tier(
        "late",
        ("holder: Holder", "self.held = holder"),
        "self.kept",
        late,
        "",
    );
    assert_eq!(found, "", "late");
    let outside = "from holder import Quiet\nfrom use import Use\n\n\ndef patch(use: Use) -> None:\n    use.kept = Quiet()\n";
    let found = tier(
        "outside",
        ("holder: Holder", init),
        "self.kept",
        "",
        outside,
    );
    assert_eq!(found, "heuristic", "outside");
}

/// A declared container holds what its declaration says whoever changes it; what one of no
/// declaration holds is uncertain, as the code of both classes may add to it.
#[test]
fn a_change_in_place_leaves_the_declared_items() {
    for (name, attr, expected) in [
        ("declared", "in_order", "exact"),
        ("inferred", "made", "heuristic"),
    ] {
        let init = format!("self.kept = holder.{attr}; self.kept.append(Quiet())");
        let found = tier(name, ("holder: Holder", &init), "self.kept[0]", "", "");
        assert_eq!(found, expected, "{name}");
    }
    let grown = "self.kept = holder.in_order; self.kept += [Quiet()]";
    let found = tier("grown", ("holder: Holder", grown), "self.kept[0]", "", "");
    assert_eq!(found, "", "grown");
}
