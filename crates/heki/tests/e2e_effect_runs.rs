//! Where what a call does counts, and for whom, end to end through the real binary: a library
//! function an API runs, a coroutine and a lazy iterator, a function the configuration declares,
//! and the object a function changes.

mod common;

use common::{Project, heki_command};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::process::Stdio;

/// Each function of `app.core` (whose source is `core`) that `expected` names has the reasons
/// it gives (none: `pure`), in the verdict of `heki inspect` and in the reports of a `pure`
/// boundary over that function alone. `rest` is more configuration.
fn assert_reasons(name: &str, rest: &str, core: &str, expected: &[(&str, &str)]) -> Project {
    let p = Project::new(name);
    assert_reasons_in(&p, rest, core, expected);
    p
}

/// [`assert_reasons`] with the file `beside` in the project.
fn assert_reasons_beside(
    name: &str,
    (path, text): (&str, &str),
    core: &str,
    expected: &[(&str, &str)],
) {
    let p = Project::new(name);
    p.write(path, text);
    assert_reasons_in(&p, "", core, expected);
}

fn assert_reasons_in(p: &Project, rest: &str, core: &str, expected: &[(&str, &str)]) {
    let mut config = String::from("[lint]\nselect = [\"EFF201\"]\n");
    for (function, _) in expected {
        config.push_str(&format!(
            "\n[[effect-boundaries]]\nname = \"{function}\"\nscopes = [\"app.core.{function}\"]\n\
             forbid = [\"pure\"]\n"
        ));
    }
    p.write("app/__init__.py", "")
        .write("app/core.py", core)
        .write("heki.toml", &format!("{config}\n{rest}"));
    let functions = inspected(p);
    let said: BTreeMap<&str, Vec<&str>> = (functions.iter())
        .map(|f| {
            let because = f["purity"]["because"].as_array().unwrap();
            let name = f["function"]["qualname"].as_str().unwrap();
            (name, because.iter().map(|b| b.as_str().unwrap()).collect())
        })
        .collect();
    // The change of a parameter is listed, and every reason has its place.
    for f in &functions {
        let changed = f["changes"]["params"].as_array().unwrap();
        let mutates = said[f["function"]["qualname"].as_str().unwrap()].contains(&"mutates-params");
        assert!(!mutates || !changed.is_empty(), "{f:#}");
        let mut listed = f["purity"]["evidence"]
            .as_array()
            .unwrap()
            .iter()
            .chain(changed);
        assert!(listed.all(|at| at["at"]["line"].is_u64()), "{f:#}");
    }
    let (code, stdout, stderr) = p.check(&["--output-format", "json"]);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    let reports: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let mut reported: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for report in &reports {
        let target = report["target"].as_str().unwrap();
        let (function, reason) = target.split_once(':').unwrap();
        reported.entry(function).or_default().insert(reason);
    }
    let wrong: Vec<String> = (expected.iter())
        .filter_map(|(function, reasons)| {
            let inspect = &said[function];
            let boundary = reported.remove(function).unwrap_or_default();
            let agree = boundary == inspect.iter().copied().collect();
            (inspect.join(" ") != *reasons || !agree)
                .then(|| format!("(\"{function}\", \"{}\"), {boundary:?}", inspect.join(" ")))
        })
        .collect();
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// What `heki inspect` says of the functions of `app.core`.
fn inspected(p: &Project) -> Vec<Value> {
    p.write("names.txt", "app.core.*\n");
    let names = std::fs::File::open(p.dir.join("names.txt")).unwrap();
    let out = heki_command()
        .args(["inspect", "-", "--output-format", "json"])
        .current_dir(&p.dir)
        .stdin(Stdio::from(names))
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(0), "{said}");
    serde_json::from_slice(&out.stdout).unwrap()
}

/// A library function an API runs does what a call of it does. A process changes its own copy
/// of the state, and what it reads and sends still happens.
#[test]
fn a_library_function_does_the_same_called_or_run_by_an_api() {
    let core = r#"import asyncio
import locale
import os
import warnings
from concurrent.futures import ProcessPoolExecutor, ThreadPoolExecutor

import requests

LOG = []


def called():
    os.chdir("/tmp")


def by_a_builtin(paths):
    list(map(os.chdir, paths))


def on_a_thread(pool: ThreadPoolExecutor):
    pool.submit(os.chdir, "/tmp")


def in_a_process(pool: ProcessPoolExecutor):
    pool.submit(os.chdir, "/tmp")


def variable(pool: ThreadPoolExecutor):
    pool.submit(os.putenv, "KEY", "value")


def variable_in_a_process(pool: ProcessPoolExecutor):
    pool.submit(os.putenv, "KEY", "value")


def fetch_in_a_process(pool: ProcessPoolExecutor):
    pool.submit(requests.get, "https://example.com")


async def locale_read():
    await asyncio.to_thread(locale.setlocale, locale.LC_ALL)


async def locale_set():
    await asyncio.to_thread(locale.setlocale, locale.LC_ALL, "C")


def prints(items):
    list(map(print, items))


def warns(items):
    list(map(warnings.warn, items))


def appends(items):
    list(map(LOG.append, items))


def appends_in_a_process(pool: ProcessPoolExecutor):
    pool.submit(LOG.append, 1)


def appends_through_a_name(item):
    add = LOG.append
    add(item)
"#;
    assert_reasons(
        "runs_library_functions",
        "",
        core,
        &[
            ("called", "global-state"),
            ("by_a_builtin", "global-state"),
            ("on_a_thread", "global-state thread_start"),
            ("in_a_process", "subprocess"),
            ("variable", "thread_start writes-environment-variables"),
            ("variable_in_a_process", "subprocess"),
            ("fetch_in_a_process", "net subprocess"),
            ("locale_read", "thread_start"),
            ("locale_set", "global-state thread_start"),
            ("prints", "output"),
            ("warns", "output"),
            ("appends", "global-state"),
            ("appends_in_a_process", "subprocess"),
            ("appends_through_a_name", "global-state"),
        ],
    );
}

/// A coroutine, a generator and a lazy iterator do what they do where they are made: nothing
/// tells when the one that gets them runs them. One nothing reads does nothing.
#[test]
fn a_coroutine_and_a_lazy_iterator_count_where_they_run() {
    let core = r#"import asyncio
import contextlib
import os

LOG = []


async def work():
    LOG.append(1)


async def awaited():
    await work()


async def awaited_later():
    waiting = work()
    return await waiting


async def gathered():
    await asyncio.gather(work(), work())


async def gathered_from_a_list():
    await asyncio.gather(*[work() for _ in range(2)])


async def scheduled():
    asyncio.create_task(work())


def driven():
    asyncio.run(work())


def dropped():
    work()


def handed_back():
    return work()


async def awaits_what_is_handed_back():
    await handed_back()


async def drops_what_is_handed_back():
    handed_back()


def thread_handed_back():
    return asyncio.to_thread(os.chdir, "/tmp")


async def awaits_the_thread():
    await thread_handed_back()


def add():
    LOG.append(1)


def thread_of_ours_handed_back():
    return asyncio.to_thread(add)


async def awaits_the_thread_of_ours():
    await thread_of_ours_handed_back()


async def thread_awaited_later():
    waiting = asyncio.to_thread(len, [])
    return await waiting


async def thread_gathered():
    await asyncio.gather(asyncio.to_thread(len, []))


async def thread_never_started():
    asyncio.to_thread(len, [])


def numbers():
    LOG.append(1)
    yield 1


def stepped():
    return next(numbers())


def first(items):
    return next(items)


def stepped_by_another():
    return first(numbers())


def stepped_by_a_method():
    items = numbers()
    items.send(None)


def unpacked():
    return [*numbers()]


def numbers_of_another():
    return numbers()


def steps_what_it_is_handed():
    return next(numbers_of_another())


async def limited(waiting):
    return await asyncio.wait_for(waiting, 1)


async def awaited_by_another():
    await limited(work())


@contextlib.asynccontextmanager
async def entered():
    LOG.append(1)
    yield


async def enters():
    async with entered():
        pass


def hands_the_manager():
    return entered()


async def enters_what_it_is_handed():
    async with hands_the_manager():
        pass


async def never_enters():
    entered()


@contextlib.contextmanager
def opened():
    LOG.append(1)
    yield


def hands_the_opened():
    return opened()


def opens_what_it_is_handed():
    with hands_the_opened():
        pass


def sorted_items():
    return sorted(numbers())


def enumerated():
    return [i for i, _ in enumerate(numbers())]


def never_stepped(paths):
    map(os.chdir, paths)


def stepped_elsewhere(paths):
    return map(os.chdir, paths)
"#;
    let p = assert_reasons(
        "runs_coroutines",
        "",
        core,
        &[
            ("work", "global-state"),
            ("awaited", "global-state"),
            ("awaited_later", "global-state"),
            ("gathered", "global-state"),
            ("gathered_from_a_list", "global-state"),
            ("scheduled", "global-state task_start"),
            ("driven", "global-state wait"),
            ("dropped", ""),
            ("handed_back", "global-state"),
            ("awaits_what_is_handed_back", "global-state"),
            ("drops_what_is_handed_back", "global-state"),
            ("thread_handed_back", "global-state thread_start"),
            ("awaits_the_thread", "global-state thread_start"),
            ("thread_of_ours_handed_back", "global-state thread_start"),
            ("awaits_the_thread_of_ours", "global-state thread_start"),
            ("thread_awaited_later", "thread_start"),
            ("thread_gathered", "thread_start"),
            ("thread_never_started", ""),
            ("numbers", "global-state"),
            ("stepped", "global-state"),
            ("first", ""),
            ("stepped_by_another", "global-state"),
            ("stepped_by_a_method", "global-state unresolved-calls"),
            ("unpacked", "global-state"),
            ("numbers_of_another", "global-state"),
            ("steps_what_it_is_handed", "global-state"),
            ("limited", ""),
            ("awaited_by_another", "global-state"),
            ("enters", "global-state"),
            ("hands_the_manager", "global-state"),
            ("enters_what_it_is_handed", "global-state"),
            ("never_enters", ""),
            ("hands_the_opened", "global-state"),
            ("opens_what_it_is_handed", "global-state"),
            ("sorted_items", "global-state"),
            ("enumerated", "global-state"),
            ("never_stepped", ""),
            ("stepped_elsewhere", "global-state"),
        ],
    );
    // The list of starts says when each runs.
    let functions = inspected(&p);
    let runs = |name: &str| -> Vec<(String, String)> {
        let function = (functions.iter()).find(|f| f["function"]["qualname"] == name);
        let starts = function.unwrap()["starts"].as_array().unwrap();
        let text = |v: &Value| v.as_str().unwrap().to_owned();
        (starts.iter())
            .map(|s| (text(&s["party"]), text(&s["runs"])))
            .collect()
    };
    let one = |party: &str, runs: &str| vec![(party.to_owned(), runs.to_owned())];
    assert_eq!(runs("thread_handed_back"), one("thread", "called"));
    assert_eq!(runs("awaits_the_thread"), one("thread", "awaited"));
    assert_eq!(runs("scheduled"), one("task", "awaited"));
}

/// What runs later, and what no name of a function holds, is for the effect boundaries alone: the
/// rules that follow an exception up to the entry point, the owners of a method, and what a second
/// attempt repeats, read the same calls and changes beside a boundary as without.
#[test]
fn a_boundary_changes_no_report_of_another_rule() {
    let p = Project::new("runs_beside");
    p.write("app/__init__.py", "").write(
        "app/core.py",
        r#"import asyncio
import json
import sys
import threading
import time
from contextlib import closing

from playwright.sync_api import Browser


class Store:
    def save(self):
        return json.loads(sys.argv[1])


async def main():
    return json.loads(sys.argv[2])


def called():
    return json.loads(sys.argv[3])


def kept():
    return json.loads(sys.argv[4])


def numbers():
    yield json.loads(sys.argv[5])


KEPT = [[0]]


def printed(names):
    print(names)
    for _, item in enumerate(KEPT):
        item.append(names)
    return [n for n in names if n]


def prints_twice(names):
    found = printed(names)
    if not found:
        found = printed([n.strip() for n in names])
    return found


def slow(name):
    time.sleep(1)
    return name


async def filters(names):
    return list(filter(slow, names))


async def dumps(names):
    return json.dumps(names, default=slow)


def closes_later(browser: Browser):
    return closing(browser)


async def makes_a_manager(browser: Browser):
    return closes_later(browser)


if __name__ == "__main__":
    asyncio.run(main())
    called()
    threading.Thread(target=kept).start()
    threading.Thread(target=Store().save).start()
    next(numbers())
"#,
    );
    let lint = "[lint]\nselect = [\"EFF101\", \"EFF121\", \"EFF124\", \"MUT204\", \"EFF201\"]\n\n[[call-owners]]\n\
                targets = [\"app.core.Store.save\"]\nallowed-callers = [\"app.owners.*\"]\nreferences = \"calls\"\n";
    let boundary =
        "\n[[effect-boundaries]]\nname = \"all\"\nscopes = [\"*\"]\nforbid = [\"pure\"]\n";
    let reports = |config: &str| {
        p.write("heki.toml", config);
        let (_, stdout, stderr) = p.check(&["--output-format", "json"]);
        let all: Vec<Value> = serde_json::from_str(&stdout).expect(&stderr);
        let (ours, others): (Vec<Value>, Vec<Value>) =
            (all.into_iter()).partition(|r| r["rule_code"] == "EFF201");
        (ours.len(), others)
    };
    let (none, without) = reports(lint);
    let (some, beside) = reports(&format!("{lint}{boundary}"));
    assert!(none == 0 && some > 0, "{none} {some}");
    let lines: Vec<(&str, u64)> = (without.iter())
        .map(|r| {
            (
                r["rule_code"].as_str().unwrap(),
                r["line"].as_u64().unwrap(),
            )
        })
        .collect();
    let expected = [
        ("EFF101", 55),
        ("EFF121", 21),
        ("EFF124", 45),
        ("MUT204", 74),
    ];
    assert_eq!(BTreeSet::from_iter(lines), BTreeSet::from(expected));
    assert_eq!(beside, without);
}

/// A function a library object or an event loop keeps does what it does for the function that
/// hands it over. One in a thread object that nothing starts does nothing, one in a process
/// changes its own copy of the state.
#[test]
fn a_function_a_library_keeps_counts_where_it_is_handed_over() {
    let core = r#"import asyncio
import atexit
import contextlib
import multiprocessing
import os
import threading

import anyio.abc
from asgiref.sync import sync_to_async

LOG = []


def work():
    LOG.append(1)


async def later():
    LOG.append(1)


class Job:
    def __init__(self):
        self.done = []

    def run(self):
        self.done.append(1)
        LOG.append(1)

    def starts_itself(self):
        try:
            threading.Thread(target=self.run).start()
        except RuntimeError:
            self.done.clear()


def starts_a_new_job():
    job = Job()
    threading.Thread(target=job.run).start()
    return job


def on_a_thread():
    threading.Thread(target=work).start()


def library_function():
    threading.Thread(target=os.chdir, args=("/tmp",)).start()


def bound_method():
    threading.Thread(target=LOG.append, args=(1,)).start()


def on_a_timer():
    timer = threading.Timer(1, work)
    timer.start()


def in_a_process():
    multiprocessing.Process(target=work).start()


def removes_in_a_process():
    multiprocessing.Process(target=os.remove, args=("x",)).start()


def never_started():
    threading.Thread(target=work)


def makes_the_thread():
    return threading.Thread(target=work)


@sync_to_async
def offloaded():
    LOG.append(1)


async def runs_the_offloaded(group: anyio.abc.TaskGroup):
    group.start_soon(offloaded)


def starts_the_thread():
    makes_the_thread().start()


async def on_the_loop():
    asyncio.get_running_loop().call_soon(work)


async def in_a_group(group: anyio.abc.TaskGroup):
    group.start_soon(later)


async def coroutine_no_one_awaits():
    asyncio.get_running_loop().call_soon(later)


def at_the_exit():
    atexit.register(work)


def at_the_end_of_the_block():
    with contextlib.ExitStack() as stack:
        stack.callback(work)


def unknown(callback):
    threading.Thread(target=callback).start()
"#;
    assert_reasons(
        "runs_kept_functions",
        "",
        core,
        &[
            (
                "Job.starts_itself",
                "global-state thread_start mutates-params",
            ),
            ("starts_a_new_job", "global-state thread_start"),
            ("on_a_thread", "global-state thread_start"),
            ("library_function", "global-state thread_start"),
            ("bound_method", "global-state thread_start"),
            ("on_a_timer", "global-state thread_start"),
            ("in_a_process", "subprocess"),
            ("removes_in_a_process", "fs subprocess"),
            ("never_started", ""),
            ("makes_the_thread", "global-state thread_start"),
            ("starts_the_thread", "global-state thread_start"),
            ("runs_the_offloaded", "global-state task_start"),
            ("on_the_loop", "global-state"),
            ("in_a_group", "global-state task_start"),
            ("coroutine_no_one_awaits", ""),
            ("at_the_exit", "global-state"),
            ("at_the_end_of_the_block", "global-state"),
            ("unknown", "thread_start unresolved-calls"),
        ],
    );
}

