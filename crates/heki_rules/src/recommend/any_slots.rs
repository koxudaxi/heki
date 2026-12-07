//! The attribute slots behind the `any-value` calls of `heki recommend`: a call on an item of an
//! attribute annotated with `Any` or `object` items (`list[Any]`) names the attribute
//! ([`heki_effect::SlotRef`]), and the classes the project stores there
//! ([`heki_effect::slots::SlotClasses`]) are offered as the annotation that names them, once the
//! annotation trial shows that the annotation changes what heki sees: the function makes fewer
//! calls on `Any` items of the slot. The value under a literal key of a dict whose every key is literal is a
//! `TypedDict` candidate, listed with no edit. The offer is no report and makes no claim of a
//! bug: a type checker reads the slot once it is annotated.

use super::RecommendError;
use super::blind_spots::UnresolvedCalls;
use crate::blind_spots::BlindSpots;
use crate::project::{Facts, Indexed, ParsedFile, Project, parse_source};
use crate::selection::RuleSelection;
use heki_ast::raw_ast::{self as ast, Expr, Stmt};
use heki_ast::{Ranged, Span};
use heki_effect::slots::SlotPart;
use heki_effect::{OffsetMap, ProjectDecls, ProjectIndex, SlotRef};
use schemars::JsonSchema;
use serde::Serialize;
use std::collections::BTreeMap;

/// The slot an `any-value` group's calls read their receiver from.
#[derive(Debug, Clone, Serialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct AnySlot {
    /// The class of the instance the attribute is read from.
    pub holder: String,
    pub attribute: String,
    /// `items` (a list, tuple, set or deque), `values` (a dict), or `["key"]` (the value of a
    /// dict under one literal key).
    pub part: String,
    /// The attribute's annotation as the class writes it, when heki finds it.
    pub annotation: Option<String>,
    /// The annotation naming the classes stored into the part, offered when, in the annotation
    /// trial with it, the function makes fewer calls on `Any` items of the slot.
    pub offer: Option<String>,
    /// For a literal key of a dict whose every key the project's stores write as a literal:
    /// each key with the classes stored under it, a `TypedDict` candidate.
    pub typed_dict: Option<Vec<SlotKey>>,
    /// The stores of the classes `offer` or `typed_dict` names.
    pub stores: Vec<SlotStoreAt>,
    #[serde(skip)]
    #[schemars(skip)]
    pub(super) slot: SlotRef,
    /// The class whose code writes the annotation (the holder or a base).
    #[serde(skip)]
    #[schemars(skip)]
    annotated_in: Option<String>,
}

/// One key of a [`AnySlot::typed_dict`] candidate.
#[derive(Debug, Clone, Serialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct SlotKey {
    pub key: String,
    pub classes: Vec<String>,
}

/// A store of a class into a slot.
#[derive(Debug, Clone, Serialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct SlotStoreAt {
    pub class: String,
    pub path: String,
    pub line: u32,
}

impl AnySlot {
    /// The slot as [`super::blind_spots::Discovered`] lists it, before [`prepare`].
    pub(super) fn of(slot: &SlotRef) -> Self {
        Self {
            holder: slot.holder.clone(),
            attribute: slot.attr.clone(),
            part: slot.part.text(),
            annotation: None,
            offer: None,
            typed_dict: None,
            stores: Vec::new(),
            slot: slot.clone(),
            annotated_in: None,
        }
    }
}

/// An annotation edit the trial tries for the group at `group`, whose function makes `calls`
/// calls on items of `slot`.
pub(super) struct Candidate {
    group: usize,
    function: String,
    calls: usize,
    slot: SlotRef,
    file: usize,
    span: Span,
    text: String,
}

