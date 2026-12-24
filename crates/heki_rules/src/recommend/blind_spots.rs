//! "Code heki cannot see into": where heki is silent, so no count of reports applies. The calls of
//! library names the ecosystem catalog has no entry for, with what `heki check` would report if
//! each waited or sent a database query (the hypothetical-catalog run); the calls heki does not
//! resolve, with why; the directories that, made source roots, resolve imports that name no
//! project module now (the source-root trial); and the functions with an A1 hazard.
//!
//! A library entry never enters the block: heki cannot verify what a library call does. A
//! source root enters it only after its trial.

use super::any_slots::{self, AnySlot, short};
use super::source_roots::{ImportsByPath, SourceRoot, SourceRoots};
use super::{ISSUES_URL, MAX_EXAMPLES, MAX_LISTED, RecommendError, analyze, printed};
use crate::blind_spots::{BlindSite, BlindSpots, CallCounts};
use crate::project::{ParsedFile, Project};
use heki_ast::LineIndex;
use heki_diagnostics::{Certainty, Stylesheet};
use heki_effect::ProjectDeclarations;
use heki_effect::SlotRef;
use heki_effect::code_kind::{is_sample, is_test_module, is_vendored};
use heki_effect::{BLOCKING_EFFECTS, FuncKey, ProjectIndex};
use heki_env::EcosystemOverride;
use heki_env::TestFiles;
use rustc_hash::{FxHashMap, FxHashSet};
use schemars::JsonSchema;
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::Path;

/// The most library names the hypothetical-catalog run gives an entry: those with the most
/// reach.
pub const MAX_TRIED_SYMBOLS: usize = 64;

/// The effects the hypothetical-catalog run gives each name: a wait on the network (`EFF101`)
/// and a database query (`EFF103`).
pub const HYPOTHETICAL_EFFECTS: [&str; 2] = ["blocking_net", "db_query"];

/// The rules the hypothetical-catalog run selects, by name, so that it prints their heuristic
/// reports too.
const HYPOTHETICAL_RULES: [&str; 2] = ["EFF101", "EFF103"];

/// The most rows a table of the text prints.
pub const MAX_TEXT_ROWS: usize = 10;

/// What heki cannot see.
#[derive(Debug, Clone, Default, Serialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct BlindSpotsSection {
    /// The calls of names of packages the ecosystem catalog does not cover, by package, the
    /// package with the most reach first: at most 50.
    pub uncatalogued: Vec<PackageCalls>,
    /// Names of packages the catalog covers that it has no entry for, which `heki check` would
    /// report if they waited or sent a query: at most 50.
    pub catalog_may_miss: Vec<SymbolCalls>,
    /// The calls heki resolves to no function, by function and reason, the most reach first: at
    /// most 50 of the project's own code, then at most 50 of the code listed apart.
    pub unresolved: Vec<UnresolvedCalls>,
    /// Directories that resolve imports naming no project module once they are source roots,
    /// the most imports first: at most 50.
    pub source_roots: Vec<SourceRoot>,
    /// Absent when no import names a file so, and with `src` set.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub imports_by_path: Option<ImportsByPath>,
    pub a1_hazards: A1Hazards,
    pub totals: Totals,
    /// Whether a list holds fewer entries than there are.
    pub truncated: bool,
}

/// The calls of the names of one package.
#[derive(Debug, Clone, Serialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct PackageCalls {
    pub package: String,
    #[serde(flatten)]
    pub counts: Counts,
    /// The names called, the one with the most reach first.
    pub symbols: Vec<SymbolCalls>,
}

/// How many calls there are, and what they may hold up.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct Counts {
    pub calls: usize,
    /// The calls that are awaited: whatever they run, they do not hold up the event loop.
    pub awaited: usize,
    /// The calls, not awaited, in a function on an event loop (an `async def`, or a function
    /// one runs on its thread): one that waits holds the loop up.
    pub on_event_loop: usize,
    /// The calls inside a loop of their function, or in a function below a loop.
    pub in_loops: usize,
}

impl From<CallCounts> for Counts {
    fn from(c: CallCounts) -> Self {
        Self {
            calls: c.calls,
            awaited: c.awaited,
            on_event_loop: c.on_event_loop,
            in_loops: c.in_loops,
        }
    }
}

impl Counts {
    /// The order of reach: the calls that may hold up an event loop, then those in loops, then
    /// all, the most first.
    fn reach(&self) -> impl Ord {
        (
            std::cmp::Reverse(self.on_event_loop),
            std::cmp::Reverse(self.in_loops),
            std::cmp::Reverse(self.calls),
        )
    }
}

/// The calls of one library name.
#[derive(Debug, Clone, Serialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct SymbolCalls {
    /// Spelled as an entry of `[[tool.heki.ecosystem]]` needs it: entries are looked up by this
    /// exact name, without inheritance or aliases.
    pub symbol: String,
    /// `own` when a call of the name is in the project's own code; otherwise where its first
    /// call is.
    pub code: Code,
    #[serde(flatten)]
    pub counts: Counts,
    /// The `EFF101` reports `heki check` would print if the call waited on the network, from
    /// the hypothetical-catalog run (`null`: the name was not tried).
    pub if_waits: Option<TrialReports>,
    /// The `EFF103` reports `heki check` would print if the call sent a database query (`null`:
    /// not tried).
    pub if_queries: Option<TrialReports>,
    /// The first 50 calls.
    pub examples: Vec<Site>,
}

impl SymbolCalls {
    /// The order of the lists of names: those the project's own code calls first, then by
    /// reach.
    fn order(&self) -> impl Ord + '_ {
        (self.code != Code::Own, self.counts.reach(), &self.symbol)
    }
}

/// The reports of one rule the hypothetical-catalog run printed, by certainty.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct TrialReports {
    pub exact: usize,
    pub heuristic: usize,
}

