//! The settings of a `--since` run and the change they are of: which settings files the change
//! edits, and, with `--locked-config`, those files as the base of the diff has them.
//!
//! A change under check may loosen what checks it: an `ignore` in `heki.toml`, an entry in the
//! baseline, a pattern in `.hekiignore`. A locked run reads the configuration, its includes, the
//! baseline, the snapshot and the ignore files from the commit, so none of that counts until the
//! change is merged. Settings the commit does not have yet are left out: the run uses heki's
//! defaults, which deny more than any configuration that loosens them.

use super::base::Blobs;
use super::{SinceDiff, is_ignore_file, own_place, run_git};
use crate::CheckArgs;
use crate::check::{project_wide_files, shown_text};
use anyhow::{Context as _, Result, bail};
use heki_diagnostics::path_text;
use heki_effect::ProjectTree;
use heki_env::settings_files;
use heki_rules::SNAPSHOT_FILE;
use heki_rules::project::{ProjectEnv, canonical, own_path};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{Error, ErrorKind, Result as IoResult};
use std::path::{Component, Path, PathBuf};
use std::process::Command;

/// What heki takes for a setting in a `pyproject.toml`; the rest of it says what the project is.
const SETTINGS_IN_PYPROJECT: [&[&str]; 5] = [
    &["project", "requires-python"],
    &["tool", "heki"],
    &["tool", "pytest"],
    &["tool", "ruff"],
    &["tool", "ty"],
];

/// The files of a commit, read by the path they have in the working tree.
struct AtCommit {
    top: PathBuf,
    oid: String,
    blobs: Blobs,
}

impl AtCommit {
    fn of(top: &Path, oid: &str) -> Result<Self> {
        Ok(Self {
            top: top.to_path_buf(),
            oid: oid.to_owned(),
            blobs: Blobs::of(top, &["--follow-symlinks"])?,
        })
    }

    /// The text the commit has for `path`, `None` for one outside the repository.
    fn text(&self, path: &Path) -> Option<IoResult<String>> {
        let place = place_at(&self.top, path)?;
        Some(self.text_at(&place))
    }

    fn text_at(&self, place: &str) -> IoResult<String> {
        let entry = self.blobs.entry(&format!("{}:{place}", self.oid));
        let (kind, contents) = entry.map_err(|e| self.why_not(place, e))?;
        let text =
            String::from_utf8(contents).map_err(|e| Error::new(ErrorKind::InvalidData, e))?;
        match kind.as_str() {
            "blob" => Ok(text),
            // A link that leaves the repository, by an absolute path or one from its top. An
            // absolute one that comes back names a file the change may have edited.
            "symlink" if place_at(&self.top, &self.top.join(&text)).is_none() => {
                std::fs::read_to_string(self.top.join(text))
            }
            _ => Err(ErrorKind::NotFound.into()),
        }
    }
}

impl AtCommit {
    /// Git says `missing` of a file the commit does not have and of one whose contents are not
    /// here, as in a partial clone without its remote. Settings of the second kind are no
    /// settings left out: the run cannot know them.
    fn why_not(&self, place: &str, error: Error) -> Error {
        let named = run_git(
            &self.top,
            &["ls-tree", "-z", "--full-tree", &self.oid, "--", place],
        );
        if error.kind() == ErrorKind::NotFound && named.is_ok_and(|named| named.is_empty()) {
            return error;
        }
        Error::other(format!(
            "Git cannot read `{place}` of the commit `{}`",
            self.oid
        ))
    }
}

/// `path` from the top of the repository, the directories on the way as they are written: one may
/// be a link that the change points elsewhere, also back to the top. `None` for a path outside it.
fn place_at(top: &Path, path: &Path) -> Option<String> {
    let path = std::path::absolute(path).ok()?;
    let is_top = |dir: &&Path| canonical(dir).is_ok_and(|dir| dir == top);
    let written = (path.ancestors().filter(is_top)).filter_map(|top| path.strip_prefix(top).ok());
    let own = own_path(&path);
    written
        .filter_map(without_parents)
        .last()
        // A link outside the repository leads into it.
        .or_else(|| without_parents(own.strip_prefix(top).ok()?))
}

