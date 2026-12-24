//! Glob targets end to end through the real binary: the last segment of a call target names the
//! function, method, or class (a glob there matches within that name, as the attribute of a
//! `Class.attr` target does), and a report of a glob target names the member it matched.

mod common;

use common::Project;
use serde_json::Value;

const CONFIG: &str = r#"[project]
name = "t"

[tool.heki.lint]
select = ["MUT201", "MUT203", "MUT204", "MUT208"]

[[tool.heki.read-owners]]
name = "host-private"
targets = ["pkg.*._*"]
forbidden-readers = ["pkg.parser._*"]

[[tool.heki.call-owners]]
name = "host-private-calls"
targets = ["pkg.*._*"]
forbidden-callers = ["pkg.parser._*"]

[[tool.heki.write-owners]]
name = "flags"
targets = ["DataType._*", "DataType.name", 'DataType.tags["k"]']
allowed-writers = ["DataType.*"]

[[tool.heki.invalidation]]
name = "revisions"
targets = ["DataType._*"]
invalidators = ["DataType.note"]
allowed-writers = ["DataType.*"]
"#;

const TYPES: &str = r#"from functools import cached_property


class DataType:
    def __init__(self) -> None:
        self._flag = True
        self._mark = 0
        self.name = ""
        self.tags: dict[str, int] = {}

    def _is_container(self) -> bool:
        return self._flag

    @property
    def _texts(self) -> str:
        return ""

    @cached_property
    def _cached(self) -> int:
        return 1

    def note(self) -> None:
        pass


class Other:
    def _pure(self) -> int:
        return 1
"#;

const CONCERN: &str = r#"from pkg.types import DataType, Other


def typed(data_type: DataType) -> bool:
    return data_type._flag


def method_call(data_type: DataType) -> bool:
    return data_type._is_container()


def prop(data_type: DataType) -> str:
    return data_type._texts


def pure_method(other: Other) -> int:
    return other._pure()


def _helper(data_type: DataType) -> bool:
    return data_type._is_container()


def writes(data_type: DataType) -> None:
    _both(data_type)
    data_type.name = "n"


def _both(data_type: DataType) -> None:
    data_type._flag = False
    data_type._mark = 1


def tag(data_type: DataType) -> None:
    data_type.tags["k"] = 1
"#;

fn project(name: &str) -> Project {
    let p = Project::new(name);
    p.write("pyproject.toml", CONFIG)
        .write("pkg/__init__.py", "")
        .write("pkg/parser/__init__.py", "")
        .write("pkg/types.py", TYPES)
        .write("pkg/parser/_concern.py", CONCERN);
    p
}