/// A function the configuration declares does what its entry says, in place of what its body
/// does where the entry hides it, for its callers and for the list of starts.
#[test]
fn a_declared_function_does_what_its_entry_says() {
    let core = r#"import requests

LOG = []


def net():
    pass


def calls_net():
    net()


def starts():
    pass


def calls_starts():
    starts()


def excluded():
    requests.get("https://example.com")


def calls_excluded():
    excluded()


def excluded_state():
    LOG.append(1)


def calls_excluded_state():
    excluded_state()
"#;
    let rest = r#"[[ecosystem]]
symbol = "app.core.net"
effects = ["net"]

[[ecosystem]]
symbol = "app.core.excluded"
excluded = true

[[ecosystem]]
symbol = "app.core.excluded_state"
excluded = true
"#;
    assert_reasons(
        "runs_declared",
        rest,
        core,
        &[
            ("net", "net"),
            ("calls_net", "net"),
            ("excluded", ""),
            ("calls_excluded", ""),
            ("excluded_state", "global-state"),
            ("calls_excluded_state", "global-state"),
        ],
    );
}

/// The object a change is made to decides whose state it is: one the function makes, one it is
/// passed, one a module or a class holds, or one heki cannot place.
#[test]
fn a_change_is_judged_by_the_object_changed() {
    let core = r#"import json
import os
import sys as system
from concurrent.futures import ProcessPoolExecutor
from os import environb

LOG = [0]


def find():
    return LOG


def fresh():
    return [0]


def changes_the_kept():
    kept, new = find(), fresh()
    kept[0] = 1
    return new


def changes_the_new():
    kept, new = find(), fresh()
    new[0] = 1
    return kept


class Table:
    rows = [0]
    level = 0

    @classmethod
    def item(cls):
        cls.rows[0] = 1

    @classmethod
    def attribute(cls):
        cls.level = 1

    def own(self):
        self.level = 1


def through_the_class():
    Table.item()


def makes_one():
    table = Table()
    table.own()
    return table


def mutate(items: list):
    items.append(1)


def relay(items: list):
    mutate(items)


def relays_the_kept():
    relay(LOG)


def relays_a_new_one():
    relay([])


def relays_in_a_process(pool: ProcessPoolExecutor):
    pool.submit(relay, LOG)


def local_import():
    import sys

    sys.path.append("x")


def local_name():
    from sys import path

    path.append("x")


def named_import():
    system.path.append("x")


def other_state_of_os():
    os.supports_fd.clear()


def variable():
    environb[b"KEY"] = b"value"


def puts():
    os.putenv("KEY", "value")


def unsets():
    os.unsetenv("KEY")


if os.name == "nt":

    def defined_twice():
        find()[0] = 1

else:

    def defined_twice():
        find()[0] = 1


def parses(text):
    data = json.loads(text)
    data["seen"] = 1
    return data


class Holder:
    def __init__(self):
        self.items: list = []


KEPT = Holder()


def holder() -> Holder:
    return KEPT


def changes_below():
    holder().items.append(1)


def rebinds_below():
    holder().items = []
"#;
    assert_reasons(
        "runs_changed_objects",
        "",
        core,
        &[
            ("changes_the_kept", "global-state"),
            ("changes_the_new", ""),
            ("Table.item", "global-state mutates-params"),
            ("Table.attribute", "global-state mutates-params"),
            ("Table.own", "mutates-params"),
            ("through_the_class", "global-state"),
            ("makes_one", ""),
            ("mutate", "mutates-params"),
            ("relay", "mutates-params"),
            ("relays_the_kept", "global-state"),
            ("relays_a_new_one", ""),
            ("relays_in_a_process", "subprocess"),
            ("local_import", "global-state"),
            ("local_name", "global-state"),
            ("named_import", "global-state"),
            ("other_state_of_os", "global-state"),
            ("variable", "reads-environment writes-environment-variables"),
            ("puts", "writes-environment-variables"),
            ("unsets", "writes-environment-variables"),
            ("defined_twice", "global-state"),
            ("parses", ""),
            ("changes_below", "global-state"),
            ("rebinds_below", "global-state"),
        ],
    );
}

/// What the standard library's calls do, where the default rules have nothing to say of them:
/// the waits of a task, the child processes, the modules that do I/O, and the streams a call is
/// handed.
#[test]
fn the_catalog_says_what_the_standard_library_does() {
    let core = r#"import argparse
import asyncio
import json
import multiprocessing
import os
import sqlite3
import urllib.request
import zipfile


async def waits_for_a_lock(lock: asyncio.Lock):
    async with lock:
        pass


async def acquires(gate: asyncio.Semaphore):
    await gate.acquire()


async def waits_for_an_event(event: asyncio.Event):
    await event.wait()


async def takes(queue: asyncio.Queue):
    return await queue.get()


async def meets(barrier: asyncio.Barrier):
    await barrier.wait()


async def is_told(condition: asyncio.Condition):
    await condition.wait()


def looks(event: asyncio.Event):
    return event.is_set()


def retrieves():
    urllib.request.urlretrieve("https://example.com", "page.html")


def copies(source: sqlite3.Connection, target: sqlite3.Connection):
    source.backup(target)


def manager():
    multiprocessing.Manager()


def child(job):
    multiprocessing.Process(target=job).start()


def pool():
    multiprocessing.Pool()


def shell():
    os.popen("ls")


def signals(pid):
    os.kill(pid, 9)


def asks():
    return input()


def loads(stream):
    return json.load(stream)


def parses_arguments(parser: argparse.ArgumentParser):
    return parser.parse_args(["-v"])


def archive(name):
    return zipfile.is_zipfile(name)


def makes_a_task(coroutine):
    return asyncio.ensure_future(coroutine)


def wraps(coroutine):
    return makes_a_task(coroutine)


def has_a_future(future: asyncio.Future):
    return asyncio.ensure_future(future)


def makes_a_future(loop: asyncio.AbstractEventLoop):
    return asyncio.ensure_future(loop.create_future())


async def result():
    return 1


def coroutine():
    return result()


def schedules_the_coroutine():
    return asyncio.ensure_future(coroutine())
"#;
    assert_reasons(
        "runs_catalog",
        "",
        core,
        &[
            ("waits_for_a_lock", "wait"),
            ("acquires", "wait"),
            ("waits_for_an_event", "wait"),
            ("takes", "wait"),
            ("meets", "wait"),
            ("is_told", "wait"),
            ("looks", ""),
            ("retrieves", "unknown:urllib.request"),
            ("copies", "db"),
            ("manager", "subprocess"),
            ("child", "subprocess unresolved-calls"),
            ("pool", "subprocess"),
            ("shell", "subprocess"),
            ("signals", "subprocess"),
            ("asks", "output fs"),
            ("loads", "fs"),
            ("parses_arguments", "output"),
            ("archive", "fs"),
            ("makes_a_task", "task_start"),
            ("wraps", "task_start"),
            ("has_a_future", ""),
            ("makes_a_future", ""),
            ("schedules_the_coroutine", "task_start"),
        ],
    );
}

/// A stream a function is handed is a file as far as heki knows, and the streams of the process
/// are the output and a file. CSV over text in memory does nothing.
#[test]
fn a_stream_is_a_file_unless_it_is_in_memory() {
    let core = r#"import csv
import io
import sys
from typing import IO, TextIO


def writes(out: TextIO, text):
    out.write(text)


def reads(source: IO[str]):
    return [line for line in source]


def writes_the_output(text):
    sys.stdout.write(text)


def writes_through_a_name(text):
    out = sys.stderr
    out.write(text)


def reads_the_input():
    return [line for line in sys.stdin]


def writes_rows(out: TextIO, rows):
    csv.writer(out).writerows(rows)


def rows_as_text(rows):
    out = io.StringIO()
    csv.writer(out).writerows(rows)
    return out.getvalue()


def table_as_text(rows):
    out = io.StringIO()
    table = csv.DictWriter(out, ["a"])
    table.writeheader()
    table.writerows(rows)
    return out.getvalue()


def rows_of(source: TextIO):
    return list(csv.reader(source))


def rows_of_text(text):
    return list(csv.reader(io.StringIO(text)))
"#;
    assert_reasons(
        "runs_streams",
        "",
        core,
        &[
            ("writes", "fs"),
            ("reads", "fs"),
            ("writes_the_output", "output"),
            ("writes_through_a_name", "output"),
            ("reads_the_input", "fs"),
            ("writes_rows", "fs"),
            ("rows_as_text", ""),
            ("table_as_text", ""),
            ("rows_of", "fs"),
            ("rows_of_text", ""),
        ],
    );
}

/// A lazy directory listing reads the directory for the function that makes it, whoever iterates
/// it. One nothing iterates reads none.
#[test]
fn a_directory_listing_counts_where_it_is_made() {
    let core = r#"import glob
from pathlib import Path


def lists(root: Path):
    return root.glob("*")


def iterates(root: Path):
    return list(lists(root))


def names(root: Path):
    return [p.name for p in root.glob("*")]


def count(items):
    return sum(1 for _ in items)


def hands_on(root: Path):
    return count(root.glob("*"))


def keeps(root: Path):
    return [root.glob("*")]


def drops(root: Path):
    root.glob("*")


async def listed(pattern):
    return glob.iglob(pattern)


def parent(root: Path):
    found = root.glob("*")
    found.close()
"#;
    assert_reasons(
        "runs_listings",
        "",
        core,
        &[
            ("lists", "fs"),
            ("iterates", "fs"),
            ("names", "fs"),
            ("count", ""),
            ("hands_on", "fs"),
            ("keeps", "fs"),
            ("drops", ""),
            ("listed", "fs"),
            ("parent", ""),
        ],
    );
}

/// An object a call hands back is whose it was: the one a coroutine, a generator, or a context
/// manager gives, one below a new container, and one of the caller's own argument. An item put
/// in a container is judged as what it is, by the key it is under.
#[test]
fn an_object_a_call_hands_back_is_whose_it_was() {
    let core = r#"import asyncio
import contextlib
from collections import deque


class Node:
    def __init__(self, n=0):
        self.n = n
        self.children: list["Node"] = []


KEPT = Node()
NODES = [KEPT]


async def find():
    return KEPT


async def make():
    return Node()


async def awaits_the_kept():
    node = await find()
    node.n = 1


async def awaits_a_new_one():
    node = await make()
    node.n = 1


async def gathers():
    _, node = await asyncio.gather(make(), find())
    node.n = 1


async def in_a_task():
    node = await asyncio.create_task(find())
    node.n = 1


@contextlib.contextmanager
def opened(node):
    yield node


def enters_the_kept():
    with opened(KEPT) as node:
        node.n = 1


def enters_a_new_one():
    with opened(Node()) as node:
        node.n = 1


def each(nodes):
    for node in nodes:
        yield node


def loops_over_the_kept():
    for node in each(NODES):
        node.n = 1


def loops_over_new_ones():
    for node in each([Node()]):
        node.n = 1


def active():
    return [node for node in NODES if node.n]


def made(count):
    return [Node(i) for i in range(count)]


def mark(nodes):
    for node in nodes:
        node.n = 1


def marks_active():
    mark(active())


def marks_sorted():
    mark(sorted(NODES, key=lambda node: node.n))


def marks_new_ones():
    mark(made(3))


def fills_active():
    active().append(Node())


def pick(nodes: list[Node]):
    return next((node for node in nodes if node.n), None)


def changes_the_picked(nodes: list[Node]):
    pick(nodes).n = 1


def changes_a_picked_new_one():
    nodes = made(3)
    pick(nodes).n = 1
    return nodes


def pair():
    return KEPT, Node()


def changes_the_first():
    first, _ = pair()
    first.n = 1


def walks(root: Node):
    todo = deque([root])
    while todo:
        node = todo.popleft()
        node.n = 1
        todo.extend(node.children)


def by_number(nodes: list[Node]) -> dict[int, list[Node]]:
    found: dict[int, list[Node]] = {}
    for node in nodes:
        found.setdefault(node.n, []).append(node)
    return found


def marks_groups(nodes: list[Node]):
    for group in by_number(nodes).values():
        mark(group)


def one_of(first: Node, second: Node):
    (first if second.n else second).n = 1


def fills_its_own(node: Node):
    context = {"node": node, "errors": []}
    context["errors"].append(1)
    return context


def fills_the_given(node: Node):
    context = {}
    context["node"] = node
    context["errors"] = []
    context["node"].n = 1
    return context


def copies(rows: list[dict]):
    found = [dict(row) for row in rows]
    for row in found:
        row["seen"] = True
    return found


class Shelf:
    def __init__(self):
        self.nodes: list[Node] = []

    @property
    def shared(self) -> list[Node]:
        return NODES

    @property
    def first(self):
        return self.nodes[0]


def by_a_property():
    Shelf().shared.append(Node())


def by_a_property_of_a_new_one():
    shelf = Shelf()
    shelf.nodes.append(Node())
    shelf.first.n = 1
    return shelf


def by_a_property_of(shelf: Shelf):
    shelf.first.n = 1
"#;
    assert_reasons(
        "runs_handed_back",
        "",
        core,
        &[
            ("awaits_the_kept", "global-state"),
            ("awaits_a_new_one", ""),
            ("gathers", "global-state"),
            ("in_a_task", "global-state task_start"),
            ("enters_the_kept", "global-state"),
            ("enters_a_new_one", ""),
            ("loops_over_the_kept", "global-state"),
            ("loops_over_new_ones", ""),
            ("marks_active", "global-state"),
            ("marks_sorted", "global-state"),
            ("marks_new_ones", ""),
            ("fills_active", "unresolved-calls"),
            ("changes_the_picked", "mutates-params"),
            ("changes_a_picked_new_one", ""),
            ("changes_the_first", "global-state"),
            ("walks", "mutates-params"),
            ("marks_groups", "mutates-params"),
            ("one_of", "mutates-params"),
            ("fills_its_own", ""),
            ("fills_the_given", "mutates-params"),
            ("copies", ""),
            ("by_a_property", "global-state"),
            ("by_a_property_of_a_new_one", ""),
            ("by_a_property_of", "mutates-params"),
        ],
    );
}

