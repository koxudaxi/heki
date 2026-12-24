//! The import contracts a project declares in the configuration of another tool, converted to
//! `[[import-boundaries]]` tables. They are walls the team decided on already, so the trial only
//! finds the imports that cross one now ([`super::import_walls`]). heki reads the other tool's
//! file and never changes it.

mod import_linter;

use super::import_walls::{ImportWall, ImportWalls, KIND, WallForm};
use super::{MAX_EXAMPLES, blind_spots::Code};
use crate::project::Project;
use heki_env::ImportBoundaryRule;
pub(super) use import_linter::Configured;
use import_linter::{COMMAND, TOOL};
use schemars::JsonSchema;
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

/// Why heki reports a chain through the `__init__.py` of a package where the other tool may not.
pub(super) const PACKAGES_RUN: &str = "`import a.b` runs `a/__init__.py` too, so heki follows the \
     imports of that file. import-linter counts them only for an import of `a` itself.";

/// The other tool whose contracts the project declares, and what heki made of them.
#[derive(Debug, Clone, Serialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct OtherTool {
    /// The name of the tool (`import-linter`).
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
}

/// A contract of another tool that heki did not convert.
#[derive(Debug, Clone, Serialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct NotConverted {
    /// Its name in the other tool's file.
    pub name: String,
    pub why: String,
}

/// What the project's files say in another tool's words.
#[derive(Debug)]
pub(super) struct Found {
    /// The contracts of a file at the project root.
    pub here: Option<Configured>,
    /// What a person should know when no contract is converted though the project has some.
    pub told: Vec<String>,
}

/// Why a file cannot be read as the other tool's configuration.
struct Fault {
    line: Option<u32>,
    why: String,
}

impl Found {
    /// The configuration of `project`: the first file at its root that holds one, else those in
    /// the directories of its own code.
    pub fn read<T, C>(project: &Project<T, C>) -> Self {
        let root = &project.env.root;
        let found = |here, told| Self { here, told };
        for file in import_linter::FILES {
            match import_linter::read(&root.join(file), file) {
                Ok(None) => {}
                Ok(here @ Some(_)) => return found(here, Vec::new()),
                Err(Fault { line, why }) => {
                    let line = line.map_or_else(String::new, |line| format!(":{line}"));
                    let told = vec![format!(
                        "warning: {file}{line}: {why}, so heki converts no contract of {TOOL}"
                    )];
                    return found(None, told);
                }
            }
        }
        let tests = &project.env.cfg.test_files;
        let below: BTreeSet<&str> = (project.files.iter())
            .filter(|f| Code::of(&f.rel, tests) == Code::Own)
            .flat_map(|f| f.rel.match_indices('/').map(|(end, _)| &f.rel[..end]))
            .collect();
        let holding = below.into_iter().filter_map(|dir| {
            let read = |file| import_linter::read(&root.join(dir).join(file), file);
            let file = (import_linter::FILES.into_iter()).find(|f| matches!(read(f), Ok(Some(_))));
            Some(format!(
                "note: {dir}/{} holds contracts of {TOOL}: to convert them, run `heki recommend \
                 --all` in {dir}/, which needs a heki configuration of its own (an empty heki.toml \
                 will do)",
                file?
            ))
        });
        found(None, holding.take(MAX_EXAMPLES).collect())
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

/// The contracts of `configured` as import boundaries of `project`, and the tool with those that
/// are none.
pub(super) fn convert(
    configured: &Configured,
    project: &Project,
) -> (Vec<ImportBoundaryRule>, OtherTool) {
    let modules = modules_of(project);
    let mut converted = Vec::new();
    let mut not_converted = Vec::new();
    for contract in &configured.contracts {
        let name = contract.name().to_owned();
        let left = match contract.boundaries((configured, &modules)) {
            Ok(rules) => {
                converted.extend(rules.into_iter().map(|rule| ImportBoundaryRule {
                    name: format!("{name}{}", rule.name),
                    ..rule
                }));
                contract.left()
            }
            Err(why) => Some(why),
        };
        not_converted.extend(left.map(|why| NotConverted { name, why }));
    }
    let tool = OtherTool {
        tool: TOOL.to_owned(),
        file: configured.file.to_owned(),
        contracts: configured.contracts.len(),
        parts: converted.len() + not_converted.len(),
        not_converted,
    };
    (converted, tool)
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
        (!left.is_empty()).then(|| format!("Not converted: {}.", left.join(", ")))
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
                "heki also follows the `__init__.py` of each package an import loads, which {} \
                 does not. Keep `{COMMAND}` in CI until you have decided on those.",
                tool.tool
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
