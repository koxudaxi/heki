//! `EFF121` (`input-error-escapes-entry`, opt-in, heuristic): a call that raises on input from
//! outside, documented by the catalog (`tomllib.loads`, `Path.read_text`, `str.encode`), whose
//! exception no `except` takes on the way up to an entry point of the program, so the program
//! ends in a traceback instead of a message.
//!
//! - **Entries** ([`Entries`]): the functions `[project.scripts]` and `[project.gui-scripts]`
//!   name (`heki_env::EntryPoint::object`), the code of the `if __name__ == "__main__":` blocks
//!   (`heki_effect::FileSummary::main_guards`), and the functions `[lint.exceptions] entries`
//!   lists.
//! - **Exceptions**: an entry's may-raise fact ([`heki_effect::raises::MayRaise`]): the ways of a
//!   catalog origin given some value that is no constant, which no clause on the way takes or may
//!   take. A project `raise` is no input failure, and a clause heki cannot decide gives no
//!   report.
//! - **Report**: at the call raising it (the origin site), one per site with every class it lets
//!   through, naming the entry with the shortest chain and the calls down to the site.

use crate::{CheckContext, ModuleUnit};
use heki_ast::Span;
use heki_diagnostics::Diagnostic;
use heki_effect::raises::{MayRaise, OriginKind, RaiseWay};
use heki_effect::{CallHop, FuncKey, code_kind};
use std::collections::{BTreeMap, BTreeSet};

/// An entry point of the program: an exception nothing takes ends the program there.
pub(crate) struct Entry {
    key: FuncKey,
    /// What makes it an entry, as a report names it.
    named: String,
    /// For a module body: its `__main__` blocks, the only code of it that is an entry.
    guards: Option<Vec<Span>>,
}

/// Every entry point of the project, built once per check.
pub(crate) struct Entries(Vec<Entry>);

impl Entries {
    pub(crate) fn of(cx: &CheckContext<'_>) -> Self {
        let mut entries = Vec::new();
        let points = (cx.config.declared.iter()).flat_map(|d| &d.entry_points);
        for point in points.filter(|p| p.is_script()) {
            if let Some(object) = &point.object {
                entries.push(Entry {
                    key: FuncKey {
                        module: point.module.clone(),
                        qualname: object.clone(),
                    },
                    named: format!("the script `{}`", point.name),
                    guards: None,
                });
            }
        }
        for reference in &cx.config.lint.exceptions.entries {
            if let Some((module, object)) = reference.split_once(':') {
                entries.push(Entry {
                    key: FuncKey {
                        module: module.trim().to_owned(),
                        qualname: object.trim().to_owned(),
                    },
                    named: format!("the entry `{reference}`"),
                    guards: None,
                });
            }
        }
        for file in cx.index.files.values() {
            let guards = file.main_guards();
            if !guards.is_empty() {
                entries.push(Entry {
                    key: FuncKey {
                        module: file.module_name.clone(),
                        qualname: "<module>".to_owned(),
                    },
                    named: format!("the `__main__` block of `{}`", file.module_name),
                    guards: Some(guards.to_vec()),
                });
            }
        }
        entries.sort_by(|a, b| a.named.cmp(&b.named));
        Self(entries)
    }
}

/// What reaches one origin site from the entries.
struct Found<'e> {
    callee: String,
    classes: BTreeSet<String>,
    /// The entry with the shortest chain, its chain, and its fact.
    entry: &'e Entry,
    chain: Vec<CallHop>,
    exits_with_one: bool,
    /// Every entry reaching the site.
    entries: BTreeSet<&'e str>,
}

