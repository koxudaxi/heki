//! What a warm run reads of each file the run before it analyzed, before the file's entry.

use super::packed;
use heki_effect::resolver::ModuleDecls;
use heki_rules::project::ParsedFile;
use serde::{Deserialize, Serialize};

/// What a later run reads of a file before its entry, to tell whether the edits since reach
/// more files than it may analyze again ([`super::restore::warm`]), and whether they change what
/// the search for missed source roots reads.
#[derive(Clone, Default, Serialize, Deserialize)]
pub(super) struct Glance {
    /// The digest of the text the entry was made of, as the entry's; `None` for a module heki
    /// could not read.
    pub(super) digest: Option<String>,
    /// The digest of pass 1 of the module's declarations ([`structure_digest`]): an edit that
    /// leaves it changes no declaration other files read through the module by name alone.
    pub(super) structure: u64,
    /// The files whose summaries read the module's declarations (`KeyKind::Module`).
    pub(super) readers: u32,
    /// [`imports_digest`] of the file, 0 when it does not parse.
    pub(super) imports: u64,
}

/// The digest of pass 1 of a module's declarations, the same for the same declarations
/// wherever they are in the module's text; 0 when they cannot be encoded.
pub(super) fn structure_digest(decls: &ModuleDecls) -> u64 {
    let bytes = packed::write_without_places(Vec::new(), decls).unwrap_or_default();
    short_digest(&bytes)
}

/// The digest of what the search for missed source roots
/// ([`heki_rules::recommend::source_roots`]) reads of the text of `file`: its imports and the
/// modules its texts name, wherever they are in the text.
pub(super) fn imports_digest(file: &ParsedFile) -> u64 {
    let imports: Vec<_> = (file.semantic.imports.iter())
        .map(|i| (i.level, i.is_from, &i.module, &i.imported_name))
        .collect();
    let stars: Vec<_> = (file.semantic.star_imports.iter())
        .map(|i| (i.level, &i.module))
        .collect();
    let spelled = heki_rules::recommend::source_roots::spelled_modules(file);
    short_digest(format!("{imports:?}{stars:?}{spelled:?}").as_bytes())
}

fn short_digest(bytes: &[u8]) -> u64 {
    let hash = blake3::hash(bytes);
    u64::from_le_bytes(*hash.as_bytes().first_chunk().expect("a hash has 32 bytes"))
}
