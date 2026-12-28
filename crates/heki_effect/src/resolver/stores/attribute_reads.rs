//! The type of an attribute by what the project's code stores in it
//! ([`ProjectDecls::member_type`]), through the stores of `__init__` that bind an attribute of an
//! object of another module (`self.symbols = facts.symbols`). The module storing it sees the
//! signatures of that module, not what its attributes hold ([`super::record`]), so its
//! declarations keep the read ([`AttrStore::Reads`]), which the completed declarations type.

use super::{Classifier, Stored, join_added, keeps_in_place};
use crate::resolver::binding::own_param;
use crate::resolver::{
    Asker, AttrStore, KeptAnswers, KeyKind, MemberRead, ProjectDecls, StoreTarget,
};
use crate::types::{Added, Args, Container, Elem, Obj, Opening, Ty};
use heki_ir::walk::{Budget, Closure, Greatest, Join};
use heki_ir::{InstKind, VarId};
use serde::{Deserialize, Serialize};
use std::cell::RefCell;
use std::rc::Rc;

/// A read of the attribute `attr` on an instance of the project class `class`, as the module
/// names it.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct AttributeRead {
    pub class: String,
    pub attr: String,
    /// How the annotation of the object reads the class ([`Opening::Attributes`]): only the
    /// completed declarations tell whether another object may stand there.
    pub named: Option<Opening>,
    /// The object is a parameter of the function reading it. What another read or a call gives
    /// (`self.holder.client`) may be another object than its type says.
    pub on_param: bool,
}

/// What reads give, joined, and why one of them may find another value where it stands.
type Given = (Stored, Greatest<Opening>);

/// The answers of [`ProjectDecls::stored_attr_type`] so far, by class and attribute, and of
/// [`ProjectDecls::given`], by read.
#[derive(Debug, Default)]
pub(in crate::resolver) struct AttrJoins {
    types: KeptAnswers<(String, String), Option<Ty>>,
    given: KeptAnswers<AttributeRead, Given>,
}

/// The items of `container` that a subscript or a loop over its values gives, `None` where it is
/// no container.
fn items_of(container: &Obj) -> Option<&[Elem]> {
    match &container.args {
        Args::Items(item) | Args::Map(_, item) => Some(std::slice::from_ref(item)),
        Args::Tuple(items) => Some(items),
        _ => Container::of_class(&container.class).map(|_| &[][..]),
    }
}

impl AttrStore {
    /// Whether every instance has the attribute from a store of its `__init__`.
    pub(in crate::resolver) fn is_established(&self) -> bool {
        matches!(self, AttrStore::Established(_) | AttrStore::Reads(_))
    }
}

impl Classifier<'_, '_> {
    /// The read of an attribute of a project class's instance that gives `value`. A receiver
    /// typed as one candidate may be another object, whose attribute says nothing.
    pub(super) fn attribute_read(&self, value: VarId) -> Option<AttributeRead> {
        let shape = &self.s.shape;
        let read = shape.inst(shape.copy_root(value))?;
        let InstKind::AttrLoad { obj, attr, .. } = &read.kind else {
            return None;
        };
        let Ty::Inst(on) = self.types.ty(*obj)? else {
            return None;
        };
        let project = self.cx.project;
        let one_class = matches!(on.open, None | Some(Opening::Attributes(_))) && !on.unlocked;
        let certain = one_class && project.is_project_class(&project.canonical(&on.class));
        certain.then(|| AttributeRead {
            class: on.class.clone(),
            attr: attr.clone(),
            named: on.open,
            on_param: own_param(self.s.f, shape.copy_root(*obj)).is_some(),
        })
    }
}

impl ProjectDecls {
    /// The join of what the project's code stores in `attr` of the instances of the classes
    /// whose code may store into an instance of `class` ([`Self::instance_family`],
    /// [`Self::join_stores`]), and of what the reads give that those stores bind
    /// ([`Self::given`]). The answer is kept for the life of the indexes, as
    /// [`Self::class_str_constant`]'s.
    pub(in crate::resolver) fn stored_attr_type(&self, class: &str, attr: &str) -> Option<Ty> {
        let class = self.canonical(class);
        let key = (class.clone(), attr.to_owned());
        self.kept(&self.attr_joins.types, key, || {
            let mut reads = Vec::new();
            let family = self.instance_family(&class);
            let own = self.join_stores(&family, attr, Asker::Tests, &mut reads);
            let mut out = (own, Greatest::default());
            for read in reads {
                out.join(&self.given(read));
            }
            let (stored, Greatest(open)) = out;
            let stored = stored.type_of()?.opened_as(open);
            Some(self.past_class_values(&class, attr, stored))
        })
    }

