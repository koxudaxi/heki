//! What an installation of the project that follows its `uv.lock` installs without extras and
//! development groups. The answer holds at least what any such installation has: every version the
//! lock has of a distribution counts, and every environment marker counts as true.

use super::{Declared, normalize_distribution};
use crate::markers::Supported;
use crate::{HekiConfig, settings_files};
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// What the `uv.lock` beside the `pyproject.toml` says ([`HekiConfig::read_uv_lock`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Locked {
    /// No rule asked for it.
    #[default]
    Unread,
    /// Nothing heki can use: there is no lock, uv wrote it in a format heki does not know, it is
    /// not the project's, or `pyproject.toml` changed since.
    Unknown,
    /// The distributions the project's dependencies install, themselves included, normalized.
    Installs(BTreeSet<String>),
}

// A field the lock lacks is empty: heki then finds no entry to follow, or no version it knows.
#[derive(Default, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
struct Lock {
    version: u32,
    requires_python: Option<String>,
    #[serde(rename = "package")]
    packages: Vec<Package>,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
struct Package {
    name: String,
    /// Where uv takes it from: `{ editable = "." }` is the project itself.
    source: toml::Table,
    dependencies: Vec<Requirement>,
    optional_dependencies: BTreeMap<String, Vec<Requirement>>,
    metadata: Metadata,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
struct Metadata {
    /// The requirements of the project as uv read them from `pyproject.toml`.
    requires_dist: Vec<Requirement>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Requirement {
    name: String,
    extra: Vec<String>,
    marker: String,
}

impl HekiConfig {
    /// Read [`Declared::locked`] from the `uv.lock` in the project root `root`, for a project
    /// that declares extras: only there does a rule ask for it.
    pub fn read_uv_lock(&mut self, root: &Path) {
        let own = self.project_name.as_deref().map(normalize_distribution);
        let Some(declared) = (self.declared.as_mut()).filter(|d| !d.extras.is_empty()) else {
            return;
        };
        declared.locked = settings_files::read(&root.join("uv.lock"))
            .ok()
            .zip(own)
            .and_then(|(text, own)| installed_by(&text, &own, declared))
            .map_or(Locked::Unknown, Locked::Installs);
    }

    /// The path of the `uv.lock` of the project at `root`, there or not, when
    /// [`Self::read_uv_lock`] asked for it: a change of the file may change a report.
    pub fn uv_lock_asked(&self, root: &Path) -> Option<PathBuf> {
        let declared = self.declared.as_ref()?;
        (declared.locked != Locked::Unread).then(|| root.join("uv.lock"))
    }
}

/// What the lock `text` installs with the project `own`, itself left out. `None` when heki does
/// not know the format, when the lock has no entry of a project of the name in its own
/// directory or names a package it does not hold, or when the requirements uv read are not the
/// ones `declared` has.
fn installed_by(text: &str, own: &str, declared: &Declared) -> Option<BTreeSet<String>> {
    let lock: Lock = toml::from_str(&without_files(text)).ok()?;
    let mut packages: BTreeMap<&str, Vec<&Package>> = BTreeMap::new();
    for package in &lock.packages {
        packages.entry(&package.name).or_default().push(package);
    }
    let entry = (packages.get(own)?.iter()).find(|package| {
        let from = |key: &&str| package.source.get(*key).and_then(|d| d.as_str()) == Some(".");
        ["editable", "virtual", "directory"].iter().any(from)
    })?;
    if lock.version != 1 || !is_current(&lock, entry, declared) {
        return None;
    }
    let mut asked = BTreeSet::from([(own, None)]);
    let mut next = vec![(own, None)];
    while let Some((name, extra)) = next.pop() {
        for package in packages.get(name)? {
            let required = match extra {
                None => Some(&package.dependencies),
                Some(extra) => package.optional_dependencies.get(extra),
            };
            for requirement in required.into_iter().flatten() {
                let extras = requirement.extra.iter().map(|extra| Some(extra.as_str()));
                let asks = [None].into_iter().chain(extras);
                let asks = asks.map(|extra| (requirement.name.as_str(), extra));
                next.extend(asks.filter(|asks| asked.insert(*asks)));
            }
        }
    }
    let names = asked.into_iter().map(|(name, _)| name);
    Some(names.filter(|n| *n != own).map(str::to_owned).collect())
}

/// The lock `text` without the files of its packages, which are most of a lock and take most of the
/// time to parse: uv writes each source archive and each wheel on a line of its own.
fn without_files(text: &str) -> String {
    let is_file = |line: &str| {
        let line = line.trim();
        (line.starts_with("{ url = ") && line.ends_with("},"))
            || (line.starts_with("sdist = {") && line.ends_with('}'))
    };
    (text.split_inclusive('\n').filter(|line| !is_file(line))).collect()
}

/// Whether uv read the requirements `declared` has for the project of `entry`: the same
/// distributions as dependencies, and, when one of them is an extra of the project itself, the
/// same ones in the extras.
fn is_current(lock: &Lock, entry: &Package, declared: &Declared) -> bool {
    let supported = Supported::of(lock.requires_python.as_deref());
    let never = |marker: &str| supported.as_ref().is_some_and(|s| s.never_holds(marker));
    let read = |of_extras: bool| -> BTreeSet<&String> {
        (entry.metadata.requires_dist.iter())
            .filter(|r| r.marker.contains("extra") == of_extras && !never(&r.marker))
            .map(|r| &r.name)
            .collect()
    };
    read(false) == declared.dependencies.iter().collect()
        && (!declared.dependencies.contains(&entry.name)
            || read(true) == declared.extras.values().flatten().collect())
}
