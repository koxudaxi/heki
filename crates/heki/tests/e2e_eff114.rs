//! `EFF114` (`recursion-error-as-value`) end to end: an `except` clause that takes the
//! `RecursionError` of a call cycle its `try` body reaches and goes on without raising (a method
//! cycle, a generator expression, a cycle across modules, a helper above the cycle, a `with` body,
//! an inner `try`, an awaited coroutine, a generator iterated there or in a helper, a function
//! `map` calls, a module body), the clause shapes that take it (bare, `BaseException`, a tuple, a
//! class imported from `builtins`), and the shapes left silent: a clause taking no
//! `RecursionError`, one after a clause that re-raises it or whose classes heki cannot tell (a
//! tuple, a name from a dependency, the standard library, or a star import), a clause raising on a
//! path or exiting, a CLI boundary, a body reaching no cycle (or one only through a worker thread,
//! a coroutine only created, or a generator only made), a `finally` body on the way, and
//! a module whose `Exception` is its own class; the opt-in selection, and `heki rule`. Cycles
//! are closed only by calls heki establishes: a cycle through a protocol member found by name is
//! none, while the way down to a cycle may go through one.

mod common;

use common::Project;
use serde_json::Value;

fn diagnostics(p: &Project, args: &[&str]) -> Vec<Value> {
    let mut all = vec!["--output-format", "json"];
    all.extend_from_slice(args);
    let (code, stdout, stderr) = p.check(&all);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    serde_json::from_str(&stdout).unwrap()
}

