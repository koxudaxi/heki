//! The import contracts a project declares in the configuration of another tool, converted to
//! `[[import-boundaries]]` tables. They are walls the team decided on already, so the trial only
//! finds the imports that cross one now ([`super::import_walls`]). heki reads the other tool's
//! file and never changes it.

mod import_linter;
mod tach;

use super::import_walls::{ImportWall, ImportWalls, KIND, WallForm};
use super::{MAX_EXAMPLES, blind_spots::Code};
use crate::project::Project;
use heki_diagnostics::path_text;
use heki_env::problem::line_column;
use heki_env::{ImportBoundaryRule, settings_files};
use schemars::JsonSchema;
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::{self, Debug};
use std::iter::once;
use std::path::Path;

/// Why heki reports a chain through the `__init__.py` of a package where the other tool may not.
pub(super) const PACKAGES_RUN: &str = "`import a.b` runs `a/__init__.py` too, so heki follows the \
     imports of that file. import-linter counts them only for an import of `a` itself.";

/// The tools whose contracts heki converts. Of two, it converts those of the first.
static TOOLS: [&Tool; 2] = [&import_linter::TOOL, &tach::TOOL];

/// A tool that keeps import contracts, and what heki says of it.
pub(super) struct Tool {
    name: &'static str,
    /// The command that checks its contracts.
    command: &'static str,
    /// The files it looks for its configuration in, in its order: it takes the first that has one.
    files: &'static [&'static str],
    /// The contracts of the text of one of those files, `None` when it does not configure the
    /// tool. A further file they depend on is looked up here, for the key of the cache.
    read: fn(&str, &str, &Find<'_>) -> Result<Option<Held>, Fault>,
    /// What heki counts as an import and the tool does not.
    counts_more: &'static str,
    /// What the list of the contracts not converted starts with.
    stays: &'static str,
    /// What a person who keeps the converted tables does from then on.
    pub(super) upkeep: Option<&'static str>,
}

impl Debug for Tool {
    /// The name alone, in the key of the cache: the address of `read` differs from run to run.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name)
    }
}

/// The first file with a name in the directories of the project, those below the configuration.
type Find<'a> = dyn Fn(&str) -> Option<String> + 'a;

/// A contract as an import boundary, and the first import the tool accepts in it, as its file
/// writes it, that has a side without a module.
pub(super) type Table = (ImportBoundaryRule, Option<String>);

/// What heki makes of a contract: the tables that say it, each named after its part of it, and
/// why no table says all of it.
struct Converted {
    name: String,
    rules: Vec<Table>,
    left: Option<String>,
}

/// What the configuration of another tool declares.
trait Contracts: Debug {
    /// Whether it declares no contract, in a file that hides those the tool would read next.
    fn is_empty(&self) -> bool {
        false
    }

    /// Its contracts as import boundaries of `project`.
    fn converted(&self, project: &Project) -> Vec<Converted>;
}

type Held = Box<dyn Contracts>;

/// The contracts of a file at the project root.
#[derive(Debug)]
pub(super) struct Configured {
    tool: &'static Tool,
    file: &'static str,
    contracts: Held,
}

/// The other tool whose contracts the project declares, and what heki made of them.
#[derive(Debug, Clone, Serialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct OtherTool {
    /// The name of the tool (`import-linter`, `tach`).
    pub tool: String,
    /// The file of the project root that holds the contracts.
    pub file: String,
    /// How many contracts it holds.
    pub contracts: usize,
    /// The tables that say them, and the contracts and the parts of one that no table says.
    #[serde(skip)]
    parts: usize,
    /// The contracts no table says, which stay with the tool.
    pub not_converted: Vec<NotConverted>,
    #[serde(skip)]
    pub(super) from: &'static Tool,
}

/// A contract of another tool that heki did not convert.
#[derive(Debug, Clone, Serialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct NotConverted {
    /// Its name in the other tool's file, or the setting that declares it.
    pub name: String,
    pub why: String,
}

/// What the project's files say in the words of other tools.
#[derive(Debug, Default)]
pub(super) struct Found {
    pub here: Option<Configured>,
    /// What a person should know of the contracts heki does not convert.
    pub told: Vec<String>,
}

/// Why a file cannot be read as another tool's configuration.
struct Fault {
    line: Option<u32>,
    why: String,
}

/// The directories above the file `rel`, but for the root.
fn directories(rel: &str) -> impl Iterator<Item = &str> {
    rel.match_indices('/').map(|(end, _)| &rel[..end])
}

