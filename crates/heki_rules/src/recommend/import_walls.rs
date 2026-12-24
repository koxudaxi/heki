//! The import walls the package structure shows ([`structure`]): at most one entry layer, one
//! boundary between file roles, one foundation, the private modules, and the test package, and
//! [`MAX_WALLS`] of them. The contracts of another tool join them. The contract trial declares all
//! as the block would. A wall no import crosses goes into the block; one a few imports cross is
//! shown beside it with those imports; one the trial reports more for or refuses
//! ([`ImportWalls::read_trial`]) is left out with the reason. A crossed wall around the private
//! modules or the tests is not shown: most of what crosses the first is a name the project uses as
//! a public one. A configuration that changes how every wall acts gets none ([`withheld`]).

mod structure;

use super::block::{ProposedContract, array, set_keys};
use super::commands::option_arg;
use super::other_tools::{self, Configured, NotConverted, OtherTool};
use super::source_roots::{Renamed, installed_name};
use super::{MAX_EXAMPLES, blind_spots::Code, contracts::unique_name};
use crate::RuleConfigError;
use crate::imp_rules::judged;
use crate::project::{Indexed, ParsedFile, rel_posix};
use crate::selection::RuleSelection;
use crate::unmatched::UnmatchedEntry;
use heki_diagnostics::{Diagnostic, Stylesheet};
use heki_effect::code_kind::is_tooling;
use heki_effect::imports::{ImportGraph, ModuleRef, Timing};
use heki_env::segments::with_names;
use heki_env::{Docs, HekiConfig, ImportBoundaryRule, ImportExclusion};
use heki_ir::walk::Answer;
use rustc_hash::{FxHashMap, FxHashSet};
use schemars::JsonSchema;
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::Path;
use structure::{MAX_CROSSINGS, Module, Shown, Structure};

/// The kind of the walls' contracts, and the rule reporting what crosses one.
pub const KIND: &str = "import-boundaries";
pub(super) const RULE: &str = "IMP201";

/// The most walls proposed, besides those the team declared in another tool and that hold: a
/// maintainer decides on each.
pub(super) const MAX_WALLS: usize = 3;

/// What a wall separates.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum WallForm {
    /// A package only the modules assembling the program import.
    Entry,
    /// A file role (`app.*.models`) that never imports the roles importing it.
    Role,
    /// A package much of the project uses, which imports at most two other places.
    Foundation,
    /// The private modules (`_name`), which only the package owning each imports.
    Private,
    /// The test package beside the program, which the program never imports.
    Tests,
    /// A contract the project declares in another tool (`other_tool`).
    #[default]
    Converted,
}

impl WallForm {
    /// Whether the wall is proposed only when nothing crosses it.
    fn only_uncrossed(self) -> bool {
        matches!(self, Self::Private | Self::Tests)
    }
}

/// The import walls the packages and file roles of the project show.
#[derive(Debug, Clone, Default, Serialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct ImportWalls {
    /// The name of the project, or of the package holding it.
    pub project: String,
    /// The modules looked at: no tests, samples, vendored code, or scripts beside the program.
    pub modules: usize,
    /// The contracts of another tool (`other_tool`), then at most one of each other form, and
    /// three in all when no more of those contracts hold.
    pub walls: Vec<ImportWall>,
    /// How many more the configuration declares already.
    pub declared: usize,
    /// What each wall rejected keeps, and why it was.
    pub rejected: Vec<String>,
    /// The tool the converted walls come from.
    #[serde(skip)]
    pub(super) other_tool: Option<OtherTool>,
}

