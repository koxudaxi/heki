//! `heki server --stdio` end to end over JSON-RPC (docs/lsp.md):
//! initialize → initialized → didOpen → publishDiagnostics → codeAction → didChange (Early
//! Cutoff) → didChange + didSave (propagation to callers and importers) → shutdown → exit.

mod common;

use common::Project;
use common::lsp::{Lsp, codes, uri, uri_in};
use serde_json::{Value, json};
use std::path::Path;
use std::process::Command;

const UTIL: &str = "def helper():\n    return 1\n";
const API: &str = "from pkg.util import helper\n\n\nasync def handler():\n    helper()\n\n\ndef build(items):\n    x = []\n    for i in items:\n        x = x + [i]\n    return x\n";

/// A project configuration that selects `OPT101`, a rule whose reports carry the rewrite
/// the code actions offer.
const SELECTS_OPT101: &str =
    "[project]\nname = \"t\"\n\n[tool.heki.lint]\nextend-select = [\"OPT101\"]\n";

#[test]
fn lsp_session_publishes_fixes_and_cuts_off_unchanged_summaries() {
    let p = Project::new("lsp");
    p.write("pyproject.toml", SELECTS_OPT101)
        .write("pkg/__init__.py", "")
        .write("pkg/util.py", UTIL)
        .write("pkg/api.py", API);
    let api = uri(&p.dir.join("pkg/api.py"));
    let util = uri(&p.dir.join("pkg/util.py"));
    let mut lsp = Lsp::start(&p.dir, &["server", "--stdio"]);

    let init = lsp.request(
        "initialize",
        json!({"processId": null, "rootUri": uri(&p.dir), "capabilities": {}}),
    );
    assert_eq!(init["serverInfo"]["name"], "heki");
    assert_eq!(init["capabilities"]["textDocumentSync"]["change"], 1);
    assert_eq!(
        init["capabilities"]["codeActionProvider"]["codeActionKinds"],
        json!(["quickfix", "refactor.rewrite.heki"])
    );
    lsp.notify("initialized", json!({}));
    lsp.notify(
        "textDocument/didOpen",
        json!({"textDocument": {"uri": api, "languageId": "python", "version": 1, "text": API}}),
    );
    let diags = lsp.diagnostics(&api, |d| !d.is_empty());
    assert_eq!(codes(&diags), vec!["OPT101"]);
    let opt = &diags[0];
    assert_eq!(opt["source"], "heki");
    // The rule's certainty, and its page, which the site's address names.
    assert_eq!(opt["data"], json!({"certainty": "exact"}));
    let site = common::repo_file("zensical.toml")
        .lines()
        .find_map(|l| {
            l.strip_prefix("site_url = \"")?
                .strip_suffix('"')
                .map(str::to_owned)
        })
        .unwrap();
    assert_eq!(
        opt["codeDescription"]["href"],
        format!("{site}/rules/list-quadratic-concat/")
    );
    assert_eq!(
        opt["range"],
        json!({"start": {"line": 10, "character": 8}, "end": {"line": 10, "character": 19}})
    );

    // Quick fix + suppression for the OPT101 diagnostic.
    let actions = lsp.request(
        "textDocument/codeAction",
        json!({
            "textDocument": {"uri": api},
            "range": opt["range"],
            "context": {"diagnostics": [opt]}
        }),
    );
    let actions = actions.as_array().unwrap();
    assert_eq!(actions.len(), 2, "{actions:#?}");
    assert_eq!(actions[0]["kind"], "quickfix");
    assert_eq!(actions[0]["isPreferred"], true);
    assert_eq!(
        actions[0]["edit"]["changes"][&api][0]["newText"],
        "x.append(i)"
    );
    assert_eq!(
        actions[1]["edit"]["changes"][&api][0]["newText"],
        "  # heki: ignore[OPT101]"
    );
    assert_eq!(
        actions[1]["edit"]["changes"][&api][0]["range"]["start"],
        json!({"line": 10, "character": 19})
    );

    // A range on a line without a diagnostic gets no action.
    let elsewhere =
        json!({"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 1}});
    assert!(lsp.code_actions(&api, &elsewhere, &[]).is_empty());

    // A comment-only edit: Early Cutoff, no other file re-analyzed.
    let commented = format!("# a comment\n{API}");
    lsp.notify(
        "textDocument/didChange",
        json!({"textDocument": {"uri": api, "version": 2}, "contentChanges": [{"text": commented}]}),
    );
    let diags = lsp.diagnostics(&api, |d| {
        d.first().is_some_and(|x| x["range"]["start"]["line"] == 11)
    });
    assert_eq!(codes(&diags), vec!["OPT101"]);
    let stats = lsp.request("heki/stats", Value::Null);
    assert_eq!(stats["ready"], true);
    assert_eq!(stats["last_summary_changed"], false, "{stats}");
    assert_eq!(stats["last_decls_changed"], false, "{stats}");
    assert_eq!(stats["dependent_reanalyses"], 0, "{stats}");
    assert_eq!(stats["indexed_files"], 3);

    // `helper` now blocks: its caller `handler` (another file) gets EFF101 on save.
    lsp.notify(
        "textDocument/didOpen",
        json!({"textDocument": {"uri": util, "languageId": "python", "version": 1, "text": UTIL}}),
    );
    let blocking = "import time\n\n\ndef helper():\n    time.sleep(1)\n    return 1\n";
    lsp.notify(
        "textDocument/didChange",
        json!({"textDocument": {"uri": util, "version": 2}, "contentChanges": [{"text": blocking}]}),
    );
    std::fs::write(p.dir.join("pkg/util.py"), blocking).unwrap();
    lsp.notify(
        "textDocument/didSave",
        json!({"textDocument": {"uri": util}, "text": blocking}),
    );
    let diags = lsp.diagnostics(&api, |d| codes(d).contains(&"EFF101".to_owned()));
    let eff = diags.iter().find(|d| d["code"] == "EFF101").unwrap();
    let related = eff["relatedInformation"].as_array().unwrap();
    assert_eq!(related[0]["location"]["uri"], api);
    assert_eq!(related[1]["location"]["uri"], util);
    assert_eq!(
        related[1]["location"]["range"]["start"],
        json!({"line": 4, "character": 4})
    );
    // The message is the sentence alone, with no label for an exact report; the help follows
    // the hops, at the diagnostic itself.
    assert_eq!(
        eff["message"],
        "`pkg.util.helper` always runs the waiting call `time.sleep` on the event loop (1 call down, on every path)"
    );
    assert_eq!(related.len(), 3, "{related:#?}");
    assert_eq!(related[2]["location"]["uri"], api);
    assert_eq!(related[2]["location"]["range"], eff["range"]);
    assert_eq!(
        related[2]["message"],
        "help: use `await asyncio.sleep(...)`, or offload it with `asyncio.to_thread`"
    );
    // A code action converts the related locations: from the open document, from the disk once
    // the document is closed, and drops one whose file is gone.
    let hit = std::slice::from_ref(eff);
    lsp.code_actions(&api, &eff["range"], hit);
    lsp.notify(
        "textDocument/didClose",
        json!({"textDocument": {"uri": util}}),
    );
    lsp.code_actions(&api, &eff["range"], hit);
    std::fs::remove_file(p.dir.join("pkg/util.py")).unwrap();
    lsp.code_actions(&api, &eff["range"], hit);
    std::fs::write(p.dir.join("pkg/util.py"), blocking).unwrap();
    lsp.notify(
        "textDocument/didOpen",
        json!({"textDocument": {"uri": util, "languageId": "python", "version": 2, "text": blocking}}),
    );
    // The open is analyzed before the next edit is sent: an analysis reads the document as it
    // is when it runs, so an edit sent sooner can be analyzed with the open, and the edit's own
    // analysis then finds no declaration changed.
    let stats = lsp.settle();
    assert!(
        stats["dependent_reanalyses"].as_u64().unwrap() >= 1,
        "{stats}"
    );

    // A declaration change (new public function) re-extracts importers on save.
    let extended = format!("{blocking}\n\ndef other():\n    return 2\n");
    lsp.notify(
        "textDocument/didChange",
        json!({"textDocument": {"uri": util, "version": 3}, "contentChanges": [{"text": extended}]}),
    );
    // Once the debounced analysis of this edit is published (not an earlier publication).
    let stats = lsp.settle();
    assert_eq!(stats["last_decls_changed"], true, "{stats}");

    // Closing clears the document's diagnostics; shutdown + exit ends the process cleanly.
    lsp.notify(
        "textDocument/didClose",
        json!({"textDocument": {"uri": api}}),
    );
    lsp.diagnostics(&api, <[Value]>::is_empty);
    lsp.stop(true);
}

#[test]
fn lsp_alias_and_files_outside_the_project() {
    let p = Project::new("lsp_alias");
    p.write("pyproject.toml", SELECTS_OPT101).write(
        "a.py",
        "def f(items):\n    x = []\n    for i in items:\n        x = x + [i]\n    return x\n",
    );
    let mut lsp = Lsp::start(&p.dir, &["lsp"]);
    lsp.request(
        "initialize",
        json!({"processId": null, "workspaceFolders": [{"uri": uri(&p.dir), "name": "t"}], "capabilities": {}}),
    );
    // Opened before indexing finishes: diagnostics come once the index is ready.
    let a = uri(&p.dir.join("a.py"));
    lsp.notify(
        "textDocument/didOpen",
        json!({"textDocument": {"uri": a, "languageId": "python", "version": 1, "text": p.read("a.py")}}),
    );
    // A document that does not parse, opened before indexing, shows its report once it is ready;
    // a file that cannot be read at all is logged.
    p.write("b.py", "def g(:\n");
    let b = uri(&p.dir.join("b.py"));
    lsp.notify(
        "textDocument/didOpen",
        json!({"textDocument": {"uri": b, "languageId": "python", "version": 1, "text": "def g(:\n"}}),
    );
    #[cfg(unix)]
    let locked = {
        use std::os::unix::fs::PermissionsExt;
        p.write("c.py", "z = 3\n");
        let c = p.dir.join("c.py");
        std::fs::set_permissions(&c, std::fs::Permissions::from_mode(0o000)).unwrap();
        // A process that reads every file anyway (root) logs nothing.
        std::fs::read(&c).is_err()
    };
    lsp.notify("initialized", json!({}));
    let diags = lsp.diagnostics(&a, |d| !d.is_empty());
    assert_eq!(codes(&diags), vec!["OPT101"]);
    lsp.diagnostics(&b, |d| codes(d) == ["invalid-syntax"]);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if locked {
            let log = lsp.log("c.py");
            assert!(
                log["params"]["message"]
                    .as_str()
                    .is_some_and(|m| m.contains("c.py: Permission denied")),
                "{log}"
            );
        }
        let c = p.dir.join("c.py");
        std::fs::set_permissions(&c, std::fs::Permissions::from_mode(0o644)).unwrap();
    }
    // A syntax error replaces the diagnostics with its own report, as `heki check` shows it.
    lsp.notify(
        "textDocument/didChange",
        json!({"textDocument": {"uri": a, "version": 2}, "contentChanges": [{"text": "def f(:\n"}]}),
    );
    let diags = lsp.diagnostics(&a, |d| codes(d) == ["invalid-syntax"]);
    assert_eq!(
        diags[0]["range"]["start"],
        json!({"line": 0, "character": 6})
    );
    // Code actions on an unknown document.
    let none = lsp.request(
        "textDocument/codeAction",
        json!({"textDocument": {"uri": "file:///nowhere.py"}, "range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 0}}, "context": {"diagnostics": []}}),
    );
    assert_eq!(none, Value::Null);
    // A client that keeps stdin open after `exit`: the server still ends.
    lsp.stop(false);
}

#[test]
fn lsp_first_load_publishes_files_that_do_not_parse_or_decode() {
    let p = Project::new("lsp_first_load_reports");
    p.write("pyproject.toml", "[tool.heki]\nbaseline = \"base.toml\"\n")
        .write("a.py", "def f(:\n")
        .write("held.py", "def g(:\n")
        .write(
            "base.toml",
            "version = 5\nentries = [\n  { rule_code = \"invalid-syntax\", path = \"held.py\", target = \"\" },\n]\n",
        );
    std::fs::write(p.dir.join("b.py"), b"x = '\xff'\n").unwrap();
    let mut lsp = Lsp::start(&p.dir, &["lsp"]);
    lsp.request(
        "initialize",
        json!({"processId": null, "rootUri": uri(&p.dir), "capabilities": {}}),
    );
    lsp.notify("initialized", json!({}));
    // No document is open: the reports come from the first load, against the baseline, which
    // holds the one of `held.py`.
    lsp.diagnostics(&uri(&p.dir.join("a.py")), |d| {
        codes(d) == ["invalid-syntax"]
    });
    let diags = lsp.diagnostics(&uri(&p.dir.join("b.py")), |d| {
        codes(d) == ["invalid-syntax"]
    });
    assert!(
        diags[0]["message"]
            .as_str()
            .is_some_and(|m| m.contains("not text in its encoding")),
        "{diags:?}"
    );
    lsp.diagnostics(&uri(&p.dir.join("held.py")), <[Value]>::is_empty);
    lsp.stop(true);
}

const UNSAVED: &str = "from functools import cached_property\n\n\nclass Box:\n    def __init__(self):\n        self.items = []\n        self._setup()\n\n    def _setup(self):\n        self.items.append(0)\n\n    @cached_property\n    def total(self):\n        return len(self.items)\n\n    def add(self, x):\n        self.items.append(x)\n\n\ndef build(items):\n    x = []\n    for i in items:\n        x = x + [i]\n    return x\n";

#[test]
fn lsp_unsaved_and_outside_documents_and_stats_before_indexing() {
    let p = Project::new("lsp_unsaved");
    let outside = Project::new("lsp_unsaved_outside");
    p.write("pkg/__init__.py", "")
        .write("pkg/util.py", UTIL)
        .write(
            "heki.toml",
            "[lint]\nextend-select = [\"MUT101\", \"OPT101\"]\n",
        );
    outside.write("x.py", API);
    let mut lsp = Lsp::start(&p.dir, &["server", "--stdio"]);
    // No root in `initialize`: the working directory is the workspace.
    lsp.request(
        "initialize",
        json!({"processId": null, "rootUri": null, "capabilities": {}}),
    );
    assert_eq!(
        lsp.request("heki/stats", Value::Null),
        json!({"ready": false, "open_documents": 0, "in_flight": 0, "published": 0})
    );
    // Opened before indexing: a new file that is not saved yet, a file outside the
    // workspace, and a file in a directory that does not exist.
    let unsaved = uri_in(&p.dir, "pkg/new_mod.py");
    let other = uri(&outside.dir.join("x.py"));
    let lost = uri_in(&p.dir, "nowhere/y.py");
    lsp.open(&unsaved, UNSAVED);
    lsp.open(&other, API);
    lsp.open(
        &lost,
        "def f(items):\n    x = []\n    for i in items:\n        x = x + [i]\n    return x\n",
    );
    lsp.notify("initialized", json!({}));
    // The unsaved files are indexed with the project, as they will be once saved: their
    // interprocedural facts (`MUT101`) are there from the start.
    let diags = lsp.diagnostics(&unsaved, |d| !d.is_empty());
    assert_eq!(codes(&diags), vec!["MUT101", "OPT101"]);
    assert_eq!(
        diags[1]["range"]["start"],
        json!({"line": 22, "character": 8})
    );
    lsp.diagnostics(&other, <[Value]>::is_empty);
    let diags = lsp.diagnostics(&lost, |d| !d.is_empty());
    assert_eq!(codes(&diags), vec!["OPT101"]);
    lsp.ready();
    // Whether the documents opened before indexing are analyzed again once the index is ready
    // depends on which of their analyses ran first; count the edits from here.
    let edits_before = lsp.settle()["edited_reanalyses"].as_u64().unwrap();
    lsp.change(&unsaved, 2, UNSAVED);
    let diags = lsp.diagnostics(&unsaved, |d| d.len() == 2);
    assert_eq!(codes(&diags), vec!["MUT101", "OPT101"]);
    // A file outside the workspace opened later gets no diagnostics either.
    let later = uri_in(&outside.dir, "later.py");
    lsp.open(&later, API);
    lsp.diagnostics(&later, <[Value]>::is_empty);
    // Saving a file that is neither open nor on disk does nothing.
    lsp.notify(
        "textDocument/didSave",
        json!({"textDocument": {"uri": uri_in(&p.dir, "pkg/ghost.py")}}),
    );
    let stats = lsp.settle();
    // The change kept the text the index took: it was only checked.
    assert_eq!(stats["edited_reanalyses"], edits_before, "{stats}");
    lsp.stop(true);
}

const BOX: &str = "from functools import cached_property\n\n\nclass Box:\n    def __init__(self):\n        self.items = []\n\n    @cached_property\n    def total(self):\n        return len(self.items)\n\n    def add(self, x):\n        self.items.append(x)\n\n    def drop(self):\n        self.items.clear()\n";

#[test]
fn lsp_unsaved_module_next_to_its_indexed_stub() {
    let p = Project::new("lsp_stub");
    p.write("pkg/__init__.py", "")
        .write("heki.toml", "[lint]\nextend-select = [\"MUT101\"]\n")
        .write(
        "pkg/box.pyi",
        "from functools import cached_property\n\n\nclass Box:\n    @cached_property\n    def total(self) -> int: ...\n    def add(self, x: int) -> None: ...\n",
    );
    let mut lsp = Lsp::start(&p.dir, &["server", "--stdio"]);
    lsp.request(
        "initialize",
        json!({"processId": null, "rootUri": uri(&p.dir), "capabilities": {}}),
    );
    // Opened before indexing and not saved: the index knows `pkg.box` from its stub only.
    let module = uri_in(&p.dir, "pkg/box.py");
    lsp.open(&module, BOX);
    lsp.opened(1);
    lsp.notify("initialized", json!({}));
    // The document is indexed with the project and outranks the stub: its own methods are
    // summarized (`Box.add`, and `Box.drop`, which the stub does not declare).
    let diags = lsp.diagnostics(&module, |d| !d.is_empty());
    assert_eq!(codes(&diags), vec!["MUT101", "MUT101"]);
    lsp.ready();
    lsp.change(&module, 2, BOX);
    let diags = lsp.diagnostics(&module, |d| d.len() == 2);
    assert_eq!(codes(&diags), vec!["MUT101", "MUT101"]);
    assert_eq!(
        diags[1]["range"]["start"],
        json!({"line": 15, "character": 8})
    );
    lsp.stop(true);
}

#[test]
fn lsp_without_a_root_indexes_the_working_directory_its_documents_are_in() {
    // Neither `initialize` nor a workspace folder names a root, so the server indexes its
    // working directory. The process may get that directory spelled otherwise than the
    // editor's document paths (an 8.3 short name such as `RUNNER~1` on Windows), and the
    // documents still belong to the indexed project.
    let p = Project::new("lsp_no_root");
    let blocking = "import time\n\n\ndef helper():\n    time.sleep(1)\n";
    let caller = "from pkg.util import helper\n\n\nasync def handler():\n    helper()\n";
    p.write("pkg/__init__.py", "")
        .write("pkg/util.py", blocking)
        .write("pkg/api.py", caller);
    let api = uri(&p.dir.join("pkg/api.py"));
    let mut lsp = Lsp::start(&p.dir, &["server", "--stdio"]);
    lsp.request(
        "initialize",
        json!({"processId": null, "rootUri": null, "capabilities": {}}),
    );
    lsp.notify("initialized", json!({}));
    lsp.ready();
    lsp.open(&api, caller);
    let diags = lsp.diagnostics(&api, |d| !d.is_empty());
    assert_eq!(codes(&diags), vec!["EFF101"]);
    lsp.stop(true);
}

// Unix only: Windows does not remove a directory that is a process's working directory.
#[cfg(unix)]
#[test]
fn lsp_without_a_root_in_a_removed_working_directory() {
    // Neither `initialize` nor the process names a root: the working directory is removed
    // after the server starts, so the server indexes `.`, which holds nothing.
    let dir = common::fresh_dir("lsp_gone");
    let mut lsp = Lsp::start(&dir, &["server", "--stdio"]);
    std::fs::remove_dir(&dir).unwrap();
    lsp.request(
        "initialize",
        json!({"processId": null, "rootUri": null, "capabilities": {}}),
    );
    lsp.notify("initialized", json!({}));
    let log = lsp.log("heki: indexed 0 file(s)");
    assert_eq!(log["params"]["type"], 3, "{log}");
    lsp.ready();
    assert_eq!(lsp.request("heki/stats", Value::Null)["indexed_files"], 0);
    lsp.stop(true);
}

#[test]
fn lsp_debounce_close_and_pending_refresh_of_unopened_files() {
    let p = Project::new("lsp_pending");
    let caller = "from pkg.util import helper\n\n\nasync def handler():\n    helper()\n";
    // Write owners make every per-file check look at the other indexed files too.
    p.write(
        "heki.toml",
        "[lint.severity]\nEFF101 = \"error\"\n\n[[write-owners]]\nname = \"store\"\ntargets = [\"Model.fields\"]\nallowed-writers = [\"Store.*\"]\n",
    )
        .write("pkg/__init__.py", "")
        .write("pkg/util.py", UTIL)
        .write("pkg/api.py", caller)
        .write("pkg/gone.py", caller)
        .write("pkg/bad.py", caller)
        .write("pkg/latin.py", caller);
    let util = uri(&p.dir.join("pkg/util.py"));
    let api = uri(&p.dir.join("pkg/api.py"));
    let mut lsp = Lsp::start(&p.dir, &["server", "--stdio"]);
    lsp.request(
        "initialize",
        json!({"processId": null, "rootUri": uri(&p.dir), "capabilities": {}}),
    );
    lsp.notify("initialized", json!({}));
    lsp.ready();
    lsp.open(&util, UTIL);
    lsp.diagnostics(&util, <[Value]>::is_empty);
    // Two edits inside the debounce: only the last one is analyzed.
    let blocking = "import time\n\n\ndef helper():\n    time.sleep(1)\n";
    lsp.change(
        &util,
        2,
        "import time\n\n\ndef helper():\n    time.sleep(2)\n",
    );
    lsp.change(&util, 3, blocking);
    lsp.diagnostics(&util, <[Value]>::is_empty);
    let stats = lsp.request("heki/stats", Value::Null);
    assert_eq!(
        stats["edited_reanalyses"], 1,
        "one debounced edit; the open of the text the load analyzed only checks it: {stats}"
    );
    // Before the save, one queued caller disappears, another stops parsing, and a third can no
    // longer be read.
    std::fs::remove_file(p.dir.join("pkg/gone.py")).unwrap();
    p.write("pkg/bad.py", "def handler(:\n");
    std::fs::write(p.dir.join("pkg/latin.py"), b"\xff\xfe").unwrap();
    // A save without text re-reads the open document; queued callers come from the disk.
    lsp.notify(
        "textDocument/didSave",
        json!({"textDocument": {"uri": util}}),
    );
    let diags = lsp.diagnostics(&api, |d| !d.is_empty());
    assert_eq!(codes(&diags), vec!["EFF101"]);
    assert_eq!(diags[0]["severity"], 1, "lint.severity = error");
    let related = diags[0]["relatedInformation"].as_array().unwrap();
    assert_eq!(related[0]["location"]["uri"], api);
    assert_eq!(related[1]["location"]["uri"], util);
    // The caller that stops parsing is a report of its own, as `heki check` shows it.
    let bad = uri(&p.dir.join("pkg/bad.py"));
    let diags = lsp.diagnostics(&bad, |d| codes(d) == ["invalid-syntax"]);
    assert_eq!(
        diags[0]["range"]["start"],
        json!({"line": 0, "character": 12})
    );
    // Closing a document inside the debounce drops its pending analysis. The index took the
    // blocking text, the disk still holds the first one: the file is analyzed from the disk, and
    // the caller's report goes, as `heki check` finds.
    lsp.change(&util, 4, UTIL);
    lsp.notify(
        "textDocument/didClose",
        json!({"textDocument": {"uri": util}}),
    );
    lsp.diagnostics(&util, <[Value]>::is_empty);
    let stats = lsp.settle();
    assert_eq!(lsp.latest[&api], Vec::<Value>::new(), "{stats}");
    assert!(!p.check(&[]).1.contains("EFF101"));
    // The debounced edit and the close; the save of the text the edit analyzed only checks it.
    assert_eq!(stats["edited_reanalyses"], 2, "{stats}");
    // `api.py` at the save, and at the close again. The callers `gone.py` (deleted), `bad.py`, and
    // `latin.py` (now modules heki cannot parse or read, still indexed) took their calls of
    // `helper` with them at the save: `util.py` is only checked again for that.
    assert_eq!(stats["dependent_reanalyses"], 2, "{stats}");
    assert_eq!(stats["indexed_files"], 5, "{stats}");
    lsp.stop(true);
}

#[test]
fn lsp_code_actions_for_rewrites_plain_diagnostics_and_other_ranges() {
    let p = Project::new("lsp_actions");
    let text = "import time\n\n\ndef member(n):\n    allowed = list(range(0, 50, 3))\n    hits = []\n    for p in range(n):\n        if p in allowed:\n            hits.append(p)\n    return hits\n\n\nasync def handler():\n    time.sleep(1)\n";
    // `OPT110` is opt-in: the configuration names it.
    p.write("a.py", text)
        .write("heki.toml", "[lint]\nextend-select = [\"OPT110\"]\n");
    let a = uri(&p.dir.join("a.py"));
    let mut lsp = Lsp::start(&p.dir, &["server", "--stdio"]);
    lsp.request(
        "initialize",
        json!({"processId": null, "rootUri": uri(&p.dir), "capabilities": {}}),
    );
    lsp.notify("initialized", json!({}));
    lsp.ready();
    lsp.open(&a, text);
    let diags = lsp.diagnostics(&a, |d| d.len() == 2);
    assert_eq!(codes(&diags), vec!["OPT110", "EFF101"]);
    // A proven-safe size-dependent rewrite is a `refactor.rewrite.heki` action.
    let actions = lsp.code_actions(&a, &diags[0]["range"], &diags[..1]);
    assert_eq!(actions.len(), 2, "{actions:#?}");
    assert_eq!(actions[0]["kind"], "refactor.rewrite.heki");
    assert_eq!(
        actions[0]["title"],
        "Apply the proven-safe OPT110 rewrite (size-dependent)"
    );
    assert_eq!(actions[0]["isPreferred"], false);
    assert_eq!(
        actions[1]["title"],
        "Suppress OPT110 with `# heki: ignore[OPT110]`"
    );
    // `only` keeps the kinds asked for, a parent kind asking for the kinds below it.
    let kinds_of = |only: Value, lsp: &mut Lsp| -> Vec<Value> {
        let context = json!({"diagnostics": &diags[..1], "only": only});
        let actions = lsp.code_actions_of(&a, &diags[0]["range"], context);
        actions.iter().map(|a| a["kind"].clone()).collect()
    };
    assert_eq!(
        kinds_of(json!(["refactor"]), &mut lsp),
        ["refactor.rewrite.heki"]
    );
    assert_eq!(kinds_of(json!(["quickfix"]), &mut lsp), ["quickfix"]);
    assert!(kinds_of(json!(["source.fixAll"]), &mut lsp).is_empty());
    // A diagnostic without a fix only offers the suppression.
    let actions = lsp.code_actions(&a, &diags[1]["range"], &diags[1..]);
    assert_eq!(actions.len(), 1, "{actions:#?}");
    assert_eq!(
        actions[0]["edit"]["changes"][&a][0]["range"]["start"],
        json!({"line": 13, "character": 17})
    );
    // A range away from every diagnostic has no actions.
    let none = json!({"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 3}});
    assert!(lsp.code_actions(&a, &none, &[]).is_empty());
    lsp.stop(true);
}

/// The unsafe `MUT118` fix of a Python 3.15 target is a quick fix that is not preferred.
#[test]
fn lsp_offers_the_unsafe_sentinel_fix_as_a_quick_fix() {
    let p = Project::new("lsp_unsafe_fix");
    let text = "import copy\nfrom dataclasses import dataclass\n\nMISSING = object()\n\n\n@dataclass\nclass Field:\n    default: object = MISSING\n\n\ndef given(item: Field) -> bool:\n    return item.default is not MISSING\n\n\ndef isolated(item: Field) -> Field:\n    return copy.deepcopy(item)\n";
    p.write("a.py", text).write(
        "heki.toml",
        "target-version = \"py315\"\n\n[lint]\nextend-select = [\"MUT118\"]\n",
    );
    let a = uri(&p.dir.join("a.py"));
    let mut lsp = Lsp::start(&p.dir, &["server", "--stdio"]);
    lsp.request(
        "initialize",
        json!({"processId": null, "rootUri": uri(&p.dir), "capabilities": {}}),
    );
    lsp.notify("initialized", json!({}));
    lsp.ready();
    lsp.open(&a, text);
    let diags = lsp.diagnostics(&a, |d| !d.is_empty());
    assert_eq!(codes(&diags), vec!["MUT118"]);
    let actions = lsp.code_actions(&a, &diags[0]["range"], &diags);
    assert_eq!(actions.len(), 2, "{actions:#?}");
    assert_eq!(actions[0]["title"], "Apply the unsafe MUT118 fix");
    assert_eq!(actions[0]["kind"], "quickfix");
    assert_eq!(actions[0]["isPreferred"], false);
    assert_eq!(
        actions[0]["edit"]["changes"][&a][0],
        json!({
            "range": {"start": {"line": 3, "character": 10}, "end": {"line": 3, "character": 18}},
            "newText": "sentinel(\"MISSING\")"
        })
    );
    lsp.stop(true);
}

#[test]
fn lsp_reports_an_invalid_configuration() {
    let p = Project::new("lsp_bad_config");
    p.write("heki.toml", "[lint]\nselect = [\"NOPE1\"]\n")
        .write("a.py", UTIL);
    let mut lsp = Lsp::start(&p.dir, &["lsp"]);
    lsp.request(
        "initialize",
        json!({"processId": null, "rootUri": uri(&p.dir), "capabilities": {}}),
    );
    lsp.notify("initialized", json!({}));
    let log = lsp.log("unknown rule selector `NOPE1`");
    assert_eq!(log["params"]["type"], 2);
    // The server says what `heki check` says, with the file's path as the server has it.
    let (_, _, cli) = p.heki(&["check"]);
    let message = log["params"]["message"].as_str().unwrap();
    let after_path = |text: &str| text.split_once(".toml").map(|(_, rest)| rest.to_owned());
    assert_eq!(
        after_path(message),
        after_path(cli.trim_end()),
        "{message}\n{cli}"
    );
    assert!(
        message.ends_with(
            "\n  = docs: https://heki.koxudaxi.dev/configuration/#rule-selection-toolhekilint"
        ),
        "{message}"
    );
    assert_eq!(
        lsp.settle(),
        json!({"ready": false, "open_documents": 0, "in_flight": 0, "published": 0})
    );
    // Without a workspace, documents are not analyzed.
    let a = uri(&p.dir.join("a.py"));
    lsp.open(&a, UTIL);
    assert_eq!(
        lsp.settle(),
        json!({"ready": false, "open_documents": 1, "in_flight": 0, "published": 0})
    );
    lsp.stop(true);
}

/// A value of a defaults table that every contract sets the key over is a configuration error
/// of the server's load too, as `heki check` says it, whatever rules the folder selects.
#[test]
fn lsp_reports_a_defaults_value_no_contract_takes() {
    let p = Project::new("lsp_defaults_value");
    p.write(
        "heki.toml",
        "[lint]\nselect = [\"OPT101\"]\n\n[call-owners-defaults]\nreferences = \"bogus\"\n\n[[call-owners]]\ntargets = [\"a.f\"]\nreferences = \"calls\"\n",
    )
    .write("a.py", UTIL);
    let mut lsp = Lsp::start(&p.dir, &["lsp"]);
    lsp.request(
        "initialize",
        json!({"processId": null, "rootUri": uri(&p.dir), "capabilities": {}}),
    );
    lsp.notify("initialized", json!({}));
    let log = lsp.log("unknown `references` value `bogus` in call-owners-defaults");
    let (code, _, cli) = p.heki(&["check"]);
    assert_eq!(code, 2, "{cli}");
    let message = log["params"]["message"].as_str().unwrap();
    let after_path = |text: &str| text.split_once(".toml").map(|(_, rest)| rest.to_owned());
    assert_eq!(
        after_path(message),
        after_path(cli.trim_end()),
        "{message}\n{cli}"
    );
    assert!(message.contains(".toml:5:14: "), "{message}");
    lsp.stop(true);
}

#[test]
fn lsp_applies_document_changes_in_message_order() {
    let p = Project::new("lsp_order");
    let quadratic =
        "def f(items):\n    x = []\n    for i in items:\n        x = x + [i]\n    return x\n";
    p.write("a.py", quadratic).write("b.py", quadratic);
    let (a, b) = (uri(&p.dir.join("a.py")), uri(&p.dir.join("b.py")));
    let mut lsp = Lsp::start(&p.dir, &["server", "--stdio"]);
    lsp.request(
        "initialize",
        json!({"processId": null, "rootUri": uri(&p.dir), "capabilities": {}}),
    );
    lsp.notify("initialized", json!({}));
    lsp.ready();
    // Sent back to back: the change applies to the opened document, whatever the analysis of
    // the open does meanwhile.
    lsp.open(&a, quadratic);
    lsp.change(&a, 2, "def f(items):\n    return list(items)\n");
    // A document closed right after it was opened stays closed.
    lsp.open(&b, quadratic);
    lsp.notify("textDocument/didClose", json!({"textDocument": {"uri": b}}));
    let stats = lsp.settle();
    assert_eq!(stats["open_documents"], 1, "{stats}");
    assert_eq!(lsp.latest[&a], Vec::<Value>::new());
    assert_eq!(lsp.latest[&b], Vec::<Value>::new());
    lsp.stop(true);
}

/// A server indexing `p`, ready for documents (`capabilities` of the client).
fn ready_server(p: &Project, capabilities: Value) -> Lsp {
    let mut lsp = Lsp::start(&p.dir, &["server", "--stdio"]);
    lsp.request(
        "initialize",
        json!({"processId": null, "rootUri": uri(&p.dir), "capabilities": capabilities}),
    );
    lsp.notify("initialized", json!({}));
    lsp.ready();
    lsp
}

#[test]
fn lsp_positions_and_suppressions_in_documents_with_cr_line_breaks() {
    let p = Project::new("lsp_cr");
    let text = "import time  # heki: ignore[EFF101]\r\rasync def h():\r    time.sleep(1)\r";
    p.write("a.py", text);
    let a = uri(&p.dir.join("a.py"));
    let mut lsp = ready_server(&p, json!({}));
    lsp.open(&a, text);
    let diags = lsp.diagnostics(&a, |d| !d.is_empty());
    assert_eq!(codes(&diags), vec!["EFF101"]);
    assert_eq!(
        diags[0]["range"]["start"],
        json!({"line": 3, "character": 4})
    );
    // The suppression goes at the end of that line, before its line break.
    let actions = lsp.code_actions(&a, &diags[0]["range"], &diags);
    assert_eq!(
        actions[0]["edit"]["changes"][&a][0]["range"]["start"],
        json!({"line": 3, "character": 17})
    );
    lsp.stop(true);
}

#[test]
fn lsp_withholds_suppressions_that_would_land_in_a_continuation_or_a_string() {
    let p = Project::new("lsp_suppress_where");
    let text = "import time\n\n\nasync def a():\n    return time.sleep(1) \\\n        or 0\n\n\nasync def b():\n    return time.sleep(2) or \"\"\"x\n    y\"\"\"\n\n\nasync def c():\n    return (time.sleep(3),\n            0)\n\n\nasync def d(x):\n    return time.sleep(4) or f\"\"\"{x}\n    y\"\"\"\n\n\nasync def e(x):\n    return t\"\"\"{\n        time.sleep(5)\n    }\"\"\" and time.sleep(6)\n";
    p.write("a.py", text);
    let a = uri(&p.dir.join("a.py"));
    let mut lsp = ready_server(&p, json!({}));
    lsp.open(&a, text);
    let diags = lsp.diagnostics(&a, |d| d.len() == 6);
    assert_eq!(codes(&diags), vec!["EFF101"; 6]);
    // A comment after the `\` would end the statement there; one on the `"""` line would be
    // part of the string, also of an f-string, whose replacement fields take none either. Inside
    // brackets and after the end of a string a comment is fine.
    let expected = [false, false, true, false, false, true];
    for (d, offered) in diags.iter().zip(expected) {
        let actions = lsp.code_actions(&a, &d["range"], std::slice::from_ref(d));
        assert_eq!(!actions.is_empty(), offered, "{d}: {actions:#?}");
    }
    lsp.stop(true);
}

#[test]
fn lsp_exit_codes_follow_the_shutdown_handshake() {
    let p = Project::new("lsp_exit");
    let status = |lsp: &mut Lsp| common::wait_or_hang(&mut lsp.child, "the server").code();
    // A client may take its time between `shutdown` and `exit`; `exit` ends the process with 0
    // even while stdin stays open.
    let mut lsp = ready_server(&p, json!({}));
    assert_eq!(lsp.request("shutdown", Value::Null), Value::Null);
    std::thread::sleep(std::time::Duration::from_millis(2500));
    assert!(
        lsp.child.try_wait().unwrap().is_none(),
        "ended before `exit`"
    );
    lsp.notify("exit", Value::Null);
    assert_eq!(status(&mut lsp), Some(0));
    // `exit` without `shutdown`, or stdin closing without either (a client that went away,
    // also before any message): 1.
    let mut lsp = ready_server(&p, json!({}));
    lsp.notify("exit", Value::Null);
    assert_eq!(status(&mut lsp), Some(1));
    assert_eq!(ready_server(&p, json!({})).hang_up().code(), Some(1));
    let lsp = Lsp::start(&p.dir, &["server", "--stdio"]);
    assert_eq!(lsp.hang_up().code(), Some(1));
    // Stdin closing after `shutdown`: 0.
    let mut lsp = ready_server(&p, json!({}));
    assert_eq!(lsp.request("shutdown", Value::Null), Value::Null);
    assert_eq!(lsp.hang_up().code(), Some(0));
}

#[test]
fn lsp_code_actions_only_edit_the_analyzed_version() {
    let p = Project::new("lsp_stale_actions");
    let text =
        "def f(items):\n    x = []\n    for i in items:\n        x = x + [i]\n    return x\n";
    p.write("pyproject.toml", SELECTS_OPT101)
        .write("a.py", text);
    let a = uri(&p.dir.join("a.py"));
    let mut lsp = ready_server(
        &p,
        json!({"workspace": {"workspaceEdit": {"documentChanges": true}}}),
    );
    lsp.open(&a, text);
    let diags = lsp.diagnostics(&a, |d| !d.is_empty());
    assert_eq!(codes(&diags), vec!["OPT101"]);
    // An edit inside the debounce: the published fix was computed on version 1.
    lsp.change(&a, 2, &text.replace("x + [i]", "x + [0]"));
    let stale = lsp.request(
        "textDocument/codeAction",
        json!({"textDocument": {"uri": a}, "range": diags[0]["range"], "context": {"diagnostics": diags}}),
    );
    assert_eq!(stale, Value::Null);
    lsp.settle();
    let diags = lsp.latest[&a].clone();
    let actions = lsp.code_actions(&a, &diags[0]["range"], &diags);
    assert_eq!(actions.len(), 2, "{actions:#?}");
    // Versioned edits for a client that applies them: it rejects them for any other version.
    let change = &actions[0]["edit"]["documentChanges"][0];
    assert_eq!(change["textDocument"], json!({"uri": a, "version": 2}));
    assert_eq!(change["edits"][0]["newText"], "x.append(0)");
    assert_eq!(
        actions[1]["edit"]["documentChanges"][0]["textDocument"]["version"],
        2
    );
    lsp.stop(true);
}

#[test]
fn lsp_keeps_open_documents_through_reloads_and_deletions_until_they_close() {
    let p = Project::new("lsp_unsaved_reload");
    let caller = "from helper import wait\n\n\nasync def handler():\n    wait()\n";
    p.write("caller.py", caller);
    let (helper, handler) = (uri_in(&p.dir, "helper.py"), uri(&p.dir.join("caller.py")));
    let mut lsp = ready_server(
        &p,
        json!({"workspace": {"didChangeWatchedFiles": {"dynamicRegistration": true}}}),
    );
    // A new module, never saved, that the caller already imports.
    lsp.open(&helper, "import time\n\n\ndef wait():\n    time.sleep(1)\n");
    lsp.open(&handler, caller);
    let eff101 = |lsp: &mut Lsp| {
        lsp.settle();
        codes(&lsp.latest[&handler]) == ["EFF101"]
    };
    assert!(eff101(&mut lsp));
    // A configuration change indexes the workspace again, with the open documents.
    p.write("pyproject.toml", "[project]\nname = \"t\"\n\n[tool.heki]\n");
    let config = uri(&p.dir.join("pyproject.toml"));
    lsp.notify(
        "workspace/didChangeWatchedFiles",
        json!({"changes": [{"uri": config, "type": 2}]}),
    );
    assert!(eff101(&mut lsp), "{:?}", lsp.latest[&handler]);
    // The caller's file is deleted on the disk while its document stays open.
    std::fs::remove_file(p.dir.join("caller.py")).unwrap();
    lsp.notify(
        "workspace/didChangeWatchedFiles",
        json!({"changes": [{"uri": handler, "type": 3}]}),
    );
    assert!(eff101(&mut lsp), "{:?}", lsp.latest[&handler]);
    // Closed, the never-saved helper leaves the project.
    lsp.notify(
        "textDocument/didClose",
        json!({"textDocument": {"uri": helper}}),
    );
    lsp.notify(
        "textDocument/didSave",
        json!({"textDocument": {"uri": handler}, "text": caller}),
    );
    lsp.settle();
    assert_eq!(lsp.latest[&handler], Vec::<Value>::new());
    let stats = lsp.request("heki/stats", Value::Null);
    assert_eq!(stats["indexed_files"], 1, "{stats}");
    lsp.stop(true);
}

/// Such a file changes no summary of another one: they are checked again, and only where a rule
/// runs that rewrites uses of builtins.
#[test]
fn lsp_analyzes_no_file_again_for_one_that_may_patch_builtins() {
    let grow = "def grow(n):\n    out = list()\n    for i in range(n):\n        out = out + [i]\n    return out\n";
    for (rule, checked) in [("OPT101", true), ("EFF101", false)] {
        let p = Project::new(&format!("lsp_may_patch_{rule}"));
        p.write("heki.toml", &format!("[lint]\nselect = [\"{rule}\"]\n"))
            .write("grow.py", grow);
        let unread = p.dir.join("unread.py");
        std::fs::write(&unread, b"\xff\xfe").unwrap();
        let mut lsp = ready_server(
            &p,
            json!({"workspace": {"didChangeWatchedFiles": {"dynamicRegistration": true}}}),
        );
        let grow_uri = uri(&p.dir.join("grow.py"));
        lsp.open(&grow_uri, grow);
        let before = lsp.settle();
        for text in ["# coding: cp1252\n", "NAME = 1\n"] {
            let published = lsp.publications.len();
            std::fs::write(&unread, text).unwrap();
            lsp.notify(
                "workspace/didChangeWatchedFiles",
                json!({"changes": [{"uri": uri(&unread), "type": 2}]}),
            );
            let after = lsp.settle();
            assert_eq!(
                after["dependent_reanalyses"],
                before["dependent_reanalyses"]
            );
            assert_eq!(lsp.publications[published..].contains(&grow_uri), checked);
        }
        lsp.stop(true);
    }
}

// Unix only: symbolic links to files need no privilege there.
#[cfg(unix)]
#[test]
fn lsp_closes_a_document_whose_file_resolves_elsewhere_by_then() {
    // A document keeps the path it was opened by. Its file can change into one that resolves
    // elsewhere before it closes: here a symbolic link; on Windows a file resolved while it is
    // being deleted is found in `\$Extend\$Deleted`. The `didClose` still closes it, so the
    // deletion reported next removes the module.
    let p = Project::new("lsp_close_resolved_elsewhere");
    let other = Project::new("lsp_close_resolved_elsewhere_target");
    let helper = "import time\n\n\ndef wait():\n    time.sleep(1)\n";
    let caller = "from helper import wait\n\n\nasync def handler():\n    wait()\n";
    p.write("helper.py", helper).write("caller.py", caller);
    other.write("helper.py", helper);
    let (module, handler) = (uri(&p.dir.join("helper.py")), uri(&p.dir.join("caller.py")));
    let mut lsp = ready_server(
        &p,
        json!({"workspace": {"didChangeWatchedFiles": {"dynamicRegistration": true}}}),
    );
    lsp.open(&module, helper);
    lsp.open(&handler, caller);
    lsp.settle();
    assert_eq!(codes(&lsp.latest[&handler]), ["EFF101"]);
    std::fs::remove_file(p.dir.join("helper.py")).unwrap();
    std::os::unix::fs::symlink(other.dir.join("helper.py"), p.dir.join("helper.py")).unwrap();
    lsp.notify(
        "textDocument/didClose",
        json!({"textDocument": {"uri": module}}),
    );
    assert_eq!(lsp.settle()["open_documents"], 1);
    std::fs::remove_file(p.dir.join("helper.py")).unwrap();
    lsp.notify(
        "workspace/didChangeWatchedFiles",
        json!({"changes": [{"uri": module, "type": 3}]}),
    );
    let stats = lsp.settle();
    assert_eq!(lsp.latest[&handler], Vec::<Value>::new());
    assert_eq!(stats["indexed_files"], 1, "{stats}");
    lsp.stop(true);
}

/// A file the client reported deleted while the disk still lists it, unreadable: a Windows
/// file deleted while another process holds it open, which here a file without permissions
/// stands for. It is removed only after the server has handled the event.
#[cfg(unix)]
fn delete_while_listed(p: &Project, lsp: &mut Lsp, rel: &str, close: bool) {
    use std::os::unix::fs::PermissionsExt;
    let path = p.dir.join(rel);
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000)).unwrap();
    let u = uri(&path);
    lsp.notify(
        "workspace/didChangeWatchedFiles",
        json!({"changes": [{"uri": u, "type": 3}]}),
    );
    if close {
        lsp.notify("textDocument/didClose", json!({"textDocument": {"uri": u}}));
    }
    lsp.settle();
    std::fs::remove_file(&path).unwrap();
}

#[cfg(unix)]
#[test]
fn lsp_drops_a_deleted_module_whatever_the_disk_still_shows() {
    // A project module shadowing a catalogued one: while it is there `requests.get` is the
    // project's function; once it is gone it is the blocking catalogued call. A module heki
    // only cannot read would resolve to nothing instead.
    let p = Project::new("lsp_deleted_listed");
    let caller = "import requests\n\n\nasync def fetch(url):\n    return requests.get(url)\n";
    let shadow = "def get(url):\n    return url\n";
    p.write("requests.py", shadow).write("caller.py", caller);
    let (module, handler) = (
        uri(&p.dir.join("requests.py")),
        uri(&p.dir.join("caller.py")),
    );
    let mut lsp = ready_server(
        &p,
        json!({"workspace": {"didChangeWatchedFiles": {"dynamicRegistration": true}}}),
    );
    lsp.open(&module, shadow);
    lsp.open(&handler, caller);
    lsp.settle();
    assert_eq!(lsp.latest[&handler], Vec::<Value>::new());
    // Deleted while its document is open: the document is closed after the event.
    delete_while_listed(&p, &mut lsp, "requests.py", true);
    assert_eq!(codes(&lsp.latest[&handler]), ["EFF101"]);
    assert!(
        p.check(&["--output-format", "concise"])
            .1
            .contains("EFF101")
    );
    let stats = lsp.request("heki/stats", Value::Null);
    assert_eq!(stats["indexed_files"], 1, "{stats}");
    lsp.stop(true);
}

/// The build configuration above a gone module, deleted while the disk still shows it: the
/// module is certainly gone then, as in a fresh check without the file. One open in the editor is
/// still there.
#[test]
fn lsp_reads_no_deleted_build_configuration() {
    for (file, text, deleted) in [
        ("setup.py", "setup(ext_modules=[])\n", "exact"),
        ("pkg/pyproject.toml", "[tool.maturin]\n", "exact"),
        ("setup.py", "setup(ext_modules=[ ])\n", "heuristic"),
    ] {
        let p = Project::new(&format!("lsp_deleted_build_{deleted}_{}", file.len()));
        p.write(
            "pyproject.toml",
            "[project]\nname = \"pkg\"\n\n[tool.heki.lint]\nextend-select = [\"IMP107\"]\n",
        )
        .write("pkg/__init__.py", "")
        .write("pkg/fast.py", "def run():\n    return 1\n")
        .write(file, text);
        assert_eq!(p.heki(&["snapshot", "--write"]).0, 0);
        std::fs::remove_file(p.dir.join("pkg/fast.py")).unwrap();
        let init = uri(&p.dir.join("pkg/__init__.py"));
        let watches =
            json!({"workspace": {"didChangeWatchedFiles": {"dynamicRegistration": true}}});
        let mut lsp = ready_server(&p, watches);
        lsp.open(&init, "");
        if deleted == "heuristic" {
            lsp.open(&uri(&p.dir.join(file)), text);
        }
        lsp.settle();
        let certainties = |lsp: &Lsp| -> Vec<String> {
            let found = lsp.latest[&init].iter().filter(|d| d["code"] == "IMP107");
            (found.map(|d| d["data"]["certainty"].as_str().unwrap().to_owned())).collect()
        };
        assert_eq!(certainties(&lsp), ["heuristic"], "{file}");
        for (kind, certainty) in [(3, deleted), (1, "heuristic")] {
            changed_on_disk(&mut lsp, &uri(&p.dir.join(file)), kind);
            lsp.settle();
            assert_eq!(certainties(&lsp), [certainty], "{file}");
        }
        lsp.stop(true);
    }
}

#[cfg(unix)]
#[test]
fn lsp_counts_a_deleted_package_marker_gone_for_the_module_layout() {
    // `src/__init__.py` makes `src` a package (`src.pkg.util`); deleted, `src` is a source root
    // and `pkg.util` names the blocking helper.
    let p = Project::new("lsp_deleted_marker");
    let caller = "from pkg.util import helper\n\n\nasync def handler():\n    helper()\n";
    p.write("src/__init__.py", "")
        .write("src/pkg/__init__.py", "")
        .write(
            "src/pkg/util.py",
            "import time\n\n\ndef helper():\n    time.sleep(1)\n",
        )
        .write("caller.py", caller);
    let handler = uri(&p.dir.join("caller.py"));
    let mut lsp = ready_server(
        &p,
        json!({"workspace": {"didChangeWatchedFiles": {"dynamicRegistration": true}}}),
    );
    lsp.open(&handler, caller);
    lsp.settle();
    assert_eq!(lsp.latest[&handler], Vec::<Value>::new());
    delete_while_listed(&p, &mut lsp, "src/__init__.py", false);
    assert_eq!(codes(&lsp.latest[&handler]), ["EFF101"]);
    assert!(
        p.check(&["--output-format", "concise"])
            .1
            .contains("EFF101")
    );
    lsp.stop(true);
}

#[cfg(unix)]
#[test]
fn lsp_counts_a_deleted_file_gone_for_testpaths() {
    // Without `suite/check_db.py`, `testpaths` find nothing and `check_io.py` is a test file.
    let p = Project::new("lsp_deleted_testpaths");
    let blocking = "import time\n\n\nasync def handler():\n    time.sleep(1)\n";
    p.write(
        "pytest.ini",
        "[pytest]\npython_files = check_*.py\ntestpaths = suite/check_*.py\n",
    )
    .write("suite/check_db.py", "")
    .write("app/check_io.py", blocking);
    let handler = uri(&p.dir.join("app/check_io.py"));
    let mut lsp = ready_server(
        &p,
        json!({"workspace": {"didChangeWatchedFiles": {"dynamicRegistration": true}}}),
    );
    lsp.open(&handler, blocking);
    lsp.settle();
    assert_eq!(codes(&lsp.latest[&handler]), ["EFF101"]);
    delete_while_listed(&p, &mut lsp, "suite/check_db.py", false);
    assert_eq!(lsp.latest[&handler], Vec::<Value>::new());
    assert_eq!(p.check(&[]).0, 0);
    lsp.stop(true);
}

#[test]
fn lsp_analyzes_documents_opened_together_in_the_order_they_were_opened() {
    // Never-saved modules opened at once, each importing the one opened before it. A module's
    // analysis finds the module before it in the index only if it runs after that module's, and
    // what an analysis affects waits for a save, so the blocking call at the bottom reaches the
    // `async def` at the top only when the analyses run in message order.
    const MODULES: usize = 24;
    let p = Project::new("lsp_open_order");
    let mut lsp = ready_server(&p, json!({}));
    lsp.open(
        &uri_in(&p.dir, "m0.py"),
        "import time\n\n\ndef f0():\n    time.sleep(1)\n",
    );
    for i in 1..MODULES {
        let below = i - 1;
        lsp.open(
            &uri_in(&p.dir, &format!("m{i}.py")),
            &format!("from m{below} import f{below}\n\n\ndef f{i}():\n    f{below}()\n"),
        );
    }
    let top = MODULES - 1;
    let handler = uri_in(&p.dir, "handler.py");
    lsp.open(
        &handler,
        &format!("from m{top} import f{top}\n\n\nasync def handler():\n    f{top}()\n"),
    );
    lsp.settle();
    assert_eq!(codes(&lsp.latest[&handler]), ["EFF101"]);
    lsp.stop(true);
}

#[test]
fn lsp_reports_invalid_rule_options_as_a_failed_load() {
    let p = Project::new("lsp_bad_targets");
    let text = "import time\n\n\nasync def h():\n    time.sleep(1)\n";
    p.write("a.py", text);
    let a = uri(&p.dir.join("a.py"));
    let mut lsp = ready_server(
        &p,
        json!({"workspace": {"didChangeWatchedFiles": {"dynamicRegistration": true}}}),
    );
    lsp.open(&a, text);
    assert_eq!(
        codes(&lsp.diagnostics(&a, |d| !d.is_empty())),
        vec!["EFF101"]
    );
    // A write owner whose target lacks its class: `heki check` exits with 2 before reporting.
    p.write(
        "heki.toml",
        "[[write-owners]]\nname = \"store\"\ntargets = [\"fields\"]\n",
    );
    assert_eq!(p.check(&[]).0, 2);
    lsp.notify(
        "workspace/didChangeWatchedFiles",
        json!({"changes": [{"uri": uri(&p.dir.join("heki.toml")), "type": 1}]}),
    );
    let log = lsp.log("invalid write-owners target `fields`");
    assert_eq!(log["params"]["type"], 2);
    let stats = lsp.settle();
    assert_eq!(stats["ready"], false, "{stats}");
    assert_eq!(lsp.latest[&a], Vec::<Value>::new());
    lsp.stop(true);
}

#[test]
fn lsp_reloads_when_a_file_the_configuration_includes_changes() {
    let p = Project::new("lsp_included_config");
    let text = "class Model:\n    def __init__(self) -> None:\n        self.fields: list[int] = []\n\n\ndef ok_write(m: Model) -> None:\n    m.fields = [1]\n\n\ndef bad_write(m: Model) -> None:\n    m.fields = [2]\n";
    p.write("pkg/__init__.py", "")
        .write("pkg/m.py", text)
        .write("heki.toml", "include = [\"contracts/w.toml\"]\n")
        .write("contracts/w.toml", "");
    let a = uri(&p.dir.join("pkg/m.py"));
    let included = uri(&p.dir.join("contracts/w.toml"));
    let mut lsp = ready_server(
        &p,
        json!({"workspace": {"didChangeWatchedFiles": {"dynamicRegistration": true}}}),
    );
    lsp.open(&a, text);
    lsp.settle();
    assert_eq!(lsp.latest[&a], Vec::<Value>::new());
    let contract = "[groups]\nwriters = [\"pkg.m.ok_write\"]\n\n[[write-owners]]\nname = \"w\"\ntargets = [\"pkg.m.Model.fields\"]\nallowed-writers = [\"@writers\"]\n";
    p.write("contracts/w.toml", contract);
    let changed = json!({"changes": [{"uri": included, "type": 2}]});
    lsp.notify("workspace/didChangeWatchedFiles", changed.clone());
    assert_eq!(
        codes(&lsp.diagnostics(&a, |d| !d.is_empty())),
        vec!["MUT201"]
    );
    // An invalid included file fails the load; fixing it reloads the workspace again.
    p.write("contracts/w.toml", "[[write-owners]\n");
    lsp.notify("workspace/didChangeWatchedFiles", changed.clone());
    let log = lsp.log("the configuration file is not valid TOML");
    assert_eq!(log["params"]["type"], 2);
    assert_eq!(lsp.settle()["ready"], false);
    p.write("contracts/w.toml", contract);
    lsp.notify("workspace/didChangeWatchedFiles", changed);
    assert_eq!(
        codes(&lsp.diagnostics(&a, |d| !d.is_empty())),
        vec!["MUT201"]
    );
    lsp.stop(true);
}

/// Deleting the configuration file a folder was loaded with reloads that folder with the
/// configuration `heki check` finds there now, above it. Each folder is a project of its own:
/// the other folder keeps its configuration.
#[test]
fn lsp_reloads_a_folder_whose_configuration_is_deleted() {
    let p = Project::new("lsp_config_deleted");
    common::init_repository(&p.dir);
    let text = "import time\n\n\nasync def h():\n    time.sleep(1)\n";
    let off = "[lint]\nignore = [\"EFF101\"]\n";
    p.write("pyproject.toml", "[tool.heki]\n")
        .write("a/heki.toml", off)
        .write("a/m.py", text)
        .write("b/heki.toml", off)
        .write("b/m.py", text);
    let mut lsp = Lsp::start(&p.dir, &["server", "--stdio"]);
    lsp.request(
        "initialize",
        json!({
            "processId": null,
            "workspaceFolders": [
                {"uri": uri(&p.dir.join("a")), "name": "a"},
                {"uri": uri(&p.dir.join("b")), "name": "b"},
            ],
            "capabilities": {"workspace": {"didChangeWatchedFiles": {"dynamicRegistration": true}}},
        }),
    );
    lsp.notify("initialized", json!({}));
    let (a, b) = (uri(&p.dir.join("a/m.py")), uri(&p.dir.join("b/m.py")));
    lsp.open(&a, text);
    lsp.open(&b, text);
    lsp.settle();
    assert_eq!(lsp.latest[&a], Vec::<Value>::new());
    assert_eq!(lsp.latest[&b], Vec::<Value>::new());
    let deleted = json!({"changes": [{"uri": uri(&p.dir.join("a/heki.toml")), "type": 3}]});
    std::fs::remove_file(p.dir.join("a/heki.toml")).unwrap();
    lsp.notify("workspace/didChangeWatchedFiles", deleted);
    assert_eq!(
        codes(&lsp.diagnostics(&a, |d| !d.is_empty())),
        vec!["EFF101"]
    );
    lsp.settle();
    assert_eq!(lsp.latest[&b], Vec::<Value>::new());
    let (code, out, _) = p.heki(&["check", "a", "--output-format", "concise"]);
    assert_eq!(code, 1, "{out}");
    lsp.stop(true);
}

#[test]
fn lsp_watches_the_baseline_file_whatever_its_name() {
    let p = Project::new("lsp_baseline_name");
    let text = "import time\n\n\nasync def h():\n    time.sleep(1)\n";
    let entry = |qualname: &str| {
        format!(
            "version = 2\n\n[[entries]]\npath = \"a.py\"\nqualname = \"{qualname}\"\nrule_code = \"EFF101\"\ntarget = \"time.sleep\"\ncount = 1\n"
        )
    };
    p.write("a.py", text)
        .write("heki.toml", "baseline = \"kept[1]/accepted.baseline\"\n")
        .write("kept[1]/accepted.baseline", &entry("other"));
    let a = uri(&p.dir.join("a.py"));
    let baseline = uri(&p.dir.join("kept[1]/accepted.baseline"));
    let mut lsp = Lsp::start(&p.dir, &["server", "--stdio"]);
    lsp.request(
        "initialize",
        json!({
            "processId": null,
            "rootUri": uri(&p.dir),
            "capabilities": {"workspace": {"didChangeWatchedFiles": {"dynamicRegistration": true}}},
        }),
    );
    lsp.notify("initialized", json!({}));
    let registration = lsp.wait("the registration of the baseline", |m| {
        m["method"] == "client/registerCapability"
            && m["params"]["registrations"][0]["id"] == "heki-loaded-files"
    });
    let glob =
        registration["params"]["registrations"][0]["registerOptions"]["watchers"][0]["globPattern"]
            .as_str()
            .unwrap()
            .to_owned();
    assert!(glob.ends_with("/kept[[]1]/accepted.baseline"), "{glob}");
    lsp.open(&a, text);
    lsp.diagnostics(&a, |d| !d.is_empty());
    p.write("kept[1]/accepted.baseline", &entry("h"));
    lsp.notify(
        "workspace/didChangeWatchedFiles",
        json!({"changes": [{"uri": baseline, "type": 2}]}),
    );
    lsp.diagnostics(&a, <[Value]>::is_empty);
    lsp.stop(true);
}

/// A server for `p` whose client registers file watchers on request.
fn watching_server(p: &Project) -> Lsp {
    let mut lsp = Lsp::start(&p.dir, &["server", "--stdio"]);
    lsp.request(
        "initialize",
        json!({
            "processId": null,
            "rootUri": uri(&p.dir),
            "capabilities": {"workspace": {"didChangeWatchedFiles": {"dynamicRegistration": true}}},
        }),
    );
    lsp.notify("initialized", json!({}));
    lsp
}

/// The next registration of files besides those of the project watches `pkg/data/**`, and
/// `pkg/data.*` for an extension module.
fn watches_the_directory(lsp: &mut Lsp) {
    let registration = lsp.wait("the registration of the directory", |m| {
        m["method"] == "client/registerCapability"
            && m["params"]["registrations"][0]["id"] == "heki-loaded-files"
    });
    let watchers = &registration["params"]["registrations"][0]["registerOptions"]["watchers"];
    for (watcher, files) in [(0, "/pkg/data.*"), (1, "/pkg/data/**")] {
        let glob = watchers[watcher]["globPattern"].as_str().unwrap();
        assert!(glob.ends_with(files), "{glob}");
    }
}

fn changed_on_disk(lsp: &mut Lsp, uri: &str, kind: u8) {
    lsp.notify(
        "workspace/didChangeWatchedFiles",
        json!({"changes": [{"uri": uri, "type": kind}]}),
    );
}

#[test]
fn lsp_watches_the_directory_of_a_gone_public_module() {
    let p = Project::new("lsp_gone_module_watch");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"pkg\"\n\n[tool.heki.lint]\nextend-select = [\"IMP107\"]\n",
    )
    .write("pkg/__init__.py", "")
    .write("pkg/data/__init__.py", "")
    .write("pkg/data/words.csv", "");
    assert_eq!(p.heki(&["snapshot", "--write"]).0, 0);
    let init = uri(&p.dir.join("pkg/__init__.py"));
    let data = uri(&p.dir.join("pkg/data/__init__.py"));
    let words = uri(&p.dir.join("pkg/data/words.csv"));
    std::fs::remove_file(p.dir.join("pkg/data/__init__.py")).unwrap();
    let mut lsp = watching_server(&p);
    watches_the_directory(&mut lsp);
    lsp.open(&init, "");
    // An unsaved document is the module, so the directory needs no watch until it is closed.
    lsp.open(&data, "x = 42\n");
    changed_on_disk(&mut lsp, &data, 3);
    lsp.wait("the withdrawal", |m| {
        m["method"] == "client/unregisterCapability"
    });
    lsp.notify(
        "textDocument/didClose",
        json!({"textDocument": {"uri": data}}),
    );
    watches_the_directory(&mut lsp);
    lsp.settle();
    assert_eq!(lsp.latest[&init], Vec::<Value>::new());
    std::fs::remove_file(p.dir.join("pkg/data/words.csv")).unwrap();
    changed_on_disk(&mut lsp, &words, 3);
    lsp.diagnostics(&init, |d| d.iter().any(|d| d["code"] == "IMP107"));
    // The file comes back while the unsaved document is the module and the directory unwatched.
    lsp.open(&data, "x = 42\n");
    changed_on_disk(&mut lsp, &data, 3);
    lsp.wait("the withdrawal", |m| {
        m["method"] == "client/unregisterCapability"
    });
    p.write("pkg/data/words.csv", "");
    lsp.notify(
        "textDocument/didClose",
        json!({"textDocument": {"uri": data}}),
    );
    watches_the_directory(&mut lsp);
    lsp.settle();
    assert_eq!(lsp.latest[&init], Vec::<Value>::new());
    lsp.stop(true);
}

#[test]
fn lsp_watches_the_directory_of_a_name_a_save_drops() {
    let p = Project::new("lsp_gone_name_watch");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"pkg\"\n\n[tool.heki.lint]\nextend-select = [\"IMP107\"]\n",
    )
    .write("pkg/__init__.py", "data = [1]\n");
    assert_eq!(p.heki(&["snapshot", "--write"]).0, 0);
    let init = uri(&p.dir.join("pkg/__init__.py"));
    let mut lsp = watching_server(&p);
    lsp.open(&init, "data = [1]\n");
    lsp.settle();
    assert_eq!(lsp.latest[&init], Vec::<Value>::new());
    // No watch told the server of this directory: the save looks for it.
    p.write("pkg/data/words.csv", "")
        .write("pkg/__init__.py", "");
    lsp.notify(
        "textDocument/didSave",
        json!({"textDocument": {"uri": init}, "text": ""}),
    );
    watches_the_directory(&mut lsp);
    let heuristic = |d: &[Value]| {
        (d.iter()).any(|d| d["code"] == "IMP107" && d["data"]["certainty"] == "heuristic")
    };
    lsp.settle();
    assert!(heuristic(&lsp.latest[&init]), "{:#?}", lsp.latest[&init]);
    let words = uri(&p.dir.join("pkg/data/words.csv"));
    std::fs::remove_file(p.dir.join("pkg/data/words.csv")).unwrap();
    changed_on_disk(&mut lsp, &words, 3);
    lsp.diagnostics(&init, |d| !d.is_empty() && !heuristic(d));
    lsp.stop(true);
}

#[test]
fn lsp_watches_the_included_files_wherever_they_are() {
    let p = Project::new("lsp_included_watch");
    let text = "class Model:\n    def __init__(self) -> None:\n        self.fields: list[int] = []\n\n\ndef ok_write(m: Model) -> None:\n    m.fields = [1]\n\n\ndef bad_write(m: Model) -> None:\n    m.fields = [2]\n";
    p.write("ws/pkg/__init__.py", "")
        .write("ws/pkg/m.py", text)
        .write(
            "ws/heki.toml",
            "include = [\"../policy/contracts.toml\", \"team.rules\"]\n",
        )
        .write("policy/contracts.toml", "")
        .write("ws/team.rules", "");
    let root = p.dir.join("ws");
    let a = uri(&root.join("pkg/m.py"));
    let policy = uri(&p.dir.join("policy/contracts.toml"));
    let team = uri(&root.join("team.rules"));
    let mut lsp = Lsp::start(&root, &["server", "--stdio"]);
    lsp.request(
        "initialize",
        json!({
            "processId": null,
            "rootUri": uri(&root),
            "capabilities": {"workspace": {"didChangeWatchedFiles": {"dynamicRegistration": true}}},
        }),
    );
    lsp.notify("initialized", json!({}));
    let registration = lsp.wait("the registration of the included files", |m| {
        m["method"] == "client/registerCapability"
            && m["params"]["registrations"][0]["id"] == "heki-loaded-files"
    });
    let globs: Vec<String> =
        registration["params"]["registrations"][0]["registerOptions"]["watchers"]
            .as_array()
            .unwrap()
            .iter()
            .map(|w| w["globPattern"].as_str().unwrap().to_owned())
            .collect();
    assert!(
        globs.iter().any(|g| g.ends_with("/policy/contracts.toml")),
        "{globs:?}"
    );
    assert!(
        globs.iter().any(|g| g.ends_with("/ws/team.rules")),
        "{globs:?}"
    );
    assert!(globs.iter().all(|g| !g.contains("..")), "{globs:?}");
    lsp.open(&a, text);
    lsp.settle();
    assert_eq!(lsp.latest[&a], Vec::<Value>::new());
    let changed = |uri: &str| json!({"changes": [{"uri": uri, "type": 2}]});
    p.write(
        "ws/team.rules",
        "[groups]\nwriters = [\"pkg.m.ok_write\"]\n",
    );
    lsp.notify("workspace/didChangeWatchedFiles", changed(&team));
    p.write(
        "policy/contracts.toml",
        "[[write-owners]]\nname = \"w\"\ntargets = [\"pkg.m.Model.fields\"]\nallowed-writers = [\"@writers\"]\n",
    );
    lsp.notify("workspace/didChangeWatchedFiles", changed(&policy));
    assert_eq!(
        codes(&lsp.diagnostics(&a, |d| !d.is_empty())),
        vec!["MUT201"]
    );
    p.write(
        "ws/team.rules",
        "[groups]\nwriters = [\"pkg.m.ok_write\", \"pkg.m.bad_write\"]\n",
    );
    lsp.notify("workspace/didChangeWatchedFiles", changed(&team));
    lsp.diagnostics(&a, <[Value]>::is_empty);
    lsp.stop(true);
}

#[test]
fn lsp_a_file_of_nested_workspace_folders_shows_the_inner_folders_diagnostics() {
    let p = Project::new("lsp_folders");
    let handler = "from util import helper\n\n\nasync def handler():\n    helper()\n";
    // The outer project resolves `util` from the inner folder's module; the inner folder is a
    // project of its own (its configuration file), where `util` is no module.
    p.write("util.py", UTIL)
        .write("inner/heki.toml", "")
        .write("inner/m.py", handler);
    let inner = p.dir.join("inner");
    let m = uri(&inner.join("m.py"));
    let mut lsp = Lsp::start(&p.dir, &["server", "--stdio"]);
    lsp.request(
        "initialize",
        json!({
            "processId": null,
            "workspaceFolders": [
                {"uri": uri(&p.dir), "name": "outer"},
                {"uri": uri(&inner), "name": "inner"},
                {"uri": uri(&p.dir), "name": "outer again"},
            ],
            "capabilities": {},
        }),
    );
    lsp.notify("initialized", json!({}));
    lsp.ready();
    lsp.open(&m, handler);
    lsp.diagnostics(&m, <[Value]>::is_empty);
    // The helper starts blocking: the outer project re-analyzes the inner file, which still
    // shows what the inner project finds.
    let blocking = "import time\n\n\ndef helper():\n    time.sleep(1)\n";
    p.write("util.py", blocking);
    lsp.notify(
        "workspace/didChangeWatchedFiles",
        json!({"changes": [{"uri": uri(&p.dir.join("util.py")), "type": 2}]}),
    );
    let stats = lsp.settle();
    assert_eq!(stats["dependent_reanalyses"], 1, "{stats}");
    assert_eq!(lsp.latest[&m], Vec::<Value>::new(), "{stats}");
    let check = |dir: &Path| {
        let out = Command::new(common::heki_exe())
            .args(["check", "--output-format", "concise"])
            .current_dir(dir)
            .output()
            .unwrap();
        let text = |b: Vec<u8>| String::from_utf8(b).unwrap();
        (out.status.code(), text(out.stdout), text(out.stderr))
    };
    let (code, out, err) = check(&p.dir);
    assert!(code == Some(1) && out.contains("EFF101"), "{out}{err}");
    let (code, out, err) = check(&inner);
    assert!(code == Some(0) && !out.contains("EFF101"), "{out}{err}");
    lsp.stop(true);
}

#[test]
fn lsp_reloads_when_a_broken_baseline_is_repaired() {
    let p = Project::new("lsp_broken_baseline");
    let text = "import time\n\n\nasync def h():\n    time.sleep(1)\n";
    let broken = "version = [\n";
    // Its one entry is another function's: the call in `h` is reported.
    let repaired = "version = 2\n\n[[entries]]\npath = \"a.py\"\nqualname = \"other\"\nrule_code = \"EFF101\"\ntarget = \"time.sleep\"\ncount = 1\n";
    p.write("a.py", text)
        .write("heki.toml", "baseline = \"b.toml\"\n")
        .write("b.toml", broken);
    assert_eq!(p.check(&[]).0, 2);
    let a = uri(&p.dir.join("a.py"));
    let changed = json!({"changes": [{"uri": uri(&p.dir.join("b.toml")), "type": 2}]});
    // The first load fails on the baseline: no workspace was ever loaded to name it.
    let mut lsp = Lsp::start(&p.dir, &["server", "--stdio"]);
    lsp.request(
        "initialize",
        json!({
            "processId": null,
            "rootUri": uri(&p.dir),
            "capabilities": {"workspace": {"didChangeWatchedFiles": {"dynamicRegistration": true}}},
        }),
    );
    lsp.notify("initialized", json!({}));
    assert_eq!(lsp.log("invalid baseline")["params"]["type"], 2);
    lsp.open(&a, text);
    assert_eq!(lsp.settle()["ready"], false);
    p.write("b.toml", repaired);
    lsp.notify("workspace/didChangeWatchedFiles", changed.clone());
    assert_eq!(
        codes(&lsp.diagnostics(&a, |d| !d.is_empty())),
        vec!["EFF101"]
    );
    // A loaded workspace that fails on its baseline later recovers the same way.
    p.write("b.toml", broken);
    lsp.notify("workspace/didChangeWatchedFiles", changed.clone());
    assert_eq!(lsp.settle()["ready"], false);
    assert_eq!(lsp.latest[&a], Vec::<Value>::new());
    p.write("b.toml", repaired);
    lsp.notify("workspace/didChangeWatchedFiles", changed);
    assert_eq!(
        codes(&lsp.diagnostics(&a, |d| !d.is_empty())),
        vec!["EFF101"]
    );
    lsp.stop(true);
}

#[test]
fn lsp_reloads_when_a_save_finds_the_module_layout_switched() {
    // A client that watches no files: `src/__init__.py` appears without a notification, and the
    // next save reloads the workspace, as `heki check` would see the project.
    let p = Project::new("lsp_layout_on_save");
    let caller = "from pkg.util import helper\n\n\nasync def handler():\n    helper()\n";
    p.write("src/pkg/__init__.py", "")
        .write(
            "src/pkg/util.py",
            "import time\n\n\ndef helper():\n    time.sleep(1)\n",
        )
        .write("caller.py", caller);
    let a = uri(&p.dir.join("caller.py"));
    let mut lsp = ready_server(&p, json!({}));
    lsp.open(&a, caller);
    assert_eq!(
        codes(&lsp.diagnostics(&a, |d| !d.is_empty())),
        vec!["EFF101"]
    );
    // `src` becomes a package: its modules are `src.pkg.*`, and `pkg.util` names nothing.
    p.write("src/__init__.py", "");
    lsp.notify("textDocument/didSave", json!({"textDocument": {"uri": a}}));
    lsp.diagnostics(&a, <[Value]>::is_empty);
    assert_eq!(p.check(&["--output-format", "concise"]).1, "");
    lsp.stop(true);
}

#[test]
fn lsp_follows_imports_by_the_own_name_of_a_root_that_is_a_package() {
    let p = Project::new("lsp_root_package_own_name");
    let own = p.dir.file_name().unwrap().to_str().unwrap();
    let caller = format!("from {own}.base import g\n\n\ndef f():\n    return g\n");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nextend-select = [\"IMP101\"]\n",
    )
    .write("__init__.py", "")
    .write("caller.py", &caller);
    let a = uri(&p.dir.join("caller.py"));
    let mut lsp = ready_server(&p, json!({}));
    lsp.open(&a, &caller);
    lsp.diagnostics(&a, <[Value]>::is_empty);
    let mut saved = |shown: fn(&[Value]) -> bool| {
        lsp.notify("textDocument/didSave", json!({"textDocument": {"uri": a}}));
        let diagnostics = lsp.diagnostics(&a, shown);
        let (_, stdout, _) = p.check(&["--output-format", "concise"]);
        assert_eq!(
            stdout.contains("caller.py:1:") && stdout.contains(": IMP101 "),
            !diagnostics.is_empty(),
            "{stdout}"
        );
    };
    // The module the import names appears, then the package marker of the root goes away.
    p.write(
        "base.py",
        "from .caller import f\n\n\ndef g():\n    return f\n",
    );
    saved(|d| !d.is_empty());
    std::fs::remove_file(p.dir.join("__init__.py")).unwrap();
    saved(<[Value]>::is_empty);
    lsp.stop(true);
}

/// A heuristic report of the default rule `EFF101`: the wait may be zero.
const API_MAYBE_BLOCKING: &str =
    "import time\n\n\nasync def handler(delay):\n    time.sleep(delay)\n";

#[test]
fn the_server_runs_the_heuristic_rules_as_the_command_line_and_the_configuration_say() {
    let p = Project::new("lsp_heuristic");
    p.write("pkg/__init__.py", "")
        .write("pkg/api.py", API_MAYBE_BLOCKING);
    let api = uri(&p.dir.join("pkg/api.py"));
    let published = |args: &[&str]| {
        let mut lsp = Lsp::start(&p.dir, args);
        lsp.request(
            "initialize",
            json!({"processId": null, "rootUri": uri(&p.dir), "capabilities": {}}),
        );
        lsp.notify("initialized", json!({}));
        lsp.notify(
            "textDocument/didOpen",
            json!({"textDocument": {"uri": api, "languageId": "python", "version": 1, "text": API_MAYBE_BLOCKING}}),
        );
        lsp.settle();
        let codes = codes(&lsp.latest.get(&api).cloned().unwrap_or_default());
        lsp.stop(true);
        codes
    };
    // `Lsp::start` passes `--heuristic`; `--no-heuristic` after it wins: the exact rule then
    // withholds its heuristic report.
    assert_eq!(published(&["server"]), ["EFF101"]);
    assert_eq!(
        published(&["server", "--no-heuristic"]),
        Vec::<String>::new()
    );
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nheuristic = true\n",
    );
    assert_eq!(
        published(&["server", "--no-heuristic"]),
        Vec::<String>::new()
    );
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nextend-select = [\"EFF101\"]\n",
    );
    assert_eq!(published(&["server", "--no-heuristic"]), ["EFF101"]);
}

