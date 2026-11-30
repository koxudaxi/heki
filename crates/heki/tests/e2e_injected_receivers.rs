//! Receivers a constructor injects, end to end through the real binary: an object a class's
//! `__init__` stores as passed (`self.loader = loader`) is, where the construction is in view, an
//! instance of exactly the class the call passed (a module global, a local), and a call of a
//! method that calls the stored object runs only that class's implementations. Where the
//! construction is not in view (a parameter) or passes an object of no class heki knows, every
//! implementation a subclass gives may run, as before. A property returning the stored object
//! is the stored object. A local holding a receiver of a known
//! class (`c = Client()`, `c: Client`) calls its own class's implementation, and a synchronous
//! and an asynchronous client injected the same way stay apart.
//!
//! Every fixture marks the lines that must be reported with the rule code in a comment
//! (`# EFF105`); every other line must not be.

mod common;

use common::Project;

const LOADERS: &str = r#"class BaseLoader:
    def get_source(self, name):
        raise NotImplementedError

    def load(self, name):
        return self.get_source(name)


class FileSystemLoader(BaseLoader):
    def __init__(self, root):
        self.root = root

    def get_source(self, name):
        with open(self.root + name) as f:
            return f.read()


class DictLoader(BaseLoader):
    def __init__(self, mapping):
        self.mapping = mapping

    def get_source(self, name):
        return self.mapping[name]


def make_loader(kind):
    return kind()
"#;

const CLIENTS: &str = r#"import asyncio
import time


class BaseClient:
    def send(self):
        raise NotImplementedError


class SyncClient(BaseClient):
    def send(self):
        time.sleep(1)


class AsyncClient(BaseClient):
    async def send(self):
        await asyncio.sleep(1)


class _Service:
    def __init__(self, client: BaseClient):
        self.client = client

    def fetch(self):
        return self.client.send()
"#;

/// `(path, line, rule)` of every report of `rules`.
fn reported(p: &Project, rules: &str) -> Vec<(String, u64, String)> {
    let (status, out, err) = p.check(&["--select", rules, "--output-format", "concise", "pkg"]);
    assert!(status == 0 || status == 1, "{out}{err}");
    let mut found: Vec<(String, u64, String)> = out
        .lines()
        .filter_map(|l| {
            let mut parts = l.splitn(4, ':');
            let path = parts.next()?.to_owned();
            let line = parts.next()?.parse().ok()?;
            let _column = parts.next()?;
            let rule = parts.next()?.split_whitespace().next()?.to_owned();
            Some((path, line, rule))
        })
        .collect();
    found.sort();
    found.dedup();
    found
}

/// `(path, line, rule)` of every line of `files` marked `# <rule>` with a rule of `rules`.
fn marked(files: &[(&str, &str)], rules: &str) -> Vec<(String, u64, String)> {
    let mut out = Vec::new();
    for (path, text) in files {
        for (i, line) in (1u64..).zip(text.lines()) {
            for rule in rules.split(',') {
                if line.trim_end().ends_with(&format!("# {rule}")) {
                    out.push((format!("pkg/{path}"), i, rule.to_owned()));
                }
            }
        }
    }
    out.sort();
    out
}

fn check_marks(name: &str, files: &[(&str, &str)], rules: &str) {
    let p = Project::new(name);
    p.write("pyproject.toml", "[project]\nname = \"t\"\n")
        .write("pkg/__init__.py", "");
    for (path, text) in files {
        p.write(&format!("pkg/{path}"), text);
    }
    assert_eq!(reported(&p, rules), marked(files, rules));
}

/// The loader a construction injects decides which `get_source` a method calling
/// `self.loader.load(...)` runs: only the file-system loader opens a file. A construction
/// passing a loader of no class heki knows, and a receiver whose construction is not in view,
/// may hold any loader.
#[test]
fn a_loader_injected_through_the_constructor_runs_its_own_class() {
    let env = r#"from pkg.loaders import BaseLoader, DictLoader, FileSystemLoader, make_loader


class _Environment:
    def __init__(self, loader: BaseLoader):
        self.loader = loader

    def get_template(self, name):
        return self._load(name)

    def _load(self, name):
        return self.loader.load(name)


FILES = _Environment(FileSystemLoader("/srv/"))
MEMORY = _Environment(DictLoader({}))
UNKNOWN = _Environment(make_loader(DictLoader))


async def render_files(name):
    return FILES.get_template(name)  # EFF105


async def render_memory(name):
    return MEMORY.get_template(name)


async def render_unknown(name):
    return UNKNOWN.get_template(name)  # EFF105


async def render_param(env: _Environment, name):
    return env.get_template(name)  # EFF105


async def render_local(name):
    env = _Environment(FileSystemLoader("/srv/"))
    return env.get_template(name)  # EFF105


async def render_local_memory(name):
    env = _Environment(DictLoader({}))
    return env.get_template(name)
"#;
    check_marks(
        "injected_loader",
        &[("loaders.py", LOADERS), ("env.py", env)],
        "EFF105",
    );
}

