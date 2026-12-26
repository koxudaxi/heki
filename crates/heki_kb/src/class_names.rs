//! The public names a library gives a class besides the one the catalog lists it by
//! (`kb/ecosystem/class_names.toml`). The analysis keeps each name as the code writes it: only a
//! lookup of a row, and the question which classes derive from a class, take one name for another.

use serde::Deserialize;
use std::collections::BTreeMap;
use std::sync::LazyLock;

pub(crate) const TEXT: &str = include_str!("../../../kb/ecosystem/class_names.toml");

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ClassNames {
    class: String,
    names: Vec<String>,
}

/// Another name of a class -> the name the catalog lists it by.
static LISTED: LazyLock<BTreeMap<String, String>> = LazyLock::new(|| {
    let rows: BTreeMap<String, Vec<ClassNames>> =
        toml::from_str(TEXT).expect("the embedded table of class names parses");
    (rows.into_values().flatten())
        .flat_map(|row| (row.names.into_iter()).map(move |name| (name, row.class.clone())))
        .collect()
});

/// The name the catalog lists the class `name` by, `name` itself without a row.
pub fn listed_class(name: &str) -> &str {
    LISTED.get(name).map_or(name, String::as_str)
}

/// The name the catalog lists `symbol`, a class or a member of one, by where it differs.
pub(crate) fn listed_symbol(symbol: &str) -> Option<String> {
    if let Some(class) = LISTED.get(symbol) {
        return Some(class.clone());
    }
    let (class, member) = symbol.rsplit_once('.')?;
    Some(format!("{}.{member}", LISTED.get(class)?))
}

/// The other names of the class the catalog lists as `class`.
pub(crate) fn names_of(class: &str) -> impl Iterator<Item = &'static str> {
    let names = LISTED.iter().filter(move |(_, of)| *of == class);
    names.map(|(name, _)| name.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::EffectiveEcosystemKb;

    /// Each class has rows by the listed name, and none by another of its names, which would
    /// hide the listed ones.
    #[test]
    fn each_class_has_its_rows_by_one_name() {
        let kb = EffectiveEcosystemKb::load_builtin(&[]).unwrap();
        for (name, class) in LISTED.iter() {
            assert!(kb.rows_of(class).next().is_some(), "{class}");
            assert_eq!(kb.rows_of(name).next(), None, "{name}");
            assert!(!LISTED.contains_key(class), "{class}");
        }
        assert_eq!(listed_class("pathlib.Path"), "pathlib.Path");
    }
}
