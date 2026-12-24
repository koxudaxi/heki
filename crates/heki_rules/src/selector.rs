//! The project classes the entries of a list of classes select ([`heki_env::ClassEntry`]): a
//! class pattern, or a selector table. A table is judged against the project's classes once
//! per contract parse, each key one test per class. A selector table of a list of functions
//! ([`heki_env::FunctionTable`]) is one test of a function by its key and the declarations
//! ([`FunctionSelector::selects`]).

use crate::mut_rules::{
    ContractClasses, ContractTarget, FunctionMatcher, MemberPattern, Subclasses, class_set,
    parse_targets, with_subclasses,
};
use crate::unmatched::listed;
use crate::{CheckContext, DottedPattern, NamePart, RuleConfigError, module_of};
use heki_effect::resolver::{ClassDecl, DecoratorObjects, PROTOCOL_BASES};
use heki_effect::{Asker, ContractClass, FuncKey, ProjectDecls};
use heki_env::{AttributeTable, ClassEntry, ClassTable, FunctionEntry, FunctionTable, TESTS};
use heki_semantic::mangling;
use rustc_hash::{FxHashMap, FxHashSet};
use std::borrow::Cow;
use std::sync::{Arc, Mutex, PoisonError};

/// What a selector table selects in the analyzed files, told in the words of
/// `unmatched-contract-entries`.
#[derive(Clone)]
pub(crate) struct Selection {
    /// Why nothing is left of it after its `exclude` entries, when nothing is.
    pub(crate) nothing: Option<String>,
    /// Its parts, in the order a message tells of them. A table that selects nothing before its
    /// `exclude` entries says nothing of them.
    pub(crate) parts: Vec<Part>,
}

/// An `exclude` entry of a selector table, or an alternative of its `attributes`.
#[derive(Clone)]
pub(crate) struct Part {
    /// Its path in the table: a list (`exclude`, [`CLASSES_EXCLUDE`]) and the place there.
    pub(crate) at: (&'static str, usize),
    pub(crate) text: String,
    /// It removes or names something of the selection, or may.
    pub(crate) used: bool,
}

/// The lists whose parts a message tells of in other words than those of `exclude`.
pub(crate) const CLASSES_EXCLUDE: &str = "classes.exclude";
pub(crate) const ATTRIBUTES: &str = "attributes";

impl Part {
    /// Why `idle`, the parts of one table that do nothing, are none: the first of them, and the
    /// other alternatives with an alternative.
    fn why(idle: &[&Self]) -> Option<String> {
        let Part { at, text, .. } = idle.first()?;
        let holder = match at.0 {
            ATTRIBUTES => {
                let lacking = idle.iter().filter(|part| part.at.0 == ATTRIBUTES);
                let lacking = Vec::from_iter(lacking.map(|part| part.text.clone()));
                let (alternatives, them) = match lacking.len() {
                    1 => ("alternative", "it names"),
                    _ => ("alternatives", "they name"),
                };
                let quoted = listed(&lacking, |a| format!("`{a}`"));
                return Some(format!(
                    "names no attribute through the `attributes` {alternatives} {quoted}: no member of the classes it selects is one {them}"
                ));
            }
            CLASSES_EXCLUDE => "its `classes` table ",
            _ => "",
        };
        Some(format!(
            "{holder}has an `exclude` entry, `{text}`, that excludes nothing of this table's selection"
        ))
    }
}

impl Selection {
    pub(crate) fn nothing(why: String) -> Self {
        Self {
            nothing: Some(why),
            parts: Vec::new(),
        }
    }

    /// What a table selects that has the `exclude` entries `exclude`, each with whether it
    /// removes something, and selects something after them (`selects`) or not.
    pub(crate) fn after_exclude<'t>(
        exclude: impl Iterator<Item = (&'t str, bool)>,
        selects: bool,
    ) -> Self {
        let part = |(at, (text, used)): (usize, (&str, bool))| Part {
            at: ("exclude", at),
            text: text.to_owned(),
            used,
        };
        Self {
            nothing: (!selects).then(|| "selects nothing after `exclude`".to_owned()),
            parts: exclude.enumerate().map(part).collect(),
        }
    }

