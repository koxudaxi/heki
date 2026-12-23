//! The one place the files that hold a run's settings are read: the configuration and the files
//! it includes, the pytest and packaging settings beside it, the Ratchet baseline and the summary
//! snapshot. They are the files of the disk, or, in a run of `--locked-config`, those of a commit.

use std::io;
use std::path::Path;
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

fn is_missing(text: &io::Result<String>) -> bool {
    (text.as_ref()).is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    fn direct_reads(dir: &Path, found: &mut Vec<String>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                direct_reads(&path, found);
            } else if !path.ends_with("settings_files.rs") {
                let text = std::fs::read_to_string(&path).unwrap();
                let code = text.split("#[cfg(test)]").next().unwrap_or_default();
                let reads = ["fs::read(", "fs::read_to_string(", "File::open("];
                let lines = (code.lines()).filter(|line| reads.iter().any(|r| line.contains(r)));
                found.extend(lines.map(|line| line.trim().to_owned()));
            }
        }
    }

    /// A settings file read from the disk escapes `--locked-config`.
    #[test]
    fn settings_are_read_here_alone() {
        let mut found = Vec::new();
        direct_reads(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
            &mut found,
        );
        found.sort();
        // The files of a virtual environment are no settings of heki.
        let of_an_environment = [
            "let Ok(bytes) = std::fs::read(pth) else {",
            "let text = std::fs::read_to_string(dir.join(\"pyvenv.cfg\")).ok()?;",
        ];
        assert_eq!(found, of_an_environment);
    }
}
