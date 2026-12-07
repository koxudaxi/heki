//! The classes stored into the containers attributes of project instances hold
//! ([`SlotClasses`]): what `obj.items.append(x)`, `obj.items.add(x)`, `obj.table[k] = x` and the
//! other changes in place add, by holder class, attribute and part (the items of a list, deque or
//! set, the values of a dict, or the value under one literal key). Each file lists what its own
//! changes add ([`crate::OptInTables::slot_stores`], local, IR-free, computed only with
//! [`crate::OptInFacts::slot_classes`]); [`crate::ProjectIndex::slot_classes`] joins them over
//! the family of classes whose code may store into an instance of the holder
//! ([`crate::resolver::ProjectDecls::instance_family`]), object-insensitive like every attribute
//! join of heki. An annotation that names item types (`list[Any]`) does not hide the stores here,
//! unlike the type of a read ([`crate::resolver::ProjectDecls::member_type`]), so `heki inspect`
//! and `heki recommend` can name the classes an `Any` slot holds.

use crate::resolver::{ProjectDecls, Val};
use crate::types::MAX_UNION;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// Most literal keys one slot keeps ([`SlotPart::Key`]): a store under any further key counts
/// for [`SlotPart::Values`] only.
pub const MAX_SLOT_KEYS: usize = 16;

/// What part of the container an attribute holds a store adds to.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum SlotPart {
    /// The items of a list, deque or set.
    Items,
    /// The values of a dict, under any key.
    Values,
    /// The value of a dict under one string-literal key (`obj.table["k"] = v`).
    Key(String),
}

impl SlotPart {
    /// How `heki inspect` names the part: `items`, `values`, or `["k"]`.
    pub fn text(&self) -> String {
        match self {
            SlotPart::Items => "items".to_owned(),
            SlotPart::Values => "values".to_owned(),
            SlotPart::Key(k) => format!("[{k:?}]"),
        }
    }
}

/// The builtins whose result iterates the items of their one argument, in order or not:
/// iterating `list(obj.items)` reads the items of `obj.items`.
pub(crate) const COPYING_BUILTINS: &[&str] = &[
    "builtins.list",
    "builtins.tuple",
    "builtins.sorted",
    "builtins.reversed",
];

impl SlotPart {
    /// The part a read of `container` reads: iterated (`key` `None`) or subscripted (`Some`,
    /// with the literal key if any), when it is an instance of a list, tuple, set, deque or
    /// dict. Iterating a dict reads its keys, which no store adds to a part.
    pub(crate) fn of_read(container: Option<&Val>, key: Option<Option<&str>>) -> Option<Self> {
        let classes = container.map_or(&[][..], Val::instance_classes);
        let sequence = |kind: &str| {
            matches!(
                kind,
                "builtins.list"
                    | "builtins.tuple"
                    | "builtins.set"
                    | "builtins.frozenset"
                    | "collections.deque"
            )
        };
        match (classes, key) {
            ([kind], Some(Some(k))) if kind == "builtins.dict" => Some(SlotPart::Key(k.to_owned())),
            ([kind], Some(None)) if kind == "builtins.dict" => Some(SlotPart::Values),
            ([kind], _) if sequence(kind) => Some(SlotPart::Items),
            _ => None,
        }
    }
}

/// What the stores of one file add to one part of one slot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum SlotValue {
    /// A value heki gives no class, or more classes than [`MAX_UNION`].
    Open,
    /// The classes (fqn), each with the lines of the stores adding one.
    Classes(BTreeMap<String, BTreeSet<u32>>),
}

impl SlotValue {
    /// Join `other` in, past [`MAX_UNION`] classes open.
    pub(crate) fn join(&mut self, other: &SlotValue) {
        let (SlotValue::Classes(mine), SlotValue::Classes(theirs)) = (&mut *self, other) else {
            *self = SlotValue::Open;
            return;
        };
        for (class, lines) in theirs {
            mine.entry(class.clone()).or_default().extend(lines);
        }
        if mine.len() > MAX_UNION {
            *self = SlotValue::Open;
        }
    }
}

/// What the changes of one value add to each part of its container, joined over the values
/// that alias it (a [`heki_ir::walk::Closure`] fact).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct SlotAdds(pub(crate) BTreeMap<SlotPart, SlotValue>);

