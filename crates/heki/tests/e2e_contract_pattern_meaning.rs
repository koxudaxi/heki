//! What a contract pattern names, end to end through the real binary. `pkg.*` names `pkg`
//! itself, every module below it, their bodies and the scopes nested in them, in every key. A
//! bare module names its own code and not its submodules. A function in a list of code names the
//! scopes nested in it. A contract fails the run unless it sets `fail = false`. The forms with a
//! module part, `{,.*}` and `[!<]*` still work and each draws a warning naming what to write.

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

/// The exit code, `(rule, path, line, qualname, severity)` of each report, and the warnings, of
/// `heki check` under `config`.
#[allow(clippy::type_complexity)]
fn run(
    p: &Project,
    config: &str,
) -> (i32, Vec<(String, String, u64, String, String)>, Vec<String>) {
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
    let warnings = (stderr.lines())
        .filter(|l| l.starts_with("warning: ") && l.contains("will be removed"))
        .map(str::to_owned)
        .collect();
    (code, reports, warnings)
}

fn boundary(scopes: &str) -> String {
    format!(
        "[lint]\nselect = [\"EFF201\"]\n\n[[effect-boundaries]]\nname = \"no-env\"\nscopes = [{scopes}]\nforbid = [\"reads-environment\"]\n"
    )
}

/// The lines (path and qualname) of the environment reads a boundary reports.
fn reads(p: &Project, scopes: &str) -> Vec<(String, String)> {
    let (_, reports, _) = run(p, &boundary(scopes));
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
            "\"shop.*\", \"shop.*:<module>\", \"shop:<module>\", \"shop:*\""
        ),
        all
    );
    assert_eq!(reads(&p, "\"shop.*:*\""), all);
    assert_eq!(reads(&p, "\"shop{,.*}\""), all);
    // `shop:*` is `shop`: the package's own code, its body included.
    let own = vec![at(SHOP, "<module>"), at(SHOP, "top")];
    assert_eq!(reads(&p, "\"shop:*\""), own);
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
fn package_star_in_forbidden_imports_names_the_package() {
    let p = shop("pattern_meaning_imports");
    let config = "[lint]\nselect = [\"IMP201\"]\n\n[[import-boundaries]]\nname = \"core-not-web\"\nimporters = [\"shop.core.*\"]\nforbidden-imports = [\"shop.web.*\"]\n";
    let (_, reports, _) = run(&p, config);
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
    let (code, reports, _) = run(&p, &write_owners("\"Store.save\", \"Order.__init__\"", ""));
    let qualnames: Vec<&str> = reports.iter().map(|r| r.3.as_str()).collect();
    assert_eq!(qualnames, ["reset"]);
    assert_eq!(code, 1);
    // A class names its body, not its methods.
    let (_, reports, _) = run(
        &p,
        &write_owners("\"shop.core.store.Store\", \"Order.__init__\"", ""),
    );
    let qualnames: Vec<&str> = reports.iter().map(|r| r.3.as_str()).collect();
    assert_eq!(qualnames, ["Store.save.<locals>.mark", "reset"]);
    // A bare module names its functions and the scopes nested in them.
    let (_, reports, _) = run(&p, &write_owners("\"shop.core.store\"", ""));
    assert_eq!(reports, []);
}

#[test]
fn contract_fails_the_run_unless_it_sets_fail_false() {
    let p = shop("pattern_meaning_fail");
    let (code, reports, _) = run(&p, &boundary("\"shop\""));
    assert_eq!((code, reports[0].4.as_str()), (1, "error"));
    let (code, reports, _) = run(&p, &format!("{}fail = false\n", boundary("\"shop\"")));
    assert_eq!((code, reports[0].4.as_str()), (0, "warning"));
}

#[test]
fn call_target_package_star_names_everything_below() {
    let p = shop("pattern_meaning_targets");
    p.write("shop/web/views.py", "from shop.core import sub\nfrom shop.core.store import reset\n\n\ndef view(o):\n    sub()\n    reset(o)\n");
    let config = "[lint]\nselect = [\"MUT204\"]\n\n[[call-owners]]\nname = \"core-calls\"\ntargets = [\"shop.core.*\"]\nallowed-callers = [\"shop.core.*\"]\n";
    let (_, reports, _) = run(&p, config);
    let lines: Vec<(&str, u64)> = reports.iter().map(|r| (r.1.as_str(), r.2)).collect();
    assert_eq!(lines, [("shop/web/views.py", 6), ("shop/web/views.py", 7)]);
}

#[test]
fn each_old_form_draws_a_warning_naming_the_new_one() {
    let p = shop("pattern_meaning_warnings");
    let scopes = "\"shop:*\", \"shop.*:*\", \"shop:<module>\", \"shop.core:sub\", \"shop.web{,.*}\", \"shop.core:[!<]*\", \"shop.*:<module>\", \"shop.core.*\"";
    let (_, _, warnings) = run(&p, &boundary(scopes));
    let advice: Vec<&str> = (warnings.iter())
        .map(|w| w.split_once("will be removed: ").unwrap().1)
        .collect();
    assert_eq!(
        advice,
        [
            "write `shop`",
            "write `shop.*`",
            "write `shop.<module>`",
            "write `shop.core.sub`",
            "write `shop.web.*`, which names `shop.web` and everything in it (the name of a function alone names the scopes nested in it)",
            "write `shop.core`, which names its module body too, or name its functions",
            "write `shop.<module>` and `shop.*.<module>`, as `shop.*` names `shop` too",
        ]
    );
    assert!(
        warnings[0]
            .starts_with("warning: `effect-boundaries.scopes` entry `shop:*` (from heki.toml:6)"),
        "{warnings:#?}"
    );
    // A call target with a module part names a binding of the module, an imported one too
    // (`from .impl import f as run`), which its dotted name does not name: no warning.
    p.write("shop/__init__.py", "from shop.core import sub as run\n")
        .write(
            "shop/web/views.py",
            "import shop\n\n\ndef view():\n    return shop.run()\n",
        );
    let config = "[lint]\nselect = [\"MUT204\"]\n\n[[call-owners]]\nname = \"runs\"\ntargets = [\"shop:run\"]\nallowed-callers = [\"shop.core\"]\n";
    let (_, reports, warnings) = run(&p, config);
    assert!(warnings.is_empty(), "{warnings:#?}");
    let lines: Vec<(&str, u64)> = reports.iter().map(|r| (r.1.as_str(), r.2)).collect();
    assert_eq!(lines, [("shop/web/views.py", 5)]);
}