#[derive(Debug, Default, Clone, Serialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct ImportWall {
    pub form: WallForm,
    /// The boundary, as the wall's `message` names it, or the name of a contract of another tool.
    pub keeps: String,
    /// The table, as the keys it sets.
    pub entry: serde_json::Map<String, serde_json::Value>,
    /// The table, as TOML for `config_file`.
    pub toml: String,
    /// The modules whose imports it judges.
    pub modules: usize,
    /// The imports going the way it allows; of a foundation, the modules using it; of the test
    /// package, its modules; 0 for a contract of another tool.
    pub evidence: usize,
    /// The imports crossing it now, those an inline suppression hides too. Without any,
    /// `config_toml` holds the table, and `heki init --contracts high` enables it unless
    /// `unconfirmed` is set.
    pub crossings: Vec<Crossing>,
    /// How many more imports cross a contract of another tool, of which `crossings` holds the
    /// first 3.
    #[serde(skip_serializing_if = "is_zero")]
    #[schemars(default)]
    pub more_crossings: usize,
    /// The directory without an `__init__.py` that one of its patterns starts with, when no
    /// import of the project writes that name: heki may give the modules another name than the
    /// code does, and then sees no absolute import that crosses the wall.
    pub unconfirmed: Option<String>,
    /// The source roots with that directory among them.
    #[serde(skip)]
    roots_with_it: Vec<String>,
    /// Whether it needs the source roots the block sets: it judges or forbids a module they name
    /// anew. Without them, its table judges the same imports.
    #[serde(skip)]
    pub needs_src: bool,
    /// How a change that crosses it keeps it instead.
    #[serde(skip)]
    instead: &'static str,
    /// The first `exclude` entry that accepts no import now, of a contract of another tool.
    #[serde(skip)]
    idle: Option<String>,
    /// The first import another tool accepts in it that has a side without a module.
    #[serde(skip)]
    unmatched: Option<String>,
    /// Why its table is not proposed whatever its reports.
    #[serde(skip)]
    refused: Option<String>,
    /// The places the reports of the trial name its table by: one for each value of a name in it,
    /// and one for the whole table.
    #[serde(skip)]
    contracts: BTreeSet<usize>,
    /// The module it does not allow that the code imports ([`judged`]).
    #[serde(skip)]
    leads_to: Option<String>,
    /// What a person who keeps the tables of another tool's contracts does, above the first.
    #[serde(skip)]
    upkeep: Option<&'static str>,
    #[serde(skip)]
    rule: ImportBoundaryRule,
}

fn is_zero(count: &usize) -> bool {
    *count == 0
}

/// An import crossing a wall.
#[derive(Debug, Clone, Serialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct Crossing {
    /// The importing file, as `heki check` writes it.
    pub path: String,
    /// The line of the import.
    pub line: u32,
    /// The module or the name it imports, or the first one of the contract that it leads to.
    pub imported: String,
    /// The place of the import that ends the chain there; absent when this import does, and when
    /// other contracts report it too.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub through: Option<String>,
    /// Whether the chain runs through the `__init__.py` of a package.
    #[serde(skip)]
    runs_a_package: bool,
}

impl Crossing {
    fn of(report: &Diagnostic, shown: &dyn Fn(&Path) -> String) -> Self {
        // A report of several contracts has the chain of one of them.
        let shared = report.contracts.len() > 1;
        let chain = if shared { &[] } else { &report.related[..] };
        Self {
            path: shown(&report.path),
            line: report.line,
            imported: report.target.to_string(),
            through: (chain.last()).map(|step| format!("{}:{}", shown(&step.path), step.line)),
            runs_a_package: chain.iter().any(|step| step.path.ends_with("__init__.py")),
        }
    }

    /// The import, and what it leads to, itself or through others.
    pub(super) fn leads(&self) -> String {
        let through = (self.through.as_ref()).map_or_else(String::new, |p| format!(" through {p}"));
        format!(
            "{}:{}, which leads to {}{through}",
            self.path, self.line, self.imported
        )
    }
}