impl SlotAdds {
    pub(crate) fn add(&mut self, part: SlotPart, value: SlotValue) {
        match self.0.get_mut(&part) {
            Some(joined) => joined.join(&value),
            None => {
                self.0.insert(part, value);
            }
        }
    }
}

impl heki_ir::walk::Join for SlotAdds {
    fn join(&mut self, other: &Self) -> bool {
        let before = self.clone();
        for (part, value) in &other.0 {
            self.add(part.clone(), value.clone());
        }
        *self != before
    }

    fn weight(&self) -> usize {
        self.0.len().max(1)
    }
}

/// One entry of [`crate::OptInTables::slot_stores`]: what the file's changes add to `part` of
/// the attribute `attr` of the instances of `class` (fqn, canonical).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SlotStore {
    pub class: String,
    pub attr: String,
    pub part: SlotPart,
    pub value: SlotValue,
}

/// [`crate::OptInTables::slot_stores`]'s entries, behind a pointer: a table without any costs
/// one word.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SlotStores(pub Vec<SlotStore>);

/// A class stored into a slot, with the sites of the stores.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredClass {
    pub class: String,
    /// The stores adding one: path, as the summaries name it, and line, in order.
    pub sites: Vec<(String, u32)>,
}

/// What the project stores into one part of one attribute of a class's instances.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlotClasses {
    pub attr: String,
    pub part: SlotPart,
    /// The classes stored, sorted; `None` when a store adds a value heki gives no class, or
    /// more than [`MAX_UNION`] classes.
    pub classes: Option<Vec<StoredClass>>,
}

/// The sites of the stores of each class into one part of a slot, by class (`None`: open).
type JoinedPart = Option<BTreeMap<String, Vec<(String, u32)>>>;

/// The file's entries, joined by slot, past [`MAX_SLOT_KEYS`] literal keys of one slot kept as
/// [`SlotPart::Values`] only (which every keyed store also joins).
pub(crate) fn bounded(entries: BTreeMap<(String, String, SlotPart), SlotValue>) -> Vec<SlotStore> {
    let mut keys: BTreeMap<(&str, &str), usize> = BTreeMap::new();
    let mut out = Vec::with_capacity(entries.len());
    for ((class, attr), part, value) in entries.iter().map(|((c, a, p), v)| ((c, a), p, v)) {
        if matches!(part, SlotPart::Key(_)) {
            let seen = keys.entry((class, attr)).or_default();
            *seen += 1;
            if *seen > MAX_SLOT_KEYS {
                continue;
            }
        }
        out.push(SlotStore {
            class: class.clone(),
            attr: attr.clone(),
            part: part.clone(),
            value: value.clone(),
        });
    }
    out
}

/// The slots of the instances of `class`: what every file's changes add to the attributes of
/// the classes whose code may store into one ([`ProjectDecls::instance_family`]), by attribute
/// and part.
pub(crate) fn of_class<'f>(
    decls: &ProjectDecls,
    files: impl Iterator<Item = (&'f Path, &'f [SlotStore])>,
    class: &str,
) -> Vec<SlotClasses> {
    let family: BTreeSet<String> = decls.instance_family(class).into_iter().collect();
    let mut joined: BTreeMap<(String, SlotPart), JoinedPart> = BTreeMap::new();
    for (path, stores) in files {
        let path = path.to_string_lossy();
        for s in stores.iter().filter(|s| family.contains(&s.class)) {
            let slot = joined
                .entry((s.attr.clone(), s.part.clone()))
                .or_insert_with(|| Some(BTreeMap::new()));
            match (&mut *slot, &s.value) {
                (Some(classes), SlotValue::Classes(stored)) => {
                    for (c, lines) in stored {
                        let sites = classes.entry(c.clone()).or_default();
                        sites.extend(lines.iter().map(|l| (path.clone().into_owned(), *l)));
                    }
                    if classes.len() > MAX_UNION {
                        *slot = None;
                    }
                }
                _ => *slot = None,
            }
        }
    }
    joined
        .into_iter()
        .map(|((attr, part), classes)| SlotClasses {
            attr,
            part,
            classes: classes.map(|classes| {
                (classes.into_iter())
                    .map(|(class, mut sites)| {
                        sites.sort_unstable();
                        sites.dedup();
                        StoredClass { class, sites }
                    })
                    .collect()
            }),
        })
        .collect()
}
