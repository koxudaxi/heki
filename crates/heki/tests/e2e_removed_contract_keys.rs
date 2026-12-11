//! The contract keys and forms heki no longer reads, with no new key to write them in: each is a
//! configuration error whose help says what checks it now (end to end, through the real binary).

mod common;

use common::Project;

const SITE: &str = "https://heki.koxudaxi.dev/";

/// A project with one module and `config` after its `[project]` table.
fn project(name: &str, config: &str) -> Project {
    let p = Project::new(name);
    p.write("pkg/__init__.py", "")
        .write(
            "pkg/store.py",
            "class Store:\n    def __init__(self):\n        self.items = []\n",
        )
        .write(
            "pyproject.toml",
            &format!("[project]\nname = \"t\"\n\n{config}"),
        );
    p
}

/// `heki check` fails with exit code 2, writes nothing to stdout, and prints `lines` (in this
/// order) on stderr.
fn fails_with(p: &Project, lines: &[&str]) {
    let (code, stdout, stderr) = p.heki(&["check"]);
    assert_eq!(code, 2, "{stdout}{stderr}");
    assert!(stdout.is_empty(), "{stdout}");
    let text = format!("\n{stderr}");
    let mut rest = text.as_str();
    for line in lines {
        let at = (rest.find(&format!("\n{line}")))
            .unwrap_or_else(|| panic!("no line `{line}` in order in:\n{stderr}"));
        rest = &rest[at + 1 + line.len()..];
    }
}

const EXEMPT: &str = "is removed: list the methods in";
const PROTOCOLS: &str = "`protocol-subclasses` is removed: an `allowed-protocols` entry takes in the subclasses of the protocols it matches, and a selector table leaves classes out with `exclude` (`{ names = [\"*Host\"], exclude = [\"pkg.Impl\"] }`)";

/// Each removed key of the ownership contracts is an unknown key whose help says what checks it
/// now: another key, or a project test. Its defaults table reads the same help.
#[test]
fn removed_ownership_keys_say_what_checks_them_now() {
    let tables = [
        (
            "write-owners",
            "targets = [\"pkg.store.Store.items\"]",
            "allowed-writers",
        ),
        (
            "read-owners",
            "targets = [\"pkg.store.Store.items\"]",
            "allowed-readers",
        ),
        (
            "call-owners",
            "targets = [\"pkg.store.Store\"]",
            "allowed-callers",
        ),
    ];
    for (kind, targets, allowed) in tables {
        let exempt = format!(
            "  = help: `exempt-methods` {EXEMPT} `{allowed}`, a method name as a function table (`{{ methods = \"__deepcopy__\" }}`)"
        );
        let protocols = format!("  = help: {PROTOCOLS}");
        let docs = format!("  = docs: {SITE}configuration/#{kind}");
        for (key, line, help) in [
            (
                "exempt-methods",
                "exempt-methods = [\"__deepcopy__\"]",
                &exempt,
            ),
            (
                "protocol-subclasses",
                "protocol-subclasses = false",
                &protocols,
            ),
        ] {
            let p = project(
                &format!("removed_{kind}_{key}"),
                &format!("[[tool.heki.{kind}]]\nname = \"c\"\n{targets}\n{line}\n"),
            );
            let error =
                format!("error: pyproject.toml:7:1: unknown key `{key}` in [[tool.heki.{kind}]]");
            fails_with(&p, &[&error, help, &docs]);
            let p = project(
                &format!("removed_{kind}_defaults_{key}"),
                &format!("[tool.heki.{kind}-defaults]\n{line}\n"),
            );
            let error = format!(
                "error: pyproject.toml:5:1: unknown key `{key}` in [tool.heki.{kind}-defaults]"
            );
            fails_with(&p, &[&error, help, &docs]);
        }
    }
    let inspected =
        "in a project test over the writes `heki inspect --project` lists (`writes.attrs`)";
    let cases = [
        (
            "allowed-writers-marked-by = [\"pkg.store.*\"]",
            "  = help: `allowed-writers-marked-by` is removed: check what `allowed-writers` may name in a project test that reads the configuration".to_owned(),
        ),
        (
            "allowed-writers-decorated-by = [\"pkg.store.operation\"]",
            "  = help: `allowed-writers-decorated-by` is removed: check the decorators of the functions `allowed-writers` names in a project test that reads the configuration and the code with `ast`".to_owned(),
        ),
        (
            "forbid-cached-property-on = [\"pkg.store.Store\"]",
            "  = help: `forbid-cached-property-on` is removed: check it in a project test, no `functools.cached_property` in `vars(cls)` of the classes and of their subclasses (`cls.__subclasses__()`)".to_owned(),
        ),
        (
            "unlisted-dict-keys = \"report\"",
            format!("  = help: `unlisted-dict-keys` is removed: check the `__dict__` keys the code writes {inspected}"),
        ),
        (
            "unlisted-attributes = \"inventory\"",
            format!("  = help: `unlisted-attributes` is removed: check the attributes the code writes {inspected}"),
        ),
        (
            "universe = [\"pkg.store.Store\"]",
            format!("  = help: `universe` is removed: check the attributes the code writes {inspected}"),
        ),
    ];
    let docs = format!("  = docs: {SITE}configuration/#write-owners");
    for (i, (line, help)) in cases.iter().enumerate() {
        let key = line.split_once(' ').unwrap().0;
        let p = project(
            &format!("removed_write_owners_{i}"),
            &format!(
                "[[tool.heki.write-owners]]\nname = \"c\"\ntargets = [\"pkg.store.Store.items\"]\n{line}\n"
            ),
        );
        let error =
            format!("error: pyproject.toml:7:1: unknown key `{key}` in [[tool.heki.write-owners]]");
        fails_with(&p, &[&error, help, &docs]);
        let p = project(
            &format!("removed_write_owners_defaults_{i}"),
            &format!("[tool.heki.write-owners-defaults]\n{line}\n"),
        );
        let error = format!(
            "error: pyproject.toml:5:1: unknown key `{key}` in [tool.heki.write-owners-defaults]"
        );
        fails_with(&p, &[&error, help, &docs]);
    }
}