/// A function of the scopes reports nothing for what its callers hand it, and the search of a
/// caller does not enter it: the caller that hands it global state reports the change.
#[test]
fn a_change_of_what_a_caller_hands_on_is_the_callers() {
    let p = Project::new("runs_scope_callees");
    p.write("app/__init__.py", "")
        .write(
            "app/core.py",
            r#"from concurrent.futures import ProcessPoolExecutor

ITEMS = [[0]]


def marks(items: list[list[int]]):
    for _, item in enumerate(items):
        item.append(1)


def relays(items: list[list[int]]):
    marks(items)


def fills(items: list[list[int]]):
    items.append([1])


def hands_the_kept():
    relays(ITEMS)


def hands_a_copy():
    relays(list(ITEMS))


def fills_the_kept():
    fills(ITEMS)


def fills_a_copy():
    fills(list(ITEMS))


def hands_new_ones():
    relays([[0]])


def in_a_process(pool: ProcessPoolExecutor):
    pool.submit(relays, ITEMS)
"#,
        )
        .write(
            "heki.toml",
            "[lint]\nselect = [\"EFF201\"]\n\n[[effect-boundaries]]\nname = \"all\"\n\
             scopes = [\"app.core.*\"]\nforbid = [\"global-state\"]\n",
        );
    let (_, stdout, stderr) = p.check(&["--output-format", "json"]);
    let reports: Vec<Value> = serde_json::from_str(&stdout).expect(&stderr);
    let said: Vec<&str> = (reports.iter())
        .map(|r| r["message"].as_str().unwrap())
        .map(|m| m.split(", which").next().unwrap())
        .collect();
    assert_eq!(
        said,
        [
            "`hands_the_kept` changes global state (`ITEMS` via `app.core.relays`)",
            "`hands_a_copy` changes global state (`ITEMS` via `app.core.relays`)",
            "`fills_the_kept` changes global state (`ITEMS` via `app.core.fills`)",
        ]
    );
}

/// What holds an object is known through each way to put it there and to take it out again: an
/// attribute, a key, a slice, an unpacked iterable, a copy, and the library's functions that
/// hand out what they are handed.
#[test]
fn an_object_is_found_through_what_holds_it() {
    let core = r#"import copy
import functools
import itertools


class Node:
    def __init__(self, n=0):
        self.n = n
        self.children: list["Node"] = []


KEPT = Node()
NODES = [KEPT]
SEEN = []


def by_setattr():
    holder = Node()
    setattr(holder, "kept", KEPT)
    holder.kept.n = 1


def by_getattr(name):
    getattr(NODES, name)[0] = 1


def by_vars():
    holder = Node()
    holder.kept = KEPT
    vars(holder)["kept"].n = 1


def by_an_attribute():
    holder = Node()
    holder.kept = KEPT
    holder.other = Node()
    holder.kept.n = 1


def by_another_attribute():
    holder = Node()
    holder.kept = KEPT
    holder.other = Node()
    holder.other.n = 1
    return holder


def by_a_keyword():
    found = dict(kept=KEPT, other=Node())
    found["kept"].n = 1


def by_another_keyword():
    found = dict(kept=KEPT, other=Node())
    found["other"].n = 1
    return found


def by_dict_of(others: dict[str, Node]):
    found = dict(others, new=Node())
    found["old"].n = 1


def by_update():
    found = {}
    found.update({"a": KEPT}, b=Node())
    found["a"].n = 1


def by_update_unpacked(others: dict[str, Node]):
    found = {}
    found.update(**others)
    found["a"].n = 1


def by_setdefault():
    found = {}
    found.setdefault("a", KEPT).n = 1


def by_a_default():
    found = {}
    found.get("a", KEPT).n = 1


def by_append():
    found = []
    found.append(KEPT)
    found[0].n = 1


def by_extend():
    found = []
    found.extend(NODES)
    found[0].n = 1


def by_adding_in_place():
    found = []
    found += NODES
    found[0].n = 1


def by_adding():
    found = [Node()] + NODES
    found[1].n = 1


def by_a_slice(nodes: list[Node]):
    nodes[1:][0].n = 1


def by_a_slice_of_its_own(nodes: list[Node]):
    nodes[1:].append(Node())


def by_a_slice_of_the_unknown(nodes):
    nodes[1:][0].n = 1


def into_a_slice():
    found = [Node()]
    found[0:1] = NODES
    found[0].n = 1


def by_unpacking():
    found = [*NODES]
    found[0].n = 1


def by_unpacking_a_mapping(others: dict[str, Node]):
    found = {**others}
    found["a"].n = 1


def by_a_position():
    pair = (KEPT, Node())
    pair[0].n = 1


def by_another_position():
    pair = (KEPT, Node())
    pair[1].n = 1
    return pair


def by_a_copy():
    found = copy.copy(NODES)
    found[0].n = 1


def by_a_copy_of_its_own():
    found = copy.copy(NODES)
    found.append(Node())
    return found


def by_a_deep_copy():
    found = copy.deepcopy(NODES)
    found[0].n = 1
    return found


def by_the_largest():
    max(NODES, key=lambda node: node.n).n = 1


def by_reducing():
    functools.reduce(lambda a, b: a, NODES).n = 1


def by_filtering():
    for node in filter(lambda node: node.n, NODES):
        node.n = 1


def by_chaining():
    for node in itertools.chain.from_iterable([NODES]):
        node.n = 1


def by_repeating():
    for node in itertools.repeat(KEPT, 2):
        node.n = 1


@functools.lru_cache
def cached(n):
    return Node(n)


def by_a_cached_result():
    cached(1).n = 2


class Shelf:
    @functools.cached_property
    def node(self):
        return Node()


def by_a_cached_property():
    shelf = Shelf()
    shelf.node.n = 1
    return shelf


def by_a_cached_property_of(shelf: Shelf):
    shelf.node.n = 1


def replaced(f):
    return lambda: KEPT


@replaced
def decorated():
    return Node()


def by_a_decorated():
    decorated().n = 1


def yields_from():
    yield from NODES


def by_a_delegating_generator():
    for node in yields_from():
        node.n = 1


def remembers(item, seen: list = SEEN):
    seen.append(item)


def by_a_default_global():
    remembers(1)


def packs(*args, **kwargs):
    kwargs["a"] = 1
    return args, kwargs


def by_what_is_packed(*nodes: Node):
    nodes[0].n = 1


def by_a_bound_method(items: list[int], new: list[int]):
    list(map(items.append, new))


def by_a_generator_expression():
    list(node.children.append(node) for node in NODES)


def by_a_comprehension():
    return [node.children.append(1) for node in [Node()]]
"#;
    assert_reasons(
        "runs_holders",
        "",
        core,
        &[
            ("by_setattr", "global-state"),
            ("by_getattr", "global-state"),
            ("by_vars", "global-state"),
            ("by_an_attribute", "global-state"),
            ("by_another_attribute", ""),
            ("by_a_keyword", "global-state"),
            ("by_another_keyword", ""),
            ("by_dict_of", "mutates-params"),
            ("by_update", "global-state"),
            ("by_update_unpacked", "mutates-params"),
            ("by_setdefault", "global-state"),
            ("by_a_default", "global-state"),
            ("by_append", "global-state"),
            ("by_extend", "global-state"),
            ("by_adding_in_place", "global-state"),
            ("by_adding", "global-state"),
            ("by_a_slice", "mutates-params"),
            ("by_a_slice_of_its_own", ""),
            ("by_a_slice_of_the_unknown", "mutates-params"),
            ("into_a_slice", "global-state"),
            ("by_unpacking", "global-state"),
            ("by_unpacking_a_mapping", "mutates-params"),
            ("by_a_position", "global-state"),
            ("by_another_position", ""),
            ("by_a_copy", "global-state"),
            ("by_a_copy_of_its_own", ""),
            ("by_a_deep_copy", ""),
            ("by_the_largest", "global-state"),
            ("by_reducing", "global-state"),
            ("by_filtering", "global-state"),
            ("by_chaining", "global-state"),
            ("by_repeating", "global-state"),
            ("by_a_cached_result", "global-state"),
            ("by_a_cached_property", ""),
            ("by_a_cached_property_of", "mutates-params"),
            ("by_a_decorated", "global-state"),
            ("by_a_delegating_generator", "global-state"),
            ("by_a_default_global", "global-state"),
            ("packs", ""),
            ("by_what_is_packed", "mutates-params"),
            ("by_a_bound_method", "mutates-params"),
            ("by_a_generator_expression", "global-state"),
            ("by_a_comprehension", ""),
        ],
    );
}

/// A store on every way to a read leaves nothing else under its key: the read gives what the
/// store put there, not what the object came with.
#[test]
fn a_store_replaces_what_the_object_held() {
    let core = r#"import copy
from operator import attrgetter


class Row:
    def __init__(self):
        self.tags: list[int] = []

    @property
    def used(self):
        self.reads = 1
        return 1


class Table:
    row: Row

    @property
    def new(self) -> Row:
        return Row()


def replaced(orig: dict[str, list[int]]):
    draft = dict(orig)
    draft["tags"] = []
    draft["tags"].append(1)
    return draft


def replaced_attribute(orig: Row):
    draft = copy.copy(orig)
    draft.tags = []
    draft.tags.append(1)
    return draft


def replaced_before_a_branch(orig: dict[str, list[int]], n: int):
    draft = dict(orig)
    draft["tags"] = []
    if n:
        draft["tags"].append(n)
    return draft


def replaced_in_a_loop(rows: list[dict[str, list[int]]]):
    out = []
    for row in rows:
        draft = dict(row)
        draft["tags"] = []
        draft["tags"].append(1)
        out.append(draft)
    return out


def replaced_by_its_own(orig: dict[str, list[int]]):
    draft = dict(orig)
    draft["tags"] = orig["rows"]
    draft["tags"].append(1)


def replaced_too_late(orig: dict[str, list[int]]):
    draft = dict(orig)
    draft["tags"].append(1)
    draft["tags"] = []
    return draft


def replaced_in_a_branch(orig: dict[str, list[int]], n: int):
    draft = dict(orig)
    if n:
        draft["tags"] = []
    draft["tags"].append(1)


def replaced_unless_it_raises(orig: dict[str, list[int]], n: str):
    draft = dict(orig)
    try:
        int(n)
        draft["tags"] = []
    except ValueError:
        pass
    draft["tags"].append(1)


def replaced_under_another_key(orig: dict[str, list[int]]):
    draft = dict(orig)
    draft["tags"] = []
    draft["rows"].append(1)


def replaced_under_a_computed_key(orig: dict[str, list[int]], key: str):
    draft = dict(orig)
    draft[key] = []
    draft["rows"].append(1)


def reads_a_property_of_a_new_object(table: Table):
    return attrgetter("new.used")(table)


def reads_a_property_of_its_own(table: Table):
    return attrgetter("row.used")(table)
"#;
    assert_reasons(
        "runs_replaced",
        "",
        core,
        &[
            ("replaced", ""),
            ("replaced_attribute", ""),
            ("replaced_before_a_branch", ""),
            ("replaced_in_a_loop", ""),
            ("replaced_by_its_own", "mutates-params"),
            ("replaced_too_late", "mutates-params"),
            ("replaced_in_a_branch", "mutates-params"),
            ("replaced_unless_it_raises", "mutates-params"),
            ("replaced_under_another_key", "mutates-params"),
            ("replaced_under_a_computed_key", "mutates-params"),
            // What a getter reads on the way to the last name is not followed.
            ("reads_a_property_of_a_new_object", "global-state"),
            ("reads_a_property_of_its_own", "mutates-params"),
        ],
    );
}

/// A function a library calls on the caller's thread does all it does there, also what holds the
/// thread up, and one it runs elsewhere does all but that.
const HANDED_TO_A_LIBRARY: &str = r#"import asyncio
import multiprocessing
import os
import threading
import time
from concurrent.futures import ProcessPoolExecutor, ThreadPoolExecutor

import requests
import vendor


async def pause():
    time.sleep(1)


async def gathers_a_pause():
    await asyncio.gather(pause())


def nap(seconds):
    time.sleep(seconds)
    return seconds


def maps_the_library():
    return list(map(time.sleep, [1]))


def maps_ours():
    return list(map(nap, [1]))


def sorts_by_ours():
    return sorted([1], key=nap)


async def works():
    vendor.api()


async def gathers_the_unknown():
    await asyncio.gather(works())


def fetch():
    return requests.get("https://example.com")


def makes_a_thread():
    threading.Thread(target=fetch)


def hands_back_a_thread():
    return threading.Thread(target=fetch)


def naps_on_a_thread():
    threading.Thread(target=nap, args=(1,)).start()


def hands_back_a_worker():
    return asyncio.to_thread(vendor.api)


async def awaits_the_worker():
    await hands_back_a_worker()


def hands_back_a_process():
    return asyncio.create_subprocess_exec("ls")


async def makes_a_process():
    asyncio.create_subprocess_exec("ls")


async def on_the_default_executor():
    await asyncio.get_running_loop().run_in_executor(None, len, [])


async def on_threads(pool: ThreadPoolExecutor):
    await asyncio.get_running_loop().run_in_executor(pool, len, [])


async def on_processes():
    with ProcessPoolExecutor() as pool:
        await asyncio.get_running_loop().run_in_executor(pool, len, [])


async def on_some_executor(pool):
    await asyncio.get_running_loop().run_in_executor(pool, len, [])


def sets_a_variable():
    os.putenv("KEY", "value")


def sets_it_in_a_process():
    multiprocessing.Process(target=sets_a_variable).start()


class Named:
    def __init__(self, name: str):
        time.sleep(1)
        os.putenv("KEY", name)


def makes_on_threads(pool: ThreadPoolExecutor, names: list[str]):
    pool.map(Named, names)


def makes_in_processes(pool: ProcessPoolExecutor, names: list[str]):
    pool.map(Named, names)


def reads_a_variable():
    return os.getenv("KEY")


def reads_it_in_a_process():
    multiprocessing.Process(target=reads_a_variable).start()
"#;

const HANDED_TO_A_LIBRARY_DOES: &[(&str, &str)] = &[
    ("pause", "sleep"),
    ("gathers_a_pause", "sleep"),
    ("maps_the_library", "sleep"),
    ("maps_ours", "sleep"),
    ("sorts_by_ours", "sleep"),
    ("works", "unknown:vendor"),
    ("gathers_the_unknown", "unknown:vendor"),
    ("makes_a_thread", ""),
    ("hands_back_a_thread", "thread_start net"),
    ("naps_on_a_thread", "thread_start"),
    ("hands_back_a_worker", "thread_start unknown:vendor"),
    ("awaits_the_worker", "thread_start unknown:vendor"),
    ("hands_back_a_process", "subprocess"),
    ("makes_a_process", ""),
    ("on_the_default_executor", "thread_start"),
    ("on_threads", "thread_start"),
    ("on_processes", "subprocess"),
    ("on_some_executor", "thread_start subprocess"),
    ("sets_a_variable", "writes-environment-variables"),
    ("sets_it_in_a_process", "subprocess"),
    (
        "makes_on_threads",
        "thread_start writes-environment-variables",
    ),
    ("makes_in_processes", "subprocess"),
    ("reads_a_variable", "reads-environment"),
    ("reads_it_in_a_process", "subprocess reads-environment"),
];

#[test]
fn a_function_handed_to_a_library_does_all_it_does_where_it_runs() {
    let p = assert_reasons(
        "runs_handed",
        "",
        HANDED_TO_A_LIBRARY,
        HANDED_TO_A_LIBRARY_DOES,
    );
    // What it does is in the lists of the report as well, once.
    let functions = inspected(&p);
    let function = |name: &str| {
        let mut all = functions.iter();
        all.find(|f| f["function"]["qualname"] == name).unwrap()
    };
    let effects = |name: &str| -> Vec<&str> {
        let effects = function(name)["effects"].as_array().unwrap().iter();
        effects.map(|e| e["effect"].as_str().unwrap()).collect()
    };
    assert_eq!(effects("makes_a_thread"), [""; 0]);
    assert_eq!(effects("hands_back_a_thread"), ["net"]);
    assert_eq!(effects("maps_ours"), ["sleep"]);
    let purity = &function("gathers_the_unknown")["purity"];
    assert_eq!(purity["unknown_at"]["fqn"], "app.core.works", "{purity:#}");
    let reached = purity["unknown_reach"]["entries"].as_array().unwrap();
    assert_eq!(reached.len(), 1, "{purity:#}");
}

