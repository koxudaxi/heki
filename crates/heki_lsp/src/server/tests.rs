use super::{Activity, Backend, DEBOUNCE, Doc, EndAtExit, State, Work, serve};
use crate::engine::Selectors;
use heki_rules::project::canonical;
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;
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
    state.generation.insert(active.clone(), 1);
    let snap = state.snapshot_debouncing();
    assert_eq!(snap.len(), 1);
    assert_eq!(snap[0].path, active);
    assert_eq!(snap[0].generation, 1);
    assert!(Arc::ptr_eq(&state.docs[&active].text, &snap[0].doc.text));
}

async fn send(client: &mut DuplexStream, message: Value) {
    let body = message.to_string();
    let framed = format!("Content-Length: {}\r\n\r\n{body}", body.len());
    client.write_all(framed.as_bytes()).await.unwrap();
}

/// Let the server read what was sent and finish the work it asks for. The clock is paused: it
/// moves on only when nothing is left to run on the runtime's one thread.
async fn settle(activity: &Activity) {
    loop {
        tokio::time::sleep(Duration::from_millis(1)).await;
        if activity.in_flight.load(Ordering::SeqCst) == 0 {
            return;
        }
    }
}

/// An edit whose debounce ends while an analysis runs is analyzed after every message that
/// arrived before the debounce ended, however many they are: here with the helpers it imports,
/// opened in the meantime, already in the index.
#[tokio::test(start_paused = true)]
async fn an_edit_is_analyzed_after_the_messages_that_arrived_before_its_debounce_ended() {
    const HELPERS: usize = 8;
    let dir = std::env::temp_dir().join(format!("heki_lsp_turns_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let dir = canonical(&dir).unwrap();
    let caller = dir.join("caller.py");
    std::fs::write(&caller, "").unwrap();
    let uri = |name: &str| Url::from_file_path(dir.join(name)).unwrap();
    let open = |name: &str, text: &str| {
        json!({"jsonrpc": "2.0", "method": "textDocument/didOpen", "params": {"textDocument":
            {"uri": uri(name), "languageId": "python", "version": 1, "text": text}}})
    };

    let (service, socket) = LspService::new(|client| Backend::new(client, Selectors::default()));
    let state = Arc::clone(&service.inner().state);
    let activity = Arc::clone(&service.inner().activity);
    let service = EndAtExit {
        inner: service,
        exit: Arc::default(),
    };
    let (mut client, input) = tokio::io::duplex(1 << 20);
    let serving = tokio::spawn(serve(input, tokio::io::sink(), service, socket));
    for message in [
        json!({"jsonrpc": "2.0", "id": 1, "method": "initialize",
            "params": {"rootUri": uri(""), "capabilities": {}}}),
        json!({"jsonrpc": "2.0", "method": "initialized", "params": {}}),
        open("caller.py", ""),
    ] {
        send(&mut client, message).await;
        settle(&activity).await;
    }

    let imports: String = (0..HELPERS)
        .map(|i| format!("from helper{i} import wait{i}\n"))
        .collect();
    let calls: String = (0..HELPERS).map(|i| format!("    wait{i}()\n")).collect();
    let edited = format!("{imports}\n\nasync def handler():\n{calls}");
    send(
        &mut client,
        json!({"jsonrpc": "2.0", "method": "textDocument/didChange", "params": {
            "textDocument": {"uri": uri("caller.py"), "version": 2},
            "contentChanges": [{"text": edited}]}}),
    )
    .await;
    tokio::time::sleep(Duration::from_millis(1)).await;

    // An analysis that runs until the test releases it.
    let (release, released) = std::sync::mpsc::channel::<()>();
    let work = Work::start(&activity);
    let held = Arc::clone(&state);
    tokio::spawn(async move {
        let (_, _gate) = Backend::blocking(&work, &held, |_| {
            move |_: &mut State| released.recv().unwrap()
        })
        .await;
    });
    tokio::time::sleep(Duration::from_millis(1)).await;
    for i in 0..HELPERS {
        let blocking = format!("import time\n\n\ndef wait{i}():\n    time.sleep(1)\n");
        send(&mut client, open(&format!("helper{i}.py"), &blocking)).await;
    }
    tokio::time::sleep(DEBOUNCE).await;
    release.send(()).unwrap();
    settle(&activity).await;

    let shown: Vec<String> = (state.lock().await.diags[&caller].diags.iter())
        .map(|d| d.rule_code.to_string())
        .collect();
    assert_eq!(shown, ["EFF101"; HELPERS]);
    // The loop ends with its input.
    drop(client);
    serving.await.unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
}
