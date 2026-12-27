//! How many definitions the targets of each contract table name in the analyzed files (`heki
//! inspect --contracts`), by the matchers that judge the accesses of them.

use super::modules::ModuleNames;
use super::{ProjectNames, guards_reads};
use crate::mut_rules::{
    ContractTarget, FunctionMatcher, FunctionMatchers, call_definitions, named_part, parse_targets,
    split_item,
};
use crate::unchecked::runs;
use crate::{CheckContext, RuleConfigError};
use heki_env::AttributeEntry;
use rustc_hash::{FxHashMap, FxHashSet};
use std::sync::Arc;

/// The definitions of each contract table, by its kind and its position among those written of
/// the kind.
pub(crate) type Definitions = FxHashMap<(&'static str, usize), u64>;

/// The definitions the owner contracts whose rules run guard: the attributes, items, and module
/// names of `write-owners` and `read-owners` targets, and the functions and classes of
/// `call-owners` targets, each with the names outside the project they name and the code uses.
pub(crate) fn matched_definitions(cx: &CheckContext<'_>) -> Result<Definitions, RuleConfigError> {
    let (config, mut out) = (cx.config, Definitions::default());
    let written = config.as_written();
    let running = |kind: &str, tables: usize| -> Vec<usize> {
        (0..tables)
            .filter(|&table| runs(written, kind, table, cx.selection))
            .collect()
    };
    let mut names = ProjectNames::new(cx);
    let writes: Vec<&[AttributeEntry]> =
        config.write_owners.iter().map(|r| &r.targets[..]).collect();
    let reads: Vec<&[AttributeEntry]> = config.read_owners.iter().map(|r| &r.targets[..]).collect();
    let (writing, reading) = (written.write_owners.len(), written.read_owners.len());
    for (kind, context, lists) in [
        ("write-owners", "write-owners.targets", (writes, writing)),
        ("read-owners", "read-owners.targets", (reads, reading)),
    ] {
        let running = running(kind, lists.1);
        if !running.is_empty() {
            let counts = member_definitions(cx, &mut names, lists, (kind, context))?;
            out.extend((running.into_iter()).map(|table| ((kind, table), counts[table])));
        }
    }
    let kind = "call-owners";
    let running = running(kind, written.call_owners.len());
    if !running.is_empty() {
        let counts = call_definitions(cx, &names.classes, (&names.functions, &names.outside_calls));
        let counts = counts?;
        out.extend((running.into_iter()).map(|table| ((kind, table), counts[table])));
    }
    Ok(out)
}

/// How many attributes, items, and module names the targets of each of the `tables` written name,
/// with the names outside the project among those the code reads or writes. `lists` holds the
/// targets of each contract the tables stand for.
fn member_definitions<'a>(
    cx: &CheckContext<'a>,
    names: &mut ProjectNames<'a>,
    (lists, tables): (Vec<&[AttributeEntry]>, usize),
    (kind, context): (&'static str, &'static str),
) -> Result<Vec<u64>, RuleConfigError> {
    let classes = Arc::clone(&names.classes);
    let mut out = Vec::new();
    let (mut outside, mut owners) = (Vec::new(), Vec::new());
    for table in 0..tables {
        let mut targets = Vec::new();
        for entries in &lists[cx.config.sources.made_of(kind, table)] {
            targets.extend(parse_targets(cx, &classes, entries, kind, context)?);
            // Heki keeps no key of a read of a name outside the project.
            let judged = |text: &&str| !guards_reads(context) || split_item(text).is_none();
            for text in (entries.iter().filter_map(AttributeEntry::pattern)).filter(judged) {
                let text = named_part(text);
                outside.push(FunctionMatcher::outside_names(cx.kb, text, context)?);
                owners.push(table);
            }
        }
        out.push(members_named(cx, names, &targets, guards_reads(context)) as u64);
    }
    let outside = FunctionMatchers::new(outside, context)?;
    let used = if guards_reads(context) {
        &names.outside_reads
    } else {
        &names.outside_writes
    };
    for symbol in used {
        let mut naming: Vec<usize> = (outside.naming_external(symbol).into_iter())
            .map(|m| owners[m])
            .collect();
        naming.dedup();
        naming.into_iter().for_each(|table| out[table] += 1);
    }
    Ok(out)
}

/// The attributes, items, and module names `targets` name. A class has the attributes of its
/// bases: one guarded on several classes is one definition, that of the nearest class declaring it.
fn members_named<'a>(
    cx: &CheckContext<'a>,
    names: &mut ProjectNames<'a>,
    targets: &[ContractTarget],
    with_dict_reads: bool,
) -> usize {
    let mut named: FxHashSet<(&str, &str, Option<&str>)> = FxHashSet::default();
    let mut of_modules: FxHashSet<(&str, &str)> = FxHashSet::default();
    for target in targets {
        let keys = target.keys_told_apart();
        for class in &target.classes {
            if target.names_items() && cx.decls.holds_items(class) {
                named.insert((class, "", target.key()));
                continue;
            }
            let has = names.names_of(cx, class, with_dict_reads);
            for &name in has.names.iter().filter(|n| target.matches_attr(n)) {
                // The key of an entry of the attribute tells a definition apart, not one an
                // `exclude` entry names.
                if (keys.iter()).any(|&key| target.matches_entry(class, name, key)) {
                    named.insert((class, name, target.key()));
                }
            }
        }
        let modules = target
            .namespace_module()
            .map(|part| names.modules_like(part));
        for module in modules.into_iter().flatten() {
            let bound = bound_names(cx, names, module).into_iter();
            of_modules.extend(
                (bound.filter(|name| target.names_module_name(&format!("{module}:{name}"))))
                    .map(|name| (module, name)),
            );
        }
    }
    let mut above: FxHashMap<&str, Vec<String>> = FxHashMap::default();
    let mut declared: FxHashSet<(&str, &str, Option<&str>)> = FxHashSet::default();
    for &(class, name, key) in &named {
        let bases = (above.entry(class)).or_insert_with(|| cx.decls.ancestors_of(class));
        let nearest = std::iter::once(class).chain(bases.iter().map(String::as_str));
        let mut owners = nearest.filter_map(|c| names.own_names.get_key_value(c));
        let declaring = owners.find(|(_, own)| own.names.contains(name));
        let is_of_base = |base: &String| named.contains(&(base, name, key));
        if declaring.is_some() || !bases.iter().any(is_of_base) {
            declared.insert((declaring.map_or(class, |(owner, _)| owner), name, key));
        }
    }
    declared.len() + of_modules.len()
}

/// The names the module `module` binds, and its submodules, which an import binds on it. A module
/// without declarations binds no name.
pub(super) fn bound_names<'a>(
    cx: &CheckContext<'a>,
    names: &mut ProjectNames<'a>,
    module: &str,
) -> Vec<&'a str> {
    let bound = cx.decls.module(module).into_iter().flat_map(|decls| {
        let defined =
            (decls.classes.keys().chain(decls.functions.keys())).filter(|q| !q.contains('.'));
        (decls.imports.keys().chain(decls.aliases.keys()))
            .chain(&decls.unknown_globals)
            .chain(defined)
            .map(String::as_str)
    });
    let modules = &names.modules;
    let known = (names.module_names).get_or_insert_with(|| ModuleNames::new(modules));
    bound
        .chain(known.directly_below(module).iter().copied())
        .collect()
}
