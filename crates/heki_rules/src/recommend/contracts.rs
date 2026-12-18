//! "Rules the code already follows": the `write-owners`, `read-owners`, `call-owners`, and
//! `effect-boundaries` entries the code already keeps, drawn from the census of the discovery run
//! ([`crate::census`]), never from names, each kept only when a trial of its rules reports nothing
//! on the code as it is, and the kept ones merged into a few blocks.
//!
//! Generation may propose too much; the trial decides. It declares every candidate at once, the
//! ownership contracts with `unresolved = "unique"`, and runs their rules as `heki check` would
//! (inline suppressions and `per-file-ignores` apply); each report counts for the contracts it is
//! of ([`Diagnostic::contracts`]). A candidate the rule of its contract reports is rejected, and
//! so is one that hides a report of the configuration's own contracts ([`judge`]); reports of
//! accesses on objects of unknown class make it medium instead.
//!
//! The kept candidates whose entries differ only in their targets (or scopes) become one block,
//! whose reports are theirs: a contract reports each access of its targets that it does not
//! allow, whichever target the access is of. A block may name a class's attributes by a pattern
//! (`module:Class.*`) where the census sees no access the block would not allow; the pattern
//! trial declares each such pattern alone, and the block keeps it only when that reports nothing
//! the targets it stands for did not. The first [`MAX_BLOCKS_SHOWN`] blocks of each kind are
//! shown, and the verification run applies them. Under `unresolved = "unique"` the targets of a
//! block judge the accesses on objects of unknown class together, so the verification run also
//! judges each block as one table ([`Section::judge_verified`]).

use super::block::{ProposedContract, set_keys};
use super::{LeftOut, MAX_EXAMPLES, MAX_LISTED, RunLabel};
use crate::census::{Accesses, AttributeUse, Census, Chain, ModuleUse};
use crate::contracts::{Declared, Wall};
use crate::eff_rules::names_function;
use crate::mut_rules::{
    ClassMembers, FunctionMatcher, MemberNames, UnresolvedMode, binds_receiver,
};
use crate::names_module_literally;
use crate::selection::RuleSelection;
use heki_diagnostics::{Diagnostic, Stylesheet};
use heki_effect::Asker;
use heki_effect::{FuncKey, ProjectDecls, ProjectIndex, delegates_to_callers};
use heki_env::modes::{self, UNRESOLVED_OWNERS};
use heki_env::{
    AttributeEntry, CallOwnerRule, CallOwnerTarget, EffectBoundaryRule, FunctionEntry,
    FunctionTable, HekiConfig, ReadOwnerRule, ScopeEntry, WriteOwnerRule, with_defaults,
};
use heki_kb::EffectiveEcosystemKb;
use rustc_hash::{FxHashMap, FxHashSet};
use schemars::JsonSchema;
use serde::Serialize;
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::Path;

/// The most candidates of one kind a trial declares, the first by rank, and of each family of
/// `effect-boundaries` candidates ([`Wall`]): the families take no places from each other. A
/// configuration's `write-owners` contracts past the 32nd share bits in
/// [`heki_effect::Contracts::writer_contexts`], which would blur the trial, so the configuration's
/// own `write-owners` contracts count against it.
pub const MAX_CANDIDATES: usize = 32;

/// The least number of modules other than the owner's reading an attribute, for a `write-owners`
/// candidate: the audience that makes declaring its owner worth it.
pub const MIN_AUDIENCE: usize = 2;

/// The least number of modules using a class, for a `read-owners` candidate of a private
/// attribute of it, or a `call-owners` candidate of a method of it.
pub const MIN_CLASS_MODULES: usize = 2;

/// The least number of functions in the scopes of an `effect-boundaries` candidate.
pub const MIN_SCOPE_FUNCTIONS: usize = 3;

/// The blocks of each kind the report shows, the first by rank, unless it shows every one
/// (`heki recommend --all`).
pub const MAX_BLOCKS_SHOWN: usize = 3;

/// The sites keeping blocks at `unresolved = "ignore"` the report lists, the first by the
/// candidates they hold back, unless it lists up to [`MAX_LISTED`] (`heki recommend --all`).
pub const MAX_BLOCKERS_SHOWN: usize = 5;

/// The names a caveat lists when the targets of a block name names other classes have too.
const MAX_SHARED_SHOWN: usize = 3;

/// What every candidate leaves unseen, whatever its confidence.
const UNSEEN_CAVEAT: &str = "accesses inside code heki cannot follow (unresolved calls, libraries \
                             without a catalog) are not seen";

/// The kinds of contract `heki recommend` proposes, by their key in the configuration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum ContractKind {
    WriteOwners,
    ReadOwners,
    CallOwners,
    EffectBoundaries,
}

impl ContractKind {
    const ALL: [Self; 4] = [
        Self::WriteOwners,
        Self::ReadOwners,
        Self::CallOwners,
        Self::EffectBoundaries,
    ];

    /// The kind's key in the configuration.
    pub fn key(self) -> &'static str {
        match self {
            Self::WriteOwners => "write-owners",
            Self::ReadOwners => "read-owners",
            Self::CallOwners => "call-owners",
            Self::EffectBoundaries => "effect-boundaries",
        }
    }

    /// The rule reporting what the contract forbids.
    pub fn rule(self) -> &'static str {
        match self {
            Self::WriteOwners => "MUT201",
            Self::ReadOwners => "MUT203",
            Self::CallOwners => "MUT204",
            Self::EffectBoundaries => "EFF201",
        }
    }

    /// The rule reporting the accesses the contract cannot tie to a class, with
    /// `unresolved = "report"` or `"unique"`.
    pub fn strict_rule(self) -> Option<&'static str> {
        match self {
            Self::WriteOwners => Some("MUT205"),
            Self::ReadOwners => Some("MUT206"),
            Self::CallOwners => Some("MUT207"),
            Self::EffectBoundaries => None,
        }
    }

    /// What one access of the kind's contracts does, as a verb (`writes`, `write`, `writing`),
    /// whose second form is also the noun.
    fn verbs(self) -> [&'static str; 3] {
        const VERBS: [[&str; 3]; 4] = [
            ["writes", "write", "writing"],
            ["reads", "read", "reading"],
            ["calls", "call", "calling"],
            ["reaches", "reach", "reaching"],
        ];
        VERBS[self as usize]
    }

    /// The kind whose contracts `code` reports for.
    fn of_rule(code: &str) -> Option<Self> {
        let table = crate::contracts::contract_table_of_rule(code)?;
        Self::ALL.into_iter().find(|k| k.key() == table)
    }

    /// How many contracts of the kind `cfg` declares: the candidates of a trial come after them.
    fn declared_in(self, cfg: &HekiConfig) -> usize {
        match self {
            Self::WriteOwners => cfg.write_owners.len(),
            Self::ReadOwners => cfg.read_owners.len(),
            Self::CallOwners => cfg.call_owners.len(),
            Self::EffectBoundaries => cfg.effect_boundaries.len(),
        }
    }

    /// The names the contracts of the kind in `cfg` have.
    fn names_in(self, cfg: &HekiConfig) -> Vec<&str> {
        match self {
            Self::WriteOwners => cfg.write_owners.iter().map(|c| c.name.as_str()).collect(),
            Self::ReadOwners => cfg.read_owners.iter().map(|c| c.name.as_str()).collect(),
            Self::CallOwners => cfg.call_owners.iter().map(|c| c.name.as_str()).collect(),
            Self::EffectBoundaries => (cfg.effect_boundaries.iter())
                .map(|c| c.name.as_str())
                .collect(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum Confidence {
    /// The trial found nothing the contract cannot see: no access it cannot tie to a class (an
    /// effect boundary: no scope function reaching code heki does not see), no report of it an
    /// inline suppression dropped, and every Python file below the project root was analyzed.
    /// Such a contract is ready to enable as the block writes it, but a `write-owners` one
    /// allowing no writer after construction, whose targets want a review first.
    High,
    /// The trial reports no violation, but heki may not see all the contract is about: accesses
    /// on objects of unknown class, reports an inline suppression dropped, Python files below the
    /// project root left out, or scope functions reaching code heki does not see. The caveats
    /// say which. An ownership entry then sets `unresolved = "ignore"`.
    Medium,
}

/// A list of names, the first [`MAX_LISTED`] of them.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct Listed {
    pub count: usize,
    /// Sorted.
    pub items: Vec<String>,
    /// Whether `items` holds fewer than `count`.
    pub truncated: bool,
}

impl Listed {
    fn of(items: impl IntoIterator<Item = String>) -> Self {
        let all: BTreeSet<String> = items.into_iter().collect();
        Self {
            count: all.len(),
            truncated: all.len() > MAX_LISTED,
            items: all.into_iter().take(MAX_LISTED).collect(),
        }
    }
}

/// What a candidate rests on, from the discovery run.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct Evidence {
    /// The functions the entry allows (`write-owners`: those writing the attribute after its
    /// object is constructed; `read-owners`: those reading it; `call-owners`: those calling the
    /// method) or holds (`effect-boundaries`: the functions its scopes' modules define, without
    /// the comprehensions and lambdas inside them), fully qualified.
    pub functions: Listed,
    /// The modules of those functions; for an attribute written only while its objects are
    /// constructed, the module of its class.
    pub modules: Listed,
    /// The other modules reading the attribute (`write-owners`), using its class
    /// (`read-owners`, `call-owners`), or calling into the scopes (`effect-boundaries`).
    pub audience: Listed,
    /// `write-owners`: a writer changes the attribute's object in place (a container).
    pub in_place: bool,
    /// `effect-boundaries`: the functions of the scopes reaching code heki does not see (a call
    /// it does not resolve, a library name without a catalog entry, an A1 hazard, a body known
    /// only from a stub).
    pub unseen: Listed,
}

/// One report of a trial.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct TrialReport {
    pub rule: String,
    /// As `heki check` writes it.
    pub path: String,
    pub line: u32,
    pub message: String,
}

/// What a run with the contract declared reported for it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct Trial {
    /// The reports after inline suppressions, by rule: the contract's rule, and for an ownership
    /// contract the rule of the accesses it cannot tie to a class.
    pub reports: BTreeMap<String, usize>,
    /// The reports inline suppressions drop.
    pub suppressed: usize,
    /// The reports after inline suppressions, the first 50 in the order `heki check` prints
    /// them.
    pub examples: Vec<TrialReport>,
}

impl Trial {
    fn of(kind: ContractKind) -> Self {
        let rules = std::iter::once(kind.rule()).chain(kind.strict_rule());
        Self {
            reports: rules.map(|r| (r.to_owned(), 0)).collect(),
            ..Self::default()
        }
    }

    fn reports_of(&self, rule: Option<&str>) -> usize {
        rule.and_then(|r| self.reports.get(r)).copied().unwrap_or(0)
    }
}

/// A block the configuration declares: the candidates the contract trial kept whose entries
/// differ only in their targets (or scopes), as one entry.
#[derive(Debug, Clone, Serialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct ContractAdvice {
    pub kind: ContractKind,
    /// What the block is about, sorted: the attributes (`module:Class.attr`) and class patterns
    /// (`module:Class.*`) its targets name, or the packages and modules its scopes cover.
    pub targets: Vec<String>,
    /// The candidates the block stands for.
    pub candidates: usize,
    /// The entry the block declares, as the keys it sets.
    pub entry: serde_json::Map<String, serde_json::Value>,
    /// The lowest of its candidates'.
    pub confidence: Confidence,
    /// The table can be enabled as the block writes it: its confidence is high, and it is not a
    /// `write-owners` table allowing no writer after construction, whose targets want a review
    /// first.
    pub ready: bool,
    /// The names its targets name that project classes they do not cover have too, sorted: an
    /// access of one on an object of unknown class may be one of theirs, which
    /// `unresolved = "unique"` reports only where a caller binds the object to an instance of a
    /// target's class. A public one keeps the block at medium confidence, and so does one in a
    /// `call-owners` block naming a public method ([`shared_review`]).
    pub shared_names: Vec<String>,
    /// Its candidates' together.
    pub evidence: Evidence,
    /// What the contract trial reported for its candidates, each report once.
    pub trial: Trial,
    /// The class patterns the pattern trial tried in place of a class's targets.
    pub patterns: Vec<PatternAdvice>,
    /// What the confidence does not cover.
    pub caveats: Vec<String>,
}

/// A pattern naming every attribute of a class and its subclasses (`module:Class.*`; for
/// `read-owners`, the private ones, `module:Class._[!_]*`), tried in place of the targets of the
/// class a block lists: it also names the attributes the code adds later.
#[derive(Debug, Clone, Serialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct PatternAdvice {
    pub pattern: String,
    /// The targets of the block it stands for, sorted.
    pub replaces: Vec<String>,
    /// Whether the block names it in place of them: the pattern trial reported nothing for it
    /// that they did not.
    pub kept: bool,
    /// What the pattern trial reported for it, declared alone with the block's other keys.
    pub trial: Trial,
}

/// The blocks of one kind past the first [`MAX_BLOCKS_SHOWN`], which the report leaves out
/// (`heki recommend --all` shows them).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct NotShown {
    pub kind: ContractKind,
    pub blocks: usize,
    /// The candidates they stand for.
    pub candidates: usize,
}

/// The accesses heki cannot tie to a class (`MUT205`, `MUT206`) that keep blocks at
/// `unresolved = "ignore"`: each site once, with what it holds back.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct ContractBlockers {
    pub count: usize,
    /// The first by the candidates they hold back, then by path and line:
    /// [`MAX_BLOCKERS_SHOWN`], or with `heki recommend --all` up to [`MAX_LISTED`].
    pub items: Vec<ContractBlocker>,
    /// Whether `items` holds fewer than `count`.
    pub truncated: bool,
}

/// One site of [`ContractBlockers`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct ContractBlocker {
    pub rule: String,
    /// As `heki check` writes it.
    pub path: String,
    pub line: u32,
    /// The function the access is judged in.
    pub function: String,
    /// The report as `heki check` writes it for the first candidate it holds back.
    pub message: String,
    /// The candidates whose trial reported it, and the blocks they are in, shown or not.
    pub candidates: usize,
    pub blocks: usize,
}

/// A candidate a run with it declared reported for.
#[derive(Debug, Clone, Serialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct RejectedContract {
    pub kind: ContractKind,
    /// What the entry is about, as for a candidate kept.
    pub target: String,
    /// The entry the block would declare.
    pub entry: serde_json::Map<String, serde_json::Value>,
    /// The run that reported it: the contract trial, or the verification run with the whole
    /// block.
    pub run: RunLabel,
    pub trial: Trial,
}

/// The candidates of one kind past the first [`MAX_CANDIDATES`] (for `write-owners`, less the
/// configuration's own), which no trial declared: of one family, for `effect-boundaries`.
#[derive(Debug, Clone, Serialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct NotTried {
    pub kind: ContractKind,
    /// For `effect-boundaries`, the `forbid` of the family of the candidates: each family has
    /// places of its own.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub forbid: Option<Vec<String>>,
    /// The candidates the trial declared.
    pub tried: usize,
    /// The candidates past them.
    pub candidates: usize,
}

/// An entry of one kind.
#[derive(Debug, Clone, PartialEq)]
enum Entry {
    Write(WriteOwnerRule),
    Read(ReadOwnerRule),
    Call(CallOwnerRule),
    Boundary(EffectBoundaryRule),
}

impl Entry {
    fn kind(&self) -> ContractKind {
        match self {
            Self::Write(_) => ContractKind::WriteOwners,
            Self::Read(_) => ContractKind::ReadOwners,
            Self::Call(_) => ContractKind::CallOwners,
            Self::Boundary(_) => ContractKind::EffectBoundaries,
        }
    }

