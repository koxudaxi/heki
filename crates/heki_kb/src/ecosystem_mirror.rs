//! Mirror rows for LLM and event-loop SDKs and for pydantic's models, verified against `kb/ecosystem/`.

use super::*;
use ExecEffectKind::*;

fn s(names: &[&str]) -> Vec<String> {
    names.iter().map(|n| (*n).to_owned()).collect()
}

fn with_prefix_all(prefixes: &[&str], members: &[&str]) -> Vec<String> {
    prefixes
        .iter()
        .flat_map(|p| members.iter().map(move |m| format!("{p}.{m}")))
        .collect()
}

fn entry(effects: &[ExecEffectKind]) -> EcosystemEntry {
    EcosystemEntry {
        effects: effects.to_vec(),
        opaque_to_layer3: true,
        ..EcosystemEntry::default()
    }
}

fn async_safe(e: EcosystemEntry) -> EcosystemEntry {
    EcosystemEntry {
        async_safe: true,
        ..e
    }
}

fn returning(ty: &str, e: EcosystemEntry) -> EcosystemEntry {
    EcosystemEntry {
        return_type: Some(ty.to_owned()),
        ..e
    }
}

fn with_cases(cases: Vec<ArgCase>, e: EcosystemEntry) -> EcosystemEntry {
    EcosystemEntry { cases, ..e }
}

fn conditional(effects: &[ExecEffectKind]) -> EcosystemEntry {
    EcosystemEntry {
        emits: Emits::UnlessConfiguredOtherwise,
        ..entry(effects)
    }
}

/// A CSV reader or writer, which over a `StringIO` handed as `param` is one of `class`.
fn over_memory(param: &str, class: &str) -> EcosystemEntry {
    let held = ArgCase {
        arg: Some(0),
        param: Some(param.to_owned()),
        instance_of: s(&["io.StringIO"]),
        return_type: Some(class.to_owned()),
        ..ArgCase::default()
    };
    with_cases(vec![held], entry(&[]))
}

/// `entry` as the lists of the tests write it, without the categories of its effects, which the
/// tests of [`super::effects`] read from the rows.
pub(super) fn uncategorized(entry: &EcosystemEntry) -> EcosystemEntry {
    let mut entry = entry.clone();
    let cases = entry.cases.iter_mut().filter_map(|c| c.effects.as_mut());
    for effects in std::iter::once(&mut entry.effects).chain(cases) {
        effects.retain(|e| !e.is_category());
    }
    entry
}

/// The classes the catalog lists for their other names alone, with those names.
const NAMED_CLASSES: &[(&str, &[&str])] = &[
    (
        "sqlalchemy.engine.Connection",
        &["sqlalchemy.Connection", "sqlalchemy.engine.base.Connection"],
    ),
    (
        "sqlalchemy.engine.Engine",
        &["sqlalchemy.Engine", "sqlalchemy.engine.base.Engine"],
    ),
    (
        "sqlalchemy.engine.Result",
        &["sqlalchemy.Result", "sqlalchemy.engine.result.Result"],
    ),
    (
        "sqlalchemy.sql.Select",
        &["sqlalchemy.Select", "sqlalchemy.sql.expression.Select"],
    ),
    (
        "sqlalchemy.orm.Session",
        &["sqlalchemy.orm.session.Session"],
    ),
    (
        "sqlalchemy.ext.asyncio.AsyncSession",
        &["sqlalchemy.ext.asyncio.session.AsyncSession"],
    ),
];

/// The other names of the classes whose constructor the catalog describes.
const OTHER_NAMES: &[(&str, &[&str])] = &[
    (
        "sqlalchemy.engine.ScalarResult",
        &[
            "sqlalchemy.ScalarResult",
            "sqlalchemy.engine.result.ScalarResult",
        ],
    ),
    ("requests.Session", &["requests.sessions.Session"]),
    ("aiohttp.ClientSession", &["aiohttp.client.ClientSession"]),
    ("redis.Redis", &["redis.client.Redis"]),
    ("redis.asyncio.Redis", &["redis.asyncio.client.Redis"]),
    ("openai.OpenAI", &["openai.Client"]),
    ("openai.AsyncOpenAI", &["openai.AsyncClient"]),
    ("anthropic.Anthropic", &["anthropic.Client"]),
    ("anthropic.AsyncAnthropic", &["anthropic.AsyncClient"]),
    ("curl_cffi.requests.Session", &["curl_cffi.Session"]),
    (
        "curl_cffi.requests.AsyncSession",
        &["curl_cffi.AsyncSession"],
    ),
];

fn named_classes() -> Vec<(Vec<String>, EcosystemEntry)> {
    let row = |class: &str| EcosystemEntry {
        async_safe: class.contains(".asyncio."),
        ..entry(&[])
    };
    (NAMED_CLASSES.iter())
        .map(|(class, _)| (s(&[class]), row(class)))
        .collect()
}

/// `row` with the other names an import gives its class.
pub(super) fn named(row: EcosystemEntry) -> EcosystemEntry {
    let mut classes = NAMED_CLASSES.iter().chain(OTHER_NAMES);
    match classes.find(|(class, _)| *class == row.symbol) {
        Some((_, names)) => EcosystemEntry {
            aliases: s(names),
            ..row
        },
        None => row,
    }
}

