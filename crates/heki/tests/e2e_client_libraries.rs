//! The clients of network services, databases and model hubs in the ecosystem catalog, end to end:
//! a synchronous call in `async def` and a client or a statement per iteration are reported; the
//! asynchronous twin, a client built once, a call that only builds, and one on a thread are not.
//! Each line of a source that is reported ends with the reports it gets, all of them heuristic.
//! The libraries are not installed: heki resolves imports by name.

mod common;

use std::collections::BTreeSet;

use common::Project;
use serde_json::Value;

const RULES: &str = "EFF101,EFF102,EFF103";

/// `(line, reports)` of `source`, checked as `app/service.py`: as its comments say, and as heki
/// reports.
fn reports(name: &str, source: &str) -> [Vec<(u64, String)>; 2] {
    let said = (1..).zip(source.lines()).filter_map(|(line, text)| {
        let (_, codes) = text.split_once("  # EFF")?;
        Some((line, format!("EFF{codes}")))
    });
    let p = Project::new(name);
    p.write("app/service.py", source);
    let (code, stdout, stderr) = p.check(&["--output-format", "json", "--select", RULES]);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    let mut found: Vec<(u64, String)> = Vec::new();
    for report in serde_json::from_str::<Vec<Value>>(&stdout).unwrap() {
        let line = report["line"].as_u64().unwrap();
        let mut code = report["rule_code"].as_str().unwrap().to_owned();
        if report["certainty"] == "heuristic" {
            code.push_str(" [heuristic]");
        }
        match found.iter_mut().find(|(at, _)| *at == line) {
            Some((_, codes)) => *codes = format!("{codes}, {code}"),
            None => found.push((line, code)),
        }
    }
    found.sort();
    [said.collect(), found]
}

const LLM_CLIENTS: &str = r#"import asyncio

import anthropic
import httpx2
import ollama
import openai
from google import genai
from langchain_openai import ChatOpenAI
from langfuse import Langfuse

client = openai.OpenAI()
anthropic_client = anthropic.Anthropic()
google_client = genai.Client()
traces = Langfuse()
model = ChatOpenAI()


async def tp_requests(url, messages, file):
    httpx2.get(url)  # EFF101 [heuristic]
    with httpx2.Client() as http:
        http.post(url)  # EFF101 [heuristic]
    client.chat.completions.parse(model="m", messages=messages)  # EFF101 [heuristic]
    client.audio.transcriptions.create(model="m", file=file)  # EFF101 [heuristic]
    anthropic_client.messages.count_tokens(model="m", messages=messages)  # EFF101 [heuristic]
    anthropic_client.beta.messages.create(model="m", messages=messages)  # EFF101 [heuristic]
    google_client.files.upload(file=file)  # EFF101 [heuristic]
    ollama.chat(model="m", messages=messages)  # EFF101 [heuristic]
    traces.flush()  # EFF101 [heuristic]
    model.invoke(messages)  # EFF101 [heuristic]


async def tp_chunks(messages, stream):
    chat = google_client.chats.create(model="m")
    chat.send_message("hi")  # EFF101 [heuristic]
    for chunk in chat.send_message_stream("hi"):  # EFF101 [heuristic]
        print(chunk)
    ollama.chat(model="m", messages=messages, stream=stream)  # EFF101 [heuristic]


async def tn_builds_only(answer, messages, url):
    httpx2.Client(transport=httpx2.MockTransport(answer)).get(url)
    chat = google_client.chats.create(model="m")
    chat.send_message_stream("hi")
    ollama.chat(model="m", messages=messages, stream=True)


async def tn_async_clients(url, messages, file):
    async with httpx2.AsyncClient() as http:
        await http.get(url)
    aclient = openai.AsyncOpenAI(http_client=httpx2.AsyncClient())
    await aclient.chat.completions.parse(model="m", messages=messages)
    await aclient.audio.transcriptions.create(model="m", file=file)
    async with aclient.responses.stream(model="m", input="hi") as events:
        async for event in events:
            print(event)
    async with anthropic.AsyncAnthropic().messages.stream(model="m", messages=messages) as text:
        print(text)
    await google_client.aio.files.upload(file=file)
    await ollama.AsyncClient().chat(model="m", messages=messages)
    await model.ainvoke(messages)
    await asyncio.to_thread(client.images.generate, prompt="a cat")