    /// Why a table names nothing, or a part of it does nothing: `tables` is the table with each
    /// value of its names, or the one table without. A part does nothing when none of them uses
    /// it and one says so. Also the table the reason is of, and whether one selects something.
    pub(crate) fn unmatched(tables: &[&Self]) -> Option<(usize, String, bool)> {
        let parts = tables.iter().flat_map(|table| &table.parts);
        let used: FxHashSet<_> = parts.filter(|part| part.used).map(|part| part.at).collect();
        let idle = |(at, table): (usize, &&Self)| {
            let idle = table.parts.iter().filter(|part| !used.contains(&part.at));
            Some((at, Part::why(&Vec::from_iter(idle))?))
        };
        let selects = tables.iter().any(|table| table.nothing.is_none());
        let nothing = || Some((0, tables.first()?.nothing.clone()?));
        let idle = tables.iter().enumerate().find_map(idle);
        let (at, why) = idle.or_else(|| nothing().filter(|_| !selects))?;
        Some((at, why, selects))
    }
}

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

    /// What the table selects of the classes `all`.
    pub(crate) fn selection(
        &self,
        cx: &CheckContext<'_>,
        all: &ContractClasses,
        subclasses: Subclasses,
    ) -> Selection {
        let selected = match self.keys.narrowed(cx, all) {
            Ok(named) => with_subclasses(cx, named, subclasses),
            Err(why) => return Selection::nothing(format!("selects no class: {why}")),
        };
        let removed = selections(&self.nodes, cx, all, subclasses);
        let mut left = selected.clone();
        for (_, e) in &self.exclude {
            left.retain(|fqn| !removed[*e].contains(fqn));
        }
        let selects = !left.is_empty();
        let removes = |e: usize| selected.iter().any(|fqn| removed[e].contains(fqn));
        let exclude = (self.exclude.iter()).map(|(text, e)| (text.as_str(), removes(*e)));
        Selection::after_exclude(exclude, selects)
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
            let bases = named_bases(cx.decls, &self.subclasses_of);
            let fqns = (bases.into_iter().flat_map(|base| {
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

/// The classes the names of a `subclasses-of` key stand for, by their canonical names. A
/// protocol base stands for both (`typing.Protocol`, `typing_extensions.Protocol`): either makes
/// a class a protocol, and a project imports the one the Python versions it supports need.
fn named_bases(project: &ProjectDecls, written: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::with_capacity(written.len() + 1);
    let mut protocol = false;
    for base in written.iter().map(|base| project.canonical(base)) {
        match PROTOCOL_BASES.contains(&base.as_str()) {
            true => protocol = true,
            false => out.push(base),
        }
    }
    if protocol {
        out.extend(PROTOCOL_BASES.iter().map(|b| (*b).to_owned()));
    }
    out
}

/// The decorators of a `decorated-with` key by the object each is bound to.
fn decorators(project: &ProjectDecls, written: &[String]) -> FxHashSet<String> {
    written.iter().map(|d| project.canonical(d)).collect()
}

/// Whether the class `decl` carries one of `listed` ([`decorators`]), told by the object each
/// of its decorators is bound to: the test of `decorated-with`.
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
    let glob = (table.attributes_glob()).expect("an attribute table names members");
    let attr = MemberPattern::held_by(glob, &classes, all, context)?;
    Ok(ContractTarget::members(
        text.to_owned(),
        (classes, attr),
        table.key_text().map(str::to_owned),
        exclude,
    ))
}

/// The methods the attribute table `table` (`text`, as written), an entry of the `call-owners`
/// `targets`, names: those its classes define in their bodies, with a name its `attributes` glob
/// names, apart from what its `exclude` entries name. A member that is no method is no call
/// target.
pub(crate) fn selected_methods(
    cx: &CheckContext<'_>,
    all: &ContractClasses,
    (text, table): (&str, &AttributeTable),
    context: &'static str,
) -> Result<FxHashSet<FuncKey>, RuleConfigError> {
    let target = attribute_target(cx, all, (text, table), ("call-owners", context))?;
    let defined = |key: &FuncKey| {
        (owner_class(cx.decls, key))
            .is_some_and(|class| target.matches(&class, &mangling::member_name(&key.qualname)))
    };
    let keys = cx.code_keys();
    Ok(keys.into_iter().filter(|k| defined(k)).cloned().collect())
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
    literal_excludes: FxHashSet<String>,
    /// Top-level `exclude` node indices not covered by `literal_excludes`.
    other_excludes: Vec<usize>,
    literal_nodes: FxHashSet<usize>,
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
    /// The table `<tests>` stands for ([`FunctionTable::tests`]): the code of the test modules.
    tests: bool,
    module_texts: Vec<String>,
    literal_modules: FxHashSet<String>,
    glob_modules: Vec<NamePart>,
    names: Vec<NamePart>,
    subclasses_of: Vec<String>,
    decorated_with: Vec<String>,
    /// The definitions `decorated-with` needs a decorator on ([`every_definition`]).
    every_definition: Option<bool>,
    methods: Option<NamePart>,
}

/// One key of a function table that narrows its selection ([`FunctionKeys::given`]).
#[derive(Debug, Clone, Copy)]
enum FunctionKey {
    Tests,
    Modules,
    Names,
    SubclassesOf,
    DecoratedWith,
    Methods,
}

/// Which definitions of one name, judged together, `decorated-with` needs a listed decorator on:
/// every one (`Some(true)`) for a key that takes code out of what the contract checks or counts it
/// as doing what is asked for, one (`Some(false)`) for a key saying what is checked. `ends-at`
/// says what is compared and stops the walk there: one, and none without a decorator (`None`).
fn every_definition(context: &str) -> Option<bool> {
    let key = context.rsplit('.').next().unwrap_or(context);
    let takes_out = key.starts_with("allow") || matches!(key, "exclude" | "invalidators");
    (key != "ends-at").then_some(takes_out)
}

fn name_parts(texts: &[String], context: &'static str) -> Result<Vec<NamePart>, RuleConfigError> {
    texts.iter().map(|t| NamePart::new(t, t, context)).collect()
}

/// Pre-resolved `subclasses-of` and `decorated-with` sets for one [`ProjectDecls`], so
/// evaluating a selector across many functions avoids rebuilding them per function.
pub(crate) struct ResolvedRefs {
    root: KeyRefs,
    nodes: Vec<Option<KeyRefs>>,
}

struct KeyRefs {
    bases: FxHashSet<String>,
    decorators: FxHashSet<String>,
}

impl KeyRefs {
    fn of(keys: &FunctionKeys, project: &ProjectDecls) -> Self {
        let bases = if keys.subclasses_of.is_empty() {
            FxHashSet::default()
        } else {
            named_bases(project, &keys.subclasses_of)
                .into_iter()
                .collect()
        };
        let decorators = if keys.decorated_with.is_empty() {
            FxHashSet::default()
        } else {
            decorators(project, &keys.decorated_with)
        };
        Self { bases, decorators }
    }
}

/// Whether the project class `fqn` is or derives from one of the classes `bases` names, a base
/// outside the project included ([`ProjectDecls::derives_from`], [`named_bases`]).
fn derives_from(project: &ProjectDecls, fqn: &str, bases: &[String]) -> bool {
    (named_bases(project, bases).iter()).any(|base| project.derives_from(fqn, base))
}

fn derives_from_cached(project: &ProjectDecls, fqn: &str, bases: &FxHashSet<String>) -> bool {
    let canon = project.canonical(fqn);
    bases.contains(&canon) || bases.iter().any(|base| project.derives_from(&canon, base))
}

/// Whether the definitions of the project function `key` that `every` asks for
/// ([`every_definition`]) carry one of the decorators in `listed`, or it is a method of a project
/// class carrying one, told by the object each decorator is bound to. The declarations keep the decorators of a function but those that
/// return it as defined (`staticmethod`, `typing.final`).
fn decorated_in(
    project: &ProjectDecls,
    key: &FuncKey,
    listed: &FxHashSet<String>,
    every: Option<bool>,
) -> bool {
    let definitions = (project.function_decl(key))
        .and_then(|f| f.decorator_objects.as_deref())
        .unwrap_or_default();
    let marked = |d: &DecoratorObjects| d.iter().any(|o| listed.contains(&project.canonical(o)));
    let by_class = || {
        (owner_class(project, key))
            .and_then(|class| project.class_decl(&class))
            .is_some_and(|decl| carries(project, decl, listed))
    };
    let as_asked = |d: &DecoratorObjects| match every {
        Some(every) => !every || marked(d),
        None => !d.is_empty(),
    };
    definitions.iter().any(marked) && definitions.iter().all(as_asked) || by_class()
}

/// The class holding the method `key` by its fqn, when `key` is a method of a project class.
fn owner_class(project: &ProjectDecls, key: &FuncKey) -> Option<String> {
    let (owner, _) = key.qualname.rsplit_once('.')?;
    let fqn = format!("{}.{owner}", key.module);
    project.is_project_class(&fqn).then_some(fqn)
}

/// A function table onto `nodes` after the entries of its `exclude`, which take code out of what
/// it selects, and so back into what it takes out; its position.
fn push_function(
    table: &FunctionTable,
    context: &'static str,
    every: Option<bool>,
    nodes: &mut Vec<FunctionNode>,
) -> Result<usize, RuleConfigError> {
    let exclude = function_excluded(table, context, every.map(|e| !e), nodes)?;
    nodes.push(FunctionNode {
        selects: FunctionSelects::Table(Box::new(FunctionKeys::new(table, context, every)?)),
        exclude,
    });
    Ok(nodes.len() - 1)
}

/// The `exclude` entries of the function table `table` onto `nodes`, each as written with its
/// position.
fn function_excluded(
    table: &FunctionTable,
    context: &'static str,
    every: Option<bool>,
    nodes: &mut Vec<FunctionNode>,
) -> Result<Vec<(String, usize)>, RuleConfigError> {
    let mut exclude = Vec::new();
    for e in &table.exclude {
        let at = match e {
            FunctionEntry::Pattern(p) => {
                let matcher = FunctionMatcher::place(p, context)?;
                nodes.push(FunctionNode {
                    selects: FunctionSelects::Pattern(Box::new(matcher)),
                    exclude: Vec::new(),
                });
                nodes.len() - 1
            }
            FunctionEntry::Table(t) => push_function(t, context, every, nodes)?,
        };
        exclude.push((e.text().to_owned(), at));
    }
    Ok(exclude)
}

impl FunctionKeys {
    /// The keys of `table`, with [`Self::every_definition`].
    fn new(
        table: &FunctionTable,
        context: &'static str,
        every_definition: Option<bool>,
    ) -> Result<Self, RuleConfigError> {
        let mut literal_modules = FxHashSet::default();
        let mut glob_modules = Vec::new();
        for module in &table.modules {
            let part = NamePart::new(module, module, context)?;
            if module.contains(['*', '?', '[', ']', '{', '}', '\\']) {
                glob_modules.push(part);
            } else {
                literal_modules.insert(module.clone());
            }
        }
        Ok(Self {
            tests: table.tests,
            module_texts: table.modules.clone(),
            literal_modules,
            glob_modules,
            names: name_parts(&table.names, context)?,
            subclasses_of: table.subclasses_of.clone(),
            decorated_with: table.decorated_with.clone(),
            every_definition,
            methods: (table.methods.as_ref())
                .map(|m| NamePart::new(m, m, context))
                .transpose()?,
        })
    }

    /// The keys the table gives, in the order the table is written out.
    fn given(&self) -> impl Iterator<Item = FunctionKey> {
        [
            self.tests.then_some(FunctionKey::Tests),
            (!self.module_texts.is_empty()).then_some(FunctionKey::Modules),
            (!self.names.is_empty()).then_some(FunctionKey::Names),
            (!self.subclasses_of.is_empty()).then_some(FunctionKey::SubclassesOf),
            (!self.decorated_with.is_empty()).then_some(FunctionKey::DecoratedWith),
            self.methods.as_ref().map(|_| FunctionKey::Methods),
        ]
        .into_iter()
        .flatten()
    }

    /// The name of `key` and its values as a message shows them.
    fn shown(&self, key: FunctionKey) -> (&'static str, String) {
        fn joined<'t>(values: impl Iterator<Item = &'t str>) -> String {
            values.collect::<Vec<_>>().join(", ")
        }
        match key {
            FunctionKey::Tests => (TESTS, String::new()),
            FunctionKey::Modules => (
                "modules",
                joined(self.module_texts.iter().map(String::as_str)),
            ),
            FunctionKey::Names => ("names", joined(self.names.iter().map(NamePart::text))),
            FunctionKey::SubclassesOf => (
                "subclasses-of",
                joined(self.subclasses_of.iter().map(String::as_str)),
            ),
            FunctionKey::DecoratedWith => (
                "decorated-with",
                joined(self.decorated_with.iter().map(String::as_str)),
            ),
            FunctionKey::Methods => ("methods", joined(self.methods.iter().map(NamePart::text))),
        }
    }

    fn uses_declarations(&self) -> bool {
        self.tests
            || self.methods.is_some()
            || !self.subclasses_of.is_empty()
            || !self.decorated_with.is_empty()
    }

    /// Whether `key` of the table holds for the project function `func`.
    fn holds(&self, key: FunctionKey, project: &ProjectDecls, func: &FuncKey) -> bool {
        self.holds_as(key, project, func, &func.module, None)
    }

    fn holds_as(
        &self,
        key: FunctionKey,
        project: &ProjectDecls,
        func: &FuncKey,
        module: &str,
        refs: Option<&KeyRefs>,
    ) -> bool {
        match key {
            FunctionKey::Tests => (project.module(&func.module)).is_some_and(|m| m.test_module),
            FunctionKey::Modules => {
                self.literal_modules.contains(module)
                    || self.glob_modules.iter().any(|g| g.is_match(module))
            }
            FunctionKey::Names => self.names.iter().any(|g| g.is_match(&func.qualname)),
            FunctionKey::SubclassesOf => owner_class(project, func).is_some_and(|c| match refs {
                Some(refs) => derives_from_cached(project, &c, &refs.bases),
                None => derives_from(project, &c, &self.subclasses_of),
            }),
            FunctionKey::DecoratedWith => {
                let listed = refs.map_or_else(
                    || Cow::Owned(decorators(project, &self.decorated_with)),
                    |refs| Cow::Borrowed(&refs.decorators),
                );
                decorated_in(project, func, &listed, self.every_definition)
            }
            FunctionKey::Methods => {
                owner_class(project, func).is_some()
                    && (self.methods.iter())
                        .any(|m| m.is_match(&mangling::member_name(&func.qualname)))
            }
        }
    }

    fn hold(&self, project: &ProjectDecls, func: &FuncKey) -> bool {
        self.given().all(|key| self.holds(key, project, func))
    }

    fn hold_as(
        &self,
        project: &ProjectDecls,
        func: &FuncKey,
        module: &str,
        refs: Option<&KeyRefs>,
    ) -> bool {
        self.given()
            .all(|key| self.holds_as(key, project, func, module, refs))
    }
}

/// The project functions of the function tables one check has matched, by the inline form of
/// each table, those of the tables covering nested code and of each reading of the definitions
/// ([`every_definition`]) apart ([`selected_functions`]).
#[derive(Default)]
pub(crate) struct TableSelections(Mutex<[FxHashMap<String, Arc<FxHashSet<FuncKey>>>; 6]>);

/// The project functions the function table `table`, written `text`, of the key `context`
/// selects (`nested`: [`FunctionSelector::covering_nested`]), matched once per check: every
/// contract naming the same table, through a group or written out, shares them.
pub(crate) fn selected_functions(
    cx: &CheckContext<'_>,
    (text, table): (&str, &FunctionTable),
    context: &'static str,
    nested: bool,
) -> Result<Arc<FxHashSet<FuncKey>>, RuleConfigError> {
    let kept = || {
        let tables = cx.table_selections.0.lock();
        tables.unwrap_or_else(PoisonError::into_inner)
    };
    // The text of a table has the keys of the tables in its `exclude` too.
    let apart = usize::from(text.contains("decorated-with"));
    let read = every_definition(context).map_or(2, usize::from) * apart;
    let read_alike = usize::from(nested) + 2 * read;
    if let Some(selected) = kept()[read_alike].get(text) {
        return Ok(Arc::clone(selected));
    }
    let selector = FunctionSelector::new(table, context)?;
    let selector = if nested {
        selector.covering_nested()
    } else {
        selector
    };
    let selected = Arc::new(selector.selected(cx.decls, &cx.code_keys()));
    kept()[read_alike].insert(text.to_owned(), Arc::clone(&selected));
    Ok(selected)
}

impl FunctionSelector {
    pub(crate) fn new(
        table: &FunctionTable,
        context: &'static str,
    ) -> Result<Self, RuleConfigError> {
        let mut nodes = Vec::new();
        let every = every_definition(context);
        let exclude = function_excluded(table, context, every.map(|e| !e), &mut nodes)?;
        let mut literal_excludes = FxHashSet::default();
        let mut other_excludes = Vec::new();
        let mut literal_nodes = FxHashSet::default();
        for (text, idx) in &exclude {
            if matches!(
                &nodes[*idx],
                FunctionNode {
                    selects: FunctionSelects::Pattern(_),
                    exclude,
                } if exclude.is_empty()
            ) && crate::names_module_literally(text)
            {
                literal_excludes.insert(text.clone());
                literal_nodes.insert(*idx);
            } else {
                other_excludes.push(*idx);
            }
        }
        Ok(Self {
            keys: FunctionKeys::new(table, context, every)?,
            exclude,
            literal_excludes,
            other_excludes,
            literal_nodes,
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

    pub(crate) fn uses_declarations(&self) -> bool {
        self.keys.uses_declarations()
            || self.nodes.iter().any(|node| match &node.selects {
                FunctionSelects::Table(keys) => keys.uses_declarations(),
                FunctionSelects::Pattern(_) => false,
            })
    }

    pub(crate) fn resolve_refs(&self, project: &ProjectDecls) -> ResolvedRefs {
        ResolvedRefs {
            root: KeyRefs::of(&self.keys, project),
            nodes: self
                .nodes
                .iter()
                .map(|node| match &node.selects {
                    FunctionSelects::Table(keys) => Some(KeyRefs::of(keys, project)),
                    FunctionSelects::Pattern(_) => None,
                })
                .collect(),
        }
    }

    fn judge_nodes_as(
        &self,
        project: &ProjectDecls,
        key: &FuncKey,
        module: &str,
        refs: Option<&ResolvedRefs>,
    ) -> Vec<bool> {
        let pattern_key = (module != key.module).then(|| FuncKey {
            module: module.to_owned(),
            qualname: key.qualname.clone(),
        });
        let mut judged: Vec<bool> = vec![false; self.nodes.len()];
        for (i, node) in self.nodes.iter().enumerate() {
            if self.literal_nodes.contains(&i) {
                continue;
            }
            let named = match &node.selects {
                FunctionSelects::Pattern(m) => {
                    let k = pattern_key.as_ref().unwrap_or(key);
                    if self.nested {
                        m.encloses(k)
                    } else {
                        m.matches(k)
                    }
                }
                FunctionSelects::Table(keys) => {
                    let node_refs = refs.and_then(|r| r.nodes[i].as_ref());
                    self.within(key, |k| keys.hold_as(project, k, module, node_refs))
                }
            };
            judged[i] = named && !node.exclude.iter().any(|(_, e)| judged[*e]);
        }
        judged
    }

    /// Whether `key` (whose declarations are under `key.module`) is selected when its module is
    /// named `module`, without allocating an exclusion vector when all excludes are literals.
    pub(crate) fn is_selected_as(
        &self,
        project: &ProjectDecls,
        key: &FuncKey,
        module: &str,
        refs: Option<&ResolvedRefs>,
    ) -> bool {
        let root_refs = refs.map(|r| &r.root);
        if !self.within(key, |k| self.keys.hold_as(project, k, module, root_refs)) {
            return false;
        }
        if !self.literal_excludes.is_empty()
            && crate::contracts::literal_key_hit(module, &key.qualname, self.nested, |s| {
                self.literal_excludes.contains(s)
            })
        {
            return false;
        }
        if self.other_excludes.is_empty() {
            return true;
        }
        let judged = self.judge_nodes_as(project, key, module, refs);
        !self.other_excludes.iter().any(|&e| judged[e])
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

    /// What the table selects of `all`, the project's functions.
    pub(crate) fn selection(&self, project: &ProjectDecls, all: &[&FuncKey]) -> Selection {
        let mut kept: Vec<&FuncKey> = all.to_vec();
        let mut said: Vec<String> = Vec::new();
        for given in self.keys.given() {
            let (key, values) = self.keys.shown(given);
            let narrowed: Vec<&FuncKey> = (kept.iter().copied())
                .filter(|k| self.within(k, |k| self.keys.holds(given, project, k)))
                .collect();
            let count = narrowed.len();
            let named = match given {
                FunctionKey::Tests => format!("`{key}`"),
                _ => format!("`{key} = {values}`"),
            };
            if count == 0 {
                return Selection::nothing(if said.is_empty() {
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
        let selects = !judged.iter().all(|j| self.excluded(j));
        let removes = |e: usize| judged.iter().any(|j| j[e]);
        let exclude = (self.exclude.iter()).map(|(text, e)| (text.as_str(), removes(*e)));
        Selection::after_exclude(exclude, selects)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use heki_env::{EffectBoundaryRule, HekiConfig, InvalidationRule, ScopeEntry};

    #[test]
    fn mixed_exclusions_and_non_nested_selector_branches_are_exercised() {
        let mut sub = FunctionTable::default();
        sub.modules = vec!["pkg.sub".to_owned()];
        sub.decorated_with = vec!["pkg.d".to_owned()];
        sub.exclude = vec![FunctionEntry::Pattern("pkg.sub.keep".to_owned())];
        let mut table = FunctionTable::default();
        table.modules = vec!["pkg.*".to_owned()];
        table.exclude = vec![
            FunctionEntry::Pattern("pkg.lit".to_owned()),
            FunctionEntry::Pattern("pkg.glob_*".to_owned()),
            FunctionEntry::Table(Box::new(sub)),
        ];
        let selector = FunctionSelector::new(&table, "scopes").unwrap();
        let decls = ProjectDecls::default();
        assert!(selector.uses_declarations());
        let refs = selector.resolve_refs(&decls);
        let key = |m: &str, q: &str| FuncKey {
            module: m.to_owned(),
            qualname: q.to_owned(),
        };
        assert!(!selector.is_selected_as(&decls, &key("old", "lit"), "pkg", Some(&refs)));
        assert!(selector.is_selected_as(&decls, &key("old.lit", "f"), "pkg.lit", Some(&refs)));
        assert!(!selector.is_selected_as(
            &decls,
            &key("old.glob_a", "f"),
            "pkg.glob_a",
            Some(&refs)
        ));
        assert!(selector.is_selected_as(&decls, &key("old.ok", "f"), "pkg.ok", Some(&refs)));
        let nested = FunctionSelector::new(&table, "scopes")
            .unwrap()
            .covering_nested();
        assert!(!nested.is_selected_as(&decls, &key("old.glob_b", "f"), "pkg.glob_b", Some(&refs)));
        assert!(nested.is_selected_as(&decls, &key("old.sub", "f"), "pkg.sub", Some(&refs)));
        assert!(!nested.is_selected_as(&decls, &key("old.lit", "f"), "pkg.lit", Some(&refs)));

        let mut scope_table = FunctionTable::default();
        scope_table.modules = vec!["pkg.*".to_owned()];
        scope_table.decorated_with = vec!["pkg.d".to_owned()];
        scope_table.exclude = vec![FunctionEntry::Pattern("pkg.exc".to_owned())];
        let mut bad_table = FunctionTable::default();
        bad_table.modules = vec!["[bad".to_owned()];
        let mut cfg = HekiConfig::default();
        cfg.effect_boundaries.push(EffectBoundaryRule {
            scopes: vec![
                ScopeEntry::Code(FunctionEntry::Table(Box::new(scope_table))),
                ScopeEntry::Code(FunctionEntry::Table(Box::new(bad_table.clone()))),
            ],
            ..EffectBoundaryRule::default()
        });

        let mut inv_table = FunctionTable::default();
        inv_table.modules = vec!["pkg".to_owned()];
        cfg.invalidation.push(InvalidationRule {
            name: "inv".to_owned(),
            invalidators: vec![
                FunctionEntry::Table(Box::new(inv_table)),
                FunctionEntry::Table(Box::new(bad_table)),
            ],
            ..InvalidationRule::default()
        });
        cfg.write_owners.push(heki_env::WriteOwnerRule {
            name: "wo".to_owned(),
            targets: vec![heki_env::AttributeEntry::Pattern("pkg.x".to_owned())],
            ..heki_env::WriteOwnerRule::default()
        });
        let configured = crate::contracts::configured_names(&cfg);
        let same_rows = [("pkg", "pkg", &["f"][..])];
        assert!(
            crate::contracts::first_name_change(
                &configured,
                &same_rows,
                (&decls, None),
                DottedPattern::names_as_imported,
            )
            .is_none()
        );
    }
}