/// The requests of the LLM SDKs, reached through the clients' attributes, and the builders
/// returning a client of the receiver's class.
pub(super) fn llm_requests() -> Vec<(Vec<String>, EcosystemEntry)> {
    const BUILDERS: &[&str] = &["with_options", "copy"];
    vec![
        (
            with_prefix_all(
                &["openai.OpenAI", "openai.AzureOpenAI", "anthropic.Anthropic"],
                BUILDERS,
            ),
            returning(SELF_RETURN_TYPE, entry(&[])),
        ),
        (
            with_prefix_all(
                &[
                    "openai.AsyncOpenAI",
                    "openai.AsyncAzureOpenAI",
                    "anthropic.AsyncAnthropic",
                ],
                BUILDERS,
            ),
            async_safe(returning(SELF_RETURN_TYPE, entry(&[]))),
        ),
        (
            s(&[
                "openai.resources.chat.Completions.create",
                "openai.resources.responses.Responses.create",
                "openai.resources.Embeddings.create",
                "anthropic.resources.Messages.create",
                "google.genai.models.Models.generate_content",
                "google.genai.models.Models.embed_content",
            ]),
            entry(&[BlockingNet]),
        ),
        (
            s(&[
                "openai.resources.chat.AsyncCompletions.create",
                "openai.resources.responses.AsyncResponses.create",
                "openai.resources.AsyncEmbeddings.create",
                "anthropic.resources.AsyncMessages.create",
                "google.genai.models.AsyncModels.generate_content",
                "google.genai.models.AsyncModels.embed_content",
            ]),
            async_safe(entry(&[])),
        ),
    ]
}

/// An in-process database that may be in memory: its statements wait on nothing known.
pub(super) fn duckdb() -> Vec<(Vec<String>, EcosystemEntry)> {
    let connection = |effects| returning("duckdb.DuckDBPyConnection", entry(effects));
    let runs = |methods| with_prefix_all(&["duckdb", "duckdb.DuckDBPyConnection"], methods);
    vec![
        (s(&["duckdb.connect"]), connection(&[UnpooledClientAlloc])),
        (runs(&["execute"]), connection(&[DbQuery])),
        // `executemany` says the category alone.
        (runs(&["executemany"]), connection(&[])),
        (s(&["duckdb.DuckDBPyConnection.cursor"]), connection(&[])),
        (
            runs(&["sql", "query", "from_query"]),
            EcosystemEntry {
                emits: Emits::UnlessReadLater,
                ..entry(&[DbQuery])
            },
        ),
    ]
}

