//! The cache of `heki check` and `heki recommend`: what a run made of the analysis of a project
//! (the findings of `heki check` before the baseline, `--touched`, and the output options act on
//! them, and the report `heki recommend` printed), kept on disk as an entry named by the digest of
//! its bytes and a pack, named by the run's key, that names the entry. A run whose key equals a
//! pack's takes its result from it instead of analyzing.

use crate::{AnalysisArgs, CacheArgs, CacheDirArgs, CleanArgs, OutputFormat};
use anyhow::Result;
use heki_diagnostics::Diagnostic;
use heki_effect::resolver::{DeclKeys, DerivedPasses, KeyKind, ModuleDecls};
use heki_effect::{
    CacheFlow, CallSite, EffectSummary, ExternalAccess, FileSummary, FuncFlow, FuncKey,
    OptInTables, UnboundCall,
};
use heki_env::{CACHE_DIR_NAME, HekiConfig};
use heki_kb::{EnvironmentReads, EnvironmentRows};
use heki_rules::SummarySnapshot;
use heki_rules::allowance_uses::UnusedAllowance;
use heki_rules::project::{
    CatalogInputs, FileError, FileErrorKind, Indexed, ProjectEnv, ProjectOptions, ProjectSources,
};
use heki_rules::selection::{RuleSelection, Selectors};
use heki_rules::unmatched::UnmatchedEntry;
use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::SystemTime;

mod packed;
pub(crate) mod restore;

/// The version of the format of the files in the cache, and the name of the folder that holds
/// them: raised whenever the header or a stored type changes. [`FORMATS`] lists every version
/// with the layout of the types it stores, and a test fails until a changed layout comes with a
/// new version.
const FORMAT_VERSION: u32 = 10;

/// Every format version with the fingerprint of the serialized layout of the types it stores, one
/// `<version> <fingerprint>` line each, the current one last.
const FORMATS: &str = include_str!("cache_formats.txt");

const MAGIC: &[u8] = b"HEKICACHE";

/// The manifests a version folder keeps, the most recently used first: at most this many, and at
/// most [`MAX_BYTES`] together with the entries they name (a manifest whose entries are larger
/// than that is removed as soon as it is written).
const MAX_PACKS: usize = 8;
const MAX_BYTES: u64 = 512 << 20;

/// How long an entry no manifest names, or a file written aside, is kept: another run may be
/// writing the manifest that names it.
const GRACE: std::time::Duration = std::time::Duration::from_secs(600);

/// The folder of a version folder that holds the entries, in subfolders named by the first two
/// hexadecimal digits of their names.
const ENTRIES: &str = "entries";

/// Marks the folder as a cache for backup tools (<https://bford.info/cachedir/>), and as one heki
/// made for `heki clean`: the comment names heki and the layout of the folder (a folder per
/// [`FORMAT_VERSION`] holding packs named by their key).
const CACHEDIR_TAG: &str = "Signature: 8a477f597d28d172789f06886806bc55
# This file is a cache directory tag created by heki (cache layout 1).
# For information about cache directory tags, see https://bford.info/cachedir/
";
/// The tag of the caches heki made before its tag named heki: only its `.gitignore` names heki.
const CACHEDIR_SIGNATURE: &str = "Signature: 8a477f597d28d172789f06886806bc55";
const GITIGNORE: &str = "# Automatically created by heki.\n*\n";

/// What the analysis of a project found, before the baseline, `--touched`, and the output options
/// act on it.
#[derive(Serialize, Deserialize)]
pub(crate) struct Findings {
    /// The notes on the attribute hooks that dropped reports (`check::attr_hook_notes`).
    #[serde(default)]
    pub hook_notes: Vec<String>,
    /// Import candidates whose targets may be outside a partial run's paths.
    pub imports: Vec<[Option<String>; 2]>,
    /// The diagnostics after inline suppressions.
    #[serde(with = "heki_diagnostics::stored")]
    pub diags: Vec<Diagnostic>,
    /// The heuristic reports of exact rules withheld because `lint.heuristic` is off.
    #[serde(with = "heki_diagnostics::stored")]
    pub withheld: Vec<Diagnostic>,
    /// The allowance entries that allowed no access, when a contract judges its allowances
    /// (`unused-allowances`).
    pub unused_allowances: Option<Vec<UnusedAllowance>>,
    /// The contract entries that match nothing, when the run judges them
    /// (`lint.unmatched-contract-entries`).
    pub unmatched_entries: Option<Vec<UnmatchedEntry>>,
    /// The functions of the analyzed files, which a run that passes names.
    pub functions: usize,
}

/// What the entry a pack names holds: the result of a command, the syntax errors of the files the
/// key hashed, and what the library types read of the Python environment depended on. A hit
/// parses no file, so the errors come back from the entry.
#[derive(Serialize, Deserialize)]
pub(crate) struct Pack<T> {
    #[serde(with = "stored_syntax_errors")]
    syntax_errors: Vec<FileError>,
    result: T,
    library: EnvironmentReads,
}

impl<T> Pack<T> {
    pub(crate) fn result(&self) -> &T {
        &self.result
    }

    /// The result, with the syntax errors put back into `sources`, the project the key was made
    /// of.
    pub(crate) fn restore(self, sources: &mut ProjectSources) -> T {
        sources.restore_syntax_errors(&self.syntax_errors);
        self.result
    }
}

/// Syntax errors stored with their file name as the bytes of the units the file system gave
/// (bytes on Unix, UTF-16 units on Windows, little-endian), so a name that is not Unicode survives
/// a hit (serde's path form refuses it) and the stored layout is one on every system.
mod stored_syntax_errors {
    use heki_rules::project::{FileError, FileErrorKind};
    use serde::{Deserialize, Deserializer, Serialize, Serializer};
    use std::ffi::{OsStr, OsString};

    #[cfg(unix)]
    fn units(name: &OsStr) -> Vec<u8> {
        std::os::unix::ffi::OsStrExt::as_bytes(name).to_vec()
    }
    #[cfg(windows)]
    fn units(name: &OsStr) -> Vec<u8> {
        (std::os::windows::ffi::OsStrExt::encode_wide(name))
            .flat_map(u16::to_le_bytes)
            .collect()
    }

    #[cfg(unix)]
    fn name(units: Vec<u8>) -> OsString {
        std::os::unix::ffi::OsStringExt::from_vec(units)
    }
    #[cfg(windows)]
    fn name(units: Vec<u8>) -> OsString {
        let wide: Vec<u16> = (units.chunks_exact(2))
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .collect();
        std::os::windows::ffi::OsStringExt::from_wide(&wide)
    }

    #[derive(Serialize, Deserialize)]
    struct Stored {
        path: Vec<u8>,
        position: Option<(u32, u32)>,
        span: Option<heki_ast::Span>,
        message: String,
    }

    pub fn serialize<S: Serializer>(
        errors: &[FileError],
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        let stored: Vec<Stored> = errors
            .iter()
            .map(|e| Stored {
                path: units(e.path.as_os_str()),
                position: e.position,
                span: e.span,
                message: e.message.clone(),
            })
            .collect();
        stored.serialize(serializer)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Vec<FileError>, D::Error> {
        let stored = Vec::<Stored>::deserialize(deserializer)?;
        Ok(stored
            .into_iter()
            .map(|s| FileError {
                path: name(s.path).into(),
                position: s.position,
                span: s.span,
                message: s.message,
                kind: FileErrorKind::Syntax,
            })
            .collect())
    }
}

/// What `heki recommend` printed, byte for byte, after the warnings of loading the project.
#[derive(Serialize, Deserialize)]
pub(crate) struct Printed {
    /// Bytes: a diff keeps the encoding of each file.
    pub stdout: Vec<u8>,
    pub stderr: String,
}

/// What a run makes of the analysis: a pack holds the result of one command and its options.
pub(crate) enum Command {
    /// The findings of `heki check`, judging the contract entries that match nothing or not, and
    /// over the whole project or not (a run leaving files out finds its by-name imports too).
    Check {
        judges_unmatched: bool,
        whole_project: bool,
    },
    /// The report of `heki recommend`, with what changes it besides the analysis: its options,
    /// the baseline, and what it reads of the disk besides the project.
    Recommend { varies: String },
}

impl Command {
    /// The command's part of a key.
    fn key(&self) -> String {
        match self {
            Self::Check {
                judges_unmatched,
                whole_project,
            } => format!("check|{judges_unmatched}|{whole_project}"),
            Self::Recommend { varies } => format!("recommend|{varies}"),
        }
    }
}

/// What a pack holds the result of.
pub(crate) struct Key {
    /// Everything a run reads besides the files' text ([`run_inputs`]): the pack's name.
    run: blake3::Hash,
    /// Every analyzed file's path, module, and content, and the files heki could not decode or read.
    files: blake3::Hash,
    /// The digest of each analyzed file, by path, that [`Self::files`] hashes.
    file_digests: Vec<(PathBuf, blake3::Hash)>,
}

/// The configuration as one canonical text: its serialized form with the keys of every table
/// sorted. Every key of the configuration is in it, so a key added later changes the cache key
/// without a list of keys to keep up to date.
fn canonical_config(cfg: &HekiConfig) -> Vec<u8> {
    fn sorted(value: serde_json::Value) -> serde_json::Value {
        match value {
            serde_json::Value::Object(map) => {
                let map: std::collections::BTreeMap<String, serde_json::Value> =
                    map.into_iter().map(|(k, v)| (k, sorted(v))).collect();
                serde_json::Value::Object(map.into_iter().collect())
            }
            serde_json::Value::Array(items) => {
                serde_json::Value::Array(items.into_iter().map(sorted).collect())
            }
            other => other,
        }
    }
    let value = serde_json::to_value(cfg).expect("the configuration serializes");
    serde_json::to_vec(&sorted(value)).expect("a JSON value serializes")
}

/// The fields of the configuration that serde skips: what the load reads besides the keys (the
/// project's `pyproject.toml` and pytest settings, the included files, the places entries are
/// defined at). [`canonical_config`] leaves them out, so the key takes them from here.
struct Loaded<'a> {
    src_places: &'a [heki_env::EntryPlace],
    sources: &'a heki_env::ConfigSources,
    requires_python: &'a Option<heki_env::RequiresPython>,
    project_name: &'a Option<String>,
    workspaces: &'a [heki_env::WorkspaceMembers],
    declared: &'a Option<heki_env::Declared>,
    build: &'a Option<heki_env::Build>,
    test_files: &'a heki_env::TestFiles,
    configured: &'a bool,
}

impl<'a> Loaded<'a> {
    /// The fields serde skips of `cfg`. They and its serialized form give `cfg` back, which a
    /// test checks, so a field the load fills that this misses fails it.
    fn of(cfg: &'a HekiConfig) -> Self {
        Self {
            src_places: &cfg.src_places,
            sources: &cfg.sources,
            requires_python: &cfg.requires_python,
            project_name: &cfg.project_name,
            workspaces: &cfg.workspaces,
            declared: &cfg.declared,
            build: &cfg.build,
            test_files: &cfg.test_files,
            configured: &cfg.configured,
        }
    }

    /// The digest of the fields: the places as their `Hash` writes them, since a large
    /// configuration has megabytes of them, and the rest as text. The test files give their
    /// settings, not the globs built from them.
    fn key(&self) -> Vec<u8> {
        use std::fmt::Write;
        use std::hash::Hash;
        let Self {
            src_places,
            sources,
            requires_python,
            project_name,
            workspaces,
            declared,
            build,
            test_files,
            configured,
        } = self;
        let mut key = Hashing::default();
        (src_places, sources).hash(&mut key);
        write!(
            key,
            "{requires_python:?}|{project_name:?}|{workspaces:?}|{declared:?}|{build:?}|{:?}|\
             {configured}",
            test_files.settings()
        )
        .expect("hashing a text does not fail");
        key.digest().as_bytes().to_vec()
    }
}

/// The digest of what is written into it, a buffer at a time: as bytes ([`std::hash::Hash`]) or
/// as text.
#[derive(Default)]
struct Hashing {
    hasher: blake3::Hasher,
    buffer: Vec<u8>,
}

