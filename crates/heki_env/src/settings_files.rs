//! The one place the files that hold a run's settings are read: the configuration and the files
//! it includes, the pytest and packaging settings beside it, the Ratchet baseline and the summary
//! snapshot. They are the files of the disk, or, in a run of `--locked-config`, those of a commit.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// The text a commit has for a file, an error when it has none, and `None` for a file outside its
/// repository.
type AtCommit = dyn Fn(&Path) -> Option<io::Result<String>> + Send + Sync;

static AT_COMMIT: OnceLock<Box<AtCommit>> = OnceLock::new();

/// Read the settings files `at_commit` knows from there for the rest of the process. The first
/// call decides: the settings of a run come from one place.
pub fn lock(at_commit: Box<AtCommit>) {
    AT_COMMIT.get_or_init(|| at_commit);
}

fn locked(path: &Path) -> Option<io::Result<String>> {
    AT_COMMIT.get()?(path)
}

/// The text of the settings file at `path`.
pub fn read(path: &Path) -> io::Result<String> {
    locked(path).unwrap_or_else(|| std::fs::read_to_string(path))
}

/// The file at `path` by its one name: a link and a path through `..` name the same file.
pub(crate) fn identity(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

/// The settings file the command line names, unless the commit the settings are read from does
/// not have it: a change adds it, and its settings do not count yet.
pub fn known(path: Option<&Path>) -> Option<&Path> {
    let missing = |text: io::Result<_>| text.is_err_and(|e| e.kind() == io::ErrorKind::NotFound);
    path.filter(|path| !locked(path).is_some_and(missing))
}

/// Whether there is a settings file at `path`.
pub fn is_file(path: &Path) -> bool {
    locked(path).map_or_else(|| path.is_file(), |text| text.is_ok())
}
