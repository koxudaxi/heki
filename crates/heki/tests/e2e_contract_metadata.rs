//! The keys of a contract that tell a person or an agent what to do about a report, end to end:
//! `rationale` and `owner` in the output of `heki check` and `heki inspect --contracts`, and
//! `test-message`, the help of a report in test code.

mod common;

use common::Project;
use serde_json::{Value, json};
use std::collections::BTreeSet;

/// Each kind with the rule that reports it and the keys that make the contract.
const KINDS: [(&str, &str, &str); 8] = [
    (
        "write-owners",
        "MUT201",
        "targets = [\"shop.models.Order.status\"]\nallowed-writers = [\"shop.store.Store.*\"]",
    ),
    (
        "read-owners",
        "MUT203",
        "targets = [\"shop.models.Order.card\"]\nallowed-readers = [\"shop.store.Store.*\"]",
    ),
    (
        "call-owners",
        "MUT204",
        "targets = [\"shop.store.post\"]\nallowed-callers = [\"shop.store.Store.*\"]",
    ),
    (
        "effect-boundaries",
        "EFF201",
        "scopes = [\"*.taxed\"]\nforbid = [\"reads-environment\"]",
    ),
    (
        "readonly-returns",
        "MUT202",
        "producers = [\"shop.store.load_settings\"]",
    ),
    (
        "invalidation",
        "MUT208",
        "targets = [\"shop.models.Order.price\"]\ninvalidators = [\"shop.store.refresh\"]",
    ),
    (
        "import-boundaries",
        "IMP201",
        "importers = [\"*\"]\nforbid-imports = [\"shop.legacy\"]",
    ),
    (
        "walk-mirrors",
        "MUT209",
        "home = \"shop.store.walk\"\nmirrors = [\"shop.app.measure\", \"tests.test_app.measure\", \"tests.conftest.measure\", \"checks.check_app.measure\"]",
    ),
];

const MODELS: &str = "\
class Order:
    def __init__(self) -> None:
        self.status = \"new\"
        self.card = \"tok\"
        self.price = 1
";

const STORE: &str = "\
from shop.models import Order

_SETTINGS: dict[str, str] = {}


def load_settings() -> dict[str, str]:
    return _SETTINGS


def post(order: Order) -> int:
    return 1


def refresh() -> None:
    _SETTINGS.clear()


