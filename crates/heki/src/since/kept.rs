//! What the analysis of the base of a `--since` diff finds, and where a run with a cache takes it
//! from: the result a run kept of the same base, else the analysis the run itself kept, with the
//! files that differ analyzed again ([`warm`]), else an analysis of the whole base.

use super::SinceRun;
use crate::CheckArgs;
use crate::cache::restore::{WarmRun, Warmed, trace, warm};
use crate::cache::{Cache, Command, Findings, Keeps, Key, library_reads};
use crate::check::selectors;
use anyhow::Result;
use heki_diagnostics::Diagnostic;
use heki_effect::ProjectIndex;
use heki_effect::resolver::{ModuleDecls, ProjectDecls};
use heki_kb::EnvironmentReads;
use heki_lsp::engine::Workspace;
use heki_rules::project::{Facts, FileError, Indexed, ProjectSources};
use serde::{Deserialize, Serialize};
use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};

/// The run whose base is asked for, with the analysis it kept.
#[derive(Clone, Copy)]
pub(crate) struct KeptRun<'a> {
    pub args: &'a CheckArgs,
    pub cache: &'a Cache,
    pub key: &'a Key,
    /// The facts the index of the run holds.
    pub facts: Facts,
    /// The engine of the run, when it restored its analysis.
    pub engine: &'a Cell<Option<Workspace>>,
}

/// What the analysis of a base finds, by the names of the base.
#[derive(Serialize, Deserialize)]
pub(crate) struct Found {
    #[serde(with = "heki_diagnostics::stored")]
    pub(super) diags: Vec<Diagnostic>,
    #[serde(with = "heki_diagnostics::stored")]
    pub(super) withheld: Vec<Diagnostic>,
    pub(super) names: BoundNames,
}

/// The names each module of a base binds, by which its reports follow the modules a change
/// renames. A later run may rename others, so a kept result has those of every module.
#[derive(Serialize, Deserialize)]
pub(crate) struct BoundNames(BTreeMap<String, BTreeSet<String>>);

impl BoundNames {
    fn of(index: &ProjectIndex, decls: &ProjectDecls) -> Self {
        let modules = (index.files.values())
            .filter_map(|file| Some((&file.module_name, decls.module(&file.module_name)?)));
        let bound = |module: &ModuleDecls| {
            let names = (module.imports.keys().chain(module.aliases.keys()))
                .chain(module.classes.keys().chain(module.functions.keys()))
                .chain(&module.unknown_globals);
            let names = names.filter(|name| !name.contains('.') && module.binds(name));
            names.cloned().collect()
        };
        Self(
            modules
                .map(|(name, module)| (name.clone(), bound(module)))
                .collect(),
        )
    }

    pub(super) fn is_module(&self, name: &str) -> bool {
        self.0.contains_key(name)
    }

    /// Whether a statement of `module` binds `name` ([`ModuleDecls::binds`]).
    pub(super) fn binds(&self, module: &str, name: &str) -> bool {
        self.0.get(module).is_some_and(|names| names.contains(name))
    }
}

/// What the base with `sources` has, and its project without the files that do not parse. A run
/// that kept its analysis looks for it in the cache first.
pub(super) fn found(
    run: SinceRun<'_>,
    mut sources: ProjectSources,
) -> Result<(Found, ProjectSources<()>)> {
    let Some(kept) = run.kept else {
        let (found, project, _) = analyzed(run, sources)?;
        return Ok((found, project));
    };
    let args = kept.args;
    let key = Key::of(
        &sources,
        run.selection,
        run.snapshot,
        None,
        &Command::Base,
        &args.analysis,
        &selectors(&args.analysis),
    );
    if let Some(pack) = kept.cache.read::<Found>(&key) {
        trace(|| "base hit".to_owned());
        let found = pack.restore(&mut sources);
        return Ok((found, sources.without_catalogs()));
    }
    // A large project would not fit in memory twice.
    drop(kept.engine.take());
    let keep = |found: &Found, errors: &[FileError], library: EnvironmentReads| {
        let keeps = Keeps::AnalysisOf(kept.key);
        (kept.cache).write(&key, errors, library, (found, keeps), args.output_format);
    };
    match from_analysis_of(kept, run, &key, &mut sources) {
        Ok(warmed) => {
            let Findings {
                diags, withheld, ..
            } = warmed.found;
            let found = Found {
                diags,
                withheld,
                names: BoundNames::of(warmed.ws.index(), warmed.ws.declarations()),
            };
            // The process ends after the report, as for the workspace of the run.
            std::mem::forget(warmed.ws);
            keep(&found, &sources.errors, warmed.library);
            Ok((found, sources.without_catalogs()))
        }
        Err(cause) => {
            trace(|| format!("base cold ({cause})"));
            let (found, project, library) = analyzed(run, sources)?;
            keep(&found, &project.errors, library);
            Ok((found, project))
        }
    }
}

/// The base of `key` from the analysis `kept` has, when the same settings made it. `Err` with
/// the reason when the base is analyzed whole.
fn from_analysis_of(
    kept: KeptRun<'_>,
    run: SinceRun<'_>,
    key: &Key,
    sources: &mut ProjectSources,
) -> Result<Warmed, String> {
    if !key.analyzes_as(kept.key) {
        return Err("the base has other settings".to_owned());
    }
    let warming = WarmRun {
        cache: kept.cache,
        key,
        base_of: Some(kept.key),
        selection: run.selection,
        snapshot: run.snapshot,
        facts: kept.facts,
        judges_unmatched: false,
        whole_project: false,
        baseline: None,
        format: kept.args.output_format,
    };
    warm(&warming, sources)
}

/// What an analysis of every file of `sources` finds, with what it read of the Python environment.
pub(super) fn analyzed(
    run: SinceRun<'_>,
    sources: ProjectSources,
) -> Result<(Found, ProjectSources<()>, EnvironmentReads)> {
    let (selection, snapshot) = (run.selection.clone(), run.snapshot.cloned());
    let indexed = Indexed::build(sources.parse()?, selection, snapshot, Facts::Check)?;
    let (diags, withheld) = indexed.diagnose()?;
    let found = Found {
        diags,
        withheld,
        names: BoundNames::of(&indexed.index, &indexed.decls),
    };
    let library = library_reads(indexed.project.env.kb.environment.as_deref());
    Ok((found, indexed.project.into_sources().0, library))
}