    fn set_name(&mut self, name: String) {
        match self {
            Self::Write(e) => e.name = name,
            Self::Read(e) => e.name = name,
            Self::Call(e) => e.name = name,
            Self::Boundary(e) => e.name = name,
        }
    }

    /// The help of every report of the entry: what its contract keeps, and how a change crossing
    /// it goes through the functions it allows instead. Coding agents follow it word for word, so
    /// it names no way around the contract. It follows from the keys entries merge by
    /// ([`Self::merge_key`]), so the candidates of a block have the same one.
    fn message(&self) -> String {
        let what = match self {
            Self::Write(e) if e.allowed_writers.is_empty() && e.own_receiver.is_none() => {
                "these attributes are set only while their object is constructed: pass the value \
                 when it is constructed"
                    .to_owned()
            }
            Self::Write(e) => format!(
                "only {} change these attributes after their object is constructed: change them \
                 there",
                owners_named(&e.allowed_writers, e.own_receiver.as_deref())
            ),
            Self::Read(e) => format!(
                "only {} read these attributes: read them there",
                owners_named(&e.allowed_readers, e.own_receiver.as_deref())
            ),
            Self::Call(e) => format!(
                "only {} call these methods, which change their object: call them from there",
                owners_named(&e.allowed_callers, e.own_receiver.as_deref())
            ),
            Self::Boundary(e) => Wall::of(e)
                .map(Wall::message)
                .unwrap_or_default()
                .to_owned(),
        };
        format!("{what}, or ask a maintainer to change this contract")
    }

    /// Whether the entry can be enabled as it is once its candidates are of high confidence: all
    /// but a `write-owners` entry allowing no writer after construction. Such an entry gathers
    /// the attributes no code changes today, public names other code may set by design among
    /// them, so its targets want a review first.
    fn ready_when_high(&self) -> bool {
        !matches!(self, Self::Write(e) if e.allowed_writers.is_empty() && e.own_receiver.is_none())
    }

    /// Set what the entry says when it is kept: its `message`. A report of its contract fails
    /// `heki check` whatever the rule's tier, as `fail` defaults to `true`
    /// ([`Self::leave_out_defaults`]).
    fn set_stance(&mut self) {
        let message = Some(self.message());
        match self {
            Self::Write(e) => e.message = message,
            Self::Read(e) => e.message = message,
            Self::Call(e) => e.message = message,
            Self::Boundary(e) => e.message = message,
        }
    }

    /// The table the block declares the entry in, `ready` when it can be enabled as it is, and
    /// `needs_src` when it names its definitions as only the `src` of the block names them.
    fn proposed(&self, ready: bool, needs_src: bool) -> ProposedContract {
        let kind = self.kind().key();
        match self {
            Self::Write(e) => ProposedContract::of(kind, e, ready, needs_src),
            Self::Read(e) => ProposedContract::of(kind, e, ready, needs_src),
            Self::Call(e) => ProposedContract::of(kind, e, ready, needs_src),
            Self::Boundary(e) => ProposedContract::of(kind, e, ready, needs_src),
        }
    }

    /// `unresolved = "unique"` or `"ignore"` (an ownership contract): with `"unique"`, an access
    /// on an object of unknown class is reported only of a name no project class outside the
    /// targets has, or where a caller binds the object to an instance of a target's class.
    fn set_unresolved(&mut self, report: bool) {
        let mode = Some(if report { "unique" } else { "ignore" }.to_owned());
        match self {
            Self::Write(e) => e.unresolved = mode,
            Self::Read(e) => e.unresolved = mode,
            Self::Call(e) => e.unresolved = mode,
            Self::Boundary(_) => {}
        }
    }

    /// Leave out `unresolved` where a table of the kind in `cfg` takes the same without it: the
    /// default, which the kind's defaults table does not change. Write `fail = true` only where
    /// the defaults table sets `fail = false`, so that the contract fails `heki check` there
    /// too.
    fn leave_out_defaults(&mut self, cfg: &HekiConfig) {
        let default = UnresolvedMode::named(None);
        let is_default = |mode: &Option<String>| UnresolvedMode::named(mode.as_deref()) == default;
        let leave_out = |mode: &mut Option<String>, defaults: Option<&Option<String>>| {
            if is_default(mode) && defaults.is_none_or(is_default) {
                *mode = None;
            }
        };
        let fail = |defaults: Option<bool>| (defaults == Some(false)).then_some(true);
        match self {
            Self::Write(e) => {
                let defaults = cfg.write_owners_defaults.as_ref();
                leave_out(&mut e.unresolved, defaults.map(|d| &d.unresolved));
                e.fail = fail(defaults.and_then(|d| d.fail));
            }
            Self::Read(e) => {
                let defaults = cfg.read_owners_defaults.as_ref();
                leave_out(&mut e.unresolved, defaults.map(|d| &d.unresolved));
                e.fail = fail(defaults.and_then(|d| d.fail));
            }
            Self::Call(e) => {
                let defaults = cfg.call_owners_defaults.as_ref();
                leave_out(&mut e.unresolved, defaults.map(|d| &d.unresolved));
                e.fail = fail(defaults.and_then(|d| d.fail));
            }
            Self::Boundary(e) => {
                let defaults = cfg.effect_boundaries_defaults.as_ref();
                e.fail = fail(defaults.and_then(|d| d.fail));
            }
        }
    }

    fn reports_unresolved(&self) -> bool {
        let report = |mode: &Option<String>| UnresolvedMode::named(mode.as_deref()).is_strict();
        match self {
            Self::Write(e) => report(&e.unresolved),
            Self::Read(e) => report(&e.unresolved),
            Self::Call(e) => report(&e.unresolved),
            Self::Boundary(_) => false,
        }
    }

    /// Declared after the contracts `cfg` has of its kind.
    fn declare_in(&self, cfg: &mut HekiConfig) {
        match self {
            Self::Write(e) => {
                let e = with_defaults(e, cfg.write_owners_defaults.as_ref());
                cfg.write_owners.push(e);
            }
            Self::Read(e) => {
                let e = with_defaults(e, cfg.read_owners_defaults.as_ref());
                cfg.read_owners.push(e);
            }
            Self::Call(e) => {
                let e = with_defaults(e, cfg.call_owners_defaults.as_ref());
                cfg.call_owners.push(e);
            }
            Self::Boundary(e) => {
                let e = with_defaults(e, cfg.effect_boundaries_defaults.as_ref());
                cfg.effect_boundaries.push(e);
            }
        }
    }

    fn keys(&self) -> serde_json::Map<String, serde_json::Value> {
        match self {
            Self::Write(e) => set_keys(e),
            Self::Read(e) => set_keys(e),
            Self::Call(e) => set_keys(e),
            Self::Boundary(e) => set_keys(e),
        }
    }

    /// What the entry is about: an ownership entry's `targets`, a boundary's `scopes`.
    fn subjects(&self) -> Vec<String> {
        let texts =
            |targets: &[AttributeEntry]| targets.iter().map(|t| t.text().to_owned()).collect();
        match self {
            Self::Write(e) => texts(&e.targets),
            Self::Read(e) => texts(&e.targets),
            Self::Call(e) => e.targets.iter().map(|t| t.text().to_owned()).collect(),
            Self::Boundary(e) => e.scopes.iter().map(|s| s.text().to_owned()).collect(),
        }
    }

    fn set_subjects(&mut self, subjects: Vec<String>) {
        let targets =
            |subjects: Vec<String>| subjects.into_iter().map(AttributeEntry::from).collect();
        match self {
            Self::Write(e) => e.targets = targets(subjects),
            Self::Read(e) => e.targets = targets(subjects),
            Self::Call(e) => e.targets = subjects.into_iter().map(CallOwnerTarget::from).collect(),
            // A scope may be a table: the entry holds every scope it may take ([`Block::of`]),
            // and keeps the ones `subjects` names.
            Self::Boundary(e) => {
                let held = std::mem::take(&mut e.scopes);
                e.scopes = (subjects.iter())
                    .filter_map(|t| held.iter().find(|s| s.text() == t))
                    .cloned()
                    .collect();
            }
        }
    }

    /// The keys the entry sets but its name, its subjects, and `unresolved`: entries with the
    /// same ones, the same allowances, merge into one block ([`Block::of`] sets `unresolved`).
    fn merge_key(&self) -> String {
        let mut keys = self.keys();
        for key in ["name", "targets", "scopes", "unresolved"] {
            keys.remove(key);
        }
        serde_json::Value::Object(keys).to_string()
    }

    /// Allow the accesses through a method's own receiver (`own-receiver = "allow"`), and say so
    /// in the message: an entry on attributes whose targets a class pattern names. The pattern
    /// also names the attributes the project's subclasses have, and those added later, which
    /// their own methods use through `self`.
    fn allow_own_receiver(&mut self) {
        if let Self::Write(WriteOwnerRule { own_receiver, .. })
        | Self::Read(ReadOwnerRule { own_receiver, .. }) = self
        {
            *own_receiver = Some("allow".to_owned());
        }
        self.set_stance();
    }

    /// What an entry on attributes allows besides construction: its allowed functions, and
    /// whether it allows the accesses through a method's own receiver. `None` for an entry on
    /// calls or a boundary: no class pattern stands for its subjects.
    fn attribute_owners(&self) -> Option<(&[FunctionEntry], bool)> {
        let (allowed, own_receiver) = match self {
            Self::Write(e) => (&e.allowed_writers, &e.own_receiver),
            Self::Read(e) => (&e.allowed_readers, &e.own_receiver),
            Self::Call(_) | Self::Boundary(_) => return None,
        };
        Some((allowed, own_receiver.as_deref() == Some("allow")))
    }

    /// [`Self::attribute_owners`], with the functions as matchers.
    fn allowance(&self) -> Option<Allowance> {
        let (allowed, own_receiver) = self.attribute_owners()?;
        Some(Allowance {
            functions: (allowed.iter())
                .filter_map(|p| FunctionMatcher::place(p.pattern()?, "allowed").ok())
                .collect(),
            own_receiver,
        })
    }
}

/// Who an ownership entry lets access or call its targets after construction, as its message
/// names them: the functions its `allowed` entries name, and methods through their own receiver.
fn owners_named(allowed: &[heki_env::FunctionEntry], own_receiver: Option<&str>) -> String {
    let mut who: Vec<String> = (allowed.iter())
        .map(|a| format!("the functions of `{}`", a.text()))
        .collect();
    if own_receiver == Some("allow") {
        who.push("methods through their own receiver".to_owned());
    }
    who.join(" and ")
}

/// The functions an ownership entry allows to access its targets after construction.
struct Allowance {
    functions: Vec<FunctionMatcher>,
    /// Every access through the receiver of the method making it (`own-receiver = "allow"`).
    own_receiver: bool,
}

impl Allowance {
    /// Whether the entry allows every access of `access`: one through its own receiver, or one
    /// with a function it names on its chain.
    fn allows(&self, access: &Access) -> bool {
        self.own_receiver && access.own_receiver
            || (access.chains.iter()).all(|chain| {
                (std::iter::once(&access.function).chain(chain))
                    .any(|f| names_function(&self.functions, f))
            })
    }
}

/// What a candidate or a block rests on, in full: [`Evidence`] lists the first of each.
#[derive(Debug, Clone, Default)]
struct Seen {
    functions: BTreeSet<String>,
    modules: BTreeSet<String>,
    audience: BTreeSet<String>,
    in_place: bool,
    unseen: BTreeSet<String>,
    /// The functions accessing the targets only through their own receiver outside the functions
    /// the entry allows: they make it set `own-receiver = "allow"`.
    through_self: BTreeSet<String>,
}

impl Seen {
    fn evidence(&self) -> Evidence {
        Evidence {
            functions: Listed::of(self.functions.iter().cloned()),
            modules: Listed::of(self.modules.iter().cloned()),
            audience: Listed::of(self.audience.iter().cloned()),
            in_place: self.in_place,
            unseen: Listed::of(self.unseen.iter().cloned()),
        }
    }

    fn add(&mut self, other: &Self) {
        self.functions.extend(other.functions.iter().cloned());
        self.modules.extend(other.modules.iter().cloned());
        self.audience.extend(other.audience.iter().cloned());
        self.in_place |= other.in_place;
        self.unseen.extend(other.unseen.iter().cloned());
        self.through_self.extend(other.through_self.iter().cloned());
    }
}

/// One candidate, before and after its trial.
#[derive(Debug, Clone)]
struct Candidate {
    entry: Entry,
    /// What the text calls it: the target, or the scopes' package or module.
    shown: String,
    /// The name the entry gets, unless the configuration has a contract of that name.
    name: String,
    /// The name with the module part, which the project has once.
    full_name: String,
    /// The module of its targets, or its scopes' package or module.
    module: String,
    seen: Seen,
    /// An ownership candidate's class and attribute, and the project classes the class derives
    /// from: a candidate of a base class covers its subclasses.
    attribute: Option<(String, String, Vec<String>)>,
    /// A `call-owners` candidate's class (fully qualified) and the name of its method.
    method: Option<(String, String)>,
    /// The name an ownership or `call-owners` target names when a project class its target does
    /// not cover has it too ([`MemberNames::others_have`], read after the contract trial).
    shared: Option<String>,
    /// The order within the kind: the least first.
    rank: (bool, Reverse<usize>, Reverse<usize>),
}

impl Candidate {
    /// The class a `call-owners` candidate's method is defined on (`module:Class`): the
    /// candidates of one class take one place in the trial. `None` for another kind.
    fn class_called(&self) -> Option<&str> {
        let Entry::Call(e) = &self.entry else {
            return None;
        };
        Some(e.targets.first()?.text().rsplit_once('.')?.0)
    }
}

/// A function accessing an attribute of a class's family, as a class pattern's entry would
/// judge it.
#[derive(Debug, Clone)]
struct Access {
    function: FuncKey,
    /// Every access is through the receiver of the method making it.
    own_receiver: bool,
    /// The functions below `function` on the chain of each access ([`Chain`]), each once.
    chains: Vec<Vec<FuncKey>>,
}

/// What a class pattern of a block names: every attribute of a project class and of its
/// subclasses (`module:Class.*`), or for `read-owners` the private ones
/// (`module:Class._[!_]*`).
#[derive(Debug, Clone)]
struct ClassFacts {
    /// The class's module and its qualified name there.
    module: String,
    qualname: String,
    /// The class and its project subclasses, fully qualified.
    classes: Vec<String>,
    /// The functions writing an attribute of the family after its object is constructed.
    writers: Vec<Access>,
    /// The functions reading a private attribute of the family.
    private_readers: Vec<Access>,
}

impl ClassFacts {
    /// The pattern naming the attributes of the family a `kind` block is about.
    fn pattern(&self, kind: ContractKind) -> String {
        let last = if kind == ContractKind::ReadOwners {
            PRIVATE_NAMES
        } else {
            "*"
        };
        format!("{}.{}.{last}", self.module, self.qualname)
    }

    /// The accesses the pattern of a `kind` block judges.
    fn accesses(&self, kind: ContractKind) -> &[Access] {
        if kind == ContractKind::ReadOwners {
            &self.private_readers
        } else {
            &self.writers
        }
    }
}