pub(super) fn run(
    cx: &CheckContext<'_>,
    entries: &Entries,
    unit: &ModuleUnit<'_>,
    out: &mut Vec<Diagnostic>,
) {
    if !cx.enabled("EFF121", unit)
        || code_kind::is_test_module(&unit.input.rel_path, &cx.config.test_files)
    {
        return;
    }
    let mut found: BTreeMap<(u32, u32), Found<'_>> = BTreeMap::new();
    for entry in &entries.0 {
        let Some(may) = (cx.index.summary(&entry.key)).and_then(|s| s.raises.as_deref()) else {
            continue;
        };
        for (class, ways) in &may.classes {
            for way in &ways.ways {
                if let Some(callee) = escapes(entry, unit, way) {
                    add(&mut found, (entry, may), class, callee, way);
                }
            }
        }
    }
    for ((start, end), f) in found {
        report(cx, unit, Span { start, end }, f, out);
    }
}

/// The catalog entry raising `way` when it is an input failure raised in `unit` that nothing
/// takes on the way from `entry`: a catalog call given some value that is no constant, under a
/// `__main__` block for a module body.
fn escapes<'w>(entry: &Entry, unit: &ModuleUnit<'_>, way: &'w RaiseWay) -> Option<&'w str> {
    // A project `raise` is no input failure; a call given only constants fails on no input.
    let OriginKind::Catalog {
        callee,
        constant: false,
        ..
    } = &way.origin.kind
    else {
        return None;
    };
    // A catalog way's chain holds at least the call raising it.
    let in_guard = |guards: &Vec<Span>| {
        (way.chain.first()).is_some_and(|h| {
            (guards.iter()).any(|g| g.start <= h.span.start && h.span.end <= g.end)
        })
    };
    let escapes = !way.maybe_taken
        && way.origin.path == unit.input.path
        && entry.guards.as_ref().is_none_or(in_guard);
    escapes.then_some(callee.as_str())
}

fn add<'e>(
    found: &mut BTreeMap<(u32, u32), Found<'e>>,
    (entry, may): (&'e Entry, &MayRaise),
    class: &str,
    callee: &str,
    way: &RaiseWay,
) {
    let chain: Vec<CallHop> = way.chain.iter().map(|h| (**h).clone()).collect();
    let span = way.origin.span;
    let slot = found
        .entry((span.start, span.end))
        .or_insert_with(|| Found {
            callee: callee.to_owned(),
            classes: BTreeSet::new(),
            entry,
            chain: chain.clone(),
            exits_with_one: may.exits_with_one,
            entries: BTreeSet::new(),
        });
    slot.classes.insert(class.to_owned());
    slot.entries.insert(&entry.named);
    if chain.len() < slot.chain.len() {
        slot.entry = entry;
        slot.chain = chain;
        slot.exits_with_one = may.exits_with_one;
    }
}

fn report(
    cx: &CheckContext<'_>,
    unit: &ModuleUnit<'_>,
    span: Span,
    f: Found<'_>,
    out: &mut Vec<Diagnostic>,
) {
    let short = |c: &str| c.strip_prefix("builtins.").unwrap_or(c).to_owned();
    let classes: Vec<String> = f
        .classes
        .iter()
        .map(|c| format!("`{}`", short(c)))
        .collect();
    let callee = short(&f.callee);
    let entry_fn = &f.entry.key.qualname;
    let mut message = format!(
        "`{callee}` can raise {} on input from outside, and no `except` on the way from {} takes it: the program ends in a traceback",
        classes.join(", "),
        f.entry.named,
    );
    if f.entries.len() > 1 {
        message.push_str(&format!(" ({} entry points reach it)", f.entries.len()));
    }
    if f.exits_with_one {
        message.push_str(&format!(
            "; {} also exits with 1 for a result, so a traceback reads as that result",
            f.entry.named
        ));
    }
    // The function holding the call: the caller of the last hop, the call itself.
    let qualname = (f.chain.last()).map_or(entry_fn.as_str(), |h| h.caller.qualname.as_str());
    let related: Vec<CallHop> = f.chain[..f.chain.len().saturating_sub(1)].to_vec();
    cx.emit(
        out,
        "EFF121",
        unit,
        span,
        qualname,
        format!("{callee}:{}", f.classes.iter().cloned().collect::<Vec<_>>().join(",")),
        message,
        Some("catch the error near the call and report it as a message: raise the project's own error, or print it and exit with a status".to_owned()),
        &related,
    );
}
