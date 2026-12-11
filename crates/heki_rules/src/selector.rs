//! The project classes the entries of a list of classes select ([`heki_env::ClassEntry`]): a
//! class pattern, or a selector table. A table is judged against the project's classes once
//! per contract parse, each key one test per class. A selector table of a list of functions
//! ([`heki_env::FunctionTable`]) is one test of a function by its key and the declarations
//! ([`FunctionSelector::selects`]).

use crate::mut_rules::{
    ContractClasses, ContractTarget, FunctionMatcher, MemberPattern, Overrides, Subclasses,
    class_set, parse_targets, with_subclasses, written_name,
};
use crate::unmatched::NearestBudget;
use crate::{CheckContext, DottedPattern, NamePart, RuleConfigError, module_of, suffix_names};
use heki_effect::resolver::ClassDecl;
use heki_effect::resolver::{RowFields, RowValue};
use heki_effect::{Asker, ContractClass, FuncKey, ProjectDecls};
use heki_env::{AttributeTable, ClassEntry, ClassTable, FunctionEntry, FunctionTable, SourceTable};
use heki_ir::walk::Budget;
use heki_semantic::mangling;
use rustc_hash::{FxHashMap, FxHashSet};
use std::borrow::Cow;
use std::collections::BTreeMap;
use std::sync::OnceLock;

/// An entry of a list of classes, compiled: the patterns and tables it is made of in
/// post-order, each `exclude` entry before the table holding it and the entry itself last, so
/// one pass in order selects them all.
pub(crate) struct ClassSelector {
    nodes: Vec<Node>,
}

/// A selector table of classes, compiled: its keys, and its `exclude` entries.
pub(crate) struct TableSelector {
    keys: TableKeys,
    /// Each `exclude` entry as written, with its last node in `nodes`.
    exclude: Vec<(String, usize)>,
    nodes: Vec<Node>,
}

/// A pattern or a table of an entry, with the nodes of its `exclude` entries.
struct Node {
    selects: Selects,
    exclude: Vec<(String, usize)>,
}

enum Selects {
    Pattern(DottedPattern),
    Table(TableKeys),
}

/// The keys of a selector table that narrow its selection.
struct TableKeys {
    modules: Vec<NamePart>,
    names: Vec<NamePart>,
    subclasses_of: Vec<String>,
    decorated_with: Vec<String>,
}

/// `entry` of the key `context` onto `nodes` after the entries of its `exclude`; its position.
/// A bad glob is its configuration error.
fn push(
    entry: &ClassEntry,
    context: &'static str,
    nodes: &mut Vec<Node>,
) -> Result<usize, RuleConfigError> {
    let node = match entry {
        ClassEntry::Pattern(pattern) => Node {
            selects: Selects::Pattern(DottedPattern::new(pattern, context)?),
            exclude: Vec::new(),
        },
        ClassEntry::Table(table) => Node {
            exclude: excluded(table, context, nodes)?,
            selects: Selects::Table(TableKeys::new(table, context)?),
        },
    };
    nodes.push(node);
    Ok(nodes.len() - 1)
}

/// The `exclude` entries of `table` onto `nodes`, each as written with its position.
fn excluded(
    table: &ClassTable,
    context: &'static str,
    nodes: &mut Vec<Node>,
) -> Result<Vec<(String, usize)>, RuleConfigError> {
    (table.exclude.iter())
        .map(|e| Ok((e.text().to_owned(), push(e, context, nodes)?)))
        .collect()
}

/// The classes of `all` each of `nodes` selects, in order: those a pattern names or a table's
/// keys describe, with their subclasses as `subclasses` says for the key's patterns, less the
/// classes of its `exclude` entries.
fn selections(
    nodes: &[Node],
    cx: &CheckContext<'_>,
    all: &ContractClasses,
    subclasses: Subclasses,
) -> Vec<FxHashSet<String>> {
    let mut sets: Vec<FxHashSet<String>> = Vec::with_capacity(nodes.len());
    for node in nodes {
        let mut set = match &node.selects {
            Selects::Pattern(pattern) => class_set(cx, pattern, all, subclasses),
            Selects::Table(keys) => {
                let selected = keys.selected_classes(cx, all);
                with_subclasses(cx, selected.iter().map(String::as_str), subclasses)
            }
        };
        for (_, e) in &node.exclude {
            set.retain(|fqn| !sets[*e].contains(fqn));
        }
        sets.push(set);
    }
    sets
}

impl ClassSelector {
    /// `entry` of the key `context`; a bad glob is its configuration error.
    pub(crate) fn new(entry: &ClassEntry, context: &'static str) -> Result<Self, RuleConfigError> {
        let mut nodes = Vec::new();
        push(entry, context, &mut nodes)?;
        Ok(Self { nodes })
    }

    /// The project classes of `all` the entry selects: those a pattern names, with their
    /// subclasses as `subclasses` says, or exactly those a table describes.
    pub(crate) fn select(
        &self,
        cx: &CheckContext<'_>,
        all: &ContractClasses,
        subclasses: Subclasses,
    ) -> FxHashSet<String> {
        let mut sets = selections(&self.nodes, cx, all, subclasses);
        sets.pop().expect("an entry is its last node")
    }
}

/// One key of a table that narrows its selection, ready to test a class.
enum Condition<'t> {
    Globs(&'t [NamePart], fn(&ContractClass) -> Option<&str>),
    /// The fqns of the classes the key selects.
    Classes(FxHashSet<String>),
}

impl Condition<'_> {
    fn holds(&self, class: &ContractClass) -> bool {
        match self {
            Self::Globs(globs, part) => {
                part(class).is_some_and(|p| globs.iter().any(|g| g.is_match(p)))
            }
            Self::Classes(fqns) => fqns.contains(&class.fqn),
        }
    }
}

/// The module a project class is defined in.
fn module(class: &ContractClass) -> Option<&str> {
    module_of(&class.fqn, class.qualname.as_deref().unwrap_or(&class.fqn))
}

/// The qualname of a project class inside its module.
fn qualname(class: &ContractClass) -> Option<&str> {
    class.qualname.as_deref()
}

impl TableSelector {
    pub(crate) fn new(table: &ClassTable, context: &'static str) -> Result<Self, RuleConfigError> {
        let mut nodes = Vec::new();
        let exclude = excluded(table, context, &mut nodes)?;
        Ok(Self {
            keys: TableKeys::new(table, context)?,
            exclude,
            nodes,
        })
    }

