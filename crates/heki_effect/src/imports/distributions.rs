//! Which declared distribution provides a module outside the project, and how the project
//! declares it: the premise `IMP302` rests on. The map from a module to the
//! distributions that may provide it is the user's (`[tool.heki.imports] module-distributions`)
//! when it names the module, else the catalog's `provides` rows together with the distributions
//! named like the module or a package holding it (PEP 503 names: `ruamel.yaml` is
//! `ruamel-yaml`). Nothing else may decide it, and an answer it cannot give is no report. What
//! installing the package installs is what its `uv.lock` says ([`Locked::Installs`]). Without one,
//! heki knows only a part: its dependencies and, as the catalog's `requires` rows say, what
//! installing each of them installs with it.

use super::{ImportGraph, Target};
use heki_env::{Declared, HekiConfig, Locked, normalize_distribution};
use heki_kb::EffectiveEcosystemKb;
use rustc_hash::FxHashSet;
use std::collections::{BTreeMap, BTreeSet};

/// The distributions that may provide a module, each declared in an extra
/// (`[project.optional-dependencies]`, `[tool.poetry.extras]`), maybe also in a development
/// group, and none installed with the package ([`Distributions::declared_only`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeclaredOnly {
    /// Each distribution (normalized), with the extras declaring it, ascending.
    pub distributions: Vec<(String, Vec<String>)>,
    /// Why another distribution may still provide the module; `None` when none installed does.
    pub open: Option<Unsettled>,
}

/// Why heki cannot tell that no installed distribution provides a module.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unsettled {
    /// Not every distribution installed with the package is known: the project has dependencies,
    /// and no `uv.lock` that says what they install.
    NoLock,
    /// An installed distribution is named after one that provides it ([`is_named_after`]).
    OtherBuild,
}

/// The project's declarations, the catalog, and the user's map: what [`Self::declared_only`]
/// asks.
pub struct Distributions<'d> {
    declared: &'d Declared,
    kb: &'d EffectiveEcosystemKb,
    user: &'d BTreeMap<String, Vec<String>>,
    /// Every distribution the project declares anywhere, normalized, but the project's own: a
    /// requirement naming the project (`all = ["acme[redis,yaml]"]`) adds its extras, not a
    /// distribution. A distribution of a development group alone that may provide a module
    /// keeps the module out of [`Self::declared_only`].
    names: BTreeSet<&'d str>,
    /// The top-level names of the project's own copies of modules.
    copies: FxHashSet<&'d str>,
    /// What installing the package without extras installs, normalized: what the lock says, and
    /// what heki knows of the dependencies it does not hold ([`installed_with`]).
    installed: BTreeSet<String>,
}

impl<'d> Distributions<'d> {
    /// The declarations of the project `cfg` describes, with the top-level names of its own
    /// copies of modules (`copies`, [`super::ImportGraph::loose_names`]); `None` when they do not
    /// say what installing the package installs: no `pyproject.toml` declaring the
    /// distribution, or dependencies or extras a build backend computes (`[project] dynamic`).
    pub fn of(
        cfg: &'d HekiConfig,
        kb: &'d EffectiveEcosystemKb,
        copies: FxHashSet<&'d str>,
    ) -> Option<Self> {
        let declared = cfg.declared.as_ref()?;
        let computed = ["dependencies", "optional-dependencies"];
        if computed
            .iter()
            .any(|field| declared.dynamic.contains(*field))
        {
            return None;
        }
        let own = cfg.project_name.as_deref().map(normalize_distribution);
        let mut installed = match &declared.locked {
            Locked::Installs(locked) => locked.clone(),
            Locked::Unread | Locked::Unknown => BTreeSet::new(),
        };
        // A lock limited to some environments leaves out the dependencies of the others.
        let left_out = declared.dependencies.difference(&installed);
        let left_out = installed_with(left_out.cloned().collect(), kb);
        installed.extend(left_out);
        let names = (declared.dependencies.iter())
            .chain(declared.extras.values().flatten())
            .chain(declared.groups.values().flatten())
            .filter(|d| own.as_ref() != Some(*d))
            .map(String::as_str)
            .collect();
        Some(Self {
            declared,
            kb,
            user: &cfg.imports.module_distributions,
            names,
            copies,
            installed,
        })
    }

    /// Whether the `uv.lock` says what installing the package installs.
    pub fn follow_the_lock(&self) -> bool {
        matches!(self.declared.locked, Locked::Installs(_))
    }

    /// The distributions that may provide the module `module`, outside the project,
    /// normalized and ascending: the user's map for the longest of `module` and the packages
    /// holding it that it names; without one, the catalog's distributions for it and the
    /// distributions named like it or a package holding it. Empty for a module of the standard
    /// library, and, without the user's map, for one the project may hold a copy of: a module or
    /// package of its top-level name in a directory of the project that is no regular package,
    /// which a `sys.path` entry may name (`setuptools/_vendor/packaging/`).
    pub fn providing(&self, module: &str) -> BTreeSet<String> {
        if heki_env::is_stdlib_module(module) {
            return BTreeSet::new();
        }
        let packages = || {
            (module.match_indices('.').map(|(i, _)| &module[..i])).chain(std::iter::once(module))
        };
        let top = packages().next().unwrap_or(module);
        match self.listed(module) {
            Some(listed) => listed.iter().map(|d| normalize_distribution(d)).collect(),
            None if self.copies.contains(top) => BTreeSet::new(),
            None => (self.kb.distributions_providing(module))
                .chain(packages())
                .map(normalize_distribution)
                .collect(),
        }
    }

