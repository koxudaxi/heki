//! Diagnostics, Ruff/`t-linter`-compatible output formats, inline `# heki: ignore[...]` parsing,
//! and line-number-independent Ratchet baselines.

mod fix;
pub mod stored;
mod style;
mod suppression;

pub use fix::{PythonFixPass, apply_fixes, fix_python_source, unified_diff};
pub use style::{Cell, HelpPalette, Stylesheet};
pub use suppression::{
    Directive, DirectiveForm, InlineIgnores, Reach, Suppression, SuppressionForm,
    parse_inline_ignores, ruff_code_parts, tool_code_keys, tool_directives,
};

use heki_ast::text::{KeyText, Sources, Text};
use heki_ast::{Place, Span};
use heki_env::Severity;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use style::paint;
use thiserror::Error;

/// Paths are written as every report writes them ([`path_text`]): one that is not valid UTF-8
/// (possible on Linux) is written lossily instead of failing the whole report.
fn report_path<S: serde::Serializer>(path: &Path, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(&path_text(path))
}

/// Related jump location (e.g., each hop in an `EFF101` or `MUT201` call chain for LSP).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct RelatedLocation {
    /// The file, as reports print paths.
    #[serde(serialize_with = "report_path")]
    #[schemars(with = "String")]
    pub path: PathBuf,
    /// The 1-based line.
    pub line: u32,
    /// The 1-based byte column.
    pub column: u32,
    /// Byte span in `path` (the LSP server converts it with the file's own text).
    pub span: Span,
    /// What the location is: the call of a hop, for instance.
    #[schemars(with = "String")]
    pub message: Text,
}

/// Where the configuration defines a contract a report is of, or the entry of it the report
/// names: where a configuration file writes it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct ContractLocation {
    /// The file, as reports print paths.
    #[serde(serialize_with = "report_path")]
    #[schemars(with = "String")]
    pub path: PathBuf,
    /// The 1-based line.
    pub line: u32,
    /// The 1-based byte column.
    pub column: u32,
    /// What is there: the contract (``write-owners contract `fields` ``), or the entry of it
    /// (``` `targets` entry `pkg.m.Model.fields` ```), with the group that holds it.
    pub message: String,
}

/// The Ratchet baseline keys of one report, each with the sites the report counts under it.
pub type KeyedSites = Vec<(BaselineKey, u32)>;

/// A member, effect, or module that the code of a contract report reaches, with the violation
/// sites of the report that reach it: what a version 8 Ratchet baseline keys the report by
/// ([`baseline_keys`]).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Reached {
    /// What the code reaches, named by the code, never by the configuration: the member written,
    /// read, or called, the effect, or the module imported.
    pub name: String,
    /// The sites of the report that reach it, and of a `MUT201`, `MUT203`, or `MUT204` report
    /// those every contract finds at its place. A site counts under one report of its rule at
    /// its place: 0 where another report there counts it.
    pub sites: u32,
}

/// The entry of a contract that the access of a report matched: the key of the contract's table
/// whose list holds it and its place in that list, in configuration order (an `@group` entry
/// stands for the entries the group writes out there).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct ContractEntry {
    /// The contract, as [`Diagnostic::contracts`] gives it.
    pub contract: u32,
    pub key: &'static str,
    pub position: u32,
}

impl ContractEntry {
    #[must_use]
    pub fn new(contract: usize, key: &'static str, position: usize) -> Self {
        let place = |p: usize| u32::try_from(p).unwrap_or(u32::MAX);
        Self {
            contract: place(contract),
            key,
            position: place(position),
        }
    }
}

/// A public project function that does what a contract report shows from a place its contract
/// allows, and the file defining it (the report's help names it).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct AllowedExample {
    /// Dotted fully qualified name (`pkg.store.Store.add`).
    pub fqn: String,
    /// The file that defines it, as reports print paths.
    #[serde(serialize_with = "report_path")]
    #[schemars(with = "String")]
    pub path: PathBuf,
}

/// A site an effect boundary with `unresolved = "report"` cannot judge, one of those its
/// `unresolved-calls`, `unresolved-writes`, or `unresolved-reads` report stands for.
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(untagged)]
pub enum UnresolvedSite {
    Call(UnresolvedCall),
    // Before `Write`, whose fields a read has too: an untagged value takes the first variant
    // that reads it, and only a read has `access`.
    Read(UnresolvedRead),
    Write(UnresolvedWrite),
}

/// A call whose code heki does not follow: a call it resolves to no function, or a call of a
/// function whose body it does not model or only a stub declares.
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, schemars::JsonSchema,
)]
#[schemars(deny_unknown_fields)]
pub struct UnresolvedCall {
    /// The file, as reports print paths.
    #[serde(serialize_with = "report_path")]
    #[schemars(with = "String")]
    pub path: PathBuf,
    /// The 1-based line of the call.
    pub line: u32,
    /// The 1-based byte column of the call.
    pub column: u32,
    /// The function holding the call, by fully qualified name; the scope function itself, at
    /// its definition, when its own body is the one heki does not follow.
    pub function: String,
    /// The method or value called (`get` of `table.get(...)`, `handler` of `handler(...)`),
    /// `null` for a value computed in place (`make()(...)`); for a body heki does not follow,
    /// that function, by fully qualified name.
    pub callee: Option<String>,
    /// Why heki does not follow it: the reasons `heki recommend` gives for a call it resolves
    /// to no function (`unannotated-parameter`, `lambda-parameter`, `unpassed-lambda-parameter`, `callable-value`,
    /// `call-result`, `unknown-member`, ...), `unmodeled-body` for a body heki does not model
    /// (`eval`, a body too large), or `stub-body` for a function only a stub declares.
    pub reason: String,
    /// The parameter the reason is about (`unannotated-parameter`, `lambda-parameter`, `unpassed-lambda-parameter`,
    /// `unresolved-annotation`).
    pub parameter: Option<String>,
    /// Where the site is in `path`, which its line and column render (kept by the cache, written
    /// by no output format).
    #[serde(skip)]
    #[schemars(skip)]
    pub span: Span,
}

/// A write, on an object of unknown class, of an attribute the boundary names.
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, schemars::JsonSchema,
)]
#[schemars(deny_unknown_fields)]
pub struct UnresolvedWrite {
    /// The file, as reports print paths.
    #[serde(serialize_with = "report_path")]
    #[schemars(with = "String")]
    pub path: PathBuf,
    /// The 1-based line of the write.
    pub line: u32,
    /// The 1-based byte column of the write.
    pub column: u32,
    /// The function holding the write, by fully qualified name.
    pub function: String,
    /// The attribute written; `null` for a name computed at run time (`setattr(obj, name, v)`).
    pub attribute: Option<String>,
    /// How it is written, as `heki inspect` names write kinds (`direct_attr`, `set_attr`,
    /// `container_mut`, ...).
    pub kind: String,
    /// Where the site is in `path`, which its line and column render (kept by the cache, written
    /// by no output format).
    #[serde(skip)]
    #[schemars(skip)]
    pub span: Span,
}

/// A read, on an object of unknown class, of an attribute the boundary names, or a read under a
/// name heki cannot read on an object that may have one.
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, schemars::JsonSchema,
)]
#[schemars(deny_unknown_fields)]
pub struct UnresolvedRead {
    /// The file, as reports print paths.
    #[serde(serialize_with = "report_path")]
    #[schemars(with = "String")]
    pub path: PathBuf,
    /// The 1-based line of the read.
    pub line: u32,
    /// The 1-based byte column of the read.
    pub column: u32,
    /// The function holding the read, by fully qualified name.
    pub function: String,
    /// The attribute read; `null` for a name computed at run time (`getattr(obj, name)`,
    /// `vars(obj).pop(name)`).
    pub attribute: Option<String>,
    /// How it is read: `direct_attr`, `get_attr` (also `object.__getattribute__`), `has_attr`,
    /// or `dict_direct` (an item of `__dict__` or `vars(obj)`).
    pub kind: String,
    /// `read`: what tells a read from a write, which has the other fields too.
    pub access: ReadAccess,
    /// Where the site is in `path`, which its line and column render (kept by the cache, written
    /// by no output format).
    #[serde(skip)]
    #[schemars(skip)]
    pub span: Span,
}

/// The `access` of an [`UnresolvedRead`].
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "lowercase")]
pub enum ReadAccess {
    Read,
}

impl UnresolvedSite {
    pub fn path_mut(&mut self) -> &mut PathBuf {
        match self {
            Self::Call(c) => &mut c.path,
            Self::Read(r) => &mut r.path,
            Self::Write(w) => &mut w.path,
        }
    }

    /// The file of the site and its span there.
    fn place_mut(&mut self) -> (&Path, &mut Span) {
        match self {
            Self::Call(c) => (&c.path, &mut c.span),
            Self::Read(r) => (&r.path, &mut r.span),
            Self::Write(w) => (&w.path, &mut w.span),
        }
    }

    /// Renders the line and column of the site from `sources`.
    fn render(&mut self, sources: &dyn Sources) {
        let (path, line, column, span) = match self {
            Self::Call(c) => (&c.path, &mut c.line, &mut c.column, c.span),
            Self::Read(r) => (&r.path, &mut r.line, &mut r.column, r.span),
            Self::Write(w) => (&w.path, &mut w.line, &mut w.column, w.span),
        };
        (*line, *column) = sources.position(path, span.start);
    }
}

impl RelatedLocation {
    /// Renders the line and column of the location, and its message, from `sources`.
    pub fn render(&mut self, sources: &dyn Sources) {
        (self.line, self.column) = sources.position(&self.path, self.span.start);
        self.message.render(sources);
    }
}

/// What reports share that output may fold into one ([`Diagnostic::fold_key`]): a text naming
/// the shared cause, and the places of the sites that share its fix (the blocking call a helper
/// makes, the writes a property is read after).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct FoldKey {
    pub text: String,
    pub places: Vec<Place>,
}

/// Minimal byte-span text edit (preserves formatting and comments).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct TextEdit {
    /// The bytes to replace.
    pub span: Span,
    /// The text that takes their place.
    #[schemars(with = "String")]
    pub replacement: Text,
}

/// What happens in the code a rule reports, which sets its default severity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum Consequence {
    /// A bug that can be critical: a wrong result, an exception, a lost update, a deadlock, an
    /// event loop held up for every other task, or a broken contract.
    Bug,
    /// A bug that is rarely harmful: a promise the code makes is broken, such as a read-only
    /// annotation, where the callers seldom notice; or a bug the first test that runs the code
    /// shows, such as a generator whose body never runs.
    MinorBug,
    /// Slower code that computes the right result.
    Slowdown,
}

/// Whether a report can be wrong about the code. A report's claim is a conjunction of
/// premises (its rule page lists them under "What a report states").
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Certainty {
    /// Every premise of the claim was established, under the assumptions R1-R10, and the rule's
    /// reports were checked on the measurement corpus with none wrong: a wrong one is a bug.
    Exact,
    /// A premise of the claim may be unknown, which does not stop the report: it can be wrong
    /// about the code.
    Heuristic,
}

impl Certainty {
    pub const fn word(self) -> &'static str {
        match self {
            Self::Exact => "exact",
            Self::Heuristic => "heuristic",
        }
    }

    /// The certainty of a report whose own premises give `self`, from a rule whose reports are
    /// at most `rule`: a premise the report did not establish makes it heuristic, and so does
    /// a rule that is not certified.
    #[must_use]
    pub const fn at_most(self, rule: Self) -> Self {
        match (self, rule) {
            (Self::Exact, Self::Exact) => Self::Exact,
            _ => Self::Heuristic,
        }
    }

    /// The SARIF `reportingDescriptor.properties.precision` GitHub code scanning reads: the
    /// scale of CodeQL's `@precision` (`very-high`, `high`, `medium`, `low`).
    const fn sarif_precision(self) -> &'static str {
        match self {
            Self::Exact => "very-high",
            Self::Heuristic => "medium",
        }
    }

    /// The label every output adds to a report: only heuristic reports get one.
    pub const fn label(self) -> Option<&'static str> {
        match self {
            Self::Exact => None,
            Self::Heuristic => Some(Self::Heuristic.word()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct Diagnostic {
    /// The file, as `heki check` prints paths: relative to the working directory, with forward
    /// slashes.
    #[serde(serialize_with = "report_path")]
    #[schemars(with = "String")]
    pub path: PathBuf,
    /// The 1-based line of the report.
    pub line: u32,
    /// The 1-based byte column of the report.
    pub column: u32,
    /// The byte span of the reported code in `path`.
    pub span: Span,
    /// The qualified name of the function the report is in; empty at module level.
    pub qualname: String,
    /// The code of the rule that reports (`EFF101`).
    pub rule_code: String,
    /// The name of the rule (`async-blocking-call`).
    pub rule_slug: String,
    /// What the report is about: the call, name, or module it names. It names no line, so its
    /// baseline key stays when an edit moves the code.
    #[schemars(with = "String")]
    pub target: KeyText,
    /// The severity of the report, from its rule or the configuration.
    pub severity: Severity,
    /// The certainty of the report, written by every output format: its rule's, or heuristic
    /// where the report did not establish a premise its rule's exact reports have (an `OPT`
    /// report whose rewrite is not proven).
    pub certainty: Certainty,
    /// What happens in the code the report is about, as its rule declares: a bug, a minor bug,
    /// or a slowdown, which text output lists after the bugs as an improvement. `None` for a
    /// report of no rule (`invalid-syntax`, a report on a suppression comment).
    #[serde(default)]
    pub consequence: Option<Consequence>,
    /// One sentence saying what happens, without advice.
    #[schemars(with = "String")]
    pub message: Text,
    /// What to do about it (`= help:` in the full output); `None` when the rule has no advice
    /// for the report.
    #[serde(default)]
    #[schemars(with = "Option<String>")]
    pub help: Option<Text>,
    /// What shows the claim holds, when the rule keeps it.
    #[schemars(with = "Option<String>")]
    pub evidence: Option<Text>,
    /// What keeps the rewrite of an `OPT` report from being safe; none otherwise.
    #[schemars(with = "Option<String>")]
    pub blocker: Option<Text>,
    /// The other places the report is about: the hops of a call chain, a definition.
    pub related: Vec<RelatedLocation>,
    /// Where the configuration defines the contracts a contract report is of: each contract,
    /// then the entry of it the report names as its target. Written to JSON only when not
    /// empty; SARIF and the language server add them to the related locations.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub contract_locations: Vec<ContractLocation>,
    /// The edits of the report's fix, as byte spans of `path`; none when the report has no fix.
    pub fix: Option<Vec<TextEdit>>,
    /// Distinct violation sites the diagnostic stands for (at least 1): a contract report at the
    /// caller of a private helper covers every write, read, or call inside it, and an effect
    /// boundary report every forbidden site its scope function reaches. Ratchet baselines count
    /// sites, so a second violation behind a recorded report is a regression. Written to JSON
    /// only when above 1.
    #[serde(default = "one", skip_serializing_if = "is_one")]
    pub sites: u32,
    /// Every site of an effect boundary's `unresolved-calls`, `unresolved-writes`, or
    /// `unresolved-reads` report (`sites` counts them), ordered by path, line, and column: those
    /// the walk from the scope function records, not the code behind them, which heki does not
    /// follow. Written to JSON only when not empty; no other output writes them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unresolved_sites: Vec<UnresolvedSite>,
    /// What the report shares with others that output may fold into one: the blocking root cause
    /// and effect of an `async def` boundary (`EFF101` / `EFF105`), with the blocking call a
    /// helper on its chain makes, so that sites reaching the API through different helpers stay
    /// apart (each is a fix of its own); the property and the writes a `MUT111` reader reads it
    /// after, which one invalidation at those writes fixes. Folding happens after
    /// suppressions and baselines, which see every report (`heki_rules::fold_root_causes`).
    #[serde(skip)]
    pub fold_key: Option<FoldKey>,
    /// Why a heuristic report of an exact rule is not exact: the premises of its claim it did
    /// not establish and the conditions of the exact tier that are no premise, each with its
    /// cause; filled only when the run asks for them (`heki recommend` counts them), and written
    /// by no output format.
    #[serde(skip)]
    pub open_records: Vec<OpenRecord>,
    /// The contracts the report is of, by their place in the configuration's array of its
    /// rule's contract kind (`write-owners` for `MUT201` and `MUT205`, `read-owners` for
    /// `MUT203` and `MUT206`, `call-owners` for `MUT204` and `MUT207`, `effect-boundaries` for
    /// `EFF201`, `invalidation` for `MUT208`, `import-boundaries` for `IMP201` and `IMP202`,
    /// `readonly-returns` for `MUT202`, `walk-mirrors` for `MUT209`: those under whose sharing the change is one), sorted:
    /// one report at an access several contracts find stands for each of them. Empty for the
    /// other rules; written by no output format.
    #[serde(skip)]
    pub contracts: Vec<u32>,
    /// For each of [`Self::contracts`] whose entry the access matched by its pattern rather than
    /// by the entry's text (`EFF201`, `MUT208`, `IMP201`), that entry: the first the access
    /// matches, as the report's target names it. [`Self::contract_locations`] points at it, and
    /// at the entry whose text is the target for the other contracts. Written by no output
    /// format.
    #[serde(skip)]
    pub contract_entries: Vec<ContractEntry>,
    /// The public project functions that do what a contract report shows from a place its
    /// contract allows, at most three, by fully qualified name: its help names them. Empty for the other
    /// reports and when there is none; written to JSON only when not empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allowed_examples: Vec<AllowedExample>,
    /// The report stands for a group of modules, which its `target` lists (`IMP101`): its
    /// baseline key names no file or function, and an entry of a group holding every one of
    /// them covers it, wherever the report sits. Written by no output format.
    #[serde(skip)]
    pub group: bool,
    /// The target a Ratchet baseline keys the report by, when it is not `target`: an exact report
    /// naming the call every implementation runs (`EFF101`, `EFF103`) keys by the call of the
    /// shortest chain, as its heuristic tier names it, so that a change of tier stays within one
    /// entry. Written by no output format.
    #[serde(skip)]
    pub key_target: Option<String>,
    /// For a report of a name a `from` import takes from a module (`IMP201`, whose `target` is
    /// `m.n`), the module `m`: a baseline entry of the module, as baselines keyed these reports
    /// before they named the import, covers the names it has no entry for, until
    /// `--update-baseline` rewrites it per name. Written by no output format.
    #[serde(skip)]
    pub key_module: Option<String>,
    /// What the code of a contract report reaches ([`Reached`]): a version 8 baseline keys the
    /// report by each of them instead of `target`, which names the contract's entry as the
    /// configuration spells it. Empty for the other reports. Written by no output format.
    #[serde(skip)]
    pub reached: Vec<Reached>,
    /// The function a version 8 baseline keys the report by, when it is not `qualname`: the
    /// cached property a `MUT101` or `MUT111` report is of (`Class.prop`), so that every write
    /// that can leave it stale, and every read that can see a stale value, counts under one
    /// entry of its file. Written by no output format.
    #[serde(skip)]
    pub key_qualname: Option<String>,
    /// The targets and sites of the reports of other contracts at the same place that reach
    /// the same as this one, which it stands for: a baseline before version 8 keys them apart.
    /// Written by no output format.
    #[serde(skip)]
    pub folded: Vec<(String, u32)>,
    /// A contract of the report has `fail = true`, `lint.fail` names its rule, or a report it
    /// takes fails the run ([`Self::takes_report_of`]): the report fails the run whatever its
    /// tier and severity ([`Self::fails_run`]). Set once the contracts of a report are known
    /// (`heki_rules::check_project`) and written by no output format.
    #[serde(skip)]
    pub fails_run_by_config: bool,
    /// A contract of the report has `baseline = "never"`: a Ratchet baseline neither records the
    /// report nor lets an entry cover it ([`RatchetBaseline::keep_regressions`],
    /// [`baseline_counts`]). Set with [`Self::fails_run_by_config`]; written by no output format.
    #[serde(skip)]
    pub baseline_never: bool,
    /// What a report is about where a contract rule and a default rule can report one finding
    /// at one place: the effect, the calls to it and the calls that have it, with their places
    /// (`EFF101`, `EFF105`, and `EFF201` for a forbidden effect), the member a write changes
    /// (`MUT101`), the cached function whose result changes (`MUT114`). A contract report without one names a
    /// finding by what it reaches ([`Self::reached`]) or targets. Written by no output format.
    #[serde(skip)]
    pub finding: Option<String>,
    /// Where the reported call runs one of several targets: the calls an exact claim of a
    /// blocking call names (`EFF101`, `EFF105`: the call each target ends in), and the calls of
    /// those targets an effect boundary forbids (`EFF201`). A contract report stands for an exact
    /// default report only when it forbids each call that claim names
    /// ([`Self::takes_report_of`]). Empty for the other reports. Written by no output format.
    #[serde(skip)]
    pub claim_sinks: Vec<String>,
    /// The reports of a default rule this contract report takes the place of: those of its site
    /// whose finding it reaches ([`Self::finding`]). The report has the stronger tier of theirs
    /// and its own, fails the run and is as severe where one of them does, and where a comment
    /// suppresses this report but not them, they are shown. Set once every rule has reported
    /// (`heki_rules::check_project`) and written by no output format.
    #[serde(skip)]
    pub takes_report_of: Vec<Diagnostic>,
}

/// Why a heuristic report of an exact rule is not exact.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpenRecord {
    /// A premise of its claim is open: the claim may be false.
    Premise(OpenPremise),
    /// A condition of the exact tier that is no premise of the claim is open: the claim holds
    /// either way.
    Condition(OpenCondition),
}

impl From<OpenPremise> for OpenRecord {
    fn from(premise: OpenPremise) -> Self {
        Self::Premise(premise)
    }
}

/// What a condition of the exact tier that is no premise of the claim is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Axis {
    /// Whether the change pays off (Safety × Profitability: the claim is about safety).
    Profitability,
}