impl Hashing {
    fn digest(mut self) -> blake3::Hash {
        self.hasher.update(&self.buffer).finalize()
    }
}

impl std::hash::Hasher for Hashing {
    fn write(&mut self, bytes: &[u8]) {
        self.buffer.extend_from_slice(bytes);
        if self.buffer.len() >= 1 << 16 {
            self.hasher.update(&self.buffer);
            self.buffer.clear();
        }
    }

    /// The first bytes of the digest of what was written so far.
    fn finish(&self) -> u64 {
        let mut hasher = self.hasher.clone();
        let digest = hasher.update(&self.buffer).finalize();
        let (first, _) = digest
            .as_bytes()
            .split_first_chunk()
            .expect("a digest has 32 bytes");
        u64::from_le_bytes(*first)
    }
}

impl std::fmt::Write for Hashing {
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        std::hash::Hasher::write(self, s.as_bytes());
        Ok(())
    }
}

/// The whole configuration as two parts of a key: its keys ([`canonical_config`]) and what the
/// load read besides them ([`Loaded`]).
fn config_inputs(cfg: &HekiConfig) -> [Vec<u8>; 2] {
    let (keys, loaded) = rayon::join(|| canonical_config(cfg), || Loaded::of(cfg).key());
    [keys, loaded]
}

/// The Ratchet baseline a run compares with, as a key holds it: the digest of the bytes the run
/// read from it ([`crate::check::ReadBaseline`]), none for a missing file `--update-baseline`
/// records into, and its path. The key takes the digest from that read and does not open the
/// file again.
pub(crate) type BaselineInput<'a> = Option<(Option<blake3::Hash>, &'a Path)>;

/// The parts of a run key, each a whole value: a field added to one of them is in the key.
fn run_inputs(
    project: &ProjectSources,
    selection: &RuleSelection,
    snapshot: Option<&SummarySnapshot>,
    baseline: BaselineInput<'_>,
    command: &Command,
    analysis: &AnalysisArgs,
    selectors: &Selectors,
) -> Vec<Vec<u8>> {
    let env = &project.env;
    let settings = || {
        // Builds of one version (a local build, a branch's) differ: their executables tell them
        // apart.
        let build = std::env::current_exe()
            .and_then(std::fs::metadata)
            .map(|m| (m.len(), m.modified().ok()));
        [
            format!("{FORMAT_VERSION}|{FORMATS}"),
            format!("{}|{build:?}", env!("CARGO_PKG_VERSION")),
            format!("{:?}|{:?}", std::env::current_dir().ok(), project.paths),
            format!("{:?}|{:?}", env.root, env.config_file),
            format!("{:?}|{:?}|{:?}", env.runtime, env.layout, env.python),
            format!("{:?}|{}", env.catalogs, heki_kb::builtin_digest()),
            format!("{selection:?}|{selectors:?}|{analysis:?}"),
            format!("{snapshot:?}|{baseline:?}"),
            command.key(),
        ]
    };
    let (settings, config) = rayon::join(settings, || config_inputs(&env.cfg));
    (settings.into_iter())
        .map(String::into_bytes)
        .chain(config)
        .collect()
}

impl Key {
    /// The key of what `command` makes of the analysis of `project` with `selection` and
    /// `snapshot`, comparing with `baseline`, for a command line with the analysis arguments
    /// `analysis` and `selectors`.
    pub(crate) fn of(
        project: &ProjectSources,
        selection: &RuleSelection,
        snapshot: Option<&SummarySnapshot>,
        baseline: BaselineInput<'_>,
        command: &Command,
        analysis: &AnalysisArgs,
        selectors: &Selectors,
    ) -> Self {
        // The settings are hashed while the files are.
        let run = || {
            let mut run = blake3::Hasher::new();
            let parts = run_inputs(
                project, selection, snapshot, baseline, command, analysis, selectors,
            );
            for part in parts {
                run.update(&(part.len() as u64).to_le_bytes()).update(&part);
            }
            run.finalize()
        };
        let digests = || -> Vec<blake3::Hash> {
            (project.files.par_iter())
                .map(|f| {
                    let mut file = blake3::Hasher::new();
                    for part in [
                        f.path.as_os_str().as_encoded_bytes(),
                        f.rel.as_bytes(),
                        f.module_name.as_bytes(),
                        f.source.as_bytes(),
                    ] {
                        file.update(&(part.len() as u64).to_le_bytes()).update(part);
                    }
                    file.update(&[u8::from(f.is_package), u8::from(f.root_is_package)]);
                    file.finalize()
                })
                .collect()
        };
        let (run, digests) = rayon::join(run, digests);
        let mut files = blake3::Hasher::new();
        for digest in &digests {
            files.update(digest.as_bytes());
        }
        files.update(format!("{:?}|{:?}", project.errors, project.unread).as_bytes());
        let paths = project.files.iter().map(|f| f.path.clone());
        Self {
            run,
            files: files.finalize(),
            file_digests: paths.zip(digests).collect(),
        }
    }
}

/// What a file of the cache holds, written in its header: a reader refuses a file of another kind.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
enum Kind {
    /// A pack: the key it was written for and the entries it names ([`Manifest`]).
    Manifest = 1,
    /// An entry, named by the digest of its body.
    Entry = 2,
}

/// `body` with its header: the magic, the format version, the kind, the body's length, and its
/// digest.
fn frame(kind: Kind, body: &[u8]) -> Vec<u8> {
    let sum = blake3::hash(body);
    [
        MAGIC,
        &FORMAT_VERSION.to_le_bytes(),
        &[kind as u8],
        &(body.len() as u64).to_le_bytes(),
        sum.as_bytes(),
        body,
    ]
    .concat()
}

/// The body of `bytes` and its digest, when they are a whole file of `kind` of this format: none
/// for another magic, version, or kind, a length other than the header's, or a changed byte.
fn unframe(kind: Kind, bytes: &[u8]) -> Option<(&[u8], blake3::Hash)> {
    let rest = bytes.strip_prefix(MAGIC)?;
    let (version, rest) = rest.split_first_chunk::<4>()?;
    let (written_kind, rest) = rest.split_first()?;
    let (len, rest) = rest.split_first_chunk::<8>()?;
    let (sum, body) = rest.split_first_chunk::<32>()?;
    let whole = u32::from_le_bytes(*version) == FORMAT_VERSION
        && *written_kind == kind as u8
        && u64::from_le_bytes(*len) == body.len() as u64;
    let digest = blake3::hash(body);
    (whole && digest.as_bytes() == sum).then_some((body, digest))
}

/// What a pack holds: the key it was written for (its name says the run part) and the entries it
/// names, the result first.
#[derive(Serialize, Deserialize)]
struct Manifest {
    run: String,
    files: String,
    entries: Vec<String>,
    /// The entry of the state the run's analysis left ([`RunState`]), when it was written.
    state: Option<String>,
}

/// What the analysis of one file left that a later run could take instead of analyzing the
/// file again: what the language server's engine holds of it once it has loaded the project.
/// What the check of the file found is in the run's state ([`StoredCheck`]), so the entries are
/// written while the rules run. Written as compressed MessagePack ([`encode`]). `S` is the
/// summary and `D` the declarations of pass 1 ([`FileEntryOf`]).
#[derive(Serialize, Deserialize)]
pub(crate) struct FileEntry<S, D> {
    /// The digest [`Key::of`] made of the file, or none for a module heki could not read.
    digest: Option<String>,
    /// Whether the file parsed. One that did not is a module heki knows nothing about, with no
    /// check.
    parsed: bool,
    /// Its summary with its final facts ([`StoredSummary`]). Its completed declarations are
    /// the summary's, and the declarations of its module are those of the file that owns the
    /// module name among the summaries. Pass 1 of them is projected from the completed ones
    /// (`DeclPasses::new`), as the engine's own edits do.
    summary: S,
    /// Whether the summary holds what it read of the declarations.
    summary_reads: Reads,
    /// Pass 1 of the declarations of its module, where it is not the projection of the
    /// completed ones ([`heki_effect::resolver::DeclPasses::of_passes`]).
    pass1: Option<D>,
    /// Whether it may patch `builtins`.
    patches_builtins: bool,
    /// The digest of the places other files' reports can show in it
    /// ([`heki_lsp::engine::shown_places_digest`]), for a file that parsed.
    shown_places: Option<u64>,
    /// What the help of contract reports can name of its functions
    /// ([`heki_rules::example_digest`]; 0 for none).
    example_digest: u64,
    /// The number of its functions.
    functions: usize,
    /// The modules its import statements may load ([`heki_rules::project::imported_modules`]).
    imported: Vec<[Option<String>; 2]>,
}

/// What the check of one file found, as a run's state holds it ([`FileAt`]).
#[derive(Serialize, Deserialize)]
struct StoredCheck<'a> {
    /// What the check read of the declarations, when that was recorded.
    reads: Option<Cow<'a, DeclKeys>>,
    /// Its reports after inline suppressions, before the baseline.
    diags: StoredDiags<'a>,
    /// Its heuristic reports of exact rules the selection withholds.
    withheld: StoredDiags<'a>,
    /// The slots of the allowance entries the check marked
    /// ([`heki_rules::allowance_uses::MarkedBy`]).
    marks: Vec<u32>,
}

/// What a part of a file's analysis read of the declarations of the project.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Reads {
    /// Not recorded: any change of the declarations may change the part, so a run taking the
    /// entry makes it again on any such change, and records what it reads then.
    Unknown,
    /// Recorded with the part: for the summary, its `decl_reads`.
    Recorded,
}

impl Reads {
    /// `Recorded` when what the part read is `known`, else `Unknown`.
    fn of(known: bool) -> Self {
        [Self::Unknown, Self::Recorded][usize::from(known)]
    }
}

/// A file's reports as an entry holds them ([`heki_diagnostics::stored`]): borrowed from the
/// run's result when written, owned when read.
pub(crate) enum StoredDiags<'a> {
    Borrowed(Vec<&'a Diagnostic>),
    Owned(Vec<Diagnostic>),
}

impl StoredDiags<'_> {
    fn into_owned(self) -> Vec<Diagnostic> {
        match self {
            Self::Borrowed(diags) => diags.into_iter().cloned().collect(),
            Self::Owned(diags) => diags,
        }
    }
}

impl Serialize for StoredDiags<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Borrowed(diags) => heki_diagnostics::stored::serialize_refs(diags, serializer),
            Self::Owned(diags) => heki_diagnostics::stored::serialize(diags, serializer),
        }
    }
}

impl<'de> Deserialize<'de> for StoredDiags<'_> {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        heki_diagnostics::stored::deserialize(deserializer).map(Self::Owned)
    }
}

/// A file's summary as an entry holds it. The final summary of a function that propagation
/// left as its local one is the local one ([`FileSummary::functions`]), so a local summary is
/// stored only where it differs from the final one.
#[derive(Serialize, Deserialize)]
pub(crate) struct StoredSummary<'a> {
    path: Cow<'a, Path>,
    module_name: Cow<'a, str>,
    content_hash: Cow<'a, str>,
    functions: Cow<'a, FxHashMap<FuncKey, Arc<EffectSummary>>>,
    /// The local summaries that differ from the final ones, and none for a function with a
    /// final summary and no local one.
    local_functions: Vec<(Cow<'a, FuncKey>, Option<Cow<'a, EffectSummary>>)>,
    call_sites: Cow<'a, [CallSite]>,
    reference_sites: Cow<'a, [CallSite]>,
    decls: Cow<'a, ModuleDecls>,
    decl_reads: Cow<'a, DeclKeys>,
    flows: Cow<'a, FxHashMap<FuncKey, FuncFlow>>,
    cache_flows: Cow<'a, FxHashMap<FuncKey, Vec<CacheFlow>>>,
    external_accesses: Cow<'a, FxHashMap<FuncKey, Vec<ExternalAccess>>>,
    unbound_calls: Cow<'a, FxHashMap<FuncKey, Vec<UnboundCall>>>,
    opt_in_tables: Option<Cow<'a, OptInTables>>,
}

