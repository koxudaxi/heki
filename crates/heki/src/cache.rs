//! The cache of `heki check` and `heki recommend`: what a run made of the analysis of a project
//! (the findings of `heki check` before the baseline, `--touched`, and the output options act on
//! them; the report `heki recommend` printed), kept in a pack on disk. A run whose key equals a
//! pack's takes its result from it instead of analyzing.

use crate::{CacheArgs, CacheDirArgs, CleanArgs, OutputFormat};
use anyhow::Result;
use heki_diagnostics::Diagnostic;
use heki_env::{CACHE_DIR_NAME, HekiConfig};
use heki_kb::{EnvironmentReads, EnvironmentRows};
use heki_rules::SummarySnapshot;
use heki_rules::allowance_uses::UnusedAllowance;
use heki_rules::exempted::DecoratorAt;
use heki_rules::project::{
    CatalogInputs, FileError, FileErrorKind, ProjectEnv, ProjectOptions, ProjectSources,
};
use heki_rules::selection::RuleSelection;
use heki_rules::unmatched::UnmatchedEntry;
use rayon::prelude::*;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::SystemTime;

/// The version of the pack format, and the name of the folder that holds its packs: raised
/// whenever the header, [`Pack`], [`Findings`], or [`Printed`] change.
const FORMAT_VERSION: u32 = 2;

const MAGIC: &[u8] = b"HEKICACHE";

/// The packs a version folder keeps, the most recently written first: at most this many, and at
/// most [`MAX_BYTES`] together (a pack larger than that is removed as soon as it is written).
const MAX_PACKS: usize = 8;
const MAX_BYTES: u64 = 512 << 20;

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
    /// The exempting decorators that hid no report (`lint.report-unused-suppressions`).
    pub unused_decorators: Vec<DecoratorAt>,
    /// The allowance entries that allowed no access, when a contract judges its allowances
    /// (`unused-allowances`).
    pub unused_allowances: Option<Vec<UnusedAllowance>>,
    /// The contract entries that match nothing, when the run judges them
    /// (`lint.unmatched-contract-entries`).
    pub unmatched_entries: Option<Vec<UnmatchedEntry>>,
    /// The functions of the analyzed files, which a run that passes names.
    pub functions: usize,
}

/// What a pack holds: the result of a command, the syntax errors of the files the key hashed,
/// and what the library types read of the Python environment depended on. A hit parses no
/// file, so the errors come back from the pack.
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
                path: e.path.clone().into_os_string(),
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
                path: s.path.into(),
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
    /// The heki build, the effective configuration with the rule selection, the catalogs, the
    /// Python version, the source roots, the Python environment of library types (the steps
    /// that chose it and the module roots its `pyvenv.cfg` and `.pth` files give), the summary
    /// snapshot, the working directory, PATHS, and the command: the pack's name.
    run: blake3::Hash,
    /// Every analyzed file's path, module, and content, and the files heki could not decode or read.
    files: blake3::Hash,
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
            "{FORMAT_VERSION}|{}|{build:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{}|{selection:?}|{snapshot:?}|{}",
            env!("CARGO_PKG_VERSION"),
            std::env::current_dir().ok(),
            project.paths,
            env.root,
            env.config_file,
            env.cfg,
            env.runtime,
            env.layout,
            env.python,
            env.catalogs,
            heki_kb::builtin_digest(),
            command.key(),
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

    /// The pack of `key`; none when there is none, when it is truncated, changed, or of
    /// another key or format, or when a path of the Python environment its result read no
    /// longer holds what it held.
    pub(crate) fn read<T: DeserializeOwned>(&self, key: &Key) -> Option<Pack<T>> {
        let bytes = std::fs::read(self.pack(key)).ok()?;
        let rest = bytes.strip_prefix(key.header().as_slice())?;
        let (sum, body) = rest.split_first_chunk::<32>()?;
        let intact = blake3::hash(body).as_bytes() == sum;
        let pack: Pack<T> = intact
            .then(|| serde_json::from_slice(body).ok())
            .flatten()?;
        pack.library.hold().then_some(pack)
    }

    /// Write `result`, what the run made of the analysis of a project with the file `errors` and
    /// the rows of the Python `environment` its library types read, as the pack of `key`, with
    /// one warning when it cannot be written: the run's output and exit code stay as they are.
    pub(crate) fn write<T: Serialize>(
        &self,
        key: &Key,
        errors: &[FileError],
        environment: Option<&dyn EnvironmentRows>,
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
            library: environment.map(EnvironmentRows::reads).unwrap_or_default(),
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
        let sum = blake3::hash(&body);
        let bytes = [key.header().as_slice(), sum.as_bytes(), &body].concat();
        heki_ast::write_atomically(&self.pack(key), &bytes)?;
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
        .filter(|entry| entry.file_name().to_str().is_some_and(is_pack))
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

/// Whether `name` is the name of a pack: its key in hexadecimal, then `.pack`.
fn is_pack(name: &str) -> bool {
    (name.strip_suffix(".pack"))
        .is_some_and(|key| key.len() == 64 && key.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// Whether `name` is the name of a pack a run was writing aside: the pack's, `.<pid>.tmp`.
fn is_pack_aside(name: &str) -> bool {
    (name.strip_suffix(".tmp"))
        .and_then(|name| name.rsplit_once('.'))
        .is_some_and(|(pack, pid)| is_pack(pack) && is_number(pid))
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

/// Remove the packs and the files written aside in the version folder `folder`, and the folder
/// when nothing else is in it; the other entries, which heki did not write, are returned.
fn remove_packs(folder: &Path) -> Result<Vec<PathBuf>> {
    let mut kept = Vec::new();
    for entry in std::fs::read_dir(folder)? {
        let entry = entry?;
        let name = entry.file_name();
        let written = entry.file_type()?.is_file()
            && name
                .to_str()
                .is_some_and(|n| is_pack(n) || is_pack_aside(n));
        if written {
            std::fs::remove_file(entry.path())?;
        } else {
            kept.push(entry.path());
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