/// The boundary of `shown`, and how a change crossing it keeps it instead.
fn described(shown: &Shown, root: &str) -> (String, &'static str) {
    let about = &shown.about;
    let besides: Vec<String> = shown.besides.iter().map(|b| format!("`{b}`")).collect();
    let others = besides
        .iter()
        .map(|b| format!(" and {b}"))
        .collect::<String>();
    let (within, project) = match root {
        "" => (String::new(), "the project".to_owned()),
        root => (format!("in `{root}`, "), format!("`{root}`")),
    };
    match shown.form {
        WallForm::Entry => (
            // The wall judges the modules of the root package: others may import the layer.
            format!(
                "{within}only itself{others} may import `{about}`, which builds on the rest of \
                 {project}"
            ),
            "move what both sides need into a module below them",
        ),
        WallForm::Role => (
            format!(
                "`{about}` never imports {}, which build on it",
                besides.join(" or ")
            ),
            "move the code that needs both to the importing side, or pass the value in",
        ),
        WallForm::Foundation => (
            format!("`{about}` imports only itself{others} from {project}, which builds on it"),
            "move the code that needs more into the modules using it",
        ),
        WallForm::Private => (
            "a private module (`_name`) is imported only inside its own package".to_owned(),
            "import the public name the package offers, or add one",
        ),
        // The structure shows no contract of another tool.
        WallForm::Tests | WallForm::Converted => (
            format!("{project} never imports `{about}`, its test code"),
            "move what both need out of the tests",
        ),
    }
}

/// Why the configuration `cfg` gets no wall: it hides what crosses any, or changes what each
/// judges. A wall is proposed only where it acts as its text says.
pub(super) fn withheld(cfg: &HekiConfig, current: &RuleSelection) -> Option<String> {
    if current.is_ignored(RULE) {
        Some(format!("the configuration ignores {RULE}"))
    } else if cfg.import_boundaries_defaults.is_some() {
        Some(format!("`{KIND}-defaults` changes what a contract judges"))
    } else {
        None
    }
}

/// Whether the contract `declared` reports all that `rule` would: it forbids the same modules or
/// more, accepts nothing more, and counts every import `rule` counts.
fn covers(declared: &ImportBoundaryRule, rule: &ImportBoundaryRule) -> bool {
    let allowed = |module: &String| rule.allow_imports.contains(module);
    let accepted = |entry: &ImportExclusion| match entry {
        ImportExclusion::Pair(pair) if allowed(&pair.imported) => true,
        entry => rule.exclude.contains(entry),
    };
    let reach = |rule: &ImportBoundaryRule| rule.reach.clone().filter(|r| r != "statement");
    let same = ImportBoundaryRule {
        name: rule.name.clone(),
        message: rule.message.clone(),
        rationale: rule.rationale.clone(),
        owner: rule.owner.clone(),
        test_message: rule.test_message.clone(),
        forbid_imports: rule.forbid_imports.clone(),
        allow_imports: rule.allow_imports.clone(),
        exclude: rule.exclude.clone(),
        reach: rule.reach.clone(),
        fail: declared.fail.filter(|fails| !fails),
        type_checking: rule.type_checking.clone(),
        unused_allowances: rule.unused_allowances,
        ..declared.clone()
    };
    same == *rule
        && (rule.forbid_imports.iter()).all(|module| declared.forbid_imports.contains(module))
        && declared.allow_imports.iter().all(allowed)
        && declared.exclude.iter().all(accepted)
        && (declared.reach.as_deref() == Some("all") || reach(declared) == reach(rule))
        && (rule.type_checking.is_none() || declared.type_checking == rule.type_checking)
}

/// Whether every entry of `rule` has one meaning, and a name in it not too many values: `heki
/// check` ends at the others, and the trial with it.
fn readable(rule: &ImportBoundaryRule, discovery: &Indexed) -> Result<(), String> {
    let alone = HekiConfig {
        import_boundaries: vec![rule.clone()],
        ..HekiConfig::default()
    };
    let alone = with_names(&alone, &discovery.project.module_names()).unwrap_or(alone);
    if let Some(fault) = alone.sources.names_fault() {
        return Err(fault.to_string());
    }
    let ambiguous = crate::unmatched::ambiguous_entry(&alone, &discovery.decls, None);
    ambiguous.map_err(|error| error.to_string())
}

