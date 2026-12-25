//! The attributes of project classes that may hold one container at once. A container a typed
//! field holds (`self.abbrs`), handed to the constructor of a project class whose `__init__`
//! binds an attribute to that parameter as passed ([`heki_effect::ClassDecl::init_params`]), is
//! then held by both attributes: a change in place through one of them is a change of the
//! other's ([`super::target_hits`]). Built once per state of the index from the construction
//! sites of its summaries.

use crate::CheckContext;
use heki_effect::{BoundCallee, CallSite, CallTarget, ProjectDecls};
use rustc_hash::FxHashMap;
use std::collections::{BTreeMap, BTreeSet};

/// An attribute, as `(class, attr)`.
type Member = (String, String);

/// An attribute holding a container that another attribute may hold too.
struct Holder {
    /// The class (fqn) and the attribute.
    class: String,
    attr: String,
    /// The objects typed with `class` hold the container (a field handed on), so one of a
    /// subclass or of a base may be the holder. Otherwise only the instances a construction
    /// makes of `class` or a subclass hold it.
    typed: bool,
    /// Several objects of the class may hold one container: a construction that may run more
    /// than once for one object handing its field on binds it, or an object of the class hands
    /// its own field to the constructor of the class.
    several: bool,
    /// The holders whose container a construction hands to this one, and those this one's
    /// container is handed to (by index).
    from: Vec<usize>,
    to: Vec<usize>,
}

/// What the construction sites say of one holder, by the names of the others.
#[derive(Default)]
struct Found {
    typed: bool,
    several: bool,
    from: BTreeSet<Member>,
    to: BTreeSet<Member>,
}

/// The holders of shared containers ([`Holder`]), indexed in the order of their class and
/// attribute names, so that the table of a state does not depend on the order its summaries
/// are read in.
#[derive(Default)]
pub(crate) struct SharedHolders {
    holders: Vec<Holder>,
    index: FxHashMap<Member, usize>,
    /// The holders of each attribute by every class their objects are instances of: their class
    /// and its project bases.
    by_base: FxHashMap<Member, Vec<usize>>,
    /// The holders of each attribute name.
    by_attr: FxHashMap<String, Vec<usize>>,
}

impl SharedHolders {
    /// The table of the construction sites of every summary of the index.
    pub(crate) fn new(cx: &CheckContext<'_>) -> Self {
        let decls = cx.decls;
        let mut found: BTreeMap<Member, Found> = BTreeMap::new();
        let sites = (cx.index.files().values()).flat_map(|f| &f.call_sites);
        for site in sites {
            let (Some(made), CallTarget::Project(callees)) = (&site.constructs, &site.target)
            else {
                continue;
            };
            for bound in callees {
                for (field, holder, made, attr) in handed(decls, made, bound) {
                    let from = (decls.canonical(&field.0), field.1.clone());
                    let to = (decls.canonical(&made), attr.to_owned());
                    found.entry(from.clone()).or_default().typed = true;
                    let several = !once_per_holder(site, holder);
                    let handed_to = found.entry(to.clone()).or_default();
                    if from == to {
                        handed_to.several = true;
                        continue;
                    }
                    handed_to.several |= several;
                    handed_to.from.insert(from.clone());
                    found.entry(from).or_default().to.insert(to);
                }
            }
        }
        let index: FxHashMap<Member, usize> = (found.keys().cloned().enumerate())
            .map(|(i, member)| (member, i))
            .collect();
        let ids = |members: BTreeSet<Member>| members.iter().map(|m| index[m]).collect();
        let holders: Vec<Holder> = (found.into_iter())
            .map(|((class, attr), f)| Holder {
                class,
                attr,
                typed: f.typed,
                several: f.several,
                from: ids(f.from),
                to: ids(f.to),
            })
            .collect();
        let mut by_base: FxHashMap<Member, Vec<usize>> = FxHashMap::default();
        let mut by_attr: FxHashMap<String, Vec<usize>> = FxHashMap::default();
        for (id, h) in holders.iter().enumerate() {
            let bases = std::iter::once(h.class.clone()).chain(decls.ancestors_of(&h.class));
            for base in bases {
                by_base.entry((base, h.attr.clone())).or_default().push(id);
            }
            by_attr.entry(h.attr.clone()).or_default().push(id);
        }
        Self {
            holders,
            index,
            by_base,
            by_attr,
        }
    }

    /// The class and the attribute of the holder `id`.
    pub(crate) fn member(&self, id: usize) -> (&str, &str) {
        let h = &self.holders[id];
        (&h.class, &h.attr)
    }

