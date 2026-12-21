//! End-to-end tests for async command handlers, context-specific loop help, helper-passed DDL,
//! unconditional effect-boundary forbid validation, environment-variable reads, global attribute
//! return typing, inherited class/static method call-owners, open-premise heuristic output, and
//! Layer 2 event-loop SDK entries.

mod common;

use common::Project;
use serde_json::Value;

fn json_reports(p: &Project, args: &[&str]) -> Vec<Value> {
    let mut full = args.to_vec();
    full.extend(["--output-format", "json"]);
    let (code, stdout, stderr) = p.check(&full);
    assert!(code == 0 || code == 1, "exit {code}\n{stdout}\n{stderr}");
    serde_json::from_str(&stdout).unwrap_or_else(|e| panic!("{e}: {stdout}"))
}

#[test]
fn async_command_handlers_are_reported_while_lifespan_and_sync_cli_stay_relaxed() {
    let p = Project::new("recall_async_command");
    p.write(
        "app.py",
        r#"import contextlib
import threading
import time

_lock = threading.Lock()


def register(bot, slack_app, click_mod):
    @bot.command()
    async def ping(ctx):
        time.sleep(1)

    @slack_app.command("/deploy")
    async def deploy(ack):
        time.sleep(1)

    @click_mod.command()
    async def async_cli():
        time.sleep(1)

    @click_mod.command()
    def sync_cli():
        with _lock:
            time.sleep(1)

    @contextlib.asynccontextmanager
    async def lifespan(app):
        time.sleep(1)
        yield
"#,
    );
    let diags = json_reports(&p, &[]);
    let eff101: Vec<&str> = diags
        .iter()
        .filter(|d| d["rule_code"] == "EFF101")
        .map(|d| d["qualname"].as_str().unwrap())
        .collect();
    assert_eq!(
        eff101,
        vec![
            "register.<locals>.ping",
            "register.<locals>.deploy",
            "register.<locals>.async_cli",
        ],
        "{diags:#?}"
    );
}

