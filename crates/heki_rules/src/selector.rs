//! The project classes the entries of a list of classes select ([`heki_env::ClassEntry`]): a
//! class pattern, or a selector table. A table is judged against the project's classes once
//! per contract parse, each key one test per class. A selector table of a list of functions
//! ([`heki_env::FunctionTable`]) is one test of a function by its key and the declarations
//! ([`FunctionSelector::selects`]).

use crate::mut_rules::{FunctionMatcher, Overrides, Subclasses, class_set, with_subclasses};
use crate::{CheckContext, DottedPattern, NamePart, RuleConfigError, module_of};
use heki_effect::{Asker, ContractClass, FuncKey, ProjectDecls};
use heki_env::{ClassEntry, ClassTable, FunctionEntry, FunctionTable};
use heki_semantic::mangling;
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

/// A selector table of functions, compiled: each key one test of a project function by its
/// key and the declarations, so the summaries judge it as the rules do.
#[derive(Debug)]
pub(crate) struct FunctionSelector {
    modules: Vec<NamePart>,
    names: Vec<NamePart>,
    subclasses_of: Vec<String>,
    classes: Option<ClassTest>,
    methods: Option<NamePart>,
    /// Each `exclude` entry as written, compiled.
    exclude: Vec<(String, Excluded)>,
}

#[derive(Debug)]
enum Excluded {
    Pattern(FunctionMatcher),
    Table(FunctionSelector),
}

/// The class entry of a function table's `classes`, tested on one class and its project
/// bases: a class pattern takes in the subclasses of what it names, and so do the classes a
/// table selects.
#[derive(Debug)]
enum ClassTest {
    Pattern(DottedPattern),
    Table(Box<ClassKeys>),
}

/// A class table tested on one class.
#[derive(Debug)]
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

/// Whether the project class `fqn` or one of its project bases is `base` (a full dotted name
/// as configured).
fn derives_from(project: &ProjectDecls, lineage: &[String], bases: &[String]) -> bool {
    bases.iter().any(|base| {
        let base = project.canonical(base);
        lineage.iter().any(|c| *c == base)
    })
}

