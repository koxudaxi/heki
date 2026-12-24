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
    ]
}

/// How a pydantic model stores and deletes its attributes, and what a field left out at
/// construction holds.
pub(super) fn pydantic_models() -> Vec<(Vec<String>, EcosystemEntry)> {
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
                builds_receiver: Some(FieldValues {
                    param: Some("update".into()),
                    ..FieldValues::default()
                }),
                ..entry(&[])
            },
        ),
        (
            s(&["pydantic.BaseModel.model_construct"]),
            EcosystemEntry {
                builds_receiver: Some(FieldValues {
                    keywords: true,
                    ..FieldValues::default()
                }),
                ..returning(SELF_RETURN_TYPE, entry(&[]))
            },
        ),
        (
            s(&["pydantic.BaseModel.model_validate"]),
            EcosystemEntry {
                builds_receiver: Some(FieldValues {
                    arg: Some(0),
                    param: Some("obj".into()),
                    only_from_dict: true,
                    ..FieldValues::default()
                }),
                ..returning(SELF_RETURN_TYPE, entry(&[]))
            },
        ),
        (
            s(&[
                "pydantic.BaseModel.model_validate_json",
                "pydantic.BaseModel.model_validate_strings",
                "pydantic.BaseModel.parse_obj",
                "pydantic.BaseModel.parse_raw",
                "pydantic.BaseModel.parse_file",
                "pydantic.v1.BaseModel.parse_obj",
                "pydantic.v1.BaseModel.parse_raw",
                "pydantic.v1.BaseModel.parse_file",
            ]),
            returning(SELF_RETURN_TYPE, entry(&[])),
        ),
    ]
}
