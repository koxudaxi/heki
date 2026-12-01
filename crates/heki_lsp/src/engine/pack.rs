//! The state of the engine of `heki check` at its first report, as the bytes of a pack of the
//! cache: what a later run restores instead of analyzing the files whose bytes it finds unchanged.
//! The format is decided here alone.

use super::{CheckReads, DECL_KEY_KINDS, FileMeta, KeySet, Setup, Workspace};
use heki_diagnostics::Diagnostic;
use heki_effect::{DeclPasses, FileSummary, ModuleDecls, ProjectIndex};
use heki_rules::Selectors;
use heki_rules::project::{Facts, FileError, IndexFacts, ProjectEnv, ProjectOptions};
use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Mutex, PoisonError};

/// What the cache key makes of one file (its path, module, and bytes): a file whose digest
/// changed is analyzed again, the others are taken from the pack.
pub type Digest = [u8; 32];

/// A workspace restored from a pack, with what its first report found.
pub struct Restored {
    pub workspace: Workspace,
    /// The diagnostics of each checked file before the baseline.
    pub diagnostics: BTreeMap<PathBuf, Vec<Diagnostic>>,
    /// The files heki could not read or parse, with their errors.
    pub errors: Vec<FileError>,
    /// The digest of each file the state was built from (none for a file heki could not read).
    pub digests: FxHashMap<PathBuf, Digest>,
}

/// What a pack holds. What the run's own inputs give (the configuration, the catalogs, the
/// selection, the contracts) and what the workspace derives of the rest (the call links, the
/// declaration indexes, the reports of the rules judged over the whole index, the side tables of
/// the selected rules) are not stored: a restore derives them with the code a load runs.
#[derive(Serialize, Deserialize)]
struct Stored {
    files: Vec<StoredFile>,
    /// The file summaries with their final facts, as the index keeps them.
    summaries: Vec<FileSummary>,
    /// Both passes of the declarations of every module.
    structural: Vec<ModuleDecls>,
    completed: Vec<ModuleDecls>,
    /// The ids of the declaration keys the checks read ([`CheckReads`]).
    read_ids: [FxHashMap<String, u32>; DECL_KEY_KINDS],
    patching_builtins: Vec<PathBuf>,
    import_targets_moved: bool,
    errors: Vec<FileError>,
}

#[derive(Serialize, Deserialize)]
struct StoredFile {
    path: PathBuf,
    digest: Option<Digest>,
    meta: FileMeta,
    /// The file's latest check, when it was checked.
    check: Option<StoredCheck>,
}

#[derive(Serialize, Deserialize)]
struct StoredCheck {
    #[serde(with = "heki_diagnostics::stored")]
    diags: Vec<Diagnostic>,
    withheld: usize,
    shown: Vec<PathBuf>,
    chains: bool,
    examples: bool,
    reads: KeySet,
}

/// The pack of the state `heki check --watch` holds at its first report on the project of `opts`
/// with the bytes `sources` gives each file (those `digests` were made of), before the baseline.
/// None when the project does not load (the run reported why) or the state cannot be encoded.
pub fn state_of(
    opts: &ProjectOptions<'_>,
    selectors: &Selectors,
    sources: &FxHashMap<PathBuf, String>,
    digests: &FxHashMap<PathBuf, Digest>,
) -> Option<Vec<u8>> {
    let opts = ProjectOptions {
        overrides: Some(sources),
        ..*opts
    };
    let (mut ws, _) = Workspace::load(&opts, selectors, None, Facts::Check).ok()?;
    // The baseline acts on the complete result of a run, so the checks keep every report.
    ws.baseline = None;
    let (diagnostics, errors) = ws.diagnose_all_from(&|path| {
        (sources.get(path).cloned()).map_or_else(|| heki_ast::read_source(path), Ok)
    });
    encode(&ws, diagnostics, errors, digests)
}

fn encode(
    ws: &Workspace,
    mut diagnostics: BTreeMap<PathBuf, Vec<Diagnostic>>,
    errors: Vec<FileError>,
    digests: &FxHashMap<PathBuf, Digest>,
) -> Option<Vec<u8>> {
    let files = (ws.files.iter())
        .map(|(path, meta)| StoredFile {
            path: path.clone(),
            digest: digests.get(path).copied(),
            meta: meta.clone(),
            check: ws.check_reads.files.get(path).map(|reads| {
                let mut shown: Vec<PathBuf> = ws.shown[path].iter().cloned().collect();
                shown.sort();
                StoredCheck {
                    diags: diagnostics.remove(path).unwrap_or_default(),
                    withheld: ws.withheld[path],
                    shown,
                    chains: ws.chain_reports.contains(path),
                    examples: ws.example_reports.contains(path),
                    reads: reads.clone(),
                }
            }),
        })
        .collect();
    let mut summaries: Vec<FileSummary> = ws.index.files.values().cloned().collect();
    summaries.sort_by(|a, b| a.path.cmp(&b.path));
    let [structural, completed] = ws.decls.modules().map(|m| m.into_iter().cloned().collect());
    let mut patching_builtins: Vec<PathBuf> = ws.patching_builtins.iter().cloned().collect();
    patching_builtins.sort();
    let stored = Stored {
        files,
        summaries,
        structural,
        completed,
        read_ids: ws.check_reads.ids().clone(),
        patching_builtins,
        import_targets_moved: ws.import_targets_moved,
        errors,
    };
    rmp_serde::to_vec_named(&stored).ok()
}