/// The candidates of a project, for its trial.
#[derive(Debug, Default)]
pub(super) struct Generated {
    /// Ranked within each kind, the kinds in [`ContractKind`] order.
    candidates: Vec<Candidate>,
    not_tried: Vec<NotTried>,
    /// The kinds whose rule the configuration ignores: no candidate of theirs is proposed.
    ignored: Vec<ContractKind>,
    /// The kinds whose rule of the accesses on objects of unknown class the configuration
    /// ignores: their entries set `unresolved = "ignore"`, as `heki check` keeps that rule off.
    strict_ignored: Vec<ContractKind>,
    /// The classes of the ownership candidates tried, by their fully qualified names.
    classes: FxHashMap<String, ClassFacts>,
    /// The modules reaching no blocking effect that no `effect-boundaries` candidate covers
    /// because no event loop runs their code ([`Walls::blocking`]).
    off_loop: usize,
    /// The functions of the program's code reaching a read of the environment, module bodies
    /// included, and the modules defining them: no boundary forbidding `reads-environment` is
    /// proposed around them.
    environment_readers: (usize, usize),
}

impl Generated {
    pub(super) fn is_empty(&self) -> bool {
        self.candidates.is_empty()
    }

    /// Read the member names of the project's classes in `index`, the index of the contract
    /// trial: which candidates name a name a class their target does not cover has too. The
    /// trial declares the candidates, so its index has the facts of their contracts, the names
    /// code computes at run time and writes on an object among them, which `heki check` reads
    /// with them.
    pub(super) fn read_members(&mut self, index: &ProjectIndex, kb: &EffectiveEcosystemKb) {
        let decls = index.project_decls();
        let members = ClassMembers::new(index);
        let names = MemberNames::new(index, (&decls, kb), &members);
        let mut families: FxHashMap<String, Vec<String>> = FxHashMap::default();
        let mut family = |class: &str| -> Vec<String> {
            (families.entry(class.to_owned()))
                .or_insert_with(|| family_of(&decls, class))
                .clone()
        };
        for candidate in &mut self.candidates {
            let (class, name) = match (&candidate.attribute, &candidate.method) {
                (Some((class, attr, _)), _) | (None, Some((class, attr))) => (class, attr),
                (None, None) => continue,
            };
            let family = family(class);
            candidate.shared =
                (names.others_have(name, |c| family.iter().any(|f| f == c))).then(|| name.clone());
        }
    }
}

/// The functions the modules `members` define, without the scopes Python makes inside them.
fn defined_functions<'i>(members: &[&ModuleUse<'i>]) -> Vec<&'i FuncKey> {
    let functions = members.iter().flat_map(|m| &m.functions).copied();
    functions.filter(|f| !is_synthetic(f)).collect()
}

/// Whether `function` is a scope Python makes inside a function (a comprehension, a generator
/// expression, a lambda): the evidence counts the functions the code defines.
fn is_synthetic(function: &FuncKey) -> bool {
    let name = function.qualname.rsplit('.').next().unwrap_or_default();
    name.starts_with('<')
}

/// The pattern naming the private attributes of a class: an `_` and a character other than
/// `_` first. A name written `__name` in a class body is held as `_Class__name`, which it names,
/// and a dunder (`__iter__`, `__name__`) is a name of the protocol every object may have.
const PRIVATE_NAMES: &str = "_[!_]*";

/// Whether `attr` is a private attribute, a name [`PRIVATE_NAMES`] matches.
fn is_private_attribute(attr: &str) -> bool {
    let mut chars = attr.chars();
    chars.next() == Some('_') && chars.next().is_some_and(|c| c != '_')
}

/// The smallest pattern naming every function of `module` in `qualnames`: `module.Class.*` when
/// they are all methods of one class `is_class` names (or functions nested in them), else the
/// module, which names its own code and not its submodules.
pub fn allowed_pattern(
    module: &str,
    qualnames: &[&str],
    is_class: impl Fn(&str) -> bool,
) -> String {
    // The dotted names the functions are defined in, without their own name.
    let enclosing: Vec<Vec<&str>> = qualnames
        .iter()
        .map(|q| {
            let mut parts: Vec<&str> = q.split('.').collect();
            parts.pop();
            parts
        })
        .collect();
    let mut common: Vec<&str> = enclosing.first().cloned().unwrap_or_default();
    for parts in enclosing.iter().skip(1) {
        let shared = common.iter().zip(parts).take_while(|(a, b)| a == b).count();
        common.truncate(shared);
    }
    // The innermost class enclosing them all.
    while !common.is_empty() {
        let class = common.join(".");
        if is_class(&class) {
            return format!("{module}.{class}.*");
        }
        common.pop();
    }
    module.to_owned()
}

/// The candidates of the project `index` analyzes, the census's (judged by the catalog `kb`),
/// ranked and capped: what `cfg` and the rules `current` ignores leave to propose. `tests`: the
/// files holding test code ([`heki_effect::code_kind::is_test_module`]: the test files), which no
/// contract is drawn from and no effect boundary covers: a boundary is about the program's
/// layers. `apart`: those files and the files of samples and vendored code (docs/recommend.md,
/// "Code heki cannot see into"), which no contract is drawn from either and no effect boundary
/// covers: they are not the program's code. A module whose name a pattern cannot spell ([`names_module_literally`]) gets no
/// candidate either. An ownership candidate is judged by the accesses of its class's family (the
/// class and its project subclasses), which its target covers.
pub(super) fn generate(
    index: &ProjectIndex,
    kb: &EffectiveEcosystemKb,
    cfg: &HekiConfig,
    declared: &Declared,
    current: &RuleSelection,
    (tests, apart): (&FxHashSet<&Path>, &FxHashSet<&Path>),
) -> Generated {
    let ignored: Vec<ContractKind> = ContractKind::ALL
        .into_iter()
        .filter(|k| current.is_ignored(k.rule()))
        .collect();
    let proposes = |kind| !ignored.contains(&kind);
    let strict_ignored: Vec<ContractKind> = ContractKind::ALL
        .into_iter()
        .filter(|k| proposes(*k) && k.strict_rule().is_some_and(|r| current.is_ignored(r)))
        .collect();
    let decls = index.project_decls();
    let census = Census::of(index, &decls, kb);
    let class_modules: FxHashMap<&str, &[&str]> = (census.classes.iter())
        .map(|c| (c.class, c.modules.as_slice()))
        .collect();
    let mut by_class: FxHashMap<&str, Vec<&AttributeUse<'_>>> = FxHashMap::default();
    let mut by_attribute: FxHashMap<(&str, &str), &AttributeUse<'_>> = FxHashMap::default();
    for a in &census.attributes {
        by_class.entry(a.class).or_default().push(a);
        by_attribute.insert((a.class, a.attr), a);
    }
    let mut families: FxHashMap<&str, Vec<String>> = FxHashMap::default();
    // By kind, and for `effect-boundaries` by family: each has its own places in the trial.
    let mut by_kind: BTreeMap<(ContractKind, Option<Wall>), Vec<Candidate>> = BTreeMap::new();
    let mut off_loop = 0;
    let mut environment_readers = (0, 0);
    // A protocol's member is no attribute of one class: the classes implementing it hold it.
    // A contract on test scaffolding (a recorder, a fake), or on code beside the program,
    // guards nothing of the program.
    let test_modules: FxHashSet<&str> = (census.modules.iter())
        .filter(|m| apart.contains(m.path))
        .map(|m| m.module)
        .collect();
    let attributes = (census.attributes.iter())
        .filter(|a| !decls.protocol_declares(a.class, a.attr))
        .filter_map(|a| Some((a, decls.class_qualname(a.class)?)));
    for (attribute, qualname) in attributes {
        let (class, attr) = (attribute.class, attribute.attr);
        let module = &class[..class.len() - qualname.len() - 1];
        if test_modules.contains(module) || !names_module_literally(module) {
            continue;
        }
        let family_classes = families
            .entry(class)
            .or_insert_with(|| family_of(&decls, class));
        let family: Vec<&AttributeUse<'_>> = (family_classes.iter())
            .filter_map(|c| by_attribute.get(&(c.as_str(), attr)).copied())
            .collect();
        let site = (&decls, module, qualname);
        if proposes(ContractKind::WriteOwners) && !declared.owns_writes(class, attr) {
            by_kind
                .entry((ContractKind::WriteOwners, None))
                .or_default()
                .extend(write_owner(site, attribute, &family, tests));
        }
        if proposes(ContractKind::ReadOwners)
            && is_private_attribute(attr)
            && !declared.owns_reads(class, attr)
        {
            by_kind
                .entry((ContractKind::ReadOwners, None))
                .or_default()
                .extend(read_owner(site, attribute, &family, &class_modules, tests));
        }
    }
    if proposes(ContractKind::CallOwners) {
        let calls = Calls {
            index,
            decls: &decls,
            class_modules: &class_modules,
            declared,
            tests,
            test_modules: &test_modules,
        };
        let candidates = calls.candidates(&census.mutators(&decls));
        by_kind.insert((ContractKind::CallOwners, None), candidates);
    }
    if proposes(ContractKind::EffectBoundaries) {
        let modules: Vec<&ModuleUse<'_>> = (census.modules.iter())
            .filter(|m| !apart.contains(m.path))
            .collect();
        let on_event_loop = index.blind_spot_reach().on_event_loop;
        let walls = Walls {
            index,
            modules: &modules,
            test_modules: &test_modules,
            declared,
        };
        let (candidates, off) = walls.blocking(&on_event_loop);
        by_kind.insert(
            (ContractKind::EffectBoundaries, Some(Wall::Blocking)),
            candidates,
        );
        off_loop = off;
        let (candidates, readers) = walls.environment();
        by_kind.insert(
            (ContractKind::EffectBoundaries, Some(Wall::Environment)),
            candidates,
        );
        environment_readers = readers;
    }
    let mut out = Generated {
        ignored,
        strict_ignored,
        off_loop,
        environment_readers,
        ..Generated::default()
    };
    let mut taken_of: FxHashMap<ContractKind, FxHashSet<String>> = FxHashMap::default();
    for ((kind, wall), mut candidates) in by_kind {
        candidates.sort_by(|a, b| (a.rank, &a.shown).cmp(&(b.rank, &b.shown)));
        let cap = match kind {
            ContractKind::WriteOwners => MAX_CANDIDATES.saturating_sub(cfg.write_owners.len()),
            _ => MAX_CANDIDATES,
        };
        let left = take_places(&mut candidates, cap);
        if left > 0 {
            out.not_tried.push(NotTried {
                kind,
                forbid: wall.map(|w| vec![w.forbid().to_owned()]),
                tried: candidates.len(),
                candidates: left,
            });
        }
        let taken = taken_of
            .entry(kind)
            .or_insert_with(|| kind.names_in(cfg).into_iter().map(str::to_owned).collect());
        for mut candidate in candidates {
            let name = unique_name(taken, &candidate.name, &candidate.full_name);
            candidate.entry.set_name(name);
            candidate.entry.set_stance();
            if let Some((class, _, ancestors)) = &mut candidate.attribute {
                *ancestors = decls.ancestors_of(class);
                if !out.classes.contains_key(class.as_str()) {
                    let family = &families[class.as_str()];
                    let facts = class_facts(&decls, class, family, &by_class);
                    out.classes.insert(class.clone(), facts);
                }
            }
            out.candidates.push(candidate);
        }
    }
    out
}

/// Keep the candidates of the first `cap` places, in their order, and say how many are left: a
/// candidate takes a place of its own, but those of one class's `call-owners` candidates take one
/// together, as the class's methods are tried together.
fn take_places(candidates: &mut Vec<Candidate>, cap: usize) -> usize {
    let mut classes: Vec<String> = Vec::new();
    let mut places = 0;
    let mut left = 0;
    candidates.retain(|c| {
        let taken = match c.class_called() {
            Some(class) if classes.iter().any(|t| t == class) => true,
            Some(class) if places < cap => {
                classes.push(class.to_owned());
                places += 1;
                true
            }
            None if places < cap => {
                places += 1;
                true
            }
            _ => false,
        };
        left += usize::from(!taken);
        taken
    });
    left
}

/// The project class `class` and its project subclasses, by their fully qualified names.
fn family_of(decls: &ProjectDecls, class: &str) -> Vec<String> {
    std::iter::once(class.to_owned())
        .chain(decls.subclasses_of(class, Asker::Tests))
        .collect()
}

/// What a pattern on `class` (fully qualified; `family` it and its subclasses) names, from the
/// census's attributes `by_class`. The family's member names are read after the contract trial
/// ([`Generated::read_members`]). A function of test code is never in a block's owner module,
/// so only `own-receiver = "allow"` can allow its accesses.
fn class_facts(
    decls: &ProjectDecls,
    class: &str,
    family: &[String],
    by_class: &FxHashMap<&str, Vec<&AttributeUse<'_>>>,
) -> ClassFacts {
    let qualname = decls.class_qualname(class).unwrap_or(class);
    let uses: Vec<&AttributeUse<'_>> = (family.iter())
        .filter_map(|c| by_class.get(c.as_str()))
        .flatten()
        .copied()
        .collect();
    let writers = (uses.iter())
        .flat_map(|a| &a.writers)
        .filter(|w| !w.fresh)
        .map(|w| (&w.accesses, &w.chains[..]));
    let private_readers = (uses.iter())
        .filter(|a| is_private_attribute(a.attr))
        .flat_map(|a| &a.readers)
        .map(|a| (a, ITSELF));
    ClassFacts {
        module: class[..class.len() - qualname.len() - 1].to_owned(),
        qualname: qualname.to_owned(),
        classes: family.to_vec(),
        writers: by_function(writers),
        private_readers: by_function(private_readers),
    }
}

/// `accesses` by function, each through its own receiver only when all of them are.
fn by_function<'a, 'i: 'a>(accesses: impl Iterator<Item = Judged<'a, 'i>>) -> Vec<Access> {
    let mut by_function: BTreeMap<&FuncKey, Access> = BTreeMap::new();
    for (a, chains) in accesses {
        let access = by_function.entry(a.function).or_insert_with(|| Access {
            function: a.function.clone(),
            own_receiver: true,
            chains: Vec::new(),
        });
        access.own_receiver &= a.own_receiver;
        for chain in chains {
            let chain: Vec<FuncKey> = chain.iter().map(|&(f, _)| f.clone()).collect();
            if !access.chains.contains(&chain) {
                access.chains.push(chain);
            }
        }
    }
    by_function.into_values().collect()
}

/// `name`, or `full_name` when the configuration or another candidate has a contract of that
/// name, numbered past that.
fn unique_name(taken: &mut FxHashSet<String>, name: &str, full_name: &str) -> String {
    let mut chosen = [name, full_name]
        .into_iter()
        .find(|n| !taken.contains(*n))
        .map(str::to_owned);
    let mut n = 2;
    while chosen.is_none() {
        let numbered = format!("{full_name} ({n})");
        if !taken.contains(&numbered) {
            chosen = Some(numbered);
        }
        n += 1;
    }
    let chosen = chosen.expect("a free name was found");
    taken.insert(chosen.clone());
    chosen
}

/// The project declarations, a class's module, and its qualified name within it.
type ClassSite<'s> = (&'s ProjectDecls, &'s str, &'s str);

/// Who accesses an attribute's family besides its objects' construction, as an ownership entry
/// allows them.
struct Owners<'i> {
    /// The module whose functions the entry allows, with the qualified names of those of them
    /// accessing the attribute; `None` when it allows none: only construction and, with
    /// `own_receiver`, methods through their own receiver access it.
    module: Option<(&'i str, Vec<&'i str>)>,
    /// The methods accessing it only through their own receiver outside `module`: with one, the
    /// entry sets `own-receiver = "allow"`.
    through_self: BTreeSet<&'i FuncKey>,
    /// The function standing for each access, sorted: the outermost on its chain that `module`
    /// holds, else the accessing function.
    functions: BTreeSet<&'i FuncKey>,
}