/// Fills in each listed slot what the index knows (its annotation, the classes stored, a
/// `TypedDict` candidate) and returns the annotation edits for the trial.
pub(super) fn prepare(
    unresolved: &mut [UnresolvedCalls],
    index: &ProjectIndex,
    decls: &ProjectDecls,
    files: &[ParsedFile],
    deferred_annotations: bool,
    shown: &dyn Fn(&std::path::Path) -> String,
) -> Vec<Candidate> {
    let mut candidates = Vec::new();
    for (group, u) in unresolved.iter_mut().enumerate() {
        let Some(slot) = u.slot.as_mut() else {
            continue;
        };
        let found = declared_annotation(decls, files, &slot.slot);
        slot.annotation = found.as_ref().map(|f| f.text.clone());
        slot.annotated_in = found.as_ref().map(|f| f.class.clone());
        // The edit changes the annotation for every instance of the class that writes it, so
        // the stores of its whole family count, not only those of the holder's.
        let annotated = slot.annotated_in.as_ref().unwrap_or(&slot.slot.holder);
        let parts = index.slot_classes(decls, annotated);
        let of_attr: Vec<_> = (parts.iter())
            .filter(|p| p.attr == slot.slot.attr)
            .collect();
        let Some(classes) = (of_attr.iter())
            .find(|p| p.part == slot.slot.part)
            .and_then(|p| p.classes.as_ref())
        else {
            continue;
        };
        if matches!(slot.slot.part, SlotPart::Key(_)) {
            slot.typed_dict = typed_dict(&of_attr);
            if slot.typed_dict.is_some() {
                let keyed = (of_attr.iter()).filter(|p| matches!(p.part, SlotPart::Key(_)));
                let classes = keyed.flat_map(|p| p.classes.iter().flatten());
                slot.stores = stores_of(classes, shown);
            }
            continue;
        }
        let Some(found) = found else {
            continue;
        };
        let file = &files[found.file];
        let names: Option<Vec<(String, bool)>> = (classes.iter())
            .map(|c| local_name(file, &c.class, found.span.start))
            .collect();
        let Some(names) = names else {
            continue;
        };
        let union = (names.iter().map(|(name, _)| name.as_str()))
            .collect::<Vec<_>>()
            .join(" | ");
        // A class-body annotation evaluated where the class statement runs raises `NameError`
        // on a name the module binds only below it: the union goes in quotes then (all of it, as
        // `str | type` raises `TypeError`).
        let evaluated =
            found.in_class_body && !file.semantic.has_future_annotations && !deferred_annotations;
        let union = if evaluated && names.iter().any(|(_, bound)| !bound) {
            format!("\"{union}\"")
        } else {
            union
        };
        let text = format!(
            "{}{union}{}",
            &found.text[..found.item.0],
            &found.text[found.item.1..]
        );
        slot.offer = Some(text);
        slot.stores = stores_of(classes.iter(), shown);
        let start = found.span.start + offset(found.item.0);
        let end = found.span.start + offset(found.item.1);
        candidates.push(Candidate {
            group,
            function: u.function.clone(),
            calls: u.counts.calls,
            slot: slot.slot.clone(),
            file: found.file,
            span: Span { start, end },
            text: union,
        });
    }
    candidates
}

/// The stores of `classes`, each site once.
fn stores_of<'c>(
    classes: impl Iterator<Item = &'c heki_effect::slots::StoredClass>,
    shown: &dyn Fn(&std::path::Path) -> String,
) -> Vec<SlotStoreAt> {
    (classes.flat_map(|c| c.sites.iter().map(move |s| (c, s))))
        .map(|(c, (path, line))| SlotStoreAt {
            class: c.class.clone(),
            path: shown(std::path::Path::new(path)),
            line: *line,
        })
        .collect()
}

fn offset(at: usize) -> u32 {
    u32::try_from(at).unwrap_or(u32::MAX)
}

/// The keys of a dict slot whose every value the stores write under a literal key, each with its
/// classes: none when a store adds a value under a computed key or past the keys the fact keeps
/// ([`heki_effect::slots::SlotClasses::other_keys`]), or a value of no class.
fn typed_dict(parts: &[&heki_effect::slots::SlotClasses]) -> Option<Vec<SlotKey>> {
    let values = parts.iter().find(|p| p.part == SlotPart::Values)?;
    if values.other_keys {
        return None;
    }
    values.classes.as_ref()?;
    let mut keys = Vec::new();
    for p in parts {
        let SlotPart::Key(key) = &p.part else {
            continue;
        };
        let classes = (p.classes.as_ref()?.iter()).map(|c| c.class.clone());
        keys.push(SlotKey {
            key: key.clone(),
            classes: classes.collect(),
        });
    }
    Some(keys)
}

/// The annotation of a slot's attribute as the class declaring it writes it.
struct Annotation {
    class: String,
    file: usize,
    span: Span,
    text: String,
    /// The item type's offsets in `text`: `Any` of `list[Any]`, the value type of a dict.
    item: (usize, usize),
    /// Written in the class body, where the class statement evaluates it when it runs (unless
    /// annotations are deferred); one on an attribute in a method is never evaluated.
    in_class_body: bool,
}

