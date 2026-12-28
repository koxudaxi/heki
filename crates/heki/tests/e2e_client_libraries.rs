//! The clients of network services, databases and model hubs in the ecosystem catalog, end to end:
//! a synchronous call in `async def` and a client or a statement per iteration are reported; the
//! asynchronous twin, a client built once, a call that only builds, and one on a thread are not.
//! Each line of a source that is reported ends with the reports it gets. The libraries are not
//! installed: heki resolves imports by name.

mod common;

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
        let code = common::tiered_code(&report);
        match found.iter_mut().find(|(at, _)| *at == line) {
            Some((_, codes)) => *codes = format!("{codes}, {code}"),
            None => found.push((line, code.to_owned())),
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
    httpx2.get(url)  # EFF101
    with httpx2.Client() as http:
        http.post(url)  # EFF101
    client.chat.completions.parse(model="m", messages=messages)  # EFF101
    client.audio.transcriptions.create(model="m", file=file)  # EFF101
    anthropic_client.messages.count_tokens(model="m", messages=messages)  # EFF101
    anthropic_client.beta.messages.create(model="m", messages=messages)  # EFF101
    google_client.files.upload(file=file)  # EFF101
    ollama.chat(model="m", messages=messages)  # EFF101
    traces.flush()  # EFF101 [heuristic]
    model.invoke(messages)  # EFF101 [heuristic]


async def tp_chunks(messages, stream):
    chat = google_client.chats.create(model="m")
    chat.send_message("hi")  # EFF101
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
        httpx2.get(url)  # EFF102
        ollama.Client().show(url)  # EFF102
        openai.OpenAI(http_client=httpx2.Client()).models.list()  # EFF102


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
    model_info(name)  # EFF101
    HfApi().create_branch(name, branch="b")  # EFF101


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
    buckets.bucket("b").blob(name).upload_from_string("x")  # EFF101
    for blob in buckets.list_blobs("b"):  # EFF101 [heuristic]
        print(blob)
    warehouse.query(sql).result()  # EFF101, EFF101 [heuristic]
    documents.collection("c").document(name).get()  # EFF101
    for found in documents.collection("c").where("a", "==", 1).stream():  # EFF101 [heuristic]
        print(found)
    secretmanager.SecretManagerServiceClient().access_secret_version(name=name)  # EFF101
    pubsub_v1.SubscriberClient().pull(subscription=name)  # EFF101
    boto3.session.Session().client("ecs").run_task(taskDefinition=name)  # EFF101
    for page in s3.get_paginator("list_objects_v2").paginate(Bucket="b"):  # EFF101 [heuristic]
        print(page)
    s3.get_waiter("object_exists").wait(Bucket="b", Key=name)  # EFF101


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
        storage.Client()  # EFF102
        grpc.insecure_channel(name)  # EFF102
        botocore.session.get_session().create_client("s3")  # EFF102
        documents.collection("c").document(name).get()  # EFF103
    for sql in sqls:
        warehouse.query(sql)  # EFF103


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
    with connect(url) as socket:  # EFF101
        socket.recv()  # EFF101
        for message in socket:  # EFF101 [heuristic]
            print(message)
    websocket.create_connection(url).recv()  # EFF101, EFF101
    dns.resolver.resolve(name)  # EFF101 [heuristic]
    feedparser.parse("https://example.com/feed")  # EFF101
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
    git.Repo.clone_from(url, path).remote().fetch()  # EFF101, EFF101
    hub.get_repo("a/b").create_issue("t")  # EFF101 [heuristic], EFF101
    for issue in hub.get_repo("a/b", lazy=True).get_issues():  # EFF101 [heuristic]
        print(issue)
    slack.chat_postMessage(channel="c", text="t")  # EFF101
    gspread.service_account().open_by_key(key).worksheet("w").get_all_values()  # EFF101, EFF101, EFF101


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
import redis
import snowflake.connector
from databricks import sql as databricks_sql
from elasticsearch import AsyncElasticsearch, Elasticsearch, helpers
from opensearchpy import OpenSearch

search = Elasticsearch("https://example.com")
vectors = chromadb.PersistentClient("data")
cache = redis.StrictRedis(host="cache")


async def tp_statements(query, rows):
    snowflake.connector.connect().cursor().execute(query)  # EFF101, EFF101
    databricks_sql.connect().cursor().execute(query)  # EFF101, EFF101
    mysql.connector.connect().cursor().execute(query)  # EFF101, EFF101, EFF101
    clickhouse_connect.get_client().query(query)  # EFF101, EFF101
    search.search(index="i")  # EFF101
    search.indices.refresh(index="i")  # EFF101
    helpers.bulk(search, rows)  # EFF101
    OpenSearch().info()  # EFF101
    vectors.get_collection("c").query(query_texts=[query])  # EFF101, EFF101
    cache.get("key")  # EFF101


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
        search.get(index="i", id=i)  # EFF103
        collection.get(ids=[i])  # EFF103
        cache.get(i)  # EFF103


def tp_connection_per_item(hosts):
    for host in hosts:
        mysql.connector.connect(host=host)  # EFF102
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

const SESSIONS: &str = r#"from sqlalchemy import create_engine
from sqlalchemy.ext.asyncio import AsyncSession, create_async_engine
from sqlalchemy.orm import scoped_session, sessionmaker
from sqlalchemy.orm.session import Session

engine = create_engine("postgresql://")
Bound = sessionmaker(bind=engine)
Later = sessionmaker(expire_on_commit=False)
Threads = scoped_session(sessionmaker())
Classed = sessionmaker(create_async_engine("postgresql+asyncpg://"), class_=AsyncSession)


async def tp_sessions(statement, model, typed: Session):
    with Bound() as session:
        session.execute(statement)  # EFF101
    with Bound.begin() as session:
        session.scalars(statement)  # EFF101
    with Later() as session:
        session.execute(statement)  # EFF101 [heuristic]
        session.query(model).all()  # EFF101
    Threads.execute(statement)  # EFF101 [heuristic]
    Threads().query(model).all()  # EFF101
    typed.execute(statement)  # EFF101


async def tn_sessions(statement, model):
    async with Classed() as session:
        waiting = session.execute(statement)
        await waiting
    Bound().query(model).filter()


def tp_statement_per_item(statements):
    session = Bound()
    later = Later()
    for statement in statements:
        session.execute(statement)  # EFF103
        later.execute(statement)  # EFF103 [heuristic]
"#;

/// The sessions of a `sessionmaker` are synchronous for certain when it is bound to an `Engine`,
/// which an `AsyncSession` refuses, and untyped when it is given their class.
#[test]
fn a_session_maker_tells_the_class_of_its_sessions() {
    let [said, found] = reports("client_libraries_sessions", SESSIONS);
    assert_eq!(found, said);
}
