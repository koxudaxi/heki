//! The imports that name the files below a detected source root by their path from the project
//! root (`src.store.db` for `src/store/db.py`), as code run from the root names them. heki names
//! those files below the source root (`store.db`), so it follows none of these imports. The
//! project root as the only source root (`src = ["."]`) names the files as they do: added to the
//! source roots it would change nothing, as the deepest root names a file.

use super::{ImportAt, Missed, Names, Searched, SourceRoot, SourceRootTrial, Unresolved, missed};
use heki_effect::{ModuleLayout, module_name_for_path, module_prefix};
use heki_env::HekiConfig;
use rustc_hash::FxHashSet;
use std::path::Path;

/// The project root as a `src` entry.
pub(super) const PROJECT_ROOT: &str = ".";

/// The files below the detected source roots by their path from the project root, and the imports
/// that name one so and no project module now.
#[derive(Default)]
pub(super) struct ByPath {
    files: FxHashSet<String>,
    pub(super) imports: Vec<Unresolved>,
    /// The files' names the imports use, in their order.
    pub(super) named: Vec<String>,
}

impl ByPath {
    /// The files of `project`, none when it configures its source roots.
    pub(super) fn of(project: Searched<'_>) -> Self {
        let layout = &project.env.layout;
        let below = |rel: &&str| layout.source_root_of(Path::new(rel)).is_some();
        let detected = project.env.cfg.src.is_none();
        let files = (project.files.iter().filter(|_| detected))
            .map(|f| f.rel.as_str())
            .filter(below)
            .filter_map(|rel| Some(module_name_for_path(Path::new(rel))?.0));
        Self {
            files: files.collect(),
            ..Self::default()
        }
    }

    /// Keep `import` when it names one of the files.
    pub(super) fn offer(&mut self, import: Unresolved) {
        if let Some(file) = module_prefix(&import.name, |p| self.files.contains(p)) {
            self.named.push(file.to_owned());
            self.imports.push(import);
        }
    }
}

impl Missed<'_> {
    /// Whether the project misses its imports by path: they are more than those naming files
    /// below other directories, and not a few among its own ([`missed`]).
    pub(super) fn misses_by_path(&self) -> bool {
        let count = self.by_path.imports.len();
        let below: usize = self.ranked.iter().map(|(_, imports)| imports.len()).sum();
        count > below && missed(count, self.resolved_now.len())
    }

    /// The module names with the project root as the only source root, or why the block does not
    /// set it: heki would lose an import it follows now, or a name of a contract or of the
    /// baseline.
    pub(super) fn with_project_root(&self, trial: &SourceRootTrial<'_>) -> Result<Names, String> {
        let env = self.project.env;
        let configured = HekiConfig {
            src: Some(vec![String::new()]),
            ..env.cfg.clone()
        };
        let layout = ModuleLayout::detect(&env.root, &configured);
        let next = Names::under(&self.tree, &layout);
        let lost = (self.resolved_now.iter())
            .filter(|&&(file, import)| {
                let import = &self.tree[file].imports()[import];
                let now = self.current.imported(file, import);
                let then = next.imported(file, import);
                now.as_deref().and_then(|name| self.current.target(name))
                    != then.as_deref().and_then(|name| next.target(name))
            })
            .count();
        if lost > 0 {
            return Err(format!(
                "{lost} import(s) that heki follows now would no longer name their file"
            ));
        }
        let changed = (trial.contract_change(&self.current, &next, &layout))
            .or_else(|| trial.baseline_change(&next));
        changed.map_or(Ok(next), Err)
    }

    /// The project root as a candidate the block takes, or `refused` for a reason.
    pub(super) fn project_root(
        &self,
        examples: Vec<ImportAt>,
        refused: Option<&String>,
    ) -> SourceRoot {
        SourceRoot {
            directory: PROJECT_ROOT.to_owned(),
            imports: self.by_path.imports.len(),
            examples,
            in_block: refused.is_none(),
            reason: refused.cloned().unwrap_or_else(|| {
                "its imports resolve with it as the only source root, and no import, contract, or \
                 baseline entry loses its module"
                    .to_owned()
            }),
        }
    }
}
