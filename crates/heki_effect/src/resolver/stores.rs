//! The types of module globals and instance attributes (Priority 3), from every store the
//! project's code makes to each: a name the module body (a global) binds, or an attribute a
//! method stores through `self`, to a value of known type has the join of what every store of
//! it binds ([`ModuleDecls::global_types`], [`ClassDecl::attr_stores`],
//! [`ProjectDecls::member_type`]). Where `__init__` or `__post_init__` stores an attribute,
//! every instance holds it. An attribute only other methods store (`setUp`, `connect`) types a
//! read only where the read finds nothing before them ([`ProjectDecls::found_before_stores`]).
//!
//! A module decides the types of its own globals and of its classes' attributes ([`record`]).
//! What another module stores into them through a receiver whose type the inference knows is
//! joined where the type is read ([`ModuleDecls::stores_elsewhere`], [`Elsewhere`]).

mod unnamed;

pub use unnamed::UnnamedStores;
use unnamed::{HandedArguments, NameFrom, Namespace, Objects, UnnamedReach, Walks, named_objects};

use super::init_containers::Paths;
use super::{
    ATTR_HOOKS, Asker, AttrStore, ClassBinding, ClassDecl, ClassDecorator, ClassStore,
    ConstructionFacts, ConstructionSite, HookSite, InitStep, KeyKind, MODEL_CONFIG, MemberRead,
    ModuleDecls, PYDANTIC_MODELS, ParamGlobal, ProjectDecls, RestoreStores, RestoredBy,
    StarBinding, StateKeys, StoreDependency, StoreFallbacks, StoreTarget, StoreTie,
    StoredElsewhere, StoredName, StoresElsewhere, Table, TiedName, TypeCtx, UnsetPath, aliases_of,
    is_any_callable, is_any_module, is_summarized_function, kept_in_declarations, member_fqn,
    names_in_one, of_any_class, own_class_swap, self_aliases, tables,
};
use crate::infer::{Inferred, Keeping, KeptTypes};
use crate::library_types::view::LibraryTypes;
use crate::types::{Added, Change, Container, Obj, Opening, Ty};
use crate::{ModuleInput, NameEnds};

use heki_ir::walk::{
    Answer, Budget, Closure, Def, Facts, FnShape, Join, KeySet, Metered, Sparse, Tallied, Use,
    Visit, fixpoint, reach,
};
use heki_ir::{
    BinOpKind, BlockId, BuiltinKind, CompareOpKind, FunctionId, InPlaceChanges, Inst, InstKind,
    IrFunction, LastBindings, Terminator, UnaryOpKind, VarId,
};
use heki_kb::{EffectiveEcosystemKb, FieldItems, StubLayers, keeping_delegates_in};
use rustc_hash::{FxHashMap, FxHashSet};
use std::borrow::{Borrow, Cow};
use std::cell::{OnceCell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::hash::{Hash, Hasher};
use std::rc::Rc;

/// What reading a global or an attribute gives while [`record`] decides its type.
#[derive(Clone, PartialEq)]
pub(crate) enum Read {
    /// No store has bound a value yet.
    Pending,
    /// A value of this type.
    Of(Ty),
}

/// The reads of the names [`record`] decides, which [`TypeCtx`] hands to it.
pub(crate) trait StoreReads {
    /// Reading the module's global `name`: `None` for what the declarations give.
    fn global(&self, name: &str) -> Option<Read>;
    /// Reading `attr` on an instance of the class `class` (past `class` itself with
    /// `skip_self`): `None` for what the declarations give.
    fn member(&self, class: &str, attr: &str, skip_self: bool) -> Option<Read>;
    /// Whether a read may answer something: `false` when every read gives what the declarations
    /// give and only records what was asked, so the types inferred are those of a context
    /// without these reads.
    fn answers(&self) -> bool {
        true
    }
}

/// A read of [`StoreReads`].
#[derive(Clone, PartialEq, Eq)]
enum Query {
    Global(String),
    Member(String, String, bool),
}

/// A [`Query`] by reference, which the reads of one inference are looked up by.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum QueryOf<'q> {
    Global(&'q str),
    Member(&'q str, &'q str, bool),
}

trait AsQuery {
    fn as_query(&self) -> QueryOf<'_>;
}

impl AsQuery for Query {
    fn as_query(&self) -> QueryOf<'_> {
        match self {
            Query::Global(name) => QueryOf::Global(name),
            Query::Member(class, attr, skip_self) => QueryOf::Member(class, attr, *skip_self),
        }
    }
}

impl AsQuery for QueryOf<'_> {
    fn as_query(&self) -> QueryOf<'_> {
        *self
    }
}

impl<'q> Borrow<dyn AsQuery + 'q> for Query {
    fn borrow(&self) -> &(dyn AsQuery + 'q) {
        self
    }
}

impl Hash for dyn AsQuery + '_ {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.as_query().hash(state);
    }
}

impl Hash for Query {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.as_query().hash(state);
    }
}

impl PartialEq for dyn AsQuery + '_ {
    fn eq(&self, other: &Self) -> bool {
        self.as_query() == other.as_query()
    }
}

impl Eq for dyn AsQuery + '_ {}

/// The reads one inference of a function made through [`StoreReads`], each with what it gave,
/// in the order it first made them. The inference depends on nothing else that [`record`]
/// changes: inferred again, it makes the same reads while each gives what it gave, so when
/// every one does, it infers the same types.
type Trace = Box<[(Query, Option<Read>)]>;

/// The reads one inference makes ([`Trace`]). A read made again in the same inference gives
/// what it gave the first time: the stores joined so far change only between inferences.
#[derive(Default)]
struct Recorder(RefCell<FxHashMap<Query, (usize, Option<Read>)>>);

impl Recorder {
    fn read(&self, query: QueryOf<'_>, answer: impl FnOnce() -> Option<Read>) -> Option<Read> {
        if let Some((_, known)) = self.0.borrow().get(&query as &dyn AsQuery) {
            return known.clone();
        }
        let answer = answer();
        let owned = match query {
            QueryOf::Global(name) => Query::Global(name.to_owned()),
            QueryOf::Member(class, attr, skip_self) => {
                Query::Member(class.to_owned(), attr.to_owned(), skip_self)
            }
        };
        let mut reads = self.0.borrow_mut();
        let order = reads.len();
        reads.insert(owned, (order, answer.clone()));
        answer
    }

    /// The reads made since the last call.
    fn take(&self) -> Trace {
        let mut reads: Vec<_> = self.0.take().into_iter().collect();
        reads.sort_unstable_by_key(|(_, (order, _))| *order);
        reads.into_iter().map(|(q, (_, a))| (q, a)).collect()
    }
}

/// The class names that give an instance attributes heki cannot list: lookup hooks, and slots,
/// whose names heki does not read.
const UNLISTED_NAMES: &[&str] = &["__getattr__", "__getattribute__", "__slots__"];

/// The bases outside the project that give the instances and class objects of their subclasses
/// no name but dunder ones.
const NAMELESS_BASES: &[&str] = &[
    "object",
    "builtins.object",
    "abc.ABC",
    "typing.Generic",
    "typing_extensions.Generic",
    "typing.Protocol",
    "typing_extensions.Protocol",
];

/// The `KeyKind::ClassFact` key of whether project code calls `__setstate__` itself.
pub(super) const SETSTATE_KEY: &str = "__setstate__";

/// The key of the declarations' read log ([`super::KeyKind::GrownGlobal`]) an answer of
/// [`ProjectDecls::attr_stored_untyped`], [`ProjectDecls::attr_stored_untyped_by_name`] or
/// [`ProjectDecls::stored_on_any_instance`] notes: the attribute after a dot, which no fqn starts
/// with.
fn untyped_key(attr: &str) -> String {
    format!(".{attr}")
}

/// The key an answer of [`ProjectDecls::callable_stored_untyped`] notes: the attribute after a
/// caret and a dot, which no fqn starts with.
fn untyped_callable_key(attr: &str) -> String {
    format!("^.{attr}")
}

/// The key an answer of [`ProjectDecls::callable_stored_on`] notes for a store under
/// `attr`, and one of [`ProjectDecls::value_stored_on`]
/// ([`Elsewhere::untyped_values`]).
fn untyped_value_key(attr: &str) -> String {
    format!("^?{attr}")
}

/// The same key for the stores under a name heki cannot read through such a receiver
/// ([`StoresElsewhere::untyped_unnamed`]): no attribute is named `.` after the dot.
const UNTYPED_UNNAMED_KEY: &str = "..";

/// The key an answer of [`ProjectDecls::attr_stored_past_guard`] notes: the attribute after a
/// tilde, which no fqn starts with.
fn past_guard_key(attr: &str) -> String {
    format!("~{attr}")
}

/// The same key for the stores under a name heki cannot read past the guard
/// ([`StoresElsewhere::untyped_unnamed_past_guard`]).
const PAST_GUARD_UNNAMED_KEY: &str = "~~";

/// The key an answer of [`ProjectDecls::attr_deleted_untyped`] notes: the attribute after a
/// dash, which no fqn starts with.
fn untyped_deleted_key(attr: &str) -> String {
    format!("-{attr}")
}

/// The methods that decide what an instance pickle or `copy` rebuilds holds
/// ([`ProjectDecls::held_once_built`]).
const RESTORE_HOOKS: [&str; 4] = [
    "__getstate__",
    "__setstate__",
    "__reduce__",
    "__reduce_ex__",
];

/// The key an answer of [`ProjectDecls::attr_deleted`] notes: the class after an exclamation
/// mark, which no fqn starts with.
fn deleted_attrs_key(class: &str) -> String {
    format!("!{class}")
}

/// The key an answer of [`ProjectDecls::global_stored_any_module`] notes: the name after a
/// percent sign, which no fqn starts with.
fn any_module_key(name: &str) -> String {
    format!("%{name}")
}

/// The key an answer of [`ProjectDecls::bound_on_classes`] notes for a store under the constant
/// name `name` through a receiver that may be a class object: the name after a colon, which no
/// fqn starts with.
fn on_classes_key(name: &str) -> String {
    format!(":{name}")
}

/// The same key for the stores under a name built at run time through such a receiver
/// ([`StoredName::Built`]).
const ON_CLASSES_BUILT_KEY: &str = "::";

/// The key an answer of [`ProjectDecls::hooked_class`] notes for `class`: the class after a
/// caret, which no fqn starts with.
fn hooked_class_key(class: &str) -> String {
    format!("^{class}")
}

/// The key an answer of [`ProjectDecls::state_set_on`] notes for `class`: the class after a
/// percent sign, which no fqn starts with.
fn state_set_key(class: &str) -> String {
    format!("%{class}")
}

/// The key an answer of [`ProjectDecls::bound_on_class`] notes for the stores under a name heki
/// cannot read through the class object of `class`: the class after an at sign, which no fqn
/// starts with.
fn unnamed_on_class_key(class: &str) -> String {
    format!("@{class}")
}

/// The key an answer of [`ProjectDecls::config_thawed`] notes for `class`: the class after a
/// question mark, which no fqn starts with.
fn thawed_config_key(class: &str) -> String {
    format!("?{class}")
}

/// The key an answer of [`ProjectDecls::private_bound_on_classes`] notes: it changes when a
/// store under a constant name starting with an underscore appears or goes.
const ON_CLASSES_PRIVATE_KEY: &str = ":_*";

/// Most visits of one storing function in the fixpoint of [`record`]: the first finds the
/// values of the stores reading nothing being decided, each next one a value a read gave since.
const VISITS: u32 = 4;

/// How many pairs of a name a helper stores through a parameter and a class a call hands it
/// ([`StoreTie::Handed`]) are asked one by one. Past them, as of a helper storing hundreds of
/// names on instances of hundreds of classes, the names are ones any class may take.
const HANDED_PAIRS: usize = 1 << 14;

/// The join of the types of the values the stores to one name bind.
#[derive(Debug, Clone, Default, PartialEq)]
enum Stored {
    /// No store binds a value (none does, or each binds `None`).
    #[default]
    Nothing,
    /// Every value is of this type.
    Of(Ty),
    /// A value of unknown type, or values no tracked type covers.
    Open,
}

impl Stored {
    /// Add a store binding a value of type `t` ([`Inferred::stored`]).
    fn add(&mut self, t: Option<Option<&Ty>>) {
        *self = match (std::mem::take(self), t) {
            (s, None) => s,
            (Stored::Open, _) | (_, Some(None)) => Stored::Open,
            (Stored::Nothing, Some(Some(t))) => Stored::Of(t.clone()),
            (Stored::Of(a), Some(Some(t))) => a.join(t).map_or(Stored::Open, Stored::Of),
        };
    }

    /// The type the declarations keep.
    fn type_of(&self) -> Option<Ty> {
        match self {
            Stored::Of(t) if kept_in_declarations(t) => Some(t.clone()),
            _ => None,
        }
    }

    /// What a store of another module records: `None` for an unknown type.
    fn elsewhere(self) -> Option<Option<Ty>> {
        match self {
            Stored::Nothing => None,
            Stored::Of(t) => Some(Some(t)),
            Stored::Open => Some(None),
        }
    }
}

impl Join for Stored {
    fn join(&mut self, other: &Self) -> bool {
        let before = self.clone();
        match other {
            Stored::Nothing => {}
            Stored::Of(t) => self.add(Some(Some(t))),
            Stored::Open => self.add(Some(None)),
        }
        *self != before
    }
}

/// The classes whose in-place operators (`+=`, `|=`) give the object they change or a new one of
/// its class: rebinding a name holding one to what the operator gives on its own value binds
/// nothing of another class.
const KEEP_CLASS_IN_PLACE: &[&str] = &[
    "builtins.list",
    "builtins.set",
    "builtins.dict",
    "builtins.bytearray",
    "collections.deque",
    "builtins.str",
    "builtins.bytes",
];

/// Whether `t` is a type of [`KEEP_CLASS_IN_PLACE`]: a name holding it keeps it through the
/// stores rebinding it in place.
fn keeps_in_place(t: &Ty) -> bool {
    let members = t.members();
    !members.is_empty()
        && members
            .iter()
            .all(|o| KEEP_CLASS_IN_PLACE.contains(&o.class.as_str()))
}

/// What reading a name being decided depends on: the name, whether a class (by qualname)
/// stores attributes heki cannot name, or whether the module stores globals heki cannot name.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Key {
    Name(StoreTarget),
    Class(String),
    Globals,
}

/// What a function of the first round read of the globals and attributes: their names, which
/// tell whether it reads one being decided.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Named {
    Global(String),
    Attr(String),
}

/// The joins of the stores of a module's code (of one function, or of all), by what they store
/// into.
#[derive(Debug, Clone, Default, PartialEq)]
struct Joins {
    every: BTreeMap<StoreTarget, Stored>,
    /// The stores that establish a type: the module body's of a global, `__init__`'s or
    /// `__post_init__`'s through `self` of an attribute.
    establishing: BTreeMap<StoreTarget, Stored>,
    /// The classes, by qualname, whose instances get attributes heki cannot name.
    any: BTreeSet<String>,
    /// The classes of `any` whose instances may get an attribute they did not have: a store
    /// under a name heki cannot read, not one under a key of an instance's namespace.
    adding: BTreeSet<String>,
    /// The classes whose `__setstate__` restores attributes heki cannot name from its state.
    restoring: BTreeSet<String>,
    /// A store binds a global of the module heki cannot name.
    any_global: bool,
    /// The names a store rebinds to what an in-place operator gives on their own value.
    in_place: BTreeSet<StoreTarget>,
    /// The attributes a store binds otherwise than through `self` in a method of their class,
    /// or to a value that may be `None` ([`ClassDecl::unowned_attrs`]).
    unowned: BTreeSet<StoreTarget>,
    /// What changes in place add to the objects of names the code changes through a load
    /// typed by the name alone (a global read through the module's own object): joined into
    /// their type once it is established.
    added: BTreeMap<StoreTarget, Added>,
}

impl Join for Joins {
    fn join(&mut self, other: &Self) -> bool {
        let mut grew = false;
        for (target, s) in &other.every {
            grew |= self.every.entry(target.clone()).or_default().join(s);
        }
        for (target, s) in &other.establishing {
            grew |= self.establishing.entry(target.clone()).or_default().join(s);
        }
        for class in &other.any {
            grew |= self.any.insert(class.clone());
        }
        for class in &other.adding {
            grew |= self.adding.insert(class.clone());
        }
        for class in &other.restoring {
            grew |= self.restoring.insert(class.clone());
        }
        grew |= self.any_global.join(&other.any_global);
        for target in &other.in_place {
            grew |= self.in_place.insert(target.clone());
        }
        for target in &other.unowned {
            grew |= self.unowned.insert(target.clone());
        }
        for (target, added) in &other.added {
            grew |= self.add(target.clone(), added);
        }
        grew
    }

    fn weight(&self) -> usize {
        1 + self.every.len()
            + self.establishing.len()
            + self.any.len()
            + self.adding.len()
            + self.restoring.len()
            + self.in_place.len()
            + self.unowned.len()
            + self.added.len()
    }
}

impl Joins {
    /// Join `other` in; returns the keys whose facts grew.
    fn join_keys(&mut self, other: &Self) -> Vec<Key> {
        let mut out = Vec::new();
        for (target, s) in &other.every {
            if self.every.entry(target.clone()).or_default().join(s) {
                out.push(Key::Name(target.clone()));
            }
        }
        for (target, s) in &other.establishing {
            if self.establishing.entry(target.clone()).or_default().join(s) {
                out.push(Key::Name(target.clone()));
            }
        }
        for target in &other.in_place {
            if self.in_place.insert(target.clone()) {
                out.push(Key::Name(target.clone()));
            }
        }
        for (target, added) in &other.added {
            if self.add(target.clone(), added) {
                out.push(Key::Name(target.clone()));
            }
        }
        // A class gaining either changes what reading its attributes gives: `any` leaves them
        // unknown, `restoring` holds only while the restores do.
        for class in &other.any {
            if self.any.insert(class.clone()) {
                out.push(Key::Class(class.clone()));
            }
        }
        // What reading an attribute gives does not depend on whether a store adds one, or on
        // where its stores are.
        self.adding.extend(other.adding.iter().cloned());
        self.unowned.extend(other.unowned.iter().cloned());
        for class in &other.restoring {
            if self.restoring.insert(class.clone()) {
                out.push(Key::Class(class.clone()));
            }
        }
        if other.any_global && !self.any_global {
            self.any_global = true;
            out.push(Key::Globals);
        }
        out
    }

    fn store(&mut self, target: StoreTarget, establishing: bool, value: Option<Option<&Ty>>) {
        if establishing {
            self.establishing
                .entry(target.clone())
                .or_default()
                .add(value);
        }
        self.every.entry(target).or_default().add(value);
    }

    /// Join `added` into what changes in place add to `target` ([`Self::added`]); returns
    /// whether it grew.
    fn add(&mut self, target: StoreTarget, added: &Added) -> bool {
        self.added.entry(target).or_default().join(added)
    }

    /// The type of `target` when its establishing stores bind a value of known type and heki
    /// can name every store of it: the join of every store, with what [`Self::added`] adds.
    fn established(&self, target: &StoreTarget) -> Option<Ty> {
        let named = match target {
            StoreTarget::Global(_) => !self.any_global,
            StoreTarget::Attr(class, _) => !self.any.contains(class),
        };
        let at_start = matches!(self.establishing.get(target), Some(Stored::Of(_)));
        if !(named && at_start) {
            return None;
        }
        let t = self.every.get(target)?.type_of()?;
        let t = match self.added.get(target) {
            Some(added) => t.with_added(added),
            None => t,
        };
        (!self.in_place.contains(target) || keeps_in_place(&t)).then_some(t)
    }

    /// The types these joins give the module's globals and attributes (`decls` gives the
    /// annotations, which type every store of the attributes they declare).
    fn decide(&self, decls: &ModuleDecls) -> Decided {
        let mut out = Decided {
            any: self.any.clone(),
            adding: self.adding.clone(),
            restoring: self.restoring.difference(&self.any).cloned().collect(),
            whole_state: self.restoring.clone(),
            ..Decided::default()
        };
        for target in &self.unowned {
            if let StoreTarget::Attr(class, attr) = target {
                let attrs = out.unowned.entry(class.clone()).or_default();
                attrs.insert(attr.clone());
            }
        }
        for target in &self.in_place {
            if let StoreTarget::Attr(class, attr) = target
                && !declares_items(decls, class, attr)
            {
                out.in_place
                    .entry(class.clone())
                    .or_default()
                    .insert(attr.clone());
            }
        }
        for (target, joined) in &self.every {
            let established = self.established(target);
            match target {
                StoreTarget::Global(name) => {
                    let late = joined.type_of();
                    if let Some(t) = established {
                        out.globals.insert(name.clone(), t);
                    } else if !self.any_global && (late.is_some() || *joined == Stored::Nothing) {
                        out.late_globals.insert(name.clone(), late);
                    }
                }
                StoreTarget::Attr(class, attr) => {
                    if declares_items(decls, class, attr) {
                        (out.annotated.entry(class.clone()).or_default()).insert(attr.clone());
                        continue;
                    }
                    let store = match (established, joined) {
                        (_, Stored::Nothing) => continue,
                        (Some(t), _) => AttrStore::Established(t),
                        (None, Stored::Of(t)) => AttrStore::Of(t.clone()),
                        (None, Stored::Open) => AttrStore::Open,
                    };
                    out.attrs
                        .entry(class.clone())
                        .or_default()
                        .insert(attr.clone(), store);
                }
            }
        }
        out
    }
}

/// The types of a module's globals and of its classes' attributes, as [`Joins::decide`] gives
/// them.
#[derive(Debug, Default, PartialEq)]
struct Decided {
    globals: BTreeMap<String, Ty>,
    /// [`SparseDecls::late_globals`].
    late_globals: BTreeMap<String, Option<Ty>>,
    attrs: BTreeMap<String, BTreeMap<String, AttrStore>>,
    any: BTreeSet<String>,
    adding: BTreeSet<String>,
    /// The classes whose `__setstate__` restores its state and whose instances get no other
    /// attribute heki cannot name ([`ClassDecl::restores_state`]).
    restoring: BTreeSet<String>,
    /// The classes whose `__setstate__` restores its state, whatever else their instances get
    /// ([`RestoreStores::whole_state`]).
    whole_state: BTreeSet<String>,
    in_place: BTreeMap<String, BTreeSet<String>>,
    unowned: BTreeMap<String, BTreeSet<String>>,
    annotated: BTreeMap<String, BTreeSet<String>>,
}

/// Whether the module's stores into `attr` of `class` decide nothing of the attribute's type:
/// the class is not the module's, or an annotation names more than a container class
/// (`list[Handler]`), which types every store. A bare container annotation (`list`) fixes only
/// the class: the stores give the items as they give an unannotated attribute's type.
fn declares_items(decls: &ModuleDecls, class: &str, attr: &str) -> bool {
    decls.classes.get(class).is_none_or(|c| {
        c.attr_types
            .get(attr)
            .is_some_and(|t| !t.is_bare_container())
    })
}

impl Decided {
    fn write(self, decls: &mut ModuleDecls) {
        decls.global_types.extend(self.globals);
        if !self.late_globals.is_empty() {
            decls.sparse.get_or_insert_default().late_globals = self.late_globals;
        }
        for (qualname, attrs) in self.attrs {
            // The semantic model declares every class the IR has (one AST).
            for class in decls.classes.get_mut(&qualname).into_iter() {
                class.attr_stores = attrs
                    .iter()
                    .map(|(attr, store)| (Box::from(attr.as_str()), store.clone()))
                    .collect();
            }
        }
        for qualname in self.any {
            if let Some(class) = decls.classes.get_mut(&qualname) {
                class.stores_any_attr = true;
            }
        }
        for qualname in self.adding {
            if let Some(class) = decls.classes.get_mut(&qualname) {
                class.adds_unnamed_attrs = true;
            }
        }
        for qualname in self.restoring {
            if let Some(class) = decls.classes.get_mut(&qualname) {
                class.restores_state = true;
            }
        }
        for qualname in self.whole_state {
            let class = decls.classes.get_mut(&qualname);
            if let Some(restore) = class.and_then(|c| c.restore_stores.as_mut()) {
                restore.whole_state = true;
            }
        }
        for (qualname, attrs) in self.in_place {
            if let Some(class) = decls.classes.get_mut(&qualname) {
                class.in_place_attrs = attrs.into_iter().map(Box::from).collect();
            }
        }
        for (qualname, attrs) in self.unowned {
            if let Some(class) = decls.classes.get_mut(&qualname) {
                class.unowned_attrs = attrs.into_iter().map(Box::from).collect();
            }
        }
        for (qualname, attrs) in self.annotated {
            if let Some(class) = decls.classes.get_mut(&qualname) {
                class.annotated_stores = attrs.into_iter().map(Box::from).collect();
            }
        }
    }

    /// What `fallback` gives where it differs from these types (`None`: nowhere).
    fn fallbacks(&self, fallback: &Decided) -> Option<StoreFallbacks> {
        let mut out = StoreFallbacks::default();
        for name in self.globals.keys().chain(fallback.globals.keys()) {
            let t = fallback.globals.get(name);
            if self.globals.get(name) != t {
                out.globals.insert(name.clone(), t.cloned());
            }
        }
        let classes: BTreeSet<&String> = self.attrs.keys().chain(fallback.attrs.keys()).collect();
        let none = BTreeMap::new();
        for class in classes {
            let (own, other) = (
                self.attrs.get(class).unwrap_or(&none),
                fallback.attrs.get(class).unwrap_or(&none),
            );
            for attr in own.keys().chain(other.keys()) {
                if own.get(attr) == other.get(attr) {
                    continue;
                }
                // The fallback joins every store the types found, so it has an entry wherever
                // they have one.
                let store = other.get(attr).cloned().unwrap_or(AttrStore::Open);
                out.attrs
                    .entry(class.clone())
                    .or_default()
                    .insert(attr.clone(), store);
            }
        }
        // A class these types only restore stores any attribute in the fallback when the
        // fallback has it among `any`.
        let any = fallback.any.iter().filter(|c| !self.any.contains(*c));
        let restoring = fallback
            .restoring
            .iter()
            .filter(|c| !self.any.contains(*c) && !self.restoring.contains(*c));
        out.any_attr = any.chain(restoring).cloned().collect();
        let differs = !(out.globals.is_empty() && out.attrs.is_empty() && out.any_attr.is_empty());
        differs.then_some(out)
    }
}

/// What may bind a module's globals behind the stores the IR shows.
#[derive(Clone)]
struct Unfixed<'p> {
    /// `globals()` or `exec` may bind any global at any time
    /// ([`heki_ir::ModuleConstants::dynamic`]).
    dynamic: bool,
    /// The end of each star import that runs (not one under `if TYPE_CHECKING:`), and the
    /// names its module exports when they are known ([`ModuleDecls::exports`]): a name the
    /// module body stores may hold anything after it, unless a store binds the name after it
    /// for good ([`LastBindings::overrides`]).
    star_imports: Vec<(u32, Option<&'p [String]>)>,
    /// Where the module body binds a name for good (`None`: the body stores nothing).
    last: Option<LastBindings>,
}

impl<'p> Unfixed<'p> {
    fn of(input: &ModuleInput<'_>, project: &'p ProjectDecls, fns: &[StoringFn<'_>]) -> Self {
        let star_imports: Vec<(u32, Option<&[String]>)> = input
            .semantic
            .star_imports
            .iter()
            .filter(|star| !star.in_type_checking)
            .map(|star| {
                let exports = super::star_import_module(input, star).and_then(|module| {
                    let all = format!("{module}.__all__");
                    let fixed = !project.grown_elsewhere(&all, Asker::of(input.test_module));
                    project
                        .module(&module)?
                        .exports
                        .as_deref()
                        .filter(|_| fixed)
                });
                (star.span.end, exports)
            })
            .collect();
        let last = fns
            .iter()
            .find(|s| s.f.is_module_body)
            .filter(|_| !star_imports.is_empty())
            .map(|body| LastBindings::of(&body.shape));
        Self {
            dynamic: input.ir.constants.dynamic,
            star_imports,
            last,
        }
    }

    /// Whether the global `name` that `store` in `block` of `s` stores may then be bound to
    /// anything.
    fn rebinds(&self, s: &StoringFn<'_>, block: BlockId, store: &Inst, name: &str) -> bool {
        let overridden = |end: u32| {
            self.last
                .is_some_and(|last| last.overrides(&s.shape, block, store, end))
        };
        let star_rebinds = |(end, exports): &(u32, Option<&[String]>)| {
            exports.is_none_or(|e| e.iter().any(|n| n == name)) && !overridden(*end)
        };
        self.dynamic || (s.f.is_module_body && self.star_imports.iter().any(star_rebinds))
    }
}

/// A function of the module that may store into a global or into an attribute of an instance.
struct StoringFn<'f> {
    f: &'f IrFunction,
    shape: FnShape<'f>,
    /// The loads of a global or an attribute whose object the function changes in place
    /// ([`changed_loads`]).
    changed: Box<[ChangedLoad<'f>]>,
    /// The changes in place of the function, [`Answer::Open`] when heki cannot list them all.
    changes: Answer<InPlaceChanges<'f>>,
    /// What each module-scope runtime import binds, by the name it binds, also one a later
    /// statement binds again ([`ModuleDecls::imports`] leaves those out).
    imports: Rc<FxHashMap<&'f str, Vec<String>>>,
    /// The class whose instance the function stores into as `self` (qualname), and the
    /// variables holding it ([`self_of`]).
    selfs: Option<(&'f str, FxHashSet<VarId>)>,
    /// `__init__` or `__post_init__`, whose stores through `self` every instance runs.
    at_init: bool,
    /// The state parameter of a `__setstate__` method.
    state: Option<VarId>,
}

/// A load whose object a function changes in place ([`changed_loads`]): the variable it binds
/// and what it reads.
struct ChangedLoad<'f> {
    dst: VarId,
    of: LoadOf<'f>,
    /// Whether the load reads a name that a store of the same global in the function binds on
    /// every path before it, to a value no load of the name gave (`global ROWS`, `ROWS = []`,
    /// then `ROWS.append(row)`): it gives the replacement, never what an import bound.
    replaced: bool,
    /// Whether the entry is not for what the function changes of the load's object itself, but
    /// for its handing the object to code that may change it ([`heki_ir::Change::HandedOn`]: a
    /// call, a store into another name, container or attribute, a return), for a load of a name
    /// an import binds or of an attribute. What it hands on counts for another module's global
    /// and for an attribute of any class ([`Classifier::handed_on`]).
    handed_on: bool,
    /// What the function changes or hands on is a container inside the load's object
    /// this many levels down ([`heki_ir::FnIndex::holding`]): `handed_on` is set too. 0: the
    /// object itself.
    inner: usize,
}

/// What a [`ChangedLoad`] reads.
#[derive(Clone, Copy)]
enum LoadOf<'f> {
    /// A name of the module (`HANDLERS[kind] = run`).
    Name(&'f str),
    /// Attribute `attr` of `obj` (`self.items.append(x)`): `(obj, attr)`.
    Attr(VarId, &'f str),
    /// What the `__dir__` of this object returns when code calls it: maybe the `__all__` of a
    /// module itself ([`super::ModuleDecls::dir_is_new`]).
    Dir(VarId),
    /// What an import statement in a function binds (`from pkg.rows import ROWS`), by the span
    /// of the statement's name ([`TypeCtx::import_target`]).
    Import(heki_ast::Span),
    /// An `__all__` by its name as a string: the item of a mapping, which may be the namespace of a
    /// module (`vars(module)["__all__"].append(name)`), or what a call given the name returns
    /// (`getattr(module, "__all__")`).
    Listing(AllByName<'f>),
}

/// What a [`LoadOf::Listing`] reads.
#[derive(Clone, Copy)]
struct AllByName<'f> {
    /// The mapping, or the receiver of the method called.
    of: Option<VarId>,
    /// The arguments of the call, the name among them.
    args: &'f [VarId],
}

/// What the stores of a function bind in other modules, by name.
#[derive(Default)]
struct Foreign {
    globals: BTreeMap<String, ForeignStore>,
    attrs: BTreeMap<String, BTreeMap<String, ForeignStore>>,
    unnamed: BTreeSet<String>,
    untyped: BTreeSet<String>,
    untyped_on_instances: BTreeSet<String>,
    untyped_on: BTreeMap<String, BTreeMap<String, bool>>,
    through_loads: BTreeMap<String, BTreeSet<(String, String)>>,
    unfollowed: BTreeSet<String>,
    untyped_callables: BTreeSet<String>,
    param_callables: BTreeSet<(String, u8, String)>,
    param_globals: BTreeMap<(String, u8, String), ForeignStore>,
    tied_stores: BTreeSet<(StoreTie, TiedName, bool)>,
    untyped_past_guard: BTreeSet<String>,
    untyped_unnamed: bool,
    untyped_unnamed_past_guard: bool,
    untyped_deleted: BTreeSet<String>,
    deleted_attrs: BTreeMap<String, BTreeSet<String>>,
    any_module_globals: BTreeSet<String>,
    on_classes: BTreeSet<StoredName>,
    unnamed_on_classes: BTreeSet<(String, bool)>,
    thawed_configs: BTreeSet<String>,
    handed_on: BTreeSet<String>,
    hook_sites: Vec<HookSite>,
    handed_classes: BTreeSet<(String, u8, String)>,
    handed_instances: BTreeSet<(String, u8, String)>,
    state_set_through: BTreeSet<(String, String)>,
    state_set_on: BTreeSet<String>,
    unnamed_stores: UnnamedStores,
    /// The module binds a global through its own module object that its declarations do not name
    /// ([`ModuleDecls::binds_unnamed`]).
    binds_unnamed: bool,
}

/// What the stores of a function do to one name of another module.
#[derive(Default)]
struct ForeignStore {
    /// The join of the values.
    stored: Stored,
    /// A store rebinds the name to what an in-place operator gives on its own value.
    in_place: bool,
    /// What the function's changes in place of the object the name holds add to it
    /// ([`StoringFn::changed`]).
    changed: Option<Added>,
    /// A store binds a value that may be `None`.
    none: bool,
    /// The function deletes the name ([`Classifier::deleted`]).
    deleted: bool,
    /// A store gets past the instance's `__setattr__` ([`StoredElsewhere::past_guard`]).
    past_guard: bool,
    /// A store copies the name from another instance of the class ([`StoredElsewhere::copied`]).
    copied: bool,
}

impl ForeignStore {
    fn changed_by(&mut self, added: &Added) {
        join_added(&mut self.changed, added);
    }
}

/// Join `added` into what changes in place add to a name (`None`: no change).
fn join_added(changed: &mut Option<Added>, added: &Added) {
    match changed {
        Some(before) => {
            before.join(added);
        }
        None => *changed = Some(added.clone()),
    }
}

impl Foreign {
    fn into_decl(self) -> Option<StoresElsewhere> {
        let stored = |s: ForeignStore| {
            let ty = s.stored.elsewhere();
            let binds = ty.is_some() || s.in_place || s.none || s.copied;
            (binds || s.changed.is_some() || s.deleted).then_some(StoredElsewhere {
                ty,
                in_place: s.in_place,
                changed: s.changed,
                none: s.none,
                deleted: s.deleted,
                past_guard: s.past_guard,
                copied: s.copied,
            })
        };
        let out = StoresElsewhere {
            globals: self
                .globals
                .into_iter()
                .filter_map(|(fqn, s)| Some((fqn, stored(s)?)))
                .collect(),
            attrs: self
                .attrs
                .into_iter()
                .map(|(class, attrs)| {
                    let attrs = attrs
                        .into_iter()
                        .filter_map(|(attr, s)| Some((attr, stored(s)?)));
                    (class, attrs.collect::<BTreeMap<_, _>>())
                })
                .filter(|(_, attrs)| !attrs.is_empty())
                .collect(),
            unnamed: self.unnamed,
            untyped_attrs: self.untyped,
            untyped_on_instances: self.untyped_on_instances,
            untyped_on: self.untyped_on,
            through_loads: self.through_loads,
            unfollowed: self.unfollowed,
            untyped_callables: self.untyped_callables,
            param_callables: self.param_callables,
            tied_stores: self.tied_stores,
            handed_unknown: BTreeSet::new(),
            escaped: BTreeSet::new(),
            untyped_past_guard: self.untyped_past_guard,
            untyped_unnamed: self.untyped_unnamed,
            untyped_unnamed_past_guard: self.untyped_unnamed_past_guard,
            untyped_deleted: self.untyped_deleted,
            deleted_attrs: self.deleted_attrs,
            any_module_globals: self.any_module_globals,
            on_classes: self.on_classes,
            unnamed_on_classes: self.unnamed_on_classes,
            thawed_configs: self.thawed_configs,
            handed_on: self.handed_on,
            hook_sites: self.hook_sites,
            handed_classes: self.handed_classes,
            handed_instances: self.handed_instances,
            state_set_through: self.state_set_through,
            handed_modules: BTreeSet::new(),
            param_globals: (self.param_globals.into_iter())
                .filter_map(|((function, param, name), s)| {
                    Some(ParamGlobal {
                        function,
                        param,
                        name,
                        stored: stored(s)?,
                    })
                })
                .collect(),
            handed_params: BTreeSet::new(),
            state_set_on: self.state_set_on,
            unnamed_stores: self.unnamed_stores,
        };
        let any = !(out.globals.is_empty()
            && out.attrs.is_empty()
            && out.unnamed.is_empty()
            && out.untyped_attrs.is_empty()
            && out.untyped_on.is_empty()
            && out.through_loads.is_empty()
            && out.unfollowed.is_empty()
            && !out.untyped_unnamed
            && out.untyped_deleted.is_empty()
            && out.deleted_attrs.is_empty()
            && out.any_module_globals.is_empty()
            && out.on_classes.is_empty()
            && out.unnamed_on_classes.is_empty()
            && out.thawed_configs.is_empty()
            && out.handed_on.is_empty()
            && out.hook_sites.is_empty()
            && out.tied_stores.is_empty()
            && out.handed_classes.is_empty()
            && out.handed_instances.is_empty()
            && out.state_set_through.is_empty()
            && out.param_callables.is_empty()
            && out.param_globals.is_empty()
            && out.state_set_on.is_empty()
            && out.unnamed_stores.is_empty());
        any.then_some(out)
    }
}

/// The types of the module's globals and of its classes' instance attributes, from every store
/// of the module's code ([`ModuleDecls::global_types`], [`ClassDecl::attr_stores`],
/// [`ClassDecl::stores_any_attr`]), and what its code stores into other modules
/// ([`ModuleDecls::stores_elsewhere`]).
///
/// A store stores into what its receiver holds: `self` in a method (also a copy of it, and the
/// closure cell of a function nested in the method), or a value whose type the inference knows
/// (an instance of a project class, a project module; `cls()` in a class method, a parameter
/// `obj: Helper`, `import cfg` in a function). The stores are `x = v` after `global x`,
/// `obj.x = v`, `setattr(obj, "x", v)`, `object.__setattr__(obj, "x", v)` and
/// `super().__setattr__("x", v)` (also through an alias, the name a string constant of the
/// module may give), and those through the namespace `obj.__dict__` or `vars(obj)`
/// (`ns["x"] = v`, `ns.setdefault("x", v)`); one under a name heki cannot read, one replacing
/// the namespace or the class (`obj.__dict__ = state`), and one handing the namespace on stores
/// any attribute, except in `__setstate__` from its state ([`ClassDecl::restores_state`]).
/// A global the module body binds to a value of known type, and an attribute `__init__` or
/// `__post_init__` binds to one through `self`, have the join of every store as their type; a
/// store of a value of unknown type leaves none. An annotation types every store of the name it
/// declares: an annotated global's stores hold its declaration or a narrower value, and an
/// attribute its class annotates has no entry, unless the annotation is a bare container class
/// (`list`), which fixes only the class: its stores give the items as they give an unannotated
/// attribute's type. In a module whose globals `globals()` or `exec` may change, each store of
/// an unannotated global binds a value of unknown type, and so does a store of the module body
/// before a star import, which may rebind the name.
///
/// A store reading a name being decided (`self.items = self.items[1:]`,
/// `self.active = self.client`) binds a value whose type depends on the one being decided. The
/// types are a least fixpoint ([`heki_ir::walk::fixpoint`]): every such read starts with no value,
/// then gives what the stores bound so far give, as the final declarations will (the join over
/// the class's family, [`ProjectDecls::member_type`]), and each function is visited again only
/// when a name it reads grew, up to [`VISITS`] times, and inferred again only when a read it
/// made gives something else ([`decide`]). Reads that the final declarations answer from
/// another module give what pass 1 gives: an attribute of a class whose family has a member in
/// another module, and a class of another module along the MRO. Past the visit limit or the
/// budget, or when a read assumed a value the stores never bound, the types are those of reads
/// giving what pass 1 gives (the first round). What other modules store into the module's globals or
/// into its classes' instances is not known here: where the types differ from the first round's
/// joined with them, the latter are kept ([`ModuleDecls::store_fallbacks`]), and hold once
/// another module stores into a name their stores read ([`StoreFallbacks::dependencies`]).
///
/// The stores into other modules are those through receivers as the decided types type them:
/// each visit of the fixpoint joins what its function stores into other modules
/// (`self.base.client = v`, where only the stores of `base` type it), and when the first
/// round's types hold, the functions of the fixpoint are classified once more under them. A
/// receiver is typed by this module's stores alone, not by what other modules store into it.
pub(super) fn record(
    input: &ModuleInput<'_>,
    project: &ProjectDecls,
    kb: &EffectiveEcosystemKb,
    decls: &mut ModuleDecls,
    kept: &KeptTypes,
) {
    let by_calls = decls.stores_elsewhere.take().map(|s| s.unfollowed);
    record_stores(input, project, kb, decls, kept);
    if let Some(names) = by_calls {
        let stores = decls.stores_elsewhere.get_or_insert_default();
        stores.unfollowed.extend(names);
    }
}

/// [`record`], but for the names pass 1 lists in [`StoresElsewhere::unfollowed`].
fn record_stores(
    input: &ModuleInput<'_>,
    project: &ProjectDecls,
    kb: &EffectiveEcosystemKb,
    decls: &mut ModuleDecls,
    kept: &KeptTypes,
) {
    let cx = TypeCtx::new(input, project, kb);
    record_restore_facts(input, &cx, decls);
    record_construction_facts(input, &cx, decls);
    let handed = handed_params(input, &cx);
    decls.binds_unnamed |= handed.replaces_module;
    let fns = storing_functions(input, &cx, false);
    if fns.is_empty() {
        decls.stores_elsewhere = with_handed(None, handed);
        return;
    }
    let unfixed = Unfixed::of(input, project, &fns);
    let (mut decided, fallbacks, binds_unnamed, foreign, tables) = {
        let decls: &ModuleDecls = decls;
        let first_reads = FirstReads::default();
        // The first round reads what the declarations give: its types are those the module's
        // field values read next, which it keeps for them.
        let cx0 = (TypeCtx::new(input, project, kb).reading_stores(&first_reads))
            .keeping_types(kept, Keeping::Fills);
        // The annotations, which type every store of the globals they declare.
        let body = input.ir.function(input.ir.module_fn);
        let body_alone = cx0.infers_alone(body);
        let body_types = cx0.infer_types(body);
        let body_reads = first_reads.consulted.take();
        let body_trace = first_reads.recorder.take();
        let declared = |name: &str| body_types.declared(name).cloned();
        let mut foreign = Foreign::default();
        let mut first: Vec<First> = Vec::with_capacity(fns.len());
        let mut changed: FxHashSet<&str> = FxHashSet::default();
        for s in &fns {
            let (types, alone, earlier) = if s.f.is_module_body {
                first_reads.consulted.replace(body_reads.clone());
                (Rc::clone(&body_types), body_alone, &*body_trace)
            } else {
                let alone = cx0.infers_alone(s.f);
                (cx0.infer_types(s.f), alone, &[][..])
            };
            let mut own = Joins::default();
            let classifier = Classifier::new(&cx0, decls, s, &types, &declared, &unfixed);
            let waiting = classifier.classify(&mut own, &mut foreign);
            changed.extend(classifier.changed_globals());
            let named = first_reads.consulted.take().into_iter().collect();
            let trace = first_reads.recorder.take();
            let trace = alone.then(|| earlier.iter().cloned().chain(trace).collect());
            let waiting = waiting.then_some(types);
            first.push(First {
                own,
                named,
                trace,
                waiting,
            });
        }
        // The globals bound to a container, and those of them whose object the module hands on.
        let containers: BTreeSet<String> = (first.iter().flat_map(|f| &f.own.every))
            .filter_map(|(target, stored)| match (target, stored) {
                (StoreTarget::Global(name), Stored::Of(t)) if t.holds_container() => {
                    Some(name.clone())
                }
                _ => None,
            })
            .collect();
        let mut handed_on = heki_ir::handed_on(
            &input.ir.functions,
            input.ir.module_fn,
            &input.ir.constants,
            &containers.iter().map(String::as_str).collect(),
        );
        // What a function adds through one name of an object is typed for that name alone: under
        // the others the table holds it too.
        let shared = &input.ir.constants.copied_tables;
        let changed_of_many = changed
            .iter()
            .filter(|n| shared.aliases(n).next().is_some());
        handed_on.extend(changed_of_many.map(|name| (*name).to_owned()));
        // A name only a later round types as a container was not asked about: one candidate.
        let read_as = |name: &str, t: Ty| {
            let handed_on = |part: &str| {
                let mut aliases = input.ir.constants.copied_tables.aliases(name);
                !containers.contains(name)
                    || handed_on.contains(&format!("{name}{part}"))
                    || aliases.any(|other| handed_on.contains(&format!("{other}{part}")))
            };
            t.read_from_place(declared(name).as_ref(), handed_on)
        };
        let (decided, fallbacks) = decide(
            input,
            project,
            kb,
            decls,
            &fns,
            first,
            &declared,
            &unfixed,
            &read_as,
            &mut foreign,
        );
        let later = (decided.globals.iter())
            .filter(|(name, t)| t.holds_container() && !containers.contains(*name));
        handed_on.extend(
            later.flat_map(|(name, _)| [name.clone(), format!("{name}{}", heki_ir::INNER)]),
        );
        // A module body storing nothing binds no table.
        let body = fns.iter().find(|s| s.f.is_module_body);
        // A hook caching what it serves binds only names missing from the module, never a name
        // its body binds: the tables hold for what the hook serves (`ModuleDecls::lazy_listing`).
        let constants = &input.ir.constants;
        let hook_cache_tables = (body.filter(|_| constants.dynamic && constants.getattr_rebinds))
            .map_or_else(BTreeMap::new, |body| {
                let fixed = Unfixed {
                    dynamic: false,
                    ..unfixed.clone()
                };
                let (whole, keys) = split_tables(tables(
                    decls,
                    body,
                    &body_types,
                    &fixed,
                    &changed,
                    &constants.tables,
                ));
                whole.into_iter().chain(keys).collect()
            });
        let (tables, key_tables) = split_tables(body.map_or_else(BTreeMap::new, |body| {
            tables(
                decls,
                body,
                &body_types,
                &unfixed,
                &changed,
                &constants.tables,
            )
        }));
        let declaring: BTreeMap<String, Ty> = decided
            .globals
            .keys()
            .filter_map(|name| {
                let d = declared(name)?;
                (d.without_items() != d).then(|| (name.clone(), d))
            })
            .collect();
        let tables = (tables, key_tables, declaring, hook_cache_tables, handed_on);
        let binds_unnamed = foreign.binds_unnamed;
        (
            decided,
            fallbacks,
            binds_unnamed,
            foreign.into_decl(),
            tables,
        )
    };
    // A global the configuration declares is what the catalog says of it, not the partial object
    // its module binds (`get = functools.partial(urlopen, timeout=5)` declared blocking).
    decided.globals.retain(|name, t| {
        !matches!(t, Ty::Partial(..))
            || kb
                .declared(&format!("{}.{name}", decls.module_name))
                .is_none()
    });
    decided.write(decls);
    (
        decls.tables,
        decls.key_tables,
        decls.declared_items,
        decls.hook_cache_tables,
        decls.handed_on,
    ) = tables;
    decls.store_fallbacks = fallbacks.map(Box::new);
    decls.copied_tables = input.ir.constants.copied_tables.for_tables(|name| {
        decls.table_or_keys(name).is_some()
            || decls.hook_cache_tables.contains_key(name)
            || decls.global_types.contains_key(name)
    });
    decls.binds_unnamed |= binds_unnamed;
    decls.stores_elsewhere = with_handed(foreign, handed);
}

/// The callee of a call [`handed_params`] reads: the variable holding it, or a module and the
/// name of its member.
enum HelperCallee<'f> {
    Named(VarId),
    Member(VarId, &'f str),
}

/// What the module stores elsewhere, with what its calls hand the parameters of project
/// functions ([`handed_params`]).
fn with_handed(stores: Option<StoresElsewhere>, handed: Handed) -> Option<Box<StoresElsewhere>> {
    let mut stores = stores;
    let none = handed.params.is_empty()
        && handed.unknown.is_empty()
        && handed.classes.is_empty()
        && handed.modules.is_empty()
        && handed.escaped.is_empty()
        && handed.unnamed_stores.is_empty();
    if !none {
        let stores = stores.get_or_insert_with(StoresElsewhere::default);
        stores.handed_params = handed.params;
        stores.handed_unknown = handed.unknown;
        stores.handed_classes.extend(handed.classes);
        stores.handed_modules = handed.modules;
        stores.escaped = handed.escaped;
        stores.unnamed_stores.extend(handed.unnamed_stores);
    }
    stores.map(Box::new)
}

/// The member `name` of the project module `module` names.
fn module_member(cx: &TypeCtx<'_>, module: Ty, name: &str) -> Option<Ty> {
    match module {
        Ty::Ref(m) if cx.project.module(&m).is_some() => Some(Ty::Ref(format!("{m}.{name}"))),
        _ => None,
    }
}

/// What the module's calls hand the parameters of project functions, without inferring types
/// ([`handed_params`]).
#[derive(Default)]
struct Handed {
    /// [`StoresElsewhere::handed_params`].
    params: BTreeSet<(String, u8, String, u8)>,
    /// [`StoresElsewhere::handed_unknown`].
    unknown: BTreeSet<(String, u8)>,
    /// The project classes a call hands by name to a parameter a function stores an attribute
    /// of ([`StoresElsewhere::handed_classes`]).
    classes: BTreeSet<(String, u8, String)>,
    /// [`StoresElsewhere::handed_modules`].
    modules: BTreeSet<(String, u8, String)>,
    /// [`StoresElsewhere::escaped`].
    escaped: BTreeSet<String>,
    /// [`StoresElsewhere::unnamed_stores`] as the calls and the values of the module tell it.
    unnamed_stores: UnnamedStores,
    /// The module puts another object in its place (`sys.modules[__name__] = Api()`).
    replaces_module: bool,
}

/// What the calls of the module hand the parameters of project functions, by position before
/// any unpacking or by keyword. The parameters of a function that is no method, handed on
/// unchanged ([`StoresElsewhere::handed_params`]): a class decorator gets its class first, and a
/// helper it hands the class on to gets it where the call puts it (`def quiet(cls): install(cls)`,
/// `def register(mode, cls): install(cls)`). And, to a parameter whose attribute the callee
/// stores ([`super::FunctionDecl::stores_on_params`]), a project class by its name, or anything
/// else ([`StoresElsewhere::handed_unknown`]). The callee is a name the module, or an import in
/// the function, binds to the project function, or a member of a module it names
/// (`hooks.install(cls)`, `app.hooks.install(cls)`). A function storing through its parameters
/// that is itself decorated, or read otherwise than as a callee, is noted
/// ([`StoresElsewhere::escaped`]). No types are inferred.
fn handed_params(input: &ModuleInput<'_>, cx: &TypeCtx<'_>) -> Handed {
    let project = cx.project;
    let mut out = Handed::default();
    // The function `fqn` names, canonical, when it is no method and stores through a parameter.
    let storing_fqn = |fqn: &str| {
        let fqn = project.canonical(fqn);
        (project.split_module(&fqn))
            .and_then(|(module, qualname)| module.functions.get(qualname))
            .is_some_and(|d| !d.is_method && d.stores_on_params != 0)
            .then_some(fqn)
    };
    // The module's names code outside the module body's statements may bind: a store or a
    // deletion after `global` in a function or a class body, `globals()` or `exec`, a star
    // import after the body's first store of the name, which binds the names it imports when it
    // runs, another module, or a star import after a definition
    // ([`super::ProjectDecls::holds_definition`]).
    let stored_in_scopes: FxHashSet<&str> = (input.ir.functions.iter())
        .filter(|f| !f.is_module_body)
        .flat_map(|f| f.blocks.iter().flat_map(|b| &b.insts))
        .filter_map(|i| match &i.kind {
            InstKind::StoreGlobal { name, .. }
            | InstKind::Delete {
                name, global: true, ..
            } => Some(name.as_str()),
            _ => None,
        })
        .collect();
    let stars = super::runtime_star_imports(input);
    let mut first_stores: FxHashMap<&str, u32> = FxHashMap::default();
    let body_stores = (input.ir.functions.iter())
        .filter(|f| f.is_module_body && !stars.is_empty())
        .flat_map(|f| f.blocks.iter().flat_map(|b| &b.insts))
        .filter_map(|i| match &i.kind {
            InstKind::StoreGlobal { name, .. } => Some((name.as_str(), i.span.start)),
            _ => None,
        });
    for (name, at) in body_stores {
        let first = first_stores.entry(name).or_insert(at);
        *first = (*first).min(at);
    }
    let star_bound = |name: &str| {
        first_stores.get(name).is_some_and(|&at| {
            (stars.iter()).any(|(span, source)| {
                span.start > at && project.star_import_may_bind(cx.module_name(), source, name)
            })
        })
    };
    let rebindable = |name: &str| {
        input.ir.constants.dynamic
            || stored_in_scopes.contains(name)
            || star_bound(name)
            || !project.holds_definition(&format!("{}.{name}", cx.module_name()), cx.asker())
    };
    // The names each function, or a scope nested in it, reads from an enclosing function's
    // scope, and those it binds there (`nonlocal`). A function's id is taken before its body is
    // lowered, so the scopes nested in one come after it.
    let functions = &input.ir.functions;
    let mut free_reads: Vec<FxHashSet<&str>> = vec![FxHashSet::default(); functions.len()];
    let mut free_writes: Vec<FxHashSet<&str>> = vec![FxHashSet::default(); functions.len()];
    for f in functions.iter().rev() {
        let at = f.id.0 as usize;
        let mut own_writes = FxHashSet::default();
        for inst in insts(f) {
            match &inst.kind {
                InstKind::LoadDeref { name, .. } => free_reads[at].insert(name.as_str()),
                InstKind::StoreDeref { name, .. } => own_writes.insert(name.as_str()),
                _ => continue,
            };
        }
        // A nested scope's `nonlocal` binds the function's own name where the function binds
        // it (a cell of its own, `captured_vars`), and one further out otherwise.
        let owns = |n: &str| !own_writes.contains(n) && f.captured_vars.iter().any(|c| c == n);
        let outward: Vec<&str> = (free_writes[at].iter().copied())
            .filter(|n| !owns(n))
            .chain(own_writes.iter().copied())
            .collect();
        free_writes[at].extend(own_writes.iter().copied());
        if let Some(outer) = f.enclosing {
            let reads = std::mem::take(&mut free_reads[at]);
            free_reads[outer.0 as usize].extend(reads.iter().copied());
            free_reads[at] = reads;
            free_writes[outer.0 as usize].extend(outward);
        }
    }
    // What a cell of a function's name (`captured_vars`) holds wherever a nested scope reads
    // it, filed under the function: the value of the name's one binding there, when no nested
    // scope binds it (`import app.jobs` in a function, before or after the `def` of a closure
    // calling `app.jobs.run(...)`). `None` for any other cell, whose values escape.
    let cells = RefCell::new(FxHashMap::<(heki_ir::FunctionId, &str), Option<Ty>>::default());
    // The cell of its function a scope's `def` captures for a name the scope (or one in it)
    // reads, by the scope: the function's name itself, or an inlined comprehension's iteration
    // variable of the name, which the function files under another name (`None` where the
    // captures name both).
    let captures = RefCell::new(FxHashMap::<(heki_ir::FunctionId, &str), Option<&str>>::default());
    let cell = |f: &IrFunction, name: &str| {
        let mut scope = f;
        loop {
            let id = scope.enclosing?;
            let owner = input.ir.function(id);
            let mut of_name = (owner.captured_vars.iter())
                .map(String::as_str)
                .filter(|c| *c == name || heki_ir::comprehension_target_source(c) == Some(name));
            // The cell the scope's `def` captured, else (one bound after the `def`) the
            // function's one cell of the name.
            let captured = captures.borrow().get(&(scope.id, name)).copied();
            let held = match captured {
                Some(var) => var,
                None => {
                    let Some(only) = of_name.next() else {
                        scope = owner;
                        continue;
                    };
                    of_name.next().is_none().then_some(only)
                }
            };
            return match held {
                Some(var) if var == name => cells.borrow().get(&(id, name)).cloned().flatten(),
                _ => None,
            };
        }
    };
    for f in functions {
        let plain = !f.is_module_body && !f.is_class_body && f.owner_class_qualname.is_none();
        let shape = FnShape::new(f);
        let own = project.canonical(&format!("{}.{}", cx.module_name(), super::func_qualname(f)));
        // What a variable names: a module-level name, or what an import in the function binds.
        // In the module body a name the body binds (a `def`, a class) is a variable of its own.
        // A name the module's code reads as a builtin names no project object. A member of a
        // module it names is named by its path (`hooks.install`).
        let defined = |name: &str| !cx.module.reads_builtin(name);
        let by_name = |root: VarId| {
            let name = match shape.inst(root).map(|i| (&i.kind, i.span)) {
                Some((InstKind::LoadGlobal { name, .. } | InstKind::LoadName { name, .. }, _)) => {
                    name.as_str()
                }
                Some((InstKind::Import { .. }, span)) => return cx.import_type(span),
                Some((InstKind::LoadDeref { name, .. }, _)) => return cell(f, name),
                _ if f.is_module_body => f.var_name(root)?,
                _ => return None,
            };
            defined(name).then(|| cx.global(name))
        };
        // Each attribute load is named once: a chain of loads (`a2 = a1.attr`) is walked down to
        // the first load named before.
        let paths = RefCell::new(FxHashMap::<VarId, Option<Ty>>::default());
        // In the module body a name bound to the value of another (`Backend = Stub`) holds that
        // value where the code reads it, unless code outside the body's statements may bind it
        // (`rebindable`): then it is read as the module-level name, which holds one of its
        // objects.
        // Each copy is read once: a chain of copies (`b = a`, `c = b`) is walked down to the
        // first copy read before.
        let reads = RefCell::new(FxHashMap::<VarId, VarId>::default());
        let read_as = |v: VarId| {
            let root = shape.copy_root(v);
            let mut chain = Vec::new();
            let mut cur = v;
            let mut read = root;
            while f.is_module_body
                && cur != root
                && let Some(InstKind::Copy { src, .. }) = shape.inst(cur).map(|i| &i.kind)
            {
                if let Some(&known) = reads.borrow().get(&cur) {
                    read = known;
                    break;
                }
                chain.push(cur);
                if f.var_name(cur).is_some_and(rebindable) {
                    read = cur;
                    break;
                }
                cur = *src;
            }
            reads
                .borrow_mut()
                .extend(chain.into_iter().map(|c| (c, read)));
            read
        };
        let named = |v: VarId| {
            let mut root = read_as(v);
            let mut path = Vec::new();
            let mut ty = loop {
                if let Some(ty) = paths.borrow().get(&root) {
                    break ty.clone();
                }
                match shape.inst(root).map(|i| &i.kind) {
                    Some(InstKind::AttrLoad { obj, attr, .. }) => {
                        path.push((root, attr));
                        root = shape.copy_root(*obj);
                    }
                    _ => break by_name(root),
                }
            };
            for (load, attr) in path.into_iter().rev() {
                ty = ty.and_then(|module| module_member(cx, module, attr));
                paths.borrow_mut().insert(load, ty.clone());
            }
            ty
        };
        // Whether every name on the way to `v` holds its value alone: a module-level name
        // code outside the body's statements may bind (`rebindable`) holds one of the objects
        // they bind, also at the end of a chain of copies (`from models import Stub as
        // Backend`, a `global Backend` store in a function) and as the module an attribute is
        // read on (`backend.Client`, a `global backend` import in a function).
        let alone = |v: VarId| {
            let mut at = v;
            loop {
                let root = shape.copy_root(at);
                let kind = shape.inst(root).map(|i| &i.kind);
                let name = match kind {
                    Some(InstKind::LoadGlobal { name, .. } | InstKind::LoadName { name, .. }) => {
                        Some(name.as_str())
                    }
                    _ if f.is_module_body => f.var_name(root),
                    _ => None,
                };
                if read_as(at) != root || name.is_some_and(rebindable) {
                    return false;
                }
                match kind {
                    Some(InstKind::AttrLoad { obj, .. }) => at = *obj,
                    _ => return true,
                }
            }
        };
        // A function storing through its parameters read otherwise than as the callee of a call
        // (handed to `map` or `partial`, aliased into a class body, returned by a factory) may be
        // called with anything.
        // So is a project module read otherwise than for a member (handed to a helper, kept on
        // an instance): code heki does not follow may call its functions. A closure reading it
        // from a cell of the function is read as the function is (`cell`): the capture of the
        // cell, once among the captures of the scope it makes (not also a parameter's default),
        // is no other read.
        let escaping = |v: VarId, member: bool| match named(v) {
            Some(Ty::Ref(fqn)) => storing_fqn(&fqn)
                .or_else(|| (!member && project.module(&fqn).is_some()).then_some(fqn)),
            _ => None,
        };
        let storing = |v: VarId| escaping(v, false);
        // A builtin, or a member of a library module, which names no project object.
        let library = |v: VarId| {
            let symbol = |root: VarId| match shape.inst(root).map(|i| &i.kind) {
                Some(InstKind::LoadGlobal { name, .. } | InstKind::LoadName { name, .. })
                    if !defined(name) =>
                {
                    Some(format!("builtins.{name}"))
                }
                _ => match by_name(root)? {
                    Ty::Ref(s) => Some(s),
                    _ => None,
                },
            };
            let root = shape.copy_root(v);
            match shape.inst(root).map(|i| &i.kind) {
                Some(InstKind::AttrLoad { obj, attr, .. }) => {
                    Some(format!("{}.{attr}", symbol(shape.copy_root(*obj))?))
                }
                _ => symbol(root),
            }
        };
        let symbol = |v: VarId| match named(v) {
            Some(Ty::Ref(s)) => Some(s),
            _ => library(v),
        };
        let walks = Walks::of(f);
        let objects = Objects {
            cx,
            f,
            shape: &shape,
            walks: &walks,
            symbol: &symbol,
        };
        // The project classes and modules `v` is.
        let held = |v: VarId| {
            let mut held = named(v).map_or_else(Vec::new, |t| named_objects(project, &t));
            held.extend(objects.own_class(v));
            held.extend(objects.own_module(v).then(|| cx.module_name().to_owned()));
            held
        };
        // The binding of a name to a value of its own name (a `def` or an import in the module
        // body, a join of two definitions of the name) reads nothing: another name is a copy of
        // it, which a join of values is too (`install if offline else wrap`).
        let other_name = |name: Option<&str>, v: VarId| f.var_name(v) != name;
        for inst in insts(f) {
            let mut operands = inst.kind.operands();
            let callee = match &inst.kind {
                InstKind::Call { callee_var, .. } => *callee_var,
                InstKind::SubscriptStore { obj, index, .. } => {
                    out.replaces_module |=
                        objects.is_loaded_modules(*obj) && objects.names_itself(*index);
                    None
                }
                _ => None,
            };
            for v in operands.iter().copied().filter(|v| Some(*v) != callee) {
                let stores = objects.stores_attributes(v);
                let held = held(v);
                if (stores || !held.is_empty()) && objects.hands_on(input.ir, &inst.kind, v) {
                    out.unnamed_stores.handed_on.extend(held);
                    // Called with any object.
                    if stores {
                        let any = [Namespace::Class, Namespace::Module];
                        out.unnamed_stores.untied.extend(any);
                    }
                }
            }
            let member_of = match &inst.kind {
                InstKind::Call {
                    callee_var: Some(callee),
                    ..
                } => {
                    operands.retain(|v| v != callee);
                    None
                }
                InstKind::StoreGlobal { name, value } if !other_name(Some(name), *value) => {
                    operands.clear();
                    None
                }
                InstKind::AttrLoad { obj, .. }
                | InstKind::AttrStore { obj, .. }
                | InstKind::AttrDelete { obj, .. } => Some(*obj),
                InstKind::MethodCall { recv, .. } => Some(*recv),
                InstKind::MakeClosure {
                    func_id: Some(id),
                    captured,
                    ..
                } => {
                    let reads = &free_reads[id.0 as usize];
                    for v in captured {
                        let Some(var) = f.var_name(*v) else {
                            continue;
                        };
                        let read = heki_ir::comprehension_target_source(var).unwrap_or(var);
                        if reads.contains(read) && f.captured_vars.iter().any(|c| c == var) {
                            let mut captures = captures.borrow_mut();
                            let was = captures.entry((*id, read)).or_insert(Some(var));
                            *was = was.filter(|w| *w == var);
                        }
                    }
                    operands.retain(|v| {
                        let cell = (f.var_name(*v)).is_some_and(|n| {
                            reads.contains(n) && f.captured_vars.iter().any(|c| c == n)
                        });
                        !cell || captured.iter().filter(|c| *c == v).count() != 1
                    });
                    None
                }
                _ => None,
            };
            let escaped = operands
                .into_iter()
                .filter_map(|v| escaping(v, Some(v) == member_of));
            out.escaped.extend(escaped);
        }
        let joined = (f.blocks.iter()).flat_map(|b| &b.phis).flat_map(|phi| {
            (phi.incoming.iter())
                .filter(|(_, v)| other_name(f.var_name(phi.dst), *v))
                .map(|(_, v)| *v)
        });
        for v in joined {
            out.escaped.extend(storing(v));
            out.unnamed_stores.handed_on.extend(held(v));
        }
        // The cells of the function's names: a name one instruction or a parameter binds, which
        // no nested scope binds, holds that value wherever a nested scope reads it (a join of
        // the name's values joins that one, a read of the cell reads it); the values bound to
        // another may be what a read heki cannot name gets.
        let defined: Vec<VarId> = match f.captured_vars.is_empty() {
            true => Vec::new(),
            false => (insts(f))
                .filter(|i| {
                    !matches!(
                        i.kind,
                        InstKind::LoadCell { .. } | InstKind::LoadDeref { .. }
                    )
                })
                .filter_map(|i| i.kind.dst())
                .chain(f.params.iter().map(|p| p.var))
                .collect(),
        };
        for name in &f.captured_vars {
            let name = name.as_str();
            let bound: Vec<VarId> = (defined.iter().copied())
                .filter(|v| f.var_name(*v) == Some(name))
                .collect();
            let one = !free_writes[f.id.0 as usize].contains(name)
                && heki_ir::comprehension_target_source(name).is_none();
            let cell = match bound[..] {
                [v] if one => named(v),
                _ => {
                    for v in bound {
                        out.escaped.extend(storing(v));
                        out.unnamed_stores.handed_on.extend(held(v));
                    }
                    None
                }
            };
            cells.borrow_mut().insert((f.id, name), cell);
        }
        // A decorator of the function itself gets it and may call it with anything.
        if plain && !f.decorators.is_empty() {
            out.escaped.extend(storing_fqn(&own));
        }
        for b in &f.blocks {
            let (v, returned) = match &b.terminator {
                Terminator::Return(Some(v)) => (*v, true),
                Terminator::Raise(Some(v)) => (*v, false),
                _ => continue,
            };
            out.escaped.extend(storing(v));
            if returned {
                out.unnamed_stores.handed_on.extend(held(v));
            }
        }
        for inst in insts(f) {
            // A call of a function by its name, or as a member of its module (`hooks.install`).
            let (callee, args, kwargs, star_from) = match &inst.kind {
                InstKind::Call {
                    callee_var: Some(callee),
                    args,
                    kwargs,
                    star_from,
                    ..
                } => (HelperCallee::Named(*callee), args, kwargs, star_from),
                InstKind::MethodCall {
                    recv,
                    method,
                    args,
                    kwargs,
                    star_from,
                    ..
                } => (HelperCallee::Member(*recv, method), args, kwargs, star_from),
                _ => continue,
            };
            let callee = match callee {
                HelperCallee::Named(v) => named(v),
                HelperCallee::Member(module, method) => {
                    named(module).and_then(|module| module_member(cx, module, method))
                }
            };
            let Some(Ty::Ref(callee)) = callee else {
                continue;
            };
            let callee = project.canonical(&callee);
            let Some(decl) = (project.split_module(&callee))
                .and_then(|(module, qualname)| module.functions.get(qualname))
            else {
                continue;
            };
            let arguments = super::binding::Arguments {
                positional: star_from.map_or(args.len(), |s| args.len().min(usize::from(s))),
                first: 0,
                keywords: kwargs,
                unpacked: star_from.is_some() || kwargs.iter().any(|(k, _)| k.is_none()),
            };
            let passed: Vec<VarId> = (args.iter().chain(kwargs.iter().map(|(_, v)| v)))
                .copied()
                .collect();
            // The parameter the argument at `at` binds: `at` is a position before the keywords,
            // or a keyword after them.
            let params = OnceCell::new();
            let param_at = |at: usize| {
                let params = params.get_or_init(|| {
                    let mut params: Vec<Option<u8>> = vec![None; passed.len()];
                    for k in (0..64u8).rev() {
                        let at = match arguments.bound(decl, k) {
                            super::binding::Bound::Position(p) => p,
                            super::binding::Bound::Keyword(i) => args.len() + i,
                            _ => continue,
                        };
                        params[at] = Some(k);
                    }
                    params
                });
                params[at]
            };
            // The arguments that are parameters of the function, by their place in the call.
            let own_params = (passed.iter().enumerate())
                .filter(|_| plain)
                .filter_map(|(at, v)| {
                    Some((at, super::binding::own_param(f, shape.copy_root(*v))?))
                });
            for (at, from) in own_params {
                out.params
                    .extend(param_at(at).map(|k| (callee.clone(), k, own.clone(), from)));
            }
            for (at, v) in passed.iter().enumerate() {
                let mut looked_up = objects.looked_up(*v).iter().copied().collect::<Vec<_>>();
                looked_up.extend(objects.names_any_module(*v).then_some(Namespace::Named));
                let modules = objects.modules_given(*v);
                if looked_up.is_empty() && modules.is_empty() {
                    continue;
                }
                let Some(k) = param_at(at) else { continue };
                let handed = &mut out.unnamed_stores;
                (handed.module_params).extend(modules.into_iter().map(|m| (callee.clone(), k, m)));
                (handed.looked_up_params)
                    .extend(looked_up.iter().map(|on| (callee.clone(), k, *on)));
            }
            // The project modules the call hands by a name: a name the callee stores through the
            // parameter, or through one it hands the parameter on to, binds a global of theirs.
            for (at, v) in passed.iter().enumerate() {
                if let Some(Ty::Ref(module)) = named(*v).as_ref().map(Ty::through_open)
                    && project.module(module).is_some()
                {
                    let module = project.canonical(module);
                    out.modules
                        .extend(param_at(at).map(|k| (callee.clone(), k, module)));
                }
            }
            let stored = (0..64u8).filter(|k| decl.stores_on_params & (1u64 << k) != 0);
            for k in stored {
                // A default, or what an unpacking binds, is no class by its name. Nor is a name
                // the project may bind to another object as well (`global` in a function, a
                // store from another module, a star import, a path of the module body): it is
                // one of them.
                let value = match arguments.bound(decl, k) {
                    super::binding::Bound::Position(p) => passed.get(p),
                    super::binding::Bound::Keyword(i) => passed.get(args.len() + i),
                    _ => None,
                };
                match value.filter(|v| alone(**v)).and_then(|v| symbol(*v)) {
                    Some(class)
                        if project.is_project_class(&class)
                            && project.holds_class_alone(&class, cx.asker()) =>
                    {
                        let class = project.canonical(&class);
                        out.classes.insert((callee.clone(), k, class));
                    }
                    // The catalog classes a library name may be, or the class itself: a special
                    // method stored on it binds on no other. A name heki knows no class by may
                    // hold any object (`flask.g.job`).
                    Some(name) if outside_project(project, &name) => {
                        let mut classes = cx.kb.classes_named(&name);
                        if classes.is_empty() && LibraryTypes::of(cx.kb).holds_class(&name) {
                            classes.insert(name);
                        }
                        if classes.is_empty() {
                            out.unknown.insert((callee.clone(), k));
                        }
                        (out.classes).extend(classes.into_iter().map(|c| (callee.clone(), k, c)));
                    }
                    _ => {
                        out.unknown.insert((callee.clone(), k));
                    }
                }
            }
        }
    }
    out
}

/// Most entries a table keeps ([`ModuleDecls::tables`]): an item is one of its values, as many
/// as a value may be one of.
const TABLE_ENTRIES: usize = crate::types::MAX_NAMED;

/// [`ModuleDecls::tables`] and [`ModuleDecls::key_tables`] of the tables the module body binds
/// ([`tables`]): a table one of whose values is a named object ([`holds_named`]) keeps the types
/// of its values, any other only its keys, each with an unknown value.
fn split_tables(
    all: BTreeMap<String, Table>,
) -> (BTreeMap<String, Table>, BTreeMap<String, Table>) {
    let (whole, keys): (BTreeMap<_, _>, BTreeMap<_, _>) =
        (all.into_iter()).partition(|(_, table)| table.iter().any(|(_, t)| holds_named(t)));
    let keys = (keys.into_iter())
        .map(|(name, table)| {
            let keys: Table = table.iter().map(|(key, _)| (key.clone(), None)).collect();
            (name, keys)
        })
        .collect();
    (whole, keys)
}

/// Whether a table's value of type `t` is a named object: a function, a class, a
/// `functools.partial` object, or an instance whose fields hold such objects
/// (`crate::types::Args::Fields`, `{"a": Spec(run=f)}`).
fn holds_named(t: &Option<Ty>) -> bool {
    match t {
        Some(Ty::Ref(_) | Ty::OneOf(_) | Ty::Class(_) | Ty::Partial(..)) => true,
        Some(t) => t
            .obj()
            .is_some_and(|o| matches!(o.args, crate::types::Args::Fields(_))),
        None => false,
    }
}

/// The tables of the module ([`split_tables`]): the module body's stores of a global it binds
/// once (`body`, typed by `types`), outside a loop, to a dict display with string-literal keys
/// (and `**` entries of tables of the module), or a `types.MappingProxyType` of one
/// ([`table_entries`]), when no function of the module changes the global's object in place
/// (`changed`, [`Classifier::changed_globals`], and the module body's changes of the display it
/// holds) and nothing may rebind the name (`unfixed`). A global the module fixes (`fixed`,
/// [`heki_ir::ModuleConstants::tables`]) to a display of string literals is a table of those
/// keys too ([`literal_keys`]).
fn tables(
    decls: &ModuleDecls,
    body: &StoringFn<'_>,
    types: &Inferred,
    unfixed: &Unfixed<'_>,
    changed: &FxHashSet<&str>,
    fixed: &BTreeSet<String>,
) -> BTreeMap<String, Table> {
    let mut out = BTreeMap::new();
    let mut known = Known::default();
    let stores = heki_ir::GlobalStores::of(std::slice::from_ref(body.f));
    let shape = &body.shape;
    for bb in body.f.blocks.iter().filter(|b| shape.loop_depth(b.id) == 0) {
        for inst in &bb.insts {
            let InstKind::StoreGlobal { name, value } = &inst.kind else {
                continue;
            };
            if !stores.once(name)
                || changed.contains(name.as_str())
                || !decls.unknown_globals.contains(name)
                || unfixed.rebinds(body, bb.id, inst, name)
            {
                continue;
            }
            let table = table_entries(shape, body, types, &known, *value)
                .or_else(|| fixed.contains(name).then(|| literal_keys(shape, *value))?);
            let Some(table) = table else {
                continue;
            };
            if table.len() > TABLE_ENTRIES {
                continue;
            }
            let table: Table = table.into_boxed_slice();
            known.by_name.insert(name.clone(), table.clone());
            known
                .by_display
                .insert(unwrapped(shape, types, *value), table.clone());
            out.insert(name.clone(), table);
        }
    }
    out
}

/// The entries of the mapping the value `value` is, in the module body (`body`, typed by
/// `types`), when it is a dict display with string-literal keys, which holds the entries of a
/// table of the module (`known`) it unpacks with `**`, or a table of the module, either of them
/// wrapped in `types.MappingProxyType` calls. `None` when a key is not a string literal, the
/// mapping is not one of these, or the body changes the display after it is built
/// (`HANDLERS["b"] = other`, a method it calls on it): a proxy shows such a change.
fn table_entries(
    shape: &FnShape<'_>,
    body: &StoringFn<'_>,
    types: &Inferred,
    known: &Known,
    value: VarId,
) -> Option<Vec<(Box<str>, Option<Ty>)>> {
    let display = unwrapped(shape, types, value);
    match &shape.inst(display)?.kind {
        InstKind::DictLiteral { entries, .. } => {
            // The module body holds the display in a value: an item it stores there, or a
            // method it calls on it, changes it after the store.
            let changed = (body.changes.as_ref())
                .map(|c| c.aliased_by.contains_key(&display))
                .open_means(true);
            if changed {
                return None;
            }
            let mut table: Vec<(Box<str>, Option<Ty>)> = Vec::with_capacity(entries.len());
            for entry in entries {
                let items = match entry {
                    heki_ir::DictEntry::KeyValue { key, value } => {
                        let key = shape.str_const(*key)?;
                        vec![(Box::from(key), types.ty(*value).cloned())]
                    }
                    heki_ir::DictEntry::Unpack { dict } => known_table(shape, types, known, *dict)?,
                };
                for (key, ty) in items {
                    // A later entry of the same key replaces the earlier one.
                    table.retain(|(k, _)| *k != key);
                    table.push((key, ty));
                }
            }
            Some(table)
        }
        _ => known_table(shape, types, known, display),
    }
}

/// The string literals of the tuple, list, or set display `value` is, or of the one the builtin
/// collection `value` copies, each a key with an unknown value, once: what `name in _LAZY` tests
/// the name against (`_LAZY = frozenset({"Engine", "Loader"})`). For a global its module fixes to
/// that display ([`heki_ir::ModuleConstants::tables`]). `None` when an item is no string literal.
fn literal_keys(shape: &FnShape<'_>, value: VarId) -> Option<Vec<(Box<str>, Option<Ty>)>> {
    let mut at = shape.copy_root(value);
    if let InstKind::Call { args, .. } = &shape.inst(at)?.kind
        && let [display] = args.as_slice()
    {
        at = shape.copy_root(*display);
    }
    let InstKind::AllocBuiltin {
        kind: BuiltinKind::Tuple | BuiltinKind::List | BuiltinKind::Set,
        elems,
        ..
    } = &shape.inst(at)?.kind
    else {
        return None;
    };
    if elems.len() > TABLE_ENTRIES {
        return None;
    }
    let mut keys: Vec<(Box<str>, Option<Ty>)> = Vec::with_capacity(elems.len());
    for e in elems {
        let key = shape.str_const(shape.copy_root(*e))?;
        if !keys.iter().any(|(k, _)| **k == *key) {
            keys.push((Box::from(key), None));
        }
    }
    Some(keys)
}

/// The tables the module body has stored so far ([`tables`]), by the global holding each and by the
/// display it was built from.
#[derive(Default)]
struct Known {
    by_name: BTreeMap<String, Table>,
    by_display: FxHashMap<VarId, Table>,
}

/// The entries of the table of the module `value` is, through `types.MappingProxyType` calls.
fn known_table(
    shape: &FnShape<'_>,
    types: &Inferred,
    known: &Known,
    value: VarId,
) -> Option<Vec<(Box<str>, Option<Ty>)>> {
    let at = unwrapped(shape, types, value);
    match &shape.inst(at)?.kind {
        InstKind::LoadGlobal { name, .. } => known.by_name.get(name).map(|t| t.to_vec()),
        // A global's value is read through the display it was stored from.
        InstKind::DictLiteral { .. } => known.by_display.get(&at).map(|t| t.to_vec()),
        _ => None,
    }
}

/// The value `value` is, past the `types.MappingProxyType` calls wrapping it.
fn unwrapped(shape: &FnShape<'_>, types: &Inferred, value: VarId) -> VarId {
    let mut at = shape.copy_root(value);
    while let Some(InstKind::Call {
        callee_var: Some(callee),
        args,
        kwargs,
        star_from: None,
        ..
    }) = shape.inst(at).map(|i| &i.kind)
        && kwargs.is_empty()
        && let [wrapped] = args.as_slice()
        && matches!(types.ty(*callee), Some(Ty::Ref(f)) if f == "types.MappingProxyType")
    {
        at = shape.copy_root(*wrapped);
    }
    at
}

/// What the first round gives for one storing function.
struct First {
    own: Joins,
    /// The names being decided that its inference read.
    named: FxHashSet<Named>,
    /// The reads its inference made ([`Trace`]), when they are all it made: `None` when it ran
    /// another function's inference, which an earlier one may have run and kept.
    trace: Option<Trace>,
    /// Its types, when some of its stores wait for a receiver's type ([`Classifier::waits`]).
    waiting: Option<Rc<Inferred>>,
}

/// The types the module's stores give, from their first round (`first`), and the first round's
/// where they differ. What the functions reading names being decided store into other modules
/// joins `foreign`, through receivers typed as the decided types type them. A store whose
/// receiver waits for its type ([`Classifier::waits`]) joins it as the last inference of its
/// function types the receiver, or as one through a receiver of no class where that types none.
///
/// A function is inferred again only when a read it made gives something else: a visit of the
/// fixpoint first asks the reads of the function's last inference (the first round's, for the
/// first visit), and when each gives what it gave there, the function stores what it stored
/// then, and it stored the same into other modules.
#[allow(clippy::too_many_arguments)]
fn decide(
    input: &ModuleInput<'_>,
    project: &ProjectDecls,
    kb: &EffectiveEcosystemKb,
    decls: &ModuleDecls,
    fns: &[StoringFn<'_>],
    first: Vec<First>,
    declared: &dyn Fn(&str) -> Option<Ty>,
    unfixed: &Unfixed<'_>,
    read_as: &dyn Fn(&str, Ty) -> Ty,
    foreign: &mut Foreign,
) -> (Decided, Option<StoreFallbacks>) {
    let mut round0 = Joins::default();
    for f in &first {
        round0.join(&f.own);
    }
    let targets: FxHashSet<Named> = round0
        .every
        .keys()
        .chain(&round0.in_place)
        .map(|t| match t {
            StoreTarget::Global(name) => Named::Global(name.clone()),
            StoreTarget::Attr(_, attr) => Named::Attr(attr.clone()),
        })
        .collect();
    // The functions reading a name being decided are inferred again; the others' stores bind
    // what they bound.
    let nodes: Vec<usize> = (0..fns.len())
        .filter(|&i| !first[i].named.is_disjoint(&targets))
        .collect();
    let waited = |cx: &TypeCtx<'_>, i: usize, types: &Inferred, foreign: &mut Foreign| {
        Classifier::new(cx, decls, &fns[i], types, declared, unfixed).classify_waiting(foreign);
    };
    let cx0 = TypeCtx::new(input, project, kb);
    for (i, f) in first.iter().enumerate() {
        let node = nodes.binary_search(&i).is_ok();
        if let Some(types) = f.waiting.as_ref().filter(|_| !node) {
            waited(&cx0, i, types, foreign);
        }
    }
    if nodes.is_empty() {
        return (round0.decide(decls), None);
    }
    let mut fixed = Joins::default();
    let mut in_fixpoint = vec![false; fns.len()];
    for &i in &nodes {
        in_fixpoint[i] = true;
    }
    for (f, _) in first.iter().zip(&in_fixpoint).filter(|(_, node)| !**node) {
        fixed.join(&f.own);
    }
    let establishable: FxHashSet<StoreTarget> = round0
        .establishing
        .iter()
        .filter(|(_, s)| !matches!(s, Stored::Nothing))
        .map(|(t, _)| t.clone())
        .collect();
    let stored_later: FxHashSet<StoreTarget> = (round0.every.iter())
        .filter(|(t, s)| {
            matches!(t, StoreTarget::Attr(..))
                && !matches!(s, Stored::Nothing)
                && !establishable.contains(*t)
        })
        .map(|(t, _)| t.clone())
        .collect();
    let deciding = Deciding {
        project,
        module: &input.module_name,
        decls,
        read_as,
        establishable,
        stored_later,
        joins: RefCell::new(fixed),
        families: RefCell::default(),
        distinct_families: RefCell::default(),
        consulted: RefCell::default(),
        pending: RefCell::default(),
        recorder: Recorder::default(),
    };
    let cx = TypeCtx::new(input, project, kb).reading_stores(&deciding);
    let readers_of: RefCell<FxHashMap<Key, FxHashSet<usize>>> = RefCell::default();
    let consulted_of: RefCell<Vec<FxHashSet<Key>>> =
        RefCell::new(vec![FxHashSet::default(); nodes.len()]);
    let written: RefCell<Vec<Vec<Key>>> = RefCell::new(vec![Vec::new(); nodes.len()]);
    let readers = |i: usize, out: &mut Vec<usize>| {
        let readers_of = readers_of.borrow();
        for key in &written.borrow()[i] {
            out.extend(readers_of.get(key).into_iter().flatten().copied());
        }
    };
    let spec = Sparse {
        nodes: nodes.len(),
        readers: &readers,
        max_visits: VISITS,
    };
    let budget = Budget::of_functions("store types", nodes.iter().map(|&i| fns[i].f));
    // The last inference of each function of the fixpoint: its reads and what it stored.
    let mut last: Vec<Option<(Trace, Joins)>> = nodes
        .iter()
        .map(|&i| Some((first[i].trace.clone()?, first[i].own.clone())))
        .collect();
    // The types of that inference, when some of the function's stores wait for a receiver's.
    let mut waiting: Vec<Option<Rc<Inferred>>> =
        nodes.iter().map(|&i| first[i].waiting.clone()).collect();
    // Each visit also joins what the function stores into other modules: a receiver a read of
    // a name being decided types (`self.base.client = v`) is typed only here.
    let solved = fixpoint(&budget, spec, |i, _: &Facts<Joins>| {
        let own = match &last[i] {
            Some((trace, own)) if budget.take(trace.len()) && deciding.replays(trace) => {
                own.clone()
            }
            _ => {
                // The inference makes again the reads a replay stopping part way made.
                deciding.consulted.borrow_mut().clear();
                let own;
                (own, waiting[i]) =
                    infer_stores(&cx, decls, &fns[nodes[i]], declared, unfixed, foreign);
                last[i] = Some((deciding.recorder.take(), own.clone()));
                own
            }
        };
        written.borrow_mut()[i] = deciding.joins.borrow_mut().join_keys(&own);
        let mut readers_of = readers_of.borrow_mut();
        for key in deciding.consulted.take() {
            readers_of.entry(key.clone()).or_default().insert(i);
            consulted_of.borrow_mut()[i].insert(key);
        }
        Some(own)
    });
    // A read took a name for one no store binds yet, and no store ever bound it: what the read
    // gives is what the declarations give, which the fixpoint did not assume.
    let unbound = {
        let joins = deciding.joins.borrow();
        let pending = deciding.pending.borrow();
        pending.iter().any(|t| {
            matches!(
                deciding.typing_stores(&joins, t),
                None | Some(Stored::Nothing)
            )
        })
    };
    let slots = match solved {
        Answer::Known(slots) if !unbound => slots,
        _ => {
            // The first round's types hold: the visits may not have typed the receivers as
            // they do, so the stores into other modules are classified once more under them,
            // past the functions an inference with the same reads classified already.
            deciding.joins.replace(round0.clone());
            for (&i, types) in nodes.iter().zip(&waiting) {
                for types in first[i].waiting.iter().chain(types) {
                    waited(&cx, i, types, foreign);
                }
            }
            for (&i, last) in nodes.iter().zip(&last) {
                let inferred = [first[i].trace.as_deref(), last.as_ref().map(|(t, _)| &**t)];
                if !inferred
                    .into_iter()
                    .flatten()
                    .any(|trace| deciding.replays(trace))
                {
                    let (_, types) = infer_stores(&cx, decls, &fns[i], declared, unfixed, foreign);
                    if let Some(types) = types {
                        waited(&cx, i, &types, foreign);
                    }
                    deciding.recorder.take();
                }
            }
            return (round0.decide(decls), None);
        }
    };
    for (&i, types) in nodes.iter().zip(&waiting) {
        if let Some(types) = types {
            waited(&cx, i, types, foreign);
        }
    }
    drop(cx);
    let joins = deciding.joins.into_inner();
    let decided = joins.decide(decls);
    let mut fallback = joins;
    for &i in &nodes {
        fallback.join(&first[i].own);
    }
    let fallbacks = decided
        .fallbacks(&fallback.decide(decls))
        .map(|f| StoreFallbacks {
            dependencies: dependencies(&slots, consulted_of.into_inner()),
            ..f
        });
    (decided, fallbacks)
}

/// What `s` stores, inferred under what the reads of `cx` give now; what it stores into other
/// modules joins `foreign`. Its types too, when some of its stores wait for a receiver's
/// ([`Classifier::waits`]).
fn infer_stores(
    cx: &TypeCtx<'_>,
    decls: &ModuleDecls,
    s: &StoringFn<'_>,
    declared: &dyn Fn(&str) -> Option<Ty>,
    unfixed: &Unfixed<'_>,
    foreign: &mut Foreign,
) -> (Joins, Option<Rc<Inferred>>) {
    cx.forget_inferred();
    let types = cx.infer_types(s.f);
    let mut own = Joins::default();
    let classifier = Classifier::new(cx, decls, s, &types, declared, unfixed);
    let waiting = classifier.classify(&mut own, foreign);
    (own, waiting.then_some(types))
}

/// What each function of the fixpoint stores into (its fact, `slots`) and the names being
/// decided it read (`consulted`), for those that do both.
fn dependencies(slots: &Facts<Joins>, consulted: Vec<FxHashSet<Key>>) -> Box<[StoreDependency]> {
    let dependency = |(i, read): (usize, FxHashSet<Key>)| {
        let stores: Box<[StoreTarget]> = slots.get(i)?.every.keys().cloned().collect();
        let mut reads: Vec<StoreTarget> = read
            .into_iter()
            .filter_map(|k| match k {
                Key::Name(t) => Some(t),
                Key::Class(_) | Key::Globals => None,
            })
            .collect();
        reads.sort_unstable();
        let both = !(stores.is_empty() || reads.is_empty());
        both.then(|| StoreDependency {
            stores,
            reads: reads.into(),
        })
    };
    consulted
        .into_iter()
        .enumerate()
        .filter_map(dependency)
        .collect()
}

/// The reads of the first round, each giving what the declarations give: which names being
/// decided each function reads.
#[derive(Default)]
struct FirstReads {
    consulted: RefCell<Vec<Named>>,
    recorder: Recorder,
}

impl StoreReads for FirstReads {
    fn answers(&self) -> bool {
        false
    }

    fn global(&self, name: &str) -> Option<Read> {
        self.recorder.read(QueryOf::Global(name), || {
            self.consulted
                .borrow_mut()
                .push(Named::Global(name.to_owned()));
            None
        })
    }

    fn member(&self, class: &str, attr: &str, skip_self: bool) -> Option<Read> {
        let query = QueryOf::Member(class, attr, skip_self);
        self.recorder.read(query, || {
            self.consulted
                .borrow_mut()
                .push(Named::Attr(attr.to_owned()));
            None
        })
    }
}

/// The reads of the fixpoint of [`decide`]: the types the stores joined so far give.
struct Deciding<'d> {
    /// Pass 1.
    project: &'d ProjectDecls,
    module: &'d str,
    /// The module's declarations, with their annotations.
    decls: &'d ModuleDecls,
    /// What a read of a global of this type gives: a container the module hands on
    /// ([`ModuleDecls::handed_on`]) may hold other items ([`Ty::container_handed_on`]).
    read_as: &'d dyn Fn(&str, Ty) -> Ty,
    /// The names whose establishing stores bind a value in the first round.
    establishable: FxHashSet<StoreTarget>,
    /// The attributes whose stores bind a value in the first round while no establishing store
    /// does: only methods other than `__init__` (`setUp`, `connect`) or other receivers store
    /// them ([`ProjectDecls::member_type`]).
    stored_later: FxHashSet<StoreTarget>,
    joins: RefCell<Joins>,
    /// The canonical classes of the family of a class ([`ProjectDecls::instance_family`]),
    /// `None` when a member is a class of another module.
    families: RefCell<FxHashMap<String, Option<Rc<[String]>>>>,
    /// One copy of each family: the classes of a chain of subclasses share theirs.
    distinct_families: RefCell<FxHashSet<Rc<[String]>>>,
    /// What the function being inferred read of the names being decided.
    consulted: RefCell<Vec<Key>>,
    /// The names a read took for ones no store binds yet.
    pending: RefCell<FxHashSet<StoreTarget>>,
    /// The reads of the inference running.
    recorder: Recorder,
}

impl Deciding<'_> {
    /// Whether each read of `trace` gives what it gave, asked in its order up to the first that
    /// does not: an inference running now makes those reads too.
    fn replays(&self, trace: &[(Query, Option<Read>)]) -> bool {
        trace.iter().all(|(query, gave)| {
            let gives = match query {
                Query::Global(name) => self.global_now(name),
                Query::Member(class, attr, skip_self) => self.member_now(class, attr, *skip_self),
            };
            gives == *gave
        })
    }

    /// The qualname of the canonical class `class` when it is a class of the module.
    fn own_qualname<'c>(&self, class: &'c str) -> Option<&'c str> {
        let qualname = class.strip_prefix(self.module)?.strip_prefix('.')?;
        self.decls
            .classes
            .contains_key(qualname)
            .then_some(qualname)
    }

    fn family(&self, class: &str) -> Option<Rc<[String]>> {
        if let Some(known) = self.families.borrow().get(class) {
            return known.clone();
        }
        let family = self.project.instance_family(class);
        let own = family
            .iter()
            .all(|c| self.own_qualname(c).is_some())
            .then(|| {
                let family: Rc<[String]> = family.into();
                let mut distinct = self.distinct_families.borrow_mut();
                if let Some(known) = distinct.get(&family) {
                    return Rc::clone(known);
                }
                distinct.insert(Rc::clone(&family));
                family
            });
        self.families
            .borrow_mut()
            .insert(class.to_owned(), own.clone());
        own
    }

    /// What reading `attr` gives on an instance of a class of the family `family` (canonical
    /// fqns, all of this module): the join of what each stores in it, as
    /// [`ProjectDecls::join_family`] gives it.
    fn join_family(&self, joins: &Joins, family: &[String], attr: &str) -> Option<Ty> {
        let mut out = Stored::Nothing;
        let mut restoring = false;
        let mut in_place = false;
        for class in family {
            let qualname = self.own_qualname(class)?;
            let target = StoreTarget::Attr(qualname.to_owned(), attr.to_owned());
            let mut consulted = self.consulted.borrow_mut();
            consulted.push(Key::Class(qualname.to_owned()));
            consulted.push(Key::Name(target.clone()));
            drop(consulted);
            if joins.any.contains(qualname) {
                return None;
            }
            restoring |= joins.restoring.contains(qualname);
            in_place |= joins.in_place.contains(&target);
            let declared = self.decls.classes[qualname].attr_types.get(attr);
            if let Some(t) = declared.filter(|t| !t.is_bare_container()) {
                out.add(Some(Some(t)));
                continue;
            }
            match joins.every.get(&target) {
                Some(Stored::Open) => return None,
                Some(stored) => {
                    out.join(stored);
                }
                None => {}
            }
            if let Some(bare) = declared
                && joins.established(&target).is_none()
            {
                out.add(Some(Some(bare)));
            }
        }
        if restoring
            && !self
                .project
                .restores_hold(family, |key| self.getstate_of_self(key))
        {
            return None;
        }
        out.type_of().filter(|t| !in_place || keeps_in_place(t))
    }

    /// Whether the module's `__getstate__` `key` builds its state from the instance alone.
    fn getstate_of_self(&self, key: &crate::FuncKey) -> bool {
        key.module == self.module
            && self
                .decls
                .functions
                .get(&key.qualname)
                .is_some_and(|f| f.state_keys.of_self())
    }
}

impl StoreReads for Deciding<'_> {
    fn global(&self, name: &str) -> Option<Read> {
        self.recorder
            .read(QueryOf::Global(name), || self.global_now(name))
    }

    fn member(&self, class: &str, attr: &str, skip_self: bool) -> Option<Read> {
        let query = QueryOf::Member(class, attr, skip_self);
        self.recorder
            .read(query, || self.member_now(class, attr, skip_self))
    }
}

impl Deciding<'_> {
    /// The stores that type `target` in `joins`: every store of an attribute only methods other
    /// than `__init__` store ([`Self::stored_later`]), the establishing ones of any other name.
    fn typing_stores<'j>(&self, joins: &'j Joins, target: &StoreTarget) -> Option<&'j Stored> {
        if self.stored_later.contains(target) {
            joins.every.get(target)
        } else {
            joins.establishing.get(target)
        }
    }

    fn global_now(&self, name: &str) -> Option<Read> {
        let target = StoreTarget::Global(name.to_owned());
        if !self.establishable.contains(&target) {
            return None;
        }
        let mut consulted = self.consulted.borrow_mut();
        consulted.push(Key::Name(target.clone()));
        consulted.push(Key::Globals);
        drop(consulted);
        let joins = self.joins.borrow();
        match joins.establishing.get(&target) {
            None | Some(Stored::Nothing) => {
                self.pending.borrow_mut().insert(target);
                Some(Read::Pending)
            }
            Some(Stored::Open) => None,
            Some(Stored::Of(_)) => {
                let t = joins.established(&target)?;
                Some(Read::Of((self.read_as)(name, t)))
            }
        }
    }

    fn member_now(&self, class: &str, attr: &str, skip_self: bool) -> Option<Read> {
        let project = self.project;
        // As `ProjectDecls::member_type` walks it, past what another module decides.
        for c in project.mro(class).iter().skip(usize::from(skip_self)) {
            let Some(qualname) = self.own_qualname(c) else {
                if project.is_project_class(c) {
                    return None;
                }
                continue;
            };
            if project.property_at(c, attr) {
                return None;
            }
            let declared = self.decls.classes[qualname].attr_types.get(attr);
            if let Some(t) = declared.filter(|t| !t.is_bare_container()) {
                return Some(Read::Of(t.clone()));
            }
            let bare = declared.map(|t| Read::Of(t.clone()));
            let target = StoreTarget::Attr(qualname.to_owned(), attr.to_owned());
            let typed_later = declared.is_none()
                && self.stored_later.contains(&target)
                && !project.found_before_stores(class, attr);
            if !typed_later && !self.establishable.contains(&target) {
                if bare.is_some() {
                    return bare;
                }
                continue;
            }
            let mut consulted = self.consulted.borrow_mut();
            consulted.push(Key::Name(target.clone()));
            consulted.push(Key::Class(qualname.to_owned()));
            drop(consulted);
            let Some(family) = self.family(class) else {
                return bare;
            };
            let joins = self.joins.borrow();
            let read = match self.typing_stores(&joins, &target) {
                None | Some(Stored::Nothing) => {
                    self.pending.borrow_mut().insert(target);
                    Some(Read::Pending)
                }
                Some(Stored::Open) => None,
                Some(Stored::Of(_)) if joins.any.contains(qualname) => None,
                Some(Stored::Of(_)) => self.join_family(&joins, &family, attr).map(Read::Of),
            };
            return match (declared, read) {
                (Some(d), Some(Read::Of(t))) => Some(Read::Of(d.holding_stored(Some(t)))),
                (Some(_), None) => bare,
                (_, read) => read,
            };
        }
        None
    }
}

fn insts(f: &IrFunction) -> impl Iterator<Item = &Inst> {
    f.blocks.iter().flat_map(|b| &b.insts)
}

/// The loads of `f` of a global or an attribute whose object `f` changes in place itself
/// ([`heki_ir::FnIndex::changes_in_place`]: `HANDLERS[kind] = run`, `self.items.append(x)`,
/// `self.items += more`, and `del HANDLERS[kind]` or `self.items.remove(x)`, which add
/// nothing), in the order of the function's instructions, and the changes ([`Answer::Open`]
/// when heki cannot list them all, and every load may be changed). The module body uses the
/// object an import binds without loading the name (`from lib import ITEMS`, then
/// `ITEMS.append(x)`): its store of the import into the name counts as a load of it.
///
/// An import statement in a function (also a method, a nested function, a class body, a
/// lambda) binds another module's object without loading a global (`from pkg.rows import
/// ROWS`, then `ROWS.append(x)`): what it binds counts as a load of it ([`LoadOf::Import`]).
/// One under `if TYPE_CHECKING:` binds nothing at run time and has no target.
///
/// A load of a name the module binds by an import (`imported`), or of an attribute
/// (`rows.ITEMS`, `self.items`), or what an import in the function binds, whose object the
/// function hands to code that may change it
/// (`register(ITEMS)`, `return self.items`, the same test the module of a table uses on
/// its own loads, [`heki_ir::Change::HandedOn`]) is listed too, as
/// [`ChangedLoad::handed_on`], and so is a model's configuration
/// ([`Classifier::thaws_config`]) and the container a library object may keep its delegates in
/// ([`Classifier::changes_delegates`]).
fn changed_loads<'f>(
    input: &'f ModuleInput<'_>,
    cx: &TypeCtx<'_>,
    f: &'f IrFunction,
    shape: &FnShape<'f>,
    imported: &FxHashSet<&str>,
    constants: &heki_ir::ModuleConstants,
) -> (Box<[ChangedLoad<'f>]>, Answer<InPlaceChanges<'f>>) {
    let changes = insts(f).any(|inst| {
        matches!(
            inst.kind,
            InstKind::SubscriptStore { .. }
                | InstKind::SubscriptDelete { .. }
                | InstKind::MethodCall { .. }
                | InstKind::BinOp { in_place: true, .. }
        )
    });
    let index = heki_ir::FnIndex::new(f, &input.ir.constants);
    let changes = match changes {
        true => index.changes_in_place(),
        false => Answer::Known(InPlaceChanges::default()),
    };
    let changed = |dst: &VarId| {
        let aliased = changes.as_ref().map(|c| c.aliased_by.contains_key(dst));
        aliased.open_means(true)
    };
    // Another module's object, by the name of an import, or what an attribute holds, but for a
    // namespace ([`Classifier::hands_namespaces`]). The module decides its own names itself
    // ([`heki_ir::handed_on`]), and whose list a `__dir__` or a string gives takes the types
    // ([`Classifier::handed_on`]).
    let followed = |of: &LoadOf<'_>| match of {
        LoadOf::Name(name) => imported.contains(name),
        LoadOf::Attr(_, attr) => *attr != "__dict__",
        LoadOf::Import(_) | LoadOf::Dir(_) | LoadOf::Listing(_) => true,
    };
    // A class body binds its names as attributes of the class, which any code may change
    // (`class P: from pkg.rows import ROWS`, then `P.ROWS.append(x)`): an import there binds
    // one, and a copy into a name binds its source to one (`R = ROWS`). The copy a starred
    // element is lowered to binds nothing (`[*ROWS]` is a new list).
    let class_bound: FxHashSet<VarId> = (insts(f).filter(|_| f.is_class_body))
        .filter_map(|inst| match inst.kind {
            InstKind::Import { dst, .. } => Some(dst),
            InstKind::Copy { dst, src } if f.var_name(dst).is_some_and(|n| !n.starts_with('.')) => {
                Some(src)
            }
            _ => None,
        })
        .collect();
    let handed = std::cell::OnceCell::new();
    // Under the builtins a module with star imports trusts ([`storing_functions`]).
    let handed_vars = || match std::ptr::eq(constants, &input.ir.constants) {
        true => index.changed_vars(true, heki_ir::Change::HandedOn),
        false => heki_ir::FnIndex::new(f, constants).changed_vars(true, heki_ir::Change::HandedOn),
    };
    let handed = || handed.get_or_init(handed_vars);
    let handed_on = |dst: &VarId| class_bound.contains(dst) || handed().contains(dst);
    let holds_changed = changes
        .as_ref()
        .map(|c| index.holding(c.aliased_by.keys().copied()));
    let holds_handed = std::cell::OnceCell::new();
    let holds_handed = |dst: &VarId| {
        let items = || index.holding(handed().iter().copied().chain(index.views()));
        holds_handed.get_or_init(items).get(dst).copied()
    };
    let imports: FxHashSet<VarId> = (insts(f).filter(|_| f.is_module_body))
        .filter_map(|inst| match inst.kind {
            InstKind::Import { dst, .. } => Some(dst),
            _ => None,
        })
        .collect();
    let at = f
        .blocks
        .iter()
        .flat_map(|bb| (bb.insts.iter().enumerate()).map(move |(i, inst)| (bb.id, i, inst)));
    let loads: Vec<_> = at
        .filter_map(|(block, i, inst)| {
            let (dst, of, name) = match &inst.kind {
                InstKind::LoadGlobal { dst, name, .. } | InstKind::LoadName { dst, name } => {
                    (*dst, LoadOf::Name(name), Some(name.as_str()))
                }
                InstKind::StoreGlobal { name, value } if imports.contains(value) => {
                    (*value, LoadOf::Name(name), None)
                }
                InstKind::Import { dst, .. }
                    if !f.is_module_body && cx.import_target(inst.span).is_some() =>
                {
                    (*dst, LoadOf::Import(inst.span), None)
                }
                InstKind::AttrLoad { dst, obj, attr } => (*dst, LoadOf::Attr(*obj, attr), None),
                InstKind::MethodCall {
                    dst,
                    recv,
                    method,
                    args,
                    ..
                } if method == "__dir__" && args.is_empty() => (*dst, LoadOf::Dir(*recv), None),
                kind if kind.dst().is_some_and(|dst| changed(&dst))
                    || read_key(kind).is_some_and(|key| names_all(cx, shape, key)) =>
                {
                    let (dst, of) = all_load(cx, shape, kind)?;
                    (dst, of, None)
                }
                _ => return None,
            };
            let own = changed(&dst).then_some((false, 0));
            let whole = (followed(&of) && handed_on(&dst)).then_some((true, 0));
            let holds_changed = holds_changed.as_ref().map(|held| held.get(&dst).copied());
            let handed = followed(&of).then(|| holds_handed(&dst)).flatten();
            let inner = holds_changed.open_means(Some(1)).into_iter().chain(handed);
            let inner = inner.min().map(|depth| (true, depth));
            let load = name.map(|name| (name, block, i));
            let how = own.into_iter().chain(whole).chain(inner);
            Some(how.map(move |how| (dst, of, load, how)))
        })
        .flatten()
        .collect();
    let replacing = replacing_stores(
        shape,
        &imports,
        loads.iter().filter_map(|(_, _, load, _)| *load),
    );
    let loads = loads
        .into_iter()
        .map(|(dst, of, load, (handed_on, inner))| ChangedLoad {
            dst,
            of,
            handed_on,
            inner,
            replaced: load.is_some_and(|(name, block, i)| {
                replacing
                    .get(name)
                    .is_some_and(|stores| stores.replace(shape, block, i))
            }),
        });
    (loads.collect(), changes)
}

/// The string `key` holds: a literal, or a constant holding it (`EXPORTS = "__all__"`).
fn key_text<'f>(cx: &TypeCtx<'_>, shape: &FnShape<'f>, key: VarId) -> Option<Cow<'f, str>> {
    let root = shape.copy_root(key);
    match &shape.inst(root)?.kind {
        InstKind::Const { .. } => shape.str_const(root).map(Cow::Borrowed),
        InstKind::LoadGlobal { .. } | InstKind::Import { .. } | InstKind::AttrLoad { .. } => cx
            .str_constant_in(shape, root, &FxHashMap::default())
            .map(Cow::Owned),
        _ => None,
    }
}

/// Whether the string `key` names an `__all__`.
fn names_all(cx: &TypeCtx<'_>, shape: &FnShape<'_>, key: VarId) -> bool {
    key_text(cx, shape, key).is_some_and(|text| text == "__all__")
}

/// The name under which `kind` reads an item of a mapping or an attribute.
fn read_key(kind: &InstKind) -> Option<VarId> {
    match kind {
        InstKind::SubscriptLoad { index, .. } => Some(*index),
        InstKind::MethodCall { method, args, .. }
            if matches!(method.as_str(), "get" | "pop" | "setdefault") =>
        {
            args.first().copied()
        }
        InstKind::Call { callee, args, .. } if callee == "getattr" => args.get(1).copied(),
        _ => None,
    }
}

/// What an instruction reading an `__all__` by its name as a string gives, and what it reads
/// ([`LoadOf::Listing`]).
fn all_load<'f>(
    cx: &TypeCtx<'_>,
    shape: &FnShape<'f>,
    kind: &'f InstKind,
) -> Option<(VarId, LoadOf<'f>)> {
    let (dst, of, args) = match kind {
        InstKind::SubscriptLoad {
            dst, obj, index, ..
        } if names_all(cx, shape, *index) => (*dst, Some(*obj), &[][..]),
        InstKind::MethodCall {
            dst, recv, args, ..
        } => (*dst, Some(*recv), &args[..]),
        InstKind::Call { dst, args, .. } => (*dst, None, &args[..]),
        _ => return None,
    };
    let named = of.is_some() && args.is_empty() && !matches!(kind, InstKind::MethodCall { .. })
        || args.iter().take(2).any(|key| names_all(cx, shape, *key));
    named.then_some((dst, LoadOf::Listing(AllByName { of, args })))
}

/// The mapping whose item `"__all__"` the instruction binds or removes (`ns["__all__"] = names`,
/// `ns.setdefault("__all__", [])`, `ns.update(__all__=names)`, `del ns["__all__"]`).
fn all_item_store(cx: &TypeCtx<'_>, shape: &FnShape<'_>, kind: &InstKind) -> Option<VarId> {
    let named = |key: VarId| names_all(cx, shape, key);
    match kind {
        InstKind::SubscriptStore { obj, index, .. }
        | InstKind::SubscriptDelete { obj, index, .. } => named(*index).then_some(*obj),
        InstKind::MethodCall {
            recv,
            method,
            args,
            kwargs,
            ..
        } => {
            let entry = |e: &heki_ir::DictEntry| matches!(e, heki_ir::DictEntry::KeyValue { key, .. } if named(*key));
            let stores = match (method.as_str(), args.first()) {
                ("setdefault" | "__setitem__" | "pop" | "__delitem__", Some(key)) => named(*key),
                ("update", Some(other)) => {
                    matches!(shape.inst(shape.copy_root(*other)).map(|i| &i.kind),
                        Some(InstKind::DictLiteral { entries, .. }) if entries.iter().any(entry))
                }
                ("update", None) => kwargs.iter().any(|(k, _)| k.as_deref() == Some("__all__")),
                _ => false,
            };
            stores.then_some(*recv)
        }
        _ => None,
    }
}

/// The attributes of an object holding the namespace of the module its code is from.
const GLOBALS_ATTRS: &[&str] = &["__globals__", "f_globals", "f_locals"];

/// Whether `kind` reads one of [`GLOBALS_ATTRS`], or the namespace of an object by `getattr`.
fn names_globals(cx: &TypeCtx<'_>, shape: &FnShape<'_>, kind: &InstKind) -> bool {
    match kind {
        InstKind::AttrLoad { attr, .. } => GLOBALS_ATTRS.contains(&attr.as_str()),
        InstKind::Call { callee, args, .. } if callee == "getattr" => {
            let name = args.get(1).and_then(|a| key_text(cx, shape, *a));
            name.is_some_and(|n| n == "__dict__" || GLOBALS_ATTRS.contains(&&*n))
        }
        _ => false,
    }
}

/// What [`Classifier::namespaces_of`] makes of a copy of a namespace (`dict(globals())`).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Copies {
    /// It holds the module's `__all__` list itself, which code may change there.
    Followed,
    /// Its items are its own, whatever code binds there.
    AreData,
}

/// Whose namespace a mapping is ([`Classifier::namespace_of`]).
#[derive(Clone, Copy)]
enum NamespaceOf {
    /// What this object holds (`vars(obj)`, `obj.__dict__`).
    Object(VarId),
    /// The module itself (`globals()`).
    Own,
    /// Any module (`f.__globals__`, `frame.f_globals`).
    Any,
}

/// The stores of a global that bind it to an object no load of the name gave
/// ([`replacing_stores`]): the first one's index in each block, and the blocks they dominate.
struct Replacing {
    first: FxHashMap<heki_ir::BlockId, usize>,
    dominated: heki_ir::Dominated,
}

impl Replacing {
    /// Whether one of the stores runs on every path before the load at `index` of `block`: an
    /// earlier one in the block, or one in a block that dominates it.
    fn replace(&self, shape: &FnShape<'_>, block: heki_ir::BlockId, index: usize) -> bool {
        let doms = shape.dominators();
        self.first.get(&block).is_some_and(|&first| first < index)
            || (doms.strict_dominator(block)).is_some_and(|up| doms.contains(&self.dominated, up))
    }
}

/// The stores that replace what a later load of their global reads ([`ChangedLoad::replaced`]),
/// for the globals of `loads` (name, block, index): a store that runs on every path before a
/// load of the name, of a value no load of the name gave. A store on some paths only leaves the
/// load either object. A store of the module body binding an import (`imports`) binds the
/// imported object, which replaces nothing. Each store's value is walked once, on one budget
/// for the function: past it a store replaces nothing.
fn replacing_stores<'f>(
    shape: &FnShape<'f>,
    imports: &FxHashSet<VarId>,
    loads: impl IntoIterator<Item = (&'f str, heki_ir::BlockId, usize)>,
) -> FxHashMap<&'f str, Replacing> {
    let names: FxHashSet<&str> = loads.into_iter().map(|(name, ..)| name).collect();
    if names.is_empty() {
        return FxHashMap::default();
    }
    let budget = Budget::of_function("store replacements", shape.f);
    let mut first: FxHashMap<&str, FxHashMap<heki_ir::BlockId, usize>> = FxHashMap::default();
    for bb in &shape.f.blocks {
        for (i, inst) in bb.insts.iter().enumerate() {
            if let InstKind::StoreGlobal { name, value } = &inst.kind
                && let Some(&name) = names.get(name.as_str())
                && !imports.contains(value)
                && !holds_load_of(&budget, shape, *value, name)
            {
                first.entry(name).or_default().entry(bb.id).or_insert(i);
            }
        }
    }
    let doms = shape.dominators();
    (first.into_iter())
        .map(|(name, first)| {
            let dominated = doms.dominated_by(first.keys().copied());
            (name, Replacing { first, dominated })
        })
        .collect()
}

/// Whether the module body `body` binds the global `name` again, on every path to its end,
/// to a value no load of the name gave (`from pkg.rows import ROWS`, then
/// `ROWS = list(ROWS)`): the module's functions then read that value by the name, never the
/// imported object. An in-place operator (`ROWS += more`) may give the object it changes,
/// which replaces nothing ([`holds_load_of`]).
fn replaced_by_the_body(body: &IrFunction, name: &str) -> bool {
    let shape = FnShape::new(body);
    let imports: FxHashSet<VarId> = insts(body)
        .filter_map(|inst| match inst.kind {
            InstKind::Import { dst, .. } => Some(dst),
            _ => None,
        })
        .collect();
    let replacing = replacing_stores(&shape, &imports, [(name, BlockId(0), 0)]);
    replacing.get(name).is_some_and(|stores| {
        (body.blocks.iter())
            .filter(|bb| matches!(bb.terminator, Terminator::Return(_)))
            .all(|bb| stores.replace(&shape, bb.id, bb.insts.len()))
    })
}

/// Whether `value` may be what a load of the global `name` in the function gave, through
/// copies, phis and in-place operators (`ROWS = ROWS or []`, `ROWS += more`, whose result may
/// be the object it changes): storing it binds the name to the object it held, which replaces
/// nothing.
fn holds_load_of(budget: &Budget, shape: &FnShape<'_>, value: VarId, name: &str) -> bool {
    let held = reach(
        budget,
        [shape.copy_root(value)],
        |v, out| {
            if let Def::Phi(b, i) = shape.def(v) {
                let phi = &shape.f.block(b).phis[i as usize];
                out.extend(phi.incoming.iter().map(|&(_, v)| shape.copy_root(v)));
            }
            if let Some(InstKind::BinOp {
                lhs,
                in_place: true,
                ..
            }) = shape.inst(v).map(|inst| &inst.kind)
            {
                out.push(shape.copy_root(*lhs));
            }
        },
        |v| match shape.inst(v).map(|inst| &inst.kind) {
            Some(InstKind::LoadGlobal { name: n, .. } | InstKind::LoadName { name: n, .. })
                if n == name =>
            {
                Visit::Stop(())
            }
            _ => Visit::Expand,
        },
    );
    // Past the budget the value may be what the load gave.
    held.map(|found| found.is_some()).open_means(true)
}

/// The functions of the module that may store into a global or into an attribute of an
/// instance (before their types are inferred): those with a global or attribute store, a load
/// of a namespace, or a call of `__setattr__` or of what `cx` may type as `setattr`,
/// `object.__setattr__`, or `vars`; and those changing in place what a load of a global or an
/// attribute gives ([`StoringFn::changed`]).
/// With `class_bodies`, also every class body, whose bindings are the defaults of the class's
/// attributes ([`slot_stores`]).
fn storing_functions<'f>(
    input: &'f ModuleInput<'_>,
    cx: &TypeCtx<'f>,
    class_bodies: bool,
) -> Vec<StoringFn<'f>> {
    // Whether a module-level name may hold one of `STORE_BUILTINS`, by name.
    let named: RefCell<FxHashMap<&str, bool>> = RefCell::default();
    let names_builtin = |name: &'f str| {
        *named.borrow_mut().entry(name).or_insert_with(
            || matches!(cx.global(name), Ty::Ref(s) if STORE_BUILTINS.contains(&s.as_str())),
        )
    };
    // What the module's runtime imports bind, by name (`from pkg.facts import ROWS`,
    // `from pkg import facts`, `import pkg.facts`), also those a later statement binds again.
    let scope = super::module_scope(input.semantic);
    let mut imports: FxHashMap<&'f str, Vec<String>> = FxHashMap::default();
    for imp in &input.semantic.imports {
        if Some(imp.scope) == scope
            && !imp.in_type_checking
            && let Some(target) = super::import_target(imp, input)
        {
            imports.entry(&imp.bound_name).or_default().push(target);
        }
    }
    // A name a star import binds is another module's global too (`from pkg.facts import *`,
    // then `register(ROWS)`), unless it is a class of that module, as under an import of it:
    // also one the module binds again (`ROWS |= more`). A builtin none of the star imports may
    // bind is the real one, as there (`len(ROWS)` hands nothing on).
    let mut constants = std::borrow::Cow::Borrowed(&input.ir.constants);
    if cx.module.star_imports.is_some() {
        let mut loaded = FxHashSet::default();
        for inst in input.ir.functions.iter().flat_map(insts) {
            if let InstKind::LoadGlobal { name, .. } | InstKind::LoadName { name, .. } = &inst.kind
                && loaded.insert(name.as_str())
                && !imports.contains_key(name.as_str())
                // A `def` or `class` statement binds a new object.
                && !cx.module.functions.contains_key(name.as_str())
                && !cx.module.classes.contains_key(name.as_str())
                && let StarBinding::Bound { origin, .. }
                | StarBinding::BoundOrUnbound { origin, .. } =
                    cx.project.stars_binding(cx.module, name)
                && cx.project.class_decl(&origin).is_none()
            {
                imports.insert(name, vec![origin]);
            }
        }
        let stars = (input.semantic.star_imports.iter()).filter(|star| !star.in_type_checking);
        let binds = |b: &String| {
            let binds = |m: String| cx.project.star_import_may_bind(cx.module_name(), &m, b);
            (stars.clone()).any(|star| super::star_import_module(input, star).is_none_or(binds))
        };
        let stores = heki_ir::GlobalStores::of(&input.ir.functions);
        let shadowed = |b: &String| !loaded.contains(b.as_str()) || stores.binds(b) || binds(b);
        constants.to_mut().shadowed.retain(shadowed);
    }
    // The other functions run once the body has bound each name: a name the body binds again
    // to another object on every path holds that object there, never the import.
    let mut fn_imports = imports.clone();
    for body in input.ir.functions.iter().filter(|f| f.is_module_body) {
        fn_imports.retain(|name, _| !replaced_by_the_body(body, name));
    }
    let imports = Rc::new(imports);
    let imported: FxHashSet<&str> = imports.keys().copied().collect();
    let fn_imports = Rc::new(fn_imports);
    let fn_imported: FxHashSet<&str> = fn_imports.keys().copied().collect();
    let mut out = Vec::new();
    for f in &input.ir.functions {
        let (imports, imported) = match f.is_module_body {
            true => (&imports, &imported),
            false => (&fn_imports, &fn_imported),
        };
        let shape = FnShape::new(f);
        let budget = Budget::of_function("store targets", f);
        let calls = Calls {
            cx,
            shape: &shape,
            budget: &budget,
            names_builtin: &names_builtin,
        };
        let (changed, changes) = changed_loads(input, cx, f, &shape, imported, &constants);
        // A `__setstate__` may hand its base a state it builds (`super().__setstate__(new)`).
        let restores = f.name == "__setstate__" && f.owner_class_qualname.is_some();
        let kept = class_bodies && f.is_class_body;
        let of_module = |kind: &InstKind| {
            names_globals(cx, &shape, kind) || all_item_store(cx, &shape, kind).is_some()
        };
        if !kept
            && changed.is_empty()
            && !restores
            && !insts(f).any(|inst| calls.may_store(&inst.kind) || of_module(&inst.kind))
        {
            continue;
        }
        let selfs = is_summarized_function(f).then(|| self_of(cx, f)).flatten();
        let method = selfs.is_some() && f.owner_class_qualname.is_some();
        out.push(StoringFn {
            f,
            shape,
            changed,
            changes,
            imports: Rc::clone(imports),
            at_init: method && (f.name == "__init__" || f.name == "__post_init__"),
            state: (method && f.name == "__setstate__")
                .then(|| f.params.get(1).map(|p| p.var))
                .flatten(),
            selfs,
        });
    }
    // The module body first: its annotations type the stores of the globals they declare.
    out.sort_by_key(|s| !s.f.is_module_body);
    out
}

/// Whether `f` may store or delete an attribute otherwise than by `obj.attr = v` or
/// `del obj.attr`, or load a namespace: a call that may be one of [`STORE_BUILTINS`],
/// `__setattr__`, `__delattr__`, or a `__dict__` load (what [`Classifier::classify`] reads
/// besides the plain stores).
pub(super) fn may_store_otherwise(cx: &TypeCtx<'_>, f: &IrFunction) -> bool {
    let names_builtin =
        |name: &str| matches!(cx.global(name), Ty::Ref(s) if STORE_BUILTINS.contains(&s.as_str()));
    let shape = FnShape::new(f);
    let budget = Budget::of_function("store targets", f);
    let calls = Calls {
        cx,
        shape: &shape,
        budget: &budget,
        names_builtin: &names_builtin,
    };
    insts(f).any(|inst| {
        !matches!(
            inst.kind,
            InstKind::StoreGlobal { .. } | InstKind::AttrStore { .. } | InstKind::AttrDelete { .. }
        ) && calls.may_store(&inst.kind)
    })
}

/// What [`storing_functions`] reads of the calls of a function.
struct Calls<'c, 'f> {
    cx: &'c TypeCtx<'c>,
    shape: &'c FnShape<'f>,
    budget: &'c Budget,
    /// Whether the module-level name may hold one of [`STORE_BUILTINS`].
    names_builtin: &'c dyn Fn(&'f str) -> bool,
}

impl<'f> Calls<'_, 'f> {
    /// Whether `kind` may store into a global or an attribute, or delete an attribute (what
    /// [`Classifier::classify`] reads, before the types are inferred).
    fn may_store(&self, kind: &InstKind) -> bool {
        match kind {
            InstKind::StoreGlobal { .. }
            | InstKind::AttrStore { .. }
            | InstKind::AttrDelete { .. } => true,
            InstKind::AttrLoad { attr, .. } => attr == "__dict__",
            // `builtins.setattr(obj, name, v)` calls the builtin through its module. A catalog
            // method may set its receiver's state (`session.mount(...)`).
            InstKind::MethodCall {
                recv,
                method,
                kwargs,
                ..
            } => {
                is_store_builtin_member(method)
                    || self.cx.kb.may_set_state(method)
                    || self.passes_state(kwargs)
                    || self.names(*recv, &|m| self.stores_on_params(&format!("{m}.{method}")))
            }
            // A construction may give a project subclass of a library class a state
            // ([`Classifier::constructed_state`]).
            InstKind::Call {
                callee_var: Some(c),
                kwargs,
                ..
            } => {
                self.may_name_store_builtin(*c)
                    || self.passes_state(kwargs)
                    || self.names(*c, &|fqn| {
                        self.derives_from_stateful(fqn) || self.stores_on_params(fqn)
                    })
            }
            _ => false,
        }
    }

    /// Whether a call passes a keyword argument a catalog class with states picks its state by
    /// (`transport`), which a construction of a project subclass may pass on.
    fn passes_state(&self, kwargs: &[(Option<String>, VarId)]) -> bool {
        (kwargs.iter()).any(|(k, _)| k.as_deref().is_some_and(|k| self.cx.kb.may_set_state(k)))
    }

    /// Whether `class` is a project class deriving from a library class whose catalog tells states
    /// apart (`heki_kb::EffectiveEcosystemKb::states_of`).
    fn derives_from_stateful(&self, class: &str) -> bool {
        let project = self.cx.project;
        project.is_project_class(class)
            && (project.mro(&project.canonical(class)).iter())
                .any(|c| !project.is_project_class(c) && self.cx.kb.states_of(c).next().is_some())
    }

    /// Whether `fqn` is a project function storing through a parameter
    /// ([`super::FunctionDecl::stores_on_params`]): what a call hands it takes the store.
    fn stores_on_params(&self, fqn: &str) -> bool {
        let fqn = self.cx.project.canonical(fqn);
        (self.cx.project.split_module(&fqn))
            .and_then(|(module, qualname)| module.functions.get(qualname))
            .is_some_and(|d| d.stores_on_params != 0)
    }

    /// Whether `callee` loads a module-level name the module's declarations resolve to a name
    /// `accepts` takes, or is what an import in the function binds to one
    /// (`from clients import Local`).
    fn names(&self, callee: VarId, accepts: &dyn Fn(&str) -> bool) -> bool {
        let inst = self.shape.inst(self.shape.copy_root(callee));
        let ty = match inst.map(|i| (&i.kind, i.span)) {
            Some((InstKind::LoadGlobal { name, .. } | InstKind::LoadName { name, .. }, _)) => {
                Some(self.cx.global(name))
            }
            Some((InstKind::Import { .. }, span)) => self.cx.import_type(span),
            _ => None,
        };
        matches!(ty, Some(Ty::Ref(fqn)) if accepts(&fqn))
    }

    /// Whether the inference may type `callee` as one of [`STORE_BUILTINS`]: a name or an
    /// import the module's declarations resolve to one, an attribute of that name, a closure
    /// cell, or a copy or phi of one.
    fn may_name_store_builtin(&self, callee: VarId) -> bool {
        let shape = self.shape;
        let f: &'f IrFunction = shape.f;
        // Only phis and copies are expanded.
        let next = |v: VarId, out: &mut Vec<VarId>| match shape.def(v) {
            Def::Phi(b, i) => out.extend(
                f.blocks[b.0 as usize].phis[i as usize]
                    .incoming
                    .iter()
                    .map(|(_, x)| *x),
            ),
            _ => out.push(shape.copy_root(v)),
        };
        let visit = |v: VarId| {
            let found = match (shape.def(v), shape.inst(v)) {
                (Def::Phi(..), _) => return Visit::Expand,
                (_, Some(inst)) => match &inst.kind {
                    InstKind::Copy { .. } => return Visit::Expand,
                    InstKind::LoadGlobal { name, .. } | InstKind::LoadName { name, .. } => {
                        (self.names_builtin)(name)
                    }
                    InstKind::Import { .. } => matches!(
                        self.cx.import_type(inst.span),
                        Some(Ty::Ref(s)) if STORE_BUILTINS.contains(&s.as_str())
                    ),
                    InstKind::AttrLoad { attr, .. } => is_store_builtin_member(attr),
                    // A cell holds what a nested scope may store there.
                    InstKind::LoadDeref { .. } | InstKind::LoadCell { .. } => true,
                    _ => false,
                },
                (_, None) => false,
            };
            if found { Visit::Stop(()) } else { Visit::Prune }
        };
        !matches!(
            reach(self.budget, [callee], next, visit),
            Answer::Known(None)
        )
    }
}

/// The builtins a call of which may store or delete an attribute or load a namespace.
const STORE_BUILTINS: &[&str] = &[
    "builtins.setattr",
    "builtins.object.__setattr__",
    "builtins.delattr",
    "builtins.object.__delattr__",
    "builtins.vars",
];

/// Whether an attribute or a method named `name` may be one of [`STORE_BUILTINS`] read from
/// the module or class holding it (`builtins.setattr`, `object.__setattr__`).
fn is_store_builtin_member(name: &str) -> bool {
    STORE_BUILTINS
        .iter()
        .any(|b| b.rsplit_once('.').is_some_and(|(_, member)| member == name))
}

/// The class whose instance `f` stores into as `self`, and the variables holding it: a method's
/// first parameter, or in a scope nested in methods the closure cell of the first parameter of
/// the innermost one whose `self` it reads ([`TypeCtx::captured_param`]), each with their copies.
pub(super) fn self_of<'f>(
    cx: &TypeCtx<'f>,
    f: &'f IrFunction,
) -> Option<(&'f str, FxHashSet<VarId>)> {
    if f.owner_class_qualname.is_some() {
        return Some((self_class(f)?, self_aliases(f, f.params.first()?.var)));
    }
    let reads: Vec<(&IrFunction, VarId)> = insts(f)
        .filter_map(|inst| match &inst.kind {
            InstKind::LoadDeref { dst, name } => match cx.captured_param(f, name)? {
                (method, 0) if self_class(method).is_some() => Some((method, *dst)),
                _ => None,
            },
            _ => None,
        })
        .collect();
    // The methods enclosing `f` enclose each other: the innermost has the longest qualname.
    let (method, _) = *reads.iter().max_by_key(|(m, _)| m.qualname.len())?;
    let cells = reads
        .iter()
        .filter(|(m, _)| m.id == method.id)
        .map(|(_, v)| *v);
    Some((self_class(method)?, aliases_of(f, cells)))
}

/// The class of a method called with its instance as the first parameter (no `staticmethod`
/// or `classmethod`).
fn self_class(f: &IrFunction) -> Option<&str> {
    let summarized_method = is_summarized_function(f)
        && !f.params.is_empty()
        && !f.has_decorator(&["staticmethod", "classmethod"], heki_ast::Branches::Any);
    f.owner_class_qualname
        .as_deref()
        .filter(|_| summarized_method)
}

/// What a receiver holds, for the stores through it.
enum Holder<'h> {
    /// An instance of a class of the module, by qualname: the method's `self`, or another.
    Own { class: &'h str, own_self: bool },
    /// An instance of a class of another module, by fqn.
    Class(String),
    /// A project module, by name.
    Module(String),
    /// A value that may be any module (`types.ModuleType`, `sys.modules[name]`): the globals
    /// of a module heki does not name, in the project or outside it
    /// ([`StoresElsewhere::any_module_globals`]). It is no instance of a project class.
    AnyModule,
}

/// The name an attribute operation names ([`key_name`] for one computed at run time).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum AttrName<'f> {
    /// The one a string constant gives.
    Named(Cow<'f, str>),
    /// One of the string constants of the tuple, list, or set display a loop takes the name
    /// from (`for key in ("a", "b")`, also through a module's tuple constant, `for key in
    /// RECORDS`), or that the keys of the pairs `ns.update(...)` stores are
    /// (`ns.update((key, v) for key in RECORDS)`).
    OneOf(Vec<String>),
    /// An attribute one of these project classes (canonical) gives its instances: a key of
    /// the namespace of an instance (`for key, value in src.__dict__.items()`), which that
    /// instance has already, or a field the class declares (`for name in type(src).model_fields`,
    /// `heki_kb::DeclaredFields`) ([`ProjectDecls::keys_exist_in`]).
    KeyOf(Vec<String>),
    /// One built at run time whose constant text starts with `head` and ends with `tail`, which
    /// do not overlap ([`built_name`]): `f"__attr_{name}"` starts with `__attr_`.
    Built { head: String, tail: String },
    /// One of a function the object the variable holds has already
    /// ([`Iterated::listed_functions`]), and any name of another object.
    FunctionOf(VarId),
    /// One heki cannot read: any name.
    Unknown,
}

impl AttrName<'_> {
    /// Whether it may be `name`.
    fn may_be(&self, name: &str) -> bool {
        match self {
            AttrName::Named(n) => n == name,
            AttrName::OneOf(names) => names.iter().any(|n| n == name),
            AttrName::Built { head, tail } => crate::fits_ends(name, head, tail),
            AttrName::KeyOf(_) | AttrName::FunctionOf(_) | AttrName::Unknown => true,
        }
    }

    /// The constant text at the ends of one built at run time.
    pub(crate) fn ends(&self) -> Option<Box<NameEnds>> {
        match self {
            AttrName::Built { head, tail } => Some(Box::new(NameEnds {
                head: head.clone(),
                tail: tail.clone(),
            })),
            _ => None,
        }
    }
}

/// What a loop over a value takes from it, when heki can name it ([`Iterated::items`]).
#[derive(Debug, Clone, PartialEq, Eq)]
enum Items {
    /// The string constants of a display.
    Constants(Vec<String>),
    /// The keys of a mapping from attributes of instances of these project classes
    /// ([`AttrName::KeyOf`]): the namespace of an instance, or the fields the class declares.
    Keys(Vec<String>),
    /// The keys of a mapping that holds no keys but these (a `TypedDict`,
    /// `ProjectDecls::typed_dict_keys`): each names itself ([`AttrName::OneOf`]).
    Named(Vec<String>),
    /// The same keys as a mapping, yielded by an iterable such as `d.keys()`. A loop
    /// takes the keys themselves, but `dict.update` unpacks each as a pair.
    KeySequence(Box<Items>),
    /// `(key, value)` pairs whose keys are the boxed items: the pairs of such a mapping
    /// (`Keys`, `Named`), or pairs a generator makes of string constants
    /// (`Constants`: `((key, src.__dict__[key]) for key in RECORDS)`).
    Pairs(Box<Items>),
    /// Objects whose `name` is a field one of these project classes declares
    /// (`dataclasses.fields(obj)`).
    Fields(Vec<String>),
    /// The names of functions the object the variable holds has ([`Iterated::listed_functions`]).
    Functions(VarId),
}

/// The classes of function objects, as annotations name them. None has a subclass or a base but
/// `object`.
const FUNCTION_CLASSES: &[&str] = &[
    "types.BuiltinFunctionType",
    "types.BuiltinMethodType",
    "types.FunctionType",
    "types.LambdaType",
    "types.MethodType",
];

/// The values a loop iterates, followed through the function of `f`: `def` gives each
/// variable's defining instruction, `types` the inferred values, `constant` the string constant
/// a variable holds.
struct Iterated<'a, 'i> {
    cx: &'a TypeCtx<'a>,
    f: &'a IrFunction,
    def: &'a dyn Fn(VarId) -> Option<&'i Inst>,
    types: &'a FxHashMap<VarId, crate::resolver::Val>,
    constant: &'a dyn Fn(VarId) -> Option<String>,
}

impl<'i> Iterated<'_, 'i> {
    /// The most wrappers (`list(src.__dict__.items())`) followed to the namespace.
    const MAX_WRAPPERS: usize = 4;
    /// The most copies followed to a defining instruction, as [`TypeCtx::str_constant_with`]
    /// follows them.
    const MAX_COPIES: u32 = 16;

    /// The instruction defining what `var` holds, through copies.
    fn def(&self, var: VarId) -> Option<&'i Inst> {
        let mut cur = var;
        for _ in 0..Self::MAX_COPIES {
            let inst = (self.def)(cur)?;
            match &inst.kind {
                InstKind::Copy { src, .. } => cur = *src,
                _ => return Some(inst),
            }
        }
        None
    }

    /// What the loop `item` holds an item of takes ([`Self::items`] of what it iterates), when
    /// `item` holds one.
    fn loop_items(&self, item: VarId) -> Option<Items> {
        if let InstKind::IterNext { iter, .. } = self.def(item)?.kind
            && let InstKind::MakeIter { iterable, .. } = self.def(iter)?.kind
        {
            return self.items(iterable).map(|items| match items {
                Items::KeySequence(keys) => *keys,
                other => other,
            });
        }
        None
    }

    /// What the key `key` is one of, when a loop takes it ([`Self::loop_items`]).
    fn key_items(&self, key: VarId) -> Option<Items> {
        match &self.def(key)?.kind {
            InstKind::IterNext { .. } => self.loop_items(key),
            // The first of the pair a loop unpacks (`for key, value in ...`).
            InstKind::SubscriptLoad {
                obj,
                index,
                key_const: None,
                is_slice: false,
                ..
            } if is_int(self.def(*index), 0) => match self.loop_items(*obj) {
                Some(Items::Pairs(keys)) => Some(*keys),
                _ => None,
            },
            // The name of the field a loop takes (`for field in dataclasses.fields(obj)`).
            InstKind::AttrLoad { obj, attr, .. } if attr == "name" => match self.loop_items(*obj) {
                Some(Items::Fields(classes)) => Some(Items::Keys(classes)),
                _ => None,
            },
            _ => None,
        }
    }

    /// Whether the list or set display `display` still holds the items it was made with where a
    /// loop reads it: nothing but copies, loops (a comprehension's too), and the `wrappers` reads
    /// it or a variable that may be it, so no method adds, removes, or replaces an item, and no
    /// other call is handed it (`keys = ["a"]; keys.append(name)` may hold any name).
    fn holds_its_items(&self, display: VarId, wrappers: &'static [&'static str]) -> bool {
        let held = aliases_of(self.f, [display]);
        let phis_hold = self.f.blocks.iter().flat_map(|b| &b.phis).all(|phi| {
            held.contains(&phi.dst) || !phi.incoming.iter().any(|(_, v)| held.contains(v))
        });
        phis_hold
            && insts(self.f).all(|inst| match &inst.kind {
                InstKind::Copy { .. } | InstKind::MakeIter { .. } => true,
                kind if let Some((_, captured)) = kind.comprehension_operands() => {
                    !captured.iter().any(|v| held.contains(v))
                }
                kind => {
                    !kind.operands().iter().any(|v| held.contains(v))
                        || super::plain_call(kind, wrappers, |v| self.types.get(&v)).is_some()
                }
            })
    }

    /// Whether one instruction alone, besides copies, takes the display `display` or a copy of
    /// it, so that no other one can store into it.
    fn taken_once(&self, display: VarId) -> bool {
        let held = aliases_of(self.f, [display]);
        let in_phis = (self.f.blocks.iter().flat_map(|b| &b.phis))
            .any(|phi| phi.incoming.iter().any(|(_, v)| held.contains(v)));
        let takers = insts(self.f)
            .filter(|inst| !matches!(inst.kind, InstKind::Copy { .. }))
            .filter(|inst| {
                let captured = inst.kind.comprehension_operands().map(|(_, c)| c);
                (inst
                    .kind
                    .operands()
                    .iter()
                    .chain(captured.into_iter().flatten()))
                .any(|v| held.contains(v))
            });
        !in_phis && takers.count() <= 1
    }

    /// What a loop over `iterable` takes: the items of a display of string constants or of a
    /// module's tuple constant ([`TypeCtx::global_read_str_tuple`]), the keys or the pairs of a
    /// namespace (`vars(src)`, `src.__dict__`), the fields a class declares
    /// ([`Self::declared_fields`]), the keys or the pairs of a `TypedDict`
    /// ([`Self::declared_keys`]), a copy of a mapping (`.copy()`, `dict(...)`), its `keys()`
    /// or `items()`, a `list`, `tuple`, or `sorted` of one of these, or a generator expression
    /// over one ([`Self::yielded`]). Each wrapper holds one value, so the walk follows one chain
    /// to the display, the namespace, the fields, or the `TypedDict`, then applies the wrappers
    /// from the inside out.
    fn items(&self, iterable: VarId) -> Option<Items> {
        const WRAPPERS: &[&str] = &[
            "builtins.list",
            "builtins.tuple",
            "builtins.sorted",
            "builtins.dict",
        ];
        let wrapped = |wrappers: &[Wrapper], inner: Items| {
            (wrappers.iter().rev()).try_fold(inner, |items, w| w.apply(items))
        };
        let unchanged = |v| self.holds_its_items(v, WRAPPERS) || self.taken_once(v);
        let mut wrappers: Vec<Wrapper> = Vec::new();
        let mut cur = iterable;
        for _ in 0..=Self::MAX_WRAPPERS {
            // A parameter has no defining instruction; its annotation types it.
            if let Some(keys) = self.declared_keys(cur) {
                return wrapped(&wrappers, Items::Named(keys));
            }
            let inst = self.def(cur)?;
            let namespace = super::namespace_load(&inst.kind, |v| self.types.get(&v));
            let inner = match namespace {
                Some((_, obj)) => Some(Items::Keys(self.instances(obj)?)),
                None => self
                    .declared_fields(&inst.kind)
                    .or_else(|| self.tuple_constant(inst)),
            };
            if let Some(inner) = inner {
                return wrapped(&wrappers, inner);
            }
            match &inst.kind {
                InstKind::AllocBuiltin {
                    dst,
                    kind: kind @ (BuiltinKind::Tuple | BuiltinKind::List | BuiltinKind::Set),
                    elems,
                } => {
                    if *kind != BuiltinKind::Tuple && !self.holds_its_items(*dst, WRAPPERS) {
                        return None;
                    }
                    let names = elems.iter().enumerate().map(|(i, e)| {
                        (!self.f.is_starred(*dst, i))
                            .then(|| (self.constant)(*e))
                            .flatten()
                    });
                    let inner = Items::Constants(names.collect::<Option<_>>()?);
                    return wrapped(&wrappers, inner);
                }
                // A dict display gives its constant keys when nothing else can add or remove
                // one, in it or in a copy a wrapper made of it (`values = dict({"a": f});
                // values.clear()`): each of them is only iterated or wrapped, or taken once
                // (`ns.update({"a": f})`).
                InstKind::DictLiteral { dst, entries } => {
                    if !unchanged(*dst) {
                        return None;
                    }
                    let keys = entries.iter().map(|e| match e {
                        heki_ir::DictEntry::KeyValue { key, .. } => (self.constant)(*key),
                        heki_ir::DictEntry::Unpack { .. } => None,
                    });
                    let inner = Items::Named(keys.collect::<Option<_>>()?);
                    return wrapped(&wrappers, inner);
                }
                InstKind::MakeGenExpr {
                    func_id: Some(body),
                    outer_iter,
                    ..
                } => match self.yielded(*body)? {
                    Yielded::PairsOf(name) => {
                        let inner = Items::Pairs(Box::new(Items::Constants(vec![name])));
                        return wrapped(&wrappers, inner);
                    }
                    Yielded::Items(wrapper) => {
                        wrappers.push(wrapper);
                        cur = *outer_iter;
                    }
                },
                InstKind::MethodCall {
                    dst,
                    recv,
                    method,
                    args,
                    kwargs,
                    star_from: None,
                    ..
                } if args.is_empty() && kwargs.is_empty() => {
                    wrappers.push(match method.as_str() {
                        "keys" => Wrapper::Same,
                        "copy" if unchanged(*dst) => Wrapper::Copy,
                        "items" => Wrapper::Pairs,
                        _ => return None,
                    });
                    cur = *recv;
                }
                kind => {
                    if let Some((dst, of)) = self.listed_functions(kind) {
                        let inner = Items::Pairs(Box::new(Items::Functions(of)));
                        return unchanged(dst).then(|| wrapped(&wrappers, inner))?;
                    }
                    let (wrapper, dst, args) =
                        super::plain_call(kind, WRAPPERS, |v| self.types.get(&v))?;
                    // Each wrapper takes one iterable: `list()` iterates nothing.
                    let [arg] = args else { return None };
                    // Even with constant keys, a materialized list or dict may gain
                    // entries between its construction and the use of its contents.
                    if wrapper != "builtins.tuple" && !unchanged(dst) {
                        return None;
                    }
                    wrappers.push(match wrapper {
                        "builtins.dict" => Wrapper::Dict,
                        _ => Wrapper::Same,
                    });
                    cur = *arg;
                }
            }
        }
        None
    }

    /// The pairs of a name and a function the call `kind` lists, and the variable holding the
    /// object that has them: `inspect.getmembers(x, test)`, also as `predicate=test`. `isroutine`
    /// and `ismethoddescriptor` take descriptors of any class, no function alone.
    fn listed_functions(&self, kind: &InstKind) -> Option<(VarId, VarId)> {
        let (callee, dst, args, kwargs) = super::named_callee(kind, |v| self.types.get(&v))?;
        let (of, test) = match (args, kwargs) {
            ([of, test], []) => (of, test),
            ([of], [(Some(key), test)]) if key == "predicate" => (of, test),
            _ => return None,
        };
        // The type of a merge or of a closure's variable leaves out a `None`.
        let test = match self.def(*test)?.kind {
            InstKind::AttrLoad { .. } | InstKind::LoadGlobal { .. } => self.types.get(test)?,
            _ => return None,
        };
        let known = matches!(test, crate::resolver::Val::Ref(t) if matches!(
            t.as_str(), "inspect.isbuiltin" | "inspect.isfunction" | "inspect.ismethod"));
        (known && callee.is("inspect.getmembers")).then_some((dst, *of))
    }

    /// The items of the module-level tuple constant `inst` reads, of this module or another
    /// (`RECORDS`, `keys.RECORDS`, `from pkg.keys import RECORDS`).
    fn tuple_constant(&self, inst: &Inst) -> Option<Items> {
        let module_of = |v: VarId| match self.types.get(&v)? {
            crate::resolver::Val::Ref(module) => Some(module.clone()),
            _ => None,
        };
        let read = self.cx.global_read(inst, &module_of)?;
        let texts = self.cx.global_read_str_tuple(read)?;
        Some(Items::Constants(
            texts.into_iter().map(str::to_owned).collect(),
        ))
    }

    /// What the generator expression whose body is the function `body` yields, when heki can
    /// name it from the outermost iterable, which its creator evaluates and passes as `.0`: each
    /// item a loop over `.0` takes (`(key for key in RECORDS if ...)`, [`Wrapper::Same`]), or a
    /// `(key, value)` pair keyed by that item (`((key, src.__dict__[key]) for key in RECORDS)`,
    /// [`Wrapper::Keyed`]), or a pair keyed by a string constant. A key a later `for` clause
    /// takes, or any other value, is none heki names.
    fn yielded(&self, body: FunctionId) -> Option<Yielded> {
        let f = self.cx.ir().function(body);
        let shape = FnShape::new(f);
        // The instruction defining what `v` holds, through copies.
        let source = |v: VarId| shape.inst(shape.copy_root(v));
        // A generator expression yields its element once, and loops over `.0` first.
        let value = insts(f).find_map(|inst| match &inst.kind {
            InstKind::Yield { value, .. } => *value,
            _ => None,
        })?;
        let over_outermost = |iter: VarId| {
            source(iter).is_some_and(|made| {
                matches!(&made.kind, InstKind::MakeIter { iterable, .. }
                    if f.var_name(*iterable) == Some(".0"))
            })
        };
        let item = insts(f).find_map(|inst| match &inst.kind {
            InstKind::IterNext { dst, iter, .. } if over_outermost(*iter) => Some(*dst),
            _ => None,
        });
        let is_item = |v: VarId| Some(shape.copy_root(v)) == item;
        let yielded = source(value)?;
        match &yielded.kind {
            InstKind::AllocBuiltin {
                dst,
                kind: BuiltinKind::Tuple,
                elems,
            } if elems.len() == 2 && !(0..2).any(|i| f.is_starred(*dst, i)) => {
                if is_item(elems[0]) {
                    return Some(Yielded::Items(Wrapper::Keyed));
                }
                let def = |v: VarId| shape.inst(v);
                let types = FxHashMap::default();
                let name = self.cx.str_constant_with(elems[0], &def, &types)?;
                Some(Yielded::PairsOf(name))
            }
            _ => is_item(value).then_some(Yielded::Items(Wrapper::Same)),
        }
    }

    /// The fields of a class that the instruction `kind` reads (`type(obj).model_fields`,
    /// `obj.__dataclass_fields__`, [`ProjectDecls::declared_fields_attr`]) or that a call returns
    /// (`dataclasses.fields(obj)`), as the catalog keeps them (`heki_kb::DeclaredFields`), the
    /// same way for each class the object read or passed may be ([`Self::classes`]).
    fn declared_fields(&self, kind: &InstKind) -> Option<Items> {
        let (project, kb) = (self.cx.project, self.cx.kb);
        let (classes, items) = match kind {
            InstKind::AttrLoad { obj, attr, .. } if kb.keeps_fields_in(attr) => {
                let classes = self.classes(*obj)?;
                let mut items = classes
                    .iter()
                    .map(|c| project.declared_fields_attr(c, attr, kb));
                let first = items.next()??;
                items
                    .all(|i| i == Some(first))
                    .then_some((classes, first))?
            }
            kind => {
                let (callee, _, args) = super::plain_callee(kind, |v| self.types.get(&v))?;
                let items = kb.function_fields(&callee.fqn())?;
                let [obj] = args else { return None };
                (self.classes(*obj)?, items)
            }
        };
        Some(match items {
            FieldItems::Keys => Items::Keys(classes),
            FieldItems::Names => Items::Fields(classes),
        })
    }

    /// The keys of the `TypedDict` `var` holds, sorted, when heki can list them all: those of
    /// its class, or of each class of a union ([`ProjectDecls::typed_dict_keys`]).
    fn declared_keys(&self, var: VarId) -> Option<Vec<String>> {
        let project = self.cx.project;
        let classes = Some(self.types.get(&var)?.instance_classes()).filter(|c| !c.is_empty())?;
        let mut keys = BTreeSet::new();
        for class in classes {
            keys.extend(project.typed_dict_keys(&project.canonical(class))?);
        }
        Some(keys.into_iter().collect())
    }

    /// The project classes (canonical) of the instance `var` holds: one, or each of a union.
    fn instances(&self, var: VarId) -> Option<Vec<String>> {
        use crate::resolver::Val;
        match self.types.get(&var)? {
            Val::Inst(class, _) => Some(vec![self.project_class(class)?]),
            Val::Union(classes) => classes.iter().map(|c| self.project_class(c)).collect(),
            _ => None,
        }
    }

    /// The project classes (canonical) of the value `var` holds, an instance or a class object
    /// (named, `cls`, `type(obj)`), or `obj.__class__` when reading it gives the class of the
    /// instance (`ProjectDecls::reads_own_class`).
    fn classes(&self, var: VarId) -> Option<Vec<String>> {
        let project = self.cx.project;
        if let Some(class) = self.types.get(&var).and_then(|v| v.class_object(project)) {
            return Some(vec![self.project_class(class)?]);
        }
        match self.def(var).map(|i| &i.kind) {
            Some(InstKind::AttrLoad { obj, attr, .. }) if attr == "__class__" => {
                let classes = self.instances(*obj)?;
                let kb = self.cx.kb;
                let asker = self.cx.asker();
                (classes
                    .iter()
                    .all(|c| project.reads_own_class(c, kb, asker)))
                .then_some(classes)
            }
            _ => self.instances(var),
        }
    }

    /// The canonical name of the project class `class`, unless it is a protocol, whose values
    /// need not derive from it.
    fn project_class(&self, class: &str) -> Option<String> {
        let project = self.cx.project;
        (project.is_project_class(class) && project.protocol(class).is_none())
            .then(|| project.canonical(class))
    }
}

/// What a generator expression yields, by its outermost iterable ([`Iterated::yielded`]).
enum Yielded {
    /// What the wrapper makes of the items of the iterable.
    Items(Wrapper),
    /// `(key, value)` pairs, each keyed by this string constant.
    PairsOf(String),
}

/// What a call around an iterable gives a loop over its result ([`Iterated::items`]).
#[derive(Debug, Clone, Copy)]
enum Wrapper {
    /// `ns.copy()`: a mapping with the same keys.
    Copy,
    /// `ns.items()`: its pairs.
    Pairs,
    /// `dict(...)` of such a mapping or its pairs: its keys.
    Dict,
    /// `keys`, `list`, `tuple`, `sorted`, or a generator: the same items in an iterable.
    Same,
    /// A generator of `(key, value)` pairs keyed by each item: string constants, or the keys of
    /// a mapping.
    Keyed,
}

impl Wrapper {
    fn apply(self, inner: Items) -> Option<Items> {
        match (self, inner) {
            (Self::Copy | Self::Dict, keys @ (Items::Keys(_) | Items::Named(_))) => Some(keys),
            (Self::Pairs, keys @ (Items::Keys(_) | Items::Named(_))) => {
                Some(Items::Pairs(Box::new(keys)))
            }
            (Self::Dict, Items::Pairs(keys)) => Some(match *keys {
                Items::Constants(names) => Items::Named(names),
                other => other,
            }),
            (Self::Same, keys @ (Items::Keys(_) | Items::Named(_))) => {
                Some(Items::KeySequence(Box::new(keys)))
            }
            (Self::Same, items) => Some(items),
            (Self::Keyed, Items::KeySequence(keys)) => Some(Items::Pairs(keys)),
            (Self::Keyed, keys @ (Items::Constants(_) | Items::Keys(_) | Items::Named(_))) => {
                Some(Items::Pairs(Box::new(keys)))
            }
            _ => None,
        }
    }
}

/// What the key `key` of a store into an object's attributes names (`obj.__dict__[key] = v`,
/// `setattr(obj, key, v)`, `vars(obj).setdefault(key, v)`): the one decision of the names those
/// stores make, for the types of the attributes and for the facts of the ownership contracts.
/// A string constant ([`TypeCtx::str_constant_with`]; `def` gives each variable's defining
/// instruction in the function of `f`, `types` the inferred values) names itself. A key a loop
/// takes from a display of string constants names one of them (a tuple, or a list or set nothing
/// changes, [`Iterated::holds_its_items`]); one it takes from the namespace
/// of an object (`for key in vars(src)`, `src.__dict__.keys()`, the first of each pair of
/// `src.__dict__.items()`, also through a copy, `list`, `tuple`, or `sorted`) names an attribute
/// that object has, and one it takes from the fields a class declares (`type(src).model_fields`
/// and its keys or pairs as for a namespace, the `name` of each of `dataclasses.fields(src)`)
/// names an attribute the class declares. One it takes from a `TypedDict` heki lists the keys of
/// (`for key, value in td.items()`, `for key in td`) names one of its keys. A key built at run
/// time names one with the constant text at its ends ([`built_name`]). Any other key may be any
/// name.
pub(crate) fn key_name<'i>(
    cx: &TypeCtx<'_>,
    f: &IrFunction,
    key: VarId,
    def: &dyn Fn(VarId) -> Option<&'i Inst>,
    types: &FxHashMap<VarId, crate::resolver::Val>,
) -> AttrName<'static> {
    let constant = |v: VarId| cx.str_constant_with(v, def, types);
    if let Some(name) = constant(key) {
        return AttrName::Named(Cow::Owned(name));
    }
    if let Some(names) = literal_param_names(f, key, def) {
        return AttrName::OneOf(names);
    }
    let loops = Iterated {
        cx,
        f,
        def,
        types,
        constant: &constant,
    };
    match loops.key_items(key) {
        Some(Items::Constants(names) | Items::Named(names)) => AttrName::OneOf(names),
        Some(Items::Keys(classes)) => AttrName::KeyOf(classes),
        Some(Items::Functions(of)) => AttrName::FunctionOf(of),
        _ => built_name(f, key, def, &constant),
    }
}

/// The string constants of the display a synchronous loop takes `key` from (`for name in ("a",
/// "b")`, or a list or set display nothing changes, as [`key_name`] reads it), with the variable
/// the loop's `IterNext` defines. A loop that runs out of items has taken every one of them.
pub(crate) fn loop_constant_names<'i>(
    cx: &TypeCtx<'_>,
    f: &IrFunction,
    key: VarId,
    def: &dyn Fn(VarId) -> Option<&'i Inst>,
    types: &FxHashMap<VarId, crate::resolver::Val>,
) -> Option<(VarId, Vec<String>)> {
    let constant = |v: VarId| cx.str_constant_with(v, def, types);
    let loops = Iterated {
        cx,
        f,
        def,
        types,
        constant: &constant,
    };
    let InstKind::IterNext {
        dst,
        is_async: false,
        ..
    } = loops.def(key)?.kind
    else {
        return None;
    };
    match loops.loop_items(key)? {
        Items::Constants(names) => Some((dst, names)),
        _ => None,
    }
}

/// The strings the parameter `key` holds (through copies) may be when its annotation is a
/// `Literal` of strings (`key: Literal["a", "b"]`): the names the callers may pass.
fn literal_param_names<'i>(
    f: &IrFunction,
    mut key: VarId,
    def: &dyn Fn(VarId) -> Option<&'i Inst>,
) -> Option<Vec<String>> {
    for _ in 0..16 {
        match def(key).map(|i| &i.kind) {
            Some(InstKind::Copy { src, .. }) => key = *src,
            Some(_) => return None,
            None => break,
        }
    }
    let param = &f.params[usize::from(super::binding::own_param(f, key)?)];
    super::literal_strings(param.annotation.as_deref()?)
}

/// Which end of a string [`built_end`] reads.
#[derive(Clone, Copy, PartialEq, Eq)]
enum End {
    Head,
    Tail,
}

/// What the string `key` built at run time names ([`AttrName::Built`]): one starting and ending
/// with the constant text [`built_end`] finds at each end, any name when both are empty. A walk
/// that reads all of the text gives it as the head alone, so the two ends never overlap
/// (`"__" + "set" + "attr__"` starts with `__setattr__`). `constant` gives the string constant a
/// variable holds.
fn built_name<'i>(
    f: &IrFunction,
    key: VarId,
    def: &dyn Fn(VarId) -> Option<&'i Inst>,
    constant: &dyn Fn(VarId) -> Option<String>,
) -> AttrName<'static> {
    let (mut head, whole) = built_end(f, key, End::Head, def, constant);
    let mut tail = String::new();
    if !whole {
        match built_end(f, key, End::Tail, def, constant) {
            (text, true) => head = text,
            (text, false) => tail = text,
        }
    }
    match head.is_empty() && tail.is_empty() {
        true => AttrName::Unknown,
        false => AttrName::Built { head, tail },
    }
}

/// The constant text the string `v` starts (`end`) or ends with, through copies, and whether it
/// is all of its text. An f-string has its literal text before its first and after its last
/// replacement field (`IrFunction::str_head`, `IrFunction::str_tail`); `a + b` starts as `a`
/// does, followed by how `b` starts when `a` is a constant, and ends likewise; a `%` or
/// `.format()` of a constant template has the template's text before its first and after its
/// last field ([`template_ends`]). Nothing is known of the ends of any other value, nor past
/// [`BUILT_STEPS`] steps.
fn built_end<'i>(
    f: &IrFunction,
    mut v: VarId,
    end: End,
    def: &dyn Fn(VarId) -> Option<&'i Inst>,
    constant: &dyn Fn(VarId) -> Option<String>,
) -> (String, bool) {
    // The pieces from the end inwards.
    let mut pieces: Vec<String> = Vec::new();
    let joined = |mut pieces: Vec<String>| {
        if end == End::Tail {
            pieces.reverse();
        }
        pieces.concat()
    };
    let mut whole = true;
    for _ in 0..BUILT_STEPS {
        if let Some(text) = constant(v) {
            pieces.push(text);
            return (joined(pieces), whole);
        }
        let Some(inst) = def(v) else { break };
        let template = |template: VarId, format: bool| {
            let (head, tail, whole) = template_ends(&constant(template)?, format);
            Some((if end == End::Head { head } else { tail }, whole))
        };
        let last = match &inst.kind {
            InstKind::Copy { src, .. } => {
                v = *src;
                continue;
            }
            InstKind::BinOp {
                op: BinOpKind::Add,
                lhs,
                rhs,
                in_place: false,
                ..
            } => {
                let (near, far) = match end {
                    End::Head => (*lhs, *rhs),
                    End::Tail => (*rhs, *lhs),
                };
                match constant(near) {
                    Some(text) => {
                        pieces.push(text);
                        v = far;
                    }
                    None => {
                        whole = false;
                        v = near;
                    }
                }
                continue;
            }
            InstKind::BuildString { parts, .. } => Some((
                match end {
                    End::Head => f.str_head(v).unwrap_or_default().to_owned(),
                    End::Tail => f.str_tail(v).to_owned(),
                },
                parts.is_empty(),
            )),
            InstKind::BinOp {
                op: BinOpKind::Mod,
                lhs,
                in_place: false,
                ..
            } => template(*lhs, false),
            InstKind::MethodCall { recv, method, .. } if method == "format" => {
                template(*recv, true)
            }
            _ => None,
        };
        let Some((text, all)) = last else { break };
        pieces.push(text);
        return (joined(pieces), whole && all);
    }
    (joined(pieces), false)
}

/// The methods Python calls with a class as the first argument although no decorator says so:
/// the implicit class methods, and `__new__`.
pub(crate) const CLASS_FIRST_METHODS: &[&str] =
    &["__init_subclass__", "__class_getitem__", "__new__"];

/// Most steps [`built_end`] takes through copies and `+` operands from one name.
const BUILT_STEPS: usize = 16;

/// The literal text of a `%` template (`format`: false) or of a `str.format()` one before its
/// first and after its last field, and whether it has none. A doubled `%%`, `{{`, or `}}` is the
/// character itself. Formatting with a malformed template (a lone `}`, a `%` ending it) raises,
/// so what such a template gives here is never stored.
fn template_ends(template: &str, format: bool) -> (String, String, bool) {
    let special: &[char] = if format { &['{', '}'] } else { &['%'] };
    let mut chars = template.chars().peekable();
    let (mut head, mut text) = (None, String::new());
    while let Some(c) = chars.next() {
        if !special.contains(&c) || chars.next_if_eq(&c).is_some() || c == '}' {
            text.push(c);
            continue;
        }
        if format {
            // A field may nest fields in its format specification.
            skip_nested(&mut chars, '{', '}');
        } else {
            // A mapping key, flags, width, precision, and a length modifier, then the conversion.
            if chars.next_if_eq(&'(').is_some() {
                skip_nested(&mut chars, '(', ')');
            }
            while chars
                .next_if(|c| c.is_ascii_digit() || "#- +*.hlL".contains(*c))
                .is_some()
            {}
            chars.next();
        }
        head.get_or_insert(std::mem::take(&mut text));
    }
    match head {
        Some(head) => (head, text, false),
        None => (text.clone(), text, true),
    }
}

/// Skip what `chars` holds up to the `close` matching an `open` just read.
fn skip_nested(chars: &mut std::iter::Peekable<std::str::Chars<'_>>, open: char, close: char) {
    let mut depth = 1;
    while depth > 0
        && let Some(c) = chars.next()
    {
        depth = depth + usize::from(c == open) - usize::from(c == close);
    }
}

/// What the keys of `other` name, stored by `ns.update(other)` (as for [`key_name`]): those of
/// the namespace of an object, of its copy, or of its `items()`, name attributes that object
/// has, and those of the fields a class declares attributes the class declares
/// ([`AttrName::KeyOf`]); those of the pairs a generator makes of string constants, and those of
/// a `TypedDict` heki lists the keys of, name these ([`AttrName::OneOf`]); any others may be any
/// names.
pub(crate) fn update_keys<'i>(
    cx: &TypeCtx<'_>,
    f: &IrFunction,
    other: VarId,
    def: &dyn Fn(VarId) -> Option<&'i Inst>,
    types: &FxHashMap<VarId, crate::resolver::Val>,
) -> AttrName<'static> {
    let constant = |v: VarId| cx.str_constant_with(v, def, types);
    let loops = Iterated {
        cx,
        f,
        def,
        types,
        constant: &constant,
    };
    // A mapping gives its keys, pairs the keys they hold; strings are no pairs
    // (`ns.update(["ab"])` stores `a`).
    let keys = match loops.items(other) {
        Some(Items::Pairs(keys)) => Some(*keys),
        Some(keys @ (Items::Keys(_) | Items::Named(_))) => Some(keys),
        _ => None,
    };
    match keys {
        Some(Items::Keys(classes)) => AttrName::KeyOf(classes),
        Some(Items::Constants(names) | Items::Named(names)) => AttrName::OneOf(names),
        _ => AttrName::Unknown,
    }
}

/// Whether `inst` is the integer constant `n`.
fn is_int(inst: Option<&Inst>, n: i64) -> bool {
    matches!(
        inst.map(|i| &i.kind),
        Some(InstKind::Const {
            literal: heki_ir::ConstLiteral::Int(k),
            ..
        }) if *k == n
    )
}

/// An operation on the attributes of an object, however it is spelled.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum AttrOp<'f> {
    /// A store of `value` in the attribute `name` of `obj`: `obj.attr = v`,
    /// `setattr(obj, name, v)`, `object.__setattr__(obj, name, v)`, `obj.__setattr__(name, v)`
    /// (`super().__setattr__(name, v)`), also through an alias of the builtin or its module
    /// (`builtins.setattr(obj, name, v)`). Replacing the namespace or the class
    /// (`obj.__dict__ = state`, `obj.__class__ = C`, or either through `setattr`) stores every
    /// attribute (`AttrName::Unknown`).
    Store {
        obj: VarId,
        name: AttrName<'f>,
        value: VarId,
        /// The store runs the `__setattr__` of the instance's class (a plain store, `setattr`,
        /// `obj.__setattr__(name, v)`), which a frozen dataclass or a named tuple makes raise;
        /// `object.__setattr__(obj, name, v)` and `Cls.__setattr__(obj, name, v)` get past it.
        guarded: Guard,
    },
    /// A deletion: `del obj.attr`, `delattr(obj, name)`, `object.__delattr__(obj, name)`,
    /// `obj.__delattr__(name)`.
    Delete { obj: VarId, name: AttrName<'f> },
    /// A load of the namespace of `obj` into `dst` ([`super::namespace_load`]).
    Namespace { dst: VarId, obj: VarId },
}

/// What `kind` does to the attributes of an object: the one recognition of the stores and
/// deletions of attributes through every spelling. `val` gives what a variable holds (the
/// builtins by their symbol, as call resolution names them); `named` the name a variable
/// holding an attribute name names ([`key_name`]). A method `__setattr__` or `__delattr__`
/// takes the object first when called on a class (`object.__setattr__(obj, name, v)`), as its
/// number of arguments tells.
pub(crate) fn attr_op<'f, 'v>(
    kind: &'f InstKind,
    val: impl Fn(VarId) -> Option<&'v crate::resolver::Val>,
    named: impl Fn(VarId) -> AttrName<'static>,
) -> Option<AttrOp<'f>> {
    let stored = |v: VarId| replacing_all(named(v));
    const ATTR_BUILTINS: &[&str] = &[
        "builtins.setattr",
        "builtins.object.__setattr__",
        "builtins.delattr",
        "builtins.object.__delattr__",
    ];
    match super::plain_call(kind, ATTR_BUILTINS, &val) {
        Some((
            symbol @ ("builtins.setattr" | "builtins.object.__setattr__"),
            _,
            [obj, n, value],
        )) => {
            let guarded = if symbol == "builtins.setattr" {
                Guard::Runs
            } else {
                Guard::Skipped
            };
            return Some(AttrOp::Store {
                obj: *obj,
                name: stored(*n),
                value: *value,
                guarded,
            });
        }
        Some(("builtins.delattr" | "builtins.object.__delattr__", _, [obj, n])) => {
            return Some(AttrOp::Delete {
                obj: *obj,
                name: named(*n),
            });
        }
        _ => {}
    }
    match kind {
        InstKind::AttrStore { obj, attr, value } => Some(AttrOp::Store {
            obj: *obj,
            name: replacing_all(AttrName::Named(Cow::Borrowed(attr.as_str()))),
            value: *value,
            guarded: Guard::Runs,
        }),
        InstKind::AttrDelete { obj, attr } => Some(AttrOp::Delete {
            obj: *obj,
            name: AttrName::Named(Cow::Borrowed(attr.as_str())),
        }),
        InstKind::MethodCall {
            recv,
            method,
            args,
            kwargs,
            star_from: None,
            ..
        } if kwargs.is_empty() => match (method.as_str(), args.as_slice()) {
            ("__setattr__", [n, value]) => Some(AttrOp::Store {
                obj: *recv,
                name: stored(*n),
                value: *value,
                guarded: Guard::Runs,
            }),
            ("__setattr__", [obj, n, value]) => Some(AttrOp::Store {
                obj: *obj,
                name: stored(*n),
                value: *value,
                guarded: Guard::Skipped,
            }),
            ("__delattr__", [n]) => Some(AttrOp::Delete {
                obj: *recv,
                name: named(*n),
            }),
            ("__delattr__", [obj, n]) => Some(AttrOp::Delete {
                obj: *obj,
                name: named(*n),
            }),
            _ => namespace_op_load(kind, &val),
        },
        _ => namespace_op_load(kind, &val),
    }
}

/// Whether a store runs the `__setattr__` of the instance's class ([`AttrOp::Store`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Guard {
    Runs,
    Skipped,
}

/// What [`Classifier::unnamed`] records: a store, and whether it gets past the instance's
/// `__setattr__`, or a deletion.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Unnamed {
    Store(Guard),
    /// A write through a namespace (`vars(obj)[key] = v`), which runs no `__setattr__`.
    Namespace,
    /// A namespace other code gets (`eval(source, vars(obj))`, `{**vars(obj)}`), which may write
    /// through it.
    NamespaceHandedOn,
    Delete,
}

/// The name a store binds: one replacing the namespace or the class (`__dict__`, `__class__`)
/// stores every attribute, whichever spelling stores it.
fn replacing_all(name: AttrName<'_>) -> AttrName<'_> {
    let replaces = |n: &str| n == "__dict__" || n == "__class__";
    match name {
        AttrName::Named(n) if replaces(&n) => AttrName::Unknown,
        AttrName::OneOf(names) if names.iter().any(|n| replaces(n)) => AttrName::Unknown,
        name => name,
    }
}

fn namespace_op_load<'f, 'v>(
    kind: &InstKind,
    val: &impl Fn(VarId) -> Option<&'v crate::resolver::Val>,
) -> Option<AttrOp<'f>> {
    let (dst, obj) = super::namespace_load(kind, val)?;
    Some(AttrOp::Namespace { dst, obj })
}

/// What an operation reading a namespace does to the attributes it holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum NamespaceOp<'f> {
    /// Reads, formats, or compares it.
    Reads,
    /// Stores `value` under a key: `ns[key] = v`, `ns.setdefault(key, v)`, `ns.__setitem__`.
    Stores {
        name: AttrName<'static>,
        value: VarId,
    },
    /// Stores the keywords of `ns.update(a=v)` (`None`: a `**` unpacking).
    Updates(&'f [(Option<String>, VarId)]),
    /// Removes the attribute under a key: `del ns[key]`, `ns.pop(key)`.
    Removes(AttrName<'static>),
    /// Removes every attribute: `ns.clear()`, `ns.popitem()`.
    RemovesAll,
    /// Stores attributes heki cannot name, the items of `value` when one is known
    /// (`ns.update(other)`).
    StoresAny { value: Option<VarId> },
    /// Hands the namespace on (passed, stored, operated on): anything may happen to it.
    HandsOn,
}

/// The variables of `f` holding the object `v` holds, through copies and phis, `v` included.
fn holding(
    budget: &Budget,
    f: &IrFunction,
    shape: &FnShape<'_>,
    v: VarId,
) -> Answer<FxHashSet<VarId>> {
    let mut held: FxHashSet<VarId> = FxHashSet::default();
    let next = |v: VarId, out: &mut Vec<VarId>| {
        for u in shape.readers(v) {
            match *u {
                Use::Phi(b, i) => out.push(f.blocks[b.0 as usize].phis[i as usize].dst),
                Use::Inst(b, i) => {
                    let kind = &f.blocks[b.0 as usize].insts[i as usize].kind;
                    if let InstKind::Copy { dst, .. } = kind {
                        out.push(*dst);
                    }
                }
                Use::Terminator(_) => {}
            }
        }
    };
    let walked = reach(budget, [v], next, |v| {
        held.insert(v);
        Visit::<()>::Expand
    });
    walked.map(|_| held)
}

/// The names and the values `ns.update(other)` stores where `other` is a dict display
/// written in the call (`ns.update({"host": host})`), which no code changes before it, whose
/// keys are string literals: those of `ns.update(host=host)`.
fn display_entries(shape: &FnShape<'_>, other: VarId) -> Option<Vec<(String, VarId)>> {
    let InstKind::DictLiteral { entries, .. } = &shape.inst(other)?.kind else {
        return None;
    };
    (entries.iter())
        .map(|entry| match entry {
            heki_ir::DictEntry::KeyValue { key, value, .. } => {
                Some((shape.str_const(*key)?.to_owned(), *value))
            }
            heki_ir::DictEntry::Unpack { .. } => None,
        })
        .collect()
}

/// The keys and values `config.update(other)` stores where the call writes them out: those of a
/// dict display ([`display_entries`]), or the keywords of `dict(...)` or `ConfigDict(...)`.
fn config_entries(shape: &FnShape<'_>, other: VarId) -> Option<Vec<(String, VarId)>> {
    match &shape.inst(other)?.kind {
        InstKind::Call {
            callee,
            args,
            kwargs,
            ..
        } if args.is_empty()
            && matches!(callee.rsplit('.').next(), Some("dict" | "ConfigDict")) =>
        {
            let entry = |(key, value): &(Option<String>, VarId)| Some((key.clone()?, *value));
            kwargs.iter().map(entry).collect()
        }
        _ => display_entries(shape, other),
    }
}

/// Whether `kind`, which reads a frozen model's configuration held by `held`, may change what
/// the configuration says of `frozen`, `None` where it hands the configuration on: a change in
/// place ([`namespace_op`]) under a key `frozen` takes for that one, `key` naming the key a
/// variable holds and `keys` those of a mapping. A use that only reads it ([`only_reads`]) changes
/// nothing. A store of `True` leaves the model frozen, and so does a `setdefault`, which finds the
/// key there.
fn thaws(
    shape: &FnShape<'_>,
    kind: &InstKind,
    held: &FxHashSet<VarId>,
    key: impl Fn(VarId) -> AttrName<'static>,
    keys: impl Fn(VarId) -> AttrName<'static>,
    frozen: impl Fn(&AttrName<'_>) -> bool,
) -> Option<bool> {
    let named = |name: &str| frozen(&AttrName::Named(Cow::Borrowed(name)));
    let opens = |value: VarId| shape.bool_const(value) != Some(true);
    let stores = |other: VarId| match config_entries(shape, other) {
        Some(entries) => entries.iter().any(|(k, v)| named(k) && opens(*v)),
        None => frozen(&keys(other)),
    };
    Some(match namespace_op(kind, held, key) {
        NamespaceOp::Reads => false,
        NamespaceOp::Stores { name, value } => {
            let keeps =
                matches!(kind, InstKind::MethodCall { method, .. } if method == "setdefault");
            !keeps && frozen(&name) && opens(value)
        }
        NamespaceOp::Removes(name) => frozen(&name),
        NamespaceOp::RemovesAll | NamespaceOp::StoresAny { value: None } => {
            frozen(&AttrName::Unknown)
        }
        NamespaceOp::Updates(keywords) => keywords.iter().any(|(keyword, value)| {
            (keyword.as_deref())
                .map_or_else(|| frozen(&keys(*value)), |k| named(k) && opens(*value))
        }),
        NamespaceOp::StoresAny { value: Some(other) } => stores(other),
        NamespaceOp::HandsOn => match kind {
            // `config |= other` changes it, `config | other` makes a new one.
            InstKind::BinOp {
                in_place, lhs, rhs, ..
            } => *in_place && held.contains(lhs) && stores(*rhs),
            _ if only_reads(kind, held) => false,
            _ => return None,
        },
    })
}

/// Whether `kind`, which uses a mapping held by `held` otherwise than through one of its methods
/// or items, only reads it there: it iterates the keys, unpacks the items, or gives it to a
/// builtin that keeps no reference to it (`dict(config)`, `len(config)`). A generator expression
/// may read it too: its body holds no statement.
fn only_reads(kind: &InstKind, held: &FxHashSet<VarId>) -> bool {
    let given = |kwargs: &[(Option<String>, VarId)]| {
        (kwargs.iter()).any(|(name, v)| name.is_some() && held.contains(v))
    };
    match kind {
        InstKind::MakeIter { .. } | InstKind::UnaryOp { .. } => true,
        _ if kind.comprehension_operands().is_some() => true,
        InstKind::DictLiteral { entries, .. } => !entries.iter().any(|entry| {
            matches!(entry, heki_ir::DictEntry::KeyValue { value, .. } if held.contains(value))
        }),
        InstKind::Call {
            callee,
            args,
            kwargs,
            ..
        } => {
            let kept = !heki_ir::is_read_only_builtin(callee);
            !given(kwargs) && !(kept && args.iter().any(|a| held.contains(a)))
        }
        InstKind::MethodCall { args, kwargs, .. } => {
            !given(kwargs) && !args.iter().any(|a| held.contains(a))
        }
        _ => false,
    }
}

/// Whether an instruction of `f` that uses the configuration its variables `held` hold may change
/// it, as `changes` says. A `return` of it counts as a read: such a function is an accessor.
fn may_change(
    f: &IrFunction,
    shape: &FnShape<'_>,
    held: &FxHashSet<VarId>,
    changes: impl Fn(&InstKind) -> bool,
) -> bool {
    (held.iter().flat_map(|v| shape.readers(*v))).any(|u| match *u {
        Use::Inst(b, i) => changes(&f.block(b).insts[i as usize].kind),
        Use::Terminator(_) | Use::Phi(..) => false,
    })
}

/// [`super::FunctionDecl::thaws_params`] of `f`, whose shape is `shape`: the parameters whose
/// value, read as a model's configuration, `f` may change under the key `frozen` ([`thaws`]) or
/// hands on otherwise than by returning it.
pub(super) fn thaws_params(f: &IrFunction, shape: &FnShape<'_>) -> u64 {
    let budget = Budget::of_function("configurations handed to a function", f);
    let key = |v: VarId| match shape.str_const(v) {
        Some(name) => AttrName::Named(Cow::Owned(name.to_owned())),
        None => AttrName::Unknown,
    };
    let changes = |param: VarId| {
        let changed = |held: FxHashSet<VarId>| {
            may_change(f, shape, &held, |kind| {
                let any = |_| AttrName::Unknown;
                thaws(shape, kind, &held, key, any, |name| name.may_be("frozen")).unwrap_or(true)
            })
        };
        holding(&budget, f, shape, param)
            .map(changed)
            .open_means(true)
    };
    (f.params.iter().take(64).enumerate())
        .filter(|(_, p)| changes(p.var))
        .fold(0, |mask, (k, _)| mask | 1u64 << k)
}

/// The methods of a namespace that store nothing in it.
const NAMESPACE_READS: &[&str] = &[
    "get",
    "keys",
    "values",
    "items",
    "copy",
    "__contains__",
    "__getitem__",
    "__len__",
    "__iter__",
];

/// What the instruction `kind`, which reads a namespace held by the variables `ns`, does
/// through it (`named` as for [`attr_op`]).
pub(crate) fn namespace_op<'f>(
    kind: &'f InstKind,
    ns: &FxHashSet<VarId>,
    named: impl Fn(VarId) -> AttrName<'static>,
) -> NamespaceOp<'f> {
    match kind {
        InstKind::Copy { .. }
        | InstKind::Compare { .. }
        | InstKind::Convert { .. }
        | InstKind::Format { .. }
        | InstKind::BuildString { .. } => NamespaceOp::Reads,
        InstKind::SubscriptLoad { obj, index, .. } if ns.contains(obj) && !ns.contains(index) => {
            NamespaceOp::Reads
        }
        InstKind::SubscriptDelete { obj, index, .. } if ns.contains(obj) && !ns.contains(index) => {
            NamespaceOp::Removes(named(*index))
        }
        InstKind::SubscriptStore {
            obj, index, value, ..
        } if ns.contains(obj) && !ns.contains(value) && !ns.contains(index) => {
            NamespaceOp::Stores {
                name: named(*index),
                value: *value,
            }
        }
        InstKind::MethodCall {
            recv,
            method,
            args,
            kwargs,
            ..
        } if ns.contains(recv)
            && !args.iter().any(|a| ns.contains(a))
            && !kwargs.iter().any(|(_, v)| ns.contains(v)) =>
        {
            match (method.as_str(), args.as_slice(), kwargs.is_empty()) {
                ("setdefault" | "__setitem__", [key, value], true) => NamespaceOp::Stores {
                    name: named(*key),
                    value: *value,
                },
                // A default of `None`, on which every call raises.
                ("setdefault", [_], true) => NamespaceOp::Reads,
                ("update", [], false) => NamespaceOp::Updates(kwargs),
                ("update", [other], true) => NamespaceOp::StoresAny {
                    value: Some(*other),
                },
                ("pop" | "__delitem__", [key, ..], true) => NamespaceOp::Removes(named(*key)),
                ("clear" | "popitem", [], true) => NamespaceOp::RemovesAll,
                (m, _, true) if NAMESPACE_READS.contains(&m) => NamespaceOp::Reads,
                _ => NamespaceOp::StoresAny { value: None },
            }
        }
        _ => NamespaceOp::HandsOn,
    }
}

/// The stores of one function, with its inferred types.
struct Classifier<'c, 'f> {
    cx: &'c TypeCtx<'c>,
    decls: &'c ModuleDecls,
    s: &'c StoringFn<'f>,
    types: StoreTypes<'c>,
    /// The inferred values: the callees, and the string constants naming attributes.
    vals: FxHashMap<VarId, crate::resolver::Val>,
    declared: &'c dyn Fn(&str) -> Option<Ty>,
    unfixed: &'c Unfixed<'c>,
    budget: Budget,
    walks: Walks,
    /// The answers of [`Self::may_be_handed`] by value: many stores of one value walk it once.
    handed: RefCell<FxHashMap<VarId, bool>>,
    /// The values [`Self::hands_on`] reads, where the types tell some container.
    handed_vars: OnceCell<Option<FxHashSet<VarId>>>,
    /// The values [`Self::container_waits`] reads: the arguments of the methods called on a
    /// receiver whose type waits.
    given_waiting: OnceCell<FxHashSet<VarId>>,
}

/// The types the classifier reads: those inferred, but that of `receivers` for what one of them
/// holds ([`Classifier::by_own_names`]). The value a store binds keeps its own
/// ([`Inferred::stored`]).
struct StoreTypes<'c> {
    inferred: &'c Inferred,
    receivers: FxHashMap<VarId, Ty>,
}

impl std::ops::Deref for StoreTypes<'_> {
    type Target = Inferred;

    fn deref(&self) -> &Inferred {
        self.inferred
    }
}

impl StoreTypes<'_> {
    fn ty(&self, v: VarId) -> Option<&Ty> {
        (self.receivers.get(&v)).or_else(|| Inferred::ty(self.inferred, v))
    }
}

impl<'c, 'f> Classifier<'c, 'f> {
    fn new(
        cx: &'c TypeCtx<'c>,
        decls: &'c ModuleDecls,
        s: &'c StoringFn<'f>,
        types: &'c Inferred,
        declared: &'c dyn Fn(&str) -> Option<Ty>,
        unfixed: &'c Unfixed<'c>,
    ) -> Self {
        Self {
            cx,
            decls,
            s,
            types: StoreTypes {
                inferred: types,
                receivers: FxHashMap::default(),
            },
            vals: types.vals(),
            declared,
            unfixed,
            budget: Budget::of_function("store targets", s.f),
            walks: Walks::of(s.f),
            handed: RefCell::default(),
            handed_vars: OnceCell::new(),
            given_waiting: OnceCell::new(),
        }
    }

    /// This classifier reading what the function names by the own name of a project root that is
    /// a package as the project's ([`TypeCtx::stored_by_own_name`]), which inference takes for a
    /// library's: what it stores there is stored in the project too. `None` when the function
    /// names nothing so.
    fn by_own_names(&self) -> Option<Self> {
        self.cx.root?;
        let own = |name: &str| self.cx.stored_by_own_name(name);
        let receivers: FxHashMap<VarId, Ty> = (self.types.typed())
            .filter_map(|(v, t)| Some((v, t.renamed(&own)?)))
            .collect();
        (!receivers.is_empty()).then(|| Self {
            types: StoreTypes {
                receivers,
                ..self.types
            },
            vals: self.vals.clone(),
            budget: Budget::of_function("store targets by the root's name", self.s.f),
            walks: Walks::of(self.s.f),
            handed: RefCell::default(),
            handed_vars: OnceCell::new(),
            given_waiting: OnceCell::new(),
            ..*self
        })
    }

    /// Join the function's stores into the module's (`own`) and into what the module stores
    /// into other modules (`foreign`). Whether some of its stores wait for a receiver's type
    /// ([`Self::waits`]): they join nothing ([`Self::classify_waiting`]).
    fn classify(&self, own: &mut Joins, foreign: &mut Foreign) -> bool {
        if let Some(by_own_names) = self.by_own_names() {
            by_own_names.join_stores(own, foreign);
        }
        self.join_stores(own, foreign)
    }

    /// [`Self::classify`] for the receivers as this classifier reads them.
    fn join_stores(&self, own: &mut Joins, foreign: &mut Foreign) -> bool {
        let f = self.s.f;
        let mut waiting = false;
        let mut out = Sink { own, foreign };
        let mut namespaces: Vec<(VarId, VarId)> = Vec::new();
        // The mappings whose item `"__all__"` it binds, and those whose item it changes.
        let (mut bound, mut changed) = (Vec::new(), Vec::new());
        // The mappings and the objects whose `__all__`, read by its name, it hands on.
        let mut handed: Vec<VarId> = Vec::new();
        let blocks = f.blocks.iter();
        for (block, inst) in blocks.flat_map(|b| b.insts.iter().map(move |inst| (b.id, inst))) {
            if let InstKind::StoreGlobal { name, value } = &inst.kind {
                let target = StoreTarget::Global(name.clone());
                let loads_it = |k: &InstKind| matches!(k, InstKind::LoadGlobal { name: n, .. } | InstKind::LoadName { name: n, .. } if n == name);
                if self.in_place(*value, loads_it) {
                    out.own.in_place.insert(target);
                    continue;
                }
                let rebinds = self.unfixed.rebinds(self.s, block, inst, name);
                self.unfollowed_value(out.foreign, name, *value);
                let value = self.global_value(name, *value, rebinds);
                let value = value.as_ref().map(Option::as_ref);
                out.own.store(target, f.is_module_body, value);
                continue;
            }
            if let InstKind::Call {
                callee_var: Some(callee),
                args,
                kwargs,
                star_from,
                ..
            } = &inst.kind
            {
                let callees = match self.types.ty(*callee) {
                    Some(Ty::Ref(fqn)) => std::slice::from_ref(fqn),
                    Some(Ty::OneOf(fqns)) => &fqns[..],
                    _ => &[],
                };
                self.hand_objects(&mut out, callees, args, kwargs, *star_from);
                let classes = match self.known_class_objects(*callee) {
                    true => self.class_objects(*callee),
                    false => Vec::new(),
                };
                self.constructed_state(&mut out, classes, args, kwargs, *star_from);
            }
            if let InstKind::MethodCall {
                recv,
                method,
                args,
                kwargs,
                star_from,
                ..
            } = &inst.kind
            {
                self.receiver_state(&mut out, (*recv, method), args, kwargs, *star_from);
                if let Some(Ty::Ref(m)) = self.types.ty(*recv)
                    && self.cx.project.module(m).is_some()
                {
                    let callee = format!("{m}.{method}");
                    self.hand_objects(&mut out, &[callee], args, kwargs, *star_from);
                }
                // `clients.Local(transport=...)` calls a class its module holds.
                let classes = self.module_class(*recv, method).into_iter().collect();
                self.constructed_state(&mut out, classes, args, kwargs, *star_from);
            }
            bound.extend(all_item_store(self.cx, &self.s.shape, &inst.kind));
            let op = attr_op(&inst.kind, |v| self.vals.get(&v), |v| self.key_name(v));
            if let Some(AttrOp::Store { obj, name, .. }) = &op {
                if self.waits(*obj, name) {
                    waiting = true;
                    continue;
                }
                self.on_class(&mut out, *obj, name, inst.span);
                let any = matches!(name, AttrName::FunctionOf(_) | AttrName::Unknown);
                let tested = any.then(|| self.tested(inst)).flatten();
                self.tied(out.foreign, *obj, tested.as_ref().unwrap_or(name));
            }
            // A store giving the method's `self` a new subclass of its own class binds the names
            // its namespace binds on that class, which the class's facts keep
            // (`ClassDecl::own_class_swaps`): it stores no attribute of the instance.
            if let InstKind::AttrStore { obj, attr, value } = &inst.kind
                && (self.s.selfs.as_ref()).is_some_and(|(_, selfs)| selfs.contains(obj))
                && own_class_swap(self.cx.module, &self.s.shape, *obj, attr, *value).is_some()
            {
                continue;
            }
            // `super().__setstate__(d)` hands `d` to a base's restore, which stores its items in
            // the instance: a restore of the state when `d` holds it, otherwise names heki
            // cannot read (a dict built in the method).
            if let InstKind::MethodCall {
                recv, method, args, ..
            } = &inst.kind
                && method == "__setstate__"
                && self.s.state.is_some()
                && args.len() == 1
                && self.is_super(*recv)
            {
                let this = f.params[0].var;
                self.unnamed(
                    &mut out,
                    this,
                    Some(args[0]),
                    &AttrName::Unknown,
                    Unnamed::Namespace,
                );
            }
            match op {
                Some(AttrOp::Store {
                    obj,
                    name: AttrName::Named(attr),
                    value,
                    guarded,
                }) => self.named_or_in_place(&mut out, obj, &attr, value, guarded),
                Some(AttrOp::Store {
                    obj,
                    name: AttrName::OneOf(names),
                    value,
                    guarded,
                }) => {
                    for attr in &names {
                        self.named(&mut out, obj, attr, value, guarded);
                    }
                }
                Some(AttrOp::Store {
                    obj,
                    name,
                    value,
                    guarded,
                }) => self.unnamed(&mut out, obj, Some(value), &name, Unnamed::Store(guarded)),
                Some(AttrOp::Namespace { dst, obj }) => namespaces.push((dst, obj)),
                Some(AttrOp::Delete { obj, name }) => self.deleted(&mut out, obj, &name),
                None => {}
            }
        }
        for (ns, obj) in namespaces {
            self.namespace(&mut out, ns, obj);
        }
        let budget = Budget::of_function("store additions", f);
        let additions: Closure<VarId, Added> = Closure::new();
        for load in &self.s.changed {
            if let LoadOf::Attr(model, MODEL_CONFIG) = load.of {
                self.thaws_config(&mut out, model, load.dst);
            }
            if let LoadOf::Attr(obj, attr) = load.of
                && load.inner == 0
            {
                let waits = self.type_waits(obj);
                waiting |= waits && keeping_delegates_in(attr).next().is_some();
                if !waits {
                    self.changes_delegates(out.foreign, obj, attr);
                }
            }
            if load.handed_on {
                if self.container_waits(load.dst) || self.receiver_waits(load) {
                    waiting = true;
                    continue;
                }
                match load.of {
                    LoadOf::Listing(all) if self.hands_on(load.dst) => {
                        handed.extend(all.of.iter().chain(all.args));
                    }
                    _ => self.handed_on(&mut out, load),
                }
                continue;
            }
            if let LoadOf::Listing(all) = load.of {
                changed.extend(all.of.iter().chain(all.args));
            }
            waiting |= self.receiver_waits(load);
            let added = self.added_to(&budget, &additions, load.dst);
            self.changed_in_place(&mut out, load, &added);
        }
        // Binding the item in a copy of a namespace leaves the module's own.
        self.changes_all_items(&mut out, &bound, Copies::AreData);
        self.changes_all_items(&mut out, &changed, Copies::Followed);
        self.hands_lists(&mut out, &handed);
        self.hands_namespaces(&mut out);
        waiting
    }

    /// What the function's changes in place of the object `v` add to it: what heki cannot type
    /// past the budget, or when it cannot list the changes.
    fn added_to(&self, budget: &Budget, kept: &Closure<VarId, Added>, v: VarId) -> Rc<Added> {
        let added = self.s.changes.as_ref().and_then(|changes| {
            let aliases = |v, out: &mut Vec<VarId>| {
                out.extend(changes.aliased_by.get(&v).into_iter().flatten());
            };
            kept.ask(budget, v, |v| self.added_by(changes, v), aliases)
        });
        added.open_means(Rc::new(Added::unknown()))
    }

    /// Joins the stores [`Self::classify`] leaves waiting, whose receivers the function's last
    /// inference types as no value: each is one through a receiver of no class.
    fn classify_waiting(&self, foreign: &mut Foreign) {
        // A receiver of no class holds no instance of a class of the module.
        let own = &mut Joins::default();
        let mut out = Sink { own, foreign };
        let budget = Budget::of_function("waiting store additions", self.s.f);
        let additions = Closure::new();
        for inst in insts(self.s.f) {
            let op = attr_op(&inst.kind, |v| self.vals.get(&v), |v| self.key_name(v));
            if let Some(AttrOp::Store {
                obj,
                name: name @ AttrName::Named(attr),
                value,
                guarded,
            }) = &op
                && self.waits(*obj, name)
            {
                self.on_class(&mut out, *obj, name, inst.span);
                self.tied(out.foreign, *obj, name);
                self.named_or_in_place(&mut out, *obj, attr, *value, *guarded);
            }
        }
        for load in &self.s.changed {
            if let LoadOf::Attr(obj, attr) = load.of
                && load.inner == 0
                && self.type_waits(obj)
            {
                self.changes_delegates(out.foreign, obj, attr);
            }
            let adds = || *self.added_to(&budget, &additions, load.dst) != Added::default();
            if self.receiver_waits(load) && (load.handed_on || adds())
                || load.handed_on && self.container_waits(load.dst)
            {
                self.handed_on(&mut out, load);
            }
        }
    }

    /// Whether the container `load` reads, which the function changes or hands on, waits for the
    /// type of its receiver: what an instruction gives (no parameter), of no class yet. The last
    /// types may tell its one class (`self.plugins.handlers`, by the stores of `plugins`).
    fn receiver_waits(&self, load: &ChangedLoad<'_>) -> bool {
        let (LoadOf::Attr(obj, _) | LoadOf::Dir(obj)) = load.of else {
            return false;
        };
        let shape = &self.s.shape;
        shape.inst(shape.copy_root(obj)).is_some()
            && self.of_no_class(obj)
            && self.holders(obj).is_empty()
    }

    /// Whether a method gets the object `v` on a receiver whose type waits
    /// ([`Self::type_waits`]): it may be a container that only copies its items
    /// ([`Self::hands_on`]).
    fn container_waits(&self, v: VarId) -> bool {
        let shape = &self.s.shape;
        let given = self.given_waiting.get_or_init(|| {
            (insts(self.s.f))
                .filter_map(|inst| match &inst.kind {
                    InstKind::MethodCall { recv, args, .. } if self.type_waits(*recv) => Some(args),
                    _ => None,
                })
                .flat_map(|args| args.iter().map(|a| shape.copy_root(*a)))
                .collect()
        });
        given.contains(&shape.copy_root(v))
    }

    /// Whether a store of the attribute `name` of `obj` waits for the type of its receiver: one
    /// read from one attribute or global ([`Self::one_load`]) the inference gives no value but
    /// `None` yet. While the types of the names being decided are still found (`self._local`
    /// before a store of it is typed) such a store would bind on any object.
    fn waits(&self, obj: VarId, name: &AttrName<'_>) -> bool {
        matches!(name, AttrName::Named(_)) && self.type_waits(obj)
    }

    /// Whether the inference gives `obj`, read from one attribute or global, no value but `None`
    /// yet.
    fn type_waits(&self, obj: VarId) -> bool {
        let project = self.cx.project;
        // A global of a project module no store types yet is typed as its name.
        let none = |t: &Ty| match t {
            Ty::Ref(fqn) => project.module(fqn).is_none() && !project.is_project_class(fqn),
            _ => {
                let members = t.members();
                !members.is_empty() && members.iter().all(|o| o.class == "builtins.NoneType")
            }
        };
        self.types.ty(obj).is_none_or(none) && self.one_load(obj).is_some()
    }

    /// The class `v` is an instance of when the function makes it by calling the class by its
    /// name, or as a member of its module: one an annotation, a return or an attribute types
    /// may be an instance of a subclass.
    fn made(&self, v: VarId) -> Option<&str> {
        let shape = &self.s.shape;
        let Some(Ty::Inst(o)) = self.types.ty(v) else {
            return None;
        };
        let class = o.class.as_str();
        let named = match &shape.inst(shape.copy_root(v))?.kind {
            InstKind::Call {
                callee_var: Some(c),
                ..
            } => self.fixed_name(*c) && matches!(self.types.ty(*c), Some(Ty::Ref(c)) if c == class),
            InstKind::MethodCall { recv, method, .. } => {
                let member = format!(".{method}");
                self.fixed_name(*recv)
                    && matches!(self.types.ty(*recv), Some(Ty::Ref(m)) if class.strip_prefix(m.as_str()) == Some(&member))
            }
            _ => false,
        };
        named.then_some(class)
    }

    /// Whether `v` is read from no global an import of the module binds and the module binds
    /// again ([`ModuleDecls::fixed_import`]), which may hold another object than the import's.
    fn fixed_name(&self, v: VarId) -> bool {
        match self
            .s
            .shape
            .inst(self.s.shape.copy_root(v))
            .map(|i| &i.kind)
        {
            Some(InstKind::LoadGlobal { name, .. } | InstKind::LoadName { name, .. }) => {
                !self.decls.imports.contains_key(name) || self.decls.fixed_import(name).is_some()
            }
            _ => true,
        }
    }

    /// Whether the code at hand says which object `v` is: one the function makes
    /// ([`Self::made`]), its own parameter, typed by its annotation (R2), or a literal, on each
    /// side of one choice (`target or SimpleNamespace()`). What is read from an attribute, a
    /// global or a container, or returned by a call, is what the types say only while no code
    /// stores another object there.
    fn at_hand(&self, v: VarId) -> bool {
        let (f, shape, project) = (self.s.f, &self.s.shape, self.cx.project);
        // A `__new__` of a project class may return another object.
        let exact = |c: &str| {
            !project.is_project_class(c) || project.constructs_exactly(c, self.cx.asker())
        };
        super::binding::choices(shape, f, v).all(|v| {
            super::binding::own_param(f, v).is_some()
                || matches!(shape.inst(v).map(|i| &i.kind), Some(InstKind::Const { .. }))
                || self.made(v).is_some_and(exact)
        })
    }

    /// The classes (canonical) of the receiver `obj` when it is an instance of project classes at
    /// hand ([`Self::at_hand`]): the method's `self`, also in a function nested in it, a
    /// parameter, or one the function makes.
    fn project_instance(&self, obj: VarId) -> Option<Vec<String>> {
        let project = self.cx.project;
        if let Some((class, selfs)) = &self.s.selfs
            && selfs.contains(&obj)
        {
            let class = format!("{}.{class}", self.cx.module_name());
            return Some(vec![project.canonical(&class)]);
        }
        let members = self.types.ty(obj)?.members();
        let of_project =
            !members.is_empty() && members.iter().all(|o| project.is_project_class(&o.class));
        (of_project && self.at_hand(obj)).then(|| {
            members
                .iter()
                .map(|o| project.canonical(&o.class))
                .collect()
        })
    }

    /// What `obj` is read from, through copies, when that is one attribute of an instance of
    /// project classes at hand (`self.target`), or a global of the module: the classes
    /// (canonical) or the module, and the name ([`StoresElsewhere::through_loads`]).
    fn one_load(&self, obj: VarId) -> Option<(Vec<String>, &str)> {
        let shape = &self.s.shape;
        match &shape.inst(shape.copy_root(obj))?.kind {
            InstKind::AttrLoad { obj: on, attr, .. } => Some((self.project_instance(*on)?, attr)),
            InstKind::LoadGlobal { name, .. } => {
                Some((vec![self.cx.module_name().to_owned()], name))
            }
            _ => None,
        }
    }

    /// Notes the name `name` of a global or an attribute bound to a value whose type heki reads
    /// from where code may have stored another object ([`Self::at_hand`],
    /// [`StoresElsewhere::unfollowed`]). A value of no type leaves the name none, and a
    /// store through an instance of a builtin type raises.
    fn unfollowed_value(&self, foreign: &mut Foreign, name: &str, value: VarId) {
        let instance = |t: &Ty| (t.members().iter()).any(|o| !o.class.starts_with("builtins."));
        if self.types.ty(value).is_some_and(instance) && !self.at_hand(value) {
            foreign.unfollowed.insert(name.to_owned());
        }
    }

    /// [`Self::named`], or [`Self::named_in_place`] where the value is the attribute's own
    /// changed in place.
    fn named_or_in_place(
        &self,
        out: &mut Sink<'_>,
        obj: VarId,
        attr: &str,
        value: VarId,
        guarded: Guard,
    ) {
        let shape = &self.s.shape;
        let loads_it = |k: &InstKind| matches!(k, InstKind::AttrLoad { obj: o, attr: a, .. } if *a == attr && shape.copy_root(*o) == shape.copy_root(obj));
        if self.in_place(value, loads_it) {
            self.named_in_place(out, obj, attr, guarded);
        } else {
            self.named(out, obj, attr, value, guarded);
        }
    }

    /// The module's globals whose object the function changes in place
    /// ([`StoringFn::changed`]), by any spelling of the receiver: the name
    /// (`HANDLERS[kind] = run`), or an attribute of the module's own object, which the module
    /// imports (`tables.HANDLERS[kind] = run`).
    fn changed_globals(&self) -> Vec<&'f str> {
        let module = self.cx.module_name();
        let own_module = |obj: VarId| {
            (self.holders(obj).iter()).any(|h| matches!(h, Holder::Module(m) if m == module))
        };
        (self.s.changed.iter())
            .filter(|load| !load.handed_on)
            .filter_map(|load| match load.of {
                LoadOf::Name(name) => Some(name),
                LoadOf::Attr(obj, attr) => own_module(obj).then_some(attr),
                LoadOf::Import(_) | LoadOf::Dir(_) | LoadOf::Listing(_) => None,
            })
            .collect()
    }

    /// A change in place of the object the load `load` gives (an item store, a method call
    /// that may add items, an in-place operator): a store, into the name the load reads, of
    /// the loaded type with what the changes add ([`Ty::with_added`]), or for an annotated
    /// global, of its declaration refined by the instance the load gives with what the changes
    /// add ([`Self::declared_store`]). The name keeps its class, and its items only where every
    /// change adds items heki types (`HANDLERS = {"a": run}`, then `HANDLERS[kind] = other`
    /// with `other` of unknown type, keeps no item type). A global read through the module's
    /// own object, which types it by its name alone (`tables.HANDLERS[kind] = other` in a
    /// module importing itself), keeps its declaration, or its type joins what the changes add
    /// once it is established ([`Joins::added`]).
    fn changed_in_place(&self, out: &mut Sink<'_>, load: &ChangedLoad<'_>, added: &Added) {
        // The loaded value's type with what the changes add, when that changes it; another
        // module's names are marked instead, decided by their own module's stores.
        let loaded = self.types.ty(load.dst);
        let with_added = loaded
            .map(|t| (t.with_added(added), t))
            .and_then(|(changed, t)| (changed != *t).then_some(changed));
        let value = with_added.as_ref().map(Some);
        // A load typed by a name says nothing of the object the name holds.
        let changed_object = with_added.as_ref().or(loaded).filter(|t| t.obj().is_some());
        let module = self.cx.module_name();
        // A change that adds nothing (`del ITEMS[k]`, `ITEMS.remove(x)`) leaves the module's own
        // names their types (an instance's attribute keeps its type, `value` is `None`): it
        // counts only for another module's name, whose table heki then reads no longer
        // (`ProjectDecls::table`).
        let adds = *added != Added::default();
        match load.of {
            LoadOf::Name(name) => {
                // A name an import binds may give the imported object even where the module
                // binds it again (`from lib import ITEMS`, then `ITEMS += more`, which changes
                // the object and binds the name to the result): a change through it may change
                // the imported global. A load after the function's replacement on every path
                // (`ITEMS = []`, then `ITEMS.append(x)`) gives the replacement, which is not it.
                if let Some(fqn) = (self.decls.imports.get(name)).filter(|_| !load.replaced) {
                    let fqn = self.cx.project.canonical(fqn);
                    out.foreign
                        .globals
                        .entry(fqn)
                        .or_default()
                        .changed_by(added);
                } else {
                    // A name a later statement binds again holds the import or what that
                    // statement binds: the imported table is fixed no longer, while its type is
                    // left as it is.
                    self.handed_on(out, load);
                }
                if self.decls.fixed_import(name).is_none()
                    && adds
                    && self.decls.unknown_globals.contains(name)
                {
                    // An annotation types the items any change adds, as it types every store.
                    let declared = self.declared_store(name, changed_object);
                    if let Some(value) = declared.as_ref().map(Some).or(value) {
                        let target = StoreTarget::Global(name.to_owned());
                        out.own.store(target, false, Some(value));
                    }
                }
            }
            LoadOf::Listing(all) => {
                // [`Self::changes_all_items`] reads the mappings among them.
                for v in all.args {
                    if self.may_be_module(*v) || !self.holders(*v).is_empty() {
                        self.changes_listing(out, *v, "__all__");
                    }
                }
            }
            LoadOf::Dir(_) => self.handed_on(out, load),
            LoadOf::Attr(obj, attr) => {
                self.changes_listing(out, obj, attr);
                for holder in self.holders(obj) {
                    match holder {
                        Holder::Own { class, own_self } => {
                            if let Some(value) = value {
                                let target = StoreTarget::Attr(class.to_owned(), attr.to_owned());
                                out.own
                                    .store(target, own_self && self.s.at_init, Some(value));
                            }
                        }
                        Holder::Module(m) if m == module => {
                            let target = StoreTarget::Global(attr.to_owned());
                            let declared = adds
                                .then(|| self.declared_store(attr, changed_object))
                                .flatten();
                            let named_only = loaded.is_none_or(|t| matches!(t, Ty::Ref(_)));
                            if let Some(value) = declared.as_ref().map(Some).or(value) {
                                out.own.store(target, false, Some(value));
                            } else if named_only && adds {
                                out.own.add(target, added);
                            }
                        }
                        Holder::Module(m) => {
                            let fqn = format!("{m}.{attr}");
                            out.foreign
                                .globals
                                .entry(fqn)
                                .or_default()
                                .changed_by(added);
                        }
                        Holder::Class(class) => {
                            let attrs = out.foreign.attrs.entry(class).or_default();
                            attrs.entry(attr.to_owned()).or_default().changed_by(added);
                        }
                        // A change in place rebinds no global, as through a receiver of no
                        // class.
                        Holder::AnyModule => {}
                    }
                }
                // No type of what the change adds is kept for a receiver heki has no class for
                // yet: the items are candidates.
                if adds && self.holders(obj).is_empty() && !self.receiver_waits(load) {
                    self.handed_on(out, load);
                }
            }
            LoadOf::Import(span) => {
                // An import load is listed only with its target ([`changed_loads`]).
                let fqn = self.cx.import_target(span);
                let own = (fqn.and_then(|fqn| self.cx.project.split_module(fqn)))
                    .is_some_and(|(m, _)| m.module_name == module);
                if own {
                    // The module's own global, which its own stores type, is fixed no
                    // longer ([`Self::handed_on`]).
                    self.handed_on(out, load);
                } else {
                    for fqn in fqn.into_iter().map(|fqn| self.cx.project.canonical(fqn)) {
                        out.foreign
                            .globals
                            .entry(fqn)
                            .or_default()
                            .changed_by(added);
                    }
                }
            }
        }
    }

    /// A load whose object the function hands to code that may change it
    /// ([`ChangedLoad::handed_on`]): another module's global it reads, by the name of an
    /// import or through the module's object, is one whose object may change
    /// ([`StoresElsewhere::handed_on`]), also one of this module read through its own object
    /// (`import reg as me`, then `me.ROWS`), and so is an attribute of a class, of this module
    /// too (`return self.rows`), or of any class through a receiver of none
    /// ([`Self::places`]). The module's own names are not followed here: the
    /// module decides them ([`heki_ir::handed_on`], [`heki_ir::ModuleConstants::tables`]). Only
    /// a project module's global can hold a table, so a name of another package (`Mapping` from
    /// `collections.abc`) is left out.
    fn handed_on(&self, out: &mut Sink<'_>, load: &ChangedLoad<'_>) {
        // A change of the function's own stays one, whatever the types tell of its other calls.
        if load.handed_on && load.inner == 0 && !self.hands_on(load.dst) {
            return;
        }
        let part = &heki_ir::INNER.repeat(load.inner);
        let project = self.cx.project;
        let in_project = |m: &str| project.module(m).is_some();
        let project_global =
            |fqn: &String| fqn.rsplit_once('.').is_some_and(|(m, _)| in_project(m));
        match load.of {
            LoadOf::Name(name) if !load.replaced => {
                let fqns = self.s.imports.get(name).into_iter().flatten();
                let fqns = fqns.map(|fqn| project.canonical(fqn));
                let fqns = fqns.filter(project_global);
                (out.foreign.handed_on).extend(fqns.map(|fqn| fqn + part));
            }
            LoadOf::Name(_) | LoadOf::Listing(_) => {}
            LoadOf::Attr(obj, _) | LoadOf::Dir(obj) => {
                let attr = match load.of {
                    LoadOf::Attr(_, attr) => attr,
                    _ => "__dir__",
                };
                let mut places = self.places(obj, attr);
                if places.is_empty() && self.of_no_class(obj) {
                    places.push(format!(".{attr}"));
                }
                (out.foreign.handed_on).extend(places.into_iter().map(|place| place + part));
            }
            LoadOf::Import(span) => {
                let fqn = self
                    .cx
                    .import_target(span)
                    .map(|fqn| project.canonical(fqn));
                let fqn = fqn.filter(project_global);
                (out.foreign.handed_on).extend(fqn.map(|fqn| fqn + part));
            }
        }
    }

    /// Where what the attribute `attr` of the object `obj` holds is kept, as
    /// [`StoresElsewhere::handed_on`] names it: a global of a project module, the attribute of a
    /// project class, or that of what a global holds (`reg.hub.handlers`), whose class
    /// [`ProjectDecls::file_stores_on_held_objects`] finds.
    fn places(&self, obj: VarId, attr: &str) -> Vec<String> {
        let holders = self
            .holders(obj)
            .into_iter()
            .filter_map(|holder| match holder {
                Holder::Module(m) => self.cx.project.module(&m).is_some().then_some(m),
                Holder::Class(class) => Some(class),
                Holder::Own { class, .. } => Some(member_fqn(self.cx.module_name(), class)),
                Holder::AnyModule => None,
            });
        (holders.chain(self.global_receiver(obj)))
            .map(|holder| format!("{holder}.{attr}"))
            .collect()
    }

    /// Whether the function hands `v`, the object of a load, to code that may change it, also
    /// where the types tell the container a call only copies the items of `v` into
    /// (`names.extend(pkg.__all__)` with `names: list[str]`).
    fn hands_on(&self, v: VarId) -> bool {
        let f = self.s.f;
        let handed = self.handed_vars.get_or_init(|| {
            let receivers = insts(f).filter_map(|inst| match &inst.kind {
                InstKind::MethodCall { recv: v, .. }
                | InstKind::BinOp {
                    lhs: v,
                    in_place: true,
                    ..
                } => Some(*v),
                _ => None,
            });
            let container = |v: &VarId| matches!(self.types.ty(*v), Some(Ty::Inst(o)) if o.open.is_none() && Container::of_class(&o.class).is_some());
            let containers: FxHashSet<VarId> = receivers.filter(container).collect();
            (!containers.is_empty() && !f.is_class_body).then(|| {
                heki_ir::FnIndex::new(f, &self.cx.ir.constants)
                    .with_containers(containers)
                    .changed_vars(true, heki_ir::Change::HandedOn)
            })
        });
        handed.as_ref().is_none_or(|handed| handed.contains(&v))
    }

    /// Notes a store or a change of the attribute `attr` of what `obj` holds, when it is the
    /// `__all__` of a module ([`UnnamedStores::listing`]).
    fn changes_listing(&self, out: &mut Sink<'_>, obj: VarId, attr: &str) {
        if attr != "__all__" {
            return;
        }
        let holders = self.holders(obj);
        let listing = &mut out.foreign.unnamed_stores.listing;
        if holders.is_empty() {
            listing.insert(unnamed::ANY_MODULE.to_owned());
        }
        listing.extend(holders.into_iter().filter_map(|h| match h {
            Holder::Module(m) => Some(m),
            Holder::AnyModule => Some(unnamed::ANY_MODULE.to_owned()),
            Holder::Own { .. } | Holder::Class(_) => None,
        }));
    }

    /// Whose namespace the value the instruction `kind` gives is.
    fn namespace_of(&self, kind: &InstKind) -> Option<NamespaceOf> {
        let of = |attr: &str, obj: VarId| match attr {
            "__dict__" => Some(NamespaceOf::Object(obj)),
            _ => (GLOBALS_ATTRS.contains(&attr)).then_some(NamespaceOf::Any),
        };
        if let InstKind::AttrLoad { obj, attr, .. } = kind {
            return of(attr, *obj);
        }
        const CALLS: &[&str] = &[
            "builtins.getattr",
            "builtins.globals",
            "builtins.locals",
            "builtins.vars",
        ];
        let (symbol, _, args) = super::plain_call(kind, CALLS, |v| self.vals.get(&v))?;
        match (symbol, args) {
            ("builtins.getattr", [obj, name, ..]) => {
                of(&key_text(self.cx, &self.s.shape, *name)?, *obj)
            }
            ("builtins.vars", [obj]) => Some(NamespaceOf::Object(*obj)),
            ("builtins.globals", []) => Some(NamespaceOf::Own),
            ("builtins.locals" | "builtins.vars", []) if self.s.f.is_module_body => {
                Some(NamespaceOf::Own)
            }
            _ => None,
        }
    }

    /// Whether `kind` gives a container of its own, pushing the mappings whose values it holds: a
    /// copy of a namespace holds the module's `__all__` itself (`dict(globals())`), where a list
    /// of one holds its names (`[*globals()]`). `ns |= other` is `ns` itself too.
    fn copied_mappings(&self, kind: &InstKind, copies: Copies, out: &mut Vec<VarId>) -> bool {
        const CALLS: &[&str] = &["builtins.dict", "copy.copy"];
        let mut copied = Vec::new();
        match kind {
            InstKind::MethodCall {
                recv, method, args, ..
            } if method == "copy" && args.is_empty() => copied.push(*recv),
            InstKind::DictLiteral { entries, .. } => {
                copied.extend(entries.iter().filter_map(|e| match e {
                    heki_ir::DictEntry::Unpack { dict } => Some(*dict),
                    heki_ir::DictEntry::KeyValue { .. } => None,
                }));
            }
            InstKind::BinOp {
                lhs, rhs, in_place, ..
            } => {
                out.extend(in_place.then_some(*lhs));
                copied.extend([*lhs, *rhs]);
            }
            InstKind::AllocBuiltin { kind, elems, .. } => {
                copied.extend(elems.iter().filter(|_| *kind == BuiltinKind::Dict));
            }
            _ => match super::plain_call(kind, CALLS, |v| self.vals.get(&v)) {
                Some((_, _, args)) => copied.extend(args),
                None => return false,
            },
        }
        if copies == Copies::Followed {
            out.extend(copied);
        }
        true
    }

    /// The namespaces the mappings `of` may be, or also copy (`copies`), and whether one may be a
    /// mapping heki does not know. A dict display is data. One walk reads all of them, since each
    /// may come from the same joins. Past the budget they may be the namespace of any module.
    fn namespaces_of(&self, of: &[VarId], copies: Copies) -> (Vec<NamespaceOf>, bool) {
        let shape = &self.s.shape;
        let (mut found, mut unknown) = (Vec::new(), false);
        let next = |v: VarId, out: &mut Vec<VarId>| {
            if let Def::Phi(b, i) = shape.def(v) {
                let phi = &self.s.f.block(b).phis[i as usize];
                out.extend(phi.incoming.iter().map(|(_, v)| shape.copy_root(*v)));
            } else if let Some(inst) = shape.inst(v) {
                let mut copied = Vec::new();
                self.copied_mappings(&inst.kind, copies, &mut copied);
                out.extend(copied.into_iter().map(|v| shape.copy_root(v)));
            }
        };
        let roots = of.iter().map(|v| shape.copy_root(*v));
        let walked = reach(&self.budget, roots, next, |v| {
            let kind = shape.inst(v).map(|i| &i.kind);
            match kind.and_then(|kind| self.namespace_of(kind)) {
                Some(namespace) => found.push(namespace),
                None => {
                    let followed = kind.is_some_and(|kind| {
                        matches!(kind, InstKind::Const { .. })
                            || self.copied_mappings(kind, copies, &mut Vec::new())
                    });
                    unknown |= !followed && !matches!(shape.def(v), Def::Phi(..));
                }
            }
            Visit::<()>::Expand
        });
        found.extend(walked.is_open().then_some(NamespaceOf::Any));
        (found, unknown || walked.is_open())
    }

    /// Notes a store or a change of the item `"__all__"` of each mapping `of`: of the `__all__` of
    /// the modules whose namespace it is, or of a mapping heki does not know
    /// ([`UnnamedStores::lists_in_mapping`]).
    fn changes_all_items(&self, out: &mut Sink<'_>, of: &[VarId], copies: Copies) {
        let (namespaces, unknown) = self.namespaces_of(of, copies);
        for namespace in namespaces {
            let module = match namespace {
                NamespaceOf::Object(obj) => {
                    self.changes_listing(out, obj, "__all__");
                    continue;
                }
                NamespaceOf::Own => self.cx.module_name(),
                NamespaceOf::Any => unnamed::ANY_MODULE,
            };
            (out.foreign.unnamed_stores.listing).insert(module.to_owned());
        }
        out.foreign.unnamed_stores.lists_in_mapping |= unknown;
    }

    /// Notes the modules whose `__all__` the function reads by its name as a string, from the
    /// mappings and objects `of`, and hands on to code that may change it
    /// ([`StoresElsewhere::handed_on`]). Only a module the code names counts, as for a load of the
    /// attribute (`register(pkg.__all__)`). What the `__dir__` of a module returns is copied by
    /// `dir(module)`.
    fn hands_lists(&self, out: &mut Sink<'_>, of: &[VarId]) {
        let own_dir = self.s.f.qualname == "__dir__";
        let mut objects: Vec<VarId> = of.to_vec();
        for namespace in self.namespaces_of(of, Copies::Followed).0 {
            match namespace {
                NamespaceOf::Object(obj) => objects.push(obj),
                NamespaceOf::Own if !own_dir => {
                    let all = format!("{}.__all__", self.cx.module_name());
                    out.foreign.handed_on.insert(all);
                }
                NamespaceOf::Own | NamespaceOf::Any => {}
            }
        }
        for obj in objects {
            let modules = self.holders(obj).into_iter().filter_map(|h| match h {
                Holder::Module(m) => self.cx.project.module(&m).map(|_| format!("{m}.__all__")),
                _ => None,
            });
            out.foreign.handed_on.extend(modules);
        }
    }

    /// Notes the modules whose namespace the function hands on as a value, for other code to
    /// change it ([`UnnamedStores::namespaces`]).
    fn hands_namespaces(&self, out: &mut Sink<'_>) {
        let f = self.s.f;
        if !insts(f).any(|i| self.namespace_of(&i.kind).is_some()) {
            return;
        }
        let mut handed: Vec<VarId> = Vec::new();
        for b in &f.blocks {
            for i in &b.insts {
                self.handed_mappings(&i.kind, &mut handed);
            }
            if let Terminator::Return(Some(v)) = b.terminator {
                handed.push(v);
            }
        }
        for namespace in self.namespaces_of(&handed, Copies::Followed).0 {
            let modules = &mut out.foreign.unnamed_stores.namespaces;
            match namespace {
                NamespaceOf::Own => {
                    modules.insert(self.cx.module_name().to_owned());
                }
                NamespaceOf::Any => {
                    modules.insert(unnamed::ANY_MODULE.to_owned());
                }
                NamespaceOf::Object(obj) => {
                    let holders = self.holders(obj);
                    if holders.is_empty() && self.may_be_module(obj) {
                        modules.insert(unnamed::ANY_MODULE.to_owned());
                    }
                    modules.extend(holders.into_iter().filter_map(|h| match h {
                        Holder::Module(m) => Some(m),
                        Holder::AnyModule => Some(unnamed::ANY_MODULE.to_owned()),
                        Holder::Own { .. } | Holder::Class(_) => None,
                    }));
                }
            }
        }
    }

    /// The values `kind` hands to code that may change them, or keeps. Reading, iterating,
    /// unpacking, or copying a mapping does not, nor running code in it (`eval(source, ns)`),
    /// which is no code of the project.
    fn handed_mappings(&self, kind: &InstKind, out: &mut Vec<VarId>) {
        const READING: &[&str] = &[
            "builtins.eval",
            "builtins.exec",
            "inspect.get_annotations",
            "types.FunctionType",
            "typing.get_type_hints",
            "typing_extensions.get_type_hints",
        ];
        let shape = &self.s.shape;
        let ty = |v: VarId| match self.types.ty(v) {
            Some(Ty::Ref(symbol)) => Some(symbol.as_str()),
            _ => None,
        };
        let unpacked = |dst: VarId, values: &[VarId], out: &mut Vec<VarId>| {
            let values = values.iter().enumerate();
            out.extend(
                values
                    .filter(|(i, _)| !shape.is_starred(dst, *i))
                    .map(|(_, v)| *v),
            );
        };
        let (dst, symbol, args, kwargs) = match kind {
            InstKind::StoreGlobal { value, .. }
            | InstKind::StoreDeref { value, .. }
            | InstKind::AttrStore { value, .. }
            | InstKind::SubscriptStore { value, .. } => return out.push(*value),
            InstKind::Yield { value, .. } => return out.extend(*value),
            InstKind::AllocBuiltin { dst, elems, .. } => return unpacked(*dst, elems, out),
            InstKind::DictLiteral { entries, .. } => {
                return out.extend(entries.iter().filter_map(|e| match e {
                    heki_ir::DictEntry::KeyValue { value, .. } => Some(*value),
                    _ => None,
                }));
            }
            InstKind::MakeClosure { captured, .. } | InstKind::MakeGenExpr { captured, .. } => {
                return out.extend(captured);
            }
            InstKind::Call {
                dst,
                callee_var,
                args,
                kwargs,
                ..
            } => (
                dst,
                callee_var.and_then(ty).map(Cow::Borrowed),
                args,
                kwargs,
            ),
            InstKind::MethodCall {
                dst,
                recv,
                method,
                args,
                kwargs,
                ..
            } => {
                let symbol = ty(*recv).map(|of| Cow::Owned(format!("{of}.{method}")));
                (dst, symbol, args, kwargs)
            }
            _ => return,
        };
        let reads = symbol.is_some_and(|s| {
            READING.contains(&&*s)
                || unnamed::ITERATING_BUILTINS.contains(&&*s)
                || crate::summary::names_only_symbol(&s)
        });
        if !reads {
            unpacked(*dst, args, out);
            out.extend(kwargs.iter().filter(|(k, _)| k.is_some()).map(|(_, v)| *v));
        }
    }

    /// What the changes of `changes` on the variable `v` itself add to its object
    /// ([`Added::of`]), as this function's types type their operands. A change whose result the
    /// function changes in place again (`d.setdefault(k, []).append(x)`, `xs += ys` and then
    /// `xs.append(x)`) adds items heki does not follow.
    fn added_by(&self, changes: &InPlaceChanges<'_>, v: VarId) -> Added {
        let mut added = Added::default();
        for inst in changes.by_receiver.get(&v).into_iter().flatten() {
            let changed_again = matches!(
                inst.kind,
                InstKind::MethodCall { dst, .. } | InstKind::BinOp { dst, .. }
                    if changes.aliased_by.contains_key(&dst)
            );
            let change = Change::of(&inst.kind).filter(|_| !changed_again);
            added.join(
                &change.map_or_else(Added::unknown, |(_, c)| Added::of(&c, self.types.inferred)),
            );
        }
        added
    }

    /// Whether `value` is what an in-place operator gives on the value a load `loads_it`
    /// accepts reads (`x += v`, `obj.attr |= v`).
    fn in_place(&self, value: VarId, loads_it: impl Fn(&InstKind) -> bool) -> bool {
        let shape = &self.s.shape;
        let Some(InstKind::BinOp {
            in_place: true,
            lhs,
            ..
        }) = shape.inst(shape.copy_root(value)).map(|i| &i.kind)
        else {
            return false;
        };
        shape
            .inst(shape.copy_root(*lhs))
            .is_some_and(|i| loads_it(&i.kind))
    }

    /// A store rebinding the attribute `attr` of what `obj` holds to what an in-place operator
    /// gives on its own value.
    fn named_in_place(&self, out: &mut Sink<'_>, obj: VarId, attr: &str, guarded: Guard) {
        let module = self.cx.module_name();
        let holders = self.holders(obj);
        if holders.is_empty() {
            if guarded == Guard::Skipped {
                out.foreign.untyped_past_guard.insert(attr.to_owned());
            }
            self.untyped_value(out.foreign, obj, attr, None);
        }
        for holder in holders {
            match holder {
                Holder::Own { class, .. } => {
                    let target = StoreTarget::Attr(class.to_owned(), attr.to_owned());
                    out.own.in_place.insert(target);
                }
                Holder::Module(m) if m == module => {
                    out.own
                        .in_place
                        .insert(StoreTarget::Global(attr.to_owned()));
                }
                Holder::Module(m) => {
                    out.foreign
                        .globals
                        .entry(format!("{m}.{attr}"))
                        .or_default()
                        .in_place = true;
                }
                Holder::Class(class) => {
                    let attrs = out.foreign.attrs.entry(class).or_default();
                    attrs.entry(attr.to_owned()).or_default().in_place = true;
                }
                // A change in place rebinds no global, as through a receiver of no class.
                Holder::AnyModule => {}
            }
        }
    }

    /// What a store of `value` in the global `name` binds: of unknown type when the module may
    /// rebind it (`rebinds`); [`Self::declared_store`] when the module annotates it.
    fn global_value(&self, name: &str, value: VarId, rebinds: bool) -> Option<Option<Ty>> {
        let mut out = self.types.stored(value).map(|t| t.cloned());
        if rebinds {
            out = Some(None);
        }
        let known = out.as_ref().and_then(Option::as_ref);
        if let Some(declared) = self.declared_store(name, known) {
            out = Some(Some(declared));
        }
        out
    }

    /// What a store of a value of type `value` (`None`: unknown) binds in the global `name`
    /// the module annotates: its declaration, refined by what the value says beyond it
    /// ([`ProjectDecls::refine`]); `None` for a global it does not annotate.
    fn declared_store(&self, name: &str, value: Option<&Ty>) -> Option<Ty> {
        let declared = (self.declared)(name)?;
        Some(match value {
            Some(t) => self.cx.project.refine(t, &declared, self.cx.kb),
            None => declared,
        })
    }

    /// The name the variable `var` holding an attribute name names ([`key_name`]).
    fn key_name(&self, var: VarId) -> AttrName<'static> {
        self.traced(|def| key_name(self.cx, self.s.f, var, def, &self.vals))
    }

    /// The name the store `inst` (`setattr(obj, name, f)`) takes, by the nearest test before it that
    /// tells one (`if name.startswith("on_"):`, `if name == "run":`, `if not ...: continue`).
    fn tested(&self, inst: &Inst) -> Option<AttrName<'static>> {
        let key = *inst.kind.operands().iter().rev().nth(1)?;
        let shape = &self.s.shape;
        let made = |v: VarId| Some(&shape.inst(shape.copy_root(v))?.kind);
        let built = |head, tail| Some(AttrName::Built { head, tail });
        let above = |b: &BlockId| shape.dominators().strict_dominator(*b);
        let (at, _) = shape.defining(inst.kind.dst()?)?;
        std::iter::successors(Some(at), above).find_map(|to| {
            let [from] = shape.preds(to) else { return None };
            let Terminator::Branch { cond, then_bb, .. } = shape.f.block(*from).terminator else {
                return None;
            };
            let (mut test, mut holds) = (made(cond)?, then_bb == to);
            while let InstKind::UnaryOp { op, operand, .. } = test
                && *op == UnaryOpKind::Not
            {
                (test, holds) = (made(*operand)?, !holds);
            }
            let (how, name) = match test {
                InstKind::MethodCall { method, recv, .. }
                    if matches!(method.as_str(), "startswith" | "endswith") =>
                {
                    (method.as_str(), *recv)
                }
                InstKind::Compare { op, lhs, .. } if *op == CompareOpKind::Eq => ("==", *lhs),
                _ => return None,
            };
            let operands = test.operands();
            let [_, text] = operands[..] else { return None };
            let text = key_text(self.cx, shape, text)?.into_owned();
            match how {
                _ if !holds || shape.copy_root(name) != shape.copy_root(key) => None,
                "endswith" => built(String::new(), text),
                // `startswith`, and `==` filed as built too: `on_start*` for `name == "on_start"`.
                _ => built(text, String::new()),
            }
        })
    }

    /// The names the keys of `other` name, stored by `ns.update(other)` ([`update_keys`]).
    fn update_keys(&self, other: VarId) -> AttrName<'static> {
        self.traced(|def| update_keys(self.cx, self.s.f, other, def, &self.vals))
    }

    /// What `trace` tells from the instructions defining the function's variables, for one step
    /// of the budget: past it, any name.
    fn traced(
        &self,
        trace: impl FnOnce(&dyn Fn(VarId) -> Option<&'f Inst>) -> AttrName<'static>,
    ) -> AttrName<'static> {
        if !self.budget.take(1) {
            return AttrName::Unknown;
        }
        trace(&|v| self.s.shape.inst(v))
    }

    /// Note a store under `name` through `obj` when `obj` may be a class object
    /// ([`StoresElsewhere::on_classes`]). A name of unknown value (a parameter, a key of a
    /// namespace or a mapping, a value read from data) is noted only for the project classes
    /// `obj` is known to be the class object of ([`StoresElsewhere::unnamed_on_classes`]), as
    /// R1 takes a special method to be bound under its own name.
    fn on_class(&self, out: &mut Sink<'_>, obj: VarId, name: &AttrName<'_>, span: heki_ast::Span) {
        if !self.may_be_class(obj) {
            return;
        }
        // A hook stored through the class object of known project classes is noted with those
        // classes ([`ProjectDecls::hooked_class`]), which scopes it for `MUT101` and `MUT111`.
        // The store is still one on any class for every other reader: they look the name up on
        // a class without walking every base, and the stores filed under a class keep only
        // literal names in its own module, so a narrower filing would let them miss it.
        let known = self.known_class_objects(obj);
        let names: Vec<&str> = match name {
            AttrName::Named(n) => vec![n.as_ref()],
            AttrName::OneOf(names) => names.iter().map(String::as_str).collect(),
            _ => Vec::new(),
        };
        // A special method under a constant name, or an attribute hook under a name built at run
        // time whose constant text at its ends fits.
        let built: Vec<&str> = match name {
            AttrName::Built { head, tail } => (ATTR_HOOKS.iter().copied())
                .filter(|h| {
                    h.len() >= head.len() + tail.len()
                        && h.starts_with(&**head)
                        && h.ends_with(&**tail)
                })
                .collect(),
            _ => Vec::new(),
        };
        let (classes, through_param) = match known {
            true => (self.class_objects(obj), None),
            false => (Vec::new(), self.own_param_of(obj)),
        };
        // Through a parameter, which a class decorator or a call hands the class, any name: the
        // binding is then tied to the classes handed to it, as a store through the class object
        // of a project class is by its module's facts. Those name no class for a receiver that
        // is no name of one (`for cls in (Orders, Billing): cls.commit = flush`), nor for one
        // of several names: any name then too.
        let through = through_param.is_some();
        let any =
            through || known && !(matches!(name, AttrName::Named(_)) && self.names_class(obj));
        let special = (names.iter().copied()).filter(|n| any || is_special_name(n));
        let hooks = special.chain(built);
        for h in hooks {
            out.foreign.hook_sites.push(HookSite {
                name: h.to_string(),
                span,
                classes: classes.clone(),
                through_param: through_param.clone(),
            });
        }
        let foreign = &mut out.foreign;
        // A configuration replaced on a class (`for model in (Settings,): model.model_config =
        // config`), or on any model where the class is not known. One replaced through a
        // parameter is asked of the classes handed to it.
        if !through && names.contains(&MODEL_CONFIG) {
            let any_model = (!known).then(|| PYDANTIC_MODELS[0].to_owned());
            (foreign.thawed_configs).extend(classes.iter().cloned().chain(any_model));
        }
        match name {
            AttrName::Named(n) => {
                foreign.on_classes.insert(StoredName::Named(n.to_string()));
            }
            AttrName::OneOf(names) => {
                (foreign.on_classes).extend(names.iter().cloned().map(StoredName::Named));
            }
            AttrName::Built { head, tail } => {
                foreign.on_classes.insert(StoredName::Built {
                    head: head.clone(),
                    tail: tail.clone(),
                });
            }
            _ => {
                let new = !self.names_function(name, obj);
                let classes = self.class_objects(obj).into_iter();
                (foreign.unnamed_on_classes).extend(classes.map(|c| (c, new)));
            }
        }
    }

    /// Whether the code names the class whose object the receiver `obj` is: by the name of a class
    /// of the module or of an import, or as the class a method of it runs on. The facts of the
    /// modules then tie a store through it to the class ([`ClassDecl::class_stores`],
    /// [`ProjectDecls::rebound_elsewhere`]).
    fn names_class(&self, obj: VarId) -> bool {
        let selfs = self.s.selfs.as_ref();
        let shape = &self.s.shape;
        let named = match shape.inst(shape.copy_root(obj)).map(|i| &i.kind) {
            Some(InstKind::LoadGlobal { name, .. } | InstKind::LoadName { name, .. }) => {
                self.decls.classes.contains_key(name) || self.decls.imports.contains_key(name)
            }
            made => matches!(made, Some(InstKind::MakeClosure { .. })),
        };
        named || selfs.is_some_and(|(_, selfs)| selfs.contains(&obj)) || self.own_class_read(obj)
    }

    /// The project classes, by fqn, the receiver `obj` is known to be the class object of or of
    /// a subclass of: a class's name (`Stream`), `cls` of a class method, and the first
    /// parameter of the methods Python hands a class first ([`CLASS_FIRST_METHODS`]). A store
    /// on a subclass is seen through the lookup of any class whose MRO holds it, which holds the
    /// class too.
    fn class_objects(&self, obj: VarId) -> Vec<String> {
        let project = self.cx.project;
        if let Some((class, selfs)) = &self.s.selfs
            && selfs.contains(&obj)
        {
            return vec![format!("{}.{class}", self.cx.module_name())];
        }
        let class = |c: &str| project.is_project_class(c).then(|| project.canonical(c));
        match self.types.ty(obj) {
            Some(Ty::Ref(c) | Ty::Class(c)) => class(c).into_iter().collect(),
            Some(Ty::OneOf(names)) => names.iter().filter_map(|c| class(c)).collect(),
            _ => Vec::new(),
        }
    }

    /// What the receiver `obj` of a store may be ([`StoreTie`]): project classes where it is
    /// established as their class object ([`Self::known_class_objects`]); a name outside the
    /// project; the parameter of the function, or the class of one (`type(client)`); else any
    /// object. `type(self)` and `self.__class__` in a method that gets an instance first may be
    /// the class of any instance the method runs on, also one of a class whose body borrows the
    /// method (`patch = Mixin.patch`): any object too, as a parameter of a method is, whose calls
    /// heki does not note.
    fn store_tie(&self, obj: VarId) -> StoreTie {
        let read = class_read(&self.s.shape, obj);
        if self.known_class_objects(obj) {
            return match read.is_some_and(|v| self.is_own_instance(v)) {
                true => StoreTie::Any,
                false => StoreTie::Classes(self.class_objects(obj)),
            };
        }
        if let Some(Ty::Ref(c) | Ty::Class(c)) = self.types.ty(obj)
            && outside_project(self.cx.project, c)
        {
            return StoreTie::Library(c.clone());
        }
        (self.own_param_of(read.unwrap_or(obj)))
            .filter(|_| self.s.f.owner_class_qualname.is_none())
            .map_or(StoreTie::Any, |(fqn, k)| StoreTie::Param(fqn, k))
    }

    /// Whether `name` is one of a function `obj` has already.
    fn names_function(&self, name: &AttrName<'_>, obj: VarId) -> bool {
        let root = |v| self.s.shape.copy_root(v);
        matches!(name, AttrName::FunctionOf(of) if root(*of) == root(obj))
    }

    /// Files a store under `name` through `obj` that its declarations do not name the class of
    /// ([`StoresElsewhere::tied_stores`]), but the names [`Self::untyped_value`] files: a special
    /// method through a receiver that may be a class object, and any name on a library class or
    /// an instance of one, `*` for a name heki cannot read. Python looks a special method up on
    /// the class: one stored on an instance (`client.__init__ = f`) runs for no call.
    fn tied(&self, foreign: &mut Foreign, obj: VarId, name: &AttrName<'_>) {
        let (project, kb) = (self.cx.project, self.cx.kb);
        let mut names: Vec<String> = match name {
            AttrName::Named(n) => vec![n.to_string()],
            AttrName::OneOf(names) => names.clone(),
            AttrName::Built { head, tail } => vec![format!("{head}*{tail}")],
            _ => vec!["*".to_owned()],
        };
        if matches!(name, AttrName::Built { .. }) && name.may_be("__new__") {
            names.push("__new__".to_owned());
        }
        let tie = self.may_be_class(obj).then(|| self.store_tie(obj));
        let its_function = self.names_function(name, obj);
        let mut file = |tie: &StoreTie, n: &str| {
            let name = match its_function {
                true => TiedName::ItsFunctions,
                false => TiedName::Pattern(n.to_owned()),
            };
            (foreign.tied_stores).insert((tie.clone(), name, true));
        };
        let global = self.global_receiver(obj).map(StoreTie::Global);
        for n in &names {
            let unread = n.contains('*');
            (global.iter().filter(|_| unread)).for_each(|tie| file(tie, n));
            if let Some(tie) = &tie {
                let param = matches!(tie, StoreTie::Param(..));
                let any = param || *tie == StoreTie::Any;
                if n == "__new__" || (any && is_special_name(n)) || (param && unread) {
                    file(tie, n);
                }
            }
        }
        let (on_class, classes) = match (&tie, self.types.ty(obj)) {
            (Some(StoreTie::Library(c)), _) => (true, vec![c.as_str()]),
            (_, Some(Ty::OneOf(named))) => (true, named.iter().map(String::as_str).collect()),
            _ => {
                let members = self.types.ty(obj).map_or(&[][..], Ty::members).iter();
                (false, members.map(|o| o.class.as_str()).collect())
            }
        };
        // On an instance of a project class, a name heki cannot read may be one the methods of
        // the class's library base look up. A method storing on its own `self` gives its class
        // attributes it expects, and the keys of such an instance's namespace add none.
        if let Some(unread) = names.iter().find(|n| n.contains('*'))
            && !on_class
            && !self.is_own_instance(obj)
        {
            let copies = |c: &str| matches!(name, AttrName::KeyOf(of) if of.iter().all(|s| project.keys_exist_in(s, c)));
            let adds = |c: &&&str| project.is_project_class(c) && !copies(c);
            let own: Vec<String> = (classes.iter().filter(adds).map(|c| (*c).to_owned())).collect();
            if !own.is_empty() {
                file(&StoreTie::Classes(own), unread);
            }
        }
        let library = |c: &&str| !project.is_project_class(c) && !of_any_class(c);
        for class in (classes.into_iter().filter(library)).flat_map(|c| kb.classes_named(c)) {
            let tie = StoreTie::Library(class);
            for n in (names.iter()).filter(|n| on_class || !is_special_name(n)) {
                file(&tie, n);
            }
        }
    }

    /// Files a store under `attr` through `obj`, annotated with a project class: an object of
    /// another class a call hands the parameter takes it ([`StoreTie::Handed`]), and any object
    /// does where the annotation allows one (`Holder | Any`).
    fn past_annotation(&self, foreign: &mut Foreign, obj: VarId, attr: &str, callable: bool) {
        let members = self.types.ty(obj).map_or(&[][..], Ty::members);
        let any = members.iter().any(|o| of_any_class(&o.class));
        let tie = match self.store_tie(obj) {
            _ if members.is_empty() || is_special_name(attr) => return,
            StoreTie::Param(f, k) => StoreTie::Handed(f, k, any),
            tie @ StoreTie::Any if any => tie,
            _ => return,
        };
        (foreign.tied_stores).insert((tie, TiedName::Pattern(attr.to_owned()), callable));
    }

    /// Whether `v` is the instance a method gets first (`self`, not in the methods Python hands
    /// a class first, [`CLASS_FIRST_METHODS`]).
    fn is_own_instance(&self, v: VarId) -> bool {
        (self.s.selfs.as_ref()).is_some_and(|(_, selfs)| {
            !CLASS_FIRST_METHODS.contains(&self.s.f.name.as_str())
                && (selfs.contains(&v) || selfs.contains(&self.s.shape.copy_root(v)))
        })
    }

    /// Whether `obj` is `type(inst)` or `inst.__class__` of such an instance.
    fn own_class_read(&self, obj: VarId) -> bool {
        class_read(&self.s.shape, obj).is_some_and(|v| self.is_own_instance(v))
    }

    /// The function, by fqn, and the position of its own parameter `obj` is
    /// ([`HookSite::through_param`]).
    fn own_param_of(&self, obj: VarId) -> Option<(String, u8)> {
        let f = self.s.f;
        let root = self.s.shape.copy_root(obj);
        let k = super::binding::own_param(f, root)?;
        let fqn = format!("{}.{}", self.cx.module_name(), super::func_qualname(f));
        Some((self.cx.project.canonical(&fqn), k))
    }

    /// Notes the project classes the call hands as class objects to the parameters of a
    /// project function it may call ([`StoresElsewhere::handed_classes`]), by position before
    /// any unpacking or by keyword, and the classes of the instances it hands to those the
    /// function stores through ([`StoresElsewhere::handed_instances`]).
    fn hand_objects(
        &self,
        out: &mut Sink<'_>,
        callees: &[String],
        args: &[VarId],
        kwargs: &[(Option<String>, VarId)],
        star_from: Option<u8>,
    ) {
        let project = self.cx.project;
        let instances = |v: VarId| {
            let members = self.types.ty(v).map_or(&[][..], Ty::members).iter();
            let classes = members.flat_map(|o| match project.is_project_class(&o.class) {
                // A name only a library base binds is looked up on that base.
                true => (project.mro(&project.canonical(&o.class)).iter())
                    .filter(|c| !project.is_project_class(c))
                    .flat_map(|c| self.cx.kb.classes_named(c))
                    .chain([project.canonical(&o.class)])
                    .collect(),
                false => self.cx.kb.classes_named(&o.class),
            });
            classes.collect::<Vec<_>>()
        };
        let unpacked = star_from.is_some() || kwargs.iter().any(|(k, _)| k.is_none());
        let arguments = super::binding::Arguments {
            positional: star_from.map_or(args.len(), |s| args.len().min(usize::from(s))),
            first: 0,
            keywords: kwargs,
            unpacked,
        };
        for fqn in callees {
            let fqn = project.canonical(fqn);
            let Some((module, qualname)) = project.split_module(&fqn) else {
                continue;
            };
            let Some(decl) = module.functions.get(qualname) else {
                continue;
            };
            for k in 0..64u8 {
                let v = match arguments.bound(decl, k) {
                    super::binding::Bound::Position(p) => args[p],
                    super::binding::Bound::Keyword(i) => kwargs[i].1,
                    _ => continue,
                };
                let (to, classes) = match self.known_class_objects(v) {
                    true => (&mut out.foreign.handed_classes, self.class_objects(v)),
                    false if decl.stores_on_params & (1u64 << k) != 0 => {
                        (&mut out.foreign.handed_instances, instances(v))
                    }
                    false => continue,
                };
                to.extend(classes.into_iter().map(|c| (fqn.clone(), k, c)));
            }
        }
    }

    /// The project class, canonical, that the module `module` holds under `name`: what calling
    /// `module.name(...)` constructs.
    fn module_class(&self, module: VarId, name: &str) -> Option<String> {
        let project = self.cx.project;
        let class = match self.types.ty(module) {
            Some(Ty::Ref(m)) if project.module(m).is_some() => format!("{m}.{name}"),
            _ => return None,
        };
        project
            .is_project_class(&class)
            .then(|| project.canonical(&class))
    }

    /// Notes the project classes whose instances a construction gives a state their library
    /// base's catalog rows do not describe ([`StoresElsewhere::state_set_on`]): the `classes`
    /// the called class object makes, when one passes an argument a case of the row of the
    /// first library class along its MRO with such cases tests to pick the state
    /// (`heki_kb::ArgCase::return_type`), or unpacks arguments, which may be one.
    fn constructed_state(
        &self,
        out: &mut Sink<'_>,
        classes: Vec<String>,
        args: &[VarId],
        kwargs: &[(Option<String>, VarId)],
        star_from: Option<u8>,
    ) {
        let project = self.cx.project;
        let unpacked = star_from.is_some() || kwargs.iter().any(|(k, _)| k.is_none());
        let positional = star_from.map_or(args.len(), |s| args.len().min(usize::from(s)));
        let passes = |case: &&heki_kb::ArgCase| {
            let by_name = |p: &String| kwargs.iter().any(|(k, _)| k.as_ref() == Some(p));
            unpacked
                || case.param.as_ref().is_some_and(by_name)
                || case.arg.is_some_and(|a| usize::from(a) < positional)
        };
        for class in classes {
            let mro = project.mro(&class);
            let library = mro.iter().filter(|c| !project.is_project_class(c));
            let picks_state = |c: &String| {
                let cases = &self.cx.kb.lookup(c)?.cases;
                let states: Vec<_> = (cases.iter()).filter(|k| k.return_type.is_some()).collect();
                (!states.is_empty()).then_some(states)
            };
            if library
                .filter_map(picks_state)
                .next()
                .is_some_and(|states| states.iter().any(passes))
            {
                out.foreign.state_set_on.insert(class);
            }
        }
    }

    /// Notes the classes of the receiver `recv` of a call of `method` that may give it a state the
    /// catalog rows of its class do not describe ([`StoresElsewhere::state_set_on`]): the row of
    /// the method along the class's MRO says it sets one
    /// (`heki_kb::EcosystemEntry::sets_receiver_state`) and no argument passes a case that keeps
    /// it (`session.mount(prefix, HTTPAdapter())` keeps it, an adapter of another class or one
    /// heki cannot tell does not). A project class is noted itself, the library class whose row
    /// it is for an instance of that class (any value of the class may be the instance). The
    /// instance is the first argument of a call through a class object
    /// (`requests.Session.mount(self, prefix, adapter)`) and the second of `super(Owner, self)`.
    /// A project class along whose MRO no class binds the method, `self` of a mixin, is noted
    /// when a row of the name sets a state the arguments do not keep: a subclass's MRO may put
    /// the library class after it.
    fn receiver_state(
        &self,
        out: &mut Sink<'_>,
        (recv, method): (VarId, &str),
        args: &[VarId],
        kwargs: &[(Option<String>, VarId)],
        star_from: Option<u8>,
    ) {
        let (project, kb) = (self.cx.project, self.cx.kb);
        if !kb.may_set_state(method) {
            return;
        }
        let positional = &args[..star_from.map_or(args.len(), |s| args.len().min(usize::from(s)))];
        let through_class = matches!(self.types.ty(recv), Some(Ty::Ref(c) | Ty::Class(c))
            if project.is_project_class(c) || kb.lookup(&format!("{c}.{method}")).is_some());
        let (instance, positional) = match (self.super_instance(recv), positional) {
            (Some(instance), _) => (instance, positional),
            (None, [instance, rest @ ..]) if through_class => (*instance, rest),
            _ => (recv, positional),
        };
        let passed = |case: &heki_kb::ArgCase| {
            let by_name = (case.param.as_ref())
                .and_then(|p| kwargs.iter().find(|(k, _)| k.as_ref() == Some(p)))
                .map(|(_, v)| *v);
            by_name.or_else(|| positional.get(usize::from(case.arg?)).copied())
        };
        let keeps = |case: &heki_kb::ArgCase| {
            let at = passed(case);
            let fact = heki_kb::ArgFact {
                class: at.and_then(|v| self.made(v)).map(str::to_owned),
                ..heki_kb::ArgFact::default()
            };
            at.is_some() && case.holds(&fact, heki_kb::sqlite::UriFlag::Off)
        };
        let sets = |kept: &[heki_kb::ArgCase]| !kept.iter().any(keeps);
        // A method's own `self` is an instance of its class, or of a subclass.
        let own = (self.s.selfs.as_ref())
            .filter(|(_, selfs)| selfs.contains(&instance))
            .filter(|_| !CLASS_FIRST_METHODS.contains(&self.s.f.name.as_str()))
            .map(|(class, _)| format!("{}.{class}", self.cx.module_name()));
        // `super().mount(...)` in a method sets it on the method's own instance.
        let own = own.or_else(|| match self.types.ty(instance) {
            Some(Ty::Super(class)) => Some(class.clone()),
            _ => None,
        });
        // Through `super()` the lookup starts past the method's own class.
        let past = usize::from(
            own.is_some()
                && (self.super_instance(recv).is_some()
                    || matches!(self.types.ty(instance), Some(Ty::Super(_)))),
        );
        let members = self.types.ty(instance).map_or(&[][..], Ty::members);
        let typed = (members.iter()).map(|o| o.class.clone());
        // A receiver heki cannot type: no type, or `Any` or `object`.
        let untyped = own.is_none()
            && match self.types.ty(instance) {
                None => true,
                Some(_) => !members.is_empty() && members.iter().all(|o| of_any_class(&o.class)),
            };
        for class in own.into_iter().chain(typed).map(|c| project.canonical(&c)) {
            let mro = project.mro(&class);
            let row = (mro.iter())
                .filter(|c| !project.is_project_class(c))
                .find_map(|c| Some((c, kb.lookup(&format!("{c}.{method}"))?)));
            let noted = match row {
                Some((library, row)) => (row.sets_receiver_state.as_deref())
                    .is_some_and(sets)
                    .then(|| match project.is_project_class(&class) {
                        true => class.clone(),
                        false => library.clone(),
                    }),
                None => {
                    let binds =
                        |c: &String| project.class(c).is_some_and(|d| d.members.contains(method));
                    (project.is_project_class(&class)
                        && !mro.iter().skip(past).any(binds)
                        && kb
                            .receiver_state_rows(method)
                            .any(|(_, kept, _)| sets(kept)))
                    .then_some(class)
                }
            };
            out.foreign.state_set_on.extend(noted);
        }
        // A receiver heki cannot type, a parameter its callers may hand any value, may be an
        // instance of each library class whose row sets the state, when the call's arguments
        // bind to the method's parameters (a mount of a web application passing `name=` is no
        // mount of a session), pass what the row's cases test, or may through unpacking, and no
        // case keeps it. What a global of a project module holds is known once the stores are in.
        let global = self.global_receiver(instance);
        if untyped || global.is_some() {
            let unpacked = star_from.is_some() || kwargs.iter().any(|(k, _)| k.is_none());
            let binds = |params: &[String]| {
                positional.len() <= params.len()
                    && (kwargs.iter()).all(|(k, _)| {
                        k.as_ref()
                            .is_none_or(|k| params[positional.len()..].contains(k))
                    })
            };
            let rows = kb.receiver_state_rows(method).filter(|(_, kept, params)| {
                binds(params)
                    && (unpacked || kept.iter().all(|c| passed(c).is_some()))
                    && sets(kept)
            });
            let rows = rows.map(|(library, ..)| library.to_owned());
            match global {
                Some(g) => (out.foreign.state_set_through).extend(rows.map(|c| (g.clone(), c))),
                None => out.foreign.state_set_on.extend(rows),
            }
        }
    }

    /// Notes the classes of the object `obj` whose container under `attr` the function changes in
    /// place, or hands to code that may change it, where the methods of a library class run the
    /// objects the container holds ([`heki_kb::keeping_delegates_in`]): `session.adapters[prefix]
    /// = adapter` sets a state on the session as `session.mount(prefix, adapter)` does
    /// ([`Self::receiver_state`]). Through a receiver of no class it counts as a store of the
    /// attribute ([`Self::untyped_value`]).
    fn changes_delegates(&self, foreign: &mut Foreign, obj: VarId, attr: &str) {
        let keeping: Vec<&str> = keeping_delegates_in(attr).collect();
        if keeping.is_empty() {
            return;
        }
        let project = self.cx.project;
        if let Some(global) = self.global_receiver(obj) {
            let held = keeping.iter().map(|c| (global.clone(), (*c).to_owned()));
            foreign.state_set_through.extend(held);
            return;
        }
        // Of the library classes along the MRO of `class`, those that keep such a container.
        let keeps = |class: &str| -> Vec<String> {
            (project.mro(class).iter())
                .filter(|c| !project.is_project_class(c))
                .flat_map(|c| self.cx.kb.classes_named(c))
                .filter(|c| keeping.contains(&c.as_str()))
                .collect()
        };
        let members = self.types.ty(obj).map_or(&[][..], Ty::members);
        for class in members.iter().map(|o| project.canonical(&o.class)) {
            match project.is_project_class(&class) {
                // A mixin's `self` may be an instance of a subclass that derives from such a
                // library class too (`class Client(OfflineMixin, requests.Session)`).
                true => (foreign.state_set_on).extend(
                    (self.instance_classes(&class).into_iter()).filter(|c| !keeps(c).is_empty()),
                ),
                false => foreign.state_set_on.extend(keeps(&class)),
            }
        }
        if self.holders(obj).is_empty() && self.library_instance(obj).is_none() {
            self.untyped_value(foreign, obj, attr, None);
        }
    }

    /// The instance `super(Owner, obj)` is a proxy of, when `recv` is one: `obj`.
    fn super_instance(&self, recv: VarId) -> Option<VarId> {
        let shape = &self.s.shape;
        match shape.inst(shape.copy_root(recv)).map(|i| &i.kind) {
            Some(InstKind::Call { callee, args, .. }) if callee == "super" && args.len() == 2 => {
                Some(args[1])
            }
            _ => None,
        }
    }

    /// Whether the receiver `obj` is established as the class object of project classes, or of
    /// their subclasses, and of nothing else ([`Self::class_objects`]): a class's name, `cls`
    /// of a class method, or `self` of a method Python hands a class first.
    fn known_class_objects(&self, obj: VarId) -> bool {
        let selfs = self.s.selfs.as_ref();
        if selfs.is_some_and(|(_, selfs)| selfs.contains(&obj)) {
            return true;
        }
        let project = self.cx.project;
        match self.types.ty(obj) {
            Some(Ty::Ref(c) | Ty::Class(c)) => project.is_project_class(c),
            Some(Ty::OneOf(names)) => names.iter().all(|c| project.is_project_class(c)),
            _ => false,
        }
    }

    /// Whether the receiver `obj` may be a class object: any value heki does not establish as
    /// an instance. `self` of a method (and `super()` there) is one, except in the methods
    /// Python hands a class first ([`CLASS_FIRST_METHODS`]), and so is a value of a class (what
    /// calling it makes, a parameter or an attribute annotated with it) unless the class may
    /// hold class objects: `type` and `abc.ABCMeta`, `Any`, `object`, and `Callable`
    /// ([`of_any_class`], [`is_any_callable`]), and a project protocol, which a class object
    /// may implement. A project module is none.
    fn may_be_class(&self, obj: VarId) -> bool {
        let selfs = self.s.selfs.as_ref();
        if selfs.is_some_and(|(_, selfs)| selfs.contains(&obj)) {
            // Inference types the first parameter of a class method as the class object.
            return CLASS_FIRST_METHODS.contains(&self.s.f.name.as_str());
        }
        let project = self.cx.project;
        let holds_classes = |o: &Obj| {
            matches!(o.class.as_str(), "builtins.type" | "abc.ABCMeta")
                || of_any_class(&o.class)
                || is_any_callable(&o.class)
                || project.protocol(&o.class).is_some()
        };
        match self.types.ty(obj) {
            Some(Ty::Super(_)) => selfs.is_none(),
            Some(Ty::Ref(m)) => project.module(m).is_none(),
            Some(t) if !t.members().is_empty() => t.members().iter().any(holds_classes),
            _ => true,
        }
    }

    /// What the receiver `obj` holds.
    fn holders(&self, obj: VarId) -> Vec<Holder<'c>> {
        if let Some((class, selfs)) = &self.s.selfs
            && selfs.contains(&obj)
        {
            return vec![Holder::Own {
                class,
                own_self: true,
            }];
        }
        match self.types.ty(obj) {
            Some(Ty::Inst(o)) => self.instance_holders(&o.class),
            Some(Ty::Union(os)) => (os.iter())
                .flat_map(|o| self.instance_holders(&o.class))
                .collect(),
            // `super()` in a method stands for its `self`.
            Some(Ty::Super(_)) => self
                .s
                .selfs
                .as_ref()
                .map(|(class, _)| Holder::Own {
                    class,
                    own_self: true,
                })
                .into_iter()
                .collect(),
            Some(Ty::Ref(m)) if self.cx.project.module(m).is_some() => {
                vec![Holder::Module(self.cx.project.canonical(m))]
            }
            _ => Vec::new(),
        }
    }

    /// Whether inference gives the receiver `obj` no class (a parameter without an annotation),
    /// or one any object is of (`object`, `Any`): it may be any class or any instance.
    fn of_no_class(&self, obj: VarId) -> bool {
        (self.types.ty(obj)).is_none_or(|t| t.obj().is_some_and(|o| of_any_class(&o.class)))
    }

    /// Whether the receiver `obj`, which holds no instance of a class whose stores are joined
    /// ([`Self::holders`]), may hold an instance: inference gives it no class (a parameter
    /// without an annotation), or classes outside the project (`object` and `Any` too, which any
    /// object is of) or protocols. A store through it may bind on an instance of any class.
    fn of_no_project_class(&self, obj: VarId) -> bool {
        (self.types.ty(obj)).is_none_or(|t| !t.members().is_empty())
    }

    /// The classes outside the project the receiver `obj` is an instance of, when inference
    /// types it as an instance of such classes and nothing else (`threading.local()`,
    /// `types.SimpleNamespace()`, an `argparse.Namespace` parameter) and it is at hand
    /// ([`Self::at_hand`]) or read from one attribute or global ([`Self::one_load`]): no class
    /// of any object (`Any`, `object`), no value whose class may be another (an open value:
    /// [`Ty::is_open`]), and no value that may be a class object ([`Self::may_be_class`]:
    /// `type`, `Callable`, a protocol). A store through it binds on an object of those classes,
    /// which is an instance of a project class only where
    /// [`ProjectDecls::library_object_may_be`] says one may be; `None` binds none (the store
    /// raises).
    fn library_instance(&self, obj: VarId) -> Option<Vec<String>> {
        let project = self.cx.project;
        let t = self.types.ty(obj).filter(|t| !t.is_open())?;
        let outside = |o: &Obj| !project.is_project_class(&o.class) && !of_any_class(&o.class);
        let members = t.members();
        let classes: Vec<String> = (members.iter())
            .filter(|o| o.class != "builtins.NoneType")
            .map(|o| o.class.clone())
            .collect();
        let known = !classes.is_empty()
            && members.iter().all(outside)
            && !self.may_be_class(obj)
            && (self.at_hand(obj) || self.one_load(obj).is_some());
        known.then_some(classes)
    }

    /// The fqn of the global of a project module the receiver `obj` reads, which inference
    /// types as no value: what the global holds is not known before every module's stores are
    /// ([`StoreTie::Global`]).
    fn global_receiver(&self, obj: VarId) -> Option<String> {
        let Some(Ty::Ref(fqn)) = self.types.ty(obj) else {
            return None;
        };
        self.cx.project.split_module(fqn).map(|_| fqn.clone())
    }

    /// The holders of an instance of the class `class`: [`Self::instance`]; for a value that
    /// may be any module, [`Holder::AnyModule`] and each project subclass of `types.ModuleType`
    /// (`sys.modules[__name__].__class__ = LazyModule`), as a receiver of the class is.
    fn instance_holders(&self, class: &str) -> Vec<Holder<'c>> {
        if !is_any_module(class) {
            return self.instance(class).into_iter().collect();
        }
        let subclasses = self.cx.project.subclasses_of(class, self.cx.asker());
        let mut out: Vec<Holder<'c>> = (subclasses.iter())
            .filter_map(|c| self.instance(c))
            .collect();
        out.push(Holder::AnyModule);
        out
    }

    /// The holder of an instance of the class `class` ([`ProjectDecls::instance_store_class`]).
    fn instance(&self, class: &str) -> Option<Holder<'c>> {
        let project = self.cx.project;
        let class = project.instance_store_class(class)?;
        let own = class
            .strip_prefix(self.cx.module_name())
            .and_then(|rest| rest.strip_prefix('.'))
            .and_then(|q| self.decls.classes.get_key_value(q));
        Some(match own {
            Some((qualname, _)) => Holder::Own {
                class: qualname,
                own_self: false,
            },
            None => Holder::Class(class),
        })
    }

    /// A store of `value` in the attribute `attr` of what `obj` holds.
    fn named(&self, out: &mut Sink<'_>, obj: VarId, attr: &str, value: VarId, guarded: Guard) {
        let global = self.global_value(attr, value, self.unfixed.dynamic);
        let copy = self.copies_own(obj, attr, value);
        let stored = StoredValue {
            ty: if copy { None } else { self.types.stored(value) },
            may_be_none: self.may_be_none(value),
            copy,
            var: value,
        };
        self.unfollowed_value(out.foreign, attr, value);
        self.store_through(out, obj, attr, stored, global, guarded);
    }

    /// Whether `value` reads `attr` on a receiver of the one class `obj` holds
    /// (`second.client = first.client`): the copy binds a value of a type the stores of the
    /// class give, so it widens nothing, as a set joined with itself is itself. Only for a
    /// class with no project subclass, a name no project property has, and no read through
    /// `super()`: through a receiver of a base the value may be what a sibling class stores, a
    /// getter computes its value, and `super()` reads what the bases bind.
    fn copies_own(&self, obj: VarId, attr: &str, value: VarId) -> bool {
        let shape = &self.s.shape;
        let Some(InstKind::AttrLoad {
            obj: from,
            attr: read,
            ..
        }) = shape.inst(shape.copy_root(value)).map(|i| &i.kind)
        else {
            return false;
        };
        let class = |v: VarId| match self.holders(v).as_slice() {
            [Holder::Own { class, .. }] => Some(format!("{}.{class}", self.cx.module_name())),
            [Holder::Class(class)] => Some(class.clone()),
            _ => None,
        };
        let project = self.cx.project;
        // `super().client` looks the name up past the instance's class, not in the instance.
        let past_own_class = matches!(self.types.ty(*from), Some(Ty::Super(_)));
        read == attr
            && !past_own_class
            && class(obj).is_some_and(|c| {
                class(*from).is_some_and(|f| f == c)
                    && project.direct_subclasses(&c, Asker::Tests).is_empty()
            })
            && !project.names_property(attr)
    }

    /// Whether `value` may be `None`, which its type leaves out: the `None` constant reaches it
    /// through copies and branches (`Database(url) if url else None`). A value typed by an
    /// annotation allowing `None` is the class it names, as everywhere receivers are typed. Past
    /// the budget it may be.
    fn may_be_none(&self, value: VarId) -> bool {
        let shape = &self.s.shape;
        let none = |v: VarId| {
            matches!(
                shape.inst(v).map(|i| &i.kind),
                Some(InstKind::Const {
                    literal: heki_ir::ConstLiteral::None,
                    ..
                })
            )
        };
        self.reached_by(value, none, |_| None)
    }

    /// Whether a call of the attribute a store binds to `value` may run it: an object heki
    /// names, a function or a class among them, a partial or getter object, or a `Callable`; or a
    /// value of a type heki does not know, of any class or of a protocol (any class implementing
    /// it) that may come from a caller ([`Self::may_be_handed`]), which may make it any function
    /// (`def install(obj, callback=quiet): obj.save = callback`).
    fn may_be_callable(&self, value: &StoredValue<'_>) -> bool {
        let project = self.cx.project;
        value.ty.is_some_and(|t| match t {
            Some(t) => {
                matches!(
                    t.through_open(),
                    Ty::Ref(_) | Ty::Class(_) | Ty::OneOf(_) | Ty::Partial(..) | Ty::Getter(_)
                ) || (t.members().iter()).any(|o| is_any_callable(&o.class))
                    || ((t.members().iter())
                        .any(|o| of_any_class(&o.class) || project.is_protocol(&o.class))
                        && self.may_be_handed(value.var))
            }
            None => self.may_be_handed(value.var),
        })
    }

    /// Whether `value` may come from a caller: a parameter of the function (what a caller passes
    /// or its default) or a variable of an enclosing function it reads (`hook` in `def
    /// make(hook): def install(obj): obj.save = hook`), reached through copies and branches
    /// (`callback or quiet`), or read out of one: an item, an element, an attribute, or what a
    /// method of it returns (`args[0]`, `kwargs["flush"]`, `for hook in hooks`,
    /// `options.on_save`, `kwargs.get("flush")`). Past the budget it may. Each value is walked
    /// once, so many stores of it spend no more of the budget.
    fn may_be_handed(&self, value: VarId) -> bool {
        let shape = &self.s.shape;
        let handed = |v: VarId| {
            matches!(shape.def(v), Def::Param)
                || matches!(
                    shape.inst(v).map(|i| &i.kind),
                    Some(InstKind::LoadDeref { .. })
                )
        };
        let read_out_of = |v: VarId| match &shape.inst(v)?.kind {
            InstKind::SubscriptLoad { obj, .. } | InstKind::AttrLoad { obj, .. } => Some(*obj),
            InstKind::MethodCall { recv, .. } => Some(*recv),
            InstKind::IterNext { iter, .. } => Some(*iter),
            InstKind::MakeIter { iterable, .. } => Some(*iterable),
            _ => None,
        };
        *(self.handed.borrow_mut().entry(value))
            .or_insert_with(|| self.reached_by(value, handed, read_out_of))
    }

    /// Whether `value` may be a callable at all: any value but one certainly no callable, the
    /// test of the stores that leave a call of the name no exact claim on its targets
    /// ([`ProjectDecls::callable_stored_on`]). That is a value of a type whose every
    /// instance lacks `__call__` ([`ProjectDecls::never_has`]: a constant, a display, what
    /// `len()` returns, an instance of a project class without it), or a data value a loader
    /// builds ([`Self::loaded_data`]). A value heki does not type, a named object, a `Callable`,
    /// or a value of any class, of a protocol or of a library class may be one
    /// (`get_hook(options)`, `next(iter(hooks))`, `getattr(settings, "on_save", quiet)`, a
    /// parameter). Stored through `obj`, which may be a class object, one with `__get__` may give
    /// a callable too: the lookup on an instance returns what it returns.
    fn may_hold_callable(&self, obj: VarId, value: &StoredValue<'_>) -> bool {
        self.may_have("__call__", value)
            || (self.may_be_class(obj) && self.may_have("__get__", value))
    }

    /// Whether `value` may be one of a class with `method`.
    fn may_have(&self, method: &str, value: &StoredValue<'_>) -> bool {
        let (project, asker, kb) = (self.cx.project, self.cx.asker(), self.cx.kb);
        let lacks = |o: &Obj| project.never_has(&o.class, method, asker, kb);
        let no_callable =
            |t: &Ty| !t.is_open() && !t.members().is_empty() && t.members().iter().all(lacks);
        value
            .ty
            .is_some_and(|t| !t.is_some_and(no_callable) && !self.loaded_data(value.var))
    }

    /// Whether `value` is what a call of a data loader the catalog lists returns, with no keyword
    /// (`json.loads(text)`, `EcosystemEntry::data_value`): a JSON value, of which no kind is
    /// callable. A keyword may hand the loader a hook that returns any object (`object_hook`).
    fn loaded_data(&self, value: VarId) -> bool {
        let shape = &self.s.shape;
        (shape.inst(shape.copy_root(value)))
            .and_then(|i| super::plain_callee(&i.kind, |v| self.vals.get(&v)))
            .and_then(|(callee, ..)| self.cx.catalog(&callee.fqn()))
            .is_some_and(|e| e.data_value.is_some())
    }

    /// Whether a value `source` picks reaches `value` through copies and branches, and from the
    /// value an instruction reads (`also`). Past the budget one may.
    fn reached_by(
        &self,
        value: VarId,
        source: impl Fn(VarId) -> bool,
        also: impl Fn(VarId) -> Option<VarId>,
    ) -> bool {
        let shape = &self.s.shape;
        let f = self.s.f;
        let next = |v: VarId, out: &mut Vec<VarId>| match shape.def(v) {
            Def::Phi(b, i) => {
                let phi = &f.blocks[b.0 as usize].phis[i as usize];
                out.extend(phi.incoming.iter().map(|(_, x)| *x));
            }
            Def::Inst(..) => {
                if let Some(InstKind::Copy { src, .. }) = shape.inst(v).map(|i| &i.kind) {
                    out.push(*src);
                }
                out.extend(also(v));
            }
            Def::Param | Def::None => {}
        };
        let visit = |v: VarId| match source(v) {
            true => Visit::Stop(()),
            false => Visit::Expand,
        };
        reach(&self.budget, [value], next, visit) != Answer::Known(None)
    }

    /// Notes a store of `value` (`None`: what an in-place operator gives on the attribute's own
    /// value) under `attr` through `obj`, a receiver that holds no instance of a class whose
    /// stores are joined ([`Self::holders`]), for the code that reads or calls the name
    /// ([`StoresElsewhere::tied_stores`]). A value that may be a callable leaves a call of
    /// the name no exact claim on its targets. One that may be a function a caller hands, or a
    /// named one, also leaves what the call returns open
    /// ([`StoresElsewhere::untyped_callables`]). A special method stored through a parameter
    /// binds on the classes handed to it ([`ProjectDecls::hooked_class`]); on an instance it
    /// binds nothing a lookup finds.
    fn untyped_value(
        &self,
        foreign: &mut Foreign,
        obj: VarId,
        attr: &str,
        value: Option<&StoredValue<'_>>,
    ) {
        if is_special_name(attr) || !self.of_no_project_class(obj) {
            return;
        }
        let opens = self.of_no_class(obj) && value.is_some_and(|v| self.may_be_callable(v));
        let callable = opens || value.is_some_and(|v| self.may_hold_callable(obj, v));
        let tie = match self.store_tie(obj) {
            // Only `__get__` makes it one, on a class object alone, as a special method.
            StoreTie::Param(f, k)
                if callable && !value.is_some_and(|v| self.may_have("__call__", v)) =>
            {
                StoreTie::Handed(f, k, true)
            }
            tie => tie,
        };
        match &tie {
            StoreTie::Param(fqn, k) if opens => {
                let stored = (fqn.clone(), *k, attr.to_owned());
                foreign.param_callables.insert(stored);
            }
            _ if opens => {
                foreign.untyped_callables.insert(attr.to_owned());
            }
            _ => {}
        }
        (foreign.tied_stores).insert((tie, TiedName::Pattern(attr.to_owned()), callable));
    }

    /// A store of a value `value` in the attribute `attr` of what `obj` holds; `global` is
    /// what it binds when `obj` is the module itself. A receiver of no class heki knows may be
    /// an instance of any class ([`StoresElsewhere::untyped_attrs`]); one of classes outside the
    /// project only binds on an object of them ([`StoresElsewhere::untyped_on`],
    /// [`Self::library_instance`]). Either may be an instance of one whose
    /// `__setattr__` rejects stores when the store gets past it
    /// ([`StoresElsewhere::untyped_past_guard`]). One reading a global of a project module is
    /// noted by the global too, for the classes it holds to be found later
    /// ([`StoreTie::Global`]). One of a class heki types, read from one
    /// attribute or global ([`Self::one_load`]), is noted with that name: code may have stored
    /// another object there ([`StoresElsewhere::through_loads`]). One through any receiver but
    /// the `self` of a constructor leaves the name one whose values heki does not follow
    /// ([`StoresElsewhere::unfollowed`]).
    fn store_through(
        &self,
        out: &mut Sink<'_>,
        obj: VarId,
        attr: &str,
        value: StoredValue<'_>,
        global: Option<Option<Ty>>,
        guarded: Guard,
    ) {
        self.changes_listing(out, obj, attr);
        let module = self.cx.module_name();
        let holders = self.holders(obj);
        // Through a parameter of a function that is no method, of no class heki knows or typed
        // as any module: a global of each project module a call hands it
        // ([`StoresElsewhere::param_globals`]).
        let any_module = |h: &Holder<'_>| matches!(h, Holder::AnyModule);
        let through_param = (holders.is_empty() || holders.iter().any(any_module))
            .then(|| self.own_param_of(obj))
            .flatten()
            .filter(|_| self.s.f.owner_class_qualname.is_none());
        let library = (holders.is_empty()).then(|| self.library_instance(obj));
        if library != Some(None)
            && let Some((owners, read)) = self.one_load(obj)
        {
            let through = out
                .foreign
                .through_loads
                .entry(attr.to_owned())
                .or_default();
            through.extend(owners.into_iter().map(|o| (o, read.to_owned())));
        }
        let own = |h: &Holder<'_>| matches!(h, Holder::Own { .. });
        let on_self = |(_, selfs): &(&str, FxHashSet<VarId>)| selfs.contains(&obj);
        let constructs = self.s.at_init && self.s.selfs.as_ref().is_some_and(on_self);
        if !holders.is_empty() && !(holders.iter().all(own) && constructs) {
            out.foreign.unfollowed.insert(attr.to_owned());
        }
        let callable = self.may_hold_callable(obj, &value);
        if holders.is_empty() {
            // Through a global, the store is filed under the classes the global holds
            // ([`ProjectDecls::file_stores_on_held_objects`]).
            let library = library.flatten();
            // What a receiver read from an attribute or a global holds is what the types say
            // only while no code stores another object there.
            let known = library.is_some() && self.at_hand(obj);
            if !known && self.class_objects(obj).is_empty() && self.global_receiver(obj).is_none() {
                (out.foreign.untyped_on_instances).insert(attr.to_owned());
            }
            match library {
                Some(classes) => {
                    let on = out.foreign.untyped_on.entry(attr.to_owned()).or_default();
                    for class in classes {
                        let class = self
                            .cx
                            .kb
                            .api_class(&class)
                            .map_or(class.clone(), str::to_owned);
                        *on.entry(class).or_default() |= callable;
                    }
                }
                None => {
                    out.foreign.untyped.insert(attr.to_owned());
                }
            }
            if guarded == Guard::Skipped {
                out.foreign.untyped_past_guard.insert(attr.to_owned());
            }
            if !known {
                self.untyped_value(out.foreign, obj, attr, Some(&value));
            }
            if let Some(global) = self.global_receiver(obj) {
                let name = TiedName::Pattern(attr.to_owned());
                (out.foreign.tied_stores).insert((StoreTie::Global(global), name, callable));
            }
        } else {
            self.past_annotation(out.foreign, obj, attr, callable);
        }
        let StoredValue {
            ty: value,
            may_be_none,
            copy,
            ..
        } = value;
        // A store of `None` itself binds no type, and neither does a copy (`copy`).
        let may_be_none = may_be_none || (value.is_none() && !copy);
        if let Some((fqn, k)) = through_param {
            let stored = (out.foreign.param_globals)
                .entry((fqn, k, attr.to_owned()))
                .or_default();
            stored.stored.add(value);
            stored.none |= may_be_none;
        }
        for holder in holders {
            match holder {
                Holder::Own { class, own_self } => {
                    let target = StoreTarget::Attr(class.to_owned(), attr.to_owned());
                    let establishing = own_self && self.s.at_init;
                    if !own_self || may_be_none {
                        out.own.unowned.insert(target.clone());
                    }
                    out.own.store(target, establishing, value);
                }
                Holder::Module(m) if m == module => {
                    if !self.decls.binds_at_end(attr) && !self.in_module_hook() {
                        match is_special_name(attr) {
                            true => out.foreign.binds_unnamed = true,
                            false => {
                                let own = &mut out.foreign.unnamed_stores.own_globals;
                                own.insert(attr.to_owned());
                            }
                        }
                    }
                    out.own.store(
                        StoreTarget::Global(attr.to_owned()),
                        false,
                        global.as_ref().map(Option::as_ref),
                    );
                }
                Holder::Module(m) => {
                    let stored = out
                        .foreign
                        .globals
                        .entry(format!("{m}.{attr}"))
                        .or_default();
                    stored.stored.add(value);
                }
                Holder::Class(class) => {
                    let stored = out
                        .foreign
                        .attrs
                        .entry(class)
                        .or_default()
                        .entry(attr.to_owned())
                        .or_default();
                    stored.stored.add(value);
                    stored.none |= may_be_none;
                    stored.past_guard |= guarded == Guard::Skipped;
                    stored.copied |= copy;
                }
                Holder::AnyModule => {
                    out.foreign.any_module_globals.insert(attr.to_owned());
                }
            }
        }
    }

    /// A deletion of the attribute `name` of what `obj` holds. It binds no value: a read after
    /// it finds the class-level binding of the name along the MRO of the instance's class, or
    /// raises ([`ProjectDecls::class_binding`]). So it binds nothing where no class an instance
    /// of the receiver's class may be of binds the name at class level; one that does leaves
    /// the attribute holding more than the stores bind: unowned for a class of the module (also
    /// through `self`, [`ClassDecl::unowned_attrs`]), and noted for one of another module
    /// ([`StoredElsewhere::deleted`]). A deletion through a receiver of no class heki knows is
    /// noted by name, for each class to decide when its attribute is read
    /// ([`StoresElsewhere::untyped_deleted`]). One under a name heki cannot read deletes each
    /// name the classes may bind ([`ProjectDecls::deletable_names`]), and may delete any
    /// attribute ([`Self::unnamed`]) past a class heki does not know or the budget, or through
    /// a receiver of no class heki knows. A read of a global after its deletion raises, so
    /// that binds nothing.
    fn deleted(&self, out: &mut Sink<'_>, obj: VarId, name: &AttrName<'_>) {
        let named: Option<Vec<&str>> = match name {
            AttrName::Named(attr) => Some(vec![attr]),
            AttrName::OneOf(attrs) => Some(attrs.iter().map(String::as_str).collect()),
            _ => None,
        };
        let holders = self.holders(obj);
        if holders.is_empty() {
            let Some(attrs) = &named else {
                return self.unnamed(out, obj, None, name, Unnamed::Delete);
            };
            out.foreign
                .untyped_deleted
                .extend(attrs.iter().map(|attr| (*attr).to_owned()));
            return;
        }
        let mut unowned: Vec<StoreTarget> = Vec::new();
        let mut foreign: Vec<(String, &str)> = Vec::new();
        for holder in holders {
            let (own, class) = match holder {
                Holder::Own { class, .. } => {
                    let fqn = format!("{}.{class}", self.cx.module_name());
                    (Some(class), self.cx.project.canonical(&fqn))
                }
                Holder::Class(class) => (None, class),
                // A read of a global after its deletion raises.
                Holder::Module(_) | Holder::AnyModule => continue,
            };
            let instances = self.instance_classes(&class);
            let attrs = match &named {
                Some(attrs) => attrs.clone(),
                None => match self.deletable_names(&instances) {
                    Some(names) => names,
                    None => return self.unnamed(out, obj, None, name, Unnamed::Delete),
                },
            };
            let deleted = out.foreign.deleted_attrs.entry(class.clone()).or_default();
            deleted.extend(attrs.iter().map(|attr| (*attr).to_owned()));
            for attr in attrs {
                let binds = match self.class_may_bind(&instances, attr) {
                    Some(binds) => binds,
                    None if named.is_some() => true,
                    None => return self.unnamed(out, obj, None, name, Unnamed::Delete),
                };
                match own {
                    Some(own) if binds => {
                        unowned.push(StoreTarget::Attr(own.to_owned(), attr.to_owned()));
                    }
                    None if binds => foreign.push((class.clone(), attr)),
                    _ => {}
                }
            }
        }
        out.own.unowned.extend(unowned);
        for (class, attr) in foreign {
            let deleted = out.foreign.attrs.entry(class).or_default();
            deleted.entry(attr.to_owned()).or_default().deleted = true;
        }
    }

    /// The classes an instance a receiver of the canonical project class `class` holds may be
    /// of: it and its project subclasses.
    fn instance_classes(&self, class: &str) -> Vec<String> {
        let mut out = self.cx.project.subclasses_of(class, Asker::Tests);
        out.push(class.to_owned());
        out
    }

    /// The names [`ProjectDecls::deletable_names`] gives the classes `instances`, `None` for a
    /// class heki does not know and past the budget, which each name takes a step of.
    fn deletable_names(&self, instances: &[String]) -> Option<Vec<&'c str>> {
        let names = self.cx.project.deletable_names(instances)?;
        self.budget
            .take(names.len())
            .then(|| names.into_iter().collect())
    }

    /// Whether a class-level binding of `attr` may give an instance of one of the classes
    /// `instances` a value once its own attribute is deleted ([`ProjectDecls::class_binding`]);
    /// `None` past the budget.
    fn class_may_bind(&self, instances: &[String], attr: &str) -> Option<bool> {
        let project = self.cx.project;
        for class in instances {
            if !self.budget.take(1) {
                return None;
            }
            if project.class_binding(class, attr) != ClassBinding::None {
                return Some(true);
            }
        }
        Some(false)
    }

    /// A store of an attribute heki cannot name or pair with its value (`name`:
    /// [`AttrName::KeyOf`], or any other: the keys of the pairs `ns.update(pairs)` stores, whose
    /// values heki does not follow) of what `obj` holds, binding `value` when one value is known
    /// (`__setstate__` restores from its state), or a deletion of one (`deletes`). One under a
    /// key of the namespace of an instance of the class or a subclass (a copy), and a deletion,
    /// add no attribute the class's instances do not have ([`ProjectDecls::keys_exist_in`]).
    fn unnamed(
        &self,
        out: &mut Sink<'_>,
        obj: VarId,
        value: Option<VarId>,
        name: &AttrName<'_>,
        how: Unnamed,
    ) {
        let deletes = how == Unnamed::Delete;
        // Code gets the namespace of a module it looks up to read it.
        if matches!(how, Unnamed::Store(_) | Unnamed::Namespace) {
            self.unnamed_site(out, obj, name, how);
        }
        // The walk over the instructions ties the stores that go through no namespace.
        if how == Unnamed::Namespace {
            self.tied(out.foreign, obj, name);
        }
        let sources = match name {
            AttrName::KeyOf(sources) => Some(sources),
            _ => None,
        };
        let holders = self.holders(obj);
        if holders.is_empty() {
            out.foreign.untyped_unnamed = true;
            if !matches!(how, Unnamed::Store(Guard::Runs) | Unnamed::Delete) {
                out.foreign.untyped_unnamed_past_guard = true;
            }
        }
        for holder in holders {
            match holder {
                Holder::Own { class, own_self } => {
                    let restores = own_self && value.is_some_and(|v| self.holds_state(v));
                    if restores {
                        out.own.restoring.insert(class.to_owned());
                        continue;
                    }
                    out.own.any.insert(class.to_owned());
                    let fqn = format!("{}.{class}", self.cx.module_name());
                    let copies = sources.is_some_and(|sources| {
                        (sources.iter()).all(|source| self.cx.project.keys_exist_in(source, &fqn))
                    });
                    if !copies && !deletes {
                        out.own.adding.insert(class.to_owned());
                    }
                }
                Holder::Module(m) if m == self.cx.module_name() => {
                    out.own.any_global = true;
                    out.foreign.binds_unnamed |= !deletes && !self.in_module_hook();
                }
                Holder::Module(fqn) | Holder::Class(fqn) => {
                    out.foreign.unnamed.insert(fqn);
                }
                // No real code rebinds a variable of a module outside the project under a name
                // known only at run time (`setattr(sys.modules["sys"], name, x)`), and no
                // project module's global reads a store through a module heki does not name.
                Holder::AnyModule => {}
            }
        }
    }

    /// Notes the receiver `obj` of a store of an attribute heki cannot name where it may be a
    /// class object or a module heki does not know ([`UnnamedStores`]). A class has no namespace
    /// to store into (`cls.__dict__` is read-only), and a name built at run time through a
    /// receiver that may be a class object is noted by the text at its ends
    /// ([`Self::on_class`]).
    fn unnamed_site(&self, out: &mut Sink<'_>, obj: VarId, name: &AttrName<'_>, how: Unnamed) {
        let f = self.s.f;
        let project = self.cx.project;
        let ty = self.types.ty(obj);
        let built = matches!(name, AttrName::Built { .. });
        // A project function, or an object of a library, by its name.
        let definition = matches!(ty, Some(Ty::Ref(fqn)) if match project.split_module(fqn) {
            Some((module, qualname)) => module.functions.contains_key(qualname),
            None => true,
        });
        let class = how != Unnamed::Namespace
            && !built
            && !definition
            && self.may_be_class(obj)
            && !self.known_class_objects(obj);
        let mut on: Vec<Namespace> = Vec::new();
        on.extend(class.then_some(Namespace::Class));
        on.extend(self.may_be_module(obj).then_some(Namespace::Module));
        if on.is_empty() {
            return;
        }
        let symbol = |v: VarId| match self.types.ty(v) {
            Some(Ty::Ref(s)) => Some(s.clone()),
            _ => None,
        };
        let objects = Objects {
            cx: self.cx,
            f,
            shape: &self.s.shape,
            walks: &self.walks,
            symbol: &symbol,
        };
        let sites = &mut out.foreign.unnamed_stores;
        // No class object is in `sys.modules`.
        if let Some(name) = objects.loaded_name(obj) {
            for from in objects
                .names(name)
                .iter()
                .filter(|_| on.contains(&Namespace::Module))
            {
                match from {
                    NameFrom::Module(module) => {
                        sites.tied.insert(module.clone());
                    }
                    NameFrom::Any | NameFrom::Object => {
                        sites.looked_up.insert(Namespace::Module);
                    }
                    NameFrom::Param(v) if f.owner_class_qualname.is_none() => {
                        let param = self.own_param_of(*v);
                        (sites.through_params)
                            .extend(param.map(|(fqn, k)| (fqn, k, Namespace::Named)));
                    }
                    NameFrom::Param(_) | NameFrom::Other => {
                        sites.untied.insert(Namespace::Module);
                    }
                }
            }
            return;
        }
        let looked_up = objects.looked_up(obj);
        if !looked_up.is_empty() {
            (sites.looked_up).extend(on.iter().filter(|on| looked_up.contains(on)));
            if looked_up.contains(&Namespace::Member) {
                sites.looked_up.insert(Namespace::Member);
            }
            return;
        }
        let param = self
            .own_param_of(obj)
            .filter(|_| f.owner_class_qualname.is_none());
        match param {
            Some((fqn, k)) => {
                (sites.through_params).extend(on.iter().map(|on| (fqn.clone(), k, *on)));
            }
            None => sites.untied.extend(on),
        }
    }

    /// Whether the function is the module's `__getattr__`, which caches in the module only names
    /// it serves.
    fn in_module_hook(&self) -> bool {
        self.s.f.qualname == "__getattr__"
    }

    /// Whether the receiver `obj` may be a module heki does not know: any value but a class
    /// object, a method's `self`, and an instance of a class no module is one of.
    fn may_be_module(&self, obj: VarId) -> bool {
        let selfs = self.s.selfs.as_ref();
        if selfs.is_some_and(|(_, selfs)| selfs.contains(&obj)) {
            return false;
        }
        let holds_modules = |o: &Obj| {
            is_any_module(&o.class)
                || of_any_class(&o.class)
                || self.cx.project.protocol(&o.class).is_some()
        };
        match self.types.ty(obj) {
            Some(Ty::Super(_) | Ty::Ref(_) | Ty::Class(_) | Ty::OneOf(_)) => false,
            Some(t) if !t.members().is_empty() => t.members().iter().any(holds_modules),
            _ => true,
        }
    }

    /// The stores through the namespace `ns` of what `obj` holds (`obj.__dict__`, `vars(obj)`,
    /// and their copies) of the attributes a string constant names (`ns["attr"] = v`,
    /// `ns.setdefault("attr", v)`, `ns.update(attr=v)`); one under another key,
    /// `ns.update(other)`, and a namespace written otherwise or handed on (passed, returned,
    /// merged) store any attribute. A removal (`del ns["attr"]`, `ns.pop(key)`, `ns.clear()`)
    /// deletes the attributes it names ([`Self::deleted`]). Reads, formatting, and comparisons
    /// store nothing.
    fn namespace(&self, out: &mut Sink<'_>, ns: VarId, obj: VarId) {
        let shape = &self.s.shape;
        let f = self.s.f;
        let Answer::Known(held) = holding(&self.budget, f, shape, ns) else {
            return self.unnamed(out, obj, None, &AttrName::Unknown, Unnamed::Namespace);
        };
        let mut ops = NamespaceUses::default();
        let mut sorted: Vec<VarId> = held.iter().copied().collect();
        sorted.sort_unstable();
        for v in &sorted {
            for u in shape.readers(*v) {
                if !self.budget.take(1) {
                    return self.unnamed(out, obj, None, &AttrName::Unknown, Unnamed::Namespace);
                }
                match *u {
                    Use::Phi(b, i) => {
                        let phi = &f.blocks[b.0 as usize].phis[i as usize];
                        ops.handed_on |= !phi.incoming.iter().all(|(_, x)| held.contains(x));
                    }
                    Use::Terminator(b) => {
                        let branch =
                            matches!(f.blocks[b.0 as usize].terminator, Terminator::Branch { .. });
                        ops.handed_on |= !branch;
                    }
                    Use::Inst(b, i) => {
                        let kind = &f.blocks[b.0 as usize].insts[i as usize].kind;
                        self.namespace_use(kind, &held, &mut ops);
                    }
                }
            }
        }
        for (attr, value) in ops.named {
            self.named(out, obj, &attr, value, Guard::Skipped);
        }
        for (value, name) in ops.unnamed {
            self.unnamed(out, obj, value, &name, Unnamed::Namespace);
        }
        if ops.handed_on {
            let how = Unnamed::NamespaceHandedOn;
            self.unnamed(out, obj, None, &AttrName::Unknown, how);
        }
        for name in ops.removed {
            self.deleted(out, obj, &name);
        }
    }

    /// Files the classes whose configuration `config`, read from `model`, the function may change
    /// under the key `frozen` ([`StoresElsewhere::thawed_configs`]): by a change in place
    /// ([`thaws`]), or by handing it to code that may change it ([`Self::hands_to_change`]).
    /// Where heki does not know the class of `model` ([`Self::configured_classes`]), only a
    /// change naming the key counts, of any model: many objects that are no model have a
    /// `model_config`, and code storing keys heki cannot read there would else thaw every model
    /// of the project.
    fn thaws_config(&self, out: &mut Sink<'_>, model: VarId, config: VarId) {
        let classes = self.configured_classes(model);
        let known = !classes.is_empty();
        let frozen = |name: &AttrName<'_>| match name {
            AttrName::KeyOf(_) | AttrName::FunctionOf(_) | AttrName::Unknown => known,
            name => name.may_be("frozen"),
        };
        let shape = &self.s.shape;
        let changes = |held: &FxHashSet<VarId>| {
            may_change(self.s.f, shape, held, |kind| {
                let (key, keys) = (|v| self.key_name(v), |v| self.update_keys(v));
                thaws(shape, kind, held, key, keys, frozen)
                    .unwrap_or_else(|| known && self.hands_to_change(kind, held))
            })
        };
        let held = holding(&self.budget, self.s.f, shape, config);
        if held.map(|held| changes(&held)).open_means(known) {
            let any_model = [PYDANTIC_MODELS[0].to_owned()];
            (out.foreign.thawed_configs).extend(
                classes
                    .into_iter()
                    .chain(any_model.into_iter().filter(|_| !known)),
            );
        }
    }

    /// Whether `kind`, which hands on a model's configuration held by `held`, gives it to code
    /// that may change its `frozen`. A call does not where the callee is a library's, or a
    /// project function changing no parameter the configuration binds
    /// ([`super::FunctionDecl::thaws_params`]). Kept anywhere else (a global, an attribute, a
    /// display, a closure), code heki does not follow may change it.
    fn hands_to_change(&self, kind: &InstKind, held: &FxHashSet<VarId>) -> bool {
        let project = self.cx.project;
        let (callee, args, kwargs, star_from) = match kind {
            // `dict(row=config)` keeps it as a value ([`only_reads`]).
            InstKind::Call { callee, .. } if heki_ir::is_read_only_builtin(callee) => return true,
            InstKind::Call {
                callee_var: Some(callee),
                args,
                kwargs,
                star_from,
                ..
            } => (*callee, args, kwargs, *star_from),
            InstKind::MethodCall {
                recv,
                args,
                kwargs,
                star_from,
                ..
            } => (*recv, args, kwargs, *star_from),
            _ => return true,
        };
        let called = match (kind, self.types.ty(callee)) {
            (InstKind::Call { .. }, Some(Ty::Ref(fqn))) => Some(project.canonical(fqn)),
            _ => None,
        };
        let decl = (called.as_deref())
            .and_then(|fqn| project.split_module(fqn))
            .and_then(|(module, qualname)| module.functions.get(qualname))
            .filter(|d| !d.is_method && d.called_as_defined && !d.definitions_differ);
        let Some(decl) = decl.filter(|_| star_from.is_none()) else {
            return !self.of_a_library(callee);
        };
        let arguments = super::binding::Arguments {
            positional: args.len(),
            first: 0,
            keywords: kwargs,
            unpacked: false,
        };
        let reads = (0..64u8).filter(|k| decl.thaws_params & (1u64 << k) == 0);
        let read: FxHashSet<_> = reads.map(|k| arguments.bound(decl, k)).collect();
        let by_position = |(p, a): (usize, &VarId)| {
            held.contains(a) && !read.contains(&super::binding::Bound::Position(p))
        };
        // The items unpacked (`**config`) are no configuration.
        let by_keyword = |(i, (name, v)): (usize, &(Option<String>, VarId))| {
            let given = name.is_some() && held.contains(v);
            given && !read.contains(&super::binding::Bound::Keyword(i))
        };
        args.iter().enumerate().any(by_position) || kwargs.iter().enumerate().any(by_keyword)
    }

    /// Whether inference resolves `v` outside the project: a function, class or module of a
    /// library by its name, or an instance of library classes alone.
    fn of_a_library(&self, v: VarId) -> bool {
        let project = self.cx.project;
        match self.types.ty(v) {
            Some(Ty::Ref(c) | Ty::Class(c)) => {
                project.split_module(c).is_none() && project.module(c).is_none()
            }
            Some(t) => {
                !t.members().is_empty()
                    && (t.members().iter()).all(|o| !project.is_project_class(&o.class))
            }
            None => false,
        }
    }

    /// The classes, by fqn, `model` is the class object or an instance of, a subclass of one
    /// included: project classes, or `pydantic.BaseModel` for one typed as any model
    /// (`type[BaseModel]`). Empty where it may be no model at all: a value of no class heki
    /// knows, of another library class, or of a protocol.
    fn configured_classes(&self, model: VarId) -> Vec<String> {
        let project = self.cx.project;
        let f = self.s.f;
        // Inference gives a parameter annotated `type[C]` no type where `C` is outside the
        // project.
        let annotated = || {
            let k = super::binding::own_param(f, self.s.shape.copy_root(model))?;
            let annotation = f.params[usize::from(k)].annotation.as_deref()?;
            self.decls.resolve_signature_ty(f, annotation)
        };
        let classes = match self.types.ty(model).cloned().or_else(annotated) {
            _ if self.known_class_objects(model) => self.class_objects(model),
            Some(t) => match t.through_open() {
                Ty::Class(c) => vec![project.canonical(c)],
                t => (t.members().iter())
                    .map(|o| project.canonical(&o.class))
                    .collect(),
            },
            None => Vec::new(),
        };
        let model = |c: String| {
            let any = PYDANTIC_MODELS.contains(&c.as_str());
            let own = project.is_project_class(&c) && project.protocol(&c).is_none();
            match any {
                true => Some(PYDANTIC_MODELS[0].to_owned()),
                false => own.then_some(c),
            }
        };
        (classes.into_iter().map(model).collect::<Option<_>>()).unwrap_or_default()
    }

    /// What `kind`, reading a namespace (`held`), stores or removes through it ([`namespace_op`]):
    /// `ns |= other` stores what `ns.update(other)` does, and gives the namespace on.
    fn namespace_use(&self, kind: &InstKind, held: &FxHashSet<VarId>, ops: &mut NamespaceUses) {
        let op = match kind {
            InstKind::BinOp {
                in_place, lhs, rhs, ..
            } if *in_place && held.contains(lhs) => {
                ops.handed_on = true;
                NamespaceOp::StoresAny { value: Some(*rhs) }
            }
            _ => namespace_op(kind, held, |v| self.key_name(v)),
        };
        match op {
            NamespaceOp::Reads => {}
            NamespaceOp::Removes(name) => ops.removed.push(name),
            NamespaceOp::RemovesAll => ops.removed.push(AttrName::Unknown),
            NamespaceOp::Stores {
                name: AttrName::Named(attr),
                value,
            } => ops.named.push((attr.into_owned(), value)),
            NamespaceOp::Stores {
                name: AttrName::OneOf(attrs),
                value,
            } => ops
                .named
                .extend(attrs.into_iter().map(|attr| (attr, value))),
            NamespaceOp::Stores { name, value } => ops.unnamed.push((Some(value), name)),
            NamespaceOp::Updates(keywords) => {
                for (keyword, value) in keywords {
                    match keyword {
                        Some(attr) => ops.named.push((attr.clone(), *value)),
                        None => ops.unnamed.push((Some(*value), self.update_keys(*value))),
                    }
                }
            }
            NamespaceOp::StoresAny { value } => {
                if let Some(entries) = value.and_then(|other| self.chosen_entries(other)) {
                    ops.named.extend(entries);
                    return;
                }
                let name = value.map_or(AttrName::Unknown, |other| self.update_keys(other));
                ops.unnamed.push((value, name));
            }
            NamespaceOp::HandsOn => ops.handed_on = true,
        }
    }

    /// The keys and values `ns.update(other)` stores where `other` is a dict display
    /// written in the call ([`display_entries`]), or a choice between such displays
    /// (`{"port": port} if host else {"host": host}`): those of each side. A display a name
    /// holds may have changed since.
    fn chosen_entries(&self, other: VarId) -> Option<Vec<(String, VarId)>> {
        let shape = &self.s.shape;
        let Def::Phi(block, i) = shape.def(other) else {
            return display_entries(shape, other);
        };
        let sides = &self.s.f.block(block).phis[i as usize].incoming;
        let entries: Option<Vec<_>> = (sides.iter())
            .map(|(_, side)| display_entries(shape, *side))
            .collect();
        entries.map(|sides| sides.into_iter().flatten().collect())
    }

    /// Whether `v` holds the state `__setstate__` receives, or part of it: through copies,
    /// iteration, items, `dict(state)`, `state.pop(key)`, and the reads of [`NAMESPACE_READS`]
    /// (`state.items()`).
    fn holds_state(&self, v: VarId) -> bool {
        let shape = &self.s.shape;
        let f = self.s.f;
        let next = |x: VarId, out: &mut Vec<VarId>| match shape.def(x) {
            Def::Phi(b, i) => out.extend(
                f.blocks[b.0 as usize].phis[i as usize]
                    .incoming
                    .iter()
                    .map(|(_, y)| *y),
            ),
            _ => out.extend(shape.inst(x).and_then(|i| state_operand(&i.kind))),
        };
        let visit = |x: VarId| {
            if Some(x) == self.s.state {
                return Visit::Prune;
            }
            let kind = shape.inst(x).map(|i| &i.kind);
            let reads_state = match kind {
                Some(InstKind::MethodCall { method, .. }) => {
                    NAMESPACE_READS.contains(&method.as_str()) || method == "pop"
                }
                Some(InstKind::Call {
                    callee_var: Some(c),
                    args,
                    ..
                }) => {
                    args.len() == 1
                        && matches!(self.types.ty(*c), Some(Ty::Ref(d)) if d == "builtins.dict")
                }
                kind => kind.is_some_and(|k| state_operand(k).is_some()),
            };
            if reads_state || matches!(shape.def(x), Def::Phi(..)) {
                Visit::Expand
            } else {
                Visit::Stop(())
            }
        };
        self.s.state.is_some() && reach(&self.budget, [v], next, visit) == Answer::Known(None)
    }

    /// Whether `recv` is a `super()` object, whose `__setstate__` is a base's restore.
    fn is_super(&self, recv: VarId) -> bool {
        let shape = &self.s.shape;
        matches!(shape.inst(shape.copy_root(recv)).map(|i| &i.kind),
            Some(InstKind::Call { callee, .. }) if callee == "super")
    }
}

/// The operand a value [`Classifier::holds_state`] follows comes from: what is copied,
/// iterated, or subscripted, the receiver of a method, the argument of a call.
fn state_operand(kind: &InstKind) -> Option<VarId> {
    match kind {
        InstKind::Copy { src: from, .. }
        | InstKind::IterNext { iter: from, .. }
        | InstKind::MakeIter { iterable: from, .. }
        | InstKind::SubscriptLoad { obj: from, .. }
        | InstKind::MethodCall { recv: from, .. } => Some(*from),
        InstKind::Call { args, .. } => args.first().copied(),
        _ => None,
    }
}

/// What the uses of a namespace do to the attributes it holds ([`Classifier::namespace`]).
#[derive(Default)]
struct NamespaceUses {
    /// The attributes stored under a name, with the value.
    named: Vec<(String, VarId)>,
    /// The stores under a name heki cannot read, with the value when one is known.
    unnamed: Vec<(Option<VarId>, AttrName<'static>)>,
    /// Other code gets the namespace, and may store any name.
    handed_on: bool,
    /// The names removed.
    removed: Vec<AttrName<'static>>,
}

/// Where the stores of a function go.
struct Sink<'s> {
    own: &'s mut Joins,
    foreign: &'s mut Foreign,
}

/// Whether `name` names something outside the project: no module of it and nothing in one.
fn outside_project(project: &ProjectDecls, name: &str) -> bool {
    project.split_module(name).is_none() && project.module(name).is_none()
}

/// The value whose class `v` reads, when it is `type(value)` or `value.__class__`.
pub(super) fn class_read(shape: &FnShape<'_>, v: VarId) -> Option<VarId> {
    let inst = |v: VarId| shape.inst(shape.copy_root(v)).map(|i| &i.kind);
    match inst(v)? {
        InstKind::Call {
            callee_var: Some(f),
            args,
            ..
        } if args.len() == 1
            && matches!(inst(*f), Some(InstKind::LoadGlobal { name, .. } | InstKind::LoadName { name, .. })
                if name == "type") =>
        {
            Some(args[0])
        }
        InstKind::AttrLoad { obj, attr, .. } if attr == "__class__" => Some(*obj),
        _ => None,
    }
}

/// What a store binds ([`Classifier::store_through`]).
struct StoredValue<'t> {
    /// As [`Inferred::stored`] gives it.
    ty: Option<Option<&'t Ty>>,
    /// The value may be `None`, which `ty` leaves out ([`Classifier::may_be_none`]).
    may_be_none: bool,
    /// The value is the attribute's own on another instance ([`Classifier::copies_own`]),
    /// and `ty` is `None`.
    copy: bool,
    /// The value stored.
    var: VarId,
}

/// Whether the module may call `__setstate__` itself, outside a `__setstate__` handing its own
/// state on (`super().__setstate__(state)`): [`ModuleDecls::calls_setstate`]. A call, a read of
/// the method (`restore = obj.__setstate__`), and its name as a string
/// (`getattr(obj, "__setstate__")`) all count: the method read may be called with anything.
pub(super) fn calls_setstate(input: &ModuleInput<'_>) -> bool {
    let names_it = |kind: &InstKind| match kind {
        InstKind::MethodCall { method: name, .. } | InstKind::AttrLoad { attr: name, .. } => {
            name == "__setstate__"
        }
        InstKind::Const {
            literal: heki_ir::ConstLiteral::Str(s),
            ..
        } => s == "__setstate__",
        _ => false,
    };
    input.ir.functions.iter().any(|f| {
        let supers: FxHashSet<VarId> = insts(f)
            .filter_map(|i| match &i.kind {
                InstKind::Call { dst, callee, .. } if callee == "super" => Some(*dst),
                _ => None,
            })
            .collect();
        let hands_state_on = |kind: &InstKind| {
            f.name == "__setstate__"
                && matches!(kind, InstKind::MethodCall { recv, method, .. }
                    if method == "__setstate__" && supers.contains(recv))
        };
        insts(f).any(|inst| names_it(&inst.kind) && !hands_state_on(&inst.kind))
    })
}

/// The restore facts of the module's methods: [`super::FunctionDecl::state_keys`] of its
/// `__getstate__` methods and [`super::ClassDecl::restore_stores`] of its classes'
/// `__setstate__`. The methods defined under one name (on both branches of an `if`, or defined
/// again) share a declaration, so their facts join.
fn record_restore_facts(input: &ModuleInput<'_>, cx: &TypeCtx<'_>, decls: &mut ModuleDecls) {
    let mut keys: BTreeMap<&str, StateKeys> = BTreeMap::new();
    let mut restores: BTreeMap<&str, RestoreStores> = BTreeMap::new();
    for f in &input.ir.functions {
        let Some(class) = f.owner_class_qualname.as_deref() else {
            continue;
        };
        if f.name == "__getstate__" {
            let own = state_keys(cx, f);
            let joined = match keys.remove(f.qualname.as_str()) {
                Some(other) => other.join(own),
                None => own,
            };
            keys.insert(&f.qualname, joined);
        } else if f.name == "__setstate__" {
            let own = restore_stores(cx, f);
            let joined = restores.entry(class).or_default();
            joined.named = sorted_union(&joined.named, &own.named);
            joined.defaults = sorted_union(&joined.defaults, &own.defaults);
            joined.whole_state |= own.whole_state;
            joined.calls_init |= own.calls_init;
        }
    }
    for (qualname, keys) in keys {
        if let Some(decl) = decls.functions.get_mut(qualname) {
            decl.state_keys = keys;
        }
    }
    for (class, restore) in restores {
        if let Some(decl) = decls.classes.get_mut(class) {
            decl.restore_stores = Some(Box::new(restore));
        }
    }
}

/// [`ModuleDecls::construction`]: per function, the `__new__` calls making an instance of a
/// class without its `__init__` ([`ConstructionSite`]), each followed forward through copies
/// to the stores into the object and its `return`s; and the attribute stores of the module's
/// code through the one recognition of stores ([`attr_op`]), by receiver.
fn record_construction_facts(input: &ModuleInput<'_>, cx: &TypeCtx<'_>, decls: &mut ModuleDecls) {
    let mut facts = ConstructionFacts::default();
    let mut sites: Vec<ConstructionSite> = Vec::new();
    for f in &input.ir.functions {
        let shape = FnShape::new(f);
        let types = cx.infer_types(f);
        let vals = types.vals();
        let def = |v: VarId| shape.inst(v);
        let key = |v: VarId| key_name(cx, f, v, &def, &vals);
        // A class object: `cls`, `type(self)`, a class by its name (`Pool`, `object`), or
        // `self.__class__` where reading it gives the instance's class
        // (`ProjectDecls::reads_own_class`).
        let class_of = |v: VarId| match types.ty(v) {
            Some(Ty::Class(c) | Ty::Ref(c)) => Some(cx.project.canonical(c)),
            _ => match def(shape.copy_root(v)).map(|i| &i.kind) {
                Some(InstKind::AttrLoad { obj, attr, .. }) if attr == "__class__" => types
                    .ty(*obj)
                    .and_then(Ty::obj)
                    .filter(|o| cx.project.reads_own_class(&o.class, cx.kb, cx.asker()))
                    .map(|o| cx.project.canonical(&o.class)),
                _ => None,
            },
        };
        let budget = Budget::of_function("construction sites", f);
        let mut own: FxHashSet<VarId> = FxHashSet::default();
        for inst in insts(f) {
            let InstKind::MethodCall {
                dst,
                recv,
                method,
                args,
                kwargs,
                star_from: None,
                ..
            } = &inst.kind
            else {
                continue;
            };
            let class = (method == "__new__" && f.name != "__new__" && args.len() == 1)
                .then(|| class_of(args[0]))
                .flatten()
                .filter(|c| {
                    kwargs.is_empty()
                        && class_of(*recv).is_some_and(|r| r == *c || r == "builtins.object")
                });
            let Some(class) = class else {
                continue;
            };
            // A set: each store asks whether its value is one of the copies. The order the copies
            // are read in decides nothing.
            let mut held: FxHashSet<VarId> = FxHashSet::default();
            let next = |v: VarId, out: &mut Vec<VarId>| {
                for u in shape.readers(v) {
                    if let Use::Inst(b, i) = *u
                        && let InstKind::Copy { dst, .. } =
                            &f.blocks[b.0 as usize].insts[i as usize].kind
                    {
                        out.push(*dst);
                    }
                }
            };
            let complete = reach(&budget, [*dst], next, |v| {
                held.insert(v);
                Visit::<()>::Expand
            });
            let mut escapes = complete.is_open();
            let mut stores: BTreeSet<Box<str>> = BTreeSet::new();
            for &v in &held {
                for u in shape.readers(v) {
                    let (b, i) = match *u {
                        Use::Inst(b, i) => (b, i),
                        Use::Terminator(b) => {
                            let returned =
                                matches!(f.blocks[b.0 as usize].terminator, Terminator::Return(_));
                            escapes |= !returned;
                            continue;
                        }
                        Use::Phi(..) => {
                            escapes = true;
                            continue;
                        }
                    };
                    match &f.blocks[b.0 as usize].insts[i as usize].kind {
                        InstKind::Copy { .. } => {}
                        InstKind::AttrStore { obj, attr, value }
                            if *obj == v && !held.contains(value) =>
                        {
                            stores.insert(Box::from(attr.as_str()));
                        }
                        _ => escapes = true,
                    }
                }
            }
            own.extend(held);
            sites.push(ConstructionSite {
                function: Box::from(f.qualname.as_str()),
                class: class.into(),
                span: inst.span,
                stores: stores.into_iter().collect(),
                escapes,
            });
        }
        let selfs = is_summarized_function(f)
            .then(|| self_of(cx, f))
            .flatten()
            .filter(|_| f.owner_class_qualname.is_some());
        let constructing = f.name == "__init__" || f.name == "__post_init__";
        // Past the budget no store is known to run on every path.
        let paths = (constructing && selfs.is_some())
            .then(|| Paths::of(&shape, &budget).map(Some).open_means(None))
            .flatten();
        for (b, i, inst) in (f.blocks.iter())
            .flat_map(|bb| (bb.insts.iter().enumerate()).map(move |(i, inst)| (bb.id, i, inst)))
        {
            let Some(AttrOp::Store { obj, name, .. }) = attr_op(&inst.kind, |v| vals.get(&v), key)
            else {
                continue;
            };
            if own.contains(&obj) {
                continue;
            }
            let always = match (&name, &paths) {
                (AttrName::Named(attr), Some(p)) if p.on_every_return((b, i)) => {
                    Some(attr.to_string())
                }
                _ => None,
            };
            let names: Vec<String> = match name {
                AttrName::Named(attr) => vec![attr.to_string()],
                AttrName::OneOf(attrs) => attrs.iter().map(|a| a.to_string()).collect(),
                _ => vec!["*".to_owned()],
            };
            let receiver = match &selfs {
                Some((class, selfs)) if selfs.contains(&obj) => {
                    if constructing {
                        if let Some(attr) = always {
                            let key = format!("{class}.{}", f.name);
                            facts.init_always.entry(key).or_default().insert(attr);
                        }
                        let init = facts.init.entry((*class).to_owned()).or_default();
                        init.extend(names);
                        continue;
                    }
                    if f.name == "__setstate__" {
                        continue;
                    }
                    cx.project
                        .canonical(&format!("{}.{class}", input.module_name))
                }
                _ => match types.ty(obj) {
                    Some(Ty::Inst(o)) => cx.project.canonical(&o.class),
                    _ => "*".to_owned(),
                },
            };
            facts.later.entry(receiver).or_default().extend(names);
        }
    }
    facts.sites = sites.into();
    decls.construction = (facts != ConstructionFacts::default()).then(|| Box::new(facts));
}

/// The sorted names of `a` and `b`.
fn sorted_union(a: &[Box<str>], b: &[Box<str>]) -> Box<[Box<str>]> {
    let names: BTreeSet<&Box<str>> = a.iter().chain(b).collect();
    names.into_iter().cloned().collect()
}

/// The keys of the states the `__getstate__` method `f` returns ([`StateKeys`]), joined over
/// its `return`s. A method that returns nothing (it raises) gives no state: its keys are the
/// namespace's, which leaves no key out and adds none.
fn state_keys(cx: &TypeCtx<'_>, f: &IrFunction) -> StateKeys {
    f.params
        .first()
        .map_or(StateKeys::Open, |this| state_keys_from(cx, f, this.var))
}

/// [`state_keys`] with the instance in `this`.
fn state_keys_from(cx: &TypeCtx<'_>, f: &IrFunction, this: VarId) -> StateKeys {
    let selfs = self_aliases(f, this);
    let types = cx.infer_types(f);
    let shape = FnShape::new(f);
    // One budget for the states of every `return`: each walks the copies of its dict again.
    let budget = Budget::of_function("store targets", f);
    let flow = std::cell::OnceCell::new();
    let builtin = |v: VarId, name: &str| matches!(types.ty(v), Some(Ty::Ref(s)) if s == name);
    let own_value = |v: VarId| own_value(&shape, &types, &selfs, v);
    let namespace = |v: VarId| match shape.inst(v).map(|i| &i.kind) {
        Some(InstKind::AttrLoad { obj, attr, .. }) => attr == "__dict__" && selfs.contains(obj),
        Some(InstKind::Call {
            callee_var: Some(c),
            args,
            ..
        }) => builtin(*c, "builtins.vars") && args.len() == 1 && selfs.contains(&args[0]),
        _ => false,
    };
    let items = |v: VarId| namespace_items(&shape, v, &namespace);
    let state = |v: VarId| {
        let root = shape.copy_root(v);
        if namespace(root) {
            return StateKeys::Namespace;
        }
        let keys =
            |base: DictBase| dict_keys(&shape, &budget, &flow, root, base, &own_value, &items);
        match shape.inst(root).map(|i| &i.kind) {
            // A copy the walk cannot follow (a store of a value computed otherwise, a call
            // handed the copy, a spent budget) may hold any value: its keys are open.
            Some(InstKind::MethodCall {
                recv, method, args, ..
            }) if method == "copy" && args.is_empty() && namespace(shape.copy_root(*recv)) => {
                keys(DictBase::Namespace).unwrap_or(StateKeys::Open)
            }
            // A keyword (`dict(self.__dict__, k=v)`) or an unpacking may add a key with any value.
            Some(InstKind::Call {
                callee_var: Some(c),
                args,
                kwargs,
                star_from: None,
                ..
            }) if builtin(*c, "builtins.dict")
                && args.len() == 1
                && kwargs.is_empty()
                && namespace(shape.copy_root(args[0])) =>
            {
                keys(DictBase::Namespace).unwrap_or(StateKeys::Open)
            }
            Some(InstKind::DictLiteral { entries, .. }) => {
                let mut listed = Some(BTreeSet::new());
                for entry in entries {
                    let heki_ir::DictEntry::KeyValue { key, value } = entry else {
                        return StateKeys::Open;
                    };
                    if !own_value(*value) {
                        return StateKeys::Open;
                    }
                    let k = shape.str_const(shape.copy_root(*key));
                    listed = listed.zip(k).map(|(mut keys, k)| {
                        keys.insert(Box::from(k));
                        keys
                    });
                }
                keys(listed.map_or(DictBase::Unlisted, DictBase::Only)).unwrap_or(StateKeys::Open)
            }
            Some(InstKind::AllocBuiltin {
                kind: BuiltinKind::Dict,
                elems,
                ..
            }) if elems.is_empty() => {
                keys(DictBase::Only(BTreeSet::new())).unwrap_or(StateKeys::Open)
            }
            // A comprehension with a frame of its own (before Python 3.12), called with the
            // iterator of its first `for` clause: the only call without a callee value.
            Some(InstKind::Call {
                callee_var: None,
                callee,
                args,
                ..
            }) => {
                let id = heki_ir::comprehension_id(None, callee)
                    .expect("the builder names comprehension frame calls `__comp_<id>`");
                let frame = cx.ir().function(FunctionId(id));
                frame_keys(cx, f, frame, &budget, items(args[0]))
            }
            _ => StateKeys::Open,
        }
    };
    let returns = f.blocks.iter().filter_map(|b| match b.terminator {
        Terminator::Return(v) => Some(v),
        _ => None,
    });
    returns
        .map(|v| v.map_or(StateKeys::Open, state))
        .reduce(StateKeys::join)
        .unwrap_or(StateKeys::Namespace)
}

/// Whether `v` holds a value read from the instance `selfs` holds (an attribute of it,
/// `getattr(self, name)`) or a constant, `types` typing the function of `shape`.
fn own_value(shape: &FnShape<'_>, types: &Inferred, selfs: &FxHashSet<VarId>, v: VarId) -> bool {
    match shape.inst(shape.copy_root(v)).map(|i| &i.kind) {
        Some(InstKind::AttrLoad { obj, .. }) => selfs.contains(obj),
        Some(InstKind::Const { .. }) => true,
        Some(InstKind::Call {
            callee_var: Some(c),
            args,
            ..
        }) => {
            matches!(types.ty(*c), Some(Ty::Ref(s)) if s == "builtins.getattr")
                && args.first().is_some_and(|a| selfs.contains(a))
        }
        _ => false,
    }
}

/// The keys of the dict the comprehension frame `f` of the `__getstate__` method `method` builds
/// and returns, as [`dict_keys`] reads a comprehension written in the method (Python 3.12
/// inlines it there, which changes the frame and not the dict); `over_items` when the iterator
/// its first `for` clause takes (`.0`) is one of the items of the instance's namespace. The
/// frame reads the instance through the closure cell of the method's first parameter. A list or
/// set comprehension gives no dict.
fn frame_keys(
    cx: &TypeCtx<'_>,
    method: &IrFunction,
    f: &IrFunction,
    budget: &Budget,
    over_items: bool,
) -> StateKeys {
    let shape = FnShape::new(f);
    let types = cx.infer_types(f);
    let cells = insts(f).filter_map(|inst| match &inst.kind {
        InstKind::LoadDeref { dst, name } => {
            matches!(cx.captured_param(f, name), Some((m, 0)) if m.id == method.id).then_some(*dst)
        }
        _ => None,
    });
    let selfs = aliases_of(f, cells);
    let flow = std::cell::OnceCell::new();
    let items = |v: VarId| over_items && f.var_name(v) == Some(".0");
    let built = f.blocks.iter().find_map(|b| match b.terminator {
        Terminator::Return(v) => v,
        _ => None,
    });
    match built.and_then(|v| shape.inst(v)).map(|i| &i.kind) {
        Some(InstKind::AllocBuiltin {
            dst,
            kind: BuiltinKind::Dict,
            ..
        }) => dict_keys(
            &shape,
            budget,
            &flow,
            *dst,
            DictBase::Only(BTreeSet::new()),
            &|v| own_value(&shape, &types, &selfs, v),
            &items,
        )
        .unwrap_or(StateKeys::Open),
        _ => StateKeys::Open,
    }
}

/// The keys a dict a `__getstate__` builds starts with ([`dict_keys`]).
enum DictBase {
    /// A copy of the instance's namespace.
    Namespace,
    /// The keys listed: a display of string keys, or an empty dict.
    Only(BTreeSet<Box<str>>),
    /// A display with a key heki cannot read.
    Unlisted,
}

/// The keys of the dict `dict` holds when it is returned, starting from `base`: through
/// copies, each store of a value `own_value` accepts under a string constant (`d["k"] = v`)
/// adds its key, one under another key makes them unlisted, a store of an entry of the
/// namespace (a comprehension over `ns.items()`) makes them the namespace's, leaving out what
/// its filter does, and a deletion or `pop` by name removes a key when every `return` of the
/// dict runs past it and no such store of an entry may run after it. `None` when anything else
/// uses the dict (a call, another store, a return of something else), or once `budget` (the
/// method's, shared by its `return`s) is spent.
/// `flow` is the method's [`StateFlow`], built by the first state that needs it.
fn dict_keys(
    shape: &FnShape<'_>,
    budget: &Budget,
    flow: &std::cell::OnceCell<StateFlow>,
    dict: VarId,
    base: DictBase,
    own_value: &dyn Fn(VarId) -> bool,
    items: &dyn Fn(VarId) -> bool,
) -> Option<StateKeys> {
    let f = shape.f;
    let (copies_namespace, mut listed, mut unlisted) = match base {
        DictBase::Namespace => (true, BTreeSet::new(), false),
        DictBase::Only(keys) => (false, keys, false),
        DictBase::Unlisted => (false, BTreeSet::new(), true),
    };
    let flow = || flow.get_or_init(|| StateFlow::of(shape));
    let mut added = BTreeSet::<Box<str>>::new();
    // Each key deleted, with the block and the place in it of the deletion.
    let mut deleted: Vec<(Box<str>, BlockId, u32)> = Vec::new();
    let mut returns: Vec<BlockId> = Vec::new();
    let mut entries_left_out: Option<BTreeSet<Box<str>>> = None;
    let mut held: Vec<VarId> = Vec::new();
    // The blocks of the stores of namespace entries.
    let mut entry_stores: Vec<BlockId> = Vec::new();
    let next = |v: VarId, out: &mut Vec<VarId>| {
        for u in shape.readers(v) {
            if let Use::Inst(b, i) = *u
                && let InstKind::Copy { dst, .. } = &f.blocks[b.0 as usize].insts[i as usize].kind
            {
                out.push(*dst);
            }
        }
    };
    let complete = reach(budget, [dict], next, |v| {
        held.push(v);
        Visit::<()>::Expand
    });
    if complete.is_open() {
        return None;
    }
    let returned = |b: BlockId| matches!(f.blocks[b.0 as usize].terminator, Terminator::Return(_));
    for v in held {
        for u in shape.readers(v) {
            let (b, i) = match *u {
                Use::Inst(b, i) => (b, i),
                // A return of the dict ends a path with it. A truth test (`if state:`) reads it
                // and changes nothing, and `raise state` ends the path without it.
                Use::Terminator(b) => {
                    if returned(b) {
                        returns.push(b);
                    }
                    continue;
                }
                // A name that joins the dict with another value.
                Use::Phi(..) => return None,
            };
            match &f.blocks[b.0 as usize].insts[i as usize].kind {
                InstKind::Copy { .. } => {}
                InstKind::SubscriptStore {
                    obj,
                    index,
                    key_const,
                    value,
                    ..
                } if *obj == v => {
                    if own_value(*value) {
                        match key_const {
                            Some(k) => {
                                added.insert(Box::from(k.as_str()));
                            }
                            None => unlisted = true,
                        }
                        continue;
                    }
                    let item = namespace_entry(shape, *index, *value, items)?;
                    entry_stores.push(b);
                    let flow = flow();
                    // Each store reads every filter of the method.
                    if !budget.take(flow.filters.len()) {
                        return None;
                    }
                    let filtered = flow.left_out(b, item);
                    entries_left_out = Some(match entries_left_out {
                        Some(keys) => keys.intersection(&filtered).cloned().collect(),
                        None => filtered,
                    });
                }
                InstKind::SubscriptDelete {
                    obj,
                    key_const: Some(k),
                    ..
                } if *obj == v => deleted.push((Box::from(k.as_str()), b, i)),
                InstKind::MethodCall {
                    recv, method, args, ..
                } if *recv == v && method == "pop" => {
                    let k = args
                        .first()
                        .and_then(|a| shape.str_const(shape.copy_root(*a)))?;
                    deleted.push((Box::from(k), b, i));
                }
                _ => return None,
            }
        }
    }
    // A store of a namespace entry that may run after a deletion (its block reached from the
    // deletion's, or the same block in a loop) may copy the key back. One walk back from the
    // stores gives the blocks that reach one; past the budget no deletion counts.
    let mut copying = FxHashSet::default();
    let back = reach(
        budget,
        entry_stores,
        |b, out| out.extend_from_slice(shape.preds(b)),
        |b| {
            copying.insert(b);
            Visit::<()>::Expand
        },
    );
    // A deletion in a `try` that an instruction before it in its block may raise past into a
    // handler (`self.before_save()` then `del state["k"]`) may not run.
    let raises_before = |at: BlockId, i: u32| {
        let bb = f.block(at);
        bb.exc_target.is_some()
            && !(bb.insts[..i as usize].iter())
                .all(|x| matches!(x.kind, InstKind::Const { .. } | InstKind::Copy { .. }))
    };
    deleted
        .retain(|&(_, at, i)| !back.is_open() && !copying.contains(&at) && !raises_before(at, i));
    let removed = if deleted.is_empty() {
        BTreeSet::new()
    } else {
        let deleted = deleted.into_iter().map(|(k, at, _)| (k, at)).collect();
        flow().deleted_on_return(deleted, returns)
    };
    // A key stored beside the namespace's keys may be one the namespace lacks, and a key both
    // removed and stored may be there: heki does not order the two.
    let beside_namespace = copies_namespace || entries_left_out.is_some();
    if unlisted || beside_namespace && !(listed.is_empty() && added.is_empty()) {
        return Some(StateKeys::Unlisted);
    }
    Some(match entries_left_out {
        Some(mut out) if !copies_namespace => {
            out.extend(removed);
            StateKeys::namespace_but(out.into_iter().collect())
        }
        _ if copies_namespace => StateKeys::namespace_but(removed.into_iter().collect()),
        _ => {
            listed.retain(|k| !removed.contains(k));
            listed.extend(added);
            StateKeys::Only(listed.into_iter().collect())
        }
    })
}

/// The item of the iteration over the items of the instance's namespace whose key `key` and
/// value `value` are (`for k, v in self.__dict__.items()`), when they are: `items` tells the
/// iterables that are those items ([`namespace_items`], `.0` in a comprehension frame).
fn namespace_entry(
    shape: &FnShape<'_>,
    key: VarId,
    value: VarId,
    items: &dyn Fn(VarId) -> bool,
) -> Option<VarId> {
    let part = |v: VarId, at: i64| match shape.inst(shape.copy_root(v)).map(|i| &i.kind) {
        Some(InstKind::SubscriptLoad { obj, index, .. }) if matches!(shape.inst(*index).map(|i| &i.kind), Some(InstKind::Const { literal: heki_ir::ConstLiteral::Int(n), .. }) if *n == at) => {
            Some(shape.copy_root(*obj))
        }
        _ => None,
    };
    let item = part(value, 1)?;
    (part(key, 0)? == item).then_some(())?;
    if let InstKind::IterNext { iter, .. } = &shape.inst(item)?.kind
        && let InstKind::MakeIter { iterable, .. } = &shape.inst(shape.copy_root(*iter))?.kind
        && items(shape.copy_root(*iterable))
    {
        return Some(item);
    }
    None
}

/// Whether `iterable` holds the items of the instance's namespace (`self.__dict__.items()`),
/// `namespace` telling the namespace.
fn namespace_items(
    shape: &FnShape<'_>,
    iterable: VarId,
    namespace: &dyn Fn(VarId) -> bool,
) -> bool {
    let Some(InstKind::MethodCall {
        recv, method, args, ..
    }) = shape.inst(shape.copy_root(iterable)).map(|i| &i.kind)
    else {
        return false;
    };
    method == "items" && args.is_empty() && namespace(shape.copy_root(*recv))
}

/// What the deletions and the filters of a `__getstate__` are read against ([`dict_keys`]),
/// built once for the method: its dominator tree, and its branches on the key of an entry of an
/// iteration against string constants (`k != "a"`, `k not in ("a", "b")`) that keep the entry
/// on their `then` edge, each with the item of the iteration, the `then` block and the keys
/// the branch leaves out, when that edge is the only way into the block.
struct StateFlow {
    dom: heki_ir::DominatorTree,
    filters: Vec<(VarId, BlockId, Vec<Box<str>>)>,
}

impl StateFlow {
    fn of(shape: &FnShape<'_>) -> Self {
        let f = shape.f;
        let dom = heki_ir::DominatorTree::of(shape);
        // The item whose key `v` is (part 0 of the item).
        let key_of = |v: VarId| match shape.inst(shape.copy_root(v)).map(|i| &i.kind) {
            Some(InstKind::SubscriptLoad { obj, index, .. })
                if matches!(
                    shape.inst(*index).map(|i| &i.kind),
                    Some(InstKind::Const {
                        literal: heki_ir::ConstLiteral::Int(0),
                        ..
                    })
                ) =>
            {
                Some(shape.copy_root(*obj))
            }
            _ => None,
        };
        let consts = |v: VarId| -> Option<Vec<Box<str>>> {
            let root = shape.copy_root(v);
            if let Some(k) = shape.str_const(root) {
                return Some(vec![Box::from(k)]);
            }
            match shape.inst(root).map(|i| &i.kind) {
                Some(InstKind::AllocBuiltin {
                    kind: BuiltinKind::Tuple | BuiltinKind::List | BuiltinKind::Set,
                    elems,
                    ..
                }) => elems
                    .iter()
                    .map(|e| shape.str_const(shape.copy_root(*e)).map(Box::from))
                    .collect(),
                _ => None,
            }
        };
        let mut filters = Vec::new();
        for block in &f.blocks {
            let Terminator::Branch {
                cond,
                then_bb,
                else_bb,
            } = block.terminator
            else {
                continue;
            };
            let Some(InstKind::Compare { op, lhs, rhs, .. }) =
                shape.inst(shape.copy_root(cond)).map(|i| &i.kind)
            else {
                continue;
            };
            // A filter keeping the entry on its `then` edge: `==` and `in` keep only the keys
            // they list, which leaves out none heki lists.
            if !matches!(
                op,
                heki_ir::CompareOpKind::NotEq | heki_ir::CompareOpKind::NotIn
            ) {
                continue;
            }
            // Every path into the `then` block runs through the edge when each other edge into
            // it comes from a block it dominates (a loop's back edge): the block dominates
            // exactly what the edge does.
            let only_way_in = then_bb != else_bb
                && then_bb != f.blocks[0].id
                && shape
                    .preds(then_bb)
                    .iter()
                    .all(|p| *p == block.id || dom.dominates(then_bb, *p));
            if let Some(item) = key_of(*lhs).filter(|_| only_way_in)
                && let Some(keys) = consts(*rhs)
            {
                filters.push((item, then_bb, keys));
            }
        }
        Self { dom, filters }
    }

    /// The keys the filters leave out of the store in block `store` of an entry of `item`: those
    /// of each filter through whose `then` edge every path to the store runs.
    fn left_out(&self, store: BlockId, item: VarId) -> BTreeSet<Box<str>> {
        self.filters
            .iter()
            .filter(|(of, kept, _)| *of == item && self.dom.dominates(*kept, store))
            .flat_map(|(_, _, keys)| keys.iter().cloned())
            .collect()
    }

    /// The keys of `deleted` (each with the block of its deletion) whose deletion every path to
    /// one of the `returns` of the dict runs through: a deletion under a condition, or one an
    /// earlier `return` skips, may leave its key in the state.
    fn deleted_on_return(
        &self,
        deleted: Vec<(Box<str>, BlockId)>,
        returns: Vec<BlockId>,
    ) -> BTreeSet<Box<str>> {
        // The deletions that dominate the nearest common dominator of the returns dominate
        // each return. A return the entry does not reach never runs.
        let exit = returns
            .into_iter()
            .filter(|r| self.dom.number(*r).is_some())
            .reduce(|a, b| self.dom.common(a, b));
        deleted
            .into_iter()
            .filter(|(_, at)| exit.is_some_and(|e| self.dom.dominates(*at, e)))
            .map(|(k, _)| k)
            .collect()
    }
}

/// What the `__setstate__` method `f` gives its instance ([`RestoreStores`]) by name, read
/// through the one recognition of attribute stores ([`attr_op`], [`namespace_op`]).
/// [`RestoreStores::whole_state`] is the store walk's decision ([`Joins::restoring`]).
fn restore_stores(cx: &TypeCtx<'_>, f: &IrFunction) -> RestoreStores {
    let mut named: BTreeSet<Box<str>> = BTreeSet::new();
    let mut defaults: BTreeSet<Box<str>> = BTreeSet::new();
    let mut calls_init = false;
    if let Some(this) = f.params.first() {
        let selfs = self_aliases(f, this.var);
        let shape = FnShape::new(f);
        let types = cx.infer_types(f);
        let vals = types.vals();
        let state = f.params.get(1).map(|p| p.var);
        // The state, or a copy of it (`dict(state)`, `state.copy()`).
        let the_state = |v: VarId| {
            let root = shape.copy_root(v);
            let copied = match shape.inst(root).map(|i| &i.kind) {
                Some(InstKind::Call { args, .. }) if args.len() == 1 => shape.copy_root(args[0]),
                Some(InstKind::MethodCall { recv, method, .. }) if method == "copy" => {
                    shape.copy_root(*recv)
                }
                _ => root,
            };
            state.is_some_and(|s| s == root || s == copied)
        };
        let def = |v: VarId| shape.inst(v);
        let key = |v: VarId| key_name(cx, f, v, &def, &vals);
        let supers: FxHashSet<VarId> = insts(f)
            .filter_map(|i| match &i.kind {
                InstKind::Call { dst, callee, .. } if callee == "super" => Some(*dst),
                _ => None,
            })
            .collect();
        let mut namespaces: Vec<VarId> = Vec::new();
        for inst in insts(f) {
            match attr_op(&inst.kind, |v| vals.get(&v), key) {
                Some(AttrOp::Store {
                    obj,
                    name: AttrName::Named(attr),
                    ..
                }) if selfs.contains(&obj) => {
                    named.insert(Box::from(&*attr));
                }
                Some(AttrOp::Store {
                    obj,
                    name: AttrName::OneOf(attrs),
                    ..
                }) if selfs.contains(&obj) => named.extend(attrs.into_iter().map(Box::from)),
                Some(AttrOp::Namespace { dst, obj }) if selfs.contains(&obj) => {
                    namespaces.push(dst)
                }
                _ => {}
            }
            match &inst.kind {
                InstKind::MethodCall {
                    recv, method, args, ..
                } if method == "__init__" || method == "setdefault" => {
                    if method == "__init__" {
                        // `self.__init__()`, `super().__init__()`, or a class's `__init__`
                        // handed the object itself (`Base.__init__(self)`).
                        calls_init |= selfs.contains(recv)
                            || supers.contains(recv)
                            || args.first().is_some_and(|a| selfs.contains(a));
                    } else if the_state(*recv) {
                        let k = args
                            .first()
                            .and_then(|a| shape.str_const(shape.copy_root(*a)));
                        defaults.extend(k.map(Box::from));
                    }
                }
                InstKind::Call {
                    callee_var: Some(c),
                    args,
                    ..
                } => {
                    let init = matches!(shape.inst(shape.copy_root(*c)).map(|i| &i.kind),
                        Some(InstKind::AttrLoad { attr, .. }) if attr == "__init__");
                    calls_init |= init && args.first().is_some_and(|a| selfs.contains(a));
                }
                _ => {}
            }
        }
        for ns in namespaces {
            let held = aliases_of(f, [ns]);
            for inst in insts(f) {
                if !inst.kind.operands().iter().any(|v| held.contains(v)) {
                    continue;
                }
                let setdefault = matches!(&inst.kind, InstKind::MethodCall { method, .. } if method == "setdefault");
                // `ns.setdefault(k)`: a default of `None`, which [`namespace_op`] reads as no
                // store (no type comes of it), and yet the key is there after it.
                let none_default = match &inst.kind {
                    InstKind::MethodCall { args, kwargs, .. }
                        if setdefault && args.len() == 1 && kwargs.is_empty() =>
                    {
                        Some(key(args[0]))
                    }
                    _ => None,
                };
                match namespace_op(&inst.kind, &held, key) {
                    NamespaceOp::Stores {
                        name: AttrName::Named(attr),
                        ..
                    } => {
                        if setdefault {
                            defaults.insert(Box::from(&*attr));
                        }
                        named.insert(Box::from(&*attr));
                    }
                    NamespaceOp::Updates(keywords) => {
                        named.extend(
                            keywords
                                .iter()
                                .filter_map(|(k, _)| k.as_deref())
                                .map(Box::from),
                        );
                    }
                    NamespaceOp::Reads => {
                        if let Some(AttrName::Named(attr)) = none_default {
                            defaults.insert(Box::from(&*attr));
                            named.insert(Box::from(&*attr));
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    RestoreStores {
        named: named.into_iter().collect(),
        whole_state: false,
        calls_init,
        defaults: defaults.into_iter().collect(),
    }
}

/// What modules store into the attributes of the instances of another module's class, by the
/// canonical class and the attribute.
type StoredAttrs = FxHashMap<String, FxHashMap<String, StoredElsewhere>>;

/// What project modules store into the globals of other modules and into the instances of
/// their classes ([`ModuleDecls::stores_elsewhere`]), joined by what they store into, and the
/// names whose [`ModuleDecls::store_fallbacks`] hold, by module, in each module they store into.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub(super) struct Elsewhere {
    globals: Metered<FxHashMap<String, StoredElsewhere>, tables::ElsewhereGlobals>,
    attrs: Metered<StoredAttrs, tables::ElsewhereAttrs>,
    /// The same of the stores test modules make, which run only under the test runner
    /// ([`ProjectDecls::attr_elsewhere`]).
    attrs_in_tests: Metered<StoredAttrs, tables::ElsewhereAttrsInTests>,
    /// The attributes a module binds on the instances of a class of another module, by canonical
    /// class, with the code that sees the stores ([`OnInstances`]). A deletion or a change in
    /// place of the object leaves what the class binds ([`ProjectDecls::bound_on_instances`]).
    /// A name heki cannot read (`head*tail`) is under `class*` ([`Self::store_on_instance`]).
    on_instances:
        Metered<FxHashMap<String, FxHashMap<String, OnInstances>>, tables::ElsewhereOnInstances>,
    /// The modules and the classes of other modules some module stores into under a name heki
    /// cannot read ([`StoresElsewhere::unnamed`]), with the code that sees the store
    /// ([`seen_by`]): into a module, a test module's store is in [`Self::unnamed_in_tests`].
    unnamed: Metered<FxHashMap<String, Asker>, tables::ElsewhereUnnamed>,
    /// The globals of other modules a test module stores into by name, or whose object it
    /// changes in place (`cfg.HANDLERS["run"] = f`), joined as [`Self::globals`] are: a store for
    /// the code of test modules alone ([`ProjectDecls::global_type`],
    /// [`ProjectDecls::global_stored_elsewhere`],
    /// [`ProjectDecls::global_rebound_by_store`]).
    globals_in_tests: Metered<FxHashMap<String, StoredElsewhere>, tables::ElsewhereGlobalsInTests>,
    /// The modules a test module stores into under a name heki cannot read: a rebinding for the
    /// code of test modules alone ([`ProjectDecls::global_rebound_by_store`]).
    unnamed_in_tests: Metered<FxHashSet<String>, tables::ElsewhereUnnamedInTests>,
    /// The globals of other modules whose object a module hands to code that may change it
    /// ([`StoresElsewhere::handed_on`]), with the code that sees the change ([`seen_by`]):
    /// their tables are fixed no longer ([`ProjectDecls::table_changed_elsewhere`]).
    handed_on: Metered<FxHashMap<String, Asker>, tables::ElsewhereHandedOn>,
    held: Metered<FxHashMap<String, FxHashSet<StoreTarget>>, tables::ElsewhereHeld>,
    /// By module, the names whose type comes from reading a global of it that is in
    /// [`Self::handed_on`] (`self.job = JOBS["run"]`): one candidate, as what is read out of the
    /// global is ([`ProjectDecls::handed_on`]).
    opened: Metered<FxHashMap<String, FxHashSet<StoreTarget>>, tables::ElsewhereOpened>,
    /// The attributes some module stores through a receiver of no class heki knows
    /// ([`StoresElsewhere::untyped_attrs`]), with the code that sees the store ([`seen_by`]).
    untyped_attrs: Metered<SeenBy<String>, tables::ElsewhereUntypedAttrs>,
    /// Those of them some module stores through a receiver that may be an instance
    /// ([`StoresElsewhere::untyped_on_instances`]), with the code that sees the store
    /// ([`seen_by`]).
    untyped_on_instances: Metered<FxHashMap<String, Asker>, tables::ElsewhereUntypedOnInstances>,
    /// The attributes some module stores through a receiver of classes outside the project
    /// only, with those classes ([`StoresElsewhere::untyped_on`]).
    untyped_on:
        Metered<FxHashMap<String, FxHashMap<String, ValuesSeen>>, tables::ElsewhereUntypedOn>,
    /// The attributes some module stores through a receiver read from an attribute or a global,
    /// with its class or module and its name ([`StoresElsewhere::through_loads`]).
    through_loads:
        Metered<FxHashMap<String, FxHashSet<(String, String)>>, tables::ElsewhereThroughLoads>,
    /// The names some module stores a value in that heki does not follow
    /// ([`StoresElsewhere::unfollowed`]).
    unfollowed: Metered<FxHashSet<String>, tables::ElsewhereUnfollowed>,
    /// The attributes some module stores a named object to through a receiver of no class
    /// ([`StoresElsewhere::untyped_callables`]), with the code that sees the store ([`seen_by`]).
    untyped_callables: Metered<FxHashMap<String, Asker>, tables::ElsewhereUntypedCallables>,
    /// The names some module stores a value under on what may be any object
    /// ([`StoreTie::Any`]), or through a parameter whose uses heki may not all see, with the code
    /// that sees the stores: a special method on what may be any class.
    untyped_values: Metered<FxHashMap<String, ValuesSeen>, tables::ElsewhereUntypedValues>,
    /// Those of them some module stores past the guard of a frozen class
    /// ([`StoresElsewhere::untyped_past_guard`]).
    untyped_past_guard: Metered<FxHashSet<String>, tables::ElsewhereUntypedPastGuard>,
    /// Some module stores under a name heki cannot read through such a receiver
    /// ([`StoresElsewhere::untyped_unnamed`]), with the code that sees the store ([`also_by`]).
    untyped_unnamed: Option<Asker>,
    /// One such store gets past the guard ([`StoresElsewhere::untyped_unnamed_past_guard`]).
    untyped_unnamed_past_guard: bool,
    /// The attributes some module deletes through such a receiver
    /// ([`StoresElsewhere::untyped_deleted`]).
    untyped_deleted: Metered<FxHashSet<String>, tables::ElsewhereUntypedDeleted>,
    /// By the canonical project class, the attributes some module deletes through a receiver
    /// of the class ([`StoresElsewhere::deleted_attrs`]).
    deleted_attrs: Metered<FxHashMap<String, FxHashSet<String>>, tables::ElsewhereDeletedAttrs>,
    /// The names some module stores by name through a value that may be any module
    /// ([`StoresElsewhere::any_module_globals`]), with the code that sees the store
    /// ([`seen_by`]).
    any_module_globals: Metered<SeenBy<String>, tables::ElsewhereAnyModuleGlobals>,
    /// The constant names some module stores under through a receiver that may be a class
    /// object ([`StoresElsewhere::on_classes`]), with the code that sees the store ([`seen_by`]).
    on_classes: Metered<FxHashMap<String, Asker>, tables::ElsewhereOnClasses>,
    /// The `head` and `tail` of the names built at run time some module stores under through
    /// such a receiver ([`StoredName::Built`]).
    on_classes_built: Metered<FxHashMap<(String, String), Asker>, tables::ElsewhereOnClassesBuilt>,
    /// The canonical project classes some module stores into under a name heki cannot read
    /// through their class object ([`StoresElsewhere::unnamed_on_classes`]).
    unnamed_on_classes: Metered<FxHashMap<String, NamesSeen>, tables::ElsewhereUnnamedOnClasses>,
    /// The canonical classes whose pydantic configuration some module may change in place
    /// ([`StoresElsewhere::thawed_configs`]), with the code that sees the change ([`seen_by`]).
    thawed_configs: Metered<FxHashMap<String, Asker>, tables::ElsewhereThawedConfigs>,
    /// The canonical project classes a special method, or a name stored through a parameter or
    /// another receiver that does not name the class, is stored on after their body
    /// ([`StoresElsewhere::hook_sites`]), and the library classes a store lands on
    /// ([`ProjectDecls::bound_on_library_class`]), with its name: a special method through their class
    /// object, either through a parameter of a function a class decorator of theirs names or a
    /// call hands them to ([`StoresElsewhere::handed_classes`]). By class, then by name: every lookup of a member
    /// asks it of each class along the MRO.
    hooked_classes: Metered<FxHashMap<String, SeenBy<String>>, tables::ElsewhereHookedClasses>,
    /// The canonical project classes, and library classes, whose instances code may give a
    /// state the catalog rows of their library class do not describe
    /// ([`StoresElsewhere::state_set_on`]), with the code that sees it.
    state_set_on: Metered<FxHashMap<String, Asker>, tables::ElsewhereStateSetOn>,
    /// The canonical project classes handed to each parameter a hook is stored through: as a
    /// class decorator's first parameter, or by a call, each with the code that sees the hook
    /// bound on it (as in [`Self::hooked_classes`], for this parameter's stores alone).
    hook_param_classes:
        Metered<FxHashMap<(String, u8), SeenBy<String>>, tables::ElsewhereHookParamClasses>,
    /// The project submodules, by canonical fqn, whose package's attribute naming them some
    /// other module binds (`pkg.model = remote`), with the code that sees the store
    /// ([`seen_by`], [`ProjectDecls::package_attr_stored`]).
    package_attrs: Metered<FxHashMap<String, Asker>, tables::ElsewherePackageAttrs>,
    /// The names a store through a parameter binds on a project module a call hands it
    /// (`install(api)` with `def install(module): module.backend = remote`), by the module: an
    /// import name of the module, as [`ProjectDecls::import_name_stored`] gives it
    /// (`app.backend`), or a submodule whose package is handed over, by canonical fqn
    /// (`pkg.model`), with the code that sees the store ([`seen_by`]). Only a call through the
    /// name reads it, as one candidate ([`ProjectDecls::param_stored`]): a class statement
    /// reading its base through the name, and a value read through it, stay what the import
    /// gave.
    param_stores: Metered<FxHashMap<String, SeenBy<String>>, tables::ElsewhereParamStores>,
    /// The canonical project classes a store binding `__new__` may bind it on, with the code that
    /// sees it ([`StoresElsewhere::tied_stores`]): through their class object, or through a
    /// parameter the project hands them.
    new_on_classes: Metered<FxHashMap<String, Asker>, tables::ElsewhereNewOnClasses>,
    /// The names outside the project such a store binds it through ([`StoreTie::Library`]).
    new_on_library: Metered<FxHashMap<String, Asker>, tables::ElsewhereNewOnLibrary>,
    unnamed_reach: UnnamedReach,
}

/// The code that sees the stores of one attribute on the instances of a class of another module
/// ([`seen_by`]), `None` where no module stores it so ([`Elsewhere::on_instances`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, serde::Serialize, serde::Deserialize)]
struct OnInstances {
    /// Through a receiver the module types with the class (`client = api.Service()`,
    /// `client.fetch = fake`): [`Elsewhere::attrs`] holds the type of what it binds.
    typed: Option<Asker>,
    /// Through a global holding an instance of the class (`api.service.fetch = fake`,
    /// [`ProjectDecls::file_stores_on_held_objects`]), or, for the name `*`, of any module under a
    /// name heki cannot read: no type of what it binds is kept.
    through_global: Option<Asker>,
}

/// Whether the code `asker` names sees a store the code `by` sees makes ([`sees`]).
fn seen(by: Option<Asker>, asker: Asker) -> bool {
    by.is_some_and(|by| sees(by, asker))
}

/// `seen` with a store of a module whose code `by` names ([`seen_by`]).
fn also_by(seen: &mut Option<Asker>, by: Asker) {
    if by == Asker::Production || seen.is_none() {
        *seen = Some(by);
    }
}

/// The keys some module stores under, each with the code that sees the store ([`seen_by`]).
type SeenBy<K> = FxHashMap<K, Asker>;

/// Note that a module whose code `by` names stores under `key`. A test module's store runs only
/// under the test runner: the code of test modules alone sees it, unless a module that is no
/// test module stores there too.
fn seen_by<K>(seen: std::collections::hash_map::Entry<'_, K, Asker>, by: Asker) {
    let entry = seen.or_insert(by);
    if by == Asker::Production {
        *entry = Asker::Production;
    }
}

/// The place a name of [`StoresElsewhere::handed_on`] names, and [`heki_ir::INNER`], once or more,
/// for the containers inside its container.
fn place_and_part(place: &str) -> (&str, &str) {
    place.split_at(place.find(heki_ir::INNER).unwrap_or(place.len()))
}

/// The code that sees the values modules store under a name ([`seen_by`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct ValuesSeen {
    /// Any of them.
    any: Option<Asker>,
    /// Those that may be callables.
    callable: Option<Asker>,
}

/// The code that stores on a class object under names heki cannot read.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct NamesSeen {
    any: Option<Asker>,
    /// Under one that may be new to the class: none of a function it has
    /// ([`TiedName::ItsFunctions`]).
    new: Option<Asker>,
}

impl NamesSeen {
    fn store(&mut self, new: bool, by: Asker) {
        also_by(&mut self.any, by);
        if new {
            also_by(&mut self.new, by);
        }
    }
}

impl Elsewhere {
    /// Files a store under `name` on the class `class` in [`Self::hooked_classes`]: one built at
    /// run time (`head*tail`, [`StoresElsewhere::tied_stores`]) under `class*`, whose few names a
    /// lookup compares one by one ([`ProjectDecls::hooked_class`]). `class` has an entry then too.
    fn store_on_class(&mut self, class: &str, name: &str, by: Asker) {
        if name.contains('*') {
            return self.store_built_on_class(class, &[(name, by)]);
        }
        let names = self.hooked_classes.entry(class.to_owned()).or_default();
        seen_by(names.entry(name.to_owned()), by);
    }

    /// [`Self::store_on_class`] for names built at run time, all on one class.
    fn store_built_on_class(&mut self, class: &str, stored: &[(&str, Asker)]) {
        self.hooked_classes.entry(class.to_owned()).or_default();
        let names = self.hooked_classes.entry(format!("{class}*")).or_default();
        names.reserve(stored.len());
        for (name, by) in stored {
            seen_by(names.entry((*name).to_owned()), *by);
        }
    }

    /// Files a store under `name` through an instance of the project class `class` in
    /// [`Self::on_instances`], one built at run time as [`Self::store_on_class`] does.
    fn store_on_instance(&mut self, class: &str, name: &str, by: Asker) {
        let built = if name.contains('*') { "*" } else { "" };
        let names = (self.on_instances.entry(format!("{class}{built}"))).or_default();
        also_by(
            &mut names.entry(name.to_owned()).or_default().through_global,
            by,
        );
    }
}

/// Whether a store under the name `stored`, built at run time (`head*tail`), may bind `name`.
fn fits_built(stored: &str, name: &str) -> bool {
    (stored.split_once('*')).is_some_and(|(h, t)| crate::fits_ends(name, h, t))
}

impl ValuesSeen {
    /// With a value a module whose code `by` names stores, which may be a callable or not.
    fn store(&mut self, callable: bool, by: Asker) {
        also_by(&mut self.any, by);
        if callable {
            also_by(&mut self.callable, by);
        }
    }

    /// With the values `other` holds.
    fn join(&mut self, other: ValuesSeen) {
        for (seen, by) in [
            (&mut self.any, other.any),
            (&mut self.callable, other.callable),
        ] {
            if let Some(by) = by {
                also_by(seen, by);
            }
        }
    }
}

/// The code that sees what the code `a` names and the code `b` names both make: production
/// code only when both are.
fn both(a: Asker, b: Asker) -> Asker {
    match (a, b) {
        (Asker::Production, Asker::Production) => Asker::Production,
        _ => Asker::Tests,
    }
}

/// By parameter of a project function (its fqn and position), the parameters handed on to it
/// ([`StoresElsewhere::handed_params`]), each with the code that sees the handover.
type Handovers = FxHashMap<(String, u8), FxHashMap<(String, u8), Asker>>;

/// The classes, by parameter, handed to it (`got`, with the code that sees the handover).
type HandedClasses = FxHashMap<(String, u8), FxHashMap<String, Asker>>;

/// By parameter of a project function (its fqn and position), the names it stores through it,
/// each with what the stores bind and the code that sees them
/// ([`StoresElsewhere::param_globals`]).
type ParamGlobals<'d> = FxHashMap<(String, u8), Vec<(&'d str, &'d StoredElsewhere, Asker)>>;

/// The names stored through each parameter of a project function (its fqn and position), with the
/// code that sees the values.
type ValuesByParam = FxHashMap<(String, u8), FxHashMap<TiedName, ValuesSeen>>;

/// The names under which functions store named objects through their own parameters, with the
/// code that sees each store ([`StoresElsewhere::param_callables`]), and the parameters any call
/// hands a value of no project class ([`StoresElsewhere::handed_unknown`]): a test's call counts
/// for production code too.
#[derive(Default)]
struct ParamStores {
    names: FxHashMap<(String, u8), FxHashMap<String, Asker>>,
    /// The names under which they store any value ([`StoreTie::Param`]).
    values: ValuesByParam,
    /// Those through one annotated with a project class or any object ([`StoreTie::Handed`]).
    annotated: ValuesByParam,
    unknown: FxHashSet<(String, u8)>,
    /// [`StoresElsewhere::escaped`].
    escaped: FxHashSet<String>,
}

/// What [`ProjectDecls::join_hooked_classes`] reads of the modules' stores: the names stored
/// through each parameter, the handovers, and the stores of named objects through parameters.
type JoinedStores<'a> = (
    &'a FxHashMap<(String, u8), FxHashMap<String, Asker>>,
    &'a Handovers,
    &'a ParamStores,
);

/// The classes the parameter `key` gets: those handed to it and to every parameter handed on to
/// it, along any chain of `handovers`; with `only`, those the code it names hands alone.
fn handed_to<'g>(
    closure: &Closure<&'g (String, u8), KeySet<String>>,
    budget: &Budget,
    key: &'g (String, u8),
    (got, handovers): (&'g HandedClasses, &'g Handovers),
    only: Option<Asker>,
) -> Rc<KeySet<String>> {
    let by = move |by: &Asker| only.is_none_or(|o| *by == o);
    let own = |k: &'g (String, u8)| -> KeySet<String> {
        let classes = got.get(k).into_iter().flatten();
        (classes.filter(|(_, b)| by(b)))
            .map(|(c, _)| c.clone())
            .collect()
    };
    let next = |k: &'g (String, u8), out: &mut Vec<&'g (String, u8)>| {
        let handing = handovers.get(k).into_iter().flatten();
        out.extend(handing.filter(|(_, b)| by(b)).map(|(from, _)| from));
    };
    closure
        .ask(budget, key, own, next)
        .open_means(Rc::default())
}

/// The modules the parameter `key` gets: those calls hand to it and to every parameter handed on
/// to it, along any chain of `handovers`, each parameter visited once; with `only`, those the
/// code it names hands alone. It keeps one set, for `key`, so a long chain of handovers costs
/// one step per parameter.
fn modules_handed_to<'g>(
    budget: &Budget,
    key: &'g (String, u8),
    (got, handovers): (&'g HandedClasses, &'g Handovers),
    only: Option<Asker>,
) -> BTreeSet<&'g str> {
    let by = |by: &Asker| only.is_none_or(|o| *by == o);
    let mut modules = BTreeSet::new();
    // An unmetered budget is never spent: the walk ends with every parameter visited.
    let _ = reach::<_, ()>(
        budget,
        [key],
        |k, out| {
            let handing = handovers.get(k).into_iter().flatten();
            out.extend(handing.filter(|(_, b)| by(b)).map(|(from, _)| from));
        },
        |k| {
            let handed = got.get(k).into_iter().flatten();
            modules.extend(handed.filter(|(_, b)| by(b)).map(|(m, _)| m.as_str()));
            Visit::Expand
        },
    );
    modules
}

/// Whether the code `asker` names sees a store that the code `stored_by` names makes
/// ([`seen_by`]).
pub(super) fn sees(stored_by: Asker, asker: Asker) -> bool {
    stored_by == Asker::Production || asker == Asker::Tests
}

/// The keys of `before` and `after` whose values differ.
fn changed_keys<'a, K: Eq + std::hash::Hash, V: PartialEq, T: Tallied>(
    before: &'a Metered<FxHashMap<K, V>, T>,
    after: &'a Metered<FxHashMap<K, V>, T>,
) -> Vec<&'a K> {
    (before.keys().chain(after.keys()))
        .filter(|k| before.get(*k) != after.get(*k))
        .collect()
}

/// Whether Python looks `name` up as a special method (`__setattr__`, `__iter__`): R1 takes one
/// bound on a class after its body to be bound under its own name.
fn is_special_name(name: &str) -> bool {
    name.len() > 4 && name.starts_with("__") && name.ends_with("__")
}

/// What other modules store into a module: its globals and the attributes of its classes, by
/// name, or ones heki cannot name.
#[derive(Default)]
struct Touched {
    globals: FxHashSet<String>,
    attrs: FxHashSet<String>,
    any_global: bool,
    any_attr: bool,
}

impl Touched {
    /// The names of the module whose `fallbacks` hold: those a function of its fixpoint stores
    /// when it reads a name other modules store into, or one of these names in turn.
    fn held(&self, fallbacks: &StoreFallbacks) -> FxHashSet<StoreTarget> {
        fallbacks.readers_of(|read| match read {
            StoreTarget::Global(name) => self.any_global || self.globals.contains(name),
            StoreTarget::Attr(_, attr) => self.any_attr || self.attrs.contains(attr),
        })
    }
}

impl StoreFallbacks {
    /// The names a function of the module's fixpoint stores when it reads a name `touched`
    /// holds for, or one of these names in turn.
    fn readers_of(&self, touched: impl Fn(&StoreTarget) -> bool) -> FxHashSet<StoreTarget> {
        let dependencies = &self.dependencies;
        let mut readers: FxHashMap<&StoreTarget, Vec<usize>> = FxHashMap::default();
        for (i, d) in dependencies.iter().enumerate() {
            for read in &d.reads {
                readers.entry(read).or_default().push(i);
            }
        }
        let starts =
            (0..dependencies.len()).filter(|&i| dependencies[i].reads.iter().any(&touched));
        let next = |i: usize, out: &mut Vec<usize>| {
            for stored in &dependencies[i].stores {
                out.extend(readers.get(stored).into_iter().flatten().copied());
            }
        };
        let mut reached = vec![false; dependencies.len()];
        let budget = Budget::unmetered("store types");
        let walked = reach(&budget, starts, next, |i| {
            reached[i] = true;
            Visit::<()>::Expand
        });
        // Past the budget, every fallback holds.
        let every = walked.is_open();
        dependencies
            .iter()
            .zip(reached)
            .filter(|&(_, reached)| every || reached)
            .flat_map(|(d, _)| d.stores.iter().cloned())
            .collect()
    }
}

impl Elsewhere {
    /// The `KeyKind::GrownGlobal` keys whose answers differ in `after`: the globals, the
    /// classes, and the modules.
    pub(super) fn changes(&self, after: &Self) -> BTreeSet<String> {
        let mut out = BTreeSet::new();
        out.extend(
            changed_keys(&self.globals, &after.globals)
                .into_iter()
                .cloned(),
        );
        out.extend(
            changed_keys(&self.globals_in_tests, &after.globals_in_tests)
                .into_iter()
                .cloned(),
        );
        out.extend(changed_keys(&self.attrs, &after.attrs).into_iter().cloned());
        out.extend(
            changed_keys(&self.attrs_in_tests, &after.attrs_in_tests)
                .into_iter()
                .cloned(),
        );
        out.extend(
            changed_keys(&self.on_instances, &after.on_instances)
                .into_iter()
                .map(|c| c.trim_end_matches('*').to_owned()),
        );
        out.extend(
            changed_keys(&self.unnamed, &after.unnamed)
                .into_iter()
                .cloned(),
        );
        out.extend(
            changed_keys(&self.handed_on, &after.handed_on)
                .into_iter()
                .cloned(),
        );
        out.extend(names_in_one(&self.unnamed_in_tests, &after.unnamed_in_tests).cloned());
        let untyped = changed_keys(&self.untyped_attrs, &after.untyped_attrs);
        out.extend(untyped.into_iter().map(|attr| untyped_key(attr)));
        let on_any = changed_keys(&self.untyped_on_instances, &after.untyped_on_instances);
        out.extend(on_any.into_iter().map(|attr| untyped_key(attr)));
        let unfollowed = names_in_one(&self.unfollowed, &after.unfollowed);
        out.extend(unfollowed.map(|name| untyped_key(name)));
        let untyped_on = changed_keys(&self.untyped_on, &after.untyped_on);
        let through = changed_keys(&self.through_loads, &after.through_loads);
        out.extend((untyped_on.iter().chain(&through)).map(|attr| untyped_key(attr)));
        let callables = changed_keys(&self.untyped_callables, &after.untyped_callables);
        out.extend(callables.into_iter().map(|attr| untyped_callable_key(attr)));
        let values = changed_keys(&self.untyped_values, &after.untyped_values);
        out.extend(values.into_iter().map(|attr| untyped_value_key(attr)));
        if self.untyped_unnamed != after.untyped_unnamed {
            out.insert(UNTYPED_UNNAMED_KEY.to_owned());
        }
        let past_guard = names_in_one(&self.untyped_past_guard, &after.untyped_past_guard);
        out.extend(past_guard.map(|attr| past_guard_key(attr)));
        if self.untyped_unnamed_past_guard != after.untyped_unnamed_past_guard {
            out.insert(PAST_GUARD_UNNAMED_KEY.to_owned());
        }
        let deleted = names_in_one(&self.untyped_deleted, &after.untyped_deleted);
        out.extend(deleted.map(|attr| untyped_deleted_key(attr)));
        let deleted_attrs = changed_keys(&self.deleted_attrs, &after.deleted_attrs);
        out.extend(deleted_attrs.into_iter().map(|c| deleted_attrs_key(c)));
        let any_module = changed_keys(&self.any_module_globals, &after.any_module_globals);
        out.extend(any_module.into_iter().map(|name| any_module_key(name)));
        let on_classes = changed_keys(&self.on_classes, &after.on_classes);
        out.extend(on_classes.iter().map(|name| on_classes_key(name)));
        if on_classes.iter().any(|name| name.starts_with('_')) {
            out.insert(ON_CLASSES_PRIVATE_KEY.to_owned());
        }
        if self.on_classes_built != after.on_classes_built {
            out.insert(ON_CLASSES_BUILT_KEY.to_owned());
        }
        let unnamed_on_classes = changed_keys(&self.unnamed_on_classes, &after.unnamed_on_classes);
        out.extend(
            unnamed_on_classes
                .into_iter()
                .map(|c| unnamed_on_class_key(c)),
        );
        let thawed = changed_keys(&self.thawed_configs, &after.thawed_configs);
        out.extend(thawed.into_iter().map(|c| thawed_config_key(c)));
        let held = changed_keys(&self.held, &after.held).into_iter();
        out.extend((held.chain(changed_keys(&self.opened, &after.opened))).cloned());
        let hooked = changed_keys(&self.hooked_classes, &after.hooked_classes);
        out.extend((hooked.into_iter()).map(|c| hooked_class_key(c.trim_end_matches('*'))));
        let state_set = changed_keys(&self.state_set_on, &after.state_set_on);
        out.extend(state_set.into_iter().map(|c| state_set_key(c)));
        out.extend(
            changed_keys(&self.package_attrs, &after.package_attrs)
                .into_iter()
                .cloned(),
        );
        for module in changed_keys(&self.param_stores, &after.param_stores) {
            let names = ([self, after].into_iter())
                .filter_map(|e| e.param_stores.get(module))
                .flat_map(|names| names.keys());
            out.extend(names.map(|name| member_fqn(module, name)));
        }
        if self.new_on_classes != after.new_on_classes
            || self.new_on_library != after.new_on_library
        {
            out.insert(untyped_value_key("__new__"));
        }
        self.unnamed_reach.changes(&after.unnamed_reach, &mut out);
        out
    }
}

impl StoredElsewhere {
    /// Whether every store binds `None` or deletes the name, which adds nothing to its type.
    fn binds_no_value(&self) -> bool {
        let binds = self.ty.is_some() || self.in_place || self.copied;
        (self.none || self.deleted) && !binds && self.changed.is_none()
    }

    /// Join what another module's stores bind.
    fn join(&mut self, other: &StoredElsewhere) {
        self.in_place |= other.in_place;
        self.none |= other.none;
        self.deleted |= other.deleted;
        self.past_guard |= other.past_guard;
        self.copied |= other.copied;
        if let Some(added) = &other.changed {
            join_added(&mut self.changed, added);
        }
        self.ty = match (self.ty.take(), &other.ty) {
            (t, None) => t,
            (None, t) => t.clone(),
            (Some(Some(a)), Some(Some(b))) => Some(a.join(b)),
            (Some(_), Some(_)) => Some(None),
        };
    }

    /// The join of `own` and what these stores bind, with what the changes in place add:
    /// `None` when it is unknown or rebinding in place may change it.
    fn joined_with(&self, own: &Ty) -> Option<Ty> {
        let t = match &self.ty {
            Some(other) => own.join(other.as_ref()?)?,
            None => own.clone(),
        };
        let t = match &self.changed {
            Some(added) => t.with_added(added),
            None => t,
        };
        Some(t).filter(|t| kept_in_declarations(t) && (!self.in_place || keeps_in_place(t)))
    }
}

impl ProjectDecls {
    /// [`Self::elsewhere`].
    pub(super) fn stores_elsewhere(&self) -> Elsewhere {
        let mut out = Elsewhere::default();
        let mut touched: FxHashMap<String, Touched> = FxHashMap::default();
        // The parameters hooks are stored through, and the classes calls hand to parameters.
        let mut hook_params: FxHashMap<(String, u8), FxHashMap<String, Asker>> =
            FxHashMap::default();
        let mut handed: FxHashMap<(String, u8), FxHashMap<String, Asker>> = FxHashMap::default();
        let mut handed_modules: HandedClasses = FxHashMap::default();
        let mut param_globals: ParamGlobals = FxHashMap::default();
        let mut handovers: Handovers = FxHashMap::default();
        let mut through_params = ParamStores::default();
        let mut new_classes: FxHashMap<String, Asker> = FxHashMap::default();
        // The module `fqn` is in (or names), and the rest of it, when that is not `m`.
        let owner = |fqn: &str, m: &ModuleDecls| {
            let (owner, rest) = self.split_module(fqn)?;
            (owner.module_name != m.module_name).then(|| (owner.module_name.clone(), rest.len()))
        };
        for m in self.modules.values() {
            let Some(stores) = m.stores_elsewhere.as_deref() else {
                continue;
            };
            for attr in &stores.untyped_attrs {
                seen_by(
                    out.untyped_attrs.entry(attr.clone()),
                    Asker::of(m.test_module),
                );
            }
            for attr in &stores.untyped_on_instances {
                seen_by(
                    out.untyped_on_instances.entry(attr.clone()),
                    Asker::of(m.test_module),
                );
            }
            for (attr, classes) in &stores.untyped_on {
                let on = out.untyped_on.entry(attr.clone()).or_default();
                for (class, callable) in classes {
                    let seen = on.entry(class.clone()).or_default();
                    seen.store(*callable, Asker::of(m.test_module));
                }
            }
            for (attr, reads) in &stores.through_loads {
                let through = out.through_loads.entry(attr.clone()).or_default();
                through.extend(reads.iter().cloned());
            }
            out.unfollowed.extend(stores.unfollowed.iter().cloned());
            for attr in &stores.untyped_callables {
                seen_by(
                    out.untyped_callables.entry(attr.clone()),
                    Asker::of(m.test_module),
                );
            }
            if stores.untyped_unnamed {
                also_by(&mut out.untyped_unnamed, Asker::of(m.test_module));
            }
            out.untyped_past_guard
                .extend(stores.untyped_past_guard.iter().cloned());
            out.untyped_unnamed_past_guard |= stores.untyped_unnamed_past_guard;
            out.untyped_deleted
                .extend(stores.untyped_deleted.iter().cloned());
            for (class, attrs) in &stores.deleted_attrs {
                let deleted = out.deleted_attrs.entry(self.canonical(class)).or_default();
                deleted.extend(attrs.iter().cloned());
            }
            let by = Asker::of(m.test_module);
            for name in &stores.any_module_globals {
                seen_by(out.any_module_globals.entry(name.clone()), by);
            }
            for name in &stores.on_classes {
                match name {
                    StoredName::Named(n) => seen_by(out.on_classes.entry(n.clone()), by),
                    StoredName::Built { head, tail } => {
                        seen_by(out.on_classes_built.entry((head.clone(), tail.clone())), by)
                    }
                };
            }
            for (class, new) in &stores.unnamed_on_classes {
                let seen = out.unnamed_on_classes.entry(self.canonical(class));
                seen.or_default().store(*new, by);
            }
            for class in &stores.thawed_configs {
                seen_by(out.thawed_configs.entry(self.canonical(class)), by);
            }
            for site in &stores.hook_sites {
                for class in &site.classes {
                    let names = out.hooked_classes.entry(self.canonical(class)).or_default();
                    seen_by(names.entry(site.name.clone()), by);
                }
                if let Some((fqn, k)) = &site.through_param {
                    let on_param = hook_params.entry((self.canonical(fqn), *k)).or_default();
                    seen_by(on_param.entry(site.name.clone()), by);
                }
            }
            for (tie, name, callable) in &stores.tied_stores {
                let key = |fqn: &str, k: u8| (self.canonical(fqn), k);
                let stored = match tie {
                    StoreTie::Any => out
                        .untyped_values
                        .entry(name.pattern().to_owned())
                        .or_default(),
                    StoreTie::Param(fqn, k) => {
                        let names = through_params.values.entry(key(fqn, *k)).or_default();
                        names.entry(name.clone()).or_default()
                    }
                    StoreTie::Handed(fqn, k, true) => {
                        let names = through_params.annotated.entry(key(fqn, *k)).or_default();
                        names.entry(name.clone()).or_default()
                    }
                    // Filed once the stores are in ([`Self::file_stores_on_held_objects`]).
                    StoreTie::Handed(_, _, false) | StoreTie::Global(_) => continue,
                    StoreTie::Classes(classes) => {
                        let name = name.pattern();
                        for class in classes.iter().map(|c| self.canonical(c)) {
                            if name.contains('*') {
                                out.store_on_instance(&class, name, by);
                            } else {
                                seen_by(new_classes.entry(class), by);
                            }
                        }
                        continue;
                    }
                    StoreTie::Library(class) => {
                        if name.pattern() == "__new__" {
                            seen_by(out.new_on_library.entry(class.clone()), by);
                        }
                        out.store_on_class(class, name.pattern(), by);
                        continue;
                    }
                };
                stored.store(*callable, by);
            }
            for class in &stores.state_set_on {
                seen_by(out.state_set_on.entry(self.canonical(class)), by);
            }
            for (fqn, k, class) in &stores.handed_classes {
                let key = (self.canonical(fqn), *k);
                seen_by(
                    handed.entry(key).or_default().entry(self.canonical(class)),
                    by,
                );
            }
            for (fqn, k, module) in &stores.handed_modules {
                let key = (self.canonical(fqn), *k);
                let modules = handed_modules.entry(key).or_default();
                seen_by(modules.entry(self.canonical(module)), by);
            }
            for g in &stores.param_globals {
                let key = (self.canonical(&g.function), g.param);
                let stores = param_globals.entry(key).or_default();
                stores.push((g.name.as_str(), &g.stored, by));
            }
            for (callee, k, from, at) in &stores.handed_params {
                let to = handovers.entry((self.canonical(callee), *k)).or_default();
                seen_by(to.entry((self.canonical(from), *at)), by);
            }
            for (fqn, k, attr) in &stores.param_callables {
                let names = through_params
                    .names
                    .entry((self.canonical(fqn), *k))
                    .or_default();
                seen_by(names.entry(attr.clone()), by);
            }
            for (fqn, k) in &stores.handed_unknown {
                through_params.unknown.insert((self.canonical(fqn), *k));
            }
            (through_params.escaped).extend(stores.escaped.iter().map(|f| self.canonical(f)));
            // A module's own global counts too: an import in a function of the module binds it
            // without loading it (`from pkg.rows import ROWS` in `pkg.rows` itself), which the
            // module's own tables do not see ([`heki_ir::ModuleConstants::tables`]).
            for fqn in &stores.handed_on {
                // An attribute of any class (`.handlers`) is no name to follow.
                let (name, part) = place_and_part(fqn);
                let any = name.starts_with('.').then(|| name.to_owned());
                let name = any.clone().unwrap_or_else(|| self.canonical(name));
                if any.is_some() || self.split_module(&name).is_some() {
                    seen_by(out.handed_on.entry(name + part), by);
                }
            }
            for (written, t) in &stores.globals {
                let from = (Some(m.module_name.as_str()), m.test_module);
                self.file_global_store((&mut out, &mut touched), written, t, from);
            }
            for (class, attrs) in &stores.attrs {
                let class = self.canonical(class);
                for (module, _) in owner(&class, m).into_iter() {
                    let into = touched.entry(module).or_default();
                    // A store of `None` alone, or a deletion, binds nothing a read of the name
                    // gives.
                    let binding = attrs.iter().filter(|(_, t)| !t.binds_no_value());
                    into.attrs.extend(binding.map(|(attr, _)| attr.clone()));
                    let joins = match by {
                        Asker::Production => out.attrs.entry(class.clone()),
                        Asker::Tests => out.attrs_in_tests.entry(class.clone()),
                    }
                    .or_default();
                    for (attr, t) in attrs {
                        joins.entry(attr.clone()).or_default().join(t);
                    }
                    let on_instances = out.on_instances.entry(class.clone()).or_default();
                    for (attr, _) in attrs.iter().filter(|(_, t)| t.binds()) {
                        let seen = on_instances.entry(attr.clone()).or_default();
                        also_by(&mut seen.typed, by);
                    }
                }
            }
            for fqn in &stores.unnamed {
                let fqn = self.canonical(fqn);
                for (module, rest) in owner(&fqn, m).into_iter() {
                    if rest == 0 && m.test_module {
                        out.unnamed_in_tests.insert(fqn.clone());
                        continue;
                    }
                    let into = touched.entry(module).or_default();
                    if rest == 0 {
                        into.any_global = true;
                    } else {
                        into.any_attr = true;
                    }
                    seen_by(out.unnamed.entry(fqn.clone()), by);
                }
            }
        }
        out.unnamed_reach = self.unnamed_reach(&HandedArguments {
            classes: &handed,
            modules: &handed_modules,
            handovers: &handovers,
            params: &through_params,
        });
        let joined = (&hook_params, &handovers, &through_params);
        self.join_hooked_classes(&mut out, joined, handed, &mut new_classes);
        let into = (&mut out, &mut touched);
        self.join_param_modules(into, &param_globals, handed_modules, &handovers);
        // A store through the class object of a class whose name a decorator may bind to another
        // object (a registry returning a class it holds) may land on any class, and so may one a
        // decorator or a call hands such a class.
        for (class, by) in new_classes {
            let replaced = (self.class(&class)).is_some_and(|d| {
                (d.decorators.iter())
                    .any(|dec| self.decorator_result(dec) == super::Decorated::Other)
                    || self.decorated_unfollowed(d)
            });
            match replaced {
                true => {
                    (out.untyped_values.entry("__new__".to_owned()).or_default()).store(true, by)
                }
                false => seen_by(out.new_on_classes.entry(class), by),
            }
        }
        out.held = touched
            .into_iter()
            .filter_map(|(module, into)| {
                let fallbacks = self.module(&module)?.store_fallbacks.as_deref()?;
                Some((module.clone(), into.held(fallbacks)))
            })
            .collect();
        out.opened = self.read_from_handed_on(&out.handed_on);
        out
    }

    /// [`Elsewhere::opened`], for the globals `handed_on` production code hands on, under every
    /// name of their objects.
    fn read_from_handed_on(
        &self,
        handed_on: &Metered<FxHashMap<String, Asker>, tables::ElsewhereHandedOn>,
    ) -> Metered<FxHashMap<String, FxHashSet<StoreTarget>>, tables::ElsewhereOpened> {
        let mut by_module: FxHashMap<&str, (&StoreFallbacks, FxHashSet<&str>)> =
            FxHashMap::default();
        for (fqn, _) in handed_on.iter().filter(|(_, by)| **by == Asker::Production) {
            // An item of a table whose inner containers change may be one of them.
            let (place, part) = place_and_part(fqn);
            if let Some((m, name)) = self.split_module(place)
                && let Some(fallbacks) = m.store_fallbacks.as_deref()
                && let Some((own, t)) = m.global_types.get_key_value(name)
                && (part.is_empty() || t.clone().read_from_place(None, |p| p == part) != *t)
                && m.declared_items.get(name) != Some(t)
            {
                let (_, names) = (by_module.entry(&m.module_name))
                    .or_insert_with(|| (fallbacks, FxHashSet::default()));
                names.extend(m.copied_tables.aliases(own).chain([own.as_str()]));
            }
        }
        (by_module.into_iter())
            .map(|(module, (fallbacks, names))| {
                let mut read = fallbacks.readers_of(
                    |t| matches!(t, StoreTarget::Global(name) if names.contains(name.as_str())),
                );
                // A type that does not come from the read is what it was.
                read.retain(|target| match target {
                    StoreTarget::Global(name) => fallbacks.globals.contains_key(name),
                    StoreTarget::Attr(class, attr) => {
                        (fallbacks.attrs.get(class)).is_some_and(|attrs| attrs.contains_key(attr))
                    }
                });
                (module.to_owned(), read)
            })
            .collect()
    }

    /// Files a store into the global `written` of a module (as the storing code names it),
    /// binding what `t` says: under the import name it binds again
    /// ([`Self::import_name_stored`]), else under the name, and, for a store a module's own
    /// statement makes, under the object the name gives too. A store into a package's attribute
    /// naming its submodule (`pkg.model = remote`) is noted for that submodule
    /// ([`Elsewhere::package_attrs`]). `from` is the module whose own statement stores, whose
    /// own names its own facts keep (`None` for a store through a parameter: it binds the
    /// import names and submodules of the module handed over alone, under
    /// [`Elsewhere::param_stores`]), and whether it is a test module: such a store runs only
    /// under the test runner, so the code of test modules alone sees it.
    fn file_global_store(
        &self,
        (out, touched): (&mut Elsewhere, &mut FxHashMap<String, Touched>),
        written: &str,
        t: &StoredElsewhere,
        (from, test): (Option<&str>, bool),
    ) {
        let other = |m: &ModuleDecls| from != Some(m.module_name.as_str());
        if let Some((holder, name)) = written.rsplit_once('.') {
            let package = self.canonical(holder);
            let submodule = format!("{package}.{name}");
            // An import binds the submodule itself there (`import pkg.model`).
            let back = || t.ty == Some(Some(Ty::Ref(submodule.clone())));
            if from != Some(package.as_str())
                && self.module(&submodule).is_some()
                && (t.binds() || t.deleted)
                && !back()
            {
                let stored = match from {
                    Some(_) => out.package_attrs.entry(submodule),
                    None => (out.param_stores.entry(package).or_default()).entry(name.to_owned()),
                };
                seen_by(stored, Asker::of(test));
            }
        }
        if let Some((owner, name)) = self.import_name_stored(written, Some(t))
            && other(owner)
        {
            match (from, test) {
                // A store through a parameter is read by a call through the name alone
                // ([`Elsewhere::param_stores`]).
                (None, _) => {
                    let module = owner.module_name.as_str();
                    let names = out.param_stores.entry(module.to_owned()).or_default();
                    let name = name[module.len() + 1..].to_owned();
                    seen_by(names.entry(name), Asker::of(test));
                }
                (Some(_), true) => out.globals_in_tests.entry(name).or_default().join(t),
                (Some(_), false) => out.globals.entry(name).or_default().join(t),
            }
        }
        // A store through a parameter binds the import names of the module handed over alone:
        // the readers of its other globals do not read a value they cannot join with the
        // global's own as one candidate, and would lose the call through it.
        if from.is_none() {
            return;
        }
        let fqn = self.canonical(written);
        let Some((owner, rest)) = self.split_module(&fqn).filter(|(owner, _)| other(owner)) else {
            return;
        };
        if test {
            out.globals_in_tests.entry(fqn).or_default().join(t);
            return;
        }
        let into = touched.entry(owner.module_name.clone()).or_default();
        into.globals.insert(rest.to_owned());
        out.globals.entry(fqn).or_default().join(t);
    }

    /// Files under [`Elsewhere::param_stores`] what functions store by name through a parameter
    /// (`stores`, by the parameter) into an import name of the project modules handed to it
    /// ([`Self::file_global_store`]): by a call naming the
    /// module ([`StoresElsewhere::handed_modules`], `handed`), to a parameter handed on to it
    /// along any chain of `handovers`, or as its default ([`ProjectDecls::default_globals`]).
    /// `install(api)` with `def install(module): module.backend = remote` binds `api.backend`
    /// again, as `api.backend = remote` would. The code that sees both the store and the
    /// handover sees it ([`both`]).
    fn join_param_modules(
        &self,
        into: (&mut Elsewhere, &mut FxHashMap<String, Touched>),
        stores: &ParamGlobals<'_>,
        handed: HandedClasses,
        handovers: &Handovers,
    ) {
        let (out, touched) = into;
        let mut got = handed;
        let handing = handovers.values().flat_map(FxHashMap::keys);
        let functions = (stores.keys().chain(handing))
            .filter_map(|(function, k)| Some((function, k, self.split_module(function)?)));
        for (function, k, (m, qualname)) in functions {
            let key = crate::FuncKey {
                module: m.module_name.clone(),
                qualname: qualname.to_owned(),
            };
            let defaults = self.default_globals(&key).iter();
            for (_, global) in defaults.filter(|(at, _)| at == k) {
                let named = self.canonical(&format!("{}.{global}", m.module_name));
                if self.module(&named).is_some() {
                    let modules = got.entry((function.clone(), *k)).or_default();
                    seen_by(modules.entry(named), Asker::of(m.test_module));
                }
            }
        }
        if got.is_empty() {
            return;
        }
        let budget = Budget::unmetered("heki_effect::resolver::ProjectDecls::join_param_modules");
        for (key, names) in stores {
            let modules = modules_handed_to(&budget, key, (&got, handovers), None);
            let in_production = Some(Asker::Production);
            let seen_in_production =
                modules_handed_to(&budget, key, (&got, handovers), in_production);
            for module in modules {
                let by = match seen_in_production.contains(module) {
                    true => Asker::Production,
                    false => Asker::Tests,
                };
                for (name, t, stored_by) in names {
                    let test = both(*stored_by, by) == Asker::Tests;
                    let written = format!("{module}.{name}");
                    self.file_global_store((out, touched), &written, t, (None, test));
                }
            }
        }
    }

    /// Files under [`Elsewhere::hooked_classes`] the classes a name stored through a parameter
    /// (`names`, by the parameter) binds on: those a class decorator naming the function hands
    /// it as its first parameter, those calls hand the parameter, and those a parameter that
    /// gets them is handed on to, along any chain of handovers
    /// ([`StoresElsewhere::handed_params`], `handovers` by the parameter they hand to). The class
    /// takes the store as the code that sees the store and each handover does ([`seen_by`]):
    /// production code where every handover is production code's.
    fn join_hooked_classes(
        &self,
        out: &mut Elsewhere,
        (hook_params, handovers, through_params): JoinedStores<'_>,
        handed: HandedClasses,
        new_classes: &mut FxHashMap<String, Asker>,
    ) {
        let (values, annotated) = (&through_params.values, &through_params.annotated);
        if hook_params.is_empty() && values.is_empty() && annotated.is_empty() {
            return;
        }
        let mut got = handed;
        let handing: FxHashSet<&(String, u8)> = handovers.values().flat_map(|h| h.keys()).collect();
        // The functions storing a value through a parameter that a class decorator applies: it
        // leaves every parameter but the first its default.
        let storing: FxHashSet<&str> = (values.keys().chain(annotated.keys()))
            .map(|k| k.0.as_str())
            .collect();
        let mut decorating: FxHashSet<String> = FxHashSet::default();
        for m in self.modules.values() {
            let class_by = Asker::of(m.test_module);
            for (qualname, decl) in &m.classes {
                for d in &decl.decorators {
                    let key = (self.canonical(&d.head), 0);
                    if storing.contains(key.0.as_str()) {
                        decorating.insert(key.0.clone());
                    }
                    if hook_params.contains_key(&key)
                        || handing.contains(&key)
                        || values.contains_key(&key)
                    {
                        let class = self.canonical(&format!("{}.{qualname}", m.module_name));
                        seen_by(got.entry(key).or_default().entry(class), class_by);
                    }
                }
            }
        }
        // Each parameter's classes: its own and those of every parameter handed on to it, once
        // through any handovers, once through production code's alone.
        let budget = Budget::unmetered("heki_effect::resolver::ProjectDecls::join_hooked_classes");
        let (any, production) = (Closure::new(), Closure::new());
        for (key, names) in hook_params {
            let classes = handed_to(&any, &budget, key, (&got, handovers), None);
            let in_production = Some(Asker::Production);
            let seen_in_production =
                handed_to(&production, &budget, key, (&got, handovers), in_production);
            for class in classes.iter() {
                let by = match seen_in_production.contains(class) {
                    true => Asker::Production,
                    false => Asker::Tests,
                };
                for (name, stored_by) in names {
                    let seen = both(*stored_by, by);
                    let on_class = out.hooked_classes.entry(class.clone()).or_default();
                    seen_by(on_class.entry(name.clone()), seen);
                    // The rules reading the store's classes name project classes.
                    if self.is_project_class(class) {
                        let on_param = out.hook_param_classes.entry(key.clone()).or_default();
                        seen_by(on_param.entry(class.clone()), seen);
                    }
                }
            }
        }
        // Whether the parameter may get a class heki does not see handed to it
        // ([`Self::param_open`]); a decorator hands the class to the first parameter alone.
        let uses_unseen = |key: &(String, u8), none: bool| {
            self.param_open(key, none, through_params, handovers)
                || (key.1 != 0 && decorating.contains(&key.0))
        };
        // A value stored through a parameter binds on the classes handed to it alone where every
        // project use of the function is a call handing the parameter a class by its name, or a
        // class decorator ([`uses_unseen`] says when it is not); a special method, or any name
        // through an annotated one, on none for a function the project does not use (R1 for code
        // outside the project). A special method stored through a parameter of a nested function
        // may bind on any class: heki does not note the calls of one.
        let stored = (values.iter().map(|v| (v, false))).chain(annotated.iter().map(|v| (v, true)));
        for ((key, names), annotated) in stored {
            let classes = handed_to(&any, &budget, key, (&got, handovers), None);
            let nested = (self.split_module(&key.0)).is_none_or(|(module, qualname)| {
                qualname.contains('.') || !module.functions.contains_key(qualname)
            });
            let mut open = [None, None];
            let on_library = classes.iter().any(|c| outside_project(self, c));
            let mut on_classes = Vec::new();
            for (tied, seen) in names {
                let name = tied.pattern();
                let special = is_special_name(name);
                let open = *open[usize::from(special)].get_or_insert_with(|| {
                    (special && nested)
                        || uses_unseen(
                            key,
                            !special && (on_library || !annotated && classes.is_empty()),
                        )
                });
                let unread = name.contains('*');
                if open && !unread {
                    (out.untyped_values.entry(name.to_owned()).or_default()).join(*seen);
                } else if unread || name == "__new__" {
                    on_classes.push((tied, seen.any.unwrap_or(Asker::Tests)));
                }
            }
            if !on_classes.is_empty() {
                let in_production = Some(Asker::Production);
                let seen_in_production =
                    handed_to(&production, &budget, key, (&got, handovers), in_production);
                // What depends on the class alone is asked once for all the names.
                for class in classes.iter() {
                    let class_by = match seen_in_production.contains(class) {
                        true => Asker::Production,
                        false => Asker::Tests,
                    };
                    let project = self.is_project_class(class);
                    let mut built = Vec::new();
                    for (tied, by) in &on_classes {
                        let (name, by) = (tied.pattern(), both(*by, class_by));
                        if project && name == "*" {
                            let seen = out.unnamed_on_classes.entry(class.clone());
                            seen.or_default()
                                .store(**tied != TiedName::ItsFunctions, by);
                        } else if name.contains('*') {
                            built.push((name, by));
                        } else if project {
                            seen_by(new_classes.entry(class.clone()), by);
                        } else {
                            seen_by(out.new_on_library.entry(class.clone()), by);
                        }
                    }
                    if !built.is_empty() {
                        out.store_built_on_class(class, &built);
                    }
                }
            }
            if !annotated && open[0] == Some(true) {
                for (name, by) in through_params.names.get(key).into_iter().flatten() {
                    seen_by(out.untyped_callables.entry(name.clone()), *by);
                }
            }
        }
    }

    /// Whether the parameter `key` may get an object other than those the calls naming its
    /// function hand it: none hands it one heki names, or one hands it a library class, whose
    /// stores the project classes deriving from it take (`none`), a call hands it another value or
    /// a parameter of its caller, code reads the function otherwise than as a callee, or its
    /// calls are not noted, as the function stores on it otherwise than its own statements do.
    fn param_open(
        &self,
        key: &(String, u8),
        none: bool,
        params: &ParamStores,
        handovers: &Handovers,
    ) -> bool {
        let calls_noted = (self.split_module(&key.0))
            .and_then(|(module, qualname)| module.functions.get(qualname))
            .is_some_and(|d| d.stores_on_params & (1u64 << key.1) != 0);
        // The function, or a module holding it, read otherwise than as a callee.
        let mut holders = std::iter::successors(Some(key.0.as_str()), |p| {
            p.rsplit_once('.').map(|(head, _)| head)
        });
        none || !calls_noted
            || params.unknown.contains(key)
            || holders.any(|p| params.escaped.contains(p))
            || handovers.contains_key(key)
    }

    /// The classes a hook stored through the parameter `site` names binds on
    /// ([`HookSite::through_param`]), or the classes of its receiver, in name order, each with
    /// the code that sees the hook bound on it: for a store in a module whose code `by` names,
    /// the code that sees both the store and the handover of the class ([`seen_by`]).
    pub fn hook_site_classes(&self, site: &HookSite, by: Asker) -> Vec<(String, Asker)> {
        let mut classes: Vec<(String, Asker)> = match &site.through_param {
            Some((fqn, k)) => (self.elsewhere.hook_param_classes)
                .get(&(self.canonical(fqn), *k))
                .map_or_else(Vec::new, |c| {
                    c.iter().map(|(c, by)| (c.clone(), *by)).collect()
                }),
            None => site.classes.iter().map(|c| (c.clone(), by)).collect(),
        };
        classes.sort_by(|a, b| a.0.cmp(&b.0));
        classes
    }

    /// Whether code the code `asker` names sees may give an instance of the canonical class
    /// `class`, a project class or a library class, a state the catalog rows of its library
    /// class do not describe ([`Elsewhere::state_set_on`]).
    pub(super) fn state_set_on(&self, class: &str, asker: Asker) -> bool {
        self.read(|k| k.note(KeyKind::GrownGlobal, &state_set_key(class)));
        (self.elsewhere.state_set_on.get(class)).is_some_and(|by| sees(*by, asker))
    }

    /// Whether `name` is stored on the canonical project class `class` after its body, a special
    /// method through its class object, or either through a parameter it is handed to (a class
    /// decorator) or another receiver that does not name the class (`Classifier::names_class`),
    /// as the code `asker` names sees it ([`Elsewhere::hooked_classes`]).
    fn hooked_class(&self, class: &str, name: &str, asker: Asker) -> bool {
        self.read(|k| k.note(KeyKind::GrownGlobal, &hooked_class_key(class)));
        let hooked = &self.elsewhere.hooked_classes;
        // One heki cannot read at all is taken to be no special method (R1).
        let fits =
            |stored: &String| (stored != "*" || !is_special_name(name)) && fits_built(stored, name);
        let built = || hooked.get(&format!("{class}*")).into_iter().flatten();
        hooked.get(class).is_some_and(|names| {
            names.get(name).is_some_and(|by| sees(*by, asker))
                || built().any(|(n, by)| fits(n) && sees(*by, asker))
        })
    }

    /// Whether code the code `asker` names sees may store the special method `name` through a
    /// receiver that may be any class ([`Elsewhere::untyped_values`]).
    fn bound_on_any_class(&self, name: &str, asker: Asker) -> bool {
        self.read(|k| k.note(KeyKind::GrownGlobal, &untyped_value_key(name)));
        (self.elsewhere.untyped_values.get(name)).is_some_and(|s| seen(s.any, asker))
    }

    /// Whether code the code `asker` names sees may bind `name` on the library class `class`, as
    /// the catalog names it, or on an instance of it, which any value of the class may be: a store
    /// naming the class, or through a parameter it is handed to or a global holding an instance
    /// of it ([`Elsewhere::hooked_classes`]), and a special method also through a receiver that
    /// may be any class.
    pub(super) fn bound_on_library_class(&self, class: &str, name: &str, asker: Asker) -> bool {
        self.hooked_class(class, name, asker)
            || (is_special_name(name) && self.bound_on_any_class(name, asker))
    }

    /// Whether the value `with` binds for an instance of `class` may come of another method than
    /// the `name` (`__enter__`) its class binds: code replaces it on a class along the MRO.
    pub(crate) fn enter_replaced(&self, class: &str, name: &str, asker: Asker) -> bool {
        let mro = self.mro(class);
        let mut library = mro.iter().filter(|c| !self.is_project_class(c));
        self.lookup_rebound(&mro, name, asker)
            || library.any(|c| self.bound_on_library_class(c, name, asker))
    }

    /// The fallbacks of the module `m` and the names whose fallbacks hold, where another module
    /// stores into it.
    fn fallbacks_of<'m>(
        &self,
        m: &'m ModuleDecls,
    ) -> Option<(&'m StoreFallbacks, &FxHashSet<StoreTarget>)> {
        self.read(|k| k.note(KeyKind::GrownGlobal, &m.module_name));
        let held = self.elsewhere.held.get(&m.module_name)?;
        Some((m.store_fallbacks.as_deref()?, held))
    }

    /// The type of the module global `name` of `m` ([`ModuleDecls::global_types`]), joined with
    /// what other project modules store into it ([`Self::elsewhere`]), for a read in the code
    /// `asker` names: the code of test modules also sees what test modules store
    /// ([`Elsewhere::globals_in_tests`]), joined the same way. A change in place of the object
    /// (any method call on it) leaves the name bound to it.
    ///
    /// The items of a container the project hands on are open ([`Self::handed_on`]).
    pub(super) fn global_type(&self, m: &ModuleDecls, name: &str, asker: Asker) -> Option<Ty> {
        let t = self.global_type_joined(m, name, asker)?;
        let declared = m.declared_items.get(name);
        Some(t.read_from_place(declared, |part| self.handed_on(m, name, part, asker)))
    }

    /// Whether code heki does not follow may have changed the container the global `name` of `m`
    /// holds, for a read in the code `asker` names: the module itself
    /// ([`ModuleDecls::handed_on`]) or another one ([`Self::handed_on_elsewhere`]) hands it on,
    /// under any name of the object ([`ModuleDecls::copied_tables`]). A mapping proxy has no
    /// method that changes the dict it shows: only the names of the dict count for it.
    /// With [`heki_ir::INNER`] as `part`, a container inside it.
    fn handed_on(&self, m: &ModuleDecls, name: &str, part: &str, asker: Asker) -> bool {
        let by_name = |name: &str| {
            let fqn = || self.canonical(&member_fqn(&m.module_name, name)) + part;
            m.handed_on.contains(&format!("{name}{part}"))
                || self.handed_on_elsewhere(&fqn(), asker)
        };
        let own = (m.global_types.get(name)).is_none_or(|t| t.holds_container());
        (own && by_name(name)) || m.copied_tables.aliases(name).any(by_name)
    }

    /// Whether what `target` of `m` is bound to was read out of a global another module hands on
    /// ([`Elsewhere::opened`]).
    fn reads_handed_on(&self, m: &ModuleDecls, target: impl FnOnce() -> StoreTarget) -> bool {
        self.read(|k| k.note(KeyKind::GrownGlobal, &m.module_name));
        (self.elsewhere.opened.get(&m.module_name)).is_some_and(|names| names.contains(&target()))
    }

    /// [`Self::global_type`] with the items its stores and the changes heki reads give.
    fn global_type_joined(&self, m: &ModuleDecls, name: &str, asker: Asker) -> Option<Ty> {
        let fqn = self.canonical(&member_fqn(&m.module_name, name));
        self.read(|k| k.note(KeyKind::GrownGlobal, &fqn));
        let fallback = self.fallbacks_of(m).and_then(|(fallbacks, held)| {
            let fallback = fallbacks.globals.get(name)?;
            held.contains(&StoreTarget::Global(name.to_owned()))
                .then_some(fallback)
        });
        let own = match fallback {
            Some(fallback) => fallback.as_ref(),
            None => m.global_types.get(name),
        }?;
        let opened = (self.reads_handed_on(m, || StoreTarget::Global(name.to_owned())))
            .then(|| own.clone().opened_as(Some(Opening::Candidate)));
        let own = opened.as_ref().unwrap_or(own);
        let in_tests = asker == Asker::Tests;
        // A test's patch binds an object of no type heki knows (`monkeypatch.setattr(lib,
        // "client", fake)`), and so does a store under a name heki cannot read.
        if self.elsewhere.unnamed.contains_key(&m.module_name)
            || (in_tests
                && (self.elsewhere.unnamed_in_tests.contains(&m.module_name)
                    || self.rebound_by_tests(&fqn, asker)))
        {
            return None;
        }
        let of_name = match (
            self.elsewhere.globals.get(&fqn),
            (self.elsewhere.globals_in_tests.get(&fqn)).filter(|_| in_tests),
        ) {
            (None, None) => None,
            (Some(stored), None) | (None, Some(stored)) => Some(Cow::Borrowed(stored)),
            (Some(production), Some(tests)) => {
                let mut stored = production.clone();
                stored.join(tests);
                Some(Cow::Owned(stored))
            }
        };
        let stored = match (of_name, self.changed_through_others(m, name, asker)) {
            (None, None) => return Some(own.clone()),
            (Some(stored), None) => stored,
            (None, Some(through)) => Cow::Owned(through),
            (Some(stored), Some(through)) => {
                let mut stored = stored.into_owned();
                stored.join(&through);
                Cow::Owned(stored)
            }
        };
        match m.declared_items.get(name) {
            // Another module's change in place leaves an annotated global its declaration.
            Some(declared) if stored.changed.is_some() => StoredElsewhere {
                changed: None,
                ..stored.into_owned()
            }
            .joined_with(declared),
            _ => stored.joined_with(own),
        }
    }

    /// What other modules change in place of the object the global `name` of `m` holds through
    /// another name of it (`reg._d["run"] = fast` after `HANDLERS = _d = {...}`,
    /// [`ModuleDecls::copied_tables`]). A store that binds the other name again leaves `name`
    /// bound to its object, so only the changes in place count.
    fn changed_through_others(
        &self,
        m: &ModuleDecls,
        name: &str,
        asker: Asker,
    ) -> Option<StoredElsewhere> {
        let mut through: Option<StoredElsewhere> = None;
        for other in m.copied_tables.aliases(name) {
            let fqn = self.canonical(&member_fqn(&m.module_name, other));
            for stored in self.changed_in_place(&fqn, asker) {
                let only = StoredElsewhere {
                    changed: stored.changed.clone(),
                    in_place: stored.in_place,
                    ..StoredElsewhere::default()
                };
                through.get_or_insert_with(Default::default).join(&only);
            }
        }
        through
    }

    /// The stores of other modules, seen by the code `asker` names, that change the object the
    /// global `fqn` (canonical) holds in place.
    fn changed_in_place(&self, fqn: &str, asker: Asker) -> impl Iterator<Item = &StoredElsewhere> {
        self.read(|k| k.note(KeyKind::GrownGlobal, fqn));
        let tests = (self.elsewhere.globals_in_tests.get(fqn)).filter(|_| asker == Asker::Tests);
        (self.elsewhere.globals.get(fqn).into_iter().chain(tests))
            .filter(|stored| stored.changed.is_some() || stored.in_place)
    }

    /// The value of the entry `key` of the table the global `fqn` holds
    /// ([`ModuleDecls::tables`]), through re-exports (`Some(None)`: unknown), as one candidate
    /// when the project hands it on ([`Self::handed_on`], [`Ty::item_handed_on`]). `None` when
    /// another module stores into the name, changes its object in place, or rebinds it, and when
    /// it hands the table on and the type of the items is known: the entry may be any of them
    /// (`routes["test"] = routes["live"]`).
    pub(crate) fn table_entry(&self, fqn: &str, key: &str, asker: Asker) -> Option<Option<Ty>> {
        let fqn = self.canonical_value(fqn)?;
        let (m, name) = self.split_module(&fqn)?;
        let (_, value) = m.tables.get(name)?.iter().find(|(k, _)| &**k == key)?;
        let items = || self.global_type(m, name, asker)?.held_item().cloned();
        if self.table_changed_elsewhere(m, &fqn, true, asker)
            && (self.table_changed_elsewhere(m, &fqn, false, asker) || items().is_some())
        {
            return None;
        }
        let copied = |place: String| self.handed_on_elsewhere(&place, asker);
        let handed_on = |part: &str| {
            let mut others = m.copied_tables.others(name);
            self.handed_on(m, name, part, asker)
                || others.any(|other| copied(member_fqn(&m.module_name, other) + part))
        };
        let declared = m.declared_items.get(name);
        let mut value = value.clone();
        let item = declared.and_then(Ty::held_item);
        value = value.map(|t| t.read_inside(item, &handed_on));
        if handed_on("") {
            value = value.map(|t| t.item_handed_on(item));
        }
        Some(value)
    }

    /// The entries of the table the global `fqn` holds ([`ModuleDecls::tables`]), through
    /// re-exports, or its keys, each with an unknown value, for a table heki
    /// keeps only the keys of ([`ModuleDecls::key_tables`]): what a reader of the key set alone
    /// reads (`name in _LAZY` in a module's `__getattr__`). `None` when another module changes it
    /// ([`Self::table_changed_elsewhere`]).
    pub(crate) fn table_or_keys(
        &self,
        fqn: &str,
        asker: Asker,
    ) -> Option<&[(Box<str>, Option<Ty>)]> {
        let fqn = self.canonical_value(fqn)?;
        let (m, name) = self.split_module(&fqn)?;
        let entries = m.table_or_keys(name)?;
        (!self.table_changed_elsewhere(m, &fqn, true, asker)).then_some(&**entries)
    }

    /// Whether another project module may change what the global `fqn` (canonical) of `m`
    /// holds: it stores into the name or changes its object in place
    /// ([`Self::global_stored_elsewhere`]), deletes it, or binds it again
    /// ([`Self::rebound_elsewhere`]), or changes the object in place through another name of it,
    /// or of the display it copies, maybe before the copy ([`ModuleDecls::copied_tables`]). A
    /// display its own module fixes is then fixed no longer.
    /// With `handed_on`, code another module hands it to may too ([`Self::handed_on_elsewhere`]).
    pub(crate) fn table_changed_elsewhere(
        &self,
        m: &ModuleDecls,
        fqn: &str,
        handed_on: bool,
        asker: Asker,
    ) -> bool {
        let handed_on = |fqn: &str| handed_on && self.handed_on_elsewhere(fqn, asker);
        let through = |other: &str| {
            let fqn = member_fqn(&m.module_name, other);
            handed_on(&fqn) || self.changed_in_place(&fqn, asker).next().is_some()
        };
        let name = fqn.rsplit('.').next().unwrap_or(fqn);
        self.global_stored_elsewhere(m, fqn, asker)
            || self.rebound_elsewhere(fqn, asker)
            || handed_on(fqn)
            || m.copied_tables.others(name).any(through)
    }

    /// Whether another project module hands the object the global `fqn` (canonical) holds to
    /// code that may change it (`register(ROWS)` after `from pkg.facts import ROWS`,
    /// [`StoresElsewhere::handed_on`]). A test module's counts only for the code of test
    /// modules (`asker`).
    fn handed_on_elsewhere(&self, fqn: &str, asker: Asker) -> bool {
        self.read(|k| k.note(KeyKind::GrownGlobal, fqn));
        (self.elsewhere.handed_on.get(fqn)).is_some_and(|&by| sees(by, asker))
    }

    /// Whether another module stores into the attribute of a project package naming its
    /// submodule `fqn` (canonical, [`Elsewhere::package_attrs`]), for a read in the code `asker`
    /// names.
    pub(super) fn package_attr_stored(&self, fqn: &str, asker: Asker) -> bool {
        self.read(|k| k.note(KeyKind::GrownGlobal, fqn));
        (self.elsewhere.package_attrs.get(fqn)).is_some_and(|&by| sees(by, asker))
    }

    /// Whether a store through a parameter binds the import name or the submodule `name` of the
    /// project module `module` a call hands it ([`Elsewhere::param_stores`]), for a call in the
    /// code `asker` names. Every chase of a call asks it at each import it passes, so a project
    /// with no such store looks nothing up.
    pub(super) fn param_stored(&self, module: &str, name: &str, asker: Asker) -> bool {
        self.read(|k| k.note(KeyKind::GrownGlobal, &member_fqn(module, name)));
        let stores = &self.elsewhere.param_stores;
        stores.len() > 0
            && (stores.get(module))
                .and_then(|names| names.get(name))
                .is_some_and(|&by| sees(by, asker))
    }

    /// Whether the project stores anything through a parameter handed a module
    /// ([`Self::param_stored`]).
    pub(super) fn stored_through_params(&self) -> bool {
        self.elsewhere.param_stores.len() > 0
    }

    /// Whether another project module stores into the global `fqn` of `m`, by name in any
    /// spelling (`lib.f = g`, `setattr(lib, "f", g)`) or under a name heki cannot read
    /// (`setattr(lib, name, g)`), or changes the object it holds in place
    /// (`lib.HANDLERS[kind] = run`). A test module's store counts only for the code of test
    /// modules (`asker`).
    pub(super) fn global_stored_elsewhere(&self, m: &ModuleDecls, fqn: &str, asker: Asker) -> bool {
        self.read(|k| k.note(KeyKind::GrownGlobal, fqn));
        self.read(|k| k.note(KeyKind::GrownGlobal, &m.module_name));
        self.elsewhere.globals.contains_key(fqn)
            || self.elsewhere.unnamed.contains_key(&m.module_name)
            || self.stored_by_tests(m, fqn, asker)
    }

    /// Whether a test module stores into the global `fqn` of `m` by name, changes the object it
    /// holds in place, or stores into `m` under a name heki cannot read: stores only the code of
    /// test modules (`asker`) sees, which [`Self::global_type`] joins for it.
    pub(super) fn stored_by_tests(&self, m: &ModuleDecls, fqn: &str, asker: Asker) -> bool {
        self.read(|k| k.note(KeyKind::GrownGlobal, fqn));
        self.read(|k| k.note(KeyKind::GrownGlobal, &m.module_name));
        asker == Asker::Tests
            && (self.elsewhere.globals_in_tests.contains_key(fqn)
                || self.elsewhere.unnamed_in_tests.contains(&m.module_name))
    }

    /// [`Self::global_stored_elsewhere`] for a store binding the name to an object
    /// ([`StoredElsewhere::binds`]): a change in place of the object (`lib.Client.register(x)`)
    /// leaves the name bound to it. A test module's store under a name heki cannot read counts
    /// only for the code of test modules.
    pub(super) fn global_rebound_by_store(&self, m: &ModuleDecls, fqn: &str, asker: Asker) -> bool {
        self.read(|k| k.note(KeyKind::GrownGlobal, fqn));
        self.read(|k| k.note(KeyKind::GrownGlobal, &m.module_name));
        let bound = self.elsewhere.globals.get(fqn);
        bound.is_some_and(StoredElsewhere::binds)
            || self.elsewhere.unnamed.contains_key(&m.module_name)
            || (asker == Asker::Tests && self.elsewhere.unnamed_in_tests.contains(&m.module_name))
    }

    /// Whether the modules of the kind `by` names (test modules or the others) bind or delete
    /// the name `fqn` (canonical) of another module by a store heki types by its receiver
    /// (`ModuleDecls::stores_elsewhere`): by name, and also through what a call or a local name
    /// gives (`get_lib().f = g`), which [`Self::rebound_elsewhere`] reads with the stores of
    /// dotted names. A change in place of the object leaves the name bound to it.
    pub(super) fn rebound_by_store(&self, fqn: &str, by: Asker) -> bool {
        let stored = match by {
            Asker::Production => self.elsewhere.globals.get(fqn),
            Asker::Tests => self.elsewhere.globals_in_tests.get(fqn),
        };
        stored.is_some_and(|s| s.binds() || s.deleted)
    }

    /// The dotted prefixes of the names [`Self::rebound_by_store`] answers for.
    pub(super) fn rebound_by_store_owners(&self) -> impl Iterator<Item = &str> {
        (self.elsewhere.globals.iter())
            .chain(&self.elsewhere.globals_in_tests)
            .filter(|(_, s)| s.binds() || s.deleted)
            .flat_map(|(fqn, _)| fqn.match_indices('.').map(move |(dot, _)| &fqn[..dot]))
    }

    /// Whether another module stores into `attr` of the instances of the canonical class
    /// `class` through a receiver of the class, by name.
    pub(super) fn attr_stored_elsewhere(&self, class: &str, attr: &str) -> bool {
        self.attr_elsewhere(class, attr, Asker::Tests).is_some()
    }

    /// What other modules store into `attr` of the instances of the canonical class `class`
    /// through a receiver of the class, by name, as far as the code `asker` names sees a store
    /// of them: what test modules store too, for their own code.
    fn attr_elsewhere(
        &self,
        class: &str,
        attr: &str,
        asker: Asker,
    ) -> Option<Cow<'_, StoredElsewhere>> {
        self.read(|k| k.note(KeyKind::GrownGlobal, class));
        let production = (self.elsewhere.attrs.get(class)).and_then(|attrs| attrs.get(attr));
        let tests = (self.elsewhere.attrs_in_tests.get(class))
            .and_then(|attrs| attrs.get(attr))
            .filter(|_| asker == Asker::Tests);
        match (production, tests) {
            (Some(production), Some(tests)) => {
                let mut stored = production.clone();
                stored.join(tests);
                Some(Cow::Owned(stored))
            }
            (stored, tests) => stored.or(tests).map(Cow::Borrowed),
        }
    }

    /// Whether some module stores `attr`, by name or under a name heki cannot read, through a
    /// receiver of no class heki knows ([`StoresElsewhere::untyped_attrs`],
    /// [`StoresElsewhere::untyped_unnamed`]). Which instances such a receiver holds is not
    /// decided, so the second leaves every attribute of every class open.
    pub(super) fn attr_stored_untyped(&self, attr: &str) -> bool {
        self.read(|k| k.note(KeyKind::GrownGlobal, UNTYPED_UNNAMED_KEY));
        self.attr_stored_untyped_by_name(attr) || self.elsewhere.untyped_unnamed.is_some()
    }

    /// Whether a module whose stores the code `asker` names sees stores a named object (a
    /// function, a class) under `attr` through a receiver of no class
    /// ([`StoresElsewhere::untyped_callables`]): any class or instance may then hold it. Through
    /// a parameter of a function, only where the project's class decorators and calls handing it
    /// a class by name are not all its uses ([`StoresElsewhere::param_callables`]): otherwise
    /// the store binds on the classes handed to it ([`Self::hooked_class`]).
    pub(super) fn callable_stored_untyped(&self, attr: &str, asker: Asker) -> bool {
        self.read(|k| k.note(KeyKind::GrownGlobal, &untyped_callable_key(attr)));
        (self.elsewhere.untyped_callables.get(attr)).is_some_and(|by| sees(*by, asker))
    }

    /// Whether a module whose stores the code `asker` names sees stores a value that may be a
    /// callable under `attr` through a receiver of no project class (a parameter without an
    /// annotation, `Any`, a protocol, an instance of a library class), as
    /// [`Self::callable_stored_untyped`] says of a named object
    /// ([`Elsewhere::untyped_values`]): any value but one certainly no callable.
    /// Any instance may then hold it, so a call of the name may run it instead of what the
    /// class binds: the call's targets are not all it may run
    /// ([`crate::TypeCtx::stored_callable_on`]), while what it returns stays what the class's
    /// method returns.
    /// Through an instance of library classes, only where such an object may be one of the
    /// classes `objects` gives ([`StoresElsewhere::untyped_on`]).
    pub(crate) fn callable_stored_on(
        &self,
        attr: &str,
        objects: impl FnOnce() -> Vec<String>,
        asker: Asker,
    ) -> bool {
        self.values_stored_on(attr, objects, |s| seen(s.callable, asker))
    }

    /// Whether a module whose stores the code `asker` names sees stores any value under `attr`
    /// through such a receiver, a dict or an instance without `__call__` too: code that reads
    /// the name on an object, as a library method reads the state it keeps
    /// ([`Self::replaces_delegate`]), may find that value.
    pub(super) fn value_stored_on(
        &self,
        attr: &str,
        objects: impl FnOnce() -> Vec<String>,
        asker: Asker,
    ) -> bool {
        self.values_stored_on(attr, objects, |s| seen(s.any, asker))
    }

    /// Whether `stored` holds of the values stored under `attr` through a receiver of no project
    /// class that may be an object of one of the classes `objects` gives. Python looks a special
    /// method up on the class, so one stored on an instance is found by no call.
    fn values_stored_on(
        &self,
        attr: &str,
        objects: impl FnOnce() -> Vec<String>,
        stored: impl Fn(&ValuesSeen) -> bool,
    ) -> bool {
        self.read(|k| k.note(KeyKind::GrownGlobal, &untyped_value_key(attr)));
        self.read(|k| k.note(KeyKind::GrownGlobal, &untyped_key(attr)));
        (self.elsewhere.untyped_values.get(attr))
            .is_some_and(|seen| !is_special_name(attr) && stored(seen))
            || (self.elsewhere.untyped_on.get(attr)).is_some_and(|classes| {
                if is_special_name(attr) {
                    return false;
                }
                let mut classes = classes.iter().filter(|(_, s)| stored(s)).peekable();
                classes.peek().is_some() && {
                    let objects = objects();
                    classes.any(|(c, _)| self.library_object_may_be(c, &objects))
                }
            })
    }

    /// Whether some module stores `attr` by name through a receiver of no project class
    /// ([`StoresElsewhere::untyped_attrs`], [`StoresElsewhere::untyped_on`]):
    /// [`Self::attr_stored_untyped`] without the stores under a name heki cannot read.
    pub(super) fn attr_stored_untyped_by_name(&self, attr: &str) -> bool {
        self.read(|k| k.note(KeyKind::GrownGlobal, &untyped_key(attr)));
        self.elsewhere.untyped_attrs.contains_key(attr)
            || self.elsewhere.untyped_on.contains_key(attr)
    }

    /// Whether some module stores `attr` by name through a receiver that may hold an instance of
    /// a class of `family` (project classes): one of no class heki knows
    /// ([`StoresElsewhere::untyped_attrs`]), or one of classes outside the project an object of
    /// which may be such an instance ([`StoresElsewhere::untyped_on`],
    /// [`Self::library_object_may_be`]). As for a receiver of a project class, a store through
    /// an object whose class or namespace code replaced with another's (`ns.__class__ = Store`,
    /// `ns.__dict__ = store.__dict__`) binds on an object of the class heki types.
    pub(super) fn attr_stored_untyped_on(&self, family: &[String], attr: &str) -> bool {
        self.read(|k| k.note(KeyKind::GrownGlobal, &untyped_key(attr)));
        let may_be = |classes: &FxHashMap<String, ValuesSeen>| {
            (classes.keys()).any(|c| self.library_object_may_be(c, family))
        };
        self.elsewhere.untyped_attrs.contains_key(attr)
            || self.elsewhere.untyped_on.get(attr).is_some_and(may_be)
    }

    /// Whether a module whose stores the code `asker` names sees stores `attr` through a receiver of
    /// no class heki knows that is no class object, by name
    /// ([`StoresElsewhere::untyped_on_instances`]) or under a name heki cannot read
    /// ([`StoresElsewhere::untyped_unnamed`]): any instance may then hold it.
    fn stored_on_any_instance(&self, attr: &str, asker: Asker) -> bool {
        self.read(|k| k.note(KeyKind::GrownGlobal, &untyped_key(attr)));
        self.read(|k| k.note(KeyKind::GrownGlobal, UNTYPED_UNNAMED_KEY));
        let named = self.elsewhere.untyped_on_instances.get(attr).copied();
        [named, self.elsewhere.untyped_unnamed]
            .into_iter()
            .flatten()
            .any(|by| sees(by, asker))
    }

    /// Whether some module stores the name `name` through a value that may be any module
    /// (`m.stdout = x`, `setattr(m, "modules", x)` with `m` a `types.ModuleType`), which may
    /// rebind that variable of a module outside the project
    /// ([`StoresElsewhere::any_module_globals`]).
    pub(super) fn global_stored_any_module(&self, name: &str) -> bool {
        self.read(|k| k.note(KeyKind::GrownGlobal, &any_module_key(name)));
        self.elsewhere.any_module_globals.contains_key(name)
    }

    /// Whether another module stores into `attr` of the instances of the canonical class `class`
    /// through a receiver of the class, by name, past the `__setattr__` of the instance's class
    /// ([`StoredElsewhere::past_guard`]).
    pub(super) fn attr_stored_elsewhere_past_guard(&self, class: &str, attr: &str) -> bool {
        (self.attr_elsewhere(class, attr, Asker::Tests)).is_some_and(|s| s.past_guard)
    }

    /// Whether some module stores `attr`, by name or under a name heki cannot read, through a
    /// receiver of no class heki knows and past the `__setattr__` of the instance's class
    /// (`object.__setattr__(obj, "run", f)`, `vars(obj)["run"] = f`;
    /// [`StoresElsewhere::untyped_past_guard`]): the one such store a field of a frozen dataclass
    /// does not reject.
    pub(super) fn attr_stored_past_guard(&self, attr: &str) -> bool {
        self.read(|k| k.note(KeyKind::GrownGlobal, &past_guard_key(attr)));
        self.read(|k| k.note(KeyKind::GrownGlobal, PAST_GUARD_UNNAMED_KEY));
        self.elsewhere.untyped_past_guard.contains(attr)
            || self.elsewhere.untyped_unnamed_past_guard
    }

    /// Whether some module deletes `attr` through a receiver of no class heki knows
    /// ([`StoresElsewhere::untyped_deleted`]): a read of it on an instance of any class may
    /// then find the class-level binding ([`ProjectDecls::class_binding`]).
    pub(crate) fn attr_deleted_untyped(&self, attr: &str) -> bool {
        self.read(|k| k.note(KeyKind::GrownGlobal, &untyped_deleted_key(attr)));
        self.elsewhere.untyped_deleted.contains(attr)
    }

    /// Whether some module deletes `attr` by name through a receiver of the canonical project
    /// class `class` ([`StoresElsewhere::deleted_attrs`]), whatever the class binds.
    pub(super) fn attr_deleted(&self, class: &str, attr: &str) -> bool {
        self.read(|k| k.note(KeyKind::GrownGlobal, &deleted_attrs_key(class)));
        (self.elsewhere.deleted_attrs.get(class)).is_some_and(|attrs| attrs.contains(attr))
    }

    /// Whether some module whose store the code `asker` names sees ([`seen_by`]) may store `name`
    /// through a receiver that may be a class object ([`StoresElsewhere::on_classes`]): under
    /// `name` itself, or under a name built at run time that starts and ends as `name` does, with
    /// room for both ends. A store under a name of unknown value binds none of the names asked
    /// about here (`Classifier::on_class`).
    pub(super) fn bound_on_classes(&self, name: &str, asker: Asker) -> bool {
        self.read(|k| k.note(KeyKind::GrownGlobal, &on_classes_key(name)));
        self.read(|k| k.note(KeyKind::GrownGlobal, ON_CLASSES_BUILT_KEY));
        let built = |((head, tail), by): (&(String, String), &Asker)| {
            name.len() >= head.len() + tail.len()
                && name.starts_with(head.as_str())
                && name.ends_with(tail.as_str())
                && sees(*by, asker)
        };
        (self.elsewhere.on_classes.get(name)).is_some_and(|by| sees(*by, asker))
            || self.elsewhere.on_classes_built.iter().any(built)
    }

    /// Whether a store binding `__new__` after a class body ([`StoresElsewhere::tied_stores`]),
    /// which Python looks up along the MRO of the class it calls, may bind it on a class along
    /// the MRO `mro`, for a construction in the code `asker` names: a store through the class
    /// object of a project class along it (or a parameter the project hands one,
    /// [`StoreTie::Classes`], [`StoreTie::Param`]); a store through a name outside the project
    /// (`zeroconf.Zeroconf.__new__ = f`), when a class outside the project along it may be the
    /// class the name holds or derive from it: any class but a builtin one for a name of the
    /// standard library, any but a standard library one for another name (the standard library
    /// derives from no other package; every builtin class, and a store through one, rejects the
    /// store); a store through a receiver that may be any class, along any MRO but one of
    /// builtin classes alone. A base heki knows nothing of ([`super::is_unknown_base`]) may be
    /// any class.
    pub(super) fn new_stored_along(&self, mro: &[String], asker: Asker) -> bool {
        let e = &self.elsewhere;
        let seen = |by: &Asker| sees(*by, asker);
        let builtin = |c: &str| c.starts_with("builtins.");
        if self.bound_on_any_class("__new__", asker) {
            return !mro.iter().all(|c| builtin(c));
        }
        let outside = |c: &String| !builtin(c) && !self.is_project_class(c);
        let mut names = (e.new_on_library.iter()).filter(|(name, by)| seen(by) && !builtin(name));
        mro.iter()
            .any(|c| e.new_on_classes.get(c).is_some_and(seen))
            || (mro.iter().any(|c| super::is_unknown_base(c))
                && e.new_on_classes.values().any(seen))
            || names.any(|(name, _)| {
                let stdlib = heki_env::is_stdlib_module(name);
                (mro.iter()).any(|c| outside(c) && (stdlib || !heki_env::is_stdlib_module(c)))
            })
    }

    /// Whether code heki reads may bind `name` on the project class `class` (canonical) or on an
    /// instance of it through `self` in one of its methods once its body has run
    /// (`ClassDecl::rebound_attrs`), or on its class object ([`Self::class_object_bound`]), for
    /// a read in the code `asker` names.
    pub(super) fn bound_on_class(&self, class: &str, name: &str, asker: Asker) -> bool {
        self.bound_on_declared((class, self.class(class)), name, asker)
    }

    /// [`Self::bound_on_class`] of a class with its declaration ([`Self::class`]): a lookup asks
    /// several names of each class along an MRO, and finds the declaration once.
    pub(super) fn bound_on_declared(
        &self,
        (class, decl): (&str, Option<&ClassDecl>),
        name: &str,
        asker: Asker,
    ) -> bool {
        self.read(|k| k.note(KeyKind::ClassFact, class));
        decl.is_some_and(|d| {
            d.rebound_attrs.contains_key(name) || d.class_stores.contains_key(name)
        }) || self.bound_outside_module((class, decl), name, asker)
    }

    /// Whether code heki reads may bind `name` on the class object of the project class `class`
    /// (canonical) once its body has run, for a read in the code `asker` names: its module
    /// stores the name on it outside the body (`ClassDecl::class_stores`), another module stores
    /// it by name or patches it ([`Self::rebound_elsewhere`]), a class decorator of it or a call
    /// it is handed to stores the name on the parameter it gets ([`Self::hooked_class`]), a
    /// class decorator hands it to project code heki does not follow
    /// ([`Self::decorated_unfollowed`]) and a store through a receiver that may be a class object
    /// binds the special method ([`Self::bound_on_classes`], which R1 reads for special methods
    /// only: code stores ordinary names through such receivers on instances everywhere), or a
    /// module stores into it under a name heki cannot read
    /// ([`StoresElsewhere::unnamed_on_classes`]), which binds no special method
    /// ([`is_special_name`], R1). A store on a subclass is asked of that subclass.
    pub(crate) fn class_object_bound(&self, class: &str, name: &str, asker: Asker) -> bool {
        self.read(|k| k.note(KeyKind::ClassFact, class));
        let decl = self.class(class);
        decl.is_some_and(|d| d.class_stores.contains_key(name))
            || self.bound_outside_module((class, decl), name, asker)
    }

    /// [`Self::class_object_bound`] but for the stores of the class's own module.
    fn bound_outside_module(
        &self,
        of: (&str, Option<&ClassDecl>),
        name: &str,
        asker: Asker,
    ) -> bool {
        self.new_outside_module(of, name, asker)
            || (!is_special_name(name) && self.unnamed_on_class(of.0, asker))
    }

    /// [`Self::bound_outside_module`] but for the stores under the names of functions the class
    /// has already ([`TiedName::ItsFunctions`]): each binds a name that holds a function without
    /// it.
    fn new_outside_module(
        &self,
        (class, decl): (&str, Option<&ClassDecl>),
        name: &str,
        asker: Asker,
    ) -> bool {
        let elsewhere = self.rebound_owner(class)
            && self.rebound_elsewhere_canonical(&member_fqn(class, name), asker);
        let unfollowed = is_special_name(name)
            && decl.is_some_and(|d| self.decorated_unfollowed(d))
            && self.bound_on_classes(name, asker);
        elsewhere
            || self.hooked_class(class, name, asker)
            || unfollowed
            || (!is_special_name(name) && seen(self.unnamed_on(class).new, asker))
    }

    /// Whether the attribute `attr` of the project class `class` or of an instance of it may hold
    /// a function object ([`FUNCTION_CLASSES`]): unless a project class along the MRO declares its
    /// type and no member of that is `Any`, `object`, a function's class, or one whose instances
    /// need not derive from it (`Callable`, a protocol, an ABC), or is one candidate of what the
    /// annotation names ([`Ty::is_open`]), and also where a class along the MRO binds the name to
    /// code or code stores it on a class object. A declaration of a class outside `family`, the
    /// classes of one contract target, says nothing past a base that is one candidate
    /// ([`Self::passes_candidate_base`]); a class of the family is asked about as one of it.
    pub fn may_hold_function(
        &self,
        (class, family): (&str, &FxHashSet<String>),
        attr: &str,
        kb: &EffectiveEcosystemKb,
    ) -> bool {
        let bound = |c: &String| {
            let decl = self.class(c);
            decl.is_some_and(|d| d.class_stores.contains_key(attr) || d.code_attrs.contains(attr))
                || self.new_outside_module((c, decl), attr, Asker::Tests)
        };
        let function = |o: &crate::types::Obj| {
            FUNCTION_CLASSES.contains(&o.class.as_str())
                || super::of_any_class(&o.class)
                || match self.is_project_class(&o.class) {
                    true => self.instance_test_open(&o.class, kb),
                    false => super::outside_open(kb.stubs(), &o.class),
                }
        };
        let mro = self.mro(class);
        let declared = |(at, c): (usize, &String)| {
            Some((
                !family.contains(c),
                &mro[..at],
                self.class(c)?.attr_types.get(attr)?,
            ))
        };
        self.bound_on_classes(attr, Asker::Tests)
            || mro.iter().any(bound)
            || (mro.iter().enumerate().find_map(declared)).is_none_or(|(above, before, ty)| {
                let of = ty.members();
                (ty.is_open() || of.is_empty() || of.iter().any(function))
                    || (above && self.passes_candidate_base(before, Asker::Tests))
            })
    }

    /// The store of `name` on the class object of the project class `class` (canonical) its
    /// module body makes on every path past the `class` statement ([`ClassStore::every_path`]),
    /// when it is the only code heki reads binding the name there for a read in the code `asker`
    /// names ([`Self::class_object_bound`]) and no class along the MRO has a metaclass heki does
    /// not know, whose `__setattr__` may run on the store instead.
    pub(crate) fn sole_class_store(
        &self,
        class: &str,
        name: &str,
        asker: Asker,
    ) -> Option<&ClassStore> {
        (self.class_store(class, name, asker)).filter(|store| store.every_path)
    }

    /// What the module of the project class `class` (canonical) stores under `name` on its class
    /// object, when no other code binds the name there and nothing hooks the store, as
    /// [`Self::sole_class_store`] asks.
    pub(super) fn class_store(&self, class: &str, name: &str, asker: Asker) -> Option<&ClassStore> {
        self.read(|k| k.note(KeyKind::ClassFact, class));
        let decl = self.class(class);
        let store = decl?.class_stores.get(name)?;
        let sole = !self.has_custom_metaclass(class)
            && !self.bound_outside_module((class, decl), name, asker);
        sole.then_some(store)
    }

    /// Whether a decorator of the class `decl` hands it to project code whose stores heki does
    /// not tie to the class ([`Self::hooked_class`] follows a module-level function the
    /// decorator names): a call (`@offline(200)`, whose result gets the class), a method
    /// (`@Hooks.local`, `@registry.register`), any other project object, and a decorator heki
    /// resolves to nothing. A decorator outside the project binds on the class only what the
    /// stores heki reads bind (R1).
    pub(super) fn decorated_unfollowed(&self, decl: &ClassDecl) -> bool {
        let unfollowed = |d: &ClassDecorator| match self.split_module(&self.canonical(&d.head)) {
            Some((m, qualname)) => {
                d.called || qualname.contains('.') || !m.functions.contains_key(qualname)
            }
            None => d.head.is_empty(),
        };
        decl.unresolved_decorator || decl.decorators.iter().any(unfollowed)
    }

    /// The project class, canonical, a store through an instance of the class `class` stores
    /// into: a project class that is no protocol, whose implementations need not be its
    /// subclasses.
    fn instance_store_class(&self, class: &str) -> Option<String> {
        let stores_into = self.is_project_class(class) && self.protocol(class).is_none();
        stores_into.then(|| self.canonical(class))
    }

    /// What the global `fqn` of a project module holds ([`Self::global_type`]), or the attribute
    /// read off it (`shared.api.session`), for a store the code `by` names makes: a test module's
    /// lands on what test code sees there, or on what production code sees once a test's patch
    /// leaves that untyped.
    fn held_by_global(&self, fqn: &str, by: Asker) -> Stored {
        let fqn = self.canonical(fqn);
        let Some((owner, path)) = self.split_module(&fqn) else {
            return Stored::Open;
        };
        let (name, attrs) = path.split_once('.').unwrap_or((path, ""));
        let global = (self.global_type(owner, name, by))
            .or_else(|| self.global_type(owner, name, Asker::Production))
            .map_or_else(|| self.late_global(owner, name, by), Stored::Of);
        (attrs.split('.').filter(|a| !a.is_empty())).fold(global, |held, attr| {
            let Stored::Of(t) = held else { return held };
            let stored = |by| {
                let family = self.instance_family_for(&t.obj()?.class, by);
                self.join_family(&family, attr, by)
            };
            (stored(by).or_else(|| stored(Asker::Production))).map_or(Stored::Open, Stored::Of)
        })
    }

    /// What the global `name` of `owner` holds where [`Self::global_type`] tells no type, for the
    /// code `by` names: the join of what the module and the others store in it
    /// ([`SparseDecls::late_globals`], [`Self::elsewhere`]), [`Stored::Nothing`] where no code
    /// stores any object.
    fn late_global(&self, owner: &ModuleDecls, name: &str, by: Asker) -> Stored {
        let fqn = member_fqn(&owner.module_name, name);
        let held = (self.fallbacks_of(owner))
            .is_some_and(|(_, held)| held.contains(&StoreTarget::Global(name.to_owned())));
        if held
            || owner.binds_unnamed
            || owner.unread
            || owner.star_imports.is_some()
            || (owner.binds(name) && !owner.unknown_globals.contains(name))
            || self.elsewhere.unnamed.contains_key(&owner.module_name)
            || owner.functions.contains_key("__getattr__")
            || self.rebound_by_tests(&fqn, by)
        {
            return Stored::Open;
        }
        let late = (owner.sparse.as_deref()).and_then(|s| s.late_globals.get(name));
        let mut out = match late {
            None if owner.binds(name) => Stored::Open,
            late => (late.cloned().flatten()).map_or(Stored::Nothing, Stored::Of),
        };
        if let Some(stored) = self.elsewhere.globals.get(&fqn) {
            out.add(stored.ty.as_ref().map(Option::as_ref));
        }
        out
    }

    /// Whether the global `fqn` of a project module, or the one it reads an attribute off, is a
    /// class or a function the module defines: a store on it lands on no instance.
    fn names_definition(&self, fqn: &str) -> bool {
        (self.split_module(&self.canonical(fqn))).is_some_and(|(owner, path)| {
            let name = path.split('.').next().unwrap_or(path);
            owner.classes.contains_key(name) || owner.functions.contains_key(name)
        })
    }

    /// Files the stores on objects other declarations tell the classes of, with the code that
    /// sees each: those through the globals of project modules
    /// ([`StoreTie::Global`]) under the classes of the instances the globals
    /// hold, as a store through a receiver typed with the class is filed
    /// ([`Elsewhere::on_instances`], [`Self::bound_on_library_class`]); and those through a
    /// parameter annotated with another class than that of an instance a call hands it
    /// ([`StoreTie::Handed`]). The globals' types read the other joins of [`Self::elsewhere`], so
    /// this runs once they are in.
    pub(super) fn file_stores_on_held_objects(&mut self) {
        let mut handed_on: Vec<(String, Asker)> = Vec::new();
        for (fqn, &by) in self.elsewhere.handed_on.iter() {
            if let Some((owner, rest)) = self.split_module(fqn)
                && let Some((name, attr)) = rest.split_once('.')
                && let Some(t) = self.global_type(owner, name, by)
            {
                let classes = t.members().iter();
                let classes = classes.filter_map(|o| self.instance_store_class(&o.class));
                handed_on.extend(classes.map(|class| (format!("{class}.{attr}"), by)));
            }
        }
        for (fqn, by) in handed_on {
            seen_by(self.elsewhere.handed_on.entry(fqn), by);
        }
        let mut filed: Vec<(String, String, Asker)> = Vec::new();
        let mut state_set: Vec<(String, Asker)> = Vec::new();
        let mut on_any: Vec<(String, bool, Asker)> = Vec::new();
        let stores = || {
            let modules = self.modules.values();
            modules.filter_map(|m| Some((m.stores_elsewhere.as_deref()?, Asker::of(m.test_module))))
        };
        let mut handed: FxHashMap<(&str, u8), Vec<(&str, Asker)>> = FxHashMap::default();
        for (s, by) in stores() {
            for (fqn, k, class) in &s.handed_instances {
                handed.entry((fqn, *k)).or_default().push((class, by));
            }
        }
        // A class binding the name on its instances itself takes the store by its annotation.
        let binds = |class: &str, name: &str| {
            (self.mro(class).iter()).any(|c| {
                (self.class(c)).is_some_and(|d| self.stored_on_instances(c, d, name, Asker::Tests))
            })
        };
        for (s, by) in stores() {
            let mut names: FxHashMap<(&str, u8), FxHashMap<&str, bool>> = FxHashMap::default();
            let mut globals: FxHashMap<&str, Option<Option<Ty>>> = FxHashMap::default();
            let mut held_by = |fqn| {
                let held = globals.entry(fqn);
                held.or_insert_with(|| self.held_by_global(fqn, by).elsewhere())
                    .clone()
            };
            // One of no class heki knows takes a store, and a state, as any object does.
            let unknown = |held: &Option<Option<Ty>>| {
                (held.as_ref()).is_some_and(|t| t.as_ref().is_none_or(Ty::is_open))
            };
            for (fqn, library) in &s.state_set_through {
                let held = held_by(fqn);
                let classes = held.iter().flatten().flat_map(Ty::members);
                state_set.extend(classes.map(|o| (self.canonical(&o.class), by)));
                state_set.extend(unknown(&held).then(|| (library.clone(), by)));
            }
            for (tie, name, callable) in &s.tied_stores {
                let name = name.pattern();
                match tie {
                    StoreTie::Param(fqn, k) | StoreTie::Handed(fqn, k, _)
                        if name.contains('*') || matches!(tie, StoreTie::Handed(..)) =>
                    {
                        let stored = names.entry((fqn, *k)).or_default();
                        *stored.entry(name).or_default() |= *callable;
                    }
                    StoreTie::Global(fqn) => {
                        let held = held_by(fqn);
                        let classes = held.iter().flatten().flat_map(Ty::members);
                        filed.extend(classes.map(|o| (o.class.clone(), name.to_owned(), by)));
                        if unknown(&held)
                            && !name.contains('*')
                            && !is_special_name(name)
                            && !self.names_definition(fqn)
                        {
                            on_any.push((name.to_owned(), *callable, by));
                        }
                    }
                    _ => {}
                }
            }
            for (key, names) in &names {
                let classes = handed.get(key).map_or(&[][..], Vec::as_slice);
                let past = names.len() * classes.len() > HANDED_PAIRS;
                if past {
                    on_any.extend((names.iter()).map(|(n, called)| ((*n).to_owned(), *called, by)));
                }
                for (class, handed_by) in classes {
                    let project = self.is_project_class(class);
                    let mro = self.mro(class);
                    let member = |n: &str| {
                        (mro.iter()).any(|c| self.class(c).is_some_and(|d| d.members.contains(n)))
                    };
                    let takes = |(n, called): &(&&str, &bool)| {
                        !project || (!past && **called && member(n) && !binds(class, n))
                    };
                    let by = both(by, *handed_by);
                    let taken = names.iter().filter(takes);
                    filed.extend(taken.map(|(n, _)| ((*class).to_owned(), (*n).to_owned(), by)));
                }
            }
        }
        filed.retain(|(class, ..)| self.protocol(class).is_none());
        for (name, callable, by) in on_any {
            let values = self.elsewhere.untyped_values.entry(name).or_default();
            values.store(callable, by);
        }
        for (class, by) in state_set {
            seen_by(self.elsewhere.state_set_on.entry(class), by);
        }
        for (class, attr, by) in filed {
            if self.is_project_class(&class) {
                let class = self.canonical(&class);
                self.elsewhere.store_on_instance(&class, &attr, by);
            } else if !is_special_name(&attr) {
                self.elsewhere.store_on_class(&class, &attr, by);
            }
        }
    }

    /// Whether code heki reads may bind `name` on an instance of the project class `class`
    /// (canonical, `decl`) through a receiver of the class, for a read in the code `asker` names:
    /// its module stores it (`self.fetch = f`, `service.fetch = f`, [`Self::attr_store`]), or
    /// another module whose store `asker` sees does ([`Elsewhere::on_instances`]). Reading the
    /// name on that instance finds its own binding before the class's. A special method is
    /// looked up on the class when Python runs it (`Service()` runs the class's `__init__`).
    pub(super) fn bound_on_instances(
        &self,
        class: &str,
        decl: &ClassDecl,
        name: &str,
        asker: Asker,
    ) -> bool {
        !is_special_name(name) && self.stored_on_instances(class, decl, name, asker)
    }

    /// [`Self::bound_on_instances`] of any name: what Python finds under a special one when
    /// `class` is a metaclass, whose instances are the classes it looks the name up on.
    pub(super) fn stored_on_instances(
        &self,
        class: &str,
        decl: &ClassDecl,
        name: &str,
        asker: Asker,
    ) -> bool {
        self.read(|k| k.note(KeyKind::ClassFact, class));
        let elsewhere = self.on_instances_elsewhere(class, name);
        self.attr_store(class, decl, name).is_some()
            || seen(elsewhere.typed, asker)
            || seen(elsewhere.through_global, asker)
    }

    /// Whether code the code `asker` names sees stores a name heki cannot read, which may be one of
    /// `names`, on an instance of the canonical class `class`, other than a method on its own
    /// `self`.
    pub(super) fn unnamed_on_instances(&self, class: &str, names: &[&str], asker: Asker) -> bool {
        self.read(|k| k.note(KeyKind::GrownGlobal, class));
        let stored = self.elsewhere.on_instances.get(&format!("{class}*"));
        stored.into_iter().flatten().any(|(built, on)| {
            seen(on.through_global, asker) && names.iter().any(|n| fits_built(built, n))
        })
    }

    /// The stores of other modules of `name` on the instances of the canonical class `class`.
    fn on_instances_elsewhere(&self, class: &str, name: &str) -> OnInstances {
        self.read(|k| k.note(KeyKind::GrownGlobal, class));
        let attrs = self.elsewhere.on_instances.get(class);
        (attrs.and_then(|attrs| attrs.get(name).copied())).unwrap_or_default()
    }

    /// What an instance of the project class `class` may hold of its own under `attr`, which a
    /// read finds before what the class object holds, for a read in the code `asker` names:
    /// `None` where no class whose code may store into such an instance
    /// ([`Self::instance_family_for`]) declares the attribute (a dataclass field), stores it
    /// through `self` or a receiver of the class ([`Self::bound_on_instances`]), or stores names
    /// heki cannot read ([`Self::stores_any_attr_for`]), and no code stores it through a receiver
    /// that may be any instance ([`Self::stored_on_any_instance`]); else the join of what those
    /// stores bind ([`Self::join_family`]), `Some(None)` where one binds a value of unknown type
    /// or a restored state may add the name ([`Self::state_holds`]). The answer is kept for the
    /// life of the indexes, as [`Self::stored_attr_type`]'s.
    pub(super) fn held_on_instances(
        &self,
        (class, exact): (&str, bool),
        attr: &str,
        asker: Asker,
    ) -> Option<Option<Ty>> {
        let class = self.canonical(class);
        let key = (class.clone(), exact, attr.to_owned(), asker);
        self.kept(&self.instance_holds, key, || {
            let mut family = self.instance_family_for(&class, asker);
            if exact {
                // What a subclass's `__init__` stores, no instance of exactly the class holds
                // unless code takes that `__init__` for it, or the class body binds another name to
                // code no `def` of its own gives (`configure = __init__`). Any other method of the subclass may
                // run on one a constructor hands on (`plugin.configure(self)`).
                let mro = self.mro(&class);
                family.retain(|c| {
                    self.read(|k| k.note(KeyKind::ClassFact, c));
                    let Some(d) = self.class(c).filter(|_| !mro.contains(c)) else {
                        return true;
                    };
                    let taken = || {
                        let aliased =
                            |n: &str| d.code_attrs.contains(n) && self.own_method(c, n).is_none();
                        d.body_attrs.iter().any(|n| aliased(n))
                            || (self.own_method(c, "__init__")).is_some_and(|k| {
                                self.bound_elsewhere(c, &k.module, &k.qualname, asker)
                            })
                    };
                    self.stores_any_attr_for(c, d, asker)
                        || match d.rebound_attrs.get(attr) {
                            Some(true) => true,
                            Some(false) => {
                                seen(self.on_instances_elsewhere(c, attr).typed, asker) || taken()
                            }
                            None => self.bound_on_instances(c, d, attr, asker),
                        }
                });
            }
            let library = |classes: &FxHashMap<String, ValuesSeen>| {
                (classes.iter())
                    .any(|(c, s)| seen(s.any, asker) && self.library_object_may_be(c, &family))
            };
            let holds = |c: &String| {
                self.class(c).is_some_and(|d| {
                    d.attr_types.contains_key(attr)
                        || d.rebound_attrs.contains_key(attr)
                        || self.stores_any_attr_for(c, d, asker)
                        || self.bound_on_instances(c, d, attr, asker)
                })
            };
            let untyped =
                |c: &String| seen(self.on_instances_elsewhere(c, attr).through_global, asker);
            let restores = |c: &String| self.class(c).is_some_and(|d| d.restores_state);
            let restored = || family.iter().any(restores) && !self.state_holds(&family, attr);
            if self.stored_on_any_instance(attr, asker)
                || self.elsewhere.untyped_on.get(attr).is_some_and(library)
                || family.iter().any(untyped)
                || restored()
            {
                return Some(None);
            }
            (family.iter().any(holds)).then(|| self.join_family(&family, attr, asker))
        })
    }

    /// Whether the MRO of the project class `class` finds a project method under `name` that is no
    /// property getter: only such a name is bound again by a store on an instance
    /// ([`Self::bound_on_instances`]). A store of a data attribute on an instance is a write of
    /// the attribute, which the stores already give, a property's store runs its setter, and a
    /// cached property's store is the value it keeps.
    pub(super) fn plain_method(&self, class: &str, name: &str) -> bool {
        (self.mro_method(class, name))
            .and_then(|k| self.function_decl(&k))
            .is_some_and(|f| !f.reads_as_property())
    }

    /// Whether a module whose store the code `asker` names sees stores into the class object of
    /// `class` under a name heki cannot read ([`StoresElsewhere::unnamed_on_classes`]).
    pub(super) fn unnamed_on_class(&self, class: &str, asker: Asker) -> bool {
        seen(self.unnamed_on(class).any, asker)
    }

    /// The code that stores into the class object of `class` under names heki cannot read.
    fn unnamed_on(&self, class: &str) -> NamesSeen {
        self.read(|k| k.note(KeyKind::GrownGlobal, &unnamed_on_class_key(class)));
        let stores = self.elsewhere.unnamed_on_classes.get(class);
        stores.copied().unwrap_or_default()
    }

    /// Whether a module whose code the code `asker` names sees may change the pydantic
    /// configuration of the model `class` under the key `frozen`
    /// ([`StoresElsewhere::thawed_configs`]), on any class along its MRO.
    pub(super) fn config_thawed(&self, class: &str, asker: Asker) -> bool {
        let along = self.mro(class);
        let along = along.iter().map(String::as_str);
        along.chain([PYDANTIC_MODELS[0]]).any(|c| {
            self.read(|k| k.note(KeyKind::GrownGlobal, &thawed_config_key(c)));
            (self.elsewhere.thawed_configs.get(c)).is_some_and(|by| sees(*by, asker))
        })
    }

    /// Whether `name` may be bound on one of the canonical `classes` once its body has run,
    /// otherwise than the body binds it, for a read in the code `asker` names: through the
    /// class object of one of them ([`Self::bound_on_class`]), or through a receiver that may be
    /// any class object ([`Self::bound_on_classes`]), which a store heki reads may be when its
    /// name may be `name`, also one in a class decorator or an `__init_subclass__` storing on
    /// the class it is handed. A constant name decides, and a name built at run time is ruled
    /// out when the constant text at its ends already differs (`f"__attr_{name}"` is never
    /// `__setattr__`). A name of unknown value binds none of them through a receiver heki does
    /// not tie to a class: R1 takes a special method to be installed under its own name, which
    /// gives up `setattr(cls, computed, hook)` installing `__setattr__`. A receiver heki
    /// establishes as an instance (`self`, what a class call makes, a parameter annotated with a
    /// class other than `type`) binds nothing Python looks a special method up on. Code heki
    /// does not read is taken to bind none (R1): a class decorator outside the project, and a
    /// call or a closure the class reaches, bind on it only what the stores heki reads bind.
    pub(super) fn bound_after_body(&self, classes: &[String], name: &str, asker: Asker) -> bool {
        self.bound_on_classes(name, asker)
            || classes.iter().any(|c| self.bound_on_class(c, name, asker))
    }

    /// Whether some module may store a name starting with an underscore through a receiver that
    /// may be a class object ([`Self::bound_on_classes`] for every such name): a store under a
    /// constant name, or under one built at run time that may start with an underscore.
    pub(super) fn private_bound_on_classes(&self) -> bool {
        self.read(|k| k.note(KeyKind::GrownGlobal, ON_CLASSES_PRIVATE_KEY));
        self.read(|k| k.note(KeyKind::GrownGlobal, ON_CLASSES_BUILT_KEY));
        self.elsewhere.on_classes.keys().any(|n| n.starts_with('_'))
            || (self.elsewhere.on_classes_built.keys())
                .any(|(head, _)| head.is_empty() || head.starts_with('_'))
    }

    /// What the module's code stores in `attr` of the instances of the canonical class `class`
    /// (`decl`), with its fallback when another module stores into the class's module.
    pub(super) fn attr_store<'s>(
        &'s self,
        class: &str,
        decl: &'s ClassDecl,
        attr: &str,
    ) -> Option<&'s AttrStore> {
        let fallback = self.split_module(class).and_then(|(m, qualname)| {
            let (fallbacks, held) = self.fallbacks_of(m)?;
            let fallback = fallbacks.attrs.get(qualname)?.get(attr)?;
            let target = StoreTarget::Attr(qualname.to_owned(), attr.to_owned());
            held.contains(&target).then_some(fallback)
        });
        fallback.or_else(|| decl.stored(attr))
    }

    /// Whether an instance of the project class `class`, or its class object, may have the
    /// attribute `attr`: a class of its family (the classes an object typed with it may be,
    /// [`Self::instance_family`], and their bases) declares it ([`Self::declared_names`]) or the
    /// code of another module stores it, or one gives names heki cannot list: `__getattr__` or
    /// `__getattribute__` (also bound after the body), `__slots__`, a store under a name heki
    /// cannot read other than a `__setstate__` restore of what an instance held
    /// ([`Self::stores_any_attr`], [`Self::restores_held_state`]), a metaclass, or a base outside
    /// the project that may give any. A dunder name may be `object`'s or `type`'s. Not a project
    /// class: any name.
    pub(crate) fn may_have_attr(&self, class: &str, attr: &str) -> bool {
        if attr.len() > 4 && attr.starts_with("__") && attr.ends_with("__") {
            return true;
        }
        let class = self.canonical(class);
        self.class(&class).is_none_or(|decl| {
            let key = (class.clone(), attr.to_owned());
            self.kept(&self.attr_candidates, key, || {
                self.family_may_have_attr(&class, decl, attr)
            })
        })
    }

    /// [`Self::may_have_attr`] for the canonical project class `class` declared by `decl`,
    /// walking its family.
    fn family_may_have_attr(&self, class: &str, decl: &ClassDecl, attr: &str) -> bool {
        // A store through a receiver of no class heki knows may bind the name on any class.
        if self.attr_stored_untyped(attr) {
            return true;
        }
        let gives = |c: &str, decl: &ClassDecl| {
            let declares = |name: &str| {
                decl.members.contains(name)
                    || decl.attr_types.contains_key(name)
                    || decl.attr_stores.iter().any(|(n, _)| &**n == name)
                    || decl.rebinds(name)
            };
            let stored_elsewhere = |name: &str| self.attr_stored_elsewhere(c, name);
            declares(attr)
                || stored_elsewhere(attr)
                || (UNLISTED_NAMES.iter()).any(|hook| declares(hook) || stored_elsewhere(hook))
                || decl.metaclass.is_some()
                || decl.custom_metaclass
                || decl.unpacks_keywords
                || self.stores_any_attr(c, decl)
                || decl.restores_state && !self.restores_held_names(c, attr)
        };
        if gives(class, decl) {
            return true;
        }
        // The family holds every project class along the MROs of its members: one pass over it
        // and over each member's own bases reaches every class an instance may be of.
        (self.instance_family(class).iter())
            .filter_map(|m| Some((m, self.class(m)?)))
            .any(|(member, decl)| {
                gives(member, decl)
                    || decl.bases.iter().any(|base| {
                        let base = self.canonical(base);
                        self.class(&base).is_none() && !NAMELESS_BASES.contains(&base.as_str())
                    })
            })
    }

    /// Whether the only stores heki cannot name in instances of the project class `class` are
    /// `__setstate__` restores ([`ClassDecl::restores_state`]) of what an instance held
    /// ([`Self::restores_hold`]): they add no attribute.
    pub(crate) fn restores_held_state(&self, class: &str) -> bool {
        let class = self.canonical(class);
        self.class(&class).is_some_and(|d| d.restores_state)
            && self.restores_hold(&self.instance_family(&class), |key| {
                self.function_decl(key)
                    .is_some_and(|d| d.state_keys.of_self())
            })
    }

    /// Whether the `__setstate__` restores of the project class `class` give its instances no
    /// name `attr` they did not hold ([`Self::state_holds`]).
    fn restores_held_names(&self, class: &str, attr: &str) -> bool {
        let class = self.canonical(class);
        self.class(&class).is_some_and(|d| d.restores_state)
            && self.state_holds(&self.instance_family(&class), attr)
    }

    /// Whether the `__setstate__` restores of the classes of `family` (canonical,
    /// [`Self::instance_family`]) give an instance no name `attr` it did not hold: they restore
    /// what an instance held ([`Self::restores_hold`]) under keys an instance has, as no
    /// `__getstate__` of the family lists `attr` or keys heki cannot list
    /// ([`StateKeys::may_add`]).
    fn state_holds(&self, family: &[String], attr: &str) -> bool {
        let of_self = |key: &crate::FuncKey| {
            self.function_decl(key)
                .is_some_and(|d| d.state_keys.of_self())
        };
        self.restores_hold(family, of_self)
            && !family.iter().any(|member| {
                (self.own_method(member, "__getstate__"))
                    .and_then(|key| self.function_decl(&key))
                    .is_some_and(|d| d.state_keys.may_add(attr))
            })
    }

    /// Whether the code of the module of the canonical class `class` (`decl`) stores attributes
    /// heki cannot name in its instances, or another module's does.
    pub(super) fn stores_any_attr(&self, class: &str, decl: &ClassDecl) -> bool {
        self.stores_any_attr_for(class, decl, Asker::Tests)
    }

    /// [`Self::stores_any_attr`] for a read in the code `asker` names: another module's store
    /// counts where that code sees it ([`Elsewhere::unnamed`]).
    pub(super) fn stores_any_attr_for(&self, class: &str, decl: &ClassDecl, asker: Asker) -> bool {
        self.read(|k| k.note(KeyKind::GrownGlobal, class));
        decl.stores_any_attr
            || (self.elsewhere.unnamed.get(class)).is_some_and(|by| sees(*by, asker))
            || self.split_module(class).is_some_and(|(m, qualname)| {
                self.fallbacks_of(m)
                    .is_some_and(|(f, _)| f.any_attr.contains(qualname))
            })
    }

    /// Whether reading `attr` on an instance of the project class `class` may find a value
    /// before any store of the instance binds it, over the classes of its family
    /// ([`Self::instance_family`]):
    /// - the name is a dunder one, which `object` and the class statement bind,
    /// - a body binds the name or defines `__getattr__` or `__getattribute__`,
    /// - a store may bind the name through a receiver that may be a class object
    ///   (`cls.attr = v`, [`Self::bound_on_classes`]),
    /// - code heki reads binds one of the hooks once the body has run
    ///   (`Holder.__getattr__ = missing`, [`Self::bound_after_body`]),
    /// - or a class has a base outside the project that gives names ([`NAMELESS_BASES`] give
    ///   none) or a metaclass heki does not know (`ClassDecl::custom_metaclass`). heki does not
    ///   list the names such a base or metaclass binds, nor whether it supplies a hook.
    ///
    /// Otherwise such a read raises, so whatever runs through it sees a value a store bound. The
    /// answer is kept for the life of the indexes, as [`Self::stored_attr_type`]'s.
    pub(crate) fn found_before_stores(&self, class: &str, attr: &str) -> bool {
        let class = self.canonical(class);
        let key = (class.clone(), attr.to_owned());
        self.kept(&self.found_before_stores, key, || {
            let hooks = ["__getattr__", "__getattribute__"];
            let family = self.instance_family(&class);
            let outside_code = |decl: &ClassDecl| {
                decl.custom_metaclass
                    || decl.bases.iter().any(|base| {
                        let base = self.canonical(base);
                        self.class(&base).is_none() && !NAMELESS_BASES.contains(&base.as_str())
                    })
            };
            let binds = |decl: &ClassDecl| {
                decl.body_binds(attr)
                    || hooks.iter().any(|h| decl.body_binds(h))
                    || outside_code(decl)
            };
            is_special_name(attr)
                || self.bound_on_classes(attr, Asker::Tests)
                || (hooks.iter()).any(|h| self.bound_after_body(&family, h, Asker::Tests))
                || (family.iter()).filter_map(|c| self.class(c)).any(binds)
        })
    }

    /// Whether every value a read of `attr` on an instance of the project class `class` finds is
    /// one the stores into the instances bind, when it finds one. An instance may lack its own
    /// value (`__init__` stores it on some paths only, a `del` removed it, `__new__` made the
    /// instance without `__init__`), and the read then finds what the classes bind. So only
    /// where, over the classes of its family ([`Self::instance_family`]), each body binds the
    /// name to nothing but a constant or a display (`ClassDecl::code_attrs`) and defines neither
    /// `__getattr__` nor `__getattribute__`, no code binds one of those hooks once the body has
    /// run ([`Self::bound_after_body`]), no store binds the name through a receiver that may be
    /// a class object (`Owner.client = v`, `cls.client = v`, [`Self::bound_on_classes`]), and no
    /// module stores the name through a receiver that may hold such an instance
    /// ([`Self::attr_stored_untyped_on`], [`Self::stored_through_open_load`]). A store under a
    /// name of unknown value binds none of them, and a base outside the project or a metaclass
    /// binds none either (R1). The answer is kept for the life of the indexes, as
    /// [`Self::found_before_stores`]'s.
    pub(crate) fn reads_only_stored(&self, class: &str, attr: &str) -> bool {
        let class = self.canonical(class);
        let key = (class.clone(), attr.to_owned());
        self.kept(&self.reads_only_stored, key, || {
            let family = self.instance_family(&class);
            !self.attr_stored_untyped_on(&family, attr)
                && !self.bound_past_instances(&family, attr)
                && !self.stored_through_open_load(attr)
        })
    }

    /// Whether a read of `attr` on an instance of a class of `family` that holds no value of its
    /// own may find one: the body of one binds the name to more than a constant or a display, or
    /// defines `__getattr__` or `__getattribute__`, code binds one of those hooks once the body
    /// has run, or a store may bind the name through a class object.
    fn bound_past_instances(&self, family: &[String], attr: &str) -> bool {
        let hooks = ["__getattr__", "__getattribute__"];
        let binds_code =
            |d: &ClassDecl| d.code_attrs.contains(attr) || hooks.iter().any(|h| d.body_binds(h));
        self.bound_on_classes(attr, Asker::Tests)
            || (hooks.iter()).any(|h| self.bound_after_body(family, h, Asker::Tests))
            || (family.iter())
                .filter_map(|c| self.class(c))
                .any(binds_code)
    }

    /// Whether some module stores `attr` through a receiver read from an attribute or a global
    /// ([`StoresElsewhere::through_loads`]) where heki does not know every object that name may
    /// hold: the receiver may then be any object, as one of no class heki knows. It knows them
    /// for an attribute with an annotation (R2), for one only the constructor of one class of
    /// the family stores, where every store of the name in the project is a constructor's
    /// through `self`, and for a global only its module stores, each binding an object at hand
    /// ([`StoresElsewhere::unfollowed`]). No `__getattribute__` may answer the read of an
    /// attribute, and one an instance may lack ([`Self::held_once_built`]) must find nothing past
    /// the instance ([`Self::bound_past_instances`]). The answer is kept for the life of the
    /// indexes, as [`Self::found_before_stores`]'s.
    fn stored_through_open_load(&self, attr: &str) -> bool {
        self.kept(&self.through_open_loads, attr.to_owned(), || {
            self.any_open_load(attr)
        })
    }

    /// [`Self::stored_through_open_load`], found anew.
    fn any_open_load(&self, attr: &str) -> bool {
        self.read(|k| k.note(KeyKind::GrownGlobal, &untyped_key(attr)));
        let followed = |name: &str| {
            !self.attr_stored_untyped_by_name(name) && !self.elsewhere.unfollowed.contains(name)
        };
        let open = |(owner, read): &(String, String)| {
            if self.class(owner).is_none() {
                return !followed(read);
            }
            match self.member_read(owner, read, (false, false), Asker::Tests) {
                Some(MemberRead::Declared(_)) => false,
                Some(MemberRead::Stored) => {
                    let family = self.instance_family(owner);
                    let stores = |c: &&String| {
                        self.class(c)
                            .is_some_and(|d| d.attr_stores.iter().any(|(a, _)| **a == **read))
                    };
                    !followed(read)
                        || family.iter().filter(stores).count() > 1
                        || self.hooks_every_read(&family, Asker::Tests)
                        || (self.bound_past_instances(&family, read)
                            && !self.held_once_built(owner, read))
                }
                None => true,
            }
        };
        (self.elsewhere.through_loads.get(attr)).is_some_and(|reads| reads.iter().any(open))
    }

    /// Whether every instance of the project class `class` holds its own `attr` once its
    /// construction has returned, bound by no store heki sees bind `None`: `getattr(obj, "attr",
    /// None)` gives the attribute and `hasattr(obj, "attr")` is true on it. What the stores
    /// bind is the caller's to tell, as the types leave `None` out. Over the classes of its
    /// family ([`Self::instance_family`]):
    /// - the stores are through `self` in a method of the class, none of a value that may be
    ///   `None`, and the class annotates no type allowing `None` (`ClassDecl::unowned_attrs`), no
    ///   other module stores it, and no module stores it through a receiver of no class heki
    ///   knows.
    /// - no module deletes it by name ([`Self::attr_deleted`], [`Self::attr_deleted_untyped`]),
    ///   stores or deletes names heki cannot read, or binds it at class level (`_conn = None` in
    ///   the body), and no property has the name.
    ///
    /// And the construction of the class and of each of its project subclasses binds it. Along
    /// the MRO, the first `__init__` that does not leave construction to the next class
    /// (`ClassDecl::init_step`) is of a project class and stores it on every path to a `return`
    /// ([`ConstructionFacts::init_always`]). An `__init__` calling `super().__init__()`
    /// that stores it on every path is enough. One a dataclass generates binds the attribute
    /// when the first `__post_init__` along the MRO stores it on every path. No class of the MRO
    /// defines a hook that decides what a restore by pickle or `copy` holds (`__getstate__`,
    /// `__setstate__`, `__reduce__`, `__reduce_ex__`, a `copyreg` registration), and no call in
    /// the class's module makes an instance through `__new__` without storing it
    /// ([`ConstructionSite`]).
    pub(crate) fn held_once_built(&self, class: &str, attr: &str) -> bool {
        self.read(|k| k.note(KeyKind::PropertyName, attr));
        let open = self.property_names.contains(attr)
            || self.attr_stored_untyped(attr)
            || self.attr_deleted_untyped(attr);
        let class = self.canonical(class);
        let plain = |c: &String| {
            self.class(c).is_some_and(|decl| {
                !self.stores_any_attr(c, decl)
                    && decl
                        .unowned_attrs
                        .binary_search_by(|a| (**a).cmp(attr))
                        .is_err()
                    && !self.attr_stored_elsewhere(c, attr)
                    && !self.attr_deleted(c, attr)
                    && self.class_binding(c, attr) == ClassBinding::None
            })
        };
        // Whether the method `method` of the class `c` stores it on every path.
        let always = |c: &str, method: &str| {
            (self.split_module(c))
                .and_then(|(m, qualname)| {
                    let facts = m.construction.as_deref()?;
                    facts.init_always.get(&format!("{qualname}.{method}"))
                })
                .is_some_and(|a| a.contains(attr))
        };
        // Whether the module of `c` makes an instance of it through `__new__` without storing it.
        let made_without = |c: &str| {
            (self.split_module(c))
                .and_then(|(m, _)| m.construction.as_deref())
                .is_some_and(|facts| {
                    (facts.sites.iter())
                        .any(|s| &*s.class == c && !s.stores.iter().any(|a| &**a == attr))
                })
        };
        let built_with = |instance: &String| {
            let mro = self.mro(instance);
            let classes: Vec<(&String, Option<&ClassDecl>)> = (mro.iter())
                .filter(|c| *c != "builtins.object")
                .map(|c| (c, self.class(c)))
                .collect();
            let restores = |d: &ClassDecl| RESTORE_HOOKS.iter().any(|h| d.members.contains(*h));
            if classes.iter().any(|(_, d)| d.is_some_and(restores))
                || self.copy_registered(instance)
                || made_without(instance)
            {
                return false;
            }
            for (c, d) in &classes {
                // The `__init__` of a class outside the project may do anything.
                match d.map_or(Some(InitStep::Open), |d| d.init_step.as_deref().copied()) {
                    None => {}
                    Some(InitStep::NamesInit) if !always(c, "__init__") => {}
                    Some(InitStep::Own | InitStep::NamesInit) => return always(c, "__init__"),
                    Some(InitStep::StdDataclass | InitStep::PydanticDataclass) => {
                        let post_init = (classes.iter())
                            .find(|(_, d)| d.is_some_and(|d| d.members.contains("__post_init__")));
                        return post_init.is_some_and(|(c, _)| always(c, "__post_init__"));
                    }
                    Some(InitStep::Open) => return false,
                }
            }
            false
        };
        !open
            && self.instance_family(&class).iter().all(plain)
            && std::iter::once(class.clone())
                .chain(self.subclasses_of(&class, Asker::Tests))
                .all(|c| built_with(&c))
    }

    /// The join of what the code of the project stores in `attr` of the instances of the
    /// classes of `family` (canonical, [`Self::instance_family`]): each class's stores (an
    /// annotated attribute's declared type; a bare container annotation's class, `list`, is
    /// joined only where `__init__` does not establish the attribute), and what other modules
    /// store into its instances, as far as the code `asker` names sees a store of them; `None`
    /// for none or an unknown one, and when a class's instances get attributes heki cannot name.
    pub(super) fn join_family(&self, family: &[String], attr: &str, asker: Asker) -> Option<Ty> {
        let mut out = Stored::Nothing;
        let mut restoring = false;
        let mut in_place = false;
        let mut changed: Option<Added> = None;
        // A store read its value out of a global another module hands on.
        let mut opened = false;
        // The stores say what the items are, no annotation.
        let mut inferred = false;
        for (class, decl) in family
            .iter()
            .filter_map(|class| Some((class, self.class(class)?)))
        {
            if self.stores_any_attr_for(class, decl, asker) {
                return None;
            }
            restoring |= decl.restores_state;
            let declared = decl.attr_types.get(attr);
            if let Some(t) = declared.filter(|t| !t.is_bare_container()) {
                out.add(Some(Some(t)));
                continue;
            }
            inferred = true;
            in_place |= decl.in_place_attrs.iter().any(|a| &**a == attr);
            let store = self.attr_store(class, decl, attr);
            opened |= store.is_some()
                && self.split_module(class).is_some_and(|(m, qualname)| {
                    let target = || StoreTarget::Attr(qualname.to_owned(), attr.to_owned());
                    self.reads_handed_on(m, target)
                });
            match store {
                Some(AttrStore::Established(t) | AttrStore::Of(t)) => out.add(Some(Some(t))),
                Some(AttrStore::Open) => return None,
                None => {}
            }
            // The class's instances start with a value its stores do not give unless its
            // `__init__` establishes the attribute (a dataclass's generated `__init__` binds
            // one): any value of the annotation's class.
            if let Some(bare) = declared
                && !matches!(store, Some(AttrStore::Established(_)))
            {
                out.add(Some(Some(bare)));
            }
            if let Some(stored) = self.attr_elsewhere(class, attr, asker) {
                in_place |= stored.in_place;
                if let Some(added) = &stored.changed {
                    join_added(&mut changed, added);
                }
                if let Some(t) = &stored.ty {
                    out.add(Some(t.as_ref()));
                }
            }
        }
        let of_self = |key: &crate::FuncKey| {
            self.function_decl(key)
                .is_some_and(|d| d.state_keys.of_self())
        };
        if restoring && !self.restores_hold(family, of_self) {
            return None;
        }
        let t = out.type_of().map(|t| match &changed {
            Some(added) => t.with_added(added),
            None => t,
        });
        let t = t.map(|t| t.opened_as(opened.then_some(Opening::Candidate)));
        // Another module changes the container, through a receiver heki does not type, or hands
        // it on.
        let handed_on = |part: &str| {
            let of =
                |class: &str| self.handed_on_elsewhere(&format!("{class}.{attr}{part}"), asker);
            inferred && (of("") || family.iter().any(|class| of(class)))
        };
        let t = t.map(|t| t.read_from_place(None, handed_on));
        t.filter(|t| !in_place || keeps_in_place(t))
    }

    /// Whether what `__setstate__` restores in an instance of the classes of `family` is what
    /// one held: pickle or copy took the state (no project code calls `__setstate__` itself),
    /// through no `__reduce__` or `__reduce_ex__` of the family, and no `__getstate__` of it
    /// building the state from anything but the instance's own attributes (`of_self`).
    pub(super) fn restores_hold(
        &self,
        family: &[String],
        of_self: impl Fn(&crate::FuncKey) -> bool,
    ) -> bool {
        self.read(|k| k.note(KeyKind::ClassFact, SETSTATE_KEY));
        if self.setstate_called {
            return false;
        }
        family.iter().all(|class| {
            let reduces = ["__reduce__", "__reduce_ex__"]
                .iter()
                .any(|m| self.own_method(class, m).is_some());
            !reduces
                && self
                    .own_method(class, "__getstate__")
                    .is_none_or(|key| of_self(&key))
        })
    }

    /// The attributes an instance of the project class `class` lacks for good when a path that
    /// skips `__init__` builds it ([`UnsetPath`], `MUT121`), each path with the attributes it
    /// leaves out, sorted.
    ///
    /// An attribute counts when an `__init__` or `__post_init__` of the MRO stores it through
    /// `self` (P1), nothing else may store it (P3: no store through a receiver of a class of the
    /// MRO outside those methods and `__setstate__`, in their modules or another, none of the
    /// attribute by name through a receiver of no class heki knows
    /// ([`Self::attr_stored_untyped_by_name`]), and no store under a name heki cannot read
    /// through a receiver of a class of the MRO but the restore's), and nothing gives it a value
    /// (P4: no class-body binding, property or method of the name). The MRO holds project classes
    /// and `object` only, with no metaclass and no `__getattr__`, `__getattribute__` or
    /// `__new__`.
    ///
    /// A store under a name heki cannot read through a receiver of no class heki knows
    /// ([`StoresElsewhere::untyped_unnamed`], `setattr(obj, key, value)` in a serializer, a lazy
    /// module's `setattr(sys.modules[__name__], name, value)`) does not hold P3 back, unlike in
    /// [`Self::attr_stored_untyped`]: it names no attribute and no class, nearly every large
    /// project holds one, so counting it would leave the rule silent everywhere, and the rule is
    /// heuristic, so it may be wrong where such a store does reach the instance.
    ///
    /// The restore path (P2, P5): a class of the MRO defines `__getstate__` or `__setstate__`, none
    /// defines `__reduce__` or `__reduce_ex__`, no `copyreg` registration names the class, and no
    /// project code calls `__setstate__` itself ([`Self::restores_hold`]). An attribute is left
    /// out when no `__setstate__` of the MRO stores it, defaults it, calls `__init__` or stores a
    /// whole state that may hold it ([`StateKeys::may_hold`] of the first `__getstate__`), or with
    /// no `__setstate__`, when the state cannot hold it. A site path: a construction site of the
    /// class in its own module whose object reaches only stores into it and `return`s, with the
    /// attributes it does not store.
    pub fn unset_attributes(&self, class: &str) -> Vec<(UnsetPath, Vec<String>)> {
        let class = self.canonical(class);
        let mro = self.mro_of(&class);
        let mut decls = Vec::new();
        for c in mro.iter().filter(|c| *c != "builtins.object") {
            let Some(d) = self.class(c) else {
                return Vec::new();
            };
            decls.push((c.as_str(), d));
        }
        let hooks = ["__getattr__", "__getattribute__", "__new__"];
        if decls.iter().any(|(_, d)| {
            d.metaclass.is_some()
                || d.custom_metaclass
                || hooks.iter().any(|h| d.members.contains(*h))
        }) {
            return Vec::new();
        }
        let facts: Vec<Option<(&ConstructionFacts, &str)>> = (decls.iter())
            .map(|(c, _)| {
                self.split_module(c)
                    .and_then(|(m, qualname)| Some((m.construction.as_deref()?, qualname)))
            })
            .collect();
        let init: BTreeSet<&str> = (facts.iter().flatten())
            .filter_map(|(f, qualname)| f.init.get(*qualname))
            .flatten()
            .map(String::as_str)
            .collect();
        let defaulted = |x: &str| {
            decls
                .iter()
                .any(|(_, d)| d.body_attrs.iter().any(|a| &**a == x) || d.properties.contains(x))
        };
        let stored_later = |x: &str| {
            self.attr_stored_untyped_by_name(x)
                || decls.iter().zip(&facts).any(|((c, d), f)| {
                    self.attr_stored_elsewhere(c, x)
                        || self.stores_any_attr(c, d) && !d.restores_state
                        || f.is_some_and(|(f, _)| {
                            [*c, "*"].iter().any(|r| {
                                (f.later.get(*r)).is_some_and(|a| a.contains(x) || a.contains("*"))
                            })
                        })
                })
        };
        let candidates: Vec<&str> = (init.into_iter())
            .filter(|x| *x != "*" && !defaulted(x) && !stored_later(x))
            .collect();
        let mut out = Vec::new();
        if candidates.is_empty() {
            return out;
        }
        let first =
            |name: &str| (decls.iter()).find_map(|(c, _)| Some((*c, self.own_method(c, name)?)));
        let (getstate, setstate) = (first("__getstate__"), first("__setstate__"));
        let family: Vec<String> = decls.iter().map(|(c, _)| (*c).to_owned()).collect();
        let by = (setstate.map(|(c, _)| RestoredBy::SetState(c.to_owned()))).or_else(|| {
            getstate
                .as_ref()
                .map(|(c, _)| RestoredBy::GetState((*c).to_owned()))
        });
        if let Some(by) = by
            && self.restores_hold(&family, |_| true)
            && !self.copy_registered(&class)
        {
            let keys = (getstate.as_ref()).and_then(|(_, key)| self.function_decl(key));
            let in_state = |x: &str| keys.is_none_or(|d| d.state_keys.may_hold(x));
            let restores: Vec<&RestoreStores> = (decls.iter())
                .filter_map(|(_, d)| d.restore_stores.as_deref())
                .collect();
            let restored = |x: &str| {
                restores.iter().any(|r| {
                    r.calls_init
                        || r.named.iter().chain(&r.defaults).any(|n| &**n == x)
                        || r.whole_state && in_state(x)
                })
            };
            let left: Vec<String> = (candidates.iter())
                .filter(|x| {
                    if restores.is_empty() {
                        !in_state(x)
                    } else {
                        !restored(x)
                    }
                })
                .map(|x| (*x).to_owned())
                .collect();
            if !left.is_empty() {
                let copies = !decls.iter().any(|(_, d)| {
                    d.members.contains("__copy__") || d.members.contains("__deepcopy__")
                });
                let path = UnsetPath::Restore { by, copies };
                out.push((path, left));
            }
        }
        let sites = (facts.first().into_iter().flatten()).flat_map(|(f, _)| f.sites.iter());
        for site in sites.filter(|s| *s.class == *class && !s.escapes) {
            let left: Vec<String> = (candidates.iter())
                .filter(|x| !site.stores.iter().any(|s| &**s == **x))
                .map(|x| (*x).to_owned())
                .collect();
            if !left.is_empty() {
                let path = UnsetPath::Site {
                    function: site.function.clone(),
                    span: site.span,
                };
                out.push((path, left));
            }
        }
        out
    }

    /// Whether the definition of `attr` that the project class `class` has itself is a
    /// property's getter (`ProjectDecls::member_type` reads its declared type).
    pub(super) fn property_at(&self, class: &str, attr: &str) -> bool {
        self.read(|k| k.note(KeyKind::PropertyName, attr));
        self.property_names.contains(attr) && self.own_method(class, attr).is_some()
    }
}

/// [`crate::OptInTables::slot_stores`]: what the module's changes in place add to the
/// containers attributes of project instances hold, by holder class (canonical fqn), attribute
/// and part ([`crate::slots`]). The changes and their receivers are those the declarations join
/// ([`storing_functions`], [`Classifier::holders`], [`Classifier::added_by`]'s aliases); unlike
/// the declarations, an annotation naming item types (`list[Any]`) does not hide them. `self`
/// added in a method is an instance of the method's class. A container bound to the attribute
/// adds what it holds (`bound_adds`), and an item read out of the same slot adds nothing
/// ([`SlotOperands`]). So does a class-body binding, the default an instance reads until it
/// binds its own. An attribute a class body annotates is open when a constructor heki does not
/// see may bind it ([`built_elsewhere`]). A change heki cannot type, and a function whose
/// changes heki cannot list, leave the part open.
pub(crate) fn slot_stores(
    input: &ModuleInput<'_>,
    project: &ProjectDecls,
    kb: &EffectiveEcosystemKb,
) -> Vec<crate::slots::SlotStore> {
    use crate::slots::{SlotAdds, SlotPart, SlotValue};
    use crate::types::{Args, Container, Elem, Operands};
    let cx = TypeCtx::new(input, project, kb);
    let fns = storing_functions(input, &cx, true);
    // The semantic model declares every module the analysis summarizes.
    let decls = project
        .module(&input.module_name)
        .unwrap_or(&super::EMPTY_DECLS);
    let unfixed = Unfixed::of(input, project, &fns);
    let declared = |_: &str| None;
    // The module's lines, indexed at its first store.
    let lines = std::cell::OnceCell::new();
    let line = |start: u32| {
        (lines.get_or_init(|| heki_ast::LineIndex::from_source(input.source))).line(start)
    };
    let mut out: BTreeMap<(String, String, SlotPart), SlotValue> = BTreeMap::new();
    let mut other_keys: BTreeSet<(String, String)> = BTreeSet::new();
    let mut add = |class: &str, attr: &str, part: SlotPart, value: SlotValue| {
        let key = (class.to_owned(), attr.to_owned(), part);
        match out.get_mut(&key) {
            Some(joined) => joined.join(&value),
            None => {
                out.insert(key, value);
            }
        }
    };
    for s in &fns {
        let loads: Vec<(&ChangedLoad<'_>, VarId, &str)> = (s.changed.iter())
            .filter(|load| !load.handed_on)
            .filter_map(|load| match load.of {
                LoadOf::Attr(obj, attr) => Some((load, obj, attr)),
                LoadOf::Name(_) | LoadOf::Import(_) | LoadOf::Dir(_) | LoadOf::Listing(_) => None,
            })
            .collect();
        let assigned: Vec<(&Inst, VarId, &str, VarId)> = (s.f.blocks.iter())
            .flat_map(|b| &b.insts)
            .filter_map(|inst| match &inst.kind {
                InstKind::AttrStore { obj, attr, value } => Some((inst, *obj, &**attr, *value)),
                _ => None,
            })
            .collect();
        // The names a class body binds, other than its methods: the class's defaults
        // (`items: list[Any] = [B()]`), which an instance reads until it binds its own. A read
        // of a name (`str` in `name: str`) binds nothing.
        let members = (decls.classes.get(&s.f.qualname)).map(|c| &c.members);
        let defaults: Vec<(&Inst, &str, VarId)> = match (s.f.is_class_body, members) {
            (true, Some(members)) => (s.f.blocks.iter())
                .flat_map(|b| &b.insts)
                .filter(|inst| !matches!(inst.kind, InstKind::MakeClosure { .. }))
                .filter_map(|inst| {
                    let dst = inst.kind.dst()?;
                    let name = s.f.var_name(dst)?;
                    // A class body reads no cell: no scope in it may rebind its names.
                    let read = match &inst.kind {
                        InstKind::LoadGlobal { name, .. }
                        | InstKind::LoadDeref { name, .. }
                        | InstKind::LoadName { name, .. } => Some(name.as_str()),
                        _ => None,
                    };
                    if read == Some(name) || !members.contains(name) {
                        return None;
                    }
                    let value = match &inst.kind {
                        InstKind::Copy { src, .. } => *src,
                        _ => dst,
                    };
                    Some((inst, name, value))
                })
                .collect(),
            _ => Vec::new(),
        };
        let class_body =
            (s.f.is_class_body).then(|| format!("{}.{}", input.module_name, s.f.qualname));
        // A constructor heki does not see binds the attributes the body annotates to what its
        // callers pass, so heki cannot list what they hold. A `ClassVar` is no attribute of an
        // instance.
        if let Some(class) = &class_body
            && built_elsewhere(project, class)
        {
            let resolve = |name: &str| decls.resolve_dotted(name, true);
            for ann in &s.f.local_annotations {
                if !ann.target.contains('.')
                    && !super::qualifiers(&ann.annotation, &resolve).0.class_var
                {
                    let key = (class.clone(), ann.target.clone());
                    for part in [SlotPart::Items, SlotPart::Values] {
                        add(class, &ann.target, part, SlotValue::Open);
                    }
                    other_keys.insert(key);
                }
            }
        }
        if loads.is_empty() && assigned.is_empty() && defaults.is_empty() {
            continue;
        }
        let types = cx.infer_types(s.f);
        let budget = Budget::of_function("slot stores", s.f);
        let classifier = Classifier::new(&cx, decls, s, &types, &declared, &unfixed);
        // The classes of a value added, at the line of its store.
        let value_of = |elem: &Elem, at: u32| -> Option<SlotValue> {
            let t = match elem {
                Elem::Empty => return None,
                Elem::Unknown => return Some(SlotValue::Open),
                Elem::Of(t) => t,
            };
            let classes: Vec<String> = (t.members().iter())
                .map(|o| project.canonical(&o.class))
                .collect();
            // A value typed `Any` is of a class heki does not know.
            if classes.is_empty() || classes.iter().any(|c| c == "typing.Any") {
                return Some(SlotValue::Open);
            }
            let lines = BTreeSet::from([at]);
            let classes = classes.into_iter().map(|c| (c, lines.clone()));
            let mut value = SlotValue::Classes(BTreeMap::new());
            value.join(&SlotValue::Classes(classes.collect()));
            Some(value)
        };
        let holders_of = |obj: VarId| -> Vec<String> {
            (classifier.holders(obj).into_iter())
                .filter_map(|holder| match holder {
                    Holder::Own { class, .. } => Some(format!("{}.{class}", input.module_name)),
                    Holder::Class(class) => Some(class),
                    Holder::Module(_) | Holder::AnyModule => None,
                })
                .collect()
        };
        let mut add_to = |holders: &[String], attr: &str, adds: &SlotAdds| {
            for holder in holders {
                for (part, value) in &adds.parts {
                    add(holder, attr, part.clone(), value.clone());
                }
                if adds.other_keys {
                    other_keys.insert((holder.clone(), attr.to_owned()));
                }
            }
        };
        // The container kinds `v` may hold (every kind of a union), or every kind when the
        // inference knows none.
        let kinds_of = |v: VarId| -> Vec<Container> {
            let all = [Container::Sequence, Container::Set, Container::Map];
            let members = types.ty(v).map(Ty::members).unwrap_or_default();
            let kinds: Vec<Container> = (all.into_iter())
                .filter(|&k| (members.iter()).any(|o| Container::of_class(&o.class) == Some(k)))
                .collect();
            if kinds.is_empty() {
                all.to_vec()
            } else {
                kinds
            }
        };
        // Whether `v` is an item of the slot `attr` of the one holder `holders` names: what
        // iterating a load of that attribute gives when it holds a sequence or a set (a dict
        // gives its keys). Stored back into the slot, it adds nothing its join does not hold
        // (`r.items = [x for x in r.items if x.ok]`).
        let of_the_slot = |v: VarId, holders: &[String], attr: &str| -> bool {
            let Some(iterable) = s.shape.iterated_by(s.shape.copy_root(v)) else {
                return false;
            };
            let iterable = s.shape.copy_root(iterable);
            let Some(InstKind::AttrLoad {
                obj, attr: read, ..
            }) = s.shape.inst(iterable).map(|i| &i.kind)
            else {
                return false;
            };
            let members = types.ty(iterable).map(Ty::members).unwrap_or_default();
            let items = !members.is_empty()
                && (members.iter()).all(|o| {
                    matches!(
                        Container::of_class(&o.class),
                        Some(Container::Sequence | Container::Set)
                    )
                });
            items && read == attr && holders.len() == 1 && holders_of(*obj) == holders
        };
        // What the changes of `start` and of every value aliasing it add to the slot `attr` of
        // `holders`, as a container of each of `kinds`. Past the budget, or when heki cannot
        // list the changes, they add what heki cannot type.
        let changes_add = |start: VarId, kinds: &[Container], holders: &[String], attr: &str| {
            let own = |v: VarId| of_the_slot(v, holders, attr);
            let operands = SlotOperands {
                types: &types,
                of_the_slot: &own,
            };
            let added = s.changes.as_ref().and_then(|changes| {
                Closure::new().ask(
                    &budget,
                    start,
                    |v| {
                        let mut adds = SlotAdds::default();
                        // The receivers of `by_receiver` are the changes `Change::of` knows.
                        let known = (changes.by_receiver.get(&v).into_iter().flatten())
                            .filter_map(|inst| Some((inst, Change::of(&inst.kind)?.1)));
                        for (inst, change) in known {
                            let at = line(inst.span.start);
                            for &k in kinds {
                                let Some((first, second)) = k.added(&change, &operands) else {
                                    continue;
                                };
                                if k != Container::Map {
                                    if let Some(v) = value_of(&first, at) {
                                        adds.add(SlotPart::Items, v);
                                    }
                                    continue;
                                }
                                // A change that inserts a key other than a literal subscript
                                // store adds keys the candidate cannot list, whatever its value.
                                let inserts = !matches!(first, Elem::Empty);
                                let key = match &inst.kind {
                                    InstKind::SubscriptStore {
                                        key_const: Some(key),
                                        ..
                                    } => Some(key),
                                    _ => None,
                                };
                                if inserts && key.is_none() {
                                    adds.other_keys = true;
                                }
                                let Some(value) = value_of(&second, at) else {
                                    // `setdefault(k)` stores `None`, a value heki does not type.
                                    if inserts {
                                        adds.add(SlotPart::Values, SlotValue::Open);
                                    }
                                    continue;
                                };
                                if let Some(key) = key {
                                    adds.add(SlotPart::Key(key.clone()), value.clone());
                                }
                                adds.add(SlotPart::Values, value);
                            }
                        }
                        adds
                    },
                    |v, out| out.extend(changes.aliased_by.get(&v).into_iter().flatten()),
                )
            });
            added.open_means(Rc::new(open_adds()))
        };
        // The items heki types for a container bound to an attribute: those of a list, set,
        // tuple or frozenset, and the values of a dict, also under the literal keys of a dict
        // display. A value of no type heki knows adds what heki cannot type; one heki knows as
        // no container holds no items.
        let typed_items = |value: VarId, at: u32| -> SlotAdds {
            let members = types.ty(value).map(Ty::members).unwrap_or_default();
            if members.is_empty() {
                return open_adds();
            }
            let mut adds = SlotAdds::default();
            for o in members {
                let kind = Container::of_class(&o.class);
                if kind != Some(Container::Map) {
                    if kind.is_none()
                        && !matches!(&*o.class, "builtins.tuple" | "builtins.frozenset")
                    {
                        continue;
                    }
                    if let Some(v) = value_of(&o.args.item(), at) {
                        adds.add(SlotPart::Items, v);
                    }
                    continue;
                }
                let Args::Map(_, values) = &o.args else {
                    return open_adds();
                };
                let Some(v) = value_of(values, at) else {
                    continue;
                };
                adds.add(SlotPart::Values, v);
                let display = s.shape.inst(s.shape.copy_root(value));
                let Some(InstKind::DictLiteral { entries, .. }) = display.map(|i| &i.kind) else {
                    adds.other_keys = true;
                    continue;
                };
                for entry in entries {
                    let heki_ir::DictEntry::KeyValue { key, value } = entry else {
                        adds.other_keys = true;
                        continue;
                    };
                    let Some(key) = s.shape.str_const(s.shape.copy_root(*key)) else {
                        adds.other_keys = true;
                        continue;
                    };
                    let v = value_of(&types.operand_item(*value), at).unwrap_or(SlotValue::Open);
                    adds.add(SlotPart::Key(key.to_owned()), v);
                }
            }
            adds
        };
        // What a container bound to the attribute holds. A display: its items, and what the
        // function's changes of the same object add, before or after the binding (`items = []`,
        // `items.append(a)`, `self.items = items`); the inference gives an empty display the
        // declared type (`list[Any]`), not its items. A parameter: the items its declared type
        // gives (what the callers may pass, open for `Any` or no annotation) and what the
        // function's changes add. Another value: the items heki types.
        let bound_adds = |value: VarId, at: u32, holders: &[String], attr: &str| -> SlotAdds {
            let root = s.shape.copy_root(value);
            let display = s.shape.inst(root).and_then(|i| match &i.kind {
                InstKind::AllocBuiltin { elems, .. } => Some(elems.is_empty()),
                InstKind::DictLiteral { entries, .. } => Some(entries.is_empty()),
                _ => None,
            });
            let parameter = (s.f.params.iter()).any(|p| p.var == root);
            if display.is_none() && !parameter {
                return typed_items(value, at);
            }
            let mut adds = match display {
                Some(true) => SlotAdds::default(),
                Some(false) | None => typed_items(value, at),
            };
            adds.join(&changes_add(root, &kinds_of(root), holders, attr));
            adds
        };
        for (inst, obj, attr, value) in assigned {
            let holders = holders_of(obj);
            let adds = bound_adds(value, line(inst.span.start), &holders, attr);
            add_to(&holders, attr, &adds);
        }
        if let Some(class) = class_body {
            let holders = [class];
            for (inst, name, value) in defaults {
                let adds = bound_adds(value, line(inst.span.start), &holders, name);
                add_to(&holders, name, &adds);
            }
        }
        for (load, obj, attr) in loads {
            let holders = holders_of(obj);
            if holders.is_empty() {
                continue;
            }
            let added = changes_add(load.dst, &kinds_of(load.dst), &holders, attr);
            add_to(&holders, attr, &added);
        }
    }
    crate::slots::bounded(out, &other_keys)
}

/// Whether a constructor heki does not see may build the instances of the project class `class`
/// and bind its attributes: along the MRO, before the first class of the project that defines
/// `__init__`, a class with a generated constructor (a dataclass, a class a transform of the
/// project builds: [`super::ClassDecl::init_fields`]), a decorator or a metaclass of its own ([`super::ClassDecl::custom_metaclass`]),
/// or a class outside the project (a library model base).
fn built_elsewhere(project: &ProjectDecls, class: &str) -> bool {
    for c in project.mro_of(class) {
        if super::PLAIN_BASES.contains(&c.as_str()) {
            continue;
        }
        project.read(|k| k.note(KeyKind::ClassFact, &c));
        let Some(d) = project.class_decl(&c) else {
            return true;
        };
        if d.members.contains("__init__") {
            return false;
        }
        // A class a transform may build has one only when the project applies one.
        let generated = (d.init_fields.as_deref()).is_some_and(|f| {
            f.by != super::fields::Generated::Transform || project.built.contains_key(&c)
        });
        if generated || d.custom_metaclass || !d.decorators.is_empty() {
            return true;
        }
    }
    false
}

/// The operand types of the changes into one slot, where an item read out of that same slot adds
/// nothing: the slot's join already holds it.
struct SlotOperands<'a> {
    types: &'a Inferred,
    of_the_slot: &'a dyn Fn(VarId) -> bool,
}

impl crate::types::Operands for SlotOperands<'_> {
    fn operand_item(&self, v: VarId) -> crate::types::Elem {
        match (self.of_the_slot)(v) {
            true => crate::types::Elem::Empty,
            false => self.types.item_type(v),
        }
    }

    // An item of the slot is no container whose items or entries the slot takes.
    fn operand_items(&self, v: VarId) -> crate::types::Elem {
        crate::types::items_of(self.types.item_type(v))
    }

    fn operand_entries(&self, v: VarId) -> (crate::types::Elem, crate::types::Elem) {
        crate::types::entries_of(self.types.item_type(v))
    }
}

/// What a container heki cannot type adds to a slot: every part open, keys past the literal ones.
fn open_adds() -> crate::slots::SlotAdds {
    use crate::slots::{SlotAdds, SlotPart, SlotValue};
    let mut open = SlotAdds::default();
    open.add(SlotPart::Items, SlotValue::Open);
    open.add(SlotPart::Values, SlotValue::Open);
    open.other_keys = true;
    open
}