/// A boundary forbidding one token says of it what one forbidding all of them says: what the
/// index holds for one never depends on the others.
#[test]
fn a_token_alone_says_what_it_says_among_the_others() {
    let p = Project::new("runs_one_token");
    p.write("app/__init__.py", "")
        .write("app/core.py", HANDED_TO_A_LIBRARY);
    let reports = |tokens: &[&str]| -> BTreeSet<(String, String)> {
        let boundary = format!(
            "[lint]\nselect = [\"EFF201\"]\n\n[[effect-boundaries]]\nname = \"b\"\nscopes = [\"*\"]\nforbid = {tokens:?}\n"
        );
        p.write("heki.toml", &boundary);
        let (_, stdout, stderr) = p.check(&["--output-format", "json"]);
        let all: Vec<Value> = serde_json::from_str(&stdout).expect(&stderr);
        let text = |v: &Value| v.as_str().unwrap().to_owned();
        (all.iter())
            .map(|r| (text(&r["qualname"]), text(&r["target"])))
            .collect()
    };
    let tokens = [
        "net",
        "db",
        "fs",
        "subprocess",
        "sleep",
        "spawns",
        "global-state",
        "mutates-params",
        "unknown",
        "reads-environment",
        "writes-environment-variables",
    ];
    let mut alone = BTreeSet::new();
    for token in tokens {
        alone.extend(reports(&[token]));
    }
    // One report says what two tokens of a list forbid at one place.
    for (said, too) in [
        ("b:subprocess", "b:process_start"),
        ("b:writes-environment-variables", "b:global-state"),
    ] {
        for (function, _) in alone.clone().iter().filter(|(_, target)| target == said) {
            alone.remove(&(function.clone(), too.to_owned()));
        }
    }
    assert_eq!(alone, reports(&tokens));
}

/// An argument a library passes on is the caller's object, or the state it was read from: by its
/// place, or, where the code does not say the place, by any.
#[test]
fn a_function_a_library_calls_changes_what_the_library_is_given() {
    let core = r#"import asyncio
import atexit
import functools
import multiprocessing
import threading

STATE = [[1], [2]]
OPTIONS = {"xs": []}


def add(xs):
    xs[:] = [1]


def add_to(xs, item):
    xs[:] = [item]


def on_a_thread(xs):
    threading.Thread(target=add, args=(xs,)).start()


def on_a_thread_by_name(xs):
    threading.Thread(target=add, kwargs={"xs": xs}).start()


def on_a_thread_state():
    threading.Thread(target=add, args=(STATE,)).start()


def on_a_thread_new():
    threading.Thread(target=add, args=([],)).start()


def on_a_thread_the_other(xs):
    threading.Thread(target=add_to, args=([], xs)).start()


def on_a_thread_unknown_place(args):
    threading.Thread(target=add, args=args).start()


def on_a_thread_filled_later(xs):
    args = []
    args.append(xs)
    threading.Thread(target=add, args=args).start()


def on_a_thread_named_later(xs):
    named = {}
    named["xs"] = xs
    threading.Thread(target=add, kwargs=named).start()


def on_a_timer(xs):
    threading.Timer(1, add, [xs]).start()


def on_a_timer_by_name(xs):
    threading.Timer(1, function=add, kwargs=dict(xs=xs)).start()


def in_a_process():
    multiprocessing.Process(target=add, args=(STATE,)).start()


def at_the_exit():
    atexit.register(add, STATE)


def at_the_exit_the_other():
    atexit.register(add_to, [], STATE)


async def on_the_loop():
    asyncio.get_running_loop().call_soon(add, STATE)


async def on_the_loop_later(xs):
    asyncio.get_running_loop().call_later(1, add, xs)


async def on_the_loop_unpacked(xs):
    asyncio.get_running_loop().call_soon(add, *xs)


def unpacked():
    add(*STATE)


def unpacked_param(xs):
    add(*xs)


def unpacked_names():
    add(**OPTIONS)


def unpacked_param_names(options):
    add(**options)


def unpacked_new():
    add(*[[]])


def per_item():
    list(map(add, STATE))


def per_item_of_two(xs):
    list(map(add_to, [[]], xs))


def by_key(xs):
    sorted(xs, key=add)


def filtered():
    list(filter(add, STATE))


def through_a_partial(xs):
    functools.partial(add, xs)()


def call(f, value):
    f(value)


def through_ours(xs):
    call(add, xs)


def through_ours_state():
    call(add, STATE)


def collects(*values, **named):
    values[0][:] = []


def collected(xs):
    collects(xs)


def collected_by_name(xs):
    collects(value=xs)


def collects_names(**named):
    named["value"][:] = []


def into_the_names(xs):
    collects_names(value=xs)


def reads(first, *rest, **named):
    return first, rest, named


def reads_what_is_unpacked(xs, options):
    return reads(*xs, **options)
"#;
    assert_reasons(
        "runs_passed_on",
        "",
        core,
        &[
            ("add", "mutates-params"),
            ("on_a_thread", "thread_start mutates-params"),
            ("on_a_thread_by_name", "thread_start mutates-params"),
            ("on_a_thread_state", "global-state thread_start"),
            ("on_a_thread_new", "thread_start"),
            ("on_a_thread_the_other", "thread_start"),
            ("on_a_thread_unknown_place", "global-state thread_start"),
            ("on_a_thread_filled_later", "global-state thread_start"),
            ("on_a_thread_named_later", "global-state thread_start"),
            ("on_a_timer", "thread_start mutates-params"),
            ("on_a_timer_by_name", "thread_start mutates-params"),
            ("in_a_process", "subprocess"),
            ("at_the_exit", "global-state"),
            ("at_the_exit_the_other", ""),
            ("on_the_loop", "global-state"),
            ("on_the_loop_later", "mutates-params"),
            ("on_the_loop_unpacked", "global-state"),
            ("unpacked", "global-state"),
            ("unpacked_param", "global-state"),
            ("unpacked_names", "global-state"),
            ("unpacked_param_names", "global-state"),
            ("unpacked_new", ""),
            ("per_item", "global-state"),
            ("per_item_of_two", "global-state"),
            ("by_key", "global-state"),
            ("filtered", "global-state"),
            ("through_a_partial", "mutates-params"),
            ("through_ours", "global-state"),
            ("through_ours_state", "global-state"),
            ("collected", "global-state"),
            ("collected_by_name", ""),
            ("into_the_names", "global-state"),
            ("reads_what_is_unpacked", ""),
        ],
    );
}

/// The report of a change, and what `heki inspect` says of it, name the calls that carry the
/// object changed and the place that changes it.
#[test]
fn a_change_is_shown_on_the_way_the_object_takes() {
    let core = r#"KEPT = []


def add(xs):
    xs[:] = [1]


def hand_on(xs):
    add(xs)


def hand(rows):
    return rows


def adds_new_first(xs):
    add([])
    hand_on([])
    hand_on(xs)


def adds_the_state():
    add([])
    hand_on(KEPT)


def by_another_name(rows):
    hand(rows).append(1)


def below(rows, others):
    for row in hand(rows):
        add(row)
    add(hand(others))


def state_of_a_callee():
    adds_the_state()
"#;
    let p = assert_reasons(
        "runs_ways",
        "",
        core,
        &[
            ("adds_new_first", "mutates-params"),
            ("adds_the_state", "global-state"),
            ("by_another_name", "mutates-params unresolved-calls"),
            ("below", "mutates-params"),
            ("state_of_a_callee", "global-state"),
        ],
    );
    let functions = inspected(&p);
    let function = |name: &str| {
        let mut all = functions.iter();
        all.find(|f| f["function"]["qualname"] == name).unwrap()
    };
    let lines = |shown: &Value| -> Vec<u64> {
        let chain = shown["chain"].as_array().unwrap().iter();
        let calls = chain.map(|hop| hop["line"].as_u64().unwrap());
        calls.chain(shown["at"]["line"].as_u64()).collect()
    };
    for (name, way) in [
        ("adds_new_first", vec![19, 9, 5]),
        ("adds_the_state", vec![24, 9, 5]),
        ("by_another_name", vec![28]),
        ("below", vec![33, 5]),
        ("state_of_a_callee", vec![38, 24, 9, 5]),
    ] {
        let evidence = &function(name)["purity"]["evidence"][0];
        assert_eq!(lines(evidence), way, "{name}: {evidence:#}");
    }
    // Each parameter changed, on the way its own object takes.
    let params = |name: &str| -> Vec<(&str, Vec<u64>)> {
        let params = function(name)["changes"]["params"].as_array().unwrap();
        (params.iter())
            .map(|p| (p["param"].as_str().unwrap(), lines(p)))
            .collect()
    };
    assert_eq!(params("by_another_name"), [("rows", vec![28])]);
    assert_eq!(
        params("below"),
        [("rows", vec![33, 5]), ("others", vec![34, 5])]
    );
    assert_eq!(params("adds_new_first"), [("xs", vec![19, 9, 5])]);
}