/// A condition of the exact tier that is no premise of the claim, left open by a report, and
/// why (`heki_rules::premises::ConditionCause`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct OpenCondition {
    pub axis: Axis,
    /// The condition's name (`heki_rules::premises::Condition`).
    pub condition: &'static str,
    /// The cause, unique within its condition.
    pub cause: &'static str,
    /// Where the condition is open: a loop.
    pub at: Option<RelatedLocation>,
    /// What the cause's statement leaves out.
    pub detail: Option<String>,
}

/// A premise of an exact claim that a report left open, and why
/// (`heki_rules::premises::OpenCause`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct OpenPremise {
    /// The premise's name in the premise table.
    pub premise: &'static str,
    /// The cause, unique within its premise.
    pub cause: &'static str,
    /// Where the premise is open: the call of a chain's hop, or a loop.
    pub at: Option<RelatedLocation>,
    /// What the cause's statement leaves out: the function or class it is about.
    pub detail: Option<String>,
}

fn one() -> u32 {
    1
}

#[allow(clippy::trivially_copy_pass_by_ref)] // `skip_serializing_if` passes a reference.
fn is_one(n: &u32) -> bool {
    *n == 1
}

impl Diagnostic {
    /// Deterministic report order: path, position, rule, target.
    pub fn sort_key(&self) -> (&Path, u32, u32, &str, &str) {
        (
            &self.path,
            self.line,
            self.column,
            &self.rule_code,
            self.target.as_str(),
        )
    }

    /// Renders what the report shows of its places from `sources`: its line and column, those of
    /// its related locations and of its unresolved sites (which then order by place), and the
    /// places its texts name.
    pub fn render(&mut self, sources: &dyn Sources) {
        (self.line, self.column) = sources.position(&self.path, self.span.start);
        let open_at = (self.open_records.iter_mut()).filter_map(|r| match r {
            OpenRecord::Premise(p) => p.at.as_mut(),
            OpenRecord::Condition(c) => c.at.as_mut(),
        });
        for r in self.related.iter_mut().chain(open_at) {
            r.render(sources);
        }
        for s in &mut self.unresolved_sites {
            s.render(sources);
        }
        self.unresolved_sites.sort();
        self.target.render(sources);
        self.message.render(sources);
        for text in [&mut self.help, &mut self.evidence, &mut self.blocker]
            .into_iter()
            .flatten()
        {
            text.render(sources);
        }
        for edit in self.fix.iter_mut().flatten() {
            edit.replacement.render(sources);
        }
    }

    /// Moves the places the report holds in the file at `path` to where `to` puts them: its own
    /// and its fix's spans when it is in that file, those of its related locations, unresolved
    /// sites, and fold key, and the places its texts name (which [`Self::render`] then renders
    /// again, with its lines and columns). None when `to` gives no place for one.
    pub fn relocate(&mut self, path: &Path, to: &dyn Fn(Span) -> Option<Span>) -> Option<()> {
        let at = |file: &Path, span: &mut Span| {
            if file == path {
                *span = to(*span)?;
            }
            Some(())
        };
        at(&self.path, &mut self.span)?;
        for edit in self.fix.iter_mut().flatten() {
            at(&self.path, &mut edit.span)?;
            edit.replacement.relocate(path, to)?;
        }
        let open_at = (self.open_records.iter_mut()).filter_map(|r| match r {
            OpenRecord::Premise(p) => p.at.as_mut(),
            OpenRecord::Condition(c) => c.at.as_mut(),
        });
        for r in self.related.iter_mut().chain(open_at) {
            at(&r.path, &mut r.span)?;
            r.message.relocate(path, to)?;
        }
        for s in &mut self.unresolved_sites {
            let (file, span) = s.place_mut();
            at(file, span)?;
        }
        for p in self.fold_key.iter_mut().flat_map(|k| &mut k.places) {
            at(&p.path, &mut p.span)?;
        }
        self.target.relocate(path, to)?;
        let texts = [&mut self.help, &mut self.evidence, &mut self.blocker];
        for text in std::iter::once(&mut self.message).chain(texts.into_iter().flatten()) {
            text.relocate(path, to)?;
        }
        Some(())
    }

    /// Whether the report makes a run fail (exit code 1) when `fail_on` is the least severity
    /// that does: an `error`, or any report at `warning`. A report of a contract with
    /// `fail = true`, or of a rule `lint.fail` names, fails it whatever `fail_on` is (its
    /// severity is then `error`).
    pub fn fails_run(&self, fail_on: Severity) -> bool {
        self.fails_run_by_config || self.severity == Severity::Error || fail_on == Severity::Warning
    }
}

/// Sort diagnostics into report order.
pub fn sort_diagnostics(diags: &mut [Diagnostic]) {
    diags.sort_by(|a, b| a.sort_key().cmp(&b.sort_key()));
}

// ------------------------------------------------------------------------------ output formats

/// `--output-format` values.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OutputFormat {
    Full,
    Concise,
    Json,
    /// GitHub Actions workflow commands.
    Github,
    Sarif,
}

/// How reports write a path: with `/` separators on every platform. Only Windows separates
/// with `\\`; elsewhere it is a character of the file name and stays.
pub fn path_text(p: &Path) -> String {
    let text = p.to_string_lossy();
    #[cfg(windows)]
    {
        text.replace('\\', "/")
    }
    #[cfg(not(windows))]
    text.into_owned()
}

/// [`path_text`] as the bytes of the name, whatever they are: a name that is not UTF-8 stays as
/// it is, for the places that write it back to a tool that reads names (a patch header).
pub fn path_bytes(p: &Path) -> Vec<u8> {
    #[cfg(unix)]
    {
        std::os::unix::ffi::OsStrExt::as_bytes(p.as_os_str()).to_vec()
    }
    #[cfg(not(unix))]
    path_text(p).into_bytes()
}

/// `path` as a relative URI reference (SARIF `artifactLocation.uri`): every byte but the
/// unreserved characters and `/` percent-encoded, so `#`, `?`, `%`, and spaces stay part of
/// the path.
fn path_uri(path: &Path) -> String {
    let mut out = String::new();
    for b in path_text(path).bytes() {
        if b.is_ascii_alphanumeric() || b"-._~/".contains(&b) {
            out.push(char::from(b));
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

/// SARIF `artifactLocation` of `path`. A relative path is relative to the checkout root, which
/// `uriBaseId` names (`%SRCROOT%`, the base GitHub Code Scanning resolves from the repository
/// root); the root's own location stays out of the output, so it does not depend on the machine.
/// An absolute path (a file outside the root) is a plain uri.
fn artifact_location(path: &Path) -> serde_json::Value {
    if path.is_relative() {
        serde_json::json!({ "uri": path_uri(path), "uriBaseId": "%SRCROOT%" })
    } else {
        serde_json::json!({ "uri": path_uri(path) })
    }
}

/// What a [`RunNotice`] is about, as SARIF 2.1.0 tells conditions of a run apart: a condition
/// met while running (3.20.21, `toolExecutionNotifications`), or one of the tool's
/// configuration (3.20.22, `toolConfigurationNotifications`), which is meant for whoever
/// configures heki rather than for the developers of the analyzed code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoticeKind {
    /// A file the run could not read or parse, a baseline update it refused, or an analysis it
    /// could not finish.
    Execution,
    /// An entry of the configuration or of the baseline that a setting judges, named by the
    /// setting (`unmatched-contract-entries`).
    Configuration(&'static str),
}

/// A condition of the run rather than a report on the analyzed code. An `error` fails the run:
/// GitHub output writes it as an annotation, SARIF as a notification of the run's invocation,
/// which then did not execute successfully; the other formats leave it to the lines the caller
/// writes to stderr ([`RunNotice::line`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunNotice {
    pub kind: NoticeKind,
    pub level: Severity,
    /// The file the condition is in, when it has one: the analyzed file, or the configuration or
    /// baseline file that holds the entry.
    pub path: Option<PathBuf>,
    /// The 1-based line and byte column in `path`, when the condition has one.
    pub position: Option<(u32, u32)>,
    pub message: String,
}

impl RunNotice {
    /// The notice as one line of the log, `error: <message>`.
    pub fn line(&self) -> String {
        format!("{}: {}", self.level.word(), self.message)
    }

    /// Whether the notice fails the run.
    pub fn fails(&self) -> bool {
        self.level == Severity::Error
    }
}

/// Render diagnostics, and in GitHub and SARIF output the `notices` of the run. `source_line(path, line)` returns
/// the 1-based source line for `full`. Only the text formats (`full` and `concise`) take
/// `styles`; the others are read by programs and never hold escape codes.
pub fn render(
    diags: &[Diagnostic],
    notices: &[RunNotice],
    format: OutputFormat,
    styles: &Stylesheet,
    source_line: &dyn Fn(&Path, u32) -> Option<String>,
) -> String {
    match format {
        OutputFormat::Full => render_full(diags, styles, source_line),
        OutputFormat::Concise => render_concise(diags, styles),
        OutputFormat::Json => {
            // Diagnostics hold strings, numbers, and paths (written lossily by `report_path`).
            let mut s = serde_json::to_string_pretty(diags).expect("diagnostics serialize");
            s.push('\n');
            s
        }
        OutputFormat::Github => render_github(diags, notices),
        OutputFormat::Sarif => {
            let mut s = serde_json::to_string_pretty(&sarif(diags, notices, source_line))
                .expect("a `serde_json::Value` always serializes");
            s.push('\n');
            s
        }
    }
}

/// The bracketed label of a report in the full and concise formats: its final severity, then
/// `heuristic` when its certainty is not exact (`[error, heuristic]`).
fn severity_label(d: &Diagnostic, styles: &Stylesheet) -> String {
    let severity = styles.severity(d.severity);
    let label = d.certainty.label().map(|l| format!(", {l}"));
    format!(
        "[{}{}]",
        paint(severity, d.severity.word()),
        label.unwrap_or_default()
    )
}

fn render_full(
    diags: &[Diagnostic],
    styles: &Stylesheet,
    source_line: &dyn Fn(&Path, u32) -> Option<String>,
) -> String {
    let mut out = String::new();
    let equals = paint(styles.gutter, '=');
    for d in diags {
        let path = path_text(&d.path);
        let severity = styles.severity(d.severity);
        // A report of no rule (`invalid-syntax`) has a name only.
        let slug = (d.rule_slug != d.rule_code).then(|| format!(" ({})", d.rule_slug));
        let _ = writeln!(
            out,
            "{} {}{} {} {}",
            styles.location(&path, d.line, d.column),
            paint(styles.rule_code, &d.rule_code),
            slug.unwrap_or_default(),
            severity_label(d, styles),
            d.message.as_str()
        );
        if let Some(text) = source_line(&d.path, d.line) {
            write_excerpt(&mut out, styles, severity, &text, d.line, d.column);
        }
        for r in &d.related {
            let _ = writeln!(
                out,
                "  {equals} {}: {} {}",
                paint(styles.related, "related"),
                styles.location(&path_text(&r.path), r.line, r.column),
                r.message.as_str()
            );
        }
        if let Some(help) = &d.help {
            let _ = writeln!(
                out,
                "  {equals} {}: {}",
                paint(styles.help, "help"),
                help.as_str()
            );
        }
        out.push('\n');
    }
    out
}

/// The source line `text` (line `line`) with a caret under byte column `column`, painted in
/// `caret`.
fn write_excerpt(
    out: &mut String,
    styles: &Stylesheet,
    caret: anstyle::Style,
    text: &str,
    line: u32,
    column: u32,
) {
    let bar = paint(styles.gutter, '|');
    let gutter = line.to_string().len();
    let _ = writeln!(out, "{:gutter$} {bar}", "");
    let _ = writeln!(
        out,
        "{} {}",
        paint(styles.gutter, format_args!("{line} |")),
        text.trim_end()
    );
    let _ = writeln!(
        out,
        "{:gutter$} {bar} {}{}",
        "",
        caret_padding(text, column),
        paint(caret, '^')
    );
}

/// A failure of a command ([`heki_env::Problem`]) in the layout of a report: `error:`, where
/// the cause is, the message, the source line under it, then what to do (`= help:`) and the
/// page of the documentation (`= docs:`).
pub fn render_problem(
    problem: &heki_env::Problem,
    styles: &Stylesheet,
    source_line: &dyn Fn(&Path, u32) -> Option<String>,
) -> String {
    let mut out = String::new();
    let equals = paint(styles.gutter, '=');
    let _ = write!(out, "{}: ", paint(styles.error, "error"));
    let excerpt = problem.location.as_ref().and_then(|at| {
        let path = path_text(&at.path);
        match at.position {
            Some((line, column)) => {
                let _ = write!(out, "{} ", styles.location(&path, line, column));
                source_line(&at.path, line).map(|text| (text, line, column))
            }
            None => {
                let _ = write!(
                    out,
                    "{}{} ",
                    paint(styles.path, path),
                    paint(styles.separator, ':')
                );
                None
            }
        }
    });
    let _ = writeln!(out, "{}", problem.message);
    if let Some((text, line, column)) = excerpt {
        write_excerpt(&mut out, styles, styles.error, &text, line, column);
    }
    for help in &problem.help {
        let _ = writeln!(out, "  {equals} {}: {help}", paint(styles.help, "help"));
    }
    if let Some(docs) = problem.docs {
        let _ = writeln!(
            out,
            "  {equals} {}: {}",
            paint(styles.help, "docs"),
            docs.url()
        );
    }
    out
}

/// Line `line` (1-based) of the file at `path`, read from the disk.
pub fn file_line(path: &Path, line: u32) -> Option<String> {
    let text = heki_ast::read_source(path).ok()?;
    heki_ast::LineIndex::from_source(&text)
        .line_text(&text, line)
        .map(str::to_owned)
}

/// Source files read from the disk once per path, with their line index: one render prints many
/// excerpts of the same file.
#[derive(Default)]
pub struct FileLines {
    files: std::cell::RefCell<BTreeMap<PathBuf, Option<(String, heki_ast::LineIndex)>>>,
}

impl FileLines {
    /// Line `line` (1-based) of the file at `path`; the file is read on the first request.
    pub fn line(&self, path: &Path, line: u32) -> Option<String> {
        let mut files = self.files.borrow_mut();
        let (text, index) = files
            .entry(path.to_path_buf())
            .or_insert_with(|| {
                let text = heki_ast::read_source(path).ok()?;
                let index = heki_ast::LineIndex::from_source(&text);
                Some((text, index))
            })
            .as_ref()?;
        index.line_text(text, line).map(str::to_owned)
    }
}

/// The text of `line` before 1-based byte column `column` (cut back to a character boundary).
fn before_column(line: &str, column: u32) -> &str {
    let mut end = usize::try_from(column.saturating_sub(1))
        .unwrap_or(usize::MAX)
        .min(line.len());
    while !line.is_char_boundary(end) {
        end -= 1;
    }
    &line[..end]
}

/// What puts the caret under byte column `column` of the printed `line`: a tab where the line
/// has one (the terminal expands both alike), else as many spaces as each character is wide.
fn caret_padding(line: &str, column: u32) -> String {
    before_column(line, column)
        .chars()
        .map(|c| match c {
            '\t' => "\t".to_owned(),
            c => " ".repeat(display_width(c)),
        })
        .collect()
}

/// Terminal columns a character takes: none for combining marks and zero-width characters,
/// two for East Asian wide and fullwidth characters and emoji, else one.
fn display_width(c: char) -> usize {
    const ZERO: &[(u32, u32)] = &[
        (0x0300, 0x036F),
        (0x0483, 0x0489),
        (0x0591, 0x05BD),
        (0x0610, 0x061A),
        (0x064B, 0x065F),
        (0x1AB0, 0x1AFF),
        (0x1DC0, 0x1DFF),
        (0x200B, 0x200F),
        (0x20D0, 0x20FF),
        (0xFE00, 0xFE0F),
        (0xFE20, 0xFE2F),
    ];
    const WIDE: &[(u32, u32)] = &[
        (0x1100, 0x115F),
        (0x2E80, 0x303E),
        (0x3041, 0x33FF),
        (0x3400, 0x4DBF),
        (0x4E00, 0x9FFF),
        (0xA000, 0xA4CF),
        (0xAC00, 0xD7A3),
        (0xF900, 0xFAFF),
        (0xFE30, 0xFE4F),
        (0xFF00, 0xFF60),
        (0xFFE0, 0xFFE6),
        (0x1F300, 0x1F64F),
        (0x1F900, 0x1F9FF),
        (0x20000, 0x2FFFD),
        (0x30000, 0x3FFFD),
    ];
    let within = |ranges: &[(u32, u32)]| {
        ranges
            .iter()
            .any(|&(lo, hi)| (lo..=hi).contains(&(c as u32)))
    };
    if within(ZERO) {
        0
    } else if within(WIDE) {
        2
    } else {
        1
    }
}

fn render_concise(diags: &[Diagnostic], styles: &Stylesheet) -> String {
    let mut out = String::new();
    for d in diags {
        let _ = writeln!(
            out,
            "{} {} {} {}",
            styles.location(&path_text(&d.path), d.line, d.column),
            paint(styles.rule_code, &d.rule_code),
            severity_label(d, styles),
            d.message.as_str()
        );
    }
    out
}

/// Text as a GitHub Actions log line or command message holds it: `%`, CR, and LF escaped, so
/// it never starts a line of its own (a line starting with `::` is a workflow command).
pub fn github_escape(s: &str) -> String {
    gh_escape(s, false)
}

/// GitHub workflow-command escaping (`%`, CR, LF; plus `:` / `,` inside properties).
fn gh_escape(s: &str, property: bool) -> String {
    let mut out = s
        .replace('%', "%25")
        .replace('\r', "%0D")
        .replace('\n', "%0A");
    if property {
        out = out.replace(':', "%3A").replace(',', "%2C");
    }
    out
}

/// One workflow command per report at its severity: GitHub shows an `error` annotation as a
/// failure, and an `error` fails the run whatever `fail-on` is ([`Diagnostic::fails_run`]). Then
/// one per notice at its level, titled by the setting that judged it.
fn render_github(diags: &[Diagnostic], notices: &[RunNotice]) -> String {
    let mut out = String::new();
    for d in diags {
        let level = d.severity;
        let label = d.certainty.label().map(|l| format!(" ({l})"));
        let mut body = d.message.to_string();
        for r in &d.related {
            let _ = write!(
                body,
                "\nrelated: {}:{}:{}: {}",
                path_text(&r.path),
                r.line,
                r.column,
                r.message.as_str()
            );
        }
        let _ = writeln!(
            out,
            "::{} file={},line={},col={},title={}::{}",
            level.word(),
            gh_escape(&path_text(&d.path), true),
            d.line,
            d.column,
            gh_escape(
                &format!("heki {}{}", d.rule_code, label.unwrap_or_default()),
                true
            ),
            gh_escape(&body, false)
        );
    }
    for n in notices {
        let title = match n.kind {
            NoticeKind::Execution => "heki".to_owned(),
            NoticeKind::Configuration(setting) => format!("heki {setting}"),
        };
        let mut params: Vec<String> = (n.path.iter())
            .map(|p| format!("file={}", gh_escape(&path_text(p), true)))
            .collect();
        params
            .extend((n.position.iter()).map(|(line, column)| format!("line={line},col={column}")));
        params.push(format!("title={}", gh_escape(&title, true)));
        let _ = writeln!(
            out,
            "::{} {}::{}",
            n.level.word(),
            params.join(","),
            gh_escape(&n.message, false)
        );
    }
    out
}

/// SARIF 2.1.0 log with one run (`runs[0].tool.driver.name = "heki"`). Columns are in UTF-16
/// code units (SARIF's default `columnKind`), converted from the byte columns of diagnostics
/// with `source_line(path, line)`. A result's help goes into its property bag
/// (`properties.help`): `reportingDescriptor.help` is one text per rule, while help may name
/// the reported object, and a result has no help property of its own. Certainty goes into the
/// property bags as GitHub code scanning reads them: a rule descriptor's `precision` is that of
/// the rule's least certain report, and a heuristic descriptor and a heuristic result get the
/// tag `heuristic`. The run's one invocation lists the notices (3.20.21, 3.20.22), each with the
/// setting that judged it as its `descriptor`, and did not execute successfully when one of them
/// is an `error` (3.20.14).
pub fn sarif(
    diags: &[Diagnostic],
    notices: &[RunNotice],
    source_line: &dyn Fn(&Path, u32) -> Option<String>,
) -> serde_json::Value {
    use serde_json::json;
    let mut rules: BTreeMap<&str, (&str, Certainty)> = BTreeMap::new();
    for d in diags {
        rules
            .entry(&d.rule_code)
            .and_modify(|(_, c)| *c = c.at_most(d.certainty))
            .or_insert((&d.rule_slug, d.certainty));
    }
    let location = |path: &Path, line: u32, column: u32| {
        let column = source_line(path, line).map_or(column, |text| {
            u32::try_from(before_column(&text, column).encode_utf16().count() + 1).unwrap_or(column)
        });
        json!({
            "physicalLocation": {
                "artifactLocation": artifact_location(path),
                "region": { "startLine": line, "startColumn": column }
            }
        })
    };
    let results: Vec<serde_json::Value> = diags
        .iter()
        .map(|d| {
            let places = (d.related.iter())
                .map(|r| (&r.path, r.line, r.column, r.message.as_str()))
                .chain(
                    (d.contract_locations.iter())
                        .map(|c| (&c.path, c.line, c.column, c.message.as_str())),
                );
            let related: Vec<serde_json::Value> = places
                .enumerate()
                .map(|(i, (path, line, column, message))| {
                    let mut loc = location(path, line, column);
                    loc["id"] = json!(i);
                    loc["message"] = json!({ "text": message });
                    loc
                })
                .collect();
            let mut result = json!({
                "ruleId": d.rule_code,
                "level": d.severity.word(),
                "message": { "text": d.message },
                "locations": [location(&d.path, d.line, d.column)],
                "relatedLocations": related,
                "partialFingerprints": {
                    "hekiBaselineKey/v1": format!("{}|{}|{}|{}", path_text(&d.path), d.qualname, d.rule_code, d.target.as_str())
                }
            });
            if let Some(help) = &d.help {
                result["properties"]["help"] = json!(help);
            }
            if let Some(label) = d.certainty.label() {
                result["properties"]["tags"] = json!([label]);
            }
            result
        })
        .collect();
    let notification = |n: &RunNotice| {
        let mut notification = json!({
            "level": n.level.word(),
            "message": { "text": n.message },
        });
        let located = n.path.iter().map(|path| {
            let place = match n.position {
                Some((line, column)) => location(path, line, column),
                None => json!({
                    "physicalLocation": { "artifactLocation": artifact_location(path) }
                }),
            };
            ("locations".to_owned(), json!([place]))
        });
        notification.as_object_mut().unwrap().extend(located);
        if let NoticeKind::Configuration(setting) = n.kind {
            notification["descriptor"] = json!({ "id": setting });
        }
        notification
    };
    let mut invocation = json!({
        "executionSuccessful": !notices.iter().any(RunNotice::fails),
        "toolExecutionNotifications": (notices.iter())
            .filter(|n| n.kind == NoticeKind::Execution)
            .map(notification)
            .collect::<Vec<_>>(),
    });
    let configuration: Vec<serde_json::Value> = (notices.iter())
        .filter(|n| n.kind != NoticeKind::Execution)
        .map(notification)
        .collect();
    if !configuration.is_empty() {
        invocation["toolConfigurationNotifications"] = json!(configuration);
    }
    json!({
        "version": "2.1.0",
        "$schema": "https://json.schemastore.org/sarif-2.1.0.json",
        "runs": [{
            "tool": {
                "driver": {
                    "name": "heki",
                    "version": env!("CARGO_PKG_VERSION"),
                    "rules": rules.iter().map(|(code, (slug, certainty))| {
                        let mut properties = json!({ "precision": certainty.sarif_precision() });
                        if let Some(label) = certainty.label() {
                            properties["tags"] = json!([label]);
                        }
                        json!({
                            "id": code,
                            "name": slug,
                            "helpUri": heki_env::problem::rule_page(slug),
                            "properties": properties,
                        })
                    }).collect::<Vec<_>>()
                }
            },
            "invocations": [invocation],
            "results": results
        }]
    })
}

// ------------------------------------------------------------------------------ ratchet

/// Line-number-independent Ratchet baseline key.
/// The key of a group report ([`Diagnostic::group`]) names no file or function (both are
/// empty): its `target` lists the modules of the group.
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, schemars::JsonSchema,
)]
pub struct BaselineKey {
    pub path: String,
    pub qualname: String,
    pub rule_code: String,
    pub target: String,
}

