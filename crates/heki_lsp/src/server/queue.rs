//! The one line in which everything the server does waits for its turn.
//!
//! [`State`] is reached only through the jobs of this queue. They run one at a time, in the order
//! they were pushed, and the publications of one are sent before the next one starts. A message
//! is one job, so what it changes and the analysis that follows from it are never apart. Its job
//! is pushed when the protocol loop reads it ([`Arrivals`]); the analysis of a debounced edit is
//! a job of its own, pushed when its delay ends. What the client is shown therefore follows from
//! the order in which messages arrived and delays ended, whatever the time each analysis takes.

use super::{DEBOUNCE, Publish, State, analyze, lock};
use crate::watch::Log;
use rustc_hash::FxHashMap;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker, ready};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::sync::{Notify, oneshot};
use tokio::time::Instant;
use tower_lsp::Client;
use tower_lsp::jsonrpc::Request;

/// What a job has for the client.
pub(super) type Output = (Vec<Publish>, Vec<Log>);

/// How many bytes of messages may wait for their turn before the protocol loop stops reading.
/// The server takes whole documents (`TextDocumentSyncKind::FULL`), so a slow analysis would
/// otherwise collect a copy of the document for every edit made meanwhile. A message that is not
/// read yet has not arrived: delays that end before it is read come before it.
pub(super) const QUEUED_BYTES: usize = 8 << 20;

/// What a message counts for besides the texts it carries.
pub(super) const MESSAGE_BYTES: usize = 1 << 10;

/// Work the server has accepted but not finished (`heki/stats`: `in_flight`, `published`).
///
/// A job counts from the moment its message is read, a debounced edit's analysis from the edit
/// on, until its diagnostics are published. When `in_flight` is 0, nothing more is published
/// until the client sends something new, and the client has seen everything once it has received
/// `published` notifications in total.
#[derive(Default)]
pub(super) struct Activity {
    pub(super) in_flight: AtomicUsize,
    pub(super) published: AtomicU64,
}

/// One unit of accepted work; dropping it (after its publications) ends it.
struct Work(Arc<Activity>);

impl Drop for Work {
    fn drop(&mut self) {
        self.0.in_flight.fetch_sub(1, Ordering::SeqCst);
    }
}

struct Job {
    run: Box<dyn FnOnce(&mut State) -> Output + Send>,
    bytes: usize,
    work: Work,
}

/// The sending side of the line.
#[derive(Clone)]
pub(super) struct Queue {
    jobs: UnboundedSender<Job>,
    delayed: UnboundedSender<(Instant, Job)>,
    pub(super) activity: Arc<Activity>,
    pub(super) room: Arc<Room>,
}

impl Queue {
    /// Start the line of a server with `state`, whose jobs publish to `client`. It ends when
    /// every sending side is gone.
    pub(super) fn start(client: Client, state: State) -> Self {
        let (jobs, line) = unbounded_channel();
        let (delayed, delays) = unbounded_channel();
        let queue = Self {
            jobs: jobs.clone(),
            delayed,
            activity: Arc::default(),
            room: Arc::default(),
        };
        let (activity, room) = (Arc::clone(&queue.activity), Arc::clone(&queue.room));
        tokio::spawn(run_jobs(line, client, state, activity, room));
        tokio::spawn(end_delays(delays, jobs));
        queue
    }

    fn job(&self, bytes: usize, run: impl FnOnce(&mut State) -> Output + Send + 'static) -> Job {
        self.activity.in_flight.fetch_add(1, Ordering::SeqCst);
        Job {
            run: Box::new(run),
            bytes,
            work: Work(Arc::clone(&self.activity)),
        }
    }

    fn push(&self, job: Job) {
        self.room.update(|inside| inside.queued += job.bytes);
        // Once the session has ended, nothing takes the job.
        let _ = self.jobs.send(job);
    }

    /// Queue what a message that carries `text_bytes` of text asks for, with what the checks
    /// that fail on a rule option change in it ([`State::show_failures`]).
    pub(super) fn message(
        &self,
        text_bytes: usize,
        run: impl FnOnce(&mut State) -> Output + Send + 'static,
    ) {
        self.push(self.job(MESSAGE_BYTES + text_bytes, |st| {
            let out = run(st);
            st.show_failures(out)
        }));
    }

    /// Queue the analysis of an edit received now once its debounce has ended.
    pub(super) fn debounced(&self, run: impl FnOnce(&mut State) -> Output + Send + 'static) {
        let job = self.job(0, |st| {
            let out = run(st);
            st.show_failures(out)
        });
        let _ = self.delayed.send((Instant::now() + DEBOUNCE, job));
    }

