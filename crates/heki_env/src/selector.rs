//! Selector tables: the inline tables a list of classes or functions takes beside its patterns
//! (`{ modules = ["pkg.parser.*"], subclasses-of = ["typing.Protocol"] }`). The keys of one
//! table must all hold, the entries of a list add up, and the entries of a table's `exclude`
//! remove what they select from the table's selection. An attribute table names members:
//! `{ classes = { modules = ["pkg.*"] }, attributes = "_[!_]*" }`. An import pair table
//! (`{ importer = "pkg.cli", imported = "pkg.db" }`) is the table form of an `ignored-imports`
//! pair. A passed-to table (`{ passed-to = "pkg.passes.PassSpec", parameter = "when" }`) names
//! the functions and lambdas the calls of a callable pass to one of its parameters.

use serde::de::{Error as _, value::MapAccessDeserializer};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// What the entries of a list select, which says the keys its tables take.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Class,
    Function,
    Attribute,
}

impl Kind {
    fn word(self) -> &'static str {
        match self {
            Self::Class => "class",
            Self::Function => "function",
            Self::Attribute => "attribute",
        }
    }
}

/// Every key of a selector table, in the order a table is written out, with the kinds of list
/// whose tables take it.
const KEYS: [(&str, &[&str]); 15] = [
    ("importer", &[PAIR]),
    ("imported", &[PAIR]),
    (PASSED_TO, &[PASSED_TO]),
    (PARAMETER, &[PASSED_TO]),
    ("source", &["function", "attribute"]),
    ("where", &["function", "attribute"]),
    ("classes", &["function", "attribute"]),
    ("modules", &["class", "function", "module"]),
    ("names", &["class", "function"]),
    ("subclasses-of", &["class", "function"]),
    ("decorated-with", &["class"]),
    ("methods", &["function"]),
    ("attributes", &["attribute"]),
    ("key", &["attribute"]),
    ("exclude", &["class", "function", "attribute", "module"]),
];

/// The word of an import pair table in [`KEYS`].
const PAIR: &str = "import pair";

/// The key of a passed-to table naming the callable, and the word of the table in [`KEYS`].
const PASSED_TO: &str = "passed-to";

/// The key of a passed-to table naming the parameter.
const PARAMETER: &str = "parameter";

/// The word of an attribute table in [`KEYS`].
const ATTRIBUTE: &str = "attribute";

/// The word of a function table in [`KEYS`].
const FUNCTION: &str = "function";

/// The keys of the contracts whose entries are pairs of an importing and an imported module
/// pattern, which take an import pair table beside `"importer -> imported"`.
const PAIR_LISTS: [(&str, &str); 1] = [("import-boundaries", "ignored-imports")];

/// The key whose entries are entries of the table's own list, removed from its selection.
pub(crate) const EXCLUDE: &str = "exclude";

/// The keys of a selector table in which an `@name` entry stands for the entries of a group.
pub(crate) const GROUP_KEYS: [&str; 2] = ["modules", EXCLUDE];

/// The key whose value may be a class table, itself with [`GROUP_KEYS`].
pub(crate) const CLASSES: &str = "classes";

/// The keys of the contracts whose entries are classes, by contract kind.
const CLASS_LISTS: [(&str, &str); 3] = [
    ("write-owners", "allowed-protocols"),
    ("read-owners", "allowed-protocols"),
    ("call-owners", "allowed-protocols"),
];

/// The keys of the contracts whose entries are functions, by contract kind.
const FUNCTION_LISTS: [(&str, &str); 10] = [
    ("write-owners", "allowed-writers"),
    ("write-owners", "forbidden-writers"),
    ("read-owners", "allowed-readers"),
    ("read-owners", "forbidden-readers"),
    ("call-owners", "targets"),
    ("call-owners", "allowed-callers"),
    ("call-owners", "forbidden-callers"),
    ("invalidation", "invalidators"),
    ("invalidation", "exempt-writers"),
    ("effect-boundaries", "scopes"),
];

/// The keys of the contracts whose entries are attributes of classes, by contract kind.
const ATTRIBUTE_LISTS: [(&str, &str); 2] =
    [("write-owners", "targets"), ("read-owners", "targets")];

/// Whether the key `key` of a contract of some kind takes selector tables.
pub(crate) fn takes_tables(key: &str) -> bool {
    (CLASS_LISTS.iter())
        .chain(&FUNCTION_LISTS)
        .chain(&ATTRIBUTE_LISTS)
        .chain(&PAIR_LISTS)
        .any(|&(_, k)| k == key)
}

/// Whether the key `key` of a `contract` table (or its defaults table) takes tables: selector
/// tables (and passed-to tables in `scopes`), or import pair tables.
pub(crate) fn takes_tables_in(contract: &str, key: &str) -> bool {
    kind_of(contract, key).is_some() || PAIR_LISTS.contains(&(contract, key))
}

/// Whether the key `key` of a `contract` table takes function tables.
pub fn takes_function_tables(contract: &str, key: &str) -> bool {
    kind_of(contract, key) == Some(Kind::Function)
}

/// What the entries of the key `key` of a `contract` table (or its defaults table) select,
/// when it takes selector tables.
pub(crate) fn kind_of(contract: &str, key: &str) -> Option<Kind> {
    let listed = |lists: &[(&str, &str)]| lists.iter().any(|&(c, k)| c == contract && k == key);
    if listed(&CLASS_LISTS) {
        Some(Kind::Class)
    } else if listed(&FUNCTION_LISTS) {
        Some(Kind::Function)
    } else {
        listed(&ATTRIBUTE_LISTS).then_some(Kind::Attribute)
    }
}

/// An entry of a list of classes: a class pattern, as the list takes it, or a selector table.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, schemars::JsonSchema)]
#[serde(untagged)]
pub enum ClassEntry {
    Pattern(String),
    Table(ClassTable),
}

impl ClassEntry {
    /// The entry as reports and baselines name it: the pattern, or the table in its inline
    /// form.
    pub fn text(&self) -> &str {
        match self {
            Self::Pattern(text) => text,
            Self::Table(table) => &table.text,
        }
    }
}

impl From<&str> for ClassEntry {
    fn from(pattern: &str) -> Self {
        Self::Pattern(pattern.to_owned())
    }
}

impl<'de> Deserialize<'de> for ClassEntry {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Entry;
        impl<'de> serde::de::Visitor<'de> for Entry {
            type Value = ClassEntry;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a class pattern, or a table selecting classes")
            }

            fn visit_str<E: serde::de::Error>(self, pattern: &str) -> Result<Self::Value, E> {
                Ok(ClassEntry::Pattern(pattern.to_owned()))
            }

            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                map: A,
            ) -> Result<Self::Value, A::Error> {
                let table = toml::Table::deserialize(MapAccessDeserializer::new(map))?;
                class_table(&table)
                    .map(ClassEntry::Table)
                    .map_err(A::Error::custom)
            }
        }
        deserializer.deserialize_any(Entry)
    }
}

