//! `heki inspect --states` (prototype) end to end: state candidates, the two cluster variants,
//! the kinds of state, and the exclusions.

mod common;

use common::Project;
use serde_json::Value;

fn states(p: &Project, scope: &str) -> Value {
    let (code, out, err) = p.heki(&["inspect", "--states", scope]);
    assert_eq!(code, 0, "{out}\n{err}");
    serde_json::from_str(&out).unwrap_or_else(|e| panic!("{e}: {out}\n{err}"))
}

fn owner<'v>(v: &'v Value, name: &str) -> &'v Value {
    (v["owners"].as_array().unwrap().iter())
        .find(|o| o["owner"]["name"] == name)
        .unwrap_or_else(|| panic!("no owner {name}: {v:#}"))
}

fn members(clusters: &Value) -> Vec<Vec<String>> {
    (clusters.as_array().unwrap().iter())
        .map(|c| {
            (c["states"].as_array().unwrap().iter())
                .map(|s| s.as_str().unwrap().to_owned())
                .collect()
        })
        .collect()
}

fn state<'v>(o: &'v Value, name: &str) -> &'v Value {
    (o["states"].as_array().unwrap().iter())
        .find(|s| s["name"] == name)
        .unwrap_or_else(|| panic!("no state {name}: {o:#}"))
}

fn left_out(o: &Value, name: &str) -> String {
    (o["left_out"].as_array().unwrap().iter())
        .find(|s| s["name"] == name)
        .map(|s| s["why"].as_str().unwrap().to_owned())
        .unwrap_or_else(|| panic!("{name} not left out: {o:#}"))
}

const JOBS: &str = r#"
from app.errors import mark_failed


class Job:
    def __init__(self, url):
        self.url = url
        self.is_loading = False
        self.has_error = False
        self.retry_count = 0
        self.result = None
        self._session = None
        self._setup()

    def _setup(self):
        self.mode = "fresh"

    @property
    def session(self):
        if self._session is None:
            self._session = object()
        return self._session

    def start(self):
        self.is_loading = True
        self._fetch()

    def _fetch(self):
        try:
            self.result = self.session
        except OSError:
            mark_failed(self)
        finally:
            self.is_loading = False

    def retry(self):
        if self.has_error and self.retry_count < 3:
            self.retry_count += 1
            self.has_error = False
            self.start()

    def render(self):
        if self.is_loading and not self.has_error:
            return "loading"
        if self.mode == "x":
            return "mode"
        return "idle"
"#;

const ERRORS: &str = r#"
from typing import TYPE_CHECKING

if TYPE_CHECKING:
    from app.jobs import Job


def mark_failed(job: "Job"):
    job.has_error = True
"#;

const SHAPES: &str = r#"
from dataclasses import dataclass


@dataclass
class Config:
    debug: bool = False
    verbose: bool = False


def make_config():
    c = Config()
    c.debug = True
    return c


class Pipeline:
    def __init__(self):
        self.done = False
        self.loading = False
        self.pos = 0
        self.items = []
        self.state = "new"
        self.sent = 0
        self._cache = None

    def finish(self):
        self.done = True
        self.loading = False

    def is_done(self):
        return self.done

    def wait(self):
        while not self.done:
            pass

    def label(self):
        return 1 if self.loading else 2

    def step(self):
        self.pos += 1
        if self.pos > 10:
            return None

    def back(self):
        self.pos -= 1

    def add(self, x):
        self.items.append(x)
        if self.items:
            return 1

    def pay(self):
        self.state = "paid"

    def ship(self):
        self.state = "shipped"
        if self.state == "shipped":
            return 1

    def count(self, n):
        self.sent += n

    def cache(self):
        if self._cache is None:
            self._cache = [1]
        return self._cache

    def invalidate(self):
        self._cache = None


class Runner:
    def __init__(self):
        self.started = False
        self.closed = False

    def start(self):
        self.started = True

    def close(self):
        self.closed = True

    def run(self):
        self.start()
        self.close()

    def was_started(self):
        if self.started:
            return 1

    def was_closed(self):
        if self.closed:
            return 2


OFFLINE = False
_client = None


def go_offline():
    global OFFLINE
    OFFLINE = True


def go_online():
    global OFFLINE
    OFFLINE = False


def fetch():
    if OFFLINE:
        return None
    return client()


def client():
    global _client
    if _client is None:
        _client = object()
    return _client
"#;

const TEST: &str = r#"
from app.shapes import Pipeline


def test_pipeline():
    p = Pipeline()
    p.sent = 3
"#;

fn project(name: &str) -> Project {
    let p = Project::new(name);
    p.write("app/__init__.py", "")
        .write("app/jobs.py", JOBS)
        .write("app/errors.py", ERRORS)
        .write("app/shapes.py", SHAPES)
        .write("tests/test_shapes.py", TEST);
    p
}

