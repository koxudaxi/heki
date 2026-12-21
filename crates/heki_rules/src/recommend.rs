//! `heki recommend` (experimental): advice on the configuration of one project, computed from
//! the analysis `heki check` runs on it (docs/recommend.md).
//!
//! The discovery run analyzes the project once with every rule selected, as `heki check` would
//! with that selection: inline suppressions and `per-file-ignores` apply. What the current
//! configuration shows is the part of that run's reports whose rules it selects, which is what
//! `heki check` prints, since a rule's reports do not depend on which other rules are selected.
//! The contract trial declares every contract candidate at once; the verification run is
//! `heki check` with the whole block applied, and gives the counts the block promises. Each run
//! builds its index after the previous one is dropped, from the files parsed once.
//! The report is the same for the same input, configuration, and heki version: every list is
//! sorted, and every cap is a count.

mod any_slots;
pub mod blind_spots;
pub mod block;
pub mod contracts;
mod layers;
pub mod premises;
pub mod rules;
mod scopes;
mod takeaways;
pub mod types;
mod walls;

use crate::project::{
    Facts, Indexed, ParsedFile, Project, ProjectError, paths_leave_out, regressed,
};
use crate::selection::{RuleSelection, SelectionError, Selectors, not_failing_note};
use crate::{
    CORE_RULES, Certainty, Consequence, RuleConfigError, SummarySnapshot, fold_root_causes,
};
use heki_diagnostics::{Diagnostic, RatchetBaseline, Stylesheet};
use heki_effect::{ProjectDeclarations, ProjectIndex};
use heki_env::{ConfigLayout, HekiConfig, LintConfig, Severity};
use heki_kb::EffectiveEcosystemKb;
use rustc_hash::FxHashSet;
use schemars::JsonSchema;
use serde::Serialize;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use thiserror::Error;

/// The `version` of the JSON object: it changes when a field is removed or changes meaning;
/// fields are only added within a version.
pub const RECOMMEND_VERSION: u32 = 3;

/// Where the JSON Schema of the object is published (`docs/schemas/recommend-3.json`).
pub const SCHEMA_URL: &str = "https://heki.koxudaxi.dev/schemas/recommend-3.json";

/// The most entries a list of the JSON object holds; the list says when it holds fewer than
/// there are.
pub const MAX_LISTED: usize = 50;

/// The most examples a line of the text names.
pub const MAX_EXAMPLES: usize = 3;

/// The most entries below the project root the count of the Python files the paths leave out
/// looks at: past them, it says how many it found so far.
pub const MAX_CENSUS_ENTRIES: usize = 10_000;

/// Where to report what only heki can change: a fact only its shipped catalog can hold.
pub const ISSUES_URL: &str = concat!(env!("CARGO_PKG_REPOSITORY"), "/issues");

/// The file the configuration goes into when the project has none.
const NEW_CONFIG_FILE: &str = "pyproject.toml";

