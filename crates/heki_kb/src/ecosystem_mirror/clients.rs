//! Mirror of the rows of client libraries, verified against `kb/ecosystem/`: what a call of each
//! class does, and the classes whose rows repeat those of another class.

use super::*;

const NONE: &[ExecEffectKind] = &[];
const NET: &[ExecEffectKind] = &[BlockingNet];
const CLIENT: &[ExecEffectKind] = &[UnpooledClientAlloc];
const THREADS: &[ExecEffectKind] = &[BlockingSync];

/// The clients of `httpx` and of `httpx2`, whose pool an LLM client built over one uses.
pub(crate) const HTTP_CLIENTS: &[&str] = &[
    "httpx.Client",
    "httpx.Client(local transport)",
    "httpx.Client(other transport)",
    "httpx.AsyncClient",
    "httpx2.Client",
    "httpx2.Client(local transport)",
    "httpx2.Client(other transport)",
    "httpx2.AsyncClient",
];

fn when(param: &str, test: ArgCase, effects: Option<&[ExecEffectKind]>) -> ArgCase {
    ArgCase {
        param: Some(param.to_owned()),
        effects: effects.map(<[_]>::to_vec),
        ..test
    }
}

/// With `stream=True` the request is sent once the result is iterated.
fn stream() -> Vec<ArgCase> {
    let given = ArgCase {
        equals: Some(ArgLiteral::Bool(true)),
        ..ArgCase::default()
    };
    let open = ArgCase {
        passed: true,
        emits: Some(Emits::UnlessConfiguredOtherwise),
        ..ArgCase::default()
    };
    vec![
        when("stream", given, Some(NONE)),
        when("stream", open, None),
    ]
}