    /// Why the table selects nothing, or one of its `exclude` entries removes nothing, in the
    /// words of `unmatched-contract-entries`; `None` when neither holds.
    pub(crate) fn unmatched(
        &self,
        cx: &CheckContext<'_>,
        all: &ContractClasses,
        subclasses: Subclasses,
    ) -> Option<String> {
        let selected = match self.keys.narrowed(cx, all) {
            Ok(named) => with_subclasses(cx, named, subclasses),
            Err(why) => return Some(format!("selects no class: {why}")),
        };
        let removed = selections(&self.nodes, cx, all, subclasses);
        let mut left = selected.clone();
        for (text, e) in &self.exclude {
            if !selected.iter().any(|fqn| removed[*e].contains(fqn)) {
                return Some(format!(
                    "has an `exclude` entry, `{text}`, that excludes nothing of this table's selection"
                ));
            }
            left.retain(|fqn| !removed[*e].contains(fqn));
        }
        left.is_empty()
            .then(|| "selects nothing after `exclude`".to_owned())
    }
}

impl TableKeys {
    fn new(table: &ClassTable, context: &'static str) -> Result<Self, RuleConfigError> {
        let globs = |texts: &[String]| -> Result<Vec<NamePart>, RuleConfigError> {
            (texts.iter())
                .map(|t| NamePart::new(t, t, context))
                .collect()
        };
        Ok(Self {
            modules: globs(&table.modules)?,
            names: globs(&table.names)?,
            subclasses_of: table.subclasses_of.clone(),
            decorated_with: table.decorated_with.clone(),
        })
    }

    /// The keys that narrow the selection, in the order the table is written out, each with
    /// its name and its values as a message shows them.
    fn conditions(&self, cx: &CheckContext<'_>) -> Vec<(&'static str, String, Condition<'_>)> {
        let shown = |values: &mut dyn Iterator<Item = &str>| values.collect::<Vec<_>>().join(", ");
        let mut out = Vec::new();
        if !self.modules.is_empty() {
            let values = shown(&mut self.modules.iter().map(NamePart::text));
            out.push(("modules", values, Condition::Globs(&self.modules, module)));
        }
        if !self.names.is_empty() {
            let values = shown(&mut self.names.iter().map(NamePart::text));
            out.push(("names", values, Condition::Globs(&self.names, qualname)));
        }
        if !self.subclasses_of.is_empty() {
            let values = shown(&mut self.subclasses_of.iter().map(String::as_str));
            let bases = self
                .subclasses_of
                .iter()
                .map(|base| cx.decls.canonical(base));
            let fqns = (bases.flat_map(|base| {
                let named = cx.decls.is_project_class(&base).then(|| base.clone());
                named
                    .into_iter()
                    .chain(cx.decls.subclasses_of(&base, Asker::Tests))
            }))
            .collect();
            out.push(("subclasses-of", values, Condition::Classes(fqns)));
        }
        if !self.decorated_with.is_empty() {
            let values = shown(&mut self.decorated_with.iter().map(String::as_str));
            out.push((
                "decorated-with",
                values,
                Condition::Classes(self.decorated(cx)),
            ));
        }
        out
    }

    /// The fqns of the project classes carrying a decorator of `decorated-with`, told by the
    /// object each class decorator is bound to.
    fn decorated(&self, cx: &CheckContext<'_>) -> FxHashSet<String> {
        let listed = decorators(cx.decls, &self.decorated_with);
        let classes = cx.index.files.values().flat_map(|f| {
            (f.decls.classes.iter()).map(move |(q, decl)| (format!("{}.{q}", f.module_name), decl))
        });
        (classes.filter(|(_, decl)| carries(cx.decls, decl, &listed)))
            .map(|(fqn, _)| fqn)
            .collect()
    }

    /// The classes of `all` every key selects.
    fn selected_classes(&self, cx: &CheckContext<'_>, all: &ContractClasses) -> FxHashSet<String> {
        let conditions = self.conditions(cx);
        (all.iter())
            .filter(|c| conditions.iter().all(|(_, _, k)| k.holds(c)))
            .map(|c| c.fqn.clone())
            .collect()
    }

    /// The classes of `all` every key selects, or why none is left: the count each key keeps,
    /// up to the first that keeps none.
    fn narrowed<'a>(
        &self,
        cx: &CheckContext<'_>,
        all: &'a ContractClasses,
    ) -> Result<FxHashSet<&'a str>, String> {
        let mut kept: Vec<&ContractClass> = all.iter().collect();
        let mut said: Vec<String> = Vec::new();
        let mut keys: Vec<String> = Vec::new();
        for (key, values, condition) in self.conditions(cx) {
            let narrowed: Vec<&ContractClass> = kept
                .iter()
                .copied()
                .filter(|c| condition.holds(c))
                .collect();
            let count = narrowed.len();
            if count == 0 {
                return Err(match key {
                    "decorated-with" => self.carried_by_none(cx, all, &keys),
                    _ if said.is_empty() => format!("`{key} = {values}` names none"),
                    _ => format!("{}, `{key} = {values}` none of them", said.join(", ")),
                });
            }
            said.push(if said.is_empty() {
                format!(
                    "`{key}` names {count} {}",
                    plural(count, "class", "classes")
                )
            } else {
                format!("`{key} = {values}` {count} of them")
            });
            keys.push(format!("`{key}`"));
            kept = narrowed;
        }
        Ok(kept.iter().map(|c| c.fqn.as_str()).collect())
    }

    /// Why no class left by the keys before `decorated-with` (`before`) carries one of its
    /// decorators: the classes it marks lie outside them, it marks none, or a name of the
    /// project resolves to no definition.
    fn carried_by_none(
        &self,
        cx: &CheckContext<'_>,
        all: &ContractClasses,
        before: &[String],
    ) -> String {
        let names: Vec<String> = self
            .decorated_with
            .iter()
            .map(|d| format!("`{d}`"))
            .collect();
        let carried = format!("no class carries {}", names.join(" or "));
        let marked = self.decorated(cx);
        let outside = all.iter().filter(|c| marked.contains(&c.fqn)).count();
        if outside > 0 {
            return format!(
                "{carried} (it marks {outside} {} outside {})",
                plural(outside, "class", "classes"),
                before.join(" and ")
            );
        }
        if self.decorated_with.iter().all(|d| names_nothing(cx, d)) {
            return format!("{carried}, no decorator resolves to that name");
        }
        format!("{carried}, it decorates nothing")
    }
}

/// The decorators of a `decorated-with` key by the object each is bound to.
fn decorators(project: &ProjectDecls, written: &[String]) -> FxHashSet<String> {
    written.iter().map(|d| project.canonical(d)).collect()
}

/// Whether the class `decl` carries one of `listed` ([`decorators`]), told by the object each
/// of its decorators is bound to: the one test of `decorated-with`, for a class table and for
/// the class table of a function table's `classes`.
fn carries(project: &ProjectDecls, decl: &ClassDecl, listed: &FxHashSet<String>) -> bool {
    (decl.decorators.iter()).any(|d| listed.contains(&project.canonical(&d.head)))
}

