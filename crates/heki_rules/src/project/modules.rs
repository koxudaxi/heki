//! The module each file of a project defines.

use super::{ProjectEnv, display_path, rel_posix};
use crate::ProjectLayout;
use heki_effect::{ModuleLayout, UnreadModule, names_between_roots};
use std::collections::BTreeMap;
use std::path::Path;

/// The module the file at `path`, `rel` below the project root, defines under `layout`, and
/// whether it is a package. A file outside a module layout defines the module of its stem.
pub fn module_of(rel: &str, path: &Path, layout: &ModuleLayout) -> (String, bool) {
    layout.module_name(Path::new(rel)).unwrap_or_else(|| {
        let stem = path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        (stem, false)
    })
}

/// The file at `path` that heki could not read or parse, as the module it would define.
pub fn unread_module(path: &Path, root: &Path, layout: &ModuleLayout) -> UnreadModule {
    let (module_name, is_package) = module_of(&rel_posix(path, root), path, layout);
    UnreadModule {
        path: display_path(path),
        module_name,
        is_package,
    }
}

/// The names that files of several source roots of `layout` have among `files`, each with its module
/// ([`names_between_roots`]).
pub(crate) fn shared_names<'f>(
    layout: ProjectLayout<'_>,
    files: &[(&'f Path, &'f str)],
) -> BTreeMap<&'f str, [&'f Path; 2]> {
    names_between_roots(files, |path| {
        let rel = rel_posix(path, layout.root);
        layout.modules.named_below(Path::new(&rel))
    })
}

/// What a run of the project of `env` over `files`, each with its module, says when files of
/// several source roots have one name: no run over them all tells them apart. `shown` writes a
/// path.
pub fn shared_names_message<C>(
    env: &ProjectEnv<C>,
    files: &[(&Path, &str)],
    shown: impl Fn(&Path) -> String,
) -> Option<String> {
    let layout = ProjectLayout {
        root: &env.root,
        modules: &env.layout,
    };
    let names = shared_names(layout, files);
    let (name, files) = names.first_key_value()?;
    let [taken, other] = files.map(shown);
    Some(format!(
        "{} module name(s) belong to files of several source roots: `{name}` is {other} and {taken}, and heki takes {taken} for every import of it, so reports on these files and on code that imports them can be wrong or missing; check one source root at a time: https://heki.koxudaxi.dev/configuration/#one-module-name-in-several-source-roots",
        names.len(),
    ))
}