/// Work in flight does not keep a server whose client went away. The index load waits on a
/// FIFO named `.hekiignore` that the test opens for writing and never writes, and a document
/// opened meanwhile waits for the state the load holds, and the protocol loop with it.
#[cfg(unix)]
#[test]
fn lsp_server_ends_with_its_input_while_an_analysis_runs() {
    let p = Project::new("lsp_input_end_in_flight");
    p.write("a.py", UTIL);
    let fifo = p.dir.join(".hekiignore");
    let made = std::process::Command::new("mkfifo").arg(&fifo).status();
    assert!(made.unwrap().success());
    let mut lsp = Lsp::start(&p.dir, &["server", "--stdio"]);
    lsp.request(
        "initialize",
        json!({"processId": null, "rootUri": uri(&p.dir), "capabilities": {}}),
    );
    lsp.notify("initialized", json!({}));
    // Opening a FIFO for writing returns once a reader has opened it: the walk of the
    // workspace, which then waits for its first line.
    let (opened, writer) = std::sync::mpsc::channel();
    std::thread::spawn(move || opened.send(std::fs::File::options().write(true).open(fifo)));
    let _writer = writer.recv_timeout(common::HANG).unwrap().unwrap();
    lsp.open(&uri(&p.dir.join("a.py")), UTIL);
    assert_eq!(lsp.hang_up().code(), Some(1));
}

