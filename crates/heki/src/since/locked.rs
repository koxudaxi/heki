//! The settings of a `--since` run and the change they are of: which settings files the change
//! edits, and, with `--locked-config`, those files as the base of the diff has them.
//!
//! A change under check may loosen what checks it: an `ignore` in `heki.toml`, an entry in the
//! baseline, a pattern in `.hekiignore`. A locked run reads the configuration, its includes, the
//! baseline, the snapshot and the ignore files from the commit, so none of that counts until the
//! change is merged. Settings the commit does not have yet are left out: the run uses heki's
//! defaults, which deny more than any configuration that loosens them.

use super::base::{Blobs, LINK};
use super::{SinceDiff, is_ignore_file, run_git, settings_places};
use crate::CheckArgs;
use crate::check::shown_text;
use anyhow::{Context as _, Result, ensure};
use heki_diagnostics::path_text;
use heki_effect::ProjectTree;
use heki_env::settings_files;
use heki_rules::SNAPSHOT_FILE;
use heki_rules::project::{ProjectEnv, canonical, own_path};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{Error, ErrorKind, Result as IoResult};
use std::ops::Bound;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;

/// What heki takes for a setting in a `pyproject.toml`; the rest of it says what the project is.
const SETTINGS_IN_PYPROJECT: [&[&str]; 15] = [
    &["build-system"],
    &["project", "requires-python"],
    &["tool", "flit", "module"],
    &["tool", "hatch", "build"],
    &["tool", "hatch", "envs"],
    &["tool", "heki"],
    &["tool", "pdm", "workspace"],
    &["tool", "pytest"],
    &["tool", "ruff"],
    &["tool", "setuptools", "package-dir"],
    &["tool", "setuptools", "packages"],
    &["tool", "setuptools", "py-modules"],
    &["tool", "ty"],
    &["tool", "uv", "build-backend"],
    &["tool", "uv", "workspace"],
];

/// The files of a commit, read by the path they have in the working tree.
#[derive(Debug)]
pub(super) struct AtCommit {
    top: PathBuf,
    oid: String,
    blobs: Blobs,
    files: BTreeMap<PathBuf, Entry>,
}

#[derive(Debug)]
struct Entry {
    blob: String,
    is_link: bool,
}

/// As many links as Linux follows in one path.
const MOST_LINKS: usize = 40;

impl AtCommit {
    pub(super) fn of(top: &Path, oid: &str) -> Result<Self> {
        let listed = run_git(top, &["ls-tree", "-r", "-z", "--full-tree", oid])?;
        // `<mode> <kind> <blob>`, a tab and the path.
        let files = listed.split_terminator('\0').map(|entry| {
            let (entry, path) = entry.split_once('\t').unwrap_or_default();
            let blob = entry.rsplit(' ').next().unwrap_or_default().to_owned();
            let is_link = entry.starts_with(LINK);
            (PathBuf::from(path), Entry { blob, is_link })
        });
        Ok(Self {
            top: top.to_path_buf(),
            oid: oid.to_owned(),
            blobs: Blobs::of(top)?,
            files: files.collect(),
        })
    }

    /// The contents of the file the commit has at `place`, from the top: of a link, where it leads.
    fn blob(&self, place: &Path) -> IoResult<Vec<u8>> {
        let entry = self.files.get(place).ok_or(ErrorKind::NotFound)?;
        // As in a partial clone without its remote. Such a file is not one the commit does not
        // have: the run cannot know what it sets.
        let unread = |_| {
            let (place, oid) = (path_text(place), &self.oid);
            Error::other(format!("Git cannot read `{place}` of the commit `{oid}`"))
        };
        self.blobs.read(&entry.blob).map_err(unread)
    }

    /// Whether `path` is a `pyproject.toml` the commit does not have in a directory it has. It
    /// would change how the run reads the code that was there.
    fn leaves_out(&self, path: &Path) -> bool {
        let place = self.resolve(path).ok().and_then(Result::ok);
        path.ends_with("pyproject.toml")
            && place.is_some_and(|place| {
                let dir = place.parent().unwrap_or(&place);
                let after = (Bound::Excluded(dir), Bound::Unbounded);
                let next = self.files.range::<Path, _>(after).next();
                !self.files.contains_key(&place)
                    && next.is_some_and(|(file, _)| file.starts_with(dir))
            })
    }

    /// What [`settings_files::AtCommit::text`] decodes.
    fn contents(&self, path: &Path) -> Option<IoResult<Vec<u8>>> {
        match self.resolve(path) {
            Ok(Ok(place)) => Some(self.blob(&place)),
            // The run reads a path outside by itself, as it may be a pipe, unless only the links
            // of the commit lead there.
            Ok(Err(outside)) => {
                (canonical(path).ok() != canonical(&outside).ok()).then(|| std::fs::read(outside))
            }
            Err(e) => Some(Err(e)),
        }
    }