impl BaselineKey {
    /// The target of a report that names no one target: an attribute or a name computed at run
    /// time, or a module heki cannot name.
    pub const ANY_TARGET: &'static str = "*";

    /// Whether an entry of this key may be of any contract of its rule's kind: its target is
    /// [`Self::ANY_TARGET`]. Such an entry names no contracts. Which contracts it is of follows
    /// from the configuration, and a list would change whenever a contract is added or renamed.
    pub fn of_any_contract(&self) -> bool {
        self.target == Self::ANY_TARGET
    }

    /// Whether the key is of a group of modules, which is of no one file.
    pub fn is_group(&self) -> bool {
        self.path.is_empty()
    }

    /// The modules a group key's `target` lists.
    pub fn members(&self) -> BTreeSet<&str> {
        self.target.split(", ").collect()
    }

    /// Whether this group key, of the same rule, lists every module of the group key `other`.
    pub fn holds(&self, other: &BaselineKey) -> bool {
        self.is_group()
            && self.rule_code == other.rule_code
            && other.members().is_subset(&self.members())
    }

    /// The modules of this group key that none of the group keys `others` lists.
    pub fn members_outside(&self, others: &[BaselineKey]) -> Vec<&str> {
        let listed: BTreeSet<&str> = others.iter().flat_map(Self::members).collect();
        self.members()
            .into_iter()
            .filter(|m| !listed.contains(m))
            .collect()
    }

    /// The members this key's target names, each with the file, code, and function of the key:
    /// a contract report of a site that may reach either of several members joins them by `|`
    /// ([`Reached::name`]).
    fn members_reached(&self) -> impl Iterator<Item = MemberOf<'_>> {
        let (path, code, function) = (&self.path, &self.rule_code, &self.qualname);
        (self.target.split('|'))
            .map(move |member| (path.as_str(), code.as_str(), function.as_str(), member))
    }

    /// Whether `other` is in this key's file, of its code, and differs from it in its function
    /// or its target, not both: an entry and a report an upgrade may pair
    /// ([`RatchetBaseline::upgraded`]).
    fn one_part_apart(&self, other: &BaselineKey) -> bool {
        self.path == other.path
            && self.rule_code == other.rule_code
            && ((self.qualname == other.qualname) != (self.target == other.target))
    }
}

/// A member a key names, with the file, code, and function of the key
/// ([`BaselineKey::members_reached`]).
type MemberOf<'k> = (&'k str, &'k str, &'k str, &'k str);

/// What the entries naming a member allow beyond what they matched, and the sites each of them
/// allows so ([`RatchetBaseline::member_pairs`]).
type MemberSites<'k> = (Tally, Vec<(&'k BaselineKey, u32)>);

/// Keys with an item each, by their file, code and function, and by their file, code and target:
/// a key one part apart from another shares one of the two with it
/// ([`BaselineKey::one_part_apart`]), so its lookup meets only the keys of that file and code
/// with its function or its target, never every key.
struct OnePartApart<'k, T> {
    by_function: KeysBy<'k, T>,
    by_target: KeysBy<'k, T>,
}

/// Keys with an item each, by their file, their code, and one more of their parts.
type KeysBy<'k, T> = BTreeMap<(&'k str, &'k str, &'k str), Vec<(&'k BaselineKey, T)>>;

impl<'k, T: Copy> OnePartApart<'k, T> {
    fn of(items: impl IntoIterator<Item = (&'k BaselineKey, T)>) -> Self {
        let mut out = Self {
            by_function: BTreeMap::new(),
            by_target: BTreeMap::new(),
        };
        for (key, item) in items {
            let (path, code) = (key.path.as_str(), key.rule_code.as_str());
            (out.by_function.entry((path, code, key.qualname.as_str())))
                .or_default()
                .push((key, item));
            (out.by_target.entry((path, code, key.target.as_str())))
                .or_default()
                .push((key, item));
        }
        out
    }

    /// The items of the keys one part apart from `key`, with `step` called for each key compared
    /// with it. A key under both of its lookups equals `key`, which is not one part apart from
    /// itself, so no item comes twice.
    fn near<'q>(
        &'q self,
        key: &'q BaselineKey,
        step: &'q dyn Fn(),
    ) -> impl Iterator<Item = T> + 'q {
        let (path, code) = (key.path.as_str(), key.rule_code.as_str());
        let of_function = self.by_function.get(&(path, code, key.qualname.as_str()));
        let of_target = self.by_target.get(&(path, code, key.target.as_str()));
        (of_function.into_iter().flatten())
            .chain(of_target.into_iter().flatten())
            .filter(move |(other, _)| {
                step();
                key.one_part_apart(other)
            })
            .map(|&(_, item)| item)
    }
}

/// The group keys among some keys, by rule and module: the groups a group key shares a module
/// with, or that hold it, are looked up from its modules, never found by a scan of every key. A
/// module is in one import cycle group of a run, so each lookup finds about one candidate.
pub struct Groups<'k> {
    /// The groups listing each module, per rule.
    of_module: BTreeMap<&'k str, BTreeMap<&'k str, Vec<&'k BaselineKey>>>,
}

impl<'k> Groups<'k> {
    pub fn of(keys: impl IntoIterator<Item = &'k BaselineKey>) -> Self {
        let mut of_module: BTreeMap<&str, BTreeMap<&str, Vec<&BaselineKey>>> = BTreeMap::new();
        for key in keys.into_iter().filter(|k| k.is_group()) {
            let of_rule = of_module.entry(key.rule_code.as_str()).or_default();
            for member in key.members() {
                of_rule.entry(member).or_default().push(key);
            }
        }
        Self { of_module }
    }

    /// The groups of `key`'s rule that list `module`.
    fn listing(&self, key: &BaselineKey, module: &str) -> &[&'k BaselineKey] {
        (self.of_module.get(key.rule_code.as_str()))
            .and_then(|of_rule| of_rule.get(module))
            .map_or(&[], Vec::as_slice)
    }

    /// The groups of the group key `key`'s rule that share a module with it, in key order.
    pub fn meeting(&self, key: &BaselineKey) -> BTreeSet<&'k BaselineKey> {
        (key.members().into_iter())
            .flat_map(|module| self.listing(key, module).iter().copied())
            .collect()
    }

    /// The groups that hold the group key `key` ([`BaselineKey::holds`]): each lists its first
    /// module.
    pub fn holding<'a>(
        &'a self,
        key: &'a BaselineKey,
    ) -> impl Iterator<Item = &'k BaselineKey> + 'a {
        let first = key.members().into_iter().next().unwrap_or_default();
        (self.listing(key, first).iter().copied()).filter(move |group| group.holds(key))
    }
}

/// Counts by baseline key, with their [`Groups`].
pub struct KeyCounts<'c> {
    counts: &'c BTreeMap<BaselineKey, Tally>,
    groups: Groups<'c>,
}

impl<'c> KeyCounts<'c> {
    pub fn of(counts: &'c BTreeMap<BaselineKey, Tally>) -> Self {
        Self {
            counts,
            groups: Groups::of(counts.keys()),
        }
    }

    /// The reports that the entry `key` matched: those of its key, or for a group entry, the
    /// groups that share a module with it.
    pub fn found(&self, key: &BaselineKey) -> Tally {
        if key.is_group() {
            (self.groups.meeting(key).into_iter())
                .map(|k| self.counts[k])
                .sum()
        } else {
            self.counts.get(key).copied().unwrap_or_default()
        }
    }
}

impl BaselineKey {
    /// Whether this key, of an unresolved code, may be the report of `resolved`, of the resolved
    /// code of its family, before heki resolved it: in the same function, naming the target of
    /// `resolved` or its member.
    fn may_resolve_to(&self, resolved: &BaselineKey) -> bool {
        self.path == resolved.path
            && self.qualname == resolved.qualname
            && (self.target == resolved.target || self.target == resolved.member())
    }

    /// The member the target names: the last name of its dotted path, without the arguments
    /// a target may require (`plain` for `m.plain(kind=True)`).
    fn member(&self) -> &str {
        let name = (self.target.split_once('(')).map_or(self.target.as_str(), |(name, _)| name);
        name.rsplit_once('.').map_or(name, |(_, member)| member)
    }
}

/// The codes a Ratchet baseline matches as one family, which the rules declare: each code of
/// reports heki could not resolve with the code its reports take once heki resolves them
/// (`MUT207` with `MUT204`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CodeFamilies {
    /// The resolved code of each unresolved code.
    resolved: BTreeMap<String, String>,
}

impl<'a> FromIterator<(&'a str, &'a str)> for CodeFamilies {
    /// The families of the pairs of an unresolved code and its resolved code.
    fn from_iter<I: IntoIterator<Item = (&'a str, &'a str)>>(pairs: I) -> Self {
        let resolved = (pairs.into_iter())
            .map(|(unresolved, resolved)| (unresolved.to_owned(), resolved.to_owned()))
            .collect();
        Self { resolved }
    }
}

impl CodeFamilies {
    /// The unresolved code of the family whose resolved code is `code`.
    fn unresolved_of(&self, code: &str) -> Option<&str> {
        (self.resolved.iter())
            .find(|(_, resolved)| *resolved == code)
            .map(|(unresolved, _)| unresolved.as_str())
    }
}

impl std::fmt::Display for BaselineKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if !self.is_group() {
            write!(f, "{}::{} ", self.path, self.qualname)?;
        }
        write!(f, "{} `{}`", self.rule_code, self.target)
    }
}

/// What the counts of a Ratchet baseline count.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum CountUnit {
    /// Violation sites ([`Diagnostic::sites`]).
    #[default]
    Sites,
    /// Diagnostics: files written before baselines counted sites.
    Diagnostics,
}

impl CountUnit {
    /// What a count counts, for messages (`2 site(s)`).
    pub fn noun(self) -> &'static str {
        match self {
            Self::Sites => "site(s)",
            Self::Diagnostics => "diagnostic(s)",
        }
    }
}

/// The format of a Ratchet baseline, by its `version`. A file keeps the meaning of its format
/// until `--update-baseline` rewrites it in the one this heki writes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum BaselineVersion {
    /// No `version`, or 1: counts diagnostics.
    V1,
    /// Counts violation sites, without telling the heuristic ones apart: any of them may be
    /// exact.
    V2,
    /// Counts violation sites, and how many of them were heuristic: what this heki keeps writing
    /// for a version 3 file.
    V3,
    /// Version 3 with groups that give entries a reason ([`BaselineGroups`]): what this heki
    /// keeps writing for a version 4 file with a group.
    V4,
    /// Version 4 with one inline table per entry and group, the keys that hold their default
    /// (`count = 1`, `heuristic = 0`) left out.
    V5,
    /// Version 5 that names the heki release that wrote it (`written-by`).
    V6,
    /// Version 6 whose entries of contract rules name the contracts their reports are of
    /// ([`EntryContract`]).
    V7,
    /// Version 7 whose entries of contract rules are keyed by what the code reaches
    /// ([`Diagnostic::reached`]), and whose `MUT101` and `MUT111` entries are of the cached
    /// property ([`Diagnostic::key_qualname`]): what every write of this heki gives.
    #[default]
    V8,
}

impl BaselineVersion {
    /// The format of a file whose `version` is `number`, if this heki reads it.
    fn of(number: Option<u32>) -> Option<Self> {
        match number {
            None | Some(1) => Some(Self::V1),
            Some(2) => Some(Self::V2),
            Some(3) => Some(Self::V3),
            Some(4) => Some(Self::V4),
            Some(5) => Some(Self::V5),
            Some(6) => Some(Self::V6),
            Some(7) => Some(Self::V7),
            Some(BASELINE_VERSION) => Some(Self::V8),
            Some(_) => None,
        }
    }

    /// The on-disk `version`.
    pub fn number(self) -> u32 {
        match self {
            Self::V1 => 1,
            Self::V2 => 2,
            Self::V3 => 3,
            Self::V4 => 4,
            Self::V5 => 5,
            Self::V6 => 6,
            Self::V7 => 7,
            Self::V8 => BASELINE_VERSION,
        }
    }

    /// What the counts of this format count.
    pub fn unit(self) -> CountUnit {
        match self {
            Self::V1 => CountUnit::Diagnostics,
            Self::V2 | Self::V3 | Self::V4 | Self::V5 | Self::V6 | Self::V7 | Self::V8 => {
                CountUnit::Sites
            }
        }
    }

    /// Whether an entry records how many of its sites were heuristic.
    pub fn records_heuristic(self) -> bool {
        self >= Self::V3
    }

    /// Whether a report whose shortest chain ends in another call than the one it names
    /// ([`Diagnostic::key_target`]) is keyed by the chain's call. Earlier files keyed it by the
    /// call it names.
    fn keys_by_chain_call(self) -> bool {
        self >= Self::V3
    }

    /// Whether a report is keyed by what its code reaches ([`Diagnostic::reached`]) and by the
    /// cached property it is of ([`Diagnostic::key_qualname`]). Earlier files keyed a contract
    /// report by its contract's entry as the configuration spells it, and every report by its
    /// function.
    fn keys_by_code(self) -> bool {
        self >= Self::V8
    }

    /// The format whose keys a rewrite of a file of this format writes: a file of one inline
    /// table per entry becomes version 8, another keeps its layout and the keys of version 3
    /// ([`RatchetBaseline::rewritten`]).
    pub fn rewritten_keys(self) -> Self {
        if self.is_inline() { Self::V8 } else { Self::V3 }
    }

    /// Whether a rewrite of a file of this format keys a report of a rule another way
    /// ([`Self::rewritten_keys`]): some exact reports of every file before version 3, and of a
    /// file of versions 5 to 7 the reports of a rule version 8 keys by what its code reaches
    /// (`by_code`). Such entries cannot be keyed again without the reports they matched, so a
    /// run that keeps them without deciding them cannot rewrite the file.
    pub fn rewrite_rekeys(self, by_code: bool) -> bool {
        let rewritten = self.rewritten_keys();
        self.keys_by_chain_call() != rewritten.keys_by_chain_call()
            || (by_code && self.keys_by_code() != rewritten.keys_by_code())
    }

