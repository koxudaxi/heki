//! The contract entries that match nothing in the analyzed files (`lint.unmatched-contract-entries`,
//! `heki recommend`). An entry naming no definition, attribute, method, or `__dict__` key of the
//! project guards nothing, and renaming or removing what it named makes it so without a report.
//! Each entry is judged by the matcher its rule compiles, against the project's functions and
//! classes, the names the classes declare (their own and their project bases'), and the
//! attributes and constant `__dict__` keys the code reads or writes on objects typed with them
//! or on objects heki cannot type, which may be of any class. A class the code gives attributes
//! named at run time may have any attribute: an entry naming none of its known ones is reported
//! only under `"error"`, as one that may name nothing. A name a copy takes from the namespace
//! of an instance of the class family or from the fields it declares, or a deletion removes, is
//! one the class has already.
//! Braces are taken first: an entry whose `{...}` group lists names is judged name by name, and
//! a group with an empty alternative is one name with its extensions. The keys that may name
//! code outside the project by its full name (an effect boundary's read and call targets and
//! allowed callees, the producers of `readonly-returns`, and the module patterns of
//! `import-boundaries`) are judged when an entry's first name is a module of the project. The
//! targets of `call-owners` and `read-owners` and the `invalidators` are not judged when they
//! name code outside the project the files use or a module outside it. A `lambda-parameters`
//! table is judged as the passed-to table it names, as one in the `scopes` of an effect boundary
//! is.

use crate::mut_rules::{
    Allowance, AllowanceKeys, ContractClasses, ContractTarget, FunctionMatcher, Overrides,
    Subclasses, class_set, items_target, named_part, namespace_form, parse_targets,
    project_classes, split_item,
};
use crate::selection::RuleSelection;
use crate::selector::{FunctionSelector, TableSelector, Unselected, selected_methods};
use crate::{
    CheckContext, DottedPattern, GLOB_SYNTAX, NamePart, RuleConfigError, def_spellings,
    has_glob_syntax, last_name, split_last_dot,
};
use heki_effect::{
    AccessKind, ContractClass, FileSummary, FuncKey, ProjectDecls, ReadKind, Unresolved,
    resolver::FromImport,
};
use heki_env::{
    AttributeEntry, AttributeTable, CallOwnerTarget, ClassEntry, ClassTable, Docs, EntryPlace,
    FunctionEntry, FunctionTable, HekiConfig, ImportExclusion, NamesTable, PairTable, PassedTo,
    Problem, RemovedEntry, ScopeEntry, Setting, UnmatchedEntries, WalkEntry,
};
use heki_kb::EffectiveEcosystemKb;
use rustc_hash::{FxHashMap, FxHashSet};
use schemars::JsonSchema;
use serde::Serialize;
use std::borrow::Cow;
use std::collections::hash_map::Entry;
use std::fmt::Write as _;
use std::path::Path;
use std::sync::{Arc, OnceLock};

/// The most contracts, and the most names of a `{...}` group, the message of an entry names.
const MAX_NAMED: usize = 3;

/// A contract entry that matches nothing in the analyzed files, with every contract of its kind
/// holding the same text under the same key, or a `lambda-parameters` table that selects
/// nothing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, serde::Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct UnmatchedEntry {
    /// The contracts' kind (`write-owners`), `lambda-parameters` for such a table, or
    /// `lint.inline-suppressions.allow` for a scope of an inline-suppression allow table.
    pub kind: String,
    /// The key holding the entry (`targets`, `allowed-writers`), or `passed-to` for a
    /// `lambda-parameters` table.
    pub key: String,
    /// The entry as configured, or a `lambda-parameters` table as the passed-to table it names
    /// (`{ passed-to = "pkg.passes.PassSpec", parameter = "when" }`).
    pub entry: String,
    /// The names of the contracts holding it, in configuration order. Empty for a
    /// `lambda-parameters` table and for a scope of an inline-suppression allow table, which
    /// belong to no contract.
    pub contracts: Vec<String>,
    /// What it names none of, in the words of the message (`function or method`).
    pub names_no: String,
    /// For a selector table: why it selects nothing, or why an `exclude` entry of it removes
    /// nothing, in the words of the message.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selection: Option<String>,
    /// Existing names like the entry, written as the entry is, the closest first (at most
    /// three).
    pub nearest: Vec<String>,
    /// The names a `{...}` group of the entry lists that name nothing, written out
    /// (`Base.c` of `Base.{a,c}`); empty when the entry is one name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub alternatives: Vec<String>,
    /// The class family gets attributes named at run time, which may include the entry's:
    /// heki cannot tell whether it names one (judged only with
    /// `unmatched-contract-entries = "error"`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub named_at_run_time: bool,
    /// The entry names something all the same: only a part of it names nothing (some names of
    /// its `{...}` group, an `exclude` entry of its table, an alternative of its `attributes`
    /// glob). `heki inspect --contracts` reads it from a run of its own.
    #[serde(skip)]
    #[schemars(skip)]
    pub names_something: bool,
    /// Where the entry is written when no contract table of the main configuration file holds
    /// it: in a file `include` lists, or in a group (`@name`); each place once.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub written_at: Vec<EntryPlace>,
    /// Where the entry is defined: each place once, as written (in a table, or in a group), or
    /// where the `lambda-parameters` table is.
    pub entry_at: Vec<EntryPlace>,
    /// Where the contracts of `contracts` are defined, each defining table once, in their
    /// order. Contracts of one name defined in several tables list every table.
    pub contracts_at: Vec<EntryPlace>,
}

/// The keys of a contract's subject, what it guards or confines: an entry of one that names
/// nothing leaves the contract guarding nothing there.
const SUBJECT_KEYS: [&str; 4] = ["targets", "scopes", "importers", "producers"];

/// The table whose `scopes` say where other tools' suppression comments are allowed: an entry
/// naming nothing allows them nowhere, as an allowed list of a contract does.
const INLINE_ALLOW: &str = "lint.inline-suppressions.allow";

impl UnmatchedEntry {
    /// Whether a run over the whole project fails on the entry when
    /// `lint.unmatched-contract-entries` is unset: an entry of a contract's subject, which names
    /// nothing wholly or in part. The entries of the other keys, and the scopes of an
    /// inline-suppression allow table, only warn.
    pub fn fails_by_default(&self) -> bool {
        self.kind != INLINE_ALLOW && SUBJECT_KEYS.contains(&self.key.as_str())
    }

    /// The entry in one line, as `heki check` warns about it and `heki recommend` lists it.
    pub fn message(&self) -> String {
        let shown = |places: &[EntryPlace]| {
            let mut texts: Vec<String> = Vec::new();
            for text in places.iter().map(ToString::to_string) {
                if !texts.contains(&text) {
                    texts.push(text);
                }
            }
            texts
        };
        let (entries, tables) = (shown(&self.entry_at), shown(&self.contracts_at));
        let mut places = Vec::new();
        let (key, entry, kind) = (&self.key, &self.entry, &self.kind);
        let named = match self.contracts.as_slice() {
            // A `lambda-parameters` table is no contract: it is named by itself, at its place.
            [] if *kind != INLINE_ALLOW => {
                places.push(format!("at {}", entries.join(", ")));
                format!("`{kind}` table `{entry}`")
            }
            contracts => {
                if !entries.is_empty() {
                    places.push(format!("from {}", entries.join(", ")));
                }
                // A scope of an inline-suppression allow table belongs to no contract.
                let of = match contracts {
                    [] => format!("`{kind}`"),
                    _ => format!("{kind} {}", listed(contracts, |c| format!("`{c}`"))),
                };
                format!("`{key}` entry `{entry}` of {of}")
            }
        };
        match tables.as_slice() {
            [] => {}
            [one] => places.push(format!("contract at {one}")),
            all => places.push(format!("contracts at {}", all.join(", "))),
        }
        let places = match places.as_slice() {
            [] => String::new(),
            parts => format!(" ({})", parts.join("; ")),
        };
        let mut out = format!("{named}{places} ");
        if let Some(selection) = &self.selection {
            out.push_str(selection);
            return out;
        }
        let (verb, they) = match self.alternatives.as_slice() {
            [] => ("names", "it is one"),
            [_] => ("which names", "it is one"),
            _ => ("which name", "they are ones"),
        };
        if !self.alternatives.is_empty() {
            let _ = write!(
                out,
                "lists {}, ",
                listed(&self.alternatives, |a| format!("`{a}`"))
            );
        }
        let _ = write!(out, "{verb} no {} in the analyzed files", self.names_no);
        if self.named_at_run_time {
            let _ = write!(out, ", unless {they} the code names at run time");
        }
        out.push_str(&existing(&self.nearest));
        out
    }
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

/// `items` in a message, quoted by `quote`: the first [`MAX_NAMED`], and how many more.
fn listed(items: &[String], quote: impl Fn(&str) -> String) -> String {
    let named: Vec<String> = items.iter().take(MAX_NAMED).map(|i| quote(i)).collect();
    match (named.as_slice(), items.len() - named.len()) {
        ([one], 0) => one.clone(),
        (all, 0) => format!(
            "{} and {}",
            all[..all.len() - 1].join(", "),
            all[all.len() - 1]
        ),
        (all, more) => format!("{}, and {more} more", all.join(", ")),
    }
}

/// How the entries of a key are matched.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Shape {
    /// `Class.attr` or `Class.attr["key"]`: an attribute, method, or `__dict__` key of a class
    /// family.
    Attribute,
    /// A name of a definition.
    Definition(Definition),
    /// A `readonly-returns` producer: a function or method, or an attribute of a class.
    Producer,
    /// An `import-boundaries` module pattern naming modules only: an importer, one `exclude`
    /// leaves out, or a module of `relative-imports`.
    Module,
    /// An `import-boundaries` module pattern that may name a name of a module too
    /// (`app.billing.Invoice`): an allowed or forbidden import, or the imported side of an
    /// import pair.
    Imported,
    /// An import pair of module patterns in an import boundary's `exclude`, judged as
    /// `importer -> imported` (`pkg.cli -> pkg.db`).
    ModulePair,
    /// An `entry-packages` entry: a package, which a module below it makes one.
    Package,
}

/// The keys whose entries may name code outside the project by its full dotted name
/// (`os.getenv`, `sys.platform`, `<stdlib>`): an entry is judged when its first name is a
/// module of the project, which says it names project code. The keys naming functions, methods,
/// or attributes judge a short entry too when its first name is a class or module of the
/// project (`Base.run`).
const JUDGED_BY_FIRST_NAME: [&str; 10] = [
    "effect-boundaries.forbid-reads",
    "effect-boundaries.allow-reads",
    "effect-boundaries.forbid-calls",
    "effect-boundaries.allow-calls",
    "readonly-returns.producers",
    "import-boundaries.importers",
    "import-boundaries.exclude",
    "import-boundaries.allow-imports",
    "import-boundaries.forbid-imports",
    "import-boundaries.relative-imports",
];

/// How an entry naming a definition is matched.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Definition {
    /// A function pattern, as `allowed-*` and `forbidden-*` match it.
    Function,
    /// A function, method, or class, as call targets match it (an argument list included).
    CallTarget,
    /// A module, class, or function holding functions, as effect-boundary scopes match it.
    Scope,
    /// A class pattern.
    Class,
}

impl Definition {
    fn names_no(self) -> &'static str {
        match self {
            Self::Function => "function or method",
            Self::CallTarget => "function, method, or class",
            Self::Scope => "module, class, or function",
            Self::Class => "class",
        }
    }
}

/// One key of one contract whose entries are judged.
struct Key<'c> {
    /// The contract's name.
    contract: String,
    /// The contract's position among those of its kind.
    index: usize,
    /// The key as the rules compile it: the contract's kind, a dot, and the key
    /// (`write-owners.targets`).
    context: &'static str,
    entries: Listed<'c>,
    shape: Shape,
}

