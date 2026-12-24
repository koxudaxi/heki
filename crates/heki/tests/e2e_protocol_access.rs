//! Reads and calls through a value typed with a project protocol, end to end through the real
//! binary: when the protocol declares the member, the read and call contracts judge the access
//! by the protocol, and by a target's class when heki lists the classes implementing the
//! protocol, at least one, and all of them are of the target's class family; what an
//! implementation's private method does inside stays with it. A write is one of the
//! implementations either way. With `allowed-protocols`, an access through a protocol the key
//! names that declares the member is allowed, also through a class object typed `type[P]` of it.

mod common;

use common::Project;
use serde_json::Value;

const CONFIG: &str = r#"[project]
name = "t"

[tool.heki.lint]
select = ["MUT201", "MUT203", "MUT204"]

[[tool.heki.read-owners]]
name = "private-reads"
targets = ["Concrete._*"]
forbidden-readers = ["pkg.use.*"]

[[tool.heki.call-owners]]
name = "private-calls"
targets = ["Concrete._*"]
forbidden-callers = ["pkg.use.*"]

[[tool.heki.write-owners]]
name = "private-writes"
targets = ["Concrete._m"]
allowed-writers = ["Concrete.*"]
"#;

const HOST: &str = r#"from typing import Protocol


class Host(Protocol):
    _m: int

    def _helper(self) -> int: ...


class Concrete:
    def __init__(self) -> None:
        self._m = 1
        self._n = 2

    def _helper(self) -> int:
        return self._m
"#;

const USE: &str = r#"from pkg.host import Concrete, Host


def through_protocol(h: Host) -> int:
    return h._m + h._helper()


def undeclared(h: Host) -> int:
    return h._n


def direct(c: Concrete) -> int:
    return c._m + c._helper()


def write_through_protocol(h: Host) -> None:
    h._m = 3
"#;

