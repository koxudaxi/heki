//! Rule registry spanning the families of heki's checks.
//!
//! - Family 1 (`MUT`): Mutation & State Effect (`MUT101`, `MUT103`, `MUT106`, `MUT107`, `MUT108`,
//!   `MUT110`, `MUT111`, `MUT112`, `MUT113`, `MUT114`, `MUT115`, `MUT118`, `MUT119`, `MUT120`,
//!   `MUT201`, `MUT202`, `MUT203`, `MUT204`, `MUT205`, `MUT206`, `MUT207`, `MUT208`, `MUT209`)
//! - Family 2 (`EFF` / `DATA`): Execution Effect (`EFF101`, `EFF102`, `EFF103`, `EFF105`, `EFF106`,
//!   `EFF107`, `EFF109`, `EFF110`, `EFF112`, `EFF114`, `EFF115`, `EFF116`, `EFF117`, `EFF118`, `EFF119`, `EFF124`,
//!   `EFF201`, `DATA101`, `DATA102`, `DATA103`, `DATA104`)
//! - Family 3 (`OPT`): Complexity Rewrite (`OPT101`, `OPT102`, `OPT103`, `OPT110`, `OPT111`,
//!   `OPT112`, `OPT113`, `OPT120`, `OPT121`, `OPT130`); `OPT112` / `OPT113` are Advisory-lane
//!   reports without a rewrite.
//! - Family 4 (`IMP`): Imports (`IMP101`, `IMP102`, `IMP104`, `IMP105`, `IMP106`, `IMP107`,
//!   `IMP201`, `IMP202`, `IMP302`)

pub mod allowance_uses;
pub mod blind_spots;
pub mod census;
pub mod contract_view;
mod contracts;
mod data_rules;
mod eff_rules;
pub mod experimental;
mod gates;
mod imp_rules;
pub mod import_view;
pub mod inline_policy;
pub mod inspect;
mod mut_rules;
mod opt_rules;
mod patterns;
pub mod precision;
pub mod premises;
pub mod project;
pub mod recommend;
mod run_texts;
pub mod selection;
mod selector;
pub mod snapshot;
mod unit;
pub mod unmatched;

pub use contracts::{
    ContractRoles, MAX_INVALIDATIONS, contract_table_of_rule, declares_ownership, import_facts,
    inspect_facts, keyed_anew_in_version_8, opt_in_facts, recommend_facts, summary_contracts,
    typed_writes, unselected_unresolved_warnings,
};
pub use eff_rules::{
    FoldedCount, GuardedView, ROOT_CAUSE_GROUP_THRESHOLD, fold_root_causes,
    modules_checked_against_options,
};
pub use gates::{entry_contracts, names_contract, renamed_entry_targets};
pub use heki_diagnostics::{Certainty, Consequence};
pub use imp_rules::{
    UnjudgedImporters, circular_failure_files, dependency_report_files, development_import_files,
    import_cycle_files, judges_imports, walking_importers, walks_imports,
};
pub use mut_rules::walk_mirrors::{
    MirrorComparison, MissingPlace, WalkComparison, comparison_of as walk_comparison,
};
pub use mut_rules::{
    AttrHookNote, CHAIN_RULES, ChainFacts, EXAMPLE_RULES, ExampleOwners, SentinelTestKey,
    StaleWriteKey, attr_hook_notes, chain_facts, deep_copy_files, example_digest, example_digests,
    family_readers, kept_removals_in, lazy_setup_files, sentinel_tests_in, stale_writes_by_file,
};
pub use run_texts::{FileText, RunTexts};
pub use selection::{
    EffectiveSelectors, RECOMMEND_HINT, RuleSelection, SelectionError, Selectors, checked_line,
    heuristic_hint, not_failing_note, shows_next_steps,
};
pub use snapshot::{
    ApiSnapshot, SNAPSHOT_FILE, SnapshotError, SummarySnapshot, directories_asked,
    placed_report_files,
};
pub use unit::ModuleUnit;

use allowance_uses::{AllowanceUses, Judging, par};
use heki_ast::text::{KeyText, Piece, Text};
use heki_ast::{Place, Span};
use heki_diagnostics::{Diagnostic, RelatedLocation};
use heki_effect::code_kind::CodeKind;
use heki_effect::positions::Relocation;
use heki_effect::{
    Asker, CallHop, CallSite, ContractClass, DeclKeys, EffectSummary, FileSummary, FuncKey,
    ProjectDecls, ProjectIndex,
};
use heki_env::flags;
use heki_env::glob::AnyGlob;
use heki_env::{Docs, Explain, HekiConfig, Problem, RuntimeProfile, Setting, Severity};
use heki_ir::walk::ReadLog;
use heki_ir::{IrFunction, ModuleConstants};
use heki_kb::{EffectiveEcosystemKb, EffectiveSoundnessKb};
use heki_semantic::mangling;
use rustc_hash::{FxHashMap, FxHashSet};
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use thiserror::Error;

/// The family a rule belongs to, which its code starts with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, schemars::JsonSchema)]
pub enum RuleFamily {
    /// Changes of objects other code holds.
    Mut,
    /// Effects: blocking calls and what a function runs.
    Eff,
    /// Values of data formats and data libraries.
    Data,
    /// Slower code that computes the right result.
    Opt,
    /// Imports.
    Imp,
}

/// When a rule runs without being named by its code or name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum Activation {
    /// In the default selection, and matched by a prefix or `ALL`. Only an exact rule is a
    /// `Default` one.
    Default,
    /// Only by its exact code or name.
    OptIn,
    /// Selected as a `Default` rule is, whatever its certainty: it reports only what a declared
    /// contract asks for, so declaring the contract is what selects it.
    Contract,
}

impl Activation {
    /// The name `heki rule --output-format json` and `heki rule --all` write.
    pub const fn word(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::OptIn => "opt-in",
            Self::Contract => "contract",
        }
    }
}

/// What `heki rule` knows about a rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, schemars::JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct RuleMeta {
    /// The code of the rule (`EFF101`).
    pub code: &'static str,
    /// The name of the rule (`async-blocking-call`), which also names its page.
    pub slug: &'static str,
    pub family: RuleFamily,
    /// The certainty of the rule's reports at most: heuristic until the rule is certified.
    pub certainty: Certainty,
    pub activation: Activation,
    pub consequence: Consequence,
    /// Whether `--fix` applies the rule's fix by default.
    pub auto_fix_default: bool,
    /// A proven-safe rewrite that pays off with size: the rule is opt-in, and `--fix` applies the
    /// rewrite when a selection names the rule.
    pub size_dependent_fix: bool,
    /// A fix that may change what the program does: `--fix` and `--diff` apply it only with
    /// `--unsafe-fixes`, and the language server offers it as a quick fix that is not preferred.
    pub unsafe_fix: bool,
    /// The code this rule's reports take once heki resolves what they could not tell (`MUT207`
    /// becomes `MUT204` when the class of the object is known): a Ratchet baseline matches the
    /// two as one family.
    #[serde(skip)]
    #[schemars(skip)]
    pub resolved_code: Option<&'static str>,
    /// One line saying what the rule reports.
    pub summary: &'static str,
    /// Ruff-style documentation (`crates/heki_rules/rule-docs/<CODE>.md`): printed by
    /// `heki rule <CODE>` and published as the rule's page.
    pub doc: &'static str,
}

impl RuleMeta {
    /// Whether the rule runs without being named: in the default selection and for a prefix or
    /// `ALL`.
    pub const fn runs_unnamed(&self) -> bool {
        matches!(self.activation, Activation::Default | Activation::Contract)
    }

    /// Whether the enabled rule shows its heuristic reports, the single heuristic reports of an
    /// exact `Default` rule (an `OPT` report whose rewrite is not proven) or every report of
    /// another rule: with `lint.heuristic` (`heuristic`), when `select` / `extend-select` names
    /// its code or name (`named`), and always for an opt-in or contract rule.
    pub const fn shows_heuristic_reports(&self, named: bool, heuristic: bool) -> bool {
        match self.activation {
            Activation::Default => heuristic || named,
            Activation::OptIn | Activation::Contract => true,
        }
    }

    /// What `heki rule <CODE>` and the rule's page say about a heuristic rule: what its
    /// certainty means and how it is selected. `None` for an exact rule.
    pub fn heuristic_note(&self) -> Option<String> {
        if self.certainty == Certainty::Exact {
            return None;
        }
        let runs = match self.activation {
            Activation::OptIn | Activation::Default => {
                "It runs only when `select` or `extend-select` names its code or name."
            }
            Activation::Contract => "It runs when its contract is declared.",
        };
        Some(format!(
            "This rule is heuristic: a premise of its claim can be open (\"What a report \
             states\" lists them), so a report can be wrong about the code. {runs}"
        ))
    }

    /// The rule's published page.
    pub fn page_url(&self) -> String {
        heki_env::problem::rule_page(self.slug)
    }

    /// The severity of the rule's diagnostics unless `lint.severity` names the rule: `error` for
    /// a bug that can be critical, `warning` for a bug that is rarely harmful and for slower code.
    pub const fn default_severity(&self) -> Severity {
        match self.consequence {
            Consequence::Bug => Severity::Error,
            Consequence::MinorBug | Consequence::Slowdown => Severity::Warning,
        }
    }

    /// The severity `lint.severity` gives the rule, by code or name, when it names the rule.
    pub fn configured_severity(&self, config: &HekiConfig) -> Option<Severity> {
        (config.lint.severity.iter())
            .find(|(k, _)| k.eq_ignore_ascii_case(self.code) || k.eq_ignore_ascii_case(self.slug))
            .map(|(_, v)| *v)
    }

    /// The final severity of a report of the rule, once its tier and the facts of its contracts
    /// are known: `error` when it fails the run by the configuration, else the severity
    /// `lint.severity` gives the rule, else [`Self::default_severity`], a `warning` for a
    /// heuristic report. Severity is then what fails a run: an `error` fails it by default.
    pub fn report_severity(
        &self,
        config: &HekiConfig,
        certainty: Certainty,
        fails_run_by_config: bool,
    ) -> Severity {
        if fails_run_by_config {
            return Severity::Error;
        }
        self.configured_severity(config).unwrap_or(match certainty {
            Certainty::Exact => self.default_severity(),
            Certainty::Heuristic => Severity::Warning,
        })
    }
}

/// The certainty of the eight Soundness-lane `OPT` rules (`OPT101`-`OPT103`, `OPT110`, `OPT111`,
/// `OPT120`, `OPT121`, `OPT130`). Their exact tier is the reports whose rewrite is proven safe,
/// the others are heuristic whatever this says. They are certified
/// together. Only `OPT101` and `OPT102`, whose rewrite is faster for every input, run by default.
const PROVEN_OPT_TIER: Certainty = Certainty::Exact;