/// `path` with its `..` resolved as it is written, `None` when they lead above its start.
fn without_parents(path: &Path) -> Option<String> {
    let mut place = PathBuf::new();
    for part in path.components() {
        if part != Component::ParentDir {
            place.push(part);
        } else if !place.pop() {
            return None;
        }
    }
    Some(path_text(&place))
}

/// Read the settings files as the commit `oid` of the repository at `top` has them, for the rest
/// of the process.
pub(super) fn lock_settings(top: &Path, oid: &str) -> Result<()> {
    let commit = AtCommit::of(top, oid)?;
    settings_files::lock(Box::new(move |path| commit.text(path)));
    Ok(())
}

/// A directory with the ignore files of a commit in their places and nothing else, for the walks
/// of a locked run. Removed when dropped.
#[derive(Debug)]
pub(super) struct IgnoreFiles(PathBuf);

impl IgnoreFiles {
    /// The ignore files of the commit `oid`, `None` when the disk has the same. One that Git
    /// ignores (`.venv/.gitignore`) is part of no change and stands for both.
    pub(super) fn of(top: &Path, oid: &str) -> Result<Option<Self>> {
        let named = |args: &[&str]| -> Result<Vec<PathBuf>> {
            let names = run_git(top, args)?;
            let names = names.split_terminator('\0').map(PathBuf::from);
            Ok(names.filter(|path| is_ignore_file(path)).collect())
        };
        let on_disk = |rel: PathBuf| {
            let text = std::fs::read_to_string(top.join(&rel)).ok()?;
            Some((rel, text))
        };
        let now = named(&["ls-files", "--cached", "--others", "-z"])?;
        let now: BTreeMap<PathBuf, String> = now.into_iter().filter_map(on_disk).collect();
        let ignored = [
            "ls-files",
            "--others",
            "--ignored",
            "--exclude-standard",
            "-z",
        ];
        let ignored = named(&ignored)?.into_iter().filter_map(on_disk);
        let mut before: BTreeMap<PathBuf, String> = ignored.collect();
        let commit = AtCommit::of(top, oid)?;
        for rel in named(&["ls-tree", "-r", "--name-only", "-z", "--full-tree", oid])? {
            match commit.text_at(&path_text(&rel)) {
                Ok(text) => _ = before.insert(rel, text),
                Err(e) if e.kind() == ErrorKind::NotFound => {}
                Err(e) => return Err(e.into()),
            }
        }
        if before == now {
            return Ok(None);
        }
        let files = Self::make()?;
        for (rel, text) in &before {
            files.write(rel, text)?;
        }
        let exclude = run_git(top, &["rev-parse", "--git-path", "info/exclude"])?;
        if let Ok(text) = std::fs::read_to_string(top.join(exclude.trim_end())) {
            files.write(Path::new(".git/info/exclude"), &text)?;
        }
        Ok(Some(files))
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
        files.write(Path::new(".git/HEAD"), "ref: refs/heads/main\n")?;
        Ok(files)
    }

    fn write(&self, rel: &Path, text: &str) -> Result<()> {
        let path = self.0.join(rel);
        std::fs::create_dir_all(path.parent().unwrap_or(&self.0))
            .and_then(|()| std::fs::write(&path, text))
            .with_context(|| path_text(&path))
    }

    /// `tree` as these ignore files show it.
    pub(super) fn shown(&self, tree: ProjectTree, top: &Path) -> ProjectTree {
        tree.with_ignore_files(top, &self.0)
    }

