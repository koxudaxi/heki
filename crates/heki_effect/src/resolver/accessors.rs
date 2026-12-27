//! Which function an assignment or a deletion of a property runs, as the class body installs it.
//! What the function writes is in its summary ([`crate::TypedFieldWriteSite::accessor`]).

use super::{
    Asker, CHA_CANDIDATE_LIMIT, Callee, DeclKeys, Excluded, KeyKind, LookupOn, ProjectDecls,
    TypeCtx, Val, decorator_parts, member_fqn,
};
use crate::{EntryKey, FileSummary, FuncKey, WriteKind};
use heki_ir::small::SmallMap;
use heki_ir::{FunctionKind, IrFunction};
use heki_kb::EffectiveEcosystemKb;
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::collections::BTreeSet;
use std::sync::Arc;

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

/// The functions an access may run ([`TypeCtx::run_by`]).
pub(crate) type Runs = Arc<[FuncKey]>;

/// An access the code `asker` names makes of an instance of a class or, but where it is one of
/// that class `exact`, of a subclass; `past` the class itself, as `super()` does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) struct AccessOn {
    access: AttrAccess,
    past: bool,
    exact: bool,
    asker: Asker,
}

/// What code does with an attribute of an object.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum AttrAccess {
    Read,
    Store,
    Delete,
    /// `object.__setattr__(obj, name, value)`, which runs no `__setattr__` of the object's class.
    PlainStore,
    /// `object.__delattr__(obj, name)`.
    PlainDelete,
}

