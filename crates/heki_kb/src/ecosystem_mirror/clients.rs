//! Mirror of the rows of client libraries, verified against `kb/ecosystem/`: what a call of each
//! class does. Every effect of theirs is one the call may have.

use super::*;

const NET: &[ExecEffectKind] = &[BlockingNet];
const NET_QUERY: &[ExecEffectKind] = &[BlockingNet, DbQuery];
const DB: &[ExecEffectKind] = &[BlockingDb];
const DB_QUERY: &[ExecEffectKind] = &[BlockingDb, DbQuery];
const CLIENT: &[ExecEffectKind] = &[UnpooledClientAlloc];
const CHILD: &[ExecEffectKind] = &[BlockingSubprocess];
const FILE: &[ExecEffectKind] = &[BlockingFs];

/// The clients of `httpx` and `httpx2`, which a client of an API sends over when it is given one.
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

/// What a call does, and the calls that do it: the classes and modules they are members of, a
/// colon, and their names.
fn calls() -> Vec<(EcosystemEntry, &'static [&'static str])> {
    vec![
        (
            conditional(NET),
            &[
                "huggingface_hub.HfApi: list_repo_refs list_repo_commits get_paths_info revision_exists",
                "huggingface_hub: model_info dataset_info space_info repo_info list_repo_files",
                "huggingface_hub: file_exists repo_exists list_repo_refs list_repo_commits whoami",
                "transformers: pipeline",
                "sentence_transformers: SentenceTransformer CrossEncoder",
                "faster_whisper: WhisperModel download_model",
                "datasets: load_dataset load_dataset_builder",
                "datasets: get_dataset_config_names get_dataset_split_names",
                "clickhouse_connect.driver.client.Client: insert insert_df insert_arrow raw_insert ping",
                "elasticsearch.Elasticsearch: bulk mget msearch scroll delete_by_query",
                "elasticsearch.Elasticsearch: update_by_query reindex info ping",
                "elasticsearch.helpers: bulk",
                "elasticsearch.client.IndicesClient: create delete exists refresh get",
                "elasticsearch.client.IndicesClient: get_mapping put_mapping put_settings",
            ],
        ),
        (
            conditional(NET_QUERY),
            &[
                "clickhouse_connect.driver.client.Client: query query_df query_np query_arrow",
                "clickhouse_connect.driver.client.Client: raw_query command",
                "elasticsearch.Elasticsearch: get index create update delete exists search count",
            ],
        ),
        (
            async_safe(conditional(&[])),
            &[
                "clickhouse_connect.driver.asyncclient.AsyncClient: insert insert_df insert_arrow",
                "clickhouse_connect.driver.asyncclient.AsyncClient: raw_insert ping",
                "elasticsearch.AsyncElasticsearch: bulk mget msearch scroll delete_by_query",
                "elasticsearch.AsyncElasticsearch: update_by_query reindex info ping",
                "elasticsearch.helpers: async_bulk",
            ],
        ),
        (
            async_safe(conditional(&[DbQuery])),
            &[
                "clickhouse_connect.driver.asyncclient.AsyncClient: query query_df query_np",
                "clickhouse_connect.driver.asyncclient.AsyncClient: query_arrow raw_query command",
                "elasticsearch.AsyncElasticsearch: get index create update delete exists search",
                "elasticsearch.AsyncElasticsearch: count",
            ],
        ),
        (
            returning("clickhouse_connect.driver.client.Client", conditional(NET)),
            &["clickhouse_connect: get_client"],
        ),
        (
            returning(
                "clickhouse_connect.driver.asyncclient.AsyncClient",
                async_safe(conditional(&[])),
            ),
            &["clickhouse_connect: get_async_client"],
        ),
        (conditional(CLIENT), &["elasticsearch: Elasticsearch"]),
        (
            async_safe(conditional(CLIENT)),
            &["elasticsearch: AsyncElasticsearch"],
        ),
        (
            returning("git.Repo", conditional(CHILD)),
            &["git.Repo: clone_from clone init"],
        ),
        (
            returning("git.Remote", conditional(CHILD)),
            &["git.Repo: create_remote"],
        ),
        (
            returning("git.Remote", conditional(FILE)),
            &["git.Repo: remote"],
        ),
        (
            conditional(CHILD),
            &[
                "git.Repo: is_dirty archive blame merge_base ignored",
                "git.Remote: fetch pull push update",
            ],
        ),
    ]
}

