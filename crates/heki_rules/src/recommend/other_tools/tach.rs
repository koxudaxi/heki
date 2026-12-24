//! The modules of tach as import boundaries (docs/contracts/migrating.md, "From tach"): for each
//! module, those it may not import. tach judges an import by the innermost declared module that
//! holds each side, and a pattern names all below a module, so a module inside another one is
//! named wherever its answer differs.

use super::{Contracts, Converted, Fault, Find, Held, Tool, package, toml_table, upward, within};
use crate::project::Project;
use crate::recommend::block::array;
use heki_effect::is_stub;
use heki_effect::resolver::module_name_for_path;
use heki_env::{ImportBoundaryRule, ImportExclusion};
use ignore::gitignore::{Gitignore, GitignoreBuilder};
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};

pub(super) static TOOL: Tool = Tool {
    name: "tach",
    command: "tach check",
    files: &["tach.toml", "pyproject.toml"],
    read,
    counts_more: "counts `importlib.import_module` with a literal name and the imports a \
                  `# tach-ignore` comment accepts",
    stays: "Keep tach in CI for",
    upkeep: Some("A new module of the project goes into the lists by hand."),
};

/// The most modules of a file heki converts: it tries every import against the list of each.
const MAX_MODULES: usize = 300;

/// The rule on the imports in functions, classes and conditions, a key of `rules`.
const LOCAL: &str = "local_imports";

/// The settings that change no verdict on an import between two modules.
const SILENT: [&str; 4] = ["cache", "external", "map", "rules"];

