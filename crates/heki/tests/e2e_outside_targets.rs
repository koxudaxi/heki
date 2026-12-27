//! Owner-contract targets naming symbols outside the project, end to end through the real
//! binary: a full dotted name (`sys._getframe`) and `<external>.<name>`, the members of every
//! module and class outside the project, which a glob leaves out of when they are public API
//! though they start with an underscore. Calls and reads are judged at the symbol heki resolves
//! them to, and the unmatched-entries check does not call such a target unmatched when the
//! project uses it, nor when it names code outside the project that heki cannot list.

mod common;

use common::Project;
use serde_json::Value;

/// `(line, code, function, target)` of every diagnostic, sorted, and the warnings.
fn found(p: &Project) -> (Vec<(u64, String, String, String)>, String) {
    let (code, stdout, stderr) = p.check(&["--output-format", "json"]);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    let diags: Vec<Value> = common::of_rules(serde_json::from_str(&stdout).unwrap());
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
    (out, stderr)
}

fn at(line: u64, code: &str, func: &str, target: &str) -> (u64, String, String, String) {
    (line, code.to_owned(), func.to_owned(), target.to_owned())
}

/// The shape datamodel-code-generator reported: a module of a layer that must use no private
/// member of another module calls `sys._getframe` and hands it on; `_replace` of a named tuple
/// is public API.
#[test]
fn a_full_name_targets_a_symbol_outside_the_project() {
    let p = Project::new("outside_targets_repro");
    p.write(
        "pyproject.toml",
        r#"[project]
name = "h3"
version = "0"
requires-python = ">=3.11"

[tool.heki.lint]
select = ["MUT203", "MUT204", "MUT206", "MUT207"]

[[tool.heki.call-owners]]
name = "outside-private-call"
targets = ["sys._getframe", "*._*"]
forbidden-callers = ["pkg.parser._pipeline"]
attribution = "lexical"

[[tool.heki.read-owners]]
name = "outside-private-read"
targets = ["sys._getframe", "*._*"]
forbidden-readers = ["pkg.parser._pipeline"]
attribution = "lexical"
"#,
    )
    .write("pkg/__init__.py", "")
    .write("pkg/parser/__init__.py", "")
    .write(
        "pkg/parser/_pipeline.py",
        r#"import sys
from collections import namedtuple

Pair = namedtuple("Pair", "a b")


def caller_frame() -> str:
    return sys._getframe(2).f_code.co_name


def frame_function() -> object:
    return sys._getframe


def public_api(pair: Pair) -> Pair:
    return pair._replace(a=1)
"#,
    );
    let (diags, warnings) = found(&p);
    assert_eq!(
        diags,
        vec![
            at(8, "MUT204", "caller_frame", "sys._getframe"),
            at(12, "MUT203", "frame_function", "sys._getframe"),
        ]
    );
    assert!(!warnings.contains("sys._getframe"), "{warnings}");
}

const COMPAT: &str = "from sys import _getframe\n\n__all__ = [\"_getframe\"]\n";

const USE: &str = r#"import enum
import os
import sys
import typing
from collections import namedtuple
from sys import _getframe as getframe

from pkg.compat import _getframe

Pair = namedtuple("Pair", "a b")


def reexported() -> str:
    return _getframe(1).f_code.co_name


def aliased() -> str:
    return getframe(1).f_code.co_name


def bound_then_called() -> str:
    frame = getframe
    return frame(1).f_code.co_name


def local_import() -> str:
    from sys import _getframe as frame

    return frame(1).f_code.co_name


def private_call() -> None:
    os._exit(0)


def public() -> str:
    return os.getcwd()


def dunder() -> object:
    return sys.__stdout__


def sunder() -> object:
    return enum.Enum._missing_, enum.Enum._name_, enum.Enum._value_


def namedtuple_api() -> object:
    nt = typing.NamedTuple
    return nt._make, nt._asdict, nt._replace, nt._fields, nt._field_defaults


def pair_api(pair: Pair) -> Pair:
    return pair._replace(a=1)
"#;

fn external_project(name: &str, read_targets: &str) -> Project {
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        &format!(
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT203\", \"MUT204\"]\n\n[[tool.heki.call-owners]]\nname = \"calls\"\ntargets = [\"<external>._*\"]\nforbidden-callers = [\"pkg.parser.*\"]\n\n[[tool.heki.read-owners]]\nname = \"reads\"\ntargets = {read_targets}\nforbidden-readers = [\"pkg.parser.*\"]\n"
        ),
    )
    .write("pkg/__init__.py", "")
    .write("pkg/compat.py", COMPAT)
    .write("pkg/parser/__init__.py", "")
    .write("pkg/parser/use.py", USE);
    p
}

