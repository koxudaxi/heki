//! What the client is shown follows from the order in which messages arrived and delays ended
//! ([`super::queue`]), whatever the time each analysis takes. The tests drive a server in this
//! process, on one thread and a paused clock, so that they decide that order.

use super::queue::{Arrivals, Output, QUEUED_BYTES, Queue};
use super::{Backend, DEBOUNCE, serve};
use crate::engine::Selectors;
use heki_rules::project::canonical;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::sync::mpsc;
use tokio::io::AsyncWriteExt as _;
use tower_lsp::lsp_types::Url;
use tower_lsp::{LanguageServer as _, LspService};

/// The files of the project, each importing from those before it.
const FILES: [&str; 3] = ["leaf.py", "mid.py", "top.py"];

/// The texts a step gives a file: with the blocking call or the call to the module before it,
/// without, with it on other lines, and one that does not parse.
fn text(file: usize, variant: usize) -> &'static str {
    [
        [
            "import time\n\n\ndef work(x):\n    time.sleep(1)\n",
            "def work(x):\n    return x\n",
            "# moved\n# down\nimport time\n\n\ndef work(x):\n    time.sleep(1)\n",
            "def work(:\n",
        ],
        [
            "from leaf import work\n\n\ndef middle(x):\n    work(x)\n",
            "def middle(x):\n    return x\n",
            "# moved\nfrom leaf import work\n\n\ndef middle(x):\n    work(x)\n",
            "def middle(:\n",
        ],
        [
            "from leaf import work\nfrom mid import middle\n\n\nasync def top(x):\n    middle(x)\n    work(x)\n",
            "from mid import middle\n\n\nasync def top(x):\n    middle(x)\n",
            "# moved\nfrom leaf import work\n\n\nasync def top(x):\n    work(x)\n",
            "async def top(:\n",
        ],
    ][file][variant]
}

/// One thing that happens to a server.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Step {
    Initialized,
    Open(usize, usize),
    Change(usize, usize),
    /// The editor writes the document to the disk.
    Save(usize),
    Close(usize),
    /// The file is written, or deleted, outside the editor.
    Write(usize, usize),
    Delete(usize),
    /// The folder above the project, or the project itself, joins or leaves the workspace.
    AddFolder(bool),
    RemoveFolder(bool),
    /// Time passes: every delay that runs ends, or half of a delay.
    Wait,
    HalfWait,
}

/// A server, and what the client knows of it.
struct Session {
    service: LspService<Backend>,
    outer: PathBuf,
    root: PathBuf,
    version: i32,
    open: BTreeMap<usize, String>,
    folders: BTreeSet<bool>,
}

