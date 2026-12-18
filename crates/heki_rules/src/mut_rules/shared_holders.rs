//! The attributes of project classes that may hold one container at once. A container a typed
//! field holds (`self.abbrs`), handed to the constructor of a project class whose `__init__`
//! binds an attribute to that parameter as passed ([`heki_effect::ClassDecl::init_params`]), is
//! then held by both attributes: a change in place through one of them is a change of the
//! other's ([`super::target_hits`]). Built once per state of the index from the construction
//! sites of its summaries.

use crate::CheckContext;
use heki_effect::{BoundCallee, CallSite, CallTarget, ProjectDecls};
use rustc_hash::FxHashMap;

/// An attribute holding a container that another attribute may hold too.
struct Holder {
    /// The class (fqn) and the attribute.
    class: String,
    attr: String,
    /// The objects typed with `class` hold the container (a field handed on), so one of a
    /// subclass or of a base may be the holder. Otherwise only the instances a construction
    /// makes of exactly `class` hold it.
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

/// The holders of shared containers ([`Holder`]), by class and attribute.
#[derive(Default)]
pub(crate) struct SharedHolders {
    holders: Vec<Holder>,
    index: FxHashMap<(String, String), usize>,
    /// The holders of each attribute name.
    by_attr: FxHashMap<String, Vec<usize>>,
}

impl SharedHolders {
    /// The table of the construction sites of every summary of the index.
    pub(crate) fn new(cx: &CheckContext<'_>) -> Self {
        let mut table = Self::default();
        let sites = (cx.index.files.values()).flat_map(|f| &f.call_sites);
        for site in sites {
            let (Some(made), CallTarget::Project(callees)) = (&site.constructs, &site.target)
            else {
                continue;
            };
            for bound in callees {
                for (field, holder, made, attr) in handed(cx.decls, made, bound) {
                    let from = table.holder(&field.0, &field.1, true);
                    let to = table.holder(&made, attr, false);
                    table.hand(from, to, !once_per_holder(site, holder));
                }
            }
        }
        table
    }

    /// The index of the holder `attr` of `class`, added when new.
    fn holder(&mut self, class: &str, attr: &str, typed: bool) -> usize {
        let key = (class.to_owned(), attr.to_owned());
        let next = self.holders.len();
        let id = *self.index.entry(key).or_insert(next);
        if id == next {
            self.holders.push(Holder {
                class: class.to_owned(),
                attr: attr.to_owned(),
                typed,
                several: false,
                from: Vec::new(),
                to: Vec::new(),
            });
            self.by_attr.entry(attr.to_owned()).or_default().push(id);
        }
        self.holders[id].typed |= typed;
        id
    }

    /// Record that a construction hands the container of `from` to `to`, `several` times for
    /// one object holding `from`.
    fn hand(&mut self, from: usize, to: usize, several: bool) {
        if from == to {
            self.holders[to].several = true;
            return;
        }
        self.holders[to].several |= several;
        if !self.holders[to].from.contains(&from) {
            self.holders[to].from.push(from);
            self.holders[from].to.push(to);
        }
    }

    /// The other attributes, as `(class, attr)`, that may hold the container the attribute
    /// `attr` of an object of class `class` holds: those whose container is handed to it, those
    /// it hands its container to (unless the object is `setting_up` its container, before it
    /// hands it on), and those handed the same container as it; the attribute itself when
    /// several objects of its class may hold one container. A construction handing on a
    /// container that was itself handed in is not followed further.
    pub(crate) fn others<'s>(
        &'s self,
        decls: &ProjectDecls,
        class: &str,
        attr: &str,
        setting_up: impl Fn() -> bool,
    ) -> Vec<(&'s str, &'s str)> {
        let Some(ids) = self.by_attr.get(attr) else {
            return Vec::new();
        };
        let mut out: Vec<usize> = Vec::new();
        let holding = ids
            .iter()
            .map(|&id| (id, &self.holders[id]))
            .filter(|(_, h)| {
                decls.derives_from(&h.class, class)
                    || h.typed && decls.derives_from(class, &h.class)
            });
        for (id, h) in holding {
            if h.several {
                out.push(id);
            }
            if !h.to.is_empty() && !setting_up() {
                out.extend(&h.to);
            }
            for &from in &h.from {
                out.push(from);
                out.extend(self.holders[from].to.iter().filter(|&&m| m != id));
            }
        }
        out.sort_unstable();
        out.dedup();
        (out.into_iter())
            .map(|i| {
                (
                    self.holders[i].class.as_str(),
                    self.holders[i].attr.as_str(),
                )
            })
            .collect()
    }
}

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
