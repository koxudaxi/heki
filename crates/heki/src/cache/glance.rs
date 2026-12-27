//! What a warm run reads of each file the run before it analyzed, before the file's entry.

use super::packed;
use heki_effect::resolver::ModuleDecls;
use heki_effect::{DeclKeys, FileSummary, KeyKind, ProjectIndex};
use heki_rules::project::ParsedFile;
use rayon::prelude::*;
use rustc_hash::FxHashMap;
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

/// The files whose summaries read each module of `index` by name ([`Glance::readers`]), counted
/// in one pass over what the summaries read.
pub(super) fn readers_of(index: &ProjectIndex) -> FxHashMap<&str, u32> {
    let modules: FxHashMap<u64, &str> = (index.files().values())
        .map(|f| {
            let module = f.module_name.as_str();
            (DeclKeys::hash_of(KeyKind::Module, module), module)
        })
        .collect();
    let files: Vec<&FileSummary> = index.files().values().collect();
    (files.into_par_iter())
        .fold(FxHashMap::default, |mut counts: FxHashMap<&str, u32>, f| {
            let read = f.decl_reads.hashes().iter();
            for module in read.filter_map(|hash| modules.get(hash)) {
                *counts.entry(*module).or_default() += 1;
            }
            counts
        })
        .reduce(FxHashMap::default, |mut all, counts| {
            for (module, n) in counts {
                *all.entry(module).or_default() += n;
            }
            all
        })
}

/// The digest of pass 1 of a module's declarations, the same for the same declarations
/// wherever they are in the module's text; 0 when they cannot be encoded.
pub(super) fn structure_digest(decls: &ModuleDecls) -> u64 {
    let bytes = packed::write_without_places(Vec::new(), decls).unwrap_or_default();
    short_digest(&bytes)
}

/// The digest of what the search for missed source roots
/// ([`heki_rules::recommend::source_roots`]) reads of the text of `file`: its imports, wherever
/// they are in the text.
pub(super) fn imports_digest(file: &ParsedFile) -> u64 {
    let imports: Vec<_> = (file.semantic.imports.iter())
        .map(|i| (i.level, i.is_from, &i.module, &i.imported_name))
        .collect();
    let stars: Vec<_> = (file.semantic.star_imports.iter())
        .map(|i| (i.level, &i.module))
        .collect();
    short_digest(format!("{imports:?}{stars:?}").as_bytes())
}

fn short_digest(bytes: &[u8]) -> u64 {
    let hash = blake3::hash(bytes);
    u64::from_le_bytes(*hash.as_bytes().first_chunk().expect("a hash has 32 bytes"))
}