def walk(document: dict) -> list[object]:
    return [document.get(\"paths\"), document.get(\"components\")]


class Store:
    def pay(self, order: Order) -> int:
        order.status = \"paid\"
        return post(order)

    def charge(self, order: Order) -> str:
        return order.card

    def reprice(self, order: Order) -> None:
        order.price = 2
        refresh()
";

/// Code that breaks a contract of each kind.
const CROSSING: &str = "\
import os

import shop.legacy
from shop.models import Order
from shop.store import load_settings, post


def cancel(order: Order) -> None:
    order.status = \"cancelled\"


def receipt(order: Order) -> str:
    return order.card


def close(order: Order) -> int:
    return post(order)


def taxed() -> str:
    return os.environ[\"TAX\"]


def set_currency() -> None:
    load_settings()[\"currency\"] = \"EUR\"


def discount(order: Order) -> None:
    order.price = 0


def measure(document: dict) -> object:
    return document.get(\"paths\")
";

const EXAMPLES_ADVICE: &str = "When none does what this code means, add a function where the \
    contract allows it, or ask the contract's owner";

/// A project whose code in `files` breaks a contract of each kind.
fn shop(name: &str, config: &str, files: &[&str]) -> Project {
    let p = Project::new(name);
    p.write("heki.toml", config)
        .write("shop/__init__.py", "")
        .write("shop/legacy.py", "")
        .write("shop/models.py", MODELS)
        .write("shop/store.py", STORE);
    for file in files {
        p.write(file, CROSSING);
    }
    p
}

/// A table of each kind, named after it, with the keys `more` gives it.
fn tables(more: impl Fn(&str) -> String) -> String {
    let table = |(kind, _, keys): &(&str, &str, &str)| {
        format!(
            "[[{kind}]]\nname = \"the-{kind}\"\n{keys}\n{}\n",
            more(kind)
        )
    };
    KINDS.iter().map(table).collect()
}

fn diagnostics(p: &Project) -> Vec<Value> {
    let (code, out, err) = p.check(&["--output-format", "json"]);
    assert!(code == 0 || code == 1, "{code}: {out}\n{err}");
    serde_json::from_str(&out).unwrap_or_else(|e| panic!("{e}: {out}"))
}

/// The report of `rule` in the file `path`.
fn of<'d>(diags: &'d [Value], rule: &str, path: &str) -> &'d Value {
    (diags.iter())
        .find(|d| d["rule_code"] == rule && d["path"] == path)
        .unwrap_or_else(|| panic!("no {rule} in {path}: {diags:#?}"))
}

/// The lines `heki check` ends with after the row of each reported rule.
fn notes(p: &Project, args: &[&str]) -> Vec<String> {
    let (code, _, err) = p.check(args);
    assert!(code == 0 || code == 1, "{code}: {err}");
    let after_rows = err.lines().skip_while(|line| !line.contains("heki rule "));
    (after_rows.skip_while(|line| !line.is_empty()).skip(1))
        .map(str::to_owned)
        .collect()
}

#[test]
fn reports_of_every_kind_carry_the_owner_and_the_rationale() {
    let config = tables(|kind| format!("rationale = \"why {kind}\"\nowner = \"team {kind}\""));
    let p = shop("metadata_kinds", &config, &["shop/app.py"]);
    let diags = diagnostics(&p);
    for (kind, rule, _) in KINDS {
        assert_eq!(
            of(&diags, rule, "shop/app.py")["contracts"],
            json!([{
                "kind": kind,
                "name": format!("the-{kind}"),
                "rationale": format!("why {kind}"),
                "owner": format!("team {kind}"),
            }])
        );
    }
    // The text names each reported contract once, below the rows of the rules.
    let mut kinds = KINDS.map(|(kind, ..)| kind);
    kinds.sort_unstable();
    let expected: Vec<String> = (kinds.iter())
        .flat_map(|kind| {
            [
                format!("{kind} `the-{kind}`  owner: team {kind}"),
                format!("  why: why {kind}"),
            ]
        })
        .collect();
    assert_eq!(notes(&p, &[]), expected);
    // The concise output has one line for a report, and nothing on its contract.
    assert!(notes(&p, &["--output-format", "concise"]).is_empty());
    // `walk-mirrors` contracts have no allowing keys and are not in the summary.
    let (code, out, err) = p.heki(&["inspect", "--contracts", "--output-format", "json"]);
    assert_eq!(code, 0, "{err}");
    let report: Value = serde_json::from_str(&out).unwrap();
    let said: Vec<(&Value, &Value)> = (report["contracts"].as_array().unwrap().iter())
        .map(|c| (&c["rationale"], &c["owner"]))
        .collect();
    assert_eq!(said.len(), KINDS.len() - 1);
    for (contract, (rationale, owner)) in (report["contracts"].as_array().unwrap().iter()).zip(said)
    {
        let kind = contract["kind"].as_str().unwrap();
        assert_eq!(rationale, &json!(format!("why {kind}")));
        assert_eq!(owner, &json!(format!("team {kind}")));
    }
}

#[test]
fn a_test_message_is_the_help_of_every_report_in_test_code() {
    let config = tables(|kind| {
        format!("message = \"use the store\"\ntest-message = \"use the {kind} fixture.\"")
    });
    let tests = [
        "tests/test_app.py",
        "tests/conftest.py",
        "checks/check_app.py",
    ];
    let files = [&tests[..], &["shop/app.py"]].concat();
    let p = shop("metadata_tests", &config, &files);
    p.write("pytest.ini", "[pytest]\npython_files = check_*.py\n");
    let diags = diagnostics(&p);
    for (kind, rule, _) in KINDS {
        for path in tests {
            let d = of(&diags, rule, path);
            assert_eq!(d["help"], format!("use the {kind} fixture."), "{d:#}");
            assert!(d.get("allowed_examples").is_none(), "{d:#}");
        }
        let d = of(&diags, rule, "shop/app.py");
        let help = d["help"].as_str().unwrap();
        assert!(help.starts_with("use the store"), "{d:#}");
    }
    let write = of(&diags, "MUT201", "shop/app.py");
    assert_eq!(
        write["allowed_examples"],
        json!([{"fqn": "shop.store.Store.pay", "path": "shop/store.py"}])
    );
    // Neither a contract nor the end of the text says anything of a contract that states neither.
    assert_eq!(
        write["contracts"],
        json!([{"kind": "write-owners", "name": "the-write-owners"}])
    );
    assert!(notes(&p, &[]).is_empty());
    // Each output shows the same help.
    let (_, full, _) = p.check(&["--select", "MUT201"]);
    assert_eq!(
        full.matches("= help: use the write-owners fixture.\n")
            .count(),
        3,
        "{full}"
    );
    for format in ["github", "sarif"] {
        let (_, out, _) = p.check(&["--select", "MUT201", "--output-format", format]);
        assert!(out.contains("use the write-owners fixture."), "{out}");
    }
}

/// The report of an access without the lock of its contract, and that of a change an exception
/// leaves unannounced, have the texts of their contracts.
#[test]
fn a_lock_and_a_handled_exception_keep_the_texts_of_the_contract() {
    let texts =
        "rationale = \"threads\"\nowner = \"payments\"\ntest-message = \"use the fixture\"\n";
    let config = format!(
        "[[write-owners]]\nname = \"locked\"\ntargets = [\"shop.models.Order.status\"]\nguarded-by = \"shop.models.Order.lock\"\n{texts}\n[[invalidation]]\nname = \"announced\"\ntargets = [\"shop.models.Order.price\"]\ninvalidators = [\"shop.store.refresh\"]\n{texts}"
    );
    let models = format!("import threading\n\n\n{MODELS}        self.lock = threading.Lock()\n");
    let code = "\
from shop.models import Order
from shop.store import refresh


def cancel(order: Order, text: str) -> None:
    order.status = \"cancelled\"
    try:
        order.price = 1
        int(text)
        refresh()
    except Exception:
        pass
";
    let p = shop("metadata_lock", &config, &[]);
    p.write("shop/models.py", &models)
        .write("shop/app.py", code)
        .write("tests/test_app.py", code);
    let diags = diagnostics(&p);
    for (rule, name, says) in [
        (
            "MUT201",
            "locked",
            "holding no `shop.models.Order.lock`, the lock of `locked`",
        ),
        (
            "MUT208",
            "announced",
            "an exception after the write is handled at line 11",
        ),
    ] {
        for path in ["shop/app.py", "tests/test_app.py"] {
            let d = of(&diags, rule, path);
            assert!(d["message"].as_str().unwrap().ends_with(says), "{d:#}");
            let contract = json!([{"kind": d["contracts"][0]["kind"], "name": name, "rationale": "threads", "owner": "payments"}]);
            assert_eq!(d["contracts"], contract);
            let in_test = path.starts_with("tests/");
            assert_eq!(d["help"] == "use the fixture", in_test, "{d:#}");
        }
    }
}

#[test]
fn a_file_of_no_test_and_a_contract_without_the_key_keep_the_help() {
    let config = tables(|_| String::new());
    let p = shop("metadata_none", &config, &["tests/test_app.py"]);
    let diags = diagnostics(&p);
    let d = of(&diags, "MUT201", "tests/test_app.py");
    assert_eq!(
        d["help"],
        format!(
            "allowed writers of `shop.models.Order.status`, as examples only: \
             `shop.store.Store.pay`. {EXAMPLES_ADVICE}"
        )
    );
    assert_eq!(d["allowed_examples"].as_array().unwrap().len(), 1);
    assert!(notes(&p, &[]).is_empty());
    let (_, out, _) = p.heki(&["inspect", "--contracts", "--output-format", "json"]);
    let report: Value = serde_json::from_str(&out).unwrap();
    let contract = report["contracts"][0].as_object().unwrap();
    for key in ["message", "rationale", "owner", "test_message"] {
        assert!(!contract.contains_key(key), "{key}: {contract:#?}");
    }
}

/// Two contracts on one attribute, of which one report stands for both.
#[test]
fn of_several_contracts_the_first_with_a_test_message_gives_the_help() {
    let table = |name: &str, more: &str| {
        format!(
            "[[write-owners]]\nname = \"{name}\"\ntargets = [\"shop.models.Order.status\"]\nallowed-writers = [\"shop.store.*\"]\n{more}\n"
        )
    };
    let config = [
        table("silent", "owner = \"nobody\""),
        table("first", "test-message = \"use the first\""),
        table("second", "test-message = \"use the second\""),
    ]
    .concat();
    let p = shop("metadata_several", &config, &["tests/test_app.py"]);
    let diags = diagnostics(&p);
    let d = of(&diags, "MUT201", "tests/test_app.py");
    assert_eq!(d["help"], "use the first");
    assert_eq!(
        d["contracts"],
        json!([
            {"kind": "write-owners", "name": "silent", "owner": "nobody"},
            {"kind": "write-owners", "name": "first"},
            {"kind": "write-owners", "name": "second"},
        ])
    );
}

#[test]
fn a_defaults_table_gives_the_keys_and_a_table_takes_them_back() {
    let keys = "rationale = \"\"\"\nOne store writes it.\n\nAsk for a method.\n\"\"\"\nowner = \"shop team, #shop\"\ntest-message = \"use the fixture\"";
    let config = format!(
        "[write-owners-defaults]\n{keys}\n\n[[write-owners]]\nname = \"status\"\ntargets = [\"Order.status\"]\nallowed-writers = [\"Store.*\"]\n\n[[write-owners]]\nname = \"price\"\ntargets = [\"Order.price\"]\nallowed-writers = [\"Store.*\"]\nrationale = \"\"\nowner = \"\"\ntest-message = \"\"\n"
    );
    let p = shop(
        "metadata_defaults",
        &config,
        &["shop/app.py", "tests/test_app.py"],
    );
    let diags = diagnostics(&p);
    let in_tests = |qualname: &str| {
        (diags.iter())
            .find(|d| d["qualname"] == qualname && d["path"] == "tests/test_app.py")
            .unwrap()
    };
    assert_eq!(in_tests("cancel")["help"], "use the fixture");
    let price = in_tests("discount");
    let help = price["help"].as_str().unwrap();
    assert!(help.starts_with("allowed writers of"), "{help}");
    assert_eq!(
        price["contracts"],
        json!([{"kind": "write-owners", "name": "price"}])
    );
    // A reason of several lines stays below its label.
    let expected = [
        "write-owners `status`  owner: shop team, #shop",
        "  why: One store writes it.",
        "",
        "       Ask for a method.",
    ];
    assert_eq!(notes(&p, &[]), expected);
    let (code, out, err) = p.heki(&["inspect", "--contracts"]);
    assert_eq!(code, 0, "{err}");
    let shown = format!("\n\n{}\n", expected.join("\n"));
    assert_eq!(out.matches(&shown).count(), 1, "{out}");
}

#[test]
fn many_reports_of_a_contract_give_its_note_once() {
    let config = "[[write-owners]]\nname = \"status\"\ntargets = [\"Order.status\"]\nallowed-writers = [\"Store.*\"]\nrationale = \"The ledger follows the status.\"\n";
    let p = shop("metadata_once", config, &[]);
    let write =
        |i| format!("\n\ndef cancel_{i}(order: Order) -> None:\n    order.status = \"{i}\"\n");
    let writes: String = (0..20).map(write).collect();
    p.write(
        "shop/app.py",
        &format!("from shop.models import Order\n{writes}"),
    );
    assert_eq!(diagnostics(&p).len(), 20);
    let expected = [
        "write-owners `status`",
        "  why: The ledger follows the status.",
    ];
    assert_eq!(notes(&p, &[]), expected);
    // A report that is not shown gives none.
    let (code, _, err) = p.check(&["--baseline", "b.toml", "--update-baseline"]);
    assert_eq!(code, 0, "{err}");
    let (code, _, err) = p.check(&["--baseline", "b.toml"]);
    assert_eq!(code, 0, "{err}");
    assert!(!err.contains("why:"), "{err}");
}

/// A table with a `{name}` stands for a contract for each package and is one table to a reader:
/// its texts stand as they are written, and once.
#[test]
fn a_table_with_a_name_shows_its_texts_as_written_and_once() {
    let config = "[[write-owners]]\nname = \"state\"\ntargets = [\"org.{domain}.model.State.total\"]\nallowed-writers = [\"org.{domain}.store.*\"]\nmessage = \"use org.{domain}.store\"\nrationale = \"Each {domain} keeps its total, {no name} shares one.\"\nowner = \"the team of {domain}, see {docs}\"\ntest-message = \"use the fixture of {domain}\"\n";
    let p = Project::new("metadata_names");
    p.write("heki.toml", config).write("org/__init__.py", "");
    let write = |domain: &str| {
        format!(
            "from org.{domain}.model import State\n\n\ndef reset(state: State) -> None:\n    state.total = 0\n"
        )
    };
    for domain in ["billing", "sales"] {
        p.write(&format!("org/{domain}/__init__.py"), "")
            .write(
                &format!("org/{domain}/model.py"),
                "class State:\n    def __init__(self) -> None:\n        self.total = 0\n",
            )
            .write(&format!("org/{domain}/app.py"), &write(domain))
            .write(&format!("tests/test_{domain}.py"), &write(domain));
    }
    let diags = diagnostics(&p);
    assert_eq!(diags.len(), 4, "{diags:#?}");
    let rationale = "Each {domain} keeps its total, {no name} shares one.";
    let owner = "the team of {domain}, see {docs}";
    for d in &diags {
        assert_eq!(
            d["contracts"],
            json!([{"kind": "write-owners", "name": "state", "rationale": rationale, "owner": owner}])
        );
    }
    let helps: BTreeSet<&str> = diags.iter().map(|d| d["help"].as_str().unwrap()).collect();
    assert_eq!(
        helps.into_iter().collect::<Vec<_>>(),
        [
            "use org.billing.store",
            "use org.sales.store",
            "use the fixture of {domain}",
        ]
    );
    let note = [
        format!("write-owners `state`  owner: {owner}"),
        format!("  why: {rationale}"),
    ];
    assert_eq!(notes(&p, &[]), note);
    let (code, out, err) = p.heki(&["inspect", "--contracts"]);
    assert_eq!(code, 0, "{err}");
    assert_eq!(out.matches(&note.join("\n")).count(), 1, "{out}");
    let (_, out, _) = p.heki(&["inspect", "--contracts", "--output-format", "json"]);
    let report: Value = serde_json::from_str(&out).unwrap();
    let contract = &report["contracts"][0];
    assert_eq!(contract["message"], "use org.{domain}.store");
    assert_eq!(contract["rationale"], rationale);
    assert_eq!(contract["owner"], owner);
    assert_eq!(contract["test_message"], "use the fixture of {domain}");
}

/// `layers` and `independent` are import boundaries too, and their reports stand below the same
/// notes.
#[test]
fn layers_and_independent_packages_take_the_keys() {
    for (name, keys) in [
        ("layers", "layers = [\"shop.web\", \"shop.core\"]"),
        ("independent", "independent = [\"shop.web\", \"shop.core\"]"),
    ] {
        let p = Project::new(&format!("metadata_{name}"));
        p.write(
            "heki.toml",
            &format!(
                "[[import-boundaries]]\nname = \"{name}\"\n{keys}\nrationale = \"The core ships alone.\"\nowner = \"core\"\n"
            ),
        )
        .write("shop/__init__.py", "")
        .write("shop/web.py", "")
        .write("shop/core.py", "import shop.web\n");
        let expected = [
            format!("import-boundaries `{name}`  owner: core"),
            "  why: The core ships alone.".to_owned(),
        ];
        assert_eq!(notes(&p, &[]), expected);
    }
}

#[test]
fn a_misspelled_key_or_another_type_is_an_error() {
    let table = "[[write-owners]]\nname = \"status\"\ntargets = [\"Order.status\"]\nallowed-writers = [\"Store.*\"]\n";
    for (key, said) in [
        ("test_message = \"x\"", "test-message"),
        ("rational = \"x\"", "rationale"),
        ("owner = [\"a\", \"b\"]", "owner"),
    ] {
        let p = shop("metadata_errors", &format!("{table}{key}\n"), &[]);
        let (code, _, err) = p.check(&[]);
        assert_eq!(code, 2, "{err}");
        assert!(err.contains(said), "{key}: {err}");
    }
}

/// `heki recommend` and `heki init` write no reason and no owner: only a person knows them. A table
/// takes those of a defaults table without holding them.
#[test]
fn proposals_hold_none_of_the_keys() {
    let defaults = "[write-owners-defaults]\nrationale = \"why\"\nowner = \"team\"\ntest-message = \"use the fixture\"\n";
    let p = Project::new("metadata_proposals");
    let writer = |name: &str| {
        format!("\n\ndef {name}(order: Order) -> None:\n    order.status = \"{name}\"\n")
    };
    let import = "from shop.models import Order\n";
    let reader = format!("{import}\n\ndef show(order: Order) -> str:\n    return order.status\n");
    p.write("heki.toml", defaults)
        .write("shop/__init__.py", "")
        .write("shop/models.py", MODELS)
        .write(
            "shop/store.py",
            &format!("{import}{}{}", writer("pay"), writer("ship")),
        )
        .write("shop/view.py", &reader)
        .write("shop/mail.py", &reader);
    let (code, recommended, err) = p.heki(&["recommend", "--all"]);
    assert_eq!(code, 0, "{err}");
    std::fs::remove_file(p.dir.join("heki.toml")).unwrap();
    let (code, _, err) = p.heki(&["init", "--contracts", "all", "--yes"]);
    assert_eq!(code, 0, "{err}");
    for text in [recommended, p.read("heki.toml")] {
        assert!(text.contains("[[write-owners]]"), "{text}");
        for key in ["rationale", "owner =", "test-message"] {
            assert!(!text.contains(key), "{key}: {text}");
        }
    }
}