/// Whether `name` is in a project module that defines nothing by that name.
fn names_nothing(cx: &CheckContext<'_>, name: &str) -> bool {
    let module = (name.match_indices('.').rev())
        .find_map(|(dot, _)| Some((cx.decls.module(&name[..dot])?, &name[dot + 1..])));
    module.is_some_and(|(m, rest)| !m.classes.contains_key(rest) && !m.functions.contains_key(rest))
}

fn plural(count: usize, one: &'static str, many: &'static str) -> &'static str {
    if count == 1 { one } else { many }
}

/// The project classes of `all` the entries of a list of classes select, each entry's set on
/// its own.
pub(crate) fn selected_by_entry(
    cx: &CheckContext<'_>,
    all: &ContractClasses,
    (entries, context): (&[ClassEntry], &'static str),
    subclasses: Subclasses,
) -> Result<Vec<FxHashSet<String>>, RuleConfigError> {
    (entries.iter())
        .map(|e| Ok(ClassSelector::new(e, context)?.select(cx, all, subclasses)))
        .collect()
}

/// The target a selector table of a list of attributes (`text`, as written) names: the
/// members its `attributes` glob names of the classes its `classes` entry selects, with their
/// subclasses as a `Class.attr` target takes them, apart from what its `exclude` entries name.
/// A member or key named through a string constant is its text, compared as a whole: a
/// constant heki cannot read ([`constant_text`]) makes the table select nothing.
pub(crate) fn attribute_target(
    cx: &CheckContext<'_>,
    all: &ContractClasses,
    (text, table): (&str, &AttributeTable),
    (section, context): (&'static str, &'static str),
) -> Result<ContractTarget, RuleConfigError> {
    // The configuration admits an attribute table only with both keys.
    let held_by = table
        .classes
        .as_ref()
        .expect("an attribute table names classes");
    let exclude = parse_targets(cx, all, &table.exclude, section, context)?;
    let classes = ClassSelector::new(held_by, context)?.select(cx, all, Subclasses::Covered);
    let keyed = table.key_text().is_some() || table.key_constant().is_some();
    let attr = match (table.attributes_glob(), table.attributes_constant()) {
        (Some(glob), _) => Some(MemberPattern::held_by(glob, &classes, all, context)?),
        (None, constant) => {
            let constant = constant.expect("an attribute table names members");
            constant_text(cx.decls, constant)
                .map(|name| MemberPattern::literal(name, &classes, all))
        }
    };
    let key = match (table.key_text(), table.key_constant()) {
        (None, Some(constant)) => constant_text(cx.decls, constant).map(|key| Some(key.to_owned())),
        (key, _) => Some(key.map(str::to_owned)),
    };
    let (Some(attr), Some(key)) = (attr, key) else {
        return Ok(ContractTarget::selecting_nothing(
            text.to_owned(),
            keyed,
            exclude,
        ));
    };
    Ok(ContractTarget::members(
        text.to_owned(),
        (classes, attr),
        key,
        exclude,
    ))
}

/// The rows of the source a selector table reads (`{ source = "NAME", ... }`), as
/// [`ProjectDecls::source_rows`] reads them.
pub(crate) struct ReadSource<'c> {
    pub(crate) source: &'c SourceTable,
    /// `None` when the source's `table` names no table heki reads.
    pub(crate) rows: Option<Vec<Option<RowFields>>>,
}

/// The rows of a source that a selector table keeps ([`ReadSource::kept`]).
pub(crate) struct KeptRows<'r> {
    pub(crate) kept: Vec<&'r RowFields>,
    /// The rows (counted from 1) heki cannot read for the fields the table reads: never
    /// guessed, so each is a row the table may miss.
    pub(crate) unreadable: Vec<usize>,
}

/// What a selector table reads of the rows of its source: the source's name, the values
/// `where` keeps by field, the fields read as texts (a member's, a key's or a method's name),
/// and every field read (in `where`, then those naming classes, members, keys or methods).
pub(crate) struct SourceFields<'t> {
    pub(crate) name: &'t str,
    where_: &'t BTreeMap<String, Vec<String>>,
    texts: Vec<&'t str>,
    read: Vec<&'t str>,
}

impl<'t> SourceFields<'t> {
    fn new(
        name: Option<&'t str>,
        where_: &'t BTreeMap<String, Vec<String>>,
        classes: Option<&'t str>,
        texts: [Option<&'t str>; 2],
    ) -> Self {
        let texts: Vec<&str> = texts.into_iter().flatten().collect();
        let read = (where_.keys().map(String::as_str))
            .chain(classes)
            .chain(texts.iter().copied())
            .collect();
        Self {
            name: name.expect("a table reading a source"),
            where_,
            texts,
            read,
        }
    }

    /// What an attribute table reads: `classes`, `attributes` and `key`.
    pub(crate) fn attributes(table: &'t AttributeTable) -> Self {
        let texts = [table.attributes_field(), table.key_field()];
        Self::new(
            table.source.as_deref(),
            &table.where_,
            table.classes_field(),
            texts,
        )
    }

    /// What a function table reads: `classes` and `methods`.
    pub(crate) fn functions(table: &'t FunctionTable) -> Self {
        let texts = [table.methods_field(), None];
        Self::new(
            table.source.as_deref(),
            &table.where_,
            table.classes_field(),
            texts,
        )
    }
}

/// The source a selector table names (`text`, as written), checked against the fields it
/// reads.
fn checked_source<'s>(
    sources: &'s BTreeMap<String, SourceTable>,
    fields: &SourceFields<'_>,
    text: &str,
    context: &'static str,
) -> Result<&'s SourceTable, RuleConfigError> {
    let name = fields.name;
    let wrong = |why: String| RuleConfigError::Source {
        target: text.to_owned(),
        context,
        why,
    };
    let source = (sources.get(name))
        .ok_or_else(|| wrong(format!("no `[sources.{name}]` defines the source `{name}`")))?;
    if let Some(field) =
        (fields.read.iter()).find(|field| !source.fields.iter().any(|f| f == *field))
    {
        return Err(wrong(format!(
            "the source `{name}` lists no field `{field}` in its `fields`"
        )));
    }
    Ok(source)
}

