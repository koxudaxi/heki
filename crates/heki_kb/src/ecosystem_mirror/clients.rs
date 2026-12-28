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

/// With `local_files_only=True` the files come from the cache of the disk.
fn local_files_only() -> Vec<ArgCase> {
    let given = ArgCase {
        equals: Some(ArgLiteral::Bool(true)),
        emits: Some(Emits::Always),
        ..ArgCase::default()
    };
    vec![when("local_files_only", given, Some(&[BlockingFs]))]
}

/// With `run_as_future=True` a thread of the client sends the request.
fn run_as_future() -> Vec<ArgCase> {
    let given = ArgCase {
        equals: Some(ArgLiteral::Bool(true)),
        ..ArgCase::default()
    };
    vec![when("run_as_future", given, Some(NONE))]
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
        // Model hub: more calls of huggingface-hub
        (
            with_cases(run_as_future(), entry(NET)),
            &[
                "huggingface_hub.HfApi: create_commit",
                "huggingface_hub: upload_file upload_folder create_commit",
            ],
        ),
        (
            entry(NET),
            &[
                "huggingface_hub.HfApi: create_branch delete_branch create_tag delete_tag",
                "huggingface_hub.HfApi: list_repo_refs list_repo_commits get_paths_info",
                "huggingface_hub.HfApi: delete_folder move_repo revision_exists super_squash_history",
                "huggingface_hub.HfApi: create_pull_request create_discussion",
                "huggingface_hub: model_info dataset_info space_info repo_info list_repo_files",
                "huggingface_hub: create_repo delete_repo delete_file whoami file_exists repo_exists",
                "huggingface_hub: create_branch create_tag list_repo_refs list_repo_commits",
                "huggingface_hub.InferenceClient: automatic_speech_recognition text_to_speech",
                "huggingface_hub.InferenceClient: text_to_image image_to_image image_to_text",
                "huggingface_hub.InferenceClient: image_classification object_detection",
                "huggingface_hub.InferenceClient: text_classification token_classification",
                "huggingface_hub.InferenceClient: zero_shot_classification sentence_similarity",
                "huggingface_hub.InferenceClient: summarization translation question_answering",
                "huggingface_hub.InferenceClient: fill_mask",
            ],
        ),
        (
            async_safe(entry(NONE)),
            &[
                "huggingface_hub.AsyncInferenceClient: automatic_speech_recognition text_to_speech",
                "huggingface_hub.AsyncInferenceClient: text_to_image image_to_image image_to_text",
                "huggingface_hub.AsyncInferenceClient: image_classification object_detection",
                "huggingface_hub.AsyncInferenceClient: text_classification token_classification",
                "huggingface_hub.AsyncInferenceClient: zero_shot_classification sentence_similarity",
                "huggingface_hub.AsyncInferenceClient: summarization translation question_answering",
                "huggingface_hub.AsyncInferenceClient: fill_mask",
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
                vec![ArgCase {
                    arg: Some(0),
                    param: Some("image".into()),
                    prefix: s(&["http://", "https://"]),
                    emits: Some(Emits::Always),
                    ..ArgCase::default()
                }],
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
        (entry(CLIENT), &["google.cloud.storage: Client"]),
        (
            returning("google.cloud.storage.Bucket", entry(NONE)),
            &["google.cloud.storage.Client: bucket"],
        ),
        (
            returning("google.cloud.storage.Bucket", entry(NET)),
            &["google.cloud.storage.Client: get_bucket create_bucket lookup_bucket"],
        ),
        (
            returning("google.api_core.page_iterator.HTTPIterator", entry(NONE)),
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
            returning("google.cloud.storage.Blob", entry(NET)),
            &["google.cloud.storage.Bucket: get_blob copy_blob"],
        ),
        (
            entry(NET),
            &[
                "google.cloud.storage.Bucket: create exists reload patch delete delete_blob",
                "google.cloud.storage.Bucket: delete_blobs",
                "google.cloud.storage.Blob: upload_from_filename upload_from_string upload_from_file",
                "google.cloud.storage.Blob: download_as_bytes download_as_text download_as_string",
                "google.cloud.storage.Blob: download_to_filename download_to_file exists delete",
                "google.cloud.storage.Blob: reload patch rewrite compose make_public",
                "google.api_core.page_iterator.HTTPIterator: __iter__",
            ],
        ),
        // Google Cloud: bigquery
        (entry(CLIENT), &["google.cloud.bigquery: Client"]),
        (
            returning("google.cloud.bigquery.QueryJob", entry(NET_QUERY)),
            &["google.cloud.bigquery.Client: query"],
        ),
        (
            entry(NET_QUERY),
            &["google.cloud.bigquery.Client: query_and_wait"],
        ),
        (
            returning("google.cloud.bigquery.LoadJob", entry(NET)),
            &[
                "google.cloud.bigquery.Client: load_table_from_uri load_table_from_file",
                "google.cloud.bigquery.Client: load_table_from_json load_table_from_dataframe",
            ],
        ),
        (
            entry(NET),
            &[
                "google.cloud.bigquery.Client: get_table create_table delete_table update_table",
                "google.cloud.bigquery.Client: get_dataset create_dataset delete_dataset insert_rows",
                "google.cloud.bigquery.Client: insert_rows_json get_job",
            ],
        ),
        (
            returning("google.api_core.page_iterator.HTTPIterator", entry(NONE)),
            &["google.cloud.bigquery.Client: list_tables list_datasets list_jobs list_rows"],
        ),
        (
            conditional(NET),
            &[
                "google.cloud.bigquery.QueryJob: result",
                "google.cloud.bigquery.LoadJob: result",
            ],
        ),
        // Google Cloud: firestore
        (entry(CLIENT), &["google.cloud.firestore: Client"]),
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
            returning("google.cloud.firestore.WriteBatch", entry(NONE)),
            &["google.cloud.firestore.Client: batch"],
        ),
        (
            entry(NET_QUERY),
            &[
                "google.cloud.firestore.DocumentReference: get set update create delete",
                "google.cloud.firestore.CollectionReference: add get",
                "google.cloud.firestore.Query: get",
                "google.cloud.firestore_v1.stream_generator.StreamGenerator: __iter__",
            ],
        ),
        (entry(NET), &["google.cloud.firestore.WriteBatch: commit"]),
        (
            returning(
                "google.cloud.firestore_v1.stream_generator.StreamGenerator",
                entry(NONE),
            ),
            &[
                "google.cloud.firestore.CollectionReference: stream",
                "google.cloud.firestore.Query: stream",
            ],
        ),
        (
            async_safe(entry(CLIENT)),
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
            returning("google.cloud.firestore.AsyncWriteBatch", entry(NONE)),
            &["google.cloud.firestore.AsyncClient: batch"],
        ),
        (
            async_safe(entry(QUERY)),
            &[
                "google.cloud.firestore.AsyncDocumentReference: get set update create delete",
                "google.cloud.firestore.AsyncCollectionReference: add get",
                "google.cloud.firestore.AsyncQuery: get",
            ],
        ),
        (
            async_safe(entry(NONE)),
            &["google.cloud.firestore.AsyncWriteBatch: commit"],
        ),
        // Google Cloud: secret-manager, pubsub
        (
            entry(CLIENT),
            &["google.cloud.secretmanager: SecretManagerServiceClient"],
        ),
        (
            entry(NET),
            &[
                "google.cloud.secretmanager.SecretManagerServiceClient: access_secret_version",
                "google.cloud.secretmanager.SecretManagerServiceClient: get_secret create_secret",
                "google.cloud.secretmanager.SecretManagerServiceClient: add_secret_version",
                "google.cloud.secretmanager.SecretManagerServiceClient: delete_secret list_secrets",
            ],
        ),
        (
            async_safe(entry(CLIENT)),
            &["google.cloud.secretmanager: SecretManagerServiceAsyncClient"],
        ),
        (
            async_safe(entry(NONE)),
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
            entry(CLIENT),
            &["google.cloud.pubsub_v1: PublisherClient SubscriberClient"],
        ),
        (
            entry(NET),
            &[
                "google.cloud.pubsub_v1.PublisherClient: create_topic delete_topic get_topic",
                "google.cloud.pubsub_v1.SubscriberClient: pull acknowledge modify_ack_deadline",
                "google.cloud.pubsub_v1.SubscriberClient: create_subscription delete_subscription",
                "google.cloud.pubsub_v1.SubscriberClient: get_subscription",
            ],
        ),
        // RPC: grpc
        (
            entry(CLIENT),
            &["grpc grpc.aio: insecure_channel secure_channel"],
        ),
        // AWS: more of boto3 and botocore
        (
            returning("boto3.client", entry(CLIENT)),
            &[
                "boto3.session.Session: client",
                "botocore.session.Session: create_client",
            ],
        ),
        (
            returning("boto3.resource", entry(CLIENT)),
            &["boto3.session.Session: resource"],
        ),
        (
            returning("botocore.session.Session", entry(NONE)),
            &["botocore.session: get_session"],
        ),
        (
            returning("botocore.paginate.Paginator", entry(NONE)),
            &["boto3.client: get_paginator"],
        ),
        (
            returning("botocore.paginate.PageIterator", entry(NONE)),
            &["botocore.paginate.Paginator: paginate"],
        ),
        (
            entry(NET),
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
            returning("botocore.waiter.Waiter", entry(NONE)),
            &["boto3.client: get_waiter"],
        ),
        // Sockets: websockets (threads)
        (
            with_cases(
                vec![ArgCase {
                    param: Some("legacy".into()),
                    equals: Some(ArgLiteral::Bool(false)),
                    effects: Some(vec![]),
                    ..ArgCase::default()
                }],
                returning("websockets.sync.client.ClientConnection", entry(NET)),
            ),
            &["websockets.sync.client: connect"],
        ),
        (
            entry(NET),
            &[
                "websockets.sync.client.ClientConnection: recv send __iter__",
                "websockets.sync.server.Server: serve_forever",
            ],
        ),
        (
            returning("websockets.sync.server.Server", entry(NONE)),
            &["websockets.sync.server: serve"],
        ),
        // WebSockets: websocket-client
        (
            returning("websocket.WebSocket", entry(NET)),
            &["websocket: create_connection"],
        ),
        (
            entry(NET),
            &["websocket.WebSocket: connect recv recv_data send send_binary ping"],
        ),
        (
            with_cases(
                vec![ArgCase {
                    param: Some("dispatcher".into()),
                    passed: true,
                    emits: Some(Emits::UnlessConfiguredOtherwise),
                    ..ArgCase::default()
                }],
                entry(NET),
            ),
            &["websocket.WebSocketApp: run_forever"],
        ),
        // DNS: dnspython
        (
            conditional(NET),
            &["dns.resolver dns.resolver.Resolver: resolve resolve_address query"],
        ),
        (
            async_safe(entry(NONE)),
            &["dns.asyncresolver dns.asyncresolver.Resolver: resolve resolve_address"],
        ),
        // Feeds: feedparser
        (
            with_cases(
                vec![ArgCase {
                    arg: Some(0),
                    param: Some("url_file_stream_or_string".into()),
                    prefix: s(&["http://", "https://"]),
                    emits: Some(Emits::Always),
                    ..ArgCase::default()
                }],
                conditional(NET),
            ),
            &["feedparser: parse"],
        ),
        // Child processes: gitpython
        (
            returning("git.Repo", entry(CHILD)),
            &["git.Repo: clone_from clone init"],
        ),
        (
            entry(CHILD),
            &[
                "git.Repo: is_dirty blame archive merge_base ignored",
                "git.Remote: fetch pull push update",
            ],
        ),
        (returning("git.Remote", entry(NONE)), &["git.Repo: remote"]),
        (
            returning("git.Remote", entry(CHILD)),
            &["git.Repo: create_remote"],
        ),
        // Web APIs: pygithub
        (entry(CLIENT), &["github: Github"]),
        (
            with_cases(
                vec![ArgCase {
                    arg: Some(1),
                    param: Some("lazy".into()),
                    equals: Some(ArgLiteral::Bool(true)),
                    effects: Some(vec![]),
                    ..ArgCase::default()
                }],
                returning("github.Repository.Repository", conditional(NET)),
            ),
            &["github.Github: get_repo"],
        ),
        (conditional(NET), &["github.Github: get_organization"]),
        (
            returning("github.PaginatedList.PaginatedList", entry(NONE)),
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
            &["github.Repository.Repository: get_issue"],
        ),
        (
            returning("github.PullRequest.PullRequest", conditional(NET)),
            &["github.Repository.Repository: get_pull"],
        ),
        (
            returning("github.Issue.Issue", entry(NET)),
            &["github.Repository.Repository: create_issue"],
        ),
        (
            returning("github.PullRequest.PullRequest", entry(NET)),
            &["github.Repository.Repository: create_pull"],
        ),
        (
            entry(NET),
            &[
                "github.Repository.Repository: get_contents create_file update_file delete_file",
                "github.Repository.Repository: get_branch get_readme create_git_ref",
                "github.Repository.Repository: create_git_release",
                "github.Issue.Issue: create_comment edit add_to_labels",
                "github.PullRequest.PullRequest: create_issue_comment create_review merge edit",
                "github.PaginatedList.PaginatedList: __iter__",
            ],
        ),
        // Web APIs: slack-sdk
        (
            entry(NET),
            &[
                "slack_sdk.WebClient slack_sdk.web.WebClient: chat_postMessage chat_postEphemeral",
                "slack_sdk.WebClient slack_sdk.web.WebClient: chat_update chat_delete",
                "slack_sdk.WebClient slack_sdk.web.WebClient: conversations_list",
                "slack_sdk.WebClient slack_sdk.web.WebClient: conversations_history",
                "slack_sdk.WebClient slack_sdk.web.WebClient: conversations_replies",
                "slack_sdk.WebClient slack_sdk.web.WebClient: conversations_info",
                "slack_sdk.WebClient slack_sdk.web.WebClient: conversations_members",
                "slack_sdk.WebClient slack_sdk.web.WebClient: conversations_open conversations_join",
                "slack_sdk.WebClient slack_sdk.web.WebClient: users_info users_list",
                "slack_sdk.WebClient slack_sdk.web.WebClient: users_lookupByEmail files_upload_v2",
                "slack_sdk.WebClient slack_sdk.web.WebClient: files_info reactions_add",
                "slack_sdk.WebClient slack_sdk.web.WebClient: reactions_remove views_open",
                "slack_sdk.WebClient slack_sdk.web.WebClient: views_publish views_update auth_test",
                "slack_sdk.WebClient slack_sdk.web.WebClient: api_call",
                "slack_sdk.webhook.WebhookClient slack_sdk.WebhookClient: send send_dict",
            ],
        ),
        (
            async_safe(entry(NONE)),
            &[
                "slack_sdk.web.async_client.AsyncWebClient: chat_postMessage chat_postEphemeral",
                "slack_sdk.web.async_client.AsyncWebClient: chat_update chat_delete",
                "slack_sdk.web.async_client.AsyncWebClient: conversations_list conversations_history",
                "slack_sdk.web.async_client.AsyncWebClient: conversations_replies conversations_info",
                "slack_sdk.web.async_client.AsyncWebClient: conversations_members conversations_open",
                "slack_sdk.web.async_client.AsyncWebClient: conversations_join users_info users_list",
                "slack_sdk.web.async_client.AsyncWebClient: users_lookupByEmail files_upload_v2",
                "slack_sdk.web.async_client.AsyncWebClient: files_info reactions_add",
                "slack_sdk.web.async_client.AsyncWebClient: reactions_remove views_open",
                "slack_sdk.web.async_client.AsyncWebClient: views_publish views_update auth_test",
                "slack_sdk.web.async_client.AsyncWebClient: api_call",
                "slack_sdk.webhook.async_client.AsyncWebhookClient: send send_dict",
            ],
        ),
        // Web APIs: gspread
        (
            returning("gspread.Client", entry(CLIENT)),
            &["gspread: authorize service_account service_account_from_dict oauth"],
        ),
        (
            returning("gspread.Spreadsheet", entry(NET)),
            &["gspread.Client: open open_by_key open_by_url create"],
        ),
        (
            returning("gspread.Worksheet", entry(NET)),
            &["gspread.Spreadsheet: worksheet get_worksheet add_worksheet"],
        ),
        (
            entry(NET),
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
            returning("snowflake.connector.SnowflakeConnection", entry(DB_CLIENT)),
            &["snowflake.connector: connect"],
        ),
        (
            returning("snowflake.connector.cursor.SnowflakeCursor", entry(NONE)),
            &["snowflake.connector.SnowflakeConnection: cursor"],
        ),
        (
            entry(DB),
            &["snowflake.connector.SnowflakeConnection: commit rollback"],
        ),
        (
            entry(DB_QUERY),
            &["snowflake.connector.cursor.SnowflakeCursor: execute executemany"],
        ),
        // DB: databricks-sql-connector
        (
            returning("databricks.sql.client.Connection", entry(DB_CLIENT)),
            &["databricks.sql: connect"],
        ),
        (
            returning("databricks.sql.client.Cursor", entry(NONE)),
            &["databricks.sql.client.Connection: cursor"],
        ),
        (
            entry(DB_QUERY),
            &["databricks.sql.client.Cursor: execute executemany"],
        ),
        // DB: mysql-connector-python
        (
            with_cases(
                vec![
                    ArgCase {
                        param: Some("pool_name".into()),
                        passed: true,
                        effects: Some(vec![BlockingDb]),
                        ..ArgCase::default()
                    },
                    ArgCase {
                        param: Some("pool_size".into()),
                        passed: true,
                        effects: Some(vec![BlockingDb]),
                        ..ArgCase::default()
                    },
                ],
                returning(
                    "mysql.connector.connection.MySQLConnection",
                    entry(DB_CLIENT),
                ),
            ),
            &["mysql.connector: connect"],
        ),
        (
            returning("mysql.connector.cursor.MySQLCursor", entry(DB)),
            &["mysql.connector.connection.MySQLConnection: cursor"],
        ),
        (
            entry(DB),
            &["mysql.connector.connection.MySQLConnection: commit rollback"],
        ),
        (
            entry(DB_QUERY),
            &["mysql.connector.cursor.MySQLCursor: execute executemany callproc"],
        ),
        (async_safe(entry(CLIENT)), &["mysql.connector.aio: connect"]),
        // DB: clickhouse-connect
        (
            with_cases(
                vec![
                    ArgCase {
                        param: Some("interface".into()),
                        one_of: s(&["chdb"]),
                        effects: Some(vec![]),
                        return_type: Some(
                            "clickhouse_connect.driver._chdbclient.ChdbClient".into(),
                        ),
                        ..ArgCase::default()
                    },
                    ArgCase {
                        param: Some("dsn".into()),
                        prefix: s(&["chdb:"]),
                        effects: Some(vec![]),
                        return_type: Some(
                            "clickhouse_connect.driver._chdbclient.ChdbClient".into(),
                        ),
                        ..ArgCase::default()
                    },
                ],
                returning("clickhouse_connect.driver.client.Client", entry(NET)),
            ),
            &["clickhouse_connect: get_client"],
        ),
        (
            entry(NET_QUERY),
            &[
                "clickhouse_connect.driver.client.Client: query query_df query_np query_arrow",
                "clickhouse_connect.driver.client.Client: raw_query command",
            ],
        ),
        (
            entry(NET),
            &[
                "clickhouse_connect.driver.client.Client: insert insert_df insert_arrow raw_insert",
                "clickhouse_connect.driver.client.Client: ping",
            ],
        ),
        (
            entry(DB_QUERY),
            &["clickhouse_connect.driver._chdbclient.ChdbClient: query command"],
        ),
        (
            async_safe(returning(
                "clickhouse_connect.driver.asyncclient.AsyncClient",
                entry(NONE),
            )),
            &["clickhouse_connect: get_async_client"],
        ),
        (
            async_safe(entry(QUERY)),
            &[
                "clickhouse_connect.driver.asyncclient.AsyncClient: query query_df query_np",
                "clickhouse_connect.driver.asyncclient.AsyncClient: query_arrow raw_query command",
            ],
        ),
        (
            async_safe(entry(NONE)),
            &[
                "clickhouse_connect.driver.asyncclient.AsyncClient: insert insert_df insert_arrow",
                "clickhouse_connect.driver.asyncclient.AsyncClient: raw_insert ping",
            ],
        ),
        // Search: elasticsearch
        (entry(CLIENT), &["elasticsearch: Elasticsearch"]),
        (
            entry(NET_QUERY),
            &["elasticsearch.Elasticsearch: get index create update delete exists search count"],
        ),
        (
            entry(NET),
            &[
                "elasticsearch.Elasticsearch: bulk mget msearch scroll delete_by_query",
                "elasticsearch.Elasticsearch: update_by_query reindex info ping",
                "elasticsearch.helpers: bulk",
                "elasticsearch.client.IndicesClient: create delete exists refresh get get_mapping",
                "elasticsearch.client.IndicesClient: put_mapping put_settings",
            ],
        ),
        (
            async_safe(entry(CLIENT)),
            &["elasticsearch: AsyncElasticsearch"],
        ),
        (
            async_safe(entry(QUERY)),
            &[
                "elasticsearch.AsyncElasticsearch: get index create update delete exists search",
                "elasticsearch.AsyncElasticsearch: count",
            ],
        ),
        (
            async_safe(entry(NONE)),
            &[
                "elasticsearch.AsyncElasticsearch: bulk mget msearch scroll delete_by_query",
                "elasticsearch.AsyncElasticsearch: update_by_query reindex info ping",
                "elasticsearch.helpers: async_bulk",
            ],
        ),
        // Search: opensearch-py
        (entry(CLIENT), &["opensearchpy: OpenSearch"]),
        (
            entry(NET_QUERY),
            &["opensearchpy.OpenSearch: get index create update delete exists search count"],
        ),
        (
            entry(NET),
            &[
                "opensearchpy.OpenSearch: bulk mget msearch scroll delete_by_query update_by_query",
                "opensearchpy.OpenSearch: reindex info ping",
                "opensearchpy.helpers: bulk",
            ],
        ),
        (
            async_safe(entry(CLIENT)),
            &["opensearchpy: AsyncOpenSearch"],
        ),
        (
            async_safe(entry(QUERY)),
            &["opensearchpy.AsyncOpenSearch: get index create update delete exists search count"],
        ),
        (
            async_safe(entry(NONE)),
            &[
                "opensearchpy.AsyncOpenSearch: bulk mget msearch scroll delete_by_query",
                "opensearchpy.AsyncOpenSearch: update_by_query reindex info ping",
                "opensearchpy.helpers: async_bulk",
            ],
        ),
        // Vector stores: chromadb
        (entry(NET), &["chromadb: HttpClient"]),
        (entry(DB), &["chromadb: PersistentClient"]),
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
        rows.push(of_client(name, returning(&collection, entry(call))));
    }
    for name in ["list_collections", "delete_collection"] {
        rows.push(of_client(name, entry(call)));
    }
    if maker == "HttpClient" {
        rows.push(of_client("heartbeat", entry(call)));
    }
    for name in ["query", "get", "peek", "count"] {
        rows.push(of_collection(name, entry(query)));
    }
    for name in ["add", "upsert", "update", "delete"] {
        rows.push(of_collection(name, entry(call)));
    }
    rows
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
