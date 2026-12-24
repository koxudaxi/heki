//! What a contract pattern names, end to end through the real binary. `pkg.*` names `pkg`
//! itself, every module below it, their bodies and the scopes nested in them, in every key. A
//! bare module names its own code and not its submodules. A function in a list of code names the
//! scopes nested in it, and a class its body, its methods, and theirs. A contract fails the run unless it sets `fail = false`. The forms with a
//! module part that have a dotted spelling and `{,.*}` fail the run with one configuration error
//! that says how each is written now, `module:[!<]*` among them: a function table in `scopes`
//! writes it, `exclude` taking out what its entries name inside its own table.

mod common;

use common::Project;
use serde_json::Value;

/// `shop` and `shop.core` read the environment in their bodies and in a function each (the
/// one of `shop.core` nested in another). `shop.core.uses` imports `shop.web` both ways.
fn shop(name: &str) -> Project {
    let p = Project::new(name);
    p.write(
        "shop/__init__.py",
        "import os\nA = os.environ.get(\"A\")\n\n\ndef top():\n    return os.getenv(\"T\")\n",
    )
    .write(
        "shop/core/__init__.py",
        "import os\nC = os.environ.get(\"C\")\n\n\ndef sub():\n    def inner():\n        return os.getenv(\"I\")\n\n    return inner\n",
    )
    .write("shop/web/__init__.py", "")
    .write("shop/web/views.py", "def view():\n    return 1\n")
    .write("shop/core/uses.py", "import shop.web\nfrom shop.web import views\n")
    .write(
        "shop/core/store.py",
        "class Order:\n    def __init__(self) -> None:\n        self.status = 0\n\n\nclass Store:\n    def save(self, o: Order) -> None:\n        def mark() -> None:\n            o.status = 1\n\n        mark()\n\n\ndef reset(o: Order) -> None:\n    o.status = 2\n",
    );
    p
}

