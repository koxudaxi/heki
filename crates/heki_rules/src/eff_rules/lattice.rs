//! What an effect boundary forbids: the tokens of `forbid`, each with the effects and the other
//! facts it stands for, in one table. The effects are of two kinds. A category (`net`, `db`)
//! says what a call does, on whichever thread and awaited or not. The `blocking` effects say
//! that it holds the calling thread meanwhile.

use crate::RuleConfigError;
use crate::mut_rules::reports_unresolved;
use heki_effect::OptInFacts;
use heki_env::{EffectBoundaryRule, HekiConfig};
use heki_kb::ExecEffectKind;
use std::borrow::Cow;
use std::collections::BTreeMap;
use std::sync::LazyLock;

/// A `forbid` token: the effects it forbids, and the facts of another kind.
struct Token {
    name: &'static str,
    effects: &'static [ExecEffectKind],
    facts: &'static [Fact],
}

/// What a boundary can forbid besides the effects of calls.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Fact {
    /// A change of a parameter of the scope function (`mutates-params`).
    MutatesParams,
    /// A change of state that was there before the call and is no parameter (`global-state`).
    GlobalState,
    /// A call of a library function the catalog says nothing of (`unknown`).
    Unknown,
    /// An access the catalog tags.
    Access(CatalogToken),
}

const fn effects(name: &'static str, effects: &'static [ExecEffectKind]) -> Token {
    Token {
        name,
        effects,
        facts: &[],
    }
}

const fn facts(name: &'static str, facts: &'static [Fact]) -> Token {
    Token {
        name,
        effects: &[],
        facts,
    }
}

/// The `forbid` tokens of `[[tool.heki.effect-boundaries]]`.
const FORBID_TOKENS: &[Token] = &[
    effects("io", IO),
    effects("net", &[ExecEffectKind::Net]),
    effects("db", &[ExecEffectKind::Db]),
    effects("fs", &[ExecEffectKind::Fs]),
    effects("subprocess", &[ExecEffectKind::Subprocess]),
    effects("spawns", SPAWNS),
    facts("global-state", &[Fact::GlobalState]),
    facts("unknown", &[Fact::Unknown]),
    Token {
        name: PURE,
        effects: PURE_EFFECTS,
        facts: &[
            Fact::GlobalState,
            Fact::Unknown,
            Fact::MutatesParams,
            Fact::Access(CatalogToken::ReadsEnvironment),
            Fact::Access(CatalogToken::ImportProbes),
            Fact::Access(CatalogToken::WritesEnvironmentVariables),
            Fact::Access(CatalogToken::Nondeterminism),
        ],
    },
    effects("blocking", ExecEffectKind::BLOCKING),
    effects("blocking-net", &[ExecEffectKind::BlockingNet]),
    effects("blocking-db", &[ExecEffectKind::BlockingDb]),
    effects("blocking-fs", &[ExecEffectKind::BlockingFs]),
    effects("blocking-subprocess", &[ExecEffectKind::BlockingSubprocess]),
    effects("blocking-sync", &[ExecEffectKind::BlockingSync]),
    effects("sleep", &[ExecEffectKind::Sleep]),
    facts("mutates-params", &[Fact::MutatesParams]),
    facts(
        CatalogToken::ReadsEnvironment.name(),
        &[Fact::Access(CatalogToken::ReadsEnvironment)],
    ),
    facts(
        CatalogToken::ReadsEnvironmentVariables.name(),
        &[Fact::Access(CatalogToken::ReadsEnvironmentVariables)],
    ),
    facts(
        CatalogToken::ImportProbes.name(),
        &[Fact::Access(CatalogToken::ImportProbes)],
    ),
    facts(
        CatalogToken::WritesEnvironmentVariables.name(),
        &[Fact::Access(CatalogToken::WritesEnvironmentVariables)],
    ),
    facts(
        CatalogToken::Nondeterminism.name(),
        &[Fact::Access(CatalogToken::Nondeterminism)],
    ),
];