#[derive(Debug, Error)]
pub enum RecommendError {
    #[error(transparent)]
    Selection(#[from] SelectionError),
    #[error(transparent)]
    Rules(#[from] RuleConfigError),
    #[error(transparent)]
    Project(#[from] ProjectError),
}

impl heki_env::Explain for RecommendError {
    fn explain(&self) -> heki_env::Problem {
        match self {
            Self::Selection(e) => e.explain(),
            Self::Rules(e) => e.explain(),
            Self::Project(e) => e.explain(),
        }
    }
}

/// What `heki recommend` analyzes, and how it writes paths.
pub struct Request<'a> {
    pub project: Project,
    /// The project root as the output writes it (`.` for the working directory).
    pub root: String,
    /// The rule selection the advice is relative to: the command line over the configuration.
    pub current: RuleSelection,
    /// The summary snapshot `MUT103` compares with, when the current selection runs it.
    pub snapshot: Option<SummarySnapshot>,
    /// The Ratchet baseline the current configuration compares with.
    pub baseline: Option<RatchetBaseline>,
    /// The paths given on the command line.
    pub paths: &'a [PathBuf],
    /// The paths the run analyzes ([`CommandPaths::analyzed`](crate::project::CommandPaths)):
    /// what the command naming the counted reports has to carry.
    pub analyzed_paths: &'a [PathBuf],
    /// The words of the `heki check` options that analyze and select as this run did.
    pub check_options: Vec<String>,
    /// A path as the output writes it: relative to the working directory when inside it, as
    /// `heki check` writes paths.
    pub shown: &'a dyn Fn(&Path) -> String,
    /// The files that could not be read or parsed, as `heki check` reports them.
    pub errors: Vec<String>,
    /// Show every block of contracts and every site keeping them at `unresolved = "ignore"`
    /// (up to [`MAX_LISTED`]), not the first few of each.
    pub all: bool,
    /// The section printed in full, alone.
    pub focus: Option<Focus>,
    /// Also apply the exact suggestion groups to the files' text ([`Advice::edited`]).
    pub diff: bool,
    /// The suggestion groups the output lists and `diff` applies: the analysis is the whole
    /// project's.
    pub narrowing: types::Narrowing,
    /// What the advice reads of the disk besides the project.
    pub surroundings: Surroundings,
    /// Told the phase the advice is in, for a person waiting on it (`Searching contract
    /// candidates`); one at most per phase.
    pub phase: &'a dyn Fn(&str),
}

/// What the advice reads of the disk besides the project's files and configuration, read before
/// it: the same project, request, and surroundings give the same advice.
#[derive(Debug)]
pub struct Surroundings {
    /// The Python files below the root the paths leave out, and those files as read (none when
    /// the census was cut short: the advice reads no file then).
    left_out: (LeftOut, Vec<blind_spots::LeftOutFile>),
    /// Whether a summary snapshot is saved at the project root.
    snapshot_saved: bool,
    /// The type checker the project configures.
    type_checker: types::TypeChecker,
}

impl Surroundings {
    /// The surroundings of `project`, with paths written by `shown`.
    pub fn read<T, C>(
        project: &Project<T, C>,
        shown: &dyn Fn(&Path) -> String,
    ) -> Result<Self, ProjectError> {
        Ok(Self {
            left_out: left_out(project, shown)?,
            snapshot_saved: project.env.root.join(crate::SNAPSHOT_FILE).is_file(),
            type_checker: types::type_checker(&project.env.root, shown),
        })
    }
}

/// The section `heki recommend --focus` prints in full, alone. The analysis is the same: the
/// JSON object keeps every field and its meaning.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    /// "Read-only parameters", with every exact group.
    Types,
}

/// What [`recommend`] gives.
#[derive(Debug, Clone)]
pub struct Advice {
    pub report: RecommendReport,
    /// With [`Request::diff`], the files the exact suggestion groups edit, by path.
    pub edited: Vec<types::EditedFile>,
    /// The keys to add, of which the report holds the TOML and the values.
    pub block: block::Block,
    /// What the text of the report shows: [`render_text`] of the report with them in other
    /// styles prints [`RecommendReport::content`] colored.
    pub text: TextOptions,
}

/// The JSON object `heki recommend --output-format json` prints.
#[derive(Debug, Clone, Serialize, JsonSchema)]
#[schemars(title = "heki recommend", deny_unknown_fields)]
pub struct RecommendReport {
    /// The URL of this schema.
    #[serde(rename = "$schema")]
    pub schema: String,
    pub kind: ReportKind,
    /// The version of the object's fields: it changes when a field is removed or changes
    /// meaning; fields are only added within a version.
    #[schemars(range(min = RECOMMEND_VERSION, max = RECOMMEND_VERSION))]
    pub version: u32,
    /// The version of heki that wrote the report.
    pub heki: String,
    /// The project root, as the output writes paths (`.` for the working directory).
    pub root: String,
    /// The configuration file the run read, or `null` when the project has none.
    pub config_file: Option<String>,
    /// The table the configuration's keys are under in that file: `tool.heki` in a
    /// `pyproject.toml`, empty for a file that holds them at its top level (`heki.toml`).
    pub table_prefix: String,
    pub analyzed: Analyzed,
    /// The analyses the report was computed from, in the order they ran.
    pub runs: Vec<Run>,
    pub reports_now: ReportsNow,
    /// What keeps the heuristic reports of exact claims heuristic.
    pub open_premises: premises::OpenPremises,
    /// What heki cannot see: no count of reports applies there.
    pub blind_spots: blind_spots::BlindSpotsSection,
    /// Every rule the configuration does not run in full: the rules it leaves off, and the exact
    /// rules whose heuristic reports it withholds. The block's rules come first.
    pub rules: Vec<rules::RuleAdvice>,
    /// The contracts the code keeps, as the blocks the configuration block declares: candidates
    /// the contract trial kept, merged where their entries differ only in their targets or
    /// scopes, then applied with the whole block by the verification run. By kind, then by rank
    /// within it: the first 3 of each kind, or every one with `heki recommend --all`.
    pub contracts: Vec<contracts::ContractAdvice>,
    /// The blocks past the first 3 of their kind, which neither the report nor the configuration
    /// block holds.
    pub contracts_not_shown: Vec<contracts::NotShown>,
    /// The accesses heki cannot tie to a class that keep blocks at `unresolved = "ignore"`, each
    /// site once.
    pub contract_blockers: contracts::ContractBlockers,
    /// The standard types the code already keeps: annotation edits, each group a claim with
    /// premises.
    pub suggestions: types::Section,
    /// The candidates a run with them declared reported for: not in the block.
    pub rejected_contracts: Vec<contracts::RejectedContract>,
    /// The candidates past the cap of their kind, which no trial declared.
    pub contracts_not_tried: Vec<contracts::NotTried>,
    /// The entries of the contracts configured now that match nothing in the analyzed files, one
    /// per kind, key, and text, in configuration order.
    pub unmatched_entries: Vec<crate::unmatched::UnmatchedEntry>,
    /// What the reader should know to weigh the advice.
    pub notes: Vec<String>,
    /// The keys `config_toml` adds or changes, as the configuration's keys and values.
    pub config: serde_json::Map<String, serde_json::Value>,
    /// The keys to add or change, as TOML for `config_file` (empty when nothing is added).
    pub config_toml: String,
    /// The report as the text output prints it.
    pub content: String,
}

#[derive(Debug, Clone, Copy, Serialize, JsonSchema)]
pub enum ReportKind {
    #[serde(rename = "heki-recommend")]
    HekiRecommend,
}

/// The files the report was computed from.
#[derive(Debug, Clone, Serialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct Analyzed {
    /// The files analyzed.
    pub files: usize,
    /// The functions in them, module bodies included.
    pub functions: usize,
    /// The files that could not be read or parsed, as `heki check` reports them.
    pub errors: Vec<String>,
    /// The paths given on the command line.
    pub paths: Vec<String>,
    /// The paths the run analyzes, as the command naming the counted reports writes them.
    #[serde(skip)]
    pub check_paths: Vec<String>,
    /// The `heki check` options the run's own options give: what the command naming the counted
    /// reports carries.
    #[serde(skip)]
    pub check_options: Vec<String>,
    pub left_out: LeftOut,
}

/// The Python files below the project root that the paths given leave out: heki takes the
/// files it analyzed as the whole project.
#[derive(Debug, Clone, Serialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct LeftOut {
    /// How many were found (when `truncated`, a lower bound).
    pub python_files: usize,
    /// The files found, in the order of a walk of the root sorted by name.
    pub files: Vec<String>,
    /// Whether the count stopped before the end (after 50 files, or after the first 10,000
    /// entries below the root) or could not read an entry.
    pub truncated: bool,
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct Run {
    pub label: RunLabel,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum RunLabel {
    /// Every rule selected, on the configuration as it is.
    Discovery,
    /// The source-root trial: the module names of the files with directories added to `src`,
    /// and the imports they resolve (no analysis).
    SourceRoots,
    /// The configuration with a catalog entry that waits and sends a query for each library
    /// name tried, and the rules those effects make report.
    HypotheticalCatalog,
    /// The files of the suggestions analyzed again with their edits applied, every rule
    /// selected (the annotation trial).
    AnnotationTrial,
    /// The project analyzed again with the annotations offered for the attributes whose `Any`
    /// items calls read applied (`unresolved[].slot.offer`).
    SlotTrial,
    /// The discovery run again with the source roots the block sets (`src`): the contract
    /// candidates, named as `heki check` names the modules with them, and the reports of the
    /// configuration's own contracts there. The contract trial, the pattern trial, and the
    /// verification run analyze the files with them too.
    SourceRootDiscovery,
    /// The configuration with every contract candidate declared, the contract rules selected.
    ContractTrial,
    /// The configuration with each class pattern of the blocks shown declared alone, the rules
    /// of their kinds selected.
    PatternTrial,
    /// The configuration with the whole block applied, the block's rules and contracts selected.
    Verification,
}

/// What the current configuration shows, as `heki check` prints it: reports that share a root
/// cause are folded into one.
#[derive(Debug, Clone, Serialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct ReportsNow {
    /// The reports `heki check` prints without a baseline.
    pub shown: usize,
    pub exact: usize,
    pub heuristic: usize,
    /// The heuristic reports of exact rules that `lint.heuristic = false` leaves out.
    pub withheld_heuristic: usize,
    /// Always 0: `lint.heuristic` no longer turns rules on, so no rule is off only because it
    /// is false. Kept for the readers of version 3.
    pub heuristic_rules_off: usize,
    /// With a baseline: the reports it allows, and the regressions `heki check` prints.
    pub baseline: Option<BaselineSplit>,
    /// The reports `heki check` judges, those shown or with a baseline the regressions, that
    /// make it fail (exit code 1) at the configuration's `fail-on`: the errors, or every one at
    /// `fail-on = "warning"`.
    pub failing: usize,
    /// Of the exact reports of a bug `heki check` judges now, the one naming the fewest other
    /// places, which the text names.
    #[serde(skip)]
    pub easiest_exact: Option<ExactReport>,
}