/// The annotation of `slot`'s attribute in the first class of the holder's MRO that annotates
/// it, in the class body (`attr: list[Any]`) or in one of its methods (`self.attr: list[Any] =
/// []`), when it gives the part's items `Any` or `object`.
fn declared_annotation(
    decls: &ProjectDecls,
    files: &[ParsedFile],
    slot: &SlotRef,
) -> Option<Annotation> {
    let annotated = |class: &String| {
        let (module, name) = class.rsplit_once('.')?;
        let file = files.iter().position(|f| f.module_name == module)?;
        let parsed = heki_ast::parse_module(&files[file].source).ok()?;
        let body = parsed.suite().iter().find_map(|s| match s {
            Stmt::ClassDef(c) if c.name.as_str() == name => Some(&c.body),
            _ => None,
        })?;
        let (annotation, in_class_body) = body.iter().find_map(|s| match s {
            Stmt::AnnAssign(a) if is_name(&a.target, &slot.attr) => Some((&*a.annotation, true)),
            Stmt::FunctionDef(f) => {
                let this = instance_parameter(f)?;
                f.body.iter().find_map(|s| match s {
                    Stmt::AnnAssign(a) if is_attr_of(&a.target, this, &slot.attr) => {
                        Some((&*a.annotation, false))
                    }
                    _ => None,
                })
            }
            _ => None,
        })?;
        Some((
            class.clone(),
            file,
            in_class_body,
            any_item(&files[file].source, annotation, &slot.part),
        ))
    };
    let (class, file, in_class_body, found) =
        decls.mro_of(&slot.holder).iter().find_map(annotated)?;
    let (span, text, item) = found?;
    Some(Annotation {
        class,
        file,
        span,
        text,
        item,
        in_class_body,
    })
}

/// The parameter a method's instance is bound to: its first, unless a `staticmethod` or
/// `classmethod` decorator binds something else there.
fn instance_parameter(f: &ast::StmtFunctionDef) -> Option<&str> {
    let not_instance = |d: &ast::Decorator| matches!(&d.expression, Expr::Name(n) if matches!(n.id.as_str(), "staticmethod" | "classmethod"));
    if f.decorator_list.iter().any(not_instance) {
        return None;
    }
    let p = &f.parameters;
    let first = p.posonlyargs.iter().chain(&p.args).next()?;
    Some(first.parameter.name.as_str())
}

/// The span and text of `annotation`, and the offsets in the text of the item type `part`
/// reads, when that type is `Any` or `object`.
fn any_item(
    source: &str,
    annotation: &Expr,
    part: &SlotPart,
) -> Option<(Span, String, (usize, usize))> {
    let Expr::Subscript(sub) = annotation else {
        return None;
    };
    // The items of `list[Any]`, the values of `dict[str, Any]`; `tuple[Any, ...]` names no one
    // item type.
    let item = match (part, &*sub.slice) {
        (SlotPart::Items, item) if !matches!(item, Expr::Tuple(_)) => item,
        (SlotPart::Values | SlotPart::Key(_), Expr::Tuple(t)) if t.elts.len() == 2 => &t.elts[1],
        _ => return None,
    };
    if !is_any(item) {
        return None;
    }
    let span = range(annotation.range());
    let text = source
        .get(span.start as usize..span.end as usize)?
        .to_owned();
    let item = range(item.range());
    let at = |o: u32| (o - span.start) as usize;
    Some((span, text, (at(item.start), at(item.end))))
}

fn range(r: heki_ast::TextRange) -> Span {
    Span {
        start: r.start().into(),
        end: r.end().into(),
    }
}

fn is_name(e: &Expr, name: &str) -> bool {
    matches!(e, Expr::Name(n) if n.id.as_str() == name)
}

fn is_attr_of(e: &Expr, name: &str, attr: &str) -> bool {
    matches!(e, Expr::Attribute(a) if a.attr.as_str() == attr && is_name(&a.value, name))
}

/// `Any`, `typing.Any`, or `object`.
fn is_any(e: &Expr) -> bool {
    match e {
        Expr::Name(n) => matches!(n.id.as_str(), "Any" | "object"),
        Expr::Attribute(a) => a.attr.as_str() == "Any",
        _ => false,
    }
}

/// The name `file`'s module binds `class` to: a builtin's name, a class the module defines, or
/// one a `from` import at the top of the module binds, and whether a statement of the module above
/// `at` binds it (a builtin's always). `None` when the annotation would need an import, which may
/// not run where the module is imported (a cycle): no offer then.
fn local_name(file: &ParsedFile, class: &str, at: u32) -> Option<(String, bool)> {
    if let Some(builtin) = class.strip_prefix("builtins.") {
        return Some((builtin.to_owned(), true));
    }
    let (module, name) = class.rsplit_once('.')?;
    let parsed = heki_ast::parse_module(&file.source).ok()?;
    let above = |s: &Stmt| range(s.range()).end <= at;
    if module == file.module_name {
        // A class defined only below `at`, or not at the top of the module, is not bound there.
        let defined_above = parsed
            .suite()
            .iter()
            .any(|s| matches!(s, Stmt::ClassDef(c) if c.name.as_str() == name) && above(s));
        return Some((name.to_owned(), defined_above));
    }
    let bound = |s: &Stmt| {
        let Stmt::ImportFrom(i) = s else {
            return None;
        };
        (i.level == 0 && i.module.as_ref()?.as_str() == module).then_some(())?;
        let alias = i.names.iter().find(|a| a.name.as_str() == name)?;
        let local = alias.asname.as_ref().unwrap_or(&alias.name).as_str();
        Some((local.to_owned(), above(s)))
    };
    parsed.suite().iter().find_map(bound)
}

