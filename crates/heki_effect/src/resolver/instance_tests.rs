//! The classes an `isinstance` test lets through, and the project classes deriving from two.

use super::{
    Asker, KeyKind, NATIVE_LOCAL, PLAIN_BASES, ProjectDecls, is_any_callable, is_unknown_base,
    of_any_class, outside_base_along, tables, unread_base,
};
use heki_ir::walk::{Budget, Metered, Visit, reach};
use heki_kb::{EffectiveEcosystemKb, StubLayers, StubTable};
use rustc_hash::{FxHashMap, FxHashSet};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::Arc;

/// The modules of the standard library whose classes but `object`, `Generic` and `NamedTuple`
/// ([`PLAIN_BASES`]) `abc.ABCMeta` or a subclass of it makes: `abc.ABC`, the `collections.abc`
/// classes and their `typing` names, the protocols, the numeric tower
/// ([`ProjectDecls::instance_test_open`]).
pub(super) const ABC_MODULES: &[&str] = &[
    "abc",
    "collections.abc",
    "numbers",
    "typing",
    "typing_extensions",
];

/// The first subclasses of a class that are instances of a tested class too
/// ([`ProjectDecls::first_subclasses_of_both`]).
pub(super) type FirstOfBoth = Option<Arc<[String]>>;

/// The key an answer that read [`Registrations::with`] notes, a name no class has.
pub(super) const REGISTRATIONS_KEY: &str = "<registrations>";

/// The classes the project registers.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub(super) struct Registrations {
    /// With `copyreg` (`ModuleDecls::copy_registrations`), `*` for one heki cannot name.
    pub(super) copied: Metered<FxHashSet<String>, tables::CopyRegistered>,
    /// With another class (`ModuleDecls::abc_registrations`), by its canonical fqn.
    pub(super) with: RegisteredWith,
}

pub(super) type RegisteredWith = Metered<FxHashMap<String, Vec<Registration>>, tables::Registered>;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub(super) struct Registration {
    /// The canonical fqn of the class registered, `*` for one heki cannot name.
    pub(super) class: String,
    /// Whether a value of the class is only tested once it is registered: the module defining
    /// it or the class it is registered with does so on every run. Another may never run.
    surely: bool,
    by: Asker,
}

impl ProjectDecls {
    /// [`Registrations::with`]. A `register` the project binds in a class is no ABC's, nor is
    /// one of what heki does not know to be a class (`atexit`, a `singledispatch` function).
    pub(super) fn registered_with(&self) -> RegisteredWith {
        let mut out: FxHashMap<String, Vec<Registration>> = FxHashMap::default();
        let read = |c: &str| self.is_project_class(c) || StubTable::embedded().holds_class(c);
        let is_class = |c: &str| read(c) || self.subclasses.contains_key(c);
        let own = |c: &String| self.binds(c, "register");
        for m in self.modules.values() {
            let defining = |c: &str| self.split_module(c).map(|(d, _)| &d.module_name);
            let here = |c: &str| defining(c) == Some(&m.module_name);
            for (receiver, classes) in &m.abc_registrations {
                let receiver = self.canonical(receiver);
                if !is_class(&receiver) || self.mro(&receiver).iter().any(own) {
                    continue;
                }
                let made = out.entry(receiver.clone()).or_default();
                for (class, always) in classes {
                    let mut class = self.canonical(class);
                    // A name of the project that is no class (a loop's variable) names none.
                    if self.in_project_module(&class) && !self.is_project_class(&class) {
                        class = "*".to_owned();
                    }
                    // Another `class` statement of the name may make a class that is not.
                    let one = (self.class(&class)).is_none_or(|d| d.other_bases.is_empty());
                    let surely = *always && one && (here(&class) || here(&receiver));
                    let by = Asker::of(m.test_module);
                    made.push(Registration { class, surely, by });
                }
            }
        }
        out.values_mut().for_each(|made| made.sort());
        Metered::new(out)
    }

