//! What a project's `pyproject.toml` declares about the distribution it builds: its
//! dependencies, extras, and development groups, its entry points, and the import packages its
//! build backend ships. These are facts about the project, read next to `requires-python`, not
//! heki settings; a malformed entry only loses what heki reads from it.

use crate::markers::Supported;
use std::collections::{BTreeMap, BTreeSet};
use toml::{Table, Value};

/// The declarations of one `pyproject.toml` ([`Declared::of`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Declared {
    /// What installing the distribution installs: `[project] dependencies`, and the
    /// `[tool.poetry.dependencies]` that are not `optional` (`python` is none). Distribution
    /// names are normalized ([`normalize_distribution`]).
    pub dependencies: BTreeSet<String>,
    /// Per extra, what installing it adds: `[project.optional-dependencies]` and
    /// `[tool.poetry.extras]`.
    pub extras: BTreeMap<String, BTreeSet<String>>,
    /// Per development group, what only a development environment installs: PEP 735
    /// `[dependency-groups]` (an `include-group` takes in the group it names),
    /// `[tool.poetry.group.<name>.dependencies]`, and the older lists `[tool.uv]
    /// dev-dependencies`, `[tool.poetry.dev-dependencies]`, and `[tool.pdm.dev-dependencies]`
    /// (each in the group `dev`, or the one PDM names).
    pub groups: BTreeMap<String, BTreeSet<String>>,
    /// The `[project] dynamic` fields: a build backend computes them, so heki does not know
    /// them (`dependencies`, `optional-dependencies`, `scripts`, `entry-points`).
    pub dynamic: BTreeSet<String>,
    /// `[project.scripts]`, `[project.gui-scripts]`, `[project.entry-points.<group>]`, and
    /// `[tool.poetry.scripts]`.
    pub entry_points: Vec<EntryPoint>,
    /// The import packages the build backend's settings name: `[tool.setuptools] packages`,
    /// `[tool.hatch.build.targets.wheel] packages` (directories: the last component), and
    /// `[tool.uv.build-backend] module-name`.
    pub packages: BTreeSet<String>,
}

/// One entry point the distribution installs.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct EntryPoint {
    /// `console_scripts` for `[project.scripts]` and `[tool.poetry.scripts]`, `gui_scripts` for
    /// `[project.gui-scripts]` (the groups the installed metadata lists them under), or the group
    /// of an `entry-points` table.
    pub group: String,
    pub name: String,
    /// The module it imports (`pkg.cli` of `pkg.cli:main`).
    pub module: String,
    /// The object it calls in that module, by its qualified name (`main` of `pkg.cli:main`,
    /// `App.run` of `pkg.cli:App.run`), or `None` for a reference naming only a module.
    pub object: Option<String>,
}

impl EntryPoint {
    /// Whether installing the distribution makes it a command: the group `console_scripts` or
    /// `gui_scripts`. Any other group names a plugin, which the host that loads it imports, with
    /// what that host installs.
    pub fn is_script(&self) -> bool {
        ["console_scripts", "gui_scripts"].contains(&self.group.as_str())
    }
}

impl Declared {
    /// Every distribution the project declares: its dependencies, its extras', and its
    /// development groups'.
    pub fn distributions(&self) -> impl Iterator<Item = &String> {
        (self.dependencies.iter())
            .chain(self.extras.values().flatten())
            .chain(self.groups.values().flatten())
    }