impl ImportWalls {
    /// The walls the project `discovery` analyzed shows that its configuration does not declare.
    pub(super) fn of(discovery: &Indexed, configured_elsewhere: Option<&Configured>) -> Self {
        let env = &discovery.project.env;
        let graph = ImportGraph::build(discovery.index.files.values(), &discovery.decls);
        let files = discovery.project.files.iter();
        let files: FxHashMap<&Path, &ParsedFile> = files.map(|f| (f.path.as_path(), f)).collect();
        let (mut modules, mut tests) = (Vec::new(), Vec::new());
        for id in 0..graph.module_count() {
            let (name, path) = (graph.name(ModuleRef::Project(id)), graph.path(id));
            let rel = rel_posix(path, &env.root);
            let code = Code::of(&rel, &env.cfg.test_files);
            if !crate::names_module_literally(name) {
                continue;
            }
            match code {
                Code::Own if is_tooling(name, installed_name(env, &rel).as_deref()) => continue,
                Code::Own => {}
                Code::Test => {
                    tests.push(name.to_owned());
                    continue;
                }
                Code::Sample | Code::Vendored => continue,
            }
            let file = files.get(path);
            let functions = file.iter().flat_map(|f| &f.ir.functions);
            let functions = functions.filter(|f| !f.is_class_body && !f.qualname.ends_with('>'));
            let sites = graph.sites(id).into_iter().flatten();
            let runs = sites.filter(|(s, _)| s.timing != Answer::Known(Timing::TypeChecking));
            let imported = runs.filter_map(|(_, target)| target.certain()?.project());
            modules.push(Module {
                name: name.to_owned(),
                functions: functions.count(),
                imports: (imported.filter(|&to| to != id))
                    .map(|to| graph.name(ModuleRef::Project(to)).to_owned())
                    .collect(),
            });
        }
        let names = WrittenNames::of(&graph, discovery);
        let structure = Structure::of(&modules, &tests);
        let named = env.cfg.project_name.clone();
        let mut out = Self {
            project: named.unwrap_or_else(|| structure.root.clone()),
            modules: structure.modules.len(),
            ..Self::default()
        };
        let configured = &env.cfg.import_boundaries;
        let mut taken: FxHashSet<String> = configured.iter().map(|r| r.name.clone()).collect();
        if let Some(elsewhere) = configured_elsewhere {
            let converted = elsewhere.converted(&discovery.project);
            out.add_converted(converted, discovery, &mut taken);
        }
        for shown in structure.walls() {
            let (keeps, instead) = described(&shown, &structure.root);
            let mut rule = shown.rule;
            if configured.iter().any(|r| covers(r, &rule)) {
                out.declared += 1;
                continue;
            }
            let of = match shown.form {
                WallForm::Entry | WallForm::Private | WallForm::Tests => "of",
                WallForm::Role | WallForm::Foundation | WallForm::Converted => "in",
            };
            let name = format!("imports {of} {}", shown.about);
            rule.name = unique_name(&mut taken, &name, &name);
            let ask = "or ask a maintainer to change this contract";
            rule.message = Some(format!("{keeps}: {instead}, {ask}"));
            if let Err(why) = readable(&rule, discovery) {
                out.rejected.push(format!("{keeps}: {why}"));
                continue;
            }
            let unconfirmed = names.unconfirmed(shown.form, &rule);
            let mut roots_with_it = env.layout.source_roots.clone();
            roots_with_it.extend(unconfirmed.clone());
            out.walls.push(ImportWall {
                form: shown.form,
                keeps,
                entry: set_keys(&rule),
                modules: shown.modules,
                evidence: shown.evidence,
                unconfirmed,
                roots_with_it,
                instead,
                rule,
                ..ImportWall::default()
            });
        }
        out
    }

