//! The module each file of a project defines.

use super::{display_path, rel_posix};
use heki_effect::{ModuleLayout, UnreadModule};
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
