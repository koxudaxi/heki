//! The imports that name the files below a detected source root by their path from the project
//! root (`src.store.db` for `src/store/db.py`), as code run from the root names them. heki names
//! those files below the source root (`store.db`), so it follows none of these imports. The
//! project root as the only source root (`src = ["."]`) names the files as they do: added to the
//! source roots it would change nothing, as the deepest root names a file.

use super::{ImportAt, Missed, Searched, SourceRoot, Unresolved, missed};
use heki_effect::{module_name_for_path, module_prefix};
use rustc_hash::FxHashMap;
use std::path::Path;

/// The project root as a `src` entry.
pub(super) const PROJECT_ROOT: &str = ".";

/// The files below the detected source roots by their path from the project root, and the imports
/// that name one so and no project module now.
#[derive(Default)]
pub(super) struct ByPath {
    /// Each with the source root it is below.
    files: FxHashMap<String, String>,
    pub(super) imports: Vec<Unresolved>,
    /// The files' names the imports use, in their order.
    pub(super) named: Vec<String>,
    /// The source roots these files are below, in the order of the imports.
    pub(super) roots: Vec<String>,
}

impl ByPath {
    /// The files of `project`, none when it configures its source roots.
    pub(super) fn of(project: Searched<'_>) -> Self {
        let layout = &project.env.layout;
        let detected = project.env.cfg.src.is_none();
        let files = (project.files.iter().filter(|_| detected)).filter_map(|f| {
            let rel = Path::new(f.rel.as_str());
            let root = layout.source_root_of(rel)?;
            Some((module_name_for_path(rel)?.0, root.to_owned()))
        });
        Self {
            files: files.collect(),
            ..Self::default()
        }
    }

    /// Keep `import` when it names one of the files.
    pub(super) fn offer(&mut self, import: Unresolved) {
        if let Some(file) = module_prefix(&import.name, |p| self.files.contains_key(p)) {
            if !self.roots.contains(&self.files[file]) {
                self.roots.push(self.files[file].clone());
            }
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