/// `(line, column, code, qualname)` of every report in `pkg/use.py` ([`USE`]) with `host` as
/// `pkg/host.py`, beside the `extra` files.
fn use_reports(name: &str, host: &str, extra: &[(&str, &str)]) -> Vec<(u64, u64, String, String)> {
    let p = Project::new(name);
    p.write("pyproject.toml", CONFIG)
        .write("pkg/__init__.py", "")
        .write("pkg/host.py", host)
        .write("pkg/use.py", USE);
    for (path, text) in extra {
        p.write(path, text);
    }
    let (code, stdout, stderr) = p.check(&["--output-format", "json"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    diags
        .iter()
        .map(|d| {
            (
                d["line"].as_u64().unwrap(),
                d["column"].as_u64().unwrap(),
                d["rule_code"].as_str().unwrap().to_owned(),
                d["qualname"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

/// What [`USE`] reports when `Host` is a protocol.
const THROUGH_HOST: &[(u64, u64, &str, &str)] = &[
    // `Host` declares `_m` and `_helper`, and `Concrete` is the one class implementing it:
    // reading and calling them through it are accesses of `Concrete`'s, while what
    // `Concrete._helper` reads inside stays with it.
    (5, 12, "MUT203", "through_protocol"),
    (5, 19, "MUT204", "through_protocol"),
    // `_n` is no member of `Host`: the read is one of the class implementing it.
    (9, 12, "MUT203", "undeclared"),
    // Through the class itself, every access counts.
    (13, 12, "MUT203", "direct"),
    (13, 19, "MUT203", "direct"),
    (13, 19, "MUT204", "direct"),
    // A write through the protocol changes the implementation's attribute.
    (17, 5, "MUT201", "write_through_protocol"),
];

fn through_host() -> Vec<(u64, u64, String, String)> {
    (THROUGH_HOST.iter())
        .map(|&(line, column, code, qualname)| (line, column, code.to_owned(), qualname.to_owned()))
        .collect()
}

#[test]
fn accesses_through_a_protocol_declaring_the_member_are_judged_by_the_protocol() {
    assert_eq!(use_reports("protocol_access", HOST, &[]), through_host());
}

/// `Protocol` imported from a project module re-exporting it, also one choosing it in a `try`
/// statement, makes `Host` the protocol `typing.Protocol` does.
#[test]
fn a_protocol_base_a_project_module_re_exports_makes_a_protocol() {
    let host = HOST.replace("from typing import", "from pkg.compat import");
    for (name, compat) in [
        ("protocol_access_compat", "from typing import Protocol\n"),
        (
            "protocol_access_compat_tried",
            "try:\n    from typing import Protocol\nexcept ImportError:\n    from typing_extensions import Protocol\n",
        ),
    ] {
        let found = use_reports(name, &host, &[("pkg/compat.py", compat)]);
        assert_eq!(found, through_host(), "{compat}");
    }
}

const CACHED: &str = r#"from functools import cached_property
from typing import Protocol


class Host(Protocol):
    total: int


class Concrete:
    def __init__(self) -> None:
        self.value = 1

    @cached_property
    def total(self) -> int:
        return self.value * 2

    def bump(self) -> None:
        self.value += 1


def read(h: Host) -> int:
    return h.total
"#;

/// The read through the protocol is still one of the implementation for the rules about what
/// the read returns: `Concrete.bump` can leave the cached `total` stale (`MUT111`).
#[test]
fn a_read_through_a_protocol_still_reads_the_implementation() {
    let p = Project::new("protocol_cached_read");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nextend-select = [\"MUT111\"]\n",
    )
    .write("pkg/__init__.py", "")
    .write("pkg/m.py", CACHED);
    let (code, stdout, stderr) = p.check(&["--output-format", "json"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let found: Vec<(u64, &str)> = diags
        .iter()
        .map(|d| {
            (
                d["line"].as_u64().unwrap(),
                d["rule_code"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(found, vec![(22, "MUT111")]);
}

const MIXED_CONFIG: &str = r#"[project]
name = "t"

[tool.heki.lint]
select = ["MUT203", "MUT204"]

[[tool.heki.read-owners]]
name = "m"
targets = ["Concrete._m"]
allowed-readers = ["pkg.use.allowed", "pkg.use.allowed_through_protocol"]

[[tool.heki.call-owners]]
name = "compute"
targets = ["Concrete._compute"]
allowed-callers = ["pkg.use.allowed", "pkg.use.allowed_through_protocol"]
"#;

const MIXED_HOST: &str = r#"from typing import Protocol


class Host(Protocol):
    def _helper(self) -> int: ...

    def _other(self) -> int: ...

    def _outer(self) -> int: ...


class Concrete:
    def __init__(self) -> None:
        self._m = 1

    def _compute(self) -> int:
        return 2

    def _helper(self) -> int:
        return self._m + self._compute()

    def _other(self) -> int:
        return self._m + self._compute()

    def _outer(self) -> int:
        return self._inner()

    def _inner(self) -> int:
        return self._m
"#;

const MIXED_USE: &str = r#"from pkg.host import Concrete, Host


def allowed(c: Concrete) -> int:
    return c._helper() + c._outer()


def through_protocol(h: Host) -> int:
    return h._helper() + h._outer()


def allowed_through_protocol(h: Host) -> int:
    return h._other()


def direct(c: Concrete) -> int:
    return c._other()
"#;

/// A private implementation method called through its class and through a protocol: the
/// callers through the class take its accesses over, and it keeps them for the protocol's.
#[test]
fn an_implementation_keeps_its_accesses_for_its_protocol_callers() {
    let p = Project::new("protocol_mixed_callers");
    p.write("pyproject.toml", MIXED_CONFIG)
        .write("pkg/__init__.py", "")
        .write("pkg/host.py", MIXED_HOST)
        .write("pkg/use.py", MIXED_USE);
    let (code, stdout, stderr) = p.check(&["--output-format", "json"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let found: Vec<(&str, u64, u64, &str, &str)> = diags
        .iter()
        .map(|d| {
            (
                d["path"].as_str().unwrap().rsplit('/').next().unwrap(),
                d["line"].as_u64().unwrap(),
                d["column"].as_u64().unwrap(),
                d["rule_code"].as_str().unwrap(),
                d["qualname"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        found,
        vec![
            // `allowed` takes over what `_helper` does; `through_protocol` calls `Host._helper`
            // and leaves it with the implementation.
            ("host.py", 20, 16, "MUT203", "Concrete._helper"),
            ("host.py", 20, 26, "MUT204", "Concrete._helper"),
            // The same one call up: `Concrete._outer` keeps what `_inner` reads for
            // `through_protocol`, at its call of `_inner`.
            ("host.py", 26, 16, "MUT203", "Concrete._outer"),
            // The protocol caller of `_other` is allowed, its caller through the class is not.
            ("use.py", 17, 12, "MUT203", "direct"),
            ("use.py", 17, 12, "MUT204", "direct"),
        ]
    );
}

/// A glob target naming the protocol's members: a call through the protocol names the method
/// the protocol declares.
#[test]
fn a_glob_target_names_the_protocol_method_called() {
    let p = Project::new("protocol_glob_target");
    p.write(
        "pyproject.toml",
        &MIXED_CONFIG.replace(
            "targets = [\"Concrete._compute\"]",
            "targets = [\"Host._*\"]",
        ),
    )
    .write("pkg/__init__.py", "")
    .write("pkg/host.py", MIXED_HOST)
    .write("pkg/use.py", MIXED_USE);
    let (_, stdout, _) = p.check(&["--select", "MUT204", "--output-format", "concise"]);
    let lines: Vec<&str> = stdout.lines().filter(|l| l.contains("MUT204")).collect();
    assert_eq!(
        lines,
        vec![
            "pkg/use.py:9:12: MUT204 [error, heuristic] `through_protocol` calls `pkg.host.Host._helper` outside the call owners of `compute`",
            "pkg/use.py:9:26: MUT204 [error, heuristic] `through_protocol` calls `pkg.host.Host._outer` outside the call owners of `compute`",
        ],
        "{stdout}"
    );
}

/// An effect boundary forbidding calls of `Host._helper` judges `h._helper()` by the protocol's
/// declaration, and so does its `allow-calls`: naming the declaration exempts the call.
#[test]
fn a_boundary_exempts_a_protocol_call_by_its_declaration() {
    let boundary = |allowed: &str| {
        format!(
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"EFF201\"]\n\n[[tool.heki.effect-boundaries]]\nname = \"no-helpers\"\nscopes = [\"pkg.use.*\"]\nforbid-calls = [\"Host._helper\"]\n{allowed}"
        )
    };
    let p = Project::new("protocol_boundary_allowed");
    p.write("pyproject.toml", &boundary(""))
        .write("pkg/__init__.py", "")
        .write("pkg/host.py", MIXED_HOST)
        .write("pkg/use.py", MIXED_USE);
    let calls = |p: &Project| -> Vec<String> {
        let (_, stdout, _) = p.check(&["--output-format", "concise"]);
        stdout
            .lines()
            .filter(|l| l.contains("EFF201"))
            .map(|l| l.split(": EFF201").next().unwrap_or(l).to_owned())
            .collect()
    };
    assert_eq!(calls(&p), vec!["pkg/use.py:9:12".to_owned()]);
    p.write(
        "pyproject.toml",
        &boundary("allow-calls = [\"Host._helper\"]\n"),
    );
    assert!(calls(&p).is_empty());
}

/// `(line, code, function, target)` of every report of `p`: the first two names a message quotes.
fn named(p: &Project) -> Vec<(u64, String, String, String)> {
    let (code, stdout, stderr) = p.check(&["--output-format", "json"]);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let mut out: Vec<(u64, String, String, String)> = diags
        .iter()
        .map(|d| {
            let message = d["message"].as_str().unwrap();
            let quoted: Vec<&str> = message.split('`').skip(1).step_by(2).collect();
            (
                d["line"].as_u64().unwrap(),
                d["rule_code"].as_str().unwrap().to_owned(),
                quoted[0].to_owned(),
                quoted[1].to_owned(),
            )
        })
        .collect();
    out.sort();
    out
}

const FLAGS: &str = r#"from __future__ import annotations

from typing import Protocol


class RuntimeFlags(Protocol):
    _has_runtime_expressions: bool
    _items: list[int]

    def _reset(self) -> None: ...
"#;

const PARSER: &str = r#"from __future__ import annotations


class Parser:
    def __init__(self) -> None:
        self._has_runtime_expressions = False
        self._graph_builder: object = object()
        self._items: list[int] = []
        self._other = 1

    def _reset(self) -> None:
        self._items = []

    def _build(self) -> object:
        return self._graph_builder
"#;

const RENDER: &str = r#"from __future__ import annotations

from typing import Protocol

from pkg.parser._flags import RuntimeFlags
from pkg.parser.base import Parser


class RenderHost(RuntimeFlags, Protocol):
    _graph_builder: object

    def _build(self) -> object: ...


def assign(parser: RenderHost) -> object:
    return parser._graph_builder


def flagged(parser: RenderHost) -> bool:
    return parser._has_runtime_expressions


def mark(parser: RenderHost) -> None:
    parser._has_runtime_expressions = True
    parser._items.append(1)


def build(parser: RenderHost) -> object:
    parser._reset()
    return parser._build()


def _set(parser: RenderHost) -> None:
    parser._graph_builder = None


def run(parser: RenderHost) -> None:
    _set(parser)


def undeclared(parser: RenderHost) -> object:
    return parser._other


def concrete(parser: Parser) -> object:
    return parser._graph_builder


def bad_read(flags: RuntimeFlags) -> bool:
    return flags._has_runtime_expressions


def bad_write(flags: RuntimeFlags) -> None:
    flags._has_runtime_expressions = True
"#;

fn host_project(name: &str, keys: &str) -> Project {
    let contract = |section: &str, who: &str| {
        format!(
            "[[tool.heki.{section}]]\nname = \"{section}\"\ntargets = [\"pkg.parser.base.Parser._*\", \"pkg.parser._flags.RuntimeFlags._*\"]\nforbidden-{who} = [\"pkg.parser._render\"]\n{keys}\n"
        )
    };
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        &format!(
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT201\", \"MUT203\", \"MUT204\"]\n\n{}{}{}",
            contract("read-owners", "readers"),
            contract("write-owners", "writers"),
            contract("call-owners", "callers"),
        ),
    )
    .write("pkg/__init__.py", "")
    .write("pkg/parser/__init__.py", "")
    .write("pkg/parser/_flags.py", FLAGS)
    .write("pkg/parser/base.py", PARSER)
    .write("pkg/parser/_render.py", RENDER);
    p
}

#[test]
fn allowed_protocols_allow_the_accesses_through_a_named_protocol_declaring_the_member() {
    let at = |line: u64, code: &str, func: &str, target: &str| {
        (line, code.to_owned(), func.to_owned(), target.to_owned())
    };
    // `RenderHost` matches `*Host` and declares `_graph_builder` and `_build`, and inherits
    // `_has_runtime_expressions`, `_items`, and `_reset` from `RuntimeFlags`: reading, writing
    // (also inside a container, and through a private helper), and calling them through it is
    // allowed. `_other` is no member of the protocol, `concrete` reads through the class, and
    // `RuntimeFlags` is not named. An access matching both targets of a contract is reported
    // once, under the target configured first.
    let kept = || {
        vec![
            at(42, "MUT203", "undeclared", "pkg.parser.base.Parser._other"),
            at(
                46,
                "MUT203",
                "concrete",
                "pkg.parser.base.Parser._graph_builder",
            ),
            at(
                50,
                "MUT203",
                "bad_read",
                "pkg.parser._flags.RuntimeFlags._has_runtime_expressions",
            ),
            at(
                54,
                "MUT201",
                "bad_write",
                "pkg.parser.base.Parser._has_runtime_expressions",
            ),
        ]
    };
    let lexical = host_project(
        "allowed_protocols_lexical",
        "attribution = \"lexical\"\nallowed-protocols = [\"*Host\"]\n",
    );
    assert_eq!(named(&lexical), kept());
    // By the call graph, `Parser._reset` hands its write of its own `self` to the function
    // calling it through the protocol: that object is no value typed with the protocol there.
    let call_graph = host_project(
        "allowed_protocols_call_graph",
        "allowed-protocols = [\"*Host\"]\n",
    );
    let mut expected = kept();
    expected.insert(
        0,
        at(29, "MUT201", "build", "pkg.parser.base.Parser._items"),
    );
    assert_eq!(named(&call_graph), expected);
    // Without the key, every access through the protocol is reported, once per access.
    let without = named(&host_project(
        "allowed_protocols_unset",
        "attribution = \"lexical\"\n",
    ));
    assert_eq!(without.len(), 12, "{without:#?}");
    assert!(
        without.iter().any(
            |(line, code, func, _)| (*line, code.as_str(), func.as_str()) == (34, "MUT201", "_set")
        ),
        "{without:#?}"
    );
}

#[test]
fn allowed_protocols_name_classes_by_pattern_and_a_bad_glob_is_a_configuration_error() {
    // A pattern naming only the base protocol names its subprotocol too, as a class pattern
    // names its subclasses: `RenderHost` derives from `RuntimeFlags`.
    let base = host_project(
        "allowed_protocols_base",
        "attribution = \"lexical\"\nallowed-protocols = [\"RuntimeFlags\"]\n",
    );
    let found = named(&base);
    assert_eq!(
        found
            .iter()
            .map(|(_, _, func, _)| func.as_str())
            .collect::<Vec<_>>(),
        vec!["undeclared", "concrete"],
        "{found:#?}"
    );
    // A table leaving `RenderHost` out with `exclude` names `RuntimeFlags` alone: the accesses
    // through `RuntimeFlags` are allowed, those through `RenderHost` judged.
    let exact = host_project(
        "allowed_protocols_base_exact",
        "attribution = \"lexical\"\nallowed-protocols = [{ names = [\"RuntimeFlags\"], exclude = [\"pkg.parser._render.RenderHost\"] }]\n",
    );
    let found = named(&exact);
    assert_eq!(
        found
            .iter()
            .map(|(_, _, func, _)| func.as_str())
            .collect::<Vec<_>>(),
        vec![
            "assign",
            "flagged",
            "mark",
            "mark",
            "mark",
            "build",
            "build",
            "_set",
            "undeclared",
            "concrete"
        ],
        "{found:#?}"
    );
    let bad = host_project(
        "allowed_protocols_bad_glob",
        "allowed-protocols = [\"[Host\"]\n",
    );
    let (code, stdout, stderr) = bad.check(&[]);
    assert_eq!(code, 2, "{stdout}{stderr}");
    assert!(stderr.contains("allowed-protocols"), "{stderr}");
}

/// Each contract kind reads its own `allowed-protocols`, so a bad pattern in any one of them is a
/// configuration error naming that contract's key.
#[test]
fn a_bad_allowed_protocols_pattern_is_a_configuration_error_in_each_contract_kind() {
    for (section, who, rule) in [
        ("read-owners", "readers", "MUT203"),
        ("write-owners", "writers", "MUT201"),
        ("call-owners", "callers", "MUT204"),
    ] {
        let p = Project::new(&format!("allowed_protocols_bad_glob_{rule}"));
        p.write(
            "pyproject.toml",
            &format!(
                "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"{rule}\"]\n\n[[tool.heki.{section}]]\nname = \"c\"\ntargets = [\"pkg.parser.base.Parser._*\"]\nforbidden-{who} = [\"pkg.parser._render\"]\nallowed-protocols = [\"[Host\"]\n"
            ),
        )
        .write("pkg/__init__.py", "")
        .write("pkg/parser/__init__.py", "")
        .write("pkg/parser/_flags.py", FLAGS)
        .write("pkg/parser/base.py", PARSER)
        .write("pkg/parser/_render.py", RENDER);
        let (code, stdout, stderr) = p.check(&[]);
        assert_eq!(code, 2, "{section}: {stdout}{stderr}");
        assert!(
            stderr.contains(&format!("{section}.allowed-protocols")),
            "{section}: {stderr}"
        );
    }
}

#[test]
fn allowed_protocols_leave_the_accesses_through_a_protocol_the_key_does_not_name() {
    let p = Project::new("allowed_protocols_repro");
    let contract = |section: &str, who: &str| {
        format!(
            "[[tool.heki.{section}]]\nname = \"host-private\"\ntargets = [\"pkg.parser.base.Parser._*\", \"pkg.parser._flags.RuntimeFlags._*\"]\nforbidden-{who} = [\"pkg.parser._render\"]\nattribution = \"lexical\"\nallowed-protocols = [\"*Host\"]\n\n"
        )
    };
    p.write(
        "pyproject.toml",
        &format!(
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT201\", \"MUT203\"]\n\n{}{}",
            contract("read-owners", "readers"),
            contract("write-owners", "writers"),
        ),
    )
    .write("pkg/__init__.py", "")
    .write("pkg/parser/__init__.py", "")
    .write(
        "pkg/parser/_flags.py",
        "from __future__ import annotations\n\nfrom typing import Protocol\n\n\nclass RuntimeFlags(Protocol):\n    _has_runtime_expressions: bool\n",
    )
    .write(
        "pkg/parser/base.py",
        "from __future__ import annotations\n\n\nclass Parser:\n    def __init__(self) -> None:\n        self._has_runtime_expressions = False\n        self._graph_builder: object = object()\n",
    )
    .write(
        "pkg/parser/_render.py",
        r#"from __future__ import annotations

from typing import Protocol

from pkg.parser._flags import RuntimeFlags


class RenderHost(RuntimeFlags, Protocol):
    _graph_builder: object


def assign(parser: RenderHost) -> object:
    return parser._graph_builder


def flagged(parser: RenderHost) -> bool:
    return parser._has_runtime_expressions


def mark(parser: RenderHost) -> None:
    parser._has_runtime_expressions = True


def bad_read(flags: RuntimeFlags) -> bool:
    return flags._has_runtime_expressions


def bad_write(flags: RuntimeFlags) -> None:
    flags._has_runtime_expressions = True
"#,
    );
    let at = |line: u64, code: &str, func: &str, target: &str| {
        (line, code.to_owned(), func.to_owned(), target.to_owned())
    };
    // The write through `RuntimeFlags` is one of the protocol's member and of the attribute of
    // `Parser`, which implements it: two targets of the contract, one report under the target
    // configured first, naming the other.
    assert_eq!(
        named(&p),
        vec![
            at(
                25,
                "MUT203",
                "bad_read",
                "pkg.parser._flags.RuntimeFlags._has_runtime_expressions"
            ),
            at(
                29,
                "MUT201",
                "bad_write",
                "pkg.parser.base.Parser._has_runtime_expressions"
            ),
        ]
    );
    let (_, stdout, _) = p.check(&["--output-format", "concise"]);
    assert!(
        stdout.contains(
            "`bad_write` writes `pkg.parser.base.Parser._has_runtime_expressions` (by attribute) inside the forbidden writers of `host-private` (also `pkg.parser._flags.RuntimeFlags._has_runtime_expressions`)"
        ),
        "{stdout}"
    );
}

/// A reference handing on a method through a protocol-typed value (`references`) keeps no
/// declaration of the protocol: `allowed-protocols` allows it by the receiver's protocol and the
/// method it names.
#[test]
fn allowed_protocols_allow_the_references_through_a_named_protocol() {
    let run = |keys: &str| {
        let p = Project::new(&format!("allowed_protocols_references_{}", keys.len()));
        p.write(
            "pyproject.toml",
            &format!(
                "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT204\"]\n\n[[tool.heki.call-owners]]\nname = \"c\"\ntargets = [\"pkg.host.Concrete._*\"]\nforbidden-callers = [\"pkg.use\"]\nreferences = \"all\"\n{keys}"
            ),
        )
        .write("pkg/__init__.py", "")
        .write(
            "pkg/host.py",
            "from typing import Protocol\n\n\nclass Host(Protocol):\n    def _helper(self) -> int: ...\n\n\nclass Port(Protocol):\n    def _helper(self) -> int: ...\n\n\nclass Concrete:\n    def _helper(self) -> int:\n        return 1\n",
        )
        .write(
            "pkg/use.py",
            "from pkg.host import Host, Port\n\n\ndef hand(h: Host) -> object:\n    return h._helper\n\n\ndef other(p: Port) -> object:\n    return p._helper\n",
        );
        named(&p)
    };
    let at = |line: u64, func: &str| {
        (
            line,
            "MUT204".to_owned(),
            func.to_owned(),
            "pkg.host.Concrete._helper".to_owned(),
        )
    };
    assert_eq!(run(""), vec![at(5, "hand"), at(9, "other")]);
    assert_eq!(
        run("allowed-protocols = [\"Host\"]\n"),
        vec![at(9, "other")]
    );
}

const SUBPROTOCOL_PARSER: &str = r#"from __future__ import annotations


class Parser:
    def __init__(self) -> None:
        self._has_runtime_expressions = False
        self._graph_builder: object = object()

    def _build(self) -> object:
        return self._graph_builder
"#;

const SUBPROTOCOL_SHARED: &str = r#"from __future__ import annotations

from typing import Protocol


class GraphBuilderHost(Protocol):
    _graph_builder: object

    def _build(self) -> object: ...


class RuntimeExpressionFlags(GraphBuilderHost, Protocol):
    _has_runtime_expressions: bool


class RenderHost(RuntimeExpressionFlags, Protocol):
    pass


def builder(host: GraphBuilderHost) -> object:
    return host._graph_builder


def build(host: GraphBuilderHost) -> object:
    return host._build()


def builder_through_flags(host: RuntimeExpressionFlags) -> object:
    return host._graph_builder


def build_through_flags(host: RuntimeExpressionFlags) -> object:
    return host._build()


def register_runtime_expression(host: RuntimeExpressionFlags) -> None:
    host._has_runtime_expressions = True


def runtime_expressions(host: RuntimeExpressionFlags) -> bool:
    return host._has_runtime_expressions


def render_flag(host: RenderHost) -> bool:
    return host._has_runtime_expressions
"#;

/// A project of the host rule's shape: the private members of every class of `pkg.parser` are
/// targets inside `pkg.parser._shared`, and the accesses through the protocols `allowed` (the
/// value of `allowed-protocols` in each contract) selects are allowed.
fn subprotocol_project(name: &str, allowed: &str) -> Project {
    let contract = |section: &str, who: &str| {
        format!(
            "[[tool.heki.{section}]]\nname = \"{section}\"\ntargets = [\"pkg.parser.*._*\"]\nforbidden-{who} = [\"pkg.parser._shared\"]\nattribution = \"lexical\"\nallowed-protocols = {allowed}\n\n"
        )
    };
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        &format!(
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT201\", \"MUT203\", \"MUT204\"]\n\n{}{}{}",
            contract("read-owners", "readers"),
            contract("write-owners", "writers"),
            contract("call-owners", "callers"),
        ),
    )
    .write("pkg/__init__.py", "")
    .write("pkg/parser/__init__.py", "")
    .write("pkg/parser/base.py", SUBPROTOCOL_PARSER)
    .write("pkg/parser/_shared.py", SUBPROTOCOL_SHARED);
    p
}

/// An `allowed-protocols` pattern names the subprotocols of the protocols it matches, unless a
/// table leaves one out with `exclude`: then the accesses through `RuntimeExpressionFlags`, a
/// protocol deriving from `GraphBuilderHost`, stay judged, also of the members it inherits from
/// it, and so do those through `RenderHost`, which derives from the excluded protocol, while
/// those through `GraphBuilderHost` stay allowed. Each contract kind reads the key.
#[test]
fn an_allowed_protocols_table_leaves_out_the_subprotocols_its_exclude_names() {
    let at = |line: u64, code: &str, func: &str, target: &str| {
        (line, code.to_owned(), func.to_owned(), target.to_owned())
    };
    let flags = "pkg.parser._shared.RuntimeExpressionFlags";
    assert_eq!(
        named(&subprotocol_project("subprotocols_named", "[\"*Host\"]")),
        vec![]
    );
    assert_eq!(
        named(&subprotocol_project(
            "subprotocols_excluded",
            &format!("[{{ names = [\"*Host\"], exclude = [\"{flags}\"] }}]")
        )),
        vec![
            at(
                29,
                "MUT203",
                "builder_through_flags",
                &format!("{flags}._graph_builder")
            ),
            at(
                33,
                "MUT204",
                "build_through_flags",
                "pkg.parser._shared.GraphBuilderHost._build"
            ),
            at(
                37,
                "MUT201",
                "register_runtime_expression",
                &format!("{flags}._has_runtime_expressions")
            ),
            at(
                41,
                "MUT203",
                "runtime_expressions",
                &format!("{flags}._has_runtime_expressions")
            ),
            at(
                45,
                "MUT203",
                "render_flag",
                "pkg.parser._shared.RenderHost._has_runtime_expressions"
            ),
        ]
    );
}

const KEYWORDS_BASE: &str = r#"class Parser:
    _kind: str = ""

    @classmethod
    def _items_constraints(cls, obj: dict) -> dict:
        return obj

    @classmethod
    def _other(cls, obj: dict) -> dict:
        return obj

    def _instance_helper(self, obj: dict) -> dict:
        return obj
"#;

const KEYWORDS: &str = r#"from typing import Optional, Protocol

from pkg.parser.base import Parser


class KeywordsHost(Protocol):
    _kind: str

    @classmethod
    def _items_constraints(cls, obj: dict) -> dict: ...

    def _instance_helper(self, obj: dict) -> dict: ...


class OtherShape(Protocol):
    @classmethod
    def _items_constraints(cls, obj: dict) -> dict: ...


def through_class_object(cls: type[KeywordsHost], obj: dict) -> dict:
    return cls._items_constraints(obj)


def through_optional(cls: Optional[type[KeywordsHost]], obj: dict) -> dict:
    assert cls is not None
    return cls._items_constraints(obj)


def through_instance(host: KeywordsHost, obj: dict) -> dict:
    return host._instance_helper(obj)


def through_the_class(obj: dict) -> dict:
    return Parser._items_constraints(obj)


def protocol_not_allowed(cls: type[OtherShape], obj: dict) -> dict:
    return cls._items_constraints(obj)


def member_not_declared(cls: type[KeywordsHost], obj: dict) -> dict:
    return cls._other(obj)


def through_local(make, obj: dict) -> dict:
    cls: type[KeywordsHost] = make()
    return cls._items_constraints(obj)


class Holder:
    host: type[KeywordsHost]

    def through_attribute(self, obj: dict) -> dict:
        return self.host._items_constraints(obj)


def reads_through_class_object(cls: type[KeywordsHost]) -> str:
    return cls._kind


def writes_through_class_object(cls: type[KeywordsHost]) -> None:
    cls._kind = "x"


from pkg.parser.hosts import Schemas, SchemaT


def through_a_bound_class_object(cls: type[SchemaT], obj: dict) -> dict:
    return cls._items_constraints(obj)


def through_an_aliased_class_object(cls: type[Schemas], obj: dict) -> dict:
    return cls._items_constraints(obj)
"#;

/// A protocol of another module, which `KEYWORDS` names through a bound type variable and a type
/// alias.
const HOSTS: &str = r#"from typing import Protocol, TypeVar


class SchemaHost(Protocol):
    @classmethod
    def _items_constraints(cls, obj: dict) -> dict: ...


SchemaT = TypeVar("SchemaT", bound=SchemaHost)
type Schemas = SchemaHost
"#;

/// The three owner contracts on `Parser._*`, strict, judging the code where it is written, with
/// `allowed-protocols` set to `allowed`.
fn class_object_project(name: &str, allowed: &str) -> Project {
    let contract = |section: &str, who: &str| {
        format!(
            "[[tool.heki.{section}]]\nname = \"{section}\"\ntargets = [\"pkg.parser.base.Parser._*\"]\nforbidden-{who} = [\"pkg.parser._keywords\"]\nattribution = \"lexical\"\nallowed-protocols = {allowed}\nunresolved = \"report\"\n\n"
        )
    };
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        &format!(
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT201\", \"MUT203\", \"MUT204\", \"MUT205\", \"MUT206\", \"MUT207\"]\n\n{}{}{}",
            contract("call-owners", "callers"),
            contract("read-owners", "readers"),
            contract("write-owners", "writers"),
        ),
    )
    .write("pkg/__init__.py", "")
    .write("pkg/parser/__init__.py", "")
    .write("pkg/parser/base.py", KEYWORDS_BASE)
    .write("pkg/parser/_keywords.py", KEYWORDS)
    .write("pkg/parser/hosts.py", HOSTS);
    p
}

/// A class object typed `type[P]` of a protocol is of a class heki cannot tell (any
/// implementation's), so its accesses are the strict rules' (`MUT205`, `MUT206`, `MUT207`); with
/// `allowed-protocols` naming the protocol, those of a member it declares are allowed as through a
/// value typed `P`: a parameter (also `Optional`), a local, or an attribute annotated so, also
/// with a type variable bound to the protocol or an alias of it in another module. The
/// call through the class itself, through a protocol the key does not name, and of a member the
/// protocol does not declare stay reported.
#[test]
fn allowed_protocols_allow_the_accesses_through_a_class_object_of_a_named_protocol() {
    let at = |line: u64, code: &str, func: &str, target: &str| {
        (line, code.to_owned(), func.to_owned(), target.to_owned())
    };
    let kept = || {
        vec![
            at(
                34,
                "MUT204",
                "through_the_class",
                "pkg.parser.base.Parser._items_constraints",
            ),
            at(38, "MUT207", "protocol_not_allowed", "_items_constraints"),
            at(42, "MUT207", "member_not_declared", "_other"),
        ]
    };
    let allowed = class_object_project("class_object_allowed", "[\"*Host\"]");
    assert_eq!(named(&allowed), kept());
    let mut without = kept();
    without.extend([
        at(21, "MUT207", "through_class_object", "_items_constraints"),
        // `Parser` is the one class implementing `KeywordsHost`: the call through an instance
        // typed with it calls a target, named by the protocol's declaration.
        at(
            30,
            "MUT204",
            "through_instance",
            "pkg.parser._keywords.KeywordsHost._instance_helper",
        ),
        at(26, "MUT207", "through_optional", "_items_constraints"),
        at(47, "MUT207", "through_local", "_items_constraints"),
        at(
            54,
            "MUT207",
            "Holder.through_attribute",
            "_items_constraints",
        ),
        at(58, "MUT206", "reads_through_class_object", "_kind"),
        at(62, "MUT205", "writes_through_class_object", "_kind"),
        at(
            69,
            "MUT207",
            "through_a_bound_class_object",
            "_items_constraints",
        ),
        at(
            73,
            "MUT207",
            "through_an_aliased_class_object",
            "_items_constraints",
        ),
    ]);
    without.sort();
    assert_eq!(
        named(&class_object_project("class_object_unset", "[]")),
        without
    );
}

/// The shape datamodel-code-generator reported: a module function taking `cls:
/// type[KeywordsHost]` calls the class method the protocol declares, which is allowed as the call
/// through an instance typed `KeywordsHost` is; the call through the class stays reported.
#[test]
fn a_class_object_of_an_allowed_protocol_calls_its_class_method() {
    let p = Project::new("class_object_repro");
    p.write(
        "pyproject.toml",
        r#"[project]
name = "h1"
version = "0"
requires-python = ">=3.11"

[tool.heki.lint]
select = ["MUT203", "MUT204", "MUT206", "MUT207"]

[[tool.heki.call-owners]]
name = "host-private-call"
targets = ["pkg.parser.base.Parser._*"]
forbidden-callers = ["pkg.parser._keywords"]
attribution = "lexical"
own-receiver = "allow"
allowed-protocols = ["*Host"]
unresolved = "report"
"#,
    )
    .write("pkg/__init__.py", "")
    .write("pkg/parser/__init__.py", "")
    .write(
        "pkg/parser/base.py",
        "class Parser:\n    @classmethod\n    def _items_constraints(cls, obj: dict) -> dict:\n        return obj\n\n    def _instance_helper(self, obj: dict) -> dict:\n        return obj\n",
    )
    .write(
        "pkg/parser/_keywords.py",
        r#"from typing import Protocol

from pkg.parser.base import Parser


class KeywordsHost(Protocol):
    @classmethod
    def _items_constraints(cls, obj: dict) -> dict: ...

    def _instance_helper(self, obj: dict) -> dict: ...


def through_class_object(cls: type[KeywordsHost], obj: dict) -> dict:
    return cls._items_constraints(obj)


def through_instance(host: KeywordsHost, obj: dict) -> dict:
    return host._instance_helper(obj)


def through_the_class(obj: dict) -> dict:
    return Parser._items_constraints(obj)
"#,
    );
    assert_eq!(
        named(&p),
        vec![(
            22,
            "MUT204".to_owned(),
            "through_the_class".to_owned(),
            "pkg.parser.base.Parser._items_constraints".to_owned()
        )]
    );
}

/// A parameter typed by a `TypeVar` without a bound, imported from another module, may hold
/// any class, and no protocol: its accesses stay the strict rules' whatever protocols the
/// contract allows.
#[test]
fn a_type_variable_without_a_bound_names_no_protocol() {
    let p = class_object_project("class_object_type_var", "[\"*Host\"]");
    p.write(
        "pkg/parser/types.py",
        "from typing import TypeVar\n\nT = TypeVar(\"T\")\n",
    )
    .write(
        "pkg/parser/_keywords.py",
        "from pkg.parser.types import T\n\n\ndef through_type_var(cls: T, obj: dict) -> dict:\n    return cls._items_constraints(obj)\n",
    );
    assert_eq!(
        named(&p),
        vec![(
            5,
            "MUT207".to_owned(),
            "through_type_var".to_owned(),
            "_items_constraints".to_owned()
        )]
    );
}

const FAMILY_HOST: &str = r#"from typing import Protocol


class Host(Protocol):
    table: dict[str, int]
    size: int

    def build(self) -> None: ...


class Shared(Protocol):
    table: dict[str, int]

    def build(self) -> None: ...


class Lonely(Protocol):
    table: dict[str, int]
    missing: int

    def build(self) -> None: ...


class ChildOnly(Protocol):
    table: dict[str, int]
    depth: int

    def build(self) -> None: ...


class Impl:
    def __init__(self) -> None:
        self.table = {}
        self.size = 0

    def build(self) -> None:
        pass


class Child(Impl):
    def __init__(self) -> None:
        super().__init__()
        self.depth = 1


class Other:
    def __init__(self) -> None:
        self.table = {}

    def build(self) -> None:
        pass
"#;

const FAMILY_USE: &str = r#"from pkg.host import ChildOnly, Host, Lonely, Shared


def one_implementation(h: Host) -> None:
    h.build()
    print(h.table)


def a_subclass_implements(c: ChildOnly) -> None:
    c.build()
    print(c.table)


def another_family_implements_too(s: Shared) -> None:
    s.build()
    print(s.table)


def no_implementation(lonely: Lonely) -> None:
    lonely.build()
    print(lonely.table)
"#;

/// A project of `FAMILY_HOST` and `FAMILY_USE` with `contracts` (TOML tables) selecting `rules`.
fn family_project(name: &str, rules: &str, contracts: &str) -> Project {
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        &format!("[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = {rules}\n\n{contracts}"),
    )
    .write("pkg/__init__.py", "")
    .write("pkg/host.py", FAMILY_HOST)
    .write("pkg/use.py", FAMILY_USE);
    p
}

/// The report lines of the concise output of `p`.
fn concise(p: &Project) -> Vec<String> {
    let (code, stdout, stderr) = p.check(&["--output-format", "concise"]);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    (stdout.lines())
        .filter(|l| l.starts_with("pkg/"))
        .map(str::to_owned)
        .collect()
}

const IMPL_OWNERS: &str = r#"[[tool.heki.call-owners]]
name = "build"
targets = ["pkg.host.Impl.build"]
allowed-callers = ["pkg.host"]

[[tool.heki.read-owners]]
name = "table"
targets = ["pkg.host.Impl.table"]
allowed-readers = ["pkg.host"]
"#;

/// A `Class.attr` read target and a `Class.method` call target cover the accesses through a
/// protocol declaring the member when heki lists the classes implementing it, at least one, and
/// each is the class or a subclass of it. A protocol that a class outside the family implements
/// too, and one no project class implements, are no type of the family's.
#[test]
fn a_target_covers_the_accesses_through_a_protocol_only_its_family_implements() {
    let p = family_project("protocol_family", r#"["MUT203", "MUT204"]"#, IMPL_OWNERS);
    assert_eq!(
        concise(&p),
        vec![
            "pkg/use.py:5:5: MUT204 [error, heuristic] `one_implementation` calls `pkg.host.Impl.build` outside the call owners of `build`",
            "pkg/use.py:6:11: MUT203 [error, heuristic] `one_implementation` reads `pkg.host.Impl.table` (by attribute) outside the read owners of `table`",
            "pkg/use.py:10:5: MUT204 [error, heuristic] `a_subclass_implements` calls `pkg.host.Impl.build` outside the call owners of `build`",
            "pkg/use.py:11:11: MUT203 [error, heuristic] `a_subclass_implements` reads `pkg.host.Impl.table` (by attribute) outside the read owners of `table`",
        ]
    );
    // `allowed-protocols` still allows the accesses through the protocols it names.
    let allowed = IMPL_OWNERS.replace(
        "allowed-readers = [\"pkg.host\"]\n",
        "allowed-readers = [\"pkg.host\"]\nallowed-protocols = [\"pkg.host.Host\"]\n",
    );
    let allowed = allowed.replace(
        "allowed-callers = [\"pkg.host\"]\n",
        "allowed-callers = [\"pkg.host\"]\nallowed-protocols = [\"pkg.host.Host\"]\n",
    );
    p.write(
        "pyproject.toml",
        &format!(
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT203\", \"MUT204\"]\n\n{allowed}"
        ),
    );
    assert_eq!(
        concise(&p),
        vec![
            "pkg/use.py:10:5: MUT204 [error, heuristic] `a_subclass_implements` calls `pkg.host.Impl.build` outside the call owners of `build`",
            "pkg/use.py:11:11: MUT203 [error, heuristic] `a_subclass_implements` reads `pkg.host.Impl.table` (by attribute) outside the read owners of `table`",
        ]
    );
}

/// A target on a class and one on the protocol it alone implements, in one contract: an access
/// through the protocol is one report, named by the target configured first, listing the other.
#[test]
fn a_class_target_and_a_protocol_target_of_one_contract_are_one_report() {
    let owners = |first: &str, second: &str| {
        format!(
            "[[tool.heki.call-owners]]\nname = \"build\"\ntargets = [\"pkg.host.{first}.build\", \"pkg.host.{second}.build\"]\nallowed-callers = [\"pkg.host\"]\n\n[[tool.heki.read-owners]]\nname = \"table\"\ntargets = [\"pkg.host.{first}.table\", \"pkg.host.{second}.table\"]\nallowed-readers = [\"pkg.host\"]\n"
        )
    };
    let p = family_project(
        "protocol_family_both_targets",
        r#"["MUT203", "MUT204"]"#,
        &owners("Impl", "Host"),
    );
    let through_host = |p: &Project| -> Vec<String> {
        (concise(p).into_iter())
            .filter(|l| l.contains("`one_implementation`"))
            .collect()
    };
    assert_eq!(
        through_host(&p),
        vec![
            "pkg/use.py:5:5: MUT204 [error, heuristic] `one_implementation` calls `pkg.host.Impl.build` outside the call owners of `build` (also `pkg.host.Host.build`)",
            "pkg/use.py:6:11: MUT203 [error, heuristic] `one_implementation` reads `pkg.host.Impl.table` (by attribute) outside the read owners of `table` (also `pkg.host.Host.table`)",
        ]
    );
    let p = family_project(
        "protocol_family_both_targets_swapped",
        r#"["MUT203", "MUT204"]"#,
        &owners("Host", "Impl"),
    );
    assert_eq!(
        through_host(&p),
        vec![
            "pkg/use.py:5:5: MUT204 [error, heuristic] `one_implementation` calls `pkg.host.Host.build` outside the call owners of `build` (also `pkg.host.Impl.build`)",
            "pkg/use.py:6:11: MUT203 [error, heuristic] `one_implementation` reads `pkg.host.Host.table` (by attribute) outside the read owners of `table` (also `pkg.host.Impl.table`)",
        ]
    );
}

/// A protocol with more implementations than heki lists is of a class heki cannot tell: an access
/// through it is the strict rules' (`MUT206`, `MUT207`), as before.
#[test]
fn a_protocol_heki_cannot_list_leaves_the_accesses_to_the_strict_rules() {
    let strict = IMPL_OWNERS.replace(
        "allowed-readers = [\"pkg.host\"]\n",
        "allowed-readers = [\"pkg.host\"]\nunresolved = \"report\"\n",
    );
    let strict = strict.replace(
        "allowed-callers = [\"pkg.host\"]\n",
        "allowed-callers = [\"pkg.host\"]\nunresolved = \"report\"\n",
    );
    let p = family_project(
        "protocol_family_unlisted",
        r#"["MUT203", "MUT204", "MUT206", "MUT207"]"#,
        &strict,
    );
    let many: String = (0..8)
        .map(|i| {
            format!(
                "\n\nclass Many{i}:\n    def __init__(self) -> None:\n        self.table = {{}}\n        self.size = {i}\n\n    def build(self) -> None:\n        pass\n"
            )
        })
        .collect();
    p.write("pkg/host.py", &format!("{FAMILY_HOST}{many}"));
    let through_host: Vec<String> = (concise(&p).into_iter())
        .filter(|l| l.contains("`one_implementation`"))
        .collect();
    assert_eq!(
        through_host,
        vec![
            "pkg/use.py:5:5: MUT207 [error, heuristic] `one_implementation` calls `build` on an object of unknown class outside the call owners of `build`: heki cannot tell whether it calls `pkg.host.Impl.build`",
            "pkg/use.py:6:11: MUT206 [error, heuristic] `one_implementation` reads `table` (by attribute) on an object of unknown class outside the read owners of `table`: heki cannot tell whether it reads `pkg.host.Impl.table`",
        ]
    );
}

/// An effect boundary's `forbid-reads` and `forbid-calls` of a class cover the accesses through a
/// protocol only its family implements, and `allow-calls` naming the implementation's method
/// allows the call through the protocol as it allows the call through the class.
#[test]
fn a_boundary_covers_the_accesses_through_a_protocol_only_its_family_implements() {
    let boundary = |allowed: &str| {
        format!(
            "[[tool.heki.effect-boundaries]]\nname = \"no-impl\"\nscopes = [\"pkg.use.*\"]\nforbid-reads = [\"pkg.host.Impl.table\"]\nforbid-calls = [\"pkg.host.Impl.*\"]\n{allowed}"
        )
    };
    let p = family_project("protocol_family_boundary", r#"["EFF201"]"#, &boundary(""));
    let at = |p: &Project| -> Vec<String> {
        (concise(p).into_iter())
            .map(|l| l.split(" [").next().unwrap_or(&l).to_owned())
            .collect()
    };
    assert_eq!(
        at(&p),
        vec![
            "pkg/use.py:5:5: EFF201",
            "pkg/use.py:6:11: EFF201",
            "pkg/use.py:10:5: EFF201",
            "pkg/use.py:11:11: EFF201",
        ]
    );
    p.write(
        "pyproject.toml",
        &format!(
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"EFF201\"]\n\n{}",
            boundary("allow-calls = [\"pkg.host.Impl.build\"]\n")
        ),
    );
    assert_eq!(
        at(&p),
        vec!["pkg/use.py:6:11: EFF201", "pkg/use.py:11:11: EFF201"]
    );
}

/// A call through a protocol only the target's family implements calls the target only when
/// each method it may run is one the target names by its definition: `Impl` runs the `build` of
/// a base outside the family, and only the override in `Sub` is a target's own (an
/// implementation heki does not list, deriving from a library class, may run the base's
/// `build` too). A call through `Impl` runs what `Impl.build` names, and one through the base
/// may run the base's `build` on an instance of the base, which no target names.
#[test]
fn a_call_through_a_protocol_calls_a_target_only_when_each_method_it_runs_is_one() {
    let p = Project::new("protocol_family_inherited_method");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT204\"]\n\n[[tool.heki.call-owners]]\nname = \"build\"\ntargets = [\"pkg.host.Impl.build\"]\nallowed-callers = [\"pkg.host\"]\n",
    )
    .write("pkg/__init__.py", "")
    .write(
        "pkg/host.py",
        "from typing import Protocol\n\n\nclass Host(Protocol):\n    table: dict[str, int]\n\n    def build(self) -> None: ...\n\n\nclass Base:\n    def build(self) -> None:\n        pass\n\n\nclass Impl(Base):\n    def __init__(self) -> None:\n        self.table = {}\n\n\nclass Sub(Impl):\n    def build(self) -> None:\n        pass\n",
    )
    .write(
        "pkg/use.py",
        "from pkg.host import Base, Host, Impl, Sub\n\n\ndef through_protocol(h: Host) -> None:\n    h.build()\n\n\ndef through_class(i: Impl) -> None:\n    i.build()\n\n\ndef through_subclass(s: Sub) -> None:\n    s.build()\n\n\ndef through_base(b: Base) -> None:\n    b.build()\n",
    );
    assert_eq!(
        concise(&p),
        vec![
            "pkg/use.py:9:5: MUT204 [error, heuristic] `through_class` calls `pkg.host.Impl.build` outside the call owners of `build`",
            "pkg/use.py:13:5: MUT204 [error, heuristic] `through_subclass` calls `pkg.host.Impl.build` outside the call owners of `build`",
        ]
    );
}

const MEMBERS_HOST: &str = r#"from typing import Protocol


class Host(Protocol):
    size: int

    @staticmethod
    def build() -> None: ...

    @classmethod
    def make(cls) -> None: ...

    def run(self) -> None: ...


class Shared(Protocol):
    @staticmethod
    def build() -> None: ...

    @classmethod
    def make(cls) -> None: ...

    def run(self) -> None: ...


class Impl:
    def __init__(self) -> None:
        self.size = 0

    @staticmethod
    def build() -> None:
        pass

    @classmethod
    def make(cls) -> None:
        pass

    def run(self) -> None:
        pass


class Other:
    @staticmethod
    def build() -> None:
        pass

    @classmethod
    def make(cls) -> None:
        pass

    def run(self) -> None:
        pass
"#;

const MEMBERS_USE: &str = r#"from pkg.host import Host, Shared


def static_call(h: Host) -> None:
    h.build()


def class_call(h: Host) -> None:
    h.make()


def instance_call(h: Host) -> None:
    h.run()


def reads(h: Host) -> None:
    print(h.build, h.make)


def shared(s: Shared) -> None:
    s.build()
    s.make()
    s.run()
    print(s.build, s.make)


def handed(h: Host):
    return h.build


def handed_class(h: Host):
    return h.make
"#;

/// A project of `MEMBERS_HOST` and `MEMBERS_USE` with `contracts` (TOML tables) selecting
/// `rules`.
fn members_project(name: &str, rules: &str, contracts: &str) -> Project {
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        &format!("[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = {rules}\n\n{contracts}"),
    )
    .write("pkg/__init__.py", "")
    .write("pkg/host.py", MEMBERS_HOST)
    .write("pkg/use.py", MEMBERS_USE);
    p
}

/// A static or class method a protocol declares, called on a value typed with the protocol, is
/// a call of a target's when the target's family alone implements the protocol, as an instance
/// method is: the receiver tells the protocol, whatever the method binds. Reading the member
/// through the value reads the target too. Through `Shared`, which `Other` implements as well,
/// nothing is a target.
#[test]
fn static_and_class_members_through_a_protocol_only_the_family_implements_are_targets() {
    let owners = r#"[[tool.heki.call-owners]]
name = "members"
targets = ["pkg.host.Impl.build", "pkg.host.Impl.make", "pkg.host.Impl.run"]
allowed-callers = ["pkg.host"]

[[tool.heki.read-owners]]
name = "members"
targets = ["pkg.host.Impl.build", "pkg.host.Impl.make"]
allowed-readers = ["pkg.host"]
"#;
    let p = members_project("protocol_static_members", r#"["MUT203", "MUT204"]"#, owners);
    assert_eq!(
        concise(&p),
        vec![
            "pkg/use.py:5:5: MUT204 [error, heuristic] `static_call` calls `pkg.host.Impl.build` outside the call owners of `members`",
            "pkg/use.py:9:5: MUT204 [error, heuristic] `class_call` calls `pkg.host.Impl.make` outside the call owners of `members`",
            "pkg/use.py:13:5: MUT204 [error, heuristic] `instance_call` calls `pkg.host.Impl.run` outside the call owners of `members`",
            "pkg/use.py:17:11: MUT203 [error, heuristic] `reads` reads `pkg.host.Impl.build` (by attribute) outside the read owners of `members`",
            "pkg/use.py:17:20: MUT203 [error, heuristic] `reads` reads `pkg.host.Impl.make` (by attribute) outside the read owners of `members`",
            "pkg/use.py:28:12: MUT203 [error, heuristic] `handed` reads `pkg.host.Impl.build` (by attribute) outside the read owners of `members`",
            "pkg/use.py:32:12: MUT203 [error, heuristic] `handed_class` reads `pkg.host.Impl.make` (by attribute) outside the read owners of `members`",
        ]
    );
}

/// An effect boundary's `forbid-calls` cover the static and class methods called through a
/// protocol only the targets' family implements, as they cover its instance methods.
#[test]
fn a_boundary_covers_static_and_class_members_through_a_protocol_only_its_family_implements() {
    let boundary = "[[tool.heki.effect-boundaries]]\nname = \"no-impl\"\nscopes = [\"pkg.use.*\"]\nforbid-reads = [\"pkg.host.Impl.build\"]\nforbid-calls = [\"pkg.host.Impl.*\"]\n";
    let p = members_project(
        "protocol_static_members_boundary",
        r#"["EFF201"]"#,
        boundary,
    );
    assert_eq!(
        concise(&p),
        vec![
            "pkg/use.py:5:5: EFF201 [error, heuristic] `static_call` calls `pkg.host.Impl.*`, which effect boundary `no-impl` forbids",
            "pkg/use.py:9:5: EFF201 [error, heuristic] `class_call` calls `pkg.host.Impl.*`, which effect boundary `no-impl` forbids",
            "pkg/use.py:13:5: EFF201 [error, heuristic] `instance_call` calls `pkg.host.Impl.*`, which effect boundary `no-impl` forbids",
            "pkg/use.py:17:11: EFF201 [error, heuristic] `reads` reads `pkg.host.Impl.build` (by attribute), which effect boundary `no-impl` forbids",
            "pkg/use.py:28:12: EFF201 [error, heuristic] `handed` reads `pkg.host.Impl.build` (by attribute), which effect boundary `no-impl` forbids",
        ]
    );
}

/// `allowed-protocols` allows the calls of static and class methods through a protocol it
/// names, and the references handing them on, as it allows an instance method's; naming another
/// protocol allows none of them.
#[test]
fn allowed_protocols_allow_static_and_class_members_through_a_named_protocol() {
    let owners = |allowed: &str| {
        format!(
            "[[tool.heki.call-owners]]\nname = \"members\"\ntargets = [\"pkg.host.Impl.*\"]\nallowed-callers = [\"pkg.host\"]\nreferences = \"calls\"\n{allowed}"
        )
    };
    let reported = vec![
        "pkg/use.py:5:5: MUT204 [error, heuristic] `static_call` calls `pkg.host.Host.build` outside the call owners of `members`",
        "pkg/use.py:9:5: MUT204 [error, heuristic] `class_call` calls `pkg.host.Host.make` outside the call owners of `members`",
        "pkg/use.py:13:5: MUT204 [error, heuristic] `instance_call` calls `pkg.host.Host.run` outside the call owners of `members`",
        "pkg/use.py:28:12: MUT204 [error, heuristic] `handed` hands on `pkg.host.Impl.build` outside the call owners of `members`",
        "pkg/use.py:32:12: MUT204 [error, heuristic] `handed_class` hands on `pkg.host.Impl.make` outside the call owners of `members`",
    ];
    let p = members_project(
        "protocol_static_members_allowed",
        r#"["MUT204"]"#,
        &owners(""),
    );
    assert_eq!(concise(&p), reported);
    let select = |contracts: &str| {
        format!("[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT204\"]\n\n{contracts}")
    };
    p.write(
        "pyproject.toml",
        &select(&owners("allowed-protocols = [\"pkg.host.Shared\"]\n")),
    );
    assert_eq!(concise(&p), reported);
    p.write(
        "pyproject.toml",
        &select(&owners("allowed-protocols = [\"pkg.host.Host\"]\n")),
    );
    assert_eq!(concise(&p), Vec::<String>::new());
}

/// The targets are a generic protocol's own members: with `allowed-protocols` naming the
/// protocol, the calls of its static, class, and instance methods through a value typed with it
/// are allowed alike, and those through a protocol the key does not name stay reported.
#[test]
fn allowed_protocols_allow_static_and_class_members_of_a_generic_protocol() {
    let p = Project::new("protocol_static_members_generic");
    p.write(
        "pyproject.toml",
        r#"[project]
name = "t"

[tool.heki.lint]
select = ["MUT204"]

[[tool.heki.call-owners]]
name = "fields"
targets = ["pkg.m.FieldsHost._*", "pkg.m.Rendering._*"]
forbidden-callers = ["pkg.m"]
allowed-protocols = ["*Host"]
own-receiver = "allow"
"#,
    )
    .write("pkg/__init__.py", "")
    .write(
        "pkg/m.py",
        r#"from typing import Generic, Protocol, TypeVar

_D = TypeVar("_D")


class FieldsHost(Protocol[_D]):
    @staticmethod
    def _needs_extra(data_type: _D) -> bool: ...

    @classmethod
    def _kind(cls, data_type: _D) -> str: ...

    def _renders_none(self, data_type: _D) -> bool: ...


class Rendering(Protocol[_D]):
    @staticmethod
    def _needs_extra(data_type: _D) -> bool: ...

    @classmethod
    def _kind(cls, data_type: _D) -> str: ...

    def _renders_none(self, data_type: _D) -> bool: ...


class Field(Generic[_D]):
    @staticmethod
    def _needs_extra(data_type: _D) -> bool:
        return False

    @classmethod
    def _kind(cls, data_type: _D) -> str:
        return ""

    def _renders_none(self, data_type: _D) -> bool:
        return True


def collect(field: FieldsHost[_D], data_type: _D) -> bool:
    if field._needs_extra(data_type) or field._kind(data_type):
        return False
    return field._renders_none(data_type)


def render(field: Rendering[_D], data_type: _D) -> bool:
    if field._needs_extra(data_type) or field._kind(data_type):
        return False
    return field._renders_none(data_type)
"#,
    );
    assert_eq!(
        concise(&p),
        vec![
            "pkg/m.py:46:8: MUT204 [error, heuristic] `render` calls `pkg.m.Rendering._needs_extra` inside the forbidden callers of `fields`",
            "pkg/m.py:46:41: MUT204 [error, heuristic] `render` calls `pkg.m.Rendering._kind` inside the forbidden callers of `fields`",
            "pkg/m.py:48:12: MUT204 [error, heuristic] `render` calls `pkg.m.Rendering._renders_none` inside the forbidden callers of `fields`",
        ]
    );
}

const TYPE_OF_CONFIG: &str = r#"[project]
name = "t"

[tool.heki.lint]
select = ["MUT203", "MUT204", "MUT206", "MUT207"]

[[tool.heki.call-owners]]
name = "host-private-call"
targets = ["pkg.parser.Parser._[!_]*"]
forbidden-callers = ["pkg.inner.*"]
allowed-protocols = [{ names = ["*Host"], exclude = ["pkg.inner.helpers.ItemsSub"] }]
own-receiver = "allow"
unresolved = "report"

[[tool.heki.read-owners]]
name = "host-private-read"
targets = ["pkg.parser.Parser._[!_]*"]
forbidden-readers = ["pkg.inner.*"]
allowed-protocols = [{ names = ["*Host"], exclude = ["pkg.inner.helpers.ItemsSub"] }]
own-receiver = "allow"
unresolved = "report"
"#;

const TYPE_OF_PARSER: &str = r#"class Parser:
    @staticmethod
    def _first(items: list[int]) -> int:
        return items[0]

    def _count(self) -> int:
        return 0

    @staticmethod
    def _other(items: list[int]) -> int:
        return len(items)
"#;

const TYPE_OF_REMOTE: &str = r#"from typing import Protocol


class RemoteHost(Protocol):
    @staticmethod
    def _first(items: list[int]) -> int: ...

    def _count(self) -> int: ...
"#;

const TYPE_OF_HELPERS: &str = r#"from typing import Protocol

from pkg.inner.hosts import RemoteHost
from pkg.parser import Parser


class ItemsHost(Protocol):
    @staticmethod
    def _first(items: list[int]) -> int: ...

    def _count(self) -> int: ...


class ItemsShape(Protocol):
    @staticmethod
    def _first(items: list[int]) -> int: ...

    def _count(self) -> int: ...


class ItemsSub(ItemsHost, Protocol):
    def _more(self) -> int: ...


class LoneHost(Protocol):
    @staticmethod
    def _first(items: list[int]) -> int: ...

    def _extra(self) -> None: ...


def through_instance(parser: ItemsHost, items: list[int]) -> int:
    return parser._first(items) + parser._count()


def through_class(parser: ItemsHost, items: list[int]) -> int:
    return type(parser)._first(items)


def read_through_class(parser: ItemsHost) -> bool:
    return type(parser)._count is not None


def through_annotated_class(parser: ItemsHost, items: list[int]) -> int:
    cls: type[ItemsHost] = type(parser)
    return cls._first(items)


def through_class_parameter(cls: type[ItemsHost], items: list[int]) -> int:
    return cls._first(items)


def through_copied_class(parser: ItemsHost, items: list[int]) -> int:
    kind = type(parser)
    return kind._first(items)


def through_class_of_another_module(parser: RemoteHost, items: list[int]) -> int:
    return type(parser)._first(items) + int(type(parser)._count is None)


def through_class_of_unlisted(lone: LoneHost, items: list[int]) -> int:
    return type(lone)._first(items)


def not_allowed_protocol(shape: ItemsShape, items: list[int]) -> int:
    return type(shape)._first(items) + int(type(shape)._count is None)


def not_named_subprotocol(sub: ItemsSub, items: list[int]) -> int:
    return type(sub)._first(items)


def not_declared(parser: ItemsHost, items: list[int]) -> int:
    return type(parser)._other(items)


def narrowed_to_the_class(parser: ItemsHost, items: list[int]) -> int:
    if isinstance(parser, Parser):
        return type(parser)._first(items)
    return 0


def rebound_to_the_class(parser: ItemsHost, items: list[int]) -> int:
    kind = type(parser)
    kind = Parser
    return kind._first(items)


def the_class_named(items: list[int]) -> int:
    return Parser._first(items) + int(Parser._count is None)
"#;

/// `type(h)` of a value typed with a protocol `allowed-protocols` names is a class object typed
/// `type[P]`: an access through it of a member the protocol declares is allowed as `h.member`
/// is, whatever class heki ties it to, also through a copy, an annotated local, or a protocol of
/// another module or one no class implements. A protocol the key does not name, a member it
/// does not declare, a value narrowed to the class, and the class itself stay reported.
#[test]
fn type_of_a_value_typed_with_an_allowed_protocol_is_allowed_as_the_value_is() {
    let p = Project::new("protocol-type-of");
    p.write("pyproject.toml", TYPE_OF_CONFIG)
        .write("pkg/__init__.py", "")
        .write("pkg/parser.py", TYPE_OF_PARSER)
        .write("pkg/inner/__init__.py", "")
        .write("pkg/inner/hosts.py", TYPE_OF_REMOTE)
        .write("pkg/inner/helpers.py", TYPE_OF_HELPERS);
    let mut reported: Vec<(String, String)> = named(&p)
        .into_iter()
        .map(|(_, rule, function, _)| (function, rule))
        .collect();
    reported.sort();
    reported.dedup();
    let expected = [
        ("narrowed_to_the_class", "MUT204"),
        ("not_allowed_protocol", "MUT203"),
        ("not_allowed_protocol", "MUT204"),
        ("not_declared", "MUT204"),
        ("not_named_subprotocol", "MUT207"),
        ("rebound_to_the_class", "MUT204"),
        ("the_class_named", "MUT203"),
        ("the_class_named", "MUT204"),
    ];
    let expected: Vec<(String, String)> = (expected.iter())
        .map(|(f, r)| ((*f).to_owned(), (*r).to_owned()))
        .collect();
    assert_eq!(reported, expected);
}

const LIBRARY_BASE_STREAMS: &str = r#"from io import StringIO
from typing import Protocol

from pkg.bases import Base


class Stream(Protocol):
    def flush(self) -> None: ...
    def close(self) -> None: ...
    def write(self, text: str) -> int: ...


class Rewinding(Protocol):
    def flush(self) -> None: ...
    def tell(self) -> int: ...


class Draining(Protocol):
    def flush(self) -> None: ...
    def drain(self) -> None: ...


class Closing(Protocol):
    def flush(self) -> None: ...
    def shut(self) -> None: ...


class Syncing(Protocol):
    def flush(self, *, durable: bool = False) -> None: ...
    def close(self) -> None: ...


class Writer:
    def flush(self, *, durable: bool = False) -> None:
        pass

    def close(self) -> None:
        pass

    def tell(self) -> int:
        return 0

    def write(self, text: str) -> int:
        return len(text)

    def drain(self) -> None:
        pass

    def shut(self) -> None:
        pass


class Buffer(StringIO):
    pass


class Pipe(Base):
    pass


class Failure(Exception):
    def drain(self) -> None:
        pass


class Plain:
    def flush(self) -> None:
        pass

    def shut(self) -> None:
        pass


def owner(w: Writer) -> None:
    w.flush()
"#;

const LIBRARY_BASE_USE: &str = r#"from pkg.streams import Closing, Draining, Rewinding, Stream, Syncing


def through_a_library_base(stream: Stream) -> None:
    stream.flush()


def through_a_project_base_in_another_module(stream: Rewinding) -> None:
    stream.flush()


def a_library_base_without_the_name(stream: Draining) -> None:
    stream.flush()


def through_a_plain_class(stream: Closing) -> None:
    stream.flush()


def a_library_method_without_the_keyword(stream: Syncing) -> None:
    stream.flush(durable=True)
"#;

/// A class implements a protocol also with the members a base outside the project gives its
/// instances, as that base's stubs declare them: `Buffer(io.StringIO)` has `flush`, `close` and
/// `write`, whose stub takes the one position a call through `Stream` passes, and `Pipe` has
/// `flush` and `tell` through a project base in another module deriving from `StringIO`, so a
/// call through `Stream` or `Rewinding` may run them, not only `Writer.flush`, as for a class
/// defining the members itself (`Plain`). `StringIO` has no `drain`, and `Exception` no `flush`:
/// the call through `Draining` is still one of `Writer.flush` alone. Nor does the stub of
/// `StringIO.flush` take the keyword a call through `Syncing` may pass, which only
/// `Writer.flush` binds.
#[test]
fn a_class_implements_a_protocol_with_the_members_a_library_base_gives_it() {
    let p = Project::new("protocol-library-base");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT204\"]\n\n[[tool.heki.call-owners]]\nname = \"writers\"\ntargets = [\"pkg.streams.Writer.flush\"]\nallowed-callers = [\"pkg.streams.owner\"]\n",
    )
    .write("pkg/__init__.py", "")
    .write("pkg/bases.py", "from io import StringIO\n\n\nclass Base(StringIO):\n    pass\n")
    .write("pkg/streams.py", LIBRARY_BASE_STREAMS)
    .write("pkg/use.py", LIBRARY_BASE_USE);
    assert_eq!(
        concise(&p),
        [
            "pkg/use.py:13:5: MUT204 [error, heuristic] `a_library_base_without_the_name` calls `pkg.streams.Writer.flush` outside the call owners of `writers`",
            "pkg/use.py:21:5: MUT204 [error, heuristic] `a_library_method_without_the_keyword` calls `pkg.streams.Writer.flush` outside the call owners of `writers`",
        ]
    );
}

const DECLARED_HOST: &str = r#"from typing import Protocol, TypeVar

T = TypeVar("T", contravariant=True)


class Root(Protocol):
    def _root(self) -> None: ...


class Counter(Root, Protocol):
    def _clear(self) -> None: ...

    def _filled(self) -> list[int]:
        return []

    @staticmethod
    def _static() -> None: ...

    @classmethod
    def _made(cls) -> None: ...

    @property
    def _prop(self) -> int: ...

    async def _wait(self) -> None: ...

    def _key(self, value: int) -> int: ...

    def reset(self) -> None:
        self._clear()


class Box(Protocol[T]):
    def _put(self, value: T) -> None: ...


class Other(Protocol):
    def _clear(self) -> None: ...


class Sized(Protocol):
    def __len__(self) -> int: ...

    def __eq__(self, other: object) -> bool: ...


class Asked(Protocol):
    def _prop(self) -> int: ...
"#;

const DECLARED_USE: &str = r#"from functools import partial
from io import StringIO
from typing import Awaitable, Callable

from pkg.host import Asked, Box, Counter, Other, Root, Sized


def method(c: Counter) -> None:
    c._clear()


def with_a_body(c: Counter) -> None:
    c._filled()


def static(c: Counter) -> None:
    c._static()


def class_method(c: Counter) -> None:
    c._made()


def getter(c: Counter) -> int:
    return c._prop


def getter_by_name(c: Counter) -> None:
    print(getattr(c, "_prop"))


async def awaited(c: Counter) -> None:
    await c._wait()


def inherited(c: Counter) -> None:
    c._root()


def base(r: Root) -> None:
    r._root()


def generic(b: Box[int]) -> None:
    b._put(1)


def optional(c: Counter | None) -> None:
    if c is not None:
        c._clear()


def of_the_class(c: Counter) -> None:
    type(c)._static()


def special(s: Sized) -> int:
    return len(s)


def alias(c: Counter) -> None:
    clear = c._clear
    clear()


def run_by_the_library(c: Counter) -> None:
    sorted([2, 1], key=c._key)


def run_through_partial(c: Counter) -> None:
    sorted([2, 1], key=partial(c._key))


class Holder:
    def __init__(self, host: Counter) -> None:
        self.host = host

    def run(self) -> None:
        self.host._clear()


def either(c: Counter | Other) -> None:
    c._clear()


def handed(c: Counter):
    return c._clear


def not_declared(c: Counter) -> None:
    c._gone()


def beside_a_library_class(c: Counter | StringIO) -> None:
    c._clear()


def now(callback: Callable[[], None]) -> None:
    callback()


def run_by_a_helper(c: Counter) -> None:
    now(c._clear)


def later(callback: Callable[[], Awaitable[None]]) -> Awaitable[None]:
    return callback()


async def awaited_outside_the_helper(c: Counter) -> None:
    await later(c._wait)


def property_of_the_class(c: Counter) -> object:
    return type(c)._prop


def same_class(a: Sized, b: Sized) -> bool:
    return type(a) == type(b)


def property_or_method(c: Counter | Asked) -> object:
    return c._prop
"#;

/// A class implementing every protocol of [`DECLARED_HOST`].
const DECLARED_IMPL: &str = r#"class Impl:
    def _root(self) -> None: ...

    def _clear(self) -> None: ...

    def _filled(self) -> list[int]:
        return [1]

    @staticmethod
    def _static() -> None: ...

    @classmethod
    def _made(cls) -> None: ...

    @property
    def _prop(self) -> int:
        return 1

    async def _wait(self) -> None: ...

    def _key(self, value: int) -> int:
        return value

    def reset(self) -> None: ...

    def _put(self, value: int) -> None: ...

    def __len__(self) -> int:
        return 0

    def __eq__(self, other: object) -> bool:
        return True
"#;

/// The classes of [`DECLARED_HOST`]'s project beside the protocols: none, one with a part of the
/// members, and one with all of them in a test module, which no code outside tests may be handed.
const NO_IMPLEMENTATION: &[(&str, &str, &str)] = &[
    ("none", "pkg/impl.py", "class Impl:\n    pass\n"),
    (
        "partial",
        "pkg/impl.py",
        "class Impl:\n    def _filled(self) -> list[int]: ...\n",
    ),
    ("in_tests", "tests/test_impl.py", DECLARED_IMPL),
];

/// A project of [`DECLARED_HOST`] and [`DECLARED_USE`] with `text` at `path` and the TOML table
/// `contract`.
fn declared_project(name: &str, (path, text): (&str, &str), contract: &str) -> Project {
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        &format!(
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"EFF201\", \"MUT204\", \"MUT207\"]\n\n{contract}"
        ),
    )
    .write("pkg/__init__.py", "")
    .write("pkg/host.py", DECLARED_HOST)
    .write("pkg/use.py", DECLARED_USE)
    .write(path, text);
    p
}

/// `function verb name` of every report of `p` in `pkg/use.py` under `rule`.
fn declared_reports(p: &Project, rule: &str) -> Vec<String> {
    let (code, stdout, stderr) = p.check(&["--output-format", "json"]);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    (diags.iter())
        .filter(|d| d["rule_code"] == rule)
        .filter(|d| d["path"].as_str().unwrap().ends_with("pkg/use.py"))
        .map(|d| {
            let message = d["message"].as_str().unwrap().replace('`', "");
            let cut = [" outside ", " inside ", ", which ", ", so "];
            let end = (cut.iter()).filter_map(|c| message.find(c)).min();
            message[..end.unwrap_or(message.len())].to_owned()
        })
        .collect()
}

/// What [`DECLARED_USE`] calls of the protocols' private methods, as `MUT204` names it when no
/// class outside tests implements them.
const DECLARED_CALLS: &[&str] = &[
    "method calls pkg.host.Counter._clear",
    "with_a_body calls pkg.host.Counter._filled",
    "static calls pkg.host.Counter._static",
    "class_method calls pkg.host.Counter._made",
    "getter calls pkg.host.Counter._prop",
    "getter_by_name calls pkg.host.Counter._prop",
    "awaited calls pkg.host.Counter._wait",
    "inherited calls pkg.host.Root._root",
    "base calls pkg.host.Root._root",
    "generic calls pkg.host.Box._put",
    "optional calls pkg.host.Counter._clear",
    "of_the_class calls pkg.host.Counter._static",
    "special calls pkg.host.Sized.__len__",
    "alias calls pkg.host.Counter._clear",
    "run_by_the_library calls pkg.host.Counter._key",
    "run_through_partial calls pkg.host.Counter._key",
    "Holder.run calls pkg.host.Counter._clear",
    "either calls pkg.host.Counter._clear or pkg.host.Other._clear",
    "handed hands on pkg.host.Counter._clear",
    "beside_a_library_class calls pkg.host.Counter._clear",
    "run_by_a_helper calls pkg.host.Counter._clear",
    "awaited_outside_the_helper hands on pkg.host.Counter._wait",
];

/// A call through a value typed with a protocol is judged by the declaration whether a class
/// implements the protocol, implements a part of it, implements it in a test module, or none
/// does. With an implementation, a call through a union and a method handed on are named by what
/// they may run. A member the protocol does not declare is no call of a target, and neither is
/// a property or an operator of the class object: the property is not read, and the operator is the
/// metaclass's. A read that calls a getter through one protocol of a union and gives a method
/// through the other is a call of neither declaration.
#[test]
fn a_call_through_a_protocol_is_judged_by_its_declaration_without_an_implementation() {
    let contract = "[[tool.heki.call-owners]]\nname = \"private\"\ntargets = [{ modules = [\"pkg.*\"], methods = \"_*\" }]\nforbidden-callers = [\"pkg.use\"]\nreferences = \"calls\"\n";
    for &(name, path, text) in NO_IMPLEMENTATION {
        let name = format!("protocol_declared_{name}");
        let p = declared_project(&name, (path, text), contract);
        assert_eq!(declared_reports(&p, "MUT204"), DECLARED_CALLS, "{name}");
        assert!(declared_reports(&p, "MUT207").is_empty(), "{name}");
    }
    let p = declared_project(
        "protocol_declared_implemented",
        ("pkg/impl.py", DECLARED_IMPL),
        contract,
    );
    let implemented: Vec<&str> = (DECLARED_CALLS.iter().copied())
        .map(|call| match call.split(' ').next() {
            Some("either") => "either calls pkg.impl.Impl._clear",
            Some("beside_a_library_class") => "beside_a_library_class calls pkg.impl.Impl._clear",
            Some("handed") => "handed hands on pkg.impl.Impl._clear",
            Some("awaited_outside_the_helper") => {
                "awaited_outside_the_helper hands on pkg.impl.Impl._wait"
            }
            _ => call,
        })
        .chain([
            "property_of_the_class hands on pkg.impl.Impl._prop",
            "property_or_method calls pkg.impl.Impl._prop",
        ])
        .collect();
    assert_eq!(declared_reports(&p, "MUT204"), implemented);
}

/// `bool(x)` of a union of protocols runs one method of each: the first of `__bool__` and `__len__`
/// the protocol declares. They are the alternatives of one call, so a contract that targets one of
/// them alone does not report it.
#[test]
fn a_special_call_on_a_union_runs_one_declared_method_of_each_protocol() {
    let both = "both calls pkg.host.Truthy.__bool__ or pkg.host.Sized.__len__";
    let one = "one calls pkg.host.Truthy.__bool__";
    let cases: [(&str, &[&str]); 2] = [
        (r#""pkg.host.Truthy.__bool__""#, &[one]),
        (
            r#""pkg.host.Truthy.__bool__", "pkg.host.Sized.__len__""#,
            &[both, one],
        ),
    ];
    for (i, (targets, expected)) in cases.into_iter().enumerate() {
        let p = Project::new(&format!("protocol_declared_union_{i}"));
        p.write(
            "pyproject.toml",
            &format!(
                "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT204\"]\n\n\
                 [[tool.heki.call-owners]]\nname = \"truth\"\ntargets = [{targets}]\n\
                 allowed-callers = [\"pkg.other.*\"]\n"
            ),
        )
        .write("pkg/__init__.py", "")
        .write(
            "pkg/host.py",
            "from typing import Protocol\n\n\nclass Truthy(Protocol):\n    def __bool__(self) -> bool: ...\n\n\n\
             class Sized(Protocol):\n    def __len__(self) -> int: ...\n",
        )
        .write(
            "pkg/use.py",
            "from pkg.host import Sized, Truthy\n\n\ndef both(x: Truthy | Sized) -> bool:\n    return bool(x)\n\n\n\
             def one(x: Truthy) -> bool:\n    return bool(x)\n",
        );
        assert_eq!(declared_reports(&p, "MUT204"), expected, "{targets}");
    }
}

/// The keys of a `call-owners` contract read a call heki knows only by its declaration as they
/// read one an implementation runs: each form of target, the allowed callers, the protocols, the
/// calls through the caller's own receiver, and the modes of `references`.
#[test]
fn the_keys_of_a_contract_judge_a_call_known_by_its_declaration() {
    const CLEAR: &[&str] = &[
        "method",
        "optional",
        "alias",
        "Holder.run",
        "either",
        "handed",
        "beside_a_library_class",
        "run_by_a_helper",
    ];
    let host = "forbidden-callers = [\"pkg.use\"]\nreferences = \"calls\"\n";
    let clear = "targets = [\"pkg.host.*._clear\"]\n";
    let cases: &[(&str, String, &[&str])] = &[
        ("glob", format!("{clear}{host}"), CLEAR),
        // The other protocol of the union declares a method that is no target.
        (
            "declaration",
            format!("targets = [\"pkg.host.Counter._clear\"]\n{host}"),
            &[
                "method",
                "optional",
                "alias",
                "Holder.run",
                "handed",
                "beside_a_library_class",
                "run_by_a_helper",
            ],
        ),
        (
            "base_declaration",
            format!("targets = [\"pkg.host.Root._root\"]\n{host}"),
            &["inherited", "base"],
        ),
        (
            "subclasses",
            format!(
                "targets = [{{ subclasses-of = [\"pkg.host.Root\"], methods = \"_root\" }}]\n{host}"
            ),
            &["inherited", "base"],
        ),
        (
            "implementation",
            format!("targets = [\"pkg.impl.Impl._*\"]\n{host}"),
            &[],
        ),
        (
            "ignored_references",
            format!("{clear}forbidden-callers = [\"pkg.use\"]\nreferences = \"ignore\"\n"),
            &[
                "method",
                "optional",
                "alias",
                "Holder.run",
                "either",
                "beside_a_library_class",
                "run_by_a_helper",
            ],
        ),
        (
            "allowed_callers",
            format!(
                "{clear}allowed-callers = [\"pkg.host\", \"pkg.use.method\", \"pkg.use.Holder.*\"]\nreferences = \"calls\"\n"
            ),
            &[
                "optional",
                "alias",
                "either",
                "handed",
                "beside_a_library_class",
                "run_by_a_helper",
            ],
        ),
        // A union names no one protocol that the key could allow.
        (
            "allowed_protocols",
            format!("{clear}{host}allowed-protocols = [\"pkg.host.Root\"]\n"),
            &["either", "beside_a_library_class"],
        ),
    ];
    for (name, keys, expected) in cases {
        let p = declared_project(
            &format!("protocol_declared_keys_{name}"),
            (
                "pkg/impl.py",
                "class Impl:\n    def _gone(self) -> None: ...\n",
            ),
            &format!(
                "[[tool.heki.call-owners]]\nname = \"private\"\nunused-allowances = \"error\"\n{keys}"
            ),
        );
        let reports = declared_reports(&p, "MUT204");
        let callers: Vec<&str> = (reports.iter())
            .map(|r| r.split(' ').next().unwrap())
            .collect();
        assert_eq!(&callers, expected, "{name}");
        // Every entry of the allowing keys above allows a call.
        let (_, _, stderr) = p.check(&[]);
        assert!(!stderr.contains("allowed no"), "{name}: {stderr}");
    }
}

/// `own-receiver` reads the receiver of a call heki knows only by its declaration: a method with
/// a body of the protocol calls another through its own.
#[test]
fn a_protocol_calling_its_own_declaration_is_judged_by_own_receiver() {
    for (own, expected) in [("allow", false), ("report", true)] {
        let p = declared_project(
            &format!("protocol_declared_own_receiver_{own}"),
            ("pkg/impl.py", "class Impl:\n    pass\n"),
            &format!(
                "[[tool.heki.call-owners]]\nname = \"private\"\ntargets = [\"pkg.host.Counter._clear\"]\nallowed-callers = [\"pkg.use\"]\nown-receiver = \"{own}\"\n"
            ),
        );
        let found = concise(&p);
        assert_eq!(
            found
                .iter()
                .any(|l| l.contains("`Counter.reset` calls `pkg.host.Counter._clear`")),
            expected,
            "{own}: {found:#?}"
        );
    }
}

/// A call `type(c)._m()` that `MUT204` judges by the declaration is no call heki cannot tell for
/// the strict rule of that contract, and stays one for a contract whose target a class behind the
/// protocol could be. A protocol more classes derive from than heki lists keeps `MUT207`, beside
/// the declaration's `MUT204`.
#[test]
fn the_strict_rule_leaves_out_the_calls_judged_by_a_declaration() {
    let strict = |target: &str| {
        format!(
            "[[tool.heki.call-owners]]\nname = \"private\"\ntargets = [\"{target}\"]\nforbidden-callers = [\"pkg.use\"]\nunresolved = \"report\"\n"
        )
    };
    let alone = (
        "pkg/impl.py",
        "class Impl:\n    @staticmethod\n    def _static() -> None: ...\n",
    );
    let of_the_class = |rule: &str, name: &str, target: &str| {
        let p = declared_project(name, alone, &strict(target));
        let found = declared_reports(&p, rule);
        found.iter().any(|r| r.starts_with("of_the_class "))
    };
    for (name, target, declared) in [
        ("protocol_declared_strict", "pkg.host.Counter._static", true),
        (
            "protocol_declared_strict_class",
            "pkg.impl.Impl._static",
            false,
        ),
    ] {
        assert_eq!(of_the_class("MUT204", name, target), declared, "{target}");
        assert_eq!(of_the_class("MUT207", name, target), !declared, "{target}");
    }
    let many: String = (0..9)
        .map(|i| format!("\n\nclass Impl{i}(Counter):\n    pass\n"))
        .collect();
    let p = declared_project(
        "protocol_declared_unlisted",
        (
            "pkg/impl.py",
            &format!("from pkg.host import Counter\n{many}"),
        ),
        &strict("pkg.host.Counter._clear"),
    );
    for rule in ["MUT204", "MUT207"] {
        let found = declared_reports(&p, rule);
        assert!(
            found.iter().any(|r| r.starts_with("method calls ")),
            "{rule}: {found:#?}"
        );
    }
}

/// An effect boundary's `forbid-calls` judges a call heki knows only by its declaration, at any
/// depth, and `allow-calls` naming the declaration allows it. What the call does stays unknown:
/// with `unresolved = "report"` it is still a call heki cannot resolve.
#[test]
fn a_boundary_judges_a_call_known_by_its_declaration() {
    let boundary = |keys: &str| {
        format!(
            "[[tool.heki.effect-boundaries]]\nname = \"calls\"\nscopes = [\"pkg.use.method\", \"pkg.use.handed\", \"pkg.deep.*\"]\nforbid-calls = [\"pkg.host.Counter._clear\"]\n{keys}"
        )
    };
    let at = |name: &str, keys: &str| {
        let p = declared_project(
            name,
            (
                "pkg/deep.py",
                "from pkg.host import Counter\nfrom pkg.use import alias\n\n\ndef deep(c: Counter) -> None:\n    alias(c)\n",
            ),
            &boundary(keys),
        );
        (concise(&p).iter())
            .map(|l| {
                let (place, text) = l.split_once(": EFF201 [error, heuristic] ").unwrap();
                let kind = if text.contains("cannot resolve") {
                    "unknown"
                } else {
                    "calls"
                };
                format!("{} {kind}", place.rsplit_once(':').unwrap().0)
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(
        at("protocol_declared_boundary", ""),
        ["pkg/deep.py:6 calls", "pkg/use.py:9 calls"]
    );
    assert_eq!(
        at(
            "protocol_declared_boundary_references",
            "references = \"calls\"\n"
        ),
        [
            "pkg/deep.py:6 calls",
            "pkg/use.py:9 calls",
            "pkg/use.py:87 calls"
        ]
    );
    assert!(
        at(
            "protocol_declared_boundary_allowed",
            "allow-calls = [\"pkg.host.Counter._clear\"]\n"
        )
        .is_empty()
    );
    assert_eq!(
        at(
            "protocol_declared_boundary_unknown",
            "unresolved = \"report\"\n"
        ),
        [
            "pkg/deep.py:6 calls",
            "pkg/deep.py:6 unknown",
            "pkg/use.py:9 calls",
            "pkg/use.py:9 unknown"
        ]
    );
}

/// The callers a report proposes to call from instead include those whose calls heki knows only by
/// a declaration.
#[test]
fn the_help_names_allowed_callers_of_a_declaration() {
    let p = declared_project(
        "protocol_declared_examples",
        ("pkg/impl.py", "class Impl:\n    pass\n"),
        "[[tool.heki.call-owners]]\nname = \"private\"\ntargets = [\"pkg.host.Counter._clear\"]\nallowed-callers = [\"pkg.host\", \"pkg.use.optional\", \"pkg.use.Holder.*\"]\n",
    );
    let (_, stdout, _) = p.check(&["--output-format", "json"]);
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let help = diags[0]["help"].as_str().unwrap();
    assert!(help.contains("optional"), "{help}");
}

const STORE: &str = r#"from typing import Protocol


class Store(Protocol):
    secret: str

    def purge(self) -> None: ...


class SqlStore:
    def __init__(self) -> None:
        self.secret = "x"

    def purge(self) -> None:
        pass
"#;

const FAKE_STORE: &str = r#"from pkg.host import Store


class FakeStore:
    def __init__(self) -> None:
        self.secret = "y"

    def purge(self) -> None:
        pass


def fake_through_protocol(store: Store) -> None:
    store.purge()
    print(store.secret)
"#;

/// Production code runs without the test modules, so a fake there is no implementation it may
/// hold: the accesses through the protocol are still those of the one production class. Test code
/// may hold either, so its own accesses through the protocol are of no one target.
#[test]
fn a_test_implementer_hides_no_production_access() {
    let owners = IMPL_OWNERS
        .replace("Impl.build", "SqlStore.purge")
        .replace("Impl.table", "SqlStore.secret")
        .replace("\"build\"", "\"purge\"")
        .replace("\"table\"", "\"secret\"");
    let views = "from pkg.host import Store\n\n\ndef view(store: Store) -> None:\n    store.purge()\n    print(store.secret)\n";
    let p = Project::new("protocol_test_implementer");
    let config = |rules: &str, contracts: &str| {
        format!("[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [{rules}]\n\n{contracts}")
    };
    p.write("pyproject.toml", &config("\"MUT203\", \"MUT204\"", &owners))
        .write("pkg/__init__.py", "")
        .write("pkg/host.py", STORE)
        .write("pkg/use.py", views)
        .write("tests/__init__.py", "")
        .write("tests/test_views.py", FAKE_STORE);
    let every_line = |p: &Project| -> Vec<String> {
        let (_, stdout, _) = p.check(&["--output-format", "concise"]);
        (stdout.lines())
            .filter(|l| l.contains(": MUT") || l.contains(": EFF"))
            .map(|l| l.split(" [").next().unwrap().to_owned())
            .collect()
    };
    let production = ["pkg/use.py:5:5: MUT204", "pkg/use.py:6:11: MUT203"];
    assert_eq!(every_line(&p), production);

    // A boundary judges the calls and the reads the same way.
    let boundary = "[[tool.heki.effect-boundaries]]\nname = \"store\"\nscopes = [\"pkg.use.*\", \"tests.*\"]\nforbid-calls = [\"SqlStore.purge\"]\nforbid-reads = [\"SqlStore.secret\"]\n";
    p.write("pyproject.toml", &config("\"EFF201\"", boundary));
    assert_eq!(
        every_line(&p),
        ["pkg/use.py:5:5: EFF201", "pkg/use.py:6:11: EFF201"]
    );

    // Without the fake, the test's accesses are the one implementation's too.
    p.write("pyproject.toml", &config("\"MUT203\", \"MUT204\"", &owners))
        .write(
            "tests/test_views.py",
            &FAKE_STORE.replace("self.secret = \"y\"", "pass"),
        );
    assert_eq!(
        every_line(&p),
        [
            "pkg/use.py:5:5: MUT204",
            "pkg/use.py:6:11: MUT203",
            "tests/test_views.py:13:5: MUT204",
            "tests/test_views.py:14:11: MUT203",
        ]
    );

    // A second implementation in production code shares the protocol.
    p.write(
        "pkg/other.py",
        &FAKE_STORE.replace("FakeStore", "FileStore"),
    )
    .write("tests/test_views.py", FAKE_STORE);
    assert_eq!(every_line(&p), Vec::<String>::new());
}