    /// The contracts `converted` from another tool that the configuration does not declare.
    fn add_converted(
        &mut self,
        (converted, mut tool): (Vec<other_tools::Table>, OtherTool),
        discovery: &Indexed,
        taken: &mut FxHashSet<String>,
    ) {
        for (mut rule, unmatched) in converted {
            let configured = &discovery.project.env.cfg.as_written().import_boundaries;
            if configured.iter().any(|r| covers(r, &rule)) {
                self.declared += 1;
                continue;
            }
            if let Err(why) = readable(&rule, discovery) {
                let name = rule.name;
                tool.not_converted.push(NotConverted { name, why });
                continue;
            }
            rule.name = unique_name(taken, &rule.name, &rule.name);
            self.walls.push(ImportWall {
                form: WallForm::Converted,
                keeps: format!("`{}` of {}", rule.name, tool.file),
                entry: set_keys(&rule),
                unmatched,
                rule,
                ..ImportWall::default()
            });
        }
        self.other_tool = Some(tool);
    }

    /// Take from `run`, the trial that declares the walls last, what its reports do not say: the
    /// walls with an entry `heki check` refuses (`refused`), those judging a file whose reports
    /// `per-file-ignores` hides, and what each judges. A contract of another tool that accepts an
    /// import no code has now would fail `heki check`, so it stops judging its ignored imports.
    pub(super) fn read_trial(
        &mut self,
        run: &Indexed,
        refused: &[UnmatchedEntry],
    ) -> Result<(), RuleConfigError> {
        let env = &run.project.env;
        let uses = run.allowance_uses.as_ref();
        let unused = uses.and_then(|uses| uses.found(&env.cfg).0);
        let unused = unused.unwrap_or_default();
        let first = env.cfg.as_written().import_boundaries.len() - self.walls.len();
        let judged = judged(run)?.into_iter().enumerate().skip(first);
        for (wall, (table, judged)) in self.walls.iter_mut().zip(judged) {
            let values = env.cfg.sources.made_of(KIND, table);
            wall.contracts = values.clone().collect();
            (wall.contracts).insert(env.cfg.sources.whole(KIND, values.start));
            let name = &wall.rule.name;
            let mut refused = refused.iter().filter(|entry| entry.kind == KIND);
            let refused = refused.find(|entry| entry.contracts.contains(name));
            let hidden =
                (judged.hidden).map(|rel| format!("`per-file-ignores` hides {RULE} in {rel}"));
            wall.refused = refused.map(UnmatchedEntry::message).or(hidden);
            wall.leads_to = judged.leads_to;
            if wall.form == WallForm::Converted {
                wall.modules = judged.modules;
            }
            let of_wall = format!("{KIND} {}", heki_env::contract_label(name));
            let idle = unused.iter().find(|unused| unused.contract == of_wall);
            wall.idle = idle.map(|unused| unused.entry.clone());
            if wall.idle.is_some() {
                wall.rule.unused_allowances = None;
                wall.entry = set_keys(&wall.rule);
            }
        }
        Ok(())
    }

    /// Declare the walls after the contracts of `cfg`.
    pub(super) fn declare_in(&self, cfg: &mut HekiConfig) {
        let rules = self.walls.iter().map(|wall| wall.rule.clone());
        cfg.import_boundaries.extend(rules);
    }