/// An analysis that runs until this is dropped.
struct Held(#[allow(dead_code)] mpsc::Sender<()>);

impl Held {
    fn start(queue: &Queue) -> Self {
        let (release, released) = mpsc::channel();
        queue.message(0, move |_| {
            let _ = released.recv();
            Output::default()
        });
        Self(release)
    }
}

fn params<T: serde::de::DeserializeOwned>(value: Value) -> T {
    serde_json::from_value(value).unwrap()
}

impl Session {
    /// A server that got `initialize` for the project in `outer`.
    async fn start(outer: &Path, folders: &BTreeSet<bool>) -> Self {
        let (service, _) = LspService::new(|client| Backend::new(client, Selectors::default()));
        let session = Self {
            service,
            outer: outer.to_path_buf(),
            root: outer.join("project"),
            version: 0,
            open: BTreeMap::new(),
            folders: folders.clone(),
        };
        let named: Vec<Value> = folders.iter().map(|&f| session.folder(f)).collect();
        let given = json!({"workspaceFolders": named, "capabilities": {}});
        session.backend().initialize(params(given)).await.unwrap();
        session
    }

    fn backend(&self) -> &Backend {
        self.service.inner()
    }

    fn folder(&self, outer: bool) -> Value {
        let path = if outer { &self.outer } else { &self.root };
        json!({"uri": Url::from_file_path(path).unwrap(), "name": ""})
    }

    fn uri(&self, name: &str) -> Url {
        Url::from_file_path(self.root.join(name)).unwrap()
    }

    /// The disk changes in its turn, as when nothing waits.
    fn on_disk(&self, name: &str, text: Option<&str>) {
        let (path, text) = (self.root.join(name), text.map(str::to_owned));
        self.backend().queue.message(0, move |_| {
            match text {
                Some(text) => std::fs::write(path, text).unwrap(),
                None => drop(std::fs::remove_file(path)),
            }
            Output::default()
        });
    }

    async fn watched(&self, name: &str, kind: u32) {
        let changes = json!({"changes": [{"uri": self.uri(name), "type": kind}]});
        (self.backend())
            .did_change_watched_files(params(changes))
            .await;
    }

    async fn step(&mut self, step: Step) {
        self.version += 1;
        let version = self.version;
        match step {
            Step::Initialized => self.backend().initialized(params(json!({}))).await,
            Step::Open(file, variant) => {
                let text = text(file, variant);
                self.open.insert(file, text.to_owned());
                let document = json!({"uri": self.uri(FILES[file]), "languageId": "python",
                    "version": version, "text": text});
                (self.backend())
                    .did_open(params(json!({"textDocument": document})))
                    .await;
            }
            Step::Change(file, variant) => {
                let text = text(file, variant);
                self.open.insert(file, text.to_owned());
                let given = json!({"contentChanges": [{"text": text}],
                    "textDocument": {"uri": self.uri(FILES[file]), "version": version}});
                self.backend().did_change(params(given)).await;
            }
            Step::Save(file) => {
                self.on_disk(FILES[file], Some(&self.open[&file]));
                self.save(FILES[file], Some(&self.open[&file])).await;
            }
            Step::Close(file) => {
                self.open.remove(&file);
                let given = json!({"textDocument": {"uri": self.uri(FILES[file])}});
                self.backend().did_close(params(given)).await;
            }
            Step::Write(file, variant) => {
                self.on_disk(FILES[file], Some(text(file, variant)));
                self.watched(FILES[file], 2).await;
            }
            Step::Delete(file) => {
                self.on_disk(FILES[file], None);
                self.watched(FILES[file], 3).await;
            }
            Step::AddFolder(folder) => {
                self.folders.insert(folder);
                let event = json!({"added": [self.folder(folder)], "removed": []});
                (self.backend())
                    .did_change_workspace_folders(params(json!({"event": event})))
                    .await;
            }
            Step::RemoveFolder(folder) => {
                self.folders.remove(&folder);
                let event = json!({"added": [], "removed": [self.folder(folder)]});
                (self.backend())
                    .did_change_workspace_folders(params(json!({"event": event})))
                    .await;
            }
            Step::Wait => pass(DEBOUNCE).await,
            Step::HalfWait => pass(DEBOUNCE / 2).await,
        }
    }

    async fn save(&self, name: &str, text: Option<&str>) {
        let given = json!({"textDocument": {"uri": self.uri(name)}, "text": text});
        self.backend().did_save(params(given)).await;
    }

    /// Everything queued has run. No time passes: the clock stands while a task can run.
    async fn idle(&self) {
        let mut answered = self.backend().queue.ask(|_| ());
        while answered.try_recv().is_err() {
            tokio::task::yield_now().await;
        }
    }

    /// What the client is shown for each file, and how many publications it took.
    async fn shown(&self) -> (BTreeMap<PathBuf, String>, u64) {
        self.idle().await;
        let mut shown = self.backend().queue.ask(|st| {
            (st.diags.iter())
                .map(|(path, p)| (path.clone(), format!("{:?} {:?}", p.version, p.diags)))
                .collect()
        });
        let shown = loop {
            match shown.try_recv() {
                Ok(shown) => break shown,
                Err(_) => tokio::task::yield_now().await,
            }
        };
        let published = &self.backend().queue.activity.published;
        (shown, published.load(Ordering::SeqCst))
    }

    /// Close every document and give the files `steps` wrote or deleted their first text again.
    async fn forget(&mut self, steps: &[Step]) {
        for file in 0..FILES.len() {
            if self.open.contains_key(&file) {
                self.step(Step::Close(file)).await;
            }
            if (steps.iter()).any(|step| match *step {
                Step::Save(f) | Step::Write(f, _) | Step::Delete(f) => f == file,
                _ => false,
            }) {
                self.step(Step::Write(file, 0)).await;
            }
        }
        self.version = 0;
        self.idle().await;
    }

    /// What the open documents show once a save has refreshed every file.
    async fn refreshed(&self) -> BTreeMap<PathBuf, String> {
        self.save("other.py", None).await;
        let (shown, _) = self.shown().await;
        let of = |file: &usize| {
            let path = self.root.join(FILES[*file]);
            // The version says which edit it was, and a new server counts its own.
            let diags = (shown.get(&path)).map_or("[]", |text| text.split_once(' ').unwrap().1);
            (path.clone(), diags.to_owned())
        };
        self.open.keys().map(of).collect()
    }
}

/// `time` passes, and the analyses of the edits whose delay has ended are queued.
/// The timer counts whole milliseconds, so a delay may end within the one after it.
async fn pass(time: std::time::Duration) {
    tokio::time::advance(time + std::time::Duration::from_millis(1)).await;
    run_ready_tasks().await;
}

/// Let the tasks of the server run until each waits for something else than this thread.
async fn run_ready_tasks() {
    for _ in 0..32 {
        tokio::task::yield_now().await;
    }
}

/// An empty directory of the test `name`, with a project in it.
fn project(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("heki_lsp_{name}_{}", std::process::id()));
    std::fs::create_dir_all(dir.join("project")).unwrap();
    canonical(&dir).unwrap()
}