impl TrialReports {
    fn total(self) -> usize {
        self.exact + self.heuristic
    }
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct Site {
    pub path: String,
    pub line: u32,
    pub column: u32,
    /// The function making the call.
    pub function: String,
}

/// The calls one function makes that heki resolves to no function, for one reason.
#[derive(Debug, Clone, Serialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct UnresolvedCalls {
    pub function: String,
    pub path: String,
    /// Why: `unannotated-parameter`, `lambda-parameter`, `unpassed-lambda-parameter`, `unresolved-annotation`, `any-value`,
    /// `callable-value`, `unbound-name`, `unlisted-protocol`, `call-result`, `attribute`,
    /// `computed-name`, `too-many-implementations`, `unknown-member`, or `untyped-value`.
    pub reason: String,
    /// The parameter, for a reason about one.
    pub parameter: Option<String>,
    /// For `any-value`: the attribute whose items the calls' receivers are, when they read it
    /// by iterating or subscripting it; absent otherwise.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub slot: Option<AnySlot>,
    /// The methods and names called, each once, sorted.
    pub names: Vec<String>,
    /// Where the function is.
    pub code: Code,
    /// Whether the function reaches a blocking effect heki sees: the calls are at an I/O
    /// boundary.
    pub reaches_blocking: bool,
    #[serde(flatten)]
    pub counts: Counts,
    /// The first 50 calls.
    pub examples: Vec<Site>,
}

impl UnresolvedCalls {
    /// The function the calls are in: its file and its name, since two functions of different
    /// files may print the same name (a function `c` of module `a.b`, a method `c` of class `b`
    /// of module `a`).
    fn function_key(&self) -> (&str, &str) {
        (&self.path, &self.function)
    }
}

/// Where a blind call is: in the project's own code, or in code beside it that the section lists
/// apart, after the project's own.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Code {
    /// The project's own code: none of the others.
    #[default]
    Own,
    /// Test code, as `relax-async-in-tests` finds it.
    Test,
    /// Examples and documentation code (`examples/`, `docs/`).
    Sample,
    /// Code copied in from another project (`_vendor/`, `third_party/`).
    Vendored,
}

impl Code {
    /// Where the project file `rel` is.
    pub(super) fn of(rel: &str, tests: &TestFiles) -> Self {
        if is_test_module(rel, tests) {
            Self::Test
        } else if is_vendored(rel) {
            Self::Vendored
        } else if is_sample(rel) {
            Self::Sample
        } else {
            Self::Own
        }
    }
}

/// The functions where assumption A1 does not hold (`heki assumptions` lists them).
#[derive(Debug, Clone, Copy, Default, Serialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct A1Hazards {
    /// The functions with an A1 hazard: the Soundness lane proves nothing in them.
    pub functions: usize,
    /// Of those, the functions too large to model at all.
    pub unmodeled: usize,
}

#[derive(Debug, Clone, Default, Serialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct Totals {
    /// The calls of names of packages the catalog does not cover.
    pub uncatalogued: Counts,
    pub uncatalogued_packages: usize,
    pub uncatalogued_symbols: usize,
    /// The calls of names of packages the catalog covers, without an entry.
    pub registered_calls: usize,
    pub unresolved: Counts,
    /// The unresolved calls by reason.
    pub unresolved_by_reason: BTreeMap<String, usize>,
    /// The functions making a call heki resolves to no function.
    pub unresolved_functions: usize,
    /// The groups of those calls by function and reason.
    pub unresolved_groups: usize,
    /// The directories of `source_roots`, those past the first 50 included.
    pub source_root_candidates: usize,
    /// The calls of names below a directory of `source_roots`: calls of the project's files,
    /// which the library names leave out.
    pub below_source_roots: usize,
    /// The library names the hypothetical-catalog run gave an entry.
    pub tried: usize,
    /// The library names it did not: past the first 64 by reach.
    pub not_tried: usize,
}

/// Orders the unresolved calls as the section lists them: the project's own code first, then by
/// function, those with a call on an event loop (awaited or not) first, then those with the most
/// calls in loops (a call the loop rules cannot see past repeats per item), then those with the
/// most groups (values heki gives no class), then those with the most calls. A function's groups
/// stay together. No weight: each key only breaks the ties of the one before.
fn sort_unresolved(unresolved: &mut [UnresolvedCalls]) {
    let mut functions: FxHashMap<(String, String), (bool, usize, usize, usize)> =
        FxHashMap::default();
    for u in unresolved.iter() {
        let (path, function) = u.function_key();
        let f = (functions.entry((path.to_owned(), function.to_owned()))).or_default();
        f.0 |= on_event_loop(&u.counts);
        f.1 += u.counts.in_loops;
        f.2 += 1;
        f.3 += u.counts.calls;
    }
    unresolved.sort_by_cached_key(|u| {
        let (boundary, in_loops, groups, calls) = functions[&(u.path.clone(), u.function.clone())];
        (
            u.code != Code::Own,
            !boundary,
            std::cmp::Reverse(in_loops),
            std::cmp::Reverse(groups),
            std::cmp::Reverse(calls),
            u.function.clone(),
            u.path.clone(),
            u.reason.clone(),
            u.parameter.clone(),
        )
    });
}

/// The blind calls of the discovery run's index, as the section lists them, before the trials.
pub(super) struct Discovered {
    /// Every library name without an entry, registered package or not, by package then name.
    symbols: Vec<(bool, SymbolCalls)>,
    pub unresolved: Vec<UnresolvedCalls>,
    pub totals: Totals,
}

