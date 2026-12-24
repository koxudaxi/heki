//! Which facts across functions the configured contracts read: what an edit has to compare
//! besides the summaries of the edited functions.

use heki_env::HekiConfig;
use heki_rules::RuleSelection;

/// What the configured contracts read across functions besides the summaries of callees.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct ContractReach {
    /// An owner contract (`write-owners`, `read-owners`, `call-owners`) or an `invalidation`
    /// contract: whether a function only runs inside allowed callers, or whether every caller
    /// path announces its write, is decided by walking every caller above it, so a change of
    /// the calls of a function can change the reports of everything below it.
    pub(crate) owners: bool,
    /// A contract on calls (`call-owners`, an effect boundary forbidding `calls`): a call of a
    /// target is reported at the callers of the private helper making it, or at a scope function
    /// any number of calls above it, and a call of a function without effects changes no
    /// summary. A strict boundary also reads which objects those calls hand to helpers.
    pub(crate) calls: bool,
    /// An effect boundary: a scope function's report names the ecosystem calls and the
    /// accesses outside the project it reaches any number of calls below (which
    /// `allow-calls` may allow one by one) and counts them, while the summaries keep the
    /// effects with one chain each and no such access.
    pub(crate) ecosystem_calls: bool,
    /// An effect boundary forbidding `global-state` or `unknown`: a scope function's report names
    /// the state and the library a function any number of calls below it changes and calls.
    pub(crate) outside: bool,
    /// An `import-boundaries` contract walking what its importers import (`reach`), judged by a
    /// selected rule: an importer's report reads the imports of every module its walk reaches,
    /// and the walks share a budget.
    pub(crate) import_walks: bool,
}

impl ContractReach {
    /// What the contracts of `cfg` read, judged by the rules `selection` runs.
    pub(crate) fn of(cfg: &HekiConfig, selection: &RuleSelection) -> Self {
        let outside = (cfg.effect_boundaries.iter()).any(heki_rules::boundary_reads_outside);
        Self {
            owners: !cfg.write_owners.is_empty()
                || !cfg.read_owners.is_empty()
                || !cfg.call_owners.is_empty()
                || !cfg.invalidation.is_empty(),
            calls: outside
                || !cfg.call_owners.is_empty()
                || cfg.effect_boundaries.iter().any(|b| {
                    !b.forbid_calls.is_empty() || heki_rules::boundary_reports_unresolved(b)
                }),
            ecosystem_calls: !cfg.effect_boundaries.is_empty(),
            outside,
            import_walks: heki_rules::walks_imports(cfg, selection),
        }
    }
}
