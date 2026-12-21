//! Removed contract forms, their migration notes, and error formatting.

use super::{ModulePart, NESTED_ALTERNATIVE};
use crate::has_glob_syntax;
use heki_env::{Docs, EntryPlace, Problem, RemovedEntry, Setting};
use rustc_hash::FxHashSet;
use std::path::{Path, PathBuf};

/// Where a removed form was read from in the loaded configuration files.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) struct FormSource {
    pub(super) path: PathBuf,
    pub(super) line: u32,
    pub(super) column: u32,
    pub(super) field: Option<String>,
}

/// An entry of the contracts, or a scope of `lint.inline-suppressions`, written in a removed
/// form: a module part (`pkg.mod:name`, `pkg:*`, `pkg.*:name`), an empty alternative of nested
/// scopes (`f{,.*}`), every function of a module but its body (`pkg.mod:[!<]*`), or a scope
/// naming lambdas or what a call passes (`pkg.mod:F(param)`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OldForm {
    pub kind: OldFormKind,
    pub entry: RemovedEntry,
    pub(super) source: Option<FormSource>,
}

/// The removed forms, by how each is written now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum OldFormKind {
    /// `module:name` and `module:<module>`.
    ModulePart,
    /// `module:NAME` with a glob in `NAME`.
    GlobName,
    /// `module:*` in a list of code.
    ModuleCode,
    /// `module:*` in `scopes` and `allow-calls`, which left the module body out.
    ScopeModule,
    /// `module:*` in the other keys.
    ModuleDefinitions,
    /// A module part with a glob: `pkg.*:name`, which left `pkg` out, `pkg{,.*}:name`.
    GlobModule,
    /// A name in the namespaces of the modules a glob names, in a key that names attributes:
    /// `pkg.*:REGISTRY`.
    NamespaceName,
    /// `name{,.*}`.
    NestedAlternative,
    /// `module:F(param)` in `scopes`, with `<lambda>` or an argument filter or without.
    PassedTo,
    /// `module:receiver.method(param)` in `scopes`: a callable called through a receiver.
    PassedToMethod,
    /// `module:<lambda>` and `module:VALUE:<lambda>` in `scopes`.
    Lambdas,
    /// `module:[!<]*`.
    AllButBody,
    /// A call target with an argument list (`F(key="v")`, `*(stacklevel>2)`) or on any
    /// receiver (`<any>.split("#")`).
    Arguments,
}

impl OldFormKind {
    /// The form, and how it is written now.
    pub fn rule(self) -> &'static str {
        match self {
            Self::ModulePart => "`module:name` is written `module.name`",
            Self::GlobName => {
                "`module:NAME` with a glob in `NAME` is written `{ modules = [\"module\"], names = [\"NAME\"] }` where the key takes tables, which read the module and the name apart as the colon did, and `module.NAME` elsewhere"
            }
            Self::ModuleCode => "`module:*` in a list of code is written `module`",
            Self::ScopeModule => {
                "`module:*` in `scopes` and `allow-calls`, which left the module body out but not the code nested in it, is written `{ modules = [\"module\"], exclude = [\"module.<module>\"] }`, and `module.<module>.<locals>.*` too when the module body has code nested in it"
            }
            Self::ModuleDefinitions => {
                "`module:*` in the other keys is written as what it named there: `module.?*`, the names `module` binds, or a table of its functions or classes"
            }
            Self::GlobModule => {
                "a module part with a glob, as in `pkg.*:name`, which left `pkg` out, is written `{ modules = [\"pkg.?*\"], names = [\"name\"] }` where the key takes tables, and `pkg.*.name` elsewhere"
            }
            Self::NamespaceName => {
                "a name in the namespaces of the modules a glob names, as in `pkg.*:NAME` in a key that names attributes, is written `{ modules = [\"pkg.*\"], names = [\"NAME\"] }`, with the same glob and name"
            }
            Self::NestedAlternative => "`name{,.*}` is written `name.*`",
            Self::PassedToMethod => {
                "`module:receiver.method(param)` is written with the callable where it is defined: `{ passed-to = \"pkg.Class.method\", parameter = \"param\" }` for a method called on an instance, `{ passed-to = \"pkg.mod.function\", parameter = \"param\" }` for a function called through its module, each selecting what the calls in every module pass, functions and lambdas alike, with no argument filter"
            }
            Self::PassedTo => {
                "`module:F(param)` is written `{ passed-to = \"module.F\", parameter = \"param\" }`, which names `F` where it is defined"
            }
            Self::Lambdas => {
                "`module:<lambda>` and `module:VALUE:<lambda>` are removed: name the lambdas by the call they are passed to, `{ passed-to = \"module.F\", parameter = \"param\" }`"
            }
            Self::AllButBody => {
                "`module:[!<]*` is written `{ modules = [\"module\"], exclude = [\"module.<module>\"] }`"
            }
            Self::Arguments => {
                "a call target with an argument list or `<any>` is removed: check the arguments in a project test, with `ast` at the calls `heki inspect --project` lists (`calls`), or over every call for `*(...)` and `<any>`"
            }
        }
    }
}

