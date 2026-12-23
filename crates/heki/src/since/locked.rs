//! The settings of a `--since` run and the change they are of: which settings files the change
//! edits, and, with `--locked-config`, those files as the base of the diff has them.
//!
//! A change under check may loosen what checks it: an `ignore` in `heki.toml`, an entry in the
//! baseline, a pattern in `.hekiignore`. A locked run reads the configuration, its includes, the
//! baseline, the snapshot and the ignore files from the commit, so none of that counts until the
//! change is merged. Settings the commit does not have yet are left out: the run uses heki's
//! defaults, which deny more than any configuration that loosens them.

use super::base::Blobs;
use super::{SinceDiff, is_ignore_file, is_python_path, own_place, run_git};
use crate::check::{baseline_path, shown_text};
use crate::{AnalysisArgs, OutputFormat};
use anyhow::{Context as _, Result};
use heki_diagnostics::path_text;
use heki_env::{HekiConfig, settings_files};
use heki_rules::project::{ProjectEnv, canonical, not_ignored, own_path};
use std::collections::BTreeSet;
use std::io::{Error, ErrorKind, Result as IoResult};
use std::path::{Component, Path, PathBuf};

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
/// be a link that the change points elsewhere. `None` for a path outside it.
fn place_at(top: &Path, path: &Path) -> Option<String> {
    let path = std::path::absolute(path).ok()?;
    let is_top = |dir: &&Path| canonical(dir).is_ok_and(|dir| dir == top);
    let own;
    let below = if let Some(above) = path.ancestors().find(is_top) {
        path.strip_prefix(above).ok()?
    } else {
        // A link outside the repository leads into it.
        own = own_path(&path);
        own.strip_prefix(top).ok()?
    };
    let mut place = PathBuf::new();
    for part in below.components() {
        if part == Component::ParentDir {
            place.pop();
        } else {
            place.push(part);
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

/// The Python files that no ignore file of a commit leaves out: the ones a change adds to an
/// ignore file are in them.
#[derive(Debug, Clone)]
pub(super) struct Kept {
    pub(super) files: BTreeSet<PathBuf>,
    /// Those the commit does not have. Git does not list one as untracked once it is ignored.
    pub(super) new: BTreeSet<PathBuf>,
}

/// The files the ignore files of the commit `oid` keep, `None` when none of them is among the
/// files that `changed` since.
pub(super) fn kept_files(
    top: &Path,
    oid: &str,
    changed: &BTreeSet<PathBuf>,
) -> Result<Option<Kept>> {
    if !changed.iter().any(|path| is_ignore_file(path)) {
        return Ok(None);
    }
    let now = run_git(top, &["ls-files", "--cached", "--others", "-z"])?;
    let before = run_git(
        top,
        &["ls-tree", "-r", "--name-only", "-z", "--full-tree", oid],
    )?;
    let before: BTreeSet<&Path> = before.split_terminator('\0').map(Path::new).collect();
    let now = now.split_terminator('\0').map(Path::new);
    let known: BTreeSet<&Path> = now.chain(before.iter().copied()).collect();
    let commit = AtCommit::of(top, oid)?;
    let mirror = Mirror::new()?;
    for rel in known.iter().filter(|rel| is_ignore_file(rel)) {
        let path = top.join(rel);
        let text = if changed.contains(&own_path(&path)) {
            commit.text_at(&path_text(rel))
        } else {
            std::fs::read_to_string(&path)
        };
        // One the change adds says nothing yet, and one that cannot be read says nothing in a
        // walk either.
        if let Ok(text) = text {
            mirror.write(rel, &text)?;
        }
    }
    let exclude = run_git(top, &["rev-parse", "--git-path", "info/exclude"])?;
    if let Ok(text) = std::fs::read_to_string(top.join(exclude.trim_end())) {
        mirror.write(Path::new(".git/info/exclude"), &text)?;
    }
    let python = known.iter().filter(|rel| is_python_path(rel));
    let (mut files, mut new) = (BTreeSet::new(), BTreeSet::new());
    for rel in not_ignored(&mirror.0, python.copied()) {
        let path = top.join(rel);
        // The analysis knows a link by the file it leads to.
        if !path.is_symlink() {
            let path = own_path(&path);
            if !before.contains(rel) {
                new.insert(path.clone());
            }
            files.insert(path);
        }
    }
    Ok(Some(Kept { files, new }))
}

/// A directory with the ignore files of a working tree and nothing else, removed when dropped.
struct Mirror(PathBuf);

impl Mirror {
    fn new() -> Result<Self> {
        let dir = std::env::temp_dir().join(format!("heki-ignore-files-{}", std::process::id()));
        _ = std::fs::remove_dir_all(&dir);
        let mirror = Self(dir);
        // The files of Git count only in a working tree: a `.git` with these three.
        for part in [".git/objects", ".git/refs"] {
            let part = mirror.0.join(part);
            std::fs::create_dir_all(&part).with_context(|| path_text(&part))?;
        }
        mirror.write(Path::new(".git/HEAD"), "ref: refs/heads/main\n")?;
        Ok(mirror)
    }

    fn write(&self, rel: &Path, text: &str) -> Result<()> {
        let path = self.0.join(rel);
        std::fs::create_dir_all(path.parent().unwrap_or(&self.0))
            .and_then(|()| std::fs::write(&path, text))
            .with_context(|| path_text(&path))
    }
}

impl Drop for Mirror {
    fn drop(&mut self) {
        _ = std::fs::remove_dir_all(&self.0);
    }
}

impl SinceDiff {
    /// The settings files heki reads for `env` that the change edits, adds or removes, by the path
    /// a message shows. A `pyproject.toml` counts only with a change of its `[tool.heki]`.
    fn changed_settings<C>(&self, analysis: &AnalysisArgs, env: &ProjectEnv<C>) -> Vec<String> {
        let mut files: BTreeSet<PathBuf> = (HekiConfig::FILES.iter())
            .map(|name| env.root.join(name))
            .chain(analysis.config.clone())
            .chain(analysis.snapshot.clone())
            .chain(env.cfg.sources.included.iter().cloned())
            .chain(baseline_path(analysis, env))
            .map(|path| own_place(&path))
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

    /// Whether the change of the settings file `path` is one of heki's settings.
    fn changes_heki(&self, path: &Path) -> bool {
        if !path.ends_with("pyproject.toml") {
            return true;
        }
        let of_heki = |text: String| -> Option<toml::Value> {
            let mut table: toml::Table = toml::from_str(&text).ok()?;
            table.get_mut("tool")?.as_table_mut()?.remove("heki")
        };
        let base = &self.base;
        let before = AtCommit::of(&base.repo_root, &base.oid)
            .ok()
            .and_then(|commit| commit.text(path)?.ok());
        before.and_then(of_heki) != std::fs::read_to_string(path).ok().and_then(of_heki)
    }

    /// Say whose settings the run uses when the change edits them.
    pub(super) fn note_settings<C>(
        &self,
        analysis: &AnalysisArgs,
        env: &ProjectEnv<C>,
        format: OutputFormat,
    ) {
        let (changed, git_ref) = (self.changed_settings(analysis, env), &self.git_ref);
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