def tp_client_per_item(urls):
    for url in urls:
        httpx2.get(url)  # EFF102 [heuristic]
        ollama.Client().show(url)  # EFF102 [heuristic]
        openai.OpenAI(http_client=httpx2.Client()).models.list()  # EFF102 [heuristic]


def tn_one_pool(prompts, pool: httpx2.Client):
    shared = httpx2.Client()
    for prompt in prompts:
        shared.get(prompt)
        openai.OpenAI(http_client=shared).responses.create(input=prompt)
"#;

#[test]
fn llm_clients_wait_for_their_requests() {
    let [said, found] = reports("client_libraries_llm", LLM_CLIENTS);
    assert_eq!(found, said);
}

const MODELS: &str = r#"import asyncio

import nltk
from datasets import load_dataset
from diffusers import DiffusionPipeline
from faster_whisper import WhisperModel
from huggingface_hub import HfApi, create_commit, model_info
from peft import PeftModel
from sentence_transformers import SentenceTransformer
from transformers import AutoModel, AutoTokenizer, pipeline


async def tp_downloads(name, base):
    AutoTokenizer.from_pretrained(name)  # EFF101 [heuristic]
    pipeline("summarization", model=name)  # EFF101 [heuristic]
    SentenceTransformer(name)  # EFF101 [heuristic]
    PeftModel.from_pretrained(base, name)  # EFF101 [heuristic]
    DiffusionPipeline.from_pretrained(name)  # EFF101 [heuristic]
    WhisperModel(name)  # EFF101 [heuristic]
    load_dataset(name)  # EFF101 [heuristic]
    nltk.download("punkt")  # EFF101 [heuristic]
    model_info(name)  # EFF101 [heuristic]
    HfApi().create_branch(name, branch="b")  # EFF101 [heuristic]


async def tn_elsewhere(name, operations):
    await asyncio.to_thread(AutoModel.from_pretrained, name)
    create_commit(name, operations, commit_message="m", run_as_future=True)
    AutoModel.from_pretrained(name, local_files_only=True)


async def tn_inference(model: SentenceTransformer, texts):
    return model.encode(texts)
"#;

#[test]
fn loading_a_model_by_name_may_download_it() {
    let [said, found] = reports("client_libraries_models", MODELS);
    assert_eq!(found, said);
}

const CLOUD: &str = r#"import boto3
import botocore.session
import grpc
from google.cloud import bigquery, firestore, pubsub_v1, secretmanager, storage

buckets = storage.Client()
warehouse = bigquery.Client()
documents = firestore.Client()
s3 = boto3.client("s3")


async def tp_requests(name, sql):
    buckets.bucket("b").blob(name).upload_from_string("x")  # EFF101 [heuristic]
    for blob in buckets.list_blobs("b"):  # EFF101 [heuristic]
        print(blob)
    warehouse.query(sql).result()  # EFF101 [heuristic], EFF101 [heuristic]
    documents.collection("c").document(name).get()  # EFF101 [heuristic]
    for found in documents.collection("c").where("a", "==", 1).stream():  # EFF101 [heuristic]
        print(found)
    secretmanager.SecretManagerServiceClient().access_secret_version(name=name)  # EFF101 [heuristic]
    pubsub_v1.SubscriberClient().pull(subscription=name)  # EFF101 [heuristic]
    boto3.client("ecs").run_task(taskDefinition=name)  # EFF101 [heuristic]
    for page in s3.get_paginator("list_objects_v2").paginate(Bucket="b"):  # EFF101 [heuristic]
        print(page)
    s3.get_waiter("object_exists").wait(Bucket="b", Key=name)  # EFF101 [heuristic]


async def tn_names_only(name, data, topic):
    buckets.bucket("b").blob(name)
    buckets.list_blobs("b")
    documents.collection("c").order_by("a").limit(3)
    pubsub_v1.PublisherClient().publish(topic, data)
    s3.get_paginator("list_objects_v2").paginate(Bucket="b")
    s3.generate_presigned_url("get_object")