/// Event-loop SDK rows (`langchain_core`, `litellm`, `huggingface_hub`, `apscheduler`,
/// `telegram`, `langgraph`, `watchfiles`, `model2vec`) plus `urllib.request.OpenerDirector.open`.
pub(super) fn event_loop_sdks() -> Vec<(Vec<String>, EcosystemEntry)> {
    let local_files_only = vec![ArgCase {
        param: Some("local_files_only".into()),
        equals: Some(ArgLiteral::Bool(true)),
        effects: Some(vec![BlockingFs]),
        emits: Some(Emits::Always),
        ..ArgCase::default()
    }];
    let run_as_future = vec![ArgCase {
        param: Some("run_as_future".into()),
        equals: Some(ArgLiteral::Bool(true)),
        effects: Some(Vec::new()),
        ..ArgCase::default()
    }];
    let mock_response = vec![
        ArgCase {
            param: Some("mock_response".into()),
            nonempty: true,
            effects: Some(Vec::new()),
            ..ArgCase::default()
        },
        ArgCase {
            param: Some("mock_response".into()),
            passed: true,
            emits: Some(Emits::UnlessConfiguredOtherwise),
            ..ArgCase::default()
        },
    ];
    let wait_false = vec![ArgCase {
        arg: Some(0),
        param: Some("wait".into()),
        equals: Some(ArgLiteral::Bool(false)),
        effects: Some(Vec::new()),
        ..ArgCase::default()
    }];
    let mut rows = vec![
        (
            s(&["urllib.request.OpenerDirector.open"]),
            with_cases(
                vec![
                    ArgCase {
                        arg: Some(0),
                        param: Some("fullurl".into()),
                        prefix: s(&["data:"]),
                        effects: Some(Vec::new()),
                        ..ArgCase::default()
                    },
                    ArgCase {
                        arg: Some(0),
                        param: Some("fullurl".into()),
                        prefix: s(&["file:"]),
                        effects: Some(vec![BlockingFs]),
                        ..ArgCase::default()
                    },
                ],
                entry(&[BlockingNet, UnpooledClientAlloc]),
            ),
        ),
        (
            s(&[
                "langchain_core.runnables.base.Runnable.invoke",
                "langchain_core.runnables.Runnable.invoke",
                "langchain_core.runnables.base.Runnable.batch",
                "langchain_core.runnables.Runnable.batch",
                "langchain_core.language_models.chat_models.BaseChatModel.invoke",
                "langchain_core.language_models.BaseChatModel.invoke",
                "langchain_core.language_models.chat_models.BaseChatModel.batch",
                "langchain_core.language_models.BaseChatModel.batch",
                "langchain_core.language_models.llms.BaseLLM.invoke",
                "langchain_core.language_models.BaseLLM.invoke",
                "langchain_core.language_models.llms.BaseLLM.batch",
                "langchain_core.language_models.BaseLLM.batch",
                "langchain_core.embeddings.embeddings.Embeddings.embed_documents",
                "langchain_core.embeddings.Embeddings.embed_documents",
                "langchain_core.embeddings.embeddings.Embeddings.embed_query",
                "langchain_core.embeddings.Embeddings.embed_query",
                "langchain_core.vectorstores.base.VectorStore.similarity_search",
                "langchain_core.vectorstores.VectorStore.similarity_search",
                "langchain_core.vectorstores.base.VectorStore.add_documents",
                "langchain_core.vectorstores.VectorStore.add_documents",
                "langchain_core.retrievers.BaseRetriever.invoke",
                "langgraph.pregel.Pregel.invoke",
                "langgraph.graph.state.CompiledStateGraph.invoke",
                "langgraph.pregel.Pregel.batch",
                "langgraph.graph.state.CompiledStateGraph.batch",
                "langgraph.pregel.Pregel.get_state",
                "langgraph.graph.state.CompiledStateGraph.get_state",
                "langgraph.pregel.Pregel.update_state",
                "langgraph.graph.state.CompiledStateGraph.update_state",
                "model2vec.StaticModel.from_pretrained",
            ]),
            conditional(&[BlockingNet]),
        ),
        (
            s(&[
                "litellm.completion",
                "litellm.embedding",
                "litellm.Router.completion",
                "litellm.Router.embedding",
            ]),
            with_cases(mock_response, entry(&[BlockingNet])),
        ),
        (
            s(&[
                "litellm.image_generation",
                "litellm.moderation",
                "litellm.transcription",
                "litellm.text_completion",
                "litellm.rerank",
                "huggingface_hub.HfApi.model_info",
                "huggingface_hub.HfApi.dataset_info",
                "huggingface_hub.HfApi.space_info",
                "huggingface_hub.HfApi.repo_info",
                "huggingface_hub.HfApi.list_repo_files",
                "huggingface_hub.HfApi.create_repo",
                "huggingface_hub.HfApi.delete_repo",
                "huggingface_hub.HfApi.delete_file",
                "huggingface_hub.HfApi.whoami",
                "huggingface_hub.HfApi.file_exists",
                "huggingface_hub.HfApi.repo_exists",
                "huggingface_hub.InferenceClient.chat_completion",
                "huggingface_hub.InferenceClient.text_generation",
                "huggingface_hub.InferenceClient.feature_extraction",
                "telegram.ext.Application.run_polling",
                "telegram.ext.Application.run_webhook",
            ]),
            entry(&[BlockingNet]),
        ),
        (
            s(&[
                "huggingface_hub.hf_hub_download",
                "huggingface_hub.file_download.hf_hub_download",
                "huggingface_hub.snapshot_download",
                "huggingface_hub._snapshot_download.snapshot_download",
                "huggingface_hub.HfApi.hf_hub_download",
                "huggingface_hub.HfApi.snapshot_download",
            ]),
            with_cases(local_files_only, conditional(&[BlockingNet])),
        ),
        (
            s(&[
                "huggingface_hub.HfApi.upload_file",
                "huggingface_hub.HfApi.upload_folder",
            ]),
            with_cases(run_as_future, entry(&[BlockingNet])),
        ),
        (
            s(&[
                "apscheduler.schedulers.blocking.BlockingScheduler.start",
                "watchfiles.watch().__iter__",
                "watchfiles.run_process",
            ]),
            entry(&[BlockingSync]),
        ),
        (
            s(&["watchfiles.watch"]),
            returning("watchfiles.watch()", entry(&[])),
        ),
        (
            s(&[
                "apscheduler.schedulers.blocking.BlockingScheduler.shutdown",
                "apscheduler.schedulers.base.BaseScheduler.shutdown",
            ]),
            with_cases(wait_false, entry(&[BlockingSync])),
        ),
        (
            s(&["langgraph.graph.StateGraph.compile"]),
            returning("langgraph.graph.state.CompiledStateGraph", entry(&[])),
        ),
        (
            s(&[
                "langchain_core.runnables.base.Runnable.ainvoke",
                "langchain_core.runnables.Runnable.ainvoke",
                "langchain_core.runnables.base.Runnable.abatch",
                "langchain_core.runnables.Runnable.abatch",
                "langchain_core.language_models.chat_models.BaseChatModel.ainvoke",
                "langchain_core.language_models.BaseChatModel.ainvoke",
                "langchain_core.language_models.chat_models.BaseChatModel.abatch",
                "langchain_core.language_models.BaseChatModel.abatch",
                "langchain_core.language_models.llms.BaseLLM.ainvoke",
                "langchain_core.language_models.BaseLLM.ainvoke",
                "langchain_core.language_models.llms.BaseLLM.abatch",
                "langchain_core.language_models.BaseLLM.abatch",
                "langchain_core.embeddings.embeddings.Embeddings.aembed_documents",
                "langchain_core.embeddings.Embeddings.aembed_documents",
                "langchain_core.embeddings.embeddings.Embeddings.aembed_query",
                "langchain_core.embeddings.Embeddings.aembed_query",
                "langchain_core.vectorstores.base.VectorStore.asimilarity_search",
                "langchain_core.vectorstores.VectorStore.asimilarity_search",
                "langchain_core.vectorstores.base.VectorStore.aadd_documents",
                "langchain_core.vectorstores.VectorStore.aadd_documents",
                "langchain_core.retrievers.BaseRetriever.ainvoke",
                "litellm.acompletion",
                "litellm.aembedding",
                "litellm.aimage_generation",
                "litellm.amoderation",
                "litellm.atranscription",
                "litellm.atext_completion",
                "litellm.arerank",
                "litellm.Router.acompletion",
                "litellm.Router.aembedding",
                "huggingface_hub.AsyncInferenceClient.chat_completion",
                "huggingface_hub.AsyncInferenceClient.text_generation",
                "huggingface_hub.AsyncInferenceClient.feature_extraction",
                "telegram.Bot.send_message",
                "telegram.Bot.get_me",
                "telegram.Bot.get_updates",
                "telegram.Bot.edit_message_text",
                "telegram.Bot.delete_message",
                "telegram.Bot.send_photo",
                "telegram.Bot.send_document",
                "telegram.Bot.answer_callback_query",
                "langgraph.pregel.Pregel.ainvoke",
                "langgraph.graph.state.CompiledStateGraph.ainvoke",
                "langgraph.pregel.Pregel.abatch",
                "langgraph.graph.state.CompiledStateGraph.abatch",
                "langgraph.pregel.Pregel.aget_state",
                "langgraph.graph.state.CompiledStateGraph.aget_state",
                "langgraph.pregel.Pregel.aupdate_state",
                "langgraph.graph.state.CompiledStateGraph.aupdate_state",
                "watchfiles.awatch",
                "watchfiles.arun_process",
            ]),
            async_safe(entry(&[])),
        ),
    ];
    rows.extend(category_rows());
    rows.extend(named_classes());
    rows
}

