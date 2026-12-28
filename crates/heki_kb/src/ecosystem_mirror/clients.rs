//! Mirror of the rows of client libraries, verified against `kb/ecosystem/`: what a call of each
//! class does, and the classes whose rows repeat those of another class.

use super::*;

const NONE: &[ExecEffectKind] = &[];
const NET: &[ExecEffectKind] = &[BlockingNet];
const NET_QUERY: &[ExecEffectKind] = &[BlockingNet, DbQuery];
const DB: &[ExecEffectKind] = &[BlockingDb];
const DB_QUERY: &[ExecEffectKind] = &[BlockingDb, DbQuery];
const DB_CLIENT: &[ExecEffectKind] = &[BlockingDb, UnpooledClientAlloc];
const QUERY: &[ExecEffectKind] = &[DbQuery];
const CLIENT: &[ExecEffectKind] = &[UnpooledClientAlloc];
const FILE: &[ExecEffectKind] = &[BlockingFs];
const FILE_CLIENT: &[ExecEffectKind] = &[BlockingFs, UnpooledClientAlloc];
const CHILD: &[ExecEffectKind] = &[BlockingSubprocess];
const THREADS: &[ExecEffectKind] = &[BlockingSync];

/// The clients of `httpx` and of `httpx2`, whose pool an LLM client built over one uses.
pub(crate) const HTTP_CLIENTS: &[&str] = &[
    "httpx.Client",
    "httpx.Client(local transport)",
    "httpx.Client(other transport)",
    "httpx.AsyncClient",
    "httpx2.Client",
    "httpx2.Client(local transport)",
    "httpx2.AsyncClient",
    "httpx2.AsyncClient(local transport)",
];

fn is(value: ArgLiteral) -> ArgCase {
    ArgCase {
        equals: Some(value),
        ..ArgCase::default()
    }
}

fn passed() -> ArgCase {
    ArgCase {
        passed: true,
        ..ArgCase::default()
    }
}

/// One of these string literals.
fn text(literals: &[&str]) -> ArgCase {
    ArgCase {
        one_of: s(literals),
        ..ArgCase::default()
    }
}

fn instance(classes: &[&str]) -> ArgCase {
    ArgCase {
        instance_of: s(classes),
        ..ArgCase::default()
    }
}

/// A known string that is not empty.
fn string() -> ArgCase {
    ArgCase {
        nonempty: true,
        ..ArgCase::default()
    }
}

/// `test` of the argument passed by the keyword `param`.
fn by(param: &str, test: ArgCase) -> ArgCase {
    ArgCase {
        param: Some(param.to_owned()),
        ..test
    }
}

/// `test` of the argument at position `arg`, or passed by the keyword `param`.
fn at(arg: u8, param: &str, test: ArgCase) -> ArgCase {
    ArgCase {
        arg: Some(arg),
        ..by(param, test)
    }
}

fn gives(class: &str, case: ArgCase) -> ArgCase {
    ArgCase {
        return_type: Some(class.to_owned()),
        ..case
    }
}

fn does(effects: &[ExecEffectKind], case: ArgCase) -> ArgCase {
    ArgCase {
        effects: Some(effects.to_vec()),
        ..case
    }
}

/// With `local_files_only=True` the files come from the cache of the disk.
fn local_files_only() -> Vec<ArgCase> {
    let given = by("local_files_only", is(ArgLiteral::Bool(true)));
    vec![does(&[BlockingFs], given)]
}

/// `e`, whose statement is the first argument, or passed by the keyword `name`.
fn statement(name: &str, e: EcosystemEntry) -> EcosystemEntry {
    EcosystemEntry {
        params: s(&[name]),
        ..e
    }
}

/// The class `e`, which is imported under other names too.
fn also_named(names: &[&str], e: EcosystemEntry) -> EcosystemEntry {
    EcosystemEntry {
        aliases: s(names),
        ..e
    }
}