    /// Give each wall its crossings, what the trial with them declared reported (`kept`) and
    /// what inline suppressions hid of it (`suppressed`), and reject one the trial refused
    /// ([`Self::read_trial`]) or crossed in more than [`MAX_CROSSINGS`] files, by samples or by
    /// imports its structure leaves out. Of more than [`MAX_WALLS`], those that can be enabled
    /// stay first. A contract of another tool stays however many imports cross it, and one that holds
    /// replaces the walls it covers.
    pub(super) fn judge(
        &mut self,
        (kept, suppressed): (&[Diagnostic], &[Diagnostic]),
        shown: &dyn Fn(&Path) -> String,
    ) {
        let mut crossings = vec![Vec::new(); self.walls.len()];
        for d in (kept.iter().chain(suppressed)).filter(|d| d.rule_code == RULE) {
            let crossed = |p: &u32| {
                let mut walls = self.walls.iter();
                walls.position(|wall| wall.contracts.contains(&(*p as usize)))
            };
            for wall in d.contracts.iter().filter_map(crossed) {
                crossings[wall].push(Crossing::of(d, shown));
            }
        }
        for (mut wall, crossings) in std::mem::take(&mut self.walls).into_iter().zip(crossings) {
            wall.crossings = crossings;
            (wall.crossings).sort_by(|a, b| (&a.path, a.line).cmp(&(&b.path, b.line)));
            let unseen = (wall.leads_to.take()).filter(|_| wall.crossings.is_empty());
            let unseen = unseen.map(|module| {
                format!(
                    "an import of a package by the code inside it leads to `{module}`, and heki \
                     does not follow such an import"
                )
            });
            if let Some(why) = wall.refused.take().or(unseen) {
                match &mut self.other_tool {
                    Some(tool) if wall.form == WallForm::Converted => {
                        let name = wall.rule.name;
                        tool.not_converted.push(NotConverted { name, why });
                    }
                    _ => self.rejected.push(format!("{}: {why}", wall.keeps)),
                }
                continue;
            }
            if wall.form == WallForm::Converted {
                wall.count_crossings();
                self.walls.push(wall);
                continue;
            }
            if wall.form.only_uncrossed() && !wall.crossings.is_empty() {
                continue;
            }
            let files: BTreeSet<&str> = wall.crossings.iter().map(|c| c.path.as_str()).collect();
            if files.len() > MAX_CROSSINGS {
                let first = &wall.crossings[0];
                let at = format!("{RULE} reports {}:{}", first.path, first.line);
                self.rejected.push(format!("{}: {at}", wall.keeps));
            } else {
                self.walls.push(wall);
            }
        }
        let converted = |wall: &ImportWall| wall.form == WallForm::Converted;
        let (mut walls, mut shown): (Vec<_>, Vec<_>) = self.walls.drain(..).partition(converted);
        // The configuration keeps those that hold apart from the others.
        for ready in [true, false] {
            if let Some(first) = walls.iter_mut().find(|wall| wall.is_ready() == ready) {
                first.upkeep = self.other_tool.as_ref().and_then(|tool| tool.from.upkeep);
            }
        }
        let hold: Vec<_> = walls.iter().filter(|w| w.is_ready()).collect();
        shown.retain(|wall| !hold.iter().any(|held| covers(&held.rule, &wall.rule)));
        let places = MAX_WALLS.saturating_sub(hold.len());
        if shown.len() > places {
            shown.sort_by_key(|wall| !wall.is_ready());
            shown.truncate(places);
        }
        walls.append(&mut shown);
        self.walls = walls;
    }

    /// Without a wall, what was looked for.
    pub fn none_found(&self) -> Option<String> {
        if !self.walls.is_empty() || !self.rejected.is_empty() || self.declared > 0 {
            return None;
        }
        let project = Some(self.project.as_str()).filter(|p| !p.is_empty());
        Some(format!(
            "the imports of {} show no package that only the top of the project uses, none that \
             the rest builds on, no private modules that stay inside their packages, and no test \
             package the program leaves alone",
            project.unwrap_or("the project")
        ))
    }

    /// [`Self::none_found`], and where to declare a wall.
    pub fn none_and_docs(&self) -> Option<String> {
        let docs = Docs::DeclareWalls.url();
        (self.none_found()).map(|none| format!("{none}. Declare the walls you intend: {docs}"))
    }
}

/// The names the project's absolute imports write, against the names heki gives its modules.
struct WrittenNames {
    /// The top-level directories without an `__init__.py` that hold modules, by the name heki
    /// gives them: only an import that writes the name shows that the code does too.
    directories: BTreeMap<String, String>,
}