/// Core v1.0 rule catalog.
pub const CORE_RULES: &[RuleMeta] = &[
    RuleMeta {
        code: "MUT101",
        slug: "cached-property-stale-mutation",
        family: RuleFamily::Mut,
        certainty: Certainty::Exact,
        activation: Activation::OptIn,
        consequence: Consequence::Bug,
        size_dependent_fix: false,
        unsafe_fix: false,
        auto_fix_default: false,
        resolved_code: None,
        summary: "Mutating an attribute read by `@cached_property` without invalidating the cache.",
        doc: include_str!("../rule-docs/MUT101.md"),
    },
    RuleMeta {
        code: "MUT103",
        slug: "summary-effect-regression",
        family: RuleFamily::Mut,
        certainty: Certainty::Heuristic,
        activation: Activation::OptIn,
        consequence: Consequence::Bug,
        size_dependent_fix: false,
        unsafe_fix: false,
        auto_fix_default: false,
        resolved_code: None,
        summary: "Interprocedural mutation/escape/effect regression against saved summary snapshot.",
        doc: include_str!("../rule-docs/MUT103.md"),
    },
    RuleMeta {
        code: "MUT106",
        slug: "iterator-double-consumption",
        family: RuleFamily::Mut,
        certainty: Certainty::Heuristic,
        activation: Activation::OptIn,
        consequence: Consequence::Bug,
        size_dependent_fix: false,
        unsafe_fix: false,
        auto_fix_default: false,
        resolved_code: None,
        summary: "Consuming a single-pass iterator or generator a second time (the second pass sees no items).",
        doc: include_str!("../rule-docs/MUT106.md"),
    },
    RuleMeta {
        code: "MUT107",
        slug: "hash-attr-mutation",
        family: RuleFamily::Mut,
        certainty: Certainty::Heuristic,
        activation: Activation::OptIn,
        consequence: Consequence::Bug,
        size_dependent_fix: false,
        unsafe_fix: false,
        auto_fix_default: false,
        resolved_code: None,
        summary: "A method other than the initializers rebinds or changes in place an attribute that the `__hash__` of its instances reads.",
        doc: include_str!("../rule-docs/MUT107.md"),
    },
    RuleMeta {
        code: "MUT108",
        slug: "readonly-type-mutation",
        family: RuleFamily::Mut,
        certainty: Certainty::Heuristic,
        activation: Activation::OptIn,
        consequence: Consequence::Bug,
        size_dependent_fix: false,
        unsafe_fix: false,
        auto_fix_default: false,
        resolved_code: None,
        summary: "Changing in place a field that a standard type declares read-only (frozen dataclass / `NamedTuple` / `dataclass_transform` fields, `Final` / `ReadOnly` attributes, `ReadOnly` `TypedDict` keys), directly, through an alias, or in a helper.",
        doc: include_str!("../rule-docs/MUT108.md"),
    },
    RuleMeta {
        code: "MUT110",
        slug: "readonly-param-mutation",
        family: RuleFamily::Mut,
        certainty: Certainty::Exact,
        activation: Activation::Default,
        consequence: Consequence::MinorBug,
        size_dependent_fix: false,
        unsafe_fix: false,
        auto_fix_default: false,
        resolved_code: None,
        summary: "Handing a `Sequence` / `Mapping` / `AbstractSet` / `ReadOnly` parameter, as itself, to a function whose body (or a helper's) changes it in place at a named line.",
        doc: include_str!("../rule-docs/MUT110.md"),
    },
    RuleMeta {
        code: "MUT111",
        slug: "cached-property-stale-read",
        family: RuleFamily::Mut,
        certainty: Certainty::Exact,
        activation: Activation::OptIn,
        consequence: Consequence::Bug,
        size_dependent_fix: false,
        unsafe_fix: false,
        auto_fix_default: false,
        resolved_code: None,
        summary: "Reading a `@cached_property` that a method of its class family can leave stale (a write `MUT101` reports).",
        doc: include_str!("../rule-docs/MUT111.md"),
    },
    RuleMeta {
        code: "MUT112",
        slug: "conditional-ownership-mutation",
        family: RuleFamily::Mut,
        certainty: Certainty::Heuristic,
        activation: Activation::OptIn,
        consequence: Consequence::Bug,
        size_dependent_fix: false,
        unsafe_fix: false,
        auto_fix_default: false,
        resolved_code: None,
        summary: "Changing in place a value that is a new object on one path and borrowed state (a parameter, an attribute, a global, or what a function returns of such state) on another.",
        doc: include_str!("../rule-docs/MUT112.md"),
    },
    RuleMeta {
        code: "MUT113",
        slug: "iterated-container-mutation",
        family: RuleFamily::Mut,
        certainty: Certainty::Heuristic,
        activation: Activation::OptIn,
        consequence: Consequence::Bug,
        size_dependent_fix: false,
        unsafe_fix: false,
        auto_fix_default: false,
        resolved_code: None,
        summary: "A dict, set, or deque of the instance changed while a method iterates it, by another method while a generator is suspended in the loop or by a function the loop's body calls (the next step raises `RuntimeError`).",
        doc: include_str!("../rule-docs/MUT113.md"),
    },
    RuleMeta {
        code: "MUT114",
        slug: "cached-result-mutation",
        family: RuleFamily::Mut,
        certainty: Certainty::Exact,
        activation: Activation::Default,
        consequence: Consequence::Bug,
        size_dependent_fix: false,
        unsafe_fix: false,
        auto_fix_default: false,
        resolved_code: None,
        summary: "Changing in place the list, dict, or set that a `functools.lru_cache` / `functools.cache` function returned (the cache hands the same object to later calls with the same arguments), directly or through the functions that return it.",
        doc: include_str!("../rule-docs/MUT114.md"),
    },
    RuleMeta {
        code: "MUT115",
        slug: "shallow-copy-nested-mutation",
        family: RuleFamily::Mut,
        certainty: Certainty::Heuristic,
        activation: Activation::OptIn,
        consequence: Consequence::Bug,
        size_dependent_fix: false,
        unsafe_fix: false,
        auto_fix_default: false,
        resolved_code: None,
        summary: "Changing in place an object below a shallow copy the function made of state that outlives the call (`dict(x)`, `x.copy()`, `copy.copy(x)`, `model_copy()`): the copied value holds the same object, so the change is seen through it too.",
        doc: include_str!("../rule-docs/MUT115.md"),
    },
    RuleMeta {
        code: "MUT118",
        slug: "sentinel-lost-in-deepcopy",
        family: RuleFamily::Mut,
        certainty: Certainty::Heuristic,
        activation: Activation::OptIn,
        consequence: Consequence::Bug,
        size_dependent_fix: false,
        unsafe_fix: true,
        auto_fix_default: false,
        resolved_code: None,
        summary: "`copy.deepcopy` of an instance holding an `object()` sentinel in an attribute that a function tests against the sentinel by identity (the copy holds a new object, which the test does not match).",
        doc: include_str!("../rule-docs/MUT118.md"),
    },
    RuleMeta {
        code: "MUT119",
        slug: "change-lost-on-new-object",
        family: RuleFamily::Mut,
        certainty: Certainty::Exact,
        activation: Activation::Default,
        consequence: Consequence::Bug,
        size_dependent_fix: false,
        unsafe_fix: false,
        auto_fix_default: false,
        resolved_code: None,
        summary: "An in-place change of a builtin container applied to a new object that nothing else holds and no name keeps (`list(xs).sort()`, `env = os.environ.copy().update(...)`, `obj.settings[k] = v` with a getter returning a new dict): the change is lost when the statement ends.",
        doc: include_str!("../rule-docs/MUT119.md"),
    },
    RuleMeta {
        code: "MUT120",
        slug: "readonly-view-mutation",
        family: RuleFamily::Mut,
        certainty: Certainty::Heuristic,
        activation: Activation::OptIn,
        consequence: Consequence::Bug,
        size_dependent_fix: false,
        unsafe_fix: false,
        auto_fix_default: false,
        resolved_code: None,
        summary: "Changing a value held through a read-only view (a protocol or class whose members are all properties without a setter) where a type checker does not see it: a helper that does not see the view's type rebinds one of its properties, or code changes in place the container a property returns.",
        doc: include_str!("../rule-docs/MUT120.md"),
    },
    RuleMeta {
        code: "MUT121",
        slug: "restored-attribute-unset",
        family: RuleFamily::Mut,
        certainty: Certainty::Heuristic,
        activation: Activation::OptIn,
        consequence: Consequence::Bug,
        size_dependent_fix: false,
        unsafe_fix: false,
        auto_fix_default: false,
        resolved_code: None,
        summary: "An instance rebuilt by pickle or copy from a state, or made by `cls.__new__(cls)`, lacks an attribute `__init__` sets, nothing sets it later, and a method reads it: the read raises AttributeError on such an instance.",
        doc: include_str!("../rule-docs/MUT121.md"),
    },
    RuleMeta {
        code: "MUT201",
        slug: "write-owner-violation",
        family: RuleFamily::Mut,
        certainty: Certainty::Heuristic,
        activation: Activation::Contract,
        consequence: Consequence::Bug,
        size_dependent_fix: false,
        unsafe_fix: false,
        auto_fix_default: false,
        resolved_code: None,
        summary: "Writing a guarded attribute/container (directly, via alias, or via helper) outside declared `write-owners`.",
        doc: include_str!("../rule-docs/MUT201.md"),
    },
    RuleMeta {
        code: "MUT202",
        slug: "readonly-return-mutation",
        family: RuleFamily::Mut,
        certainty: Certainty::Heuristic,
        activation: Activation::Contract,
        consequence: Consequence::Bug,
        size_dependent_fix: false,
        unsafe_fix: false,
        auto_fix_default: false,
        resolved_code: None,
        summary: "Mutating a shared object returned by a declared `readonly-returns` producer, directly or through the functions that return it.",
        doc: include_str!("../rule-docs/MUT202.md"),
    },
    RuleMeta {
        code: "MUT203",
        slug: "read-owner-violation",
        family: RuleFamily::Mut,
        certainty: Certainty::Heuristic,
        activation: Activation::Contract,
        consequence: Consequence::Bug,
        size_dependent_fix: false,
        unsafe_fix: false,
        auto_fix_default: false,
        resolved_code: None,
        summary: "Reading a guarded attribute (directly, via alias, `getattr`, or `__dict__`) outside declared `read-owners`.",
        doc: include_str!("../rule-docs/MUT203.md"),
    },
    RuleMeta {
        code: "MUT204",
        slug: "call-owner-violation",
        family: RuleFamily::Mut,
        certainty: Certainty::Heuristic,
        activation: Activation::Contract,
        consequence: Consequence::Bug,
        size_dependent_fix: false,
        unsafe_fix: false,
        auto_fix_default: false,
        resolved_code: None,
        summary: "Calling a guarded function or method, or constructing a guarded class (directly, via a bound method, `getattr`, or a helper), outside declared `call-owners`.",
        doc: include_str!("../rule-docs/MUT204.md"),
    },
    RuleMeta {
        code: "MUT205",
        slug: "unresolved-guarded-write",
        family: RuleFamily::Mut,
        certainty: Certainty::Heuristic,
        activation: Activation::Contract,
        consequence: Consequence::Bug,
        size_dependent_fix: false,
        unsafe_fix: false,
        auto_fix_default: false,
        resolved_code: Some("MUT201"),
        summary: "Strict mode of a `write-owners` contract (`unresolved`, `\"unique\"` by default): writing an attribute named like a target on an object of unknown class, or a computed attribute name on a guarded class.",
        doc: include_str!("../rule-docs/MUT205.md"),
    },
    RuleMeta {
        code: "MUT206",
        slug: "unresolved-guarded-read",
        family: RuleFamily::Mut,
        certainty: Certainty::Heuristic,
        activation: Activation::Contract,
        consequence: Consequence::Bug,
        size_dependent_fix: false,
        unsafe_fix: false,
        auto_fix_default: false,
        resolved_code: Some("MUT203"),
        summary: "Strict mode of a `read-owners` contract (`unresolved`, `\"unique\"` by default): reading an attribute named like a target on an object of unknown class.",
        doc: include_str!("../rule-docs/MUT206.md"),
    },
    RuleMeta {
        code: "MUT207",
        slug: "unresolved-guarded-call",
        family: RuleFamily::Mut,
        certainty: Certainty::Heuristic,
        activation: Activation::Contract,
        consequence: Consequence::Bug,
        size_dependent_fix: false,
        unsafe_fix: false,
        auto_fix_default: false,
        resolved_code: Some("MUT204"),
        summary: "Strict mode of a `call-owners` contract (`unresolved`, `\"unique\"` by default): calling a method named like a target on an object of unknown class.",
        doc: include_str!("../rule-docs/MUT207.md"),
    },
    RuleMeta {
        code: "MUT208",
        slug: "write-without-invalidation",
        family: RuleFamily::Mut,
        certainty: Certainty::Heuristic,
        activation: Activation::Contract,
        consequence: Consequence::Bug,
        size_dependent_fix: false,
        unsafe_fix: false,
        auto_fix_default: false,
        resolved_code: None,
        summary: "Writing a declared `invalidation` target (directly, via alias, or via helper) without reaching one of its invalidators on every path to the function's return.",
        doc: include_str!("../rule-docs/MUT208.md"),
    },
    RuleMeta {
        code: "MUT209",
        slug: "walk-mirror-misses-place",
        family: RuleFamily::Mut,
        certainty: Certainty::Heuristic,
        activation: Activation::Contract,
        consequence: Consequence::Bug,
        size_dependent_fix: false,
        unsafe_fix: false,
        auto_fix_default: false,
        resolved_code: None,
        summary: "A mirror of a `walk-mirrors` contract does not read a place of the document that the contract's home walk reaches, or does not apply a filter the home applies on the way.",
        doc: include_str!("../rule-docs/MUT209.md"),
    },
    RuleMeta {
        code: "EFF101",
        slug: "async-blocking-call",
        family: RuleFamily::Eff,
        certainty: Certainty::Exact,
        activation: Activation::Default,
        consequence: Consequence::Bug,
        size_dependent_fix: false,
        unsafe_fix: false,
        auto_fix_default: false,
        resolved_code: None,
        summary: "A call in `async def` that always runs a network, database, subprocess, or sleep call that waits on the event loop; its heuristic reports, a call that can reach a blocking call.",
        doc: include_str!("../rule-docs/EFF101.md"),
    },
    RuleMeta {
        code: "EFF102",
        slug: "loop-unpooled-client",
        family: RuleFamily::Eff,
        certainty: Certainty::Exact,
        activation: Activation::Default,
        consequence: Consequence::Slowdown,
        size_dependent_fix: false,
        unsafe_fix: false,
        auto_fix_default: false,
        resolved_code: None,
        summary: "A loop over data whose every iteration makes an unpooled HTTP/DB/RPC client or a sessionless request; its heuristic reports, a loop that can make one on every iteration.",
        doc: include_str!("../rule-docs/EFF102.md"),
    },
    RuleMeta {
        code: "EFF103",
        slug: "loop-db-query",
        family: RuleFamily::Eff,
        certainty: Certainty::Exact,
        activation: Activation::Default,
        consequence: Consequence::Slowdown,
        size_dependent_fix: false,
        unsafe_fix: false,
        auto_fix_default: false,
        resolved_code: None,
        summary: "A loop over data whose every iteration sends a database statement; its heuristic reports, a loop that can run a database query on every iteration.",
        doc: include_str!("../rule-docs/EFF103.md"),
    },
    RuleMeta {
        code: "EFF105",
        slug: "async-blocking-fs",
        family: RuleFamily::Eff,
        certainty: Certainty::Exact,
        activation: Activation::OptIn,
        consequence: Consequence::Slowdown,
        size_dependent_fix: false,
        unsafe_fix: false,
        auto_fix_default: false,
        resolved_code: None,
        summary: "A call in `async def` that always runs blocking local filesystem I/O on the event loop, and in its heuristic reports a call that can reach it.",
        doc: include_str!("../rule-docs/EFF105.md"),
    },
    RuleMeta {
        code: "EFF106",
        slug: "lock-or-tx-held-across-io",
        family: RuleFamily::Eff,
        certainty: Certainty::Heuristic,
        activation: Activation::OptIn,
        consequence: Consequence::Bug,
        size_dependent_fix: false,
        unsafe_fix: false,
        auto_fix_default: false,
        resolved_code: None,
        summary: "`await` or blocking network I/O while holding a `threading` lock or a DB transaction.",
        doc: include_str!("../rule-docs/EFF106.md"),
    },
    RuleMeta {
        code: "EFF107",
        slug: "unretained-async-task",
        family: RuleFamily::Eff,
        certainty: Certainty::Heuristic,
        activation: Activation::OptIn,
        consequence: Consequence::Bug,
        size_dependent_fix: false,
        unsafe_fix: false,
        auto_fix_default: false,
        resolved_code: None,
        summary: "An `asyncio.create_task` result bound to a local variable but never awaited, returned, or stored.",
        doc: include_str!("../rule-docs/EFF107.md"),
    },
    RuleMeta {
        code: "EFF109",
        slug: "lock-reacquired-while-held",
        family: RuleFamily::Eff,
        certainty: Certainty::Exact,
        activation: Activation::Default,
        consequence: Consequence::Bug,
        size_dependent_fix: false,
        unsafe_fix: false,
        auto_fix_default: false,
        resolved_code: None,
        summary: "A non-reentrant lock (`threading.Lock`, `asyncio.Lock`) taken again, directly or through a call, while it is held (the thread or task waits for itself).",
        doc: include_str!("../rule-docs/EFF109.md"),
    },
    RuleMeta {
        code: "EFF110",
        slug: "exclusive-object-fanout",
        family: RuleFamily::Eff,
        certainty: Certainty::Heuristic,
        activation: Activation::OptIn,
        consequence: Consequence::Bug,
        size_dependent_fix: false,
        unsafe_fix: false,
        auto_fix_default: false,
        resolved_code: None,
        summary: "An object allowing one operation at a time (`asyncio.StreamReader`, an asyncpg connection, a WebSocket) used by tasks started together (`asyncio.gather`, a task group).",
        doc: include_str!("../rule-docs/EFF110.md"),
    },
    RuleMeta {
        code: "EFF112",
        slug: "set-order-output",
        family: RuleFamily::Eff,
        certainty: Certainty::Heuristic,
        activation: Activation::OptIn,
        consequence: Consequence::Bug,
        size_dependent_fix: false,
        unsafe_fix: false,
        auto_fix_default: false,
        resolved_code: None,
        summary: "The iteration order of a set of strings, which changes between runs, or of a directory listing, which differs between file systems, reaches a file, a stream, a serializer, or a raised exception's message.",
        doc: include_str!("../rule-docs/EFF112.md"),
    },
    RuleMeta {
        code: "EFF114",
        slug: "recursion-error-as-value",
        family: RuleFamily::Eff,
        certainty: Certainty::Heuristic,
        activation: Activation::OptIn,
        consequence: Consequence::Bug,
        size_dependent_fix: false,
        unsafe_fix: false,
        auto_fix_default: false,
        resolved_code: None,
        summary: "An `except` clause around a recursion (a call cycle reached from its `try` body) takes the `RecursionError` and goes on without raising, so the result depends on the stack depth.",
        doc: include_str!("../rule-docs/EFF114.md"),
    },
    RuleMeta {
        code: "EFF115",
        slug: "async-def-as-sync-callback",
        family: RuleFamily::Eff,
        certainty: Certainty::Heuristic,
        activation: Activation::OptIn,
        consequence: Consequence::Bug,
        size_dependent_fix: false,
        unsafe_fix: false,
        auto_fix_default: false,
        resolved_code: None,
        summary: "An `async def` handed to a library call that calls it without awaiting what it returns (a thread's target, an executor's function, an `atexit` or signal handler, a `filter` predicate), so the call only creates a coroutine and the body does not run.",
        doc: include_str!("../rule-docs/EFF115.md"),
    },
    RuleMeta {
        code: "EFF116",
        slug: "generator-never-iterated",
        family: RuleFamily::Eff,
        certainty: Certainty::Exact,
        activation: Activation::Default,
        consequence: Consequence::MinorBug,
        size_dependent_fix: false,
        unsafe_fix: false,
        auto_fix_default: false,
        resolved_code: None,
        summary: "A call of a generator function whose generator nothing iterates (a statement, a value only tested for truth, a function handed to a thread, an `atexit` handler, or a `filter` predicate), so its body does not run.",
        doc: include_str!("../rule-docs/EFF116.md"),
    },
    RuleMeta {
        code: "EFF117",
        slug: "unlocked-write-of-guarded-state",
        family: RuleFamily::Eff,
        certainty: Certainty::Heuristic,
        activation: Activation::OptIn,
        consequence: Consequence::Bug,
        size_dependent_fix: false,
        unsafe_fix: false,
        auto_fix_default: false,
        resolved_code: None,
        summary: "State that another writer changes holding a thread lock (`threading.Lock`, `RLock`, `Condition`, `Semaphore`), changed here holding none, where a thread heki resolves can run one of the writes: an update can be lost.",
        doc: include_str!("../rule-docs/EFF117.md"),
    },
    RuleMeta {
        code: "EFF118",
        slug: "unshielded-cleanup-checkpoint",
        family: RuleFamily::Eff,
        certainty: Certainty::Heuristic,
        activation: Activation::OptIn,
        consequence: Consequence::Bug,
        size_dependent_fix: false,
        unsafe_fix: false,
        auto_fix_default: false,
        resolved_code: None,
        summary: "A cleanup (a `finally` body, an `except` taking the cancellation, an `__aexit__`) that awaits a call reaching an AnyIO or Trio cancellation checkpoint with no shield on the way: in a cancelled scope the cleanup stops there.",
        doc: include_str!("../rule-docs/EFF118.md"),
    },
    RuleMeta {
        code: "EFF119",
        slug: "yield-in-cancel-scope",
        family: RuleFamily::Eff,
        certainty: Certainty::Heuristic,
        activation: Activation::OptIn,
        consequence: Consequence::Bug,
        size_dependent_fix: false,
        unsafe_fix: false,
        auto_fix_default: false,
        resolved_code: None,
        summary: "A `yield` of a plain generator while a cancel scope of the running task is open (a task group, a nursery, a timeout, a cancel scope, or a project context manager holding one across its own `yield`): a cancellation of the scope while the generator is suspended lands in the code iterating it, and the scope exits wherever the generator is resumed or closed.",
        doc: include_str!("../rule-docs/EFF119.md"),
    },
    RuleMeta {
        code: "EFF121",
        slug: "input-error-escapes-entry",
        family: RuleFamily::Eff,
        certainty: Certainty::Heuristic,
        activation: Activation::OptIn,
        consequence: Consequence::MinorBug,
        size_dependent_fix: false,
        unsafe_fix: false,
        auto_fix_default: false,
        resolved_code: None,
        summary: "A call the catalog says raises on bad input (`tomllib.loads`, `Path.read_text`, `str.encode`), given a value that is no constant, whose exception no `except` takes on the way up to an entry point (a `[project.scripts]` function, a `__main__` block, a `lint.exceptions.entries` function): bad input ends the program in a traceback instead of a message.",
        doc: include_str!("../rule-docs/EFF121.md"),
    },
    RuleMeta {
        code: "EFF124",
        slug: "retry-repeats-effects",
        family: RuleFamily::Eff,
        certainty: Certainty::Heuristic,
        activation: Activation::OptIn,
        consequence: Consequence::Bug,
        size_dependent_fix: false,
        unsafe_fix: false,
        auto_fix_default: false,
        resolved_code: None,
        summary: "A second attempt of a call over the same input that may repeat what the first attempt changed (the output, module globals, a shared receiver or argument): a retry after a raise (a call in an `except` clause after the same call in the `try` body, or a retry loop) repeats what the first call changed before it raised, and a redo, whose first call returned normally and whose result only a test read, repeats everything the first call changed.",
        doc: include_str!("../rule-docs/EFF124.md"),
    },
    RuleMeta {
        code: "EFF125",
        slug: "path-changed-while-open",
        family: RuleFamily::Eff,
        certainty: Certainty::Heuristic,
        activation: Activation::OptIn,
        consequence: Consequence::Bug,
        size_dependent_fix: false,
        unsafe_fix: false,
        auto_fix_default: false,
        resolved_code: None,
        summary: "A path renamed, replaced or deleted (`os.replace`, `Path.unlink`, `shutil.rmtree`), directly or through a call, while a `with` of the same function holds a handle on it or on a path below it open (`open`, `os.scandir`, `zipfile.ZipFile`): Windows refuses the change with `PermissionError`, which POSIX allows.",
        doc: include_str!("../rule-docs/EFF125.md"),
    },
    RuleMeta {
        code: "EFF201",
        slug: "effect-boundary-violation",
        family: RuleFamily::Eff,
        certainty: Certainty::Heuristic,
        activation: Activation::Contract,
        consequence: Consequence::Bug,
        size_dependent_fix: false,
        unsafe_fix: false,
        auto_fix_default: false,
        resolved_code: None,
        summary: "Reaching a forbidden effect (directly or through calls) from a declared `effect-boundaries` scope.",
        doc: include_str!("../rule-docs/EFF201.md"),
    },
    RuleMeta {
        code: "DATA101",
        slug: "loop-carried-concat",
        family: RuleFamily::Data,
        certainty: Certainty::Exact,
        activation: Activation::Default,
        consequence: Consequence::Slowdown,
        size_dependent_fix: false,
        unsafe_fix: false,
        auto_fix_default: false,
        resolved_code: None,
        summary: "Loop-carried quadratic `pandas.concat` / `numpy.vstack` / `numpy.append` accumulation.",
        doc: include_str!("../rule-docs/DATA101.md"),
    },
    RuleMeta {
        code: "DATA102",
        slug: "merged-json-kinds",
        family: RuleFamily::Data,
        certainty: Certainty::Heuristic,
        activation: Activation::OptIn,
        consequence: Consequence::Bug,
        size_dependent_fix: false,
        unsafe_fix: false,
        auto_fix_default: false,
        resolved_code: None,
        summary: "A JSON value (from a declared `data-value` source, or of a declared union of `bool` and a number) hashed or compared where a `true` merges with a `1`: a set member, a dict key, a `functools` cache argument, `==`, `!=`, or `in`.",
        doc: include_str!("../rule-docs/DATA102.md"),
    },
    RuleMeta {
        code: "DATA103",
        slug: "json-falsy-as-absent",
        family: RuleFamily::Data,
        certainty: Certainty::Heuristic,
        activation: Activation::OptIn,
        consequence: Consequence::Bug,
        size_dependent_fix: false,
        unsafe_fix: false,
        auto_fix_default: false,
        resolved_code: None,
        summary: "A truthiness test (`if v`, `not v`, `v or d`, `bool(v)`) of a JSON value from a declared `data-value` source that is not declared a container: a JSON `false`, `0`, or `\"\"` reads as absent.",
        doc: include_str!("../rule-docs/DATA103.md"),
    },
    RuleMeta {
        code: "DATA104",
        slug: "invalid-regex-pattern",
        family: RuleFamily::Data,
        certainty: Certainty::Heuristic,
        activation: Activation::OptIn,
        consequence: Consequence::Bug,
        size_dependent_fix: false,
        unsafe_fix: false,
        auto_fix_default: false,
        resolved_code: None,
        summary: "A regular expression literal its engine refuses: the `pattern` of a pydantic model's field (`Field`, `StringConstraints`, `constr`) that the Rust `regex` engine the model's configuration chooses cannot compile, so building the model raises `SchemaError`.",
        doc: include_str!("../rule-docs/DATA104.md"),
    },
    RuleMeta {
        code: "DATA105",
        slug: "quoted-git-pathnames",
        family: RuleFamily::Data,
        certainty: Certainty::Heuristic,
        activation: Activation::OptIn,
        consequence: Consequence::MinorBug,
        size_dependent_fix: false,
        unsafe_fix: false,
        auto_fix_default: false,
        resolved_code: None,
        summary: "A line of git's output listing pathnames without `-z` (`git diff --name-only`, `git ls-files`, `git status --porcelain`), also through project wrappers, used as the name of a file: a path made of it, `open`, a set member, a dict key, `in`, `startswith`: git quotes a name holding a byte above 0x7f, `\"`, `\\` or a control character.",
        doc: include_str!("../rule-docs/DATA105.md"),
    },
    RuleMeta {
        code: "IMP101",
        slug: "import-cycle",
        family: RuleFamily::Imp,
        certainty: Certainty::Heuristic,
        activation: Activation::OptIn,
        consequence: Consequence::MinorBug,
        size_dependent_fix: false,
        unsafe_fix: false,
        auto_fix_default: false,
        resolved_code: None,
        summary: "Project modules that import each other while they load (an import cycle), reported once per group at the import closing a shortest cycle.",
        doc: include_str!("../rule-docs/IMP101.md"),
    },
    RuleMeta {
        code: "IMP102",
        slug: "circular-import-failure",
        family: RuleFamily::Imp,
        certainty: Certainty::Heuristic,
        activation: Activation::OptIn,
        consequence: Consequence::Bug,
        size_dependent_fix: false,
        unsafe_fix: false,
        auto_fix_default: false,
        resolved_code: None,
        summary: "A `from M import name` that raises `ImportError` when a module of its import cycle is imported before the others, because `M` is still loading and has not bound `name`.",
        doc: include_str!("../rule-docs/IMP102.md"),
    },
    RuleMeta {
        code: "IMP104",
        slug: "development-code-import",
        family: RuleFamily::Imp,
        certainty: Certainty::Heuristic,
        activation: Activation::OptIn,
        consequence: Consequence::Bug,
        size_dependent_fix: false,
        unsafe_fix: false,
        auto_fix_default: false,
        resolved_code: None,
        summary: "A module of the package the project distributes imports test code, or a module outside the source roots of a src layout, by an import that runs.",
        doc: include_str!("../rule-docs/IMP104.md"),
    },
    RuleMeta {
        code: "IMP105",
        slug: "lazy-name-listed-twice",
        family: RuleFamily::Imp,
        certainty: Certainty::Heuristic,
        activation: Activation::OptIn,
        consequence: Consequence::MinorBug,
        size_dependent_fix: false,
        unsafe_fix: false,
        auto_fix_default: false,
        resolved_code: None,
        summary: "A module with a `__getattr__` (PEP 562) whose `__dir__`, or another module function, returns its namespace and the table of lazy names joined as a list, while the hook or a submodule import binds a lazy name in the module: once read, the name is listed twice.",
        doc: include_str!("../rule-docs/IMP105.md"),
    },
    RuleMeta {
        code: "IMP106",
        slug: "lazy-name-missing-from-dir",
        family: RuleFamily::Imp,
        certainty: Certainty::Heuristic,
        activation: Activation::OptIn,
        consequence: Consequence::MinorBug,
        size_dependent_fix: false,
        unsafe_fix: false,
        auto_fix_default: false,
        resolved_code: None,
        summary: "A literal `__all__` listing a name that only the module's `__getattr__` (PEP 562) serves, in a module with no `__dir__`: `dir()` of the module leaves the name out.",
        doc: include_str!("../rule-docs/IMP106.md"),
    },
    RuleMeta {
        code: "IMP107",
        slug: "public-api-removed",
        family: RuleFamily::Imp,
        certainty: Certainty::Exact,
        activation: Activation::Default,
        consequence: Consequence::Bug,
        size_dependent_fix: false,
        unsafe_fix: false,
        auto_fix_default: false,
        resolved_code: None,
        summary: "A public module, a name a module exports, a public member of an exported class, or a call of a public function that the summary snapshot records and the project no longer gives or takes: code outside the project that uses it fails.",
        doc: include_str!("../rule-docs/IMP107.md"),
    },
    RuleMeta {
        code: "IMP201",
        slug: "import-boundary-violation",
        family: RuleFamily::Imp,
        certainty: Certainty::Heuristic,
        activation: Activation::Contract,
        consequence: Consequence::Bug,
        size_dependent_fix: false,
        unsafe_fix: false,
        auto_fix_default: false,
        resolved_code: None,
        summary: "An import that an `import-boundaries` contract does not allow: a forbidden module, or one outside the allowed imports.",
        doc: include_str!("../rule-docs/IMP201.md"),
    },
    RuleMeta {
        code: "IMP202",
        slug: "unresolved-guarded-import",
        family: RuleFamily::Imp,
        certainty: Certainty::Heuristic,
        activation: Activation::Contract,
        consequence: Consequence::Bug,
        size_dependent_fix: false,
        unsafe_fix: false,
        auto_fix_default: false,
        resolved_code: Some("IMP201"),
        summary: "Strict mode of an `import-boundaries` contract (`unresolved = \"report\"`): an import whose module heki cannot name, which may be one the contract does not allow.",
        doc: include_str!("../rule-docs/IMP202.md"),
    },
    RuleMeta {
        code: "IMP302",
        slug: "optional-dependency-at-import-time",
        family: RuleFamily::Imp,
        certainty: Certainty::Heuristic,
        activation: Activation::OptIn,
        consequence: Consequence::Bug,
        size_dependent_fix: false,
        unsafe_fix: false,
        auto_fix_default: false,
        resolved_code: None,
        summary: "Importing a top-level package or a script's module loads, while it loads, a module whose distribution the project declares only in extras, so the import fails without them.",
        doc: include_str!("../rule-docs/IMP302.md"),
    },
    RuleMeta {
        code: "OPT101",
        slug: "list-quadratic-concat",
        family: RuleFamily::Opt,
        certainty: PROVEN_OPT_TIER,
        activation: Activation::Default,
        consequence: Consequence::Slowdown,
        size_dependent_fix: false,
        unsafe_fix: false,
        auto_fix_default: true,
        resolved_code: None,
        summary: "Unconditionally profitable `list` quadratic concatenation (`x = x + [e]` -> `x.append(e)`).",
        doc: include_str!("../rule-docs/OPT101.md"),
    },
    RuleMeta {
        code: "OPT102",
        slug: "set-dict-quadratic-merge",
        family: RuleFamily::Opt,
        certainty: PROVEN_OPT_TIER,
        activation: Activation::Default,
        consequence: Consequence::Slowdown,
        size_dependent_fix: false,
        unsafe_fix: false,
        auto_fix_default: true,
        resolved_code: None,
        summary: "Unconditionally profitable `set`/`dict` quadratic merge (`{**d, ...}` with `d` first).",
        doc: include_str!("../rule-docs/OPT102.md"),
    },
    RuleMeta {
        code: "OPT103",
        slug: "immutable-quadratic-concat",
        family: RuleFamily::Opt,
        certainty: PROVEN_OPT_TIER,
        activation: Activation::OptIn,
        consequence: Consequence::Slowdown,
        size_dependent_fix: false,
        unsafe_fix: false,
        auto_fix_default: false,
        resolved_code: None,
        summary: "Size-dependent immutable quadratic accumulation (`bytes`/`tuple`/attr `str`).",
        doc: include_str!("../rule-docs/OPT103.md"),
    },
    RuleMeta {
        code: "OPT110",
        slug: "loop-linear-membership",
        family: RuleFamily::Opt,
        certainty: PROVEN_OPT_TIER,
        activation: Activation::OptIn,
        consequence: Consequence::Slowdown,
        size_dependent_fix: true,
        unsafe_fix: false,
        auto_fix_default: false,
        resolved_code: None,
        summary: "Size-dependent `e in lst` inside a loop -> hoist `set` outside loop.",
        doc: include_str!("../rule-docs/OPT110.md"),
    },
    RuleMeta {
        code: "OPT111",
        slug: "loop-linear-dedup",
        family: RuleFamily::Opt,
        certainty: PROVEN_OPT_TIER,
        activation: Activation::OptIn,
        consequence: Consequence::Slowdown,
        size_dependent_fix: true,
        unsafe_fix: false,
        auto_fix_default: false,
        resolved_code: None,
        summary: "Size-dependent `if v not in seen: seen.append(v)` -> auxiliary `set`.",
        doc: include_str!("../rule-docs/OPT111.md"),
    },
    RuleMeta {
        code: "OPT112",
        slug: "loop-linear-list-lookup",
        family: RuleFamily::Opt,
        certainty: Certainty::Heuristic,
        activation: Activation::OptIn,
        consequence: Consequence::Slowdown,
        size_dependent_fix: false,
        unsafe_fix: false,
        auto_fix_default: false,
        resolved_code: None,
        summary: "Size-dependent `list.index` / `list.remove` / `list.count` inside a loop (repeated linear scans).",
        doc: include_str!("../rule-docs/OPT112.md"),
    },
    RuleMeta {
        code: "OPT113",
        slug: "nested-loop-equijoin",
        family: RuleFamily::Opt,
        certainty: Certainty::Exact,
        activation: Activation::Default,
        consequence: Consequence::Slowdown,
        size_dependent_fix: false,
        unsafe_fix: false,
        auto_fix_default: false,
        resolved_code: None,
        summary: "Size-dependent nested-loop equi-join (`for a in A: for b in B: if a.k == b.k`) -> `dict` index.",
        doc: include_str!("../rule-docs/OPT113.md"),
    },
    RuleMeta {
        code: "OPT120",
        slug: "list-front-pop",
        family: RuleFamily::Opt,
        certainty: PROVEN_OPT_TIER,
        activation: Activation::OptIn,
        consequence: Consequence::Slowdown,
        size_dependent_fix: true,
        unsafe_fix: false,
        auto_fix_default: false,
        resolved_code: None,
        summary: "Size-dependent `q.pop(0)` / `del q[0]` / `q = q[1:]` -> `collections.deque`.",
        doc: include_str!("../rule-docs/OPT120.md"),
    },
    RuleMeta {
        code: "OPT121",
        slug: "list-front-insert",
        family: RuleFamily::Opt,
        certainty: PROVEN_OPT_TIER,
        activation: Activation::OptIn,
        consequence: Consequence::Slowdown,
        size_dependent_fix: true,
        unsafe_fix: false,
        auto_fix_default: false,
        resolved_code: None,
        summary: "Size-dependent `q.insert(0, v)` -> `collections.deque`.",
        doc: include_str!("../rule-docs/OPT121.md"),
    },
    RuleMeta {
        code: "OPT130",
        slug: "loop-invariant-container-rebuild",
        family: RuleFamily::Opt,
        certainty: PROVEN_OPT_TIER,
        activation: Activation::OptIn,
        consequence: Consequence::Slowdown,
        size_dependent_fix: true,
        unsafe_fix: false,
        auto_fix_default: false,
        resolved_code: None,
        summary: "Size-dependent loop-invariant container reconstruction (`e in set(keys)`).",
        doc: include_str!("../rule-docs/OPT130.md"),
    },
];

