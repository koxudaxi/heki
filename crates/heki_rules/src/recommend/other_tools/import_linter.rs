//! The contracts of import-linter as import boundaries (docs/contracts/migrating.md, "From
//! import-linter"). Where heki has no key that says exactly the same, the table checks more: a
//! contract that would check less is not converted.

use super::{Fault, Packages, within};
use heki_env::ini::{Section, configparser_sections};
use heki_env::problem::line_column;
use heki_env::{ImportBoundaryRule, ImportExclusion, UnusedAllowances, settings_files};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

pub(super) const TOOL: &str = "import-linter";
/// The command that checks its contracts.
pub(super) const COMMAND: &str = "lint-imports";

/// The files import-linter looks for its configuration in, in its order: it takes the first that
/// has one.
pub(super) const FILES: [&str; 4] = [
    "setup.cfg",
    ".importlinter",
    "pyproject.toml",
    "importlinter.toml",
];

/// The section, or the table below `tool`, that holds the configuration.
const SECTION: &str = "importlinter";

/// Two names import-linter renamed: it still reads the old ones.
const RENAMED: [(&str, &str); 2] = [
    ("ignore_imports", "ignored_imports"),
    (
        "unmatched_ignore_imports_alerting",
        "unmatched_ignored_imports_alerting",
    ),
];

/// The options of every contract heki converts. One that is neither here nor among those of its
/// type may change what the contract says.
const OPTIONS: [&str; 6] = [
    "id",
    "name",
    "type",
    "ignored_imports",
    "unmatched_ignored_imports_alerting",
    "broken_contract_guidance",
];

/// The keys of a section or a table, each with its values: the lines of an ini value, the items
/// of a TOML array, or the one value.
#[derive(Debug, Default)]
struct Options(BTreeMap<String, Vec<String>>);

impl Options {
    fn of_section(section: &Section) -> Result<Self, Fault> {
        let options = section.interpolated().map(Self::new);
        options.map_err(|why| Fault { line: None, why })
    }

    fn of_table(table: &toml::Table) -> Self {
        let text = |value: &toml::Value| match value.as_str() {
            Some(text) => text.to_owned(),
            None => value.to_string(),
        };
        let values = |value: &toml::Value| match value {
            toml::Value::Array(items) => items.iter().map(text).collect(),
            value => vec![text(value)],
        };
        Self::new(table.iter().map(|(k, v)| (k.clone(), values(v))))
    }

    fn new(options: impl IntoIterator<Item = (String, Vec<String>)>) -> Self {
        let renamed = |key: String| match RENAMED.iter().find(|(old, _)| *old == key) {
            Some((_, new)) => (*new).to_owned(),
            None => key,
        };
        let filled = |values: Vec<String>| {
            let values = values.iter().map(|v| v.trim());
            values
                .filter(|v| !v.is_empty())
                .map(str::to_owned)
                .collect()
        };
        let options = options.into_iter();
        Self(options.map(|(k, v)| (renamed(k), filled(v))).collect())
    }

    fn all(&self, key: &str) -> &[String] {
        self.0.get(key).map_or(&[], Vec::as_slice)
    }

    fn one(&self, key: &str) -> Option<&str> {
        self.all(key).first().map(String::as_str)
    }

    fn is(&self, key: &str, value: &str) -> bool {
        self.one(key).is_some_and(|v| v.eq_ignore_ascii_case(value))
    }
}

/// The configuration of import-linter in one file.
#[derive(Debug)]
pub(in super::super) struct Configured {
    pub(super) file: &'static str,
    /// The packages whose imports it follows.
    roots: Vec<String>,
    session: Options,
    pub(super) contracts: Vec<Contract>,
}

/// A contract as the file writes it.
#[derive(Debug)]
pub(super) struct Contract(Options);

/// The configuration the file `file` at `path` holds, `None` without one.
pub(super) fn read(path: &Path, file: &'static str) -> Result<Option<Configured>, Fault> {
    let fault = |line, why| Fault { line, why };
    if !settings_files::is_file(path) {
        return Ok(None);
    }
    let text = settings_files::read(path).map_err(|e| fault(None, e.to_string()))?;
    let found = if file.ends_with(".toml") {
        of_toml(&text, file)?
    } else {
        of_ini(&text)?
    };
    let Some((session, contracts)) = found else {
        return Ok(None);
    };
    let several = session.0.contains_key("root_packages");
    let roots = session.all(["root_package", "root_packages"][usize::from(several)]);
    if roots.is_empty() {
        let why = "it sets no `root_package` or `root_packages`";
        return Err(fault(None, why.to_owned()));
    }
    Ok(Some(Configured {
        file,
        roots: roots.to_vec(),
        session,
        contracts: contracts.into_iter().map(Contract).collect(),
    }))
}

/// The options of the tool, and of each of its contracts.
type Read = Option<(Options, Vec<Options>)>;