/// What a call does, and the calls that do it: the classes and modules they are members of, a
/// colon, and their names.
fn calls() -> Vec<(EcosystemEntry, &'static [&'static str])> {
    vec![
        // LLM APIs: more calls of openai, anthropic, google-genai
        (
            conditional(NET),
            &[
                "openai.resources.chat.Completions: parse",
                "openai.lib.streaming.chat.ChatCompletionStreamManager: __enter__",
                "openai.lib.streaming.responses.ResponseStreamManager: __enter__",
                "openai.resources.responses.Responses: parse retrieve cancel",
                "openai.resources.Images: generate",
                "openai.resources.audio.Speech openai.resources.Moderations: create",
                "openai.resources.Files: retrieve delete content list",
                "openai.resources.Models: retrieve list",
                "openai.resources.Batches: create retrieve cancel list",
            ],
        ),
        (
            async_safe(conditional(NONE)),
            &[
                "openai.resources.chat.AsyncCompletions: parse stream",
                "openai.resources.responses.AsyncResponses: parse retrieve cancel stream",
                "openai.resources.AsyncImages: generate",
                "openai.resources.audio.AsyncSpeech: create",
                "openai.resources.AsyncModerations: create",
                "openai.resources.AsyncFiles: retrieve delete content",
                "openai.resources.AsyncModels: retrieve",
                "openai.resources.AsyncBatches: create retrieve cancel",
            ],
        ),
        (
            returning(
                "openai.lib.streaming.chat.ChatCompletionStreamManager",
                conditional(NONE),
            ),
            &["openai.resources.chat.Completions: stream"],
        ),
        (
            returning(
                "openai.lib.streaming.responses.ResponseStreamManager",
                conditional(NONE),
            ),
            &["openai.resources.responses.Responses: stream"],
        ),
        (
            with_cases(
                vec![does(
                    NET,
                    by(
                        "image",
                        instance(&["pathlib.Path", "pathlib.PosixPath", "pathlib.WindowsPath"]),
                    ),
                )],
                conditional(NET),
            ),
            &["openai.resources.Images: edit create_variation"],
        ),
        (
            async_safe(with_cases(
                vec![does(
                    NONE,
                    by(
                        "image",
                        instance(&["pathlib.Path", "pathlib.PosixPath", "pathlib.WindowsPath"]),
                    ),
                )],
                conditional(NONE),
            )),
            &["openai.resources.AsyncImages: edit create_variation"],
        ),
        (
            with_cases(
                vec![does(
                    NET,
                    by(
                        "file",
                        instance(&["pathlib.Path", "pathlib.PosixPath", "pathlib.WindowsPath"]),
                    ),
                )],
                conditional(NET),
            ),
            &[
                "openai.resources.audio.Transcriptions: create",
                "openai.resources.audio.Translations openai.resources.Files: create",
            ],
        ),
        (
            async_safe(with_cases(
                vec![does(
                    NONE,
                    by(
                        "file",
                        instance(&["pathlib.Path", "pathlib.PosixPath", "pathlib.WindowsPath"]),
                    ),
                )],
                conditional(NONE),
            )),
            &[
                "openai.resources.audio.AsyncTranscriptions: create",
                "openai.resources.audio.AsyncTranslations: create",
                "openai.resources.AsyncFiles: create",
            ],
        ),
        // LLM APIs: anthropic
        (
            conditional(NET),
            &[
                "anthropic.resources.Messages: count_tokens",
                "anthropic.lib.streaming.MessageStreamManager: __enter__",
                "anthropic.lib.streaming.BetaMessageStreamManager: __enter__",
                "anthropic.resources.messages.Batches: create retrieve cancel results list",
                "anthropic.resources.Models: retrieve list",
                "anthropic.resources.beta.Messages: create count_tokens",
            ],
        ),
        (
            async_safe(conditional(NONE)),
            &[
                "anthropic.resources.AsyncMessages: count_tokens stream",
                "anthropic.resources.messages.AsyncBatches: create retrieve cancel results",
                "anthropic.resources.AsyncModels: retrieve",
                "anthropic.resources.beta.AsyncMessages: create count_tokens stream",
            ],
        ),
        (
            returning(
                "anthropic.lib.streaming.MessageStreamManager",
                conditional(NONE),
            ),
            &["anthropic.resources.Messages: stream"],
        ),
        (
            returning(
                "anthropic.lib.streaming.BetaMessageStreamManager",
                conditional(NONE),
            ),
            &["anthropic.resources.beta.Messages: stream"],
        ),
        // LLM APIs: google-genai
        (
            conditional(NET),
            &[
                "google.genai.models.Models: count_tokens generate_images edit_image generate_videos",
                "google.genai.models.Models: get list",
                "google.genai.models.Models.generate_content_stream(): __iter__",
                "google.genai.chats.Chat.send_message_stream(): __iter__",
                "google.genai.files.Files: get list delete download",
                "google.genai.caches.Caches: create get list update delete",
                "google.genai.batches.Batches: create get list cancel delete",
                "google.genai.operations.Operations: get",
                "google.genai.chats.Chat: send_message",
            ],
        ),
        (
            async_safe(conditional(NONE)),
            &[
                "google.genai.models.AsyncModels: count_tokens generate_images edit_image",
                "google.genai.models.AsyncModels: generate_videos get list generate_content_stream",
                "google.genai.files.AsyncFiles: get list delete download",
                "google.genai.caches.AsyncCaches: create get list update delete",
                "google.genai.batches.AsyncBatches: create get list cancel delete",
                "google.genai.operations.AsyncOperations: get",
                "google.genai.chats.AsyncChat: send_message send_message_stream",
            ],
        ),
        (
            returning(
                "google.genai.models.Models.generate_content_stream()",
                conditional(NONE),
            ),
            &["google.genai.models.Models: generate_content_stream"],
        ),
        (
            with_cases(
                vec![does(
                    NET,
                    by("file", instance(&["io.BytesIO", "io.StringIO"])),
                )],
                conditional(NET),
            ),
            &["google.genai.files.Files: upload"],
        ),
        (
            async_safe(with_cases(
                vec![does(
                    NONE,
                    by("file", instance(&["io.BytesIO", "io.StringIO"])),
                )],
                conditional(NONE),
            )),
            &["google.genai.files.AsyncFiles: upload"],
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
            returning(
                "google.genai.chats.Chat.send_message_stream()",
                conditional(NONE),
            ),
            &["google.genai.chats.Chat: send_message_stream"],
        ),
        // LLM APIs: google-generativeai
        (
            conditional(NET),
            &[
                "google.generativeai.GenerativeModel: generate_content count_tokens",
                "google.generativeai.ChatSession: send_message",
                "google.generativeai: embed_content get_file delete_file get_model",
            ],
        ),
        (
            async_safe(conditional(NONE)),
            &[
                "google.generativeai.GenerativeModel: generate_content_async count_tokens_async",
                "google.generativeai.ChatSession: send_message_async",
            ],
        ),
        (
            returning("google.generativeai.ChatSession", entry(NONE)),
            &["google.generativeai.GenerativeModel: start_chat"],
        ),
        (
            with_cases(
                vec![does(
                    NET,
                    at(0, "path", instance(&["io.BytesIO", "io.StringIO"])),
                )],
                conditional(NET),
            ),
            &["google.generativeai: upload_file"],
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
            async_safe(conditional(NONE)),
            &[
                "langchain_openai.ChatOpenAI: ainvoke abatch",
                "langchain_openai.AzureChatOpenAI: ainvoke abatch",
                "langchain_openai.OpenAIEmbeddings: aembed_documents aembed_query",
                "langchain_openai.AzureOpenAIEmbeddings: aembed_documents aembed_query",
            ],
        ),
        // LLM APIs: ollama
        (conditional(CLIENT), &["ollama: Client"]),
        (
            with_cases(
                vec![does(
                    NONE,
                    gives(
                        "ollama.Client.chat()",
                        by("stream", is(ArgLiteral::Bool(true))),
                    ),
                )],
                conditional(NET),
            ),
            &["ollama ollama.Client: chat"],
        ),
        (
            with_cases(
                vec![does(
                    NONE,
                    gives(
                        "ollama.Client.generate()",
                        by("stream", is(ArgLiteral::Bool(true))),
                    ),
                )],
                conditional(NET),
            ),
            &["ollama ollama.Client: generate"],
        ),
        (
            with_cases(
                vec![does(
                    NONE,
                    gives(
                        "ollama.Client.pull()",
                        by("stream", is(ArgLiteral::Bool(true))),
                    ),
                )],
                conditional(NET),
            ),
            &["ollama ollama.Client: pull"],
        ),
        (
            conditional(NET),
            &[
                "ollama.Client.chat() ollama.Client.generate(): __iter__",
                "ollama.Client.pull(): __iter__",
                "ollama ollama.Client: embed embeddings list show ps delete",
            ],
        ),
        (async_safe(conditional(CLIENT)), &["ollama: AsyncClient"]),
        (
            async_safe(conditional(NONE)),
            &["ollama.AsyncClient: chat generate pull embed embeddings list show ps delete"],
        ),
        // LLM observability: langfuse
        (
            returning("langfuse.Langfuse", conditional(NONE)),
            &["langfuse: get_client"],
        ),
        (conditional(THREADS), &["langfuse.Langfuse: flush shutdown"]),
        (
            conditional(NET),
            &[
                "langfuse.Langfuse: get_prompt auth_check create_prompt update_prompt get_dataset",
                "langfuse.Langfuse: create_dataset create_dataset_item",
            ],
        ),
        // MCP sessions
        (
            async_safe(conditional(NONE)),
            &[
                "mcp.ClientSession: initialize list_tools call_tool list_resources read_resource",
                "mcp.ClientSession: list_prompts get_prompt",
            ],
        ),
        // MCP: fastmcp
        (
            async_safe(conditional(NONE)),
            &[
                "fastmcp.Client: list_tools call_tool list_resources read_resource list_prompts",
                "fastmcp.Client: get_prompt ping",
            ],
        ),
        // Model hub: more calls of huggingface-hub
        (
            with_cases(
                vec![does(NONE, by("run_as_future", is(ArgLiteral::Bool(true))))],
                conditional(NET),
            ),
            &[
                "huggingface_hub.HfApi: create_commit",
                "huggingface_hub: upload_folder create_commit",
            ],
        ),
        (
            conditional(NET),
            &[
                "huggingface_hub.HfApi: create_branch delete_branch create_tag delete_tag",
                "huggingface_hub.HfApi: list_repo_refs list_repo_commits get_paths_info",
                "huggingface_hub.HfApi: delete_folder move_repo revision_exists super_squash_history",
                "huggingface_hub.HfApi: create_pull_request create_discussion",
                "huggingface_hub: model_info dataset_info space_info repo_info list_repo_files",
                "huggingface_hub: create_repo delete_repo delete_file file_exists repo_exists",
                "huggingface_hub: create_branch create_tag list_repo_refs list_repo_commits whoami",
                "huggingface_hub.InferenceClient: text_to_speech text_to_image text_classification",
                "huggingface_hub.InferenceClient: token_classification zero_shot_classification",
                "huggingface_hub.InferenceClient: sentence_similarity summarization translation",
                "huggingface_hub.InferenceClient: question_answering fill_mask",
            ],
        ),
        (
            with_cases(
                vec![
                    does(NONE, by("run_as_future", is(ArgLiteral::Bool(true)))),
                    does(
                        NET,
                        by(
                            "path_or_fileobj",
                            instance(&["io.BytesIO", "io.StringIO", "builtins.bytes"]),
                        ),
                    ),
                ],
                conditional(NET),
            ),
            &["huggingface_hub: upload_file"],
        ),
        (
            with_cases(
                vec![
                    does(
                        NET,
                        at(
                            0,
                            "audio",
                            ArgCase {
                                prefix: s(&["http://", "https://"]),
                                ..ArgCase::default()
                            },
                        ),
                    ),
                    does(NET, at(0, "audio", string())),
                    does(
                        NET,
                        at(
                            0,
                            "audio",
                            instance(&["pathlib.Path", "pathlib.PosixPath", "pathlib.WindowsPath"]),
                        ),
                    ),
                ],
                conditional(NET),
            ),
            &["huggingface_hub.InferenceClient: automatic_speech_recognition"],
        ),
        (
            with_cases(
                vec![
                    does(
                        NET,
                        at(
                            0,
                            "image",
                            ArgCase {
                                prefix: s(&["http://", "https://"]),
                                ..ArgCase::default()
                            },
                        ),
                    ),
                    does(NET, at(0, "image", string())),
                    does(
                        NET,
                        at(
                            0,
                            "image",
                            instance(&["pathlib.Path", "pathlib.PosixPath", "pathlib.WindowsPath"]),
                        ),
                    ),
                ],
                conditional(NET),
            ),
            &[
                "huggingface_hub.InferenceClient: image_to_image image_to_text image_classification",
                "huggingface_hub.InferenceClient: object_detection",
            ],
        ),
        (
            async_safe(with_cases(
                vec![
                    does(
                        NONE,
                        at(
                            0,
                            "audio",
                            ArgCase {
                                prefix: s(&["http://", "https://"]),
                                ..ArgCase::default()
                            },
                        ),
                    ),
                    does(NONE, at(0, "audio", string())),
                    does(
                        NONE,
                        at(
                            0,
                            "audio",
                            instance(&["pathlib.Path", "pathlib.PosixPath", "pathlib.WindowsPath"]),
                        ),
                    ),
                ],
                conditional(NONE),
            )),
            &["huggingface_hub.AsyncInferenceClient: automatic_speech_recognition"],
        ),
        (
            async_safe(conditional(NONE)),
            &[
                "huggingface_hub.AsyncInferenceClient: text_to_speech text_to_image",
                "huggingface_hub.AsyncInferenceClient: text_classification token_classification",
                "huggingface_hub.AsyncInferenceClient: zero_shot_classification sentence_similarity",
                "huggingface_hub.AsyncInferenceClient: summarization translation question_answering",
                "huggingface_hub.AsyncInferenceClient: fill_mask",
            ],
        ),
        (
            async_safe(with_cases(
                vec![
                    does(
                        NONE,
                        at(
                            0,
                            "image",
                            ArgCase {
                                prefix: s(&["http://", "https://"]),
                                ..ArgCase::default()
                            },
                        ),
                    ),
                    does(NONE, at(0, "image", string())),
                    does(
                        NONE,
                        at(
                            0,
                            "image",
                            instance(&["pathlib.Path", "pathlib.PosixPath", "pathlib.WindowsPath"]),
                        ),
                    ),
                ],
                conditional(NONE),
            )),
            &[
                "huggingface_hub.AsyncInferenceClient: image_to_image image_to_text",
                "huggingface_hub.AsyncInferenceClient: image_classification object_detection",
            ],
        ),
        // Model hub: transformers
        (
            with_cases(local_files_only(), conditional(NET)),
            &[
                "transformers.AutoTokenizer transformers.AutoConfig: from_pretrained",
                "transformers.AutoProcessor transformers.AutoImageProcessor: from_pretrained",
                "transformers.AutoFeatureExtractor transformers.AutoModel: from_pretrained",
                "transformers.AutoModelForCausalLM: from_pretrained",
                "transformers.AutoModelForSeq2SeqLM: from_pretrained",
                "transformers.AutoModelForSequenceClassification: from_pretrained",
                "transformers.AutoModelForTokenClassification: from_pretrained",
                "transformers.AutoModelForQuestionAnswering: from_pretrained",
                "transformers.AutoModelForMaskedLM: from_pretrained",
                "transformers.AutoModelForImageTextToText: from_pretrained",
                "transformers.AutoModelForSpeechSeq2Seq: from_pretrained",
                "transformers.AutoModelForDepthEstimation: from_pretrained",
                "transformers.AutoModelForImageClassification: from_pretrained",
                "transformers.AutoModelForObjectDetection: from_pretrained",
                "transformers.AutoModelForMaskGeneration: from_pretrained",
                "transformers.PreTrainedModel: from_pretrained",
                "transformers.PreTrainedTokenizerFast: from_pretrained",
                "transformers.PretrainedConfig transformers.GenerationConfig: from_pretrained",
                "transformers.BertTokenizer transformers.BertModel: from_pretrained",
                "transformers.CLIPModel transformers.CLIPProcessor: from_pretrained",
                "transformers.WhisperProcessor: from_pretrained",
                "transformers.WhisperForConditionalGeneration: from_pretrained",
                "transformers.T5Tokenizer: from_pretrained",
                "transformers.T5ForConditionalGeneration: from_pretrained",
            ],
        ),
        (conditional(NET), &["transformers: pipeline"]),
        // Model hub: sentence-transformers, peft, diffusers, faster-whisper
        (
            with_cases(local_files_only(), conditional(NET)),
            &["sentence_transformers: SentenceTransformer CrossEncoder"],
        ),
        // Model hub: peft
        (
            conditional(NET),
            &[
                "peft.PeftModel peft.PeftConfig peft.LoraConfig: from_pretrained",
                "peft.AutoPeftModel peft.AutoPeftModelForCausalLM: from_pretrained",
            ],
        ),
        // Model hub: diffusers
        (
            with_cases(local_files_only(), conditional(NET)),
            &[
                "diffusers.DiffusionPipeline: from_pretrained",
                "diffusers.StableDiffusionPipeline: from_pretrained",
                "diffusers.StableDiffusionXLPipeline diffusers.FluxPipeline: from_pretrained",
                "diffusers.AutoPipelineForText2Image: from_pretrained",
                "diffusers.AutoPipelineForImage2Image: from_pretrained",
                "diffusers.AutoPipelineForInpainting diffusers.AutoencoderKL: from_pretrained",
                "diffusers.ControlNetModel: from_pretrained",
            ],
        ),
        (
            with_cases(
                vec![
                    does(
                        NET,
                        at(
                            0,
                            "image",
                            ArgCase {
                                prefix: s(&["http://", "https://"]),
                                ..ArgCase::default()
                            },
                        ),
                    ),
                    does(FILE, at(0, "image", string())),
                    does(
                        FILE,
                        at(
                            0,
                            "image",
                            instance(&["pathlib.Path", "pathlib.PosixPath", "pathlib.WindowsPath"]),
                        ),
                    ),
                ],
                conditional(NET),
            ),
            &["diffusers.utils: load_image"],
        ),
        // Model hub: faster-whisper
        (
            with_cases(local_files_only(), conditional(NET)),
            &["faster_whisper: WhisperModel download_model"],
        ),
        // Model hub: datasets, nltk
        (
            conditional(NET),
            &[
                "datasets: load_dataset load_dataset_builder get_dataset_config_names",
                "datasets: get_dataset_split_names",
            ],
        ),
        // Model hub: nltk
        (conditional(NET), &["nltk: download"]),
        // Google Cloud: storage
        (conditional(CLIENT), &["google.cloud.storage: Client"]),
        (
            returning("google.cloud.storage.Bucket", entry(NONE)),
            &["google.cloud.storage.Client: bucket"],
        ),
        (
            returning("google.cloud.storage.Bucket", conditional(NET)),
            &["google.cloud.storage.Client: get_bucket create_bucket lookup_bucket"],
        ),
        (
            returning(
                "google.api_core.page_iterator.HTTPIterator",
                conditional(NONE),
            ),
            &[
                "google.cloud.storage.Client: list_blobs list_buckets",
                "google.cloud.storage.Bucket: list_blobs",
            ],
        ),
        (
            returning("google.cloud.storage.Blob", entry(NONE)),
            &["google.cloud.storage.Bucket: blob"],
        ),
        (
            returning("google.cloud.storage.Blob", conditional(NET)),
            &["google.cloud.storage.Bucket: get_blob copy_blob"],
        ),
        (
            conditional(NET),
            &[
                "google.cloud.storage.Bucket: create exists reload patch delete delete_blob",
                "google.cloud.storage.Bucket: delete_blobs",
                "google.cloud.storage.Blob: upload_from_filename upload_from_string upload_from_file",
                "google.cloud.storage.Blob: download_as_bytes download_as_text download_as_string",
                "google.cloud.storage.Blob: download_to_filename download_to_file rewrite exists",
                "google.cloud.storage.Blob: delete reload patch compose make_public",
                "google.api_core.page_iterator.HTTPIterator: __iter__",
                "google.cloud.storage.acl.BucketACL: __iter__",
                "google.cloud.storage.acl.DefaultObjectACL: __iter__",
                "google.cloud.storage.acl.ObjectACL: __iter__",
            ],
        ),
        // Google Cloud: bigquery
        (conditional(CLIENT), &["google.cloud.bigquery: Client"]),
        (
            returning("google.cloud.bigquery.QueryJob", conditional(NET_QUERY)),
            &["google.cloud.bigquery.Client: query"],
        ),
        (
            conditional(NET_QUERY),
            &["google.cloud.bigquery.Client: query_and_wait"],
        ),
        (
            returning("google.cloud.bigquery.LoadJob", conditional(NET)),
            &[
                "google.cloud.bigquery.Client: load_table_from_uri load_table_from_file",
                "google.cloud.bigquery.Client: load_table_from_json load_table_from_dataframe",
            ],
        ),
        (
            conditional(NET),
            &[
                "google.cloud.bigquery.Client: get_table create_table delete_table update_table",
                "google.cloud.bigquery.Client: get_dataset create_dataset delete_dataset insert_rows",
                "google.cloud.bigquery.Client: insert_rows_json get_job",
                "google.cloud.bigquery.QueryJob: result",
                "google.cloud.bigquery.LoadJob: result",
            ],
        ),
        (
            returning(
                "google.api_core.page_iterator.HTTPIterator(bigquery)",
                conditional(NONE),
            ),
            &["google.cloud.bigquery.Client: list_tables list_datasets list_jobs"],
        ),
        (
            returning(
                "google.api_core.page_iterator.HTTPIterator(bigquery)",
                conditional(NET),
            ),
            &["google.cloud.bigquery.Client: list_rows"],
        ),
        // Google Cloud: firestore
        (conditional(CLIENT), &["google.cloud.firestore: Client"]),
        (
            returning("google.cloud.firestore.CollectionReference", entry(NONE)),
            &[
                "google.cloud.firestore.Client: collection",
                "google.cloud.firestore.DocumentReference: collection",
            ],
        ),
        (
            returning("google.cloud.firestore.Query", entry(NONE)),
            &[
                "google.cloud.firestore.Client: collection_group",
                "google.cloud.firestore.CollectionReference: where order_by limit offset select",
                "google.cloud.firestore.CollectionReference: start_at start_after end_at end_before",
                "google.cloud.firestore.Query: where order_by limit offset select start_at",
                "google.cloud.firestore.Query: start_after end_at end_before",
            ],
        ),
        (
            returning("google.cloud.firestore.DocumentReference", entry(NONE)),
            &[
                "google.cloud.firestore.Client: document",
                "google.cloud.firestore.CollectionReference: document",
            ],
        ),
        (
            returning("google.cloud.firestore.WriteBatch", conditional(NONE)),
            &["google.cloud.firestore.Client: batch"],
        ),
        (
            conditional(NET_QUERY),
            &[
                "google.cloud.firestore.DocumentReference: get set update create delete",
                "google.cloud.firestore.CollectionReference: add get",
                "google.cloud.firestore.Query: get",
                "google.cloud.firestore_v1.stream_generator.StreamGenerator: __iter__",
            ],
        ),
        (
            conditional(NET),
            &["google.cloud.firestore.WriteBatch: commit"],
        ),
        (
            returning(
                "google.cloud.firestore_v1.stream_generator.StreamGenerator",
                conditional(NONE),
            ),
            &[
                "google.cloud.firestore.CollectionReference: stream",
                "google.cloud.firestore.Query: stream",
            ],
        ),
        (
            async_safe(conditional(CLIENT)),
            &["google.cloud.firestore: AsyncClient"],
        ),
        (
            returning(
                "google.cloud.firestore.AsyncCollectionReference",
                entry(NONE),
            ),
            &[
                "google.cloud.firestore.AsyncClient: collection",
                "google.cloud.firestore.AsyncDocumentReference: collection",
            ],
        ),
        (
            returning("google.cloud.firestore.AsyncQuery", entry(NONE)),
            &[
                "google.cloud.firestore.AsyncClient: collection_group",
                "google.cloud.firestore.AsyncCollectionReference: where order_by limit offset select",
                "google.cloud.firestore.AsyncCollectionReference: start_at start_after end_at",
                "google.cloud.firestore.AsyncCollectionReference: end_before",
                "google.cloud.firestore.AsyncQuery: where order_by limit offset select start_at",
                "google.cloud.firestore.AsyncQuery: start_after end_at end_before",
            ],
        ),
        (
            returning("google.cloud.firestore.AsyncDocumentReference", entry(NONE)),
            &[
                "google.cloud.firestore.AsyncClient: document",
                "google.cloud.firestore.AsyncCollectionReference: document",
            ],
        ),
        (
            returning("google.cloud.firestore.AsyncWriteBatch", conditional(NONE)),
            &["google.cloud.firestore.AsyncClient: batch"],
        ),
        (
            async_safe(conditional(QUERY)),
            &[
                "google.cloud.firestore.AsyncDocumentReference: get set update create delete",
                "google.cloud.firestore.AsyncCollectionReference: add get",
                "google.cloud.firestore.AsyncQuery: get",
            ],
        ),
        (
            async_safe(conditional(NONE)),
            &["google.cloud.firestore.AsyncWriteBatch: commit"],
        ),
        // Google Cloud: secret-manager, pubsub
        (
            conditional(CLIENT),
            &["google.cloud.secretmanager: SecretManagerServiceClient"],
        ),
        (
            conditional(NET),
            &[
                "google.cloud.secretmanager.SecretManagerServiceClient: access_secret_version",
                "google.cloud.secretmanager.SecretManagerServiceClient: get_secret create_secret",
                "google.cloud.secretmanager.SecretManagerServiceClient: add_secret_version",
                "google.cloud.secretmanager.SecretManagerServiceClient: delete_secret list_secrets",
            ],
        ),
        (
            async_safe(conditional(CLIENT)),
            &["google.cloud.secretmanager: SecretManagerServiceAsyncClient"],
        ),
        (
            async_safe(conditional(NONE)),
            &[
                "google.cloud.secretmanager.SecretManagerServiceAsyncClient: access_secret_version",
                "google.cloud.secretmanager.SecretManagerServiceAsyncClient: get_secret",
                "google.cloud.secretmanager.SecretManagerServiceAsyncClient: create_secret",
                "google.cloud.secretmanager.SecretManagerServiceAsyncClient: add_secret_version",
                "google.cloud.secretmanager.SecretManagerServiceAsyncClient: delete_secret",
                "google.cloud.secretmanager.SecretManagerServiceAsyncClient: list_secrets",
            ],
        ),
        // Google Cloud: pubsub
        (
            conditional(CLIENT),
            &["google.cloud.pubsub_v1: PublisherClient SubscriberClient"],
        ),
        (
            conditional(NET),
            &[
                "google.cloud.pubsub_v1.PublisherClient: create_topic delete_topic get_topic",
                "google.cloud.pubsub_v1.SubscriberClient: pull acknowledge modify_ack_deadline",
                "google.cloud.pubsub_v1.SubscriberClient: create_subscription delete_subscription",
                "google.cloud.pubsub_v1.SubscriberClient: get_subscription",
            ],
        ),
        // RPC: grpc
        (
            conditional(CLIENT),
            &["grpc grpc.aio: insecure_channel secure_channel"],
        ),
        // AWS: more of boto3 and botocore
        (
            returning("botocore.session.Session", conditional(NONE)),
            &["botocore.session: get_session"],
        ),
        (
            conditional(CLIENT),
            &["botocore.session.Session: create_client"],
        ),
        (
            returning("botocore.paginate.Paginator", conditional(NONE)),
            &["boto3.client: get_paginator"],
        ),
        (
            returning("botocore.paginate.PageIterator", conditional(NONE)),
            &["botocore.paginate.Paginator: paginate"],
        ),
        (
            conditional(NET),
            &[
                "botocore.paginate.PageIterator: __iter__ build_full_result",
                "botocore.waiter.Waiter: wait",
                "boto3.client: head_bucket create_bucket delete_bucket upload_part_copy",
                "boto3.client: abort_multipart_upload list_object_versions get_object_tagging",
                "boto3.client: put_object_tagging get_bucket_location create_queue get_queue_url",
                "boto3.client: get_queue_attributes change_message_visibility purge_queue",
                "boto3.client: create_topic subscribe publish_batch invoke_model",
                "boto3.client: invoke_model_with_response_stream converse converse_stream retrieve",
                "boto3.client: retrieve_and_generate invoke_agent create_secret put_secret_value",
                "boto3.client: update_secret describe_secret delete_secret put_parameter",
                "boto3.client: delete_parameter send_command send_raw_email send_templated_email",
                "boto3.client: put_log_events get_log_events filter_log_events start_query",
                "boto3.client: create_log_stream create_log_group describe_log_streams",
                "boto3.client: put_metric_data get_metric_data get_metric_statistics start_execution",
                "boto3.client: describe_execution send_task_success send_task_failure",
                "boto3.client: start_query_execution get_query_execution get_query_results run_task",
                "boto3.client: describe_tasks stop_task describe_services update_service",
                "boto3.client: register_task_definition describe_instances run_instances",
                "boto3.client: start_instances stop_instances terminate_instances get_function",
                "boto3.client: list_functions update_function_code submit_job create_table",
                "boto3.client: describe_table delete_table execute_statement initiate_auth sign_up",
                "boto3.client: admin_get_user admin_create_user analyze_document",
                "boto3.client: detect_document_text start_document_text_detection",
                "boto3.client: get_document_text_detection detect_labels detect_text",
                "boto3.client: detect_sentiment synthesize_speech start_transcription_job",
                "boto3.client: get_transcription_job generate_data_key sign invoke_endpoint",
                "boto3.client: describe_stacks create_schedule delete_schedule",
            ],
        ),
        (
            returning("botocore.waiter.Waiter", conditional(NONE)),
            &["boto3.client: get_waiter"],
        ),
        // Sockets: websockets (threads)
        (
            returning("websockets.sync.client.ClientConnection", conditional(NET)),
            &["websockets.sync.client: connect"],
        ),
        (
            with_cases(
                vec![does(NONE, at(0, "timeout", is(ArgLiteral::Int(0))))],
                conditional(NET),
            ),
            &["websockets.sync.client.ClientConnection: recv"],
        ),
        (
            conditional(NET),
            &[
                "websockets.sync.client.ClientConnection: send __iter__",
                "websockets.sync.server.Server: serve_forever",
            ],
        ),
        (
            returning("websockets.sync.server.Server", conditional(NONE)),
            &["websockets.sync.server: serve"],
        ),
        // WebSockets: websocket-client
        (
            returning("websocket.WebSocket", conditional(NET)),
            &["websocket: create_connection"],
        ),
        (
            conditional(NET),
            &[
                "websocket.WebSocket: connect recv recv_data send send_binary ping",
                "websocket.WebSocketApp: run_forever",
            ],
        ),
        // DNS: dnspython
        (
            conditional(NET),
            &["dns.resolver dns.resolver.Resolver: resolve resolve_address query"],
        ),
        (
            async_safe(conditional(NONE)),
            &["dns.asyncresolver dns.asyncresolver.Resolver: resolve resolve_address"],
        ),
        // Feeds: feedparser
        (
            with_cases(
                vec![
                    does(
                        NET,
                        at(
                            0,
                            "url_file_stream_or_string",
                            ArgCase {
                                prefix: s(&["http://", "https://", "ftp://", "feed:"]),
                                ..ArgCase::default()
                            },
                        ),
                    ),
                    does(FILE, at(0, "url_file_stream_or_string", string())),
                    does(
                        FILE,
                        at(
                            0,
                            "url_file_stream_or_string",
                            instance(&["pathlib.Path", "pathlib.PosixPath", "pathlib.WindowsPath"]),
                        ),
                    ),
                    does(
                        NONE,
                        at(
                            0,
                            "url_file_stream_or_string",
                            instance(&["io.BytesIO", "io.StringIO"]),
                        ),
                    ),
                ],
                conditional(NET),
            ),
            &["feedparser: parse"],
        ),
        // Child processes: gitpython
        (
            returning("git.Repo", conditional(CHILD)),
            &["git.Repo: clone_from clone init"],
        ),
        (
            conditional(CHILD),
            &[
                "git.Repo: is_dirty blame archive merge_base ignored",
                "git.Remote: fetch pull push update",
            ],
        ),
        (
            returning("git.Remote", conditional(NONE)),
            &["git.Repo: remote"],
        ),
        (
            returning("git.Remote", conditional(CHILD)),
            &["git.Repo: create_remote"],
        ),
        // Web APIs: pygithub
        (conditional(CLIENT), &["github: Github"]),
        (
            with_cases(
                vec![does(NONE, at(1, "lazy", is(ArgLiteral::Bool(true))))],
                returning("github.Repository.Repository", conditional(NET)),
            ),
            &["github.Github: get_repo"],
        ),
        (
            conditional(NET),
            &[
                "github.Github: get_organization",
                "github.Repository.Repository: get_contents create_file update_file delete_file",
                "github.Repository.Repository: get_branch get_readme create_git_ref",
                "github.Repository.Repository: create_git_release",
                "github.Issue.Issue: create_comment edit add_to_labels",
                "github.PullRequest.PullRequest: create_issue_comment create_review merge edit",
                "github.PaginatedList.PaginatedList: __iter__",
            ],
        ),
        (
            returning("github.PaginatedList.PaginatedList", conditional(NONE)),
            &[
                "github.Github: search_repositories search_issues search_code",
                "github.Repository.Repository: get_issues get_pulls get_commits get_branches",
                "github.Repository.Repository: get_releases",
                "github.Issue.Issue: get_comments",
                "github.PullRequest.PullRequest: get_files get_commits",
            ],
        ),
        (
            returning("github.Issue.Issue", conditional(NET)),
            &["github.Repository.Repository: get_issue create_issue"],
        ),
        (
            returning("github.PullRequest.PullRequest", conditional(NET)),
            &["github.Repository.Repository: get_pull create_pull"],
        ),
        // Web APIs: slack-sdk
        (
            also_named(
                &["slack_sdk.web.WebClient", "slack_sdk.web.client.WebClient"],
                entry(NONE),
            ),
            &["slack_sdk: WebClient"],
        ),
        (
            conditional(NET),
            &[
                "slack_sdk.WebClient: chat_postMessage chat_postEphemeral chat_update chat_delete",
                "slack_sdk.WebClient: conversations_list conversations_history conversations_replies",
                "slack_sdk.WebClient: conversations_info conversations_members conversations_open",
                "slack_sdk.WebClient: conversations_join users_info users_list users_lookupByEmail",
                "slack_sdk.WebClient: files_info reactions_add reactions_remove views_open",
                "slack_sdk.WebClient: views_publish views_update auth_test",
                "slack_sdk.WebhookClient: send send_dict",
            ],
        ),
        (
            with_cases(
                vec![
                    does(NET, by("content", passed())),
                    does(
                        NET,
                        by(
                            "file",
                            instance(&["io.BytesIO", "io.StringIO", "builtins.bytes"]),
                        ),
                    ),
                ],
                conditional(NET),
            ),
            &["slack_sdk.WebClient: files_upload_v2"],
        ),
        (
            with_cases(vec![does(NET, by("files", passed()))], conditional(NET)),
            &["slack_sdk.WebClient: api_call"],
        ),
        (
            async_safe(conditional(NONE)),
            &[
                "slack_sdk.web.async_client.AsyncWebClient: chat_postMessage chat_postEphemeral",
                "slack_sdk.web.async_client.AsyncWebClient: chat_update chat_delete",
                "slack_sdk.web.async_client.AsyncWebClient: conversations_list conversations_history",
                "slack_sdk.web.async_client.AsyncWebClient: conversations_replies conversations_info",
                "slack_sdk.web.async_client.AsyncWebClient: conversations_members conversations_open",
                "slack_sdk.web.async_client.AsyncWebClient: conversations_join users_info users_list",
                "slack_sdk.web.async_client.AsyncWebClient: users_lookupByEmail files_info",
                "slack_sdk.web.async_client.AsyncWebClient: reactions_add reactions_remove",
                "slack_sdk.web.async_client.AsyncWebClient: views_open views_publish views_update",
                "slack_sdk.web.async_client.AsyncWebClient: auth_test",
                "slack_sdk.webhook.async_client.AsyncWebhookClient: send send_dict",
            ],
        ),
        (
            async_safe(with_cases(
                vec![
                    does(NONE, by("content", passed())),
                    does(
                        NONE,
                        by(
                            "file",
                            instance(&["io.BytesIO", "io.StringIO", "builtins.bytes"]),
                        ),
                    ),
                ],
                conditional(NONE),
            )),
            &["slack_sdk.web.async_client.AsyncWebClient: files_upload_v2"],
        ),
        (
            async_safe(with_cases(
                vec![does(NONE, by("files", passed()))],
                conditional(NONE),
            )),
            &["slack_sdk.web.async_client.AsyncWebClient: api_call"],
        ),
        (
            also_named(
                &[
                    "slack_sdk.webhook.WebhookClient",
                    "slack_sdk.webhook.client.WebhookClient",
                ],
                entry(NONE),
            ),
            &["slack_sdk: WebhookClient"],
        ),
        // Web APIs: gspread
        (
            returning("gspread.Client", conditional(CLIENT)),
            &["gspread: authorize service_account_from_dict"],
        ),
        (
            returning("gspread.Client", conditional(FILE_CLIENT)),
            &["gspread: service_account oauth"],
        ),
        (
            returning("gspread.Spreadsheet", conditional(NET)),
            &["gspread.Client: open open_by_key open_by_url create"],
        ),
        (
            returning("gspread.Worksheet", conditional(NET)),
            &["gspread.Spreadsheet: worksheet get_worksheet add_worksheet"],
        ),
        (
            conditional(NET),
            &[
                "gspread.Spreadsheet: worksheets values_get values_update values_append batch_update",
                "gspread.Spreadsheet: share",
                "gspread.Worksheet: get get_all_values get_all_records get_values row_values",
                "gspread.Worksheet: col_values cell acell find update update_cell update_acell",
                "gspread.Worksheet: batch_get batch_update append_row append_rows insert_row",
                "gspread.Worksheet: delete_rows clear format",
            ],
        ),
        // DB: snowflake-connector, databricks-sql, mysql-connector
        (
            with_cases(
                vec![
                    does(DB_CLIENT, by("connections_file_path", passed())),
                    does(DB_CLIENT, by("private_key_file", passed())),
                ],
                returning(
                    "snowflake.connector.SnowflakeConnection",
                    conditional(DB_CLIENT),
                ),
            ),
            &["snowflake.connector: connect"],
        ),
        (
            returning("snowflake.connector.cursor.SnowflakeCursor", entry(NONE)),
            &["snowflake.connector.SnowflakeConnection: cursor"],
        ),
        (
            conditional(DB),
            &["snowflake.connector.SnowflakeConnection: commit rollback"],
        ),
        (
            statement("command", conditional(DB_QUERY)),
            &["snowflake.connector.cursor.SnowflakeCursor: execute executemany"],
        ),
        // DB: databricks-sql-connector
        (
            returning("databricks.sql.client.Connection", conditional(DB_CLIENT)),
            &["databricks.sql: connect"],
        ),
        (
            returning("databricks.sql.client.Cursor", entry(NONE)),
            &["databricks.sql.client.Connection: cursor"],
        ),
        (
            statement("operation", conditional(DB_QUERY)),
            &["databricks.sql.client.Cursor: execute executemany"],
        ),
        // DB: mysql-connector-python
        (
            with_cases(
                vec![
                    does(DB, by("option_files", passed())),
                    does(DB, by("read_default_file", passed())),
                    does(DB, by("pool_name", passed())),
                    does(DB, by("pool_size", passed())),
                    does(DB, by("pool_reset_session", passed())),
                ],
                returning(
                    "mysql.connector.connection.MySQLConnection",
                    conditional(DB_CLIENT),
                ),
            ),
            &["mysql.connector: connect"],
        ),
        (
            returning("mysql.connector.cursor.MySQLCursor", conditional(DB)),
            &["mysql.connector.connection.MySQLConnection: cursor"],
        ),
        (
            conditional(DB),
            &["mysql.connector.connection.MySQLConnection: commit rollback"],
        ),
        (
            statement("operation", conditional(DB_QUERY)),
            &["mysql.connector.cursor.MySQLCursor: execute executemany"],
        ),
        (
            conditional(DB_QUERY),
            &["mysql.connector.cursor.MySQLCursor: callproc"],
        ),
        (
            async_safe(with_cases(
                vec![
                    does(NONE, by("option_files", passed())),
                    does(NONE, by("read_default_file", passed())),
                    does(NONE, by("pool_name", passed())),
                    does(NONE, by("pool_size", passed())),
                    does(NONE, by("pool_reset_session", passed())),
                ],
                conditional(CLIENT),
            )),
            &["mysql.connector.aio: connect"],
        ),
        // DB: clickhouse-connect
        (
            with_cases(
                vec![
                    does(
                        NONE,
                        gives(
                            "clickhouse_connect.driver._chdbclient.ChdbClient",
                            by("interface", text(&["chdb"])),
                        ),
                    ),
                    does(
                        NONE,
                        gives(
                            "clickhouse_connect.driver._chdbclient.ChdbClient",
                            by(
                                "dsn",
                                ArgCase {
                                    prefix: s(&["chdb:"]),
                                    ..ArgCase::default()
                                },
                            ),
                        ),
                    ),
                ],
                returning("clickhouse_connect.driver.client.Client", conditional(NET)),
            ),
            &["clickhouse_connect: get_client"],
        ),
        (
            conditional(NET_QUERY),
            &[
                "clickhouse_connect.driver.client.Client: query query_df query_np query_arrow",
                "clickhouse_connect.driver.client.Client: raw_query command",
            ],
        ),
        (
            conditional(NET),
            &[
                "clickhouse_connect.driver.client.Client: insert insert_df insert_arrow raw_insert",
                "clickhouse_connect.driver.client.Client: ping",
            ],
        ),
        (
            conditional(DB_QUERY),
            &["clickhouse_connect.driver._chdbclient.ChdbClient: query command"],
        ),
        (
            async_safe(returning(
                "clickhouse_connect.driver.asyncclient.AsyncClient",
                conditional(NONE),
            )),
            &["clickhouse_connect: get_async_client"],
        ),
        (
            async_safe(conditional(QUERY)),
            &[
                "clickhouse_connect.driver.asyncclient.AsyncClient: query query_df query_np",
                "clickhouse_connect.driver.asyncclient.AsyncClient: query_arrow raw_query command",
            ],
        ),
        (
            async_safe(conditional(NONE)),
            &[
                "clickhouse_connect.driver.asyncclient.AsyncClient: insert insert_df insert_arrow",
                "clickhouse_connect.driver.asyncclient.AsyncClient: raw_insert ping",
            ],
        ),
        // Search: elasticsearch
        (conditional(CLIENT), &["elasticsearch: Elasticsearch"]),
        (
            conditional(NET_QUERY),
            &["elasticsearch.Elasticsearch: get index create update delete exists search count"],
        ),
        (
            conditional(NET),
            &[
                "elasticsearch.Elasticsearch: bulk mget msearch scroll delete_by_query",
                "elasticsearch.Elasticsearch: update_by_query reindex info ping",
                "elasticsearch.helpers: bulk",
                "elasticsearch.client.IndicesClient: create delete exists refresh get get_mapping",
                "elasticsearch.client.IndicesClient: put_mapping put_settings",
            ],
        ),
        (
            async_safe(conditional(CLIENT)),
            &["elasticsearch: AsyncElasticsearch"],
        ),
        (
            async_safe(conditional(QUERY)),
            &[
                "elasticsearch.AsyncElasticsearch: get index create update delete exists search",
                "elasticsearch.AsyncElasticsearch: count",
            ],
        ),
        (
            async_safe(conditional(NONE)),
            &[
                "elasticsearch.AsyncElasticsearch: bulk mget msearch scroll delete_by_query",
                "elasticsearch.AsyncElasticsearch: update_by_query reindex info ping",
                "elasticsearch.helpers: async_bulk",
            ],
        ),
        // Search: opensearch-py
        (conditional(CLIENT), &["opensearchpy: OpenSearch"]),
        (
            conditional(NET_QUERY),
            &["opensearchpy.OpenSearch: get index create update delete exists search count"],
        ),
        (
            conditional(NET),
            &[
                "opensearchpy.OpenSearch: bulk mget msearch scroll delete_by_query update_by_query",
                "opensearchpy.OpenSearch: reindex info ping",
                "opensearchpy.helpers: bulk",
            ],
        ),
        (
            async_safe(conditional(CLIENT)),
            &["opensearchpy: AsyncOpenSearch"],
        ),
        (
            async_safe(conditional(QUERY)),
            &["opensearchpy.AsyncOpenSearch: get index create update delete exists search count"],
        ),
        (
            async_safe(conditional(NONE)),
            &[
                "opensearchpy.AsyncOpenSearch: bulk mget msearch scroll delete_by_query",
                "opensearchpy.AsyncOpenSearch: update_by_query reindex info ping",
                "opensearchpy.helpers: async_bulk",
            ],
        ),
        // Vector stores: chromadb
        (conditional(NET), &["chromadb: HttpClient"]),
        (conditional(DB), &["chromadb: PersistentClient"]),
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
        .chain(chroma("HttpClient", "server", NET, NET_QUERY))
        .chain(chroma("PersistentClient", "file", DB, DB_QUERY))
        .chain([
            method_of(
                "httpx2.Client",
                "httpx2.Client(local transport)",
                "close",
                entry(NONE),
            ),
            method_of(
                "httpx2.AsyncClient",
                "httpx2.AsyncClient(local transport)",
                "aclose",
                async_safe(entry(NONE)),
            ),
            method_of(
                PAGES,
                &format!("{PAGES}(bigquery)"),
                "__iter__",
                conditional(NET),
            ),
            (
                s(&["mcp.ClientSession"]),
                EcosystemEntry {
                    task_scope: true,
                    ..also_named(&["mcp.client.session.ClientSession"], entry(NONE))
                },
            ),
        ])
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

/// The calls of the client `chromadb.<maker>()` makes and of its collections, kept in a `place`.
fn chroma(
    maker: &str,
    place: &str,
    call: &[ExecEffectKind],
    query: &[ExecEffectKind],
) -> Vec<(Vec<String>, EcosystemEntry)> {
    let client = format!("chromadb.{maker}");
    let collection = format!("chromadb.Collection({place})");
    let of_client = |name: &str, e| method_of("chromadb.api.client.Client", &client, name, e);
    let of_collection = |name: &str, e| method_of("chromadb.Collection", &collection, name, e);
    let mut rows = Vec::new();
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

/// The listings of Google Cloud, those of BigQuery a class of their own.
const PAGES: &str = "google.api_core.page_iterator.HTTPIterator";
fn of_httpx2(name: &str) -> String {
    name.replacen("httpx.", "httpx2.", 1)
}

/// What makes a client of `httpx2` one over a local transport, which makes no pool: the transport,
/// unless `mounts` or a `proxy` beside it may send elsewhere.
fn httpx2_transports(client: &str) -> Vec<ArgCase> {
    let transport = || {
        let local = [
            "httpx2.WSGITransport",
            "httpx2.ASGITransport",
            "httpx2.MockTransport",
        ];
        by("transport", instance(&local))
    };
    let proxied = ArgCase {
        also: Some(Box::new(transport())),
        ..by("proxy", passed())
    };
    let any = |case| gives(&format!("httpx2.{client}"), case);
    let local = gives(
        &format!("httpx2.{client}(local transport)"),
        does(NONE, transport()),
    );
    vec![any(by("mounts", passed())), any(proxied), local]
}

/// A call that sends its request once what it returns is entered: the call, and the entry.
fn made_and_entered(row: EcosystemEntry) -> [EcosystemEntry; 2] {
    let entered = EcosystemEntry {
        symbol: format!("{}().__enter__", row.symbol),
        api: row.api.as_ref().map(|api| format!("{api}().__enter__")),
        ..row.clone()
    };
    let made = EcosystemEntry {
        effects: Vec::new(),
        return_type: Some(format!("{}()", row.symbol)),
        ..row
    };
    [made, entered]
}

/// The rows that repeat those of another library: `httpx2` is `httpx` under a name of its own.
pub(crate) fn repeated(rows: &BTreeMap<String, EcosystemEntry>) -> Vec<EcosystemEntry> {
    let of_httpx = rows
        .iter()
        .filter_map(|(symbol, row)| Some((symbol.strip_prefix("httpx.")?, row)));
    let repeated = of_httpx.flat_map(|(name, row)| {
        let row = EcosystemEntry {
            symbol: of_httpx2(&row.symbol),
            api: row.api.as_deref().map(of_httpx2),
            // The effect of an asynchronous call is a category, which is not listed here.
            emits: match row.effects.is_empty() && !row.async_safe {
                true => Emits::Always,
                false => Emits::UnlessConfiguredOtherwise,
            },
            cases: match name {
                "Client" | "AsyncClient" => httpx2_transports(name),
                _ => Vec::new(),
            },
            delegates_to: Vec::new(),
            ..row.clone()
        };
        let sends = !row.async_safe && !row.effects.is_empty();
        match name {
            // A client over another transport has the rows of any client here, and what a request
            // over a local one runs is not known.
            "HTTPTransport" => Vec::new(),
            _ if name.starts_with("Client(") => Vec::new(),
            _ if sends && name.ends_with("stream") => Vec::from(made_and_entered(row)),
            _ => vec![row],
        }
    });
    repeated.collect()
}
