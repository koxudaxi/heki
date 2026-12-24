//! Scope patterns and ambiguity filtering for contract candidates `heki recommend` generates.

use super::contracts::ContractKind;
use crate::census::ModuleUse;
use crate::unmatched::holds_no_code;
use heki_effect::{FuncKey, ProjectDecls, ProjectIndex};
use heki_env::with_defaults;
use heki_env::{
    CallOwnerRule, EffectBoundaryRule, FunctionEntry, FunctionTable, HekiConfig, ReadOwnerRule,
    WriteOwnerRule,
};
use rustc_hash::{FxHashMap, FxHashSet};

/// Whether `function` is a module body (`<module>`), which a scope names only by that name.
pub(super) fn is_module_body(function: &FuncKey) -> bool {
    function.qualname == "<module>"
}

/// Whether the body of module `m` reaches no read of the environment as the module is imported:
/// a wall against reading it holds the body too ([`scope_patterns`]).
pub(super) fn body_reads_no_environment(m: &&ModuleUse<'_>) -> bool {
    !m.environment.iter().any(|f| is_module_body(f))
}

/// Whether the body of module `m` reaches no blocking call as the module is imported: a wall
/// against blocking calls holds the body too ([`scope_patterns`]).
pub(super) fn body_reaches_no_blocking_call(m: &&ModuleUse<'_>) -> bool {
    !m.body_blocking
}

/// The packages above the modules `names`.
pub(super) fn packages_above<'m>(names: impl Iterator<Item = &'m str>) -> FxHashSet<&'m str> {
    names
        .flat_map(|name| name.match_indices('.').map(|(end, _)| &name[..end]))
        .collect()
}

/// The `scopes` of a boundary around `members`, the modules at or below `scope`: `scope.*`, the
/// package with every module below it and their bodies, also those added later, or, when test
/// code lives below the package, each member by its name, which names its own code and not its
/// submodules. One of `packages`, those with modules below them, is a table
/// (`{ modules = ["pkg.api"] }`), which says that the modules below it are left out on purpose.
/// A member without code (a package with an empty `__init__.py`) has none to name.
/// `bodies` says whether a member's body keeps the wall: a body that does what the wall forbids
/// (reads the environment, or blocks as the module is imported) is left out by the `exclude` of
/// a function table (`{ modules = ["pkg.*"], exclude = ["pkg.settings.<module>"] }`), which
/// keeps the functions added to its module later inside.
pub(super) fn scope_patterns(
    index: &ProjectIndex,
    scope: &str,
    members: &[&ModuleUse<'_>],
    (holding_tests, packages): (bool, &FxHashSet<&str>),
    bodies: fn(&&ModuleUse<'_>) -> bool,
) -> Vec<FunctionEntry> {
    let modules: Vec<String> = if holding_tests {
        (members.iter())
            .filter(|m| !holds_no_code(&index.files[m.path]))
            .map(|m| m.module.to_owned())
            .collect()
    } else if members.iter().any(|m| m.module != scope) {
        vec![format!("{scope}.*")]
    } else {
        vec![scope.to_owned()]
    };
    let bodies_out: Vec<String> = (members.iter())
        .filter(|m| !bodies(m))
        .map(|m| format!("{}.<module>", m.module))
        .collect();
    if bodies_out.is_empty() {
        let entry = |module: String| match packages.contains(module.as_str()) {
            true => table_of(&[module], &[]),
            false => FunctionEntry::from(module),
        };
        return modules.into_iter().map(entry).collect();
    }
    vec![table_of(&modules, &bodies_out)]
}

fn table_of(modules: &[String], exclude: &[String]) -> FunctionEntry {
    FunctionEntry::Table(Box::new(FunctionTable::of_modules(modules, exclude)))
}

/// Checks generated contract candidates against [`crate::unmatched::ambiguous_entry`], and the
/// names of the entries they inherit against [`heki_env::segments::check`], caching
/// inherited `*-defaults` results per `(ContractKind, allowed_empty)` so large defaults lists
/// are scanned at most once per shape instead of once per candidate.
pub(super) struct AmbiguityFilter<'a> {
    cfg: &'a HekiConfig,
    decls: &'a ProjectDecls,
    defaults: FxHashMap<(ContractKind, bool), bool>,
}

impl<'a> AmbiguityFilter<'a> {
    pub(super) fn new(cfg: &'a HekiConfig, decls: &'a ProjectDecls) -> Self {
        Self {
            cfg,
            decls,
            defaults: FxHashMap::default(),
        }
    }

    /// Whether the `*-defaults` entries inherited by a `kind` candidate (with `allowed_empty`
    /// indicating whether the candidate leaves its `allowed-*` list unset) are ambiguous, or
    /// hold a `{name}`, which the targets of a candidate do not.
    pub(super) fn defaults_ambiguous(&mut self, kind: ContractKind, allowed_empty: bool) -> bool {
        let (cfg, decls) = (self.cfg, self.decls);
        *self
            .defaults
            .entry((kind, allowed_empty))
            .or_insert_with(|| {
                let probe = || {
                    if allowed_empty {
                        Vec::new()
                    } else {
                        vec!["_".into()]
                    }
                };
                let mut only = HekiConfig::default();
                match kind {
                    ContractKind::WriteOwners => {
                        let e = WriteOwnerRule {
                            allowed_writers: probe(),
                            ..WriteOwnerRule::default()
                        };
                        only.write_owners
                            .push(with_defaults(&e, cfg.write_owners_defaults.as_ref()));
                    }
                    ContractKind::ReadOwners => {
                        let e = ReadOwnerRule {
                            allowed_readers: probe(),
                            ..ReadOwnerRule::default()
                        };
                        only.read_owners
                            .push(with_defaults(&e, cfg.read_owners_defaults.as_ref()));
                    }
                    ContractKind::CallOwners => {
                        let e = CallOwnerRule {
                            allowed_callers: probe(),
                            ..CallOwnerRule::default()
                        };
                        only.call_owners
                            .push(with_defaults(&e, cfg.call_owners_defaults.as_ref()));
                    }
                    ContractKind::EffectBoundaries => {
                        // Generated boundaries always supply non-empty `scopes`, overriding any
                        // default `scopes` table.
                        let e = EffectBoundaryRule {
                            scopes: vec!["_".into()],
                            ..EffectBoundaryRule::default()
                        };
                        only.effect_boundaries
                            .push(with_defaults(&e, cfg.effect_boundaries_defaults.as_ref()));
                    }
                }
                heki_env::segments::check(&only).is_err()
                    || crate::unmatched::ambiguous_entry(&only, decls, None).is_err()
            })
    }

    /// Whether a candidate's own entries (without re-applying defaults) are ambiguous.
    pub(super) fn own_ambiguous(&self, only: &HekiConfig) -> bool {
        crate::unmatched::ambiguous_entry(only, self.decls, None).is_err()
    }
}