    /// `stored`, what the stores into the instances bind to `attr`, as a read on an instance of the
    /// canonical project class `class` finds it: one candidate ([`Opening::ClassValue`]) where an
    /// instance of the class or of a subclass may hold no value of its own and finds one of
    /// another class in a class body (`client = Offline()`, `if live: self.client = Client()` in
    /// `__init__`). Only the completed declarations tell what a construction binds.
    fn past_class_values(&self, class: &str, attr: &str, stored: Ty) -> Ty {
        if !(self.split_module(class)).is_some_and(|(module, _)| module.completed) {
            return stored;
        }
        let subclasses = self.subclasses_of(class, Asker::Tests);
        (std::iter::once(class.to_owned()).chain(subclasses)).fold(stored, |stored, instance| {
            self.past_class_value(&instance, attr, stored)
        })
    }

    /// [`Self::past_class_values`] of an instance of exactly the project class `instance`. The
    /// first class along the MRO whose body binds the name decides. A constant there is no value a
    /// call runs through, nor is the field specifier of a library, and an instance of a class of
    /// `stored` runs what the call reaches anyway. Of two containers only the items differ
    /// (`clients = [Offline()]`).
    fn past_class_value(&self, instance: &str, attr: &str, stored: Ty) -> Ty {
        let mro = self.mro(instance);
        let Some(decl) = mro.iter().find_map(|c| {
            self.read(|k| k.note(KeyKind::ClassFact, c));
            self.class(c).filter(|d| d.body_binds(attr))
        }) else {
            return stored;
        };
        let named = decl.named_attrs.get(attr);
        let made = named.and_then(|n| n.body_call.as_deref());
        let items = || (named.into_iter().flat_map(|n| &n.body_items)).map(|item| &**item);
        let is_display =
            items().next().is_some() || made.is_some_and(|c| Container::of_class(c).is_some());
        let of_project = |c: &str| self.is_project_class(&self.canonical(c));
        let is_value = is_display || decl.code_attrs.contains(attr) || made.is_some_and(of_project);
        let one_of = |held: &Ty, class: &str| {
            !class.is_empty() && (held.members().iter()).any(|o| self.derives_from(class, &o.class))
        };
        let stored_items: Vec<&[Elem]> = stored.members().iter().filter_map(items_of).collect();
        let held = |item: &str| {
            let of_item = |held: &Elem| matches!(held, Elem::Of(t) if one_of(t, item));
            stored_items.iter().copied().flatten().any(of_item)
        };
        let of_containers = is_display && !stored_items.is_empty();
        let covered = match of_containers {
            true => items().all(held),
            false => made.is_some_and(|class| one_of(&stored, class)),
        };
        let keeps_own = || {
            self.binds_once_built(instance, attr)
                && !self.attr_deleted_untyped(attr)
                && !mro.iter().any(|c| self.attr_deleted(c, attr))
        };
        if !is_value || covered || keeps_own() {
            return stored;
        }
        let marked = |t: &Ty| t.clone().opened_as(Some(Opening::ClassValue));
        match of_containers {
            true => stored.map_items(None, |_, item, _| marked(item)),
            false => marked(&stored),
        }
    }