#[test]
fn lsp_reloads_when_an_included_file_is_named_through_a_parent_component() {
    let p = Project::new("lsp_included_dotdot");
    let text = "class Model:\n    def __init__(self) -> None:\n        self.fields: list[int] = []\n\n\ndef bad_write(m: Model) -> None:\n    m.fields = [2]\n";
    p.write("pkg/__init__.py", "")
        .write("pkg/m.py", text)
        .write(
            "heki.toml",
            "include = [\"contracts/../contracts/w.toml\"]\n",
        )
        .write("contracts/w.toml", "");
    let a = uri(&p.dir.join("pkg/m.py"));
    let included = uri(&p.dir.join("contracts/w.toml"));
    let mut lsp = ready_server(
        &p,
        json!({"workspace": {"didChangeWatchedFiles": {"dynamicRegistration": true}}}),
    );
    lsp.open(&a, text);
    lsp.settle();
    assert_eq!(lsp.latest[&a], Vec::<Value>::new());
    p.write(
        "contracts/w.toml",
        "[[write-owners]]\nname = \"w\"\ntargets = [\"pkg.m.Model.fields\"]\nallowed-writers = [\"pkg.m.ok_write\"]\n",
    );
    lsp.notify(
        "workspace/didChangeWatchedFiles",
        json!({"changes": [{"uri": included, "type": 2}]}),
    );
    assert_eq!(
        codes(&lsp.diagnostics(&a, |d| !d.is_empty())),
        vec!["MUT201"]
    );
    lsp.stop(true);
}