/// `<external>._*` names the private members of modules and classes outside the project, at
/// the symbol a call or a read resolves to: through `from sys import _getframe`, an alias, and a
/// project module re-exporting it. An import binding it is a read, at the import (`<module>`,
/// in `pkg.parser.use`; `pkg.compat` is no forbidden reader); a name loaded only to be called is
/// the call's, one bound to a local first is read there. Public names, dunder and sunder names,
/// and the `namedtuple` API are left out. Written out, `<external>._replace` names that name.
#[test]
fn external_members_are_the_private_members_outside_the_project() {
    let (diags, warnings) = found(&external_project("external_members", "[\"<external>._*\"]"));
    let getframe = "sys._getframe";
    assert_eq!(
        diags,
        vec![
            at(6, "MUT203", "<module>", getframe),
            at(8, "MUT203", "<module>", getframe),
            at(14, "MUT204", "reexported", getframe),
            at(18, "MUT204", "aliased", getframe),
            at(22, "MUT203", "bound_then_called", getframe),
            at(23, "MUT204", "bound_then_called", getframe),
            at(27, "MUT203", "local_import", getframe),
            at(29, "MUT204", "local_import", getframe),
            at(33, "MUT204", "private_call", "os._exit"),
        ]
    );
    assert!(warnings.is_empty(), "{warnings}");
    let (diags, _) = found(&external_project(
        "external_members_written",
        "[\"<external>._replace\", \"<external>.__stdout__\"]",
    ));
    let reads: Vec<_> = diags.iter().filter(|d| d.1 == "MUT203").collect();
    assert_eq!(
        reads,
        vec![
            &at(41, "MUT203", "dunder", "sys.__stdout__"),
            &at(50, "MUT203", "namedtuple_api", "typing.NamedTuple._replace"),
        ]
    );
}

/// A target naming code outside the project is matched when the project uses it, and is not
/// judged when nothing does but its first name is a module outside the project (of the standard
/// library, or one the project imports) or it is an `<external>` entry. A misspelled class is
/// still reported.
#[test]
fn outside_targets_are_no_unmatched_entries() {
    let targets = "[\"sys._getframe\", \"os._exit\", \"yaml._private\", \"<external>._x*\", \"Feild.removed\"]";
    let p = external_project("external_unmatched", targets);
    p.write(
        "pkg/loader.py",
        "import yaml\n\n\ndef load(text):\n    return yaml.safe_load(text)\n",
    );
    let (_, warnings) = found(&p);
    let warned: Vec<&str> = warnings
        .lines()
        .filter(|l| l.starts_with("warning:") || l.starts_with("error:"))
        .collect();
    assert_eq!(
        warned,
        vec![
            "error: `targets` entry `Feild.removed` of read-owners `reads` (from pyproject.toml:14; contract at pyproject.toml:12) names no class in the analyzed files"
        ],
        "{warnings}"
    );
}

/// `<external>` takes one name after it; a bare `<external>` is no `Class.attr` either.
#[test]
fn a_misplaced_external_holder_is_a_configuration_error() {
    for (target, needle) in [
        (
            "<external>.os._exit",
            "`<external>` stands for every module and class outside the project",
        ),
        (
            "pkg.<external>._x",
            "`<external>` stands for every module and class outside the project",
        ),
        (
            "<external>",
            "invalid read-owners target `<external>` (expected `Class.attr`)",
        ),
    ] {
        let p = external_project("external_bad", &format!("[\"{target}\"]"));
        let (code, stdout, stderr) = p.check(&[]);
        assert_eq!(code, 2, "{target}: {stdout}{stderr}");
        assert!(stderr.contains(needle), "{target}: {stderr}");
    }
}

/// An effect boundary's `forbid-calls` takes `<external>._*` too, and its report names the entry.
#[test]
fn a_boundary_forbids_calling_external_private_members() {
    let p = external_project("external_boundary", "[\"pkg.compat.Unused.x\"]");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"EFF201\"]\n\n[[tool.heki.effect-boundaries]]\nname = \"no-private\"\nscopes = [\"pkg.parser.use.private_call\", \"pkg.parser.use.public\"]\nforbid-calls = [\"<external>._*\"]\n",
    );
    let (diags, _) = found(&p);
    assert_eq!(
        diags,
        vec![at(33, "EFF201", "private_call", "<external>._*")]
    );
}

/// Contracts on symbols outside the project, each with its allowed functions: `pkg.frames`
/// calls and reads `sys._getframe`, `pkg.exits` calls `os._exit` and also `sys._getframe`.
fn allowed_outside_project() -> Project {
    let p = Project::new("outside_allowed_examples");
    p.write(
        "pyproject.toml",
        r#"[project]
name = "t"

[tool.heki.lint]
select = ["MUT203", "MUT204"]

[[tool.heki.call-owners]]
name = "frames"
targets = ["sys._getframe"]
allowed-callers = ["pkg.frames.*"]

[[tool.heki.call-owners]]
name = "exits"
targets = ["os._exit"]
allowed-callers = ["pkg.exits.*"]

[[tool.heki.read-owners]]
name = "frame-reads"
targets = ["sys._getframe"]
allowed-readers = ["pkg.frames.*"]
"#,
    )
    .write("pkg/__init__.py", "")
    .write(
        "pkg/frames.py",
        "import sys\n\n\ndef caller() -> str:\n    return sys._getframe(1).f_code.co_name\n\n\ndef frame_function() -> object:\n    return sys._getframe\n",
    )
    .write(
        "pkg/exits.py",
        "import os\nimport sys\n\n\ndef quit_now() -> None:\n    sys._getframe(0)\n    os._exit(0)\n",
    )
    .write(
        "pkg/other.py",
        "import os\nimport sys\n\n\ndef bad_call() -> str:\n    return sys._getframe(1).f_code.co_name\n\n\ndef bad_read() -> object:\n    return sys._getframe\n\n\ndef bad_exit() -> None:\n    os._exit(1)\n",
    );
    p
}

