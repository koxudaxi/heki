//! The texts of project files one run reads besides the files it checks.

use crate::TextOf;
use heki_ast::LineIndex;
use rustc_hash::FxHashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

/// A file's text and its lines.
#[derive(Debug)]
pub struct FileText {
    pub text: String,
    pub lines: LineIndex,
}

/// The texts and lines of the files one run reads besides the files it checks: the positions
/// of related locations and the language server's conversion of them share them, and each
/// path is read at most once, also by checks running side by side.
///
/// A run makes its own and drops it at its end; nothing keeps one past the run, so a text
/// edited after the run is never read from it.
pub struct RunTexts<'r> {
    read: &'r TextOf<'r>,
    files: Mutex<FxHashMap<PathBuf, ReadOnce>>,
}

/// A path's text and lines, read by the first asker; `None` when it cannot be read.
type ReadOnce = Arc<OnceLock<Option<Arc<FileText>>>>;

impl<'r> RunTexts<'r> {
    /// A reader that reads a path's text with `read` the first time it is asked for.
    pub fn new(read: &'r TextOf<'r>) -> Self {
        Self {
            read,
            files: Mutex::default(),
        }
    }

    /// The text and lines of `path`; `None` when it cannot be read.
    pub fn get(&self, path: &Path) -> Option<Arc<FileText>> {
        // The map's lock is held only to find the path's cell: the read itself runs outside it,
        // and a second asker of the same path waits on the cell, not on every other path.
        let cell = Arc::clone(
            (self.files.lock().unwrap_or_else(PoisonError::into_inner))
                .entry(path.to_path_buf())
                .or_default(),
        );
        cell.get_or_init(|| {
            (self.read)(path).map(|text| {
                let lines = LineIndex::from_source(&text);
                Arc::new(FileText { text, lines })
            })
        })
        .clone()
    }

    /// The 1-based line and column of `offset` in `path`; `(0, 0)` when it cannot be read.
    pub fn line_col(&self, path: &Path, offset: u32) -> (u32, u32) {
        self.get(path)
            .map_or((0, 0), |file| file.lines.line_col(offset))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rayon::prelude::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn each_path_is_read_once_by_checks_side_by_side() {
        let reads: FxHashMap<&str, AtomicUsize> = ["support.py", "gone.py"]
            .into_iter()
            .map(|p| (p, AtomicUsize::new(0)))
            .collect();
        let read = |p: &Path| {
            let name = p.to_str().expect("a test path");
            reads[name].fetch_add(1, Ordering::Relaxed);
            (name == "support.py").then(|| "x = 1\ny = 2\n".to_owned())
        };
        let texts = RunTexts::new(&read);
        let positions: Vec<((u32, u32), (u32, u32))> = (0..300)
            .into_par_iter()
            .map(|_| {
                (
                    texts.line_col(Path::new("support.py"), 6),
                    texts.line_col(Path::new("gone.py"), 6),
                )
            })
            .collect();
        assert!(positions.iter().all(|p| *p == ((2, 1), (0, 0))));
        assert_eq!(reads["support.py"].load(Ordering::Relaxed), 1);
        assert_eq!(reads["gone.py"].load(Ordering::Relaxed), 1);
        let file = texts.get(Path::new("support.py")).expect("readable");
        assert_eq!(file.text, "x = 1\ny = 2\n");
    }
}