/// Without an annotation on the parameter, the stored loader is what the construction in view
/// passed: reading it on a local or a global holding the construction calls its class's
/// method, and a loader of another class reaches no file.
#[test]
fn a_held_loader_read_on_a_local_is_the_class_the_construction_passed() {
    let env = r#"from pkg.loaders import DictLoader, FileSystemLoader


class _Environment:
    def __init__(self, loader):
        self.loader = loader


FILES = _Environment(FileSystemLoader("/srv/"))


async def read_global(name):
    return FILES.loader.load(name)  # EFF105


async def read_local(name):
    env = _Environment(FileSystemLoader("/srv/"))
    return env.loader.load(name)  # EFF105


async def read_local_memory(name):
    env = _Environment(DictLoader({}))
    return env.loader.load(name)


async def read_constructed(name):
    loader = FileSystemLoader("/srv/")
    return loader.load(name)  # EFF105


async def read_annotated(loader: FileSystemLoader, name):
    held: BaseLoader = loader
    return held.load(name)  # EFF105
"#;
    let env = env.replace(
        "from pkg.loaders import DictLoader, FileSystemLoader",
        "from pkg.loaders import BaseLoader, DictLoader, FileSystemLoader",
    );
    check_marks(
        "held_loader",
        &[("loaders.py", LOADERS), ("env.py", &env)],
        "EFF105",
    );
}

/// A method calling the loader through a property returning the stored attribute runs the
/// class the construction passed too.
#[test]
fn a_property_returning_the_injected_loader_runs_its_class() {
    let env = r#"from pkg.loaders import BaseLoader, DictLoader, FileSystemLoader


class _Environment:
    def __init__(self, loader: BaseLoader):
        self._loader = loader

    @property
    def loader(self) -> BaseLoader:
        return self._loader

    def get_template(self, name):
        return self.loader.load(name)


FILES = _Environment(FileSystemLoader("/srv/"))
MEMORY = _Environment(DictLoader({}))


async def render_files(name):
    return FILES.get_template(name)  # EFF105


async def render_memory(name):
    return MEMORY.get_template(name)
"#;
    check_marks(
        "property_loader",
        &[("loaders.py", LOADERS), ("env.py", env)],
        "EFF105",
    );
}

/// An attribute another store rebinds holds more than the construction passed: the method
/// may run every loader's implementation.
#[test]
fn an_attribute_stored_again_holds_more_than_the_construction_passed() {
    let env = r#"from pkg.loaders import BaseLoader, DictLoader, FileSystemLoader


class _Environment:
    def __init__(self, loader: BaseLoader):
        self.loader = loader

    def reset(self):
        self.loader = FileSystemLoader("/")

    def get_template(self, name):
        return self.loader.load(name)


MEMORY = _Environment(DictLoader({}))


async def render_memory(name):
    return MEMORY.get_template(name)  # EFF105
"#;
    check_marks(
        "restored_loader",
        &[("loaders.py", LOADERS), ("env.py", env)],
        "EFF105",
    );
}

/// A construction binding the parameter by position and by keyword raises `TypeError` and makes
/// no instance: it holds nothing, so a method read on it may run any loader.
#[test]
fn a_parameter_bound_twice_holds_nothing() {
    let env = r#"from pkg.loaders import BaseLoader, DictLoader, FileSystemLoader


class _Environment:
    def __init__(self, loader: BaseLoader):
        self.loader = loader

    def get_template(self, name):
        return self.loader.load(name)


MEMORY = _Environment(DictLoader({}), loader=FileSystemLoader("/"))


async def render_memory(name):
    return MEMORY.get_template(name)  # EFF105
"#;
    check_marks(
        "bound_twice",
        &[("loaders.py", LOADERS), ("env.py", env)],
        "EFF105",
    );
}