impl Owners<'_> {
    /// The entry's allowed functions: the smallest pattern naming those of `module`.
    fn allowed(&self, decls: &ProjectDecls) -> Vec<String> {
        (self.module.iter())
            .map(|(module, qualnames)| {
                let is_class = |q: &str| decls.class_qualname(&format!("{module}.{q}")).is_some();
                allowed_pattern(module, qualnames, is_class)
            })
            .collect()
    }

    fn own_receiver(&self) -> Option<String> {
        (!self.through_self.is_empty()).then(|| "allow".to_owned())
    }

    /// [`Seen::through_self`].
    fn through_self(&self) -> BTreeSet<String> {
        self.through_self.iter().map(|f| f.fqn()).collect()
    }
}

/// One function's accesses of an attribute's family, with the chain of each ([`Chain`]): the
/// contracts allow an access when any function on its chain is allowed.
type Judged<'a, 'i> = (&'a Accesses<'i>, &'a [Chain<'i>]);

/// The chains of accesses the function makes itself (reads, calls).
const ITSELF: &[Chain<'static>] = &[Vec::new()];

/// The owners of `accesses` (each function's accesses of an attribute's family), `home` the
/// module of its class: a module with a function on the chain of every access not only through
/// its own receiver ([`Judged`]), `home` when it is one, else the module of the outermost such
/// function, or without such accesses `home` when another accesses it there, else the one module
/// of the others.
/// `None` when no entry allows them: such accesses with no module on all their chains, or only
/// test code on a chain, which never defines an owner (its access would be a report of the
/// contract), or an owner module a pattern cannot spell.
fn owners_of<'i>(
    accesses: &[Judged<'_, 'i>],
    home: &'i str,
    tests: &FxHashSet<&Path>,
) -> Option<Owners<'i>> {
    // The functions on the chain of each access that an entry can allow, outermost first.
    let allowable = |&(a, chains): &Judged<'_, 'i>| -> Vec<Vec<&'i FuncKey>> {
        (chains.iter())
            .map(|chain| {
                (std::iter::once((a.function, a.path)).chain(chain.iter().copied()))
                    .filter(|(_, path)| !tests.contains(path))
                    .map(|(f, _)| f)
                    .collect()
            })
            .collect()
    };
    fn in_module<'i>(chain: &[&'i FuncKey], m: &str) -> Option<&'i FuncKey> {
        chain.iter().find(|f| f.module == m).copied()
    }
    let direct: Vec<Vec<&'i FuncKey>> = (accesses.iter())
        .filter(|(a, _)| !a.own_receiver)
        .flat_map(allowable)
        .collect();
    let program: Vec<&Accesses<'i>> = (accesses.iter())
        .map(|&(a, _)| a)
        .filter(|a| !tests.contains(a.path))
        .collect();
    let module = if !direct.is_empty() {
        let covers = |m: &str| direct.iter().all(|c| in_module(c, m).is_some());
        let outermost = || {
            (direct.iter().flatten())
                .map(|f| f.module.as_str())
                .find(|m| covers(m))
        };
        Some(if covers(home) { home } else { outermost()? })
    } else if program.iter().any(|a| a.function.module == home) {
        Some(home)
    } else {
        let first = program.first().map(|a| a.function.module.as_str());
        first.filter(|&m| program.iter().all(|a| a.function.module == m))
    };
    if module.is_some_and(|m| !names_module_literally(m)) {
        return None;
    }
    let mut through_self = BTreeSet::new();
    let mut functions = BTreeSet::new();
    let mut qualnames = Vec::new();
    for access in accesses {
        for chain in allowable(access) {
            match module.and_then(|m| in_module(&chain, m)) {
                Some(f) => {
                    qualnames.push(f.qualname.as_str());
                    functions.insert(f);
                }
                None => {
                    through_self.insert(access.0.function);
                    functions.insert(access.0.function);
                }
            }
        }
    }
    Some(Owners {
        module: module.map(|m| (m, qualnames)),
        through_self,
        functions,
    })
}

/// A `write-owners` candidate for `attribute`, `family` the uses of its name by the class and its
/// project subclasses: written after construction by functions of one module only (methods
/// through their own receiver may be anywhere), or only while its objects are constructed
/// (`allowed-writers = []`), and read in at least [`MIN_AUDIENCE`] other modules.
fn write_owner(
    (decls, module, qualname): ClassSite<'_>,
    attribute: &AttributeUse<'_>,
    family: &[&AttributeUse<'_>],
    tests: &FxHashSet<&Path>,
) -> Option<Candidate> {
    if (family.iter()).all(|a| a.writers.is_empty() && a.initializers.is_empty()) {
        return None;
    }
    // A factory filling the object it constructs writes it while it is constructed: the
    // contracts allow it (`fresh-objects = "allow"`).
    let judged: Vec<Judged<'_, '_>> = (family.iter())
        .flat_map(|a| &a.writers)
        .filter(|w| !w.fresh)
        .map(|w| (&w.accesses, &w.chains[..]))
        .collect();
    let owners = owners_of(&judged, module, tests)?;
    let owner: &str = owners.module.as_ref().map_or(module, |(m, _)| *m);
    let audience: BTreeSet<&str> = (family.iter())
        .flat_map(|a| &a.readers)
        .map(|r| r.function.module.as_str())
        .filter(|m| *m != owner)
        .collect();
    if audience.len() < MIN_AUDIENCE {
        return None;
    }
    let attr = attribute.attr;
    let target = format!("{module}.{qualname}.{attr}");
    let in_place = (family.iter())
        .flat_map(|a| &a.writers)
        .any(|w| !w.fresh && w.in_place);
    let mut modules: BTreeSet<String> = (owners.functions.iter())
        .map(|f| f.module.clone())
        .collect();
    if modules.is_empty() {
        modules.insert(module.to_owned());
    }
    Some(Candidate {
        entry: Entry::Write(WriteOwnerRule {
            targets: vec![target.clone().into()],
            allowed_writers: owners.allowed(decls).into_iter().map(Into::into).collect(),
            own_receiver: owners.own_receiver(),
            ..WriteOwnerRule::default()
        }),
        name: format!("{qualname}.{attr} writers"),
        full_name: format!("{target} writers"),
        module: module.to_owned(),
        seen: Seen {
            functions: owners.functions.iter().map(|f| f.fqn()).collect(),
            modules,
            audience: audience.iter().map(|m| (*m).to_owned()).collect(),
            in_place,
            unseen: BTreeSet::new(),
            through_self: owners.through_self(),
        },
        attribute: Some((attribute.class.to_owned(), attr.to_owned(), Vec::new())),
        method: None,
        shared: None,
        rank: (!in_place, Reverse(audience.len()), Reverse(0)),
        shown: target,
    })
}

/// A `read-owners` candidate for the private `attribute`, `family` the uses of its name by the
/// class and its project subclasses: read only by functions of its class's module (methods
/// through their own receiver may be anywhere), the class used in at least
/// [`MIN_CLASS_MODULES`] modules.
fn read_owner(
    (decls, module, qualname): ClassSite<'_>,
    attribute: &AttributeUse<'_>,
    family: &[&AttributeUse<'_>],
    class_modules: &FxHashMap<&str, &[&str]>,
    tests: &FxHashSet<&Path>,
) -> Option<Candidate> {
    let readers: Vec<Judged<'_, '_>> = (family.iter())
        .flat_map(|a| &a.readers)
        .map(|a| (a, ITSELF))
        .collect();
    if readers.is_empty() {
        return None;
    }
    let owners = owners_of(&readers, module, tests)?;
    if owners.module.as_ref().map(|(m, _)| *m) != Some(module) {
        return None;
    }
    let used_in = class_modules.get(attribute.class).copied().unwrap_or(&[]);
    let audience: Vec<&str> = used_in.iter().copied().filter(|m| *m != module).collect();
    if used_in.len() < MIN_CLASS_MODULES || audience.is_empty() {
        return None;
    }
    let attr = attribute.attr;
    let target = format!("{module}.{qualname}.{attr}");
    Some(Candidate {
        entry: Entry::Read(ReadOwnerRule {
            targets: vec![target.clone().into()],
            allowed_readers: owners.allowed(decls).into_iter().map(Into::into).collect(),
            own_receiver: owners.own_receiver(),
            ..ReadOwnerRule::default()
        }),
        name: format!("{qualname}.{attr} readers"),
        full_name: format!("{target} readers"),
        module: module.to_owned(),
        seen: Seen {
            functions: readers.iter().map(|(r, _)| r.function.fqn()).collect(),
            modules: (readers.iter())
                .map(|(r, _)| r.function.module.clone())
                .collect(),
            audience: audience.iter().map(|m| (*m).to_owned()).collect(),
            in_place: false,
            unseen: BTreeSet::new(),
            through_self: owners.through_self(),
        },
        attribute: Some((attribute.class.to_owned(), attr.to_owned(), Vec::new())),
        method: None,
        shared: None,
        rank: (false, Reverse(audience.len()), Reverse(0)),
        shown: target,
    })
}

/// What the `call-owners` candidates are drawn from: the methods of each project class that
/// change their object ([`Census::mutators`]), the classes' modules ([`ClassUse`]), and the calls
/// heki resolves to them.
struct Calls<'a> {
    index: &'a ProjectIndex,
    decls: &'a ProjectDecls,
    class_modules: &'a FxHashMap<&'a str, &'a [&'a str]>,
    declared: &'a Declared,
    /// The files holding test code, and the modules of those and of the code beside the program.
    tests: &'a FxHashSet<&'a Path>,
    test_modules: &'a FxHashSet<&'a str>,
}

impl<'a> Calls<'a> {
    /// A `call-owners` candidate for each method of a class used in at least
    /// [`MIN_CLASS_MODULES`] modules that changes its object, that a call resolves to, and that
    /// only functions of its class's module call, but for methods calling it through their own
    /// receiver (a subclass's `self.add(x)`), which may be anywhere. The candidates of one class
    /// allow the same callers: the smallest of `module.Class.*` and `module` naming every
    /// function calling one of them there, and `own-receiver = "allow"` when a method calls one
    /// through its own receiver from elsewhere. A method a configured target names is left out.
    fn candidates(&self, mutators: &BTreeMap<&'a str, Vec<&'a FuncKey>>) -> Vec<Candidate> {
        // A method is defined in the module of its class.
        let mut class_of: FxHashMap<&'a FuncKey, &'a str> = FxHashMap::default();
        for (&class, methods) in mutators {
            for &method in methods {
                let module = method.module.as_str();
                if !self.test_modules.contains(module)
                    && names_module_literally(module)
                    && !self.declared.owns_calls(method)
                {
                    class_of.insert(method, class);
                }
            }
        }
        // Each method's calls, one per call site, by the function making it.
        let mut calls: FxHashMap<&'a FuncKey, Vec<Accesses<'a>>> = FxHashMap::default();
        for file in self.index.files.values() {
            for site in &file.call_sites {
                for callee in site.project_callees() {
                    let Some((&method, _)) = class_of.get_key_value(&callee.callee) else {
                        continue;
                    };
                    let caller = self.index.owner_at(&site.caller, site.span);
                    // A private helper's calls are judged at its callers, on whatever object
                    // they call it: its call through its own receiver is a call from where it is.
                    let binds = (self.decls.function_decl(caller)).is_some_and(binds_receiver)
                        && !delegates_to_callers(&caller.qualname);
                    calls.entry(method).or_default().push(Accesses {
                        function: caller,
                        path: file.path.as_path(),
                        first: site.span,
                        sites: 1,
                        own_receiver: binds && site.recv_is_self,
                    });
                }
            }
        }
        let mut by_class: BTreeMap<&str, Vec<(&FuncKey, Vec<Accesses<'a>>)>> = BTreeMap::new();
        for (method, calls) in calls {
            by_class
                .entry(class_of[method])
                .or_default()
                .push((method, calls));
        }
        let mut out = Vec::new();
        for (class, mut methods) in by_class {
            let module = methods[0].0.module.as_str();
            let used_in = self.class_modules.get(class).copied().unwrap_or(&[]);
            let audience: Vec<&str> = used_in.iter().copied().filter(|m| *m != module).collect();
            if used_in.len() < MIN_CLASS_MODULES || audience.is_empty() {
                continue;
            }
            // A call in another module or in test code, but through the caller's own receiver,
            // would be a report of the contract.
            methods.retain(|(_, calls)| {
                (calls.iter()).all(|c| {
                    c.own_receiver || c.function.module == module && !self.tests.contains(c.path)
                })
            });
            if methods.is_empty() {
                continue;
            }
            methods.sort_by(|a, b| a.0.cmp(b.0));
            let every_call: Vec<&Accesses<'_>> = methods.iter().flat_map(|(_, c)| c).collect();
            // Methods only calling them through their own receiver from one other module would
            // make that module the owner.
            let judged: Vec<Judged<'_, '_>> = every_call.iter().map(|&c| (c, ITSELF)).collect();
            let owners = owners_of(&judged, module, self.tests)
                .filter(|o| o.module.as_ref().is_some_and(|(m, _)| *m == module));
            let Some(owners) = owners else { continue };
            let allowed: Vec<FunctionEntry> = (owners.allowed(self.decls).into_iter())
                .map(Into::into)
                .collect();
            let callers: BTreeSet<&FuncKey> = every_call.iter().map(|c| c.function).collect();
            let rank = (
                false,
                Reverse(methods.len() * callers.len()),
                Reverse(methods.len()),
            );
            for (method, calls) in methods {
                let target = format!("{module}.{}", method.qualname);
                let name = method.qualname.rsplit('.').next().unwrap_or_default();
                out.push(Candidate {
                    entry: Entry::Call(CallOwnerRule {
                        targets: vec![target.clone().into()],
                        allowed_callers: allowed.clone(),
                        own_receiver: owners.own_receiver(),
                        ..CallOwnerRule::default()
                    }),
                    name: format!("{} callers", method.qualname),
                    full_name: format!("{target} callers"),
                    module: module.to_owned(),
                    seen: Seen {
                        functions: calls.iter().map(|c| c.function.fqn()).collect(),
                        modules: calls.iter().map(|c| c.function.module.clone()).collect(),
                        audience: audience.iter().map(|m| (*m).to_owned()).collect(),
                        in_place: false,
                        unseen: BTreeSet::new(),
                        through_self: owners.through_self(),
                    },
                    attribute: None,
                    method: Some((class.to_owned(), name.to_owned())),
                    shared: None,
                    rank,
                    shown: target,
                });
            }
        }
        out
    }
}

/// What the `effect-boundaries` candidates are drawn from: the modules of the program's code
/// (`modules`, without the modules holding test code, `test_modules`), the calls between them,
/// and the boundaries the configuration declares.
struct Walls<'a> {
    index: &'a ProjectIndex,
    modules: &'a [&'a ModuleUse<'a>],
    test_modules: &'a FxHashSet<&'a str>,
    declared: &'a Declared,
}

impl Wall {
    /// The family a boundary's `forbid` is of.
    fn of(boundary: &EffectBoundaryRule) -> Option<Self> {
        (Self::ALL.into_iter()).find(|w| boundary.forbid.iter().any(|t| t == w.forbid()))
    }

    /// What a boundary of the family keeps out, as its name says it.
    fn without(self) -> &'static str {
        match self {
            Self::Blocking => "blocking calls",
            Self::Environment => "environment reads",
        }
    }

    /// What a boundary of the family keeps, and how a change crossing it keeps it instead, as
    /// the start of its `message`.
    fn message(self) -> &'static str {
        match self {
            Self::Blocking => {
                "no function here reaches a blocking call: await an async client or move the call \
                 out of these modules"
            }
            Self::Environment => {
                "no function here reads the environment it runs in: pass the value in as an \
                 argument"
            }
        }
    }
}

