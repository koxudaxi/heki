//! The contracts of import-linter as import boundaries (docs/contracts/migrating.md, "From
//! import-linter"). Where heki has no key that says exactly the same, the table checks more: a
//! contract that would check less is not converted.

use super::{
    Contracts, Converted, Fault, Find, Held, Modules, Table, Tool, modules_of, package, toml_table,
    upward, within,
};
use crate::project::Project;
use globset::GlobBuilder;
use heki_env::ini::{Section, configparser_sections};
use heki_env::{ImportBoundaryRule, ImportExclusion, Layer, UnusedAllowances};
use std::collections::{BTreeMap, BTreeSet};

pub(super) static TOOL: Tool = Tool {
    name: "import-linter",
    command: "lint-imports",
    files: &[
        "setup.cfg",
        ".importlinter",
        "pyproject.toml",
        "importlinter.toml",
    ],
    read,
    counts_more: "follows the `__init__.py` of each package an import loads",
    stays: "Not converted",
    upkeep: None,
};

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

/// The most imports one ignored import with a wildcard may be written out as.
const MAX_WRITTEN_OUT: usize = 100;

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
struct Configured {
    /// The packages whose imports it follows.
    roots: Vec<String>,
    session: Options,
    contracts: Vec<Contract>,
}

/// A contract as the file writes it.
#[derive(Debug)]
struct Contract(Options);