    /// `path` from the top of the repository as it is written, `None` for one outside it. The
    /// outermost directory that is the top counts: one below may be a link back to it.
    fn below_top(&self, path: &Path) -> Option<PathBuf> {
        let is_top = |dir: &&Path| canonical(dir).is_ok_and(|dir| dir == self.top);
        if let Some(top) = path.ancestors().filter(is_top).last() {
            return Some(path.strip_prefix(top).ok()?.to_path_buf());
        }
        // A link outside the repository leads into it.
        Some(own_path(path).strip_prefix(&self.top).ok()?.to_path_buf())
    }

    /// Where `path` leads through the links of the commit: a place from the top, or `Err` of the
    /// path it has outside the repository.
    fn resolve(&self, path: &Path) -> IoResult<Result<PathBuf, PathBuf>> {
        let mut path = std::path::absolute(path)?;
        for _ in 0..=MOST_LINKS {
            let Some(below) = self.below_top(&path) else {
                // A link outside the repository may lead back into it.
                let outside = own_path(&path);
                let Ok(target) = std::fs::read_link(&outside) else {
                    return Ok(Err(path));
                };
                path = outside.parent().unwrap_or(&outside).join(target);
                continue;
            };
            let (mut parts, mut place) = (below.components(), PathBuf::new());
            let elsewhere = loop {
                match parts.next() {
                    None => return Ok(Ok(place)),
                    Some(Component::ParentDir) if place.pop() => {}
                    Some(Component::ParentDir) => {
                        break self.top.parent().unwrap_or(&self.top).to_path_buf();
                    }
                    Some(part) => {
                        place.push(part);
                        if self.files.get(&place).is_some_and(|entry| entry.is_link) {
                            let target = self.blob(&place)?;
                            place.pop();
                            let target = String::from_utf8_lossy(&target).into_owned();
                            break self.top.join(place).join(target);
                        }
                    }
                }
            };
            path = elsewhere.components().chain(parts).collect();
        }
        Err(ErrorKind::NotFound.into())
    }
}

impl settings_files::AtCommit for AtCommit {
    fn text(&self, path: &Path) -> Option<IoResult<String>> {
        let not_text = |e| Error::new(ErrorKind::InvalidData, e);
        let contents = self.contents(path)?;
        Some(contents.and_then(|contents| String::from_utf8(contents).map_err(not_text)))
    }

    fn place(&self, path: &Path) -> IoResult<PathBuf> {
        let place = self.resolve(path)?;
        let outside = |path: PathBuf| canonical(&path).unwrap_or(path);
        Ok(place.map_or_else(outside, |place| self.top.join(place)))
    }
}

/// The settings of the process are those of a commit.
#[derive(Debug)]
pub(super) struct Lock {
    /// Those of the commit, unless the disk has the same.
    ignore_files: Option<IgnoreFiles>,
}

impl Lock {
    /// Read the settings files as `commit` has them for the rest of the process, and the project
    /// with its ignore files and with the manifests that say where packages are and what a build
    /// makes, where it has them.
    pub(super) fn on(commit: &Arc<AtCommit>) -> Result<Self> {
        let ignore_files = IgnoreFiles::of(commit)?;
        settings_files::lock(Arc::clone(commit) as Arc<dyn settings_files::AtCommit>);
        let is_manifest =
            |path: &Path| path.ends_with("pyproject.toml") || path.ends_with("setup.cfg");
        for rel in commit.files.keys().filter(|rel| is_manifest(rel)) {
            // One that leads nowhere is none.
            if let Err(e) = commit.resolve(&commit.top.join(rel))
                && e.kind() != ErrorKind::NotFound
            {
                return Err(e.into());
            }
        }
        let at = Arc::clone(commit);
        let manifests = move |path: &Path| {
            let text = is_manifest(path).then(|| settings_files::locked(path))??;
            let missing = (text.as_ref()).is_err_and(|e| e.kind() == ErrorKind::NotFound);
            // The change may add a package, with its manifest.
            let is_added = missing && path.ends_with("pyproject.toml") && !at.leaves_out(path);
            (!is_added).then(|| text.map(String::into_bytes))
        };
        let shown = (ignore_files.as_ref()).map(|files| (commit.top.clone(), files.0.clone()));
        ProjectTree::lock_disk(Arc::new(manifests), shown);
        Ok(Self { ignore_files })
    }
}

/// A directory with the ignore files of a commit in their places and nothing else, for the walks
/// of a locked run. Removed when dropped.
#[derive(Debug)]
struct IgnoreFiles(PathBuf);

