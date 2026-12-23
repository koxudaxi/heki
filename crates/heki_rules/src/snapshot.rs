//! `heki snapshot`, `MUT103` (`summary-effect-regression`), and `IMP107` (`public-api-removed`).
//!
//! The snapshot stores the public interface of the project ([`api::ApiSnapshot`]), which
//! `IMP107` compares with, and, when `MUT103` is enabled, the normalized interprocedural summary
//! of every public function: mutated parameters, escaping parameters, mutated `self` attributes,
//! and transitive execution effects. `MUT103` reports a function whose current summary has an
//! element its snapshot entry lacks. A function is public as the typing specification reads a
//! library's interface: a public module exports it, or it is a public member of an exported
//! class (`ProjectDecls::public_paths`), and it is no code of a test module.

mod api;
mod signature;

pub use api::{ApiSnapshot, directories_asked, placed_report_files};
pub(crate) use api::{compares_interface, imp107};

use crate::eff_rules::effect_name;
use crate::{CheckContext, ModuleUnit, RuleSelection};
use heki_diagnostics::Diagnostic;
use heki_effect::code_kind::CodeKind;
use heki_effect::{AttrKeyPath, EffectSummary, FuncKey, ProjectDecls, ProjectIndex, func_qualname};
use heki_ir::IrFunction;
use heki_kb::ExecEffectKind;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use thiserror::Error;

/// Snapshot file at the project root.
pub const SNAPSHOT_FILE: &str = ".heki-summary-snapshot.json";
pub const SNAPSHOT_VERSION: u32 = 2;

/// The normalized summary of one public function.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(deny_unknown_fields)]
pub struct SnapshotEntry {
    /// The parameters the function changes in place, directly or through the functions it
    /// calls. Left out when there are none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mutates_params: Vec<String>,
    /// The parameters that escape: the function stores, captures, yields, or returns them. Left
    /// out when there are none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub escapes_params: Vec<String>,
    /// The attributes of `self` the function changes, as `attr` or `attr["key"]`. Left out when
    /// there are none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mutates_self_attrs: Vec<String>,
    /// The names of the effects the function has, directly or through the functions it calls.
    /// Left out when there are none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub transitive_exec_effects: Vec<String>,
}

/// Normalized summaries keyed by `module:qualname`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(deny_unknown_fields)]
pub struct SummarySnapshot {
    /// The version of the file: 2.
    #[schemars(extend("const" = 2))]
    pub version: u32,
    /// The version of heki that wrote the file: another version may read the code differently,
    /// so a report may come from what heki sees and not from the code.
    pub heki: String,
    /// The public interface of the project, which `IMP107` compares with.
    pub api: ApiSnapshot,
    /// The summary of every public function, by `module:qualname`, which `MUT103` compares
    /// with. Left out when `MUT103` was not enabled where the file was written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub functions: Option<BTreeMap<String, SnapshotEntry>>,
}

impl SummarySnapshot {
    /// Whether the file records what the rule `code`, one of
    /// [`SNAPSHOT_RULES`], compares with.
    pub fn compares(&self, code: &str) -> bool {
        match code {
            "MUT103" => self.functions.is_some(),
            _ => !self.api.modules.is_empty(),
        }
    }
}

/// Whether [`check_project`](crate::check_project) runs the rule `code` on the file at the project-relative `rel_path`:
/// `selection` enables it there, and `snapshot` holds what it compares with.
pub fn runs_on(
    selection: &RuleSelection,
    snapshot: Option<&SummarySnapshot>,
    code: &str,
    rel_path: &str,
) -> bool {
    selection.is_enabled_for(code, rel_path) && has_snapshot(snapshot, code)
}

/// Whether the rule `code` needs no summary snapshot, or `snapshot` holds what it compares with.
pub fn has_snapshot(snapshot: Option<&SummarySnapshot>, code: &str) -> bool {
    !SNAPSHOT_RULES.contains(&code) || snapshot.is_some_and(|s| s.compares(code))
}

/// The rules that compare with the summary snapshot ([`has_snapshot`]).
pub const SNAPSHOT_RULES: [&str; 2] = ["MUT103", "IMP107"];

/// The version field alone of a snapshot file, whatever its other fields.
#[derive(Deserialize)]
struct Versioned {
    version: u32,
}

#[derive(Debug, Error)]
pub enum SnapshotError {
    #[error("failed to read summary snapshot `{path}`: {cause}")]
    Read {
        path: PathBuf,
        cause: std::io::Error,
    },
    #[error("failed to write summary snapshot `{path}`: {cause}")]
    Write {
        path: PathBuf,
        cause: std::io::Error,
    },
    #[error("invalid summary snapshot `{path}`: {cause}")]
    Parse {
        path: PathBuf,
        cause: serde_json::Error,
    },
    #[error(
        "summary snapshot `{path}` has version {found}; this heki writes version {SNAPSHOT_VERSION} (run `heki snapshot --write`)"
    )]
    Version { path: PathBuf, found: u32 },
}