impl WrittenNames {
    fn of(graph: &ImportGraph<'_>, discovery: &Indexed) -> Self {
        let env = &discovery.project.env;
        let mut directories: BTreeMap<String, String> = BTreeMap::new();
        for id in 0..graph.module_count() {
            let name = graph.name(ModuleRef::Project(id));
            let Some((top, _)) = name.split_once('.') else {
                continue;
            };
            let is_package = (discovery.decls.module(top)).is_some_and(|top| top.is_package);
            if !is_package && !directories.contains_key(top) {
                let rel = rel_posix(graph.path(id), &env.root);
                let directory = match env.layout.source_root_of(Path::new(&rel)) {
                    Some(root) => format!("{root}/{top}"),
                    None => top.to_owned(),
                };
                directories.insert(top.to_owned(), directory);
            }
        }
        for file in &discovery.project.files {
            let imports = (file.semantic.imports.iter())
                .filter(|imp| imp.level == 0)
                .map(|imp| imp.module.as_deref().unwrap_or(&imp.imported_name));
            let stars = (file.semantic.star_imports.iter())
                .filter(|star| star.level == 0)
                .filter_map(|star| star.module.as_deref());
            for name in imports.chain(stars) {
                directories.remove(name.split('.').next().unwrap_or(name));
            }
        }
        Self { directories }
    }

    /// The directory a pattern of `rule` starts with that no import confirms. The test package of
    /// a wall around the tests is left aside: that no import names it is what the wall says.
    fn unconfirmed(&self, form: WallForm, rule: &ImportBoundaryRule) -> Option<String> {
        let imported = (rule.forbid_imports.iter()).filter(|_| form != WallForm::Tests);
        let mut patterns = rule.importers.iter().flatten().chain(imported);
        patterns.find_map(|pattern| {
            let top = pattern.split('.').next().unwrap_or(pattern);
            self.directories.get(top).cloned()
        })
    }
}

impl ImportWall {
    /// Whether it can be enabled as it is: no import crosses it, and an absolute import that did
    /// would be seen.
    pub fn is_ready(&self) -> bool {
        self.crossings.is_empty() && self.unconfirmed.is_none()
    }

    /// Why a wall that cannot be enabled as it is stays commented out, and what makes it one that
    /// can, as lines. None for the others.
    pub fn held_back(&self) -> Vec<String> {
        if !self.crossings.is_empty() {
            return self.keeping();
        }
        let Some(directory) = &self.unconfirmed else {
            return Vec::new();
        };
        let name = directory.rsplit('/').next().unwrap_or(directory);
        let src = array(&self.roots_with_it);
        vec![
            format!(
                "No import names these modules `{name}.*`, so heki may not see an absolute import \
                 that crosses this wall. If the"
            ),
            format!(
                "code runs from `{directory}/`, set `src = {src}`, name the modules that way, and \
                 remove the `#`."
            ),
        ]
    }

    /// Of a wall nothing crosses, why `heki init` does not enable it.
    pub(super) fn not_seen(&self) -> Option<String> {
        let directory = (self.unconfirmed.as_ref()).filter(|_| self.crossings.is_empty())?;
        Some(format!(
            "`heki init` does not enable it: no import writes the name of `{directory}/`, so heki \
             may not see an absolute import that crosses it"
        ))
    }

    /// The table of the wall, ready when no import crosses it, where the source roots the block
    /// sets name the files `renamed` anew. The contracts of another tool name modules in more keys,
    /// and their walks pass any file.
    pub(super) fn proposed(&mut self, renamed: &Renamed) -> ProposedContract {
        let rule = &self.rule;
        self.needs_src = match &rule.importers {
            Some(importers) if self.form != WallForm::Converted => {
                let mut names = importers.iter().chain(&rule.forbid_imports);
                names.any(|pattern| renamed.has_module_of(pattern))
            }
            _ => !renamed.files.is_empty(),
        };
        let mut table = ProposedContract::of(KIND, rule, self.is_ready(), self.needs_src);
        table.is_wall = true;
        table.above = self.upkeep;
        if let Some(entry) = &self.unmatched {
            let note = "names no module in the analyzed files, so it accepts no import";
            table = table.noting("name", &format!("`{entry}` {note}"));
        }
        match &self.idle {
            Some(entry) => table.noting(
                "exclude",
                &format!("{entry} accepts no import now, so `unused-allowances` is not set"),
            ),
            None => table,
        }
    }