    /// What `start` gives, joined with what the reads give that the stores of its attribute bind
    /// in turn, however they go round (`self.root = parent.root`). A walk answers every read it
    /// meets, and the next one takes the answers: whichever attribute of a chain is asked for
    /// first, each read is followed once. Each answer is kept with all that its walk read of the
    /// declarations.
    fn given<'s>(&'s self, start: &'s AttributeRead) -> Given {
        let closure: Closure<&AttributeRead, Given> = Closure::new();
        // Unmetered: the walk ends, visiting every read of the project's stores once.
        let budget = Budget::unmetered("heki_effect::resolver::stores::attribute_reads");
        let (met, more) = (RefCell::new(Vec::new()), RefCell::new(Vec::new()));
        let own = |read: &'s AttributeRead| {
            self.known(&self.attr_joins.given, read).unwrap_or_else(|| {
                met.borrow_mut().push(read);
                let stored = self.read_gives(read, &mut more.borrow_mut());
                (stored, Greatest(self.read_opening(read)))
            })
        };
        let next = |_, out: &mut Vec<_>| out.append(&mut more.borrow_mut());
        let ask = |read| {
            let answer = closure.ask(&budget, read, own, next);
            answer.open_means(Rc::new((Stored::Open, Greatest::default())))
        };
        let (given, reads) = self.reads_of(|| ask(start));
        let reads = self.replayed(reads);
        for read in met.take() {
            let given = (*ask(read)).clone();
            (self.attr_joins.given).keep(read.clone(), given, reads.clone());
        }
        (*given).clone()
    }

    /// Why `read` may find another value than [`Self::read_gives`] tells, as the read of the
    /// attribute itself is judged.
    fn read_opening(&self, read: &AttributeRead) -> Option<Opening> {
        let (class, attr) = (&self.canonical(&read.class), &read.attr);
        let certain = read.on_param
            && !self.read_may_find_unstored(class, attr)
            && self.found_alike_on_paths(class, attr, None);
        match certain {
            true => self.opened_read(&read.class, read.named?, Asker::Tests),
            false => Some(Opening::Other),
        }
    }

    /// What `read` gives: what its class declares, or what the project's code stores there, but
    /// for the stores that read another attribute in turn, which join `more`.
    fn read_gives<'s>(&'s self, read: &AttributeRead, more: &mut Vec<&'s AttributeRead>) -> Stored {
        let (class, attr) = (&self.canonical(&read.class), &read.attr);
        let t = match self.member_read(class, attr, (false, false), Asker::Tests) {
            Some(MemberRead::Declared(Some(t))) => t,
            Some(MemberRead::Container(t)) => {
                let family = self.instance_family(class);
                let held = self.join_family(&family, attr, Asker::Tests);
                t.holding_stored(held).read_from_place(None, |_| true)
            }
            Some(MemberRead::Stored | MemberRead::Through) => {
                let family = self.instance_family(class);
                match self.join_stores(&family, attr, Asker::Tests, more) {
                    // The attribute read and this one hold one container: the code of either
                    // class may put into it what the stores of the other do not tell.
                    Stored::Of(t) => {
                        self.past_class_values(class, attr, t.read_from_place(None, |_| true))
                    }
                    stored => return stored,
                }
            }
            Some(MemberRead::Declared(None)) | None => return Stored::Open,
        };
        let declared = self.declared_ty(&t);
        let bound = declared.and_then(|t| t.bind_self(Some(&Ty::inst(class))));
        bound.map_or(Stored::Open, Stored::Of)
    }

    /// The join of what the code of the project stores in `attr` of the instances of the
    /// classes of `family` (canonical, [`Self::instance_family`]): each class's stores (an
    /// annotated attribute's declared type; a bare container annotation's class, `list`, is
    /// joined only where `__init__` does not establish the attribute), and what other modules
    /// store into its instances, as far as the code `asker` names sees a store of them; `None`
    /// for none or an unknown one, and when a class's instances get attributes heki cannot name.
    pub(in crate::resolver) fn join_family(
        &self,
        family: &[String],
        attr: &str,
        asker: Asker,
    ) -> Option<Ty> {
        let mut reads = Vec::new();
        let stored = self.join_stores(family, attr, asker, &mut reads);
        stored.type_of().filter(|_| reads.is_empty())
    }

    /// [`Self::join_family`] but for the stores that bind what reading another attribute gives,
    /// which join `reads`.
    fn join_stores<'s>(
        &'s self,
        family: &[String],
        attr: &str,
        asker: Asker,
        reads: &mut Vec<&'s AttributeRead>,
    ) -> Stored {
        let reads_before = reads.len();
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
                return Stored::Open;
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
                Some(AttrStore::Reads(read)) => reads.push(read),
                Some(AttrStore::Open) => return Stored::Open,
                None => {}
            }
            // The class's instances start with a value its stores do not give unless its
            // `__init__` establishes the attribute (a dataclass's generated `__init__` binds
            // one): any value of the annotation's class.
            if let Some(bare) = declared
                && !store.is_some_and(AttrStore::is_established)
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
            return Stored::Open;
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
        if reads.len() > reads_before {
            // What the reads give is not known here, and so neither what a change leaves of it.
            // Who else holds the container is for the attribute read to say.
            if in_place || opened || changed.is_some() {
                return Stored::Open;
            }
            if out == Stored::Nothing {
                return out;
            }
        }
        let t = t.map(|t| t.read_from_place(None, handed_on));
        (t.filter(|t| !in_place || keeps_in_place(t))).map_or(Stored::Open, Stored::Of)
    }
}
