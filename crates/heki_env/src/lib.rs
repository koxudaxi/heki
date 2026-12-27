//! Environment resolution, `RuntimeProfile`, and Ruff/`t-linter`-compatible `heki` configuration.
//!
//! The feature `contracts`, on by default, holds heki's own configuration: its tables and
//! contracts, their JSON Schemas, and the errors they are explained with. Without it the crate is
//! what another tool reads a Python project with: the runtime profile, the environment, what
//! `pyproject.toml` and `uv.lock` declare, the uv workspace, what is installed, ini files, globs, and
//! the pytest settings.

#[cfg(feature = "contracts")]
mod config;
#[cfg(feature = "contracts")]
mod config_schema;
#[cfg(feature = "contracts")]
mod contract_names;
#[cfg(feature = "contracts")]
mod contracts;
pub mod declared;
#[cfg(feature = "contracts")]
mod defaults;
#[cfg(feature = "contracts")]
pub mod discovery;
#[cfg(feature = "contracts")]
mod empty;
pub mod environment;
#[cfg(feature = "contracts")]
pub mod flags;
#[cfg(feature = "contracts")]
mod fold;
pub mod glob;
#[cfg(feature = "contracts")]
mod import_boundary;
pub mod ini;
#[cfg(feature = "contracts")]
mod inline_suppressions;
#[cfg(feature = "contracts")]
mod layers;
#[cfg(feature = "contracts")]
mod levels;
mod markers;
#[cfg(feature = "contracts")]
pub mod modes;
#[cfg(feature = "contracts")]
pub mod problem;
pub mod project_layout;
#[cfg(feature = "contracts")]
mod published;
pub mod pytest_plugins;
pub mod pytest_settings;
#[cfg(feature = "contracts")]
pub mod regex;
#[cfg(feature = "contracts")]
mod ruff;
#[cfg(feature = "contracts")]
mod schema;
#[cfg(feature = "contracts")]
pub mod segments;
#[cfg(feature = "contracts")]
mod selector;
pub mod settings_files;
mod stdlib;
pub mod uv_workspace;

pub use declared::{
    Build, Declared, EntryPoint, Locked, PackagesFind, builds_extension_modules,
    normalize_distribution, requirement_name, setup_cfg_builds,
};
pub use project_layout::source_root;
pub use pytest_settings::{
    PYTEST_SETTINGS_FILES, TestFiles, pytest_discovery_open, pytest_skips_imported_tests,
};
pub use stdlib::{is_built_in_module, is_stdlib_module};

#[cfg(feature = "contracts")]
pub use {
    config::{
        ArgSlotSetting, CACHE_DIR_NAME, ConfigError, ConfigLayout, ContextTokenReset,
        ContextTokenSetting, CopySanitizerSetting, DataValueSetting, EcosystemOverride,
        ExceptionsConfig, GroupSetting, GroupTable, HekiConfig, ImportsConfig, LambdaParameters,
        LintConfig, NondeterminismSetting, OrderedOutputSetting, Severity, VERSION,
    },
    config_schema::config_schema,
    contract_names::{NamedTwice, contract_label},
    contracts::{
        CallOwnerRule, Contract, EffectBoundaryRule, InvalidationRule, ReadOnlyReturnRule,
        ReadOwnerRule, WalkArgument, WalkEntry, WalkMirrorRule, WalkTable, WriteOwnerRule,
    },
    defaults::with_defaults,
    empty::EmptyContract,
    fold::{
        ConfigSources, DefinedAt, EntryPlace, FoldProblem, UnusedDefaults, UnusedGroup,
        included_files, shown_path,
    },
    import_boundary::ImportBoundaryRule,
    inline_suppressions::{
        AllowTable, DeniedTools, EveryTool, InlineSuppressionTable, InlineSuppressionWord,
        InlineSuppressions, SuppressionTool, SuppressionTools, ToolGroup, ToolSet,
    },
    layers::{Layer, LayerTable, LayersFault},
    levels::{BaselineMode, Reasons, UnmatchedEntries, UnusedAllowances},
    problem::{Docs, Explain, Problem, RemovedEntry, Setting},
    published::{SCHEMA_SITE, published_schema},
    schema::{RemovedFrom, removed_contract_keys},
    selector::{
        AttributeEntry, AttributeTable, CallOwnerTarget, ClassEntry, ClassTable, FunctionEntry,
        FunctionTable, GroupEntry, ImportExclusion, NamesTable, PairTable, PassedTo, ScopeEntry,
        TESTS, names_table_text, takes_function_tables, takes_names_tables,
    },
};

#[cfg(feature = "contracts")]
use config::subject_keys;
use serde::{Deserialize, Serialize};

