//! What the client is shown follows from the order in which messages arrive and delays end,
//! whatever the time an analysis takes. The server runs in this process, on one thread and a
//! paused clock, so that the tests decide that order.

use super::{Activity, Backend, DEBOUNCE, Doc, EndAtExit, State, Work, lock, serve};
use crate::engine::Selectors;
use heki_rules::project::canonical;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, mpsc};
use tokio::io::{AsyncWriteExt as _, DuplexStream};
use tower_lsp::LspService;
use tower_lsp::lsp_types::Url;

#[test]
fn snapshot_debouncing_captures_only_debouncing_docs_and_shares_text() {
    let mut state = State::default();
    let idle = PathBuf::from("/p/idle.py");
    let active = PathBuf::from("/p/active.py");
    state.docs.insert(
        idle,
        Doc {
            uri: Url::parse("file:///p/idle.py").expect("valid file url"),
            text: Arc::new("idle\n".to_owned()),
            version: 1,
        },
    );
    state.docs.insert(
        active.clone(),
        Doc {
            uri: Url::parse("file:///p/active.py").expect("valid file url"),
            text: Arc::new("active\n".to_owned()),
            version: 2,
        },
    );
    state.debouncing.insert(active.clone());
    let snap = state.snapshot_debouncing();
    assert_eq!(snap.len(), 1);
    assert_eq!(snap[0].path, active);
    assert!(Arc::ptr_eq(&state.docs[&active].text, &snap[0].doc.text));
}

const BLOCKING: &str = "import time\n\n\ndef work():\n    time.sleep(1)\n";
const MOVED: &str = "import time\n\n\n\n\ndef work():\n    time.sleep(1)\n";
const CLEAN: &str = "def work():\n    pass\n";
const CALLER: &str = "from leaf import work\n\n\nasync def top():\n    work()\n";
const NO_CALL: &str = "async def top():\n    pass\n";