fn of_ini(text: &str) -> Result<Read, Fault> {
    // A `setup.cfg` that is about other tools alone is not this tool's to judge.
    if !text.contains(SECTION) {
        return Ok(None);
    }
    let sections = configparser_sections(text).map_err(|fault| Fault {
        line: Some(fault.line),
        why: fault.why,
    })?;
    let mut session = None;
    let mut contracts = Vec::new();
    for section in sections {
        if section.name == SECTION {
            session = Some(Options::of_section(&section)?);
        } else if (section.name.strip_prefix(SECTION)).is_some_and(|rest| rest.starts_with(':')) {
            contracts.push(Options::of_section(&section)?);
        }
    }
    Ok(session.map(|session| (session, contracts)))
}

fn of_toml(text: &str, file: &str) -> Result<Read, Fault> {
    let table: toml::Table = toml::from_str(text).map_err(|e| Fault {
        line: e.span().map(|s| line_column(text, s.start).0),
        why: e.message().trim().replace('\n', "; "),
    })?;
    let of_tool = (table.get("tool")).and_then(|tool| tool.get(SECTION)?.as_table());
    // A file of its own may hold the keys at the top.
    let flat = file != "pyproject.toml"
        && ["root_package", "root_packages"].map(|key| table.contains_key(key)) != [false; 2];
    let tool = of_tool.or_else(|| flat.then_some(&table));
    let Some(tool) = tool.filter(|tool| !tool.is_empty()) else {
        return Ok(None);
    };
    let contracts = tool.get("contracts").map_or(Some(Vec::new()), |contracts| {
        let of_table = |contract: &toml::Value| contract.as_table().map(Options::of_table);
        contracts.as_array()?.iter().map(of_table).collect()
    });
    let contracts = contracts.ok_or_else(|| Fault {
        line: None,
        why: "`contracts` is no array of tables".to_owned(),
    })?;
    Ok(Some((Options::of_table(tool), contracts)))
}

/// What names the modules of a contract: its file, and the packages heki finds.
type Names<'c> = (&'c Configured, &'c Packages);

/// The pattern of the package or the file `module` with everything below it.
fn package(module: &str) -> String {
    format!("{module}.*")
}

/// The `exclude` entry that accepts the imports of `imported` by `importer`.
fn pair(importer: String, imported: String) -> ImportExclusion {
    let sides = [("importer", importer), ("imported", imported)];
    let table = sides.map(|(key, side)| (key.to_owned(), toml::Value::String(side)));
    let table = toml::Value::Table(toml::Table::from_iter(table));
    table.try_into().expect("a pair table has two sides")
}

/// Why no `exclude` says that the imports inside each of `packages` are fine and those between
/// them are not: one is inside another.
fn nested<'m>(packages: impl IntoIterator<Item = &'m String>) -> Result<(), String> {
    // Sorted, a package comes before those inside it.
    let sorted: BTreeSet<&String> = packages.into_iter().collect();
    for (i, inner) in sorted.iter().enumerate() {
        if let Some(outer) = sorted.iter().take(i).find(|outer| within(inner, outer)) {
            return Err(format!("`{inner}` is inside `{outer}`"));
        }
    }
    Ok(())
}

impl Contract {
    pub(super) fn name(&self) -> &str {
        self.0.one("name").unwrap_or("a contract without a name")
    }

    /// The contract as an import boundary without a name, or why it is none.
    pub(super) fn boundary(&self, names: Names<'_>) -> Result<ImportBoundaryRule, String> {
        let (configured, _) = names;
        let options = &self.0;
        let kind = options.one("type").unwrap_or("no type");
        let mut own_types = configured.session.all("contract_types").iter();
        if own_types.any(|own| own.split(':').next().map(str::trim) == Some(kind)) {
            return Err(format!("{kind}; the project defines this type itself"));
        }
        let (rule, own): (_, &[&str]) = match kind {
            "forbidden" => (
                self.forbidden(names),
                &[
                    "source_modules",
                    "forbidden_modules",
                    "allowed_imports",
                    "allow_indirect_imports",
                    "as_packages",
                ],
            ),
            "protected" => (
                self.protected(names),
                &["protected_modules", "allowed_importers", "as_packages"],
            ),
            "private_modules" => (
                Ok(ImportBoundaryRule {
                    importers: Some(configured.packages()),
                    forbid_imports: vec!["<private>".to_owned()],
                    ..ImportBoundaryRule::default()
                }),
                &[],
            ),
            "acyclic_siblings" => {
                return Err("acyclic_siblings; IMP101 reports import cycles".to_owned());
            }
            "layers" | "independence" => return Err(format!("{kind}; not supported yet")),
            _ => return Err(format!("{kind}; heki does not know this contract type")),
        };
        let known = |key: &&String| OPTIONS.contains(&key.as_str()) || own.contains(&key.as_str());
        if let Some(key) = options.0.keys().find(|key| !known(key)) {
            return Err(format!("heki has no key for `{key}`"));
        }
        let lists = options
            .0
            .iter()
            .filter(|(key, _)| own.contains(&key.as_str()) || key.as_str() == "ignored_imports");
        for entry in lists.flat_map(|(_, v)| v) {
            if entry.contains('*') {
                return Err(format!("the wildcard in `{entry}`; not supported yet"));
            }
            if !crate::names_module_literally(entry) {
                return Err(format!("`{entry}` names no module"));
            }
        }
        self.with_exceptions(rule?, names)
    }

