//! Whether heki reads how the project's distribution is built, and so which files it ships.

use super::ProjectTree;
use std::path::Path;

/// What decides the files the project's distribution ships, as far as heki reads it
/// ([`super::ModuleLayout::distribution`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Distribution {
    /// A build heki reads: setuptools (also when no backend is named), Hatch, uv or Flit,
    /// without a setting heki does not read.
    #[default]
    Read,
    /// No packaging metadata: no `pyproject.toml` with a `[build-system]` or `[project]` table,
    /// no `setup.py`, and no `setup.cfg` that configures setuptools. Nothing says the project
    /// is a distribution that ships its files.
    Undeclared,
    /// What heki does not read decides them, named here: a backend other than those, a setting
    /// of one that adds, renames or drops files, a `setup.cfg` setuptools reads, or a `setup.py`.
    Unread(String),
}

impl Distribution {
    /// The distribution of the project at `root`, as its `pyproject.toml` describes the build
    /// (`build`), with the build files at the root (`files`): a `setup.py`, and a `setup.cfg`
    /// that configures setuptools ([`heki_env::setup_cfg_builds`]). heki names modules from the
    /// `source_roots`, so it reads no build that takes them from another directory.
    pub(super) fn detect(
        root: &Path,
        build: Option<&heki_env::Build>,
        files: &ProjectTree,
        source_roots: &[String],
    ) -> Self {
        let is_root = |dir: &String| match dir.as_str() {
            // The other roots are those of a workspace's members.
            "." => source_roots.iter().all(|root| root.contains('/')),
            _ => source_roots.contains(dir),
        };
        let setup_cfg = root.join("setup.cfg");
        let configures = || {
            files.is_file(&setup_cfg)
                && (files.read_text(&setup_cfg)).is_ok_and(|text| heki_env::setup_cfg_builds(&text))
        };
        match build.filter(|b| b.declares) {
            Some(heki_env::Build {
                unread: Some(what), ..
            }) => Self::Unread(what.clone()),
            _ if files.is_file(&root.join("setup.py")) => Self::Unread("`setup.py`".to_owned()),
            Some(b) if b.setuptools && configures() => Self::Unread("`setup.cfg`".to_owned()),
            Some(b) => (b.roots.iter().find(|(_, dir)| !is_root(dir)))
                .map_or(Self::Read, |(setting, _)| {
                    Self::Unread((*setting).to_owned())
                }),
            None if configures() => Self::Unread("`setup.cfg`".to_owned()),
            None => Self::Undeclared,
        }
    }
}