/// A field of a dataclass another store changes after the construction holds more than the
/// construction passed: the way through the other class stays.
#[test]
fn a_dataclass_field_stored_after_the_construction_keeps_every_class() {
    let service = r#"import time
from dataclasses import dataclass


class BaseClient:
    def send(self):
        raise NotImplementedError


class Quiet(BaseClient):
    def send(self):
        return None


class Blocking(BaseClient):
    def send(self):
        time.sleep(1)


@dataclass
class _Holder:
    client: BaseClient

    def send(self):
        return self.client.send()


async def swapped():
    holder = _Holder(Quiet())
    holder.client = Blocking()
    return holder.send()  # EFF101
"#;
    check_marks("swapped_field", &[("service.py", service)], "EFF101");
}

/// A parameter typed as a protocol may be of a class that does not derive from it: a way
/// needing such a class stays.
#[test]
fn a_parameter_typed_as_a_protocol_may_be_any_implementer() {
    let service = r#"import time
from typing import Protocol


class Store(Protocol):
    def read(self, key): ...


class Slow:
    def read(self, key):
        time.sleep(1)


class _Archive:
    def __init__(self, store: Store):
        self.store = store

    def get(self, key):
        return self.store.read(key)


class _Run:
    def __init__(self, store: Store):
        self.archive = _Archive(store)

    def go(self, key):
        return self.archive.get(key)


async def serve(store: Store):
    return _Run(store).go("k")  # EFF101
"#;
    check_marks("protocol_param", &[("service.py", service)], "EFF101");
}

/// A synchronous and an asynchronous client injected through the same constructor stay apart:
/// only the synchronous one blocks the event loop.
#[test]
fn a_sync_and_an_async_client_injected_the_same_way_stay_apart() {
    let use_ = r#"from pkg.clients import AsyncClient, SyncClient, _Service

SYNC = _Service(SyncClient())
ASYNC = _Service(AsyncClient())


async def call_sync():
    return SYNC.fetch()  # EFF101


async def call_async():
    return await ASYNC.fetch()


async def call_local():
    service = _Service(AsyncClient())
    return await service.fetch()


async def call_held():
    client = SyncClient()
    return client.send()  # EFF101


async def call_typed(client: AsyncClient):
    return await client.send()
"#;
    check_marks(
        "sync_async_clients",
        &[("clients.py", CLIENTS), ("use.py", use_)],
        "EFF101",
    );
}

/// A construction passing an argument that may be an instance of a subclass (a parameter
/// annotated with the base class) holds any loader: the stored loader may open a file, through
/// a hand-written constructor and through a dataclass field alike. A dataclass constructed with
/// a loader of one class runs that class's implementation only, and a function a constructor
/// stores as passed is the function the construction passed.
#[test]
fn a_loader_passed_on_from_a_parameter_may_be_any_subclass() {
    let env = r#"from dataclasses import dataclass

from pkg.loaders import BaseLoader, DictLoader


class _Environment:
    def __init__(self, loader: BaseLoader):
        self.loader = loader

    def get_template(self, name):
        return self.loader.load(name)


@dataclass
class _Held:
    loader: BaseLoader

    def get_template(self, name):
        return self.loader.load(name)


async def render_passed(loader: BaseLoader, name):
    return _Environment(loader).get_template(name)  # EFF105


async def read_passed(loader: BaseLoader, name):
    env = _Environment(loader)
    return env.loader.load(name)  # EFF105


async def read_held(loader: BaseLoader, name):
    held = _Held(loader)
    return held.loader.load(name)  # EFF105


async def render_held(loader: BaseLoader, name):
    return _Held(loader).get_template(name)  # EFF105


async def read_held_memory(name):
    held = _Held(DictLoader({}))
    return held.loader.load(name)


async def render_held_memory(name):
    return _Held(DictLoader({})).get_template(name)


def read_file(name):
    with open(name) as f:
        return f.read()


class _Runner:
    def __init__(self, run):
        self.run = run


async def run_held(name):
    return _Runner(read_file).run(name)  # EFF105
"#;
    check_marks(
        "passed_loader",
        &[("loaders.py", LOADERS), ("env.py", env)],
        "EFF105",
    );
}
