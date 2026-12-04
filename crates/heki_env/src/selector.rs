//! Selector tables: the inline tables a list of classes takes beside its patterns
//! (`{ modules = ["pkg.parser.*"], subclasses-of = ["typing.Protocol"] }`). The keys of one
//! table must all hold, the entries of a list add up, and the entries of a table's `exclude`
//! remove what they select from the table's selection.

use serde::de::{Error as _, value::MapAccessDeserializer};
use serde::{Deserialize, Serialize};

/// What the entries of a list select, which says the keys its tables take.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Class,
}

impl Kind {
    fn word(self) -> &'static str {
        match self {
            Self::Class => "class",
        }
    }
}

/// Every key of a selector table, in the order a table is written out, with the kinds of list
/// whose tables take it.
const KEYS: [(&str, &[&str]); 9] = [
    ("classes", &["function", "attribute"]),
    ("modules", &["class", "function", "module"]),
    ("names", &["class", "function"]),
    ("subclasses-of", &["class", "function"]),
    ("decorated-with", &["class", "function", "attribute"]),
    ("methods", &["function"]),
    ("attributes", &["attribute"]),
    ("key", &["attribute"]),
    ("exclude", &["class", "function", "attribute", "module"]),
];

/// The key whose entries are entries of the table's own list, removed from its selection.
pub(crate) const EXCLUDE: &str = "exclude";

/// The keys of a selector table in which an `@name` entry stands for the entries of a group.
pub(crate) const GROUP_KEYS: [&str; 2] = ["modules", EXCLUDE];

/// The keys of the contracts whose entries are classes, by contract kind.
const CLASS_LISTS: [(&str, &str); 5] = [
    ("write-owners", "universe"),
    ("write-owners", "allowed-protocols"),
    ("write-owners", "forbid-cached-property-on"),
    ("read-owners", "allowed-protocols"),
    ("call-owners", "allowed-protocols"),
];

/// Whether the key `key` of a contract of some kind takes selector tables.
pub(crate) fn takes_tables(key: &str) -> bool {
    CLASS_LISTS.iter().any(|&(_, k)| k == key)
}

/// What the entries of the key `key` of a `contract` table (or its defaults table) select,
/// when it takes selector tables.
pub(crate) fn kind_of(contract: &str, key: &str) -> Option<Kind> {
    (CLASS_LISTS.iter())
        .any(|&(c, k)| c == contract && k == key)
        .then_some(Kind::Class)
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

/// A selector table of a list of classes: the project classes every key of it selects, apart
/// from those its `exclude` entries select. A table selects exactly these: a pattern of the
/// list may take in subclasses, a table takes them through `subclasses-of`.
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

/// The class table `table` writes, or why it is none.
fn class_table(table: &toml::Table) -> Result<ClassTable, String> {
    check_keys(Kind::Class, table)?;
    let globs = |key: &str| -> Result<Vec<String>, String> {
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
    };
    let exclude = match table.get(EXCLUDE).map(toml::Value::as_array) {
        None => Vec::new(),
        Some(Some(items)) if !items.is_empty() => {
            items.iter().map(class_entry).collect::<Result<_, _>>()?
        }
        Some(_) => return Err(format!("`{EXCLUDE}` takes a non-empty list")),
    };
    Ok(ClassTable {
        modules: globs("modules")?,
        names: globs("names")?,
        subclasses_of: globs("subclasses-of")?,
        decorated_with: globs("decorated-with")?,
        exclude,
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

/// Whether `table` is a selector table of a list of `kind`: each of its keys is one such a
/// table takes, and one besides `exclude` selects.
fn check_keys(kind: Kind, table: &toml::Table) -> Result<(), String> {
    let word = kind.word();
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
                return Err(format!(
                    "unknown key `{key}` in a {word} table, which takes {taken}"
                ));
            }
            Some((_, kinds)) if !kinds.contains(&word) => {
                return Err(format!(
                    "a {word} table does not take `{key}`, a key of {} tables; it takes {taken}",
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

/// The groups the `@name` entries of `table` name: in its [`GROUP_KEYS`] lists, and in the
/// tables of its `exclude`.
pub(crate) fn group_references(table: &toml::Table) -> Vec<&str> {
    let mut out = Vec::new();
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
exclude = ["@b", { modules = ["@c"] }]"#,
        );
        assert_eq!(group_references(&t), ["a", "b", "c"]);
    }
}