impl<'a> StoredSummary<'a> {
    fn of(summary: &'a FileSummary) -> Self {
        // Every field, so that a new one of the summary is stored too.
        let FileSummary {
            path,
            module_name,
            content_hash,
            functions,
            local_functions,
            call_sites,
            reference_sites,
            decls,
            decl_reads,
            flows,
            cache_flows,
            external_accesses,
            unbound_calls,
            opt_in_tables,
        } = summary;
        let mut local: Vec<_> = (local_functions.iter())
            .filter(|(key, local)| {
                (functions.get(*key)).is_none_or(|f| !Arc::ptr_eq(f, local) && f != *local)
            })
            .map(|(key, local)| (Cow::Borrowed(key), Some(Cow::Borrowed(&**local))))
            .chain(
                (functions.keys())
                    .filter(|key| !local_functions.contains_key(*key))
                    .map(|key| (Cow::Borrowed(key), None)),
            )
            .collect();
        local.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        Self {
            path: Cow::Borrowed(path),
            module_name: Cow::Borrowed(module_name),
            content_hash: Cow::Borrowed(content_hash),
            functions: Cow::Borrowed(functions),
            local_functions: local,
            call_sites: Cow::Borrowed(call_sites),
            reference_sites: Cow::Borrowed(reference_sites),
            decls: Cow::Borrowed(decls),
            decl_reads: Cow::Borrowed(decl_reads),
            flows: Cow::Borrowed(flows),
            cache_flows: Cow::Borrowed(cache_flows),
            external_accesses: Cow::Borrowed(external_accesses),
            unbound_calls: Cow::Borrowed(unbound_calls),
            opt_in_tables: opt_in_tables.as_deref().map(Cow::Borrowed),
        }
    }

    /// The summary [`Self::of`] stored.
    fn into_summary(self) -> FileSummary {
        let functions = self.functions.into_owned();
        let mut local_functions = functions.clone();
        for (key, local) in self.local_functions {
            match local {
                Some(local) => {
                    local_functions.insert(key.into_owned(), Arc::new(local.into_owned()))
                }
                None => local_functions.remove(&*key),
            };
        }
        FileSummary {
            path: self.path.into_owned(),
            module_name: self.module_name.into_owned(),
            content_hash: self.content_hash.into_owned(),
            functions,
            local_functions,
            call_sites: self.call_sites.into_owned(),
            reference_sites: self.reference_sites.into_owned(),
            decls: Arc::new(self.decls.into_owned()),
            decl_reads: self.decl_reads.into_owned(),
            flows: self.flows.into_owned(),
            cache_flows: self.cache_flows.into_owned(),
            external_accesses: self.external_accesses.into_owned(),
            unbound_calls: self.unbound_calls.into_owned(),
            opt_in_tables: self.opt_in_tables.map(|t| Box::new(t.into_owned())),
        }
    }
}

/// `value` as an entry's body: MessagePack with fields and variants named by their positions
/// ([`packed`]) in an LZ4 frame. The module and class names repeat within an entry. The encoding
/// goes into the frame as it is made, a buffer at a time, so only the compressed body is held
/// whole.
fn encode(value: &impl Serialize) -> Option<Vec<u8>> {
    use lz4_flex::frame::{BlockMode, BlockSize, FrameEncoder, FrameInfo};
    // Each block refers back to the one before it, as one block over the whole body would.
    let info = (FrameInfo::new().block_size(BlockSize::Max64KB)).block_mode(BlockMode::Linked);
    let frame = FrameEncoder::with_frame_info(info, Vec::new());
    let buffered = std::io::BufWriter::with_capacity(1 << 16, frame);
    let frame = packed::write(buffered, value).ok()?.into_inner().ok()?;
    frame.finish().ok()
}

/// The value [`encode`] wrote into `body`. The frame is decompressed whole first: reading the
/// value from a slice costs less than reading it from the frame a few bytes at a time.
fn decode<T: DeserializeOwned>(body: &[u8]) -> Option<T> {
    use std::io::Read;
    let mut bytes = Vec::with_capacity(body.len() * 4);
    (lz4_flex::frame::FrameDecoder::new(body).read_to_end(&mut bytes)).ok()?;
    rmp_serde::from_slice(&bytes).ok()
}

/// What the analysis of a project left besides its files' entries.
#[derive(Serialize, Deserialize)]
pub(crate) struct RunState<'a> {
    /// The entry of each file of the index and what its check found, in path order.
    files: Vec<FileAt<'a>>,
    /// The entry holding the indexes the declarations derive from their modules
    /// ([`heki_effect::resolver::DeclPasses::derived`]).
    decls: String,
    /// The reports of the rules judged over the whole index, by rule and file
    /// ([`heki_rules::ProjectShared::reports_by_file`]).
    shared: Vec<Vec<SharedReports<'a>>>,
    /// The slots of the allowance entries the judgments over the whole index marked.
    shared_marks: Vec<u32>,
    /// The contract entries that name nothing in the project, when the run judges them: they
    /// read the index and the declarations only, so they stand while the judgments over the
    /// whole index do.
    unmatched: Option<Cow<'a, [UnmatchedEntry]>>,
    /// What the analysis read of the Python environment: a later run takes the state only
    /// while every path holds what it held.
    library: EnvironmentReads,
}

#[derive(Serialize, Deserialize)]
struct FileAt<'a> {
    path: PathBuf,
    entry: String,
    glance: Glance,
    /// What the check of the file found: nothing for a file that does not parse.
    check: StoredCheck<'a>,
}

/// What a later run reads of a file before its entry, to tell whether the edits since reach
/// more files than it may analyze again ([`restore::warm`]).
#[derive(Clone, Default, Serialize, Deserialize)]
struct Glance {
    /// The digest of the text the entry was made of, as the entry's; `None` for a module heki
    /// could not read.
    digest: Option<String>,
    /// The digest of pass 1 of the module's declarations ([`structure_digest`]): an edit that
    /// leaves it changes no declaration other files read through the module by name alone.
    structure: u64,
    /// The files whose summaries read the module's declarations ([`KeyKind::Module`]).
    readers: u32,
}

/// The digest of pass 1 of a module's declarations, the same for the same declarations;
/// 0 when they cannot be encoded.
fn structure_digest(decls: &ModuleDecls) -> u64 {
    let bytes = packed::write(Vec::new(), decls).unwrap_or_default();
    let hash = blake3::hash(&bytes);
    u64::from_le_bytes(
        hash.as_bytes()[..8]
            .try_into()
            .expect("a hash has 32 bytes"),
    )
}

/// The files whose summaries read each module of `index` by name ([`Glance::readers`]), counted
/// in one pass over what the summaries read.
fn readers_of(index: &heki_effect::ProjectIndex) -> FxHashMap<&str, u32> {
    let modules: FxHashMap<u64, &str> = (index.files.values())
        .map(|f| {
            let module = f.module_name.as_str();
            (DeclKeys::hash_of(KeyKind::Module, module), module)
        })
        .collect();
    (index.files.par_iter())
        .fold(
            FxHashMap::default,
            |mut counts: FxHashMap<&str, u32>, (_, f)| {
                let read = f.decl_reads.hashes().iter();
                for module in read.filter_map(|hash| modules.get(hash)) {
                    *counts.entry(*module).or_default() += 1;
                }
                counts
            },
        )
        .reduce(FxHashMap::default, |mut all, counts| {
            for (module, n) in counts {
                *all.entry(module).or_default() += n;
            }
            all
        })
}

#[derive(Serialize, Deserialize)]
struct SharedReports<'a> {
    path: Cow<'a, Path>,
    reports: StoredDiags<'a>,
}

/// A [`FileEntry`] borrowing the analysis it is written of.
type FileEntryOf<'a> = FileEntry<StoredSummary<'a>, Cow<'a, ModuleDecls>>;

/// What a run analyzing a project keeps of its analysis besides its result: an entry per file
/// of the index, and the state of the run.
pub(crate) struct Captured<'a> {
    files: Vec<CapturedFile<'a>>,
    /// The indexes the declarations derive from their modules ([`RunState::decls`]).
    decls: Kept<Cow<'a, DerivedPasses>>,
    state: RunState<'a>,
}

/// A file of [`Captured`]: its glance, its entry, and what its check found.
struct CapturedFile<'a> {
    path: PathBuf,
    glance: Glance,
    entry: Kept<Box<FileEntryOf<'a>>>,
    check: StoredCheck<'a>,
}

/// An entry a run keeps: one to write, or one written before, by name.
enum Kept<T> {
    New(T),
    Written(String),
}

/// A file's path, glance, and entry, as a run keeps them.
type KeptFile<'a> = (PathBuf, Glance, Kept<Box<FileEntryOf<'a>>>);

/// The entries of the files of a run's index, written while its rules ran
/// ([`Cache::write_entries`]).
pub(crate) struct WrittenEntries {
    /// Each file's path, glance, and the name of its entry, in path order.
    files: Vec<(PathBuf, Glance, String)>,
    /// The name of the entry holding the indexes the declarations derive from their modules.
    decls: String,
}

/// The entry of each file of `indexed` ([`Indexed::build_kept`]), with its glance, in path
/// order, made with the file digests of `key`. None for an index built otherwise.
fn entries_of<'a>(indexed: &'a Indexed, key: &Key) -> Option<Vec<KeptFile<'a>>> {
    let kept = indexed.kept.as_ref()?;
    let digests: FxHashMap<&Path, &blake3::Hash> = (key.file_digests.iter())
        .map(|(path, digest)| (path.as_path(), digest))
        .collect();
    let parsed: FxHashMap<&Path, &heki_rules::project::ParsedFile> = (indexed.project.files.iter())
        .map(|f| (f.path.as_path(), f))
        .collect();
    let pass1: FxHashMap<&str, &ModuleDecls> = (kept.pass1.iter())
        .map(|(name, decls)| (name.as_str(), &**decls))
        .collect();
    let mut paths: Vec<&PathBuf> = indexed.index.files.keys().collect();
    paths.sort_unstable();
    // The shown places of each parsed file, and the digest of pass 1 of its module: the one
    // kept apart, or the projection of its completed declarations.
    let digested: FxHashMap<&Path, (Option<u64>, u64)> = (paths.par_iter())
        .map(|path| {
            let summary = &indexed.index.files[*path];
            let places = (parsed.get(path.as_path()))
                .map(|f| heki_lsp::engine::shown_places_digest(summary, &f.source));
            let structure = match pass1.get(summary.module_name.as_str()) {
                Some(decls) => structure_digest(decls),
                None => structure_digest(&summary.decls.structural()),
            };
            (path.as_path(), (places, structure))
        })
        .collect();
    let readers = readers_of(&indexed.index);
    let owners = heki_rules::ExampleOwners::new(&indexed.project.env.cfg);
    let examples = (owners.as_ref())
        .map(|owners| heki_rules::example_digests(owners, &indexed.index))
        .unwrap_or_default();
    let files = (paths.into_iter())
        .map(|path| {
            let summary = &indexed.index.files[path];
            let file = parsed.get(path.as_path());
            let entry = FileEntry {
                digest: digests.get(path.as_path()).map(|d| d.to_hex().to_string()),
                parsed: file.is_some(),
                summary: StoredSummary::of(summary),
                // A kept run records what its summaries read, as the engine's load does.
                summary_reads: Reads::Recorded,
                pass1: (pass1.get(summary.module_name.as_str())).map(|d| Cow::Borrowed(*d)),
                patches_builtins: file.is_some_and(|f| f.patches_builtins()),
                shown_places: digested[path.as_path()].0,
                example_digest: examples.get(path.as_path()).copied().unwrap_or(0),
                functions: file.map_or(0, |f| f.analysis.ir.functions.len()),
                imported: (file.into_iter())
                    .flat_map(|f| heki_rules::project::imported_modules(f))
                    .collect(),
            };
            let glance = Glance {
                digest: entry.digest.clone(),
                structure: digested[path.as_path()].1,
                readers: readers
                    .get(summary.module_name.as_str())
                    .copied()
                    .unwrap_or(0),
            };
            (path.clone(), glance, Kept::New(Box::new(entry)))
        })
        .collect();
    Some(files)
}