impl Discovered {
    /// The blind calls `index` records ([`crate::recommend_facts`]) in `files`, with paths
    /// written by `shown`.
    pub fn of(
        index: &ProjectIndex,
        files: &[ParsedFile],
        tests: &TestFiles,
        shown: &dyn Fn(&Path) -> String,
    ) -> Self {
        let rels: FxHashMap<&Path, &str> = (files.iter())
            .map(|f| (f.path.as_path(), f.rel.as_str()))
            .collect();
        let code = |path: &Path| {
            let rel = rels.get(path).copied().unwrap_or_default();
            Code::of(rel, tests)
        };
        let reaches_blocking = |function: &FuncKey| {
            index.summary(function).is_some_and(|s| {
                (s.direct_exec_effects.iter())
                    .chain(&s.transitive_exec_effects)
                    .any(|e| BLOCKING_EFFECTS.contains(e))
            })
        };
        let lines: FxHashMap<&Path, LineIndex> = files
            .iter()
            .map(|f| (f.path.as_path(), LineIndex::from_source(&f.source)))
            .collect();
        let site = |s: &BlindSite<'_>| {
            let (line, column) = lines
                .get(s.path)
                .map_or((0, 0), |l| l.line_col(s.span.start));
            Site {
                path: shown(s.path),
                line,
                column,
                function: s.function.fqn(),
            }
        };
        let examples = |sites: &[BlindSite<'_>]| sites.iter().take(MAX_LISTED).map(site).collect();
        let spots = BlindSpots::of(index);
        let t = spots.totals();
        let mut symbols = Vec::new();
        for package in &spots.uncatalogued {
            for s in &package.symbols {
                symbols.push((
                    package.registered,
                    SymbolCalls {
                        symbol: s.symbol.to_owned(),
                        code: (s.sites.iter())
                            .map(|site| code(site.path))
                            .find(|c| *c == Code::Own)
                            .or_else(|| s.sites.first().map(|site| code(site.path)))
                            .unwrap_or_default(),
                        counts: s.counts.into(),
                        if_waits: None,
                        if_queries: None,
                        examples: examples(&s.sites),
                    },
                ));
            }
        }
        let mut unresolved: Vec<UnresolvedCalls> = spots
            .unresolved
            .iter()
            .map(|u| UnresolvedCalls {
                function: u.function.fqn(),
                path: shown(u.path),
                reason: u.reason.as_str().to_owned(),
                parameter: u.reason.parameter().map(str::to_owned),
                slot: u.reason.slot().map(AnySlot::of),
                names: u.names.iter().map(|n| (*n).to_owned()).collect(),
                code: code(u.path),
                reaches_blocking: reaches_blocking(u.function),
                counts: u.counts.into(),
                examples: examples(&u.sites),
            })
            .collect();
        sort_unresolved(&mut unresolved);
        let unresolved_total = unresolved.len();
        // The code listed apart has a list of its own: ranked after the project's own code, it
        // would never be listed in a project with more groups of its own than the list holds.
        let own = unresolved.iter().filter(|u| u.code == Code::Own).count();
        let mut apart = unresolved.split_off(own);
        unresolved.truncate(MAX_LISTED);
        apart.truncate(MAX_LISTED);
        unresolved.append(&mut apart);
        let totals = Totals {
            uncatalogued: Counts::default(),
            uncatalogued_packages: 0,
            uncatalogued_symbols: 0,
            registered_calls: t.registered_calls,
            unresolved: t.unresolved.into(),
            unresolved_by_reason: t
                .unresolved_by_reason
                .into_iter()
                .map(|(reason, calls)| (reason.to_owned(), calls))
                .collect(),
            unresolved_functions: spots
                .unresolved
                .iter()
                .map(|u| u.function)
                .collect::<BTreeSet<_>>()
                .len(),
            unresolved_groups: unresolved_total,
            source_root_candidates: 0,
            below_source_roots: 0,
            tried: 0,
            not_tried: 0,
        };
        Self {
            symbols,
            unresolved,
            totals,
        }
    }

    /// The names the hypothetical-catalog run tries: the first [`MAX_TRIED_SYMBOLS`], those the
    /// project's own code calls before the rest, each by reach, leaving out the names of the
    /// project's files below a directory of `roots`.
    pub fn to_try(&self, roots: &SourceRoots) -> Vec<String> {
        let mut ranked: Vec<&SymbolCalls> = self
            .symbols
            .iter()
            .map(|(_, s)| s)
            .filter(|s| !roots.names_project_file(&s.symbol))
            .collect();
        ranked.sort_by(|a, b| a.order().cmp(&b.order()));
        ranked
            .into_iter()
            .take(MAX_TRIED_SYMBOLS)
            .map(|s| s.symbol.clone())
            .collect()
    }
}

/// What the hypothetical-catalog run gives each name it tried.
#[derive(Debug, Default)]
pub(super) struct Trial {
    tried: BTreeSet<String>,
    /// The `EFF101` and the `EFF103` reports of each name.
    found: BTreeMap<String, (TrialReports, TrialReports)>,
    /// A report named several of the names tried: it counts for the first.
    several: bool,
}

/// The hypothetical-catalog run: `project` analyzed ([`analyze`]) with an entry of
/// [`HYPOTHETICAL_EFFECTS`] for each of `tried` added to its configuration, running the rules
/// those effects make report. Each report counts for the name tried that its chain ends at (the
/// first by name when it names several). Returns the project with its configuration as it was.
pub(super) fn hypothetical_catalog(
    project: Project,
    tried: Vec<String>,
    declarations: &ProjectDeclarations,
) -> Result<(Project, Trial), RecommendError> {
    let mut cfg = project.env.cfg.clone();
    cfg.ecosystem
        .extend(tried.iter().map(|symbol| EcosystemOverride {
            symbol: symbol.clone(),
            effects: Some(HYPOTHETICAL_EFFECTS.map(str::to_owned).to_vec()),
            ..EcosystemOverride::default()
        }));
    let (project, diags, _) = analyze(project, cfg, &HYPOTHETICAL_RULES, declarations)?;
    let mut trial = Trial {
        tried: tried.into_iter().collect(),
        ..Trial::default()
    };
    for d in printed(diags) {
        let mut named = d
            .target
            .split(", ")
            .filter(|name| trial.tried.contains(*name));
        let Some(first) = named.next() else {
            continue;
        };
        trial.several |= named.next().is_some();
        let (waits, queries) = trial.found.entry(first.to_owned()).or_default();
        // The run selects these two rules only.
        let rule = if d.rule_code == "EFF101" {
            waits
        } else {
            queries
        };
        match d.certainty {
            Certainty::Exact => rule.exact += 1,
            Certainty::Heuristic => rule.heuristic += 1,
        }
    }
    Ok((project, trial))
}