impl IgnoreFiles {
    /// The ignore files of `commit`, `None` when the disk has the same.
    fn of(commit: &AtCommit) -> Result<Option<Self>> {
        let top = &commit.top;
        let named = |path: &&Path| is_ignore_file(path);
        let on_disk = |rel: &Path| {
            let contents = std::fs::read(top.join(rel)).ok()?;
            Some((rel.to_path_buf(), contents))
        };
        let tracked = run_git(top, &["ls-files", "--cached", "-z"])?;
        let tracked: BTreeSet<&Path> = tracked.split_terminator('\0').map(Path::new).collect();
        let others = run_git(top, &["ls-files", "--others", "-z"])?;
        let others: BTreeSet<&Path> = (others.split_terminator('\0').map(Path::new))
            .filter(named)
            .collect();
        let files = Self::make()?;
        let exclude = run_git(top, &["rev-parse", "--git-path", "info/exclude"])?;
        let exclude = std::fs::read(top.join(exclude.trim_end())).unwrap_or_default();
        files.write(Path::new(".git/info/exclude"), &exclude)?;
        let mut before = BTreeMap::new();
        for rel in commit.files.keys().filter(|path| is_ignore_file(path)) {
            let path = top.join(rel);
            let contents = commit.contents(&path);
            match contents.unwrap_or_else(|| std::fs::read(&path)) {
                Ok(contents) => {
                    files.write(rel, &contents)?;
                    before.insert(rel.clone(), contents);
                }
                Err(e) if e.kind() == ErrorKind::NotFound => {}
                Err(e) => return Err(e.into()),
            }
        }
        // One Git ignored already is part of no change.
        let ignored = files.ignored(top, others.iter().map(|path| path_text(path)))?;
        for (rel, contents) in others.iter().filter_map(|rel| on_disk(rel)) {
            let dir = rel.parent().unwrap_or(&rel);
            let after = (Bound::Excluded(dir), Bound::Unbounded);
            let now = tracked.range::<Path, _>(after).next().copied();
            let then = commit.files.range::<Path, _>(after).next();
            let next = now.into_iter().chain(then.map(|(path, _)| path.as_path()));
            let tracks = next.into_iter().any(|path| path.starts_with(dir));
            // As a tool writes it for its cache (`.ruff_cache/.gitignore`): Git sees nothing of
            // the directory.
            let hides_itself = !tracks
                && rel.ends_with(".gitignore")
                && (contents.split(|&byte| byte == b'\n'))
                    .any(|line| line.trim_ascii_end() == b"*");
            if hides_itself || ignored.contains(&*path_text(&rel)) {
                files.write(&rel, &contents)?;
                before.insert(rel, contents);
            }
        }
        let now = tracked.into_iter().filter(named).chain(others);
        let now: BTreeMap<PathBuf, Vec<u8>> = now.filter_map(on_disk).collect();
        Ok((before != now).then_some(files))
    }

    fn make() -> Result<Self> {
        let mut dirs = (0..u32::MAX).map(|n| {
            let name = format!("heki-ignore-files-{}-{n}", std::process::id());
            let dir = std::env::temp_dir().join(name);
            (std::fs::create_dir(&dir), dir)
        });
        // Another container may have a process of this number.
        let taken = |made: &IoResult<()>| {
            (made.as_ref()).is_err_and(|e| e.kind() == ErrorKind::AlreadyExists)
        };
        let (made, dir) = dirs.find(|(made, _)| !taken(made)).expect("a free name");
        made.with_context(|| path_text(&dir))?;
        let files = Self(dir);
        // The files of Git count only in a working tree: a `.git` with these three.
        for part in [".git/objects", ".git/refs"] {
            let part = files.0.join(part);
            std::fs::create_dir_all(&part).with_context(|| path_text(&part))?;
        }
        files.write(Path::new(".git/HEAD"), b"ref: refs/heads/main\n")?;
        Ok(files)
    }

    fn write(&self, rel: &Path, contents: &[u8]) -> Result<()> {
        let path = self.0.join(rel);
        std::fs::create_dir_all(path.parent().unwrap_or(&self.0))
            .and_then(|()| std::fs::write(&path, contents))
            .with_context(|| path_text(&path))
    }

    /// Those of `paths`, from the top of the repository, that Git ignores by these files.
    fn ignored(&self, top: &Path, paths: impl Iterator<Item = String>) -> Result<BTreeSet<String>> {
        let paths: String = paths.flat_map(|path| [path, "\0".to_owned()]).collect();
        self.write(Path::new(".git/asked"), paths.as_bytes())?;
        let git_dir = run_git(top, &["rev-parse", "--absolute-git-dir"])?;
        let ignored = Command::new("git")
            .arg(format!("--git-dir={}", git_dir.trim_end()))
            .arg(format!("--work-tree={}", self.0.display()))
            .args(["check-ignore", "--no-index", "-z", "--stdin"])
            .current_dir(&self.0)
            .stdin(File::open(self.0.join(".git/asked"))?)
            .stderr(Stdio::inherit())
            .output()?;
        // 1: Git ignores none of them.
        let answered = matches!(ignored.status.code(), Some(0 | 1));
        ensure!(answered, "`git check-ignore` failed for `--locked-config`");
        let ignored = String::from_utf8_lossy(&ignored.stdout);
        Ok(ignored.split_terminator('\0').map(str::to_owned).collect())
    }
}