/// A server for the project in `dir`, whose files have their first text.
async fn start(dir: &Path) -> Session {
    for (file, name) in FILES.iter().enumerate() {
        std::fs::write(dir.join("project").join(name), text(file, 0)).unwrap();
    }
    std::fs::write(dir.join("project/other.py"), "").unwrap();
    Session::start(dir, &BTreeSet::from([false])).await
}

impl Session {
    /// Do `steps`, with an analysis running from before the step `held.start` to after the step
    /// `held.end - 1`; each other step finds the server idle. Then let every delay end.
    async fn perform(&mut self, steps: &[Step], held: &Range<usize>) {
        let mut running = None;
        for (i, &step) in steps.iter().enumerate() {
            if i == held.start && !held.is_empty() {
                running = Some(Held::start(&self.backend().queue));
                run_ready_tasks().await;
            }
            self.step(step).await;
            run_ready_tasks().await;
            if i + 1 == held.end {
                running = None;
            }
            if running.is_none() {
                self.idle().await;
            }
        }
        self.step(Step::Wait).await;
    }
}

/// `steps` end the same whether they find the server idle or an analysis running, and once
/// everything is refreshed, the open documents show what a new server shows for them. Returns
/// what they ended with.
async fn check(dir: &Path, steps: &[Step], held: Range<usize>) -> BTreeMap<PathBuf, String> {
    let mut idle = start(dir).await;
    idle.perform(steps, &(0..0)).await;
    let expected = idle.shown().await;
    let mut busy = start(dir).await;
    busy.perform(steps, &held).await;
    assert_eq!(busy.shown().await, expected, "{steps:?}, held {held:?}");

    let refreshed = busy.refreshed().await;
    // Without a folder, `initialize` takes the current directory.
    let folders = if busy.folders.is_empty() {
        BTreeSet::from([false])
    } else {
        busy.folders.clone()
    };
    let mut fresh = Session::start(dir, &folders).await;
    fresh.step(Step::Initialized).await;
    if busy.folders.is_empty() {
        fresh.step(Step::RemoveFolder(false)).await;
    }
    for (&file, text) in &busy.open {
        let uri = fresh.uri(FILES[file]);
        let document = json!({"uri": uri, "languageId": "python", "version": 1, "text": text});
        (fresh.backend())
            .did_open(params(json!({"textDocument": document})))
            .await;
    }
    fresh.open = busy.open.clone();
    assert_eq!(
        refreshed,
        fresh.refreshed().await,
        "{steps:?}, held {held:?}"
    );
    expected.0
}

/// Whether a client can do `steps`, one after the other.
fn possible(steps: &[Step]) -> bool {
    let mut open: BTreeSet<usize> = BTreeSet::new();
    let mut folders = BTreeSet::from([false]);
    let mut initialized = 0;
    steps.iter().all(|step| match *step {
        Step::Open(file, _) => open.insert(file),
        Step::Change(file, _) | Step::Save(file) => open.contains(&file),
        Step::Close(file) => open.remove(&file),
        Step::AddFolder(folder) => folders.insert(folder),
        Step::RemoveFolder(folder) => folders.remove(&folder),
        Step::Initialized => {
            initialized += 1;
            true
        }
        _ => true,
    }) && initialized == 1
}