/// An `ignored-imports` entry: an import pair table, or the arrow shorthand `"importer -> imported"`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, schemars::JsonSchema)]
#[serde(untagged)]
pub enum IgnoredImport {
    Arrow(String),
    Table(PairTable),
}

impl IgnoredImport {
    /// The entry as reports and baselines name it: the arrow, or the table in its inline form.
    pub fn text(&self) -> &str {
        match self {
            Self::Arrow(text) => text,
            Self::Table(table) => &table.text,
        }
    }

    /// The importing and the imported pattern, or `None` when the arrow is missing or a side
    /// is empty.
    pub fn sides(&self) -> Option<(&str, &str)> {
        let (importer, imported) = match self {
            Self::Arrow(text) => text.split_once("->").map(|(a, b)| (a.trim(), b.trim()))?,
            Self::Table(table) => (table.importer.trim(), table.imported.trim()),
        };
        (!importer.is_empty() && !imported.is_empty()).then_some((importer, imported))
    }
}

impl<'de> Deserialize<'de> for IgnoredImport {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Entry;
        impl<'de> serde::de::Visitor<'de> for Entry {
            type Value = IgnoredImport;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a table with `importer` and `imported`, or the shorthand `\"importer -> imported\"`")
            }

            fn visit_str<E: serde::de::Error>(self, pair: &str) -> Result<Self::Value, E> {
                Ok(IgnoredImport::Arrow(pair.to_owned()))
            }

            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                map: A,
            ) -> Result<Self::Value, A::Error> {
                let table = toml::Table::deserialize(MapAccessDeserializer::new(map))?;
                pair_table(&table)
                    .map(IgnoredImport::Table)
                    .map_err(A::Error::custom)
            }
        }
        deserializer.deserialize_any(Entry)
    }
}

/// An import pair table: the imports of the modules `importer` matches of what `imported`
/// matches.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, schemars::JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct PairTable {
    /// The importing modules: a module name or a glob.
    pub importer: String,
    /// The imported modules: a module name, a glob, a group, or a name of a module
    /// (`module:name`).
    pub imported: String,
    /// The table in its inline form ([`written`]).
    #[serde(skip)]
    text: String,
}

/// `table` read as an import pair table: `importer` and `imported`, each a string, and no
/// other key.
fn pair_table(table: &toml::Table) -> Result<PairTable, String> {
    if let Some(key) = (table.keys()).find(|key| *key != "importer" && *key != "imported") {
        return Err(format!(
            "unknown key `{key}` in an import pair table, which takes `importer` and `imported`"
        ));
    }
    let side = |key: &str| match table.get(key) {
        Some(toml::Value::String(text)) => Ok(text.clone()),
        Some(_) => Err(format!(
            "`{key}` of an import pair table is a module pattern, written as a string"
        )),
        None => Err(format!(
            "an import pair table takes both `importer` and `imported`, and this one has no `{key}`"
        )),
    };
    Ok(PairTable {
        importer: side("importer")?,
        imported: side("imported")?,
        text: written(table),
    })
}

/// An entry of the `scopes` of an effect boundary: an entry of a list of functions (a pattern or
/// a function table) naming code, or a passed-to table.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, schemars::JsonSchema)]
#[serde(untagged)]
pub enum ScopeEntry {
    Code(FunctionEntry),
    PassedTo(PassedTo),
}

impl ScopeEntry {
    /// The entry as reports and baselines name it: the pattern, or the table in its inline form.
    pub fn text(&self) -> &str {
        match self {
            Self::Code(entry) => entry.text(),
            Self::PassedTo(table) => &table.text,
        }
    }

    /// The entry naming code, when the entry is one.
    pub fn code(&self) -> Option<&FunctionEntry> {
        match self {
            Self::Code(entry) => Some(entry),
            Self::PassedTo(_) => None,
        }
    }

    /// The passed-to table, when the entry is one.
    pub fn passed_to(&self) -> Option<&PassedTo> {
        match self {
            Self::Code(_) => None,
            Self::PassedTo(table) => Some(table),
        }
    }
}

impl From<&str> for ScopeEntry {
    fn from(pattern: &str) -> Self {
        Self::Code(pattern.into())
    }
}

impl<'de> Deserialize<'de> for ScopeEntry {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Entry;
        impl<'de> serde::de::Visitor<'de> for Entry {
            type Value = ScopeEntry;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(
                    "a function pattern, a table selecting functions, or a table with `passed-to` \
                     and `parameter`",
                )
            }

            fn visit_str<E: serde::de::Error>(self, pattern: &str) -> Result<Self::Value, E> {
                Ok(ScopeEntry::Code(pattern.into()))
            }

            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                map: A,
            ) -> Result<Self::Value, A::Error> {
                let table = toml::Table::deserialize(MapAccessDeserializer::new(map))?;
                if is_passed_to(&table) {
                    passed_to_table(&table).map(ScopeEntry::PassedTo)
                } else {
                    function_table(&table)
                        .map(|table| ScopeEntry::Code(FunctionEntry::Table(Box::new(table))))
                }
                .map_err(A::Error::custom)
            }
        }
        deserializer.deserialize_any(Entry)
    }
}

/// A passed-to table: every function and lambda the calls of the class or function `passed-to`,
/// in any module, pass to its parameter `parameter`, by keyword or at its position.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "kebab-case")]
#[schemars(deny_unknown_fields)]
pub struct PassedTo {
    /// The called class or function by its qualified name: the module that defines it and its
    /// name (`pkg.passes.PassSpec`).
    pub passed_to: String,
    /// The name of the parameter.
    pub parameter: String,
    /// The table in its inline form ([`written`]).
    #[serde(skip)]
    text: String,
}

/// Whether the table of a `scopes` list is a passed-to table: it has `passed-to` or `parameter`,
/// or a key no table takes that is near one of them (`param`, `passed_to`).
pub(crate) fn is_passed_to(table: &toml::Table) -> bool {
    table.keys().any(|key| {
        key == PASSED_TO
            || key == PARAMETER
            || (!KEYS.iter().any(|(known, _)| known == key)
                && !crate::problem::nearest(key, [PASSED_TO, PARAMETER]).is_empty())
    })
}