/// The entries of a key: strings, or the entries of a list of classes, with whether a pattern
/// of it takes in subclasses.
#[derive(Clone, Copy)]
enum Listed<'c> {
    Texts(&'c [String]),
    Classes(&'c [ClassEntry], Subclasses),
    Functions(&'c [FunctionEntry]),
    /// The functions of `walk-mirrors` walk entries (`home`, `mirrors`).
    Walks(&'c [WalkEntry]),
    /// The targets of a `call-owners` contract: functions, and attribute tables naming methods.
    CallTargets(&'c [CallOwnerTarget]),
    Attributes(&'c [AttributeEntry]),
    /// The `exclude` of an import boundary: module patterns and import pair tables.
    ImportExclusions(&'c [ImportExclusion]),
    Scopes(&'c [ScopeEntry]),
}

/// A selector table of a judged list, or an import pair table.
#[derive(Clone, Copy)]
enum TableOf<'c> {
    /// A class table, with how its list takes subclasses.
    Class(&'c ClassTable, Subclasses),
    Function(&'c FunctionTable),
    /// An attribute table, with the entry holding it.
    Attribute(&'c AttributeEntry, &'c AttributeTable),
    /// An attribute table of `call-owners` targets, which names methods, with its text.
    Methods(&'c str, &'c AttributeTable),
    Pair(&'c PairTable),
    PassedTo(&'c PassedTo),
    /// A table of module names, judged as its pattern ([`heki_env::NamesTable::pattern`]).
    Names(&'c NamesTable),
}

impl<'c> TableOf<'c> {
    /// The names written inside the table, which the list holding it reads as `shape`: its
    /// `exclude` entries, entries of that list, and the classes of an attribute table's
    /// `classes`, a class pattern or a class table. Each comes with the selector table it is, its shape, and
    /// whether it is an `exclude` entry.
    fn inner(self, shape: Shape) -> Vec<(&'c str, Option<TableOf<'c>>, Shape, bool)> {
        let with = |entries: Vec<(&'c str, Option<TableOf<'c>>)>| {
            entries
                .into_iter()
                .map(move |(text, table)| (text, table, shape, true))
        };
        let class = Shape::Definition(Definition::Class);
        let classes = |entry: &'c Option<ClassEntry>| {
            entry.iter().map(move |e| match e {
                ClassEntry::Pattern(pattern) => (pattern.as_str(), None, class, false),
                ClassEntry::Table(table) => {
                    let of = TableOf::Class(table, Subclasses::Covered);
                    (e.text(), Some(of), class, false)
                }
            })
        };
        match self {
            Self::Class(table, subclasses) => {
                with(Listed::Classes(&table.exclude, subclasses).iter()).collect()
            }
            Self::Function(table) => with(Listed::Functions(&table.exclude).iter()).collect(),
            Self::Attribute(_, table) | Self::Methods(_, table) => {
                (with(Listed::Attributes(&table.exclude).iter()))
                    .chain(classes(&table.classes))
                    .collect()
            }
            Self::Pair(_) | Self::PassedTo(_) | Self::Names(_) => Vec::new(),
        }
    }
}

/// A name written in an entry of a key: the entry, or a name inside a selector table of it
/// ([`TableOf::inner`]).
#[derive(Clone, Copy)]
struct Written<'c> {
    /// The position of the key's entry holding it.
    position: usize,
    text: &'c str,
    /// The selector table or pair table it is.
    table: Option<TableOf<'c>>,
    /// How it is read: the key's shape, or a class pattern's inside a table.
    shape: Shape,
    /// Whether it takes code out of what the key selects: an entry of an odd number of nested
    /// `exclude` lists.
    taken_out: bool,
}

impl<'c> Listed<'c> {
    fn is_empty(self) -> bool {
        self.iter().is_empty()
    }

    /// Each entry as written, with the selector table it is and how its list takes
    /// subclasses.
    fn iter(self) -> Vec<(&'c str, Option<TableOf<'c>>)> {
        match self {
            Self::Texts(texts) => texts.iter().map(|t| (t.as_str(), None)).collect(),
            Self::Classes(entries, subclasses) => (entries.iter())
                .map(|e| match e {
                    ClassEntry::Pattern(pattern) => (pattern.as_str(), None),
                    ClassEntry::Table(table) => (e.text(), Some(TableOf::Class(table, subclasses))),
                })
                .collect(),
            Self::Functions(entries) => entries.iter().map(function_entry).collect(),
            Self::Walks(entries) => entries.iter().map(|e| (e.function(), None)).collect(),
            Self::CallTargets(entries) => (entries.iter())
                .map(|e| match e {
                    CallOwnerTarget::Entry(entry) => function_entry(entry),
                    CallOwnerTarget::Methods(table) => {
                        (e.text(), Some(TableOf::Methods(e.text(), table)))
                    }
                })
                .collect(),
            Self::Attributes(entries) => (entries.iter())
                .map(|e| match e {
                    AttributeEntry::Pattern(pattern) => (pattern.as_str(), None),
                    AttributeEntry::Table(table) => (e.text(), Some(TableOf::Attribute(e, table))),
                    AttributeEntry::Names(table) => (e.text(), Some(TableOf::Names(table))),
                })
                .collect(),
            Self::ImportExclusions(entries) => (entries.iter())
                .map(|e| match e {
                    ImportExclusion::Importers(pattern) => (pattern.as_str(), None),
                    ImportExclusion::Pair(pair) => (e.text(), Some(TableOf::Pair(pair))),
                })
                .collect(),
            Self::Scopes(entries) => (entries.iter())
                .map(|e| match e {
                    ScopeEntry::Code(entry) => function_entry(entry),
                    ScopeEntry::PassedTo(table) => (e.text(), Some(TableOf::PassedTo(table))),
                })
                .collect(),
        }
    }
}

/// An entry of a list of functions as written, with the selector table it is.
fn function_entry(entry: &FunctionEntry) -> (&str, Option<TableOf<'_>>) {
    match entry {
        FunctionEntry::Pattern(pattern) => (pattern.as_str(), None),
        FunctionEntry::Table(table) => (entry.text(), Some(TableOf::Function(table))),
    }
}

impl Key<'_> {
    fn kind(&self) -> &'static str {
        self.context
            .split_once('.')
            .map_or(self.context, |(kind, _)| kind)
    }

    fn key(&self) -> &'static str {
        self.context
            .split_once('.')
            .map_or(self.context, |(_, key)| key)
    }
}

impl<'c> Key<'c> {
    /// Every name written in the entries of the key, each entry before the names inside it
    /// ([`Written`]).
    fn written(&self) -> Vec<Written<'c>> {
        let mut out = Vec::new();
        for (position, (text, table)) in self.entries.iter().into_iter().enumerate() {
            let mut next = out.len();
            // The import pairs of an import boundary's `exclude` beside its importers.
            let shape = match table {
                Some(TableOf::Pair(_)) => Shape::ModulePair,
                _ => self.shape,
            };
            out.push(Written {
                position,
                text,
                table,
                shape,
                taken_out: false,
            });
            while let Some(&holder) = out.get(next) {
                next += 1;
                let inner = holder.table.map(|t| t.inner(holder.shape));
                out.extend(
                    inner
                        .into_iter()
                        .flatten()
                        .map(|(text, table, shape, excluded)| Written {
                            position,
                            text,
                            table,
                            shape,
                            taken_out: holder.taken_out != excluded,
                        }),
                );
            }
        }
        out
    }
}

/// Whether the entries of the contracts of `kind` are judged when the rules `selection` runs:
/// one of the rules reporting for the kind ([`crate::contract_table_of_rule`]) runs. A contract
/// whose rules do not run guards nothing either way, and is not validated.
pub(crate) fn judges_entries_of(kind: &str, selection: &RuleSelection) -> bool {
    (crate::CORE_RULES.iter()).any(|r| {
        crate::contract_table_of_rule(r.code) == Some(kind) && selection.is_enabled(r.code)
    })
}

/// Every key of the contracts of `config` whose entries are judged, in configuration order, of
/// the kinds whose rules `selection` runs: a contract whose rules do not run guards nothing
/// either way, and is not validated.
fn judged_keys<'c>(config: &'c HekiConfig, selection: Option<&RuleSelection>) -> Vec<Key<'c>> {
    use Definition::{CallTarget, Class, Function, Scope};
    use Shape::{Attribute, Definition as Def, Imported, Module, Package, Producer};
    fn push<'c>(
        out: &mut Vec<Key<'c>>,
        (index, name): (usize, &str),
        lists: &[(&'static str, Listed<'c>, Shape)],
    ) {
        for &(context, entries, shape) in lists {
            out.push(Key {
                contract: name.to_owned(),
                index,
                context,
                entries,
                shape,
            });
        }
    }
    // The contracts of a kind, when one of its rules runs.
    fn running<'c, T>(
        contracts: &'c [T],
        kind: &str,
        selection: Option<&RuleSelection>,
    ) -> &'c [T] {
        if selection.is_none_or(|s| judges_entries_of(kind, s)) {
            contracts
        } else {
            &[]
        }
    }
    let mut out = Vec::new();
    let write_owners = running(&config.write_owners, "write-owners", selection);
    for (i, r) in write_owners.iter().enumerate() {
        let lists = [
            (
                "write-owners.targets",
                Listed::Attributes(&r.targets),
                Attribute,
            ),
            (
                "write-owners.allowed-writers",
                Listed::Functions(&r.allowed_writers),
                Def(Function),
            ),
            (
                "write-owners.forbidden-writers",
                Listed::Functions(&r.forbidden_writers),
                Def(Function),
            ),
            (
                "write-owners.guarded-by",
                Listed::Texts(r.guarded_by.as_slice()),
                Attribute,
            ),
            (
                "write-owners.allowed-protocols",
                Listed::Classes(&r.allowed_protocols, Subclasses::Covered),
                Def(Class),
            ),
        ];
        push(&mut out, (i, &r.name), &lists);
    }
    let read_owners = running(&config.read_owners, "read-owners", selection);
    for (i, r) in read_owners.iter().enumerate() {
        let lists = [
            (
                "read-owners.targets",
                Listed::Attributes(&r.targets),
                Attribute,
            ),
            (
                "read-owners.allowed-readers",
                Listed::Functions(&r.allowed_readers),
                Def(Function),
            ),
            (
                "read-owners.forbidden-readers",
                Listed::Functions(&r.forbidden_readers),
                Def(Function),
            ),
            (
                "read-owners.guarded-by",
                Listed::Texts(r.guarded_by.as_slice()),
                Attribute,
            ),
            (
                "read-owners.allowed-protocols",
                Listed::Classes(&r.allowed_protocols, Subclasses::Covered),
                Def(Class),
            ),
        ];
        push(&mut out, (i, &r.name), &lists);
    }
    let call_owners = running(&config.call_owners, "call-owners", selection);
    for (i, r) in call_owners.iter().enumerate() {
        let lists = [
            (
                "call-owners.targets",
                Listed::CallTargets(&r.targets),
                Def(CallTarget),
            ),
            (
                "call-owners.allowed-callers",
                Listed::Functions(&r.allowed_callers),
                Def(Function),
            ),
            (
                "call-owners.forbidden-callers",
                Listed::Functions(&r.forbidden_callers),
                Def(Function),
            ),
            (
                "call-owners.allowed-protocols",
                Listed::Classes(&r.allowed_protocols, Subclasses::Covered),
                Def(Class),
            ),
        ];
        push(&mut out, (i, &r.name), &lists);
    }
    let boundaries = running(&config.effect_boundaries, "effect-boundaries", selection);
    for (i, r) in boundaries.iter().enumerate() {
        let lists = [
            (
                "effect-boundaries.scopes",
                Listed::Scopes(&r.scopes),
                Def(Scope),
            ),
            (
                "effect-boundaries.exclude",
                Listed::Functions(&r.exclude),
                Def(Scope),
            ),
            (
                "effect-boundaries.forbid-writes",
                Listed::Attributes(&r.forbid_writes),
                Attribute,
            ),
            (
                "effect-boundaries.allow-writes",
                Listed::Attributes(&r.allow_writes),
                Attribute,
            ),
            (
                "effect-boundaries.forbid-reads",
                Listed::Attributes(&r.forbid_reads),
                Attribute,
            ),
            (
                "effect-boundaries.allow-reads",
                Listed::Attributes(&r.allow_reads),
                Attribute,
            ),
            (
                "effect-boundaries.forbid-calls",
                Listed::Texts(&r.forbid_calls),
                Def(CallTarget),
            ),
            (
                "effect-boundaries.allow-calls",
                Listed::Functions(&r.allow_calls),
                Def(Scope),
            ),
        ];
        push(&mut out, (i, &r.name), &lists);
    }
    let returns = running(&config.readonly_returns, "readonly-returns", selection);
    for (i, r) in returns.iter().enumerate() {
        let lists = [(
            "readonly-returns.producers",
            Listed::Texts(&r.producers),
            Producer,
        )];
        push(&mut out, (i, &r.name), &lists);
    }
    let invalidation = running(&config.invalidation, "invalidation", selection);
    for (i, r) in invalidation.iter().enumerate() {
        let lists = [
            ("invalidation.targets", Listed::Texts(&r.targets), Attribute),
            (
                "invalidation.invalidators",
                Listed::Functions(&r.invalidators),
                Def(Function),
            ),
            (
                "invalidation.allowed-writers",
                Listed::Functions(&r.allowed_writers),
                Def(Function),
            ),
        ];
        push(&mut out, (i, &r.name), &lists);
    }
    let walks = running(&config.walk_mirrors, "walk-mirrors", selection);
    for (i, r) in walks.iter().enumerate() {
        let lists = [
            (
                "walk-mirrors.home",
                Listed::Walks(r.home.as_slice()),
                Def(Function),
            ),
            (
                "walk-mirrors.mirrors",
                Listed::Walks(&r.mirrors),
                Def(Function),
            ),
            (
                "walk-mirrors.ends-at",
                Listed::Functions(&r.ends_at),
                Def(Function),
            ),
        ];
        push(&mut out, (i, &r.name), &lists);
    }
    let imports = running(&config.import_boundaries, "import-boundaries", selection);
    for (i, r) in imports.iter().enumerate() {
        let lists = [
            (
                "import-boundaries.importers",
                Listed::Texts(r.importers.as_deref().unwrap_or_default()),
                Module,
            ),
            (
                "import-boundaries.exclude",
                Listed::ImportExclusions(&r.exclude),
                Module,
            ),
            (
                "import-boundaries.allow-imports",
                Listed::Texts(&r.allow_imports),
                Imported,
            ),
            (
                "import-boundaries.forbid-imports",
                Listed::Texts(&r.forbid_imports),
                Imported,
            ),
            (
                "import-boundaries.entry-packages",
                Listed::Texts(&r.entry_packages),
                Package,
            ),
            (
                "import-boundaries.relative-imports",
                Listed::Texts(&r.relative_imports),
                Module,
            ),
        ];
        push(&mut out, (i, &r.name), &lists);
    }
    out
}

/// The names a class has.
#[derive(Default)]
struct ClassNames<'a> {
    names: FxHashSet<&'a str>,
    /// Whether the code may give the class any attribute: it or a project base stores attributes
    /// heki cannot name, or the code writes names computed at run time on objects typed with one
    /// of them (which may be instances of the class).
    unnamed: bool,
}

/// What the entries are matched against: the project's functions and classes, and the names
/// the classes have.
struct ProjectNames<'a> {
    functions: Vec<&'a FuncKey>,
    /// The fqn of each of `functions`, in their order: built once for all the entries judged.
    fqns: Vec<String>,
    /// The functions by the last part of each spelling of their qualname ([`def_spellings`]:
    /// `Parser.__run` and `Parser._Parser__run`), as the matchers accept either.
    functions_by_last: FxHashMap<Cow<'a, str>, Vec<&'a FuncKey>>,
    /// The functions by each part of their module and of each spelling of their qualname, as
    /// positions in `functions`: those a module, class, or function of that name may hold.
    functions_within: FxHashMap<Cow<'a, str>, Vec<usize>>,
    classes: Arc<ContractClasses>,
    /// The attributes and constant `__dict__` keys the code writes on objects typed with each
    /// class (fqn), and the attributes and keys it reads through the namespace of one.
    accessed: FxHashMap<&'a str, FxHashSet<&'a str>>,
    /// The constant `__dict__` keys the code reads directly on objects typed with each class
    /// (fqn): a key that exists only where some code writes it, which a read-owners target
    /// matches all the same.
    dict_read: FxHashMap<&'a str, FxHashSet<&'a str>>,
    /// The attributes and constant `__dict__` keys the code writes, and the target names it reads
    /// or calls, on objects heki cannot type: each may be any class's.
    on_unknown: FxHashSet<&'a str>,
    /// The classes (fqn) the code writes attributes named at run time on.
    computed: FxHashSet<&'a str>,
    /// `unmatched-contract-entries = "error"`: an entry naming none of the known names of a
    /// class the code gives attributes named at run time is reported too.
    strict: bool,
    /// The names each class has ([`Self::names_of`]), found once, without and with the keys only
    /// read.
    names: [FxHashMap<String, ClassNames<'a>>; 2],
    /// The names each class gives its instances and subclasses itself, found once: every class
    /// below it has them too.
    own_names: FxHashMap<String, ClassNames<'a>>,
    /// The top-level modules of the analyzed files.
    project_modules: FxHashSet<&'a str>,
    /// The modules of the analyzed files and the packages holding them, namespace packages
    /// included: what a module pattern may name.
    modules: FxHashSet<&'a str>,
    /// The packages whose `__init__.py` holds no code ([`holds_no_code`]).
    empty_packages: FxHashSet<&'a str>,
    /// The top-level modules outside the project heki knows the analyzed files to use: those
    /// their module-level imports name.
    imported_outside: FxHashSet<&'a str>,
    /// The symbols outside the project the analyzed files call and read that a contract names
    /// ([`heki_effect::FileSummary::external_accesses`]).
    outside_calls: FxHashSet<&'a str>,
    outside_reads: FxHashSet<&'a str>,
    /// The names outside the project the analyzed files write.
    outside_writes: FxHashSet<&'a str>,
    /// The forms of the functions and of the classes ([`WrittenForms`]) and the last parts of
    /// the functions' qualnames, sorted and each once: what the names like an entry that matches
    /// nothing are found among, built when an entry first needs them.
    function_forms: Option<WrittenForms>,
    class_forms: Option<WrittenForms>,
    /// The comparisons finding names like the entries may still take.
    nearest_left: NearestBudget,
}

/// The comparisons that finding the names like the entries that match nothing
/// ([`UnmatchedEntry::nearest`]) may take in a run, per function and class of the project, and
/// at least. Each entry is compared with every name one part away from it, so thousands of
/// entries naming nothing in a module of thousands of functions would compare every pair. An
/// entry past the budget is reported without names.
const NEAREST_COMPARISONS_PER_DEFINITION: usize = 64;
const MIN_NEAREST_COMPARISONS: usize = 4_096;

/// The comparisons left to find names like the entries ([`NEAREST_COMPARISONS_PER_DEFINITION`]).
pub(crate) struct NearestBudget(usize);

impl NearestBudget {
    /// The names `nearest` finds by `comparisons` more, when they fit the budget, which they then
    /// take; else none. Comparisons that do not fit take nothing, so a later entry with fewer
    /// names one part away may still get its names.
    pub(crate) fn offer<T>(
        &mut self,
        comparisons: usize,
        nearest: impl FnOnce() -> Vec<T>,
    ) -> Vec<T> {
        let Some(left) = self.0.checked_sub(comparisons) else {
            return Vec::new();
        };
        self.0 = left;
        nearest()
    }
}

/// The forms one kind of definition is written in, but the names heki makes up (`<module>`,
/// `<lambda>`), in the order of the definitions, each with the index of its definition. They
/// are indexed by what holds their last part and by that part, apart for the forms with a
/// module part, so that an entry is compared only with the forms one part away from it
/// ([`nearest_written`]).
struct WrittenForms {
    forms: Vec<(usize, String)>,
    /// Positions in `forms` by whether the form has a module part (1) or not (0), then by what
    /// holds its last part ([`split_holder`]).
    by_holder: [FxHashMap<String, Vec<usize>>; 2],
    /// Positions in `forms` by whether the form has a module part, then by its last part.
    by_last: [FxHashMap<String, Vec<usize>>; 2],
}