/// A report on a symbol outside the project names the allowed functions that use it the same
/// way today: the allowed callers calling it, not an allowed reader only reading it, nor a
/// function another contract allows; the allowed readers reading it.
#[test]
fn reports_on_outside_symbols_name_the_allowed_functions_using_them() {
    let p = allowed_outside_project();
    let (code, stdout, stderr) = p.check(&["--output-format", "json"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let found: Vec<(String, u64, String, Vec<String>)> = diags
        .iter()
        .map(|d| {
            let examples = d["allowed_examples"].as_array().unwrap();
            (
                d["path"].as_str().unwrap().to_owned(),
                d["line"].as_u64().unwrap(),
                d["rule_code"].as_str().unwrap().to_owned(),
                examples
                    .iter()
                    .map(|e| e["fqn"].as_str().unwrap().to_owned())
                    .collect(),
            )
        })
        .collect();
    let report = |path: &str, line: u64, code: &str, example: &str| {
        (
            path.to_owned(),
            line,
            code.to_owned(),
            vec![example.to_owned()],
        )
    };
    assert_eq!(
        found,
        vec![
            report("pkg/exits.py", 6, "MUT204", "pkg.frames.caller"),
            report("pkg/other.py", 6, "MUT204", "pkg.frames.caller"),
            report("pkg/other.py", 10, "MUT203", "pkg.frames.frame_function"),
            report("pkg/other.py", 14, "MUT204", "pkg.exits.quit_now"),
        ]
    );
}

/// `heki inspect` gives a function no call-target role of an `<external>` target, which names
/// symbols outside the project only, also when its name matches the target's last name.
#[test]
fn an_external_target_names_no_project_function() {
    let p = external_project("external_roles", "[\"<external>._*\"]");
    p.write(
        "pkg/parser/helpers.py",
        "def _private() -> None:\n    pass\n",
    );
    let (code, stdout, stderr) = p.heki(&[
        "inspect",
        "pkg.parser.helpers._private",
        "--output-format",
        "json",
    ]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    let report: Value = serde_json::from_str(&stdout).unwrap();
    let roles: Vec<(&str, Vec<&str>)> = report["contracts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| {
            let roles = c["roles"].as_array().unwrap();
            (
                c["kind"].as_str().unwrap(),
                roles.iter().map(|r| r.as_str().unwrap()).collect(),
            )
        })
        .collect();
    assert_eq!(
        roles,
        vec![
            ("read-owners", vec!["forbidden-reader"]),
            ("call-owners", vec!["forbidden-caller"]),
        ]
    );
}

/// Two library classes, each imported under its public name (`public`) and from the module that
/// defines it (`defining`): one of the standard library, and one of a bundled package.
const BOTH_NAMES: &str = r#"import json
from json.decoder import JSONDecoder
from pathlib import Path

import openpyxl
from openpyxl.workbook.workbook import Workbook


def public(text: str, book: openpyxl.Workbook) -> None:
    json.JSONDecoder().decode(text)
    book.save(text)


def defining(text: str, book: Workbook) -> None:
    JSONDecoder().decode(text)
    book.save(text)


def other(path: Path, book: openpyxl.Workbook) -> None:
    path.read_text()
    book.close()
    json.JSONEncoder().encode("x")
"#;

/// A project whose `pkg/uses.py` is [`BOTH_NAMES`], with `config` after the selection.
fn both_names(name: &str, config: &str) -> Project {
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        &format!(
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\n\
             select = [\"MUT203\", \"MUT204\", \"EFF201\"]\n\n{config}"
        ),
    )
    .write("pkg/__init__.py", "")
    .write("pkg/api.py", "def run() -> None: ...\n")
    .write("pkg/uses.py", BOTH_NAMES);
    p
}

/// A target names a library class under each name an import gives it: the public name, also for a
/// call through the defining module's, and the other way round, with a glob over its methods too.
/// The report names a literal target as written, and for a glob the symbol the call resolves to.
#[test]
fn a_call_target_names_a_library_class_under_each_of_its_names() {
    for (name, decoder, book) in [
        (
            "outside_class_public",
            "json.JSONDecoder.decode",
            "openpyxl.Workbook.s*",
        ),
        (
            "outside_class_defining",
            "json.decoder.JSONDecoder.decode",
            "openpyxl.workbook.workbook.Workbook.s*",
        ),
    ] {
        let p = both_names(
            name,
            &format!(
                "[[tool.heki.call-owners]]\nname = \"c\"\ntargets = [\"{decoder}\", \"{book}\"]\n\
                 forbidden-callers = [\"pkg.uses\"]\nattribution = \"lexical\"\n"
            ),
        );
        let (got, stderr) = found(&p);
        assert_eq!(
            got,
            vec![
                at(10, "MUT204", "public", decoder),
                at(11, "MUT204", "public", "openpyxl.Workbook.save"),
                at(15, "MUT204", "defining", decoder),
                at(
                    16,
                    "MUT204",
                    "defining",
                    "openpyxl.workbook.workbook.Workbook.save"
                ),
            ],
            "{stderr}"
        );
        assert!(!stderr.contains("names no"), "{stderr}");
    }
}

/// A target naming the class itself names its construction, and an import binding it, under each
/// of its names.
#[test]
fn a_target_naming_a_library_class_counts_each_name_of_it() {
    let p = both_names(
        "outside_class_itself",
        "[[tool.heki.call-owners]]\nname = \"c\"\ntargets = [\"json.JSONDecoder\"]\n\
         forbidden-callers = [\"pkg.uses\"]\nattribution = \"lexical\"\n\n\
         [[tool.heki.read-owners]]\nname = \"r\"\ntargets = [\"openpyxl.Workbook\"]\n\
         forbidden-readers = [\"pkg.uses\"]\nattribution = \"lexical\"\n",
    );
    let (got, stderr) = found(&p);
    let lines = |code: &str| -> Vec<u64> {
        (got.iter().filter(|(_, c, _, _)| c == code))
            .map(|(line, ..)| *line)
            .collect()
    };
    assert_eq!(lines("MUT204"), vec![10, 15], "{got:?}{stderr}");
    assert!(lines("MUT203").contains(&6), "{got:?}{stderr}");
}

/// `forbid-calls` and `allow-calls` of a boundary name a library class alike: a call allowed
/// under one name of the class is allowed where the code imports the other.
#[test]
fn a_boundary_allows_a_library_class_under_each_of_its_names() {
    let boundary = |name: &str, allow: &str| {
        let p = both_names(
            name,
            &format!(
                "[[tool.heki.effect-boundaries]]\nname = \"b\"\nscopes = [\"pkg.uses.*\"]\n\
                 forbid-calls = [\"json.JSONDecoder.decode\"]\nallow-calls = [{allow}]\n"
            ),
        );
        let (got, stderr) = found(&p);
        let lines: Vec<u64> = got.iter().map(|(line, ..)| *line).collect();
        (lines, stderr)
    };
    let (lines, stderr) = boundary("outside_class_boundary", "");
    assert_eq!(lines, vec![10, 15], "{stderr}");
    for (name, allow) in [
        ("outside_class_allow_public", "\"json.JSONDecoder.decode\""),
        (
            "outside_class_allow_defining",
            "\"json.decoder.JSONDecoder.decode\"",
        ),
    ] {
        let (lines, stderr) = boundary(name, allow);
        assert!(lines.is_empty(), "{lines:?}{stderr}");
        assert!(!stderr.contains("names no"), "{stderr}");
    }
}

/// A target whose class no import of the project gives under any name is still an unmatched
/// entry, and so is a method of no class: another name of a class is no name of another.
#[test]
fn a_library_class_the_project_never_uses_is_unmatched_under_each_name() {
    let config = "[[tool.heki.call-owners]]\nname = \"c\"\n\
         targets = [\"openpyxl.workbook.workbook.Workbook.s*\", \"openpyxl.workbook.workbook.Worksheet.save\"]\n\
         forbidden-callers = [\"pkg.*\"]\nattribution = \"lexical\"\n";
    let p = both_names("outside_class_unused", config);
    p.write(
        "pkg/uses.py",
        "def run(text: str) -> str:\n    return text\n",
    );
    let (code, stdout, stderr) = p.heki(&["check"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    for entry in [
        "`targets` entry `openpyxl.workbook.workbook.Workbook.s*`",
        "`targets` entry `openpyxl.workbook.workbook.Worksheet.save`",
    ] {
        assert!(stderr.contains(entry), "{entry}: {stderr}");
    }
}

/// The stubs join names that are other objects at run time, and a contract on one says nothing of
/// the other: the classes of `collections.abc` and `re` and their `typing` names, and
/// `multiprocessing.Queue`, a method making a `multiprocessing.queues.Queue`.
#[test]
fn names_of_different_objects_stay_apart() {
    let targets = "[[tool.heki.read-owners]]\nname = \"r\"\n\
         targets = [\"typing.Mapping\", \"typing.Pattern\", \"typing.NamedTuple\", \"multiprocessing.queues.Queue\"]\n\
         forbidden-readers = [\"pkg.uses\"]\nattribution = \"lexical\"\n";
    let p = both_names("outside_class_objects", targets);
    p.write(
        "pkg/uses.py",
        "import multiprocessing\nimport re\nimport typing\nimport typing_extensions\nfrom collections.abc import Mapping\n\n\n\
         def other(x: object) -> object:\n    return isinstance(x, (Mapping, re.Pattern)) or (multiprocessing.Queue, typing_extensions.NamedTuple)\n\n\n\
         def named(x: object) -> bool:\n    return isinstance(x, typing.Mapping) or isinstance(x, typing.Pattern)\n",
    );
    let (got, stderr) = found(&p);
    assert_eq!(
        got,
        vec![
            at(13, "MUT203", "named", "typing.Mapping"),
            at(13, "MUT203", "named", "typing.Pattern"),
        ],
        "{stderr}"
    );
}

/// A glob in the class name matches the names as written, and neither a project class nor one of
/// another package is the library class whose name theirs ends in: an `allow-calls` entry lets
/// none through.
#[test]
fn an_allowed_library_class_is_no_other_class() {
    let boundary = |forbid: &str, allow: &str| {
        format!(
            "[[tool.heki.effect-boundaries]]\nname = \"b\"\nscopes = [\"pkg.uses.*\", \"json.*\"]\n\
             forbid-calls = [\"{forbid}\"]\nallow-calls = [\"{allow}\"]\n"
        )
    };
    let p = both_names(
        "outside_class_allow_glob",
        &boundary("json.decoder.JSONDecoder.decode", "json.JSONDec*.decode"),
    );
    let (got, stderr) = found(&p);
    let lines: Vec<u64> = got.iter().map(|(line, ..)| *line).collect();
    assert_eq!(lines, vec![15], "{stderr}");

    let p = both_names(
        "outside_class_allow_vendored",
        &boundary("vendor.json.decoder.JSONDecoder", "json.JSONDecoder"),
    );
    p.write(
        "pkg/uses.py",
        "from vendor.json.decoder import JSONDecoder\n\n\n\
         def run() -> object:\n    return JSONDecoder()\n",
    );
    let (got, stderr) = found(&p);
    let lines: Vec<u64> = got.iter().map(|(line, ..)| *line).collect();
    assert_eq!(lines, vec![5], "{stderr}");

    let p = both_names(
        "outside_class_allow_project",
        &boundary("json.JSONDecoder", "json.decoder.JSONDecoder"),
    );
    p.write("pkg/uses.py", "").write(
        "json.py",
        "class JSONDecoder:\n    def __init__(self) -> None:\n        self.active = True\n\n\n\
         def run() -> JSONDecoder:\n    return JSONDecoder()\n",
    );
    let (got, stderr) = found(&p);
    let lines: Vec<u64> = got.iter().map(|(line, ..)| *line).collect();
    assert_eq!(lines, vec![7], "{stderr}");
}

/// `forbid-reads` and `allow-reads` of a boundary name a library class under each of its names.
#[test]
fn a_boundary_reads_a_library_class_under_each_of_its_names() {
    let lines = |name: &str, allow: &str| {
        let p = both_names(
            name,
            &format!(
                "[[tool.heki.effect-boundaries]]\nname = \"b\"\nscopes = [\"pkg.uses.*\"]\n\
                 forbid-reads = [\"json.decoder.JSONDecoder\"]\nallow-reads = [{allow}]\n"
            ),
        );
        p.write(
            "pkg/uses.py",
            "import json\n\n\ndef handed() -> object:\n    return json.JSONDecoder\n",
        );
        let (got, stderr) = found(&p);
        (
            got.iter().map(|(line, ..)| *line).collect::<Vec<_>>(),
            stderr,
        )
    };
    let (found_lines, stderr) = lines("outside_class_reads", "");
    assert_eq!(found_lines, vec![5], "{stderr}");
    let (found_lines, stderr) = lines("outside_class_reads_allowed", "\"json.JSONDecoder\"");
    assert!(found_lines.is_empty(), "{stderr}");
}

/// An `allow-calls` entry that allows a call under another name of its class is no unused
/// allowance.
#[test]
fn an_allowance_used_under_another_name_of_the_class_is_used() {
    let config = |allow: &str| {
        format!(
            "[[tool.heki.effect-boundaries]]\nname = \"b\"\nscopes = [\"pkg.uses.public\"]\n\
             forbid-calls = [\"json.JSONDecoder.decode\"]\nallow-calls = [\"{allow}\"]\n\
             unused-allowances = \"error\"\n"
        )
    };
    for (name, allow, used) in [
        (
            "outside_class_used",
            "json.decoder.JSONDecoder.decode",
            true,
        ),
        (
            "outside_class_not_used",
            "json.encoder.JSONEncoder.encode",
            false,
        ),
    ] {
        let (got, stderr) = found(&both_names(name, &config(allow)));
        assert_eq!(got.is_empty(), used, "{got:?}{stderr}");
        assert_eq!(!stderr.contains("allowed no access"), used, "{stderr}");
    }
}

/// With `unmatched-contract-entries = "error"`, a read target naming a method the files only call
/// names no read, under the other name of its class too.
#[test]
fn a_read_target_only_called_under_another_name_of_the_class_is_unmatched() {
    for (name, target) in [
        ("outside_class_called_public", "json.JSONDecoder.decode"),
        (
            "outside_class_called_defining",
            "json.decoder.JSONDecoder.decode",
        ),
    ] {
        let p = both_names(
            name,
            &format!(
                "[[tool.heki.read-owners]]\nname = \"r\"\ntargets = [\"{target}\"]\n\
                 forbidden-readers = [\"pkg.uses\"]\n"
            ),
        );
        let toml = p.read("pyproject.toml").replace(
            "[tool.heki.lint]\n",
            "[tool.heki.lint]\nunmatched-contract-entries = \"error\"\n",
        );
        p.write("pyproject.toml", &toml).write(
            "pkg/uses.py",
            "import json\n\n\ndef run(text: str) -> object:\n    return json.JSONDecoder().decode(text)\n",
        );
        let (code, stdout, stderr) = p.heki(&["check"]);
        assert_eq!(code, 1, "{stdout}{stderr}");
        assert!(
            stderr.contains(&format!("`targets` entry `{target}`"))
                && stderr.contains("only calls of it"),
            "{stderr}"
        );
    }
}

/// Methods, a nested function, and a function named like modules of the standard library, and a
/// class named like one.
const NAMED_LIKE_MODULES: &str = r#"import time


class Planner:
    def resource(self, names: list[str]) -> list[str]:
        def key(name: str) -> str:
            return name[1:]

        return sorted(names, key=key)

    def time(self) -> int:
        return 1

    def requests(self) -> int:
        return 1


class select:
    def poll(self) -> int:
        return 1


class Queue:
    def queue(self) -> int:
        return 1


def calendar() -> int:
    return 3


def plan(names: list[str]) -> list[str]:
    planner = Planner()
    planner.time()
    time.sleep(1)
    planner.requests()
    select().poll()
    Queue().queue()
    calendar()
    return planner.resource(names)
"#;

/// The lines of [`NAMED_LIKE_MODULES`] with a report under `contract`, whose `{}` is `entry`.
fn lines_of(p: &Project, contract: &str, entry: &str) -> Vec<u64> {
    p.write("heki.toml", &contract.replace("{}", entry));
    let (diags, _) = found(p);
    diags.into_iter().map(|(line, ..)| line).collect()
}

/// An entry starting with a module outside the project names the members of that module alone,
/// not a method, a function, or a nested function whose dotted name holds the module's name. An
/// entry of one name, one with a leading glob, one starting with a class, and one starting with
/// a name no file imports keep their meaning.
#[test]
fn an_entry_starting_with_a_module_outside_the_project_names_its_members_alone() {
    let p = Project::new("outside_targets_module_names");
    p.write("pkg/__init__.py", "")
        .write("pkg/plan.py", NAMED_LIKE_MODULES);
    let owners =
        "[[call-owners]]\nname = \"c\"\ntargets = [\"{}\"]\nforbidden-callers = [\"pkg.*\"]\n";
    let boundary =
        "[[effect-boundaries]]\nname = \"b\"\nscopes = [\"pkg.*\"]\nforbid-calls = [\"{}\"]\n";
    let allowed = "[[effect-boundaries]]\nname = \"a\"\nscopes = [\"pkg.plan.plan\"]\nforbid-calls = [\"Planner.time\", \"pkg.plan.calendar\", \"select\"]\nallow-calls = [\"{}\"]\n";
    for contract in [owners, boundary] {
        for (entry, lines) in [
            ("resource.*", vec![]),
            ("calendar.*", vec![]),
            ("queue.*", vec![]),
            ("time.*", vec![35]),
            ("time.sleep", vec![35]),
            ("requests.*", vec![36]),
            ("select.*", vec![37, 37]),
            ("Queue.*", vec![38, 38]),
            ("calendar", vec![39]),
            ("*.time", vec![34]),
        ] {
            let mut found = lines_of(&p, contract, entry);
            // An effect boundary reports one entry of a function once.
            found.dedup();
            let mut lines = lines.clone();
            lines.dedup();
            assert_eq!(found, lines, "{entry}: {contract}");
        }
    }
    for (entry, lines) in [
        ("sys.*", vec![34, 37, 39]),
        ("time.*", vec![34, 37, 39]),
        ("calendar.*", vec![34, 37, 39]),
        ("select.*", vec![34, 39]),
        ("Planner.time", vec![37, 39]),
        ("calendar", vec![34, 37]),
    ] {
        assert_eq!(lines_of(&p, allowed, entry), lines, "allow-calls {entry}");
    }
    // A file importing the module says that the name is its own, by name too. An import whose
    // first name is computed tells of no module.
    for (import, lines) in [
        ("importlib.import_module(name)", vec![36]),
        ("importlib.import_module(f\"requests{name}\")", vec![36]),
        ("importlib.import_module(f\"requests.{name}\")", vec![]),
        ("__import__(\"requests\")", vec![]),
    ] {
        let web = "import importlib\n\n\ndef get(name: str) -> object:\n    return ";
        p.write("pkg/web.py", &format!("{web}{import}\n"));
        assert_eq!(lines_of(&p, owners, "requests.*"), lines, "{import}");
    }
    // A module of the project shadows the one of the standard library.
    p.write("calendar.py", "def month() -> int:\n    return 1\n")
        .write(
            "pkg/use.py",
            "import calendar\n\n\ndef use() -> int:\n    return calendar.month()\n",
        );
    assert_eq!(lines_of(&p, owners, "calendar.*"), vec![5, 39]);
}

/// A class defined in a method named like a module is no member of the module: constructing it is
/// allowed by no entry of that module.
#[test]
fn a_class_in_a_method_named_like_a_module_is_no_member_of_the_module() {
    let p = Project::new("outside_targets_local_class");
    p.write("pkg/__init__.py", "").write(
        "pkg/plan.py",
        "class Planner:\n    def signal(self) -> object:\n        class Handler:\n            pass\n\n        return Handler()\n",
    );
    let allowing = "[[effect-boundaries]]\nname = \"a\"\nscopes = [\"pkg.*\"]\nforbid-calls = [\"Handler\"]\nallow-calls = [\"{}\"]\n";
    assert_eq!(lines_of(&p, allowing, "signal.*"), vec![6]);
    assert_eq!(lines_of(&p, allowing, "Planner.*"), Vec::<u64>::new());
}

/// In a project that is itself a package, an import written with the name of that package takes
/// a module of the project: the name is of no module outside it, and `tools.*` names the method
/// `tools`. What a stub imports never runs, and says nothing of the name either.
#[test]
fn an_import_of_a_module_of_the_project_makes_no_name_one_of_a_module_outside() {
    let parent = Project::new("outside_targets_package_root");
    parent.write("tools/__init__.py", "");
    let p = Project {
        dir: parent.dir.join("tools"),
    };
    p.write("fixture.py", "def f() -> int:\n    return 1\n").write(
        "use.py",
        "from tools.fixture import f\n\n__all__ = [\"f\"]\n\n\nclass Planner:\n    def tools(self) -> int:\n        return 1\n\n    def mail(self) -> int:\n        return 1\n\n\ndef plan() -> int:\n    return Planner().tools() + Planner().mail()\n",
    );
    let owners =
        "[[call-owners]]\nname = \"c\"\ntargets = [\"{}\"]\nforbidden-callers = [\"use\"]\n";
    assert_eq!(lines_of(&p, owners, "tools.*"), vec![15]);
    assert_eq!(lines_of(&p, owners, "mail.*"), vec![15]);
    p.write("__init__.py", "def mail() -> int:\n    return 1\n");
    for (stub, import) in [
        ("typed.pyi", "from . import mail as mail\n"),
        ("typed.pyi", "import mail\n"),
        ("extra.py", "from . import mail as mail\n"),
    ] {
        p.write(stub, import);
        assert_eq!(lines_of(&p, owners, "mail.*"), vec![15], "{stub}: {import}");
    }
    p.write("extra.py", "import mail\n");
    assert_eq!(lines_of(&p, owners, "mail.*"), Vec::<u64>::new());
}

/// An allowance of a module outside the project is read from the first name of what is called:
/// `time.*` allows `time.sleep`, not the class `datetime.time`.
#[test]
fn an_allowed_module_outside_the_project_is_no_later_part_of_a_name() {
    let p = Project::new("outside_targets_allowed_suffix");
    p.write("pkg/__init__.py", "").write(
        "pkg/clock.py",
        "import datetime\nimport time\n\n\ndef now() -> object:\n    time.sleep(0)\n    return datetime.time()\n",
    );
    let allowing = "[[effect-boundaries]]\nname = \"a\"\nscopes = [\"pkg.*\"]\nforbid-calls = [\"time.sleep\", \"datetime.time\"]\nallow-calls = [\"{}\"]\n";
    for (entry, lines) in [
        ("time.*", vec![7]),
        ("time.sleep", vec![7]),
        ("datetime.*", vec![6]),
        ("datetime.time", vec![6]),
    ] {
        assert_eq!(lines_of(&p, allowing, entry), lines, "allow-calls {entry}");
    }
}

/// The import of a file too large to analyze is not resolved. An entry of the module it writes may
/// name code outside the project, so it is no unmatched entry, and names a method of the project
/// as an entry of any other name does.
#[test]
fn an_import_of_a_file_too_large_to_analyze_only_may_name_a_module_outside() {
    let p = Project::new("outside_targets_large_file");
    p.write("pkg/__init__.py", "")
        .write(
            "pkg/table.py",
            &format!("import mail\n\nROWS = [\n{}]\n", "    1,\n".repeat(60_000)),
        )
        .write(
            "pkg/use.py",
            "class Planner:\n    def mail(self) -> int:\n        return 1\n\n\ndef plan() -> int:\n    return Planner().mail()\n",
        );
    let owners =
        "[[call-owners]]\nname = \"c\"\ntargets = [\"{}\"]\nforbidden-callers = [\"pkg.*\"]\n";
    assert_eq!(lines_of(&p, owners, "mail.*"), vec![7]);
    for (entry, unmatched) in [("mail.send", false), ("post.send", true)] {
        p.write("heki.toml", &owners.replace("{}", entry));
        let (diags, stderr) = found(&p);
        assert_eq!(diags, vec![], "{entry}");
        assert_eq!(
            stderr.contains(&format!("`targets` entry `{entry}`")),
            unmatched,
            "{entry}: {stderr}"
        );
    }
}

/// `<external>` is the holder of an entry, not a module, also where an import by name is given
/// that text.
#[test]
fn an_import_of_the_text_external_leaves_external_entries_alone() {
    let p = Project::new("outside_targets_external_import");
    p.write("pkg/__init__.py", "")
        .write("pkg/odd.py", "ODD = __import__(\"<external>\")\n")
        .write(
            "pkg/use.py",
            "import sys\n\n\ndef frame() -> object:\n    return sys._getframe()\n",
        );
    let owners =
        "[[call-owners]]\nname = \"c\"\ntargets = [\"{}\"]\nforbidden-callers = [\"pkg.*\"]\n";
    assert_eq!(lines_of(&p, owners, "<external>._*"), vec![5]);
}

/// Producers and invalidators in methods, functions, and classes named like modules of the
/// standard library, next to a function of one, and uses of each.
const SHARED_AND_CLEARED: &str = r#"import json
import zlib


class Response:
    def json(self) -> dict[str, int]:
        return {"a": 1}

    def requests(self) -> dict[str, int]:
        return {"a": 1}


class select:
    def rows(self) -> dict[str, int]:
        return {"a": 1}


def calendar() -> dict[str, int]:
    return {"a": 1}


def handle(response: Response, text: str) -> None:
    data = response.json()
    data["b"] = 2
    asked = response.requests()
    asked["b"] = 2
    rows = select().rows()
    rows["b"] = 2
    days = calendar()
    days["b"] = 2
    read = json.loads(text)
    read["b"] = 2


class Product:
    def __init__(self) -> None:
        self.price = 0


class Store:
    def signal(self) -> None:
        """Show that the store is open."""

    def zlib(self) -> None:
        """Pack the store."""

    def requests(self) -> None:
        """Show the requests."""


def raise_price(product: Product, store: Store) -> None:
    product.price += 1
    store.signal()


def cut_price(product: Product) -> None:
    product.price -= 1
    zlib.crc32(b"")


def ask_price(product: Product, store: Store) -> None:
    product.price = 1
    store.requests()
"#;

const PRODUCERS: &str = "[[readonly-returns]]\nname = \"r\"\nproducers = [\"{}\"]\n";
const INVALIDATORS: &str =
    "[[invalidation]]\nname = \"i\"\ntargets = [\"Product.price\"]\ninvalidators = [\"{}\"]\n";

/// An entry of `producers` or `invalidators` starting with a module outside the project names the
/// members of that module alone, as one of a call contract does. A short name of the project keeps
/// its meaning: one name, the class and its method, a leading glob, and a class named like a module.
#[test]
fn producers_and_invalidators_of_a_module_outside_are_its_members_alone() {
    let p = Project::new("outside_targets_summarized");
    p.write("pkg/__init__.py", "")
        .write("pkg/shop.py", SHARED_AND_CLEARED);
    for (entry, lines) in [
        ("json.*", vec![32]),
        ("json.loads", vec![32]),
        ("json", vec![24]),
        ("Response.json", vec![24]),
        ("*.json", vec![24]),
        ("calendar.*", vec![]),
        ("calendar", vec![30]),
        ("select.*", vec![28]),
        ("requests.*", vec![26]),
    ] {
        assert_eq!(lines_of(&p, PRODUCERS, entry), lines, "producers {entry}");
    }
    for (entry, named) in [("json.*", false), ("Response.json", true)] {
        p.write("heki.toml", &PRODUCERS.replace("{}", entry));
        let (code, stdout, stderr) = p.heki(&["inspect", "pkg.shop:Response.json"]);
        assert_eq!(code, 0, "{stdout}{stderr}");
        assert_eq!(stdout.contains("read-only-producer"), named, "{stdout}");
    }
    for (entry, lines) in [
        ("signal.*", vec![52, 57, 62]),
        ("signal", vec![57, 62]),
        ("Store.signal", vec![57, 62]),
        ("Store.*", vec![57]),
        ("zlib.*", vec![52, 62]),
        ("zlib.crc32", vec![52, 62]),
        ("requests.*", vec![52, 57]),
    ] {
        let found = lines_of(&p, INVALIDATORS, entry);
        assert_eq!(found, lines, "invalidators {entry}");
    }
    // The module is the first name of what it holds outside the project too.
    p.write(
        "pkg/shop.py",
        "import datetime\n\n\nclass Product:\n    def __init__(self) -> None:\n        self.price = 0\n\n\ndef raise_price(product: Product) -> None:\n    product.price += 1\n    datetime.time.fromisoformat(\"10:00\")\n",
    );
    for (entry, lines) in [("datetime.time.*", vec![]), ("time.*", vec![10])] {
        let found = lines_of(&p, INVALIDATORS, entry);
        assert_eq!(found, lines, "invalidators {entry}");
    }
}

/// Which module an entry of `producers` or `invalidators` starts with follows from the imports heki
/// resolves, by name too, and from the classes and the modules of the project.
#[test]
fn a_file_tells_which_modules_producers_and_invalidators_start_with() {
    let p = Project::new("outside_targets_summarized_imports");
    p.write("pkg/__init__.py", "")
        .write("pkg/shop.py", SHARED_AND_CLEARED);
    for (web, producing, clearing) in [
        ("import requests\n", vec![], vec![52, 57, 62]),
        (
            "def get() -> object:\n    return __import__(\"requests\")\n",
            vec![],
            vec![52, 57, 62],
        ),
        (
            "import requests\n\n\nclass requests:\n    pass\n",
            vec![26],
            vec![52, 57],
        ),
        ("from . import requests\n", vec![26], vec![52, 57]),
    ] {
        p.write("pkg/web.py", web);
        assert_eq!(lines_of(&p, PRODUCERS, "requests.*"), producing, "{web}");
        assert_eq!(lines_of(&p, INVALIDATORS, "requests.*"), clearing, "{web}");
    }
    // An entry that starts with a module of the project names its code beside one that does not.
    p.write("pkg/web.py", "import requests\n");
    for (entries, lines) in [
        ("requests.*\", \"pkg.shop.Response.requests", vec![26]),
        ("requests.*", vec![]),
    ] {
        assert_eq!(lines_of(&p, PRODUCERS, entries), lines, "{entries}");
    }
    // A module of the project shadows the one outside, and its functions are the producers.
    p.write(
            "requests.py",
            "def get() -> dict[str, int]:\n    return {}\n\n\ndef use() -> None:\n    got = get()\n    got[\"b\"] = 2\n",
        );
    assert_eq!(lines_of(&p, PRODUCERS, "requests.*"), vec![7, 26]);
}