/// `(line, code, message)` of every diagnostic, in order.
fn reports(p: &Project) -> Vec<(u64, String, String)> {
    let (code, stdout, stderr) = p.check(&["--output-format", "json"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    let diags = common::of_rules(serde_json::from_str(&stdout).unwrap());
    diags
        .iter()
        .map(|d| {
            (
                d["line"].as_u64().unwrap(),
                d["rule_code"].as_str().unwrap().to_owned(),
                d["message"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

#[test]
fn a_glob_call_target_names_members_and_reports_name_what_they_matched() {
    let p = project("glob_targets");
    let found = reports(&p);
    let calls: Vec<(u64, &str)> = found
        .iter()
        .filter(|r| r.1 == "MUT204")
        .map(|r| (r.0, r.2.as_str()))
        .collect();
    // `pkg.*._*` names the private methods and properties of the classes in `pkg` (and the
    // private helper `_both`), not every function of the private module `pkg.parser._concern`:
    // the forbidden callers are no targets, so their calls are reported.
    assert_eq!(
        calls,
        vec![
            (
                9,
                "`method_call` calls `pkg.types.DataType._is_container` inside the forbidden callers of `host-private-calls`"
            ),
            (
                13,
                "`prop` calls `pkg.types.DataType._texts` inside the forbidden callers of `host-private-calls`"
            ),
            (
                17,
                "`pure_method` calls `pkg.types.Other._pure` inside the forbidden callers of `host-private-calls`"
            ),
            (
                25,
                "`writes` calls `pkg.parser._concern._both` inside the forbidden callers of `host-private-calls`"
            ),
        ]
    );
    let message = |line: u64, code: &str| {
        found
            .iter()
            .find(|r| r.0 == line && r.1 == code)
            .unwrap_or_else(|| panic!("no {code} at {line}: {found:#?}"))
            .2
            .clone()
    };
    // Reads name the attribute of the class they read.
    assert_eq!(
        message(5, "MUT203"),
        "`typed` reads `pkg.types.DataType._flag` (by attribute) inside the forbidden readers of `host-private`"
    );
    // One report of a glob target stands for every member a helper writes; it names the first
    // and lists the others. A literal target is named as configured.
    assert_eq!(
        message(25, "MUT201"),
        "`writes` writes `pkg.types.DataType._flag` (by attribute) via `pkg.parser._concern._both` outside the write owners of `flags` (also `pkg.types.DataType._mark`)"
    );
    assert_eq!(
        message(25, "MUT208"),
        "`writes` writes `pkg.types.DataType._flag` (by attribute) via `pkg.parser._concern._both` and returns on some path without calling an invalidator of `revisions` (also `pkg.types.DataType._mark`)"
    );
    assert_eq!(
        message(26, "MUT201"),
        "`writes` writes `DataType.name` (by attribute) outside the write owners of `flags`"
    );
    // The key of an entry target is no glob.
    assert_eq!(
        message(35, "MUT201"),
        "`tag` writes `DataType.tags[\"k\"]` (in place) outside the write owners of `flags`"
    );
}

/// A glob naming a class: a report of a construction names the class constructed.
#[test]
fn a_glob_class_target_names_the_class_constructed() {
    let p = Project::new("glob_class_target");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT204\"]\n\n[[tool.heki.call-owners]]\nname = \"facts\"\ntargets = [\"pkg.*.Final*\"]\nallowed-callers = [\"pkg.facts.*\"]\n",
    )
    .write("pkg/__init__.py", "")
    .write(
        "pkg/facts.py",
        "class FinalFacts:\n    def __init__(self, n: int) -> None:\n        self.n = n\n\n\ndef make() -> FinalFacts:\n    return FinalFacts(1)\n",
    )
    .write(
        "pkg/use.py",
        "from pkg.facts import FinalFacts\n\n\ndef build() -> FinalFacts:\n    return FinalFacts(2)\n",
    );
    assert_eq!(
        reports(&p),
        vec![(
            5,
            "MUT204".to_owned(),
            "`build` constructs `pkg.facts.FinalFacts` outside the call owners of `facts`"
                .to_owned()
        )]
    );
}

/// A glob in the last segment matches the last name only, and the rest of the target what holds
/// it: `pkg.api_*` names `pkg.api_commit` and not `pkg.api_helpers.api_reset`, and `_*` names
/// `pkg.core._guarded` and not `pkg._internal.public`. Those are no targets, so their calls of
/// the targets are reported.
#[test]
fn a_last_segment_glob_names_no_member_of_a_nested_holder() {
    let p = Project::new("glob_last_segment");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT204\"]\n\n[[tool.heki.call-owners]]\nname = \"api\"\ntargets = [\"pkg.api_*\"]\nallowed-callers = [\"pkg.service.*\"]\n\n[[tool.heki.call-owners]]\nname = \"private\"\ntargets = [\"_*\"]\nallowed-callers = [\"pkg.service.*\"]\n",
    )
    .write("pkg/__init__.py", "def api_commit() -> None:\n    pass\n")
    .write(
        "pkg/api_helpers.py",
        "from pkg import api_commit\n\n\ndef api_reset() -> None:\n    api_commit()\n",
    )
    .write("pkg/core.py", "def _guarded() -> None:\n    pass\n")
    .write(
        "pkg/_internal.py",
        "from pkg.core import _guarded\n\n\ndef public() -> None:\n    _guarded()\n",
    );
    assert_eq!(
        reports(&p),
        vec![
            (
                5,
                "MUT204".to_owned(),
                "`public` calls `pkg.core._guarded` outside the call owners of `private`"
                    .to_owned()
            ),
            (
                5,
                "MUT204".to_owned(),
                "`api_reset` calls `pkg.api_commit` outside the call owners of `api`".to_owned()
            ),
        ]
    );
}

const CONTEXTS: &str = r#"from typing import NamedTuple


class Context(NamedTuple):
    module: str


class Parser:
    def _secret(self) -> int:
        return 1


class SubParser(Parser):
    def _sub_only(self) -> int:
        return 2
"#;

const RENDER: &str = r#"from pkg.parser.base import Context, Parser


def typed(ctx: Context) -> Context:
    return ctx._replace(module="m")


def untyped(contexts):
    return [ctx._replace(module="m") for ctx in contexts]


def untyped_api(ctx):
    return ctx._asdict(), ctx._fields


def control(parser: Parser) -> int:
    return parser._secret()


def untyped_defined(parser):
    return parser._secret()


def untyped_subclass_member(parser):
    return parser._sub_only()


def untyped_written_elsewhere(parser):
    return parser._cache


def untyped_unknown_name(parser):
    return parser._nobody_has_this()
"#;

/// Strict `call-owners` and `read-owners` contracts on `(calls, reads)` targets, over a
/// `NamedTuple` and a class with a subclass, one of whose instances another module gives `_cache`.
fn unknown_objects_project(name: &str, (calls, reads): (&str, &str)) -> Project {
    let contract = |section: &str, targets: &str, who: &str| {
        format!(
            "[[tool.heki.{section}]]\nname = \"{section}\"\ntargets = {targets}\nforbidden-{who} = [\"pkg.parser._render\"]\nattribution = \"lexical\"\nunresolved = \"report\"\n\n"
        )
    };
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        &format!(
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT203\", \"MUT204\", \"MUT206\", \"MUT207\"]\n\n{}{}",
            contract("call-owners", calls, "callers"),
            contract("read-owners", reads, "readers"),
        ),
    )
    .write("pkg/__init__.py", "")
    .write("pkg/parser/__init__.py", "")
    .write("pkg/parser/base.py", CONTEXTS)
    .write(
        "pkg/parser/setup.py",
        "from pkg.parser.base import Parser\n\n\ndef attach(parser: Parser) -> None:\n    parser._cache = {}\n",
    )
    .write("pkg/parser/_render.py", RENDER);
    p
}

/// With `unresolved = "report"`, a glob target matches on an object of unknown class only the
/// names a class it names (or a project subclass, or a project base) has from project code: what
/// it defines, and what the code writes on objects typed with it. `_replace`, `_asdict`, and
/// `_fields` of a `NamedTuple` are `tuple`'s API, and a name no class has is no target's. A
/// written-out last name matches by name.
#[test]
fn a_glob_target_matches_on_an_object_of_unknown_class_the_members_its_classes_have() {
    let codes = |found: Vec<(u64, String, String)>| -> Vec<(u64, String)> {
        found
            .into_iter()
            .map(|(line, code, _)| (line, code))
            .collect()
    };
    let globs = "[\"pkg.parser.base.Context._*\", \"pkg.parser.base.Parser._*\"]";
    let globs = unknown_objects_project("unknown_objects_globs", (globs, globs));
    let found = reports(&globs);
    assert_eq!(
        codes(found.clone()),
        vec![
            (17, "MUT204".to_owned()),
            (21, "MUT207".to_owned()),
            (25, "MUT207".to_owned()),
            (29, "MUT206".to_owned()),
        ],
        "{found:#?}"
    );
    // The call matches the target of the class defining `_secret` only.
    assert!(
        found[1]
            .2
            .ends_with("heki cannot tell whether it calls `pkg.parser.base.Parser._*`"),
        "{found:#?}"
    );
    let written = "[\"pkg.parser.base.Context._replace\"]";
    let written = unknown_objects_project("unknown_objects_written", (written, written));
    assert_eq!(codes(reports(&written)), vec![(9, "MUT207".to_owned())]);
    // A glob naming no holder names the members of every project class; one naming module
    // functions names no member of any object.
    let every = ("[\"_*\"]", "[\"pkg.parser.base.Context.module\"]");
    assert_eq!(
        codes(reports(&unknown_objects_project(
            "unknown_objects_every_class",
            every
        ))),
        vec![
            (17, "MUT204".to_owned()),
            (21, "MUT207".to_owned()),
            (25, "MUT207".to_owned()),
        ]
    );
    let functions = (
        "[\"pkg.parser.setup.*\"]",
        "[\"pkg.parser.base.Context.module\"]",
    );
    let functions = unknown_objects_project("unknown_objects_functions", functions);
    let (code, stdout, stderr) = functions.check(&[]);
    assert_eq!(code, 0, "{stdout}{stderr}");
}

/// The shape datamodel-code-generator reported: `Context._*` and `Parser._*`, with an untyped
/// `ctx._replace(...)` (no target class defines `_replace`) and a typed call of a private
/// method of `Parser`.
#[test]
fn a_named_tuple_method_on_an_object_of_unknown_class_is_no_glob_target() {
    let p = Project::new("unknown_objects_repro");
    p.write(
        "pyproject.toml",
        r#"[project]
name = "h2"
version = "0"
requires-python = ">=3.11"

[tool.heki.lint]
select = ["MUT203", "MUT204", "MUT206", "MUT207"]

[[tool.heki.call-owners]]
name = "host-private-call"
targets = ["pkg.parser.base.Context._*", "pkg.parser.base.Parser._*"]
forbidden-callers = ["pkg.parser._render"]
attribution = "lexical"
unresolved = "report"
"#,
    )
    .write("pkg/__init__.py", "")
    .write("pkg/parser/__init__.py", "")
    .write(
        "pkg/parser/base.py",
        "from typing import NamedTuple\n\n\nclass Context(NamedTuple):\n    module: str\n\n\nclass Parser:\n    def _secret(self) -> int:\n        return 1\n",
    )
    .write(
        "pkg/parser/_render.py",
        "from pkg.parser.base import Context, Parser\n\n\ndef typed(ctx: Context) -> Context:\n    return ctx._replace(module=\"m\")\n\n\ndef untyped(contexts):\n    return [ctx._replace(module=\"m\") for ctx in contexts]\n\n\ndef control(parser: Parser) -> int:\n    return parser._secret()\n",
    );
    assert_eq!(
        reports(&p),
        vec![(
            13,
            "MUT204".to_owned(),
            "`control` calls `pkg.parser.base.Parser._secret` inside the forbidden callers of `host-private-call`".to_owned()
        )]
    );
}

/// Hands `untyped_unknown_name` (`pkg/parser/_render.py`) a `Parser`.
const BIND: &str = "from pkg.parser._render import untyped_unknown_name\nfrom pkg.parser.base import Parser\n\n\ndef bind(parser: Parser) -> None:\n    untyped_unknown_name(parser)\n";

/// [`unknown_objects_project`] on `Parser._*`, with a strict `write-owners` contract on the same
/// target forbidding the writes of `pkg/parser/names.py`, and a caller handing
/// `untyped_unknown_name` a `Parser` ([`BIND`]).
fn bound_parser_project(name: &str) -> Project {
    let globs = "[\"pkg.parser.base.Parser._*\"]";
    let p = unknown_objects_project(name, (globs, globs));
    let config = (p.read("pyproject.toml")).replace("\"MUT204\", ", "\"MUT204\", \"MUT205\", ");
    p.write(
        "pyproject.toml",
        &format!(
            "{config}[[tool.heki.write-owners]]\nname = \"write-owners\"\ntargets = {globs}\nforbidden-writers = [\"pkg.parser.names\"]\nunresolved = \"report\"\n"
        ),
    )
    .write("pkg/parser/bind.py", BIND);
    p
}

/// `(line, code)` of every diagnostic, in order.
fn lines(p: &Project) -> Vec<(u64, String)> {
    (reports(p).into_iter())
        .map(|(line, code, _)| (line, code))
        .collect()
}

fn owned(found: &[(u64, &str)]) -> Vec<(u64, String)> {
    (found.iter())
        .map(|(line, code)| (*line, (*code).to_owned()))
        .collect()
}

/// A class whose instances the code gives a name computed at run time may have any member, but
/// on an object of unknown class its glob target matches only the names it has, as for any class:
/// not the `NamedTuple` API, nor `_nobody_has_this`. Only an object a caller binds to an instance
/// of the class (the `Parser` that `bind` hands `untyped_unknown_name`) may hold another name.
/// The writes of names computed at run time stay reported where they are written, on a `Parser`
/// and on an object of unknown class. A computed name the instance has already (a key of another
/// instance's namespace), or one written on an object of unknown class, gives the class no
/// member.
#[test]
fn a_class_given_names_computed_at_run_time_has_other_names_only_on_its_instances() {
    let p = bound_parser_project("unknown_objects_existing_names");
    p.write(
        "pkg/parser/names.py",
        "from pkg.parser.base import Parser\n\n\ndef copy_from(parser: Parser, other: Parser) -> None:\n    for key in vars(other):\n        setattr(parser, key, getattr(other, key))\n\n\ndef attach_anything(obj, name: str) -> None:\n    setattr(obj, name, None)\n",
    );
    assert_eq!(
        lines(&p),
        owned(&[
            (17, "MUT204"),
            (21, "MUT207"),
            (25, "MUT207"),
            (29, "MUT206"),
            (6, "MUT205"),
            (10, "MUT205"),
        ])
    );
    p.write(
        "pkg/parser/names.py",
        "from pkg.parser.base import Parser\n\n\ndef attach_named(parser: Parser, name: str) -> None:\n    setattr(parser, name, None)\n",
    );
    assert_eq!(
        lines(&p),
        owned(&[
            (17, "MUT204"),
            (21, "MUT207"),
            (25, "MUT207"),
            (29, "MUT206"),
            (33, "MUT207"),
            (5, "MUT205"),
        ])
    );
}

/// A `__setstate__` restoring the namespace from its state puts back the attributes an instance
/// had, so it gives its class no member: `_nobody_has_this` is no name of the `Parser` a caller
/// binds. One storing under names computed otherwise may give any member, which that `Parser` may
/// hold. On an object of unknown class the glob target matches the names the class has either way.
/// The restore's own writes are the class's initialization, which `MUT205` does not report.
#[test]
fn a_setstate_restore_gives_its_class_no_member() {
    let p = bound_parser_project("unknown_objects_setstate_restore");
    let with_setstate = |body: &str| {
        CONTEXTS.replace(
            "        return 1\n",
            &format!(
                "        return 1\n\n    def __setstate__(self, state: dict) -> None:\n{body}"
            ),
        )
    };
    let closed = owned(&[
        (17, "MUT204"),
        (21, "MUT207"),
        (25, "MUT207"),
        (29, "MUT206"),
    ]);
    p.write(
        "pkg/parser/base.py",
        &with_setstate("        self.__dict__.update(state)\n"),
    );
    assert_eq!(lines(&p), closed);
    p.write(
        "pkg/parser/base.py",
        &with_setstate("        for name in state:\n            setattr(self, name, None)\n"),
    );
    let open = owned(&[
        (17, "MUT204"),
        (21, "MUT207"),
        (25, "MUT207"),
        (29, "MUT206"),
        (33, "MUT207"),
    ]);
    assert_eq!(lines(&p), open);
    // Project code handing `__setstate__` a state of its own makes the restore add names.
    p.write(
        "pkg/parser/base.py",
        &with_setstate("        self.__dict__.update(state)\n"),
    )
    .write(
        "pkg/parser/names.py",
        "from pkg.parser.base import Parser\n\n\ndef fresh() -> Parser:\n    p = Parser()\n    p.__setstate__({\"_new\": 1})\n    return p\n",
    );
    assert_eq!(lines(&p), open);
}

/// A `__getstate__` returning a dict comprehension of the instance's own values under names heki
/// cannot list, and a `__setstate__` storing each name of the state.
const LISTED_ATTRS: &str = r#"class Live:
    __attrs__ = ["_token"]

    def __init__(self) -> None:
        self._token = 1

    def ping(self) -> int:
        return self._token

    def __getstate__(self):
        return {attr: getattr(self, attr, None) for attr in self.__attrs__}

    def __setstate__(self, state):
        for attr, value in state.items():
            setattr(self, attr, value)
"#;

const LISTED_ATTRS_USE: &str = r#"from pkg.live import Live


def peek(obj) -> object:
    return obj._cookies


def run() -> object:
    return peek(Live())
"#;

/// A comprehension in `__getstate__` reads the instance through a closure cell before Python 3.12
/// and inline from 3.12 on (PEP 709): the state holds the instance's own values at both targets,
/// so the restore gives `Live` no member and `_cookies` is no name of it. One storing values
/// computed otherwise (`getattr` of another object) may give any member at both targets.
#[test]
fn a_getstate_comprehension_gives_the_same_state_at_every_target() {
    let p = Project::new("getstate_comprehension_targets");
    let config = |version: &str| {
        format!(
            "[project]\nname = \"t\"\nrequires-python = \">={version}\"\n\n[tool.heki.lint]\nselect = [\"MUT206\"]\n\n[[tool.heki.read-owners]]\nname = \"live\"\ntargets = [\"pkg.live.Live._*\"]\nforbidden-readers = [\"pkg.c\"]\nattribution = \"lexical\"\nunresolved = \"report\"\n"
        )
    };
    p.write("pkg/__init__.py", "")
        .write("pkg/live.py", LISTED_ATTRS)
        .write("pkg/c.py", LISTED_ATTRS_USE);
    for version in ["3.11", "3.12"] {
        p.write("pyproject.toml", &config(version));
        let (code, stdout, stderr) = p.check(&["--no-cache"]);
        assert_eq!(code, 0, "{version}: {stdout}{stderr}");
    }
    let foreign = LISTED_ATTRS.replace("getattr(self, attr", "getattr(object(), attr");
    p.write("pkg/live.py", &foreign);
    for version in ["3.11", "3.12"] {
        p.write("pyproject.toml", &config(version));
        assert_eq!(lines(&p), owned(&[(5, "MUT206")]), "{version}");
    }
}

/// A class `__init__` gives every keyword it is passed, also `_debug` and `_other`, through
/// `setattr(self, name, value)`.
const OPTIONS: &str = r#"class Options:
    def __init__(self, **values) -> None:
        self._seen = 0
        self.load(values)

    def load(self, values) -> None:
        for name, value in values.items():
            setattr(self, name, value)
"#;

const OPTIONS_USE: &str = r#"from pkg.options import Options


def make() -> Options:
    return Options(_debug=True)


def peek(obj):
    return obj._debug


def run() -> object:
    return peek(make())


def untyped_known(obj):
    return obj._seen


def poke(opts: Options, name: str) -> None:
    setattr(opts, name, 1)


def poke_untyped(obj) -> None:
    obj._debug = False


def poke_other(obj) -> None:
    obj._other = False


def peek_other(obj):
    return obj._other


def forward(obj) -> object:
    return peek_other(obj)


def loaded(raw) -> object:
    return peek_other(raw.options)


def peek_default(obj=None):
    return obj._other


def run_default() -> object:
    return peek_default()


class Plain:
    pass


def run_plain() -> object:
    return peek_other(Plain())


def run_known(raw) -> object:
    return untyped_known(raw.options)
"#;

/// A glob target on a class `__init__` gives names computed at run time matches on an object of
/// unknown class only the names the class has: `_seen`, which `__init__` sets, also handed an
/// object of unknown class (`run_known`). Another name (`_debug`, `_other`) is one only data gives
/// an instance, so a read of it is reported only where a path of project callers binds the object
/// to an instance: the read in `peek`, which `run` hands an `Options`. No other path does: it ends
/// in a function nothing calls (`forward`), or a caller passes an object of unknown class
/// (`loaded`), an instance of another class (`run_plain`), or nothing (`run_default`). A write of
/// such a name is `MUT201`'s at a caller binding an instance, and a name computed at run time
/// written on an `Options` stays reported. A written-out `_other` matches by name on any object.
#[test]
fn a_name_only_data_gives_a_class_is_its_glob_targets_on_an_instance_a_caller_binds() {
    let config = |read: &str| {
        format!(
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT205\", \"MUT206\"]\n\n[[tool.heki.read-owners]]\nname = \"readers\"\ntargets = [\"pkg.options.Options._[!_]*\"{read}]\nallowed-readers = [\"pkg.options.Options.*\"]\nunresolved = \"report\"\n\n[[tool.heki.write-owners]]\nname = \"writers\"\ntargets = [\"pkg.options.Options.*\"]\nallowed-writers = [\"pkg.options.Options.*\"]\nunresolved = \"report\"\n"
        )
    };
    let p = Project::new("unknown_objects_data_names");
    p.write("pyproject.toml", &config(""))
        .write("pkg/__init__.py", "")
        .write("pkg/options.py", OPTIONS)
        .write("pkg/use.py", OPTIONS_USE);
    assert_eq!(
        reports(&p),
        vec![
            (
                9,
                "MUT206".to_owned(),
                "`peek` reads `_debug` (by attribute) on an object of unknown class outside the read owners of `readers`: heki cannot tell whether it reads `pkg.options.Options._[!_]*`".to_owned()
            ),
            (17, "MUT206".to_owned(), "`untyped_known` reads `_seen` (by attribute) on an object of unknown class outside the read owners of `readers`: heki cannot tell whether it reads `pkg.options.Options._[!_]*`".to_owned()),
            (21, "MUT205".to_owned(), "`poke` writes an attribute named at run time (with `setattr`) on `Options` outside the write owners of `writers`: heki cannot tell whether it writes `pkg.options.Options.*`".to_owned()),
        ]
    );
    p.write(
        "pyproject.toml",
        &config(", \"pkg.options.Options._other\""),
    );
    assert_eq!(
        lines(&p),
        owned(&[
            (9, "MUT206"),
            (17, "MUT206"),
            (21, "MUT205"),
            (33, "MUT206"),
            (45, "MUT206"),
        ])
    );
}

const LIVE: &str = r#"from pkg.helpers import setup


class Live:
    def __init__(self) -> None:
        self._token = 1
        setup(self)

    def _refresh(self) -> None:
        self._token += 1
"#;

/// A helper the class hands `self` to: the name it writes is the class's.
const HELPERS: &str = "def setup(obj) -> None:\n    obj._helper_set = 1\n";

/// Writes outside the contracts: a name on an object of unknown class (`_zzz`, a mock's or a
/// fake's field in real code), and one on an object typed `Live` (`_extra`).
const FILL: &str = r#"from pkg.live import Live


def mark(obj) -> None:
    obj._zzz = 1


def extend(live: Live) -> None:
    live._extra = 1
"#;

const USE: &str = r#"def read_unknown_written(obj):
    return obj._zzz


def read_typed_written(obj):
    return obj._extra


def read_declared(obj):
    return obj._token


def call_unknown_written(obj):
    return obj._zzz()


def call_declared(obj):
    obj._refresh()


def write_unknown_written(obj):
    obj._zzz = 2


def write_declared(obj):
    obj._token = 2


def read_helper_set(obj):
    return obj._helper_set
"#;

/// `(path, line, code)` of every diagnostic of a run that reports, in order.
fn placed_codes(p: &Project) -> Vec<(String, u64, String)> {
    let (code, stdout, stderr) = p.check(&["--output-format", "json"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    (diags.iter())
        .map(|d| {
            (
                d["path"].as_str().unwrap().replace('\\', "/"),
                d["line"].as_u64().unwrap(),
                d["rule_code"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

fn placed(found: &[(&str, u64, &str)]) -> Vec<(String, u64, String)> {
    (found.iter())
        .map(|(path, line, code)| ((*path).to_owned(), *line, (*code).to_owned()))
        .collect()
}

/// A glob target matches on an object of unknown class only the names its classes have from
/// project code, in every contract kind: a name written on an object of unknown class gives no
/// class a member, so `obj._zzz` is no access of `Live._*` anywhere, while `_extra`, written on an
/// object typed `Live`, and `_helper_set`, written by a helper `Live` hands itself to, are names
/// of it.
#[test]
fn a_name_written_on_an_object_of_unknown_class_is_no_glob_member() {
    let contract = |section: &str, who: &str| {
        format!(
            "[[tool.heki.{section}]]\nname = \"{section}\"\ntargets = [\"pkg.live.Live._*\"]\nallowed-{who} = [\"pkg.live\"]\nunresolved = \"report\"\n\n"
        )
    };
    let config = format!(
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT205\", \"MUT206\", \"MUT207\"]\n\n{}{}{}",
        contract("write-owners", "writers"),
        contract("read-owners", "readers"),
        contract("call-owners", "callers"),
    );
    let p = Project::new("unknown_objects_written_names");
    p.write("pyproject.toml", &config)
        .write("pkg/__init__.py", "")
        .write("pkg/helpers.py", HELPERS)
        .write("pkg/live.py", LIVE)
        .write("pkg/fill.py", FILL)
        .write("pkg/use.py", USE);
    assert_eq!(
        placed_codes(&p),
        placed(&[
            ("pkg/fill.py", 9, "MUT201"),
            ("pkg/use.py", 6, "MUT206"),
            ("pkg/use.py", 10, "MUT206"),
            ("pkg/use.py", 18, "MUT207"),
            ("pkg/use.py", 26, "MUT205"),
            ("pkg/use.py", 30, "MUT206"),
        ])
    );
}

/// An effect boundary's glob read and write entries match on an object of unknown class only the
/// names their classes have, as an ownership contract's targets do, also once the code gives
/// `Live` names computed at run time.
#[test]
fn a_boundary_glob_entry_matches_on_an_object_of_unknown_class_the_names_its_classes_have() {
    let p = Project::new("unknown_objects_boundary_globs");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"EFF201\"]\n\n[[tool.heki.effect-boundaries]]\nname = \"pure\"\nscopes = [\"pkg.scope\"]\nforbid-reads = [\"pkg.live.Live._*\"]\nforbid-writes = [\"pkg.live.Live._*\"]\nunresolved = \"report\"\n",
    )
    .write("pkg/__init__.py", "")
    .write("pkg/helpers.py", HELPERS)
    .write("pkg/live.py", LIVE)
    .write("pkg/fill.py", FILL)
    .write(
        "pkg/scope.py",
        "def read_unknown_written(obj):\n    return obj._zzz\n\n\ndef read_typed_written(obj):\n    return obj._extra\n\n\ndef write_unknown_written(obj):\n    obj._zzz = 2\n\n\ndef write_declared(obj):\n    obj._token = 2\n",
    );
    let found = placed(&[
        ("pkg/scope.py", 6, "EFF201"),
        ("pkg/scope.py", 14, "EFF201"),
    ]);
    assert_eq!(placed_codes(&p), found);
    p.write(
        "pkg/fill.py",
        &format!(
            "{FILL}\n\ndef load(live: Live, values: dict) -> None:\n    for name, value in values.items():\n        setattr(live, name, value)\n"
        ),
    );
    assert_eq!(placed_codes(&p), found);
}

const SLOT_MODEL: &str = r#"import os

_SLOTS = ("label",)


class Node:
    __slots__ = ("parent",)


class Single:
    __slots__ = "owner"


class Listed:
    __slots__ = ["left", "right"]


class Documented:
    __slots__ = {"weight": "The edge weight."}


class Computed:
    __slots__ = _SLOTS


if os.getenv("TRACK"):
    class Switched:
        tracked = None
else:
    class Switched:
        kind = ""


class Replaced:
    stale = None


class Replaced:
    fresh = None
"#;

const SLOT_USE: &str = r#"from pkg.model import Listed


def link(node, owner):
    node.parent = owner


def own(node, owner):
    node.owner = owner


def attach(node, right):
    node.right = right


def weigh(edge, weight):
    edge.weight = weight


def name(node, label):
    node.label = label


def track(node):
    node.tracked = True


def classify(node, kind):
    node.kind = kind


def refresh(node):
    node.stale = False


def renew(node):
    node.fresh = True


def mark(node):
    node.zzz = 1


def make(owner):
    node = Listed()
    node.left = owner
    return node
"#;

/// A glob target matches on an object of unknown class the slots a class lists in `__slots__`
/// (a string, a tuple, list or set display, the keys of a dict display), each a member of the
/// class whether or not code stores it, and the names of every `class` statement of a class
/// defined under `if` and again under `else`. A statement the module runs on every path replaces
/// the ones before it, a `__slots__` bound to a value heki does not read lists no name, a name no
/// class has is no target's, and a write into an object the function constructs stays allowed.
#[test]
fn a_glob_target_matches_the_slots_and_every_class_statements_names_of_its_classes() {
    let targets = [
        "Node",
        "Single",
        "Listed",
        "Documented",
        "Computed",
        "Switched",
        "Replaced",
    ]
    .map(|c| format!("\"pkg.model.{c}.*\""))
    .join(", ");
    let p = Project::new("unknown_objects_slots_and_statements");
    p.write(
        "pyproject.toml",
        &format!(
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT201\", \"MUT205\"]\n\n[[tool.heki.write-owners]]\nname = \"graph\"\ntargets = [{targets}]\nallowed-writers = [\"pkg.model\"]\nunresolved = \"report\"\n"
        ),
    )
    .write("pkg/__init__.py", "")
    .write("pkg/model.py", SLOT_MODEL)
    .write("pkg/use.py", SLOT_USE);
    assert_eq!(
        placed_codes(&p),
        placed(&[
            ("pkg/use.py", 5, "MUT205"),
            ("pkg/use.py", 9, "MUT205"),
            ("pkg/use.py", 13, "MUT205"),
            ("pkg/use.py", 17, "MUT205"),
            ("pkg/use.py", 25, "MUT205"),
            ("pkg/use.py", 29, "MUT205"),
            ("pkg/use.py", 37, "MUT205"),
        ])
    );
}