impl Tool {
    /// The first of the tool's files in `dir` that configures it, with its contracts. `dir` is one
    /// of the `directories` below `root`.
    fn configured(
        &self,
        (root, dir): (&Path, &str),
        directories: &BTreeSet<&str>,
    ) -> Option<(&'static str, Result<Held, Fault>)> {
        let find = |name: &str| {
            let below = (directories.iter().map(Path::new)).filter(|d| d.starts_with(dir));
            let mut files = below.map(|directory| directory.join(name));
            let found = files.find(|file| root.join(file).is_file());
            found.map(|file| path_text(&file))
        };
        let read = |file: &&'static str| {
            let path = root.join(dir).join(file);
            let text = settings_files::is_file(&path).then(|| settings_files::read(&path))?;
            let text = text.map_err(|e| Fault {
                line: None,
                why: e.to_string(),
            });
            let contracts = text
                .and_then(|text| (self.read)(&text, file, &find))
                .transpose()?;
            Some((*file, contracts))
        };
        self.files.iter().find_map(read)
    }
}

impl Found {
    /// The configuration of `project`: that of the first tool with one at its root, else those in
    /// the directories of its own code.
    pub fn read<T, C>(project: &Project<T, C>) -> Self {
        let root = &project.env.root;
        let mut found = Self::default();
        let all = project.files.iter().flat_map(|f| directories(&f.rel));
        let all: BTreeSet<&str> = once("").chain(all).collect();
        for tool in TOOLS {
            let name = tool.name;
            match (tool.configured((root, ""), &all), &found.here) {
                (None, _) => {}
                (Some((_, Ok(contracts))), _) if contracts.is_empty() => {}
                (Some((file, Ok(contracts))), None) => {
                    found.here = Some(Configured {
                        tool,
                        file,
                        contracts,
                    });
                }
                (Some((file, Ok(_))), Some(first)) => found.told.push(format!(
                    "note: heki converts the contracts of {}, and leaves those of {name} in \
                     {file} out",
                    first.tool.name
                )),
                (Some((file, Err(Fault { line, why }))), _) => {
                    let line = line.map_or_else(String::new, |line| format!(":{line}"));
                    found.told.push(format!(
                        "warning: {file}{line}: {why}, so heki converts no contract of {name}"
                    ));
                }
            }
        }
        if found.here.is_some() || !found.told.is_empty() {
            return found;
        }
        let tests = &project.env.cfg.test_files;
        let below: BTreeSet<&str> = (project.files.iter())
            .filter(|f| Code::of(&f.rel, tests) == Code::Own)
            .flat_map(|f| directories(&f.rel))
            .collect();
        let holding = (below.into_iter()).flat_map(|dir| TOOLS.map(|tool| (dir, tool)));
        let holding = holding.filter_map(|(dir, tool)| {
            let (file, contracts) = tool.configured((root, dir), &all)?;
            contracts.is_ok_and(|c| !c.is_empty()).then(|| {
                format!(
                    "note: {dir}/{file} holds contracts of {}: to convert them, run `heki \
                     recommend --all` in {dir}/, which needs a heki configuration of its own (an \
                     empty heki.toml will do)",
                    tool.name
                )
            })
        });
        found.told = holding.take(MAX_EXAMPLES).collect();
        found
    }
}

/// The names of the project's modules, each with whether it is a package.
type Modules = BTreeMap<String, bool>;

fn modules_of(project: &Project) -> Modules {
    let files = project.files.iter().map(|f| (&f.module_name, f.is_package));
    let unread = (project.unread.iter()).map(|m| (&m.module_name, m.is_package));
    let mut modules = Modules::new();
    for (name, is_package) in files.chain(unread) {
        *modules.entry(name.clone()).or_default() |= is_package;
    }
    modules
}

/// Whether `module` is `package` or below it.
fn within(module: &str, package: &str) -> bool {
    (module.strip_prefix(package)).is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
}

/// `module` and the packages above it, the innermost first.
fn upward(module: &str) -> impl Iterator<Item = &str> {
    let above = module.rmatch_indices('.').map(|(end, _)| &module[..end]);
    once(module).chain(above)
}

/// The pattern of the package or the file `module` with everything below it.
fn package(module: &str) -> String {
    format!("{module}.*")
}

fn toml_table(text: &str) -> Result<toml::Table, Fault> {
    toml::from_str(text).map_err(|e| Fault {
        line: e.span().map(|s| line_column(text, s.start).0),
        why: e.message().trim().replace('\n', "; "),
    })
}

