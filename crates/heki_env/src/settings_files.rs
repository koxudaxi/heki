//! The one place the files that hold a run's settings are read: the configuration and the files
//! it includes, the pytest and packaging settings beside it, the Ratchet baseline and the summary
//! snapshot. They are the files of the disk, or, in a run of `--locked-config`, those of a commit.

use std::io::{self, ErrorKind};
use std::path::{Component, Path, PathBuf};
use std::sync::OnceLock;

/// The text a commit has for a file, an error when it has none, and `None` for a file outside its
/// repository.
type AtCommit = dyn Fn(&Path) -> Option<io::Result<String>> + Send + Sync;

static AT_COMMIT: OnceLock<Box<AtCommit>> = OnceLock::new();

/// Why the first file the commit has and nothing could read was not read.
static UNREADABLE: OnceLock<String> = OnceLock::new();

/// Read the settings files `at_commit` knows from there for the rest of the process. The first
/// call decides: the settings of a run come from one place.
pub fn lock(at_commit: Box<AtCommit>) {
    AT_COMMIT.get_or_init(|| at_commit);
}

/// What the commit has for `path`, `None` when the settings are those of the disk.
pub fn locked(path: &Path) -> Option<io::Result<String>> {
    let text = AT_COMMIT.get()?(path)?;
    let known = [ErrorKind::NotFound, ErrorKind::InvalidData];
    Some(text.inspect_err(|e| {
        if !known.contains(&e.kind()) {
            UNREADABLE.get_or_init(|| e.to_string());
        }
    }))
}

/// Why a settings file of the commit was not read, also one the run can do without: it is not
/// known to say nothing.
pub fn unreadable() -> Option<&'static str> {
    UNREADABLE.get().map(String::as_str)
}

/// The text of the settings file at `path`.
pub fn read(path: &Path) -> io::Result<String> {
    locked(path).unwrap_or_else(|| std::fs::read_to_string(path))
}

/// The settings file the command line names, unless the commit the settings are read from does
/// not have it: a change adds it, and its settings do not count yet.
pub fn known(path: Option<&Path>) -> Option<&Path> {
    path.filter(|path| !locked(path).is_some_and(|text| is_missing(&text)))
}

/// Whether there is a settings file at `path`, also one that cannot be read: reading it says why.
pub fn is_file(path: &Path) -> bool {
    locked(path).map_or_else(|| path.is_file(), |text| !is_missing(&text))
}

/// Whether there is anything at `path`: a directory in the place of a settings file is an error of
/// the run that reads it.
pub fn exists(path: &Path) -> bool {
    locked(path).map_or_else(|| path.exists(), |text| !is_missing(&text))
}

/// The one path of the settings file at `path`, through links. The links of the disk are not
/// those of a commit, whose files are told apart by the paths they are written with.
pub fn identity(path: &Path) -> PathBuf {
    if AT_COMMIT.get().is_none() {
        return std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    }
    let mut place = PathBuf::new();
    for part in path.components() {
        if part != Component::ParentDir || !place.pop() {
            place.push(part);
        }
    }
    place
}

fn is_missing(text: &io::Result<String>) -> bool {
    (text.as_ref()).is_err_and(|e| e.kind() == ErrorKind::NotFound)
}