/// The workspace `bytes` hold, for the project of `opts` and `selectors`, which must be those of
/// the run that wrote them (the cache key says so). None for bytes that are no pack of this
/// format.
pub fn decode(bytes: &[u8], opts: &ProjectOptions<'_>, selectors: &Selectors) -> Option<Restored> {
    let stored: Stored = rmp_serde::from_slice(bytes).ok()?;
    let env = ProjectEnv::load(opts).ok()?;
    let (setup, facts) = Setup::of(&env, selectors, Facts::Check).ok()?;
    let IndexFacts {
        contracts,
        typed_writes,
        opt_in,
    } = facts;
    let index = ProjectIndex::of_propagated(stored.summaries, contracts, typed_writes, opt_in);
    let decls = DeclPasses::of_passes(stored.structural, stored.completed);
    let (mut files, mut digests, mut checks) = (BTreeMap::new(), FxHashMap::default(), Vec::new());
    for file in stored.files {
        digests.extend(file.digest.map(|digest| (file.path.clone(), digest)));
        checks.extend(file.check.map(|check| (file.path.clone(), check)));
        files.insert(file.path, file.meta);
    }
    let patching = stored.patching_builtins.into_iter().collect();
    let mut ws = Workspace::assemble(env, setup, opts.paths, files, index, decls, patching).ok()?;
    ws.check_reads = CheckReads {
        ids: Mutex::new(stored.read_ids),
        files: FxHashMap::default(),
    };
    ws.import_targets_moved = stored.import_targets_moved;
    let mut diagnostics = BTreeMap::new();
    for (path, check) in checks {
        ws.chain_reports.extend(check.chains.then(|| path.clone()));
        ws.example_reports
            .extend(check.examples.then(|| path.clone()));
        ws.withheld.insert(path.clone(), check.withheld);
        ws.shown
            .insert(path.clone(), check.shown.into_iter().collect());
        ws.check_reads.files.insert(path.clone(), check.reads);
        diagnostics.insert(path, check.diags);
    }
    Some(Restored {
        workspace: ws,
        diagnostics,
        errors: stored.errors,
        digests,
    })
}

impl CheckReads {
    /// The interned ids of the keys the checks read.
    fn ids(&self) -> std::sync::MutexGuard<'_, [FxHashMap<String, u32>; DECL_KEY_KINDS]> {
        self.ids.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;
    use std::path::Path;