    /// The files of the working tree at `top` that Git neither tracks nor ignores by these.
    fn untracked(&self, top: &Path) -> Result<String> {
        let untracked = run_git(top, &["ls-files", "--others", "-z"])?;
        let asked = self.0.join(".git/untracked");
        std::fs::write(&asked, &untracked).with_context(|| path_text(&asked))?;
        let git_dir = run_git(top, &["rev-parse", "--absolute-git-dir"])?;
        let ignored = Command::new("git")
            .arg(format!("--git-dir={}", git_dir.trim_end()))
            .arg(format!("--work-tree={}", self.0.display()))
            .args(["check-ignore", "--no-index", "-z", "--stdin"])
            .current_dir(&self.0)
            .stdin(File::open(&asked)?)
            .output()?;
        // 1: Git ignores none of them.
        if !matches!(ignored.status.code(), Some(0 | 1)) {
            let stderr = String::from_utf8_lossy(&ignored.stderr).trim().to_owned();
            bail!("`git check-ignore` failed for `--locked-config`: {stderr}");
        }
        let ignored = String::from_utf8_lossy(&ignored.stdout);
        let ignored: BTreeSet<&str> = ignored.split_terminator('\0').collect();
        let untracked = untracked.split_inclusive('\0');
        Ok(untracked
            .filter(|path| !ignored.contains(path.trim_end_matches('\0')))
            .collect())
    }
}

impl Drop for IgnoreFiles {
    fn drop(&mut self) {
        _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The files of the working tree at `top` that Git neither tracks nor ignores, by the ignore files
/// of a locked run when they are not those of the disk: the new files of a change, each ended by a
/// NUL.
pub(super) fn untracked(top: &Path, ignore_files: Option<&IgnoreFiles>) -> Result<String> {
    match ignore_files {
        Some(files) => files.untracked(top),
        None => run_git(top, &["ls-files", "--others", "--exclude-standard", "-z"]),
    }
}

/// The disk as a locked run reads it: the manifests and `setup.cfg` that say where packages are
/// and what a build makes are those of the commit, where it has them.
pub(super) fn disk() -> ProjectTree {
    ProjectTree::reading(Box::new(|path| {
        let is_manifest = path.ends_with("pyproject.toml") || path.ends_with("setup.cfg");
        let text = settings_files::locked(path).filter(|_| is_manifest)?;
        let missing = (text.as_ref()).is_err_and(|e| e.kind() == ErrorKind::NotFound);
        (!missing).then(|| text.map(String::into_bytes))
    }))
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
        let mut files: BTreeSet<PathBuf> = (project_wide_files(&args.analysis, env).iter())
            .filter(|path| snapshot || !path.ends_with(SNAPSHOT_FILE))
            .map(|path| own_place(path))
            .collect();
        files.extend(self.changed.iter().filter(|p| is_ignore_file(p)).cloned());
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
        let settings = |text: String| -> Option<Vec<toml::Value>> {
            let table: toml::Table = toml::from_str(&text).ok()?;
            let read = SETTINGS_IN_PYPROJECT.iter().filter_map(|keys| {
                let (first, rest) = keys.split_first()?;
                rest.iter()
                    .try_fold(table.get(*first)?, |at, key| at.get(key))
            });
            Some(read.cloned().collect())
        };
        let base = &self.base;
        let before = AtCommit::of(&base.repo_root, &base.oid)
            .ok()
            .and_then(|commit| commit.text(path)?.ok());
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
        if !self.base.locked {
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
    fn a_path_is_placed_by_the_directories_it_is_written_with() {
        let top = canonical(&std::env::temp_dir()).unwrap();
        let place = |path: &str| place_at(&top, &top.join(path));
        assert_eq!(place("a/heki.toml").as_deref(), Some("a/heki.toml"));
        assert_eq!(place("a/../b/heki.toml").as_deref(), Some("b/heki.toml"));
        assert_eq!(place_at(&top.join("a"), &top.join("b/heki.toml")), None);
    }

    #[test]
    fn an_ignore_file_is_known_by_its_name() {
        assert!((IGNORE_FILES.iter()).all(|name| is_ignore_file(&Path::new("a").join(name))));
        assert!(!is_ignore_file(Path::new("a/b.gitignore")));
    }
}