async def tn_async_clients(name):
    adocuments = firestore.AsyncClient()
    await adocuments.collection("c").document(name).get()
    async for found in adocuments.collection("c").stream():
        print(found)
    await secretmanager.SecretManagerServiceAsyncClient().get_secret(name=name)
    grpc.aio.insecure_channel(name)


def tp_per_item(names, sqls):
    for name in names:
        storage.Client()  # EFF102 [heuristic]
        grpc.insecure_channel(name)  # EFF102 [heuristic]
        botocore.session.get_session().create_client("s3")  # EFF102 [heuristic]
        documents.collection("c").document(name).get()  # EFF103 [heuristic]
    for sql in sqls:
        warehouse.query(sql)  # EFF103 [heuristic]


def tn_batch(names):
    batch = documents.batch()
    for name in names:
        batch.set(documents.collection("c").document(name), {})
    batch.commit()
"#;

#[test]
fn cloud_clients_wait_for_their_requests() {
    let [said, found] = reports("client_libraries_cloud", CLOUD);
    assert_eq!(found, said);
}

const SOCKETS: &str = r#"import dns.asyncresolver
import dns.resolver
import feedparser
import websocket
from fastmcp import Client
from mcp import ClientSession
from websockets.sync.client import connect


async def tp_waits(url, name):
    with connect(url) as socket:  # EFF101 [heuristic]
        socket.recv()  # EFF101 [heuristic]
        for message in socket:  # EFF101 [heuristic]
            print(message)
    websocket.create_connection(url).recv()  # EFF101 [heuristic], EFF101 [heuristic]
    dns.resolver.resolve(name)  # EFF101 [heuristic]
    feedparser.parse("https://example.com/feed")  # EFF101 [heuristic]
    feedparser.parse(url)  # EFF101 [heuristic]


async def tn_asynchronous(name, session: ClientSession, tools: Client):
    await dns.asyncresolver.resolve(name)
    await session.call_tool(name)
    await tools.list_tools()
"#;

#[test]
fn socket_clients_wait_on_the_calling_thread() {
    let [said, found] = reports("client_libraries_sockets", SOCKETS);
    assert_eq!(found, said);
}

const WEB_APIS: &str = r#"import git
import gspread
from github import Github
from slack_sdk import WebClient
from slack_sdk.web.async_client import AsyncWebClient

hub = Github()
slack = WebClient()


async def tp_requests(url, path, key):
    git.Repo.clone_from(url, path).remote().fetch()  # EFF101 [heuristic], EFF101 [heuristic]
    hub.get_repo("a/b").create_issue("t")  # EFF101 [heuristic], EFF101 [heuristic]
    for issue in hub.get_repo("a/b", lazy=True).get_issues():  # EFF101 [heuristic]
        print(issue)
    slack.chat_postMessage(channel="c", text="t")  # EFF101 [heuristic]
    gspread.service_account().open_by_key(key).worksheet("w").get_all_values()  # EFF101 [heuristic], EFF101 [heuristic], EFF101 [heuristic]


async def tn_no_request(path):
    git.Repo(path).remote()
    hub.get_repo("a/b", lazy=True).get_issues()
    await AsyncWebClient().chat_postMessage(channel="c", text="t")
"#;

#[test]
fn web_api_clients_wait_for_their_requests() {
    let [said, found] = reports("client_libraries_web_apis", WEB_APIS);
    assert_eq!(found, said);
}

const DATABASES: &str = r#"import chromadb
import clickhouse_connect
import mysql.connector
import snowflake.connector
from databricks import sql as databricks_sql
from elasticsearch import AsyncElasticsearch, Elasticsearch, helpers
from opensearchpy import OpenSearch

search = Elasticsearch("https://example.com")
vectors = chromadb.PersistentClient("data")


async def tp_statements(query, rows):
    snowflake.connector.connect().cursor().execute(query)  # EFF101 [heuristic], EFF101 [heuristic]
    databricks_sql.connect().cursor().execute(query)  # EFF101 [heuristic], EFF101 [heuristic]
    mysql.connector.connect().cursor().execute(query)  # EFF101 [heuristic], EFF101 [heuristic], EFF101 [heuristic]
    clickhouse_connect.get_client().query(query)  # EFF101 [heuristic], EFF101 [heuristic]
    search.search(index="i")  # EFF101 [heuristic]
    search.indices.refresh(index="i")  # EFF101 [heuristic]
    helpers.bulk(search, rows)  # EFF101 [heuristic]
    OpenSearch().info()  # EFF101 [heuristic]
    vectors.get_collection("c").query(query_texts=[query])  # EFF101 [heuristic], EFF101 [heuristic]