/// Of a setting that no import boundary says, the value that says what tach does without it, and
/// what it is about. No value of `depends_on_external` does: an empty list allows no package.
fn setting(key: &str) -> Option<(&'static str, &'static str)> {
    Some(match key {
        "interfaces" => ("[]", "the names a module exposes"),
        "strict" => ("false", "the names a module exposes"),
        "visibility" => (r#"["*"]"#, "who may depend on a module"),
        "exact" => ("false", "dependencies that no import uses"),
        "forbid_circular_dependencies" => ("false", "IMP101 reports import cycles"),
        "root_module" => (r#""ignore""#, "the modules the file does not name"),
        "include_string_imports" => ("false", "modules named in strings"),
        "plugins" => ("{}", "the models of Django"),
        "depends_on_external" => ("", "`tach check-external`"),
        "cannot_depend_on_external" => ("[]", "`tach check-external`"),
        "respect_gitignore" => ("true", "the files Git ignores"),
        LOCAL => (
            r#""error""#,
            "heki reports the imports in functions as any other",
        ),
        _ => return None,
    })
}

#[derive(Debug, Deserialize)]
struct Configured {
    #[serde(default)]
    modules: Vec<Declared>,
    /// The top one first.
    #[serde(default)]
    layers: Vec<Named>,
    #[serde(default)]
    layers_explicit_depends_on: bool,
    #[serde(default = "project_root")]
    source_roots: Vec<String>,
    #[serde(default)]
    exclude: Vec<String>,
    ignore_type_checking_imports: Option<bool>,
    /// The first `tach.domain.toml` below it.
    #[serde(skip)]
    domain_file: Option<String>,
    #[serde(flatten)]
    others: toml::Table,
}

fn project_root() -> Vec<String> {
    vec![".".to_owned()]
}

/// An entry of `modules`.
#[derive(Debug, Deserialize)]
struct Declared {
    path: Option<String>,
    #[serde(default)]
    paths: Vec<String>,
    depends_on: Option<Vec<Named>>,
    #[serde(default)]
    cannot_depend_on: Vec<Named>,
    layer: Option<String>,
    #[serde(default)]
    utility: bool,
    #[serde(default)]
    unchecked: bool,
    #[serde(flatten)]
    others: toml::Table,
}

/// A layer or a dependency: its name, or a table with more.
#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum Named {
    Name(String),
    Table {
        #[serde(alias = "name")]
        path: String,
        #[serde(default)]
        closed: bool,
    },
}

impl Named {
    fn name(&self) -> &str {
        match self {
            Self::Name(name) | Self::Table { path: name, .. } => name,
        }
    }
}

fn read(text: &str, file: &str, find: &Find<'_>) -> Result<Option<Held>, Fault> {
    let mut table = toml_table(text)?;
    if file == "pyproject.toml" {
        let of_tool = (table.get("tool")).and_then(|tool| tool.get("tach")?.as_table());
        let Some(of_tool) = of_tool else {
            return Ok(None);
        };
        table = of_tool.clone();
    }
    let mut configured: Configured = table.try_into().map_err(|e: toml::de::Error| Fault {
        line: None,
        why: e.message().trim().replace('\n', "; "),
    })?;
    configured.domain_file = find("tach.domain.toml");
    Ok(Some(Box::new(configured)))
}

/// Why heki does not convert what `pattern` names, when it is a glob.
fn literal(pattern: &str) -> Result<&str, String> {
    if pattern.contains(['*', '?', '[', '{']) {
        return Err(format!("the glob `{pattern}`; not supported yet"));
    }
    Ok(pattern)
}

/// The declared modules, by their paths.
type ByPath<'c> = BTreeMap<&'c str, &'c Declared>;

/// What tach reads of the project's files.
#[derive(Default)]
struct Read {
    /// The packages and files whose imports it does not judge.
    unread: BTreeSet<String>,
    /// The declared modules that are the innermost one of a file it judges.
    judged: BTreeSet<String>,
}

impl Contracts for Configured {
    fn is_empty(&self) -> bool {
        self.modules.is_empty() && self.domain_file.is_none()
    }

    fn converted(&self, project: &Project) -> Vec<Converted> {
        let mut contracts: Vec<Converted> = Vec::new();
        let mut leave = |name: &str, why: String| {
            if contracts.iter().all(|contract| contract.name != name) {
                let (name, rules, left) = (name.to_owned(), Vec::new(), Some(why));
                contracts.push(Converted { name, rules, left });
            }
        };
        let rules = self.others.get("rules").and_then(toml::Value::as_table);
        let of_rules = rules.into_iter().flatten().filter(|(key, _)| *key == LOCAL);
        let of_modules = self.modules.iter().flat_map(|m| &m.others);
        let of_modules = of_modules.filter(|(key, _)| setting(key).is_some());
        for (key, value) in self.others.iter().chain(of_rules).chain(of_modules) {
            let why = match setting(key) {
                Some((unset, _)) if value.to_string() == unset => continue,
                Some((_, about)) => about,
                None if SILENT.contains(&key.as_str()) => continue,
                None => "heki has no key for it",
            };
            leave(key, why.to_owned());
        }
        match self.tables(project, &mut leave) {
            Ok(tables) => contracts.extend(tables),
            Err(why) => leave("modules", why),
        }
        contracts
    }
}

impl Configured {
    /// The tables of the modules, or why heki converts none.
    fn tables(
        &self,
        project: &Project,
        leave: &mut impl FnMut(&str, String),
    ) -> Result<Vec<Converted>, String> {
        if let Some(file) = &self.domain_file {
            return Err(format!("{file} declares more; not supported yet"));
        }
        let is_closed = |layer: &&Named| matches!(layer, Named::Table { closed: true, .. });
        if let Some(layer) = self.layers.iter().find(is_closed) {
            let name = layer.name();
            return Err(format!("the closed layer `{name}`; not supported yet"));
        }
        let mut modules = ByPath::new();
        for declared in &self.modules {
            for path in declared.path.iter().chain(&declared.paths) {
                modules.insert(literal(path)?, declared);
            }
        }
        // It stands for the files of no other module, whose imports `root_module` is about.
        modules.remove("<root>");
        let count = modules.len();
        if count > MAX_MODULES {
            return Err(format!(
                "{count} modules; heki converts at most {MAX_MODULES}"
            ));
        }
        let Read { unread, judged } = self.read_of(project, &modules)?;
        modules.retain(|path, _| {
            let is_known = (project.files.iter()).any(|file| within(&file.module_name, path));
            if !is_known {
                leave(path, "heki finds no such module".to_owned());
            }
            is_known
        });
        if judged.is_empty() && !modules.is_empty() {
            let roots = array(&self.source_roots);
            let why = format!("tach judges no file of these below `source_roots = {roots}`");
            return Err(why);
        }
        let mut tables = Vec::new();
        for (path, module) in &modules {
            let mut dependencies = (module.depends_on.iter().flatten())
                .chain(&module.cannot_depend_on)
                .map(|dependency| literal(dependency.name()));
            if let Some(key) = module.others.keys().find(|key| setting(key).is_none()) {
                leave(path, format!("heki has no key for `{key}`"));
            } else if let Some(why) = dependencies.find_map(Result::err) {
                leave(path, why);
            } else if judged.contains(*path) && !module.unchecked {
                tables.push(self.tables_of((path, module), &modules, &unread));
            }
        }
        tables.retain(|tables| !tables.rules.is_empty());
        Ok(tables)
    }

    /// What tach reads of `project`, or why heki knows its modules otherwise.
    fn read_of(&self, project: &Project, modules: &ByPath<'_>) -> Result<Read, String> {
        let [root] = self.source_roots.as_slice() else {
            let count = self.source_roots.len();
            return Err(format!("{count} `source_roots`; not supported yet"));
        };
        let root = Path::new(literal(root)?);
        let parts = (root.strip_prefix(&project.env.root).unwrap_or(root)).components();
        let root: PathBuf = parts.filter(|part| *part != Component::CurDir).collect();
        let mut excluded = GitignoreBuilder::new("");
        for pattern in &self.exclude {
            let _ = excluded.add_line(None, pattern);
        }
        let excluded = excluded.build().unwrap_or_else(|_| Gitignore::empty());
        let is_excluded =
            |path: &Path, is_dir| (excluded.matched_path_or_any_parents(path, is_dir)).is_ignore();
        let mut read = Read::default();
        // Neither tool reads the imports of a stub.
        for file in project.files.iter().filter(|file| !is_stub(&file.path)) {
            let path = Path::new(&file.rel);
            let below = path.strip_prefix(&root).ok();
            let name = below.and_then(module_name_for_path).map(|(name, _)| name);
            let is_read = name.is_some() && !is_excluded(path, false);
            let own = file.module_name.as_str();
            if !is_read {
                let alone = if file.is_package {
                    format!("{own}.__init__")
                } else {
                    own.to_owned()
                };
                let packages = upward(own).skip(usize::from(!file.is_package));
                let packages = path.ancestors().skip(1).zip(packages);
                let excluded = packages.take_while(|(directory, _)| is_excluded(directory, true));
                let outermost = excluded.last().map(|(_, package)| package.to_owned());
                read.unread.insert(outermost.unwrap_or(alone));
            }
            let Some(name) = name else { continue };
            // Of a module of the file under one of its two names, tach and heki judge other files.
            let innermost = |name| upward(name).find(|name| modules.contains_key(name));
            let Some(module) = [&*name, own].into_iter().find_map(innermost) else {
                continue;
            };
            if name != own {
                return Err(format!(
                    "`source_roots = {}` makes {} the module `{name}`, and heki names it `{own}`",
                    array(&self.source_roots),
                    file.rel
                ));
            }
            if is_read {
                read.judged.insert(module.to_owned());
            }
        }
        Ok(read)
    }

    /// Whether `module` may import the module `other` at `path`.
    fn may_import(&self, module: &Declared, path: &str, other: &Declared) -> bool {
        let is_in = |list: &[Named]| list.iter().any(|entry| entry.name() == path);
        let may_depend = |list: &Vec<Named>| other.utility || is_in(list);
        let by_lists =
            !is_in(&module.cannot_depend_on) && module.depends_on.as_ref().is_none_or(may_depend);
        let layer = |module: &Declared| {
            let mut layers = self.layers.iter();
            layers.position(|layer| Some(layer.name()) == module.layer.as_deref())
        };
        match (layer(module), layer(other)) {
            (Some(own), Some(of_other)) if own > of_other => false,
            (Some(own), Some(of_other)) if own < of_other => {
                !self.layers_explicit_depends_on || other.utility || by_lists
            }
            _ => by_lists,
        }
    }

    /// The tables of the module `path`. Of the declared modules around another one and itself,
    /// from the outside in, each whose answer differs from the one before goes into a list: the
    /// first is forbidden, the next allowed, and one forbidden inside that takes another table.
    fn tables_of(
        &self,
        (path, module): (&str, &Declared),
        modules: &ByPath<'_>,
        unread: &BTreeSet<String>,
    ) -> Converted {
        let mut lists: Vec<Vec<String>> = Vec::new();
        let mut listed: BTreeMap<&str, usize> = BTreeMap::new();
        for (&name, other) in modules {
            let around = upward(name).skip(1).find_map(|above| listed.get(above));
            let mut depth = around.copied().unwrap_or(0);
            let is_refused = name != path && !self.may_import(module, name, other);
            if is_refused != (depth % 2 == 1) {
                if depth == lists.len() {
                    lists.push(Vec::new());
                }
                lists[depth].push(package(name));
                depth += 1;
            }
            listed.insert(name, depth);
        }

        let names = modules.keys().copied();
        let apart = names.chain(unread.iter().map(String::as_str));
        let apart: BTreeSet<&str> = apart.filter(|m| *m != path && within(m, path)).collect();
        let mut outermost: Vec<&str> = Vec::new();
        for module in apart {
            if (outermost.last()).is_none_or(|around| !within(module, around)) {
                outermost.push(module);
            }
        }
        let pattern = |module: &str| match module.ends_with(".__init__") {
            true => module.to_owned(),
            false => package(module),
        };
        let exclude = outermost.into_iter().map(pattern);
        let exclude: Vec<_> = exclude.map(ImportExclusion::Importers).collect();
        let reports = self.ignore_type_checking_imports == Some(false);
        let table = |lists: &[Vec<String>]| ImportBoundaryRule {
            importers: Some(vec![package(path)]),
            exclude: exclude.clone(),
            forbid_imports: lists[0].clone(),
            allow_imports: lists.get(1).cloned().unwrap_or_default(),
            type_checking: reports.then(|| "report".to_owned()),
            ..ImportBoundaryRule::default()
        };
        let name = format!("dependencies of {path}");
        let tables = lists.chunks(2).map(|lists| (table(lists), None));
        let (rules, left) = (tables.collect(), None);
        Converted { name, rules, left }
    }
}