    /// Queue a question to the state; the answer comes once every job before it has run.
    pub(super) fn ask<T: Send + 'static>(
        &self,
        read: impl FnOnce(&mut State) -> T + Send + 'static,
    ) -> oneshot::Receiver<T> {
        let (answer, answered) = oneshot::channel();
        self.push(self.job(MESSAGE_BYTES, |st| {
            // A cancelled request no longer waits for it.
            let _ = answer.send(read(st));
            Output::default()
        }));
        answered
    }
}

/// Run the jobs of the line, each on the analysis threads ([`analyze`]). A job that panics
/// publishes nothing.
async fn run_jobs(
    mut line: UnboundedReceiver<Job>,
    client: Client,
    state: State,
    activity: Arc<Activity>,
    room: Arc<Room>,
) {
    let state = Arc::new(Mutex::new(state));
    while let Some(Job { run, bytes, work }) = line.recv().await {
        room.update(|inside| inside.queued -= bytes);
        let state = Arc::clone(&state);
        let (pubs, logs) = analyze(move || run(&mut lock(&state)))
            .await
            .unwrap_or_default();
        send(&client, &activity, pubs, logs).await;
        drop(work);
    }
}

/// Queue each delayed job when its delay ends. The delays are equally long, so they end in the
/// order of the edits that started them.
async fn end_delays(mut delays: UnboundedReceiver<(Instant, Job)>, jobs: UnboundedSender<Job>) {
    while let Some((end, job)) = delays.recv().await {
        tokio::time::sleep_until(end).await;
        let _ = jobs.send(job);
    }
}

/// Log `logs` and send `pubs`. A file published twice in one batch (re-analyzed again after the
/// files it affected) goes out once, with its latest diagnostics.
async fn send(client: &Client, activity: &Activity, pubs: Vec<Publish>, logs: Vec<Log>) {
    for log in logs {
        client
            .log_message(log.level, format!("heki: {}", log.text))
            .await;
    }
    let latest: FxHashMap<PathBuf, usize> = (pubs.iter().enumerate())
        .map(|(i, p)| (p.path.clone(), i))
        .collect();
    for (_, p) in (pubs.into_iter().enumerate()).filter(|(i, p)| latest[&p.path] == *i) {
        client
            .publish_diagnostics(p.uri, p.diagnostics, p.version)
            .await;
        activity.published.fetch_add(1, Ordering::SeqCst);
    }
}

/// Whether the protocol loop may read the next message.
#[derive(Default)]
pub(super) struct Room(Mutex<Inside>);

#[derive(Default)]
struct Inside {
    /// The bytes of the messages in the line ([`QUEUED_BYTES`]).
    queued: usize,
    /// The handler of the message read last has not run yet, so its place is not taken.
    starting: bool,
    /// The protocol loop, waiting for room.
    reader: Option<Waker>,
}

impl Room {
    fn update(&self, change: impl FnOnce(&mut Inside)) {
        let mut inside = lock(&self.0);
        change(&mut inside);
        if let Some(reader) = inside.reader.take() {
            reader.wake();
        }
    }

    #[cfg(test)]
    pub(super) fn queued(&self) -> usize {
        lock(&self.0).queued
    }

    fn poll_ready(&self, cx: &Context<'_>) -> Poll<()> {
        let mut inside = lock(&self.0);
        if inside.starting || inside.queued >= QUEUED_BYTES {
            inside.reader = Some(cx.waker().clone());
            return Poll::Pending;
        }
        Poll::Ready(())
    }
}

/// The service as the protocol loop calls it, one message after the other: the next message is
/// read once the handler of this one has taken its place in the line and the line has room. The
/// session ends at the `exit` notification: tower-lsp stops serving only at the next message or
/// the end of stdin, and a client may keep stdin open after `exit`.
pub(super) struct Arrivals<S> {
    pub(super) inner: S,
    pub(super) room: Arc<Room>,
    pub(super) exit: Arc<Notify>,
}

impl<S> tower_service::Service<Request> for Arrivals<S>
where
    S: tower_service::Service<Request>,
    S::Future: Unpin + Send + 'static,
    S::Response: Send,
    S::Error: Send,
{
    type Response = S::Response;
    type Error = S::Error;
    type Future = Pin<Box<dyn Future<Output = Result<S::Response, S::Error>> + Send>>;

    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        ready!(self.room.poll_ready(cx));
        self.inner.poll_ready(cx)
    }

    fn call(&mut self, request: Request) -> Self::Future {
        let exit = request.method() == "exit";
        self.room.update(|inside| inside.starting = true);
        let mut handled = self.inner.call(request);
        if exit {
            self.exit.notify_one();
        }
        let room = Arc::clone(&self.room);
        Box::pin(async move {
            // A handler queues its job before it waits for anything.
            let first = std::future::poll_fn(|cx| Poll::Ready(Pin::new(&mut handled).poll(cx)));
            let first = first.await;
            room.update(|inside| inside.starting = false);
            match first {
                Poll::Ready(response) => response,
                Poll::Pending => handled.await,
            }
        })
    }
}