impl ReadSource<'_> {
    /// The source's table and fields, checked against what a table (`text`, as written) reads.
    pub(crate) fn of<'c>(
        cx: &CheckContext<'c>,
        fields: &SourceFields<'_>,
        text: &str,
        context: &'static str,
    ) -> Result<ReadSource<'c>, RuleConfigError> {
        let source = checked_source(&cx.config.table_sources, fields, text, context)?;
        Ok(ReadSource::read(source, cx.decls))
    }

    /// The rows of `source` as the declarations `decls` read them.
    fn read<'s>(source: &'s SourceTable, decls: &ProjectDecls) -> ReadSource<'s> {
        let rows = decls.source_rows(
            &source.table,
            source.rows.as_deref(),
            &source.fields,
            Asker::Production,
        );
        ReadSource { source, rows }
    }

    fn position(&self, field: &str) -> usize {
        (self.source.fields.iter().position(|f| f == field)).expect("a field the source lists")
    }

    /// The rows `table` keeps: those whose fields it reads all hold a value heki reads (a text
    /// for a member or a key), and whose fields `where` lists hold one of its values (an enum
    /// member, or any name, by its last part too).
    pub(crate) fn kept(&self, fields: &SourceFields<'_>) -> KeptRows<'_> {
        let mut out = KeptRows {
            kept: Vec::new(),
            unreadable: Vec::new(),
        };
        let texts: Vec<usize> = fields.texts.iter().map(|f| self.position(f)).collect();
        let read: Vec<usize> = fields.read.iter().map(|f| self.position(f)).collect();
        let kept_by: Vec<(usize, &Vec<String>)> = (fields.where_.iter())
            .map(|(field, values)| (self.position(field), values))
            .collect();
        for (i, row) in self.rows.iter().flatten().enumerate() {
            let readable = row.as_ref().filter(|values| {
                read.iter().all(|&k| values[k].is_some())
                    && texts
                        .iter()
                        .all(|&k| matches!(values[k], Some(RowValue::Text(_))))
            });
            let Some(values) = readable else {
                out.unreadable.push(i + 1);
                continue;
            };
            let holds = |(k, listed): &(usize, &Vec<String>)| match values[*k]
                .as_ref()
                .expect("a kept row holds the fields read")
            {
                RowValue::Text(text) => listed.contains(text),
                RowValue::Name(fqn) => listed
                    .iter()
                    .any(|v| v == fqn || fqn.rsplit_once('.').is_some_and(|(_, last)| last == v)),
            };
            if kept_by.iter().all(holds) {
                out.kept.push(values);
            }
        }
        out
    }
}

/// The targets a selector table reading a source names (`text`, as written): for each row its
/// `where` keeps, the member its `attributes` names (the row's field, a glob, or a string
/// constant) of the classes its `classes` names (the row's field, with their subclasses as a
/// `Class.attr` target takes them, or a class entry), with the key its `key` names; rows naming
/// the same member and key make one target of all their classes. A row heki cannot read is
/// left out, never guessed ([`ReadSource::kept`]), and a table keeping no row selects nothing.
pub(crate) fn source_targets(
    cx: &CheckContext<'_>,
    all: &ContractClasses,
    (text, table): (&str, &AttributeTable),
    (section, context): (&'static str, &'static str),
) -> Result<Vec<ContractTarget>, RuleConfigError> {
    let fields = SourceFields::attributes(table);
    let read = ReadSource::of(cx, &fields, text, context)?;
    let exclude = parse_targets(cx, all, &table.exclude, section, context)?;
    let nothing =
        || ContractTarget::selecting_nothing(text.to_owned(), table.keyed(), exclude.clone());
    let fixed_member = match (table.attributes_glob(), table.attributes_constant()) {
        (Some(glob), _) => Some((glob.to_owned(), false)),
        (None, Some(constant)) => match constant_text(cx.decls, constant) {
            Some(name) => Some((name.to_owned(), true)),
            None => return Ok(vec![nothing()]),
        },
        (None, None) => None,
    };
    let fixed_key = match (table.key_text(), table.key_constant()) {
        (None, Some(constant)) => match constant_text(cx.decls, constant) {
            Some(key) => Some(key.to_owned()),
            None => return Ok(vec![nothing()]),
        },
        (key, _) => key.map(str::to_owned),
    };
    let fixed_classes = match &table.classes {
        Some(entry) => {
            Some(ClassSelector::new(entry, context)?.select(cx, all, Subclasses::Covered))
        }
        None => None,
    };
    let by_fqn: FxHashMap<&str, &ContractClass> = all.iter().map(|c| (c.fqn.as_str(), c)).collect();
    // The class family each value names, found once per value: a table names a few classes,
    // each in many rows.
    let mut families: FxHashMap<String, FxHashSet<String>> = FxHashMap::default();
    let mut family = |value: &'_ RowValue| -> FxHashSet<String> {
        let (RowValue::Text(name) | RowValue::Name(name)) = value;
        if let Some(known) = families.get(name.as_str()) {
            return known.clone();
        }
        let named = match by_fqn.contains_key(name.as_str()) {
            true => with_subclasses(cx, [name.as_str()], Subclasses::Covered),
            false => (DottedPattern::new(name, context).ok())
                .map(|p| class_set(cx, &p, all, Subclasses::Covered))
                .unwrap_or_default(),
        };
        families.insert(name.clone(), named.clone());
        named
    };
    // A kept row holds a text in each field naming a member or a key ([`ReadSource::kept`]).
    let text_of = |values: &RowFields, field: Option<&str>| -> Option<String> {
        let value = values[read.position(field?)].as_ref();
        debug_assert!(matches!(value, Some(RowValue::Text(_))));
        let (RowValue::Text(text) | RowValue::Name(text)) =
            value.expect("a kept row holds the fields read");
        Some(text.clone())
    };
    let mut groups: BTreeMap<(String, bool, Option<String>), FxHashSet<String>> = BTreeMap::new();
    let rows = read.kept(&fields);
    for values in &rows.kept {
        let classes = match (&fixed_classes, table.classes_field()) {
            (Some(classes), _) => classes.clone(),
            (None, field) => {
                let k = read.position(field.expect("a table names its classes"));
                family(
                    values[k]
                        .as_ref()
                        .expect("a kept row holds the fields read"),
                )
            }
        };
        let member = match &fixed_member {
            Some(member) => member.clone(),
            None => {
                let name = text_of(values, table.attributes_field());
                (name.expect("a kept row holds the fields read"), true)
            }
        };
        let key = fixed_key
            .clone()
            .or_else(|| text_of(values, table.key_field()));
        groups
            .entry((member.0, member.1, key))
            .or_default()
            .extend(classes);
    }
    let mut out = Vec::with_capacity(groups.len());
    for ((member, literal, key), classes) in groups {
        let attr = match literal {
            true => {
                let held = classes.iter().filter_map(|fqn| by_fqn.get(fqn.as_str()));
                MemberPattern::literal_held(
                    &member,
                    held.map(|c| written_name(c).to_owned()).collect(),
                )
            }
            false => MemberPattern::held_by(&member, &classes, all, context)?,
        };
        out.push(ContractTarget::members(
            text.to_owned(),
            (classes, attr),
            key,
            exclude.clone(),
        ));
    }
    if out.is_empty() {
        out.push(nothing());
    }
    Ok(out)
}

