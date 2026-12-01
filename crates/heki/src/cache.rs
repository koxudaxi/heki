//! The cache of `heki check` and `heki recommend`: what a run made of the analysis of a project
//! (the findings of `heki check` before the baseline, `--touched`, and the output options act on
//! them; the report `heki recommend` printed), kept in a pack on disk. A run whose key equals a
//! pack's takes its result from it instead of analyzing. Beside it, `heki check` keeps the state
//! of the engine of `--watch` at its first report (`heki_lsp::engine::pack`), whose files are
//! told apart by their digests instead of the key.

use crate::{CacheArgs, OutputFormat};
use anyhow::Result;
use heki_diagnostics::Diagnostic;
use heki_lsp::engine::pack::Digest;
use heki_rules::SummarySnapshot;
use heki_rules::allowance_uses::UnusedAllowance;
use heki_rules::exempted::DecoratorAt;
use heki_rules::project::{CatalogInputs, FileError, FileErrorKind, ProjectEnv, ProjectSources};
use heki_rules::selection::RuleSelection;
use heki_rules::unmatched::UnmatchedEntry;
use rayon::prelude::*;
use rustc_hash::FxHashMap;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::SystemTime;

/// The cache folder of a project unless `cache-dir`, `--cache-dir`, or `HEKI_CACHE_DIR` names
/// another, and the name of the folders `heki clean` removes.
pub(crate) const CACHE_DIR_NAME: &str = ".heki_cache";

/// The version of the pack format, and the name of the folder that holds its packs: raised
/// whenever the header, [`Pack`], [`Findings`], or [`Printed`] change.
const FORMAT_VERSION: u32 = 2;

const MAGIC: &[u8] = b"HEKICACHE";

/// The packs a version folder keeps, the most recently written first: at most this many, and at
/// most [`MAX_BYTES`] together (a pack larger than that is removed as soon as it is written).
const MAX_PACKS: usize = 8;
const MAX_BYTES: u64 = 512 << 20;

/// Marks the folder as a cache for backup tools (<https://bford.info/cachedir/>), as Ruff does.
const CACHEDIR_TAG: &str = "Signature: 8a477f597d28d172789f06886806bc55";
const GITIGNORE: &str = "# Automatically created by heki.\n*\n";

/// What the analysis of a project found, before the baseline, `--touched`, and the output options
/// act on it.
#[derive(Serialize, Deserialize)]
pub(crate) struct Findings {
    /// Import candidates whose targets may be outside a partial run's paths.
    pub imports: Vec<[Option<String>; 2]>,
    /// The diagnostics after inline suppressions.
    #[serde(with = "heki_diagnostics::stored")]
    pub diags: Vec<Diagnostic>,
    /// The heuristic reports of exact rules withheld because `lint.heuristic` is off.
    #[serde(with = "heki_diagnostics::stored")]
    pub withheld: Vec<Diagnostic>,
    /// The exempting decorators that hid no report (`lint.report-unused-suppressions`).
    pub unused_decorators: Vec<DecoratorAt>,
    /// The allowance entries that allowed no access, when a contract judges its allowances
    /// (`unused-allowances`).
    pub unused_allowances: Option<Vec<UnusedAllowance>>,
    /// The contract entries that match nothing, when the run judges them
    /// (`lint.unmatched-contract-entries`).
    pub unmatched_entries: Option<Vec<UnmatchedEntry>>,
}

/// What a pack holds: the result of a command, and the syntax errors of the files the key hashed.
/// A hit parses no file, so the errors come back from the pack.
#[derive(Serialize, Deserialize)]
pub(crate) struct Pack<T> {
    #[serde(with = "stored_syntax_errors")]
    syntax_errors: Vec<FileError>,
    result: T,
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

/// Syntax errors stored with their file name as the bytes the file system gave, so a name that is
/// not Unicode survives a hit (serde's path form refuses it).
mod stored_syntax_errors {
    use heki_rules::project::{FileError, FileErrorKind};
    use serde::{Deserialize, Deserializer, Serialize, Serializer};
    use std::ffi::OsString;

    #[derive(Serialize, Deserialize)]
    struct Stored {
        path: OsString,
        position: Option<(u32, u32)>,
        message: String,
    }