/// `table` read as a passed-to table: `passed-to` and `parameter`, each a string, and no other
/// key. A key near one of them is taken for it, and any other key names the callable when
/// `passed-to` is missing.
fn passed_to_table(table: &toml::Table) -> Result<PassedTo, String> {
    let taken = "a passed-to table takes `passed-to` and `parameter`";
    if let Some(key) = (table.keys()).find(|key| *key != PASSED_TO && *key != PARAMETER) {
        let near = crate::problem::nearest(key, [PASSED_TO, PARAMETER]);
        let help = match (near.first(), KEYS.iter().find(|(known, _)| known == key)) {
            (Some(near), _) => format!(": did you mean `{near}`?"),
            (None, Some((_, kinds))) => {
                format!(", and `{key}` is a key of {} tables", kinds.join(" and "))
            }
            (None, None) if !table.contains_key(PASSED_TO) => {
                ": name the called class or function with `passed-to`".to_owned()
            }
            (None, None) => String::new(),
        };
        return Err(format!("{taken}, and not `{key}`{help}"));
    }
    let value = |key: &str| match table.get(key) {
        Some(toml::Value::String(text)) => Ok(text.clone()),
        Some(_) => Err(format!(
            "`{key}` of a passed-to table is written as a string"
        )),
        None => Err(format!("{taken}, and this one has no `{key}`")),
    };
    Ok(PassedTo {
        passed_to: value(PASSED_TO)?,
        parameter: value(PARAMETER)?,
        text: written(table),
    })
}

impl PassedTo {
    /// The passed-to table naming the parameter `parameter` of the callable `passed_to`.
    pub fn new(passed_to: &str, parameter: &str) -> Self {
        let table = toml::Table::from_iter([
            (PASSED_TO.to_owned(), toml::Value::from(passed_to)),
            (PARAMETER.to_owned(), toml::Value::from(parameter)),
        ]);
        Self {
            passed_to: passed_to.to_owned(),
            parameter: parameter.to_owned(),
            text: written(&table),
        }
    }
}

/// A selector table of a list of classes: the project classes every key of it selects, apart
/// from those its `exclude` entries select. In a key whose patterns take in subclasses, so do
/// the classes a table selects, before `exclude` applies.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, schemars::JsonSchema)]
#[serde(default, rename_all = "kebab-case")]
#[schemars(
    deny_unknown_fields,
    extend("anyOf" = [
        {"required": ["modules"]},
        {"required": ["names"]},
        {"required": ["subclasses-of"]},
        {"required": ["decorated-with"]},
    ])
)]
pub struct ClassTable {
    /// Module globs (`*` spans dots): the classes defined in one of these modules. An `@name`
    /// entry stands for the entries of a group.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[schemars(length(min = 1))]
    pub modules: Vec<String>,
    /// Qualname globs (`Outer.Inner`, `*Host`, `*.<locals>.*`): the classes whose qualname
    /// inside their module matches one.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[schemars(length(min = 1))]
    pub names: Vec<String>,
    /// Classes by their full dotted name (`typing.Protocol`, `pkg.model.Base`): the project
    /// classes with one of them in their MRO, directly or not, as `issubclass` tells.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[schemars(length(min = 1))]
    pub subclasses_of: Vec<String>,
    /// Decorators by the object they are bound to (`pkg.store.register`), as
    /// `exempt-decorators` names them: the classes carrying one.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[schemars(length(min = 1))]
    pub decorated_with: Vec<String>,
    /// Entries of the list (patterns or tables) whose classes the table leaves out. An
    /// `@name` entry stands for the entries of a group.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[schemars(length(min = 1))]
    pub exclude: Vec<ClassEntry>,
    #[serde(skip)]
    text: String,
}

/// The strings of the list at `key` of `table`, empty when the table has no such key.
fn globs(table: &toml::Table, key: &str) -> Result<Vec<String>, String> {
    let Some(value) = table.get(key) else {
        return Ok(Vec::new());
    };
    let listed = (value.as_array().into_iter().flatten())
        .map(|v| v.as_str().map(str::to_owned))
        .collect::<Option<Vec<String>>>();
    match listed {
        Some(listed) if !listed.is_empty() => Ok(listed),
        _ => Err(format!("`{key}` takes a non-empty list of strings")),
    }
}

/// The entries of the `exclude` of `table`, each read by `entry`.
fn excluded<T>(
    table: &toml::Table,
    entry: fn(&toml::Value) -> Result<T, String>,
) -> Result<Vec<T>, String> {
    match table.get(EXCLUDE).map(toml::Value::as_array) {
        None => Ok(Vec::new()),
        Some(Some(items)) if !items.is_empty() => items.iter().map(entry).collect(),
        Some(_) => Err(format!("`{EXCLUDE}` takes a non-empty list")),
    }
}

/// The class table `table` writes, or why it is none.
fn class_table(table: &toml::Table) -> Result<ClassTable, String> {
    check_keys(Kind::Class, table)?;
    Ok(ClassTable {
        modules: globs(table, "modules")?,
        names: globs(table, "names")?,
        subclasses_of: globs(table, "subclasses-of")?,
        decorated_with: globs(table, "decorated-with")?,
        exclude: excluded(table, class_entry)?,
        text: written(table),
    })
}

/// An entry of a class table's `exclude`.
fn class_entry(value: &toml::Value) -> Result<ClassEntry, String> {
    match value {
        toml::Value::String(pattern) => Ok(ClassEntry::Pattern(pattern.clone())),
        toml::Value::Table(table) => class_table(table).map(ClassEntry::Table),
        _ => Err(format!(
            "an `{EXCLUDE}` entry is a class pattern or a table selecting classes"
        )),
    }
}

/// An entry of a list of functions: a function pattern, as the list takes it, or a selector
/// table.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, schemars::JsonSchema)]
#[serde(untagged)]
pub enum FunctionEntry {
    Pattern(String),
    Table(Box<FunctionTable>),
}

impl FunctionEntry {
    /// The entry as reports and baselines name it: the pattern, or the table in its inline
    /// form.
    pub fn text(&self) -> &str {
        match self {
            Self::Pattern(text) => text,
            Self::Table(table) => &table.text,
        }
    }

    /// The pattern, when the entry is one.
    pub fn pattern(&self) -> Option<&str> {
        match self {
            Self::Pattern(text) => Some(text),
            Self::Table(_) => None,
        }
    }
}

impl From<&str> for FunctionEntry {
    fn from(pattern: &str) -> Self {
        Self::Pattern(pattern.to_owned())
    }
}

impl From<String> for FunctionEntry {
    fn from(pattern: String) -> Self {
        Self::Pattern(pattern)
    }
}

impl PartialEq<&str> for FunctionEntry {
    fn eq(&self, other: &&str) -> bool {
        self.pattern() == Some(*other)
    }
}

impl<'de> Deserialize<'de> for FunctionEntry {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Entry;
        impl<'de> serde::de::Visitor<'de> for Entry {
            type Value = FunctionEntry;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a function pattern, or a table selecting functions")
            }

            fn visit_str<E: serde::de::Error>(self, pattern: &str) -> Result<Self::Value, E> {
                Ok(FunctionEntry::Pattern(pattern.to_owned()))
            }

            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                map: A,
            ) -> Result<Self::Value, A::Error> {
                let table = toml::Table::deserialize(MapAccessDeserializer::new(map))?;
                function_table(&table)
                    .map(|table| FunctionEntry::Table(Box::new(table)))
                    .map_err(A::Error::custom)
            }
        }
        deserializer.deserialize_any(Entry)
    }
}

