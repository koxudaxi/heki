//! Files of one module name: two source roots with one path below each, a module beside a package
//! of its name. The index links each function to the file that defines the module
//! ([`crate::module_precedence`]), so what is looked up by a function and a place is that file's.

use crate::{FuncKey, ProjectIndex, is_stub};
use std::hash::{Hash, Hasher};
use std::path::Path;

/// The digest [`crate::FileSummary::content_hash`] keeps of a file's text.
pub(crate) fn text_digest(text: &str) -> String {
    let mut hasher = std::hash::DefaultHasher::new();
    text.hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

impl ProjectIndex {
    /// Whether the files `a` and `b` hold one module with one text, so that a fact about a
    /// function and a place of one holds in the other. A relative import names another module in
    /// `pkg/__init__.py` than in `pkg.py`: the imports are equal too.
    pub fn same_code(&self, a: &Path, b: &Path) -> bool {
        a == b
            || (self.files.get(a).zip(self.files.get(b))).is_some_and(|(a, b)| {
                a.module_name == b.module_name
                    && a.content_hash == b.content_hash
                    && a.decls.imports == b.decls.imports
            })
    }

    /// `path`, when it is a copy ([`Self::same_code`]) of the file the index links `func` to:
    /// what the index answers for `func` then holds at its places too.
    pub fn copy_of_linked<'p>(&self, func: &FuncKey, path: &'p Path) -> Option<&'p Path> {
        let linked = self.file_of(func)?;
        (linked != path && self.same_code(linked, path)).then_some(path)
    }

    /// Whether another file defines the module of the file at `path`, a stub beside its module
    /// apart.
    pub fn shares_module(&self, path: &Path) -> bool {
        self.files.get(path).is_some_and(|file| {
            (self.files.values()).any(|other| {
                other.module_name == file.module_name
                    && other.path != file.path
                    && is_stub(&other.path) == is_stub(path)
            })
        })
    }
}