    /// The declarations of the `pyproject.toml` parsed as `table`: `None` when it has neither a
    /// `[project]` nor a `[tool.poetry]` table, where the dependencies live elsewhere
    /// (`setup.py`, `setup.cfg`) or nowhere.
    pub fn of(table: &Table) -> Option<Self> {
        let project = table.get("project").and_then(Value::as_table);
        let tool = table.get("tool").and_then(Value::as_table);
        let poetry = tool.and_then(|t| t.get("poetry")).and_then(Value::as_table);
        if project.is_none() && poetry.is_none() {
            return None;
        }
        let mut declared = Self::default();
        let requires_python = project.and_then(|p| p.get("requires-python")?.as_str());
        let supported = Supported::of(requires_python);
        let supported = supported.as_ref();
        if let Some(project) = project {
            declared.read_project(project, supported);
        }
        if let Some(poetry) = poetry {
            declared.read_poetry(poetry);
        }
        if let Some(groups) = table.get("dependency-groups").and_then(Value::as_table) {
            let groups = DependencyGroups::of(groups);
            for name in groups.entries.keys() {
                declared.add_group(name, groups.members(name, supported));
            }
        }
        let tool_table = |name: &str| tool.and_then(|t| t.get(name)).and_then(Value::as_table);
        if let Some(uv) = tool_table("uv") {
            declared.add_group("dev", requirements(uv.get("dev-dependencies"), supported));
            let backend = uv.get("build-backend").and_then(|b| b.get("module-name"));
            declared
                .packages
                .extend(strings(backend).map(str::to_owned));
        }
        if let Some(pdm) = tool_table("pdm").and_then(|p| p.get("dev-dependencies")) {
            for (group, list) in pdm.as_table().into_iter().flatten() {
                declared.add_group(group, requirements(Some(list), supported));
            }
        }
        let setuptools = tool_table("setuptools").and_then(|s| s.get("packages"));
        declared
            .packages
            .extend(strings(setuptools).map(str::to_owned));
        let wheel = tool_table("hatch").and_then(|h| {
            h.get("build")?
                .get("targets")?
                .get("wheel")?
                .get("packages")
        });
        declared.packages.extend(strings(wheel).map(|dir| {
            dir.trim_end_matches('/')
                .rsplit('/')
                .next()
                .unwrap_or(dir)
                .to_owned()
        }));
        Some(declared)
    }

    fn read_project(&mut self, project: &Table, supported: Option<&Supported>) {
        self.dependencies
            .extend(requirements(project.get("dependencies"), supported));
        for (extra, list) in table_entries(project.get("optional-dependencies")) {
            (self
                .extras
                .entry(normalize_distribution(extra))
                .or_default())
            .extend(requirements(Some(list), supported));
        }
        self.dynamic
            .extend(strings(project.get("dynamic")).map(str::to_owned));
        for (table, group) in [
            ("scripts", "console_scripts"),
            ("gui-scripts", "gui_scripts"),
        ] {
            self.add_entry_points(group, project.get(table));
        }
        for (group, points) in table_entries(project.get("entry-points")) {
            self.add_entry_points(group, Some(points));
        }
    }

    fn read_poetry(&mut self, poetry: &Table) {
        for (name, spec) in table_entries(poetry.get("dependencies")) {
            let optional = spec.get("optional").and_then(Value::as_bool) == Some(true);
            if name != "python" && !optional {
                self.dependencies.insert(normalize_distribution(name));
            }
        }
        for (extra, names) in table_entries(poetry.get("extras")) {
            (self
                .extras
                .entry(normalize_distribution(extra))
                .or_default())
            .extend(strings(Some(names)).map(normalize_distribution));
        }
        let names = |deps: Option<&Value>| -> BTreeSet<String> {
            table_entries(deps)
                .map(|(name, _)| normalize_distribution(name))
                .collect()
        };
        self.add_group("dev", names(poetry.get("dev-dependencies")));
        for (group, table) in table_entries(poetry.get("group")) {
            self.add_group(group, names(table.get("dependencies")));
        }
        for (name, target) in table_entries(poetry.get("scripts")) {
            let reference = target.as_str().or_else(|| target.get("callable")?.as_str());
            if let Some((module, object)) = reference.and_then(entry_point_target) {
                self.entry_points.push(EntryPoint {
                    group: "console_scripts".to_owned(),
                    name: name.clone(),
                    module,
                    object,
                });
            }
        }
    }

    fn add_group(&mut self, name: &str, members: BTreeSet<String>) {
        if !members.is_empty() {
            (self.groups.entry(normalize_distribution(name)).or_default()).extend(members);
        }
    }

    fn add_entry_points(&mut self, group: &str, points: Option<&Value>) {
        for (name, reference) in table_entries(points) {
            if let Some((module, object)) = reference.as_str().and_then(entry_point_target) {
                self.entry_points.push(EntryPoint {
                    group: group.to_owned(),
                    name: name.clone(),
                    module,
                    object,
                });
            }
        }
    }
}