    /// Each source module may not reach a forbidden one. Where the two overlap, the imports
    /// inside the inner package are fine.
    fn forbidden(&self, names: Names<'_>) -> Result<ImportBoundaryRule, String> {
        let packages = self.as_packages();
        let sources = self.required("source_modules")?;
        let forbidden = self.required("forbidden_modules")?;
        let inner: BTreeSet<&String> = (sources.iter())
            .flat_map(|source| forbidden.iter().map(move |other| (source, other)))
            .filter(|(source, other)| within(source, other) || within(other, source))
            .map(|(source, other)| if within(other, source) { other } else { source })
            .filter(|_| packages)
            .collect();
        nested(inner.iter().copied())?;
        let patterns = |modules: &[String]| self.patterns(modules, names);
        let direct = self.0.is("allow_indirect_imports", "true");
        Ok(ImportBoundaryRule {
            importers: Some(patterns(sources)),
            exclude: inner.iter().map(|m| pair(package(m), package(m))).collect(),
            forbid_imports: patterns(forbidden),
            reach: (!direct).then(|| "all".to_owned()),
            ..ImportBoundaryRule::default()
        })
    }

    /// Only the allowed importers and the modules inside a protected package import it.
    fn protected(&self, names: Names<'_>) -> Result<ImportBoundaryRule, String> {
        let protected = self.required("protected_modules")?;
        nested(protected)?;
        if !self.0.0.contains_key("allowed_importers") {
            return Err("it sets no `allowed_importers`".to_owned());
        }
        let patterns = self.patterns(protected, names);
        let allowed = self.patterns(self.0.all("allowed_importers"), names);
        // Of several protected packages, one may not import another.
        let inside: Vec<ImportExclusion> = match patterns.as_slice() {
            [one] => vec![ImportExclusion::Importers(one.clone())],
            several => (several.iter())
                .map(|p| pair(p.clone(), p.clone()))
                .collect(),
        };
        let allowed = allowed.into_iter().map(ImportExclusion::Importers);
        Ok(ImportBoundaryRule {
            importers: Some(names.0.packages()),
            exclude: inside.into_iter().chain(allowed).collect(),
            forbid_imports: patterns,
            ..ImportBoundaryRule::default()
        })
    }

    /// `rule` with what every type of contract takes: the imports it leaves out, and its text.
    fn with_exceptions(
        &self,
        mut rule: ImportBoundaryRule,
        (configured, packages): Names<'_>,
    ) -> Result<ImportBoundaryRule, String> {
        let side = |module: &str| configured.alone(module, packages);
        let accepted = |entry: &String| -> Result<ImportExclusion, String> {
            let (importer, imported) =
                (entry.split_once("->")).ok_or_else(|| format!("`{entry}` names no import"))?;
            Ok(pair(side(importer.trim()), side(imported.trim())))
        };
        let ignored = self.0.all("ignored_imports");
        // The key judges every entry of `exclude`, and only an ignored import has to be there.
        let judged = rule.exclude.is_empty() && self.0.all("allowed_imports").is_empty();
        if judged && !ignored.is_empty() {
            rule.unused_allowances = match self.0.one("unmatched_ignored_imports_alerting") {
                Some("none") => None,
                Some("warn") => Some(UnusedAllowances::Warning),
                _ => Some(UnusedAllowances::Error),
            };
        }
        for entry in ignored.iter().chain(self.0.all("allowed_imports")) {
            rule.exclude.push(accepted(entry)?);
        }
        let skips = (configured.session).is("exclude_type_checking_imports", "true");
        rule.type_checking = (!skips).then(|| "report".to_owned());
        let guidance = self.0.all("broken_contract_guidance").iter();
        let words: Vec<&str> = guidance.flat_map(|line| line.split_whitespace()).collect();
        rule.message = (!words.is_empty()).then(|| words.join(" "));
        Ok(rule)
    }

    fn as_packages(&self) -> bool {
        !self.0.is("as_packages", "false")
    }

    fn patterns(&self, modules: &[String], (configured, packages): Names<'_>) -> Vec<String> {
        let with_below = self.as_packages();
        let pattern = |module: &String| match with_below {
            true => package(module),
            false => configured.alone(module, packages),
        };
        modules.iter().map(pattern).collect()
    }

    fn required(&self, key: &str) -> Result<&[String], String> {
        let values = self.0.all(key);
        if values.is_empty() {
            return Err(format!("it sets no `{key}`"));
        }
        Ok(values)
    }
}

impl Configured {
    /// The patterns of the packages whose imports the tool follows.
    fn packages(&self) -> Vec<String> {
        self.roots.iter().map(|root| package(root)).collect()
    }

    /// The pattern of `module` without the modules below it, those a package without any may get
    /// too. The pattern of a file is a glob too: a dotted name alone may also name an object the
    /// package of the file binds to it. A package outside the roots is one module to the tool.
    fn alone(&self, module: &str, packages: &Packages) -> String {
        if packages.contains(module) && self.roots.iter().any(|root| within(module, root)) {
            format!("{module}.__init__")
        } else {
            package(module)
        }
    }
}