impl WrittenForms {
    fn new(definitions: impl Iterator<Item = Vec<String>>) -> Self {
        let mut out = Self {
            forms: Vec::new(),
            by_holder: Default::default(),
            by_last: Default::default(),
        };
        for (i, forms) in definitions.enumerate() {
            for form in forms.into_iter().filter(|f| !f.contains('<')) {
                let with_module = usize::from(form.contains(':'));
                let (holder, last) = split_holder(&form);
                let at = out.forms.len();
                (out.by_holder[with_module].entry(holder.to_owned()))
                    .or_default()
                    .push(at);
                (out.by_last[with_module].entry(last.to_owned()))
                    .or_default()
                    .push(at);
                out.forms.push((i, form));
            }
        }
        out
    }

    /// The positions of the forms written as `entry` is (with a module part or without one)
    /// that have its holder, and of those that have its last part.
    fn one_part_away(&self, entry: &str) -> [&[usize]; 2] {
        fn at<'i>(index: &'i FxHashMap<String, Vec<usize>>, key: &str) -> &'i [usize] {
            index.get(key).map_or(&[], Vec::as_slice)
        }
        let with_module = usize::from(entry.contains(':'));
        let (holder, last) = split_holder(entry);
        [
            at(&self.by_holder[with_module], holder),
            at(&self.by_last[with_module], last),
        ]
    }
}

impl<'a> ProjectNames<'a> {
    fn new(cx: &CheckContext<'a>) -> Self {
        let empty_packages: FxHashSet<&'a str> = (cx.index.files.values())
            .filter(|f| f.decls.is_package && holds_no_code(f))
            .map(|f| f.module_name.as_str())
            .collect();
        // The body of such a package is no code an entry may name.
        let mut defined = cx.defined_functions();
        defined.retain(|(key, _)| {
            key.qualname != "<module>" || !empty_packages.contains(key.module.as_str())
        });
        let mut functions_by_last: FxHashMap<Cow<'a, str>, Vec<&FuncKey>> = FxHashMap::default();
        let mut functions_within: FxHashMap<Cow<'a, str>, Vec<usize>> = FxHashMap::default();
        let mut accessed: FxHashMap<&str, FxHashSet<&str>> = FxHashMap::default();
        let mut dict_read: FxHashMap<&str, FxHashSet<&str>> = FxHashMap::default();
        let (mut on_unknown, mut computed) = (FxHashSet::default(), FxHashSet::default());
        let mut fqns = Vec::with_capacity(defined.len());
        for (at, &(key, s)) in defined.iter().enumerate() {
            on_unknown.extend(s.unresolved_access_sites.iter().map(|a| a.name.as_str()));
            for w in &s.unresolved_write_sites {
                match &w.what {
                    Unresolved::Receiver(attr) => {
                        on_unknown.insert(attr.as_str());
                    }
                    Unresolved::Name(class) => {
                        computed.insert(class.as_str());
                    }
                    // Any attribute of any class: counting it would leave no entry judged.
                    Unresolved::Anything => {}
                    // A name the instance has already: it adds none; an item is no name, and a
                    // module's name no class's.
                    Unresolved::Existing(_)
                    | Unresolved::Items(_)
                    | Unresolved::Module(_)
                    | Unresolved::AnyModule(_) => {}
                }
            }
            let mut parts: Vec<Cow<'a, str>> = key.module.split('.').map(Cow::Borrowed).collect();
            let mut lasts: Vec<Cow<'a, str>> = Vec::new();
            let fqn = key.fqn();
            for (_, qualname) in def_spellings(&fqn, &key.qualname) {
                let spelled = dotted_parts(qualname);
                lasts.extend(spelled.last().cloned());
                parts.extend(spelled);
            }
            fqns.push(fqn);
            lasts.dedup();
            for last in lasts {
                functions_by_last.entry(last).or_default().push(key);
            }
            parts.sort_unstable();
            parts.dedup();
            for part in parts {
                functions_within.entry(part).or_default().push(at);
            }
            let writes = (s.typed_field_write_sites.iter()).map(|w| (&w.class_qualname, &w.attr));
            let reads =
                (s.typed_field_read_sites.iter()).map(|r| (r.kind, &r.class_qualname, &r.attr));
            for (class, attr) in writes {
                accessed.entry(class).or_default().insert(attr);
            }
            for (kind, class, attr) in reads {
                // A key read through the namespace exists only where some code writes it.
                let seen = if kind == ReadKind::DictDirect {
                    &mut dict_read
                } else {
                    &mut accessed
                };
                seen.entry(class).or_default().insert(attr);
            }
        }
        let classes = project_classes(cx);
        let mut outside_calls = FxHashSet::default();
        let mut outside_reads = FxHashSet::default();
        let mut outside_writes = FxHashSet::default();
        for &(key, _) in &defined {
            for (_, a) in cx.external_accesses(key) {
                match a.kind {
                    AccessKind::Call => outside_calls.insert(a.name.as_str()),
                    AccessKind::Read => outside_reads.insert(a.name.as_str()),
                    AccessKind::Write(_) => outside_writes.insert(a.name.as_str()),
                    AccessKind::ImportProbe
                    | AccessKind::NamespaceRead(_)
                    | AccessKind::OwnGlobalRead
                    | AccessKind::NamespaceWrite(_)
                    | AccessKind::ModuleRead(_) => false,
                };
            }
        }
        let top_level = |module: &'a str| module.split('.').next().unwrap_or(module);
        let project_modules: FxHashSet<&str> = (cx.index.files.values())
            .map(|f| top_level(&f.module_name))
            .collect();
        let mut modules: FxHashSet<&str> = FxHashSet::default();
        for module in cx.index.files.values().map(|f| f.module_name.as_str()) {
            modules.insert(module);
            modules.extend(module.match_indices('.').map(|(at, _)| &module[..at]));
        }
        let imported_outside = (cx.index.files.values())
            .flat_map(|f| f.decls.imports.values())
            .map(|fqn| top_level(fqn))
            .filter(|m| !project_modules.contains(m))
            .collect();
        let definitions = defined.len() + classes.len();
        Self {
            project_modules,
            modules,
            empty_packages,
            imported_outside,
            outside_calls,
            outside_reads,
            outside_writes,
            functions: defined.into_iter().map(|(key, _)| key).collect(),
            fqns,
            functions_by_last,
            functions_within,
            classes,
            accessed,
            dict_read,
            on_unknown,
            computed,
            strict: cx.config.lint.unmatched_contract_entries == Some(UnmatchedEntries::Error),
            names: Default::default(),
            own_names: FxHashMap::default(),
            function_forms: None,
            class_forms: None,
            nearest_left: NearestBudget(
                (NEAREST_COMPARISONS_PER_DEFINITION * definitions).max(MIN_NEAREST_COMPARISONS),
            ),
        }
    }

    /// The functions whose names look like `entry`, written as `entry` is ([`nearest_written`]).
    fn nearest_functions(&mut self, entry: &str) -> Vec<String> {
        let functions = &self.functions;
        let written = (self.function_forms).get_or_insert_with(|| {
            WrittenForms::new(functions.iter().map(|k| {
                vec![
                    k.qualname.clone(),
                    k.fqn(),
                    format!("{}:{}", k.module, k.qualname),
                ]
            }))
        });
        nearest_written(entry, written, &mut self.nearest_left)
            .into_iter()
            .map(|(_, n)| n)
            .collect()
    }

    /// The classes (by index in [`Self::classes`]) whose names look like `entry`
    /// ([`nearest_written`]).
    fn nearest_classes(&mut self, entry: &str) -> Vec<(usize, String)> {
        let classes = &self.classes;
        let written = (self.class_forms)
            .get_or_insert_with(|| WrittenForms::new(classes.iter().map(written_forms)));
        nearest_written(entry, written, &mut self.nearest_left)
    }

    /// Whether `entry` of the `call-owners` or `read-owners` targets or of the `invalidators`
    /// (`context`) names code outside the project: a symbol outside the project the analyzed files call or read, or any
    /// symbol of a module outside the project, which heki cannot list. An `<external>` entry, or
    /// one whose first name is a module of the standard library or a module the analyzed files
    /// import from outside the project (`sys._getframe`), is a rule about any use of that code,
    /// now or later. An entry whose first name is a module of the project names project code,
    /// also where the analyzed files leave out the module defining it. An entry of the other
    /// keys that may name code outside the project ([`JUDGED_BY_FIRST_NAME`]) names project
    /// code only then, or when it is a short name of a class or module of the project
    /// ([`Self::starts_like_project_code`]).
    fn names_outside(
        &self,
        kb: &EffectiveEcosystemKb,
        context: &'static str,
        entry: &str,
    ) -> Result<bool, RuleConfigError> {
        let used = match context {
            "call-owners.targets" | "invalidation.invalidators" => &self.outside_calls,
            "read-owners.targets" => &self.outside_reads,
            "write-owners.targets" => &self.outside_writes,
            _ if JUDGED_BY_FIRST_NAME.contains(&context) => {
                let first = entry.split(['.', ':']).next().unwrap_or(entry);
                return Ok(!self.project_modules.contains(first)
                    && !(self.starts_like_project_code(context, entry, first)));
            }
            _ => return Ok(false),
        };
        // A write target naming entries names them under the name holding them.
        let name = named_part(entry);
        let first = name.split('.').next().unwrap_or(name);
        if name.contains(':') || self.project_modules.contains(first) {
            return Ok(false);
        }
        // An invalidator names code outside the project by its full name, as MUT208 matches the
        // calls: `<external>`, and the other names of a class, are forms of the owner targets.
        let full_names = context == "invalidation.invalidators";
        let matcher = if full_names {
            FunctionMatcher::named(name, context)?
        } else {
            FunctionMatcher::outside_names(kb, name, context)?
        };
        let external = matcher.names_outside_only() && !full_names;
        let used_module = |text: &str| {
            let first = text.split('.').next().unwrap_or(text);
            heki_env::is_stdlib_module(first) || self.imported_outside.contains(first)
        };
        Ok(external
            || used.iter().any(|s| matcher.names_external(s))
            || name.contains('.') && matcher.wholes().any(|w| used_module(w.name().text())))
    }

    /// Whether a short entry of a key naming functions, methods, or attributes starts with a name
    /// of the project, which says it names project code as `pkg.store:Base.run` does: a class
    /// (`Base.run`, `Outer.Inner.run`) or a module below the top level (`store.Base.run`).
    /// An entry with a module part, a glob first name, or a first name of the standard library
    /// or of a module the analyzed files import from outside the project may name code outside
    /// it, and a name that exists nowhere in the project cannot be told from one.
    fn starts_like_project_code(&self, context: &str, entry: &str, first: &str) -> bool {
        !context.starts_with("import-boundaries.")
            && !entry.contains(':')
            && !has_glob_syntax(first)
            && !heki_env::is_stdlib_module(first)
            && !self.imported_outside.contains(first)
            && (self.classes.ending_in(first).next().is_some()
                || self.modules.iter().any(|m| last_part(m) == first))
    }

    /// What a literal `read-owners` target naming code outside the project ([`Self::names_outside`])
    /// names none of when the analyzed files call what it names and never read it, judged only
    /// with `unmatched-contract-entries = "error"`: a call reads the name only where a library
    /// `__getattr__` serves it (`pytest.mark.skip`), so a target naming a function outside the
    /// project (`pytest.skip`) that the files only call can never match. A glob is a rule
    /// about any use, now or later.
    fn only_called(
        &self,
        kb: &EffectiveEcosystemKb,
        context: &'static str,
        entry: &str,
    ) -> Result<Option<Missing>, RuleConfigError> {
        let name = named_part(entry);
        if context != "read-owners.targets" || !self.strict || has_glob_syntax(name) {
            return Ok(None);
        }
        let matcher = FunctionMatcher::outside_names(kb, name, context)?;
        let used = |names: &FxHashSet<&str>| names.iter().any(|s| matcher.names_external(s));
        if used(&self.outside_reads) || !used(&self.outside_calls) {
            return Ok(None);
        }
        let names_no = "read outside the project (only calls of it, and no library \
                        `__getattr__` heki knows serves it)";
        Ok(Some(Missing::new(names_no.to_owned(), Vec::new())))
    }

    /// The functions a pattern whose last part is literal may name: those whose qualname ends
    /// in that part, as every name it matches does.
    fn candidates(&self, text: &str) -> &[&'a FuncKey] {
        (self.functions_by_last.get(last_name(text))).map_or(&[], Vec::as_slice)
    }

    /// Whether `pattern` names a function of the project or a module, class, or function holding
    /// one ([`DottedPattern::names_within`]). `part`, when known, is a dotted part every name
    /// the pattern matches ends in: only the functions with that part are tried.
    fn names_within(&self, pattern: &DottedPattern, part: Option<&str>) -> bool {
        self.within(pattern, part, DottedPattern::names_within)
    }

    /// Whether `pattern`, a dotted name without a module part, names a module of the project
    /// that holds a function: a bare module in a list of code names the module's own code.
    fn names_module_code(&self, pattern: &DottedPattern) -> bool {
        let last = (pattern.name().literal_last()).filter(|_| pattern.module().is_none());
        (last
            .and_then(|last| self.functions_within.get(last))
            .into_iter()
            .flatten())
        .any(|&at| pattern.name().is_match(&self.functions[at].module))
    }

    /// What an entry naming nothing names none of when it names a package whose `__init__.py`
    /// holds no code ([`Self::empty_packages`]): only that package, which leaves out the modules
    /// below it, so it guards or allows nothing.
    fn names_only_empty_package(&self, entry: &str) -> Option<Missing> {
        if !self.empty_packages.contains(entry) {
            return None;
        }
        let below = format!("{entry}.");
        let hint = if self.modules.iter().any(|m| m.starts_with(&below)) {
            format!(": `{entry}.*` names the package and the modules below it")
        } else {
            String::new()
        };
        Some(Missing {
            selection: Some(format!(
                "names only the package `{entry}`, whose `__init__.py` holds no code{hint}"
            )),
            ..Missing::new("module".to_owned(), Vec::new())
        })
    }

    /// [`Self::names_within`] by [`DottedPattern::holds`]: a package holds the functions of its
    /// submodules.
    fn holds(&self, pattern: &DottedPattern, part: Option<&str>) -> bool {
        self.within(pattern, part, DottedPattern::holds)
    }

    fn within(
        &self,
        pattern: &DottedPattern,
        part: Option<&str>,
        test: fn(&DottedPattern, &str, &str) -> bool,
    ) -> bool {
        let names = |&at: &usize| test(pattern, &self.fqns[at], &self.functions[at].qualname);
        match part {
            Some(part) => (self.functions_within.get(part)).is_some_and(|at| at.iter().any(names)),
            None => (0..self.functions.len()).any(|at| names(&at)),
        }
    }

    /// The classes a pattern whose text is `text` may name, as [`Self::candidates`] does.
    fn candidate_classes(&self, text: &str) -> impl Iterator<Item = &ContractClass> {
        let last = last_name(text);
        let picked: Box<dyn Iterator<Item = &ContractClass>> = if has_glob_syntax(last) {
            Box::new(self.classes.iter())
        } else {
            Box::new(self.classes.ending_in(last))
        };
        picked
    }