impl heki_env::Explain for SnapshotError {
    fn explain(&self) -> heki_env::Problem {
        let (path, message) = match self {
            Self::Read { path, cause } => {
                (path, format!("cannot read the summary snapshot: {cause}"))
            }
            Self::Write { path, cause } => {
                (path, format!("cannot write the summary snapshot: {cause}"))
            }
            Self::Parse { path, cause } => (path, format!("invalid summary snapshot: {cause}")),
            Self::Version { path, found } => (
                path,
                format!(
                    "the summary snapshot has version {found}; this heki writes version {SNAPSHOT_VERSION}"
                ),
            ),
        };
        heki_env::Problem::new(message)
            .at_file(path)
            .help("`heki snapshot --write` writes the summary snapshot of the project again (`MUT103` compares with it)")
            .docs(heki_env::Docs::Snapshots)
    }
}

fn param_names(bits: u64, f: &IrFunction) -> Vec<String> {
    (0..64u32)
        .filter(|i| bits & (1u64 << i) != 0)
        .map(|i| {
            f.params
                .get(i as usize)
                .map_or_else(|| format!("#{i}"), |p| p.name.clone())
        })
        .collect()
}

fn attr_path(p: &AttrKeyPath) -> String {
    match &p.const_key {
        Some(k) => format!("{}[{k:?}]", p.attr),
        None => p.attr.clone(),
    }
}

/// What the snapshot records of `f`, both when it is written and when `MUT103` compares: the
/// writes to the output and the starts of processes and threads are left out, which only the
/// summaries of `heki inspect` and the language server keep (`OptInFacts::output`,
/// `OptInFacts::starts`), so that the server reports what `heki check` reports.
fn entry(summary: &EffectSummary, f: &IrFunction) -> SnapshotEntry {
    let mut e = SnapshotEntry {
        mutates_params: param_names(summary.mutates_params, f),
        escapes_params: param_names(summary.escapes_params, f),
        mutates_self_attrs: summary.mutates_self_attrs.iter().map(attr_path).collect(),
        transitive_exec_effects: summary
            .direct_exec_effects
            .iter()
            .chain(&summary.transitive_exec_effects)
            .filter(|k| **k != ExecEffectKind::Output && !k.is_start())
            .map(|k| effect_name(*k).to_owned())
            .collect(),
    };
    for v in [
        &mut e.mutates_params,
        &mut e.escapes_params,
        &mut e.mutates_self_attrs,
        &mut e.transitive_exec_effects,
    ] {
        v.sort();
        v.dedup();
    }
    e
}

/// Whether `f`, defined in `unit`, is a public function: code outside the project reaches it by
/// a public path (`ProjectDecls::public_paths`), and it is no code of a test module.
fn is_public(decls: &ProjectDecls, unit: &ModuleUnit<'_>, key: &FuncKey) -> bool {
    !unit.input.test_module && !decls.public_paths(&key.fqn()).is_empty()
}

fn key_of(unit: &ModuleUnit<'_>, f: &IrFunction) -> String {
    format!("{}:{}", unit.input.module_name, func_qualname(f))
}

/// The public functions `unit` defines by snapshot key with their summary key. A name defined
/// more than once (`if sys.version_info ...: def f(a, b) else: def f(a)`) has one merged summary;
/// its last definition names the parameters, both when the snapshot is written and when it is
/// compared, so the two sides always agree. A module with a `.pyi` stub is defined by its `.py`
/// file (`ProjectIndex::file_of`): the stub may name positional-only parameters differently.
fn public_functions<'u>(
    index: &ProjectIndex,
    decls: &ProjectDecls,
    unit: &'u ModuleUnit<'_>,
) -> BTreeMap<String, (FuncKey, &'u IrFunction)> {
    unit.input
        .ir
        .functions
        .iter()
        .filter(|f| !f.is_module_body && !f.is_class_body)
        .map(|f| {
            let key = FuncKey {
                module: unit.input.module_name.clone(),
                qualname: func_qualname(f).to_owned(),
            };
            (key_of(unit, f), (key, f))
        })
        .filter(|(_, (key, _))| index.file_of(key) == Some(unit.input.path.as_path()))
        .filter(|(_, (key, _))| is_public(decls, unit, key))
        .collect()
}

impl SummarySnapshot {
    /// The snapshot of `units`: their public interface, and the summaries of their public
    /// functions when `effects` (`MUT103` is enabled). `layout` and `config` decide which
    /// modules the project distributes ([`api::ApiSnapshot::build`]).
    pub fn build(
        units: &[ModuleUnit<'_>],
        index: &ProjectIndex,
        layout: crate::ProjectLayout<'_>,
        config: &heki_env::HekiConfig,
        effects: bool,
    ) -> Self {
        let decls = index.project_decls();
        let functions = effects.then(|| {
            let mut functions = BTreeMap::new();
            for unit in units {
                for (name, (key, f)) in public_functions(index, &decls, unit) {
                    if let Some(s) = index.summary(&key) {
                        functions.insert(name, entry(s, f));
                    }
                }
            }
            functions
        });
        let distributed = |unit: &ModuleUnit<'_>| {
            let module = unit.input.module_name.as_str();
            layout.code_kind(&unit.input.path, module, config, &decls) == CodeKind::Package
        };
        Self {
            version: SNAPSHOT_VERSION,
            heki: heki_env::VERSION.to_owned(),
            api: ApiSnapshot::build(units, index, &decls, distributed),
            functions,
        }
    }