async def tn_async_twins(query, rows, asearch: AsyncElasticsearch):
    await asearch.search(index="i")
    await helpers.async_bulk(asearch, rows)
    client = await clickhouse_connect.get_async_client()
    await client.query(query)


async def tn_in_memory(query):
    chromadb.EphemeralClient().get_or_create_collection("c").query(query_texts=[query])


def tp_statement_per_item(ids):
    collection = vectors.get_collection("c")
    for i in ids:
        search.get(index="i", id=i)  # EFF103 [heuristic]
        collection.get(ids=[i])  # EFF103 [heuristic]


def tp_connection_per_item(hosts):
    for host in hosts:
        mysql.connector.connect(host=host)  # EFF102 [heuristic]
        mysql.connector.connect(host=host, pool_name="p")
        clickhouse_connect.get_client(host=host)


def tn_one_call(rows, ids):
    helpers.bulk(search, rows)
    vectors.get_collection("c").add(ids=ids)
"#;

#[test]
fn database_and_search_clients_wait_for_their_statements() {
    let [said, found] = reports("client_libraries_databases", DATABASES);
    assert_eq!(found, said);
}

const LATER: &str = r#"import httpx2
import ollama
import openai
from google.cloud import bigquery
from huggingface_hub import create_commit
from websockets.sync.client import connect

client = openai.OpenAI()
warehouse = bigquery.Client()


async def tp_sent_later(url, messages, wait):
    with httpx2.stream("GET", url) as response:  # EFF101 [heuristic]
        print(response)
    with client.responses.stream(model="m", input="hi") as events:  # EFF101 [heuristic]
        print(events)
    for part in ollama.chat(model="m", messages=messages, stream=True):  # EFF101 [heuristic]
        print(part)
    for table in warehouse.list_tables("d"):  # EFF101 [heuristic]
        print(table)
    create_commit("r", [], commit_message="m", run_as_future=wait)  # EFF101 [heuristic]


async def tn_only_made(url, messages):
    httpx2.stream("GET", url)
    client.responses.stream(model="m", input="hi")
    ollama.chat(model="m", messages=messages, stream=True)
    warehouse.list_tables("d")
    create_commit("r", [], commit_message="m", run_as_future=True)


async def tp_sent_at_once(messages, name):
    ollama.chat(model="m", messages=messages, stream=False)  # EFF101 [heuristic]
    warehouse.list_rows(name)  # EFF101 [heuristic]


async def tp_waits(url, wait):
    with connect(url) as socket:  # EFF101 [heuristic]
        socket.recv(timeout=None)  # EFF101 [heuristic]
        socket.recv(timeout=wait)  # EFF101 [heuristic]


async def tn_does_not_wait(url):
    with connect(url) as socket:  # EFF101 [heuristic]
        socket.recv(0)
        socket.recv(timeout=0)
"#;

/// A request is reported where it is sent: at the call, where its context manager is entered, or
/// where its result is iterated. The arguments tell which, by position and by name.
#[test]
fn a_request_is_reported_where_it_is_sent() {
    let [said, found] = reports("client_libraries_later", LATER);
    assert_eq!(found, said);
}

const NOTHING_TO_SEND: &str = r#"import git
import mysql.connector
from elasticsearch import Elasticsearch, helpers
from huggingface_hub import whoami
from langfuse import Langfuse

search = Elasticsearch("https://example.com")
traces = Langfuse()


async def tp_maybe_nothing(rows, name):
    cursor = mysql.connector.connect().cursor()  # EFF101 [heuristic], EFF101 [heuristic]
    cursor.executemany("INSERT INTO t VALUES (%s)", rows)  # EFF101 [heuristic]
    helpers.bulk(search, rows)  # EFF101 [heuristic]
    traces.get_prompt(name)  # EFF101 [heuristic]
    git.Repo(name).is_dirty()  # EFF101 [heuristic]
    whoami(cache=True)  # EFF101 [heuristic]