/// How a removed form is written now: its kind, the entries to write in its place, and how
/// they select other code, when no entry of its key selects the same.
pub(super) struct NewForm {
    pub(super) kind: OldFormKind,
    pub(super) instead: Vec<String>,
    pub(super) differs: Option<String>,
}

impl NewForm {
    pub(super) fn same(kind: OldFormKind, instead: Vec<String>) -> Self {
        Self {
            kind,
            instead,
            differs: None,
        }
    }

    pub(super) fn differing(kind: OldFormKind, instead: Vec<String>, differs: String) -> Self {
        Self {
            kind,
            instead,
            differs: Some(differs),
        }
    }
}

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
    // Index nested selector tables once via `heki_env::TablePlaces`, using the loaded paths and
    // expanding groups with their innermost reason so every defining place is exact.
    let mut wanted: std::collections::HashMap<PathBuf, Vec<(u32, u32)>> =
        std::collections::HashMap::new();
    let mut wanted_values: std::collections::HashSet<&str> = std::collections::HashSet::new();
    for form in &forms {
        if let Some(source) = form.source.as_ref().filter(|s| s.field.is_some()) {
            wanted
                .entry(source.path.clone())
                .or_default()
                .push((source.line, source.column));
            wanted_values.insert(form.entry.entry.as_str());
        }
    }
    let table_places = if wanted.is_empty() {
        None
    } else {
        config_file.and_then(|main| {
            heki_env::problem::TablePlaces::open(main, root, &wanted, &wanted_values)
        })
    };
    // An entry the configuration keeps no place of (a scope of an inline-suppression table) is
    // found in the configuration file by its value: the n-th of one value at the n-th table
    // writing it.
    let mut located: Vec<(String, String)> = Vec::new();
    let mut resolved: Vec<OldForm> = Vec::with_capacity(forms.len());
    for mut form in forms {
        if let Some(source) = form.source.as_ref()
            && let Some(field) = source.field.as_deref()
        {
            let found = table_places
                .as_ref()
                .map(|tp| {
                    tp.resolve(
                        &source.path,
                        source.line,
                        source.column,
                        field,
                        &form.entry.entry,
                    )
                })
                .unwrap_or(&[]);
            if found.is_empty() {
                resolved.push(form);
                continue;
            }
            let orig_group = form.entry.place.as_ref().and_then(|p| p.group.clone());
            let orig_reason = form.entry.place.as_ref().and_then(|p| p.reason.clone());
            for nested in found {
                let mut cloned = form.clone();
                let mut place = nested.place.clone();
                if place.group.is_none() {
                    place.group = orig_group.clone();
                }
                if place.reason.is_none() {
                    place.reason = orig_reason.clone();
                }
                cloned.entry.place = Some(place);
                if let Some(s) = cloned.source.as_mut() {
                    s.path = nested.path.clone();
                    s.column = nested.column;
                }
                resolved.push(cloned);
            }
            continue;
        }
        if form.entry.place.is_some() {
            resolved.push(form);
            continue;
        }
        let removed = &mut form.entry;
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
        if let Some((path, (line, column))) = found {
            removed.place = Some(EntryPlace {
                file: heki_env::shown_path(&path, root),
                line,
                group: None,
                reason: None,
            });
            form.source = Some(FormSource {
                path,
                line,
                column,
                field: None,
            });
        }
        resolved.push(form);
    }
    let mut forms: Vec<OldForm> = Vec::with_capacity(resolved.len());
    let mut seen_entries = FxHashSet::default();
    for form in resolved {
        if form.source.is_none() {
            forms.push(form);
            continue;
        }
        let entry_key = (
            form.entry.key.clone(),
            form.entry.entry.clone(),
            form.entry.instead.clone(),
            form.entry.differs.clone(),
            form.entry.place.clone(),
            form.source.as_ref().map(|s| s.column),
        );
        if seen_entries.insert(entry_key) {
            forms.push(form);
        }
    }
    forms.sort_by_key(|f| {
        let place = f.entry.place.as_ref().map(|p| (p.file.clone(), p.line));
        let col = f.source.as_ref().map_or(0, |s| s.column);
        (place, col)
    });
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

