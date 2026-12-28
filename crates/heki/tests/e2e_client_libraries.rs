//! Client libraries whose rows in the ecosystem catalog say what a call may do, end to end: each
//! report is heuristic, so a default run shows none. The asynchronous twin of a call, a client
//! built once, a call that only builds, and one on a thread are not reported.
//! The libraries are not installed: heki resolves imports by name.

mod common;

use std::collections::BTreeSet;

use common::Project;
use serde_json::Value;

const RULES: &str = "EFF101,EFF102,EFF103,EFF105";

/// Checks that the lines of `source` get the reports their comments say, all of them heuristic,
/// and that a default run reports nothing.
fn assert_heuristic(name: &str, source: &str) {
    let said = (1..).zip(source.lines()).filter_map(|(line, text)| {
        let (_, codes) = text.split_once("  # EFF")?;
        Some((line, format!("EFF{codes}")))
    });
    let p = Project::new(name);
    p.write("app/service.py", source);
    let run = |options: &[&str]| {
        let mut args = vec!["check", "--output-format", "json"];
        args.extend_from_slice(options);
        let (code, stdout, stderr) = p.heki(&args);
        assert!(code == 0 || code == 1, "{stdout}{stderr}");
        serde_json::from_str::<Vec<Value>>(&stdout).unwrap()
    };
    assert_eq!(run(&[]), Vec::<Value>::new());
    let mut found: Vec<(u64, String)> = Vec::new();
    for report in run(&["--heuristic", "--select", RULES]) {
        assert_eq!(report["certainty"], "heuristic", "{report}");
        let line = report["line"].as_u64().unwrap();
        let code = report["rule_code"].as_str().unwrap();
        match found.iter_mut().find(|(at, _)| *at == line) {
            Some((_, codes)) => *codes = format!("{codes}, {code}"),
            None => found.push((line, code.to_owned())),
        }
    }
    found.sort();
    assert_eq!(found, Vec::from_iter(said));
}

const HTTPX2: &str = r#"import httpx2


async def tp_requests(url):
    httpx2.get(url)  # EFF101
    with httpx2.Client() as http:
        http.post(url)  # EFF101
        with http.stream("GET", url) as response:  # EFF101
            print(response)


async def tp_may_send(url, transport):
    httpx2.Client(transport=transport).get(url)  # EFF101
    httpx2.Client(mounts={"https://": transport}).get(url)  # EFF101
    httpx2.Client(transport=httpx2.MockTransport(print), proxy=url).get(url)  # EFF101


async def tn_no_wait(url):
    httpx2.Client(transport=httpx2.MockTransport(print)).get(url)
    async with httpx2.AsyncClient() as http:
        await http.get(url)


def tp_client_per_item(urls):
    for url in urls:
        httpx2.get(url)  # EFF102
        httpx2.Client(base_url=url)  # EFF102
        httpx2.AsyncClient(base_url=url)  # EFF102


def tn_one_client(urls):
    shared = httpx2.Client()
    for url in urls:
        shared.get(url)
"#;

/// The client has the rows of `httpx`: its transport tells whether a request may leave the
/// program.
#[test]
fn a_request_of_httpx2_may_wait() {
    assert_heuristic("client_libraries_httpx2", HTTPX2);
}

const ONE_POOL: &str = r#"import anthropic
import httpx2
import openai


def tn_one_pool(keys):
    pool = httpx2.Client()
    for key in keys:
        openai.OpenAI(api_key=key, http_client=pool)
        anthropic.Anthropic(api_key=key, http_client=pool)


async def tn_one_async_pool(keys):
    pool = httpx2.AsyncClient()
    return [openai.AsyncOpenAI(api_key=key, http_client=pool) for key in keys]
"#;

/// Clients made on every iteration that send over one pool allocate none.
#[test]
fn clients_over_one_httpx2_pool_allocate_none() {
    assert_heuristic("client_libraries_one_pool", ONE_POOL);
}

const MODELS: &str = r#"import asyncio

from datasets import Dataset, load_dataset
from faster_whisper import WhisperModel, download_model
from huggingface_hub import HfApi, hf_hub_url, model_info, whoami
from sentence_transformers import SentenceTransformer
from transformers import AutoConfig, AutoModel, AutoTokenizer, pipeline


async def tp_may_download(name):
    AutoTokenizer.from_pretrained(name)  # EFF101
    AutoModel.from_pretrained(name, local_files_only=True)  # EFF101
    pipeline("summarization", model=name)  # EFF101
    SentenceTransformer(name)  # EFF101
    WhisperModel(name)  # EFF101
    download_model(name)  # EFF101
    load_dataset(name)  # EFF101
    whoami()  # EFF101
    model_info(name)  # EFF101
    HfApi().list_repo_refs(name)  # EFF101


async def tn_on_a_thread(name):
    await asyncio.to_thread(AutoModel.from_pretrained, name)
    await asyncio.to_thread(load_dataset, name)


async def tn_loaded(name, rows, encoder: SentenceTransformer, whisper: WhisperModel):
    AutoConfig.for_model("bert")
    encoder.encode(rows)
    whisper.transcribe(name)
    Dataset.from_list(rows)
    hf_hub_url(name, "config.json")
"#;

#[test]
fn loading_a_model_by_its_name_may_download_it() {
    assert_heuristic("client_libraries_models", MODELS);
}