fn read(text: &str, file: &str, _: &Find<'_>) -> Result<Option<Held>, Fault> {
    let found = if file.ends_with(".toml") {
        of_toml(text, file)?
    } else {
        of_ini(text)?
    };
    let Some((session, contracts)) = found else {
        return Ok(None);
    };
    let several = session.0.contains_key("root_packages");
    let roots = session.all(["root_package", "root_packages"][usize::from(several)]);
    if roots.is_empty() {
        return Err(Fault {
            line: None,
            why: "it sets no `root_package` or `root_packages`".to_owned(),
        });
    }
    Ok(Some(Box::new(Configured {
        roots: roots.to_vec(),
        session,
        contracts: contracts.into_iter().map(Contract).collect(),
    })))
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
    let table = toml_table(text)?;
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

/// What names the modules of a contract: its file, and the modules heki finds.
type Names<'c> = (&'c Configured, &'c Modules);

/// The `exclude` entry that accepts the imports of `imported` by `importer`.
fn pair(importer: String, imported: String) -> ImportExclusion {
    let sides = [("importer", importer), ("imported", imported)];
    let table = sides.map(|(key, side)| (key.to_owned(), toml::Value::String(side)));
    let table = toml::Value::Table(toml::Table::from_iter(table));
    table.try_into().expect("a pair table has two sides")
}

/// The layer of the modules `patterns` name.
fn layer(patterns: Vec<String>) -> Layer {
    if let [one] = patterns.as_slice() {
        return Layer::Module(one.clone());
    }
    let table = toml::Table::from_iter([("modules".to_owned(), patterns.into())]);
    let layer = toml::Value::Table(table).try_into();
    layer.expect("a table of modules is a layer")
}

/// The table that keeps the modules of each of `layers` from those of the layers above it.
fn ordered(name: String, layers: Vec<Layer>) -> ImportBoundaryRule {
    ImportBoundaryRule {
        name,
        layers: Some(layers),
        reach: Some("all".to_owned()),
        ..ImportBoundaryRule::default()
    }
}

/// The table that keeps the modules of each of `patterns` from those of the others.
fn independent(name: String, patterns: &[String]) -> ImportBoundaryRule {
    let entries = patterns.iter().cloned().map(Layer::Module);
    ImportBoundaryRule {
        name,
        independent: Some(entries.collect()),
        reach: Some("all".to_owned()),
        ..ImportBoundaryRule::default()
    }
}

/// Why no `exclude` says that the imports inside each of `packages` are fine and those between
/// them are not: one is inside another.
fn nested(packages: &BTreeSet<&str>) -> Result<(), String> {
    for inner in packages {
        if let Some(outer) = upward(inner).skip(1).find(|up| packages.contains(up)) {
            return Err(format!("`{inner}` is inside `{outer}`"));
        }
    }
    Ok(())
}

/// Whether `expression` of the tool names a module: `*` is one segment, and `**` one or more.
fn naming(expression: &str) -> impl Fn(&str) -> bool {
    let glob = expression.replace("**.", "*.**.").replace('.', "/");
    let glob = GlobBuilder::new(&glob).literal_separator(true).build();
    let glob = glob
        .expect("names and wildcards are a glob")
        .compile_matcher();
    move |module| glob.is_match(module.replace('.', "/"))
}

/// The packages `expression` names and all below them, as one pattern for each value of `{name}`.
fn for_each_name(expression: &str) -> Result<String, String> {
    if expression.matches('*').count() > 1 {
        return Err(format!("`{expression}`; heki takes one `*` there"));
    }
    Ok(package(&expression.replace('*', "{name}")))
}

impl Contract {
    fn name(&self) -> &str {
        self.0.one("name").unwrap_or("a contract without a name")
    }

    /// What no table says of a contract that has some.
    fn left(&self) -> Option<String> {
        self.0.is("exhaustive", "true").then(|| {
            "its `exhaustive`; `heki inspect --contracts` lists the modules in no layer".to_owned()
        })
    }

    /// The contract as import boundaries, or why it is none. Of several, the name of each says
    /// which part of the contract it is.
    fn boundaries(&self, names: Names<'_>) -> Result<Vec<Table>, String> {
        let (configured, _) = names;
        let options = &self.0;
        let kind = options.one("type").unwrap_or("no type");
        let mut own_types = configured.session.all("contract_types").iter();
        if own_types.any(|own| own.split(':').next().map(str::trim) == Some(kind)) {
            return Err(format!("{kind}; the project defines this type itself"));
        }
        let own: &[&str] = match kind {
            "forbidden" => &[
                "source_modules",
                "forbidden_modules",
                "allowed_imports",
                "allow_indirect_imports",
                "as_packages",
            ],
            "protected" => &["protected_modules", "allowed_importers", "as_packages"],
            "layers" => &["layers", "containers", "exhaustive", "exhaustive_ignores"],
            "independence" => &["modules"],
            "private_modules" => &[],
            "acyclic_siblings" => {
                return Err("acyclic_siblings; IMP101 reports import cycles".to_owned());
            }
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
        for (key, entry) in lists.flat_map(|(k, v)| v.iter().map(move |entry| (k, entry))) {
            let (ends, wildcards): (&[char], &[&str]) = match key.as_str() {
                "layers" => (&['.', '|', ':'], &[]),
                _ => (&['.'], &["*", "**"]),
            };
            let mut segments = entry.split("->").flat_map(|side| side.trim().split(ends));
            if !segments.all(|s| wildcards.contains(&s) || crate::names_module_literally(s)) {
                return Err(format!("`{entry}` names no module"));
            }
        }
        let rules = match kind {
            "forbidden" => vec![self.forbidden(names)?],
            "protected" => vec![self.protected(names)?],
            "layers" => self.layers(names)?,
            "independence" => vec![self.independence()?],
            _ => vec![ImportBoundaryRule {
                importers: Some(configured.packages()),
                forbid_imports: vec!["<private>".to_owned()],
                ..ImportBoundaryRule::default()
            }],
        };
        let alone = rules.len() == 1;
        let rules = rules.into_iter();
        rules
            .map(|rule| self.with_exceptions(rule, alone, names))
            .collect()
    }

    /// Each source module may not reach a forbidden one. Where the two overlap, the imports
    /// inside the inner package are fine.
    fn forbidden(&self, names: Names<'_>) -> Result<ImportBoundaryRule, String> {
        let packages = self.as_packages();
        let sources = self.required("source_modules")?;
        let forbidden = self.required("forbidden_modules")?;
        let [from, to] = [sources, forbidden].map(|list| names.0.named(list, names.1));
        let overlaps = |module: &&str| {
            let within = |outer: &BTreeSet<&str>| upward(module).any(|up| outer.contains(up));
            (from.contains(module) && within(&to)) || (to.contains(module) && within(&from))
        };
        let inner = from.union(&to).copied().filter(|_| packages);
        let inner: BTreeSet<&str> = inner.filter(overlaps).collect();
        nested(&inner)?;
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
        let (configured, modules) = names;
        let named = configured.named(protected, modules);
        nested(&named)?;
        if !self.0.0.contains_key("allowed_importers") {
            return Err("it sets no `allowed_importers`".to_owned());
        }
        let patterns = self.patterns(protected, names);
        let packages = self.as_packages();
        let allowed = self.0.all("allowed_importers").iter();
        let allowed = allowed.flat_map(|m| configured.importers(m, packages, modules));
        // Of several protected packages, one may not import another.
        let inside: Vec<ImportExclusion> = match protected {
            [one] if !one.contains('*') => vec![ImportExclusion::Importers(patterns[0].clone())],
            _ => (named
                .iter()
                .map(|m| configured.pattern(m, packages, modules)))
            .map(|p| pair(p.clone(), p))
            .collect(),
        };
        let allowed = allowed.map(ImportExclusion::Importers);
        Ok(ImportBoundaryRule {
            importers: Some(names.0.packages()),
            exclude: inside.into_iter().chain(allowed).collect(),
            forbid_imports: patterns,
            ..ImportBoundaryRule::default()
        })
    }

    /// No package of a higher layer is imported by a lower one: a table for each container, and
    /// one for each layer whose packages may not import each other.
    fn layers(&self, (_, modules): Names<'_>) -> Result<Vec<ImportBoundaryRule>, String> {
        let layers = self.required("layers")?;
        let containers = self.0.all("containers");
        let above: Vec<String> = match containers {
            [] => vec![String::new()],
            containers => containers.iter().map(|c| format!("{c}.")).collect(),
        };
        let mut rules = Vec::new();
        for above in &above {
            let place = match containers.len() {
                0 | 1 => String::new(),
                _ => format!(" in {}", above.trim_end_matches('.')),
            };
            let (mut held, mut siblings) = (Vec::new(), Vec::new());
            for (i, written) in layers.iter().enumerate() {
                let mut packages = Vec::new();
                for part in written.split(['|', ':']).map(str::trim) {
                    let optional = part.strip_prefix('(').and_then(|p| p.strip_suffix(')'));
                    let module = format!("{above}{}", optional.unwrap_or(part));
                    let named = naming(&module);
                    if optional.is_none() || modules.keys().flat_map(|m| upward(m)).any(named) {
                        packages.push(for_each_name(&module)?);
                    }
                }
                if written.contains('|') && packages.len() > 1 {
                    let name = format!("{place}, layer {}", i + 1);
                    if above.contains('*') {
                        // `independent` keeps the packages of two containers apart too.
                        let layers = packages.iter().cloned().map(Layer::Module);
                        siblings.push(ordered(name.clone(), layers.clone().collect()));
                        siblings.push(ordered(name, layers.rev().collect()));
                    } else {
                        siblings.push(independent(name, &packages));
                    }
                }
                held.extend((!packages.is_empty()).then(|| layer(packages)));
            }
            if held.len() > 1 {
                rules.push(ordered(place, held));
            }
            rules.append(&mut siblings);
        }
        if rules.is_empty() {
            return Err("fewer than two of its layers are there".to_owned());
        }
        Ok(rules)
    }

    /// None of the packages imports another.
    fn independence(&self) -> Result<ImportBoundaryRule, String> {
        let packages = self.required("modules")?;
        if let Some(wild) = packages.iter().find(|m| m.contains('*')) {
            return Err(format!("the wildcard in `{wild}`; not supported yet"));
        }
        if let [one] = packages {
            return Err(format!("it names `{one}` alone"));
        }
        let packages: Vec<String> = packages.iter().map(|m| package(m)).collect();
        Ok(independent(String::new(), &packages))
    }

    /// `rule` with what every type of contract takes: the imports it leaves out, and its text.
    /// `alone` says whether no other table has a part of the contract.
    fn with_exceptions(
        &self,
        mut rule: ImportBoundaryRule,
        alone: bool,
        (configured, modules): Names<'_>,
    ) -> Result<Table, String> {
        let mut unmatched = None;
        let ignored = self.0.all("ignored_imports");
        let allowed = self.0.all("allowed_imports");
        // The key judges every entry of `exclude`, and only an ignored import has to be there.
        let mut judged = alone && rule.exclude.is_empty() && allowed.is_empty();
        for entry in ignored.iter().chain(allowed) {
            let (importer, imported) =
                (entry.split_once("->")).ok_or_else(|| format!("`{entry}` names no import"))?;
            let (importer, imported) = (importer.trim(), imported.trim());
            let there = |side: &str| configured.names_one(side, modules);
            if !(there(importer) && there(imported)) {
                unmatched.get_or_insert_with(|| entry.clone());
                continue;
            }
            let importers = configured.importers(importer, false, modules);
            let imported = configured.imported(imported, modules);
            let count = importers.len() * imported.len();
            if count > MAX_WRITTEN_OUT {
                return Err(format!("`{entry}` stands for {count} imports"));
            }
            judged &= count == 1;
            for importer in &importers {
                let pairs = imported.iter().map(|m| pair(importer.clone(), m.clone()));
                rule.exclude.extend(pairs);
            }
        }
        if judged && !rule.exclude.is_empty() {
            rule.unused_allowances = match self.0.one("unmatched_ignored_imports_alerting") {
                Some("none") => None,
                Some("warn") => Some(UnusedAllowances::Warning),
                _ => Some(UnusedAllowances::Error),
            };
        }
        let skips = (configured.session).is("exclude_type_checking_imports", "true");
        rule.type_checking = (!skips).then(|| "report".to_owned());
        let guidance = self.0.all("broken_contract_guidance").iter();
        let words: Vec<&str> = guidance.flat_map(|line| line.split_whitespace()).collect();
        rule.message = (!words.is_empty()).then(|| words.join(" "));
        Ok((rule, unmatched))
    }

    fn as_packages(&self) -> bool {
        !self.0.is("as_packages", "false")
    }

    fn patterns(&self, expressions: &[String], (configured, modules): Names<'_>) -> Vec<String> {
        let pattern = |m: &String| configured.pattern(m, self.as_packages(), modules);
        expressions.iter().map(pattern).collect()
    }

    fn required(&self, key: &str) -> Result<&[String], String> {
        let values = self.0.all(key);
        if values.is_empty() {
            return Err(format!("it sets no `{key}`"));
        }
        Ok(values)
    }
}

impl Contracts for Configured {
    fn converted(&self, project: &Project) -> Vec<Converted> {
        let modules = modules_of(project);
        let convert = |contract: &Contract| {
            let (rules, left) = match contract.boundaries((self, &modules)) {
                Ok(rules) => (rules, contract.left()),
                Err(why) => (Vec::new(), Some(why)),
            };
            let name = contract.name().to_owned();
            Converted { name, rules, left }
        };
        self.contracts.iter().map(convert).collect()
    }
}

impl Configured {
    /// The patterns of the packages whose imports the tool follows.
    fn packages(&self) -> Vec<String> {
        self.roots.iter().map(|root| package(root)).collect()
    }

    /// Whether the tool follows the imports of `module`.
    fn follows(&self, module: &str) -> bool {
        self.roots.iter().any(|root| within(module, root))
    }

    /// Whether `expression` names a module: one the tool follows, or any outside its packages.
    fn names_one(&self, expression: &str, modules: &Modules) -> bool {
        let expression = [expression.to_owned()];
        let mut named = self.named(&expression, modules).into_iter();
        named.any(|m| !self.follows(m) || modules.contains_key(m))
    }

    /// The modules `expressions` name: one without a wildcard names itself, there or not.
    fn named<'m>(&self, expressions: &'m [String], modules: &'m Modules) -> BTreeSet<&'m str> {
        let named = |expression: &'m String| -> Vec<&str> {
            if !expression.contains('*') {
                return vec![expression];
            }
            let (own, named) = (modules.keys().map(String::as_str), naming(expression));
            own.filter(|m| self.follows(m) && named(m)).collect()
        };
        expressions.iter().flat_map(named).collect()
    }

    /// The pattern of the modules `expression` names, and of those below them if `with_below`. A
    /// `*` takes any number of segments, which is what `**` says: it names more than `*` does. A
    /// file has the pattern of a package, which may get modules below it: a dotted name alone may
    /// also name an object the package of the file binds to it. A package outside the roots is one
    /// module to the tool.
    fn pattern(&self, expression: &str, with_below: bool, modules: &Modules) -> String {
        let glob = expression.replace("**", "*");
        let is_package = modules.get(expression) == Some(&true) && self.follows(expression);
        match glob.strip_suffix('*') {
            Some(above) => format!("{above}?*"),
            None if !with_below && is_package => format!("{glob}.__init__"),
            None if !with_below && glob.contains('*') => glob,
            None => package(&glob),
        }
    }

    /// The patterns of the importers `expression` names, and of no other.
    fn importers(&self, expression: &str, with_below: bool, modules: &Modules) -> Vec<String> {
        let all_below = expression.strip_suffix(".*").filter(|_| with_below);
        if (all_below.unwrap_or(expression).split('.')).any(|segment| segment == "*") {
            return self.written_out(expression, with_below, modules);
        }
        vec![self.pattern(expression, with_below, modules)]
    }

    /// The patterns of the imported modules `expression` names, and of no other: a glob takes the
    /// names that a module defines too.
    fn imported(&self, expression: &str, modules: &Modules) -> Vec<String> {
        match expression.strip_suffix("**") {
            Some("") => vec!["*".to_owned()],
            Some(above) => self.written_out(&format!("{above}*"), true, modules),
            None => self.written_out(expression, false, modules),
        }
    }

    /// A pattern for each module that `expression` names now.
    fn written_out(&self, expression: &str, with_below: bool, modules: &Modules) -> Vec<String> {
        let expressions = [expression.to_owned()];
        let named = self.named(&expressions, modules).into_iter();
        named
            .map(|m| self.pattern(m, with_below, modules))
            .collect()
    }
}