impl Discovered {
    /// The section, with what `trial` found for the names it tried, the source roots `roots`
    /// tried, and the functions with an A1 hazard in `files`. The calls of names of the
    /// project's files that `roots` knows are left out of the library names: heki takes them for
    /// a library's only because the source roots give the files other names.
    pub fn finish(
        self,
        trial: &Trial,
        roots: SourceRoots,
        files: &[ParsedFile],
    ) -> BlindSpotsSection {
        let mut totals = self.totals;
        let mut registered = Vec::new();
        let mut packages: BTreeMap<String, Vec<SymbolCalls>> = BTreeMap::new();
        for (in_registered, mut s) in self.symbols {
            if roots.names_project_file(&s.symbol) {
                totals.below_source_roots += s.counts.calls;
                continue;
            }
            if trial.tried.contains(&s.symbol) {
                let found = trial.found.get(&s.symbol).copied().unwrap_or_default();
                (s.if_waits, s.if_queries) = (Some(found.0), Some(found.1));
                totals.tried += 1;
            } else {
                totals.not_tried += 1;
            }
            if in_registered {
                registered.push(s);
            } else {
                let package = s.symbol.split('.').next().unwrap_or(&s.symbol).to_owned();
                packages.entry(package).or_default().push(s);
            }
        }
        totals.source_root_candidates = roots.total;
        let mut truncated = totals.unresolved_groups > self.unresolved.len()
            || roots.total > roots.candidates.len();
        let mut uncatalogued: Vec<PackageCalls> = packages
            .into_iter()
            .map(|(package, mut symbols)| {
                symbols.sort_by(|a, b| a.order().cmp(&b.order()));
                let mut counts = Counts::default();
                for s in &symbols {
                    counts.calls += s.counts.calls;
                    counts.awaited += s.counts.awaited;
                    counts.on_event_loop += s.counts.on_event_loop;
                    counts.in_loops += s.counts.in_loops;
                }
                totals.uncatalogued_symbols += symbols.len();
                truncated |= symbols.len() > MAX_LISTED;
                symbols.truncate(MAX_LISTED);
                PackageCalls {
                    package,
                    counts,
                    symbols,
                }
            })
            .collect();
        for p in &uncatalogued {
            totals.uncatalogued.calls += p.counts.calls;
            totals.uncatalogued.awaited += p.counts.awaited;
            totals.uncatalogued.on_event_loop += p.counts.on_event_loop;
            totals.uncatalogued.in_loops += p.counts.in_loops;
        }
        totals.uncatalogued_packages = uncatalogued.len();
        uncatalogued
            .sort_by(|a, b| (a.counts.reach(), &a.package).cmp(&(b.counts.reach(), &b.package)));
        truncated |= uncatalogued.len() > MAX_LISTED;
        uncatalogued.truncate(MAX_LISTED);
        // Only the names heki would report through: the catalog covers the package.
        let mut catalog_may_miss: Vec<SymbolCalls> = registered
            .into_iter()
            .filter(|s| hypothetical_reports(s) > 0)
            .collect();
        catalog_may_miss.sort_by(|a, b| {
            (
                std::cmp::Reverse(hypothetical_reports(a)),
                a.counts.reach(),
                &a.symbol,
            )
                .cmp(&(
                    std::cmp::Reverse(hypothetical_reports(b)),
                    b.counts.reach(),
                    &b.symbol,
                ))
        });
        truncated |= catalog_may_miss.len() > MAX_LISTED;
        catalog_may_miss.truncate(MAX_LISTED);
        let mut a1_hazards = A1Hazards::default();
        for f in files.iter().flat_map(|f| &f.ir.functions) {
            if !f.a1_hazards.is_empty() {
                a1_hazards.functions += 1;
                a1_hazards.unmodeled += usize::from(f.is_unmodeled());
            }
        }
        BlindSpotsSection {
            uncatalogued,
            catalog_may_miss,
            unresolved: self.unresolved,
            source_roots: roots.candidates,
            imports_by_path: roots.by_path,
            a1_hazards,
            totals,
            truncated,
        }
    }
}

/// The reports `heki check` would print through the name if it waited or sent a query.
fn hypothetical_reports(s: &SymbolCalls) -> usize {
    s.if_waits.unwrap_or_default().total() + s.if_queries.unwrap_or_default().total()
}

/// The notes the section adds to the report's.
pub(super) fn notes(section: &BlindSpotsSection, trial: &Trial) -> Vec<String> {
    let mut notes = Vec::new();
    if section.totals.tried > 0 {
        notes.push(format!(
            "\"if it waits\" and \"if it sends a query\" come from a trial run that gives each \
             library name tried a catalog entry with `effects = [\"{}\", \"{}\"]`: what `heki \
             check` would print if the call waited on the network or sent a database query. heki \
             cannot see what these calls do, so no entry for them is in the block; add one in \
             `[[tool.heki.ecosystem]]` if you know.",
            HYPOTHETICAL_EFFECTS[0], HYPOTHETICAL_EFFECTS[1]
        ));
    }
    if section.totals.not_tried > 0 {
        notes.push(format!(
            "Only the {} library names with the most reach were tried; {} more were not.",
            section.totals.tried, section.totals.not_tried
        ));
    }
    if section.totals.below_source_roots > 0 {
        notes.push(format!(
            "{} call(s) of names of the project's files are not counted as library calls: heki \
             takes them for a library's only because the source roots give the files other names.",
            section.totals.below_source_roots
        ));
    }
    if trial.several {
        notes.push(
            "A report naming several of the library names tried counts for the first by name."
                .to_owned(),
        );
    }
    notes
}