/// The text of the string constant `fqn` (`pkg.keys.KEY`, `pkg.model.Model.KEY`), read as the
/// code's own reads of it are, through re-exports ([`ProjectDecls::str_constant`]): `None`
/// when heki cannot read it as one ([`no_constant`] says why).
pub(crate) fn constant_text<'d>(decls: &'d ProjectDecls, fqn: &str) -> Option<&'d str> {
    decls.str_constant(fqn, Asker::Production)
}

/// Why `fqn` names no string constant [`constant_text`] reads, in the words of a message, and
/// the string constants of its module whose names look like its own, found under the budget
/// `left` of every name offered for an entry that matches nothing: none past it.
pub(crate) fn no_constant(
    decls: &ProjectDecls,
    fqn: &str,
    left: &mut NearestBudget,
) -> (&'static str, Vec<String>) {
    let fqn = decls.canonical_value(fqn).unwrap_or_else(|| fqn.to_owned());
    // The module holding the name: the longest dotted prefix the project has a module of.
    let mut holder = fqn.as_str();
    let found = loop {
        let Some((head, _)) = holder.rsplit_once('.') else {
            break None;
        };
        holder = head;
        if let Some(module) = decls.module(head) {
            break Some((head, module, &fqn[head.len() + 1..]));
        }
    };
    let nowhere = "no module or class of the analyzed files holds it";
    let Some((module_name, module, name)) = found else {
        return (nowhere, Vec::new());
    };
    let (head, member) = name.split_once('.').unwrap_or((name, ""));
    let why = match module.str_constants.get(name) {
        Some(constant) if decls.constant_rebound(&fqn, constant.rebindable, Asker::Production) => {
            "another module may bind it again"
        }
        Some(_) => "bound to a value that is no string literal",
        None if !module.binds(head) && member.is_empty() => "its module binds no such name",
        None if !module.classes.contains_key(head) && !member.is_empty() => nowhere,
        None if !member.is_empty() => {
            "no `ClassVar` or `Final` of its class bound once to a string literal"
        }
        None => "bound more than once, or to a value that is no string literal",
    };
    // The constants of the same holder: the module's own, or those of the same class.
    let holder = |n: &str| n.rsplit_once('.').map(|(holder, _)| holder.to_owned());
    let names: Vec<&str> = (module.str_constants.keys().map(String::as_str))
        .filter(|&n| n != name && holder(n) == holder(name))
        .collect();
    let nearest = left.offer(names.len(), || {
        (heki_env::problem::nearest(name, names).into_iter())
            .map(|n| format!("{module_name}.{n}"))
            .collect()
    });
    (why, nearest)
}

/// A selector table of functions, compiled: its keys, and the tables and patterns of its
/// `exclude` entries in post-order, each `exclude` entry before the table holding it, so one
/// pass in order judges a function ([`Self::selects`]). Each key is one test of a project
/// function by its key and the declarations, so the summaries judge it as the rules do.
#[derive(Debug, PartialEq)]
pub(crate) struct FunctionSelector {
    keys: FunctionKeys,
    /// Each `exclude` entry as written, with its last node in `nodes`.
    exclude: Vec<(String, usize)>,
    nodes: Vec<FunctionNode>,
    /// The table is an entry of `scopes` or of a list of code ([`Self::covering_nested`]): it
    /// and its `exclude` entries select the code nested in what they select, as a scope pattern
    /// does.
    nested: bool,
}

/// A pattern or a table of a function selector, with the nodes of its `exclude` entries, each
/// as written.
#[derive(Debug, PartialEq)]
struct FunctionNode {
    selects: FunctionSelects,
    exclude: Vec<(String, usize)>,
}

#[derive(Debug, PartialEq)]
enum FunctionSelects {
    Pattern(Box<FunctionMatcher>),
    Table(Box<FunctionKeys>),
}

/// The keys of a function table that narrow its selection.
#[derive(Debug, PartialEq)]
struct FunctionKeys {
    modules: Vec<NamePart>,
    names: Vec<NamePart>,
    subclasses_of: Vec<String>,
    classes: Option<ClassTest>,
    methods: Option<NamePart>,
    source: Option<SourceMethods>,
}

/// A function table reading a source, with the methods its rows name, read from the
/// declarations the table is first judged with: the summaries judge a table per function
/// before the project's functions are listed ([`FunctionMatcher::entry`]).
#[derive(Debug, PartialEq)]
struct SourceMethods {
    source: SourceTable,
    table: FunctionTable,
    context: &'static str,
    named: OnceLock<NamedMethods>,
}

/// The methods the rows of a source name ([`SourceMethods`]): each name, with the classes of
/// the rows naming it, each as the rows name it and read as `classes = "CLASS"` reads a class
/// pattern. With no `classes = { field }` the rows name no classes, and the table's own
/// `classes` (or any class) holds the method.
#[derive(Debug, PartialEq)]
struct NamedMethods {
    by_name: FxHashMap<String, MethodRows>,
    classes: Vec<(String, DottedPattern)>,
}

/// The owner of the steps testing classes against the class patterns of a source's rows
/// ([`MethodRows`]): one per name looked up and per pattern tested.
const ROW_CLASS_TESTS: &str = "heki_rules::selector::MethodRows";

/// The classes of the rows naming one method, as positions in [`NamedMethods::classes`].
#[derive(Debug, Default, PartialEq)]
struct MethodRows {
    /// The class of each row, in order.
    at: Vec<usize>,
    /// The classes of `at` that are one literal name ([`DottedPattern::literal_name`]): a class
    /// is looked up by the names it answers to ([`suffix_names`]), not tested against each.
    names: FxHashSet<String>,
    /// The other classes of `at`, in order.
    patterns: Vec<usize>,
}

impl MethodRows {
    fn push(&mut self, at: usize, pattern: &DottedPattern) {
        self.at.push(at);
        match pattern.literal_name() {
            Some(name) => _ = self.names.insert(name.to_owned()),
            None => self.patterns.push(at),
        }
    }

    /// Whether the class of a row names the project class `fqn` or one of its bases.
    fn row_names_class(
        &self,
        classes: &[(String, DottedPattern)],
        project: &ProjectDecls,
        fqn: &str,
    ) -> bool {
        let lineage = lineage_classes(project, fqn);
        let steps = Budget::unmetered(ROW_CLASS_TESTS);
        let answers = |name: &String| steps.take(1) && self.names.contains(name);
        (!self.names.is_empty() && lineage_names(&lineage).iter().any(answers))
            || (self.patterns.iter()).any(|&i| steps.take(1) && named_in(&classes[i].1, &lineage))
    }
}

impl SourceMethods {
    fn name(&self) -> &str {
        self.table.source.as_deref().unwrap_or_default()
    }

