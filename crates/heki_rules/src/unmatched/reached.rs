//! Which modules the entries of the contracts can name code of. A source root gives modules other
//! names, and `heki recommend` leaves out one that renames a module an entry can reach.

use super::{Definition, Key, Listed, Shape, TableOf, judged_keys};
use crate::GLOB_CHARACTERS;
use crate::imp_rules::own_module;
use heki_env::HekiConfig;
use std::collections::BTreeSet;
use std::ops::Bound;

/// Every key of `config` whose entries name project code.
fn keys(config: &HekiConfig) -> Vec<Key<'_>> {
    let mut keys = judged_keys(config, None);
    for (index, table) in config.lambda_parameters.iter().enumerate() {
        let passed_to = std::slice::from_ref(&table.passed_to);
        let lists = [
            ("lambda-parameters.passed-to", passed_to),
            ("lambda-parameters.classes", &table.classes[..]),
        ];
        keys.extend(lists.map(|(context, texts)| Key {
            contract: table.passed_to.clone(),
            index,
            context,
            entries: Listed::Texts(texts),
            shape: Shape::Definition(Definition::Class),
        }));
    }
    keys
}

/// The first entry of a contract of `config` that can name code of a module `modules` names, as a
/// message calls it.
pub(crate) fn first_reaching(config: &HekiConfig, modules: &BTreeSet<&str>) -> Option<String> {
    // The modules a name stands for now say nothing of those a source root would name.
    keys(config.as_written()).iter().find_map(|key| {
        let mut written = key.written().into_iter();
        let entry = written.find(|entry| {
            let package = own_module(entry.text).filter(|_| key.shape == Shape::Package);
            entry.table.map_or_else(
                || reaches(package.unwrap_or(entry.text), modules),
                |table| table.names().iter().any(|text| reaches(text, modules)),
            )
        })?;
        let (text, _) = key.entries.iter()[entry.position];
        let table = match key.kind() {
            "lambda-parameters" => "table",
            _ => "contract",
        };
        Some(format!(
            "`{text}` ({}) of the {} {table} `{}`",
            key.key(),
            key.kind(),
            key.contract
        ))
    })
}

impl<'c> TableOf<'c> {
    /// The names the table selects code by, but for those [`Self::inner`] gives: a table without
    /// `modules` selects code of every module, as `*` does.
    fn names(self) -> Vec<&'c str> {
        let (modules, bases, decorators) = match self {
            // `<tests>` goes by the paths of the files.
            Self::Function(t) if t.tests => return Vec::new(),
            Self::Function(t) => (&t.modules, &t.subclasses_of, &t.decorated_with),
            Self::Class(t, _) => (&t.modules, &t.subclasses_of, &t.decorated_with),
            Self::Names(t) => return t.modules.iter().map(String::as_str).collect(),
            Self::Pair(t) => return vec![t.importer.trim(), t.imported.trim()],
            Self::PassedTo(t) => return vec![&t.passed_to],
            Self::Attribute(..) | Self::Methods(..) | Self::Layer(_) => return Vec::new(),
        };
        let everywhere = modules.is_empty().then_some("*");
        let written = modules.iter().chain(bases).chain(decorators);
        everywhere
            .into_iter()
            .chain(written.map(String::as_str))
            .collect()
    }
}

/// Whether the entry `text` can name code of one of `modules`, by its text before the first
/// wildcard alone: a module below that text, or one that holds what it names.
pub(crate) fn reaches(text: &str, modules: &BTreeSet<&str>) -> bool {
    let stem = match text.find(GLOB_CHARACTERS) {
        Some(at) => text[..at].to_owned(),
        None => format!("{text}."),
    };
    let mut holders = stem.match_indices(['.', ':']).map(|(at, _)| &stem[..at]);
    let mut from_stem = modules.range::<str, _>((Bound::Included(&*stem), Bound::Unbounded));
    holders.any(|module| modules.contains(module))
        || from_stem
            .next()
            .is_some_and(|module| module.starts_with(&stem))
}

#[cfg(test)]
mod tests {
    use super::*;
    use heki_env::ImportBoundaryRule;

    /// The keys of a contract whose values name no code of the project.
    const NAME_NO_CODE: [&str; 22] = [
        "attribution",
        "baseline",
        "deep",
        "fail",
        "forbid",
        "fresh-objects",
        "ignore",
        "message",
        "module-reads",
        "name",
        "own-receiver",
        "owner",
        "parameter",
        "rationale",
        "reach",
        "references",
        "subclasses",
        "targets-call-each-other",
        "test-message",
        "type-checking",
        "unresolved",
        "unused-allowances",
    ];

    /// A key added to a contract table is read here, or listed above.
    #[test]
    fn every_key_that_names_code_is_read() {
        let config = HekiConfig {
            write_owners: vec![Default::default()],
            read_owners: vec![Default::default()],
            call_owners: vec![Default::default()],
            effect_boundaries: vec![Default::default()],
            readonly_returns: vec![Default::default()],
            invalidation: vec![Default::default()],
            import_boundaries: vec![
                Default::default(),
                ImportBoundaryRule {
                    independent: Some(Vec::new()),
                    ..Default::default()
                },
            ],
            walk_mirrors: vec![Default::default()],
            lambda_parameters: vec![Default::default()],
            ..HekiConfig::default()
        };
        let read: BTreeSet<&str> = keys(&config).iter().map(|key| key.context).collect();
        let kinds: BTreeSet<&str> = (read.iter())
            .filter_map(|context| Some(context.split_once('.')?.0))
            .collect();
        assert_eq!(kinds.len(), 9, "{kinds:?}");
        let schema = heki_env::config_schema("config", "");
        for kind in kinds {
            let table = &schema["properties"][kind]["items"]["properties"];
            for key in table.as_object().unwrap().keys() {
                assert_ne!(
                    read.contains(&*format!("{kind}.{key}")),
                    NAME_NO_CODE.contains(&&**key),
                    "{kind}.{key}"
                );
            }
        }
    }

    #[test]
    fn an_entry_reaches_the_modules_its_literal_text_can_spell() {
        for (text, reached, others) in [
            (
                "app.db",
                &["app", "app.db", "app.db.core"][..],
                &["app.dbx", "db"][..],
            ),
            (
                "app.db.*",
                &["app", "app.db", "app.db.core"],
                &["app.dbx", "db"],
            ),
            (
                "app.d*",
                &["app", "app.db", "app.data.x"],
                &["app.api", "appx"],
            ),
            ("app.db:Order.*", &["app", "app.db"], &["app.db.core", "db"]),
            ("app.db.__init__", &["app", "app.db"], &["app.db.core"]),
            ("*.db", &["app", "worker"], &[]),
            ("{app,lib}.db", &["app", "worker"], &[]),
            ("<project>", &[], &["app", "project"]),
            ("Order.status", &[], &["app", "status"]),
        ] {
            let reaches = |module: &&str| reaches(text, &BTreeSet::from([*module]));
            assert!(reached.iter().all(reaches), "{text}");
            assert!(!others.iter().any(reaches), "{text}");
        }
    }
}