/// Look up a rule by either code (`EFF101`) or slug (`async-blocking-call`).
pub fn find_rule(query: &str) -> Option<&'static RuleMeta> {
    CORE_RULES
        .iter()
        .find(|r| r.code.eq_ignore_ascii_case(query) || r.slug.eq_ignore_ascii_case(query))
}

/// A rule code heki no longer has. Naming it is an unknown rule, and the error says what became
/// of it instead of offering the nearest rule.
#[derive(Debug, Clone, Copy)]
pub struct RemovedRule {
    pub code: &'static str,
    /// Its name, when no rule has that name now (`MUT208` kept the name of `MUT109`).
    pub slug: Option<&'static str>,
    pub fate: Removal,
}

/// What became of a [`RemovedRule`].
#[derive(Debug, Clone, Copy)]
pub enum Removal {
    /// Its reports are the heuristic reports of this rule.
    Folded(&'static str),
    /// The rule has this code now.
    Renamed(&'static str),
    /// No rule took its reports. The text says what reports them.
    Removed(&'static str),
}

/// The codes heki dropped, oldest first.
pub const REMOVED_RULES: &[RemovedRule] = &[
    RemovedRule {
        code: "MUT109",
        slug: None,
        fate: Removal::Renamed("MUT208"),
    },
    RemovedRule {
        code: "EFF111",
        slug: Some("async-possibly-blocking-call"),
        fate: Removal::Folded("EFF101"),
    },
    RemovedRule {
        code: "EFF113",
        slug: Some("loop-possible-db-query"),
        fate: Removal::Folded("EFF103"),
    },
    RemovedRule {
        code: "IMP301",
        slug: Some("development-dependency-at-import-time"),
        fate: Removal::Removed(
            "ty's `missing-direct-dependency` reports imports of distributions declared only in a dependency group",
        ),
    },
    RemovedRule {
        code: "EFF202",
        slug: Some("path-boundary-violation"),
        fate: Removal::Removed(
            "a project test or a fixture keeps tests off the files below a directory, as the `path-boundaries` contract did",
        ),
    },
];

/// The removed rule `query` names by its code or its name.
pub fn removed_rule(query: &str) -> Option<&'static RemovedRule> {
    REMOVED_RULES.iter().find(|r| {
        r.code.eq_ignore_ascii_case(query) || r.slug.is_some_and(|s| s.eq_ignore_ascii_case(query))
    })
}

impl RemovedRule {
    /// The code of the rule that has its reports now, if one has.
    pub fn now(&self) -> Option<&'static str> {
        match self.fate {
            Removal::Folded(code) | Removal::Renamed(code) => Some(code),
            Removal::Removed(_) => None,
        }
    }

    /// What became of it, as a line of help.
    pub fn note(&self) -> String {
        let old = match self.slug {
            Some(slug) => format!("`{}` ({slug})", self.code),
            None => format!("`{}`", self.code),
        };
        let now = |code: &str| {
            let r = find_rule(code).expect("a removed rule points at a registered one");
            format!("`{}` ({}): write `{}`", r.code, r.slug, r.code)
        };
        match self.fate {
            Removal::Folded(code) => format!("{old} is now the heuristic tier of {}", now(code)),
            Removal::Renamed(code) => format!("{old} is now {}", now(code)),
            Removal::Removed(what) => format!("{old} was removed: {what}"),
        }
    }
}

/// The rules whose report stands for a group of modules, which its target lists
/// ([`Diagnostic::group`]): `IMP101` reports each group of modules importing each other once.
const GROUP_RULES: [&str; 1] = ["IMP101"];

/// Whether the reports of the rule `code` stand for groups of modules: a Ratchet baseline
/// covers one by an entry of a group holding all of its modules.
pub fn reports_groups(code: &str) -> bool {
    GROUP_RULES.contains(&code)
}

/// The Ratchet baseline at `path` as the rules read it: the entries of a rule reporting groups
/// are of groups ([`reports_groups`]), and an unresolved code and the code its reports take once
/// resolved ([`RuleMeta::resolved_code`]) are matched as one family.
pub fn load_baseline(
    path: &std::path::Path,
) -> Result<heki_diagnostics::RatchetBaseline, heki_diagnostics::BaselineError> {
    parse_baseline(&heki_diagnostics::RatchetBaseline::read_text(path)?, path)
}

/// [`load_baseline`] of `text`, read from the file at `path`.
pub fn parse_baseline(
    text: &str,
    path: &std::path::Path,
) -> Result<heki_diagnostics::RatchetBaseline, heki_diagnostics::BaselineError> {
    let families = (CORE_RULES.iter())
        .filter_map(|rule| Some((rule.code, rule.resolved_code?)))
        .collect();
    Ok(
        heki_diagnostics::RatchetBaseline::from_toml_str(text, path, reports_groups)?
            .with_families(families),
    )
}

// ==================================================================== project check

/// A module unit while the per-unit rules check it, with the types of its functions that the
/// rules' contexts share ([`heki_effect::KeptTypes`]): every rule reads the unit's module against
/// the same project declarations, so each function's types are inferred once per unit. They are
/// dropped with the unit's reports.
pub(crate) struct UnitRun<'u, 'a> {
    unit: &'u ModuleUnit<'a>,
    kept: heki_effect::KeptTypes,
}

impl<'u, 'a> UnitRun<'u, 'a> {
    pub(crate) fn new(unit: &'u ModuleUnit<'a>) -> Self {
        Self {
            unit,
            kept: heki_effect::KeptTypes::default(),
        }
    }

    /// The type context of the unit's module for a rule, sharing the types inferred for the
    /// unit's other rules.
    pub(crate) fn type_ctx<'c>(
        &'c self,
        cx: &'c CheckContext<'_>,
    ) -> heki_effect::resolver::TypeCtx<'c> {
        heki_effect::resolver::TypeCtx::new(&self.unit.input, cx.decls, cx.kb)
            .sharing_types(&self.kept)
    }
}

impl<'a> std::ops::Deref for UnitRun<'_, 'a> {
    type Target = ModuleUnit<'a>;

    fn deref(&self) -> &ModuleUnit<'a> {
        self.unit
    }
}