    /// The methods the rows `where` keeps name: a row heki cannot read is left out, never
    /// guessed ([`ReadSource::kept`]), as is a row whose class field is no class pattern.
    fn named(&self, project: &ProjectDecls) -> &NamedMethods {
        self.named.get_or_init(|| self.read(project))
    }

    /// Whether the rows the methods were read from (if they were) name other methods in
    /// `project` now: an edit of the source's module changed them.
    fn moved(&self, project: &ProjectDecls) -> bool {
        self.named
            .get()
            .is_some_and(|named| *named != self.read(project))
    }

    /// [`Self::named`], read from `project` now.
    fn read(&self, project: &ProjectDecls) -> NamedMethods {
        {
            let fields = SourceFields::functions(&self.table);
            let read = ReadSource::read(&self.source, project);
            let mut out = NamedMethods {
                by_name: FxHashMap::default(),
                classes: Vec::new(),
            };
            let mut class_at: FxHashMap<String, Option<usize>> = FxHashMap::default();
            for values in read.kept(&fields).kept {
                let text = |field: &str| -> String {
                    let value = values[read.position(field)].as_ref();
                    let (RowValue::Text(text) | RowValue::Name(text)) =
                        value.expect("a kept row holds the fields read");
                    text.clone()
                };
                let method = text(self.table.methods_field().expect("a source names methods"));
                let at = self.table.classes_field().map(|field| {
                    let class = text(field);
                    *class_at.entry(class.clone()).or_insert_with(|| {
                        let pattern = DottedPattern::new(&class, self.context);
                        pattern.ok().map(|pattern| {
                            out.classes.push((class, pattern));
                            out.classes.len() - 1
                        })
                    })
                });
                // A row whose class field is no class pattern is left out, its method too.
                if at == Some(None) {
                    continue;
                }
                let rows = out.by_name.entry(method).or_default();
                if let Some(at) = at.flatten() {
                    rows.push(at, &out.classes[at].1);
                }
            }
            out
        }
    }
}

/// The class entry of a function table's `classes`, tested on one class and its project
/// bases: a class pattern takes in the subclasses of what it names, and so do the classes a
/// table selects.
#[derive(Debug, PartialEq)]
enum ClassTest {
    Pattern(DottedPattern),
    Table(Box<ClassKeys>),
}

/// A class table tested on one class.
#[derive(Debug, PartialEq)]
struct ClassKeys {
    modules: Vec<NamePart>,
    names: Vec<NamePart>,
    subclasses_of: Vec<String>,
    decorated_with: Vec<String>,
    exclude: Vec<ClassTest>,
}

fn name_parts(texts: &[String], context: &'static str) -> Result<Vec<NamePart>, RuleConfigError> {
    texts.iter().map(|t| NamePart::new(t, t, context)).collect()
}

/// Whether a class of `lineage` (a project class and its project bases) is one of `bases`
/// (full dotted names as configured).
/// Whether the project class `fqn` is or derives from one of `bases`, a base outside the project
/// included ([`ProjectDecls::derives_from`]).
fn derives_from(project: &ProjectDecls, fqn: &str, bases: &[String]) -> bool {
    bases.iter().any(|base| project.derives_from(fqn, base))
}

/// The project class `fqn` and its project bases.
fn lineage_of(project: &ProjectDecls, fqn: &str) -> Vec<String> {
    std::iter::once(fqn.to_owned())
        .chain(project.ancestors_of(fqn))
        .collect()
}

/// [`lineage_of`], as class patterns match them.
fn lineage_classes(project: &ProjectDecls, fqn: &str) -> Vec<ContractClass> {
    (lineage_of(project, fqn).into_iter())
        .map(|c| ContractClass::with_qualname(project, c))
        .collect()
}

/// Whether `pattern` names a class of `lineage` ([`lineage_classes`]).
fn named_in(pattern: &DottedPattern, lineage: &[ContractClass]) -> bool {
    lineage.iter().any(|c| pattern.matches_class(c))
}

/// The names the classes of `lineage` answer to ([`suffix_names`]).
fn lineage_names(lineage: &[ContractClass]) -> FxHashSet<String> {
    (lineage.iter())
        .flat_map(|c| suffix_names(&c.fqn, c.qualname.as_deref().unwrap_or(&c.fqn)))
        .collect()
}

impl ClassTest {
    fn new(entry: &ClassEntry, context: &'static str) -> Result<Self, RuleConfigError> {
        Ok(match entry {
            ClassEntry::Pattern(pattern) => Self::Pattern(DottedPattern::new(pattern, context)?),
            ClassEntry::Table(table) => Self::Table(Box::new(ClassKeys {
                modules: name_parts(&table.modules, context)?,
                names: name_parts(&table.names, context)?,
                subclasses_of: table.subclasses_of.clone(),
                decorated_with: table.decorated_with.clone(),
                exclude: (table.exclude.iter())
                    .map(|e| Self::new(e, context))
                    .collect::<Result<_, _>>()?,
            })),
        })
    }

    /// Whether the entry selects the project class `fqn`: it or one of its bases is named.
    fn holds(&self, project: &ProjectDecls, fqn: &str) -> bool {
        match self {
            Self::Pattern(pattern) => named_in(pattern, &lineage_classes(project, fqn)),
            Self::Table(keys) => {
                lineage_of(project, fqn)
                    .iter()
                    .any(|c| keys.describes(project, c))
                    && !keys.exclude.iter().any(|e| e.holds(project, fqn))
            }
        }
    }
}

impl ClassKeys {
    /// Whether every key describes the project class `fqn` itself.
    fn describes(&self, project: &ProjectDecls, fqn: &str) -> bool {
        let class = ContractClass::with_qualname(project, fqn.to_owned());
        let globs = |globs: &[NamePart], part: Option<&str>| {
            globs.is_empty() || part.is_some_and(|p| globs.iter().any(|g| g.is_match(p)))
        };
        globs(&self.modules, module(&class))
            && globs(&self.names, qualname(&class))
            && (self.subclasses_of.is_empty() || derives_from(project, fqn, &self.subclasses_of))
            && (self.decorated_with.is_empty() || self.decorates(project, &class))
    }

    fn decorates(&self, project: &ProjectDecls, class: &ContractClass) -> bool {
        let decl = (module(class).zip(qualname(class)))
            .and_then(|(m, q)| project.module(m)?.classes.get(q));
        decl.is_some_and(|decl| carries(project, decl, &decorators(project, &self.decorated_with)))
    }
}

/// The class holding the method `key` by its fqn, when `key` is a method of a project class.
fn owner_class(project: &ProjectDecls, key: &FuncKey) -> Option<String> {
    let (owner, _) = key.qualname.rsplit_once('.')?;
    let fqn = format!("{}.{owner}", key.module);
    project.is_project_class(&fqn).then_some(fqn)
}