/// Whether `function` is a module body (`<module>`), which a scope names only by that name.
fn is_module_body(function: &FuncKey) -> bool {
    function.qualname == "<module>"
}

/// Whether the body of module `m` reaches no read of the environment as the module is imported:
/// a wall against reading it holds the body too ([`scope_patterns`]).
fn body_reads_no_environment(m: &&ModuleUse<'_>) -> bool {
    !m.environment.iter().any(|f| is_module_body(f))
}

/// Whether the body of module `m` reaches no blocking call as the module is imported: a wall
/// against blocking calls holds the body too ([`scope_patterns`]).
fn body_reaches_no_blocking_call(m: &&ModuleUse<'_>) -> bool {
    !m.body_blocking
}

impl<'a> Walls<'a> {
    /// The candidates forbidding every blocking effect ([`Self::scopes`]), none for a scope no
    /// function of which runs on an event loop (`on_event_loop`): a wall against blocking calls
    /// guards an event loop. With them, how many modules those scopes held.
    fn blocking(&self, on_event_loop: &FxHashSet<FuncKey>) -> (Vec<Candidate>, usize) {
        let mut scopes = self.scopes(Wall::Blocking, |m| m.blocking.is_empty());
        let mut off_loop = 0;
        scopes.retain(|_, members| {
            let on_loop =
                (members.iter().flat_map(|m| &m.functions)).any(|f| on_event_loop.contains(*f));
            if !on_loop {
                off_loop += members.len();
            }
            on_loop
        });
        (self.candidates(Wall::Blocking, scopes), off_loop)
    }

    /// The candidates forbidding `reads-environment` ([`Self::scopes`]), around modules none of
    /// whose functions reaches a read of the environment, with the bodies of those whose body
    /// reaches none ([`body_patterns`]). None when no module of the program's code reaches one:
    /// such a wall would keep nothing apart. With them, the functions reaching one, module bodies
    /// included, and the modules defining them.
    fn environment(&self) -> (Vec<Candidate>, (usize, usize)) {
        let readers: Vec<&ModuleUse<'_>> = (self.modules.iter().copied())
            .filter(|m| !m.environment.is_empty())
            .collect();
        let functions = (readers.iter().flat_map(|m| &m.environment))
            .filter(|f| is_module_body(f) || !is_synthetic(f))
            .count();
        if readers.is_empty() {
            return (Vec::new(), (0, 0));
        }
        let scopes = self.scopes(Wall::Environment, |m| {
            m.environment.iter().all(|f| is_module_body(f))
        });
        (
            self.candidates(Wall::Environment, scopes),
            (functions, readers.len()),
        )
    }

    /// The scopes of `wall`'s candidates: each module whose functions are `clear` of its
    /// effects, a package whose every module is as one scope, with at least
    /// [`MIN_SCOPE_FUNCTIONS`] functions. No scope holds a module a declared boundary forbidding
    /// those effects covers, one each function of which reaches code heki does not see, or one
    /// whose name a pattern cannot spell.
    fn scopes(
        &self,
        wall: Wall,
        clear: impl Fn(&ModuleUse<'_>) -> bool,
    ) -> BTreeMap<&'a str, Vec<&'a ModuleUse<'a>>> {
        // A module each function of which reaches code heki does not see gives no ground for the
        // claim: the wall would rest on nothing heki saw.
        let qualifies = |m: &ModuleUse<'_>| {
            clear(m)
                && (m.functions.is_empty()
                    || (m.functions.iter()).any(|f| m.unseen.binary_search(f).is_err()))
                && !m.functions.iter().any(|f| self.declared.bounds(wall, f))
                && names_module_literally(m.module)
        };
        // Per dotted prefix of a module name (the name itself included): the modules at or below
        // it, and how many of them qualify.
        let mut below: BTreeMap<&str, (usize, usize)> = BTreeMap::new();
        for m in self.modules {
            let ok = usize::from(qualifies(m));
            for (end, _) in m.module.match_indices('.').chain([(m.module.len(), "")]) {
                let counts = below.entry(&m.module[..end]).or_default();
                counts.0 += 1;
                counts.1 += ok;
            }
        }
        // Each qualifying module goes into the outermost package (two modules or more) whose every
        // module qualifies, or stands alone.
        let mut scopes: BTreeMap<&str, Vec<&ModuleUse<'_>>> = BTreeMap::new();
        for &m in self.modules.iter().filter(|m| qualifies(m)) {
            let package = (m.module.match_indices('.').map(|(end, _)| end))
                .chain([m.module.len()])
                .map(|end| &m.module[..end])
                .find(|p| matches!(below.get(p), Some(&(all, ok)) if all >= 2 && all == ok));
            scopes
                .entry(package.unwrap_or(m.module))
                .or_default()
                .push(m);
        }
        scopes.retain(|_, members| defined_functions(members).len() >= MIN_SCOPE_FUNCTIONS);
        scopes
    }

    /// The candidates of `wall` around `scopes`, ranked by their functions times the functions
    /// calling into them from outside.
    fn candidates(
        &self,
        wall: Wall,
        scopes: BTreeMap<&'a str, Vec<&'a ModuleUse<'a>>>,
    ) -> Vec<Candidate> {
        // The packages holding test code: a wildcard below one would cover the tests too.
        let holding_tests: FxHashSet<&str> = (self.test_modules.iter())
            .flat_map(|t| t.match_indices('.').map(|(end, _)| &t[..end]))
            .collect();
        // Who calls into each scope from outside it.
        let scope_of: FxHashMap<&FuncKey, usize> = (scopes.values().enumerate())
            .flat_map(|(s, members)| {
                members
                    .iter()
                    .flat_map(|m| &m.functions)
                    .map(move |f| (*f, s))
            })
            .collect();
        let mut callers: Vec<FxHashSet<&FuncKey>> =
            scopes.values().map(|_| FxHashSet::default()).collect();
        for file in self.index.files.values() {
            for site in &file.call_sites {
                let from = scope_of.get(&site.caller);
                for callee in site.project_callees() {
                    if let Some(&s) = scope_of.get(&callee.callee)
                        && from != Some(&s)
                    {
                        callers[s].insert(&site.caller);
                    }
                }
            }
        }
        let name = |scope: &str| format!("{scope} without {}", wall.without());
        scopes
            .into_iter()
            .zip(callers)
            .map(|((scope, members), callers)| {
                let holding = holding_tests.contains(scope);
                let bodies: fn(&&ModuleUse<'_>) -> bool = match wall {
                    Wall::Environment => body_reads_no_environment,
                    Wall::Blocking => body_reaches_no_blocking_call,
                };
                let patterns = scope_patterns(scope, &members, holding, bodies);
                let functions = defined_functions(&members);
                Candidate {
                    entry: Entry::Boundary(EffectBoundaryRule {
                        scopes: patterns.into_iter().map(ScopeEntry::Code).collect(),
                        forbid: vec![wall.forbid().to_owned()],
                        ..EffectBoundaryRule::default()
                    }),
                    name: name(scope),
                    full_name: name(scope),
                    module: scope.to_owned(),
                    seen: Seen {
                        functions: functions.iter().map(|f| f.fqn()).collect(),
                        modules: members.iter().map(|m| m.module.to_owned()).collect(),
                        audience: callers.iter().map(|c| c.module.clone()).collect(),
                        in_place: false,
                        // A body is inside a wall against reading the environment when it
                        // reads none, and inside no wall against blocking calls.
                        unseen: (members.iter())
                            .flat_map(|m| {
                                let body =
                                    wall == Wall::Environment && body_reads_no_environment(m);
                                (m.unseen.iter()).filter(move |f| body || !is_module_body(f))
                            })
                            .map(|f| f.fqn())
                            .collect(),
                        through_self: BTreeSet::new(),
                    },
                    attribute: None,
                    method: None,
                    shared: None,
                    rank: (
                        false,
                        Reverse(functions.len() * callers.len()),
                        Reverse(functions.len()),
                    ),
                    shown: scope.to_owned(),
                }
            })
            .collect()
    }
}

/// `cfg` with every candidate declared after its own contracts, the ownership contracts with
/// `unresolved = "unique"`: the configuration of the contract trial.
pub(super) fn trial_config(cfg: &HekiConfig, generated: &Generated) -> HekiConfig {
    let mut trial = cfg.clone();
    for candidate in &generated.candidates {
        let mut entry = candidate.entry.clone();
        entry.set_unresolved(true);
        entry.declare_in(&mut trial);
    }
    trial
}

/// The rules the contract trial runs: those of the kinds it declares candidates of.
pub(super) fn trial_rules(generated: &Generated) -> Vec<&'static str> {
    let kinds: BTreeSet<ContractKind> = generated
        .candidates
        .iter()
        .map(|c| c.entry.kind())
        .collect();
    kinds
        .into_iter()
        .flat_map(|k| std::iter::once(k.rule()).chain(k.strict_rule()))
        .collect()
}

/// A candidate the contract trial kept, with the reports the trial made for it (and whether an
/// inline suppression dropped each).
#[derive(Debug, Clone)]
struct Kept<'d> {
    candidate: Candidate,
    confidence: Confidence,
    reports: Vec<(&'d Diagnostic, bool)>,
    trial: Trial,
}

/// Kept candidates of one kind whose entries differ only in their subjects (targets or scopes)
/// and names, as one entry.
#[derive(Debug, Clone)]
struct Block {
    entry: Entry,
    /// What the text calls each candidate, sorted.
    shown: Vec<String>,
    seen: Seen,
    trial: Trial,
    confidence: Confidence,
    /// [`ContractAdvice::shared_names`].
    shared: Vec<String>,
    caveats: Vec<String>,
    /// An ownership block's targets by the class they are of (fully qualified), each class
    /// with a pattern to try where the census sees no access of its family the block would not
    /// allow.
    classes: BTreeMap<String, Vec<String>>,
    /// The module of the targets, when the members share one.
    module: Option<String>,
    patterns: Vec<Pattern>,
    /// The order within the kind: the least first.
    rank: (bool, Reverse<usize>, Reverse<usize>),
    /// Why an ownership entry sets `unresolved = "ignore"`, which the comment after the key says.
    unresolved_note: Option<String>,
}

/// A class pattern tried in place of the targets of the class a block lists.
#[derive(Debug, Clone)]
struct Pattern {
    /// The class, fully qualified.
    class: String,
    text: String,
    replaces: Vec<String>,
    /// The class and its project subclasses, fully qualified.
    classes: Vec<String>,
    kept: bool,
    trial: Trial,
}

impl Pattern {
    /// Whether the pattern of a `kind` block names what the ownership target `target`
    /// (`module:Class.attr`) names.
    fn names_target(&self, kind: ContractKind, target: &str) -> bool {
        names_attribute_of(kind, &self.classes, &target.replacen(':', ".", 1))
    }
}

/// Whether a class pattern of a `kind` block on the classes `classes` names `member`, an
/// attribute of one of them named as they are (`Class.attr`): any for `write-owners`, a private
/// one for `read-owners`.
fn names_attribute_of(kind: ContractKind, classes: &[String], member: &str) -> bool {
    classes.iter().any(|class| {
        (member.strip_prefix(class.as_str()))
            .and_then(|rest| rest.strip_prefix('.'))
            .is_some_and(|attr| {
                !attr.contains('.')
                    && (kind != ContractKind::ReadOwners || is_private_attribute(attr))
            })
    })
}

/// Section 3: the blocks the report shows, the candidates the trial rejected, and what was not
/// tried or not shown.
#[derive(Debug, Default)]
pub(super) struct Section {
    /// By kind, then by rank within it.
    blocks: Vec<Block>,
    pub rejected: Vec<RejectedContract>,
    pub not_tried: Vec<NotTried>,
    pub not_shown: Vec<NotShown>,
    pub blockers: ContractBlockers,
    ignored: Vec<ContractKind>,
    /// [`Generated::off_loop`].
    off_loop: usize,
    /// [`Generated::environment_readers`].
    environment_readers: (usize, usize),
}

/// Where each report a run made belongs: the candidates `entries` (in the order they are
/// declared, after `cfg`'s own contracts of their kind), by the contracts it is of.
fn attribute_reports<'d>(
    cfg: &HekiConfig,
    entries: &[&Entry],
    kept: &'d [Diagnostic],
    suppressed: &'d [Diagnostic],
) -> Vec<Vec<(&'d Diagnostic, bool)>> {
    let mut place: FxHashMap<(ContractKind, usize), usize> = FxHashMap::default();
    let mut next: FxHashMap<ContractKind, usize> = FxHashMap::default();
    for (i, entry) in entries.iter().enumerate() {
        let kind = entry.kind();
        let at = next.entry(kind).or_insert_with(|| kind.declared_in(cfg));
        place.insert((kind, *at), i);
        *at += 1;
    }
    let mut out = vec![Vec::new(); entries.len()];
    let reports = (kept.iter().map(|d| (d, false)))
        .chain(suppressed.iter().map(|d| (d, true)))
        .filter_map(|(d, dropped)| Some((d, dropped, ContractKind::of_rule(&d.rule_code)?)));
    for (d, dropped, kind) in reports {
        for &p in &d.contracts {
            if let Some(&i) = usize::try_from(p).ok().and_then(|p| place.get(&(kind, p))) {
                out[i].push((d, dropped));
            }
        }
    }
    out
}