def tp_statement_given_by_name(tables):
    cursor = mysql.connector.connect().cursor()
    for table in tables:
        cursor.execute(operation=f"CREATE TABLE {table} (i INT)")
        cursor.execute(operation=f"SELECT * FROM {table}")  # EFF103 [heuristic]
"#;

/// A call that sends nothing for an empty list, or while a cache has the
/// answer may wait. A statement passed by its name is read as one passed first is.
#[test]
fn a_call_with_nothing_to_send_may_wait() {
    let [said, found] = reports("client_libraries_nothing", NOTHING_TO_SEND);
    assert_eq!(found, said);
}

const OWN_CLASSES: &str = r#"import httpx2
import mysql.connector
import openai
import slack_sdk.web.client


class Silent(slack_sdk.web.client.WebClient):
    def chat_postMessage(self, **message):
        print(message)


async def tp_maybe_the_library(answer, url):
    Silent().chat_update(channel="c", ts="1")  # EFF101 [heuristic]
    local = httpx2.MockTransport(answer)
    openai.OpenAI(http_client=httpx2.Client(transport=local)).models.list()  # EFF101 [heuristic]
    httpx2.Client(transport=answer).get(url)  # EFF101 [heuristic]
    httpx2.Client(transport=local, proxy=url).get(url)  # EFF101 [heuristic]
    httpx2.Client(transport=local, mounts={"https://": answer}).get(url)  # EFF101 [heuristic]
    for host in url:
        httpx2.AsyncClient(base_url=host, transport=local, proxy=url)  # EFF102 [heuristic]


async def tn_calls_of_the_program(answer, url):
    Silent().chat_postMessage(channel="c", text="t")
    httpx2.Client(transport=httpx2.MockTransport(answer)).get(url)


def tn_no_pool_per_item(hosts, answer):
    for host in hosts:
        httpx2.Client(base_url=host, transport=httpx2.MockTransport(answer))
        httpx2.AsyncClient(base_url=host, transport=httpx2.ASGITransport(app=answer))
        mysql.connector.connect(host=host, pool_reset_session=False)
"#;

/// A class has one set of rows under all its names, for the program's subclasses too. A client over
/// a local transport sends nothing and makes no pool, unless `proxy` or `mounts` may send elsewhere.
#[test]
fn a_client_of_the_programs_own_sends_nothing() {
    let [said, found] = reports("client_libraries_own", OWN_CLASSES);
    assert_eq!(found, said);
}

const MANY_ROWS: &str = r#"import boto3
from elasticsearch import Elasticsearch, helpers
from google.cloud import bigquery, storage


def bulk(rows):
    helpers.bulk(Elasticsearch("https://example.com"), rows)


def insert(rows):
    bigquery.Client().insert_rows_json("d.t", rows)


def make(name):
    boto3.client("dynamodb").create_table(TableName=name)


def upload(name):
    storage.Client().bucket("b").blob(name).upload_from_string("x")
"#;