/// A selector table of a list of functions: the project functions and methods every key of it
/// selects, apart from those its `exclude` entries select.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, schemars::JsonSchema)]
#[serde(default, rename_all = "kebab-case")]
#[schemars(
    deny_unknown_fields,
    extend("anyOf" = [
        {"required": ["modules"]},
        {"required": ["names"]},
        {"required": ["subclasses-of"]},
        {"required": ["classes"]},
        {"required": ["methods"]},
    ])
)]
pub struct FunctionTable {
    /// The methods of these classes: a class pattern (its subclasses included) or a table
    /// selecting classes; in a table reading a `source`, also `{ field = "NAME" }`: the class
    /// each row names in that field, read as a class pattern.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(with = "Option<HoldingClasses>")]
    pub classes: Option<ClassEntry>,
    /// `classes = { field = "NAME" }`, written back in that form (the schema describes both
    /// forms under `classes`).
    #[serde(
        rename = "classes",
        skip_serializing_if = "Option::is_none",
        serialize_with = "field_name"
    )]
    #[schemars(skip)]
    classes_field: Option<String>,
    /// The table of `[sources]` whose rows the table reads: for each row `where` keeps, the
    /// method its `methods = { field = "NAME" }` names, of the classes its `classes` names.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(length(min = 1))]
    pub source: Option<String>,
    /// The rows of `source` the table reads: those whose field holds one of the listed values
    /// (an enum member by its name, as a row names it, or by its last part).
    #[serde(rename = "where", skip_serializing_if = "BTreeMap::is_empty")]
    pub where_: BTreeMap<String, Vec<String>>,
    /// Module globs (`*` spans dots): the functions defined in one of these modules. An `@name`
    /// entry stands for the entries of a group.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[schemars(length(min = 1))]
    pub modules: Vec<String>,
    /// Qualname globs (`run_*`, `Store.*`, `*.<locals>.*`): the functions whose qualname inside
    /// their module matches one.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[schemars(length(min = 1))]
    pub names: Vec<String>,
    /// Classes by their full dotted name (`pkg.model.Base`): the methods of the project classes
    /// with one of them in their MRO, directly or not, as `issubclass` tells.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[schemars(length(min = 1))]
    pub subclasses_of: Vec<String>,
    /// A glob of the method names (`run`, `_[!_]*`): the methods so named; in a table reading
    /// a `source`, `{ field = "NAME" }`: the method each row names in that field.
    #[serde(skip_serializing_if = "Option::is_none")]
    // `minLength` applies to the glob form alone: a validator ignores it on the table form.
    #[schemars(with = "Option<MethodNames>", extend("minLength" = 1))]
    pub methods: Option<String>,
    /// `methods = { field = "NAME" }`, written back in that form.
    #[serde(
        rename = "methods",
        skip_serializing_if = "Option::is_none",
        serialize_with = "field_name"
    )]
    #[schemars(skip)]
    methods_field: Option<String>,
    /// Entries of the list (patterns or tables) whose functions the table leaves out. An
    /// `@name` entry stands for the entries of a group.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[schemars(length(min = 1))]
    pub exclude: Vec<FunctionEntry>,
    #[serde(skip)]
    text: String,
}

impl FunctionTable {
    /// The table selecting the code of `modules` but what the entries of `exclude` select, as
    /// `heki recommend` writes a scope.
    pub fn of_modules(modules: &[String], exclude: &[String]) -> Self {
        let list = |items: &[String]| {
            toml::Value::Array(items.iter().cloned().map(toml::Value::String).collect())
        };
        let mut table = toml::Table::new();
        table.insert("modules".to_owned(), list(modules));
        table.insert(EXCLUDE.to_owned(), list(exclude));
        function_table(&table).expect("a table of modules and exclude entries")
    }

    /// The table in its inline form, as reports and baselines name it.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// The field of a row of `source` naming the classes, when `classes` reads one.
    pub fn classes_field(&self) -> Option<&str> {
        self.classes_field.as_deref()
    }

    /// The field of a row of `source` naming the methods, when `methods` reads one.
    pub fn methods_field(&self) -> Option<&str> {
        self.methods_field.as_deref()
    }
}

// The schema of `methods` in a function table: a glob of method names, or a field of the rows
// of the table's `source`. A plain comment, so the schema describes the key by its field's own
// words.
#[derive(schemars::JsonSchema)]
#[serde(untagged)]
#[allow(dead_code)]
enum MethodNames {
    Glob(String),
    Field(FieldName),
}

/// The function table `table` writes, or why it is none.
fn function_table(table: &toml::Table) -> Result<FunctionTable, String> {
    check_keys(Kind::Function, table)?;
    let (source, where_) = source_keys(table)?;
    let classes_field = row_field(table, CLASSES)?;
    let classes = match classes_field {
        Some(_) => None,
        None => holding_classes(table)?,
    };
    let methods_field = row_field(table, "methods")?;
    let methods = match methods_field {
        Some(_) => None,
        None => member_glob(table, "methods", "method")?,
    };
    if source.is_some() && methods_field.is_none() {
        return Err(
            "a function table reading a source names its methods with `methods = { field = \"NAME\" }`"
                .to_owned(),
        );
    }
    Ok(FunctionTable {
        classes,
        classes_field,
        source,
        where_,
        modules: globs(table, "modules")?,
        names: globs(table, "names")?,
        subclasses_of: globs(table, "subclasses-of")?,
        methods,
        methods_field,
        exclude: excluded(table, function_entry)?,
        text: written(table),
    })
}

/// The `classes` of a member table: a class pattern or a class table.
fn holding_classes(table: &toml::Table) -> Result<Option<ClassEntry>, String> {
    match table.get("classes") {
        None => Ok(None),
        Some(toml::Value::String(pattern)) => Ok(Some(ClassEntry::Pattern(pattern.clone()))),
        Some(toml::Value::Table(inner)) => Ok(Some(ClassEntry::Table(class_table(inner)?))),
        Some(_) => Err("`classes` takes a class pattern or a table selecting classes".to_owned()),
    }
}

/// The glob of member names at `key` of a member table (`methods`).
fn member_glob(table: &toml::Table, key: &str, word: &str) -> Result<Option<String>, String> {
    match table.get(key) {
        None => Ok(None),
        Some(toml::Value::String(glob)) if !glob.is_empty() => Ok(Some(glob.clone())),
        Some(_) => Err(format!("`{key}` takes a glob of {word} names")),
    }
}

/// An entry of a function table's `exclude`.
fn function_entry(value: &toml::Value) -> Result<FunctionEntry, String> {
    match value {
        toml::Value::String(pattern) => Ok(FunctionEntry::Pattern(pattern.clone())),
        toml::Value::Table(table) if table.contains_key("source") => Err(format!(
            "an `{EXCLUDE}` entry takes no `source`; keep the rows it would remove out of the table's `where`"
        )),
        toml::Value::Table(table) => {
            function_table(table).map(|table| FunctionEntry::Table(Box::new(table)))
        }
        _ => Err(format!(
            "an `{EXCLUDE}` entry is a function pattern or a table selecting functions"
        )),
    }
}