#[derive(Debug, Clone, PartialEq, Error)]
pub enum RuleConfigError {
    /// A `targets` / `forbid-writes` entry of `section` that is not `Class.attr`.
    #[error("invalid {section} target `{target}` (expected `Class.attr`)")]
    InvalidTarget {
        section: &'static str,
        target: String,
    },
    /// A `guarded-by` lock that names no attribute of a class and no name of a module.
    #[error(
        "invalid {section} `{contract}` guarded-by `{lock}` (expected `Class.attr` or `module.NAME`)"
    )]
    InvalidLock {
        section: &'static str,
        contract: String,
        lock: String,
    },
    /// A container entry (`Class.attr["key"]`) or items (`Class[*]`) among read targets.
    #[error(
        "invalid {section} target `{target}`: a container entry (`Class.attr[\"key\"]`) or the items of a class (`Class[*]`) is a write target only; reads are of `Class.attr`"
    )]
    ItemTarget {
        section: &'static str,
        target: String,
        /// The target names the items of a class (`Class[*]`, `Class["key"]`), not an entry of
        /// an attribute's container.
        items: bool,
    },
    #[error(
        "unknown `forbid` token `{token}` in effect-boundaries `{boundary}` (expected {expected})"
    )]
    UnknownForbid {
        boundary: String,
        token: String,
        expected: &'static str,
        values: &'static [&'static str],
    },
    #[error("effect-boundaries `{0}` sets `allow-writes` but no `forbid-writes`")]
    AllowWritesWithoutForbid(String),
    #[error("effect-boundaries `{0}` sets `allow-reads` but no `forbid-reads`")]
    AllowReadsWithoutForbid(String),
    /// A class of a `lambda-parameters` table naming no class in a module passing the lambdas
    /// it types.
    #[error(
        "`lambda-parameters` class `{class}` for parameter `{parameter}` of `{passed_to}` names no class in `{module}`"
    )]
    LambdaTypeNamesNoClass {
        passed_to: String,
        parameter: String,
        class: String,
        module: String,
    },
    /// A module pattern of an import contract naming a group heki does not know.
    #[error(
        "unknown group `{pattern}` in {context} (expected `<stdlib>`, `<project>`, `<third-party>`, or `<private>`)"
    )]
    ImportGroup {
        pattern: String,
        context: &'static str,
    },
    /// A group that only names imports to forbid (`<private>`) in `allow-imports`.
    #[error("group `{pattern}` in {context}: the group names imports a contract forbids")]
    AllowedGroup {
        pattern: String,
        context: &'static str,
    },
    /// A group or a name of a module in `entry-packages`, which names packages.
    #[error(
        "invalid package `{pattern}` in {context} (expected a package or a glob of packages, not a group or `module:name`)"
    )]
    EntryPackage {
        pattern: String,
        context: &'static str,
    },
    /// A group in `relative-imports`: a relative import reaches only modules of the importer's
    /// own top-level package, which no group names.
    #[error(
        "group `{pattern}` in {context}: a relative import reaches only the modules of the importer's own top-level package (expected a module or a glob)"
    )]
    RelativeGroup {
        pattern: String,
        context: &'static str,
    },
    /// A group on the importing side of an import contract (`importers`, a module pattern of
    /// `exclude`, the importer of an import pair): a group names imported modules only.
    #[error(
        "group `{pattern}` in {context}: groups are only valid for imported modules (expected a module or a glob)"
    )]
    ImporterGroup {
        pattern: String,
        context: &'static str,
    },
    /// A value of a key outside the contracts (`imports.cycle-edges`) that the key does not take.
    #[error("unknown `{key}` value `{value}` in {table} (expected {expected})")]
    UnknownValue {
        table: &'static str,
        key: &'static str,
        value: String,
        expected: &'static str,
        values: &'static [&'static str],
    },
    /// A colon in a module pattern of an import contract that no dotted spelling replaces
    /// (`pkg.a:`, `a:b:c`).
    #[error(
        "invalid name `{pattern}` in {context} (expected a module or a dotted name a module binds, without a colon)"
    )]
    ImportName {
        pattern: String,
        context: &'static str,
    },
    /// An import pair table of an import boundary's `exclude` with an empty side.
    #[error(
        "invalid pair `{pattern}` in {context} (expected `{{ importer = \"...\", imported = \"...\" }}`)"
    )]
    ImportPair {
        pattern: String,
        context: &'static str,
    },
    #[error("invalid glob `{pattern}` in {context}: {cause}")]
    Glob {
        pattern: String,
        context: &'static str,
        cause: heki_env::glob::Error,
    },
    /// An entry naming `<external>` other than as `<external>.<name>`.
    #[error(
        "invalid {context} entry `{target}`: `<external>` stands for every module and class outside the project, followed by one name (`<external>._*`)"
    )]
    ExternalMembers {
        target: String,
        context: &'static str,
    },
    /// A dotted entry the project reads two ways, as Python reads a dotted name: through the
    /// module `{package}.{name}`, which is a module of the project, and through the object the
    /// package `{package}` binds to `{name}` (a class it defines, or a name it binds again).
    #[error(
        "{context} entry `{entry}` names both the module `{package}.{name}` and the name `{name}` the package `{package}` binds"
    )]
    AmbiguousName {
        entry: String,
        context: &'static str,
        package: String,
        name: String,
    },
    /// A `module:qualname` pattern with more than one colon or an empty part.
    #[error(
        "invalid pattern `{pattern}` in {context} (expected `module:qualname`, one colon with a name on each side)"
    )]
    ModulePattern {
        pattern: String,
        context: &'static str,
    },
    #[error("the globs of {context} are too many to match together: {cause}")]
    GlobSet {
        context: &'static str,
        cause: globset::Error,
    },
    #[error("{0} `invalidation` contracts declared; at most {MAX_INVALIDATIONS} are supported")]
    TooManyInvalidations(usize),
    /// A walk table of a `walk-mirrors` contract naming a parameter its function does not have
    /// (`document`, a key of `arguments`).
    #[error("walk-mirrors `{contract}`: `{function}` has no parameter `{parameter}`")]
    WalkParameter {
        contract: String,
        function: String,
        parameter: String,
    },
    /// A home or a mirror of a `walk-mirrors` contract taking no parameter (after `self`) and
    /// naming none in `document`: nothing hands it the document.
    #[error("walk-mirrors `{contract}`: `{function}` takes no parameter to hand the document to")]
    WalkDocument { contract: String, function: String },
    /// A `walk-mirrors` contract without a home or without mirrors: it compares nothing.
    #[error("walk-mirrors `{contract}` sets no `{key}`")]
    WalkKey { contract: String, key: &'static str },
}

impl Explain for RuleConfigError {
    fn explain(&self) -> Problem {
        let problem = Problem::new(self.to_string());
        let in_table = |table: &str, entry: &str, key: Option<&str>, value: Option<&str>| Setting {
            table: table.to_owned(),
            entry: (!entry.is_empty()).then(|| entry.to_owned()),
            key: key.map(str::to_owned),
            value: value.map(str::to_owned),
        };
        let near = |word: &str, values: &'static [&'static str]| {
            heki_env::problem::nearest(word, values.iter().copied())
                .into_iter()
                .map(str::to_owned)
                .collect()
        };
        let boundary = |name: &str, key: &str, value: Option<&str>| {
            in_table("effect-boundaries", name, Some(key), value)
        };
        let (problem, setting) = match self {
            Self::InvalidTarget { section, target } => (
                problem.help("write a target as a class and its attribute: `\"pkg.model.DataModel.fields\"`, `\"DataModel.*\"`"),
                in_table(section, "", None, Some(target)),
            ),
            Self::InvalidLock { section, contract, lock } => (
                problem.help("name the lock as the attribute holding it, `\"pkg.cache.Cache._lock\"`, or as a module's name, `\"pkg.state._LOCK\"`"),
                in_table(section, contract, Some("guarded-by"), Some(lock)),
            ),
            Self::ItemTarget { section, target, items } => (
                problem.help(if *items {
                    "a read target is `Class.attr`: name an attribute of the class, or make the entry a `write-owners` target"
                } else {
                    "a read target is `Class.attr`: drop the `[\"key\"]`, or make the entry a `write-owners` target"
                }),
                in_table(section, "", None, Some(target)),
            ),
            Self::UnknownForbid { boundary: name, token, values, .. } => (
                match eff_rules::old_forbid(token) {
                    Some(eff_rules::OldForbid::List(list)) => problem.help(format!("`{token}` is removed: `{list}` forbids what it lists by itself")),
                    Some(eff_rules::OldForbid::Renamed(now)) => problem.help(format!("`{token}` is now `{now}`: rename the token, it forbids the same changes")),
                    None => problem.did_you_mean(near(token, values)),
                },
                boundary(name, "forbid", Some(token)),
            ),
            Self::AllowWritesWithoutForbid(name) => (
                problem.help("add `forbid-writes`, the attributes whose writes the boundary forbids, of which `allow-writes` lists the ones it allows"),
                boundary(name, "allow-writes", None),
            ),
            Self::AllowReadsWithoutForbid(name) => (
                problem.help("add `forbid-reads`, the attributes whose reads the boundary forbids, of which `allow-reads` lists the ones it allows"),
                boundary(name, "allow-reads", None),
            ),
            Self::LambdaTypeNamesNoClass { passed_to, class, .. } => (
                problem.help("name a project class as the lambdas' module names it, or by its full dotted name, or the classes of a module by a pattern (`pkg.state.*`)"),
                in_table("lambda-parameters", passed_to, Some("classes"), Some(class)),
            ),
            Self::UnknownValue { table, key, value, values, .. } => (
                problem.did_you_mean(near(value, values)),
                in_table(table, "", Some(key), Some(value)),
            ),
            Self::Glob { pattern, context, .. } => (
                problem.help("a pattern is a dotted name with `*`, `?`, or `[...]`: `\"pkg.parser.*\"`, `\"*.render\"`"),
                Setting::of_context(context, Some(pattern)),
            ),
            Self::ImportGroup { pattern, context } => (
                problem.help("name a module, a glob, or one of the groups `<stdlib>`, `<project>`, `<third-party>`, and `<private>`"),
                Setting::of_context(context, Some(pattern)),
            ),
            Self::AllowedGroup { pattern, context } => (
                problem.help(format!("move `{pattern}` to `forbid-imports`, and allow a module of it by name in `allow-imports` or an import pair of `exclude`")),
                Setting::of_context(context, Some(pattern)),
            ),
            Self::EntryPackage { pattern, context } => (
                problem.help("name the packages entered only through their `__init__`: `\"pkg.parser\"`, `\"pkg.domain.*\"`"),
                Setting::of_context(context, Some(pattern)),
            ),
            Self::RelativeGroup { pattern, context } => (
                problem.help("name the modules of the package: `\"pkg._runtime\"`, `\"pkg._runtime.*\"`"),
                Setting::of_context(context, Some(pattern)),
            ),
            Self::ImporterGroup { pattern, context } => (
                problem.help("name the importing modules by a module or a glob: `\"pkg.views\"`, `\"pkg.views.*\"`; a group goes in `allow-imports`, `forbid-imports`, or the imported side of an import pair of `exclude`"),
                Setting::of_context(context, Some(pattern)),
            ),
            Self::ImportName { pattern, context } => (
                problem.help("write a module and a name it binds as one dotted name: `\"pkg.db.Session\"` in `allow-imports`"),
                Setting::of_context(context, Some(pattern)),
            ),
            Self::ImportPair { pattern, context } => (
                problem.help("write the importing and the imported module in a table, `{ importer = \"pkg.cli\", imported = \"pkg.db\" }`"),
                Setting::of_context(context, Some(pattern)),
            ),
            Self::ExternalMembers { target, context } => (
                problem.help("write `<external>.` and the last name of the symbols, a glob or a name: `\"<external>._*\"`"),
                Setting::of_context(context, Some(target)),
            ),
            Self::ModulePattern { pattern, context } => (
                problem.help("write a dotted name: `\"pkg.db.Session.commit\"`, `\"pkg.api.LIMIT\"`"),
                Setting::of_context(context, Some(pattern)),
            ),
            Self::AmbiguousName { entry, context, package, name } => (
                problem
                    .help(format!("read one way, `{entry}` goes through the module `{package}.{name}`"))
                    .help(format!("read the other way, it goes through the object `{package}` binds `{name}` to"))
                    .help("name the definition by the module that defines it, or rename the module or the name"),
                Setting::of_context(context, Some(entry)),
            ),
            Self::GlobSet { context, .. } => (
                problem.help("write fewer patterns: a pattern with `*` covers many names"),
                Setting::of_context(context, None),
            ),
            Self::TooManyInvalidations(_) => (
                problem.help("merge the contracts whose targets the same functions invalidate"),
                in_table("invalidation", "", Some("name"), None),
            ),
            Self::WalkParameter {
                contract,
                parameter,
                ..
            } => (
                problem.help("name a parameter of the function in `document` and `arguments`"),
                in_table("walk-mirrors", contract, None, Some(parameter)),
            ),
            Self::WalkDocument { contract, .. } => (
                problem.help("a home or a mirror takes the document as a parameter: its first after `self`, or the one `document` names"),
                in_table("walk-mirrors", contract, None, None),
            ),
            Self::WalkKey { contract, key } => (
                problem.help(format!(
                    "set `{key}` in the table or in [tool.heki.walk-mirrors-defaults]"
                )),
                in_table("walk-mirrors", contract, Some(key), None),
            ),
        };
        let docs = Docs::of_table(&setting.table);
        problem.docs(docs).setting(setting)
    }
}

/// Inputs beyond the Advisory lane: the Layer 1 KB for `OPT` (Soundness lane) and the saved
/// summary snapshot for `MUT103` and `IMP107`.
pub struct CheckExtras<'a> {
    pub soundness_kb: &'a EffectiveSoundnessKb,
    /// `None`: no snapshot was loaded (`MUT103` and `IMP107` report nothing).
    pub snapshot: Option<&'a SummarySnapshot>,
    /// Whether the paths of a run over part of the project cover the file at a project-relative
    /// path, one that exists or not (`project::RunScope::covered`); `None` for a run over the
    /// whole project.
    pub covered: Option<&'a (dyn Fn(&str) -> bool + Sync)>,
    /// Declarations of every indexed module, when the caller keeps them up to date (the LSP
    /// engine); otherwise they are built from the index.
    pub decls: Option<&'a ProjectDecls>,
    /// Whether some module of the project patches `builtins` (Assumption A1(b), see
    /// [`project::ParsedFile::patches_builtins`]), when the caller knows it for files it does
    /// not check (the LSP engine checks one); otherwise decided from the checked files.
    pub project_patches_builtins: Option<bool>,
    /// The texts of files that are not checked, for the positions of the call-chain hops in them
    /// (the LSP engine checks one file).
    pub texts: Option<&'a RunTexts<'a>>,
    /// Record on each heuristic report of a claim with a premise row which premises it left
    /// open and why (`Diagnostic::open_records`, [`premises::OpenCause`]), and which conditions
    /// of the exact tier that are no premise ([`premises::ConditionCause`]). Off, nothing more
    /// is computed than the tiers need.
    pub open_premises: bool,
    /// Where the project's files are, which decides the kind of code of each module
    /// ([`heki_effect::code_kind`]).
    pub layout: ProjectLayout<'a>,
    /// The Python version the project targets (`target-version`, else `requires-python`): what
    /// a report's help and fix may use (`MUT118` recommends the builtin `sentinel` from 3.15).
    pub runtime: RuntimeProfile,
    /// Where the rules mark the allowance entries that allow an access (`unused-allowances`);
    /// `None` when no contract judges its allowances.
    pub allowance_uses: Option<&'a AllowanceUses>,
    /// What the checks of one state of the index share (the reports of the rules judged over the
    /// whole index, the parsed contracts), kept by a caller that checks one file at a time
    /// against the same index (the LSP engine); `None`: computed for this check.
    pub project_shared: Option<&'a ProjectShared>,
    /// The call sites of the index by caller, built once for the checks of one state of the
    /// index by a caller that checks many files against it (the LSP engine's round of checks);
    /// `None`: each check builds the tables its rules read.
    pub sites: Option<&'a SharedSites<'a>>,
}

/// The project root and how module names derive from the paths below it.
#[derive(Debug, Clone, Copy)]
pub struct ProjectLayout<'a> {
    pub root: &'a Path,
    pub modules: &'a heki_effect::resolver::ModuleLayout,
}

impl ProjectLayout<'_> {
    /// The kind of code of the project module `module` in the file `path`, under `config`, in
    /// the project `decls` declares.
    pub fn code_kind(
        &self,
        path: &Path,
        module: &str,
        config: &HekiConfig,
        decls: &ProjectDecls,
    ) -> CodeKind {
        let rel = project::rel_posix(path, self.root);
        heki_effect::code_kind::code_kind(&rel, module, self.modules, config, decls)
    }
}

/// Reads the text of a file by path.
pub type TextOf<'a> = dyn Fn(&Path) -> Option<String> + Sync + 'a;

/// `caller -> [(defining file, call site)]` (see [`CheckContext::sites_by_caller`]).
pub(crate) type SitesByCaller<'a> = FxHashMap<&'a FuncKey, Vec<(&'a Path, &'a CallSite)>>;

/// The call sites of every function `index` summarizes, with their file, keyed by caller, from
/// its defining file and in source order (the IR-free call graph the contract rules walk).
pub(crate) fn sites_by_caller(index: &ProjectIndex) -> SitesByCaller<'_> {
    by_caller(index, |file| &file.call_sites)
}

/// The reference sites of every summarized function by caller (`FileSummary::reference_sites`),
/// as [`sites_by_caller`] keeps the call sites.
fn reference_sites_by_caller(index: &ProjectIndex) -> SitesByCaller<'_> {
    by_caller(index, |file| &file.reference_sites)
}

/// The tables of the call sites and of the reference sites by caller that the checks of one
/// state of the index read ([`CheckExtras::sites`]): built once for them, not once per check.
pub struct SharedSites<'a> {
    calls: SitesByCaller<'a>,
    references: SitesByCaller<'a>,
}

impl<'a> SharedSites<'a> {
    /// The tables of `index`, when its checks under `config` and `selection` read them (`EFF201`
    /// searches the effect boundaries over them).
    pub fn of(
        index: &'a ProjectIndex,
        config: &HekiConfig,
        selection: &RuleSelection,
    ) -> Option<Self> {
        eff_rules::judges_effect_boundaries(config, selection).then(|| Self {
            calls: sites_by_caller(index),
            references: reference_sites_by_caller(index),
        })
    }
}

fn by_caller<'a>(
    index: &'a ProjectIndex,
    sites: impl Fn(&'a FileSummary) -> &'a [CallSite],
) -> SitesByCaller<'a> {
    let mut out = SitesByCaller::default();
    for (path, file) in &index.files {
        for site in sites(file) {
            if index.file_of(&site.caller) == Some(path.as_path()) {
                out.entry(&site.caller)
                    .or_default()
                    .push((path.as_path(), site));
            }
        }
    }
    for sites in out.values_mut() {
        sites.sort_by_key(|(_, s)| s.span);
    }
    out
}

/// The call sites of one module by caller qualname and span ([`CheckContext::sites_by_span`]):
/// a function's sites and the sites at one of its instructions are looked up, never scanned.
#[derive(Default)]
pub(crate) struct SitesBySpan<'a>(FxHashMap<&'a str, FxHashMap<Span, Vec<&'a CallSite>>>);

impl<'a> SitesBySpan<'a> {
    /// The call sites of the function `qualname`.
    pub(crate) fn of(&self, qualname: &str) -> FnSites<'_, 'a> {
        FnSites(self.0.get(qualname))
    }

    /// The call sites of `qualname` at `span`, in source order.
    pub(crate) fn at(&self, qualname: &str, span: Span) -> &[&'a CallSite] {
        self.of(qualname).at(span)
    }

    /// Every call site of the module.
    pub(crate) fn all(&self) -> impl Iterator<Item = &'a CallSite> + '_ {
        self.0
            .values()
            .flat_map(|by_span| by_span.values().flatten().copied())
    }
}

/// The call sites of one function by span ([`SitesBySpan::of`]).
#[derive(Clone, Copy)]
pub(crate) struct FnSites<'s, 'a>(Option<&'s FxHashMap<Span, Vec<&'a CallSite>>>);

impl<'s, 'a> FnSites<'s, 'a> {
    /// The sites at `span`, in source order.
    pub(crate) fn at(self, span: Span) -> &'s [&'a CallSite] {
        self.0
            .and_then(|by_span| by_span.get(&span))
            .map_or(&[], Vec::as_slice)
    }

    /// Every site of the function.
    pub(crate) fn all(self) -> impl Iterator<Item = &'a CallSite> + 's {
        self.0
            .into_iter()
            .flat_map(|by_span| by_span.values().flatten().copied())
    }
}

/// Shared state of one `heki check` run.
pub(crate) struct CheckContext<'a> {
    pub config: &'a HekiConfig,
    pub kb: &'a EffectiveEcosystemKb,
    pub soundness: &'a EffectiveSoundnessKb,
    pub index: &'a ProjectIndex,
    pub decls: &'a ProjectDecls,
    pub units: &'a [ModuleUnit<'a>],
    pub selection: &'a RuleSelection,
    unit_by_path: FxHashMap<&'a Path, usize>,
    texts: Option<&'a RunTexts<'a>>,
    /// [`CheckExtras::open_premises`].
    pub open_premises: bool,
    /// Why must-facts do not hold, shared by the rules that record open premises (built only
    /// when the run records them).
    pub must_explainer: Option<heki_effect::MustExplainer<'a>>,
    /// [`CheckExtras::layout`]; `None` in a context over the declarations alone, which runs no
    /// rule.
    layout: Option<ProjectLayout<'a>>,
    /// [`CheckExtras::runtime`].
    pub runtime: RuntimeProfile,
    /// [`CheckExtras::allowance_uses`].
    pub allowance_uses: Option<&'a AllowanceUses>,
    /// [`CheckExtras::project_shared`], or this check's own; `None` in a context over the
    /// declarations alone, which runs no rule.
    shared: Option<&'a ProjectShared>,
    /// [`CheckExtras::sites`].
    sites: Option<&'a SharedSites<'a>>,
    pub(crate) table_selections: selector::TableSelections,
    /// [`CheckExtras::covered`].
    covered: Option<&'a (dyn Fn(&str) -> bool + Sync)>,
}

/// Whether [`check_project`] runs the rule `code` on the file at the project-relative `rel_path`:
/// `selection` enables it there, and `MUT103` and `IMP107` also need the summary snapshot they
/// compare with (`snapshot`).
pub fn runs_on(selection: &RuleSelection, snapshot: bool, code: &str, rel_path: &str) -> bool {
    selection.is_enabled_for(code, rel_path) && (!SNAPSHOT_RULES.contains(&code) || snapshot)
}