// ------------------------------------------------------------------------------ text

/// Why heki resolves no function for a call, as the text says it.
fn why(u: &UnresolvedCalls) -> String {
    let parameter = u.parameter.as_deref().unwrap_or_default();
    let why = match u.reason.as_str() {
        "unannotated-parameter" => format!("parameter `{parameter}` has no annotation"),
        "lambda-parameter" => format!(
            "parameter `{parameter}` of a lambda has no class: type the parameter of the \
             callable the lambda is passed to, or name its classes in a `lambda-parameters` table"
        ),
        "unpassed-lambda-parameter" => format!(
            "parameter `{parameter}` of a lambda that is passed to no call has no class: use a \
             named function with an annotated parameter"
        ),
        "unresolved-annotation" => {
            format!("the annotation of parameter `{parameter}` names no class heki knows")
        }
        "any-value" => match &u.slot {
            Some(slot) => {
                let annotated = (slot.annotation.as_deref())
                    .map(|a| format!(", annotated `{a}`"))
                    .unwrap_or_default();
                let attr = format!("{}.{}", short(&slot.holder), slot.attribute);
                match slot.part.as_str() {
                    "items" => format!("the items of `{attr}`{annotated}"),
                    "values" => format!("the values of `{attr}`{annotated}"),
                    key => format!("the value of `{attr}{key}`{annotated}"),
                }
            }
            None => "a value annotated `Any` or `object`".to_owned(),
        },
        "callable-value" => "a value annotated `Callable`".to_owned(),
        "unbound-name" => "a name nothing heki sees binds".to_owned(),
        "unlisted-protocol" => "a protocol whose implementations heki cannot list".to_owned(),
        "call-result" => "a call's result heki gives no class".to_owned(),
        "attribute" => "an attribute heki gives no class".to_owned(),
        "computed-name" => "a method named at run time (`getattr`)".to_owned(),
        "too-many-implementations" => "more implementations than heki follows".to_owned(),
        "unknown-member" => {
            "a member heki does not find: a base it knows nothing of, or a module it could not \
             read"
                .to_owned()
        }
        _ => "a value heki gives no class".to_owned(),
    };
    if u.names.is_empty() {
        why
    } else {
        format!("{why} ({})", u.names.join(", "))
    }
}

/// What a trial counted for a name under the rule `code` (`None`: not tried), as the text says
/// it.
fn hypothetical(code: &str, counts: Option<TrialReports>) -> String {
    let Some(counts) = counts else {
        return "not tried".to_owned();
    };
    let found: Vec<String> = [("exact", counts.exact), ("heuristic", counts.heuristic)]
        .into_iter()
        .filter(|(_, n)| *n > 0)
        .map(|(tier, n)| format!("{n} {tier}"))
        .collect();
    if found.is_empty() {
        "-".to_owned()
    } else {
        format!("{code} {}", found.join(", "))
    }
}

/// Whether calls of a name may hold up an event loop or wait in one: an execution boundary.
fn on_event_loop(c: &Counts) -> bool {
    c.on_event_loop + c.awaited > 0
}

/// The order of the names of a table and of the takeaway (docs/recommend.md, "What heki cannot
/// see"): those whose trial changes a report first, then those the project's own code calls,
/// then those called on an event loop, then the most calls. No weight: each key only breaks the
/// ties of the one before, and the trial's counts are no key, since they say what heki would
/// report if the name waited, not whether it does.
fn name_order(s: &SymbolCalls) -> impl Ord + '_ {
    (
        hypothetical_reports(s) == 0,
        s.code != Code::Own,
        !on_event_loop(&s.counts),
        std::cmp::Reverse(s.counts.calls),
        &s.symbol,
    )
}

/// The library name without a catalog entry the takeaway names ([`name_order`]).
pub(super) fn first_uncatalogued(section: &BlindSpotsSection) -> Option<&str> {
    (section.uncatalogued.iter())
        .flat_map(|p| &p.symbols)
        .min_by(|a, b| name_order(a).cmp(&name_order(b)))
        .map(|s| s.symbol.as_str())
}

/// The name heki's catalog lacks in a package it covers that the takeaway names.
pub(super) fn first_catalog_may_miss(section: &BlindSpotsSection) -> Option<&str> {
    (section.catalog_may_miss.iter())
        .min_by(|a, b| name_order(a).cmp(&name_order(b)))
        .map(|s| s.symbol.as_str())
}

/// One row of a table of library names: a receiver, a class with the methods of it called or a
/// module with the functions of it called, or a name alone.
struct Receiver<'s> {
    name: &'s str,
    symbols: Vec<&'s SymbolCalls>,
    counts: Counts,
    waits: TrialReports,
    queries: TrialReports,
}

impl Receiver<'_> {
    /// The order of the rows: called on an event loop first, then the most calls.
    fn order(&self) -> impl Ord + '_ {
        (
            !on_event_loop(&self.counts),
            std::cmp::Reverse(self.counts.calls),
            self.name,
        )
    }

    /// The name column: the name itself when the row has one, so that it is spelled as a
    /// catalog entry needs it.
    fn shown(&self) -> String {
        match self.symbols.as_slice() {
            [one] => one.symbol.clone(),
            many => format!("{} ({} names)", self.name, many.len()),
        }
    }
}

