//! Effective policy queries over compiled `[[import-boundaries]]` contracts, used by
//! `heki recommend` to check existing coverage and verify inherited defaults do not neutralize
//! a proposed layer boundary.

use super::{ImportContracts, ImportPattern, Imported, Importer};
use heki_effect::ProjectDecls;
use heki_effect::imports::Timing;
use heki_env::ImportBoundaryRule;
use heki_ir::walk::Answer;

/// Maximum `(importer, target)` pair evaluations per policy check, keeping layer checks bounded
/// even when two subpackages each contain many modules.
pub(crate) const MAX_POLICY_PAIR_CHECKS: usize = 2_048;

/// Compiled `[[import-boundaries]]` rules for evaluating actual allow/forbid/exclude semantics
/// against representative project `(importer, imported)` module pairs.
pub(crate) struct ImportPolicy<'c> {
    contracts: ImportContracts<'c>,
}

impl<'c> ImportPolicy<'c> {
    /// Compile `rules` against `decls`, returning `None` if any rule is invalid.
    pub(crate) fn new(rules: &'c [ImportBoundaryRule], decls: &ProjectDecls) -> Option<Self> {
        let contracts = ImportContracts::new(rules, None, Some(decls)).ok()?;
        Some(Self { contracts })
    }

    /// Whether any contract in this policy judges `importer`.
    pub(crate) fn judges(&self, importer: &str) -> bool {
        !self.contracts.judging(importer).is_empty()
    }

    /// Whether contract `c` judges `importer` and forbids importing `imported` regardless of
    /// spelling (both absolute and relative imports forbidden, so `relative-imports` alone is not
    /// mistaken for a full import ban).
    fn contract_forbids(&self, c: usize, importer: &str, imported: &str) -> bool {
        if !self.contracts.judging(importer).contains(&c) {
            return false;
        }
        let module = Imported {
            name: imported,
            project: true,
            taken: None,
            importer: Some(Importer {
                name: importer,
                test: false,
            }),
        };
        self.contracts
            .judge(c, importer, module, true, true)
            .is_some()
            && self
                .contracts
                .judge(c, importer, module, false, true)
                .is_some()
    }

    /// Whether any contract in this policy forbids `importer` from importing `imported` under
    /// both absolute and relative spellings.
    pub(crate) fn forbids(&self, importer: &str, imported: &str) -> bool {
        (0..self.contracts.contracts.len()).any(|c| self.contract_forbids(c, importer, imported))
    }

    /// Whether a single contract in this policy already forbids every `(importer, target)` pair
    /// across `importers` and `targets` that `effective_candidate` itself forbids, under a
    /// deterministic pair-check budget (conservatively returning `true` if the budget is
    /// exhausted).
    pub(crate) fn already_covers(
        &self,
        importers: &[&str],
        targets: &[&str],
        effective_candidate: &Self,
    ) -> bool {
        if importers.is_empty() || targets.is_empty() {
            return false;
        }
        let mut remaining = MAX_POLICY_PAIR_CHECKS;
        for c in 0..self.contracts.contracts.len() {
            match self.contract_covers_pairs(
                c,
                importers,
                targets,
                effective_candidate,
                &mut remaining,
            ) {
                Some(true) => return true,
                Some(false) => {}
                None => return true,
            }
        }
        false
    }

    /// Whether contract `c` has any named `allow-imports`, `relative-imports`, or `exclude`
    /// entry for `importer` matching `from <imported> import <name>` when `imported` is forbidden.
    fn allows_any_name(&self, c: usize, importer: &str, imported: &str) -> bool {
        let contract = &self.contracts.contracts[c];
        let prefix = format!("{imported}.");
        let names_under = |p: &ImportPattern| match p {
            ImportPattern::Name { module, .. } => module.is_match(imported),
            ImportPattern::Module(part) if part.glob().is_some() => p.may_match_under(&prefix),
            _ => false,
        };
        (contract.allowed.patterns.iter())
            .chain(contract.relative.patterns.iter())
            .any(names_under)
            || !self.contracts.ignoring(c, importer, names_under).is_empty()
    }

    /// Whether contract `c` covers every timing class that `effective_candidate` counts.
    fn covers_timings(&self, c: usize, effective_candidate: &Self) -> bool {
        let existing = &self.contracts.contracts[c];
        let Some(candidate) = effective_candidate.contracts.contracts.first() else {
            return true;
        };
        [Timing::Body, Timing::Function, Timing::TypeChecking]
            .into_iter()
            .all(|t| {
                let timing = Answer::Known(t);
                !candidate.counts(timing) || existing.counts(timing)
            })
    }