/// A distribution name as PEP 503 normalizes it: lowercase, each run of `-`, `_`, and `.`
/// one `-` (`Typing_Extensions` and `typing.extensions` are `typing-extensions`).
pub fn normalize_distribution(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for part in name.split(['-', '_', '.']).filter(|part| !part.is_empty()) {
        if !out.is_empty() {
            out.push('-');
        }
        out.push_str(&part.to_ascii_lowercase());
    }
    out
}

/// The distribution a PEP 508 requirement names, normalized: `requests` of
/// `requests[socks]>=2; python_version < "3.12"` and of `requests @ https://...`. `None` when
/// it starts with no name.
pub fn requirement_name(requirement: &str) -> Option<String> {
    let requirement = requirement.trim_start();
    let end = requirement
        .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')))
        .unwrap_or(requirement.len());
    Some(normalize_distribution(&requirement[..end])).filter(|name| !name.is_empty())
}

/// The module an entry point reference imports and the object it names there: `pkg.cli` and
/// `main` of `pkg.cli:main`, `pkg.cli` and no object of `pkg.cli` (the extras of
/// `pkg.cli:main [extra]` aside).
fn entry_point_target(reference: &str) -> Option<(String, Option<String>)> {
    let reference = reference.split('[').next()?;
    let (module, object) = match reference.split_once(':') {
        Some((module, object)) => (module.trim(), Some(object.trim())),
        None => (reference.trim(), None),
    };
    let object = object.filter(|o| !o.is_empty()).map(str::to_owned);
    (!module.is_empty()).then(|| (module.to_owned(), object))
}

/// PEP 735 `[dependency-groups]`: the entries of each group, by its normalized name (the
/// tables of names normalizing alike are one group).
struct DependencyGroups<'t> {
    entries: BTreeMap<String, Vec<&'t Value>>,
}

impl<'t> DependencyGroups<'t> {
    fn of(groups: &'t Table) -> Self {
        let mut entries: BTreeMap<String, Vec<&'t Value>> = BTreeMap::new();
        for (name, list) in groups {
            (entries.entry(normalize_distribution(name)).or_default())
                .extend(list.as_array().into_iter().flatten());
        }
        Self { entries }
    }

    /// The members of the group `name` and of the groups it includes. Each group is read once,
    /// so an include cycle ends and groups included along several paths cost nothing more.
    fn members(&self, name: &str, supported: Option<&Supported>) -> BTreeSet<String> {
        let mut out = BTreeSet::new();
        let mut seen: BTreeSet<String> = BTreeSet::new();
        let mut pending = vec![normalize_distribution(name)];
        while let Some(group) = pending.pop() {
            if !seen.insert(group.clone()) {
                continue;
            }
            for entry in self.entries.get(&group).into_iter().flatten() {
                match entry {
                    Value::String(requirement) => {
                        out.extend(installed_name(requirement, supported))
                    }
                    other => pending.extend(
                        (other.get("include-group").and_then(Value::as_str))
                            .map(normalize_distribution),
                    ),
                }
            }
        }
        out
    }
}

/// The distributions an array of PEP 508 requirements names, without those whose environment
/// marker is false on every Python `supported` admits.
fn requirements(list: Option<&Value>, supported: Option<&Supported>) -> BTreeSet<String> {
    strings(list)
        .filter_map(|requirement| installed_name(requirement, supported))
        .collect()
}

/// The distribution `requirement` names, unless its marker never holds on a supported Python.
fn installed_name(requirement: &str, supported: Option<&Supported>) -> Option<String> {
    let marker = requirement_marker(requirement);
    let dropped = (supported.zip(marker)).is_some_and(|(s, marker)| s.never_holds(marker));
    requirement_name(requirement).filter(|_| !dropped)
}