/// An entry of a list of attributes (`targets`): a target pattern, as the list takes it
/// (`Class.attr`, `Class.attr["key"]`), or a selector table naming members of classes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, schemars::JsonSchema)]
#[serde(untagged)]
pub enum AttributeEntry {
    Pattern(String),
    Table(Box<AttributeTable>),
}

impl AttributeEntry {
    /// The entry as reports and baselines name it: the pattern, or the table in its inline
    /// form.
    pub fn text(&self) -> &str {
        match self {
            Self::Pattern(text) => text,
            Self::Table(table) => &table.text,
        }
    }

    /// The pattern, when the entry is one.
    pub fn pattern(&self) -> Option<&str> {
        match self {
            Self::Pattern(text) => Some(text),
            Self::Table(_) => None,
        }
    }
}

impl AttributeEntry {
    /// The text naming the member an access on an object of unknown class is matched by: the
    /// pattern, whose last dotted name names it, or the table's `attributes` glob (a class an
    /// unknown receiver may be of is not known, so `classes` and `exclude` cannot apply). A
    /// member named through a string constant is `*`: what the constant holds is known only
    /// with the declarations, so every member is kept for the rules to judge.
    pub fn member_text(&self) -> &str {
        match self {
            Self::Pattern(text) => text,
            Self::Table(table) => match &table.attributes {
                Some(NameText::Constant(_) | NameText::Field(_)) => "*",
                _ => table.attributes_glob().unwrap_or_default(),
            },
        }
    }
}

impl From<&str> for AttributeEntry {
    fn from(pattern: &str) -> Self {
        Self::Pattern(pattern.to_owned())
    }
}

impl From<String> for AttributeEntry {
    fn from(pattern: String) -> Self {
        Self::Pattern(pattern)
    }
}

impl<'de> Deserialize<'de> for AttributeEntry {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Entry;
        impl<'de> serde::de::Visitor<'de> for Entry {
            type Value = AttributeEntry;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("an attribute target, or a table selecting attributes")
            }

            fn visit_str<E: serde::de::Error>(self, pattern: &str) -> Result<Self::Value, E> {
                Ok(AttributeEntry::Pattern(pattern.to_owned()))
            }

            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                map: A,
            ) -> Result<Self::Value, A::Error> {
                let table = toml::Table::deserialize(MapAccessDeserializer::new(map))?;
                attribute_table(&table)
                    .map(|t| AttributeEntry::Table(Box::new(t)))
                    .map_err(A::Error::custom)
            }
        }
        deserializer.deserialize_any(Entry)
    }
}

/// A selector table of a list of attributes: the members named by `attributes` of the classes
/// `classes` selects (their subclasses included, as a `Class.attr` target takes them), apart
/// from those its `exclude` entries select.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, schemars::JsonSchema)]
#[serde(default, rename_all = "kebab-case")]
#[schemars(deny_unknown_fields, extend("required" = ["classes", "attributes"]))]
pub struct AttributeTable {
    /// The classes holding the attributes: a class pattern (its subclasses included) or a
    /// table selecting classes.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(with = "Option<HoldingClasses>")]
    pub classes: Option<ClassEntry>,
    /// `classes = { field = "NAME" }`: the class each row of `source` names in that field,
    /// written back in that form (the schema describes both forms under `classes`).
    #[serde(
        rename = "classes",
        skip_serializing_if = "Option::is_none",
        serialize_with = "field_name"
    )]
    #[schemars(skip)]
    classes_field: Option<String>,
    /// The table of `[sources]` whose rows the table reads: for each row `where` keeps, it
    /// names what its `{ field = "NAME" }` values take from the row.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(length(min = 1))]
    pub source: Option<String>,
    /// The rows of `source` the table reads: those whose value of each field listed is one of
    /// its values, a string, or an enum member by its name. Unset: every row.
    #[serde(rename = "where", skip_serializing_if = "BTreeMap::is_empty")]
    pub where_: BTreeMap<String, Vec<String>>,
    /// A glob of the attribute names (`_cache`, `_[!_]*`): the members so named. Or
    /// `{ attr = "MODULE.NAME" }`: the member named by the text of that string constant of the
    /// code, matched literally. Or `{ field = "NAME" }`: the member each row of `source` names
    /// in that field. Or a list of globs and `{ attr = "MODULE.NAME" }` constants: each names
    /// members as the same table naming it alone would, and is judged by itself.
    #[serde(skip_serializing_if = "Option::is_none")]
    // `minLength` applies to the text form alone: a validator ignores it on the other forms.
    #[schemars(with = "Option<AttributeNames>", extend("minLength" = 1))]
    attributes: Option<NameText>,
    /// The key of the entry the attribute holds, as `Class.attr["key"]` names it: the table
    /// names that entry only. Or `{ attr = "MODULE.NAME" }`: the key that string constant of
    /// the code holds. Or `{ field = "NAME" }`: the key each row of `source` gives in that field.
    #[serde(skip_serializing_if = "Option::is_none")]
    key: Option<NameText>,
    /// Entries of the list (targets or tables) whose attributes the table leaves out. An
    /// `@name` entry stands for the entries of a group.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[schemars(length(min = 1))]
    pub exclude: Vec<AttributeEntry>,
    #[serde(skip)]
    text: String,
}

impl AttributeTable {
    /// The table's `attributes` glob, when it gives one.
    pub fn attributes_glob(&self) -> Option<&str> {
        self.attributes.as_ref().and_then(NameText::written)
    }

    /// The string constant (`MODULE.NAME`) whose text names the table's members, when its
    /// `attributes` names one.
    pub fn attributes_constant(&self) -> Option<&str> {
        self.attributes.as_ref().and_then(NameText::constant)
    }

    /// The key the table's `key` gives as text.
    pub fn key_text(&self) -> Option<&str> {
        self.key.as_ref().and_then(NameText::written)
    }

    /// The string constant (`MODULE.NAME`) whose text is the table's key, when its `key` names
    /// one.
    pub fn key_constant(&self) -> Option<&str> {
        self.key.as_ref().and_then(NameText::constant)
    }

    /// The field of a row of `source` naming the classes, when `classes` reads one.
    pub fn classes_field(&self) -> Option<&str> {
        self.classes_field.as_deref()
    }

    /// The field of a row of `source` naming the members, when `attributes` reads one.
    pub fn attributes_field(&self) -> Option<&str> {
        self.attributes.as_ref().and_then(NameText::field)
    }

    /// The field of a row of `source` giving the key, when `key` reads one.
    pub fn key_field(&self) -> Option<&str> {
        self.key.as_ref().and_then(NameText::field)
    }

    /// Whether the table names an entry's key, in any form.
    pub fn keyed(&self) -> bool {
        self.key.is_some()
    }
}

