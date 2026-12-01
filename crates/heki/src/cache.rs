//! The cache of `heki check`: what the analysis of a project found, before the baseline,
//! `--touched`, and the output options act on it, kept in a pack on disk. A run whose key equals
//! a pack's takes the findings from it instead of analyzing.

use crate::{CheckArgs, OutputFormat};
use anyhow::Result;
use heki_diagnostics::Diagnostic;
use heki_rules::SummarySnapshot;
use heki_rules::allowance_uses::UnusedAllowance;
use heki_rules::exempted::DecoratorAt;
use heki_rules::project::{CatalogInputs, FileError, ProjectEnv, ProjectSources};
use heki_rules::selection::RuleSelection;
use heki_rules::unmatched::UnmatchedEntry;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::SystemTime;

/// The cache folder of a project unless `cache-dir`, `--cache-dir`, or `HEKI_CACHE_DIR` names
/// another, and the name of the folders `heki clean` removes.
pub(crate) const CACHE_DIR_NAME: &str = ".heki_cache";

/// The version of the pack format, and the name of the folder that holds its packs: raised
/// whenever the header or [`Findings`] change.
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
    /// Syntax errors found while parsing the decoded sources that made this key.
    #[serde(with = "stored_syntax_errors")]
    pub syntax_errors: Vec<FileError>,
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

/// What a pack holds the findings of.
pub(crate) struct Key {
    /// The heki build, the effective configuration with the rule selection, the catalogs, the
    /// Python version, the source roots, the summary snapshot, the working directory, and PATHS:
    /// the pack's name.
    run: blake3::Hash,
    /// Every analyzed file's path, module, and content, and the files heki could not decode or read.
    files: blake3::Hash,
}

impl Key {
    /// The key of the analysis of `project` with `selection` and `snapshot`, judging the contract
    /// entries that match nothing or not.
    pub(crate) fn of(
        project: &ProjectSources,
        selection: &RuleSelection,
        snapshot: Option<&SummarySnapshot>,
        judges_unmatched: bool,
    ) -> Self {
        let env = &project.env;
        // Builds of one version (a local build, a branch's) differ: their executables tell them
        // apart.
        let build = std::env::current_exe()
            .and_then(std::fs::metadata)
            .map(|m| (m.len(), m.modified().ok()));
        let run = format!(
            "{FORMAT_VERSION}|{}|{build:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{}|{selection:?}|{snapshot:?}|{judges_unmatched}",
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
        );
        let digests: Vec<_> = project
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
                file.finalize()
            })
            .collect();
        let mut files = blake3::Hasher::new();
        for digest in digests {
            files.update(digest.as_bytes());
        }
        files.update(format!("{:?}|{:?}", project.errors, project.unread).as_bytes());
        Self {
            run: blake3::hash(run.as_bytes()),
            files: files.finalize(),
        }
    }

    /// The start of a pack of this key: the magic, the format version, and the key.
    fn header(&self) -> Vec<u8> {
        [
            MAGIC,
            &FORMAT_VERSION.to_le_bytes(),
            self.run.as_bytes(),
            self.files.as_bytes(),
        ]
        .concat()
    }
}

/// The cache folder of a run.
pub(crate) struct Cache {
    root: PathBuf,
}

impl Cache {
    /// The cache `heki check` reads and writes: `--cache-dir` (or `HEKI_CACHE_DIR`), else
    /// `cache-dir` of the configuration, relative to the project root, else `.heki_cache` in the
    /// project root. None with `--no-cache` (or `HEKI_NO_CACHE`), and for the runs that write what
    /// their analysis did (`--report-suppressed`, `--walk-steps`).
    pub(crate) fn of(args: &CheckArgs, env: &ProjectEnv<CatalogInputs>) -> Option<Self> {
        let used = !args.no_cache && args.report_suppressed.is_none() && args.walk_steps.is_none();
        let root = (args.cache_dir.clone())
            .or_else(|| env.cfg.cache_dir.as_ref().map(|dir| env.root.join(dir)))
            .unwrap_or_else(|| env.root.join(CACHE_DIR_NAME));
        used.then_some(Self { root })
    }

    fn folder(&self) -> PathBuf {
        self.root.join(FORMAT_VERSION.to_string())
    }

    fn pack(&self, key: &Key) -> PathBuf {
        self.folder().join(format!("{}.pack", key.run.to_hex()))
    }

    /// The findings of the pack of `key`; none when there is none, or when it is truncated,
    /// changed, or of another key or format.
    pub(crate) fn read(&self, key: &Key) -> Option<Findings> {
        let bytes = std::fs::read(self.pack(key)).ok()?;
        let rest = bytes.strip_prefix(key.header().as_slice())?;
        let (sum, body) = rest.split_first_chunk::<32>()?;
        let intact = blake3::hash(body).as_bytes() == sum;
        intact.then(|| serde_json::from_slice(body).ok()).flatten()
    }

    /// Write `found` as the pack of `key`, with one warning when it cannot be written: the run's
    /// output and exit code stay as they are.
    pub(crate) fn write(&self, key: &Key, found: &Findings, format: OutputFormat) {
        if let Err(e) = self.try_write(key, found) {
            log!(
                format,
                "warning: heki could not write its cache at `{}`: {e}",
                self.root.display()
            );
        }
    }

    fn try_write(&self, key: &Key, found: &Findings) -> std::io::Result<()> {
        // The markers go only into a folder heki makes: in a folder that exists (the project
        // root, a build folder) they would hide its files from Git, heki, and backups.
        let made = !self.root.exists();
        let folder = self.folder();
        std::fs::create_dir_all(&folder)?;
        if made {
            std::fs::write(self.root.join(".gitignore"), GITIGNORE)?;
            std::fs::write(self.root.join("CACHEDIR.TAG"), CACHEDIR_TAG)?;
        }
        let body = serde_json::to_vec(found)?;
        let pack = self.pack(key);
        // Written aside and renamed over the pack: a run reading it meanwhile reads the old pack
        // or the new one, never part of one.
        let aside = pack.with_extension(format!("pack.{}.tmp", std::process::id()));
        let sum = blake3::hash(&body);
        let bytes = [key.header().as_slice(), sum.as_bytes(), &body].concat();
        std::fs::write(&aside, bytes)
            .and_then(|()| std::fs::rename(&aside, &pack))
            .inspect_err(|_| {
                let _ = std::fs::remove_file(&aside);
            })?;
        prune(&folder);
        Ok(())
    }
}

/// Remove the packs of `folder` past [`MAX_PACKS`] and [`MAX_BYTES`], the least recently written
/// first.
fn prune(folder: &Path) {
    let mut packs: Vec<(SystemTime, u64, PathBuf)> = (std::fs::read_dir(folder).into_iter())
        .flatten()
        .flatten()
        // Only heki's own packs, named by a key: a `cache-dir` naming a folder that exists may
        // hold other files.
        .filter(|entry| {
            let name = entry.file_name();
            let key = name.to_str().and_then(|name| name.strip_suffix(".pack"));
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