    /// The classes an `isinstance` test of `class` in the code `asker` names lets through beside
    /// its subclasses, each with whether the test surely does: those registered with the class, a
    /// subclass of it, or one of those in turn, and `*` where a hook or a metaclass may pass any
    /// class. Only what the project does counts: code outside it may register with any ABC.
    pub(crate) fn passing(
        &self,
        class: &str,
        kb: &EffectiveEcosystemKb,
        asker: Asker,
    ) -> Arc<BTreeMap<String, bool>> {
        let class = &self.canonical(class);
        let find = || {
            let mut out = BTreeMap::new();
            let outside = !self.is_project_class(class) && outside_open(kb.stubs(), class);
            if !outside && !self.instance_test_open(class, kb) {
                return out.into();
            }
            self.read(|k| k.note(KeyKind::ClassFact, REGISTRATIONS_KEY));
            let any_passes = |c: &String| {
                let meta = self.class(c).and_then(|d| d.metaclass.as_ref());
                let checks = |m: &String| self.binds(m, "__instancecheck__");
                self.binds(c, "__subclasshook__")
                    || meta.is_some_and(|m| self.mro(m).iter().any(checks))
            };
            let below = self.subclasses_of(class, asker);
            if self.mro(class).iter().chain(&below).any(any_passes) {
                out.insert("*".to_owned(), false);
            }
            let with = &self.registered.with;
            let known = !self.may_reject_instances(class)
                && (self.mro(class).iter()).all(|c| self.is_project_class(c) || !unread_base(c));
            let made = with.get(class).filter(|_| known).into_iter().flatten();
            let surely: FxHashSet<_> = made.filter(|r| r.surely).map(|r| &*r.class).collect();
            let budget = Budget::unmetered("heki_effect::resolver::ProjectDecls::passing");
            let mut receivers: Vec<&String> = with.keys().collect();
            // Unmetered: the walk ends, visiting a class at most as registered and as derived.
            let _ = reach(
                &budget,
                [(class.as_str(), false)],
                |(c, _), next| {
                    let made = with.get(c).into_iter().flatten();
                    let seen = made.filter(|r| r.by == Asker::Production || r.by == asker);
                    next.extend(seen.map(|r| (r.class.as_str(), true)));
                    if !self.is_project_class(c) {
                        let may = |k: &mut &String| self.library_derives(k, c) != Some(false);
                        next.extend(receivers.extract_if(.., may).map(|k| (k.as_str(), false)));
                    }
                    let deriving = self.direct_subclasses(c, asker).iter();
                    next.extend(deriving.map(|k| (k.as_str(), false)));
                },
                |(c, registered)| {
                    if registered && !self.derives_from(c, class) {
                        out.insert(c.to_owned(), surely.contains(c));
                    }
                    Visit::<()>::Expand
                },
            );
            out.into()
        };
        self.kept(&self.kept_instances.passing, (class.clone(), asker), find)
    }

    /// Whether an `isinstance` test of `class` may fail for an instance of it: a metaclass's
    /// `__instancecheck__` or a `__subclasshook__` may say so.
    pub(crate) fn may_reject_instances(&self, class: &str) -> bool {
        self.has_custom_metaclass(class)
            || (self.mro(class).iter()).any(|c| self.binds(c, "__subclasshook__"))
    }

    /// Whether the project class `class` binds `name`, in its body or after it.
    fn binds(&self, class: &str, name: &str) -> bool {
        self.read(|k| k.note(KeyKind::ClassFact, class));
        (self.class(class)).is_some_and(|d| d.members.contains(name) || d.rebinds(name))
    }

    /// Whether `class`, or a base of it outside the project, derives from the class `base` outside
    /// the project (`dict` from `Mapping`), as the stubs list. `None` where a base they do not
    /// hold may ([`outside_base_along`]).
    pub(crate) fn library_derives(&self, class: &str, base: &str) -> Option<bool> {
        let stubs = StubTable::embedded();
        let native = NATIVE_LOCAL.contains(&base).then_some(NATIVE_LOCAL);
        let names = native.unwrap_or([base, stubs.canonical(base)]);
        // No class derives from the one of `None`.
        if self.is_project_class(base) || base == "builtins.NoneType" {
            return Some(false);
        }
        let mro = self.mro(class);
        let outside = mro.iter().filter(|c| !self.is_project_class(c));
        let outside: Vec<&str> = outside.map(|c| stubs.canonical(c)).collect();
        let may = |c: &&str| outside_base_along(stubs, c, &names);
        let surely = outside.iter().any(|c| may(c) && stubs.holds_class(c));
        (surely || !outside.iter().any(may)).then_some(surely)
    }