/// `symbols` as rows, one per receiver: a name another of them extends is a class, the receiver
/// of its methods and of itself (its constructor); any other name's receiver is the name before
/// its last dot, its class or its module.
fn receivers<'s>(symbols: &[&'s SymbolCalls]) -> Vec<Receiver<'s>> {
    let names: BTreeSet<&str> = symbols.iter().map(|s| s.symbol.as_str()).collect();
    let mut rows: BTreeMap<&str, Receiver<'s>> = BTreeMap::new();
    for s in symbols {
        let name = s.symbol.as_str();
        let extended = (names
            .range::<str, _>((std::ops::Bound::Excluded(name), std::ops::Bound::Unbounded)))
        .next()
        .is_some_and(|next| next.strip_prefix(name).is_some_and(|m| m.starts_with('.')));
        let receiver = match name.rsplit_once('.') {
            Some((parent, _)) if !extended => parent,
            _ => name,
        };
        let row = rows.entry(receiver).or_insert_with(|| Receiver {
            name: receiver,
            symbols: Vec::new(),
            counts: Counts::default(),
            waits: TrialReports::default(),
            queries: TrialReports::default(),
        });
        row.symbols.push(s);
        row.counts.calls += s.counts.calls;
        row.counts.awaited += s.counts.awaited;
        row.counts.on_event_loop += s.counts.on_event_loop;
        row.counts.in_loops += s.counts.in_loops;
        let (waits, queries) = (
            s.if_waits.unwrap_or_default(),
            s.if_queries.unwrap_or_default(),
        );
        row.waits.exact += waits.exact;
        row.waits.heuristic += waits.heuristic;
        row.queries.exact += queries.exact;
        row.queries.heuristic += queries.heuristic;
    }
    let mut rows: Vec<Receiver<'s>> = rows.into_values().collect();
    rows.sort_by(|a, b| a.order().cmp(&b.order()));
    rows
}

/// The first few of `names`, as the text lists them in parentheses.
fn first_names<'a>(names: impl Iterator<Item = &'a str>) -> String {
    let mut names: Vec<&str> = names.collect();
    let more = names.len() > MAX_EXAMPLES;
    names.truncate(MAX_EXAMPLES);
    if more {
        names.push("...");
    }
    names.join(", ")
}

/// The line on the rows of code the section lists apart, after the project's own.
const APART: &str = "in tests, samples or vendored code";

/// A table of the library names `symbols` whose trial changes a report, one row per receiver
/// ([`receivers`]): those the project's own code calls, then a line on the others ([`APART`]).
/// Returns whether it printed a table.
fn names_table(out: &mut String, symbols: &[&SymbolCalls]) -> bool {
    let (own, apart): (Vec<&SymbolCalls>, Vec<&SymbolCalls>) =
        symbols.iter().partition(|s| s.code == Code::Own);
    let rows = receivers(&own);
    let shown = &rows[..rows.len().min(MAX_TEXT_ROWS)];
    if !shown.is_empty() {
        let names: Vec<String> = shown.iter().map(Receiver::shown).collect();
        let width = (names.iter().map(String::len).max())
            .unwrap_or_default()
            .max("name".len());
        let trials: Vec<(String, String)> = (shown.iter())
            .map(|r| {
                (
                    hypothetical("EFF101", Some(r.waits)),
                    hypothetical("EFF103", Some(r.queries)),
                )
            })
            .collect();
        let waits_width = (trials.iter().map(|(w, _)| w.len()).max())
            .unwrap_or_default()
            .max("if it waits".len());
        let _ = writeln!(
            out,
            "    {:<width$}  calls  async  loops  {:<waits_width$}  if it sends a query",
            "name", "if it waits"
        );
        for ((r, name), (waits, queries)) in shown.iter().zip(&names).zip(&trials) {
            let c = r.counts;
            let _ = writeln!(
                out,
                "    {name:<width$}  {:>5}  {:>5}  {:>5}  {waits:<waits_width$}  {queries}",
                c.calls, c.on_event_loop, c.in_loops
            );
        }
        if rows.len() > shown.len() {
            let _ = writeln!(
                out,
                "    and {} more receiver(s) whose trial changes a report",
                rows.len() - shown.len()
            );
        }
    }
    if !apart.is_empty() {
        let mut apart = apart;
        apart.sort_by(|a, b| name_order(a).cmp(&name_order(b)));
        let _ = writeln!(
            out,
            "    {} name(s) whose trial changes a report, called only {APART} ({})",
            apart.len(),
            first_names(apart.iter().map(|s| s.symbol.as_str()))
        );
    }
    !shown.is_empty()
}

/// The names of the packages the catalog does not cover, as the text prints them: those whose
/// trial changes a report ([`names_table`]), then those whose trial changes none and those not
/// tried, each counted on a line. Returns whether it printed a table.
fn uncatalogued_names(out: &mut String, section: &BlindSpotsSection) -> bool {
    let listed: Vec<&SymbolCalls> = (section.uncatalogued.iter())
        .flat_map(|p| &p.symbols)
        .collect();
    let reporting: Vec<&SymbolCalls> = (listed.iter().copied())
        .filter(|s| hypothetical_reports(s) > 0)
        .collect();
    let table = names_table(out, &reporting);
    let more = |n: usize| {
        if reporting.is_empty() {
            n.to_string()
        } else {
            format!("and {n} more")
        }
    };
    let mut quiet: Vec<&SymbolCalls> = (listed.iter().copied())
        .filter(|s| s.if_waits.is_some() && hypothetical_reports(s) == 0)
        .collect();
    if !quiet.is_empty() {
        quiet.sort_by(|a, b| a.order().cmp(&b.order()));
        let _ = writeln!(
            out,
            "    {} name(s) whose trial changes no report ({})",
            more(quiet.len()),
            first_names(quiet.iter().map(|s| s.symbol.as_str()))
        );
    }
    let not_tried = listed.iter().filter(|s| s.if_waits.is_none()).count();
    if not_tried > 0 {
        let _ = writeln!(
            out,
            "    {} name(s) not tried, past the first {MAX_TRIED_SYMBOLS} by reach",
            more(not_tried)
        );
    }
    let unlisted = section.totals.uncatalogued_symbols - listed.len();
    if unlisted > 0 {
        let _ = writeln!(out, "    and {unlisted} more name(s), not listed");
    }
    table
}

