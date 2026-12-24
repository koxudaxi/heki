//! What one entry of a contract misses, by the kind of entry it is. An entry that holds a name of
//! its table (`org.{domain}.store.*`) is one to its writer: it misses what it does for every
//! value of the name.

use super::modules::unmatched_layer;
use super::{
    Key, Missing, ProjectNames, Selects, Shape, TableOf, attribute_siblings, judged_keys,
    unmatched_attributes, unmatched_classes, unmatched_functions, unmatched_methods,
    unmatched_names, unmatched_passed_to,
};
use crate::selection::RuleSelection;
use crate::selector::Selection;
use crate::{CheckContext, RuleConfigError};
use heki_env::{HekiConfig, segments};
use rustc_hash::FxHashMap;

/// The names of an entry that name nothing, as [`super::unmatched_names`] gives them.
pub(super) type Unmatched = Vec<(Option<String>, Missing)>;

/// An entry of a key: its text, and the table it is when it is one.
type Entry<'e> = (&'e str, Option<TableOf<'e>>);

/// What an entry that names none of `names_no` names, `unless` it is one the code names at run
/// time.
pub(super) fn none(names_no: &str, unless: Option<&str>, nearest: &[String]) -> String {
    let unless = unless.map(|they| format!(", unless {they} the code names at run time"));
    let (unless, nearest) = (unless.unwrap_or_default(), existing(nearest));
    format!("no {names_no} in the analyzed files{unless}{nearest}")
}

/// The end of a message naming the existing names like an entry, or nothing without one.
fn existing(nearest: &[String]) -> String {
    let quoted: Vec<String> = nearest.iter().map(|n| format!("`{n}`")).collect();
    match quoted.as_slice() {
        [] => String::new(),
        [one] => format!("; {one} exists"),
        [first @ .., last] => format!("; {} or {last} exist", first.join(", ")),
    }
}

/// The judged keys of the contract tables of `config` as written, each with that key of the
/// contracts its table stands for.
pub(super) fn keys_of<'c>(
    config: &'c HekiConfig,
    selection: &RuleSelection,
) -> Vec<(Key<'c>, Vec<Key<'c>>)> {
    let mut made: FxHashMap<(&str, usize), Vec<Key<'c>>> = FxHashMap::default();
    for key in judged_keys(config, Some(selection)) {
        let table = config.sources.written(key.kind(), key.index);
        made.entry((key.context, table)).or_default().push(key);
    }
    (judged_keys(config.as_written(), Some(selection)).into_iter())
        .map(|key| {
            let of_table = made.remove(&(key.context, key.index));
            (key, of_table.unwrap_or_default())
        })
        .collect()
}

/// The names of the entry `own`, the one at `position` of `key`, that name nothing
/// ([`super::unmatched_names`]), listed as `written`, the entry of its table, writes them.
pub(super) fn judge_entry<'a>(
    cx: &CheckContext<'a>,
    names: &mut ProjectNames<'a>,
    key: &Key<'_>,
    position: usize,
    (own, written): (Entry<'_>, Entry<'_>),
) -> Result<Unmatched, RuleConfigError> {
    let context = (key.kind(), key.context);
    let values = cx.config.sources.values(key.kind(), key.index);
    match (own.1, written.1) {
        (Some(TableOf::Class(table, subclasses)), _) => {
            unmatched_classes(cx, &names.classes, key.context, (table, subclasses))
        }
        (Some(TableOf::Function(table)), _) => {
            unmatched_functions(cx, names, key.shape, key.context, table)
        }
        (Some(TableOf::Attribute(entry, table)), _) => {
            let siblings = attribute_siblings(key, cx, (position, table));
            let own = (entry, table);
            unmatched_attributes(cx, names, key.context, own, &siblings)
        }
        (Some(TableOf::Methods(text, table)), _) => {
            unmatched_methods(cx, names, key.context, (text, table))
        }
        (Some(TableOf::PassedTo(to)), _) => Ok(unmatched_passed_to(cx, to, Selects::Passed)),
        (_, Some(TableOf::Names(table))) => {
            unmatched_names(cx, names, key.shape, context, (table.pattern(), values))
        }
        // Judged side by side ([`Shape::ModulePair`]).
        (_, Some(TableOf::Pair(table))) => {
            let pair = format!("{} -> {}", table.importer, table.imported);
            let shape = Shape::ModulePair;
            unmatched_names(cx, names, shape, context, (&pair, values))
        }
        (_, Some(TableOf::Layer(layer))) => unmatched_layer(cx, names, context, (layer, values)),
        _ => unmatched_names(cx, names, key.shape, context, (written.0, values)),
    }
}

/// What the entry at `position` of the key `written`, which holds `name`, misses for every value
/// of the names of its table; `made` is the key in the contract of each value.
pub(super) fn missed_by_all<'a>(
    cx: &CheckContext<'a>,
    names: &mut ProjectNames<'a>,
    (written, made): (&Key<'_>, &[Key<'_>]),
    (position, name): (usize, &str),
) -> Result<Unmatched, RuleConfigError> {
    let entry = written.entries.iter()[position];
    let mut missed: Vec<Unmatched> = Vec::with_capacity(made.len());
    for key in made {
        let own = key.entries.iter()[position];
        let unmatched = judge_entry(cx, names, key, position, (own, entry))?;
        if unmatched.is_empty() {
            return Ok(unmatched);
        }
        missed.push(unmatched);
    }
    let Some(first) = missed.first() else {
        let why = format!("holds `{{{name}}}`, which has no value in the analyzed files");
        return Ok(vec![(None, Missing::because("module", why))]);
    };
    // What `alternative` misses, when it does for every value.
    let of_all = |(alternative, _): &(Option<String>, Missing)| {
        let every: Vec<&Missing> = (missed.iter())
            .map(|one| Some(&one.iter().find(|(a, _)| a == alternative)?.1))
            .collect::<Option<_>>()?;
        let tables: Vec<&Selection> = every.iter().filter_map(|m| m.table.as_ref()).collect();
        let (at, reason, names_something) = match &tables[..] {
            [] => {
                let names_something = every.iter().any(|m| m.names_something);
                (0, every[0].selection.clone(), names_something)
            }
            tables => {
                let (at, why, selects) = Selection::unmatched(tables)?;
                (at, Some(why), selects)
            }
        };
        let values = cx.config.sources.values(written.kind(), made[at].index);
        let named_at_run_time = every.iter().any(|m| m.named_at_run_time);
        let what = match alternative {
            Some(alternative) => format!("lists `{alternative}`, which names"),
            None if names_something => "has a part that names".to_owned(),
            None => "names".to_owned(),
        };
        let names: Vec<String> = values.iter().map(|(n, _)| format!("`{{{n}}}`")).collect();
        let reason = reason.unwrap_or_else(|| {
            let unless = named_at_run_time.then_some("it is one");
            let none = none(&every[at].names_no, unless, &every[at].nearest);
            format!("names {none}")
        });
        let why = format!(
            "{what} nothing for any value of {} (for `{}`: {reason})",
            names.join(" and "),
            segments::listed(values)
        );
        let missing = Missing {
            selection: Some(why),
            named_at_run_time,
            names_something,
            ..every[at].clone()
        };
        Some((alternative.clone(), missing))
    };
    Ok(first.iter().filter_map(of_all).collect())
}