/// What `io` forbids: every category, the output, and the blocking effects without a category.
const IO: &[ExecEffectKind] = &[
    ExecEffectKind::Net,
    ExecEffectKind::Db,
    ExecEffectKind::Fs,
    ExecEffectKind::Subprocess,
    ExecEffectKind::Wait,
    ExecEffectKind::Output,
    ExecEffectKind::BlockingSync,
    ExecEffectKind::Sleep,
];

/// The token forbidding everything a pure function does not do.
const PURE: &str = "pure";

/// What `spawns` forbids: code that runs on beside the function.
const SPAWNS: &[ExecEffectKind] = &[
    ExecEffectKind::ThreadStart,
    ExecEffectKind::ProcessStart,
    ExecEffectKind::TaskStart,
];

/// The effects `pure` forbids: those of `io` and `spawns`, and making a client, which reads the
/// environment and opens files.
const PURE_EFFECTS: &[ExecEffectKind] = &[
    ExecEffectKind::Net,
    ExecEffectKind::Db,
    ExecEffectKind::Fs,
    ExecEffectKind::Subprocess,
    ExecEffectKind::Wait,
    ExecEffectKind::Output,
    ExecEffectKind::BlockingSync,
    ExecEffectKind::Sleep,
    ExecEffectKind::ThreadStart,
    ExecEffectKind::ProcessStart,
    ExecEffectKind::TaskStart,
    ExecEffectKind::UnpooledClientAlloc,
];

/// The `forbid` tokens whose accesses the ecosystem catalog tags (and, for `import-probes`, the
/// imports inside a `try` taking an `ImportError`). A scope function's accesses are reported once
/// per token, under the token that forbids them ([`super::Boundary::forbids_environment`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum CatalogToken {
    ReadsEnvironment,
    /// The part of `reads-environment` reading the environment variables of the process
    /// ([`heki_kb::EcosystemEntry::reads_environment_variables`]).
    ReadsEnvironmentVariables,
    ImportProbes,
    WritesEnvironmentVariables,
    Nondeterminism,
}

impl CatalogToken {
    /// The token as `forbid` spells it, and as the target of its reports names it.
    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::ReadsEnvironment => "reads-environment",
            Self::ReadsEnvironmentVariables => "reads-environment-variables",
            Self::ImportProbes => "import-probes",
            Self::WritesEnvironmentVariables => "writes-environment-variables",
            Self::Nondeterminism => "nondeterminism",
        }
    }
}

/// What the `forbid` list of a boundary forbids, each effect and fact with the place in the list
/// of the first token forbidding it.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct Forbidden {
    effects: BTreeMap<ExecEffectKind, usize>,
    facts: BTreeMap<Fact, usize>,
    /// What the boundary cannot judge in the reach is reported (`unresolved = "report"`).
    pub(crate) unresolved: bool,
}

impl Forbidden {
    pub(crate) fn parse(boundary: &EffectBoundaryRule) -> Result<Self, RuleConfigError> {
        // A pure function makes no call heki cannot resolve, unless the boundary says to leave
        // those out.
        let pure = boundary.forbid.iter().any(|t| t == PURE);
        let mut forbidden = Self {
            unresolved: match boundary.unresolved.as_deref() {
                None if pure => true,
                mode => reports_unresolved(mode),
            },
            ..Self::default()
        };
        for (position, name) in boundary.forbid.iter().enumerate() {
            let Some(token) = FORBID_TOKENS.iter().find(|t| t.name == name) else {
                return Err(RuleConfigError::UnknownForbid {
                    boundary: boundary.name.clone(),
                    token: name.clone(),
                    expected: FORBID_EXPECTED.as_str(),
                    values: FORBID_NAMES.as_slice(),
                });
            };
            for &effect in token.effects {
                forbidden.effects.entry(effect).or_insert(position);
            }
            for &fact in token.facts {
                forbidden.facts.entry(fact).or_insert(position);
            }
        }
        Ok(forbidden)
    }