/// The `scopes` of a boundary around `members`, the modules at or below `scope`: `scope.*`, the
/// package with every module below it and their bodies, also those added later, or, when test
/// code lives below the package, the package and each member by its name, which names its own
/// code and not its submodules. `bodies` says whether a member's body keeps the wall: a body that
/// does what the wall forbids (reads the environment, or blocks as the module is imported) is
/// left out by the `exclude` of a function table (`{ modules = ["pkg.*"], exclude =
/// ["pkg.settings.<module>"] }`), which keeps the functions added to its module later inside.
fn scope_patterns(
    scope: &str,
    members: &[&ModuleUse<'_>],
    holding_tests: bool,
    bodies: fn(&&ModuleUse<'_>) -> bool,
) -> Vec<FunctionEntry> {
    let modules: Vec<String> = if holding_tests {
        let below = (members.iter().map(|m| m.module)).filter(|&module| module != scope);
        std::iter::once(scope)
            .chain(below)
            .map(str::to_owned)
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
        return modules.into_iter().map(FunctionEntry::from).collect();
    }
    let table = FunctionTable::of_modules(&modules, &bodies_out);
    vec![FunctionEntry::Table(Box::new(table))]
}

/// The trial of a candidate of `kind` from the reports a run attributes to it.
fn tally(
    kind: ContractKind,
    reports: &[(&Diagnostic, bool)],
    shown: &dyn Fn(&Path) -> String,
) -> Trial {
    let mut trial = Trial::of(kind);
    for &(d, suppressed) in reports {
        if suppressed {
            trial.suppressed += 1;
            continue;
        }
        *trial.reports.entry(d.rule_code.clone()).or_default() += 1;
        if trial.examples.len() < MAX_LISTED {
            trial.examples.push(TrialReport {
                rule: d.rule_code.clone(),
                path: shown(&d.path),
                line: d.line,
                message: d.message.as_str().to_owned(),
            });
        }
    }
    trial
}

/// Why a candidate or a block of `kind` may not see all it is about, each a reason it is
/// medium: `unresolved` accesses on objects of unknown class its trial reported, reports of its
/// trial an inline suppression dropped (`suppressed`), `unseen` scope functions reaching code
/// heki does not see, and the Python files below the project root left out, and how many heki
/// could not read or parse (`unanalyzed`).
fn doubts(
    kind: ContractKind,
    trial: &Trial,
    unseen: usize,
    (left_out, unparsed): (&LeftOut, usize),
) -> Vec<Doubt> {
    let strict = kind.strict_rule().unwrap_or_default();
    let unresolved = trial.reports_of(Some(strict));
    let suppressed = trial.suppressed;
    let [_, access, _] = kind.verbs();
    let unseen_ones = |why: &str| format!("heki may not see every {access}: {why}");
    let mut doubts = Vec::new();
    if unresolved > 0 {
        let first = (trial.examples.iter())
            .find(|e| e.rule == strict)
            .map(|e| (e.path.as_str(), e.line));
        doubts.push(Doubt {
            caveat: format!(
                "{strict} reports {unresolved} access(es) on objects of unknown class: heki \
                 cannot tell whether they are of a target, so the entry sets unresolved = \
                 \"ignore\""
            ),
            note: unknown_class_note(kind, unresolved, first),
        });
    }
    if suppressed > 0 {
        doubts.push(Doubt {
            caveat: format!(
                "{suppressed} report(s) of the trial are suppressed inline, and each may be a \
                 crossing of the contract"
            ),
            note: unseen_ones(&format!("{suppressed} report(s) are suppressed inline")),
        });
    }
    if unseen > 0 {
        doubts.push(Doubt {
            caveat: format!("{unseen} function(s) of the scopes reach code heki does not see"),
            note: String::new(),
        });
    }
    if left_out.python_files > 0 {
        doubts.push(Doubt {
            caveat: "Python files below the project root were not analyzed: their accesses are \
                     not seen"
                .to_owned(),
            note: unseen_ones("Python files below the project root were not analyzed"),
        });
    } else if left_out.truncated {
        doubts.push(Doubt {
            caveat: "the count of the Python files below the project root stopped before the \
                     end: files it did not reach may be left out, and their accesses are not seen"
                .to_owned(),
            note: unseen_ones(
                "the count of the Python files below the project root stopped before the end",
            ),
        });
    }
    if unparsed > 0 {
        doubts.push(Doubt {
            caveat: format!(
                "{unparsed} Python file(s) heki could not read or parse: their accesses are not \
                 seen"
            ),
            note: unseen_ones(&format!(
                "{unparsed} Python file(s) could not be read or parsed"
            )),
        });
    }
    doubts
}

/// What keeps a candidate or a block from high confidence: a caveat of the report, and the note
/// the comment after `unresolved = "ignore"` writes of an ownership entry.
struct Doubt {
    caveat: String,
    note: String,
}

/// The comment after `unresolved = "ignore"` of an ownership entry of `kind` whose targets make
/// its rule of accesses on objects of unknown class report `count` of them, the first at
/// `first`: `1 write on an object of unknown class (MUT205): PATH:LINE`.
fn unknown_class_note(kind: ContractKind, count: usize, first: Option<(&str, u32)>) -> String {
    let [accesses, access, _] = kind.verbs();
    let strict = kind.strict_rule().unwrap_or_default();
    let (what, at) = if count == 1 {
        (format!("1 {access} on an object"), ": ")
    } else {
        (format!("{count} {accesses} on objects"), ", first at ")
    };
    let first = first.map_or_else(String::new, |(path, line)| format!("{at}{path}:{line}"));
    format!("{what} of unknown class ({strict}){first}")
}

/// `names` as a line lists them: the first [`MAX_SHARED_SHOWN`], then how many more.
fn listed_names(names: &[&str]) -> String {
    let listed = &names[..names.len().min(MAX_SHARED_SHOWN)];
    let mut text = listed.join(", ");
    if names.len() > listed.len() {
        write!(text, " and {} more", names.len() - listed.len()).expect("writing to a string");
    }
    text
}

/// What the text says of a block reporting the accesses on objects of unknown class whose
/// targets name `names` (sorted), which classes the targets do not cover have too
/// ([`MemberNames::others_have`]).
fn shared_line(names: &[String]) -> String {
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let what = if names.len() == 1 {
        "it"
    } else {
        "one of them"
    };
    format!(
        "other classes of the project have {} too: an access of {what} on an object of unknown \
         class is reported only where a caller passes an instance of the targets' classes",
        listed_names(&names)
    )
}

/// Why a block of `kind` whose targets (`targets`) name `shared` (sorted), names classes the
/// targets do not cover have too, wants a review before it is enabled, if it does: a public one
/// of them, or for `call-owners` a public method beside one, is often a name of a protocol or
/// of an API other code is meant to use, which a table on it would close.
fn shared_review(kind: ContractKind, shared: &[String], targets: &[String]) -> Option<String> {
    let public = |name: &&str| !name.starts_with('_');
    let names: Vec<&str> = shared.iter().map(String::as_str).filter(public).collect();
    if !names.is_empty() {
        let (are, it) = if names.len() == 1 {
            ("is", "it")
        } else {
            ("are", "them")
        };
        return Some(format!(
            "{} {are} public, and other classes of the project have {it} too: such a name is \
             often one of a protocol or of an API other code uses, so the table wants a review",
            listed_names(&names)
        ));
    }
    let methods: Vec<&str> = (targets.iter())
        .filter_map(|t| t.rsplit('.').next())
        .filter(public)
        .collect();
    (kind == ContractKind::CallOwners && !shared.is_empty() && !methods.is_empty()).then(|| {
        let shared: Vec<&str> = shared.iter().map(String::as_str).collect();
        format!(
            "other classes of the project have {} too, and the table names public methods ({}): \
             such a method is often one other code is meant to call, so the table wants a review",
            listed_names(&shared),
            listed_names(&methods)
        )
    })
}

/// Whether `trial`, what a run reported for `entry` as the block would declare it, rejects it: a
/// report under the contract's rule, or under the rule of the accesses it cannot tie to a class
/// while the entry reports them.
fn rejects(entry: &Entry, trial: &Trial) -> bool {
    let kind = entry.kind();
    trial.reports_of(Some(kind.rule())) > 0
        || entry.reports_unresolved() && trial.reports_of(kind.strict_rule()) > 0
}

/// Judge every candidate of `generated` by what the contract trial, a run of `cfg` with them
/// all declared ([`trial_config`]), reported (`kept` after inline suppressions, `suppressed`
/// dropped by them), and merge the kept ones into blocks. `unanalyzed`: the Python
/// files below the project root left out, and how many heki could not read or parse. `all`:
/// show every block, not the first [`MAX_BLOCKS_SHOWN`] of each kind.
pub(super) fn judge<'d>(
    generated: Generated,
    cfg: &HekiConfig,
    (kept, suppressed): (&'d [Diagnostic], &'d [Diagnostic]),
    unanalyzed: (&LeftOut, usize),
    shown: &dyn Fn(&Path) -> String,
    all: bool,
) -> Section {
    let Generated {
        candidates,
        not_tried,
        ignored,
        strict_ignored,
        classes,
        off_loop,
        environment_readers,
    } = generated;
    let entries: Vec<&Entry> = candidates.iter().map(|c| &c.entry).collect();
    let reports = attribute_reports(cfg, &entries, kept, suppressed);
    let mut section = Section {
        not_tried,
        ignored,
        off_loop,
        environment_readers,
        ..Section::default()
    };
    let mut kept_ones = Vec::new();
    for (candidate, reports) in candidates.into_iter().zip(reports) {
        let kind = candidate.entry.kind();
        let mut candidate = Kept {
            trial: tally(kind, &reports, shown),
            reports,
            candidate,
            confidence: Confidence::High,
        };
        candidate.weigh(unanalyzed, strict_ignored.contains(&kind));
        if rejects(&candidate.candidate.entry, &candidate.trial) {
            section.rejected.push(RejectedContract {
                kind,
                target: candidate.candidate.shown,
                entry: candidate.candidate.entry.keys(),
                run: RunLabel::ContractTrial,
                trial: candidate.trial,
            });
        } else {
            kept_ones.push(candidate);
        }
    }
    leave_out_covered(&mut kept_ones);
    let (blocks, blockers) = merge(kept_ones, unanalyzed, shown);
    section.blockers = blockers.shown(all);
    let mut shown_of_kind: BTreeMap<ContractKind, usize> = BTreeMap::new();
    for mut block in blocks {
        let kind = block.entry.kind();
        let shown = shown_of_kind.entry(kind).or_default();
        if all || *shown < MAX_BLOCKS_SHOWN {
            *shown += 1;
            block.propose_patterns(&classes);
            section.blocks.push(block);
            continue;
        }
        // The blocks are by kind, so the kind's count is the last one.
        if section.not_shown.last().is_none_or(|n| n.kind != kind) {
            section.not_shown.push(NotShown {
                kind,
                blocks: 0,
                candidates: 0,
            });
        }
        let not_shown = section.not_shown.last_mut().expect("the kind's count");
        not_shown.blocks += 1;
        not_shown.candidates += block.shown.len();
    }
    name_blocks(&mut section.blocks, cfg);
    section
}

/// Leave out an ownership candidate a kept candidate of a base class covers: a target of a class
/// covers its subclasses.
fn leave_out_covered(kept: &mut Vec<Kept<'_>>) {
    let covering: FxHashSet<(ContractKind, String, String)> = (kept.iter())
        .filter_map(|k| {
            let (class, attr, _) = k.candidate.attribute.as_ref()?;
            Some((k.candidate.entry.kind(), class.clone(), attr.clone()))
        })
        .collect();
    kept.retain(|k| {
        let kind = k.candidate.entry.kind();
        !(k.candidate.attribute.as_ref()).is_some_and(|(_, attr, ancestors)| {
            (ancestors.iter()).any(|base| covering.contains(&(kind, base.clone(), attr.clone())))
        })
    });
}

/// The sites keeping candidates at `unresolved = "ignore"`, while they are gathered: per report,
/// the candidates its trial attributed it to and the blocks they are in.
#[derive(Default)]
struct Blockers<'d> {
    by_report: FxHashMap<*const Diagnostic, (&'d Diagnostic, usize, BTreeSet<usize>)>,
    sorted: Vec<(String, u32, &'d Diagnostic, usize, usize)>,
}

impl<'d> Blockers<'d> {
    fn add(&mut self, d: &'d Diagnostic, block: usize) {
        let (_, candidates, blocks) = (self.by_report)
            .entry(std::ptr::from_ref(d))
            .or_insert_with(|| (d, 0, BTreeSet::new()));
        *candidates += 1;
        blocks.insert(block);
    }

    /// Sorted by the candidates each holds back, then by path and line.
    fn sort(&mut self, shown: &dyn Fn(&Path) -> String) {
        self.sorted = (self.by_report.values())
            .map(|(d, candidates, blocks)| (shown(&d.path), d.line, *d, *candidates, blocks.len()))
            .collect();
        self.sorted.sort_by(|a, b| {
            (Reverse(a.3), &a.0, a.1, &a.2.rule_code, a.2.column).cmp(&(
                Reverse(b.3),
                &b.0,
                b.1,
                &b.2.rule_code,
                b.2.column,
            ))
        });
    }

    /// The first [`MAX_BLOCKERS_SHOWN`], or with `all` up to [`MAX_LISTED`].
    fn shown(self, all: bool) -> ContractBlockers {
        let limit = if all { MAX_LISTED } else { MAX_BLOCKERS_SHOWN };
        let count = self.sorted.len();
        ContractBlockers {
            count,
            truncated: count > limit,
            items: (self.sorted.into_iter().take(limit))
                .map(|(path, line, d, candidates, blocks)| ContractBlocker {
                    rule: d.rule_code.clone(),
                    path,
                    line,
                    function: d.qualname.clone(),
                    message: d.message.as_str().to_owned(),
                    candidates,
                    blocks,
                })
                .collect(),
        }
    }
}

/// The kept candidates as blocks, ranked within each kind, and the sites of the accesses on
/// objects of unknown class their trials reported.
fn merge<'d>(
    kept: Vec<Kept<'d>>,
    unanalyzed: (&LeftOut, usize),
    shown: &dyn Fn(&Path) -> String,
) -> (Vec<Block>, Blockers<'d>) {
    let mut groups: BTreeMap<(ContractKind, String), Vec<Kept<'d>>> = BTreeMap::new();
    for k in kept {
        let key = (k.candidate.entry.kind(), k.candidate.entry.merge_key());
        groups.entry(key).or_default().push(k);
    }
    let mut blocks = Vec::new();
    let mut blockers = Blockers::default();
    for ((kind, _), mut members) in groups {
        members.sort_by(|a, b| a.candidate.shown.cmp(&b.candidate.shown));
        let index = blocks.len();
        for member in &members {
            for &(d, dropped) in &member.reports {
                if !dropped && Some(d.rule_code.as_str()) == kind.strict_rule() {
                    blockers.add(d, index);
                }
            }
        }
        blocks.push(Block::of(kind, &members, unanalyzed, shown));
    }
    blockers.sort(shown);
    blocks.sort_by(|a, b| {
        (a.entry.kind(), a.rank, &a.shown).cmp(&(b.entry.kind(), b.rank, &b.shown))
    });
    (blocks, blockers)
}

/// Give each block a name no contract of its kind in `cfg` or another block has
/// ([`Block::names`]), and leave out the keys its table takes by default in `cfg`
/// ([`Entry::leave_out_defaults`]).
fn name_blocks(blocks: &mut [Block], cfg: &HekiConfig) {
    let mut taken: FxHashMap<ContractKind, FxHashSet<String>> = FxHashMap::default();
    for block in blocks {
        block.entry.leave_out_defaults(cfg);
        let kind = block.entry.kind();
        let taken = taken
            .entry(kind)
            .or_insert_with(|| kind.names_in(cfg).into_iter().map(str::to_owned).collect());
        let (name, full_name) = block.names();
        let name = unique_name(taken, &name, &full_name);
        block.entry.set_name(name);
    }
}

impl Kept<'_> {
    /// The confidence of a candidate the trial kept, and its entry's `unresolved`: `"unique"`
    /// only when the confidence is high and the configuration does not ignore the rule of such
    /// accesses (`strict_ignored`). A medium one may leave accesses of unknown class unseen (in
    /// the files left out or not parsed), which that rule would report once `heki check` sees
    /// them.
    fn weigh(&mut self, unanalyzed: (&LeftOut, usize), strict_ignored: bool) {
        let kind = self.candidate.entry.kind();
        let unseen = self.candidate.seen.unseen.len();
        if !doubts(kind, &self.trial, unseen, unanalyzed).is_empty() {
            self.confidence = Confidence::Medium;
        }
        self.candidate
            .entry
            .set_unresolved(self.confidence == Confidence::High && !strict_ignored);
    }
}