/// What a call does, and the calls that do it: the classes and modules they are members of, a
/// colon, and their names.
fn calls() -> Vec<(EcosystemEntry, &'static [&'static str])> {
    vec![
        // LLM APIs: more calls of openai, anthropic, google-genai
        (
            entry(NET),
            &[
                "openai.resources.chat.Completions: parse stream",
                "openai.resources.responses.Responses: parse stream retrieve cancel",
                "openai.resources.Images: generate edit create_variation",
                "openai.resources.audio.Transcriptions: create",
                "openai.resources.audio.Translations: create",
                "openai.resources.audio.Speech openai.resources.Moderations: create",
                "openai.resources.Files: create retrieve delete content list",
                "openai.resources.Models: retrieve list",
                "openai.resources.Batches: create retrieve cancel list",
            ],
        ),
        (
            async_safe(entry(NONE)),
            &[
                "openai.resources.chat.AsyncCompletions: parse stream",
                "openai.resources.responses.AsyncResponses: parse stream retrieve cancel",
                "openai.resources.AsyncImages: generate edit create_variation",
                "openai.resources.audio.AsyncTranscriptions: create",
                "openai.resources.audio.AsyncTranslations: create",
                "openai.resources.audio.AsyncSpeech: create",
                "openai.resources.AsyncModerations: create",
                "openai.resources.AsyncFiles: create retrieve delete content",
                "openai.resources.AsyncModels: retrieve",
                "openai.resources.AsyncBatches: create retrieve cancel",
            ],
        ),
        // LLM APIs: anthropic
        (
            entry(NET),
            &[
                "anthropic.resources.Messages: stream count_tokens",
                "anthropic.resources.messages.Batches: create retrieve cancel results list",
                "anthropic.resources.Models: retrieve list",
                "anthropic.resources.beta.Messages: create stream count_tokens",
            ],
        ),
        (
            async_safe(entry(NONE)),
            &[
                "anthropic.resources.AsyncMessages: stream count_tokens",
                "anthropic.resources.messages.AsyncBatches: create retrieve cancel results",
                "anthropic.resources.AsyncModels: retrieve",
                "anthropic.resources.beta.AsyncMessages: create stream count_tokens",
            ],
        ),
        // LLM APIs: google-genai
        (
            entry(NET),
            &[
                "google.genai.models.Models: count_tokens generate_images edit_image generate_videos",
                "google.genai.models.Models: get list",
                "google.genai.models.Models.generate_content_stream(): __iter__",
                "google.genai.chats.Chat.send_message_stream(): __iter__",
                "google.genai.files.Files: upload get list delete download",
                "google.genai.caches.Caches: create get list update delete",
                "google.genai.batches.Batches: create get list cancel delete",
                "google.genai.operations.Operations: get",
                "google.genai.chats.Chat: send_message",
            ],
        ),
        (
            async_safe(entry(NONE)),
            &[
                "google.genai.models.AsyncModels: count_tokens generate_images edit_image",
                "google.genai.models.AsyncModels: generate_videos get list generate_content_stream",
                "google.genai.files.AsyncFiles: upload get list delete download",
                "google.genai.caches.AsyncCaches: create get list update delete",
                "google.genai.batches.AsyncBatches: create get list cancel delete",
                "google.genai.operations.AsyncOperations: get",
                "google.genai.chats.AsyncChat: send_message send_message_stream",
            ],
        ),
        (
            returning(
                "google.genai.models.Models.generate_content_stream()",
                entry(NONE),
            ),
            &["google.genai.models.Models: generate_content_stream"],
        ),
        (
            returning("google.genai.chats.Chat", entry(NONE)),
            &["google.genai.chats.Chats: create"],
        ),
        (
            returning("google.genai.chats.AsyncChat", entry(NONE)),
            &["google.genai.chats.AsyncChats: create"],
        ),
        (
            returning("google.genai.chats.Chat.send_message_stream()", entry(NONE)),
            &["google.genai.chats.Chat: send_message_stream"],
        ),
        // LLM APIs: google-generativeai
        (
            entry(NET),
            &[
                "google.generativeai.GenerativeModel: generate_content count_tokens",
                "google.generativeai.ChatSession: send_message",
                "google.generativeai: embed_content upload_file get_file delete_file get_model",
            ],
        ),
        (
            async_safe(entry(NONE)),
            &[
                "google.generativeai.GenerativeModel: generate_content_async count_tokens_async",
                "google.generativeai.ChatSession: send_message_async",
            ],
        ),
        (
            returning("google.generativeai.ChatSession", entry(NONE)),
            &["google.generativeai.GenerativeModel: start_chat"],
        ),
        // LLM APIs: langchain-openai
        (
            conditional(NET),
            &[
                "langchain_openai.ChatOpenAI: invoke batch",
                "langchain_openai.AzureChatOpenAI: invoke batch",
                "langchain_openai.OpenAIEmbeddings: embed_documents embed_query",
                "langchain_openai.AzureOpenAIEmbeddings: embed_documents embed_query",
            ],
        ),
        (
            async_safe(entry(NONE)),
            &[
                "langchain_openai.ChatOpenAI: ainvoke abatch",
                "langchain_openai.AzureChatOpenAI: ainvoke abatch",
                "langchain_openai.OpenAIEmbeddings: aembed_documents aembed_query",
                "langchain_openai.AzureOpenAIEmbeddings: aembed_documents aembed_query",
            ],
        ),
        // LLM APIs: ollama
        (entry(CLIENT), &["ollama: Client"]),
        (
            with_cases(stream(), entry(NET)),
            &["ollama ollama.Client: chat generate pull"],
        ),
        (
            entry(NET),
            &["ollama ollama.Client: embed embeddings list show ps delete"],
        ),
        (async_safe(entry(CLIENT)), &["ollama: AsyncClient"]),
        (
            async_safe(entry(NONE)),
            &["ollama.AsyncClient: chat generate pull embed embeddings list show ps delete"],
        ),
        // LLM observability: langfuse
        (
            returning("langfuse.Langfuse", entry(NONE)),
            &["langfuse: get_client"],
        ),
        (conditional(THREADS), &["langfuse.Langfuse: flush shutdown"]),
        (conditional(NET), &["langfuse.Langfuse: get_prompt"]),
        (
            entry(NET),
            &[
                "langfuse.Langfuse: auth_check create_prompt update_prompt get_dataset",
                "langfuse.Langfuse: create_dataset create_dataset_item",
            ],
        ),
        // MCP sessions
        (
            async_safe(entry(NONE)),
            &[
                "mcp.ClientSession mcp.client.session.ClientSession: initialize list_tools call_tool",
                "mcp.ClientSession mcp.client.session.ClientSession: list_resources read_resource",
                "mcp.ClientSession mcp.client.session.ClientSession: list_prompts get_prompt",
            ],
        ),
        // MCP: fastmcp
        (
            async_safe(entry(NONE)),
            &[
                "fastmcp.Client: list_tools call_tool list_resources read_resource list_prompts",
                "fastmcp.Client: get_prompt ping",
            ],
        ),
    ]
}

/// The rows of the client libraries, and those of the classes a call's arguments tell apart: each
/// is a class of the catalog whose methods are the library's (`api`).
pub(crate) fn client_libraries() -> Vec<(Vec<String>, EcosystemEntry)> {
    let symbols = |line: &'static str| {
        let (owners, names) = line.split_once(": ").unwrap();
        let words = |text: &'static str| Vec::from_iter(text.split_whitespace());
        with_prefix_all(&words(owners), &words(names))
    };
    (calls().into_iter())
        .map(|(facts, lines)| (lines.iter().copied().flat_map(symbols).collect(), facts))
        .chain(session_makers())
        .chain([(
            s(&["redis.StrictRedis"]),
            with_cases(strict_redis(), entry(CLIENT)),
        )])
        .collect()
}

fn method_of(
    library: &str,
    class: &str,
    name: &str,
    e: EcosystemEntry,
) -> (Vec<String>, EcosystemEntry) {
    let api = Some(format!("{library}.{name}"));
    (vec![format!("{class}.{name}")], EcosystemEntry { api, ..e })
}

const SESSION: &str = "sqlalchemy.orm.Session";
const SESSION_OF_ANY_CLASS: &str = "sqlalchemy.orm.Session(any class)";

