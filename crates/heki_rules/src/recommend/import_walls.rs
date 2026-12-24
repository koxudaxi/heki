//! The import walls the package structure shows ([`structure`]): at most one entry layer, one
//! boundary between file roles, one foundation, the private modules, and the test package, and
//! [`MAX_WALLS`] of them. The contract trial declares them as the block would. A wall no import
//! crosses goes into the block; one a few imports cross is shown beside it with those imports; one
//! the trial reports more for, or with an entry the project reads two ways, is rejected. A crossed
//! wall around the private modules or the tests is not shown: most of what crosses the first is a
//! name the project uses as a public one. A configuration that changes how a wall acts gets none
//! ([`withheld`]).

mod structure;

use super::block::{ProposedContract, array, set_keys};
use super::source_roots::{Renamed, installed_name};
use super::{blind_spots::Code, contracts::unique_name};
use crate::project::{Indexed, ParsedFile, Project, rel_posix};
use crate::selection::RuleSelection;
use heki_diagnostics::{Diagnostic, Stylesheet};
use heki_effect::code_kind::is_tooling;
use heki_effect::imports::{ImportGraph, ModuleRef, Timing};
use heki_env::{Docs, HekiConfig, ImportBoundaryRule};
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

/// The most walls proposed: a maintainer decides on each.
pub(super) const MAX_WALLS: usize = 3;

/// What a wall separates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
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
    /// At most one of each form, and three in all.
    pub walls: Vec<ImportWall>,
    /// How many more the configuration declares already.
    pub declared: usize,
    /// What each wall rejected keeps, and why it was.
    pub rejected: Vec<String>,
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct ImportWall {
    pub form: WallForm,
    /// The boundary, as the wall's `message` names it.
    pub keeps: String,
    /// The table, as the keys it sets.
    pub entry: serde_json::Map<String, serde_json::Value>,
    /// The table, as TOML for `config_file`.
    pub toml: String,
    /// The modules whose imports it judges.
    pub modules: usize,
    /// The imports going the way it allows; of a foundation, the modules using it; of the test
    /// package, its modules.
    pub evidence: usize,
    /// The imports crossing it now, those an inline suppression hides too. Without any,
    /// `config_toml` holds the table, and `heki init --contracts high` enables it unless
    /// `unconfirmed` is set.
    pub crossings: Vec<Crossing>,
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
    #[serde(skip)]
    rule: ImportBoundaryRule,
}

/// An import crossing a wall.
#[derive(Debug, Clone, Serialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct Crossing {
    /// The importing file, as `heki check` writes it.
    pub path: String,
    /// The line of the import.
    pub line: u32,
    /// The module or the name it imports.
    pub imported: String,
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
        WallForm::Tests => (
            format!("{project} never imports `{about}`, its test code"),
            "move what both need out of the tests",
        ),
    }
}

/// Why the configuration of `project` gets no wall: it hides what crosses one, or changes what one
/// judges. A wall is proposed only where it acts as its text says. `every` selects every rule,
/// with the `per-file-ignores` of the configuration.
pub(super) fn withheld(
    project: &Project,
    (current, every): (&RuleSelection, &RuleSelection),
) -> Option<String> {
    let env = &project.env;
    let hides = |f: &&ParsedFile| {
        Code::of(&f.rel, &env.cfg.test_files) == Code::Own && !every.is_enabled_for(RULE, &f.rel)
    };
    if current.is_ignored(RULE) {
        Some(format!("the configuration ignores {RULE}"))
    } else if let Some(file) = project.files.iter().find(hides) {
        Some(format!("`per-file-ignores` hides {RULE} in {}", file.rel))
    } else if env.cfg.import_boundaries_defaults.is_some() {
        Some(format!("`{KIND}-defaults` changes what a contract judges"))
    } else {
        None
    }
}

