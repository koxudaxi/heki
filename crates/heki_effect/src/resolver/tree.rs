//! The files of a project as its discovery and its module layout ask for them.

use heki_ast::decode_source;
use heki_env::pytest_settings::ProjectFiles;
use std::collections::BTreeSet;
use std::io;
use std::ops::Bound;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

/// The contents of the file at a path where they are not those of the disk.
pub type Contents = dyn Fn(&Path) -> Option<io::Result<Vec<u8>>> + Send + Sync;

/// What a project holds: the files of the disk, or those with the differences of another state of
/// the project, such as a commit. Every path is absolute, with only the links of its directory
/// resolved: a symbolic link has a path of its own.
pub struct ProjectTree {
    /// What the disk has and the project does not: files, links, and directories with all below.
    gone: BTreeSet<PathBuf>,
    /// The files the project has and the disk does not, or not as the file they are.
    there: BTreeSet<PathBuf>,
    /// A directory and the one that holds the ignore files of what is below it, in their places.
    ignore_files: Option<(PathBuf, PathBuf)>,
    /// Asked only for the files an analysis reads.
    contents: Option<Box<Contents>>,
    /// The files that say where packages are and what a build makes, when they are not those of
    /// the disk. They are no files of a directory for a walk: an ignore file may leave them out.
    manifests: Option<Arc<Contents>>,
    /// The first restored file [`Self::read`] had no text of.
    unread: OnceLock<PathBuf>,
}

static DISK: ProjectTree = ProjectTree::unchanged();
static LOCKED: OnceLock<ProjectTree> = OnceLock::new();

impl ProjectTree {
    const fn unchanged() -> Self {
        Self {
            gone: BTreeSet::new(),
            there: BTreeSet::new(),
            ignore_files: None,
            contents: None,
            manifests: None,
            unread: OnceLock::new(),
        }
    }