    /// The user's map for the module `module`, or for the longest package holding it that the map
    /// names.
    fn listed(&self, module: &str) -> Option<&'d Vec<String>> {
        let packages = module.match_indices('.').map(|(i, _)| &module[..i]);
        (packages.chain([module]).rev()).find_map(|p| self.user.get(p))
    }

    /// The extras declaring a distribution of a module outside the project that `target` may be:
    /// every extra where heki cannot name it.
    pub fn extras_of(&self, graph: &ImportGraph<'_>, target: &Target) -> BTreeSet<&'d str> {
        let name = match target {
            Target::AnyOf(targets) => {
                let each = |t| self.extras_of(graph, t);
                return targets.iter().flat_map(each).collect();
            }
            Target::Module(m) => graph.name(*m),
            Target::PackageOrSubmodule {
                submodule: name, ..
            }
            | Target::Under(name)
            | Target::Missing(name) => name,
            Target::Open => "",
        };
        let top = name.split('.').next().unwrap_or(name);
        if graph.module(top).is_some() {
            return BTreeSet::new();
        }
        let any = matches!(target, Target::Under(_) | Target::Open);
        let providing = self.providing(name);
        (self.declared.extras.iter())
            .filter(|(_, members)| any || !providing.is_disjoint(members))
            .map(|(extra, _)| extra.as_str())
            .collect()
    }

    /// The extras declaring each distribution that may provide `module`, when the project
    /// declares at least one, and each one it declares in an extra, and no distribution that may
    /// provide it is installed with the package.
    pub fn declared_only(&self, module: &str) -> Option<DeclaredOnly> {
        let mut providing = self.providing(module);
        if !providing.is_disjoint(&self.installed) {
            return None;
        }
        providing.retain(|d| self.names.contains(d.as_str()));
        let mut distributions = Vec::new();
        for d in providing {
            let extras: Vec<String> = (self.declared.extras.iter())
                .filter(|(_, members)| members.contains(&d))
                .map(|(name, _)| name.clone())
                .collect();
            if extras.is_empty() {
                return None;
            }
            distributions.push((d, extras));
        }
        let no_lock = !self.declared.dependencies.is_empty() && !self.follow_the_lock();
        // The user's map says which distributions provide the module, whatever their names.
        let other_build = self.listed(module).is_none()
            && (self.installed.iter())
                .any(|i| distributions.iter().any(|(d, _)| is_named_after(i, d)));
        (!distributions.is_empty()).then_some(DeclaredOnly {
            distributions,
            open: (no_lock.then_some(Unsettled::NoLock))
                .or(other_build.then_some(Unsettled::OtherBuild)),
        })
    }
}

/// Whether the name of the distribution `installed` holds the words of `named` in a row: it may be
/// another build of it, with the same modules (`tensorflow-cpu` of `tensorflow`).
fn is_named_after(installed: &str, named: &str) -> bool {
    format!("-{installed}-").contains(&format!("-{named}-"))
}