/// Target Python minor version driving semantics (PEP 709, PEP 649, PEP 810) and KB projection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct PythonVersion {
    pub major: u8,
    pub minor: u8,
}

impl PythonVersion {
    pub const PY311: Self = Self {
        major: 3,
        minor: 11,
    };
    pub const PY312: Self = Self {
        major: 3,
        minor: 12,
    };
    pub const PY313: Self = Self {
        major: 3,
        minor: 13,
    };
    pub const PY314: Self = Self {
        major: 3,
        minor: 14,
    };
    pub const PY315: Self = Self {
        major: 3,
        minor: 15,
    };

    /// The versions heki checks, the oldest first.
    pub const SUPPORTED: [Self; 5] = [
        Self::PY311,
        Self::PY312,
        Self::PY313,
        Self::PY314,
        Self::PY315,
    ];

    pub fn parse_tag(tag: &str) -> Option<Self> {
        Self::SUPPORTED
            .into_iter()
            .find(|version| version.spellings().iter().any(|spelling| spelling == tag))
    }

    /// The two spellings `target-version` reads for the version: `py312` and `3.12`.
    fn spellings(self) -> [String; 2] {
        [self.tag(), format!("{}.{}", self.major, self.minor)]
    }

    /// The regular expression of every spelling [`Self::parse_tag`] reads.
    pub fn tag_pattern() -> String {
        let spellings = Self::SUPPORTED.map(|version| version.spellings().join("|"));
        format!("^({})$", spellings.join("|").replace('.', "\\."))
    }

    /// The `target-version` spelling of the version (`py312`), which [`Self::parse_tag`] reads.
    pub fn tag(self) -> String {
        format!("py{}{}", self.major, self.minor)
    }
}

/// Materialized runtime feature profile (no version branching inside analysis passes).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuntimeProfile {
    pub python_version: PythonVersion,
    /// PEP 709 (3.12+): list/set/dict comprehensions are inlined into enclosing frames.
    pub pep709_inlined_comprehensions: bool,
    /// PEP 649 (3.14+): annotations are evaluated lazily in `__annotate__` scopes.
    pub pep649_deferred_annotations: bool,
    /// PEP 810 (3.15+): explicit `lazy import` / `lazy from ... import ...`.
    pub pep810_lazy_imports: bool,
    /// PEP 661 (3.15+): the builtin `sentinel`, whose objects `copy.copy` and `copy.deepcopy` keep.
    pub pep661_builtin_sentinel: bool,
}

impl From<PythonVersion> for RuntimeProfile {
    fn from(v: PythonVersion) -> Self {
        Self {
            python_version: v,
            pep709_inlined_comprehensions: v >= PythonVersion::PY312,
            pep649_deferred_annotations: v >= PythonVersion::PY314,
            pep810_lazy_imports: v >= PythonVersion::PY315,
            pep661_builtin_sentinel: v >= PythonVersion::PY315,
        }
    }
}

/// The members one workspace table lists (`[tool.uv.workspace]`, the `workspace` of a Hatch
/// environment, `[tool.pdm.workspace]`): directories given as globs relative to the project
/// root (`packages/*`), less the ones an `exclude` glob matches.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WorkspaceMembers {
    pub members: Vec<String>,
    pub exclude: Vec<String>,
}

impl WorkspaceMembers {
    /// The `members` and `exclude` of a workspace table. A member is a path string, or a Hatch
    /// table naming it by `path` (`{path = "packages/core", features = ["dev"]}`).
    pub fn of(table: &toml::Value) -> Self {
        let paths = |key: &str| -> Vec<String> {
            (table.get(key).and_then(toml::Value::as_array))
                .into_iter()
                .flatten()
                .filter_map(|entry| entry.as_str().or_else(|| entry.get("path")?.as_str()))
                .map(str::to_owned)
                .collect()
        };
        Self {
            members: paths("members"),
            exclude: paths("exclude"),
        }
    }
}

/// The Python version a `requires-python` specifier selects as the `target-version` default,
/// and how it relates to the versions the specifier allows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RequiresPython {
    pub version: PythonVersion,
    pub fit: RequiresPythonFit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequiresPythonFit {
    /// `version` is the oldest minor version the specifier allows.
    Oldest,
    /// The specifier allows older minor versions, which heki does not support, from the one
    /// given (`None` when it sets no lower bound): `version` is the oldest supported one it
    /// allows.
    OlderUnsupported(Option<PythonVersion>),
    /// The specifier allows no supported minor version: `version` is the supported one nearest
    /// to those it allows.
    Nearest,
}

