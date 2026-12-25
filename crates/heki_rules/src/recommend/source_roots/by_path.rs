//! The imports that name the files below a detected source root by their path from the project
//! root (`src.store.db` for `src/store/db.py`), as code run from the root names them. heki names
//! those files below the source root (`store.db`), so it follows none of these imports. It says so
//! and proposes no key: the project root as the only source root renames every module below the
//! others, which other imports, contracts, and baselines may name as they are named now.

use super::{Names, Searched, TreeFile, listed, outside};
use heki_effect::{module_name_for_path, module_prefix};
use rustc_hash::{FxHashMap, FxHashSet};
use schemars::JsonSchema;
use serde::Serialize;
use std::path::Path;

/// The imports heki does not follow because they name files below a detected source root by their
/// path from the project root (`src.store.db`). `src = ["."]` names every module so.
#[derive(Debug, Clone, Serialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct ImportsByPath {
    pub imports: usize,
    /// The source roots the files are below, in the order of the imports.
    pub directories: Vec<String>,
    /// The module the first of them names.
    pub example: String,
    /// The name heki gives this module now (`store.db`).
    pub named_now: String,
    /// The imports that name files from their source root (`import store.db`), which heki follows
    /// now and no longer with this setting.
    pub no_longer_followed: usize,
}

impl ImportsByPath {
    /// The imports of the analyzed files of `project`, `None` without one and when the project
    /// configures its source roots. `names` are the module names of `tree`, the files of the
    /// project, and `own` the names of its packages. The modules named go into `named`.
    pub(super) fn of(
        project: Searched<'_>,
        (tree, names, own): (&[TreeFile<'_>], &Names, &FxHashSet<String>),
        named: &mut FxHashSet<String>,
    ) -> Option<Self> {
        if project.env.cfg.src.is_some() {
            return None;
        }
        let files: FxHashMap<String, (usize, Option<&str>)> = (tree.iter().enumerate())
            .filter_map(|(i, f)| {
                let (by_path, _) = module_name_for_path(Path::new(&*f.rel))?;
                Some((by_path, (i, names.root_of(tree, i))))
            })
            .collect();
        let is_followed_by_path =
            |name: &str| module_prefix(name, |m| files.contains_key(m)).is_some();
        let mut found: Option<Self> = None;
        let mut no_longer_followed = 0;
        for semantic in project.files.iter().map(|f| &f.semantic) {
            // Each import by the modules it may name: `from a.b import c` the module `a.b.c`, or
            // `a.b`, which it takes a name of.
            let imports = (semantic.imports.iter().filter(|imp| imp.level == 0)).map(|imp| {
                let from = imp.module.as_deref().filter(|_| imp.is_from);
                let name = &imp.imported_name;
                let whole = from.map_or_else(|| name.clone(), |module| format!("{module}.{name}"));
                (whole, from)
            });
            let stars = (semantic.star_imports.iter().filter(|star| star.level == 0))
                .filter_map(|star| Some((star.module.clone()?, None)));
            for (whole, from) in imports.chain(stars) {
                if names.target(&whole).is_some() && !outside(project.env, own, &whole) {
                    no_longer_followed += usize::from(!is_followed_by_path(&whole));
                }
                let mut spelled = [Some(&*whole), from].into_iter().flatten();
                let Some((module, (i, Some(root)))) = spelled.find_map(|m| files.get_key_value(m))
                else {
                    continue;
                };
                if names.target(module).is_some() || outside(project.env, own, module) {
                    continue;
                }
                named.insert(module.clone());
                let found = found.get_or_insert_with(|| Self {
                    imports: 0,
                    directories: Vec::new(),
                    example: module.clone(),
                    named_now: names.files[*i].0.clone(),
                    no_longer_followed: 0,
                });
                found.imports += 1;
                if !found.directories.iter().any(|dir| dir == root) {
                    found.directories.push((*root).to_owned());
                }
            }
        }
        found.map(|found| Self {
            no_longer_followed,
            ..found
        })
    }

    /// What heki says of them: how many, where, and what the setting that names files so changes.
    /// `place` says where the key goes.
    pub fn line(&self, place: &str) -> String {
        let directories: Vec<&str> = self.directories.iter().map(String::as_str).collect();
        let comma = if place.is_empty() { "" } else { "," };
        let lost = match self.no_longer_followed {
            0 => String::new(),
            lost => format!(
                ". It then no longer follows the {lost} import(s) that name files from their source \
                 root"
            ),
        };
        format!(
            "{} import(s) name files below {} by their path from the project root (`{example}`), \
             and heki does not follow them. With `src = [\".\"]`{place}{comma} it does, and names \
             every module by that path: `{}` is then `{example}`, also in contracts and \
             baselines{lost}",
            self.imports,
            listed(&directories),
            self.named_now,
            example = self.example,
        )
    }
}