    /// What each effect boundary of `config` forbids. One with a token heki does not know is
    /// left out: `EFF201` reports the configuration error.
    pub(crate) fn of_boundaries(config: &HekiConfig) -> Vec<Self> {
        (config.effect_boundaries.iter())
            .filter_map(|b| Self::parse(b).ok())
            .collect()
    }

    /// Turns on the opt-in facts the boundary judges.
    pub(crate) fn turn_on(&self, facts: &mut OptInFacts) {
        facts.blind_spots |= self.unresolved || self.fact(Fact::Unknown).is_some();
        facts.outer_state |= self.changes_handed();
        facts.io |= self.any_effect(ExecEffectKind::is_category);
        facts.output |= self.effect(ExecEffectKind::Output).is_some();
        facts.starts |= self.any_effect(ExecEffectKind::is_start);
        facts.callbacks = true;
    }

    /// The place in `forbid` of the token forbidding `effect`.
    pub(crate) fn effect(&self, effect: ExecEffectKind) -> Option<usize> {
        self.effects.get(&effect).copied()
    }

    /// The place in `forbid` of the token forbidding `fact`.
    pub(crate) fn fact(&self, fact: Fact) -> Option<usize> {
        self.facts.get(&fact).copied()
    }

    /// Whether it forbids changes that a function may make of what its callers hand it.
    pub(crate) fn changes_handed(&self) -> bool {
        (self
            .fact(Fact::MutatesParams)
            .or(self.fact(Fact::GlobalState)))
        .is_some()
    }

    /// Whether it forbids an effect `of` holds of.
    pub(crate) fn any_effect(&self, of: impl Fn(ExecEffectKind) -> bool) -> bool {
        self.effects.keys().any(|e| of(*e))
    }

    /// Whether it forbids everything the token `name` alone would, a blocking effect also by its
    /// category.
    pub(crate) fn covers(&self, name: &str) -> bool {
        let forbids = |e: &ExecEffectKind| {
            self.effects.contains_key(e)
                || (e.category()).is_some_and(|c| self.effects.contains_key(&c))
        };
        FORBID_TOKENS.iter().any(|token| {
            token.name == name
                && token.effects.iter().all(forbids)
                && token.facts.iter().all(|f| self.facts.contains_key(f))
        })
    }

    /// The forbidden effects among `effects`, those of one call, that stand for it in a report:
    /// a category for the blocking effect that implies it and for the client the call makes,
    /// `subprocess` for the start of the process, and one start for a call that runs its function
    /// on a thread or in a process, whichever the executor uses.
    pub(crate) fn reported(&self, effects: &[ExecEffectKind]) -> Vec<ExecEffectKind> {
        let forbidden: Vec<ExecEffectKind> = (effects.iter().copied())
            .filter(|e| self.effects.contains_key(e))
            .collect();
        let implied = |e: ExecEffectKind| match e {
            ExecEffectKind::ProcessStart => {
                forbidden.contains(&ExecEffectKind::Subprocess)
                    || forbidden.contains(&ExecEffectKind::ThreadStart)
            }
            ExecEffectKind::UnpooledClientAlloc => forbidden.iter().any(|f| f.is_category()),
            e => (e.category()).is_some_and(|category| forbidden.contains(&category)),
        };
        let stands = |e: &ExecEffectKind| !implied(*e);
        forbidden.iter().copied().filter(stands).collect()
    }
}

/// Whether `boundary` reports what it cannot judge in its reach.
pub fn boundary_reports_unresolved(boundary: &EffectBoundaryRule) -> bool {
    Forbidden::parse(boundary).is_ok_and(|f| f.unresolved)
}