/// The classes of transformers whose `from_pretrained` may download the files of a model.
const PRETRAINED: &[&str] = &[
    "AutoTokenizer",
    "AutoConfig",
    "AutoProcessor",
    "AutoImageProcessor",
    "AutoFeatureExtractor",
    "AutoModel",
    "AutoModelForCausalLM",
    "AutoModelForSeq2SeqLM",
    "AutoModelForSequenceClassification",
    "AutoModelForTokenClassification",
    "AutoModelForQuestionAnswering",
    "AutoModelForMaskedLM",
    "AutoModelForImageTextToText",
    "AutoModelForSpeechSeq2Seq",
    "AutoModelForDepthEstimation",
    "AutoModelForImageClassification",
    "AutoModelForObjectDetection",
    "AutoModelForMaskGeneration",
    "PreTrainedModel",
    "PreTrainedTokenizerFast",
    "PretrainedConfig",
    "GenerationConfig",
    "BertTokenizer",
    "BertModel",
    "CLIPModel",
    "CLIPProcessor",
    "WhisperProcessor",
    "WhisperForConditionalGeneration",
    "T5Tokenizer",
    "T5ForConditionalGeneration",
];

/// The rows of the client libraries.
pub(crate) fn client_libraries() -> Vec<(Vec<String>, EcosystemEntry)> {
    let symbols = |line: &'static str| {
        let (owner, names) = line.split_once(": ").unwrap();
        names.split(' ').map(move |name| format!("{owner}.{name}"))
    };
    let from_pretrained = PRETRAINED
        .iter()
        .map(|class| format!("transformers.{class}.from_pretrained"));
    (calls().into_iter())
        .map(|(facts, lines)| (lines.iter().copied().flat_map(symbols).collect(), facts))
        .chain([(from_pretrained.collect(), conditional(NET))])
        .chain(chroma("HttpClient", "server", NET, NET_QUERY))
        .chain(chroma("PersistentClient", "file", DB, DB_QUERY))
        .collect()
}

/// The client `chromadb.<maker>()` makes, its calls, and those of its collections, which are kept
/// in a `place`. Each is a class of the catalog whose methods are the library's (`api`).
fn chroma(
    maker: &str,
    place: &str,
    call: &[ExecEffectKind],
    query: &[ExecEffectKind],
) -> Vec<(Vec<String>, EcosystemEntry)> {
    let client = format!("chromadb.{maker}");
    let collection = format!("chromadb.Collection({place})");
    let method = |library: &str, class: &str, name: &str, e: EcosystemEntry| {
        let api = Some(format!("{library}.{name}"));
        (vec![format!("{class}.{name}")], EcosystemEntry { api, ..e })
    };
    let of_client = |name: &str, e| method("chromadb.api.client.Client", &client, name, e);
    let of_collection = |name: &str, e| method("chromadb.Collection", &collection, name, e);
    let mut rows = vec![(vec![client.clone()], conditional(call))];
    for name in [
        "create_collection",
        "get_collection",
        "get_or_create_collection",
    ] {
        rows.push(of_client(name, returning(&collection, conditional(call))));
    }
    for name in ["list_collections", "delete_collection"] {
        rows.push(of_client(name, conditional(call)));
    }
    if maker == "HttpClient" {
        rows.push(of_client("heartbeat", conditional(call)));
    }
    for name in ["query", "get", "peek", "count"] {
        rows.push(of_collection(name, conditional(query)));
    }
    for name in ["add", "upsert", "update", "delete"] {
        rows.push(of_collection(name, conditional(call)));
    }
    rows
}

/// The symbols of `httpx2`, whose rows are checked to be those of `httpx` under another name, each
/// effect one the call may have.
pub(crate) fn repeated_by_httpx2(kb: &EffectiveEcosystemKb) -> Vec<String> {
    let renamed = |name: &String| name.replacen("httpx.", "httpx2.", 1);
    let case = |c: &ArgCase| ArgCase {
        instance_of: c.instance_of.iter().map(renamed).collect(),
        return_type: c.return_type.as_ref().map(renamed),
        ..c.clone()
    };
    let repeats = |row: &EcosystemEntry| EcosystemEntry {
        symbol: renamed(&row.symbol),
        api: row.api.as_ref().map(renamed),
        emits: match row.effects.is_empty() {
            true => Emits::Always,
            false => Emits::UnlessConfiguredOtherwise,
        },
        cases: (row.cases.iter())
            .map(|c| ArgCase {
                also: c.also.as_deref().map(|a| Box::new(case(a))),
                ..case(c)
            })
            .collect(),
        delegates_to: Vec::new(),
        ..row.clone()
    };
    let of_httpx = kb
        .entries
        .values()
        .filter(|row| row.symbol.starts_with("httpx."));
    of_httpx
        .map(|row| {
            let expected = repeats(row);
            assert_eq!(kb.lookup(&expected.symbol), Some(&expected));
            expected.symbol
        })
        .collect()
}
