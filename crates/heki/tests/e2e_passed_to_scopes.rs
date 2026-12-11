//! Passed-to tables in the `scopes` of an effect boundary end to end through the real binary
//! (`{ passed-to = "shop.passes.PassSpec", parameter = "when" }`): the functions and lambdas
//! the calls of a callable pass to one of its parameters, by keyword or by position, in every
//! module, with the callable named where it is defined or where a module re-exports it. The
//! entries that name nothing, the tables written wrong, and the removed scope strings.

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
            "[project]\nname = \"shop\"\n\n[tool.heki.lint]\nselect = [\"EFF201\"]\n\n[[tool.heki.effect-boundaries]]\nname = \"conditions-read-no-total\"\nscopes = {scopes}\n{typed}forbid-reads = [\"Order.total\"]\n"
        ),
    )
    .write("shop/__init__.py", "from shop.passes import PassSpec, PlainSpec\n")
    .write("shop/core/__init__.py", "")
    .write("shop/core/models.py", MODELS)
    .write("shop/passes.py", PASSES)
    .write("shop/rules.py", RULES);
    p
}

/// `path:line qualname` of every `EFF201` report, sorted, and the run's warnings.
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
        .filter(|l| l.starts_with("warning: "))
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

/// `lambda-parameters` types the lambdas a passed-to table selects where no annotation does:
/// the `PlainSpec` lambda's `order` is an `Order` only with it.
#[test]
fn lambda_parameters_types_the_selected_lambdas() {
    let scope = "[{ passed-to = \"shop.passes.PlainSpec\", parameter = \"when\" }]";
    let (untyped, _) = reports(&project("passed_to_untyped", scope, ""));
    assert_eq!(untyped, Vec::<String>::new());
    let typed = "lambda-parameters = [\"shop.core.models.Order\"]\n";
    let (found, warnings) = reports(&project("passed_to_typed", scope, typed));
    assert_eq!(found, ["shop/rules.py:13 <module>.<locals>.<lambda>"]);
    assert!(warnings.is_empty(), "{warnings:?}");
}

/// A table naming no project class or function, or a parameter the callable does not have, is
/// an `unmatched-contract-entries` warning, the latter with the parameters like it.
#[test]
fn a_passed_to_table_naming_nothing_is_unmatched() {
    for (scope, expected) in [
        (
            "[{ passed-to = \"shop.passes.PassSpek\", parameter = \"when\" }]",
            "names no class or function in the analyzed files",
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

/// A passed-to table written as an array of tables (`[[effect-boundaries.scopes]]`) is the
/// scope its inline table is: it takes the `lambda-parameters` of the defaults, in
/// pyproject.toml and in heki.toml. `register` has no annotation, so only the default types
/// the lambda's `state`.
#[test]
fn a_passed_to_table_in_an_array_of_tables_takes_the_lambda_parameters_default() {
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
                "{head}[{prefix}lint]\nselect = [\"EFF201\"]\n\n[{prefix}effect-boundaries-defaults]\nlambda-parameters = [\"m.State\"]\n\n[[{prefix}effect-boundaries]]\nname = \"callbacks-read-no-flag\"\nforbid-reads = [\"m.State.flag\"]\n\n[[{prefix}effect-boundaries.scopes]]\npassed-to = \"m.register\"\nparameter = \"callback\"\n"
            ),
        )
        .write("m.py", module);
        let (found, warnings) = reports(&p);
        assert_eq!(found, ["m.py:10 <module>.<locals>.<lambda>"], "{file}");
        assert!(warnings.is_empty(), "{file}: {warnings:?}");
    }
}

/// A lambda a passed-to table selects in a function an `exempt-decorators` entry exempts is
/// exempt with that function, and uses the entry: only the lambda of `plain` is reported, and
/// `unused-allowances` names no entry.
#[test]
fn a_selected_lambda_of_an_exempt_function_is_exempt() {
    let p = Project::new("passed_to_exempt_function");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"m\"\n\n[tool.heki.lint]\nselect = [\"EFF201\"]\n\n[[tool.heki.effect-boundaries]]\nname = \"callbacks-read-no-environment\"\nscopes = [{ passed-to = \"m.register\", parameter = \"callback\" }]\nforbid = [\"reads-environment\"]\nexempt-decorators = [{ name = \"marks.allow_env\" }]\nunused-allowances = \"warning\"\n",
    )
    .write("marks.py", "def allow_env(reason):\n    return lambda f: f\n")
    .write(
        "m.py",
        "import os\n\nfrom marks import allow_env\n\n\ndef register(callback):\n    return callback\n\n\n@allow_env(\"reads the token\")\ndef exempt():\n    register(lambda: os.getenv(\"A\"))\n\n\ndef plain():\n    register(lambda: os.getenv(\"B\"))\n",
    );
    let (found, warnings) = reports(&p);
    assert_eq!(found, ["m.py:16 plain.<locals>.<lambda>"]);
    assert!(warnings.is_empty(), "{warnings:?}");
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