/// Write the entries of `files` and `decls` that are not in `folder` yet, each body dropped
/// once written. None when an entry cannot be encoded or written, or when they would take more
/// than `max_bytes`. The entries written stay then: another run may have found them in `folder`
/// and named them in its state, and [`prune`] removes them once no pack names them.
fn write_entries(
    folder: &Path,
    mut files: Vec<KeptFile<'_>>,
    decls: Kept<Cow<'_, DerivedPasses>>,
    max_bytes: u64,
) -> Option<WrittenEntries> {
    use std::sync::atomic::{AtomicU64, Ordering};
    let total = AtomicU64::new(0);
    let write = |body: Vec<u8>| {
        let len = body.len() as u64;
        if total.fetch_add(len, Ordering::Relaxed) + len > max_bytes {
            return None;
        }
        write_entry(folder, &body).ok()
    };
    // The largest entries first, so that none of them starts last: one file can take as long
    // to encode as many others.
    files.sort_by_cached_key(|(_, _, entry)| {
        std::cmp::Reverse(match entry {
            Kept::New(entry) => entry.summary.functions.len() + entry.summary.call_sites.len(),
            Kept::Written(_) => 0,
        })
    });
    let (decls, named) = rayon::join(
        || match decls {
            Kept::New(decls) => write(encode(&decls)?),
            Kept::Written(name) => Some(name),
        },
        || {
            (files.into_par_iter())
                .map(|(path, glance, entry)| {
                    let entry = match entry {
                        Kept::New(entry) => entry,
                        Kept::Written(name) => return Some((path, glance, name)),
                    };
                    let body = encode(&entry)?;
                    drop(entry);
                    Some((path, glance, write(body)?))
                })
                .collect::<Option<Vec<_>>>()
        },
    );
    let mut files = named?;
    files.sort_unstable_by(|a, b| a.0.cmp(&b.0));
    Some(WrittenEntries {
        files,
        decls: decls?,
    })
}

impl<'a> Captured<'a> {
    /// What the run of `indexed` keeps besides the entries it wrote while its rules ran
    /// (`written`): what its checks `found` in each file. None when its judgments failed, an
    /// allowance was marked in no judgment, or a report is in no file of the index.
    pub(crate) fn of(
        indexed: &'a Indexed,
        found: &'a Findings,
        written: WrittenEntries,
    ) -> Option<Self> {
        let WrittenEntries { files, decls } = written;
        let kept = indexed.kept.as_ref()?;
        let shared = kept.shared.reports_by_file()?;
        // Marks made in no judgment belong to no file, so the run keeps no state.
        let mut marked = match &indexed.allowance_uses {
            Some(uses) => uses.marked_by()?,
            None => heki_rules::allowance_uses::MarkedBy::default(),
        };
        let by_file = |diags: &'a [Diagnostic]| {
            let mut out: FxHashMap<&'a Path, Vec<&'a Diagnostic>> = FxHashMap::default();
            for d in diags {
                out.entry(d.path.as_path()).or_default().push(d);
            }
            out
        };
        let (mut diags, mut withheld) = (by_file(&found.diags), by_file(&found.withheld));
        let files = (files.into_iter())
            .map(|(path, glance, name)| {
                let take = |diags: &mut FxHashMap<&Path, Vec<&'a Diagnostic>>| {
                    StoredDiags::Borrowed(diags.remove(path.as_path()).unwrap_or_default())
                };
                let check = StoredCheck {
                    reads: None,
                    diags: take(&mut diags),
                    withheld: take(&mut withheld),
                    marks: marked.files.remove(&path).unwrap_or_default(),
                };
                let entry = Kept::Written(name);
                CapturedFile {
                    path,
                    glance,
                    entry,
                    check,
                }
            })
            .collect();
        // A report in no file of the index has no entry to hold it: the run keeps no state,
        // and a later run analyzes the whole project.
        (diags.is_empty() && withheld.is_empty()).then_some(())?;
        let shared = (shared.into_iter())
            .map(|lists| {
                (lists.into_iter())
                    .map(|(path, reports)| SharedReports {
                        path: Cow::Borrowed(path),
                        reports: StoredDiags::Borrowed(reports.iter().collect()),
                    })
                    .collect()
            })
            .collect();
        let state = RunState {
            files: Vec::new(),
            decls: String::new(),
            shared,
            shared_marks: marked.shared,
            unmatched: found.unmatched_entries.as_deref().map(Cow::Borrowed),
            library: library_reads(indexed.project.env.kb.environment.as_deref()),
        };
        Some(Self {
            files,
            decls: Kept::Written(decls),
            state,
        })
    }

    /// Write the entries of the files that are not in `folder` yet, then the state naming them
    /// with what each file's check found. The state's entry and the files' entries, or none
    /// when an entry cannot be encoded or written, or when they would take more than
    /// `max_bytes`.
    fn write(self, folder: &Path, max_bytes: u64) -> Option<(String, Vec<String>)> {
        let Self {
            files,
            decls,
            state,
        } = self;
        let mut checks: FxHashMap<PathBuf, StoredCheck<'a>> = FxHashMap::default();
        let mut entries = Vec::with_capacity(files.len());
        for file in files {
            checks.insert(file.path.clone(), file.check);
            entries.push((file.path, file.glance, file.entry));
        }
        let WrittenEntries { files, decls } = write_entries(folder, entries, decls, max_bytes)?;
        let names = (files.iter().map(|(_, _, name)| name.clone()))
            .chain([decls.clone()])
            .collect();
        let files: Option<Vec<FileAt<'a>>> = (files.into_iter())
            .map(|(path, glance, entry)| {
                let check = checks.remove(&path)?;
                Some(FileAt {
                    path,
                    entry,
                    glance,
                    check,
                })
            })
            .collect();
        let state = RunState {
            files: files?,
            decls,
            ..state
        };
        let state = write_entry(folder, &encode(&state)?).ok()?;
        Some((state, names))
    }
}

/// What the library types of a run read of the Python `environment` it loaded.
pub(crate) fn library_reads(environment: Option<&dyn EnvironmentRows>) -> EnvironmentReads {
    environment.map(EnvironmentRows::reads).unwrap_or_default()
}

/// Only what [`prune`] reads of a manifest.
#[derive(Deserialize)]
struct Named {
    entries: Vec<String>,
}

/// The cache folder of a run.
pub(crate) struct Cache {
    root: PathBuf,
}

impl Cache {
    /// The cache a run reads and writes: `--cache-dir` (or `HEKI_CACHE_DIR`), else `cache-dir`
    /// of the configuration, relative to the project root, else `.heki_cache` in the project
    /// root. None with `--no-cache` (or `HEKI_NO_CACHE`).
    pub(crate) fn of(args: &CacheArgs, env: &ProjectEnv<CatalogInputs>) -> Option<Self> {
        let used = !args.no_cache;
        let root = Self::root_of(&args.dir, &env.root, &env.cfg);
        used.then_some(Self { root })
    }

    /// The cache folder of the project at `root` with the configuration `cfg`: the folder
    /// `args` names, else `cache-dir` of `cfg` relative to `root`, else `.heki_cache` in `root`.
    fn root_of(args: &CacheDirArgs, root: &Path, cfg: &HekiConfig) -> PathBuf {
        (args.cache_dir.clone())
            .or_else(|| cfg.cache_dir.as_ref().map(|dir| root.join(dir)))
            .unwrap_or_else(|| root.join(CACHE_DIR_NAME))
    }

    fn folder(&self) -> PathBuf {
        self.root.join(FORMAT_VERSION.to_string())
    }

    fn pack(&self, key: &Key) -> PathBuf {
        self.folder().join(format!("{}.pack", key.run.to_hex()))
    }

    /// The pack of `key` with the entry it names. None when there is none, when either is
    /// truncated, changed, or of another kind or format, when the pack is of another key, or
    /// when a path of the Python environment its result read no longer holds what it held.
    pub(crate) fn read<T: DeserializeOwned>(&self, key: &Key) -> Option<Pack<T>> {
        let path = self.pack(key);
        let bytes = std::fs::read(&path).ok()?;
        let (body, _) = unframe(Kind::Manifest, &bytes)?;
        let manifest: Manifest = serde_json::from_slice(body).ok()?;
        let ours = manifest.run == key.run.to_hex().as_str()
            && manifest.files == key.files.to_hex().as_str();
        let result = manifest.entries.first().filter(|_| ours)?;
        let pack: Pack<T> = serde_json::from_slice(&read_entry(&self.folder(), result)?).ok()?;
        let held = pack.library.hold();
        if held {
            used_now(&path);
        }
        held.then_some(pack)
    }

    /// The version folder, made with the markers of the cache when the cache has no folder yet.
    fn made_folder(&self) -> std::io::Result<PathBuf> {
        // The markers go only into a folder heki makes: in a folder that exists (the project
        // root, a build folder) they would hide its files from Git, heki, and backups.
        let made = !self.root.exists();
        let folder = self.folder();
        std::fs::create_dir_all(&folder)?;
        if made {
            std::fs::write(self.root.join(".gitignore"), GITIGNORE)?;
            std::fs::write(self.root.join("CACHEDIR.TAG"), CACHEDIR_TAG)?;
        }
        Ok(folder)
    }

    /// Write the entry of each file of `indexed` ([`Indexed::build_kept`]) that is not in the
    /// cache yet, the file digests being `key`'s. The entries hold the analysis alone, so a run
    /// writes them while its rules run, and after them the state that names them with what
    /// the checks found ([`Captured::of`]). None for an index built otherwise, and when the
    /// entries cannot be written: the run then keeps no state.
    pub(crate) fn write_entries(&self, indexed: &Indexed, key: &Key) -> Option<WrittenEntries> {
        let files = entries_of(indexed, key)?;
        let decls = Kept::New(Cow::Borrowed(indexed.kept.as_ref()?.derived.as_ref()?));
        write_entries(&self.made_folder().ok()?, files, decls, MAX_BYTES)
    }