/// The rules that compare with the summary snapshot: they run only when one is loaded.
pub const SNAPSHOT_RULES: [&str; 2] = ["MUT103", "IMP107"];

/// Whether `--fix` applies the fix of `d` without options, and the language server offers it as
/// the preferred quick fix: a `safe` + `unconditional` rule's, or a suppression report's.
pub fn fixes_unconditionally(d: &Diagnostic) -> bool {
    project::is_suppression_report(&d.rule_code)
        || find_rule(&d.rule_code).is_some_and(|m| m.auto_fix_default)
}

/// A rule over the whole project, which reports into the list it is given.
type ProjectRule = fn(&CheckContext<'_>, &mut Vec<Diagnostic>) -> Result<(), RuleConfigError>;

/// How a rule over the whole project runs in a check.
#[derive(Clone, Copy)]
enum ProjectRun {
    /// Over the checked files, in every check.
    PerCheck(ProjectRule),
    /// Over the index alone, reporting in every file it finds: the reports of one state of the
    /// index and the declarations are judged once, and the check of each file takes its own
    /// ([`ProjectShared`]). The rule reads no checked file.
    Shared(ProjectRule),
}

/// The reports of one rule judged over the whole index, by file in path order
/// ([`ProjectShared::reports_by_file`]).
pub type FileReports<'a> = Vec<(&'a Path, &'a [Diagnostic])>;

/// The reports of the [`ProjectRun::Shared`] rules (in the table's order) by file.
type SharedReports = Vec<Result<FxHashMap<PathBuf, Vec<Diagnostic>>, RuleConfigError>>;

/// What one state of the index and the declarations gives each check of it
/// ([`ProjectShared::of`]).
struct Judged {
    reports: SharedReports,
    /// `EFF117`'s view of the project while the rule is selected, with what building it read of
    /// the declarations in a kept state: each check counts those reads as its own, so it records
    /// what it would record had it built the view itself.
    guarded: Option<(GuardedView, Arc<DeclKeys>)>,
    /// What `MUT202` reads besides the function it checks, with what building it read of the
    /// declarations in a kept state, counted as each check's own as `guarded`'s.
    readonly: (
        Result<mut_rules::ReadOnlyReturns, RuleConfigError>,
        Arc<DeclKeys>,
    ),
}

/// What the checks of one state of the index and the declarations share: the reports of the
/// rules judged over the whole index ([`ProjectRun::Shared`]), the contracts parsed against the
/// project's classes and functions, `EFF117`'s view of the project ([`GuardedView`]), and the
/// tables the rules over the checked files would otherwise build from the whole index in every
/// check. A table whose building reads the declarations keeps those reads, and each check taking
/// it counts them as its own, so it records what it would record had it built the table. A
/// caller checking one file at a time (the LSP engine) keeps one and replaces it whenever an
/// edit changes either. What judging the reports and parsing the contracts read is the whole
/// index, which no check records: the keeper makes both apart from its checks ([`Self::judge`])
/// and, when it replaces them, checks again the files whose reports changed
/// ([`Self::files_changed_from`]), and every file when the parsed contracts differ or read an
/// entry two ways differently ([`Self::contracts_differ_from`]).
#[derive(Default)]
pub struct ProjectShared {
    kept: OnceLock<Judged>,
    /// Whether the contracts name an entry the project reads two ways: one answer for every
    /// check of this state, judged with it.
    ambiguity: unmatched::Ambiguity,
    /// The project classes every contract's class patterns are matched against.
    pub(crate) classes: OnceLock<Arc<mut_rules::ContractClasses>>,
    pub(crate) owner_rules: OnceLock<mut_rules::OwnerRules>,
    pub(crate) boundaries: OnceLock<eff_rules::ParsedBoundaries>,
    pub(crate) import_targets: OnceLock<imp_rules::KeptTargets>,
    /// `MUT201`'s project functions by fully qualified name (read from the index alone).
    pub(crate) function_keys: OnceLock<FxHashMap<String, FuncKey>>,
    /// The functions `MUT201`'s reports can name as allowed writers.
    pub(crate) write_examples: OnceLock<mut_rules::KeptWriteExamples>,
    /// The attributes that may hold one container at once, which the contracts' targets of
    /// writes are matched through (read while judging the whole index).
    pub(crate) shared_holders: OnceLock<mut_rules::SharedHolders>,
    /// `IMP101`'s groups of modules importing each other.
    pub(crate) cycle_groups: OnceLock<imp_rules::ClosedCycles>,
    /// The names any module of the project may put a module under (read from the index alone).
    pub(crate) placed_anywhere: OnceLock<std::collections::BTreeSet<heki_effect::imports::Named>>,
}

impl ProjectShared {
    /// Judge the rules over the whole index of this state now, outside any check, unless it
    /// was judged or restored: whether it judged. The related places of the reports in the
    /// files of `units` take their lines from their text there, the others from the files'
    /// text.
    pub fn judge(
        &self,
        units: &[ModuleUnit<'_>],
        config: &HekiConfig,
        kb: &EffectiveEcosystemKb,
        index: &ProjectIndex,
        selection: &RuleSelection,
        extras: &CheckExtras<'_>,
    ) -> bool {
        let judging = self.kept.get().is_none();
        let decls = extras
            .decls
            .expect("the engine judges with its declarations");
        self.of(
            &check_context(units, config, kb, index, selection, extras, (decls, self)),
            extras,
            true,
        );
        judging
    }

    /// The files whose reports from the rules over the whole index differ between `before` and
    /// this state (none when either was never judged: no check took its reports).
    pub fn files_changed_from(&self, before: &Self) -> Vec<PathBuf> {
        let mut changed: std::collections::BTreeSet<&PathBuf> = Default::default();
        for (now, then) in self.report_lists().zip(before.report_lists()) {
            let differs = |path: &&PathBuf| now.get(*path) != then.get(*path);
            changed.extend(now.keys().chain(then.keys()).filter(differs));
        }
        changed.into_iter().cloned().collect()
    }

    /// Whether the contracts parsed in `before` and in this state differ, or whether they name
    /// an entry the project reads two ways (not when either was never parsed or judged: no check
    /// took them).
    pub fn contracts_differ_from(&self, before: &Self) -> bool {
        differ(&self.owner_rules, &before.owner_rules)
            || differ(&self.boundaries, &before.boundaries)
            || self.ambiguity.differs_from(&before.ambiguity)
    }

    /// The attribute names whose holders of shared containers ([`mut_rules::SharedHolders`])
    /// differ between `before` and this state (none when either was never built). A check
    /// judging the writes an effect boundary forbids reads them at the changes in place of those
    /// attributes.
    pub fn shared_holders_moved_from(&self, before: &Self) -> std::collections::BTreeSet<String> {
        (self.shared_holders.get().zip(before.shared_holders.get()))
            .map(|(now, then)| now.attrs_moved_from(then))
            .unwrap_or_default()
    }

    /// Whether the targets of the project's imports resolved in `before` and in this state
    /// differ (not when either was never resolved: no rule over the import graph ran).
    pub fn import_targets_differ_from(&self, before: &Self) -> bool {
        matches!(
            (self.import_targets.get(), before.import_targets.get()),
            (Some((now, _)), Some((then, _))) if now != then
        )
    }

    /// The reports of the rules judged over the whole index, by rule in the table's order and
    /// by file in path order, positioned in no file's lines. None when not judged or when a
    /// rule's configuration is invalid.
    pub fn reports_by_file(&self) -> Option<Vec<FileReports<'_>>> {
        let judged = self.kept.get()?;
        let lists = judged.reports.iter().map(|reports| {
            let by_file = reports.as_ref().ok()?;
            let mut files: Vec<(&Path, &[Diagnostic])> = (by_file.iter())
                .map(|(path, d)| (path.as_path(), d.as_slice()))
                .collect();
            files.sort_unstable_by_key(|(path, _)| *path);
            Some(files)
        });
        lists.collect()
    }

    /// `EFF117`'s view of the project in this state, when judged with the rule selected.
    pub fn guarded_view(&self) -> Option<&GuardedView> {
        let (view, _) = self.kept.get()?.guarded.as_ref()?;
        Some(view)
    }

    /// The reports of each shared rule by file, when judged.
    fn report_lists(&self) -> impl Iterator<Item = &FxHashMap<PathBuf, Vec<Diagnostic>>> {
        (self.kept.get().into_iter())
            .flat_map(|judged| &judged.reports)
            .flatten()
    }

    /// The state a kept judgment of the index of `extras` left, restored: the reports of the
    /// rules judged over the whole index are `reports` (in the table's order, as
    /// [`Self::reports_by_file`] gave them, placed by [`by_file`]), and the parsed contracts
    /// and the tables every check reads are made again over the index, as a judgment makes
    /// them. None when `reports` has not one list per such rule.
    pub fn restored(
        reports: Vec<FxHashMap<PathBuf, Vec<Diagnostic>>>,
        config: &HekiConfig,
        kb: &EffectiveEcosystemKb,
        index: &ProjectIndex,
        selection: &RuleSelection,
        extras: &CheckExtras<'_>,
    ) -> Option<Self> {
        let rules = PROJECT_RULES.iter();
        let shared_rules = rules.filter(|r| matches!(r, ProjectRun::Shared(_))).count();
        if reports.len() != shared_rules {
            return None;
        }
        let decls = extras
            .decls
            .expect("the engine judges with its declarations");
        let restored = Self::default();
        let cx = check_context(
            &[],
            config,
            kb,
            index,
            selection,
            extras,
            (decls, &restored),
        );
        let reports = reports.into_iter().map(Ok).collect();
        restored.of_given(&cx, extras, true, Some(reports));
        drop(cx);
        Some(restored)
    }

    /// Judge this state for the project of `extras` ([`GuardedView::of`]), once. `kept`: a caller
    /// keeps the state for checks that record what they read (the LSP engine's), so what
    /// building the view and `MUT202`'s table reads is recorded for them.
    fn of(&self, cx: &CheckContext<'_>, extras: &CheckExtras<'_>, kept: bool) -> &Judged {
        self.of_given(cx, extras, kept, None)
    }

    /// This state moved to the new places of the file at `path`, whose facts are the ones of
    /// the index of this state but for where they are in its text (`relocation`): its reports
    /// with their places in the file moved, the parsed contracts and the tables every check
    /// reads made again over `index`, as [`Self::restored`] makes them. None when it was not
    /// judged, a rule's configuration is invalid, or a report holds an offset of the file that
    /// `relocation` does not.
    #[allow(clippy::too_many_arguments)] // `Self::restored`'s, and what moves.
    pub fn relocate(
        &self,
        path: &Path,
        relocation: &Relocation,
        config: &HekiConfig,
        kb: &EffectiveEcosystemKb,
        index: &ProjectIndex,
        selection: &RuleSelection,
        extras: &CheckExtras<'_>,
    ) -> Option<Self> {
        let to = |span| relocation.span(span);
        let moved = |reports: &Result<FxHashMap<PathBuf, Vec<Diagnostic>>, RuleConfigError>| {
            let mut by_file = reports.as_ref().ok()?.clone();
            for d in by_file.values_mut().flatten() {
                d.relocate(path, &to)?;
            }
            Some(by_file)
        };
        let reports = (self.kept.get()?.reports.iter())
            .map(moved)
            .collect::<Option<_>>()?;
        Self::restored(reports, config, kb, index, selection, extras)
    }

    /// [`Self::of`], with the reports of the rules over the whole index taken from `given`
    /// instead of judged when given.
    fn of_given(
        &self,
        cx: &CheckContext<'_>,
        extras: &CheckExtras<'_>,
        kept: bool,
        given: Option<SharedReports>,
    ) -> &Judged {
        self.kept.get_or_init(|| {
            // Whether the contracts name an entry the project reads two ways is judged with the
            // state, apart from the checks: they take the answer without recording what judging
            // it read, and an error fails each of them.
            let _ = self.ambiguity.answer(cx);
            // What the judgments mark of the allowances is theirs, on every thread they run on
            // ([`par`]). A state judged again marks anew: the marks of the judgment it replaces
            // are forgotten. Given reports are those of a judgment, whose marks stand.
            if let Some(uses) = cx.allowance_uses
                && given.is_none()
            {
                uses.forget(&allowance_uses::Judgment::Shared);
            }
            let _shared = Judging::shared();
            let (owners, boundaries, imports) = (
                || mut_rules::prepare_owner_rules(cx),
                || eff_rules::prepare_boundaries(cx),
                || imp_rules::prepare_import_targets(cx, extras.snapshot, kept),
            );
            let judge = |run: &ProjectRun| match run {
                ProjectRun::Shared(rule) => {
                    let mut d = Vec::new();
                    Some(rule(cx, &mut d).map(|()| by_file(d)))
                }
                ProjectRun::PerCheck(_) => None,
            };
            // The contracts are parsed first, so no check parses them. The engine judges before
            // its file checks, so no recording (one log of reads) is running here.
            par::pair(owners, || par::pair(boundaries, imports));
            let guarded = cx.selection.is_enabled("EFF117").then(|| {
                recorded(cx.decls, kept, || {
                    GuardedView::of(
                        cx.index,
                        cx.decls,
                        extras.layout.root,
                        &cx.config.test_files,
                    )
                })
            });
            let readonly = recorded(cx.decls, kept, || mut_rules::ReadOnlyReturns::new(cx));
            // The holders of shared containers are read from the whole index, which no check
            // records: built here, so that a keeper can compare them across states
            // ([`Self::shared_holders_moved_from`]).
            if cx.selection.is_enabled("EFF201") {
                mut_rules::shared_holders(cx);
            }
            let reports = match given {
                Some(reports) => reports,
                None => par::each(PROJECT_RULES, judge)
                    .into_iter()
                    .flatten()
                    .collect(),
            };
            Judged {
                reports,
                guarded,
                readonly,
            }
        })
    }
}

/// Whether the values kept for two states differ (not when either was never computed: no check
/// took it).
fn differ<T: PartialEq>(now: &OnceLock<T>, then: &OnceLock<T>) -> bool {
    matches!((now.get(), then.get()), (Some(now), Some(then)) if now != then)
}

/// What `build` makes of one state of the index and the declarations, with what it read of
/// `decls` when the state is `kept` ([`ProjectShared`]): each check taking it replays those reads
/// as its own.
fn recorded<T>(decls: &ProjectDecls, kept: bool, build: impl FnOnce() -> T) -> (T, Arc<DeclKeys>) {
    let (built, reads) = if kept {
        decls.record(build)
    } else {
        (build(), DeclKeys::default())
    };
    (built, Arc::new(reads))
}

/// The reports of a shared rule by file. The check of a file places those it takes
/// ([`check_project`] renders them), whichever files were checked when they were judged.
fn by_file(reports: Vec<Diagnostic>) -> FxHashMap<PathBuf, Vec<Diagnostic>> {
    let mut out: FxHashMap<PathBuf, Vec<Diagnostic>> = FxHashMap::default();
    for d in reports {
        out.entry(d.path.clone()).or_default().push(d);
    }
    out
}

/// The reports `shared` holds in the file of `unit`.
fn shared_reports_in(
    shared: &FxHashMap<PathBuf, Vec<Diagnostic>>,
    unit: &ModuleUnit<'_>,
) -> Vec<Diagnostic> {
    shared.get(&unit.input.path).cloned().unwrap_or_default()
}

/// The rules over the whole project, in the order their reports are joined. They only read the
/// check's shared state, so they run in parallel.
const PROJECT_RULES: &[ProjectRun] = &[
    ProjectRun::PerCheck(|cx, out| {
        mut_rules::mut101_mut111(cx, out);
        Ok(())
    }),
    ProjectRun::PerCheck(|cx, out| {
        mut_rules::mut107(cx, out);
        Ok(())
    }),
    ProjectRun::PerCheck(|cx, out| {
        mut_rules::mut113(cx, out);
        Ok(())
    }),
    ProjectRun::PerCheck(|cx, out| {
        mut_rules::readonly_rules(cx, out);
        Ok(())
    }),
    ProjectRun::PerCheck(|cx, out| {
        mut_rules::mut112(cx, out);
        Ok(())
    }),
    ProjectRun::PerCheck(|cx, out| {
        mut_rules::mut118(cx, out);
        Ok(())
    }),
    ProjectRun::PerCheck(mut_rules::mut208),
    ProjectRun::Shared(mut_rules::mut205),
    ProjectRun::Shared(mut_rules::mut209),
    ProjectRun::Shared(eff_rules::eff112),
    ProjectRun::Shared(mut_rules::mut201),
    ProjectRun::Shared(mut_rules::mut203),
    ProjectRun::Shared(mut_rules::mut204),
    ProjectRun::PerCheck(imp_rules::imp101),
    ProjectRun::PerCheck(|cx, out| {
        imp_rules::imp102(cx, out);
        Ok(())
    }),
    ProjectRun::PerCheck(|cx, out| {
        imp_rules::imp104(cx, out);
        Ok(())
    }),
    ProjectRun::PerCheck(|cx, out| {
        imp_rules::imp302(cx, out);
        Ok(())
    }),
    ProjectRun::PerCheck(imp_rules::imp201_imp202),
    ProjectRun::PerCheck(|cx, out| {
        eff_rules::eff101_105(cx, out);
        Ok(())
    }),
    ProjectRun::PerCheck(eff_rules::eff201),
];

/// The context of a check of `units`, over `decls` and with `shared` ([`ProjectShared`]).
fn check_context<'a>(
    units: &'a [ModuleUnit<'a>],
    config: &'a HekiConfig,
    kb: &'a EffectiveEcosystemKb,
    index: &'a ProjectIndex,
    selection: &'a RuleSelection,
    extras: &CheckExtras<'a>,
    (decls, shared): (&'a ProjectDecls, &'a ProjectShared),
) -> CheckContext<'a> {
    CheckContext {
        config,
        kb,
        soundness: extras.soundness_kb,
        index,
        decls,
        units,
        selection,
        unit_by_path: units
            .iter()
            .enumerate()
            .map(|(i, u)| (u.input.path.as_path(), i))
            .collect(),
        texts: extras.texts,
        open_premises: extras.open_premises,
        must_explainer: extras
            .open_premises
            .then(|| heki_effect::MustExplainer::new(index)),
        layout: Some(extras.layout),
        runtime: extras.runtime,
        allowance_uses: extras.allowance_uses,
        shared: Some(shared),
        sites: extras.sites,
        table_selections: Default::default(),
        covered: extras.covered,
    }
}