#[test]
fn flags_tested_together_form_a_cluster_with_writers_through_helpers_and_modules() {
    let p = project("states_jobs");
    let v = states(&p, "app.jobs.Job");
    let job = owner(&v, "app.jobs.Job");
    // `render` tests `is_loading` and `has_error` together, `retry` `has_error` and
    // `retry_count`.
    assert_eq!(
        members(&job["clusters_tested"]),
        [["has_error", "is_loading", "retry_count"]]
    );
    let has_error = state(job, "has_error");
    let writers: Vec<_> = (has_error["writers"].as_array().unwrap().iter())
        .map(|w| {
            (
                w["function"].as_str().unwrap(),
                w["outside_owner"].as_bool().unwrap(),
            )
        })
        .collect();
    assert!(
        writers.contains(&("app.errors.mark_failed", true)),
        "{has_error:#}"
    );
    assert!(
        writers.contains(&("app.jobs.Job.retry", false)),
        "{has_error:#}"
    );
    assert_eq!(has_error["state_kind"], "discrete_flag");
    assert_eq!(state(job, "retry_count")["state_kind"], "numeric_cursor");
    // `start` writes `is_loading` itself and through the private `_fetch`.
    let is_loading = state(job, "is_loading");
    let chains: Vec<_> = (is_loading["writers"].as_array().unwrap().iter())
        .map(|w| {
            (
                w["function"].as_str().unwrap(),
                w["chain"].as_array().unwrap().len(),
            )
        })
        .collect();
    assert!(
        chains.contains(&("app.jobs.Job.start", 1)),
        "{is_loading:#}"
    );
    assert_eq!(job["clusters_tested"][0]["cross_function"], true);
    // Construction (`__init__`, `_setup` called only from it) and lazy initialization.
    assert_eq!(left_out(job, "url"), "no_write_after_construction");
    assert_eq!(left_out(job, "mode"), "no_write_after_construction");
    assert_eq!(left_out(job, "_session"), "lazy_init");
    // `result` is written after construction but never tested.
    assert_eq!(left_out(job, "result"), "not_tested");
}

#[test]
fn written_together_only_through_a_body_and_both_variants() {
    let p = project("states_shapes");
    let v = states(&p, "app.shapes");
    let pipeline = owner(&v, "app.shapes.Pipeline");
    // `finish` writes `done` and `loading` in its body; nothing tests them together.
    assert!(
        members(&pipeline["clusters_tested"]).is_empty(),
        "{pipeline:#}"
    );
    let tw = &pipeline["clusters_tested_or_written"];
    assert_eq!(members(tw), [["done", "loading"]]);
    assert_eq!(tw[0]["only_through_written"], true);
    assert_eq!(tw[0]["written_together"][0]["via"], "body");
    // A numeric cursor, a single explicit state, a reset cache, in-place and test-only writes.
    assert_eq!(state(pipeline, "pos")["state_kind"], "numeric_cursor");
    assert_eq!(
        pipeline["singles_tested"],
        serde_json::json!(["_cache", "pos", "state"])
    );
    assert_eq!(state(pipeline, "_cache")["lazy_with_reset"], true);
    assert_eq!(left_out(pipeline, "items"), "in_place_only");
    assert_eq!(left_out(pipeline, "sent"), "not_tested");
    // A dataclass filled by a factory is construction.
    assert_eq!(
        left_out(owner(&v, "app.shapes.Config"), "debug"),
        "no_write_after_construction"
    );
    // `run` only calls the public `start` and `close`: no written-together edge.
    let runner = owner(&v, "app.shapes.Runner");
    assert!(
        members(&runner["clusters_tested_or_written"]).is_empty(),
        "{runner:#}"
    );
    // Module globals: `OFFLINE` rebound by two functions and tested in a third; `_client`
    // lazily initialized.
    let module = owner(&v, "app.shapes");
    assert_eq!(module["singles_tested"], serde_json::json!(["OFFLINE"]));
    assert_eq!(state(module, "OFFLINE")["kind"], "global");
    assert_eq!(left_out(module, "_client"), "lazy_init");
}

#[test]
fn test_code_writes_and_the_counters() {
    let p = project("states_counters");
    let v = states(&p, "*");
    let c = &v["counters"];
    assert!(c["written"].as_u64().unwrap() >= 10, "{c:#}");
    assert_eq!(c["clusters_tested"], 1, "{c:#}");
    assert_eq!(c["clusters_tested_or_written"], 2, "{c:#}");
    assert_eq!(c["clusters_only_through_written"], 1, "{c:#}");
    assert_eq!(c["left_out"]["lazy_init"], 2, "{c:#}");
    assert_eq!(c["writes_unmatched"], 0, "{c:#}");
    // `sent` is written in a test too: not a state variable, counted as a test write.
    let (code, _, _) = p.heki(&["inspect", "--states", "nothing.here"]);
    assert_eq!(code, 2);
}