    /// Whether entries can be in groups.
    fn has_groups(self) -> bool {
        self >= Self::V4
    }

    /// Whether the file has one inline table per entry, and leaves out a `count` of 1.
    fn is_inline(self) -> bool {
        self >= Self::V5
    }

    /// Whether the file may name the heki release that wrote it.
    fn names_writer(self) -> bool {
        self >= Self::V6
    }

    /// Whether an entry may name the contracts its reports are of.
    pub fn names_contracts(self) -> bool {
        self >= Self::V7
    }
}

/// The first line of a baseline heki writes.
const BASELINE_HEADER: &str =
    "# heki Ratchet baseline: counts may only shrink (`heki check --update-baseline`).\n";

/// The newest baseline format this heki reads and writes ([`BaselineVersion::V8`]).
pub const BASELINE_VERSION: u32 = 8;

/// A heki release, `MAJOR.MINOR.PATCH`, as a baseline's `written-by` names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Release([u64; 3]);

/// The decimal number `$part`, in a constant: a part that is not one fails the build.
macro_rules! decimal {
    ($part:expr) => {
        match u64::from_str_radix($part, 10) {
            Ok(n) => n,
            Err(_) => panic!("a part of the package version is a decimal number"),
        }
    };
}

impl Release {
    /// This heki.
    pub const RUNNING: Self = Self([
        decimal!(env!("CARGO_PKG_VERSION_MAJOR")),
        decimal!(env!("CARGO_PKG_VERSION_MINOR")),
        decimal!(env!("CARGO_PKG_VERSION_PATCH")),
    ]);

    /// The release `text` names, if it is `MAJOR.MINOR.PATCH`.
    fn parse(text: &str) -> Option<Self> {
        let parts: Vec<u64> = (text.split('.'))
            .map(|part| part.parse().ok())
            .collect::<Option<_>>()?;
        parts.try_into().ok().map(Self)
    }
}

impl std::fmt::Display for Release {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let [major, minor, patch] = self.0;
        write!(f, "{major}.{minor}.{patch}")
    }
}

/// The sites (or diagnostics) of a baseline key: an entry's allowance, or what a run found.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Tally {
    pub count: u32,
    /// How many of `count` were heuristic reports.
    pub heuristic: u32,
}

impl Tally {
    /// The sites of `count` that were exact. The heuristic tier states the weaker claim of the
    /// same premises, so an allowance for a heuristic site never covers an exact one.
    pub fn exact(self) -> u32 {
        self.count.saturating_sub(self.heuristic)
    }

    /// What this allowance holds beyond `found`: the sites it allows past those found, and the
    /// exact ones among them past the exact ones found.
    fn beyond(self, found: Self) -> Self {
        let count = self.count.saturating_sub(found.count);
        let exact = (self.exact().saturating_sub(found.exact())).min(count);
        Self {
            count,
            heuristic: count - exact,
        }
    }

    /// Whether `found` needs more than this allowance: more sites, or more exact ones.
    pub fn exceeded_by(self, found: Self) -> bool {
        found.count > self.count || found.exact() > self.exact()
    }

    /// Whether this allowance holds more than `found` needs: `found` does not exceed it and has
    /// fewer sites, or, when the baseline records heuristic sites, fewer exact ones (an exact
    /// report that became heuristic).
    fn shrinks_to(self, found: Self, version: BaselineVersion) -> bool {
        let fewer_exact = version.records_heuristic() && found.exact() < self.exact();
        !self.exceeded_by(found) && (found.count < self.count || fewer_exact)
    }
}

impl std::ops::Add for Tally {
    type Output = Self;

    fn add(self, other: Self) -> Self {
        Self {
            count: self.count + other.count,
            heuristic: self.heuristic + other.heuristic,
        }
    }
}

impl std::iter::Sum for Tally {
    fn sum<I: Iterator<Item = Self>>(iter: I) -> Self {
        iter.fold(Self::default(), |a, b| a + b)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RatchetBaseline {
    pub counts: BTreeMap<BaselineKey, Tally>,
    pub version: BaselineVersion,
    /// The heki release that wrote the file, when it names one (version 6).
    pub written_by: Option<Release>,
    pub groups: BaselineGroups,
    /// The contracts the reports of each entry that names them are of (version 7). They are no
    /// part of a key or a count: renaming or moving a contract changes no key through them, and
    /// the next write names the contracts again. An entry of any contract
    /// ([`BaselineKey::of_any_contract`]) has none, also when an older file listed them.
    pub contracts: BTreeMap<BaselineKey, BTreeSet<EntryContract>>,
    /// The codes whose entries match each other's reports ([`Self::with_families`]); no part
    /// of the file.
    #[serde(skip)]
    pub families: CodeFamilies,
}

/// A contract the reports of a baseline entry are of: its `name`, or, in a file an older heki
/// wrote, the position of a contract without one in the configuration's array of its kind, from
/// 1. The kind is the one of the entry's rule (`call-owners` for `MUT204`).
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(untagged)]
pub enum EntryContract {
    /// The `name` of the contract.
    Name(String),
    /// The position of a contract without a `name`, from 1, as an older heki named it: this
    /// one names such a contract by its subject.
    Position(std::num::NonZeroU32),
}

/// The groups of a baseline of version 4: each says why its entries are allowed. They are no
/// part of a key or a count.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BaselineGroups {
    /// The reason of each group, by name.
    pub reasons: BTreeMap<String, String>,
    /// The group of each entry that is in one.
    pub of: BTreeMap<BaselineKey, String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RatchetComparison {
    pub regressions: Vec<Regression>,
    pub stale_entries: Vec<StaleEntry>,
}

/// A report key with more reports than its entry allows (or more exact ones), or a group no
/// entry holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Regression {
    pub key: BaselineKey,
    pub allowed: Tally,
    pub found: Tally,
    /// The recorded groups a group no entry holds shares a module with: the groups it joins.
    pub joins: Vec<BaselineKey>,
}

/// Sites an entry that allows more than it matched gives a report key of its rule and target
/// past its allowance ([`RatchetBaseline::moves`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Move {
    /// The entry the sites leave.
    pub entry: BaselineKey,
    /// The report key they go to.
    pub key: BaselineKey,
    pub sites: Tally,
}

/// An entry that allows more than it matched.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StaleEntry {
    pub key: BaselineKey,
    pub allowed: Tally,
    /// What the entry matched of the current reports ([`KeyCounts::found`]).
    pub found: Tally,
    /// The groups made of a group entry's modules only, which the entry can shrink to.
    pub within: Vec<BaselineKey>,
}

#[derive(Debug, Error)]
pub enum BaselineError {
    #[error("failed to read baseline {path}: {cause}")]
    Read {
        path: PathBuf,
        cause: std::io::Error,
    },
    #[error("failed to write baseline {path}: {cause}")]
    Write {
        path: PathBuf,
        cause: std::io::Error,
    },
    #[error("failed to parse baseline {path}: {cause}")]
    Toml {
        path: PathBuf,
        cause: toml::de::Error,
    },
    #[error(
        "baseline {path} has version {version}; this heki reads versions 1 to {BASELINE_VERSION}"
    )]
    Version { path: PathBuf, version: u32 },
    #[error("baseline {path} lists {key} more than once; keep one entry")]
    Duplicate { path: PathBuf, key: BaselineKey },
    #[error(
        "baseline {path} has groups, which version {version} does not have; set `version = {BASELINE_VERSION}`"
    )]
    GroupsBeforeV4 { path: PathBuf, version: u32 },
    #[error(
        "baseline {path} lists {key} without a `count`, which only version {BASELINE_VERSION} may leave out"
    )]
    MissingCount {
        path: PathBuf,
        key: Box<BaselineKey>,
    },
    #[error(
        "baseline {path} names the heki that wrote it, which version {version} does not; set `version = {BASELINE_VERSION}`"
    )]
    WriterBeforeV6 { path: PathBuf, version: u32 },
    #[error("baseline {path} has `written-by = \"{text}\"`, which is no heki release")]
    Writer { path: PathBuf, text: String },
    #[error(
        "baseline {path} names the contracts of {key}, which version {version} does not; set `version = {BASELINE_VERSION}`"
    )]
    ContractsBeforeV7 {
        path: PathBuf,
        key: Box<BaselineKey>,
        version: u32,
    },
    #[error("baseline {path} declares group `{name}` more than once")]
    DuplicateGroup { path: PathBuf, name: String },
    #[error("baseline {path} gives group `{name}` a blank reason")]
    BlankReason { path: PathBuf, name: String },
    #[error("baseline {path} puts {key} in group `{name}`, which no `[[groups]]` declares")]
    UnknownGroup {
        path: PathBuf,
        key: Box<BaselineKey>,
        name: String,
    },
}

impl heki_env::Explain for BaselineError {
    fn explain(&self) -> heki_env::Problem {
        // `--update-baseline` reads an existing baseline first, so it fails on these two as well.
        let rewrite = "repair the file, or delete or rename it and record it again with `heki check --update-baseline`";
        let (path, message, help) = match self {
            Self::Read { path, cause } => (
                path,
                format!("cannot read the baseline: {cause}"),
                "name an existing file with `--baseline` or `baseline`, or record one with `--update-baseline`",
            ),
            Self::Write { path, cause } => (
                path,
                format!("cannot write the baseline: {cause}"),
                "make the file and its directory writable",
            ),
            Self::Toml { path, cause } => (
                path,
                format!(
                    "invalid baseline: {}",
                    cause.message().trim().replace('\n', "; ")
                ),
                rewrite,
            ),
            Self::Version { path, version } => (
                path,
                format!(
                    "the baseline has version {version}; this heki reads versions 1 to {BASELINE_VERSION}"
                ),
                rewrite,
            ),
            Self::Duplicate { path, key } => (
                path,
                format!("the baseline lists {key} more than once"),
                "keep one of the entries",
            ),
            Self::GroupsBeforeV4 { path, version } => (
                path,
                format!("the baseline has groups, which version {version} does not have"),
                "set `version = 7`, or remove the groups",
            ),
            Self::WriterBeforeV6 { path, version } => (
                path,
                format!(
                    "the baseline names the heki that wrote it, which version {version} does not"
                ),
                "set `version = 7`, or remove `written-by`",
            ),
            Self::ContractsBeforeV7 { path, key, version } => (
                path,
                format!(
                    "the baseline names the contracts of {key}, which version {version} does not"
                ),
                "set `version = 7`, or remove `contracts`",
            ),
            Self::Writer { path, text } => (
                path,
                format!("the baseline has `written-by = \"{text}\"`, which is no heki release"),
                "name the release as `MAJOR.MINOR.PATCH`, or remove `written-by`",
            ),
            Self::MissingCount { path, key } => (
                path,
                format!("the baseline lists {key} without a `count`"),
                "set `count`, or `version = 7`, where a `count` of 1 may be left out",
            ),
            Self::DuplicateGroup { path, name } => (
                path,
                format!("the baseline declares group `{name}` more than once"),
                "keep one `[[groups]]` of the name",
            ),
            Self::BlankReason { path, name } => (
                path,
                format!("baseline group `{name}` has a blank reason"),
                "say why the entries of the group are allowed",
            ),
            Self::UnknownGroup { path, key, name } => (
                path,
                format!(
                    "baseline entry {key} is in group `{name}`, which no `[[groups]]` declares"
                ),
                "declare the group with a `name` and a `reason`, or name a declared one",
            ),
        };
        let docs = match self {
            Self::GroupsBeforeV4 { .. }
            | Self::DuplicateGroup { .. }
            | Self::BlankReason { .. }
            | Self::UnknownGroup { .. } => heki_env::Docs::BaselineReasons,
            _ => heki_env::Docs::Baselines,
        };
        heki_env::Problem::new(message)
            .at_file(path)
            .help(help)
            .docs(docs)
    }
}

/// On-disk shape: `version`, then `[[entries]]` sorted by key (minimal git diffs).
#[derive(Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(deny_unknown_fields)]
struct BaselineFile {
    /// The format of the file. Absent (or 1) in files written before baselines counted sites
    /// ([`BaselineVersion`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    version: Option<u32>,
    /// The heki release that wrote the file, `MAJOR.MINOR.PATCH`; version 6 on.
    #[serde(
        default,
        rename = "written-by",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "String")]
    written_by: Option<String>,
    /// The groups entries can be in, each with the reason its entries are allowed, sorted by
    /// name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    groups: Vec<BaselineGroup>,
    /// The reports the baseline allows, sorted by path, qualified name, rule code, and target.
    #[serde(default)]
    entries: Vec<BaselineEntry>,
}

/// A group of baseline entries.
#[derive(Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(deny_unknown_fields)]
struct BaselineGroup {
    /// The name entries give in `group`; no two groups share one.
    name: String,
    /// Why the entries of the group are allowed; not blank.
    reason: String,
}

/// The entry of a group names no file or function. One written before a group was keyed by its
/// modules names those of the import closing the cycle its report showed.
#[derive(Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(deny_unknown_fields)]
struct BaselineEntry {
    /// The file of the report, relative to the project root with forward slashes; left out for a
    /// group of modules.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    path: String,
    /// The qualified name of the function the report is in; left out at module level and for a
    /// group of modules.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    qualname: String,
    /// The code of the rule that reports (`EFF101`).
    rule_code: String,
    /// What the report is about, as the report names it.
    target: String,
    /// How many reports the entry allows; left out for 1 in version 5.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    count: Option<u32>,
    /// How many of `count` were heuristic: left out when none were, and in files written before
    /// version 3.
    #[serde(default, skip_serializing_if = "is_zero")]
    heuristic: u32,
    /// The contracts the reports of an entry of a contract rule are of, sorted: each by its
    /// `name`, or by its position from 1 when it has none, of the kind of the entry's rule. Left
    /// out for the other rules, for an entry whose target is `*`, which may be of any contract of
    /// the kind, and in files written before version 7.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    contracts: Vec<EntryContract>,
    /// The name of the group the entry is in, one of `groups`; left out for an entry in none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(with = "String")]
    group: Option<String>,
}

/// The JSON Schema of a baseline file of `version`, for its contents read as JSON (the file is
/// TOML, and a TOML parser gives the same values). Each version keeps the meaning its files
/// were written with: version 1 counts diagnostics and has no `version`, or 1; version 2 counts
/// sites; version 3 also counts the heuristic ones; version 4 adds groups; version 5 writes one
/// inline table per entry; version 6 names its writer; version 7 names the contracts of entries.
/// Version 8 keys the entries of contract rules by what the code reaches, and those of cached
/// properties by the property.
pub fn baseline_schema(version: BaselineVersion) -> serde_json::Value {
    let number = version.number();
    let mut schema = heki_env::published_schema::<BaselineFile>(
        &format!("baseline-{number}"),
        &format!("heki Ratchet baseline, version {number}"),
    );
    let (version_note, count_note) = match version {
        BaselineVersion::V1 => (
            "Absent or 1: the counts are diagnostics.",
            "How many diagnostics the entry allows.",
        ),
        BaselineVersion::V2 => (
            "2: the counts are violation sites.",
            "How many violation sites the entry allows.",
        ),
        BaselineVersion::V3 => (
            "3: the counts are violation sites, and `heuristic` says how many of them were heuristic.",
            "How many violation sites the entry allows.",
        ),
        BaselineVersion::V4 => (
            "4: version 3, with groups that give entries a reason.",
            "How many violation sites the entry allows.",
        ),
        BaselineVersion::V5 => (
            "5: version 4, written with one inline table per entry; a `count` of 1 and a `heuristic` of 0 are left out.",
            "How many violation sites the entry allows; 1 when left out.",
        ),
        BaselineVersion::V6 => (
            "6: version 5, with `written-by`, the heki release that wrote the file.",
            "How many violation sites the entry allows; 1 when left out.",
        ),
        BaselineVersion::V7 => (
            "7: version 6, with `contracts`, the contracts the reports of an entry of a contract rule are of.",
            "How many violation sites the entry allows; 1 when left out.",
        ),
        BaselineVersion::V8 => (
            "8: version 7, whose entries of contract rules name what the code reaches (the member, the effect, or the module) as `target`, and whose MUT101 and MUT111 entries name the cached property as `qualname`.",
            "How many violation sites the entry allows; 1 when left out.",
        ),
    };
    schema["properties"]["version"] = serde_json::json!({
        "description": version_note,
        "const": number,
        "type": "integer",
    });
    if version != BaselineVersion::V1 {
        schema["required"] = serde_json::json!(["entries", "version"]);
    }
    if !version.names_writer() {
        (schema["properties"].as_object_mut())
            .expect("a file has properties")
            .remove("written-by");
    }
    if !version.is_inline() {
        schema["$defs"]["BaselineEntry"]["required"]
            .as_array_mut()
            .expect("an entry has required keys")
            .push("count".into());
    }
    let entry = &mut schema["$defs"]["BaselineEntry"]["properties"];
    entry["count"]["description"] = count_note.into();
    entry["count"]["type"] = "integer".into();
    if version.keys_by_code() {
        entry["qualname"]["description"] = "The qualified name of the function the report is in, and for MUT101 and MUT111 the cached property (`Class.prop`). Left out at module level and for a group of modules.".into();
        entry["target"]["description"] = "What the report is about, as the report names it. For a contract rule, what its code reaches as heki names it (the member, the effect, or the module), whatever the contract's spelling.".into();
    }
    let entry = entry.as_object_mut().expect("an entry has properties");
    if !version.records_heuristic() {
        entry.remove("heuristic");
    }
    if !version.names_contracts() {
        entry.remove("contracts");
    }
    if version.has_groups() {
        schema["$defs"]["BaselineGroup"]["properties"]["reason"]["pattern"] = r"\S".into();
    } else {
        entry.remove("group");
        let file = schema["properties"]
            .as_object_mut()
            .expect("a file has properties");
        file.remove("groups");
        let defs = schema["$defs"]
            .as_object_mut()
            .expect("a file has definitions");
        defs.remove("BaselineGroup");
    }
    if !version.names_contracts() {
        let defs = schema["$defs"]
            .as_object_mut()
            .expect("a file has definitions");
        defs.remove("EntryContract");
    }
    schema
}

#[allow(clippy::trivially_copy_pass_by_ref)] // `skip_serializing_if` passes a reference.
fn is_zero(n: &u32) -> bool {
    *n == 0
}

impl RatchetBaseline {
    /// A baseline of site counts ([`baseline_counts`] of [`BaselineVersion::V8`]), each entry
    /// naming the contracts `contracts` gives its key ([`baseline_contracts`]), in the format
    /// this heki writes, written by this heki.
    pub fn from_counts(
        counts: BTreeMap<BaselineKey, Tally>,
        mut contracts: BTreeMap<BaselineKey, BTreeSet<EntryContract>>,
    ) -> Self {
        let counts: BTreeMap<BaselineKey, Tally> =
            counts.into_iter().filter(|(_, c)| c.count > 0).collect();
        contracts.retain(|key, _| counts.contains_key(key));
        Self {
            counts,
            version: BaselineVersion::V8,
            written_by: Some(Release::RUNNING),
            groups: BaselineGroups::default(),
            contracts,
            families: CodeFamilies::default(),
        }
    }

    /// This baseline matching the codes of each of `families` as one family: the entry of either
    /// code holds the reports of the other at its site ([`BaselineKey::may_resolve_to`]) that it
    /// allows beyond its own ([`Self::family_moves`]).
    pub fn with_families(self, families: CodeFamilies) -> Self {
        Self { families, ..self }
    }