/// The unresolved calls as rows: a function's groups are one row (a function is its file and its
/// name, [`UnresolvedCalls::function_key`]), and the rows of one file whose groups say the same
/// (the same receiver, as far as the facts tell) are one row, in the order of the first.
fn unresolved_rows<'u>(
    listed: &'u [UnresolvedCalls],
) -> Vec<(Vec<&'u str>, Vec<&'u UnresolvedCalls>)> {
    let mut by_function: Vec<(&str, Vec<&UnresolvedCalls>)> = Vec::new();
    for u in listed {
        match (by_function.iter_mut()).find(|(_, g)| g[0].function_key() == u.function_key()) {
            Some((_, groups)) => groups.push(u),
            None => by_function.push((&u.function, vec![u])),
        }
    }
    type Says<'u> = (String, Option<String>, Option<&'u SlotRef>, Vec<String>);
    let says = |groups: &[&'u UnresolvedCalls]| -> Vec<Says<'u>> {
        (groups.iter())
            .map(|u| {
                let slot = u.slot.as_ref().map(|s| &s.slot);
                (u.reason.clone(), u.parameter.clone(), slot, u.names.clone())
            })
            .collect()
    };
    let mut rows: Vec<(Vec<&str>, Vec<&UnresolvedCalls>)> = Vec::new();
    for (function, groups) in by_function {
        let same = rows.iter_mut().find(|(_, g)| {
            g[0].path == groups[0].path && g[0].code == groups[0].code && {
                let first: Vec<&UnresolvedCalls> = g
                    .iter()
                    .copied()
                    .filter(|u| u.function == g[0].function)
                    .collect();
                says(&first) == says(&groups)
            }
        });
        match same {
            Some((functions, g)) => {
                functions.push(function);
                g.extend(groups);
            }
            None => rows.push((vec![function], groups)),
        }
    }
    rows
}

/// The `why` of a row: each distinct reason of its groups.
fn row_why(groups: &[&UnresolvedCalls]) -> String {
    let mut whys: Vec<String> = Vec::new();
    for u in groups {
        let w = why(u);
        if !whys.contains(&w) {
            whys.push(w);
        }
    }
    whys.join("; ")
}

/// The calls heki does not resolve, as the text prints them: the rows of the project's own code
/// ([`unresolved_rows`]), then a line on the others ([`APART`]).
fn unresolved_table(out: &mut String, section: &BlindSpotsSection) {
    let t = &section.totals;
    let rows = unresolved_rows(&section.unresolved);
    let (own, apart): (Vec<_>, Vec<_>) = rows
        .into_iter()
        .partition(|(_, groups)| groups[0].code == Code::Own);
    let shown = &own[..own.len().min(MAX_TEXT_ROWS)];
    let functions: Vec<String> = (shown.iter())
        .map(|(functions, _)| match functions.len() {
            1 => functions[0].to_owned(),
            n => format!("{} and {} more", functions[0], n - 1),
        })
        .collect();
    if !shown.is_empty() {
        let width = (functions.iter().map(String::len).max())
            .unwrap_or_default()
            .max("function".len());
        let _ = writeln!(
            out,
            "    {:<width$}  calls  async  loops  blocking  why",
            "function"
        );
        for ((_, groups), function) in shown.iter().zip(&functions) {
            let mut c = Counts::default();
            for u in groups {
                c.calls += u.counts.calls;
                c.on_event_loop += u.counts.on_event_loop;
                c.in_loops += u.counts.in_loops;
            }
            let blocking = if groups.iter().any(|u| u.reaches_blocking) {
                "yes"
            } else {
                "-"
            };
            let _ = writeln!(
                out,
                "    {function:<width$}  {:>5}  {:>5}  {:>5}  {blocking:<8}  {}",
                c.calls,
                c.on_event_loop,
                c.in_loops,
                row_why(groups)
            );
        }
    }
    let mut offers = Vec::new();
    for u in shown.iter().flat_map(|(_, groups)| groups) {
        u.slot
            .iter()
            .for_each(|slot| any_slots::line(slot, &mut offers));
    }
    // Groups of several functions read one slot: its line once.
    let mut seen = FxHashSet::default();
    offers.retain(|line| seen.insert(line.clone()));
    for line in offers {
        let _ = writeln!(out, "    {line}");
    }
    if own.len() > shown.len() {
        let _ = writeln!(out, "    and {} more row(s)", own.len() - shown.len());
    }
    if !apart.is_empty() {
        let functions = apart
            .iter()
            .flat_map(|(functions, _)| functions.iter().copied());
        let _ = writeln!(
            out,
            "    {} row(s) {APART} ({})",
            apart.len(),
            first_names(functions)
        );
    }
    // Past the list, nothing is known of where the calls are.
    let unlisted = t.unresolved_groups - section.unresolved.len();
    if unlisted > 0 {
        let _ = writeln!(out, "    and {unlisted} more group(s), not listed");
    }
}

