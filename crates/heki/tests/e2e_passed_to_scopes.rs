//! Passed-to tables in the `scopes` of an effect boundary end to end through the real binary
//! (`{ passed-to = "shop.passes.PassSpec", parameter = "when" }`): the functions and lambdas
//! the calls of a callable pass to one of its parameters, by keyword or by position, in every
//! module, with the callable named where it is defined or where a module re-exports it, and a
//! method named through its class (`fleet.events.Registry.register`), called through the class,
//! a subclass, or an instance of one. The entries that name nothing, the tables written wrong,
//! and the removed scope strings.

mod common;

use common::Project;
use serde_json::Value;

const MODELS: &str = "\
class Order:
    def __init__(self, items):
        self.items = items
        self.total = 0
        self.status = \"new\"
";

const PASSES: &str = "\
from typing import Callable
from shop.core.models import Order

class PassSpec:
    def __init__(self, name: str, when: Callable[[Order], bool]):
        self.name, self.when = name, when

class PlainSpec:
    def __init__(self, name, when):
        self.name, self.when = name, when

PASSES = [
    PassSpec(\"sort\", when=lambda order: order.status == \"new\"),
    PassSpec(\"tax\", when=lambda order: order.total > 0),
]
";

/// Calls in another module than the definition: by position, a function passed by its name,
/// in a module-level loop, and a lambda passed to another parameter.
const RULES: &str = "\
from shop import PassSpec, PlainSpec
from shop.core.models import Order

def is_big(order: Order) -> bool:
    return order.total > 100

def is_new(order: Order) -> bool:
    return order.status == \"new\"

RULES = [PassSpec(\"big\", is_big), PassSpec(\"fresh\", when=is_new)]
for name in (\"a\", \"b\"):
    RULES.append(PassSpec(name, lambda order: order.total < 5))
PLAIN = [PlainSpec(\"plain\", when=lambda order: order.total == 1)]
NAMED = [PassSpec(name=lambda order: order.total, when=is_new)]
";

fn project(name: &str, scopes: &str, typed: &str) -> Project {
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        &format!(
            "[project]\nname = \"shop\"\n\n[tool.heki.lint]\nselect = [\"EFF201\"]\n\n[[tool.heki.effect-boundaries]]\nname = \"conditions-read-no-total\"\nscopes = {scopes}\nforbid-reads = [\"Order.total\"]\n{typed}"
        ),
    )
    .write("shop/__init__.py", "from shop.passes import PassSpec, PlainSpec\n")
    .write("shop/core/__init__.py", "")
    .write("shop/core/models.py", MODELS)
    .write("shop/passes.py", PASSES)
    .write("shop/rules.py", RULES);
    p
}

/// `path:line qualname` of every `EFF201` report, sorted, and the run's warnings and errors.
fn reports(p: &Project) -> (Vec<String>, Vec<String>) {
    let (code, stdout, stderr) = p.check(&["--no-cache", "--output-format", "json"]);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let mut out: Vec<String> = (diags.iter())
        .filter(|d| d["rule_code"] == "EFF201")
        .map(|d| {
            format!(
                "{}:{} {}",
                d["path"].as_str().unwrap(),
                d["line"],
                d["qualname"].as_str().unwrap()
            )
        })
        .collect();
    out.sort();
    let warnings = (stderr.lines())
        .filter(|l| l.starts_with("warning: ") || l.starts_with("error: "))
        .map(str::to_owned)
        .collect();
    (out, warnings)
}

const SCOPE: &str = "[{ passed-to = \"shop.passes.PassSpec\", parameter = \"when\" }]";

/// Section 4 of the contract examples: the `tax` condition reads `Order.total`, the `sort`
/// condition does not. The calls of `shop.rules` count too: `is_big` passed by position, the
/// lambda passed by position in a module-level loop. `is_new` reads no total, the lambda passed
/// as `name` is passed to another parameter, and `PlainSpec` is another callable.
#[test]
fn a_passed_to_table_selects_what_the_calls_in_every_module_pass() {
    let p = project("passed_to_toy", SCOPE, "");
    let (found, warnings) = reports(&p);
    assert_eq!(
        found,
        [
            "shop/passes.py:14 <module>.<locals>.<lambda>",
            "shop/rules.py:12 <module>.<locals>.<lambda>",
            "shop/rules.py:5 is_big",
        ],
        "{warnings:?}"
    );
    assert!(warnings.is_empty(), "{warnings:?}");
}

/// The callable named where a module re-exports it selects the same calls.
#[test]
fn a_re_exported_name_names_the_definition() {
    let scope = "[{ passed-to = \"shop.PassSpec\", parameter = \"when\" }]";
    let (found, warnings) = reports(&project("passed_to_reexport", scope, ""));
    let (expected, _) = reports(&project("passed_to_defined", SCOPE, ""));
    assert_eq!(found, expected);
    assert!(warnings.is_empty(), "{warnings:?}");
}

/// A `lambda-parameters` table types the lambdas a passed-to table selects where no annotation does:
/// the `PlainSpec` lambda's `order` is an `Order` only with it.
#[test]
fn lambda_parameters_types_the_selected_lambdas() {
    let scope = "[{ passed-to = \"shop.passes.PlainSpec\", parameter = \"when\" }]";
    let (untyped, _) = reports(&project("passed_to_untyped", scope, ""));
    assert_eq!(untyped, Vec::<String>::new());
    let typed = "\n[[tool.heki.lambda-parameters]]\npassed-to = \"shop.passes.PlainSpec\"\nparameter = \"when\"\nclasses = [\"shop.core.models.Order\"]\n";
    let (found, warnings) = reports(&project("passed_to_typed", scope, typed));
    assert_eq!(found, ["shop/rules.py:13 <module>.<locals>.<lambda>"]);
    assert!(warnings.is_empty(), "{warnings:?}");
}

/// A callable whose calls pass a function by its name and no lambda.
const REGISTER: &str = "\
from shop.rules import is_new


def register(callback):
    return callback


register(is_new)
";

/// A `lambda-parameters` table is judged as the passed-to table it names, by the lambdas alone:
/// one naming no callable, a parameter the callable does not have, or a parameter its calls pass
/// no lambda to (`register` is passed `is_new` by its name only, [`REGISTER`]), types nothing, and
/// is an `unmatched-contract-entries` warning at the table, in the main file or in an included
/// file (`types.toml`, after the tables of the main file). A table naming the callable and its
/// parameter is none ([`lambda_parameters_types_the_selected_lambdas`]).
#[test]
fn a_lambda_parameters_table_naming_nothing_is_unmatched() {
    let scope = "[{ passed-to = \"shop.passes.PlainSpec\", parameter = \"when\" }]";
    let typed = |passed_to: &str, parameter: &str| {
        format!(
            "[[tool.heki.lambda-parameters]]\npassed-to = \"{passed_to}\"\nparameter = \"{parameter}\"\nclasses = [\"shop.core.models.Order\"]\n"
        )
    };
    let warning = |at: &str, passed_to: &str, parameter: &str, names_no: &str| {
        format!(
            "warning: `lambda-parameters` table `{{ passed-to = \"{passed_to}\", parameter = \"{parameter}\" }}` (at {at}) names no {names_no}"
        )
    };
    let no_callable = "class, function, or method in the analyzed files";
    for (passed_to, parameter, names_no) in [
        ("shop.passes.PlainSpek", "when", no_callable),
        (
            "shop.passes.PlainSpec",
            "whn",
            "parameter `whn` of `shop.passes.PlainSpec` in the analyzed files; `when` exists",
        ),
        (
            "shop.hooks.register",
            "callback",
            "lambda passed there in the analyzed files",
        ),
    ] {
        let table = format!("\n{}", typed(passed_to, parameter));
        let p = project("lambda_parameters_unmatched", scope, &table);
        p.write("shop/hooks.py", REGISTER);
        let (found, warnings) = reports(&p);
        assert_eq!(found, Vec::<String>::new(), "{passed_to} {parameter}");
        let at = "pyproject.toml:12";
        assert_eq!(warnings, [warning(at, passed_to, parameter, names_no)]);
    }
    let p = project("lambda_parameters_unmatched_included", scope, "");
    let main = (p.read("pyproject.toml")).replace(
        "[tool.heki.lint]",
        "[tool.heki]\ninclude = [\"types.toml\"]\n\n[tool.heki.lint]",
    );
    let valid = typed("shop.passes.PlainSpec", "when");
    let misspelled = typed("shop.passes.PlainSpek", "when").replace("tool.heki.", "");
    p.write("pyproject.toml", &format!("{main}\n{valid}"))
        .write("types.toml", &misspelled);
    let (found, warnings) = reports(&p);
    assert_eq!(found, ["shop/rules.py:13 <module>.<locals>.<lambda>"]);
    let at = "types.toml:1";
    assert_eq!(
        warnings,
        [warning(at, "shop.passes.PlainSpek", "when", no_callable)]
    );
}

/// A table naming no project class, method or function, or a parameter the callable does not
/// have, is an `unmatched-contract-entries` warning, the latter with the parameters like it.
#[test]
fn a_passed_to_table_naming_nothing_is_unmatched() {
    for (scope, expected) in [
        (
            "[{ passed-to = \"shop.passes.PassSpek\", parameter = \"when\" }]",
            "names no class, function, or method in the analyzed files",
        ),
        (
            "[{ passed-to = \"shop.passes.PassSpec\", parameter = \"whn\" }]",
            "names no parameter `whn` of `shop.passes.PassSpec` in the analyzed files; `when` exists",
        ),
        (
            "[{ passed-to = \"shop.rules.is_big\", parameter = \"when\" }]",
            "names no parameter `when` of `shop.rules.is_big` in the analyzed files",
        ),
    ] {
        let (found, warnings) = reports(&project("passed_to_unmatched", scope, ""));
        assert_eq!(found, Vec::<String>::new(), "{scope}");
        assert!(
            warnings.iter().any(|w| w.contains(expected)),
            "{scope}: {warnings:?}"
        );
    }
}

/// A table whose calls pass no lambda and no function heki can tie selects nothing: an
/// `unmatched-contract-entries` warning saying how many values passed there heki cannot tie.
/// `PlainSpec` is called once, with a string as `name`, and `is_big` is never called. A table
/// whose calls pass a lambda (`NAMED` passes one as `name`) is no warning.
#[test]
fn a_passed_to_table_whose_calls_pass_nothing_heki_can_tie_is_unmatched() {
    for (scope, expected) in [
        (
            "[{ passed-to = \"shop.passes.PlainSpec\", parameter = \"name\" }]",
            Some(
                "names no function heki can tie to the values passed there (1 untied) in the analyzed files",
            ),
        ),
        (
            "[{ passed-to = \"shop.rules.is_big\", parameter = \"order\" }]",
            Some("names no function or lambda passed there in the analyzed files"),
        ),
        (
            "[{ passed-to = \"shop.passes.PassSpec\", parameter = \"name\" }]",
            None,
        ),
    ] {
        let (_, warnings) = reports(&project("passed_to_untied", scope, ""));
        match expected {
            Some(expected) => assert!(
                warnings.len() == 1 && warnings[0].ends_with(expected),
                "{scope}: {warnings:?}"
            ),
            None => assert!(warnings.is_empty(), "{scope}: {warnings:?}"),
        }
    }
}

/// Each table written wrong is a configuration error naming what the table takes.
#[test]
fn a_passed_to_table_written_wrong_is_a_configuration_error() {
    let taken = "a passed-to table takes `passed-to` and `parameter`";
    for (scope, expected) in [
        (
            "{ passed-to = \"shop.passes.PassSpec\" }",
            format!("{taken}, and this one has no `parameter`"),
        ),
        (
            "{ parameter = \"when\" }",
            format!("{taken}, and this one has no `passed-to`"),
        ),
        (
            "{ passed-to = \"shop.passes.PassSpec\", param = \"when\" }",
            format!("{taken}, and not `param`: did you mean `parameter`?"),
        ),
        (
            "{ passed-to = \"shop.passes.PassSpec\", parameters = \"when\" }",
            format!("{taken}, and not `parameters`: did you mean `parameter`?"),
        ),
        (
            "{ passed_to = \"shop.passes.PassSpec\", parameter = \"when\" }",
            format!("{taken}, and not `passed_to`: did you mean `passed-to`?"),
        ),
        (
            "{ callee = \"shop.passes.PassSpec\", parameter = \"when\" }",
            format!(
                "{taken}, and not `callee`: name the called class or function with `passed-to`"
            ),
        ),
        (
            "{ function = \"shop.passes.PassSpec\", parameter = \"when\" }",
            format!(
                "{taken}, and not `function`: name the called class or function with `passed-to`"
            ),
        ),
        (
            "{ passed-to = \"shop.passes.PassSpec\", parameter = \"when\", modules = [\"shop\"] }",
            format!(
                "{taken}, and not `modules`, and `modules` is a key of class and function and module tables"
            ),
        ),
        (
            "{ passed-to = \"shop.passes.PassSpec\", parameter = \"when\", exclude = [\"shop\"] }",
            format!(
                "{taken}, and not `exclude`, and `exclude` is a key of class and function and attribute and module tables"
            ),
        ),
        (
            "{ passed-to = \"shop.passes.PassSpec\", parameter = \"when\", other = 1 }",
            format!("{taken}, and not `other`"),
        ),
        (
            "{ passed-to = \"shop.passes.PassSpec\", parameter = 1 }",
            "`parameter` of a passed-to table is written as a string".to_owned(),
        ),
        (
            "1",
            "expected a function pattern, a table selecting functions, or a table with `passed-to` and `parameter`".to_owned(),
        ),
    ] {
        let p = project("passed_to_bad", &format!("[{scope}]"), "");
        let (code, stdout, stderr) = p.check(&["--no-cache"]);
        assert_eq!(code, 2, "{scope}: {stdout}{stderr}");
        assert!(stderr.contains(&expected), "{scope}: {stderr}");
    }
}

/// The scope strings naming lambdas or what a call passes are removed forms: the error shows
/// each with its passed-to table, and the lambda forms with no new form. A passed-to table
/// naming its callable with a colon is the colon form's error.
#[test]
fn the_lambda_and_call_argument_scope_strings_are_removed_forms() {
    let scopes = "[\"shop.passes:PassSpec(when)\", \"shop.passes:PassSpec(when)<lambda>\", 'shop.passes:PassSpec(when, name=\"t*\")', \"shop.passes:<lambda>\", \"shop.passes:PASSES:<lambda>\", { passed-to = \"shop.passes:PassSpec\", parameter = \"when\" }]";
    let p = project("passed_to_removed", scopes, "");
    let (code, stdout, stderr) = p.check(&["--no-cache"]);
    assert_eq!(code, 2, "{stdout}{stderr}");
    let table = "`{ passed-to = \"shop.passes.PassSpec\", parameter = \"when\" }`";
    // The table selects more than each string did: every module's calls, functions and lambdas
    // alike, every argument. The error says so for each.
    let broader = "selects what the calls of `shop.passes.PassSpec` in every module pass as `when`, functions and lambdas alike, with no argument filter";
    for expected in [
        "6 configuration entries are written in a form heki no longer reads".to_owned(),
        "help: `module:name` is written `module.name` (1): pyproject.toml:9 `{ passed-to = \"shop.passes:PassSpec\", parameter = \"when\" }` -> ".to_owned() + table,
        "help: `module:F(param)` is written `{ passed-to = \"module.F\", parameter = \"param\" }`, which names `F` where it is defined (3)".to_owned(),
        format!("pyproject.toml:9 `shop.passes:PassSpec(when)` -> {table} (not the same: {broader})"),
        format!("pyproject.toml:9 `shop.passes:PassSpec(when)<lambda>` -> {table} (not the same: {broader})"),
        format!("pyproject.toml:9 `shop.passes:PassSpec(when, name=\"t*\")` -> {table} (not the same: {broader})"),
        "help: `module:<lambda>` and `module:VALUE:<lambda>` are removed: name the lambdas by the call they are passed to, `{ passed-to = \"module.F\", parameter = \"param\" }` (2): pyproject.toml:9 `shop.passes:<lambda>`, pyproject.toml:9 `shop.passes:PASSES:<lambda>`".to_owned(),
    ] {
        assert!(stderr.contains(&expected), "{expected}\n{stderr}");
    }
    let (code, stdout, _) = p.check(&["--no-cache", "--output-format", "json"]);
    assert_eq!(code, 2);
    let error: Value = serde_json::from_str(&stdout).unwrap();
    let entries = error["error"]["entries"].as_array().unwrap();
    let lambdas: Vec<&Value> = entries
        .iter()
        .filter(|e| e["entry"] == "shop.passes:<lambda>")
        .collect();
    assert_eq!(lambdas.len(), 1, "{stdout}");
    assert_eq!(lambdas[0]["instead"], serde_json::json!([]));
    assert_eq!(lambdas[0].get("differs"), None, "{stdout}");
    let filtered = (entries.iter())
        .find(|e| e["entry"] == "shop.passes:PassSpec(when, name=\"t*\")")
        .unwrap();
    assert_eq!(filtered["differs"], broader, "{stdout}");
}

/// A call-argument scope string naming no callable or no parameter, with or without `<lambda>`,
/// is a removed form too: the error lists it under the passed-to table's help, with no table of
/// its own.
#[test]
fn a_call_argument_scope_string_naming_no_callable_or_parameter_is_a_removed_form() {
    let scopes = "[\"shop.passes:PassSpec()<lambda>\", \"shop.passes:(when)<lambda>\", \"shop.passes:PassSpec()\", \"shop.passes:(when)\"]";
    let p = project("passed_to_removed_malformed", scopes, "");
    let (code, stdout, stderr) = p.check(&["--no-cache"]);
    assert_eq!(code, 2, "{stdout}{stderr}");
    for expected in [
        "4 configuration entries are written in a form heki no longer reads",
        "help: `module:F(param)` is written `{ passed-to = \"module.F\", parameter = \"param\" }`, which names `F` where it is defined (4): pyproject.toml:9 `shop.passes:PassSpec()<lambda>`, pyproject.toml:9 `shop.passes:(when)<lambda>`, pyproject.toml:9 `shop.passes:PassSpec()`, and 1 more\n",
    ] {
        assert!(stderr.contains(expected), "{expected}\n{stderr}");
    }
    let (code, stdout, _) = p.check(&["--no-cache", "--output-format", "json"]);
    assert_eq!(code, 2);
    let error: Value = serde_json::from_str(&stdout).unwrap();
    let entries = error["error"]["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 4, "{stdout}");
    assert!(
        (entries.iter())
            .all(|e| e["instead"] == serde_json::json!([]) && e.get("differs").is_none()),
        "{stdout}"
    );
}

/// A call through a receiver (`registry.register`) names a method of the receiver's class or a
/// function of the module the receiver names, which only the project's facts tell: the help names
/// both forms, with no table.
#[test]
fn a_call_argument_scope_through_a_receiver_is_written_with_the_callable_where_it_is_defined() {
    let p = project(
        "passed_to_removed_receiver",
        "[\"shop.rules:registry.register(on)\"]",
        "",
    );
    let (code, stdout, stderr) = p.check(&["--no-cache"]);
    assert_eq!(code, 2, "{stdout}{stderr}");
    let expected = "help: `module:receiver.method(param)` is written with the callable where it is defined: `{ passed-to = \"pkg.Class.method\", parameter = \"param\" }` for a method called on an instance, `{ passed-to = \"pkg.mod.function\", parameter = \"param\" }` for a function called through its module, each selecting what the calls in every module pass, functions and lambdas alike, with no argument filter (1): pyproject.toml:9 `shop.rules:registry.register(on)`\n";
    assert!(stderr.contains(expected), "{expected}\n{stderr}");
    let (_, stdout, _) = p.check(&["--no-cache", "--output-format", "json"]);
    let error: Value = serde_json::from_str(&stdout).unwrap();
    let entries = error["error"]["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 1, "{stdout}");
    assert_eq!(entries[0]["instead"], serde_json::json!([]), "{stdout}");
    assert!(entries[0].get("differs").is_none(), "{stdout}");
}

/// A table selects what a call passes to the parameter as the signature binds it. `callback` is
/// positional-only: the first position binds it, a second lands in `*args`, and the keyword
/// `callback` lands in `**kwargs`.
#[test]
fn a_positional_only_parameter_is_passed_by_position_only() {
    let p = Project::new("passed_to_positional_only");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"m\"\n\n[tool.heki.lint]\nselect = [\"EFF201\"]\n\n[[tool.heki.effect-boundaries]]\nname = \"callbacks-read-no-environment\"\nscopes = [{ passed-to = \"m.register\", parameter = \"callback\" }]\nforbid = [\"reads-environment\"]\n",
    )
    .write(
        "m.py",
        "import os\n\n\ndef register(callback=None, /, *args, **kwargs):\n    return callback, args, kwargs\n\n\ndef by_position():\n    register(lambda: os.getenv(\"A\"))\n\n\ndef into_args():\n    register(None, lambda: os.getenv(\"B\"))\n\n\ndef into_kwargs():\n    register(callback=lambda: os.getenv(\"C\"))\n",
    );
    let (found, warnings) = reports(&p);
    assert_eq!(found, ["m.py:9 by_position.<locals>.<lambda>"]);
    assert!(warnings.is_empty(), "{warnings:?}");
}

/// A keyword that lands in `**kwargs` names no parameter: the table naming it selects nothing,
/// neither the function nor the lambda passed under that keyword, and is the
/// `unmatched-contract-entries` warning. The declared `cb` selects what is passed to it.
#[test]
fn a_keyword_landing_in_kwargs_is_no_parameter() {
    let module = "import time\n\n\ndef register(cb=None, **kw):\n    return cb, kw\n\n\ndef bad():\n    time.sleep(1)\n\n\ndef lam():\n    register(typo=lambda: time.sleep(2))\n\n\ndef declared():\n    register(cb=lambda: time.sleep(3))\n\n\nregister(typo=bad)\n";
    let config = |parameter: &str| {
        format!(
            "[project]\nname = \"m\"\n\n[tool.heki.lint]\nselect = [\"EFF201\"]\n\n[[tool.heki.effect-boundaries]]\nname = \"callbacks-do-not-sleep\"\nscopes = [{{ passed-to = \"m.register\", parameter = \"{parameter}\" }}]\nforbid = [\"sleep\"]\n"
        )
    };
    let p = Project::new("passed_to_kwargs_keyword");
    p.write("pyproject.toml", &config("typo"))
        .write("m.py", module);
    let (found, warnings) = reports(&p);
    assert_eq!(found, Vec::<String>::new());
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(
        warnings[0].contains("names no parameter `typo` of `m.register` in the analyzed files"),
        "{warnings:?}"
    );
    p.write("pyproject.toml", &config("cb"));
    let (found, warnings) = reports(&p);
    assert_eq!(found, ["m.py:17 declared.<locals>.<lambda>"]);
    assert!(warnings.is_empty(), "{warnings:?}");
}

/// A passed-to table written as an array of tables (`[[effect-boundaries.scopes]]`) is the
/// scope its inline table is, in pyproject.toml and in heki.toml. `register` has no annotation,
/// so only the `lambda-parameters` table types the lambda's `state`.
#[test]
fn a_passed_to_table_in_an_array_of_tables_selects_the_typed_lambdas() {
    let module = "class State:\n    def __init__(self):\n        self.flag = False\n\n\ndef register(callback):\n    return callback\n\n\nregister(lambda state: state.flag)\n";
    for (file, head, prefix) in [
        (
            "pyproject.toml",
            "[project]\nname = \"m\"\n\n",
            "tool.heki.",
        ),
        ("heki.toml", "", ""),
    ] {
        let p = Project::new(&format!("passed_to_array_of_tables_{}", &file[..4]));
        p.write(
            file,
            &format!(
                "{head}[{prefix}lint]\nselect = [\"EFF201\"]\n\n[[{prefix}lambda-parameters]]\npassed-to = \"m.register\"\nparameter = \"callback\"\nclasses = [\"m.State\"]\n\n[[{prefix}effect-boundaries]]\nname = \"callbacks-read-no-flag\"\nforbid-reads = [\"m.State.flag\"]\n\n[[{prefix}effect-boundaries.scopes]]\npassed-to = \"m.register\"\nparameter = \"callback\"\n"
            ),
        )
        .write("m.py", module);
        let (found, warnings) = reports(&p);
        assert_eq!(found, ["m.py:10 <module>.<locals>.<lambda>"], "{file}");
        assert!(warnings.is_empty(), "{file}: {warnings:?}");
    }
}

/// `exclude` beside `scopes` takes its code out of a passed-to table too: the functions and
/// lambdas the calls pass that it names, with the code nested in it, are not judged.
#[test]
fn a_boundary_exclude_leaves_out_what_a_passed_to_table_selects() {
    let module = "exclude = [\"shop.rules\"]\n";
    let (found, warnings) = reports(&project("passed_to_exclude_module", SCOPE, module));
    assert_eq!(found, ["shop/passes.py:14 <module>.<locals>.<lambda>"]);
    assert!(warnings.is_empty(), "{warnings:?}");
    let function = "exclude = [\"shop.rules.is_big\"]\n";
    let (found, warnings) = reports(&project("passed_to_exclude_function", SCOPE, function));
    assert_eq!(
        found,
        [
            "shop/passes.py:14 <module>.<locals>.<lambda>",
            "shop/rules.py:12 <module>.<locals>.<lambda>",
        ]
    );
    assert!(warnings.is_empty(), "{warnings:?}");
}

/// A callback registry of the project, called through instances.
const EVENTS: &str = "\
from collections.abc import Callable


class Registry:
    def register(self, name: str, on: Callable[[dict], None], cleanup: Callable[[], None] | None = None) -> None:
        pass

    def unregister(self, name: str, on: Callable[[dict], None]) -> None:
        pass

    @classmethod
    def subscribe(cls, on: Callable[[dict], None]) -> None:
        pass


class Other:
    def register(self, name: str, callback: Callable[[dict], None]) -> None:
        pass


registry = Registry()
";

/// A project whose one boundary forbids sleeping in what the calls pass to `parameter` of
/// `passed_to`, with `fleet/events.py` and the modules `files` gives.
fn registry_project(
    name: &str,
    (passed_to, parameter): (&str, &str),
    files: &[(&str, &str)],
) -> Project {
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        &format!(
            "[project]\nname = \"fleet\"\n\n[tool.heki.lint]\nselect = [\"EFF201\"]\n\n[[tool.heki.effect-boundaries]]\nname = \"callbacks-do-not-sleep\"\nscopes = [{{ passed-to = \"{passed_to}\", parameter = \"{parameter}\" }}]\nforbid = [\"sleep\"]\n"
        ),
    )
    .write("fleet/__init__.py", "")
    .write("fleet/events.py", EVENTS);
    for (path, text) in files {
        p.write(path, text);
    }
    p
}

/// The module-level instance other modules import, a local instance, a parameter, an attribute
/// and a member of a union typed `Registry`, and the method called through the class: each call
/// of `register` passes its `on` (by keyword or at its position past the receiver, also where
/// the union's other member names that position otherwise). `notify` does not sleep, `purge` is
/// passed to `cleanup`, and `Other.register` is another method.
const HOOKS: &str = "\
import time

from fleet.events import Other, Registry, registry


def save_snapshot(event):
    time.sleep(1)


def notify(event):
    print(event)


def purge():
    time.sleep(2)


def by_position(event):
    time.sleep(3)


def through_class(event):
    time.sleep(4)


def dump(event):
    time.sleep(5)


def annotated(event):
    time.sleep(6)


def through_attribute(event):
    time.sleep(7)


def either(event):
    time.sleep(8)


def other(event):
    time.sleep(9)


class App:
    def __init__(self) -> None:
        self.registry = Registry()


registry.register(\"trip_end\", on=save_snapshot, cleanup=purge)
registry.register(\"trip_start\", on=notify)
registry.register(\"alert\", on=lambda event: time.sleep(10))
registry.register(\"position\", by_position)
Registry.register(registry, \"class\", on=through_class)


def setup(reg: Registry, app: App, maybe: Registry | Other) -> None:
    local = Registry()
    local.register(\"local\", on=dump)
    reg.register(\"annotated\", on=annotated)
    app.registry.register(\"attribute\", on=through_attribute)
    maybe.register(\"either\", either)
    Other().register(\"other\", other)
";

/// `passed-to` naming a method through its class selects what every call of the method passes
/// to the parameter, on any instance heki types as the class: the registry shape, where the
/// callbacks are registered on instances.
#[test]
fn a_method_selects_what_its_calls_on_instances_pass() {
    let p = registry_project(
        "passed_to_method",
        ("fleet.events.Registry.register", "on"),
        &[("fleet/hooks.py", HOOKS)],
    );
    let (found, warnings) = reports(&p);
    assert_eq!(
        found,
        [
            "fleet/hooks.py:19 by_position",
            "fleet/hooks.py:23 through_class",
            "fleet/hooks.py:27 dump",
            "fleet/hooks.py:31 annotated",
            "fleet/hooks.py:35 through_attribute",
            "fleet/hooks.py:39 either",
            "fleet/hooks.py:53 <module>.<locals>.<lambda>",
            "fleet/hooks.py:7 save_snapshot",
        ],
        "{warnings:?}"
    );
    assert!(warnings.is_empty(), "{warnings:?}");
}

/// A `lambda-parameters` table naming a method through its class types the lambdas its calls
/// pass, which the method's annotation does not: without the table the lambda's read of
/// `status` is of no class the boundary forbids, with it the read is `Order.status` at the
/// call on the module-level instance and at the call through a subclass's `self`. A class the
/// lambdas' module does not have is the configuration error of the table, naming the method.
#[test]
fn lambda_parameters_type_the_lambdas_passed_to_a_method() {
    let p = registry_project(
        "passed_to_method_typed",
        ("fleet.events.Registry.register", "on"),
        &[
            (
                "fleet/state.py",
                "class Order:\n    status = \"new\"\n    total = 0\n",
            ),
            (
                "fleet/hooks.py",
                "from fleet.events import Registry, registry\nfrom fleet.state import Order\n\n\ndef wire():\n    registry.register(\"paid\", on=lambda order: order.status == \"paid\")\n    registry.register(\"sum\", lambda order: order.total > 0)\n\n\nclass Audit(Registry):\n    def wire(self):\n        self.register(\"seen\", lambda order: order.status)\n",
            ),
        ],
    );
    let config = p.read("pyproject.toml");
    let config = config.replace(
        "forbid = [\"sleep\"]",
        "forbid-reads = [\"fleet.state.Order.status\"]",
    );
    p.write("pyproject.toml", &config);
    let (found, warnings) = reports(&p);
    assert!(found.is_empty(), "{found:?} {warnings:?}");
    let table = |classes: &str| {
        format!(
            "{config}\n[[tool.heki.lambda-parameters]]\npassed-to = \"fleet.events.Registry.register\"\nparameter = \"on\"\nclasses = {classes}\n"
        )
    };
    p.write("pyproject.toml", &table("[\"Order\"]"));
    let (found, warnings) = reports(&p);
    assert_eq!(
        found,
        [
            "fleet/hooks.py:12 Audit.wire.<locals>.<lambda>",
            "fleet/hooks.py:6 wire.<locals>.<lambda>",
        ],
        "{warnings:?}"
    );
    p.write("pyproject.toml", &table("[\"Ordr\"]"));
    let (code, stdout, stderr) = p.check(&["--no-cache"]);
    assert_eq!(code, 2, "{stdout}{stderr}");
    assert!(
        stderr.contains("`lambda-parameters` class `Ordr` for parameter `on` of `fleet.events.Registry.register` names no class in `fleet.hooks`"),
        "{stderr}"
    );
}

/// Subclasses of the registry, in another module: an override calling `super()`, a subclass
/// keeping the method, and a method of the subclass registering through `self`.
const MORE: &str = "\
import time

from fleet.events import Registry


def through_self(event):
    time.sleep(1)


class AuditRegistry(Registry):
    def register(self, name, on, cleanup=None):
        super().register(name, on, cleanup)


class QuietRegistry(Registry):
    def wire(self) -> None:
        self.register(\"self\", on=through_self)


class RenamedRegistry(Registry):
    def register(self, name, callback, cleanup=None):
        super().register(name, callback, cleanup)


class Hooks:
    def register(self, name, on, cleanup=None):
        pass


class MixedRegistry(Hooks, Registry):
    pass


class Alternates(Registry):
    def register_later(self, name, on, cleanup=None):
        pass


class AliasRegistry(Alternates):
    register = Alternates.register_later
";

const SUBCLASS_HOOKS: &str = "\
import time

from fleet.events import Registry
from fleet.more import AliasRegistry, AuditRegistry, MixedRegistry, QuietRegistry, RenamedRegistry


def audited(event):
    time.sleep(1)


def quiet(event):
    time.sleep(2)


def plain(event):
    time.sleep(3)


def renamed(event):
    time.sleep(4)


def subscribed(event):
    time.sleep(5)


def chosen(event):
    time.sleep(6)


AuditRegistry().register(\"audit\", on=audited)
QuietRegistry().register(\"quiet\", on=quiet)
Registry().register(\"plain\", on=plain)
RenamedRegistry().register(\"renamed\", renamed)
Registry.subscribe(on=subscribed)


def pick(flag: bool) -> None:
    cls = AuditRegistry if flag else QuietRegistry
    cls.subscribe(on=chosen)


def mixed(event):
    time.sleep(7)


MixedRegistry().register(\"mixed\", on=mixed)


def aliased(event):
    time.sleep(8)


AliasRegistry().register(\"alias\", aliased)
";

/// The calls on an instance of a project subclass are calls of the method, whether the subclass
/// overrides it (`AuditRegistry`, bound by the override's signature), keeps it
/// (`QuietRegistry`), runs a mixin's method of the name (`MixedRegistry`), or names a base's
/// other method (`AliasRegistry`, bound by that method's signature). `RenamedRegistry`'s override takes the callback as `callback`, which the
/// table's method does not have: the table names no `callback`, and its `on` is not what that
/// override's calls pass. A subclass's method named through the subclass
/// (`QuietRegistry.register`, defined on `Registry`) selects the calls on the subclass only: a
/// `Registry` may be no `QuietRegistry`. A class method is called through the class and through
/// one of several subclasses.
#[test]
fn a_method_selects_the_calls_on_a_subclass_instance() {
    let files = [("fleet/more.py", MORE), ("fleet/hooks.py", SUBCLASS_HOOKS)];
    for (passed_to, parameter, expected, warning) in [
        (
            "fleet.events.Registry.register",
            "on",
            &[
                "fleet/hooks.py:12 quiet",
                "fleet/hooks.py:16 plain",
                "fleet/hooks.py:44 mixed",
                "fleet/hooks.py:51 aliased",
                "fleet/hooks.py:8 audited",
                "fleet/more.py:7 through_self",
            ][..],
            None,
        ),
        (
            "fleet.more.QuietRegistry.register",
            "on",
            &["fleet/hooks.py:12 quiet", "fleet/more.py:7 through_self"][..],
            None,
        ),
        (
            "fleet.events.Registry.register",
            "callback",
            &[][..],
            Some("names no parameter `callback` of `fleet.events.Registry.register`"),
        ),
        (
            "fleet.events.Registry.subscribe",
            "on",
            &["fleet/hooks.py:24 subscribed", "fleet/hooks.py:28 chosen"][..],
            None,
        ),
    ] {
        let p = registry_project("passed_to_method_subclass", (passed_to, parameter), &files);
        let (found, warnings) = reports(&p);
        assert_eq!(found, expected, "{passed_to} {parameter}: {warnings:?}");
        match warning {
            None => assert!(warnings.is_empty(), "{passed_to}: {warnings:?}"),
            Some(warning) => assert!(
                warnings.len() == 1 && warnings[0].contains(warning),
                "{passed_to}: {warnings:?}"
            ),
        }
    }
}

/// A method no call uses selects nothing, and the `unmatched-contract-entries` warning says
/// that no call of the method passes a function there. So are a method the class does not
/// have, a parameter the method does not have, and a method named through a module-level
/// instance, the last naming the method through its class.
#[test]
fn a_method_no_call_uses_selects_nothing() {
    for (passed_to, parameter, expected) in [
        (
            "fleet.events.Registry.unregister",
            "on",
            "names no function or lambda passed there by a call of the method in the analyzed files",
        ),
        (
            "fleet.events.Registry.regster",
            "on",
            "names no method `regster` of `fleet.events.Registry` in the analyzed files",
        ),
        (
            "fleet.events.Registry.register",
            "onn",
            "names no parameter `onn` of `fleet.events.Registry.register` in the analyzed files; `on` exists",
        ),
        (
            "fleet.events.registry.register",
            "on",
            "names a method through an instance: a passed-to table names it through its class, `fleet.events.Registry.register`",
        ),
    ] {
        let p = registry_project(
            "passed_to_method_unused",
            (passed_to, parameter),
            &[("fleet/hooks.py", HOOKS)],
        );
        let (found, warnings) = reports(&p);
        assert_eq!(found, Vec::<String>::new(), "{passed_to}");
        assert!(
            warnings.len() == 1 && warnings[0].contains(expected),
            "{passed_to}: {warnings:?}"
        );
    }
}

/// A call on a receiver typed as the class whose subclasses override the method more times than
/// heki follows a call's candidates, alone or with another class's method in a union: heki does
/// not resolve what the call runs, as for any other rule, so it binds nothing and the table
/// warns that no call passes a function there. With one override fewer the union's call runs
/// as many methods as heki follows, and the callback is selected.
#[test]
fn a_call_running_more_overrides_than_heki_follows_selects_nothing() {
    let nothing = "names no function or lambda passed there by a call of the method";
    for (overrides, receiver, expected, warning) in [
        (9, "Registry", &[][..], Some(nothing)),
        (7, "Registry | Other", &[][..], Some(nothing)),
        (
            6,
            "Registry | Other",
            &["fleet/plugins.py:7 crowded"][..],
            None,
        ),
    ] {
        let mut plugins = format!(
            "import time\n\nfrom fleet.events import Other, Registry\n\n\ndef crowded(event):\n    time.sleep(1)\n\n\ndef wire(registry: {receiver}) -> None:\n    registry.register(\"crowded\", on=crowded)\n"
        );
        for i in 0..overrides {
            plugins.push_str(&format!(
                "\n\nclass Plugin{i}(Registry):\n    def register(self, name, on, cleanup=None):\n        pass\n"
            ));
        }
        let p = registry_project(
            "passed_to_method_crowded",
            ("fleet.events.Registry.register", "on"),
            &[("fleet/plugins.py", &plugins)],
        );
        let (found, warnings) = reports(&p);
        assert_eq!(found, expected, "{overrides} {receiver}");
        match warning {
            None => assert!(warnings.is_empty(), "{overrides} {receiver}: {warnings:?}"),
            Some(warning) => assert!(
                warnings.len() == 1 && warnings[0].contains(warning),
                "{overrides} {receiver}: {warnings:?}"
            ),
        }
    }
}