    /// The other holders (by index, in the order of their names, possibly more than once) that
    /// may hold the container the attribute `attr` of an object of class `class` holds: those
    /// whose container is handed to it, those it hands its container to (unless the object is
    /// `setting_up` its container, before it hands it on), and those handed the same container
    /// as it; the attribute itself when several objects of its class may hold one container. A
    /// construction handing on a container that was itself handed in is not followed further.
    pub(crate) fn others(
        &self,
        decls: &ProjectDecls,
        class: &str,
        attr: &str,
        setting_up: impl Fn() -> bool,
    ) -> Vec<usize> {
        if !self.by_attr.contains_key(attr) {
            return Vec::new();
        }
        let class = decls.canonical(class);
        let below = (self.by_base.get(&(class.clone(), attr.to_owned())))
            .into_iter()
            .flatten()
            .copied();
        let above = (decls.ancestors_of(&class).into_iter())
            .filter_map(|base| self.index.get(&(base, attr.to_owned())).copied())
            .filter(|&id| self.holders[id].typed);
        let holding: Vec<usize> = below.chain(above).collect();
        let mut out: Vec<usize> = Vec::new();
        // The holders handing their container to one of `holding`, with how many of them.
        let mut handing: BTreeMap<usize, (usize, usize)> = BTreeMap::new();
        for &id in &holding {
            let h = &self.holders[id];
            if h.several {
                out.push(id);
            }
            if !h.to.is_empty() && !setting_up() {
                out.extend(&h.to);
            }
            for &from in &h.from {
                handing.entry(from).or_insert((id, 0)).1 += 1;
            }
        }
        // The others handed the same container: each holder's recipients once. One the object
        // may be is no other unless another of `holding` is handed the container too.
        for (from, (id, count)) in handing {
            out.push(from);
            let to = self.holders[from].to.iter().copied();
            out.extend(to.filter(|&m| count > 1 || m != id));
        }
        out
    }

    /// The attribute names whose holders differ from those of `before`: of a holder in one table
    /// only or linked otherwise, of the holders it is linked to in either table, and of those
    /// handed the same container as it.
    pub(crate) fn attrs_moved_from(&self, before: &Self) -> BTreeSet<String> {
        let mut out = BTreeSet::new();
        for (table, other) in [(self, before), (before, self)] {
            for (id, h) in table.holders.iter().enumerate() {
                let member = (h.class.clone(), h.attr.clone());
                let kept =
                    (other.index.get(&member)).is_some_and(|&o| table.view(id) == other.view(o));
                if !kept {
                    table.linked_attrs(id, &mut out);
                }
            }
        }
        out
    }

    /// The holder `id` with its links by name, to compare holders across tables.
    fn view(&self, id: usize) -> (bool, bool, Named<'_>, Named<'_>) {
        let h = &self.holders[id];
        let names = |ids: &[usize]| ids.iter().map(|&i| self.member(i)).collect();
        (h.typed, h.several, names(&h.from), names(&h.to))
    }

    /// The attribute names of the holder `id`, of those it is linked to, and of those handed the
    /// same container as it.
    fn linked_attrs(&self, id: usize, out: &mut BTreeSet<String>) {
        let h = &self.holders[id];
        out.insert(h.attr.clone());
        for &from in &h.from {
            out.insert(self.holders[from].attr.clone());
            out.extend((self.holders[from].to.iter()).map(|&m| self.holders[m].attr.clone()));
        }
        out.extend((h.to.iter()).map(|&m| self.holders[m].attr.clone()));
    }
}

/// Holders by class and attribute name.
type Named<'a> = Vec<(&'a str, &'a str)>;

/// What the construction of `made` running the `__init__` of `bound` hands on: each typed
/// field an argument is, with the caller parameters its holder may be, bound as passed to an
/// attribute of the instance ([`heki_effect::ClassDecl::init_params`]), with the class of the
/// instance (the class of a subclass's `__init__` a call through a class object may run).
fn handed<'b>(
    decls: &'b ProjectDecls,
    made: &str,
    bound: &'b BoundCallee,
) -> Vec<(&'b (String, String), u64, String, &'b str)> {
    let callee = &bound.callee;
    let decl = (callee.qualname.strip_suffix(".__init__"))
        .map(|class| format!("{}.{class}", callee.module))
        .and_then(|owner| Some((decls.class_decl(&owner)?, owner)));
    // A construction running no project `__init__` binds nothing here.
    let (params, owner) = decl.map_or((&[][..], String::new()), |(d, o)| (&d.init_params[..], o));
    let made = if decls.derives_from(&owner, made) {
        owner
    } else {
        made.to_owned()
    };
    (params.iter())
        .filter_map(|(attr, at)| {
            let arg = bound.params.get(usize::from(*at))?;
            let field = arg.rare().typed_field.as_ref()?;
            Some((field, arg.rare().typed_field_holder, made.clone(), &**attr))
        })
        .collect()
}

/// Whether the construction `site` runs once for each object holding the field it hands on:
/// in the `__init__` of that object (`holder` is its own `self` alone), outside every loop.
fn once_per_holder(site: &CallSite, holder: u64) -> bool {
    holder == 1
        && site.loop_depth == 0
        && (site.caller.qualname.rsplit('.').next()) == Some("__init__")
}