/// The `config` initialization option names the configuration file of every folder, as
/// `heki check --config` does: a file the folder's own discovery never finds.
#[test]
fn lsp_takes_the_configuration_file_the_config_option_names() {
    let text = "class Model:\n    def __init__(self) -> None:\n        self.fields: list[int] = []\n\n\ndef bad_write(m: Model) -> None:\n    m.fields = [2]\n";
    let config = "extend-exclude = [\"pkg/skipped.py\"]\n\n[[write-owners]]\nname = \"w\"\ntargets = [\"pkg.m.Model.fields\"]\nallowed-writers = [\"pkg.m.ok_write\"]\n";
    let p = Project::new("lsp_config_option");
    p.write("pkg/__init__.py", "")
        .write("pkg/m.py", text)
        .write(
            "pkg/skipped.py",
            "import time\n\n\nasync def h():\n    time.sleep(1)\n",
        )
        .write("scripts/heki.toml", config);
    let (m, skipped) = (
        uri(&p.dir.join("pkg/m.py")),
        uri(&p.dir.join("pkg/skipped.py")),
    );
    let start = |options: Value| {
        let mut lsp = Lsp::start(&p.dir, &["server", "--stdio"]);
        lsp.request(
            "initialize",
            json!({"processId": null, "rootUri": uri(&p.dir), "capabilities": {}, "initializationOptions": options}),
        );
        lsp.notify("initialized", json!({}));
        lsp.ready();
        lsp.open(&m, text);
        lsp.open(
            &skipped,
            "import time\n\n\nasync def h():\n    time.sleep(1)\n",
        );
        lsp.settle();
        lsp
    };
    let mut lsp = start(json!({"config": "scripts/heki.toml"}));
    assert_eq!(
        codes(&lsp.diagnostics(&m, |d| !d.is_empty())),
        vec!["MUT201"]
    );
    assert_eq!(lsp.latest[&skipped], Vec::<Value>::new());
    lsp.stop(true);
    let lsp = start(json!({}));
    assert_eq!(lsp.latest[&m], Vec::<Value>::new());
    assert_eq!(codes(&lsp.latest[&skipped]), vec!["EFF101"]);
    lsp.stop(true);
}

/// An `import-boundaries` contract whose walks stop at their budget before every importer is
/// judged is logged as a warning when the folder loads, as `heki check` warns about it.
#[test]
fn lsp_logs_an_import_contract_whose_walks_stop_early() {
    let p = Project::new("lsp_reach_budget");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[[tool.heki.import-boundaries]]\nname = \"no-json\"\nimporters = [\"c.*\"]\nforbid-imports = [\"json\"]\nreach = \"all\"\n",
    );
    p.write("c/__init__.py", "");
    let modules = 400;
    for i in 0..modules {
        let next = if i + 1 < modules {
            format!("import c.m{}\n", i + 1)
        } else {
            "import json\n".to_owned()
        };
        p.write(&format!("c/m{i}.py"), &next);
    }
    let mut lsp = Lsp::start(&p.dir, &["lsp"]);
    lsp.request(
        "initialize",
        json!({"processId": null, "rootUri": uri(&p.dir), "capabilities": {}}),
    );
    lsp.notify("initialized", json!({}));
    let log = lsp.log("heki: the `import-boundaries` contract `no-json` judged");
    assert_eq!(log["params"]["type"], 2, "{log}");
    lsp.stop(true);
}

/// A module name of files of several source roots is logged as `heki check` warns about it: when
/// the folder loads, and when a file that shares one appears.
#[test]
fn lsp_logs_a_module_name_of_two_source_roots() {
    let p = Project::new("lsp_shared_names");
    p.write("heki.toml", "src = [\"a\", \"b\"]\n")
        .write("a/work.py", "")
        .write("b/work.py", "")
        .write("a/conf.py", "");
    let mut lsp = ready_server(&p, json!({}));
    let log = lsp.log("heki: 1 module name(s) belong to files of several source roots: `work` is a/work.py and b/work.py");
    assert_eq!(log["params"]["type"], 2, "{log}");
    p.write("b/conf.py", "");
    lsp.notify(
        "workspace/didChangeWatchedFiles",
        json!({"changes": [{"uri": uri(&p.dir.join("b/conf.py")), "type": 1}]}),
    );
    lsp.log("heki: 2 module name(s) belong to files of several source roots: `conf` is a/conf.py and b/conf.py");
    lsp.stop(true);
}

/// A contract entry that matches nothing is logged as a warning when the folder loads, in the
/// text `heki check` warns with. An entry that matches gets no log: a configuration edit that
/// makes the first entry match logs only the one that still matches nothing. A group no
/// contract uses is logged too.
#[test]
fn lsp_logs_a_contract_entry_that_matches_nothing() {
    let config = |callers: &str| {
        format!(
            "[project]\nname = \"t\"\n\n[tool.heki.groups]\nspare = [\"pkg.m.a\"]\n\n[[tool.heki.call-owners]]\nname = \"w\"\ntargets = [\"pkg.m.a\"]\nallowed-callers = [{callers}]\n"
        )
    };
    let p = Project::new("lsp_unmatched_entry");
    p.write("pyproject.toml", &config("\"pkg.m.gone\", \"pkg.m.a\""));
    p.write("pkg/__init__.py", "");
    p.write("pkg/m.py", "def a() -> int:\n    return 1\n");
    let mut lsp = ready_server(
        &p,
        json!({"workspace": {"didChangeWatchedFiles": {"dynamicRegistration": true}}}),
    );
    let log = lsp.log("`allowed-callers` entry `pkg.m.gone` of call-owners `w`");
    assert_eq!(log["params"]["type"], 2, "{log}");
    let message = log["params"]["message"].as_str().unwrap();
    assert!(
        message.contains("from pyproject.toml:10") && message.ends_with("in the analyzed files"),
        "{message}"
    );
    lsp.log("the group `spare` (pyproject.toml:5) is used by no contract");
    lsp.settle();
    lsp.request("heki/stats", Value::Null);
    let others: Vec<_> = (lsp.backlog.iter())
        .filter(|m| {
            m["params"]["message"]
                .as_str()
                .is_some_and(|t| t.contains("names no function"))
        })
        .collect();
    assert!(
        others.is_empty(),
        "the matching entry is logged: {others:#?}"
    );
    // The first entry now names a function that exists, the second one does not.
    p.write("pyproject.toml", &config("\"pkg.m.a\", \"pkg.m.other\""));
    lsp.notify(
        "workspace/didChangeWatchedFiles",
        json!({"changes": [{"uri": uri(&p.dir.join("pyproject.toml")), "type": 2}]}),
    );
    lsp.log("`allowed-callers` entry `pkg.m.other` of call-owners `w`");
    lsp.settle();
    lsp.request("heki/stats", Value::Null);
    let gone: Vec<_> = (lsp.backlog.iter())
        .filter(|m| {
            m["params"]["message"]
                .as_str()
                .is_some_and(|t| t.contains("pkg.m.gone"))
        })
        .collect();
    assert!(gone.is_empty(), "{gone:#?}");
    lsp.stop(true);
}

/// A second configuration of the root, which heki does not read, is logged as a warning, as
/// `heki check` prints it, when the folder loads and when the file appears.
#[test]
fn lsp_logs_a_configuration_it_does_not_read() {
    let p = Project::new("lsp_two_configurations");
    p.write("heki.toml", "").write("m.py", "x = 1\n");
    let mut lsp = ready_server(
        &p,
        json!({"workspace": {"didChangeWatchedFiles": {"dynamicRegistration": true}}}),
    );
    lsp.settle();
    p.write("pyproject.toml", "[tool.heki.lint]\nselect = []\n");
    lsp.notify(
        "workspace/didChangeWatchedFiles",
        json!({"changes": [{"uri": uri(&p.dir.join("pyproject.toml")), "type": 1}]}),
    );
    let log = lsp.log("heki reads `heki.toml` and not the `[tool.heki]` table of `pyproject.toml`");
    assert_eq!(log["params"]["type"], 2, "{log}");
    lsp.stop(true);
}

/// A file the configuration includes is read, however its path is written: only the other one is
/// logged.
#[test]
fn lsp_logs_no_included_file_as_unread() {
    let p = Project::new("lsp_included_configuration");
    p.write("app/m.py", "x = 1\n")
        .write("heki.toml", "include = [\"app/../.heki.toml\"]\n")
        .write(".heki.toml", "")
        .write("pyproject.toml", "[tool.heki.lint]\nselect = []\n");
    let mut lsp = ready_server(&p, json!({}));
    let log = lsp.log("heki reads `heki.toml` and not");
    let text = log["params"]["message"].as_str().unwrap();
    assert!(!text.contains("`.heki.toml`"), "{text}");
    lsp.stop(true);
}

/// `lint.unmatched-contract-entries = "error"` logs the entry as an error, as `heki check`
/// reports it.
#[test]
fn lsp_logs_an_unmatched_entry_as_an_error_when_the_setting_says_error() {
    let p = Project::new("lsp_unmatched_error");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nunmatched-contract-entries = \"error\"\n\n[[tool.heki.call-owners]]\nname = \"w\"\ntargets = [\"pkg.m.a\"]\nallowed-callers = [\"pkg.m.gone\"]\n",
    );
    p.write("pkg/__init__.py", "");
    p.write("pkg/m.py", "def a() -> int:\n    return 1\n");
    let mut lsp = ready_server(&p, json!({}));
    let log = lsp.log("`allowed-callers` entry `pkg.m.gone` of call-owners `w`");
    assert_eq!(log["params"]["type"], 1, "{log}");
    lsp.stop(true);
}

/// `lint.unmatched-contract-entries = "ignore"` keeps the server from logging entries that match
/// nothing, as it keeps `heki check` from warning about them.
#[test]
fn lsp_does_not_log_unmatched_entries_when_the_setting_ignores_them() {
    let p = Project::new("lsp_unmatched_ignored");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nunmatched-contract-entries = \"ignore\"\n\n[[tool.heki.call-owners]]\nname = \"w\"\ntargets = [\"pkg.m.a\"]\nallowed-callers = [\"pkg.m.gone\"]\n",
    );
    p.write("pkg/__init__.py", "");
    p.write("pkg/m.py", "def a() -> int:\n    return 1\n");
    let mut lsp = ready_server(&p, json!({}));
    lsp.log("heki: indexed 2 file(s)");
    lsp.settle();
    lsp.request("heki/stats", Value::Null);
    let logged: Vec<_> = (lsp.backlog.iter())
        .filter(|m| {
            m["params"]["message"]
                .as_str()
                .is_some_and(|t| t.contains("names no function"))
        })
        .collect();
    assert!(logged.is_empty(), "{logged:#?}");
    lsp.stop(true);
}

/// A folder below the project's root is a run over part of the project: `heki check` judges
/// no entry there by default, and the server logs none.
#[test]
fn lsp_does_not_log_unmatched_entries_for_a_folder_below_the_project_root() {
    let p = Project::new("lsp_unmatched_subfolder");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[[tool.heki.call-owners]]\nname = \"w\"\ntargets = [\"pkg.m.a\"]\nallowed-callers = [\"pkg.m.gone\"]\n",
    );
    p.write("pkg/__init__.py", "");
    p.write("pkg/m.py", "def a() -> int:\n    return 1\n");
    let below = p.dir.join("pkg");
    let mut lsp = Lsp::start(&below, &["server", "--stdio"]);
    lsp.request(
        "initialize",
        json!({"processId": null, "rootUri": uri(&below), "capabilities": {}}),
    );
    lsp.notify("initialized", json!({}));
    lsp.log("heki: indexed 2 file(s)");
    lsp.settle();
    lsp.request("heki/stats", Value::Null);
    let logged: Vec<_> = (lsp.backlog.iter())
        .filter(|m| {
            m["params"]["message"]
                .as_str()
                .is_some_and(|t| t.contains("names no function"))
        })
        .collect();
    assert!(logged.is_empty(), "{logged:#?}");
    lsp.stop(true);
}

/// The editor's `python` option is taken for a project that reads library types, and the
/// problems of the environment are logged as `heki check` warns about them.
#[test]
fn lsp_logs_the_python_environment_of_a_project_that_reads_library_types() {
    let unset = [("VIRTUAL_ENV", ""), ("CONDA_PREFIX", "")];
    let p = Project::new("lsp_env_missing");
    p.write("heki.toml", "[library-types]\ndiscover-python = true\n")
        .write("a.py", UTIL);
    let mut lsp = Lsp::start_with_env(&p.dir, &["lsp"], &unset);
    lsp.request(
        "initialize",
        json!({"processId": null, "rootUri": uri(&p.dir), "capabilities": {}}),
    );
    lsp.notify("initialized", json!({}));
    let log = lsp.log("no Python environment found for library types");
    assert_eq!(log["params"]["type"], 2);
    lsp.stop(true);
    let gone = p.dir.join("gone").join("bin").join("python");
    let mut lsp = Lsp::start_with_env(&p.dir, &["lsp"], &unset);
    lsp.request(
        "initialize",
        json!({
            "processId": null,
            "rootUri": uri(&p.dir),
            "capabilities": {},
            "initializationOptions": {"python": gone},
        }),
    );
    lsp.notify("initialized", json!({}));
    let log = lsp.log("no such file or directory");
    let message = log["params"]["message"].as_str().unwrap();
    assert!(
        message.contains("the Python environment of `[tool.heki.library-types]`"),
        "{message}"
    );
    lsp.stop(true);
}