const LAMBDA_PARAMETERS: &str = "  = help: `lambda-parameters` is removed from `effect-boundaries`: the classes belong to the lambdas, so a top-level `lambda-parameters` table names the callable and the parameter they are passed to";

/// `lambda-parameters` of an effect boundary, and of its defaults table, is an unknown key whose
/// help shows the `lambda-parameters` tables typing what the boundaries' classes typed, read from
/// the configuration folded with the key: one for each passed-to table of a boundary's scopes,
/// in any file, with its own key or the default's, the first for each callable and parameter,
/// and none for a boundary without one.
#[test]
fn lambda_parameters_of_a_boundary_move_to_a_table_of_their_own() {
    let docs = format!("  = docs: {SITE}contracts/effects/#types-of-the-lambdas-parameters");
    let table = |passed_to: &str, parameter: &str, classes: &str| {
        format!(
            "  = help: `[[tool.heki.lambda-parameters]]` with `passed-to = \"{passed_to}\"`, `parameter = \"{parameter}\"`, and `classes = {classes}`"
        )
    };
    let p = project(
        "removed_lambda_parameters",
        "[[tool.heki.effect-boundaries]]\nname = \"gate\"\nscopes = [{ passed-to = \"pkg.passes.PassSpec\", parameter = \"when\" }, { passed-to = \"pkg.passes.PassSpec\", parameter = \"run\" }]\nlambda-parameters = [\"Parser\", \"_\"]\nforbid = [\"sleep\"]\n\n[[tool.heki.effect-boundaries]]\nname = \"untyped\"\nscopes = [{ passed-to = \"pkg.passes.register\", parameter = \"callback\" }]\nforbid = [\"sleep\"]\n",
    );
    fails_with(
        &p,
        &[
            "error: pyproject.toml:7:1: unknown key `lambda-parameters` in [[tool.heki.effect-boundaries]]",
            LAMBDA_PARAMETERS,
            &table("pkg.passes.PassSpec", "when", "[\"Parser\", \"_\"]"),
            &table("pkg.passes.PassSpec", "run", "[\"Parser\", \"_\"]"),
            &docs,
        ],
    );
    let (_, _, stderr) = p.heki(&["check"]);
    assert_eq!(stderr.matches("= help: `[[").count(), 2, "{stderr}");
    let p = project(
        "removed_lambda_parameters_defaults",
        "[tool.heki.effect-boundaries-defaults]\nlambda-parameters = [\"pkg.state.*\"]\nforbid = [\"sleep\"]\n\n[[tool.heki.effect-boundaries]]\nname = \"own\"\nscopes = [{ passed-to = \"pkg.passes.PassSpec\", parameter = \"when\" }]\nlambda-parameters = [\"Parser\"]\n\n[[tool.heki.effect-boundaries]]\nname = \"named\"\nscopes = [\"pkg.store\"]\n\n[[tool.heki.effect-boundaries]]\nname = \"defaulted\"\nscopes = [{ passed-to = \"pkg.passes.PassSpec\", parameter = \"when\" }, { passed-to = \"pkg.passes.register\", parameter = \"callback\" }]\n",
    );
    fails_with(
        &p,
        &[
            "error: pyproject.toml:5:1: unknown key `lambda-parameters` in [tool.heki.effect-boundaries-defaults]",
            LAMBDA_PARAMETERS,
            &table("pkg.passes.PassSpec", "when", "[\"Parser\"]"),
            &table("pkg.passes.register", "callback", "[\"pkg.state.*\"]"),
            &docs,
        ],
    );
    let (_, _, stderr) = p.heki(&["check"]);
    assert_eq!(stderr.matches("= help: `[[").count(), 2, "{stderr}");
    // The configuration folded: a boundary of an included file takes the main file's default.
    let p = project(
        "removed_lambda_parameters_folded",
        "[tool.heki]\ninclude = [\"more.toml\"]\n\n[tool.heki.effect-boundaries-defaults]\nlambda-parameters = [\"Parser\"]\nforbid = [\"sleep\"]\n",
    );
    p.write(
        "more.toml",
        "[[effect-boundaries]]\nname = \"registered\"\nscopes = [{ passed-to = \"pkg.passes.register\", parameter = \"callback\" }]\n",
    );
    fails_with(
        &p,
        &[
            "error: pyproject.toml:8:1: unknown key `lambda-parameters` in [tool.heki.effect-boundaries-defaults]",
            LAMBDA_PARAMETERS,
            &table("pkg.passes.register", "callback", "[\"Parser\"]"),
            &docs,
        ],
    );
    // When the configuration does not fold (an included file that is not TOML), and in a
    // heki.toml, where the table has no `tool.heki.` prefix, for a boundary with no passed-to
    // table, which typed nothing, the help names no callable.
    let keys = "with `passed-to` and `parameter` naming the callable and the parameter the lambdas are passed to, and `classes` the classes of their parameters";
    let p = project(
        "removed_lambda_parameters_unfolded",
        "[tool.heki]\ninclude = [\"more.toml\"]\n\n[[tool.heki.effect-boundaries]]\nname = \"gate\"\nscopes = [{ passed-to = \"pkg.passes.PassSpec\", parameter = \"when\" }]\nlambda-parameters = [\"Parser\"]\nforbid = [\"sleep\"]\n",
    );
    p.write("more.toml", "[[effect-boundaries]\n");
    fails_with(
        &p,
        &[
            "error: pyproject.toml:10:1: unknown key `lambda-parameters` in [[tool.heki.effect-boundaries]]",
            LAMBDA_PARAMETERS,
            &format!("  = help: `[[tool.heki.lambda-parameters]]` {keys}"),
            &docs,
        ],
    );
    let p = project("removed_lambda_parameters_heki_toml", "");
    p.write(
        "heki.toml",
        "[[effect-boundaries]]\nname = \"named\"\nscopes = [\"pkg.store\"]\nlambda-parameters = [\"Parser\"]\nforbid = [\"sleep\"]\n",
    );
    fails_with(
        &p,
        &[
            "error: heki.toml:4:1: unknown key `lambda-parameters` in [[effect-boundaries]]",
            LAMBDA_PARAMETERS,
            &format!("  = help: `[[lambda-parameters]]` {keys}"),
            &docs,
        ],
    );
}