/// The annotation trial of the offers: `project` analyzed with every candidate's edit applied;
/// an offer stays when fewer calls of its group's function read an `Any` item of its slot. The
/// project comes back with its files as they were.
pub(super) fn trial(
    mut project: Project,
    selection: RuleSelection,
    unresolved: &mut [UnresolvedCalls],
    candidates: Vec<Candidate>,
) -> Result<Project, RecommendError> {
    if candidates.is_empty() {
        return Ok(project);
    }
    let mut by_file: BTreeMap<usize, Vec<(Span, String)>> = BTreeMap::new();
    for c in &candidates {
        by_file
            .entry(c.file)
            .or_default()
            .push((c.span, c.text.clone()));
    }
    // The edit puts names joined by `|` in place of a name, so the file parses as it did; one
    // that did not would stay as it is, and its offers would change nothing (withheld).
    let edited: Vec<(usize, ParsedFile)> = (by_file.into_iter())
        .filter_map(|(at, edits)| {
            let original = &project.files[at];
            let (text, _) = OffsetMap::apply(&original.source, &edits);
            let env = &project.env;
            let (layout, tests) = (&env.layout, &env.cfg.test_files);
            let parsed = parse_source(&original.path, &env.root, text, layout, env.runtime, tests);
            Some((at, parsed.ok()?))
        })
        .collect();
    let originals: Vec<(usize, ParsedFile)> = (edited.into_iter())
        .map(|(at, parsed)| (at, std::mem::replace(&mut project.files[at], parsed)))
        .collect();
    let declarations = project.declarations();
    let indexed =
        Indexed::build_declared(project, selection, None, Facts::Recommend, &declarations)?;
    let mut after: BTreeMap<(String, &SlotRef), usize> = BTreeMap::new();
    let spots = BlindSpots::of(&indexed.index);
    for u in &spots.unresolved {
        if let Some(slot) = u.reason.slot() {
            *after.entry((u.function.fqn(), slot)).or_default() += u.counts.calls;
        }
    }
    let mut kept = vec![false; unresolved.len()];
    for c in &candidates {
        let now = after.get(&(c.function.clone(), &c.slot)).copied();
        kept[c.group] = now.unwrap_or_default() < c.calls;
    }
    drop(spots);
    let Indexed {
        mut project, index, ..
    } = indexed;
    drop(index);
    for (at, file) in originals {
        project.files[at] = file;
    }
    for (u, kept) in unresolved.iter_mut().zip(kept) {
        if let Some(slot) = u.slot.as_mut().filter(|s| s.offer.is_some() && !kept) {
            slot.offer = None;
            slot.stores.clear();
        }
    }
    Ok(project)
}

/// The text line of a listed slot with an offer or a `TypedDict` candidate.
pub(super) fn line(slot: &AnySlot, lines: &mut Vec<String>) {
    // Each path once, before its first line, and the later lines of the same path alone.
    let at = |stores: &[SlotStoreAt]| {
        let mut sites: Vec<(&str, u32)> = stores.iter().map(|s| (&*s.path, s.line)).collect();
        sites.sort_unstable();
        sites.dedup();
        let shown: Vec<String> = (sites.iter().enumerate())
            .map(
                |(i, (path, line))| match i.checked_sub(1).map(|j| sites[j].0) {
                    Some(before) if before == *path => format!(":{line}"),
                    _ => format!("{path}:{line}"),
                },
            )
            .collect();
        shown.join(", ")
    };
    let class = slot.annotated_in.as_deref().unwrap_or(&slot.holder);
    let attr = format!("{}.{}", short(class), slot.attribute);
    if let Some(offer) = &slot.offer {
        lines.push(format!(
            "annotate `{attr}` as `{offer}` (stored at {})",
            at(&slot.stores)
        ));
    }
    if let Some(keys) = &slot.typed_dict {
        let keys: Vec<String> = (keys.iter())
            .map(|k| {
                let classes: Vec<&str> = k.classes.iter().map(|c| short(c)).collect();
                format!("{:?}: {}", k.key, classes.join(" | "))
            })
            .collect();
        lines.push(format!(
            "`{attr}` could be a `TypedDict` ({}; stored at {})",
            keys.join(", "),
            at(&slot.stores)
        ));
    }
}

/// A class's name without its module.
pub(super) fn short(fqn: &str) -> &str {
    fqn.rsplit('.').next().unwrap_or(fqn)
}