impl Block {
    /// The block of `members`, kept candidates of `kind` with the same entry but its subjects and
    /// name, sorted by what the text calls them.
    fn of(
        kind: ContractKind,
        members: &[Kept<'_>],
        unanalyzed: (&LeftOut, usize),
        shown: &dyn Fn(&Path) -> String,
    ) -> Self {
        let mut entry = members[0].candidate.entry.clone();
        // A member of medium confidence may leave accesses of unknown class unseen: the block
        // reports them only when every member does.
        entry.set_unresolved(
            members
                .iter()
                .all(|m| m.candidate.entry.reports_unresolved()),
        );
        let mut subjects: Vec<String> = Vec::new();
        let mut seen = Seen::default();
        let mut classes: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let mut reports: Vec<(&Diagnostic, bool)> = Vec::new();
        let mut counted: FxHashSet<*const Diagnostic> = FxHashSet::default();
        for member in members {
            let candidate = &member.candidate;
            for subject in candidate.entry.subjects() {
                if !subjects.contains(&subject) {
                    subjects.push(subject);
                }
            }
            if let (Entry::Boundary(merged), Entry::Boundary(scoped)) =
                (&mut entry, &candidate.entry)
            {
                merged.scopes.extend(scoped.scopes.iter().cloned());
            }
            seen.add(&candidate.seen);
            if let Some((class, _, _)) = &candidate.attribute {
                (classes.entry(class.clone()).or_default()).push(candidate.shown.clone());
            }
            for &(d, dropped) in &member.reports {
                if counted.insert(std::ptr::from_ref(d)) {
                    reports.push((d, dropped));
                }
            }
        }
        if kind != ContractKind::EffectBoundaries {
            subjects.sort();
        }
        entry.set_subjects(subjects);
        // A report of one access stands for every contract finding it: the block reports it
        // once, and the examples follow the order `heki check` prints them in.
        reports.sort_by(|(a, _), (b, _)| {
            (&a.path, a.line, a.column).cmp(&(&b.path, b.line, b.column))
        });
        let trial = tally(kind, &reports, shown);
        let modules = seen.modules.clone();
        seen.audience.retain(|m| !modules.contains(m));
        let doubts = doubts(kind, &trial, seen.unseen.len(), unanalyzed);
        // An ownership entry leaves out the accesses on objects of unknown class when a member
        // of medium confidence does, which a doubt of the block says, or when the configuration
        // ignores the rule reporting them.
        let unresolved_note = (kind.strict_rule())
            .filter(|_| !entry.reports_unresolved())
            .map(|strict| {
                (doubts.first()).map_or_else(
                    || format!("the configuration ignores {strict}"),
                    |d| d.note.clone(),
                )
            });
        let mut caveats: Vec<String> = doubts.into_iter().map(|d| d.caveat).collect();
        let shared: BTreeSet<&str> = (members.iter())
            .filter_map(|m| m.candidate.shared.as_deref())
            .collect();
        let shared: Vec<String> = shared.into_iter().map(str::to_owned).collect();
        caveats.extend(shared_review(kind, &shared, &entry.subjects()));
        let confidence =
            if caveats.is_empty() && members.iter().all(|m| m.confidence == Confidence::High) {
                Confidence::High
            } else {
                Confidence::Medium
            };
        caveats.push(UNSEEN_CAVEAT.to_owned());
        let size = match kind {
            ContractKind::EffectBoundaries => seen.functions.len(),
            _ => members.len(),
        };
        // A `call-owners` block by the functions calling its methods, any other by the modules
        // reading its targets, using their classes, or calling into its scopes.
        let reach = match kind {
            ContractKind::CallOwners => seen.functions.len(),
            _ => seen.audience.len(),
        };
        Self {
            rank: (!seen.in_place, Reverse(reach * size), Reverse(size)),
            entry,
            shown: members.iter().map(|m| m.candidate.shown.clone()).collect(),
            seen,
            trial,
            confidence,
            shared,
            caveats,
            classes,
            module: (members.iter().map(|m| &m.candidate.module))
                .all(|m| *m == members[0].candidate.module)
                .then(|| members[0].candidate.module.clone()),
            patterns: Vec::new(),
            unresolved_note,
        }
    }

    /// Why the entry sets `own-receiver = "allow"`, as the comment after the key says: the
    /// functions accessing its targets only through their own receiver outside the functions
    /// it allows, else the class patterns it keeps, whose classes' methods access their own
    /// attributes through it; `None` with neither.
    fn own_receiver_note(&self) -> Option<String> {
        let [does, done, doing] = self.entry.kind().verbs();
        let mut through_self = self.seen.through_self.iter();
        if let Some(first) = through_self.next() {
            return Some(match through_self.count() {
                0 => format!("{first} {does} them through self"),
                more => format!("{first} and {more} more {done} them through self"),
            });
        }
        let kept: Vec<&str> = (self.patterns.iter())
            .filter(|p| p.kept)
            .map(|p| p.text.as_str())
            .collect();
        (!kept.is_empty()).then(|| {
            format!(
                "with {}, a method {doing} its own attributes through self stays allowed",
                kept.join(", ")
            )
        })
    }

    /// Whether the block's table can be enabled as it is: its confidence is high, and its entry
    /// can be ([`Entry::ready_when_high`]).
    fn ready(&self) -> bool {
        self.confidence == Confidence::High && self.entry.ready_when_high()
    }

    /// The block's name, and the name to fall back on when the configuration has a contract of
    /// that name: after its one target or scope, else after what accesses its targets or where
    /// its scopes are.
    fn names(&self) -> (String, String) {
        let one = |subject: &str, what: &str| {
            let local = (self.module.as_deref())
                .and_then(|m| subject.strip_prefix(m)?.strip_prefix('.'))
                .unwrap_or(subject);
            (format!("{local} {what}"), format!("{subject} {what}"))
        };
        let merged = match &self.entry {
            Entry::Write(e) if e.targets.len() == 1 => return one(e.targets[0].text(), "writers"),
            Entry::Read(e) if e.targets.len() == 1 => return one(e.targets[0].text(), "readers"),
            Entry::Call(e) if e.targets.len() == 1 => return one(e.targets[0].text(), "callers"),
            Entry::Boundary(e) if self.shown.len() == 1 => {
                let name = format!("{} without {}", self.shown[0], without(e));
                return (name.clone(), name);
            }
            Entry::Write(e) => owned_by(
                ("attributes", "written"),
                &e.allowed_writers,
                e.own_receiver.as_deref(),
            ),
            Entry::Read(e) => owned_by(
                ("attributes", "read"),
                &e.allowed_readers,
                e.own_receiver.as_deref(),
            ),
            Entry::Call(e) => owned_by(
                ("methods", "called"),
                &e.allowed_callers,
                e.own_receiver.as_deref(),
            ),
            Entry::Boundary(e) => match common_package(&self.shown) {
                Some(package) => format!("scopes of {package} without {}", without(e)),
                None => format!("scopes without {}", without(e)),
            },
        };
        (merged.clone(), merged)
    }

    /// Propose a pattern for each class of an ownership block whose family, as the census sees
    /// it, no function accesses that the block does not allow: `classes` holds what each
    /// pattern would name.
    fn propose_patterns(&mut self, classes: &FxHashMap<String, ClassFacts>) {
        let kind = self.entry.kind();
        let Some(allowance) = self.entry.allowance() else {
            return;
        };
        for (class, targets) in &self.classes {
            // Generation describes the class of every candidate it tries.
            let facts = &classes[class];
            if facts.accesses(kind).iter().all(|a| allowance.allows(a)) {
                self.patterns.push(Pattern {
                    class: class.clone(),
                    text: facts.pattern(kind),
                    replaces: targets.clone(),
                    classes: facts.classes.clone(),
                    kept: false,
                    trial: Trial::of(kind),
                });
            }
        }
    }

    /// The entry with the kept patterns in place of the targets they stand for, allowing the
    /// accesses through a method's own receiver when it names one ([`Entry::allow_own_receiver`]).
    /// A block without patterns, an effect boundary among them, keeps its subjects: they are no
    /// classes.
    fn apply_patterns(&mut self) {
        if self.patterns.is_empty() {
            return;
        }
        if self.patterns.iter().any(|p| p.kept) {
            self.entry.allow_own_receiver();
        }
        let mut subjects: Vec<String> = Vec::new();
        for (class, targets) in &self.classes {
            match self.patterns.iter().find(|p| p.kept && &p.class == class) {
                Some(pattern) => subjects.push(pattern.text.clone()),
                None => subjects.extend(targets.iter().cloned()),
            }
        }
        subjects.sort();
        self.entry.set_subjects(subjects);
    }

    /// Whether the block names the ownership target `target` (`module:Class.attr`): one of its
    /// targets, or a member of a family a pattern it keeps names.
    fn names_target(&self, target: &str) -> bool {
        let kind = self.entry.kind();
        self.entry.subjects().iter().any(|t| t == target)
            || (self.patterns.iter()).any(|p| p.kept && p.names_target(kind, target))
    }

    /// What the block is about, as the report lists it: an ownership block's targets, a
    /// boundary's packages and modules.
    fn targets(&self) -> Vec<String> {
        match self.entry.kind() {
            ContractKind::EffectBoundaries => self.shown.clone(),
            _ => self.entry.subjects(),
        }
    }
}

/// The name of a merged ownership block: what accesses (or calls) its targets besides
/// construction, `(what, access)` saying what they are and what is done with them.
fn owned_by(
    (what, access): (&str, &str),
    allowed: &[heki_env::FunctionEntry],
    own_receiver: Option<&str>,
) -> String {
    let mut name = if allowed.is_empty() {
        format!("{what} {access} only while constructed")
    } else {
        let allowed: Vec<&str> = allowed.iter().map(heki_env::FunctionEntry::text).collect();
        format!("{what} {access} by {}", allowed.join(", "))
    };
    if own_receiver == Some("allow") {
        name.push_str(" and through their own receiver");
    }
    name
}

/// The longest dotted prefix `names` share, the whole of a name included.
fn common_package(names: &[String]) -> Option<String> {
    let mut common: Vec<&str> = names.first()?.split('.').collect();
    for name in &names[1..] {
        let shared = (common.iter().zip(name.split('.')))
            .take_while(|(a, b)| **a == *b)
            .count();
        common.truncate(shared);
    }
    (!common.is_empty()).then(|| common.join("."))
}

impl Section {
    /// The section of a project without candidates to try: what generation left out.
    pub(super) fn untried(generated: Generated) -> Self {
        Self {
            not_tried: generated.not_tried,
            ignored: generated.ignored,
            off_loop: generated.off_loop,
            environment_readers: generated.environment_readers,
            ..Self::default()
        }
    }

    /// Each pattern to try, by its block and its place there, with the entry the pattern trial
    /// declares it in: the block's, naming the pattern alone, allowing the accesses through a
    /// method's own receiver as the block will ([`Block::apply_patterns`]), and named as a block
    /// of that one target would be.
    fn pattern_entries(&self) -> Vec<((usize, usize), Entry)> {
        let mut out = Vec::new();
        for (b, block) in self.blocks.iter().enumerate() {
            for (p, pattern) in block.patterns.iter().enumerate() {
                let mut alone = block.clone();
                alone.entry.set_subjects(vec![pattern.text.clone()]);
                alone.entry.allow_own_receiver();
                let (name, _) = alone.names();
                alone.entry.set_name(name);
                out.push(((b, p), alone.entry));
            }
        }
        out
    }

    /// `cfg` with every pattern to try declared alone after its own contracts, with
    /// `unresolved = "unique"`: the configuration of the pattern trial, or `None` without a
    /// pattern to try.
    pub(super) fn pattern_config(&self, cfg: &HekiConfig) -> Option<HekiConfig> {
        let entries = self.pattern_entries();
        if entries.is_empty() {
            return None;
        }
        let mut trial = cfg.clone();
        for (_, mut entry) in entries {
            entry.set_unresolved(true);
            entry.declare_in(&mut trial);
        }
        Some(trial)
    }

    /// The rules the pattern trial runs: those of the kinds it declares patterns of.
    pub(super) fn pattern_rules(&self) -> Vec<&'static str> {
        let kinds: BTreeSet<ContractKind> = (self.pattern_entries().iter())
            .map(|(_, e)| e.kind())
            .collect();
        kinds
            .into_iter()
            .flat_map(|k| std::iter::once(k.rule()).chain(k.strict_rule()))
            .collect()
    }

    /// Keep each pattern the pattern trial, a run of `cfg` with them declared
    /// ([`Self::pattern_config`]), reported nothing for that the targets it stands for did not:
    /// no report under the contract's rule, and none of the accesses on objects of unknown class
    /// when the block reports them.
    pub(super) fn judge_patterns(
        &mut self,
        cfg: &HekiConfig,
        (kept, suppressed): (&[Diagnostic], &[Diagnostic]),
        shown: &dyn Fn(&Path) -> String,
    ) {
        let tried = self.pattern_entries();
        let entries: Vec<&Entry> = tried.iter().map(|(_, e)| e).collect();
        let reports = attribute_reports(cfg, &entries, kept, suppressed);
        for (((b, p), _), reports) in tried.iter().zip(reports) {
            let block = &mut self.blocks[*b];
            let trial = tally(block.entry.kind(), &reports, shown);
            let pattern = &mut block.patterns[*p];
            pattern.kept = !rejects(&block.entry, &trial);
            pattern.trial = trial;
        }
        for block in &mut self.blocks {
            block.apply_patterns();
        }
        name_blocks(&mut self.blocks, cfg);
    }

    /// Judge each block by the verification run, a run of `cfg` with the blocks declared
    /// ([`Self::declare_in`]) that reported `kept`. Under `unresolved = "unique"` an access on an
    /// object of unknown class counts for the classes of every target its name matches, so
    /// targets the trials kept one by one, and the class patterns tried one by one, may report
    /// together: a name each class shares with the other is one no class outside the table has.
    /// Such a block is of medium confidence and sets `unresolved = "ignore"`, as a candidate
    /// whose trial reports such accesses. Then leave out the blocks other ready blocks cover,
    /// and name the blocks again.
    pub(super) fn judge_verified(
        &mut self,
        cfg: &HekiConfig,
        kept: &[Diagnostic],
        shown: &dyn Fn(&Path) -> String,
    ) {
        let entries: Vec<&Entry> = self.entries().collect();
        let reports = attribute_reports(cfg, &entries, kept, &[]);
        for (block, mut reports) in self.blocks.iter_mut().zip(reports) {
            let kind = block.entry.kind();
            reports.sort_by(|(a, _), (b, _)| {
                (&a.path, a.line, a.column).cmp(&(&b.path, b.line, b.column))
            });
            let Some(strict) = kind.strict_rule() else {
                continue;
            };
            let trial = tally(kind, &reports, shown);
            let unresolved = trial.reports_of(Some(strict));
            if unresolved == 0 {
                continue;
            }
            let example = (trial.examples.iter()).find(|e| e.rule == strict);
            let first = example
                .map(|e| format!(", first at {}:{}", e.path, e.line))
                .unwrap_or_default();
            block.caveats.insert(
                0,
                format!(
                    "in one table its targets make {strict} report {unresolved} access(es) on \
                     objects of unknown class{first}: no class outside the targets has the name, \
                     so the entry sets unresolved = \"ignore\""
                ),
            );
            block.confidence = Confidence::Medium;
            block.entry.set_unresolved(false);
            let first = example.map(|e| (e.path.as_str(), e.line));
            block.unresolved_note = Some(unknown_class_note(kind, unresolved, first));
        }
        self.leave_out_duplicates();
        name_blocks(&mut self.blocks, cfg);
    }

    /// Leave out a ready block whose targets another ready block of its kind, allowing the same
    /// functions, names too: by its targets, or by a class pattern it keeps. Two blocks naming
    /// the same keep the first. Only a kept pattern can name the targets of another block, as
    /// each candidate is in one block, so this runs after the pattern trial, on the entries on
    /// attributes, which alone have patterns, and after the verification run, which decides
    /// which blocks are ready.
    fn leave_out_duplicates(&mut self) {
        fn functions(b: &Block) -> Option<&[FunctionEntry]> {
            b.entry.attribute_owners().map(|(functions, _)| functions)
        }
        let mut stays: Vec<bool> = self.blocks.iter().map(|_| true).collect();
        for (i, block) in self.blocks.iter().enumerate() {
            let covers = |(j, other): (usize, &Block)| {
                j != i
                    && stays[j]
                    && other.ready()
                    && other.entry.kind() == block.entry.kind()
                    && functions(other).is_some_and(|f| functions(block) == Some(f))
                    && (block.entry.subjects().iter()).all(|t| other.names_target(t))
            };
            stays[i] = !(block.ready() && self.blocks.iter().enumerate().any(covers));
        }
        let mut stays = stays.into_iter();
        self.blocks
            .retain(|_| stays.next().expect("one flag per block"));
    }