/// A variable of an enclosing function holds the object it was given: a nested function that
/// changes it changes that object, wherever it is called.
#[test]
fn a_nested_function_changes_what_the_enclosing_one_holds() {
    let core = r#"import threading

KEPT = []


def add(xs, n=1):
    xs[:] = [n]


def in_a_generator(arg, names):
    return sum(add(arg) or 1 for _ in names)


def in_a_lambda(arg, names):
    return sorted(names, key=lambda n: add(arg) or n)


def in_a_function(arg):
    def inner():
        arg[0] = True

    inner()


def its_items(arg):
    def inner():
        for item in arg:
            add(item)

    inner()


def of_a_global():
    xs = KEPT

    def inner():
        add(xs)

    inner()


def two_deep(arg):
    def inner():
        def innermost():
            add(arg)

        innermost()

    inner()


def by_a_sibling(other, arg):
    def one():
        add(arg)

    def two():
        one()
        return other

    two()


def called_per_item(arg, names):
    def visit(n):
        add(arg)

    list(map(visit, names))


def in_a_local_class(arg):
    class Local:
        def change(self):
            add(arg)

    Local().change()


def handed_back(arg):
    def inner():
        return arg

    add(inner())


def of_its_own(names, other):
    out = {}
    count = 0

    def visit(n):
        nonlocal count
        count += 1
        out[n] = other

    for n in names:
        visit(n)
    return out, count


def one_of_two(arg):
    out = []

    def inner():
        out.append(arg)

    inner()
    return out


def the_other_of_two(arg):
    out = []

    def inner():
        arg[0] = out

    inner()
    return out


def handed_to_an_api(arg):
    def inner():
        add(arg)

    threading.Thread(target=inner).start()


def its_own_handed_to_an_api():
    out = []

    def inner():
        add(out)

    threading.Thread(target=inner).start()


def through_another(xs):
    in_a_function(xs)


def in_another_with_a_new_one():
    in_a_function([1])


def makes(xs):
    def change():
        add(xs)

    return change


def makes_two_deep(xs):
    def middle():
        def change():
            add(xs)

        return change

    return middle


def calls_what_it_made(arg):
    makes(arg)()


def calls_what_is_two_deep(arg):
    makes_two_deep(arg)()()


def last_of_many(a, b, c, d, e, f, g, h, i, j, k, l, m, n, o, p, q, r):
    def inner():
        add(r)
        return a, b, c, d, e, f, g, h, i, j, k, l, m, n, o, p, q

    inner()
"#;
    let changes = "mutates-params";
    let p = assert_reasons(
        "runs_nested",
        "",
        core,
        &[
            ("in_a_generator", changes),
            ("in_a_lambda", changes),
            ("in_a_function", changes),
            ("its_items", changes),
            ("of_a_global", "global-state"),
            ("two_deep", changes),
            ("by_a_sibling", changes),
            ("called_per_item", changes),
            ("in_a_local_class", changes),
            ("handed_back", changes),
            ("of_its_own", ""),
            ("one_of_two", ""),
            ("the_other_of_two", changes),
            ("handed_to_an_api", "thread_start mutates-params"),
            ("its_own_handed_to_an_api", "thread_start"),
            ("through_another", changes),
            ("in_another_with_a_new_one", ""),
            ("makes", ""),
            // Whose the object is that a function made elsewhere holds is not known.
            ("calls_what_it_made", "global-state"),
            ("calls_what_is_two_deep", "global-state"),
            ("last_of_many", changes),
        ],
    );
    let functions = inspected(&p);
    let siblings = functions
        .iter()
        .find(|f| f["function"]["qualname"] == "by_a_sibling");
    let params = siblings.unwrap()["changes"]["params"].as_array().unwrap();
    let names: Vec<&str> = params
        .iter()
        .map(|p| p["param"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["arg"]);
}

/// The body of a generator or a coroutine changes what the call making it hands it, wherever
/// it runs.
#[test]
fn a_body_that_runs_elsewhere_changes_what_its_call_hands() {
    let core = r#"KEPT = [[1]]


def add(xs):
    xs[:] = [2]


def steps(xs):
    add(xs)
    yield 1


async def works(xs):
    add(xs)


def first(rows):
    for row in rows:
        return row


def doubled(rows):
    for row in rows:
        yield row, row


def listed():
    return list(steps(KEPT))


def listed_param(arg):
    return list(steps(arg))


def listed_new():
    return list(steps([1]))


def looped():
    for row in steps(KEPT):
        print(row)


def looped_later():
    rows = steps(KEPT)
    for row in rows:
        print(row)


def handed_on():
    return first(steps(KEPT))


def adapted():
    return list(doubled(steps(KEPT)))


def adapted_and_returned():
    return doubled(steps(KEPT))


def returned():
    return steps(KEPT)


def made(xs):
    return steps(xs)


def made_work(xs):
    return works(xs)


def returned_by_a_helper():
    return made(KEPT)


def returned_by_a_helper_new():
    return made([1])


def listed_by_a_helper():
    return list(made(KEPT))


def work_of_a_helper():
    return made_work(KEPT)


async def awaited_later():
    pending = works(KEPT)
    await pending


async def awaited_later_new():
    pending = works([1])
    await pending


def nested(arg):
    def inner():
        for item in arg:
            add(item)
        yield 1

    return list(inner())


def nested_and_handed_on(arg):
    def inner():
        add(arg)
        yield 1

    return first(inner())


async def nested_and_awaited_later(arg):
    async def inner():
        add(arg)

    pending = inner()
    await pending


def nested_and_made_by_another(arg):
    def inner():
        add(arg)
        yield 1

    def make():
        return inner()

    return next(make())


def generated(rows):
    return list(add(row) for row in rows)


def generated_new():
    return list(add(row) for row in [[1]])


def nested_new():
    out = []

    def inner():
        add(out)
        yield 1

    return list(inner())
"#;
    let (changes, state) = ("mutates-params", "global-state");
    assert_reasons(
        "runs_elsewhere",
        "",
        core,
        &[
            ("listed", state),
            ("listed_param", changes),
            ("listed_new", ""),
            ("looped", "global-state output"),
            ("looped_later", "global-state output"),
            ("handed_on", state),
            ("adapted", state),
            ("adapted_and_returned", state),
            ("returned", state),
            ("made", changes),
            ("made_work", changes),
            ("returned_by_a_helper", state),
            ("returned_by_a_helper_new", ""),
            ("listed_by_a_helper", state),
            ("work_of_a_helper", state),
            ("awaited_later", state),
            ("awaited_later_new", ""),
            ("nested", state),
            ("nested_and_handed_on", state),
            ("nested_and_awaited_later", state),
            ("nested_and_made_by_another", changes),
            ("generated", changes),
            ("generated_new", ""),
            ("nested_new", ""),
        ],
    );
}

/// What a call does not say of the object a parameter gets is not known, so that a change of it is
/// no silence: an argument a star unpacks, what `*args` or `**kwargs` holds, and a default made
/// with the function. The tuple and the dict themselves are new, and so is what a literal gives.
#[test]
fn an_object_a_call_does_not_place_is_not_known() {
    let core = r#"def add(xs, more=None):
    xs[:] = [2]


def look(xs, more=None):
    return xs, more


def kept(row, into: list[int] = []):
    into.append(row)
    return into


def tail(row, last=0, *, into={}):
    into[row] = last


def each(*rows: list[int], **named: list[int]):
    for row in rows:
        row.clear()


def by_name(**named: list[int]):
    named["rows"].clear()


def options(*rows, **named):
    named.setdefault("a", 1)
    named.pop("b", None)
    return rows


def starred(rows):
    add(*rows)


def starred_and_looked_at(rows):
    look(*rows)


def starred_after(rows):
    add([1], *rows)


def by_mapping(named):
    add(**named)


def packed(row):
    each(row)


def packed_new():
    each([1])


def packed_by_name(rows):
    by_name(rows=rows)


def packed_nothing():
    each()


def packed_options(rows, named):
    options(1, *rows, a=2, **named)


def left_out():
    kept(1)


def given(rows):
    kept(1, rows)


def given_new():
    kept(1, into=[])


def left_out_by_name():
    tail(1)
"#;
    let (changes, state) = ("mutates-params", "global-state");
    assert_reasons(
        "not_placed",
        "",
        core,
        &[
            ("starred", state),
            ("starred_and_looked_at", ""),
            ("starred_after", ""),
            ("by_mapping", state),
            ("packed", state),
            ("packed_new", state),
            ("packed_by_name", state),
            ("packed_nothing", ""),
            ("packed_options", ""),
            ("left_out", state),
            ("given", changes),
            ("given_new", ""),
            ("left_out_by_name", state),
        ],
    );
}

/// The object a construction hands `__init__` is what `__new__` gives back: a new one, or one an
/// earlier call made.
#[test]
fn an_initializer_changes_what_new_gives_back() {
    let core = r#"KEPT = {}


class Plain:
    def __init__(self, a):
        self.a = a


class Makes:
    def __new__(cls, a):
        return super().__new__(cls)

    def __init__(self, a):
        self.a = a


class Single:
    made = None

    def __new__(cls):
        if cls.made is None:
            cls.made = super().__new__(cls)
        return cls.made

    def __init__(self):
        self.a = 1


class Kept:
    def __new__(cls, a):
        return KEPT[a]

    def __init__(self, a):
        self.a = a


class Child(Kept):
    def __init__(self, a):
        self.b = a


def plain():
    return Plain(1)


def makes():
    return Makes(1)


def single():
    return Single()


def kept():
    return Kept(1)


def child():
    return Child(1)
"#;
    assert_reasons(
        "made_by_new",
        "",
        core,
        &[
            ("plain", ""),
            ("makes", ""),
            ("single", "global-state"),
            ("kept", "global-state"),
            ("child", "global-state"),
        ],
    );
}

/// A construction does what the `__new__` of its class does, one it inherits too, whether or not
/// the class has an `__init__`.
#[test]
fn a_construction_does_what_new_does() {
    let core = r#"from app import kinds
from app.kinds import Alone, Child, Hands, Loud, Makes, Named, Single


def loud(name: str):
    return Loud(name)


def loud_by_module(name: str):
    return kinds.Loud(name)


def alone(names: list[int]):
    Alone(names)


def alone_new():
    Alone([])


def alone_by_name(names: list[int]):
    Alone(names=names)


def child(names: list[int]):
    Child(names)


def hands(plain: list[int]):
    Hands(plain)


def hands_new():
    Hands([])


def makes(name: str):
    return Makes(name)


def named(name: str):
    return Named(name)


def single():
    return Single()


def each(names: list[str]):
    return list(map(Loud, names))


def asks(kind):
    return kind.noop()


def asked():
    return asks(Loud)
"#;
    let kinds = r#"class Loud:
    def __new__(cls, name: str):
        print(name)
        return super().__new__(cls)

    def __init__(self, name: str):
        self.name = name


class Alone:
    def __new__(cls, names: list[int]):
        names.append(1)
        return super().__new__(cls)


class Child(Alone):
    def __init__(self, names: list[int]):
        self.size = 1


class Hands:
    def __new__(cls, plain: list[int]):
        return plain

    def __init__(self, plain: list[int]):
        self.size = 1


class Makes:
    def __new__(cls, name: str):
        made = super().__new__(cls)
        made.name = name
        return made


class Named(str):
    def __new__(cls, name: str):
        return super().__new__(cls, name.strip())


class Single:
    made = None

    def __new__(cls):
        if cls.made is None:
            cls.made = super().__new__(cls)
        return cls.made
"#;
    let expected = &[
        ("loud", "output"),
        ("loud_by_module", "output"),
        ("alone", "mutates-params"),
        ("alone_new", ""),
        ("alone_by_name", "mutates-params"),
        ("child", "mutates-params"),
        ("hands", "mutates-params"),
        ("hands_new", ""),
        ("makes", ""),
        ("named", ""),
        ("single", "global-state"),
        ("each", "output"),
        ("asks", "unresolved-calls"),
        ("asked", "unresolved-calls"),
    ];
    assert_reasons_beside(
        "construction_by_new",
        ("app/kinds.py", kinds),
        core,
        expected,
    );
}

/// A construction does what the `__call__` of its metaclass does, one a base class names too.
/// heki does not follow the `type.__call__` that runs from there.
#[test]
fn a_construction_does_what_its_metaclass_does() {
    let core = r#"from app.kinds import Child, Kept, Logged, Plain


def logged() -> Logged:
    return Logged()


def child() -> Child:
    return Child()


def kept() -> Kept:
    return Kept()


def plain() -> Plain:
    return Plain()


def each(names: list[str]) -> list[Logged]:
    return list(map(Logged, names))
"#;
    let kinds = r#"class Printing(type):
    def __call__(cls, *args: object) -> object:
        print("made")
        return super().__call__(*args)


class Single(type):
    made: dict[type, object] = {}

    def __call__(cls) -> object:
        if cls not in cls.made:
            cls.made[cls] = super().__call__()
        return cls.made[cls]


class Quiet(type):
    pass


class Logged(metaclass=Printing):
    pass


class Child(Logged):
    pass


class Kept(metaclass=Single):
    pass


class Plain(metaclass=Quiet):
    pass
"#;
    let expected = &[
        ("logged", "output unresolved-calls"),
        ("child", "output unresolved-calls"),
        ("kept", "global-state unresolved-calls"),
        ("plain", ""),
        ("each", "output unresolved-calls"),
    ];
    assert_reasons_beside(
        "construction_by_metaclass",
        ("app/kinds.py", kinds),
        core,
        expected,
    );
}

/// `with closing(thing)` closes the object it hands out, which `nullcontext` only hands out.
#[test]
fn a_manager_of_contextlib_hands_out_and_closes_what_it_is_given() {
    let core = r#"import socket
from contextlib import aclosing, closing, nullcontext

from app.kinds import Loud, Quiet, Stream


def closes(row: Loud) -> None:
    with closing(row):
        pass


def closes_by_name(row: Loud) -> None:
    with closing(thing=row):
        pass


async def closes_later(stream: Stream) -> None:
    async with aclosing(stream):
        pass


def closes_quiet() -> None:
    with closing(Quiet()):
        pass


def closes_unknown(row) -> None:
    with closing(row):
        pass


def closes_library(host: str) -> None:
    with closing(socket.create_connection((host, 80))):
        pass


def changes(row: Quiet) -> None:
    with closing(row) as same:
        same.count = 1


def changes_new() -> None:
    with closing(Quiet()) as same:
        same.count = 1


def changes_only(rows: list[int]) -> None:
    with nullcontext(rows) as same:
        same.append(1)


def closes_nothing() -> None:
    with nullcontext():
        pass
"#;
    let kinds = r#"class Loud:
    def close(self) -> None:
        print("closed")


class Quiet:
    count = 0

    def close(self) -> None:
        pass


class Stream:
    async def aclose(self) -> None:
        print("closed")
"#;
    let expected = &[
        ("closes", "output"),
        ("closes_by_name", "output"),
        ("closes_later", "output"),
        ("closes_quiet", ""),
        ("closes_unknown", "unresolved-calls"),
        ("closes_library", "net unknown:socket"),
        ("changes", "mutates-params"),
        ("changes_new", ""),
        ("changes_only", "mutates-params unresolved-calls"),
        ("closes_nothing", ""),
    ];
    assert_reasons_beside(
        "managers_of_contextlib",
        ("app/kinds.py", kinds),
        core,
        expected,
    );
}

/// An assignment of a property that stores on its object changes that object, as any other
/// change of it does.
#[test]
fn an_assignment_of_a_property_changes_its_object() {
    let core = r#"from app.orders import KEPT, Order


def typed(order: Order) -> None:
    order.status = "paid"


def untyped(order) -> None:
    order.status = "paid"


def deletes(order: Order) -> None:
    del order.status


def by_method(order: Order) -> None:
    order.pay()


def made() -> Order:
    order = Order()
    order.status = "paid"
    order.pay()
    return order


def kept() -> None:
    KEPT.status = "paid"


def through(orders: list[Order]) -> None:
    for order in orders:
        order.status = "paid"
"#;
    let orders = r#"class Base:
    _status = ""

    @property
    def status(self) -> str:
        return self._status

    @status.setter
    def status(self, value: str) -> None:
        self._status = value

    @status.deleter
    def status(self) -> None:
        self._status = ""


class Order(Base):
    def pay(self) -> None:
        self.status = "paid"


KEPT = Order()
"#;
    let expected = &[
        ("typed", "mutates-params"),
        ("untyped", "mutates-params"),
        ("deletes", "mutates-params"),
        ("by_method", "mutates-params"),
        ("made", ""),
        ("kept", "global-state"),
        ("through", "mutates-params"),
    ];
    assert_reasons_beside(
        "assigned_property",
        ("app/orders.py", orders),
        core,
        expected,
    );
}

/// Building a model runs its validators, which change what they are handed and what the module
/// keeps.
#[test]
fn a_construction_of_a_model_does_what_its_validators_do() {
    let core = r#"from app.models import Fixed, Logged, Quiet


def logged(name: str):
    return Logged(name=name)


def quiet(name: str):
    return Quiet(name=name)


def fixed(data: dict):
    return Fixed.model_validate(data)
"#;
    let models = r#"from pydantic import BaseModel, field_validator, model_validator

SEEN: list[str] = []


class Logged(BaseModel):
    name: str

    @field_validator("name")
    @classmethod
    def check(cls, value: str) -> str:
        SEEN.append(value)
        return value


class Quiet(BaseModel):
    name: str
    size: int = 0

    @field_validator("name")
    @classmethod
    def check(cls, value: str) -> str:
        return value.strip()

    @model_validator(mode="after")
    def fill(self) -> "Quiet":
        self.size = len(self.name)
        return self


class Fixed(BaseModel):
    name: str

    @model_validator(mode="before")
    @classmethod
    def fix(cls, data: dict) -> dict:
        data["name"] = "x"
        return data
"#;
    let expected = &[
        ("logged", "global-state"),
        ("quiet", ""),
        // The dict the validator changes is the caller's, by a way heki does not follow.
        ("fixed", "global-state"),
    ];
    assert_reasons_beside("validated_model", ("app/models.py", models), core, expected);
}

/// The definitions of a property share its name, so its verdict is that of all of them.
#[test]
fn a_property_does_what_its_setter_does() {
    let core = r#"class Order:
    @property
    def tags(self) -> list[str]:
        return []

    @tags.setter
    def tags(self, value: list[str]) -> None:
        value.append("x")
"#;
    assert_reasons(
        "property_setter",
        "",
        core,
        &[("Order.tags", "mutates-params")],
    );
}

/// An access of an attribute may run code no call follows: the accessors of a property, which
/// share one summary, a method of the class for any name, and one of a descriptor. Such a
/// function is not pure, but for accessors that only read and store an attribute.
#[test]
fn an_access_that_runs_code_is_not_judged() {
    let core = r#"from app.kinds import Base, Built, Changing, Frozen, Hooked, Shadowing, Sub


def descriptor_read(b: Built) -> str:
    return b.loud


def descriptor_set() -> None:
    Built().loud = "a"


def built_read(b: Built) -> str:
    return b.made


def built_set() -> None:
    Built().made = "a"


def hook_set() -> None:
    Hooked().a = 1


def hook_get(h: Hooked) -> str:
    return h.b


def hook_bound(h: Hooked) -> str:
    return h.kept


def hook_del() -> None:
    del Hooked().b


def x_read(b: Built) -> str:
    return b.x


def x_set() -> None:
    Built().x = "a"


def x_del() -> None:
    del Built().x


def bare_read(b: Built) -> str:
    return b.bare


def bare_set() -> None:
    Built().bare = "a"


def x_added() -> None:
    b = Built()
    b.x += "a"


def x_getattr(b: Built) -> str:
    return getattr(b, "x")


def x_setattr() -> None:
    setattr(Built(), "x", "a")


def x_delattr() -> None:
    delattr(Built(), "x")


def helped_read(b: Built) -> str:
    return b.helped


def quiet_read(b: Built) -> str:
    return b.quiet


def quiet_set() -> None:
    Built().quiet = "a"


def quiet_set_on(b: Built) -> None:
    b.quiet = "a"


def sub_read(b: Base) -> str:
    return b.y


def sub_set() -> None:
    Sub().y = "a"


def either(b: Built | Sub) -> None:
    b.x


def either_runs(b: Built | Sub) -> str:
    return b.tag


def either_unlisted(b: Built | Sub) -> str:
    return b.other


def plain(b: Base) -> str:
    return b.name


def bound_below(b: Base) -> str:
    return b.tag


def bound_below_another() -> str:
    return Base().tag


def filled(c: Changing) -> list[str]:
    return c.lazy


def value_changed(names: list[str]) -> None:
    Changing().names = names


def shared_read(c: Changing) -> list[str]:
    return c.shared


def shadowed_read(s: Shadowing) -> str:
    return s.loud + s.made


def shadowed_set() -> None:
    Shadowing().loud = "a"


def bound_again_below(s: Shadowing) -> str:
    return s.tag


def frozen() -> Frozen:
    return Frozen("a")


def frozen_del() -> None:
    object.__delattr__(Frozen("a"), "name")


def descriptor_set_plainly() -> None:
    object.__setattr__(Built(), "loud", "a")


def x_del_plainly() -> None:
    object.__delattr__(Built(), "x")
"#;
    let kinds = r#"SEEN: list[str] = []


class Loud:
    def __get__(self, obj: object, owner: type) -> str:
        print("get")
        return ""

    def __set__(self, obj: object, value: str) -> None:
        print("set")


class Hooked:
    def __init__(self) -> None:
        self.kept = ""

    def __setattr__(self, name: str, value: object) -> None:
        print("set")

    def __getattr__(self, name: str) -> str:
        print("get")
        return ""

    def __delattr__(self, name: str) -> None:
        print("del")


class Built:
    loud = Loud()
    tag = Loud()

    def _get(self) -> str:
        print("get")
        return ""

    def _set(self, value: str) -> None:
        print("set")

    made = property(_get, _set)
    other = property(_get, _set)

    @property
    def x(self) -> str:
        return ""

    @x.setter
    def x(self, value: str) -> None:
        print("set")

    @x.deleter
    def x(self) -> None:
        print("del")

    @property
    def bare(self):
        return ""

    @bare.setter
    def bare(self, value):
        print("set")

    @property
    def helped(self) -> str:
        return self._get()

    @helped.setter
    def helped(self, value: str) -> None:
        self._helped = value

    @property
    def quiet(self) -> str:
        return self._quiet

    @quiet.setter
    def quiet(self, value: str) -> None:
        self._quiet = value


class Shadowing(Built):
    loud = ""
    made = ""
    tag = ""


class Again(Shadowing):
    tag = Loud()


class Frozen:
    def __init__(self, name: str) -> None:
        object.__setattr__(self, "name", name)

    def __setattr__(self, name: str, value: object) -> None:
        print("set")
        raise AttributeError(name)

    def __delattr__(self, name: str) -> None:
        print("del")
        raise AttributeError(name)


class Base:
    name: str = ""
    tag: str = ""

    @property
    def y(self) -> str:
        return ""


class Sub(Base):
    tag = Loud()
    other = Loud()

    @property
    def y(self) -> str:
        return ""

    @y.setter
    def y(self, value: str) -> None:
        print("set")


class Changing:
    @property
    def lazy(self) -> list[str]:
        self._lazy = ["a"]
        return self._lazy

    @lazy.setter
    def lazy(self, value: list[str]) -> None:
        self._lazy = value

    @property
    def names(self) -> list[str]:
        return self._names

    @names.setter
    def names(self, value: list[str]) -> None:
        value.clear()
        self._names = value

    @property
    def shared(self) -> list[str]:
        return SEEN

    @shared.setter
    def shared(self, value: list[str]) -> None:
        self._shared = value
"#;
    let open = "unresolved-calls";
    let expected = &[
        ("descriptor_read", open),
        ("descriptor_set", open),
        ("built_read", open),
        ("built_set", open),
        ("hook_set", open),
        ("hook_get", open),
        ("hook_bound", ""),
        ("hook_del", open),
        ("x_read", open),
        ("x_set", open),
        ("x_del", open),
        ("bare_read", open),
        ("bare_set", open),
        ("x_added", open),
        ("x_getattr", open),
        ("x_setattr", open),
        ("x_delattr", open),
        ("helped_read", open),
        ("quiet_read", ""),
        ("quiet_set", ""),
        ("quiet_set_on", "mutates-params"),
        ("sub_read", open),
        ("sub_set", open),
        ("either", open),
        ("either_runs", open),
        ("either_unlisted", open),
        ("plain", ""),
        ("bound_below", open),
        ("bound_below_another", ""),
        ("filled", open),
        ("value_changed", open),
        ("shared_read", open),
        ("shadowed_read", ""),
        ("shadowed_set", ""),
        ("bound_again_below", open),
        ("frozen", ""),
        ("frozen_del", ""),
        ("descriptor_set_plainly", open),
        ("x_del_plainly", open),
    ];
    assert_reasons_beside("access_runs_code", ("app/kinds.py", kinds), core, expected);
}

/// The accessors of a property are judged by what the boundary forbids: what they do besides, what
/// another boundary asks for, and an entry that allows them, change nothing.
#[test]
fn an_accessor_is_judged_by_the_tokens_of_its_boundary() {
    let p = Project::new("access_tokens");
    p.write("app/__init__.py", "").write(
        "app/core.py",
        r#"import time

LAST = {}


class Order:
    @property
    def note(self) -> str:
        return self._note

    @note.setter
    def note(self, value: str) -> None:
        LAST["note"] = value
        LAST["at"] = time.monotonic()
        self._note = value


def notes(order: Order) -> None:
    order.note = "a"
"#,
    );
    let check = |rest: &str| {
        p.write(
            "heki.toml",
            &format!(
                "[lint]\nselect = [\"EFF201\"]\n\n[[effect-boundaries]]\nname = \"b\"\nscopes = [\"app.core.notes\"]\n\
                 unresolved = \"report\"\nunused-allowances = \"warning\"\n{rest}"
            ),
        );
        let (_, stdout, stderr) = p.check(&["--output-format", "concise"]);
        let reports = stdout.lines().filter(|l| l.contains("EFF201")).count();
        (reports, stderr.contains("allowed no access"))
    };
    let other =
        "\n[[effect-boundaries]]\nname = \"o\"\nscopes = [\"app.other.*\"]\nforbid = [\"pure\"]\n";
    let allows = "allow-calls = [\"app.core.Order.note\"]\n";
    for (tokens, reports) in [("io", 0), ("global-state", 1), ("nondeterminism", 1)] {
        let forbid = format!("forbid = [\"{tokens}\"]\n");
        assert_eq!(check(&forbid), (reports, false), "{tokens}");
        let beside = check(&format!("{forbid}{other}"));
        assert_eq!(beside, (reports, false), "{tokens}");
        let allowed = check(&format!("{forbid}{allows}"));
        assert_eq!(allowed, (0, reports == 0), "{tokens}");
    }
}

/// A library function hands out the objects of the arguments that hold data: no start of a
/// count, no limit of a wait.
#[test]
fn a_library_function_hands_out_the_data_it_is_given() {
    let core = r#"import asyncio
import functools
import heapq
import itertools
import random

NAMES = ["a"]
CHUNKS = [b"a"]
COUNTS = [1]
STATUS = "new"


async def fresh():
    return []


def numbered_from(start):
    for _, item in enumerate([[], []], start):
        item[:] = []


def numbered(items):
    for _, item in enumerate(items, 1):
        item[:] = []


async def waited_for(timeout):
    out = await asyncio.wait_for(fresh(), timeout)
    out[:] = []


def cut(n):
    for item in itertools.islice([[]], n):
        item[:] = []


def grouped(size):
    for items in itertools.batched([[]], size):
        items[0][:] = []


def largest(n, items):
    heapq.nlargest(n, items)[0][:] = []


def largest_of_new(n):
    heapq.nlargest(n, [[]])[0][:] = []


def largest_of_two(a, b):
    max(a, b)[:] = []


def sampled(k):
    random.sample([[]], k)[0][:] = []


def added_up(rows):
    sum(rows, [])[0][:] = []


def added_up_by_name(rows):
    sum(rows, start=[])[0][:] = []


def read_past_the_class(owner):
    object.__getattribute__(owner, "rows")[:] = []


def tag(row):
    row["tags"][:] = ["new"]


def tagged_status():
    row = {"key": STATUS, "tags": []}
    tag(row)
    return row


def tagged_name():
    row = {"key": "-".join(NAMES), "tags": []}
    tag(row)
    return row


def tagged_bytes():
    row = {"key": b"".join(CHUNKS), "tags": []}
    tag(row)
    return row


def tagged_total():
    row = {"n": sum(COUNTS), "tags": []}
    tag(row)
    return row


def chained(rows):
    for row in itertools.chain(*rows):
        row[:] = []


def mapped(rows):
    for row in map(list, rows):
        row[:] = []


def reduced(rows, start):
    functools.reduce(lambda a, b: a, rows, start)[:] = []


def next_or(rows, default):
    next(iter([rows]), default)[:] = []


async def gathered(works):
    for result in await asyncio.gather(*works):
        result[:] = []
"#;
    assert_reasons(
        "runs_handed_out",
        "",
        core,
        &[
            ("numbered_from", ""),
            ("numbered", "mutates-params"),
            ("waited_for", ""),
            ("cut", ""),
            ("grouped", ""),
            ("largest", "mutates-params"),
            ("largest_of_new", ""),
            ("largest_of_two", "mutates-params"),
            ("sampled", "nondeterminism"),
            ("added_up", "mutates-params"),
            ("added_up_by_name", "mutates-params"),
            ("read_past_the_class", "mutates-params"),
            ("tagged_status", ""),
            ("tagged_name", ""),
            ("tagged_bytes", ""),
            ("tagged_total", ""),
            ("chained", "mutates-params"),
            ("mapped", ""),
            ("reduced", "mutates-params"),
            ("next_or", "mutates-params"),
            ("gathered", "mutates-params"),
        ],
    );
}

/// A new set or list an operation makes holds the items of its operands: what `a - b` holds is
/// of `a` alone.
#[test]
fn an_operation_on_containers_hands_on_their_items() {
    let core = r#"class Node:
    seen = False


def see(nodes):
    for node in nodes:
        node.seen = True


def either(a: set[Node]):
    see(a | set())


def one(a: set[Node]):
    see(a ^ set())


def both(a: set[Node]):
    see(a & {Node()})


def without(a: set[Node]):
    see(a - set())


def new_without(b: set[Node]):
    see({Node()} - b)


def twice(a: list[Node]):
    see(a * 2)


def either_by_name(a: set[Node]):
    see(a.union(set()))


def either_of_new(b: set[Node]):
    see(set[Node]().union(b))


def either_of_many(rows: list[set[Node]]):
    see(set[Node]().union(*rows))


def one_by_name(a: frozenset[Node]):
    see(a.symmetric_difference(set()))


def both_by_name(a: set[Node]):
    see(a.intersection({Node()}))


def without_by_name(a: set[Node]):
    see(a.difference(set()))


def new_without_by_name(b: set[Node]):
    new = {Node()}
    see(new.difference(b))
"#;
    assert_reasons(
        "runs_set_operations",
        "",
        core,
        &[
            ("either", "mutates-params"),
            ("one", "mutates-params"),
            ("both", "mutates-params"),
            ("without", "mutates-params"),
            ("new_without", ""),
            ("twice", "mutates-params"),
            ("either_by_name", "mutates-params"),
            ("either_of_new", "mutates-params"),
            ("either_of_many", "mutates-params"),
            ("one_by_name", "mutates-params"),
            ("both_by_name", "mutates-params"),
            ("without_by_name", "mutates-params"),
            ("new_without_by_name", ""),
        ],
    );
}

/// The halves of a pair hold different objects: handing one on loses nothing of the other.
#[test]
fn a_pair_gives_what_each_half_holds() {
    let core = r#"KEPT = {}


def kept():
    return KEPT


def fill(target):
    target["a"] = 1


def pair():
    rows, names = [], {}
    fill(names)
    rows.append({"kept": kept()})
    return rows, names


def fill_kept():
    rows, _ = pair()
    fill(rows[0]["kept"])
"#;
    let expected = [("pair", ""), ("fill_kept", "global-state")];
    assert_reasons("runs_pairs", "", core, &expected);
}

/// What a container is given after a call was handed it belongs to what the function gives back
/// and changes, as what it was given before does.
#[test]
fn a_container_filled_after_it_was_handed_on_holds_what_it_was_given() {
    let core = r#"KEPT = {}


def kept():
    return KEPT


def fill(target):
    target["a"] = 1


def look(rows):
    return len(rows)


def row_of_kept(key):
    row = {"id": key}
    look(row)
    row["q"] = kept()
    return row


def rows_of_kept():
    rows = []
    look(rows)
    rows.append(kept())
    return rows


def row_of_new(key):
    row = {"id": key}
    look(row)
    row["q"] = {}
    return row


def rows_of_new():
    rows = []
    look(rows)
    rows.append({})
    return rows


def fill_in_row():
    fill(row_of_kept(1)["q"])


def fill_in_rows():
    fill(rows_of_kept()[0])


def fill_new_in_row():
    fill(row_of_new(1)["q"])


def fill_new_in_rows():
    fill(rows_of_new()[0])


def fill_far_below():
    row = {"id": 1}
    look(row)
    row["q"] = kept()
    row["q"]["x"]["y"]["z"]["a"] = 1
"#;
    assert_reasons(
        "runs_filled_later",
        "",
        core,
        &[
            ("row_of_kept", ""),
            ("rows_of_kept", ""),
            ("fill_in_row", "global-state"),
            ("fill_in_rows", "global-state"),
            ("fill_new_in_row", ""),
            ("fill_new_in_rows", ""),
            ("fill_far_below", "global-state"),
        ],
    );
}

/// What an initializer puts in the new object is still its caller's: only the new object is its
/// own to change.
#[test]
fn an_initializer_changes_what_it_was_given() {
    let core = r#"class Mapping:
    def __init__(self, cache):
        self.cache = cache
        self.cache["ready"] = True


class Parent:
    def __init__(self, child):
        self.child = child
        self.child.owner = self


class ByName:
    def __init__(self, child):
        self.child = child
        setattr(self.child, "owner", self)


class Rows:
    def __init__(self, rows):
        self.rows = rows
        for row in self.rows:
            row.owner = self


class Extends:
    def __init__(self, rows):
        self.rows = rows
        self.rows[0] = 1


class New:
    def __init__(self, first):
        self.rows = []
        self.rows.append(first)
        self.size = 0
        self.size += 1


class Copies:
    def __init__(self, rows):
        self.rows = list(rows)
        self.rows.append(1)


class Later:
    def keep(self, rows):
        self.rows = rows
        self.rows[0] = 1

    def fill(self):
        self.rows[0] = 1
"#;
    let changes = "mutates-params";
    let p = assert_reasons(
        "runs_stored_by_init",
        "",
        core,
        &[
            ("Mapping.__init__", changes),
            ("Parent.__init__", changes),
            ("ByName.__init__", changes),
            ("Rows.__init__", changes),
            ("Extends.__init__", changes),
            ("New.__init__", ""),
            ("Copies.__init__", ""),
            ("Later.keep", changes),
            ("Later.fill", changes),
        ],
    );
    let changed = |name: &str| -> Vec<String> {
        let functions = inspected(&p);
        let mut all = functions.iter();
        let function = all.find(|f| f["function"]["qualname"] == name).unwrap();
        let params = function["changes"]["params"].as_array().unwrap().iter();
        (params.map(|p| p["param"].as_str().unwrap().to_owned())).collect()
    };
    assert_eq!(changed("Later.keep"), ["self", "rows"]);
    assert_eq!(changed("Later.fill"), ["self"]);
}

/// A callable heki does not know, handed to a call that runs it, is a call it cannot resolve,
/// whichever party runs it. What a coroutine does counts where it is made.
#[test]
fn an_unknown_callable_handed_to_a_starter_is_unresolved() {
    let p = Project::new("runs_unknown_callable");
    p.write("app/__init__.py", "")
        .write(
            "app/core.py",
            r#"import asyncio
from concurrent.futures import ThreadPoolExecutor

import trio
from anyio.abc import TaskGroup
from fastapi import BackgroundTasks


def on_a_loop(group: TaskGroup, job):
    group.start_soon(job)


def in_a_nursery(nursery: trio.Nursery, job):
    nursery.start_soon(job)


def after_the_response(background: BackgroundTasks, job):
    background.add_task(job)


def on_a_pool(pool: ThreadPoolExecutor, job):
    pool.submit(job)


def ours():
    return 1


def known(group: TaskGroup, background: BackgroundTasks):
    group.start_soon(ours)
    background.add_task(ours)


async def a_coroutine(coro):
    await asyncio.create_task(coro)
"#,
        )
        .write(
            "heki.toml",
            "[lint]\nselect = [\"EFF201\"]\n\n[[effect-boundaries]]\nname = \"b\"\nscopes = [\"app.core.*\"]\nforbid = [\"fs\"]\nunresolved = \"report\"\n",
        );
    let (_, stdout, stderr) = p.check(&["--output-format", "json"]);
    let reports: Vec<Value> = serde_json::from_str(&stdout).expect(&stderr);
    let found: Vec<(&str, &str)> = (reports.iter())
        .map(|r| {
            (
                r["qualname"].as_str().unwrap(),
                r["target"].as_str().unwrap(),
            )
        })
        .collect();
    let unresolved = "b:unresolved-calls";
    assert_eq!(
        found,
        [
            ("on_a_loop", unresolved),
            ("in_a_nursery", unresolved),
            ("after_the_response", unresolved),
            ("on_a_pool", unresolved),
        ]
    );
}

/// What a class body binds is one object for all instances, also reached through one of them,
/// unless a method gives each instance its own.
#[test]
fn a_change_through_an_instance_may_be_of_its_class() {
    let core = r#"from collections import defaultdict
from dataclasses import dataclass, field
from typing import ClassVar

from pydantic import BaseModel

KEPT = [0]


class Registry:
    entries: ClassVar[dict] = {}
    plain = {}
    by_key = defaultdict(list)
    url = "https://example.com"
    kind = None
    size = 0

    def add(self, key):
        self.entries[key] = 1

    def grow(self):
        self.size += 1


class Child(Registry):
    pass


class Own:
    rows = [0]

    def __init__(self):
        self.rows = [0]

    def put(self):
        self.rows[0] = 1


class OwnInBase(Own):
    rows = [0]

    def put_here(self):
        self.rows[0] = 1


class Base:
    rows = [0]

    def put(self):
        self.rows[0] = 1


class OwnInChild(Base):
    def __init__(self):
        self.rows = [0]


@dataclass
class Fields:
    rows: list = field(default_factory=list)


class Model(BaseModel):
    rows: list = [0]


class Bound:
    rows = [0]


def bind():
    bound = Bound()
    bound.rows = [0]
    return bound


def added():
    Child().entries["x"] = 1


def named():
    registry = Registry()
    registry.plain["x"] = 1


def by_key():
    Registry().by_key["x"] = [1]


def mark(target):
    target.done = True


def of_constants():
    mark(Registry().url)
    mark(Registry().kind)


def through_the_class():
    Registry.entries["x"] = 1


def of_an_imported_list():
    from app.core import KEPT

    KEPT[0] = 1


def by_a_method():
    Registry().add("x")


def of_a_field():
    Fields().rows[0] = 1


def of_a_model():
    Model().rows[0] = 1


def bound_by_a_function():
    Bound().rows[0] = 1


def in_a_local_class():
    class Local:
        rows = [0]

    Local().rows[0] = 1
"#;
    let shared = "global-state";
    let p = assert_reasons(
        "runs_class_attributes",
        "",
        core,
        &[
            ("Registry.add", "global-state mutates-params"),
            ("Registry.grow", "mutates-params"),
            ("Own.put", "mutates-params"),
            ("OwnInBase.put_here", "mutates-params"),
            ("Base.put", "mutates-params"),
            ("added", shared),
            ("named", shared),
            ("by_key", shared),
            ("of_constants", ""),
            ("through_the_class", shared),
            ("of_an_imported_list", shared),
            ("by_a_method", shared),
            ("bind", ""),
            ("of_a_field", ""),
            ("of_a_model", ""),
            ("bound_by_a_function", ""),
            ("in_a_local_class", ""),
        ],
    );
    let (_, stdout, _) = p.check(&["--output-format", "concise"]);
    for said in [
        "`added` changes global state (`Child`)",
        "`of_an_imported_list` changes global state (a module global)",
    ] {
        assert!(stdout.contains(said), "{said}: {stdout}");
    }
}

/// What a function gives where there is nothing to iterate, and the value it puts at every key,
/// are what it was given.
#[test]
fn a_fallback_and_a_shared_value_are_handed_out() {
    let core = r#"import functools


class Row:
    done = False


def value(row):
    rows = dict.fromkeys(("a", "b"), row)
    rows["a"].done = True


def key(names):
    rows = dict.fromkeys(names, Row())
    rows["a"].done = True


def keys(rows):
    for row in dict.fromkeys(rows):
        row.done = True


def least(rows, row):
    min(rows, default=row).done = True


def least_of_new(row):
    min([], default=row).done = True


def least_or_new(rows):
    min([[rows]], default=[])[:] = []


def total(lists, items):
    sum(lists, start=items)[:] = []


def total_by_place(lists, items):
    sum(lists, items)[:] = []


def total_of_new(lists):
    sum(lists, start=[])[:] = []


def reduced(rows, row):
    functools.reduce(lambda a, b: a, rows, initial=row).done = True
"#;
    let changes = "mutates-params";
    let p = assert_reasons(
        "runs_fallbacks",
        "",
        core,
        &[
            ("value", changes),
            ("key", ""),
            ("keys", changes),
            ("least", changes),
            ("least_of_new", changes),
            ("least_or_new", ""),
            ("total", changes),
            ("total_by_place", changes),
            ("total_of_new", ""),
            ("reduced", changes),
        ],
    );
    let functions = inspected(&p);
    let changed = |name: &str| -> Vec<&str> {
        let mut all = functions.iter();
        let function = all.find(|f| f["function"]["qualname"] == name).unwrap();
        let params = function["changes"]["params"].as_array().unwrap().iter();
        params.map(|p| p["param"].as_str().unwrap()).collect()
    };
    assert_eq!(changed("least"), ["rows", "row"]);
    assert_eq!(changed("total"), ["items"]);
    assert_eq!(changed("reduced"), ["rows", "row"]);
}

/// A function of the library that an API runs gets the arguments by keyword, and those a
/// `functools.partial` object holds, as when the code calls it.
#[test]
fn a_library_function_an_api_runs_gets_every_argument() {
    let core = r#"import atexit
import functools
import locale
import threading


def by_name():
    atexit.register(locale.setlocale, locale.LC_TIME, locale="C")


def by_place():
    atexit.register(locale.setlocale, locale.LC_TIME, "C")


def only_reads():
    atexit.register(locale.setlocale, locale.LC_TIME)


def held():
    atexit.register(functools.partial(locale.setlocale, locale.LC_TIME, "C"))


def held_by_name():
    atexit.register(functools.partial(locale.setlocale, locale=None), locale.LC_TIME)


def held_and_given():
    atexit.register(functools.partial(locale.setlocale, locale.LC_TIME), "C")


def held_and_reads():
    atexit.register(functools.partial(locale.setlocale, locale.LC_TIME))


def held_and_replaced(options):
    atexit.register(functools.partial(locale.setlocale, locale=None), **options)


def on_a_thread():
    threading.Thread(
        target=locale.setlocale, args=(locale.LC_TIME,), kwargs={"locale": "C"}
    ).start()


def on_a_thread_with(options):
    threading.Thread(
        target=locale.setlocale, args=(locale.LC_TIME,), kwargs={**options}
    ).start()
"#;
    let sets = "global-state";
    assert_reasons(
        "runs_every_argument",
        "",
        core,
        &[
            ("by_name", sets),
            ("by_place", sets),
            ("only_reads", ""),
            ("held", sets),
            ("held_by_name", ""),
            ("held_and_given", sets),
            ("held_and_reads", ""),
            ("held_and_replaced", sets),
            ("on_a_thread", "global-state thread_start"),
            ("on_a_thread_with", "global-state thread_start"),
        ],
    );
}

/// A loop, a comprehension, a `yield from`, an `await` and an `async with` do what the methods of
/// their value do that Python runs for them, with the steps of the iterator `__iter__` returns, on
/// each class of the project the value may be of.
#[test]
fn a_loop_does_what_the_methods_of_its_value_do() {
    let kinds = r#"from collections.abc import Iterator


class Rows:
    def __iter__(self) -> Iterator[int]:
        print("x")
        yield 1


class Items:
    def __getitem__(self, at: int) -> int:
        print("x")
        return at


class Steps:
    def __next__(self) -> int:
        print("x")
        return 0

    async def __anext__(self) -> int:
        print("x")
        return 0


class Stepped:
    def __iter__(self) -> Steps:
        return Steps()

    def __aiter__(self) -> Steps:
        return Steps()


class Own:
    def __iter__(self) -> "Own":
        return self

    def __next__(self) -> int:
        self.at = 1
        return 0


class Quiet:
    def __iter__(self) -> Iterator[int]:
        return iter([1])


class Later:
    def __await__(self) -> Iterator[None]:
        print("x")
        yield


class Session:
    async def __aenter__(self) -> "Session":
        print("x")
        return self

    async def __aexit__(self, *error: object) -> None:
        pass


class Left:
    async def __aenter__(self) -> "Left":
        return self

    async def __aexit__(self, *error: object) -> None:
        print("x")


class Many:
    def __iter__(self) -> Iterator[int]:
        print("x")
        return iter([1])


class Many0(Many):
    def __iter__(self) -> Iterator[int]:
        return iter([0])


class Many1(Many):
    def __iter__(self) -> Iterator[int]:
        return iter([1])


class Many2(Many):
    def __iter__(self) -> Iterator[int]:
        return iter([2])


class Many3(Many):
    def __iter__(self) -> Iterator[int]:
        return iter([3])


class Many4(Many):
    def __iter__(self) -> Iterator[int]:
        return iter([4])


class Many5(Many):
    def __iter__(self) -> Iterator[int]:
        return iter([5])


class Many6(Many):
    def __iter__(self) -> Iterator[int]:
        return iter([6])


class Many7(Many):
    def __iter__(self) -> Iterator[int]:
        return iter([7])


class Many8(Many):
    def __iter__(self) -> Iterator[int]:
        return iter([8])
"#;
    let core = r#"from collections.abc import Iterator

from app.kinds import Items, Later, Left, Many, Own, Quiet, Rows, Session, Stepped


def loops(a: Rows) -> None:
    for _ in a:
        pass


def comprehended(a: Rows) -> list[int]:
    return [n for n in a]


def generated(a: Rows) -> int:
    return sum(n for n in a)


def yielded(a: Rows) -> Iterator[int]:
    yield from a


def nested(a: list[Rows]) -> list[int]:
    return [n for rows in a for n in rows]


def by_items(a: Items) -> None:
    for _ in a:
        pass


def items_yielded(a: Items) -> Iterator[int]:
    yield from a


def one_of_a_union(a: Rows | list[int]) -> None:
    for _ in a:
        pass


def maybe(a: Rows | None) -> list[int]:
    return [] if a is None else [n for n in a]


def stepped(a: Stepped) -> None:
    for _ in a:
        pass


def steps_itself(a: Own) -> None:
    for _ in a:
        pass


def steps_new() -> None:
    for _ in Own():
        pass


def quiet(a: Quiet) -> list[int]:
    return [n for n in a]


def many(a: Many) -> list[int]:
    return [n for n in a]


def plain(a: list[int]) -> int:
    return sum(n for n in a)


async def waits(a: Later) -> None:
    await a


async def enters(a: Session) -> None:
    async with a:
        pass


async def leaves(a: Left) -> None:
    async with a:
        pass


async def async_loop(a: Stepped) -> None:
    async for _ in a:
        pass


async def async_comprehended(a: Stepped) -> list[int]:
    return [n async for n in a]
"#;
    let expected = &[
        ("loops", "output"),
        ("comprehended", "output"),
        ("generated", "output"),
        ("yielded", "output"),
        ("nested", "output"),
        ("by_items", "output"),
        ("items_yielded", "output"),
        ("one_of_a_union", "output"),
        ("maybe", "output"),
        ("stepped", "output"),
        ("steps_itself", "mutates-params"),
        ("steps_new", ""),
        ("quiet", ""),
        ("many", "unresolved-calls"),
        ("plain", ""),
        ("waits", "output"),
        ("enters", "output"),
        ("leaves", "output"),
        ("async_loop", "output"),
        ("async_comprehended", "output"),
    ];
    assert_reasons_beside("loops_run", ("app/kinds.py", kinds), core, expected);
}

/// An access a boundary cannot judge is no call for `heki recommend`, whose counts of blind
/// calls stay what they are without the boundary.
#[test]
fn an_access_that_runs_code_is_no_blind_call_of_the_recommendations() {
    let p = Project::new("access_no_blind_call");
    p.write(
        "app.py",
        r#"class Order:
    @property
    def note(self) -> str:
        return ""

    @note.setter
    def note(self, value: str) -> None:
        print("set")


def assigns(order: Order, run) -> None:
    order.note = "paid"
    run()
"#,
    );
    let blind = |config: &str| {
        p.write("heki.toml", config);
        let (code, out, err) = p.heki(&["dump-recommend-facts", "."]);
        assert_eq!(code, 0, "{out}\n{err}");
        serde_json::from_str::<Value>(&out).unwrap()["blind_spots"].take()
    };
    let without = blind("");
    assert_eq!(without["totals"]["unresolved"]["calls"], 1, "{without:#}");
    let boundary =
        "[[effect-boundaries]]\nname = \"b\"\nscopes = [\"app.*\"]\nforbid = [\"pure\"]\n";
    assert_eq!(blind(boundary), without);
}

/// A function handed to a library call that runs it does what it does for the function making
/// that call: where the call runs it, or where the object that keeps it is made.
#[test]
fn a_function_a_library_calls_counts_where_the_library_is_called() {
    let core = r#"import _thread
import asyncio
import atexit
import bisect
import collections
import concurrent.futures
import contextlib
import contextvars
import functools
import gettext
import heapq
import io
import itertools
import json
import os
import re
import threading
import unittest
import weakref
from collections.abc import Callable

LOG = []
PATTERN = re.compile("a")


def loud(*args):
    LOG.append(args)
    return "x"


def quiet(*args):
    return "x"


async def later(*args):
    LOG.append(args)


class Loud:
    def __init__(self, *args):
        LOG.append(args)


def replaces(text: str):
    return re.sub("a", loud, text)


def replaces_with_text(text: str):
    return re.sub("a", "b", text)


def replaces_by_keyword(text: str):
    return re.subn(pattern="a", repl=loud, string=text)


def replaces_of_a_pattern(text: str):
    return PATTERN.sub(loud, text)


def replaces_by_a_lambda(text: str):
    return re.sub("a", lambda m: loud(m), text)


def replaces_by_a_partial(text: str):
    return re.sub("a", functools.partial(loud, "b"), text)


def dumps(value: object):
    return json.dumps(value, default=loud)


def dumps_quietly(value: object):
    return json.dumps(value, default=quiet)


def dumps_with_no_default(value: object):
    return json.dumps(value, default=None)


def loads(text: str):
    return json.loads(text, object_hook=quiet, parse_float=loud)


def loads_pairs(text: str):
    return json.loads(text, object_hook=loud, object_pairs_hook=quiet)


def loads_with_no_pairs_hook(text: str):
    return json.loads(text, object_hook=loud, object_pairs_hook=None)


def loads_some_pairs(text: str, flag: bool):
    return json.loads(text, object_hook=loud, object_pairs_hook=quiet if flag else None)


def makes_a_decoder():
    return json.JSONDecoder(object_hook=loud)


def dumps_by_a_mapping(value: object):
    return json.dumps(value, **{"default": loud})


def dumps_by_an_unknown_mapping(value: object, options: dict):
    return json.dumps(value, **options)


def makes_a_default_dict():
    return collections.defaultdict(loud)


def makes_a_default_dict_of_objects():
    return collections.defaultdict(Loud)


def calls_until():
    return list(iter(loud, "x"))


def iterates(rows: list[str]):
    return list(iter(rows))


def accumulates(rows: list[str]):
    return list(itertools.accumulate(rows, loud))


def compares(rows: list[str]):
    return sorted(rows, key=functools.cmp_to_key(loud))


def largest(rows: list[str]):
    return heapq.nlargest(1, rows, key=loud)


def finds(rows: list[str]):
    return bisect.bisect(rows, "x", key=loud), bisect.bisect_left(rows, "x", key=loud)


def walks(top: str):
    return [names for _, names, _ in os.walk(top, onerror=loud)]


def walks_nothing(top: str):
    os.walk(top, onerror=loud)


async def serves():
    return await asyncio.start_server(later)


async def serves_nothing():
    asyncio.start_server(later)


def opens(path: str):
    return io.open(path, opener=loud)


def opens_a_descriptor(descriptor: int):
    return os.fdopen(descriptor, opener=loud)


def translates(domain: str):
    return gettext.translation(domain, None, None, Loud)


def refers(value: Loud):
    return weakref.ref(value, loud)


def makes_a_barrier():
    return threading.Barrier(2, action=loud)


def forks():
    os.register_at_fork(before=loud, after_in_child=quiet)


def adds_a_callback(task: asyncio.Task):
    task.add_done_callback(loud)


async def adds_a_reader(loop: asyncio.BaseEventLoop):
    loop.add_reader(0, loud)


async def pushes(stack: contextlib.AsyncExitStack):
    stack.push_async_callback(later)


def passes_an_unknown(value: object, encode):
    return json.dumps(value, default=encode)


def unpacks(rows: list[str]):
    return json.dumps(*rows, default=loud)


def replaces_by_an_unknown(text: str, new):
    return re.sub("a", new, text)


def replaces_by_an_attribute(text: str, row):
    return PATTERN.sub(row.new, text)


def replaces_by_a_callable(text: str, new: Callable[[re.Match[str]], str]):
    return re.sub("a", new, text)


def fills(rows: list[str], *args):
    rows.append("x")


def fills_by_keyword(rows: list[str]):
    fills(rows=rows)


def fills_what_the_code_leaves_out():
    fills()


def cleans_up_after_a_module(rows: list[str]):
    unittest.addModuleCleanup(fills, rows, 1)


def cleans_up_on_its_own():
    unittest.addModuleCleanup(fills, [])


def cleans_up_unpacked(rows: list[list[str]]):
    unittest.addModuleCleanup(fills, *rows)


def cleans_up_partly_unpacked(rows: list[str], more: list[str]):
    unittest.addModuleCleanup(fills, rows, *more)


def starts_a_thread(rows: list[str]):
    _thread.start_new_thread(fills, (rows,))


def starts_a_loud_thread():
    _thread.start_new_thread(loud, ())


def makes_workers(rows: list[str]):
    return concurrent.futures.ThreadPoolExecutor(initializer=fills, initargs=(rows,))


def logs(fd: list[int] = LOG):
    fd.append(1)


async def hands_a_reader_nothing(loop: asyncio.BaseEventLoop):
    loop.add_reader(fd=0, callback=logs)


async def hands_a_reader_its_rows(loop: asyncio.BaseEventLoop, rows: list[str]):
    loop.add_reader(0, fills, rows)


def runs_in_a_context(context: contextvars.Context):
    return context.run(loud)


def adds_through_the_class(future: asyncio.Future):
    asyncio.Future.add_done_callback(future, loud)


def completes(found: dict):
    found["size"] = len(found)
    return found


def completes_and_logs(found: dict):
    LOG.append(1)
    return completes(found)


def reads_and_completes(text: str):
    return json.loads(text, object_hook=completes)


def reads_and_logs(text: str):
    return json.loads(text, object_hook=completes_and_logs)


def compares_completed(rows: list[dict]):
    return heapq.nlargest(1, rows, key=completes)


class Tasks:
    def __init__(self):
        self.tasks: set[asyncio.Task] = set()

    def forgets(self, task: asyncio.Task):
        task.add_done_callback(self.tasks.discard)


class Parser:
    def __init__(self, grammar: str, **options):
        options["grammar"] = grammar
        self.options = options


class Filler:
    def __init__(self, rows: list[str]):
        rows.append("x")


def fills_at_exit(rows: list[str]):
    atexit.register(functools.partial(Filler, rows))


def parses_at_exit():
    atexit.register(functools.partial(Parser, "a"), start="b")


def makes_a_default_dict_of_parsers():
    return collections.defaultdict(functools.partial(Parser, "a"))


class Case(unittest.TestCase):
    def test_fails(self):
        self.assertRaises(ValueError, loud, 1)

    def test_fails_quietly(self):
        self.assertRaises(ValueError, quiet, 1)

    def test_fails_on_its_own(self):
        self.assertRaises(ValueError, fills, [])

    def test_fails_to_build(self):
        self.assertRaises(ValueError, Parser, "a", start="b")

    def test_fails_to_fill(self, rows: list[str]):
        self.assertRaises(ValueError, Filler, rows)
"#;
    assert_reasons(
        "runs_library_callbacks",
        "",
        core,
        &[
            ("replaces", "global-state"),
            ("replaces_with_text", ""),
            ("replaces_by_keyword", "global-state"),
            ("replaces_of_a_pattern", "global-state"),
            ("replaces_by_a_lambda", "global-state"),
            ("replaces_by_a_partial", "global-state"),
            ("dumps", "global-state"),
            ("dumps_quietly", ""),
            ("dumps_with_no_default", ""),
            ("loads", "global-state"),
            ("loads_pairs", ""),
            ("loads_with_no_pairs_hook", "global-state"),
            ("loads_some_pairs", "global-state"),
            ("makes_a_decoder", "global-state"),
            ("dumps_by_a_mapping", "global-state"),
            ("dumps_by_an_unknown_mapping", ""),
            ("makes_a_default_dict", "global-state"),
            ("makes_a_default_dict_of_objects", "global-state"),
            ("calls_until", "global-state"),
            ("iterates", ""),
            ("accumulates", "global-state"),
            ("compares", "global-state unresolved-calls"),
            ("largest", "global-state"),
            ("finds", "global-state"),
            ("walks", "global-state fs"),
            ("walks_nothing", ""),
            ("serves", "global-state net"),
            ("serves_nothing", "net"),
            ("opens", "global-state fs"),
            ("opens_a_descriptor", "fs"),
            ("translates", "global-state fs"),
            ("refers", "global-state"),
            ("makes_a_barrier", "global-state"),
            ("forks", "global-state"),
            ("adds_a_callback", "global-state"),
            ("adds_a_reader", "global-state unknown:asyncio"),
            ("pushes", "global-state"),
            ("passes_an_unknown", "unresolved-calls"),
            ("unpacks", "global-state"),
            ("replaces_by_an_unknown", ""),
            ("replaces_by_an_attribute", ""),
            ("replaces_by_a_callable", "unresolved-calls"),
            ("fills_by_keyword", "mutates-params"),
            ("fills_what_the_code_leaves_out", "global-state"),
            ("cleans_up_after_a_module", "mutates-params"),
            ("cleans_up_on_its_own", ""),
            ("cleans_up_unpacked", "global-state"),
            ("cleans_up_partly_unpacked", "mutates-params"),
            ("starts_a_thread", ""),
            ("starts_a_loud_thread", "global-state"),
            ("makes_workers", ""),
            ("hands_a_reader_nothing", "global-state unknown:asyncio"),
            ("hands_a_reader_its_rows", "mutates-params unknown:asyncio"),
            ("runs_in_a_context", ""),
            ("adds_through_the_class", ""),
            ("reads_and_completes", ""),
            ("reads_and_logs", "global-state"),
            ("compares_completed", "global-state"),
            ("Tasks.forgets", "mutates-params"),
            ("fills_at_exit", "mutates-params"),
            ("parses_at_exit", ""),
            ("makes_a_default_dict_of_parsers", ""),
            ("Case.test_fails", "global-state"),
            ("Case.test_fails_quietly", ""),
            ("Case.test_fails_on_its_own", ""),
            ("Case.test_fails_to_build", ""),
            ("Case.test_fails_to_fill", "mutates-params"),
        ],
    );
}

/// A function that another thread calls blocks that thread, not the one that hands it over. A thread
/// the call starts runs it, whether or not the code reads what the call returns.
#[test]
fn a_function_a_library_calls_on_another_thread_does_not_block() {
    let core = r#"import _thread
import re
import time
from concurrent.futures import ThreadPoolExecutor
from multiprocessing.pool import ThreadPool

LOG = []


def slow(*args):
    time.sleep(1)
    LOG.append(args)
    return "x"


def replaces(text: str):
    return re.sub("a", slow, text)


def starts_a_thread():
    _thread.start_new_thread(slow, ())


def makes_an_executor():
    return ThreadPoolExecutor(initializer=slow)


def makes_a_pool():
    return ThreadPool(2, slow)
"#;
    let functions = [
        ("replaces", "blocking"),
        ("starts_a_thread", ""),
        ("makes_an_executor", ""),
        ("makes_a_pool", ""),
    ];
    for (function, blocks) in functions {
        for (forbid, expected) in [("blocking", blocks), ("global-state", "global-state")] {
            let p = Project::new(&format!("runs_on_a_thread_{function}_{forbid}"));
            p.write("app/__init__.py", "")
                .write("app/core.py", core)
                .write(
                    "heki.toml",
                    &format!(
                        "[lint]\nselect = [\"EFF201\"]\n\n[[effect-boundaries]]\nname = \"b\"\n\
                         scopes = [\"app.core.{function}\"]\nforbid = [\"{forbid}\"]\n"
                    ),
                );
            let (code, stdout, stderr) = p.check(&["--output-format", "json"]);
            assert_eq!(
                code,
                i32::from(!expected.is_empty()),
                "{function} {forbid}: {stdout}{stderr}"
            );
        }
    }
}

/// A class handed to a worker builds an object there, which its `__init__` may fill.
#[test]
fn a_class_handed_to_a_worker_makes_a_new_object() {
    let core = r#"import asyncio
from concurrent.futures import ThreadPoolExecutor

LOG = []


class Parser:
    def __init__(self, grammar: str):
        self.grammar = grammar


class Filler:
    def __init__(self, rows: list[str]):
        rows.append("x")


class Loud:
    def __init__(self):
        LOG.append(1)


def submits(pool: ThreadPoolExecutor):
    pool.submit(Parser, "a")


async def on_a_thread():
    return await asyncio.to_thread(Parser, "a")


def fills(pool: ThreadPoolExecutor, rows: list[str]):
    pool.submit(Filler, rows)


def fills_its_own(pool: ThreadPoolExecutor):
    pool.submit(Filler, [])


def logs(pool: ThreadPoolExecutor):
    pool.submit(Loud)
"#;
    assert_reasons(
        "runs_classes_on_workers",
        "",
        core,
        &[
            ("submits", "thread_start"),
            ("on_a_thread", "thread_start"),
            ("fills", "thread_start mutates-params"),
            ("fills_its_own", "thread_start"),
            ("logs", "global-state thread_start"),
        ],
    );
}

/// A default factory of a dataclass or of a pydantic model runs where a call builds an instance
/// and leaves its field out, whichever class of the MRO declares the field.
#[test]
fn a_default_factory_counts_where_an_instance_is_built() {
    let core = r#"import dataclasses
import functools
import uuid
from collections import defaultdict
from concurrent.futures import ThreadPoolExecutor
from dataclasses import KW_ONLY, InitVar, dataclass, field

from pydantic import BaseModel, Field

from app import parts

LOG = []


def loud(*args):
    LOG.append(args)
    return 1


@dataclass
class Row:
    name: str = ""
    n: int = field(default_factory=loud)


@dataclass
class Longer(Row):
    m: int = 0


@dataclass
class Replaced(Row):
    n: int = 0


@dataclass
class Written(Row):
    def __init__(self):
        self.n = 1


@dataclass
class Counted:
    n: int = field(default_factory=loud)

    def __post_init__(self):
        self.n += 1


@dataclass
class Named:
    name: str
    _: KW_ONLY
    n: int = field(default_factory=loud)


@dataclass
class LeftOut:
    name: str
    n: int = field(init=False, default_factory=loud)


@dataclass
class Seeded:
    seed: InitVar[int]
    n: int = field(default_factory=loud)


@dataclass(init=False)
class Bare:
    n: int = field(default_factory=loud)


class Plain:
    counts = defaultdict(default_factory=loud)


@dataclass
class ByLambda:
    n: int = field(default_factory=lambda: loud(1))


@dataclass
class ByLambdas:
    n: int = field(default_factory=lambda: loud(1))
    m: int = field(default_factory=lambda: 1)


@dataclass
class ByPartial:
    n: int = field(default_factory=functools.partial(loud, 1))


@dataclass
class ByAttribute:
    n: int = dataclasses.field(default_factory=parts.loud)


@dataclass
class Asked:
    name: str = field(default_factory=input)


@dataclass
class Tagged:
    tags: list[str] = field(default_factory=list)


@dataclass
class Endless:
    inner: "Endless" = field(default_factory=lambda: Endless())


class Loud:
    def __init__(self):
        LOG.append(1)


@dataclass
class HoldsLoud:
    loud: Loud = field(default_factory=Loud)


class User(BaseModel):
    name: str
    key: uuid.UUID = Field(default_factory=uuid.uuid4, description="its key")
    nick: str = Field(default="", alias="handle")


class Admin(User):
    level: int = 0


class Guest(User):
    key: uuid.UUID


def builds():
    return Row()


def builds_with_a_name():
    return Row("x")


def builds_with_the_field():
    return Row(n=1)


def builds_with_every_position():
    return Row("x", 1)


def builds_unpacked():
    return Row(*("x", 1))


def builds_by_a_mapping():
    return Row(**{"n": 1})


def builds_longer():
    return Longer(m=1)


def builds_replaced():
    return Replaced()


def builds_written():
    return Written()


def counts():
    return Counted()


def counts_from_one():
    return Counted(1)


def builds_named():
    return Named("x")


def builds_named_with_the_field():
    return Named("x", n=1)


def leaves_out():
    return LeftOut("x")


def seeds():
    return Seeded(1)


def seeds_with_the_field():
    return Seeded(1, 2)


def builds_bare():
    return Bare()


def builds_plain():
    return Plain()


def builds_by_a_lambda():
    return ByLambda()


def builds_by_one_of_two_lambdas():
    return ByLambdas(n=1)


def builds_by_a_partial():
    return ByPartial()


def builds_by_an_attribute():
    return ByAttribute()


def asks():
    return Asked()


def builds_quietly():
    return Tagged()


def builds_without_end():
    return Endless()


def builds_an_object():
    return HoldsLoud()


def builds_a_user():
    return User(name="x")


def builds_a_user_with_a_key(key: uuid.UUID):
    return User(name="x", key=key)


def builds_a_user_by_another_name():
    return User(name="x", handle="y")


def builds_an_admin():
    return Admin(name="x", level=1)


def builds_a_guest(key: uuid.UUID):
    return Guest(name="x", key=key)


def builds_each(names: list[str]):
    return [Row(name) for name in names]


def hands_the_class_on(names: list[str]):
    return list(map(Row, names))


def names_the_class():
    return Row
"#;
    assert_reasons_beside(
        "runs_default_factories",
        (
            "app/parts.py",
            "LOG = []\n\n\ndef loud():\n    LOG.append(1)\n    return 1\n",
        ),
        core,
        &[
            ("builds", "global-state"),
            ("builds_with_a_name", "global-state"),
            ("builds_with_the_field", ""),
            ("builds_with_every_position", ""),
            ("builds_unpacked", ""),
            ("builds_by_a_mapping", ""),
            ("builds_longer", "global-state"),
            ("builds_replaced", ""),
            ("builds_written", ""),
            ("counts", "global-state"),
            ("counts_from_one", ""),
            ("builds_named", "global-state"),
            ("builds_named_with_the_field", ""),
            ("leaves_out", "global-state"),
            ("seeds", "global-state"),
            ("seeds_with_the_field", ""),
            ("builds_bare", ""),
            ("builds_plain", ""),
            ("builds_by_a_lambda", "global-state"),
            ("builds_by_one_of_two_lambdas", ""),
            ("builds_by_a_partial", ""),
            ("builds_by_an_attribute", "global-state"),
            ("asks", "output fs"),
            ("builds_quietly", ""),
            ("builds_without_end", ""),
            ("builds_an_object", "global-state"),
            ("builds_a_user", "nondeterminism"),
            ("builds_a_user_with_a_key", ""),
            ("builds_a_user_by_another_name", ""),
            ("builds_an_admin", "nondeterminism"),
            ("builds_a_guest", ""),
            ("builds_each", "global-state"),
            ("hands_the_class_on", ""),
            ("names_the_class", ""),
        ],
    );
}

/// `allow-calls` naming a class allows what building an instance runs, and no other call.
#[test]
fn a_boundary_that_allows_a_class_allows_its_default_factories() {
    let p = Project::new("allows_default_factories");
    p.write("app/__init__.py", "").write(
        "app/core.py",
        r#"import uuid
from dataclasses import dataclass, field

LOG = []


def loud():
    LOG.append(1)
    return 1


class Loud:
    def __init__(self):
        LOG.append(1)


@dataclass
class Row:
    n: int = field(default_factory=loud)
    held: Loud = field(default_factory=Loud)
    key: uuid.UUID = field(default_factory=uuid.uuid4)


def builds():
    return Row()


def builds_and_calls():
    return Row(n=loud())
"#,
    );
    let check = |scope: &str, allows: &str| {
        p.write(
            "heki.toml",
            &format!(
                "[lint]\nselect = [\"EFF201\"]\n\n[[effect-boundaries]]\nname = \"b\"\n\
                 scopes = [\"app.core.{scope}\"]\nforbid = [\"global-state\", \"nondeterminism\"]\n\
                 unused-allowances = \"warning\"\nallow-calls = [{allows}]\n"
            ),
        );
        let (_, stdout, stderr) = p.check(&["--output-format", "json"]);
        let reports: Vec<Value> = serde_json::from_str(&stdout).unwrap();
        let targets = reports.iter().map(|r| r["target"].as_str().unwrap());
        let targets: BTreeSet<String> = targets.map(str::to_owned).collect();
        (
            targets.into_iter().collect::<Vec<_>>().join(" "),
            stderr.contains("allowed no"),
        )
    };
    let both = "b:global-state b:nondeterminism".to_owned();
    assert_eq!(check("builds", ""), (both.clone(), false));
    assert_eq!(check("builds", "\"app.core.Row\""), (String::new(), false));
    let one = "b:global-state".to_owned();
    assert_eq!(
        check("builds", "\"app.core.loud\", \"uuid.uuid4\""),
        (one.clone(), false)
    );
    assert_eq!(check("builds_and_calls", "\"app.core.Row\""), (one, false));
}