    /// The names `class` has: those it and its project bases declare, and those the code
    /// accesses on objects typed with it. A `__dict__` key the code only reads counts when
    /// `with_dict_reads`.
    fn names_of(
        &mut self,
        cx: &CheckContext<'a>,
        class: &str,
        with_dict_reads: bool,
    ) -> &ClassNames<'a> {
        let found = usize::from(with_dict_reads);
        if !self.names[found].contains_key(class) {
            let mut has = ClassNames::default();
            for c in std::iter::once(class.to_owned()).chain(cx.decls.ancestors_of(class)) {
                let own = (self.own_names.entry(c)).or_insert_with_key(|c| ClassNames {
                    names: cx.decls.declared_names(c).into_iter().collect(),
                    unnamed: self.computed.contains(c.as_str()) || cx.decls.adds_unnamed_attrs(c),
                });
                has.names.extend(&own.names);
                has.unnamed |= own.unnamed;
            }
            has.names
                .extend(self.accessed.get(class).into_iter().flatten());
            if with_dict_reads {
                has.names
                    .extend(self.dict_read.get(class).into_iter().flatten());
            }
            self.names[found].insert(class.to_owned(), has);
        }
        &self.names[found][class]
    }
}

/// The last part of a qualname (`save` of `Store.save`).
fn last_part(qualname: &str) -> &str {
    qualname.rsplit('.').next().unwrap_or(qualname)
}

/// The dotted parts of `path`, borrowed as `path` is.
fn dotted_parts(path: Cow<'_, str>) -> Vec<Cow<'_, str>> {
    match path {
        Cow::Borrowed(p) => p.split('.').map(Cow::Borrowed).collect(),
        Cow::Owned(p) => p
            .split('.')
            .map(|part| Cow::Owned(part.to_owned()))
            .collect(),
    }
}

/// Whether the contracts name an entry the project reads two ways ([`ambiguous_entry`]), judged
/// once for one state of the declarations ([`crate::ProjectShared`]). The answer is the
/// project's, not a file's: the checks take it without recording what judging it read, and a
/// state judged again compares its answer with the one the checks took
/// ([`Self::differs_from`]).
#[derive(Default)]
pub(crate) struct Ambiguity(OnceLock<Result<(), RuleConfigError>>);

impl Ambiguity {
    /// The answer of this state, judged the first time it is asked.
    pub(crate) fn answer(&self, cx: &CheckContext<'_>) -> Result<(), RuleConfigError> {
        self.0.get_or_init(|| ambiguous_entry(cx)).clone()
    }

    /// Whether the answers of this state and of `before` differ (not when either was never
    /// judged: no check took it).
    pub(crate) fn differs_from(&self, before: &Self) -> bool {
        crate::differ(&self.0, &before.0)
    }
}

/// The first entry of the contracts, of the kinds whose rules run, that the project reads two
/// ways ([`two_readings`]): a configuration error naming both readings. The names inside a
/// selector table (its `exclude` entries, the classes of `classes`) are judged as entries. A
/// list naming modules only (importers, packages) reads one way, and an import pair is read by
/// its imported side (the error names its `imported` value).
fn ambiguous_entry(cx: &CheckContext<'_>) -> Result<(), RuleConfigError> {
    for key in judged_keys(cx.config, Some(cx.selection)) {
        for Written {
            text: mut written,
            table,
            shape,
            ..
        } in key.written()
        {
            if matches!(shape, Shape::Module | Shape::Package) {
                continue;
            }
            let entry = match table {
                Some(TableOf::Pair(pair)) => {
                    written = pair.imported.trim();
                    written
                }
                Some(_) => continue,
                None => written,
            };
            if let Some((package, name)) = two_readings(cx.decls, entry) {
                return Err(RuleConfigError::AmbiguousName {
                    entry: written.to_owned(),
                    context: key.context,
                    package: package.to_owned(),
                    name: name.to_owned(),
                });
            }
        }
    }
    Ok(())
}

/// The package and the name through which Python reads the dotted name of `entry` two ways:
/// a module `package.name` of the project on the name's path, which `package` binds to another
/// object than the module ([`ProjectDecls::from_import`]), when the entry names that object
/// too: it ends there, or the object is a class `package` defines.
fn two_readings<'e>(decls: &ProjectDecls, entry: &'e str) -> Option<(&'e str, &'e str)> {
    let name = split_item(entry).map_or(entry, |(name, _)| name);
    let literal = |part: &str| !has_glob_syntax(part) && !part.contains([':', '(', '<']);
    let ends = (name.match_indices('.').map(|(i, _)| i)).chain([name.len()]);
    let mut start = 0;
    for end in ends {
        let part = &name[start..end];
        if !literal(part) {
            return None;
        }
        let package = &name[..start.saturating_sub(1)];
        if start > 0
            && decls.module(&name[..end]).is_some()
            && let Some(module) = decls.module(package)
            && !matches!(decls.from_import(package, part), FromImport::Submodule)
            && (end == name.len() || module.classes.contains_key(part))
        {
            return Some((package, part));
        }
        start = end + 1;
    }
    None
}

/// Whether the entries of the key `context` guard reads: a read guards the reads of a key, so a
/// key only read exists for them.
fn guards_reads(context: &str) -> bool {
    matches!(
        context,
        "read-owners.targets" | "effect-boundaries.forbid-reads"
    )
}

/// The entries of the contracts that match nothing in the analyzed files, one per kind, key,
/// text, and what the names of a `{...}` group that match nothing name none of, in
/// configuration order.
pub(crate) fn unmatched_entries(
    cx: &CheckContext<'_>,
) -> Result<Vec<UnmatchedEntry>, RuleConfigError> {
    let keys = judged_keys(cx.config, Some(cx.selection));
    let lambda_tables = &cx.config.lambda_parameters;
    let inline = cx.config.lint.inline_suppression_table();
    // Each text once, whatever the tables writing it.
    let mut seen: FxHashSet<&str> = FxHashSet::default();
    let mut scopes: Vec<&FunctionEntry> = (inline.iter().flat_map(|t| &t.allow))
        .flat_map(|a| a.scopes.iter().flatten())
        .collect();
    scopes.retain(|scope| seen.insert(scope.text()));
    if lambda_tables.is_empty() && scopes.is_empty() && keys.iter().all(|k| k.entries.is_empty()) {
        return Ok(Vec::new());
    }
    let mut names = ProjectNames::new(cx);
    let mut found: Vec<UnmatchedEntry> = Vec::new();
    // A class table's result depends on whether its key takes subclasses, so that is part of the key.
    let mut judged: FxHashMap<(&str, &str, Shape, Option<Subclasses>), Vec<usize>> =
        FxHashMap::default();
    for key in keys {
        let (kind, name) = (key.kind(), key.key());
        for (position, (entry, table)) in key.entries.iter().into_iter().enumerate() {
            let subclasses = match table {
                Some(TableOf::Class(_, subclasses)) => Some(subclasses),
                _ => None,
            };
            let at = match judged.entry((key.context, entry, key.shape, subclasses)) {
                Entry::Occupied(at) => at.into_mut(),
                Entry::Vacant(at) => {
                    let unmatched = match table {
                        Some(TableOf::Class(table, subclasses)) => {
                            unmatched_classes(cx, &names.classes, key.context, (table, subclasses))?
                        }
                        Some(TableOf::Function(table)) => {
                            unmatched_functions(cx, &names, key.shape, key.context, table)?
                        }
                        Some(TableOf::Attribute(entry, table)) => {
                            let siblings = attribute_siblings(&key, cx, (position, table));
                            let own = (entry, table);
                            unmatched_attributes(cx, &mut names, key.context, own, &siblings)?
                        }
                        Some(TableOf::Methods(text, table)) => {
                            unmatched_methods(cx, &names, key.context, (text, table))?
                        }
                        Some(TableOf::PassedTo(to)) => unmatched_passed_to(cx, to, Selects::Passed),
                        Some(TableOf::Names(table)) => {
                            let context = (kind, key.context);
                            unmatched_names(cx, &mut names, key.shape, context, table.pattern())?
                        }
                        // Judged side by side ([`Shape::ModulePair`]).
                        Some(TableOf::Pair(table)) => {
                            let pair = format!("{} -> {}", table.importer, table.imported);
                            let shape = Shape::ModulePair;
                            unmatched_names(cx, &mut names, shape, (kind, key.context), &pair)?
                        }
                        None => {
                            unmatched_names(cx, &mut names, key.shape, (kind, key.context), entry)?
                        }
                    };
                    at.insert(record(&mut found, (kind, name), entry, unmatched))
                }
            };
            let sources = &cx.config.sources;
            let place = sources.place(kind, key.index, name, position);
            let defined = sources
                .entry_at(kind, key.index, name, position)
                .map(|(_, at)| at);
            for &at in at.iter() {
                let found = &mut found[at];
                if found.contracts.last() != Some(&key.contract) {
                    found.contracts.push(key.contract.clone());
                }
                if let Some(table) = sources.contract(kind, key.index)
                    && !found.contracts_at.contains(&table.place)
                {
                    found.contracts_at.push(table.place.clone());
                }
                if let Some(defined) = defined
                    && !found.entry_at.contains(&defined.place)
                {
                    found.entry_at.push(defined.place.clone());
                }
                if let Some(place) = place
                    && !found.written_at.contains(place)
                {
                    found.written_at.push(place.clone());
                }
            }
        }
    }
    // A `lambda-parameters` table types the lambdas its passed-to table selects, for every
    // contract: it is judged as that passed-to table, at its own place, whatever rules run.
    for (position, table) in lambda_tables.iter().enumerate() {
        let to = table.passed();
        let unmatched = unmatched_passed_to(cx, &to, Selects::Lambdas);
        let at = cx.config.sources.lambda_table(position);
        for i in record(
            &mut found,
            ("lambda-parameters", "passed-to"),
            to.text(),
            unmatched,
        ) {
            found[i].entry_at.extend(at.map(|at| at.place.clone()));
        }
    }
    // The scopes of the inline-suppression allow tables name code as a list of code does. A
    // scope names something when it holds the comments of some code as the policy reads it
    // ([`crate::inline_policy::scope_holds_any`]): a function, a module body, or a class body,
    // or what it is nested in (`outer.<locals>`). The configuration keeps no place of them
    // ([`place_inline_scopes`]).
    let classes: Vec<FuncKey> = (cx.index.files.values())
        .flat_map(|f| {
            (f.decls.classes.keys()).map(|q| FuncKey {
                module: f.module_name.clone(),
                qualname: q.clone(),
            })
        })
        .collect();
    let code: Vec<&FuncKey> = cx.code_keys().into_iter().chain(&classes).collect();
    for scope in scopes {
        if crate::inline_policy::scope_holds_any(scope, &code) {
            continue;
        }
        let (entry, table) = function_entry(scope);
        let shape = Shape::Definition(Definition::Function);
        let unmatched = match table {
            Some(TableOf::Function(table)) => {
                unmatched_functions(cx, &names, shape, INLINE_SCOPES, table)?
            }
            _ => unmatched_names(cx, &mut names, shape, (INLINE_ALLOW, INLINE_SCOPES), entry)?,
        };
        record(&mut found, (INLINE_ALLOW, "scopes"), entry, unmatched);
    }
    Ok(found)
}

/// Write into `found` where the configuration `lint` rooted at `root`, read from `config_file`,
/// writes each scope of an inline-suppression allow table that names nothing: at the `scopes`
/// key of each table listing it. The configuration keeps no place of them, and only the main
/// configuration file holds `lint`, so the `n`th table writing `scopes` there is the `n`th of
/// `lint` that has them.
pub(crate) fn place_inline_scopes(
    found: &mut [UnmatchedEntry],
    root: &Path,
    config_file: Option<&Path>,
    lint: &heki_env::LintConfig,
) {
    let mut unmatched: FxHashMap<&str, Vec<usize>> = FxHashMap::default();
    for (i, entry) in found.iter().enumerate() {
        if entry.kind == INLINE_ALLOW {
            unmatched.entry(entry.entry.as_str()).or_default().push(i);
        }
    }
    if unmatched.is_empty() {
        return;
    }
    let setting = Setting {
        table: INLINE_ALLOW.to_owned(),
        entry: None,
        key: Some("scopes".to_owned()),
        value: None,
    };
    let written = config_file.map(|main| heki_env::problem::find_settings(main, &setting));
    let tables = lint.inline_suppression_table();
    let scopes = (tables.iter().flat_map(|t| &t.allow)).filter_map(|a| a.scopes.as_ref());
    let mut places: Vec<(usize, EntryPlace)> = Vec::new();
    for (scopes, (path, (line, _))) in scopes.zip(written.into_iter().flatten()) {
        let listed = scopes.iter().filter_map(|s| unmatched.get(s.text()));
        for i in listed.flatten() {
            let file = heki_env::shown_path(&path, root);
            let place = EntryPlace {
                file,
                line,
                group: None,
                reason: None,
            };
            places.push((*i, place));
        }
    }
    for (i, place) in places {
        found[i].entry_at.push(place);
    }
}

/// Add the names of `entry` (of `kind` under `key`) that name nothing to `found`, one entry for
/// each thing they name none of; the positions of those entries.
fn record(
    found: &mut Vec<UnmatchedEntry>,
    (kind, key): (&str, &str),
    entry: &str,
    unmatched: Vec<(Option<String>, Missing)>,
) -> Vec<usize> {
    let mut at: Vec<usize> = Vec::new();
    for (alternative, missing) in unmatched {
        let same = at.iter().copied().find(|&i| {
            found[i].names_no == missing.names_no
                && found[i].selection == missing.selection
                && found[i].named_at_run_time == missing.named_at_run_time
        });
        let i = same.unwrap_or_else(|| {
            found.push(UnmatchedEntry {
                kind: kind.to_owned(),
                key: key.to_owned(),
                entry: entry.to_owned(),
                contracts: Vec::new(),
                names_no: missing.names_no,
                selection: missing.selection.clone(),
                nearest: Vec::new(),
                alternatives: Vec::new(),
                named_at_run_time: missing.named_at_run_time,
                names_something: missing.names_something,
                written_at: Vec::new(),
                entry_at: Vec::new(),
                contracts_at: Vec::new(),
            });
            at.push(found.len() - 1);
            found.len() - 1
        });
        let found = &mut found[i];
        found.alternatives.extend(alternative);
        for nearest in missing.nearest {
            if found.nearest.len() < MAX_NAMED && !found.nearest.contains(&nearest) {
                found.nearest.push(nearest);
            }
        }
    }
    at
}

/// The names `entry` stands for that name nothing, each with what it names none of. Braces are
/// taken first ([`heki_env::glob::alternatives`]), in the text the rule matches as a pattern (a
/// call target without its argument list, a `Class.attr` target without its key): a name
/// names something when one of its forms does (`m:f` or `m:f.*` of `m:f{,.*}`). A name is
/// written out (as its first form) only when the entry lists several.
fn unmatched_names<'a>(
    cx: &CheckContext<'a>,
    names: &mut ProjectNames<'a>,
    shape: Shape,
    (section, context): (&'static str, &'static str),
    entry: &str,
) -> Result<Vec<(Option<String>, Missing)>, RuleConfigError> {
    let pattern = match shape {
        Shape::Attribute => {
            let base = split_item(entry).map_or(entry, |(base, _)| base);
            base.strip_suffix(heki_effect::ITEMS_ATTR).unwrap_or(base)
        }
        _ => entry,
    };
    let rest = &entry[pattern.len()..];
    // Text the glob syntax rejects is the configuration error the rule reports.
    let listed =
        heki_env::glob::alternatives(pattern).unwrap_or_else(|| vec![vec![pattern.into()]]);
    let (count, several) = (listed.len(), listed.len() > 1);
    let mut out = Vec::new();
    'names: for forms in listed {
        let mut missing: Option<Missing> = None;
        for form in &forms {
            let written = format!("{form}{rest}");
            let Some(m) = judge(cx, names, shape, (section, context), &written)? else {
                continue 'names;
            };
            match &mut missing {
                Some(first) => first.named_at_run_time |= m.named_at_run_time,
                None => missing = Some(m),
            }
        }
        out.extend(missing.map(|m| (several.then(|| format!("{}{rest}", forms[0])), m)));
    }
    // The names of a group that name something leave the entry naming them.
    let names_something = out.len() < count;
    Ok((out.into_iter())
        .map(|(name, m)| {
            let m = Missing {
                names_something,
                ..m
            };
            (name, m)
        })
        .collect())
}

