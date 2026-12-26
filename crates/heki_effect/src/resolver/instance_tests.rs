//! Which classes an `isinstance` test of a class lets through, and which project classes are
//! instances of two classes.

use super::{Asker, Chase, KeyKind, PLAIN_BASES, ProjectDecls, is_unknown_base};
use heki_ir::walk::{Budget, Visit, reach};
use heki_kb::{EffectiveEcosystemKb, StubLayers};
use rustc_hash::FxHashSet;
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

/// What [`ProjectDecls::below`] tells of a tested class.
pub(super) type Below = Arc<(bool, Vec<String>, Vec<String>)>;

/// The owner of the budget of the walks to the subclasses an instance of two classes may be
/// ([`ProjectDecls::first_subclasses_where`]).
const INTERSECTION_OWNER: &str = "heki_effect::resolver::ProjectDecls::first_subclasses_where";

impl ProjectDecls {
    /// Whether an instance of `class` may pass a test of `k` in the code `asker` names: a project
    /// class, sought below `class` where the project holds it, may derive from both by one of its
    /// `class` statements. With no `class`, whether one of no class deriving from `k` may.
    pub(crate) fn may_pass(&self, class: Option<&str>, k: &str, asker: Asker) -> bool {
        let own = |c: &&str| self.is_project_class(c);
        let (class, k) = class.filter(own).map_or((class, k), |c| (Some(k), c));
        let (class, k) = (class.map(|c| self.canonical(c)), self.canonical(k));
        let open = |c: &str| self.leads_to(&[], c);
        let below = || self.below(&k, asker);
        match &class {
            None => (own(&&*k) || open(&k)) && below().0,
            Some(c) if open(c) || open(&k) || below().1.binary_search(c).is_ok() => true,
            Some(c) => self.leads_to(&below().2, c),
        }
    }

    /// Of `k` and the project classes that may derive from it: whether one registers others or has
    /// a hook or a metaclass deciding its tests, and the project and other classes along the MROs.
    fn below(&self, k: &str, asker: Asker) -> Below {
        self.kept(&self.kept_instances.below, (k.to_owned(), asker), || {
            let mut below = [self.subclasses_of(k, asker), vec![k.to_owned()]].concat();
            let library = !self.is_project_class(k) && !self.leads_to(&[], k);
            self.read(|r| r.note(KeyKind::Subclasses, if library { "*" } else { k }));
            let bases = (library.then(|| self.subclasses.keys()).into_iter()).flatten();
            let bases = bases.filter(|b| self.leads_to(std::slice::from_ref(*b), k));
            below.extend(bases.flat_map(|b| self.subclasses_of(b, asker)));
            let along = |c: &String| self.mros_on_paths(c, Chase::Reexports).all().concat();
            let along: std::collections::BTreeSet<String> = below.iter().flat_map(along).collect();
            let (own, rest): (Vec<_>, _) = along.into_iter().partition(|c| self.class(c).is_some());
            let registers = |c: &String| {
                let called = format!("{c}.register {asker:?}");
                self.read(|r| r.note(KeyKind::ClassFact, &called));
                self.copy_registered.contains(&called)
            };
            // `ABCMeta` asks the class for the two others, and `isinstance` its metaclass alone.
            let binds = |c: &String, names: &[&str]| {
                self.read(|r| r.note(KeyKind::ClassFact, c));
                (self.declared_names(c).iter()).any(|name| names.contains(name))
            };
            let hooks = ["__subclasscheck__", "__subclasshook__", "__instancecheck__"];
            let decides = |c: &String| {
                let meta = self.class(c).and_then(|d| d.metaclass.as_ref());
                let checks = |m: &String| self.mro(m).iter().any(|m| binds(m, &hooks));
                binds(c, &hooks[..2]) || meta.is_some_and(checks)
            };
            let others = !library && (below.iter().any(registers) || own.iter().any(decides));
            Arc::new((others, own, rest))
        })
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

    /// The canonical project class `class` and its project subclasses whose instances the code
    /// `asker` names may hold that are instances of the project class `k` too, each without a
    /// base of them that is: of a protocol `k`, the classes deriving from one implementing it
    /// ([`Self::protocol_implementers`]; `None` when heki cannot list those), else the classes
    /// deriving from `k`. The walk down a path ends at the first such class, whose subclasses a
    /// call on its instances reaches (R2). The answer is kept for the life of the indexes, as
    /// [`Self::overriding_definitions`]'s: the tests of `k` on values of `class` walk the
    /// subclasses once, whatever each rules out. Filtering the answer by [`Self::rules_out`]
    /// leaves what pruning the walk would: a class deriving from one ruled out is ruled out.
    pub(crate) fn first_subclasses_of_both(
        &self,
        class: &str,
        k: &str,
        asker: Asker,
    ) -> FirstOfBoth {
        let key = (class.to_owned(), k.to_owned(), asker);
        self.kept(&self.first_of_both, key, || {
            let roots = if self.is_protocol(k) {
                Some(self.protocol_implementers(k, asker)?)
            } else {
                None
            };
            let accepts = |c: &str| match roots {
                Some(roots) => roots.iter().any(|r| self.derives_from(c, r)),
                None => self.derives_from(c, k),
            };
            Some(self.first_subclasses_where(class, asker, accepts).into())
        })
    }

    /// [`Self::first_subclasses_of_both`] of the classes `accepts` takes, sorted.
    fn first_subclasses_where(
        &self,
        class: &str,
        asker: Asker,
        accepts: impl Fn(&str) -> bool,
    ) -> Vec<String> {
        let budget = Budget::unmetered(INTERSECTION_OWNER);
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