/// One report `heki check` prints, as the text names it.
#[derive(Debug, Clone)]
pub struct ExactReport {
    pub code: String,
    pub path: String,
    pub line: u32,
    /// The function the report is in; empty at module level.
    pub function: String,
    /// The report's own place and the others it names: the hops of a call chain, a definition.
    pub places: usize,
    /// The exact reports of a bug `heki check` judges now, this one among them.
    pub among: usize,
}

impl ExactReport {
    /// Of the exact reports of a bug in `judged`, the one naming the fewest other places, the
    /// first `heki check` prints on a tie.
    fn easiest(judged: &[Diagnostic], shown: &dyn Fn(&Path) -> String) -> Option<Self> {
        let bug = |d: &&Diagnostic| {
            d.certainty == Certainty::Exact
                && crate::find_rule(&d.rule_code).is_some_and(|r| r.consequence == Consequence::Bug)
        };
        let bugs: Vec<&Diagnostic> = judged.iter().filter(bug).collect();
        let d = (bugs.iter())
            .min_by_key(|d| (d.related.len(), &d.path, d.line, d.column, &d.rule_code))?;
        Some(Self {
            code: d.rule_code.clone(),
            path: shown(&d.path),
            line: d.line,
            function: d.qualname.clone(),
            places: 1 + d.related.len(),
            among: bugs.len(),
        })
    }
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct BaselineSplit {
    pub allowed: usize,
    pub regressions: usize,
}

/// The JSON Schema of [`RecommendReport`], as `docs/schemas/recommend-3.json` publishes it.
pub fn json_schema() -> serde_json::Value {
    let mut schema = schemars::schema_for!(RecommendReport);
    schema.insert("$id".to_owned(), SCHEMA_URL.into());
    schema.to_value()
}

/// The report on `request`'s project.
pub fn recommend(request: Request<'_>) -> Result<Advice, RecommendError> {
    let Request {
        project,
        root,
        current,
        snapshot,
        baseline,
        paths,
        analyzed_paths,
        check_options,
        shown,
        errors,
        all,
        focus,
        diff,
        narrowing,
        surroundings,
        phase,
    } = request;
    let Surroundings {
        left_out: (left_out, left_out_files),
        snapshot_saved,
        type_checker,
    } = surroundings;
    let explicit_snapshot = snapshot_option(&check_options);
    let has_effects = snapshot.as_ref().map(|s| s.functions.is_some());
    let snapshot_state = match (explicit_snapshot, snapshot_saved) {
        (Some(path), _) => rules::SnapshotState::Explicit { path, has_effects },
        (None, true) => rules::SnapshotState::RootFile { has_effects },
        (None, false) => rules::SnapshotState::None,
    };
    let snapshot_available = !matches!(snapshot_state, rules::SnapshotState::None);
    let listing = match (all, focus) {
        (true, _) => types::Listing::Every,
        (false, Some(Focus::Types)) => types::Listing::Exact,
        (false, None) => types::Listing::First,
    };
    let env = &project.env;
    // Without a configuration file, the keys go into a new `pyproject.toml`.
    let layout = env
        .config_file
        .as_deref()
        .map_or(ConfigLayout::PyProject, ConfigLayout::of);
    let config_file = env.config_file.as_deref().map(shown);
    let functions = project.files.iter().map(|f| f.ir.functions.len()).sum();
    let files = project.files.len();
    let selection = discovery_selection(&env.cfg.lint, &current)?;
    let mut runs = vec![Run {
        label: RunLabel::Discovery,
    }];
    // Every analysis of the project under its own catalog is summarized against these.
    let decls = project.declarations();
    let mut discovery =
        Indexed::build_declared(project, selection, snapshot, Facts::Recommend, &decls)?;
    // The heuristic reports of exact claims record what they leave open, and why.
    let (diags, _) = discovery.diagnose_units(&discovery.project.units(), true)?;
    let files_analyzed = &discovery.project.files;
    let open_premises = premises::open_premises(&diags, shown);
    let mut discovered = blind_spots::Discovered::of(
        &discovery.index,
        files_analyzed,
        &discovery.project.env.cfg.test_files,
        shown,
    );
    let slot_edits = any_slots::prepare(
        &mut discovered.unresolved,
        &discovery.index,
        &discovery.decls,
        files_analyzed,
        discovery.project.env.runtime.pep649_deferred_annotations,
        shown,
    );
    let mut rules = rules::advise(&rules::Inputs {
        current: &current,
        baseline: baseline.as_ref(),
        files: files_analyzed,
        discovery: &diags,
        snapshot_state,
    });
    let fail_on = discovery.project.env.cfg.lint.fail_on_severity();
    let reports_now = reports_now(
        &current,
        baseline.as_ref(),
        files_analyzed,
        &diags,
        (fail_on, shown),
    );
    let env = &discovery.project.env;
    let (index, completed) = (&discovery.index, &discovery.decls);
    let unmatched_entries = crate::unmatched_entries(env, index, completed, &current)?;
    phase("Searching contract candidates");
    let generated = candidates(&discovery, &current)?;
    // Snapshot resolved callees before `types::suggest` consumes the discovery index.
    let callees_before = discovery.index.resolved_callee_fingerprints();
    // The annotation trial builds its index from the discovery index's files: the discovery
    // index is gone afterwards.
    phase("Trying type annotations");
    let mut suggestions = types::suggest(&mut discovery, &current, diags, type_checker, shown)?;
    suggestions.narrow(&narrowing);
    if suggestions.tried {
        runs.push(Run {
            label: RunLabel::AnnotationTrial,
        });
    }
    // One index at a time: the trials build their own. (A partial move would keep it until the
    // end of the function.)
    let Indexed {
        project,
        index,
        selection,
        ..
    } = discovery;
    drop(index);
    // The annotation trial of the slot offers: one analysis with their edits, when any.
    if !slot_edits.is_empty() {
        runs.push(Run {
            label: RunLabel::SlotTrial,
        });
    }
    let project = any_slots::trial(project, selection, &mut discovered.unresolved, slot_edits)?;
    let left_out_files = (!left_out.truncated).then_some(&left_out_files[..]);
    let mut roots = blind_spots::source_roots(
        &project,
        decls.decls(),
        left_out_files,
        baseline.as_ref(),
        shown,
    );
    if !roots.candidates.is_empty() {
        runs.push(Run {
            label: RunLabel::SourceRoots,
        });
    }
    let tried = discovered.to_try(&roots);
    let (project, trial) = if tried.is_empty() {
        (project, blind_spots::Trial::default())
    } else {
        phase("Trying what heki could not see");
        runs.push(Run {
            label: RunLabel::HypotheticalCatalog,
        });
        blind_spots::hypothetical_catalog(project, tried, &decls)?
    };
    let src = roots.src.clone();
    let renamed = std::mem::take(&mut roots.renamed);
    let blind_spots = discovered.finish(&trial, roots, &project.files);
    let user = project.env.cfg.clone();
    // A source root the block sets renames modules and resolves imports the discovery run did
    // not: the contracts are drawn, tried, and verified with it, so that the block names them as
    // `heki check` will once it is set.
    let (mut project, generated, decls_before, decls, reaching_renamed) = match &src {
        Some(roots) => {
            phase("Searching contract candidates under the source roots");
            runs.push(Run {
                label: RunLabel::SourceRootDiscovery,
            });
            let (project, generated, decls_after, reaching) =
                under_source_roots(project.with_src(roots.clone()), &current, &callees_before)?;
            (project, generated, Some(decls), decls_after, reaching)
        }
        None => (project, generated, None, decls, Vec::new()),
    };
    // The configuration as the trials and the verification run apply it, `src` included.
    let tried = project.env.cfg.clone();
    let section = if generated.is_empty() {
        contracts::Section::untried(generated)
    } else {
        phase("Checking contract candidates");
        let trial = contracts::trial_config(&tried, &generated);
        let rules_run = contracts::trial_rules(&generated);
        let mut generated = generated;
        let read = |index: &ProjectIndex, kb: &EffectiveEcosystemKb| {
            generated.read_members(index, kb);
        };
        let (analyzed, kept, suppressed, unused_errors) =
            analyze_reading_unused(project, trial, &rules_run, &decls, read)?;
        project = analyzed;
        runs.push(Run {
            label: RunLabel::ContractTrial,
        });
        contracts::judge(
            generated,
            &tried,
            (&kept, &suppressed),
            &unused_errors,
            (&left_out, project.errors.len()),
            shown,
            all,
        )
    };
    // The pattern trial: each class pattern of the blocks shown, declared alone in place of the
    // class's targets.
    let mut section = section;
    if let Some(trial) = section.pattern_config(&tried) {
        phase("Checking class patterns");
        let rules_run = section.pattern_rules();
        let (analyzed, kept, suppressed) = analyze(project, trial, &rules_run, &decls)?;
        project = analyzed;
        runs.push(Run {
            label: RunLabel::PatternTrial,
        });
        section.judge_patterns(&tried, (&kept, &suppressed), shown);
    }
    // The verification run: `heki check` with the block's rules and contracts applied, which
    // gives the counts the block promises. One run suffices: discovery ran every rule, so it has
    // every fact this run has, and the contracts come from its census, so a kept contract never
    // reports under its rule here. Its targets in one table may report an access on an object of
    // unknown class their trials left to the callers: that block becomes medium. With `src` in
    // the block, it runs with it, and counts the reports through the imports the new source
    // roots resolve.
    // The verification run reads no table's mark.
    let verification = additions(&rules, &section, &current, &|_| false);
    let verified = verification != block::Additions::default();
    if verified {
        phase("Checking the proposed keys");
        let mut applied = tried.clone();
        (applied.lint.extend_select).extend(verification.extend_select.iter().cloned());
        section.declare_in(&mut applied);
        let mut rules_run: Vec<&str> = verification
            .extend_select
            .iter()
            .map(String::as_str)
            .collect();
        for rule in section.rules() {
            rules_run.push(rule);
        }
        let (analyzed, kept, _, unused_errors) =
            analyze_reading_unused(project, applied, &rules_run, &decls, |_, _| ())?;
        project = analyzed;
        section.judge_verified(&tried, &kept, &unused_errors, shown);
        rules::recount(
            &mut rules,
            &rules::Inputs {
                current: &current,
                baseline: baseline.as_ref(),
                files: &project.files,
                discovery: &kept,
                snapshot_state,
            },
        );
    }
    if verified {
        runs.push(Run {
            label: RunLabel::Verification,
        });
    }
    let needs_src = |cfg: &HekiConfig| {
        renamed.changes_names_of(
            cfg,
            decls_before.as_ref().unwrap_or(&decls).decls(),
            decls.decls(),
        ) || (!reaching_renamed.is_empty()
            && !cfg.effect_boundaries.is_empty()
            && crate::contracts::boundary_reaches(cfg, decls.decls(), &reaching_renamed))
    };
    let additions = block::Additions {
        src,
        ..additions(&rules, &section, &current, &needs_src)
    };
    let block = block::render(&additions, &user, layout);
    let mut notes = Vec::new();
    notes.extend(left_out_note(&left_out));
    notes.extend(exit_notes(&reports_now, fail_on));
    notes.extend(blind_spots::notes(&blind_spots, &trial));
    notes.extend(section.notes());
    if section.has_candidates() {
        notes.push(candidates_note());
    }
    let mut report = RecommendReport {
        schema: SCHEMA_URL.to_owned(),
        kind: ReportKind::HekiRecommend,
        version: RECOMMEND_VERSION,
        heki: env!("CARGO_PKG_VERSION").to_owned(),
        root,
        table_prefix: layout.table_prefix().unwrap_or_default().to_owned(),
        config_file,
        analyzed: Analyzed {
            files,
            functions,
            errors,
            paths: paths.iter().map(|p| shown(p)).collect(),
            check_paths: analyzed_paths.iter().map(|p| shown(p)).collect(),
            check_options,
            left_out,
        },
        runs,
        reports_now,
        open_premises,
        blind_spots,
        rules,
        contracts: section.advice(),
        contracts_not_shown: section.not_shown,
        contract_blockers: section.blockers,
        suggestions: suggestions.section(listing),
        rejected_contracts: section.rejected,
        contracts_not_tried: section.not_tried,
        unmatched_entries,
        notes,
        config: block.config.clone(),
        config_toml: block.toml.clone(),
        content: String::new(),
    };
    let text = TextOptions {
        all,
        listing,
        focus,
        snapshot_saved: snapshot_available,
    };
    report.content = render_text(&report, text, &Stylesheet::plain());
    let edited = if diff {
        types::edited_files(&suggestions.groups, &project.files, shown)
    } else {
        Vec::new()
    };
    Ok(Advice {
        report,
        edited,
        block,
        text,
    })
}

/// The selection of the discovery run: every rule by its code ([`selection_of`]). `MUT103`
/// and `IMP107` run only when the current selection runs them: they compare with a snapshot the
/// user saves.
fn discovery_selection(
    lint: &LintConfig,
    current: &RuleSelection,
) -> Result<RuleSelection, SelectionError> {
    let every_rule = CORE_RULES
        .iter()
        .filter(|r| !crate::SNAPSHOT_RULES.contains(&r.code) || current.is_enabled(r.code))
        .map(|r| r.code.to_owned())
        .collect();
    selection_of(lint, every_rule)
}

/// The selection of the rules `codes` by their codes, so that no heuristic report of theirs is
/// withheld, with the configuration's `per-file-ignores`.
fn selection_of(lint: &LintConfig, codes: Vec<String>) -> Result<RuleSelection, SelectionError> {
    let lint = LintConfig {
        select: Some(Vec::new()),
        extend_select: Vec::new(),
        ignore: Vec::new(),
        ..lint.clone()
    };
    let selectors = Selectors {
        select: codes,
        extend_select: Vec::new(),
        ignore: Vec::new(),
        heuristic: Some(true),
    };
    RuleSelection::resolve(&lint, &selectors)
}

/// `project` analyzed as `heki check` would with the configuration `cfg` in place of its own
/// ([`Project::set_config`]: the contracts, the rules, and the catalog may differ), running the
/// rules `codes` with the configuration's `per-file-ignores`: the project with its configuration
/// back, and the reports inline suppressions keep and drop. `declarations` are the project's
/// ([`Project::declarations`]): the analysis is summarized against them when `cfg` keeps the
/// catalog they were made under.
fn analyze(
    project: Project,
    cfg: HekiConfig,
    codes: &[&str],
    declarations: &ProjectDeclarations,
) -> Result<(Project, Vec<Diagnostic>, Vec<Diagnostic>), RecommendError> {
    analyze_reading(project, cfg, codes, declarations, |_, _| ())
}

/// [`analyze`], with `read` given the index of the run before it is dropped.
fn analyze_reading(
    project: Project,
    cfg: HekiConfig,
    codes: &[&str],
    declarations: &ProjectDeclarations,
    read: impl FnOnce(&ProjectIndex, &EffectiveEcosystemKb),
) -> Result<(Project, Vec<Diagnostic>, Vec<Diagnostic>), RecommendError> {
    let (project, kept, suppressed, _) =
        analyze_reading_unused(project, cfg, codes, declarations, read)?;
    Ok((project, kept, suppressed))
}

/// [`analyze_reading`], also returning the `(contract_kind, contract_index)` pairs that triggered
/// `unused-allowances = "error"` during the run.
#[allow(clippy::type_complexity)]
fn analyze_reading_unused(
    mut project: Project,
    cfg: HekiConfig,
    codes: &[&str],
    declarations: &ProjectDeclarations,
    read: impl FnOnce(&ProjectIndex, &EffectiveEcosystemKb),
) -> Result<
    (
        Project,
        Vec<Diagnostic>,
        Vec<Diagnostic>,
        rustc_hash::FxHashSet<(&'static str, usize)>,
    ),
    RecommendError,
> {
    let own = project.set_config(cfg)?;
    let codes = codes.iter().map(|c| (*c).to_owned()).collect();
    let selection = selection_of(&project.env.cfg.lint, codes)?;
    let indexed = Indexed::build_declared(project, selection, None, Facts::Check, declarations)?;
    let (kept, suppressed) = indexed.diagnose_with_suppressed()?;
    let mut unused_errors = indexed
        .allowance_uses
        .as_ref()
        .map(|u| u.unused_error_contracts(&indexed.project.env.cfg))
        .unwrap_or_default();
    let unmatched_mode = indexed.project.env.cfg.lint.unmatched_contract_entries;
    if !matches!(
        unmatched_mode,
        Some(heki_env::UnmatchedEntries::Ignore | heki_env::UnmatchedEntries::Warning)
    ) && let Ok(unmatched) = crate::unmatched_entries(
        &indexed.project.env,
        &indexed.index,
        &indexed.decls,
        &indexed.selection,
    ) {
        let cfg_ref = &indexed.project.env.cfg;
        for u in unmatched {
            let fails = match unmatched_mode {
                Some(heki_env::UnmatchedEntries::Error) => true,
                None => {
                    u.fails_by_default()
                        && matches!(u.kind.as_str(), "import-boundaries" | "effect-boundaries")
                }
                Some(heki_env::UnmatchedEntries::Warning | heki_env::UnmatchedEntries::Ignore) => {
                    false
                }
            };
            if !fails {
                continue;
            }
            for name in &u.contracts {
                if let Some(key) = unmatched_contract_key(cfg_ref, &u.kind, name) {
                    unused_errors.insert(key);
                }
            }
        }
    }
    let Indexed {
        mut project, index, ..
    } = indexed;
    read(&index, &project.env.kb);
    drop(index);
    project.set_config(own)?;
    Ok((project, kept, suppressed, unused_errors))
}

/// Look up the `(contract_kind, contract_index)` pair for an unmatched contract entry.
fn unmatched_contract_key(
    cfg: &heki_env::HekiConfig,
    kind: &str,
    name: &str,
) -> Option<(&'static str, usize)> {
    let tables: [(&'static str, Vec<&str>); 5] = [
        (
            "write-owners",
            cfg.write_owners.iter().map(|c| c.name.as_str()).collect(),
        ),
        (
            "read-owners",
            cfg.read_owners.iter().map(|c| c.name.as_str()).collect(),
        ),
        (
            "call-owners",
            cfg.call_owners.iter().map(|c| c.name.as_str()).collect(),
        ),
        (
            "effect-boundaries",
            cfg.effect_boundaries
                .iter()
                .map(|c| c.name.as_str())
                .collect(),
        ),
        (
            "import-boundaries",
            cfg.import_boundaries
                .iter()
                .map(|c| c.name.as_str())
                .collect(),
        ),
    ];
    tables.into_iter().find_map(|(k, names)| {
        (k == kind)
            .then(|| names.iter().position(|&n| n == name).map(|i| (k, i)))
            .flatten()
    })
}

/// The contract candidates of the project a discovery run analyzed: what the census of its
/// index finds that the configuration does not declare.
fn candidates(
    discovery: &Indexed,
    current: &RuleSelection,
) -> Result<contracts::Generated, RecommendError> {
    let env = &discovery.project.env;
    let index = &discovery.index;
    let cx = crate::CheckContext::of_declarations(
        &env.cfg,
        &env.kb,
        &env.soundness_kb,
        index,
        &discovery.decls,
        current,
    );
    let declared = crate::contracts::Declared::of(&cx)?;
    // Test code as `relax-async-in-tests` finds it: the test files.
    let tests: FxHashSet<&Path> = (discovery.project.files.iter())
        .filter(|f| heki_effect::code_kind::is_test_module(&f.rel, &env.cfg.test_files))
        .map(|f| f.path.as_path())
        .collect();
    let apart: FxHashSet<&Path> = (discovery.project.files.iter())
        .filter(|f| {
            tests.contains(f.path.as_path())
                || blind_spots::Code::of(&f.rel, &env.cfg.test_files) != blind_spots::Code::Own
        })
        .map(|f| f.path.as_path())
        .collect();
    Ok(contracts::generate(
        &cx,
        &declared,
        (&tests, &apart, &env.root),
    ))
}

/// The discovery run of `project` named under the source roots the block sets
/// ([`Project::with_src`]): the project, its contract candidates, its declarations (which the
/// later runs are summarized against), and callers outside renamed modules whose resolved callees
/// changed under those source roots.
type UnderSourceRoots = (
    Project,
    contracts::Generated,
    ProjectDeclarations,
    Vec<heki_effect::FuncKey>,
);

/// [`UnderSourceRoots`] of `project`, every rule selected as for the discovery run, so that the
/// census and callee fingerprint comparison use the same `Facts::Recommend` settings.
fn under_source_roots(
    project: Project,
    current: &RuleSelection,
    callees_before: &rustc_hash::FxHashMap<(std::path::PathBuf, String), u64>,
) -> Result<UnderSourceRoots, RecommendError> {
    let decls = project.declarations();
    let selection = discovery_selection(&project.env.cfg.lint, current)?;
    let discovery = Indexed::build_declared(project, selection, None, Facts::Recommend, &decls)?;
    let generated = candidates(&discovery, current)?;
    let reaching_renamed = discovery.index.callers_with_changed_callees(callees_before);
    let Indexed { project, index, .. } = discovery;
    drop(index);
    Ok((project, generated, decls, reaching_renamed))
}

/// Declarations of `project` (plus `left_out` files, if any) under `layout`, reusing already
/// parsed project files whose module identity is unchanged.
fn declarations_with_layout(
    project: &Project,
    left_out: &[blind_spots::LeftOutFile],
    layout: &heki_effect::ModuleLayout,
) -> ProjectDeclarations {
    let env = &project.env;
    let reparsed_project: Vec<ParsedFile> = crate::par::each(
        project
            .files
            .iter()
            .filter(|f| {
                let (name, is_pkg) = crate::project::module_of(&f.rel, &f.path, layout);
                name != f.module_name
                    || is_pkg != f.is_package
                    || layout.root_package.is_some() != f.root_package.is_some()
            })
            .collect::<Vec<_>>(),
        |f| {
            crate::project::ProjectFile::new(
                &f.path,
                f.rel.clone(),
                f.source.clone(),
                layout,
                &env.cfg.test_files,
            )
            .parse(env.runtime)
        },
    )
    .into_iter()
    .filter_map(Result::ok)
    .collect();
    let reparsed_left_out: Vec<ParsedFile> = crate::par::each(
        left_out
            .iter()
            .filter_map(|file| file.read.as_ref())
            .collect::<Vec<_>>(),
        |facts| {
            crate::project::ProjectFile::new(
                &facts.path,
                facts.rel.clone(),
                facts.source.clone(),
                layout,
                &env.cfg.test_files,
            )
            .parse(env.runtime)
        },
    )
    .into_iter()
    .filter_map(Result::ok)
    .collect();
    let changed_paths: FxHashSet<&Path> =
        reparsed_project.iter().map(|f| f.path.as_path()).collect();
    let mut inputs: Vec<heki_effect::ModuleInput<'_>> = project
        .files
        .iter()
        .filter(|f| !changed_paths.contains(f.path.as_path()))
        .map(ParsedFile::input)
        .collect();
    inputs.extend(reparsed_project.iter().map(ParsedFile::input));
    inputs.extend(reparsed_left_out.iter().map(ParsedFile::input));
    let unread: Vec<_> = (project.errors.iter())
        .map(|e| crate::project::unread_module(&e.path, &env.root, layout))
        .collect();
    heki_effect::project_declarations(&inputs, &unread, &env.kb)
        .with_data_directories(project.data_directories.clone())
}

fn contract_change_text(
    configured: &[crate::contracts::ConfiguredName<'_>],
    rows: &[(&str, &str, &[&str])],
    decls: &heki_effect::ProjectDecls,
    trial: Option<(
        &Project,
        &[blind_spots::LeftOutFile],
        &heki_effect::ModuleLayout,
    )>,
) -> Option<String> {
    let read = |p: &crate::DottedPattern, fqn: &str, q: &str| {
        (p.matches_def(fqn, q), p.names_within(fqn, q))
    };
    let (decls_now, decls_then) = match trial {
        Some((project, left_out, layout)) => (
            (!left_out.is_empty())
                .then(|| declarations_with_layout(project, left_out, &project.env.layout)),
            Some(declarations_with_layout(project, left_out, layout)),
        ),
        None => (None, None),
    };
    let now = decls_now.as_ref().map_or(decls, |d| &**d.decls());
    let then = decls_then.as_ref().map(|d| &**d.decls());
    crate::contracts::first_name_change(configured, rows, (now, then), false, read)
        .map(|change| change.describe())
}

fn file_definitions(f: &ParsedFile) -> impl Iterator<Item = &str> {
    f.ir.functions.iter().map(|g| g.qualname.as_str())
}

/// What the block adds: the rules section 2 enables, the contracts section 3 keeps, each marked
/// when `needs_src` says it needs the source roots the block sets, and the contract rules those
/// need that the current selection does not run.
fn additions(
    rules: &[rules::RuleAdvice],
    section: &contracts::Section,
    current: &RuleSelection,
    needs_src: &dyn Fn(&HekiConfig) -> bool,
) -> block::Additions {
    let (on_now, off): (Vec<&rules::RuleAdvice>, Vec<&rules::RuleAdvice>) = rules
        .iter()
        .filter(|r| r.in_block)
        .partition(|r| r.enabled_now);
    let mut extend_select: Vec<String> = off
        .into_iter()
        .map(|r| r.code.clone())
        .chain(section.rules_to_select(current))
        .collect();
    extend_select.sort();
    extend_select.dedup();
    let mut heuristic_of: Vec<String> = on_now.into_iter().map(|r| r.code.clone()).collect();
    heuristic_of.sort();
    heuristic_of.dedup();
    block::Additions {
        extend_select,
        heuristic_of,
        contracts: section.proposed(needs_src),
        ..block::Additions::default()
    }
}

/// The discovery run's reports that `current` shows, counted as `heki check` prints them, and
/// judged at `fail_on`.
fn reports_now(
    current: &RuleSelection,
    baseline: Option<&RatchetBaseline>,
    files: &[ParsedFile],
    diags: &[Diagnostic],
    (fail_on, shown_path): (Severity, &dyn Fn(&Path) -> String),
) -> ReportsNow {
    let mut now: Vec<Diagnostic> = diags
        .iter()
        .filter(|d| {
            current.is_enabled(&d.rule_code)
                || (d.rule_code == crate::project::INLINE_SUPPRESSION
                    && current.inline_policy().denies_any())
        })
        .cloned()
        .collect();
    let withheld_heuristic = current.withhold_heuristic(&mut now).shown();
    let failing = |judged: &[Diagnostic]| judged.iter().filter(|d| d.fails_run(fail_on)).count();
    // With a baseline, `heki check` judges the regressions only.
    let split = baseline.map(|baseline| {
        let regressed = regressed(baseline, &now, files);
        let (regressions, allowed): (Vec<_>, Vec<_>) = now
            .iter()
            .cloned()
            .zip(regressed)
            .partition(|(_, regressed)| *regressed);
        let printed = |split: Vec<(Diagnostic, bool)>| printed(split.into_iter().map(|(d, _)| d));
        let regressions = printed(regressions);
        let split = BaselineSplit {
            allowed: printed(allowed).len(),
            regressions: regressions.len(),
        };
        let easiest = ExactReport::easiest(&regressions, shown_path);
        (split, failing(&regressions), easiest)
    });
    let shown = printed(now);
    let (baseline, failing, easiest_exact) = match split {
        Some((split, failing, easiest)) => (Some(split), failing, easiest),
        None => (
            None,
            failing(&shown),
            ExactReport::easiest(&shown, shown_path),
        ),
    };
    let exact = shown
        .iter()
        .filter(|d| d.certainty == Certainty::Exact)
        .count();
    ReportsNow {
        shown: shown.len(),
        exact,
        heuristic: shown.len() - exact,
        withheld_heuristic,
        heuristic_rules_off: 0,
        baseline,
        failing,
        easiest_exact,
    }
}

/// The `--snapshot` path from `check_options`, stepping over other value-taking options so a
/// filename equal to `--snapshot` (e.g. `--config --snapshot`) is not read as the flag.
fn snapshot_option(check_options: &[String]) -> Option<&str> {
    let mut iter = check_options.iter();
    while let Some(word) = iter.next() {
        match word.as_str() {
            "--snapshot" => return iter.next().map(String::as_str),
            "--select" | "--extend-select" | "--ignore" | "--config" | "--baseline"
            | "--target-version" => {
                let _ = iter.next();
            }
            _ => {}
        }
    }
    None
}

/// What makes `heki check` fail on the reports it judges now, and the keys that change it: a
/// Ratchet baseline for the reports that fail it, `fail-on = "warning"` for those that do not.
fn exit_notes(now: &ReportsNow, fail_on: Severity) -> Vec<String> {
    let (judged, which) = judged(now);
    let mut notes = Vec::new();
    if now.failing > 0 && now.baseline.is_none() {
        notes.push(format!(
            "heki check fails on {} {which} (exit code 1): a Ratchet baseline records them, so \
             that it fails only on new ones (`heki check --baseline heki-baseline.toml \
             --update-baseline`, then `baseline = \"heki-baseline.toml\"` in the configuration).",
            now.failing
        ));
    }
    if says_fail_on(now, fail_on) {
        notes.push(not_failing_note(judged - now.failing, which));
    }
    notes
}

/// How many reports `heki check` judges now, and what they are called: the regressions with a
/// baseline, the reports shown without one.
fn judged(now: &ReportsNow) -> (usize, &'static str) {
    match &now.baseline {
        Some(split) => (split.regressions, "regression(s)"),
        None => (now.shown, "report(s) shown now"),
    }
}

/// Whether [`exit_notes`] says that `fail-on = "warning"` makes the reports that do not fail the
/// run fail it.
fn says_fail_on(now: &ReportsNow, fail_on: Severity) -> bool {
    fail_on == Severity::Error && judged(now).0 > now.failing
}

/// What the contract candidates are, and how to adopt them.
fn candidates_note() -> String {
    "the contract candidates are invariants the code keeps today, not architectural intent: \
     adopt only the boundaries you intend to keep. Each table sets a `message` that says what it \
     keeps and how to fix a crossing, which you may reword, and its reports fail `heki check`. \
     Consider a CODEOWNERS-protected heki.toml, and put the legacy violations of \
     a stricter wall in a Ratchet baseline, not in an allowed list."
        .to_owned()
}

/// `word` as one word of a POSIX shell command: quoted unless it holds only characters no shell
/// reads specially.
fn command_word(word: &str) -> std::borrow::Cow<'_, str> {
    let plain = |c: char| c.is_ascii_alphanumeric() || "/._-+:@%=,".contains(c);
    if !word.is_empty() && word.chars().all(plain) {
        word.into()
    } else {
        format!("'{}'", word.replace('\'', "'\\''")).into()
    }
}

/// `diags` as `heki check` prints them: reports sharing a root cause folded into one.
fn printed(diags: impl IntoIterator<Item = Diagnostic>) -> Vec<Diagnostic> {
    let mut diags: Vec<Diagnostic> = diags.into_iter().collect();
    fold_root_causes(&mut diags);
    diags
}

/// The Python files that discovery from the project root finds (with the same ignore files and
/// `exclude`) and the paths analyzed leave out, as the output writes them, then as paths. Paths
/// that hold the root leave nothing out.
fn left_out<T, C>(
    project: &Project<T, C>,
    shown: &dyn Fn(&Path) -> String,
) -> Result<(LeftOut, Vec<blind_spots::LeftOutFile>), ProjectError> {
    let (found, complete) = paths_leave_out(project, MAX_LISTED, MAX_CENSUS_ENTRIES)?;
    let left_out = LeftOut {
        python_files: found.len(),
        files: found.iter().map(|p| shown(p)).collect(),
        truncated: !complete,
    };
    let files = if complete {
        (found.into_iter())
            .map(|path| blind_spots::LeftOutFile::read(project, path))
            .collect()
    } else {
        Vec::new()
    };
    Ok((left_out, files))
}

/// The note on the Python files below the root the paths leave out, when there are any.
fn left_out_note(left_out: &LeftOut) -> Option<String> {
    if left_out.python_files == 0 && !left_out.truncated {
        return None;
    }
    if left_out.python_files == 0 {
        return Some(format!(
            "the count of the Python files below the project root stopped before the end (after \
             the first {MAX_CENSUS_ENTRIES} entries, or at an entry it could not read): heki \
             takes the analyzed files as the whole project, so what it says about callers, \
             readers, and writers holds for those files only."
        ));
    }
    let mut examples = left_out.files[..left_out.files.len().min(MAX_EXAMPLES)].join(", ");
    if left_out.python_files > MAX_EXAMPLES || left_out.truncated {
        examples.push_str(", ...");
    }
    let at_least = if left_out.truncated { "at least " } else { "" };
    Some(format!(
        "{at_least}{} Python file(s) below the project root were not analyzed ({examples}): heki \
         takes the analyzed files as the whole project, so what it says about callers, readers, \
         and writers holds for those files only.",
        left_out.python_files
    ))
}

/// What the text shows beyond the JSON object.
#[derive(Debug, Clone, Copy)]
pub struct TextOptions {
    /// `--all`: every rule without reports by name.
    pub all: bool,
    /// The suggestion groups shown, as the object holds them.
    pub listing: types::Listing,
    /// The section printed alone, without the others.
    pub focus: Option<Focus>,
    /// Whether the project root holds a saved summary snapshot, which `MUT103` compares with.
    pub snapshot_saved: bool,
}

/// `heki <subcommand>` with the paths and options that analyze and select as the run did.
pub fn analysis_command(analyzed: &Analyzed, subcommand: &str) -> String {
    rules::analysis_command(analyzed, subcommand)
}

/// The report as the text output prints it.
pub fn render_text(report: &RecommendReport, text: TextOptions, styles: &Stylesheet) -> String {
    let mut out = String::new();
    let analyzed = &report.analyzed;
    let _ = writeln!(
        out,
        "{} on {}: {} file(s), {} function(s)",
        styles.heading("heki recommend (experimental)"),
        styles.path_text(&report.root),
        analyzed.files,
        analyzed.functions
    );
    if text.focus == Some(Focus::Types) {
        types::render(
            &mut out,
            &report.suggestions,
            text.listing,
            analyzed,
            styles,
        );
        // What the analysis takes as the whole project bounds every claim about callers.
        if let Some(note) = left_out_note(&analyzed.left_out) {
            let _ = write!(out, "\n{}\n  - {note}\n", styles.heading("Notes"));
        }
        return out;
    }
    out.push('\n');
    let takeaways = takeaways::lines(report, styles);
    for (n, line) in takeaways.iter().enumerate() {
        let _ = writeln!(out, "{} {line}", styles.number(format_args!("{}.", n + 1)));
    }
    if !takeaways.is_empty() {
        out.push('\n');
    }
    let now = &report.reports_now;
    let _ = writeln!(
        out,
        "{}  {} shown ({} exact, {} heuristic), {} heuristic withheld",
        styles.heading("Reports now"),
        now.shown,
        now.exact,
        now.heuristic,
        now.withheld_heuristic
    );
    if let Some(split) = &now.baseline {
        let _ = writeln!(
            out,
            "  with the baseline: {} allowed, {} regression(s)",
            split.allowed, split.regressions
        );
    }
    types::render(
        &mut out,
        &report.suggestions,
        text.listing,
        analyzed,
        styles,
    );
    rules::render(
        &mut out,
        &report.rules,
        now.baseline.is_some(),
        &report.analyzed,
        text,
        styles,
    );
    contracts::render(
        &mut out,
        &report.contracts,
        (
            &report.rejected_contracts,
            &report.contracts_not_tried,
            &report.contracts_not_shown,
        ),
        &report.contract_blockers,
        styles,
    );
    if !report.unmatched_entries.is_empty() {
        let heading = styles.heading("Contract entries that match nothing");
        let _ = writeln!(out, "\n{heading}");
        for entry in &report.unmatched_entries {
            let _ = writeln!(out, "  - {}", entry.message());
        }
    }
    // The reports this section is about are those `heki check` does not show: what can be
    // adopted comes first.
    premises::render(
        &mut out,
        &report.open_premises,
        (
            text.all,
            &rules::analysis_command(&report.analyzed, "recommend"),
        ),
        styles,
    );
    // What heki cannot see comes after what it found in the code.
    blind_spots::render(&mut out, &report.blind_spots, styles);
    if !report.notes.is_empty() {
        let _ = writeln!(out, "\n{}", styles.heading("Notes"));
        for note in &report.notes {
            let _ = writeln!(out, "  - {note}");
        }
    }
    let file = report.config_file.as_deref().unwrap_or(NEW_CONFIG_FILE);
    if report.config_toml.is_empty() {
        let _ = writeln!(
            out,
            "\n{}",
            styles.heading(format!("{file}: nothing to add"))
        );
    } else {
        let heading = format!("{file}: keys to add or change");
        let _ = writeln!(out, "\n{}", styles.heading(heading));
        for line in report.config_toml.lines() {
            if line.is_empty() {
                out.push('\n');
            } else {
                let _ = writeln!(out, "  {line}");
            }
        }
    }
    out
}
