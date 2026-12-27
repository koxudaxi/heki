//! Contract rules in the incremental LSP server: editing and saving a callee in another file
//! updates a scope function's `EFF201` diagnostic, editing a private helper's read updates the
//! `MUT203` diagnostic at its caller (Early Cutoff does not hide either), an edit that only
//! moves code changes no fact and re-checks only the file whose diagnostic shows a moved call
//! site, and a caller that stops calling a private helper hands the report back to the
//! helper's own file.

mod common;

use common::Project;
use common::lsp::{Lsp, codes, uri, uri_in};
use serde_json::{Value, json};

const CONFIG: &str = r#"[[read-owners]]
name = "kids"
targets = ["Reference.children"]

[[effect-boundaries]]
name = "pure"
scopes = ["*.render"]
forbid = ["blocking"]
"#;

const MODEL: &str = "class Reference:\n    def __init__(self):\n        self.children = []\n        self.name = \"\"\n";
const HELPERS: &str =
    "from pkg.model import Reference\n\n\ndef _kids(r: Reference):\n    return r.name\n";
const HELPERS_READING: &str =
    "from pkg.model import Reference\n\n\ndef _kids(r: Reference):\n    return r.children\n";
const APP: &str = "from pkg.helpers import _kids\nfrom pkg.model import Reference\n\n\ndef build(r: Reference):\n    return _kids(r)\n";
const APP_WITHOUT_CALL: &str = "from pkg.helpers import _kids\nfrom pkg.model import Reference\n\n\ndef build(r: Reference):\n    return r.name\n";
const FETCH: &str = "def get_json(url):\n    return url\n";
const FETCH_BLOCKING: &str =
    "import requests\n\n\ndef get_json(url):\n    return requests.get(url)\n";
const VIEW: &str = "from pkg.fetch import get_json\n\n\nclass Model:\n    def render(self):\n        return get_json(\"x\")\n";

/// Edit, write, and save `rel` (the way an editor saves a changed document).
fn save(lsp: &mut Lsp, p: &Project, rel: &str, version: i32, text: &str) {
    let u = uri(&p.dir.join(rel));
    lsp.change(&u, version, text);
    p.write(rel, text);
    lsp.notify(
        "textDocument/didSave",
        json!({"textDocument": {"uri": u}, "text": text}),
    );
}

fn published_for(lsp: &Lsp, u: &str) -> bool {
    lsp.backlog
        .iter()
        .any(|m| m["method"] == "textDocument/publishDiagnostics" && m["params"]["uri"] == u)
}

