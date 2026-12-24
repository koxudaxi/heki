//! The `layers` of an import boundary: the entries of the list, and what the rest of the
//! contract must leave out.

use crate::problem::{Docs, Problem};
use crate::selector::{globs, written};
use crate::{ConfigError, HekiConfig, ImportBoundaryRule, Setting};
use serde::de::{Error as _, value::MapAccessDeserializer};
use serde::{Deserialize, Serialize};

/// The key of the module patterns of a table that writes one layer.
const MODULES: &str = "modules";

/// A layer: a module pattern, or a table of the module patterns whose modules are one layer. An
/// `@name` entry is one layer too, the entries of the group.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, schemars::JsonSchema)]
#[serde(untagged)]
pub enum Layer {
    Module(String),
    Modules(LayerTable),
}

/// The module patterns of one layer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, schemars::JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct LayerTable {
    /// Module names and globs. An `@name` entry stands for the entries of a group.
    #[schemars(length(min = 1))]
    pub modules: Vec<String>,
    /// The table in its inline form ([`written`]).
    #[serde(skip)]
    text: String,
}

impl Layer {
    /// The entry as reports name it: the pattern, or the table in its inline form.
    pub fn text(&self) -> &str {
        match self {
            Self::Module(pattern) => pattern,
            Self::Modules(table) => &table.text,
        }
    }

    /// The module patterns of the layer.
    pub fn patterns(&self) -> &[String] {
        match self {
            Self::Module(pattern) => std::slice::from_ref(pattern),
            Self::Modules(table) => &table.modules,
        }
    }
}

impl<'de> Deserialize<'de> for Layer {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Entry;
        impl<'de> serde::de::Visitor<'de> for Entry {
            type Value = Layer;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a module pattern, or a table with `modules`")
            }

            fn visit_str<E: serde::de::Error>(self, pattern: &str) -> Result<Self::Value, E> {
                Ok(Layer::Module(pattern.to_owned()))
            }

            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                map: A,
            ) -> Result<Self::Value, A::Error> {
                let table = toml::Table::deserialize(MapAccessDeserializer::new(map))?;
                (layer_table(&table).map(Layer::Modules)).map_err(A::Error::custom)
            }
        }
        deserializer.deserialize_any(Entry)
    }
}

/// `table` read as the table of one layer, or why it is none.
pub(crate) fn layer_table(table: &toml::Table) -> Result<LayerTable, String> {
    if let Some(key) = table.keys().find(|key| *key != MODULES) {
        return Err(format!(
            "unknown key `{key}` in the table of a layer, which takes `{MODULES}`"
        ));
    }
    let modules = globs(table, MODULES)?;
    if modules.is_empty() {
        return Err(format!("the table of a layer takes `{MODULES}`"));
    }
    Ok(LayerTable {
        modules,
        text: written(table),
    })
}

/// The table that writes the `@name` entry `text` of `layers`: the group is one layer, and not a
/// layer for each of its entries.
pub(crate) fn of_group(text: &str) -> toml::Table {
    let modules = toml::Value::Array(vec![text.into()]);
    toml::Table::from_iter([(MODULES.to_owned(), modules)])
}

/// Why the `layers` of a contract say nothing heki can judge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LayersFault {
    /// The contract sets this key too, which says itself what the layers say.
    Beside(&'static str),
    /// Fewer layers than two.
    Few(usize),
}

impl LayersFault {
    fn of(rule: &ImportBoundaryRule) -> Option<Self> {
        let layers = rule.layers.as_ref()?;
        let beside = [
            ("importers", rule.importers.is_some()),
            ("forbid-imports", !rule.forbid_imports.is_empty()),
            ("entry-packages", !rule.entry_packages.is_empty()),
            ("relative-imports", !rule.relative_imports.is_empty()),
        ];
        (beside.into_iter().find(|(_, set)| *set))
            .map(|(key, _)| Self::Beside(key))
            .or_else(|| (layers.len() < 2).then_some(Self::Few(layers.len())))
    }

    /// The error of the contract `name`, `problem` holding its first line.
    pub(crate) fn explain(self, name: &str, problem: Problem) -> Problem {
        let (help, key) = match self {
            Self::Beside(key) => (
                format!(
                    "`layers` says which modules the contract judges and what they may not \
                     import: remove `{key}`, or write it in a table of its own"
                ),
                key,
            ),
            Self::Few(_) => (
                "list two layers or more, the top one first: `layers = [\"pkg.api.*\", \
                 \"pkg.store.*\"]`"
                    .to_owned(),
                "layers",
            ),
        };
        problem
            .help(help)
            .docs(Docs::ImportBoundaries)
            .setting(Setting {
                table: "import-boundaries".to_owned(),
                entry: Some(name.to_owned()),
                key: Some(key.to_owned()),
                value: None,
            })
    }
}

impl std::fmt::Display for LayersFault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Beside(key) => write!(f, "`{key}` beside `layers`"),
            Self::Few(0) => f.write_str("no layer in `layers`"),
            Self::Few(_) => f.write_str("only one layer in `layers`"),
        }
    }
}

/// The contracts of `config` whose `layers` heki cannot judge.
pub(crate) fn check(config: &HekiConfig) -> Result<(), ConfigError> {
    let fault = (config.import_boundaries.iter())
        .find_map(|rule| Some((LayersFault::of(rule)?, rule.name.clone())));
    fault.map_or(Ok(()), |(fault, name)| {
        Err(ConfigError::Layers { name, fault })
    })
}