/// Run every enabled rule over an analyzed project.
/// Inline suppressions and baselines are applied by the caller (`heki check`).
pub fn check_project(
    units: &[ModuleUnit<'_>],
    config: &HekiConfig,
    kb: &EffectiveEcosystemKb,
    index: &ProjectIndex,
    selection: &RuleSelection,
    extras: &CheckExtras<'_>,
) -> Result<Vec<Diagnostic>, RuleConfigError> {
    let owned_decls;
    let decls = match extras.decls {
        Some(d) => d,
        None => {
            owned_decls = index.project_decls();
            &owned_decls
        }
    };
    let judged_here;
    let shared = match extras.project_shared {
        Some(kept) => kept,
        None => {
            judged_here = ProjectShared::default();
            &judged_here
        }
    };
    let cx = check_context(units, config, kb, index, selection, extras, (decls, shared));
    shared.ambiguity.answer(&cx)?;
    eff_rules::lambda_parameter_classes(&cx)?;
    // A file checked again marks anew: the marks of its check before are forgotten.
    if let Some(uses) = extras.allowance_uses {
        for u in units {
            uses.forget(&allowance_uses::Judgment::File(u.input.path.clone()));
        }
    }
    let judged = shared.of(&cx, extras, extras.project_shared.is_some());
    // Each rule reports into a list of its own, and the lists are joined in the table's order:
    // the reports, and the configuration error returned, are those of the rules run one after
    // another. A rule over the checked files reports in them only.
    let report = |run: &ProjectRun| match run {
        ProjectRun::PerCheck(rule) => {
            // A rule over the checked files marks for the file it judges ([`Judging::file`]).
            let _none = Judging::none();
            let mut d = Vec::new();
            Some(rule(&cx, &mut d).map(|()| {
                d.retain(|d| cx.unit(&d.path).is_some());
                d
            }))
        }
        ProjectRun::Shared(_) => None,
    };
    // A recording (the language server's check of a file) keeps the declarations' reads in one
    // log, which a lookup swaps for its own while it computes an answer to keep with its reads:
    // rules running at once would take each other's reads, so they run one after another.
    let reported: Vec<Option<Result<Vec<Diagnostic>, RuleConfigError>>> = if decls.recording() {
        PROJECT_RULES.iter().map(&report).collect()
    } else {
        par::each(PROJECT_RULES, report)
    };
    let mut out = Vec::new();
    let mut shared_lists = judged.reports.iter();
    for d in reported {
        match d {
            Some(d) => out.extend(d?),
            None => {
                let by_file = shared_lists.next().expect("a list per shared rule");
                let by_file = by_file.as_ref().map_err(Clone::clone)?;
                out.extend(units.iter().flat_map(|u| shared_reports_in(by_file, u)));
            }
        }
    }
    if let Some(snap) = extras.snapshot {
        snapshot::mut103(&cx, snap, &mut out);
        snapshot::imp107(&cx, &snap.api, &mut out);
    }
    let (readonly, reads) = &judged.readonly;
    ReadLog::replay(cx.decls, Arc::clone(reads));
    let readonly = readonly.as_ref().map_err(Clone::clone)?;
    // Assumption A1(b) is project-wide: one module patching `builtins` taints them all.
    let opt_opts = heki_soundness::AnalysisOptions {
        project_patches_builtins: extras.project_patches_builtins.unwrap_or_else(|| {
            units
                .iter()
                .any(|u| project::runtime_patches_builtins(&u.input))
        }),
        disabled_obligations: Vec::new(),
    };
    let guarded = (judged.guarded.as_ref()).map(|(view, reads)| {
        ReadLog::replay(cx.decls, Arc::clone(reads));
        view
    });
    // The references handing project functions on, by function: one pass over the index per
    // check, read by `EFF119` per generator function.
    let hand_ons = (cx.selection.is_enabled("EFF119")).then(|| cx.index.hand_ons());
    // The entry points `EFF121` follows exceptions to: one pass over the index per check.
    let entries = (cx.selection.is_enabled("EFF121")).then(|| eff_rules::Entries::of(&cx));
    let check_unit = |u: &ModuleUnit<'_>| {
        let u = &UnitRun::new(u);
        let mut d = Vec::new();
        if let Some(view) = guarded {
            eff_rules::eff117(&cx, view, u, &mut d);
        }
        eff_rules::eff118(&cx, u, &mut d);
        data_rules::data104(&cx, u, &mut d);
        if let Some(hand_ons) = &hand_ons {
            eff_rules::eff119(&cx, hand_ons, u, &mut d);
        }
        imp_rules::imp105_imp106(&cx, u, &mut d);
        if let Some(entries) = &entries {
            eff_rules::eff121(&cx, entries, u, &mut d);
        }
        mut_rules::mut106(&cx, u, &mut d);
        mut_rules::mut202(&cx, u, readonly, &mut d);
        mut_rules::mut119(&cx, u, &mut d);
        mut_rules::mut121(&cx, u, &mut d);
        eff_rules::eff102_103(&cx, u, &mut d);
        eff_rules::eff106(&cx, u, &mut d);
        eff_rules::eff107(&cx, u, &mut d);
        eff_rules::eff109(&cx, u, &mut d);
        eff_rules::eff110(&cx, u, &mut d);
        eff_rules::eff114(&cx, u, &mut d);
        eff_rules::eff115(&cx, u, &mut d);
        eff_rules::eff116(&cx, u, &mut d);
        eff_rules::eff124(&cx, u, &mut d);
        eff_rules::eff125(&cx, u, &mut d);
        data_rules::data101(&cx, u, &mut d);
        data_rules::data102_103(&cx, u, &mut d);
        data_rules::data105(&cx, u, &mut d);
        opt_rules::opt(&cx, u, &opt_opts, &mut d);
        opt_rules::opt112(&cx, u, &mut d);
        opt_rules::opt113(&cx, u, &mut d);
        d
    };
    // A recording keeps its reads on its own thread (`ProjectDecls::record`): the units it
    // checks run there, one after another.
    let per_unit = allowance_uses::per_unit(units, cx.decls.recording(), check_unit);
    out.extend(per_unit.into_iter().flatten());
    // The rules name places: their lines, columns, and source text are rendered from the texts
    // of this check, as it shows them.
    let sources = cx.sources();
    for d in &mut out {
        d.render(&sources);
    }
    cap_environment_reports(&cx, &mut out);
    heki_diagnostics::sort_diagnostics(&mut out);
    gates::fold_reports(&mut out);
    gates::take_twin_reports(&mut out);
    if let Some(tests) = cx.relax_slowdown_tests() {
        out.retain(|d| !slowdown_in_test_code(&cx, d, tests));
    }
    gates::add_contract_facts(config, selection, &mut out);
    Ok(out)
}

/// The last step of the tier of every exact claim ([`premises::tier`]), taken once every rule of
/// the check has reported: a report made in a function whose analysis rests on declarations of
/// the Python environment (`EffectSummary::environment_types`, which propagation also sets on
/// every function calling such a function) is heuristic, with "Every implementation" open as
/// [`premises::UNLOCKED_LIBRARY_TYPE`]. Nothing pins those declarations, so what a rule
/// established there may not hold where the environment holds another release of the package.
/// `--fix` applies a rewrite without options only on an exact report, so such a report offers
/// none ([`opt_rules::withdraw_default_fix`]).
fn cap_environment_reports(cx: &CheckContext<'_>, reports: &mut [Diagnostic]) {
    let unlocked = &premises::UNLOCKED_LIBRARY_TYPE;
    for d in reports {
        if premises::of_rule(&d.rule_code).is_empty() || !rests_on_the_environment(cx.index, d) {
            continue;
        }
        d.certainty = Certainty::Heuristic;
        let recorded = d.open_records.iter().any(|r| {
            matches!(r, heki_diagnostics::OpenRecord::Premise(p)
                if p.premise == unlocked.premise.name && p.cause == unlocked.id)
        });
        if cx.open_premises && !recorded {
            d.open_records.push(unlocked.open_at(None, None).into());
        }
        if fixes_unconditionally(d) {
            opt_rules::withdraw_default_fix(d);
        }
    }
}

/// Whether the function `d` is reported in rests on declarations of the Python environment.
fn rests_on_the_environment(index: &ProjectIndex, d: &Diagnostic) -> bool {
    index.files.get(&d.path).is_some_and(|file| {
        let key = FuncKey {
            module: file.module_name.clone(),
            qualname: d.qualname.clone(),
        };
        index.summary(&key).is_some_and(|s| s.environment_types)
    })
}

/// Whether `d` reports slower code in test code, which `relax-slowdown-in-tests` leaves out.
fn slowdown_in_test_code(
    cx: &CheckContext<'_>,
    d: &Diagnostic,
    tests: &heki_env::TestFiles,
) -> bool {
    find_rule(&d.rule_code).is_some_and(|r| r.consequence == Consequence::Slowdown)
        && cx
            .unit(&d.path)
            .is_some_and(|u| heki_effect::code_kind::is_test_module(&u.input.rel_path, tests))
}

/// The matchers of the contracts of `config`, for the roles functions have in them and in the
/// ecosystem catalog (`heki inspect`), compiled as the rules compile them.
pub fn contract_roles<'a>(
    config: &'a HekiConfig,
    kb: &'a EffectiveEcosystemKb,
    soundness_kb: &'a EffectiveSoundnessKb,
    index: &'a ProjectIndex,
    decls: &'a ProjectDecls,
    selection: &'a RuleSelection,
) -> Result<ContractRoles<'a>, RuleConfigError> {
    let cx = CheckContext::of_declarations(config, kb, soundness_kb, index, decls, selection);
    ContractRoles::new(&cx)
}

/// The entries of the contracts of `env`'s configuration, and the scopes of its inline-suppression
/// allow tables, that match nothing in the files of `index` (`heki check`, `heki recommend`), whose
/// declarations are `decls`
/// ([`project::Indexed::decls`]).
pub fn unmatched_entries(
    env: &project::ProjectEnv,
    index: &ProjectIndex,
    decls: &ProjectDecls,
    selection: &RuleSelection,
) -> Result<Vec<unmatched::UnmatchedEntry>, RuleConfigError> {
    let (config, kb, soundness) = (&env.cfg, &env.kb, &env.soundness_kb);
    let cx = CheckContext::of_declarations(config, kb, soundness, index, decls, selection);
    let mut found = unmatched::unmatched_entries(&cx)?;
    let config_file = env.config_file.as_deref();
    unmatched::place_inline_scopes(&mut found, &env.root, config_file, &config.lint);
    Ok(found)
}

/// Whether a run reports the contract entries that match nothing
/// (`lint.unmatched-contract-entries`): always when the key is set, and by default in a run over
/// the whole project only (`whole_project`), since an entry naming code in a file the paths leave
/// out would look unmatched. `heki check` and the language server decide with this.
pub fn judges_unmatched(cfg: &heki_env::HekiConfig, whole_project: bool) -> bool {
    let configured = cfg.lint.unmatched_contract_entries;
    let reported = configured.unwrap_or_default() != heki_env::UnmatchedEntries::Ignore;
    reported && (configured.is_some() || whole_project)
}

/// The warning for a group no contract uses, as `heki check` and the language server say it.
pub fn unused_group_message(group: &heki_env::UnusedGroup) -> String {
    format!(
        "the group `{}` ({}:{}) is used by no contract",
        group.name, group.file, group.line
    )
}

/// The `import-boundaries` contracts of `env`'s configuration whose walks leave importers of the
/// files of `index` unjudged, with `decls` their declarations ([`UnjudgedImporters`]).
pub fn unjudged_importers(
    env: &project::ProjectEnv,
    index: &ProjectIndex,
    decls: &ProjectDecls,
    selection: &RuleSelection,
) -> Result<Vec<UnjudgedImporters>, RuleConfigError> {
    let (config, kb, soundness) = (&env.cfg, &env.kb, &env.soundness_kb);
    let cx = CheckContext::of_declarations(config, kb, soundness, index, decls, selection);
    imp_rules::unjudged_importers(&cx)
}

/// What the contracts of `env`'s configuration already declare (`heki recommend`), over
/// `index` with its declarations `decls`.
pub(crate) fn declared_contracts(
    env: &project::ProjectEnv,
    index: &ProjectIndex,
    decls: &ProjectDecls,
    selection: &RuleSelection,
) -> Result<contracts::Declared, RuleConfigError> {
    let (config, kb, soundness) = (&env.cfg, &env.kb, &env.soundness_kb);
    let cx = CheckContext::of_declarations(config, kb, soundness, index, decls, selection);
    contracts::Declared::of(&cx)
}

impl<'a> CheckContext<'a> {
    /// What the checks of this state of the index share ([`ProjectShared`]).
    pub(crate) fn shared_tables(&self) -> &'a ProjectShared {
        self.shared
            .expect("a context over the declarations alone runs no rule")
    }

    /// The project's test files when `relax-async-in-tests` (on by default) leaves test code alone.
    pub fn relax_tests(&self) -> Option<&'a heki_env::TestFiles> {
        (self.config.lint.relax_async_in_tests)
            .unwrap_or(flags::RELAX_ASYNC_IN_TESTS)
            .then_some(&self.config.test_files)
    }

    /// The project's test files when `relax-slowdown-in-tests` (on by default) leaves the rules
    /// that report slower code out of test code.
    fn relax_slowdown_tests(&self) -> Option<&'a heki_env::TestFiles> {
        (self.config.lint.relax_slowdown_in_tests)
            .unwrap_or(flags::RELAX_SLOWDOWN_IN_TESTS)
            .then_some(&self.config.test_files)
    }

    /// A context over the project's declarations and summaries, with no unit to check: what the
    /// rules' matchers compile from the configuration.
    fn of_declarations(
        config: &'a HekiConfig,
        kb: &'a EffectiveEcosystemKb,
        soundness: &'a EffectiveSoundnessKb,
        index: &'a ProjectIndex,
        decls: &'a ProjectDecls,
        selection: &'a RuleSelection,
    ) -> Self {
        Self {
            config,
            kb,
            soundness,
            index,
            decls,
            units: &[],
            selection,
            unit_by_path: FxHashMap::default(),
            texts: None,
            open_premises: false,
            must_explainer: None,
            layout: None,
            // No rule runs over the declarations alone.
            runtime: config.runtime_profile(),
            allowance_uses: None,
            shared: None,
            sites: None,
            table_selections: Default::default(),
            covered: None,
        }
    }

    /// The unit's module constants without the displays another project module may change
    /// (`ProjectDecls::changed_elsewhere`): the constants the Advisory rules take as fixed.
    /// What its comprehension functions return goes with them, as it may rest on one.
    pub fn fixed_constants<'u>(&self, unit: &'u ModuleUnit<'_>) -> Cow<'u, ModuleConstants> {
        let own = &unit.input.ir.constants;
        let changed: Vec<&String> = own
            .displays
            .iter()
            .filter(|(n, d)| {
                let fqn = format!("{}.{n}", unit.input.module_name);
                (self.decls).changed_elsewhere(&fqn, d, Asker::of(unit.input.test_module))
            })
            .map(|(n, _)| n)
            .collect();
        if changed.is_empty() {
            return Cow::Borrowed(own);
        }
        let mut fixed = own.clone();
        for n in changed {
            fixed.displays.remove(n);
        }
        fixed.comprehensions.clear();
        Cow::Owned(fixed)
    }

    /// Whether the run covers the file at the project-relative path `rel`, one that exists or
    /// not ([`CheckExtras::covered`]).
    pub fn covers(&self, rel: &str) -> bool {
        self.covered.is_none_or(|covered| covered(rel))
    }

    /// The kind of code of the project module `module`, defined in the file `path`.
    pub fn code_kind(&self, path: &Path, module: &str) -> CodeKind {
        let layout = self
            .layout
            .expect("the rules run with the project's layout");
        match self.unit(path) {
            Some(unit) => heki_effect::code_kind::code_kind(
                &unit.input.rel_path,
                module,
                layout.modules,
                self.config,
                self.decls,
            ),
            None => layout.code_kind(path, module, self.config, self.decls),
        }
    }

    /// The project-relative POSIX path of the file `path`.
    pub fn rel_path(&self, path: &Path) -> String {
        let layout = self
            .layout
            .expect("the rules run with the project's layout");
        match self.unit(path) {
            Some(unit) => unit.input.rel_path.clone(),
            None => project::rel_posix(path, layout.root),
        }
    }

    pub fn unit(&self, path: &Path) -> Option<&'a ModuleUnit<'a>> {
        self.unit_by_path.get(path).map(|&i| &self.units[i])
    }

    /// Whether `code` runs on `unit` (selection + `per-file-ignores`).
    pub fn enabled(&self, code: &str, unit: &ModuleUnit<'_>) -> bool {
        self.selection.is_enabled_for(code, &unit.input.rel_path)
    }

    /// `FuncKey` of an IR function of `unit`.
    pub fn key(unit: &ModuleUnit<'_>, f: &IrFunction) -> FuncKey {
        FuncKey {
            module: unit.input.module_name.clone(),
            qualname: heki_effect::func_qualname(f).to_owned(),
        }
    }

    /// Call sites of `unit` by caller qualname and span.
    pub(crate) fn sites_by_span(&self, unit: &ModuleUnit<'_>) -> SitesBySpan<'a> {
        let mut out = SitesBySpan::default();
        let file = self.index.files.get(&unit.input.path);
        for site in file.into_iter().flat_map(|f| &f.call_sites) {
            out.0
                .entry(site.caller.qualname.as_str())
                .or_default()
                .entry(site.span)
                .or_default()
                .push(site);
        }
        out
    }

    /// What `func` accesses outside the project that a contract names, in its own body and in
    /// the class bodies it runs ([`heki_effect::FileSummary::external_accesses`]), with the
    /// file defining it.
    pub(crate) fn external_accesses<'f>(
        &self,
        func: &'f FuncKey,
    ) -> impl Iterator<Item = (&'a Path, &'a heki_effect::ExternalAccess)> + use<'a, 'f> {
        let index = self.index;
        index.file_of(func).into_iter().flat_map(move |path| {
            let own = index.files[path].external_accesses.get(func);
            own.into_iter().flatten().map(move |a| (path, a))
        })
    }

    /// The keys a list of code judges the project's code under: every summarized function and
    /// module body, and every class whose `class` statement a module body runs, which owns the
    /// code of its body ([`heki_effect::ProjectIndex::owner_at`]). A selector table of functions
    /// is judged against them, so it selects a class body where a pattern naming the class's
    /// module does.
    pub(crate) fn code_keys(&self) -> Vec<&'a FuncKey> {
        (self.index.files.values())
            .flat_map(|f| {
                (f.local_functions.keys()).chain(f.class_owners().iter().map(|c| &c.class))
            })
            .collect()
    }

    /// Every summarized function once, from its defining file, sorted by key.
    pub fn defined_functions(&self) -> Vec<(&'a FuncKey, &'a EffectSummary)> {
        let mut funcs: Vec<(&FuncKey, &EffectSummary)> = self
            .index
            .files
            .iter()
            .flat_map(|(path, f)| {
                f.functions
                    .iter()
                    .filter(move |(k, _)| self.index.file_of(k) == Some(path.as_path()))
                    .map(|(k, s)| (k, &**s))
            })
            .collect();
        funcs.sort_by(|a, b| a.0.cmp(b.0));
        funcs
    }

    /// The call sites of the index by caller ([`sites_by_caller`]): the table the checks of this
    /// state share ([`CheckExtras::sites`]), else one built for this check.
    pub fn sites_by_caller(&self) -> Cow<'a, SitesByCaller<'a>> {
        match self.sites {
            Some(shared) => Cow::Borrowed(&shared.calls),
            None => Cow::Owned(sites_by_caller(self.index)),
        }
    }

    /// The project functions some code hands on as values (a reference site of one that is no
    /// read only: an argument, a stored attribute, item, or global, a display a module binds to
    /// a name, a `return`; `FileSummary::reference_sites`): they have callers heki does not see.
    pub fn escaping_functions(&self) -> FxHashSet<FuncKey> {
        self.index
            .files
            .values()
            .flat_map(|file| &file.reference_sites)
            .filter(|site| !site.is_read)
            .flat_map(|site| site.project_callees())
            .map(|bc| bc.callee.clone())
            .collect()
    }

    /// The reference sites of every summarized function ([`reference_sites_by_caller`]), as
    /// [`Self::sites_by_caller`] keeps the call sites.
    pub fn reference_sites_by_caller(&self) -> Cow<'a, SitesByCaller<'a>> {
        match self.sites {
            Some(shared) => Cow::Borrowed(&shared.references),
            None => Cow::Owned(reference_sites_by_caller(self.index)),
        }
    }

    fn related(&self, chain: &[CallHop]) -> Vec<RelatedLocation> {
        chain.iter().map(|hop| self.hop_location(hop)).collect()
    }

    /// The related location of a call chain's hop: where its caller calls its callee.
    pub fn hop_location(&self, hop: &CallHop) -> RelatedLocation {
        self.related_at(
            &hop.path,
            hop.span,
            format!("`{}` calls `{}`", hop.caller.qualname, hop.callee),
        )
    }

    /// The texts the check renders its reports from: a checked file's, or the text the run
    /// reads of a file that is not checked.
    pub(crate) fn sources(&self) -> unit::CheckSources<'_, 'a> {
        unit::CheckSources {
            units: self.units,
            unit_by_path: &self.unit_by_path,
            texts: self.texts,
        }
    }

    /// The line where `span` of `path` starts, as a report's text names it.
    pub fn line(&self, path: &Path, span: Span) -> Piece {
        Piece::Line(Place::new(path, span))
    }

    /// The source text of `span` of `path` on one line, as a report's text or target quotes it.
    pub fn excerpt(&self, path: &Path, span: Span) -> KeyText {
        KeyText::one_line(Place::new(path, span))
    }

    /// A related location at `span` of `path`, placed when its report is rendered.
    pub fn related_at(&self, path: &Path, span: Span, message: impl Into<Text>) -> RelatedLocation {
        RelatedLocation {
            path: path.to_path_buf(),
            line: 0,
            column: 0,
            span,
            message: message.into(),
        }
    }

    /// Build a diagnostic (severity from `lint.severity`, else `RuleMeta::default_severity`);
    /// `None` when `code` does not run on `unit`. `message` is one sentence saying what
    /// happens; what to do about it goes into `help`, never into the message.
    #[allow(clippy::too_many_arguments)]
    pub fn emit<'o>(
        &self,
        out: &'o mut Vec<Diagnostic>,
        code: &'static str,
        unit: &ModuleUnit<'_>,
        span: Span,
        qualname: &str,
        target: impl Into<KeyText>,
        message: impl Into<Text>,
        help: Option<String>,
        chain: &[CallHop],
    ) -> Option<&'o mut Diagnostic> {
        let enabled = self.enabled(code, unit);
        let texts = (target.into(), message.into(), help.map(Text::from));
        self.report_at(
            out,
            code,
            &unit.input.path,
            enabled,
            span,
            qualname,
            texts,
            chain,
        )
    }

    /// [`Self::emit`] in the project file `path`, checked or not: a report in a file that is not
    /// checked is placed by the check of its file.
    #[allow(clippy::too_many_arguments)]
    pub fn emit_in<'o>(
        &self,
        out: &'o mut Vec<Diagnostic>,
        code: &'static str,
        path: &Path,
        span: Span,
        qualname: &str,
        target: impl Into<KeyText>,
        message: impl Into<Text>,
        help: Option<String>,
        chain: &[CallHop],
    ) -> Option<&'o mut Diagnostic> {
        let enabled = self.selection.is_enabled_for(code, &self.rel_path(path));
        let texts = (target.into(), message.into(), help.map(Text::from));
        self.report_at(out, code, path, enabled, span, qualname, texts, chain)
    }

    #[allow(clippy::too_many_arguments)]
    fn report_at<'o>(
        &self,
        out: &'o mut Vec<Diagnostic>,
        code: &'static str,
        path: &Path,
        enabled: bool,
        span: Span,
        qualname: &str,
        (target, message, help): (KeyText, Text, Option<Text>),
        chain: &[CallHop],
    ) -> Option<&'o mut Diagnostic> {
        if !enabled {
            return None;
        }
        let meta = find_rule(code).expect("emitted rules are registered");
        let severity = meta
            .configured_severity(self.config)
            .unwrap_or(meta.default_severity());
        out.push(Diagnostic {
            path: path.to_path_buf(),
            // Placed when the check renders its reports.
            line: 0,
            column: 0,
            span,
            qualname: qualname.to_owned(),
            rule_code: meta.code.to_owned(),
            rule_slug: meta.slug.to_owned(),
            target,
            severity,
            certainty: meta.certainty,
            consequence: Some(meta.consequence),
            message,
            help,
            evidence: None,
            blocker: None,
            related: self.related(chain),
            contract_locations: Vec::new(),
            fix: None,
            sites: 1,
            unresolved_sites: Vec::new(),
            fold_key: None,
            open_records: Vec::new(),
            contracts: Vec::new(),
            contract_entries: Vec::new(),
            allowed_examples: Vec::new(),
            group: reports_groups(meta.code),
            key_target: None,
            key_module: None,
            reached: Vec::new(),
            key_qualname: None,
            folded: Vec::new(),
            fails_run_by_config: false,
            baseline_never: false,
            finding: None,
            claim_sinks: Vec::new(),
            takes_report_of: Vec::new(),
        });
        out.last_mut()
    }
}