/// The Python version a PEP 440 `requires-python` specifier selects: the oldest supported
/// minor version (3.11–3.15) one of whose releases satisfies every clause (exclusions and
/// patch-level bounds included: `>=3.11, !=3.11.*` selects 3.12). A specifier admitting only
/// older or newer releases selects the nearest end (`>=3.9, <3.11` → 3.11, `>=3.16` → 3.15).
/// `None` (the default version) when it cannot be parsed, admits nothing, or sets no lower
/// bound and admits the default 3.12 (`<4`).
pub fn requires_python_lower_bound(spec: &str) -> Option<RequiresPython> {
    let clauses = spec
        .split(',')
        .map(VersionClause::parse)
        .collect::<Option<Vec<_>>>()?;
    let admits_minor = |major: u8, minor: u8| {
        // A clause changes its verdict only at the patch levels it names: their neighbours
        // stand for every release in between.
        let mut patches = vec![0u32];
        for c in &clauses {
            if c.release.first() == Some(&u32::from(major))
                && c.release.get(1) == Some(&u32::from(minor))
            {
                let p = c.release.get(2).copied().unwrap_or(0);
                patches.extend([p.saturating_sub(1), p, p.saturating_add(1)]);
            }
        }
        let release = |p: u32| [u32::from(major), u32::from(minor), p];
        patches
            .iter()
            .any(|&p| clauses.iter().all(|c| c.admits(&release(p))))
    };
    let supported = PythonVersion::SUPPORTED;
    let has_lower_bound = clauses.iter().any(|c| {
        matches!(
            c.op,
            VersionOp::Ge | VersionOp::Gt | VersionOp::Eq | VersionOp::Compatible
        )
    });
    if !has_lower_bound && admits_minor(3, 12) {
        return None;
    }
    let (major, minor) = (2..=4u8)
        .flat_map(|major| (0..=40u8).map(move |minor| (major, minor)))
        .find(|&(major, minor)| admits_minor(major, minor))?;
    let oldest = PythonVersion { major, minor };
    if let Some(version) = supported
        .into_iter()
        .find(|v| admits_minor(v.major, v.minor))
    {
        let fit = if version == oldest {
            RequiresPythonFit::Oldest
        } else {
            RequiresPythonFit::OlderUnsupported(has_lower_bound.then_some(oldest))
        };
        return Some(RequiresPython { version, fit });
    }
    let version = if (major, minor) < (3, 11) {
        PythonVersion::PY311
    } else {
        PythonVersion::PY315
    };
    Some(RequiresPython {
        version,
        fit: RequiresPythonFit::Nearest,
    })
}