    /// Whether a true `isinstance` test of the project class `class` may pass for a value of a
    /// class that does not derive from it. `abc.ABCMeta` passes the classes registered with the
    /// class, which code heki does not see may register (a library, a plugin, a test), and those
    /// a `__subclasshook__` accepts. So the test is open when the metaclass of the class is
    /// `abc.ABCMeta` or derives from it, or may decide the test in code heki does not read. A
    /// class along its MRO is one outside the project [`outside_open`] says so of. Or one names a
    /// metaclass heki cannot read ([`ClassDecl::custom_metaclass`]: one it cannot resolve, a
    /// base it names no class for, unpacked keywords), or one along whose MRO a class is a class
    /// outside the project but `type` and `object` (`abc.ABCMeta` too), or a project class naming
    /// a metaclass of its own or binding `__instancecheck__` (also after its body). A metaclass
    /// that only makes instances (`__call__` of a singleton) or checks subclasses leaves the
    /// test to `type`.
    pub fn instance_test_open(&self, class: &str, kb: &EffectiveEcosystemKb) -> bool {
        let class = self.canonical(class);
        self.read(|k| k.note(KeyKind::ClassFact, &class));
        let decides = |m: &String| {
            let checks = self.binds(m, "__instancecheck__");
            let plain = matches!(
                m.as_str(),
                "type" | "builtins.type" | "object" | "builtins.object"
            );
            (self.class(m)).map_or(!plain, |d| d.custom_metaclass || checks)
        };
        let outside = |c: &str| outside_open(kb.stubs(), c);
        self.is_project_class(&class)
            && self.mro(&class).iter().any(|c| {
                self.read(|k| k.note(KeyKind::ClassFact, c));
                let Some(decl) = self.class(c) else {
                    return outside(c);
                };
                match decl.metaclass.as_deref() {
                    None => decl.custom_metaclass,
                    Some(meta) => {
                        decl.unpacks_keywords
                            || decl.bases.iter().any(|b| is_unknown_base(b))
                            || self.mro(&self.canonical(meta)).iter().any(decides)
                    }
                }
            })
    }

    /// The canonical project class `class` and its project subclasses whose instances the code
    /// `asker` names may hold that are instances of the class `k` too, each without a
    /// base of them that is: of a protocol `k`, the classes deriving from one implementing it
    /// ([`Self::protocol_implementers`]; `None` when heki cannot list those), else the classes
    /// deriving from `k` (`None` when a base heki does not read may). The walk down a path
    /// ends at the first such class, whose subclasses a call on its instances reaches (R2). The
    /// answer is kept for the life of the indexes, as [`Self::overriding_definitions`]'s: the
    /// tests of `k` on values of `class` walk the subclasses once, whatever each rules out.
    /// Filtering the answer by [`Self::rules_out`] leaves what pruning the walk would: a class
    /// deriving from one ruled out is ruled out.
    pub(crate) fn first_subclasses_of_both(
        &self,
        class: &str,
        k: &str,
        asker: Asker,
    ) -> FirstOfBoth {
        let key = (class.to_owned(), k.to_owned(), asker);
        self.kept(&self.first_of_both, key, || {
            let roots = match self.is_protocol(k) {
                true => Some(self.protocol_implementers(k, asker)?),
                false => None,
            };
            let unread = std::cell::Cell::new(false);
            let accepts = |c: &str| match roots {
                Some(roots) => roots.iter().any(|r| self.derives_from(c, r)),
                None if self.derives_from(c, k) => true,
                None => {
                    let derives = self.library_derives(c, k);
                    unread.set(unread.get() || derives.is_none());
                    derives == Some(true) && self.is_project_class(c)
                }
            };
            let first = self.first_subclasses_where(class, asker, accepts);
            (!unread.get()).then(|| first.into())
        })
    }

