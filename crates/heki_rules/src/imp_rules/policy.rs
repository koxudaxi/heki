//! Effective policy queries over compiled `[[import-boundaries]]` contracts, used by
//! `heki recommend` to check existing coverage and verify inherited defaults do not neutralize
//! a proposed layer boundary.

use super::{ImportContracts, Imported, Importer};
use heki_effect::ProjectDecls;
use heki_env::ImportBoundaryRule;
use std::collections::BTreeSet;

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

    /// Whether contract `c` judges `importer` and reports importing `imported` (a project module).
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
    }

    /// Whether any contract in this policy forbids `importer` from importing `imported`.
    pub(crate) fn forbids(&self, importer: &str, imported: &str) -> bool {
        (0..self.contracts.contracts.len()).any(|c| self.contract_forbids(c, importer, imported))
    }

    /// Whether a single contract in this policy already forbids every `(importer, target)` pair
    /// across `importers` and `targets` that the candidate itself does not exclude (`excluded`).
    pub(crate) fn already_covers(
        &self,
        importers: &[&str],
        targets: &[&str],
        excluded: &BTreeSet<(String, String)>,
    ) -> bool {
        if importers.is_empty() || targets.is_empty() {
            return false;
        }
        (0..self.contracts.contracts.len()).any(|c| {
            let mut checked_any = false;
            let all_covered = importers.iter().all(|&imp| {
                if !self.contracts.judging(imp).contains(&c) {
                    return false;
                }
                targets.iter().all(|&tgt| {
                    if excluded.contains(&(imp.to_owned(), tgt.to_owned())) {
                        return true;
                    }
                    checked_any = true;
                    self.contract_forbids(c, imp, tgt)
                })
            });
            all_covered && checked_any
        })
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