/// The distributions installing `dependencies` installs, normalized: themselves and, through the
/// catalog's `requires` rows, what each of them installs with it.
fn installed_with(mut installed: BTreeSet<String>, kb: &EffectiveEcosystemKb) -> BTreeSet<String> {
    let mut next: Vec<String> = installed.iter().cloned().collect();
    while let Some(d) = next.pop() {
        let rows =
            (kb.requires.iter()).filter(|row| normalize_distribution(&row.distribution) == d);
        for required in rows.flat_map(|row| &row.distributions) {
            let required = normalize_distribution(required);
            if installed.insert(required.clone()) {
                next.push(required);
            }
        }
    }
    installed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distributions_providing_modules_and_declared_only_in_extras() {
        let set = |names: &[&str]| -> BTreeSet<String> {
            names.iter().map(|n| normalize_distribution(n)).collect()
        };
        let tables = |entries: &[(&str, &[&str])]| -> BTreeMap<String, BTreeSet<String>> {
            (entries.iter())
                .map(|(name, members)| ((*name).to_owned(), set(members)))
                .collect()
        };
        let declared = Declared {
            dependencies: set(&[
                "requests",
                "psycopg2-binary",
                "zope.interface",
                "openinference-instrumentation-litellm",
            ]),
            extras: tables(&[
                ("redis", &["redis", "hiredis", "acme"]),
                ("yaml", &["PyYAML"]),
                ("both", &["orjson"]),
                ("tracing", &["opentelemetry-sdk", "msgpack"]),
            ]),
            groups: tables(&[
                ("test", &["pytest", "orjson", "zope", "opencv-python"]),
                ("lint", &["ruff", "hiredis"]),
                ("docs", &["mkdocs", "ruamel.yaml", "attr"]),
            ]),
            ..Declared::default()
        };
        let mut cfg = HekiConfig {
            project_name: Some("Acme".to_owned()),
            declared: Some(declared),
            ..HekiConfig::default()
        };
        let kb = EffectiveEcosystemKb::load_builtin(&[]).unwrap();
        let extras = |names: &[(&str, &[&str])]| {
            Some(DeclaredOnly {
                distributions: (names.iter())
                    .map(|(d, g)| ((*d).to_owned(), g.iter().map(|g| (*g).to_owned()).collect()))
                    .collect(),
                open: Some(Unsettled::NoLock),
            })
        };
        let distributions = Distributions::of(&cfg, &kb, FxHashSet::default()).unwrap();
        for (module, providing) in [
            ("pytest", &["pytest"][..]),
            // The catalog: `pytest` installs `_pytest`.
            ("_pytest.fixtures", &["pytest", "pytest-fixtures"]),
            // A namespace package's portion is named like the package holding the module.
            ("ruamel.yaml", &["ruamel", "ruamel-yaml"]),
            ("zope.interface", &["zope", "zope-interface"]),
            ("PIL", &["pil", "pillow"]),
            // `attrs` installs `attr`, and there is an unrelated `attr`.
            ("attr", &["attr", "attrs"]),
            ("numpy", &["numpy"]),
            ("json", &[]),
            ("os.path", &[]),
        ] {
            assert_eq!(distributions.providing(module), set(providing), "{module}");
        }
        for (module, found) in [
            ("redis", extras(&[("redis", &["redis"])])),
            ("redis.asyncio", extras(&[("redis", &["redis"])])),
            ("yaml", extras(&[("pyyaml", &["yaml"])])),
            // In an extra and a development group: an extra.
            ("hiredis", extras(&[("hiredis", &["redis"])])),
            ("orjson", extras(&[("orjson", &["both"])])),
            ("msgpack", extras(&[("msgpack", &["tracing"])])),
            // Only in a development group.
            ("pytest", None),
            ("ruamel.yaml.main", None),
            // `zope.interface` may come from `zope` (development) or `zope-interface`
            // (installed).
            ("zope.interface", None),
            ("requests", None),
            // The catalog maps `psycopg2` to `psycopg2-binary`, a dependency.
            ("psycopg2", None),
            // The catalog: the dependency `openinference-instrumentation-litellm` installs
            // `opentelemetry-sdk` with it.
            ("opentelemetry.sdk.trace", None),
            ("numpy", None),
            ("json", None),
            // The project's own name in an extra adds that extra, no distribution.
            ("acme.plugins", None),
        ] {
            assert_eq!(distributions.declared_only(module), found, "{module}");
        }
        // A copy of `ruamel` the project holds outside its packages may be the one imported.
        let copies = Distributions::of(&cfg, &kb, ["ruamel", "packaging"].into_iter().collect());
        let copies = copies.unwrap();
        assert_eq!(copies.providing("ruamel.yaml.main"), set(&[]));
        assert_eq!(copies.providing("pytest"), set(&["pytest"]));
        // The user's map decides for the module and the modules below it.
        cfg.imports.module_distributions = BTreeMap::from([
            ("zope.interface".to_owned(), vec!["Zope".to_owned()]),
            ("cv2".to_owned(), vec!["opencv-contrib-python".to_owned()]),
            (
                "yaml".to_owned(),
                vec!["PyYAML".to_owned(), "requests".to_owned()],
            ),
            (
                "msgpack".to_owned(),
                vec!["msgpack".to_owned(), "ruff".to_owned()],
            ),
            (
                "redis".to_owned(),
                vec!["redis".to_owned(), "orjson".to_owned()],
            ),
        ]);
        let distributions = Distributions::of(&cfg, &kb, FxHashSet::default()).unwrap();
        for (module, providing) in [
            ("zope.interface.verify", &["zope"][..]),
            ("cv2", &["opencv-contrib-python"]),
            ("yaml", &["pyyaml", "requests"]),
            ("pytest", &["pytest"]),
        ] {
            assert_eq!(distributions.providing(module), set(providing), "{module}");
        }
        for (module, found) in [
            ("yaml", None),
            // The project declares no distribution the map gives.
            ("cv2", None),
            // One in an extra, the other only in a development group.
            ("msgpack", None),
            (
                "redis",
                extras(&[("orjson", &["both"]), ("redis", &["redis"])]),
            ),
        ] {
            assert_eq!(distributions.declared_only(module), found, "{module}");
        }
        // Dependencies a build backend computes: nothing is known.
        cfg.declared = Some(Declared {
            dynamic: set(&["dependencies"]),
            ..Declared::default()
        });
        assert!(Distributions::of(&cfg, &kb, FxHashSet::default()).is_none());
        cfg.declared = None;
        assert!(Distributions::of(&cfg, &kb, FxHashSet::default()).is_none());
    }
}