/// Whether `boundary` reads what the calls below a scope function reach besides their effects:
/// the state they change and the calls heki does not know.
pub fn boundary_reads_outside(boundary: &EffectBoundaryRule) -> bool {
    Forbidden::parse(boundary)
        .is_ok_and(|f| f.fact(Fact::GlobalState).is_some() || f.fact(Fact::Unknown).is_some())
}

/// Whether `boundary` forbids what the token `name` alone would.
pub(crate) fn forbids(boundary: &EffectBoundaryRule, name: &str) -> bool {
    Forbidden::parse(boundary).is_ok_and(|f| f.covers(name))
}

/// What a function does that reaches a call with the effect `effect`, as reports say it. An
/// effect a token names alone is spelled as the token (`blocking-db`).
pub(crate) fn does(effect: ExecEffectKind) -> Cow<'static, str> {
    Cow::Borrowed(match effect {
        ExecEffectKind::Output => "writes output",
        ExecEffectKind::Wait => "waits",
        ExecEffectKind::ThreadStart => "starts a thread",
        ExecEffectKind::ProcessStart => "starts a process",
        ExecEffectKind::TaskStart => "starts a background task",
        ExecEffectKind::UnpooledClientAlloc => "makes a client",
        _ => return Cow::Owned(format!("reaches {}", effect.name().replace('_', "-"))),
    })
}

/// Display label for the table holding an unknown `forbid` token.
pub(crate) fn forbid_table(boundary: &str) -> String {
    if boundary.is_empty() {
        "effect-boundaries-defaults".to_owned()
    } else {
        format!("effect-boundaries `{boundary}`")
    }
}

/// Whether every `forbid` token is known, and every contract that allows accesses forbids some.
pub(crate) fn validate_boundaries(config: &HekiConfig) -> Result<(), RuleConfigError> {
    for b in &config.effect_boundaries {
        Forbidden::parse(b)?;
        if !b.allow_writes.is_empty() && b.forbid_writes.is_empty() {
            return Err(RuleConfigError::AllowWritesWithoutForbid(b.name.clone()));
        }
        if !b.allow_reads.is_empty() && b.forbid_reads.is_empty() {
            return Err(RuleConfigError::AllowReadsWithoutForbid(b.name.clone()));
        }
    }
    let defaults = &config.defaults_tables().effect_boundaries;
    (defaults.iter()).try_for_each(|b| Forbidden::parse(b).map(drop))
}

/// What a `forbid` token a release removed or renamed is now.
#[derive(Debug, Clone, Copy)]
pub(crate) enum OldForbid {
    /// Removed: the key whose list forbids what the token forbade.
    List(&'static str),
    /// Renamed: the token's new name.
    Renamed(&'static str),
}

/// The `forbid` tokens a release removed or renamed.
const OLD_FORBID_TOKENS: &[(&str, OldForbid)] = &[
    ("writes-targets", OldForbid::List("forbid-writes")),
    ("reads-targets", OldForbid::List("forbid-reads")),
    ("calls", OldForbid::List("forbid-calls")),
    (
        "writes-environment",
        OldForbid::Renamed(CatalogToken::WritesEnvironmentVariables.name()),
    ),
];

/// What the old `forbid` token `token` is now, if a release removed or renamed it.
pub(crate) fn old_forbid(token: &str) -> Option<OldForbid> {
    (OLD_FORBID_TOKENS.iter())
        .find(|(old, _)| *old == token)
        .map(|(_, now)| *now)
}

/// The names of [`FORBID_TOKENS`].
static FORBID_NAMES: LazyLock<Vec<&'static str>> =
    LazyLock::new(|| FORBID_TOKENS.iter().map(|t| t.name).collect());

/// `UnknownForbid::expected`, built from [`FORBID_TOKENS`].
static FORBID_EXPECTED: LazyLock<String> = LazyLock::new(|| {
    let tokens: Vec<String> = FORBID_NAMES.iter().map(|t| format!("`{t}`")).collect();
    format!("one of {}", tokens.join(", "))
});