/// The alternatives of the brace groups of an `attributes` glob that name no member the table
/// selects, as written (their first form). Each alternative names members by itself, as a
/// scope's alternatives do ([`unmatched_names`]): one naming none is a misspelt name the others
/// hide.
fn lacking_alternatives(
    glob: Option<&str>,
    writes: &[(&ContractTarget, &str, &str, Option<&str>)],
) -> Vec<String> {
    let listed = glob
        .and_then(heki_env::glob::alternatives)
        .unwrap_or_default();
    if listed.len() < 2 {
        return Vec::new();
    }
    let names_some = |form: &String| {
        heki_env::glob::AnyGlob::new(form)
            .is_ok_and(|glob| writes.iter().any(|&(_, _, name, _)| glob.is_match(name)))
    };
    (listed.into_iter())
        .filter(|forms| !forms.iter().any(names_some))
        .map(|mut forms| forms.swap_remove(0))
        .collect()
}

/// Why the selector table `table` of the list of classes `context` selects nothing, or one of
/// its `exclude` entries removes nothing.
fn unmatched_classes(
    cx: &CheckContext<'_>,
    classes: &ContractClasses,
    context: &'static str,
    (table, subclasses): (&ClassTable, Subclasses),
) -> Result<Vec<(Option<String>, Missing)>, RuleConfigError> {
    let why = TableSelector::new(table, context)?.unmatched(cx, classes, subclasses);
    Ok((why.into_iter())
        .map(|why| {
            let missing = Missing {
                selection: Some(why.why),
                names_something: why.selects,
                ..Missing::new(Definition::Class.names_no().to_owned(), Vec::new())
            };
            (None, missing)
        })
        .collect())
}

/// The other attribute tables of `key` that one list of `attributes` was written out as together
/// with the table at `position`: the same place in the configuration, the same classes and the
/// same `exclude` entries.
fn attribute_siblings<'c>(
    key: &Key<'c>,
    cx: &CheckContext<'_>,
    (position, own): (usize, &AttributeTable),
) -> Vec<(&'c AttributeEntry, &'c AttributeTable)> {
    let sources = &cx.config.sources;
    let place = |at: usize| {
        let (kind, name) = (key.kind(), key.key());
        sources
            .entry_at(kind, key.index, name, at)
            .map(|(_, d)| &d.place)
    };
    let own_place = place(position);
    let same = |t: &AttributeTable| {
        t.classes.as_ref().map(ClassEntry::text) == own.classes.as_ref().map(ClassEntry::text)
            && (t.exclude.iter().map(AttributeEntry::text))
                .eq(own.exclude.iter().map(AttributeEntry::text))
    };
    (key.entries.iter().into_iter().enumerate())
        .filter(|&(at, _)| at != position && own_place.is_some() && place(at) == own_place)
        .filter_map(|(_, (_, table))| {
            if let Some(TableOf::Attribute(entry, table)) = table
                && same(table)
            {
                Some((entry, table))
            } else {
                None
            }
        })
        .collect()
}

/// One write of an attribute table's selection: its target, class, attribute and the key the
/// target tells apart.
type Write<'t, 'a> = (&'t ContractTarget, &'t str, &'a str, Option<&'t str>);

/// What the targets of an attribute table select.
enum Collected<'t, 'a> {
    /// It selects nothing, for this reason.
    Early(String),
    /// A class names attributes at run time: nothing is judged.
    RunTime,
    Writes(Vec<Write<'t, 'a>>),
}

/// The writes of `targets`, one for each key a target tells apart, so an `exclude` entry is
/// matched with the key it or the table names.
fn attribute_writes<'t, 'a>(
    cx: &CheckContext<'a>,
    names: &mut ProjectNames<'a>,
    (targets, classes_text, attributes): (&'t [ContractTarget], &str, &str),
    with_dict_reads: bool,
) -> Collected<'t, 'a> {
    let mut writes: Vec<Write<'t, 'a>> = Vec::new();
    let mut named_at_run_time = false;
    for target in targets {
        if target.classes.is_empty() {
            return Collected::Early(format!(
                "selects no class: `classes = {classes_text}` names none"
            ));
        }
        let mut family: Vec<&String> = target.classes.iter().collect();
        family.sort();
        let mut selected: Vec<(&String, &'a str)> = Vec::new();
        let mut unnamed = false;
        for class in family {
            let has = names.names_of(cx, class, with_dict_reads);
            selected.extend(
                (has.names.iter())
                    .filter(|n| target.matches_attr(n))
                    .map(|n| (class, *n)),
            );
            unnamed |= has.unnamed;
        }
        if unnamed && !names.strict {
            named_at_run_time = true;
            continue;
        }
        if selected.is_empty() {
            let count = target.classes.len();
            let classes = if count == 1 { "class" } else { "classes" };
            return Collected::Early(format!(
                "selects no attribute: `classes` names {count} {classes}, `attributes = {attributes}` none of their members"
            ));
        }
        let keys = target.keys_told_apart();
        for &(c, n) in &selected {
            writes.extend(keys.iter().map(|&k| (target, c.as_str(), n, k)));
        }
    }
    if named_at_run_time {
        return Collected::RunTime;
    }
    Collected::Writes(writes)
}

/// Why a selector table of attributes (`entry`) selects no attribute of the analyzed files:
/// its `classes` entry selects no class, or (for a table there) one of its `exclude` entries
/// removes nothing, or no class it selects has a member its `attributes` glob names; or one of
/// its `exclude` entries removes nothing, or they remove every member. A member is one the code
/// declares or writes on a class of the family, or one of its bases ([`ProjectNames::names_of`]);
/// when a class of the family may be given names computed at run time, which heki cannot list,
/// no absence is claimed unless `unmatched-contract-entries = "error"` asks for it.
fn unmatched_attributes<'a>(
    cx: &CheckContext<'a>,
    names: &mut ProjectNames<'a>,
    context: &'static str,
    (entry, table): (&AttributeEntry, &AttributeTable),
    siblings: &[(&AttributeEntry, &AttributeTable)],
) -> Result<Vec<(Option<String>, Missing)>, RuleConfigError> {
    let found = |why: Unselected| {
        let names_no = "attribute, method, or `__dict__` key".to_owned();
        let missing = Missing {
            selection: Some(why.why),
            names_something: why.selects,
            ..Missing::new(names_no, Vec::new())
        };
        vec![(None, missing)]
    };
    let section = context.split_once('.').map_or(context, |(kind, _)| kind);
    let targets = parse_targets(
        cx,
        &names.classes,
        std::slice::from_ref(entry),
        section,
        context,
    );
    let targets = targets?;
    if let Some(ClassEntry::Table(classes)) = &table.classes
        && let Some(unselected) =
            TableSelector::new(classes, context)?.unmatched(cx, &names.classes, Subclasses::Covered)
    {
        let why = format!("its `classes` table {}", unselected.why);
        return Ok(found(Unselected { why, ..unselected }));
    }
    // The configuration admits an attribute table only with both keys.
    let classes_text = (table.classes.as_ref())
        .expect("an attribute table names classes")
        .text();
    let attributes = table.attributes_glob().unwrap_or_default();
    let with_dict_reads = guards_reads(context);
    let writes = match attribute_writes(
        cx,
        names,
        (&targets, classes_text, attributes),
        with_dict_reads,
    ) {
        Collected::Early(why) => return Ok(found(Unselected::nothing(why))),
        Collected::RunTime => return Ok(Vec::new()),
        Collected::Writes(writes) => writes,
    };
    // What the table selects after all its `exclude` entries.
    let selects = (writes.iter()).any(|&(t, c, n, k)| t.matches_entry(c, n, k));
    let lacking = lacking_alternatives(table.attributes_glob(), &writes);
    if !lacking.is_empty() {
        let (alternatives, them) = match lacking.len() {
            1 => ("alternative", "it names"),
            _ => ("alternatives", "they name"),
        };
        let quoted = listed(&lacking, |a| format!("`{a}`"));
        return Ok(found(Unselected {
            why: format!(
                "names no attribute through the `attributes` {alternatives} {quoted}: no member of the classes it selects is one {them}"
            ),
            selects,
        }));
    }
    // Each target holds the table's `exclude` entries, in order. An `attributes` list is written
    // out as one table per entry, so an `exclude` entry is judged over the writes of all of them.
    let mut others = Vec::new();
    for sibling in siblings {
        let one = std::slice::from_ref(sibling.0);
        let sibling_targets = parse_targets(cx, &names.classes, one, section, context)?;
        others.push((
            sibling_targets,
            sibling.1.attributes_glob().unwrap_or_default(),
        ));
    }
    let mut removed = vec![false; table.exclude.len()];
    let mut mark = |writes: &[Write<'_, '_>]| {
        for (j, removed) in removed.iter_mut().enumerate() {
            *removed |= writes
                .iter()
                .any(|&(t, c, n, k)| t.exclude[j].matches_entry(c, n, k));
        }
    };
    mark(&writes);
    for (sibling_targets, glob) in &others {
        // Siblings name the same classes, so none of them names attributes at run time (the
        // table itself returned above when its classes do).
        let collected = attribute_writes(
            cx,
            names,
            (sibling_targets, classes_text, glob),
            with_dict_reads,
        );
        if let Collected::Writes(writes) = collected {
            mark(&writes);
        }
    }
    if let Some((_, written)) = (table.exclude.iter().enumerate()).find(|&(j, _)| !removed[j]) {
        return Ok(found(Unselected::excluding_nothing(
            written.text(),
            selects,
        )));
    }
    if !selects {
        return Ok(found(Unselected::nothing(
            "selects nothing after `exclude`".to_owned(),
        )));
    }
    Ok(Vec::new())
}

/// Why an attribute table of `call-owners` targets (`text`, as written) names no method of the
/// analyzed files: its `classes` entry selects no class, or none of them defines a method its
/// `attributes` glob names, or its `exclude` entries remove them all.
fn unmatched_methods(
    cx: &CheckContext<'_>,
    names: &ProjectNames<'_>,
    context: &'static str,
    (text, table): (&str, &AttributeTable),
) -> Result<Vec<(Option<String>, Missing)>, RuleConfigError> {
    if !selected_methods(cx, &names.classes, (text, table), context)?.is_empty() {
        return Ok(Vec::new());
    }
    let why = format!(
        "selects no method: `classes` names no class that defines a method `attributes = {}` names, or `exclude` takes them all out",
        table.attributes_glob().unwrap_or_default()
    );
    let missing = Missing {
        selection: Some(why),
        ..Missing::new(Definition::Function.names_no().to_owned(), Vec::new())
    };
    Ok(vec![(None, missing)])
}

/// Why a selector table of functions selects no function of the analyzed files, or one of its
/// `exclude` entries removes nothing.
fn unmatched_functions(
    cx: &CheckContext<'_>,
    names: &ProjectNames<'_>,
    shape: Shape,
    context: &'static str,
    table: &FunctionTable,
) -> Result<Vec<(Option<String>, Missing)>, RuleConfigError> {
    let selector = FunctionSelector::new(table, context)?;
    // A table of `scopes` or of a list of code selects the code nested in what it selects, as a
    // scope pattern does.
    let selector = match shape {
        Shape::Definition(Definition::Scope) => selector.covering_nested(),
        Shape::Definition(Definition::Function) if lists_code(context) => {
            selector.covering_nested()
        }
        _ => selector,
    };
    let found = |why: Unselected| {
        let missing = Missing {
            selection: Some(why.why),
            names_something: why.selects,
            ..Missing::new(Definition::Function.names_no().to_owned(), Vec::new())
        };
        Ok(vec![(None, missing)])
    };
    // A class body is code a list of code and a scope select, and a call target names the
    // class's construction. An invalidator is a function the code calls.
    let code = match lists_code(context) {
        true => cx.code_keys(),
        false => names.functions.clone(),
    };
    if let Some(why) = selector.unmatched(cx.decls, &code) {
        return found(why);
    }
    Ok(Vec::new())
}

/// What an entry that matches nothing names none of ([`UnmatchedEntry`]).
struct Missing {
    /// Why a selector table selects nothing, in the words of the message.
    selection: Option<String>,
    names_no: String,
    nearest: Vec<String>,
    named_at_run_time: bool,
    /// [`UnmatchedEntry::names_something`].
    names_something: bool,
}

impl Missing {
    fn new(names_no: String, nearest: Vec<String>) -> Self {
        Self {
            selection: None,
            names_no,
            nearest,
            named_at_run_time: false,
            names_something: false,
        }
    }
}

/// `None` when `entry` (of `shape`, under `context` of `section`) names something in the
/// analyzed files, else what it names none of and the existing names like it. An entry whose
/// last part is a glob is a rule about every name it may match, now or later: it names
/// something when what holds that part does ([`glob_holder_named`]), which every name it
/// matches is held by.
fn judge<'a>(
    cx: &CheckContext<'a>,
    names: &mut ProjectNames<'a>,
    shape: Shape,
    (section, context): (&'static str, &'static str),
    entry: &str,
) -> Result<Option<Missing>, RuleConfigError> {
    let definition = match shape {
        // Each side is a module pattern, whose first name says whether it is judged.
        Shape::ModulePair => {
            for (side, shape) in entry.split("->").zip([Shape::Module, Shape::Imported]) {
                let missing = judge(cx, names, shape, (section, context), side.trim())?;
                if missing.is_some() {
                    return Ok(missing);
                }
            }
            return Ok(None);
        }
        _ if names.names_outside(cx.kb, context, entry)? => {
            return names.only_called(cx.kb, context, entry);
        }
        // An importer whose module imports nothing: a module of `relative-imports` is imported,
        // which an empty package is too.
        Shape::Module
            if context == "import-boundaries.importers"
                && let Some(missing) = names.names_only_empty_package(entry) =>
        {
            return Ok(Some(missing));
        }
        Shape::Attribute
            if let Some(form) = namespace_form(entry, |m| cx.decls.module(m).is_some()) =>
        {
            return judge_namespace(cx, names, context, (&form, entry));
        }
        Shape::Attribute => return judge_attribute(cx, names, (section, context), entry),
        Shape::Producer => return judge_producer(cx, names, (section, context), entry),
        Shape::Module => return judge_module(cx, names, entry, (context, false)),
        Shape::Imported => return judge_module(cx, names, entry, (context, true)),
        Shape::Package => return judge_package(names, entry, context),
        Shape::Definition(definition) => definition,
    };
    let name = entry;
    // An entry of a key naming classes is judged by the classes it matches, a glob one too: the
    // module before the glob may hold other code and none of them.
    let held = match definition {
        Definition::Class => None,
        _ => glob_holder_named(names, name, context)?,
    };
    let matched = match held {
        Some(held) => held,
        None => names_definition(cx, names, definition, name, context)?,
    };
    if matched {
        return Ok(None);
    }
    if let Definition::Scope | Definition::Function = definition
        && let Some(missing) = names.names_only_empty_package(name)
    {
        return Ok(Some(missing));
    }
    let nearest = match definition {
        Definition::Class => (names.nearest_classes(name).into_iter())
            .map(|(_, n)| n)
            .collect(),
        _ => names.nearest_functions(name),
    };
    Ok(Some(Missing::new(
        definition.names_no().to_owned(),
        nearest,
    )))
}