impl ImportWalls {
    /// The walls the project `discovery` analyzed shows that its configuration does not declare.
    pub(super) fn of(discovery: &Indexed) -> Self {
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
        for shown in structure.walls() {
            let (keeps, instead) = described(&shown, &structure.root);
            let mut rule = shown.rule;
            let forbids = |r: &ImportBoundaryRule, m| r.forbid_imports.contains(m);
            if configured.iter().any(|r| {
                r.importers == rule.importers && rule.forbid_imports.iter().all(|m| forbids(r, m))
            }) {
                out.declared += 1;
                continue;
            }
            let of = match shown.form {
                WallForm::Entry | WallForm::Private | WallForm::Tests => "of",
                WallForm::Role | WallForm::Foundation => "in",
            };
            let name = format!("imports {of} {}", shown.about);
            rule.name = unique_name(&mut taken, &name, &name);
            let ask = "or ask a maintainer to change this contract";
            rule.message = Some(format!("{keeps}: {instead}, {ask}"));
            let alone = HekiConfig {
                import_boundaries: vec![rule.clone()],
                ..HekiConfig::default()
            };
            // Such an entry ends `heki check`, and the trial with it.
            if let Err(why) = crate::unmatched::ambiguous_entry(&alone, &discovery.decls, None) {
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
                toml: String::new(),
                modules: shown.modules,
                evidence: shown.evidence,
                crossings: Vec::new(),
                unconfirmed,
                roots_with_it,
                needs_src: false,
                instead,
                rule,
            });
        }
        out
    }

    /// Declare the walls after the contracts of `cfg`.
    pub(super) fn declare_in(&self, cfg: &mut HekiConfig) {
        let rules = self.walls.iter().map(|wall| wall.rule.clone());
        cfg.import_boundaries.extend(rules);
    }

    /// Give each wall its crossings, what a run of `cfg` with them declared reported (`kept`) and
    /// what inline suppressions hid of it (`suppressed`), and reject one crossed in more than
    /// [`MAX_CROSSINGS`] files, by samples or by imports its structure leaves out. Of more than
    /// [`MAX_WALLS`], those that can be enabled stay first.
    pub(super) fn judge(
        &mut self,
        cfg: &HekiConfig,
        (kept, suppressed): (&[Diagnostic], &[Diagnostic]),
        shown: &dyn Fn(&Path) -> String,
    ) {
        for (i, mut wall) in std::mem::take(&mut self.walls).into_iter().enumerate() {
            let place = cfg.import_boundaries.len() + i;
            let of_wall = |d: &&Diagnostic| {
                d.rule_code == RULE && d.contracts.iter().any(|&p| p as usize == place)
            };
            let crossing = |d: &Diagnostic| Crossing {
                path: shown(&d.path),
                line: d.line,
                imported: d.target.to_string(),
            };
            let reports = kept.iter().chain(suppressed).filter(of_wall);
            wall.crossings = reports.map(crossing).collect();
            (wall.crossings).sort_by(|a, b| (&a.path, a.line).cmp(&(&b.path, b.line)));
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
        if self.walls.len() > MAX_WALLS {
            self.walls.sort_by_key(|wall| !wall.is_ready());
            self.walls.truncate(MAX_WALLS);
        }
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

    /// The table of the wall, where the source roots the block sets name the files `renamed` anew.
    pub(super) fn proposed(&mut self, renamed: &Renamed) -> ProposedContract {
        let rule = &self.rule;
        self.needs_src = match &rule.importers {
            Some(importers) => {
                let mut names = importers.iter().chain(&rule.forbid_imports);
                names.any(|pattern| renamed.has_module_of(pattern))
            }
            None => !renamed.files.is_empty(),
        };
        let mut table = ProposedContract::of(KIND, rule, self.is_ready(), self.needs_src);
        table.is_wall = true;
        table
    }

    /// For a wall imports cross, those imports and how to keep it, as lines.
    pub fn keeping(&self) -> Vec<String> {
        let mut lines = vec![format!(
            "{}, but for {} import(s):",
            self.keeps,
            self.crossings.len()
        )];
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
    for wall in &walls.walls {
        let evidence = match wall.form {
            WallForm::Foundation => "module(s) use it",
            WallForm::Private => "import(s) stay inside their package",
            WallForm::Tests => "test module(s) are outside it",
            WallForm::Entry | WallForm::Role => "import(s) go the other way",
        };
        let (keeps, modules, count) = (&wall.keeps, wall.modules, wall.evidence);
        let _ = writeln!(
            out,
            "  {keeps}\n    judges {modules} module(s); {count} {evidence}"
        );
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