    pub fn serialize<S: Serializer>(
        errors: &[FileError],
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        let stored: Vec<Stored> = errors
            .iter()
            .map(|e| Stored {
                path: e.path.clone().into_os_string(),
                position: e.position,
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
                path: s.path.into(),
                position: s.position,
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
    /// The findings of `heki check`, judging the contract entries that match nothing or not.
    Check { judges_unmatched: bool },
    /// The report of `heki recommend`, with what changes it besides the analysis: its options,
    /// the baseline, and what it reads of the disk besides the project.
    Recommend { varies: String },
}

impl Command {
    /// The command's part of a key.
    fn key(&self) -> String {
        match self {
            Self::Check { judges_unmatched } => format!("check|{judges_unmatched}"),
            Self::Recommend { varies } => format!("recommend|{varies}"),
        }
    }
}

/// What a pack holds the result of.
pub(crate) struct Key {
    /// The heki build, the effective configuration with the rule selection, the catalogs, the
    /// Python version, the source roots, the summary snapshot, the working directory, PATHS, and
    /// the command: the pack's name.
    run: blake3::Hash,
    /// Every analyzed file's path, module, and content, and the files heki could not decode or read.
    files: blake3::Hash,
    /// The digest of each analyzed file's path, module, and content.
    digests: FxHashMap<PathBuf, Digest>,
}

impl Key {
    /// The key of what `command` makes of the analysis of `project` with `selection` and
    /// `snapshot`.
    pub(crate) fn of(
        project: &ProjectSources,
        selection: &RuleSelection,
        snapshot: Option<&SummarySnapshot>,
        command: &Command,
    ) -> Self {
        let env = &project.env;
        // Builds of one version (a local build, a branch's) differ: their executables tell them
        // apart.
        let build = std::env::current_exe()
            .and_then(std::fs::metadata)
            .map(|m| (m.len(), m.modified().ok()));
        let run = format!(
            "{FORMAT_VERSION}|{}|{build:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{}|{selection:?}|{snapshot:?}|{}",
            env!("CARGO_PKG_VERSION"),
            std::env::current_dir().ok(),
            project.paths,
            env.root,
            env.config_file,
            env.cfg,
            env.runtime,
            env.layout,
            env.catalogs,
            heki_kb::builtin_digest(),
            command.key(),
        );
        let digests: Vec<(PathBuf, blake3::Hash)> = project
            .files
            .par_iter()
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
                (f.path.clone(), file.finalize())
            })
            .collect();
        let mut files = blake3::Hasher::new();
        for (_, digest) in &digests {
            files.update(digest.as_bytes());
        }
        files.update(format!("{:?}|{:?}", project.errors, project.unread).as_bytes());
        Self {
            run: blake3::hash(run.as_bytes()),
            files: files.finalize(),
            digests: (digests.into_iter())
                .map(|(path, digest)| (path, *digest.as_bytes()))
                .collect(),
        }
    }

    pub(crate) fn digests(&self) -> &FxHashMap<PathBuf, Digest> {
        &self.digests
    }

    /// The start of a pack of this key: the magic, the format version, and the key; with the
    /// digest of the files for a result, without it for an engine state, whose files are told
    /// apart one by one.
    fn header(&self, kind: Kind) -> Vec<u8> {
        let files: &[u8] = match kind {
            Kind::Result => self.files.as_bytes(),
            Kind::State => &[],
        };
        [
            MAGIC,
            &FORMAT_VERSION.to_le_bytes(),
            self.run.as_bytes(),
            files,
        ]
        .concat()
    }
}

/// What a pack holds: the result of a command, or the state of the engine.
#[derive(Clone, Copy)]
enum Kind {
    Result,
    State,
}

impl Kind {
    /// The extension of its packs.
    fn extension(self) -> &'static str {
        match self {
            Self::Result => "pack",
            Self::State => "engine",
        }
    }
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
        let root = (args.cache_dir.clone())
            .or_else(|| env.cfg.cache_dir.as_ref().map(|dir| env.root.join(dir)))
            .unwrap_or_else(|| env.root.join(CACHE_DIR_NAME));
        used.then_some(Self { root })
    }

    fn folder(&self) -> PathBuf {
        self.root.join(FORMAT_VERSION.to_string())
    }

    fn pack(&self, key: &Key, kind: Kind) -> PathBuf {
        let name = format!("{}.{}", key.run.to_hex(), kind.extension());
        self.folder().join(name)
    }

    /// The pack of `key`; none when there is none, or when it is truncated, changed, or of
    /// another key or format.
    pub(crate) fn read<T: DeserializeOwned>(&self, key: &Key) -> Option<Pack<T>> {
        let body = self.read_body(key, Kind::Result)?;
        serde_json::from_slice(&body).ok()
    }

    /// The body of the pack of `key` and `kind`, once its header and checksum match.
    fn read_body(&self, key: &Key, kind: Kind) -> Option<Vec<u8>> {
        let mut bytes = std::fs::read(self.pack(key, kind)).ok()?;
        let rest = bytes.strip_prefix(key.header(kind).as_slice())?;
        let (sum, body) = rest.split_first_chunk::<32>()?;
        let start = bytes.len() - body.len();
        (blake3::hash(body).as_bytes() == sum).then(|| bytes.split_off(start))
    }