/// The characters that start glob syntax (`*`, `?`, `[...]`, `{a,b}`).
pub(crate) const GLOB_SYNTAX: [char; 4] = ['*', '?', '[', '{'];

/// Whether a configured name uses glob syntax rather than naming one thing literally.
pub(crate) fn has_glob_syntax(text: &str) -> bool {
    text.contains(GLOB_SYNTAX)
}

/// The characters glob syntax gives a meaning: a name part holding one is compiled as a glob.
const GLOB_CHARACTERS: [char; 7] = ['*', '?', '[', ']', '{', '}', '\\'];

/// Whether the module part of a [`DottedPattern`] can name the module `module` literally: a `:`
/// would end the part, and a character glob syntax gives a meaning would make the pattern match
/// other modules (`notes[1]` matches `notes1`) or fail to parse. A file name gives a module
/// such characters (`[id].py`, `release:notes.py`).
pub(crate) fn names_module_literally(module: &str) -> bool {
    !module.contains(':') && !module.contains(GLOB_CHARACTERS)
}

/// One part of a [`DottedPattern`]: a literal name or a glob.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct NamePart {
    text: String,
    /// `None` for a literal name, compared as a string.
    glob: Option<AnyGlob>,
}

impl NamePart {
    /// A bad glob is reported with the configured `pattern` the part belongs to.
    fn new(text: &str, pattern: &str, context: &'static str) -> Result<Self, RuleConfigError> {
        // Building a matcher compiles a regex: a plain name is compared as a string, and only text
        // with a character the glob syntax gives a meaning is compiled (and so validated).
        if !text.contains(GLOB_CHARACTERS) {
            return Ok(Self {
                text: text.to_owned(),
                glob: None,
            });
        }
        // `pkg.*` names `pkg` itself too, as `pkg{,.*}` would.
        let compiled = match text.strip_suffix(".*") {
            Some(stem) if !stem.is_empty() => Cow::Owned(format!("{stem}{{,.*}}")),
            _ => Cow::Borrowed(text),
        };
        let glob = AnyGlob::new(&compiled).map_err(|cause| RuleConfigError::Glob {
            pattern: pattern.to_owned(),
            context,
            cause,
        })?;
        Ok(Self {
            text: text.to_owned(),
            glob: has_glob_syntax(text).then_some(glob),
        })
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    /// The glob of a part with glob syntax (`None`: a literal name, [`Self::text`]).
    pub fn glob(&self) -> Option<&AnyGlob> {
        self.glob.as_ref()
    }

    pub fn is_match(&self, name: &str) -> bool {
        self.glob
            .as_ref()
            .map_or(name == self.text, |glob| glob.is_match(name))
    }

    /// The last dotted name of every name the part matches as a whole or as a suffix, when the
    /// text ends in a literal name (`Model` of `pkg.*.Model`): a name it matches ends with
    /// that name after a dot, or is it. `None` when the last name holds a glob, or when a
    /// bracket, an alternative, or an escape could hide a dot.
    pub fn literal_last(&self) -> Option<&str> {
        if self.text.contains(['[', '{', '\\']) {
            return None;
        }
        let last = self.text.rsplit('.').next().unwrap_or(&self.text);
        (!last.contains(['*', '?'])).then_some(last)
    }

    /// The literal stem of a text `<stem>.*`, which matches the stem and every dotted name
    /// starting with it; `None` for any other text.
    pub fn literal_stem(&self) -> Option<&str> {
        (self.text.strip_suffix(".*"))
            .filter(|stem| !stem.is_empty() && !stem.contains(GLOB_CHARACTERS))
    }

    /// Whether the part names `module.qualname`, a project definition's fqn, as Python reads a
    /// dotted name: the whole name, anchored at its top-level module, or a dotted suffix of its
    /// qualname (`Model.fields`), never one starting inside the module's name (`pkg.run` does
    /// not name `vendor.pkg.run`). A literal name is compared with the two parts, and only a
    /// glob reads them joined.
    fn matches_suffix_of(&self, module: &str, qualname: &str) -> bool {
        let Some(glob) = &self.glob else {
            let text = self.text.as_str();
            return match qualname.strip_suffix(text) {
                Some(head) => head.is_empty() || head.ends_with('.'),
                None => (text.strip_suffix(qualname))
                    .and_then(|rest| rest.strip_suffix('.'))
                    .is_some_and(|rest| module == rest),
            };
        };
        glob.is_match(&format!("{module}.{qualname}"))
            || glob.is_match(qualname)
            || (qualname.match_indices('.')).any(|(i, _)| glob.is_match(&qualname[i + 1..]))
    }

    /// Whether the part names `name` or one of its dot-separated suffixes.
    fn matches_suffix(&self, name: &str) -> bool {
        let Some(glob) = &self.glob else {
            return name == self.text
                || name
                    .strip_suffix(self.text.as_str())
                    .is_some_and(|head| head.ends_with('.'));
        };
        glob.is_match(name)
            || name
                .match_indices('.')
                .any(|(i, _)| glob.is_match(&name[i + 1..]))
    }
}

/// Dotted-name pattern: a glob (`pkg.*.Model`, `*Store.*`, `Mode?.fields`) that matches the name
/// or one of its dot-separated suffixes (`Model.fields` matches `pkg.model.Model.fields`). A
/// pattern with a module part (`pkg:*`, `pkg.model:Model`) names definitions of the project
/// modules it names: the module part is compared with the whole module name and the qualname
/// part with the whole qualname, so `pkg:*` leaves out the submodules of `pkg`, which a suffix or
/// a glob spanning dots would take in.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct DottedPattern {
    module: Option<NamePart>,
    /// The qualname part, or the whole text of a pattern without a module part.
    name: NamePart,
}

impl DottedPattern {
    pub fn new(text: &str, context: &'static str) -> Result<Self, RuleConfigError> {
        let (module, name) = match text.split_once(':') {
            None => (None, text),
            Some((module, qualname)) => {
                if module.is_empty() || qualname.is_empty() || qualname.contains(':') {
                    return Err(RuleConfigError::ModulePattern {
                        pattern: text.to_owned(),
                        context,
                    });
                }
                (Some(NamePart::new(module, text, context)?), qualname)
            }
        };
        Ok(Self {
            module,
            name: NamePart::new(name, text, context)?,
        })
    }

    /// The module part (`None`: a pattern without one).
    pub fn module(&self) -> Option<&NamePart> {
        self.module.as_ref()
    }

    /// The qualname part, or the whole text of a pattern without a module part.
    pub fn name(&self) -> &NamePart {
        &self.name
    }

    /// Whether the pattern names `name`, which heki knows only as a whole (an attribute, an
    /// external symbol), or one of its dotted suffixes. A pattern with a module part names
    /// project definitions only.
    pub fn matches(&self, name: &str) -> bool {
        self.module.is_none() && self.name.matches_suffix(name)
    }

    /// Whether the pattern names all of `name`, a symbol or attribute outside the project known
    /// by its full dotted name (`os.getenv`, `sys.platform`), never one of its suffixes. A
    /// pattern with a module part names project definitions only.
    pub fn matches_whole(&self, name: &str) -> bool {
        self.module.is_none() && self.name.is_match(name)
    }

    /// Whether the pattern names a project function or class (`fqn` is `module.qualname`), or an
    /// external symbol (`fqn` and `qualname` both the symbol). Without a module part, the
    /// dotted suffixes of `fqn` include the qualname.
    ///
    /// A class member is named either way it is spelled ([`def_spellings`]): as written in its
    /// class (`Parser.__run`) or as the class holds it (`Parser._Parser__run`).
    pub fn matches_def(&self, fqn: &str, qualname: &str) -> bool {
        self.names_def(fqn, qualname, false)
    }

    /// [`Self::matches_def`], with a name without a module part read as a full name when `whole`
    /// is set. A project definition is named by its whole name or a suffix of its qualname
    /// ([`NamePart::matches_suffix_of`]), an external symbol by any dotted suffix.
    fn names_def(&self, fqn: &str, qualname: &str, whole: bool) -> bool {
        def_spellings(fqn, qualname).any(|(fqn, qualname)| match &self.module {
            None => match module_of(&fqn, &qualname) {
                Some(module) if !whole => self.name.matches_suffix_of(module, &qualname),
                _ => self.names_name(&fqn, whole),
            },
            Some(module) => {
                module_of(&fqn, &qualname).is_some_and(|m| module.is_match(m))
                    && self.name.is_match(&qualname)
            }
        })
    }

    /// Whether the name part names all of `name` (`whole`) or one of its dotted suffixes.
    fn names_name(&self, name: &str, whole: bool) -> bool {
        if whole {
            self.name.is_match(name)
        } else {
            self.name.matches_suffix(name)
        }
    }

    /// [`Self::matches_def`] of the project definition `qualname` of `module`, without joining
    /// the two into its fqn unless a glob reads the whole name.
    pub fn matches_key(&self, module: &str, qualname: &str) -> bool {
        qualname_spellings(qualname).any(|qualname| match &self.module {
            None => self.name.matches_suffix_of(module, &qualname),
            Some(part) => part.is_match(module) && self.name.is_match(&qualname),
        })
    }

    /// [`Self::matches_def`] of a class (by its fqn alone without its qualname).
    pub fn matches_class(&self, class: &ContractClass) -> bool {
        self.matches_def(&class.fqn, class.qualname.as_deref().unwrap_or(&class.fqn))
    }

    /// Whether the pattern names the definition ([`Self::matches_def`]) or the module, class, or
    /// function containing it. A module names its own code, not that of its submodules: of a
    /// project definition, only the prefixes at or below its module are tried.
    pub fn names_within(&self, fqn: &str, qualname: &str) -> bool {
        self.within(fqn, qualname, true, false)
    }

    /// Whether the pattern names the definition or a package, module, class, or function holding
    /// it, a package holding the definitions of its submodules too.
    pub fn holds(&self, fqn: &str, qualname: &str) -> bool {
        self.within(fqn, qualname, false, false)
    }

    /// Whether the name part names `scope`, which holds a definition of the project module
    /// `module`: the module, a package holding it (`scope` no longer than `module`), or a class
    /// or function of it (`module.qualname`). A module or package is named by its whole name, a
    /// class or function as a definition is ([`NamePart::matches_suffix_of`]), so the name is
    /// anchored at its top-level module: `pkg` names neither `vendor.pkg` nor what it holds.
    pub(crate) fn names_scope(&self, module: &str, scope: &str) -> bool {
        if scope.len() > module.len() {
            self.name
                .matches_suffix_of(module, &scope[module.len() + 1..])
        } else {
            self.name.is_match(scope)
        }
    }

    /// [`Self::matches_def`] and [`Self::names_within`], with a name without a module part read
    /// as a full name, as Python imports it, not as a dotted suffix.
    pub fn names_as_imported(&self, fqn: &str, qualname: &str) -> (bool, bool) {
        (
            self.names_def(fqn, qualname, true),
            self.within(fqn, qualname, true, true),
        )
    }

    /// [`Self::names_within`], or with `own_code` false [`Self::holds`], with a name without a
    /// module part read as a full name when `whole` is set.
    fn within(&self, fqn: &str, qualname: &str, own_code: bool, whole: bool) -> bool {
        def_spellings(fqn, qualname).any(|(fqn, qualname)| match &self.module {
            None => {
                let module = module_of(&fqn, &qualname);
                let floor = (module.filter(|_| own_code)).map_or(0, str::len);
                let named = |n: &str| match module {
                    Some(m) if !whole => self.names_scope(m, n),
                    Some(_) => self.name.is_match(n),
                    None => self.names_name(n, whole),
                };
                with_prefixes(&fqn).filter(|n| n.len() >= floor).any(named)
            }
            Some(module) => {
                module_of(&fqn, &qualname).is_some_and(|m| module.is_match(m))
                    && with_prefixes(&qualname).any(|q| self.name.is_match(q))
            }
        })
    }
}

/// `(fqn, qualname)` of a project definition or attribute, then the same path with its class
/// members spelled the other way ([`mangling::member_path`] of a qualname, which writes them
/// as in the class, [`mangling::source_path`] of an attribute path, which has them as the class
/// holds them), when that differs. An external symbol (`fqn` is `qualname`) has one spelling.
///
/// The other spelling is computed only when the iteration gets past the first: a matcher that
/// names the definition as written stops there.
pub(crate) fn def_spellings<'f, 'q>(
    fqn: &'f str,
    qualname: &'q str,
) -> impl Iterator<Item = (Cow<'f, str>, Cow<'q, str>)> {
    let other = std::iter::once_with(move || {
        let module = module_of(fqn, qualname)?;
        let respelled = respelled(qualname)?;
        Some((
            Cow::Owned(format!("{module}.{respelled}")),
            Cow::Owned(respelled),
        ))
    });
    std::iter::once((Cow::Borrowed(fqn), Cow::Borrowed(qualname))).chain(other.flatten())
}

/// The qualname parts of [`def_spellings`] of a project definition: `qualname`, then, computed
/// only when asked for, the same path with its class members spelled the other way.
pub(crate) fn qualname_spellings(qualname: &str) -> impl Iterator<Item = Cow<'_, str>> {
    let other = std::iter::once_with(|| respelled(qualname).map(Cow::Owned));
    std::iter::once(Cow::Borrowed(qualname)).chain(other.flatten())
}

/// `qualname` with its class members spelled the other way ([`def_spellings`]), when that
/// differs.
fn respelled(qualname: &str) -> Option<String> {
    mangling::member_path(qualname).or_else(|| mangling::source_path(qualname))
}

/// The module of a project definition (`fqn` is `module.qualname`); `None` for an external
/// symbol (`fqn` is `qualname`).
pub(crate) fn module_of<'n>(fqn: &'n str, qualname: &str) -> Option<&'n str> {
    fqn.strip_suffix(qualname)?.strip_suffix('.')
}

/// `name` and each of its dotted prefixes (`pkg.mod.f`, then `pkg` and `pkg.mod`).
fn with_prefixes(name: &str) -> impl Iterator<Item = &str> {
    std::iter::once(name).chain(name.match_indices('.').map(|(i, _)| &name[..i]))
}

/// A configured name split at its last dot after the module part (`pkg.model:Model` and `fields`
/// of `pkg.model:Model.fields`); `None` when its qualified name has no dot.
pub(crate) fn split_last_dot(text: &str) -> Option<(&str, &str)> {
    let start = text.find(':').map_or(0, |colon| colon + 1);
    let dot = start + text[start..].rfind('.')?;
    Some((&text[..dot], &text[dot + 1..]))
}

/// The last name of a configured name's qualified name (`replace` of `pkg.store:Store.replace`,
/// `decide` of `pkg:decide`).
pub(crate) fn last_name(text: &str) -> &str {
    text.rsplit(['.', ':']).next().unwrap_or(text)
}