#[test]
fn lsp_contract_diagnostics_follow_callee_and_helper_edits() {
    let p = Project::new("lsp_contracts");
    p.write("heki.toml", CONFIG)
        .write("pkg/__init__.py", "")
        .write("pkg/model.py", MODEL)
        .write("pkg/helpers.py", HELPERS)
        .write("pkg/app.py", APP)
        .write("pkg/fetch.py", FETCH)
        .write("pkg/view.py", VIEW);
    let (app, view, helpers) = (
        uri(&p.dir.join("pkg/app.py")),
        uri(&p.dir.join("pkg/view.py")),
        uri(&p.dir.join("pkg/helpers.py")),
    );
    let mut lsp = Lsp::start(&p.dir, &["server", "--stdio"]);
    lsp.request(
        "initialize",
        json!({"processId": null, "rootUri": uri(&p.dir), "capabilities": {}}),
    );
    lsp.notify("initialized", json!({}));
    lsp.ready();
    lsp.open(&view, VIEW);
    lsp.diagnostics(&view, <[Value]>::is_empty);
    lsp.open(&app, APP);
    lsp.diagnostics(&app, <[Value]>::is_empty);

    // EFF201: the callee in another file starts blocking; saving it re-checks the scope
    // function's file.
    lsp.open(&uri(&p.dir.join("pkg/fetch.py")), FETCH);
    save(&mut lsp, &p, "pkg/fetch.py", 2, FETCH_BLOCKING);
    let diags = lsp.diagnostics(&view, |d| !d.is_empty());
    assert_eq!(codes(&diags), vec!["EFF201"]);
    assert_eq!(
        diags[0]["range"]["start"],
        json!({"line": 5, "character": 15})
    );
    let related = diags[0]["relatedInformation"].as_array().unwrap();
    assert_eq!(related[0]["location"]["uri"], view);
    assert_eq!(
        related[1]["location"]["uri"],
        uri(&p.dir.join("pkg/fetch.py"))
    );
    assert_eq!(
        related[1]["location"]["range"]["start"],
        json!({"line": 4, "character": 11})
    );

    // MUT203: the private helper starts reading `children`; the read is reported at its
    // caller in another file.
    lsp.open(&uri(&p.dir.join("pkg/helpers.py")), HELPERS);
    save(&mut lsp, &p, "pkg/helpers.py", 2, HELPERS_READING);
    let diags = lsp.diagnostics(&app, |d| !d.is_empty());
    assert_eq!(codes(&diags), vec!["MUT203"]);
    assert_eq!(
        diags[0]["range"]["start"],
        json!({"line": 5, "character": 11})
    );
    assert!(
        diags[0]["message"]
            .as_str()
            .unwrap()
            .contains("via `pkg.helpers._kids`"),
        "{diags:#?}"
    );

    // Edits that only move code change no fact (Early Cutoff). The `EFF201` chain of the
    // scope function shows the moved call site, so its file is checked again, not
    // analyzed again, and shows the new position;
    // the `MUT203` report shows only its own call site, so its file is not.
    let before = lsp.settle();
    lsp.backlog.clear();
    save(
        &mut lsp,
        &p,
        "pkg/fetch.py",
        3,
        &format!("# moved\n\n{FETCH_BLOCKING}"),
    );
    let stats = lsp.settle();
    assert_eq!(stats["last_summary_changed"], false, "{stats}");
    assert_eq!(
        stats["dependent_reanalyses"], before["dependent_reanalyses"],
        "{stats}"
    );
    let diags = lsp.diagnostics(&view, |_| true);
    assert_eq!(
        diags[0]["relatedInformation"][1]["location"]["range"]["start"],
        json!({"line": 6, "character": 11})
    );
    lsp.backlog.clear();
    save(
        &mut lsp,
        &p,
        "pkg/helpers.py",
        3,
        &format!("# moved\n\n{HELPERS_READING}"),
    );
    let stats_helpers = lsp.settle();
    assert_eq!(
        stats_helpers["last_summary_changed"], false,
        "{stats_helpers}"
    );
    assert_eq!(
        stats_helpers["dependent_reanalyses"], stats["dependent_reanalyses"],
        "{stats_helpers}"
    );
    assert!(published_for(&lsp, &helpers), "{:#?}", lsp.backlog);
    assert!(!published_for(&lsp, &app), "{:#?}", lsp.backlog);

    // The caller stops calling the helper: the helper has no project caller left, so it
    // reports its read itself (its file is re-checked); calling it again moves the report back.
    save(&mut lsp, &p, "pkg/app.py", 2, APP_WITHOUT_CALL);
    let diags = lsp.diagnostics(&helpers, |d| !d.is_empty());
    assert_eq!(codes(&diags), vec!["MUT203"]);
    assert_eq!(
        diags[0]["range"]["start"],
        json!({"line": 6, "character": 11})
    );
    lsp.diagnostics(&app, <[Value]>::is_empty);
    save(&mut lsp, &p, "pkg/app.py", 3, APP);
    lsp.diagnostics(&helpers, <[Value]>::is_empty);
    lsp.diagnostics(&app, |d| codes(d) == ["MUT203"]);

    // The helper stops reading `children`: its caller's diagnostic goes away.
    save(&mut lsp, &p, "pkg/helpers.py", 4, HELPERS);
    lsp.diagnostics(&app, <[Value]>::is_empty);
    lsp.stop(true);
}