    /// What this process takes for the disk: every analysis that is given no other tree is of this
    /// one, whether it reads the sources, a stored result or what a run leaves out.
    pub fn disk() -> &'static Self {
        LOCKED.get().unwrap_or(&DISK)
    }

    /// Take for the disk, for the rest of the process, the disk with `manifests`, which answers
    /// for each manifest it knows, also for one that is not there, and with `ignore_files`: a
    /// directory and the one that holds the ignore files of what is below it, in their places. The
    /// first call decides.
    pub fn lock_disk(manifests: Arc<Contents>, ignore_files: Option<(PathBuf, PathBuf)>) {
        LOCKED.get_or_init(|| Self {
            manifests: Some(manifests),
            ignore_files,
            ..Self::unchanged()
        });
    }

    /// The disk without the files `gone`, which it may still list: a deletion the editor reported
    /// (on Windows a deleted file stays listed until its last handle closes).
    pub fn without(gone: impl IntoIterator<Item = PathBuf>) -> Self {
        Self {
            gone: gone.into_iter().collect(),
            ..Self::unchanged()
        }
    }

    /// The directory that holds the ignore files of `dir` when they are not those of the disk.
    pub fn ignore_files_of(&self, dir: &Path) -> Option<PathBuf> {
        let (top, stand_in) = self.ignore_files.as_ref()?;
        Some(stand_in.join(dir.strip_prefix(top).ok()?))
    }

    /// The tree a commit of the repository at `top` had: the disk without `gone`, and with
    /// `there` and `contents`, with the manifests and ignore files of [`Self::disk`]. A commit has no
    /// empty directory, so one that held only files of `gone` is gone too.
    pub fn of_commit(
        top: &Path,
        gone: BTreeSet<PathBuf>,
        there: BTreeSet<PathBuf>,
        contents: Box<Contents>,
    ) -> Self {
        let below_top = |dir: &&Path| dir.starts_with(top) && *dir != top;
        let dirs: BTreeSet<PathBuf> = (gone.iter())
            .flat_map(|path| path.ancestors().skip(1).take_while(below_top))
            .map(Path::to_path_buf)
            .collect();
        let mut tree = Self {
            gone,
            there,
            ignore_files: Self::disk().ignore_files.clone(),
            manifests: Self::disk().manifests.clone(),
            contents: Some(contents),
            ..Self::unchanged()
        };
        // A directory comes before those below it.
        for dir in dirs.into_iter().rev() {
            let entries = tree.entries(&dir);
            if entries.iter().all(|entry| entry.ends_with("__pycache__")) {
                tree.gone.insert(dir);
            }
        }
        tree
    }

    /// Whether the disk has at `path` something the project does not.
    pub fn lacks(&self, path: &Path) -> bool {
        self.lacks_as(|| path)
    }

    /// [`Self::lacks`] for a path that takes a look at the disk to know.
    pub fn lacks_as<P: AsRef<Path>>(&self, path: impl FnOnce() -> P) -> bool {
        !self.gone.is_empty() && (path().as_ref().ancestors()).any(|p| self.gone.contains(p))
    }

    /// The files below `dir` that the disk does not have as they are.
    pub fn restored(&self, dir: &Path) -> impl Iterator<Item = &PathBuf> {
        let after = (Bound::Excluded(dir), Bound::Unbounded);
        (self.there.range::<Path, _>(after)).take_while(move |path| path.starts_with(dir))
    }

    /// The text of the source file at `path`. That of a restored file is never the disk's.
    pub fn read(&self, path: &Path) -> io::Result<String> {
        Ok(decode_source(self.contents(path)?)?)
    }

    /// The text of a file in UTF-8, whatever encoding a comment in it names.
    pub fn read_text(&self, path: &Path) -> io::Result<String> {
        let contents = self.contents(path)?;
        String::from_utf8(contents).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
    }

    fn contents(&self, path: &Path) -> io::Result<Vec<u8>> {
        let own = || self.contents.as_ref().and_then(|of| of(path));
        let contents = match self.manifest(path).or_else(own) {
            Some(contents) => contents,
            None if self.there.contains(path) => Err(io::ErrorKind::NotFound.into()),
            None => return std::fs::read(path),
        };
        contents.inspect_err(|_| _ = self.unread.set(path.to_path_buf()))
    }

    /// The first file asked for whose text the disk does not have and nothing gave: what was
    /// concluded without it may not hold for this tree.
    pub fn unread(&self) -> Option<&Path> {
        self.unread.get().map(PathBuf::as_path)
    }

    fn manifest(&self, path: &Path) -> Option<io::Result<Vec<u8>>> {
        self.manifests.as_ref()?(path)
    }

    pub fn is_file(&self, path: &Path) -> bool {
        match self.manifest(path) {
            Some(Err(e)) => e.kind() != io::ErrorKind::NotFound,
            Some(Ok(_)) => true,
            None => self.there.contains(path) || path.is_file() && !self.lacks(path),
        }
    }

    pub fn is_dir(&self, path: &Path) -> bool {
        self.restored(path).next().is_some() || path.is_dir() && !self.lacks(path)
    }

    /// What `dir` holds.
    pub fn entries(&self, dir: &Path) -> BTreeSet<PathBuf> {
        let on_disk = (dir.read_dir().into_iter().flatten().flatten()).map(|entry| entry.path());
        let restored = (self.restored(dir)).filter_map(|path| {
            let below = path.strip_prefix(dir).ok()?;
            Some(dir.join(below.components().next()?))
        });
        (on_disk.filter(|path| !self.lacks(path)))
            .chain(restored)
            .collect()
    }
}

impl ProjectFiles for ProjectTree {
    fn entries(&self, dir: &Path) -> BTreeSet<PathBuf> {
        self.entries(dir)
    }

    fn is_dir(&self, path: &Path) -> bool {
        self.is_dir(path)
    }

    fn is_file(&self, path: &Path) -> bool {
        self.is_file(path)
    }

    fn exists(&self, path: &Path) -> bool {
        let on_disk = || path.symlink_metadata().is_ok() && !self.lacks(path);
        self.is_file(path) || self.is_dir(path) || on_disk()
    }
}