/// Saving a caller while its callee's edit is still waiting for its debounce delay flushes
/// the callee's summary into the index first, so the caller's diagnostics do not stay stale.
#[test]
fn lsp_save_flushes_debouncing_callee_edit_before_analyzing_caller() {
    let low_clean = "def fetch(url):\n    return url\n";
    let mid_blocking = "import requests\n\n\ndef helper(url):\n    return requests.get(url)\n";
    let mid_clean = "from pkg.low import fetch\n\n\ndef helper(url):\n    return fetch(url)\n";
    let top_v1 =
        "from pkg.mid import helper\n\n\nasync def handler(url):\n    return helper(url)\n";
    let top_v2 = "from pkg.mid import helper\n\n\nasync def handler(url):\n    # saved\n    return helper(url)\n";

    let p = Project::new("lsp_debounce_callee_clear");
    p.write("pkg/__init__.py", "")
        .write("pkg/low.py", low_clean)
        .write("pkg/mid.py", mid_blocking)
        .write("pkg/top.py", top_v1);
    let mid = uri(&p.dir.join("pkg/mid.py"));
    let top = uri(&p.dir.join("pkg/top.py"));
    let mut lsp = ready_server(&p, json!({}));

    lsp.open(&mid, mid_blocking);
    lsp.open(&top, top_v1);
    lsp.change(&top, 2, top_v2);
    p.write("pkg/top.py", top_v2);
    lsp.notify(
        "textDocument/didSave",
        json!({"textDocument": {"uri": top}, "text": top_v2}),
    );
    lsp.settle();
    assert_eq!(codes(&lsp.latest[&top]), ["EFF101"]);

    // Edit `mid.py` in memory only (not written to disk or saved), then save `top.py`
    // immediately without scheduling a competing debounce timer on `top.py`.
    lsp.change(&mid, 2, mid_clean);
    lsp.notify(
        "textDocument/didSave",
        json!({"textDocument": {"uri": top}, "text": top_v2}),
    );
    lsp.settle();
    assert_eq!(lsp.latest[&top], Vec::<Value>::new());
    assert_eq!(lsp.latest[&mid], Vec::<Value>::new());

    p.write("pkg/mid.py", mid_clean);
    let (code, stdout, stderr) = p.check(&[]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    lsp.stop(true);
}

/// Saving a caller while a transitive callee two hops away is still debouncing refreshes the
/// intermediate module and clears the caller's stale EFF101.
#[test]
fn lsp_save_flushes_debouncing_two_hop_callee_before_analyzing_caller() {
    let low_blocking = "import requests\n\n\ndef fetch(url):\n    return requests.get(url)\n";
    let low_clean = "def fetch(url):\n    return url\n";
    let mid_text = "from pkg.low import fetch\n\n\ndef helper(url):\n    return fetch(url)\n";
    let top_text =
        "from pkg.mid import helper\n\n\nasync def handler(url):\n    return helper(url)\n";

    let p = Project::new("lsp_debounce_two_hop");
    p.write("pkg/__init__.py", "")
        .write("pkg/low.py", low_blocking)
        .write("pkg/mid.py", mid_text)
        .write("pkg/top.py", top_text);
    let low = uri(&p.dir.join("pkg/low.py"));
    let top = uri(&p.dir.join("pkg/top.py"));
    let mut lsp = ready_server(&p, json!({}));

    lsp.open(&low, low_blocking);
    lsp.open(&top, top_text);
    lsp.settle();
    assert_eq!(codes(&lsp.latest[&top]), ["EFF101"]);

    // Edit `low.py` in memory only, leaving `mid.py` untouched, then save `top.py`
    // immediately without scheduling a debounce timer on `top.py`.
    lsp.change(&low, 2, low_clean);
    lsp.notify(
        "textDocument/didSave",
        json!({"textDocument": {"uri": top}, "text": top_text}),
    );
    lsp.settle();
    assert_eq!(lsp.latest[&top], Vec::<Value>::new());
    assert_eq!(lsp.latest[&low], Vec::<Value>::new());

    p.write("pkg/low.py", low_clean);
    let (code, stdout, stderr) = p.check(&[]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    lsp.stop(true);
}

/// Saving a caller while a callee's debouncing edit introduces a blocking call publishes
/// EFF101 on the caller without waiting for the callee to be saved.
#[test]
fn lsp_save_flushes_debouncing_callee_that_starts_blocking() {
    let low_clean = "def fetch(url):\n    return url\n";
    let mid_clean = "from pkg.low import fetch\n\n\ndef helper(url):\n    return fetch(url)\n";
    let mid_blocking = "import requests\n\n\ndef helper(url):\n    return requests.get(url)\n";
    let top_text =
        "from pkg.mid import helper\n\n\nasync def handler(url):\n    return helper(url)\n";

    let p = Project::new("lsp_debounce_callee_blocks");
    p.write("pkg/__init__.py", "")
        .write("pkg/low.py", low_clean)
        .write("pkg/mid.py", mid_clean)
        .write("pkg/top.py", top_text);
    let mid = uri(&p.dir.join("pkg/mid.py"));
    let top = uri(&p.dir.join("pkg/top.py"));
    let mut lsp = ready_server(&p, json!({}));

    lsp.open(&mid, mid_clean);
    lsp.open(&top, top_text);
    lsp.settle();
    assert_eq!(lsp.latest[&top], Vec::<Value>::new());

    // Introduce a blocking call in `mid.py` in memory only, then save `top.py` immediately
    // without scheduling a debounce timer on `top.py`.
    lsp.change(&mid, 2, mid_blocking);
    lsp.notify(
        "textDocument/didSave",
        json!({"textDocument": {"uri": top}, "text": top_text}),
    );
    lsp.settle();
    assert_eq!(codes(&lsp.latest[&top]), ["EFF101"]);

    p.write("pkg/mid.py", mid_blocking);
    let (code, stdout, stderr) = p.check(&[]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    assert!(stdout.contains("EFF101"), "{stdout}");
    lsp.stop(true);
}

/// A save only flushes debouncing edits received before it: a later `didOpen` of a new helper
/// followed by a `didChange` of its caller is not pulled ahead of the `didOpen` by earlier
/// saves still waiting for their analysis turn.
#[test]
fn lsp_save_does_not_flush_edits_received_after_it() {
    let caller_initial = "async def handler():\n    return 1\n";
    let caller_updated = "from pkg.helper import wait\n\n\nasync def handler():\n    wait()\n";
    let helper_blocking = "import time\n\n\ndef wait():\n    time.sleep(1)\n";

    let p = Project::new("lsp_debounce_message_order");
    p.write("pkg/__init__.py", "")
        .write("pkg/unrelated.py", "x = 0\n")
        .write("pkg/caller.py", caller_initial);
    let unrelated = uri(&p.dir.join("pkg/unrelated.py"));
    let caller = uri(&p.dir.join("pkg/caller.py"));
    let helper = uri_in(&p.dir, "pkg/helper.py");
    let mut lsp = ready_server(&p, json!({}));

    lsp.open(&unrelated, "x = 0\n");
    lsp.open(&caller, caller_initial);
    lsp.settle();
    assert_eq!(lsp.latest[&caller], Vec::<Value>::new());

    // Queue saves ahead of the new helper and caller edit so earlier saves are still waiting
    // for the analysis turn when `didOpen(helper)` and `didChange(caller)` arrive.
    let pubs_before = lsp.publications.len();
    for i in 1..=24 {
        lsp.notify(
            "textDocument/didSave",
            json!({"textDocument": {"uri": unrelated}, "text": format!("x = {i}\n")}),
        );
    }
    lsp.open(&helper, helper_blocking);
    lsp.change(&caller, 2, caller_updated);

    lsp.settle();
    let recent = &lsp.publications[pubs_before..];
    let caller_positions: Vec<usize> = recent
        .iter()
        .enumerate()
        .filter_map(|(i, u)| (u == &caller).then_some(i))
        .collect();
    let helper_pos = recent
        .iter()
        .position(|u| u == &helper)
        .expect("helper published");
    assert_eq!(caller_positions.len(), 1, "publications: {recent:?}");
    assert!(
        caller_positions[0] > helper_pos,
        "caller flushed before helper opened: {recent:?}"
    );
    assert_eq!(codes(&lsp.latest[&caller]), ["EFF101"]);
    lsp.stop(true);
}

/// If a callee's pre-save debouncing edit is superseded by a newer `didChange` before the
/// caller's save gets its turn, the newer debounced analysis flushes pending dependents so
/// the caller does not keep a stale EFF101.
#[test]
fn lsp_save_flushes_debouncing_callee_superseded_by_later_edit() {
    let low_clean = "def fetch(url):\n    return url\n";
    let mid_blocking = "import requests\n\n\ndef helper(url):\n    return requests.get(url)\n";
    let mid_clean = "from pkg.low import fetch\n\n\ndef helper(url):\n    return fetch(url)\n";
    let mid_commented = format!("# note\n{mid_clean}");
    let top_text =
        "from pkg.mid import helper\n\n\nasync def handler(url):\n    return helper(url)\n";

    let p = Project::new("lsp_debounce_superseded_callee");
    p.write("pkg/__init__.py", "")
        .write("pkg/unrelated.py", "x = 0\n")
        .write("pkg/low.py", low_clean)
        .write("pkg/mid.py", mid_blocking)
        .write("pkg/top.py", top_text);
    let unrelated = uri(&p.dir.join("pkg/unrelated.py"));
    let mid = uri(&p.dir.join("pkg/mid.py"));
    let top = uri(&p.dir.join("pkg/top.py"));
    let mut lsp = ready_server(&p, json!({}));

    lsp.open(&unrelated, "x = 0\n");
    lsp.open(&mid, mid_blocking);
    lsp.open(&top, top_text);
    lsp.settle();
    assert_eq!(codes(&lsp.latest[&top]), ["EFF101"]);

    // Hold the analysis turn with earlier saves so `didChange(mid v2) -> didSave(top) ->
    // didChange(mid v3)` all arrive before `didSave(top)` runs.
    for i in 1..=24 {
        lsp.notify(
            "textDocument/didSave",
            json!({"textDocument": {"uri": unrelated}, "text": format!("x = {i}\n")}),
        );
    }
    lsp.change(&mid, 2, mid_clean);
    lsp.notify(
        "textDocument/didSave",
        json!({"textDocument": {"uri": top}, "text": top_text}),
    );
    lsp.change(&mid, 3, &mid_commented);

    lsp.settle();
    assert_eq!(lsp.latest[&top], Vec::<Value>::new());
    assert_eq!(lsp.latest[&mid], Vec::<Value>::new());

    // A later unsaved edit after the save settled must not flush `top` without another save.
    let pubs_after = lsp.publications.len();
    lsp.change(&mid, 4, mid_blocking);
    lsp.settle();
    assert!(
        !lsp.publications[pubs_after..].iter().any(|u| u == &top),
        "unsaved edit republished caller: {:?}",
        &lsp.publications[pubs_after..]
    );
    assert_eq!(lsp.latest[&top], Vec::<Value>::new());

    p.write("pkg/mid.py", &mid_commented);
    let (code, stdout, stderr) = p.check(&[]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    lsp.stop(true);
}

/// When a debouncing edit is superseded after a save by an edit that delegates to a newly opened
/// blocking helper, the save analyzes the pre-save snapshot and the later debounce timer runs
/// after the open so the caller retains EFF101 matching `heki check`.
#[test]
fn lsp_save_snapshot_preserves_order_with_later_open_and_edit() {
    let mid_v1 = "import requests\n\n\ndef helper(url):\n    return requests.get(url)\n";
    let mid_v2 =
        "# pre-save\nimport requests\n\n\ndef helper(url):\n    return requests.get(url)\n";
    let helper_blocking = "import requests\n\n\ndef fetch(url):\n    return requests.get(url)\n";
    let mid_v3 = "from pkg.helper import fetch\n\n\ndef helper(url):\n    return fetch(url)\n";
    let caller_text =
        "from pkg.mid import helper\n\n\nasync def handler(url):\n    return helper(url)\n";

    let p = Project::new("lsp_debounce_snapshot_order");
    p.write("pkg/__init__.py", "")
        .write("pkg/unrelated.py", "u = 0\n")
        .write("pkg/mid.py", mid_v1)
        .write("pkg/caller.py", caller_text);
    let unrelated = uri(&p.dir.join("pkg/unrelated.py"));
    let mid = uri(&p.dir.join("pkg/mid.py"));
    let caller = uri(&p.dir.join("pkg/caller.py"));
    let helper = uri_in(&p.dir, "pkg/helper.py");
    let mut lsp = ready_server(&p, json!({}));

    lsp.open(&unrelated, "u = 0\n");
    lsp.open(&mid, mid_v1);
    lsp.open(&caller, caller_text);
    lsp.settle();
    assert_eq!(codes(&lsp.latest[&caller]), ["EFF101"]);

    for i in 1..=24 {
        lsp.notify(
            "textDocument/didSave",
            json!({"textDocument": {"uri": unrelated}, "text": format!("u = {i}\n")}),
        );
    }
    lsp.change(&mid, 2, mid_v2);
    lsp.notify(
        "textDocument/didSave",
        json!({"textDocument": {"uri": caller}, "text": caller_text}),
    );
    lsp.open(&helper, helper_blocking);
    lsp.change(&mid, 3, mid_v3);

    lsp.settle();
    assert_eq!(codes(&lsp.latest[&caller]), ["EFF101"]);

    p.write("pkg/helper.py", helper_blocking);
    p.write("pkg/mid.py", mid_v3);
    let (code, stdout, stderr) = p.check(&[]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    assert!(stdout.contains("EFF101"), "{stdout}");
    lsp.stop(true);
}

/// Dependent refreshes triggered by flushing a pre-save debouncing file read open documents from
/// the save's arrival snapshot, so a post-save unsaved blocking edit to an intermediate file does
/// not propagate to its callers.
#[test]
fn lsp_save_dependent_refresh_excludes_post_save_unsaved_edits() {
    let a_v1 = "def leaf(x):\n    return x\n";
    let a_v2 = "def leaf(x, y=1):\n    return x + y\n";
    let b_clean = "from pkg.a import leaf\n\n\ndef middle(x):\n    return leaf(x)\n";
    let b_blocking = "import time\nfrom pkg.a import leaf\n\n\ndef middle(x):\n    time.sleep(1)\n    return leaf(x)\n";
    let c_text = "from pkg.b import middle\n\n\nasync def run(x):\n    return middle(x)\n";

    let p = Project::new("lsp_debounce_exclude_post_save_edit");
    p.write("pkg/__init__.py", "")
        .write("pkg/unrelated.py", "u = 0\n")
        .write("pkg/a.py", a_v1)
        .write("pkg/b.py", b_clean)
        .write("pkg/c.py", c_text);
    let unrelated = uri(&p.dir.join("pkg/unrelated.py"));
    let a = uri(&p.dir.join("pkg/a.py"));
    let b = uri(&p.dir.join("pkg/b.py"));
    let c = uri(&p.dir.join("pkg/c.py"));
    let mut lsp = ready_server(&p, json!({}));

    lsp.open(&unrelated, "u = 0\n");
    lsp.open(&a, a_v1);
    lsp.open(&b, b_clean);
    lsp.open(&c, c_text);
    lsp.settle();
    assert_eq!(lsp.latest[&c], Vec::<Value>::new());

    for i in 1..=24 {
        lsp.notify(
            "textDocument/didSave",
            json!({"textDocument": {"uri": unrelated}, "text": format!("u = {i}\n")}),
        );
    }
    lsp.change(&a, 2, a_v2);
    lsp.notify(
        "textDocument/didSave",
        json!({"textDocument": {"uri": unrelated}, "text": "u = 99\n"}),
    );
    lsp.change(&b, 2, b_blocking);
    lsp.settle();
    assert_eq!(lsp.latest[&c], Vec::<Value>::new());

    lsp.change(&b, 3, b_clean);
    lsp.settle();
    assert_eq!(lsp.latest[&c], Vec::<Value>::new());
    lsp.stop(true);
}

/// Closing an unrelated document whose only unsaved change is a comment does not invalidate
/// another document's retained debounce timer.
#[test]
fn lsp_comment_only_close_does_not_republish_flushed_document() {
    let a_initial = "x = 1\n";
    let a_updated = "x = 2\n";
    let other_disk = "y = 1\n";
    let other_comment = "# comment\ny = 1\n";

    let p = Project::new("lsp_debounce_comment_close");
    p.write("pkg/__init__.py", "")
        .write("pkg/a.py", a_initial)
        .write("pkg/other.py", other_disk);
    let a = uri(&p.dir.join("pkg/a.py"));
    let other = uri(&p.dir.join("pkg/other.py"));
    let mut lsp = ready_server(&p, json!({}));

    lsp.open(&a, a_initial);
    lsp.open(&other, other_disk);
    lsp.change(&other, 2, other_comment);
    lsp.settle();

    let pubs_before = lsp.publications.len();
    lsp.change(&a, 2, a_updated);
    lsp.notify(
        "textDocument/didSave",
        json!({"textDocument": {"uri": a}, "text": a_updated}),
    );
    lsp.notify(
        "textDocument/didClose",
        json!({"textDocument": {"uri": other}}),
    );
    lsp.settle();
    let a_pubs = lsp.publications[pubs_before..]
        .iter()
        .filter(|u| *u == &a)
        .count();
    assert_eq!(
        a_pubs,
        1,
        "publications: {:?}",
        &lsp.publications[pubs_before..]
    );
    lsp.stop(true);
}

/// A superseded comment-only edit only flushes its own invalidated dependents when its debounce
/// timer runs, leaving unrelated queued work untouched.
#[test]
fn lsp_superseded_comment_edit_does_not_flush_unrelated_pending_work() {
    let a_initial = "x = 1\n";
    let a_v2 = "x = 2\n";
    let a_v3 = "# comment\nx = 1\n";
    let c_blocking = "import time\n\n\ndef wait():\n    time.sleep(1)\n";
    let c_clean = "def wait():\n    return 1\n";
    let b_text = "from pkg.c import wait\n\n\nasync def handler():\n    wait()\n";

    let p = Project::new("lsp_debounce_superseded_scoped");
    p.write("pkg/__init__.py", "")
        .write("pkg/unrelated.py", "u = 0\n")
        .write("pkg/a.py", a_initial)
        .write("pkg/c.py", c_blocking);
    let unrelated = uri(&p.dir.join("pkg/unrelated.py"));
    let a = uri(&p.dir.join("pkg/a.py"));
    let c = uri(&p.dir.join("pkg/c.py"));
    let b = uri_in(&p.dir, "pkg/b.py");
    let mut lsp = ready_server(&p, json!({}));

    lsp.open(&unrelated, "u = 0\n");
    lsp.open(&a, a_initial);
    lsp.settle();

    // Queue `didChange(a v2) -> didSave(unrelated) -> didChange(a v3)` so `a` is marked for a
    // deferred flush, then open `c` with changed clean text so `b` is synchronously queued in
    // `folder.pending` without saving `c`.
    let pubs_before = lsp.publications.len();
    for i in 1..=24 {
        lsp.notify(
            "textDocument/didSave",
            json!({"textDocument": {"uri": unrelated}, "text": format!("u = {i}\n")}),
        );
    }
    lsp.change(&a, 2, a_v2);
    lsp.notify(
        "textDocument/didSave",
        json!({"textDocument": {"uri": unrelated}, "text": "u = 99\n"}),
    );
    lsp.change(&a, 3, a_v3);
    lsp.open(&b, b_text);
    lsp.notify(
        "textDocument/didOpen",
        json!({
            "textDocument": {
                "uri": c,
                "languageId": "python",
                "version": 1,
                "text": c_clean,
            }
        }),
    );

    lsp.settle();
    assert_eq!(codes(&lsp.latest[&b]), ["EFF101"]);
    assert_eq!(
        lsp.publications[pubs_before..]
            .iter()
            .filter(|u| *u == &b)
            .count(),
        1,
        "unrelated queued dependent was flushed early: {:?}",
        &lsp.publications[pubs_before..]
    );
    assert_eq!(lsp.latest[&c], Vec::<Value>::new());
    // Saving `c` flushes its real dependent `b` with `c`'s clean summary.
    lsp.notify(
        "textDocument/didSave",
        json!({"textDocument": {"uri": c}, "text": c_clean}),
    );
    lsp.settle();
    assert_eq!(lsp.latest[&b], Vec::<Value>::new());
    lsp.stop(true);
}

/// A deferred check-only refresh from a superseded comment edit leaves a caller's pending
/// summary update queued and stale, so a subsequent save still reanalyzes it to match `heki check`.
#[test]
fn lsp_deferred_recheck_preserves_pending_summary_update() {
    let a_initial = "import requests\n\n\ndef fetch():\n    return requests.get('https://x')\n";
    let a_v2 = "import requests\n\n\ndef fetch():\n    return requests.get('https://y')\n";
    let a_v3 = format!("# moved\n{a_initial}");
    let h_disk = "def other():\n    return 1\n";
    let h_open = "import requests\n\n\ndef extra():\n    return requests.get('https://z')\n";
    let caller_text = concat!(
        "from pkg.a import fetch\n",
        "from pkg.h import extra\n\n\n",
        "async def handler():\n",
        "    fetch()\n",
        "    extra()\n",
    );

    let p = Project::new("lsp_debounce_preserve_pending_recheck");
    p.write("pkg/__init__.py", "")
        .write("pkg/unrelated.py", "u = 0\n")
        .write("pkg/a.py", a_initial)
        .write("pkg/h.py", h_disk)
        .write("pkg/caller.py", caller_text);
    let unrelated = uri(&p.dir.join("pkg/unrelated.py"));
    let a = uri(&p.dir.join("pkg/a.py"));
    let h = uri(&p.dir.join("pkg/h.py"));
    let caller = uri(&p.dir.join("pkg/caller.py"));
    let mut lsp = ready_server(&p, json!({}));

    lsp.open(&unrelated, "u = 0\n");
    lsp.open(&a, a_initial);
    lsp.open(&caller, caller_text);
    lsp.settle();
    assert_eq!(codes(&lsp.latest[&caller]), ["EFF101"]);

    // Queue `didChange(a v2) -> didSave(unrelated) -> didChange(a v3)` so `a` triggers a
    // deferred check-only refresh of `caller`, then open `h` with a new blocking call so
    // `caller` is queued for full reanalysis in `folder.pending`.
    for i in 1..=24 {
        lsp.notify(
            "textDocument/didSave",
            json!({"textDocument": {"uri": unrelated}, "text": format!("u = {i}\n")}),
        );
    }
    lsp.change(&a, 2, a_v2);
    lsp.notify(
        "textDocument/didSave",
        json!({"textDocument": {"uri": unrelated}, "text": "u = 99\n"}),
    );
    lsp.change(&a, 3, &a_v3);
    lsp.open(&h, h_open);
    lsp.settle();

    lsp.notify(
        "textDocument/didSave",
        json!({"textDocument": {"uri": unrelated}, "text": "u = 100\n"}),
    );
    lsp.settle();
    assert_eq!(codes(&lsp.latest[&caller]), ["EFF101", "EFF101"]);

    p.write("pkg/a.py", &a_v3);
    p.write("pkg/h.py", h_open);
    let (code, stdout, stderr) = p.check(&[]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    assert_eq!(stdout.matches("EFF101").count(), 2, "{stdout}");
    lsp.stop(true);
}

/// A deferred check-only refresh on a saved caller whose summary was queued by an intervening
/// open promotes the caller to full reanalysis so obsolete diagnostics clear without another save.
#[test]
fn lsp_deferred_recheck_refreshes_saved_caller_even_when_queued() {
    let c_blocking = "import time\n\n\ndef wait():\n    time.sleep(1)\n";
    let c_clean = "import time\n\n\ndef wait():\n    time.time()\n";
    let c_commented = format!("# note\n{c_clean}");
    let h_disk = "def other():\n    return 1\n";
    let h_open = "def extra():\n    return 1\n";
    let caller_text = concat!(
        "from pkg.c import wait\n",
        "from pkg.h import extra\n\n\n",
        "async def handler():\n",
        "    wait()\n",
        "    extra()\n",
    );

    let p = Project::new("lsp_debounce_promote_saved_caller");
    p.write("pkg/__init__.py", "")
        .write("pkg/unrelated.py", "u = 0\n")
        .write("pkg/c.py", c_blocking)
        .write("pkg/h.py", h_disk)
        .write("pkg/caller.py", caller_text);
    let unrelated = uri(&p.dir.join("pkg/unrelated.py"));
    let c = uri(&p.dir.join("pkg/c.py"));
    let h = uri(&p.dir.join("pkg/h.py"));
    let caller = uri(&p.dir.join("pkg/caller.py"));
    let mut lsp = ready_server(&p, json!({}));

    lsp.open(&unrelated, "u = 0\n");
    lsp.open(&c, c_blocking);
    lsp.open(&caller, caller_text);
    lsp.settle();
    assert_eq!(codes(&lsp.latest[&caller]), ["EFF101"]);

    for i in 1..=24 {
        lsp.notify(
            "textDocument/didSave",
            json!({"textDocument": {"uri": unrelated}, "text": format!("u = {i}\n")}),
        );
    }
    lsp.change(&c, 2, c_clean);
    lsp.notify(
        "textDocument/didSave",
        json!({"textDocument": {"uri": caller}, "text": caller_text}),
    );
    lsp.change(&c, 3, &c_commented);
    lsp.open(&h, h_open);

    lsp.settle();
    assert_eq!(lsp.latest[&caller], Vec::<Value>::new());

    p.write("pkg/c.py", &c_commented);
    p.write("pkg/h.py", h_open);
    let (code, stdout, stderr) = p.check(&[]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    lsp.stop(true);
}

/// When a pending caller overlapping a deferred check-only refresh also has a newer debouncing
/// edit, the deferred refresh leaves it for its own debounce timer instead of promoting and
/// propagating the unsaved edit early.
#[test]
fn lsp_deferred_recheck_leaves_debouncing_pending_caller_for_its_timer() {
    let c_blocking = "import time\n\n\ndef wait():\n    time.sleep(1)\n";
    let c_clean = "import time\n\n\ndef wait():\n    time.time()\n";
    let c_commented = format!("# note\n{c_clean}");
    let h_disk = "def other():\n    return 1\n";
    let h_open = "def extra():\n    return 1\n";
    let caller_initial = concat!(
        "from pkg.c import wait\n",
        "from pkg.h import extra\n\n\n",
        "def helper():\n",
        "    return extra()\n\n\n",
        "async def handler():\n",
        "    wait()\n",
    );
    let caller_unsaved_block = concat!(
        "import time\n",
        "from pkg.c import wait\n",
        "from pkg.h import extra\n\n\n",
        "def helper():\n",
        "    time.sleep(1)\n",
        "    return extra()\n\n\n",
        "async def handler():\n",
        "    wait()\n",
    );
    let consumer_text =
        "from pkg.caller import helper\n\n\nasync def run():\n    return helper()\n";

    let p = Project::new("lsp_debounce_keep_debouncing_caller");
    p.write("pkg/__init__.py", "")
        .write("pkg/unrelated.py", "u = 0\n")
        .write("pkg/c.py", c_blocking)
        .write("pkg/h.py", h_disk)
        .write("pkg/caller.py", caller_initial)
        .write("pkg/consumer.py", consumer_text);
    let unrelated = uri(&p.dir.join("pkg/unrelated.py"));
    let c = uri(&p.dir.join("pkg/c.py"));
    let h = uri(&p.dir.join("pkg/h.py"));
    let caller = uri(&p.dir.join("pkg/caller.py"));
    let consumer = uri(&p.dir.join("pkg/consumer.py"));
    let mut lsp = ready_server(&p, json!({}));

    lsp.open(&unrelated, "u = 0\n");
    lsp.open(&c, c_blocking);
    lsp.open(&caller, caller_initial);
    lsp.open(&consumer, consumer_text);
    lsp.settle();
    assert_eq!(lsp.latest[&consumer], Vec::<Value>::new());

    for i in 1..=24 {
        lsp.notify(
            "textDocument/didSave",
            json!({"textDocument": {"uri": unrelated}, "text": format!("u = {i}\n")}),
        );
    }
    lsp.change(&c, 2, c_clean);
    lsp.notify(
        "textDocument/didSave",
        json!({"textDocument": {"uri": unrelated}, "text": "u = 99\n"}),
    );
    lsp.change(&c, 3, &c_commented);
    lsp.open(&h, h_open);
    lsp.change(&caller, 2, caller_unsaved_block);
    lsp.settle();
    assert_eq!(lsp.latest[&consumer], Vec::<Value>::new());

    // Reverting the unsaved edit leaves the consumer clean at idle without another save.
    lsp.change(&caller, 3, caller_initial);
    lsp.settle();
    assert_eq!(lsp.latest[&consumer], Vec::<Value>::new());

    p.write("pkg/c.py", &c_commented);
    p.write("pkg/h.py", h_open);
    let (code, stdout, stderr) = p.check(&[]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    lsp.stop(true);
}

/// Saving a file directly while a newer edit supersedes an earlier debounced edit clears any
/// deferred-flush marker, so a subsequent edit before the newer timer runs does not flush callers
/// without another save.
#[test]
fn lsp_direct_save_clears_deferred_flush_for_superseded_edit() {
    let mid_blocking = "import requests\n\n\ndef helper(url):\n    return requests.get(url)\n";
    let mid_clean = "def helper(url):\n    return url\n";
    let mid_commented = format!("# note\n{mid_clean}");
    let top_text =
        "from pkg.mid import helper\n\n\nasync def handler(url):\n    return helper(url)\n";

    let p = Project::new("lsp_debounce_direct_save_supersedes");
    p.write("pkg/__init__.py", "")
        .write("pkg/unrelated.py", "x = 0\n")
        .write("pkg/mid.py", mid_blocking)
        .write("pkg/top.py", top_text);
    let unrelated = uri(&p.dir.join("pkg/unrelated.py"));
    let mid = uri(&p.dir.join("pkg/mid.py"));
    let top = uri(&p.dir.join("pkg/top.py"));
    let mut lsp = ready_server(&p, json!({}));

    lsp.open(&unrelated, "x = 0\n");
    lsp.open(&mid, mid_blocking);
    lsp.open(&top, top_text);
    lsp.settle();
    assert_eq!(codes(&lsp.latest[&top]), ["EFF101"]);

    lsp.backlog.clear();
    for i in 1..=24 {
        lsp.notify(
            "textDocument/didSave",
            json!({"textDocument": {"uri": unrelated}, "text": format!("x = {i}\n")}),
        );
    }
    lsp.change(&mid, 2, mid_clean);
    lsp.notify(
        "textDocument/didSave",
        json!({"textDocument": {"uri": mid}, "text": mid_clean}),
    );
    lsp.change(&mid, 3, &mid_commented);

    // Wait until `didSave(mid)` refreshes `top` (clearing EFF101), then send v4 before v3's timer
    // expires. Without another save, `top` must not be republished.
    let published = lsp.wait("publication for top clearing EFF101", |msg| {
        msg.get("method").and_then(Value::as_str) == Some("textDocument/publishDiagnostics")
            && msg["params"]["uri"].as_str() == Some(top.as_str())
    });
    assert_eq!(
        published["params"]["diagnostics"].as_array().unwrap(),
        &Vec::<Value>::new()
    );
    let pubs_after_save = lsp.publications.len();
    lsp.change(&mid, 4, mid_blocking);

    lsp.settle();
    assert_eq!(lsp.latest[&mid], Vec::<Value>::new());
    assert!(
        !lsp.publications[pubs_after_save..]
            .iter()
            .any(|u| u == &top),
        "unsaved edit republished caller: {:?}",
        &lsp.publications[pubs_after_save..]
    );
    assert_eq!(lsp.latest[&top], Vec::<Value>::new());
    lsp.stop(true);
}

/// A debouncing document flushed by another file's save keeps its original debounce timer, so
/// a blocking helper opened right after the save still causes the caller to recheck and report
/// EFF101 at idle.
#[test]
fn lsp_flushed_debouncing_document_still_rechecks_after_later_open() {
    let caller_initial = "async def handler():\n    return 1\n";
    let caller_updated = "from pkg.helper import wait\n\n\nasync def handler():\n    wait()\n";
    let helper_blocking = "import time\n\n\ndef wait():\n    time.sleep(1)\n";

    let p = Project::new("lsp_debounce_recheck_after_open");
    p.write("pkg/__init__.py", "")
        .write("pkg/unrelated.py", "x = 0\n")
        .write("pkg/caller.py", caller_initial);
    let unrelated = uri(&p.dir.join("pkg/unrelated.py"));
    let caller = uri(&p.dir.join("pkg/caller.py"));
    let helper = uri_in(&p.dir, "pkg/helper.py");
    let mut lsp = ready_server(&p, json!({}));

    lsp.open(&unrelated, "x = 0\n");
    lsp.open(&caller, caller_initial);
    lsp.settle();
    assert_eq!(lsp.latest[&caller], Vec::<Value>::new());

    lsp.backlog.clear();
    lsp.change(&caller, 2, caller_updated);
    lsp.notify(
        "textDocument/didSave",
        json!({"textDocument": {"uri": unrelated}, "text": "x = 1\n"}),
    );
    lsp.open(&helper, helper_blocking);

    lsp.settle();
    assert_eq!(codes(&lsp.latest[&caller]), ["EFF101"]);
    lsp.stop(true);
}

/// Saving or receiving a watched-file change for a debouncing document keeps its original
/// debounce timer so a blocking helper opened right afterward still causes it to recheck.
#[test]
fn lsp_skipped_debouncing_document_still_rechecks_after_later_open() {
    let caller_initial = "async def handler():\n    return 1\n";
    let caller_updated = "from pkg.helper import wait\n\n\nasync def handler():\n    wait()\n";
    let helper_blocking = "import time\n\n\ndef wait():\n    time.sleep(1)\n";

    // Case 1: `didSave` on the debouncing caller itself.
    let p = Project::new("lsp_debounce_self_save_recheck");
    p.write("pkg/__init__.py", "")
        .write("pkg/caller.py", caller_initial);
    let caller = uri(&p.dir.join("pkg/caller.py"));
    let helper = uri_in(&p.dir, "pkg/helper.py");
    let mut lsp = ready_server(&p, json!({}));

    lsp.open(&caller, caller_initial);
    lsp.settle();
    assert_eq!(lsp.latest[&caller], Vec::<Value>::new());

    lsp.change(&caller, 2, caller_updated);
    lsp.notify(
        "textDocument/didSave",
        json!({"textDocument": {"uri": caller}, "text": caller_updated}),
    );
    lsp.open(&helper, helper_blocking);

    lsp.settle();
    assert_eq!(codes(&lsp.latest[&caller]), ["EFF101"]);
    lsp.stop(true);

    // Case 2: watched-file change on the debouncing caller itself.
    let p = Project::new("lsp_debounce_self_watch_recheck");
    p.write("pkg/__init__.py", "")
        .write("pkg/caller.py", caller_initial);
    let caller = uri(&p.dir.join("pkg/caller.py"));
    let helper = uri_in(&p.dir, "pkg/helper.py");
    let mut lsp = ready_server(
        &p,
        json!({"workspace": {"didChangeWatchedFiles": {"dynamicRegistration": true}}}),
    );

    lsp.open(&caller, caller_initial);
    lsp.settle();
    assert_eq!(lsp.latest[&caller], Vec::<Value>::new());

    lsp.change(&caller, 2, caller_updated);
    changed_on_disk(&mut lsp, &caller, 2);
    lsp.open(&helper, helper_blocking);

    lsp.settle();
    assert_eq!(codes(&lsp.latest[&caller]), ["EFF101"]);
    lsp.stop(true);
}

/// Opening an unchanged already-indexed file does not invalidate a retained debounce timer.
#[test]
fn lsp_unchanged_open_does_not_republish_flushed_debouncing_document() {
    let a_initial = "x = 1\n";
    let a_updated = "x = 2\n";
    let d_text = "z = 0\n";

    let p = Project::new("lsp_debounce_unchanged_open");
    p.write("pkg/__init__.py", "")
        .write("pkg/a.py", a_initial)
        .write("pkg/d.py", d_text);
    let a = uri(&p.dir.join("pkg/a.py"));
    let d = uri(&p.dir.join("pkg/d.py"));
    let mut lsp = ready_server(&p, json!({}));

    lsp.open(&a, a_initial);
    lsp.settle();

    let pubs_before = lsp.publications.len();
    lsp.change(&a, 2, a_updated);
    lsp.notify(
        "textDocument/didSave",
        json!({"textDocument": {"uri": a}, "text": a_updated}),
    );
    lsp.open(&d, d_text);
    lsp.settle();
    let a_pubs = lsp.publications[pubs_before..]
        .iter()
        .filter(|u| *u == &a)
        .count();
    assert_eq!(
        a_pubs,
        1,
        "publications: {:?}",
        &lsp.publications[pubs_before..]
    );
    lsp.stop(true);
}

/// Saving an already-invalid unchanged file does not reuse stale `last_*` flags from the previous
/// edit to invalidate another document's retained debounce timer.
#[test]
fn lsp_invalid_unchanged_save_does_not_republish_flushed_document() {
    let a_initial = "def f():\n    return 1\n";
    let a_updated = "def g():\n    return 1\n";
    let d_invalid = "def broken(:\n";

    let p = Project::new("lsp_debounce_invalid_save");
    p.write("pkg/__init__.py", "")
        .write("pkg/a.py", a_initial)
        .write("pkg/d.py", d_invalid);
    let a = uri(&p.dir.join("pkg/a.py"));
    let d = uri(&p.dir.join("pkg/d.py"));
    let mut lsp = ready_server(&p, json!({}));

    lsp.open(&a, a_initial);
    lsp.settle();

    let pubs_before = lsp.publications.len();
    lsp.change(&a, 2, a_updated);
    lsp.notify(
        "textDocument/didSave",
        json!({"textDocument": {"uri": a}, "text": a_updated}),
    );
    lsp.notify(
        "textDocument/didSave",
        json!({"textDocument": {"uri": d}, "text": d_invalid}),
    );
    lsp.settle();
    let a_pubs = lsp.publications[pubs_before..]
        .iter()
        .filter(|u| *u == &a)
        .count();
    assert_eq!(
        a_pubs,
        1,
        "publications: {:?}",
        &lsp.publications[pubs_before..]
    );
    lsp.stop(true);
}

/// When another file's save flushes a debouncing document and nothing else changes the index
/// afterward, the retained debounce timer is a no-op and does not publish the document twice.
#[test]
fn lsp_flushed_debouncing_document_is_not_published_twice_when_idle() {
    let a_initial = "x = 1\n";
    let a_updated = "x = 2\n";

    let p = Project::new("lsp_debounce_no_double_publish");
    p.write("pkg/__init__.py", "")
        .write("pkg/a.py", a_initial)
        .write("pkg/b.py", "y = 0\n");
    let a = uri(&p.dir.join("pkg/a.py"));
    let b = uri(&p.dir.join("pkg/b.py"));
    let mut lsp = ready_server(&p, json!({}));

    lsp.open(&a, a_initial);
    lsp.open(&b, "y = 0\n");
    lsp.settle();

    let pubs_before = lsp.publications.len();
    lsp.change(&a, 2, a_updated);
    lsp.notify(
        "textDocument/didSave",
        json!({"textDocument": {"uri": b}, "text": "y = 1\n"}),
    );
    lsp.settle();
    let a_pubs = lsp.publications[pubs_before..]
        .iter()
        .filter(|u| *u == &a)
        .count();
    assert_eq!(
        a_pubs,
        1,
        "publications: {:?}",
        &lsp.publications[pubs_before..]
    );
    lsp.stop(true);
}

/// A watched-file change flushes any pending debouncing callee edits from open document buffers
/// before re-analyzing the changed file and its dependents.
#[test]
fn lsp_watched_file_change_flushes_debouncing_callee_edit() {
    let low_clean = "def fetch(url):\n    return url\n";
    let mid_blocking = "import requests\n\n\ndef helper(url):\n    return requests.get(url)\n";
    let mid_clean = "from pkg.low import fetch\n\n\ndef helper(url):\n    return fetch(url)\n";
    let top_text =
        "from pkg.mid import helper\n\n\nasync def handler(url):\n    return helper(url)\n";

    let p = Project::new("lsp_debounce_watched_file");
    p.write("pkg/__init__.py", "")
        .write("pkg/low.py", low_clean)
        .write("pkg/mid.py", mid_blocking)
        .write("pkg/top.py", top_text);
    let mid = uri(&p.dir.join("pkg/mid.py"));
    let top = uri(&p.dir.join("pkg/top.py"));
    let mut lsp = ready_server(
        &p,
        json!({"workspace": {"didChangeWatchedFiles": {"dynamicRegistration": true}}}),
    );

    lsp.open(&mid, mid_blocking);
    lsp.open(&top, top_text);
    lsp.settle();
    assert_eq!(codes(&lsp.latest[&top]), ["EFF101"]);

    lsp.change(&mid, 2, mid_clean);
    changed_on_disk(&mut lsp, &top, 2);

    lsp.settle();
    assert_eq!(lsp.latest[&top], Vec::<Value>::new());
    assert_eq!(lsp.latest[&mid], Vec::<Value>::new());

    p.write("pkg/mid.py", mid_clean);
    let (code, stdout, stderr) = p.check(&[]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    lsp.stop(true);
}

/// Closing a dirty document flushes other debouncing documents before refreshing pending
/// dependents, without needing a subsequent save to flush them.
#[test]
fn lsp_close_of_dirty_document_flushes_other_debouncing_callee() {
    let low_clean = "def fetch(url):\n    return url\n";
    let mid_blocking = "import requests\n\n\ndef helper(url):\n    return requests.get(url)\n";
    let mid_clean = "from pkg.low import fetch\n\n\ndef helper(url):\n    return fetch(url)\n";
    let top_text =
        "from pkg.mid import helper\n\n\nasync def handler(url):\n    return helper(url)\n";

    let p = Project::new("lsp_debounce_close_flushes_other");
    p.write("pkg/__init__.py", "")
        .write("pkg/other.py", "y = 1\n")
        .write("pkg/low.py", low_clean)
        .write("pkg/mid.py", mid_blocking)
        .write("pkg/top.py", top_text);
    let other = uri(&p.dir.join("pkg/other.py"));
    let mid = uri(&p.dir.join("pkg/mid.py"));
    let top = uri(&p.dir.join("pkg/top.py"));
    let mut lsp = ready_server(&p, json!({}));

    lsp.open(&other, "y = 1\n");
    lsp.open(&mid, mid_blocking);
    lsp.open(&top, top_text);
    lsp.change(&other, 2, "y = 2\n");
    lsp.settle();
    assert_eq!(codes(&lsp.latest[&top]), ["EFF101"]);

    lsp.change(&mid, 2, mid_clean);
    lsp.notify(
        "textDocument/didClose",
        json!({"textDocument": {"uri": other}}),
    );

    lsp.settle();
    assert_eq!(lsp.latest[&top], Vec::<Value>::new());
    assert_eq!(lsp.latest[&mid], Vec::<Value>::new());

    p.write("pkg/mid.py", mid_clean);
    let (code, stdout, stderr) = p.check(&[]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    lsp.stop(true);
}

/// A subsequent save sharing the same debouncing snapshot as an earlier dirty close skips
/// entries that the close already flushed.
#[test]
fn lsp_save_sharing_snapshot_with_dirty_close_skips_flushed_callee() {
    let low_clean = "def fetch(url):\n    return url\n";
    let mid_blocking = "import requests\n\n\ndef helper(url):\n    return requests.get(url)\n";
    let mid_clean = "from pkg.low import fetch\n\n\ndef helper(url):\n    return fetch(url)\n";
    let top_text =
        "from pkg.mid import helper\n\n\nasync def handler(url):\n    return helper(url)\n";

    let p = Project::new("lsp_debounce_close_shared_snapshot");
    p.write("pkg/__init__.py", "")
        .write("pkg/unrelated.py", "x = 0\n")
        .write("pkg/other.py", "y = 1\n")
        .write("pkg/low.py", low_clean)
        .write("pkg/mid.py", mid_blocking)
        .write("pkg/top.py", top_text);
    let unrelated = uri(&p.dir.join("pkg/unrelated.py"));
    let other = uri(&p.dir.join("pkg/other.py"));
    let mid = uri(&p.dir.join("pkg/mid.py"));
    let top = uri(&p.dir.join("pkg/top.py"));
    let mut lsp = ready_server(&p, json!({}));

    lsp.open(&unrelated, "x = 0\n");
    lsp.open(&other, "y = 1\n");
    lsp.open(&mid, mid_blocking);
    lsp.open(&top, top_text);
    lsp.change(&other, 2, "y = 2\n");
    lsp.settle();
    assert_eq!(codes(&lsp.latest[&top]), ["EFF101"]);

    let pubs_before = lsp.publications.len();
    for i in 1..=16 {
        lsp.notify(
            "textDocument/didSave",
            json!({"textDocument": {"uri": unrelated}, "text": format!("x = {i}\n")}),
        );
    }
    lsp.change(&mid, 2, mid_clean);
    lsp.notify(
        "textDocument/didClose",
        json!({"textDocument": {"uri": other}}),
    );
    lsp.notify(
        "textDocument/didSave",
        json!({"textDocument": {"uri": top}, "text": top_text}),
    );

    lsp.settle();
    let mid_pubs = lsp.publications[pubs_before..]
        .iter()
        .filter(|u| *u == &mid)
        .count();
    assert_eq!(
        mid_pubs,
        1,
        "publications: {:?}",
        &lsp.publications[pubs_before..]
    );
    assert_eq!(lsp.latest[&top], Vec::<Value>::new());
    assert_eq!(lsp.latest[&mid], Vec::<Value>::new());

    p.write("pkg/mid.py", mid_clean);
    let (code, stdout, stderr) = p.check(&[]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    lsp.stop(true);
}

/// A queued `didOpen` analyzes its arrival version even when a later `didChange` arrives before
/// the open runs, so a queued save between them renders related locations against the same
/// source version that entered the index.
#[test]
fn lsp_open_snapshot_matches_queued_save_before_later_edit() {
    let mid_disk = "def helper(url):\n    return url\n";
    let mid_v1 = "import requests\n\n\ndef helper(url):\n    return requests.get(url)\n";
    let mid_v2 = "import requests\n# 1\n# 2\n# 3\n# 4\n# 5\n# 6\n\n\ndef helper(url):\n    return requests.get(url)\n";
    let top_text =
        "from pkg.mid import helper\n\n\nasync def handler(url):\n    return helper(url)\n";

    let p = Project::new("lsp_open_snapshot_before_edit");
    p.write("pkg/__init__.py", "")
        .write("pkg/unrelated.py", "x = 0\n")
        .write("pkg/mid.py", mid_disk)
        .write("pkg/top.py", top_text);
    let unrelated = uri(&p.dir.join("pkg/unrelated.py"));
    let mid = uri(&p.dir.join("pkg/mid.py"));
    let top = uri(&p.dir.join("pkg/top.py"));
    let mut lsp = ready_server(&p, json!({}));

    lsp.open(&unrelated, "x = 0\n");
    lsp.open(&top, top_text);
    lsp.settle();
    assert_eq!(lsp.latest[&top], Vec::<Value>::new());

    for i in 1..=16 {
        lsp.notify(
            "textDocument/didSave",
            json!({"textDocument": {"uri": unrelated}, "text": format!("x = {i}\n")}),
        );
    }
    lsp.open(&mid, mid_v1);
    lsp.notify(
        "textDocument/didSave",
        json!({"textDocument": {"uri": top}, "text": top_text}),
    );
    lsp.change(&mid, 2, mid_v2);

    lsp.settle();
    assert_eq!(codes(&lsp.latest[&top]), ["EFF101"]);
    let related = lsp.latest[&top][0]["relatedInformation"]
        .as_array()
        .unwrap();
    let mid_loc = related
        .iter()
        .find(|r| r["location"]["uri"] == mid)
        .expect("related location in mid.py");
    assert_eq!(
        mid_loc["location"]["range"]["start"],
        json!({"line": 4, "character": 11}),
        "{mid_loc}"
    );
    assert_eq!(
        mid_loc["location"]["range"]["end"],
        json!({"line": 4, "character": 28}),
        "{mid_loc}"
    );
    lsp.stop(true);
}

/// Closing a document whose unsaved edit has not even debounced yet still flushes other
/// debouncing edits so their dependents refresh to match CLI parity.
#[test]
fn lsp_dirty_close_before_debounce_flushes_other_debouncing_callee() {
    let low_clean = "def fetch(url):\n    return url\n";
    let mid_blocking = "import requests\n\n\ndef helper(url):\n    return requests.get(url)\n";
    let mid_clean = "from pkg.low import fetch\n\n\ndef helper(url):\n    return fetch(url)\n";
    let top_text =
        "from pkg.mid import helper\n\n\nasync def handler(url):\n    return helper(url)\n";

    let p = Project::new("lsp_dirty_close_before_debounce");
    p.write("pkg/__init__.py", "")
        .write("pkg/other.py", "y = 1\n")
        .write("pkg/low.py", low_clean)
        .write("pkg/mid.py", mid_blocking)
        .write("pkg/top.py", top_text);
    let other = uri(&p.dir.join("pkg/other.py"));
    let mid = uri(&p.dir.join("pkg/mid.py"));
    let top = uri(&p.dir.join("pkg/top.py"));
    let mut lsp = ready_server(&p, json!({}));

    lsp.open(&other, "y = 1\n");
    lsp.open(&mid, mid_blocking);
    lsp.open(&top, top_text);
    lsp.settle();
    assert_eq!(codes(&lsp.latest[&top]), ["EFF101"]);

    lsp.change(&other, 2, "y = 2\n");
    lsp.change(&mid, 2, mid_clean);
    lsp.notify(
        "textDocument/didClose",
        json!({"textDocument": {"uri": other}}),
    );

    lsp.settle();
    assert_eq!(lsp.latest[&top], Vec::<Value>::new());
    assert_eq!(lsp.latest[&mid], Vec::<Value>::new());

    p.write("pkg/mid.py", mid_clean);
    let (code, stdout, stderr) = p.check(&[]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    lsp.stop(true);
}

/// A watched-file Deleted event for an open document leaves no watched path to analyze directly
/// but still drains queued dependents, so it flushes debouncing edits first.
#[test]
fn lsp_watched_delete_of_open_doc_flushes_debouncing_before_pending() {
    let mid_blocking = "import requests\n\n\ndef helper(url):\n    return requests.get(url)\n";
    let mid_clean = "def helper(url):\n    return url\n";
    let top_text =
        "from pkg.mid import helper\n\n\nasync def handler(url):\n    return helper(url)\n";

    let p = Project::new("lsp_watched_delete_open_flushes");
    p.write("pkg/__init__.py", "")
        .write("pkg/other.py", "y = 1\n")
        .write("pkg/mid.py", mid_blocking)
        .write("pkg/top.py", top_text);
    let other = uri(&p.dir.join("pkg/other.py"));
    let mid = uri(&p.dir.join("pkg/mid.py"));
    let top = uri(&p.dir.join("pkg/top.py"));
    let mut lsp = ready_server(
        &p,
        json!({"workspace": {"didChangeWatchedFiles": {"dynamicRegistration": true}}}),
    );

    lsp.open(&other, "y = 1\n");
    lsp.open(&mid, mid_blocking);
    lsp.open(&top, top_text);
    lsp.settle();
    assert_eq!(codes(&lsp.latest[&top]), ["EFF101"]);

    // Let the clean edit debounce so `top` is queued in `folder.pending` while still showing EFF101.
    lsp.change(&mid, 2, mid_clean);
    lsp.settle();
    assert_eq!(codes(&lsp.latest[&top]), ["EFF101"]);

    // Restore the blocking call without waiting for debounce, then report open `other.py` deleted.
    lsp.change(&mid, 3, mid_blocking);
    changed_on_disk(&mut lsp, &other, 3);

    lsp.settle();
    assert_eq!(codes(&lsp.latest[&top]), ["EFF101"]);
    lsp.stop(true);
}

/// Failure recovery (`show_failures`) runs inside the same arrival snapshot as the save that
/// repaired the failing rule option, so a post-save edit to another open buffer cannot shift
/// related locations in republished diagnostics.
#[test]
fn lsp_failure_recovery_uses_arrival_snapshot_for_republished_diagnostics() {
    let config = "[tool.heki]\n\n[[tool.heki.effect-boundaries]]\nname = \"rule-option\"\nscopes = [{ passed-to = \"pkg.ro_tables.gate\", parameter = \"check\" }]\nforbid-reads = [\"pkg.ro_tables.LocalParser.*\"]\nallow-reads = [\"pkg.ro_tables.LocalParser.config\"]\n\n[[tool.heki.lambda-parameters]]\npassed-to = \"pkg.ro_tables.gate\"\nparameter = \"check\"\nclasses = [\"pkg.ro_tables.Local*\"]\n";
    let ro_broken = "def gate(check):\n    return check\n\ngate(lambda x: x)\n";
    let ro_fixed = "class LocalParser:\n    config = 1\n\ndef gate(check):\n    return check\n\ngate(lambda x: x.config)\n";
    let mid_v1 = "import requests\n\n\ndef helper(url):\n    return requests.get(url)\n";
    let mid_v2 = "import requests\n# 1\n# 2\n# 3\n# 4\n# 5\n# 6\n\n\ndef helper(url):\n    return requests.get(url)\n";
    let top_text =
        "from pkg.mid import helper\n\n\nasync def handler(url):\n    return helper(url)\n";

    let p = Project::new("lsp_failure_recovery_snapshot");
    p.write("pyproject.toml", config)
        .write("pkg/__init__.py", "")
        .write("pkg/unrelated.py", "x = 0\n")
        .write("pkg/ro_tables.py", ro_broken)
        .write("pkg/mid.py", mid_v1)
        .write("pkg/top.py", top_text);
    let unrelated = uri(&p.dir.join("pkg/unrelated.py"));
    let ro_tables = uri(&p.dir.join("pkg/ro_tables.py"));
    let mid = uri(&p.dir.join("pkg/mid.py"));
    let top = uri(&p.dir.join("pkg/top.py"));
    let mut lsp = ready_server(&p, json!({}));

    lsp.open(&unrelated, "x = 0\n");
    lsp.open(&ro_tables, ro_broken);
    lsp.open(&mid, mid_v1);
    lsp.open(&top, top_text);
    lsp.settle();
    assert_eq!(lsp.latest[&top], Vec::<Value>::new());

    for i in 1..=16 {
        lsp.notify(
            "textDocument/didSave",
            json!({"textDocument": {"uri": unrelated}, "text": format!("x = {i}\n")}),
        );
    }
    p.write("pkg/ro_tables.py", ro_fixed);
    lsp.notify(
        "textDocument/didSave",
        json!({"textDocument": {"uri": ro_tables}, "text": ro_fixed}),
    );
    lsp.change(&mid, 2, mid_v2);

    lsp.settle();
    assert_eq!(codes(&lsp.latest[&top]), ["EFF101"]);
    let related = lsp.latest[&top][0]["relatedInformation"]
        .as_array()
        .unwrap();
    let mid_loc = related
        .iter()
        .find(|r| r["location"]["uri"] == mid)
        .expect("related location in mid.py");
    assert_eq!(
        mid_loc["location"]["range"]["start"],
        json!({"line": 4, "character": 11}),
        "{mid_loc}"
    );
    assert_eq!(
        mid_loc["location"]["range"]["end"],
        json!({"line": 4, "character": 28}),
        "{mid_loc}"
    );
    lsp.stop(true);
}

/// Code actions reject diagnostics computed on an earlier open instance of a document even when
/// the reopened document reaches the same numeric version with different text.
#[test]
fn lsp_code_action_rejects_diagnostics_from_previous_document_instance() {
    let a_v1 = "def f(xs):\n    return xs\n";
    let a_v2_first =
        "def f(xs):\n    x = []\n    for i in xs:\n        x = x + [i]\n    return x\n";
    let a_v2_reopened =
        "def f(xs):\n    x = []\n    for i in xs:\n        x = x + [0]\n    return x\n";
    let b_text = "y = 1\n";

    let p = Project::new("lsp_code_action_reopened_instance");
    p.write("pyproject.toml", SELECTS_OPT101)
        .write("pkg/__init__.py", "")
        .write("pkg/unrelated.py", "z = 0\n")
        .write("pkg/a.py", a_v1)
        .write("pkg/b.py", b_text);
    let unrelated = uri(&p.dir.join("pkg/unrelated.py"));
    let a = uri(&p.dir.join("pkg/a.py"));
    let b = uri(&p.dir.join("pkg/b.py"));
    let mut lsp = ready_server(&p, json!({}));

    lsp.open(&unrelated, "z = 0\n");
    lsp.open(&a, a_v1);
    lsp.open(&b, b_text);
    lsp.settle();

    // Flush `a` at version 2 via saving `b`, so `State::diags[a]` holds the first instance's OPT101.
    lsp.change(&a, 2, a_v2_first);
    lsp.notify(
        "textDocument/didSave",
        json!({"textDocument": {"uri": b}, "text": b_text}),
    );
    let diags = lsp.diagnostics(&a, |d| codes(d) == ["OPT101"]);
    let opt = diags[0].clone();

    // Queue busy saves so the close+reopen+edit below update `State::docs` before `diags[a]` clears.
    for i in 1..=24 {
        lsp.notify(
            "textDocument/didSave",
            json!({"textDocument": {"uri": unrelated}, "text": format!("z = {i}\n")}),
        );
    }
    lsp.notify("textDocument/didClose", json!({"textDocument": {"uri": a}}));
    lsp.open(&a, a_v1);
    lsp.change(&a, 2, a_v2_reopened);

    let actions = lsp.request(
        "textDocument/codeAction",
        json!({
            "textDocument": {"uri": a},
            "range": opt["range"],
            "context": {"diagnostics": [opt]}
        }),
    );
    assert_eq!(
        actions,
        Value::Null,
        "stale instance offered edits: {actions}"
    );

    lsp.settle();
    lsp.stop(true);
}

/// Initial workspace indexing (`initialized`) runs against its arrival snapshot rather than
/// absorbing documents opened concurrently after it, keeping related locations intact.
#[test]
fn lsp_initialized_snapshot_keeps_initial_index_consistent_with_queued_opens() {
    let top_text =
        "from pkg.helper import work\n\n\nasync def handler(url):\n    return work(url)\n";
    let helper_text = "import requests\n\n\ndef work(url):\n    return requests.get(url)\n";

    let p = Project::new("lsp_initialized_snapshot");
    p.write("pkg/__init__.py", "").write("pkg/top.py", top_text);
    let top = uri(&p.dir.join("pkg/top.py"));
    let helper = uri_in(&p.dir, "pkg/helper.py");

    let mut lsp = Lsp::start(&p.dir, &["server", "--stdio"]);
    lsp.request(
        "initialize",
        json!({"processId": null, "rootUri": uri(&p.dir), "capabilities": {}}),
    );
    lsp.notify("initialized", json!({}));
    lsp.open(&top, top_text);
    lsp.open(&helper, helper_text);
    lsp.settle();
    assert_eq!(lsp.latest[&top], Vec::<Value>::new());

    p.write("pkg/helper.py", helper_text);
    lsp.notify(
        "textDocument/didSave",
        json!({"textDocument": {"uri": helper}, "text": helper_text}),
    );
    lsp.settle();

    assert_eq!(codes(&lsp.latest[&top]), ["EFF101"]);
    let related = lsp.latest[&top][0]["relatedInformation"]
        .as_array()
        .unwrap();
    let helper_loc = related
        .iter()
        .find(|r| r["location"]["uri"] == helper)
        .expect("related location in helper.py");
    assert_eq!(
        helper_loc["location"]["range"]["start"],
        json!({"line": 4, "character": 11}),
        "{helper_loc}"
    );
    lsp.stop(true);
}

/// Closing an unchanged document that fails to parse does not count as a dirty close and does
/// not flush unrelated debouncing edits.
#[test]
fn lsp_clean_syntax_error_close_does_not_flush_unrelated_debouncing_callee() {
    let bad_disk = "def broken(:\n";
    let mid_blocking = "import requests\n\n\ndef helper(url):\n    return requests.get(url)\n";
    let mid_clean = "def helper(url):\n    return url\n";
    let top_text =
        "from pkg.mid import helper\n\n\nasync def handler(url):\n    return helper(url)\n";

    let p = Project::new("lsp_clean_syntax_error_close");
    p.write("pkg/__init__.py", "")
        .write("pkg/bad.py", bad_disk)
        .write("pkg/mid.py", mid_blocking)
        .write("pkg/top.py", top_text);
    let bad = uri(&p.dir.join("pkg/bad.py"));
    let mid = uri(&p.dir.join("pkg/mid.py"));
    let top = uri(&p.dir.join("pkg/top.py"));
    let mut lsp = ready_server(&p, json!({}));

    lsp.open(&bad, bad_disk);
    lsp.open(&mid, mid_blocking);
    lsp.open(&top, top_text);
    lsp.settle();
    assert_eq!(codes(&lsp.latest[&top]), ["EFF101"]);

    lsp.change(&mid, 2, mid_clean);
    lsp.notify(
        "textDocument/didClose",
        json!({"textDocument": {"uri": bad}}),
    );

    lsp.settle();
    assert_eq!(codes(&lsp.latest[&top]), ["EFF101"]);
    lsp.stop(true);
}

/// Closing a document preserves its completed-generation flush record until the close's own
/// analysis turn, so earlier queued snapshots sharing the same debouncing edit still deduplicate.
#[test]
fn lsp_close_preserves_flush_deduplication_for_earlier_queued_snapshots() {
    let mid_v1 = "def helper(url):\n    return url\n";
    let mid_v2 = "import requests\n\n\ndef helper(url):\n    return requests.get(url)\n";
    let other_text = "y = 1\n";

    let p = Project::new("lsp_close_dedup_queued_snapshots");
    p.write("pkg/__init__.py", "")
        .write("pkg/unrelated.py", "x = 0\n")
        .write("pkg/other.py", other_text)
        .write("pkg/mid.py", mid_v1);
    let unrelated = uri(&p.dir.join("pkg/unrelated.py"));
    let other = uri(&p.dir.join("pkg/other.py"));
    let mid = uri(&p.dir.join("pkg/mid.py"));
    let mut lsp = ready_server(
        &p,
        json!({"workspace": {"didChangeWatchedFiles": {"dynamicRegistration": true}}}),
    );

    lsp.open(&unrelated, "x = 0\n");
    lsp.open(&other, other_text);
    lsp.open(&mid, mid_v1);
    lsp.settle();

    let pubs_before = lsp.publications.len();
    for i in 1..=16 {
        lsp.notify(
            "textDocument/didSave",
            json!({"textDocument": {"uri": unrelated}, "text": format!("x = {i}\n")}),
        );
    }
    lsp.change(&mid, 2, mid_v2);
    lsp.notify(
        "textDocument/didSave",
        json!({"textDocument": {"uri": other}, "text": other_text}),
    );
    changed_on_disk(&mut lsp, &other, 2);
    lsp.notify(
        "textDocument/didClose",
        json!({"textDocument": {"uri": mid}}),
    );

    lsp.settle();
    // One publication for the flushed `v2` edit, plus one empty clear from `didClose`.
    let mid_pubs = lsp.publications[pubs_before..]
        .iter()
        .filter(|u| *u == &mid)
        .count();
    assert_eq!(
        mid_pubs,
        2,
        "publications: {:?}",
        &lsp.publications[pubs_before..]
    );
    lsp.stop(true);
}

/// Reporting a watched deletion of a Python path that was never indexed does not advance
/// `index_rev` or cause an already-flushed document's debounce timer to republish.
#[test]
fn lsp_watched_delete_of_unindexed_path_does_not_republish_flushed_document() {
    let mid_blocking = "import requests\n\n\ndef helper(url):\n    return requests.get(url)\n";
    let mid_clean = "def helper(url):\n    return url\n";
    let top_text =
        "from pkg.mid import helper\n\n\nasync def handler(url):\n    return helper(url)\n";

    let p = Project::new("lsp_watched_delete_unindexed_noop");
    p.write("pkg/__init__.py", "")
        .write("pkg/mid.py", mid_blocking)
        .write("pkg/top.py", top_text);
    let mid = uri(&p.dir.join("pkg/mid.py"));
    let top = uri(&p.dir.join("pkg/top.py"));
    let ghost = uri_in(&p.dir, "pkg/ghost.py");
    let mut lsp = ready_server(
        &p,
        json!({"workspace": {"didChangeWatchedFiles": {"dynamicRegistration": true}}}),
    );

    lsp.open(&mid, mid_blocking);
    lsp.open(&top, top_text);
    lsp.settle();
    assert_eq!(codes(&lsp.latest[&top]), ["EFF101"]);

    let pubs_before = lsp.publications.len();
    lsp.change(&mid, 2, mid_clean);
    lsp.notify(
        "textDocument/didSave",
        json!({"textDocument": {"uri": top}, "text": top_text}),
    );
    // Delete a never-indexed path immediately, before `mid`'s debounce timer fires.
    changed_on_disk(&mut lsp, &ghost, 3);
    lsp.settle();

    assert_eq!(lsp.latest[&top], Vec::<Value>::new());
    let mid_pubs = lsp.publications[pubs_before..]
        .iter()
        .filter(|u| *u == &mid)
        .count();
    assert_eq!(
        mid_pubs,
        1,
        "publications: {:?}",
        &lsp.publications[pubs_before..]
    );
    lsp.stop(true);
}

/// Closing a buffer that was reverted back to disk text still refreshes dependents queued by an
/// earlier debounced buffer that differed from disk.
#[test]
fn lsp_close_of_reverted_buffer_refreshes_queued_caller() {
    let helper_disk = "def work(url):\n    return url\n";
    let helper_blocking = "import requests\n\n\ndef work(url):\n    return requests.get(url)\n";
    let helper_clean_comment = "def work(url):\n    return url\n# trailing comment\n";
    let top_text =
        "from pkg.helper import work\n\n\nasync def handler(url):\n    return work(url)\n";

    let p = Project::new("lsp_close_reverted_buffer_refreshes");
    p.write("pkg/__init__.py", "")
        .write("pkg/helper.py", helper_disk)
        .write("pkg/top.py", top_text);
    let helper = uri(&p.dir.join("pkg/helper.py"));
    let top = uri(&p.dir.join("pkg/top.py"));
    let mut lsp = ready_server(&p, json!({}));

    lsp.open(&helper, helper_blocking);
    lsp.open(&top, top_text);
    lsp.settle();
    assert_eq!(codes(&lsp.latest[&top]), ["EFF101"]);

    // Debounce a clean edit with a trailing comment (queuing `top` in `folder.pending`).
    lsp.change(&helper, 2, helper_clean_comment);
    lsp.settle();
    assert_eq!(codes(&lsp.latest[&top]), ["EFF101"]);

    // Revert the trailing comment to match disk and immediately close `helper`.
    lsp.change(&helper, 3, helper_disk);
    lsp.notify(
        "textDocument/didClose",
        json!({"textDocument": {"uri": helper}}),
    );
    lsp.settle();

    assert_eq!(lsp.latest[&top], Vec::<Value>::new());
    let (code, stdout, stderr) = p.check(&[]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    lsp.stop(true);
}

/// An unrelated `didOpen` does not invalidate a saved document's retained debounce timer or
/// render related locations against unanalyzed live edits in another buffer.
#[test]
fn lsp_retained_timer_keeps_related_locations_consistent_with_indexed_text() {
    let callee_v1 = "import requests\n\n\ndef work(url):\n    return requests.get(url)\n";
    let callee_v2 =
        "# c1\n# c2\nimport requests\n\n\ndef work(url):\n    return requests.get(url)\n";
    let caller_v1 =
        "from pkg.callee import work\n\n\nasync def handler(url):\n    return work(url)\n";
    let caller_v2 =
        "# edit\nfrom pkg.callee import work\n\n\nasync def handler(url):\n    return work(url)\n";

    let p = Project::new("lsp_retained_timer_related_locations");
    p.write("pkg/__init__.py", "")
        .write("pkg/callee.py", callee_v1)
        .write("pkg/caller.py", caller_v1);
    let callee = uri(&p.dir.join("pkg/callee.py"));
    let caller = uri(&p.dir.join("pkg/caller.py"));
    let extra = uri_in(&p.dir, "pkg/extra.py");
    let mut lsp = ready_server(&p, json!({}));

    lsp.open(&callee, callee_v1);
    lsp.open(&caller, caller_v1);
    lsp.settle();
    assert_eq!(codes(&lsp.latest[&caller]), ["EFF101"]);

    lsp.change(&callee, 2, callee_v2);
    lsp.change(&caller, 2, caller_v2);
    lsp.notify(
        "textDocument/didSave",
        json!({"textDocument": {"uri": caller}, "text": caller_v2}),
    );
    lsp.open(&extra, "x = 1\n");
    lsp.change(&callee, 3, callee_v1);
    lsp.settle();

    assert_eq!(codes(&lsp.latest[&caller]), ["EFF101"]);
    let related = lsp.latest[&caller][0]["relatedInformation"]
        .as_array()
        .unwrap();
    let callee_loc = related
        .iter()
        .find(|r| r["location"]["uri"] == callee)
        .expect("related location in callee.py");
    assert_eq!(
        callee_loc["location"]["range"]["start"],
        json!({"line": 6, "character": 11}),
        "{callee_loc}"
    );
    assert_eq!(
        callee_loc["location"]["range"]["end"],
        json!({"line": 6, "character": 28}),
        "{callee_loc}"
    );
    lsp.stop(true);
}

/// Saving an unchanged document retains its buffer identity so code actions stay available
/// while the save waits in the analysis queue.
#[test]
fn lsp_unchanged_queued_save_preserves_code_actions() {
    let a_text = "def f(xs):\n    x = []\n    for i in xs:\n        x = x + [i]\n    return x\n";

    let p = Project::new("lsp_unchanged_save_code_actions");
    p.write("pyproject.toml", SELECTS_OPT101)
        .write("pkg/__init__.py", "")
        .write("pkg/unrelated.py", "z = 0\n")
        .write("pkg/a.py", a_text);
    let unrelated = uri(&p.dir.join("pkg/unrelated.py"));
    let a = uri(&p.dir.join("pkg/a.py"));
    let mut lsp = ready_server(&p, json!({}));

    lsp.open(&unrelated, "z = 0\n");
    lsp.open(&a, a_text);
    let diags = lsp.diagnostics(&a, |d| codes(d) == ["OPT101"]);
    let opt = diags[0].clone();

    for i in 1..=24 {
        lsp.notify(
            "textDocument/didSave",
            json!({"textDocument": {"uri": unrelated}, "text": format!("z = {i}\n")}),
        );
    }
    lsp.notify(
        "textDocument/didSave",
        json!({"textDocument": {"uri": a}, "text": a_text}),
    );

    let actions = lsp.request(
        "textDocument/codeAction",
        json!({
            "textDocument": {"uri": a},
            "range": opt["range"],
            "context": {"diagnostics": [opt]}
        }),
    );
    let actions = actions.as_array().expect("code actions remain available");
    assert_eq!(actions.len(), 2, "{actions:#?}");

    lsp.settle();
    lsp.stop(true);
}

/// Reloading a workspace configuration stages captured debouncing edits first so configuration
/// validation reads the current open buffers rather than obsolete text.
#[test]
fn lsp_config_reload_uses_captured_debouncing_edits() {
    let init_ambiguous = "class m:\n    a = 1\n";
    let init_clean = "";
    let mod_text = "class C:\n    def __init__(self) -> None:\n        self.a = 1\n\ndef bad(c: C) -> None:\n    c.a = 2\n";
    let config_valid = "[[write-owners]]\nname = \"w\"\ntargets = [\"pkg.m.C.a\"]\n";

    let p = Project::new("lsp_config_reload_debouncing");
    p.write("pkg/__init__.py", init_ambiguous)
        .write("pkg/m.py", mod_text)
        .write("heki.toml", "");
    let init = uri(&p.dir.join("pkg/__init__.py"));
    let m = uri(&p.dir.join("pkg/m.py"));
    let cfg = uri(&p.dir.join("heki.toml"));
    let mut lsp = ready_server(
        &p,
        json!({"workspace": {"didChangeWatchedFiles": {"dynamicRegistration": true}}}),
    );

    lsp.open(&init, init_ambiguous);
    lsp.open(&m, mod_text);
    lsp.settle();

    // Remove the colliding `class m` without waiting for debounce, then reload `heki.toml`.
    lsp.change(&init, 2, init_clean);
    p.write("heki.toml", config_valid);
    changed_on_disk(&mut lsp, &cfg, 2);

    let stats = lsp.settle();
    assert_eq!(stats["ready"], true, "{stats}");
    assert_eq!(codes(&lsp.latest[&m]), ["MUT201"]);
    lsp.stop(true);
}

/// Closing a document whose earlier edit reverted it back to a syntactically invalid disk file
/// and already debounced still refreshes the dependents queued by that revert.
#[test]
fn lsp_close_after_debounced_revert_to_invalid_disk_refreshes_caller() {
    let helper_disk = "def broken(:\n";
    let helper_blocking = "import requests\n\n\ndef work(url):\n    return requests.get(url)\n";
    let top_text =
        "from pkg.helper import work\n\n\nasync def handler(url):\n    return work(url)\n";

    let p = Project::new("lsp_close_reverted_invalid_disk");
    p.write("pkg/__init__.py", "")
        .write("pkg/helper.py", helper_disk)
        .write("pkg/top.py", top_text);
    let helper = uri(&p.dir.join("pkg/helper.py"));
    let top = uri(&p.dir.join("pkg/top.py"));
    let mut lsp = ready_server(&p, json!({}));

    lsp.open(&helper, helper_blocking);
    lsp.open(&top, top_text);
    lsp.settle();
    assert_eq!(codes(&lsp.latest[&top]), ["EFF101"]);

    lsp.change(&helper, 2, helper_disk);
    lsp.settle();
    assert_eq!(codes(&lsp.latest[&top]), ["EFF101"]);

    lsp.notify(
        "textDocument/didClose",
        json!({"textDocument": {"uri": helper}}),
    );
    lsp.settle();
    assert_eq!(lsp.latest[&top], Vec::<Value>::new());
    lsp.stop(true);
}

/// Closing an unsaved document that leaves an ignored directory after the directory is created
/// still refreshes callers that depended on the removed module.
#[test]
fn lsp_close_of_removed_unsaved_file_in_ignored_dir_refreshes_caller() {
    let helper_blocking = "import requests\n\n\ndef work(url):\n    return requests.get(url)\n";
    let top_text =
        "from generated.helper import work\n\n\nasync def handler(url):\n    return work(url)\n";

    let p = Project::new("lsp_close_ignored_dir_unsaved");
    p.write(".hekiignore", "generated/\n")
        .write("top.py", top_text);
    let helper = uri_in(&p.dir, "generated/helper.py");
    let top = uri(&p.dir.join("top.py"));
    let mut lsp = ready_server(&p, json!({}));

    lsp.open(&helper, helper_blocking);
    lsp.open(&top, top_text);
    lsp.settle();
    assert_eq!(codes(&lsp.latest[&top]), ["EFF101"]);

    std::fs::create_dir_all(p.dir.join("generated")).unwrap();
    lsp.notify(
        "textDocument/didClose",
        json!({"textDocument": {"uri": helper}}),
    );
    lsp.settle();
    assert_eq!(lsp.latest[&top], Vec::<Value>::new());
    lsp.stop(true);
}

/// Code actions convert related diagnostic locations against `analyzed_docs`, matching the
/// published diagnostic even while a callee has a pending unsaved edit.
#[test]
fn lsp_code_action_uses_analyzed_related_locations_during_pending_callee_edit() {
    let callee_v1 = "import requests\n\n\ndef work(url):\n    return requests.get(url)\n";
    let callee_v2 =
        "# c1\n# c2\nimport requests\n\n\ndef work(url):\n    return requests.get(url)\n";
    let caller_text =
        "from pkg.callee import work\n\n\nasync def handler(url):\n    return work(url)\n";

    let p = Project::new("lsp_code_action_analyzed_related");
    p.write("pkg/__init__.py", "")
        .write("pkg/callee.py", callee_v1)
        .write("pkg/caller.py", caller_text);
    let callee = uri(&p.dir.join("pkg/callee.py"));
    let caller = uri(&p.dir.join("pkg/caller.py"));
    let mut lsp = ready_server(&p, json!({}));

    lsp.open(&callee, callee_v1);
    lsp.open(&caller, caller_text);
    let diags = lsp.diagnostics(&caller, |d| codes(d) == ["EFF101"]);
    let eff = diags[0].clone();
    let published_range = eff["relatedInformation"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["location"]["uri"] == callee)
        .unwrap()["location"]["range"]
        .clone();
    assert_eq!(
        published_range["start"],
        json!({"line": 4, "character": 11}),
        "{eff}"
    );

    // Queue a pending edit on `callee` before requesting code actions on `caller`.
    lsp.change(&callee, 2, callee_v2);
    let actions = lsp.request(
        "textDocument/codeAction",
        json!({
            "textDocument": {"uri": caller},
            "range": eff["range"],
            "context": {"diagnostics": [eff]}
        }),
    );
    let actions = actions.as_array().unwrap();
    assert!(!actions.is_empty(), "{actions:#?}");
    let action_range = actions[0]["diagnostics"][0]["relatedInformation"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["location"]["uri"] == callee)
        .unwrap()["location"]["range"]
        .clone();
    assert_eq!(action_range, published_range, "{actions:#?}");

    lsp.settle();
    lsp.stop(true);
}

/// Adding a workspace folder stages captured debouncing edits before loading the folder so
/// configuration validation sees the current open buffers.
#[test]
fn lsp_adding_workspace_folder_uses_captured_debouncing_edits() {
    let init_ambiguous = "class m:\n    a = 1\n";
    let init_clean = "";
    let mod_text = "class C:\n    def __init__(self) -> None:\n        self.a = 1\n\ndef bad(c: C) -> None:\n    c.a = 2\n";
    let config_valid = "[[write-owners]]\nname = \"w\"\ntargets = [\"pkg.m.C.a\"]\n";

    let p = Project::new("lsp_add_folder_debouncing");
    p.write("other/placeholder.py", "x = 1\n")
        .write("sub/heki.toml", config_valid)
        .write("sub/pkg/__init__.py", init_ambiguous)
        .write("sub/pkg/m.py", mod_text);
    let other_root = uri(&p.dir.join("other"));
    let sub_root = uri(&p.dir.join("sub"));
    let init = uri(&p.dir.join("sub/pkg/__init__.py"));
    let m = uri(&p.dir.join("sub/pkg/m.py"));

    let mut lsp = Lsp::start(&p.dir, &["server", "--stdio"]);
    lsp.request(
        "initialize",
        json!({
            "processId": null,
            "workspaceFolders": [{"uri": other_root, "name": "other"}],
            "capabilities": {"workspace": {"workspaceFolders": true}}
        }),
    );
    lsp.notify("initialized", json!({}));
    lsp.ready();

    lsp.open(&init, init_ambiguous);
    lsp.open(&m, mod_text);
    lsp.settle();

    // Remove the colliding `class m` without waiting for debounce, then add the `sub` folder.
    lsp.change(&init, 2, init_clean);
    lsp.notify(
        "workspace/didChangeWorkspaceFolders",
        json!({"event": {"added": [{"uri": sub_root, "name": "sub"}], "removed": []}}),
    );

    let stats = lsp.settle();
    assert_eq!(stats["ready"], true, "{stats}");
    assert_eq!(codes(&lsp.latest[&m]), ["MUT201"]);
    lsp.stop(true);
}

/// Adding a parent workspace folder does not clear retained debounce recheck markers owned by
/// an inner workspace folder.
#[test]
fn lsp_adding_parent_workspace_preserves_inner_folder_recheck() {
    let caller_initial = "def handler(url):\n    return url\n";
    let caller_updated =
        "from pkg.helper import work\n\n\nasync def handler(url):\n    return work(url)\n";
    let helper_blocking = "import requests\n\n\ndef work(url):\n    return requests.get(url)\n";

    let p = Project::new("lsp_parent_folder_keeps_inner_recheck");
    p.write("heki.toml", "")
        .write("inner/heki.toml", "")
        .write("inner/pkg/__init__.py", "")
        .write("inner/pkg/caller.py", caller_initial);
    let parent_root = uri(&p.dir);
    let inner_root = uri(&p.dir.join("inner"));
    let caller = uri(&p.dir.join("inner/pkg/caller.py"));
    let helper = uri_in(&p.dir, "inner/pkg/helper.py");

    let mut lsp = Lsp::start(&p.dir, &["server", "--stdio"]);
    lsp.request(
        "initialize",
        json!({
            "processId": null,
            "workspaceFolders": [{"uri": inner_root, "name": "inner"}],
            "capabilities": {"workspace": {"workspaceFolders": true}}
        }),
    );
    lsp.notify("initialized", json!({}));
    lsp.ready();

    lsp.open(&caller, caller_initial);
    lsp.settle();
    assert_eq!(lsp.latest[&caller], Vec::<Value>::new());

    lsp.change(&caller, 2, caller_updated);
    lsp.notify(
        "textDocument/didSave",
        json!({"textDocument": {"uri": caller}, "text": caller_updated}),
    );
    lsp.open(&helper, helper_blocking);
    lsp.notify(
        "workspace/didChangeWorkspaceFolders",
        json!({"event": {"added": [{"uri": parent_root, "name": "parent"}], "removed": []}}),
    );

    lsp.settle();
    assert_eq!(codes(&lsp.latest[&caller]), ["EFF101"]);
    lsp.stop(true);
}

/// Once a dependent consumes its queued work through its own analysis, closing the now-clean
/// source file does not flush unrelated debouncing edits.
#[test]
fn lsp_clean_close_after_consumed_dependent_does_not_flush_unrelated_edit() {
    let helper_disk = "def work(url):\n    return url\n";
    let helper_blocking = "import requests\n\n\ndef work(url):\n    return requests.get(url)\n";
    let caller_v1 =
        "from pkg.helper import work\n\n\nasync def handler(url):\n    return work(url)\n";
    let caller_v2 = format!("# edit\n{caller_v1}");
    let mid_blocking = "import requests\n\n\ndef fetch(url):\n    return requests.get(url)\n";
    let mid_clean = "def fetch(url):\n    return url\n";
    let other_top = "from pkg.mid import fetch\n\n\nasync def other(url):\n    return fetch(url)\n";

    let p = Project::new("lsp_clean_close_consumed_dep");
    p.write("pkg/__init__.py", "")
        .write("pkg/helper.py", helper_disk)
        .write("pkg/caller.py", caller_v1)
        .write("pkg/mid.py", mid_blocking)
        .write("pkg/other_top.py", other_top);
    let helper = uri(&p.dir.join("pkg/helper.py"));
    let caller = uri(&p.dir.join("pkg/caller.py"));
    let mid = uri(&p.dir.join("pkg/mid.py"));
    let top = uri(&p.dir.join("pkg/other_top.py"));
    let mut lsp = ready_server(&p, json!({}));

    lsp.open(&helper, helper_disk);
    lsp.open(&caller, caller_v1);
    lsp.open(&mid, mid_blocking);
    lsp.open(&top, other_top);
    lsp.settle();
    assert_eq!(codes(&lsp.latest[&top]), ["EFF101"]);

    // Edit `helper` (queuing `caller`), revert `helper` to disk, then let `caller` consume it.
    lsp.change(&helper, 2, helper_blocking);
    lsp.settle();
    lsp.change(&helper, 3, helper_disk);
    lsp.settle();
    lsp.change(&caller, 2, &caller_v2);
    lsp.settle();
    assert_eq!(lsp.latest[&caller], Vec::<Value>::new());

    // Start an unrelated debouncing edit on `mid` and close the now-clean `helper`.
    lsp.change(&mid, 2, mid_clean);
    lsp.notify(
        "textDocument/didClose",
        json!({"textDocument": {"uri": helper}}),
    );
    lsp.settle();

    assert_eq!(codes(&lsp.latest[&top]), ["EFF101"]);
    lsp.stop(true);
}

/// Code actions reuse the exact LSP diagnostics published for the caller even after a callee
/// debounces to a different text and then reverts.
#[test]
fn lsp_code_action_preserves_published_related_locations_after_callee_debounces() {
    let callee_blocking = "import requests\n\n\ndef work(url):\n    return requests.get(url)\n";
    let callee_empty = "";
    let caller_text =
        "from pkg.callee import work\n\n\nasync def handler(url):\n    return work(url)\n";

    let p = Project::new("lsp_code_action_published_related");
    p.write("pkg/__init__.py", "")
        .write("pkg/callee.py", callee_blocking)
        .write("pkg/caller.py", caller_text);
    let callee = uri(&p.dir.join("pkg/callee.py"));
    let caller = uri(&p.dir.join("pkg/caller.py"));
    let mut lsp = ready_server(&p, json!({}));

    lsp.open(&callee, callee_blocking);
    lsp.open(&caller, caller_text);
    let diags = lsp.diagnostics(&caller, |d| codes(d) == ["EFF101"]);
    let eff = diags[0].clone();
    let published_range = eff["relatedInformation"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["location"]["uri"] == callee)
        .unwrap()["location"]["range"]
        .clone();
    assert_eq!(
        published_range,
        json!({"start": {"line": 4, "character": 11}, "end": {"line": 4, "character": 28}}),
        "{eff}"
    );

    // Clear `callee` and wait for debounce (`analyzed_docs[callee]` is now empty), then undo it.
    lsp.change(&callee, 2, callee_empty);
    lsp.settle();
    lsp.change(&callee, 3, callee_blocking);

    let actions = lsp.request(
        "textDocument/codeAction",
        json!({
            "textDocument": {"uri": caller},
            "range": eff["range"],
            "context": {"diagnostics": [eff]}
        }),
    );
    let actions = actions.as_array().unwrap();
    assert!(!actions.is_empty(), "{actions:#?}");
    let action_range = actions[0]["diagnostics"][0]["relatedInformation"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["location"]["uri"] == callee)
        .unwrap()["location"]["range"]
        .clone();
    assert_eq!(action_range, published_range, "{actions:#?}");

    lsp.settle();
    lsp.stop(true);
}

/// A retained debounce timer that rechecks an intermediate module propagates its invalidation
/// to a caller regardless of which retained timer fires first.
#[test]
fn lsp_retained_timer_propagates_invalidation_to_caller_timer() {
    let mid_v1 = "def mid(url):\n    return url\n";
    let mid_v2 = "from pkg.leaf import work\n\n\ndef mid(url):\n    return work(url)\n";
    let top_v1 = "def handler(url):\n    return url\n";
    let top_v2 = "from pkg.mid import mid\n\n\nasync def handler(url):\n    return mid(url)\n";
    let leaf_blocking = "import requests\n\n\ndef work(url):\n    return requests.get(url)\n";

    for (name, edit_top_first) in [
        ("lsp_retained_timer_mid_then_top", false),
        ("lsp_retained_timer_top_then_mid", true),
    ] {
        let p = Project::new(name);
        p.write("pkg/__init__.py", "")
            .write("pkg/mid.py", mid_v1)
            .write("pkg/top.py", top_v1);
        let mid = uri(&p.dir.join("pkg/mid.py"));
        let top = uri(&p.dir.join("pkg/top.py"));
        let leaf = uri_in(&p.dir, "pkg/leaf.py");
        let mut lsp = ready_server(&p, json!({}));

        lsp.open(&mid, mid_v1);
        lsp.open(&top, top_v1);
        lsp.settle();

        if edit_top_first {
            lsp.change(&top, 2, top_v2);
            lsp.change(&mid, 2, mid_v2);
        } else {
            lsp.change(&mid, 2, mid_v2);
            lsp.change(&top, 2, top_v2);
        }
        lsp.notify(
            "textDocument/didSave",
            json!({"textDocument": {"uri": top}, "text": top_v2}),
        );
        lsp.open(&leaf, leaf_blocking);

        lsp.settle();
        assert_eq!(codes(&lsp.latest[&top]), ["EFF101"], "{name}");
        lsp.stop(true);
    }
}

/// Pending edits received before `initialized` are staged into `analyzed_docs` before the
/// initial workspace load validates configuration and indexes files.
#[test]
fn lsp_initialized_stages_pre_init_debouncing_edits() {
    let init_ambiguous = "class m:\n    a = 1\n";
    let init_clean = "";
    let mod_text = "class C:\n    def __init__(self) -> None:\n        self.a = 1\n\ndef bad(c: C) -> None:\n    c.a = 2\n";
    let config_valid = "[[write-owners]]\nname = \"w\"\ntargets = [\"pkg.m.C.a\"]\n";

    let p = Project::new("lsp_pre_init_debouncing");
    p.write("heki.toml", config_valid)
        .write("pkg/__init__.py", init_ambiguous)
        .write("pkg/m.py", mod_text);
    let init = uri(&p.dir.join("pkg/__init__.py"));
    let m = uri(&p.dir.join("pkg/m.py"));

    let mut lsp = Lsp::start(&p.dir, &["server", "--stdio"]);
    lsp.request(
        "initialize",
        json!({"processId": null, "rootUri": uri(&p.dir), "capabilities": {}}),
    );
    lsp.open(&init, init_ambiguous);
    lsp.open(&m, mod_text);
    lsp.change(&init, 2, init_clean);
    lsp.notify("initialized", json!({}));

    let stats = lsp.settle();
    assert_eq!(stats["ready"], true, "{stats}");
    assert_eq!(codes(&lsp.latest[&m]), ["MUT201"]);
    lsp.stop(true);
}

/// Adding an unrelated workspace folder does not flush pending dependents queued in an existing
/// project.
#[test]
fn lsp_adding_unrelated_workspace_folder_does_not_flush_existing_pending() {
    let callee_blocking = "import requests\n\n\ndef work(url):\n    return requests.get(url)\n";
    let callee_clean = "def work(url):\n    return url\n";
    let caller_text =
        "from pkg.callee import work\n\n\nasync def handler(url):\n    return work(url)\n";

    let p = Project::new("lsp_unrelated_folder_keeps_pending");
    p.write("proj_a/heki.toml", "")
        .write("proj_a/pkg/__init__.py", "")
        .write("proj_a/pkg/callee.py", callee_blocking)
        .write("proj_a/pkg/caller.py", caller_text)
        .write("proj_b/heki.toml", "")
        .write("proj_b/b.py", "x = 1\n");
    let root_a = uri(&p.dir.join("proj_a"));
    let root_b = uri(&p.dir.join("proj_b"));
    let callee = uri(&p.dir.join("proj_a/pkg/callee.py"));
    let caller = uri(&p.dir.join("proj_a/pkg/caller.py"));

    let mut lsp = Lsp::start(&p.dir, &["server", "--stdio"]);
    lsp.request(
        "initialize",
        json!({
            "processId": null,
            "workspaceFolders": [{"uri": root_a, "name": "proj_a"}],
            "capabilities": {"workspace": {"workspaceFolders": true}}
        }),
    );
    lsp.notify("initialized", json!({}));
    lsp.ready();

    lsp.open(&callee, callee_blocking);
    lsp.open(&caller, caller_text);
    lsp.settle();
    assert_eq!(codes(&lsp.latest[&caller]), ["EFF101"]);

    // Let `callee` debounce so `caller` sits in `proj_a`'s pending queue without refreshing.
    lsp.change(&callee, 2, callee_clean);
    lsp.settle();
    assert_eq!(codes(&lsp.latest[&caller]), ["EFF101"]);

    // Adding unrelated `proj_b` must not drain `proj_a`'s pending queue.
    lsp.notify(
        "workspace/didChangeWorkspaceFolders",
        json!({"event": {"added": [{"uri": root_b, "name": "proj_b"}], "removed": []}}),
    );
    lsp.settle();
    assert_eq!(codes(&lsp.latest[&caller]), ["EFF101"]);
    lsp.stop(true);
}

/// Transitive dependents queued when an intermediate module refreshes still attribute back to
/// the original reverted leaf so closing the leaf clears the caller's stale diagnostic.
#[test]
fn lsp_close_of_reverted_leaf_flushes_transitive_caller_after_mid_open() {
    let leaf_disk = "def broken(:\n";
    let leaf_blocking = "from time import sleep\n";
    let mid_text = "from pkg.leaf import sleep\n\n\ndef work():\n    sleep(1)\n";
    let top_text = "from pkg.mid import work\n\n\nasync def handler():\n    work()\n";

    let p = Project::new("lsp_close_reverted_leaf_transitive");
    p.write("pkg/__init__.py", "")
        .write("pkg/leaf.py", leaf_disk)
        .write("pkg/mid.py", mid_text)
        .write("pkg/top.py", top_text);
    let leaf = uri(&p.dir.join("pkg/leaf.py"));
    let mid = uri(&p.dir.join("pkg/mid.py"));
    let top = uri(&p.dir.join("pkg/top.py"));
    let mut lsp = ready_server(&p, json!({}));

    lsp.open(&leaf, leaf_blocking);
    lsp.open(&top, top_text);
    lsp.notify(
        "textDocument/didSave",
        json!({"textDocument": {"uri": top}, "text": top_text}),
    );
    lsp.settle();
    assert_eq!(codes(&lsp.latest[&top]), ["EFF101"]);

    // Revert `leaf` to its invalid disk text, wait for debounce, open `mid`, then close `leaf`.
    lsp.change(&leaf, 2, leaf_disk);
    lsp.settle();
    lsp.open(&mid, mid_text);
    lsp.settle();
    lsp.notify(
        "textDocument/didClose",
        json!({"textDocument": {"uri": leaf}}),
    );
    lsp.settle();

    assert_eq!(lsp.latest[&top], Vec::<Value>::new());
    lsp.stop(true);
}

/// Adding a parent workspace folder while two files in an inner workspace are debouncing
/// finishes refreshing the inner caller even when path order analyzes the caller first.
#[test]
fn lsp_adding_overlapping_parent_flushes_inner_debouncing_pair() {
    let helper_clean = "def work(url):\n    return url\n";
    let helper_blocking = "import requests\n\n\ndef work(url):\n    return requests.get(url)\n";
    let caller_v1 =
        "from pkg.helper import work\n\n\nasync def handler(url):\n    return work(url)\n";
    let caller_v2 = format!("# edit\n{caller_v1}");

    let p = Project::new("lsp_overlapping_parent_flushes_inner");
    p.write("heki.toml", "")
        .write("inner/heki.toml", "")
        .write("inner/pkg/__init__.py", "")
        .write("inner/pkg/caller.py", caller_v1)
        .write("inner/pkg/helper.py", helper_clean);
    let parent_root = uri(&p.dir);
    let inner_root = uri(&p.dir.join("inner"));
    let caller = uri(&p.dir.join("inner/pkg/caller.py"));
    let helper = uri(&p.dir.join("inner/pkg/helper.py"));

    let mut lsp = Lsp::start(&p.dir, &["server", "--stdio"]);
    lsp.request(
        "initialize",
        json!({
            "processId": null,
            "workspaceFolders": [{"uri": inner_root, "name": "inner"}],
            "capabilities": {"workspace": {"workspaceFolders": true}}
        }),
    );
    lsp.notify("initialized", json!({}));
    lsp.ready();

    lsp.open(&caller, caller_v1);
    lsp.open(&helper, helper_clean);
    lsp.settle();
    assert_eq!(lsp.latest[&caller], Vec::<Value>::new());

    lsp.change(&helper, 2, helper_blocking);
    lsp.change(&caller, 2, &caller_v2);
    lsp.notify(
        "workspace/didChangeWorkspaceFolders",
        json!({"event": {"added": [{"uri": parent_root, "name": "parent"}], "removed": []}}),
    );

    lsp.settle();
    assert_eq!(codes(&lsp.latest[&caller]), ["EFF101"]);
    lsp.stop(true);
}

/// Retained timer reconciliation coalesces repeated invalidations across many intermediates and
/// callers so every caller reports all diagnostics before the server goes idle.
#[test]
fn lsp_retained_timer_coalesces_many_intermediates_to_many_callers() {
    let n = 16;
    let p = Project::new("lsp_retained_timer_coalesce_16x16");
    p.write("pkg/__init__.py", "");
    let mid_v1 = "def mid(url):\n    return url\n";
    let caller_v1 = "async def handler(url):\n    return url\n";
    let mut caller_v2 = String::new();
    for i in 0..n {
        caller_v2.push_str(&format!("from pkg.m{i} import mid as m{i}\n"));
    }
    for i in 0..n {
        caller_v2.push_str(&format!("\n\nasync def h{i}(url):\n    return m{i}(url)\n"));
    }
    let mut leaf_blocking = String::from("import requests\n");
    for i in 0..n {
        leaf_blocking.push_str(&format!(
            "\n\ndef work_{i}(url):\n    return requests.get(url)\n"
        ));
    }

    let mut mids = Vec::with_capacity(n);
    let mut callers = Vec::with_capacity(n);
    for i in 0..n {
        p.write(&format!("pkg/m{i}.py"), mid_v1)
            .write(&format!("pkg/c{i}.py"), caller_v1);
        mids.push(uri(&p.dir.join(format!("pkg/m{i}.py"))));
        callers.push(uri(&p.dir.join(format!("pkg/c{i}.py"))));
    }
    let leaf = uri_in(&p.dir, "pkg/leaf.py");
    let mut lsp = ready_server(&p, json!({}));

    for u in mids.iter().chain(&callers) {
        let text = if mids.contains(u) { mid_v1 } else { caller_v1 };
        lsp.open(u, text);
    }
    lsp.settle();

    for c in &callers {
        lsp.change(c, 2, &caller_v2);
    }
    for (i, m) in mids.iter().enumerate() {
        let mid_v2 =
            format!("from pkg.leaf import work_{i}\n\n\ndef mid(url):\n    return work_{i}(url)\n");
        lsp.change(m, 2, &mid_v2);
    }
    lsp.notify(
        "textDocument/didSave",
        json!({"textDocument": {"uri": callers[0]}, "text": caller_v2}),
    );
    lsp.open(&leaf, &leaf_blocking);

    lsp.settle();
    for (i, c) in callers.iter().enumerate() {
        let found = codes(&lsp.latest[c]);
        assert_eq!(
            found.len(),
            n,
            "caller c{i} expected {n} EFF101 diagnostics, got {found:?}"
        );
        assert!(found.iter().all(|code| *code == "EFF101"), "{found:?}");
    }
    lsp.stop(true);
}

/// Adding a workspace folder that excludes an open debouncing document preserves that document's
/// original debounce instead of flushing it prematurely in the enclosing workspace.
#[test]
fn lsp_adding_folder_with_exclude_preserves_excluded_debounce() {
    let util_clean = "def work(url):\n    return url\n";
    let util_blocking = "import requests\n\n\ndef work(url):\n    return requests.get(url)\n";
    let m_v1 = "async def handler(url):\n    return url\n";
    let m_v2 = "from pkg.util import work\n\n\nasync def handler(url):\n    return work(url)\n";

    let p = Project::new("lsp_added_folder_exclude_preserves_debounce");
    p.write("heki.toml", "")
        .write("pkg/__init__.py", "")
        .write("pkg/util.py", util_clean)
        .write("inner/heki.toml", "extend-exclude = [\"m.py\"]\n")
        .write("inner/m.py", m_v1);
    let outer_root = uri(&p.dir);
    let inner_root = uri(&p.dir.join("inner"));
    let util = uri(&p.dir.join("pkg/util.py"));
    let m = uri(&p.dir.join("inner/m.py"));

    let mut lsp = Lsp::start(&p.dir, &["server", "--stdio"]);
    lsp.request(
        "initialize",
        json!({
            "processId": null,
            "workspaceFolders": [{"uri": outer_root, "name": "outer"}],
            "capabilities": {"workspace": {"workspaceFolders": true}}
        }),
    );
    lsp.notify("initialized", json!({}));
    lsp.ready();

    lsp.open(&util, util_clean);
    lsp.open(&m, m_v1);
    lsp.settle();
    assert_eq!(lsp.latest[&m], Vec::<Value>::new());

    lsp.change(&util, 2, util_blocking);
    std::thread::sleep(std::time::Duration::from_millis(80));
    lsp.change(&m, 2, m_v2);
    lsp.notify(
        "workspace/didChangeWorkspaceFolders",
        json!({"event": {"added": [{"uri": inner_root, "name": "inner"}], "removed": []}}),
    );

    lsp.settle();
    assert_eq!(codes(&lsp.latest[&m]), ["EFF101"]);
    lsp.stop(true);
}

/// A retained debounce timer in one workspace folder does not replay an already-settled edited
/// document in another workspace folder.
#[test]
fn lsp_retained_timer_does_not_replay_settled_doc_in_other_folder() {
    let caller_v1 = "async def handler(url):\n    return url\n";
    let caller_v2 =
        "from pkg.helper import work\n\n\nasync def handler(url):\n    return work(url)\n";
    let helper_blocking = "import requests\n\n\ndef work(url):\n    return requests.get(url)\n";

    let p = Project::new("lsp_retained_timer_scoped_to_batch");
    p.write("a/heki.toml", "")
        .write("a/pkg/__init__.py", "")
        .write("a/pkg/caller.py", caller_v1)
        .write("b/heki.toml", "")
        .write("b/pkg/__init__.py", "")
        .write("b/pkg/caller.py", caller_v1);
    let root_a = uri(&p.dir.join("a"));
    let root_b = uri(&p.dir.join("b"));
    let caller_a = uri(&p.dir.join("a/pkg/caller.py"));
    let caller_b = uri(&p.dir.join("b/pkg/caller.py"));
    let helper_a = uri_in(&p.dir, "a/pkg/helper.py");
    let helper_b = uri_in(&p.dir, "b/pkg/helper.py");

    let mut lsp = Lsp::start(&p.dir, &["server", "--stdio"]);
    lsp.request(
        "initialize",
        json!({
            "processId": null,
            "workspaceFolders": [
                {"uri": root_a, "name": "a"},
                {"uri": root_b, "name": "b"}
            ],
            "capabilities": {"workspace": {"workspaceFolders": true}}
        }),
    );
    lsp.notify("initialized", json!({}));
    lsp.ready();

    lsp.open(&caller_a, caller_v1);
    lsp.open(&caller_b, caller_v1);
    lsp.settle();

    // Let folder A's ordinary debounce edit settle completely.
    lsp.change(&caller_a, 2, caller_v2);
    lsp.settle();
    assert_eq!(lsp.latest[&caller_a], Vec::<Value>::new());

    // Early-flush a debouncing edit in folder B, then open blocking helpers in both folders.
    lsp.change(&caller_b, 2, caller_v2);
    lsp.notify(
        "textDocument/didSave",
        json!({"textDocument": {"uri": caller_b}, "text": caller_v2}),
    );
    lsp.open(&helper_a, helper_blocking);
    lsp.open(&helper_b, helper_blocking);

    lsp.settle();
    assert_eq!(codes(&lsp.latest[&caller_b]), ["EFF101"]);
    assert_eq!(lsp.latest[&caller_a], Vec::<Value>::new());
    lsp.stop(true);
}

/// Consuming a check-only refresh from a reverted leaf does not forward that leaf as the origin
/// of an independent edit's dependents.
#[test]
fn lsp_close_of_reverted_leaf_does_not_inherit_check_only_edit() {
    let leaf_v1 = "import requests\n\n\ndef work(url):\n    return requests.get(url)\n";
    let leaf_shifted =
        "# move\n# lines\nimport requests\n\n\ndef work(url):\n    return requests.get(url)\n";
    let mid_v1 = "from pkg.leaf import work\n\n\nasync def use_leaf(url):\n    return work(url)\n\n\ndef indep(url):\n    return url\n";
    let mid_v2 = "import requests\nfrom pkg.leaf import work\n\n\nasync def use_leaf(url):\n    return work(url)\n\n\ndef indep(url):\n    return requests.get(url)\n";
    let top_text =
        "from pkg.mid import indep\n\n\nasync def handler(url):\n    return indep(url)\n";

    let p = Project::new("lsp_close_reverted_leaf_no_check_only_inherit");
    p.write("pkg/__init__.py", "")
        .write("pkg/leaf.py", leaf_v1)
        .write("pkg/mid.py", mid_v1)
        .write("pkg/top.py", top_text);
    let leaf = uri(&p.dir.join("pkg/leaf.py"));
    let mid = uri(&p.dir.join("pkg/mid.py"));
    let top = uri(&p.dir.join("pkg/top.py"));
    let mut lsp = ready_server(&p, json!({}));

    lsp.open(&leaf, leaf_v1);
    lsp.open(&mid, mid_v1);
    lsp.open(&top, top_text);
    lsp.settle();
    assert_eq!(codes(&lsp.latest[&mid]), ["EFF101"]);
    assert_eq!(lsp.latest[&top], Vec::<Value>::new());

    // Shift and revert `leaf` so `mid` gets a check-only related-location refresh.
    lsp.change(&leaf, 2, leaf_shifted);
    lsp.settle();
    lsp.change(&leaf, 3, leaf_v1);
    lsp.settle();

    // Edit an unrelated function in `mid`, consuming its check-only slot from `leaf`.
    lsp.change(&mid, 2, mid_v2);
    lsp.settle();
    assert_eq!(lsp.latest[&top], Vec::<Value>::new());

    // Closing now-clean `leaf` must not flush `mid`'s independent caller `top`.
    lsp.notify(
        "textDocument/didClose",
        json!({"textDocument": {"uri": leaf}}),
    );
    lsp.settle();
    assert_eq!(lsp.latest[&top], Vec::<Value>::new());
    lsp.stop(true);
}

/// Opening a callee whose line numbers shifted invalidates an early-flushed caller's retained
/// debounce timer through `rechecked` so its related locations update before idle.
#[test]
fn lsp_retained_timer_rechecks_moved_related_location_after_open() {
    let leaf_disk = "import requests\n\n\ndef work(url):\n    return requests.get(url)\n";
    let leaf_shifted =
        "# move\n# lines\nimport requests\n\n\ndef work(url):\n    return requests.get(url)\n";
    let caller_v1 =
        "from pkg.leaf import work\n\n\nasync def handler(url):\n    return work(url)\n";
    let caller_v2 = format!("# edit\n{caller_v1}");

    let p = Project::new("lsp_retained_timer_moved_related_location");
    p.write("pkg/__init__.py", "")
        .write("pkg/leaf.py", leaf_disk)
        .write("pkg/caller.py", caller_v1);
    let leaf = uri(&p.dir.join("pkg/leaf.py"));
    let caller = uri(&p.dir.join("pkg/caller.py"));
    let mut lsp = ready_server(&p, json!({}));

    lsp.open(&caller, caller_v1);
    lsp.settle();
    assert_eq!(codes(&lsp.latest[&caller]), ["EFF101"]);

    lsp.change(&caller, 2, &caller_v2);
    lsp.notify(
        "textDocument/didSave",
        json!({"textDocument": {"uri": caller}, "text": caller_v2}),
    );
    lsp.open(&leaf, leaf_shifted);
    lsp.settle();

    assert_eq!(codes(&lsp.latest[&caller]), ["EFF101"]);
    let related = lsp.latest[&caller][0]["relatedInformation"]
        .as_array()
        .unwrap();
    let leaf_loc = related
        .iter()
        .find(|r| r["location"]["uri"] == leaf)
        .expect("related location in leaf.py");
    assert_eq!(
        leaf_loc["location"]["range"]["start"],
        json!({"line": 6, "character": 11}),
        "{leaf_loc}"
    );
    lsp.stop(true);
}

/// The language server logs `import-boundaries` walk-budget warnings after edits when a contract
/// newly exceeds its budget, avoids repeating unchanged warnings on subsequent edits, clears the
/// state when edits bring the contract back under budget, and logs again on a later regression.
#[test]
fn lsp_logs_import_walk_budget_changes_after_edits() {
    let p = Project::new("lsp_reach_budget_edits");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n\
         [[tool.heki.import-boundaries]]\n\
         name = \"no-json-all\"\n\
         importers = [\"c.*\"]\n\
         forbid-imports = [\"json\"]\n\
         reach = \"all\"\n\n\
         [[tool.heki.import-boundaries]]\n\
         name = \"no-json-import\"\n\
         importers = [\"c.*\"]\n\
         forbid-imports = [\"json\"]\n\
         reach = \"import-time\"\n",
    );
    p.write("c/__init__.py", "");
    p.write("other.py", "x = 1\n");
    for i in 0..400 {
        let next = if i == 200 {
            String::new()
        } else if i + 1 < 400 {
            format!("import c.m{}\n", i + 1)
        } else {
            "import json\n".to_owned()
        };
        p.write(&format!("c/m{i}.py"), &next);
    }

    let drain_budget_logs = |lsp: &mut Lsp| -> Vec<String> {
        let mut out = Vec::new();
        let mut kept = Vec::new();
        for msg in lsp.backlog.drain(..) {
            let is_budget = msg["method"] == "window/logMessage"
                && msg["params"]["message"]
                    .as_str()
                    .is_some_and(|t| t.contains("before its walks reached their budget"));
            if is_budget {
                assert_eq!(msg["params"]["type"], 2, "{msg}");
                out.push(msg["params"]["message"].as_str().unwrap().to_owned());
            } else {
                kept.push(msg);
            }
        }
        lsp.backlog = kept;
        out
    };

    let mut lsp = ready_server(&p, json!({}));
    lsp.settle();
    assert!(drain_budget_logs(&mut lsp).is_empty());

    let bridge = uri(&p.dir.join("c/m200.py"));
    let other = uri(&p.dir.join("other.py"));
    // Opening without changing text leaves shared judgments unchanged and emits no log.
    lsp.open(&bridge, "");
    lsp.settle();
    assert!(drain_budget_logs(&mut lsp).is_empty());

    // Connecting the chain inside a function body exhausts `reach = "all"` only.
    lsp.change(&bridge, 2, "def link():\n    import c.m201\n");
    let log = lsp.log("heki: the `import-boundaries` contract `no-json-all` judged");
    assert_eq!(log["params"]["type"], 2, "{log}");
    lsp.settle();
    assert!(drain_budget_logs(&mut lsp).is_empty());

    // An unrelated declaration edit does not re-log the unchanged warning.
    lsp.open(&other, "x = 1\n");
    lsp.change(&other, 2, "def unrelated():\n    return 2\n");
    lsp.settle();
    assert!(drain_budget_logs(&mut lsp).is_empty());

    // Moving the import to module top level exhausts `reach = "import-time"` too without
    // re-logging the already-active `no-json-all` warning.
    lsp.change(&bridge, 3, "import c.m201\n");
    let log = lsp.log("heki: the `import-boundaries` contract `no-json-import` judged");
    assert_eq!(log["params"]["type"], 2, "{log}");
    lsp.settle();
    assert!(drain_budget_logs(&mut lsp).is_empty());

    // Breaking the chain brings both contracts back under budget.
    lsp.change(&bridge, 4, "");
    lsp.settle();
    assert!(drain_budget_logs(&mut lsp).is_empty());

    // Reconnecting the chain after recovery logs the warning again.
    lsp.change(&bridge, 5, "def link():\n    import c.m201\n");
    let log = lsp.log("heki: the `import-boundaries` contract `no-json-all` judged");
    assert_eq!(log["params"]["type"], 2, "{log}");
    lsp.settle();
    assert!(drain_budget_logs(&mut lsp).is_empty());

    lsp.stop(true);
}