/// The names of the functions of `source` that `EFF201` reports where the effect `forbidden` is
/// forbidden.
fn reaching(name: &str, forbidden: &str, source: &str) -> Vec<String> {
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        &format!(
            "[[tool.heki.effect-boundaries]]\nname = \"none\"\nscopes = [\"rows\"]\nforbid = [\"{forbidden}\"]\n"
        ),
    );
    p.write("rows.py", source);
    let (code, stdout, stderr) = p.check(&["--output-format", "json", "--select", "EFF201"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    let reports: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let lines = BTreeSet::from_iter(reports.iter().map(|r| r["line"].as_u64().unwrap()));
    let mut inside = "";
    let mut functions = Vec::new();
    for (line, text) in (1..).zip(source.lines()) {
        if let Some((name, _)) = text.strip_prefix("def ").and_then(|t| t.split_once('(')) {
            inside = name;
        }
        if lines.contains(&line) && !inside.is_empty() {
            functions.push(inside.to_owned());
        }
    }
    functions.dedup();
    functions
}

/// A call that sends no single statement is a database call to an effect boundary all the same.
#[test]
fn a_write_of_many_rows_reaches_the_database() {
    let found = reaching("client_libraries_many_rows", "db", MANY_ROWS);
    assert_eq!(found, ["bulk", "insert", "make"]);
}

const READ_LATER: &str = r#"from clickhouse_connect import get_client
from git import Repo
from github import Github
from google.cloud import bigquery, firestore, storage
from google.cloud.storage import Bucket
from httpx2 import Client, MockTransport, stream
from huggingface_hub import upload_file
from ollama import chat
from openai import OpenAI
from websockets.sync.client import connect
from websockets.sync.server import serve

local = Client(transport=MockTransport(print))


def upload_in_the_background(path):
    return upload_file(path_or_fileobj=path, path_in_repo="m", repo_id="r", run_as_future=True)


def pages(client: storage.Client):
    return client.list_blobs("b").pages


def next_table(client: bigquery.Client):
    return next(client.list_tables("d"))


def access_list(bucket: Bucket):
    return [entry for entry in bucket.blob("x").acl]


def committed_at_the_end(client: firestore.Client):
    with client.batch():
        pass


def count(hub: Github):
    return hub.search_issues("x").totalCount


def first(hub: Github):
    return hub.search_issues("x")[0]


def completed_later(hub: Github):
    return hub.get_repo("a/b", lazy=True).description


def made_stream(url):
    return stream("GET", url)


def made_answer(client: OpenAI):
    return client.responses.stream(model="m", input="hi")


def next_part(messages):
    return next(chat(model="m", messages=messages, stream=True))


def blamed(repo: Repo):
    return list(repo.blame("HEAD", "f", incremental=True))


def urls(repo: Repo):
    return repo.remote().urls


def reconnecting(url):
    for socket in connect(url, legacy=False):
        return socket


def received(socket_url):
    return connect(socket_url).recv(timeout=0)


def listening(handler):
    return serve(handler, "localhost", 80)


def in_process():
    return get_client(interface="chdb")


def answered_by_the_program(url):
    return local.get(url)


def only_named(client: storage.Client, documents: firestore.Client):
    return client.bucket("b").blob("x"), documents.collection("c").document("d")
"#;

/// What a call returns may do its work, when it is iterated, entered, indexed or read. Where every
/// effect is forbidden, such a call is refused as one the catalog does not know is.
#[test]
fn a_call_whose_result_does_the_work_is_not_pure() {
    let found = reaching("client_libraries_read_later", "pure", READ_LATER);
    let all = READ_LATER
        .lines()
        .filter_map(|line| Some(line.strip_prefix("def ")?.split_once('(')?.0));
    assert_eq!(
        found,
        Vec::from_iter(all.filter(|name| *name != "only_named"))
    );
}

/// Checks that the functions of `source` that `EFF201` reports where `forbidden` is forbidden are
/// all but those whose name starts with `no_`.
fn assert_reaching(name: &str, forbidden: &str, source: &str) {
    let functions = source.lines().filter_map(|line| {
        let (function, _) = line.strip_prefix("def ")?.split_once('(')?;
        Some(function).filter(|f| !f.starts_with("no_"))
    });
    let said = Vec::from_iter(functions);
    assert_eq!(reaching(name, forbidden, source), said);
}

const SENDS: &str = r#"import io
from pathlib import Path

import feedparser
from diffusers.utils import load_image
from httpx2 import ASGITransport, AsyncClient

SITE = "https://example.com"


def feed():
    return feedparser.parse("https://example.com/feed")


def feed_of_a_constant():
    return feedparser.parse(SITE)


def feed_below_a_constant():
    return feedparser.parse(SITE + "/feed")


def feed_of_the_caller(url):
    return feedparser.parse(url)


def no_feed_in_memory(data):
    return feedparser.parse(io.BytesIO(data))


def no_feed_of_a_file():
    return feedparser.parse("feed.xml")


def no_feed_of_a_path(name):
    return feedparser.parse(Path(name))


def image():
    return load_image("https://example.com/a.png")


def image_below_a_constant():
    return load_image(f"{SITE}/a.png")


def no_image_of_a_file():
    return load_image("a.png")


def client():
    return AsyncClient().get("https://example.com")


def no_client_of_an_application(app):
    return AsyncClient(transport=ASGITransport(app=app)).get("/")
"#;

/// The argument tells a request from a file and from a buffer in memory.
#[test]
fn the_argument_tells_a_request_from_a_file() {
    assert_reaching("client_libraries_sends", "net", SENDS);
}

const OPENS_FILES: &str = r#"import io
from pathlib import Path

import feedparser
import git
import gspread
import mysql.connector
from diffusers.utils import load_image
from google import genai
from google.cloud import bigquery, storage
from huggingface_hub import InferenceClient, upload_file
from openai import AsyncOpenAI, OpenAI
from slack_sdk import WebClient
from transformers import AutoModel

blob = storage.Client().bucket("b").blob("x")


def upload():
    blob.upload_from_filename("a.csv")


def download(name):
    blob.download_to_filename(name)


def no_text(text):
    blob.upload_from_string(text)


def sheets():
    return gspread.service_account(filename="key.json")


def sheets_of_a_user():
    return gspread.oauth()


def no_sheets_of_a_mapping(info):
    return gspread.service_account_from_dict(info)


def feed():
    return feedparser.parse("feed.xml")


def feed_of_a_path(name):
    return feedparser.parse(Path(name))


def no_feed(data):
    return feedparser.parse("https://example.com/feed"), feedparser.parse(io.BytesIO(data))


def image():
    return load_image("a.png")


def no_image():
    return load_image("https://example.com/a.png")


def model(name):
    return AutoModel.from_pretrained(name)


def model_on_the_disk(name):
    return AutoModel.from_pretrained(name, local_files_only=True)


def shared(name):
    upload_file(path_or_fileobj=name, path_in_repo="m", repo_id="r")


def no_shared_bytes(data):
    upload_file(path_or_fileobj=io.BytesIO(data), path_in_repo="m", repo_id="r")


def prompt_file(name):
    return genai.Client().files.upload(file=name)


def no_prompt_file(data):
    return genai.Client().files.upload(file=io.BytesIO(data))


def speech(name):
    return OpenAI().audio.transcriptions.create(model="m", file=Path(name))


def speech_later(name):
    return AsyncOpenAI().audio.transcriptions.create(model="m", file=Path(name))


def no_speech(data):
    return OpenAI().audio.transcriptions.create(model="m", file=data)


def heard():
    return InferenceClient().automatic_speech_recognition("a.flac")


def no_heard():
    return InferenceClient().automatic_speech_recognition("https://example.com/a.flac")


def posted(name):
    WebClient().files_upload_v2(channel="c", file=name)


def no_posted(text):
    WebClient().files_upload_v2(channel="c", content=text)


def cloned(url, folder):
    git.Repo.clone_from(url, folder)


def no_pushed(remote: git.Remote):
    remote.push()


def configured():
    return mysql.connector.connect(option_files="my.cnf")


def no_configured():
    return mysql.connector.connect(host="db")


def table(frame):
    return bigquery.Client().load_table_from_dataframe(frame, "d.t")
"#;

/// A call that opens the file it is given, or writes what it fetched to one, does file I/O beside
/// its requests.
#[test]
fn a_call_that_opens_a_file_reaches_the_file_system() {
    assert_reaching("client_libraries_files", "fs", OPENS_FILES);
}

const SIGNS_IN: &str = r#"import gspread


async def tp_reads_the_key():
    gspread.service_account(filename="key.json")
    gspread.oauth()


async def tn_holds_the_key(info):
    gspread.service_account_from_dict(info)
"#;

/// Signing in with a key of the disk reads it on the calling thread.
#[test]
fn a_key_file_is_read_on_the_event_loop() {
    let p = Project::new("client_libraries_key");
    p.write("app.py", SIGNS_IN);
    let (code, stdout, stderr) = p.check(&["--output-format", "concise", "--select", "EFF105"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    let lines = Vec::from_iter(stdout.lines().filter(|line| line.contains("EFF105")));
    assert_eq!(lines.len(), 2, "{stdout}");
    assert!(lines[0].starts_with("app.py:5:") && lines[1].starts_with("app.py:6:"));
}