#[test]
fn eff103_help_adapts_for_writes_loop_invariant_queries_and_keyed_reads() {
    let p = Project::new("recall_eff103_help");
    p.write(
        "db.py",
        r#"import sqlite3


def get_token(conn: sqlite3.Connection, project_id: int) -> str:
    return conn.execute("SELECT token FROM plugins WHERE project_id = ?", (project_id,)).fetchone()[0]


def announce(conn: sqlite3.Connection, project_id: int, emails: list[str]) -> list[tuple[str, str]]:
    sent = []
    for email in emails:
        token = get_token(conn, project_id)
        sent.append((email, token))
    return sent


def insert_rows(conn: sqlite3.Connection, rows: list[tuple[int, str]]) -> None:
    for row in rows:
        conn.execute("INSERT INTO users (id, name) VALUES (?, ?)", row)


def clear_tables(conn: sqlite3.Connection, tables: list[str]) -> None:
    for table in tables:
        conn.execute(f"DELETE FROM {table}")


def fetch_users(conn: sqlite3.Connection, ids: list[int]) -> list[object]:
    out = []
    for uid in ids:
        out.append(conn.execute("SELECT name FROM users WHERE id = ?", (uid,)).fetchone())
    return out


def mutated_params_read(conn: sqlite3.Connection, ids: list[int]) -> None:
    params = [0]
    for uid in ids:
        params[0] = uid
        conn.execute("SELECT name FROM users WHERE id = ?", params)


def loop_carried_read(conn: sqlite3.Connection, ids: list[int]) -> None:
    key = 0
    for uid in ids:
        if uid:
            key = uid
        conn.execute("SELECT name FROM users WHERE id = ?", (key,))


def lookup_action(action: str, conn: sqlite3.Connection, uid: int):
    return conn.execute("SELECT name FROM users WHERE action = ? AND id = ?", (action, uid)).fetchone()


def read_via_helper_with_delete_arg(conn: sqlite3.Connection, ids: list[int]) -> None:
    for uid in ids:
        lookup_action("DELETE", conn, uid)
"#,
    );
    let diags = json_reports(&p, &["--select", "EFF103"]);
    let help_of = |fn_name: &str| -> String {
        diags
            .iter()
            .find(|d| d["qualname"] == fn_name)
            .unwrap_or_else(|| panic!("missing EFF103 for {fn_name}: {diags:#?}"))["help"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    assert!(
        help_of("announce").contains("run the query once before the loop"),
        "{}",
        help_of("announce")
    );
    assert!(
        help_of("insert_rows").contains("executemany"),
        "{}",
        help_of("insert_rows")
    );
    assert!(
        help_of("clear_tables").contains("executemany"),
        "{}",
        help_of("clear_tables")
    );
    assert!(
        help_of("fetch_users").contains("fetch only the keys"),
        "{}",
        help_of("fetch_users")
    );
    assert!(
        help_of("mutated_params_read").contains("fetch only the keys"),
        "{}",
        help_of("mutated_params_read")
    );
    assert!(
        help_of("loop_carried_read").contains("fetch only the keys"),
        "{}",
        help_of("loop_carried_read")
    );
    assert!(
        help_of("read_via_helper_with_delete_arg").contains("fetch only the keys"),
        "{}",
        help_of("read_via_helper_with_delete_arg")
    );
}

#[test]
fn eff102_reports_urllib_opener_and_gives_connection_keeping_help() {
    let p = Project::new("recall_urllib_eff102");
    p.write(
        "fetch.py",
        r#"import urllib.request


def fetch_all(urls: list[str]) -> list[bytes]:
    out = []
    for url in urls:
        with urllib.request.urlopen(url) as response:
            out.append(response.read())
    return out


def fetch_all_opener(urls: list[str]) -> list[bytes]:
    opener = urllib.request.build_opener()
    out = []
    for url in urls:
        with opener.open(url) as response:
            out.append(response.read())
    return out


def fetch_data_opener(items: list[int]) -> list[bytes]:
    opener = urllib.request.build_opener()
    out = []
    for _ in items:
        with opener.open("data:text/plain,hello") as response:
            out.append(response.read())
    return out


def fetch_file_opener(items: list[int]) -> list[bytes]:
    opener = urllib.request.build_opener()
    out = []
    for _ in items:
        with opener.open("file:///tmp/data.txt") as response:
            out.append(response.read())
    return out
"#,
    );
    let diags = json_reports(&p, &["--select", "EFF102"]);
    let fns: Vec<&str> = diags
        .iter()
        .map(|d| d["qualname"].as_str().unwrap())
        .collect();
    assert_eq!(fns, vec!["fetch_all", "fetch_all_opener"], "{diags:#?}");
    for d in &diags {
        let help = d["help"].as_str().unwrap();
        assert!(
            help.contains("HTTPSConnection") && help.contains("Connection: close"),
            "{help}"
        );
    }
}

#[test]
fn eff103_skips_ddl_passed_through_helpers_but_keeps_non_ddl_queries() {
    let p = Project::new("recall_ddl_helper");
    p.write(
        "db.py",
        r#"import sqlite3


class Transaction:
    def __init__(self, conn: sqlite3.Connection) -> None:
        self.conn = conn

    def script(self, statements: str) -> None:
        self.conn.executescript(statements)


def run(conn: sqlite3.Connection, sql: str) -> None:
    conn.execute(sql)


def wrap(tx: Transaction, statements: str) -> None:
    tx.script(statements)


def create_indices(tx: Transaction, table: str, columns: list[str]) -> None:
    for column in columns:
        tx.script(f"CREATE INDEX IF NOT EXISTS idx_{column} ON {table} ({column});")


def drop_and_alter(conn: sqlite3.Connection, tables: list[str], columns: list[str]) -> None:
    for table in tables:
        run(conn, "DROP TABLE IF EXISTS " + table)
    for column in columns:
        run(conn, "ALTER TABLE t ADD COLUMN {}".format(column))


def create_wrapped(tx: Transaction, table: str, columns: list[str]) -> None:
    for column in columns:
        wrap(tx, f"CREATE INDEX IF NOT EXISTS idx_{column} ON {table} ({column});")


def query_via_helper(tx: Transaction, ids: list[int]) -> None:
    for uid in ids:
        tx.script(f"SELECT * FROM users WHERE id = {uid};")
"#,
    );
    let diags = json_reports(&p, &["--select", "EFF103"]);
    let reported: Vec<(&str, &str)> = diags
        .iter()
        .map(|d| {
            (
                d["qualname"].as_str().unwrap(),
                d["certainty"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(reported, vec![("query_via_helper", "exact")], "{diags:#?}");
}

#[test]
fn effect_boundary_forbid_tokens_are_checked_regardless_of_rule_selection_and_in_defaults() {
    let p = Project::new("recall_forbid_unselected");
    p.write("app.py", "def run():\n    return 1\n").write(
        "pyproject.toml",
        r#"[project]
name = "t"

[[tool.heki.effect-boundaries]]
scopes = ["app.run"]
forbid = ["slep"]
"#,
    );
    let (code, _, stderr) = p.check(&["--select", "OPT101"]);
    assert_eq!(code, 2, "{stderr}");
    assert!(stderr.contains("unknown `forbid` token `slep`"), "{stderr}");

    let p_defaults = Project::new("recall_forbid_defaults");
    p_defaults
        .write("app.py", "def run():\n    return 1\n")
        .write(
            "pyproject.toml",
            r#"[project]
name = "t"

[tool.heki.effect-boundaries-defaults]
forbid = ["slep"]

[[tool.heki.effect-boundaries]]
name = "pure"
scopes = ["app.run"]
forbid = ["blocking"]
"#,
        );
    let (code, _, stderr) = p_defaults.check(&["--select", "OPT101"]);
    assert_eq!(code, 2, "{stderr}");
    assert!(
        stderr.contains("unknown `forbid` token `slep` in effect-boundaries-defaults"),
        "{stderr}"
    );
}

#[test]
fn reads_environment_variables_covers_expandvars_expanduser_path_home_and_which() {
    let p = Project::new("recall_env_vars");
    p.write(
        "app.py",
        r#"import os
import pathlib
import shutil


def uses_expandvars(s: str) -> str:
    return os.path.expandvars(s)


def uses_expanduser(s: str) -> str:
    return os.path.expanduser(s)


def uses_path_home() -> pathlib.Path:
    return pathlib.Path.home()


def uses_path_expanduser(p: pathlib.Path) -> pathlib.Path:
    return p.expanduser()


def uses_which(cmd: str) -> str | None:
    return shutil.which(cmd)


def uses_cwd() -> str:
    return os.getcwd()
"#,
    )
    .write(
        "pyproject.toml",
        r#"[project]
name = "t"

[[tool.heki.effect-boundaries]]
name = "no-env-vars"
scopes = ["app.*"]
forbid = ["reads-environment-variables"]
"#,
    );
    let diags = json_reports(&p, &[]);
    let mut fns: Vec<&str> = diags
        .iter()
        .filter(|d| d["rule_code"] == "EFF201")
        .map(|d| d["qualname"].as_str().unwrap())
        .collect();
    fns.sort_unstable();
    assert_eq!(
        fns,
        vec![
            "uses_expanduser",
            "uses_expandvars",
            "uses_path_expanduser",
            "uses_path_home",
            "uses_which",
        ],
        "{diags:#?}"
    );
}

#[test]
fn effect_boundary_follows_unannotated_helper_returning_global_object_attribute() {
    let p = Project::new("recall_global_attr_return");
    p.write("app/__init__.py", "")
        .write("app/infra/__init__.py", "")
        .write("app/domain/__init__.py", "")
        .write(
            "app/infra/db.py",
            r#"import sqlite3


class Database:
    def __init__(self, url):
        self.conn = sqlite3.connect(url)


_DB = Database("shop.db")


def connection():
    return _DB.conn


if _DB:
    def mixed():
        return _DB.conn
else:
    def mixed():
        return None
"#,
        )
        .write(
            "app/infra/repo.py",
            r#"from app.infra import db
from app.infra.db import connection


def save(row):
    conn = db.connection()
    conn.execute("insert into t values (?)", (row,))


def save_direct(row):
    conn = connection()
    conn.execute("insert into t values (?)", (row,))


def save_mixed(row):
    conn = db.mixed()
    conn.execute("insert into t values (?)", (row,))
"#,
        )
        .write(
            "app/domain/logic.py",
            r#"from app.infra import repo


def persist(row):
    repo.save(row)


def persist_direct(row):
    repo.save_direct(row)


def persist_mixed(row):
    repo.save_mixed(row)
"#,
        )
        .write(
            "heki.toml",
            r#"[[effect-boundaries]]
name = "pure-domain"
scopes = ["app.domain.*"]
forbid = ["blocking"]
"#,
        );
    let diags = json_reports(&p, &[]);
    let eff201: Vec<(&str, &str)> = diags
        .iter()
        .filter(|d| d["rule_code"] == "EFF201")
        .map(|d| {
            (
                d["qualname"].as_str().unwrap(),
                d["target"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        eff201,
        vec![
            ("persist", "pure-domain:blocking_db"),
            ("persist_direct", "pure-domain:blocking_db"),
        ],
        "{diags:#?}"
    );
}

#[test]
fn call_owners_matches_inherited_classmethods_and_staticmethods_without_unmatched_warning() {
    let p = Project::new("recall_call_owners_inherited_cls_static");
    p.write(
        "m.py",
        r#"class Base:
    @classmethod
    def build(cls):
        return cls()

    @staticmethod
    def helper(x=None):
        return x


class Child(Base):
    pass


def nothing():
    pass


def make():
    Child.build()
    Child.helper()
    Child().helper()
    Base.build()
    Base.helper(Child())
"#,
    )
    .write(
        "pyproject.toml",
        r#"[project]
name = "t"

[[tool.heki.call-owners]]
name = "builders"
targets = ["m.Child.build", "m.Child.helper"]
allowed-callers = ["m.nothing"]
"#,
    );
    let (code, stdout, stderr) = p.check(&["--output-format", "json"]);
    assert_eq!(code, 1, "{stdout}\n{stderr}");
    assert!(
        !stderr.contains("names no function, method, or class"),
        "unexpected unmatched warning: {stderr}"
    );
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let hits: Vec<(u64, &str)> = diags
        .iter()
        .filter(|d| d["rule_code"] == "MUT204")
        .map(|d| (d["line"].as_u64().unwrap(), d["target"].as_str().unwrap()))
        .collect();
    assert_eq!(
        hits,
        vec![
            (20, "m.Child.build"),
            (21, "m.Child.helper"),
            (22, "m.Child.helper"),
        ],
        "{diags:#?}"
    );
}

#[test]
fn heuristic_full_output_displays_one_line_open_premise_reason_and_exact_does_not() {
    let p = Project::new("recall_heuristic_why");
    p.write(
        "app.py",
        r#"import time


def maybe_sleep(flag: bool) -> None:
    if flag:
        time.sleep(1)


async def branch_only(flag: bool) -> None:
    maybe_sleep(flag)


async def variable_sleep(delay: float) -> None:
    time.sleep(delay)


async def exact_sleep() -> None:
    time.sleep(1)
"#,
    );
    let (_, stdout, stderr) = p.heki(&["check", "--heuristic", "."]);
    assert!(
        stdout.contains("= why heuristic: Every return (not made on every return)"),
        "{stdout}\n{stderr}"
    );
    assert!(
        stdout.contains("= why heuristic: Waits (conditional wait)"),
        "{stdout}\n{stderr}"
    );
    // Exact reports carry no `= why heuristic:` line.
    let exact_block = stdout.split("exact_sleep").nth(1).unwrap_or("");
    assert!(
        !exact_block.contains("= why heuristic:"),
        "exact report should not print why heuristic:\n{stdout}"
    );
}

#[test]
fn layer2_event_loop_sdks_detect_sync_blocking_and_allow_async_counterparts() {
    let p = Project::new("recall_layer2_sdks");
    p.write(
        "app.py",
        r#"import litellm
import huggingface_hub
from huggingface_hub import AsyncInferenceClient, HfApi, InferenceClient
from langchain_core.embeddings import Embeddings
from langchain_core.language_models import BaseChatModel
from langchain_core.runnables import Runnable
from langchain_core.vectorstores import VectorStore
from apscheduler.schedulers.blocking import BlockingScheduler
from telegram import Bot
from telegram.ext import Application
from langgraph.graph import StateGraph


async def sync_litellm():
    litellm.completion(model="gpt-4o", messages=[])
    litellm.embedding(model="text-embedding-3-small", input=["hi"])


async def sync_hf(api: HfApi, client: InferenceClient):
    api.model_info("org/model")
    client.chat_completion(messages=[])


async def sync_telegram(app: Application):
    app.run_polling()


async def heuristic_sdks(
    llm: BaseChatModel,
    emb: Embeddings,
    vs: VectorStore,
    chain: Runnable,
    graph: StateGraph,
    sched: BlockingScheduler,
):
    huggingface_hub.hf_hub_download("org/model", "weights.bin")
    llm.invoke("hi")
    emb.embed_query("hi")
    vs.similarity_search("hi")
    chain.invoke("hi")
    compiled = graph.compile()
    compiled.invoke({"x": 1})
    compiled.batch([{"x": 1}])
    compiled.get_state({"configurable": {"thread_id": "1"}})
    compiled.update_state({"configurable": {"thread_id": "1"}}, {"x": 2})
    sched.start()
    sched.shutdown()


async def safe_async(
    llm: BaseChatModel,
    chain: Runnable,
    graph: StateGraph,
    bot: Bot,
    api: HfApi,
    async_client: AsyncInferenceClient,
    sched: BlockingScheduler,
    router: litellm.Router,
):
    litellm.completion(model="gpt-4o", messages=[], mock_response="Hi")
    router.completion(model="gpt-4o", messages=[], mock_response="Hi")
    router.embedding(model="text-embedding-3-small", input=[], mock_response="Hi")
    await litellm.acompletion(model="gpt-4o", messages=[])
    await llm.ainvoke("hi")
    await chain.ainvoke("hi")
    compiled = graph.compile()
    await compiled.ainvoke({"x": 1})
    await compiled.abatch([{"x": 1}])
    await compiled.aget_state({"configurable": {"thread_id": "1"}})
    await compiled.aupdate_state({"configurable": {"thread_id": "1"}}, {"x": 2})
    await bot.send_message(chat_id=1, text="ok")
    await async_client.chat_completion(messages=[])
    huggingface_hub.hf_hub_download("org/model", "weights.bin", local_files_only=True)
    api.upload_file(path_or_fileobj=b"x", path_in_repo="a", repo_id="o/r", run_as_future=True)
    sched.shutdown(wait=False)
"#,
    );
    // Default (exact) check catches verified always-blocking SDK calls and never flags safe_async.
    let (code, exact_out, exact_err) = p.heki(&["check", "--output-format", "json", "."]);
    assert!(code == 0 || code == 1, "{exact_out}\n{exact_err}");
    let exact: Vec<Value> = serde_json::from_str(&exact_out).unwrap();
    let exact_fns: std::collections::BTreeSet<&str> = exact
        .iter()
        .filter(|d| d["rule_code"] == "EFF101")
        .map(|d| d["qualname"].as_str().unwrap())
        .collect();
    assert_eq!(
        exact_fns,
        std::collections::BTreeSet::from(["sync_hf", "sync_litellm", "sync_telegram"]),
        "{exact:#?}"
    );

    // Heuristic check additionally catches conditional / thread-blocking SDK calls, still zero on safe_async.
    let (code, heur_out, heur_err) =
        p.heki(&["check", "--heuristic", "--output-format", "json", "."]);
    assert!(code == 0 || code == 1, "{heur_out}\n{heur_err}");
    let heur: Vec<Value> = serde_json::from_str(&heur_out).unwrap();
    let heur_targets: std::collections::BTreeSet<(&str, &str)> = heur
        .iter()
        .filter(|d| d["rule_code"] == "EFF101")
        .map(|d| {
            (
                d["qualname"].as_str().unwrap(),
                d["target"].as_str().unwrap(),
            )
        })
        .collect();
    for expected in [
        ("heuristic_sdks", "huggingface_hub.hf_hub_download"),
        (
            "heuristic_sdks",
            "langchain_core.language_models.BaseChatModel.invoke",
        ),
        ("heuristic_sdks", "langchain_core.runnables.Runnable.invoke"),
        (
            "heuristic_sdks",
            "langgraph.graph.state.CompiledStateGraph.invoke",
        ),
        (
            "heuristic_sdks",
            "langgraph.graph.state.CompiledStateGraph.batch",
        ),
        (
            "heuristic_sdks",
            "langgraph.graph.state.CompiledStateGraph.get_state",
        ),
        (
            "heuristic_sdks",
            "langgraph.graph.state.CompiledStateGraph.update_state",
        ),
        (
            "heuristic_sdks",
            "apscheduler.schedulers.blocking.BlockingScheduler.start",
        ),
        (
            "heuristic_sdks",
            "apscheduler.schedulers.blocking.BlockingScheduler.shutdown",
        ),
    ] {
        assert!(
            heur_targets.contains(&expected),
            "missing {expected:?} in {heur_targets:#?}"
        );
    }
    assert!(
        !heur_targets.iter().any(|(f, _)| *f == "safe_async"),
        "safe_async must produce no EFF101: {heur_targets:#?}"
    );
}

#[test]
fn non_heuristic_selection_of_data104_and_eff119_runs_without_open_premises() {
    let p = Project::new("recall_non_heuristic_data104_eff119");
    p.write(
        "app.py",
        r#"import asyncio
from pydantic import BaseModel, Field


class BadModel(BaseModel):
    token: str = Field(pattern=r"(?=a)a")


async def yield_in_group():
    async with asyncio.TaskGroup():
        yield 1
"#,
    );
    let (code, stdout, stderr) = p.heki(&[
        "check",
        "--output-format",
        "json",
        "--select",
        "DATA104,EFF119",
        ".",
    ]);
    assert!(code == 0 || code == 1, "{stdout}\n{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let codes: std::collections::BTreeSet<&str> = diags
        .iter()
        .map(|d| d["rule_code"].as_str().unwrap())
        .collect();
    assert!(codes.contains("DATA104"), "{diags:#?}");
    assert!(codes.contains("EFF119"), "{diags:#?}");
}