    /// This run's records, with the records of `earlier` whose module the run does not decide
    /// (`decides`): a write over part of the project keeps the records of the rest as they are.
    /// A record names its module before the last `:` of its key: a qualified name never holds
    /// one, a module name may (the file `a:b.py`).
    pub fn keeping(self, earlier: Self, decides: impl Fn(&str) -> bool) -> Self {
        let functions = self.functions.map(|now| {
            let mut functions: BTreeMap<String, SnapshotEntry> = (earlier.functions)
                .into_iter()
                .flatten()
                .filter(|(name, _)| {
                    !decides(name.rsplit_once(':').map_or(name.as_str(), |(m, _)| m))
                })
                .collect();
            functions.extend(now);
            functions
        });
        Self {
            version: SNAPSHOT_VERSION,
            heki: self.heki,
            api: self.api.keeping(earlier.api, &decides),
            functions,
        }
    }

    pub fn to_json(&self) -> String {
        let mut s = serde_json::to_string_pretty(self).unwrap_or_default();
        s.push('\n');
        s
    }

    pub fn load(path: &Path) -> Result<Self, SnapshotError> {
        let text = heki_env::settings_files::read(path).map_err(|cause| SnapshotError::Read {
            path: path.to_path_buf(),
            cause,
        })?;
        let parse = |cause| SnapshotError::Parse {
            path: path.to_path_buf(),
            cause,
        };
        // The version first: a file of another version has other fields.
        let Versioned { version } = serde_json::from_str(&text).map_err(parse)?;
        if version != SNAPSHOT_VERSION {
            return Err(SnapshotError::Version {
                path: path.to_path_buf(),
                found: version,
            });
        }
        serde_json::from_str(&text).map_err(parse)
    }

    pub fn save(&self, path: &Path) -> Result<(), SnapshotError> {
        heki_ast::write_atomically(path, self.to_json().as_bytes()).map_err(|cause| {
            SnapshotError::Write {
                path: path.to_path_buf(),
                cause,
            }
        })
    }
}

fn added<'v>(now: &'v [String], before: &[String]) -> Vec<&'v String> {
    now.iter().filter(|x| !before.contains(x)).collect()
}

/// `MUT103`: functions whose side effects grew since the snapshot.
pub(crate) fn mut103(cx: &CheckContext<'_>, snapshot: &SummarySnapshot, out: &mut Vec<Diagnostic>) {
    for unit in cx.units {
        if !cx.enabled("MUT103", unit) {
            continue;
        }
        for (name, (key, f)) in public_functions(cx.index, cx.decls, unit) {
            let before = snapshot.functions.as_ref().and_then(|f| f.get(&name));
            let (Some(before), Some(now)) = (before, cx.index.summary(&key)) else {
                continue;
            };
            let now = entry(now, f);
            let mut parts = Vec::new();
            let mut target = Vec::new();
            for (label, now_v, before_v, describe) in [
                (
                    "mutates_params",
                    &now.mutates_params,
                    &before.mutates_params,
                    "mutates parameter",
                ),
                (
                    "escapes_params",
                    &now.escapes_params,
                    &before.escapes_params,
                    "lets parameter escape:",
                ),
                (
                    "mutates_self_attrs",
                    &now.mutates_self_attrs,
                    &before.mutates_self_attrs,
                    "mutates attribute",
                ),
                (
                    "transitive_exec_effects",
                    &now.transitive_exec_effects,
                    &before.transitive_exec_effects,
                    "reaches effect",
                ),
            ] {
                let new = added(now_v, before_v);
                if !new.is_empty() {
                    let names: Vec<String> = new.iter().map(|n| format!("`{n}`")).collect();
                    parts.push(format!("{describe} {}", names.join(", ")));
                    target.push(format!(
                        "{label}:{}",
                        new.iter().map(|n| n.as_str()).collect::<Vec<_>>().join(",")
                    ));
                }
            }
            if parts.is_empty() {
                continue;
            }
            cx.emit(
                out,
                "MUT103",
                unit,
                f.span,
                func_qualname(f),
                target.join("|"),
                format!(
                    "`{}` gained side effects since the summary snapshot: {}",
                    func_qualname(f),
                    parts.join("; ")
                ),
                Some(
                    "if the change is intended, refresh the snapshot with `heki snapshot --write`"
                        .to_owned(),
                ),
                &[],
            );
        }
    }
}
