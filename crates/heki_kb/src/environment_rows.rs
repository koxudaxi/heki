//! The rows of the namespaces a Python environment declares (`[tool.heki.library-types]`), and
//! what reading them depended on, so that a stored result is taken only while the environment
//! still holds what was read.

use crate::OwnedStubTable;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// The rows of the namespaces an environment declares, each read on its first lookup.
pub trait EnvironmentRows: Send + Sync + std::fmt::Debug {
    /// The rows answering for the top-level namespace `top`, `None` when the environment
    /// declares nothing for it. Declarations that give no rows (an empty file, one that does not
    /// parse) still answer, with no rows.
    fn rows(&self, top: &str) -> Option<&OwnedStubTable>;

    /// Whether the module with `source` takes these rows (a script with inline metadata does
    /// not take the project's `.venv`).
    fn takes(&self, source: &str) -> bool;

    /// What the lookups so far depend on.
    fn reads(&self) -> EnvironmentReads;
}

/// What a run saw at each path of an environment its rows depend on.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnvironmentReads(BTreeMap<PathBuf, Seen>);

impl EnvironmentReads {
    pub fn insert(&mut self, path: PathBuf, seen: Seen) {
        self.0.insert(path, seen);
    }

    pub fn extend(&mut self, other: &EnvironmentReads) {
        (self.0).extend(other.0.iter().map(|(p, s)| (p.clone(), s.clone())));
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Whether `other` saw at each path both read what these saw there.
    pub fn agree(&self, other: &EnvironmentReads) -> bool {
        (other.0.iter()).all(|(path, seen)| self.0.get(path).is_none_or(|own| own == seen))
    }

    /// Whether every path still holds what was seen there.
    pub fn hold(&self) -> bool {
        self.0.iter().all(|(path, seen)| Seen::at(path) == *seen)
    }
}

/// What was at a path: nothing, a file (the digest of its bytes) or a directory (the digest of
/// its entries' names).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Seen {
    Absent,
    File(String),
    Directory(String),
}

impl Seen {
    /// What is at `path` now. A path that cannot be read counts as absent.
    pub fn at(path: &Path) -> Seen {
        match std::fs::metadata(path) {
            Ok(meta) if meta.is_dir() => Seen::directory(path),
            Ok(_) => std::fs::read(path).map_or(Seen::Absent, |bytes| Seen::file(&bytes)),
            Err(_) => Seen::Absent,
        }
    }

    /// A file with `bytes`, as they were read.
    pub fn file(bytes: &[u8]) -> Seen {
        Seen::File(blake3::hash(bytes).to_hex().to_string())
    }

    /// A directory whose entries have `names`, as one listing gave them: what is read from the
    /// directory is recorded from the same listing, so that an entry added after it is a change.
    pub fn listing(mut names: Vec<OsString>) -> Seen {
        names.sort();
        let mut hasher = blake3::Hasher::new();
        for name in &names {
            let bytes = name.as_encoded_bytes();
            hasher
                .update(&(bytes.len() as u64).to_le_bytes())
                .update(bytes);
        }
        Seen::Directory(hasher.finalize().to_hex().to_string())
    }

    fn directory(path: &Path) -> Seen {
        // A directory that cannot be listed counts as an empty one.
        let entries = std::fs::read_dir(path).into_iter().flatten();
        Seen::listing((entries.flatten()).map(|entry| entry.file_name()).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_seen_at_a_path_changes_with_its_contents() {
        let dir = std::env::temp_dir().join(format!("heki-seen-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("a.pyi");
        let mut reads = EnvironmentReads::default();
        reads.insert(file.clone(), Seen::Absent);
        assert!(reads.hold());
        std::fs::write(&file, "x: int\n").unwrap();
        assert!(!reads.hold());
        reads.insert(file.clone(), Seen::file(b"x: int\n"));
        reads.insert(dir.clone(), Seen::at(&dir));
        assert_eq!(Seen::at(&dir), Seen::listing(vec!["a.pyi".into()]));
        assert!(reads.hold());
        std::fs::write(&file, "x: str\n").unwrap();
        assert!(!reads.hold());
        std::fs::write(&file, "x: int\n").unwrap();
        assert!(reads.hold());
        std::fs::write(dir.join("b.pyi"), "").unwrap();
        assert!(!reads.hold());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn reads_agree_where_they_saw_the_same_at_every_path_both_read() {
        let (a, b) = (PathBuf::from("a.pyi"), PathBuf::from("b.pyi"));
        let mut before = EnvironmentReads::default();
        before.insert(a.clone(), Seen::file(b"x: int\n"));
        let mut now = EnvironmentReads::default();
        now.insert(b.clone(), Seen::Absent);
        assert!(before.agree(&now) && now.agree(&before));
        now.insert(a.clone(), Seen::file(b"x: int\n"));
        assert!(before.agree(&now) && now.agree(&before));
        now.insert(a, Seen::file(b"x: str\n"));
        assert!(!before.agree(&now) && !now.agree(&before));
    }
}
