//! Which classes an `isinstance` test of a class lets through, and which project classes are
//! instances of two classes.

use super::{
    Asker, Chase, ClassDecl, KeyKind, NATIVE_LOCAL, PLAIN_BASES, ProjectDecls, is_unknown_base,
    of_any_class, outside_base_along, tables,
};
use heki_ir::walk::{Budget, Metered, Visit, reach};
use heki_kb::{EffectiveEcosystemKb, StubLayers, StubTable};
use rustc_hash::{FxHashMap, FxHashSet};
use serde::{Deserialize, Serialize};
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

/// The owner of the budget of the walks to the subclasses an instance of two classes may be
/// ([`ProjectDecls::first_subclasses_where`]).
const INTERSECTION_OWNER: &str = "heki_effect::resolver::ProjectDecls::first_subclasses_where";

/// The classes the project's `register` calls name.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub(super) struct Registrations {
    /// The canonical fqns of the classes a project module registers with `copyreg`
    /// (`ModuleDecls::copy_registrations`), with `*` when one names a class heki cannot.
    pub(super) copied: Metered<FxHashSet<String>, tables::CopyRegistered>,
    /// [`ProjectDecls::admitting`].
    pub(super) admitting: Metered<FxHashMap<String, Asker>, tables::Admitting>,
}

impl ProjectDecls {
    /// The classes whose test may let a class through that does not derive from them, where
    /// `abc.ABCMeta` decides it, each with the code it may in: one a `register` is called on
    /// (whichever method that is), one with a `__subclasshook__` or a metaclass's check, and,
    /// as a test asks the subclasses, each class one of those derives from on any path.
    pub(super) fn admitting(&self) -> FxHashMap<String, Asker> {
        let checks = |d: &ClassDecl| {
            let mut names = ["__subclasshook__", "__instancecheck__", "__subclasscheck__"].iter();
            names.any(|n| d.members.contains(*n) || d.extra_members.contains(*n) || d.rebinds(n))
        };
        let along = |m: &String| (self.mro(m).iter()).any(|c| self.class(c).is_some_and(checks));
        // Each with whether its subclasses inherit what decides, and the code that runs it.
        let mut from: Vec<(String, bool, Asker)> = Vec::new();
        for m in self.modules.values() {
            let by = Asker::of(m.test_module);
            from.extend((m.abc_registrations.keys()).map(|c| (self.canonical(c), false, by)));
            let decided = |d: &ClassDecl| checks(d) || d.metaclass.as_ref().is_some_and(along);
            let decided = m.classes.iter().filter(|(_, d)| decided(d));
            from.extend(decided.map(|(q, _)| (format!("{}.{q}", m.module_name), true, by)));
        }
        let mut above: FxHashMap<&str, Vec<&str>> = FxHashMap::default();
        for (base, below) in self.subclasses.iter() {
            (below.iter()).for_each(|c| above.entry(c).or_default().push(base));
        }
        let mut out = FxHashMap::default();
        // Unmetered: the walk ends, visiting a class at most four times.
        let _ = reach(
            &Budget::unmetered("heki_effect::resolver::ProjectDecls::admitting"),
            from.iter()
                .map(|(c, inherits, by)| (c.as_str(), *inherits, *by)),
            |(c, inherits, by), next| {
                let below = self.direct_subclasses(c, Asker::Tests).iter();
                next.extend(below.filter(|_| inherits).map(|c| (c.as_str(), true, by)));
                next.extend(above.get(c).into_iter().flatten().map(|b| (*b, false, by)));
            },
            |(c, _, by)| {
                let first = out.entry(c.to_owned()).or_insert(by);
                *first = if by == Asker::Production { by } else { *first };
                Visit::<()>::Expand
            },
        );
        out
    }

    /// Whether a true `isinstance` test of `class` in the code `asker` names may let a class
    /// through that does not derive from it, as far as the project says ([`Self::admitting`]).
    pub(crate) fn admits_more(&self, class: &str, kb: &EffectiveEcosystemKb, asker: Asker) -> bool {
        let class = self.canonical(class);
        self.read(|k| k.note(KeyKind::ClassFact, &class));
        let by = self.registered.admitting.get(&class);
        by.is_some_and(|by| [Asker::Production, asker].contains(by))
            && self.instance_test_open(&class, kb)
    }

    /// Whether `class` may derive from `base` by one of its `class` statements: a base the stubs
    /// do not hold may derive from any class outside the project ([`outside_base_along`]), one
    /// heki names no class for from any class, and none from the class of `None`.
    pub(super) fn may_derive(&self, class: &str, base: &str) -> bool {
        let stubs = StubTable::embedded();
        let native = NATIVE_LOCAL.contains(&base).then_some(NATIVE_LOCAL);
        let names = native.unwrap_or([base, stubs.canonical(base)]);
        let outside = !self.is_project_class(base);
        let along = |b: &String| {
            b == base
                || is_unknown_base(b)
                || outside && !self.is_project_class(b) && outside_base_along(stubs, b, &names)
        };
        let paths = self.mros_on_paths(class, Chase::Reexports);
        base != "builtins.NoneType" && paths.all().iter().any(|m| m.iter().any(along))
    }

