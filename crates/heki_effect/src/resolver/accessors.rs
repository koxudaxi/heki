//! Which function an assignment or a deletion of a property runs, as the class body installs it.
//! What the function writes is in its summary ([`crate::TypedFieldWriteSite::accessor`]).

use super::{Asker, DeclKeys, KeyKind, ProjectDecls, decorator_parts};
use crate::{FileSummary, FuncKey};
use heki_ir::{FunctionKind, IrFunction};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// What an assignment (`obj.x = v`) or a deletion (`del obj.x`) of a property runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Accessor {
    Setter,
    Deleter,
}

/// The accessor the definition `f` is by its decorators (`@x.setter`).
pub(crate) fn defined_as(f: &IrFunction) -> Option<Accessor> {
    f.decorators.iter().find_map(|d| added_by(d)?.1)
}

/// The property a decorator adds an accessor to, and which one (`None`: the getter).
pub(super) fn added_by(decorator: &str) -> Option<(&str, Option<Accessor>)> {
    let (property, added) = decorator_parts(decorator).0.rsplit_once('.')?;
    match added {
        "getter" => Some((property, None)),
        "setter" => Some((property, Some(Accessor::Setter))),
        "deleter" => Some((property, Some(Accessor::Deleter))),
        _ => None,
    }
}

/// Where a property has its setter or its deleter from: nowhere, also when a call of it runs
/// none of its body (an `async def`, a generator), the class body, or the property of a base
/// class (`@Account.balance.setter` keeps that one's deleter).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Installed {
    #[default]
    Nowhere,
    Body,
    Base,
}

/// Add to `found`, the setter and the deleter of each property, what the method `f` makes of its
/// name. Whether it is an accessor of a property.
pub(super) fn define(found: &mut BTreeMap<String, [Installed; 2]>, f: &IrFunction) -> bool {
    let Some((property, added)) = f.decorators.iter().find_map(|d| added_by(d)) else {
        found.remove(&f.qualname);
        return false;
    };
    let installed = found.entry(f.qualname.clone()).or_default();
    if property.contains('.') {
        *installed = [Installed::Base; 2];
    }
    if let Some(accessor) = added {
        installed[accessor as usize] = match f.kind {
            FunctionKind::Sync => Installed::Body,
            _ => Installed::Nowhere,
        };
    }
    true
}

/// The keys of the properties whose setter or deleter writes otherwise in one summary of a file
/// than in the other, as [`ProjectDecls::accessor`] reads them.
pub fn changed_accessors(files: [Option<&FileSummary>; 2]) -> DeclKeys {
    let [before, after] = files.map(|file| {
        let functions = file.into_iter().flat_map(|file| &file.functions);
        let writes = functions.flat_map(|(f, s)| {
            let own = s.typed_field_write_sites.own.iter();
            let own = own.filter(|w| w.accessor.is_some() && w.obj_params & 1 != 0);
            own.map(move |w| (f, w.accessor, &w.attr, w.kind, &w.key, w.key_from))
        });
        BTreeSet::from_iter(writes)
    });
    let changed = before.symmetric_difference(&after);
    let keys = changed.map(|(f, ..)| DeclKeys::hash_of(KeyKind::PropertyName, &f.fqn()));
    DeclKeys::from_hashes(keys.collect())
}

impl ProjectDecls {
    /// The property whose setter an assignment of `attr` on an instance of `class` runs in the
    /// code `asker` names, or whose deleter a deletion runs: Python takes it from the first class
    /// along the MRO that binds the name, whatever the instance stores under it. `None` for an
    /// attribute that is no property with that accessor, and where heki cannot tell.
    pub fn accessor(
        &self,
        (class, attr): (&str, &str),
        accessor: Accessor,
        asker: Asker,
    ) -> Option<FuncKey> {
        for c in self.mro(class).iter() {
            if self.class_object_bound(c, attr, asker) {
                return None;
            }
            if !self.may_bind(c, |d| d.body_binds(attr)) {
                continue;
            }
            let property = self.own_binding(c, attr).method()?;
            self.read(|k| k.note(KeyKind::PropertyName, &property.fqn()));
            let sparse = self.module(&property.module)?.sparse.as_deref()?;
            match sparse.accessors.get(&property.qualname)?[accessor as usize] {
                Installed::Nowhere => return None,
                Installed::Body => return Some(property),
                Installed::Base => {}
            }
        }
        None
    }
}