/// A function that starts to store into the dict of module globals leaves the reads through the
/// module's import names reported.
#[test]
fn lsp_keeps_a_read_through_an_import_name_the_module_starts_to_bind_again() {
    const READS: &str = "import os\n\n\ndef home():\n    return os.environ[\"HOME\"]\n";
    let p = Project::new("lsp_contracts_rebound_import");
    p.write(
        "heki.toml",
        "[[effect-boundaries]]\nname = \"pure\"\nscopes = [\"pkg.*\"]\nforbid = [\"reads-environment\"]\n",
    )
    .write("pkg/__init__.py", "")
    .write("pkg/lazy.py", READS);
    let lazy = uri(&p.dir.join("pkg/lazy.py"));
    let mut lsp = Lsp::start(&p.dir, &["server", "--stdio"]);
    lsp.request(
        "initialize",
        json!({"processId": null, "rootUri": uri(&p.dir), "capabilities": {}}),
    );
    lsp.notify("initialized", json!({}));
    lsp.ready();
    lsp.open(&lazy, READS);
    lsp.diagnostics(&lazy, |d| codes(d) == ["EFF201"]);
    // A line above moves the read, so the diagnostics awaited are those of the edited module.
    let stores = format!(
        "# cached\n{READS}\n\ndef __getattr__(name):\n    globals()[name] = 1\n    return 1\n"
    );
    save(&mut lsp, &p, "pkg/lazy.py", 2, &stores);
    let diags = lsp.diagnostics(&lazy, |d| {
        d.iter().any(|d| d["range"]["start"]["line"] == 5)
    });
    assert_eq!(codes(&diags), ["EFF201"], "{diags:#?}");
    lsp.stop(true);
}

/// A table with `{domain}` stands for a contract for each domain: a file of a new one, saved or
/// reported by the watcher, brings its contract, and closing one that is gone takes it away.
#[test]
fn a_new_domain_brings_its_contract() {
    let p = Project::new("lsp_contract_names");
    let model = "class State:\n    value = 0\n";
    let user = "from org.d01.model import State\n\n\ndef put(state: State) -> None:\n    state.value = 1\n";
    p.write(
        "heki.toml",
        "[[write-owners]]\nname = \"state\"\ntargets = [\"org.{domain}.model.State.*\"]\nallowed-writers = [\"org.{domain}.store.*\"]\n",
    )
    .write("org/d00/model.py", model)
    .write("user.py", user);
    let (reporter, new) = (
        uri(&p.dir.join("user.py")),
        uri_in(&p.dir, "org/d01/model.py"),
    );
    let mut lsp = Lsp::start(&p.dir, &["server", "--stdio"]);
    lsp.request(
        "initialize",
        json!({"processId": null, "rootUri": uri(&p.dir), "capabilities": {}}),
    );
    lsp.notify("initialized", json!({}));
    lsp.ready();
    lsp.open(&reporter, user);
    lsp.diagnostics(&reporter, <[Value]>::is_empty);

    let watched = |lsp: &mut Lsp, kind: u8| {
        lsp.notify(
            "workspace/didChangeWatchedFiles",
            json!({"changes": [{"uri": new, "type": kind}]}),
        );
    };
    p.write("org/d01/model.py", model);
    watched(&mut lsp, 1);
    let diags = lsp.diagnostics(&reporter, |d| !d.is_empty());
    assert_eq!(codes(&diags), vec!["MUT201"]);
    let message = diags[0]["message"].as_str().unwrap();
    assert!(message.contains("`state[d01]`"), "{message}");
    std::fs::remove_file(p.dir.join("org/d01/model.py")).unwrap();
    watched(&mut lsp, 3);
    lsp.diagnostics(&reporter, <[Value]>::is_empty);

    // A new document that is saved, then closed after its file is gone.
    lsp.open(&new, "");
    p.write("org/d01/model.py", model);
    save(&mut lsp, &p, "org/d01/model.py", 2, model);
    let diags = lsp.diagnostics(&reporter, |d| !d.is_empty());
    assert_eq!(codes(&diags), vec!["MUT201"]);
    std::fs::remove_file(p.dir.join("org/d01/model.py")).unwrap();
    lsp.notify(
        "textDocument/didClose",
        json!({"textDocument": {"uri": new}}),
    );
    lsp.diagnostics(&reporter, <[Value]>::is_empty);
}