/// The dotted name of an entry of `lint.exceptions.entries` written `module:object`, which
/// named the function `module.object` whatever its object (`pkg.cli:main.<locals>.run`).
pub(super) fn exception_entry_form(entry: &str) -> Option<NewForm> {
    let (module, object) = entry.split_once(':')?;
    let dotted = format!("{}.{}", module.trim(), object.trim());
    Some(NewForm::same(OldFormKind::ModulePart, vec![dotted]))
}

/// The dotted field path from a top-level entry of `entries` to `entries[index]`, or `None`.
pub(super) fn field_path(entries: &[super::Written<'_>], index: usize) -> Option<String> {
    let mut parts = Vec::new();
    let mut cur = Some(index);
    while let Some(i) = cur {
        let w = entries[i];
        if !w.field.is_empty() {
            parts.push(w.field);
        }
        cur = w.parent;
    }
    if parts.is_empty() {
        return None;
    }
    parts.reverse();
    Some(parts.join("."))
}

/// Where an ambiguous contract entry is written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AmbiguousAt {
    Direct,
    Selector {
        field: String,
        origin: Option<Box<(PathBuf, u32, u32)>>,
    },
    Pair,
}

pub(super) fn ambiguous_text<'a>(w: &mut super::Written<'a>) -> Option<&'a str> {
    if matches!(w.shape, super::Shape::Module | super::Shape::Package) {
        return None;
    }
    match w.table {
        Some(super::TableOf::Pair(pair)) => {
            w.text = pair.imported.trim();
            Some(w.text)
        }
        Some(_) => None,
        None => Some(w.text),
    }
}