/// What the passed-to table `to` names none of: the project class, method or module function
/// its `passed-to` names ([`heki_effect::ProjectDecls::parameter_names`]), its parameter
/// `parameter`, with the parameters like it, or what the table `selects` of the functions and
/// lambdas the calls in every module pass there ([`passes_nothing`]). A method named through a
/// module global holding an instance (`pkg.events.registry.register`) is named through its class
/// instead.
fn unmatched_passed_to(
    cx: &CheckContext<'_>,
    to: &PassedTo,
    selects: Selects,
) -> Vec<(Option<String>, Missing)> {
    let callable = cx.decls.canonical(&to.passed_to);
    let method = cx.decls.class_and_method(&callable);
    let missing = match cx.decls.parameter_names(&callable) {
        None => match method {
            Some((class, method)) => {
                Missing::new(format!("method `{method}` of `{class}`"), Vec::new())
            }
            None => {
                let missing = Missing::new("class, function, or method".to_owned(), Vec::new());
                match cx.decls.method_through_class(&callable) {
                    Some(through_class) => Missing {
                        selection: Some(format!(
                            "names a method through an instance: a passed-to table names it through its class, `{through_class}`"
                        )),
                        ..missing
                    },
                    None => missing,
                }
            }
        },
        Some(names) if names.contains(&to.parameter) => {
            let Some(names_no) = passes_nothing(cx, to, &callable, selects) else {
                return Vec::new();
            };
            match method {
                Some(_) => Missing::new(format!("{names_no} by a call of the method"), Vec::new()),
                None => Missing::new(names_no, Vec::new()),
            }
        }
        Some(names) => {
            let near = heki_env::problem::nearest(&to.parameter, names.iter().map(String::as_str));
            let names_no = format!("parameter `{}` of `{callable}`", to.parameter);
            Missing::new(names_no, near.into_iter().map(str::to_owned).collect())
        }
    };
    vec![(None, missing)]
}

/// What a passed-to table selects of what the calls pass: functions and lambdas (a table of
/// `scopes`), or the lambdas alone (a `lambda-parameters` table, which types their parameters).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Selects {
    Passed,
    Lambdas,
}

/// What the calls in every module pass to the parameter of `callable` the passed-to table `to`
/// names none of, when they pass no lambda and, where the table `selects` functions too, no
/// function heki can tie ([`crate::eff_rules::passed_functions`]), saying how many values passed
/// there it cannot tie.
fn passes_nothing(
    cx: &CheckContext<'_>,
    to: &PassedTo,
    callable: &str,
    selects: Selects,
) -> Option<String> {
    let entry = heki_effect::lambdas::passed_entry(callable, &to.parameter);
    if (cx.index.files.values()).any(|f| f.passes_lambdas_to(&entry)) {
        return None;
    }
    if selects == Selects::Lambdas {
        return Some("lambda passed there".to_owned());
    }
    let passed = crate::eff_rules::passed_functions(cx, to);
    if passed.iter().any(|p| !p.functions.is_empty()) {
        return None;
    }
    Some(match passed.iter().map(|p| p.untied).sum::<u32>() {
        0 => "function or lambda passed there".to_owned(),
        untied => format!("function heki can tie to the values passed there ({untied} untied)"),
    })
}

/// [`judge`] of a `readonly-returns` producer, which names a function or method as a function
/// pattern does, or an attribute read on an object of a class ([`judge_attribute`]).
fn judge_producer<'a>(
    cx: &CheckContext<'a>,
    names: &mut ProjectNames<'a>,
    (section, context): (&'static str, &'static str),
    entry: &str,
) -> Result<Option<Missing>, RuleConfigError> {
    let function = Shape::Definition(Definition::Function);
    let Some(missing) = judge(cx, names, function, (section, context), entry)? else {
        return Ok(None);
    };
    let mut named_at_run_time = false;
    if split_last_dot(entry).is_some() {
        match judge_attribute(cx, names, (section, context), entry)? {
            None => return Ok(None),
            Some(attribute) => named_at_run_time = attribute.named_at_run_time,
        }
    }
    Ok(Some(Missing {
        named_at_run_time,
        ..Missing::new("function, method, or attribute".to_owned(), missing.nearest)
    }))
}

/// Whether the module of `file` holds no code: it binds no name and imports none (under
/// `if TYPE_CHECKING:` either), calls nothing, and has no effect, as an empty `__init__.py`, or
/// one holding a docstring or comments, does. A module heki could not read may hold any.
fn holds_no_code(file: &FileSummary) -> bool {
    let d = &file.decls;
    !d.unread
        && d.imports.is_empty()
        && d.type_checking_imports.is_empty()
        && d.star_imports.is_none()
        && d.aliases.is_empty()
        && d.classes.is_empty()
        && d.functions.is_empty()
        && d.unknown_globals.is_empty()
        && file.call_sites.is_empty()
        && (file.functions.values()).all(|s| s.direct_exec_effects.is_empty())
}

/// [`judge`] of an `import-boundaries` module pattern: it must match a module of the analyzed
/// files or a package holding one, as `import` finds a namespace package too, or, where the list
/// takes names (`takes_names`), name a name a project module binds (`app.billing.Invoice`), as
/// the import of it reads it, or a glob of the names of one.
fn judge_module(
    cx: &CheckContext<'_>,
    names: &ProjectNames<'_>,
    entry: &str,
    (context, takes_names): (&'static str, bool),
) -> Result<Option<Missing>, RuleConfigError> {
    let part = NamePart::new(entry, entry, context)?;
    let binds = |module: &str, name: &str| {
        has_glob_syntax(name) || cx.decls.module(module).is_some_and(|m| m.may_bind(name))
    };
    let named = names.modules.iter().any(|m| part.is_match(m))
        || takes_names
            && (entry.rsplit_once('.')).is_some_and(|(module, name)| {
                let module = NamePart::new(module, entry, context);
                module.is_ok_and(|p| {
                    names
                        .modules
                        .iter()
                        .any(|m| p.is_match(m) && binds(m, name))
                })
            });
    Ok((!named).then(|| Missing::new("module".to_owned(), Vec::new())))
}

/// An `entry-packages` entry naming no package of the analyzed files with a module below it.
fn judge_package(
    names: &ProjectNames<'_>,
    entry: &str,
    context: &'static str,
) -> Result<Option<Missing>, RuleConfigError> {
    let part = crate::imp_rules::entry_package_part(entry, context)?;
    let named = (names.modules.iter())
        .any(|m| (m.match_indices('.')).any(|(end, _)| part.is_match(&m[..end])));
    let names_no = "package with modules below it".to_owned();
    Ok((!named).then(|| Missing::new(names_no, Vec::new())))
}

/// Whether the function entries of the key `context` name code, where a module names its own
/// code: not `invalidators`, the functions a writer calls, nor `producers`, the functions whose
/// results are protected.
fn lists_code(context: &str) -> bool {
    !matches!(
        context,
        "invalidation.invalidators" | "readonly-returns.producers"
    )
}

/// Whether the matcher the rule of a `definition` entry compiles from `name` matches a project definition: a
/// function or method (by the function patterns, call targets, and scopes), or a class.
fn names_definition<'a>(
    cx: &CheckContext<'a>,
    names: &ProjectNames<'a>,
    definition: Definition,
    name: &str,
    context: &'static str,
) -> Result<bool, RuleConfigError> {
    let one = [FunctionEntry::from(name)];
    let functions = names.candidates(name);
    let classes = || names.candidate_classes(name);
    Ok(match definition {
        Definition::Function => {
            let keys = AllowanceKeys {
                allowed: (&one, context),
                forbidden: (&[], context),
            };
            let a = Allowance::new(&keys, Overrides::Off)?;
            let p = DottedPattern::new(name, context)?;
            functions.iter().any(|k| a.names_allowed(k))
                || classes().any(|c| p.matches_class(c))
                || lists_code(context) && names.names_module_code(&p)
        }
        Definition::CallTarget => {
            let m = FunctionMatcher::new(cx, &names.classes, name, context)?;
            functions.iter().any(|k| m.matches(k))
                || m.looks_up_any()
                || classes().any(|c| m.names_def(&c.fqn, c.qualname.as_deref().unwrap_or(&c.fqn)))
                || binds_imported_name(cx, &m)
        }
        Definition::Scope => {
            let p = DottedPattern::new(name, context)?;
            names.names_within(&p, p.name().literal_last()) || classes().any(|c| p.matches_class(c))
        }
        Definition::Class => {
            let p = DottedPattern::new(name, context)?;
            !class_set(cx, &p, &names.classes, Subclasses::Excluded).is_empty()
        }
    })
}

/// Whether `m` names a name a project module binds to an object it imports or aliases, by its
/// module part or, without one, by its part before the last dot (`pkg.Kind` of `from pkg.enums
/// import Kind` in `pkg`): a read of it through the module object is a use of the target
/// ([`heki_effect::CallSite::module_member`]).
fn binds_imported_name(cx: &CheckContext<'_>, m: &FunctionMatcher) -> bool {
    let module = match m.whole().module() {
        Some(part) => part.text(),
        None => split_last_dot(m.whole().name().text()).map_or("", |(module, _)| module),
    };
    let Some(decls) = cx.decls.module(module) else {
        return false;
    };
    let bound = decls.imports.keys().chain(decls.aliases.keys());
    bound
        .into_iter()
        .any(|name| m.names_member(&format!("{module}.{name}")))
}

/// [`judge_attribute`] for a target naming the items of the instances of `class_part`
/// (`Class[*]`, `Class["key"]`): it names something when a class of its family holds items
/// ([`ProjectDecls::holds_items`]); a class glob is judged by the parts written out before it.
fn judge_items<'a>(
    cx: &CheckContext<'a>,
    names: &mut ProjectNames<'a>,
    (section, context): (&'static str, &'static str),
    entry: &str,
    class_part: &str,
) -> Result<Option<Missing>, RuleConfigError> {
    let item = &entry[class_part.len()..];
    let classes = ContractClasses::new(names.candidate_classes(class_part).cloned().collect());
    let parsed = parse_targets(cx, &classes, &[entry.into()], section, context)?;
    let family = &parsed[0].classes;
    if family.iter().any(|c| cx.decls.holds_items(c))
        || family.is_empty() && glob_holder_named(names, class_part, context)? == Some(true)
    {
        return Ok(None);
    }
    if family.is_empty() {
        let nearest = (names.nearest_classes(class_part).into_iter())
            .filter(|(i, _)| cx.decls.holds_items(&names.classes[*i].fqn))
            .map(|(_, class)| format!("{class}{item}"))
            .collect();
        return Ok(Some(Missing::new("class".to_owned(), nearest)));
    }
    Ok(Some(Missing::new(
        format!(
            "items of `{class_part}`, a class deriving from no builtin `dict`, `list`, or `set`,"
        ),
        Vec::new(),
    )))
}

/// For `name` whose last part is a glob: whether the parts written out before its first glob
/// name a module, class, or function, which every name it matches is held by: what holds the
/// last part (`pkg.store` of `pkg.store.*`, `pkg:Store` of `pkg:Store.*`), or the prefix of a
/// glob holder (`pkg.zz` of `pkg.zz.*:*`, `pkg` of `pkg.*.run_*`). `true` when no part is
/// written out (`*_helper`, `*.run_*`); `None` when the last part is literal.
fn glob_holder_named(
    names: &ProjectNames<'_>,
    name: &str,
    context: &'static str,
) -> Result<Option<bool>, RuleConfigError> {
    if !has_glob_syntax(last_name(name)) {
        return Ok(None);
    }
    let first_glob = name.find(GLOB_SYNTAX).unwrap_or(0);
    let Some((holder, _)) = name[..first_glob].rsplit_once(['.', ':']) else {
        return Ok(Some(true));
    };
    let p = DottedPattern::new(holder, context)?;
    Ok(Some(
        names.holds(&p, Some(last_name(holder)))
            || names.candidate_classes(holder).any(|c| p.matches_class(c)),
    ))
}

/// [`judge`] of a `Class.attr` (or `Class.attr["key"]`) entry: its class part must name a
/// project class, and its attribute part a name of the class family ([`ProjectNames::names_of`]).
/// A glob attribute part needs the class only, and a glob class part what holds it
/// ([`glob_holder_named`]). An entry target is judged by its attribute. A family the code gives
/// attributes named at run time ([`ClassNames::unnamed`]) may have any: the entry names
/// something unless the contracts are strict ([`ProjectNames::strict`]).
fn judge_attribute<'a>(
    cx: &CheckContext<'a>,
    names: &mut ProjectNames<'a>,
    (section, context): (&'static str, &'static str),
    entry: &str,
) -> Result<Option<Missing>, RuleConfigError> {
    let names_class = |base: &str| {
        DottedPattern::new(base, context)
            .is_ok_and(|p| names.candidate_classes(base).any(|c| p.matches_class(c)))
    };
    if let Some((class_part, _)) = items_target(entry, names_class) {
        return judge_items(cx, names, (section, context), entry, class_part);
    }
    let with_dict_reads = guards_reads(context);
    let (base, item) = match split_item(entry) {
        Some((base, _)) => (base, &entry[base.len()..]),
        None => (entry, ""),
    };
    // A target without a dot is the configuration error `parse_targets` reports.
    let (class_part, attr) = split_last_dot(base).unwrap_or(("", base));
    let classes = ContractClasses::new(names.candidate_classes(class_part).cloned().collect());
    let parsed = parse_targets(cx, &classes, &[entry.into()], section, context)?;
    let target = &parsed[0];
    let mut family: Vec<&String> = target.classes.iter().collect();
    family.sort();
    if family.is_empty() && glob_holder_named(names, class_part, context)? == Some(true)
        || !family.is_empty() && has_glob_syntax(attr)
    {
        return Ok(None);
    }
    if family.is_empty() {
        let mut nearest = Vec::new();
        for (i, class) in names.nearest_classes(class_part) {
            let fqn = names.classes[i].fqn.clone();
            if names
                .names_of(cx, &fqn, with_dict_reads)
                .names
                .iter()
                .any(|n| target.matches_attr(n))
            {
                nearest.push(format!("{class}.{attr}{item}"));
            }
        }
        return Ok(Some(Missing::new("class".to_owned(), nearest)));
    }
    if names.on_unknown.contains(attr) {
        return Ok(None);
    }
    let mut known: Vec<&str> = Vec::new();
    let mut named_at_run_time = false;
    for class in family {
        let has = names.names_of(cx, class, with_dict_reads);
        if has.names.iter().any(|n| target.matches_attr(n)) {
            return Ok(None);
        }
        known.extend(&has.names);
        named_at_run_time |= has.unnamed;
    }
    if named_at_run_time && !names.strict {
        return Ok(None);
    }
    known.sort_unstable();
    known.dedup();
    let nearest = names.nearest_left.offer(known.len(), || {
        (heki_env::problem::nearest(attr, known).into_iter())
            .map(|n| format!("{class_part}.{n}{item}"))
            .collect()
    });
    Ok(Some(Missing {
        named_at_run_time,
        ..Missing::new(
            format!("attribute, method, or `__dict__` key of `{class_part}`"),
            nearest,
        )
    }))
}

/// [`judge`] of a target naming a name of a module's namespace, `entry` in its `module:name`
/// form ([`namespace_form`]: `pkg.api:LIMIT` of `pkg.api.LIMIT`, as `written`): it names something when a module its module part names binds a name it matches (an import,
/// a definition, any other store of the module itself, [`heki_effect::ModuleDecls::binds`]), or
/// has a submodule of that name, which an import binds on it. The modules are those of the
/// analyzed files and the packages holding them ([`ProjectNames::modules`]), so a namespace
/// package, which has no file and no declarations, names its direct submodules.
fn judge_namespace(
    cx: &CheckContext<'_>,
    names: &ProjectNames<'_>,
    context: &'static str,
    (entry, written): (&str, &str),
) -> Result<Option<Missing>, RuleConfigError> {
    let pattern = DottedPattern::new(entry, context)?;
    let module_part = (pattern.module()).expect("a namespace target has a module part");
    let named_modules: Vec<&str> = (names.modules.iter().copied())
        .filter(|m| module_part.is_match(m))
        .collect();
    let mut known: Vec<&str> = Vec::new();
    for &module in &named_modules {
        // A module without declarations binds no name.
        let bound = cx.decls.module(module).into_iter().flat_map(|decls| {
            let defined =
                (decls.classes.keys().chain(decls.functions.keys())).filter(|q| !q.contains('.'));
            (decls.imports.keys().chain(decls.aliases.keys()))
                .chain(&decls.unknown_globals)
                .chain(defined)
                .map(String::as_str)
        });
        let submodules = names.modules.iter().filter_map(|m| {
            let rest = m.strip_prefix(module)?.strip_prefix('.')?;
            (!rest.contains('.')).then_some(rest)
        });
        for name in bound.chain(submodules) {
            if pattern.matches_def(&format!("{module}.{name}"), name) {
                return Ok(None);
            }
            known.push(name);
        }
    }
    if named_modules.is_empty() {
        return Ok(Some(Missing::new("project module".to_owned(), Vec::new())));
    }
    known.sort_unstable();
    known.dedup();
    let module = module_part.text();
    let name = last_name(entry);
    // A near name is spelled as the entry is written: dotted, or after the colon of a glob
    // module part.
    let sep = if written.contains(':') { ':' } else { '.' };
    let nearest = (heki_env::problem::nearest(name, known).into_iter())
        .map(|n| format!("{module}{sep}{n}"))
        .collect();
    Ok(Some(Missing::new(format!("name of `{module}`"), nearest)))
}