/// With one file open that has no value of `{domain}`, the server has the values of the files
/// nobody opened. In a folder that has none it says nothing of the table, as `heki check` over that
/// folder. Where the whole project has none, it logs the entries as `heki check` tells them.
#[test]
fn a_table_whose_packages_are_not_open_is_no_error() {
    let p = Project::new("lsp_names_elsewhere");
    let (config, tool) = (
        "[[write-owners]]\nname = \"state\"\ntargets = [\"org.{domain}.model.State.*\"]\nallowed-writers = [\"org.{domain}.store.*\"]\n",
        "def run() -> int:\n    return 1\n",
    );
    p.write("heki.toml", config)
        .write("org/d00/model.py", "class State:\n    value = 0\n")
        .write("org/d00/store.py", "def own() -> None:\n    pass\n")
        .write("tools/run.py", tool);
    let open = uri(&p.dir.join("tools/run.py"));
    let start = |folder: &std::path::Path| {
        let mut lsp = Lsp::start(folder, &["server", "--stdio"]);
        lsp.request(
            "initialize",
            json!({"processId": null, "rootUri": uri(folder), "capabilities": {}}),
        );
        lsp.notify("initialized", json!({}));
        lsp.ready();
        lsp.open(&open, tool);
        let found = lsp.diagnostics(&open, |_| true);
        assert!(found.is_empty(), "{found:#?}");
        lsp
    };
    for folder in [p.dir.clone(), p.dir.join("tools")] {
        let mut lsp = start(&folder);
        lsp.settle();
        lsp.request("heki/stats", Value::Null);
        let told = |m: &&Value| {
            (m["params"]["message"].as_str()).is_some_and(|text| text.contains(" entry `"))
        };
        let told: Vec<&Value> = lsp.backlog.iter().filter(told).collect();
        assert!(told.is_empty(), "{told:#?}");
        lsp.stop(true);
    }
    std::fs::remove_dir_all(p.dir.join("org")).unwrap();
    let mut lsp = start(&p.dir);
    let log = lsp.log("holds `{domain}`, which has no value in the analyzed files");
    assert_eq!(log["params"]["type"], 1, "{log}");
    lsp.stop(true);
}

/// A function that is no test reads nothing of pytest for a parameter annotated `Any`: a new
/// fixture of the parameter's name reanalyzes no file but its own.
#[test]
fn a_new_fixture_reanalyzes_no_function_that_is_no_test() {
    const TEST: &str = "def test_a():\n    pass\n";
    let p = Project::new("lsp_contracts_fixture_names");
    p.write("heki.toml", CONFIG)
        .write("pkg/__init__.py", "")
        .write("tests/test_a.py", TEST);
    for (module, name) in [("one", "value"), ("two", "tmp_path")] {
        let text = format!(
            "from typing import Any\n\n\ndef process({name}: Any):\n    return {name}.name\n"
        );
        p.write(&format!("pkg/{module}.py"), &text);
    }
    let mut lsp = Lsp::start(&p.dir, &["server", "--stdio"]);
    lsp.request(
        "initialize",
        json!({"processId": null, "rootUri": uri(&p.dir), "capabilities": {}}),
    );
    lsp.notify("initialized", json!({}));
    lsp.ready();
    lsp.open(&uri(&p.dir.join("tests/test_a.py")), TEST);
    let before = lsp.settle();
    let fixtures = format!(
        "import pytest\n\n\n@pytest.fixture\ndef value():\n    return 1\n\n\n@pytest.fixture\ndef tmp_path():\n    return 1\n\n\n{TEST}"
    );
    save(&mut lsp, &p, "tests/test_a.py", 2, &fixtures);
    let stats = lsp.settle();
    assert_eq!(
        stats["dependent_reanalyses"], before["dependent_reanalyses"],
        "{stats}"
    );
}
