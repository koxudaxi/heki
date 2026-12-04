//! The `<contract>-defaults` tables: keys a contract kind's tables leave out take the value of
//! the defaults table, so a configuration of many tables that repeat one value writes it once.
//!
//! A table's own key wins, and a list is the table's whole or the default's whole, never both.
//! `name` and `targets` identify one contract, and `source` and `entry-sources` say where it is
//! defined: they cannot be defaulted. `lambda-parameters` types what lambda and call-argument
//! scopes select, so only an effect boundary whose `scopes` hold one takes its default
//! ([`takes_default`]). The defaults are folded
//! into the text before the tables are read ([`crate::fold`]), so each reader (a check, `heki
//! inspect`) sees the effective values; a tool that adds a table to the configuration (`heki
//! recommend` trying a candidate) takes them through [`with_defaults`].

use serde::Serialize;
use serde::de::DeserializeOwned;

/// The keys that name one contract of a kind, and where it is defined.
pub(crate) const NOT_DEFAULTED: [&str; 4] = ["name", "targets", "source", "entry-sources"];

/// The suffix of a contract key's defaults table: `call-owners-defaults`.
pub(crate) const SUFFIX: &str = "-defaults";

/// The key of an effect boundary typing what its lambda and call-argument scopes select.
pub(crate) const LAMBDA_PARAMETERS: &str = "lambda-parameters";

/// Whether a table whose effective `scopes` are `scopes` takes the default of `key`: every key
/// but `lambda-parameters`, which only a table with a lambda or call-argument scope
/// ([`crate::LambdaScope`]) takes.
pub(crate) fn takes_default<'s>(key: &str, mut scopes: impl Iterator<Item = &'s str>) -> bool {
    key != LAMBDA_PARAMETERS || scopes.any(|s| crate::LambdaScope::parse(s).is_some())
}

/// `entry`, a contract table written after the configuration was read, with the keys it leaves
/// unset (no value, an empty string or list) taken from `defaults`, as the same table written in
/// the file would take them.
pub fn with_defaults<T: Serialize + DeserializeOwned>(entry: &T, defaults: Option<&T>) -> T {
    let mut table = serde_json::to_value(entry).expect("a contract serializes");
    let defaults = serde_json::to_value(defaults).expect("a contract serializes");
    let own_scopes = Some(&table["scopes"]).filter(|scopes| !is_unset(scopes));
    let scopes = own_scopes.unwrap_or(&defaults["scopes"]).clone();
    let scopes: Vec<String> = serde_json::from_value(scopes).unwrap_or_default();
    for (key, default) in defaults.as_object().into_iter().flatten() {
        if !NOT_DEFAULTED.contains(&key.as_str())
            && is_unset(&table[key])
            && takes_default(key, scopes.iter().map(String::as_str))
        {
            table[key] = default.clone();
        }
    }
    serde_json::from_value(table).expect("a contract reads back what it wrote")
}

fn is_unset(value: &serde_json::Value) -> bool {
    use serde_json::Value;
    match value {
        Value::Null => true,
        Value::String(s) => s.is_empty(),
        Value::Array(items) => items.is_empty(),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::WriteOwnerRule;

    fn rule(f: impl FnOnce(&mut WriteOwnerRule)) -> WriteOwnerRule {
        let mut rule = WriteOwnerRule::default();
        f(&mut rule);
        rule
    }

    #[test]
    fn a_table_added_later_takes_the_keys_it_leaves_unset() {
        let defaults = rule(|r| {
            r.name = "defaults".into();
            r.targets = vec!["Model.fields".into()];
            r.allowed_writers = vec!["a".into()];
            r.message = Some("help".into());
            r.protocol_subclasses = Some(true);
            r.attribution = Some("lexical".into());
        });
        let table = rule(|r| {
            r.name = "own".into();
            r.targets = vec!["Model.items".into()];
            r.allowed_writers = vec!["b".into()];
            r.attribution = Some("call-graph".into());
            r.protocol_subclasses = Some(false);
        });
        // Its own keys stay, a list is not merged, and `name` and `targets` are never taken.
        assert_eq!(
            with_defaults(&table, Some(&defaults)),
            rule(|r| {
                r.name = "own".into();
                r.targets = vec!["Model.items".into()];
                r.allowed_writers = vec!["b".into()];
                r.message = Some("help".into());
                r.attribution = Some("call-graph".into());
                r.protocol_subclasses = Some(false);
            })
        );
        assert_eq!(
            with_defaults(&WriteOwnerRule::default(), Some(&defaults)),
            rule(|r| {
                r.allowed_writers = vec!["a".into()];
                r.message = Some("help".into());
                r.attribution = Some("lexical".into());
                r.protocol_subclasses = Some(true);
            })
        );
        assert_eq!(with_defaults(&table, None), table);
    }
}
