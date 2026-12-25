//! The local summaries of a project's files, apart from an index: made against its declarations
//! ([`IndexFiles::summarized`]) or taken out of an index ([`ProjectIndex::into_files`]), some replaced
//! ([`IndexFiles::summarize`]), and propagated once ([`IndexFiles::build`]).

use crate::resolver::{self, DeclPasses};
use crate::{
    Contracts, FileSummary, Files, ModuleInput, OptInFacts, ProjectDeclarations, ProjectIndex,
    TypedWrites, summary,
};
use heki_kb::{EffectiveEcosystemKb, EffectiveSoundnessKb};
use rayon::prelude::*;
use rustc_hash::FxHashSet;
use std::path::Path;
use std::sync::Arc;

/// [`crate::analyze_project_for`] against `declarations`, which [`crate::project_declarations`]
/// made of the same `modules` under the same catalog `kb`.
pub fn analyze_declared_project(
    modules: &[ModuleInput<'_>],
    declarations: &ProjectDeclarations,
    kb: &EffectiveEcosystemKb,
    soundness: Option<&EffectiveSoundnessKb>,
    contracts: Option<Arc<dyn Contracts>>,
    typed_writes: TypedWrites,
    opt_in: OptInFacts,
) -> ProjectIndex {
    let summarized = contracts.as_deref();
    let files = local_summaries(modules, declarations, kb, soundness, summarized, opt_in);
    ProjectIndex::build_for(files, contracts, typed_writes, opt_in)
}

/// The local summaries of `modules`, then those of the files heki could not read or parse.
fn local_summaries(
    modules: &[ModuleInput<'_>],
    declarations: &ProjectDeclarations,
    kb: &EffectiveEcosystemKb,
    soundness: Option<&EffectiveSoundnessKb>,
    contracts: Option<&dyn Contracts>,
    opt_in: OptInFacts,
) -> Vec<FileSummary> {
    let ProjectDeclarations {
        decls,
        own,
        unread,
        tracked,
        ..
    } = declarations;
    assert!(
        declarations.made_under(kb) && modules.len() == own.len(),
        "declarations of other modules or under another catalog"
    );
    // A module's local summary depends on it and the declarations only (indexed collect: input
    // order).
    let _summaries = heki_ir::walk::phase("summaries");
    let mut files: Vec<FileSummary> = modules
        .par_iter()
        .zip(own)
        .map(|(m, (own, reads))| {
            let own = (Arc::clone(own), reads.clone());
            summary::summarize_module(m, decls, kb, soundness, own, *tracked, contracts, opt_in)
        })
        .collect();
    files.extend(unread.iter().cloned());
    files
}

/// A project index taken apart ([`ProjectIndex::into_files`]): its files' local summaries, with
/// their final facts reset to the local ones, and what they were summarized with; no call graph
/// and nothing propagation derived. A summary replaced here drops the one it replaces, and
/// [`Self::build`] propagates once.
pub struct IndexFiles {
    pub files: Files,
    contracts: Option<Arc<dyn Contracts>>,
    typed_writes: TypedWrites,
    opt_in: OptInFacts,
}

impl IndexFiles {
    /// The local summaries [`analyze_declared_project`] propagates, before it does.
    pub fn summarized(
        modules: &[ModuleInput<'_>],
        declarations: &ProjectDeclarations,
        kb: &EffectiveEcosystemKb,
        soundness: Option<&EffectiveSoundnessKb>,
        contracts: Option<Arc<dyn Contracts>>,
        opt_in: OptInFacts,
    ) -> Self {
        let summarized = contracts.as_deref();
        let files = local_summaries(modules, declarations, kb, soundness, summarized, opt_in);
        let mut by_path = Files::default();
        for file in files {
            by_path.insert(file.path.clone(), file);
        }
        Self {
            files: by_path,
            contracts,
            typed_writes: TypedWrites::Propagated,
            opt_in,
        }
    }

    /// The local summary of `input`, a module of these files edited or as it is, against the
    /// project declarations `decls`, with the facts these files are summarized with: what the
    /// module's own functions do, before propagation ([`FileSummary::local_functions`]).
    pub fn summarize(
        &self,
        input: &ModuleInput<'_>,
        kb: &EffectiveEcosystemKb,
        soundness: Option<&EffectiveSoundnessKb>,
        decls: &DeclPasses,
    ) -> FileSummary {
        let own = resolver::own_module_decls(input, kb, decls, false);
        summary::summarize_module(
            input,
            decls.completed(),
            kb,
            soundness,
            own,
            false,
            self.contracts.as_deref(),
            self.opt_in,
        )
    }

    /// The index of these files, built as [`ProjectIndex::build_for`] builds one (one
    /// propagation), in the order the project's files are summarized in.
    pub fn build(self) -> ProjectIndex {
        let mut files: Vec<FileSummary> = self.files.into_values().collect();
        files.sort_by(|a, b| a.path.cmp(&b.path));
        ProjectIndex::build_for(files, self.contracts, self.typed_writes, self.opt_in)
    }

    /// [`Self::build`] propagating for other contracts, typed writes, and opt-in facts than the
    /// files were summarized with, whose facts the summaries hold among theirs.
    pub fn build_for(
        self,
        contracts: Option<Arc<dyn Contracts>>,
        typed_writes: TypedWrites,
        opt_in: OptInFacts,
    ) -> ProjectIndex {
        Self {
            files: self.files,
            contracts,
            typed_writes,
            opt_in,
        }
        .build()
    }
}

impl ProjectIndex {
    /// Whether two files define the module of one of the files at `paths` (`foo.py` beside
    /// `foo/__init__.py`, or one name below two source roots). Their functions have the same keys,
    /// so what is grouped by function and place may stand for both files.
    pub fn shares_module<'a>(&self, paths: impl IntoIterator<Item = &'a Path>) -> bool {
        let of = |path| self.files.get(path).map(|file| file.module_name.as_str());
        let modules: FxHashSet<&str> = paths.into_iter().filter_map(of).collect();
        let named = |file: &&FileSummary| modules.contains(file.module_name.as_str());
        let mut defining = self
            .files
            .values()
            .filter(named)
            .map(|file| file.module_name.as_str());
        let mut defined = FxHashSet::default();
        !defining.all(|module| defined.insert(module))
    }

    /// The index's file summaries with their final facts reset to the local ones, the call
    /// graph and what propagation derived dropped, to build the index again with some of them
    /// replaced ([`IndexFiles`]).
    pub fn into_files(self) -> IndexFiles {
        let Self {
            mut files,
            contracts,
            typed_writes,
            opt_in,
            reverse_call_graph,
            func_files,
            param_capacities,
        } = self;
        // What propagation derived goes before a rebuild derives it again: never two at once.
        drop((reverse_call_graph, func_files, param_capacities));
        for file in files.values_mut() {
            file.reset_final_facts();
        }
        IndexFiles {
            files,
            contracts,
            typed_writes,
            opt_in,
        }
    }
}
