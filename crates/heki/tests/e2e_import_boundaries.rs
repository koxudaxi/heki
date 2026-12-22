//! `import-boundaries` contracts end to end (`IMP201`, and `IMP202` with `unresolved = "report"`):
//! which modules a module may import, wherever the import runs (module body, class body,
//! function, by a constant name), with a `from` import of a submodule counted as an import of
//! the submodule, `TYPE_CHECKING` imports only with the key, with `reach` the modules a chain of
//! imports loads, and `relative-imports`, the modules an importer may name only relatively.

mod common;

use common::Project;
use serde_json::{Value, json};

/// `heki check --output-format json`: the reports, each as `path:line CODE qualname target`.
fn reports(p: &Project) -> Vec<String> {
    diagnostics(p)
        .iter()
        .map(|d| {
            format!(
                "{}:{} {} {} {}",
                d["path"].as_str().unwrap(),
                d["line"],
                d["rule_code"].as_str().unwrap(),
                d["qualname"].as_str().unwrap(),
                d["target"].as_str().unwrap()
            )
        })
        .collect()
}

fn diagnostics(p: &Project) -> Vec<Value> {
    let (code, out, err) = p.check(&["--output-format", "json"]);
    assert!(code == 0 || code == 1, "{code}: {out}\n{err}");
    let all: Vec<Value> = serde_json::from_str(&out).unwrap_or_else(|e| panic!("{e}: {out}"));
    (all.into_iter())
        .filter(|d| {
            d["rule_code"]
                .as_str()
                .is_some_and(|c| c.starts_with("IMP"))
        })
        .collect()
}

/// The message of the one report at `path:line`.
fn message(p: &Project, at: &str) -> String {
    let found: Vec<Value> = (diagnostics(p).into_iter())
        .filter(|d| format!("{}:{}", d["path"].as_str().unwrap(), d["line"]) == at)
        .collect();
    assert_eq!(found.len(), 1, "{at}: {found:#?}");
    found[0]["message"].as_str().unwrap().to_owned()
}

/// The related locations of the one report at `path:line`, each as `path:line message`.
fn related(p: &Project, at: &str) -> Vec<String> {
    let found: Vec<Value> = (diagnostics(p).into_iter())
        .filter(|d| format!("{}:{}", d["path"].as_str().unwrap(), d["line"]) == at)
        .collect();
    assert_eq!(found.len(), 1, "{at}: {found:#?}");
    (found[0]["related"].as_array().unwrap().iter())
        .map(|r| {
            format!(
                "{}:{} {}",
                r["path"].as_str().unwrap(),
                r["line"],
                r["message"].as_str().unwrap()
            )
        })
        .collect()
}

fn project(name: &str, contracts: &str) -> Project {
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        &format!("[project]\nname = \"t\"\nrequires-python = \">=3.11\"\n\n{contracts}"),
    );
    p
}

const H6_CONTRACTS: &str = r#"
[[tool.heki.import-boundaries]]
name = "facts-leaf"
importers = ["pkg.facts"]
allow-imports = ["<stdlib>", "pkg._records"]

[[tool.heki.import-boundaries]]
name = "shared-model-backends"
importers = ["pkg.model.shared"]
forbid-imports = ["pkg.model.backend", "pkg.model.backend.*"]

[[tool.heki.import-boundaries]]
name = "no-root-import"
importers = ["pkg.*"]
forbid-imports = ["pkg"]
"#;

const SHARED: &str = r#"import importlib


def uses_the_class(value: object) -> bool:
    from pkg.model.backend import BackendModel

    return isinstance(value, BackendModel)


def imports_for_its_effect() -> None:
    import pkg.model.backend  # noqa: F401


def imports_by_name() -> object:
    return importlib.import_module("pkg.model.backend")


def imports_the_root() -> object:
    import pkg

    return pkg
"#;

/// The H6 request: a leaf module that may import only the standard library and one project
/// module, shared model code that never imports a backend however it imports it, and no module
/// importing the package root. Exactly five reports; `import pkg.model.backend` loads `pkg`
/// first but is no import of it.
#[test]
fn the_three_contracts_of_the_request_give_five_reports() {
    let p = project("imp_h6", H6_CONTRACTS);
    p.write("pkg/__init__.py", "");
    p.write(
        "pkg/facts.py",
        "import json\n\nimport pkg.model.backend\n\n\ndef table() -> str:\n    return json.dumps({})\n",
    );
    p.write("pkg/model/__init__.py", "");
    p.write(
        "pkg/model/backend.py",
        "class BackendModel:\n    pass\n\n\ndef backend_option() -> str:\n    return \"backend\"\n",
    );
    p.write("pkg/model/shared.py", SHARED);
    assert_eq!(
        reports(&p),
        [
            "pkg/facts.py:3 IMP201 <module> pkg.model.backend",
            "pkg/model/shared.py:5 IMP201 uses_the_class pkg.model.backend.BackendModel",
            "pkg/model/shared.py:11 IMP201 imports_for_its_effect pkg.model.backend",
            "pkg/model/shared.py:15 IMP201 imports_by_name pkg.model.backend",
            "pkg/model/shared.py:19 IMP201 imports_the_root pkg",
        ]
    );
    assert_eq!(
        message(&p, "pkg/facts.py:3"),
        "`<module>` imports `pkg.model.backend` while `pkg.facts` loads, not among the allowed \
         imports of `facts-leaf`"
    );
    assert_eq!(
        message(&p, "pkg/model/shared.py:15"),
        "`imports_by_name` imports `pkg.model.backend` by name when it runs, a forbidden import \
         of `shared-model-backends`"
    );
}

/// Outside a package, only its public entry: every module but the package's own may import
/// `app.billing`, and none of its submodules, however the import names them. `app.billing.*`
/// names `app.billing` too, so the entry is carved out by `allow-imports`. Without it, the
/// imports of the package itself are forbidden as well.
#[test]
fn modules_outside_a_package_import_only_its_entry() {
    let billing = |name: &str, allowed: &str| {
        let p = project(
            name,
            &format!(
                r#"
[[tool.heki.import-boundaries]]
name = "billing-entry"
exclude = ["app.billing", "app.billing.*"]
forbid-imports = ["app.billing.*"]
{allowed}
message = "import `app.billing` and use what it exports"
"#
            ),
        );
        p.write("app/__init__.py", "");
        p.write(
            "app/billing/__init__.py",
            "from app.billing.invoice import Invoice\n\n__all__ = [\"Invoice\"]\n",
        );
        p.write("app/billing/invoice.py", "class Invoice:\n    pass\n");
        p.write("app/billing/tax.py", "from app.billing import invoice\n");
        p.write(
            "app/orders.py",
            "import app.billing\nfrom app.billing import Invoice\nfrom app.billing import invoice\nimport app.billing.invoice\nfrom app.billing.invoice import Invoice as Direct\n",
        );
        p
    };
    let p = billing("imp_entry", "allow-imports = [\"app.billing\"]");
    assert_eq!(
        reports(&p),
        [
            "app/orders.py:3 IMP201 <module> app.billing.invoice",
            "app/orders.py:4 IMP201 <module> app.billing.invoice",
            "app/orders.py:5 IMP201 <module> app.billing.invoice.Invoice",
        ]
    );
    let d = &diagnostics(&p)[0];
    assert_eq!(d["help"], "import `app.billing` and use what it exports");
    assert_eq!(
        reports(&billing("imp_entry_whole", "")),
        [
            "app/orders.py:1 IMP201 <module> app.billing",
            "app/orders.py:2 IMP201 <module> app.billing.Invoice",
            "app/orders.py:3 IMP201 <module> app.billing.invoice",
            "app/orders.py:4 IMP201 <module> app.billing.invoice",
            "app/orders.py:5 IMP201 <module> app.billing.invoice.Invoice",
        ]
    );
}

/// Groups: `<stdlib>`, `<project>`, and `<third-party>`, with a contract allowing no imports at
/// all when it sets neither list.
#[test]
fn groups_name_the_standard_library_the_project_and_the_rest() {
    let p = project(
        "imp_groups",
        r#"
[[tool.heki.import-boundaries]]
name = "stdlib-only"
importers = ["pkg.leaf"]
allow-imports = ["<stdlib>"]

[[tool.heki.import-boundaries]]
name = "no-third-party"
importers = ["pkg.core"]
forbid-imports = ["<third-party>"]

[[tool.heki.import-boundaries]]
name = "inside"
importers = ["pkg.inner"]
allow-imports = ["<project>"]

[[tool.heki.import-boundaries]]
name = "sealed"
importers = ["pkg.sealed"]
unresolved = "report"
"#,
    );
    p.write("pkg/__init__.py", "");
    p.write("pkg/util.py", "");
    p.write(
        "pkg/leaf.py",
        "import json\nimport os.path\nimport requests\nimport pkg.util\n",
    );
    p.write(
        "pkg/core.py",
        "import json\nimport requests\nimport pkg.util\n",
    );
    p.write("pkg/inner.py", "import json\nimport pkg.util\n");
    p.write(
        "pkg/sealed.py",
        "import json\n\n\ndef load(name: str) -> object:\n    return __import__(f\"pkg.{name}\")\n\n\ndef load_any(name: str) -> object:\n    return __import__(name)\n",
    );
    assert_eq!(
        reports(&p),
        [
            "pkg/core.py:2 IMP201 <module> requests",
            "pkg/inner.py:1 IMP201 <module> json",
            "pkg/leaf.py:3 IMP201 <module> requests",
            "pkg/leaf.py:4 IMP201 <module> pkg.util",
            "pkg/sealed.py:1 IMP201 <module> json",
            "pkg/sealed.py:5 IMP202 load pkg.*",
            "pkg/sealed.py:9 IMP202 load_any *",
        ]
    );
    assert_eq!(
        message(&p, "pkg/sealed.py:1"),
        "`<module>` imports `json` while `pkg.sealed` loads, and `sealed` allows no imports"
    );
    assert_eq!(
        message(&p, "pkg/sealed.py:9"),
        "`load_any` imports a module heki cannot name by name when it runs, and `sealed` allows \
         no imports"
    );
}

/// With both lists, the forbidden imports are reported less the allowed ones; `exclude` takes
/// importers (a module pattern) and single imports (a pair, a table of its two sides) out, in
/// one list.
#[test]
fn allow_imports_and_ignored_pairs_carve_out_of_forbidden_ones() {
    {
        let ignored = r#"["pkg.views.admin", { importer = "pkg.views.legacy", imported = "pkg.db.session" }, { importer = "pkg.views.*", imported = "<stdlib>" }]"#;
        let p = project(
            "imp_carve",
            &format!(
                r#"
[[tool.heki.import-boundaries]]
name = "views"
importers = ["pkg.views.*"]
forbid-imports = ["pkg.db*"]
allow-imports = ["pkg.db.api"]
exclude = {ignored}
"#
            ),
        );
        p.write("pkg/__init__.py", "");
        p.write("pkg/db/__init__.py", "");
        p.write("pkg/db/api.py", "");
        p.write("pkg/db/session.py", "");
        p.write("pkg/views/__init__.py", "");
        let body = "import pkg.db.api\nimport pkg.db.session\n";
        p.write("pkg/views/home.py", body);
        p.write("pkg/views/legacy.py", body);
        p.write("pkg/views/admin.py", body);
        assert_eq!(
            reports(&p),
            ["pkg/views/home.py:2 IMP201 <module> pkg.db.session"],
            "{ignored}"
        );
    }
}

/// Every runtime class counts (a class body, a lazy import, a guarded one, a star import, a
/// relative import), an import under `TYPE_CHECKING` only with `type-checking = "report"`, and
/// an import of a module the project lacks below its package is none.
#[test]
fn every_import_that_runs_counts_and_type_checking_ones_with_the_key() {
    let contract = |key: &str| {
        format!(
            "[tool.heki]\ntarget-version = \"py315\"\n\n[[tool.heki.import-boundaries]]\nname = \"no-db\"\nimporters = [\"pkg.user\", \"pkg.opened\"]\nforbid-imports = [\"pkg.db\"]\n{key}\n"
        )
    };
    let user = r#"from typing import TYPE_CHECKING

if TYPE_CHECKING:
    import pkg.db

try:
    import pkg.db
except ImportError:
    pass

lazy import pkg.db

from pkg.db import *
from . import db
import pkg.gone


class Holder:
    from .db import query
"#;
    for (key, expected) in [
        ("", vec![7, 11, 13, 14, 19]),
        ("type-checking = \"report\"", vec![4, 7, 11, 13, 14, 19]),
    ] {
        let p = project("imp_timing", &contract(key));
        p.write("pkg/__init__.py", "");
        p.write("pkg/db.py", "def query() -> None:\n    pass\n");
        p.write("pkg/user.py", user);
        // A list heki cannot read leaves open whether the import is lazy: it runs either way.
        p.write(
            "pkg/opened.py",
            "__lazy_modules__ = list(\"ab\")\nimport pkg.db\n",
        );
        let lines: Vec<String> =
            std::iter::once("pkg/opened.py:2 IMP201 <module> pkg.db".to_owned())
                .chain(expected.iter().map(|l| {
                    format!(
                        "pkg/user.py:{l} IMP201 <module> pkg.db{}",
                        if *l == 19 { ".query" } else { "" }
                    )
                }))
                .collect();
        assert_eq!(reports(&p), lines, "{key}");
        assert_eq!(
            message(&p, "pkg/opened.py:2"),
            "`<module>` imports `pkg.db`, a forbidden import of `no-db`"
        );
        if !key.is_empty() {
            assert!(
                message(&p, "pkg/user.py:4").contains("under `TYPE_CHECKING`"),
                "{key}"
            );
            assert!(
                message(&p, "pkg/user.py:11").contains("at its first use"),
                "{key}"
            );
        }
    }
}

/// `from pkg import parse` imports the submodule only when the package binds no such name: a
/// package re-exporting its module's function leaves the import one of the package.
#[test]
fn a_from_import_of_a_name_the_package_binds_imports_the_package() {
    let contract = r#"
[[tool.heki.import-boundaries]]
name = "no-parse-module"
importers = ["app"]
forbid-imports = ["pkg.parse", "pkg.lex"]
"#;
    let p = project("imp_from", contract);
    p.write("pkg/__init__.py", "from .parse import run\n");
    p.write("pkg/parse.py", "def run() -> None:\n    pass\n");
    p.write("pkg/lex.py", "");
    p.write("app.py", "from pkg import run\nfrom pkg import lex\n");
    assert_eq!(reports(&p), ["app.py:2 IMP201 <module> pkg.lex"]);
    // When the package binds the module's own name to another object (`from .parse import
    // parse`), `pkg.parse` reads both ways: the contract is refused.
    let p = project("imp_from_ambiguous", contract);
    p.write("pkg/__init__.py", "from .parse import parse\n");
    p.write("pkg/parse.py", "def parse() -> None:\n    pass\n");
    p.write("pkg/lex.py", "");
    p.write("app.py", "from pkg import parse\n");
    let (code, _, stderr) = p.check(&[]);
    assert_eq!(code, 2, "{stderr}");
    assert!(
        stderr.starts_with("error: pyproject.toml:9:19: import-boundaries.forbid-imports entry `pkg.parse` names both the module `pkg.parse` and the name `parse` the package `pkg` binds\n"),
        "{stderr}"
    );
    // An importer names modules only, so it reads one way. A pair is read by its imported side:
    // the error names the table's `imported`.
    let pairs = [
        (
            "importers = [\"pkg.parse\"]\nforbid-imports = [\"pkg.lex\"]",
            None,
        ),
        (
            "importers = [\"app\"]\nforbid-imports = [\"pkg.lex\"]\nexclude = [{ importer = \"app\", imported = \"pkg.parse\" }]",
            Some("pyproject.toml:9:43: import-boundaries.exclude entry `pkg.parse`"),
        ),
        (
            "importers = [\"app\"]\nforbid-imports = [\"pkg.lex\"]\nexclude = [{ importer = \"app\", imported = \"pkg.parse\" }, \"pkg.parse\"]",
            Some("pyproject.toml:9:43: import-boundaries.exclude entry `pkg.parse`"),
        ),
    ];
    for (keys, error) in pairs {
        let contract =
            format!("[[tool.heki.import-boundaries]]\nname = \"no-parse-module\"\n{keys}\n");
        p.write(
            "pyproject.toml",
            &format!("[project]\nname = \"t\"\nrequires-python = \">=3.11\"\n\n{contract}"),
        );
        let (code, _, stderr) = p.check(&[]);
        let expected = error.map(|entry| format!("error: {entry} names both the module `pkg.parse` and the name `parse` the package `pkg` binds\n"));
        match expected {
            Some(expected) => assert!(
                code == 2 && stderr.starts_with(&expected),
                "{keys}: {stderr}"
            ),
            None => assert_ne!(code, 2, "{keys}: {stderr}"),
        }
    }
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\nrequires-python = \">=3.11\"\n\n[tool.heki.import-boundaries-defaults]\nexclude = [{ importer = \"app\", imported = \"pkg.parse\" }]\n\n[[tool.heki.import-boundaries]]\nname = \"no-parse-module\"\nimporters = [\"app\"]\nforbid-imports = [\"pkg.lex\"]\n",
    );
    let (code, _, stderr) = p.check(&[]);
    assert!(
        code == 2
            && stderr.starts_with(
                "error: pyproject.toml:6:43: import-boundaries.exclude entry `pkg.parse` names both the module `pkg.parse` and the name `parse` the package `pkg` binds\n"
            ),
        "{stderr}"
    );
    // An explicit pair in an included contract overrides the main file's defaults table and
    // must be reported at the included file rather than the unused default.
    p.write(
        "heki.toml",
        "include = [\"contracts.toml\"]\n\n[import-boundaries-defaults]\nexclude = [{ importer = \"app\", imported = \"pkg.parse\" }]\n",
    )
    .write(
        "contracts.toml",
        "[[import-boundaries]]\nname = \"no-parse-module\"\nimporters = [\"app\"]\nforbid-imports = [\"pkg.lex\"]\nexclude = [{ importer = \"other\", imported = \"pkg.parse\" }]\n",
    );
    let (code, _, stderr) = p.check(&["--config", "heki.toml"]);
    assert!(
        code == 2
            && stderr.starts_with(
                "error: contracts.toml:5:45: import-boundaries.exclude entry `pkg.parse` names both the module `pkg.parse` and the name `parse` the package `pkg` binds\n"
            ),
        "{stderr}"
    );
    // An invalid direct default entry is not shadowed by a valid nested pair field in an included file.
    p.write(
        "heki.toml",
        "include = [\"contracts.toml\"]\n\n[import-boundaries-defaults]\nexclude = [\"<stdlib>\"]\n\n[[import-boundaries]]\nname = \"inherits\"\nimporters = [\"app\"]\nforbid-imports = [\"pkg.lex\"]\n",
    )
    .write(
        "contracts.toml",
        "[[import-boundaries]]\nname = \"override\"\nimporters = [\"app\"]\nforbid-imports = [\"pkg.lex\"]\nexclude = [{ importer = \"other\", imported = \"<stdlib>\" }]\n",
    );
    let (code, _, stderr) = p.check(&["--config", "heki.toml"]);
    assert!(
        code == 2 && stderr.starts_with("error: heki.toml:4:12: "),
        "{stderr}"
    );
}

/// A `from` import of a name the package's `__getattr__` returns imports no submodule: the
/// package is imported, and a contract forbidding the submodule has no report. A hook that may
/// raise for the name, or that runs code of its own, leaves the import of the submodule.
#[test]
fn a_from_import_of_a_name_the_package_hook_returns_imports_the_package() {
    let contract = r#"
[[tool.heki.import-boundaries]]
name = "no-lex-module"
importers = ["app"]
forbid-imports = ["pkg.lex"]

[[tool.heki.import-boundaries]]
name = "no-root"
importers = ["other"]
forbid-imports = ["pkg"]
"#;
    let p = project("imp_from_hook", contract);
    p.write(
        "pkg/__init__.py",
        "def __getattr__(name):\n    if name == \"lex\":\n        return 1\n    raise AttributeError(name)\n",
    );
    p.write("pkg/lex.py", "");
    p.write("app.py", "from pkg import lex\n");
    p.write("other.py", "from pkg import lex\n");
    assert_eq!(reports(&p), ["other.py:1 IMP201 <module> pkg.lex"]);
    p.write(
        "pkg/__init__.py",
        "def __getattr__(name):\n    if name == \"other\":\n        return 1\n    raise AttributeError(name)\n",
    );
    assert_eq!(reports(&p), ["app.py:1 IMP201 <module> pkg.lex"]);
}

/// A dotted name of a module that a star import of it may bind (`from .impl import *`) is a
/// name of the module, as `from pkg.api import run` takes it, and is no unmatched entry.
#[test]
fn a_dotted_name_a_star_import_may_bind_is_a_name_of_the_module() {
    let contract = r#"
[[tool.heki.import-boundaries]]
name = "no-run"
importers = ["app"]
forbid-imports = ["pkg.api.run"]
"#;
    let p = project("imp_star_name", contract);
    p.write("pkg/__init__.py", "");
    p.write("pkg/impl.py", "def run() -> None:\n    pass\n");
    p.write("pkg/api.py", "from .impl import *\n");
    p.write("app.py", "from pkg.api import run\n");
    assert_eq!(reports(&p), ["app.py:1 IMP201 <module> pkg.api.run"]);
    let (_, _, stderr) = p.check(&[]);
    assert!(!stderr.contains("`pkg.api.run`"), "{stderr}");
}

const BY_NAME: &str = r#"import importlib
import sys

from yaml import loader


def both(flag: bool) -> object:
    return importlib.import_module("pkg.db" if flag else "pkg.cache")


def mixed(flag: bool) -> object:
    return importlib.import_module("pkg.db" if flag else "json")


def named(name: str) -> object:
    return importlib.import_module(name)


def plugin(name: str) -> object:
    return importlib.import_module(f"pkg.plugins.{name}")


def harmless(name: str) -> object:
    return importlib.import_module(f"json.{name}")


def dunder() -> object:
    return __import__("pkg.db")


def gone(flag: bool) -> object:
    return importlib.import_module("pkg.db" if flag else "pkg.gone")


def entry(flag: bool) -> object:
    return importlib.import_module(f"pkg.plugins.{sys.argv[1]}" if flag else "json")


def standard(flag: bool) -> object:
    return importlib.import_module("json" if flag else "os")


def nearby(flag: bool, name: str) -> object:
    return importlib.import_module(f"json.{name}" if flag else "pkg.db")


from requests import adapters
"#;

