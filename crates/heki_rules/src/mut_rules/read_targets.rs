//! The targets of the `read-owners` contracts by class (`MUT203`).

use super::{
    ContractClasses, ContractTarget, ReadOwnerRule, TABLE_TEXT, implemented_within, matched_name,
    member_text, parse_targets, split_item,
};
use crate::{CheckContext, RuleConfigError};
use heki_effect::{Asker, EntriesRead, ProjectDecls, TypedFieldReadSite};
use heki_env::AttributeEntry;
use rustc_hash::FxHashMap;
use std::collections::BTreeSet;

/// The targets of every `read-owners` contract, `(contract, target)`, by the classes of their
/// families: a typed read looks up the targets of its class instead of trying each.
pub(super) struct ReadTargets {
    by_class: FxHashMap<String, Vec<(usize, usize)>>,
    count: usize,
}

impl ReadTargets {
    pub(super) fn new(rules: &[ReadOwnerRule<'_>]) -> Self {
        let mut by_class: FxHashMap<String, Vec<(usize, usize)>> = FxHashMap::default();
        let mut count = 0;
        for (c, rule) in rules.iter().enumerate() {
            for (k, target) in rule.targets.iter().enumerate() {
                for class in &target.classes {
                    by_class.entry(class.clone()).or_default().push((c, k));
                }
            }
            count += rule.targets.len();
        }
        Self { by_class, count }
    }

    /// The targets `read` is reported under, ascending: those it reads, and of the targets of
    /// one contract, when it looks up keys, those naming an entry before those naming the
    /// attribute, else the other way round (as a write of an entry is its entry target's).
    pub(super) fn read_by(
        &self,
        rules: &[ReadOwnerRule<'_>],
        decls: &ProjectDecls,
        asker: Asker,
        read: &TypedFieldReadSite,
    ) -> Vec<(usize, usize)> {
        let mut hits = self.reads(rules, decls, asker, read);
        let of_entry = |&(c, k): &(usize, usize)| rules[c].targets[k].key().is_some();
        if hits.iter().any(of_entry) {
            let first: Vec<usize> = (hits.iter())
                .filter(|hit| of_entry(hit) != read.entries.is_any())
                .map(|hit| hit.0)
                .collect();
            hits.retain(|hit| of_entry(hit) != read.entries.is_any() || !first.contains(&hit.0));
        }
        hits
    }

    /// The targets `read` reads ([`ContractTarget::matches_read`]), ascending.
    fn reads(
        &self,
        rules: &[ReadOwnerRule<'_>],
        decls: &ProjectDecls,
        asker: Asker,
        read: &TypedFieldReadSite,
    ) -> Vec<(usize, usize)> {
        let (class, attr) = (read.class_qualname.as_str(), read.attr.as_str());
        let named: Vec<(usize, usize)> = (self.by_class.get(class).into_iter().flatten())
            .copied()
            .filter(|&(c, k)| rules[c].targets[k].names_read(class, attr, &read.entries))
            .collect();
        // A read through a protocol reads the targets whose families hold every class
        // implementing it, so each target is tried. The protocol test is a declarations' read
        // the language server records, made as `matches_read` makes it: only when a target is
        // not named by the class.
        let through_protocol = named.len() < self.count
            && (!read.class_object || read.implementer_class)
            && decls.protocol_declares(class, attr);
        if !through_protocol {
            return named;
        }
        let through = std::cell::OnceCell::from(true);
        (rules.iter().enumerate())
            .flat_map(|(c, rule)| (0..rule.targets.len()).map(move |k| (c, k)))
            .filter(|&(c, k)| {
                rules[c].targets[k].matches_read_through(decls, asker, read, &through)
            })
            .collect()
    }
}

impl ContractTarget {
    /// Whether the target names a read of `attr` of `class` that may read `entries`.
    pub(crate) fn names_read(&self, class: &str, attr: &str, entries: &EntriesRead) -> bool {
        self.classes.contains(class)
            && self.matches_attr(attr)
            && self.names_entry_read(class, attr, entries)
    }

    /// Whether the target, which names `attr`, names a read of it that may read `entries`: one of
    /// the entry with its key when it has one, that no `exclude` entry takes out for `class`. A
    /// read that may read any entry may read the target's, and one more than those the `exclude`
    /// entries name.
    fn names_entry_read(&self, class: &str, attr: &str, entries: &EntriesRead) -> bool {
        let named = |key: &Option<&str>| {
            self.key().is_none_or(|own| *key == Some(own)) && !self.excludes(class, attr, *key)
        };
        self.keys_read(entries).iter().any(named)
    }

    /// The keys the target tells apart ([`Self::keys_told_apart`]) that a read of `entries` may
    /// read, `None` standing for every other: all of them for a read of any entry.
    pub(super) fn keys_read(&self, entries: &EntriesRead) -> Vec<Option<&str>> {
        let told = self.keys_told_apart();
        let Some(keys) = entries.keys().filter(|keys| !keys.is_empty()) else {
            return if entries.is_any() { told } else { vec![None] };
        };
        let of_target = |key: &String| {
            told.iter()
                .copied()
                .find(|k| *k == Some(key.as_str()))
                .flatten()
        };
        let read: BTreeSet<Option<&str>> = keys.iter().map(of_target).collect();
        read.into_iter().collect()
    }

    /// [`Self::keeps`], for a read of `attr` that may read `entries`.
    pub(super) fn keeps_read(&self, class: &str, attr: &str, entries: &EntriesRead) -> bool {
        self.keeps(class, attr) && self.names_entry_read(class, attr, entries)
    }

    /// Whether a read of `attr` on an object of unknown class that may read `entries` may be one
    /// of the target: for a class of its family, when it has one.
    pub(super) fn may_read_entries(&self, attr: &str, entries: &EntriesRead) -> bool {
        let names = |class: &str| self.names_entry_read(class, attr, entries);
        match self.names_project_members() && !self.exclude.is_empty() {
            true => self.classes.iter().any(|class| names(class)),
            false => names(""),
        }
    }

    /// Whether `read` reads the target: its class and attribute, with an entry the target names
    /// ([`Self::names_entry_read`]), or, through a value typed with
    /// a project protocol declaring the attribute (an instance of it, or a class object typed
    /// `type[P]`; not the protocol class itself), the attribute of the classes implementing the
    /// protocol when all of them are of the target's class family ([`implemented_within`]) and
    /// the exclusions leave the attribute of one of them. `asker` is the code that reads.
    pub(crate) fn matches_read(
        &self,
        decls: &ProjectDecls,
        asker: Asker,
        read: &TypedFieldReadSite,
    ) -> bool {
        self.matches_read_through(decls, asker, read, &std::cell::OnceCell::new())
    }

    /// [`Self::matches_read`], keeping in `through` the answer of the protocol test, which is
    /// the same for every target the read is tried against.
    pub(crate) fn matches_read_through(
        &self,
        decls: &ProjectDecls,
        asker: Asker,
        read: &TypedFieldReadSite,
        through: &std::cell::OnceCell<bool>,
    ) -> bool {
        let (class, attr) = (read.class_qualname.as_str(), read.attr.as_str());
        // The protocol test first: it is a lookup, and the attribute pattern a glob.
        self.names_read(class, attr, &read.entries)
            || *through.get_or_init(|| {
                (!read.class_object || read.implementer_class)
                    && decls.protocol_declares(class, attr)
            }) && self.matches_attr(attr)
                && implemented_within(decls, asker, class, &self.classes)
                && (decls.protocol_implementers(class, asker)).is_some_and(|found| {
                    found
                        .iter()
                        .any(|c| self.names_entry_read(c, attr, &read.entries))
                })
    }

    /// The target, or an entry of its `exclude` at any depth, that no read target of `section`
    /// may be, or none of a contract with `guarded-by` (`guarded`), with why.
    fn refused_for_reads(&self, section: &str, guarded: bool) -> Option<(&Self, RefusedEntry)> {
        let outside = || {
            let first = self.text.split('.').next().unwrap_or_default();
            self.classes.is_empty() && heki_env::is_stdlib_module(first)
        };
        let refused = match self.key() {
            _ if self.names_items() => Some(RefusedEntry::Items),
            Some(_) if section != "read-owners" => Some(RefusedEntry::OfBoundary),
            Some(_) if guarded => Some(RefusedEntry::UnderLock),
            Some(_) if outside() => Some(RefusedEntry::OutsideProject),
            _ => None,
        };
        let own = refused.map(|refused| (self, refused));
        own.or_else(|| (self.exclude.iter()).find_map(|e| e.refused_for_reads(section, guarded)))
    }
}

/// Why a target naming items (`Class[*]`) or an entry (`Class.attr["key"]`) is no read target.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum RefusedEntry {
    /// Reading an item of an instance reads no attribute.
    Items,
    /// An effect boundary judges reads by attribute.
    OfBoundary,
    /// Heki knows the locks held where an attribute is loaded, not where a key is looked up in
    /// the value.
    UnderLock,
    /// Heki keeps no key of a read of a name outside the project.
    OutsideProject,
}

impl RefusedEntry {
    pub(crate) fn problem(self) -> &'static str {
        match self {
            Self::Items => {
                "the items of a class (`Class[*]`) are a write target only; reads are of `Class.attr` or an entry of it (`Class.attr[\"key\"]`)"
            }
            Self::OfBoundary => {
                "a container entry (`Class.attr[\"key\"]`) is a target of `read-owners` and `write-owners` only; a boundary's reads are of `Class.attr`"
            }
            Self::UnderLock => {
                "a contract with `guarded-by` judges the reads of `Class.attr`, not those of one entry (`Class.attr[\"key\"]`)"
            }
            Self::OutsideProject => {
                "the reads of an entry (`Class.attr[\"key\"]`) are judged for attributes of project classes only"
            }
        }
    }

    pub(crate) fn help(self) -> &'static str {
        match self {
            Self::Items => {
                "a read target is `Class.attr`: name an attribute of the class, or make the entry a `write-owners` target"
            }
            Self::UnderLock => {
                "drop the `[\"key\"]`, or name the entry in a contract without `guarded-by`"
            }
            Self::OfBoundary | Self::OutsideProject => {
                "drop the `[\"key\"]` to judge every read of the name"
            }
        }
    }
}

