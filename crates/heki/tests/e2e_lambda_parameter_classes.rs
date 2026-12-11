//! `lambda-parameters` tables end to end through the real binary: the classes of the parameters
//! of the lambdas passed to a parameter of a callable, by position (a class, a protocol, or the
//! classes of a module by a pattern), where the callable's annotation gives them none (the type
//! variables of a generic class), and a call through a subscripted class
//! (`PassSpec[Parser, State](...)`) selected like a plain call.

mod common;

use common::Project;
use serde_json::Value;

const HOST: &str = "\
from typing import Protocol


class Options:
    flag = True


class Parser:
    config = Options()
    results: list[int] = []


class HostLike(Protocol):
    config: Options
    results: list[int]
";

const STATE: &str = "\
class State:
    with_import: bool = True
    models: list[int] = []


class Snapshot:
    with_import: bool = False
    models: list[int] = []
";

const PIPELINE: &str = "\
from collections.abc import Callable
from dataclasses import dataclass
from typing import Generic, TypeVar

P = TypeVar(\"P\")
S = TypeVar(\"S\")


@dataclass(frozen=True)
class PassSpec(Generic[P, S]):
    name: str
    run: Callable[[P, S], object]
    when: Callable[[P, S], bool] | None = None
";

const TABLES: &str = "\
from pkg import pipeline
from pkg.host import Parser
from pkg.pipeline import PassSpec
from pkg.state import State


def run_pass(parser: Parser, state: State) -> None:
    return None


PASSES: tuple[PassSpec[Parser, State], ...] = (
    PassSpec(\"option\", run_pass, when=lambda self, _: self.config.flag),
    PassSpec(\"fact\", run_pass, when=lambda self, _: bool(self.results)),
    PassSpec(\"state_option\", run_pass, when=lambda _, state: state.with_import),
    PassSpec(\"state_fact\", run_pass, when=lambda _, state: bool(state.models)),
)
EXPLICIT = (
    PassSpec[Parser, State](\"explicit_option\", run_pass, when=lambda self, _: self.config.flag),
    PassSpec[Parser, State](\"explicit_fact\", run_pass, when=lambda self, _: bool(self.results)),
    pipeline.PassSpec[Parser, State](\"through_module\", run_pass, when=lambda self, _: bool(self.results)),
)
HANDLERS = {\"spec\": PassSpec}
ITEM = HANDLERS[\"spec\"](\"item\", run_pass, when=lambda self, _: bool(self.results))
";

/// The gates of the tables: the lambdas passed to `when` of `PassSpec`.
const SCOPE: &str = "[{ passed-to = \"pkg.pipeline.PassSpec\", parameter = \"when\" }]";

const UNIVERSE: &str = "forbid-reads = [\"pkg.host.Parser.*\", \"pkg.host.HostLike.*\", \"pkg.state.State.*\", \"pkg.state.Snapshot.*\"]\nallow-reads = [\"pkg.host.Parser.config\", \"pkg.host.HostLike.config\", \"pkg.state.State.with_import\", \"pkg.state.Snapshot.with_import\"]\nunresolved = \"report\"\n";

/// A `lambda-parameters` table typing the lambdas passed to `parameter` of `passed_to` with
/// `classes`.
fn typed(passed_to: &str, parameter: &str, classes: &str) -> String {
    format!(
        "\n[[tool.heki.lambda-parameters]]\npassed-to = \"{passed_to}\"\nparameter = \"{parameter}\"\nclasses = {classes}\n"
    )
}

/// The `lambda-parameters` table of the gates, the lambdas passed to `when` of `PassSpec`.
fn gates(classes: &str) -> String {
    typed("pkg.pipeline.PassSpec", "when", classes)
}

fn config(extra: &str) -> String {
    format!(
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"EFF201\"]\n\n[[tool.heki.effect-boundaries]]\nname = \"gate\"\nscopes = {SCOPE}\n{UNIVERSE}{extra}"
    )
}

fn project(name: &str, extra: &str) -> Project {
    let p = Project::new(name);
    p.write("pyproject.toml", &config(extra))
        .write("pkg/__init__.py", "")
        .write("pkg/host.py", HOST)
        .write("pkg/state.py", STATE)
        .write("pkg/pipeline.py", PIPELINE)
        .write("pkg/tables.py", TABLES);
    p
}

/// `(line, target, sites)` of every `EFF201` report, sorted. The lambdas of one module share
/// one key, and a boundary reports a target once per key, at its first site, with the number
/// of sites: a gate selected besides the first one reading a target adds a site.
fn reports(p: &Project) -> Vec<(u64, String, u64)> {
    let (code, stdout, stderr) = p.check(&["--output-format", "json"]);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let mut out: Vec<(u64, String, u64)> = (diags.iter())
        .filter(|d| d["rule_code"] == "EFF201")
        .map(|d| {
            let target = d["target"].as_str().unwrap_or_default().to_owned();
            let sites = d["sites"].as_u64().unwrap_or(1);
            (d["line"].as_u64().unwrap(), target, sites)
        })
        .collect();
    out.sort();
    out
}

fn read(line: u64, target: &str, sites: u64) -> (u64, String, u64) {
    (line, format!("gate:reads:{target}"), sites)
}

/// The issue's tables: the field's `Callable[[P, S], bool]` gives the gates' parameters no
/// class, `lambda-parameters` gives them one by position (the second by a pattern of the classes
/// of `pkg.state`), and the gates of a subscripted class are selected like the others, through
/// its module too: the read of `Parser.results` has three sites (lines 13, 19, 20). A subscript
/// of a dict of classes calls an item and is not selected, or it would be a fourth.
#[test]
fn lambda_parameters_type_the_gates_by_position() {
    let p = project(
        "lambda_parameter_classes_issue",
        &gates("[\"Parser\", \"pkg.state.*\"]"),
    );
    assert_eq!(
        reports(&p),
        vec![
            read(13, "pkg.host.Parser.results", 3),
            read(15, "pkg.state.Snapshot.models", 1),
            read(15, "pkg.state.State.models", 1),
        ]
    );
}

/// A protocol types a parameter as its annotation would: a read through it is judged by the one
/// class implementing it, so the read of a member the boundary does not allow is reported as
/// `Parser`'s (at the three gates reading it, the subscripted ones included), the allowed one is
/// not. `_` leaves the second parameter as it is, so the state gate reading through it cannot
/// tell.
#[test]
fn a_protocol_and_a_position_left_as_it_is() {
    let p = project(
        "lambda_parameter_classes_protocol",
        &gates("[\"pkg.host.HostLike\", \"_\"]"),
    );
    let found = reports(&p);
    assert!(
        found.contains(&read(13, "pkg.host.Parser.results", 3)),
        "{found:?}"
    );
    for line in [12, 18] {
        assert!(!found.iter().any(|(l, _, _)| *l == line), "{found:?}");
    }
    assert!(
        found
            .iter()
            .any(|(l, t, _)| *l == 15 && !t.contains("State.models")),
        "{found:?}"
    );
}

/// The `lambda-parameters` tables of a file `include` lists type lambdas as the main file's do,
/// after them: alone, the included table types the gates by position, and with a table for the
/// same gates in the main file, the main file's wins (a protocol first, the state left as it is,
/// so no gate reads `State.models`).
#[test]
fn lambda_parameters_tables_of_an_included_file() {
    let p = project("lambda_parameter_classes_included", "");
    let main = config("").replace(
        "[tool.heki.lint]",
        "[tool.heki]\ninclude = [\"types.toml\"]\n\n[tool.heki.lint]",
    );
    let included = gates("[\"Parser\", \"pkg.state.*\"]").replace("tool.heki.", "");
    p.write("pyproject.toml", &main)
        .write("types.toml", &included);
    assert_eq!(
        reports(&p),
        vec![
            read(13, "pkg.host.Parser.results", 3),
            read(15, "pkg.state.Snapshot.models", 1),
            read(15, "pkg.state.State.models", 1),
        ]
    );
    let first = gates("[\"pkg.host.HostLike\", \"_\"]");
    p.write("pyproject.toml", &format!("{main}{first}"));
    let found = reports(&p);
    assert!(
        found.contains(&read(13, "pkg.host.Parser.results", 3)),
        "{found:?}"
    );
    assert!(
        !found.iter().any(|(_, t, _)| t.contains("pkg.state.")),
        "{found:?}"
    );
}

/// A `lambda-parameters` table belongs to no contract: with no effect boundary, a `read-owners`
/// contract sees the gates' parameters with its classes, so the read of `Parser.results` through
/// them is `MUT203` on `Parser`, where without the table it is `MUT206`, a read of a class heki
/// cannot tell.
#[test]
fn lambda_parameters_type_the_lambdas_for_read_owners_alone() {
    let p = project("lambda_parameter_classes_read_owners", "");
    let readers = "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT203\", \"MUT206\"]\n\n[[tool.heki.read-owners]]\nname = \"results\"\ntargets = [\"pkg.host.Parser.results\"]\nallowed-readers = [\"pkg.host\"]\nunresolved = \"report\"\n";
    let codes = |p: &Project| {
        let (code, stdout, stderr) = p.check(&["--output-format", "json"]);
        assert!(code == 0 || code == 1, "{stdout}{stderr}");
        let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
        let mut found: Vec<(u64, String)> = (diags.iter())
            .filter(|d| d["path"].as_str().unwrap().ends_with("tables.py"))
            .filter(|d| d["line"].as_u64() == Some(13))
            .map(|d| (13, d["rule_code"].as_str().unwrap().to_owned()))
            .collect();
        found.sort();
        found
    };
    p.write("pyproject.toml", readers);
    assert_eq!(codes(&p), vec![(13, "MUT206".to_owned())]);
    p.write(
        "pyproject.toml",
        &format!("{readers}{}", gates("[\"Parser\"]")),
    );
    assert_eq!(codes(&p), vec![(13, "MUT203".to_owned())]);
}

/// Without `lambda-parameters` the gates of `PASSES` cannot tell the class they read, and a
/// pattern matching more classes than an annotated union holds types nothing either.
#[test]
fn untyped_gates_and_a_pattern_of_too_many_classes_cannot_tell() {
    let many: String = (0..9)
        .map(|i| format!("class C{i}:\n    results: list[int] = []\n\n\n"))
        .collect();
    for (name, extra) in [
        ("lambda_parameter_classes_none", ""),
        ("lambda_parameter_classes_many", &gates("[\"pkg.many.*\"]")),
    ] {
        let p = project(name, extra);
        p.write("pkg/many.py", &many);
        let found = reports(&p);
        assert!(
            found
                .iter()
                .any(|(l, t, _)| *l == 13 && !t.contains("Parser.results")),
            "{found:?}"
        );
    }
}

/// Configuration errors: an entry or a pattern naming no class of the lambdas' module.
#[test]
fn lambda_parameters_configuration_errors() {
    let p = project("lambda_parameter_classes_errors", "");
    let error = |class: &str| {
        format!(
            "`lambda-parameters` class `{class}` for parameter `when` of `pkg.pipeline.PassSpec` names no class in `pkg.tables`"
        )
    };
    for (classes, class) in [
        ("[\"_\", \"Parsr\"]", "Parsr"),
        ("[\"pkg.state.Missing*\"]", "pkg.state.Missing*"),
        ("[\"pkg.nowhere.*\"]", "pkg.nowhere.*"),
    ] {
        p.write("pyproject.toml", &config(&gates(classes)));
        let (code, stdout, stderr) = p.check(&[]);
        assert_eq!(code, 2, "{stdout}{stderr}");
        assert!(stderr.contains(&error(class)), "{stderr}");
    }
    // The error is at the table of the callable it names, not at an earlier table writing the
    // same class for lambdas no module passes.
    let unused = typed("pkg.tables.run_pass", "parser", "[\"_\", \"Parsr\"]");
    let classes = gates("[\"_\", \"Parsr\"]");
    p.write("pyproject.toml", &config(&format!("{unused}{classes}")));
    let (code, stdout, stderr) = p.check(&[]);
    assert_eq!(code, 2, "{stdout}{stderr}");
    assert!(stderr.contains(&error("Parsr")), "{stderr}");
    assert!(stderr.contains("pyproject.toml:22:"), "{stderr}");
}

/// The first `lambda-parameters` table selecting a lambda types it, also when it lists no
/// class: the gates then read as with no table, whatever a later table for them lists.
#[test]
fn the_first_table_selecting_the_lambdas_wins_with_no_classes() {
    let p = project("lambda_parameter_classes_first_empty", "");
    let untyped = reports(&p);
    let tables = format!("{}{}", gates("[]"), gates("[\"Parser\", \"pkg.state.*\"]"));
    p.write("pyproject.toml", &config(&tables));
    assert_eq!(reports(&p), untyped);
}

const SUBSCRIPTED: &str = "\
from collections.abc import Callable
from typing import Generic, TypeVar

from pkg.host import Parser

T = TypeVar(\"T\")


class Other:
    def __init__(self, name: str, when: Callable[[Parser], bool]) -> None:
        self.when = when


class Swapped(Generic[T]):
    def __init__(self, name: str, when: Callable[[T], bool]) -> None:
        self.when = when

    def __class_getitem__(cls, item: object) -> type:
        return Other


class Meta(type):
    def __getitem__(cls, item: object) -> type:
        return Other


class Indexed(metaclass=Meta):
    def __init__(self, name: str, when: Callable[[object], bool]) -> None:
        self.when = when


GATES = (
    Swapped(\"plain\", when=lambda self: bool(self.results)),
    Swapped[Parser](\"swapped\", when=lambda self: bool(self.results)),
    Indexed(\"plain\", when=lambda self: bool(self.results)),
    Indexed[Parser](\"indexed\", when=lambda self: bool(self.results)),
)
";

/// A subscript of a class whose `__class_getitem__` or metaclass `__getitem__` is code of the
/// project may be another class, so a call through it passes its lambdas to no known
/// constructor: only the two plain calls are selected, two sites of one report.
#[test]
fn a_subscript_the_project_defines_selects_nothing() {
    let p = project("lambda_parameter_classes_subscript_override", "");
    let scopes = "[{ passed-to = \"pkg.odd.Swapped\", parameter = \"when\" }, { passed-to = \"pkg.odd.Indexed\", parameter = \"when\" }]";
    let typed = typed("pkg.odd.Swapped", "when", "[\"Parser\"]")
        + &typed("pkg.odd.Indexed", "when", "[\"Parser\"]");
    let config = config(&typed).replace(SCOPE, scopes);
    p.write("pyproject.toml", &config)
        .write("pkg/odd.py", SUBSCRIPTED);
    assert_eq!(reports(&p), vec![read(33, "pkg.host.Parser.results", 2)]);
}

const ANNOTATED: &str = "\
from collections.abc import Callable
from typing import Optional

from pkg.host import Parser


def lists(when: Callable[[list[Parser]], bool]) -> None:
    pass


def optional(when: Callable[[Optional[Parser]], bool]) -> None:
    pass


def dicts(when: Callable[[dict[str, Parser]], bool]) -> None:
    pass


lists(lambda xs: bool(xs[0].results))
optional(lambda p: bool(p.results))
dicts(lambda d: bool(d[\"k\"].results))
";

/// The `Callable` annotation of the parameter a lambda is passed to types the lambda's first
/// parameter as an annotation, its subscripts included, not as a pattern of
/// `lambda-parameters`: the three gates read `Parser.results`, three sites of one report.
#[test]
fn a_parameter_annotation_with_subscripts_types_the_lambda() {
    let p = project("lambda_parameter_classes_held_annotation", "");
    let scopes = "[{ passed-to = \"pkg.gates.lists\", parameter = \"when\" }, { passed-to = \"pkg.gates.optional\", parameter = \"when\" }, { passed-to = \"pkg.gates.dicts\", parameter = \"when\" }]";
    let config = config("").replace(SCOPE, scopes);
    p.write("pyproject.toml", &config)
        .write("pkg/gates.py", ANNOTATED);
    assert_eq!(reports(&p), vec![read(19, "pkg.host.Parser.results", 3)]);
}

const BASES: &str =
    "class Base:\n    def __init__(self) -> None:\n        self.models: list[int] = []\n";

const FILL: &str =
    "from pkg.state import Stored\n\n\ndef fill(s: Stored) -> None:\n    s.models = []\n";

const INHERITED: &str = "

class Finished:
    with_import: bool = False


class Derived(Base):
    pass


class Plain:
    with_import: bool = False


class Child(Plain):
    def __init__(self) -> None:
        self.models = [1]


class Stored:
    with_import: bool = False
";

const DYNAMIC: &str = "

class Proxy:
    def __getattr__(self, name: str) -> object:
        return None


class Restored:
    with_import: bool = False

    def __setstate__(self, state: dict) -> None:
        self.__dict__.update(state)


class Computed:
    with_import: bool = False

    def __setstate__(self, state: dict) -> None:
        for name in state:
            setattr(self, name, None)


class Slotted:
    __slots__ = (\"models\",)
";

const DIAMOND: &str = "

class Bare:
    with_import: bool = False


class Mixin:
    models: list[int] = []


class Mixed(Bare, Mixin):
    pass
";

/// The `pkg.state` pattern with `classes` after `State` and `Snapshot`, every class of the
/// module in the read universe: the targets of the reports of the read of `state.models`
/// (line 15).
fn models_reads(name: &str, classes: &str, universe: &[&str]) -> Vec<String> {
    let p = project(name, &gates("[\"Parser\", \"pkg.state.*\"]"));
    let universe: Vec<String> = (universe.iter())
        .map(|c| format!("\"pkg.state.{c}.*\""))
        .collect();
    let config = config(&gates("[\"Parser\", \"pkg.state.*\"]")).replace(
        "\"pkg.state.State.*\", \"pkg.state.Snapshot.*\"",
        &universe.join(", "),
    );
    p.write("pyproject.toml", &config)
        .write("pkg/bases.py", BASES)
        .write(
            "pkg/state.py",
            &format!("from pkg.bases import Base\n\n\n{STATE}{classes}"),
        );
    // Without `Stored` the store in `fill` is one through a receiver of no class heki knows,
    // which may bind `models` on any class.
    if classes.contains("class Stored") {
        p.write("pkg/fill.py", FILL);
    }
    (reports(&p).into_iter())
        .filter(|(line, _, _)| *line == 15)
        .map(|(_, target, _)| target)
        .collect()
}

/// A read through a parameter the pattern types with every class of the module is one of the
/// classes that may have the name: `Finished` declares no `models`, `Derived` has it from a base
/// in another file, `Plain` from a subclass an object typed with it may be (the pattern's
/// classes hold `Child` through `Plain`), `Stored` from a store in another module.
#[test]
fn a_pattern_typed_read_is_one_of_the_classes_that_may_have_the_name() {
    let found = models_reads(
        "lambda_parameter_classes_inherited",
        INHERITED,
        &[
            "State", "Snapshot", "Finished", "Derived", "Plain", "Child", "Stored",
        ],
    );
    for class in ["State", "Snapshot", "Derived", "Plain", "Stored"] {
        let target = format!("gate:reads:pkg.state.{class}.models");
        assert!(found.contains(&target), "{class}: {found:?}");
    }
    assert!(!found.iter().any(|t| t.contains("Finished")), "{found:?}");
}

/// An object typed with `Bare` may be a `Mixed`, which has `models` from its other base (the
/// pattern's classes hold `Mixed` through `Bare`).
#[test]
fn a_subclass_with_the_name_from_another_base() {
    let found = models_reads(
        "lambda_parameter_classes_diamond",
        DIAMOND,
        &["State", "Snapshot", "Bare", "Mixin", "Mixed"],
    );
    for class in ["Bare", "Mixin"] {
        let target = format!("gate:reads:pkg.state.{class}.models");
        assert!(found.contains(&target), "{class}: {found:?}");
    }
}

/// `__getattr__`, `__slots__` (whose names heki does not read), and a `__setstate__` storing under names computed otherwise than from its
/// state, give a class any name; a `__setstate__` restoring the namespace from its state puts
/// back the attributes an instance had and gives it none.
#[test]
fn dynamic_attribute_sources_and_the_setstate_restore() {
    let found = models_reads(
        "lambda_parameter_classes_dynamic",
        DYNAMIC,
        &[
            "State", "Snapshot", "Proxy", "Restored", "Computed", "Slotted",
        ],
    );
    for class in ["State", "Snapshot", "Proxy", "Computed", "Slotted"] {
        let target = format!("gate:reads:pkg.state.{class}.models");
        assert!(found.contains(&target), "{class}: {found:?}");
    }
    assert!(!found.iter().any(|t| t.contains("Restored")), "{found:?}");
}

const RESTORED_KEYS: &str = "

class Renamed:
    with_import: bool = False

    def __init__(self) -> None:
        self.data: list[int] = []

    def __getstate__(self) -> dict:
        return {\"models\": self.data}

    def __setstate__(self, state: dict) -> None:
        self.__dict__.update(state)


class Added:
    with_import: bool = False

    def __getstate__(self) -> dict:
        state = {\"with_import\": self.with_import}
        state[\"models\"] = None
        return state

    def __setstate__(self, state: dict) -> None:
        self.__dict__.update(state)


class Dropped:
    with_import: bool = False

    def __init__(self) -> None:
        self.lock = object()

    def __getstate__(self) -> dict:
        return {k: v for k, v in self.__dict__.items() if k != \"lock\"}

    def __setstate__(self, state: dict) -> None:
        self.__dict__.update(state)


class Kept:
    with_import: bool = False

    def __init__(self) -> None:
        self.data: list[int] = []

    def __getstate__(self) -> dict:
        state = {\"models\": self.data}
        if self.with_import:
            del state[\"models\"]
        return state

    def __setstate__(self, state: dict) -> None:
        self.__dict__.update(state)


class Early:
    with_import: bool = False

    def __init__(self) -> None:
        self.data: list[int] = []

    def __getstate__(self) -> dict:
        state = {\"models\": self.data}
        if self.with_import:
            return state
        state.pop(\"models\")
        return state

    def __setstate__(self, state: dict) -> None:
        self.__dict__.update(state)


class Gone:
    with_import: bool = False

    def __init__(self) -> None:
        self.data: list[int] = []

    def __getstate__(self) -> dict:
        state = {\"models\": self.data}
        del state[\"models\"]
        return state

    def __setstate__(self, state: dict) -> None:
        self.__dict__.update(state)


class ByValue:
    with_import: bool = False

    def __init__(self) -> None:
        self.models: list[int] = []

    def __getstate__(self) -> dict:
        return {k: v for k, v in self.__dict__.items() if v != \"models\"}

    def __setstate__(self, state: dict) -> None:
        self.__dict__.update(state)


class Restorer:
    with_import: bool = False

    def __setstate__(self, state: dict) -> None:
        self.__dict__.update(state)


class Handed(Restorer):
    def __setstate__(self, state: dict) -> None:
        super().__setstate__({\"models\": state.get(\"with_import\")})


class Keeper:
    with_import: bool = False

    def __setstate__(self, state: dict) -> None:
        self.__dict__.update(state)


class Passed(Keeper):
    def __setstate__(self, state: dict) -> None:
        state = dict(state)
        super().__setstate__(state)


class Unlisted:
    with_import: bool = False
    __attrs__ = (\"with_import\",)

    def __getstate__(self) -> dict:
        return {a: getattr(self, a, None) for a in self.__attrs__}

    def __setstate__(self, state: dict) -> None:
        self.__dict__.update(state)
";

/// A `__getstate__` that renames or adds keys gives a restoring class the names it lists, and a
/// `super().__setstate__` handed a dict built in the method gives the family any name. A
/// comprehension leaving keys out of the namespace, a deletion every `return` runs past, and a
/// `super()` call handing the state on, give none. A deletion under a condition or past an
/// earlier `return`, and a filter on the entry's value, leave the key in the state.
#[test]
fn restores_of_renamed_keys_and_built_states_give_their_names() {
    let class = |name: &str| {
        let start = RESTORED_KEYS.find(&format!("\nclass {name}")).unwrap();
        let end = RESTORED_KEYS[start + 1..]
            .find("\nclass ")
            .map_or(RESTORED_KEYS.len(), |e| start + 1 + e);
        RESTORED_KEYS[start..end].to_owned()
    };
    let mut wrong = Vec::new();
    // A read through `Handed` is one of `Restorer`, the base whose restore it reaches.
    for (names, gives) in [
        (&["Renamed"][..], true),
        (&["Added"][..], true),
        (&["Restorer", "Handed"][..], true),
        (&["Dropped"][..], false),
        (&["Kept"][..], true),
        (&["Early"][..], true),
        (&["Gone"][..], false),
        (&["ByValue"][..], true),
        (&["Keeper", "Passed"][..], false),
        (&["Unlisted"][..], true),
    ] {
        let checked = if names[0] == "Restorer" {
            &names[..1]
        } else {
            names
        };
        let classes: String = names.iter().map(|n| class(n)).collect();
        let universe: Vec<&str> = ["State", "Snapshot"].iter().chain(names).copied().collect();
        let found = models_reads(
            &format!(
                "lambda_parameter_classes_restored_{}",
                names[0].to_lowercase()
            ),
            &classes,
            &universe,
        );
        for name in checked {
            let target = format!("gate:reads:pkg.state.{name}.models");
            if found.contains(&target) != gives {
                wrong.push(format!("{name}: {found:?}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

const OPENED: &str = "

class Meta(type):
    pass


class Metaed(metaclass=Meta):
    with_import: bool = False


def factory() -> type:
    return object


class Opaque(factory()):
    with_import: bool = False


OPTIONS: dict = {}


class Unpacked(**OPTIONS):
    with_import: bool = False
";

const UNTYPED_STORE: &str = "

class Finished:
    with_import: bool = False


def put(target) -> None:
    target.models = []
";

/// A metaclass of the project, a base heki names no class for, and a class statement unpacking
/// keywords may give a class any name; a store through a receiver of no class heki knows may
/// bind the name on any class.
#[test]
fn metaclasses_keyword_unpacking_and_untyped_stores_keep_a_class() {
    let found = models_reads(
        "lambda_parameter_classes_opened",
        OPENED,
        &["State", "Snapshot", "Metaed", "Opaque", "Unpacked"],
    );
    for class in ["Metaed", "Opaque", "Unpacked"] {
        let target = format!("gate:reads:pkg.state.{class}.models");
        assert!(found.contains(&target), "{class}: {found:?}");
    }
    let found = models_reads(
        "lambda_parameter_classes_untyped_store",
        UNTYPED_STORE,
        &["State", "Snapshot", "Finished"],
    );
    let target = "gate:reads:pkg.state.Finished.models".to_owned();
    assert!(found.contains(&target), "{found:?}");
}

/// A read of a name no class the parameter may be can have is one heki cannot tie to a class,
/// as through a parameter it gives no class.
#[test]
fn a_read_no_candidate_can_have_is_one_of_unknown_class() {
    let p = project(
        "lambda_parameter_classes_no_candidate",
        &gates("[\"Parser\", \"pkg.state.Finished\"]"),
    );
    p.write(
        "pkg/state.py",
        &format!("{STATE}\n\nclass Finished:\n    with_import: bool = False\n"),
    );
    let found = reports(&p);
    assert!(
        found
            .iter()
            .any(|(l, t, _)| *l == 15 && !t.contains("Finished")),
        "{found:?}"
    );
    assert!(
        !found.iter().any(|(_, t, _)| t.contains("Finished.models")),
        "{found:?}"
    );
}

/// A dunder name is `object`'s or `type`'s on every class, so a read of one through the classes a
/// pattern guessed keeps all of them, and the reports of the other reads do not change.
#[test]
fn a_dunder_read_through_guessed_classes_keeps_every_class() {
    let p = project(
        "lambda_parameter_classes_dunder",
        &gates("[\"Parser\", \"pkg.state.*\"]"),
    );
    let tables = format!(
        "{TABLES}EXTRA = PassSpec(\"dunder\", run_pass, when=lambda _, state: bool(state.__doc__))\n"
    );
    p.write("pkg/tables.py", &tables);
    let found: Vec<_> = reports(&p).into_iter().filter(|r| r.0 <= 15).collect();
    assert_eq!(
        found,
        vec![
            read(13, "pkg.host.Parser.results", 3),
            read(15, "pkg.state.Snapshot.models", 1),
            read(15, "pkg.state.State.models", 1),
        ]
    );
}