/// The makers of sessions: bound to a synchronous engine, and those whose sessions may be of any
/// class; and the registry that holds one.
fn session_makers() -> Vec<(Vec<String>, EcosystemEntry)> {
    let library = "sqlalchemy.orm.sessionmaker";
    let any = returning("sqlalchemy.orm.sessionmaker(any class)", entry(NONE));
    let held = "sqlalchemy.orm.scoped_session";
    let mut rows = vec![
        (s(&[library]), with_cases(session_classes(), any)),
        (s(&[held]), returning(held, entry(NONE))),
        (
            vec![format!("{held}.__call__")],
            returning(SESSION_OF_ANY_CLASS, entry(NONE)),
        ),
    ];
    for (class, session) in [
        ("sqlalchemy.orm.sessionmaker(engine)", SESSION),
        (
            "sqlalchemy.orm.sessionmaker(any class)",
            SESSION_OF_ANY_CLASS,
        ),
    ] {
        let made = returning(session, entry(NONE));
        rows.push(method_of(library, class, "__call__", made.clone()));
        let begun = EcosystemEntry {
            sync_lock_or_tx: true,
            ..made
        };
        rows.push(method_of(library, class, "begin", begun));
    }
    rows
}

/// A maker keeps its sessions untyped when it is given their class.
fn session_classes() -> Vec<ArgCase> {
    let given = |arg, param: &str, class: &str, test| ArgCase {
        arg: Some(arg),
        param: Some(param.to_owned()),
        return_type: Some(class.to_owned()),
        ..test
    };
    let engine = ArgCase {
        instance_of: s(&["sqlalchemy.engine.Engine", "sqlalchemy.engine.Connection"]),
        ..ArgCase::default()
    };
    let any = ArgCase {
        passed: true,
        ..ArgCase::default()
    };
    vec![
        given(1, "class_", "sqlalchemy.orm.sessionmaker", any),
        given(0, "bind", "sqlalchemy.orm.sessionmaker(engine)", engine),
    ]
}

/// The arguments of `redis.StrictRedis(...)` that tell the call gives a `redis.Redis`.
fn strict_redis() -> Vec<ArgCase> {
    let given = |arg, param: &str| ArgCase {
        arg,
        param: Some(param.to_owned()),
        passed: true,
        return_type: Some("redis.Redis".to_owned()),
        ..ArgCase::default()
    };
    let by_position = [
        (0, "host"),
        (1, "port"),
        (2, "db"),
        (3, "password"),
        (8, "connection_pool"),
    ];
    let by_name = [
        "unix_socket_path",
        "decode_responses",
        "username",
        "ssl",
        "socket_timeout",
    ];
    (by_position
        .iter()
        .map(|&(arg, param)| given(Some(arg), param)))
    .chain(by_name.iter().map(|param| given(None, param)))
    .collect()
}

/// The classes with the rows of `sqlalchemy.orm.Session`: whether heki knows that a session is no
/// `AsyncSession`, and whether the class is one of the catalog.
const SESSIONS: [(&str, bool, bool); 3] = [
    ("sqlalchemy.orm.session.Session", true, true),
    (SESSION_OF_ANY_CLASS, false, true),
    ("sqlalchemy.orm.scoped_session", false, false),
];

fn of_httpx2(name: &str) -> String {
    name.replacen("httpx.", "httpx2.", 1)
}

fn case_of_httpx2(case: &ArgCase) -> ArgCase {
    ArgCase {
        instance_of: case.instance_of.iter().map(|c| of_httpx2(c)).collect(),
        return_type: case.return_type.as_deref().map(of_httpx2),
        also: case
            .also
            .as_deref()
            .map(|also| Box::new(case_of_httpx2(also))),
        ..case.clone()
    }
}

/// The rows that repeat those of another class: `httpx2` is `httpx` under a name of its own, and
/// `SESSIONS` have the methods of a `Session`.
pub(crate) fn repeated(rows: &BTreeMap<String, EcosystemEntry>) -> Vec<EcosystemEntry> {
    let under = |prefix: &'static str| {
        (rows.iter()).filter_map(move |(symbol, row)| Some((symbol.strip_prefix(prefix)?, row)))
    };
    let httpx2 = under("httpx.").map(|(_, row)| EcosystemEntry {
        symbol: of_httpx2(&row.symbol),
        api: row.api.as_deref().map(of_httpx2),
        cases: row.cases.iter().map(case_of_httpx2).collect(),
        ..row.clone()
    });
    let sessions = SESSIONS.iter().flat_map(|&(class, synchronous, api)| {
        under("sqlalchemy.orm.Session.").map(move |(method, row)| {
            let waits = row.effects.contains(&BlockingDb) && row.emits == Emits::Always;
            EcosystemEntry {
                symbol: format!("{class}.{method}"),
                api: api.then(|| row.symbol.clone()),
                emits: match waits && !synchronous {
                    true => Emits::UnlessConfiguredOtherwise,
                    false => row.emits,
                },
                ..row.clone()
            }
        })
    });
    httpx2.chain(sessions).collect()
}