impl Configured {
    /// The contracts as import boundaries of `project`, and the tool with those that are none.
    pub(super) fn converted(&self, project: &Project) -> (Vec<Table>, OtherTool) {
        let contracts = self.contracts.converted(project);
        let (mut converted, mut not_converted) = (Vec::new(), Vec::new());
        let count = contracts.len();
        for Converted { name, rules, left } in contracts {
            converted.extend(rules.into_iter().map(|(mut rule, unmatched)| {
                rule.name.insert_str(0, &name);
                (rule, unmatched)
            }));
            not_converted.extend(left.map(|why| NotConverted { name, why }));
        }
        let tool = OtherTool {
            tool: self.tool.name.to_owned(),
            file: self.file.to_owned(),
            contracts: count,
            parts: converted.len() + not_converted.len(),
            not_converted,
            from: self.tool,
        };
        (converted, tool)
    }
}

impl OtherTool {
    /// Its contracts, and their parts where one is more than one table.
    fn counted(&self) -> String {
        let contracts = format!("{} contract(s)", self.contracts);
        if self.parts == self.contracts {
            return contracts;
        }
        format!("{} parts of the {contracts}", self.parts)
    }

    /// The contracts not converted, each with the reason, as one sentence.
    fn left(&self) -> Option<String> {
        let left: Vec<String> = (self.not_converted.iter())
            .map(|left| format!("`{}` ({})", left.name, left.why))
            .collect();
        (!left.is_empty()).then(|| format!("{}: {}.", self.from.stays, left.join(", ")))
    }
}

impl ImportWalls {
    fn converted(&self) -> impl Iterator<Item = &ImportWall> {
        (self.walls.iter()).filter(|wall| wall.form == WallForm::Converted)
    }

    /// The contracts of the other tool in one line of the screen, with the command that prints
    /// them.
    pub(super) fn converted_line(&self, all: &str) -> Option<String> {
        let tool = self.other_tool.as_ref()?;
        let crossed = self.converted().filter(|w| !w.crossings.is_empty()).count();
        let (converted, left) = (self.converted().count(), tool.not_converted.len());
        let declared = match tool.parts - converted - left {
            0 => String::new(),
            n => format!(", {n} declared already"),
        };
        Some(format!(
            "{} of {} ({}): {} hold, imports cross {crossed}, {left} not converted{declared}. \
             {all} prints them as {KIND}",
            tool.counted(),
            tool.file,
            tool.tool,
            converted - crossed,
        ))
    }

    /// The contracts of the other tool that no table says.
    pub(super) fn not_converted_line(&self) -> Option<String> {
        self.other_tool.as_ref()?.left()
    }

    /// What `heki init` says of the contracts of another tool in `config`, the file it writes,
    /// where those no import crosses are `enabled`.
    pub fn converted_lines(&self, config: &str, enabled: bool) -> Vec<String> {
        let Some(tool) = &self.other_tool else {
            return Vec::new();
        };
        let mut lines = Vec::new();
        let crossed: Vec<&ImportWall> = (self.converted())
            .filter(|w| !w.crossings.is_empty())
            .collect();
        let written = self.converted().count();
        if written > 0 {
            let which = if enabled {
                format!("{} enabled, {}", written - crossed.len(), crossed.len())
            } else {
                "all".to_owned()
            };
            let why = match crossed.first() {
                None => ".".to_owned(),
                Some(wall) if enabled => {
                    format!(
                        " because imports cross them now, such as {}.",
                        wall.crossings[0].leads()
                    )
                }
                Some(wall) => format!(
                    ". Imports cross {} of them now, such as {}.",
                    crossed.len(),
                    wall.crossings[0].leads()
                ),
            };
            lines.push(format!(
                "{config} holds {written} of the {} of {}: {which} commented out{why}",
                tool.counted(),
                tool.file
            ));
        }
        if !crossed.is_empty() {
            lines.push(format!(
                "heki also {}, which {} does not. Keep `{}` in CI until you have decided on those.",
                tool.from.counts_more, tool.tool, tool.from.command
            ));
        }
        if self.converted().any(|wall| wall.is_about_private_modules()) {
            lines.push(format!(
                "`<private>` judges no test code, and takes the outermost private name of a \
                 module (`app._a` of `app._a._b`), unlike the contract of {} it comes from.",
                tool.tool
            ));
        }
        lines.extend(tool.left());
        lines
    }
}