/// The help of a contract report: the contract's `message`, then heki's own `help`. After a
/// message ending a sentence the help starts one of its own, after another message it follows
/// a semicolon.
pub(crate) fn message_then_help(message: Option<&str>, help: Option<String>) -> Option<String> {
    match (message, help) {
        (Some(message), Some(help)) if message.ends_with(['.', '!', '?']) => {
            let (first, rest) = help.split_at(help.chars().next().map_or(0, char::len_utf8));
            Some(format!("{message} {}{rest}", first.to_uppercase()))
        }
        (Some(message), Some(help)) => Some(format!("{message}; {help}")),
        (message, help) => message.map(str::to_owned).or(help),
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod registry_tests {
    use super::*;

    #[test]
    fn dotted_patterns_match_suffixes_and_globs() {
        let p = DottedPattern::new("Model.fields", "test").unwrap();
        assert!(p.matches("pkg.model.Model.fields"));
        assert!(p.matches("Model.fields"));
        assert!(!p.matches("pkg.BigModel.fields"));
        let g = DottedPattern::new("Store.*", "test").unwrap();
        assert!(g.matches("Store.add_field"));
        assert!(g.matches("pkg.store.Store.add_field"));
        assert!(!g.matches("pkg.parser.parse"));
        for (pattern, name) in [
            ("Mode?.fields", "pkg.models.Model.fields"),
            ("Model.[fg]ields", "pkg.models.Model.fields"),
            ("Model.{fields,items}", "pkg.models.Model.items"),
        ] {
            let p = DottedPattern::new(pattern, "test").unwrap();
            assert!(p.matches(name), "{pattern} {name}");
            assert!(!p.matches("pkg.models.Model.other"), "{pattern}");
        }
    }

    #[test]
    fn key_matches_agree_with_fqn_matches() {
        let patterns = [
            "decide",
            "pkg.decide",
            "sub.decide",
            "kg.decide",
            "pkg",
            "pkg.sub",
            "Store.add",
            "pkg.Store.add",
            "Store.__run",
            "Store._Store__run",
            "pkg.Store",
            "pkg:*",
            "pkg:Store.*",
            "pkg.*:run",
            "*.decide",
            "Store.*",
            "pkg.s*",
            "pkg.sub:Store.add",
            "__init__",
            "Store.__init__",
            "<module>",
            "pkg.<module>",
        ];
        let keys = [
            ("pkg", "decide"),
            ("pkg.sub", "decide"),
            ("xpkg", "decide"),
            ("pkg", "Store.add"),
            ("pkg.sub", "Store.add"),
            ("pkg", "Store.__run"),
            ("pkg", "Store._Store__run"),
            ("pkg", "Store.__init__"),
            ("pkg", "<module>"),
            ("pkg.jobs", "run"),
            ("", "decide"),
        ];
        for pattern in patterns {
            let p = DottedPattern::new(pattern, "test").unwrap();
            for (module, qualname) in keys {
                let fqn = format!("{module}.{qualname}");
                assert_eq!(
                    p.matches_key(module, qualname),
                    p.matches_def(&fqn, qualname),
                    "{pattern} {fqn}"
                );
            }
        }
    }

    #[test]
    fn module_patterns_match_the_module_whole() {
        // (pattern, module, qualname, matches_def, names_within)
        for (pattern, module, qualname, def, within) in [
            ("pkg:*", "pkg", "decide", true, true),
            ("pkg:*", "pkg", "<module>", true, true),
            ("pkg:*", "pkg", "Store.add.inner", true, true),
            ("pkg:*", "pkg.sub.user", "sub_user", false, false),
            ("pkg:*", "x.pkg", "decide", false, false),
            ("pkg:_*", "pkg", "_helper", true, true),
            ("pkg:_*", "pkg", "_Store.add", true, true),
            ("pkg:_*", "pkg", "Store._add", false, false),
            ("pkg:Store.*", "pkg", "Store.add", true, true),
            ("pkg.sub:Store.*", "pkg.sub", "Store.add", true, true),
            ("pkg.sub:Store.*", "pkg.sub", "Store", true, true),
            ("pkg.sub:Store", "pkg.sub", "Store.add", false, true),
            ("pkg.sub:Store", "pkg", "sub.Store", false, false),
            ("pkg.*:run", "pkg.jobs.nightly", "run", true, true),
            ("pkg.*:run", "pkg", "run", true, true),
            ("pkg.*:run", "pkg.jobs", "Job.run", false, false),
            ("decide", "pkg", "decide", true, true),
            // A bare module names its own code, not that of its submodules, which it holds.
            ("pkg", "pkg.sub", "f", false, false),
            ("pkg", "pkg", "f", false, true),
        ] {
            let p = DottedPattern::new(pattern, "test").unwrap();
            let fqn = format!("{module}.{qualname}");
            assert_eq!(p.matches_def(&fqn, qualname), def, "{pattern} {fqn}");
            assert_eq!(p.names_within(&fqn, qualname), within, "{pattern} {fqn}");
        }
        assert!(
            DottedPattern::new("pkg", "test")
                .unwrap()
                .holds("pkg.sub.f", "f")
        );
        // An external symbol, and a name known only as a whole, have no module.
        let p = DottedPattern::new("os.path:join", "test").unwrap();
        assert!(!p.matches_def("os.path.join", "os.path.join"));
        assert!(!p.names_within("os.path.join", "os.path.join"));
        assert!(!p.matches("join"));
        let class = |fqn: &str, qualname: Option<&str>| ContractClass {
            fqn: fqn.to_owned(),
            qualname: qualname.map(str::to_owned),
        };
        let p = DottedPattern::new("pkg.model:Model", "test").unwrap();
        assert!(p.matches_class(&class("pkg.model.Model", Some("Model"))));
        assert!(!p.matches_class(&class("pkg.model.Model", None)));
        assert!(
            DottedPattern::new("Model", "test")
                .unwrap()
                .matches_class(&class("pkg.model.Model", None))
        );
        for bad in ["pkg:", ":f", "a:b:c", "pkg:[x"] {
            assert!(DottedPattern::new(bad, "test").is_err(), "{bad}");
        }
        for (text, split, last) in [
            (
                "pkg.model:Model.fields",
                Some(("pkg.model:Model", "fields")),
                "fields",
            ),
            ("pkg:decide", None, "decide"),
            ("Model.fields", Some(("Model", "fields")), "fields"),
            ("pkg.Model.a:b", None, "b"),
        ] {
            assert_eq!(split_last_dot(text), split, "{text}");
            assert_eq!(last_name(text), last, "{text}");
        }
    }

    #[test]
    fn rules_run_unnamed_by_activation_and_certainty() {
        let rule = |certainty, activation| RuleMeta {
            certainty,
            activation,
            ..*find_rule("EFF102").unwrap()
        };
        use Activation::{Contract, Default, OptIn};
        use Certainty::{Exact, Heuristic};
        // Whether it runs without being named, and whether it shows its heuristic reports when
        // it runs unnamed without `lint.heuristic`; with it or named, every rule shows them.
        for (certainty, activation, unnamed, shows_plain) in [
            (Exact, Default, true, false),
            (Exact, Contract, true, true),
            (Heuristic, Contract, true, true),
            (Exact, OptIn, false, true),
            (Heuristic, OptIn, false, true),
        ] {
            let r = rule(certainty, activation);
            assert_eq!(r.runs_unnamed(), unnamed, "{certainty:?} {activation:?}");
            assert_eq!(
                [
                    r.shows_heuristic_reports(false, false),
                    r.shows_heuristic_reports(false, true),
                    r.shows_heuristic_reports(true, false),
                ],
                [shows_plain, true, true],
                "{certainty:?} {activation:?}"
            );
            assert_eq!(
                r.heuristic_note().is_some(),
                certainty == Heuristic,
                "{certainty:?} {activation:?}"
            );
        }
    }

    #[test]
    fn a_default_rule_is_exact() {
        // A heuristic rule runs only when its code or name is selected or its contract is
        // declared: the certification that makes a rule exact is what can make it a default one.
        for r in CORE_RULES {
            assert!(
                r.activation != Activation::Default || r.certainty == Certainty::Exact,
                "{} is a heuristic default rule",
                r.code
            );
        }
    }

    #[test]
    fn a_rule_is_an_error_for_a_critical_bug_and_a_warning_otherwise() {
        for r in CORE_RULES {
            let expected = match r.consequence {
                Consequence::Bug => Severity::Error,
                Consequence::MinorBug | Consequence::Slowdown => Severity::Warning,
            };
            assert_eq!(r.default_severity(), expected, "{}", r.code);
            // The `OPT` rules report slower code, and every `MUT` rule a bug.
            match r.family {
                RuleFamily::Opt => assert_eq!(r.consequence, Consequence::Slowdown, "{}", r.code),
                RuleFamily::Mut => assert_ne!(r.consequence, Consequence::Slowdown, "{}", r.code),
                RuleFamily::Eff | RuleFamily::Data | RuleFamily::Imp => {}
            }
        }
    }

    #[test]
    fn a_rules_hundreds_digit_says_what_it_needs() {
        // In every family, 1xx rules need no configuration and 2xx rules a declared contract,
        // so `MUT2` selects the contract rules of `MUT`; `IMP3xx` rules read the dependencies
        // the project declares.
        for r in CORE_RULES {
            let number = r.code.trim_start_matches(|c: char| c.is_ascii_uppercase());
            let band = number.chars().next().unwrap();
            let bands = match (r.activation, r.family) {
                (Activation::Contract, _) => "2",
                (_, RuleFamily::Imp) => "13",
                _ => "1",
            };
            assert!(
                number.len() == 3 && bands.contains(band),
                "{}: {:?}",
                r.code,
                r.activation
            );
        }
    }

    #[test]
    fn resolves_rules_by_code_or_slug() {
        assert_eq!(find_rule("EFF101").unwrap().slug, "async-blocking-call");
        assert_eq!(find_rule("write-owner-violation").unwrap().code, "MUT201");
        assert!(find_rule("OPT101").unwrap().auto_fix_default);
        assert!(!find_rule("OPT110").unwrap().auto_fix_default);
        // `size_dependent_fix` names exactly the size-dependent Soundness-lane rewrites.
        for r in CORE_RULES {
            let lane = heki_soundness::OptRule::ALL
                .iter()
                .find(|o| o.code() == r.code);
            let expected = lane.is_some_and(|o| {
                o.profitability() == heki_soundness::ProfitabilityTier::SizeDependent
                    && r.code != "OPT103"
            });
            assert_eq!(r.size_dependent_fix, expected, "{}", r.code);
            // An unsafe fix is never one `--fix` applies without `--unsafe-fixes`.
            assert!(
                !r.unsafe_fix || !r.auto_fix_default && !r.size_dependent_fix,
                "{}",
                r.code
            );
        }
    }

    /// A removed code or name names no rule now, and the rule that took its reports is one.
    #[test]
    fn removed_rules_name_no_rule_and_point_at_one() {
        for r in REMOVED_RULES {
            assert!(find_rule(r.code).is_none(), "{}", r.code);
            assert!(r.slug.is_none_or(|s| find_rule(s).is_none()), "{}", r.code);
            assert!(r.now().is_none_or(|c| find_rule(c).is_some()), "{}", r.code);
            let lower = r.code.to_ascii_lowercase();
            assert_eq!(removed_rule(&lower).map(|f| f.code), Some(r.code));
        }
    }

    #[test]
    fn default_fix_is_safe_and_unconditional() {
        // AGENTS.md, invariant 4: `heki check --fix` applies by default only the rewrites that
        // are safe (no `unsafe_fix`) and pay off for every input (`Unconditional`).
        for r in CORE_RULES {
            let unconditional = heki_soundness::OptRule::ALL.iter().any(|o| {
                o.code() == r.code
                    && o.profitability() == heki_soundness::ProfitabilityTier::Unconditional
            });
            assert_eq!(
                r.auto_fix_default,
                unconditional && !r.unsafe_fix,
                "{}",
                r.code
            );
        }
    }

    #[test]
    fn experimental_entries_are_well_formed_and_their_rules_opt_in() {
        use experimental::{EXPERIMENTAL_FEATURES, ExperimentalKind, experimental_rule};
        let mut ids = std::collections::BTreeSet::new();
        for f in EXPERIMENTAL_FEATURES {
            assert!(ids.insert(f.id), "{}: listed twice", f.id);
            let kind = serde_json::to_value(f.kind).unwrap();
            assert!(
                f.id.starts_with(&format!("{}.", kind.as_str().unwrap())),
                "{}",
                f.id
            );
            let version: Vec<_> = f.since.split('.').collect();
            assert!(
                version.len() == 3 && version.iter().all(|n| n.parse::<u32>().is_ok()),
                "{}: since {}",
                f.id,
                f.since
            );
            // `heki rule` and the pages put the reason between other sentences.
            assert!(f.reason.ends_with('.'), "{}", f.id);
        }
        // An experimental rule runs only where a configuration names it or declares its
        // contract.
        for f in EXPERIMENTAL_FEATURES
            .iter()
            .filter(|f| f.kind == ExperimentalKind::Rule)
        {
            let rule = find_rule(f.target).unwrap();
            assert_eq!(rule.code, f.target);
            assert!(
                matches!(rule.activation, Activation::OptIn | Activation::Contract),
                "{}",
                rule.code
            );
            assert_eq!(experimental_rule(rule.code), Some(f));
        }
        assert_eq!(experimental_rule("MUT107"), None);
    }
}

// The workspace paths the tests read when they run, shared with the end-to-end tests: the test
// binaries also run from a copy of the workspace at another path (`common::paths`).
#[cfg(test)]
#[path = "../../heki/tests/common/paths.rs"]
mod test_paths;

#[cfg(test)]
mod docs_links {
    use super::CORE_RULES;
    use heki_env::Docs;
    use heki_env::problem::SITE;
    use std::path::{Path, PathBuf};

    /// The anchor the documentation site gives a heading (Python-Markdown's `toc` slug: word
    /// characters, spaces, and hyphens kept, lowercased, runs of spaces and hyphens joined into
    /// one hyphen).
    fn anchor(heading: &str) -> String {
        let kept: String = heading
            .chars()
            .filter(|c| c.is_alphanumeric() || matches!(c, '_' | '-') || c.is_whitespace())
            .collect();
        let mut out = String::new();
        for (i, word) in kept
            .trim()
            .to_lowercase()
            .split(|c: char| c == '-' || c.is_whitespace())
            .filter(|w| !w.is_empty())
            .enumerate()
        {
            if i > 0 {
                out.push('-');
            }
            out.push_str(word);
        }
        out
    }

    /// The file of the page at `path` below the site root: the Markdown of `configuration/`, or
    /// a file the site serves as it is (`llms.txt`).
    fn page_file(docs: &Path, path: &str) -> PathBuf {
        if !path.is_empty() && !path.ends_with('/') {
            return docs.join(path);
        }
        let page = path.trim_end_matches('/');
        let index = docs.join(page).join("index.md");
        if index.exists() {
            index
        } else {
            docs.join(format!("{page}.md"))
        }
    }

    /// Every page and section heki prints a link to is a page of `docs/` with that heading, or with
    /// that `<a id>` where a section moved to another page and its old anchor stays.
    #[test]
    fn every_printed_link_names_a_page_and_a_heading() {
        let docs = crate::test_paths::repo_root().join("docs");
        let rule_pages = CORE_RULES.iter().map(|r| r.page_url());
        let docs_pages = Docs::ALL.iter().map(|d| d.url());
        for url in docs_pages.chain(rule_pages) {
            let below = url.strip_prefix(SITE).expect("a link of the site");
            let (path, fragment) = below.split_once('#').unwrap_or((below, ""));
            let file = page_file(&docs, path);
            let text = std::fs::read_to_string(&file)
                .unwrap_or_else(|e| panic!("{url}: no page {}: {e}", file.display()));
            if !fragment.is_empty() {
                let ids = text
                    .split("<a id=\"")
                    .skip(1)
                    .filter_map(|rest| rest.split_once('"'))
                    .map(|(id, _)| id.to_owned());
                let anchors: Vec<String> = text
                    .lines()
                    .filter_map(|l| l.strip_prefix('#'))
                    .map(|h| anchor(h.trim_start_matches('#')))
                    .chain(ids)
                    .collect();
                assert!(
                    anchors.iter().any(|a| a == fragment),
                    "{url}: no heading or `<a id>` of `{path}` has the anchor `{fragment}`"
                );
            }
        }
        assert_eq!(
            anchor("Rule selection: `[tool.heki.lint]`"),
            "rule-selection-toolhekilint"
        );
        assert_eq!(anchor("How `--fix` applies fixes"), "how-fix-applies-fixes");
    }
}

#[cfg(test)]
mod explain_tests {
    use crate::project::ProjectError;
    use crate::recommend::RecommendError;
    use crate::{RuleConfigError, SelectionError};
    use heki_env::Explain as _;

    #[test]
    fn recommend_errors_explain_as_their_causes() {
        let selector = || SelectionError::UnknownRule {
            selector: "NOPE1".to_owned(),
            origin: "--select",
        };
        let rules = || RuleConfigError::TooManyInvalidations(99);
        let version = || ProjectError::TargetVersion("py39".to_owned());
        let cases = [
            (RecommendError::Selection(selector()), selector().explain()),
            (RecommendError::Rules(rules()), rules().explain()),
            (RecommendError::Project(version()), version().explain()),
        ];
        for (error, cause) in cases {
            assert_eq!(error.explain(), cause);
        }
    }

    #[test]
    fn indexed_class_patterns_name_what_a_scan_names() {
        let classes: Vec<heki_effect::ContractClass> = [
            ("pkg.model", "Model"),
            ("pkg.model", "Model.Meta"),
            ("pkg.other", "BigModel"),
            ("pkg.store", "Store"),
            ("pkg.store", "Store.__Cache"),
            ("pkg.store", "_Store__Cache.Entry"),
            ("pkg.notes", "Mode1"),
        ]
        .into_iter()
        .map(|(module, qualname)| heki_effect::ContractClass {
            fqn: format!("{module}.{qualname}"),
            qualname: Some(qualname.to_owned()),
        })
        .collect();
        let all = crate::mut_rules::ContractClasses::new(classes.clone());
        for (text, last) in [
            ("Model", Some("Model")),
            ("model.Model", Some("Model")),
            ("pkg.model:Model", Some("Model")),
            ("pkg.*:Model", Some("Model")),
            ("pkg.*.Model", Some("Model")),
            ("Model.Meta", Some("Meta")),
            ("Store.__Cache", Some("__Cache")),
            ("Store._Store__Cache", Some("_Store__Cache")),
            ("_Store__Cache.Entry", Some("Entry")),
            ("pkg.store:Store.__Cache", Some("__Cache")),
            ("*Model", None),
            ("pkg.model:*", None),
            ("Mode?", None),
            ("Mode[0-9]", None),
            ("{Model,Store}", None),
            ("pkg.notes:Mode[1]", None),
            ("Missing", Some("Missing")),
        ] {
            let pattern = crate::DottedPattern::new(text, "test").unwrap();
            assert_eq!(pattern.name().literal_last(), last, "{text}");
            let scanned: Vec<&str> = (classes.iter())
                .filter(|c| pattern.matches_class(c))
                .map(|c| c.fqn.as_str())
                .collect();
            for _ in 0..2 {
                let indexed: Vec<&str> = all.named_by(&pattern).map(|c| c.fqn.as_str()).collect();
                assert_eq!(indexed, scanned, "{text}");
            }
            assert_eq!(all.any_named_by(&pattern), !scanned.is_empty(), "{text}");
        }
    }
}