    /// Whether it keeps the private modules (`<private>`).
    pub(super) fn is_about_private_modules(&self) -> bool {
        self.rule.forbid_imports.iter().any(|m| m == "<private>")
    }

    /// Keep the first imports of a contract of another tool, and count the others: one of the
    /// chains it follows starts at each, and may reach many of the modules it names.
    fn count_crossings(&mut self) {
        (self.crossings).dedup_by(|b, a| (&a.path, a.line) == (&b.path, b.line));
        self.more_crossings = self.crossings.len().saturating_sub(MAX_EXAMPLES);
        self.crossings.truncate(MAX_EXAMPLES);
        for crossing in &mut self.crossings {
            let first = crossing.imported.split('|').next().unwrap_or_default();
            crossing.imported = first.to_owned();
        }
    }

    /// For a wall imports cross, those imports and how to keep it, as lines.
    pub fn keeping(&self) -> Vec<String> {
        let count = self.crossings.len() + self.more_crossings;
        let mut lines = vec![format!("{}, but for {count} import(s):", self.keeps)];
        if self.form == WallForm::Converted {
            lines.extend(self.crossings.iter().map(|c| format!("  {}", c.leads())));
            if self.more_crossings > 0 {
                lines.push(format!("  and {} more", self.more_crossings));
            }
            if self.crossings.iter().any(|c| c.runs_a_package) {
                lines.push(other_tools::PACKAGES_RUN.to_owned());
            }
            lines.push(format!(
                "To keep it from now on, enable it and record these: `heki check \
                 --update-baseline {}`.",
                option_arg("--record-contract", &self.rule.name)
            ));
            lines.push(
                "Without a baseline, `heki check --baseline heki-baseline.toml --update-baseline` \
                 records a first one."
                    .to_owned(),
            );
            return lines;
        }
        let crossing = |c: &Crossing| format!("  {}:{} imports {}", c.path, c.line, c.imported);
        lines.extend(self.crossings.iter().map(crossing));
        lines.push(format!(
            "To keep it, {}; `heki recommend` then proposes its table with every key it needs.",
            self.instead
        ));
        lines
    }
}

/// The section as the text prints it.
pub(super) fn render(out: &mut String, walls: &ImportWalls, styles: &Stylesheet) {
    let heading = "Import walls (from the package structure)";
    let _ = writeln!(out, "\n{}", styles.heading(heading));
    if let Some(none) = walls.none_and_docs() {
        let _ = writeln!(out, "  None: {none}");
    }
    if let Some(tool) = &walls.other_tool {
        let _ = writeln!(out, "  {} contract(s) of {}", tool.contracts, tool.file);
    }
    if let Some(left) = walls.not_converted_line() {
        let _ = writeln!(out, "  {left}");
    }
    for wall in &walls.walls {
        let evidence = match wall.form {
            WallForm::Foundation => "module(s) use it",
            WallForm::Private => "import(s) stay inside their package",
            WallForm::Tests => "test module(s) are outside it",
            WallForm::Entry | WallForm::Role => "import(s) go the other way",
            WallForm::Converted => "",
        };
        let (keeps, modules, count) = (&wall.keeps, wall.modules, wall.evidence);
        let _ = write!(out, "  {keeps}\n    judges {modules} module(s)");
        let _ = match wall.form {
            WallForm::Converted => writeln!(out),
            _ => writeln!(out, "; {count} {evidence}"),
        };
        if !wall.crossings.is_empty() {
            for line in (wall.keeping())
                .iter()
                .skip(1)
                .map(String::as_str)
                .chain(wall.toml.lines())
            {
                let _ = writeln!(out, "    {line}");
            }
        } else if let Some(why) = wall.not_seen() {
            let _ = writeln!(out, "    {why}");
        }
    }
    for wall in &walls.rejected {
        let _ = writeln!(out, "  Rejected: {wall}");
    }
}
