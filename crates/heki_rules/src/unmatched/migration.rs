//! Error formatting and class-body notes for contract entries written in removed forms.

use super::{ModulePart, NESTED_ALTERNATIVE, NewForm, OldForm, OldFormKind};
use crate::has_glob_syntax;
use heki_env::{Docs, EntryPlace, Problem, RemovedEntry, Setting};
use rustc_hash::FxHashMap;
use std::path::{Path, PathBuf};

/// `form` for `entry`, an entry that puts code in the `scopes` of an effect boundary, saying
/// where its table checks the class bodies too. A class body was in no scope when the colon
/// forms were read, and the code of a class statement is the class's now, not the module body's,
/// so a table leaving out `<module>` (or naming a class through a glob module part) keeps the
/// class bodies. The help names the table that leaves one out again. In an `exclude` the table
/// leaves the class bodies out, as before.
pub(super) fn with_class_bodies(form: NewForm, entry: &str) -> NewForm {
    let (module, name) = entry.split_once(':').unwrap_or((entry, ""));
    let part = ModulePart::of(module);
    let (module, of) = match part {
        ModulePart::Named(module) if part.plain() => (module, ""),
        _ => ("M", ", where `M` is the module of `C`"),
    };
    let differs = match form.kind {
        OldFormKind::ScopeModule | OldFormKind::AllButBody => format!(
            "also checks the class bodies, which the colon form left out: `{{ modules = [\"{module}\"], names = [\"C\"], exclude = [\"{module}.C.?*\"] }}` in the table's `exclude` leaves out the body of a class `C` and keeps its methods{of}"
        ),
        OldFormKind::GlobModule
            if !has_glob_syntax(name) && !name.ends_with(NESTED_ALTERNATIVE) =>
        {
            format!(
                "also checks the class body when `{name}` is a class, which the colon form left out: `{{ modules = [\"M\"], names = [\"{name}\"], exclude = [\"M.{name}.?*\"] }}` in the table's `exclude` leaves out its body and keeps its methods, where `M` is the module of `{name}`"
            )
        }
        _ => return form,
    };
    let differs = match form.differs {
        Some(nested) => format!("{differs}, and {nested}"),
        None => differs,
    };
    NewForm::differing(form.kind, form.instead, differs)
}

/// The error for the removed entries of `forms` (at least one), with a configuration rooted at `root`
/// read from `config_file`: the count, and a help line for each kind of form with its count and
/// the first entries with how each is written now. `entries` lists every one.
pub fn removed_forms(forms: Vec<OldForm>, root: &Path, config_file: Option<&Path>) -> Problem {
    let mut forms = forms;
    // Index nested selector tables once per source file, using the loaded path rather than the
    // displayed one so relative `--config` files outside `root` resolve correctly.
    let mut wanted: FxHashMap<PathBuf, Vec<(u32, u32)>> = FxHashMap::default();
    for source in forms
        .iter()
        .filter_map(|f| f.source.as_ref().filter(|s| s.nested))
    {
        wanted
            .entry(source.path.clone())
            .or_default()
            .push((source.line, source.column));
    }
    let lookups: FxHashMap<PathBuf, Option<heki_env::problem::TableLookup>> = wanted
        .into_iter()
        .map(|(path, positions)| {
            let lookup = heki_env::problem::TableLookup::open(&path, &positions);
            (path, lookup)
        })
        .collect();
    // An entry the configuration keeps no place of (a scope of an inline-suppression table) is
    // found in the configuration file by its value: the n-th of one value at the n-th table
    // writing it.
    let mut located: Vec<(String, String)> = Vec::new();
    for form in &mut forms {
        let removed = &mut form.entry;
        if let Some(source) = form.source.as_ref().filter(|s| s.nested) {
            if let (Some(Some(lookup)), Some(place)) =
                (lookups.get(&source.path), removed.place.as_mut())
                && let Some(line) = lookup.line_of_value(source.line, source.column, &removed.entry)
            {
                place.line = line;
            }
            continue;
        }
        if removed.place.is_some() {
            continue;
        }
        let (table, key) = removed.key.rsplit_once('.').unwrap_or_default();
        let setting = Setting {
            table: table.to_owned(),
            entry: None,
            key: Some(key.to_owned()),
            value: Some(removed.entry.clone()),
        };
        let written = (removed.key.clone(), removed.entry.clone());
        let nth = located.iter().filter(|w| **w == written).count();
        located.push(written);
        let found = config_file.and_then(|main| {
            heki_env::problem::find_settings(main, &setting)
                .into_iter()
                .nth(nth)
        });
        if let Some((path, (line, _))) = found {
            removed.place = Some(EntryPlace {
                file: heki_env::shown_path(&path, root),
                line,
                group: None,
                reason: None,
            });
        }
    }
    forms.sort_by_key(|f| (f.entry.place.as_ref()).map(|p| (p.file.clone(), p.line)));
    let count = forms.len();
    let entries = if count == 1 { "entry" } else { "entries" };
    let are = if count == 1 { "is" } else { "are" };
    let mut problem = Problem::new(format!(
        "{count} configuration {entries} {are} written in a form heki no longer reads"
    ))
    .docs(Docs::MigratingContracts);
    if let Some((form, place)) = forms
        .iter()
        .find_map(|f| f.entry.place.as_ref().map(|p| (f, p)))
    {
        let path = form
            .source
            .as_ref()
            .map_or_else(|| root.join(&place.file), |s| s.path.clone());
        problem = problem.at(&path, place.line, 1);
    }
    let mut kinds: Vec<OldFormKind> = forms.iter().map(|f| f.kind).collect();
    kinds.sort_unstable();
    kinds.dedup();
    for kind in kinds {
        let of_kind: Vec<&RemovedEntry> = (forms.iter())
            .filter(|f| f.kind == kind)
            .map(|f| &f.entry)
            .collect();
        let shown: Vec<String> = of_kind.iter().take(3).map(|r| removed_entry(r)).collect();
        let more = of_kind.len().saturating_sub(shown.len());
        let more = if more > 0 {
            format!(", and {more} more")
        } else {
            String::new()
        };
        let (count, rule) = (of_kind.len(), kind.rule());
        problem = problem.help(format!("{rule} ({count}): {}{more}", shown.join(", ")));
    }
    problem.entries = forms.into_iter().map(|f| f.entry).collect();
    problem.help("`--output-format json` lists every entry with how it is written now")
}