    /// The first project classes deriving from both `a` and `b`
    /// ([`Self::first_subclasses_of_both`]), but for one that does only through bases outside the
    /// project. `None` where an object of another class may be an instance of both (of `object`,
    /// a protocol, an ABC outside the project), or a base heki does not read may derive from one.
    pub(crate) fn project_classes_of_both(&self, a: &str, b: &str, asker: Asker) -> FirstOfBoth {
        let stubs = StubTable::embedded();
        let [a, b] = [a, b].map(|c| self.canonical(c));
        let any = |c: &String| {
            of_any_class(c)
                || is_any_callable(c)
                || self.is_protocol(c)
                || !self.is_project_class(c) && stubs.holds_class(c) && outside_open(stubs, c)
        };
        if any(&a) || any(&b) {
            return None;
        }
        let mut both = self.first_subclasses_of_both(&a, &b, asker)?.to_vec();
        // Every such class is below a class of the project, and below one of two outside it.
        if !self.is_project_class(&a) {
            both.extend_from_slice(&self.first_subclasses_of_both(&b, &a, asker)?);
        }
        Some(both.into())
    }

    /// [`Self::first_subclasses_of_both`] of the classes `accepts` takes, sorted.
    fn first_subclasses_where(
        &self,
        class: &str,
        asker: Asker,
        accepts: impl Fn(&str) -> bool,
    ) -> Vec<String> {
        let budget =
            Budget::unmetered("heki_effect::resolver::ProjectDecls::first_subclasses_where");
        let mut found: Vec<String> = Vec::new();
        // Unmetered: the walk ends, visiting every subclass once.
        let _ = reach(
            &budget,
            [class],
            |c, out| out.extend(self.direct_subclasses(c, asker).iter().map(String::as_str)),
            |c| {
                if accepts(c) {
                    found.push(c.to_owned());
                    Visit::<()>::Prune
                } else {
                    Visit::Expand
                }
            },
        );
        // A class with two project bases is reached on two paths: one may pass a class taken.
        // Its MRO names the classes taken above it: a lookup per base, not a test per pair.
        let taken: FxHashSet<&str> = found.iter().map(String::as_str).collect();
        let under_another =
            |c: &String| (self.mro(c).iter().skip(1)).any(|b| taken.contains(b.as_str()));
        let first = found.iter().filter(|c| !under_another(c));
        let mut first: Vec<String> = first.cloned().collect();
        first.sort();
        first
    }
}

/// Whether an `isinstance` test of `c`, a class outside the project, may pass for an object of a
/// class that does not derive from it, as far as the stubs `stubs` (those heki bundles) tell: it
/// is no builtin or plain base but `abc.ABC`, and the stubs do not hold it, or it or a class the
/// stubs list along its MRO is of a module [`ABC_MODULES`] names or names `abc.ABCMeta` or a
/// metaclass deriving from it in its stub definition (a protocol too, an ABC classes register
/// with or pass the `__subclasshook__` of). The stubs list a class's bases up to `object`, with
/// no protocol base, and a builtin's bases as the classes it is registered with; a class's
/// metaclass row names the metaclass its definition names, or the one of a protocol. A class
/// keeping its instances' attributes per thread ([`heki_kb::THREAD_LOCAL_CLASSES`]) is the
/// fact of its own: `threading.local`, which the stubs hold as `_thread._local`, derives from
/// `object` alone.
pub(super) fn outside_open(stubs: &heki_kb::StubTable, c: &str) -> bool {
    let ordinary =
        |b: &str| b.starts_with("builtins.") || (b != "abc.ABC" && PLAIN_BASES.contains(&b));
    let abc_meta = |m: &str| {
        m == "abc.ABCMeta" || (stubs.class_mro(m)).is_some_and(|mro| mro.contains(&"abc.ABCMeta"))
    };
    let abc_made = |b: &str| {
        let module = b.rsplit_once('.').map_or("", |(m, _)| m);
        (!ordinary(b) && ABC_MODULES.contains(&module)) || stubs.metaclass(b).is_some_and(abc_meta)
    };
    let along = stubs.class_mro(c).unwrap_or_default();
    let along = along
        .into_iter()
        .take_while(|b| !b.starts_with("builtins."));
    !ordinary(c)
        && !heki_kb::THREAD_LOCAL_CLASSES.contains(&c)
        && (!stubs.holds_class(c)
            || [c, stubs.canonical(c)]
                .into_iter()
                .chain(along)
                .any(abc_made))
}
