//! The settings of a `--since` run and the change they are of: which settings files the change
//! edits, and, with `--locked-config`, those files as the base of the diff has them.
//!
//! A change under check may loosen what checks it: an `ignore` in `heki.toml`, an entry in the
//! baseline, a pattern in `.hekiignore`. A locked run reads the configuration, its includes, the
//! baseline, the snapshot and the ignore files from the commit, so none of that counts until the
//! change is merged. Settings the commit does not have yet are left out: the run uses heki's
//! defaults, which deny more than any configuration that loosens them.

use super::base::{Blobs, LINK};
use super::contracts::{self, listed};
use super::{SinceDiff, is_ignore_file, is_python_path, own_place, run_git};
use crate::CheckArgs;
use crate::check::{project_wide_files, shown_text};
use anyhow::{Context as _, Result, ensure};
use heki_diagnostics::path_text;
use heki_effect::ProjectTree;
use heki_env::settings_files::{self, Source, reading};
use heki_rules::SNAPSHOT_FILE;
use heki_rules::project::{
    ProjectError, ProjectOptions, ProjectSources, Settings, canonical, own_path,
};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{Error, ErrorKind, Result as IoResult};
use std::ops::Bound;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, OnceLock};

/// What a run reads in a `pyproject.toml` to decide what it judges and how. By its name a project
/// has the source root `<name>` for the package `<name>/<name>`.
const SETTINGS_IN_PYPROJECT: [&[&str]; 16] = [
    &["build-system"],
    &["project", "name"],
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
    /// The files the change edits, adds or removes.
    changed: OnceLock<BTreeSet<PathBuf>>,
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
            changed: OnceLock::new(),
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
            Ok(Ok(place)) => {
                // Git ignores a file that only the run has, unless the change adds it.
                let changed = self.changed.get();
                let is_added = || changed.is_none_or(|files| changed_place(files, path).is_some());
                (self.files.contains_key(&place) || is_added()).then(|| self.blob(&place))
            }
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

/// Read the settings files as `commit` has them for the rest of the process, and the project with
/// `ignore_files` and with the manifests that say where packages are and what a build makes, where
/// it has them.
pub(super) fn lock(commit: &Arc<AtCommit>, ignore_files: Option<&IgnoreFiles>) -> Result<()> {
    settings_files::lock(Arc::clone(commit) as _);
    let is_manifest = |path: &Path| path.ends_with("pyproject.toml") || path.ends_with("setup.cfg");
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
    let shown = ignore_files.map(|files| (commit.top.clone(), files.0.clone()));
    ProjectTree::lock_disk(Arc::new(manifests), shown);
    Ok(())
}

/// A directory with the ignore files of a commit in their places and nothing else, by which Git and
/// the walks of a locked run tell what the commit ignores. Removed when dropped.
#[derive(Debug)]
pub(super) struct IgnoreFiles(PathBuf);

impl IgnoreFiles {
    /// The ignore files of `commit`, `None` when the disk has the same.
    pub(super) fn of(commit: &AtCommit) -> Result<Option<Self>> {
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
        ensure!(answered, "`git check-ignore` failed");
        let ignored = String::from_utf8_lossy(&ignored.stdout);
        Ok(ignored.split_terminator('\0').map(str::to_owned).collect())
    }
}

impl Drop for IgnoreFiles {
    fn drop(&mut self) {
        _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The new files of a change in the working tree at `top`: those Git does not track and `files`, the
/// ignore files of the base, let it list, as one may hide itself, and the Python files it lists now.
pub(super) fn untracked(top: &Path, files: Option<&IgnoreFiles>) -> Result<Vec<String>> {
    let listed = |args: &[&str]| -> Result<Vec<String>> {
        let listed = run_git(top, args)?;
        Ok(listed.split_terminator('\0').map(str::to_owned).collect())
    };
    let shown = listed(&["ls-files", "--others", "--exclude-standard", "-z"])?;
    let Some(files) = files else {
        return Ok(shown);
    };
    let shown: BTreeSet<String> = shown.into_iter().collect();
    let mut untracked = listed(&["ls-files", "--others", "-z"])?;
    let ignored = files.ignored(top, untracked.iter().cloned())?;
    let is_shown = |path: &String| shown.contains(path) && is_python_path(Path::new(path));
    untracked.retain(|path| !ignored.contains(path) || is_shown(path));
    Ok(untracked)
}

/// The contents of a settings file as text, with the line ends Git keeps.
fn as_text(contents: &[u8]) -> String {
    String::from_utf8_lossy(contents).replace("\r\n", "\n")
}

/// The settings heki reads in the `pyproject.toml` with `text`.
fn settings_in_pyproject(text: &str) -> Option<Vec<Option<toml::Value>>> {
    let table: toml::Table = toml::from_str(text).ok()?;
    let read = SETTINGS_IN_PYPROJECT.iter().map(|keys| {
        let (first, rest) = keys.split_first()?;
        rest.iter()
            .try_fold(table.get(*first)?, |at, key| at.get(key))
            .cloned()
    });
    Some(read.collect())
}

/// Whether `path` gives its contents only to the first who reads it.
fn is_pipe(path: &Path) -> bool {
    path.metadata().is_ok_and(|file| !file.is_file())
}

/// The place by which Git lists the file at `path` as one of `changed`: its own, or where it leads.
pub(super) fn changed_place(changed: &BTreeSet<PathBuf>, path: &Path) -> Option<PathBuf> {
    let mut places = [own_place(path), settings_files::identity(path)].into_iter();
    places.find(|place| changed.contains(place))
}

impl SinceDiff {
    /// The files of the base, which know those of the change.
    pub(super) fn commit(&self) -> Result<&Arc<AtCommit>> {
        let commit = self.base.commit()?;
        commit.changed.get_or_init(|| (*self.changed).clone());
        Ok(commit)
    }

    /// The text the base has for the settings file at `path`, an error when it has none. `None`
    /// when the file is no part of a change: a pipe, which only the run reads, a file outside the
    /// repository, or one Git ignores.
    pub(super) fn text_then(&self, path: &Path) -> Option<IoResult<String>> {
        let contents = (self.commit().ok()?.contents(path)).filter(|_| !is_pipe(path))?;
        Some(contents.map(|contents| as_text(&contents)))
    }

    /// Whether the change edits, adds or removes the settings file at `path`, whatever links lead
    /// to it. In a `pyproject.toml` only the settings count.
    pub(super) fn edits(&self, path: &Path) -> bool {
        let Some(then) = self.text_then(path) else {
            return false;
        };
        let then = then.ok();
        let now = std::fs::read(path).ok().map(|contents| as_text(&contents));
        if path.ends_with("pyproject.toml") {
            let settings = |text: Option<String>| settings_in_pyproject(&text?);
            return settings(then) != settings(now);
        }
        then != now
    }

    /// The ignore files of either side that the change edits.
    pub(super) fn edited_ignore_files(&self) -> Result<Vec<PathBuf>> {
        let commit = self.base.commit()?;
        let then = commit.files.keys().map(|rel| commit.top.join(rel));
        let files = then.chain(self.changed.iter().cloned());
        let files: BTreeSet<PathBuf> = files.filter(|path| is_ignore_file(path)).collect();
        Ok(files.into_iter().filter(|path| self.edits(path)).collect())
    }

    /// The settings of the run of `args` over `project` as the files of `source` write them,
    /// `None` when a pipe gives its configuration, which only the run can read.
    pub(super) fn settings_from<C>(
        &self,
        source: Source,
        args: &CheckArgs,
        project: &ProjectSources<C>,
    ) -> Option<Result<Settings, ProjectError>> {
        if project.env.config_file.as_deref().is_some_and(is_pipe) {
            return None;
        }
        Some(reading(source, || {
            let options = ProjectOptions {
                paths: &project.paths,
                config: settings_files::known(args.analysis.config.as_deref()),
                ..ProjectOptions::default()
            };
            options.configuration()
        }))
    }

    /// Say whose settings the run uses when the change edits them, and, of a locked run, which
    /// contracts the change adds: only a run with the edited settings checks those. Returns whether
    /// it edits any.
    pub(super) fn note_settings<C>(
        &self,
        args: &CheckArgs,
        project: &ProjectSources<C>,
        snapshot: bool,
    ) -> Result<bool> {
        let (git_ref, format, env) = (&self.git_ref, args.output_format, &project.env);
        let edited = (args.locked_config).then(|| self.settings_from(Source::Disk, args, project));
        let edited = edited.flatten().and_then(Result::ok);
        let mut files = project_wide_files(&args.analysis, env);
        files.extend(edited.as_ref().and_then(|(_, file, _)| file.clone()));
        if args.locked_config {
            let commit = self.commit()?;
            let left_out = self.changed.iter().filter(|path| commit.leaves_out(path));
            files.extend(left_out.cloned());
        }
        files.retain(|path| (snapshot || !path.ends_with(SNAPSHOT_FILE)) && self.edits(path));
        files.extend(self.edited_ignore_files()?);
        if files.is_empty() {
            return Ok(false);
        }
        let files: BTreeSet<PathBuf> = (files.into_iter())
            .map(|path| changed_place(&self.changed, &path).unwrap_or(path))
            .collect();
        let shown: Vec<String> = files.iter().map(|path| shown_text(path)).collect();
        let changed = listed(&shown);
        let added = edited.map(|(_, _, cfg)| contracts::added(&env.cfg, &cfg));
        let added = added.unwrap_or_default();
        let (contracts, are) = match added.len() {
            1 => ("contract", "is"),
            _ => ("contracts", "are"),
        };
        let names = listed(added.iter().map(|contract| &contract.name));
        let unchecked = format!(
            ". The {contracts} {names} this change adds {are} not checked in this run: run `heki check` without `--locked-config` too"
        );
        let unchecked = if added.is_empty() { "" } else { &unchecked };
        if !args.locked_config {
            log!(
                format,
                "note: this change edits {changed}, and the run uses the edited settings; `--locked-config` uses those of `{git_ref}`"
            );
        } else if env.cfg.configured {
            log!(
                format,
                "note: the run uses the settings of `{git_ref}`; what this change does to {changed} counts once it is merged{unchecked}"
            );
        } else {
            log!(
                format,
                "note: `{git_ref}` has no heki configuration, so the run uses the default settings; what this change does to {changed} counts once it is merged{unchecked}"
            );
        }
        Ok(true)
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