    /// This baseline rewritten to allow `counts` ([`Self::from_counts`]), each entry in the group
    /// of the entry it comes from ([`Self::group_passed_to`]; `entries` from
    /// [`Self::entries_of`]): a new report is in no group. An entry names the contracts of its
    /// reports (`contracts`), or, without reports in the run, those of the entry it comes from. A
    /// group left without entries is dropped. A file of one inline table per entry becomes
    /// version 8, which names this heki as its writer (an upgrade compares with it) and the
    /// contracts of entries; another keeps its layout: a file before version 3 becomes version 3,
    /// and a version 4 file has version 4 only while it has a group. `counts` and `contracts`
    /// are keyed as the format written keys them ([`BaselineVersion::rewritten_keys`]).
    pub fn rewritten(
        &self,
        counts: BTreeMap<BaselineKey, Tally>,
        contracts: &BTreeMap<BaselineKey, BTreeSet<EntryContract>>,
        entries: &BTreeMap<BaselineKey, BaselineKey>,
    ) -> Self {
        let mut out = Self::from_counts(counts, BTreeMap::new());
        out.contracts = (out.counts.keys())
            .filter_map(|key| {
                let from_entry = || self.contracts.get(entries.get(key).unwrap_or(key));
                Some((key.clone(), contracts.get(key).or_else(from_entry)?.clone()))
            })
            .collect();
        let holders = Groups::of(self.counts.keys());
        out.groups.of = (out.counts.keys())
            .filter_map(|key| {
                let group = self.group_passed_to(key, entries, &holders)?;
                Some((key.clone(), group.clone()))
            })
            .collect();
        let used: BTreeSet<&String> = out.groups.of.values().collect();
        out.groups.reasons = (self.groups.reasons.iter())
            .filter(|(name, _)| used.contains(name))
            .map(|(name, reason)| (name.clone(), reason.clone()))
            .collect();
        out.version = match self.version {
            BaselineVersion::V1 | BaselineVersion::V2 | BaselineVersion::V3 => BaselineVersion::V3,
            BaselineVersion::V4 if out.groups.reasons.is_empty() => BaselineVersion::V3,
            BaselineVersion::V4 => BaselineVersion::V4,
            BaselineVersion::V5
            | BaselineVersion::V6
            | BaselineVersion::V7
            | BaselineVersion::V8 => BaselineVersion::V8,
        };
        out.written_by = out.version.names_writer().then_some(Release::RUNNING);
        out
    }

    /// The group a rewrite puts the entry `key` in: the group of the entry its reports were
    /// counted under (`entries`, else its own); for an import cycle group, the one named by every
    /// entry holding it (the entry it shrank or split from), which `holders`, the groups of this
    /// baseline's entries, look up.
    fn group_passed_to(
        &self,
        key: &BaselineKey,
        entries: &BTreeMap<BaselineKey, BaselineKey>,
        holders: &Groups<'_>,
    ) -> Option<&String> {
        if !key.is_group() {
            return self.groups.of.get(entries.get(key).unwrap_or(key));
        }
        let mut holders = (holders.holding(key)).map(|entry| self.groups.of.get(entry));
        let first = holders.next()??;
        holders.all(|group| group == Some(first)).then_some(first)
    }

    /// The entries in no group.
    pub fn ungrouped(&self) -> impl Iterator<Item = &BaselineKey> {
        (self.counts.keys()).filter(|key| !self.groups.of.contains_key(key))
    }

    /// Compare current diagnostic counts against baseline (monotonic shrink). A group is
    /// covered by an entry of its rule holding all of its modules, whatever import its report
    /// sits at. An entry of a group is stale when it holds groups other than the one of exactly
    /// its modules (it can shrink to them), or when no group shares a module with it; a group
    /// that shares modules with it and that it does not hold is a regression that names it.
    /// Another key regresses when it has more sites than its entry allows, or more exact ones.
    pub fn compare(&self, current: &BTreeMap<BaselineKey, Tally>) -> RatchetComparison {
        let mut out = RatchetComparison {
            regressions: self.regressions(current),
            stale_entries: Vec::new(),
        };
        let mut held = current.clone();
        for (report, entry, moved) in self.family_moves(current) {
            let left = held.entry(report).or_default();
            left.count -= moved.count;
            left.heuristic -= moved.heuristic;
            let held_by_entry = held.entry(entry).or_default();
            *held_by_entry = *held_by_entry + moved;
        }
        let current = KeyCounts::of(&held);
        for (key, &allowed) in &self.counts {
            let found = current.found(key);
            let (stale, within) = if key.is_group() {
                let members = key.members();
                let within: Vec<BaselineKey> = (current.groups.meeting(key).into_iter())
                    .filter(|g| g.members().is_subset(&members))
                    .cloned()
                    .collect();
                let exact = matches!(&within[..], [g] if g.members() == members);
                (!exact && (found.count == 0 || !within.is_empty()), within)
            } else {
                (allowed.shrinks_to(found, self.version), Vec::new())
            };
            if stale {
                out.stale_entries.push(StaleEntry {
                    key: key.clone(),
                    allowed,
                    found,
                    within,
                });
            }
        }
        out
    }

    /// What each entry of this baseline allows the reports of its own code once the reports of
    /// `current` of the other code of its family took their part ([`Self::family_moves`]).
    pub fn left_to_own_code(
        &self,
        current: &BTreeMap<BaselineKey, Tally>,
    ) -> BTreeMap<&BaselineKey, Tally> {
        let mut left: BTreeMap<&BaselineKey, Tally> = self
            .counts
            .iter()
            .map(|(key, &allowed)| (key, allowed))
            .collect();
        for (_, entry, moved) in self.family_moves(current) {
            let tally = left.get_mut(&entry).expect("an entry of this baseline");
            tally.count -= moved.count;
            tally.heuristic = tally
                .heuristic
                .saturating_sub(moved.heuristic)
                .min(tally.count);
        }
        left
    }

    /// The regressions of [`Self::compare`]: the keys of `current` past their entries. Each key
    /// looks up its own entry, and a group the entries of its rule sharing a module with it.
    fn regressions(&self, current: &BTreeMap<BaselineKey, Tally>) -> Vec<Regression> {
        let mut lent: BTreeMap<BaselineKey, Tally> = BTreeMap::new();
        for (report, _, moved) in self.family_moves(current) {
            let tally = lent.entry(report).or_default();
            *tally = *tally + moved;
        }
        let entries = Groups::of(self.counts.keys());
        let mut out = Vec::new();
        for (key, &cur) in current {
            // A group is held by its modules: its rule has one tier (`IMP101` is heuristic), so
            // its heuristic sites are recorded and never compared.
            if key.is_group() {
                let members = key.members();
                let joins: Vec<&BaselineKey> = entries.meeting(key).into_iter().collect();
                if !joins.iter().any(|e| members.is_subset(&e.members())) {
                    out.push(Regression {
                        key: key.clone(),
                        allowed: Tally::default(),
                        found: cur,
                        joins: joins.into_iter().cloned().collect(),
                    });
                }
                continue;
            }
            let own = self.counts.get(key).copied().unwrap_or_default();
            let allowed = own + lent.get(key).copied().unwrap_or_default();
            if allowed.exceeded_by(cur) {
                out.push(Regression {
                    key: key.clone(),
                    allowed,
                    found: cur,
                    joins: Vec::new(),
                });
            }
        }
        out
    }

    /// Whether the stale entry `entry` ([`Self::compare`]) still allows more than `found`, the
    /// sites of its key with others the comparison did not see (reports a run withholds): in
    /// this baseline's terms for a key of one place; a group entry can shrink to the groups of
    /// [`StaleEntry::within`] whatever else is found.
    pub fn shrinks(&self, entry: &StaleEntry, found: Tally) -> bool {
        entry.key.is_group() || entry.allowed.shrinks_to(found, self.version)
    }

    /// The entries of the other code of the family of `key` at its site that `key` matches: for
    /// a key of a resolved code, the entry of the unresolved code it may have been; for a key of
    /// an unresolved code, the entries of the resolved code it may become.
    fn counterpart_entries(&self, key: &BaselineKey) -> Vec<&BaselineKey> {
        if let Some(resolved) = self.families.resolved.get(&key.rule_code) {
            let first = BaselineKey {
                rule_code: resolved.clone(),
                target: String::new(),
                ..key.clone()
            };
            return (self.counts.range(first..).map(|(entry, _)| entry))
                .take_while(|entry| entry.path == key.path && entry.qualname == key.qualname)
                .filter(|entry| entry.rule_code == *resolved && key.may_resolve_to(entry))
                .collect();
        }
        let Some(unresolved) = self.families.unresolved_of(&key.rule_code) else {
            return Vec::new();
        };
        let mut out: Vec<&BaselineKey> = [key.target.as_str(), key.member()]
            .into_iter()
            .filter_map(|target| {
                let entry = BaselineKey {
                    rule_code: unresolved.to_owned(),
                    target: target.to_owned(),
                    ..key.clone()
                };
                self.counts.get_key_value(&entry).map(|(entry, _)| entry)
            })
            .collect();
        out.dedup();
        out
    }

    /// The reports of `current`, counted by their own keys, that entries of the other code of
    /// their family hold: the reports of a key past its own entry go to the entries it matches
    /// ([`Self::counterpart_entries`]), as far as each allows more than its own reports. A
    /// resolved entry never holds the reports of another resolved target. Each move names the
    /// report key, the entry, and the reports moved.
    fn family_moves(
        &self,
        current: &BTreeMap<BaselineKey, Tally>,
    ) -> Vec<(BaselineKey, BaselineKey, Tally)> {
        let found = |key: &BaselineKey| current.get(key).copied().unwrap_or_default();
        // An entry's room is set up when a report first considers it.
        let mut spare: BTreeMap<&BaselineKey, u32> = BTreeMap::new();
        let mut out = Vec::new();
        for (key, &reports) in current {
            let own = self.counts.get(key).copied().unwrap_or_default();
            let mut past = reports.count.saturating_sub(own.count);
            let mut heuristic = reports.heuristic;
            for entry in self.counterpart_entries(key) {
                let room = spare.entry(entry).or_insert_with(|| {
                    let allowed = self.counts.get(entry).copied().unwrap_or_default();
                    allowed.count.saturating_sub(found(entry).count)
                });
                let count = past.min(*room);
                if count > 0 {
                    let moved = Tally {
                        count,
                        heuristic: count.min(heuristic),
                    };
                    *room -= count;
                    past -= count;
                    heuristic -= moved.heuristic;
                    out.push((key.clone(), entry.clone(), moved));
                }
            }
        }
        out
    }

    /// The entries of this baseline the report `d` comes from, each with the sites it counts
    /// there: its own keys. For a report of a name an import takes (`Diagnostic::key_module`)
    /// that this baseline has no entry for, it is the entry of the module, as baselines wrote it
    /// before reports named the import.
    pub fn keys_of(&self, d: &Diagnostic, path: String) -> KeyedSites {
        let mut keys = baseline_keys(d, path, self.version);
        if let Some(module) = &d.key_module {
            for (key, _) in &mut keys {
                let of_module = BaselineKey {
                    target: module.clone(),
                    ..key.clone()
                };
                if !self.counts.contains_key(key) && self.counts.contains_key(&of_module) {
                    *key = of_module;
                }
            }
        }
        keys
    }

    /// The entries of this baseline that each key of `diags` in the written
    /// format comes from, where the two differ: the entry of a module, for the reports of the
    /// names it covers, which `--update-baseline` writes per name, the entry of the other
    /// code of a report's family that supplies its allowance in the comparison
    /// ([`Self::family_moves`]), which it writes under the report's code, the first entry that
    /// gave its sites to a report key without an entry of its own (`moves`, [`Self::moves`]),
    /// and the entry of a report's key in this file's format, which a rewrite keys again
    /// ([`BaselineVersion::rewritten_keys`]). `current` are the counts of `diags`
    /// ([`Self::counts_of`]).
    pub fn entries_of(
        &self,
        diags: &[Diagnostic],
        key_path: &dyn Fn(&Path) -> String,
        current: &BTreeMap<BaselineKey, Tally>,
        moves: &[Move],
    ) -> BTreeMap<BaselineKey, BaselineKey> {
        let mut supplier = self.suppliers(current);
        for m in moves {
            (supplier.entry(m.key.clone())).or_insert_with(|| m.entry.clone());
        }
        self.entries_supplied(diags, key_path, &supplier, self.version.rewritten_keys())
    }

    /// The entry of the other code of its family that supplies each report key of `current`
    /// past its own entry ([`Self::family_moves`]).
    fn suppliers(
        &self,
        current: &BTreeMap<BaselineKey, Tally>,
    ) -> BTreeMap<BaselineKey, BaselineKey> {
        let mut supplier: BTreeMap<BaselineKey, BaselineKey> = BTreeMap::new();
        for (report, entry, _) in self.family_moves(current) {
            supplier.entry(report).or_insert(entry);
        }
        supplier
    }

    /// [`Self::entries_of`] for the keys of a file of `written`, with the entry that supplies
    /// each report key of this baseline's format that has no entry of its own given by
    /// `supplier`. Each written key of a report comes from the key of the report in this
    /// format that names the same, or from its one key. The first report of a written key gives
    /// it.
    fn entries_supplied(
        &self,
        diags: &[Diagnostic],
        key_path: &dyn Fn(&Path) -> String,
        supplier: &BTreeMap<BaselineKey, BaselineKey>,
        written: BaselineVersion,
    ) -> BTreeMap<BaselineKey, BaselineKey> {
        let mut out = BTreeMap::new();
        for d in diags {
            for (own, key) in self.keys_written(d, key_path(&d.path), written) {
                let entry = match supplier.get(&own) {
                    Some(entry) if !self.counts.contains_key(&own) => entry.clone(),
                    _ => own,
                };
                if key != entry {
                    out.entry(key).or_insert(entry);
                }
            }
        }
        out
    }

    /// The keys of `d` in this baseline's format ([`Self::keys_of`]), each with a key of `d` in
    /// a file of `written` that comes from it. Formats that key reports alike pair their keys in
    /// order: the report's own, then those of the reports it stands for, or of each member. A
    /// report keyed by its contracts' spellings gives each of its keys to every key by member.
    fn keys_written(
        &self,
        d: &Diagnostic,
        path: String,
        written: BaselineVersion,
    ) -> Vec<(BaselineKey, BaselineKey)> {
        let written_by_code = written.keys_by_code();
        let own = self.keys_of(d, path.clone());
        let written = baseline_keys(d, path, written);
        if self.version.keys_by_code() == written_by_code {
            return (own.into_iter().zip(written))
                .map(|((own, _), (key, _))| (own, key))
                .collect();
        }
        (own.iter())
            .flat_map(|(own, _)| written.iter().map(|(key, _)| (own.clone(), key.clone())))
            .collect()
    }

    /// The counts of `diags` per key of this baseline ([`Self::keys_of`]), in its unit.
    pub fn counts_of(
        &self,
        diags: &[Diagnostic],
        key_path: &dyn Fn(&Path) -> String,
    ) -> BTreeMap<BaselineKey, Tally> {
        counted_by(diags, key_path, self.version.unit(), &|d, path| {
            self.keys_of(d, path)
        })
    }

    /// What a check against this baseline reports of `diags`: every diagnostic of a key whose
    /// count (in the baseline's unit) grew past its entry, and every one that a baseline never
    /// holds ([`Diagnostic::baseline_never`]). `key_path` gives the baseline path of a
    /// diagnostic's file. Returns the comparison the counts were kept by.
    pub fn keep_regressions(
        &self,
        diags: &mut Vec<Diagnostic>,
        key_path: &dyn Fn(&Path) -> String,
    ) -> RatchetComparison {
        let cmp = self.compare(&self.counts_of(diags, key_path));
        self.keep_regressed(diags, key_path, &cmp.regressions);
        cmp
    }

    /// What [`Self::keep_regressions`] keeps of `diags`, the reports of one file: its entries
    /// and the group entries decide, and no other file's entry is compared. The entries that
    /// allow more than they match are listed by a comparison of the whole project only.
    pub fn keep_file_regressions(
        &self,
        diags: &mut Vec<Diagnostic>,
        key_path: &dyn Fn(&Path) -> String,
    ) {
        let regressions = self.regressions(&self.counts_of(diags, key_path));
        self.keep_regressed(diags, key_path, &regressions);
    }

    /// Keep the reports of `diags` that a baseline never holds and those of the `regressions`.
    pub fn keep_regressed(
        &self,
        diags: &mut Vec<Diagnostic>,
        key_path: &dyn Fn(&Path) -> String,
        regressions: &[Regression],
    ) {
        let regressed: BTreeSet<&BaselineKey> = regressions.iter().map(|r| &r.key).collect();
        diags.retain(|d| {
            let keys = self.keys_of(d, key_path(&d.path));
            d.baseline_never || keys.iter().any(|(key, _)| regressed.contains(key))
        });
    }