/// [`parse_targets`] for reads, which name attributes, and in a `read-owners` contract without
/// `guarded-by` (`guarded`) their entries.
pub(crate) fn parse_read_targets(
    cx: &CheckContext<'_>,
    all: &ContractClasses,
    targets: &[AttributeEntry],
    (section, guarded): (&'static str, bool),
    context: &'static str,
) -> Result<Vec<ContractTarget>, RuleConfigError> {
    let out = parse_targets(cx, all, targets, section, context)?;
    match (out.iter()).find_map(|t| t.refused_for_reads(section, guarded)) {
        Some((t, refused)) => Err(RuleConfigError::ItemTarget {
            section,
            target: t.text.clone(),
            refused,
        }),
        None => Ok(out),
    }
}

/// [`parse_read_targets`] of the `read-owners` contract `rule`.
pub(crate) fn read_owner_targets(
    cx: &CheckContext<'_>,
    all: &ContractClasses,
    rule: &heki_env::ReadOwnerRule,
) -> Result<Vec<ContractTarget>, RuleConfigError> {
    let section = ("read-owners", rule.guarded_by.is_some());
    parse_read_targets(cx, all, &rule.targets, section, "read-owners.targets")
}

/// The name outside the project a read target or read entry of a boundary names, as written. A
/// selector table names members of project classes only ([`TABLE_TEXT`]), and so does an entry: heki
/// keeps no key of a read of a name outside the project.
pub(crate) fn read_name(target: &AttributeEntry) -> &str {
    let whole = target.pattern().filter(|text| split_item(text).is_none());
    whole.unwrap_or(TABLE_TEXT)
}

/// The name a report of the read `read` of the target `t` gives the target ([`matched_name`]).
pub(super) fn read_member(t: &ContractTarget, read: &TypedFieldReadSite) -> String {
    matched_name(&t.text, || {
        member_text(&read.class_qualname, &read.attr, t.key())
    })
}