/// What a client sends, or `None` while it sends nothing until every delay has ended.
type Step = Option<(&'static str, Value)>;

struct Session {
    client: DuplexStream,
    state: Arc<Mutex<State>>,
    activity: Arc<Activity>,
    /// After one signal the loop gets no processor time, until the next.
    stall: tokio::sync::mpsc::UnboundedSender<()>,
}

impl Session {
    async fn start(root: &Path) -> Self {
        let (service, socket) =
            LspService::new(|client| Backend::new(client, Selectors::default()));
        let (state, activity) = {
            let backend = service.inner();
            (Arc::clone(&backend.state), Arc::clone(&backend.activity))
        };
        let (client, input) = tokio::io::duplex(1 << 20);
        let service = EndAtExit {
            inner: service,
            exit: Arc::default(),
        };
        let (stall, mut stalled) = tokio::sync::mpsc::unbounded_channel();
        tokio::spawn(async move {
            let mut serving = std::pin::pin!(serve(input, tokio::io::sink(), socket, service));
            loop {
                tokio::select! {
                    biased;
                    Some(()) = stalled.recv() => stalled.recv().await,
                    () = &mut serving => return,
                };
            }
        });
        let mut session = Self {
            client,
            state,
            activity,
            stall,
        };
        let root = Url::from_file_path(root).unwrap();
        let given = json!({"id": 1, "method": "initialize",
            "params": {"rootUri": root, "capabilities": {}}});
        session.write(given).await;
        session.step(&Some(("initialized", json!({})))).await;
        session.idle().await;
        session
    }

    async fn write(&mut self, mut message: Value) {
        message["jsonrpc"] = json!("2.0");
        let body = message.to_string();
        let framed = format!("Content-Length: {}\r\n\r\n{body}", body.len());
        self.client.write_all(framed.as_bytes()).await.unwrap();
        run_ready_tasks().await;
    }

    async fn step(&mut self, step: &Step) {
        match step {
            Some((method, params)) => {
                self.write(json!({"method": method, "params": params}))
                    .await;
            }
            None => {
                tokio::time::sleep(DEBOUNCE + DEBOUNCE / 10).await;
                run_ready_tasks().await;
            }
        }
    }

    /// Everything that arrived has had its turn. The clock stands: this thread never waits.
    async fn idle(&self) {
        let activity = Arc::clone(&self.activity);
        let last = tokio::spawn(async move { drop(activity.turn.lock().await) });
        while !last.is_finished() {
            tokio::task::yield_now().await;
        }
    }

    /// The reports shown once the server has done `steps`, each of which finds it idle, or finds
    /// an analysis running from the step `held` on.
    async fn after(&mut self, steps: &[Step], held: Option<usize>) -> Vec<String> {
        let mut running = None;
        for (i, step) in steps.iter().enumerate() {
            if held == Some(i) {
                let (release, released) = mpsc::channel::<()>();
                let (work, state) = (Work::start(&self.activity), Arc::clone(&self.state));
                tokio::spawn(async move {
                    let f = move |_: &mut State| {
                        let _ = released.recv();
                    };
                    drop(Backend::blocking(&work, &state, f).await);
                });
                run_ready_tasks().await;
                running = Some(release);
            }
            self.step(step).await;
            if running.is_none() {
                self.idle().await;
            }
        }
        drop(running);
        self.idle().await;
        self.step(&None).await;
        self.idle().await;
        let state = lock(&self.state);
        let mut shown: Vec<String> = (state.docs.keys())
            .filter_map(|path| Some((path, state.diags.get(path)?)))
            .map(|(path, p)| format!("{} {:?} {:?}", path.display(), p.version, p.diags))
            .collect();
        shown.sort();
        shown
    }
}

/// Let the tasks of the server run until each waits for something else than this thread.
async fn run_ready_tasks() {
    for _ in 0..32 {
        tokio::task::yield_now().await;
    }
}

/// An empty project of the test `name`.
fn project(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("heki_lsp_{name}_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    canonical(&dir).unwrap()
}

/// A message about `path`, with what any of the methods reads. An event says it is deleted, or
/// created when `text` is empty.
fn document(path: &Path, method: &'static str, text: &str) -> Step {
    let uri = Url::from_file_path(path).unwrap();
    let document = json!({"uri": uri, "languageId": "python", "version": 1, "text": text});
    let params = json!({"textDocument": document, "text": text, "contentChanges": [{"text": text}],
        "changes": [{"uri": uri, "type": if text.is_empty() { 1 } else { 3 }}]});
    Some((method, params))
}

/// Messages are analyzed in the order they arrive, and an edit as if it arrived when its delay
/// ended, whatever the server did then and however many they are.
#[tokio::test(start_paused = true)]
async fn an_edit_is_analyzed_as_if_it_arrived_when_its_delay_ended() {
    let [open, change] = ["textDocument/didOpen", "textDocument/didChange"];
    let root = project("order");
    let (top, late) = (root.join("top.py"), root.join("late.py"));
    let (mut opened, mut edits, mut caller) = (Vec::new(), Vec::new(), String::new());
    for i in 0..200 {
        let helper = root.join(format!("helper{i}.py"));
        opened.push(document(&helper, open, BLOCKING));
        edits.push(document(&helper, change, CLEAN));
        caller += &format!("import helper{i}\n\n\nasync def top{i}():\n    helper{i}.work()\n");
    }
    let edit = document(&top, change, &caller);
    let reports = |shown: Vec<String>| -> usize {
        let each = shown.iter().map(|s| s.matches("EFF101").count());
        each.sum()
    };
    let mut session = Session::start(&root).await;
    // The delay of the caller's edit ends after the helpers were opened.
    let mut steps = vec![document(&top, open, NO_CALL), edit.clone()];
    steps.extend(opened);
    steps.push(None);
    assert_eq!(reports(session.after(&steps, Some(2)).await), 200);
    // The delays of the helpers end before the caller's, and before another caller is opened. An
    // edit older than the document changes nothing.
    let mut older = document(&root.join("helper0.py"), change, BLOCKING).unwrap();
    older.1["textDocument"]["version"] = json!(0);
    edits.extend([
        edit,
        Some(older.clone()),
        None,
        document(&late, open, &caller),
    ]);
    assert_eq!(reports(session.after(&edits, Some(0)).await), 0);
    // That older edit has no delay either: nothing is left to do, and no time has passed.
    session.step(&Some(older)).await;
    session.idle().await;
    assert_eq!(session.activity.in_flight.load(Ordering::SeqCst), 0);
    std::fs::remove_dir_all(&root).unwrap();
}

/// Two delays end while the loop does not run, and the handler of the second edit was woken
/// before, by its turn: the first edit is still analyzed first.
#[tokio::test(start_paused = true)]
async fn delays_that_end_unseen_keep_their_order() {
    let [open, change] = ["textDocument/didOpen", "textDocument/didChange"];
    let root = project("unseen");
    let (leaf, top) = (root.join("leaf.py"), root.join("top.py"));
    let mut session = Session::start(&root).await;
    let opened = [
        document(&leaf, open, BLOCKING),
        document(&top, open, NO_CALL),
    ];
    session.after(&opened, None).await;
    session.step(&document(&leaf, change, CLEAN)).await;
    let turn = Arc::clone(&session.activity.turn).lock_owned().await;
    tokio::time::advance(DEBOUNCE / 10).await;
    session.step(&document(&top, change, CALLER)).await;
    session.stall.send(()).unwrap();
    run_ready_tasks().await;
    drop(turn);
    tokio::time::advance(DEBOUNCE * 2).await;
    run_ready_tasks().await;
    session.stall.send(()).unwrap();
    let shown = session.after(&[], None).await;
    std::fs::remove_dir_all(&root).unwrap();
    assert!(shown.iter().all(|s| !s.contains("EFF101")), "{shown:#?}");
}

/// Every two things that can happen to two documents while an analysis runs, a delay ending
/// among them, after the documents were opened and edited in different ways.
#[tokio::test(start_paused = true)]
async fn any_two_messages_end_the_same_whether_an_analysis_runs() {
    let root = project("pairs");
    let (leaf, top) = (root.join("leaf.py"), root.join("top.py"));
    std::fs::write(&leaf, BLOCKING).unwrap();
    std::fs::write(&top, CALLER).unwrap();
    let [open, change, save, close, event] = [
        "textDocument/didOpen",
        "textDocument/didChange",
        "textDocument/didSave",
        "textDocument/didClose",
        "workspace/didChangeWatchedFiles",
    ];
    let mut steps = vec![None, document(&leaf, change, MOVED)];
    steps.extend([open, change, save, close, event].map(|method| document(&leaf, method, CLEAN)));
    steps.extend([change, save, close].map(|method| document(&top, method, CALLER)));
    let before = [
        vec![
            document(&leaf, open, CLEAN),
            document(&top, open, CALLER),
            document(&leaf, change, BLOCKING),
        ],
        vec![
            document(&leaf, open, BLOCKING),
            document(&top, open, NO_CALL),
            document(&top, change, CALLER),
            document(&leaf, change, CLEAN),
        ],
        vec![
            document(&top, open, NO_CALL),
            document(&top, change, CALLER),
            document(&leaf, event, CLEAN),
        ],
    ];
    let forget = [(&leaf, close), (&top, close), (&leaf, event)];
    let forget = forget.map(|(path, method)| document(path, method, ""));
    let mut idle = Session::start(&root).await;
    let mut busy = Session::start(&root).await;
    let mut reports = 0;
    for before in &before {
        for (first, second) in steps.iter().flat_map(|a| steps.iter().map(move |b| (a, b))) {
            let all = [&before[..], &[first.clone(), second.clone()]].concat();
            let expected = idle.after(&all, None).await;
            let shown = busy.after(&all, Some(before.len())).await;
            assert_eq!(shown, expected, "{before:?}, then {first:?} {second:?}");
            reports += usize::from(expected.iter().any(|s| s.contains("EFF101")));
            for session in [&mut idle, &mut busy] {
                session.after(&forget, None).await;
            }
        }
    }
    std::fs::remove_dir_all(&root).unwrap();
    assert!(reports > 50, "{reports} sequences end with a report");
}