/// The forms a class may be written in: its qualname, its fqn, and `module:qualname`.
fn written_forms(class: &ContractClass) -> Vec<String> {
    let qualname = class.qualname.as_deref().unwrap_or(&class.fqn);
    let mut out = vec![qualname.to_owned(), class.fqn.clone()];
    if let Some(module) = crate::module_of(&class.fqn, qualname) {
        out.push(format!("{module}:{qualname}"));
    }
    out
}

/// The definitions (by index in `written`) whose names look like `entry`, each once and written
/// as `entry` is (with a module part when it has one, else as a qualname or a fqn), the closest
/// first. One part of the name changed, as a rename or a move changes it: a name in the same
/// module or class whose last part looks like the entry's, or one with the same last part
/// whose holder looks like the entry's (`pkg.models:Model` for `pkg.model:Model`). None for a
/// glob, nor past the budget `left`, which the forms one part away take.
fn nearest_written(
    entry: &str,
    written: &WrittenForms,
    left: &mut NearestBudget,
) -> Vec<(usize, String)> {
    if has_glob_syntax(entry) {
        return Vec::new();
    }
    let [same_holder, same_last] = written.one_part_away(entry);
    left.offer(same_holder.len() + same_last.len(), || {
        nearest_one_part_away(entry, written, [same_holder, same_last])
    })
}

/// [`nearest_written`] among the forms one part away from `entry`, at the positions
/// [`WrittenForms::one_part_away`] gives.
fn nearest_one_part_away(
    entry: &str,
    written: &WrittenForms,
    [same_holder, same_last]: [&[usize]; 2],
) -> Vec<(usize, String)> {
    let (holder, last) = split_holder(entry);
    let form = |at: usize| split_holder(&written.forms[at].1);
    let mut at: Vec<usize> = (same_holder.iter())
        .filter(|&&at| looks_like(last, form(at).1))
        .chain(
            same_last
                .iter()
                .filter(|&&at| looks_like(holder, form(at).0)),
        )
        .copied()
        .collect();
    // In the order of the definitions and their forms: of names as close, the first is offered.
    at.sort_unstable();
    at.dedup();
    let candidates: Vec<(usize, &str)> = (at.into_iter())
        .map(|at| (written.forms[at].0, written.forms[at].1.as_str()))
        .collect();
    let of: FxHashMap<&str, usize> = candidates.iter().map(|&(i, f)| (f, i)).collect();
    let mut out: Vec<(usize, String)> = Vec::new();
    for name in heki_env::problem::nearest(entry, candidates.iter().map(|&(_, f)| f)) {
        let i = of[name];
        if out.iter().all(|(j, _)| *j != i) {
            out.push((i, name.to_owned()));
        }
    }
    out
}

/// A name split at its last dot or colon: what holds its last part (empty for none), and that
/// part.
fn split_holder(name: &str) -> (&str, &str) {
    name.rsplit_once(['.', ':']).unwrap_or(("", name))
}

/// Whether `name` looks like `word`, as [`heki_env::problem::nearest`] judges it.
fn looks_like(word: &str, name: &str) -> bool {
    !heki_env::problem::nearest(word, [name]).is_empty()
}

/// An entry of the contracts, or a scope of `lint.inline-suppressions`, written in a removed
/// form: a module part (`pkg.mod:name`, `pkg:*`, `pkg.*:name`), an empty alternative of nested
/// scopes (`f{,.*}`), every function of a module but its body (`pkg.mod:[!<]*`), or a scope
/// naming lambdas or what a call passes (`pkg.mod:F(param)`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OldForm {
    pub kind: OldFormKind,
    pub entry: RemovedEntry,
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
struct NewForm {
    kind: OldFormKind,
    instead: Vec<String>,
    differs: Option<String>,
}

impl NewForm {
    fn same(kind: OldFormKind, instead: Vec<String>) -> Self {
        Self {
            kind,
            instead,
            differs: None,
        }
    }

    fn differing(kind: OldFormKind, instead: Vec<String>, differs: String) -> Self {
        Self {
            kind,
            instead,
            differs: Some(differs),
        }
    }
}

/// How a key reads the name an entry in a removed form wrote, which decides how it is written
/// now. A colon form read its module part and its name apart: a function or class table does
/// too, a dotted name reads them as one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reading {
    /// A list of code (`allowed-writers`, `forbidden-callers`, the scopes of an
    /// inline-suppression allow table), which takes function tables: `module:*` named the
    /// module's code, its body included.
    Code,
    /// `scopes` or `allow-calls` of an effect boundary, which take function tables: `module:*`
    /// named the module's functions and classes, not its body.
    Scopes,
    /// The targets of `call-owners` (which take function tables) or `forbid-calls`: what the
    /// calls reach, the definitions of a module and the names it binds.
    Calls { tables: bool },
    /// `invalidators`: functions, which take function tables.
    Functions,
    /// A list of classes, which takes class tables.
    Classes,
    /// Attributes and the names of a module's namespace, as dotted names.
    Names,
    /// `readonly-returns` producers, as dotted names.
    Producers,
    /// `import-boundaries` module patterns: modules, and the names a module binds.
    Imports,
}

impl Reading {
    /// How a name of `shape`, written in the key `context` of a contract kind, is read.
    fn of(shape: Shape, context: &str) -> Self {
        let (kind, key) = context.split_once('.').unwrap_or((context, ""));
        let tables = heki_env::takes_function_tables(kind, key);
        match shape {
            Shape::Definition(Definition::Class) => Self::Classes,
            Shape::Definition(Definition::Scope) => Self::Scopes,
            Shape::Definition(Definition::CallTarget) => Self::Calls { tables },
            Shape::Definition(_) if lists_code(context) => Self::Code,
            Shape::Definition(_) => Self::Functions,
            Shape::Attribute => Self::Names,
            Shape::Producer => Self::Producers,
            Shape::Module | Shape::Imported | Shape::ModulePair | Shape::Package => Self::Imports,
        }
    }

    /// Whether the key takes function tables, which read a module part and a name apart.
    fn function_tables(self) -> bool {
        matches!(
            self,
            Self::Code | Self::Scopes | Self::Calls { tables: true } | Self::Functions
        )
    }
}

