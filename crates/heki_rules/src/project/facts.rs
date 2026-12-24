//! Which facts the index of a run holds.

use crate::contract_view::sites::reporting_unresolved;
use crate::eff_rules::{Forbidden, with_pure_boundary};
use crate::{RuleConfigError, RuleSelection, SummarySnapshot};
use heki_effect::{Contracts, OptInFacts, TypedWrites};
use heki_env::HekiConfig;
use heki_kb::EffectiveEcosystemKb;
use std::borrow::Cow;
use std::sync::Arc;

/// Which facts an index holds besides those the selected rules read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Facts {
    /// None: `heki check` and its `--watch` engine.
    Check,
    /// Those of [`Self::Check`], with the places no contract can tie, whatever its `unresolved`
    /// says: `heki inspect --contracts`.
    Contracts,
    /// Also what `heki inspect` shows but its purity verdict ([`crate::inspect_facts`]): the
    /// language server.
    Editor,
    /// Also what a `pure` effect boundary reads, whose search the purity verdict is
    /// ([`super::Indexed::purities`]): `heki inspect`.
    Inspect,
    /// Also what `heki recommend` reads ([`crate::recommend_facts`]).
    Recommend,
    /// Also the import facts ([`crate::import_facts`]): `heki inspect --imports`, and a `heki
    /// check` that leaves files out, whose imports may load them
    /// ([`super::import_candidates`]).
    Imports,
    /// Also every access a contract could name, and the typed writes each function reaches
    /// through its callees ([`crate::contracts::observing_contracts`]): `heki inspect
    /// --project`.
    Project,
}

/// What an index is built with: the contracts its summaries depend on, whether typed writes
/// propagate, and the opt-in facts it extracts.
pub struct IndexFacts {
    pub contracts: Option<Arc<dyn Contracts>>,
    pub typed_writes: TypedWrites,
    pub opt_in: OptInFacts,
}

impl IndexFacts {
    /// The facts the rules `selection` runs on `config`, comparing with `snapshot`, read, with
    /// `facts`.
    pub fn of(
        facts: Facts,
        config: &HekiConfig,
        kb: &EffectiveEcosystemKb,
        selection: &RuleSelection,
        snapshot: Option<&SummarySnapshot>,
    ) -> Result<Self, RuleConfigError> {
        let reporting = (facts == Facts::Contracts).then(|| reporting_unresolved(config));
        let config = reporting.as_ref().unwrap_or(config);
        // The purity verdict judges a boundary the configuration does not hold.
        let pure = facts == Facts::Inspect;
        let judged = if pure {
            Cow::Owned(with_pure_boundary(config))
        } else {
            Cow::Borrowed(config)
        };
        let mut opt_in = match facts {
            Facts::Check | Facts::Contracts | Facts::Project => crate::opt_in_facts(selection),
            Facts::Editor | Facts::Inspect => crate::inspect_facts(selection),
            Facts::Recommend => crate::recommend_facts(selection),
            Facts::Imports => crate::import_facts(selection),
        };
        // What the effect boundaries judge besides what every check computes (`EFF201`).
        let boundaries = pure || selection.is_enabled("EFF201");
        if boundaries {
            for forbidden in Forbidden::of_boundaries(&judged) {
                forbidden.turn_on(&mut opt_in);
            }
        }
        // A scope can supply a method's receiver even when the boundary skips unknown calls.
        opt_in.parameter_methods = boundaries && !judged.effect_boundaries.is_empty();
        // What a run says of its contracts reads the import facts of every file: `IMP201` and
        // `IMP202`, the entries that name a library no file imports, and the imported files it
        // leaves out. `IMP107` reads them for the modules the snapshot records and the project
        // lacks.
        opt_in.imports |=
            config.declares_contracts() || crate::snapshot::compares_interface(selection, snapshot);
        // A `write-owners` or `read-owners` contract naming a lock reads the locks held at writes/calls.
        opt_in.guards_writes |= crate::mut_rules::guards_writes(config, selection);
        opt_in.guarded |= opt_in.guards_writes || crate::mut_rules::guards_reads(config, selection);
        // Contracts, effect boundaries, and recommend judge class-statement code in its class.
        opt_in.class_owners |= matches!(facts, Facts::Recommend)
            || crate::declares_ownership(config)
            || !config.call_owners.is_empty()
            || pure
            || crate::eff_rules::judges_effect_boundaries(config, selection);

        // The census of `heki recommend` reads the writes private helpers hand their callers.
        let typed_writes = match facts {
            Facts::Recommend | Facts::Project => TypedWrites::Propagated,
            _ => crate::typed_writes(config, selection),
        };
        let contracts = match facts {
            Facts::Project => Some(crate::contracts::observing_contracts(config, kb)?),
            _ => crate::summary_contracts(&judged, kb)?,
        };
        Ok(Self {
            contracts,
            typed_writes,
            opt_in,
        })
    }

    /// Every fact, with no contract: what a summary snapshot records (`MUT103`; its entries
    /// leave the writes to the output out).
    pub fn snapshot() -> Self {
        Self {
            contracts: None,
            typed_writes: TypedWrites::Propagated,
            opt_in: OptInFacts::ALL,
        }
    }
}