// The schema of `classes` in an attribute table: a class entry, or a field of the rows of the
// table's `source`. A plain comment, so the schema describes the key by its field's own words.
#[derive(schemars::JsonSchema)]
#[serde(untagged)]
#[allow(dead_code)]
enum HoldingClasses {
    Entry(ClassEntry),
    Field(FieldName),
}

// The schema of `attributes`: a name, or a list of globs and constants (the fold writes the
// table out once for each, [`one_per_attribute`]). A plain comment, so the schema describes the
// key by its field's own words.
#[derive(schemars::JsonSchema)]
#[serde(untagged)]
#[allow(dead_code)]
enum AttributeNames {
    One(NameText),
    Listed(#[schemars(length(min = 1))] Vec<ListedName>),
}

// An entry of a list of `attributes`.
#[derive(schemars::JsonSchema)]
#[serde(untagged)]
#[allow(dead_code)]
enum ListedName {
    Glob(#[schemars(length(min = 1))] String),
    Constant(ConstantName),
}

/// The key of an attribute table naming its members.
const ATTRIBUTES: &str = "attributes";

/// Whether `table`, or a table of its `exclude`, names its members by a list of `attributes`.
pub(crate) fn lists_attributes(table: &toml::Table) -> bool {
    table.get(ATTRIBUTES).is_some_and(toml::Value::is_array)
        || (table
            .get(EXCLUDE)
            .and_then(toml::Value::as_array)
            .into_iter()
            .flatten())
        .filter_map(toml::Value::as_table)
        .any(lists_attributes)
}

/// How many tables [`one_per_attribute`] writes `table` out as.
pub(crate) fn attribute_tables(table: &toml::Table) -> u64 {
    match table.get(ATTRIBUTES) {
        Some(toml::Value::Array(listed)) if !listed.is_empty() => listed.len() as u64,
        _ => 1,
    }
}

/// `table` written out as one table for each entry of its list of `attributes`, each naming
/// that entry alone. A table without a list, or with an empty one (which reading the table
/// refuses), is itself.
pub(crate) fn one_per_attribute(mut table: toml::Table) -> Vec<toml::Table> {
    // Take the list out first, so each table written out copies the other keys only.
    let listed = match table.remove(ATTRIBUTES) {
        Some(toml::Value::Array(listed)) if !listed.is_empty() => listed,
        other => {
            if let Some(value) = other {
                table.insert(ATTRIBUTES.to_owned(), value);
            }
            return vec![table];
        }
    };
    (listed.into_iter())
        .map(|name| {
            let mut one = table.clone();
            one.insert(ATTRIBUTES.to_owned(), name);
            one
        })
        .collect()
}

/// The attribute table `table`, whose `attributes` is the list `listed`, with each entry checked
/// as the table naming it alone. The fold writes those tables out before the contracts are read
/// ([`one_per_attribute`]), so the first stands for the list here.
fn listed_attributes(
    table: &toml::Table,
    listed: &[toml::Value],
) -> Result<AttributeTable, String> {
    let single = |name: &toml::Value| match name {
        toml::Value::String(_) => true,
        toml::Value::Table(inner) => !inner.contains_key("field"),
        _ => false,
    };
    if listed.is_empty() || !listed.iter().all(single) {
        return Err(format!(
            "a list of `{ATTRIBUTES}` holds at least one glob or `{{ attr = \"MODULE.NAME\" }}` constant, and no `{{ field = \"NAME\" }}`, which names the members of a row alone"
        ));
    }
    let mut tables = (one_per_attribute(table.clone()).into_iter()).map(|t| attribute_table(&t));
    let first = tables.next().expect("a list of at least one entry")?;
    tables.try_for_each(|t| t.map(drop))?;
    Ok(first)
}

// A name or key an attribute table gives: as text, or as the text of a string constant of the
// code, `{ attr = "MODULE.NAME" }` (as setuptools' `attr` reads a module's literal). A plain
// comment, so the schema describes each key by its field's own words.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, schemars::JsonSchema)]
#[serde(untagged)]
enum NameText {
    Text(String),
    Constant(ConstantName),
    Field(FieldName),
}

/// `classes_field` written as the table gives it, `{ field = "NAME" }`.
fn field_name<S: serde::Serializer>(field: &Option<String>, s: S) -> Result<S::Ok, S::Error> {
    let field = field.clone().map(|field| FieldName { field });
    field.serialize(s)
}

/// `{ field = "NAME" }`: the value each row of the table's `source` gives in that field, one of
/// the source's `fields`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, schemars::JsonSchema)]
#[schemars(deny_unknown_fields)]
struct FieldName {
    #[schemars(length(min = 1))]
    field: String,
}

/// `{ attr = "MODULE.NAME" }`: a string constant of the code, by its module and name
/// (`pkg.keys.KEY`, `pkg.model.Model.KEY` for a class-level one).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, schemars::JsonSchema)]
#[schemars(deny_unknown_fields)]
struct ConstantName {
    /// The module and name of the constant: a name bound once to a string literal (or
    /// declared `Final`), at module level or as a class's `ClassVar` or `Final`, or a
    /// re-export of one.
    #[schemars(extend("pattern" = r"^[^.]+(\.[^.]+)+$"))]
    attr: String,
}

impl NameText {
    fn written(&self) -> Option<&str> {
        match self {
            Self::Text(text) => Some(text),
            _ => None,
        }
    }

    fn constant(&self) -> Option<&str> {
        match self {
            Self::Constant(constant) => Some(&constant.attr),
            _ => None,
        }
    }