/// The exit code and `(rule, path, line, qualname, severity)` of each report of `heki check`
/// under `config`.
#[allow(clippy::type_complexity)]
fn run(p: &Project, config: &str) -> (i32, Vec<(String, String, u64, String, String)>) {
    p.write("heki.toml", config);
    let (code, stdout, stderr) = p.heki(&["check", "--heuristic", "--output-format", "json"]);
    let diags: Vec<Value> =
        serde_json::from_str(&stdout).unwrap_or_else(|_| panic!("{stdout}{stderr}"));
    let reports = (diags.iter())
        .map(|d| {
            (
                d["rule_code"].as_str().unwrap().to_owned(),
                d["path"].as_str().unwrap().to_owned(),
                d["line"].as_u64().unwrap(),
                d["qualname"].as_str().unwrap().to_owned(),
                d["severity"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    (code, reports)
}

fn boundary(scopes: &str) -> String {
    format!(
        "[lint]\nselect = [\"EFF201\"]\n\n[[effect-boundaries]]\nname = \"no-env\"\nscopes = [{scopes}]\nforbid = [\"reads-environment\"]\n"
    )
}

/// The lines (path and qualname) of the environment reads a boundary reports.
fn reads(p: &Project, scopes: &str) -> Vec<(String, String)> {
    let (_, reports) = run(p, &boundary(scopes));
    (reports.into_iter())
        .map(|(_, path, _, q, _)| (path, q))
        .collect()
}

fn at(path: &str, qualname: &str) -> (String, String) {
    (path.to_owned(), qualname.to_owned())
}

const SHOP: &str = "shop/__init__.py";
const CORE: &str = "shop/core/__init__.py";

#[test]
fn package_star_names_the_package_its_bodies_and_nested_scopes() {
    let p = shop("pattern_meaning_star");
    let all = vec![
        at(SHOP, "<module>"),
        at(SHOP, "top"),
        at(CORE, "<module>"),
        at(CORE, "sub.<locals>.inner"),
    ];
    assert_eq!(reads(&p, "\"shop.*\""), all);
    assert_eq!(
        reads(
            &p,
            "\"shop.*\", \"shop.*.<module>\", \"shop.<module>\", \"shop\""
        ),
        all
    );
    // `shop` is the package's own code, its body included.
    let own = vec![at(SHOP, "<module>"), at(SHOP, "top")];
    assert_eq!(reads(&p, "\"shop\""), own);
}

#[test]
fn bare_module_names_its_own_code_and_not_its_submodules() {
    let p = shop("pattern_meaning_bare");
    assert_eq!(
        reads(&p, "\"shop\""),
        vec![at(SHOP, "<module>"), at(SHOP, "top")]
    );
    assert_eq!(
        reads(&p, "\"shop.core\""),
        vec![at(CORE, "<module>"), at(CORE, "sub.<locals>.inner")]
    );
}

#[test]
fn package_star_in_forbid_imports_names_the_package() {
    let p = shop("pattern_meaning_imports");
    let config = "[lint]\nselect = [\"IMP201\"]\n\n[[import-boundaries]]\nname = \"core-not-web\"\nimporters = [\"shop.core.*\"]\nforbid-imports = [\"shop.web.*\"]\n";
    let (_, reports) = run(&p, config);
    let lines: Vec<(String, u64)> = (reports.into_iter())
        .map(|(_, path, line, ..)| (path, line))
        .collect();
    assert_eq!(
        lines,
        vec![
            ("shop/core/uses.py".to_owned(), 1),
            ("shop/core/uses.py".to_owned(), 2)
        ]
    );
}

fn write_owners(allowed: &str, rest: &str) -> String {
    format!(
        "[lint]\nselect = [\"MUT201\"]\n\n[[write-owners]]\nname = \"status\"\ntargets = [\"Order.status\"]\nallowed-writers = [{allowed}]\n{rest}"
    )
}

#[test]
fn function_in_a_list_of_code_names_its_nested_scopes() {
    let p = shop("pattern_meaning_nested");
    let (code, reports) = run(&p, &write_owners("\"Store.save\", \"Order.__init__\"", ""));
    let qualnames: Vec<&str> = reports.iter().map(|r| r.3.as_str()).collect();
    assert_eq!(qualnames, ["reset"]);
    assert_eq!(code, 1);
    // A class names its body, its methods, and the scopes nested in them.
    let (_, reports) = run(
        &p,
        &write_owners("\"shop.core.store.Store\", \"Order.__init__\"", ""),
    );
    let qualnames: Vec<&str> = reports.iter().map(|r| r.3.as_str()).collect();
    assert_eq!(qualnames, ["reset"]);
    // A bare module names its functions and the scopes nested in them.
    let (_, reports) = run(&p, &write_owners("\"shop.core.store\"", ""));
    assert_eq!(reports, []);
    // `save.<locals>` is no definition, so it names nothing nested in `save`.
    let (_, reports) = run(
        &p,
        &write_owners("\"Store.save.<locals>\", \"Order.__init__\"", ""),
    );
    let qualnames: Vec<&str> = reports.iter().map(|r| r.3.as_str()).collect();
    assert_eq!(qualnames, ["Store.save.<locals>.mark", "reset"]);
}

/// `shop.core.admin` writes `Order.status` in a method, a method of a nested class, and a
/// method of a class defined in a function.
fn admin_shop(name: &str) -> Project {
    let p = shop(name);
    p.write(
        "shop/core/admin.py",
        "from shop.core.store import Order\n\n\nclass Admin:\n    class Desk:\n        def close(self, o: Order) -> None:\n            o.status = 3\n\n    def cancel(self, o: Order) -> None:\n        o.status = 4\n\n\ndef audit(o: Order) -> None:\n    class Probe:\n        def poke(self) -> None:\n            o.status = 5\n\n    Probe().poke()\n",
    );
    p
}

/// The qualnames of the reports of `heki check` under `config`.
fn qualnames(p: &Project, config: &str) -> Vec<String> {
    (run(p, config).1.into_iter()).map(|r| r.3).collect()
}

#[test]
fn class_in_a_list_of_code_names_its_methods_and_their_nested_scopes() {
    let p = admin_shop("pattern_meaning_class");
    let all = [
        "Admin.Desk.close",
        "Admin.cancel",
        "audit.<locals>.Probe.poke",
        "Store.save.<locals>.mark",
        "reset",
    ];
    assert_eq!(qualnames(&p, &write_owners("\"Order.__init__\"", "")), all);
    // By its full name or its last name, a nested class and a class defined in a function too.
    let allowed = "\"Order.__init__\", \"shop.core.store.Store\", \"Admin\", \"Probe\"";
    assert_eq!(qualnames(&p, &write_owners(allowed, "")), ["reset"]);
    // A nested class names its own methods, not those of the class holding it.
    assert_eq!(
        qualnames(&p, &write_owners("\"Order.__init__\", \"Admin.Desk\"", "")),
        all[1..]
    );
    // A forbidden class narrows the contract to its methods.
    let forbidden = write_owners("\"Order.__init__\"", "forbidden-writers = [\"Admin\"]\n");
    assert_eq!(qualnames(&p, &forbidden), all[..2]);
    // Each class entry allowed the writes of its methods: only the function writing nothing is
    // reported as unused.
    let used = write_owners(
        "\"Order.__init__\", \"Admin.Desk\", \"Probe\", \"shop.web.views.view\"",
        "unused-allowances = \"warning\"\n",
    );
    assert_eq!(
        qualnames(&p, &used),
        ["Admin.cancel", "Store.save.<locals>.mark", "reset"]
    );
    let (_, _, stderr) = p.heki(&["check"]);
    let unused: Vec<&str> = (stderr.lines())
        .filter(|l| l.ends_with("allowed no access in the analyzed files"))
        .collect();
    assert_eq!(unused.len(), 1, "{stderr}");
    assert!(
        unused[0].contains("entry `shop.web.views.view`"),
        "{stderr}"
    );
}

#[test]
fn class_in_the_exclude_of_a_table_in_a_list_of_code_names_its_methods() {
    let p = admin_shop("pattern_meaning_class_table");
    let table = |exclude: &str| {
        let allowed = format!(
            "{{ modules = [\"shop.core.admin\"], exclude = [{exclude}] }}, \"Order.__init__\""
        );
        write_owners(&allowed, "")
    };
    // The table selects the functions of the module, the methods of its classes, and the class
    // defined in `audit`. Excluding a class takes out its methods and its nested class too.
    assert_eq!(
        qualnames(&p, &table("\"shop.core.admin.Admin\"")),
        [
            "Admin.Desk.close",
            "Admin.cancel",
            "Store.save.<locals>.mark",
            "reset"
        ]
    );
    // Excluding a method takes out that method only.
    assert_eq!(
        qualnames(&p, &table("\"shop.core.admin.Admin.cancel\"")),
        ["Admin.cancel", "Store.save.<locals>.mark", "reset"]
    );
    // The class excludes something of the selection, a module outside it nothing.
    let config = table("\"shop.core.admin.Admin\", \"shop.web\"");
    let (_, stderr, _) = check_config(&p, &config, "concise");
    let warned: Vec<&str> = (stderr.lines())
        .filter(|l| l.contains("excludes nothing"))
        .collect();
    assert_eq!(warned.len(), 1, "{stderr}");
    assert!(
        warned[0].contains("`exclude` entry, `shop.web`,"),
        "{stderr}"
    );
}

#[test]
fn class_in_allowed_writers_names_its_methods() {
    let p = admin_shop("pattern_meaning_class_exempt");
    let config = |exempt: &str| {
        format!(
            "[lint]\nselect = [\"MUT208\"]\n\n[[invalidation]]\nname = \"status\"\ntargets = [\"Order.status\"]\ninvalidators = [\"shop.core.store.reset\"]\nallowed-writers = [{exempt}]\n"
        )
    };
    assert_eq!(
        qualnames(&p, &config("\"Order.__init__\"")),
        [
            "Admin.Desk.close",
            "Admin.cancel",
            "audit.<locals>.Probe.poke",
            "Store.save.<locals>.mark",
            "reset",
        ]
    );
    assert_eq!(
        qualnames(&p, &config("\"Order.__init__\", \"shop.core.admin.Admin\"")),
        [
            "audit.<locals>.Probe.poke",
            "Store.save.<locals>.mark",
            "reset"
        ]
    );
    // A table's `exclude` names the class with its methods here too.
    let table = "\"Order.__init__\", { modules = [\"shop.core.admin\"], exclude = [\"shop.core.admin.Admin\"] }";
    assert_eq!(
        qualnames(&p, &config(table)),
        [
            "Admin.Desk.close",
            "Admin.cancel",
            "Store.save.<locals>.mark",
            "reset",
        ]
    );
}

#[test]
fn contract_fails_the_run_unless_it_sets_fail_false() {
    let p = shop("pattern_meaning_fail");
    let (code, reports) = run(&p, &boundary("\"shop\""));
    assert_eq!((code, reports[0].4.as_str()), (1, "error"));
    let (code, reports) = run(&p, &format!("{}fail = false\n", boundary("\"shop\"")));
    assert_eq!((code, reports[0].4.as_str()), (0, "warning"));
}

#[test]
fn call_target_package_star_names_everything_below() {
    let p = shop("pattern_meaning_targets");
    p.write("shop/web/views.py", "from shop.core import sub\nfrom shop.core.store import reset\n\n\ndef view(o):\n    sub()\n    reset(o)\n");
    let config = "[lint]\nselect = [\"MUT204\"]\n\n[[call-owners]]\nname = \"core-calls\"\ntargets = [\"shop.core.*\"]\nallowed-callers = [\"shop.core.*\"]\n";
    let (_, reports) = run(&p, config);
    let lines: Vec<(&str, u64)> = reports.iter().map(|r| (r.1.as_str(), r.2)).collect();
    assert_eq!(lines, [("shop/web/views.py", 6), ("shop/web/views.py", 7)]);
}

/// The exit code, stderr and stdout of `heki check` under `config`, in `format`.
fn check_config(p: &Project, config: &str, format: &str) -> (i32, String, String) {
    p.write("heki.toml", config);
    let (code, stdout, stderr) = p.heki(&["check", "--output-format", format]);
    (code, stderr, stdout)
}

#[test]
fn a_removed_form_fails_the_run_with_its_dotted_spelling() {
    let p = shop("pattern_meaning_removed_one");
    let (code, stderr, _) = check_config(&p, &boundary("\"shop.core:sub\""), "full");
    assert_eq!(code, 2, "{stderr}");
    assert_eq!(
        stderr,
        "\
error: heki.toml:6:1: 1 configuration entry is written in a form heki no longer reads
  |
6 | scopes = [\"shop.core:sub\"]
  | ^
  = help: `module:name` is written `module.name` (1): heki.toml:6 `shop.core:sub` -> `shop.core.sub`
  = help: `--output-format json` lists every entry with how it is written now
  = docs: https://heki.koxudaxi.dev/contracts/migrating/#removed-forms-and-keys
"
    );
}

#[test]
fn removed_forms_of_two_kinds_get_a_line_each_with_their_count() {
    let p = shop("pattern_meaning_removed_kinds");
    let config = "[[effect-boundaries]]\nname = \"no-env\"\nscopes = [\"shop:top\", \"shop.core:sub\", \"shop.web{,.*}\"]\nforbid = [\"reads-environment\"]\n\n[[write-owners]]\ntargets = [\"shop.core.store:Order.status\"]\nallowed-writers = [\"shop.core.store:reset\", \"shop.core{,.*}\", \"shop.core.store:Store.save\"]\n";
    let (code, stderr, _) = check_config(&p, config, "full");
    assert_eq!(code, 2, "{stderr}");
    let lines: Vec<&str> = stderr.lines().collect();
    assert_eq!(
        lines[0],
        "error: heki.toml:3:1: 7 configuration entries are written in a form heki no longer reads"
    );
    assert_eq!(
        lines[4..],
        [
            "  = help: `module:name` is written `module.name` (5): heki.toml:3 `shop:top` -> `shop.top`, heki.toml:3 `shop.core:sub` -> `shop.core.sub`, heki.toml:7 `shop.core.store:Order.status` -> `shop.core.store.Order.status`, and 2 more",
            "  = help: `name{,.*}` is written `name.*` (2): heki.toml:3 `shop.web{,.*}` -> `shop.web.*`, heki.toml:8 `shop.core{,.*}` -> `shop.core.*`",
            "  = help: `--output-format json` lists every entry with how it is written now",
            "  = docs: https://heki.koxudaxi.dev/contracts/migrating/#removed-forms-and-keys",
        ]
    );
}

#[test]
fn json_lists_every_removed_entry() {
    let p = shop("pattern_meaning_removed_json");
    let config = "[[effect-boundaries]]\nname = \"no-env\"\nscopes = [\"shop:*\", \"shop.*:<module>\"]\nforbid = [\"reads-environment\"]\n\n[[write-owners]]\ntargets = [\"Order.status\", \"Order.tags['a:b']\", \"shop.core:Order.tags['k:v']\"]\nallowed-protocols = [\"shop.core.store:*\"]\nallowed-writers = [\"shop.core.store:reset{,.*}\", \"shop.core.store:Store.save\", \"shop.web{,.*}:*\"]\n\n[lint.inline-suppressions]\ndeny = [\"all\"]\n\n[[lint.inline-suppressions.allow]]\ntools = [\"all\"]\nscopes = [\"shop.web:*\"]\n\n[[lint.inline-suppressions.allow]]\ntools = [\"type-checkers\"]\nscopes = [\"shop.web:*\"]\n";
    let (code, _, stdout) = check_config(&p, config, "json");
    assert_eq!(code, 2, "{stdout}");
    let error: Value = serde_json::from_str(&stdout).unwrap();
    let entry = |key: &str, entry: &str, instead: &[&str], line: u64| {
        serde_json::json!({
            "key": key, "entry": entry, "instead": instead,
            "place": {"file": "heki.toml", "line": line},
        })
    };
    let scopes = "effect-boundaries.scopes";
    let writers = "write-owners.allowed-writers";
    let inline = "lint.inline-suppressions.allow.scopes";
    // The table of `shop:*` in `scopes` checks the class bodies, which the colon form left out.
    let mut module_star = entry(
        scopes,
        "shop:*",
        &["{ modules = [\"shop\"], exclude = [\"shop.<module>\"] }"],
        3,
    );
    module_star["differs"] = "also checks the class bodies, which the colon form left out: `{ modules = [\"shop\"], names = [\"C\"], exclude = [\"shop.C.?*\"] }` in the table's `exclude` leaves out the body of a class `C` and keeps its methods, and leaves out the code nested in the module body (a lambda it passes) with the body: add `shop.<module>.<locals>.*` when the module body has some, for an entry naming no code is an error under `unmatched-contract-entries = \"error\"`".into();
    let mut save = entry(
        writers,
        "shop.core.store:Store.save",
        &["shop.core.store.Store.save"],
        9,
    );
    save["differs"] = "also names the methods when `Store.save` is a class: `{ modules = [\"shop.core.store\"], names = [\"Store.save\"], exclude = [\"shop.core.store.Store.save.?*\"] }` keeps the class body only".into();
    assert_eq!(
        error["error"]["entries"],
        serde_json::json!([
            module_star,
            entry(scopes, "shop.*:<module>", &["shop.*.<module>"], 3),
            entry(
                "write-owners.targets",
                "shop.core:Order.tags['k:v']",
                &["shop.core.Order.tags['k:v']"],
                7,
            ),
            entry(
                "write-owners.allowed-protocols",
                "shop.core.store:*",
                &["{ modules = [\"shop.core.store\"] }"],
                8
            ),
            entry(
                writers,
                "shop.core.store:reset{,.*}",
                &["shop.core.store.reset.*"],
                9
            ),
            save,
            entry(writers, "shop.web{,.*}:*", &["shop.web.*"], 9),
            entry(inline, "shop.web:*", &["shop.web"], 16),
            entry(inline, "shop.web:*", &["shop.web"], 20),
        ])
    );
    assert_eq!(
        error["error"]["message"],
        "9 configuration entries are written in a form heki no longer reads"
    );
    let help = error["error"]["help"].as_array().unwrap();
    let rules: Vec<&str> = (help.iter())
        .map(|h| h.as_str().unwrap().split(" (").next().unwrap())
        .collect();
    assert_eq!(
        rules,
        [
            "`module:name` is written `module.name`",
            "`module:*` in a list of code is written `module`",
            "`module:*` in `scopes` and `allow-calls`, which left the module body out but not the code nested in it, is written `{ modules = [\"module\"], exclude = [\"module.<module>\"] }`, and `module.<module>.<locals>.*` too when the module body has code nested in it",
            "`module:*` in the other keys is written as what it named there: `module.?*`, the names `module` binds, or a table of its functions or classes",
            "`name{,.*}` is written `name.*`",
            "`--output-format json` lists every entry with how it is written now",
        ]
    );
}

/// `module:*` with a glob in its module part, in the scopes of an inline-suppression allow table
/// (a list of code that takes function tables), is written as a function table of the modules
/// the glob names, with nothing below them.
#[test]
fn a_glob_module_in_inline_scopes_is_written_as_a_table_of_its_modules() {
    let p = shop("pattern_meaning_inline_glob_module");
    let config = "[lint.inline-suppressions]\ndeny = [\"all\"]\n\n[[lint.inline-suppressions.allow]]\ntools = [\"all\"]\nscopes = [\"shop.co?:*\"]\n";
    let (code, _, stdout) = check_config(&p, config, "json");
    assert_eq!(code, 2, "{stdout}");
    let error: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(
        error["error"]["entries"],
        serde_json::json!([{
            "key": "lint.inline-suppressions.allow.scopes",
            "entry": "shop.co?:*",
            "instead": ["{ modules = [\"shop.co?\"] }"],
            "place": {"file": "heki.toml", "line": 6},
        }])
    );
}

#[test]
fn a_dotted_call_target_names_the_name_its_module_binds() {
    // Read as Python reads it, `shop.run` is the module `shop` (the longest prefix that is a
    // module), then its name `run`, an import of `shop.core.sub`: a call through it is the
    // target's, wherever the name comes from.
    let p = shop("pattern_meaning_module_member");
    p.write("shop/__init__.py", "from shop.core import sub as run\n")
        .write(
            "shop/web/views.py",
            "import shop\n\n\ndef view():\n    return shop.run()\n",
        );
    let config = "[lint]\nselect = [\"MUT204\"]\n\n[[call-owners]]\nname = \"runs\"\ntargets = [\"shop.run\"]\nallowed-callers = [\"shop.core\"]\n";
    let (code, reports) = run(&p, config);
    let lines: Vec<(&str, u64)> = reports.iter().map(|r| (r.1.as_str(), r.2)).collect();
    assert_eq!((code, lines), (1, vec![("shop/web/views.py", 5)]));
}

#[test]
fn a_dotted_target_names_a_global_of_the_longest_module_prefix() {
    // `shop.core.C` is the global `C` of the module `shop.core`, not an attribute `C` of a
    // class `core` of `shop`.
    let p = shop("pattern_meaning_namespace_target");
    p.write(
        "shop/web/views.py",
        "import shop.core\n\n\ndef view():\n    shop.core.C = 2\n",
    );
    let config = "[lint]\nselect = [\"MUT201\"]\n\n[[write-owners]]\nname = \"c\"\ntargets = [\"shop.core.C\"]\nallowed-writers = [\"shop.core\"]\n";
    let (code, reports) = run(&p, config);
    let lines: Vec<(&str, u64)> = reports.iter().map(|r| (r.1.as_str(), r.2)).collect();
    assert_eq!((code, lines), (1, vec![("shop/web/views.py", 5)]));
}

#[test]
fn a_name_read_two_ways_is_a_configuration_error() {
    // `shop` binds `core` itself, and `shop.core` is a module: `shop.core` reads both ways.
    let p = shop("pattern_meaning_ambiguous");
    p.write("shop/__init__.py", "core = None\n");
    let (code, stderr, _) = check_config(&p, &boundary("\"shop.core\""), "full");
    assert_eq!(code, 2, "{stderr}");
    assert_eq!(
        stderr,
        "\
error: heki.toml:6:11: effect-boundaries.scopes entry `shop.core` names both the module `shop.core` and the name `core` the package `shop` binds
  |
6 | scopes = [\"shop.core\"]
  |           ^
  = help: read one way, `shop.core` goes through the module `shop.core`
  = help: read the other way, it goes through the object `shop` binds `core` to
  = help: name the definition by the module that defines it, or rename the module or the name
  = docs: https://heki.koxudaxi.dev/configuration/#effect-boundaries
"
    );
    let both = format!(
        "{}\n[[effect-boundaries]]\nscopes = [\"shop.core\"]\nforbid = [\"blocking\"]\n",
        boundary("{ modules = [\"shop.core\"] }")
    );
    let (code, stderr, _) = check_config(&p, &both, "concise");
    assert_eq!(code, 2, "{stderr}");
    assert!(stderr.starts_with("error: heki.toml:10:11: "), "{stderr}");
}

#[test]
fn an_exclude_entry_read_two_ways_is_a_configuration_error() {
    // The names inside a table are read as entries are: `shop.core` in `exclude` reads both
    // ways as it does in the list.
    let p = shop("pattern_meaning_ambiguous_exclude");
    p.write("shop/__init__.py", "core = None\n");
    let scopes = "{ modules = [\"shop.*\"], exclude = [\"shop.core\"] }";
    let (code, stderr, _) = check_config(&p, &boundary(scopes), "concise");
    assert_eq!(code, 2, "{stderr}");
    assert!(
        stderr.starts_with("error: heki.toml:6:46: ")
            && stderr.contains("effect-boundaries.scopes entry `shop.core` names both the module `shop.core` and the name `core` the package `shop` binds"),
        "{stderr}"
    );
    let sibling = "{ modules = [\"shop.core\"], exclude = [\"shop.core\"] }";
    let (code, stderr, _) = check_config(&p, &boundary(sibling), "concise");
    assert_eq!(code, 2, "{stderr}");
    assert!(stderr.starts_with("error: heki.toml:6:49: "), "{stderr}");
    p.write(
        "heki.toml",
        "include = [\"contracts.toml\"]\n[lint]\nselect = [\"EFF201\"]\n[effect-boundaries-defaults]\nscopes = [{ modules = [\"shop.*\"], exclude = [\"shop.core\"] }]\n",
    )
    .write(
        "contracts.toml",
        "[groups]\nskip = [\"shop.core\"]\n[[effect-boundaries]]\nname = \"no-env\"\nforbid = [\"reads-environment\"]\nscopes = [{ modules = [\"shop.*\"], exclude = [\"@skip\"] }, \"shop.core\"]\n",
    );
    let (code, _, stderr) = p.check(&[]);
    assert_eq!(code, 2, "{stderr}");
    assert!(
        stderr.starts_with("error: contracts.toml:2:9: "),
        "{stderr}"
    );
    // First boundary inheriting default `exclude` must point at the default, not a later `@skip`.
    p.write(
        "heki.toml",
        "include = [\"contracts.toml\"]\n[lint]\nselect = [\"EFF201\"]\n[effect-boundaries-defaults]\nscopes = [{ modules = [\"shop.*\"], exclude = [\"shop.core\"] }]\n",
    )
    .write(
        "contracts.toml",
        "[groups]\nskip = [\"shop.core\"]\n[[effect-boundaries]]\nname = \"first\"\nforbid = [\"reads-environment\"]\n[[effect-boundaries]]\nname = \"second\"\nforbid = [\"reads-environment\"]\nscopes = [{ modules = [\"shop.*\"], exclude = [\"@skip\"] }]\n",
    );
    let (code, _, stderr) = p.check(&[]);
    assert_eq!(code, 2, "{stderr}");
    assert!(stderr.starts_with("error: heki.toml:5:46: "), "{stderr}");
    // Selectors supplied entirely by a group resolve to that group's defining entry.
    p.write(
        "heki.toml",
        "[lint]\nselect = [\"EFF201\"]\n[groups]\nselectors = [{ modules = [\"shop.*\"], exclude = [\"shop.core\"] }]\n[[effect-boundaries]]\nname = \"grouped\"\nforbid = [\"reads-environment\"]\nscopes = [\"@selectors\"]\n",
    );
    let (code, _, stderr) = p.check(&[]);
    assert_eq!(code, 2, "{stderr}");
    assert!(stderr.starts_with("error: heki.toml:4:49: "), "{stderr}");
    // Duplicate values inside nested groups report in expansion order (`leaf` before `skip`).
    p.write(
        "heki.toml",
        "[lint]\nselect = [\"EFF201\"]\n[groups]\nleaf = [\"shop.core\"]\nskip = [\"@leaf\", \"shop.core\"]\n[[effect-boundaries]]\nname = \"dup\"\nforbid = [\"reads-environment\"]\nscopes = [{ modules = [\"shop.*\"], exclude = [\"@skip\"] }]\n",
    );
    let (code, _, stderr) = p.check(&[]);
    assert_eq!(code, 2, "{stderr}");
    assert!(stderr.starts_with("error: heki.toml:4:9: "), "{stderr}");
}

#[test]
fn a_dotted_name_is_anchored_at_its_top_level_module() {
    // `pkg.run` names the function of the top-level package `pkg`, never that of
    // `vendor.pkg`, whose dotted name ends the same way.
    let p = Project::new("pattern_meaning_anchored");
    p.write("pkg/__init__.py", "def run():\n    return 1\n")
        .write("vendor/__init__.py", "")
        .write("vendor/pkg/__init__.py", "def run():\n    return 2\n")
        .write(
            "app.py",
            "import pkg\nimport vendor.pkg\n\n\ndef main():\n    pkg.run()\n    vendor.pkg.run()\n",
        );
    let config = "[lint]\nselect = [\"MUT204\"]\n\n[[call-owners]]\nname = \"runs\"\ntargets = [\"pkg.run\"]\nallowed-callers = [\"pkg\"]\n";
    let (code, reports) = run(&p, config);
    let lines: Vec<(&str, u64)> = reports.iter().map(|r| (r.1.as_str(), r.2)).collect();
    assert_eq!((code, lines), (1, vec![("app.py", 6)]));
}

/// A namespace target, a lock, a call target with a module part, a module's names in a read
/// list, and a name of an import entry are removed forms, each listed with its dotted spelling;
/// an import pair is spelled side by side, as a table.
#[test]
fn the_forms_dotted_resolution_makes_writable_are_removed() {
    let p = shop("pattern_meaning_removed_q1");
    let config = "[[write-owners]]\nname = \"c\"\ntargets = [\"shop.core:C\"]\nallowed-writers = [\"shop.core\"]\nguarded-by = \"shop.core:LOCK\"\n\n[[call-owners]]\nname = \"runs\"\ntargets = [\"shop:top\"]\n\n[[effect-boundaries]]\nname = \"tables\"\nscopes = [\"shop.web\"]\nforbid-reads = [\"shop.core:*\"]\n\n[[import-boundaries]]\nname = \"web\"\nimporters = [\"shop.web\"]\nallow-imports = [\"shop.core.store:Order\"]\nexclude = [{ importer = \"shop.web\", imported = \"shop.core:top\" }]\n";
    let (code, _, stdout) = check_config(&p, config, "json");
    assert_eq!(code, 2, "{stdout}");
    let error: Value = serde_json::from_str(&stdout).unwrap();
    let entries: Vec<(&str, &str, &str, u64)> = (error["error"]["entries"].as_array().unwrap())
        .iter()
        .map(|e| {
            let instead = e["instead"].as_array().unwrap();
            assert_eq!(instead.len(), 1, "{e}");
            (
                e["key"].as_str().unwrap(),
                e["entry"].as_str().unwrap(),
                instead[0].as_str().unwrap(),
                e["place"]["line"].as_u64().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        entries,
        [
            ("write-owners.targets", "shop.core:C", "shop.core.C", 3),
            (
                "write-owners.guarded-by",
                "shop.core:LOCK",
                "shop.core.LOCK",
                5
            ),
            ("call-owners.targets", "shop:top", "shop.top", 9),
            (
                "effect-boundaries.forbid-reads",
                "shop.core:*",
                "shop.core.?*",
                14
            ),
            (
                "import-boundaries.allow-imports",
                "shop.core.store:Order",
                "shop.core.store.Order",
                19
            ),
            (
                "import-boundaries.exclude",
                "{ importer = \"shop.web\", imported = \"shop.core:top\" }",
                "{ importer = \"shop.web\", imported = \"shop.core.top\" }",
                20
            ),
        ]
    );
}

#[test]
fn every_function_but_the_module_body_is_a_scope_table() {
    let p = shop("pattern_meaning_all_but_body");
    // A glob module part names several modules: `<module>` leaves out the body of each. The
    // module part `shop.*` named the modules below `shop`, without it, as `shop.?*` does. In
    // `scopes` the table checks the class bodies, which no colon form did, and the help says so
    // with the table that leaves one out again.
    let class_body = |module: &str, of: &str| {
        format!(
            " (not the same: also checks the class bodies, which the colon form left out: `{{ modules = [\"{module}\"], names = [\"C\"], exclude = [\"{module}.C.?*\"] }}` in the table's `exclude` leaves out the body of a class `C` and keeps its methods{of})"
        )
    };
    for (old, table, differs, expected) in [
        (
            "shop.core:[!<]*",
            "{ modules = [\"shop.core\"], exclude = [\"shop.core.<module>\"] }",
            class_body("shop.core", ""),
            vec![env("shop/core/__init__.py", 7, "sub.<locals>.inner")],
        ),
        (
            "shop.*:[!<]*",
            "{ modules = [\"shop.?*\"], exclude = [\"<module>\"] }",
            class_body("M", ", where `M` is the module of `C`"),
            vec![env("shop/core/__init__.py", 7, "sub.<locals>.inner")],
        ),
    ] {
        let (code, stderr, _) = check_config(&p, &boundary(&format!("\"{old}\"")), "concise");
        assert_eq!(code, 2, "{stderr}");
        let lines: Vec<&str> = stderr.lines().collect();
        assert_eq!(
            lines[0],
            "error: heki.toml:6:1: 1 configuration entry is written in a form heki no longer reads"
        );
        assert!(
            lines.contains(&format!(
                "  = help: `module:[!<]*` is written `{{ modules = [\"module\"], exclude = [\"module.<module>\"] }}` (1): heki.toml:6 `{old}` -> `{table}`{differs}"
            ).as_str()),
            "{stderr}"
        );
        // The table selects the functions of the modules, not their bodies.
        assert_eq!(run(&p, &boundary(table)).1, expected, "{table}");
    }
    // `allow-calls` takes function tables too, so the form is written as one there. A class body
    // the table allows was in no scope, so it is the same there.
    let callees = format!(
        "{}allow-calls = [\"shop.core:[!<]*\"]\n",
        boundary("\"shop.*\"")
    );
    let (code, stderr, _) = check_config(&p, &callees, "concise");
    assert_eq!(code, 2, "{stderr}");
    assert!(
        stderr.lines().any(|l| l.ends_with(
            "heki.toml:8 `shop.core:[!<]*` -> `{ modules = [\"shop.core\"], exclude = [\"shop.core.<module>\"] }`"
        )),
        "{stderr}"
    );
    // The scopes of an inline-suppression allow table take function tables too.
    let inline = format!(
        "{}\n[[lint.inline-suppressions.allow]]\nscopes = [\"shop.core:[!<]*\"]\ntools = [\"ruff\"]\n",
        boundary("\"shop.*\"")
    );
    let (code, stderr, _) = check_config(&p, &inline, "concise");
    assert_eq!(code, 2, "{stderr}");
    assert!(
        stderr.lines().any(|l| l.ends_with(
            "heki.toml:10 `shop.core:[!<]*` -> `{ modules = [\"shop.core\"], exclude = [\"shop.core.<module>\"] }`"
        )),
        "{stderr}"
    );
}

/// Where no function table is taken, the forms with a module part heki keeps for now stay as
/// written: in an effect boundary's `forbid-calls`, every function but the module body of a
/// module (`shop.core:[!<]*`) or of the modules a glob names (`shop.*:[!<]*`) is forbidden,
/// called by an imported name, through the module object, or through a name another module
/// binds to it, and a nested function a module does not define (`shop.core:sub.<locals>.gone`)
/// is an entry that names nothing.
#[test]
fn a_forbidden_call_with_a_module_part_names_the_functions_of_its_modules() {
    let p = shop("pattern_meaning_forbidden_calls");
    p.write("shop/core/api.py", "from shop.core import sub as run\n")
        .write(
            "shop/web/views.py",
            "import shop.core\nfrom shop import top\nfrom shop.core import api, sub\n\n\n\
             def direct():\n    return sub()\n\n\n\
             def through_the_module():\n    return shop.core.sub()\n\n\n\
             def of_the_package():\n    return top()\n\n\n\
             def through_a_binding():\n    return api.run()\n",
        );
    let forbid = |targets: &str| {
        format!(
            "[lint]\nselect = [\"EFF201\"]\n\n[[effect-boundaries]]\nname = \"no-core\"\nscopes = [\"shop.web.views\"]\nforbid-calls = [\"{targets}\"]\n"
        )
    };
    let lines = |targets: &str| -> Vec<u64> {
        let (code, reports) = run(&p, &forbid(targets));
        assert_eq!(code, 1, "{targets}");
        reports.into_iter().map(|r| r.2).collect()
    };
    assert_eq!(lines("shop.core:[!<]*"), [7, 11, 19]);
    assert_eq!(lines("shop.*:[!<]*"), [7, 11, 15, 19]);
    let gone = "shop.core:sub.<locals>.gone";
    let (code, stderr, _) = check_config(&p, &forbid(gone), "concise");
    assert_eq!(code, 0, "{stderr}");
    assert!(
        stderr.contains(&format!(
            "warning: `forbid-calls` entry `{gone}` of effect-boundaries `no-core` (from heki.toml:7; contract at heki.toml:4) names no function, method, or class in the analyzed files"
        )),
        "{stderr}"
    );
}

/// The `exclude` entries of a table are entries of its list: a removed form there, in a table
/// nested in `exclude` too, and in a class table, joins the same error, at the table's line.
#[test]
fn a_removed_form_inside_a_table_fails_the_run_like_one_of_the_list() {
    // In `exclude`, in the `classes` of an attribute table (a class pattern or a class table),
    // and in the `exclude` of that class table.
    let p = shop("pattern_meaning_removed_in_exclude");
    let config = format!(
        "{}\n[[write-owners]]\nname = \"w\"\ntargets = [\"shop.core.store.Order.status\", {{ classes = \"shop.core.store:Store\", attributes = \"saved\" }}, {{ classes = {{ modules = [\"shop.*\"], exclude = [\"shop.core.store:Order\"] }}, attributes = \"*\" }}]\nallowed-protocols = [{{ modules = [\"shop.*\"], exclude = [\"shop.core.store:Store\"] }}]\n",
        boundary(
            "{ modules = [\"shop.*\"], exclude = [\"shop.core:[!<]*\", { modules = [\"shop\"], exclude = [\"shop:top\"] }] }"
        )
    );
    let (code, stderr, _) = check_config(&p, &config, "concise");
    assert_eq!(code, 2, "{stderr}");
    let lines: Vec<&str> = stderr.lines().collect();
    for expected in [
        "error: heki.toml:6:1: 5 configuration entries are written in a form heki no longer reads",
        "  = help: `module:name` is written `module.name` (4): heki.toml:6 `shop:top` -> `shop.top`, heki.toml:11 `shop.core.store:Store` -> `shop.core.store.Store`, heki.toml:11 `shop.core.store:Order` -> `shop.core.store.Order`, and 1 more",
        "  = help: `module:[!<]*` is written `{ modules = [\"module\"], exclude = [\"module.<module>\"] }` (1): heki.toml:6 `shop.core:[!<]*` -> `{ modules = [\"shop.core\"], exclude = [\"shop.core.<module>\"] }`",
    ] {
        assert!(lines.contains(&expected), "{expected}\n{stderr}");
    }
}

/// The project the removed forms are rewritten on: `app` reads the working directory through
/// `act` (functions, a class body, a method, a nested function, a private one), `pkg` sleeps
/// in functions, methods, and module bodies at every depth, registers callbacks in two modules,
/// and is imported by name and as modules. `app.consumer` changes the dict `app.settings` shares.
fn migration_project(name: &str) -> Project {
    let p = Project::new(name);
    p.write(
        "app/__init__.py",
        "import os\n\nfrom app.model.impl import act as reexported\n\n\ndef top():\n    return os.getcwd()\n\n\nclass Root:\n    def meth(self):\n        return os.getcwd()\n\n\nLIMIT = 3\n",
    )
    .write("app/model/__init__.py", "")
    .write(
        "app/model/impl.py",
        "import os\n\n\ndef act():\n    return os.getcwd()\n\n\nclass Thing:\n    size = 0\n",
    )
    .write("app/sub/__init__.py", "")
    .write(
        "app/sub/mod.py",
        "from app.model.impl import Thing, act\n\nLOAD = act()\n\n\nclass Cfg:\n    kind = act()\n\n    def method(self):\n        return act()\n\n\ndef below():\n    def nested():\n        return act()\n\n    return nested()\n\n\ndef _private():\n    return act()\n\n\ndef grow(t: Thing):\n    t.size = 1\n",
    )
    .write(
        "app/user.py",
        "import app\nfrom app import Root, top\nfrom app.model import impl\nfrom app.sub import mod\n\n\ndef calls_top():\n    return top()\n\n\ndef constructs_root():\n    return Root()\n\n\ndef calls_meth(r: Root):\n    return r.meth()\n\n\ndef calls_reexport_root():\n    return app.reexported()\n\n\ndef calls_below():\n    return mod.below()\n\n\ndef calls_private():\n    return mod._private()\n\n\ndef calls_definition():\n    return impl.act()\n",
    )
    .write(
        "app/reader.py",
        "import app\nfrom app.model import impl\nfrom app.sub import mod\n\n\ndef reads_limit():\n    return app.LIMIT\n\n\ndef reads_load():\n    return mod.LOAD\n\n\ndef reads_size(t: impl.Thing):\n    return t.size\n",
    )
    .write(
        "pkg/__init__.py",
        "import time\n\n\ndef run():\n    time.sleep(1)\n\n\nclass Box:\n    def run(self):\n        time.sleep(1)\n",
    )
    .write(
        "pkg/jobs.py",
        "import time\n\n\ndef run():\n    time.sleep(1)\n\n\nclass Job:\n    def run(self):\n        time.sleep(1)\n\n\ndef _helper():\n    time.sleep(1)\n\n\nclass _Priv:\n    def go(self):\n        time.sleep(1)\n\n\nPAUSE = time.sleep(1)\n\n\nclass Paced:\n    time.sleep(1)\n\n    def wait(self):\n        time.sleep(1)\n",
    )
    .write("pkg/deep/__init__.py", "")
    .write("pkg/deep/more.py", "import time\n\n\ndef run():\n    time.sleep(1)\n")
    .write("pkg/api/__init__.py", "from pkg.api.impl import thing\n\nVALUE = 1\n")
    .write("pkg/api/impl.py", "def thing():\n    return 1\n")
    .write(
        "pkg/hooks.py",
        "import time\n\n\ndef register(cb, name):\n    return cb\n\n\ndef strict_cb():\n    time.sleep(1)\n\n\nregister(strict_cb, \"strict\")\nregister(lambda: time.sleep(1), \"loose\")\n",
    )
    .write(
        "pkg/other.py",
        "import time\n\nfrom pkg.hooks import register\n\n\ndef other_cb():\n    time.sleep(1)\n\n\nregister(other_cb, \"other\")\n",
    )
    .write("client_mod.py", "import pkg.api\n")
    .write("client_name.py", "from pkg.api import VALUE\n")
    .write("client_sub.py", "from pkg.api.impl import thing\n")
    .write(
        "app/settings.py",
        "_SETTINGS = {\"debug\": False}\n\n\ndef load_settings():\n    return _SETTINGS\n",
    )
    .write(
        "app/consumer.py",
        "from app import settings\n\n\ndef mutates_settings():\n    s = settings.load_settings()\n    s[\"debug\"] = True\n",
    );
    p
}

/// Each report of `heki check` under `config` as `path:line qualname`, sorted.
fn rows_of(p: &Project, config: &str) -> Vec<String> {
    p.write("heki.toml", config);
    let (code, stdout, stderr) = p.heki(&["check", "--no-cache", "--output-format", "json"]);
    assert!(code == 0 || code == 1, "{config}\n{stdout}{stderr}");
    let diags = common::of_rules(serde_json::from_str(&stdout).unwrap());
    let mut rows: Vec<(&str, u64, &str)> = (diags.iter())
        .map(|d| {
            let text = |key: &str| d[key].as_str().unwrap();
            (text("path"), d["line"].as_u64().unwrap(), text("qualname"))
        })
        .collect();
    rows.sort();
    (rows.iter())
        .map(|(path, line, qualname)| format!("{path}:{line} {qualname}"))
        .collect()
}

/// A removed entry written as the error's `instead` says selects the code v0.28.0 selected with
/// it. `old` is what v0.28.0 reported for the entry on [`migration_project`] (under the keys of
/// its day: `call-targets` with `forbid = ["calls"]`, `read-targets` with
/// `forbid = ["reads-targets"]`). Where nothing the key takes selects the same, the error says
/// how the new form differs (`differs`), and `new` is what it reports.
#[test]
fn a_removed_form_is_written_as_what_selects_the_same_code() {
    let p = migration_project("pattern_meaning_migration");
    let sleeps = |scopes: &str| {
        format!(
            "[lint]\nselect = [\"EFF201\"]\n\n[[effect-boundaries]]\nname = \"b\"\nscopes = [{scopes}]\nforbid = [\"sleep\"]\n"
        )
    };
    let owners = |targets: &str, callers: &str| {
        format!(
            "[lint]\nselect = [\"MUT204\"]\n\n[[call-owners]]\nname = \"c\"\ntargets = [{targets}]\nforbidden-callers = [{callers}]\n"
        )
    };
    let reads = |forbidden: &str| {
        format!(
            "[lint]\nselect = [\"EFF201\"]\n\n[[effect-boundaries]]\nname = \"b\"\nscopes = [\"app.reader.reads_load\", \"app.reader.reads_limit\"]\nforbid-reads = [{forbidden}]\n"
        )
    };
    let calls = |forbidden: &str| {
        format!(
            "[lint]\nselect = [\"EFF201\"]\n\n[[effect-boundaries]]\nname = \"b\"\nscopes = [\"app.user\"]\nforbid-calls = [{forbidden}]\n"
        )
    };
    let imports = |forbidden: &str| {
        format!(
            "[lint]\nselect = [\"IMP201\"]\n\n[[import-boundaries]]\nname = \"i\"\nimporters = [\"client_*\"]\nforbid-imports = [{forbidden}]\n"
        )
    };
    let callees = |allowed: &str| {
        format!(
            "[lint]\nselect = [\"EFF201\"]\n\n[[effect-boundaries]]\nname = \"b\"\nscopes = [\"app.user\"]\nforbid-calls = [\"app.model.impl.act\"]\nallow-calls = [{allowed}]\n"
        )
    };
    let producers = |producers: &str| {
        format!(
            "[lint]\nselect = [\"MUT202\"]\n\n[[readonly-returns]]\nname = \"r\"\nproducers = [{producers}]\n"
        )
    };
    // (configuration, the removed entry, its `instead`, v0.28.0's reports, the reports of
    // `instead` where they are not v0.28.0's, whether the error says it differs)
    type Arm = (
        String,
        &'static str,
        &'static [&'static str],
        &'static [&'static str],
        Option<&'static [&'static str]>,
        bool,
    );
    let arms: Vec<Arm> = vec![
        // scopes module:name
        (
            sleeps("\"pkg.jobs:run\""),
            "pkg.jobs:run",
            &["pkg.jobs.run"],
            &["pkg/jobs.py:5 run"],
            None,
            false,
        ),
        // scopes module:glob
        (
            sleeps("\"pkg.jobs:_*\""),
            "pkg.jobs:_*",
            &["{ modules = [\"pkg.jobs\"], names = [\"_*\"] }"],
            &["pkg/jobs.py:14 _helper", "pkg/jobs.py:19 _Priv.go"],
            None,
            false,
        ),
        // scopes module:*
        (
            sleeps("\"pkg.jobs:*\""),
            "pkg.jobs:*",
            &["{ modules = [\"pkg.jobs\"], exclude = [\"pkg.jobs.<module>\"] }"],
            &[
                "pkg/jobs.py:5 run",
                "pkg/jobs.py:10 Job.run",
                "pkg/jobs.py:14 _helper",
                "pkg/jobs.py:19 _Priv.go",
                "pkg/jobs.py:29 Paced.wait",
            ],
            Some(&[
                "pkg/jobs.py:5 run",
                "pkg/jobs.py:10 Job.run",
                "pkg/jobs.py:14 _helper",
                "pkg/jobs.py:19 _Priv.go",
                "pkg/jobs.py:26 Paced",
                "pkg/jobs.py:29 Paced.wait",
            ]),
            true,
        ),
        // scopes pkg.*:name
        (
            sleeps("\"pkg.*:run\""),
            "pkg.*:run",
            &["{ modules = [\"pkg.?*\"], names = [\"run\"] }"],
            &["pkg/deep/more.py:5 run", "pkg/jobs.py:5 run"],
            None,
            true,
        ),
        // scopes pkg.*:*
        (
            sleeps("\"pkg.*:*\""),
            "pkg.*:*",
            &["{ modules = [\"pkg.?*\"], exclude = [\"<module>\"] }"],
            &[
                "pkg/deep/more.py:5 run",
                "pkg/hooks.py:9 strict_cb",
                "pkg/hooks.py:13 <module>.<locals>.<lambda>",
                "pkg/jobs.py:5 run",
                "pkg/jobs.py:10 Job.run",
                "pkg/jobs.py:14 _helper",
                "pkg/jobs.py:19 _Priv.go",
                "pkg/jobs.py:29 Paced.wait",
                "pkg/other.py:7 other_cb",
            ],
            Some(&[
                "pkg/deep/more.py:5 run",
                "pkg/hooks.py:9 strict_cb",
                "pkg/hooks.py:13 <module>.<locals>.<lambda>",
                "pkg/jobs.py:5 run",
                "pkg/jobs.py:10 Job.run",
                "pkg/jobs.py:14 _helper",
                "pkg/jobs.py:19 _Priv.go",
                "pkg/jobs.py:26 Paced",
                "pkg/jobs.py:29 Paced.wait",
                "pkg/other.py:7 other_cb",
            ]),
            true,
        ),
        // scopes pkg.*:[!<]*
        (
            sleeps("\"pkg.*:[!<]*\""),
            "pkg.*:[!<]*",
            &["{ modules = [\"pkg.?*\"], exclude = [\"<module>\"] }"],
            &[
                "pkg/deep/more.py:5 run",
                "pkg/hooks.py:9 strict_cb",
                "pkg/jobs.py:5 run",
                "pkg/jobs.py:10 Job.run",
                "pkg/jobs.py:14 _helper",
                "pkg/jobs.py:19 _Priv.go",
                "pkg/jobs.py:29 Paced.wait",
                "pkg/other.py:7 other_cb",
            ],
            Some(&[
                "pkg/deep/more.py:5 run",
                "pkg/hooks.py:9 strict_cb",
                "pkg/jobs.py:5 run",
                "pkg/jobs.py:10 Job.run",
                "pkg/jobs.py:14 _helper",
                "pkg/jobs.py:19 _Priv.go",
                "pkg/jobs.py:26 Paced",
                "pkg/jobs.py:29 Paced.wait",
                "pkg/other.py:7 other_cb",
            ]),
            true,
        ),
        // scopes passed-to
        (
            sleeps("\"pkg.hooks:register(cb)\""),
            "pkg.hooks:register(cb)",
            &["{ passed-to = \"pkg.hooks.register\", parameter = \"cb\" }"],
            &[
                "pkg/hooks.py:9 strict_cb",
                "pkg/hooks.py:13 <module>.<locals>.<lambda>",
            ],
            Some(&[
                "pkg/hooks.py:9 strict_cb",
                "pkg/hooks.py:13 <module>.<locals>.<lambda>",
                "pkg/other.py:7 other_cb",
            ]),
            true,
        ),
        // scopes module:* with a lambda in its body. The module has no class, and the error says
        // what the table does with class bodies all the same: the configuration is read before
        // the code.
        (
            sleeps("\"pkg.hooks:*\""),
            "pkg.hooks:*",
            &["{ modules = [\"pkg.hooks\"], exclude = [\"pkg.hooks.<module>\"] }"],
            &[
                "pkg/hooks.py:9 strict_cb",
                "pkg/hooks.py:13 <module>.<locals>.<lambda>",
            ],
            None,
            true,
        ),
        // forbid-calls module:*
        (
            calls("\"app:*\""),
            "app:*",
            &["app.?*"],
            &[
                "app/user.py:8 calls_top",
                "app/user.py:12 constructs_root",
                "app/user.py:16 calls_meth",
                "app/user.py:20 calls_reexport_root",
            ],
            Some(&[
                "app/user.py:8 calls_top",
                "app/user.py:12 constructs_root",
                "app/user.py:20 calls_reexport_root",
            ]),
            true,
        ),
        // callers module:*
        (
            owners("\"app.model.impl.act\"", "\"app.sub.mod:*\""),
            "app.sub.mod:*",
            &["app.sub.mod"],
            &[
                "app/sub/mod.py:3 <module>",
                "app/sub/mod.py:7 Cfg",
                "app/sub/mod.py:10 Cfg.method",
                "app/sub/mod.py:15 below.<locals>.nested",
                "app/user.py:28 calls_private",
            ],
            None,
            false,
        ),
        // callers module:name: the nested function is new, by design (a function in a list of
        // code names the scopes nested in it), not a difference of the spelling
        (
            owners("\"app.model.impl.act\"", "\"app.sub.mod:below\""),
            "app.sub.mod:below",
            &["app.sub.mod.below"],
            &[],
            Some(&["app/sub/mod.py:15 below.<locals>.nested"]),
            // The note about a class: the error cannot tell a class from a function.
            true,
        ),
        // callers module:name{,.*}
        (
            owners("\"app.model.impl.act\"", "\"app.sub.mod:below{,.*}\""),
            "app.sub.mod:below{,.*}",
            &["app.sub.mod.below.*"],
            &["app/sub/mod.py:15 below.<locals>.nested"],
            None,
            false,
        ),
        // callers module:Class.*
        (
            owners("\"app.model.impl.act\"", "\"app.sub.mod:Cfg.*\""),
            "app.sub.mod:Cfg.*",
            &["{ modules = [\"app.sub.mod\"], names = [\"Cfg.?*\"] }"],
            &["app/sub/mod.py:10 Cfg.method"],
            None,
            false,
        ),
        // callers module:[!<]*
        (
            owners("\"app.model.impl.act\"", "\"app.sub.mod:[!<]*\""),
            "app.sub.mod:[!<]*",
            &["{ modules = [\"app.sub.mod\"], exclude = [\"app.sub.mod.<module>\"] }"],
            &[
                "app/sub/mod.py:7 Cfg",
                "app/sub/mod.py:10 Cfg.method",
                "app/sub/mod.py:15 below.<locals>.nested",
                "app/user.py:28 calls_private",
            ],
            None,
            false,
        ),
        // targets module:*
        (
            owners("\"app:*\"", "\"app.user\""),
            "app:*",
            &["app.?*", "{ modules = [\"app\"] }"],
            &[
                "app/user.py:8 calls_top",
                "app/user.py:12 constructs_root",
                "app/user.py:16 calls_meth",
                "app/user.py:20 calls_reexport_root",
            ],
            None,
            false,
        ),
        // targets pkg.*:glob
        (
            owners("\"app.*:_*\"", "\"app.user\""),
            "app.*:_*",
            &["{ modules = [\"app.?*\"], names = [\"_*\"] }"],
            &["app/user.py:28 calls_private"],
            None,
            true,
        ),
        // callers glob module:*
        (
            owners("\"app.model.impl.act\"", "\"app.sub.m*:*\""),
            "app.sub.m*:*",
            &["{ modules = [\"app.sub.m*\"] }"],
            &[
                "app/sub/mod.py:3 <module>",
                "app/sub/mod.py:7 Cfg",
                "app/sub/mod.py:10 Cfg.method",
                "app/sub/mod.py:15 below.<locals>.nested",
                "app/user.py:28 calls_private",
            ],
            None,
            false,
        ),
        // callers module:glob{,.*}
        (
            owners("\"app.model.impl.act\"", "\"app.sub.mod:_*{,.*}\""),
            "app.sub.mod:_*{,.*}",
            &["{ modules = [\"app.sub.mod\"], names = [\"_*\", \"_*.*\"] }"],
            &["app/user.py:28 calls_private"],
            None,
            false,
        ),
        // callees pkg.*:*
        (
            callees("\"app.sub.*:*\""),
            "app.sub.*:*",
            &["{ modules = [\"app.sub.?*\"], exclude = [\"<module>\"] }"],
            &[
                "app/user.py:20 calls_reexport_root",
                "app/user.py:32 calls_definition",
            ],
            None,
            true,
        ),
        // callees glob module:*
        (
            callees("\"app.su?:*\""),
            "app.su?:*",
            &["{ modules = [\"app.su?\"], exclude = [\"<module>\"] }"],
            &[
                "app/user.py:20 calls_reexport_root",
                "app/user.py:24 calls_below",
                "app/user.py:28 calls_private",
                "app/user.py:32 calls_definition",
            ],
            None,
            true,
        ),
        // forbid-calls module:glob
        (
            calls("\"app.sub.mod:_*\""),
            "app.sub.mod:_*",
            &["app.sub.mod._*"],
            &["app/user.py:28 calls_private"],
            None,
            true,
        ),
        // forbid-calls pkg.*:*
        (
            calls("\"app.sub.*:*\""),
            "app.sub.*:*",
            &["app.sub.*"],
            &["app/user.py:24 calls_below", "app/user.py:28 calls_private"],
            None,
            true,
        ),
        // targets module:glob
        (
            owners("\"app.sub.mod:_*\"", "\"app.user\""),
            "app.sub.mod:_*",
            &[
                "app.sub.mod._*",
                "{ modules = [\"app.sub.mod\"], names = [\"_*\"] }",
            ],
            &["app/user.py:28 calls_private"],
            None,
            false,
        ),
        // targets pkg{,.*}:*
        (
            owners("\"app{,.*}:*\"", "\"app.user\""),
            "app{,.*}:*",
            &["app.*"],
            &[],
            None,
            false,
        ),
        // targets pkg.*:*
        (
            owners("\"app.sub.*:*\"", "\"app.user\""),
            "app.sub.*:*",
            &["{ modules = [\"app.sub.?*\"] }"],
            &["app/user.py:24 calls_below", "app/user.py:28 calls_private"],
            None,
            true,
        ),
        // imports pkg{,.*}:name
        (
            imports("\"pkg{,.*}:thing\""),
            "pkg{,.*}:thing",
            &["pkg.thing", "pkg.*.thing"],
            &["client_sub.py:1 <module>"],
            None,
            true,
        ),
        // producers module:*
        (
            producers("\"app.settings:*\""),
            "app.settings:*",
            &["app.settings.?*"],
            &["app/consumer.py:6 mutates_settings"],
            None,
            true,
        ),
        // producers pkg.*:*
        (
            producers("\"app.*:*\""),
            "app.*:*",
            &["app.?*.?*"],
            &["app/consumer.py:6 mutates_settings"],
            None,
            false,
        ),
        // imports pkg.*:*
        (
            imports("\"pkg.*:*\""),
            "pkg.*:*",
            &["pkg.?*.?*"],
            &["client_name.py:1 <module>", "client_sub.py:1 <module>"],
            None,
            true,
        ),
        // imports pkg{,.*}:*
        (
            imports("\"pkg{,.*}:*\""),
            "pkg{,.*}:*",
            &["pkg.?*"],
            &["client_name.py:1 <module>", "client_sub.py:1 <module>"],
            Some(&[
                "client_mod.py:1 <module>",
                "client_name.py:1 <module>",
                "client_sub.py:1 <module>",
            ]),
            true,
        ),
        // forbid-reads module:*
        (
            reads("\"app.sub.mod:*\""),
            "app.sub.mod:*",
            &["app.sub.mod.?*"],
            &["app/reader.py:11 reads_load"],
            None,
            false,
        ),
        // forbid-reads pkg.*:*, every name of the modules below `app`. One report per name now:
        // `reads_load` reads the module object `mod` its import binds and `LOAD` in it.
        (
            reads("\"app.*:*\""),
            "app.*:*",
            &["app.*"],
            &["app/reader.py:11 reads_load"],
            Some(&[
                "app/reader.py:7 reads_limit",
                "app/reader.py:11 reads_load",
                "app/reader.py:11 reads_load",
            ]),
            true,
        ),
        // forbid-reads pkg{,.*}:*, with `app` itself
        (
            reads("\"app{,.*}:*\""),
            "app{,.*}:*",
            &["app.*"],
            &["app/reader.py:7 reads_limit", "app/reader.py:11 reads_load"],
            Some(&[
                "app/reader.py:7 reads_limit",
                "app/reader.py:11 reads_load",
                "app/reader.py:11 reads_load",
            ]),
            false,
        ),
        // forbid-reads module:glob, a name glob in one module
        (
            reads("\"app.sub.mod:LO*\""),
            "app.sub.mod:LO*",
            &["app.sub.mod.LO*"],
            &["app/reader.py:11 reads_load"],
            None,
            false,
        ),
        // imports module:*
        (
            imports("\"pkg.api:*\""),
            "pkg.api:*",
            &["pkg.api.?*"],
            &["client_name.py:1 <module>"],
            Some(&["client_name.py:1 <module>", "client_sub.py:1 <module>"]),
            true,
        ),
        // imports pkg.*:name
        (
            imports("\"pkg.*:thing\""),
            "pkg.*:thing",
            &["pkg.*.thing"],
            &["client_sub.py:1 <module>"],
            None,
            true,
        ),
    ];
    for (config, entry, instead, old, new, differs) in arms {
        let (code, _, stdout) = check_config(&p, &config, "json");
        assert_eq!(code, 2, "{entry}: {stdout}");
        let error: Value = serde_json::from_str(&stdout).unwrap();
        let entries = error["error"]["entries"].as_array().unwrap();
        let removed = entries.iter().find(|e| e["entry"] == entry).unwrap();
        assert_eq!(removed["instead"], serde_json::json!(instead), "{entry}");
        assert_eq!(
            removed.get("differs").is_some(),
            differs,
            "{entry}: {removed}"
        );
        let mut written: Vec<String> = (instead.iter())
            .map(|i| match i.starts_with('{') {
                true => (*i).to_owned(),
                false => format!("\"{i}\""),
            })
            .collect();
        // An entry the note says to add where the module body has code nested in it.
        let added = (removed["differs"].as_str())
            .and_then(|d| d.split_once("add `"))
            .and_then(|(_, rest)| rest.split_once('`'));
        if let Some((added, _)) = added {
            written.push(format!("\"{added}\""));
        }
        let rewritten = config.replacen(&format!("\"{entry}\""), &written.join(", "), 1);
        assert_eq!(
            rows_of(&p, &rewritten),
            new.unwrap_or(old),
            "{entry} -> {instead:?}"
        );
    }
}

/// A table of module names names a name of the namespaces of the modules its glob names: one
/// name in each module below a package, and every name of the modules a glob of their own name
/// matches (`app.su*`: `app.sub` and the modules below it, not `app`). The colon form it
/// replaces is an error whose help writes the table.
#[test]
fn a_table_of_module_names_names_a_name_in_each_module_its_glob_names() {
    let p = migration_project("pattern_meaning_glob_module_names");
    let reads = |entry: &str| {
        format!(
            "[lint]\nselect = [\"EFF201\"]\n\n[[effect-boundaries]]\nname = \"b\"\nscopes = [\"app.reader.reads_load\", \"app.reader.reads_limit\"]\nforbid-reads = [{entry}]\n"
        )
    };
    let one = "{ modules = [\"app.*\"], names = [\"LOAD\"] }";
    let every = "{ modules = [\"app.su*\"], names = [\"*\"] }";
    assert_eq!(rows_of(&p, &reads(one)), ["app/reader.py:11 reads_load"]);
    assert_eq!(
        rows_of(&p, &reads(every)),
        ["app/reader.py:11 reads_load", "app/reader.py:11 reads_load"]
    );
    for (old, table) in [("app.*:LOAD", one), ("app.su*:*", every)] {
        let (code, stderr, _) = check_config(&p, &reads(&format!("\"{old}\"")), "concise");
        assert_eq!(code, 2, "{stderr}");
        assert!(
            stderr.lines().any(|l| l.starts_with(
                "  = help: a name in the namespaces of the modules a glob names, as in `pkg.*:NAME` in a key that names attributes, is written `{ modules = [\"pkg.*\"], names = [\"NAME\"] }`, with the same glob and name (1): "
            ) && l.ends_with(&format!("heki.toml:7 `{old}` -> `{table}`"))),
            "{stderr}"
        );
    }
}

/// The table the help of `module:*` and `module:[!<]*` in `scopes` names leaves the body of one
/// class out of the table that replaces them, and its methods in: the scopes the colon form
/// selected, which left every class body out.
#[test]
fn a_class_body_stays_out_of_a_scope_with_its_table_in_exclude() {
    let p = migration_project("pattern_meaning_class_body");
    let sleeps = |scopes: &str| {
        format!(
            "[lint]\nselect = [\"EFF201\"]\n\n[[effect-boundaries]]\nname = \"b\"\nscopes = [{scopes}]\nforbid = [\"sleep\"]\n"
        )
    };
    let paced =
        "{ modules = [\"pkg.jobs\"], names = [\"Paced\"], exclude = [\"pkg.jobs.Paced.?*\"] }";
    let jobs: &[&str] = &[
        "pkg/jobs.py:5 run",
        "pkg/jobs.py:10 Job.run",
        "pkg/jobs.py:14 _helper",
        "pkg/jobs.py:19 _Priv.go",
        "pkg/jobs.py:29 Paced.wait",
    ];
    let below = [
        &["pkg/deep/more.py:5 run", "pkg/hooks.py:9 strict_cb"],
        jobs,
        &["pkg/other.py:7 other_cb"],
    ]
    .concat();
    for (old, scopes, rows) in [
        (
            "\"pkg.jobs:*\"",
            format!(
                "{{ modules = [\"pkg.jobs\"], exclude = [\"pkg.jobs.<module>\", {paced}] }}, \"pkg.jobs.<module>.<locals>.*\""
            ),
            jobs,
        ),
        (
            "\"pkg.*:[!<]*\"",
            format!("{{ modules = [\"pkg.?*\"], exclude = [\"<module>\", {paced}] }}"),
            &below[..],
        ),
    ] {
        // The rows of v0.28.0 under the colon form.
        assert_eq!(rows_of(&p, &sleeps(&scopes)), rows, "{scopes}");
        let (code, _, stdout) = check_config(&p, &sleeps(old), "json");
        assert_eq!(code, 2, "{stdout}");
        let error: Value = serde_json::from_str(&stdout).unwrap();
        let differs = error["error"]["entries"][0]["differs"].as_str().unwrap();
        assert!(
            differs.starts_with("also checks the class bodies"),
            "{differs}"
        );
    }
}

/// `module:Class` in a list of code named the class body only, and `module.Class` names its
/// methods too. The error says so for every entry that may name a class, and the table it
/// writes keeps the colon form's reports.
#[test]
fn a_class_in_a_list_of_code_is_written_with_a_note_that_its_methods_are_in() {
    let p = Project::new("pattern_meaning_class_in_code");
    p.write("pkg/__init__.py", "").write(
        "pkg/store.py",
        "class Store:\n    class Inner:\n        def go(self) -> None:\n            Store()._bump()\n\n    def _bump(self) -> None: ...\n\n    def flush(self) -> None:\n        self._bump()\n\n\ndef make():\n    class Local:\n        def f(self) -> None:\n            Store()._bump()\n\n    return Local\n\n\nAlias = Store\n\n\ndef run(s: \"Store\") -> None:\n    s._bump()\n",
    );
    let owners = |allowed: &str| {
        format!(
            "[lint]\nselect = [\"MUT204\"]\n\n[[call-owners]]\nname = \"bump\"\ntargets = [\"pkg.store.Store._bump\"]\nallowed-callers = [{allowed}]\n"
        )
    };
    let body = |class: &str| {
        format!(
            "{{ modules = [\"pkg.store\"], names = [\"{class}\"], exclude = [\"pkg.store.{class}.?*\"] }}"
        )
    };
    let methods = [
        "pkg/store.py:4 Store.Inner.go",
        "pkg/store.py:9 Store.flush",
        "pkg/store.py:15 make.<locals>.Local.f",
        "pkg/store.py:24 run",
    ];
    // A class, a nested class, a module-level alias of a class, a function.
    for old in ["Store", "Store.Inner", "Alias", "make"] {
        let entry = format!("pkg.store:{old}");
        let (code, _, stdout) = check_config(&p, &owners(&format!("\"{entry}\"")), "json");
        assert_eq!(code, 2, "{entry}: {stdout}");
        let error: Value = serde_json::from_str(&stdout).unwrap();
        let removed = &error["error"]["entries"][0];
        assert_eq!(
            removed["instead"],
            serde_json::json!([format!("pkg.store.{old}")])
        );
        assert_eq!(
            removed["differs"],
            format!(
                "also names the methods when `{old}` is a class: `{}` keeps the class body only",
                body(old)
            ),
            "{entry}"
        );
    }
    // What v0.28.0 reported for `pkg.store:Store`: the class body only.
    assert_eq!(rows_of(&p, &owners(&body("Store"))), methods);
    // The dotted name allows the methods too.
    assert_eq!(
        rows_of(&p, &owners("\"pkg.store.Store\"")),
        [
            "pkg/store.py:15 make.<locals>.Local.f",
            "pkg/store.py:24 run"
        ]
    );
    // A module part with a glob names the classes of several modules: the note says how to
    // leave each one's methods out.
    let (code, _, stdout) = check_config(&p, &owners("\"pkg.*:Store\""), "json");
    assert_eq!(code, 2, "{stdout}");
    let error: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(
        error["error"]["entries"][0]["differs"],
        "also names the methods when `Store` is a class: `exclude = [\"M.Store.?*\"]` in the table, once for the module `M` of each such class, keeps the class body only"
    );
    // A class defined in a function has no form: the entry is left to its rule's error.
    let (_, stderr, _) = check_config(&p, &owners("\"pkg.store:make.<locals>.Local\""), "concise");
    assert!(!stderr.contains("no longer reads"), "{stderr}");
}

/// `module:*` in `scopes` is written as a table and, when the module body has code nested in it
/// (a lambda it passes), with `module.<module>.<locals>.*`. That entry names nothing in a module
/// without such code, which `unmatched-contract-entries` fails on, so the error names it in a
/// note and not among the entries to write.
#[test]
fn the_nested_scopes_of_a_module_body_are_a_note_not_an_entry() {
    let p = Project::new("pattern_meaning_locals_note");
    p.write("pkg/__init__.py", "")
        .write("pkg/store.py", "def f() -> None:\n    pass\n");
    let config = |scopes: &str| {
        format!(
            "[lint]\nselect = [\"EFF201\"]\nunmatched-contract-entries = \"error\"\n\n[[effect-boundaries]]\nname = \"b\"\nscopes = [{scopes}]\nforbid = [\"reads-environment\"]\n"
        )
    };
    let (code, _, stdout) = check_config(&p, &config("\"pkg.store:*\""), "json");
    assert_eq!(code, 2, "{stdout}");
    let error: Value = serde_json::from_str(&stdout).unwrap();
    let removed = &error["error"]["entries"][0];
    let table = "{ modules = [\"pkg.store\"], exclude = [\"pkg.store.<module>\"] }";
    assert_eq!(removed["instead"], serde_json::json!([table]));
    assert!(
        removed["differs"]
            .as_str()
            .unwrap()
            .contains("add `pkg.store.<module>.<locals>.*` when the module body has some"),
        "{removed}"
    );
    // A package and the modules below it have an entry each, with a condition each.
    let (code, _, stdout) = check_config(&p, &config("\"pkg{,.*}:*\""), "json");
    assert_eq!(code, 2, "{stdout}");
    let error: Value = serde_json::from_str(&stdout).unwrap();
    let differs = error["error"]["entries"][0]["differs"].as_str().unwrap();
    assert!(
        differs.contains(
            "add `pkg.<module>.<locals>.*` when the package body has some, and add `pkg.*.<module>.<locals>.*` when the body of a module below it has some"
        ),
        "{differs}"
    );
    // The table alone is taken as it is, while the entry of the note names nothing here.
    let (code, stderr, stdout) = check_config(&p, &config(table), "concise");
    assert_eq!(code, 0, "{stdout}{stderr}");
    let with = format!("{table}, \"pkg.store.<module>.<locals>.*\"");
    let (code, stderr, _) = check_config(&p, &config(&with), "concise");
    assert_eq!(code, 1, "{stderr}");
    assert!(
        stderr.contains("names no module, class, or function"),
        "{stderr}"
    );
}

/// An EFF201 report of a read of the environment at `path:line` in `qualname`.
fn env(path: &str, line: u64, qualname: &str) -> (String, String, u64, String, String) {
    (
        "EFF201".to_owned(),
        path.to_owned(),
        line,
        qualname.to_owned(),
        "error".to_owned(),
    )
}

/// The shop of the scope tables: `shop.settings` reads the environment in its body and in
/// `load_rate`, which `shop.core.tax` calls; `shop.core.store` reads it in the methods of a class
/// and its base, and in a function nested in one.
fn settings_shop(name: &str) -> Project {
    let p = Project::new(name);
    p.write("shop/__init__.py", "")
        .write("shop/core/__init__.py", "")
        .write(
            "shop/core/tax.py",
            "from shop.settings import load_rate\n\n\ndef tax(amount: float) -> float:\n    return amount * load_rate()\n",
        )
        .write(
            "shop/settings.py",
            "import os\n\nDEBUG = os.environ.get(\"DEBUG\") == \"1\"\n\n\ndef load_rate() -> float:\n    return float(os.environ[\"RATE\"])\n",
        )
        .write(
            "shop/core/store.py",
            "import os\n\n\nclass Base:\n    def close(self):\n        return os.getenv(\"CLOSE\")\n\n\n\
             class Store(Base):\n    def run(self):\n        def inner():\n            return os.getenv(\"INNER\")\n\n        \
             return inner()\n\n    def close(self):\n        return os.getenv(\"STORE_CLOSE\")\n",
        );
    p
}

/// The reads of `shop.core.store`, each in the boundary of every scope entry below that names it.
fn store_reads() -> [(String, String, u64, String, String); 3] {
    [
        env("shop/core/store.py", 6, "Base.close"),
        env("shop/core/store.py", 12, "Store.run.<locals>.inner"),
        env("shop/core/store.py", 17, "Store.close"),
    ]
}

/// `exclude` takes the code of `shop.settings` out of the table: its body and `load_rate` are
/// not reported, the call of `load_rate` in `tax` is, with the function it reads through.
#[test]
fn a_scope_table_leaves_out_what_its_exclude_names() {
    let p = settings_shop("pattern_meaning_scope_exclude");
    let table = "{ modules = [\"shop.*\"], exclude = [\"shop.settings\"] }";
    let (code, reports) = run(&p, &boundary(table));
    assert_eq!(code, 1);
    let mut expected = store_reads().to_vec();
    expected.push(env("shop/core/tax.py", 5, "tax"));
    assert_eq!(reports, expected);
    let (_, _, stdout) = check_config(&p, &boundary(table), "concise");
    assert!(
        stdout.contains(
            "shop/core/tax.py:5:21: EFF201 [error, heuristic] `tax` reads the environment (reads `os.environ` via `shop.settings.load_rate`), which effect boundary `no-env` forbids\n"
        ),
        "{stdout}"
    );
    // A function added to `shop.settings` later stays out, a module added below `shop` is in.
    p.write(
        "shop/settings.py",
        "import os\n\nDEBUG = os.environ.get(\"DEBUG\") == \"1\"\n\n\ndef load_rate() -> float:\n    return float(os.environ[\"RATE\"])\n\n\ndef home() -> str | None:\n    return os.getenv(\"HOME\")\n",
    )
    .write("shop/cli.py", "import os\n\n\ndef main():\n    return os.getenv(\"USER\")\n");
    let reports = run(&p, &boundary(table)).1;
    assert_eq!(reports[0], env("shop/cli.py", 5, "main"));
    assert_eq!(reports.len(), 5, "{reports:#?}");
}

/// `shop.settings.<module>` names the body of the module alone: `load_rate` stays in the
/// boundary and reports its read, and the call of it in `tax` is a call within the boundary.
/// Another entry of `scopes` puts excluded code back.
#[test]
fn a_scope_table_excluding_a_module_body_keeps_its_functions() {
    let p = settings_shop("pattern_meaning_scope_body");
    let body = "{ modules = [\"shop.*\"], exclude = [\"shop.settings.<module>\"] }";
    let mut expected = store_reads().to_vec();
    expected.push(env("shop/settings.py", 7, "load_rate"));
    assert_eq!(run(&p, &boundary(body)).1, expected);
    let back = "{ modules = [\"shop.*\"], exclude = [\"shop.settings\"] }, \"shop.settings\"";
    let mut expected = store_reads().to_vec();
    expected.extend([
        env("shop/settings.py", 3, "<module>"),
        env("shop/settings.py", 7, "load_rate"),
    ]);
    assert_eq!(run(&p, &boundary(back)).1, expected);
}

/// A scope table selects by every key of a function table, with the scopes nested in what it
/// selects; a group stands for entries of its `modules` and `exclude`.
#[test]
fn scope_tables_select_by_every_key_of_a_function_table() {
    let p = settings_shop("pattern_meaning_scope_keys");
    let [base_close, inner, store_close] = store_reads();
    let cases = [
        ("{ names = [\"Store.run\"] }", vec![inner.clone()]),
        (
            "{ subclasses-of = [\"shop.core.store.Store\"], methods = \"close\" }",
            vec![store_close.clone()],
        ),
        (
            "{ subclasses-of = [\"shop.core.store.Base\"] }",
            vec![base_close, inner, store_close],
        ),
        (
            "{ modules = [\"@app\"], exclude = [\"@config\"] }",
            vec![env("shop/core/tax.py", 5, "tax")],
        ),
    ];
    for (table, expected) in cases {
        let groups =
            "\n[groups]\napp = [\"shop.*\"]\nconfig = [\"shop.settings\", \"shop.core.store\"]\n";
        assert_eq!(
            run(&p, &format!("{}{groups}", boundary(table))).1,
            expected,
            "{table}"
        );
    }
}

/// A scope table that selects nothing, or whose `exclude` entry names nothing it selects, is
/// named by `unmatched-contract-entries`, as an error: `scopes` is what the boundary confines.
/// A table naming a class selects the methods in it.
#[test]
fn a_scope_table_naming_nothing_is_reported() {
    let p = settings_shop("pattern_meaning_scope_unmatched");
    let (code, stderr, _) = check_config(&p, &boundary("{ names = [\"Store\"] }"), "concise");
    assert_eq!(code, 1);
    assert!(!stderr.contains("warning"), "{stderr}");
    for (table, why) in [
        (
            "{ modules = [\"shop.*\"], exclude = [\"shop.nothing\"] }",
            "has an `exclude` entry, `shop.nothing`, that excludes nothing of this table's selection",
        ),
        (
            "{ modules = [\"shop.zz*\"] }",
            "selects no function: `modules = shop.zz*` names none",
        ),
    ] {
        let (_, stderr, _) = check_config(&p, &boundary(table), "concise");
        assert_eq!(
            stderr.lines().next().unwrap_or_default(),
            format!(
                "error: `scopes` entry `{table}` of effect-boundaries `no-env` (from heki.toml:6; contract at heki.toml:4) {why}"
            )
        );
    }
}

/// `boundary(scopes)` with `extra` after the boundary's keys.
fn boundary_with(scopes: &str, extra: &str) -> String {
    format!("{}{extra}", boundary(scopes))
}

/// `exclude` beside `scopes` takes what it names out of every entry of `scopes`, patterns and
/// tables, with the code nested in it, as the `exclude` of a table does: no entry puts it back.
/// A table's own `exclude` takes code out of that table only.
#[test]
fn a_boundary_exclude_leaves_its_entries_out_of_every_scope() {
    let p = settings_shop("pattern_meaning_boundary_exclude");
    let mut outside_settings = store_reads().to_vec();
    outside_settings.push(env("shop/core/tax.py", 5, "tax"));
    let settings = "exclude = [\"shop.settings\"]\n";
    assert_eq!(
        run(&p, &boundary_with("\"shop.*\"", settings)).1,
        outside_settings
    );
    let table = "{ modules = [\"shop.*\"], exclude = [\"shop.settings\"] }";
    assert_eq!(run(&p, &boundary(table)).1, outside_settings);
    // An entry of `scopes` naming excluded code, a pattern or a table, does not put it back,
    // and a table in `exclude` selects by its keys.
    let [base_close, ..] = store_reads();
    let scopes = "{ modules = [\"shop.core.*\"] }, \"shop.settings\", \"shop.core.store.Store\"";
    let exclude =
        "exclude = [\"shop.settings\", { subclasses-of = [\"shop.core.store.Store\"] }]\n";
    assert_eq!(
        run(&p, &boundary_with(scopes, exclude)).1,
        vec![base_close, env("shop/core/tax.py", 5, "tax")]
    );
    // The `exclude` of a table leaves `load_rate` to another entry, the boundary's does not.
    let load_rate = format!("{table}, \"shop.settings.load_rate\"");
    let mut with_load_rate = store_reads().to_vec();
    with_load_rate.push(env("shop/settings.py", 7, "load_rate"));
    assert_eq!(run(&p, &boundary(&load_rate)).1, with_load_rate);
    assert_eq!(
        run(&p, &boundary_with(&load_rate, settings)).1,
        outside_settings
    );
    // `shop.settings.<module>` takes out the body alone.
    let body = "exclude = [\"shop.settings.<module>\"]\n";
    assert_eq!(
        run(&p, &boundary_with("\"shop.*\"", body)).1,
        with_load_rate
    );
}

/// The defaults table gives `exclude` to a boundary that leaves it out, and an `@name` entry
/// stands for the entries of a group.
#[test]
fn a_boundary_exclude_takes_defaults_and_groups() {
    let p = settings_shop("pattern_meaning_boundary_exclude_defaults");
    let mut outside_settings = store_reads().to_vec();
    outside_settings.push(env("shop/core/tax.py", 5, "tax"));
    let defaults = "\n[effect-boundaries-defaults]\nexclude = [\"shop.settings\"]\n";
    assert_eq!(
        run(&p, &boundary_with("\"shop.*\"", defaults)).1,
        outside_settings
    );
    let group = "exclude = [\"@config\"]\n\n[groups]\nconfig = [\"shop.settings\"]\n";
    assert_eq!(
        run(&p, &boundary_with("\"shop.*\"", group)).1,
        outside_settings
    );
}

/// An `exclude` entry beside `scopes` that names no code is named by
/// `unmatched-contract-entries`.
#[test]
fn a_boundary_exclude_naming_nothing_is_warned() {
    let p = settings_shop("pattern_meaning_boundary_exclude_unmatched");
    let config = boundary_with("\"shop.*\"", "exclude = [\"shop.nothing\"]\n");
    let (code, stderr, _) = check_config(&p, &config, "concise");
    assert_eq!(code, 1);
    assert_eq!(
        stderr.lines().next().unwrap_or_default(),
        "warning: `exclude` entry `shop.nothing` of effect-boundaries `no-env` (from heki.toml:8; contract at heki.toml:4) names no module, class, or function in the analyzed files"
    );
}

/// A module whose class bodies read the environment: `Legacy`'s, its nested `Inner`'s, and a
/// class made per call in `make`.
const LEGACY: &str = "import os\n\n\nclass Legacy:\n    MODE = os.environ.get(\"MODE\")\n\n    class Inner:\n        LEVEL = os.getenv(\"LEVEL\")\n\n    def run(self):\n        return os.getenv(\"RUN\")\n\n\nTOP = os.getenv(\"TOP\")\n\n\ndef make():\n    class Local:\n        SEEN = os.getenv(\"SEEN\")\n\n    return Local\n";

/// In `scopes` and `exclude` a class names its class body with its methods. The code of a
/// `class` statement the module body runs is the class's (a nested class's its own), reported
/// as the class's, and the module body keeps the rest. A class made per call stays the code of
/// the function making it.
#[test]
fn a_class_in_scopes_and_exclude_names_its_class_body() {
    let p = settings_shop("pattern_meaning_boundary_class_body");
    p.write("shop/core/legacy.py", LEGACY);
    let legacy = |line, qualname| env("shop/core/legacy.py", line, qualname);
    let class = [
        legacy(5, "Legacy"),
        legacy(8, "Legacy.Inner"),
        legacy(11, "Legacy.run"),
    ];
    assert_eq!(run(&p, &boundary("\"shop.core.legacy.Legacy\"")).1, class);
    let mut module = class.to_vec();
    module.extend([legacy(14, "<module>"), legacy(19, "make")]);
    assert_eq!(run(&p, &boundary("\"shop.core.legacy\"")).1, module);
    // `exclude` takes the class out with its body, and a nested class with its own.
    let without = |exclude: &str| {
        let exclude = format!("exclude = [\"shop.core.legacy.{exclude}\"]\n");
        run(&p, &boundary_with("\"shop.core.legacy\"", &exclude)).1
    };
    assert_eq!(
        without("Legacy"),
        [legacy(14, "<module>"), legacy(19, "make")]
    );
    let mut outside_inner = module.clone();
    outside_inner.remove(1);
    assert_eq!(without("Legacy.Inner"), outside_inner);
    // The module body is its code outside the classes.
    assert_eq!(
        run(&p, &boundary("\"shop.core.legacy.<module>\"")).1,
        [legacy(14, "<module>")]
    );
}

#[test]
fn removed_form_inside_selector_exclude_points_at_its_line() {
    let p = Project::new("pattern_meaning_selector_exclude_line");
    p.write("pkg/__init__.py", "").write(
        "pkg/m.py",
        "class Store:\n    def save(self) -> None: ...\n\ndef run(s: Store) -> None:\n    s.save()\n",
    );
    let config = "\
[project]
name = \"t\"

[[tool.heki.call-owners]]
targets = [\"pkg.m.Store.save\"]
allowed-callers = [
  { modules = [\"pkg\"], exclude = [
    \"pkg.m:run\"
  ] }
]
";
    p.write("pyproject.toml", config);
    let (code, stdout, stderr) = p.heki(&["check"]);
    assert_eq!(code, 2, "{stdout}{stderr}");
    assert!(
        stderr.contains("error: pyproject.toml:8:1: 1 configuration entry is written in a form heki no longer reads"),
        "{stderr}"
    );
    assert!(
        stderr.contains("pyproject.toml:8 `pkg.m:run` -> `pkg.m.run`"),
        "{stderr}"
    );
}

#[test]
fn glob_module_name_in_scopes_notes_class_bodies() {
    let p = Project::new("pattern_meaning_glob_module_scope_class_body");
    p.write("pkg/__init__.py", "")
        .write("pkg/m.py", "import os\n\nclass Store:\n    X = os.getenv(\"X\")\n\n    def save(self) -> None:\n        os.getenv(\"Y\")\n");
    let (code, _, stdout) = check_config(&p, &boundary("\"*:Store\""), "json");
    assert_eq!(code, 2, "{stdout}");
    let error: Value = serde_json::from_str(&stdout).unwrap();
    let entry = &error["error"]["entries"][0];
    assert_eq!(
        entry["instead"],
        serde_json::json!(["{ modules = [\"*\"], names = [\"Store\"] }"])
    );
    assert_eq!(
        entry["differs"],
        "also checks the class body when `Store` is a class, which the colon form left out: `{ modules = [\"M\"], names = [\"Store\"], exclude = [\"M.Store.?*\"] }` in the table's `exclude` leaves out its body and keeps its methods, where `M` is the module of `Store`"
    );
    // Rewriting with the noted exclusion leaves out the class body and keeps its methods.
    let rewritten = boundary(
        "{ modules = [\"*\"], names = [\"Store\"], exclude = [{ modules = [\"pkg.m\"], names = [\"Store\"], exclude = [\"pkg.m.Store.?*\"] }] }",
    );
    let (_, found) = run(&p, &rewritten);
    assert_eq!(found, [env("pkg/m.py", 7, "Store.save")]);
}

#[test]
fn removed_form_uses_loaded_config_path_and_preserves_scalar_beside_selector() {
    let parent = Project::new("pattern_meaning_external_rel_cfg");
    parent
        .write("sub/pyproject.toml", "[project]\nname = \"sub\"\n")
        .write("sub/pkg/__init__.py", "")
        .write("sub/pkg/m.py", "def run() -> None: ...\n")
        .write(
            "cfg.toml",
            "\
[[effect-boundaries]]
scopes = [
  \"f{,.*}\", { modules = [\"pkg\"], names = [
    \"f{,.*}\"
  ] }
]
forbid = [\"reads-environment\"]
",
        )
        .write("sub/cfg.toml", "\n\n\n\n\n\n\n\n\n\n");
    let (code, stdout, stderr) = parent.heki(&["check", "sub", "--config", "cfg.toml"]);
    assert_eq!(code, 2, "{stdout}{stderr}");
    assert!(
        stderr.contains(
            "error: cfg.toml:3:1: 1 configuration entry is written in a form heki no longer reads"
        ),
        "{stderr}"
    );
    assert!(stderr.contains("cfg.toml:3 `f{,.*}` -> `f.*`"), "{stderr}");
}

#[test]
fn removed_form_distinguishes_selector_fields_and_nested_array_of_tables() {
    let p = Project::new("pattern_meaning_selector_fields");
    p.write("pkg/__init__.py", "")
        .write("pkg/x.py", "def run() -> None: ...\n")
        .write(
            "pyproject.toml",
            "\
[project]
name = \"t\"

[[tool.heki.write-owners]]
name = \"write-cfg\"
allowed-writers = [\"pkg.x.run\"]

[[tool.heki.write-owners.targets]]
classes.names = [\"Store{,.*}\"]
attributes = \"*\"
exclude = [\"Store{,.*}\"]

[[tool.heki.call-owners]]
name = \"call-cfg\"
targets = [\"pkg.x.run\"]

[[tool.heki.call-owners.allowed-callers]]
modules = [\"pkg\"]

[[tool.heki.call-owners.allowed-callers.exclude]]
modules = [\"pkg.x\"]
exclude = [
  \"pkg.x:run\"
]
",
        );
    let (code, stdout, stderr) = p.heki(&["check"]);
    assert_eq!(code, 2, "{stdout}{stderr}");
    assert!(
        stderr.contains("pyproject.toml:11 `Store{,.*}` -> `Store.*`"),
        "{stderr}"
    );
    assert!(
        stderr.contains("pyproject.toml:23 `pkg.x:run` -> `pkg.x.run`"),
        "{stderr}"
    );
}

#[test]
fn removed_form_keeps_literal_field_when_group_expands_sibling_exclude() {
    let p = Project::new("pattern_meaning_group_sibling_field");
    p.write("pkg/__init__.py", "")
        .write("pkg/x.py", "class Store:\n    pass\n")
        .write(
            "heki.toml",
            "\
[groups]
legacy = [\"pkg.x:Store\"]

[[write-owners]]
name = \"w\"
allowed-writers = [\"app\"]

[[write-owners.targets]]
classes = \"pkg.x:Store\"
attributes = \"*\"
exclude = [\"@legacy\"]
",
        );
    let (code, stdout, stderr) = p.heki(&["check"]);
    assert_eq!(code, 2, "{stdout}{stderr}");
    assert!(
        stderr.contains(
            "error: heki.toml:2:1: 2 configuration entries are written in a form heki no longer reads"
        ),
        "{stderr}"
    );
    assert!(
        stderr.contains("heki.toml:2 `pkg.x:Store` -> `pkg.x.Store`")
            && stderr.contains("heki.toml:9 `pkg.x:Store` -> `pkg.x.Store`"),
        "{stderr}"
    );
}

#[test]
fn removed_form_keeps_distinct_rewrites_and_inline_suppression_table_counts() {
    let p = Project::new("pattern_meaning_distinct_rewrites");
    p.write("pkg/__init__.py", "")
        .write("pkg/x.py", "class Store:\n    pass\n")
        .write(
            "heki.toml",
            "\
[groups]
legacy = [\"pkg.x:*\"]

[[write-owners]]
name = \"w\"
allowed-writers = [\"app\"]

[[write-owners.targets]]
classes = \"pkg.x:*\"
attributes = \"*\"
exclude = [\"@legacy\"]

[[write-owners]]
name = \"other\"
allowed-writers = [\"app\"]
targets = [\"@legacy\"]

[lint.inline-suppressions]
deny = [\"all\"]
allow = [{ tools = [\"all\"], scopes = [\"pkg.x:*\", \"pkg.x:*\"] }, { tools = [\"ruff\"], scopes = [\"pkg.x:*\"] }]
",
        );
    let (code, stdout, stderr) = p.heki(&["check", "--output-format", "json"]);
    assert_eq!(code, 2, "{stdout}{stderr}");
    let error: Value = serde_json::from_str(&stdout).unwrap();
    let entries = error["error"]["entries"].as_array().unwrap();
    let class_entry = entries
        .iter()
        .find(|e| {
            e["key"] == "write-owners.targets"
                && e["instead"] == serde_json::json!(["{ modules = [\"pkg.x\"] }"])
        })
        .unwrap_or_else(|| panic!("{stdout}"));
    assert_eq!(class_entry["place"]["line"], 9);
    let group_entries: Vec<&Value> = entries
        .iter()
        .filter(|e| {
            e["key"] == "write-owners.targets" && e["instead"] == serde_json::json!(["pkg.x.?*"])
        })
        .collect();
    assert_eq!(group_entries.len(), 1, "{stdout}");
    assert_eq!(group_entries[0]["place"]["line"], 2, "{stdout}");
    assert_eq!(group_entries[0]["place"]["group"], "legacy", "{stdout}");
    let inline_count = entries
        .iter()
        .filter(|e| e["key"] == "lint.inline-suppressions.allow.scopes")
        .count();
    assert_eq!(inline_count, 2, "{stdout}");
}