    /// The entries of this baseline that hold reports of `diags` that a baseline never holds
    /// ([`Diagnostic::baseline_never`]) and no other report: they allow nothing a contract
    /// lets a baseline allow.
    pub fn never_entries(
        &self,
        diags: &[Diagnostic],
        key_path: &dyn Fn(&Path) -> String,
    ) -> Vec<BaselineKey> {
        let keys_of = |never: bool| -> BTreeSet<BaselineKey> {
            (diags.iter())
                .filter(|d| d.baseline_never == never)
                .flat_map(|d| self.keys_of(d, key_path(&d.path)))
                .map(|(key, _)| key)
                .collect()
        };
        let (never, ordinary) = (keys_of(true), keys_of(false));
        let (never_groups, ordinary_groups) = (Groups::of(&never), Groups::of(&ordinary));
        // An entry holds a key as its own, or, a group entry, by listing its modules.
        let holds = |entry: &BaselineKey, keys: &BTreeSet<BaselineKey>, groups: &Groups<'_>| {
            keys.contains(entry)
                || (entry.is_group() && groups.meeting(entry).iter().any(|k| entry.holds(k)))
        };
        (self.counts.keys())
            .filter(|entry| {
                holds(entry, &never, &never_groups) && !holds(entry, &ordinary, &ordinary_groups)
            })
            .cloned()
            .collect()
    }

    /// Read a baseline. `group_rule` tells the rules whose reports stand for groups: their
    /// entries written with the file and function of a report are read as entries of groups.
    pub fn from_toml_str(
        text: &str,
        path: &Path,
        group_rule: fn(&str) -> bool,
    ) -> Result<Self, BaselineError> {
        let file: BaselineFile = toml::from_str(text).map_err(|cause| BaselineError::Toml {
            path: path.to_path_buf(),
            cause,
        })?;
        let version = BaselineVersion::of(file.version).ok_or_else(|| BaselineError::Version {
            path: path.to_path_buf(),
            version: file.version.unwrap_or_default(),
        })?;
        if file.written_by.is_some() && !version.names_writer() {
            return Err(BaselineError::WriterBeforeV6 {
                path: path.to_path_buf(),
                version: version.number(),
            });
        }
        let written_by = (file.written_by)
            .map(|text| {
                Release::parse(&text).ok_or_else(|| BaselineError::Writer {
                    path: path.to_path_buf(),
                    text,
                })
            })
            .transpose()?;
        let groups_before_v4 =
            !file.groups.is_empty() || file.entries.iter().any(|e| e.group.is_some());
        if groups_before_v4 && !version.has_groups() {
            return Err(BaselineError::GroupsBeforeV4 {
                path: path.to_path_buf(),
                version: version.number(),
            });
        }
        let mut groups = BaselineGroups::default();
        for g in file.groups {
            if g.reason.trim().is_empty() {
                return Err(BaselineError::BlankReason {
                    path: path.to_path_buf(),
                    name: g.name,
                });
            }
            if groups.reasons.contains_key(&g.name) {
                return Err(BaselineError::DuplicateGroup {
                    path: path.to_path_buf(),
                    name: g.name,
                });
            }
            groups.reasons.insert(g.name, g.reason);
        }
        // heki writes one entry per key; two (a hand merge of two baselines) would add their
        // allowances up, while each recorded the same findings.
        let mut counts = BTreeMap::new();
        let mut contracts = BTreeMap::new();
        for e in file.entries {
            let group = e.path.is_empty() || group_rule(&e.rule_code);
            let (file, qualname) = if group {
                (String::new(), String::new())
            } else {
                (e.path, e.qualname)
            };
            let key = BaselineKey {
                path: file,
                qualname,
                rule_code: e.rule_code,
                target: e.target,
            };
            if counts.contains_key(&key) {
                return Err(BaselineError::Duplicate {
                    path: path.to_path_buf(),
                    key,
                });
            }
            if let Some(name) = e.group {
                if !groups.reasons.contains_key(&name) {
                    return Err(BaselineError::UnknownGroup {
                        path: path.to_path_buf(),
                        key: Box::new(key),
                        name,
                    });
                }
                groups.of.insert(key.clone(), name);
            }
            if !e.contracts.is_empty() {
                if !version.names_contracts() {
                    return Err(BaselineError::ContractsBeforeV7 {
                        path: path.to_path_buf(),
                        key: Box::new(key),
                        version: version.number(),
                    });
                }
                if !key.of_any_contract() {
                    contracts.insert(key.clone(), e.contracts.into_iter().collect());
                }
            }
            let Some(count) = e.count.or(version.is_inline().then_some(1)) else {
                return Err(BaselineError::MissingCount {
                    path: path.to_path_buf(),
                    key: Box::new(key),
                });
            };
            let tally = Tally {
                count,
                heuristic: e.heuristic,
            };
            counts.insert(key, tally);
        }
        Ok(Self {
            counts,
            version,
            written_by,
            groups,
            contracts,
            families: CodeFamilies::default(),
        })
    }

    pub fn to_toml_string(&self) -> String {
        if !self.version.is_inline() {
            return self.table_text();
        }
        // A basic string on one line: the inline tables of a version 5 file do not span lines.
        let quote = |text: &str| {
            let mut out = String::from("\"");
            for c in text.chars() {
                match c {
                    '"' => out.push_str("\\\""),
                    '\\' => out.push_str("\\\\"),
                    c if c.is_control() => out.push_str(&format!("\\u{:04X}", u32::from(c))),
                    c => out.push(c),
                }
            }
            out.push('"');
            out
        };
        let mut out = format!("{BASELINE_HEADER}version = {}\n", self.version.number());
        if let Some(writer) = self.written_by {
            out.push_str(&format!("written-by = {}\n", quote(&writer.to_string())));
        }
        if !self.groups.reasons.is_empty() {
            out.push_str("groups = [\n");
            for (name, reason) in &self.groups.reasons {
                out.push_str(&format!(
                    "  {{ name = {}, reason = {} }},\n",
                    quote(name),
                    quote(reason)
                ));
            }
            out.push_str("]\n");
        }
        if self.counts.is_empty() {
            out.push_str("entries = []\n");
            return out;
        }
        out.push_str("entries = [\n");
        for (key, &Tally { count, heuristic }) in &self.counts {
            let mut fields = vec![format!("rule_code = {}", quote(&key.rule_code))];
            if !key.path.is_empty() {
                fields.push(format!("path = {}", quote(&key.path)));
            }
            if !key.qualname.is_empty() {
                fields.push(format!("qualname = {}", quote(&key.qualname)));
            }
            fields.push(format!("target = {}", quote(&key.target)));
            if count != 1 {
                fields.push(format!("count = {count}"));
            }
            if heuristic != 0 {
                fields.push(format!("heuristic = {heuristic}"));
            }
            if let Some(named) =
                (self.contracts.get(key)).filter(|_| self.version.names_contracts())
            {
                let named: Vec<String> = (named.iter())
                    .map(|contract| match contract {
                        EntryContract::Name(name) => quote(name),
                        EntryContract::Position(position) => position.to_string(),
                    })
                    .collect();
                fields.push(format!("contracts = [{}]", named.join(", ")));
            }
            if let Some(group) = self.groups.of.get(key) {
                fields.push(format!("group = {}", quote(group)));
            }
            out.push_str(&format!("  {{ {} }},\n", fields.join(", ")));
        }
        out.push_str("]\n");
        out
    }

    /// Whether `heki baseline upgrade` may rewrite this baseline: an older heki wrote it, or it
    /// does not say which.
    pub fn upgradable(&self) -> bool {
        self.written_by
            .is_none_or(|writer| writer < Release::RUNNING)
    }

    /// This baseline upgraded to the reports `diags` of unchanged code, which this heki keys and
    /// finds as its release does, and what changed. An entry that matched nothing and that the
    /// configuration names another way now takes the targets `renamed` gives it
    /// ([`Self::renamed_pairs`]). Another takes the key of the one report key without an
    /// allowance that differs from it in exactly one part, its function or its target, in the
    /// same file ([`Self::upgrade_pairs`]). Of the rest, a contract entry passes to the report
    /// keys of its function and code naming its members, and a report key takes the entries of
    /// the members it names, where a release joins the members of a site another way and the
    /// entries allow the sites of each member ([`Self::member_pairs`]). Each keeps its group. The codes of a family
    /// already match as [`Self::compare`] matches them. Every other report past its allowance is
    /// recorded in the group `heki-<this release>`, and the entries that allow more than they
    /// match shrink or go, as `--update-baseline` does. Each entry names the contracts of its
    /// reports (`contracts_of` names those of one report). `step` is called once for each key
    /// the pairing compares with another (`heki baseline upgrade --walk-steps`).
    pub fn upgraded(
        &self,
        diags: &[Diagnostic],
        key_path: &dyn Fn(&Path) -> String,
        contracts_of: &dyn Fn(&Diagnostic) -> Vec<EntryContract>,
        renamed: &RenamedTarget<'_>,
        step: &dyn Fn(),
    ) -> (Self, BaselineUpgrade) {
        let own = self.counts_of(diags, key_path);
        let cmp = self.compare(&own);
        let renamed = self.renamed_pairs(&cmp, renamed);
        let mut moved: BTreeMap<BaselineKey, Vec<BaselineKey>> = (renamed.into_iter())
            .map(|(report, entry)| (report, vec![entry]))
            .collect();
        let pairs = self.upgrade_pairs(&cmp, &moved, step);
        moved.extend(
            pairs
                .into_iter()
                .map(|(report, entry)| (report, vec![entry])),
        );
        moved.extend(self.member_pairs(&cmp, &moved, step));
        let mut supplier = self.suppliers(&own);
        supplier
            .extend((moved.iter()).map(|(report, entries)| (report.clone(), entries[0].clone())));
        let written = BaselineVersion::default();
        let entries = self.entries_supplied(diags, key_path, &supplier, written);
        let mut out = self.rewritten(
            baseline_counts(diags, key_path, written),
            &baseline_contracts(diags, key_path, contracts_of, written),
            &entries,
        );
        // Whatever its layout was, the upgraded file names its writer and the contracts.
        out.version = written;
        out.written_by = Some(Release::RUNNING);
        let past: BTreeMap<&BaselineKey, UpgradeCause> = (cmp.regressions.iter())
            .filter(|r| !moved.contains_key(&r.key))
            .map(|r| (&r.key, UpgradeCause::recording(r.allowed, r.found)))
            .collect();
        // The written keys of the reports past their allowance, and of those entries moved to.
        let mut added: BTreeMap<BaselineKey, UpgradeCause> = BTreeMap::new();
        let mut written_moved: BTreeMap<&BaselineKey, BTreeSet<BaselineKey>> = BTreeMap::new();
        for d in diags.iter().filter(|d| !d.baseline_never) {
            for (own, key) in self.keys_written(d, key_path(&d.path), written) {
                if let Some((own, _)) = moved.get_key_value(&own) {
                    written_moved.entry(own).or_default().insert(key.clone());
                }
                if let Some(&cause) = past.get(&own) {
                    added.insert(key, cause);
                }
            }
        }
        let moved_to: Vec<(&BaselineKey, &BaselineKey)> = (written_moved.iter())
            .flat_map(|(own, keys)| {
                moved[*own]
                    .iter()
                    .flat_map(|entry| keys.iter().map(move |key| (entry, key)))
            })
            .collect();
        let group = format!("heki-{}", Release::RUNNING);
        let reason = match self.written_by {
            Some(writer) => format!(
                "recorded by the upgrade from heki {writer} to {}",
                Release::RUNNING
            ),
            None => format!("recorded by the upgrade to heki {}", Release::RUNNING),
        };
        for key in added.keys() {
            out.groups.of.insert(key.clone(), group.clone());
        }
        out.groups.reasons.entry(group.clone()).or_insert(reason);
        let used: BTreeSet<String> = out.groups.of.values().cloned().collect();
        out.groups.reasons.retain(|name, _| used.contains(name));
        let changes = self.upgrade_changes(&out, (&entries, &moved_to), &added);
        let upgrade = BaselineUpgrade {
            from: self.written_by.map(|writer| writer.to_string()),
            to: Release::RUNNING.to_string(),
            group,
            changes,
        };
        (out, upgrade)
    }

    /// The report keys of `cmp` without an allowance, each with the entry that matched nothing
    /// it takes the key of: the two are one part apart ([`BaselineKey::one_part_apart`]),
    /// neither has another such counterpart, and the entry allows every site of the report key
    /// and its exact ones. Two candidates are never decided between: both sides keep their own
    /// keys. The report keys of `moved` and their entries are taken already. Each side is looked
    /// up by the parts it shares with the other ([`OnePartApart`]), never found by a scan of
    /// every key.
    fn upgrade_pairs(
        &self,
        cmp: &RatchetComparison,
        moved: &BTreeMap<BaselineKey, Vec<BaselineKey>>,
        step: &dyn Fn(),
    ) -> BTreeMap<BaselineKey, BaselineKey> {
        let taken: BTreeSet<&BaselineKey> = moved.values().flatten().collect();
        let entries: Vec<&StaleEntry> = (cmp.stale_entries.iter())
            .filter(|e| !e.key.is_group() && e.found.count == 0 && !taken.contains(&e.key))
            .collect();
        let reports: Vec<&Regression> = (cmp.regressions.iter())
            .filter(|r| !r.key.is_group() && r.allowed == Tally::default())
            .filter(|r| !moved.contains_key(&r.key))
            .collect();
        let entries_near = OnePartApart::of(entries.iter().map(|&e| (&e.key, e)));
        let reports_near = OnePartApart::of(reports.iter().map(|&r| (&r.key, r)));
        (entries.iter())
            .filter_map(|entry| {
                // Only exactly one counterpart pairs, so the lookups stop at a second.
                let candidates: Vec<&Regression> =
                    reports_near.near(&entry.key, step).take(2).collect();
                let [report] = candidates[..] else {
                    return None;
                };
                let rivals = entries_near.near(&report.key, step).take(2);
                let fits = !entry.allowed.exceeded_by(report.found);
                (fits && rivals.count() == 1).then(|| (report.key.clone(), entry.key.clone()))
            })
            .collect()
    }

    /// The report keys of `cmp` without an allowance, each with the contract entries of its
    /// function and code naming its members that allow more than they matched: the target of a
    /// contract report joins the members a site may reach by `|` ([`Reached::name`]), and a
    /// release that joins them another way writes one entry as several keys, or several as one.
    /// A report key pairs when such entries name each of its members, and, member by member,
    /// what they allow beyond what they matched covers the sites and the exact ones of every
    /// report key without an allowance naming the member. The report keys take the sites of a
    /// member from its entries in turn, and each lists the entries it takes sites from, the
    /// first of which supplies it. The report keys of `moved` and their entries are taken
    /// already. The entries are looked up by member, never found by a scan of every key.
    fn member_pairs(
        &self,
        cmp: &RatchetComparison,
        moved: &BTreeMap<BaselineKey, Vec<BaselineKey>>,
        step: &dyn Fn(),
    ) -> BTreeMap<BaselineKey, Vec<BaselineKey>> {
        let taken: BTreeSet<&BaselineKey> = moved.values().flatten().collect();
        let entries = (cmp.stale_entries.iter())
            .filter(|e| !e.key.is_group() && self.contracts.contains_key(&e.key))
            .filter(|e| e.found.count < e.allowed.count && !taken.contains(&e.key));
        // Per member, what its entries allow beyond what they matched, and each entry's sites.
        let mut of_member: BTreeMap<MemberOf<'_>, MemberSites<'_>> = BTreeMap::new();
        for e in entries {
            let left = e.allowed.beyond(e.found);
            for member in e.key.members_reached() {
                let (sum, entries) = of_member.entry(member).or_default();
                *sum = *sum + left;
                entries.push((&e.key, left.count));
            }
        }
        let reports: Vec<&Regression> = (cmp.regressions.iter())
            .filter(|r| !r.key.is_group() && r.allowed == Tally::default())
            .filter(|r| !moved.contains_key(&r.key))
            .collect();
        let mut needed: BTreeMap<MemberOf<'_>, Tally> = BTreeMap::new();
        for r in &reports {
            for member in r.key.members_reached() {
                let need = needed.entry(member).or_default();
                *need = *need + r.found;
            }
        }
        let covered = |m: &MemberOf<'_>| {
            (of_member.get(m)).is_some_and(|(left, _)| !left.exceeded_by(needed[m]))
        };
        // Per member, the entry the next site is taken from, and the sites taken from it.
        let mut next: BTreeMap<MemberOf<'_>, (usize, u32)> = BTreeMap::new();
        let mut pairs = BTreeMap::new();
        for r in reports
            .into_iter()
            .filter(|r| r.key.members_reached().all(|m| covered(&m)))
        {
            let mut from: BTreeSet<&BaselineKey> = BTreeSet::new();
            for member in r.key.members_reached() {
                let entries = &of_member[&member].1;
                let (at, used) = next.entry(member).or_default();
                let mut need = r.found.count;
                while need > 0 {
                    step();
                    let (entry, sites) = entries[*at];
                    from.insert(entry);
                    let take = need.min(sites - *used);
                    (need, *used) = (need - take, *used + take);
                    if *used == sites {
                        (*at, *used) = (*at + 1, 0);
                    }
                }
            }
            pairs.insert(r.key.clone(), from.into_iter().cloned().collect());
        }
        pairs
    }

    /// The report keys of `cmp` without an allowance whose target is one `renamed` gives an
    /// entry that matched nothing (the configuration names it another way now), each with that
    /// entry, when the entry allows every site of the report key. An entry that stood for the
    /// reports of several contracts passes to each.
    fn renamed_pairs(
        &self,
        cmp: &RatchetComparison,
        renamed: &RenamedTarget<'_>,
    ) -> BTreeMap<BaselineKey, BaselineKey> {
        let reports: BTreeMap<&BaselineKey, Tally> = (cmp.regressions.iter())
            .filter(|r| r.allowed == Tally::default())
            .map(|r| (&r.key, r.found))
            .collect();
        let mut pairs = BTreeMap::new();
        for e in cmp.stale_entries.iter().filter(|e| e.found.count == 0) {
            for target in renamed(&e.key, self.contracts.get(&e.key)) {
                let key = BaselineKey {
                    target,
                    ..e.key.clone()
                };
                let fits = reports
                    .get(&key)
                    .is_some_and(|f| !e.allowed.exceeded_by(*f));
                if fits {
                    pairs.entry(key).or_insert_with(|| e.key.clone());
                }
            }
        }
        pairs
    }

    /// The moves `--update-baseline --accept-moves` records: the entries of `cmp` that allow
    /// more sites than they matched and that `gives` accepts give their spare sites to the
    /// report keys past their allowance of the same rule and target that `takes` accepts (a
    /// function renamed, a file moved), one site for one, exact sites first where a report needs
    /// exact ones. The written key keeps one group ([`Self::entries_of`]), so a report key takes
    /// sites only from entries of one group: that of the entry that already supplies it, its own
    /// or one of its family in `current` ([`Self::suppliers`]), else that of the first entry in
    /// key order. Entries and reports go in key order. Only the moves of the reports they bring
    /// within their allowance are returned: another report keeps its regression. Group entries
    /// never move. Each entry and report is passed once, so the cost grows with their number.
    pub fn moves(
        &self,
        cmp: &RatchetComparison,
        current: &BTreeMap<BaselineKey, Tally>,
        gives: &dyn Fn(&BaselineKey) -> bool,
        takes: &dyn Fn(&BaselineKey) -> bool,
    ) -> Vec<Move> {
        type Spare<'a> = BTreeMap<Option<&'a String>, VecDeque<(&'a BaselineKey, Tally)>>;
        let group = |key: &BaselineKey| self.groups.of.get(key);
        let mut spare: BTreeMap<(&str, &str), Spare> = BTreeMap::new();
        for e in (cmp.stale_entries.iter()).filter(|e| !e.key.is_group() && gives(&e.key)) {
            let count = e.allowed.count.saturating_sub(e.found.count);
            let exact = (e.allowed.exact().saturating_sub(e.found.exact())).min(count);
            if count > 0 {
                let left = Tally {
                    count,
                    heuristic: count - exact,
                };
                let of_target = spare.entry((&e.key.rule_code, &e.key.target)).or_default();
                (of_target.entry(group(&e.key)).or_default()).push_back((&e.key, left));
            }
        }
        let supplier = self.suppliers(current);
        let mut out = Vec::new();
        for r in (cmp.regressions.iter()).filter(|r| !r.key.is_group() && takes(&r.key)) {
            let Some(of_target) = spare.get_mut(&(r.key.rule_code.as_str(), r.key.target.as_str()))
            else {
                continue;
            };
            let supplied = match self.counts.contains_key(&r.key) {
                true => Some(&r.key),
                false => supplier.get(&r.key),
            };
            let first = || {
                of_target
                    .iter()
                    .filter_map(|(g, e)| Some((e.front()?.0, *g)))
                    .min()
            };
            let Some(entries) = (match supplied {
                Some(key) => of_target.get_mut(&group(key)),
                None => first().and_then(|(_, g)| of_target.get_mut(&g)),
            }) else {
                continue;
            };
            let mut count = r.found.count.saturating_sub(r.allowed.count);
            let mut exact = r.found.exact().saturating_sub(r.allowed.exact());
            let mut given = Vec::new();
            while let Some((entry, left)) = entries.front_mut().filter(|_| count > 0) {
                let sites = count.min(left.count);
                // Heuristic allowances go first where the report needs no more exact sites.
                let exact_sites =
                    (exact.min(sites).max(sites.saturating_sub(left.heuristic))).min(left.exact());
                let moved = Tally {
                    count: sites,
                    heuristic: sites - exact_sites,
                };
                given.push(Move {
                    entry: BaselineKey::clone(entry),
                    key: r.key.clone(),
                    sites: moved,
                });
                count -= sites;
                exact = exact.saturating_sub(exact_sites);
                left.count -= sites;
                left.heuristic -= moved.heuristic;
                if left.count == 0 {
                    entries.pop_front();
                }
            }
            if count == 0 && exact == 0 {
                out.extend(given);
            }
        }
        out
    }

    /// What an upgrade to `out` changed of this baseline's entries, the written keys `entries`
    /// supplies and those `moved_to` gives each entry the upgrade paired, and recorded the keys
    /// `added`.
    fn upgrade_changes(
        &self,
        out: &Self,
        (entries, moved_to): (
            &BTreeMap<BaselineKey, BaselineKey>,
            &[(&BaselineKey, &BaselineKey)],
        ),
        added: &BTreeMap<BaselineKey, UpgradeCause>,
    ) -> Vec<UpgradeChange> {
        let renamed = (entries.iter()).map(|(written, entry)| (entry, written));
        let moved = moved_to.iter().copied();
        // A group entry passes to the smaller groups of its modules it holds.
        let holders = Groups::of(self.counts.keys());
        let split = (out.counts.keys().filter(|key| key.is_group()))
            .flat_map(|group| (holders.holding(group)).map(move |entry| (entry, group)));
        let mut keys_of: BTreeMap<&BaselineKey, BTreeSet<&BaselineKey>> = BTreeMap::new();
        for (entry, key) in renamed.chain(moved).chain(split) {
            let moved = !self.counts.contains_key(key) && !added.contains_key(key);
            if moved && out.counts.contains_key(key) {
                keys_of.entry(entry).or_default().insert(key);
            }
        }
        let mut changes = Vec::new();
        for (entry, &allowed) in &self.counts {
            let change = |cause, key: Option<&BaselineKey>| UpgradeChange {
                cause,
                rule_code: key.unwrap_or(entry).rule_code.clone(),
                entry: Some(entry.clone()),
                key: key.cloned(),
            };
            let kept = out.counts.get(entry);
            if kept.is_some_and(|kept| *kept != allowed) && !added.contains_key(entry) {
                changes.push(change(UpgradeCause::Recounted, Some(entry)));
            }
            let keys = keys_of.get(entry);
            let rekeyed = (keys.into_iter().flatten())
                .map(|key| change(UpgradeCause::rekeying(entry, key), Some(key)));
            changes.extend(rekeyed);
            if kept.is_none() && keys.is_none() {
                changes.push(change(UpgradeCause::Removed, None));
            }
        }
        changes.extend(added.iter().map(|(key, &cause)| UpgradeChange {
            cause,
            rule_code: key.rule_code.clone(),
            entry: self.counts.contains_key(key).then(|| key.clone()),
            key: Some(key.clone()),
        }));
        changes
    }

    /// The file of a version before 5: tables with every key of every entry.
    fn table_text(&self) -> String {
        let file = BaselineFile {
            version: Some(self.version.number()),
            written_by: None,
            groups: (self.groups.reasons.iter())
                .map(|(name, reason)| BaselineGroup {
                    name: name.clone(),
                    reason: reason.clone(),
                })
                .collect(),
            entries: self
                .counts
                .iter()
                .map(|(k, &Tally { count, heuristic })| BaselineEntry {
                    path: k.path.clone(),
                    qualname: k.qualname.clone(),
                    rule_code: k.rule_code.clone(),
                    target: k.target.clone(),
                    count: Some(count),
                    heuristic,
                    contracts: Vec::new(),
                    group: self.groups.of.get(k).cloned(),
                })
                .collect(),
        };
        let body = toml::to_string(&file).unwrap_or_default();
        format!("{BASELINE_HEADER}{body}")
    }

    /// The text of the baseline file at `path`, which [`Self::from_toml_str`] reads. A run reads
    /// the file once: a pipe or a FIFO gives its bytes only to the first read.
    pub fn read_text(path: &Path) -> Result<String, BaselineError> {
        std::fs::read_to_string(path).map_err(|cause| BaselineError::Read {
            path: path.to_path_buf(),
            cause,
        })
    }

    pub fn save(&self, path: &Path) -> Result<(), BaselineError> {
        heki_ast::write_atomically(path, self.to_toml_string().as_bytes()).map_err(|cause| {
            BaselineError::Write {
                path: path.to_path_buf(),
                cause,
            }
        })
    }
}