impl Drop for IgnoreFiles {
    fn drop(&mut self) {
        _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The files of the working tree at `top` that Git neither tracks nor ignores, by the ignore files
/// of a locked run when they are not those of the disk: the new files of a change.
pub(super) fn untracked(top: &Path, lock: Option<&Lock>) -> Result<Vec<String>> {
    let listed = |args: &[&str]| -> Result<Vec<String>> {
        let listed = run_git(top, args)?;
        Ok(listed.split_terminator('\0').map(str::to_owned).collect())
    };
    let Some(files) = lock.and_then(|lock| lock.ignore_files.as_ref()) else {
        return listed(&["ls-files", "--others", "--exclude-standard", "-z"]);
    };
    let mut untracked = listed(&["ls-files", "--others", "-z"])?;
    let ignored = files.ignored(top, untracked.iter().cloned())?;
    untracked.retain(|path| !ignored.contains(path));
    Ok(untracked)
}

impl SinceDiff {
    /// The settings files heki reads for `env` that the change edits, adds or removes, by the path
    /// a message shows. A `pyproject.toml` counts only with a change of the settings in it.
    fn changed_settings<C>(
        &self,
        args: &CheckArgs,
        env: &ProjectEnv<C>,
        snapshot: bool,
    ) -> Vec<String> {
        let mut files = settings_places(&args.analysis, env);
        files.retain(|path| snapshot || !path.ends_with(SNAPSHOT_FILE));
        files.extend(self.changed.iter().filter(|p| is_ignore_file(p)).cloned());
        if let (Some(_), Ok(commit)) = (&self.base.lock, self.base.commit()) {
            let left_out = self.changed.iter().filter(|path| commit.leaves_out(path));
            files.extend(left_out.cloned());
        }
        files.retain(|path| self.changed.contains(path) && self.changes_heki(path));
        let cwd = std::env::current_dir()
            .ok()
            .and_then(|dir| canonical(&dir).ok());
        let shown = |path: &PathBuf| {
            let below = cwd.as_ref().and_then(|cwd| path.strip_prefix(cwd).ok());
            format!("`{}`", shown_text(below.unwrap_or(path)))
        };
        files.iter().map(shown).collect()
    }

    /// Whether the change of the settings file `path` is one of the settings heki reads.
    fn changes_heki(&self, path: &Path) -> bool {
        if !path.ends_with("pyproject.toml") {
            return true;
        }
        let settings = |text: String| -> Option<Vec<Option<toml::Value>>> {
            let table: toml::Table = toml::from_str(&text).ok()?;
            let read = SETTINGS_IN_PYPROJECT.iter().map(|keys| {
                let (first, rest) = keys.split_first()?;
                rest.iter()
                    .try_fold(table.get(*first)?, |at, key| at.get(key))
                    .cloned()
            });
            Some(read.collect())
        };
        let commit = self.base.commit().ok();
        let before =
            commit.and_then(|commit| settings_files::AtCommit::text(&**commit, path)?.ok());
        before.and_then(settings) != std::fs::read_to_string(path).ok().and_then(settings)
    }

    /// Say whose settings the run uses when the change edits them.
    pub(super) fn note_settings<C>(&self, args: &CheckArgs, env: &ProjectEnv<C>, snapshot: bool) {
        let changed = self.changed_settings(args, env, snapshot);
        let (git_ref, format) = (&self.git_ref, args.output_format);
        if changed.is_empty() {
            return;
        }
        let changed = changed.join(", ");
        if self.base.lock.is_none() {
            log!(
                format,
                "note: this change edits {changed}, and the run uses the edited settings; `--locked-config` uses those of `{git_ref}`"
            );
        } else if env.cfg.configured {
            log!(
                format,
                "note: the run uses the settings of `{git_ref}`; what this change does to {changed} counts once it is merged"
            );
        } else {
            log!(
                format,
                "note: `{git_ref}` has no heki configuration, so the run uses the default settings; what this change does to {changed} counts once it is merged"
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use heki_rules::project::IGNORE_FILES;

    #[test]
    fn an_ignore_file_is_known_by_its_name() {
        assert!((IGNORE_FILES.iter()).all(|name| is_ignore_file(&Path::new("a").join(name))));
        assert!(!is_ignore_file(Path::new("a/b.gitignore")));
    }
}