impl AttrAccess {
    /// The methods of the object's class that run for any name, and the one of an object its
    /// class binds to the name.
    fn methods(self) -> (&'static [&'static str], &'static str) {
        match self {
            Self::Read => (&["__getattribute__", "__getattr__"], "__get__"),
            Self::Store => (&["__setattr__"], "__set__"),
            Self::Delete => (&["__delattr__"], "__delete__"),
            Self::PlainStore => (&[], "__set__"),
            Self::PlainDelete => (&[], "__delete__"),
        }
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
pub(super) fn define(found: &mut SmallMap<String, [Installed; 2]>, f: &IrFunction) -> bool {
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

/// What the setters and deleters of a file's properties write, as [`ProjectDecls::accessor`] reads
/// them.
#[derive(Debug, PartialEq, Eq)]
pub struct AccessorWrites(BTreeSet<AccessorWrite>);

/// The property, its setter or deleter, and the attribute, the kind and the key of a write.
type AccessorWrite = (
    FuncKey,
    Option<Accessor>,
    String,
    WriteKind,
    Option<String>,
    EntryKey,
);

impl AccessorWrites {
    pub fn of(file: Option<&FileSummary>) -> Self {
        let functions = file.into_iter().flat_map(|file| &file.functions);
        let writes = functions.flat_map(|(f, s)| {
            let own = s.typed_field_write_sites.own.iter();
            let own = own.filter(|w| w.accessor.is_some() && w.obj_params & 1 != 0);
            own.map(move |w| {
                let (attr, key) = (w.attr.clone(), w.key.clone());
                (f.clone(), w.accessor, attr, w.kind, key, w.key_from)
            })
        });
        Self(writes.collect())
    }

    /// The keys of the properties whose setter or deleter writes otherwise in `after`.
    pub fn changes(&self, after: &Self) -> DeclKeys {
        let changed = self.0.symmetric_difference(&after.0);
        let keys = changed.map(|(f, ..)| DeclKeys::hash_of(KeyKind::PropertyName, &f.fqn()));
        DeclKeys::from_hashes(keys.collect())
    }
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

    /// The code besides the getters of [`Self::property_targets`] that an access of `attr` on an
    /// instance of `class` may run ([`TypeCtx::run_by`]), kept: every access asks, and the
    /// answer walks the subclasses of the class.
    fn access_runs(&self, (class, attr): (&str, &str), how: AccessOn) -> Option<Runs> {
        let class = self.canonical(class);
        if !self.is_project_class(&class) {
            return None;
        }
        let key = (class.clone(), attr.to_owned(), how);
        self.kept(&self.kept_instances.runs, key, || {
            let AccessOn {
                access,
                past,
                exact,
                asker,
            } = how;
            let overrides = (!past && !exact).then_some(asker);
            let named = |name: &str, keep: &dyn Fn(&FuncKey) -> bool| {
                self.definitions(&class, name, past, overrides, keep)
            };
            let (hooks, method) = access.methods();
            let mut run = named(attr, &|k| self.shares_summary(k, access));
            for hook in hooks {
                // It runs for a name nothing binds.
                if *hook != "__getattr__" || self.attr_read(&class, attr).binders.is_empty() {
                    run.extend(named(hook, &|_| true));
                }
            }
            // What the first class along the MRO that binds the name makes of it, on each class
            // the object may be of.
            let of = overrides.map_or_else(Vec::new, |asker| self.subclasses_of(&class, asker));
            let binder = |c: &String| {
                let line = self.mro(c);
                (line.iter().skip(usize::from(past)))
                    .find(|c| self.class(c).is_some_and(|d| d.body_binds(attr)))
                    .cloned()
            };
            let binders: BTreeSet<String> =
                (of.iter().chain([&class])).filter_map(binder).collect();
            let called = |c: &String| self.class(c)?.named_attrs.get(attr)?.body_call.as_deref();
            let bound = binders.iter().filter_map(called).map(|c| self.canonical(c));
            run.extend(bound.filter_map(|c| self.mro_definition(&c, method, false)));
            // `x = property(get, set)`: heki does not know the functions.
            let made = binders.iter().any(|c| {
                (self.class(c)).is_some_and(|d| d.properties.contains(attr))
                    && self.own_method(c, attr).is_none()
            });
            if made || run.len() > CHA_CANDIDATE_LIMIT {
                return Some(Runs::default());
            }
            (!run.is_empty()).then(|| run.into())
        })
    }

    /// Whether the property `key` has a setter or a deleter, whose facts are in one summary with
    /// its getter's, and `access` of it runs one of them.
    fn shares_summary(&self, key: &FuncKey, access: AttrAccess) -> bool {
        self.read(|k| k.note(KeyKind::PropertyName, &key.fqn()));
        let sparse = (self.module(&key.module)).and_then(|m| m.sparse.as_deref());
        let installed = sparse.and_then(|s| s.accessors.get(&key.qualname));
        installed.is_some_and(|installed| match access {
            AttrAccess::Read => true,
            AttrAccess::Store | AttrAccess::PlainStore => {
                installed[Accessor::Setter as usize] != Installed::Nowhere
            }
            AttrAccess::Delete | AttrAccess::PlainDelete => {
                installed[Accessor::Deleter as usize] != Installed::Nowhere
            }
        })
    }

    /// The name the catalog lists the class of `(class, method)` by, which its row and the
    /// project's subclasses are kept by: the class itself where either name is of a project
    /// module or the configuration lists the method.
    pub(super) fn listed<'c>(&self, kb: &'c EffectiveEcosystemKb, of: (&'c str, &str)) -> &'c str {
        let (listed, written) = (kb.listed_class(of.0), of.0);
        let ours = |class: &str| self.in_project_module(class);
        let configured = || kb.declared(&member_fqn(written, of.1)).is_some();
        let renames = listed != written && !ours(written) && !ours(listed) && !configured();
        if renames { listed } else { written }
    }

    /// The library method `name` by the name [`Self::listed`] gives its class.
    pub(super) fn listed_name<'s>(&self, kb: &EffectiveEcosystemKb, name: &'s str) -> Cow<'s, str> {
        let of = name.rsplit_once('.').unwrap_or_default();
        match self.listed(kb, of) {
            listed if listed == of.0 => Cow::Borrowed(name),
            listed => Cow::Owned(member_fqn(listed, of.1)),
        }
    }
}

impl TypeCtx<'_> {
    /// [`ProjectDecls::instance_targets_complete`] of `class` by the name the catalog lists.
    pub(super) fn instance_complete(
        &self,
        (class, excluded): (&str, &Excluded),
        method: &str,
        callee: &Callee,
    ) -> bool {
        let listed = self.project.listed(self.kb, (class, method));
        let callee = match callee {
            Callee::External(_) if listed != class => &Callee::External(member_fqn(listed, method)),
            callee => callee,
        };
        let (on, kb) = ((listed, LookupOn::Instance), self.kb);
        (self.project).instance_targets_complete(on, method, excluded, callee, kb, self.asker())
    }

    /// The functions of the project that an access of `attr` on what `value` holds may run and
    /// no call follows: the accessors of a property that share one summary, the methods of a
    /// class that run for any name, and those of a descriptor. Empty where heki does not list
    /// them (`property(...)`, more than [`CHA_CANDIDATE_LIMIT`]), and `None` when it runs none.
    pub(crate) fn run_by(
        &self,
        value: Option<&Val>,
        attr: &str,
        access: AttrAccess,
    ) -> Option<Runs> {
        let value = value.map(Val::closed);
        let of = |class: &str, past: bool, exact: bool| {
            let asker = self.asker();
            let how = AccessOn {
                access,
                past,
                exact,
                asker,
            };
            (self.project).access_runs((class, attr), how)
        };
        if let Some(classes) = self.dispatch_classes(value) {
            let mut all: Vec<Runs> = classes.iter().filter_map(|c| of(c, false, false)).collect();
            return match all.len() {
                0 | 1 => all.pop(),
                _ if all.iter().any(|runs| runs.is_empty()) => Some(Runs::default()),
                _ => Some(all.concat().into()),
            };
        }
        match value? {
            Val::Inst(class, reach) => of(class, false, reach.is_exact()),
            Val::Super(class) => of(class, true, false),
            _ => None,
        }
    }
}