    fn field(&self) -> Option<&str> {
        match self {
            Self::Field(field) => Some(&field.field),
            _ => None,
        }
    }
}

/// The name or key at `key` of an attribute table: a string `text` takes (a glob of member
/// names, an entry's key), or `{ attr = "MODULE.NAME" }`.
fn name_text(
    table: &toml::Table,
    key: &str,
    text: impl Fn(&str) -> bool,
    takes: &str,
) -> Result<Option<NameText>, String> {
    if let Some(field) = row_field(table, key)? {
        return Ok(Some(NameText::Field(FieldName { field })));
    }
    let wrong = || {
        format!(
            "`{key}` takes {takes}, or `{{ attr = \"MODULE.NAME\" }}` naming a string constant of the code"
        )
    };
    match table.get(key) {
        None => Ok(None),
        Some(toml::Value::String(written)) if text(written) => {
            Ok(Some(NameText::Text(written.clone())))
        }
        Some(toml::Value::Table(inner)) if inner.len() == 1 => match inner.get("attr") {
            Some(toml::Value::String(attr)) => {
                if attr.contains('.') && attr.split('.').all(|part| !part.is_empty()) {
                    Ok(Some(NameText::Constant(ConstantName {
                        attr: attr.clone(),
                    })))
                } else {
                    Err(format!(
                        "`attr` names a string constant as `MODULE.NAME`, not `{attr}`"
                    ))
                }
            }
            _ => Err(wrong()),
        },
        Some(_) => Err(wrong()),
    }
}

/// The field `{ field = "NAME" }` at `key` of a table reads from the rows of its `source`, when
/// it is one.
fn row_field(table: &toml::Table, key: &str) -> Result<Option<String>, String> {
    let Some(toml::Value::Table(inner)) = table.get(key) else {
        return Ok(None);
    };
    let Some(field) = inner.get("field") else {
        return Ok(None);
    };
    match (field, inner.len(), table.contains_key("source")) {
        (toml::Value::String(field), 1, true) if !field.is_empty() => Ok(Some(field.clone())),
        (_, _, false) => Err(format!(
            "`{key} = {{ field = ... }}` reads a row of a source; name the source with `source`"
        )),
        _ => Err(format!(
            "`{key} = {{ field = \"NAME\" }}` names one field of the source's `fields`"
        )),
    }
}

/// The `source` of a selector table, and its `where`: the values kept by field.
type SourceKeys = (Option<String>, BTreeMap<String, Vec<String>>);

/// The `source` of a selector table and its `where`, or why they are none.
fn source_keys(table: &toml::Table) -> Result<SourceKeys, String> {
    let source = match table.get("source") {
        None => None,
        Some(toml::Value::String(name)) if !name.is_empty() => Some(name.clone()),
        Some(_) => return Err("`source` names a table of `[sources]`, a string".to_owned()),
    };
    let wrong = || "`where` keeps rows by fields: `{ FIELD = [\"VALUE\", ...] }`".to_owned();
    let mut kept = BTreeMap::new();
    match table.get("where") {
        None => {}
        Some(_) if source.is_none() => {
            return Err("`where` keeps rows of a source; name the source with `source`".to_owned());
        }
        Some(toml::Value::Table(fields)) if !fields.is_empty() => {
            for (field, values) in fields {
                let values = (values.as_array().filter(|v| !v.is_empty()))
                    .and_then(|v| v.iter().map(|v| v.as_str().map(str::to_owned)).collect())
                    .ok_or_else(wrong)?;
                kept.insert(field.clone(), values);
            }
        }
        Some(_) => return Err(wrong()),
    }
    Ok((source, kept))
}

/// The attribute table `table` writes, or why it is none.
fn attribute_table(table: &toml::Table) -> Result<AttributeTable, String> {
    check_keys(Kind::Attribute, table)?;
    if let Some(toml::Value::Array(listed)) = table.get(ATTRIBUTES) {
        return listed_attributes(table, listed);
    }
    let (source, where_) = source_keys(table)?;
    let classes_field = row_field(table, CLASSES)?;
    let classes = match classes_field {
        Some(_) => None,
        None => holding_classes(table)?,
    };
    let glob = |text: &str| !text.is_empty();
    let attributes = name_text(table, "attributes", glob, "a glob of attribute names")?;
    if (classes.is_none() && classes_field.is_none()) || attributes.is_none() {
        return Err(
            "an attribute table names the classes with `classes` and their members with `attributes`; give it both"
                .to_owned(),
        );
    }
    let key = name_text(table, "key", |_| true, "the key of an entry, a string")?;
    Ok(AttributeTable {
        classes,
        classes_field,
        source,
        where_,
        attributes,
        key,
        exclude: excluded(table, attribute_entry)?,
        text: written(table),
    })
}

/// An entry of an attribute table's `exclude`.
fn attribute_entry(value: &toml::Value) -> Result<AttributeEntry, String> {
    match value {
        toml::Value::String(pattern) => Ok(AttributeEntry::Pattern(pattern.clone())),
        toml::Value::Table(table) if table.contains_key("source") => Err(format!(
            "an `{EXCLUDE}` entry takes no `source`; keep the rows it would remove out of the table's `where`"
        )),
        toml::Value::Table(table) => {
            attribute_table(table).map(|t| AttributeEntry::Table(Box::new(t)))
        }
        _ => Err(format!(
            "an `{EXCLUDE}` entry is an attribute target or a table selecting attributes"
        )),
    }
}

/// An entry of a group: a pattern, or a selector table of the kind of list the group's
/// `@name` lands in, checked there.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, schemars::JsonSchema)]
#[serde(untagged)]
pub enum GroupEntry {
    Pattern(String),
    Class(ClassTable),
    Function(FunctionTable),
    Attribute(AttributeTable),
    Pair(PairTable),
}

impl<'de> Deserialize<'de> for GroupEntry {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Entry;
        impl<'de> serde::de::Visitor<'de> for Entry {
            type Value = GroupEntry;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a pattern, or a selector table")
            }

            fn visit_str<E: serde::de::Error>(self, pattern: &str) -> Result<Self::Value, E> {
                Ok(GroupEntry::Pattern(pattern.to_owned()))
            }

            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                map: A,
            ) -> Result<Self::Value, A::Error> {
                let table = toml::Table::deserialize(MapAccessDeserializer::new(map))?;
                match table_kind(&table) {
                    Some(PAIR) => pair_table(&table).map(GroupEntry::Pair),
                    Some(ATTRIBUTE) => attribute_table(&table).map(GroupEntry::Attribute),
                    Some(_) => function_table(&table).map(GroupEntry::Function),
                    None => class_table(&table).map(GroupEntry::Class),
                }
                .map_err(A::Error::custom)
            }
        }
        deserializer.deserialize_any(Entry)
    }
}

/// The kind of list that alone takes the selector table `table` of a group: the kind of a key
/// only that kind's tables take (`classes` among the function keys), else the kind a table of
/// its `exclude` says, as those are entries of the same list. `None` for any other table, which
/// is read as a class table: a key no table takes is reported in a class table's words.
fn table_kind(table: &toml::Table) -> Option<&'static str> {
    let only = |kind: &str, key: &str| {
        let kinds = KEYS.iter().find(|(known, _)| *known == key);
        let only_kind = kinds.is_some_and(|(_, kinds)| {
            !kinds.contains(&"class") && kinds.iter().all(|k| *k == kind)
        });
        only_kind || (kind == FUNCTION && key == CLASSES)
    };
    let own = [PAIR, ATTRIBUTE, FUNCTION]
        .into_iter()
        .find(|kind| table.keys().any(|key| only(kind, key)));
    let mut excluded = (table.get(EXCLUDE).and_then(toml::Value::as_array))
        .into_iter()
        .flatten()
        .filter_map(toml::Value::as_table);
    own.or_else(|| excluded.find_map(table_kind))
}