/// A function table onto `nodes` after the entries of its `exclude`; its position.
fn push_function(
    table: &FunctionTable,
    context: &'static str,
    nodes: &mut Vec<FunctionNode>,
) -> Result<usize, RuleConfigError> {
    let exclude = function_excluded(table, context, nodes)?;
    // An `exclude` entry takes no `source` (heki_env's `function_entry`).
    nodes.push(FunctionNode {
        selects: FunctionSelects::Table(Box::new(FunctionKeys::new(table, None, context)?)),
        exclude,
    });
    Ok(nodes.len() - 1)
}

/// The `exclude` entries of the function table `table` onto `nodes`, each as written with its
/// position.
fn function_excluded(
    table: &FunctionTable,
    context: &'static str,
    nodes: &mut Vec<FunctionNode>,
) -> Result<Vec<(String, usize)>, RuleConfigError> {
    let mut exclude = Vec::new();
    for e in &table.exclude {
        let at = match e {
            FunctionEntry::Pattern(p) => {
                let matcher = FunctionMatcher::place(p, context, Overrides::Off, false)?;
                nodes.push(FunctionNode {
                    selects: FunctionSelects::Pattern(Box::new(matcher)),
                    exclude: Vec::new(),
                });
                nodes.len() - 1
            }
            FunctionEntry::Table(t) => push_function(t, context, nodes)?,
        };
        exclude.push((e.text().to_owned(), at));
    }
    Ok(exclude)
}

/// A test of a project function by one key of a function table.
type Test<'s> = Box<dyn Fn(&ProjectDecls, &FuncKey) -> bool + 's>;

impl FunctionKeys {
    /// The keys of `table`; its source checked against `sources` (none when the project is not
    /// known, and a table names nothing: [`FunctionMatcher::entry`]).
    fn new(
        table: &FunctionTable,
        sources: Option<&BTreeMap<String, SourceTable>>,
        context: &'static str,
    ) -> Result<Self, RuleConfigError> {
        let source = match (table.source.is_some(), sources) {
            (true, Some(sources)) => {
                let fields = SourceFields::functions(table);
                let source = checked_source(sources, &fields, table.text(), context)?;
                Some(SourceMethods {
                    source: source.clone(),
                    table: table.clone(),
                    context,
                    named: OnceLock::new(),
                })
            }
            _ => None,
        };
        Ok(Self {
            source,
            modules: name_parts(&table.modules, context)?,
            names: name_parts(&table.names, context)?,
            subclasses_of: table.subclasses_of.clone(),
            classes: (table.classes.as_ref())
                .map(|c| ClassTest::new(c, context))
                .transpose()?,
            methods: (table.methods.as_ref())
                .map(|m| NamePart::new(m, m, context))
                .transpose()?,
        })
    }

    /// The keys that narrow the selection, in the order the table is written out, each with
    /// its name, its values as a message shows them (none for `classes`), and its test.
    fn conditions(&self) -> Vec<(&'static str, String, Test<'_>)> {
        let shown = |values: &mut dyn Iterator<Item = &str>| values.collect::<Vec<_>>().join(", ");
        let mut out: Vec<(&'static str, String, Test<'_>)> = Vec::new();
        if let Some(classes) = &self.classes {
            let test = move |p: &ProjectDecls, k: &FuncKey| {
                owner_class(p, k).is_some_and(|c| classes.holds(p, &c))
            };
            out.push(("classes", String::new(), Box::new(test)));
        }
        if !self.modules.is_empty() {
            let values = shown(&mut self.modules.iter().map(NamePart::text));
            let globs = &self.modules;
            let test =
                move |_: &ProjectDecls, k: &FuncKey| globs.iter().any(|g| g.is_match(&k.module));
            out.push(("modules", values, Box::new(test)));
        }
        if !self.names.is_empty() {
            let values = shown(&mut self.names.iter().map(NamePart::text));
            let globs = &self.names;
            let test =
                move |_: &ProjectDecls, k: &FuncKey| globs.iter().any(|g| g.is_match(&k.qualname));
            out.push(("names", values, Box::new(test)));
        }
        if !self.subclasses_of.is_empty() {
            let values = shown(&mut self.subclasses_of.iter().map(String::as_str));
            let bases = &self.subclasses_of;
            let test = move |p: &ProjectDecls, k: &FuncKey| {
                owner_class(p, k).is_some_and(|c| derives_from(p, &c, bases))
            };
            out.push(("subclasses-of", values, Box::new(test)));
        }
        if let Some(methods) = &self.methods {
            let test = move |p: &ProjectDecls, k: &FuncKey| {
                owner_class(p, k).is_some() && methods.is_match(&mangling::member_name(&k.qualname))
            };
            out.push(("methods", methods.text().to_owned(), Box::new(test)));
        }
        if let Some(source) = &self.source {
            // With `classes = { field }` each row names the classes of its method.
            let by_rows = source.table.classes_field().is_some();
            let test = move |p: &ProjectDecls, k: &FuncKey| {
                let named = source.named(p);
                let rows = named.by_name.get(&*mangling::member_name(&k.qualname));
                owner_class(p, k).is_some_and(|c| {
                    rows.is_some_and(|rows| !by_rows || rows.row_names_class(&named.classes, p, &c))
                })
            };
            out.push(("source", source.name().to_owned(), Box::new(test)));
        }
        out
    }

    /// The rows of the table's source that name no function of `all` the table selects, in
    /// order: each row by its method, after the class it names when the rows name classes. A
    /// row is matched on its own, so another row naming the same method of another class does
    /// not hide it.
    fn unnamed(&self, project: &ProjectDecls, all: &[&FuncKey]) -> Vec<String> {
        let Some(source) = &self.source else {
            return Vec::new();
        };
        // The classes of the selected functions, by method name: each is a method of a project
        // class ([`Self::conditions`]).
        let mut holders: FxHashMap<Cow<'_, str>, FxHashSet<String>> = FxHashMap::default();
        for key in all.iter().filter(|k| self.hold(project, k)) {
            if let Some(class) = owner_class(project, key) {
                let method = mangling::member_name(&key.qualname);
                holders.entry(method).or_default().insert(class);
            }
        }
        let named = source.named(project);
        let by_rows = source.table.classes_field().is_some();
        let mut out: Vec<String> = Vec::new();
        for (method, rows) in &named.by_name {
            let held = holders.get(method.as_str());
            if !by_rows {
                out.extend(held.is_none().then(|| method.clone()));
                continue;
            }
            let held: Vec<&String> = held.into_iter().flatten().collect();
            let steps = Budget::unmetered(ROW_CLASS_TESTS);
            // The names the held classes and their bases answer to, read once a row is a name.
            let mut answered: Option<FxHashSet<String>> = None;
            for &i in &rows.at {
                let (class, pattern) = &named.classes[i];
                let found = match pattern.literal_name() {
                    Some(name) => answered
                        .get_or_insert_with(|| {
                            (held.iter())
                                .flat_map(|c| {
                                    steps.take(1);
                                    lineage_names(&lineage_classes(project, c))
                                })
                                .collect()
                        })
                        .contains(name),
                    None => (held.iter())
                        .any(|c| steps.take(1) && named_in(pattern, &lineage_classes(project, c))),
                };
                steps.take(1);
                if !found {
                    out.push(format!("{class}.{method}"));
                }
            }
        }
        out.sort();
        out
    }