pub(super) fn ambiguous_error(
    config: &heki_env::HekiConfig,
    key: &super::Key<'_>,
    entries: &[super::Written<'_>],
    index: usize,
    entry: &str,
    package: &str,
    name: &str,
) -> crate::RuleConfigError {
    let origin = config
        .sources
        .entry_at(key.kind(), key.index, key.key(), entries[index].position)
        .map(|(_, d)| d);
    crate::RuleConfigError::AmbiguousName {
        entry: entry.to_owned(),
        context: key.context,
        package: package.to_owned(),
        name: name.to_owned(),
        nesting: ambiguous_at(entries, index, origin),
    }
}

pub(super) fn ambiguous_at(
    entries: &[super::Written<'_>],
    index: usize,
    origin: Option<&heki_env::DefinedAt>,
) -> AmbiguousAt {
    if matches!(entries[index].table, Some(super::TableOf::Pair(_))) {
        AmbiguousAt::Pair
    } else if let Some(field) = field_path(entries, index) {
        AmbiguousAt::Selector {
            field,
            origin: origin.map(|at| Box::new((at.path.clone(), at.place.line, at.column))),
        }
    } else {
        AmbiguousAt::Direct
    }
}

/// The configuration setting locating an ambiguous entry: inside an import pair's `imported`
/// field when `nesting` is [`AmbiguousAt::Pair`], or under `context` otherwise.
pub(crate) fn ambiguous_setting(context: &str, entry: &str, nesting: &AmbiguousAt) -> Setting {
    if *nesting == AmbiguousAt::Pair {
        return Setting {
            table: context.to_owned(),
            entry: None,
            key: Some("imported".to_owned()),
            value: Some(entry.to_owned()),
        };
    }
    Setting::of_context(context, Some(entry))
}

pub(crate) fn apply_ambiguous_nesting(
    problem: heki_env::Problem,
    nesting: &AmbiguousAt,
) -> heki_env::Problem {
    match nesting {
        AmbiguousAt::Direct => problem.direct_only(true),
        AmbiguousAt::Selector {
            field,
            origin: Some(origin),
        } => problem.selector_origin(&origin.0, origin.1, origin.2, field),
        _ => problem,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn removed_forms_handles_missing_source_and_unindexed_table_places() {
        let root = Path::new("/tmp/heki_migration_test");
        let make = |place: Option<EntryPlace>, source: Option<FormSource>| OldForm {
            kind: OldFormKind::ModulePart,
            entry: RemovedEntry {
                key: "write-owners.targets".to_owned(),
                entry: "pkg:Store".to_owned(),
                instead: vec!["pkg.Store".to_owned()],
                differs: None,
                place,
            },
            source,
        };
        let without_source = make(
            Some(EntryPlace {
                file: "heki.toml".to_owned(),
                line: 4,
                group: None,
                reason: None,
            }),
            None,
        );
        let unindexed = make(
            Some(EntryPlace {
                file: "heki.toml".to_owned(),
                line: 8,
                group: None,
                reason: None,
            }),
            Some(FormSource {
                path: root.join("heki.toml"),
                line: 8,
                column: 1,
                field: Some("exclude".to_owned()),
            }),
        );
        let prob = removed_forms(vec![without_source, unindexed], root, None);
        assert_eq!(
            prob.location.as_ref().and_then(|l| l.position),
            Some((4, 1))
        );
        assert_eq!(prob.entries.len(), 2);
        let dir = std::env::temp_dir().join(format!("heki_migration_dup_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let cfg = dir.join("heki.toml");
        std::fs::write(
            &cfg,
            "[[write-owners]]
allowed-writers = [\"app\"]
targets = [{ classes = \"pkg:Store\", exclude = [\"pkg:A\", \"pkg:B\", \"pkg:C\", \"pkg:A\"] }]
",
        )
        .unwrap();
        let dup_src = Some(FormSource {
            path: cfg.clone(),
            line: 3,
            column: 12,
            field: Some("exclude".to_owned()),
        });
        let make_dup = |entry: &str| OldForm {
            kind: OldFormKind::ModulePart,
            entry: RemovedEntry {
                key: "write-owners.targets".to_owned(),
                entry: entry.to_owned(),
                instead: vec![entry.replace(':', ".")],
                differs: None,
                place: Some(EntryPlace {
                    file: "heki.toml".to_owned(),
                    line: 3,
                    group: None,
                    reason: None,
                }),
            },
            source: dup_src.clone(),
        };
        let dup_prob = removed_forms(
            vec![
                make_dup("pkg:A"),
                make_dup("pkg:B"),
                make_dup("pkg:C"),
                make_dup("pkg:A"),
            ],
            &dir,
            Some(&cfg),
        );
        let order: Vec<&str> = dup_prob.entries.iter().map(|e| e.entry.as_str()).collect();
        assert_eq!(order, vec!["pkg:A", "pkg:B", "pkg:C", "pkg:A"]);
        let inline_cfg = dir.join("inline.toml");
        std::fs::write(
            &inline_cfg,
            "[[lint.inline-suppressions.allow]]
tools = [\"type-checkers\"]
scopes = [
  { modules = [\"app\"], exclude = [\"app:a\"] },
  \"app:b\",
  \"app:c\",
  \"app:d\",
  \"app:a\",
]
",
        )
        .unwrap();
        let make_inline = |entry: &str| OldForm {
            kind: OldFormKind::ModulePart,
            entry: RemovedEntry {
                key: "lint.inline-suppressions.allow.scopes".to_owned(),
                entry: entry.to_owned(),
                instead: vec![entry.replace(':', ".")],
                differs: None,
                place: None,
            },
            source: None,
        };
        let inline_prob = removed_forms(
            vec![
                make_inline("app:a"),
                make_inline("app:b"),
                make_inline("app:c"),
                make_inline("app:d"),
            ],
            &dir,
            Some(&inline_cfg),
        );
        let inline_order: Vec<&str> = inline_prob
            .entries
            .iter()
            .map(|e| e.entry.as_str())
            .collect();
        assert_eq!(inline_order, vec!["app:a", "app:b", "app:c", "app:d"]);
        let unplaced = removed_forms(vec![make_inline("app:a")], &dir, None);
        assert!(unplaced.location.is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