/// The module part of a removed form, by the modules it named.
#[derive(Clone, Copy)]
enum ModulePart<'e> {
    /// A module (`pkg.mod`), or the modules a glob that `.*` does not end matches
    /// (`pkg.{a,b}`).
    Named(&'e str),
    /// The modules below a package, without it (`pkg.*`).
    Below(&'e str),
    /// A package and the modules below it (`pkg{,.*}`).
    AndBelow(&'e str),
}

impl<'e> ModulePart<'e> {
    fn of(module: &'e str) -> Self {
        if let Some(package) = module.strip_suffix(NESTED_ALTERNATIVE) {
            Self::AndBelow(package)
        } else if let Some(package) = module.strip_suffix(".*") {
            Self::Below(package)
        } else {
            Self::Named(module)
        }
    }

    /// A module with no glob, where the dotted name reads as the colon form did.
    fn plain(self) -> bool {
        matches!(self, Self::Named(m) if !has_glob_syntax(m))
    }

    /// The module glob of a table naming the same modules (`*` spans dots, and `pkg.*` names
    /// `pkg` too now).
    fn modules(self) -> String {
        match self {
            Self::Named(module) => module.to_owned(),
            Self::Below(package) => format!("{package}.?*"),
            Self::AndBelow(package) => format!("{package}.*"),
        }
    }

    /// The dotted names of `name` in the modules: one for a module, and for a package and the
    /// modules below it one for each.
    fn dotted(self, name: &str) -> Vec<String> {
        match self {
            Self::Named(module) => vec![format!("{module}.{name}")],
            Self::Below(package) => vec![format!("{package}.*.{name}")],
            Self::AndBelow(package) => {
                vec![format!("{package}.{name}"), format!("{package}.*.{name}")]
            }
        }
    }

    /// The function table of the code of the modules but their bodies.
    fn without_bodies(self) -> String {
        let body = match self {
            Self::Named(module) if self.plain() => format!("{module}.<module>"),
            _ => "<module>".to_owned(),
        };
        format!(
            "{{ modules = [\"{}\"], exclude = [\"{body}\"] }}",
            self.modules()
        )
    }
}

/// A function or class table of the definitions of `modules` whose qualname one of `names`
/// matches (every definition with none).
fn selector_table(modules: &str, names: &[&str]) -> String {
    if names.is_empty() {
        return format!("{{ modules = [\"{modules}\"] }}");
    }
    let names: Vec<String> = names.iter().map(|n| format!("\"{n}\"")).collect();
    format!(
        "{{ modules = [\"{modules}\"], names = [{}] }}",
        names.join(", ")
    )
}

/// The key of the scopes of the allow tables of `lint.inline-suppressions`.
const INLINE_SCOPES: &str = "lint.inline-suppressions.allow.scopes";

/// The key of the functions `EFF121` takes as entry points besides the declared ones.
const EXCEPTION_ENTRIES: &str = "lint.exceptions.entries";

/// Every entry of the contracts of `config` and of its defaults tables, every scope of its
/// inline-suppression allow tables, and every entry of `lint.exceptions.entries`, written in an
/// [`OldForm`], each written place once: a scope once for each table. The names inside a
/// selector table count too ([`Key::written`]).
pub fn old_forms(config: &HekiConfig) -> Vec<OldForm> {
    let mut out: Vec<OldForm> = Vec::new();
    let mut push = |key: &str, entry: &str, form: NewForm, place: Option<EntryPlace>| {
        let removed = RemovedEntry {
            key: key.to_owned(),
            entry: entry.to_owned(),
            instead: form.instead,
            differs: form.differs,
            place,
        };
        if !out.iter().any(|o| o.entry == removed) {
            out.push(OldForm {
                kind: form.kind,
                entry: removed,
            });
        }
    };
    // A defaults table is read as a contract that takes every key from it, so an entry every
    // contract sets the key over is found too. An entry a contract takes from it has the same
    // place, and is pushed once.
    let defaults = config.defaults_tables();
    for tables in [config, &defaults] {
        for key in judged_keys(tables, None) {
            let (kind, name) = (key.kind(), key.key());
            for written in key.written() {
                let Some(form) = removed_form(&written, key.context) else {
                    continue;
                };
                let (sources, position) = (&tables.sources, written.position);
                let place = (sources.place(kind, key.index, name, position))
                    .or_else(|| Some(&sources.entry_at(kind, key.index, name, position)?.1.place))
                    .cloned();
                push(key.context, written.text, form, place);
            }
        }
    }
    let tables = config.lint.inline_suppression_table();
    let mut scopes: Vec<&str> = Vec::new();
    for entry in (tables.iter().flat_map(|t| &t.allow)).flat_map(|a| a.scopes.iter().flatten()) {
        function_patterns(entry, &mut scopes);
    }
    // The scopes are read as a list of code, which takes function tables. The configuration
    // keeps no place of them or of the entries of `lint.exceptions`: the error finds them in the
    // configuration file by their value.
    let settings = (scopes.into_iter())
        .map(|s| (INLINE_SCOPES, s, dotted_form(s, Reading::Code)))
        .chain((config.lint.exceptions.entries.iter()).map(|e| {
            let form = exception_entry_form(e);
            (EXCEPTION_ENTRIES, e.as_str(), form)
        }));
    for (key, written, form) in settings {
        if let Some(form) = form {
            let entry = RemovedEntry {
                key: key.to_owned(),
                entry: written.to_owned(),
                instead: form.instead,
                differs: form.differs,
                place: None,
            };
            out.push(OldForm {
                kind: form.kind,
                entry,
            });
        }
    }
    out
}

/// The dotted name of an entry of `lint.exceptions.entries` written `module:object`, which
/// named the function `module.object` whatever its object (`pkg.cli:main.<locals>.run`).
fn exception_entry_form(entry: &str) -> Option<NewForm> {
    let (module, object) = entry.split_once(':')?;
    let dotted = format!("{}.{}", module.trim(), object.trim());
    Some(NewForm::same(OldFormKind::ModulePart, vec![dotted]))
}

/// How `written`, a name written in an entry of the key `context`, is written now, when it is
/// in a removed form.
fn removed_form(written: &Written<'_>, context: &'static str) -> Option<NewForm> {
    match written.table {
        Some(TableOf::Pair(pair)) => pair_form((&pair.importer, &pair.imported)),
        Some(TableOf::PassedTo(to)) => {
            dotted_form(&to.passed_to, Reading::Names).map(|form| NewForm {
                instead: (form.instead.iter())
                    .map(|d| passed_to_table(d, &to.parameter))
                    .collect(),
                ..form
            })
        }
        Some(_) => None,
        None => pattern_form(written.text, written.shape, context).map(|form| {
            match context == SCOPES && !written.taken_out {
                true => with_class_bodies(form, written.text),
                false => form,
            }
        }),
    }
}

/// The patterns of `entry`, an entry of a list of code, onto `out`: the pattern, or those of the
/// `exclude` of its table, at any depth.
fn function_patterns<'e>(entry: &'e FunctionEntry, out: &mut Vec<&'e str>) {
    match entry {
        FunctionEntry::Pattern(pattern) => out.push(pattern),
        FunctionEntry::Table(table) => {
            for excluded in &table.exclude {
                function_patterns(excluded, out);
            }
        }
    }
}

/// The table of module names that writes `entry`, a name of the namespaces of the modules a glob
/// names (`pkg.*:REGISTRY` is `{ modules = ["pkg.*"], names = ["REGISTRY"] }`): none for an item
/// of a name (`pkg.*:REGISTRY["a"]`, `pkg.*:REGISTRY[*]`), which no table names, nor for every
/// name of a package (`pkg.*:*`).
pub(crate) fn namespace_name_table(entry: &str) -> Option<String> {
    let (module, name) = entry.split_once(':')?;
    let named = has_glob_syntax(module)
        && !name.is_empty()
        && !name.contains(['.', ':'])
        && !names_a_package(module, name)
        && crate::mut_rules::split_item(entry).is_none()
        && !entry.ends_with(heki_effect::ITEMS_ATTR);
    named.then(|| heki_env::names_table_text(module, name))
}

/// How `entry`, a name of `shape` written in the key `context`, is written now, when it is in
/// a removed form.
fn pattern_form(entry: &str, shape: Shape, context: &'static str) -> Option<NewForm> {
    // An `entry-packages` entry names packages: one with a colon is its rule's error.
    let in_packages = matches!(shape, Shape::Package);
    // A name of the namespaces of the modules a glob names (`pkg.*:REGISTRY`) is a table of
    // module names, with the same glob, but every name of a package and the modules below it
    // is `pkg.*`. A key that takes no such table (`guarded-by`) leaves the entry to its rule,
    // and so do the items of a name (`pkg.*:REGISTRY["a"]`, `pkg.*:REGISTRY[*]`), which no table
    // names.
    if matches!(shape, Shape::Attribute)
        && let Some((module, name)) = entry.split_once(':')
        && has_glob_syntax(module)
        && !name.contains('.')
        && !names_a_package(module, name)
    {
        let (kind, key) = context.split_once('.').unwrap_or((context, ""));
        let table = namespace_name_table(entry).filter(|_| heki_env::takes_names_tables(kind, key));
        return table.map(|written| NewForm::same(OldFormKind::NamespaceName, vec![written]));
    }
    let reading = Reading::of(shape, context);
    match shape {
        // A call target with an argument list or on any receiver: removed, with no new form.
        Shape::Definition(Definition::CallTarget)
            if entry.contains('(') || entry.contains("<any>") =>
        {
            Some(NewForm::same(OldFormKind::Arguments, Vec::new()))
        }
        Shape::Definition(Definition::Scope) if context == SCOPES => {
            lambda_form(entry).or_else(|| dotted_form(entry, reading))
        }
        _ => dotted_form(entry, reading).filter(|_| !in_packages || !entry.contains(':')),
    }
}

/// `form` for `entry`, an entry that puts code in the `scopes` of an effect boundary, saying
/// where its table of a module's code but the body checks the class bodies too. A class body
/// was in no scope when the colon forms were read, and the code of a class statement is the
/// class's now, not the module body's, so a table leaving out `<module>` keeps the class
/// bodies. The help names the table that leaves one out again. In an `exclude` the table
/// leaves the class bodies out, as before.
fn with_class_bodies(form: NewForm, entry: &str) -> NewForm {
    if !matches!(
        form.kind,
        OldFormKind::ScopeModule | OldFormKind::AllButBody
    ) {
        return form;
    }
    let part = ModulePart::of(entry.split_once(':').map_or(entry, |(module, _)| module));
    let (module, of) = match part {
        ModulePart::Named(module) if part.plain() => (module, ""),
        _ => ("M", ", where `M` is the module of `C`"),
    };
    let differs = format!(
        "also checks the class bodies, which the colon form left out: `{{ modules = [\"{module}\"], names = [\"C\"], exclude = [\"{module}.C.?*\"] }}` in the table's `exclude` leaves out the body of a class `C` and keeps its methods{of}"
    );
    let differs = match form.differs {
        Some(nested) => format!("{differs}, and {nested}"),
        None => differs,
    };
    NewForm::differing(form.kind, form.instead, differs)
}

/// Whether the module part `module` and the name `name` of a colon form name every name of a
/// package and of the modules below it (`pkg.*:*`, `pkg{,.*}:*`), which `pkg.*` names.
fn names_a_package(module: &str, name: &str) -> bool {
    let package = match ModulePart::of(module) {
        ModulePart::Below(package) | ModulePart::AndBelow(package) => package,
        ModulePart::Named(_) => return false,
    };
    name == "*" && !package.is_empty() && !has_glob_syntax(package)
}

/// The error for the removed entries of `forms` (at least one), with a configuration rooted at `root`
/// read from `config_file`: the count, and a help line for each kind of form with its count and
/// the first entries with how each is written now. `entries` lists every one.
pub fn removed_forms(forms: Vec<OldForm>, root: &Path, config_file: Option<&Path>) -> Problem {
    let mut forms = forms;
    // An entry the configuration keeps no place of (a scope of an inline-suppression table) is
    // found in the configuration file by its value: the n-th of one value at the n-th table
    // writing it.
    let mut located: Vec<(String, String)> = Vec::new();
    for removed in forms.iter_mut().map(|f| &mut f.entry) {
        let (table, key) = removed.key.rsplit_once('.').unwrap_or_default();
        let setting = Setting {
            table: table.to_owned(),
            entry: None,
            key: Some(key.to_owned()),
            value: Some(removed.entry.clone()),
        };
        let written = (removed.key.clone(), removed.entry.clone());
        let nth = located.iter().filter(|w| **w == written).count();
        let found = (config_file.filter(|_| removed.place.is_none())).and_then(|main| {
            located.push(written);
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
    if let Some(place) = forms.iter().find_map(|f| f.entry.place.as_ref()) {
        problem = problem.at(&root.join(&place.file), place.line, 1);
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

/// The key whose entries name code or are passed-to tables.
const SCOPES: &str = "effect-boundaries.scopes";

/// `{ passed-to = "callable", parameter = "parameter" }`.
fn passed_to_table(callable: &str, parameter: &str) -> String {
    format!("{{ passed-to = \"{callable}\", parameter = \"{parameter}\" }}")
}

/// How a removed scope naming lambdas or what a call passes is written now: `module:F(param)`,
/// with `<lambda>` after it or an argument filter in it (`module:F(param, KEY="GLOB")`), as a
/// passed-to table naming `F` through `module`, which selects more (the calls of every module,
/// functions and lambdas alike, every argument), with no table for `module:F()` or
/// `module:(param)`, which name no `F` or no `param`, and `module:<lambda>` or
/// `module:VALUE:<lambda>` with no new form. `None` for another entry.
fn lambda_form(entry: &str) -> Option<NewForm> {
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
fn class_body_note(module: &str, name: &str) -> String {
    format!(
        "also names the methods when `{name}` is a class: `{{ modules = [\"{module}\"], names = [\"{name}\"], exclude = [\"{module}.{name}.?*\"] }}` keeps the class body only"
    )
}

/// How `entry`, an [`OldForm`] in a key read as `reading`, is written now, or `None` for an
/// entry in the current form. A form naming lambdas or arguments (`m:f(param)`,
/// `:<lambda>`) is not a name and stays.
fn dotted_form(entry: &str, reading: Reading) -> Option<NewForm> {
    // An item key is kept as written: a colon in it is no module part (`Store.data["a:b"]`).
    let Some((name, _)) = crate::mut_rules::split_item(entry) else {
        return dotted_name(entry, reading);
    };
    let item = &entry[name.len()..];
    let form = dotted_name(name, reading)?;
    Some(NewForm {
        instead: form.instead.iter().map(|d| format!("{d}{item}")).collect(),
        ..form
    })
}

/// [`dotted_form`] of an import pair, side by side, as a pair table: a side without a
/// removed form is kept as written, and a pair with no side in one
/// (`pkg.a -> :B`, which names nothing) is left to its rule's error.
fn pair_form((importer, imported): (&str, &str)) -> Option<NewForm> {
    let sides =
        [importer.trim(), imported.trim()].map(|side| (side, dotted_form(side, Reading::Imports)));
    let kind = sides
        .iter()
        .find_map(|(_, form)| Some(form.as_ref()?.kind))?;
    let differs = sides
        .iter()
        .find_map(|(_, form)| form.as_ref()?.differs.clone());
    let [importers, imported] = sides.map(|(side, form)| match form {
        Some(form) => form.instead,
        None => vec![side.to_owned()],
    });
    let pairs = importers
        .iter()
        .flat_map(|i| imported.iter().map(move |m| (i, m)))
        .map(|(i, m)| format!("{{ importer = \"{i}\", imported = \"{m}\" }}"));
    Some(NewForm {
        kind,
        instead: pairs.collect(),
        differs,
    })
}

/// [`dotted_form`] of an entry without an item key. A colon form read its module part and its
/// name apart, the module part as module globs (`pkg.*` the modules below `pkg`, without it).
/// A plain module and a name with no glob read the same dotted. Otherwise a key that takes
/// tables gets the table reading the two apart, and another key the dotted name with how it
/// differs.
fn dotted_name(entry: &str, reading: Reading) -> Option<NewForm> {
    use OldFormKind::{AllButBody, GlobModule, GlobName, ModulePart as Part, NestedAlternative};
    // Every function of a module but its body: the module's code, its body left out, which only
    // a function table says. Where none is taken the form stays.
    if let Some(module) =
        (entry.strip_suffix(":[!<]*")).filter(|m| !m.is_empty() && !m.contains(':'))
    {
        let table = ModulePart::of(module).without_bodies();
        return reading
            .function_tables()
            .then(|| NewForm::same(AllButBody, vec![table]));
    }
    if entry.contains(['(', '<']) && !entry.contains("<module>") {
        return None;
    }
    let Some((module, name)) = entry.split_once(':') else {
        let stem = entry.strip_suffix(NESTED_ALTERNATIVE)?;
        return Some(NewForm::same(NestedAlternative, vec![format!("{stem}.*")]));
    };
    // Without a module or a name, or with a second colon, the entry is no name: its rule's own
    // error names it.
    if module.is_empty() || name.is_empty() || name.contains(':') {
        return None;
    }
    let part = ModulePart::of(module);
    if name == "*" {
        return Some(module_star(part, reading));
    }
    let (stem, nested) =
        (name.strip_suffix(NESTED_ALTERNATIVE)).map_or((name, false), |s| (s, true));
    let literal = !has_glob_syntax(stem);
    // The name glob `f.*` named what is below `f`, which is `f.?*` now (`f.*` is `f` too).
    let dotted = match (nested, stem.strip_suffix(".*")) {
        (true, _) => format!("{stem}.*"),
        (false, Some(holder)) => format!("{holder}.?*"),
        (false, None) => stem.to_owned(),
    };
    let kind = match (part.plain(), literal) {
        (true, true) if nested => NestedAlternative,
        (true, true) => Part,
        (true, false) => GlobName,
        (false, _) => GlobModule,
    };
    if part.plain() && literal {
        // In a list of code a class is its body and its methods now: the colon form named the
        // body only, and only the project says whether the name is a class.
        if let (Reading::Code, ModulePart::Named(module), false) = (reading, part, nested)
            && stem != "<module>"
        {
            let differs = class_body_note(module, name);
            return Some(NewForm::differing(kind, part.dotted(&dotted), differs));
        }
        return Some(NewForm::same(kind, part.dotted(&dotted)));
    }
    // A module body is no member of a class, so the dotted names of a glob module part name the
    // bodies it named (`pkg.*.<module>`).
    if stem == "<module>" && !nested {
        return Some(NewForm::same(Part, part.dotted(&dotted)));
    }
    let names: Vec<&str> = match nested {
        true => vec![stem, &dotted],
        false => vec![&dotted],
    };
    let table = selector_table(&part.modules(), &names);
    let one_glob = || {
        format!(
            "the dotted name reads `{module}` and `{dotted}` as one glob, where the colon form read them apart, and the key takes no table that does"
        )
    };
    Some(match reading {
        Reading::Classes => NewForm::same(kind, vec![table]),
        // A call reaches a name a module binds too, which a table of definitions leaves out.
        Reading::Calls { tables: true } => match part {
            ModulePart::Named(module) if part.plain() => {
                NewForm::same(kind, vec![format!("{module}.{dotted}"), table])
            }
            _ => NewForm::differing(
                kind,
                vec![table],
                format!("leaves out the names the modules of `{module}` bind by an import"),
            ),
        },
        _ if reading.function_tables() => match reading == Reading::Code && !nested && literal {
            true => {
                let differs = format!(
                    "also names the methods when `{stem}` is a class: `exclude = [\"M.{stem}.?*\"]` in the table, once for the module `M` of each such class, keeps the class body only"
                );
                NewForm::differing(kind, vec![table], differs)
            }
            false => NewForm::same(kind, vec![table]),
        },
        Reading::Names => NewForm::same(kind, part.dotted(&dotted)),
        // An import list reads a glob as modules and names alike, the glob of a module part too.
        Reading::Imports => {
            let instead = part.dotted(&dotted);
            let differs = format!(
                "also names the modules `{}` matches, imported as modules",
                instead.join("` and `")
            );
            NewForm::differing(kind, instead, differs)
        }
        _ => NewForm::differing(kind, part.dotted(&dotted), one_glob()),
    })
}

/// How `module:*` (`part`) is written in a key read as `reading`: what it named there.
fn module_star(part: ModulePart<'_>, reading: Reading) -> NewForm {
    use OldFormKind::{ModuleCode, ModuleDefinitions, ScopeModule};
    let modules = part.modules();
    let definitions = || selector_table(&modules, &[]);
    match (reading, part) {
        // The scopes nested in a module body (a lambda it passes) were in, the body itself out:
        // the table leaves out the body with what is nested in it, and the dotted names put
        // that back. Only the project says whether the body has any, and an entry naming
        // nothing is an error under `unmatched-contract-entries`, so the help adds it as a note.
        (Reading::Scopes, _) => {
            let nested = part.dotted("<module>.<locals>.*");
            let when = if let [own, below] = nested.as_slice() {
                format!(
                    "add `{own}` when the package body has some, and add `{below}` when the body of a module below it has some"
                )
            } else {
                format!(
                    "add `{}` when the module body has some",
                    nested.join("` and `")
                )
            };
            let differs = format!(
                "leaves out the code nested in the module body (a lambda it passes) with the body: {when}, for an entry naming no code is an error under `unmatched-contract-entries = \"error\"`"
            );
            NewForm::differing(ScopeModule, vec![part.without_bodies()], differs)
        }
        // A bare module names its own code, `pkg.*` `pkg` and the modules below it. The code of
        // the modules a glob names is a table's.
        (Reading::Code, _) => match part {
            ModulePart::Named(module) if part.plain() => {
                NewForm::same(ModuleCode, vec![module.to_owned()])
            }
            ModulePart::AndBelow(_) => NewForm::same(ModuleCode, vec![modules]),
            _ => NewForm::same(ModuleCode, vec![definitions()]),
        },
        (Reading::Functions | Reading::Classes, _) => {
            NewForm::same(ModuleDefinitions, vec![definitions()])
        }
        // A call reaches the definitions of a module, its methods among them, and the names it
        // binds by an import: a table names the first, `module.?*` the names it binds.
        (Reading::Calls { tables }, ModulePart::Named(module)) => {
            let binds = format!("{module}.?*");
            match tables {
                true => NewForm::same(ModuleDefinitions, vec![binds, definitions()]),
                false => NewForm::differing(
                    ModuleDefinitions,
                    vec![binds],
                    format!("names what `{module}` binds, not the methods of its classes"),
                ),
            }
        }
        (Reading::Calls { .. }, ModulePart::AndBelow(package)) => {
            NewForm::same(ModuleDefinitions, vec![format!("{package}.*")])
        }
        (Reading::Calls { tables }, ModulePart::Below(package)) => match tables {
            true => NewForm::differing(
                ModuleDefinitions,
                vec![definitions()],
                format!("leaves out the names the modules below `{package}` bind by an import"),
            ),
            false => NewForm::differing(
                ModuleDefinitions,
                vec![format!("{package}.*")],
                format!("also names the definitions of `{package}` itself"),
            ),
        },
        (Reading::Names, ModulePart::Named(module)) => {
            NewForm::same(ModuleDefinitions, vec![format!("{module}.?*")])
        }
        // `pkg.*` names every name of `pkg` and of the modules below it.
        (Reading::Names, ModulePart::AndBelow(package)) => {
            NewForm::same(ModuleDefinitions, vec![format!("{package}.*")])
        }
        (Reading::Names, ModulePart::Below(package)) => NewForm::differing(
            ModuleDefinitions,
            vec![format!("{package}.*")],
            format!("also names the names `{package}` binds"),
        ),
        (Reading::Producers, ModulePart::Named(module)) => NewForm::differing(
            ModuleDefinitions,
            vec![format!("{module}.?*")],
            format!(
                "also names the definitions of the modules below `{module}`, where it is a package"
            ),
        ),
        (Reading::Producers, _) => NewForm::same(ModuleDefinitions, vec![format!("{modules}.?*")]),
        // An import list names modules and the names a module binds alike: `module.?*` names
        // the names, and the modules below `module` with them.
        (Reading::Imports, ModulePart::Named(module)) => NewForm::differing(
            ModuleDefinitions,
            vec![format!("{module}.?*")],
            format!(
                "also names the imports of the modules below `{module}`, where it is a package"
            ),
        ),
        (Reading::Imports, ModulePart::Below(package)) => NewForm::differing(
            ModuleDefinitions,
            vec![format!("{package}.?*.?*")],
            format!("also names the imports of the modules more than one level below `{package}`"),
        ),
        (Reading::Imports, ModulePart::AndBelow(package)) => NewForm::differing(
            ModuleDefinitions,
            vec![format!("{package}.?*")],
            format!("also names the imports of the modules below `{package}`"),
        ),
    }
}

/// The empty alternative that named a definition and the scopes nested in it (`f{,.*}`).
const NESTED_ALTERNATIVE: &str = "{,.*}";