    fn hold(&self, project: &ProjectDecls, key: &FuncKey) -> bool {
        self.conditions()
            .iter()
            .all(|(_, _, test)| test(project, key))
    }
}

impl FunctionSelector {
    /// Whether the rows of the table's source name other methods in `project` than when the
    /// table was first judged ([`SourceMethods::moved`]; an `exclude` entry reads no source).
    pub(crate) fn rows_moved(&self, project: &ProjectDecls) -> bool {
        self.keys.source.as_ref().is_some_and(|s| s.moved(project))
    }

    /// Read the rows of the table's source against `project`, unless they were read.
    pub(crate) fn read_rows(&self, project: &ProjectDecls) {
        if let Some(source) = &self.keys.source {
            source.named(project);
        }
    }

    pub(crate) fn new(
        table: &FunctionTable,
        sources: Option<&BTreeMap<String, SourceTable>>,
        context: &'static str,
    ) -> Result<Self, RuleConfigError> {
        let mut nodes = Vec::new();
        let exclude = function_excluded(table, context, &mut nodes)?;
        Ok(Self {
            keys: FunctionKeys::new(table, sources, context)?,
            exclude,
            nodes,
            nested: false,
        })
    }

    /// The selector of an entry of a key covering the scopes nested in what it names (`scopes`,
    /// a list of code): a function is selected when it or a module, class, or function holding
    /// it is, and an `exclude` entry names the code nested in what it names
    /// ([`FunctionMatcher::encloses`]).
    pub(crate) fn covering_nested(mut self) -> Self {
        self.nested = true;
        self
    }

    /// Whether `keys` hold for the project function `key` or, covering nested scopes, for one
    /// holding it.
    fn keys_hold_within(&self, keys: &FunctionKeys, project: &ProjectDecls, key: &FuncKey) -> bool {
        self.within(key, |k| keys.hold(project, k))
    }

    /// Whether `test` holds for the project function `key` or, covering nested scopes, for a
    /// module, class, or function holding it.
    fn within(&self, key: &FuncKey, test: impl Fn(&FuncKey) -> bool) -> bool {
        if !self.nested {
            return test(key);
        }
        crate::with_prefixes(&key.qualname).any(|qualname| {
            let holder = FuncKey {
                module: key.module.clone(),
                qualname: qualname.to_owned(),
            };
            test(&holder)
        })
    }

    /// Whether each node of the `exclude` entries selects the project function `key`, in
    /// order: its pattern names it or its keys hold, and none of its `exclude` entries
    /// selects it.
    fn judged(&self, project: &ProjectDecls, key: &FuncKey) -> Vec<bool> {
        let mut out: Vec<bool> = Vec::with_capacity(self.nodes.len());
        for node in &self.nodes {
            let named = match &node.selects {
                FunctionSelects::Pattern(m) if self.nested => m.encloses(key),
                FunctionSelects::Pattern(m) => m.matches(key),
                FunctionSelects::Table(keys) => self.keys_hold_within(keys, project, key),
            };
            out.push(named && !node.exclude.iter().any(|(_, e)| out[*e]));
        }
        out
    }

    /// Whether the table selects the project function `key`.
    pub(crate) fn selects(&self, project: &ProjectDecls, key: &FuncKey) -> bool {
        self.keys_hold_within(&self.keys, project, key)
            && !self.excluded(&self.judged(project, key))
    }

    /// Whether an `exclude` entry of the table selects the function `judged` is of.
    fn excluded(&self, judged: &[bool]) -> bool {
        self.exclude.iter().any(|(_, e)| judged[*e])
    }

    /// The project functions of `all` the table selects.
    pub(crate) fn selected(&self, project: &ProjectDecls, all: &[&FuncKey]) -> FxHashSet<FuncKey> {
        (all.iter())
            .filter(|k| self.selects(project, k))
            .map(|k| (*k).clone())
            .collect()
    }

    /// The rows of the table's source that name no function of `all` the table selects
    /// ([`FunctionKeys::unnamed`]).
    pub(crate) fn unnamed_rows(&self, project: &ProjectDecls, all: &[&FuncKey]) -> Vec<String> {
        self.keys.unnamed(project, all)
    }

    /// Why the table selects no function, or one of its `exclude` entries removes nothing, in
    /// the words of `unmatched-contract-entries`; `None` when neither holds. `all`: the
    /// project's functions.
    pub(crate) fn unmatched(&self, project: &ProjectDecls, all: &[&FuncKey]) -> Option<String> {
        let mut kept: Vec<&FuncKey> = all.to_vec();
        let mut said: Vec<String> = Vec::new();
        for (key, values, test) in self.keys.conditions() {
            let narrowed: Vec<&FuncKey> = (kept.iter().copied())
                .filter(|k| self.within(k, |k| test(project, k)))
                .collect();
            let count = narrowed.len();
            let named = if values.is_empty() {
                format!("`{key}`")
            } else {
                format!("`{key} = {values}`")
            };
            if count == 0 {
                return Some(if said.is_empty() {
                    format!("selects no function: {named} names none")
                } else {
                    format!(
                        "selects no function: {}, {named} none of them",
                        said.join(", ")
                    )
                });
            }
            said.push(if said.is_empty() {
                format!(
                    "`{key}` names {count} {}",
                    plural(count, "function", "functions")
                )
            } else {
                format!("{named} {count} of them")
            });
            kept = narrowed;
        }
        if self.nested {
            kept = (all.iter().copied())
                .filter(|k| self.keys_hold_within(&self.keys, project, k))
                .collect();
        }
        let judged: Vec<Vec<bool>> = kept.iter().map(|k| self.judged(project, k)).collect();
        for (text, e) in &self.exclude {
            if !judged.iter().any(|j| j[*e]) {
                return Some(format!(
                    "has an `exclude` entry, `{text}`, that excludes nothing of this table's selection"
                ));
            }
        }
        (judged.iter().all(|j| self.excluded(j)))
            .then(|| "selects nothing after `exclude`".to_owned())
    }
}