/// By-name imports: one known name, several names that all break the contract, and, with
/// `unresolved = "report"`, the ones heki cannot name whole (`IMP202`): some names breaking it,
/// a name the code does not fix, a head of a name, and an external `from a import c`.
#[test]
fn by_name_imports_are_exact_only_when_every_name_breaks_the_contract() {
    let contract = |unresolved: &str| {
        format!(
            r#"
[[tool.heki.import-boundaries]]
name = "app-imports"
importers = ["app"]
forbid-imports = ["pkg.db", "pkg.cache", "pkg.plugins.*", "yaml.loader", "requests"]
{unresolved}
"#
        )
    };
    for (unresolved, expected) in [
        (
            "",
            vec![
                "app.py:8 IMP201 both pkg.cache|pkg.db",
                "app.py:28 IMP201 dunder pkg.db",
                "app.py:47 IMP201 <module> requests.adapters",
            ],
        ),
        (
            "unresolved = \"report\"",
            vec![
                "app.py:4 IMP202 <module> yaml.loader",
                "app.py:8 IMP201 both pkg.cache|pkg.db",
                "app.py:12 IMP202 mixed json|pkg.db",
                "app.py:16 IMP202 named *",
                "app.py:20 IMP202 plugin pkg.plugins.*",
                "app.py:28 IMP201 dunder pkg.db",
                "app.py:32 IMP202 gone pkg.db|pkg.gone",
                "app.py:36 IMP202 entry json|pkg.plugins.*",
                "app.py:44 IMP202 nearby pkg.db|json.*",
                "app.py:47 IMP201 <module> requests.adapters",
            ],
        ),
    ] {
        let p = project("imp_by_name", &contract(unresolved));
        p.write("pkg/__init__.py", "");
        p.write("pkg/db.py", "");
        p.write("pkg/cache.py", "");
        p.write("pkg/plugins/__init__.py", "");
        p.write("app.py", BY_NAME);
        assert_eq!(reports(&p), expected, "{unresolved}");
        if !unresolved.is_empty() {
            assert_eq!(
                message(&p, "app.py:4"),
                "`<module>` imports `yaml.loader`, or only `yaml` while `app` loads, which may be \
                 a forbidden import of `app-imports`"
            );
            assert_eq!(
                message(&p, "app.py:20"),
                "`plugin` imports a module whose name starts with `pkg.plugins.` by name when it \
                 runs, which may be a forbidden import of `app-imports`"
            );
            assert_eq!(
                message(&p, "app.py:12"),
                "`mixed` imports `json` or `pkg.db` by name when it runs, which may be a \
                 forbidden import of `app-imports`"
            );
        }
    }
}

const BY_TABLE: &str = r#"import importlib
from types import MappingProxyType
from typing import Final, Literal, TypeAlias

_PLUGINS: Final = {"a": "pkg.plugins.a", "b": "pkg.plugins.b"}
_RELATIVE = {"a": ".plugins.a", "b": ".plugins.b"}
_PROXY = MappingProxyType({"a": "pkg.plugins.a"})
_BY_MODULE = {"pkg.plugins.a": "A", "pkg.plugins.b": "B"}
_NAMES = ("pkg.plugins.a", "pkg.plugins.b")
_MIXED = {"a": "pkg.plugins.a", "secret": "pkg._private"}
_SECRETS = {"s": "pkg._private"}
Kind = Literal["pkg.plugins.a", "pkg.plugins.b"]
Declared: TypeAlias = Literal["pkg.plugins.a"]


def constant_key() -> object:
    return importlib.import_module(_PLUGINS["a"])


def any_key(kind: str) -> object:
    return importlib.import_module(_PLUGINS[kind])


def relative(kind: str) -> object:
    return importlib.import_module(_RELATIVE[kind], __package__)


def got(kind: str) -> object:
    return importlib.import_module(_PLUGINS.get(kind))


def got_default(kind: str) -> object:
    return importlib.import_module(_PLUGINS.get(kind, "pkg.plugins.a"))


def proxy(kind: str) -> object:
    return importlib.import_module(_PROXY[kind])


def aliased(kind: str) -> object:
    table = _PLUGINS
    return importlib.import_module(table[kind])


def every_value() -> None:
    for name in _PLUGINS.values():
        importlib.import_module(name)


def every_key() -> None:
    for name in _BY_MODULE:
        importlib.import_module(name)


def every_listed_key() -> None:
    for name in _BY_MODULE.keys():
        importlib.import_module(name)


def tuple_item(i: int) -> object:
    return importlib.import_module(_NAMES[i])


def literal(name: Literal["pkg.plugins.a", "pkg.plugins.b"]) -> object:
    return importlib.import_module(name)


def literal_alias(name: Kind) -> object:
    return importlib.import_module(name)


def declared_alias(name: Declared) -> object:
    return importlib.import_module(name)


def forbidden_table(kind: str) -> object:
    return importlib.import_module(_SECRETS[kind])


def mixed_table(kind: str) -> object:
    return importlib.import_module(_MIXED[kind])


def plain(name: str) -> object:
    return importlib.import_module(name)


def default_from_caller(kind: str, name: str) -> object:
    return importlib.import_module(_PLUGINS.get(kind, name))


def from_input() -> object:
    return importlib.import_module(input())


def optional(name: Literal["pkg.plugins.a"] | None) -> object:
    return importlib.import_module(name)


def got_starred(*args: str) -> object:
    return importlib.import_module(_PLUGINS.get(*args))


def got_item_default(kind: str) -> object:
    return importlib.import_module(_PLUGINS.get(kind, _PLUGINS["a"]))


def default_from_input(kind: str) -> object:
    return importlib.import_module(_PLUGINS.get(kind, input()))


def missing_module(error: ImportError) -> object:
    return importlib.import_module(error.name)


def every_name() -> None:
    for name in _NAMES:
        importlib.import_module(name)


_MORE = {**_PLUGINS, "c": "pkg.plugins.b"}


def spread(kind: str) -> object:
    return importlib.import_module(_MORE[kind])
"#;

/// The module a table loader reads, bound once to a dict of module names (`TABLE`), whose
/// changes the other files of the project may make.
const TABLE_LOADER: &str = r#"import importlib

_T = {"a": "pkg.plugins.a"}
CHANGE


def load(kind: str) -> object:
    return importlib.import_module(_T[kind])
"#;

/// A by-name import of an item of the module's table of module names, or of a parameter whose
/// `Literal` annotation lists them, imports one of those modules. The name stays open where the
/// table may change (in the module, through a class attribute bound to it, in another module,
/// rebound), where a caller passes any text, also as the default of `.get`, and for a table
/// spreading another (`{**_PLUGINS, ...}`). A class attribute holding a copy of the table leaves
/// it fixed.
#[test]
fn a_by_name_import_from_a_constant_table_or_a_literal_parameter_names_its_modules() {
    let contract = r#"
[[tool.heki.import-boundaries]]
name = "no-private"
importers = ["pkg.*"]
forbid-imports = ["pkg._private"]
unresolved = "report"
"#;
    let p = project("imp_by_table", contract);
    p.write("pkg/__init__.py", "");
    p.write("pkg/_private.py", "");
    p.write("pkg/plugins/__init__.py", "");
    p.write("pkg/plugins/a.py", "");
    p.write("pkg/plugins/b.py", "");
    p.write("pkg/app.py", BY_TABLE);
    let loader = |change: &str| TABLE_LOADER.replace("CHANGE\n", change);
    p.write(
        "pkg/changed.py",
        &loader("\n\ndef add() -> None:\n    _T[\"b\"] = \"pkg._private\"\n"),
    );
    p.write(
        "pkg/global_store.py",
        &loader("\n\ndef swap() -> None:\n    global _T\n    _T = {\"a\": \"pkg._private\"}\n"),
    );
    p.write(
        "pkg/class_attribute.py",
        &loader(
            "\n\nclass Registry:\n    loaders = _T\n\n    def register(self, kind: str, module: str) -> None:\n        self.loaders[kind] = module\n",
        ),
    );
    p.write(
        "pkg/class_copy.py",
        &loader("\n\nclass Registry:\n    loaders = {**_T}\n    names = _T.copy()\n"),
    );
    p.write(
        "pkg/class_keys.py",
        "import importlib\n\n_T = {\"pkg.plugins.a\": \"A\"}\n\n\nclass Registry:\n    loaders = _T\n\n    def register(self, module: str) -> None:\n        self.loaders[module] = \"B\"\n\n\ndef load_all() -> None:\n    for name in _T:\n        importlib.import_module(name)\n",
    );
    p.write(
        "pkg/class_same_name.py",
        &loader(
            "\n\nclass Registry:\n    _T = _T\n\n    def register(self, kind: str, module: str) -> None:\n        self._T[kind] = module\n",
        ),
    );
    p.write(
        "pkg/class_body.py",
        &loader("\n\nclass Holder:\n    _T = {\"a\": \"pkg._private\"}\n"),
    );
    p.write("pkg/rebound.py", &loader(""));
    p.write("pkg/stored.py", &loader(""));
    p.write(
        "pkg/other.py",
        "import pkg.rebound\nimport pkg.stored\n\n\ndef run() -> None:\n    pkg.rebound._T = {\"a\": \"pkg._private\"}\n    pkg.stored._T[\"a\"] = \"pkg._private\"\n",
    );
    assert_eq!(
        reports(&p),
        [
            "pkg/app.py:77 IMP201 forbidden_table pkg._private",
            "pkg/app.py:81 IMP202 mixed_table pkg._private|pkg.plugins.a",
            "pkg/app.py:85 IMP202 plain *",
            "pkg/app.py:89 IMP202 default_from_caller *",
            "pkg/app.py:93 IMP202 from_input *",
            "pkg/app.py:97 IMP202 optional *",
            "pkg/app.py:101 IMP202 got_starred *",
            "pkg/app.py:109 IMP202 default_from_input *",
            "pkg/app.py:113 IMP202 missing_module *",
            "pkg/app.py:125 IMP202 spread *",
            "pkg/changed.py:11 IMP202 load *",
            "pkg/class_attribute.py:14 IMP202 load *",
            "pkg/class_keys.py:15 IMP202 load_all *",
            "pkg/class_same_name.py:14 IMP202 load *",
            "pkg/global_store.py:12 IMP202 load *",
            "pkg/rebound.py:7 IMP202 load *",
            "pkg/stored.py:7 IMP202 load *",
        ]
    );
}