/// Every two things that can happen to the documents and files while an analysis runs, a delay
/// ending among them, after documents were opened and edited in different ways. Two servers do
/// all of it, one of them always idle, and forget the documents between two sequences.
#[tokio::test(start_paused = true)]
async fn any_two_messages_end_the_same_whether_an_analysis_runs() {
    use Step::{Change, Close, Delete, HalfWait, Initialized, Open, Save, Wait, Write};
    let dir = project("pairs");
    let mut steps = vec![Wait];
    for file in [0, 2] {
        steps.extend([Open(file, 1), Change(file, 1), Save(file)]);
        steps.extend([Close(file), Write(file, 1), Delete(file)]);
    }
    let before: [&[Step]; 3] = [
        &[],
        &[Open(0, 1), Open(1, 0), Open(2, 0), Change(0, 0)],
        &[
            Open(0, 0),
            Open(2, 1),
            Change(2, 0),
            HalfWait,
            Change(0, 1),
            HalfWait,
        ],
    ];
    let mut idle = start(&dir).await;
    idle.step(Initialized).await;
    let mut busy = Session::start(&dir, &idle.folders).await;
    busy.step(Initialized).await;
    let mut reports = 0;
    for before in before {
        for (first, second) in steps.iter().flat_map(|a| steps.iter().map(move |b| (a, b))) {
            let all = [before, &[*first, *second]].concat();
            if !possible(&[&[Initialized], &all[..]].concat()) {
                continue;
            }
            idle.perform(&all, &(0..0)).await;
            let expected = idle.shown().await;
            idle.forget(&all).await;
            busy.perform(&all, &(before.len()..all.len())).await;
            assert_eq!(
                busy.shown().await,
                expected,
                "{before:?}, then {first:?} {second:?}"
            );
            busy.forget(&all).await;
            let reported = |text: &String| text.contains("EFF101");
            reports += usize::from(expected.0.values().any(reported));
        }
    }
    assert!(
        reports > 100,
        "{reports} of the sequences end with a report"
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Messages that arrive during one analysis, with the number of reports `top.py` ends with, and
/// what the workspace folders and the first load add to them.
#[tokio::test(start_paused = true)]
async fn messages_end_the_same_whether_an_analysis_runs() {
    use Step::{AddFolder, Change, Close, Delete, Initialized, Open, RemoveFolder, Save, Wait};
    let dir = project("messages");
    let sequences: [(&[Step], Range<usize>, usize); 5] = [
        // A module is opened before the delay of the edit that imports it ends. The call through
        // `mid.py` shows once a save has refreshed that file.
        (
            &[
                Initialized,
                Delete(0),
                Open(2, 1),
                Change(2, 0),
                Open(0, 0),
                Wait,
            ],
            4..6,
            1,
        ),
        // An edit whose delay has ended is analyzed although a newer one arrives.
        (
            &[
                Initialized,
                Open(0, 1),
                Change(0, 0),
                Wait,
                Open(2, 0),
                Change(0, 2),
            ],
            3..6,
            2,
        ),
        // A save brings a file back that was reported as deleted before it.
        (
            &[
                Initialized,
                Open(2, 0),
                Open(0, 0),
                Delete(0),
                Save(0),
                Close(0),
            ],
            3..6,
            2,
        ),
        // The edits made before the first load, and a close while it runs.
        (
            &[
                Open(2, 0),
                Open(0, 0),
                Change(0, 1),
                Initialized,
                Close(0),
                Wait,
            ],
            2..6,
            2,
        ),
        // The folder of the documents leaves the workspace while another one joins it.
        (
            &[
                Initialized,
                Open(2, 1),
                Change(2, 0),
                AddFolder(true),
                RemoveFolder(false),
            ],
            2..5,
            0,
        ),
    ];
    for (steps, held, reports) in sequences {
        assert!(possible(steps));
        let shown = check(&dir, steps, held).await;
        let top = &shown[&dir.join("project/top.py")];
        assert_eq!(top.matches("EFF101").count(), reports, "{steps:?}: {top}");
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

struct Random(u64);

impl Random {
    /// A number below `n` (a linear congruential generator).
    fn below(&mut self, n: usize) -> usize {
        self.0 = (self.0.wrapping_mul(0x5851_F42D_4C95_7F2D)).wrapping_add(0x1405_7B7E_F767_814F);
        usize::try_from(self.0 >> 33).unwrap() % n
    }

    fn step(&mut self) -> Step {
        let (file, variant) = (self.below(3), self.below(4));
        match self.below(20) {
            0..3 => Step::Open(file, variant),
            3..8 => Step::Change(file, variant),
            8..10 => Step::Save(file),
            10..12 => Step::Close(file),
            12 => Step::Write(file, variant),
            13 => Step::Delete(file),
            14 => Step::AddFolder(variant < 2),
            15 => Step::RemoveFolder(variant < 2),
            16..18 => Step::Wait,
            _ => Step::HalfWait,
        }
    }
}

/// Random sequences, `HEKI_LSP_SEQUENCES` of them, from the seed `HEKI_LSP_SEED` on.
#[tokio::test(start_paused = true)]
async fn random_messages_end_the_same_whether_an_analysis_runs() {
    let number = |name: &str| std::env::var(name).ok().and_then(|n| n.parse().ok());
    let first = number("HEKI_LSP_SEED").unwrap_or(0);
    let count = number("HEKI_LSP_SEQUENCES").unwrap_or(10);
    let dir = project(&format!("random_{first}"));
    for seed in first..first + count {
        let mut random = Random(seed);
        let mut steps: Vec<Step> = Vec::new();
        let length = 4 + random.below(10);
        let initialized = random.below(8).saturating_sub(5);
        while steps.len() < length {
            if steps.len() == initialized {
                steps.push(Step::Initialized);
            }
            let step = random.step();
            let mut all = steps.clone();
            all.push(step);
            if !all.contains(&Step::Initialized) {
                all.push(Step::Initialized);
            }
            if possible(&all) {
                steps.push(step);
            }
        }
        let start = random.below(steps.len());
        let end = start + 1 + random.below(steps.len() - start);
        check(&dir, &steps, start..end).await;
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

/// The protocol loop reads on while an analysis runs, however many requests wait for their
/// answer, until the documents in the line fill it, and takes the rest once the line moves on.
/// Nothing is left of the server when the client is gone.
#[tokio::test(start_paused = true)]
async fn the_loop_stops_reading_when_the_line_is_full() {
    const MIB: usize = 1 << 20;
    let (service, socket) = LspService::new(|client| Backend::new(client, Selectors::default()));
    let queue = service.inner().queue.clone();
    let service = Arrivals {
        room: Arc::clone(&queue.room),
        inner: service,
        exit: Arc::default(),
    };
    // The loop finds several messages at once.
    let (mut client, input) = tokio::io::duplex(4 * MIB);
    let serving = tokio::spawn(serve(input, tokio::io::sink(), service, socket));

    let uri = Url::from_file_path(std::env::temp_dir().join("a.py")).unwrap();
    let position = json!({"line": 0, "character": 0});
    let mut messages = vec![json!({"id": 0, "method": "initialize",
        "params": {"capabilities": {}}})];
    for id in 1..9 {
        messages.push(
            json!({"id": id, "method": "textDocument/codeAction", "params": {
            "textDocument": {"uri": uri}, "context": {"diagnostics": []},
            "range": {"start": position, "end": position}}}),
        );
    }
    let document = json!({"uri": uri, "languageId": "python", "version": 0, "text": ""});
    messages.push(json!({"method": "textDocument/didOpen",
        "params": {"textDocument": document}}));
    for version in 1..=20 {
        messages.push(json!({"method": "textDocument/didChange", "params": {
            "textDocument": {"uri": uri, "version": version},
            "contentChanges": [{"text": "#".repeat(MIB)}]}}));
    }

    let held = Held::start(&queue);
    let mut sent = 0;
    let mut sending = Box::pin(async {
        for mut message in messages {
            message["jsonrpc"] = json!("2.0");
            let body = message.to_string();
            let framed = format!("Content-Length: {}\r\n\r\n{body}", body.len());
            client.write_all(framed.as_bytes()).await.unwrap();
            sent += 1;
        }
    });
    let blocked = tokio::time::timeout(DEBOUNCE, &mut sending).await;
    assert!(blocked.is_err());
    let queued = queue.room.queued();
    assert!(
        (QUEUED_BYTES..QUEUED_BYTES + MIB + MIB / 2).contains(&queued),
        "{queued}"
    );

    drop(held);
    sending.await;
    assert_eq!(sent, 30);
    drop(client);
    serving.await.unwrap();
    let versions = queue.ask(|st| st.docs.values().map(|doc| doc.version).collect());
    let versions: Vec<i32> = versions.await.unwrap();
    assert_eq!((versions, queue.room.queued()), (vec![20], 0));

    let left = Arc::downgrade(&queue.room);
    drop(queue);
    while left.upgrade().is_some() {
        tokio::time::sleep(DEBOUNCE).await;
    }
}