/// The section as the text prints it. `root` is the project root as the output writes it.
pub(super) fn render(out: &mut String, section: &BlindSpotsSection, styles: &Stylesheet) {
    let heading = "Code heki cannot see into (no report either way)";
    let _ = writeln!(out, "\n{}", styles.heading(heading));
    let t = &section.totals;
    let mut empty = true;
    let mut tables = false;
    // The one part of the section that enters the block comes first.
    for root in section.source_roots.iter().take(MAX_TEXT_ROWS) {
        empty = false;
        let mut names: Vec<&str> = root.examples.iter().map(|e| e.name.as_str()).collect();
        names.dedup();
        let more = if names.len() > MAX_EXAMPLES {
            ", ..."
        } else {
            ""
        };
        names.truncate(MAX_EXAMPLES);
        let verdict = if root.in_block {
            "in the block".to_owned()
        } else {
            format!("stays out: {}", root.reason)
        };
        let _ = writeln!(
            out,
            "  source root `{}`: {} import(s) name its files ({}{more}): {verdict}",
            root.directory,
            root.imports,
            names.join(", ")
        );
    }
    let shown_roots = section.source_roots.len().min(MAX_TEXT_ROWS);
    if t.source_root_candidates > shown_roots {
        let _ = writeln!(
            out,
            "  and {} more source-root candidate(s)",
            t.source_root_candidates - shown_roots
        );
    }
    if let Some(by_path) = &section.imports_by_path {
        empty = false;
        let _ = writeln!(out, "  {}", by_path.line(""));
    }
    if t.uncatalogued_symbols > 0 {
        empty = false;
        let _ = writeln!(
            out,
            "  calls of packages heki's catalog does not cover: {} call(s) of {} name(s) in {} \
             package(s)",
            t.uncatalogued.calls, t.uncatalogued_symbols, t.uncatalogued_packages
        );
        tables |= uncatalogued_names(out, section);
    }
    if !section.catalog_may_miss.is_empty() {
        empty = false;
        let _ = writeln!(
            out,
            "  names heki's catalog lacks in packages it covers, which heki would report through \
             if they waited or sent a query (if they do, report them at {ISSUES_URL})"
        );
        let symbols: Vec<&SymbolCalls> = section.catalog_may_miss.iter().collect();
        tables |= names_table(out, &symbols);
    }
    if tables {
        out.push_str(
            "  if it waits, if it sends a query: what heki check would print if the call waited on \
             the network or sent a database query; a trial, not a fact (Notes)\n",
        );
    }
    if t.unresolved.calls > 0 {
        empty = false;
        let _ = writeln!(
            out,
            "  calls heki does not resolve: {} call(s) in {} function(s)",
            t.unresolved.calls, t.unresolved_functions
        );
        unresolved_table(out, section);
    }
    let a1 = section.a1_hazards;
    if a1.functions > 0 {
        empty = false;
        let _ = writeln!(
            out,
            "  {} function(s) with an A1 hazard, {} of them too large to model: the Soundness lane \
             proves nothing in them (`heki assumptions` lists them)",
            a1.functions, a1.unmodeled
        );
    }
    if empty {
        out.push_str(
            "  Nothing: every call resolves, every library name called has a catalog entry, and \
             every function is modeled.\n",
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_text_says_why_a_call_is_not_resolved() {
        for (reason, parameter, names, said) in [
            (
                "unannotated-parameter",
                Some("client"),
                vec!["get", "post"],
                "parameter `client` has no annotation (get, post)",
            ),
            (
                "lambda-parameter",
                Some("q"),
                vec!["go"],
                "parameter `q` of a lambda has no class: type the parameter of the callable the \
                 lambda is passed to, or name its classes in a `lambda-parameters` table (go)",
            ),
            (
                "unpassed-lambda-parameter",
                Some("q"),
                vec!["go"],
                "parameter `q` of a lambda that is passed to no call has no class: use a named \
                 function with an annotated parameter (go)",
            ),
            (
                "unresolved-annotation",
                Some("x"),
                vec![],
                "the annotation of parameter `x` names no class heki knows",
            ),
            (
                "any-value",
                None,
                vec![],
                "a value annotated `Any` or `object`",
            ),
            (
                "callable-value",
                None,
                vec![],
                "a value annotated `Callable`",
            ),
            (
                "unbound-name",
                None,
                vec![],
                "a name nothing heki sees binds",
            ),
            (
                "unlisted-protocol",
                None,
                vec![],
                "a protocol whose implementations heki cannot list",
            ),
            (
                "call-result",
                None,
                vec![],
                "a call's result heki gives no class",
            ),
            (
                "attribute",
                None,
                vec![],
                "an attribute heki gives no class",
            ),
            (
                "computed-name",
                None,
                vec![],
                "a method named at run time (`getattr`)",
            ),
            (
                "too-many-implementations",
                None,
                vec![],
                "more implementations than heki follows",
            ),
            (
                "unknown-member",
                None,
                vec!["m"],
                "a member heki does not find: a base it knows nothing of, or a module it could \
                 not read (m)",
            ),
            ("untyped-value", None, vec![], "a value heki gives no class"),
        ] {
            let calls = UnresolvedCalls {
                function: "f".into(),
                path: "a.py".into(),
                reason: reason.into(),
                parameter: parameter.map(str::to_owned),
                slot: None,
                names: names.into_iter().map(str::to_owned).collect(),
                code: Code::Own,
                reaches_blocking: false,
                counts: Counts::default(),
                examples: Vec::new(),
            };
            assert_eq!(why(&calls), said, "{reason}");
        }
    }

    #[test]
    fn a_name_not_tried_is_told_apart_from_one_that_reports_nothing() {
        let counts = |exact, heuristic| Some(TrialReports { exact, heuristic });
        for (code, counts, said) in [
            ("EFF101", counts(2, 1), "EFF101 2 exact, 1 heuristic"),
            ("EFF101", counts(0, 3), "EFF101 3 heuristic"),
            ("EFF103", counts(0, 0), "-"),
            ("EFF103", None, "not tried"),
        ] {
            assert_eq!(hypothetical(code, counts), said);
        }
    }
}
