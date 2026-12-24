//! Which attributes a write is charged to: the attribute a property's getter hands out where
//! the property's value is changed in place, and what a property's setter or deleter stores
//! where the property is assigned or deleted.

use super::{Hit, WriteSiteView, target_hits_view};
use crate::CheckContext;
use crate::mut_rules::ContractTarget;
use heki_effect::{Accessor, EntryKey, FuncKey, ProjectDecls, TypedFieldWriteSite, WriteKind};
use rustc_hash::{FxHashMap, FxHashSet};
use std::borrow::Cow;
use std::cell::RefCell;
use std::rc::Rc;

/// The write `site` of `function` as the ownership attribution charges it ([`attributed`]), and
/// the targets it hits.
pub(crate) fn write_hits<'s, 't, 'h>(
    cx: &CheckContext<'h>,
    function: &FuncKey,
    targets: &'t [ContractTarget],
    site: &'s TypedFieldWriteSite,
) -> (Cow<'s, TypedFieldWriteSite>, Vec<Hit<'t, 'h>>) {
    match attributed(cx.decls, function, site) {
        Some(site) => {
            let hits = target_hits_view(cx, function, targets, &WriteSiteView::of_own(&site));
            (site, hits)
        }
        None => (Cow::Borrowed(site), Vec::new()),
    }
}

/// The write the ownership attribution charges `site` to. A property is no attribute. Where a
/// function changes in place what a property returns, its summary already charges the attribute
/// of `self` the getter hands out, wherever every read runs that getter; a site that still names
/// the property is a write heki cannot tie to an attribute (an abstract getter, a computed
/// value, a generator, a read some class answers otherwise), which no target and no inventory
/// takes (`None`). A helper that never sees the class records the attribute path alone, and its
/// caller ties it to the class it hands over: there the attribute the getter hands out, or
/// whose entry it hands out ([`ProjectDecls::property_hands_out`]), is the one written, or
/// none. The site itself stays for every other rule (`MUT120` judges the property). Rebinding a
/// property stays the property's, beside what its setter writes ([`AccessorWrites`]), and so does a
/// helper's write on a property with a setter, which may be such a rebinding. The getters
/// are those the code of `function` may run ([`ProjectDecls::asker_of`]): a test subclass
/// overriding the property changes no production write.
fn attributed<'s>(
    decls: &ProjectDecls,
    function: &FuncKey,
    site: &'s TypedFieldWriteSite,
) -> Option<Cow<'s, TypedFieldWriteSite>> {
    let attr = write_attribute(decls, function, &site.class_qualname, &site.attr, site.kind)?;
    if attr == site.attr {
        return Some(Cow::Borrowed(site));
    }
    Some(Cow::Owned(TypedFieldWriteSite {
        attr: attr.to_owned(),
        ..site.clone()
    }))
}

/// The attribute to charge before matching a write, including an entry a helper writes
/// through a getter on a receiver whose class only its caller knows.
pub(crate) fn write_attribute<'s>(
    decls: &'s ProjectDecls,
    function: &FuncKey,
    class: &str,
    attr: &'s str,
    kind: WriteKind,
) -> Option<&'s str> {
    let read = (!kind.rebinds())
        .then(|| {
            let asker = decls.asker_of(function);
            decls.property_hands_out(class, attr, asker)
        })
        .flatten();
    let Some((getter, handed)) = read else {
        return Some(attr);
    };
    let helper = kind.through_helper();
    if helper && !getter.is_property {
        return Some(attr);
    }
    handed.filter(|_| helper)
}

/// The property whose accessor the write `site` of `function` runs, and which: the setter for an
/// assignment (`setattr` too), the deleter for a deletion. An item of `__dict__` runs neither.
pub(crate) fn accessor_run(
    decls: &ProjectDecls,
    function: &FuncKey,
    site: &WriteSiteView<'_>,
) -> Option<(FuncKey, Accessor)> {
    let accessor = match site.kind {
        WriteKind::DirectAttr | WriteKind::SetAttr => Accessor::Setter,
        WriteKind::AttrDelete => Accessor::Deleter,
        _ => return None,
    };
    let member = (site.class_qualname, site.attr);
    let property = decls.accessor(member, accessor, decls.asker_of(function))?;
    Some((property, accessor))
}

/// What the accessors run write in their own bodies on the object they run on, by the class of
/// that object: each write that hits a target of one contract, with the targets it hits that the
/// accessor's own body answers for, by index. Matched once, not at each write of a property.
#[derive(Default)]
pub(crate) struct AccessorWrites(RefCell<FxHashMap<(String, FuncKey, Accessor), Rc<Made>>>);

type Made = [(TypedFieldWriteSite, Vec<usize>)];

impl AccessorWrites {
    /// The writes of the accessor `run` on an object of `class`. A target the contract judges
    /// the write by in the accessor's own body (`judged`, of those it hits there) is left to the
    /// report there. A key the body takes from the value assigned is one heki cannot tell.
    pub(crate) fn of(
        &self,
        cx: &CheckContext<'_>,
        (class, run): (&str, &(FuncKey, Accessor)),
        targets: &[ContractTarget],
        judged: impl Fn(&ContractTarget) -> bool,
    ) -> Rc<Made> {
        let key = (class.to_owned(), run.0.clone(), run.1);
        // A key heki cannot tell may be that of any entry.
        let hits = |w: &TypedFieldWriteSite| -> Vec<usize> {
            let (_, hits) = write_hits(cx, &run.0, targets, w);
            let entry =
                |t: &ContractTarget| t.key.is_some() && t.matches(&w.class_qualname, &w.attr);
            let any = (0..targets.len())
                .filter(|at| w.key_from != EntryKey::Written && entry(&targets[*at]));
            hits.iter().map(|(at, ..)| *at).chain(any).collect()
        };
        let find = || {
            let mut seen = FxHashSet::default();
            (cx.index.summary(&run.0).into_iter())
                .flat_map(|s| &s.typed_field_write_sites.own)
                .filter(|w| w.accessor == Some(run.1) && w.via_chain.is_empty())
                .filter(|w| w.obj_params & 1 != 0)
                .filter_map(|w| {
                    let mut on_object = w.clone();
                    class.clone_into(&mut on_object.class_qualname);
                    if let EntryKey::Param(_) = w.key_from {
                        on_object.key_from = EntryKey::Unknown;
                    }
                    let (mut answered, mut left) = (hits(w), hits(&on_object));
                    answered.retain(|at| judged(&targets[*at]));
                    left.retain(|at| !answered.contains(at));
                    // Writes of one attribute that hit the same targets are one report.
                    let unknown = on_object.key_from == EntryKey::Unknown;
                    let new =
                        !left.is_empty() && seen.insert((&w.attr, w.kind.rebinds(), unknown, left));
                    new.then_some((on_object, answered))
                })
                .collect()
        };
        Rc::clone(self.0.borrow_mut().entry(key).or_insert_with(find))
    }
}