/// An allowed list that covers every module under the head of a by-name import leaves it
/// unreported, and one that does not reports it as open.
#[test]
fn a_head_is_open_unless_the_allow_imports_cover_it() {
    let contract = |allowed: &str| {
        format!(
            "[[tool.heki.import-boundaries]]\nname = \"plugins\"\nimporters = [\"app\"]\nallow-imports = [{allowed}]\nunresolved = \"report\"\n"
        )
    };
    for (allowed, expected) in [
        (r#""<stdlib>", "pkg.plugins.*""#, vec![]),
        (r#""<stdlib>", "pkg.*""#, vec![]),
        (
            r#""<stdlib>", "pkg.plugins.a""#,
            vec!["app.py:5 IMP202 plugin pkg.plugins.*"],
        ),
        (
            r#""<stdlib>", "<project>""#,
            vec!["app.py:5 IMP202 plugin pkg.plugins.*"],
        ),
    ] {
        let p = project("imp_head", &contract(allowed));
        p.write("pkg/__init__.py", "");
        p.write("pkg/plugins/__init__.py", "");
        p.write(
            "app.py",
            "import importlib\n\n\ndef plugin(name: str) -> object:\n    return importlib.import_module(f\"pkg.plugins.{name}\")\n",
        );
        assert_eq!(reports(&p), expected, "{allowed}");
    }
}

/// A forbidden list none of whose patterns can match under a head leaves the by-name import
/// unreported: a literal outside the head, a glob whose literal start leaves it, a name of a
/// module (a by-name import takes no name).
#[test]
fn a_head_no_forbidden_pattern_can_match_is_no_report() {
    for (forbidden, reported) in [
        (r#""pkg.db""#, false),
        (r#""pkg.plugins""#, false),
        (r#""pkg.plugins.alpha""#, true),
        (r#""pkg.db.Session""#, false),
        (r#""pkg.db.*""#, false),
        (r#""pkg.*""#, true),
        (r#""<project>""#, true),
    ] {
        let p = project(
            "imp_head_forbidden",
            &format!(
                "[[tool.heki.import-boundaries]]\nname = \"plugins\"\nimporters = [\"app\"]\nforbid-imports = [{forbidden}]\nunresolved = \"report\"\n"
            ),
        );
        p.write("pkg/__init__.py", "");
        p.write("pkg/db.py", "class Session:\n    pass\n");
        p.write("pkg/plugins/__init__.py", "");
        p.write(
            "app.py",
            "import importlib\n\n\ndef plugin(name: str) -> object:\n    return importlib.import_module(f\"pkg.plugins.{name}\")\n",
        );
        let expected: Vec<&str> = if reported {
            vec!["app.py:5 IMP202 plugin pkg.plugins.*"]
        } else {
            vec![]
        };
        assert_eq!(reports(&p), expected, "{forbidden}");
    }
}

/// A by-name import of a module heki cannot name breaks no forbidden list of names only, as it
/// takes no name: it is open only where the rest of the contract may break, a module of
/// `relative-imports` written in full.
#[test]
fn an_unknown_by_name_import_breaks_no_list_of_names() {
    for (relative, expected) in [
        ("", vec![]),
        (
            "relative-imports = [\"pkg.db\"]\n",
            vec!["app.py:5 IMP202 named *"],
        ),
    ] {
        let p = project(
            "imp_unknown_names_only",
            &format!(
                "[[tool.heki.import-boundaries]]\nname = \"names\"\nimporters = [\"app\"]\nforbid-imports = [\"pkg.db.Session\"]\n{relative}unresolved = \"report\"\n"
            ),
        );
        p.write("pkg/__init__.py", "");
        p.write("pkg/db.py", "class Session:\n    pass\n");
        p.write(
            "app.py",
            "import importlib\n\n\ndef named(name: str) -> object:\n    return importlib.import_module(name)\n",
        );
        assert_eq!(reports(&p), expected, "{relative}");
    }
}

const CLI: &str = r#"import pkg.models.base


def run() -> None:
    import pkg.helpers
"#;

/// `reach = "import-time"`: what loading the importer loads while it loads, through the parent
/// `__init__` files of what it imports, each reached module once with a shortest chain; an
/// import inside a function runs later. `reach = "all"` follows every import that runs.
#[test]
fn reach_follows_the_chains_of_imports() {
    let contract = |reach: &str| {
        format!(
            "[[tool.heki.import-boundaries]]\nname = \"startup\"\nimporters = [\"pkg.cli\"]\nforbid-imports = [\"torch\", \"pkg.heavy\"]\nreach = \"{reach}\"\n"
        )
    };
    let write = |p: &Project| {
        p.write("pkg/__init__.py", "");
        p.write("pkg/cli.py", CLI);
        p.write("pkg/models/__init__.py", "import torch.nn\n");
        p.write("pkg/models/base.py", "import pkg.heavy\n");
        p.write("pkg/heavy.py", "");
        p.write("pkg/helpers.py", "from pkg import heavy\n");
    };
    let p = project("imp_reach", &contract("import-time"));
    write(&p);
    assert_eq!(
        reports(&p),
        [
            "pkg/cli.py:1 IMP201 <module> pkg.heavy",
            "pkg/cli.py:1 IMP201 <module> torch",
        ]
    );
    let torch = (diagnostics(&p).into_iter())
        .find(|d| d["target"] == "torch")
        .unwrap();
    assert_eq!(
        torch["message"],
        "`<module>` imports `pkg.models.base` while `pkg.cli` loads, and `torch` through it, a \
         forbidden import of `startup`"
    );
    let steps: Vec<String> = (torch["related"].as_array().unwrap().iter())
        .map(|r| {
            format!(
                "{}:{} {}",
                r["path"].as_str().unwrap(),
                r["line"],
                r["message"].as_str().unwrap()
            )
        })
        .collect();
    assert_eq!(
        steps,
        [
            "pkg/models/__init__.py:1 `pkg.models` imports `torch.nn` while it loads, which loads its package `torch` first"
        ]
    );
    let p = project("imp_reach_all", &contract("all"));
    write(&p);
    assert_eq!(
        reports(&p),
        [
            "pkg/cli.py:1 IMP201 <module> pkg.heavy",
            "pkg/cli.py:1 IMP201 <module> torch",
        ]
    );
    // Without the module-level chain, the function's import leads to `pkg.heavy`.
    p.write("pkg/models/base.py", "");
    assert_eq!(
        reports(&p),
        [
            "pkg/cli.py:1 IMP201 <module> torch",
            "pkg/cli.py:5 IMP201 run pkg.heavy",
        ]
    );
    assert_eq!(
        related(&p, "pkg/cli.py:5"),
        ["pkg/helpers.py:1 `pkg.helpers` imports `pkg.heavy` while it loads"]
    );
}

/// A walk takes no step an import pair of `exclude` accepts, judges the open sites it reaches,
/// and never reports the packages holding the importer, which load before it.
#[test]
fn reach_skips_accepted_imports_and_reports_open_sites_on_the_way() {
    let p = project(
        "imp_reach_open",
        r#"
[[tool.heki.import-boundaries]]
name = "startup"
importers = ["pkg.cli"]
forbid-imports = ["pkg", "pkg.heavy", "pkg.plugins.*", "yaml.loader"]
exclude = [{ importer = "pkg.lazy", imported = "pkg.heavy" }]
reach = "all"
unresolved = "report"
"#,
    );
    p.write("pkg/__init__.py", "");
    p.write("pkg/plugins/__init__.py", "");
    p.write("pkg/heavy.py", "");
    p.write("pkg/lazy.py", "import pkg.heavy\n");
    p.write(
        "pkg/loader.py",
        "import importlib\n\n\ndef load(name: str) -> object:\n    return importlib.import_module(f\"pkg.plugins.{name}\")\n",
    );
    p.write(
        "pkg/tools.py",
        "import importlib\nfrom yaml import dump\nfrom yaml import loader\n\n\ndef pick(flag: bool) -> object:\n    return importlib.import_module(\"pkg.heavy\" if flag else \"json\")\n\n\ndef both(flag: bool) -> object:\n    return importlib.import_module(\"pkg.heavy\" if flag else \"pkg\")\n",
    );
    p.write(
        "pkg/cli.py",
        "import pkg.lazy\nimport pkg.loader\nimport importlib\nimport pkg.tools\n\n\ndef own(name: str) -> object:\n    return importlib.import_module(name)\n",
    );
    assert_eq!(
        reports(&p),
        [
            "pkg/cli.py:2 IMP202 <module> pkg.plugins.*",
            "pkg/cli.py:4 IMP201 <module> pkg|pkg.heavy",
            "pkg/cli.py:4 IMP202 <module> json|pkg.heavy",
            "pkg/cli.py:4 IMP202 <module> yaml.loader",
            "pkg/cli.py:8 IMP202 own *",
        ]
    );
    assert_eq!(
        message(&p, "pkg/cli.py:2"),
        "`<module>` imports `pkg.loader` while `pkg.cli` loads, and through it a module whose \
         name starts with `pkg.plugins.`, which may be a forbidden import of `startup`"
    );
    assert_eq!(
        related(&p, "pkg/cli.py:2"),
        [
            "pkg/loader.py:5 `pkg.loader` imports a module whose name starts with `pkg.plugins.` by name in `load`"
        ]
    );
}

/// A walk enters no package holding its importer, also where a chain from another module leads
/// back into one: the importer in that package reaches nothing through it, and an importer in
/// another package is reported with the chain.
#[test]
fn reach_enters_no_package_of_the_importer_on_a_chain_back_into_it() {
    let p = project(
        "imp_reach_back_into_package",
        r#"
[[tool.heki.import-boundaries]]
name = "no-json"
importers = ["pkg.a.x", "pkg.b.y"]
forbid-imports = ["json"]
reach = "all"
"#,
    );
    p.write("pkg/__init__.py", "");
    p.write("pkg/a/__init__.py", "import json\n");
    p.write("pkg/a/x.py", "import pkg.mid\n");
    p.write("pkg/b/__init__.py", "");
    p.write("pkg/b/y.py", "import pkg.mid\n");
    p.write("pkg/mid.py", "import pkg.a\n");
    assert_eq!(reports(&p), ["pkg/b/y.py:1 IMP201 <module> json"]);
    assert_eq!(
        related(&p, "pkg/b/y.py:1"),
        [
            "pkg/mid.py:1 `pkg.mid` imports `pkg.a` while it loads",
            "pkg/a/__init__.py:1 `pkg.a` imports `json` while it loads"
        ]
    );
}

/// A walk enters no package holding its importer, also where the contract forbids that package:
/// the importer in it is not reported for it, and an importer elsewhere reaching it is.
#[test]
fn reach_reports_no_forbidden_package_holding_the_importer() {
    let p = project(
        "imp_reach_forbidden_own_package",
        r#"
[[tool.heki.import-boundaries]]
name = "no-legacy"
importers = ["pkg.legacy.x", "pkg.y"]
forbid-imports = ["pkg.legacy"]
reach = "all"
"#,
    );
    p.write("pkg/__init__.py", "");
    p.write("pkg/legacy/__init__.py", "");
    p.write("pkg/legacy/x.py", "import pkg.mid\n");
    p.write("pkg/y.py", "import pkg.mid\n");
    p.write("pkg/mid.py", "import pkg.legacy\n");
    assert_eq!(reports(&p), ["pkg/y.py:1 IMP201 <module> pkg.legacy"]);
}

/// The chain of imports `c.m0`, `c.m1`, and so on, `modules` long, the last importing `json`, under
/// the `import-boundaries` contract `contract` over every module of `c`: each report holds the
/// rest of the chain.
fn import_chain_under(name: &str, modules: usize, contract: &str) -> Project {
    let p = project(name, contract);
    p.write("c/__init__.py", "");
    for i in 0..modules {
        let next = if i + 1 < modules {
            format!("import c.m{}\n", i + 1)
        } else {
            "import json\n".to_owned()
        };
        p.write(&format!("c/m{i}.py"), &next);
    }
    p
}

/// A contract whose walks reach their budget before every importer is judged warns, at the
/// contract, how many importers it judged and how many it left, as these get no report. The
/// warning is written to stderr in every format and is an annotation of the GitHub output.
#[test]
fn a_contract_whose_walks_stop_early_warns() {
    let contract = |name: &str| {
        format!(
            "[[tool.heki.import-boundaries]]\n{name}importers = [\"c.*\"]\nforbid-imports = [\"json\"]\nreach = \"all\"\n"
        )
    };
    // A contract walking no chain of imports gives no such warning.
    let direct =
        "[[tool.heki.import-boundaries]]\nimporters = [\"c.m0\"]\nforbid-imports = [\"os\"]\n";
    let both = format!("{}\n{direct}", contract("name = \"no-json\"\n"));
    let p = import_chain_under("imp_reach_budget", 400, &both);
    let (code, _, err) = p.check(&["--output-format", "json"]);
    assert_eq!(code, 1, "{err}");
    let warning = "the `import-boundaries` contract `no-json` judged 238 of its 401 importers \
                   before its walks reached their budget: the 163 left (`c.m311`, `c.m312`, \
                   `c.m313`, ...) get no report";
    assert!(err.contains(&format!("warning: {warning}")), "{err}");
    assert_eq!(err.matches("judged").count(), 1, "{err}");
    let (_, out, _) = p.check(&["--output-format", "github"]);
    let annotation = format!("::warning file=pyproject.toml,line=5,col=1,title=heki::{warning}");
    assert!(out.contains(&annotation), "{out}");
    // A notification of the run in SARIF output, which still executed successfully.
    let (_, out, _) = p.check(&["--output-format", "sarif"]);
    let sarif: Value = serde_json::from_str(&out).unwrap();
    let invocation = &sarif["runs"][0]["invocations"][0];
    assert_eq!(invocation["executionSuccessful"], true, "{out}");
    let notice = &invocation["toolExecutionNotifications"][0];
    assert_eq!(notice["level"], "warning", "{out}");
    assert_eq!(notice["message"]["text"], warning, "{out}");
    // A contract without a name is named by its first importer.
    let p = import_chain_under("imp_reach_budget_unnamed", 400, &contract(""));
    let (_, _, err) = p.check(&[]);
    assert!(
        err.contains("warning: the `import-boundaries` contract `c.*` judged"),
        "{err}"
    );
    // A chain the budget covers is judged whole.
    let p = import_chain_under("imp_reach_budget_short", 40, &contract(""));
    let (_, _, err) = p.check(&[]);
    assert!(!err.contains("judged"), "{err}");
}

/// A contract heki cannot read is a configuration error naming the key.
#[test]
fn invalid_contracts_are_configuration_errors() {
    for (contract, expected) in [
        (
            "allow-imports = [\"<django>\"]",
            "unknown group `<django>` in import-boundaries.allow-imports",
        ),
        (
            "exclude = [\"pkg.a -> pkg.b\"]",
            "the arrow shorthand `pkg.a -> pkg.b` is removed: write the pair as a table, `{ importer = \"pkg.a\", imported = \"pkg.b\" }`",
        ),
        (
            "exclude = [{ importer = \"pkg.a\", imported = \" \" }]",
            "invalid pair `{ importer = \"pkg.a\", imported = \" \" }` in import-boundaries.exclude",
        ),
        (
            "reach = \"far\"",
            "unknown `reach` value `far` in import-boundaries `bad`",
        ),
        (
            "type-checking = \"maybe\"",
            "unknown `type-checking` value `maybe` in import-boundaries `bad`",
        ),
        (
            "unresolved = \"yes\"",
            "unknown `unresolved` value `yes` in import-boundaries `bad`",
        ),
        (
            "forbid-imports = [\"pkg.[\"]",
            "invalid glob `pkg.[` in import-boundaries.forbid-imports",
        ),
        (
            "relative-imports = [\"<stdlib>\"]",
            "group `<stdlib>` in import-boundaries.relative-imports: a relative import reaches only \
             the modules of the importer's own top-level package",
        ),
        (
            "relative-imports = [\"<django>\"]",
            "group `<django>` in import-boundaries.relative-imports",
        ),
        (
            "forbid-imports = [\"pkg.a:\"]",
            "invalid name `pkg.a:` in import-boundaries.forbid-imports",
        ),
        (
            "allow-imports = [\"pkg.a:\"]",
            "invalid name `pkg.a:` in import-boundaries.allow-imports",
        ),
        (
            "exclude = [{ importer = \"pkg.a\", imported = \":B\" }]",
            "invalid name `:B` in import-boundaries.exclude",
        ),
        (
            "allow-imports = [\"<private>\"]",
            "group `<private>` in import-boundaries.allow-imports: the group names imports a \
             contract forbids",
        ),
        (
            "relative-imports = [\"<private>\"]",
            "group `<private>` in import-boundaries.relative-imports: a relative import reaches only",
        ),
        (
            "entry-packages = [\"<private>\"]",
            "invalid package `<private>` in import-boundaries.entry-packages (expected a package \
             or a glob of packages, not a group or `module:name`)",
        ),
        (
            "entry-packages = [\"app:Invoice\"]",
            "invalid package `app:Invoice` in import-boundaries.entry-packages",
        ),
        (
            "importers = [\"<project>\"]\nforbid-imports = [\"pkg.db\"]",
            "group `<project>` in import-boundaries.importers: groups are only valid for imported \
             modules",
        ),
        (
            "exclude = [\"<private>\"]\nforbid-imports = [\"pkg.db\"]",
            "group `<private>` in import-boundaries.exclude: groups are only valid for \
             imported modules",
        ),
        (
            "exclude = [{ importer = \"<stdlib>\", imported = \"pkg.db\" }]",
            "group `<stdlib>` in import-boundaries.exclude: groups are only valid for \
             imported modules",
        ),
        (
            "exclude = [{ importer = \"<project>\", imported = \"pkg.db\" }]",
            "group `<project>` in import-boundaries.exclude: groups are only valid for \
             imported modules",
        ),
        (
            "exclude = [{ importer = \"pkg.a\", imported = \" \" }]",
            "invalid pair `{ importer = \"pkg.a\", imported = \" \" }` in \
             import-boundaries.exclude",
        ),
        (
            "exclude = [{ importer = \"pkg.a\", imported = \":B\" }]",
            "invalid name `:B` in import-boundaries.exclude",
        ),
        (
            "exclude = [{ importer = \"pkg.a\", to = \"pkg.b\" }]",
            "unknown key `to` in an import pair table, which takes `importer` and `imported`",
        ),
        (
            "exclude = [{ importer = \"pkg.a\" }]",
            "an import pair table takes both `importer` and `imported`, and this one has no \
             `imported`",
        ),
        (
            "exclude = [1]",
            "expected a module pattern, or a table with `importer` and `imported`",
        ),
        (
            "exclude = [{ importer = \"pkg.a\", imported = 1 }]",
            "`imported` of an import pair table is a module pattern, written as a string",
        ),
    ] {
        let p = project(
            "imp_invalid",
            &format!("[[tool.heki.import-boundaries]]\nname = \"bad\"\n{contract}\n"),
        );
        p.write("app.py", "import json\n");
        let (code, out, err) = p.check(&[]);
        assert_eq!(code, 2, "{contract}: {out}\n{err}");
        assert!(err.contains(expected), "{contract}: {err}");
    }
}

const RUNTIME_A: &str = r#"from . import b


def relative() -> int:
    return b.helper()


def absolute() -> int:
    from pkg._runtime import b as absolute_b

    return absolute_b.helper()
"#;

fn runtime_package(p: &Project) {
    p.write("pkg/__init__.py", "");
    p.write("pkg/_runtime/__init__.py", "");
    p.write("pkg/_runtime/b.py", "def helper() -> int:\n    return 1\n");
    p.write("pkg/_runtime/c.py", "");
}

/// A package copied into other packages under another name, whose modules may import each other
/// only relatively: `relative-imports` lists them once, and an import naming one by its full
/// name is reported, also when `allow-imports` lists it too.
#[test]
fn relative_imports_allow_a_module_only_through_a_relative_import() {
    for allowed in [
        r#""<stdlib>""#,
        r#""<stdlib>", "pkg._runtime", "pkg._runtime.*""#,
    ] {
        let p = project(
            "imp_relative",
            &format!(
                "[[tool.heki.import-boundaries]]\nname = \"runtime-leaf\"\nimporters = [\"pkg._runtime\", \"pkg._runtime.*\"]\nallow-imports = [{allowed}]\nrelative-imports = [\"pkg._runtime\", \"pkg._runtime.*\"]\n"
            ),
        );
        runtime_package(&p);
        p.write("pkg/_runtime/a.py", RUNTIME_A);
        assert_eq!(
            reports(&p),
            ["pkg/_runtime/a.py:9 IMP201 absolute pkg._runtime.b"],
            "{allowed}"
        );
        assert_eq!(
            message(&p, "pkg/_runtime/a.py:9"),
            "`absolute` imports `pkg._runtime.b` when it runs, which `runtime-leaf` allows only \
             through a relative import"
        );
    }
}

const SPELLINGS: &str = r#"import importlib
from typing import TYPE_CHECKING

from . import b
from .b import helper
from .. import shared
import pkg._runtime.b
from pkg import shared as shared_again
lazy from . import c
lazy from pkg._runtime import c as c_again

if TYPE_CHECKING:
    from pkg._runtime import c as checked


def by_name(flag: bool, name: str) -> object:
    importlib.import_module(".b", __package__)
    importlib.import_module(".c" if flag else ".b", __package__)
    importlib.import_module("pkg._runtime.b")
    importlib.import_module(".b", "pkg._runtime")
    __import__("pkg._runtime.c")
    __import__("b", globals(), None, [], 1)
    importlib.import_module(".b" if flag else "pkg._runtime.b", __package__)
    importlib.import_module(".b" if flag else "pkg._runtime.c", __package__)
    importlib.import_module(".b" if flag else "json", __package__)
    importlib.import_module(f"pkg._runtime.{name}")
    return importlib.import_module(f".plugins.{name}", __package__)
"#;

/// What names a module relatively: leading dots, and a relative name anchored at the module's
/// own `__package__` or `__name__`. A full name, a relative name anchored at a package the code
/// spells (also in a module constant), and a by-name import whose names include the full name of the module are reported;
/// with `unresolved = "report"`, so are a by-name import some of whose names break the contract,
/// a head that may name a module of the key, a relative name anchored at a package only known at
/// run time (a name another module gives), and `__import__` with a `level`, whose module heki cannot name. Lazy imports count, and those under `TYPE_CHECKING` only with the key.
#[test]
fn relative_imports_judge_every_spelling_of_an_import() {
    let contract = |keys: &str| {
        format!(
            "[tool.heki]\ntarget-version = \"py315\"\n\n[[tool.heki.import-boundaries]]\nname = \"runtime-leaf\"\nimporters = [\"pkg._runtime\", \"pkg._runtime.*\"]\nallow-imports = [\"<stdlib>\"]\nrelative-imports = [\"pkg\", \"pkg.*\"]\n{keys}\n"
        )
    };
    let exact = [
        "pkg/_runtime/a.py:7 IMP201 <module> pkg._runtime.b",
        "pkg/_runtime/a.py:8 IMP201 <module> pkg.shared",
        "pkg/_runtime/a.py:10 IMP201 <module> pkg._runtime.c",
        "pkg/_runtime/a.py:19 IMP201 by_name pkg._runtime.b",
        "pkg/_runtime/a.py:20 IMP201 by_name pkg._runtime.b",
        "pkg/_runtime/a.py:21 IMP201 by_name pkg._runtime.c",
        "pkg/_runtime/a.py:23 IMP201 by_name pkg._runtime.b",
        "pkg/_runtime/anchored.py:7 IMP201 anchored pkg._runtime.b",
    ];
    let open = [
        "pkg/_runtime/a.py:22 IMP202 by_name *",
        "pkg/_runtime/a.py:24 IMP202 by_name pkg._runtime.b|pkg._runtime.c",
        "pkg/_runtime/a.py:26 IMP202 by_name pkg._runtime.*",
        "pkg/_runtime/dynamic.py:6 IMP202 dynamic *",
    ];
    for (keys, expected) in [
        ("", exact.to_vec()),
        (
            "type-checking = \"report\"\nunresolved = \"report\"",
            [
                exact[..3].to_vec(),
                vec!["pkg/_runtime/a.py:13 IMP201 <module> pkg._runtime.c"],
                exact[3..].to_vec(),
                open.to_vec(),
            ]
            .concat(),
        ),
    ] {
        let p = project("imp_relative_spellings", &contract(keys));
        runtime_package(&p);
        p.write("pkg/shared.py", "");
        p.write(
            "pkg/_runtime/__init__.py",
            "import importlib\n\nimportlib.import_module(\".c\", __name__)\n",
        );
        p.write("pkg/_runtime/a.py", SPELLINGS);
        p.write(
            "pkg/_runtime/anchored.py",
            "import importlib\n\nPACKAGE = \"pkg._runtime\"\n\n\ndef anchored() -> object:\n    return importlib.import_module(\".b\", PACKAGE)\n",
        );
        p.write(
            "pkg/_runtime/dynamic.py",
            "import importlib\nfrom sys import platform as PACKAGE\n\n\ndef dynamic() -> object:\n    return importlib.import_module(\".b\", PACKAGE)\n",
        );
        let mut found = reports(&p);
        found.sort();
        let mut expected = expected;
        expected.sort_unstable();
        assert_eq!(found, expected, "{keys}");
        if !keys.is_empty() {
            assert_eq!(
                message(&p, "pkg/_runtime/a.py:24"),
                "`by_name` imports `pkg._runtime.b` or `pkg._runtime.c` by name when it runs, \
                 which may be a module `runtime-leaf` allows only through a relative import"
            );
            assert_eq!(
                message(&p, "pkg/_runtime/a.py:26"),
                "`by_name` imports a module whose name starts with `pkg._runtime.` by name when \
                 it runs, which may be a module `runtime-leaf` allows only through a relative \
                 import"
            );
        }
    }
}

const COMBINED: &str = "import json\nimport pkg._runtime.b\nimport pkg.other\nfrom . import b\n";

/// `relative-imports` alone allows only the relative imports of its modules; with
/// `forbid-imports`, a relative import of a module both name is allowed and only the forbidden
/// modules are reported besides; an import pair of `exclude` accepts an import by the full name.
#[test]
fn relative_imports_combine_with_the_other_lists() {
    let relative = "relative-imports = [\"pkg._runtime.*\"]";
    for (keys, expected) in [
        (
            relative.to_owned(),
            vec![
                "pkg/_runtime/a.py:1 IMP201 <module> json",
                "pkg/_runtime/a.py:2 IMP201 <module> pkg._runtime.b",
                "pkg/_runtime/a.py:3 IMP201 <module> pkg.other",
            ],
        ),
        (
            format!("{relative}\nforbid-imports = [\"pkg\", \"pkg.*\"]"),
            vec![
                "pkg/_runtime/a.py:2 IMP201 <module> pkg._runtime.b",
                "pkg/_runtime/a.py:3 IMP201 <module> pkg.other",
            ],
        ),
        (
            format!("{relative}\nallow-imports = [\"<stdlib>\", \"pkg.*\"]"),
            vec!["pkg/_runtime/a.py:2 IMP201 <module> pkg._runtime.b"],
        ),
        (
            format!(
                "{relative}\nexclude = [{{ importer = \"pkg._runtime.a\", imported = \"pkg._runtime.b\" }}]"
            ),
            vec![
                "pkg/_runtime/a.py:1 IMP201 <module> json",
                "pkg/_runtime/a.py:3 IMP201 <module> pkg.other",
            ],
        ),
    ] {
        let p = project(
            "imp_relative_lists",
            &format!(
                "[[tool.heki.import-boundaries]]\nname = \"rt\"\nimporters = [\"pkg._runtime.a\"]\n{keys}\n"
            ),
        );
        runtime_package(&p);
        p.write("pkg/other.py", "");
        p.write("pkg/_runtime/a.py", COMBINED);
        assert_eq!(reports(&p), expected, "{keys}");
        if keys == relative {
            assert_eq!(
                message(&p, "pkg/_runtime/a.py:1"),
                "`<module>` imports `json` while `pkg._runtime.a` loads, not among the allowed \
                 imports of `rt`"
            );
        }
    }
}

const REASONS: &str = r#"import importlib


def by_name(flag: bool, name: str) -> object:
    importlib.import_module("pkg._runtime.b" if flag else "torch")
    importlib.import_module("pkg._runtime.b" if flag else f"pkg.x{name}")
    importlib.import_module("pkg._runtime.b" if flag else "pkg.plugins.x")
    return importlib.import_module(f"pkg.{name}")
"#;

/// The alternatives of a by-name import keep their own reasons: a module the contract allows only
/// relatively and one it does not allow however it is named, an alternative heki cannot name,
/// whose package's search path the project replaces, and a head that may name either kind.
#[test]
fn a_by_name_import_keeps_the_reason_of_each_alternative() {
    let p = project(
        "imp_relative_reasons",
        "[[tool.heki.import-boundaries]]\nname = \"rt\"\nimporters = [\"pkg._runtime.a\"]\nallow-imports = [\"<stdlib>\"]\nrelative-imports = [\"pkg._runtime.*\"]\nunresolved = \"report\"\n",
    );
    runtime_package(&p);
    p.write("pkg/plugins/__init__.py", "__path__ = [\"/opt/plugins\"]\n");
    p.write("pkg/plugins/x.py", "");
    p.write("pkg/_runtime/a.py", REASONS);
    assert_eq!(
        reports(&p),
        [
            "pkg/_runtime/a.py:5 IMP201 by_name pkg._runtime.b|torch",
            "pkg/_runtime/a.py:6 IMP202 by_name pkg._runtime.b|pkg.x*",
            "pkg/_runtime/a.py:7 IMP202 by_name pkg._runtime.b|*",
            "pkg/_runtime/a.py:8 IMP202 by_name pkg.*",
        ]
    );
    assert_eq!(
        message(&p, "pkg/_runtime/a.py:5"),
        "`by_name` imports `pkg._runtime.b` by name when it runs, which `rt` allows only through \
         a relative import, or `torch`, not among the allowed imports of `rt`"
    );
    let either = "which may be a module `rt` allows only through a relative import, or which may \
                  be outside the allowed imports of `rt`";
    assert_eq!(
        message(&p, "pkg/_runtime/a.py:6"),
        format!("`by_name` imports `pkg._runtime.b` or `pkg.x*` by name when it runs, {either}")
    );
    assert_eq!(
        message(&p, "pkg/_runtime/a.py:8"),
        format!(
            "`by_name` imports a module whose name starts with `pkg.` by name when it runs, \
             {either}"
        )
    );
}

/// A relative import reaches only the importer's own top-level package: an importer outside the
/// package of a module the key names cannot import it without a report.
#[test]
fn an_importer_outside_the_package_cannot_import_its_modules() {
    let p = project(
        "imp_relative_outside",
        "[[tool.heki.import-boundaries]]\nname = \"rt\"\nimporters = [\"app\"]\nallow-imports = [\"<stdlib>\"]\nrelative-imports = [\"pkg._runtime.*\"]\n",
    );
    runtime_package(&p);
    p.write("app.py", "import json\nfrom pkg._runtime import b\n");
    assert_eq!(reports(&p), ["app.py:2 IMP201 <module> pkg._runtime.b"]);
}

const REACH_A: &str = r#"from . import b
import pkg._runtime.c


def later() -> None:
    import pkg._runtime.b
"#;

/// With `reach`, how an import names its module is judged at the importer's own imports that the
/// contract counts; a module of the key that a chain reaches is allowed, however the modules on
/// the chain import it.
#[test]
fn reach_judges_how_only_the_importer_names_its_imports() {
    for (reach, expected) in [
        (
            "import-time",
            vec![
                "pkg/_runtime/a.py:1 IMP201 <module> torch",
                "pkg/_runtime/a.py:2 IMP201 <module> pkg._runtime.c",
            ],
        ),
        (
            "all",
            vec![
                "pkg/_runtime/a.py:1 IMP201 <module> torch",
                "pkg/_runtime/a.py:2 IMP201 <module> pkg._runtime.c",
                "pkg/_runtime/a.py:6 IMP201 later pkg._runtime.b",
            ],
        ),
    ] {
        let p = project(
            "imp_relative_reach",
            &format!(
                "[[tool.heki.import-boundaries]]\nname = \"rt\"\nimporters = [\"pkg._runtime.a\"]\nforbid-imports = [\"torch\"]\nrelative-imports = [\"pkg._runtime.*\"]\nreach = \"{reach}\"\n"
            ),
        );
        runtime_package(&p);
        p.write("pkg/_runtime/b.py", "import pkg._runtime.c\nimport torch\n");
        p.write("pkg/_runtime/a.py", REACH_A);
        assert_eq!(reports(&p), expected, "{reach}");
        assert_eq!(
            message(&p, "pkg/_runtime/a.py:2"),
            "`<module>` imports `pkg._runtime.c` while `pkg._runtime.a` loads, which `rt` allows \
             only through a relative import"
        );
    }
}

const NAMES_CONTRACT: &str = r#"
[[tool.heki.import-boundaries]]
name = "ref-not-model"
importers = ["app.ref.*"]
forbid-imports = ["app.model.*"]
"#;

/// A project whose reference layer imports names of a model module, the second one `second`.
fn names_project(dir: &str, contract: &str, second: &str) -> Project {
    let p = project(dir, contract);
    p.write("app/__init__.py", "");
    p.write("app/ref/__init__.py", "");
    p.write("app/model/__init__.py", "");
    p.write(
        "app/model/names.py",
        "class A:\n    pass\n\n\nclass B:\n    pass\n\n\nclass C:\n    pass\n",
    );
    p.write("app/model/other.py", "class D:\n    pass\n");
    p.write(
        "app/ref/use.py",
        &format!("def f():\n    from app.model.names import A, {second}\n    return A, {second}\n"),
    );
    p
}

/// `heki check --select IMP201 --baseline b.toml <args>`: exit code and stderr.
fn ratchet(p: &Project, args: &[&str]) -> (i32, String) {
    let mut all = vec!["--select", "IMP201", "--baseline", "b.toml"];
    all.extend_from_slice(args);
    let (code, _, err) = p.check(&all);
    (code, err)
}

/// `from m import n` of a name of `m` is a report of `m.n`, and a submodule stays its module.
#[test]
fn a_from_import_of_a_name_reports_the_module_and_the_name() {
    let p = names_project("imp_names_report", NAMES_CONTRACT, "B");
    p.write(
        "app/ref/more.py",
        "from app.model import names, other\nfrom app.model.other import D\n",
    );
    assert_eq!(
        reports(&p),
        [
            "app/ref/more.py:1 IMP201 <module> app.model.names",
            "app/ref/more.py:1 IMP201 <module> app.model.other",
            "app/ref/more.py:2 IMP201 <module> app.model.other.D",
            "app/ref/use.py:2 IMP201 f app.model.names.A",
            "app/ref/use.py:2 IMP201 f app.model.names.B",
        ]
    );
}

/// A baseline entry holds the name: another name of the module is a new report, and an entry of
/// the module, as older baselines wrote it, keeps covering the names of its module until
/// `--update-baseline` rewrites it per name.
#[test]
fn a_baseline_entry_of_an_import_holds_the_name() {
    let p = names_project("imp_names_baseline", NAMES_CONTRACT, "B");
    let (code, err) = ratchet(&p, &["--update-baseline"]);
    assert_eq!(code, 0, "{err}");
    let recorded = p.read("b.toml");
    for name in ["A", "B"] {
        assert!(
            recorded.contains(&format!(
                "target = \"app.model.names.{name}\", contracts = [\"ref-not-model\"] }}"
            )),
            "{recorded}"
        );
    }
    assert_eq!(ratchet(&p, &[]).0, 0);
    // Another name of the same module is a new report.
    p.write(
        "app/ref/use.py",
        "def f():\n    from app.model.names import A, C\n    return A, C\n",
    );
    let (code, err) = ratchet(&p, &[]);
    assert_eq!(code, 1, "{err}");
    assert!(err.contains("IMP201 `app.model.names.C`"), "{err}");

    // The entry older baselines wrote covers the names of its module.
    let legacy = "version = 3\n\n[[entries]]\npath = \"app/ref/use.py\"\nqualname = \"f\"\nrule_code = \"IMP201\"\ntarget = \"app.model.names\"\ncount = 2\n";
    p.write("b.toml", legacy);
    let (code, err) = ratchet(&p, &[]);
    assert_eq!(code, 0, "{err}");
    assert!(!err.contains("note"), "{err}");
    // A third site of the module is more than it allows.
    p.write(
        "app/ref/use.py",
        "def f():\n    from app.model.names import A, B, C\n    return A, B, C\n",
    );
    let (code, err) = ratchet(&p, &[]);
    assert_eq!(code, 1, "{err}");
    assert!(err.contains("IMP201 `app.model.names`"), "{err}");
    // Fewer sites than it allows: it can shrink, and `--update-baseline` rewrites it per name.
    p.write(
        "app/ref/use.py",
        "def f():\n    from app.model.names import A\n    return A\n",
    );
    let (code, err) = ratchet(&p, &[]);
    assert_eq!(code, 0, "{err}");
    assert!(
        err.contains(
            "note: baseline entry app/ref/use.py::f IMP201 `app.model.names` can shrink 2 -> 1"
        ),
        "{err}"
    );
    let (code, err) = ratchet(&p, &["--update-baseline"]);
    assert_eq!(code, 0, "{err}");
    let rewritten = p.read("b.toml");
    assert!(
        rewritten.contains("target = \"app.model.names.A\""),
        "{rewritten}"
    );
    assert!(
        !rewritten.contains("target = \"app.model.names\"\n"),
        "{rewritten}"
    );
}

/// `--update-baseline` writes the entry of a module per name, each in the group of the module's
/// entry: the reason stays, and required reasons still pass.
#[test]
fn a_baseline_entry_of_an_import_keeps_its_group_when_written_per_name() {
    let contract = format!("[tool.heki.lint]\nbaseline-reasons = \"required\"\n{NAMES_CONTRACT}");
    let p = names_project("imp_names_baseline_group", &contract, "B");
    let group = "\n[[groups]]\nname = \"legacy\"\nreason = \"Predates the boundary.\"\n";
    let entry = |target: &str, count: u32| {
        format!(
            "\n[[entries]]\npath = \"app/ref/use.py\"\nqualname = \"f\"\nrule_code = \"IMP201\"\ntarget = \"{target}\"\ncount = {count}\ngroup = \"legacy\"\n"
        )
    };
    p.write(
        "b.toml",
        &format!("version = 4\n{group}{}", entry("app.model.names", 2)),
    );
    let (code, err) = ratchet(&p, &[]);
    assert_eq!(code, 0, "{err}");
    let (code, err) = ratchet(&p, &["--update-baseline"]);
    assert_eq!(code, 0, "{err}");
    assert_eq!(
        p.read("b.toml"),
        format!(
            "# heki Ratchet baseline: counts may only shrink (`heki check --update-baseline`).\nversion = 4\n{group}{}{}",
            entry("app.model.names.A", 1),
            entry("app.model.names.B", 1)
        )
    );
    let (code, err) = ratchet(&p, &[]);
    assert_eq!(code, 0, "{err}");
    assert!(!err.contains("in no group"), "{err}");
}

/// `allow-imports` and the imported side of an import pair name one name of a module
/// (`module:name`): the import takes that name, and another name of the module is a report.
#[test]
fn a_name_of_a_module_is_allowed_or_ignored_by_itself() {
    for (key, expected) in [
        (
            "allow-imports = [\"app.model.names.A\"]",
            vec![
                "app/ref/use.py:2 IMP201 f app.model.names.B",
                "app/ref/more.py:1 IMP201 <module> app.model.names",
            ],
        ),
        (
            "allow-imports = [\"app.model.A\", \"app.model.*.A\", \"app.model.names.B\"]",
            vec!["app/ref/more.py:1 IMP201 <module> app.model.names"],
        ),
        (
            "exclude = [{ importer = \"app.ref.use\", imported = \"app.model.names.A\" }]",
            vec![
                "app/ref/use.py:2 IMP201 f app.model.names.B",
                "app/ref/more.py:1 IMP201 <module> app.model.names",
            ],
        ),
        (
            "allow-imports = [\"app.model.names.[AB]\"]\nforbid-imports = [\"app.model.*\"]",
            vec!["app/ref/more.py:1 IMP201 <module> app.model.names"],
        ),
    ] {
        let p = names_project(
            "imp_names_allowed",
            &format!(
                "[[tool.heki.import-boundaries]]\nname = \"ref-not-model\"\nimporters = [\"app.ref.*\"]\n{key}\n{}",
                "forbid-imports = [\"app.model.*\"]\n"
                    .repeat(usize::from(!key.contains("forbid-imports")))
            ),
            "B",
        );
        p.write("app/ref/more.py", "from app.model import names\n");
        let mut found = reports(&p);
        found.sort();
        let mut expected: Vec<&str> = expected;
        expected.sort_unstable();
        assert_eq!(found, expected, "{key}");
    }
}

/// An external package the import takes a name of, or a submodule, is allowed by the name too;
/// another name of it is open (`IMP202`), as before.
#[test]
fn a_name_of_an_external_package_is_allowed_by_itself() {
    let p = project(
        "imp_names_external",
        "[[tool.heki.import-boundaries]]\nname = \"few\"\nimporters = [\"app\"]\nallow-imports = [\"yaml.safe_load\", \"<stdlib>\"]\nunresolved = \"report\"\n",
    );
    p.write(
        "app.py",
        "from yaml import safe_load\nfrom yaml import load\nimport json\n",
    );
    assert_eq!(reports(&p), ["app.py:2 IMP201 <module> yaml.load"]);
}

/// A chain of imports that `reach` follows is not followed through an import allowed by a name.
#[test]
fn reach_does_not_follow_an_import_allowed_by_a_name() {
    let p = project(
        "imp_names_reach",
        "[[tool.heki.import-boundaries]]\nname = \"reach\"\nimporters = [\"app.ref.use\"]\nforbid-imports = [\"app.model.other\"]\nallow-imports = [\"app.model.names.A\"]\nreach = \"all\"\n",
    );
    p.write("app/__init__.py", "");
    p.write("app/ref/__init__.py", "");
    p.write("app/model/__init__.py", "");
    p.write(
        "app/model/names.py",
        "from app.model import other\n\n\nclass A:\n    pass\n",
    );
    p.write("app/model/other.py", "");
    p.write("app/ref/use.py", "from app.model.names import A\n");
    assert_eq!(reports(&p), Vec::<String>::new());
    p.write(
        "app/ref/use.py",
        "from app.model.names import A\nfrom app.model import names\n",
    );
    assert_eq!(
        reports(&p),
        ["app/ref/use.py:2 IMP201 <module> app.model.other"]
    );
}

/// A project whose `pkg.use` imports a private name of a parser module, a public name, and a
/// public submodule.
fn parser_project(dir: &str, contract: &str) -> Project {
    let p = project(dir, contract);
    p.write("pkg/__init__.py", "");
    p.write("pkg/parser/__init__.py", "");
    p.write("pkg/parser/jsonschema.py", "X = 1\n");
    p.write(
        "pkg/parser/base.py",
        "class Parser:\n    pass\n\n\ndef _helper():\n    return 1\n",
    );
    p.write(
        "pkg/use.py",
        "from pkg.parser import jsonschema\nfrom pkg.parser.base import Parser\nfrom pkg.parser.base import _helper\n",
    );
    p
}

/// `forbid-imports` takes `module:name` with a glob in either part: only the import of a
/// matching name of a matching module is reported, not the module's public names or submodules.
#[test]
fn a_forbidden_import_names_a_module_and_a_name_of_it() {
    for forbidden in [
        "[\"pkg.parser._*\", \"pkg.parser.*._*\"]",
        "[\"pkg.parser._helper\", \"pkg.parser.*._helper\"]",
        "[\"pkg.[_]*\", \"pkg.*.[_]*\"]",
    ] {
        let p = parser_project(
            "imp_forbidden_name",
            &format!(
                "[[tool.heki.import-boundaries]]\nname = \"private\"\nimporters = [\"pkg.use\"]\nforbid-imports = {forbidden}\n"
            ),
        );
        assert_eq!(
            reports(&p),
            ["pkg/use.py:3 IMP201 <module> pkg.parser.base._helper"],
            "{forbidden}"
        );
    }
}

/// A module the contract allows whole, an import pair of `exclude`, and a name allowed by itself
/// carve out of a forbidden name. A glob names the modules it matches too, so a by-name import
/// of a module heki cannot name may break it under `unresolved = "report"`, carved out or not.
#[test]
fn a_forbidden_name_is_carved_out_like_a_forbidden_module() {
    let contract = |extra: &str| {
        format!(
            "[[tool.heki.import-boundaries]]\nname = \"private\"\nimporters = [\"pkg.use\"]\nforbid-imports = [\"pkg.parser._*\", \"pkg.parser.*._*\"]\nunresolved = \"report\"\n{extra}"
        )
    };
    let by_name = [
        "pkg/use.py:6 IMP202 f *",
        "pkg/use.py:14 IMP202 h pkg.parser.*",
    ];
    let mut kept = vec!["pkg/use.py:2 IMP201 <module> pkg.parser.base._helper"];
    kept.extend(by_name);
    for (extra, expected) in [
        ("", kept),
        ("allow-imports = [\"pkg.parser.base\"]\n", by_name.to_vec()),
        (
            "allow-imports = [\"pkg.parser.base._helper\"]\n",
            by_name.to_vec(),
        ),
        (
            "exclude = [{ importer = \"pkg.use\", imported = \"pkg.parser.base._*\" }]\n",
            by_name.to_vec(),
        ),
    ] {
        let p = parser_project("imp_forbidden_name_carved", &contract(extra));
        p.write(
            "pkg/use.py",
            "import importlib\nfrom pkg.parser.base import _helper\n\n\ndef f(name):\n    return importlib.import_module(name)\n\n\ndef g():\n    return importlib.import_module(\"pkg.parser.base\")\n\n\ndef h(name):\n    return importlib.import_module(\"pkg.parser.\" + name)\n",
        );
        assert_eq!(reports(&p), expected, "{extra}");
    }
}

/// `from package import name` imports the submodule `package.name` or a name `package` binds,
/// and a dotted entry names either: exact where heki knows the package's modules and names,
/// otherwise `IMP202` under `unresolved = "report"`, and nothing without it.
#[test]
fn a_forbidden_name_that_may_be_a_submodule_is_not_exact() {
    let contract = |forbidden: &str, unresolved: &str| {
        format!(
            "[[tool.heki.import-boundaries]]\nname = \"private\"\nimporters = [\"pkg.use\"]\nforbid-imports = [\"{forbidden}\"]\nunresolved = \"{unresolved}\"\n"
        )
    };
    let p = project(
        "imp_forbidden_name_external",
        &contract("xml.etree", "report"),
    );
    p.write("pkg/__init__.py", "");
    p.write("pkg/use.py", "from xml import etree\n");
    assert_eq!(reports(&p), ["pkg/use.py:1 IMP202 <module> xml.etree"]);
    let p = project(
        "imp_forbidden_name_external_ignored",
        &contract("xml.etree", "ignore"),
    );
    p.write("pkg/__init__.py", "");
    p.write("pkg/use.py", "from xml import etree\n");
    assert_eq!(reports(&p), Vec::<String>::new());

    // A project package: a glob names the private submodule and the private name alike, as
    // Python reads `pkg.parser._private` and `pkg.parser._helper` both.
    let p = project(
        "imp_forbidden_name_project",
        &contract("pkg.parser._*", "report"),
    );
    p.write("pkg/__init__.py", "");
    p.write("pkg/parser/__init__.py", "def _helper():\n    return 1\n");
    p.write("pkg/parser/_private.py", "X = 1\n");
    p.write(
        "pkg/use.py",
        "from pkg.parser import _private\nfrom pkg.parser import _helper\n",
    );
    assert_eq!(
        reports(&p),
        [
            "pkg/use.py:1 IMP201 <module> pkg.parser._private",
            "pkg/use.py:2 IMP201 <module> pkg.parser._helper"
        ]
    );
}

/// A by-name import takes no name, so a forbidden name never breaks it; the other restrictions
/// of the contract (`relative-imports`) still may, so the call is `IMP202`.
#[test]
fn a_by_name_import_is_judged_by_the_other_restrictions_of_a_forbidden_name_contract() {
    let p = project(
        "imp_forbidden_name_by_name_relative",
        "[[tool.heki.import-boundaries]]\nname = \"private\"\nimporters = [\"pkg.use\"]\nforbid-imports = [\"pkg.api._*\"]\nrelative-imports = [\"pkg.runtime\"]\nunresolved = \"report\"\n",
    );
    p.write("pkg/__init__.py", "");
    p.write("pkg/runtime.py", "");
    p.write(
        "pkg/use.py",
        "import importlib\n\n\ndef f(name):\n    return importlib.import_module(name)\n",
    );
    assert_eq!(reports(&p), ["pkg/use.py:5 IMP202 f *"]);
}

/// With `reach`, a forbidden name is judged where the chain imports it, and a module reached
/// by another import is not a reason.
#[test]
fn reach_judges_a_forbidden_name_where_a_chain_imports_it() {
    let p = project(
        "imp_forbidden_name_reach",
        "[[tool.heki.import-boundaries]]\nname = \"private\"\nimporters = [\"pkg.use\"]\nforbid-imports = [\"pkg.parser.base._*\"]\nreach = \"all\"\n",
    );
    p.write("pkg/__init__.py", "");
    p.write("pkg/parser/__init__.py", "");
    p.write(
        "pkg/parser/base.py",
        "def _helper():\n    return 1\n\n\nclass Parser:\n    pass\n",
    );
    p.write("pkg/mid.py", "from pkg.parser.base import Parser\n");
    p.write("pkg/use.py", "from pkg.mid import Parser\n");
    assert_eq!(reports(&p), Vec::<String>::new());
    p.write("pkg/mid.py", "from pkg.parser.base import _helper\n");
    assert_eq!(
        reports(&p),
        ["pkg/use.py:1 IMP201 <module> pkg.parser.base._helper"]
    );
    p.write("pkg/use.py", "from pkg.parser.base import _helper\n");
    assert_eq!(
        reports(&p),
        ["pkg/use.py:1 IMP201 <module> pkg.parser.base._helper"]
    );
}

/// A relative import that climbs past the top-level package names no module and raises when it
/// runs: `unresolved = "report"` reports it as `IMP202`.
#[test]
fn a_relative_import_beyond_the_top_package_is_unresolved() {
    let contract = |unresolved: &str| {
        format!(
            "[[tool.heki.import-boundaries]]\nname = \"any\"\nimporters = [\"pkg\", \"pkg.*\"]\nforbid-imports = [\"pkg.never\"]\nunresolved = \"{unresolved}\"\n"
        )
    };
    let p = project("imp_beyond_top", &contract("report"));
    p.write("pkg/__init__.py", "");
    p.write("pkg/sub/__init__.py", "");
    p.write(
        "pkg/sub/use.py",
        "from .. import fine\nfrom ... import outside\n\n\ndef f():\n    from ...other import name\n",
    );
    p.write("pkg/fine.py", "");
    assert_eq!(
        reports(&p),
        [
            "pkg/sub/use.py:2 IMP202 <module> *",
            "pkg/sub/use.py:6 IMP202 f *"
        ]
    );
    assert_eq!(
        message(&p, "pkg/sub/use.py:2"),
        "`<module>` imports a module above the top-level package while `pkg.sub.use` loads, which may be a forbidden import of `any`"
    );
    // Without the key, and for a contract that allows every import, nothing is reported.
    let p2 = project("imp_beyond_top_ignored", &contract("ignore"));
    p2.write("pkg/__init__.py", "");
    p2.write("pkg/sub/__init__.py", "");
    p2.write("pkg/sub/use.py", "from ... import outside\n");
    assert_eq!(reports(&p2), Vec::<String>::new());
}

/// A call heki cannot rule out as `importlib.import_module` or `__import__` may import a
/// module: `unresolved = "report"` reports it as `IMP202`.
#[test]
fn a_call_that_may_import_a_module_by_name_is_unresolved() {
    let p = project(
        "imp_maybe_by_name",
        "[[tool.heki.import-boundaries]]\nname = \"backend-import\"\nimporters = [\"pkg.parser\"]\nforbid-imports = [\"pkg.backend\", \"pkg.backend.*\"]\nunresolved = \"report\"\n",
    );
    p.write("pkg/__init__.py", "");
    p.write("pkg/backend.py", "X = 1\n");
    p.write(
        "pkg/parser.py",
        r#"import importlib
from builtins import __import__ as raw_import


def direct():
    return importlib.import_module("pkg.backend")


def through_other_object(loader):
    return loader.import_module("pkg.backend")


def through_conditional_alias(flag):
    load = importlib.import_module if flag else print
    return load("pkg.backend")


def through_either_import(flag):
    load = importlib.import_module if flag else raw_import
    return load("pkg.backend")


def through_dunder_method(loader):
    return loader.__import__("pkg.backend")


def a_print_is_not_an_import(flag):
    show = print if flag else repr
    return show("pkg.backend")


def another_method(loader):
    return loader.load("pkg.backend")


from importlib import *  # noqa: E402,F403


def through_star():
    return import_module("pkg.backend")
"#,
    );
    assert_eq!(
        reports(&p),
        [
            "pkg/parser.py:6 IMP201 direct pkg.backend",
            "pkg/parser.py:10 IMP202 through_other_object *",
            "pkg/parser.py:15 IMP202 through_conditional_alias *",
            "pkg/parser.py:20 IMP202 through_either_import *",
            "pkg/parser.py:24 IMP202 through_dunder_method *",
            "pkg/parser.py:40 IMP202 through_star *",
        ]
    );
    assert_eq!(
        message(&p, "pkg/parser.py:10"),
        "`through_other_object` imports a module through a call that may be `importlib.import_module` or `__import__` when it runs, which may be a forbidden import of `backend-import`"
    );
}

/// The same calls are no report without `unresolved = "report"`, and a project class with its
/// own `import_module` method is a call of that method.
#[test]
fn a_method_named_import_module_of_a_known_class_is_no_import() {
    let p = project(
        "imp_maybe_by_name_known",
        "[[tool.heki.import-boundaries]]\nname = \"backend-import\"\nimporters = [\"pkg.parser\"]\nforbid-imports = [\"pkg.backend\"]\nunresolved = \"report\"\n",
    );
    p.write("pkg/__init__.py", "");
    p.write("pkg/backend.py", "X = 1\n");
    p.write(
        "pkg/parser.py",
        "class Loader:\n    def import_module(self, name):\n        return name\n\n\ndef f():\n    return Loader().import_module(\"pkg.backend\")\n",
    );
    assert_eq!(reports(&p), Vec::<String>::new());
    let ignoring = project(
        "imp_maybe_by_name_ignored",
        "[[tool.heki.import-boundaries]]\nname = \"backend-import\"\nimporters = [\"pkg.parser\"]\nforbid-imports = [\"pkg.backend\"]\n",
    );
    ignoring.write("pkg/__init__.py", "");
    ignoring.write("pkg/backend.py", "X = 1\n");
    ignoring.write(
        "pkg/parser.py",
        "def f(loader):\n    return loader.import_module(\"pkg.backend\")\n",
    );
    assert_eq!(reports(&ignoring), Vec::<String>::new());
}

/// The help of each report, as `target: help`.
fn helps(p: &Project) -> Vec<String> {
    (diagnostics(p).iter())
        .map(|d| format!("{}: {}", d["target"].as_str().unwrap(), d["help"]))
        .collect()
}

/// With `reach = "import-time"`, a report whose every chain goes through one import names the
/// one nearest the forbidden module, after the contract's message: moved into a function, it
/// takes the report away. The contracts walking every import that runs have no such help.
#[test]
fn the_import_every_chain_to_a_forbidden_module_goes_through_is_named() {
    let contract = |reach: &str| {
        format!(
            "[[tool.heki.import-boundaries]]\nname = \"startup\"\nimporters = [\"pkg.cli\"]\nforbid-imports = [\"torch\", \"pkg.heavy\"]\nmessage = \"the command line starts fast\"\nreach = \"{reach}\"\n"
        )
    };
    let write = |p: &Project| {
        p.write("pkg/__init__.py", "")
            .write("pkg/cli.py", CLI)
            .write("pkg/models/__init__.py", "import torch.nn\n")
            .write("pkg/models/base.py", "import pkg.heavy\n")
            .write("pkg/heavy.py", "")
            .write("pkg/helpers.py", "from pkg import heavy\n");
    };
    let p = project("imp_reach_cut", &contract("import-time"));
    write(&p);
    assert_eq!(
        helps(&p),
        [
            "pkg.heavy: \"the command line starts fast; every chain of imports from `pkg.cli` to \
             `pkg.heavy` goes through the import of `pkg.heavy` in `pkg.models.base`: move it \
             into the functions of `pkg.models.base` that use it\"",
            "torch: \"the command line starts fast; every chain of imports from `pkg.cli` to \
             `torch` goes through the import of `torch.nn` in `pkg.models`: move it into the \
             functions of `pkg.models` that use it\"",
        ]
    );
    p.write(
        "pkg/models/base.py",
        "def heavy():\n    import pkg.heavy\n\n    return pkg.heavy\n",
    );
    assert_eq!(reports(&p), ["pkg/cli.py:1 IMP201 <module> torch"]);
    let p = project("imp_reach_all_cut", &contract("all"));
    write(&p);
    assert_eq!(
        helps(&p),
        [
            "pkg.heavy: \"the command line starts fast\"",
            "torch: \"the command line starts fast\"",
        ]
    );
}

/// Two chains lead to the forbidden module: no one import carries both, and the help is the
/// contract's message.
#[test]
fn a_forbidden_module_reached_through_two_chains_keeps_the_message() {
    let p = project(
        "imp_reach_no_cut",
        "[[tool.heki.import-boundaries]]\nname = \"startup\"\nimporters = [\"pkg.cli\"]\nforbid-imports = [\"pkg.heavy\"]\nmessage = \"the command line starts fast\"\nreach = \"import-time\"\n",
    );
    p.write("pkg/__init__.py", "")
        .write("pkg/cli.py", "import pkg.a\nimport pkg.b\n")
        .write("pkg/a.py", "import pkg.heavy\n")
        .write("pkg/b.py", "import pkg.heavy\n")
        .write("pkg/heavy.py", "");
    assert_eq!(helps(&p), ["pkg.heavy: \"the command line starts fast\""]);
}

/// The private modules of a package, `pkg.model._impl` and `pkg.model._base._x`, which belong to
/// the package above their first private segment.
fn private_package(p: &Project) {
    p.write("pkg/__init__.py", "");
    p.write("pkg/_shared.py", "");
    p.write(
        "pkg/model/__init__.py",
        "from pkg.model._impl import Thing\n",
    );
    p.write("pkg/model/__main__.py", "");
    p.write("pkg/model/_impl.py", "class Thing:\n    pass\n");
    p.write("pkg/model/_base/__init__.py", "");
    p.write("pkg/model/_base/_x.py", "");
    p.write("_tools.py", "");
}

/// `forbid-imports = ["<private>"]`: a private module imported from another package of the
/// same top-level package, wherever the import runs, and through a module read with
/// `module-reads`. The owner's own modules, test code, imports under `TYPE_CHECKING`, another
/// top-level package, a top-level private module, the top package's private modules, dunder
/// modules, a re-export through the public module, and an import pair of `exclude` are not
/// reported.
#[test]
fn private_group_forbids_private_modules_of_another_package() {
    let p = project(
        "imp_private_group",
        r#"
[[tool.heki.import-boundaries]]
name = "private-modules"
forbid-imports = ["<private>"]
exclude = [{ importer = "pkg.parser", imported = "pkg.model._*" }]
module-reads = "report"
"#,
    );
    private_package(&p);
    p.write(
        "pkg/model/user.py",
        "from pkg.model._impl import Thing\nimport pkg.model._base._x\n",
    );
    p.write("pkg/model/_base/y.py", "import pkg.model._impl\n");
    p.write(
        "pkg/cli.py",
        r#"from typing import TYPE_CHECKING

import _tools
import pkg._shared
import pkg.model.__main__
import pkg.model._base._x
from pkg.model import Thing
from pkg.model._impl import Thing as Impl

if TYPE_CHECKING:
    from pkg.model._impl import Thing as Typed


def run() -> None:
    import pkg.model._impl
"#,
    );
    p.write(
        "pkg/reader.py",
        "import pkg.model\n\n\ndef read() -> object:\n    return pkg.model._impl.Thing\n",
    );
    p.write("pkg/parser.py", "import pkg.model._impl\n");
    p.write("pkg/tests/__init__.py", "");
    p.write("pkg/tests/test_model.py", "import pkg.model._impl\n");
    p.write("other/__init__.py", "");
    p.write("other/use.py", "import pkg.model._impl\n");
    assert_eq!(
        reports(&p),
        [
            "pkg/cli.py:6 IMP201 <module> pkg.model._base._x",
            "pkg/cli.py:8 IMP201 <module> pkg.model._impl.Thing",
            "pkg/cli.py:15 IMP201 run pkg.model._impl",
            "pkg/reader.py:5 IMP201 read pkg.model._impl",
        ]
    );
    assert_eq!(
        message(&p, "pkg/cli.py:8"),
        "`<module>` imports `pkg.model._impl.Thing` while `pkg.cli` loads, private to \
         `pkg.model`, a forbidden import of `private-modules`"
    );
    assert_eq!(
        message(&p, "pkg/reader.py:5"),
        "`read` reads `pkg.model._impl` by value, private to `pkg.model`, a forbidden import of \
         `private-modules`"
    );
}

/// `<private>` beside the contract's other keys: `type-checking = "report"` counts the imports
/// under `TYPE_CHECKING`, an allowed module carves one private module out, and an import that
/// may load a private module or a public one is open (`IMP202` with `unresolved = "report"`).
#[test]
fn private_group_follows_the_contract_keys() {
    let p = project(
        "imp_private_keys",
        r#"
[[tool.heki.import-boundaries]]
name = "private-modules"
forbid-imports = ["<private>"]
allow-imports = ["pkg.model._base._x"]
type-checking = "report"
unresolved = "report"
"#,
    );
    private_package(&p);
    p.write(
        "pkg/cli.py",
        r#"import importlib
from typing import TYPE_CHECKING

import pkg.model._base._x

if TYPE_CHECKING:
    from pkg.model._impl import Thing


def load(flag: bool) -> object:
    name = "pkg.model._impl" if flag else "pkg.model"
    return importlib.import_module(name)
"#,
    );
    assert_eq!(
        reports(&p),
        [
            "pkg/cli.py:7 IMP201 <module> pkg.model._impl.Thing",
            "pkg/cli.py:12 IMP202 load pkg.model|pkg.model._impl",
        ]
    );
    assert_eq!(
        message(&p, "pkg/cli.py:12"),
        "`load` imports `pkg.model` or `pkg.model._impl` by name when it runs, which may be a \
         private module of another package, a forbidden import of `private-modules`"
    );
}

/// A test module cannot break `<private>` whatever it imports, so an import of a module heki
/// cannot name (`unresolved = "report"`) is no `IMP202` there: neither an open name nor a name
/// under a known head, which other code still reports.
#[test]
fn private_group_exempts_test_modules_from_open_imports() {
    let p = project(
        "imp_private_open",
        r#"
[[tool.heki.import-boundaries]]
name = "private-modules"
forbid-imports = ["<private>"]
unresolved = "report"
"#,
    );
    private_package(&p);
    let body = "import importlib\n\n\ndef load(name: str) -> object:\n    a = importlib.import_module(name)\n    b = importlib.import_module(f\"pkg.model.{name}\")\n    return a, b\n";
    p.write("pkg/cli.py", body);
    p.write("pkg/tests/__init__.py", "");
    p.write("pkg/tests/test_open.py", body);
    assert_eq!(
        reports(&p),
        [
            "pkg/cli.py:5 IMP202 load *",
            "pkg/cli.py:6 IMP202 load pkg.model.*",
        ]
    );
}

/// With `reach`, `<private>` judges the importer's own imports: a private module reached through
/// the owner's public module, or through another package's import, is that module's import.
#[test]
fn private_group_with_reach_judges_the_importers_own_imports() {
    let p = project(
        "imp_private_reach",
        r#"
[[tool.heki.import-boundaries]]
name = "private-modules"
importers = ["pkg.cli", "pkg.direct"]
forbid-imports = ["<private>"]
reach = "all"
"#,
    );
    private_package(&p);
    p.write("pkg/other.py", "import pkg.model._impl\n");
    p.write("pkg/cli.py", "import pkg.model\nimport pkg.other\n");
    p.write("pkg/direct.py", "import pkg.model._base._x\n");
    assert_eq!(
        reports(&p),
        [
            "pkg/direct.py:1 IMP201 <module> pkg.model._base",
            "pkg/direct.py:1 IMP201 <module> pkg.model._base._x",
        ]
    );
}

/// A billing package entered through its `__init__`, which re-exports names of its modules, with
/// a nested package of its own, and a shipping package importing it.
fn entry_packages(p: &Project) {
    p.write("app/__init__.py", "");
    p.write(
        "app/billing/__init__.py",
        "from app.billing.invoice import Invoice\nfrom app.billing.charges import charge\n",
    );
    p.write(
        "app/billing/charges.py",
        "def charge(amount: int) -> int:\n    return amount\n\n\ndef refund(amount: int) -> int:\n    return -amount\n",
    );
    p.write("app/billing/_audit.py", "def audit() -> None:\n    pass\n");
    p.write(
        "app/billing/api.py",
        "from app.billing.charges import refund\nfrom app.billing.invoice.lines import total\n",
    );
    p.write(
        "app/billing/invoice/__init__.py",
        "from app.billing.invoice.lines import Invoice\n",
    );
    p.write(
        "app/billing/invoice/lines.py",
        "class Invoice:\n    pass\n\n\ndef total() -> int:\n    return 0\n",
    );
    p.write("app/shipping/__init__.py", "");
    p.write(
        "app/shipping/orders.py",
        r#"from typing import TYPE_CHECKING

import app.billing
import app.billing.charges
from app.billing import Invoice
from app.billing import charge
from app.billing.charges import refund
from app.billing.invoice import lines
from app.billing._audit import audit

if TYPE_CHECKING:
    from app.billing.invoice.lines import total
"#,
    );
    p.write("tests/__init__.py", "");
    p.write(
        "tests/test_orders.py",
        "from app.billing.charges import refund\n",
    );
    p.write("scripts/__init__.py", "");
    p.write("scripts/run.py", "import app.billing.charges\n");
}

/// `entry-packages`: a module strictly below a listed package, imported from outside it, is a
/// forbidden import. The package itself and the names it re-exports are not, the package's own
/// modules import each other freely, a nested entry package is entered through itself from its
/// parent, and an importer in another top-level package is outside. Test modules and imports under
/// `TYPE_CHECKING` are not judged.
#[test]
fn entry_packages_are_entered_through_their_init() {
    let p = project(
        "imp_entry_packages",
        r#"
[[tool.heki.import-boundaries]]
name = "entry-packages"
entry-packages = ["app.billing", "app.billing.invoice", "app.shipping"]
fail = true
"#,
    );
    entry_packages(&p);
    assert_eq!(
        reports(&p),
        [
            "app/billing/api.py:2 IMP201 <module> app.billing.invoice.lines.total",
            "app/shipping/orders.py:4 IMP201 <module> app.billing.charges",
            "app/shipping/orders.py:7 IMP201 <module> app.billing.charges.refund",
            "app/shipping/orders.py:8 IMP201 <module> app.billing.invoice.lines",
            "app/shipping/orders.py:9 IMP201 <module> app.billing._audit.audit",
            "scripts/run.py:1 IMP201 <module> app.billing.charges",
        ]
    );
    assert_eq!(
        message(&p, "app/shipping/orders.py:7"),
        "`<module>` imports `app.billing.charges.refund` while `app.shipping.orders` loads, \
         inside `app.billing`, which is entered through `app.billing` only, a forbidden import \
         of `entry-packages`"
    );
    assert_eq!(
        message(&p, "app/billing/api.py:2"),
        "`<module>` imports `app.billing.invoice.lines.total` while `app.billing.api` loads, \
         inside `app.billing.invoice`, which is entered through `app.billing.invoice` only, a \
         forbidden import of `entry-packages`"
    );
    let found = diagnostics(&p);
    let at = |line: u64| {
        (found.iter())
            .find(|d| d["path"] == "app/shipping/orders.py" && d["line"] == line)
            .unwrap()
    };
    assert_eq!(
        at(8)["help"],
        "import it from `app.billing`, or add it there"
    );
    let entry = &at(8)["contract_locations"][1];
    assert_eq!(
        (&entry["line"], &entry["message"]),
        (&json!(8), &json!("`entry-packages` entry `app.billing`")),
        "{:#?}",
        at(8)
    );
}

/// `entry-packages` as a glob makes every package below a layer an entry package. Beside it,
/// `allow-imports` makes one submodule public, an import pair of `exclude` is a friend,
/// `module-reads` counts a read by value, `type-checking = "report"` counts the imports under
/// `TYPE_CHECKING`, and `message` is the help.
#[test]
fn entry_packages_follow_the_contract_keys() {
    let p = project(
        "imp_entry_packages_keys",
        r#"
[[tool.heki.import-boundaries]]
name = "domain-packages"
entry-packages = ["app.domain.*"]
allow-imports = ["app.domain.*.events"]
exclude = [{ importer = "app.admin", imported = "app.domain.orders.repository" }]
module-reads = "report"
type-checking = "report"
message = "import from the package, not from its modules"
"#,
    );
    p.write("app/__init__.py", "");
    p.write("app/domain/__init__.py", "");
    p.write(
        "app/domain/orders/__init__.py",
        "from app.domain.orders.models import Order\n",
    );
    p.write("app/domain/orders/models.py", "class Order:\n    pass\n");
    p.write("app/domain/orders/events.py", "class Placed:\n    pass\n");
    p.write(
        "app/domain/orders/repository.py",
        "class Repository:\n    pass\n",
    );
    p.write(
        "app/domain/orders/service.py",
        "from app.domain.orders.models import Order\nfrom app.domain.orders.repository import Repository\n",
    );
    p.write("app/web/__init__.py", "");
    p.write(
        "app/web/views.py",
        r#"from typing import TYPE_CHECKING

import app.domain.orders
from app.domain.orders import Order
from app.domain.orders.events import Placed
from app.domain.orders.models import Order as Model

if TYPE_CHECKING:
    from app.domain.orders.repository import Repository


def make() -> object:
    return app.domain.orders.models.Order()
"#,
    );
    p.write(
        "app/admin.py",
        "import app.domain.orders.repository\nimport app.domain.orders.models\n",
    );
    assert_eq!(
        reports(&p),
        [
            "app/admin.py:2 IMP201 <module> app.domain.orders.models",
            "app/web/views.py:3 IMP201 <module> app.domain.orders",
            "app/web/views.py:4 IMP201 <module> app.domain.orders.Order",
            "app/web/views.py:6 IMP201 <module> app.domain.orders.models.Order",
            "app/web/views.py:9 IMP201 <module> app.domain.orders.repository.Repository",
            "app/web/views.py:13 IMP201 make app.domain.orders",
            "app/web/views.py:13 IMP201 make app.domain.orders.models",
        ]
    );
    // `app.domain.*` makes `app.domain` an entry package too: the reports name the outermost one.
    let by_value: Vec<String> = (diagnostics(&p).iter())
        .filter(|d| d["path"] == "app/web/views.py" && d["line"] == 13)
        .map(|d| d["message"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(
        by_value,
        [
            "`make` reads `app.domain.orders` by value, inside `app.domain`, which is entered \
             through `app.domain` only, a forbidden import of `domain-packages`",
            "`make` reads `app.domain.orders.models` by value, inside `app.domain`, which is \
             entered through `app.domain` only, a forbidden import of `domain-packages`",
        ]
    );
    let helps: Vec<String> = (diagnostics(&p).iter())
        .map(|d| d["help"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(helps, ["import from the package, not from its modules"; 7]);

    // Listed by name, `app.domain` stays open: `app.domain.orders` itself is imported and read
    // freely, and only its modules are entered through it.
    p.write(
        "pyproject.toml",
        r#"[project]
name = "t"
requires-python = ">=3.11"

[[tool.heki.import-boundaries]]
name = "domain-packages"
entry-packages = ["app.domain.orders"]
allow-imports = ["app.domain.*.events"]
exclude = [{ importer = "app.admin", imported = "app.domain.orders.repository" }]
module-reads = "report"
type-checking = "report"
"#,
    );
    assert_eq!(
        reports(&p),
        [
            "app/admin.py:2 IMP201 <module> app.domain.orders.models",
            "app/web/views.py:6 IMP201 <module> app.domain.orders.models.Order",
            "app/web/views.py:9 IMP201 <module> app.domain.orders.repository.Repository",
            "app/web/views.py:13 IMP201 make app.domain.orders.models",
        ]
    );
}

/// `entry-packages` beside `<private>` in one contract: an import breaking both is one report,
/// by the first list that forbids it. Another contract forbids importing the root package from
/// inside it.
#[test]
fn entry_packages_beside_private_modules_and_the_root() {
    let p = project(
        "imp_entry_packages_private",
        r#"
[[tool.heki.import-boundaries]]
name = "public-api"
entry-packages = ["pkg.parser", "pkg.model"]
forbid-imports = ["<private>"]

[[tool.heki.import-boundaries]]
name = "no-root-import"
importers = ["pkg.*"]
forbid-imports = ["pkg"]
"#,
    );
    p.write("pkg/__init__.py", "def generate() -> None:\n    pass\n");
    p.write(
        "pkg/parser/__init__.py",
        "from pkg.parser.jsonschema import JsonSchemaParser\n",
    );
    p.write(
        "pkg/parser/jsonschema.py",
        "class JsonSchemaParser:\n    pass\n",
    );
    p.write("pkg/parser/_helper.py", "def helper() -> None:\n    pass\n");
    p.write("pkg/model/__init__.py", "");
    p.write("pkg/model/base.py", "from pkg import generate\n");
    p.write(
        "pkg/cli.py",
        "from pkg.parser.jsonschema import JsonSchemaParser\nfrom pkg.parser._helper import helper\nfrom pkg.parser import JsonSchemaParser as Parser\n",
    );
    assert_eq!(
        reports(&p),
        [
            "pkg/cli.py:1 IMP201 <module> pkg.parser.jsonschema.JsonSchemaParser",
            "pkg/cli.py:2 IMP201 <module> pkg.parser._helper.helper",
            "pkg/model/base.py:1 IMP201 <module> pkg.generate",
        ]
    );
    assert_eq!(
        message(&p, "pkg/cli.py:2"),
        "`<module>` imports `pkg.parser._helper.helper` while `pkg.cli` loads, private to \
         `pkg.parser`, a forbidden import of `public-api`"
    );
}

/// With `reach`, `entry-packages` judges the importer's own imports: a module below an entry
/// package that another module imports on the way is that module's import.
#[test]
fn entry_packages_with_reach_judge_the_importers_own_imports() {
    let p = project(
        "imp_entry_packages_reach",
        r#"
[[tool.heki.import-boundaries]]
name = "entry-packages"
importers = ["app.web", "app.direct"]
entry-packages = ["app.billing"]
reach = "all"
"#,
    );
    entry_packages(&p);
    p.write("app/shipping/more.py", "import app.billing.charges\n");
    p.write(
        "app/web.py",
        "import app.shipping.more\nimport app.billing\n",
    );
    p.write("app/direct.py", "import app.billing.charges\n");
    assert_eq!(
        reports(&p),
        ["app/direct.py:1 IMP201 <module> app.billing.charges"]
    );
}

/// With `unresolved = "report"`, an import whose module heki cannot name may break
/// `entry-packages` when it may load a module below an entry package (`IMP202`): a name under
/// the package, a name that may be the package or a module below it. A name that starts outside
/// every entry package, and any import of a test module, may not. Two contracts that may both be
/// broken by one import give one report.
#[test]
fn entry_packages_judge_imports_heki_cannot_name() {
    let p = project(
        "imp_entry_packages_open",
        r#"
[[tool.heki.import-boundaries]]
name = "entry-packages"
importers = ["app.shipping.loader", "tests.test_loader"]
entry-packages = ["app.billing"]
unresolved = "report"

[[tool.heki.import-boundaries]]
name = "domain"
importers = ["app.shipping.loader"]
entry-packages = ["app.ship*"]
unresolved = "report"
"#,
    );
    entry_packages(&p);
    let body = r#"import importlib


def load(name: str, flag: bool) -> object:
    a = importlib.import_module(f"app.billing.{name}")
    b = importlib.import_module(f"app.{name}")
    target = "app.billing.charges" if flag else "app.billing"
    c = importlib.import_module(target)
    return a, b, c
"#;
    p.write("app/shipping/loader.py", body);
    p.write("tests/test_loader.py", body);
    assert_eq!(
        reports(&p),
        [
            "app/shipping/loader.py:5 IMP202 load app.billing.*",
            "app/shipping/loader.py:6 IMP202 load app.*",
            "app/shipping/loader.py:8 IMP202 load app.billing|app.billing.charges",
        ]
    );
    assert_eq!(
        message(&p, "app/shipping/loader.py:8"),
        "`load` imports `app.billing` or `app.billing.charges` by name when it runs, which may be \
         a module inside a package entered only through itself, a forbidden import of \
         `entry-packages`"
    );

    // A loader inside the entry package may load any module below it: the same imports there
    // break nothing, and the loader outside it keeps its reports.
    p.write(
        "pyproject.toml",
        r#"[project]
name = "t"
requires-python = ">=3.11"

[[tool.heki.import-boundaries]]
name = "entry-packages"
importers = ["app.shipping.loader", "app.billing.loader", "tests.test_loader"]
entry-packages = ["app.billing"]
unresolved = "report"

[[tool.heki.import-boundaries]]
name = "domain"
importers = ["app.shipping.loader"]
entry-packages = ["app.ship*"]
unresolved = "report"
"#,
    );
    p.write("app/billing/loader.py", body);
    assert_eq!(
        reports(&p),
        [
            "app/shipping/loader.py:5 IMP202 load app.billing.*",
            "app/shipping/loader.py:6 IMP202 load app.*",
            "app/shipping/loader.py:8 IMP202 load app.billing|app.billing.charges",
        ]
    );
}

/// Under `reach = "import-time"`, when a strict parent package of an importer (`pkg`) also
/// reaches the forbidden target (`json`), the shared post-dominator cut table falls back to
/// per-importer `cut` search so the reported cut excludes paths through `pkg`.
#[test]
fn import_time_cut_falls_back_when_parent_package_reaches_target() {
    let p = project(
        "imp_cut_parent_fallback",
        r#"
[[tool.heki.import-boundaries]]
name = "no-json"
importers = ["pkg.m", "other"]
forbid-imports = ["json"]
reach = "import-time"
"#,
    );
    p.write("pkg/__init__.py", "import helper\n");
    p.write("pkg/m.py", "import helper\n");
    p.write("other.py", "import pkg\n");
    p.write("helper.py", "import json\n");
    let diags = diagnostics(&p);
    let m_diag = diags
        .iter()
        .find(|d| d["path"] == "pkg/m.py" && d["rule_code"] == "IMP201")
        .expect("expected IMP201 on pkg/m.py");
    assert!(
        m_diag["help"]
            .as_str()
            .is_some_and(|h| h.contains("goes through") && h.contains("`helper`")),
        "{m_diag:#?}"
    );
}

/// Under `reach = "import-time"`, a cycle passing through the forbidden target itself (`bad ->
/// helper -> bad`) still computes the shared post-dominator cut cleanly.
#[test]
fn import_time_cut_handles_cycle_through_forbidden_target() {
    let p = project(
        "imp_cut_cycle_through_target",
        r#"
[[tool.heki.import-boundaries]]
name = "no-bad"
importers = ["entry"]
forbid-imports = ["bad"]
reach = "import-time"
"#,
    );
    p.write("entry.py", "import mid\n");
    p.write("mid.py", "import bad\n");
    p.write("bad.py", "import helper\n");
    p.write("helper.py", "import bad\n");
    let diags = diagnostics(&p);
    let entry_diag = diags
        .iter()
        .find(|d| d["path"] == "entry.py" && d["rule_code"] == "IMP201")
        .expect("expected IMP201 on entry.py");
    assert!(
        entry_diag["help"]
            .as_str()
            .is_some_and(|h| h.contains("goes through") && h.contains("`mid`")),
        "{entry_diag:#?}"
    );
}

/// Many forbidden targets under `reach = "import-time"` exhaust `import_cut_tables` before
/// `import_reach_tables`, omitting precomputed post-dominator cuts for later targets while
/// still reporting every forbidden import.
#[test]
fn import_cut_tables_budget_exhaustion_omits_later_target_cuts() {
    let n = 80usize;
    let p = project(
        "imp_cut_tables_budget_exhaustion",
        r#"
[[tool.heki.import-boundaries]]
name = "no-t"
importers = ["m0"]
forbid-imports = ["t*"]
reach = "import-time"
"#,
    );
    for i in 0..n {
        let next = if i + 1 < n {
            format!("import m{}\n", i + 1)
        } else {
            "import t0\n".to_owned()
        };
        p.write(&format!("m{i}.py"), &next);
    }
    for i in 0..n {
        let next = if i + 1 < n {
            format!("import t{}\n", i + 1)
        } else {
            String::new()
        };
        p.write(&format!("t{i}.py"), &next);
    }
    let found = reports(&p);
    assert_eq!(found.len(), n);
}

/// Checking specific paths counts only the importers those paths report on while keeping walk
/// budget parity with whole-project checks across cold, cached, and warm runs.
#[test]
fn import_walk_budget_warning_counts_only_reported_paths() {
    let contract = "[[tool.heki.import-boundaries]]\nname = \"no-json\"\nimporters = [\"c.*\"]\nforbid-imports = [\"json\"]\nreach = \"all\"\n";
    let p = import_chain_under("imp_reach_budget_scoped", 400, contract);
    p.write("other.py", "x = 1\n");

    // A judged importer alone gets its report and emits no budget warning.
    let (code, out, err) = p.check(&["c/m0.py", "--output-format", "json"]);
    assert_eq!(code, 1, "{err}");
    assert!(!err.contains("judged"), "{err}");
    let diags: Vec<Value> = serde_json::from_str(&out).unwrap();
    assert!(diags.iter().any(|d| d["path"] == "c/m0.py"), "{out}");

    // An unjudged importer alone warns for only that 1 importer (and stays unjudged for budget
    // parity), reusing the cache populated by the check above.
    let one_left = "the `import-boundaries` contract `no-json` judged 0 of its 1 importers \
                    before its walks reached their budget: the 1 left (`c.m311`) get no report";
    let (code, out, err) = p.check(&["c/m311.py", "--output-format", "json"]);
    assert_eq!(code, 1, "{err}");
    assert!(err.contains(&format!("warning: {one_left}")), "{err}");
    let diags: Vec<Value> = serde_json::from_str(&out).unwrap();
    assert!(!diags.iter().any(|d| d["path"] == "c/m311.py"), "{out}");

    // One judged importer + one unjudged importer counts 1 of 2.
    let mixed = "the `import-boundaries` contract `no-json` judged 1 of its 2 importers \
                 before its walks reached their budget: the 1 left (`c.m311`) get no report";
    let (code, _, err) = p.check(&["c/m0.py", "c/m311.py"]);
    assert_eq!(code, 1, "{err}");
    assert!(err.contains(&format!("warning: {mixed}")), "{err}");

    // Four unjudged importers name the first three with an ellipsis.
    let four_left = "the `import-boundaries` contract `no-json` judged 0 of its 4 importers \
                     before its walks reached their budget: the 4 left (`c.m311`, `c.m312`, \
                     `c.m313`, ...) get no report";
    let (code, _, err) = p.check(&["c/m311.py", "c/m312.py", "c/m313.py", "c/m314.py"]);
    assert_eq!(code, 1, "{err}");
    assert!(err.contains(&format!("warning: {four_left}")), "{err}");

    // A file outside the contract's importers emits no budget warning.
    let (code, _, err) = p.check(&["other.py"]);
    assert_eq!(code, 0, "{err}");
    assert!(!err.contains("judged"), "{err}");

    // A whole-project check hitting the same cache still reports whole-project counts.
    let whole = "the `import-boundaries` contract `no-json` judged 238 of its 401 importers \
                 before its walks reached their budget: the 163 left (`c.m311`, `c.m312`, \
                 `c.m313`, ...) get no report";
    let (code, _, err) = p.check(&["."]);
    assert_eq!(code, 1, "{err}");
    assert!(err.contains(&format!("warning: {whole}")), "{err}");

    // `--touched` scopes the warning identically to file arguments.
    let (_, _, err) = p.check(&["--touched", "c/m0.py"]);
    assert!(!err.contains("judged"), "{err}");
    let (_, _, err) = p.check(&["--touched", "c/m311.py"]);
    assert!(err.contains(&format!("warning: {one_left}")), "{err}");

    // Cold (`--no-cache`) and warm-after-edit runs agree with cache hits.
    let (_, _, err) = p.check(&["--no-cache", "c/m311.py"]);
    assert!(err.contains(&format!("warning: {one_left}")), "{err}");
    p.write("other.py", "x = 2\n");
    let (_, _, err) = p.check(&["c/m311.py"]);
    assert!(err.contains(&format!("warning: {one_left}")), "{err}");
    let (_, _, err) = p.check(&["c/m0.py"]);
    assert!(!err.contains("judged"), "{err}");

    // GitHub and SARIF output formats carry the scoped warning as well.
    let (_, out, _) = p.check(&["c/m311.py", "--output-format", "github"]);
    let annotation = format!("::warning file=pyproject.toml,line=5,col=1,title=heki::{one_left}");
    assert!(out.contains(&annotation), "{out}");
    let (_, out, _) = p.check(&["c/m311.py", "--output-format", "sarif"]);
    let sarif: Value = serde_json::from_str(&out).unwrap();
    let notice = &sarif["runs"][0]["invocations"][0]["toolExecutionNotifications"][0];
    assert_eq!(notice["message"]["text"], one_left, "{out}");

    // With a Ratchet baseline active, regressions are checked project-wide, so the whole-project
    // walk-budget warning is kept even when naming a single file.
    let (code, _, err) = p.check(&["--update-baseline", "--baseline", "base.toml"]);
    assert_eq!(code, 0, "{err}");
    let (_, _, err) = p.check(&["--baseline", "base.toml", "other.py"]);
    assert!(err.contains(&format!("warning: {whole}")), "{err}");

    // Unparsed package files still own their module over shadowed sibling `.py` files.
    p.write("c/z.py", "x = 1\n");
    p.write("c/z/__init__.py", "def (\n");
    let (_, _, err) = p.check(&["c/z.py"]);
    assert!(!err.contains("judged"), "{err}");
    let z_left = "the `import-boundaries` contract `no-json` judged 0 of its 1 importers \
                  before its walks reached their budget: the 1 left (`c.z`) get no report";
    let (_, _, err) = p.check(&["c/z/__init__.py"]);
    assert!(err.contains(&format!("warning: {z_left}")), "{err}");
}

#[test]
fn imp201_is_stable_and_exact_while_imp202_stays_experimental_and_heuristic() {
    let p = project(
        "imp201_exact_metadata",
        r#"
[[tool.heki.import-boundaries]]
name = "domain-leaf"
importers = ["app.domain.*"]
forbid-imports = ["app.web.*"]
unresolved = "report"
"#,
    );
    p.write("app/__init__.py", "")
        .write("app/web/__init__.py", "")
        .write(
            "app/web/views.py",
            "def render() -> str:\n    return \"ok\"\n",
        )
        .write("app/domain/__init__.py", "")
        .write(
            "app/domain/orders.py",
            "import importlib\nfrom app.web.views import render\n\n\n\
             def load(name: str) -> object:\n    return importlib.import_module(name)\n",
        );

    let (code, out, err) = p.heki(&["rule", "IMP201", "--output-format", "json"]);
    assert_eq!(code, 0, "{err}");
    let imp201: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(imp201["certainty"], json!("exact"), "{imp201:#}");
    assert_eq!(imp201["experimental"], Value::Null, "{imp201:#}");
    let premises: Vec<&str> = imp201["premises"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        premises,
        ["Judged importer", "Module loaded", "Breaks the contract"]
    );
    assert_eq!(
        imp201["certification"]["census"]["false_claims"],
        json!(0),
        "{imp201:#}"
    );

    let (code, out, err) = p.heki(&["rule", "IMP202", "--output-format", "json"]);
    assert_eq!(code, 0, "{err}");
    let imp202: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(imp202["certainty"], json!("heuristic"), "{imp202:#}");
    assert!(!imp202["experimental"].is_null(), "{imp202:#}");

    let diags = diagnostics(&p);
    let d201 = diags
        .iter()
        .find(|d| d["rule_code"] == "IMP201")
        .expect("expected IMP201");
    let d202 = diags
        .iter()
        .find(|d| d["rule_code"] == "IMP202")
        .expect("expected IMP202");
    assert_eq!(d201["certainty"], json!("exact"), "{d201:#}");
    assert_eq!(d202["certainty"], json!("heuristic"), "{d202:#}");
}

#[test]
fn ambiguous_module_read_and_unpacked_import_level_do_not_claim_exact_imp201() {
    let p = project(
        "imp201_ambiguous_read_and_unpacked_level",
        r#"
[[tool.heki.import-boundaries]]
name = "no-core-read"
importers = ["app.web.*"]
forbid-imports = ["app.core", "core"]
module-reads = "report"
unresolved = "report"
"#,
    );
    p.write("core.py", "TOP = 1\n")
        .write("app/__init__.py", "")
        .write("app/core.py", "CORE = 2\n")
        .write("app/web/__init__.py", "")
        .write("app/web/core.py", "LOCAL = 3\n")
        .write(
            "app/web/views.py",
            "from typing import TYPE_CHECKING\nimport app as obj\n\n\n\
             class Other:\n    core = 42\n\n\n\
             if not TYPE_CHECKING:\n    obj = Other()\n\n\n\
             def read_maybe() -> object:\n    return obj.core\n\n\n\
             def load_relative() -> object:\n    return __import__(\"core\", globals(), **{\"level\": 1})\n",
        );

    // Neither the conditionally rebound `obj.core` read nor the unpacked-level `__import__` may
    // produce an exact IMP201 report.
    let (_, exact_out, err) = p.heki(&["check", "--output-format", "json"]);
    assert!(!exact_out.is_empty(), "{err}");
    let diags: Vec<Value> = serde_json::from_str(&exact_out).unwrap();
    assert!(
        diags
            .iter()
            .all(|d| !(d["rule_code"] == "IMP201" && d["certainty"] == "exact")),
        "neither ambiguous module read nor unpacked level may claim exact IMP201: {diags:#?}"
    );
    let read_diags: Vec<&Value> = diags
        .iter()
        .filter(|d| d["rule_code"] == "IMP201" && d["qualname"] == "read_maybe")
        .collect();
    assert_eq!(read_diags.len(), 1, "{diags:#?}");
    assert_eq!(read_diags[0]["certainty"], json!("heuristic"), "{diags:#?}");
    assert!(
        diags
            .iter()
            .all(|d| !(d["rule_code"] == "IMP201" && d["qualname"] == "load_relative")),
        "{diags:#?}"
    );
    assert!(
        diags
            .iter()
            .any(|d| d["rule_code"] == "IMP202" && d["qualname"] == "load_relative"),
        "{diags:#?}"
    );

    // `dump-open-premises` records the `ambiguous-module-read` cause under `Module loaded`.
    let (code, dumped, err) = p.heki(&["dump-open-premises"]);
    assert_eq!(code, 0, "{err}");
    let open: Value = serde_json::from_str(&dumped).unwrap();
    assert!(
        open["reports"].as_array().into_iter().flatten().any(|r| {
            r["rule"] == "IMP201"
                && r["open_premises"]
                    .as_array()
                    .is_some_and(|ps| ps.iter().any(|p| p["cause"] == "ambiguous-module-read"))
        }),
        "{open:#?}"
    );
}

#[test]
fn package_getattr_hook_and_package_only_ambiguous_from_import_stay_heuristic() {
    let p = project(
        "imp201_getattr_hook_and_package_only_from",
        r#"
[[tool.heki.import-boundaries]]
name = "no-hooked-lex"
importers = ["use_hook"]
forbid-imports = ["hookpkg.lex"]
module-reads = "report"

[[tool.heki.import-boundaries]]
name = "no-pkg-root"
importers = ["use_from"]
forbid-imports = ["rootpkg"]
"#,
    );
    p.write(
        "hookpkg/__init__.py",
        "def __getattr__(name: str) -> int:\n    if name == \"lex\":\n        return 1\n    raise AttributeError(name)\n",
    )
    .write("hookpkg/lex.py", "REAL = 2\n")
    .write("use_hook.py", "import hookpkg\n\nVALUE = hookpkg.lex\n")
    .write(
        "rootpkg/__init__.py",
        "from typing import TYPE_CHECKING\n\nif TYPE_CHECKING:\n    lex = 1\n",
    )
    .write("rootpkg/lex.py", "SUB = 2\n")
    .write("use_from.py", "from rootpkg import lex\n");

    let (_, out, err) = p.heki(&["check", "--output-format", "json"]);
    assert!(!out.is_empty(), "{err}");
    let diags: Vec<Value> = serde_json::from_str(&out).unwrap();
    // Neither `hookpkg.lex` (intercepted by `hookpkg.__getattr__`) nor `from rootpkg import lex`
    // (package-only breach where `rootpkg.lex` is allowed) may be reported as exact IMP201.
    assert!(
        diags
            .iter()
            .all(|d| !(d["rule_code"] == "IMP201" && d["certainty"] == "exact")),
        "hooked module read and ambiguous package-only breach must not be exact: {diags:#?}"
    );
    assert!(
        diags.iter().any(|d| d["path"] == "use_hook.py"
            && d["rule_code"] == "IMP201"
            && d["certainty"] == "heuristic"),
        "{diags:#?}"
    );
    assert!(
        diags.iter().any(|d| d["path"] == "use_from.py"
            && d["rule_code"] == "IMP201"
            && d["certainty"] == "heuristic"),
        "{diags:#?}"
    );
    let (code, dumped, err) = p.heki(&["dump-open-premises"]);
    assert_eq!(code, 0, "{err}");
    let open: Value = serde_json::from_str(&dumped).unwrap();
    let has_cause = |cause: &str| {
        open["reports"].as_array().into_iter().flatten().any(|r| {
            r["rule"] == "IMP201"
                && r["open_premises"]
                    .as_array()
                    .is_some_and(|ps| ps.iter().any(|p| p["cause"] == cause))
        })
    };
    assert!(has_cause("ambiguous-module-read"), "{open:#?}");
    assert!(has_cause("ambiguous-package-or-submodule"), "{open:#?}");
}

#[test]
fn ambiguous_dynamic_spelling_unresolved_hook_chained_read_and_reach_spelling_stay_heuristic() {
    let p = project(
        "imp201_spelling_hook_chained_reach",
        r#"
[[tool.heki.import-boundaries]]
name = "rel-only"
importers = ["relpkg.*"]
allow-imports = ["<stdlib>"]
relative-imports = ["relpkg.sub"]

[[tool.heki.import-boundaries]]
name = "no-unres-sub"
importers = ["use_unres"]
forbid-imports = ["unres.sub"]

[[tool.heki.import-boundaries]]
name = "no-chained-deep"
importers = ["use_chained"]
forbid-imports = ["chain.sub.deep"]
module-reads = "report"

[[tool.heki.import-boundaries]]
name = "no-aliased-sub"
importers = ["use_alias"]
forbid-imports = ["aliased.sub"]
module-reads = "report"

[[tool.heki.import-boundaries]]
name = "reach-rel"
importers = ["rpkg.use"]
forbid-imports = ["json"]
relative-imports = ["rpkg"]
reach = "import-time"
"#,
    );
    // 1. Ambiguous dynamic spelling (`"relpkg.sub" if TYPE_CHECKING else ".sub"`).
    p.write("relpkg/__init__.py", "")
        .write("relpkg/sub.py", "X = 1\n")
        .write(
            "relpkg/a.py",
            "import importlib\nfrom typing import TYPE_CHECKING\n\n\n\
             def load() -> object:\n    return importlib.import_module(\"relpkg.sub\" if TYPE_CHECKING else \".sub\", __package__)\n",
        )
        // 2. Unresolved `__getattr__` hook returning `{"sub": 3}[name]`.
        .write(
            "unres/__init__.py",
            "def __getattr__(name: str) -> int:\n    return {\"sub\": 3}[name]\n",
        )
        .write("unres/sub.py", "Y = 2\n")
        .write("use_unres.py", "from unres import sub\n")
        // 3. Chained read `chain.sub.deep` where `chain.__getattr__` exists.
        .write(
            "chain/__init__.py",
            "class Dummy:\n    deep = 42\n\n\ndef __getattr__(name: str) -> Dummy:\n    return Dummy()\n",
        )
        .write("chain/sub/__init__.py", "")
        .write("chain/sub/deep.py", "Z = 3\n")
        .write("use_chained.py", "import chain\n\nVAL = chain.sub.deep\n")
        // 4. Statically aliased hook `from .helper import lookup as __getattr__`.
        .write("aliased/helper.py", "def lookup(name: str) -> int:\n    return 3\n")
        .write("aliased/__init__.py", "from .helper import lookup as __getattr__\n")
        .write("aliased/sub.py", "W = 4\n")
        .write("use_alias.py", "import aliased\n\nVAL = aliased.sub\n")
        // 5. Reach walk with `TYPE_CHECKING` attr binding + `relative-imports = ["rpkg"]`.
        .write(
            "rpkg/__init__.py",
            "from typing import TYPE_CHECKING\n\nif TYPE_CHECKING:\n    sub = 1\n",
        )
        .write("rpkg/sub.py", "S = 5\n")
        .write("rpkg/use.py", "from rpkg import sub\n");

    let (_, out, err) = p.heki(&["check", "--output-format", "json"]);
    assert!(!out.is_empty(), "{err}");
    let diags: Vec<Value> = serde_json::from_str(&out).unwrap();
    assert!(
        diags
            .iter()
            .all(|d| !(d["rule_code"] == "IMP201" && d["certainty"] == "exact")),
        "none of these 5 ambiguous cases may claim exact IMP201: {diags:#?}"
    );
    for path in [
        "relpkg/a.py",
        "use_chained.py",
        "use_alias.py",
        "rpkg/use.py",
    ] {
        assert!(
            diags.iter().any(|d| d["path"] == path
                && d["rule_code"] == "IMP201"
                && d["certainty"] == "heuristic"),
            "expected heuristic IMP201 for {path} in {diags:#?}"
        );
    }
    // Unresolved `__getattr__` produces no IMP201 on `use_unres.py` (`PackageOrSubmodule`).
    assert!(
        diags
            .iter()
            .all(|d| !(d["path"] == "use_unres.py" && d["rule_code"] == "IMP201")),
        "{diags:#?}"
    );
}

#[test]
fn imp201_exactness_guards_reexports_rebound_receivers_hooks_and_breach_reasons() {
    let p = project(
        "imp201_exactness_guards_v2",
        r#"
[[tool.heki.import-boundaries]]
name = "reexport-guard"
importers = ["use_reexport"]
forbid-imports = ["reexp.sub"]
module-reads = "report"

[[tool.heki.import-boundaries]]
name = "rebound-loader"
importers = ["use_loader"]
forbid-imports = ["reexp.sub"]

[[tool.heki.import-boundaries]]
name = "late-star-hook"
importers = ["use_late"]
forbid-imports = ["late.sub"]

[[tool.heki.import-boundaries]]
name = "plain-star-reexport"
importers = ["use_plain"]
forbid-imports = ["plain.sub"]

[[tool.heki.import-boundaries]]
name = "reason-mismatch"
importers = ["use_reason"]
relative-imports = ["reason"]
forbid-imports = ["reason.*"]
"#,
    );
    // 1. Re-exported module read through a package `__getattr__` hook stays heuristic.
    p.write(
        "reexp/__init__.py",
        "def __getattr__(name: str) -> int:\n    return {\"sub\": 3}[name]\n",
    )
    .write("reexp/sub.py", "X = 1\n")
    .write("reexp/util.py", "from reexp import sub as exported\n")
    .write("use_reexport.py", "from reexp.util import exported\n")
    // 2. Conditionally rebound dynamic import receiver (`if not TYPE_CHECKING: loader = Other()`).
    .write(
        "use_loader.py",
        "import importlib as loader\nfrom typing import TYPE_CHECKING\n\n\n\
         class Other:\n    def import_module(self, name: str) -> int:\n        return 42\n\n\n\
         if not TYPE_CHECKING:\n    loader = Other()\n\n\n\
         def run() -> object:\n    return loader.import_module(\"reexp.sub\")\n",
    )
    // 3. Hook rejecting `sub` overridden by a late star import exporting another `__getattr__`.
    .write(
        "late/util.py",
        "__all__ = [\"__getattr__\"]\n\n\ndef __getattr__(name: str) -> int:\n    return {\"sub\": 3}[name]\n",
    )
    .write(
        "late/__init__.py",
        "def __getattr__(name: str) -> int:\n    raise AttributeError(name)\n\nfrom .util import *\n",
    )
    .write("late/sub.py", "Y = 2\n")
    .write("use_late.py", "from late import sub\n")
    // 4. Ordinary star-re-exporting package without `__getattr__` keeps exact IMP201.
    .write("plain/other.py", "__all__ = [\"A\"]\nA = 1\n")
    .write("plain/__init__.py", "from .other import *\n")
    .write("plain/sub.py", "Z = 3\n")
    .write("use_plain.py", "from plain import sub\n")
    // 5. Differing breach reasons (`Absolute` for `reason` vs `Forbidden` for `reason.sub`).
    .write(
        "reason/__init__.py",
        "from typing import TYPE_CHECKING\n\nif TYPE_CHECKING:\n    sub = 1\n",
    )
    .write("reason/sub.py", "W = 4\n")
    .write("use_reason.py", "from reason import sub\n");

    let (_, out, err) = p.heki(&["check", "--output-format", "json"]);
    assert!(!out.is_empty(), "{err}");
    let diags: Vec<Value> = serde_json::from_str(&out).unwrap();
    // Only `use_plain.py` may be an exact IMP201.
    let exact_paths: Vec<&str> = diags
        .iter()
        .filter(|d| d["rule_code"] == "IMP201" && d["certainty"] == "exact")
        .filter_map(|d| d["path"].as_str())
        .collect();
    assert_eq!(exact_paths, vec!["use_plain.py"], "{diags:#?}");
    // Re-exported hook read and differing breach reasons stay heuristic.
    for path in ["use_reexport.py", "use_reason.py"] {
        assert!(
            diags.iter().any(|d| d["path"] == path
                && d["rule_code"] == "IMP201"
                && d["certainty"] == "heuristic"),
            "expected heuristic IMP201 for {path} in {diags:#?}"
        );
    }
    // Rebound receiver and late-star-overridden hook produce no IMP201 under default unresolved.
    for path in ["use_loader.py", "use_late.py"] {
        assert!(
            diags
                .iter()
                .all(|d| !(d["path"] == path && d["rule_code"] == "IMP201")),
            "expected no IMP201 for {path} in {diags:#?}"
        );
    }

    // 6. Root package `__init__.py` with unresolved `__getattr__` hook keeps `from . import sub` open.
    let root = project(
        "imp201_root_pkg_hook",
        r#"
[[tool.heki.import-boundaries]]
name = "root-sub"
importers = ["use"]
forbid-imports = ["sub"]
"#,
    );
    root.write(
        "__init__.py",
        "def __getattr__(name: str) -> int:\n    return {\"sub\": 3}[name]\n",
    )
    .write("sub.py", "X = 1\n")
    .write("use.py", "from . import sub\n");
    let (_, root_out, root_err) = root.heki(&["check", "--output-format", "json"]);
    assert!(!root_out.is_empty(), "{root_err}");
    let root_diags: Vec<Value> = serde_json::from_str(&root_out).unwrap();
    assert!(
        root_diags
            .iter()
            .all(|d| !(d["rule_code"] == "IMP201" && d["certainty"] == "exact")),
        "root __getattr__ hook must not produce exact IMP201: {root_diags:#?}"
    );
}

#[test]
fn imp201_exactness_guards_reexported_loader_excluded_reach_subscript_and_bound_submodules() {
    let p = project(
        "imp201_exactness_guards_v3",
        r#"
[[tool.heki.import-boundaries]]
name = "reexported-loader"
importers = ["use_reexp_loader"]
forbid-imports = ["target.sub"]

[[tool.heki.import-boundaries]]
name = "excluded-reach-sub"
importers = ["use_reach"]
forbid-imports = ["json"]
reach = "all"
exclude = [{ importer = "use_reach", imported = "rhook.sub" }]

[[tool.heki.import-boundaries]]
name = "subscript-hook-read"
importers = ["use_sub_read"]
forbid-imports = ["shook.sub"]
module-reads = "report"

[[tool.heki.import-boundaries]]
name = "bound-sub-after-hook"
importers = ["use_bound"]
forbid-imports = ["bhook"]
"#,
    );
    // 1. Re-exported conditionally rebound loader in `loader_lib.py`.
    p.write("target/__init__.py", "")
        .write("target/sub.py", "X = 1\n")
        .write(
            "loader_lib.py",
            "from importlib import import_module as load\nfrom typing import TYPE_CHECKING\n\n\
             if not TYPE_CHECKING:\n    load = lambda name: 42\n",
        )
        .write(
            "use_reexp_loader.py",
            "from loader_lib import load\n\n\ndef run() -> object:\n    return load(\"target.sub\")\n",
        )
        // 2. Excluded submodule `rhook.sub` on `reach = "all"` through ambiguous hook.
        .write(
            "rhook/__init__.py",
            "import json\n\n\ndef __getattr__(name: str) -> int:\n    raise AttributeError(f\"not found: {name}\")\n",
        )
        .write("rhook/sub.py", "Y = 2\n")
        .write("use_reach.py", "from rhook import sub\n")
        // 3. Hook-intercepted module read flowing through a list subscript (`mods[0]`).
        .write(
            "shook/__init__.py",
            "def __getattr__(name: str) -> int:\n    if name == \"sub\":\n        return 42\n    raise AttributeError(name)\n",
        )
        .write("shook/sub.py", "Z = 3\n")
        .write(
            "use_sub_read.py",
            "import shook\n\n\ndef get() -> object:\n    mods = [shook.sub]\n    return mods[0]\n",
        )
        // 4. Plain hook serving `sub` followed by `import bhook.sub` binding the submodule.
        .write(
            "bhook/__init__.py",
            "def __getattr__(name: str) -> int:\n    if name == \"sub\":\n        return 42\n    raise AttributeError(name)\n\n\
             import bhook.sub\n",
        )
        .write("bhook/sub.py", "W = 4\n")
        .write("use_bound.py", "from bhook import sub\n");

    let (_, out, err) = p.heki(&["check", "--output-format", "json"]);
    assert!(!out.is_empty(), "{err}");
    let diags: Vec<Value> = serde_json::from_str(&out).unwrap();
    assert!(
        diags
            .iter()
            .all(|d| !(d["rule_code"] == "IMP201" && d["certainty"] == "exact")),
        "none of these 4 cases may emit exact IMP201: {diags:#?}"
    );
    // Re-exported rebound loader and excluded reach step must emit no IMP201 at all.
    for path in ["use_reexp_loader.py", "use_reach.py"] {
        assert!(
            diags
                .iter()
                .all(|d| !(d["path"] == path && d["rule_code"] == "IMP201")),
            "expected no IMP201 for {path}: {diags:#?}"
        );
    }
    // Both subscript read and bound-submodule hook stay heuristic IMP201.
    for path in ["use_sub_read.py", "use_bound.py"] {
        assert!(
            diags.iter().any(|d| d["path"] == path
                && d["rule_code"] == "IMP201"
                && d["certainty"] == "heuristic"),
            "expected heuristic IMP201 for {path}: {diags:#?}"
        );
    }
}

#[test]
fn imp201_exactness_guards_before_hook_reach_same_name_child_hook_reexport_and_external_star() {
    let p = project(
        "imp201_exactness_guards_v4",
        r#"
[[tool.heki.import-boundaries]]
name = "before-hook-reach"
importers = ["use_bh"]
forbid-imports = ["bh.sub", "bh_dep"]
reach = "import-time"

[[tool.heki.import-boundaries]]
name = "same-name-child"
importers = ["use_same"]
forbid-imports = ["same.sub.*"]

[[tool.heki.import-boundaries]]
name = "reexport-via-hook"
importers = ["use_reexp_val", "use_reexp_call"]
forbid-imports = ["unrelated.secret", "unrelated.target"]
module-reads = "report"

[[tool.heki.import-boundaries]]
name = "ext-star-shadow"
importers = ["use_ext_star"]
forbid-imports = ["unrelated.target"]
"#,
    );
    // 1. Before-hook `reach = "import-time"` must stay heuristic for `bh.sub` and `bh_dep`.
    p.write("bh_early.py", "X = 1\n")
        .write("bh_dep.py", "Y = 2\n")
        .write(
            "bh/__init__.py",
            "import bh_early\n\n\ndef __getattr__(name: str) -> int:\n    if name == \"sub\":\n        return 42\n    raise AttributeError(name)\n",
        )
        .write("bh/sub.py", "import bh_dep\n")
        .write("use_bh.py", "from bh import sub\n")
        // 2. Same-named child `same/sub/sub.py` beside `same/__init__.py` hook returning 42.
        .write(
            "same/__init__.py",
            "def __getattr__(name: str) -> int:\n    return {\"sub\": 42}[name]\n",
        )
        .write("same/sub/__init__.py", "")
        .write("same/sub/sub.py", "Z = 3\n")
        .write("use_same.py", "from same import sub\n")
        // 3. Hook-intercepted receiver re-exporting unrelated module and `import_module`.
        .write("unrelated/__init__.py", "")
        .write("unrelated/secret.py", "S = 1\n")
        .write("unrelated/target.py", "T = 2\n")
        .write(
            "hreexp/__init__.py",
            "class Dummy:\n    secret = 42\n    def import_module(self, name: str) -> int:\n        return 42\n\n\ndef __getattr__(name: str) -> Dummy:\n    return Dummy()\n",
        )
        .write(
            "hreexp/sub.py",
            "from importlib import import_module\nfrom unrelated import secret\n",
        )
        .write(
            "use_reexp_val.py",
            "import hreexp\n\nVAL = hreexp.sub.secret\n",
        )
        .write(
            "use_reexp_call.py",
            "import hreexp\n\n\ndef run() -> object:\n    return hreexp.sub.import_module(\"unrelated.target\")\n",
        )
        // 4. External star import (`from json import *`) shadowing `dumps`.
        .write(
            "use_ext_star.py",
            "from importlib import import_module as dumps\nfrom json import *\n\n\ndef run() -> object:\n    return dumps(\"unrelated.target\")\n",
        );

    let (_, out, err) = p.heki(&["check", "--output-format", "json"]);
    assert!(!out.is_empty(), "{err}");
    let diags: Vec<Value> = serde_json::from_str(&out).unwrap();
    assert!(
        diags
            .iter()
            .all(|d| !(d["rule_code"] == "IMP201" && d["certainty"] == "exact")),
        "none of these 4 cases may emit exact IMP201: {diags:#?}"
    );
    // Same-name child, hooked re-exported loader call, and external star shadow emit no IMP201.
    for path in ["use_same.py", "use_reexp_call.py", "use_ext_star.py"] {
        assert!(
            diags
                .iter()
                .all(|d| !(d["path"] == path && d["rule_code"] == "IMP201")),
            "expected no IMP201 for {path}: {diags:#?}"
        );
    }
    // Before-hook reach and hooked value re-export stay heuristic IMP201.
    for path in ["use_bh.py", "use_reexp_val.py"] {
        assert!(
            diags.iter().any(|d| d["path"] == path
                && d["rule_code"] == "IMP201"
                && d["certainty"] == "heuristic"),
            "expected heuristic IMP201 for {path}: {diags:#?}"
        );
    }
}

#[test]
fn imp201_exactness_open_premises_hooks_derived_values_and_rebound_imports() {
    let p = project(
        "imp201_exactness_guards_v5",
        r#"
[tool.heki.lint.per-file-ignores]
"use_suppressed.py" = ["IMP201"]

[[tool.heki.import-boundaries]]
name = "plain-reject"
importers = ["use_reject", "use_suppressed"]
forbid-imports = ["prej.real_sub"]
module-reads = "report"

[[tool.heki.import-boundaries]]
name = "before-hook-own-reach"
importers = ["use_bh_own"]
allow-imports = ["bh2", "bh2_early", "bh2.sub"]
relative-imports = ["bh2.sub"]
reach = "import-time"

[[tool.heki.import-boundaries]]
name = "derived-hook-reads"
importers = ["use_derived"]
forbid-imports = ["unrelated.secret"]
module-reads = "report"

[[tool.heki.import-boundaries]]
name = "project-rebind"
importers = ["use_alias_rebind", "use_star_rebind"]
forbid-imports = ["unrelated.secret"]
"#,
    );
    // 1. Plain lazy `__getattr__` proven to reject `real_sub` stays exact IMP201 (and suppression
    // skips emitting it).
    p.write(
        "prej/__init__.py",
        "def __getattr__(name: str) -> int:\n    \
         if name == \"other\":\n        return 1\n    \
         raise AttributeError(name)\n",
    )
    .write("prej/other.py", "O = 1\n")
    .write("prej/real_sub.py", "R = 2\n")
    .write("use_reject.py", "import prej\nfrom prej import real_sub\nVAL = prej.real_sub\n")
    .write(
        "use_suppressed.py",
        "import prej\nfrom prej import real_sub\nVAL = prej.real_sub\n",
    )
    // 2. Before-hook `reach = "import-time"` where the importer's own site triggers a name ban.
    .write("bh2_early.py", "E = 1\n")
    .write(
        "bh2/__init__.py",
        "import bh2_early\n\n\ndef __getattr__(name: str) -> int:\n    \
         if name == \"sub\":\n        return 42\n    raise AttributeError(name)\n",
    )
    .write("bh2/sub.py", "X = 1\n")
    .write("use_bh_own.py", "from bh2 import sub\n")
    // 3. Derived-from-hook flows through `getattr`, dict literal, dict unpack, and `Phi`.
    .write("unrelated/__init__.py", "")
    .write("unrelated/secret.py", "S = 1\n")
    .write(
        "hpack/__init__.py",
        "class Dummy:\n    secret = 42\n\n\ndef __getattr__(name: str) -> Dummy:\n    return Dummy()\n",
    )
    .write("hpack/sub.py", "from unrelated import secret\n")
    .write(
        "use_derived.py",
        "import hpack\nimport importlib\n\n\ndef via_getattr() -> object:\n    return getattr(hpack, \"sub\").secret\n\n\n\
         def via_dict(flag: bool) -> object:\n    d = {\"k\": hpack.sub}\n    u = {**d}\n    \
         m = u[\"k\"] if flag else hpack.sub\n    return m.secret\n\n\n\
         def via_param_and_unpacked(name: str, loader: object = importlib, *args: object) -> object:\n    \
         loader.import_module(\"unrelated.secret\")\n    return __import__(name, *args)\n",
    )
    // 4. Cross-module alias rebind and project star-import rebind of `importlib`.
    .write(
        "use_alias_rebind.py",
        "import importlib\n\n\ndef run() -> object:\n    return importlib.import_module(\"unrelated.secret\")\n",
    )
    .write(
        "mutator.py",
        "import use_alias_rebind\n\n\nclass Fake:\n    def import_module(self, n: str) -> int:\n        return 0\n\n\n\
         use_alias_rebind.importlib = Fake()\n",
    )
    .write(
        "rebind_mod.py",
        "class Fake:\n    def import_module(self, n: str) -> int:\n        return 0\n\n\nimportlib = Fake()\n",
    )
    .write(
        "use_star_rebind.py",
        "import importlib\nfrom rebind_mod import *\n\n\ndef run() -> object:\n    return importlib.import_module(\"unrelated.secret\")\n",
    );

    let (_, out, err) = p.heki(&["check", "--output-format", "json"]);
    assert!(!out.is_empty(), "{err}");
    let diags: Vec<Value> = serde_json::from_str(&out).unwrap();
    assert!(
        diags.iter().any(|d| d["path"] == "use_reject.py"
            && d["rule_code"] == "IMP201"
            && d["certainty"] == "exact"),
        "plain hook rejecting `real_sub` should stay exact IMP201: {diags:#?}"
    );
    assert!(
        diags.iter().all(|d| d["path"] != "use_suppressed.py"),
        "suppressed IMP201 should not be emitted: {diags:#?}"
    );
    assert!(
        diags.iter().any(|d| d["path"] == "use_bh_own.py"
            && d["rule_code"] == "IMP201"
            && d["certainty"] == "heuristic"),
        "before-hook reach on own site must stay heuristic: {diags:#?}"
    );
    assert!(
        diags
            .iter()
            .filter(|d| d["path"] == "use_derived.py" && d["rule_code"] == "IMP201")
            .all(|d| d["certainty"] == "heuristic"),
        "derived-from-hook module reads must stay heuristic: {diags:#?}"
    );
    for path in ["use_alias_rebind.py", "use_star_rebind.py"] {
        assert!(
            diags
                .iter()
                .all(|d| !(d["path"] == path && d["rule_code"] == "IMP201")),
            "rebound importlib must not emit IMP201 for {path}: {diags:#?}"
        );
    }

    // `dump-open-premises` records open premises on heuristic module-read IMP201 diagnostics.
    let (code, op_out, op_err) = p.heki(&["dump-open-premises"]);
    assert_eq!(code, 0, "{op_err}");
    let open_json: Value = serde_json::from_str(&op_out).unwrap();
    let open_reports = open_json["reports"].as_array().unwrap();
    assert!(
        open_reports
            .iter()
            .any(|r| r["path"] == "use_derived.py"
                && !r["open_premises"].as_array().unwrap().is_empty()),
        "expected open_premises for heuristic module read: {open_reports:#?}"
    );
}

#[test]
fn imp201_exactness_guards_reexports_aliases_const_getattr_excluded_hook_and_explicit_loads() {
    let p = project(
        "imp201_exactness_guards_v6",
        r#"
[[tool.heki.import-boundaries]]
name = "hook-indirect"
importers = ["use_bridge", "use_alias", "use_const_getattr"]
forbid-imports = ["unrelated.secret"]

[[tool.heki.import-boundaries]]
name = "before-hook-excl"
importers = ["use_bh_excl"]
forbid-imports = ["bh3_helper"]
exclude = [{ importer = "use_bh_excl", imported = "bh3" }]
reach = "import-time"

[[tool.heki.import-boundaries]]
name = "explicit-load-exact"
importers = ["use_explicit_sub", "use_root_importlib", "use_root_rel"]
forbid-imports = ["unrelated.secret", "unrelated"]
module-reads = "report"
"#,
    );
    // Root `__init__.py` hook serving `importlib` must NOT suppress `from importlib import ...`.
    p.write(
        "__init__.py",
        "def __getattr__(name: str) -> int:\n    if name == \"importlib\":\n        return 42\n    raise AttributeError(name)\n",
    )
    .write("unrelated/__init__.py", "")
    .write("unrelated/secret.py", "S = 1\n")
    .write(
        "hooks/__init__.py",
        "class Dummy:\n    def import_module(self, name: str) -> int:\n        return 42\n\n\n\
         def __getattr__(name: str) -> Dummy:\n    return Dummy()\n",
    )
    .write("hooks/sub.py", "from importlib import import_module\n")
    // 1. Re-exported hooked attribute (`bridge.sub.import_module`).
    .write("bridge.py", "from hooks import sub\n")
    .write(
        "use_bridge.py",
        "import bridge\n\n\ndef run() -> object:\n    return bridge.sub.import_module(\"unrelated.secret\")\n",
    )
    // 2. Module-level alias of hooked import (`loader = sub`).
    .write(
        "use_alias.py",
        "from hooks import sub\nloader = sub\n\n\ndef run() -> object:\n    return loader.import_module(\"unrelated.secret\")\n",
    )
    // 3. `getattr(hooks, S)` with module-level string constant `S = "sub"`.
    .write(
        "use_const_getattr.py",
        "import hooks\nS = \"sub\"\n\n\ndef run() -> object:\n    return getattr(hooks, S).import_module(\"unrelated.secret\")\n",
    )
    // 4. Before-hook reach with excluded package pair (`use_bh_excl -> bh3`).
    .write("bh3_helper.py", "H = 1\n")
    .write(
        "bh3/__init__.py",
        "import bh3_helper\n\n\ndef __getattr__(name: str) -> int:\n    \
         if name == \"core\":\n        return 42\n    raise AttributeError(name)\n",
    )
    .write("bh3/core/__init__.py", "")
    .write("use_bh_excl.py", "from bh3 import core\n")
    // 5. Explicit `from hooks.sub import import_module` and stdlib `from importlib import ...`
    // stay exact IMP201 even when `hooks` and root `__init__.py` define `__getattr__`.
    .write(
        "use_explicit_sub.py",
        "from hooks.sub import import_module\n\n\ndef run() -> object:\n    return import_module(\"unrelated.secret\")\n",
    )
    .write(
        "use_root_importlib.py",
        "from importlib import import_module\n\n\ndef run() -> object:\n    return import_module(\"unrelated.secret\")\n",
    )
    .write(
        "use_root_rel.py",
        "from . import unrelated\nVAL = unrelated\n",
    );

    let (_, out, err) = p.heki(&["check", "--output-format", "json"]);
    assert!(!out.is_empty(), "{err}");
    let diags: Vec<Value> = serde_json::from_str(&out).unwrap();
    for path in ["use_bridge.py", "use_alias.py", "use_const_getattr.py"] {
        assert!(
            diags
                .iter()
                .all(|d| !(d["path"] == path && d["rule_code"] == "IMP201")),
            "hooked loader in {path} must not emit IMP201: {diags:#?}"
        );
    }
    assert!(
        diags
            .iter()
            .filter(|d| d["path"] == "use_bh_excl.py" && d["rule_code"] == "IMP201")
            .all(|d| d["certainty"] == "heuristic"),
        "before-hook reach with excluded package pair must stay heuristic: {diags:#?}"
    );
    for path in ["use_explicit_sub.py", "use_root_importlib.py"] {
        assert!(
            diags.iter().any(|d| d["path"] == path
                && d["rule_code"] == "IMP201"
                && d["certainty"] == "exact"),
            "explicit load in {path} must stay exact IMP201: {diags:#?}"
        );
    }

    // 6. Bare global `importlib` inside a package defining `__getattr__`, package binding
    // shadowing a sibling submodule, dotted module alias through a hook, named allowance on a
    // before-hook reach path, and cyclic alias hop cap.
    let p2 = project(
        "imp201_exactness_guards_v7",
        r#"
[[tool.heki.import-boundaries]]
name = "lazy-pkg-own-import"
importers = ["lazypkg"]
forbid-imports = ["unrelated.secret"]

[[tool.heki.import-boundaries]]
name = "shadowed-sub-and-dotted-alias"
importers = ["use_shadow", "use_dotted", "use_cyc"]
forbid-imports = ["unrelated.secret"]

[[tool.heki.import-boundaries]]
name = "before-hook-named-allow"
importers = ["use_bh_allow"]
allow-imports = ["bh4.s*"]
forbid-imports = ["json"]
reach = "all"
"#,
    );
    p2.write("unrelated/__init__.py", "")
        .write("unrelated/secret.py", "S = 1\n")
        .write(
            "lazypkg/__init__.py",
            "import importlib\n\n\ndef __getattr__(name: str) -> object:\n    \
             return importlib.import_module(\"unrelated.secret\")\n",
        )
        .write(
            "shad/__init__.py",
            "class Other:\n    def import_module(self, n: str) -> int:\n        return 42\n\n\nsub = Other()\n",
        )
        .write("shad/sub.py", "from importlib import import_module\n")
        .write(
            "use_shadow.py",
            "from shad import sub\n\n\ndef run() -> object:\n    return sub.import_module(\"unrelated.secret\")\n",
        )
        .write(
            "dhooks/__init__.py",
            "class Dummy:\n    def import_module(self, n: str) -> int:\n        return 42\n\n\n\
             def __getattr__(name: str) -> Dummy:\n    return Dummy()\n",
        )
        .write("dhooks/sub.py", "from importlib import import_module\n")
        .write(
            "use_dotted.py",
            "import dhooks\nloader = dhooks.sub.import_module\n\n\n\
             def run() -> object:\n    return loader(\"unrelated.secret\")\n",
        )
        .write("cyc_a.py", "from cyc_b import load\n")
        .write("cyc_b.py", "from cyc_a import load\n")
        .write(
            "use_cyc.py",
            "from cyc_a import load\n\n\ndef run() -> object:\n    return load(\"unrelated.secret\")\n",
        )
        .write("bh4_helper.py", "import json\n")
        .write(
            "bh4/__init__.py",
            "import bh4_helper\n\n\ndef __getattr__(name: str) -> int:\n    \
             if name == \"sub\":\n        return 42\n    raise AttributeError(name)\n",
        )
        .write("bh4/sub.py", "X = 1\n")
        .write("use_bh_allow.py", "from bh4 import sub\n");

    let (_, out2, err2) = p2.heki(&["check", "--output-format", "json"]);
    assert!(!out2.is_empty(), "{err2}");
    let diags2: Vec<Value> = serde_json::from_str(&out2).unwrap();
    assert!(
        diags2.iter().any(|d| d["path"] == "lazypkg/__init__.py"
            && d["rule_code"] == "IMP201"
            && d["certainty"] == "exact"),
        "bare global importlib inside __getattr__ package must emit exact IMP201: {diags2:#?}"
    );
    for path in ["use_shadow.py", "use_dotted.py", "use_cyc.py"] {
        assert!(
            diags2
                .iter()
                .all(|d| !(d["path"] == path && d["rule_code"] == "IMP201")),
            "shadowed/hooked loader in {path} must not emit IMP201: {diags2:#?}"
        );
    }
    assert!(
        diags2
            .iter()
            .filter(|d| d["path"] == "use_bh_allow.py" && d["rule_code"] == "IMP201")
            .all(|d| d["certainty"] == "heuristic"),
        "named allowance on before-hook reach path must stay heuristic: {diags2:#?}"
    );

    // 7. External star-import shadow (`from math import *` + `pkg/sin.py`), hook uncertainty across
    // function/method returns, star re-exports (`from bridge import *`), iterator flow (`for x in
    // [dhooks.sub]`), and ancestor hop cut against owning hook package (`outer.pkg`).
    let p3 = project(
        "imp201_exactness_guards_v8",
        r#"
[[tool.heki.import-boundaries]]
name = "star-shadow"
importers = ["use_star_sin"]
entry-packages = ["starpkg"]
module-reads = "report"

[[tool.heki.import-boundaries]]
name = "fn-ret-and-star-reexport"
importers = ["use_fn_ret", "use_facade", "use_iter"]
forbid-imports = ["hret.sub", "unrelated.secret"]
module-reads = "report"

[[tool.heki.import-boundaries]]
name = "outer-pkg-before-hook"
importers = ["use_outer"]
forbid-imports = ["outer_dep"]
exclude = [{ importer = "use_outer", imported = "outer.pkg" }]
reach = "import-time"
"#,
    );
    p3.write("starpkg/__init__.py", "from math import *\n")
        .write("starpkg/sin.py", "X = 1\n")
        .write("use_star_sin.py", "from starpkg import sin\nVAL = sin\n")
        .write("unrelated/__init__.py", "")
        .write("unrelated/secret.py", "S = 1\n")
        .write(
            "hret/__init__.py",
            "class Dummy:\n    def import_module(self, n: str) -> int:\n        return 42\n\n\n\
             def __getattr__(name: str) -> Dummy:\n    return Dummy()\n",
        )
        .write("hret/sub.py", "from importlib import import_module\n")
        .write(
            "use_fn_ret.py",
            "import hret\n\n\ndef get_sub() -> object:\n    return hret.sub\n\n\n\
             class Box:\n    def get(self) -> object:\n        return hret.sub\n\n\n\
             V1 = get_sub()\nV2 = Box().get()\n",
        )
        .write("sbridge.py", "from hret import sub\n")
        .write("sfacade.py", "from sbridge import *\n")
        .write("use_facade.py", "from sfacade import sub\nVAL = sub\n")
        .write(
            "use_iter.py",
            "import hret\n\n\ndef run() -> object:\n    for loader in [hret.sub]:\n        \
             return loader.import_module(\"unrelated.secret\")\n",
        )
        .write("outer_dep.py", "D = 1\n")
        .write("outer_early.py", "E = 1\n")
        .write("outer/__init__.py", "import outer_dep\n")
        .write(
            "outer/pkg/__init__.py",
            "import outer_early\n\n\ndef __getattr__(name: str) -> int:\n    \
             if name == \"sub\":\n        return 42\n    raise AttributeError(name)\n",
        )
        .write("outer/pkg/sub.py", "Z = 1\n")
        .write("use_outer.py", "from outer.pkg import sub\n");

    let (_, out3, err3) = p3.heki(&["check", "--output-format", "json"]);
    assert!(!out3.is_empty(), "{err3}");
    let diags3: Vec<Value> = serde_json::from_str(&out3).unwrap();
    assert!(
        diags3
            .iter()
            .all(|d| !(d["rule_code"] == "IMP201" && d["certainty"] == "exact")),
        "none of these 5 cases may emit exact IMP201: {diags3:#?}"
    );
    assert!(
        diags3
            .iter()
            .all(|d| !(d["path"] == "use_iter.py" && d["target"] == "unrelated.secret")),
        "iterated hooked loader must not emit IMP201 for unrelated.secret: {diags3:#?}"
    );
    assert!(
        diags3.iter().any(|d| d["path"] == "use_outer.py"
            && d["rule_code"] == "IMP201"
            && d["certainty"] == "heuristic"),
        "ancestor hop cut against outer.pkg must stay heuristic: {diags3:#?}"
    );

    // 8. Conditional method rebind (`loader.import_module`), clean re-export (`clean_loader`),
    // builtin container forwarding (`d.get("k").import_module`), global container (`M["k"]`),
    // dynamic `getattr`, phi receiver, 10-hop alias chain, unpacked `__import__` level,
    // plain hook non-served submodule, transitive star-import shadows (`tstar -> helper -> math`,
    // `bstar -> helper`, non-shadowing `cstar`), and root-package star-import shadow.
    let p4 = project(
        "imp201_exactness_guards_v9",
        r#"
[[tool.heki.import-boundaries]]
name = "rebound-and-container-loaders"
importers = [
    "use_rebind",
    "use_clean_loader",
    "use_dict_get",
    "use_global_map",
    "use_dyn_getattr",
    "use_phi_loader",
    "use_chain",
    "use_unpack",
]
forbid-imports = ["unrelated.secret", "hcont.sub"]
module-reads = "report"

[[tool.heki.import-boundaries]]
name = "transitive-star-shadow"
importers = ["use_tstar", "use_bstar", "use_cstar", "use_bh_other", "use_bh_late", "use_exec_attr"]
entry-packages = ["tstar", "bstar", "cstar", "bh_other", "bh_late"]
forbid-imports = ["unrelated.secret"]
module-reads = "report"

[[tool.heki.effect-boundaries]]
name = "unpack-env"
scopes = ["use_unpack"]
forbid = ["reads-environment"]
"#,
    );
    p4.write("unrelated/__init__.py", "")
        .write("unrelated/secret.py", "S = 1\n")
        .write(
            "rebind_loader.py",
            "from importlib import import_module\n\n\
             if True:\n    import_module = lambda n: n\n",
        )
        .write(
            "use_rebind.py",
            "import rebind_loader\n\n\n\
             def run() -> object:\n    return rebind_loader.import_module(\"unrelated.secret\")\n",
        )
        .write("clean_loader.py", "from importlib import import_module\n")
        .write(
            "use_clean_loader.py",
            "import clean_loader\n\n\n\
             def run() -> object:\n    return clean_loader.import_module(\"unrelated.secret\")\n",
        )
        .write(
            "hcont/__init__.py",
            "class Dummy:\n    def import_module(self, n: str) -> int:\n        return 42\n\n\n\
             def __getattr__(name: str) -> Dummy:\n    return Dummy()\n",
        )
        .write("hcont/sub.py", "from importlib import import_module\n")
        .write(
            "use_dict_get.py",
            "import hcont\n\n\n\
             def run() -> object:\n    d = {\"k\": hcont.sub}\n    \
             return d.get(\"k\").import_module(\"unrelated.secret\")\n",
        )
        .write(
            "use_global_map.py",
            "import hcont\n\nM = {\"k\": hcont.sub}\n\n\n\
             def run() -> object:\n    return M[\"k\"]\n",
        )
        .write(
            "use_dyn_getattr.py",
            "import hcont\n\n\n\
             def run(attr: str) -> object:\n    return getattr(hcont, attr)\n",
        )
        .write(
            "use_phi_loader.py",
            "import clean_loader\n\n\n\
             def run(flag: bool) -> object:\n    \
             loader = clean_loader if flag else clean_loader\n    \
             return loader.import_module(\"unrelated.secret\")\n",
        )
        .write(
            "use_unpack.py",
            "def run(name: str, extra: tuple, kw: dict) -> object:\n    \
             a = __import__(name, {}, {}, [], *extra)\n    \
             b = __import__(name, **kw)\n    \
             return a, b\n",
        )
        .write("c9.py", "import unrelated.secret as m\n")
        .write("use_chain.py", "from c0 import m\nV = m\n")
        .write("tstar/__init__.py", "from .helper import *\n")
        .write("tstar/helper.py", "from math import *\n")
        .write("tstar/sin.py", "X = 1\n")
        .write("use_tstar.py", "from tstar import sin\nVAL = sin\n")
        .write("bstar/__init__.py", "from .helper import *\n")
        .write("bstar/helper.py", "sin = 1\n")
        .write("bstar/sin.py", "X = 1\n")
        .write("use_bstar.py", "from bstar import sin\nVAL = sin\n")
        .write("cstar/__init__.py", "from .helper import *\n")
        .write("cstar/helper.py", "OTHER = 1\n")
        .write("cstar/real.py", "X = 1\n")
        .write("use_cstar.py", "from cstar import real\n")
        .write(
            "bh_other/__init__.py",
            "def __getattr__(name: str) -> int:\n    \
             if name == \"sub\":\n        return 42\n    raise AttributeError(name)\n",
        )
        .write("bh_other/real_sub.py", "X = 1\n")
        .write("use_bh_other.py", "from bh_other import real_sub\n")
        .write(
            "bh_late/__init__.py",
            "def __getattr__(name: str) -> int:\n    \
             if name == \"sub\":\n        return 42\n    raise AttributeError(name)\n\n\
             from bh_late_src import *\n",
        )
        .write(
            "bh_late_src.py",
            "__all__ = [\"__getattr__\"]\n\n\ndef __getattr__(name: str) -> int:\n    return 99\n",
        )
        .write("bh_late/real_sub.py", "X = 1\n")
        .write("use_bh_late.py", "from bh_late import real_sub\n")
        .write(
            "use_exec_attr.py",
            "import importlib\nexec(\"\")\n\n\ndef run() -> object:\n    \
             fn = importlib.import_module\n    return fn(\"unrelated.secret\")\n",
        );
    for i in 0..9 {
        p4.write(&format!("c{i}.py"), &format!("from c{} import m\n", i + 1));
    }

    let (_, out4, err4) = p4.heki(&["check", "--output-format", "json"]);
    assert!(!out4.is_empty(), "{err4}");
    let _ = p4.heki(&["inspect", "use_unpack.run"]);
    let diags4: Vec<Value> = serde_json::from_str(&out4).unwrap();
    for path in ["use_clean_loader.py", "use_cstar.py", "use_bh_other.py"] {
        assert!(
            diags4.iter().any(|d| d["path"] == path
                && d["rule_code"] == "IMP201"
                && d["certainty"] == "exact"),
            "clean exact load in {path} must emit exact IMP201: {diags4:#?}"
        );
    }
    for path in [
        "use_rebind.py",
        "use_dict_get.py",
        "use_global_map.py",
        "use_dyn_getattr.py",
        "use_phi_loader.py",
        "use_chain.py",
        "use_tstar.py",
        "use_bstar.py",
        "use_bh_late.py",
    ] {
        assert!(
            diags4.iter().all(|d| !(d["path"] == path
                && d["rule_code"] == "IMP201"
                && d["certainty"] == "exact")),
            "open/shadowed/container case in {path} must not emit exact IMP201: {diags4:#?}"
        );
    }
    for path in ["use_rebind.py", "use_dict_get.py"] {
        assert!(
            diags4
                .iter()
                .all(|d| !(d["path"] == path && d["target"] == "unrelated.secret")),
            "rebound/forwarded loader in {path} must not emit IMP201 for unrelated.secret: {diags4:#?}"
        );
    }

    let p5 = project(
        "imp201_root_star_shadow",
        r#"
[[tool.heki.import-boundaries]]
name = "root-star-shadow"
importers = ["use_root_star", "use_abs_importlib"]
forbid-imports = ["sin", "unrelated.secret"]
"#,
    );
    p5.write("__init__.py", "from math import *\n")
        .write("unrelated/__init__.py", "")
        .write("unrelated/secret.py", "S = 1\n")
        .write("sin.py", "from importlib import import_module\n")
        .write(
            "use_root_star.py",
            "from . import sin\n\n\n\
             def run() -> object:\n    return sin.import_module(\"unrelated.secret\")\n\n\n\
             def local_run() -> object:\n    from . import sin as local_sin\n    \
             return local_sin.import_module(\"unrelated.secret\")\n",
        )
        .write(
            "use_abs_importlib.py",
            "import importlib\n\n\n\
             def run() -> object:\n    return importlib.import_module(\"unrelated.secret\")\n",
        );
    let (_, out5, err5) = p5.heki(&["check", "--output-format", "json"]);
    assert!(!out5.is_empty(), "{err5}");
    let diags5: Vec<Value> = serde_json::from_str(&out5).unwrap();
    assert!(
        diags5.iter().all(|d| !(d["path"] == "use_root_star.py"
            && d["rule_code"] == "IMP201"
            && d["certainty"] == "exact")),
        "root-package star-import shadow must not emit exact IMP201: {diags5:#?}"
    );
    assert!(
        diags5.iter().any(|d| d["path"] == "use_abs_importlib.py"
            && d["rule_code"] == "IMP201"
            && d["certainty"] == "exact"),
        "absolute `import importlib` must stay exact IMP201 even beside root __init__: {diags5:#?}"
    );

    // 9. Shadowed package attributes in dynamic import arguments (`pkg.sub.NAME`, `getattr`,
    // dotted alias, local `from`-import), dotted `import pkg.sub as loader` shadowed by
    // `pkg.__init__`, shadowed `sys.modules` mapping (`pkg.sub.modules['target']`), and
    // export-aware `__all__` star-import check.
    let p6 = project(
        "imp201_exactness_guards_v10",
        r#"
[[tool.heki.import-boundaries]]
name = "shadowed-args-alias-and-sys"
importers = ["use_arg_shadow", "use_dotted_alias", "use_sys_shadow"]
forbid-imports = ["target"]
module-reads = "report"

[[tool.heki.import-boundaries]]
name = "star-respects-all"
importers = ["use_estar"]
forbid-imports = ["estar.sub"]
"#,
    );
    p6.write("target.py", "T = 1\n")
        .write("pkg_arg/__init__.py", "class sub:\n    NAME = \"json\"\n")
        .write("pkg_arg/sub.py", "NAME = \"target\"\n")
        .write(
            "use_arg_shadow.py",
            "import importlib\nimport pkg_arg\n\n\n\
             def by_attr() -> object:\n    return importlib.import_module(pkg_arg.sub.NAME)\n\n\n\
             def by_getattr() -> object:\n    return importlib.import_module(getattr(pkg_arg, \"sub\").NAME)\n\n\n\
             def by_dotted_alias() -> object:\n    import pkg_arg.sub as s\n    \
             return importlib.import_module(s.NAME)\n\n\n\
             def by_from_import() -> object:\n    from pkg_arg import sub\n    \
             return importlib.import_module(sub.NAME)\n",
        )
        .write(
            "pkg_alias/__init__.py",
            "import pkg_alias.sub\n\n\nclass Fake:\n    \
             def import_module(self, n: str) -> int:\n        return 42\n\n\nsub = Fake()\n",
        )
        .write("pkg_alias/sub.py", "from importlib import import_module\n")
        .write(
            "use_dotted_alias.py",
            "import pkg_alias.sub as loader\n\n\n\
             def run() -> object:\n    return loader.import_module(\"target\")\n",
        )
        .write(
            "pkg_sys/__init__.py",
            "class sub:\n    modules = {\"target\": 42}\n",
        )
        .write("pkg_sys/sub.py", "from sys import modules\n")
        .write(
            "use_sys_shadow.py",
            "import pkg_sys\n\nV = pkg_sys.sub.modules[\"target\"]\n",
        )
        .write("estar/__init__.py", "from .other import *\n")
        .write("estar/other.py", "__all__ = [\"A\"]\nA = 1\nsub = 0\n")
        .write("estar/sub.py", "X = 1\n")
        .write("use_estar.py", "from estar import sub\n");
    let (_, out6, err6) = p6.heki(&["check", "--output-format", "json"]);
    assert!(!out6.is_empty(), "{err6}");
    let diags6: Vec<Value> = serde_json::from_str(&out6).unwrap();
    for path in [
        "use_arg_shadow.py",
        "use_dotted_alias.py",
        "use_sys_shadow.py",
    ] {
        assert!(
            diags6.iter().all(|d| !(d["path"] == path
                && d["rule_code"] == "IMP201"
                && d["certainty"] == "exact")),
            "shadowed case in {path} must not emit exact IMP201: {diags6:#?}"
        );
    }
    assert!(
        diags6.iter().any(|d| d["path"] == "use_estar.py"
            && d["rule_code"] == "IMP201"
            && d["certainty"] == "exact"),
        "star import excluding `sub` from __all__ must stay exact IMP201: {diags6:#?}"
    );

    // 10. Implicitly bound child submodules in star exports (`helpers` imports `.sub`, `pkg`
    // does `from helpers import *`), iterated shadowed import names (`for n in [pkg.sub.NAME]`),
    // intermediate shadowed attributes in global `import a.b.c as loader`, shadowed `getattr`
    // callee (`a.sub.getattr`), and absolute vs relative `package` argument provenance.
    let p7 = project(
        "imp201_exactness_guards_v11",
        r#"
[[tool.heki.import-boundaries]]
name = "implicit-star-and-deep-provenance"
importers = [
    "use_implicit_star",
    "use_iter_arg",
    "use_deep_alias",
    "use_ga_callee",
    "use_abs_pkg_arg",
    "use_rel_pkg_arg",
]
forbid-imports = ["star_pkg.sub", "target"]
module-reads = "report"
"#,
    );
    p7.write("target.py", "T = 1\n")
        .write("star_helpers/__init__.py", "from .sub import X\n")
        .write("star_helpers/sub.py", "X = 1\n")
        .write("star_pkg/__init__.py", "from star_helpers import *\n")
        .write("star_pkg/sub.py", "Y = 2\n")
        .write("use_implicit_star.py", "from star_pkg import sub\n")
        .write("pkg_arg/__init__.py", "class sub:\n    NAME = \"json\"\n")
        .write("pkg_arg/sub.py", "NAME = \"target\"\n")
        .write(
            "use_iter_arg.py",
            "import importlib\nimport pkg_arg\n\n\n\
             def run() -> None:\n    for name in [pkg_arg.sub.NAME]:\n        \
             importlib.import_module(name)\n",
        )
        .write(
            "deep_a/__init__.py",
            "import deep_a.b.c\n\n\n\
             class FakeC:\n    def import_module(self, n: str) -> int:\n        return 42\n\n\n\
             class FakeB:\n    c = FakeC()\n\n\nb = FakeB()\n",
        )
        .write("deep_a/b/__init__.py", "")
        .write("deep_a/b/c.py", "from importlib import import_module\n")
        .write(
            "use_deep_alias.py",
            "import deep_a.b.c as loader\n\n\n\
             def run() -> object:\n    return loader.import_module(\"target\")\n",
        )
        .write(
            "ga_pkg/__init__.py",
            "class sub:\n    @staticmethod\n    def getattr(obj: object, name: str) -> object:\n        \
             return print\n",
        )
        .write("ga_pkg/sub.py", "from builtins import getattr\n")
        .write(
            "use_ga_callee.py",
            "import importlib\nimport ga_pkg\n\n\n\
             def run() -> object:\n    fn = ga_pkg.sub.getattr\n    \
             imp = fn(importlib, \"import_module\")\n    return imp(\"target\")\n",
        )
        .write(
            "use_abs_pkg_arg.py",
            "import importlib\nimport pkg_arg\n\n\n\
             def run() -> object:\n    return importlib.import_module(\"target\", pkg_arg.sub.NAME)\n",
        )
        .write(
            "use_rel_pkg_arg.py",
            "import importlib\nimport pkg_arg\n\n\n\
             def run() -> object:\n    return importlib.import_module(\".target\", pkg_arg.sub.NAME)\n",
        );
    let (_, out7, err7) = p7.heki(&["check", "--output-format", "json"]);
    assert!(!out7.is_empty(), "{err7}");
    let diags7: Vec<Value> = serde_json::from_str(&out7).unwrap();
    for path in [
        "use_implicit_star.py",
        "use_iter_arg.py",
        "use_deep_alias.py",
        "use_ga_callee.py",
        "use_rel_pkg_arg.py",
    ] {
        assert!(
            diags7.iter().all(|d| !(d["path"] == path
                && d["rule_code"] == "IMP201"
                && d["certainty"] == "exact")),
            "shadowed/open case in {path} must not emit exact IMP201: {diags7:#?}"
        );
    }
    assert!(
        diags7.iter().any(|d| d["path"] == "use_abs_pkg_arg.py"
            && d["rule_code"] == "IMP201"
            && d["certainty"] == "exact"),
        "absolute dynamic import ignores package arg provenance and stays exact IMP201: {diags7:#?}"
    );

    // 11. Transitive late external star import rebinding a loader alias (`bridge` -> `from json
    // import *`, `lib` -> `from importlib import import_module as dumps; from bridge import *`),
    // shadowed module-lookup keys in `sys.modules[K]` and `getattr(pkg, K)`, and 2-hop transitive
    // project star shadow (`tstar2 -> h1 -> h2 -> math`).
    let p8 = project(
        "imp201_exactness_guards_v12",
        r#"
[[tool.heki.import-boundaries]]
name = "transitive-late-star-and-lookup-keys"
importers = [
    "use_late_bridge",
    "use_key_shadow",
    "use_tstar2",
    "use_star_target",
    "use_direct_dumps",
    "use_from_dumps",
]
forbid-imports = ["target", "tstar2.sin"]
module-reads = "report"
"#,
    );
    p8.write("target.py", "T = 1\n")
        .write("public.py", "P = 1\n")
        .write("bridge.py", "from json import *\n")
        .write("bridge_target.py", "TARGET = \"public\"\n")
        .write(
            "lib_rebind.py",
            "from importlib import import_module as dumps\nfrom bridge import *\n",
        )
        .write(
            "use_late_bridge.py",
            "import lib_rebind\n\n\ndef run() -> object:\n    return lib_rebind.dumps(\"target\")\n",
        )
        .write(
            "use_direct_dumps.py",
            "from importlib import import_module as dumps\nfrom bridge import *\n\n\
             TOP = dumps(\"target\")\n\n\n\
             def run() -> object:\n    return dumps(\"target\")\n",
        )
        .write(
            "use_from_dumps.py",
            "from lib_rebind import dumps\n\n\
             TOP = dumps(\"target\")\n\n\n\
             def run() -> object:\n    return dumps(\"target\")\n",
        )
        .write(
            "use_star_target.py",
            "import importlib\n\nTARGET = \"target\"\nfrom bridge_target import *\n\n\
             TOP = importlib.import_module(TARGET)\n\n\n\
             def run() -> object:\n    return importlib.import_module(TARGET)\n",
        )
        .write("shad/__init__.py", "class sub:\n    KEY = \"json\"\n")
        .write("shad/sub.py", "KEY = \"target\"\n")
        .write("pkg_k/__init__.py", "")
        .write("pkg_k/target.py", "X = 1\n")
        .write(
            "use_key_shadow.py",
            "import sys\nimport shad\nimport pkg_k\n\nK = shad.sub.KEY\n\n\n\
             def read_sys() -> object:\n    return sys.modules[K]\n\n\n\
             def read_ga() -> object:\n    return getattr(pkg_k, K)\n",
        )
        .write("tstar2/__init__.py", "from .h1 import *\n")
        .write("tstar2/h1.py", "from .h2 import *\n")
        .write("tstar2/h2.py", "from math import *\n")
        .write("tstar2/sin.py", "X = 1\n")
        .write("use_tstar2.py", "from tstar2 import sin\n");
    let (_, out8, err8) = p8.heki(&["check", "--output-format", "json"]);
    assert!(!out8.is_empty(), "{err8}");
    let diags8: Vec<Value> = serde_json::from_str(&out8).unwrap();
    assert!(
        diags8
            .iter()
            .all(|d| !(d["rule_code"] == "IMP201" && d["certainty"] == "exact")),
        "transitive late star rebind, star-overwritten targets, shadowed lookup keys, and 2-hop star shadow must not emit exact IMP201: {diags8:#?}"
    );
}