/// Whether `version` satisfies the PEP 440 specifier `spec` (`>=0.2.6, <0.3`), compared on release
/// segments; `None` when `spec` is not a specifier. Every clause is an operator and a release of
/// digits and dots (`==1.2.*` allowed): a pre-, post-, or development-release suffix or trailing
/// text is refused, since the comparison would silently drop it.
pub fn version_satisfies(spec: &str, version: &str) -> Option<bool> {
    let clauses = spec
        .split(',')
        .map(VersionClause::parse_release)
        .collect::<Option<Vec<_>>>()?;
    let release = VersionClause::parse(&format!("=={version}"))?.release;
    Some(clauses.iter().all(|c| c.admits(&release)))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum VersionOp {
    /// `===`: arbitrary equality, compared here as `==`.
    Eq,
    Ne,
    Ge,
    Gt,
    Le,
    Lt,
    /// `~=`.
    Compatible,
}

/// One clause of a version specifier, compared on release segments (pre-, post-, and
/// development-release suffixes do not move a release across a minor version).
#[derive(Debug)]
struct VersionClause {
    op: VersionOp,
    release: Vec<u32>,
    /// `== 3.11.*` / `!= 3.11.*`: a prefix match.
    wildcard: bool,
}

impl VersionClause {
    fn parse(clause: &str) -> Option<Self> {
        let clause = clause.trim();
        let (op, rest) = [
            ("===", VersionOp::Eq),
            ("~=", VersionOp::Compatible),
            ("==", VersionOp::Eq),
            ("!=", VersionOp::Ne),
            (">=", VersionOp::Ge),
            ("<=", VersionOp::Le),
            (">", VersionOp::Gt),
            ("<", VersionOp::Lt),
        ]
        .into_iter()
        .find_map(|(text, op)| clause.strip_prefix(text).map(|rest| (op, rest.trim())))?;
        let (version, wildcard) = match rest.strip_suffix(".*") {
            Some(v) => (v, true),
            None => (rest, false),
        };
        if wildcard && !matches!(op, VersionOp::Eq | VersionOp::Ne) {
            return None;
        }
        let digits = version
            .find(|c: char| !(c.is_ascii_digit() || c == '.'))
            .map_or(version, |end| &version[..end]);
        let release = digits
            .trim_end_matches('.')
            .split('.')
            .map(|part| part.parse().ok())
            .collect::<Option<Vec<u32>>>()?;
        let compatible_needs_two = op == VersionOp::Compatible && release.len() < 2;
        (!compatible_needs_two).then_some(Self {
            op,
            release,
            wildcard,
        })
    }

    /// A clause whose version is a release and nothing else (`>= 3.12`, `== 3.12.*`): `None` for
    /// a pre-, post-, development-release or local suffix and for a malformed release (`3.12.`),
    /// which `parse` would read as another release.
    fn parse_release(clause: &str) -> Option<Self> {
        let parsed = Self::parse(clause)?;
        let version = (clause.trim())
            .trim_start_matches(['=', '!', '~', '<', '>'])
            .trim();
        let release = version.strip_suffix(".*").unwrap_or(version);
        (release.split('.'))
            .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
            .then_some(parsed)
    }

    fn admits(&self, version: &[u32]) -> bool {
        let segment = |r: &[u32], i: usize| r.get(i).copied().unwrap_or(0);
        let compare = |r: &[u32]| {
            (0..version.len().max(r.len()))
                .map(|i| segment(version, i).cmp(&segment(r, i)))
                .find(|o| o.is_ne())
                .unwrap_or(std::cmp::Ordering::Equal)
        };
        let prefix = |r: &[u32]| (0..r.len()).all(|i| segment(version, i) == r[i]);
        let equal = if self.wildcard {
            prefix(&self.release)
        } else {
            compare(&self.release).is_eq()
        };
        match self.op {
            VersionOp::Eq => equal,
            VersionOp::Ne => !equal,
            VersionOp::Ge => compare(&self.release).is_ge(),
            VersionOp::Gt => compare(&self.release).is_gt(),
            VersionOp::Le => compare(&self.release).is_le(),
            VersionOp::Lt => compare(&self.release).is_lt(),
            VersionOp::Compatible => {
                compare(&self.release).is_ge() && prefix(&self.release[..self.release.len() - 1])
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requires_python_selects_the_oldest_admitted_supported_version() {
        let v = |minor| Some(PythonVersion { major: 3, minor });
        for (spec, expected) in [
            (">=3.11", v(11)),
            (">= 3.11.2, <4", v(11)),
            (">3.11", v(11)),
            (">3.11.20", v(11)),
            ("==3.11.*", v(11)),
            ("==3.11.5", v(11)),
            ("===3.13.1", v(13)),
            (">=3.8", v(11)),
            (">=3", v(11)),
            ("~=3.12", v(12)),
            ("~=3.12.4", v(12)),
            (">=3.11, !=3.11.*", v(12)),
            (">=3.11,!=3.11.*,!=3.12.*", v(13)),
            (">=3.12.0rc1", v(12)),
            ("!=3.12.*", v(11)),
            ("<3.12", v(11)),
            ("<=3.11.0", v(11)),
            (">=3.9, <3.11", v(11)),
            ("<3.11", v(11)),
            (">=3.16", v(15)),
            (">=4", v(15)),
            // No lower bound and the default admitted: the default.
            ("<3.14", None),
            ("<4", None),
            ("!=3.11.*", None),
            // Nothing admitted, or not a specifier.
            (">=3.12, <3.12", None),
            (">=3.11.4, <3.11.2", None),
            (">=three", None),
            (">=3.*", None),
            ("~=3", None),
            ("3.11", None),
        ] {
            assert_eq!(
                requires_python_lower_bound(spec).map(|r| r.version),
                expected,
                "{spec:?}"
            );
        }
    }

    #[test]
    fn requires_python_says_how_the_selected_version_fits() {
        let v = |minor| PythonVersion { major: 3, minor };
        for (spec, expected) in [
            (">=3.11", RequiresPythonFit::Oldest),
            (">=3.11, !=3.11.*", RequiresPythonFit::Oldest),
            (">=3.10", RequiresPythonFit::OlderUnsupported(Some(v(10)))),
            (">3.9.5", RequiresPythonFit::OlderUnsupported(Some(v(9)))),
            (
                ">=3.10, !=3.11.*",
                RequiresPythonFit::OlderUnsupported(Some(v(10))),
            ),
            ("<3.12", RequiresPythonFit::OlderUnsupported(None)),
            (">=3.9, <3.11", RequiresPythonFit::Nearest),
            (">=3.16", RequiresPythonFit::Nearest),
        ] {
            assert_eq!(
                requires_python_lower_bound(spec).map(|r| r.fit),
                Some(expected),
                "{spec:?}"
            );
        }
    }
}