    /// Check whether contract `c` covers every `(imp, tgt)` pair forbidden by `effective_candidate`,
    /// including all counted timings and without named `allow-imports` / `relative-imports`
    /// exceptions that leave `from <tgt> import <name>` open, returning `None` if `remaining`
    /// pair-check budget is exhausted.
    fn contract_covers_pairs(
        &self,
        c: usize,
        importers: &[&str],
        targets: &[&str],
        effective_candidate: &Self,
        remaining: &mut usize,
    ) -> Option<bool> {
        if !self.covers_timings(c, effective_candidate) {
            return Some(false);
        }
        let mut checked = 0usize;
        for &imp in importers {
            let imp_judged = self.contracts.judging(imp).contains(&c);
            for &tgt in targets {
                if *remaining == 0 {
                    return None;
                }
                *remaining -= 1;
                if !effective_candidate.forbids(imp, tgt) {
                    continue;
                }
                checked += 1;
                let extra_named_allowance = self.allows_any_name(c, imp, tgt)
                    && !(0..effective_candidate.contracts.contracts.len())
                        .any(|ec| effective_candidate.allows_any_name(ec, imp, tgt));
                if !imp_judged || !self.contract_forbids(c, imp, tgt) || extra_named_allowance {
                    return Some(false);
                }
            }
        }
        Some(checked > 0)
    }
}

/// The `import-boundaries` contracts `rules` with their allowing keys empty.
pub(super) fn without_allowances(rules: &[ImportBoundaryRule]) -> Vec<ImportBoundaryRule> {
    (rules.iter())
        .map(|r| ImportBoundaryRule {
            allow_imports: Vec::new(),
            exclude: Vec::new(),
            ..r.clone()
        })
        .collect()
}

/// The package owning a module by its first private segment: the package above it
/// (`pkg.model` for `pkg.model._impl` and `pkg.model._impl.base._x`). A segment is private when
/// it starts with an underscore and is no dunder name (`__main__`). `None` for a module with no
/// private segment, and for a top-level private module, which belongs to no package.
pub(super) fn private_owner(module: &str) -> Option<&str> {
    let mut end = 0;
    for segment in module.split('.') {
        let dunder = segment.len() > 4 && segment.starts_with("__") && segment.ends_with("__");
        if segment.starts_with('_') && !dunder {
            return (end > 0).then(|| &module[..end - 1]);
        }
        end += segment.len() + 1;
    }
    None
}

/// Whether `importer` takes a module of the package `owner` from outside it: from another
/// package of the same top-level package, and not from test code. The test of `<private>`,
/// which names an import by the imported module's owner and gives only the owner.
pub(super) fn outside_owner(importer: Option<Importer<'_>>, owner: Option<&str>) -> bool {
    let (Some(importer), Some(owner)) = (importer, owner) else {
        return false;
    };
    let top = |name: &'_ str| name.split_once('.').map_or(name, |(top, _)| top).len();
    outside(importer, owner) && importer.name[..top(importer.name)] == owner[..top(owner)]
}

/// Whether `importer` is outside the package `package` and no test module: test code reaches
/// into the packages it tests by design.
pub(super) fn outside(importer: Importer<'_>, package: &str) -> bool {
    let inside = (importer.name.strip_prefix(package))
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('.'));
    !importer.test && !inside
}

/// What a site whose module heki cannot name may import.
#[derive(Debug, Clone)]
pub(super) enum OpenImport {
    /// A name the code does not fix.
    Unknown,
    /// Some module whose name starts with this text.
    Under(String),
    /// One of these names.
    AnyOf(Vec<String>),
    /// `from package import name`: the submodule, or only the package.
    Submodule { package: String, submodule: String },
    /// A relative import that climbs past the top-level package.
    BeyondTop,
    /// A call that may be `importlib.import_module` or `__import__`.
    MaybeByName,
}

impl OpenImport {
    /// The report's target: what a baseline entry counts it by.
    pub(super) fn target(&self) -> String {
        match self {
            Self::Unknown => "*".to_owned(),
            Self::Under(head) => format!("{head}*"),
            Self::AnyOf(names) => names.join("|"),
            Self::Submodule { submodule, .. } => submodule.clone(),
            Self::BeyondTop | Self::MaybeByName => "*".to_owned(),
        }
    }

    pub(super) fn text(&self) -> String {
        match self {
            Self::Unknown => "a module heki cannot name".to_owned(),
            Self::Under(head) => format!("a module whose name starts with `{head}`"),
            Self::AnyOf(names) => quoted(names, "or"),
            Self::Submodule { package, submodule } => {
                format!("`{submodule}`, or only `{package}`")
            }
            Self::BeyondTop => "a module above the top-level package".to_owned(),
            Self::MaybeByName => {
                "a module through a call that may be `importlib.import_module` or `__import__`"
                    .to_owned()
            }
        }
    }
}

/// `` `a`, `b` <word> `c` ``.
pub(super) fn quoted(names: &[String], word: &str) -> String {
    let quoted: Vec<String> = names.iter().map(|n| format!("`{n}`")).collect();
    match quoted.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("{} {word} {last}", rest.join(", ")),
        _ => quoted.concat(),
    }
}