/// A `path-boundaries` table, and its defaults table, are unknown tables whose help names the
/// test that keeps tests off the files instead, and `EFF202` is a removed rule code.
#[test]
fn path_boundaries_and_its_rule_are_removed() {
    let help = "  = help: `path-boundaries` and its rule `EFF202` are removed: keep tests off the files below a directory with a project test or a fixture";
    let docs = format!("  = docs: {SITE}configuration/#top-level-settings");
    for (i, (table, at)) in [
        ("[[tool.heki.path-boundaries]]\nname = \"golden\"\nroots = [\"tests/data\"]\nscopes = [\"tests.*\"]\nforbid = [\"read\"]\n", "4:13: unknown key `path-boundaries`"),
        ("[tool.heki.path-boundaries-defaults]\nfail = true\n", "4:12: unknown key `path-boundaries-defaults`"),
    ]
    .into_iter()
    .enumerate()
    {
        let p = project(&format!("removed_path_boundaries_{i}"), table);
        let error = format!("error: pyproject.toml:{at} in [tool.heki]");
        fails_with(&p, &[&error, help, &docs]);
    }
    let p = project(
        "removed_path_boundary_rule",
        "[tool.heki.lint]\nextend-select = [\"EFF202\"]\n",
    );
    fails_with(
        &p,
        &[
            "error: pyproject.toml:5:18: unknown rule selector `EFF202` in `lint.extend-select`",
            "  = help: `EFF202` (path-boundary-violation) was removed: a project test or a fixture keeps tests off the files below a directory, as the `path-boundaries` contract did",
        ],
    );
}

