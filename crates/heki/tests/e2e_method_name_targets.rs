//! Call targets naming an attribute on any receiver (`<any>.split("#")`), end to end through the
//! real binary: a call written as a call of the attribute matches at its site, whatever heki
//! binds the receiver to (a typed, untyped, `Any`, or unknown receiver, a project class, a
//! module object), when it passes the constants of the argument list; a call not written as a
//! call of the attribute does not.

mod common;

use common::Project;
use serde_json::Value;

/// `(line, message)` of every report of `p` in `pkg/refs.py`, sorted.
fn reports(p: &Project) -> Vec<(u64, String)> {
    let (code, stdout, stderr) = p.check(&["--output-format", "json"]);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let mut out: Vec<(u64, String)> = diags
        .iter()
        .map(|d| {
            (
                d["line"].as_u64().unwrap(),
                d["message"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    out.sort();
    out
}

const REFS: &str = r##"from typing import Any

from pkg import tools


def typed(reference: str) -> str:
    return reference.split("#")[0]


def untyped(reference):
    return reference.split("#")[0]


def any_typed(reference: Any) -> str:
    return reference.partition("#")[0]


def other(reference: str) -> bool:
    return reference.startswith("#")


def other_constant(reference):
    return reference.split("/")


def no_constant(reference, sep):
    return reference.split(sep)


def split(text, sep="/"):
    return [text]


def bare(reference):
    return split("#")


def through_getattr(reference):
    return getattr(reference, "split")("#")


def bound_local(reference):
    cut = reference.split
    return cut("#")


class Cutter:
    def split(self, sep):
        return [sep]


class Plain:
    pass


def project_method(c: Cutter):
    return c.split("#")


def no_method(p: Plain):
    return p.split("#")


def module_object(reference):
    return tools.split("#")


def attribute_of_any(reference: Any) -> str:
    return reference.inner.split("#")[0]


def keyword(reference):
    return reference.partition(sep="#")
"##;

const TOOLS: &str = r#"def split(text, sep="/"):
    return [text]
"#;

fn project(name: &str, contract: &str) -> Project {
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        &format!("[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT201\", \"MUT203\", \"MUT204\", \"MUT207\", \"EFF201\"]\n\n{contract}"),
    )
    .write("pkg/__init__.py", "")
    .write("pkg/tools.py", TOOLS)
    .write("pkg/refs.py", REFS);
    p
}

fn owners(targets: &str) -> String {
    format!(
        "[[tool.heki.call-owners]]\nname = \"hash\"\ntargets = {targets}\nforbidden-callers = [\"pkg.refs.*\"]\nunresolved = \"report\"\n"
    )
}

/// The report of `caller` at `line` calling `target`.
fn calls(line: u64, caller: &str, target: &str) -> (u64, String) {
    (
        line,
        format!("`{caller}` calls `{target}` inside the forbidden callers of `hash`"),
    )
}

#[test]
fn an_attribute_on_any_receiver_matches_the_calls_written_as_its_calls() {
    let (split, partition) = (r##"<any>.split("#")"##, r##"<any>.partition("#")"##);
    let p = project(
        "method_name_targets_calls",
        &owners(&format!("['{split}', '{partition}']")),
    );
    // Another method, another constant or none, a project function of the name called bare, a
    // call through `getattr` or a name bound to the method, and a keyword where the list names
    // a position are no match; `unresolved = "report"` adds no report of the attribute.
    let expected = vec![
        calls(7, "typed", split),
        calls(11, "untyped", split),
        calls(15, "any_typed", partition),
        calls(57, "project_method", split),
        calls(61, "no_method", split),
        calls(65, "module_object", split),
        calls(69, "attribute_of_any", split),
    ];
    assert_eq!(reports(&p), expected);
}

#[test]
fn an_attribute_without_an_argument_list_matches_every_call_of_it() {
    let (split, partition) = ("<any>.split", r##"<any>.partition(sep="#")"##);
    let p = project(
        "method_name_targets_any_arguments",
        &owners(&format!("['{split}', '{partition}']")),
    );
    // `sep` of `str.partition` is positional-only, so only the keyword of an untyped receiver
    // binds it.
    let expected = vec![
        calls(7, "typed", split),
        calls(11, "untyped", split),
        calls(23, "other_constant", split),
        calls(27, "no_constant", split),
        calls(57, "project_method", split),
        calls(61, "no_method", split),
        calls(65, "module_object", split),
        calls(69, "attribute_of_any", split),
        calls(73, "keyword", partition),
    ];
    assert_eq!(reports(&p), expected);
}

#[test]
fn an_effect_boundary_reaches_the_calls_of_an_attribute_on_any_receiver() {
    let p = project(
        "method_name_targets_boundary",
        "[[tool.heki.effect-boundaries]]\nname = \"pure\"\nscopes = [\"pkg.refs.untyped\", \"pkg.refs.bare\", \"pkg.refs.no_method\"]\nforbid = [\"calls\"]\ncall-targets = ['<any>.split(\"#\")']\n",
    );
    let lines: Vec<u64> = reports(&p).into_iter().map(|(line, _)| line).collect();
    assert_eq!(lines, vec![11, 61], "{:?}", reports(&p));
}

#[test]
fn any_receiver_other_than_before_one_attribute_of_a_call_target_is_a_configuration_error() {
    let cases = [
        ("<any>", owners("['<any>']")),
        ("<any>.", owners("['<any>.(0=1)']")),
        ("<any>.a.b", owners("['<any>.a.b']")),
        ("<any>.spl*", owners("['<any>.spl*']")),
        ("pkg.<any>.split", owners("['pkg.<any>.split']")),
        (
            "read-owners",
            "[[tool.heki.read-owners]]\nname = \"r\"\ntargets = ['<any>.split']\nallowed-readers = [\"pkg.tools.*\"]\n"
                .to_owned(),
        ),
        (
            "write-owners",
            "[[tool.heki.write-owners]]\nname = \"w\"\ntargets = ['<any>.cache[\"k\"]']\n"
                .to_owned(),
        ),
    ];
    for (i, (case, contract)) in cases.into_iter().enumerate() {
        let p = project(&format!("method_name_targets_invalid_{i}"), &contract);
        let (code, stdout, stderr) = p.check(&[]);
        assert_eq!(code, 2, "{case}: {stdout}{stderr}");
        assert!(
            stderr.contains("`<any>` stands for any receiver of a call target"),
            "{case}: {stderr}"
        );
    }
}

const COMPREHENSIONS: &str = r##"def listed(rows):
    return [row for row in rows]


def collected(rows):
    return {row for row in rows}


def unpacked(rows):
    return [*row for row in rows]


def merged(rows):
    return {**row for row in rows}


def written(rows):
    out = []
    out.append(rows)
    return out


def written_set(rows):
    out = set()
    out.add(rows)
    return out
"##;

#[test]
fn a_comprehension_element_is_no_call_of_the_attribute_it_is_lowered_to() {
    let p = Project::new("method_name_targets_comprehensions");
    p.write(
        "pyproject.toml",
        &format!(
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT204\", \"EFF201\"]\n\n{}",
            owners("['<any>.append', '<any>.add', '<any>.extend', '<any>.update']")
        ),
    )
    .write("pkg/__init__.py", "")
    .write("pkg/refs.py", COMPREHENSIONS);
    let lines: Vec<u64> = reports(&p).into_iter().map(|(line, _)| line).collect();
    assert_eq!(lines, vec![19, 25], "{:?}", reports(&p));
}

const HANDED: &str = r##"class Walker:
    def split(self, sep, visit):
        visit(sep)
        return [sep]


def visit(part):
    return part


def handed(w: Walker):
    return w.split("#", visit)


def handed_other(w: Walker):
    return w.split("/", visit)
"##;

#[test]
fn a_call_handing_a_callable_to_the_method_keeps_the_constants_it_passes() {
    let split = r##"<any>.split("#")"##;
    let p = project(
        "method_name_targets_handed",
        &owners(&format!("['{split}']")),
    );
    p.write("pkg/refs.py", HANDED);
    // The call of `visit` the method makes is no site of the call of `split`.
    assert_eq!(reports(&p), vec![calls(12, "handed", split)]);
}

const BOX: &str = r##"class Box:
    def __init__(self):
        self.cache = {}


def put(b: Box):
    b.cache["<any>"] = 1


def other_key(b: Box):
    b.cache["k"] = 1
"##;

#[test]
fn any_receiver_in_the_key_of_a_write_target_is_text_of_the_key() {
    let p = Project::new("method_name_targets_key");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT201\"]\n\n[[tool.heki.write-owners]]\nname = \"box\"\ntargets = ['Box.cache[\"<any>\"]']\n",
    )
    .write("pkg/__init__.py", "")
    .write("pkg/refs.py", BOX);
    let lines: Vec<u64> = reports(&p).into_iter().map(|(line, _)| line).collect();
    assert_eq!(lines, vec![7], "{:?}", reports(&p));
}

#[test]
fn any_receiver_outside_a_call_target_is_judged_as_any_other_entry() {
    let p = project(
        "method_name_targets_unmatched",
        "[[tool.heki.call-owners]]\nname = \"hash\"\ntargets = ['<any>.split(\"#\")']\nallowed-callers = [\"<any>.split\"]\n",
    );
    let (code, stdout, stderr) = p.check(&[]);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    let warned: Vec<&str> = (stderr.lines())
        .filter(|l| l.starts_with("warning: ") && l.contains("<any>"))
        .collect();
    assert_eq!(warned.len(), 1, "{stderr}");
    assert!(
        warned[0]
            .starts_with("warning: `allowed-callers` entry `<any>.split` of call-owners `hash`")
            && warned[0].ends_with("names no function or method in the analyzed files"),
        "{stderr}"
    );
}

const BUILT: &str = r##"from pkg import shapes


def built():
    return shapes.Point(sep="#")


def built_other():
    return shapes.Point(sep="/")
"##;

const SHAPES: &str = r#"from dataclasses import dataclass


@dataclass
class Point:
    sep: str
"#;

#[test]
fn a_construction_written_as_a_call_of_the_attribute_keeps_the_constants_it_passes() {
    let p = project(
        "method_name_targets_built",
        &owners(r##"['<any>.Point(sep="#")']"##),
    );
    p.write("pkg/shapes.py", SHAPES).write("pkg/refs.py", BUILT);
    // A dataclass has no project `__init__`: the construction is the call's own site.
    let lines: Vec<u64> = reports(&p).into_iter().map(|(line, _)| line).collect();
    assert_eq!(lines, vec![5], "{:?}", reports(&p));
}