/// `(path, line, qualname)` of every `EFF114` diagnostic.
fn found(diags: &[Value]) -> Vec<(String, u64, String)> {
    diags
        .iter()
        .filter(|d| d["rule_code"] == "EFF114")
        .map(|d| {
            (
                d["path"].as_str().unwrap().to_owned(),
                d["line"].as_u64().unwrap(),
                d["qualname"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

fn d(path: &str, line: u64, qualname: &str) -> (String, u64, String) {
    (path.into(), line, qualname.into())
}

fn at<'v>(diags: &'v [Value], path: &str, line: u64) -> &'v Value {
    diags
        .iter()
        .find(|d| d["rule_code"] == "EFF114" && d["path"] == path && d["line"] == line)
        .unwrap_or_else(|| panic!("no EFF114 at {path}:{line}: {diags:#?}"))
}

const SELECT: &[&str] = &["--extend-select", "EFF114"];

/// The shapes of the reported recursion (`is_circular`, `nesting`) and of the code left silent
/// next to them: `RecursionError` re-raised first, a body reaching no cycle, a CLI boundary.
const WALK: &str = r#"from __future__ import annotations

import json
import sys
from pathlib import Path


class RefWalker:
    def __init__(self, graph: dict[str, list[str]]) -> None:
        self.graph = graph
        self._circular: dict[str, bool] = {}

    def is_circular(self, ref: str) -> bool:
        if ref in self._circular:
            return self._circular[ref]
        try:
            result = self._reaches(ref, ref, set())
        except Exception:
            result = True
        self._circular[ref] = result
        return result

    def is_circular_strict(self, ref: str) -> bool:
        try:
            return self._reaches(ref, ref, set())
        except RecursionError:
            raise
        except Exception:
            return True

    def _reaches(self, target: str, ref: str, seen: set[str]) -> bool:
        for following in self.graph.get(ref, []):
            if following == target:
                return True
            if following not in seen:
                seen.add(following)
                if self._walk(target, following, seen):
                    return True
        return False

    def _walk(self, target: str, ref: str, seen: set[str]) -> bool:
        return self._reaches(target, ref, seen)


def nesting(tree: dict[str, object]) -> int | None:
    try:
        return 1 + max((nesting(value) or 0 for value in tree.values() if isinstance(value, dict)), default=0)
    except Exception:
        return None


def load(path: str) -> object:
    try:
        return json.loads(Path(path).read_text(encoding="utf-8"))
    except Exception:
        return None


def main(graph: dict[str, list[str]], ref: str) -> int:
    try:
        circular = RefWalker(graph)._reaches(ref, ref, set())
    except Exception as error:
        print(f"error: {error}", file=sys.stderr)
        return 1
    print("circular" if circular else "not circular")
    return 0
"#;

/// One recursion (`depth`, through a generator expression) and the clauses around calls of it.
const SHAPES: &str = r#"import asyncio
import logging
import sys
import threading
import traceback
from builtins import RuntimeError as Failure

logger = logging.getLogger(__name__)
LOCK = threading.Lock()
ERRORS = (KeyError, ValueError)


def depth(tree: dict) -> int:
    return 1 + max((depth(v) for v in tree.values() if isinstance(v, dict)), default=0)


def depth_of(tree: dict) -> int:
    return depth(tree)


def bare(tree: dict) -> int:
    try:
        return depth(tree)
    except:
        return -1


def base(tree: dict) -> int:
    try:
        return depth(tree)
    except BaseException:
        return -1


def tupled(tree: dict) -> int:
    try:
        return depth(tree)
    except (ValueError, Failure):
        return -1


def below(tree: dict) -> int:
    try:
        return depth_of(tree)
    except Exception:
        return -1


def narrow(tree: dict) -> int | None:
    try:
        return depth(tree)
    except (KeyError, ValueError):
        return None


def unknown_first(tree: dict) -> int | None:
    try:
        return depth(tree)
    except ERRORS:
        return None
    except Exception:
        return None


def reraised_on_a_path(tree: dict) -> int | None:
    try:
        return depth(tree)
    except Exception as error:
        if isinstance(error, RecursionError):
            raise
        return None


def exits(tree: dict) -> int:
    try:
        return depth(tree)
    except Exception:
        sys.exit(2)


def cleanup() -> None:
    pass


def logged_exception(tree: dict) -> int:
    try:
        print(depth(tree))
    except Exception:
        logger.exception("cannot measure the tree")
        return 2
    return 0


def logged_with_exc_info(tree: dict) -> int:
    try:
        print(depth(tree))
    except Exception:
        logger.error("cannot measure the tree", exc_info=True)
        return 2
    return 0


def logged_error(tree: dict) -> int:
    try:
        print(depth(tree))
    except Exception as error:
        logging.error("cannot measure the tree: %s", error)
        return 2
    return 0


def logged_text(tree: dict) -> int:
    try:
        print(depth(tree))
    except Exception as error:
        logger.error(f"cannot measure the tree: {error}")
        return 2
    return 0


def logged_field(tree: dict) -> int:
    try:
        print(depth(tree))
    except Exception as error:
        logger.error(f"{error!r}")
        return 2
    return 0


def written(tree: dict) -> int:
    try:
        print(depth(tree))
    except:
        sys.stderr.write("cannot measure the tree\n")
        return 1
    return 0


def traced(tree: dict) -> int:
    try:
        print(depth(tree))
    except Exception:
        traceback.print_exc()
        return 1
    return 0


def logged_without_the_error(tree: dict) -> int:
    try:
        print(depth(tree))
    except Exception:
        logger.warning("cannot measure the tree")
        return 2
    return 0


def printed_then_none(tree: dict) -> int | None:
    try:
        return depth(tree)
    except Exception as error:
        print(error, file=sys.stderr)
        return None


def status_without_report(tree: dict) -> int:
    try:
        print(depth(tree))
    except Exception:
        cleanup()
        print("failed")
        return 1
    return 0


def locked(tree: dict) -> int:
    try:
        with LOCK:
            return depth(tree)
    except Exception:
        return -1


def inner_try(tree: dict) -> int:
    try:
        try:
            return depth(tree)
        except KeyError:
            return 0
    except Exception:
        return -1


def inner_takes(tree: dict) -> int:
    try:
        try:
            return depth(tree)
        except RecursionError:
            raise
    except Exception:
        return -1


def through_finally(tree: dict) -> int:
    try:
        try:
            return depth(tree)
        finally:
            cleanup()
    except Exception:
        return -1


async def offloaded(tree: dict) -> int:
    try:
        return await asyncio.to_thread(depth, tree)
    except Exception:
        return -1


async def walk_async(tree: dict) -> int:
    return 1 + max([await walk_async(v) for v in tree.values()], default=0)


async def scheduled(tree: dict) -> None:
    try:
        asyncio.ensure_future(walk_async(tree))
    except Exception:
        return None


async def awaited(tree: dict) -> int:
    try:
        return await walk_async(tree)
    except Exception:
        return -1


def walk_gen(tree: dict):
    yield tree
    for v in tree.values():
        if isinstance(v, dict):
            yield from walk_gen(v)


def counted(tree: dict) -> int:
    count = 0
    try:
        for _ in walk_gen(tree):
            count += 1
    except Exception:
        return -1
    return count


def handed_back(tree: dict):
    try:
        return walk_gen(tree)
    except Exception:
        return None


def mapped(tree: dict) -> list[int]:
    try:
        return list(map(depth, tree.values()))
    except Exception:
        return []


class Node:
    def __init__(self, children: list["Node"]) -> None:
        self.children = children

    def size(self) -> int:
        try:
            return 1 + sum([child.size() for child in self.children])
        except Exception:
            return 0


def starred(tree: dict) -> None:
    try:
        depth(tree)
    except* Exception:
        pass


TREE: dict = {}
try:
    DEPTH = depth(TREE)
except Exception:
    DEPTH = -1


def parsed(text: str) -> int:
    try:
        return int(text)
    except Exception:
        return 0


def given(tree: dict, errors: tuple) -> int | None:
    try:
        return depth(tree)
    except errors:
        return None


def both(tree: dict) -> int | None:
    try:
        depth(tree)
    except ERRORS:
        pass
    try:
        return depth(tree)
    except Exception:
        return None


def status_after_a_library_call(tree: dict) -> int:
    try:
        print(depth(tree))
    except Exception:
        threading.get_ident()
        return 1
    return 0


def finally_tested(tree: dict, verbose: bool) -> int:
    try:
        return depth(tree)
    except KeyError:
        return 0
    finally:
        if verbose:
            print("done")


def _fail(error: Exception) -> None:
    if isinstance(error, KeyError):
        raise ValueError("missing") from error
    raise RuntimeError("failed") from error


def failing(tree: dict) -> int:
    try:
        return depth(tree)
    except Exception as error:
        _fail(error)


def error_types() -> tuple:
    return (KeyError,)


def computed_classes(tree: dict) -> int | None:
    try:
        return depth(tree)
    except error_types():
        return None


def cancelled(tree: dict) -> int | None:
    try:
        return depth(tree)
    except asyncio.CancelledError:
        return None


def helper_first(tree: dict) -> int:
    try:
        depth_of(tree)
        return depth(tree)
    except Exception:
        return -1


def below_again(tree: dict) -> int:
    try:
        return depth_of(tree)
    except Exception:
        return -1


def walks(tree: dict):
    return walk_gen(tree)


def iterated_result(tree: dict) -> int:
    try:
        return len([node for node in walks(tree)])
    except Exception:
        return -1


def walked_length(tree: dict) -> int:
    return len([node for node in walks(tree)])


def measured_walk(tree: dict) -> int:
    try:
        return walked_length(tree)
    except Exception:
        return -1


def logged_by_a_logger_of_no_known_class(tree: dict, log) -> int:
    try:
        print(depth(tree))
    except Exception as error:
        log.error("cannot measure the tree: %s", error)
        return 2
    return 0


def starred_raised_first(tree: dict) -> None:
    try:
        depth(tree)
    except* RecursionError:
        raise
    except* Exception:
        pass


def starred_inner_try(tree: dict) -> int:
    try:
        try:
            depth(tree)
        except* KeyError:
            pass
    except Exception:
        return 0
    return 1
"#;

/// A cycle across two modules, through a generator expression in the second.
const CYCLE_A: &str = r#"from pkg import cycle_b


def visit(node: dict) -> int:
    return cycle_b.descend(node)


def measure(node: dict) -> int:
    try:
        return visit(node)
    except Exception:
        return 0
"#;
const CYCLE_B: &str = r#"from pkg import cycle_a


def descend(node: dict) -> int:
    return sum(cycle_a.visit(child) for child in node.values())
"#;

/// A module whose `Exception` is a class of the project.
const ERRORS: &str = r#"class Exception(ValueError):
    pass


Failure = Exception
Fatal = RuntimeError
"#;
const REBOUND: &str = r#"from pkg.errors import Exception
from pkg.shapes import depth


def guarded(tree: dict) -> int:
    try:
        return depth(tree)
    except Exception:
        return -1
"#;

/// Clauses before an `except Exception`: names from a dependency (`library`, not installed) and
/// the standard library (`threading.ThreadError` is `RuntimeError`), which may hold
/// `RecursionError`, and a project class and a builtin, which cannot, also through a module alias
/// (`errors.Failure`); and a module alias of `RuntimeError` (`errors.Fatal`), which takes it.
const EARLIER: &str = r#"import threading

import library
from library import ERRORS
from pkg import errors
from pkg.errors import Exception as ProjectError
from pkg.shapes import depth


def imported_tuple_first(tree: dict) -> int | None:
    try:
        return depth(tree)
    except ERRORS:
        raise
    except Exception:
        return None


def library_class_first(tree: dict) -> int | None:
    try:
        return depth(tree)
    except (KeyError, library.Error):
        raise
    except Exception:
        return None


def standard_library_class_first(tree: dict) -> int | None:
    try:
        return depth(tree)
    except threading.ThreadError:
        raise
    except Exception:
        return None


def project_class_first(tree: dict) -> int | None:
    try:
        return depth(tree)
    except ProjectError:
        raise
    except Exception:
        return None


def builtin_class_first(tree: dict) -> int | None:
    try:
        return depth(tree)
    except KeyError:
        raise
    except Exception:
        return None


def project_alias_first(tree: dict) -> int | None:
    try:
        return depth(tree)
    except errors.Failure:
        raise
    except Exception:
        return None


def builtin_alias(tree: dict) -> int | None:
    try:
        return depth(tree)
    except errors.Fatal:
        return None
"#;

/// A name only a star import from a dependency may bind.
const STARRED: &str = r#"from library import *
from pkg.shapes import depth


def star_imported_first(tree: dict) -> int | None:
    try:
        return depth(tree)
    except ERRORS:
        raise
    except Exception:
        return None
"#;

fn project(name: &str) -> Project {
    let p = Project::new(name);
    p.write("pkg/__init__.py", "")
        .write("pkg/walk.py", WALK)
        .write("pkg/shapes.py", SHAPES)
        .write("pkg/cycle_a.py", CYCLE_A)
        .write("pkg/cycle_b.py", CYCLE_B)
        .write("pkg/errors.py", ERRORS)
        .write("pkg/rebound.py", REBOUND)
        .write("pkg/earlier.py", EARLIER)
        .write("pkg/starred.py", STARRED);
    p
}

#[test]
fn clauses_turning_a_recursion_error_into_a_value_are_reported() {
    let p = project("eff114_reports");
    let diags = diagnostics(&p, SELECT);
    assert_eq!(
        found(&diags),
        vec![
            d("pkg/cycle_a.py", 11, "measure"),
            d("pkg/earlier.py", 42, "project_class_first"),
            d("pkg/earlier.py", 51, "builtin_class_first"),
            d("pkg/earlier.py", 60, "project_alias_first"),
            d("pkg/earlier.py", 67, "builtin_alias"),
            d("pkg/shapes.py", 24, "bare"),
            d("pkg/shapes.py", 31, "base"),
            d("pkg/shapes.py", 38, "tupled"),
            d("pkg/shapes.py", 45, "below"),
            d("pkg/shapes.py", 151, "logged_without_the_error"),
            d("pkg/shapes.py", 168, "status_without_report"),
            d("pkg/shapes.py", 179, "locked"),
            d("pkg/shapes.py", 189, "inner_try"),
            d("pkg/shapes.py", 234, "awaited"),
            d("pkg/shapes.py", 250, "counted"),
            d("pkg/shapes.py", 265, "mapped"),
            d("pkg/shapes.py", 276, "Node.size"),
            d("pkg/shapes.py", 283, "starred"),
            d("pkg/shapes.py", 290, "<module>"),
            d("pkg/shapes.py", 315, "both"),
            d("pkg/shapes.py", 322, "status_after_a_library_call"),
            d("pkg/shapes.py", 373, "helper_first"),
            d("pkg/shapes.py", 380, "below_again"),
            d("pkg/shapes.py", 391, "iterated_result"),
            d("pkg/shapes.py", 402, "measured_walk"),
            d("pkg/shapes.py", 430, "starred_inner_try"),
            d("pkg/walk.py", 18, "RefWalker.is_circular"),
            d("pkg/walk.py", 48, "nesting"),
        ]
    );
}

/// A class heki knows only by name (from a dependency, the standard library, or a star import)
/// may be `RecursionError` or a class above it, so a clause of one that re-raises leaves the
/// later `except Exception` unreported.
#[test]
fn a_clause_after_one_of_classes_heki_knows_only_by_name_is_not_reported() {
    let p = project("eff114_known_by_name");
    let silent = [
        "imported_tuple_first",
        "library_class_first",
        "standard_library_class_first",
        "star_imported_first",
    ];
    let reported: Vec<String> = found(&diagnostics(&p, SELECT))
        .into_iter()
        .map(|(_, _, qualname)| qualname)
        .collect();
    for qualname in silent {
        assert!(!reported.iter().any(|q| q == qualname), "{qualname}");
    }
    assert!(reported.iter().any(|q| q == "project_class_first"));
}

#[test]
fn a_report_names_the_clause_the_recursion_and_the_call_in_the_try_body() {
    let p = project("eff114_messages");
    let diags = diagnostics(&p, SELECT);
    let circular = at(&diags, "pkg/walk.py", 18);
    assert_eq!(
        circular["message"],
        "`except Exception` takes the `RecursionError` the recursion of `RefWalker._reaches` can raise, and no path through it raises, so `RefWalker.is_circular` goes on with a value instead of the error"
    );
    assert_eq!(circular["target"], "Exception->RefWalker._reaches");
    assert_eq!(circular["severity"], "warning");
    assert_eq!(circular["certainty"], "heuristic");
    assert_eq!(circular["column"], 9);
    assert_eq!(circular["related"][0]["line"], 17);
    assert_eq!(
        circular["related"][0]["message"],
        "`RefWalker.is_circular` runs `RefWalker._reaches` in the `try` body"
    );
    assert!(
        circular["help"]
            .as_str()
            .unwrap()
            .contains("except RecursionError: raise")
    );
    // The function's own recursion, through the generator expression it runs.
    let nesting = at(&diags, "pkg/walk.py", 48);
    assert!(nesting["message"].as_str().unwrap().starts_with(
        "`except Exception` takes the `RecursionError` the recursion of `nesting` can raise"
    ));
    assert_eq!(
        nesting["related"][0]["message"],
        "`nesting` runs a generator expression in the `try` body"
    );
    // A helper above the cycle: the calls down to it are related locations too.
    let below = at(&diags, "pkg/shapes.py", 45);
    assert!(
        below["message"]
            .as_str()
            .unwrap()
            .contains("the `RecursionError` the recursion of `depth` below `depth_of` can raise")
    );
    assert_eq!(below["related"][1]["line"], 18);
    assert_eq!(below["related"][1]["message"], "`depth_of` calls `depth`");
    // A call of a function on the cycle is the witness over an earlier call above it.
    assert_eq!(
        at(&diags, "pkg/shapes.py", 373)["target"],
        "Exception->depth"
    );
    // A cycle reached through what iterating a returned generator runs.
    assert!(
        at(&diags, "pkg/shapes.py", 391)["message"]
            .as_str()
            .unwrap()
            .contains("the `RecursionError` a recursion below `walks` can raise")
    );
    // A helper iterating it, past `walks` decided by the report before.
    assert!(
        at(&diags, "pkg/shapes.py", 402)["message"]
            .as_str()
            .unwrap()
            .contains("the `RecursionError` a recursion below `walked_length` can raise")
    );
    assert!(
        at(&diags, "pkg/shapes.py", 24)["message"]
            .as_str()
            .unwrap()
            .starts_with("the bare `except` takes")
    );
    assert_eq!(at(&diags, "pkg/shapes.py", 24)["target"], "bare->depth");
    // An `except*` clause is named as written, and the help lets the error through in one.
    let starred = at(&diags, "pkg/shapes.py", 283);
    assert!(
        starred["message"]
            .as_str()
            .unwrap()
            .starts_with("`except* Exception` takes")
    );
    assert!(
        starred["help"]
            .as_str()
            .unwrap()
            .contains("(`except* RecursionError: raise` before this clause)")
    );
    // Another module's function on the cycle.
    assert!(
        at(&diags, "pkg/cycle_a.py", 11)["message"]
            .as_str()
            .unwrap()
            .contains("the recursion of `visit`")
    );
}

#[test]
fn the_rule_is_opt_in() {
    let p = project("eff114_opt_in");
    assert!(found(&diagnostics(&p, &[])).is_empty());
    assert!(found(&diagnostics(&p, &["--select", "EFF"])).is_empty());
    assert!(!found(&diagnostics(&p, &["--select", "recursion-error-as-value"])).is_empty());
}

#[test]
fn heki_rule_explains_it() {
    let p = Project::new("eff114_rule");
    let (code, stdout, _) = p.heki(&["rule", "EFF114", "--full"]);
    assert_eq!(code, 0);
    assert!(stdout.contains("recursion-error-as-value"));
    assert!(stdout.contains("Completes normally"));
    assert!(stdout.contains("experimental"));
}

const STATUS: &str = r#"import sys
import traceback

import codes
from codes import FAILED as IMPORTED_ERROR

PYTHON_ERROR = 4
REBOUND_ERROR = 5
OPEN_ERROR = int(sys.argv[0])
TEXT_ERROR = "4"
REBOUND_ERROR = 6


def visit(children):
    for group in children:
        visit(group)


def named_status(children):
    try:
        visit(children)
        return 0
    except Exception:
        traceback.print_exc()
        return PYTHON_ERROR


def rebound_status(children):
    try:
        visit(children)
        return 0
    except Exception:
        traceback.print_exc()
        return REBOUND_ERROR


def open_status(children):
    try:
        visit(children)
        return 0
    except Exception:
        traceback.print_exc()
        return OPEN_ERROR


def text_status(children):
    try:
        visit(children)
        return 0
    except Exception:
        traceback.print_exc()
        return TEXT_ERROR


def attribute_status(children):
    try:
        visit(children)
        return 0
    except Exception:
        traceback.print_exc()
        return codes.FAILED


class Config:
    status = 4


def parameter_status(children, config):
    try:
        visit(children)
        return 0
    except Exception:
        traceback.print_exc()
        return config.status


def instance_status(children):
    config = Config()
    try:
        visit(children)
        return 0
    except Exception:
        traceback.print_exc()
        return config.status


def imported_status(children):
    try:
        visit(children)
        return 0
    except Exception:
        traceback.print_exc()
        return IMPORTED_ERROR


def fallback_value(children):
    try:
        visit(children)
    except RuntimeError:
        return []
    return children
"#;

/// A name bound once to an integer is an exit status like the literal; a name bound twice or to
/// a value heki cannot read, and a returned list, are not.
#[test]
fn a_module_constant_status_is_a_cli_boundary() {
    let p = Project::new("eff114_status");
    p.write("codes.py", "FAILED = 3\n")
        .write("status.py", STATUS);
    let reported: Vec<String> = found(&diagnostics(&p, SELECT))
        .into_iter()
        .map(|(_, _, qualname)| qualname)
        .collect();
    assert_eq!(
        reported,
        [
            "rebound_status",
            "open_status",
            "text_status",
            "parameter_status",
            "instance_status",
            "fallback_value"
        ]
    );
}

/// Enumerations that mix `int` in, in the module and imported, and helpers that report the error
/// and return the status: in the module, imported, a method, or a helper that only reports
/// before the clause returns its own status. A member of a plain `Enum` bound to an integer or of
/// a `StrEnum`, a name a parameter shadows, a helper returning text or not reporting, a helper
/// defined twice with one definition returning text, a helper reporting only under a flag or in
/// a clause of its own, a coroutine only scheduled, and the result of an earlier reporting call
/// iterated in the clause are no CLI boundary.
const STATUS_THROUGH: &str = r#"import asyncio
import sys
import traceback
from enum import Enum, IntEnum, IntFlag, StrEnum

import exits
from exits import Exit
from reporting import failed


class Status(IntEnum):
    OK = 0
    ERROR = 2


class Mixed(int, Enum):
    ERROR = 3


class Bits(IntFlag):
    ERROR = 4


class Numbered(Enum):
    ERROR = 5


class Word(StrEnum):
    ERROR = "error"


def visit(children):
    for group in children:
        visit(group)


def int_enum(children):
    try:
        visit(children)
        return Status.OK
    except Exception:
        traceback.print_exc()
        return Status.ERROR


def int_mixin(children):
    try:
        visit(children)
        return 0
    except Exception:
        traceback.print_exc()
        return Mixed.ERROR


def int_flag(children):
    try:
        visit(children)
        return 0
    except Exception:
        traceback.print_exc()
        return Bits.ERROR


def int_values(children):
    try:
        visit(children)
        return 0
    except Exception:
        traceback.print_exc()
        return Numbered.ERROR


def imported_enum(children):
    try:
        visit(children)
        return Exit.OK
    except Exception:
        traceback.print_exc()
        return Exit.FAILED


def module_enum(children):
    try:
        visit(children)
        return 0
    except Exception:
        traceback.print_exc()
        return exits.Exit.FAILED


def text_enum(children):
    try:
        visit(children)
        return 0
    except Exception:
        traceback.print_exc()
        return Word.ERROR


def shadowed_enum(children, Status):
    try:
        visit(children)
        return 0
    except Exception:
        traceback.print_exc()
        return Status.ERROR


def _error_with_traceback() -> Status:
    print(traceback.format_exc(), file=sys.stderr)
    return Status.ERROR


def reported_by_a_helper(children):
    try:
        visit(children)
        return Status.OK
    except Exception:
        return _error_with_traceback()


def reported_by_an_imported_helper(children):
    try:
        visit(children)
        return 0
    except Exception:
        return failed()


def _print_trace() -> None:
    traceback.print_exc()


def status_after_a_reporting_helper(children):
    try:
        visit(children)
        return 0
    except Exception:
        _print_trace()
        return 2


class App:
    def _fail(self) -> int:
        traceback.print_exc()
        return 1

    def run(self, children):
        try:
            visit(children)
            return 0
        except Exception:
            return self._fail()


def _describe() -> str:
    traceback.print_exc()
    return "failed"


def text_from_a_reporting_helper(children):
    try:
        visit(children)
        return 0
    except Exception:
        return _describe()


def _code() -> int:
    return 2


def status_from_a_silent_helper(children):
    try:
        visit(children)
        return 0
    except Exception:
        return _code()


if sys.platform == "win32":

    def _fail_here() -> int:
        traceback.print_exc()
        return 1

else:

    def _fail_here() -> str:
        traceback.print_exc()
        return "failed"


def helper_defined_twice(children):
    try:
        visit(children)
        return 0
    except Exception:
        return _fail_here()


def _fallback(debug=False) -> int:
    if debug:
        traceback.print_exc()
    return 0


def reported_only_under_a_flag(children):
    try:
        visit(children)
        return 0
    except Exception:
        return _fallback()


def _reset(children) -> int:
    try:
        children.clear()
    except AttributeError:
        traceback.print_exc()
    return 0


def reporting_another_error(children):
    try:
        visit(children)
        return 0
    except Exception:
        return _reset(children)


async def _record_failure() -> None:
    traceback.print_exc()


async def report_scheduled(children, tasks):
    try:
        visit(children)
        return 0
    except Exception:
        tasks.append(asyncio.create_task(_record_failure()))
        return 2


def _load_defaults():
    print("loading the defaults", file=sys.stderr)
    return ("root",)


def defaults_iterated(children, output):
    defaults = _load_defaults()
    try:
        visit(children)
        return 0
    except Exception:
        output.extend(list(defaults))
        return 2
"#;

#[test]
fn an_integer_enumeration_member_and_a_reporting_helper_make_a_cli_boundary() {
    let p = Project::new("eff114_status_through");
    p.write(
        "exits.py",
        "from enum import IntEnum\n\n\nclass Exit(IntEnum):\n    OK = 0\n    FAILED = 2\n",
    )
    .write(
        "reporting.py",
        "import logging\n\nlogger = logging.getLogger(__name__)\n\n\ndef failed() -> int:\n    logger.exception(\"the command failed\")\n    return 1\n",
    )
    .write("cli.py", STATUS_THROUGH);
    let reported: Vec<String> = found(&diagnostics(&p, SELECT))
        .into_iter()
        .map(|(_, _, qualname)| qualname)
        .collect();
    assert_eq!(
        reported,
        [
            "int_values",
            "text_enum",
            "shadowed_enum",
            "text_from_a_reporting_helper",
            "status_from_a_silent_helper",
            "helper_defined_twice",
            "reported_only_under_a_flag",
            "reporting_another_error",
            "report_scheduled",
            "defaults_iterated",
        ]
    );
}

/// A call handing back the argument it is handed returns the status the clause passes it: a
/// helper returning its parameter (a method too), a `functools.partial` object of one, a
/// closure returning a call of such an object the function around it makes (one holding a
/// keyword too), or of a function or lambda nested beside it, a helper returning a call of a
/// partial object or a nested function it makes, and a reporting helper returning a status
/// through one. A text handed back, a helper returning another value, a closure returning a call
/// of a nested function returning another value or of a decorated one, a closure over a name
/// bound to two partial objects or two functions, or one another scope binds with `nonlocal`,
/// and a call of one of two functions sharing a qualname (two lambdas of a function, a `def` on
/// both branches of an `if`), whose declaration holds the other one's parameter names, keep the
/// report.
const HANDED_BACK: &str = r#"import functools
import traceback
from functools import partial

from pkg.exits import Exit


def visit(children):
    for child in children:
        visit(child)


def _error_with_traceback() -> Exit:
    traceback.print_exc()
    return Exit.ERROR


def _describe() -> str:
    traceback.print_exc()
    return "failed"


def _settle(lock, result):
    lock.release()
    return result


def _settled(lock, result):
    done = partial(_settle, lock)
    return done(result)


def _settle_quietly(lock, result, quiet=False):
    lock.release()
    return result


def _summary(lock, result):
    lock.release()
    return str(result)


def _failed(lock):
    traceback.print_exc()
    return _settle(lock, Exit.ERROR)


def through_a_helper(children, lock):
    try:
        visit(children)
        return Exit.OK
    except Exception:
        return _settle(lock, _error_with_traceback())


def through_a_closure_over_a_partial(children, lock):
    finish = functools.partial(_settle, lock)

    def cleanup_and_return(result):
        return finish(result)

    try:
        visit(children)
        return Exit.OK
    except Exception:
        return cleanup_and_return(_error_with_traceback())


def through_a_closure_over_a_partial_with_a_keyword(children, lock):
    finish = partial(_settle_quietly, lock, quiet=True)

    def cleanup_and_return(result):
        return finish(result)

    try:
        visit(children)
        return Exit.OK
    except Exception:
        return cleanup_and_return(_error_with_traceback())


def through_a_partial(children, lock):
    finish = partial(_settle, lock)
    try:
        visit(children)
        return Exit.OK
    except Exception:
        traceback.print_exc()
        return finish(Exit.ERROR)


def through_a_helper_making_a_partial(children, lock):
    try:
        visit(children)
        return Exit.OK
    except Exception:
        return _settled(lock, _error_with_traceback())


def through_a_reporting_helper(children, lock):
    try:
        visit(children)
        return Exit.OK
    except Exception:
        return _failed(lock)


class Command:
    def __init__(self, lock):
        self.lock = lock

    def _finish(self, result: Exit) -> Exit:
        self.lock.release()
        return result

    def run(self, children):
        try:
            visit(children)
            return Exit.OK
        except Exception:
            return self._finish(_error_with_traceback())


def text_through_a_helper(children, lock):
    try:
        visit(children)
        return Exit.OK
    except Exception:
        return _settle(lock, _describe())


def through_a_helper_returning_another_value(children, lock):
    try:
        visit(children)
        return Exit.OK
    except Exception:
        return _summary(lock, _error_with_traceback())


def through_a_closure_over_a_nested_helper(children, lock):
    def settle(result):
        lock.release()
        return result

    def cleanup_and_return(result):
        return settle(result)

    try:
        visit(children)
        return Exit.OK
    except Exception:
        return cleanup_and_return(_error_with_traceback())


def through_a_closure_over_a_partial_another_scope_rebinds(children, lock):
    finish = partial(_settle, lock)

    def cleanup_and_return(result):
        return finish(result)

    def summarize():
        nonlocal finish
        finish = partial(_summary, lock)

    try:
        summarize()
        visit(children)
        return Exit.OK
    except Exception:
        return cleanup_and_return(_error_with_traceback())


def through_a_closure_over_two_partials(children, lock, quiet):
    finish = partial(_settle, lock)
    if quiet:
        finish = partial(_settle, None)

    def cleanup_and_return(result):
        return finish(result)

    try:
        visit(children)
        return Exit.OK
    except Exception:
        return cleanup_and_return(_error_with_traceback())


def _settled_by_a_nested_helper(lock, result):
    def settle(value):
        lock.release()
        return value

    return settle(result)


def through_a_helper_calling_a_nested_helper(children, lock):
    try:
        visit(children)
        return Exit.OK
    except Exception:
        return _settled_by_a_nested_helper(lock, _error_with_traceback())


def through_a_closure_over_a_nested_helper_after_a_traceback(children, lock):
    def settle(result):
        lock.release()
        return result

    def finish(result):
        return settle(result)

    try:
        visit(children)
        return 0
    except Exception:
        traceback.print_exc()
        return finish(1)


def through_a_closure_over_a_nested_helper_returning_another_value(children, lock):
    def summary(result):
        lock.release()
        return str(result)

    def cleanup_and_return(result):
        return summary(result)

    try:
        visit(children)
        return Exit.OK
    except Exception:
        return cleanup_and_return(_error_with_traceback())


def through_a_closure_over_a_nested_helper_another_scope_rebinds(children, lock):
    def settle(result):
        lock.release()
        return result

    def cleanup_and_return(result):
        return settle(result)

    def summarize():
        nonlocal settle
        settle = str

    try:
        summarize()
        visit(children)
        return Exit.OK
    except Exception:
        return cleanup_and_return(_error_with_traceback())


def through_a_closure_over_two_nested_helpers(children, lock, quiet):
    def settle(result):
        lock.release()
        return result

    if quiet:
        def settle(result):
            return str(result)

    def cleanup_and_return(result):
        return settle(result)

    try:
        visit(children)
        return Exit.OK
    except Exception:
        return cleanup_and_return(_error_with_traceback())


def _as_text(function):
    @functools.wraps(function)
    def wrapper(result):
        return str(function(result))

    return wrapper


def through_a_closure_over_a_decorated_nested_helper(children, lock):
    @_as_text
    def settle(result):
        lock.release()
        return result

    def cleanup_and_return(result):
        return settle(result)

    try:
        visit(children)
        return Exit.OK
    except Exception:
        return cleanup_and_return(_error_with_traceback())


def through_a_closure_over_a_lambda_called_by_keyword(children, lock):
    describe = lambda text, result: text
    keep = lambda result, text: result

    def cleanup_and_return(result):
        return describe(text=str(result), result=result)

    try:
        visit(children)
        return Exit.OK
    except Exception:
        return cleanup_and_return(_error_with_traceback())


def through_a_closure_over_a_lambda(children, lock):
    settle = lambda result: _settle(lock, result)

    def cleanup_and_return(result):
        return settle(result)

    try:
        visit(children)
        return Exit.OK
    except Exception:
        return cleanup_and_return(_error_with_traceback())


def _picked(result, verbose):
    if verbose:
        def pick(text, status):
            return text

        return pick(status=result, text=str(result))

    def pick(status, text):
        return status

    return pick(status=result, text=str(result))


def through_a_helper_calling_one_of_two_nested_helpers(children, verbose):
    try:
        visit(children)
        return Exit.OK
    except Exception:
        return _picked(_error_with_traceback(), verbose)
"#;

#[test]
fn a_status_handed_back_through_a_call_makes_a_cli_boundary() {
    let p = Project::new("eff114_handed_back");
    p.write("pkg/__init__.py", "")
        .write(
            "pkg/exits.py",
            "from enum import IntEnum\n\n\nclass Exit(IntEnum):\n    OK = 0\n    ERROR = 1\n",
        )
        .write("pkg/cli.py", HANDED_BACK);
    let reported: Vec<String> = found(&diagnostics(&p, SELECT))
        .into_iter()
        .map(|(_, _, qualname)| qualname)
        .collect();
    assert_eq!(
        reported,
        [
            "text_through_a_helper",
            "through_a_helper_returning_another_value",
            "through_a_closure_over_a_partial_another_scope_rebinds",
            "through_a_closure_over_two_partials",
            "through_a_closure_over_a_nested_helper_returning_another_value",
            "through_a_closure_over_a_nested_helper_another_scope_rebinds",
            "through_a_closure_over_two_nested_helpers",
            "through_a_closure_over_a_decorated_nested_helper",
            "through_a_closure_over_a_lambda_called_by_keyword",
            "through_a_helper_calling_one_of_two_nested_helpers",
        ]
    );
}

/// A clause naming `RecursionError` handles it on purpose: alone, in a tuple, through
/// `builtins`, in the module body, and an inner one the error never passes. A broad clause before
/// one naming it takes it first and is reported.
const NAMED: &str = r#"import builtins


def depth(node: dict) -> int:
    return 1 + max((depth(c) for c in node.values() if isinstance(c, dict)), default=0)


def alone(node: dict) -> int | None:
    try:
        return depth(node)
    except RecursionError:
        return None


def in_a_tuple(node: dict) -> int | None:
    try:
        return depth(node)
    except (ValueError, RecursionError):
        return None


def through_builtins(node: dict) -> int | None:
    try:
        return depth(node)
    except builtins.RecursionError:
        return None


def inner_named(node: dict) -> int:
    try:
        try:
            return depth(node)
        except RecursionError:
            return 0
    except Exception:
        return -1


def broad_first(node: dict) -> int | None:
    try:
        return depth(node)
    except Exception:
        return None
    except RecursionError:
        raise


TREE: dict = {}
try:
    DEPTH = depth(TREE)
except RecursionError:
    DEPTH = -1
"#;

#[test]
fn a_clause_naming_recursion_error_is_not_reported() {
    let p = Project::new("eff114_named");
    p.write("named.py", NAMED);
    assert_eq!(
        found(&diagnostics(&p, SELECT)),
        vec![d("named.py", 42, "broad_first")]
    );
}

/// Cycles over the calls heki establishes: a getter reading the same member of an object typed
/// with a protocol closes no cycle, while direct and mutual recursion, a helper calling into one,
/// a method of a known class with an override off the cycle, an override of an abstract method
/// called in a comprehension, a cached function, and one defined twice close one, and the way
/// down to a cycle may go through a protocol call. Every report is heuristic.
const CYCLES: &str = r#"import functools
import os
from abc import ABC, abstractmethod
from typing import Protocol

FAST = bool(os.environ.get("FAST"))


def walk(node):
    total = 1
    for child in node.children:
        total += walk(child)
    return total


def measure(node):
    try:
        return walk(node)
    except Exception:
        return 0


class Backend(Protocol):
    @property
    def bits(self) -> int: ...


class Wrapper:
    def __init__(self, backend: Backend) -> None:
        self._backend = backend

    @property
    def bits(self) -> int:
        return self._backend.bits


def window(w: Wrapper) -> int:
    try:
        return w.bits
    except Exception:
        return 15


class Runner(Protocol):
    def run(self, node) -> int: ...


class Walker:
    def run(self, node) -> int:
        return walk(node)


def through_protocol(r: Runner, node):
    try:
        return r.run(node)
    except Exception:
        return 0


def even(n):
    if n == 0:
        return True
    return odd(n - 1)


def odd(n):
    if n == 0:
        return False
    return even(n - 1)


def parity(n):
    try:
        return even(n)
    except Exception:
        return None


def outer(node):
    return walk(node) + 1


def through_helper(node):
    try:
        return outer(node)
    except Exception:
        return 0


class Visitor:
    def visit(self, node):
        for child in node.children:
            self.visit(child)


class Printer(Visitor):
    def visit(self, node):
        return None


def visited(v: Visitor, node):
    try:
        v.visit(node)
    except Exception:
        return False
    return True


class Shape(ABC):
    @abstractmethod
    def area(self) -> int: ...


class Group(Shape):
    def __init__(self, parts: list[Shape]) -> None:
        self.parts = parts

    def area(self) -> int:
        return sum([part.area() for part in self.parts])


def group_area(group: Group) -> int:
    try:
        return group.area()
    except Exception:
        return 0


@functools.lru_cache(maxsize=None)
def cached_depth(node) -> int:
    return 1 + max([cached_depth(c) for c in node], default=0)


def cached(node):
    try:
        return cached_depth(node)
    except Exception:
        return 0


if FAST:
    def fold(x):
        return fold(x[1:]) if x else 0
else:
    def fold(x):
        return fold(x[:-1]) if x else 0


def folded(x):
    try:
        return fold(x)
    except Exception:
        return 0
"#;

#[test]
fn cycles_are_closed_by_calls_heki_establishes_and_reached_through_any_call() {
    let p = Project::new("eff114_established_cycles");
    p.write("pkg/__init__.py", "")
        .write("pkg/cycles.py", CYCLES);
    let diags = diagnostics(&p, SELECT);
    let path = "pkg/cycles.py";
    assert_eq!(
        found(&diags),
        vec![
            d(path, 19, "measure"),
            d(path, 56, "through_protocol"),
            d(path, 75, "parity"),
            d(path, 86, "through_helper"),
            d(path, 104, "visited"),
            d(path, 125, "group_area"),
            d(path, 137, "cached"),
            d(path, 152, "folded"),
        ]
    );
    for report in diags.iter().filter(|r| r["rule_code"] == "EFF114") {
        assert_eq!(report["certainty"], "heuristic", "{report:#?}");
    }
}

/// A comprehension in a frame of its own (Python 3.11) and a coroutine saved and awaited later
/// close their cycles as a comprehension inlined (3.12) and an awaited call do; a method found by
/// its name on a receiver of unknown class closes none.
const FRAMES: &str = r#"class Node:
    def __init__(self, inner):
        self.inner = inner

    def size(self):
        return self.inner.size()


def node_size(n: Node):
    try:
        return n.size()
    except Exception:
        return 0


def depth(xs):
    return 1 + max([depth(x) for x in xs], default=0)


def measured(xs):
    try:
        return depth(xs)
    except Exception:
        return 0


async def descend(node):
    total = 1
    for child in node.children:
        pending = descend(child)
        total += await pending
    return total


async def walked(node):
    try:
        return await descend(node)
    except Exception:
        return 0
"#;

#[test]
fn comprehension_frames_and_saved_coroutines_close_cycles_on_every_target_version() {
    for version in ["3.11", "3.12"] {
        let p = Project::new(&format!("eff114_frames_{}", version.replace('.', "")));
        p.write("pkg/__init__.py", "")
            .write("pkg/frames.py", FRAMES);
        let diags = diagnostics(
            &p,
            &["--extend-select", "EFF114", "--target-version", version],
        );
        assert_eq!(
            found(&diags),
            vec![
                d("pkg/frames.py", 23, "measured"),
                d("pkg/frames.py", 38, "walked"),
            ],
            "target {version}"
        );
    }
}

/// A base method is summarized once for every receiver, so a call on `self` there reaches each
/// subclass's override. A call cycle that only one subclass's override closes does not reach a
/// call whose receiver cannot be that subclass: through `self`, `super()`, a subscript, a helper
/// of the class, or a parameter annotated with a sibling class. The receiver's own recursive
/// override, the base method itself, and a receiver of the base class still reach it.
const OVERRIDES: &str = r#"class Base:
    def run(self, key):
        return self._load(key)

    def _load(self, key):
        return key

    def guarded(self, key):
        try:
            return self._load(key)
        except Exception:
            return None


class Deep(Base):
    def _load(self, key):
        return self._load(key[1:]) if key else key


class Plain(Base):
    def go(self, key):
        try:
            return self.run(key)
        except Exception:
            return None

    def through_super(self, key):
        try:
            return super().run(key)
        except Exception:
            return None

    def helper(self, key):
        return self.run(key)

    def through_helper(self, key):
        try:
            return self.helper(key)
        except Exception:
            return None


class Recursing(Base):
    def _load(self, key):
        return self._load(key[1:]) if key else key

    def go(self, key):
        try:
            return self.run(key)
        except Exception:
            return None

    def through_super(self, key):
        try:
            return super().run(key)
        except Exception:
            return None


class LazyDict:
    def __getitem__(self, key):
        return self._load(key)

    def _load(self, key):
        return key


class LazyLoader(LazyDict):
    def _load(self, key):
        return key

    def __getitem__(self, key):
        try:
            return super().__getitem__(key)
        except Exception:
            return None

    def lookup(self, key):
        try:
            return self[key]
        except Exception:
            return None


class AvailablePackages(LazyDict):
    def _load(self, key):
        return self._load(key[1:]) if key else key


class Unrolled(LazyDict):
    def _load(self, key):
        return self._load(key[1:]) if key else key

    def __getitem__(self, key):
        try:
            return super().__getitem__(key)
        except Exception:
            return None


def plain_caller(loader: Plain, key):
    try:
        return loader.helper(key)
    except Exception:
        return None


def base_caller(loader: Base, key):
    try:
        return loader.run(key)
    except Exception:
        return None
"#;

#[test]
fn a_cycle_only_another_subclass_closes_is_not_reached_through_a_receiver_unrelated_to_it() {
    let p = Project::new("eff114_subclass_overrides");
    p.write("pkg/__init__.py", "")
        .write("pkg/loaders.py", OVERRIDES);
    let diags = diagnostics(&p, SELECT);
    let path = "pkg/loaders.py";
    assert_eq!(
        found(&diags),
        vec![
            d(path, 11, "Base.guarded"),
            d(path, 50, "Recursing.go"),
            d(path, 56, "Recursing.through_super"),
            d(path, 97, "Unrolled.__getitem__"),
            d(path, 111, "base_caller"),
        ]
    );
}

/// A base method whose call on `self` runs a subclass's override that comes back to it is on a
/// call cycle only for a receiver that can be that subclass: through a sibling's method, a
/// parameter annotated with a sibling, or `super()` in a sibling, the cycle never runs. A
/// receiver of the subclass or of the base class still reaches it, and so does the recursion of
/// the receiver's own class.
const CLOSED_BY_AN_OVERRIDE: &str = r#"class Base:
    def run(self, key):
        return self.step(key)

    def step(self, key):
        return key


class Recursive(Base):
    def step(self, key):
        return self.run(key[1:]) if key else key

    def go(self, key):
        try:
            return self.run(key)
        except Exception:
            return None


class Other(Base):
    def go(self, key):
        try:
            return self.run(key)
        except Exception:
            return None

    def through_super(self, key):
        try:
            return super().run(key)
        except Exception:
            return None


def other_caller(o: Other, key):
    try:
        return o.run(key)
    except Exception:
        return None


def recursive_caller(r: Recursive, key):
    try:
        return r.run(key)
    except Exception:
        return None


def base_caller(b: Base, key):
    try:
        return b.run(key)
    except Exception:
        return None


def recursive_helper(r: Recursive, key):
    return r.run(key)


def other_helper(o: Other, key):
    return o.run(key)


def through_recursive_helper(r: Recursive, key):
    try:
        return recursive_helper(r, key)
    except Exception:
        return None


def through_other_helper(o: Other, key):
    try:
        return other_helper(o, key)
    except Exception:
        return None
"#;

#[test]
fn a_cycle_a_subclass_closes_through_a_base_method_is_on_it_only_for_that_subclass() {
    let p = Project::new("eff114_closed_by_an_override");
    p.write("pkg/__init__.py", "")
        .write("pkg/steps.py", CLOSED_BY_AN_OVERRIDE);
    let diags = diagnostics(&p, SELECT);
    let path = "pkg/steps.py";
    assert_eq!(
        found(&diags),
        vec![
            d(path, 16, "Recursive.go"),
            d(path, 44, "recursive_caller"),
            d(path, 51, "base_caller"),
            d(path, 66, "through_recursive_helper"),
        ]
    );
    assert!(
        at(&diags, path, 51)["message"]
            .as_str()
            .unwrap()
            .contains("the recursion of `Base.run`")
    );
    // A helper holding the subclass reaches the override, the helper of the sibling does not.
    let chain: Vec<&str> = at(&diags, path, 66)["related"].as_array().unwrap()[1..]
        .iter()
        .map(|r| r["message"].as_str().unwrap())
        .collect();
    assert_eq!(chain, vec!["`recursive_helper` calls `Base.run`"]);
}

/// The base method `run` calls three methods on `self`, and each of `n` subclasses overrides
/// one of them (six at most to a method, as a call resolves to a few implementations only) to
/// call `run` back. `run` is then on a cycle through each of them, so its receiver tells which
/// closes it: the sibling's `go` is silent.
fn closed_by_overrides(n: usize) -> String {
    let mut src = String::from(
        "class Base:\n    def run(self, key):\n        self.step0(key)\n        self.step1(key)\n        self.step2(key)\n\n",
    );
    for j in 0..3 {
        src += &format!("    def step{j}(self, key):\n        return key\n\n");
    }
    src += "\n";
    for k in 0..n {
        src += &format!(
            "class C{k}(Base):\n    def step{}(self, key):\n        return self.run(key[1:]) if key else key\n\n\n",
            k / 6
        );
    }
    src += "class Sibling(Base):\n    def go(self, key):\n        try:\n            return self.run(key)\n        except Exception:\n            return None\n\n\n";
    src += "def closed(c: C0, key):\n    try:\n        return c.run(key)\n    except Exception:\n        return None\n";
    src
}

#[test]
fn a_cycle_more_than_sixteen_overrides_close_is_on_for_every_receiver() {
    let reported = |n: usize| -> Vec<String> {
        let p = Project::new(&format!("eff114_closed_by_{n}_overrides"));
        p.write("pkg/__init__.py", "")
            .write("pkg/steps.py", &closed_by_overrides(n));
        found(&diagnostics(&p, SELECT))
            .into_iter()
            .map(|(_, _, qualname)| qualname)
            .collect()
    };
    assert_eq!(reported(16), vec!["closed"]);
    // Past the sixteen ways a function keeps, `run` is taken to be on the cycle whatever its
    // parameters are, as the sibling is a receiver of it.
    assert_eq!(reported(17), vec!["Sibling.go", "closed"]);
}

/// A lazy mapping whose `__getitem__` loads a key through `self._load`, in three modules: a
/// package list whose `_load` runs a recursion, and a loader whose `_load` runs another one
/// that the loader's own `__getitem__` reaches through `super()`.
fn lazy_mappings(p: &Project) {
    p.write("pkg/__init__.py", "")
        .write(
            "pkg/lazy.py",
            r#"class LazyDict:
    def __getitem__(self, key):
        return self._load(key)

    def _load(self, key):
        return key
"#,
        )
        .write(
            "pkg/loader.py",
            r#"from pkg.lazy import LazyDict


class LazyLoader(LazyDict):
    def _load(self, key):
        return self._reload(key)

    def _reload(self, mod):
        for sub in mod.children:
            self._reload(sub)
        return mod

    def __getitem__(self, key):
        return super().__getitem__(key)


def close(loader: LazyLoader, key):
    try:
        return loader[key]
    except Exception:
        return None
"#,
        )
        .write(
            "pkg/yumpkg.py",
            r#"from pkg.lazy import LazyDict


def decode(data):
    if isinstance(data, dict):
        return {k: decode(v) for k, v in data.items()}
    return data


class AvailablePackages(LazyDict):
    def _load(self, key):
        return decode(key)


def available(packages: AvailablePackages, key):
    try:
        return packages[key]
    except Exception:
        return None
"#,
        );
}

#[test]
fn a_lazy_mapping_chain_goes_down_the_receivers_own_recursion() {
    let p = Project::new("eff114_lazy_mapping_own_recursion");
    lazy_mappings(&p);
    let diags = diagnostics(&p, SELECT);
    assert_eq!(
        found(&diags),
        vec![
            d("pkg/loader.py", 20, "close"),
            d("pkg/yumpkg.py", 18, "available")
        ]
    );
    let calls = |path: &str, line: u64| -> Vec<String> {
        at(&diags, path, line)["related"].as_array().unwrap()[1..]
            .iter()
            .map(|r| r["message"].as_str().unwrap().to_owned())
            .collect()
    };
    assert!(
        at(&diags, "pkg/loader.py", 20)["message"]
            .as_str()
            .unwrap()
            .contains("the recursion of `LazyLoader._reload` below `LazyLoader.__getitem__`")
    );
    assert_eq!(
        calls("pkg/loader.py", 20),
        vec![
            "`LazyLoader.__getitem__` calls `LazyDict.__getitem__`",
            "`LazyDict.__getitem__` calls `LazyLoader._load`",
            "`LazyLoader._load` calls `LazyLoader._reload`",
        ]
    );
    // The package list's own receiver runs the package list's recursion.
    assert_eq!(
        calls("pkg/yumpkg.py", 18),
        vec![
            "`LazyDict.__getitem__` calls `AvailablePackages._load`",
            "`AvailablePackages._load` calls `decode`",
        ]
    );
}

/// Clauses that bind the exception and hand it on, on every path (passed to a call, stored,
/// formatted into a value that is stored or returned, returned, yielded), next to clauses that
/// drop it on a path: no binding, a local name only, `del`, its text kept in a local, a method of
/// the exception itself, a container that is dropped, a branch that returns without it, and a
/// merge returned whose other side is `None`. A merge whose other side comes only after the
/// exception was logged hands it on, so does a loop whose test passes it on before the body sets
/// `None`, and so does text built from it in a loop. A
/// clause logging it on one path only and returning an exit status is a CLI boundary.
const HANDED_ON: &str = r#"import logging
from typing import Any

logger = logging.getLogger(__name__)
LAST_ERROR = None


def depth(node: Any) -> int:
    return 1 + max((depth(child) for child in node.get("children", [])), default=0)


def swallowed(node):
    try:
        return depth(node)
    except Exception:
        return None


def collected(nodes, failures):
    found = []
    for node in nodes:
        try:
            found.append(depth(node))
        except Exception as exc:
            failures.append(f"{type(exc).__name__}: {exc}")
    return found


class Outcome:
    def __init__(self, error):
        self.error = error


def outcome(node):
    try:
        depth(node)
    except Exception as error:
        return Outcome(error)
    return Outcome(None)


def main(node):
    try:
        depth(node)
    except Exception as error:
        print(f"error: {error}")
        return 1
    return 0


def skipped(nodes):
    found = []
    for node in nodes:
        try:
            found.append(depth(node))
        except Exception as exc:
            continue
    return found


def bound_to_underscore(node):
    try:
        return depth(node)
    except Exception as exc:
        _ = exc
        return None


def deleted(node):
    try:
        return depth(node)
    except Exception as exc:
        del exc
        return None


def text_kept_locally(node):
    try:
        return depth(node)
    except Exception as exc:
        message = str(exc)
        return None


def noted(node):
    try:
        return depth(node)
    except Exception as exc:
        exc.add_note("while measuring")
        return None


def listed_and_dropped(node):
    try:
        return depth(node)
    except Exception as exc:
        errors = [exc]
        return None


def one_branch_drops(node, failures):
    try:
        return depth(node)
    except Exception as exc:
        if isinstance(exc, KeyError):
            return None
        failures.append(repr(exc))
        return None


def returned(node):
    try:
        return depth(node)
    except Exception as exc:
        return exc


class Walker:
    def measure(self, node):
        try:
            return depth(node)
        except Exception as exc:
            self.error = exc
            return None


def logged_at_debug(node):
    try:
        return depth(node)
    except Exception as exc:
        logger.debug("depth failed: %s", exc)
        return None


def formatted(node, failures):
    try:
        return depth(node)
    except Exception as exc:
        failures.append("{}: {}".format(type(exc).__name__, exc))
        return None


def both_branches(node, failures):
    try:
        return depth(node)
    except Exception as exc:
        if isinstance(exc, KeyError):
            failures.append(f"missing {exc.args[0]}")
        else:
            failures.append(repr(exc))
        return None


def kept_globally(node):
    global LAST_ERROR
    try:
        return depth(node)
    except Exception as exc:
        LAST_ERROR = exc
        return None


def kept_in_enclosing(node):
    error = None

    def measure():
        nonlocal error
        try:
            return depth(node)
        except Exception as exc:
            error = exc
            return None

    return measure(), error


def keyed(node, failures):
    try:
        return depth(node)
    except Exception as exc:
        failures[id(node)] = exc
        return None


def yielded(nodes):
    for node in nodes:
        try:
            yield depth(node)
        except Exception as exc:
            yield exc


def renamed(node, failures):
    try:
        return depth(node)
    except Exception as exc:
        err = exc
        failures.append(err)
        return None


def merged(node, failures, verbose):
    try:
        return depth(node)
    except Exception as exc:
        if verbose:
            err = exc
        else:
            err = str(exc)
        failures.append(err)
        return None


def status_logged_on_one_path(node, log, verbose):
    try:
        print(depth(node))
    except Exception as exc:
        if verbose:
            log.error("cannot measure: %s", exc)
        return 1
    return 0


def status_formatted_on_one_path(node, log, verbose):
    try:
        print(depth(node))
    except Exception as exc:
        if verbose:
            log.warning(f"cannot measure: {exc!r}")
        return 1
    return 0

def merged_with_none(node, verbose):
    try:
        return depth(node)
    except Exception as exc:
        result = exc if verbose else None
        return result


def merge_built_into_a_pair(node, verbose):
    try:
        return depth(node)
    except Exception as exc:
        first = exc if verbose else None
        return (first, first)


def merged_after_logging(node, verbose):
    try:
        return depth(node)
    except Exception as exc:
        if verbose:
            logger.warning("failed: %s", exc)
            result = None
        else:
            result = exc
        return result


def retried_with_the_error(node, retry):
    try:
        return depth(node)
    except Exception as exc:
        error = exc
        while retry(error):
            error = None
        return None


def text_built_in_a_loop(node, parts):
    try:
        return depth(node)
    except Exception as exc:
        text = str(exc)
        for part in parts:
            text = text + part
        logger.warning(text)
        return None
"#;

/// Clauses binding the exception in a module body: the name is a global Python deletes at the
/// end of the clause, so binding it there hands nothing on, while another global keeps it.
const HANDED_ON_MODULE: &str = r#"from handed_on import depth

TREE = {"children": []}

try:
    DEPTH = depth(TREE)
except Exception as exc:
    DEPTH = None

try:
    DEPTH = depth(TREE)
except Exception as exc:
    LAST_ERROR = exc
"#;

#[test]
fn a_clause_handing_the_exception_on_on_every_path_is_not_reported() {
    let p = Project::new("eff114_handed_on");
    p.write("handed_on.py", HANDED_ON)
        .write("module_body.py", HANDED_ON_MODULE);
    let reported: Vec<String> = found(&diagnostics(&p, SELECT))
        .into_iter()
        .map(|(path, _, qualname)| format!("{path}:{qualname}"))
        .collect();
    assert_eq!(
        reported,
        [
            "handed_on.py:swallowed",
            "handed_on.py:skipped",
            "handed_on.py:bound_to_underscore",
            "handed_on.py:deleted",
            "handed_on.py:text_kept_locally",
            "handed_on.py:noted",
            "handed_on.py:listed_and_dropped",
            "handed_on.py:one_branch_drops",
            "handed_on.py:merged_with_none",
            "handed_on.py:merge_built_into_a_pair",
            "module_body.py:<module>",
        ]
    );
}

// Redirect.step can reach Base.run, and Base.run can reach Redirect.step,
// but the Plain instance on the way back cannot dispatch to Redirect.
#[test]
fn a_call_back_on_an_incompatible_receiver_does_not_close_a_cycle() {
    let p = Project::new("eff114_incompatible_receiver");
    p.write(
        "app.py",
        r#"class Base:
    def run(self, key):
        return self.step(key)

    def step(self, key):
        return key


class Plain(Base):
    pass


class Redirect(Base):
    def step(self, key):
        return Plain().run(key)


class Recursive(Base):
    def step(self, key):
        return self.run(key[1:]) if key else key


def redirected(value: Redirect, key):
    try:
        return value.step(key)
    except Exception:
        return None


def recursive(value: Recursive, key):
    try:
        return value.step(key)
    except Exception:
        return None
"#,
    );
    let diags = diagnostics(&p, SELECT);
    assert_eq!(found(&diags), vec![d("app.py", 33, "recursive")]);
}