/// The targets an entry of a baseline has now where the configuration names it another way,
/// from its key and the contracts it names ([`RatchetBaseline::upgraded`]).
pub type RenamedTarget<'a> =
    dyn Fn(&BaselineKey, Option<&BTreeSet<EntryContract>>) -> Vec<String> + 'a;

/// What `heki baseline upgrade` did to a baseline ([`RatchetBaseline::upgraded`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, schemars::JsonSchema)]
pub struct BaselineUpgrade {
    /// The heki release that wrote the baseline; left out when it did not say.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    /// This heki release, which the upgraded baseline names as its writer.
    pub to: String,
    /// The group the recorded reports are in, `heki-<to>`.
    pub group: String,
    /// What changed, entry by entry, sorted by the entry before the upgrade, then the recorded
    /// reports by key.
    pub changes: Vec<UpgradeChange>,
}

/// One change of an upgrade.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, schemars::JsonSchema)]
pub struct UpgradeChange {
    pub cause: UpgradeCause,
    /// The code of the entry after the change, or of the entry removed.
    pub rule_code: String,
    /// The entry before the upgrade; left out for a report no entry allowed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub entry: Option<BaselineKey>,
    /// The entry after the upgrade; left out for a removed entry.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key: Option<BaselineKey>,
}

/// Why an upgrade changed an entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum UpgradeCause {
    /// The entry takes the key of a report in another function.
    RekeyedFunction,
    /// The entry takes the key of a report with another target.
    RekeyedTarget,
    /// The entry takes the key of a report of the other code of its family.
    RekeyedCode,
    /// A report no entry allowed, recorded in the upgrade's group.
    RecordedNew,
    /// A report with more sites than its entry allowed, recorded in the upgrade's group.
    RecordedMoreSites,
    /// A report with more exact sites than its entry allowed, recorded in the upgrade's group.
    RecordedExact,
    /// The entry allows another count: fewer sites, or fewer exact ones.
    Recounted,
    /// The entry matched no report, and no report takes it over.
    Removed,
}

impl UpgradeCause {
    /// Why a report key `found` past its allowance `allowed` is recorded.
    fn recording(allowed: Tally, found: Tally) -> Self {
        if allowed.count == 0 {
            Self::RecordedNew
        } else if found.count > allowed.count {
            Self::RecordedMoreSites
        } else {
            Self::RecordedExact
        }
    }

    /// The part of `entry` that its new key `key` changes.
    fn rekeying(entry: &BaselineKey, key: &BaselineKey) -> Self {
        if entry.rule_code != key.rule_code {
            Self::RekeyedCode
        } else if entry.qualname != key.qualname {
            Self::RekeyedFunction
        } else {
            Self::RekeyedTarget
        }
    }

    /// The cause in the text report.
    pub fn label(self) -> &'static str {
        match self {
            Self::RekeyedFunction => "re-keyed, function changed",
            Self::RekeyedTarget => "re-keyed, target changed",
            Self::RekeyedCode => "re-keyed, code changed",
            Self::RecordedNew => "recorded, new report",
            Self::RecordedMoreSites => "recorded, more sites",
            Self::RecordedExact => "recorded, more exact sites",
            Self::Recounted => "count changed",
            Self::Removed => "removed, matched no report",
        }
    }
}

/// The keys of one diagnostic (`path` = project-relative POSIX path) in a file of `version`,
/// each with the violation sites it counts there. A contract report is keyed by each member,
/// effect, or module its code reaches ([`Diagnostic::reached`]) in a file of version 8, and by
/// its target before.
pub fn baseline_keys(d: &Diagnostic, path: String, version: BaselineVersion) -> KeyedSites {
    // Where a group's report sits is no part of the group.
    let (path, qualname) = if d.group {
        (String::new(), String::new())
    } else if let Some(of) = d.key_qualname.as_ref().filter(|_| version.keys_by_code()) {
        (path, of.clone())
    } else {
        (path, d.qualname.clone())
    };
    let key = |target: &str| BaselineKey {
        path: path.clone(),
        qualname: qualname.clone(),
        rule_code: d.rule_code.clone(),
        target: target.to_owned(),
    };
    if version.keys_by_code() && !d.reached.is_empty() {
        return (d.reached.iter())
            .map(|r| (key(&r.name), r.sites))
            .collect();
    }
    let target = (d.key_target.as_deref())
        .filter(|_| version.keys_by_chain_call())
        .unwrap_or(&d.target);
    let folded = (d.folded.iter()).map(|(target, sites)| (key(target), (*sites).max(1)));
    std::iter::once((key(target), d.sites.max(1)))
        .chain(folded)
        .collect()
}

/// The contracts the reports of each key of `diags` are of, by the keys of a file of `version`;
/// `contracts_of` names those of one report. A key of no contract report has none, and neither
/// has a report a baseline never holds nor a key of any contract
/// ([`BaselineKey::of_any_contract`]).
pub fn baseline_contracts(
    diags: &[Diagnostic],
    key_path: &dyn Fn(&Path) -> String,
    contracts_of: &dyn Fn(&Diagnostic) -> Vec<EntryContract>,
    version: BaselineVersion,
) -> BTreeMap<BaselineKey, BTreeSet<EntryContract>> {
    let mut out: BTreeMap<BaselineKey, BTreeSet<EntryContract>> = BTreeMap::new();
    for d in (diags.iter()).filter(|d| !d.baseline_never && !d.contracts.is_empty()) {
        for (key, _) in baseline_keys(d, key_path(&d.path), version) {
            if !key.of_any_contract() {
                out.entry(key).or_default().extend(contracts_of(d));
            }
        }
    }
    out
}

/// Count violation sites (or diagnostics) per baseline key, and the heuristic ones among them,
/// the way a file of `version` counts and keys them.
pub fn baseline_counts(
    diags: &[Diagnostic],
    key_path: &dyn Fn(&Path) -> String,
    version: BaselineVersion,
) -> BTreeMap<BaselineKey, Tally> {
    counted_by(diags, key_path, version.unit(), &|d, path| {
        baseline_keys(d, path, version)
    })
}