const GIT: &str = r#"import asyncio

import git


async def tp_waits(url, path):
    repo = git.Repo.clone_from(url, path)  # EFF101
    repo.is_dirty()  # EFF101
    origin = repo.remote()  # EFF105
    origin.fetch()  # EFF101
    repo.create_remote("fork", url).push()  # EFF101, EFF101


async def tn_no_wait(url, path):
    git.Repo(path)
    git.Actor("a", "a@example.com")
    await asyncio.to_thread(git.Repo.clone_from, url, path)
"#;

/// Each call runs `git` and waits for it, but `remote()`, which reads the configuration file.
#[test]
fn a_call_of_gitpython_waits_for_git() {
    assert_heuristic("client_libraries_git", GIT);
}

const DATABASES: &str = r#"import chromadb
import clickhouse_connect
from elasticsearch import AsyncElasticsearch, Elasticsearch, helpers

search = Elasticsearch("https://example.com")
vectors = chromadb.PersistentClient("data")


async def tp_statements(query, rows):
    search.search(index="i")  # EFF101
    search.indices.refresh(index="i")  # EFF101
    helpers.bulk(search, rows)  # EFF101
    clickhouse_connect.get_client().query(query)  # EFF101, EFF101
    vectors.get_collection("c").query(query_texts=[query])  # EFF101, EFF101
    chromadb.HttpClient().heartbeat()  # EFF101, EFF101


async def tn_async_twins(query, rows, asearch: AsyncElasticsearch):
    await asearch.search(index="i")
    await helpers.async_bulk(asearch, rows)
    client = await clickhouse_connect.get_async_client()
    await client.query(query)


async def tn_in_memory(query):
    chromadb.EphemeralClient().get_or_create_collection("c").query(query_texts=[query])


def tp_per_item(ids, client: clickhouse_connect.driver.client.Client):
    collection = vectors.get_collection("c")
    for i in ids:
        Elasticsearch("https://example.com")  # EFF102
        search.get(index="i", id=i)  # EFF103
        collection.get(ids=[i])  # EFF103
        client.query(f"SELECT {i}")  # EFF103


def tn_many_rows_at_once(batches, client: clickhouse_connect.driver.client.Client):
    collection = vectors.get_collection("c")
    for batch in batches:
        helpers.bulk(search, batch)
        collection.add(ids=batch)
        client.insert("t", batch)
"#;

#[test]
fn a_statement_of_a_database_client_may_wait() {
    assert_heuristic("client_libraries_databases", DATABASES);
}

const EFFECTS: &str = r#"import git
from chromadb import PersistentClient
from clickhouse_connect import get_client
from elasticsearch import Elasticsearch, helpers
from httpx2 import AsyncClient
from huggingface_hub import model_info
from transformers import AutoModel


def requested(client: AsyncClient):  # net
    return client.get("https://example.com")


def loaded(name):  # net fs
    return AutoModel.from_pretrained(name)


def cloned(url, folder):  # fs subprocess
    git.Repo.clone_from(url, folder)


def archived(repo: git.Repo, stream):  # fs subprocess
    repo.archive(stream)


def origin(repo: git.Repo):  # fs
    return repo.remote()


def pushed(remote: git.Remote):  # subprocess
    remote.push()


def stored(rows):  # net db
    helpers.bulk(Elasticsearch("https://example.com"), rows)


def inserted(rows):  # net db
    get_client().insert("t", rows)


def asked(name):  # net fs
    return model_info(name)


def connected():  # net
    return Elasticsearch("https://example.com", sniff_on_start=True)


def found(query):  # net db fs
    return PersistentClient("data").get_collection("c").query(query_texts=[query])


def counted():  # db
    return PersistentClient("data").get_collection("c").count()
"#;

/// The names of the functions of `EFFECTS` that `EFF201` reports where the effect `forbidden` is
/// forbidden.
fn reaching(forbidden: &str) -> BTreeSet<&str> {
    let p = Project::new(&format!("client_libraries_forbid_{forbidden}"));
    p.write(
        "pyproject.toml",
        &format!(
            "[[tool.heki.effect-boundaries]]\nname = \"none\"\nscopes = [\"service\"]\nforbid = [\"{forbidden}\"]\n"
        ),
    );
    p.write("service.py", EFFECTS);
    let (code, stdout, stderr) = p.check(&["--output-format", "json", "--select", "EFF201"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    let reports: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let function_at = |line: usize| {
        let above = EFFECTS.lines().take(line);
        let defined = above.filter_map(|text| Some(text.strip_prefix("def ")?.split_once('(')?.0));
        defined.last().unwrap()
    };
    (reports.iter())
        .map(|report| function_at(report["line"].as_u64().unwrap() as usize))
        .collect()
}

/// An effect boundary finds every effect a call may have: the file a request is kept in, the
/// child process, and the database a call of many rows writes to.
#[test]
fn a_boundary_finds_each_effect_of_a_call() {
    for effect in ["net", "db", "fs", "subprocess"] {
        let said = EFFECTS.lines().filter_map(|line| {
            let (function, effects) = line.strip_prefix("def ")?.split_once("  # ")?;
            let has = effects.split(' ').any(|e| e == effect);
            has.then(|| function.split_once('(').unwrap().0)
        });
        assert_eq!(reaching(effect), BTreeSet::from_iter(said), "{effect}");
    }
}