/// Whether `table` is a selector table of a list of `kind`: each of its keys is one such a
/// table takes, and one besides `exclude` selects.
fn check_keys(kind: Kind, table: &toml::Table) -> Result<(), String> {
    let word = kind.word();
    let a = if kind == Kind::Attribute { "an" } else { "a" };
    let listed = |keep: &dyn Fn(&str) -> bool| -> String {
        let keys = (KEYS.iter()).filter(|(key, kinds)| kinds.contains(&word) && keep(key));
        keys.map(|(key, _)| format!("`{key}`"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let taken = listed(&|_| true);
    let selecting = listed(&|key| key != EXCLUDE);
    for key in table.keys() {
        match KEYS.iter().find(|(known, _)| known == key) {
            None => {
                let near = crate::problem::nearest(
                    key,
                    (KEYS.iter())
                        .filter(|(_, kinds)| kinds.contains(&word))
                        .map(|(k, _)| *k),
                );
                let near =
                    (near.first()).map_or_else(String::new, |n| format!(" (did you mean `{n}`?)"));
                return Err(format!(
                    "unknown key `{key}` in {a} {word} table{near}, which takes {taken}"
                ));
            }
            Some((_, kinds)) if !kinds.contains(&word) => {
                return Err(format!(
                    "{a} {word} table does not take `{key}`, a key of {} tables; it takes {taken}",
                    kinds.join(" and ")
                ));
            }
            Some(_) => {}
        }
    }
    if table.is_empty() {
        return Err(format!(
            "an empty {word} table selects nothing; give it one of {selecting}"
        ));
    }
    if table.keys().all(|key| key == EXCLUDE) {
        return Err(format!(
            "`{EXCLUDE}` alone selects nothing, as it removes from what the other keys of its table select; give the table one of {selecting}"
        ));
    }
    Ok(())
}

/// The groups the `@name` entries of `table` name: in its [`GROUP_KEYS`] lists, in the tables
/// of its `exclude`, and in the class table of its `classes`.
pub(crate) fn group_references(table: &toml::Table) -> Vec<&str> {
    let mut out = Vec::new();
    if let Some(toml::Value::Table(inner)) = table.get(CLASSES) {
        out.extend(group_references(inner));
    }
    for key in GROUP_KEYS {
        for item in table
            .get(key)
            .and_then(toml::Value::as_array)
            .into_iter()
            .flatten()
        {
            match item {
                toml::Value::Table(inner) => out.extend(group_references(inner)),
                item => out.extend(item.as_str().and_then(|text| text.strip_prefix('@'))),
            }
        }
    }
    out
}

/// `table` in its inline form, its keys in [`KEYS`] order: the text reports name it by.
pub(crate) fn written(table: &toml::Table) -> String {
    let mut keys: Vec<&String> = table.keys().collect();
    keys.sort_by_key(|key| KEYS.iter().position(|(known, _)| known == key));
    let fields: Vec<String> = (keys.into_iter())
        .map(|key| format!("{key} = {}", value_form(&table[key])))
        .collect();
    format!("{{ {} }}", fields.join(", "))
}

fn value_form(value: &toml::Value) -> String {
    match value {
        toml::Value::Table(table) => written(table),
        toml::Value::Array(items) => {
            let items: Vec<String> = items.iter().map(value_form).collect();
            format!("[{}]", items.join(", "))
        }
        scalar => scalar.as_str().map_or_else(|| scalar.to_string(), quoted),
    }
}

/// `text` as a TOML basic string.
fn quoted(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(text: &str) -> toml::Table {
        toml::from_str(text).expect("a TOML table")
    }

    #[test]
    fn a_table_is_written_in_key_order() {
        let written = written(&table(
            r#"exclude = [{ names = ["*Host"] }, "pkg.a\"b"]
modules = ["pkg.*"]"#,
        ));
        assert_eq!(
            written,
            r#"{ modules = ["pkg.*"], exclude = [{ names = ["*Host"] }, "pkg.a\"b"] }"#
        );
    }

    #[test]
    fn group_references_reach_the_tables_of_exclude() {
        let t = table(
            r#"modules = ["@a", "pkg"]
exclude = ["@b", { modules = ["@c"] }]
classes = { modules = ["@d"] }"#,
        );
        assert_eq!(group_references(&t), ["d", "a", "b", "c"]);
    }
}

/// `[sources.NAME]`: a table of the code whose rows the entries of contracts read
/// (`{ source = "NAME", where = { kind = ["FACT"] }, classes = { field = "owner" }, ... }`), as
/// setuptools' `attr` reads a literal of a module without running it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "kebab-case")]
#[schemars(deny_unknown_fields, extend("required" = ["table", "fields"]))]
pub struct SourceTable {
    /// The table, by module and name (`pkg.facts.FACTS`): a module-level name bound once to a
    /// tuple, list, or dict display that no module changes in place or binds again.
    #[schemars(extend("pattern" = r"^[^.]+(\.[^.]+)+$"))]
    pub table: String,
    /// The class whose calls are the rows (`pkg.facts.Fact`), each value read by keyword or by
    /// the position the class's constructor binds it to. Unset: the rows are tuple displays,
    /// or the items of a dict display, a key and a value.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(extend("pattern" = r"^[^.]+(\.[^.]+)+$"))]
    pub rows: Option<String>,
    /// The fields of a row the entries may read: parameters of `rows`, or without it the names
    /// of a tuple's items, or of a dict item's key and value, in order.
    #[schemars(length(min = 1), inner(length(min = 1)), extend("uniqueItems" = true))]
    pub fields: Vec<String>,
}

impl<'de> Deserialize<'de> for SourceTable {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let table = toml::Table::deserialize(deserializer)?;
        source_table(&table).map_err(D::Error::custom)
    }
}

/// Whether `text` names something of a module, `MODULE.NAME`.
fn dotted(text: &str) -> bool {
    text.contains('.') && text.split('.').all(|part| !part.is_empty())
}

/// The source `table` writes, or why it is none.
fn source_table(table: &toml::Table) -> Result<SourceTable, String> {
    const TAKEN: &str = "`table`, `rows`, `fields`";
    if let Some(key) = table
        .keys()
        .find(|k| !["table", "rows", "fields"].contains(&k.as_str()))
    {
        return Err(format!(
            "unknown key `{key}` in a source, which takes {TAKEN}"
        ));
    }
    let named = |key: &str| match table.get(key) {
        None => Ok(None),
        Some(toml::Value::String(text)) if dotted(text) => Ok(Some(text.clone())),
        Some(_) => Err(format!(
            "`{key}` names something of a module as `MODULE.NAME`"
        )),
    };
    let Some(name) = named("table")? else {
        return Err("a source names its table with `table`".to_owned());
    };
    let fields: Vec<String> = match table.get("fields") {
        Some(toml::Value::Array(items)) if !items.is_empty() => (items.iter())
            .map(|f| f.as_str().filter(|f| !f.is_empty()).map(str::to_owned))
            .collect::<Option<_>>()
            .ok_or("`fields` lists the names of fields, strings")?,
        _ => return Err("a source lists the fields its rows give with `fields`".to_owned()),
    };
    if let Some(twice) = (fields.iter().enumerate()).find(|(i, f)| fields[..*i].contains(f)) {
        return Err(format!("`fields` lists `{}` twice", twice.1));
    }
    Ok(SourceTable {
        table: name,
        rows: named("rows")?,
        fields,
    })
}
