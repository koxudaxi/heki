//! The attributes libraries give the classes a project derives from theirs: what a library base
//! keeps on each subclass, and what a class body declares by calling a library.

use crate::{ArgSlot, EffectiveEcosystemKb};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// What reading an attribute on a class object deriving from a library base gives
/// (`[[class_attributes]]`): the base keeps, for each of its subclasses, instances of the
/// library class `type` as class attributes. Reading `attribute` on a subclass gives an instance
/// of `type` when no class along its MRO binds the name, nor binds another name in its body to
/// an instance of `type` or of a subclass of it (the base then makes none); a name a subclass's
/// body binds to an instance of a project subclass of `type` gives, read on the class, an
/// instance of that class (Django's `ModelBase` adds a `Manager` as `objects` to a model that
/// declares no manager, and its `ManagerDescriptor` gives a copy of the manager a model
/// declares). An instance of the subclass has no such attribute, so a read on one is not typed.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClassAttribute {
    /// The library base, as an import names it (`django.db.models.Model`).
    pub base: String,
    pub attribute: String,
    #[serde(rename = "type")]
    pub class: String,
    /// The versions whose source the row was checked against.
    pub versions: String,
}

/// An attribute a class body binds to what a library call returns, whose read on an instance
/// gives the related objects of another class (`[[relations]]`): `author =
/// relationship("Author")`, `author = models.ForeignKey(Author)`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct Relation {
    /// The callables, as imports name them.
    pub symbols: Vec<String>,
    /// An object may give the callables and the base of the classes together (`db.relationship`
    /// in a subclass of `db.Model`): the attribute of it that is the base.
    #[serde(default)]
    pub base: Option<String>,
    /// The library base of the classes that have relations: any other keeps the call's result.
    #[serde(default)]
    pub owner: Option<String>,
    /// The argument naming the related class: the class, or a string with its name.
    #[serde(default)]
    pub target: ArgSlot,
    /// The annotation of the attribute types the read, inside one of these when it names one
    /// (`Mapped[list["Book"]]`), and wins over the argument. Empty: no annotation is read.
    #[serde(default)]
    pub wrappers: Vec<String>,
    /// How many objects a read gives. Without the key the foreign keys decide
    /// ([`Self::key`]): the class holding the key to the other reads one.
    #[serde(default)]
    pub gives: Option<Side>,
    /// The class of the collection a read of many gives.
    pub many: String,
    /// The keyword that says the read gives one object when it is `False` (`uselist`).
    #[serde(default)]
    pub one_unless: Option<String>,
    /// The keyword only a relation of many to many takes (`secondary`).
    #[serde(default)]
    pub many_with: Option<String>,
    /// The keywords that make the collection of another class, with the strings that do (any
    /// value without one): a read of many is then not typed.
    #[serde(default)]
    pub other_collections: BTreeMap<String, Vec<String>>,
    /// The name of the callable that makes a column a foreign key, whose first argument is the
    /// column it points to (`"author.id"`).
    #[serde(default)]
    pub key: Option<String>,
    /// The class attribute holding the name of the class's table.
    #[serde(default)]
    pub table: Option<String>,
    #[serde(default)]
    pub reverse: Option<Reverse>,
    /// The versions whose source the row was checked against.
    pub versions: String,
}

/// How many objects reading a relation gives.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Side {
    One,
    Many,
}

/// The attribute a [`Relation`] adds to the related class, which leads back.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reverse {
    /// The keyword naming it (`related_name`), a string or a call passing it first.
    pub param: String,
    /// Its name without the keyword, where `{class}` is the name of the declaring class in
    /// lower case (`{class}_set`); without the key there is none.
    #[serde(default)]
    pub default: Option<String>,
    /// How many objects it gives; without the key one where the relation gives many, and many
    /// otherwise.
    #[serde(default)]
    pub gives: Option<Side>,
}

impl EffectiveEcosystemKb {
    /// The rows of `[[class_attributes]]` for the library base `base` ([`ClassAttribute`]).
    pub fn class_attributes_of(&self, base: &str) -> impl Iterator<Item = &ClassAttribute> {
        (self.class_attributes.iter()).filter(move |row| row.base == base)
    }

    /// The row of `[[relations]]` for a call of `symbol` ([`Relation`]), with the class the one
    /// declaring the attribute derives from ([`Relation::owner`], or [`Relation::base`] where
    /// `symbol` is only read off an object).
    pub fn relation(&self, symbol: &str) -> Option<(&Relation, Option<String>)> {
        let named = |row: &&Relation| row.symbols.iter().any(|s| s == symbol);
        if let Some(row) = self.relations.iter().find(named) {
            return Some((row, row.owner.clone()));
        }
        let (object, name) = symbol.rsplit_once('.')?;
        let of = |s: &String| s.rsplit('.').next() == Some(name);
        self.relations.iter().find_map(|row| {
            let base = row.base.as_ref().filter(|_| row.symbols.iter().any(of))?;
            Some((row, Some(format!("{object}.{base}"))))
        })
    }
}