    /// The parts of what a workspace holds of its project and its checks (beside what the run's
    /// inputs give) in which `a` and `b` differ.
    fn differences(a: &Workspace, b: &Workspace) -> Vec<&'static str> {
        let parts = [
            ("files", a.files == b.files),
            ("index files", a.index.files == b.index.files),
            ("index", a.index == b.index),
            ("decls", a.decls == b.decls),
            ("walked", a.walked == b.walked),
            ("stats", a.stats == b.stats),
            ("shown", a.shown == b.shown),
            ("chain reports", a.chain_reports == b.chain_reports),
            ("example reports", a.example_reports == b.example_reports),
            ("withheld", a.withheld == b.withheld),
            ("check reads", reads_by_name(a) == reads_by_name(b)),
            (
                "patching builtins",
                a.patching_builtins == b.patching_builtins,
            ),
            ("class members", a.class_members == b.class_members),
            ("stale writes", a.stale_writes == b.stale_writes),
            ("sentinel tests", a.sentinel_tests == b.sentinel_tests),
            ("kept removals", a.kept_removals == b.kept_removals),
            (
                "import report files",
                a.import_report_files == b.import_report_files,
            ),
            (
                "import targets moved",
                a.import_targets_moved == b.import_targets_moved,
            ),
        ];
        (parts.into_iter())
            .filter(|(_, same)| !same)
            .map(|(part, _)| part)
            .collect()
    }

    /// The declaration keys each file's check read, by kind and name: the ids are given in the
    /// order the checks running side by side meet the keys.
    fn reads_by_name(ws: &Workspace) -> BTreeMap<&Path, BTreeSet<(usize, String)>> {
        let ids = ws.check_reads.ids();
        (ws.check_reads.files.iter())
            .map(|(path, read)| {
                let names = (ids.iter().enumerate())
                    .flat_map(|(kind, ids)| ids.iter().map(move |(key, id)| (kind, key, *id)))
                    .filter(|(_, _, id)| read.contains(*id))
                    .map(|(kind, key, _)| (kind, key.clone()))
                    .collect();
                (path.as_path(), names)
            })
            .collect()
    }

    /// The state of the first report on the project in `dir`, written to a pack and read back,
    /// equals itself, and the restored workspace reports what the loaded one does.
    /// Gives the size of the pack, the number of reports, and the number of file errors.
    fn restores_itself(dir: &Path, files: &[(String, String)]) -> (usize, usize, usize) {
        let paths = [dir.to_path_buf()];
        let opts = ProjectOptions {
            paths: &paths,
            ..ProjectOptions::default()
        };
        let selectors = Selectors::default();
        let sources: FxHashMap<PathBuf, String> = (files.iter())
            .filter(|(rel, _)| rel.ends_with(".py"))
            .map(|(rel, text)| (dir.join(rel), text.clone()))
            .collect();
        // Any digest per file: the pack keeps what it is given.
        let digests = (sources.keys().enumerate())
            .map(|(i, path)| (path.clone(), [u8::try_from(i % 256).unwrap(); 32]))
            .collect();
        let bytes = state_of(&opts, &selectors, &sources, &digests).unwrap();
        let restored = decode(&bytes, &opts, &selectors).unwrap();
        let (mut loaded, _) = Workspace::load(&opts, &selectors, None, Facts::Check).unwrap();
        loaded.baseline = None;
        let (diagnostics, errors) = loaded.diagnose_all();
        let differ = differences(&restored.workspace, &loaded);
        assert!(differ.is_empty(), "{}: {differ:?}", dir.display());
        assert_eq!(restored.diagnostics, diagnostics);
        assert_eq!(restored.errors, errors);
        assert_eq!(restored.digests, digests);
        let reports = restored.diagnostics.values().map(Vec::len).sum();
        (bytes.len(), reports, restored.errors.len())
    }

    fn project(name: &str, files: &[(String, String)]) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("heki_pack_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for (rel, text) in files {
            let path = dir.join(rel);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        dir
    }

    #[test]
    fn the_state_of_the_panels_project_restores_itself() {
        let mut files = vec![
            (
                "pyproject.toml".to_owned(),
                "[project]\nname = \"t\"\n".to_owned(),
            ),
            ("panels/__init__.py".to_owned(), String::new()),
        ];
        let edits = [("owners.py", "capture(Deck, self)", "capture(Page, self)")];
        files.extend(
            (super::super::panels::files(&edits).into_iter())
                .map(|(file, text)| (format!("panels/{file}"), text)),
        );
        let dir = project("panels", &files);
        restores_itself(&dir, &files);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A generated project with an owner contract: its reports name functions of other files,
    /// walk call chains across modules, and a file heki cannot parse is reported.
    #[test]
    fn the_state_of_a_generated_project_restores_itself() {
        let mut files = vec![
            (
                "heki.toml".to_owned(),
                "[[write-owners]]\nname = \"store\"\ntargets = [\"app.models.Order.items\"]\n\
                 allowed-writers = [\"app.store.*\"]\n"
                    .to_owned(),
            ),
            ("app/__init__.py".to_owned(), String::new()),
            (
                "app/models.py".to_owned(),
                "class Order:\n    def __init__(self) -> None:\n        self.items: list[str] = []\n"
                    .to_owned(),
            ),
            (
                "app/store.py".to_owned(),
                "from app.models import Order\n\ndef add(order: Order, item: str) -> None:\n    \
                 order.items.append(item)\n"
                    .to_owned(),
            ),
            ("app/broken.py".to_owned(), "def broken(:\n".to_owned()),
        ];
        for i in 0..24 {
            let next = (i + 1) % 24;
            files.push((
                format!("app/m{i}.py"),
                format!(
                    "from app.models import Order\nfrom app import m{next}\n\n\
                     CACHE: dict[str, int] = {{}}\n\n\
                     def touch{i}(order: Order, seen: list[int]) -> None:\n    \
                     order.items.append(\"{i}\")\n    seen.append({i})\n\n\
                     def call{i}(order: Order) -> None:\n    m{next}.touch{next}(order, [])\n    \
                     CACHE[\"{i}\"] = {i}\n\n\
                     class Box{i}:\n    def __init__(self) -> None:\n        self.order = Order()\n\n    \
                     def fill(self) -> None:\n        touch{i}(self.order, [])\n"
                ),
            ));
        }
        let dir = project("generated", &files);
        let (size, reports, errors) = restores_itself(&dir, &files);
        assert!(reports > 0);
        assert_eq!(errors, 1);
        eprintln!("pack of the generated project: {size} bytes");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Bytes that are no pack, or only a part of one, restore nothing and do not panic.
    #[test]
    fn a_truncated_or_foreign_pack_restores_nothing() {
        let dir = project(
            "truncated",
            &[(
                "m.py".to_owned(),
                "def f(x: list[int]) -> None:\n    x.append(1)\n".to_owned(),
            )],
        );
        let paths = [dir.clone()];
        let opts = ProjectOptions {
            paths: &paths,
            ..ProjectOptions::default()
        };
        let selectors = Selectors::default();
        let bytes = state_of(
            &opts,
            &selectors,
            &FxHashMap::default(),
            &FxHashMap::default(),
        );
        let bytes = bytes.unwrap();
        assert!(decode(&bytes, &opts, &selectors).is_some());
        for len in (0..bytes.len()).step_by(7) {
            assert!(decode(&bytes[..len], &opts, &selectors).is_none(), "{len}");
        }
        assert!(decode(b"HEKICACHE", &opts, &selectors).is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
