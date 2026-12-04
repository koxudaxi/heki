//! The project classes the entries of a list of classes select ([`heki_env::ClassEntry`]): a
//! class pattern, or a selector table. A table is judged against the project's classes once
//! per contract parse, each key one test per class.

use crate::mut_rules::{Subclasses, class_set, with_subclasses};
use crate::{CheckContext, DottedPattern, NamePart, RuleConfigError, module_of};
use heki_effect::{Asker, ContractClass};
use heki_env::{ClassEntry, ClassTable};
use rustc_hash::FxHashSet;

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
    all: &[ContractClass],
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
        all: &[ContractClass],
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
        all: &[ContractClass],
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
        let listed: FxHashSet<String> = (self.decorated_with.iter())
            .map(|d| cx.decls.canonical(d))
            .collect();
        let classes = cx.index.files.values().flat_map(|f| {
            (f.decls.classes.iter()).map(move |(q, decl)| (format!("{}.{q}", f.module_name), decl))
        });
        (classes.filter(|(_, decl)| {
            (decl.decorators.iter()).any(|d| listed.contains(&cx.decls.canonical(&d.head)))
        }))
        .map(|(fqn, _)| fqn)
        .collect()
    }

    /// The classes of `all` every key selects.
    fn selected_classes(&self, cx: &CheckContext<'_>, all: &[ContractClass]) -> FxHashSet<String> {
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
        all: &'a [ContractClass],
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
        all: &[ContractClass],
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
    all: &[ContractClass],
    (entries, context): (&[ClassEntry], &'static str),
    subclasses: Subclasses,
) -> Result<Vec<FxHashSet<String>>, RuleConfigError> {
    (entries.iter())
        .map(|e| Ok(ClassSelector::new(e, context)?.select(cx, all, subclasses)))
        .collect()
}