/// The project class `fqn` and its project bases.
fn lineage_of(project: &ProjectDecls, fqn: &str) -> Vec<String> {
    std::iter::once(fqn.to_owned())
        .chain(project.ancestors_of(fqn))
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
        let lineage = lineage_of(project, fqn);
        match self {
            Self::Pattern(pattern) => (lineage.iter())
                .any(|c| pattern.matches_class(&ContractClass::with_qualname(project, c.clone()))),
            Self::Table(keys) => {
                lineage.iter().any(|c| keys.describes(project, c))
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
            && (self.subclasses_of.is_empty()
                || derives_from(project, &lineage_of(project, fqn), &self.subclasses_of))
            && (self.decorated_with.is_empty() || self.decorates(project, &class))
    }

    fn decorates(&self, project: &ProjectDecls, class: &ContractClass) -> bool {
        let (Some(m), Some(q)) = (module(class), qualname(class)) else {
            return false;
        };
        let Some(decl) = project.module(m).and_then(|m| m.classes.get(q)) else {
            return false;
        };
        let listed: Vec<String> = (self.decorated_with.iter())
            .map(|d| project.canonical(d))
            .collect();
        (decl.decorators.iter()).any(|d| listed.contains(&project.canonical(&d.head)))
    }
}

/// The class holding the method `key` by its fqn, when `key` is a method of a project class.
fn owner_class(project: &ProjectDecls, key: &FuncKey) -> Option<String> {
    let (owner, _) = key.qualname.rsplit_once('.')?;
    let fqn = format!("{}.{owner}", key.module);
    project.is_project_class(&fqn).then_some(fqn)
}

impl FunctionSelector {
    pub(crate) fn new(
        table: &FunctionTable,
        context: &'static str,
    ) -> Result<Self, RuleConfigError> {
        let exclude = (table.exclude.iter())
            .map(|e| {
                let compiled = match e {
                    FunctionEntry::Pattern(p) => Excluded::Pattern(FunctionMatcher::place(
                        p,
                        context,
                        Overrides::Off,
                        false,
                    )?),
                    FunctionEntry::Table(t) => Excluded::Table(Self::new(t, context)?),
                };
                Ok((e.text().to_owned(), compiled))
            })
            .collect::<Result<_, RuleConfigError>>()?;
        Ok(Self {
            modules: name_parts(&table.modules, context)?,
            names: name_parts(&table.names, context)?,
            subclasses_of: table.subclasses_of.clone(),
            classes: (table.classes.as_ref())
                .map(|c| ClassTest::new(c, context))
                .transpose()?,
            methods: (table.methods.as_ref())
                .map(|m| NamePart::new(m, m, context))
                .transpose()?,
            exclude,
        })
    }

    /// The keys that narrow the selection, in the order the table is written out, each with
    /// its name, its values as a message shows them, and its test of a project function.
    #[allow(clippy::type_complexity)]
    fn conditions(
        &self,
    ) -> Vec<(
        &'static str,
        String,
        Box<dyn Fn(&ProjectDecls, &FuncKey) -> bool + '_>,
    )> {
        let shown = |values: &mut dyn Iterator<Item = &str>| values.collect::<Vec<_>>().join(", ");
        let mut out: Vec<(
            &'static str,
            String,
            Box<dyn Fn(&ProjectDecls, &FuncKey) -> bool + '_>,
        )> = Vec::new();
        if let Some(classes) = &self.classes {
            out.push((
                "classes",
                String::new(),
                Box::new(move |p, k| owner_class(p, k).is_some_and(|c| classes.holds(p, &c))),
            ));
        }
        if !self.modules.is_empty() {
            let values = shown(&mut self.modules.iter().map(NamePart::text));
            let globs = &self.modules;
            out.push((
                "modules",
                values,
                Box::new(move |_, k| globs.iter().any(|g| g.is_match(&k.module))),
            ));
        }
        if !self.names.is_empty() {
            let values = shown(&mut self.names.iter().map(NamePart::text));
            let globs = &self.names;
            out.push((
                "names",
                values,
                Box::new(move |_, k| globs.iter().any(|g| g.is_match(&k.qualname))),
            ));
        }
        if !self.subclasses_of.is_empty() {
            let values = shown(&mut self.subclasses_of.iter().map(String::as_str));
            let bases = &self.subclasses_of;
            out.push((
                "subclasses-of",
                values,
                Box::new(move |p, k| {
                    owner_class(p, k).is_some_and(|c| derives_from(p, &lineage_of(p, &c), bases))
                }),
            ));
        }
        if let Some(methods) = &self.methods {
            out.push((
                "methods",
                methods.text().to_owned(),
                Box::new(move |p, k| {
                    owner_class(p, k).is_some()
                        && methods.is_match(&mangling::member_name(&k.qualname))
                }),
            ));
        }
        out
    }

    /// Whether the table selects the project function `key`: every key holds, and no
    /// `exclude` entry selects it.
    pub(crate) fn selects(&self, project: &ProjectDecls, key: &FuncKey) -> bool {
        self.conditions()
            .iter()
            .all(|(_, _, holds)| holds(project, key))
            && !self.exclude.iter().any(|(_, e)| e.selects(project, key))
    }

    /// The project functions of `all` the table selects.
    pub(crate) fn selected<'k>(
        &self,
        project: &ProjectDecls,
        all: &[&'k FuncKey],
    ) -> FxHashSet<FuncKey> {
        (all.iter())
            .filter(|k| self.selects(project, k))
            .map(|k| (*k).clone())
            .collect()
    }

    /// Why the table selects no function, or one of its `exclude` entries removes nothing, in
    /// the words of `unmatched-contract-entries`; `None` when neither holds. `all`: the
    /// project's functions.
    pub(crate) fn unmatched(&self, project: &ProjectDecls, all: &[&FuncKey]) -> Option<String> {
        let mut kept: Vec<&FuncKey> = all.to_vec();
        let mut said: Vec<String> = Vec::new();
        for (key, values, holds) in self.conditions() {
            let narrowed: Vec<&FuncKey> =
                kept.iter().copied().filter(|k| holds(project, k)).collect();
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
        let mut left = kept.clone();
        for (text, e) in &self.exclude {
            if !kept.iter().any(|k| e.selects(project, k)) {
                return Some(format!(
                    "has an `exclude` entry, `{text}`, that excludes nothing of this table's selection"
                ));
            }
            left.retain(|k| !e.selects(project, k));
        }
        left.is_empty()
            .then(|| "selects nothing after `exclude`".to_owned())
    }
}

impl Excluded {
    fn selects(&self, project: &ProjectDecls, key: &FuncKey) -> bool {
        match self {
            Self::Pattern(m) => m.matches(key),
            Self::Table(t) => t.selects(project, key),
        }
    }
}