/// A call target with an argument list, by value, glob, comparison, `<dynamic>`, or position,
/// and one on any receiver, is an entry in a removed form: the error lists each with no new
/// spelling, in `call-owners` targets and in a boundary's `forbid-calls`.
#[test]
fn call_targets_with_arguments_are_removed_forms() {
    let config = "\
[[tool.heki.call-owners]]
name = \"c\"
targets = [\"pkg.store.Store(items=True)\", \"*(module=\\\"pkg.*\\\")\", \"*(stacklevel>2)\", \"*(stacklevel=<dynamic>)\", \"*(0=\\\"#\\\")\", \"<any>.split(\\\"#\\\")\", \"pkg.store.Store\"]

[[tool.heki.effect-boundaries]]
name = \"b\"
scopes = [\"pkg\"]
forbid-calls = [\"pkg.store.Store(items=1)\"]
";
    let p = project("removed_argument_lists", config);
    fails_with(
        &p,
        &[
            "error: pyproject.toml:6:1: 7 configuration entries are written in a form heki no longer reads",
            "  = help: a call target with an argument list or `<any>` is removed: check the arguments in a project test, with `ast` at the calls `heki inspect --project` lists (`calls`), or over every call for `*(...)` and `<any>` (7): pyproject.toml:6 `pkg.store.Store(items=True)`, pyproject.toml:6 `*(module=\"pkg.*\")`, pyproject.toml:6 `*(stacklevel>2)`, and 4 more",
            "  = help: `--output-format json` lists every entry with how it is written now",
        ],
    );
}

/// With `--output-format json`, the error lists each call target in a removed form with no
/// spelling to write instead, at the line of its list.
#[test]
fn json_lists_the_call_targets_in_removed_forms_with_no_spelling_instead() {
    let config = "\
[[tool.heki.call-owners]]
name = \"c\"
targets = [\"pkg.store.Store(items=True)\", \"<any>.split(\\\"#\\\")\", \"pkg.store.Store\"]

[[tool.heki.effect-boundaries]]
name = \"b\"
scopes = [\"pkg\"]
forbid-calls = [\"pkg.store.Store(items=1)\"]
";
    let p = project("removed_argument_lists_json", config);
    let (code, stdout, stderr) = p.heki(&["check", "--output-format", "json"]);
    assert_eq!(code, 2, "{stdout}{stderr}");
    let error: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    let entry = |key: &str, entry: &str, line: u64| {
        serde_json::json!({
            "key": key, "entry": entry, "instead": [],
            "place": {"file": "pyproject.toml", "line": line},
        })
    };
    assert_eq!(
        error["error"]["entries"],
        serde_json::json!([
            entry("call-owners.targets", "pkg.store.Store(items=True)", 6),
            entry("call-owners.targets", "<any>.split(\"#\")", 6),
            entry(
                "effect-boundaries.forbid-calls",
                "pkg.store.Store(items=1)",
                11
            ),
        ])
    );
    assert_eq!(
        error["error"]["message"],
        "3 configuration entries are written in a form heki no longer reads"
    );
}