    /// Write `state`, the engine state of the project of `key` (`heki_lsp::engine::pack`), as
    /// its pack. A failure goes unsaid: the next run builds the state again, and the result
    /// beside it already warned about a cache it could not write.
    pub(crate) fn write_state(&self, key: &Key, state: &[u8]) {
        let _ = self.write_pack(key, Kind::State, state);
    }

    /// Write `result`, what the run made of the analysis of a project with the file `errors`, as
    /// the pack of `key`, with one warning when it cannot be written: the run's output and exit
    /// code stay as they are.
    pub(crate) fn write<T: Serialize>(
        &self,
        key: &Key,
        errors: &[FileError],
        result: T,
        format: OutputFormat,
    ) {
        let syntax_errors = (errors.iter())
            .filter(|e| e.kind == FileErrorKind::Syntax)
            .cloned()
            .collect();
        let pack = Pack {
            syntax_errors,
            result,
        };
        if let Err(e) = self.try_write(key, &pack) {
            log!(
                format,
                "warning: heki could not write its cache at `{}`: {e}",
                self.root.display()
            );
        }
    }

    fn try_write(&self, key: &Key, found: &impl Serialize) -> std::io::Result<()> {
        let body = serde_json::to_vec(found)?;
        self.write_pack(key, Kind::Result, &body)
    }

    fn write_pack(&self, key: &Key, kind: Kind, body: &[u8]) -> std::io::Result<()> {
        // The markers go only into a folder heki makes: in a folder that exists (the project
        // root, a build folder) they would hide its files from Git, heki, and backups.
        let made = !self.root.exists();
        let folder = self.folder();
        std::fs::create_dir_all(&folder)?;
        if made {
            std::fs::write(self.root.join(".gitignore"), GITIGNORE)?;
            std::fs::write(self.root.join("CACHEDIR.TAG"), CACHEDIR_TAG)?;
        }
        let pack = self.pack(key, kind);
        // Written aside and renamed over the pack: a run reading it meanwhile reads the old pack
        // or the new one, never part of one.
        let aside = pack.with_extension(format!("pack.{}.tmp", std::process::id()));
        let sum = blake3::hash(body);
        let bytes = [key.header(kind).as_slice(), sum.as_bytes(), body].concat();
        std::fs::write(&aside, bytes)
            .and_then(|()| std::fs::rename(&aside, &pack))
            .inspect_err(|_| {
                let _ = std::fs::remove_file(&aside);
            })?;
        prune(&folder, kind);
        Ok(())
    }
}

/// Remove the packs of `kind` in `folder` past [`MAX_PACKS`] and [`MAX_BYTES`], the least
/// recently written first.
fn prune(folder: &Path, kind: Kind) {
    let mut packs: Vec<(SystemTime, u64, PathBuf)> = (std::fs::read_dir(folder).into_iter())
        .flatten()
        .flatten()
        // Only heki's own packs, named by a key: a `cache-dir` naming a folder that exists may
        // hold other files.
        .filter(|entry| {
            let name = entry.file_name();
            let key = (name.to_str())
                .and_then(|name| name.strip_suffix(kind.extension()))
                .and_then(|name| name.strip_suffix('.'));
            key.is_some_and(|key| key.len() == 64 && key.bytes().all(|b| b.is_ascii_hexdigit()))
        })
        .filter_map(|entry| {
            let meta = entry.metadata().ok()?;
            Some((meta.modified().ok()?, meta.len(), entry.path()))
        })
        .collect();
    packs.sort_by_key(|(written, _, _)| std::cmp::Reverse(*written));
    let (mut kept, mut kept_bytes) = (0, 0);
    for (_, len, path) in packs {
        if kept < MAX_PACKS && kept_bytes + len <= MAX_BYTES {
            kept += 1;
            kept_bytes += len;
        } else {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// `heki clean`: remove every `.heki_cache` folder in the working directory and below it, as
/// `ruff clean` removes Ruff's.
pub(crate) fn clean() -> Result<ExitCode> {
    let cwd = std::env::current_dir()?;
    let dirs = ignore::WalkBuilder::new(&cwd)
        .standard_filters(false)
        .filter_entry(|entry| entry.file_name() != CACHE_DIR_NAME)
        .build()
        .flatten()
        .filter(|entry| entry.file_type().is_some_and(|t| t.is_dir()));
    for dir in dirs {
        let cache = dir.path().join(CACHE_DIR_NAME);
        if cache.is_dir() {
            eprintln!("Removing cache at: {}", crate::check::shown_text(&cache));
            std::fs::remove_dir_all(&cache)?;
        }
    }
    Ok(ExitCode::SUCCESS)
}