    /// The entries the block declares, in its order.
    fn entries(&self) -> impl Iterator<Item = &Entry> {
        self.blocks.iter().map(|b| &b.entry)
    }

    /// Declare the block's entries in `cfg`, after its own.
    pub(super) fn declare_in(&self, cfg: &mut HekiConfig) {
        for entry in self.entries() {
            entry.declare_in(cfg);
        }
    }

    /// The rules the block's contracts need that `current` does not run: the rule of each kind
    /// it declares, and the rule of the accesses an ownership contract cannot tie to a class
    /// where one sets `unresolved = "unique"`.
    pub(super) fn rules_to_select(&self, current: &RuleSelection) -> Vec<String> {
        self.rules()
            .filter(|r| !current.is_enabled(r))
            .map(str::to_owned)
            .collect()
    }

    /// Every rule the block's contracts report under.
    pub(super) fn rules(&self) -> impl Iterator<Item = &'static str> + '_ {
        let mut rules = BTreeSet::new();
        for entry in self.entries() {
            rules.insert(entry.kind().rule());
            if entry.reports_unresolved() {
                rules.extend(entry.kind().strict_rule());
            }
        }
        rules.into_iter()
    }

    /// The block's contract tables, in its order, each marked when it is ready to enable
    /// ([`Block::ready`]), and when `needs_src` says that a configuration declaring it alone
    /// needs the `src` of the block to name what it names.
    pub(super) fn proposed(
        &self,
        needs_src: &dyn Fn(&HekiConfig) -> bool,
    ) -> Vec<ProposedContract> {
        (self.blocks.iter())
            .map(|b| {
                let mut alone = HekiConfig::default();
                b.entry.declare_in(&mut alone);
                let notes = [
                    ("unresolved", b.unresolved_note.clone()),
                    ("own-receiver", b.own_receiver_note()),
                ];
                (notes.into_iter()).fold(
                    b.entry.proposed(b.ready(), needs_src(&alone)),
                    |proposed, (key, note)| match note {
                        Some(note) => proposed.noting(key, &note),
                        None => proposed,
                    },
                )
            })
            .collect()
    }

    /// Whether the report shows a block.
    pub(super) fn has_candidates(&self) -> bool {
        !self.blocks.is_empty()
    }

    /// The blocks the report shows.
    pub(super) fn advice(&self) -> Vec<ContractAdvice> {
        (self.blocks.iter())
            .map(|b| ContractAdvice {
                kind: b.entry.kind(),
                targets: b.targets(),
                candidates: b.shown.len(),
                entry: b.entry.keys(),
                confidence: b.confidence,
                ready: b.ready(),
                shared_names: b.shared.clone(),
                evidence: b.seen.evidence(),
                trial: b.trial.clone(),
                patterns: (b.patterns.iter())
                    .map(|p| PatternAdvice {
                        pattern: p.text.clone(),
                        replaces: p.replaces.clone(),
                        kept: p.kept,
                        trial: p.trial.clone(),
                    })
                    .collect(),
                caveats: b.caveats.clone(),
            })
            .collect()
    }

    /// Notes on what the section left out.
    pub(super) fn notes(&self) -> Vec<String> {
        let mut notes = Vec::new();
        for kind in &self.ignored {
            notes.push(format!(
                "the configuration ignores {}, so no {} contract is proposed",
                kind.rule(),
                kind.key()
            ));
        }
        if self.off_loop > 0 {
            notes.push(format!(
                "{} module(s) reach no blocking call but no `async def` runs their code, so no \
                 effect-boundaries contract forbidding blocking calls is proposed for them",
                self.off_loop
            ));
        }
        let (functions, modules) = self.environment_readers;
        if functions > 0 {
            notes.push(format!(
                "{functions} function(s) in {modules} module(s) read the environment, so no \
                 effect-boundaries contract forbidding reads-environment covers them: a wall \
                 over the whole package with a baseline would hold them"
            ));
        }
        notes
    }
}

/// The first [`MAX_EXAMPLES`] of `listed`, with `...` past them.
fn examples(listed: &Listed) -> String {
    let mut out: Vec<&str> = listed
        .items
        .iter()
        .take(MAX_EXAMPLES)
        .map(String::as_str)
        .collect();
    if listed.count > MAX_EXAMPLES {
        out.push("...");
    }
    out.join(", ")
}

/// A trial's counts as the text prints them: `MUT201 0, MUT205 2; 1 suppressed inline`.
fn counts(trial: &Trial) -> String {
    // The contract's rule first: `MUT201` sorts before `MUT205`.
    let parts: Vec<String> = (trial.reports.iter())
        .map(|(rule, n)| format!("{rule} {n}"))
        .collect();
    let mut out = parts.join(", ");
    if trial.suppressed > 0 {
        let _ = write!(out, "; {} suppressed inline", trial.suppressed);
    }
    out
}

/// `items` as a line lists them: the first [`MAX_EXAMPLES`], then how many there are.
fn first_of(items: &[String]) -> String {
    if items.len() <= MAX_EXAMPLES {
        return items.join(", ");
    }
    format!(
        "{}, ... ({} in all)",
        items[..MAX_EXAMPLES].join(", "),
        items.len()
    )
}

/// The section as the text prints it, from the report's lists.
pub(super) fn render(
    out: &mut String,
    contracts: &[ContractAdvice],
    (rejected, not_tried, not_shown): (&[RejectedContract], &[NotTried], &[NotShown]),
    blockers: &ContractBlockers,
    styles: &Stylesheet,
) {
    let heading = "Rules the code already follows (contract candidates)";
    let _ = writeln!(out, "\n{}", styles.heading(heading));
    if contracts.is_empty() && rejected.is_empty() {
        out.push_str("  None here.\n");
    }
    for c in contracts {
        render_block(out, c);
    }
    if !blockers.items.is_empty() {
        out.push_str(
            "  Accesses heki cannot tie to a class, each keeping the blocks it reaches at \
             unresolved = \"ignore\":\n",
        );
        for b in &blockers.items {
            let _ = writeln!(
                out,
                "    {}:{}  {}  {}: {} candidate(s) in {} block(s)",
                b.path, b.line, b.rule, b.function, b.candidates, b.blocks
            );
        }
        if blockers.truncated {
            let _ = writeln!(
                out,
                "    and {} more site(s)",
                blockers.count - blockers.items.len()
            );
        }
        out.push_str(
            "    An annotation naming the object's class resolves such a site: heki then judges \
             the access by that class.\n",
        );
    }
    for r in rejected {
        let first = first_rejecting(r.kind, &r.entry, &r.trial);
        let _ = writeln!(
            out,
            "  Rejected: {} {} ({}){first}",
            r.kind.key(),
            r.target,
            counts(&r.trial)
        );
    }
    for n in not_tried {
        let forbidding = (n.forbid.as_ref())
            .map(|f| format!(" forbidding {}", f.join(", ")))
            .unwrap_or_default();
        let _ = writeln!(
            out,
            "  Not tried: {} more {} candidate(s){forbidding} past the first {}",
            n.candidates,
            n.kind.key(),
            n.tried
        );
    }
    for n in not_shown {
        let _ = writeln!(
            out,
            "  Not shown: {} more {} block(s) of {} candidate(s); heki recommend --all shows \
             every block",
            n.blocks,
            n.kind.key(),
            n.candidates
        );
    }
    if !contracts.is_empty() {
        let _ = writeln!(out, "  For every block, {UNSEEN_CAVEAT}.");
    }
}

/// The first report of `trial` that rejects an `entry` of `kind`, as `: RULE at path:line`: one
/// under the contract's rule, or under the rule of the accesses it cannot tie to a class when the
/// entry reports them.
fn first_rejecting(
    kind: ContractKind,
    entry: &serde_json::Map<String, serde_json::Value>,
    trial: &Trial,
) -> String {
    let mode = entry.get("unresolved").and_then(|v| v.as_str());
    let reports_unresolved = UnresolvedMode::named(mode).is_strict();
    (trial.examples.iter())
        .find(|e| e.rule == kind.rule() || reports_unresolved)
        .map(|e| format!(": {} at {}:{}", e.rule, e.path, e.line))
        .unwrap_or_default()
}

/// One block as the text prints it.
fn render_block(out: &mut String, c: &ContractAdvice) {
    let confidence = match c.confidence {
        Confidence::High => "high",
        Confidence::Medium => "medium",
    };
    let _ = writeln!(
        out,
        "  {}  {}  {confidence}",
        c.kind.key(),
        first_of(&c.targets)
    );
    let _ = writeln!(out, "    {}", evidence_line(c));
    let mode = c.entry.get("unresolved").and_then(|v| v.as_str());
    let reports_unresolved = UnresolvedMode::named(mode).is_strict();
    if reports_unresolved && !c.shared_names.is_empty() {
        let _ = writeln!(out, "    {}", shared_line(&c.shared_names));
    }
    if let Some(review) = shared_review(c.kind, &c.shared_names, &c.targets) {
        let _ = writeln!(out, "    {review}");
    }
    for p in &c.patterns {
        let what = match c.kind {
            ContractKind::ReadOwners => "private attribute",
            _ => "attribute",
        };
        if p.kept {
            let _ = writeln!(
                out,
                "    {} names every {what} of the class and its subclasses, also those added \
                 later, in place of {}",
                p.pattern,
                first_of(&p.replaces)
            );
        } else {
            let first = first_rejecting(c.kind, &c.entry, &p.trial);
            let _ = writeln!(
                out,
                "    {} was tried in place of {} ({}){first}, so the block lists the targets",
                p.pattern,
                first_of(&p.replaces),
                counts(&p.trial)
            );
        }
    }
    let mut trial = format!("trial: {}", counts(&c.trial));
    if let Some(strict) = c.kind.strict_rule() {
        let unresolved = c.trial.reports_of(Some(strict));
        if unresolved > 0 {
            // The sites are listed once, after the blocks.
            trial.push_str(" (sites below), so unresolved = \"ignore\"");
        } else if reports_unresolved {
            // A left-out key is the default.
            let mode = modes::value(mode, UNRESOLVED_OWNERS);
            let _ = write!(trial, " (unresolved = \"{mode}\")");
        } else if c.confidence == Confidence::Medium {
            let _ = write!(
                trial,
                " (unresolved = \"ignore\", as for every medium candidate)"
            );
        } else {
            let _ = write!(
                trial,
                " (unresolved = \"ignore\": the configuration ignores {strict})"
            );
        }
    }
    let _ = writeln!(out, "    {trial}");
}

/// What a boundary keeps out, as its name says it.
fn without(boundary: &EffectBoundaryRule) -> &'static str {
    Wall::of(boundary).map_or("", Wall::without)
}

/// What a boundary block keeps out of its scopes, as one access, from its entry as the report
/// holds it (a blocking call, or a read of the environment): the noun, and the noun with its
/// article.
pub(super) fn kept_out(
    entry: &serde_json::Map<String, serde_json::Value>,
) -> (&'static str, &'static str) {
    let environment = (entry.get("forbid").and_then(|v| v.as_array()))
        .is_some_and(|f| f.iter().any(|t| t == Wall::Environment.forbid()));
    if environment {
        ("environment read", "an environment read")
    } else {
        ("blocking call", "a blocking call")
    }
}

/// What a block rests on, as one line of the text.
fn evidence_line(c: &ContractAdvice) -> String {
    let e = &c.evidence;
    let own_receiver = c.entry.get("own-receiver").and_then(|v| v.as_str()) == Some("allow");
    // The functions, named within the owner's module when they all are there.
    let module = (e.modules.count == 1)
        .then(|| e.modules.items.first().map(String::as_str))
        .flatten();
    // The first allowed entry: the module when it names code of that module, else the module or
    // class it names the code of.
    let allowed = |key: &str| -> Option<String> {
        let first = c.entry.get(key)?.as_array()?.first()?.as_str()?;
        let within =
            |m: &str| (first.strip_prefix(m)).is_some_and(|r| r.is_empty() || r.starts_with('.'));
        Some(match module {
            Some(m) if within(m) => m.to_owned(),
            _ => first.strip_suffix(".*").unwrap_or(first).to_owned(),
        })
    };
    let named: Vec<String> = (e.functions.items.iter())
        .map(|f| {
            module
                .and_then(|m| f.strip_prefix(m))
                .and_then(|q| q.strip_prefix('.'))
                .unwrap_or(f)
                .to_owned()
        })
        .collect();
    let named = examples(&Listed {
        count: e.functions.count,
        items: named,
        truncated: e.functions.truncated,
    });
    // Where the functions are: one module, or the owner's and methods through their own
    // receiver elsewhere. A class pattern allows the methods through their own receiver
    // whatever the census saw, so the owner's module alone is still one module.
    let place = |key: &str| match (module, allowed(key)) {
        (Some(m), owner) if !own_receiver || owner.as_deref() == Some(m) => format!("all in {m}"),
        (_, Some(owner)) => format!("outside {owner} only through their own receiver"),
        (_, None) => "only through their own receiver".to_owned(),
    };
    let objects = if c.candidates == 1 { "its" } else { "their" };
    let class = if c.candidates == 1 {
        "the class is"
    } else {
        "their classes are"
    };
    match c.kind {
        ContractKind::WriteOwners if e.functions.count == 0 => format!(
            "written only while {objects} objects are constructed; read in {} other module(s)",
            e.audience.count
        ),
        ContractKind::WriteOwners => format!(
            "written by {} function(s), {} ({named}){}; read in {} other module(s)",
            e.functions.count,
            place("allowed-writers"),
            if e.in_place { ", changed in place" } else { "" },
            e.audience.count
        ),
        ContractKind::ReadOwners => format!(
            "read by {} function(s), {} ({named}); {class} used in {} other module(s)",
            e.functions.count,
            place("allowed-readers"),
            e.audience.count
        ),
        ContractKind::CallOwners => format!(
            "called by {} function(s), {} ({named}); {class} used in {} other module(s)",
            e.functions.count,
            place("allowed-callers"),
            e.audience.count
        ),
        ContractKind::EffectBoundaries => {
            let (what, _) = kept_out(&c.entry);
            let mut line = format!(
                "{} function(s) in {} module(s) reach no {what} heki sees",
                e.functions.count, e.modules.count
            );
            if e.audience.count > 0 {
                let _ = write!(line, "; called from {} other module(s)", e.audience.count);
            }
            if e.unseen.count > 0 {
                let _ = write!(
                    line,
                    "; {} reach code heki does not see ({})",
                    e.unseen.count,
                    examples(&e.unseen)
                );
            }
            line
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_allowed_pattern_is_the_smallest_form_naming_every_function() {
        let classes = ["Store", "Store.Inner", "Other"];
        let is_class = |q: &str| classes.contains(&q);
        for (qualnames, expected) in [
            (&["Store.add", "Store.clear"][..], "app.store.Store.*"),
            // A function nested in a method is the class's too.
            (&["Store.add", "Store.add.fill"], "app.store.Store.*"),
            // The innermost class enclosing them all.
            (
                &["Store.Inner.put", "Store.Inner.take"],
                "app.store.Store.Inner.*",
            ),
            (&["Store.Inner.put", "Store.add"], "app.store.Store.*"),
            // Methods of two classes, a module-level function, the module body.
            (&["Store.add", "Other.add"], "app.store"),
            (&["Store.add", "reset"], "app.store"),
            (&["reset"], "app.store"),
            (&["<module>"], "app.store"),
            // A function enclosing another is no class.
            (&["build.fill", "build.empty"], "app.store"),
        ] {
            assert_eq!(
                allowed_pattern("app.store", qualnames, is_class),
                expected,
                "{qualnames:?}"
            );
        }
    }
}