/// The rows that say a category and nothing else: networks, child processes, compressed files,
/// `aiofiles`, `aiosqlite`, and the sessions ending a transaction.
fn category_rows() -> Vec<(Vec<String>, EcosystemEntry)> {
    vec![
        (
            s(&[
                "socket.socket",
                "socket.create_connection",
                "socket.create_server",
            ]),
            returning("socket.socket", entry(&[])),
        ),
        (
            s(&[
                "socket.socket.connect",
                "socket.socket.connect_ex",
                "socket.socket.bind",
                "socket.socket.accept",
                "socket.socket.send",
                "socket.socket.sendall",
                "socket.socket.sendto",
                "socket.socket.sendmsg",
                "socket.socket.sendfile",
                "socket.socket.recv",
                "socket.socket.recv_into",
                "socket.socket.recvfrom",
                "socket.socket.recvfrom_into",
                "socket.socket.recvmsg",
                "socket.socket.recvmsg_into",
                "ssl.SSLSocket.connect",
                "ssl.SSLSocket.connect_ex",
                "ssl.SSLSocket.bind",
                "ssl.SSLSocket.accept",
                "ssl.SSLSocket.do_handshake",
                "ssl.SSLSocket.unwrap",
                "ssl.SSLSocket.read",
                "ssl.SSLSocket.write",
                "ssl.SSLSocket.send",
                "ssl.SSLSocket.sendall",
                "ssl.SSLSocket.sendfile",
                "ssl.SSLSocket.recv",
                "ssl.SSLSocket.recv_into",
                "http.client.HTTPConnection.connect",
                "http.client.HTTPConnection.request",
                "http.client.HTTPConnection.endheaders",
                "http.client.HTTPConnection.send",
                "http.client.HTTPConnection.getresponse",
                "http.client.HTTPSConnection.connect",
                "http.client.HTTPSConnection.request",
                "http.client.HTTPSConnection.endheaders",
                "http.client.HTTPSConnection.send",
                "http.client.HTTPSConnection.getresponse",
                "smtplib.SMTP",
                "smtplib.SMTP.connect",
                "smtplib.SMTP.helo",
                "smtplib.SMTP.ehlo",
                "smtplib.SMTP.starttls",
                "smtplib.SMTP.login",
                "smtplib.SMTP.sendmail",
                "smtplib.SMTP.send_message",
                "smtplib.SMTP.noop",
                "smtplib.SMTP.quit",
                "smtplib.SMTP.docmd",
                "smtplib.SMTP_SSL",
                "smtplib.SMTP_SSL.connect",
                "smtplib.SMTP_SSL.helo",
                "smtplib.SMTP_SSL.ehlo",
                "smtplib.SMTP_SSL.starttls",
                "smtplib.SMTP_SSL.login",
                "smtplib.SMTP_SSL.sendmail",
                "smtplib.SMTP_SSL.send_message",
                "smtplib.SMTP_SSL.noop",
                "smtplib.SMTP_SSL.quit",
                "smtplib.SMTP_SSL.docmd",
                "asyncio.subprocess.Process.send_signal",
                "asyncio.subprocess.Process.terminate",
                "asyncio.subprocess.Process.kill",
                "subprocess.Popen",
                "subprocess.Popen.send_signal",
                "subprocess.Popen.terminate",
                "subprocess.Popen.kill",
                "os.posix_spawn",
                "os.posix_spawnp",
                "os.fork",
                "os.forkpty",
                "os.execl",
                "os.execle",
                "os.execlp",
                "os.execlpe",
                "os.execv",
                "os.execve",
                "os.execvp",
                "os.execvpe",
                "gzip.open",
                "bz2.open",
                "lzma.open",
                "sqlalchemy.orm.Session.rollback",
                "sqlalchemy.orm.Session.close",
                "sqlmodel.Session.rollback",
                "sqlmodel.Session.close",
            ]),
            entry(&[]),
        ),
        (
            s(&["ssl.SSLContext.wrap_socket"]),
            returning("ssl.SSLSocket", entry(&[])),
        ),
        (
            s(&[
                "asyncio.open_connection",
                "asyncio.open_unix_connection",
                "asyncio.start_server",
                "asyncio.start_unix_server",
                "asyncio.StreamWriter.drain",
                "asyncio.StreamWriter.writelines",
                "asyncio.AbstractEventLoop.create_connection",
                "asyncio.AbstractEventLoop.create_unix_connection",
                "asyncio.AbstractEventLoop.create_server",
                "asyncio.AbstractEventLoop.create_unix_server",
                "asyncio.AbstractEventLoop.create_datagram_endpoint",
                "asyncio.AbstractEventLoop.getaddrinfo",
                "asyncio.AbstractEventLoop.getnameinfo",
                "asyncio.AbstractEventLoop.sock_connect",
                "asyncio.AbstractEventLoop.sock_accept",
                "asyncio.AbstractEventLoop.sock_recv",
                "asyncio.AbstractEventLoop.sock_recv_into",
                "asyncio.AbstractEventLoop.sock_sendall",
                "asyncio.BaseEventLoop.create_connection",
                "asyncio.BaseEventLoop.create_unix_connection",
                "asyncio.BaseEventLoop.create_server",
                "asyncio.BaseEventLoop.create_unix_server",
                "asyncio.BaseEventLoop.create_datagram_endpoint",
                "asyncio.BaseEventLoop.getaddrinfo",
                "asyncio.BaseEventLoop.getnameinfo",
                "asyncio.BaseEventLoop.sock_connect",
                "asyncio.BaseEventLoop.sock_accept",
                "asyncio.BaseEventLoop.sock_recv",
                "asyncio.BaseEventLoop.sock_recv_into",
                "asyncio.BaseEventLoop.sock_sendall",
                "asyncio.create_subprocess_exec",
                "asyncio.create_subprocess_shell",
                "asyncio.subprocess.Process.communicate",
                "asyncio.subprocess.Process.wait",
                "aiofiles.open",
                "aiofiles.tempfile.TemporaryFile",
                "aiofiles.tempfile.NamedTemporaryFile",
                "aiofiles.tempfile.TemporaryDirectory",
                "aiofiles.os.listdir",
                "aiofiles.os.scandir",
                "aiofiles.os.stat",
                "aiofiles.os.mkdir",
                "aiofiles.os.makedirs",
                "aiofiles.os.rename",
                "aiofiles.os.replace",
                "aiofiles.os.rmdir",
                "aiofiles.os.remove",
                "aiofiles.os.unlink",
                "aiofiles.os.path.exists",
                "aiofiles.os.path.isfile",
                "aiofiles.os.path.isdir",
                "aiofiles.os.path.getsize",
                "aiofiles.os.path.getmtime",
                "aiosqlite.Connection.execute_insert",
                "aiosqlite.Connection.execute_fetchall",
                "aiosqlite.Connection.commit",
                "aiosqlite.Connection.rollback",
                "aiosqlite.Cursor.fetchone",
                "aiosqlite.Cursor.fetchall",
                "aiosqlite.Cursor.fetchmany",
                "aiosqlite.Cursor.__aiter__",
            ]),
            async_safe(entry(&[])),
        ),
        (
            s(&["aiosqlite.connect"]),
            async_safe(returning("aiosqlite.Connection", entry(&[]))),
        ),
        (
            s(&[
                "aiosqlite.Connection.cursor",
                "aiosqlite.Connection.execute",
                "aiosqlite.Connection.executemany",
                "aiosqlite.Connection.executescript",
                "aiosqlite.Cursor.execute",
                "aiosqlite.Cursor.executemany",
                "aiosqlite.Cursor.executescript",
            ]),
            async_safe(returning("aiosqlite.Cursor", entry(&[]))),
        ),
        (
            s(&[
                "os.fdopen",
                "os.read",
                "os.readv",
                "os.readinto",
                "os.write",
                "os.writev",
                "os.pread",
                "os.preadv",
                "os.pwrite",
                "os.pwritev",
                "os.lseek",
                "os.sendfile",
                "os.copy_file_range",
                "os.splice",
                "os.close",
                "os.closerange",
                "os.dup",
                "os.pipe",
                "os.pipe2",
                "os.openpty",
                "os.ftruncate",
                "os.fchmod",
                "os.fchown",
                "os.fstat",
                "os.fstatvfs",
                "os.fpathconf",
                "os.pathconf",
                "os.lockf",
                "os.posix_fadvise",
                "os.posix_fallocate",
                "os.sync",
                "os.memfd_create",
                "os.eventfd_read",
                "os.eventfd_write",
                "os.isatty",
                "os.ttyname",
                "os.get_terminal_size",
                "os.chroot",
                "os.DirEntry.inode",
                "os.DirEntry.is_dir",
                "os.DirEntry.is_file",
                "os.DirEntry.is_junction",
                "os.DirEntry.is_symlink",
                "os.DirEntry.stat",
                "io.open_code",
                "io.FileIO.readall",
                "io.FileIO.readinto",
                "io.BufferedReader.peek",
                "io.BufferedReader.read1",
                "io.BufferedReader.readinto",
                "io.BufferedReader.readinto1",
                "io.BufferedRandom.peek",
                "io.BufferedRandom.read1",
                "io.BufferedRandom.readinto",
                "io.BufferedRandom.readinto1",
                "codecs.open",
                "configparser.ConfigParser.read",
                "configparser.ConfigParser.read_file",
                "configparser.ConfigParser.write",
                "configparser.RawConfigParser.read",
                "configparser.RawConfigParser.read_file",
                "configparser.RawConfigParser.write",
                "csv.DictWriter.writeheader",
                "csv.DictWriter.writerow",
                "csv.DictWriter.writerows",
                "pickle.load",
                "pickle.dump",
                "pickle.Pickler.dump",
                "pickle.Unpickler.load",
                "marshal.load",
                "marshal.dump",
                "plistlib.load",
                "plistlib.dump",
                "email.message_from_file",
                "email.message_from_binary_file",
                "shutil.copyfileobj",
                "tempfile.gettempdir",
                "tempfile.gettempdirb",
                "tempfile.TemporaryDirectory.cleanup",
                "tempfile.SpooledTemporaryFile.rollover",
                "tracemalloc.Snapshot.dump",
                "tracemalloc.Snapshot.load",
                "inspect.findsource",
                "inspect.getcomments",
                "inspect.getsource",
                "inspect.getsourcefile",
                "inspect.getsourcelines",
                "xml.etree.ElementTree.parse",
                "xml.etree.ElementTree.iterparse",
                "xml.etree.ElementTree.ElementTree.parse",
                "xml.etree.ElementTree.ElementTree.write",
                "xml.dom.minidom.parse",
                "xml.dom.pulldom.parse",
                "xml.sax.parse",
                "zoneinfo.ZoneInfo",
                "zoneinfo.ZoneInfo.no_cache",
                "zoneinfo.available_timezones",
                "zipfile.is_zipfile",
                "zipfile.ZipFile.close",
                "mimetypes.init",
                "mimetypes.guess_type",
                "mimetypes.guess_file_type",
                "mimetypes.guess_extension",
                "mimetypes.guess_all_extensions",
                "gettext.find",
                "gettext.translation",
                "gettext.gettext",
                "gettext.ngettext",
                "gettext.pgettext",
                "gettext.npgettext",
                "http.cookiejar.MozillaCookieJar.load",
                "http.cookiejar.MozillaCookieJar.save",
                "http.cookiejar.LWPCookieJar.load",
                "http.cookiejar.LWPCookieJar.save",
                "pwd.getpwnam",
                "pwd.getpwuid",
                "pwd.getpwall",
                "grp.getgrnam",
                "grp.getgrgid",
                "grp.getgrall",
                "importlib.resources.read_text",
                "importlib.resources.read_binary",
                "importlib.resources.open_text",
                "importlib.resources.open_binary",
                "importlib.resources.is_resource",
                "importlib.resources.contents",
                "logging.shutdown",
                "logging.FileHandler.close",
                "linecache.getline",
                "linecache.getlines",
                "linecache.checkcache",
            ]),
            entry(&[]),
        ),
        (
            s(&[
                "sys.displayhook",
                "sys.excepthook",
                "traceback.print_tb",
                "traceback.print_list",
                "traceback.print_last",
                "traceback.TracebackException.print",
                "logging.Logger.handle",
                "logging.StreamHandler.emit",
                "logging.StreamHandler.flush",
                "argparse.ArgumentParser.parse_args",
                "argparse.ArgumentParser.parse_known_args",
                "argparse.ArgumentParser.parse_intermixed_args",
                "argparse.ArgumentParser.parse_known_intermixed_args",
                "argparse.ArgumentParser.print_help",
                "argparse.ArgumentParser.print_usage",
                "argparse.ArgumentParser.error",
                "argparse.ArgumentParser.exit",
                "optparse.OptionParser.parse_args",
                "optparse.OptionParser.print_help",
                "optparse.OptionParser.print_usage",
                "optparse.OptionParser.print_version",
                "optparse.OptionParser.error",
                "optparse.OptionParser.exit",
                "dis.dis",
                "dis.disassemble",
                "dis.distb",
                "dis.show_code",
                "pickletools.dis",
                "typing.reveal_type",
                "xml.etree.ElementTree.dump",
                "calendar.prmonth",
                "calendar.prcal",
                "calendar.TextCalendar.prmonth",
                "calendar.TextCalendar.prweek",
                "calendar.TextCalendar.pryear",
                "faulthandler.dump_traceback",
                "faulthandler.dump_traceback_later",
                "faulthandler.dump_c_stack",
            ]),
            entry(&[Output]),
        ),
        (
            s(&["builtins.input", "builtins.breakpoint"]),
            entry(&[Output]),
        ),
        (
            s(&[
                "os.kill",
                "os.killpg",
                "os.abort",
                "os._exit",
                "signal.raise_signal",
                "signal.pthread_kill",
                "signal.pidfd_send_signal",
                "concurrent.futures.ProcessPoolExecutor.kill_workers",
                "concurrent.futures.ProcessPoolExecutor.terminate_workers",
                "uuid.getnode",
            ]),
            entry(&[]),
        ),
        (
            s(&[
                "sqlite3.Connection.close",
                "sqlite3.Connection.backup",
                "sqlite3.Connection.iterdump",
                "sqlite3.Connection.blobopen",
                "sqlite3.Connection.serialize",
                "sqlite3.Connection.deserialize",
                "sqlite3.Connection.load_extension",
            ]),
            entry(&[]),
        ),
        (
            s(&[
                "concurrent.futures.Executor.shutdown",
                "concurrent.futures.as_completed",
                "sched.scheduler.run",
                "asyncio.run",
                "asyncio.Runner.run",
                "asyncio.AbstractEventLoop.run_until_complete",
                "asyncio.BaseEventLoop.run_until_complete",
                "asyncio.AbstractEventLoop.run_forever",
                "asyncio.BaseEventLoop.run_forever",
            ]),
            entry(&[]),
        ),
        (s(&["email.utils.make_msgid"]), entry(&[])),
        (
            s(&[
                "asyncio.wait",
                "asyncio.Lock.acquire",
                "asyncio.Lock.__aenter__",
                "asyncio.Semaphore.acquire",
                "asyncio.Semaphore.__aenter__",
                "asyncio.BoundedSemaphore.acquire",
                "asyncio.BoundedSemaphore.__aenter__",
                "asyncio.Condition.acquire",
                "asyncio.Condition.__aenter__",
                "asyncio.Condition.wait",
                "asyncio.Condition.wait_for",
                "asyncio.Event.wait",
                "asyncio.Queue.get",
                "asyncio.Queue.put",
                "asyncio.Queue.join",
                "asyncio.PriorityQueue.get",
                "asyncio.PriorityQueue.put",
                "asyncio.PriorityQueue.join",
                "asyncio.LifoQueue.get",
                "asyncio.LifoQueue.put",
                "asyncio.LifoQueue.join",
                "asyncio.Barrier.wait",
                "asyncio.Barrier.__aenter__",
            ]),
            async_safe(entry(&[])),
        ),
        (
            s(&[
                "asyncio.Semaphore",
                "asyncio.BoundedSemaphore",
                "asyncio.Event",
                "asyncio.Queue",
                "asyncio.PriorityQueue",
                "asyncio.LifoQueue",
                "asyncio.Barrier",
                "asyncio.Lock.locked",
                "asyncio.Lock.release",
                "asyncio.Lock.__aexit__",
                "asyncio.Semaphore.locked",
                "asyncio.Semaphore.release",
                "asyncio.Semaphore.__aexit__",
                "asyncio.BoundedSemaphore.locked",
                "asyncio.BoundedSemaphore.release",
                "asyncio.BoundedSemaphore.__aexit__",
                "asyncio.Condition.locked",
                "asyncio.Condition.release",
                "asyncio.Condition.notify",
                "asyncio.Condition.notify_all",
                "asyncio.Condition.__aexit__",
                "asyncio.Event.set",
                "asyncio.Event.clear",
                "asyncio.Event.is_set",
                "asyncio.Barrier.abort",
                "asyncio.Barrier.__aexit__",
                "asyncio.current_task",
                "asyncio.all_tasks",
                "asyncio.iscoroutine",
                "asyncio.iscoroutinefunction",
                "asyncio.isfuture",
                "asyncio.Future",
                "asyncio.Future.done",
                "asyncio.Future.cancelled",
                "asyncio.Future.cancel",
                "asyncio.Future.exception",
                "asyncio.Future.set_result",
                "asyncio.Future.set_exception",
                "asyncio.Future.add_done_callback",
                "asyncio.Future.remove_done_callback",
                "asyncio.Future.get_loop",
                "asyncio.Task.result",
                "asyncio.Task.done",
                "asyncio.Task.cancelled",
                "asyncio.Task.cancel",
                "asyncio.Task.uncancel",
                "asyncio.Task.cancelling",
                "asyncio.Task.exception",
                "asyncio.Task.get_name",
                "asyncio.Task.set_name",
                "asyncio.Task.get_coro",
                "asyncio.Task.get_context",
                "asyncio.Task.add_done_callback",
                "asyncio.Task.remove_done_callback",
                "asyncio.Queue.empty",
                "asyncio.Queue.full",
                "asyncio.Queue.qsize",
                "asyncio.Queue.get_nowait",
                "asyncio.Queue.put_nowait",
                "asyncio.Queue.task_done",
                "asyncio.Queue.shutdown",
                "asyncio.PriorityQueue.empty",
                "asyncio.PriorityQueue.full",
                "asyncio.PriorityQueue.qsize",
                "asyncio.PriorityQueue.get_nowait",
                "asyncio.PriorityQueue.put_nowait",
                "asyncio.PriorityQueue.task_done",
                "asyncio.PriorityQueue.shutdown",
                "asyncio.LifoQueue.empty",
                "asyncio.LifoQueue.full",
                "asyncio.LifoQueue.qsize",
                "asyncio.LifoQueue.get_nowait",
                "asyncio.LifoQueue.put_nowait",
                "asyncio.LifoQueue.task_done",
                "asyncio.LifoQueue.shutdown",
                "sqlite3.Row",
                "sqlite3.register_adapter",
                "sqlite3.register_converter",
                "sqlite3.complete_statement",
                "sqlite3.enable_callback_tracebacks",
                "sqlite3.Cursor.close",
                "sqlite3.Connection.create_function",
                "sqlite3.Connection.create_aggregate",
                "sqlite3.Connection.create_collation",
                "sqlite3.Connection.create_window_function",
                "sqlite3.Connection.set_authorizer",
                "sqlite3.Connection.set_progress_handler",
                "sqlite3.Connection.set_trace_callback",
                "sqlite3.Connection.interrupt",
                "zipfile.ZipInfo",
                "zipfile.ZipInfo.is_dir",
                "zipfile.ZipFile.namelist",
                "zipfile.ZipFile.infolist",
                "zipfile.ZipFile.getinfo",
                "ctypes.Structure",
                "ctypes.Union",
                "ctypes.byref",
                "ctypes.sizeof",
                "ctypes.alignment",
                "ctypes.addressof",
                "ctypes.pointer",
                "ctypes.POINTER",
                "ctypes.cast",
                "ctypes.create_string_buffer",
                "ctypes.create_unicode_buffer",
                "ctypes.c_bool",
                "ctypes.c_byte",
                "ctypes.c_ubyte",
                "ctypes.c_char",
                "ctypes.c_char_p",
                "ctypes.c_wchar",
                "ctypes.c_wchar_p",
                "ctypes.c_void_p",
                "ctypes.c_short",
                "ctypes.c_ushort",
                "ctypes.c_int",
                "ctypes.c_uint",
                "ctypes.c_long",
                "ctypes.c_ulong",
                "ctypes.c_longlong",
                "ctypes.c_ulonglong",
                "ctypes.c_int8",
                "ctypes.c_int16",
                "ctypes.c_int32",
                "ctypes.c_int64",
                "ctypes.c_uint8",
                "ctypes.c_uint16",
                "ctypes.c_uint32",
                "ctypes.c_uint64",
                "ctypes.c_size_t",
                "ctypes.c_ssize_t",
                "ctypes.c_float",
                "ctypes.c_double",
                "ctypes.c_longdouble",
            ]),
            entry(&[]),
        ),
        (
            s(&[
                "typing.IO.read",
                "typing.IO.readline",
                "typing.IO.readlines",
                "typing.IO.write",
                "typing.IO.writelines",
                "typing.IO.flush",
                "typing.IO.close",
                "typing.IO.seek",
                "typing.IO.truncate",
                "typing.IO.__iter__",
                "typing.TextIO.read",
                "typing.TextIO.readline",
                "typing.TextIO.readlines",
                "typing.TextIO.write",
                "typing.TextIO.writelines",
                "typing.TextIO.flush",
                "typing.TextIO.close",
                "typing.TextIO.seek",
                "typing.TextIO.truncate",
                "typing.TextIO.__iter__",
                "typing.BinaryIO.read",
                "typing.BinaryIO.readline",
                "typing.BinaryIO.readlines",
                "typing.BinaryIO.write",
                "typing.BinaryIO.writelines",
                "typing.BinaryIO.flush",
                "typing.BinaryIO.close",
                "typing.BinaryIO.seek",
                "typing.BinaryIO.truncate",
                "typing.BinaryIO.__iter__",
                "io.IOBase.read",
                "io.IOBase.readline",
                "io.IOBase.readlines",
                "io.IOBase.write",
                "io.IOBase.writelines",
                "io.IOBase.flush",
                "io.IOBase.close",
                "io.IOBase.seek",
                "io.IOBase.truncate",
                "io.IOBase.__iter__",
                "io.RawIOBase.read",
                "io.RawIOBase.readline",
                "io.RawIOBase.readlines",
                "io.RawIOBase.write",
                "io.RawIOBase.writelines",
                "io.RawIOBase.flush",
                "io.RawIOBase.close",
                "io.RawIOBase.seek",
                "io.RawIOBase.truncate",
                "io.RawIOBase.__iter__",
                "io.BufferedIOBase.read",
                "io.BufferedIOBase.readline",
                "io.BufferedIOBase.readlines",
                "io.BufferedIOBase.write",
                "io.BufferedIOBase.writelines",
                "io.BufferedIOBase.flush",
                "io.BufferedIOBase.close",
                "io.BufferedIOBase.seek",
                "io.BufferedIOBase.truncate",
                "io.BufferedIOBase.__iter__",
                "io.TextIOBase.read",
                "io.TextIOBase.readline",
                "io.TextIOBase.readlines",
                "io.TextIOBase.write",
                "io.TextIOBase.writelines",
                "io.TextIOBase.flush",
                "io.TextIOBase.close",
                "io.TextIOBase.seek",
                "io.TextIOBase.truncate",
                "io.TextIOBase.__iter__",
                "io.BufferedRWPair.read",
                "io.BufferedRWPair.readline",
                "io.BufferedRWPair.readlines",
                "io.BufferedRWPair.write",
                "io.BufferedRWPair.writelines",
                "io.BufferedRWPair.flush",
                "io.BufferedRWPair.close",
                "io.BufferedRWPair.seek",
                "io.BufferedRWPair.truncate",
                "io.BufferedRWPair.__iter__",
                "tempfile.SpooledTemporaryFile.read",
                "tempfile.SpooledTemporaryFile.readline",
                "tempfile.SpooledTemporaryFile.readlines",
                "tempfile.SpooledTemporaryFile.write",
                "tempfile.SpooledTemporaryFile.writelines",
                "tempfile.SpooledTemporaryFile.flush",
                "tempfile.SpooledTemporaryFile.close",
                "tempfile.SpooledTemporaryFile.seek",
                "tempfile.SpooledTemporaryFile.truncate",
                "tempfile.SpooledTemporaryFile.__iter__",
                "io.RawIOBase.readall",
                "io.RawIOBase.readinto",
                "io.BufferedIOBase.read1",
                "io.BufferedIOBase.readinto",
                "sys.stdin.read",
                "sys.stdin.readline",
                "sys.stdin.readlines",
                "sys.stdin.__iter__",
                "_csv.Writer.writerow",
                "_csv.Writer.writerows",
                "_csv.Reader.__iter__",
                "csv.DictReader.__iter__",
            ]),
            entry(&[]),
        ),
        (
            s(&[
                "sys.stdout.write",
                "sys.stdout.writelines",
                "sys.stdout.flush",
                "sys.stderr.write",
                "sys.stderr.writelines",
                "sys.stderr.flush",
                "sys.__stdout__.write",
                "sys.__stdout__.writelines",
                "sys.__stdout__.flush",
                "sys.__stderr__.write",
                "sys.__stderr__.writelines",
                "sys.__stderr__.flush",
            ]),
            entry(&[Output]),
        ),
        (
            s(&[
                "csv.writer().writerow",
                "csv.writer().writerows",
                "csv.reader().__iter__",
                "csv.DictWriter().writeheader",
                "csv.DictWriter().writerow",
                "csv.DictWriter().writerows",
                "csv.DictReader().__iter__",
            ]),
            entry(&[]),
        ),
        (s(&["csv.writer"]), over_memory("csvfile", "csv.writer()")),
        (s(&["csv.reader"]), over_memory("iterable", "csv.reader()")),
        (s(&["csv.DictWriter"]), over_memory("f", "csv.DictWriter()")),
        (s(&["csv.DictReader"]), over_memory("f", "csv.DictReader()")),
    ]
}