/// The environment marker after the `;` of a PEP 508 requirement. In the URL form
/// (`name @ url ; marker`) the `;` must follow whitespace (PEP 508's `wsp`: a space or a tab), as
/// a URL may hold one.
fn requirement_marker(requirement: &str) -> Option<&str> {
    let at = match requirement.find('@') {
        Some(url) if requirement.find(';').is_none_or(|semi| url < semi) => requirement[url..]
            .match_indices(';')
            .map(|(i, _)| url + i)
            .find(|&semi| matches!(requirement.as_bytes()[semi - 1], b' ' | b'\t')),
        _ => requirement.find(';'),
    }?;
    Some(&requirement[at + 1..])
}

/// The strings of an array value, or the string itself.
fn strings(value: Option<&Value>) -> impl Iterator<Item = &str> {
    let (one, many) = match value {
        Some(Value::String(s)) => (Some(s.as_str()), None),
        Some(Value::Array(items)) => (None, Some(items.iter().filter_map(Value::as_str))),
        _ => (None, None),
    };
    one.into_iter().chain(many.into_iter().flatten())
}

/// The entries of a table value.
fn table_entries(value: Option<&Value>) -> impl Iterator<Item = (&String, &Value)> {
    value.and_then(Value::as_table).into_iter().flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distribution_names_and_requirements() {
        for (name, normalized) in [
            ("requests", "requests"),
            ("Typing_Extensions", "typing-extensions"),
            ("zope.interface", "zope-interface"),
            ("a__b--c", "a-b-c"),
        ] {
            assert_eq!(normalize_distribution(name), normalized);
        }
        for (requirement, name) in [
            ("requests", Some("requests")),
            (
                "requests[socks] >= 2; python_version < '3.12'",
                Some("requests"),
            ),
            (" PyYAML>=6", Some("pyyaml")),
            ("pkg @ https://example.com/pkg.whl", Some("pkg")),
            ("@ nothing", None),
            ("", None),
        ] {
            assert_eq!(
                requirement_name(requirement).as_deref(),
                name,
                "{requirement}"
            );
        }
        for (reference, target) in [
            ("pkg.cli:main", Some(("pkg.cli", Some("main")))),
            ("pkg.cli", Some(("pkg.cli", None))),
            ("pkg.cli:main [extra]", Some(("pkg.cli", Some("main")))),
            ("pkg.cli:App.run", Some(("pkg.cli", Some("App.run")))),
            ("pkg.cli:", Some(("pkg.cli", None))),
            (":main", None),
        ] {
            let got = entry_point_target(reference);
            let got = (got.as_ref()).map(|(m, o)| (m.as_str(), o.as_deref()));
            assert_eq!(got, target, "{reference}");
        }
    }

    #[test]
    fn markers_split_from_requirements() {
        for (requirement, marker) in [
            ("requests", None),
            (
                "requests>=2; python_version < '3.12'",
                Some(" python_version < '3.12'"),
            ),
            ("pkg @ https://example.com/a;b.whl", None),
            (
                "pkg @ https://example.com/a;b.whl ; python_version < '3'",
                Some(" python_version < '3'"),
            ),
            ("pkg ; python_version < '3'", Some(" python_version < '3'")),
        ] {
            assert_eq!(requirement_marker(requirement), marker, "{requirement}");
        }
    }

    #[test]
    fn requirements_whose_marker_never_holds_are_not_declared() {
        let parse = |text: &str| Declared::of(&toml::from_str::<Table>(text).unwrap()).unwrap();
        let declared = parse(
            r#"
[project]
name = "acme"
requires-python = ">=3.12"
dependencies = ["typing-extensions; python_version < '3.12'", "tomli; python_version < '3.11' and sys_platform == 'win32'", "colorama; sys_platform == 'win32'", "six"]
[project.optional-dependencies]
old = ["tomli; python_version < '3.11'"]
[dependency-groups]
dev = ["typing-extensions", "exceptiongroup; python_version < '3.11'"]
"#,
        );
        let names = |set: &BTreeSet<String>| set.iter().cloned().collect::<Vec<_>>();
        assert_eq!(names(&declared.dependencies), ["colorama", "six"]);
        assert!(declared.extras["old"].is_empty());
        assert_eq!(names(&declared.groups["dev"]), ["typing-extensions"]);
        let declared =
            parse("[project]\nname = \"a\"\ndependencies = [\"x; python_version < '3.12'\"]\n");
        assert_eq!(names(&declared.dependencies), ["x"]);
    }

    #[test]
    fn declarations_of_pyproject_tables() {
        let set = |names: &[&str]| {
            names
                .iter()
                .map(|n| (*n).to_owned())
                .collect::<BTreeSet<_>>()
        };
        let parse = |text: &str| Declared::of(&toml::from_str::<Table>(text).unwrap());
        assert_eq!(parse("[tool.ruff]\nline-length = 1\n"), None);
        let declared = parse(
            r#"
[project]
name = "acme"
dependencies = ["requests>=2", "PyYAML; sys_platform != 'win32'"]
dynamic = ["version"]
[project.optional-dependencies]
Fast = ["orjson"]
[project.scripts]
acme = "acme.cli:main"
[project.gui-scripts]
acme-gui = "acme.gui"
[project.entry-points."acme.plugins"]
csv = "acme.plugins.csv:Plugin"
broken = 1
[dependency-groups]
test = ["pytest", {include-group = "lint"}, {include-group = "test"}, 1]
lint = ["ruff"]
all = [{include-group = "test"}, {include-group = "Lint"}, {include-group = "missing"}]
[tool.uv]
dev-dependencies = ["ipython"]
build-backend = { module-name = "acme" }
[tool.pdm.dev-dependencies]
docs = ["mkdocs"]
[tool.setuptools]
packages = ["acme_tools", "acme_extra"]
[tool.hatch.build.targets.wheel]
packages = ["src/acme_hatch/", "plain"]
"#,
        )
        .unwrap();
        assert_eq!(declared.dependencies, set(&["requests", "pyyaml"]));
        assert_eq!(
            declared.extras,
            BTreeMap::from([("fast".to_owned(), set(&["orjson"]))])
        );
        assert_eq!(
            declared.groups,
            BTreeMap::from([
                ("all".to_owned(), set(&["pytest", "ruff"])),
                ("dev".to_owned(), set(&["ipython"])),
                ("docs".to_owned(), set(&["mkdocs"])),
                ("lint".to_owned(), set(&["ruff"])),
                ("test".to_owned(), set(&["pytest", "ruff"])),
            ])
        );
        assert_eq!(declared.dynamic, set(&["version"]));
        let points: Vec<(&str, &str, &str, Option<&str>)> = (declared.entry_points.iter())
            .map(|p| {
                let object = p.object.as_deref();
                (p.group.as_str(), p.name.as_str(), p.module.as_str(), object)
            })
            .collect();
        assert_eq!(
            points,
            vec![
                ("console_scripts", "acme", "acme.cli", Some("main")),
                ("gui_scripts", "acme-gui", "acme.gui", None),
                ("acme.plugins", "csv", "acme.plugins.csv", Some("Plugin")),
            ]
        );
        assert_eq!(
            declared.packages,
            set(&["acme", "acme_extra", "acme_hatch", "acme_tools", "plain"])
        );
        let poetry = parse(
            r#"
[tool.poetry]
name = "acme"
packages = [{include = "acme"}]
[tool.poetry.dependencies]
python = "^3.11"
Requests = "^2"
uvloop = {version = "*", optional = true}
[tool.poetry.extras]
speed = ["uvloop"]
[tool.poetry.dev-dependencies]
pytest = "*"
[tool.poetry.group.lint.dependencies]
ruff = "*"
[tool.poetry.scripts]
acme = "acme.cli:main"
other = {callable = "acme.other:run"}
"#,
        )
        .unwrap();
        assert_eq!(poetry.dependencies, set(&["requests"]));
        assert_eq!(
            poetry.extras,
            BTreeMap::from([("speed".to_owned(), set(&["uvloop"]))])
        );
        assert_eq!(
            poetry.groups,
            BTreeMap::from([
                ("dev".to_owned(), set(&["pytest"])),
                ("lint".to_owned(), set(&["ruff"])),
            ])
        );
        let modules: Vec<&str> = poetry
            .entry_points
            .iter()
            .map(|p| p.module.as_str())
            .collect();
        assert_eq!(modules, vec!["acme.cli", "acme.other"]);
    }
}