    /// Write `result`, what the run made of the analysis of a project with the file `errors`,
    /// having read `library` of the Python environment for its library types, as the pack of
    /// `key`, with one warning when it cannot be written: the run's output and exit code stay as
    /// they are. `captured`, what the analysis left for later runs, is written with it when
    /// given. A state that cannot be written leaves the pack without one.
    pub(crate) fn write<T: Serialize>(
        &self,
        key: &Key,
        errors: &[FileError],
        library: EnvironmentReads,
        (result, captured): (T, Option<Captured<'_>>),
        format: OutputFormat,
    ) {
        let syntax_errors = (errors.iter())
            .filter(|e| e.kind == FileErrorKind::Syntax)
            .cloned()
            .collect();
        let pack = Pack {
            syntax_errors,
            result,
            library,
        };
        if let Err(e) = self.try_write(key, &pack, captured) {
            log!(
                format,
                "warning: heki could not write its cache at `{}`: {e}",
                self.root.display()
            );
        }
    }

    fn try_write(
        &self,
        key: &Key,
        found: &impl Serialize,
        captured: Option<Captured<'_>>,
    ) -> std::io::Result<()> {
        let folder = self.made_folder()?;
        let result = write_entry(&folder, &serde_json::to_vec(found)?)?;
        // The entries go first: a pack names only entries that are on the disk.
        let state = captured.and_then(|captured| captured.write(&folder, MAX_BYTES));
        let mut entries = vec![result];
        let state = state.map(|(state, files)| {
            entries.push(state.clone());
            entries.extend(files);
            state
        });
        let manifest = Manifest {
            run: key.run.to_hex().to_string(),
            files: key.files.to_hex().to_string(),
            entries,
            state,
        };
        let body = serde_json::to_vec(&manifest)?;
        write_aside_then_rename(&self.pack(key), &frame(Kind::Manifest, &body))?;
        prune(&folder, MAX_PACKS, MAX_BYTES);
        Ok(())
    }
}

/// The path of the entry named `name` in the version folder `folder`.
fn entry_path(folder: &Path, name: &str) -> PathBuf {
    folder.join(ENTRIES).join(&name[..2]).join(name)
}

/// The body of the entry named `name`, when it is whole and its digest is its name. A damaged
/// entry stays where it is: another run that read it may have written it again since. The run
/// that misses it writes it again ([`write_entry`]).
fn read_entry(folder: &Path, name: &str) -> Option<Vec<u8>> {
    if !is_entry(name) {
        return None;
    }
    let bytes = std::fs::read(entry_path(folder, name)).ok()?;
    let (body, digest) = unframe(Kind::Entry, &bytes)?;
    (digest.to_hex().as_str() == name).then(|| body.to_vec())
}

/// Write `body` as an entry of the version folder `folder`, named by its digest, unless the
/// entry is there with these bytes: two runs writing one entry write the same bytes. An entry
/// found there is marked used now: [`prune`] then keeps it for the pack that will name it, however
/// long ago it was written (an edit undone).
fn write_entry(folder: &Path, body: &[u8]) -> std::io::Result<String> {
    let name = blake3::hash(body).to_hex().to_string();
    let path = entry_path(folder, &name);
    let framed = frame(Kind::Entry, body);
    if std::fs::read(&path).is_ok_and(|held| held == framed) {
        used_now(&path);
        return Ok(name);
    }
    std::fs::create_dir_all(path.parent().expect("an entry is in a subfolder"))?;
    write_aside_then_rename(&path, &framed)?;
    Ok(name)
}

/// Write `bytes` to a new file beside `path`, then rename it to `path`, so that a reader finds
/// the old file or the whole new one, and runs writing at once each write a file of their own.
/// Nothing is synced to the disk: a file a crash cut short fails its header's length or digest,
/// which reads as a miss.
fn write_aside_then_rename(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    use std::sync::atomic::{AtomicU64, Ordering};
    static WRITES: AtomicU64 = AtomicU64::new(0);
    let n = WRITES.fetch_add(1, Ordering::Relaxed);
    let name = path
        .file_name()
        .expect("a cache file has a name")
        .to_string_lossy();
    let aside = path.with_file_name(format!("{name}.{}-{n}.tmp", std::process::id()));
    let written = heki_ast::create_private(&aside)
        .and_then(|mut file| file.write_all(bytes))
        .and_then(|()| std::fs::rename(&aside, path));
    if written.is_err() {
        let _ = std::fs::remove_file(&aside);
    }
    written
}

/// Mark the pack or the entry at `path` used now: [`prune`] removes the least recently used packs
/// first, and an entry no pack names once it was last used longer ago than [`GRACE`]. A cache
/// that cannot be written keeps its times.
fn used_now(path: &Path) {
    if let Ok(file) = std::fs::File::options().write(true).open(path) {
        let _ = file.set_modified(SystemTime::now());
    }
}

/// Remove the packs of `folder` past `max_packs`, and past `max_bytes` together with the entries
/// they name, the least recently used first. Then remove the entries no pack names and the files
/// written aside, once they are older than [`GRACE`]. A pack that cannot be read is removed.
fn prune(folder: &Path, max_packs: usize, max_bytes: u64) {
    let mut packs: Vec<(SystemTime, u64, PathBuf)> = (std::fs::read_dir(folder).into_iter())
        .flatten()
        .flatten()
        // Only heki's own packs, named by a key: a `cache-dir` naming a folder that exists may
        // hold other files.
        .filter(|entry| entry.file_name().to_str().is_some_and(is_pack))
        .filter_map(|entry| {
            let meta = entry.metadata().ok()?;
            Some((meta.modified().ok()?, meta.len(), entry.path()))
        })
        .collect();
    packs.sort_by_key(|(used, _, _)| std::cmp::Reverse(*used));
    let named = |path: &Path| -> Option<Vec<String>> {
        let bytes = std::fs::read(path).ok()?;
        let (body, _) = unframe(Kind::Manifest, &bytes)?;
        serde_json::from_slice::<Named>(body)
            .ok()
            .map(|n| n.entries)
    };
    let mut kept_entries: FxHashSet<String> = FxHashSet::default();
    let (mut kept, mut kept_bytes) = (0, 0);
    for (_, len, path) in packs {
        let Some(entries) = named(&path) else {
            let _ = std::fs::remove_file(&path);
            continue;
        };
        let added: u64 = (entries.iter())
            .filter(|name| is_entry(name) && !kept_entries.contains(*name))
            .filter_map(|name| std::fs::metadata(entry_path(folder, name)).ok())
            .map(|meta| meta.len())
            .sum();
        if kept < max_packs && kept_bytes + len + added <= max_bytes {
            kept += 1;
            kept_bytes += len + added;
            kept_entries.extend(entries);
        } else {
            let _ = std::fs::remove_file(path);
        }
    }
    let old = |entry: &std::fs::DirEntry| {
        (entry.metadata().and_then(|m| m.modified()))
            .is_ok_and(|t| t.elapsed().is_ok_and(|age| age > GRACE))
    };
    for entry in (std::fs::read_dir(folder).into_iter()).flatten().flatten() {
        let aside = entry.file_name().to_str().is_some_and(is_aside);
        if aside && old(&entry) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
    let shards = (std::fs::read_dir(folder.join(ENTRIES)).into_iter())
        .flatten()
        .flatten();
    for shard in shards.filter(|s| s.file_name().to_str().is_some_and(is_shard)) {
        for entry in (std::fs::read_dir(shard.path()).into_iter())
            .flatten()
            .flatten()
        {
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            let unnamed = is_entry(name) && !kept_entries.contains(name);
            if (unnamed || is_aside(name)) && old(&entry) {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
}

/// Whether `name` is the name of a pack: its key in hexadecimal, then `.pack`.
fn is_pack(name: &str) -> bool {
    name.strip_suffix(".pack").is_some_and(is_digest)
}

/// Whether `name` is the name of an entry: the digest of its body in hexadecimal.
fn is_entry(name: &str) -> bool {
    is_digest(name)
}

fn is_digest(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Whether `name` is the name of a subfolder of the entries: two hexadecimal digits.
fn is_shard(name: &str) -> bool {
    name.len() == 2 && name.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Whether `name` is the name of a file a run was writing aside: the pack's or the entry's,
/// `.<pid>-<count>.tmp`; or, as earlier versions wrote them, the pack's `.<pid>.tmp`, or
/// `.heki-<pid>-<count>.tmp`.
fn is_aside(name: &str) -> bool {
    let Some(name) = name.strip_suffix(".tmp") else {
        return false;
    };
    let numbered = |text: &str| {
        text.split_once('-')
            .is_some_and(|(pid, n)| is_number(pid) && is_number(n))
    };
    let written = |file: &str| is_pack(file) || is_entry(file);
    let ours = name
        .rsplit_once('.')
        .is_some_and(|(file, pid)| written(file) && (is_number(pid) || numbered(pid)));
    ours || name.strip_prefix(".heki-").is_some_and(numbered)
}

fn is_number(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit())
}

/// Whether heki made the folder `cache`: it holds the tag heki writes only into a folder it
/// creates, or the bare signature with heki's `.gitignore`, the markers of the caches made
/// before the tag named heki.
fn made_by_heki(cache: &Path) -> bool {
    let text = |name| std::fs::read_to_string(cache.join(name)).ok();
    match text("CACHEDIR.TAG").as_deref() {
        Some(CACHEDIR_TAG) => true,
        Some(CACHEDIR_SIGNATURE) => text(".gitignore").as_deref() == Some(GITIGNORE),
        _ => false,
    }
}

/// Whether `entry` of a folder heki made is one of the markers heki wrote there.
fn is_marker(entry: &std::fs::DirEntry) -> bool {
    let name = entry.file_name();
    name == "CACHEDIR.TAG"
        || (name == ".gitignore"
            && std::fs::read_to_string(entry.path()).is_ok_and(|text| text == GITIGNORE))
}

/// Remove the packs, the entries, and the files written aside in the version folder `folder`,
/// and each folder when nothing else is in it. The other entries, which heki did not write, are
/// returned.
fn remove_packs(folder: &Path) -> Result<Vec<PathBuf>> {
    remove_written(folder, |entry, name| {
        Ok(if entry.file_type()?.is_dir() {
            (name == ENTRIES).then_some(Written::Folder(remove_entries))
        } else {
            (is_pack(name) || is_aside(name)).then_some(Written::File)
        })
    })
}

/// [`remove_packs`] in the folder of the entries.
fn remove_entries(folder: &Path) -> Result<Vec<PathBuf>> {
    remove_written(folder, |entry, name| {
        Ok(
            (entry.file_type()?.is_dir() && is_shard(name))
                .then_some(Written::Folder(remove_shard)),
        )
    })
}

/// [`remove_packs`] in a subfolder of the entries.
fn remove_shard(folder: &Path) -> Result<Vec<PathBuf>> {
    remove_written(folder, |entry, name| {
        let file = entry.file_type()?.is_file() && (is_entry(name) || is_aside(name));
        Ok(file.then_some(Written::File))
    })
}

/// What heki wrote in a folder: a file, or a folder whose own files the function removes.
enum Written {
    File,
    Folder(fn(&Path) -> Result<Vec<PathBuf>>),
}

/// Remove what `written` says heki wrote in `folder`, and `folder` when nothing else is in it;
/// the other entries are returned.
fn remove_written(
    folder: &Path,
    written: impl Fn(&std::fs::DirEntry, &str) -> std::io::Result<Option<Written>>,
) -> Result<Vec<PathBuf>> {
    let mut kept = Vec::new();
    for entry in std::fs::read_dir(folder)? {
        let entry = entry?;
        let name = entry.file_name();
        let found = name
            .to_str()
            .map(|name| written(&entry, name))
            .transpose()?
            .flatten();
        match found {
            Some(Written::File) => std::fs::remove_file(entry.path())?,
            Some(Written::Folder(remove)) => kept.extend(remove(&entry.path())?),
            None => kept.push(entry.path()),
        }
    }
    if kept.is_empty() {
        std::fs::remove_dir(folder)?;
    }
    Ok(kept)
}

/// `heki clean`: remove what heki wrote in the cache folder of a run in the working directory
/// ([`Cache::root_of`]), and the folder when nothing else is in it. A folder heki did not make
/// ([`made_by_heki`]) is left as it is; in one it made, only the version folders' packs and the
/// files written aside go, with the markers and the folder once nothing else is left.
pub(crate) fn clean(args: &CleanArgs) -> Result<ExitCode> {
    let options = ProjectOptions {
        config: args.config.as_deref(),
        ..ProjectOptions::default()
    };
    let (root, _, cfg) = options.settings()?;
    let link = Cache::root_of(&args.dir, &root, &cfg);
    let styles = crate::color::stderr_styles(args.color.color);
    let shown = |path: &Path| styles.path_text(crate::check::shown_text(path)).to_string();
    if !link.is_dir() {
        return Ok(ExitCode::SUCCESS);
    }
    // A link to a cache moved elsewhere is followed once; the link is the user's and stays.
    let cache = if link.is_symlink() {
        std::fs::canonicalize(&link)?
    } else {
        link.clone()
    };
    if !made_by_heki(&cache) {
        eprintln!(
            "Not removing {}: heki did not make this folder (it has no CACHEDIR.TAG of heki)",
            shown(&cache)
        );
        return Ok(ExitCode::SUCCESS);
    }
    if cache == link {
        eprintln!("Removing cache at: {}", shown(&cache));
    } else {
        eprintln!(
            "Removing cache at: {} (linked from {})",
            shown(&cache),
            shown(&link)
        );
    }
    let (mut kept, mut markers) = (Vec::new(), Vec::new());
    for entry in std::fs::read_dir(&cache)? {
        let entry = entry?;
        let version_folder =
            entry.file_type()?.is_dir() && entry.file_name().to_str().is_some_and(is_number);
        if is_marker(&entry) {
            markers.push(entry.path());
        } else if version_folder {
            kept.extend(remove_packs(&entry.path())?);
        } else {
            kept.push(entry.path());
        }
    }
    // The markers stay with what heki did not write: the folder is still the cache of the
    // project, and the next `heki check` writes into it without marking it again.
    if kept.is_empty() {
        for marker in markers {
            std::fs::remove_file(marker)?;
        }
        std::fs::remove_dir(&cache)?;
    }
    kept.sort();
    for path in kept {
        eprintln!(
            "Kept {}{}",
            shown(&path),
            styles.dim(": heki did not write it")
        );
    }
    Ok(ExitCode::SUCCESS)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    /// The serialized layout of every type a file of the cache stores, as a text that changes
    /// whenever one of their layouts does.
    fn traced_layout() -> String {
        use serde_reflection::{Tracer, TracerConfig};
        let mut tracer = Tracer::new(TracerConfig::default());
        tracer.trace_simple_type::<Manifest>().unwrap();
        tracer.trace_simple_type::<Pack<Findings>>().unwrap();
        // A summary cannot be traced here: a test of a summary's facts is stored untagged
        // (`deserialize_any`), and its declarations, as those of pass 1 and the indexes derived
        // from them ([`RunState::decls`]), hold enums of private modules. The entry is traced
        // around them, and the run key, which holds the executable, keeps them from being read
        // by another build.
        #[derive(Deserialize)]
        struct UntracedSummary;
        #[derive(Deserialize)]
        struct UntracedDecls;
        tracer
            .trace_simple_type::<FileEntry<UntracedSummary, UntracedDecls>>()
            .unwrap();
        tracer.trace_simple_type::<Reads>().unwrap();
        tracer.trace_simple_type::<RunState<'_>>().unwrap();
        // `Pack` is traced with one result: the generic container has one layout.
        tracer.trace_simple_type::<Printed>().unwrap();
        // Each enum the types hold is traced on its own, so that every variant is: an enum
        // missing here fails `registry` (`MissingVariants`) until it is added.
        tracer
            .trace_simple_type::<heki_diagnostics::Certainty>()
            .unwrap();
        tracer
            .trace_simple_type::<heki_diagnostics::Consequence>()
            .unwrap();
        tracer.trace_simple_type::<heki_env::Severity>().unwrap();
        tracer.trace_simple_type::<heki_kb::Seen>().unwrap();
        tracer
            .trace_simple_type::<heki_diagnostics::stored::StoredSite>()
            .unwrap();
        tracer
            .trace_simple_type::<heki_diagnostics::ReadAccess>()
            .unwrap();
        tracer
            .trace_simple_type::<heki_ast::text::stored::StoredText>()
            .unwrap();
        tracer.trace_simple_type::<heki_ast::text::Piece>().unwrap();
        let registry = tracer.registry().unwrap();
        serde_json::to_string(&registry).unwrap()
    }

    /// A change of a stored type's layout needs a new format version: the last line of
    /// [`FORMATS`] must be the current version with the current layout, and no version may be
    /// listed twice, so the fingerprint of a shipped version never changes.
    #[test]
    fn cache_format_moves_with_the_stored_types() {
        let fingerprint = blake3::hash(traced_layout().as_bytes())
            .to_hex()
            .to_string();
        let lines: Vec<(u32, &str)> = (FORMATS.lines())
            .map(|line| {
                let (version, fingerprint) = line.split_once(' ').unwrap();
                (version.parse().unwrap(), fingerprint)
            })
            .collect();
        let versions: Vec<u32> = lines.iter().map(|(v, _)| *v).collect();
        assert!(
            versions.windows(2).all(|w| w[0] < w[1]),
            "each line of cache_formats.txt names a new, higher version: {versions:?}"
        );
        let next = FORMAT_VERSION + 1;
        assert_eq!(
            lines.last().copied(),
            Some((FORMAT_VERSION, fingerprint.as_str())),
            "a stored type changed its layout: raise FORMAT_VERSION and add the line `{next} {fingerprint}` to cache_formats.txt",
        );
    }

    /// Pairs of different values of the leaf of `schema` (the configuration schema, every table
    /// inlined), the likeliest first. None when it is a table or a list of tables. A string may
    /// have to name something (`MODULE.NAME`), so dotted names are tried too.
    fn values(schema: &Value) -> Vec<(Value, Value)> {
        let words: Vec<Value> = match schema.get("enum") {
            Some(Value::Array(words)) => words.clone(),
            _ => branches(schema)
                .iter()
                .filter_map(|b| b.get("const").cloned())
                .collect(),
        };
        if !words.is_empty() {
            return match words.as_slice() {
                [a, b, ..] => vec![(a.clone(), b.clone())],
                _ => Vec::new(),
            };
        }
        let types: Vec<&str> = match schema.get("type") {
            Some(Value::String(t)) => vec![t.as_str()],
            Some(Value::Array(ts)) => ts.iter().filter_map(Value::as_str).collect(),
            _ => Vec::new(),
        };
        match types.first().copied() {
            Some("boolean") => vec![(json!(true), json!(false))],
            Some("integer") => vec![(json!(1), json!(2))],
            Some("number") => vec![(json!(0.25), json!(0.5))],
            // A reference to a group (`@name`): the walk sets none ([`UNSET`]).
            Some("string") if schema.get("pattern") == Some(&json!("^@")) => Vec::new(),
            Some("string") => vec![(json!("m.a"), json!("m.b")), (json!("a"), json!("b"))],
            Some("array") => (schema.get("items").map(values).into_iter().flatten())
                .map(|(a, b)| (json!([a]), json!([b])))
                .collect(),
            _ => Vec::new(),
        }
    }

    /// A value `schema` accepts, with every required key of a table set.
    fn sample(schema: &Value) -> Value {
        if let Some((a, _)) = values(schema).into_iter().next() {
            return a;
        }
        if let Some(props) = schema.get("properties") {
            let required = |s: &Value| -> Vec<String> {
                (s.get("required")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten())
                .filter_map(|n| n.as_str().map(str::to_owned))
                .collect()
            };
            let mut names = required(schema);
            names.extend(branches(schema).first().map(required).unwrap_or_default());
            let mut table = serde_json::Map::new();
            for name in names {
                table.insert(name.clone(), sample(&props[name.as_str()]));
            }
            // A function or class table names the modules it looks in.
            if props.get("modules").is_some() {
                table.insert("modules".to_owned(), json!(["m"]));
            }
            return Value::Object(table);
        }
        if let Some(branch) = branches(schema).first() {
            return sample(branch);
        }
        match schema.get("type").and_then(Value::as_str) {
            Some("array") => json!([sample(&schema["items"])]),
            _ => json!({}),
        }
    }

    fn branches(schema: &Value) -> Vec<Value> {
        ["anyOf", "oneOf"]
            .iter()
            .filter_map(|k| schema.get(*k).and_then(Value::as_array))
            .flatten()
            .cloned()
            .collect()
    }

    /// The tables a key of `schema` can be set in: the table with its required keys, and one
    /// that reads the rows of a source (a key of the row form needs both).
    fn tables(schema: &Value) -> Vec<Value> {
        let table = sample(schema);
        let mut out = vec![table.clone()];
        if schema.pointer("/properties/source").is_some() {
            let mut rows = table;
            rows["source"] = json!("m.ROWS");
            if schema.pointer("/properties/methods").is_some() {
                rows["methods"] = json!({ "field": "name" });
            }
            out.push(rows);
        }
        out
    }

    /// The documents that set a leaf key: pairs of whole configurations that differ in its value
    /// only, any of which shows the key.
    type Candidates = Vec<(Value, Value)>;

    /// Every leaf key of `schema` under `path`, with its [`Candidates`] (`wrap` puts a value of
    /// `schema` where `path` names it in each whole configuration it can be in).
    fn leaves(
        schema: &Value,
        path: &str,
        wrap: &dyn Fn(Value) -> Vec<Value>,
        out: &mut Vec<(String, Candidates)>,
    ) {
        let pairs = values(schema);
        if !pairs.is_empty() {
            let mut candidates = Vec::new();
            for (a, b) in pairs {
                candidates.extend(wrap(a).into_iter().zip(wrap(b)));
            }
            out.push((path.to_owned(), candidates));
            return;
        }
        // A branch that only names required keys constrains the table, it is not a form of it.
        let forms: Vec<Value> = (branches(schema).into_iter())
            .filter(|b| {
                b.as_object()
                    .is_none_or(|b| b.keys().any(|k| k != "required"))
            })
            .collect();
        for (i, branch) in forms.iter().enumerate() {
            leaves(branch, &format!("{path}<{i}>"), wrap, out);
        }
        let props = schema.get("properties");
        let free = schema.get("additionalProperties").filter(|v| v.is_object());
        let item = (schema.get("type").and_then(Value::as_str) == Some("array"))
            .then(|| schema.get("items"))
            .flatten();
        if forms.is_empty() && props.is_none() && free.is_none() && item.is_none() {
            // A leaf the walk cannot set has no candidates, so it fails until it learns a pair
            // or a reason in `UNSET`.
            let form = if schema.get("$ref").is_some() {
                "$ref"
            } else {
                path
            };
            if !UNSET.iter().any(|(p, _)| *p == form) {
                out.push((path.to_owned(), Vec::new()));
            }
            return;
        }
        if let Some(Value::Object(props)) = props {
            for (name, prop) in props {
                let wrap_prop = |value: Value| -> Vec<Value> {
                    (tables(schema).into_iter())
                        .flat_map(|mut table| {
                            table[name.as_str()] = value.clone();
                            wrap(table)
                        })
                        .collect()
                };
                leaves(prop, &format!("{path}.{name}"), &wrap_prop, out);
            }
        }
        if let Some(value) = free {
            let wrap_key = |v: Value| wrap(json!({ "k": v }));
            leaves(value, &format!("{path}.*"), &wrap_key, out);
        }
        if let Some(item) = item {
            let wrap_item = |v: Value| wrap(json!([v]));
            leaves(item, &format!("{path}[]"), &wrap_item, out);
        }
    }

    /// The leaves the walk cannot set, by path or by form, each with why their keys are shown
    /// elsewhere.
    const UNSET: &[(&str, &str)] = &[
        (
            "$ref",
            "a table that holds itself: its keys are walked where the schema first inlines it",
        ),
        (
            ".lint.inline-suppressions<1>.deny<0>",
            "the one word `\"all\"`: the list form beside it sets the key",
        ),
        (
            ".import-boundaries[].ignored-imports[]<0>",
            "a group: the folded configuration, which the key reads, holds the group's pairs",
        ),
        (
            ".import-boundaries-defaults.ignored-imports[]<0>",
            "a group: the folded configuration, which the key reads, holds the group's pairs",
        ),
    ];

    /// The leaf keys in `found` none of whose candidates `key` reads as two different keys, each
    /// with why: both documents give one key, or `key` refuses one of them.
    fn unshown(
        found: Vec<(String, Candidates)>,
        key: &dyn Fn(&Value) -> Result<Vec<u8>, String>,
    ) -> Vec<String> {
        let mut failures = Vec::new();
        for (path, candidates) in found {
            if candidates.is_empty() {
                failures.push(format!("{path}: the walk cannot set it"));
                continue;
            }
            let mut errors = Vec::new();
            let shown = candidates.iter().any(|(a, b)| match (key(a), key(b)) {
                (Ok(a), Ok(b)) => {
                    if a == b {
                        errors.push("two values give one key".to_owned());
                    }
                    a != b
                }
                (Err(e), _) | (_, Err(e)) => {
                    errors.push(e);
                    false
                }
            });
            if !shown {
                failures.push(format!("{path}: {}", errors.join("; ")));
            }
        }
        failures
    }

    /// Every key of the configuration, set to two values in turn, gives two keys: a key added to
    /// the configuration is part of the key of the cache without a list to keep up to date. A
    /// key whose two values the schema cannot give fails here until the test learns a pair.
    #[test]
    fn every_configuration_key_is_part_of_the_cache_key() {
        let schema = heki_env::config_schema("config", "config");
        let mut found = Vec::new();
        leaves(&schema, "", &|v| vec![v], &mut found);
        assert!(found.len() > 100, "the walk reached {} keys", found.len());
        let key = |doc: &Value| {
            serde_json::from_value::<HekiConfig>(doc.clone())
                .map(|config| canonical_config(&config))
                .map_err(|e| e.to_string())
        };
        let failures = unshown(found, &key);
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }

    /// The walk reads a type given as a list, fills a required list of tables and a required
    /// free table, and passes over a branch that only names required keys and a table that holds
    /// itself. A key whose two values give one key, whose document is refused, or that the walk
    /// cannot set (a free table) is named with why.
    #[test]
    fn the_walk_reads_every_schema_form_and_names_the_keys_it_cannot_show() {
        let schema = json!({
            "type": "object",
            "properties": {
                "name": { "type": ["string", "null"] },
                "count": { "type": "integer" },
                "rows": {
                    "type": "object",
                    "required": ["items", "extra"],
                    "properties": {
                        "items": {
                            "type": "array",
                            "items": {
                                "type": "object",
                                "required": ["id"],
                                "properties": { "id": { "type": "integer" } }
                            }
                        },
                        "extra": { "type": "object" },
                        "flag": { "type": "boolean" },
                        "inner": { "$ref": "#/$defs/Rows" }
                    },
                    "anyOf": [{ "required": ["items"] }, { "required": ["flag"] }]
                }
            }
        });
        let mut found = Vec::new();
        leaves(&schema, "", &|v| vec![v], &mut found);
        let name = found.iter().find(|(path, _)| path == ".name");
        assert_eq!(name.map(|(_, c)| c.len()), Some(2));
        let flag = found.iter().find(|(path, _)| path == ".rows.flag");
        let filled = json!({ "rows": { "items": [{ "id": 1 }], "extra": {}, "flag": true } });
        assert_eq!(flag.map(|(_, c)| &c[0].0), Some(&filled));
        // The key leaves `count` out and refuses a false `flag`.
        let key = |doc: &Value| {
            if doc.pointer("/rows/flag") == Some(&json!(false)) {
                return Err("flag must be true".to_owned());
            }
            let mut doc = doc.clone();
            if let Some(table) = doc.as_object_mut() {
                table.remove("count");
            }
            Ok(serde_json::to_vec(&doc).unwrap())
        };
        assert_eq!(
            unshown(found, &key),
            [
                ".count: two values give one key",
                ".rows.extra: the walk cannot set it",
                ".rows.flag: flag must be true"
            ]
        );
    }

    /// The configuration of a project whose load fills every field serde skips: the project's
    /// `pyproject.toml` (name, `requires-python`, dependencies, a workspace), pytest settings,
    /// source roots, an included file with a group no contract uses.
    fn loaded_config(folder: &Path, pytest: &str) -> HekiConfig {
        let files = [
            (
                "pyproject.toml",
                "[project]\nname = \"proj\"\nrequires-python = \">=3.12\"\ndependencies = [\"pytest-asyncio\"]\n\
                 [tool.uv.workspace]\nmembers = [\"packages/*\"]\n\
                 [tool.heki]\nsrc = [\"src\"]\ninclude = [\"more.toml\"]\n\
                 [[tool.heki.write-owners]]\nname = \"store\"\ntargets = [\"m.Order.items\"]\nallowed-writers = [\"m.store.*\"]\n",
            ),
            ("more.toml", "[groups]\nunused = [\"m.f\"]\n"),
            ("pytest.ini", pytest),
            ("src/m.py", ""),
        ];
        for (name, text) in files {
            let path = folder.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        let paths = [folder.to_path_buf()];
        let options = ProjectOptions {
            paths: &paths,
            working_dir: Some(folder),
            ..ProjectOptions::default()
        };
        heki_rules::project::ProjectEnv::load(&options).unwrap().cfg
    }

    /// What the load reads besides the keys of the configuration is in the key: a field serde
    /// skips that [`Loaded`] does not take fails here, as does a pytest setting that leaves the
    /// key as it was.
    /// What is written into a digest a buffer at a time has the digest of all of it.
    #[test]
    fn a_digest_written_a_piece_at_a_time_is_the_digest_of_the_whole() {
        use std::hash::Hasher;
        let text = "entry ".repeat(20_000);
        let mut key = Hashing::default();
        for piece in text.split_inclusive(' ') {
            key.write(piece.as_bytes());
        }
        let whole = blake3::hash(text.as_bytes());
        let first = whole.as_bytes().first_chunk().unwrap();
        assert_eq!(key.finish(), u64::from_le_bytes(*first));
        assert_eq!(key.digest(), whole);
    }

    #[test]
    fn every_field_the_load_fills_is_part_of_the_cache_key() {
        let folder = Folder::new("loaded");
        let cfg = loaded_config(
            &folder.0,
            "[pytest]\npython_files = check_*.py\ntestpaths = tests\n",
        );
        let loaded = Loaded::of(&cfg);
        let mut read_back: HekiConfig =
            serde_json::from_value(serde_json::to_value(&cfg).unwrap()).unwrap();
        assert_ne!(read_back, cfg, "the project fills no field serde skips");
        // The fields `Loaded` holds, put back into what the serialized form gave.
        let Loaded {
            src_places,
            sources,
            requires_python,
            project_name,
            workspaces,
            declared,
            build,
            test_files,
            configured,
        } = &loaded;
        read_back.src_places = src_places.to_vec();
        read_back.sources = (*sources).clone();
        read_back.requires_python = **requires_python;
        read_back.project_name = (*project_name).clone();
        read_back.workspaces = workspaces.to_vec();
        read_back.declared = (*declared).clone();
        read_back.build = (*build).clone();
        read_back.test_files = (*test_files).clone();
        read_back.configured = **configured;
        assert_eq!(
            read_back, cfg,
            "the load fills a field serde skips that `Loaded` does not hold"
        );
        assert_eq!(config_inputs(&cfg), config_inputs(&cfg.clone()));
        let other = [
            "[pytest]\npython_files = test_*.py\ntestpaths = tests\n",
            "[pytest]\npython_files = check_*.py\n",
            "[pytest]\naddopts = -p custom_plugin\n",
        ];
        for pytest in other {
            let changed = loaded_config(&folder.0, pytest);
            assert_ne!(config_inputs(&changed)[1], loaded.key(), "{pytest}");
        }
    }

    /// The arguments of `heki check` that do not change what the analysis finds, with why. Every
    /// other argument is part of the key: those of `AnalysisArgs` and the selection whole, the
    /// paths with the project.
    const OUTPUT_ONLY: &[(&str, &str)] = &[
        ("fix", "fix passes keep no result of their own"),
        ("unsafe_fixes", "chooses which fixes apply"),
        ("diff", "fix passes keep no result of their own"),
        ("touched", "filters the reports after the analysis"),
        ("fail_on", "decides the exit code after the analysis"),
        ("unmatched_paths", "judges the paths after the analysis"),
        ("output_format", "prints the result"),
        ("color", "prints the result"),
        ("update_baseline", "records the result"),
        (
            "no_baseline",
            "leaves the baseline out, which the key holds",
        ),
        ("no_cache", "turns the cache off"),
        ("cache_dir", "names the cache folder"),
        ("watch", "keeps no cache"),
        ("generate_prompt", "prints a prompt, no analysis"),
        ("report_suppressed", "a run that writes it keeps no cache"),
        ("output_format_json_schema", "prints a schema, no analysis"),
        ("walk_steps", "a run that writes it keeps no cache"),
        (
            "include_size_dependent",
            "removed: giving it stops the run before the cache",
        ),
    ];

    /// Every argument of `heki check` is part of the key or listed in [`OUTPUT_ONLY`] with a
    /// reason: a new argument fails here until it is placed.
    #[test]
    fn every_argument_of_check_is_keyed_or_output_only() {
        use clap::Args;
        let ids = |cmd: clap::Command| -> Vec<String> {
            (cmd.get_arguments())
                .map(|a| a.get_id().to_string())
                .collect()
        };
        let analysis = ids(crate::AnalysisArgs::augment_args(clap::Command::new("a")));
        let keyed_with_the_project = ["paths"];
        let unplaced: Vec<String> = ids(crate::CheckArgs::augment_args(clap::Command::new("c")))
            .into_iter()
            .filter(|id| {
                !analysis.contains(id)
                    && !keyed_with_the_project.contains(&id.as_str())
                    && !OUTPUT_ONLY.iter().any(|(listed, _)| listed == id)
            })
            .collect();
        assert!(
            unplaced.is_empty(),
            "arguments neither keyed nor output-only: {unplaced:?}"
        );
    }

    #[test]
    fn a_file_of_the_cache_reads_only_whole_and_of_its_kind_and_version() {
        // The magic, the format version, the kind, the body's length, and its digest.
        const HEADER_LEN: usize = MAGIC.len() + 4 + 1 + 8 + 32;
        let body = b"a body";
        let good = frame(Kind::Entry, body);
        assert_eq!(good.len(), HEADER_LEN + body.len());
        assert_eq!(unframe(Kind::Entry, &good).map(|(b, _)| b), Some(&body[..]));
        assert!(unframe(Kind::Manifest, &good).is_none());
        let mut other_version = good.clone();
        other_version[MAGIC.len()] ^= 1;
        let mut flipped = good.clone();
        *flipped.last_mut().unwrap() ^= 1;
        let mut longer = good.clone();
        longer.push(0);
        let mut foreign = good.clone();
        foreign[..MAGIC.len()].copy_from_slice(b"OTHERFILE");
        let damaged: [&[u8]; 7] = [
            &[],
            &good[..HEADER_LEN - 1],
            &good[..good.len() - 1],
            &longer,
            &flipped,
            &other_version,
            &foreign,
        ];
        for bytes in damaged {
            assert!(unframe(Kind::Entry, bytes).is_none());
        }
    }

    #[test]
    fn names_of_what_heki_writes() {
        let digest = "0".repeat(64);
        assert!(is_pack(&format!("{digest}.pack")) && is_entry(&digest));
        assert!(!is_pack(&digest) && !is_entry(&format!("{digest}.pack")));
        for aside in [
            format!("{digest}.pack.12-3.tmp"),
            format!("{digest}.12-3.tmp"),
            format!("{digest}.pack.12.tmp"),
            ".heki-12-3.tmp".to_owned(),
        ] {
            assert!(is_aside(&aside), "{aside}");
        }
        for other in [
            "x.tmp",
            ".heki-12.tmp",
            "notes.txt",
            &format!("{digest}.pack.x-3.tmp"),
        ] {
            assert!(!is_aside(other), "{other}");
        }
    }

    /// A temporary folder for one test, removed when it ends.
    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let path =
                std::env::temp_dir().join(format!("heki-cache-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// A pack in `folder` named by `key` that names an entry holding `body`, used at `used`.
    fn pack(folder: &Path, key: u8, body: &[u8], used: SystemTime) -> (PathBuf, PathBuf) {
        let entry = write_entry(folder, body).unwrap();
        let manifest = Manifest {
            run: String::new(),
            files: String::new(),
            entries: vec![entry.clone()],
            state: None,
        };
        let path = folder.join(format!("{}.pack", format!("{key:02x}").repeat(32)));
        let bytes = frame(Kind::Manifest, &serde_json::to_vec(&manifest).unwrap());
        write_aside_then_rename(&path, &bytes).unwrap();
        let file = std::fs::File::options().write(true).open(&path).unwrap();
        file.set_modified(used).unwrap();
        (path, entry_path(folder, &entry))
    }

    fn aged(path: &Path) {
        let old = SystemTime::now() - GRACE - std::time::Duration::from_secs(60);
        let file = std::fs::File::options().write(true).open(path).unwrap();
        file.set_modified(old).unwrap();
    }

    #[test]
    fn prune_keeps_the_most_recently_used_packs_within_the_count_and_the_bytes() {
        let folder = Folder::new("prune");
        let now = SystemTime::now();
        let at = |s: u64| now - std::time::Duration::from_secs(s);
        let (newest, newest_entry) = pack(&folder.0, 1, &[1; 1000], at(1));
        let (middle, middle_entry) = pack(&folder.0, 2, &[2; 1000], at(2));
        let (oldest, oldest_entry) = pack(&folder.0, 3, &[3; 1000], at(3));
        // An entry two packs name counts once.
        let (shared, _) = pack(&folder.0, 4, &[1; 1000], at(4));
        for entry in [&newest_entry, &middle_entry, &oldest_entry] {
            aged(entry);
        }
        let bytes = |paths: &[&PathBuf]| -> u64 {
            paths
                .iter()
                .map(|p| std::fs::metadata(p).unwrap().len())
                .sum()
        };
        let room = bytes(&[&newest, &newest_entry, &middle, &middle_entry]);
        prune(&folder.0, 8, room);
        assert!(newest.exists() && middle.exists());
        assert!(!oldest.exists() && !shared.exists());
        assert!(newest_entry.exists() && middle_entry.exists());
        assert!(!oldest_entry.exists(), "an old entry no pack names goes");
        prune(&folder.0, 1, u64::MAX);
        assert!(newest.exists() && !middle.exists());
    }

    /// Code of many forms, each leaving facts in its file's summary.
    const VARIED: &str = r#"import asyncio
import functools
import threading
from dataclasses import dataclass, field

LOCK = threading.Lock()
CACHE: dict[str, int] = {}


@dataclass(frozen=True)
class Point:
    x: int
    y: int = 0
    tags: list[str] = field(default_factory=list)


class Store:
    items: list[int]

    def __init__(self, size: int) -> None:
        self.items = [0] * size
        self.size = size

    @property
    def first(self) -> int:
        return self.items[0]

    @functools.cache
    def doubled(self, n: int) -> int:
        return n * 2

    def resize(self, size: int) -> None:
        self.size = size

    def bump(self, i: int) -> None:
        with LOCK:
            self.items[i] += 1
        CACHE[str(i)] = self.items[i]

    def read(self, path: str) -> str:
        try:
            with open(path) as f:
                return f.read()
        except OSError as e:
            raise ValueError(path) from e


async def fetch(store: Store, n: int) -> list[int]:
    await asyncio.sleep(0)
    values = [store.doubled(i) for i in range(n) if i % 2]
    for v in values:
        store.bump(v % store.size)
    return sorted(set(values))


def run(points: list[Point], *args: int, **kwargs: str) -> dict[str, int]:
    store = Store(len(points))
    lookup = {p.x: p for p in points}
    total = sum(p.y for p in lookup.values())
    asyncio.run(fetch(store, total))
    return {k: len(v) for k, v in kwargs.items()} | {"total": total, "args": len(args)}
"#;

    /// Each summary of a project with code of many forms, and each report its check made, read
    /// back from its entry as it was written.
    #[test]
    fn the_entries_of_a_project_read_back_as_written() {
        use heki_rules::project::{Facts, Project};
        let folder = Folder::new("varied");
        let files = [
            (
                "pyproject.toml",
                "[project]\nname = \"varied\"\n[[tool.heki.write-owners]]\nname = \"size\"\n\
                 targets = [\"Store.size\"]\nallowed-writers = [\"pkg.varied.Store.__init__\"]\n",
            ),
            ("pkg/__init__.py", ""),
            ("pkg/varied.py", VARIED),
            (
                "pkg/other.py",
                "from pkg import varied\nfrom pkg.varied import Point, run\n\n\
                 def set_hook(hook):\n    varied.HOOK = hook\n\n\
                 print(run([Point(1)]))\n",
            ),
        ];
        for (name, text) in files {
            let path = folder.0.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        let paths = [folder.0.clone()];
        let options = ProjectOptions {
            paths: &paths,
            ..ProjectOptions::default()
        };
        let project = Project::load(&options).unwrap();
        let selection =
            RuleSelection::resolve(&project.env.cfg.lint, &Selectors::default()).unwrap();
        let indexed = Indexed::build(project, selection, None, Facts::Check).unwrap();
        assert_eq!(indexed.index.files.len(), 3);
        let files = indexed.index.files.values();
        let read_back: Vec<(&PathBuf, bool)> = (files.clone())
            .map(|summary| {
                let body = encode(&StoredSummary::of(summary)).unwrap();
                let read: StoredSummary<'_> = decode(&body).unwrap();
                (&summary.path, read.into_summary() == *summary)
            })
            .collect();
        let every: Vec<(&PathBuf, bool)> = files.map(|summary| (&summary.path, true)).collect();
        assert_eq!(read_back, every);
        let (diags, withheld) = indexed.diagnose().unwrap();
        let reports: Vec<&Diagnostic> = diags.iter().chain(&withheld).collect();
        assert!(
            reports.iter().any(|d| d.rule_code == "MUT201"),
            "{reports:?}"
        );
        let body = encode(&StoredDiags::Borrowed(reports.clone())).unwrap();
        let read: StoredDiags<'_> = decode(&body).unwrap();
        assert_eq!(encode(&read), Some(body));
        assert_eq!(
            StoredDiags::Borrowed(reports).into_owned(),
            read.into_owned()
        );
    }

    /// An entry gives back the summary it was written of, a local summary that propagation
    /// left as the final one included. A run whose entries would take more than the cap writes
    /// no state, and one within it writes each entry and the state naming them.
    #[test]
    fn an_entry_gives_back_its_summary_and_entries_over_the_cap_are_not_kept() {
        let key = |qualname: &str| FuncKey {
            module: "pkg.m".to_owned(),
            qualname: qualname.to_owned(),
        };
        let local = Arc::new(EffectSummary::default());
        let propagated = EffectSummary {
            is_async: true,
            ..EffectSummary::default()
        };
        let summary = |path: &str| FileSummary {
            path: PathBuf::from(path),
            module_name: "pkg.m".to_owned(),
            functions: FxHashMap::from_iter([
                (key("same"), Arc::clone(&local)),
                (key("grown"), Arc::new(propagated.clone())),
                (key("final_only"), Arc::clone(&local)),
            ]),
            local_functions: FxHashMap::from_iter([
                (key("same"), Arc::clone(&local)),
                (key("grown"), Arc::clone(&local)),
                (key("local_only"), Arc::clone(&local)),
            ]),
            ..FileSummary::default()
        };
        let summaries = [summary("pkg/a.py"), summary("pkg/bb.py")];
        fn entry(summary: &FileSummary) -> FileEntryOf<'_> {
            FileEntry {
                digest: None,
                parsed: true,
                summary: StoredSummary::of(summary),
                summary_reads: Reads::Unknown,
                pass1: None,
                patches_builtins: false,
                shown_places: Some(7),
                example_digest: 0,
                functions: 3,
                imported: Vec::new(),
            }
        }
        let stored = StoredSummary::of(&summaries[0]);
        assert_eq!(
            stored.local_functions.len(),
            3,
            "the same local summary is not stored"
        );
        let body = encode(&entry(&summaries[0])).unwrap();
        let read: FileEntryOf<'_> = decode(&body).unwrap();
        assert_eq!(read.summary_reads, Reads::Unknown);
        assert!(read.summary.into_summary() == summaries[0]);
        let derived = heki_effect::DeclPasses::of_passes([], &FxHashMap::default()).derived();
        let captured = || Captured {
            decls: Kept::New(Cow::Borrowed(&derived)),
            files: (summaries.iter())
                .map(|s| CapturedFile {
                    path: s.path.clone(),
                    glance: Glance::default(),
                    entry: Kept::New(Box::new(entry(s))),
                    check: StoredCheck {
                        reads: None,
                        diags: StoredDiags::Borrowed(Vec::new()),
                        withheld: StoredDiags::Owned(Vec::new()),
                        marks: vec![1],
                    },
                })
                .collect(),
            state: RunState {
                files: Vec::new(),
                decls: String::new(),
                shared: Vec::new(),
                shared_marks: Vec::new(),
                unmatched: None,
                library: EnvironmentReads::default(),
            },
        };
        let bodies = summaries.each_ref().map(|s| encode(&entry(s)).unwrap());
        let names = bodies
            .each_ref()
            .map(|b| blake3::hash(b).to_hex().to_string());
        let folder = Folder::new("captured");
        let cap = bodies.iter().map(|b| b.len() as u64).max().unwrap();
        assert!(captured().write(&folder.0, cap).is_none());
        // Two runs write the same entries at once. The second finds them on the disk and writes
        // a state naming them, then the first fails before it writes its own: they stay.
        let first = {
            let Captured { files, decls, .. } = captured();
            let files = (files.into_iter()).map(|f| (f.path, f.glance, f.entry));
            write_entries(&folder.0, files.collect(), decls, MAX_BYTES).unwrap()
        };
        let (state, files) = captured().write(&folder.0, MAX_BYTES).unwrap();
        drop(first);
        assert_eq!(files.len(), 3);
        for name in &names {
            assert!(entry_path(&folder.0, name).exists(), "{name}");
        }
        let state: RunState<'_> = decode(&read_entry(&folder.0, &state).unwrap()).unwrap();
        let named: Vec<&str> = state.files.iter().map(|f| f.entry.as_str()).collect();
        assert_eq!(named, files[..2]);
        // The indexes the declarations derive are an entry of their own.
        assert_eq!(state.decls, files[2]);
        let decls: DerivedPasses = decode(&read_entry(&folder.0, &state.decls).unwrap()).unwrap();
        assert!(decls == derived);
        assert!(state.files.iter().all(|f| f.check.marks == [1]));
    }

    #[test]
    fn prune_keeps_young_entries_no_pack_names_yet_and_removes_damaged_packs() {
        let folder = Folder::new("young");
        let young = write_entry(&folder.0, b"written by a run still writing its pack").unwrap();
        // An old entry a run writes again counts from then: its pack will name it.
        let body = b"written again by a run still writing its pack";
        let again = write_entry(&folder.0, body).unwrap();
        aged(&entry_path(&folder.0, &again));
        assert_eq!(write_entry(&folder.0, body).unwrap(), again);
        let old = write_entry(&folder.0, b"named by a pack pruned before").unwrap();
        aged(&entry_path(&folder.0, &old));
        let damaged = folder.0.join(format!("{}.pack", "5".repeat(64)));
        std::fs::write(&damaged, b"HEKICACHE").unwrap();
        let aside = folder.0.join(".heki-1-1.tmp");
        std::fs::write(&aside, b"").unwrap();
        aged(&aside);
        prune(&folder.0, 8, MAX_BYTES);
        assert!(entry_path(&folder.0, &young).exists());
        assert!(entry_path(&folder.0, &again).exists());
        assert!(!entry_path(&folder.0, &old).exists());
        assert!(!damaged.exists() && !aside.exists());
    }

    /// A damaged entry reads as missing and stays where it is: another run reading it may have
    /// written it again since. The next write of its name replaces it, a damage that keeps its
    /// length included.
    #[test]
    fn a_damaged_entry_reads_as_missing_and_a_write_replaces_it() {
        let folder = Folder::new("entry");
        let name = write_entry(&folder.0, b"body").unwrap();
        assert_eq!(read_entry(&folder.0, &name).as_deref(), Some(&b"body"[..]));
        // A pack naming something that cannot be an entry names nothing.
        assert_eq!(read_entry(&folder.0, "x"), None);
        let path = entry_path(&folder.0, &name);
        let mut bytes = std::fs::read(&path).unwrap();
        *bytes.last_mut().unwrap() ^= 1;
        std::fs::write(&path, &bytes).unwrap();
        assert_eq!(read_entry(&folder.0, &name), None);
        assert!(path.exists());
        assert_eq!(write_entry(&folder.0, b"body").unwrap(), name);
        assert_eq!(read_entry(&folder.0, &name).as_deref(), Some(&b"body"[..]));
        // Another entry's bytes under this name do not read either.
        let other = write_entry(&folder.0, b"other").unwrap();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::copy(entry_path(&folder.0, &other), &path).unwrap();
        assert_eq!(read_entry(&folder.0, &name), None);
        assert_eq!(write_entry(&folder.0, b"body").unwrap(), name);
        assert_eq!(read_entry(&folder.0, &name).as_deref(), Some(&b"body"[..]));
    }
}