fn counted_by(
    diags: &[Diagnostic],
    key_path: &dyn Fn(&Path) -> String,
    unit: CountUnit,
    keys: &dyn Fn(&Diagnostic, String) -> KeyedSites,
) -> BTreeMap<BaselineKey, Tally> {
    let mut out: BTreeMap<BaselineKey, Tally> = BTreeMap::new();
    for d in diags.iter().filter(|d| !d.baseline_never) {
        for (key, sites) in keys(d, key_path(&d.path)) {
            let count = match unit {
                CountUnit::Sites => sites,
                CountUnit::Diagnostics => 1,
            };
            let heuristic = if d.certainty == Certainty::Heuristic {
                count
            } else {
                0
            };
            let tally = out.entry(key).or_default();
            *tally = *tally + Tally { count, heuristic };
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const GITHUB: OutputFormat = OutputFormat::Github;

    fn key(path: &str, qualname: &str, target: &str) -> BaselineKey {
        BaselineKey {
            path: path.into(),
            qualname: qualname.into(),
            rule_code: "MUT201".into(),
            target: target.into(),
        }
    }

    fn diag(line: u32, code: &str, message: &str) -> Diagnostic {
        Diagnostic {
            path: PathBuf::from("src/a.py"),
            line,
            column: 5,
            span: Span { start: 0, end: 1 },
            qualname: "Parser.run".into(),
            rule_code: code.into(),
            rule_slug: "write-owner-violation".into(),
            target: "DataModel.fields".into(),
            severity: Severity::Error,
            certainty: Certainty::Exact,
            consequence: None,
            message: message.into(),
            help: None,
            evidence: None,
            blocker: None,
            related: vec![RelatedLocation {
                path: PathBuf::from("src/b.py"),
                line: 3,
                column: 1,
                span: Span { start: 0, end: 0 },
                message: "calls helper".into(),
            }],
            contract_locations: Vec::new(),
            fix: None,
            sites: 1,
            unresolved_sites: Vec::new(),
            fold_key: None,
            open_records: Vec::new(),
            contracts: Vec::new(),
            contract_entries: Vec::new(),
            allowed_examples: Vec::new(),
            group: false,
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
        }
    }

    /// `count` sites, `heuristic` of them heuristic.
    fn sites(count: u32, heuristic: u32) -> Tally {
        Tally { count, heuristic }
    }

    #[test]
    fn ratchet_detects_regressions_and_shrinkable_entries() {
        let k1 = key("src/a.py", "Parser.run", "DataModel.fields");
        let k2 = key("src/b.py", "Parser.old", "DataType.data_types");
        let baseline = RatchetBaseline {
            counts: BTreeMap::from([(k1.clone(), sites(1, 0)), (k2.clone(), sites(2, 0))]),
            version: BaselineVersion::V3,
            ..RatchetBaseline::default()
        };
        let current = BTreeMap::from([(k1.clone(), sites(2, 0)), (k2.clone(), sites(1, 0))]);
        let cmp = baseline.compare(&current);
        assert_eq!(
            cmp.regressions,
            vec![Regression {
                key: k1,
                allowed: sites(1, 0),
                found: sites(2, 0),
                joins: Vec::new()
            }]
        );
        assert_eq!(
            cmp.stale_entries,
            vec![StaleEntry {
                key: k2,
                allowed: sites(2, 0),
                found: sites(1, 0),
                within: Vec::new()
            }]
        );
    }

    #[test]
    fn an_entry_allows_the_tiers_it_recorded() {
        let k = key("src/a.py", "Parser.run", "DataModel.fields");
        let compare = |version, allowed: Tally, found: Tally| {
            let baseline = RatchetBaseline {
                counts: BTreeMap::from([(k.clone(), allowed)]),
                version,
                ..RatchetBaseline::default()
            };
            let cmp = baseline.compare(&BTreeMap::from([(k.clone(), found)]));
            (!cmp.regressions.is_empty(), !cmp.stale_entries.is_empty())
        };
        // (regressed, can shrink)
        let cases = [
            // A recorded heuristic site does not allow an exact one.
            (sites(1, 1), sites(1, 0), (true, false)),
            (sites(2, 1), sites(2, 0), (true, false)),
            (sites(2, 1), sites(2, 1), (false, false)),
            // An exact site that became heuristic is covered, and the entry can shrink to it.
            (sites(1, 0), sites(1, 1), (false, true)),
            (sites(2, 1), sites(1, 0), (false, true)),
            (sites(2, 1), sites(3, 3), (true, false)),
        ];
        for (allowed, found, expected) in cases {
            assert_eq!(
                compare(BaselineVersion::V3, allowed, found),
                expected,
                "{allowed:?} {found:?}"
            );
        }
        // An entry written before version 3 lets any of its sites be exact, and it holds no more
        // than it matched when they are heuristic now.
        assert_eq!(
            compare(BaselineVersion::V2, sites(1, 0), sites(1, 0)),
            (false, false)
        );
        assert_eq!(
            compare(BaselineVersion::V2, sites(1, 0), sites(1, 1)),
            (false, false)
        );
        assert_eq!(
            compare(BaselineVersion::V2, sites(1, 0), sites(2, 1)),
            (true, false)
        );
        // A hand-edited entry with more heuristic sites than sites allows no exact one.
        assert_eq!(sites(1, 2).exact(), 0);
    }

    #[test]
    fn ratchet_toml_round_trip_is_sorted() {
        let no_group: fn(&str) -> bool = |_| false;
        let position = |p| EntryContract::Position(std::num::NonZeroU32::new(p).unwrap());
        let named = BTreeSet::from([EntryContract::Name("fields".to_owned()), position(2)]);
        let baseline = RatchetBaseline::from_counts(
            BTreeMap::from([
                (key("src/z.py", "Z.run", "M.f"), sites(1, 1)),
                (key("src/a.py", "A.run", "M.f"), sites(3, 0)),
                (key("src/zero.py", "Z.none", "M.f"), sites(0, 0)),
            ]),
            BTreeMap::from([
                (key("src/a.py", "A.run", "M.f"), named),
                (
                    key("src/zero.py", "Z.none", "M.f"),
                    BTreeSet::from([position(1)]),
                ),
            ]),
        );
        let text = baseline.to_toml_string();
        assert!(text.find("src/a.py").unwrap() < text.find("src/z.py").unwrap());
        assert!(!text.contains("src/zero.py"));
        // The contracts by name, and one without a name by its position.
        assert!(
            text.contains("target = \"M.f\", count = 3, contracts = [\"fields\", 2] }"),
            "{text}"
        );
        assert_eq!(baseline.contracts.len(), 1);
        // The count of heuristic sites is left out when there are none.
        assert_eq!(text.matches("heuristic = ").count(), 1, "{text}");
        assert!(text.contains("target = \"M.f\", heuristic = 1 }"), "{text}");
        let back = RatchetBaseline::from_toml_str(&text, Path::new("b.toml"), no_group).unwrap();
        assert_eq!(back, baseline);
        assert!(
            RatchetBaseline::from_toml_str(
                "[[entries]]\npath = 1\n",
                Path::new("b.toml"),
                no_group
            )
            .is_err()
        );
        assert!(
            RatchetBaseline::from_toml_str("bogus = 1\n", Path::new("b.toml"), no_group).is_err()
        );
    }

    #[test]
    fn baseline_counts_group_by_key() {
        let d = diag(1, "MUT201", "m");
        let mut two_sites = d.clone();
        two_sites.sites = 2;
        let mut heuristic = d.clone();
        heuristic.certainty = Certainty::Heuristic;
        let diags = [d.clone(), d, two_sites, heuristic];
        let counts = |version| {
            baseline_counts(&diags, &|p| path_text(p), version)
                .values()
                .copied()
                .collect::<Vec<_>>()
        };
        // Sites: a report standing for two sites counts twice; diagnostics: once.
        assert_eq!(counts(BaselineVersion::V3), vec![sites(5, 1)]);
        assert_eq!(counts(BaselineVersion::V1), vec![sites(4, 1)]);
    }

    #[test]
    fn baseline_versions_set_the_count_unit() {
        let path = Path::new("b.toml");
        let entry = "[[entries]]\npath = \"a.py\"\nqualname = \"f\"\nrule_code = \"MUT201\"\ntarget = \"M.f\"\ncount = 1\n";
        // Files written before baselines counted sites keep counting diagnostics.
        for old in [entry.to_owned(), format!("version = 1\n{entry}")] {
            let b = RatchetBaseline::from_toml_str(&old, path, |_| false).unwrap();
            assert_eq!(b.version, BaselineVersion::V1);
            assert_eq!(b.version.unit().noun(), "diagnostic(s)");
            assert!(!b.version.records_heuristic());
            assert!(b.to_toml_string().contains("version = 1\n"));
        }
        for (number, version) in [(2, BaselineVersion::V2), (3, BaselineVersion::V3)] {
            let b = RatchetBaseline::from_toml_str(
                &format!("version = {number}\n{entry}"),
                path,
                |_| false,
            )
            .unwrap();
            assert_eq!(b.version, version);
            assert_eq!(b.version.unit().noun(), "site(s)");
            assert_eq!(b.version.records_heuristic(), number == 3);
            assert!(
                b.to_toml_string()
                    .contains(&format!("version = {number}\n"))
            );
        }
        let twice = format!(
            "version = 3\n{entry}{}",
            entry.replace("count = 1", "count = 4294967295")
        );
        assert_eq!(
            RatchetBaseline::from_toml_str(&twice, path, |_| false)
                .unwrap_err()
                .to_string(),
            "baseline b.toml lists a.py::f MUT201 `M.f` more than once; keep one entry"
        );
        let err = RatchetBaseline::from_toml_str(&format!("version = 9\n{entry}"), path, |_| false)
            .unwrap_err()
            .to_string();
        assert_eq!(
            err,
            "baseline b.toml has version 9; this heki reads versions 1 to 8"
        );
    }

    #[test]
    fn diagnostics_write_sites_to_json_only_above_one() {
        let mut d = diag(1, "MUT201", "m");
        let one = render(
            std::slice::from_ref(&d),
            &[],
            OutputFormat::Json,
            &Stylesheet::plain(),
            &|_, _| None,
        );
        assert!(!one.contains("\"sites\""), "{one}");
        d.sites = 3;
        let three = render(
            std::slice::from_ref(&d),
            &[],
            OutputFormat::Json,
            &Stylesheet::plain(),
            &|_, _| None,
        );
        assert!(three.contains("\"sites\": 3"), "{three}");
        let back: Vec<Diagnostic> = serde_json::from_str(&one).unwrap();
        assert_eq!(back[0].sites, 1);
    }

    #[test]
    fn parses_heki_and_noqa_inline_suppressions() {
        let parse =
            |comment: &str| parse_inline_ignores(comment, |word| word == "async-blocking-call");
        assert_eq!(parse("# heki: ignore"), Some(vec![]));
        assert_eq!(
            parse("# heki: ignore[EFF101, MUT201]"),
            Some(vec!["EFF101".into(), "MUT201".into()])
        );
        assert_eq!(parse("# noqa: EFF101"), Some(vec!["EFF101".into()]));
        assert_eq!(parse("# noqa"), Some(vec![]));
        assert_eq!(parse("# heki: nothing"), None);
        for unfinished in [
            "# heki: ignore[",
            "# heki: ignore[EFF101",
            "# heki: ignore[]",
            "# heki: ignore[ , ]",
        ] {
            assert_eq!(parse(unfinished), None, "{unfinished}");
        }
        assert_eq!(parse("# ordinary comment"), None);
    }

    /// A `# noqa:` list ends at the first word that is neither a code (uppercase letters, then
    /// digits, as Ruff reads one), `*`, nor a rule name: the rest is a note, as in Ruff.
    #[test]
    fn a_noqa_list_ends_at_the_first_word_that_is_not_a_code() {
        let parse =
            |comment: &str| parse_inline_ignores(comment, |word| word == "async-blocking-call");
        let codes = |list: &[&str]| Some(list.iter().map(|c| (*c).to_owned()).collect::<Vec<_>>());
        for (comment, expected) in [
            ("# noqa: F401 kept for side effects", codes(&["F401"])),
            ("# noqa: F401, EFF101 kept", codes(&["F401", "EFF101"])),
            ("# noqa: E501 F401 re-export", codes(&["E501", "F401"])),
            ("# noqa: E501,F401,because", codes(&["E501", "F401"])),
            ("# noqa: E501 note F401", codes(&["E501"])),
            ("# noqa: E501, note, F401", codes(&["E501"])),
            ("# noqa: E501 f401", codes(&["E501"])),
            ("# noqa: F401 -- kept", codes(&["F401"])),
            ("# noqa: F401 Kept", codes(&["F401"])),
            (
                "# noqa: EFF101, async-blocking-call kept",
                codes(&["EFF101", "async-blocking-call"]),
            ),
            (
                "# noqa: async-blocking-call re-export",
                codes(&["async-blocking-call"]),
            ),
            ("# noqa: *  kept", codes(&["*"])),
            // A malformed code before the note makes Ruff reject the whole comment.
            ("# noqa: EFF101, F401abc", None),
            ("# noqa: F401 E501x", None),
            ("# noqa: EFF101F", None),
            ("# noqa: F401;", None),
            ("# noqa: F401, Fx1", codes(&["F401"])),
            ("# noqa: F401 because F401abc", codes(&["F401"])),
            (
                "# noqa: EFF101, async-blocking-call, F401x",
                codes(&["EFF101", "async-blocking-call"]),
            ),
            ("# noqa: kept for side effects", None),
            ("# noqa: re-export", None),
            ("# noqa:", None),
        ] {
            assert_eq!(parse(comment), expected, "{comment}");
        }
    }

    /// What follows `noqa` is read as Ruff reads it: a note after a blank leaves it bare, a colon
    /// after blanks starts the list, and another character right after the word makes no
    /// suppression.
    #[test]
    fn what_follows_noqa_is_read_as_in_ruff() {
        let parse =
            |comment: &str| parse_inline_ignores(comment, |word| word == "async-blocking-call");
        let codes = |list: &[&str]| Some(list.iter().map(|c| (*c).to_owned()).collect::<Vec<_>>());
        for (comment, expected) in [
            ("# noqa because the loop is idle here", codes(&[])),
            ("#NOQA\tkept", codes(&[])),
            ("# noqa   ", codes(&[])),
            ("# noqa - EFF101", codes(&[])),
            ("# noqa : EFF101", codes(&["EFF101"])),
            ("# NoQA\t:F401, EFF101 kept", codes(&["F401", "EFF101"])),
            (
                "# noqa  :async-blocking-call",
                codes(&["async-blocking-call"]),
            ),
            ("# noqa :", None),
            ("# noqa : because", None),
            ("# noqanote", None),
            ("# noqa; F401", None),
            ("# noqa[F401]", None),
        ] {
            assert_eq!(parse(comment), expected, "{comment}");
        }
    }

    #[test]
    fn inline_ignores_from_comment_tokens() {
        let src = "a = 1  # heki: ignore[EFF101]\nb = 2  # type: ignore  # noqa: MUT201, async-blocking-call\nc = 3  # heki: ignore\n";
        // Spans as the tokenizer reports them: from `#` to end of line.
        let mut spans = Vec::new();
        let mut offset = 0u32;
        for line in src.split_inclusive('\n') {
            let start = offset + u32::try_from(line.find('#').unwrap()).unwrap();
            let end = offset + u32::try_from(line.trim_end_matches('\n').len()).unwrap();
            spans.push(Span { start, end });
            offset += u32::try_from(line.len()).unwrap();
        }
        let ign = InlineIgnores::from_comments(src, &spans, |word| word == "async-blocking-call");
        assert!(ign.is_suppressed(1, "EFF101", "async-blocking-call"));
        assert!(!ign.is_suppressed(1, "MUT201", "write-owner-violation"));
        assert!(ign.is_suppressed(2, "MUT201", "write-owner-violation"));
        assert!(ign.is_suppressed(2, "EFF101", "ASYNC-BLOCKING-CALL"));
        assert!(ign.is_suppressed(3, "DATA101", "loop-carried-concat"));
        assert!(!ign.is_suppressed(4, "DATA101", "loop-carried-concat"));
    }

    #[test]
    fn comment_spans_outside_the_source_are_ignored() {
        // Spans come from the parser of the same source; one that does not fit it (out of
        // range, reversed) suppresses nothing instead of panicking.
        let src = "a = 1  # heki: ignore\n";
        let spans = [Span { start: 7, end: 400 }, Span { start: 9, end: 8 }];
        let ign = InlineIgnores::from_comments(src, &spans, |_| false);
        assert!(!ign.is_suppressed(1, "EFF101", "async-blocking-call"));
    }

    #[cfg(unix)]
    #[test]
    fn json_reports_write_non_utf8_paths_lossily() {
        // Linux file names may be any bytes (APFS rejects them, so no end-to-end test on
        // macOS): such a path is written lossily instead of the report degrading to `[]`.
        use std::os::unix::ffi::OsStrExt;
        let mut d = diag(1, "MUT201", "m");
        d.path = PathBuf::from(std::ffi::OsStr::from_bytes(b"src/\xff.py"));
        d.related[0].path = d.path.clone();
        let out = render(
            &[d],
            &[],
            OutputFormat::Json,
            &Stylesheet::plain(),
            &|_, _| None,
        );
        let json: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(json[0]["path"], "src/\u{FFFD}.py");
        assert_eq!(json[0]["related"][0]["path"], "src/\u{FFFD}.py");
    }

    #[test]
    fn carets_and_sarif_columns_after_multibyte_characters() {
        // U+00E9 takes two bytes, one terminal column, and one UTF-16 unit; U+8A9E three bytes,
        // two columns, one unit; U+1F600 four bytes, two columns, two units. A tab stays a tab.
        let text = "\tx = \"\u{e9}\u{8a9e}\u{1f600}\"; time.sleep(1)";
        let mut d = diag(4, "EFF101", "m");
        d.column = u32::try_from(text.find("time").unwrap()).unwrap() + 1;
        d.related.clear();
        let line = |_: &Path, n: u32| (n == 4).then(|| text.to_owned());
        let full = render(
            std::slice::from_ref(&d),
            &[],
            OutputFormat::Full,
            &Stylesheet::plain(),
            &line,
        );
        assert!(
            full.contains(&format!("\n  | \t{}^\n", " ".repeat(13))),
            "{full:?}"
        );
        let s: serde_json::Value = serde_json::from_str(&render(
            &[d],
            &[],
            OutputFormat::Sarif,
            &Stylesheet::plain(),
            &line,
        ))
        .unwrap();
        assert_eq!(
            s["runs"][0]["results"][0]["locations"][0]["physicalLocation"]["region"]["startColumn"],
            14
        );
        assert_eq!(
            caret_padding("\u{e9}", 99),
            " ",
            "a column past the line end"
        );
        // A line that changed since it was analyzed (`--watch` reads it again to print it).
        assert_eq!(
            caret_padding("\u{e9}x", 2),
            "",
            "a column inside a character"
        );
        assert_eq!(display_width('\u{301}'), 0);
    }

    #[test]
    fn github_body_lists_related_locations_on_one_command_line() {
        let mut d = diag(2, "EFF101", "calls `f`");
        d.related = vec![
            RelatedLocation {
                path: PathBuf::from("src/b\r\n::error::x.py"),
                line: 3,
                column: 1,
                span: Span { start: 0, end: 0 },
                message: "100% a\r\n::error file=z::forged".into(),
            },
            RelatedLocation {
                path: PathBuf::from("src/c.py"),
                line: 4,
                column: 2,
                span: Span { start: 0, end: 0 },
                message: "then `g`".into(),
            },
        ];
        let none = |_: &Path, _: u32| None;
        let out = render(&[d], &[], GITHUB, &Stylesheet::plain(), &none);
        assert_eq!(
            out,
            "::error file=src/a.py,line=2,col=5,title=heki EFF101::calls `f`\
             %0Arelated: src/b%0D%0A::error::x.py:3:1: 100%25 a%0D%0A::error file=z::forged\
             %0Arelated: src/c.py:4:2: then `g`\n"
        );
        assert_eq!(out.lines().count(), 1);
        assert!(!out.contains('\r'));
    }

    #[test]
    fn github_without_related_entries_prints_the_message_alone() {
        let mut d = diag(2, "EFF101", "a: b, c");
        d.related.clear();
        d.path = PathBuf::from("src/x,y:z.py");
        let none = |_: &Path, _: u32| None;
        assert_eq!(
            render(&[d], &[], GITHUB, &Stylesheet::plain(), &none),
            "::error file=src/x%2Cy%3Az.py,line=2,col=5,title=heki EFF101::a: b, c\n"
        );
    }

    #[test]
    fn formats_render_every_style() {
        let mut diags = vec![diag(2, "MUT201", "write, outside: owners\nsecond")];
        diags[0].help = Some("use the store".into());
        let line = |_: &Path, n: u32| (n == 2).then(|| "    model.fields.append(x)".to_owned());
        let full = render(&diags, &[], OutputFormat::Full, &Stylesheet::plain(), &line);
        assert!(full.starts_with("src/a.py:2:5: MUT201 (write-owner-violation) [error] write"));
        assert!(full.contains("2 |     model.fields.append(x)"));
        assert!(full.contains("  |     ^"));
        assert!(
            full.ends_with("  = related: src/b.py:3:1: calls helper\n  = help: use the store\n\n"),
            "{full}"
        );
        assert_eq!(
            render(
                &diags,
                &[],
                OutputFormat::Concise,
                &Stylesheet::plain(),
                &line
            ),
            "src/a.py:2:5: MUT201 [error] write, outside: owners\nsecond\n"
        );
        assert_eq!(
            render(&diags, &[], GITHUB, &Stylesheet::plain(), &line),
            "::error file=src/a.py,line=2,col=5,title=heki MUT201::write, outside: owners%0Asecond%0Arelated: src/b.py:3:1: calls helper\n"
        );
        let json: Vec<Diagnostic> = serde_json::from_str(&render(
            &diags,
            &[],
            OutputFormat::Json,
            &Stylesheet::plain(),
            &line,
        ))
        .unwrap();
        assert_eq!(json, diags);
        let s: serde_json::Value = serde_json::from_str(&render(
            &diags,
            &[],
            OutputFormat::Sarif,
            &Stylesheet::plain(),
            &line,
        ))
        .unwrap();
        assert_eq!(s["version"], "2.1.0");
        assert_eq!(s["runs"][0]["tool"]["driver"]["name"], "heki");
        assert_eq!(s["runs"][0]["results"][0]["ruleId"], "MUT201");
        assert_eq!(
            s["runs"][0]["results"][0]["locations"][0]["physicalLocation"]["region"]["startLine"],
            2
        );
        assert_eq!(
            s["runs"][0]["results"][0]["relatedLocations"][0]["message"]["text"],
            "calls helper"
        );
        assert_eq!(
            s["runs"][0]["results"][0]["properties"]["help"],
            "use the store"
        );
    }

    #[test]
    fn only_heuristic_reports_are_labelled_and_sarif_gives_every_rule_a_precision() {
        let mut heuristic = diag(2, "EFF102", "m");
        heuristic.rule_slug = "loop-unpooled-client".into();
        heuristic.certainty = Certainty::Heuristic;
        heuristic.severity = Severity::Warning;
        heuristic.related.clear();
        let mut exact = diag(3, "MUT201", "m");
        exact.related.clear();
        let mut diags = [heuristic, exact];
        let none = |_: &Path, _: u32| None;
        assert_eq!(
            render(&diags, &[], OutputFormat::Full, &Stylesheet::plain(), &none),
            "src/a.py:2:5: EFF102 (loop-unpooled-client) [warning, heuristic] m\n\n\
             src/a.py:3:5: MUT201 (write-owner-violation) [error] m\n\n"
        );
        assert_eq!(
            render(
                &diags,
                &[],
                OutputFormat::Concise,
                &Stylesheet::plain(),
                &none
            ),
            "src/a.py:2:5: EFF102 [warning, heuristic] m\nsrc/a.py:3:5: MUT201 [error] m\n"
        );
        // The level of an annotation is the report's severity.
        assert_eq!(
            render(&diags, &[], GITHUB, &Stylesheet::plain(), &none),
            "::warning file=src/a.py,line=2,col=5,title=heki EFF102 (heuristic)::m\n\
             ::error file=src/a.py,line=3,col=5,title=heki MUT201::m\n"
        );
        // A heuristic report the configuration makes fail the run is an error.
        diags[0].severity = Severity::Error;
        assert!(
            render(&diags, &[], GITHUB, &Stylesheet::plain(), &none).starts_with(
                "::error file=src/a.py,line=2,col=5,title=heki EFF102 (heuristic)::m\n"
            )
        );
        let json: serde_json::Value = serde_json::from_str(&render(
            &diags,
            &[],
            OutputFormat::Json,
            &Stylesheet::plain(),
            &none,
        ))
        .unwrap();
        assert_eq!(
            [&json[0]["certainty"], &json[1]["certainty"]],
            ["heuristic", "exact"]
        );
        // `heki rule` prints the word the JSON output writes.
        for certainty in [Certainty::Exact, Certainty::Heuristic] {
            assert_eq!(serde_json::json!(certainty), certainty.word());
        }
        // A rule whose reports differ in certainty: its descriptor takes the least certain one,
        // and only the heuristic result is tagged.
        let mut proven = diag(4, "OPT110", "m");
        proven.rule_slug = "loop-linear-membership".into();
        proven.related.clear();
        let mut unproven = proven.clone();
        unproven.line = 5;
        unproven.certainty = Certainty::Heuristic;
        let diags = [diags[0].clone(), diags[1].clone(), proven, unproven];
        let s: serde_json::Value = serde_json::from_str(&render(
            &diags,
            &[],
            OutputFormat::Sarif,
            &Stylesheet::plain(),
            &none,
        ))
        .unwrap();
        assert_eq!(
            s["runs"][0]["tool"]["driver"]["rules"],
            serde_json::json!([
                {
                    "id": "EFF102",
                    "name": "loop-unpooled-client",
                    "helpUri": "https://heki.koxudaxi.dev/rules/loop-unpooled-client/",
                    "properties": { "precision": "medium", "tags": ["heuristic"] }
                },
                {
                    "id": "MUT201",
                    "name": "write-owner-violation",
                    "helpUri": "https://heki.koxudaxi.dev/rules/write-owner-violation/",
                    "properties": { "precision": "very-high" }
                },
                {
                    "id": "OPT110",
                    "name": "loop-linear-membership",
                    "helpUri": "https://heki.koxudaxi.dev/rules/loop-linear-membership/",
                    "properties": { "precision": "medium", "tags": ["heuristic"] }
                }
            ])
        );
        let tags: Vec<_> = (0..4)
            .map(|i| &s["runs"][0]["results"][i]["properties"]["tags"])
            .collect();
        let heuristic = serde_json::json!(["heuristic"]);
        assert_eq!(
            tags,
            [
                &heuristic,
                &serde_json::Value::Null,
                &serde_json::Value::Null,
                &heuristic
            ]
        );
    }

    #[test]
    fn a_report_is_exact_only_when_its_premises_and_its_rule_are() {
        use Certainty::{Exact, Heuristic};
        assert_eq!(Exact.at_most(Exact), Exact);
        assert_eq!(Exact.at_most(Heuristic), Heuristic);
        assert_eq!(Heuristic.at_most(Exact), Heuristic);
        assert_eq!(Heuristic.at_most(Heuristic), Heuristic);
    }

    #[test]
    fn a_report_without_help_has_no_help_line_and_a_null_field() {
        let diags = vec![diag(2, "MUT201", "m")];
        let full = render(
            &diags,
            &[],
            OutputFormat::Full,
            &Stylesheet::plain(),
            &|_, _| None,
        );
        assert!(!full.contains("= help:"), "{full}");
        let json: serde_json::Value = serde_json::from_str(&render(
            &diags,
            &[],
            OutputFormat::Json,
            &Stylesheet::plain(),
            &|_, _| None,
        ))
        .unwrap();
        assert_eq!(
            json[0].get("help"),
            Some(&serde_json::Value::Null),
            "{json}"
        );
        let s: serde_json::Value = serde_json::from_str(&render(
            &diags,
            &[],
            OutputFormat::Sarif,
            &Stylesheet::plain(),
            &|_, _| None,
        ))
        .unwrap();
        assert!(
            s["runs"][0]["results"][0].get("properties").is_none(),
            "{s}"
        );
    }

    #[test]
    fn a_relocated_report_moves_its_places_in_the_file_only() {
        use heki_ast::text::{OneFile, Piece};
        use heki_ast::{LineIndex, text};
        let (a, b) = (Path::new("src/a.py"), Path::new("src/b.py"));
        let at = |path: &Path, start: u32| {
            Place::new(
                path,
                Span {
                    start,
                    end: start + 1,
                },
            )
        };
        let line = |path: &Path, start: u32| text!["line ", Piece::Line(at(path, start))];
        let located = |path: &Path, start: u32| RelatedLocation {
            path: path.into(),
            line: 0,
            column: 0,
            span: at(path, start).span,
            message: line(path, start),
        };
        let unresolved = |start: u32| {
            let span = at(a, start).span;
            let (path, function, attribute) = (a.into(), "m.f".to_owned(), None);
            let kind = "direct_attr".to_owned();
            vec![
                UnresolvedSite::Call(UnresolvedCall {
                    path: a.into(),
                    line: 0,
                    column: 0,
                    function: function.clone(),
                    callee: None,
                    reason: "callable-value".into(),
                    parameter: None,
                    span,
                }),
                UnresolvedSite::Read(UnresolvedRead {
                    path: a.into(),
                    line: 0,
                    column: 0,
                    function: function.clone(),
                    attribute: attribute.clone(),
                    kind: kind.clone(),
                    access: ReadAccess::Read,
                    span,
                }),
                UnresolvedSite::Write(UnresolvedWrite {
                    path,
                    line: 0,
                    column: 0,
                    function,
                    attribute,
                    kind,
                    span,
                }),
            ]
        };
        // Every place of the report at `start` in `a` and at 30 in `b`.
        let report = |start: u32| Diagnostic {
            span: at(a, start).span,
            target: KeyText::excerpt(at(a, start)),
            message: line(b, 30),
            help: Some(line(a, start)),
            evidence: Some(line(a, start)),
            blocker: Some(line(a, start)),
            related: vec![located(a, start), located(b, 30)],
            fix: Some(vec![TextEdit {
                span: at(a, start).span,
                replacement: text![Piece::Excerpt(at(a, start))],
            }]),
            unresolved_sites: unresolved(start),
            fold_key: Some(FoldKey {
                text: "call".into(),
                places: vec![at(a, start), at(b, 30)],
            }),
            open_records: vec![
                OpenRecord::Premise(OpenPremise {
                    premise: "callee",
                    cause: "unknown",
                    at: Some(located(a, start)),
                    detail: None,
                }),
                OpenRecord::Condition(OpenCondition {
                    axis: Axis::Profitability,
                    condition: "loop",
                    cause: "unknown",
                    at: Some(located(a, start)),
                    detail: None,
                }),
            ],
            ..diag(0, "EFF101", "")
        };
        // An edit put three bytes before offset 10 of `a`, and nothing at 99.
        let to = |s: Span| match s.start {
            99 => None,
            10.. => Some(Span {
                start: s.start + 3,
                end: s.end + 3,
            }),
            _ => Some(s),
        };
        let mut moved = report(10);
        assert_eq!(moved.relocate(a, &to), Some(()));
        assert_eq!(moved, report(13));
        // A place before the edit keeps its rendering.
        let source = "x = 1\n";
        let lines = LineIndex::from_source(source);
        let mut kept = report(2);
        kept.render(&OneFile {
            path: a,
            text: source,
            lines: &lines,
        });
        assert_eq!(kept.relocate(a, &to), Some(()));
        assert_eq!(kept.target.as_str(), "=");
        assert_eq!(kept.help.as_ref().map(|h| h.as_str()), Some("line 1"));
        let mut unplaced = report(99);
        assert_eq!(unplaced.relocate(a, &to), None);
    }
}