/// `file:line `entry` -> `instead``, as a help line names a removed entry, without the arrow
/// for an entry with no new form, and with how `instead` differs when it does.
fn removed_entry(removed: &RemovedEntry) -> String {
    let instead: Vec<String> = removed.instead.iter().map(|i| format!("`{i}`")).collect();
    let place =
        (removed.place.as_ref()).map_or_else(String::new, |p| format!("{}:{} ", p.file, p.line));
    let arrow = if instead.is_empty() { "" } else { " -> " };
    let differs =
        (removed.differs.as_ref()).map_or_else(String::new, |d| format!(" (not the same: {d})"));
    format!(
        "{place}`{}`{arrow}{}{differs}",
        removed.entry,
        instead.join(" and ")
    )
}

/// `{ passed-to = "callable", parameter = "parameter" }`.
pub(super) fn passed_to_table(callable: &str, parameter: &str) -> String {
    format!("{{ passed-to = \"{callable}\", parameter = \"{parameter}\" }}")
}

/// How a removed scope naming lambdas or what a call passes is written now: `module:F(param)`,
/// with `<lambda>` after it or an argument filter in it (`module:F(param, KEY="GLOB")`), as a
/// passed-to table naming `F` through `module`, which selects more (the calls of every module,
/// functions and lambdas alike, every argument), with no table for `module:F()` or
/// `module:(param)`, which name no `F` or no `param`, and `module:<lambda>` or
/// `module:VALUE:<lambda>` with no new form. `None` for another entry.
pub(super) fn lambda_form(entry: &str) -> Option<NewForm> {
    if let Some(rest) = entry.strip_suffix(":<lambda>") {
        return (!rest.is_empty()).then(|| NewForm::same(OldFormKind::Lambdas, Vec::new()));
    }
    let call = (entry.strip_suffix(")<lambda>")).or_else(|| entry.strip_suffix(')'))?;
    let (module, call) = call.split_once(':')?;
    let (callable, arguments) = call.split_once('(')?;
    let parameter = arguments
        .split_once(',')
        .map_or(arguments, |(p, _)| p)
        .trim();
    // A call through a receiver (`registry.register`) is a method of the receiver's class when the
    // receiver is an instance, and a function of another module when it is a module. Only the
    // project's facts tell which, so the help names both forms and the entry gets no table.
    if callable.contains('.') && !module.is_empty() {
        return Some(NewForm::same(OldFormKind::PassedToMethod, Vec::new()));
    }
    let named = !callable.is_empty() && !parameter.is_empty();
    let callable = format!("{module}.{callable}");
    let differs = format!(
        "selects what the calls of `{callable}` in every module pass as `{parameter}`, functions and lambdas alike, with no argument filter"
    );
    (!module.is_empty()).then(|| NewForm {
        kind: OldFormKind::PassedTo,
        instead: named
            .then(|| passed_to_table(&callable, parameter))
            .into_iter()
            .collect(),
        differs: named.then_some(differs),
    })
}

/// How a class `name` in `module`, written in a list of code, differs from the
/// colon form: the colon form named its body only, and the dotted name names its methods too.
/// The table in the note keeps the body only. Only the project says whether `name` is a class.
/// A module part with a glob names the classes of several modules: its note says how to leave
/// each one out.
pub(super) fn class_body_note(module: &str, name: &str) -> String {
    format!(
        "also names the methods when `{name}` is a class: `{{ modules = [\"{module}\"], names = [\"{name}\"], exclude = [\"{module}.{name}.?*\"] }}` keeps the class body only"
    )
}
