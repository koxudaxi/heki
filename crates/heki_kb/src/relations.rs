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
    /// (`Mapped[list["Book"]]`), and wins over the argument.
    #[serde(default)]
    pub wrappers: Vec<String>,
    /// How many objects a read gives. Without the key the foreign keys decide
    /// ([`Self::key`]): the class holding the key to the other reads one.
    #[serde(default)]
    pub gives: Option<Side>,
    /// The class of the collection a read of many gives.
    pub many: String,
    /// The keyword that says whether the read gives many (`uselist`).
    #[serde(default)]
    pub one_unless: Option<String>,
    /// The argument only a relation of many to many takes (`secondary`).
    #[serde(default)]
    pub many_with: ArgSlot,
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
    /// The keyword that says when the related objects are loaded. Without the key, a read loads
    /// them, by a query, unless the query of the object did ([`Self::loads`]).
    #[serde(default)]
    pub loading: Option<Loading>,
    /// What loads the relations of the library with the query of the objects that have them.
    #[serde(default)]
    pub loads: Option<RelationLoads>,
    /// The versions whose source the row was checked against.
    pub versions: String,
}

/// The keyword of a [`Relation`] that says when the related objects are loaded.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct Loading {
    pub param: String,
    /// The strings that leave it to the read, as `True` and no keyword do.
    pub on_read: Vec<String>,
    /// The keyword taking the arguments of another callable as a dictionary, this one among them
    /// (`sa_relationship_kwargs={"lazy": "selectin"}`).
    #[serde(default)]
    pub within: Option<String>,
}

/// What makes a query, and what loads relations with it ([`Relation::loads`]): the callables and the methods, each
/// by its last names.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct RelationLoads {
    /// The attribute of a class, and the method taking the class, that give its rows
    /// (`Order.objects`, `session.query(Order)`).
    pub rows: Vec<String>,
    /// The classes of the queries: a class of the project deriving from one has methods of its
    /// own, which may load any relation.
    pub classes: Vec<String>,
    /// The methods of a session that run the statement they are given.
    #[serde(default)]
    pub runs: Vec<String>,
    /// The method, and the keyword, by which a query takes options.
    #[serde(default)]
    pub options: Option<String>,
    /// They make an option that loads the relations their arguments name (`selectinload`). Each
    /// is also a method of an option, which adds another.
    #[serde(default)]
    pub loaders: Vec<String>,
    /// They make an option that loads no relation (`load_only`). An option made by no name of
    /// either list may load any.
    #[serde(default)]
    pub others: Vec<String>,
    /// The methods of a query that take the names of the relations to load (`select_related`).
    #[serde(default)]
    pub by_name: Vec<String>,
    /// They load the relations they are given the names of into the objects of their first
    /// argument (`prefetch_related_objects`).
    #[serde(default)]
    pub into: Vec<String>,
    /// The methods of a query that keep as many rows as the number they are given (`limit`).
    #[serde(default)]
    pub limits: Vec<String>,
    /// The methods of a query that give no row (`none`), or something else than its rows.
    #[serde(default)]
    pub apart: Vec<String>,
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
    /// The keyword naming it (`related_name`), a string or a call passing it first, or its position.
    pub param: String,
    #[serde(default)]
    pub arg: Option<u8>,
    /// Its name without the keyword, where `{class}` is the name of the declaring class in
    /// lower case (`{class}_set`); without the key there is none.
    #[serde(default)]
    pub default: Option<String>,
    /// How many objects it gives; without the key the foreign keys decide.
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