    /// Whether every instance of `class` is one of `base`, whichever `class` statements ran.
    pub(crate) fn always_derives(&self, class: &str, base: &str) -> bool {
        let base = self.canonical(base);
        (self.mros_on_paths(class, Chase::Reexports).all().iter()).all(|m| m.contains(&base))
    }

    /// Whether a true `isinstance` test of the project class `class` may pass for a value of a
    /// class that does not derive from it. `abc.ABCMeta` passes the classes registered with the
    /// class, which code heki does not see may register (a library, a plugin, a test), and those
    /// a `__subclasshook__` accepts. So the test is open when the metaclass of the class is
    /// `abc.ABCMeta` or derives from it, or may decide the test in code heki does not read. A
    /// class along its MRO is outside the project and no builtin, `object`, `Generic` or
    /// `NamedTuple` ([`PLAIN_BASES`]), and it, or a class the stubs `kb` bundles list along its
    /// MRO, is of a module [`ABC_MODULES`] names or names `abc.ABCMeta` or a metaclass deriving
    /// from it in its stub definition (a protocol too), or the stubs do not hold it. Or one names a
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
            self.read(|k| k.note(KeyKind::ClassFact, m));
            let plain = matches!(
                m.as_str(),
                "type" | "builtins.type" | "object" | "builtins.object"
            );
            self.class(m).map_or(!plain, |d| {
                d.custom_metaclass
                    || d.members.contains("__instancecheck__")
                    || d.rebinds("__instancecheck__")
            })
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

    /// The first project classes whose instances the code `asker` names may hold that may be
    /// instances of the canonical classes `class` and `k` ([`Self::may_derive`]), each without a
    /// base that is: of a protocol `k`, the classes deriving from one implementing it
    /// ([`Self::protocol_implementers`]). `None` where heki cannot list them: any object may be
    /// an instance of one (`object`, an ABC outside the project), or one is a class outside the
    /// project the other derives from. The walk down a path ends at the first such class, whose
    /// subclasses a call on its instances reaches (R2). The answer is kept for the life of the
    /// indexes, as [`Self::overriding_definitions`]'s: the tests of `k` on values of `class`
    /// walk the subclasses once, whatever each rules out. Filtering the answer by
    /// [`Self::rules_out`] leaves what pruning the walk would: a class deriving from one ruled
    /// out is ruled out.
    pub(crate) fn first_subclasses_of_both(
        &self,
        class: &str,
        k: &str,
        kb: &EffectiveEcosystemKb,
        asker: Asker,
    ) -> FirstOfBoth {
        let key = (class.to_owned(), k.to_owned(), asker);
        self.kept(&self.first_of_both, key, || {
            let outside = |c: &str| !self.is_project_class(c);
            let unlisted = |c: &str, base: &str| {
                let names = [base, kb.stubs().canonical(base)];
                let within = || outside_base_along(kb.stubs(), c, &names);
                of_any_class(c) || outside(c) && (outside_open(kb.stubs(), c) || within())
            };
            if unlisted(class, k) || unlisted(k, class) || self.is_protocol(class) {
                return None;
            }
            let roots = match self.is_protocol(k) {
                true => Some(self.protocol_implementers(k, asker)?),
                false => None,
            };
            let swap = outside(class) && roots.is_none();
            let (one, other) = if swap { (k, class) } else { (class, k) };
            let accepts = |c: &str| match roots {
                Some(roots) => roots.iter().any(|r| self.derives_from(c, r)),
                None => self.may_derive(c, other),
            };
            let from = match outside(one) {
                true => self.outside_instances(one, kb)?,
                false => [one.to_owned()].into(),
            };
            Some(self.first_subclasses_where(&from, asker, accepts).into())
        })
    }

    /// The first classes `accepts` takes from `from` down ([`Self::first_subclasses_of_both`]).
    fn first_subclasses_where(
        &self,
        from: &[String],
        asker: Asker,
        accepts: impl Fn(&str) -> bool,
    ) -> Vec<String> {
        let budget = Budget::unmetered(INTERSECTION_OWNER);
        let mut found: Vec<String> = Vec::new();
        // Unmetered: the walk ends, visiting every subclass once.
        let _ = reach(
            &budget,
            from.iter().map(String::as_str),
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
        let above = |mro: &Arc<[String]>| mro.iter().skip(1).any(|b| taken.contains(b.as_str()));
        let under_another =
            |c: &String| (self.mros_on_paths(c, Chase::Reexports).all().iter()).all(above);
        let mut first: Vec<String> = found
            .iter()
            .filter(|c| !under_another(c))
            .cloned()
            .collect();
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