/// How a pydantic model stores and deletes its attributes, and what a field left out at
/// construction holds.
pub(super) fn pydantic_models() -> Vec<(Vec<String>, EcosystemEntry)> {
    let parses = |method: &str, through: &[&str], fields: FieldValues| {
        let entry = EcosystemEntry {
            builds_receiver: Some(Box::new(FieldValues {
                through: s(through).into(),
                ..fields
            })),
            ..returning(SELF_RETURN_TYPE, entry(&[]))
        };
        (s(&[method]), entry)
    };
    let of_obj = FieldValues {
        arg: Some(0),
        param: Some("obj".into()),
        ..FieldValues::default()
    };
    let of_dict = FieldValues {
        only_from_dict: true,
        ..of_obj.clone()
    };
    vec![
        (
            with_prefix_all(&["pydantic.BaseModel"], &["__setattr__", "__delattr__"]),
            EcosystemEntry {
                stores_on_instance: true,
                ..entry(&[])
            },
        ),
        (
            s(&["pydantic.BaseModel"]),
            EcosystemEntry {
                aliases: vec!["pydantic.main.BaseModel".to_owned()],
                keeps_hashable_defaults: true,
                class_vars: vec!["model_config".to_owned()],
                ..entry(&[])
            },
        ),
        (
            s(&["pydantic.v1.BaseModel"]),
            EcosystemEntry {
                aliases: vec!["pydantic.v1.main.BaseModel".to_owned()],
                ..entry(&[])
            },
        ),
        (
            s(&["pydantic.BaseModel.model_copy"]),
            EcosystemEntry {
                copy_sanitizer: Some(CopyDepth::Shallow),
                builds_receiver: Some(Box::new(FieldValues {
                    param: Some("update".into()),
                    ..FieldValues::default()
                })),
                ..entry(&[])
            },
        ),
        (
            s(&["pydantic.BaseModel.model_construct"]),
            EcosystemEntry {
                builds_receiver: Some(Box::new(FieldValues {
                    keywords: true,
                    ..FieldValues::default()
                })),
                ..returning(SELF_RETURN_TYPE, entry(&[]))
            },
        ),
        (
            s(&["pydantic.BaseModel.model_validate"]),
            EcosystemEntry {
                builds_receiver: Some(Box::new(FieldValues {
                    arg: Some(0),
                    param: Some("obj".into()),
                    only_from_dict: true,
                    ..FieldValues::default()
                })),
                ..returning(SELF_RETURN_TYPE, entry(&[]))
            },
        ),
        (
            s(&[
                "pydantic.BaseModel.model_validate_json",
                "pydantic.BaseModel.model_validate_strings",
            ]),
            EcosystemEntry {
                builds_receiver: Some(Box::default()),
                ..returning(SELF_RETURN_TYPE, entry(&[]))
            },
        ),
        parses(
            "pydantic.BaseModel.parse_obj",
            &["parse_obj", "model_validate"],
            of_dict,
        ),
        parses(
            "pydantic.BaseModel.parse_raw",
            &["parse_raw", "parse_obj", "model_validate"],
            FieldValues::default(),
        ),
        parses(
            "pydantic.BaseModel.parse_file",
            &["parse_file", "parse_obj", "model_validate"],
            FieldValues::default(),
        ),
        parses("pydantic.v1.BaseModel.parse_obj", &["parse_obj"], of_obj),
        (
            s(&[
                "pydantic.v1.BaseModel.parse_raw",
                "pydantic.v1.BaseModel.parse_file",
            ]),
            returning(SELF_RETURN_TYPE, entry(&[])),
        ),
    ]
}

/// A call that starts a process uses one, and a call that starts only a thread or a task does not.
#[test]
fn a_process_start_uses_a_process() {
    let kb = EffectiveEcosystemKb::load_builtin(&[]).unwrap();
    for row in kb.starts.values() {
        let effects = row.party.effects();
        let starts = effects.contains(&ProcessStart);
        assert_eq!(starts, effects.contains(&Subprocess), "{}", row.symbol);
    }
}
