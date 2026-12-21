//! Family 1 rules: `MUT101`, `MUT106`, `MUT107`, `MUT108`, `MUT208`, `MUT110`, `MUT112`,
//! `MUT113`, `MUT119`, `MUT120`, `MUT201`, `MUT202`, `MUT203`, `MUT204`.

use crate::allowance_uses::{AllowanceUses, OwnerMarks};
use crate::premises::{self, OpenCause, Told};
use crate::selector::{
    FunctionSelector, attribute_target, selected_by_entry, selected_functions, selected_methods,
};
use crate::{
    CheckContext, DottedPattern, FnSites, GLOB_CHARACTERS, ModuleUnit, RuleConfigError,
    SitesByCaller, SitesBySpan, def_spellings, has_glob_syntax, last_name, module_of,
    qualname_spellings, split_last_dot,
};
use heki_ast::Span;
use heki_ast::text;
use heki_ast::text::{Piece, Text};
use heki_diagnostics::{Certainty, Diagnostic, OpenPremise, OpenRecord, Reached};
use heki_effect::guarded::StateKey;
use heki_effect::readonly::{
    self, Derivation, ItemPath, ProtectedReturn, ReturnOrigin, ReturnedItems,
};
use heki_effect::{
    AccessKind, ArgOrigin, Asker, AttrKeyPath, BoundCallee, CacheEvent, CacheFlow, CallHop,
    CallLeaves, CallSite, CallTarget, CallbackBinding, Callee, Construction, ContractClass,
    ContractSharing, DeclKeys, Delivery, ELEMENTS_PATH, EffectSummary, EntryStep, ExternalAccess,
    Facts, FlowSteps, FuncKey, Hold, Holds, ITEMS_ATTR, NameEnds, ProjectDecls, ProjectIndex,
    ResultCache, ReturnStep, SelfAttrWrite, Shared, SiteRole, TypeCtx, TypedFieldReadSite,
    TypedFieldWriteSite, Unresolved, UnresolvedWriteSite, Val, WriteHook, WriteKind,
    at_block_starts, attr_writes, container_call_receiver, initializes_own_self, is_initializer,
    self_attr_writes,
};
use heki_env::modes::{
    self, ATTRIBUTION, FRESH_OBJECTS, OWN_RECEIVER, REFERENCES, TARGETS_CALL_EACH_OTHER,
    UNRESOLVED, UNRESOLVED_OWNERS,
};
use heki_env::{AttributeEntry, CallOwnerTarget, ClassEntry, FunctionEntry, HekiConfig};
use heki_ir::walk::{
    self, Answer, Budget, Def, FnShape, Join, ReadLog, Sparse, Use, Visit, fixpoint, reach,
};
use heki_ir::{
    BlockId, DominatorTree, FnIndex, Inst, InstKind, IrFunction, PhiNode, Terminator, UnaryOpKind,
    VarId,
};
use heki_kb::EffectiveEcosystemKb;
use heki_semantic::mangling;
use rustc_hash::{FxHashMap, FxHashSet};
use std::borrow::Cow;
use std::collections::hash_map::Entry;
use std::collections::{BTreeMap, BTreeSet};
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

// ==================================================================================== MUT101

/// The rules whose exact claims read the kept-value facts
/// ([`heki_effect::OptInFacts::kept_values`]).
pub(crate) const KEPT_VALUE_RULES: &[&str] = &["MUT101", "MUT111"];

/// Filter 1: initialization / two-phase initialization methods.
const INIT_METHODS: &[&str] = &[
    "__init__",
    "__post_init__",
    "model_post_init",
    "__setstate__",
    "__enter__",
    "__new__",
    "setup",
    "setUp",
    "postinit",
    "_open",
    "_setup",
];

/// A method of a project class. Its summaries and `MUT101` facts are in the index; a method of
/// a checked file also carries its IR, one per definition (only checked methods are reported).
struct Method<'a> {
    key: FuncKey,
    /// [`Self::name`].
    name: String,
    /// The file defining it.
    path: &'a Path,
    checked: Option<Checked<'a>>,
}

/// A method of a checked file: its unit and IR.
#[derive(Clone, Copy)]
struct Checked<'a> {
    unit: &'a ModuleUnit<'a>,
    f: &'a IrFunction,
}

impl<'a> Method<'a> {
    fn new(key: FuncKey, path: &'a Path, checked: Option<Checked<'a>>) -> Self {
        let name = mangling::member_name(&key.qualname).into_owned();
        Self {
            key,
            name,
            path,
            checked,
        }
    }

    /// The name its class holds the method under: the last component of its qualname,
    /// mangled for a private name (`_Parser__run` of `Parser.__run`), which no method of
    /// another class overrides.
    fn name(&self) -> &str {
        &self.name
    }

    /// The fqn of the class defining the method.
    fn class(&self) -> String {
        let owner = self.key.qualname.rsplit_once('.').map_or("", |(c, _)| c);
        format!("{}.{owner}", self.key.module)
    }
}

/// The instances `m` runs on are of a class with a metaclass other than `type` / `abc.ABCMeta`
/// ([`ProjectDecls::has_custom_metaclass`]): writing their attributes may run a descriptor the
/// metaclass installed (one that invalidates a cached property, say), which heki does not see,
/// so the write rules (`MUT101`, `MUT107`, and through them `MUT111`) stay quiet about them.
fn writes_may_run_descriptors(decls: &ProjectDecls, m: &Method<'_>) -> bool {
    decls.has_custom_metaclass(&m.class())
}

/// A private function or method name (`_name`, not a dunder), or a synthetic scope
/// (`<listcomp>`, `<genexpr>`, `<lambda>`, ...): neither is an API of its own, so either hands
/// its reports to its callers.
fn is_private(name: &str) -> bool {
    heki_effect::delegates_to_callers(name)
}

/// The methods of every project class, keyed by owner class fqn (nested classes stay
/// separate): from the IR of the checked files, and from the summaries of the other indexed
/// files.
struct ClassMethods<'a> {
    by_class: BTreeMap<String, Vec<Method<'a>>>,
}

impl<'a> ClassMethods<'a> {
    fn new(units: &'a [ModuleUnit<'a>], index: &'a ProjectIndex) -> Self {
        let mut by_class: BTreeMap<String, Vec<Method<'a>>> = BTreeMap::new();
        for unit in units {
            for f in &unit.input.ir.functions {
                if f.is_class_body || f.is_module_body {
                    continue;
                }
                let Some(owner) = &f.owner_class_qualname else {
                    continue;
                };
                by_class
                    .entry(format!("{}.{owner}", unit.input.module_name))
                    .or_default()
                    .push(Method::new(
                        CheckContext::key(unit, f),
                        &unit.input.path,
                        Some(Checked { unit, f }),
                    ));
            }
        }
        let checked: FxHashSet<&Path> = units.iter().map(|u| u.input.path.as_path()).collect();
        let mut others: Vec<(&FuncKey, &Path, &str)> = Vec::new();
        for (path, file) in &index.files {
            if checked.contains(path.as_path()) {
                continue;
            }
            others.extend(file.local_functions.iter().filter_map(|(key, s)| {
                let owner = s.owner_class_qualname.as_deref()?;
                (index.file_of(key) == Some(path.as_path())).then_some((key, path.as_path(), owner))
            }));
        }
        others.sort();
        for (key, path, owner) in others {
            by_class
                .entry(format!("{}.{owner}", key.module))
                .or_default()
                .push(Method::new(key.clone(), path, None));
        }
        Self { by_class }
    }

    /// The family of `class`: its own methods, those of every project subclass, and the methods
    /// it inherits from its project ancestors that no class before them in the MRO overrides
    /// (they run on its instances too). A family spans modules: what a checked method is
    /// reported for does not depend on which other files are checked with it (the language
    /// server checks one).
    fn family(&self, decls: &ProjectDecls, class: &str) -> Vec<&Method<'a>> {
        let methods = self.by_class.get(class).into_iter().flatten();
        let mut family: Vec<&Method<'a>> = methods.clone().collect();
        for sub in decls.subclasses_of(class, Asker::Tests) {
            family.extend(self.by_class.get(&sub).into_iter().flatten());
        }
        let mut defined: FxHashSet<&str> = methods.map(Method::name).collect();
        for ancestor in decls.ancestors_of(class) {
            let inherited = self.by_class.get(&ancestor).into_iter().flatten();
            family.extend(inherited.clone().filter(|m| !defined.contains(m.name())));
            defined.extend(inherited.map(Method::name));
        }
        family
    }
}

/// Whether the code `writer` is in may hold an instance of `class` (in `module`) or of a
/// project subclass of it: the instances on which `writer`, a member of the family of `class`
/// ([`ClassMethods::family`]), runs with what `class` defines. Production code holds no instance
/// of a test module's class, so a report at a production writer about what a test class reads
/// does not depend on that test class. Test code may hold any, so reports at its writers and
/// the reads of test code after a production writer keep them.
fn writer_holds(decls: &ProjectDecls, class: &str, module: &str, writer: &Method<'_>) -> bool {
    let asker = kept_values::asker_of(decls, &writer.key);
    asker == Asker::Tests
        || decls.module(module).is_some_and(|m| !m.test_module)
        || !decls.subclasses_of(class, asker).is_empty()
}

/// Visit every project class whose family has checked methods with its own methods, its
/// family ([`ClassMethods::family`]), and the private methods its family's `__init__`s call on
/// `self`.
fn for_each_class_family<'a>(
    cx: &CheckContext<'a>,
    mut visit: impl FnMut(&[Method<'a>], &[&Method<'a>], &FxHashSet<FuncKey>),
) {
    let classes = ClassMethods::new(cx.units, cx.index);
    for (class, methods) in &classes.by_class {
        let family = classes.family(cx.decls, class);
        if family.iter().all(|m| m.checked.is_none()) {
            continue;
        }
        let init_called = private_methods_called_from_init(cx.index, &family);
        visit(methods, &family, &init_called);
    }
}

/// The method's own (local) summary: one write is one report, where it happens, so the
/// writes merged up from the helpers it calls do not count.
fn local_summary<'a>(index: &'a ProjectIndex, m: &Method<'_>) -> Option<&'a EffectSummary> {
    index
        .files
        .get(m.path)
        .and_then(|f| f.local_functions.get(&m.key))
        .map(|s| &**s)
}

/// Disjoint constant dict keys: every read and every write names a constant key, and no key
/// is both read and written (`self.params["outtmpl"]` vs `self.params["proxy"]`).
fn disjoint_keys<'k>(
    reads: impl IntoIterator<Item = &'k Option<String>>,
    writes: impl IntoIterator<Item = &'k Option<String>>,
) -> bool {
    let k_read: Option<BTreeSet<&String>> = reads.into_iter().map(Option::as_ref).collect();
    let k_write: Option<BTreeSet<&String>> = writes.into_iter().map(Option::as_ref).collect();
    matches!((k_read, k_write), (Some(kr), Some(kw)) if kr.is_disjoint(&kw))
}

/// A write that leaves a `@cached_property` stale: `writer` changes `self.<attr>`, which the
/// cached property `prop` reads, at `span` (its first such write), without invalidating it.
struct StaleWrite<'m, 'a> {
    prop: &'m Method<'a>,
    writer: &'m Method<'a>,
    attr: &'a str,
    span: Span,
    /// The write rebinds or deletes the attribute (`SelfAttrWrite::rebinds`), not changing its
    /// object in place.
    rebinds: bool,
    /// The write establishes every premise of `MUT101`'s exact claim ([`kept_values`]) for the
    /// instances the writer's code may hold.
    exact: bool,
    /// The same for the instances test code may hold, which may be of test classes too: the
    /// tier of a read in test code after a production writer.
    exact_in_tests: bool,
    /// [`Self::exact`] and [`Self::exact_in_tests`] for a read after the write (`MUT111`): every
    /// definition the class body may leave bound to the writer's name makes a write with that
    /// tier ([`heki_effect::ClassDecl::bound_definitions`]). The summary of a name defined twice
    /// joins the writes of all its definitions.
    read_exact: bool,
    read_exact_in_tests: bool,
}

impl StaleWrite<'_, '_> {
    /// Whether a read after the write establishes the exact claim for the instances the code
    /// `asker` names may hold. Production code reaches no write of a test module's method.
    fn read_exact_for(&self, asker: Asker) -> bool {
        tier_for(asker, self.read_exact, self.read_exact_in_tests)
    }
}

/// The definitions the class body of `m` may leave bound to its name, when it defines the name
/// more than once ([`heki_effect::ClassDecl::bound_definitions`]).
fn bound_definitions<'d>(decls: &'d ProjectDecls, m: &Method<'_>) -> Option<&'d [Span]> {
    (decls.class_decl(&m.class())).and_then(|c| c.bound_definitions(m.name()))
}

/// The tier of a write for the instances the code `asker` names may hold, from its tiers for
/// the instances the writer's code and test code may hold.
fn tier_for(asker: Asker, exact: bool, exact_in_tests: bool) -> bool {
    match asker {
        Asker::Tests => exact_in_tests,
        Asker::Production => exact,
    }
}

/// The writes of `family` that leave a `@cached_property` of the class (`methods`) stale, in
/// the order `MUT101` reports them, among the family members `writers` admits. Decided from the
/// index alone ([`heki_effect::CacheFlow`]), so a writer in a file that is not checked counts
/// too.
#[allow(clippy::too_many_arguments)]
fn stale_writes<'m, 'a>(
    index: &'a ProjectIndex,
    decls: &ProjectDecls,
    kb: &EffectiveEcosystemKb,
    methods: &'m [Method<'a>],
    family: &[&'m Method<'a>],
    init_called: &FxHashSet<FuncKey>,
    sites: &std::cell::OnceCell<SitesByCaller<'a>>,
    writers: impl Fn(&Method<'_>) -> bool,
    mut found: impl FnMut(StaleWrite<'m, 'a>),
) {
    for p in methods {
        let Some(ps) = index.summary(&p.key) else {
            continue;
        };
        if !ps.is_cached_property || writes_may_run_descriptors(decls, p) {
            continue;
        }
        let p_name = p.name();
        // By caller, the helpers it calls holding a value of the property it computed again.
        let mut recomputed_calls: FxHashMap<&FuncKey, FxHashSet<&FuncKey>> = FxHashMap::default();
        let mut reads_by_receiver: FxHashMap<String, FxHashSet<&str>> = FxHashMap::default();
        let mut reads: BTreeMap<&str, Vec<&Option<String>>> = BTreeMap::new();
        for r in &ps.reads_self_attrs {
            if r.attr != p_name {
                reads.entry(&r.attr).or_default().push(&r.const_key);
            }
        }
        // A checked file has one method per definition, and the facts of a method cover all
        // of its definitions in the file.
        let mut visited: FxHashSet<(&Path, &FuncKey)> = FxHashSet::default();
        for &m in family {
            if !writers(m) || !visited.insert((m.path, &m.key)) {
                continue;
            }
            if m.key == p.key
                || filter1_init(m, init_called)
                || writes_may_run_descriptors(decls, m)
            {
                continue;
            }
            let Some(ms) = index.summary(&m.key) else {
                continue;
            };
            let flows = index
                .files
                .get(m.path)
                .and_then(|f| f.cache_flows.get(&m.key))
                .map_or(&[][..], Vec::as_slice);
            // Filter 4: the method invalidates the cache after the write on every path. A
            // method that may store a value under the name, itself or through a `self` call, may
            // hold that value at the write instead of one the getter computed.
            let flow_decides = invalidates(ms, p_name) || ms.returns_holding_cached(p_name).stored;
            let invalidations: Vec<Option<CacheEvents>> = flows
                .iter()
                .map(|flow| {
                    flow_decides.then(|| {
                        let method = (m.path, &m.key);
                        CacheEvents::of(index, sites, method, flow, p_name, OpenCall::Invalidates)
                    })
                })
                .collect();
            let Some(local) = local_summary(index, m) else {
                continue;
            };
            // A private helper whose every caller invalidates the property whenever it returns,
            // and calls it holding no value it computed again after its removal that stays to a
            // return, is covered.
            let covered_by_callers = is_private(m.name())
                && index.reverse_call_graph.get(&m.key).is_some_and(|callers| {
                    !callers.is_empty()
                        && callers.iter().all(|c| {
                            (index.summary(c))
                                .is_some_and(|cs| cs.invalidates_cached_on_every_return(p_name))
                                && !(recomputed_calls.entry(c))
                                    .or_insert_with(|| {
                                        called_holding_recomputed(index, sites, c, p_name)
                                    })
                                    .contains(&m.key)
                        })
                });
            if covered_by_callers {
                continue;
            }
            let receiver = receiver_class(decls, m, p);
            let read_on_instances = std::cell::OnceCell::new();
            let calls = std::cell::OnceCell::new();
            let mut kept: Vec<Option<kept_values::KeptAfterWrites<'_>>> =
                flows.iter().map(|_| None).collect();
            for (&attr, read_keys) in &reads {
                let writes: Vec<&AttrKeyPath> = local
                    .mutates_self_attrs
                    .iter()
                    .filter(|w| w.attr == attr)
                    .collect();
                // The write is a plain store, as far as the code of the writer's module sees:
                // a hook a store binds on a class along the receiver's MRO drops the write, one
                // bound on another class or through a receiver that may be any class only keeps
                // the exact claim from being made (`kept_values::plain_write`).
                let writer_asker = kept_values::asker_of(decls, &m.key);
                if writes.is_empty()
                    || decls.attr_write_hook(&receiver, attr, writer_asker)
                        == Some(WriteHook::OnClass)
                {
                    continue;
                }
                // The property reads the attribute on an instance running the writer: each
                // `self` call and property read in it runs the definition the instance's MRO
                // finds, not one of a class outside the receiver's line (a class attribute
                // `model = None` on the receiver hides a `model` property of a sibling class).
                let on_instances = read_on_instances.get_or_init(|| {
                    let sites = sites.get_or_init(|| crate::sites_by_caller(index));
                    reads_by_receiver
                        .entry(receiver.clone())
                        .or_insert_with_key(|r| reads_on_instances(index, decls, sites, &p.key, r))
                        .clone()
                });
                if !on_instances.contains(attr) {
                    continue;
                }
                // The first stale write of each definition that makes one.
                let mut stale = flows.iter().zip(&invalidations).enumerate().filter_map(
                    |(fi, (flow, points))| {
                        // Filter 2: memo / cache dictionaries, and stores of keys found
                        // missing where the getter reads the attribute by item alone.
                        let mut own: Vec<&SelfAttrWrite> = flow
                            .writes_of(attr)
                            .filter(|w| {
                                !w.keeps_read_value(
                                    decls,
                                    kb,
                                    &receiver,
                                    attr,
                                    reads_by_item(ps, attr),
                                )
                            })
                            .collect();
                        // Computing the cached value initialized the attribute (the property reads
                        // it only where it is initialized lazily), so a lazy initialization cannot
                        // find it unset after.
                        if ps.lazily_read_self_attrs.contains(attr) {
                            own.retain(|w| !w.lazy_init);
                        }
                        // The cached value holds the attribute's object itself: it sees the
                        // changes made in place, and only rebinding the attribute leaves it behind.
                        if ps.returns_self_attrs.contains(attr) {
                            own.retain(|w| w.rebinds);
                        }
                        // A value stored back after an invalidation, or one heki cannot tell is
                        // there, keeps the write from the exact claim.
                        let mut uncovered = own.into_iter().filter_map(|w| {
                            match points.as_ref().map(|p| p.cover(flow, w.block, w.index)) {
                                Some(Cover::Covered) => None,
                                Some(Cover::Uncovered { stored, open }) => {
                                    Some((w, stored || open))
                                }
                                None => Some((w, false)),
                            }
                        });
                        uncovered.next().map(|(w, unclaimed)| (fi, w, unclaimed))
                    },
                );
                let Some((fi, write, unclaimed)) = stale.next() else {
                    continue;
                };
                // Filter 3: disjoint constant dict keys.
                if disjoint_keys(
                    read_keys.iter().copied(),
                    writes.iter().map(|w| &w.const_key),
                ) {
                    continue;
                }
                // A decorator may run code around the body that removes the kept value.
                let as_written = (decls.function_decl(&m.key)).is_some_and(|d| d.runs_as_written);
                let mut tiers = |fi: usize, write: &SelfAttrWrite, unclaimed: bool| {
                    let kept = kept[fi].get_or_insert_with(|| {
                        let calls = calls.get_or_init(|| kept_values::calls_by_span(index, m));
                        kept_values::KeptAfterWrites::of(index, calls, &flows[fi], p_name)
                    });
                    let established = |asker| {
                        as_written
                            && kept_values::established(
                                index, decls, kb, &m.key, p_name, attr, write, kept, asker,
                            )
                    };
                    let exact = !unclaimed && established(writer_asker);
                    let exact_in_tests = match writer_asker {
                        Asker::Tests => exact,
                        Asker::Production => !unclaimed && established(Asker::Tests),
                    };
                    (exact, exact_in_tests)
                };
                let (exact, exact_in_tests) = tiers(fi, write, unclaimed);
                let read_tier = |asker| tier_for(asker, exact, exact_in_tests);
                let (read_exact, read_exact_in_tests) = match bound_definitions(decls, m) {
                    None => (read_tier(Asker::Production), read_tier(Asker::Tests)),
                    Some(bound) => {
                        let writes: Vec<(Span, bool, bool)> =
                            std::iter::once((write.span, exact, exact_in_tests))
                                .chain(stale.map(|(fj, w, unclaimed)| {
                                    let (exact, exact_in_tests) = tiers(fj, w, unclaimed);
                                    (w.span, exact, exact_in_tests)
                                }))
                                .collect();
                        // One write per definition, in source order: a definition's is the
                        // first that does not start before it.
                        let every = |asker| {
                            bound.iter().all(|def| {
                                let at =
                                    writes.partition_point(|(span, ..)| span.start < def.start);
                                writes
                                    .get(at)
                                    .is_some_and(|&(span, exact, exact_in_tests)| {
                                        span.end <= def.end
                                            && tier_for(asker, exact, exact_in_tests)
                                    })
                            })
                        };
                        (every(Asker::Production), every(Asker::Tests))
                    }
                };
                found(StaleWrite {
                    prop: p,
                    writer: m,
                    attr,
                    span: write.span,
                    rebinds: write.rebinds,
                    exact,
                    exact_in_tests,
                    read_exact,
                    read_exact_in_tests,
                });
            }
        }
    }
}

/// `MUT101` (writes that leave a `@cached_property` stale) and `MUT111` (opt-in: the functions
/// reading such a property), from one analysis of the class families.
pub(crate) fn mut101_mut111(cx: &CheckContext<'_>, out: &mut Vec<Diagnostic>) {
    let report_writes = cx.selection.is_enabled("MUT101");
    let report_reads = cx.selection.is_enabled("MUT111");
    if !report_writes && !report_reads {
        return;
    }
    let classes = ClassMethods::new(cx.units, cx.index);
    let sites = std::cell::OnceCell::new();
    let reads = if report_reads {
        stale_reads::CachedReads::of(cx, &sites)
    } else {
        stale_reads::CachedReads::default()
    };
    let read_classes = reads.property_classes();
    let mut seen = FxHashSet::default();
    let mut stale: FxHashMap<&FuncKey, Vec<StaleWrite<'_, '_>>> = FxHashMap::default();
    for (class, methods) in &classes.by_class {
        let family = classes.family(cx.decls, class);
        let reported = report_writes && family.iter().any(|m| m.checked.is_some());
        let read = read_classes.contains(class);
        if !reported && !read {
            continue;
        }
        let init_called = private_methods_called_from_init(cx.index, &family);
        let writers = |m: &Method<'_>| read || m.checked.is_some();
        stale_writes(
            cx.index,
            cx.decls,
            cx.kb,
            methods,
            &family,
            &init_called,
            &sites,
            writers,
            |w| {
                // An overriding `@cached_property` shares the instance `__dict__` slot: one report
                // per property name.
                if let Some(Checked { unit, .. }) = w.writer.checked
                    && reported
                    && writer_holds(cx.decls, class, &w.prop.key.module, w.writer)
                    && seen.insert((w.writer.key.clone(), w.attr, w.prop.name().to_owned()))
                {
                    let p_name = w.prop.name();
                    let class_qualname = cx
                        .index
                        .summary(&w.prop.key)
                        .and_then(|ps| ps.owner_class_qualname.as_deref())
                        .unwrap_or_default();
                    if let Some(d) = cx.emit(
                    out,
                    "MUT101",
                    unit,
                    w.span,
                    &w.writer.key.qualname,
                    format!("{class_qualname}.{}->{p_name}", w.attr),
                    format!(
                        "`{}` {} `self.{}`, read by `@cached_property` `{p_name}`, without invalidating it",
                        w.writer.key.qualname,
                        if w.rebinds { "rebinds" } else { "mutates" },
                        w.attr
                    ),
                    Some(format!(
                        "invalidate it after the change with `del self.{p_name}`, or `self.__dict__.pop(\"{p_name}\", None)` when it may not be computed yet"
                    )),
                    &[],
                ) {
                        d.certainty = crate::premises::tier("MUT101", w.exact).at_most(d.certainty);
                        d.key_qualname = Some(format!("{class_qualname}.{p_name}"));
                        // The member written, as `MUT208` names it: the attribute of the
                        // writer's class.
                        d.finding = (cx.index.summary(&w.writer.key))
                            .and_then(|s| s.owner_class_qualname.as_deref())
                            .map(|class| format!("{}.{class}.{}", w.writer.key.module, w.attr));
                    }
                }
                if read {
                    stale.entry(&w.prop.key).or_default().push(w);
                }
            },
        );
    }
    if report_reads {
        reads.report(cx, &stale, &sites, out);
    }
}

/// A write `MUT101` finds, whatever is selected: the cached property, the writer, the attribute,
/// the write, and the project classes whose instances run the writer (`MUT111` reports the
/// readers of their instances).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct StaleWriteKey {
    pub prop: FuncKey,
    pub writer: FuncKey,
    pub attr: String,
    pub span: Span,
    pub running: BTreeSet<String>,
    /// The write's `MUT101` report is exact (a reader's `MUT111` tier reads it).
    pub exact: bool,
    /// The write is exact for the instances test code may hold.
    pub exact_in_tests: bool,
    /// A reader's `MUT111` after the write is exact, which the other definitions of the writer's
    /// name decide too.
    pub read_exact: bool,
    /// The same for a reader in test code.
    pub read_exact_in_tests: bool,
}

/// The writes `MUT101` finds in the methods of the files `wanted` admits, by file, whatever is
/// selected. The language server re-checks the readers of a property (`MUT111`) when the writes
/// of a file change.
pub fn stale_writes_by_file(
    index: &ProjectIndex,
    decls: &ProjectDecls,
    kb: &EffectiveEcosystemKb,
    wanted: impl Fn(&Path) -> bool,
) -> FxHashMap<PathBuf, BTreeSet<StaleWriteKey>> {
    let classes = ClassMethods::new(&[], index);
    let sites = std::cell::OnceCell::new();
    let mut out: FxHashMap<PathBuf, BTreeSet<StaleWriteKey>> = FxHashMap::default();
    for (class, methods) in &classes.by_class {
        let family = classes.family(decls, class);
        if !family.iter().any(|m| wanted(m.path)) {
            continue;
        }
        let init_called = private_methods_called_from_init(index, &family);
        let writers = |m: &Method<'_>| wanted(m.path);
        stale_writes(
            index,
            decls,
            kb,
            methods,
            &family,
            &init_called,
            &sites,
            writers,
            |w| {
                out.entry(w.writer.path.to_path_buf())
                    .or_default()
                    .insert(StaleWriteKey {
                        prop: w.prop.key.clone(),
                        writer: w.writer.key.clone(),
                        attr: w.attr.to_owned(),
                        span: w.span,
                        running: stale_reads::classes_running(
                            index,
                            decls,
                            kb,
                            &w.writer.key,
                            w.prop.name(),
                            Asker::Tests,
                        ),
                        exact: w.exact,
                        exact_in_tests: w.exact_in_tests,
                        read_exact: w.read_exact,
                        read_exact_in_tests: w.read_exact_in_tests,
                    });
            },
        );
    }
    out
}

/// Whether a function's summary says that it invalidates the cached property `prop` somewhere
/// (`del self.prop`, `self.__dict__.pop("prop")`, `self.__dict__.clear()`, also through its
/// `self` calls).
fn invalidates(s: &EffectSummary, prop: &str) -> bool {
    s.invalidates_cached.contains(prop) || s.invalidates_cached.contains("*")
}

/// Where a method invalidates the cached property `prop` of its own instance, where it reads
/// it (computing the value again), where it may store a value back under its name, and where it
/// may change what the getter reads: the steps of its flow for the name ([`FlowSteps`]), which
/// the summary of what a method returns holding walks too.
///
/// What the entry may hold at a point is a set of [`Hold`], one along each path, from the walk
/// over the blocks and the exception edges ([`at_block_starts`]): a value the getter computed
/// before (at the entry), nothing after an invalidation, a value a read computed after it, that
/// value after a write or call, a value a store put there, an open one after a `self` call heki
/// cannot tell about, and one from before that may remain after a function handed the instance
/// that may remove the entry. A read of a stored value returns it, and a store whose keys heki
/// cannot list may store nothing, so a store adds to what may be there.
struct CacheEvents {
    /// Per block, by instruction index in order, what each instruction does to the property's
    /// entry ([`EntryStep`]): `del self.prop` (also `delattr`), removing `"prop"` from
    /// `self.__dict__` (`pop`, `del`, `clear`), `self` calls, reads of `self.prop` (also with
    /// `getattr` or `hasattr` and the name), `self.prop = v` and the stores in `self.__dict__`
    /// that may put a value under `prop`, and the writes of other attributes, the stores and
    /// removals under other names, and the other calls.
    steps: Vec<Vec<(u32, EntryStep)>>,
    /// What the `self` calls and the project calls handed the instance at each span leave of the
    /// entry ([`ProjectIndex::call_leaves_cached`], joined over the sites of the span: a
    /// `finally` body is built once per way out of its `try`), an open answer read as the rule
    /// reads it ([`OpenCall`]).
    calls: FxHashMap<Span, CallLeaves>,
    /// Per block, whether every normal path from its start to a return passes an invalidation.
    covered: Vec<bool>,
    /// Per block, what the entry may hold at its start. A block no path enters holds nothing.
    at_start: Vec<Holds>,
    /// Per block, whether the property's entry is gone whenever the block is entered
    /// ([`heki_effect::FlowBlock::removed_on_entry`]).
    removed_on_entry: Vec<bool>,
    /// Per block, the successor its branch enters only where the property's entry is absent
    /// ([`heki_effect::FlowBlock::lacks_along`]): no value is there along that edge.
    lacking: Vec<Option<usize>>,
}

/// What a write of the cached property's input finds ([`CacheEvents::cover`]).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Cover {
    /// No value is left behind on any normal path.
    Covered,
    /// A value may be left behind. `stored`: it may be one a store put back after the
    /// invalidation, which no getter computed from the attribute, so the exact claim does not
    /// hold for it. `open`: heki cannot tell whether one is there (a value from before that may
    /// remain after a function handed the instance, [`Hold::MayRemain`]), and the exact claim
    /// does not hold either.
    Uncovered { stored: bool, open: bool },
}

/// What a `self` call of a method that removes the property's entry leaves where heki cannot
/// tell whether it may return with the entry held ([`heki_effect::ReturnsHolding::open`]), as each
/// rule reads [`CacheEvents`].
#[derive(Clone, Copy)]
enum OpenCall {
    /// An invalidation: `MUT101` reports no write it would cover.
    Invalidates,
    /// An open value ([`Hold::Open`]): `MUT111` keeps the read it may come before, with no exact
    /// claim standing on it.
    MayInvalidate,
}

impl CacheEvents {
    /// The facts of `method` (its file and key) for `prop`, from its flow `flow` and the call
    /// sites of the project by caller (`sites`, built once by the first method that makes a
    /// `self` call).
    fn of<'a>(
        index: &'a ProjectIndex,
        sites: &std::cell::OnceCell<SitesByCaller<'a>>,
        (path, method): (&Path, &FuncKey),
        flow: &CacheFlow,
        prop: &str,
        open_call: OpenCall,
    ) -> Self {
        // What the calls of the method do to the property, by span.
        let calls_made = (flow.blocks.iter().flat_map(|b| &b.events))
            .any(|(_, event)| matches!(event, CacheEvent::SelfCall(_) | CacheEvent::Calls(_)));
        let mut calls: FxHashMap<Span, CallLeaves> = FxHashMap::default();
        let own_sites = (calls_made.then(|| sites.get_or_init(|| crate::sites_by_caller(index))))
            .and_then(|sites| sites.get(method))
            .into_iter()
            .flatten()
            .filter(|(p, _)| *p == path)
            .map(|(_, site)| *site);
        for site in own_sites.filter(|site| site.recv_is_self || heki_effect::hands_instance(site))
        {
            let mut left = index.call_leaves_cached(site, prop);
            // An open answer is given only for a call of a method that removes the entry, which
            // `MUT101` takes as an invalidation where the call returns. A value that may remain
            // after a function handed the instance, here or in a `self` method called, is none: a
            // write before it stays reported, as before any call that may remove the entry. Where
            // the call raises, heki cannot tell either (a decorator may raise before the method
            // runs): a write in the handler stays reported, with no exact claim.
            if matches!(open_call, OpenCall::Invalidates) {
                left.holding.open = false;
            }
            let leaves = calls.entry(site.span).or_default();
            *leaves = leaves.join(left);
        }
        // A name the flow does not name sees only what every name sees.
        let name = (flow.names.iter().position(|n| n == prop))
            .and_then(|i| u32::try_from(i).ok())
            .unwrap_or(u32::MAX);
        let flow_steps = FlowSteps::of(flow);
        let n = flow.blocks.len();
        let mut out = Self {
            steps: (0..n)
                .map(|b| flow_steps.of_block(b, Some(name)).collect())
                .collect(),
            calls,
            covered: Vec::new(),
            at_start: Vec::new(),
            removed_on_entry: (flow.blocks.iter())
                .map(|b| b.removed_on_entry.contains(&name))
                .collect(),
            lacking: (flow.blocks.iter())
                .map(|b| match b.lacks_along {
                    Some((succ, lacking)) if lacking == name => Some(succ.0 as usize),
                    _ => None,
                })
                .collect(),
        };
        let budget = Budget::unmetered("mut_rules::CacheEvents");
        // Open: every write is covered, and none is reported.
        out.covered = out.covered(flow, &budget).open_means(vec![true; n]);
        let after = |at: Holds, step: EntryStep| out.after(at, step);
        let raised = |at: Holds, step: EntryStep| at.raised(step, |span| out.leaves(span));
        // Open: no value at any block, and no write or read is reported.
        out.at_start = at_block_starts(flow, &flow_steps, Some(name), &budget, after, raised)
            .map(|holds| holds.at_start)
            .open_means(vec![Holds::default(); n]);
        out
    }

    /// What the `self` calls at `span` leave: what every call leaves when heki has no site for
    /// it, the entry as it was.
    fn leaves(&self, span: Span) -> CallLeaves {
        (self.calls.get(&span).copied()).unwrap_or(CallLeaves::KEEPS)
    }

    /// What the entry may hold after `step` ([`Holds::after`]).
    fn after(&self, at: Holds, step: EntryStep) -> Holds {
        at.after(step, |span| self.leaves(span))
    }

    /// `step` invalidates the property whenever it runs ([`EntryStep::removes_on_every_path`]).
    fn invalidates(&self, step: EntryStep) -> bool {
        step.removes_on_every_path(|span| self.leaves(span))
    }

    /// [`Self::covered`] of every block. A block is not covered when it invalidates nothing and
    /// returns, or has a successor not covered along an edge the entry may be held on: the blocks
    /// a return reaches backward through blocks that invalidate nothing.
    fn covered(&self, flow: &CacheFlow, budget: &Budget) -> Answer<Vec<bool>> {
        let n = flow.blocks.len();
        let invalidates: Vec<bool> = (0..n)
            .map(|i| {
                self.steps[i]
                    .iter()
                    .any(|(_, step)| self.invalidates(*step))
                    || self.removed_on_entry[i]
            })
            .collect();
        let mut preds: Vec<Vec<usize>> = vec![Vec::new(); n];
        for (i, b) in flow.blocks.iter().enumerate() {
            for s in &b.succs {
                preds[s.0 as usize].push(i);
            }
        }
        let mut covered = vec![true; n];
        let returns = (0..n).filter(|i| flow.blocks[*i].returns && !invalidates[*i]);
        let back = |i: usize, out: &mut Vec<usize>| {
            out.extend(
                preds[i]
                    .iter()
                    .filter(|p| !invalidates[**p] && !self.lacks(**p, i)),
            );
        };
        reach(budget, returns, back, |i| {
            covered[i] = false;
            Visit::<()>::Expand
        })
        .map(|_| covered)
    }

    /// What the write at instruction `index` of `block` leaves behind on the normal paths: the
    /// property is invalidated on every path after it, or no value is there on any path to it
    /// (invalidated, and nothing read or stored again since), or a value may be.
    fn cover(&self, flow: &CacheFlow, block: BlockId, index: u32) -> Cover {
        if self.invalidated_after(flow, block, index) {
            return Cover::Covered;
        }
        let at = self.holding_before(block, index);
        let stored = at.has(Hold::Stored);
        let open = ![Hold::Kept, Hold::Computed, Hold::Changed]
            .into_iter()
            .any(|h| at.has(h));
        if at.computed_possible() || stored {
            Cover::Uncovered { stored, open }
        } else {
            Cover::Covered
        }
    }

    /// Every normal path from just after the instruction to a return passes an invalidation.
    /// Raising paths carry no obligation (as for `MUT208`), and a loop that never returns adds
    /// none.
    fn invalidated_after(&self, flow: &CacheFlow, block: BlockId, index: u32) -> bool {
        let mut later = self.steps[block.0 as usize]
            .iter()
            .filter(|(i, _)| *i > index);
        later.any(|(_, step)| self.invalidates(*step)) || self.covered_after_block(flow, block)
    }

    /// Every normal path from the end of `block` to a return passes an invalidation: it does
    /// not return, and each successor is covered or reached along an edge that lacks the entry.
    fn covered_after_block(&self, flow: &CacheFlow, block: BlockId) -> bool {
        let b = &flow.blocks[block.0 as usize];
        let covered =
            |s: &BlockId| self.covered[s.0 as usize] || self.lacks(block.0 as usize, s.0 as usize);
        !b.returns && b.succs.iter().all(covered)
    }

    /// Whether the edge from `block` to `succ` is one along which the entry is absent.
    fn lacks(&self, block: usize, succ: usize) -> bool {
        self.lacking[block] == Some(succ)
    }

    /// What the entry may hold just before the instruction `index` of `block`.
    fn holding_before(&self, block: BlockId, index: u32) -> Holds {
        let i = block.0 as usize;
        (self.steps[i].iter())
            .take_while(|(at, _)| *at < index)
            .fold(self.at_start[i], |at, (_, step)| self.after(at, *step))
    }

    /// The `self` calls of `block` (by span) where the entry may hold a value the method
    /// computed after removing it ([`Hold::Computed`], [`Hold::Changed`]), with a path from the
    /// call to a return that passes no invalidation ([`Self::invalidated_after`]), in one pass
    /// over the block.
    fn calls_holding_recomputed<'f>(
        &'f self,
        flow: &'f CacheFlow,
        block: BlockId,
    ) -> impl Iterator<Item = Span> + 'f {
        let i = block.0 as usize;
        let last_invalidation = (self.steps[i].iter())
            .filter(|(_, step)| self.invalidates(*step))
            .map(|(at, _)| *at)
            .max();
        let covered_after = self.covered_after_block(flow, block);
        let mut at = self.at_start[i];
        self.steps[i].iter().filter_map(move |&(index, step)| {
            let before = at;
            at = self.after(at, step);
            let EntryStep::SelfCall(span) = step else {
                return None;
            };
            let recomputed = before.has(Hold::Computed) || before.has(Hold::Changed);
            let invalidated = covered_after || last_invalidation.is_some_and(|l| l > index);
            (recomputed && !invalidated).then_some(span)
        })
    }

    /// [`Self::holding_before`] at each read of `block`, by instruction index, in one pass.
    fn holding_at_reads(&self, block: BlockId) -> Vec<(u32, Holds)> {
        let i = block.0 as usize;
        let mut at = self.at_start[i];
        let mut out = Vec::new();
        for &(index, step) in &self.steps[i] {
            if step == EntryStep::Reads {
                out.push((index, at));
            }
            at = self.after(at, step);
        }
        out
    }
}

/// The project callees the method `caller` calls on `self` where the entry of the cached
/// property `prop` may hold a value the caller computed after removing it ([`Holds::Computed`],
/// [`Holds::Changed`]), with a path from the call to a return that passes no invalidation: a
/// write of such a callee leaves that value stale when the caller returns.
fn called_holding_recomputed<'a>(
    index: &'a ProjectIndex,
    sites: &std::cell::OnceCell<SitesByCaller<'a>>,
    caller: &FuncKey,
    prop: &str,
) -> FxHashSet<&'a FuncKey> {
    let called = |path| {
        let flows = (index
            .files
            .get(path)
            .and_then(|f| f.cache_flows.get(caller)))
        .into_iter();
        let mut spans: FxHashSet<Span> = FxHashSet::default();
        for flow in flows.flatten() {
            let method = (path, caller);
            let events = CacheEvents::of(index, sites, method, flow, prop, OpenCall::Invalidates);
            for b in 0..flow.blocks.len() {
                let b = BlockId(u32::try_from(b).unwrap_or(u32::MAX));
                spans.extend(events.calls_holding_recomputed(flow, b));
            }
        }
        let own_sites = (sites
            .get_or_init(|| crate::sites_by_caller(index))
            .get(caller))
        .into_iter()
        .flatten()
        .filter(|(p, site)| *p == path && site.recv_is_self && spans.contains(&site.span));
        (own_sites.flat_map(|(_, site)| site.project_callees().iter().map(|bc| &bc.callee)))
            .collect()
    };
    index.file_of(caller).map(called).unwrap_or_default()
}

fn filter1_init(m: &Method<'_>, init_called: &FxHashSet<FuncKey>) -> bool {
    let name = m.name();
    INIT_METHODS.contains(&name)
        || ["_init_", "_configure_", "setup_", "_setup_"]
            .iter()
            .any(|prefix| name.starts_with(prefix))
        || (is_private(name) && init_called.contains(&m.key))
}

/// The project classes whose methods' `MUT101` / `MUT107` / `MUT112` / `MUT113` reports read
/// the summaries of the methods `changed` (a class family spans modules, see
/// [`ClassMethods::family`]): a changed `@cached_property` or `__hash__` (or a removed method) is
/// read for its own family, any changed method for the families of its ancestors and subclasses
/// that have either (the calls of every method decide which private methods only initialization
/// runs), a method overriding an inherited one for its own family, and any method for its own
/// family when a class of it has a generator suspending inside an iteration of its own containers
/// (`MUT113` reports the generator with the methods changing them, and with what its callers run
/// while it is suspended: the callees of a changed function, and the `callees` a function whose
/// call sites changed had before or has after the change, are read for the families of the
/// generators whose objects their calls may hand on, also through the functions handing them on in
/// turn). With `in_place_changes` (`MUT112` selected), every changed method is read for its own
/// family: a store in `self.<attr>` is reported when a method of the family changes the attribute
/// in place. A family's classes include the ancestors whose methods it inherits. A changed writer
/// is otherwise reported in its own file only.
pub fn family_readers(
    index: &ProjectIndex,
    decls: &ProjectDecls,
    changed: &[FuncKey],
    callees: &[&FuncKey],
    in_place_changes: bool,
) -> BTreeSet<String> {
    let has_reported_reads = |class: &String| {
        decls.methods_of(class).iter().any(|k| {
            k.qualname.ends_with(".__hash__")
                || index.summary(k).is_some_and(|s| s.is_cached_property)
        })
    };
    // Each class's methods are read once, whatever number of its methods changed.
    let mut suspending: FxHashMap<String, bool> = FxHashMap::default();
    let mut has_suspending_generator = |class: &String| {
        *suspending.entry(class.clone()).or_insert_with(|| {
            decls
                .methods_of(class)
                .iter()
                .any(|k| iterated_mutation::suspends(index, k))
        })
    };
    // Per changed class: the names of the methods its ancestors define, whether a class of its
    // family has a suspending generator, and the classes of its family with reported reads.
    let mut families: FxHashMap<String, (FxHashSet<String>, bool, Vec<String>)> =
        FxHashMap::default();
    let methods = changed.iter().filter_map(|key| {
        let (owner, name) = key.qualname.rsplit_once('.')?;
        let class = format!("{}.{owner}", key.module);
        decls.is_project_class(&class).then_some((key, class, name))
    });
    let mut roots = BTreeSet::new();
    for generator in iterated_mutation::generators_reached(index, changed, callees) {
        if let Some((owner, _)) = generator.qualname.rsplit_once('.') {
            roots.insert(format!("{}.{owner}", generator.module));
        }
    }
    for (key, class, name) in methods {
        if in_place_changes
            || name == "__hash__"
            || index.summary(key).is_none_or(|s| s.is_cached_property)
        {
            roots.insert(class.clone());
        }
        let (inherited, suspending, reported) =
            families.entry(class.clone()).or_insert_with(|| {
                let ancestors = decls.ancestors_of(&class);
                let inherited = ancestors
                    .iter()
                    .flat_map(|a| decls.methods_of(a))
                    .map(|k| mangling::member_name(&k.qualname).into_owned())
                    .collect();
                let family: Vec<String> = ancestors
                    .into_iter()
                    .chain(decls.subclasses_of(&class, Asker::Tests))
                    .chain([class.clone()])
                    .collect();
                let suspending = family.iter().any(&mut has_suspending_generator);
                let reported = family.into_iter().filter(has_reported_reads).collect();
                (inherited, suspending, reported)
            });
        // A method that overrides an inherited one (or stops doing so) changes which of the
        // ancestors' methods the class family inherits.
        if inherited.contains(name) || *suspending {
            roots.insert(class);
        }
        // Initialization, and the private helpers it alone calls, write nothing a cached
        // property or a hash reads.
        roots.extend(reported.iter().cloned());
    }
    let mut out = BTreeSet::new();
    for root in roots {
        out.extend(decls.subclasses_of(&root, Asker::Tests));
        // The methods a family inherits are reported in their ancestors' files.
        for class in std::iter::once(root.clone()).chain(decls.subclasses_of(&root, Asker::Tests)) {
            out.extend(decls.ancestors_of(&class));
        }
        out.insert(root);
    }
    out
}

/// Private methods `__init__` of the class family calls on `self` directly, and the private
/// methods only initialization runs through them: each project caller of such a method is an
/// `__init__` of the family or another one (`__init__` -> `self._load()` -> `self._decode()`).
fn private_methods_called_from_init(
    index: &ProjectIndex,
    family: &[&Method<'_>],
) -> FxHashSet<FuncKey> {
    let inits: Vec<&Method<'_>> = family
        .iter()
        .copied()
        .filter(|m| m.name() == "__init__")
        .collect();
    let self_callees = |path: &Path, caller: &FuncKey| -> Vec<FuncKey> {
        index
            .files
            .get(path)
            .into_iter()
            .flat_map(|f| &f.call_sites)
            .filter(|s| s.caller == *caller && s.recv_is_self)
            .flat_map(|s| s.project_callees())
            .filter(|c| is_private(&c.callee.qualname))
            .map(|c| c.callee.clone())
            .collect()
    };
    let mut out: FxHashSet<FuncKey> = inits
        .iter()
        .flat_map(|init| self_callees(init.path, &init.key))
        .collect();
    let mut only_init: FxHashSet<FuncKey> = inits.iter().map(|m| m.key.clone()).collect();
    let mut work: Vec<(&Path, FuncKey)> = inits.iter().map(|m| (m.path, m.key.clone())).collect();
    while let Some((path, caller)) = work.pop() {
        for callee in self_callees(path, &caller) {
            let runs_only_there = !only_init.contains(&callee)
                && index
                    .reverse_call_graph
                    .get(&callee)
                    .is_some_and(|callers| callers.iter().all(|k| only_init.contains(k)));
            if runs_only_there && let Some(p) = index.file_of(&callee) {
                only_init.insert(callee.clone());
                out.insert(callee.clone());
                work.push((p, callee));
            }
        }
    }
    out
}

mod allowed_examples;
mod guarded_by;
mod held_by_callers;
mod kept_values;
mod lost_changes;
mod sentinel_copies;
mod stale_reads;
mod unset_restores;

use allowed_examples::{
    AllowedExamples, ExampleTable, contract_help, place_functions, placed_functions,
};
pub use allowed_examples::{EXAMPLE_RULES, ExampleOwners, example_digest, example_digests};
use guarded_by::{HeldLocks, LockSpec};
pub(crate) use guarded_by::{guards_reads, guards_writes};
pub(crate) use held_by_callers::{CALLER_DEPTH, HeldLock, LockedCall, every_call_holds};
pub use kept_values::{kept_removals_in, lazy_setup_files};
pub(crate) use lost_changes::mut119;
pub(crate) use sentinel_copies::mut118;
pub use sentinel_copies::{SentinelTestKey, deep_copy_files, sentinel_tests_in};
pub(crate) use stale_reads::MethodsRun;
pub(crate) use unset_restores::mut121;

// ==================================================================================== MUT201

/// A `Class.attr` contract target (`write-owners`, `read-owners`, `effect-boundaries`), or
/// an entry of the container an attribute holds (`Class.attr["key"]`), or the items of the
/// instances of a class holding items (`Class[*]`, `Class["key"]`), write targets only, or a
/// name of a module's namespace (`pkg.api:LIMIT`, `pkg.api:*`; `write-owners` and
/// `read-owners`).
#[derive(Clone, PartialEq)]
pub(crate) struct ContractTarget {
    /// The configured text (diagnostic target and baseline key).
    pub text: String,
    /// The attribute pattern; `None` for a target naming the items ([`ITEMS_ATTR`]), which no
    /// attribute pattern names. A namespace target's names no class: on an object of unknown
    /// class it is the name of any (`def f(m): m.run = g`).
    attr: Option<MemberPattern>,
    /// The entry key of an item target.
    pub key: Option<String>,
    /// Project classes (fqn) the class pattern names, plus all their subclasses: the
    /// target's class family. Empty for a namespace target.
    pub classes: FxHashSet<String>,
    /// The whole pattern of a namespace target, which names the name of the modules its
    /// module part names, as a definition there is named.
    namespace: Option<DottedPattern>,
    /// The `exclude` entries of a selector table: the members they name are not the target's.
    pub(crate) exclude: Vec<ContractTarget>,
    /// The target is a selector table, whose text names no one member: an effect boundary's
    /// report names the member it matched ([`Self::is_table`]).
    table: bool,
}

/// What holds a member an access heki cannot tie to a class writes or reads
/// ([`ContractTarget::allows_member`]).
#[derive(Clone, Copy)]
pub(crate) enum MemberHolder<'s> {
    /// An instance of the project class (fqn).
    Class(&'s str),
    /// The namespace of the project module (fqn).
    Module(&'s str),
}

/// The `module:name` of a dotted target that Python reads as a name of a project module's
/// namespace: the part before its last dot is a module (`is_module`, the longest prefix that is
/// one, as the rest is one name) and it names no item: `pkg.api.LIMIT` is `pkg.api:LIMIT`. A
/// glob covers the module and the modules below it: `pkg.api.*` is `pkg.api.*:*`. Where both a
/// module and a name of its package are named so, the configuration is refused
/// ([`crate::unmatched::Ambiguity`]). A table of module names comes as its pattern, its
/// module glob and its name apart (`pkg.*:REGISTRY`, [`heki_env::NamesTable::pattern`]).
pub(crate) fn namespace_form(text: &str, is_module: impl Fn(&str) -> bool) -> Option<String> {
    if split_item(text).is_some() || text.ends_with(ITEMS_ATTR) {
        return None;
    }
    if let Some((_, name)) = text.split_once(':') {
        return (!name.contains('.')).then(|| text.to_owned());
    }
    let (module, name) = split_last_dot(text)?;
    if has_glob_syntax(module) || !is_module(module) {
        return None;
    }
    Some(match name {
        "*" => format!("{module}.*:*"),
        _ => format!("{module}:{name}"),
    })
}

/// The names of the classes of `all` that `holder` names, without their leading underscores.
fn holder_names(holder: &DottedPattern, all: &ContractClasses) -> FxHashSet<String> {
    all.named_by(holder)
        .map(|c| written_name(c).to_owned())
        .collect()
}

/// The names the classes `classes` (fqns) of `all` are written with ([`written_name`]).
fn written_names(classes: &FxHashSet<String>, all: &[ContractClass]) -> FxHashSet<String> {
    let held = all.iter().filter(|c| classes.contains(&c.fqn));
    held.map(|c| written_name(c).to_owned()).collect()
}

/// The name class `c` is written with in its class statement, without its leading underscores.
pub(crate) fn written_name(c: &ContractClass) -> &str {
    let qualname = c.qualname.as_deref().unwrap_or(&c.fqn);
    let name = qualname.rsplit('.').next().unwrap_or(qualname);
    name.trim_start_matches('_')
}

impl ContractTarget {
    /// A target naming the members `attr` of the classes `classes` (fqns), apart from those
    /// `exclude` names: a selector table's.
    pub(crate) fn members(
        text: String,
        (classes, attr): (FxHashSet<String>, MemberPattern),
        key: Option<String>,
        exclude: Vec<ContractTarget>,
    ) -> Self {
        Self {
            text,
            attr: Some(attr),
            key,
            classes,
            namespace: None,
            exclude,
            table: true,
        }
    }

    /// Whether the target is a selector table ([`Self::members`]).
    pub(crate) fn is_table(&self) -> bool {
        self.table
    }

    /// Whether the target names attribute `attr` of `class`, as a whole or, for an item target,
    /// with its own key ([`Self::matches_entry`]).
    pub fn matches(&self, class: &str, attr: &str) -> bool {
        self.matches_entry(class, attr, self.key.as_deref())
    }

    /// Whether the target names the write of `attr` of `class` with the constant key `key`
    /// (`None`: a store of the whole attribute, or of an entry with a key computed at run time):
    /// its class and attribute, its key when it has one, and no `exclude` entry naming the same
    /// write. Each `exclude` entry, a table too, is matched by this test, so a key is followed at
    /// every level: an entry with a key leaves out the writes of that entry only, and a table in
    /// `exclude` leaves in what its own `exclude` names.
    pub(crate) fn matches_entry(&self, class: &str, attr: &str, key: Option<&str>) -> bool {
        self.classes.contains(class)
            && self.matches_attr(attr)
            && (self.key.as_deref()).is_none_or(|k| key == Some(k))
            && !self.excludes(class, attr, key)
    }

    /// Whether an `exclude` entry names the write of `attr` of `class` with the key `key`
    /// ([`Self::matches_entry`]).
    fn excludes(&self, class: &str, attr: &str, key: Option<&str>) -> bool {
        (self.exclude.iter()).any(|e| e.matches_entry(class, attr, key))
    }

    /// The keys that tell the writes of the target apart for [`Self::matches_entry`]: its own key,
    /// or, without one, the key of each `exclude` entry at any depth and `None`, which stands for
    /// a store of the whole attribute and for every key no entry names alike.
    pub(crate) fn keys_told_apart(&self) -> Vec<Option<&str>> {
        fn named<'t>(t: &'t ContractTarget, out: &mut Vec<Option<&'t str>>) {
            for e in &t.exclude {
                out.push(e.key.as_deref());
                named(e, out);
            }
        }
        if let Some(key) = &self.key {
            return vec![Some(key)];
        }
        let mut out = vec![None];
        named(self, &mut out);
        out
    }

    /// The target or one of the entries of its `exclude`, at any depth, that names an entry of a
    /// container or the items of a class.
    pub(crate) fn first_keyed(&self) -> Option<&ContractTarget> {
        if self.key.is_some() || self.names_items() {
            return Some(self);
        }
        self.exclude.iter().find_map(ContractTarget::first_keyed)
    }

    /// Whether a namespace target names `access`, the `module:name` of an access of a name of a
    /// module's namespace ([`AccessKind::NamespaceRead`], [`AccessKind::OwnGlobalRead`]).
    pub(crate) fn names_module_name(&self, access: &str) -> bool {
        (self.namespace.as_ref()).is_some_and(|p| namespace_matches(p, access))
    }

    /// Whether the target names the items of its classes' instances (`Class[*]`).
    pub(crate) fn names_items(&self) -> bool {
        self.attr.is_none()
    }

    /// Whether a write heki cannot tie to a class may write the target (`MUT205`, an effect
    /// boundary's `unresolved-writes`): an attribute named like it on an object of unknown
    /// class ([`Self::matches_on_unknown`], `family` telling what the target's class family has
    /// of a name), an attribute named at run time on an instance of its class family or on any
    /// object, or, for an items target, an item changed on an object of unknown class. Writing
    /// an attribute never stores an item, and changing an item writes no attribute. A name the
    /// family only may hold ([`Membership::May`]) is a new attribute of an object of unknown
    /// class, and `MUT201` reports a caller handing the write an instance of the family. A name
    /// built at run time is one the target names only when the constant text at its ends fits
    /// ([`MemberPattern::may_name`]), and one of a function the object has only when the target
    /// may hold a function (`function`, [`Self::may_hold_function`]).
    pub(crate) fn may_write_unresolved(
        &self,
        site: &UnresolvedWriteSite,
        family: impl FnOnce(&str) -> Membership,
        function: impl FnOnce() -> bool,
    ) -> bool {
        let named = || match (&self.attr, &site.name_ends) {
            (Some(pattern), Some(ends)) => pattern.may_name(ends),
            _ => !site.names_function || function(),
        };
        match &site.what {
            Unresolved::Receiver(attr) => {
                self.matches_on_unknown(attr, || family(attr)) == Membership::Has
            }
            Unresolved::Name(class) | Unresolved::Existing(class) => {
                !self.names_items() && self.classes.contains(class) && named()
            }
            // A write of a computed name on an object of unknown class is one of the target only
            // when some class may hold it: a namespace target names any object's, and a target
            // whose classes are none (a table naming its member through a constant heki cannot
            // read, or a class pattern matching no class) is no project object's.
            Unresolved::Anything => {
                !self.names_items()
                    && (self.namespace.is_some() || !self.classes.is_empty())
                    && named()
            }
            // Any name of the module: a namespace target naming a name of it.
            Unresolved::Module(module) => self.names_names_of(module) && named(),
            // A name of a module heki does not name: a namespace target naming the name, or any
            // namespace target for a name heki cannot read.
            Unresolved::AnyModule(name) => {
                self.namespace.is_some()
                    && name.as_deref().map_or_else(named, |n| self.matches_attr(n))
            }
            Unresolved::Items(key) => {
                self.names_items()
                    && match (&self.key, key) {
                        (Some(wanted), Some(written)) => wanted == written,
                        _ => true,
                    }
            }
        }
    }

    /// Whether `read` reads the target: its class and attribute, or, through a value typed with
    /// a project protocol declaring the attribute (an instance of it, or a class object typed
    /// `type[P]`; not the protocol class itself), the attribute of the classes implementing the
    /// protocol when all of them are of the target's class family ([`implemented_within`]) and
    /// the exclusions leave the attribute of one of them.
    pub(crate) fn matches_read(&self, decls: &ProjectDecls, read: &TypedFieldReadSite) -> bool {
        self.matches_read_through(decls, read, &std::cell::OnceCell::new())
    }

    /// [`Self::matches_read`], keeping in `through` the answer of the protocol test, which is
    /// the same for every target the read is tried against.
    pub(crate) fn matches_read_through(
        &self,
        decls: &ProjectDecls,
        read: &TypedFieldReadSite,
        through: &std::cell::OnceCell<bool>,
    ) -> bool {
        let (class, attr) = (read.class_qualname.as_str(), read.attr.as_str());
        // The protocol test first: it is a lookup, and the attribute pattern a glob.
        self.matches(class, attr)
            || *through.get_or_init(|| {
                (!read.class_object || read.implementer_class)
                    && decls.protocol_declares(class, attr)
            }) && self.matches_attr(attr)
                && implemented_within(decls, class, &self.classes)
                && (decls.protocol_implementers(class, Asker::Tests))
                    .is_some_and(|found| found.iter().any(|c| !self.excludes(c, attr, None)))
    }

    /// Whether a member the target names may hold a function: any of a glob or a namespace, else
    /// the attribute on a class of the family ([`ProjectDecls::may_hold_function`]).
    pub(crate) fn may_hold_function(&self, cx: &CheckContext<'_>) -> bool {
        let named = (self.attr.as_ref()).filter(|a| self.namespace.is_none() && !a.is_glob());
        let Some((attr, holders)) = named.and_then(|a| Some((a, a.holders.as_ref()?))) else {
            return true;
        };
        let text = attr.pattern.name().text();
        let names: BTreeSet<_> = holders.iter().map(|h| mangling::mangle(h, text)).collect();
        (self.classes.iter()).any(|c| {
            (names.iter()).any(|n| cx.decls.may_hold_function((c, &self.classes), n, cx.kb))
        })
    }

    /// Whether the attribute pattern matches `attr`, whatever the class: an attribute pattern
    /// never matches the items, which a glob would.
    pub fn matches_attr(&self, attr: &str) -> bool {
        match &self.attr {
            Some(pattern) => attr != ITEMS_ATTR && pattern.matches(attr),
            None => attr == ITEMS_ATTR,
        }
    }

    /// What an access of `attr` on an object of unknown class is of the target
    /// ([`MemberPattern::matches_on_unknown`], `family` telling what the target's class family
    /// has of `attr` after its exclusions, [`Self::family_members`]). With `exclude` entries a
    /// written-out name asks the family too: the exclusions may take it from every class having
    /// it.
    pub(crate) fn matches_on_unknown(
        &self,
        attr: &str,
        family: impl FnOnce() -> Membership,
    ) -> Membership {
        match &self.attr {
            Some(pattern) if !self.exclude.is_empty() && pattern.matches(attr) => family(),
            Some(pattern) => pattern.matches_on_unknown(attr, family),
            None => Membership::Lacks,
        }
    }

    /// What the class family has of the names the target's glob may name on an object of
    /// unknown class ([`GlobNames`]). `None` when its member is no glob and no `exclude` entry may
    /// take it from the classes, whose matches there take nothing of the family
    /// ([`Self::matches_on_unknown`]).
    pub(crate) fn glob_names(
        &self,
        members: &ClassMembers<'_>,
        decls: &ProjectDecls,
    ) -> Option<GlobNames> {
        let pattern = (self.attr.as_ref()).filter(|p| p.is_glob() || !self.exclude.is_empty())?;
        Some(self.family_members(members, decls).named_by(pattern))
    }

    /// What the class family has from project code of the names the target may name on an
    /// object of unknown class ([`ClassMembers::of_family`]), less what its `exclude` entries
    /// take. A name counts when the exclusions leave it to a class of the family having it, own
    /// or from a base ([`Self::leaves`]): which class such an object is of is unknown, but which
    /// members the target names is not. A written-out name counts unless the exclusions take it
    /// from every class having it, so one no class has from project code (given by a base
    /// outside the project, or by data) is matched by name, as without exclusions. An `exclude`
    /// entry names members of its own classes only, so the other classes of the family keep
    /// every name, and only the classes of the entries are judged name by name.
    pub(crate) fn family_members<'a, 'd>(
        &self,
        members: &ClassMembers<'a>,
        decls: &'d ProjectDecls,
    ) -> FamilyMembers<'d>
    where
        'a: 'd,
    {
        let family = self.classes.iter().map(String::as_str);
        if self.exclude.is_empty() {
            return members.of_family(decls, family);
        }
        let (judged, whole): (Vec<&str>, Vec<&str>) =
            family.partition(|c| self.exclude.iter().any(|e| e.classes.contains(*c)));
        let mut out = members.of_family(decls, whole.into_iter());
        let keys = self.keys_told_apart();
        let mut taken: FxHashSet<&str> = FxHashSet::default();
        let mut own: FxHashMap<String, Vec<&str>> = FxHashMap::default();
        for class in judged {
            for c in std::iter::once(class.to_owned()).chain(decls.ancestors_of(class)) {
                out.any |= members.may_have_any(decls, &c);
                let names = own
                    .entry(c)
                    .or_insert_with_key(|c| members.own_names(decls, c));
                for &name in &*names {
                    match self.leaves(&keys, class, name) {
                        true => out.names.insert(name),
                        false => taken.insert(name),
                    };
                }
            }
        }
        let written_out = self.attr.as_ref().filter(|p| !p.is_glob());
        out.by_name = written_out.is_some_and(|p| {
            let named = |names: &FxHashSet<&str>| names.iter().any(|n| p.matches(n));
            named(&out.names) || !named(&taken)
        });
        out
    }

    /// Whether the exclusions leave the member `attr` of `class`, a class of the family, to the
    /// target under one of the keys it tells apart (`keys`, [`Self::keys_told_apart`]): an access
    /// on an object of unknown class may be a write of any entry.
    fn leaves(&self, keys: &[Option<&str>], class: &str, attr: &str) -> bool {
        keys.iter().any(|&k| !self.excludes(class, attr, k))
    }

    /// Whether the target names members of project classes, so that an object of unknown class
    /// may be an instance of its family: a name of a module's namespace, a member of a class
    /// outside the project, or a class pattern naming no project class has none.
    pub(crate) fn names_project_members(&self) -> bool {
        !self.classes.is_empty()
    }

    /// Whether `class` is a class of the target's family whose member `attr` the exclusions
    /// leave to it ([`Self::leaves`]): the classes an access of `attr` on an object of unknown
    /// class may be one of the target through.
    pub(crate) fn keeps(&self, class: &str, attr: &str) -> bool {
        self.classes.contains(class)
            && (self.exclude.is_empty() || self.leaves(&self.keys_told_apart(), class, attr))
    }

    /// Whether a namespace target names names of the project module `module` (fqn).
    fn names_names_of(&self, module: &str) -> bool {
        (self.namespace.as_ref())
            .and_then(DottedPattern::module)
            .is_some_and(|m| m.is_match(module))
    }

    /// Whether the target, as an allowance, names the member `attr` of `holder` (`None`: a name
    /// computed at run time, which only a bare `*` names) as a whole, not one of its entries.
    /// A name of a module's namespace heki can read is a namespace write, never one it cannot
    /// tie, so a module holds a computed name only.
    pub(crate) fn allows_member(&self, holder: MemberHolder<'_>, attr: Option<&str>) -> bool {
        let every_member = || (self.attr.as_ref()).is_some_and(MemberPattern::names_every_member);
        self.key.is_none()
            && match (holder, attr) {
                (MemberHolder::Class(class), Some(attr)) => self.matches(class, attr),
                (MemberHolder::Class(class), None) => {
                    self.classes.contains(class) && every_member()
                }
                (MemberHolder::Module(module), _) => self.names_names_of(module) && every_member(),
            }
    }

    /// Whether the target, as an allowance, names the member `attr` of some class of `classes`
    /// ([`Self::allows_member`]), taking a step of `steps` for each class it asks about. It names
    /// members of its own classes only, so the smaller of the two families is asked, and none
    /// when its attribute pattern does not name `attr`.
    pub(crate) fn allows_member_of_some(
        &self,
        classes: &FxHashSet<String>,
        attr: Option<&str>,
        steps: &Budget,
    ) -> bool {
        if attr.is_some_and(|attr| !self.matches_attr(attr)) {
            return false;
        }
        let mut families = [&self.classes, classes];
        families.sort_by_key(|family| family.len());
        let [few, many] = families;
        (few.iter().inspect(|_| _ = steps.take(1)))
            .any(|c| many.contains(c) && self.allows_member(MemberHolder::Class(c), attr))
    }

    /// Whether `site` writes the target: its class and attribute, and for an item target the
    /// entry with its key (a write of the whole container, or with a computed key, writes the
    /// attribute only), apart from the writes its `exclude` entries name ([`Self::matches_entry`]).
    pub fn matches_write(&self, site: &TypedFieldWriteSite) -> bool {
        self.matches_entry(&site.class_qualname, &site.attr, site.key.as_deref())
    }
}

/// The targets of a contract (by index) the access by name `a` reads, or writes with
/// `writes`: a name of a module's namespace a namespace target names, or a name outside the
/// project `external` (the targets as such names, by the same index) names, with the key of an
/// entry a key pattern names. A target without a key covers the entries written under its name
/// too, as a `Class.attr` target covers the changes of the container the attribute holds.
pub(crate) fn access_hits(
    targets: &[ContractTarget],
    external: &FunctionMatchers,
    a: &ExternalAccess,
    writes: bool,
) -> Vec<usize> {
    let namespace = |targets: &[ContractTarget]| -> Vec<usize> {
        (targets.iter().enumerate())
            .filter(|(_, t)| t.names_module_name(&a.name))
            .map(|(k, _)| k)
            .collect()
    };
    match a.kind {
        AccessKind::NamespaceRead(_) if !writes => namespace(targets),
        AccessKind::NamespaceWrite(_) if writes => namespace(targets),
        AccessKind::Read if !writes => external.naming_external(&a.name),
        AccessKind::Write(_) if writes => (external.naming_external(&a.name).into_iter())
            .filter(|&k| {
                (targets[k].key.as_ref()).is_none_or(|pattern| {
                    (a.key.as_deref()).is_some_and(|key| key_matches(pattern, key))
                })
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// Whether the namespace pattern `p` names `access`, a `module:name` of
/// [`AccessKind::NamespaceRead`] or [`AccessKind::NamespaceWrite`].
fn namespace_matches(p: &DottedPattern, access: &str) -> bool {
    access
        .split_once(':')
        .is_some_and(|(module, name)| p.matches_def(&format!("{module}.{name}"), name))
}

/// Whether the key of an entry target outside the project, a glob (`pkg.*` of
/// `sys.modules["pkg.*"]`), names the constant key `key` whole.
fn key_matches(pattern: &str, key: &str) -> bool {
    DottedPattern::new(pattern, "write-owners.targets").is_ok_and(|p| p.matches_whole(key))
}

/// Whether an access through a value typed with the project protocol `protocol`, of a member
/// the protocol declares, is one of the class family `family` (a target's classes and their
/// subclasses): heki lists the project classes implementing the protocol, there is at least
/// one, and each is of the family. A protocol that classes outside the family implement too is
/// a type the family shares with them, as a base class is, and one without an implementation
/// in the project is no type of the family's. The lookup is one of the declarations' recorded
/// reads, so the language server checks the access again when a class starts or stops
/// implementing the protocol. Every implementing class counts, those of test modules too
/// ([`Asker::Tests`]): a contract target is matched once for the accesses of production and
/// test code alike.
pub(crate) fn implemented_within(
    decls: &ProjectDecls,
    protocol: &str,
    family: &FxHashSet<String>,
) -> bool {
    decls
        .protocol_implementers(protocol, Asker::Tests)
        .is_some_and(|found| !found.is_empty() && found.iter().all(|c| family.contains(c)))
}

/// The member a contract target names after its last dot (`fields` of `pkg.Model.fields`),
/// matched against an attribute name as its class holds it: as written in the class, and for a
/// private name (`__cache`) mangled with a class the target names (`_Model__cache`), or with
/// any class when the target names none (`__cache`).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct MemberPattern {
    pattern: DottedPattern,
    /// The names of the classes the target names, without their leading underscores; `None`
    /// when it names no class.
    holders: Option<FxHashSet<String>>,
}

impl MemberPattern {
    /// `text` held by the classes of `all` that `holder` names, or by any class without one.
    pub(crate) fn new(
        text: &str,
        holder: Option<&DottedPattern>,
        all: &ContractClasses,
        context: &'static str,
    ) -> Result<Self, RuleConfigError> {
        let holders = holder.map(|holder| holder_names(holder, all));
        Ok(Self {
            pattern: DottedPattern::new(text, context)?,
            holders,
        })
    }

    /// `text` held by the classes `classes` (fqns) of `all`.
    pub(crate) fn held_by(
        text: &str,
        classes: &FxHashSet<String>,
        all: &[ContractClass],
        context: &'static str,
    ) -> Result<Self, RuleConfigError> {
        Ok(Self {
            pattern: DottedPattern::new(text, context)?,
            holders: Some(written_names(classes, all)),
        })
    }

    pub(crate) fn matches(&self, attr: &str) -> bool {
        let named = |name: &str| self.pattern.matches(name);
        named(attr)
            || mangling::unmangled(attr).any(|(class, written)| {
                self.holders.as_ref().is_none_or(|h| h.contains(class)) && named(written)
            })
    }

    /// What an access of `attr` on an object of unknown class is of the member: none unless the
    /// pattern matches it, and for a glob, what the classes it is a member of have of `attr`
    /// from project code (`family`, [`ClassMembers`]). A glob is a rule about the members the
    /// project gives its classes: a name only a base outside the project gives them (`_replace`
    /// of a `NamedTuple`) is that base's API, which any object may have too.
    pub(crate) fn matches_on_unknown(
        &self,
        attr: &str,
        family: impl FnOnce() -> Membership,
    ) -> Membership {
        match (self.matches(attr), self.pattern.name().glob()) {
            (false, _) => Membership::Lacks,
            (true, None) => Membership::Has,
            (true, Some(_)) => family(),
        }
    }

    /// Whether the pattern may match a name with the constant text `ends` at its ends, as the
    /// code writes the name or as a class holds a private one (`_Parser__run`). Of a glob only the
    /// literal text at its own ends is compared, so `[!_]*` may match a name starting with `_x`.
    pub(crate) fn may_name(&self, ends: &NameEnds) -> bool {
        let text = self.pattern.name().text();
        let fits = |text: &str| {
            let Some(first) = text.find(GLOB_CHARACTERS).filter(|_| self.is_glob()) else {
                return ends.may_be(text);
            };
            let last = text.rfind(GLOB_CHARACTERS).map_or("", |at| &text[at + 1..]);
            let (first, head, tail) = (&text[..first], ends.head.as_str(), ends.tail.as_str());
            (first.starts_with(head) || head.starts_with(first))
                && (last.ends_with(tail) || tail.ends_with(last))
        };
        fits(text)
            || mangling::is_private(text)
                && (self.holders.as_ref())
                    .is_none_or(|h| h.iter().any(|class| fits(&mangling::mangle(class, text))))
    }

    /// Whether the pattern names members by a glob (`_*`, `[!_]*`).
    pub(crate) fn is_glob(&self) -> bool {
        self.pattern.name().glob().is_some()
    }

    /// Whether the text names no class holding the member (`reset`, `*_helper`): the member
    /// may be one of any class.
    pub(crate) fn names_any_class(&self) -> bool {
        self.holders.is_none()
    }

    /// Whether the pattern is a bare `*`, which also names a member whose name is computed at
    /// run time.
    pub(crate) fn names_every_member(&self) -> bool {
        self.pattern.module().is_none() && self.pattern.name().text() == "*"
    }
}

/// The member names project code gives the instances of project classes, which a glob target
/// matches on an object of unknown class ([`MemberPattern::matches_on_unknown`]): the names a
/// class declares ([`ProjectDecls::declared_names`]) and those the code writes on objects typed
/// with it, its project bases' too. A class whose module stores names heki cannot tell, or on
/// whose instances the code writes names computed at run time, may have any member, which only
/// an object known to be its instance holds ([`Membership::May`]). A name written on an object
/// of unknown class, named or computed at run time, gives no class a member: the object may be
/// one no project class makes (a mock, a fake, another library's object).
pub(crate) struct ClassMembers<'a> {
    /// The attributes and constant `__dict__` keys the code writes on objects typed with each
    /// class (fqn).
    written: FxHashMap<&'a str, FxHashSet<&'a str>>,
    /// The classes (fqn) the code writes names computed at run time on.
    computed: FxHashSet<&'a str>,
}

impl<'a> ClassMembers<'a> {
    /// The facts of the functions of `index` (each from its defining file).
    pub(crate) fn new(index: &'a ProjectIndex) -> Self {
        let mut out = Self {
            written: FxHashMap::default(),
            computed: FxHashSet::default(),
        };
        for (path, file) in &index.files {
            let defined = (file.functions.iter())
                .filter(|(k, _)| index.file_of(k) == Some(path.as_path()))
                .map(|(_, s)| &**s);
            for s in defined {
                for w in &s.typed_field_write_sites {
                    let class = w.class_qualname.as_str();
                    (out.written.entry(class).or_default()).insert(w.attr.as_str());
                }
                for w in &s.unresolved_write_sites {
                    match &w.what {
                        Unresolved::Name(class) => {
                            out.computed.insert(class.as_str());
                        }
                        // A name written on an object of unknown class is no class's, a name the
                        // instance has already adds none, and an item and a module's name are no
                        // member.
                        Unresolved::Receiver(_)
                        | Unresolved::Existing(_)
                        | Unresolved::Anything
                        | Unresolved::Items(_)
                        | Unresolved::Module(_)
                        | Unresolved::AnyModule(_) => {}
                    }
                }
            }
        }
        out
    }

    /// The names the classes of `family` (fqn) have from project code.
    pub(crate) fn of_family<'d, 'f>(
        &self,
        decls: &'d ProjectDecls,
        family: impl Iterator<Item = &'f str>,
    ) -> FamilyMembers<'d>
    where
        'a: 'd,
    {
        let mut out = FamilyMembers::default();
        let mut seen: FxHashSet<String> = FxHashSet::default();
        for class in family {
            for c in std::iter::once(class.to_owned()).chain(decls.ancestors_of(class)) {
                if !seen.insert(c.clone()) {
                    continue;
                }
                out.any |= self.may_have_any(decls, &c);
                out.names.extend(self.own_names(decls, &c));
            }
        }
        out
    }

    /// Whether the project class `class` (fqn) may have any member: its module stores names heki
    /// cannot tell, or the code writes names computed at run time on its instances.
    fn may_have_any(&self, decls: &ProjectDecls, class: &str) -> bool {
        self.computed.contains(class) || decls.adds_unnamed_attrs(class)
    }

    /// The names the project class `class` (fqn) has itself, not from a base: those it declares
    /// and those the code writes on objects typed with it.
    pub(crate) fn own_names<'d>(&self, decls: &'d ProjectDecls, class: &str) -> Vec<&'d str>
    where
        'a: 'd,
    {
        let mut names = decls.declared_names(class);
        names.extend(self.written.get(class).into_iter().flatten().copied());
        names
    }
}

/// The member names a family of project classes has from project code
/// ([`ClassMembers::of_family`]), or those a target names of it ([`ContractTarget::family_members`]).
#[derive(Default)]
pub(crate) struct FamilyMembers<'a> {
    names: FxHashSet<&'a str>,
    /// Some class of the family may have any member.
    any: bool,
    /// The target names its written-out name whether or not the family has it
    /// ([`ContractTarget::family_members`]).
    by_name: bool,
}

/// What a family of project classes has of a member name ([`FamilyMembers::membership`]), and
/// so what an access of the name on an object of unknown class is of a target naming the
/// family's members ([`ContractTarget::matches_on_unknown`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Membership {
    /// A class of the family has the name from project code: the access may be one of the
    /// target.
    Has,
    /// No class of the family has the name from project code, but one may have any member (it
    /// is given names computed at run time): only an object a path of project callers binds to
    /// an instance of the family may hold it. Any other object of unknown class is no more the
    /// family's than a mock or another library's object is.
    May,
    /// The family does not have the name.
    Lacks,
}

/// What a family whose names `has` takes, and of whose classes one may have any member when
/// `any`, has of the member `attr`, as written in its class or as the class holds it
/// (`_Parser__run`).
fn membership_of(has: impl Fn(&str) -> bool, any: bool, attr: &str) -> Membership {
    if has(attr) || mangling::unmangled(attr).any(|(_, written)| has(written)) {
        Membership::Has
    } else if any {
        Membership::May
    } else {
        Membership::Lacks
    }
}

impl<'a> FamilyMembers<'a> {
    /// What the family has of the member `attr` ([`membership_of`]).
    pub(crate) fn membership(&self, attr: &str) -> Membership {
        if self.by_name {
            return Membership::Has;
        }
        membership_of(|name| self.names.contains(name), self.any, attr)
    }

    /// What the family has of the names `pattern` may name on an object of unknown class
    /// ([`GlobNames`]): those it matches, and those written `__name`, which a class holds
    /// mangled (`_Parser__run` of `__run`) under a name it may match.
    pub(crate) fn named_by(&self, pattern: &MemberPattern) -> GlobNames {
        let named = |name: &&str| pattern.matches(name) || mangling::is_private(name);
        GlobNames {
            names: self
                .names
                .iter()
                .copied()
                .filter(named)
                .map(str::to_owned)
                .collect(),
            any: self.any,
            by_name: self.by_name,
        }
    }
}

/// What the class family of a target naming its members by a glob has of the names the glob may
/// name on an object of unknown class ([`FamilyMembers::named_by`]), kept with a contract parsed
/// once per state of the index: its judgment of such accesses reads nothing else of the code,
/// so two states giving each glob target the same names judge them alike.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct GlobNames {
    names: BTreeSet<String>,
    /// Some class of the family may have any member.
    any: bool,
    /// The target names its written-out name whether or not the family has it
    /// ([`FamilyMembers::by_name`]).
    by_name: bool,
}

impl GlobNames {
    /// What the family has of the member `attr` ([`FamilyMembers::membership`]).
    pub(crate) fn membership(&self, attr: &str) -> Membership {
        if self.by_name {
            return Membership::Has;
        }
        membership_of(|name| self.names.contains(name), self.any, attr)
    }
}

/// The member names of the project's classes, each with the classes having it as they declare
/// it or the code writes it on their objects ([`ClassMembers::own_names`]), or as a base outside
/// the project declares it for them (`update` of `class Cache(dict)`): whether a name a contract
/// names is one objects of classes it does not cover carry too, so that an access of the name on
/// an object of unknown class may be one of theirs (`unresolved = "unique"`, and the contracts
/// `heki recommend` proposes). A protocol has no objects of its own and a `TypedDict`'s keys are
/// items, so neither has any.
pub(crate) struct MemberNames<'d> {
    classes: FxHashMap<&'d str, Vec<String>>,
    /// Each class outside the project that project classes derive from, with those classes.
    outside: Vec<(&'d str, Vec<String>)>,
    decls: &'d ProjectDecls,
    kb: &'d EffectiveEcosystemKb,
}

impl<'d> MemberNames<'d> {
    pub(crate) fn new(
        index: &ProjectIndex,
        (decls, kb): (&'d ProjectDecls, &'d EffectiveEcosystemKb),
        members: &ClassMembers<'d>,
    ) -> Self {
        // A module with a stub and an implementation declares its classes in both.
        let all: BTreeSet<String> = (index.files.values())
            .flat_map(|f| (f.decls.classes.keys()).map(move |q| format!("{}.{q}", f.module_name)))
            .collect();
        let has_objects = |class: &str| !decls.is_protocol(class) && !decls.is_typed_dict(class);
        let mut classes: FxHashMap<&'d str, Vec<String>> = FxHashMap::default();
        for class in all.into_iter().filter(|c| has_objects(c)) {
            let mut names = members.own_names(decls, &class);
            names.sort_unstable();
            names.dedup();
            for name in names {
                classes.entry(name).or_default().push(class.clone());
            }
        }
        let mut outside: Vec<(&str, Vec<String>)> = (decls.outside_bases())
            .map(|base| {
                let subclasses = decls.subclasses_of(base, Asker::Tests);
                (
                    base,
                    subclasses.into_iter().filter(|c| has_objects(c)).collect(),
                )
            })
            .collect();
        outside.sort_unstable();
        Self {
            classes,
            outside,
            decls,
            kb,
        }
    }

    /// Whether a project class that `in_family` does not take (by fqn) has `name` too: it
    /// declares the name, the code writes it on its objects, or a base outside the project
    /// declares it ([`ProjectDecls::external_declares`]).
    pub(crate) fn others_have(&self, name: &str, in_family: impl Fn(&str) -> bool) -> bool {
        (self.classes.get(name)).is_some_and(|classes| classes.iter().any(|c| !in_family(c)))
            || (self.outside.iter()).any(|(base, classes)| {
                classes.iter().any(|c| !in_family(c))
                    && self.decls.external_declares(base, name, self.kb)
            })
    }

    /// Whether `name` is a member of only the project classes `in_family` takes (by fqn): no
    /// other class has it, and unless `named` (a contract names it as theirs), one of them has it.
    pub(crate) fn only_family_has(
        &self,
        name: &str,
        named: bool,
        in_family: impl Fn(&str) -> bool,
    ) -> bool {
        !self.others_have(name, in_family) && (named || self.classes.contains_key(name))
    }
}

/// The targets of one contract `site` writes (by index): the item targets naming the entry it
/// changes when there are any, else the attribute targets, so a write of one entry is reported
/// once, under its most specific target. A copy of a callee's write with the key a call passes
/// ([`TypedFieldWriteSite::passed`]) hits item targets only: the callee's own site is the write
/// of the attribute.
///
/// The write is judged as the ownership attribution charges it ([`attributed`]) in the code of
/// `function`, whose summary holds `site`: the site charged comes back with the hits, so a report
/// names what was written.
pub(crate) fn write_hits<'s, 't, 'h>(
    cx: &CheckContext<'h>,
    function: &FuncKey,
    targets: &'t [ContractTarget],
    site: &'s TypedFieldWriteSite,
) -> (Cow<'s, TypedFieldWriteSite>, Vec<Hit<'t, 'h>>) {
    match attributed(cx.decls, function, site) {
        Some(site) => {
            let hits = target_hits(cx, function, targets, &site);
            (site, hits)
        }
        None => (Cow::Borrowed(site), Vec::new()),
    }
}

/// A target a write hits, by index, with the other attribute it hits the target through
/// ([`target_hits`]): `None` when the write hits it in the attribute it names alone.
pub(crate) type Hit<'t, 'h> = (usize, &'t ContractTarget, Option<(&'h str, &'h str)>);

/// The targets a write the ownership attribution already charged ([`attributed`]) in the code
/// of `function` hits ([`write_hits`]). A change in place of a container another attribute
/// holds too ([`SharedHolders::others`]) changes that attribute's object: it hits the targets of
/// that attribute, and the hit names it. A rebinding changes the attribute it names alone.
fn target_hits<'t, 'h>(
    cx: &CheckContext<'h>,
    function: &FuncKey,
    targets: &'t [ContractTarget],
    site: &TypedFieldWriteSite,
) -> Vec<Hit<'t, 'h>> {
    let holders = shared_holders(cx);
    let others = if site.kind.rebinds() {
        Vec::new()
    } else {
        let setting_up = || sets_up_holder(cx, function, site);
        holders.others(cx.decls, &site.class_qualname, &site.attr, setting_up)
    };
    let key = site.key.as_deref();
    // The holder named is the first by name the target matches, the same in every check.
    let through = |t: &ContractTarget| {
        (others.iter().copied())
            .filter(|&id| {
                let (class, attr) = holders.member(id);
                t.matches_entry(class, attr, key)
            })
            .min()
            .map(|id| holders.member(id))
    };
    let hits: Vec<Hit<'t, 'h>> = (targets.iter().enumerate())
        .filter(|(_, t)| t.key.is_some() || !site.passed)
        .filter_map(|(i, t)| {
            let through = through(t);
            (through.is_some() || t.matches_write(site)).then_some((i, t, through))
        })
        .collect();
    // The targets naming the attribute written come first, each group preferring its entry
    // targets: a report takes the first hit, and the writes of two attributes keep their
    // reports apart.
    let (direct, shared): (Vec<_>, Vec<_>) =
        (hits.into_iter()).partition(|(_, t, _)| t.matches_write(site));
    let mut hits = entry_targets_first(direct);
    hits.extend(entry_targets_first(shared));
    hits
}

/// The hits of entry targets among `hits` when there are some, else `hits`: a write of an entry
/// a target names is that target's.
fn entry_targets_first<'t, 'h>(hits: Vec<Hit<'t, 'h>>) -> Vec<Hit<'t, 'h>> {
    if hits.iter().any(|(_, t, _)| t.key.is_some()) {
        hits.into_iter()
            .filter(|(_, t, _)| t.key.is_some())
            .collect()
    } else {
        hits
    }
}

mod shared_holders;
pub(crate) use shared_holders::SharedHolders;

/// Whether the write `site` in `function` is part of the initialization of the object holding
/// the attribute: an initializer of its class or a subclass on its own `self`
/// ([`initializes_own_self`]). The object fills its container there before it hands it on.
fn sets_up_holder(cx: &CheckContext<'_>, function: &FuncKey, site: &TypedFieldWriteSite) -> bool {
    cx.index.summary(function).is_some_and(|s| {
        initializes_own_self(function, s, site.obj_params)
            && (s.owner_class_qualname.as_deref()).is_some_and(|owner| {
                let owner = format!("{}.{owner}", function.module);
                cx.decls.derives_from(&owner, &site.class_qualname)
            })
    })
}

/// The holders of shared containers of the index ([`SharedHolders`]), built once per state.
pub(crate) fn shared_holders<'h>(cx: &CheckContext<'h>) -> &'h SharedHolders {
    (cx.shared_tables().shared_holders).get_or_init(|| SharedHolders::new(cx))
}

/// The attribute, as `(class, attr)`, a hit of the target `t` names ([`Hit`]): the one the
/// write `site` names when `t` covers it, else the other attribute holding the object it
/// changes, `through`.
pub(crate) fn hit_member<'a>(
    t: &ContractTarget,
    site: &'a TypedFieldWriteSite,
    through: Option<(&'a str, &'a str)>,
) -> (&'a str, &'a str) {
    let named = (&*site.class_qualname, &*site.attr);
    through.filter(|_| !t.matches_write(site)).unwrap_or(named)
}

/// How a report of a write of the target `t` through the attribute `site` writes names the
/// object it changes when the attribute `holder` holds it too ([`Hit`]): that other
/// instances of the class hold it (the holder is the attribute itself, or the same attribute
/// of a base), the other attribute holding it, or the attribute written through.
fn shared_text(
    decls: &ProjectDecls,
    t: &ContractTarget,
    (class, attr): (&str, &str),
    site: &TypedFieldWriteSite,
) -> String {
    if attr == site.attr && decls.derives_from(&site.class_qualname, class) {
        return format!(", an object other `{class}` instances hold too,");
    }
    if t.matches_write(site) {
        return format!(
            ", an object `{}` holds too,",
            member_text(class, attr, None)
        );
    }
    let through = member_text(&site.class_qualname, &site.attr, None);
    format!(" through `{through}`, which holds the same object,")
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
/// property runs its setter, whose own writes are recorded where it runs, and a helper's write
/// on a property with a setter may be such a rebinding: both stay the property's. The getters
/// are those the code of `function` may run ([`kept_values::asker_of`]): a test subclass
/// overriding the property changes no production write.
pub(crate) fn attributed<'s>(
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
            let asker = kept_values::asker_of(decls, function);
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

/// The class pattern and the key of a target naming the items of the instances of a class:
/// `Class[*]` (every item) and `Class["key"]` (one entry) where `Class` has no dot or names a
/// project class (`names_class`); `None` for a `Class.attr` or `Class.attr["key"]` target.
pub(crate) fn items_target(
    text: &str,
    names_class: impl FnOnce(&str) -> bool,
) -> Option<(&str, Option<&str>)> {
    if let Some(class) = text.strip_suffix(ITEMS_ATTR) {
        return Some((class, None));
    }
    let (base, key) = split_item(text)?;
    (split_last_dot(base).is_none() || names_class(base)).then_some((base, Some(key)))
}

/// `Class.attr["key"]` / `Class.attr['key']` -> (`Class.attr`, `key`).
pub(crate) fn split_item(text: &str) -> Option<(&str, &str)> {
    let quote = match text.as_bytes() {
        [.., q @ (b'"' | b'\''), b']'] => char::from(*q),
        _ => return None,
    };
    let open = format!("[{quote}");
    let start = text.rfind(&open)?;
    let key = text.get(start + 2..text.len() - 2)?;
    (!key.contains(quote)).then_some((&text[..start], key))
}

/// Every project class, with its qualname, sorted by fqn: one table per state of the index
/// ([`crate::ProjectShared`]), which every contract of the check shares.
pub(crate) fn project_classes(cx: &CheckContext<'_>) -> Arc<ContractClasses> {
    let build = || {
        let mut all: Vec<ContractClass> = cx
            .index
            .files
            .values()
            .flat_map(|f| {
                f.decls.classes.keys().map(move |q| ContractClass {
                    fqn: format!("{}.{q}", f.module_name),
                    qualname: Some(q.clone()),
                })
            })
            .collect();
        all.sort_by(|a, b| a.fqn.cmp(&b.fqn));
        Arc::new(ContractClasses::new(all))
    };
    match cx.shared {
        Some(shared) => Arc::clone(shared.classes.get_or_init(build)),
        None => build(),
    }
}

/// The project classes of a check, sorted by fqn, with the classes each class pattern of the
/// contracts names ([`DottedPattern::matches_class`]) found once per pattern text, whichever
/// contract or key it is in. A pattern ending in a literal name is tried on the classes whose
/// spellings end in that name only.
#[derive(Default)]
pub(crate) struct ContractClasses {
    list: Vec<ContractClass>,
    /// The classes (ascending indices into `list`) by the last name of each spelling of their
    /// qualnames ([`def_spellings`]).
    by_last: FxHashMap<String, Vec<usize>>,
    /// The classes (ascending indices into `list`) by each dotted suffix of the qualname and of
    /// the fqn of each spelling, built when a literal pattern asks for it: a literal name
    /// without a module part names a class by one of these only.
    by_suffix: OnceLock<FxHashMap<String, Vec<usize>>>,
    /// The classes each pattern names (ascending indices into `list`), by its module part and
    /// its name.
    named: Mutex<FxHashMap<PatternText, Arc<[usize]>>>,
}

/// The module part (when it has one) and the name of a class pattern.
type PatternText = (Option<String>, String);

impl std::ops::Deref for ContractClasses {
    type Target = [ContractClass];

    fn deref(&self) -> &[ContractClass] {
        &self.list
    }
}

impl ContractClasses {
    pub(crate) fn new(list: Vec<ContractClass>) -> Self {
        let mut by_last: FxHashMap<String, Vec<usize>> = FxHashMap::default();
        for (i, c) in list.iter().enumerate() {
            let qualname = c.qualname.as_deref().unwrap_or(&c.fqn);
            for (_, spelled) in def_spellings(&c.fqn, qualname) {
                let last = spelled.rsplit('.').next().unwrap_or(&spelled);
                let classes = by_last.entry(last.to_owned()).or_default();
                if classes.last() != Some(&i) {
                    classes.push(i);
                }
            }
        }
        Self {
            list,
            by_last,
            by_suffix: OnceLock::new(),
            named: Mutex::default(),
        }
    }

    /// The classes a literal name without a module part can name, `text` being a dotted suffix
    /// of a spelling of their qualname or fqn (ascending indices).
    fn ending_in_suffix(&self, text: &str) -> &[usize] {
        let index = self.by_suffix.get_or_init(|| {
            let mut index: FxHashMap<String, Vec<usize>> = FxHashMap::default();
            for (i, c) in self.list.iter().enumerate() {
                let qualname = c.qualname.as_deref().unwrap_or(&c.fqn);
                for (fqn, qualname) in def_spellings(&c.fqn, qualname) {
                    for name in [&fqn, &qualname] {
                        let starts = std::iter::once(0)
                            .chain(name.match_indices('.').map(|(dot, _)| dot + 1));
                        for start in starts {
                            let classes = index.entry(name[start..].to_owned()).or_default();
                            if classes.last() != Some(&i) {
                                classes.push(i);
                            }
                        }
                    }
                }
            }
            index
        });
        index.get(text).map_or(&[][..], Vec::as_slice)
    }

    /// The classes whose qualname, spelled either way, ends in the name `last`, in order.
    pub(crate) fn ending_in<'s>(
        &'s self,
        last: &str,
    ) -> impl Iterator<Item = &'s ContractClass> + use<'s> {
        let found = self.by_last.get(last).map_or(&[][..], Vec::as_slice);
        found.iter().map(|&i| &self.list[i])
    }

    /// The classes whose qualname, spelled either way, ends in one of `lasts`, in order.
    pub(crate) fn ending_in_any<'s>(
        &'s self,
        lasts: impl IntoIterator<Item = &'s str>,
    ) -> impl Iterator<Item = &'s ContractClass> {
        let mut found: Vec<usize> = (lasts.into_iter())
            .flat_map(|last| self.by_last.get(last).into_iter().flatten().copied())
            .collect();
        found.sort_unstable();
        found.dedup();
        found.into_iter().map(|i| &self.list[i])
    }

    /// The classes `pattern` names ([`DottedPattern::matches_class`]), in order.
    pub(crate) fn named_by<'s>(
        &'s self,
        pattern: &DottedPattern,
    ) -> impl Iterator<Item = &'s ContractClass> + use<'s> {
        let key = (
            pattern.module().map(|m| m.text().to_owned()),
            pattern.name().text().to_owned(),
        );
        let known = self
            .named
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&key)
            .cloned();
        let found = known.unwrap_or_else(|| {
            let names = |&i: &usize| pattern.matches_class(&self.list[i]);
            let name = pattern.name();
            let literal = pattern.module().is_none() && name.glob().is_none();
            let found: Arc<[usize]> = match name.literal_last() {
                _ if literal => (self.ending_in_suffix(name.text()).iter())
                    .copied()
                    .filter(names)
                    .collect(),
                Some(last) => (self.by_last.get(last).into_iter().flatten())
                    .copied()
                    .filter(names)
                    .collect(),
                None => (0..self.list.len()).filter(names).collect(),
            };
            let mut named = self.named.lock().unwrap_or_else(PoisonError::into_inner);
            Arc::clone(named.entry(key).or_insert(found))
        });
        (0..found.len()).map(move |k| &self.list[found[k]])
    }

    /// Whether `pattern` names a class.
    pub(crate) fn any_named_by(&self, pattern: &DottedPattern) -> bool {
        self.named_by(pattern).next().is_some()
    }
}

/// The project classes (fqn) of `all` that `pattern` names, plus all their subclasses when
/// `subclasses` covers them.
pub(crate) fn class_set(
    cx: &CheckContext<'_>,
    pattern: &DottedPattern,
    all: &ContractClasses,
    subclasses: Subclasses,
) -> FxHashSet<String> {
    let named = all.named_by(pattern);
    with_subclasses(cx, named.map(|c| c.fqn.as_str()), subclasses)
}

/// The project classes `classes` (fqns), plus all their subclasses when `subclasses` covers
/// them.
pub(crate) fn with_subclasses<'c>(
    cx: &CheckContext<'_>,
    classes: impl IntoIterator<Item = &'c str>,
    subclasses: Subclasses,
) -> FxHashSet<String> {
    let mut out = FxHashSet::default();
    for class in classes {
        out.insert(class.to_owned());
        if subclasses == Subclasses::Covered {
            out.extend(cx.decls.subclasses_of(class, Asker::Tests));
        }
    }
    out
}

/// Parse `Class.attr` (and `Class.attr["key"]`, `Class[*]`, `Class["key"]`) targets and
/// selector tables: an attribute target without a dot is `InvalidTarget { section }`, a bad glob
/// `Glob { context }`.
pub(crate) fn parse_targets(
    cx: &CheckContext<'_>,
    all: &ContractClasses,
    targets: &[AttributeEntry],
    section: &'static str,
    context: &'static str,
) -> Result<Vec<ContractTarget>, RuleConfigError> {
    let mut out = Vec::new();
    // The classes a class part names, and the names of their members' holders, are found once
    // per text: the targets of a contract name the members of a few classes, each class many
    // times.
    let mut classes_named: FxHashMap<&str, (FxHashSet<String>, FxHashSet<String>)> =
        FxHashMap::default();
    let mut names_a_class: FxHashMap<String, bool> = FxHashMap::default();
    for entry in targets {
        let t = match entry {
            AttributeEntry::Pattern(t) => t,
            AttributeEntry::Table(table) => {
                let target = attribute_target(cx, all, (entry.text(), table), (section, context));
                out.push(target?);
                continue;
            }
            // The names of the namespaces of the modules its glob names.
            AttributeEntry::Names(table) => {
                let t = table.pattern();
                out.push(ContractTarget {
                    text: table.text().to_owned(),
                    attr: Some(MemberPattern::new(last_name(t), None, all, context)?),
                    key: None,
                    classes: FxHashSet::default(),
                    namespace: Some(DottedPattern::new(t, context)?),
                    exclude: Vec::new(),
                    table: false,
                });
                continue;
            }
        };
        let names_class = |base: &str| {
            *names_a_class.entry(base.to_owned()).or_insert_with(|| {
                DottedPattern::new(base, context).is_ok_and(|p| all.any_named_by(&p))
            })
        };
        if let Some((class, key)) = items_target(t, names_class) {
            if class.is_empty() {
                return Err(RuleConfigError::InvalidTarget {
                    section,
                    target: t.clone(),
                });
            }
            let class = DottedPattern::new(class, context)?;
            out.push(ContractTarget {
                text: t.clone(),
                attr: None,
                key: key.map(str::to_owned),
                classes: class_set(cx, &class, all, Subclasses::Covered),
                namespace: None,
                exclude: Vec::new(),
                table: false,
            });
            continue;
        }
        if let Some(form) = namespace_form(t, |m| cx.decls.module(m).is_some()) {
            let pattern = DottedPattern::new(&form, context)?;
            out.push(ContractTarget {
                text: t.clone(),
                attr: Some(MemberPattern::new(last_name(t), None, all, context)?),
                key: None,
                classes: FxHashSet::default(),
                namespace: Some(pattern),
                exclude: Vec::new(),
                table: false,
            });
            continue;
        }
        let (base, key) = match split_item(t) {
            Some((base, key)) => (base, Some(key.to_owned())),
            None => (t.as_str(), None),
        };
        let Some((class, attr)) = split_last_dot(base) else {
            return Err(RuleConfigError::InvalidTarget {
                section,
                target: t.clone(),
            });
        };
        let class_text = class;
        let class = DottedPattern::new(class_text, context)?;
        let (classes, holders) = classes_named.entry(class_text).or_insert_with(|| {
            let classes = class_set(cx, &class, all, Subclasses::Covered);
            (classes, holder_names(&class, all))
        });
        out.push(ContractTarget {
            text: t.clone(),
            attr: Some(MemberPattern {
                pattern: DottedPattern::new(attr, context)?,
                holders: Some(holders.clone()),
            }),
            key,
            classes: classes.clone(),
            namespace: None,
            exclude: Vec::new(),
            table: false,
        });
    }
    Ok(out)
}

/// [`parse_targets`] for reads: an entry or items target is `ItemTarget { section }` (a read
/// site is an attribute read).
pub(crate) fn parse_read_targets(
    cx: &CheckContext<'_>,
    all: &ContractClasses,
    targets: &[AttributeEntry],
    section: &'static str,
    context: &'static str,
) -> Result<Vec<ContractTarget>, RuleConfigError> {
    let out = parse_targets(cx, all, targets, section, context)?;
    // An entry or items target in the `exclude` of a table, at any depth, is one too: a read
    // has no key it could leave out.
    if let Some(t) = out.iter().find_map(ContractTarget::first_keyed) {
        return Err(RuleConfigError::ItemTarget {
            section,
            target: t.text.clone(),
            items: t.names_items(),
        });
    }
    Ok(out)
}

pub(crate) fn patterns(
    texts: &[String],
    context: &'static str,
) -> Result<Vec<DottedPattern>, RuleConfigError> {
    texts
        .iter()
        .map(|p| DottedPattern::new(p, context))
        .collect()
}

/// Whether the selector table of an entry, judged by the declarations, selects the project
/// function `key` ([`FunctionMatcher::overrides_in`]).
pub(crate) fn overrides_in(
    entries: &[FunctionMatcher],
    project: &ProjectDecls,
    key: &FuncKey,
) -> bool {
    entries.iter().any(|p| p.overrides_in(project, key))
}

/// The matchers of the `entries` of a list of code ([`FunctionMatcher::names_code`]):
/// each names the scopes nested in what it names, a function table and a class family included
/// ([`FunctionMatcher::entry`] covering nested scopes), as a scope does.
pub(crate) fn places(
    entries: &[FunctionEntry],
    context: &'static str,
    overrides: Overrides<'_, '_>,
) -> Result<Vec<FunctionMatcher>, RuleConfigError> {
    entry_matchers(entries, context, overrides, true)
}

/// The matchers of the `entries` of a key naming functions ([`FunctionMatcher::entry`]),
/// covering the scopes nested in what they name when `nested` is set.
pub(crate) fn entry_matchers(
    entries: &[FunctionEntry],
    context: &'static str,
    overrides: Overrides<'_, '_>,
    nested: bool,
) -> Result<Vec<FunctionMatcher>, RuleConfigError> {
    (entries.iter())
        .map(|e| FunctionMatcher::entry(e, context, overrides, nested))
        .collect()
}

/// The functions a contract lets touch its targets: `allowed-*` patterns (matched against the
/// fqn and the qualname). `forbidden-*` patterns (matched like `allowed-*`) narrow where the contract applies: when set, only
/// accesses by them are reported, and the allowed functions stay exceptions inside them.
#[derive(Debug, Default, Clone, PartialEq)]
pub(crate) struct Allowance {
    allowed: Matchers,
    forbidden: Matchers,
    /// Functions the contract guards (`call-owners` targets): they are part of the guarded
    /// operation, whose calls are checked where they are made, so they may use each other.
    targets: Option<GuardedTargets>,
    /// Which function these patterns are matched against for an access.
    attribution: Attribution,
    /// `own-receiver = "allow"`: an access through the receiver of the method judging it is
    /// allowed ([`Self::owns`]).
    own_receiver: bool,
    /// `guarded-by`: an access holding the lock is allowed ([`Self::allows_holding`]).
    guarded_by: Option<LockSpec>,
    /// The project protocols `allowed-protocols` names, with their subclasses
    /// ([`Self::allows_protocol`]).
    protocols: FxHashSet<String>,
    /// The protocols of each `allowed-protocols` entry, in list order.
    protocol_entries: Vec<FxHashSet<String>>,
    /// Where an access an entry allows is marked (`unused-allowances`).
    marks: OwnerMarks,
    /// With `unresolved = "report"`: the functions some code hands on as values
    /// ([`CheckContext::escaping_functions`]), which have callers heki does not see. Each judges
    /// its accesses itself, as if it had no callers ([`delegated_reports`]).
    escaping: Option<Arc<FxHashSet<FuncKey>>>,
}

/// The entries of an `allowed-*` or `forbidden-*` key of an [`Allowance`], in
/// list order, indexed by what limits the functions an entry can name
/// ([`FunctionMatcher::index_key`]), so a function is tried only against the entries that can
/// name it.
#[derive(Debug, Default, Clone, PartialEq)]
struct Matchers {
    list: Vec<FunctionMatcher>,
    /// The entries with a literal module part (`pkg.mod:*`), by that module: they name the
    /// functions of that module only.
    by_module: FxHashMap<String, Vec<usize>>,
    /// The literal entries without a module part (`pkg.mod.Store.add`, `add`), by their last
    /// name: they name the functions whose qualname ends in it, in either spelling.
    by_last: FxHashMap<String, Vec<usize>>,
    /// The entries `<stem>.*` of a literal stem without a module part (`pkg.mod.Store.*`), by the
    /// last name of the stem: each name they match starts with the stem, so that name is one of
    /// the function's module or of its qualname, in either spelling.
    by_stem: FxHashMap<String, Vec<usize>>,
    /// The other entries.
    rest: Vec<usize>,
}

/// Where [`Matchers`] files an entry.
enum MatcherKey<'m> {
    Module(&'m str),
    Last(&'m str),
    Stem(&'m str),
    Any,
}

impl Matchers {
    fn new(list: Vec<FunctionMatcher>) -> Self {
        let mut out = Self::default();
        for (position, m) in list.iter().enumerate() {
            match m.index_key() {
                MatcherKey::Module(module) => {
                    out.by_module
                        .entry(module.to_owned())
                        .or_default()
                        .push(position);
                }
                MatcherKey::Last(last) => {
                    out.by_last
                        .entry(last.to_owned())
                        .or_default()
                        .push(position);
                }
                MatcherKey::Stem(last) => {
                    out.by_stem
                        .entry(last.to_owned())
                        .or_default()
                        .push(position);
                }
                MatcherKey::Any => out.rest.push(position),
            }
        }
        out.list = list;
        out
    }

    /// The positions of the entries that can name `key` (some more than once), the others never
    /// naming it ([`FunctionMatcher::encloses`]): a literal entry names the function by its last
    /// name, a function or class holding it by a name of its qualname, its module by the last
    /// name of the module; an entry `<stem>.*` also by a package holding the module. What holds
    /// the function is named in both spellings whichever one the function's own name has
    /// (`__go` in `_Parser__content`), so the names of every spelling of the qualname count.
    fn candidates(&self, key: &FuncKey) -> Vec<usize> {
        let mut out: Vec<usize> = (self.by_module.get(&key.module).into_iter().flatten())
            .copied()
            .collect();
        if !self.by_last.is_empty() || !self.by_stem.is_empty() {
            let mut add = |entries: &FxHashMap<String, Vec<usize>>, name: &str| {
                out.extend(entries.get(name).into_iter().flatten());
            };
            let module_last = key.module.rsplit('.').next().unwrap_or(&key.module);
            add(&self.by_last, module_last);
            (key.module.split('.')).for_each(|name| add(&self.by_stem, name));
            let written = Some(Cow::Borrowed(key.qualname.as_str()));
            let member = mangling::member_path(&key.qualname).map(Cow::Owned);
            let source = mangling::source_path(&key.qualname).map(Cow::Owned);
            for qualname in [written, member, source].iter().flatten() {
                for name in qualname.split('.') {
                    add(&self.by_last, name);
                    add(&self.by_stem, name);
                }
            }
        }
        out.extend(&self.rest);
        out
    }

    /// Whether an entry names `key`, or a function or module holding it.
    fn any(&self, key: &FuncKey) -> bool {
        (self.candidates(key).into_iter()).any(|i| self.list[i].names_code(key))
    }

    /// The positions of the entries naming `key` or a function or module holding it, each once,
    /// ascending.
    fn naming(&self, key: &FuncKey) -> Vec<usize> {
        let mut out: Vec<usize> = (self.candidates(key).into_iter())
            .filter(|&i| self.list[i].names_code(key))
            .collect();
        out.sort_unstable();
        out.dedup();
        out
    }
}

impl std::ops::Deref for Matchers {
    type Target = [FunctionMatcher];

    fn deref(&self) -> &[FunctionMatcher] {
        &self.list
    }
}

/// The functions a `call-owners` contract guards, and which of its targets (indices into the
/// matchers) the allowance treats as guarded: all of them, or the group a call of the contract
/// is judged for (`targets-call-each-other = "report"`).
#[derive(Debug, Clone, PartialEq)]
struct GuardedTargets {
    matchers: Arc<FunctionMatchers>,
    only: Option<Vec<usize>>,
}

impl GuardedTargets {
    fn any(&self, key: &FuncKey) -> bool {
        (self.matchers.matching(key).iter())
            .any(|&i| (self.only.as_ref()).is_none_or(|o| o.binary_search(&i).is_ok()))
    }
}

/// Project functions a `call-owners` / `forbid-calls` entry names: the whole text by fqn or
/// qualname (dotted suffixes, globs), and, for `Class.method`, the overrides of the method in
/// the class family the class part names. The last segment of the text names the function,
/// method, or class: a glob there matches within that name only (`pkg.*._*` names the private
/// members of everything in `pkg`, not every function of a private module), as the attribute of
/// a `Class.attr` target does. A text with a module part (`pkg:_*`) is anchored at its module
/// already: its qualname part is matched whole.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct FunctionMatcher {
    whole: DottedPattern,
    /// The text split at its last dot when the last segment is a glob and the text has no module
    /// part: what holds the member (none for a text without a dot), and the member's name.
    member: Option<(Option<DottedPattern>, DottedPattern)>,
    /// The class family of a `call-owners` target `Class.method` ([`Self::new`]).
    method: Vec<MethodFamily>,
    /// `<external>.<name>`: the last name of the symbols outside the project the text names,
    /// whatever module or class holds them ([`Self::names_external`]).
    outside: Option<DottedPattern>,
    /// The text under the other names of the class outside the project it names
    /// ([`Self::outside_names`]): they name symbols outside the project only.
    other_names: Vec<FunctionMatcher>,
    /// A selector table's functions, in place of what the text names: `whole` is then
    /// [`TABLE_TEXT`], which names no definition.
    table: Option<TableMatch>,
}

/// The functions a selector table of a list of functions selects ([`FunctionSelector`]).
#[derive(Debug, Clone, PartialEq)]
enum TableMatch {
    /// Listed against the project's functions when the contract is parsed.
    Listed {
        functions: Arc<FxHashSet<FuncKey>>,
        /// The table gives `decorated-with`, so it takes the decorators of its functions in too
        /// ([`Allowance::allows_decorator_call`]).
        with_decorators: bool,
    },
    /// Judged per function by the declarations ([`FunctionMatcher::overrides_in`]): the
    /// summaries are built before the project's functions are listed.
    ByDecls(Arc<FunctionSelector>),
    /// Without the project: it names nothing.
    Unknown,
}

/// The methods a `Class.method` call target names in the subclasses of what its class part
/// names: `classes` holds the classes the class part names and their subclasses (fqn).
#[derive(Debug, Clone, PartialEq)]
struct MethodFamily {
    classes: FxHashSet<String>,
    name: DottedPattern,
    /// For a literal name, each class of `classes` whose instances find the name, as a call
    /// resolves it ([`ProjectDecls::mro_method`]), on a function of another name or of a class
    /// outside the family: an alias in the class body (`commit = flush`), or a method a base
    /// defines (`Base.commit` for `Transaction(Base)`). Sorted.
    looked_up: Vec<(String, FuncKey)>,
}

/// What the matcher of a selector table holds as its whole text: a name no definition has.
const TABLE_TEXT: &str = "<selector-table>";

/// The name outside the project a write target names, by its name without its item key; a
/// selector table names members of project classes only ([`TABLE_TEXT`]).
fn external_name(target: &AttributeEntry) -> &str {
    target.pattern().map_or(TABLE_TEXT, named_part)
}

/// The name outside the project a read target or read entry of a boundary names, as written. A
/// selector table names members of project classes only ([`TABLE_TEXT`]).
pub(crate) fn read_name(target: &AttributeEntry) -> &str {
    target.pattern().unwrap_or(TABLE_TEXT)
}

/// `name` of the entry of `entries` each of `targets` comes from, one for each target
/// [`parse_targets`] gives for them, each holding the entry's text.
fn expanded_names<'e>(
    entries: &'e [AttributeEntry],
    targets: &[ContractTarget],
    name: fn(&AttributeEntry) -> &str,
) -> Vec<&'e str> {
    let by_text: FxHashMap<&str, &str> = entries.iter().map(|e| (e.text(), name(e))).collect();
    (targets.iter()).map(|t| by_text[t.text.as_str()]).collect()
}

/// Where an entry of a key naming places or callees (`allowed-*`, `scopes`, ...) takes the
/// functions of its selector tables from ([`FunctionMatcher::entry`]).
#[derive(Clone, Copy)]
pub(crate) enum Overrides<'a, 'c> {
    /// The project is not known: a selector table names nothing.
    Off,
    /// The project lists the functions a selector table selects.
    Project(&'a CheckContext<'c>),
    /// The declarations judge a selector table per function ([`FunctionMatcher::overrides_in`]):
    /// the summaries are built before the project's functions are listed.
    ByBases,
}

/// The holder standing for every module and class outside the project (`<external>._*`).
pub(crate) const EXTERNAL: &str = "<external>";

/// Whether `name` is public API although it starts with an underscore: a dunder (`__len__`) or
/// sunder (`_missing_`) name, or a member of the `collections.namedtuple` API (`_replace`). A
/// glob under [`EXTERNAL`] leaves these out of the private members it names.
fn is_public_underscore_name(name: &str) -> bool {
    // The names ruff's `flake8-self` (`SLF001`) does not report: dunder and sunder names, and
    // the default of its `ignore-names` setting, whose `_name_` and `_value_` are sunder names.
    const NAMEDTUPLE_API: [&str; 5] =
        ["_asdict", "_field_defaults", "_fields", "_make", "_replace"];
    let inner = name.strip_prefix('_').and_then(|n| n.strip_suffix('_'));
    inner.is_some_and(|n| !n.is_empty()) || NAMEDTUPLE_API.contains(&name)
}

/// A `call-owners` target as the rules read it: a pattern as written, or one function a
/// selector table selects, by its dotted name.
pub(crate) struct CallTargetText {
    /// The diagnostic target and baseline key.
    pub text: String,
    /// A function a selector table selects: the target names that function alone. Read as a
    /// pattern, its `Class.method` text would name the overrides in every subclass too, the
    /// ones the table's exclusions and module restriction leave out included.
    selected: bool,
}

impl CallTargetText {
    /// A target text as configured.
    pub(crate) fn pattern(text: &str) -> Self {
        Self {
            text: text.to_owned(),
            selected: false,
        }
    }

    /// The matcher of the functions the target names: a pattern names what
    /// [`FunctionMatcher::new`] names, a selected function itself only.
    pub(crate) fn matcher(
        &self,
        cx: &CheckContext<'_>,
        all_classes: &ContractClasses,
        context: &'static str,
    ) -> Result<FunctionMatcher, RuleConfigError> {
        if self.selected {
            FunctionMatcher::named(&self.text, context)
        } else {
            FunctionMatcher::new(cx, all_classes, &self.text, context)
        }
    }
}

/// The targets of `call-owners` entries: a pattern as written, and for a selector table each
/// function it selects, which names that function and nothing else ([`CallTargetText`]). The
/// rules and the contract roles read targets from here alone.
pub(crate) fn call_owner_targets(
    cx: &CheckContext<'_>,
    entries: &[CallOwnerTarget],
    context: &'static str,
) -> Result<Vec<CallTargetText>, RuleConfigError> {
    let mut texts = Vec::new();
    for entry in entries {
        let selected = match entry {
            CallOwnerTarget::Entry(FunctionEntry::Table(table)) => {
                selected_functions(cx, (entry.text(), table), context, false)?
            }
            CallOwnerTarget::Methods(table) => Arc::new(selected_methods(
                cx,
                &project_classes(cx),
                (entry.text(), table),
                context,
            )?),
            CallOwnerTarget::Entry(pattern) => {
                texts.push(CallTargetText::pattern(pattern.text()));
                continue;
            }
        };
        let mut keys: Vec<&FuncKey> = selected.iter().collect();
        keys.sort();
        texts.extend(keys.iter().map(|k| CallTargetText {
            text: format!("{}.{}", k.module, k.qualname),
            selected: true,
        }));
    }
    Ok(texts)
}

/// A `call-owners` target as the summaries read it, before the project's functions are listed:
/// the methods of a selector table are known with the project only, so any name may be one.
pub(crate) fn summary_call_target(entry: &CallOwnerTarget) -> &str {
    entry.pattern().unwrap_or("*")
}

impl FunctionMatcher {
    pub(crate) fn new(
        cx: &CheckContext<'_>,
        all_classes: &ContractClasses,
        text: &str,
        context: &'static str,
    ) -> Result<Self, RuleConfigError> {
        let mut out = Self::outside_names(cx.kb, text, context)?;
        if let Some((holder, last)) = split_last_dot(text) {
            let holder = DottedPattern::new(holder, context)?;
            let owners = class_set(cx, &holder, all_classes, Subclasses::Covered);
            if !owners.is_empty() {
                let mut family = MethodFamily {
                    classes: owners,
                    name: DottedPattern::new(last, context)?,
                    looked_up: Vec::new(),
                };
                // A private name (`__run`) written in the class is held as the class spells it
                // (`_Parser__run`), which only its own body binds: a subclass's `__run` is its
                // own name.
                if !has_glob_syntax(last) && !mangling::is_private(last) {
                    family.looked_up = family.looked_up(cx.decls, last);
                }
                out.method.push(family);
            }
        }
        Ok(out)
    }

    /// The matcher of an entry of a key naming places or callees (`allowed-*`, `forbidden-*`,
    /// an effect boundary's `scopes` and `allow-calls`, and `invalidation`'s `invalidators` and
    /// `allowed-writers`): the whole text as a dotted pattern.
    pub(crate) fn place(text: &str, context: &'static str) -> Result<Self, RuleConfigError> {
        Ok(Self {
            whole: DottedPattern::new(text, context)?,
            member: None,
            method: Vec::new(),
            outside: None,
            other_names: Vec::new(),
            table: None,
        })
    }

    /// The matcher of an entry of a key naming places, as [`Self::place`] takes a pattern; a
    /// selector table names the functions it selects, listed when the contract is parsed or,
    /// for the summaries, judged per function ([`Self::overrides_in`]). `nested`: the key covers
    /// the scopes nested in what it names ([`FunctionSelector::covering_nested`]).
    pub(crate) fn entry(
        entry: &FunctionEntry,
        context: &'static str,
        overrides: Overrides<'_, '_>,
        nested: bool,
    ) -> Result<Self, RuleConfigError> {
        let FunctionEntry::Table(table) = entry else {
            return Self::place(entry.text(), context);
        };
        let selector = || {
            let selector = FunctionSelector::new(table, context)?;
            Ok::<_, RuleConfigError>(if nested {
                selector.covering_nested()
            } else {
                selector
            })
        };
        let table = match overrides {
            Overrides::Off => {
                selector()?;
                TableMatch::Unknown
            }
            Overrides::Project(cx) => TableMatch::Listed {
                functions: selected_functions(cx, (entry.text(), table), context, nested)?,
                with_decorators: !table.decorated_with.is_empty(),
            },
            Overrides::ByBases => TableMatch::ByDecls(Arc::new(selector()?)),
        };
        Ok(Self {
            whole: DottedPattern::new(TABLE_TEXT, context)?,
            member: None,
            method: Vec::new(),
            outside: None,
            other_names: Vec::new(),
            table: Some(table),
        })
    }

    /// The matcher of `text` without the methods of a class family: what names a symbol
    /// outside the project ([`Self::names_external`]).
    pub(crate) fn named(text: &str, context: &'static str) -> Result<Self, RuleConfigError> {
        // The whole text first, so that a bad glob is reported as configured.
        let whole = DottedPattern::new(text, context)?;
        if text.contains(EXTERNAL) {
            let last = text
                .strip_prefix(EXTERNAL)
                .and_then(|rest| rest.strip_prefix('.'))
                .filter(|last| !last.is_empty() && !last.contains(['.', ':']))
                .ok_or_else(|| RuleConfigError::ExternalMembers {
                    target: text.to_owned(),
                    context,
                })?;
            return Ok(Self {
                whole,
                member: None,
                method: Vec::new(),
                outside: Some(DottedPattern::new(last, context)?),
                other_names: Vec::new(),
                table: None,
            });
        }
        let (holder, last) = match split_last_dot(text) {
            Some((holder, last)) => (Some(DottedPattern::new(holder, context)?), last),
            None => (None, text),
        };
        // `pkg.*` names everything below `pkg`, not only what `pkg` holds.
        let member = if whole.module().is_none() && has_glob_syntax(last) && last != "*" {
            Some((holder, DottedPattern::new(last, context)?))
        } else {
            None
        };
        Ok(Self {
            whole,
            member,
            method: Vec::new(),
            outside: None,
            other_names: Vec::new(),
            table: None,
        })
    }

    /// [`Self::named`], naming a class outside the project, or its members, under every name an
    /// import gives the class ([`EffectiveEcosystemKb::other_names`]): `json.JSONDecoder.decode`
    /// and `json.decoder.JSONDecoder.decode` are one method, and a call is recorded by
    /// the name the code imports.
    pub(crate) fn outside_names(
        kb: &EffectiveEcosystemKb,
        text: &str,
        context: &'static str,
    ) -> Result<Self, RuleConfigError> {
        Self::named(text, context)?.with_other_names(kb, text, context)
    }

    /// The matcher of `text` with the other names of the library class `text` names.
    pub(crate) fn with_other_names(
        mut self,
        kb: &EffectiveEcosystemKb,
        text: &str,
        context: &'static str,
    ) -> Result<Self, RuleConfigError> {
        for name in kb.other_names(text) {
            self.other_names.push(Self::named(&name, context)?);
        }
        Ok(self)
    }

    /// Whether another name of the library class the text names ([`Self::outside_names`]) names
    /// `symbol`, a symbol outside the project, or the class holding it.
    pub(crate) fn encloses_outside(&self, symbol: &str) -> bool {
        let mut held = crate::with_prefixes(symbol);
        held.any(|s| self.other_names.iter().any(|m| m.names_external(s)))
    }

    pub(crate) fn whole(&self) -> &DottedPattern {
        &self.whole
    }

    /// The whole text and those of its other names, which name symbols outside the project.
    pub(crate) fn wholes(&self) -> impl Iterator<Item = &DottedPattern> {
        std::iter::once(&self.whole).chain(self.other_names.iter().map(|m| &m.whole))
    }

    /// The name every function the entry [`Self::encloses`] has among the dotted names of its
    /// fqn, spelled either way: the literal last name of its text
    /// ([`crate::NamePart::literal_last`]). `None` when the text ends in a glob, or when a class
    /// family or a selector table adds functions of other names.
    pub(crate) fn enclosing_last(&self) -> Option<&str> {
        if self.outside.is_some() || !self.method.is_empty() || self.table.is_some() {
            return None;
        }
        self.whole.name().literal_last()
    }

    /// Whether the whole text names a project function or class (`fqn` is `module.qualname`), or
    /// an external symbol (`fqn` and `qualname` both the symbol): [`Self::names_parts`] of the
    /// module and the qualname.
    pub(crate) fn names_def(&self, fqn: &str, qualname: &str) -> bool {
        self.names_parts(module_of(fqn, qualname), qualname)
    }

    /// Whether the whole text names the name a project module binds, `fqn` (`module.name`), by
    /// the whole dotted name, as Python reads `pkg.run` (the module `pkg`, then its name `run`),
    /// never by a suffix ([`Self::names_whole_name`]). What it names [`Self::names_def`] names
    /// too, so a report of a glob target names the binding it matched. The text of a list of
    /// functions has no module part: the configuration refuses `module:name`.
    pub(crate) fn names_member(&self, fqn: &str) -> bool {
        self.names_whole_name(fqn)
    }

    /// Whether the text, which has no module part, names all of `name`, a full dotted name: as
    /// one glob, or, with a glob in its last segment, the last name of `name` by that segment and
    /// what holds it by the rest of the text. `pkg.api_*` names `pkg.api_commit`, not
    /// `pkg.api_helpers.api_reset`, and a text of one segment names no full name.
    fn names_whole_name(&self, name: &str) -> bool {
        self.member.as_ref().map_or_else(
            || self.whole.matches_whole(name),
            |(holder, member)| {
                name.rsplit_once('.').is_some_and(|(held_by, last)| {
                    member.matches_whole(last)
                        && holder.as_ref().is_some_and(|h| h.matches_whole(held_by))
                })
            },
        )
    }

    /// Whether the text names `symbol`, a function, class, or module attribute outside the
    /// project, by its full dotted name: as [`Self::names_def`], but never by a dotted suffix
    /// ([`DottedPattern::matches_whole`]), and only when its first name is not a glob. An entry
    /// naming project functions by a suffix (`reset`, `*.reset`) or by a module part
    /// (`pkg:reset`) names nothing outside the project. `<external>.<name>` names every symbol
    /// whose last name `<name>` matches; a glob there leaves out the names that are public API
    /// although they start with an underscore ([`is_public_underscore_name`]).
    pub(crate) fn names_external(&self, symbol: &str) -> bool {
        if let Some(last) = &self.outside {
            return symbol.rsplit_once('.').is_some_and(|(_, name)| {
                last.matches_whole(name)
                    && (last.name().glob().is_none() || !is_public_underscore_name(name))
            });
        }
        let text = self.whole.name().text();
        !has_glob_syntax(text.split('.').next().unwrap_or(text)) && self.names_whole_name(symbol)
            || self.other_names.iter().any(|m| m.names_external(symbol))
    }

    pub(crate) fn matches(&self, key: &FuncKey) -> bool {
        self.names_key(key) || self.in_method_family(key) || self.lists(key)
    }

    /// [`Self::names_parts`] of the project function `key`.
    fn names_key(&self, key: &FuncKey) -> bool {
        self.names_parts(Some(&key.module), &key.qualname)
    }

    /// Whether the whole text names the definition `qualname` of the project module `module`,
    /// or the external symbol `qualname` (`module` is `None`), without building its fqn unless
    /// a glob reads the whole name or a holder pattern what holds the member in it. A glob in
    /// the last segment matches the last name only, and the rest of the text what holds it, read
    /// as a dotted name is ([`DottedPattern::names_scope`]): `pkg.api_*` names `pkg.api_commit`,
    /// not `pkg.api_helpers.api_reset` nor `vendor.pkg.api_commit`. What holds an external
    /// symbol is no scope of the project ([`Self::names_external`] reads those by their whole
    /// name). A class member is named either way it is spelled ([`crate::def_spellings`]); an
    /// external symbol has one spelling.
    fn names_parts(&self, module: Option<&str>, qualname: &str) -> bool {
        if self.outside.is_some() {
            return false;
        }
        let Some((holder, member)) = &self.member else {
            return match module {
                Some(module) => self.whole.matches_key(module, qualname),
                None => self.whole.matches_def(qualname, qualname),
            };
        };
        let spellings = if module.is_some() { 2 } else { 1 };
        qualname_spellings(qualname)
            .take(spellings)
            .any(|qualname| {
                let (head, last) =
                    (qualname.rsplit_once('.')).map_or((None, &*qualname), |(h, l)| (Some(h), l));
                DottedPattern::matches(member, last)
                    && holder.as_ref().is_none_or(|holder| {
                        // What holds the member (the module, or the class or function `head` of
                        // it) is a scope of a project module.
                        module.is_some_and(|module| {
                            let scope = head.map_or(Cow::Borrowed(module), |head| {
                                Cow::Owned(format!("{module}.{head}"))
                            });
                            holder.names_scope(module, &scope)
                        })
                    })
            })
    }

    /// What the [`Matchers`] index files the entry under: the module of a literal module part,
    /// the last name of a literal text without one, or of the literal stem of `<stem>.*`, or
    /// none of them (tried for every function).
    fn index_key(&self) -> MatcherKey<'_> {
        let plain = self.outside.is_none()
            && self.method.is_empty()
            && self.table.is_none()
            && self.member.is_none();
        match self.whole.module() {
            _ if !plain => MatcherKey::Any,
            Some(module) if module.glob().is_none() => MatcherKey::Module(module.text()),
            None if self.whole.name().glob().is_none() => {
                let text = self.whole.name().text();
                MatcherKey::Last(text.rsplit('.').next().unwrap_or(text))
            }
            None => (self.whole.name().literal_stem()).map_or(MatcherKey::Any, |stem| {
                MatcherKey::Stem(stem.rsplit('.').next().unwrap_or(stem))
            }),
            _ => MatcherKey::Any,
        }
    }

    /// Whether `key` is a function the selector table selects, as listed when the contract
    /// was parsed.
    fn lists(&self, key: &FuncKey) -> bool {
        matches!(&self.table, Some(TableMatch::Listed { functions, .. }) if functions.contains(key))
    }

    /// Whether the entry is a selector table giving `decorated-with`.
    fn takes_decorators(&self) -> bool {
        matches!(
            &self.table,
            Some(TableMatch::Listed {
                with_decorators: true,
                ..
            })
        )
    }

    /// Whether `key` is a method of the class family of `Class.method`, as the project's classes
    /// list it.
    fn in_method_family(&self, key: &FuncKey) -> bool {
        (self.method.iter()).any(|m| m.has_method(key, |owner| m.classes.contains(owner)))
    }

    /// Whether a call of `key` on an instance of `class` (fqn) calls what `Class.method` names
    /// through the lookup of its name on that class ([`MethodFamily::looked_up`], sorted by
    /// class, one function each).
    pub(crate) fn looks_up(&self, class: &str, key: &FuncKey) -> bool {
        (self.method.iter()).any(|m| {
            (m.looked_up.binary_search_by(|(c, _)| c.as_str().cmp(class)))
                .is_ok_and(|i| m.looked_up[i].1 == *key)
        })
    }

    /// Whether `Class.method` names a function through the lookup of its name on a class of the
    /// family ([`MethodFamily::looked_up`]).
    pub(crate) fn looks_up_any(&self) -> bool {
        self.method.iter().any(|m| !m.looked_up.is_empty())
    }

    /// Whether the entry of a list of code ([`places`]) names `key` ([`Self::matches`], an
    /// override or a table's function with the scopes nested in it), a function or class `key`
    /// is nested in (`outer` of `outer.<locals>.inner`, `Store` of `Store.save`), or, without a
    /// module part, the module whose own code `key` is. A class names its body, its methods,
    /// and the scopes nested in them, as a scope does ([`Self::encloses`]).
    pub(crate) fn names_code(&self, key: &FuncKey) -> bool {
        // `outer.<locals>` names no definition: `inner` is nested in `outer` itself.
        self.matches(key)
            || (key.qualname.match_indices('.'))
                .map(|(i, _)| &key.qualname[..i])
                .filter(|outer| !outer.ends_with(".<locals>"))
                .any(|outer| self.names_parts(Some(&key.module), outer))
            || (self.whole.module().is_none() && self.table.is_none() && self.outside.is_none())
                && self.whole.name().is_match(&key.module)
    }

    /// Whether the text names `key` or a module, class, or function containing it
    /// ([`DottedPattern::names_within`]), or `key` is a method of the class family of a call
    /// target, or a function its selector table lists.
    pub(crate) fn encloses(&self, key: &FuncKey) -> bool {
        self.whole.names_within(&key.fqn(), &key.qualname)
            || self.in_method_family(key)
            || self.lists(key)
    }

    /// Whether the entry names the definition `fqn`, read as `qualname` in its module (`fqn` again
    /// for a symbol outside the project), or what holds it, by its text
    /// ([`DottedPattern::names_within`]); or, when `fqn` is a project class, whether its selector
    /// table lists the class's code, as it does for a class it selects, however the call of the
    /// class is recorded.
    pub(crate) fn encloses_def(&self, decls: &ProjectDecls, fqn: &str, qualname: &str) -> bool {
        // The key is built only for a table: the rules ask this at every construction.
        self.whole.names_within(fqn, qualname)
            || self.table.is_some()
                && (decls.class_qualname(fqn))
                    .and_then(|qualname| Some((module_of(fqn, qualname)?, qualname)))
                    .is_some_and(|(module, qualname)| {
                        self.lists(&FuncKey {
                            module: module.to_owned(),
                            qualname: qualname.to_owned(),
                        })
                    })
    }

    /// Whether the selector table of the entry, judged by the declarations
    /// ([`Overrides::ByBases`]), selects the project function `key`.
    pub(crate) fn overrides_in(&self, project: &ProjectDecls, key: &FuncKey) -> bool {
        matches!(&self.table, Some(TableMatch::ByDecls(selector)) if selector.selects(project, key))
    }

    /// The class family of `Class.method` (empty for a function).
    pub(crate) fn method_family(&self) -> Option<&FxHashSet<String>> {
        self.method.first().map(|m| &m.classes)
    }

    /// Whether the text is `<external>.<name>`, which names symbols outside the project only.
    pub(crate) fn names_outside_only(&self) -> bool {
        self.outside.is_some()
    }
}

impl MethodFamily {
    /// [`Self::looked_up`] of the literal name `name`: the methods running on an instance, whose
    /// first parameter a call binds the object of the class to however it reaches them
    /// (`tx.commit()`, `Transaction.commit(tx)`).
    fn looked_up(&self, decls: &ProjectDecls, name: &str) -> Vec<(String, FuncKey)> {
        let on_instance = |k: &FuncKey| {
            (decls.function_decl(k))
                .is_some_and(|d| d.is_method && !d.is_staticmethod && !d.is_classmethod)
        };
        let mut out: Vec<(String, FuncKey)> = (self.classes.iter())
            .filter_map(|c| Some((c.clone(), decls.mro_method(c, name)?)))
            .filter(|(_, k)| on_instance(k))
            .filter(|(_, k)| !self.has_method(k, |owner| self.classes.contains(owner)))
            .collect();
        out.sort_unstable();
        out
    }

    /// Whether `key` is a method of a class `in_family` (by its fqn) whose name the family's
    /// name matches.
    fn has_method(&self, key: &FuncKey, in_family: impl Fn(&str) -> bool) -> bool {
        let q = key.qualname.as_str();
        q.rsplit_once('.').is_some_and(|(owner, _)| {
            // A method overrides by the name its class holds it under: a private name
            // (`__run`, held as `_Sub__run`) is its own class's, and overrides nothing.
            self.name.matches_whole(&mangling::member_name(q))
                && in_family(&format!("{}.{owner}", key.module))
        })
    }
}

/// The `allowed-*` and `forbidden-*` keys of one owner contract with their configuration
/// contexts (`write-owners.allowed-writers`, ...).
pub(crate) struct AllowanceKeys<'c> {
    pub allowed: (&'c [FunctionEntry], &'static str),
    pub forbidden: (&'c [FunctionEntry], &'static str),
}

impl Allowance {
    /// `overrides`: where the selector tables of the entries take their functions from.
    pub(crate) fn new(
        keys: &AllowanceKeys<'_>,
        overrides: Overrides<'_, '_>,
    ) -> Result<Self, RuleConfigError> {
        Ok(Self {
            allowed: Matchers::new(places(keys.allowed.0, keys.allowed.1, overrides)?),
            forbidden: Matchers::new(places(keys.forbidden.0, keys.forbidden.1, overrides)?),
            targets: None,
            attribution: Attribution::CallGraph,
            own_receiver: false,
            guarded_by: None,
            protocols: FxHashSet::default(),
            protocol_entries: Vec::new(),
            marks: OwnerMarks::default(),
            escaping: None,
        })
    }

    /// Whether the contract allows the accesses `key` makes, marking the entries that name it
    /// ([`Self::with_marks`]). A walk that only looks for allowed functions on its way asks
    /// [`Self::admits`], and marks what it found once its answer stands.
    pub(crate) fn allows(&self, key: &FuncKey) -> bool {
        let allowed = self.admits(key);
        if allowed {
            self.mark(key);
        }
        allowed
    }

    /// Whether the call `func` makes at `span` is in a decorator of a function that an
    /// `allowed-*` table selects by its decorators (`decorated-with`), marking the tables. The
    /// decorators run in the code around the function, which the table does not name, but the
    /// mark that selects the function stands among them
    /// (`@pytest.mark.slow` above `@patch("pkg.api.run")`).
    pub(crate) fn allows_decorator_call(
        &self,
        cx: &CheckContext<'_>,
        func: &FuncKey,
        span: Span,
    ) -> bool {
        let by_decorator: Vec<usize> = (self.allowed.iter().enumerate())
            .filter(|(_, m)| m.takes_decorators())
            .map(|(position, _)| position)
            .collect();
        if by_decorator.is_empty() {
            return false;
        }
        let Some(decorated) = cx.index.decorated_at(func, span) else {
            return false;
        };
        let mut allowed = false;
        for position in by_decorator {
            if self.allowed[position].lists(decorated) {
                allowed = true;
                self.marks.allowed.set(position);
            }
        }
        allowed
    }

    /// [`Self::allows`] without marking the entries.
    pub(crate) fn admits(&self, key: &FuncKey) -> bool {
        self.names_allowed(key) || self.targets.as_ref().is_some_and(|t| t.any(key))
    }

    /// Mark the entries of `allowed-*` that name `key`.
    pub(crate) fn mark(&self, key: &FuncKey) {
        if !self.marks.is_on() {
            return;
        }
        for position in self.allowed.naming(key) {
            self.marks.allowed.set(position);
        }
    }

    /// The same allowance, marking the entries that allow an access in `marks`.
    pub(crate) fn with_marks(self, marks: OwnerMarks) -> Self {
        Self { marks, ..self }
    }

    /// Whether an `allowed-*` pattern names `key`.
    pub(crate) fn names_allowed(&self, key: &FuncKey) -> bool {
        self.allowed.any(key)
    }

    /// Whether an `allowed-*` pattern, and whether a `forbidden-*` pattern, selects the project
    /// function `key` by its selector table, for an allowance built with [`Overrides::ByBases`]
    /// ([`FunctionMatcher::overrides_in`]).
    pub(crate) fn overriding_context(&self, project: &ProjectDecls, key: &FuncKey) -> (bool, bool) {
        let named = |entries: &[FunctionMatcher]| overrides_in(entries, project, key);
        (named(&self.allowed), named(&self.forbidden))
    }

    /// Whether the contract names `key` as a place to access its targets from: an `allowed-*`
    /// pattern names it, or the `forbidden-*` patterns leave it out. Exempt methods (construction
    /// and copies) and the guarded functions themselves are allowed for what they are, not as
    /// such places (`Diagnostic::allowed_examples`).
    pub(crate) fn names_place(&self, key: &FuncKey) -> bool {
        self.names_allowed(key) || !self.in_scope(key)
    }

    /// The same allowance, with the guarded functions `targets` allowed too.
    pub(crate) fn with_targets(self, targets: Arc<FunctionMatchers>) -> Self {
        Self {
            targets: Some(GuardedTargets {
                matchers: targets,
                only: None,
            }),
            ..self
        }
    }

    /// The same allowance, with only the guarded functions `group` (indices into the targets,
    /// ascending) allowed: a call of one of them is judged like a call of a contract naming
    /// just those.
    pub(crate) fn guarding_only(&self, group: &[usize]) -> Self {
        Self {
            targets: self.targets.clone().map(|t| GuardedTargets {
                only: Some(group.to_vec()),
                ..t
            }),
            ..self.clone()
        }
    }

    /// The same allowance, judging accesses as `attribution` says.
    pub(crate) fn with_attribution(self, attribution: Attribution) -> Self {
        Self {
            attribution,
            ..self
        }
    }

    /// The same allowance, allowing the accesses through values typed with the protocols of
    /// each `allowed-protocols` entry (`by_entry`).
    pub(crate) fn with_protocols(self, by_entry: Vec<FxHashSet<String>>) -> Self {
        let protocols = by_entry.iter().flatten().cloned().collect();
        Self {
            protocols,
            protocol_entries: by_entry,
            ..self
        }
    }

    /// The same allowance, judging the accesses of the functions some code hands on as values
    /// (`escaping`, with `unresolved = "report"`) in those functions.
    pub(crate) fn with_escaping(self, escaping: Option<Arc<FxHashSet<FuncKey>>>) -> Self {
        Self { escaping, ..self }
    }

    /// Whether `func` judges its accesses itself because code hands it on as a value
    /// ([`Self::with_escaping`]).
    fn escapes(&self, func: &FuncKey) -> bool {
        self.escaping.as_ref().is_some_and(|e| e.contains(func))
    }

    /// Whether `allowed-protocols` names a project class.
    pub(crate) fn names_protocols(&self) -> bool {
        !self.protocols.is_empty()
    }

    /// Whether an access of `member` through a value typed with `protocol` is allowed
    /// (`allowed-protocols`): the key names the protocol, and the protocol declares the member,
    /// itself or through its protocol bases. The access is allowed wherever it is judged: the
    /// type the code uses the value through is a property of the access, not of its function.
    pub(crate) fn allows_protocol(
        &self,
        decls: &ProjectDecls,
        protocol: &str,
        member: &str,
    ) -> bool {
        let allowed =
            self.protocols.contains(protocol) && decls.protocol_declares(protocol, member);
        if allowed && self.marks.protocols.is_on() {
            for (position, named) in self.protocol_entries.iter().enumerate() {
                if named.contains(protocol) {
                    self.marks.protocols.set(position);
                }
            }
        }
        allowed
    }

    /// The same allowance, allowing the accesses through a method's own receiver or not.
    pub(crate) fn with_own_receiver(self, own_receiver: bool) -> Self {
        Self {
            own_receiver,
            ..self
        }
    }

    /// The same allowance, allowing the accesses holding the lock `guarded_by` names.
    pub(crate) fn with_guarded_by(self, guarded_by: Option<LockSpec>) -> Self {
        Self { guarded_by, ..self }
    }

    /// The lock `guarded-by` names.
    pub(crate) fn guarded_by(&self) -> Option<&LockSpec> {
        self.guarded_by.as_ref()
    }

    /// Whether the contract allows the write `site` of `key`'s summary, made by `writer`, as one
    /// holding the lock `guarded-by` names ([`HeldLocks::holds`]): an access is allowed through
    /// its function ([`Self::allows`]), through its object ([`Self::owns`]), or, with a lock, by
    /// holding it. `locks` is asked only for a contract naming one.
    pub(crate) fn allows_holding<'k>(
        &self,
        cx: &CheckContext<'k>,
        locks: impl FnOnce() -> &'k HeldLocks<'k>,
        (key, writer): (&'k FuncKey, Option<&FuncKey>),
        site: &TypedFieldWriteSite,
    ) -> bool {
        self.guarded_by
            .as_ref()
            .is_some_and(|lock| locks().holds(cx, lock, (key, writer), site))
    }

    pub(crate) fn is_lexical(&self) -> bool {
        self.attribution == Attribution::Lexical
    }

    /// Whether `func`, the function an access is judged in, accesses the object as its own: a
    /// class's own initialization of `family` ([`initializes_itself`]) when the object may be its
    /// parameters `obj`, or, with `own-receiver = "allow"`, an access through the receiver of the
    /// method `func` (`self`, `cls`, `super()`) when the object the member is looked up on may be
    /// its parameters `looked_up`. For a read or a write both are the accessed object; for a call,
    /// `obj` is what the callee binds to its first parameter and `looked_up` the receiver, which
    /// a class method or a static method does not bind. An object that may be the receiver gets
    /// the benefit of the doubt, as for initialization.
    pub(crate) fn owns(
        &self,
        cx: &CheckContext<'_>,
        func: &FuncKey,
        family: &FxHashSet<String>,
        (obj, looked_up): (u64, u64),
    ) -> bool {
        initializes_itself(cx, func, family, obj)
            || self.own_receiver
                && looked_up & 1 != 0
                && cx.decls.function_decl(func).is_some_and(binds_receiver)
    }

    /// Whether the functions `key` runs access inside it ([`runs_inside_allowed`]): `key` is
    /// allowed or exempt, and the code of the functions it runs is not judged by itself alone
    /// (`attribution = "call-graph"`).
    /// It marks no entry: the walks asking it mark the allowed functions they found once they
    /// end inside allowed contexts.
    pub(crate) fn allows_callees(&self, key: &FuncKey) -> bool {
        !self.is_lexical() && self.admits(key)
    }

    /// The function an access made in `func` is judged in: `func`, or with `attribution =
    /// "lexical"` the function whose code holds it. A lambda, comprehension, or generator
    /// expression has no name a pattern could give, so its code belongs to the function it is
    /// written in. A class body's code is the class's when the module body runs its class
    /// statement (`ProjectIndex::owner_at`), and otherwise the function's that runs it once per
    /// call: the function holding a local class, or the function declaring the class's name
    /// `global` for a class named as a module-level one, itself or through the class bodies
    /// making it in turn (`ModuleDecls::made_in`).
    pub(crate) fn judged<'k>(
        &self,
        decls: &ProjectDecls,
        func: &'k FuncKey,
    ) -> std::borrow::Cow<'k, FuncKey> {
        if !self.is_lexical() {
            return std::borrow::Cow::Borrowed(func);
        }
        let mut qualname = func.qualname.as_str();
        let made_in = decls
            .module(&func.module)
            .and_then(|m| m.made_in.as_deref());
        loop {
            let last = qualname.rsplit_once('.').map_or(qualname, |(_, last)| last);
            let synthetic = last.starts_with('<') && qualname != "<module>";
            if !synthetic
                && (!decls.is_project_class(&format!("{}.{qualname}", func.module))
                    || !made_in_function(decls, &func.module, qualname))
            {
                break;
            }
            qualname = runner_of(made_in, qualname).unwrap_or("<module>");
        }
        if qualname == func.qualname {
            return std::borrow::Cow::Borrowed(func);
        }
        std::borrow::Cow::Owned(FuncKey {
            module: func.module.clone(),
            qualname: qualname.to_owned(),
        })
    }

    /// [`Self::judged`] for an access in `func` to an object that may be its parameters `obj`
    /// (one mask, or several), with the parameters of the judged function the object may be: the
    /// parameters of a scope a function holds are none of the function's, while the function's
    /// own parameters the scope reads through closure cells are
    /// ([`heki_effect::CapturedParams`]).
    pub(crate) fn judged_access<'k, M: ParamMasks>(
        &self,
        decls: &ProjectDecls,
        func: &'k FuncKey,
        obj: M,
    ) -> (std::borrow::Cow<'k, FuncKey>, M) {
        let judged = self.judged(decls, func);
        if *judged == *func {
            return (judged, obj);
        }
        let captured = decls
            .function_decl(func)
            .and_then(|d| d.captured_params.as_deref());
        let obj = obj.map(|mask| captured.map_or(0, |c| c.owner_params(&judged.qualname, mask)));
        (judged, obj)
    }

    /// Whether the contract has `forbidden-*` patterns.
    pub(crate) fn has_forbidden(&self) -> bool {
        !self.forbidden.is_empty()
    }

    /// Whether an access by `key` falls under the contract: every function without
    /// `forbidden-*`, else the functions they name.
    pub(crate) fn in_scope(&self, key: &FuncKey) -> bool {
        self.forbidden.is_empty() || self.forbidden.any(key)
    }

    /// `outside the <owners> of <label>`, or `inside the forbidden <who> of <label>` for a
    /// contract with `forbidden-*` (`label`: [`heki_env::contract_label`]).
    pub(crate) fn where_text(&self, owners: &str, forbidden: &str, label: &str) -> String {
        if self.has_forbidden() {
            format!("inside the {forbidden} of {label}")
        } else {
            format!("outside the {owners} of {label}")
        }
    }
}

/// Whether a function runs the `class` statement of the class `qualname` of `module_name`, once
/// per call: the code running it ([`runner_of`]), followed through the class bodies that run it
/// in turn, is a function. A chain ending at the module body is run once, and so is one coming
/// back to a class passed already: `global` declarations in class bodies can make two classes
/// each other's maker (`class A` holding `global B; class B`, whose body holds `global A;
/// class A`), and only the module body runs the outer statement.
fn made_in_function(decls: &ProjectDecls, module_name: &str, qualname: &str) -> bool {
    let made_in = decls.module(module_name).and_then(|m| m.made_in.as_deref());
    let mut passed: Vec<&str> = Vec::new();
    let mut class = qualname;
    while let Some(runner) = runner_of(made_in, class) {
        if !decls.is_project_class(&format!("{module_name}.{runner}")) {
            return true;
        }
        if passed.contains(&runner) {
            return false;
        }
        passed.push(class);
        class = runner;
    }
    false
}

/// The scope whose run makes the definition or synthetic scope `qualname` and holds its code: the
/// function or class body declaring its name `global` (`ModuleDecls::made_in`), else the scope it
/// is written in (the function of `f.<locals>.C`); `None` for the module body.
fn runner_of<'q>(
    made_in: Option<&'q std::collections::BTreeMap<String, String>>,
    qualname: &'q str,
) -> Option<&'q str> {
    made_in
        .and_then(|m| m.get(qualname))
        .map(String::as_str)
        .or_else(|| {
            let (holder, _) = qualname.rsplit_once('.')?;
            Some(holder.strip_suffix(".<locals>").unwrap_or(holder))
        })
}

/// A private helper delegates responsibility to its project callers: the call sites that run
/// its own body (`EffectSummary::body_facts`) and so receive its writes and reads. A private
/// `async def` only scheduled (never awaited) or a private generator whose generators all
/// escape keeps its reports. So does a private function that only private functions of its own
/// recursion call (`_walk` calling itself, exposed as a callback): going up through private
/// callers never reaches a function that reports, so the access would be reported nowhere.
///
/// The answers are kept per way of handing over ([`Handover`]) for every private function a walk
/// up the callers passes, and a later walk stops at them: the questions about every helper of a
/// chain together pass each caller once.
#[derive(Default)]
pub(crate) struct Delegations {
    every: std::cell::RefCell<FxHashMap<FuncKey, Delegation>>,
    by_implementation: std::cell::RefCell<FxHashMap<FuncKey, Delegation>>,
}

/// What [`Delegations`] knows of a private function.
#[derive(Debug, Clone, Copy)]
struct Delegation {
    /// Some call site runs its body: a private callee's accesses go up through it, else they
    /// stay in it.
    called: bool,
    delegates: bool,
}

impl Delegations {
    /// Whether `key` delegates its accesses: some private function its callers running its
    /// body lead up to (itself included) has a caller leaving the recursion. A caller leaves it
    /// when it is public, when it only hands the accesses to what it returns, or when no call
    /// runs it. Every function the walk passes gets its answer: those leading up to a function
    /// with such a caller delegate, the others do not.
    fn delegates(
        &self,
        index: &ProjectIndex,
        sites: &SitesByCaller<'_>,
        key: &FuncKey,
        handover: Handover,
    ) -> bool {
        if !is_private(&key.qualname) {
            return false;
        }
        let known = match handover {
            Handover::Every => &self.every,
            Handover::ByImplementation => &self.by_implementation,
        };
        if let Some(d) = known.borrow().get(key) {
            return d.delegates;
        }
        let mut known = known.borrow_mut();
        let callers_running = |func: &FuncKey| {
            index.summary(func).map_or_else(Vec::new, |s| {
                let mut callers = callers_of(index, sites, func, s.body_facts());
                callers.retain(|c| handover.hands_over(c));
                callers
            })
        };
        // The private functions the walk passes, by their place in `funcs`: the callers running
        // each, and the functions of the walk each one runs.
        let mut funcs = vec![key.clone()];
        let mut places: FxHashMap<FuncKey, usize> = FxHashMap::from_iter([(key.clone(), 0)]);
        let mut running = vec![callers_running(key)];
        let key_called = !running[0].is_empty();
        let mut runs: Vec<Vec<usize>> = vec![Vec::new()];
        let mut leaving = Vec::new();
        let mut i = 0;
        while i < funcs.len() {
            let mut leaves = false;
            for c in std::mem::take(&mut running[i]) {
                if !is_private(&c.caller.qualname) || c.into != Facts::Body {
                    leaves = true;
                    continue;
                }
                let caller = match (known.get(c.caller), places.get(c.caller)) {
                    (Some(d), _) => {
                        leaves |= d.delegates || !d.called;
                        continue;
                    }
                    (None, Some(&j)) => j,
                    (None, None) => {
                        let callers = callers_running(c.caller);
                        if callers.is_empty() {
                            let uncalled = Delegation {
                                called: false,
                                delegates: false,
                            };
                            known.insert(c.caller.clone(), uncalled);
                            leaves = true;
                            continue;
                        }
                        places.insert(c.caller.clone(), funcs.len());
                        funcs.push(c.caller.clone());
                        running.push(callers);
                        runs.push(Vec::new());
                        funcs.len() - 1
                    }
                };
                runs[caller].push(i);
            }
            if leaves {
                leaving.push(i);
            }
            i += 1;
        }
        // A function delegates when a caller it hands its accesses to does.
        let mut delegating = vec![false; funcs.len()];
        for &i in &leaving {
            delegating[i] = true;
        }
        while let Some(i) = leaving.pop() {
            for &j in &runs[i] {
                if !delegating[j] {
                    delegating[j] = true;
                    leaving.push(j);
                }
            }
        }
        let delegates = delegating[0];
        for (i, (func, delegates)) in funcs.into_iter().zip(delegating).enumerate() {
            let called = i > 0 || key_called;
            known.insert(func, Delegation { called, delegates });
        }
        delegates
    }
}

/// Which call sites hand the accesses of a private callee to its callers ([`Delegations`]).
#[derive(Debug, Clone, Copy)]
enum Handover {
    /// Every call running the callee's body.
    Every,
    /// Every call but one through a protocol that declares the method
    /// ([`heki_effect::CallSite::declared`]): the read and call contracts judge such a call by
    /// the declaration, so what an implementation does inside stays with the implementation.
    ByImplementation,
}

impl Handover {
    fn hands_over(self, c: &Caller<'_>) -> bool {
        match self {
            Self::Every => true,
            Self::ByImplementation => c.site.declared().is_empty(),
        }
    }
}

/// Which callers of the function [`outside_allowed`] starts from it follows: all,
/// or only those keeping the accesses with the function (`!Handover::hands_over`).
#[derive(Debug, Clone, Copy)]
enum FirstCallers {
    All,
    KeptBy(Handover),
}

impl FirstCallers {
    fn follows(self, c: &Caller<'_>) -> bool {
        match self {
            Self::All => true,
            Self::KeptBy(handover) => !handover.hands_over(c),
        }
    }
}

/// One project call site that runs the facts `facts` of a function: the caller, the site and
/// the binding of the function there, and which of the caller's facts receive them (its body,
/// or what iterating the object it returns runs).
struct Caller<'a> {
    caller: &'a FuncKey,
    path: &'a Path,
    site: &'a CallSite,
    bc: &'a BoundCallee,
    into: Facts,
    /// The project function that iterates the function's result there (`SiteRole::Through`).
    via: Option<&'a FuncKey>,
}

/// The call sites running `facts` of `callee` ([`heki_effect::ProjectIndex::delivery`]), by
/// caller and in source order. A generator caller's body is its iteration (`Facts::Result`).
fn callers_of<'a>(
    index: &'a ProjectIndex,
    sites: &SitesByCaller<'a>,
    callee: &FuncKey,
    facts: Facts,
) -> Vec<Caller<'a>> {
    let summary = index.summary(callee);
    let mut callers: Vec<&FuncKey> = index
        .reverse_call_graph
        .get(callee)
        .into_iter()
        .flatten()
        .collect();
    callers.sort();
    let mut out = Vec::new();
    for caller in callers {
        let caller_body = index
            .summary(caller)
            .map_or(Facts::Body, EffectSummary::body_facts);
        for &(path, site) in sites.get(caller).into_iter().flatten() {
            for bc in site
                .project_callees()
                .iter()
                .filter(|bc| bc.callee == *callee)
            {
                let Some(d) = summary
                    .and_then(|s| index.delivery(site, s))
                    .filter(|d| d.from == facts)
                else {
                    continue;
                };
                let into = match d.into {
                    Facts::Body => caller_body,
                    Facts::Result => Facts::Result,
                };
                out.push(Caller {
                    // A call in a class statement the module body runs is the class's.
                    caller: index.owner_at(&site.caller, site.span),
                    path,

                    site,
                    bc,
                    into,
                    via: d.via,
                });
            }
        }
    }
    out
}

/// One mask of the parameters an object may be, or several ([`Allowance::judged_access`]).
pub(crate) trait ParamMasks {
    /// Each mask through `f`.
    fn map(self, f: impl Fn(u64) -> u64) -> Self;
}

impl ParamMasks for u64 {
    fn map(self, f: impl Fn(u64) -> u64) -> Self {
        f(self)
    }
}

impl ParamMasks for (u64, u64) {
    fn map(self, f: impl Fn(u64) -> u64) -> Self {
        (f(self.0), f(self.1))
    }
}

/// Whether a function binds a receiver to its first parameter: a method (an instance method's
/// `self`, a class method's `cls`) that is no static method.
pub(crate) fn binds_receiver(decl: &heki_effect::FunctionDecl) -> bool {
    decl.is_method && !decl.is_staticmethod
}

/// A class's own initialization ([`initializes_own_self`]) of a class of the target's `family`:
/// `key` is an initializer of such a class, and the accessed object may be its own instance
/// (`obj_params` bit 0, `self`). Only an object that is provably not `self` (another parameter, a
/// fresh instance, an attribute) stays reported.
pub(crate) fn initializes_itself(
    cx: &CheckContext<'_>,
    key: &FuncKey,
    family: &FxHashSet<String>,
    obj_params: u64,
) -> bool {
    cx.index.summary(key).is_some_and(|s| {
        initializes_own_self(key, s, obj_params)
            && s.owner_class_qualname
                .as_deref()
                .is_some_and(|owner| family.contains(&format!("{}.{owner}", key.module)))
    })
}

/// Whether `func` (about to be reported for an access to an object that may be its parameters
/// `obj`) only runs inside allowed contexts: it has project callers, and every path up the
/// reverse call graph reaches an allowed or exempt function, or an initializer of the target
/// family on its own `self`, before a function without callers. Such a function is part of the
/// owner's operations, like a hook that a store operation runs. The walk goes breadth first over
/// `(function, facts, object parameters)` states along the call sites that run those facts; a
/// function returning a generator is no context of the generator's body (it does not run it), so
/// the walk goes on to where the object it returns is iterated. Paths that only cycle add no
/// allowed context, so a function reached through cycles alone keeps its report. Initializers
/// end the walk negatively: constructor calls also bind the initializers of subclasses (CHA), so
/// their callers are not known exactly. Judged lexically, an allowed function allows its own
/// code only ([`Allowance::allows_callees`]), while a class's own initialization still covers
/// the helpers it passes `self` to: only such initializers are contexts, and a path no longer
/// handing on the object cannot reach one.
fn runs_inside_allowed(
    cx: &CheckContext<'_>,
    sites: &SitesByCaller<'_>,
    allowance: &Allowance,
    family: &FxHashSet<String>,
    func: &FuncKey,
    obj: u64,
) -> bool {
    let first = FirstCallers::All;
    walk_callers(cx, sites, allowance, family, (func, obj, first), false).is_none()
}

/// The answers of [`judged_outside_allowed`] for the accesses of one contract to one family of
/// target classes, by the accessing function and the parameters its object may be: the
/// accesses of one function to one object share an answer, and each would walk the same callers.
pub(crate) type InsideAllowed<'k> = FxHashMap<(&'k FuncKey, u64), Option<Entering>>;

/// [`outside_allowed`] for an access in `func` to an object that may be its parameters `obj`,
/// in the function the contract judges it in ([`Allowance::judged_access`]): `None` when that
/// function only runs inside allowed contexts ([`runs_inside_allowed`]).
fn judged_outside_allowed<'k>(
    cx: &CheckContext<'_>,
    sites: &SitesByCaller<'_>,
    allowance: &Allowance,
    family: &FxHashSet<String>,
    (func, obj): (&'k FuncKey, u64),
    inside: &mut InsideAllowed<'k>,
) -> Option<Entering> {
    (inside.entry((func, obj)).or_insert_with(|| {
        let (judged, obj) = allowance.judged_access(cx.decls, func, obj);
        outside_allowed(
            cx,
            sites,
            allowance,
            family,
            &judged,
            obj,
            FirstCallers::All,
        )
    }))
    .clone()
}

/// Whether `func` runs outside allowed contexts ([`runs_inside_allowed`]) along the paths through
/// its callers `first`: `None` when it does not, else the project functions calling it from
/// outside them, when the contract names its owners ([`Entering`]).
fn outside_allowed(
    cx: &CheckContext<'_>,
    sites: &SitesByCaller<'_>,
    allowance: &Allowance,
    family: &FxHashSet<String>,
    func: &FuncKey,
    obj: u64,
    first: FirstCallers,
) -> Option<Entering> {
    // Judged lexically or by `forbidden-*`, a function's callers do not make its report.
    let names = !allowance.is_lexical() && !allowance.has_forbidden();
    walk_callers(cx, sites, allowance, family, (func, obj, first), names)
}

/// The callers of a reported function that make it run outside the allowed functions
/// ([`outside_allowed`]): for each such caller, a path up the callers that starts outside them,
/// as the calls from where it starts down to the function, and the place among them of the
/// caller's call. The caller is the lowest function on the path that runs what it calls rather
/// than handing it back ([`Facts::Result`]: a generator an owner returns runs where it is
/// iterated), and a path where none runs it names none. A message names the first two and
/// counts the others. A function nothing calls from outside names none.
#[derive(Debug, Clone, Default)]
pub(crate) struct Entering {
    paths: Vec<(Vec<CallHop>, usize)>,
}

impl Entering {
    /// Add the path `hops` whose call `runs` is its caller's, unless a path through that caller
    /// is there already (`callers`, the callers added).
    fn add(&mut self, callers: &mut FxHashSet<FuncKey>, (hops, runs): (Vec<CallHop>, usize)) {
        if callers.insert(hops[runs].caller.clone()) {
            self.paths.push((hops, runs));
        }
    }

    /// The calls of the paths, as the report's related locations.
    pub(crate) fn hops(&self) -> impl Iterator<Item = &CallHop> {
        self.paths.iter().flat_map(|(hops, _)| hops)
    }

    /// What a report's message says of the callers (`: called from `f` (line 3), which is not
    /// an owner`): nothing without callers.
    fn text(&self) -> Text {
        if self.paths.is_empty() {
            return Text::default();
        }
        let more = self.paths.len().saturating_sub(2);
        let mut text = Text::from(": called from ");
        for (k, (hops, runs)) in self.paths.iter().take(2).enumerate() {
            if k > 0 {
                text.push_str(if more == 0 { " and " } else { ", " });
            }
            let call = &hops[*runs];
            text.append(text![
                format!("`{}` (line ", call.caller.fqn()),
                Piece::Line(heki_ast::Place::new(&call.path, call.span)),
                ")"
            ]);
        }
        if more > 0 {
            text.push_str(&format!(", and {more} more"));
        }
        text.push_str(if self.paths.len() == 1 {
            ", which is not an owner"
        } else {
            ", which are not owners"
        });
        text
    }
}

/// A function the walk of [`walk_callers`] passes: the facts of it that run the accesses, the
/// parameters the object may be, and, above the start, the state of the function it calls, with
/// the file and the span of the call.
struct Above<'a> {
    func: FuncKey,
    facts: Facts,
    obj: u64,
    calls: Option<(usize, &'a Path, Span)>,
}

/// The calls from the function of state `j` of a walk down to its start, the first call first,
/// and the place among them of the lowest call by a function that runs what it calls (not
/// [`Facts::Result`]), if one does.
fn calls_down(states: &[Above<'_>], mut j: usize) -> (Vec<CallHop>, Option<usize>) {
    let mut hops = Vec::new();
    let mut runs = None;
    while let Some((below, path, span)) = states[j].calls {
        runs = (states[j].facts != Facts::Result)
            .then_some(hops.len())
            .or(runs);
        hops.push(CallHop {
            caller: states[j].func.clone(),
            callee: states[below].func.fqn(),
            span,
            path: path.to_path_buf(),
        });
        j = below;
    }
    (hops, runs)
}

/// The walk of [`runs_inside_allowed`] from `func` along the paths through its callers `first`:
/// `None` inside allowed contexts. Outside them, with `names`, it walks every path and keeps the
/// callers of `func` whose paths start outside ([`Entering`]). Without, it stops at the first.
fn walk_callers(
    cx: &CheckContext<'_>,
    sites: &SitesByCaller<'_>,
    allowance: &Allowance,
    family: &FxHashSet<String>,
    (func, obj, first): (&FuncKey, u64, FirstCallers),
    names: bool,
) -> Option<Entering> {
    if is_initializer(func) {
        return Some(Entering::default());
    }
    let facts = cx
        .index
        .summary(func)
        .map_or(Facts::Body, EffectSummary::body_facts);
    let mut states = vec![Above {
        func: func.clone(),
        facts,
        obj,
        calls: None,
    }];
    let mut visited: FxHashSet<(FuncKey, Facts, u64)> = FxHashSet::default();
    visited.insert((func.clone(), facts, obj));
    let mut allowed_contexts = false;
    // The allowed functions the paths end in, marked once every path ends in one.
    let mut allowed_on_paths: Vec<&FuncKey> = Vec::new();
    // The paths starting outside, once one does, and the callers of `func` they go through.
    let mut outside: Option<Entering> = None;
    let mut entering = FxHashSet::default();
    let mut first = Some(first);
    let mut i = 0;
    // Without `names`, the walk stops after the state where a path starts outside.
    while i < states.len() && (names || outside.is_none()) {
        let (callee, facts, obj) = (states[i].func.clone(), states[i].facts, states[i].obj);
        let mut callers = callers_of(cx.index, sites, &callee, facts);
        if let Some(first) = first.take() {
            callers.retain(|c| first.follows(c));
        }
        if callers.is_empty() {
            // A function without project callers, outside every allowed context.
            let found = outside.get_or_insert_default();
            // A path whose functions only hand the object back runs it outside the project:
            // no caller of it runs it.
            if names
                && i > 0
                && let (hops, Some(runs)) = calls_down(&states, i)
            {
                found.add(&mut entering, (hops, runs));
            }
        }
        for c in callers {
            let caller_obj = c.bc.caller_params_of(obj);
            if allowance.is_lexical() && caller_obj == 0 {
                return Some(Entering::default());
            }
            let above = |facts| Above {
                func: c.caller.clone(),
                facts,
                obj: caller_obj,
                calls: Some((i, c.path, c.site.span)),
            };
            // A function returning the object does not run what iterating it runs.
            if c.into == Facts::Result {
                if visited.insert((c.caller.clone(), Facts::Result, caller_obj)) {
                    states.push(above(Facts::Result));
                }
                continue;
            }
            let allowed = std::iter::once(c.caller)
                .chain(c.via)
                .find(|k| allowance.allows_callees(k));
            if let Some(allowed) = allowed {
                allowed_on_paths.push(allowed);
                allowed_contexts = true;
            } else if initializes_itself(cx, c.caller, family, caller_obj) {
                allowed_contexts = true;
            } else if is_initializer(c.caller) {
                let found = outside.get_or_insert_default();
                if names {
                    let call = CallHop {
                        caller: c.caller.clone(),
                        callee: callee.fqn(),
                        span: c.site.span,
                        path: c.path.to_path_buf(),
                    };
                    let (below, runs) = calls_down(&states, i);
                    let hops = std::iter::once(call).chain(below).collect();
                    found.add(&mut entering, (hops, runs.map_or(0, |k| k + 1)));
                }
            } else if visited.insert((c.caller.clone(), c.into, caller_obj)) {
                states.push(above(c.into));
            }
        }
        i += 1;
    }
    if outside.is_some() {
        return outside;
    }
    if allowed_contexts {
        allowed_on_paths.into_iter().for_each(|k| allowance.mark(k));
        return None;
    }
    Some(Entering::default())
}

/// Whether the helper `bc` calls changes the typed field `w` (an `IndirectHelper` write, or an
/// `IndirectItemMut` one of an entry of its value) that its caller hands it, as the field's
/// value or as the instance holding it, itself or through the callees it hands the argument
/// to. `delivers` says what of a callee runs at a call
/// (`None`: nothing that counts, such as a callee the contract allows). The helper's summary
/// also holds what its callees change, so a change made only inside allowed callees is no write
/// of the helper's caller. `count_attr` leaves out changes already judged by the
/// entry the helper writes.
pub(crate) fn helper_changes_field<'s>(
    cx: &CheckContext<'_>,
    sites: &SitesByCaller<'s>,
    bc: &BoundCallee,
    w: &TypedFieldWriteSite,
    count_attr: impl Fn(&FuncKey, usize, &str) -> bool,
    delivers: impl Fn(&'s CallSite, &FuncKey) -> Option<Delivery<'s>>,
) -> bool {
    bc.params.iter().enumerate().any(|(k, o)| {
        let want = if o
            .fields()
            .any(|(class, attr, _)| class == w.class_qualname && attr == w.attr)
        {
            if w.kind == WriteKind::IndirectItemMut {
                ParamChange::Entries
            } else {
                ParamChange::Itself
            }
        } else if o.instance_classes().any(|c| *c == w.class_qualname) {
            ParamChange::Attr(&w.attr)
        } else {
            return false;
        };
        changes_param(
            cx,
            sites,
            (&bc.callee, k),
            want,
            &w.class_qualname,
            &count_attr,
            &delivers,
        )
    })
}

/// Whether the helper call behind the `IndirectHelper` write `w` (its last hop) changes the
/// field outside the functions `allowed` names. A call that is no longer found counts.
fn indirect_write_outside(
    cx: &CheckContext<'_>,
    sites: &SitesByCaller<'_>,
    w: &TypedFieldWriteSite,
    allowed: impl Fn(&FuncKey) -> bool,
) -> bool {
    let hop = w
        .via_chain
        .last()
        .expect("the chain of an `IndirectHelper` write ends at the helper call");
    let helpers: Vec<&BoundCallee> = sites
        .get(&hop.caller)
        .into_iter()
        .flatten()
        .filter(|(_, s)| s.span == hop.span)
        .flat_map(|(_, s)| s.project_callees())
        .filter(|bc| bc.callee.fqn() == hop.callee)
        .collect();
    helpers.is_empty()
        || helpers.into_iter().any(|bc| {
            helper_changes_field(
                cx,
                sites,
                bc,
                w,
                |_, _, _| true,
                |site, callee| {
                    if allowed(callee) {
                        return None;
                    }
                    let summary = cx.index.summary(callee)?;
                    cx.index
                        .delivery(site, summary)
                        .filter(|d| d.into == Facts::Body)
                },
            )
        })
}

/// What change of a parameter counts: an in-place change of the value itself (what a handed
/// field's `IndirectHelper` write is), of an entry it holds as part of it
/// (`EffectSummary::entry_change_params`, an `IndirectItemMut` write), any in-place change of it
/// or below it, a change of its attribute (rebinding it, or changing its value in place), or of
/// any of its attributes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum ParamChange<'a> {
    Itself,
    Entries,
    Any,
    Attr(&'a str),
    Attrs,
}

/// Whether `func` changes its parameter `k` as `want` says, in its own body or through the
/// callees it hands the parameter to. A callee whose facts arrive other than as its body (what
/// iterating a plain function's result runs) counts as changing it: that is not followed.
/// `target` is the class holding the attribute a change is judged against.
fn changes_param<'s>(
    cx: &CheckContext<'_>,
    sites: &SitesByCaller<'s>,
    (func, k): (&FuncKey, usize),
    want: ParamChange<'_>,
    target: &str,
    count_attr: &impl Fn(&FuncKey, usize, &str) -> bool,
    delivers: &impl Fn(&'s CallSite, &FuncKey) -> Option<Delivery<'s>>,
) -> bool {
    let mut stack = vec![(func.clone(), k, want)];
    let mut seen: FxHashSet<(FuncKey, usize, ParamChange<'_>)> = FxHashSet::default();
    while let Some((func, k, want)) = stack.pop() {
        if !seen.insert((func.clone(), k, want)) {
            continue;
        }
        let local = cx
            .index
            .file_of(&func)
            .and_then(|p| cx.index.files[p].local_functions.get(&func));
        let paths = u8::try_from(k)
            .ok()
            .and_then(|k| local?.mutated_param_paths.get(&k));
        let changed_here = match want {
            ParamChange::Itself => paths.is_some_and(|p| p.contains("")),
            ParamChange::Entries => {
                k < 64 && local.is_some_and(|s| s.entry_change_params & (1u64 << k) != 0)
            }
            ParamChange::Any => {
                k < 64 && local.is_some_and(|s| s.mutates_params & (1u64 << k) != 0)
            }
            ParamChange::Attr(attr) => {
                paths.is_some_and(|p| p.contains(attr)) && count_attr(&func, k, attr)
            }
            ParamChange::Attrs => paths.is_some_and(|p| {
                p.iter()
                    .any(|path| !path.is_empty() && path != ELEMENTS_PATH)
            }),
        };
        if changed_here {
            return true;
        }
        for (_, site) in sites.get(&func).into_iter().flatten() {
            for callee in site.project_callees() {
                let typed = cx.index.summary(&callee.callee);
                let handed: Vec<(usize, ParamChange<'_>)> = callee
                    .params
                    .iter()
                    .enumerate()
                    .flat_map(|(j, o)| {
                        let classes =
                            typed.and_then(|s| s.typed_param_classes.get(&u8::try_from(j).ok()?));
                        // Its typed write sites name the target when every class it may be
                        // is the target's class or a subclass.
                        let covers = classes.is_some_and(|cs| {
                            !cs.is_empty() && cs.iter().all(|c| cx.decls.derives_from(c, target))
                        });
                        handed_changes(o, k, want, classes.is_some(), covers)
                            .into_iter()
                            .map(move |next| (j, next))
                    })
                    .collect();
                if handed.is_empty() {
                    continue;
                }
                // Calling a method that changes its receiver in place on the parameter, or on
                // a part of it, is the function's own change at the call, as calling a builtin
                // container's changing method is, whatever the contract allows of the method.
                let on_receiver = handed.iter().any(|(j, next)| {
                    *j == 0 && matches!(next, ParamChange::Itself | ParamChange::Any)
                });
                if on_receiver && cx.index.changes_receiver(site, callee) {
                    return true;
                }
                let (Some(summary), Some(d)) = (
                    cx.index.summary(&callee.callee),
                    delivers(site, &callee.callee),
                ) else {
                    continue;
                };
                if d.from != summary.body_facts() {
                    return true;
                }
                stack.extend(
                    handed
                        .into_iter()
                        .map(|(j, next)| (callee.callee.clone(), j, next)),
                );
            }
        }
    }
    false
}

/// The changes of a callee's parameter, bound to the argument `o`, that change the caller's
/// parameter `k` as `want` says; `typed`: the callee types its parameter with a project class,
/// `covers`: every class it may be is the class of the attribute `want` names, or a subclass.
/// For an entry, they mirror `heki_effect`'s propagation of `entry_change_params`.
fn handed_changes<'a>(
    o: &ArgOrigin,
    k: usize,
    want: ParamChange<'a>,
    typed: bool,
    covers: bool,
) -> Vec<ParamChange<'a>> {
    let is_k = |p: &u8| usize::from(*p) == k;
    match (&o.param, want) {
        // A callee that types the handed parameter with the target's class records its own
        // attribute changes as typed write sites (`EffectSummary::typed_param_classes`): they
        // are judged there, as when the caller calls it directly, not charged to this caller.
        // One typed with a base class does not cover the target.
        (Some((p, None)), ParamChange::Attr(_)) if is_k(p) && covers => Vec::new(),
        (Some((p, None)), _) if is_k(p) => vec![want],
        // A shallow copy holding the parameter's entries, or an entry of it: changed in place,
        // its own entries so changed, or an attribute of it written that neither the callee nor
        // the caller ties to a project class.
        (None, ParamChange::Entries) => {
            if o.rare()
                .param_copy
                .as_ref()
                .is_some_and(|(p, a)| is_k(p) && a.is_none())
            {
                vec![want]
            } else if k < 64 && o.rare().param_entries & (1u64 << k) != 0 {
                let mut wants = vec![ParamChange::Itself, ParamChange::Entries];
                if !typed && o.instance_classes().next().is_none() {
                    wants.push(ParamChange::Attrs);
                }
                wants
            } else {
                Vec::new()
            }
        }
        // The callee is handed a part of the parameter: a change there is below the value, or
        // of another attribute.
        (Some((_, Some(_))), ParamChange::Itself | ParamChange::Entries) => Vec::new(),
        (Some((p, Some(attr))), ParamChange::Attr(a)) if is_k(p) && a != attr => Vec::new(),
        (Some((p, Some(_))), _) if is_k(p) => vec![ParamChange::Any],
        _ => Vec::new(),
    }
}

/// One call instruction: what it calls (a value, or a method of its receiver) and its arguments.
pub(crate) struct CallInst<'i> {
    callee_var: Option<VarId>,
    /// `recv.method(...)`: the receiver and the method name.
    pub(crate) recv: Option<(VarId, &'i str)>,
    pub(crate) args: &'i [VarId],
    pub(crate) kwargs: &'i [(Option<String>, VarId)],
}

impl<'i> CallInst<'i> {
    /// `None` for an instruction that is no call.
    pub(crate) fn of(kind: &'i InstKind) -> Option<Self> {
        match kind {
            InstKind::Call {
                callee_var,
                args,
                kwargs,
                ..
            } => Some(Self {
                callee_var: *callee_var,
                recv: None,
                args,
                kwargs,
            }),
            InstKind::MethodCall {
                recv,
                method,
                args,
                kwargs,
                ..
            } => Some(Self {
                callee_var: None,
                recv: Some((*recv, method)),
                args,
                kwargs,
            }),
            _ => None,
        }
    }

    /// Like [`Self::of`], and a subscript is the call of its object's `__getitem__` with the
    /// index as its one argument (`numpy.r_[acc, x]`).
    pub(crate) fn of_or_subscript(kind: &'i InstKind) -> Option<Self> {
        match kind {
            InstKind::SubscriptLoad { index, .. } => Some(Self {
                callee_var: None,
                recv: None,
                args: std::slice::from_ref(index),
                kwargs: &[],
            }),
            _ => Self::of(kind),
        }
    }

    /// The functions the call runs, with the values `types` infers.
    pub(crate) fn callee(&self, tcx: &TypeCtx<'_>, types: &FxHashMap<VarId, Val>) -> Callee {
        match self.recv {
            Some((recv, method)) => tcx.resolve_method(types.get(&recv), method),
            None => tcx.resolve_call(self.callee_var.and_then(|v| types.get(&v))),
        }
    }

    /// [`Self::callee`], a bound method a variable of the function of `shape` holds
    /// (`m = obj.method; m()`) resolved as the call of the method on its receiver
    /// ([`TypeCtx::resolve_held_call`]).
    pub(crate) fn held_callee(
        &self,
        tcx: &TypeCtx<'_>,
        shape: &FnShape<'_>,
        types: &FxHashMap<VarId, Val>,
    ) -> Callee {
        match self.recv {
            Some(_) => self.callee(tcx, types),
            None => tcx.resolve_held_call(self.callee_var, (shape, types), |v| types.get(&v)),
        }
    }
}

/// The arguments of a call of the project function `decl` by the callee's parameter positions:
/// a bound method's receiver at 0 (not for a class method's class or a static method),
/// positional and keyword arguments by the parameter they bind
/// ([`heki_effect::FunctionDecl::positional_param`],
/// [`heki_effect::FunctionDecl::keyword_param`]).
pub(crate) fn bind_arguments(
    decl: &heki_effect::FunctionDecl,
    binds_recv: bool,
    recv: Option<VarId>,
    args: &[VarId],
    kwargs: &[(Option<String>, VarId)],
) -> Vec<(usize, VarId)> {
    let offset = usize::from(binds_recv && !decl.is_staticmethod);
    let mut bound: Vec<(usize, VarId)> = Vec::new();
    if offset == 1
        && !decl.is_classmethod
        && let Some(r) = recv
    {
        bound.push((0, r));
    }
    let positions = args.iter().enumerate();
    bound.extend(positions.filter_map(|(i, v)| Some((decl.positional_param(i + offset)?, *v))));
    for (name, v) in kwargs {
        if let Some(pos) = name.as_ref().and_then(|n| decl.keyword_param(n)) {
            bound.push((pos, *v));
        }
    }
    bound
}

/// The facts of `callee` that run in the body of `site`'s caller
/// ([`heki_effect::ProjectIndex::delivery`]): its body where the call runs it, or what iterating
/// the object it returns runs where that object is iterated or handed to a function iterating
/// it. A generator function's body runs there, never at its call; `None` where nothing of it
/// runs in the caller (a generator never iterated, a coroutine never awaited, an object the
/// caller returns).
pub(crate) fn facts_run_at<'s>(
    index: &ProjectIndex,
    site: &CallSite,
    callee: &'s EffectSummary,
) -> Option<&'s EffectSummary> {
    let d = index.delivery(site, callee)?;
    (d.into == Facts::Body)
        .then(|| callee.facts(d.from))
        .flatten()
}

/// One violation site: the function holding the write, read, or call (fqn) and its span there.
pub(crate) type SiteId = (String, Span);

/// What one access of a site reaches: the member as the code names it
/// (`pkg.store.Local._items`), and the access, the name it writes, reads, or calls whatever class
/// holds it (`._items`). A site makes one access per such name: one access may reach the member
/// of each class its receiver may be (a receiver of a union type), and the accesses of a helper
/// storing two entries, or of `vars(obj).update(a=1, b=2)`, are two at one site.
#[derive(Clone, Copy)]
pub(crate) struct Accessed<'a> {
    member: &'a str,
    access: &'a str,
}

impl<'a> Accessed<'a> {
    /// The member `member` of `class`, which an access of the rest of its name reaches.
    pub(crate) fn of_class(member: &'a str, class: &str) -> Self {
        let access = member.strip_prefix(class).unwrap_or(member);
        Self { member, access }
    }

    /// A member that is the only one its access reaches: a name outside the project, a call (of
    /// the functions it may run, joined, [`call_owners::called_members`]), a name heki cannot
    /// tie to a class.
    pub(crate) fn alone(member: &'a str) -> Self {
        Self {
            member,
            access: member,
        }
    }
}

/// An access and the member it reaches ([`Accessed`]), owned.
type Reaching = (String, String);

/// What some reports stand for ([`MergedReports::reached`]): what their own sites reach (the
/// access and the member), each with those sites, and the groups of sites they stand for, whose
/// sites carry what each reaches.
type ReachedOf<'r> = (
    Vec<(&'r Reaching, BTreeSet<&'r SiteId>)>,
    BTreeSet<SiteGroup>,
);

/// What the accesses of a place reach ([`MergedReports::names_at`]): each access (a site and the
/// name it accesses) by the name of the members it reaches, joined by `|` where it may reach
/// several (a write through a receiver of a union type), and each such name with the number of
/// the place's accesses it names.
#[derive(Default)]
struct NamesAt<'r> {
    of: BTreeMap<(&'r SiteId, &'r str), String>,
    sites: BTreeMap<String, u32>,
}

/// What `reports` stand for together ([`ReachedOf`]).
fn reached_of<'r>(reports: &[&'r MergedReport<'_>]) -> ReachedOf<'r> {
    let mut own: BTreeMap<&Reaching, BTreeSet<&SiteId>> = BTreeMap::new();
    let mut groups = BTreeSet::new();
    for r in reports {
        for (reach, sites) in &r.reached {
            own.entry(reach).or_default().extend(sites);
        }
        groups.extend(&r.groups);
    }
    (own.into_iter().collect(), groups)
}

/// The reports of a contract rule, merged by `(reporting function, span, K, target)`: the first
/// report of a key gives the message, the help, and the related chain, and every distinct
/// violation site behind the key counts (`Diagnostic::sites`), so a second write inside a
/// private helper that is reported at its caller is visible to the Ratchet baseline. The
/// message names the member the first report matched ([`matched_name`]) and lists the other
/// members of a glob target the key stands for.
///
/// `K` groups the targets whose reports of the same accesses are one report: the contract for
/// `MUT201`, `MUT203`, and `MUT204`, where an access matching several targets of one contract
/// is reported once, under the target configured first, naming the others; the target itself
/// for the rules that name one target per report. A site names what it reaches as every report
/// of its place finds it ([`ReportKey::JOINS_KEYS`]), and each name counts the sites of the
/// place, so the reports of contracts written apart key and count a site as one contract does.
pub(crate) struct MergedReports<'u, K = String> {
    reports: BTreeMap<(FuncKey, Span, K, String), MergedReport<'u>>,
    /// The sites of each group of accesses reported at the same places ([`AccessGroups`]), each
    /// with what its accesses reach, the members as the code names them ([`Diagnostic::reached`]).
    groups: Vec<BTreeMap<SiteId, BTreeSet<Reaching>>>,
}

/// What a [`MergedReports`] groups the targets of its reports by (its `K`): the contract, or the
/// target itself.
pub(crate) trait ReportKey: Ord + Clone + Default {
    /// Whether the reports of one function and span under every key are one place, whose sites
    /// name what they reach alike in all of them ([`MergedReports::names_at`]), or those of one
    /// key. The least key is [`Default::default`].
    const JOINS_KEYS: bool;
}

/// The contract (`MUT201`, `MUT203`, `MUT204`): a site is one write, read, or call, which reaches
/// the same members whichever contract finds it.
impl ReportKey for usize {
    const JOINS_KEYS: bool = true;
}

/// The target, of the rules naming one target per report: a site may hold the accesses of
/// several (`vars(obj).update(a=1, b=2)` writes `a` and `b` at one place), which only the target
/// tells apart.
impl ReportKey for String {
    const JOINS_KEYS: bool = false;
}

impl<K> Default for MergedReports<'_, K> {
    fn default() -> Self {
        Self {
            reports: BTreeMap::new(),
            groups: Vec::new(),
        }
    }
}

/// What one report of [`MergedReports`] names: the configured `target` text, the member it
/// matched as the message quotes it (`named`, [`matched_name`] in backticks), the target's
/// place in its contract's configuration (`rank`), which decides the target that names the
/// report of an access matching several, and the contract's place in the configuration's array
/// of its kind (`contract`, [`Diagnostic::contracts`]).
#[derive(Clone, Copy)]
pub(crate) struct Named<'a> {
    pub target: &'a str,
    pub named: &'a str,
    pub rank: usize,
    pub contract: usize,
}

/// A group of sites of [`MergedReports`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct SiteGroup(usize);

/// What a report stands for: one violation site, or every site of a group.
pub(crate) enum Sites {
    One(SiteId),
    Group(SiteGroup),
}

impl From<SiteId> for Sites {
    fn from(site: SiteId) -> Self {
        Self::One(site)
    }
}

/// The name a report gives the target an access matched: the configured text, or, for a glob
/// target, the member the access reaches (`pkg.types.DataType._flag` for `pkg.*._*`).
pub(crate) fn matched_name(text: &str, member: impl FnOnce() -> String) -> String {
    if names_members(text) {
        member()
    } else {
        text.to_owned()
    }
}

/// Whether a report of the target `text` names the members it matched ([`matched_name`]): it
/// is a glob (the key of an entry target, `Class.attr["key"]`, is no glob), or names the members
/// of every module and class outside the project ([`EXTERNAL`]).
pub(crate) fn names_members(text: &str) -> bool {
    let base = split_item(text).map_or(text, |(base, _)| base);
    text.starts_with(EXTERNAL) || has_glob_syntax(base.strip_suffix(ITEMS_ATTR).unwrap_or(base))
}

struct MergedReport<'u> {
    /// The file the report is in.
    path: &'u Path,
    message: String,
    /// The callers running the reported function from outside the allowed functions.
    entering: Entering,
    /// The target's place in its contract's configuration ([`Named::rank`]).
    rank: usize,
    /// The member the message names (quoted), and the other members behind the key.
    named: String,
    also: BTreeSet<String>,
    /// The contract's `message`, which the help starts with.
    note: Option<String>,
    chain: Vec<CallHop>,
    sites: BTreeSet<SiteId>,
    groups: BTreeSet<SiteGroup>,
    /// The contracts reporting the accesses ([`Named::contract`]).
    contracts: BTreeSet<usize>,
    /// The report's own sites (`sites`) by what each reaches: the access and the member as the
    /// code names it ([`Diagnostic::reached`]). The sites of its groups carry their own.
    reached: BTreeMap<Reaching, BTreeSet<SiteId>>,
}

impl<'u, K: ReportKey> MergedReports<'u, K> {
    /// A new, empty group of sites.
    pub(crate) fn group(&mut self) -> SiteGroup {
        self.groups.push(BTreeMap::new());
        SiteGroup(self.groups.len() - 1)
    }

    /// Add `site`, which reaches `reach`, to `group`: every report standing for the group stands
    /// for it too.
    pub(crate) fn add_to_group(&mut self, group: SiteGroup, site: SiteId, reach: Accessed<'_>) {
        let members = self.groups[group.0].entry(site).or_default();
        members.insert((reach.access.to_owned(), reach.member.to_owned()));
    }

    /// Add a report of `func` at `span` under `key` for `name` (the target and the member it
    /// matched), standing for `sites`: one site whose access reaches `reach`, or a group whose
    /// sites carry what each reaches. The contract's `message` is its help (`note`);
    /// `message` and `chain` are only built for the first report of the key and target, which
    /// also names the callers running `func` from outside the allowed functions (`entering`).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn add(
        &mut self,
        file: &'u Path,
        func: &FuncKey,
        span: Span,
        (key, name, reach): (K, Named<'_>, Accessed<'_>),
        sites: impl Into<Sites>,
        note: Option<&str>,
        message: impl FnOnce() -> String,
        chain: impl FnOnce() -> Vec<CallHop>,
        entering: &Entering,
    ) {
        let report = self
            .reports
            .entry((func.clone(), span, key, name.target.to_owned()))
            .or_insert_with(|| MergedReport {
                path: file,
                message: message(),
                entering: entering.clone(),
                rank: name.rank,
                named: name.named.to_owned(),
                also: BTreeSet::new(),
                note: note.map(str::to_owned),
                chain: chain(),
                sites: BTreeSet::new(),
                groups: BTreeSet::new(),
                contracts: BTreeSet::new(),
                reached: BTreeMap::new(),
            });
        if report.named != name.named {
            report.also.insert(name.named.to_owned());
        }
        report.contracts.insert(name.contract);
        match sites.into() {
            Sites::One(site) => {
                let reaching = (reach.access.to_owned(), reach.member.to_owned());
                report
                    .reached
                    .entry(reaching)
                    .or_default()
                    .insert(site.clone());
                report.sites.insert(site);
            }
            Sites::Group(group) => {
                report.groups.insert(group);
            }
        }
    }

    /// What the accesses of `place` (the reports of one place) reach ([`NamesAt`]): the members
    /// the reports of the place find each reaching, as the reports of one site merge where it is
    /// made.
    fn names_at<'r>(&'r self, place: &[&'r MergedReport<'_>]) -> NamesAt<'r> {
        let mut members_at: BTreeMap<(&SiteId, &str), BTreeSet<&str>> = BTreeMap::new();
        for r in place {
            for ((access, member), sites) in &r.reached {
                for site in sites {
                    (members_at.entry((site, access)))
                        .or_default()
                        .insert(member);
                }
            }
            for group in &r.groups {
                for (site, reaching) in &self.groups[group.0] {
                    for (access, member) in reaching {
                        (members_at.entry((site, access)))
                            .or_default()
                            .insert(member);
                    }
                }
            }
        }
        let mut names = NamesAt::default();
        for (site, members) in members_at {
            let name = members.into_iter().collect::<Vec<_>>().join("|");
            *names.sites.entry(name.clone()).or_default() += 1;
            names.of.insert(site, name);
        }
        names
    }

    /// What the reports `reports` of one place reach together: the names of the accesses of their
    /// sites (as [`Self::names_at`] finds them for the reports `at` of the place, kept in
    /// `names_at` while the place is reported), each with the number of the place's accesses it
    /// names, so the reports of one place that stand for some of the same accesses, or for
    /// accesses of one name, name and count them alike, and the fold of the reports of a place
    /// counts each access once (`gates::fold_reports`). `known` holds what reports of the same members, sites, and
    /// groups reached at a place standing for the same (`place`, the calls of one function each
    /// stand for its groups), so a group's sites are walked once.
    fn reached<'r>(
        &'r self,
        (place, at, names_at): (usize, &[&'r MergedReport<'_>], &mut Option<NamesAt<'r>>),
        reports: &[&'r MergedReport<'_>],
        known: &mut FxHashMap<(usize, ReachedOf<'r>), Vec<Reached>>,
    ) -> Vec<Reached> {
        let of = (place, reached_of(reports));
        if let Some(reached) = known.get(&of) {
            return reached.clone();
        }
        let names_at = names_at.get_or_insert_with(|| self.names_at(at));
        let (own, groups) = &of.1;
        let grouped = groups.iter().flat_map(|g| &self.groups[g.0]);
        let named: BTreeSet<&String> = (own.iter())
            .flat_map(|((access, _), sites)| sites.iter().map(move |&site| (site, access)))
            .chain(grouped.flat_map(|(site, reaching)| {
                reaching.iter().map(move |(access, _)| (site, access))
            }))
            .map(|(site, access)| &names_at.of[&(site, access.as_str())])
            .collect();
        let reached: Vec<Reached> = (named.into_iter())
            .map(|name| Reached {
                name: name.clone(),
                sites: names_at.sites[name],
            })
            .collect();
        known.insert(of, reached.clone());
        reached
    }

    /// Emit the reports under `code`. The help of each names the functions doing what it shows
    /// from places its contract allows (`who` of the member it names), which `collect` finds
    /// with [`AllowedExamples::add`], under the key and name such a report would have.
    pub(crate) fn emit<'c>(
        self,
        cx: &CheckContext<'c>,
        (code, who): (&'static str, &str),
        out: &mut Vec<Diagnostic>,
        collect: impl FnOnce(&mut AllowedExamples<'c, K>),
    ) {
        // Groups of equal sites are one group: the groups of two targets of one access hold the
        // same sites.
        let mut first_of: FxHashMap<Vec<&SiteId>, usize> = FxHashMap::default();
        let canonical: Vec<usize> = (0..self.groups.len())
            .map(|g| *first_of.entry(self.groups[g].keys().collect()).or_insert(g))
            .collect();
        // Reports standing for the same sites and groups (the call sites of a function, each
        // running the accesses of the same groups) count their union once.
        type Union<'r> = (&'r BTreeSet<SiteId>, BTreeSet<usize>);
        let mut unions: FxHashMap<Union<'_>, usize> = FxHashMap::default();
        // The reports of one place and `K` standing for the same accesses, by the first of them
        // in key order: they are emitted as the report of the target configured first.
        let mut merged: Vec<(usize, Vec<usize>)> = Vec::new();
        // The keys of one place and `K` come one after another.
        let mut place = None;
        let mut accesses: FxHashMap<Union<'_>, usize> = FxHashMap::default();
        let reports: Vec<_> = self.reports.iter().collect();
        for (i, ((func, span, key, _), r)) in reports.iter().enumerate() {
            if place != Some((func, *span, key)) {
                place = Some((func, *span, key));
                accesses.clear();
            }
            let groups: BTreeSet<usize> = r.groups.iter().map(|g| canonical[g.0]).collect();
            let union = (&r.sites, groups);
            let distinct = *unions.entry(union.clone()).or_insert_with(|| {
                let mut groups = union.1.iter();
                match (groups.next(), groups.next()) {
                    (None, _) => r.sites.len(),
                    (Some(&g), None) if r.sites.is_empty() => self.groups[g].len(),
                    _ => {
                        let grouped = union.1.iter().flat_map(|&g| self.groups[g].keys());
                        let all: BTreeSet<&SiteId> = r.sites.iter().chain(grouped).collect();
                        all.len()
                    }
                }
            });
            match accesses.entry(union) {
                std::collections::hash_map::Entry::Occupied(e) => merged[*e.get()].1.push(i),
                std::collections::hash_map::Entry::Vacant(e) => {
                    e.insert(merged.len());
                    merged.push((distinct, vec![i]));
                }
            }
        }
        // The target configured first names the report; the others' names, with their members,
        // follow its own members.
        let merged: Vec<(usize, Vec<usize>, usize)> = merged
            .into_iter()
            .map(|(distinct, members)| {
                let lead = *members
                    .iter()
                    .min_by_key(|&&i| reports[i].1.rank)
                    .unwrap_or(&members[0]);
                (distinct, members, lead)
            })
            .collect();
        let mut known = FxHashMap::default();
        // Places whose reports stand for the same members, sites, and groups are one place of
        // `known`. The reports of a place (of one function and span, and of one `K` unless
        // `K::JOINS_KEYS`) come one after another: the names of its sites are found once, when a
        // report of it first needs them.
        let mut places: FxHashMap<ReachedOf<'_>, usize> = FxHashMap::default();
        let (mut place_at, mut place, mut at, mut names_at) = (None, 0, Vec::new(), None);
        let mut examples = AllowedExamples::wanting(merged.iter().map(|&(_, _, lead)| {
            let ((_, _, key, target), r) = reports[lead];
            (key, target.as_str(), r.named.as_str())
        }));
        if !examples.is_empty() {
            collect(&mut examples);
        }
        for (distinct, members, lead) in merged {
            let sites = u32::try_from(distinct).unwrap_or(u32::MAX);
            let ((func, span, key, target), r) = reports[lead];
            let mut also: Vec<(usize, &str)> =
                r.also.iter().map(|m| (r.rank, m.as_str())).collect();
            for &i in members.iter().filter(|&&i| i != lead) {
                let other = reports[i].1;
                also.push((other.rank, other.named.as_str()));
                also.extend(other.also.iter().map(|m| (other.rank, m.as_str())));
            }
            also.sort_unstable();
            let mut seen: FxHashSet<&str> = FxHashSet::from_iter([r.named.as_str()]);
            let also: Vec<&str> = also
                .into_iter()
                .map(|(_, m)| m)
                .filter(|m| seen.insert(m))
                .collect();
            let mut message = Text::from(r.message.as_str());
            if !also.is_empty() {
                message.push_str(&format!(" (also {})", also.join(", ")));
            }
            message.append(r.entering.text());
            let chain: Vec<CallHop> = r.chain.iter().chain(r.entering.hops()).cloned().collect();
            let contracts: BTreeSet<usize> = members
                .iter()
                .flat_map(|&i| &reports[i].1.contracts)
                .copied()
                .collect();
            let of_key = (!K::JOINS_KEYS).then_some(key);
            if place_at != Some((func, *span, of_key)) {
                place_at = Some((func, *span, of_key));
                let from = of_key.cloned().unwrap_or_default();
                at = (self.reports)
                    .range((func.clone(), *span, from, String::new())..)
                    .take_while(|((f, s, k, _), _)| {
                        f == func && s == span && of_key.is_none_or(|key| k == key)
                    })
                    .map(|(_, r)| r)
                    .collect();
                let next = places.len();
                place = *places.entry(reached_of(&at)).or_insert(next);
                names_at = None;
            }
            let merged: Vec<&MergedReport<'_>> = members.iter().map(|&i| reports[i].1).collect();
            let reached = self.reached((place, &at, &mut names_at), &merged, &mut known);
            let found = examples.found_for(key, target, &r.named);
            let (help, allowed) = contract_help(r.note.as_deref(), (who, &r.named), &found);
            if let Some(d) = cx.emit_in(
                out,
                code,
                r.path,
                *span,
                &func.qualname,
                target.clone(),
                message,
                help,
                &chain,
            ) {
                d.sites = sites;
                d.contracts = contract_places(contracts);
                d.allowed_examples = allowed;
                d.reached = reached;
            }
        }
    }
}

/// [`Diagnostic::contracts`] of the contracts at `places` in their kind's configuration.
pub(crate) fn contract_places(places: impl IntoIterator<Item = usize>) -> Vec<u32> {
    places
        .into_iter()
        .map(|p| u32::try_from(p).unwrap_or(u32::MAX))
        .collect()
}

/// The functions some code hands on as values ([`CheckContext::escaping_functions`]), for a
/// contract reporting what it cannot tie (`strict`), computed at most once per check
/// (`known`).
pub(crate) fn escaping_for(
    cx: &CheckContext<'_>,
    strict: bool,
    known: &std::cell::OnceCell<Arc<FxHashSet<FuncKey>>>,
) -> Option<Arc<FxHashSet<FuncKey>>> {
    strict.then(|| std::sync::Arc::clone(known.get_or_init(|| cx.escaping_functions().into())))
}

/// What a contract does with the accesses heki cannot tie to a class (`unresolved`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum UnresolvedMode {
    /// `"ignore"`: none is reported.
    Ignore,
    /// `"report"`: each is reported.
    Report,
    /// `"unique"`, of an ownership contract: each is reported, but an access on an object of
    /// unknown class of a name a project class outside the targets' families has too
    /// ([`MemberNames`]), or of a target no project class has (a symbol outside the project, a
    /// name of a module), only where a path of callers binds the object to an instance of a
    /// target's class.
    Unique,
}

impl UnresolvedMode {
    /// The mode an ownership contract's `unresolved` value names, the first of
    /// [`UNRESOLVED_OWNERS`] when it leaves the key out ([`modes::value`]).
    pub(crate) fn named(value: Option<&str>) -> Self {
        match modes::value(value, UNRESOLVED_OWNERS) {
            "report" => Self::Report,
            "unique" => Self::Unique,
            _ => Self::Ignore,
        }
    }

    /// Whether the contract reports the accesses heki cannot tie to a class, its strict mode.
    pub(crate) fn is_strict(self) -> bool {
        self != Self::Ignore
    }
}

/// Whether a boundary reports what it cannot judge (`unresolved`, [`UNRESOLVED`]).
pub(crate) fn reports_unresolved(value: Option<&str>) -> bool {
    modes::value(value, UNRESOLVED) == "report"
}

/// Whether a contract allows the writes that construct the object they write (`fresh-objects`).
pub(crate) fn allows_fresh(value: Option<&str>) -> bool {
    modes::value(value, FRESH_OBJECTS) == "allow"
}

/// What a call contract counts as a call of a target besides calling it (`references`), each
/// value counting more than the one before.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum References {
    /// Nothing.
    Ignored,
    /// A reference handing it on.
    Calls,
    /// A reference handing it on, or a class statement naming it among its bases.
    CallsAndBases,
    /// Any use of its value: a reference handing it on, a class statement naming it among its
    /// bases, or a read using it for anything else.
    All,
}

impl References {
    /// What the `references` value `value` counts (a value outside [`REFERENCES`] counts
    /// nothing; the reader refuses one).
    pub(crate) fn named(value: &str) -> Self {
        match value {
            "calls" => Self::Calls,
            "calls-and-bases" => Self::CallsAndBases,
            "all" => Self::All,
            _ => Self::Ignored,
        }
    }

    /// Whether the reference site `site` counts as a call, or is one
    /// ([`CallSite::is_declared_call`]).
    pub(crate) fn counts(self, site: &CallSite) -> bool {
        match self {
            _ if site.is_declared_call() => true,
            Self::Ignored => false,
            Self::Calls => !site.is_base && !site.is_read,
            Self::CallsAndBases => !site.is_read,
            Self::All => true,
        }
    }
}

/// What a call contract counts as a call besides the calls themselves (`references`).
pub(crate) fn counts_references(value: Option<&str>) -> References {
    References::named(modes::value(value, REFERENCES))
}

/// Which function an owner contract judges an access in (`attribution`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Attribution {
    /// A private helper hands its accesses to its callers, and a function that only runs inside
    /// allowed functions is allowed.
    #[default]
    CallGraph,
    /// The function whose code holds the access ([`Allowance::judged`]); a helper a class's own
    /// initialization passes `self` to is still part of that initialization.
    Lexical,
}

/// What the sites of one write share: each class's site of a write through a protocol has them
/// ([`TypedFieldWriteSite::through_protocol`]).
type WriteOf<'s> = (&'s str, WriteKind, Span, &'s [Arc<CallHop>], u64);

fn write_of(site: &TypedFieldWriteSite) -> WriteOf<'_> {
    (
        &site.attr,
        site.kind,
        site.place.span,
        &site.via_chain,
        site.obj_params,
    )
}

/// The protocol each write through a protocol-typed value among `sites` (one function's) goes
/// through: the class of the write's site that is a protocol declaring the attribute, whose write
/// the sites of the implementations' attributes share.
fn protocols_written_through<'s>(
    cx: &CheckContext<'_>,
    sites: &'s BTreeSet<TypedFieldWriteSite>,
) -> FxHashMap<WriteOf<'s>, &'s str> {
    sites
        .iter()
        .filter(|s| s.through_protocol && cx.decls.protocol_declares(&s.class_qualname, &s.attr))
        .map(|s| (write_of(s), s.class_qualname.as_str()))
        .collect()
}

/// The project classes each `allowed-protocols` pattern of a contract names, with their
/// subclasses (a class that is no protocol allows nothing, [`Allowance::allows_protocol`]).
pub(crate) fn named_protocols(
    cx: &CheckContext<'_>,
    all: &ContractClasses,
    entries: &[ClassEntry],
    context: &'static str,
) -> Result<Vec<FxHashSet<String>>, RuleConfigError> {
    selected_by_entry(cx, all, (entries, context), Subclasses::Covered)
}

/// Whether the targets of a `call-owners` contract may call each other
/// (`targets-call-each-other = "allow"`, the default): or each is judged like the one target of
/// its own contract (`"report"`).
pub(crate) fn targets_call_each_other(value: Option<&str>) -> bool {
    modes::value(value, TARGETS_CALL_EACH_OTHER) == "allow"
}

/// Whether an owner contract allows the accesses through the receiver of the method judging
/// them (`own-receiver = "allow"`).
pub(crate) fn allows_own_receiver(value: Option<&str>) -> bool {
    modes::value(value, OWN_RECEIVER) == "allow"
}

/// The `attribution` of an owner contract.
pub(crate) fn attribution(value: Option<&str>) -> Attribution {
    if modes::value(value, ATTRIBUTION) == "lexical" {
        Attribution::Lexical
    } else {
        Attribution::CallGraph
    }
}

#[derive(PartialEq)]
pub(crate) struct OwnerRule {
    /// How a report names the contract ([`heki_env::contract_label`]).
    label: String,
    targets: Vec<ContractTarget>,
    /// The targets as names outside the project, by the same index ([`named_part`]).
    external: FunctionMatchers,
    allowance: Allowance,
    note: Option<String>,
    /// `fresh-objects = "allow"`: writes constructing the object they write are allowed.
    allow_fresh: bool,
    /// `unresolved`: whether writes heki cannot tie to a class are reported (`MUT205`).
    unresolved: UnresolvedMode,
}

impl OwnerRule {
    /// The targets `site` writes, each with its index, as the ownership attribution charges the
    /// write in the code of `function` ([`write_hits`]), and the site charged, which the report
    /// names. A copy of a callee's item write with the key a call passes is the callee's write
    /// of the attribute.
    fn written<'s, 'w, 'h>(
        &'s self,
        cx: &CheckContext<'h>,
        function: &FuncKey,
        site: &'w TypedFieldWriteSite,
    ) -> (Cow<'w, TypedFieldWriteSite>, Vec<Hit<'s, 'h>>) {
        let Some(site) = attributed(cx.decls, function, site) else {
            return (Cow::Borrowed(site), Vec::new());
        };
        let written = target_hits(cx, function, &self.targets, &site);
        (site, written)
    }
}

/// The name a report of the write `site` of the target `t` gives the target ([`matched_name`]):
/// the configured text, or the member written (the other attribute holding the object it
/// changes, `through`, [`Hit`]), with the key of an entry target.
fn written_member(
    t: &ContractTarget,
    site: &TypedFieldWriteSite,
    through: Option<(&str, &str)>,
) -> String {
    let (class, attr) = hit_member(t, site, through);
    matched_name(&t.text, || member_text(class, attr, t.key.as_deref()))
}

/// How a report names the member `attr` of `class` a write changes, with the key of an entry:
/// `Class.attr`, `Class.attr["key"]`, `Class[*]` for the items, `Class["key"]` for one of them.
pub(crate) fn member_text(class: &str, attr: &str, key: Option<&str>) -> String {
    let entry = key.map(|k| format!("[\"{k}\"]"));
    match entry {
        Some(entry) if attr == ITEMS_ATTR => format!("{class}{entry}"),
        None if attr == ITEMS_ATTR => format!("{class}{ITEMS_ATTR}"),
        entry => format!("{class}.{attr}{}", entry.unwrap_or_default()),
    }
}

/// The `MUT201` reports of the writes by name `key` makes (of names outside the project and of
/// module namespace names, [`access_hits`]): judged where they are made, and for a private
/// helper at the calls of its outermost non-private callers ([`delegated_reports`]), as a read
/// by name is.
fn named_writes<'c>(
    cx: &CheckContext<'c>,
    (sites, delegations): (&SitesByCaller<'_>, &Delegations),
    (rules, inside): (&[OwnerRule], &mut [Vec<InsideAllowed<'c>>]),
    key: &'c FuncKey,
    reports: &mut MergedReports<'c, usize>,
    held_locks: &std::cell::OnceCell<HeldLocks<'c>>,
) {
    let mut groups = AccessGroups::new();
    for (_, a) in cx.external_accesses(key).filter(|(_, a)| a.kind.writes()) {
        for (contract, (rule, inside)) in rules.iter().zip(inside.iter_mut()).enumerate() {
            for k in access_hits(&rule.targets, &rule.external, a, true) {
                let (t, inside) = (&rule.targets[k], &mut inside[k]);
                let named = matched_name(&t.text, || a.shown());
                let member = a.shown();
                let owner = cx.index.owner_at(key, a.span);
                let walk = || {
                    let family = (&rule.allowance, &t.classes);
                    delegated_reports(cx, (sites, delegations), family, (owner, 0, 0), inside)
                };
                let lock = rule.allowance.guarded_by();
                let add = |reports: &mut MergedReports<'c, usize>, r: &DelegatedReport, sites| {
                    // A contract naming a lock allows a write holding it.
                    if lock.is_some_and(|lock| {
                        let locks = held_locks.get_or_init(|| HeldLocks::new(cx));
                        locks.holds_named(cx, lock, (key, a.span), (&r.func, &r.chain))
                    }) {
                        return;
                    }
                    let quoted = format!("`{named}`");
                    let name = Named {
                        target: &t.text,
                        named: &quoted,
                        rank: k,
                        contract,
                    };
                    let message = || {
                        let via = if r.chain.is_empty() {
                            String::new()
                        } else {
                            format!(" via `{}`", key.fqn())
                        };
                        let place = match lock {
                            Some(lock) => {
                                format!("holding no `{}`, the lock of {}", lock.text, rule.label)
                            }
                            None => (rule.allowance).where_text(
                                "write owners",
                                "forbidden writers",
                                &rule.label,
                            ),
                        };
                        let how = a.kind.describe();
                        format!("`{}` writes {quoted} ({how}){via} {place}", r.func.qualname)
                    };
                    let span = r.span(a.span);
                    let chain = || r.chain.clone();
                    let hold = lock.map(|l| format!("hold `{}`", l.text));
                    let note = rule.note.as_deref().or(hold.as_deref());
                    let n = (contract, name, Accessed::alone(&member));
                    reports.add(
                        r.file(cx.index, key),
                        &r.func,
                        span,
                        n,
                        sites,
                        note,
                        message,
                        chain,
                        &r.entering,
                    );
                };
                let group = (owner, contract, k, named.clone());
                let site = ((key.fqn(), a.span), Accessed::alone(&member));
                groups.report(reports, group, site, walk, add);
            }
        }
    }
}

/// The part of a target that names a symbol outside the project: the name holding the entries
/// of an entry or items target (`sys.modules` of `sys.modules["pkg.*"]`), else the target.
pub(crate) fn named_part(target: &str) -> &str {
    (target.strip_suffix(ITEMS_ATTR))
        .or_else(|| split_item(target).map(|(base, _)| base))
        .unwrap_or(target)
}

/// The `write-owners` contracts parsed (`MUT201`, `MUT205`), or the first configuration error.
pub(crate) type OwnerRules = Result<Arc<[OwnerRule]>, RuleConfigError>;

/// The `write-owners` contracts, parsed once per state of the index and the declarations
/// ([`crate::ProjectShared`]): their targets name project classes and their subclasses.
fn owner_rules(cx: &CheckContext<'_>) -> OwnerRules {
    (cx.shared_tables().owner_rules)
        .get_or_init(|| parse_owner_rules(cx).map(Into::into))
        .clone()
}

/// Whether a `write-owners` contract naming a lock (`guarded-by`) covers a write of the shared
/// state `state` doing `written`: `EFF117` leaves the write to the contract's `MUT201`, which
/// needs no thread entry. A target matches as `MUT201` matches the write
/// ([`ContractTarget::matches_write`]): by the write's own key, so a target of one entry leaves
/// the writes of other entries and of the whole container to `EFF117`. None does while `MUT201`
/// does not run or its contracts do not parse (`MUT201` reports that).
pub(crate) fn guarded_by_contract<'c>(
    cx: &CheckContext<'c>,
) -> impl Fn(&StateKey, &heki_effect::guarded::Written) -> bool + 'c {
    let rules = (guards_writes(cx.config, cx.selection))
        .then(|| owner_rules(cx).ok())
        .flatten();
    let decls = cx.decls;
    move |state: &StateKey, written: &heki_effect::guarded::Written| {
        let Some(rules) = rules.as_ref() else {
            return false;
        };
        let guarded = rules.iter().filter(|r| r.allowance.guarded_by().is_some());
        let mut targets = guarded.flat_map(|r| &r.targets);
        let key = match &written.item {
            Some(heki_kb::LiteralValue::Str(k)) => Some(k.as_str()),
            _ => None,
        };
        match state {
            StateKey::Attr { class, attr } => targets.any(|t| t.matches_entry(class, attr, key)),
            StateKey::Global(fqn) => {
                let (holder, name) = fqn.rsplit_once('.').unwrap_or(("", fqn));
                if decls.is_project_class(holder) {
                    targets.any(|t| t.matches_entry(holder, name, key))
                } else {
                    targets.any(|t| t.names_module_name(&format!("{holder}:{name}")))
                }
            }
            // A piece of the process a module attribute holds is that attribute to a contract
            // (`sys.stdout`): a name outside the project, which a target names by its full name
            // as `MUT201` matches its write ([`access_hits`]).
            StateKey::Process(state) => state.attribute().is_some_and(|fqn| {
                (rules.iter().filter(|r| r.allowance.guarded_by().is_some()))
                    .any(|r| !r.external.naming_external(&fqn).is_empty())
            }),
        }
    }
}

/// Whether the check runs `code`, a rule taking the parsed `write-owners` contracts.
fn judges_write_owners(cx: &CheckContext<'_>, code: &str) -> bool {
    cx.selection.is_enabled(code) && !cx.config.write_owners.is_empty()
}

/// Parse the `write-owners` contracts before the rules run when `MUT201` or `MUT205` will take
/// them ([`crate::ProjectShared`]): no check then reads what parsing them reads.
pub(crate) fn prepare_owner_rules(cx: &CheckContext<'_>) {
    if judges_write_owners(cx, "MUT201") || judges_write_owners(cx, "MUT205") {
        let _ = owner_rules(cx);
    }
}

fn parse_owner_rules(cx: &CheckContext<'_>) -> Result<Vec<OwnerRule>, RuleConfigError> {
    debug_assert!(
        cx.index.propagates_typed_writes(),
        "`typed_writes` decides for MUT201"
    );
    let all_classes = project_classes(cx);
    let mut rules = Vec::new();
    let escaping = std::cell::OnceCell::new();
    for (index, rule) in cx.config.write_owners.iter().enumerate() {
        let unresolved = UnresolvedMode::named(rule.unresolved.as_deref());
        let targets = parse_targets(
            cx,
            &all_classes,
            &rule.targets,
            "write-owners",
            "write-owners.targets",
        )?;
        let external = (expanded_names(&rule.targets, &targets, external_name).into_iter())
            .map(|name| FunctionMatcher::outside_names(cx.kb, name, "write-owners.targets"))
            .collect::<Result<_, _>>()?;
        let keys = AllowanceKeys {
            allowed: (&rule.allowed_writers, "write-owners.allowed-writers"),
            forbidden: (&rule.forbidden_writers, "write-owners.forbidden-writers"),
        };
        let overrides = Overrides::Project(cx);
        let allowance = Allowance::new(&keys, overrides)?
            .with_attribution(attribution(rule.attribution.as_deref()))
            .with_own_receiver(allows_own_receiver(rule.own_receiver.as_deref()))
            .with_guarded_by(
                (rule.guarded_by.as_deref())
                    .map(|lock| {
                        LockSpec::new(lock, (&all_classes, cx.decls), ("write-owners", &rule.name))
                    })
                    .transpose()?,
            )
            .with_protocols(named_protocols(
                cx,
                &all_classes,
                &rule.allowed_protocols,
                "write-owners.allowed-protocols",
            )?)
            .with_escaping(escaping_for(cx, unresolved.is_strict(), &escaping))
            .with_marks(AllowanceUses::owner(
                cx.allowance_uses,
                "write-owners",
                index,
            ));
        rules.push(OwnerRule {
            label: heki_env::contract_label(&rule.name),
            targets,
            external: FunctionMatchers::new(external, "write-owners.targets")?,
            allowance,
            note: rule.message.clone(),
            allow_fresh: allows_fresh(rule.fresh_objects.as_deref()),
            unresolved,
        });
    }
    Ok(rules)
}

/// `MUT205`: the writes of a `write-owners` contract with `unresolved = "report"` that heki
/// cannot tie to a class ([`unresolved::mut205`]).
pub(crate) fn mut205(
    cx: &CheckContext<'_>,
    out: &mut Vec<Diagnostic>,
) -> Result<(), RuleConfigError> {
    if !judges_write_owners(cx, "MUT205") {
        return Ok(());
    }
    let rules = owner_rules(cx)?;
    unresolved::mut205(cx, &rules, out);
    Ok(())
}

/// The functions doing what a `MUT201` report can show, from places their contracts allow, kept
/// for one state of the index with what finding them read of the declarations
/// ([`crate::ProjectShared`]).
pub(crate) type KeptWriteExamples = (ExampleTable<usize>, Arc<DeclKeys>);

/// Every function doing what a `MUT201` report of the contracts `rules` can show from a place its
/// contract allows: the external writes and the own typed field writes of the places.
fn write_examples<'a>(
    cx: &CheckContext<'a>,
    rules: &[OwnerRule],
    examples: &mut AllowedExamples<'a, usize>,
) {
    let allowances = rules.iter().map(|r| &r.allowance).enumerate();
    for (key, path, s, placed) in placed_functions(cx, allowances, |r| examples.wants(r)) {
        for (_, a) in cx.external_accesses(key) {
            for &r in &placed {
                let rule = &rules[r];
                for ti in access_hits(&rule.targets, &rule.external, a, true) {
                    let t = &rule.targets[ti];
                    let named = format!("`{}`", matched_name(&t.text, || a.shown()));
                    let name = Named {
                        target: &t.text,
                        named: &named,
                        rank: ti,
                        contract: r,
                    };
                    examples.add((&r, name), key, path);
                }
            }
        }
        for site in s
            .typed_field_write_sites
            .iter()
            .filter(|w| w.via_chain.is_empty())
        {
            for &r in &placed {
                let rule = &rules[r];
                if rule.allow_fresh && site.construction == Construction::Yes {
                    continue;
                }
                let (charged, hits) = write_hits(cx, key, &rule.targets, site);
                for (ti, t, through) in hits {
                    let named = format!("`{}`", written_member(t, &charged, through));
                    let name = Named {
                        target: &t.text,
                        named: &named,
                        rank: ti,
                        contract: r,
                    };
                    examples.add((&r, name), key, path);
                }
            }
        }
    }
}

/// The function making the write `site` of `key`'s summary: `key`, or the callee of the last
/// hop of its chain (`None` for a callee that is no project function).
fn writer_of<'k>(
    keys_by_fqn: &'k FxHashMap<String, FuncKey>,
    key: &'k FuncKey,
    site: &TypedFieldWriteSite,
) -> Option<&'k FuncKey> {
    match site.via_chain.last() {
        None => Some(key),
        Some(hop) => keys_by_fqn.get(&hop.callee),
    }
}

/// The project functions by fqn, as the hops of a chain name them.
pub(crate) fn function_keys(index: &ProjectIndex) -> FxHashMap<String, FuncKey> {
    let mut keys = FxHashMap::default();
    for file in index.files.values() {
        for k in file.local_functions.keys() {
            keys.insert(k.fqn(), k.clone());
        }
    }
    keys
}

/// The function whose code makes the write `site` of `key`'s summary, and where: the call
/// handing a callee's write up, or the write itself. A class statement the module body runs is
/// the class's ([`ProjectIndex::owner_at`]).
pub(crate) fn write_holder<'k>(
    index: &'k ProjectIndex,
    key: &'k FuncKey,
    site: &TypedFieldWriteSite,
) -> (&'k FuncKey, Span) {
    let span = site.via_chain.first().map_or(site.place.span, |h| h.span);
    (index.owner_at(key, span), span)
}

/// Whether `func` keeps the accesses its code makes (and those its private callees hand it): it
/// is no private helper handing them to the callers running its body ([`Delegations`]).
pub(crate) fn keeps_accesses(
    index: &ProjectIndex,
    sites: &SitesByCaller<'_>,
    func: &FuncKey,
    delegations: &Delegations,
) -> bool {
    !delegations.delegates(index, sites, func, Handover::Every)
}

/// The functions below the one holding the write `site` ([`write_holder`]) on its chain, outermost
/// first: the private helpers (and generators) handing it up, `keys_by_fqn` naming them
/// ([`function_keys`]). The contracts allow the write when any function on the chain is an
/// allowed writer.
pub(crate) fn below_on_chain<'k>(
    keys_by_fqn: &'k FxHashMap<String, FuncKey>,
    site: &'k TypedFieldWriteSite,
) -> impl Iterator<Item = &'k FuncKey> {
    (site.via_chain.iter()).filter_map(|h| keys_by_fqn.get(&h.callee))
}

/// Whether the contracts judging an access by the call graph judge the write `site` in `owner`,
/// the function holding the code making it ([`write_holder`]), `keeps` telling the functions
/// keeping their accesses ([`keeps_accesses`]). A write site only reaches callers through
/// private helpers (and the functions iterating a generator they are handed, which run its
/// writes without holding them), so `owner` judges it unless it hands it to its own callers, or
/// a private helper on the way keeps its accesses (only its own recursion calls it) and judges
/// it itself. A helper handed a typed object that never sees its class hands the change to the
/// function calling it.
pub(crate) fn judges_write_in(
    keys_by_fqn: &FxHashMap<String, FuncKey>,
    (owner, site): (&FuncKey, &TypedFieldWriteSite),
    keeps: impl Fn(&FuncKey) -> bool,
) -> bool {
    let below: Vec<&FuncKey> = below_on_chain(keys_by_fqn, site).collect();
    let on_the_way = match below.split_last() {
        Some((_, before)) if site.kind.through_helper() => before,
        _ => &below[..],
    };
    keeps(owner)
        && !on_the_way
            .iter()
            .any(|k| is_private(&k.qualname) && keeps(k))
}

pub(crate) fn mut201(
    cx: &CheckContext<'_>,
    out: &mut Vec<Diagnostic>,
) -> Result<(), RuleConfigError> {
    if !judges_write_owners(cx, "MUT201") {
        return Ok(());
    }
    let rules = owner_rules(cx)?;

    let keys_by_fqn = (cx.shared_tables().function_keys).get_or_init(|| function_keys(cx.index));

    let mut paths: Vec<_> = cx.index.files.keys().collect();
    paths.sort();
    let mut reports = MergedReports::default();
    let mut sites = None;
    let mut inside: Vec<Vec<InsideAllowed<'_>>> = rules
        .iter()
        .map(|r| {
            (0..r.targets.len())
                .map(|_| InsideAllowed::default())
                .collect()
        })
        .collect();
    // The same answers for the changes of containers other objects hold too, where an
    // initializer of the target classes on its own object is no allowed context.
    let mut inside_shared = inside.clone();
    let no_family = FxHashSet::default();
    let names_protocols = rules.iter().any(|r| r.allowance.names_protocols());
    let held_locks = std::cell::OnceCell::new();
    let delegations = Delegations::default();
    for path in paths {
        let file = &cx.index.files[path];
        let mut funcs: Vec<_> = file.functions.iter().collect();
        funcs.sort_by(|a, b| a.0.cmp(b.0));
        for (key, s) in funcs {
            let protocols = if names_protocols {
                protocols_written_through(cx, &s.typed_field_write_sites)
            } else {
                FxHashMap::default()
            };
            for site in &s.typed_field_write_sites {
                let (owner, span) = write_holder(cx.index, key, site);
                for (r, rule) in rules.iter().enumerate() {
                    let lexical = rule.allowance.is_lexical();
                    // A write a callee hands up is that callee's own, except the change of a
                    // typed object handed to a helper that never sees its class.
                    let own = site.via_chain.is_empty()
                        || site.kind.through_helper() && site.via_chain.len() == 1;
                    if lexical && !own {
                        continue;
                    }
                    let (judged, obj_params) =
                        rule.allowance
                            .judged_access(cx.decls, owner, site.obj_params);
                    // The write as the attribution charges it: what the report names.
                    let (charged, written) = rule.written(cx, key, site);
                    for (ti, t, through) in written {
                        // A change of a container another object holds too is that object's
                        // write as well: what allows an object its own writes (constructing
                        // it, its own receiver, its initialization) does not allow it.
                        let shared = through.is_some();
                        // Constructing an object is no write of its owners' state.
                        if !shared && rule.allow_fresh && site.construction == Construction::Yes {
                            continue;
                        }
                        // Asked for a written target only: it marks the protocol's entries.
                        if site.through_protocol
                            && protocols.get(&write_of(site)).is_some_and(|p| {
                                rule.allowance.allows_protocol(cx.decls, p, &site.attr)
                            })
                        {
                            continue;
                        }
                        let family = &t.classes;
                        let mut chain: Vec<FuncKey> = vec![judged.clone().into_owned()];
                        chain.extend(below_on_chain(keys_by_fqn, site).cloned());
                        // Allowed writers anywhere on the chain; with
                        // `forbidden-writers`, a forbidden function must be on it.
                        if chain.iter().any(|k| rule.allowance.allows(k))
                            || !chain.iter().any(|k| rule.allowance.in_scope(k))
                        {
                            continue;
                        }
                        // No initializer name is private, so on a reported chain only the
                        // outermost function can be the initializer of the written object.
                        let sites = sites.get_or_insert_with(|| cx.sites_by_caller());
                        // A function handed on as a value keeps its accesses, as a function
                        // without callers does (`Allowance::escapes`).
                        let keeps = |k: &FuncKey| {
                            rule.allowance.escapes(k)
                                || keeps_accesses(cx.index, sites, k, &delegations)
                        };
                        if !lexical && !judges_write_in(keys_by_fqn, (owner, site), keeps)
                            || !shared
                                && rule.allowance.owns(
                                    cx,
                                    &judged,
                                    family,
                                    (obj_params, obj_params),
                                )
                            || rule.allowance.allows_holding(
                                cx,
                                || held_locks.get_or_init(|| HeldLocks::new(cx)),
                                (key, writer_of(keys_by_fqn, key, site)),
                                site,
                            )
                        {
                            continue;
                        }
                        // A helper handed the field that changes it only inside allowed
                        // writers.
                        let allowed_callees = std::cell::RefCell::new(Vec::new());
                        if site.kind.through_helper()
                            && !indirect_write_outside(cx, sites, site, |callee| {
                                let allowed = rule.allowance.admits(callee);
                                if allowed {
                                    allowed_callees.borrow_mut().push(callee.clone());
                                }
                                allowed
                            })
                        {
                            (allowed_callees.into_inner().iter())
                                .for_each(|k| rule.allowance.mark(k));
                            continue;
                        }
                        // A function that only runs inside the owner's operations (every caller
                        // path starts in an allowed context) writes inside them. The report of
                        // one running outside names the callers running it from there.
                        let (family, inside) = if shared {
                            (&no_family, &mut inside_shared[r][ti])
                        } else {
                            (family, &mut inside[r][ti])
                        };
                        let entering = rule.allowance.escapes(owner).then(Entering::default);
                        let entering = entering.or_else(|| {
                            judged_outside_allowed(
                                cx,
                                sites,
                                &rule.allowance,
                                family,
                                (owner, site.obj_params),
                                inside,
                            )
                        });
                        let Some(entering) = entering else {
                            continue;
                        };
                        let writer = site
                            .via_chain
                            .last()
                            .map_or_else(|| key.fqn(), |h| h.callee.clone());
                        let named = written_member(t, &charged, through);
                        let member = member_text(
                            &charged.class_qualname,
                            &charged.attr,
                            charged.key.as_deref(),
                        );
                        let quoted = format!("`{named}`");
                        let name = Named {
                            target: &t.text,
                            named: &quoted,
                            rank: ti,
                            contract: r,
                        };
                        // A contract naming a lock reports a write of a target holding none.
                        let lock = rule.allowance.guarded_by();
                        let hold = lock.map(|l| format!("hold `{}`", l.text));
                        reports.add(
                            path,
                            &judged,
                            span,
                            (
                                r,
                                name,
                                Accessed::of_class(&member, &charged.class_qualname),
                            ),
                            (writer, site.place.span),
                            rule.note.as_deref().or(hold.as_deref()),
                            || {
                                let via = site
                                    .via_chain
                                    .last()
                                    .map(|h| format!(" via `{}`", h.callee))
                                    .unwrap_or_default();
                                let place = if let Some(lock) = lock {
                                    format!(
                                        "holding no `{}`, the lock of {}",
                                        lock.text, rule.label
                                    )
                                } else {
                                    rule.allowance.where_text(
                                        "write owners",
                                        "forbidden writers",
                                        &rule.label,
                                    )
                                };
                                let shares = (through
                                    .map(|h| shared_text(cx.decls, t, h, &charged)))
                                .unwrap_or_default();
                                format!(
                                    "`{}` writes `{named}` ({}){via}{shares} {place}",
                                    judged.qualname,
                                    site.kind.describe(),
                                )
                            },
                            || heki_effect::owned_chain(&site.via_chain),
                            &entering,
                        );
                    }
                }
            }
            if cx.external_accesses(key).any(|(_, a)| a.kind.writes()) {
                let sites = &*sites.get_or_insert_with(|| cx.sites_by_caller());
                named_writes(
                    cx,
                    (sites, &delegations),
                    (&rules, &mut inside),
                    key,
                    &mut reports,
                    &held_locks,
                );
            }
        }
    }
    reports.emit(cx, ("MUT201", "allowed writers"), out, |examples| {
        let (found, reads) = (cx.shared_tables().write_examples).get_or_init(|| {
            ReadLog::isolated(cx.decls, || {
                AllowedExamples::every(|every| write_examples(cx, &rules, every))
            })
        });
        ReadLog::replay(cx.decls, std::sync::Arc::clone(reads));
        examples.take_from(found);
    });

    Ok(())
}

// ==================================================================================== MUT205

mod unresolved;

// ==================================================================================== MUT202

/// `readonly-returns` producers from the configuration.
#[derive(Debug)]
pub(crate) struct ReadOnlyProducers {
    /// Each producer pattern with its contract's place and `deep`.
    rules: Vec<(DottedPattern, u32, bool)>,
}

impl ReadOnlyProducers {
    pub fn new(config: &HekiConfig) -> Result<Self, RuleConfigError> {
        let mut rules = Vec::new();
        for (place, r) in config.readonly_returns.iter().enumerate() {
            let place = u32::try_from(place).unwrap_or(u32::MAX);
            for p in &r.producers {
                let pattern = DottedPattern::new(p, "readonly-returns.producers")?;
                rules.push((pattern, place, r.deep));
            }
        }
        Ok(Self { rules })
    }

    /// What the result of a project function (`fqn` and its `qualname`), an attribute of a
    /// class ([`ContractClass::member`]), or an external symbol (the symbol twice) shares under
    /// each contract whose producers name it, when one does.
    pub(crate) fn protecting(&self, fqn: &str, qualname: &str) -> Option<ContractSharing> {
        let naming = (self.rules.iter())
            .filter(|(p, ..)| p.matches_def(fqn, qualname))
            .map(|&(_, place, deep)| (place, deep));
        Some(ContractSharing::produced(naming)).filter(|c| !c.is_empty())
    }

    /// Whether a producer names the function, attribute, or symbol, as for [`Self::protecting`].
    pub(crate) fn names(&self, fqn: &str, qualname: &str) -> bool {
        (self.rules.iter()).any(|(p, ..)| p.matches_def(fqn, qualname))
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.rules.is_empty()
    }
}

/// What `MUT202` reads besides the function it checks: the declared producers, and the names of
/// the functions whose call yields a protected value as a property getter could (one returning
/// a protected value, an `@lru_cache` function, or a declared property). Reading a property is a
/// call of its getter; only these names are resolved. The names come from the summaries, so a
/// check reads no other module's declarations for them.
pub(crate) struct ReadOnlyReturns {
    producers: ReadOnlyProducers,
    getters: FxHashSet<String>,
}

impl ReadOnlyReturns {
    pub fn new(cx: &CheckContext<'_>) -> Result<Self, RuleConfigError> {
        let producers = ReadOnlyProducers::new(cx.config)?;
        let property = |k: &FuncKey, s: &EffectSummary| {
            cx.decls.module(&k.module).is_some_and(|m| {
                s.decorators.iter().any(|d| {
                    m.decorator_is(
                        d,
                        &["property", "cached_property"],
                        heki_ast::Branches::Every,
                    )
                })
            })
        };
        let getters = cx
            .index
            .files
            .values()
            .flat_map(|f| &f.functions)
            .filter(|(k, s)| {
                s.returns_protected.is_some()
                    || s.result_cache.is_some()
                    || s.returned_items.is_some()
                    || producers.names(&k.fqn(), &k.qualname) && property(k, s)
            })
            .map(|(k, _)| {
                k.qualname
                    .rsplit('.')
                    .next()
                    .unwrap_or(&k.qualname)
                    .to_owned()
            })
            .collect();
        Ok(Self { producers, getters })
    }
}

/// One read-only producer a value may come from.
#[derive(Debug, Clone, PartialEq, Eq)]
struct RoOrigin {
    producer: String,
    /// What the value shares of the producer's result: a shallow copy of a deep read-only value
    /// shares its elements / attributes, not its own top level.
    shared: Shared,
    /// How the function got the value from the producer: the call of a function that returns
    /// it (a wrapper), then the wrapper's calls down to the producer (empty: a direct call).
    via: Vec<CallHop>,
    /// What the value shares under each `readonly-returns` contract (empty for a cached
    /// function's result).
    contracts: ContractSharing,
}

impl RoOrigin {
    fn new(
        producer: String,
        shared: Shared,
        contracts: ContractSharing,
        via: Vec<CallHop>,
    ) -> Option<Self> {
        shared.any().then_some(Self {
            producer,
            shared,
            via,
            contracts,
        })
    }

    /// The origin of a value a project function returns, `r`, reached through `call`: a direct
    /// call when `r`'s chain is empty (the function is the producer).
    fn returned(call: &CallHop, r: &ReturnOrigin) -> Option<Self> {
        let mut via = Vec::new();
        if !r.chain.is_empty() {
            via.push(call.clone());
            via.extend(heki_effect::owned_chain(&r.chain));
        }
        Self::new(r.producer.clone(), r.shared, r.contracts.clone(), via)
    }

    /// The origin of a value that is this one on some paths and `other` on the others: what
    /// either shares, named after the one that shares the object itself.
    fn join(&self, other: &Self) -> Self {
        let named = if !self.shared.object && other.shared.object {
            other
        } else {
            self
        };
        Self {
            producer: named.producer.clone(),
            shared: self.shared.join(other.shared),
            via: named.via.clone(),
            contracts: self.contracts.join(&other.contracts),
        }
    }

    /// The origin of a value derived from this one by `step`.
    fn derive(&self, step: ReturnStep) -> Option<Self> {
        Self::new(
            self.producer.clone(),
            step.apply(self.shared),
            self.contracts.apply(step),
            self.via.clone(),
        )
    }
}

/// How a value from a wrapper got to the change: the wrapper called here, then the hops down to
/// the producer, then the hop to the mutating helper of `chain`, as the message names it and as
/// related places.
fn through(r: &RoOrigin, chain: &[CallHop]) -> (String, Vec<CallHop>) {
    let through = (r.via.first()).map(|h| format!(" through `{}`", h.callee));
    let mut related = r.via.clone();
    related.extend(chain.iter().cloned());
    (through.unwrap_or_default(), related)
}

/// Read-only origin of a value: the cached function (`MUT114`) and the declared producer
/// (`MUT202`) it may come from, each kept apart, so a value that is one's on some paths and the
/// other's on others is reported under both rules.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Ro {
    cached: Option<RoOrigin>,
    declared: Option<RoOrigin>,
}

impl Ro {
    fn of(cached: Option<RoOrigin>, declared: Option<RoOrigin>) -> Option<Self> {
        (cached.is_some() || declared.is_some()).then_some(Self { cached, declared })
    }

    /// The value a declared producer returns.
    fn produced(producer: String, contracts: ContractSharing, via: Vec<CallHop>) -> Option<Self> {
        let declared = RoOrigin::new(producer, contracts.shared(), contracts, via);
        Self::of(None, declared)
    }

    /// The origin of what a project function returns, `r`, reached through `call`.
    fn returned(call: &CallHop, r: &ProtectedReturn) -> Option<Self> {
        let origin =
            |o: &Option<ReturnOrigin>| o.as_ref().and_then(|o| RoOrigin::returned(call, o));
        Self::of(origin(&r.cached), origin(&r.declared))
    }

    fn origins(&self) -> impl Iterator<Item = &RoOrigin> {
        self.cached.iter().chain(&self.declared)
    }

    /// What the value shares under either origin.
    fn shared(&self) -> Shared {
        (self.origins()).fold(Shared::default(), |all, o| all.join(o.shared))
    }

    /// The origin of a value that is this one on some paths and `other` on the others: each
    /// rule's origin joined with the other's.
    fn join(&self, other: &Self) -> Self {
        let join = |a: &Option<RoOrigin>, b: &Option<RoOrigin>| match (a, b) {
            (Some(a), Some(b)) => Some(a.join(b)),
            (a, b) => a.clone().or_else(|| b.clone()),
        };
        Self {
            cached: join(&self.cached, &other.cached),
            declared: join(&self.declared, &other.declared),
        }
    }

    /// The origin of a value derived from this one by `step`.
    fn derive(&self, step: ReturnStep) -> Option<Self> {
        let derive = |o: &Option<RoOrigin>| o.as_ref().and_then(|o| o.derive(step));
        Self::of(derive(&self.cached), derive(&self.declared))
    }

    /// The origins under whose sharing a change is one (`breaks`).
    fn broken_by(&self, breaks: impl Fn(Shared) -> bool) -> Option<Self> {
        let broken = |o: &Option<RoOrigin>| o.clone().filter(|o| breaks(o.shared));
        Self::of(broken(&self.cached), broken(&self.declared))
    }
}

/// One call instruction with its resolved callee.
pub(crate) struct CallParts<'i> {
    /// `recv.method(...)`: the receiver and the method name.
    pub(crate) recv: Option<(VarId, &'i str)>,
    pub(crate) args: &'i [VarId],
    pub(crate) kwargs: &'i [(Option<String>, VarId)],
    pub(crate) callee: Callee,
    /// The call site recording the project call ([`site_call`]).
    pub(crate) site: Option<&'i CallSite>,
}

impl CallParts<'_> {
    /// How the instruction's value comes from the callee's result. A getter can read what is
    /// below a lookup's result or discard it entirely ([`CallSite::gives`]).
    fn result_step(&self) -> Option<ReturnStep> {
        let site = self
            .site
            .map(|s| (s.handed_callable.map(|h| h.binding), s.gives));
        match site {
            Some((Some(CallbackBinding::Getter { .. }), gives)) => gives,
            _ => Some(ReturnStep::ITSELF),
        }
    }

    /// `(callee, its summary, parameter position, argument)` for each argument the call binds
    /// to a project callee the index summarizes ([`bind_arguments`]).
    pub(crate) fn bound_arguments<'s, 'c>(
        &'s self,
        cx: &'s CheckContext<'c>,
    ) -> impl Iterator<Item = (&'s FuncKey, &'c EffectSummary, usize, VarId)> + 's {
        let binds_recv = self.site.is_some_and(|s| s.binds_recv);
        let callees = self.site.into_iter().flat_map(|s| s.project_callees());
        callees.flat_map(move |bc| {
            let key = &bc.callee;
            let summary = cx.index.summary(key);
            let decl = cx.decls.function_decl(key).cloned().unwrap_or_default();
            let bound = bind_arguments(
                &decl,
                binds_recv,
                self.recv.map(|(v, _)| v),
                self.args,
                self.kwargs,
            );
            summary.into_iter().flat_map(move |s| {
                bound
                    .clone()
                    .into_iter()
                    .map(move |(pos, v)| (key, s, pos, v))
            })
        })
    }
}

/// The project call the call instruction `inst` of a function makes as its call site records
/// it (among the function's `sites`; `def` gives each variable's defining instruction): the
/// callees the summaries resolved, with the values the `isinstance` tests around it narrow,
/// which a resolution with the function's inferred values would not see. `worker`: instead
/// the callable an offloading API runs on a worker thread (`asyncio.to_thread(grow, acc)` runs
/// `grow(acc)`). Calls per item (`ex.map(grow, accs)`) take none of the caller's arguments.
pub(crate) fn site_call<'i>(
    def: &dyn Fn(VarId) -> Option<&'i Inst>,
    sites: FnSites<'_, 'i>,
    inst: &'i Inst,
    worker: bool,
) -> Option<CallParts<'i>> {
    site_calls(def, sites, inst, worker).next()
}

/// Only a lookup supplying the result can give the call its origin.
/// The mutation check still sees each lookup that runs.
fn result_call<'i>(
    def: &dyn Fn(VarId) -> Option<&'i Inst>,
    sites: FnSites<'_, 'i>,
    inst: &'i Inst,
) -> Option<CallParts<'i>> {
    site_calls(def, sites, inst, false).find(|call| call.result_step().is_some())
}

/// A getter of several attributes can call several methods at the same instruction. A subscript
/// `obj[k]` is the call `obj.__getitem__(k)` its own site records ([`CallSite::gives`]). A site of
/// one of the targets of a call running one of several ([`CallSite::one_of`]) is not the call's:
/// the call is one heki resolves to no one function, as when it records no site.
fn site_calls<'s, 'i: 's>(
    def: &'s dyn Fn(VarId) -> Option<&'i Inst>,
    sites: FnSites<'s, 'i>,
    inst: &'i Inst,
    worker: bool,
) -> impl Iterator<Item = CallParts<'i>> + 's {
    let runner = if worker {
        heki_effect::Runner::Worker
    } else {
        heki_effect::Runner::Caller
    };
    sites
        .at(inst.span)
        .iter()
        .copied()
        .filter(move |s| {
            s.role == SiteRole::Call
                && s.runner == runner
                && (!worker || s.per_item.is_none())
                && s.one_of.is_none()
                && !s.project_callees().is_empty()
        })
        .filter_map(move |site| {
            let mut call = match &inst.kind {
                InstKind::SubscriptLoad {
                    obj,
                    index,
                    is_slice,
                    ..
                } if site.gives.is_some() => CallInst {
                    callee_var: None,
                    recv: Some((*obj, "__getitem__")),
                    // A slice's bounds are not the argument.
                    args: if *is_slice {
                        &[]
                    } else {
                        std::slice::from_ref(index)
                    },
                    kwargs: &[],
                },
                // The next item iterating by subscripts takes is what `iterable.__getitem__(i)`
                // gives.
                InstKind::IterNext { iter, .. }
                    if site.gives.is_some()
                        && let Some(InstKind::MakeIter { iterable, .. }) =
                            def(*iter).map(|i| &i.kind) =>
                {
                    CallInst {
                        callee_var: None,
                        recv: Some((*iterable, "__getitem__")),
                        args: &[],
                        kwargs: &[],
                    }
                }
                kind => CallInst::of(kind)?,
            };
            if wraps_call_at_own_span(def, inst, &call) {
                return None;
            }
            if worker || site.handed_callable.is_some() {
                let handed = site.handed_callable?;
                call.kwargs = &[];
                match handed.binding {
                    CallbackBinding::Direct => {
                        let k = usize::from(handed.position?);
                        let callable = *call.args.get(k)?;
                        call.recv = match def(callable).map(|i| &i.kind) {
                            Some(InstKind::AttrLoad { obj, attr, .. }) if site.binds_recv => {
                                Some((*obj, attr.as_str()))
                            }
                            _ => None,
                        };
                        call.args = &call.args[k + 1..];
                    }
                    CallbackBinding::Getter { on_argument } => {
                        // The getter supplies the key. Only the receiver is a variable
                        // of the caller, even when a member holds the getter.
                        call.recv = if on_argument {
                            let method = last_name(&site.project_callees()[0].callee.qualname);
                            let k = handed.position.map_or(0, |i| usize::from(i) + 1);
                            Some((*call.args.get(k)?, method))
                        } else {
                            None
                        };
                        call.args = &[];
                    }
                }
            }
            let callee = Callee::Project(
                site.project_callees()
                    .iter()
                    .map(|bc| bc.callee.clone())
                    .collect(),
                site.binds_recv,
            );
            Some(CallParts {
                recv: call.recv,
                args: call.args,
                kwargs: call.kwargs,
                callee,
                site: Some(site),
            })
        })
}

/// Whether the call instruction `inst` consumes the result of another call instruction with
/// the same span. Only an instruction the IR builder synthesizes around a source expression
/// shares its span (a comprehension's `acc.append(elt)` carries the span of `elt`); when that
/// expression is a call, the call site at the span is the expression's, not the synthesized
/// instruction's.
fn wraps_call_at_own_span<'i>(
    def: &dyn Fn(VarId) -> Option<&'i Inst>,
    inst: &Inst,
    call: &CallInst<'_>,
) -> bool {
    call.recv
        .map(|(recv, _)| recv)
        .into_iter()
        .chain(call.args.iter().copied())
        .chain(call.kwargs.iter().map(|(_, v)| *v))
        .any(|v| def(v).is_some_and(|d| d.span == inst.span && CallInst::of(&d.kind).is_some()))
}

const MUTABLE_BUILTINS: &[&str] = &[
    "builtins.list",
    "builtins.dict",
    "builtins.set",
    "builtins.bytearray",
];

/// Whether an in-place operator changes `value`: an instance of a builtin container of
/// [`MUTABLE_BUILTINS`], also of a project subclass of one (a return fact types a value by the
/// subclass its returns build), or one candidate for it ([`Val::tied`]). A subclass may override
/// the operator, which an exact claim reads apart ([`ProjectDecls::method_not_overridden`]).
fn changed_by_operator(decls: &ProjectDecls, value: Option<&Val>) -> bool {
    matches!(value.map(Val::tied), Some(Val::Inst(class, _))
        if MUTABLE_BUILTINS.iter().any(|b| decls.derives_from(class, b)))
}

pub(crate) fn mut202(
    cx: &CheckContext<'_>,
    unit: &crate::UnitRun<'_, '_>,
    returns: &ReadOnlyReturns,
    out: &mut Vec<Diagnostic>,
) {
    if !["MUT202", "MUT114", "MUT115"]
        .iter()
        .any(|code| cx.enabled(code, unit))
    {
        return;
    }
    let tcx = unit.type_ctx(cx);
    let sites = cx.sites_by_span(unit);
    let classes = below_copies::ClassAnswers::default();
    // The copies `__init__` stores on `self`, which the other methods read (`MUT115`).
    let mut init_copies = below_copies::InitCopies::default();
    if cx.enabled("MUT115", unit) {
        let none = below_copies::InitCopies::default();
        for f in (unit.input.ir.functions.iter()).filter(|f| f.name == "__init__") {
            Mut202Fn::new(cx, unit, &tcx, returns, &sites, &classes, &none, f)
                .init_copies(&mut init_copies);
        }
    }
    for f in &unit.input.ir.functions {
        if f.is_class_body {
            continue;
        }
        Mut202Fn::new(cx, unit, &tcx, returns, &sites, &classes, &init_copies, f).run(out);
    }
}

struct Mut202Fn<'a> {
    cx: &'a CheckContext<'a>,
    unit: &'a ModuleUnit<'a>,
    tcx: &'a TypeCtx<'a>,
    returns: &'a ReadOnlyReturns,
    /// `MUT115`'s class decisions asked so far in the module's check.
    classes: &'a below_copies::ClassAnswers,
    /// The shallow copies the module's `__init__` methods store on `self` (`MUT115`).
    init_copies: &'a below_copies::InitCopies,
    f: &'a IrFunction,
    /// The facts and tables of `f`: the defining instruction of each variable, looked up per
    /// call operand.
    ix: FnIndex<'a>,
    key: FuncKey,
    types: FxHashMap<VarId, Val>,
    /// What the checks give the values of `types` in the blocks they guard.
    narrowed: heki_effect::NarrowedVals,
    ro: FxHashMap<VarId, Ro>,
    /// The tuples each value may be, as project functions return them ([`Self::tuple_facts`]).
    tuples: Answer<FxHashMap<VarId, TupleOrigins<'a>>>,
    /// The function's call sites in the index, every role.
    sites: FnSites<'a, 'a>,
    /// The distinct facts of each project callee that the sites of one call run in the function
    /// ([`Self::facts_run_by_call`], built on the first need).
    facts_by_call: std::cell::OnceCell<FactsByCall<'a>>,
    /// The cached function whose result each variable is on every path ([`Self::must_results`],
    /// built on the first need).
    cached: std::cell::OnceCell<FxHashMap<VarId, MustResult<'a>>>,
    /// The function's tables of definitions and block order (built on the first need).
    shape: std::cell::OnceCell<FnShape<'a>>,
    /// The blocks one outcome of a condition leads to ([`Self::decided`], built on the first
    /// need).
    decided: std::cell::OnceCell<Outcomes>,
    /// The project functions the function calls, by their dotted names (built on the first
    /// explanation of a `MUT114` report, [`Self::cached_function`]).
    callees_by_fqn: std::cell::OnceCell<FxHashMap<String, &'a FuncKey>>,
}

/// The builtin classes whose instances keep their truth: no change of an instance turns it.
const FIXED_TRUTH_CLASSES: &[&str] = &[
    "builtins.bool",
    "builtins.bytes",
    "builtins.complex",
    "builtins.float",
    "builtins.int",
    "builtins.str",
    "builtins.tuple",
];

/// A block only one outcome of a test leads to: only the edge of that outcome enters it.
struct Decided {
    target: BlockId,
    /// The condition tested.
    cond: VarId,
    /// The outcome: the condition is truthy.
    truthy: bool,
}

/// The outcomes of [`Mut202Fn::decided`] laid on the dominator tree: the outcomes on the way to
/// a block are read up its dominators, and whether one is on the way is looked up, so a question
/// reads only the outcomes between the edge and the change instead of comparing every pair.
struct Outcomes {
    /// The outcomes, a condition and whether it is truthy, that only enter each block.
    of: FxHashMap<BlockId, Vec<(VarId, bool)>>,
    /// The conditions a loop defines once per round, with the block defining them and whether
    /// that block is a loop's header ([`Self::same_round`]).
    per_round: FxHashMap<VarId, (BlockId, bool)>,
    /// Per block, the nearest block dominating it (itself included) that an outcome enters.
    nearest: Vec<Option<BlockId>>,
    /// Per block, the outermost block on the way to it that an outcome enters whose other
    /// outcome is also on the way.
    contradicted: Vec<Option<BlockId>>,
    /// The blocks each outcome enters that no other block it enters dominates, by number.
    outermost: FxHashMap<(VarId, bool), Vec<(u32, BlockId)>>,
    /// Per edge into a phi's block, from the block before it, [`Self::up_to`] the phi's block:
    /// each change of the phi's value asks for the same edges (built on the first question).
    edges: std::cell::RefCell<FxHashMap<(BlockId, BlockId), UpTo>>,
    steps: Budget,
}

/// The outcomes on the way to a block that are not on the way to another: each once, with the
/// innermost block it enters, and the first block above them on the way to both.
type UpTo = (Vec<((VarId, bool), BlockId)>, Option<BlockId>);

impl Outcomes {
    fn new(
        decided: Vec<Decided>,
        per_round: FxHashMap<VarId, (BlockId, bool)>,
        dominators: &DominatorTree,
        blocks: usize,
    ) -> Self {
        let steps = Budget::unmetered("heki_rules::mut_rules::Mut202Fn::origin_at");
        let mut of: FxHashMap<BlockId, Vec<(VarId, bool)>> = FxHashMap::default();
        let mut outermost: FxHashMap<(VarId, bool), Vec<(u32, BlockId)>> = FxHashMap::default();
        // A block the entry does not reach is on the way to no block.
        for d in decided {
            if let Some(number) = dominators.number(d.target) {
                steps.take(1);
                of.entry(d.target).or_default().push((d.cond, d.truthy));
                (outermost.entry((d.cond, d.truthy)).or_default()).push((number, d.target));
            }
        }
        for entered in outermost.values_mut() {
            entered.sort_unstable();
            // Two subtrees are disjoint or one holds the other.
            let mut outer: Vec<(u32, BlockId)> = Vec::with_capacity(entered.len());
            for &(number, b) in entered.iter() {
                if outer.last().is_none_or(|o| !dominators.dominates(o.1, b)) {
                    outer.push((number, b));
                }
            }
            *entered = outer;
        }
        let mut order: Vec<(u32, BlockId)> = (0..blocks)
            .filter_map(|b| {
                let b = BlockId(u32::try_from(b).ok()?);
                Some((dominators.number(b)?, b))
            })
            .collect();
        order.sort_unstable();
        let mut out = Self {
            of,
            per_round,
            nearest: vec![None; blocks],
            contradicted: vec![None; blocks],
            outermost,
            edges: std::cell::RefCell::default(),
            steps,
        };
        // In preorder, each block after the block above it.
        for (_, b) in order {
            out.steps.take(1);
            let up = dominators.strict_dominator(b).map(|d| d.0 as usize);
            let mut contradicted = up.and_then(|d| out.contradicted[d]);
            let outcomes = out.of.get(&b);
            for &(cond, truthy) in outcomes.into_iter().flatten() {
                // The outermost of two blocks on the way to `b` is the one dominating the other.
                let other = out.entered_on_the_way((cond, !truthy), b, dominators);
                if let Some(o) =
                    other.filter(|o| contradicted.is_none_or(|c| dominators.dominates(*o, c)))
                {
                    contradicted = Some(o);
                }
            }
            out.nearest[b.0 as usize] =
                outcomes.map_or_else(|| up.and_then(|d| out.nearest[d]), |_| Some(b));
            out.contradicted[b.0 as usize] = contradicted;
        }
        out
    }

    /// The outermost block on the way to `b` (`b` included) that `outcome` enters.
    fn entered_on_the_way(
        &self,
        outcome: (VarId, bool),
        b: BlockId,
        dominators: &DominatorTree,
    ) -> Option<BlockId> {
        let number = dominators.number(b)?;
        let outer = self.outermost.get(&outcome)?;
        let i = outer.partition_point(|(n, _)| *n <= number);
        let (_, o) = *outer.get(i.checked_sub(1)?)?;
        dominators.dominates(o, b).then_some(o)
    }

    /// The outcomes from `from` (a block an outcome enters) up to the first such block that
    /// dominates `stop` ([`UpTo`]).
    fn up_to(&self, from: Option<BlockId>, stop: BlockId, dominators: &DominatorTree) -> UpTo {
        let next = |b: &BlockId| {
            let up = dominators.strict_dominator(*b)?;
            self.nearest[up.0 as usize]
        };
        let mut seen: FxHashSet<(VarId, bool)> = FxHashSet::default();
        let mut below = Vec::new();
        let above = std::iter::successors(from, next).find(|b| {
            self.steps.take(1);
            let on_the_way = dominators.dominates(*b, stop);
            if !on_the_way {
                below.extend(
                    self.of[b]
                        .iter()
                        .filter(|o| seen.insert(**o))
                        .map(|o| (*o, *b)),
                );
            }
            on_the_way
        });
        (below, above)
    }

    /// Whether the tests of `cond` on the way into `block`, a phi's block, and on the way from it
    /// read one value. A condition a loop defines holds a value per round: the tests read the
    /// same one when its definition runs before `block` in every round reaching it (dominates
    /// it) and is not `block` itself at a loop's header, where the phi takes a value of the
    /// round before. Every test then runs after the last definition before the use of the phi.
    fn same_round(&self, cond: VarId, block: BlockId, dominators: &DominatorTree) -> bool {
        self.per_round.get(&cond).is_none_or(|&(def, header)| {
            dominators.dominates(def, block) && !(header && def == block)
        })
    }

    /// Whether an outcome on the way to `pred` and one on the way to `at` are the two outcomes of
    /// one condition, for the edge from `pred` into `block`, a phi's block. An outcome on the way
    /// to both has its other outcome on the way to `at` when the outermost block entered by such
    /// a pair dominates `pred`: `at` runs in no round. The outcomes on the way to `pred` alone are
    /// those of the edge up to `block` whose innermost block does not dominate `at`, and, where
    /// `block` does not dominate `at`, those above up to `at`.
    fn contradict(
        &self,
        block: BlockId,
        pred: BlockId,
        at: BlockId,
        dominators: &DominatorTree,
    ) -> bool {
        self.steps.take(1);
        let shared = self.contradicted[at.0 as usize];
        let other_on_the_way = |&((cond, truthy), b): &((VarId, bool), BlockId)| {
            self.steps.take(1);
            !dominators.dominates(b, at)
                && self.same_round(cond, block, dominators)
                && (self.entered_on_the_way((cond, !truthy), at, dominators)).is_some()
        };
        shared.is_some_and(|b| dominators.dominates(b, pred)) || {
            let mut edges = self.edges.borrow_mut();
            let (below, above) = &*(edges.entry((pred, block)))
                .or_insert_with(|| self.up_to(self.nearest[pred.0 as usize], block, dominators));
            // Where `block` dominates `at`, as it does a use of the phi, so does every block above.
            let above = above.filter(|b| !dominators.dominates(*b, at));
            let (rest, _) = self.up_to(above, at, dominators);
            below.iter().chain(&rest).any(other_on_the_way)
        }
    }
}

/// A tuple a project function returns, as one a value may be: the function's tuple positions, the
/// position the value is at, and the call it returned from.
#[derive(Debug, Clone)]
struct TupleOrigin<'a> {
    items: &'a ReturnedItems,
    at: ItemPath,
    call: std::rc::Rc<CallHop>,
    /// The call site and how it binds the callee: what the callee returns only under tests its
    /// arguments decide against is not read ([`ProtectedReturn::at_site`]).
    bound: Option<(&'a CallSite, &'a BoundCallee)>,
}

impl PartialEq for TupleOrigin<'_> {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self.items, other.items) && self.at == other.at && self.call == other.call
    }
}

/// What defines a value whose tuples [`Mut202Fn::tuple_facts`] decides.
#[derive(Clone, Copy)]
enum TupleSite<'f> {
    Phi(&'f PhiNode),
    Inst(&'f Inst),
}

/// The tuples a value may be ([`TupleOrigin`]); past [`readonly::MAX_ITEM_ENTRIES`] of them,
/// `open`: a tuple whose positions are unknown.
#[derive(Debug, Clone, Default, PartialEq)]
struct TupleOrigins<'a> {
    of: Vec<TupleOrigin<'a>>,
    open: bool,
}

impl<'a> TupleOrigins<'a> {
    fn is_empty(&self) -> bool {
        self.of.is_empty() && !self.open
    }

    fn add(&mut self, origin: TupleOrigin<'a>) {
        if self.open || self.of.contains(&origin) {
            return;
        }
        if origin.items.open || self.of.len() == readonly::MAX_ITEM_ENTRIES {
            *self = Self {
                of: Vec::new(),
                open: true,
            };
            return;
        }
        self.of.push(origin);
    }

    /// The tuples at position `index` (negative: counted from the end) of these.
    fn at(&self, index: i64) -> Self {
        let mut out = Self {
            of: Vec::new(),
            open: self.open,
        };
        for o in &self.of {
            let at = o.items.position(o.at, index);
            if let Some(at) = at.filter(|at| o.items.is_tuple(*at)) {
                out.add(TupleOrigin { at, ..o.clone() });
            }
        }
        out
    }
}

impl Join for TupleOrigins<'_> {
    fn join(&mut self, other: &Self) -> bool {
        let before = (self.open, self.of.len());
        if other.open {
            self.open = true;
            self.of.clear();
        }
        for origin in &other.of {
            self.add(origin.clone());
        }
        (self.open, self.of.len()) != before
    }

    fn weight(&self) -> usize {
        self.of.len() + 1
    }
}

/// Per call ([`CallSite::of_call`]) and project callee, the distinct facts of the callee that the
/// call's site and the sites of the object it returns run in the calling function
/// ([`facts_run_at`]).
type FactsByCall<'a> =
    FxHashMap<(Span, &'a CallTarget), FxHashMap<&'a FuncKey, Vec<&'a EffectSummary>>>;

/// The passes of [`Mut202Fn::must_results`] before it gives up.
const MUST_RESULT_PASSES: usize = 64;

/// Whether the calls a value is the result of have as their targets every implementation they
/// can run (`MUT114`'s "Every implementation", [`Mut202Fn::call_result`]): the worst of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Targets {
    Every,
    /// Every one with the classes heki infers the operands hold, but the code does not establish
    /// the class of one ([`heki_effect::NarrowedVals::certain_val_at`]).
    ReceiverNotEstablished,
    Incomplete,
}

impl Targets {
    /// The cause that leaves "Every implementation" open.
    fn open_cause(self) -> Option<&'static OpenCause> {
        match self {
            Self::Every => None,
            Self::ReceiverNotEstablished => Some(&premises::RECEIVER_CLASS_NOT_ESTABLISHED),
            Self::Incomplete => Some(&premises::INCOMPLETE_TARGETS),
        }
    }
}

/// The cached function whose result a variable is on every path (`MUT114`'s "Same object"),
/// and whether each call it is the result of runs that function ("Every implementation").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MustResult<'k> {
    /// No value reaches it yet.
    Unset,
    /// On every path, the result of a direct call resolved to this one function, whose calls
    /// have `targets`.
    Of {
        callee: &'k FuncKey,
        targets: Targets,
    },
    /// Something else on some path; `targets` of the calls it is the result of on some paths,
    /// so a join with another value keeps "Every implementation" open apart from "Same object".
    Other { targets: Targets },
}

impl MustResult<'_> {
    /// A value that is no result of a call, so nothing about it is open but "Same object".
    const OTHER: Self = Self::Other {
        targets: Targets::Every,
    };

    fn join(self, other: Self) -> Self {
        match (self, other) {
            (Self::Unset, x) | (x, Self::Unset) => x,
            (
                Self::Of { callee, targets },
                Self::Of {
                    callee: b,
                    targets: c,
                },
            ) if callee == b => Self::Of {
                callee,
                targets: targets.max(c),
            },
            (
                Self::Of { targets, .. } | Self::Other { targets },
                Self::Of { targets: b, .. } | Self::Other { targets: b },
            ) => Self::Other {
                targets: targets.max(b),
            },
        }
    }
}

/// How an instruction changes its operand in place, for `MUT114`'s claim.
enum Change<'i> {
    /// `x[k] = v`, `del x[k]`.
    Item,
    /// `x.append(...)`.
    Method(&'i str),
    /// `x += y`.
    InPlace(heki_ir::BinOpKind),
}

impl<'a> Mut202Fn<'a> {
    /// The function the reports name: the one around a comprehension for one in a
    /// comprehension's scope ([`heki_ir::source_scope`]), whatever the target version.
    fn shown_name(&self) -> std::borrow::Cow<'_, str> {
        heki_ir::source_scope(&self.key.qualname)
    }

    #[allow(clippy::too_many_arguments)]
    fn new(
        cx: &'a CheckContext<'a>,
        unit: &'a ModuleUnit<'a>,
        tcx: &'a TypeCtx<'a>,
        returns: &'a ReadOnlyReturns,
        sites: &'a SitesBySpan<'a>,
        classes: &'a below_copies::ClassAnswers,
        init_copies: &'a below_copies::InitCopies,
        f: &'a IrFunction,
    ) -> Self {
        let key = CheckContext::key(unit, f);
        let (types, narrowed) = tcx.infer_narrowed(f);
        Self {
            cx,
            unit,
            tcx,
            returns,
            classes,
            init_copies,
            f,
            ix: FnIndex::new(f, &unit.input.ir.constants),
            sites: sites.of(&key.qualname),
            key,
            types,
            narrowed,
            ro: FxHashMap::default(),
            tuples: Answer::Known(FxHashMap::default()),
            facts_by_call: std::cell::OnceCell::new(),
            cached: std::cell::OnceCell::new(),
            shape: std::cell::OnceCell::new(),
            decided: std::cell::OnceCell::new(),
            callees_by_fqn: std::cell::OnceCell::new(),
        }
    }

    fn shape(&self) -> &FnShape<'a> {
        self.shape.get_or_init(|| FnShape::new(self.f))
    }

    /// The project function whose result each variable is on every path: a direct call of one
    /// project function, through copies, and through phis whose every input is a result of the
    /// same function (`MUT114`'s claim also needs the function's
    /// [`heki_effect::CachedResult`], which "Same object" leaves to the cached function's own
    /// premises). An optimistic fixpoint: a variable
    /// starts unset and only moves down (unset, then one function every call of which is
    /// complete, then one function, then other), so a loop passing the value around keeps it.
    /// What a call gives does not change between passes, so it is decided once, before them.
    /// In reverse postorder each pass carries the values
    /// across one more back edge, so the passes follow the nesting of loops, which Python limits
    /// to 20 blocks; past [`MUST_RESULT_PASSES`] no variable is known.
    fn must_results(&self) -> &FxHashMap<VarId, MustResult<'a>> {
        self.cached.get_or_init(|| {
            let f = self.f;
            // A variable no instruction or phi defines (a parameter) is no cached result.
            let mut state: FxHashMap<VarId, MustResult<'a>> = FxHashMap::default();
            for b in &f.blocks {
                state.extend(b.phis.iter().map(|p| (p.dst, MustResult::Unset)));
                for inst in &b.insts {
                    let Some(dst) = inst.kind.dst() else {
                        continue;
                    };
                    let value = match &inst.kind {
                        InstKind::Copy { .. } => MustResult::Unset,
                        _ => self.call_result(b.id, inst),
                    };
                    state.insert(dst, value);
                }
            }
            let get = |state: &FxHashMap<VarId, MustResult<'a>>, v: VarId| {
                state.get(&v).copied().unwrap_or(MustResult::OTHER)
            };
            let rpo = self.shape().rpo();
            let converged = (0..MUST_RESULT_PASSES).any(|_| {
                let mut changed = false;
                for &bb in rpo {
                    let block = f.block(bb);
                    for phi in &block.phis {
                        let joined = phi
                            .incoming
                            .iter()
                            .filter(|(_, v)| *v != phi.dst)
                            .fold(MustResult::Unset, |acc, (_, v)| acc.join(get(&state, *v)));
                        changed |= state.insert(phi.dst, joined) != Some(joined);
                    }
                    for inst in &block.insts {
                        if let InstKind::Copy { dst, src } = &inst.kind {
                            let value = get(&state, *src);
                            changed |= state.insert(*dst, value) != Some(value);
                        }
                    }
                }
                !changed
            });
            // Past the limit no variable is known.
            state.retain(|_, _| converged);
            state
        })
    }

    /// The receiver `inst` changes in place as a builtin container: a call of one of a
    /// container's changing methods with arguments it takes ([`container_call_receiver`]:
    /// `rows.append(x)`), unless the project methods it resolves to are every implementation it
    /// can run. A class that defines a method of that name runs its own
    /// (`resolver.reverse(name)`), and what that method changes is in its summary. A value that
    /// may be a builtin `list` as well as an instance of a project subclass of it may run the
    /// builtin's method.
    fn container_method_receiver(&self, inst: &Inst) -> Option<VarId> {
        let recv = container_call_receiver(&inst.kind)?;
        let shape = self.shape();
        let runs_only_project = site_call(&|v| shape.inst(v), self.sites, inst, false).is_some()
            && (self.tcx)
                .inst_targets_complete(&inst.kind, (shape, &self.types), |v| self.types.get(&v));
        (!runs_only_project).then_some(recv)
    }

    /// What the call instruction `inst`, in block `bb`, is the result of: the one project
    /// function it resolves to, or other when it resolves to several or to one with no summary.
    /// Whether the targets are every implementation the call can run is decided once for every
    /// project call ([`TypeCtx::inst_targets_complete`]: no protocol receiver, base heki knows
    /// nothing of, unresolved member of a union, or name the project binds to another object, R1,
    /// R2, R5), with the values the checks guarding the block narrow, as the call's site is, but
    /// only of the classes the code establishes
    /// ([`heki_effect::NarrowedVals::certain_val_at`]). An instruction that is no call with a
    /// project callee gives nothing open.
    fn call_result(&self, bb: BlockId, inst: &'a Inst) -> MustResult<'a> {
        let shape = self.shape();
        let callees = result_call(&|v| shape.inst(v), self.sites, inst)
            .filter(|call| call.result_step() == Some(ReturnStep::ITSELF))
            .and_then(|call| call.site)
            .map_or(&[][..], |site| site.project_callees());
        let complete = |certain: bool| {
            (self.tcx).inst_targets_complete(&inst.kind, (shape, &self.types), |v| {
                if certain {
                    self.narrowed.certain_val_at(bb, v, &self.types)
                } else {
                    self.narrowed.val_at(bb, v, self.types.get(&v))
                }
            })
        };
        let targets = if callees.is_empty() || complete(true) {
            Targets::Every
        } else if complete(false) {
            Targets::ReceiverNotEstablished
        } else {
            Targets::Incomplete
        };
        match callees {
            [bc] if self.cx.index.summary(&bc.callee).is_some() => MustResult::Of {
                callee: &bc.callee,
                targets,
            },
            _ => MustResult::Other { targets },
        }
    }

    /// `MUT114`'s exact claim at `inst`, which changes `changed`, a value from the cached
    /// function that `r` names, through the calls `chain` (empty: at `inst` itself): it changes
    /// in place the list, dict, or set that a cached function returned, the same object on every
    /// path. Each premise that does not hold is told to `steps` with its cause and what the cause
    /// is about; a decision stops at the first, an explanation goes on. The cached function and
    /// its result when every premise holds.
    fn cached_change_steps(
        &self,
        inst: &'a Inst,
        changed: VarId,
        r: &RoOrigin,
        chain: &[CallHop],
        steps: &mut dyn FnMut((&'static OpenCause, Option<String>)) -> ControlFlow<()>,
    ) -> Option<(&'a FuncKey, heki_effect::CachedResult)> {
        let mut told = Told::new(steps);
        let named = |key: &FuncKey| Some(format!("`{}`", key.fqn()));
        // "Same object": the result of a direct call of one function on every path.
        let (result_of, targets) = match self.must_results().get(&changed).copied() {
            Some(MustResult::Of { callee, targets }) if r.via.is_empty() => (Some(callee), targets),
            Some(MustResult::Other { targets }) if r.via.is_empty() => (None, targets),
            _ => (None, Targets::Every),
        };
        if let Some(wrapper) = r.via.first() {
            let about = Some(format!("`{}`", wrapper.callee));
            if told.step((&premises::RETURNED_THROUGH_A_FUNCTION, about)) {
                return None;
            }
        } else if result_of.is_none() && told.step((&premises::NOT_THE_RESULT_ON_EVERY_PATH, None))
        {
            return None;
        }
        // "Every implementation": each of those calls runs that function and no other.
        if let Some(cause) = targets.open_cause()
            && told.step((cause, result_of.and_then(named)))
        {
            return None;
        }
        // "Cached", "Keyed", and "Container kind": one fact of the cached function's summary.
        let cached_fn = result_of.or_else(|| self.cached_function(r));
        let cached = cached_fn.and_then(|key| self.cx.index.summary(key)?.cached_result);
        if cached.is_none() {
            for cause in premises::CACHED_RESULT_NOT_ESTABLISHED {
                if told.step((cause, cached_fn.and_then(named))) {
                    return None;
                }
            }
        }
        // "Changed in place": at the line itself, a change of a container of that kind.
        if let Some(hop) = chain.first() {
            let about = Some(format!("`{}`", hop.callee));
            told.step((&premises::CHANGED_IN_A_CALLED_FUNCTION, about));
            return None;
        }
        let change = match &inst.kind {
            InstKind::SubscriptStore { .. } => Some((Change::Item, "__setitem__")),
            InstKind::SubscriptDelete { .. } => Some((Change::Item, "__delitem__")),
            InstKind::MethodCall { method, .. } => Some((Change::Method(method), method.as_str())),
            InstKind::BinOp {
                op, in_place: true, ..
            } => Some((Change::InPlace(*op), op.in_place_method())),
            _ => None,
        };
        let Some((change, method)) = change else {
            told.step((&premises::NOT_A_CHANGE_OF_THE_KIND, None));
            return None;
        };
        let cached = cached?;
        let by_name = matches!(change, Change::Method(_));
        let changes = match change {
            Change::Item => cached.kind.takes_item_stores(),
            Change::Method(m) => cached.kind.mutator(m),
            Change::InPlace(op) => cached.kind.in_place_op(op),
        };
        if !changes && told.step((&premises::NOT_A_CHANGE_OF_THE_KIND, None)) {
            return None;
        }
        // Under R2 a result the return annotation names may be an instance of a project subclass
        // of the builtin, whose own `method` runs instead; one built in the function (a display,
        // `list(...)`) is the builtin itself.
        let builtin = cached.built
            || self.cx.decls.method_not_overridden(
                cached.kind.class(),
                method,
                by_name,
                self.cx.kb,
            );
        if !builtin {
            told.step((&premises::REPLACED_BY_A_SUBCLASS, cached_fn.and_then(named)));
        }
        (!told.open).then_some((cached_fn?, cached))
    }

    /// The cached function `r` names, when the value's identity is not established: the callee
    /// of the last call through a wrapper, or of a call of this function.
    fn cached_function(&self, r: &RoOrigin) -> Option<&'a FuncKey> {
        let Some(hop) = r.via.last() else {
            let callees = self.callees_by_fqn.get_or_init(|| {
                self.sites
                    .all()
                    .flat_map(CallSite::project_callees)
                    .map(|bc| (bc.callee.fqn(), &bc.callee))
                    .collect()
            });
            return callees.get(&r.producer).copied();
        };
        let site = self.cx.must_explainer.as_ref()?.site_of(hop)?;
        site.project_callees()
            .iter()
            .map(|bc| &bc.callee)
            .find(|key| key.fqn() == r.producer)
    }

    /// The distinct facts of the project callee `key` that the call at `span` (a site of it)
    /// runs in this function: at the call, and where the object it returns is iterated
    /// ([`facts_run_at`]).
    fn facts_run_by_call(&self, span: Span, key: &FuncKey) -> &[&'a EffectSummary] {
        let call = self.sites.at(span).iter().find(|s| {
            s.role == SiteRole::Call && s.project_callees().iter().any(|bc| bc.callee == *key)
        });
        call.and_then(|call| self.facts_by_call().get(&call.of_call())?.get(key))
            .map_or(&[], Vec::as_slice)
    }

    /// The facts the function's sites run, per call they stand for, gathered for all calls in
    /// one pass over the sites.
    fn facts_by_call(&self) -> &FactsByCall<'a> {
        self.facts_by_call.get_or_init(|| {
            let index = self.cx.index;
            let mut out = FactsByCall::default();
            for site in self.sites.all() {
                for bc in site.project_callees() {
                    let run = index
                        .summary(&bc.callee)
                        .and_then(|callee| facts_run_at(index, site, callee));
                    let facts = out
                        .entry(site.of_call())
                        .or_default()
                        .entry(&bc.callee)
                        .or_default();
                    if let Some(run) =
                        run.filter(|run| !facts.iter().any(|f| std::ptr::eq(*f, *run)))
                    {
                        facts.push(run);
                    }
                }
            }
            out
        })
    }

    /// The parts of a call instruction (`None` for any other instruction).
    fn call_of<'i>(&self, inst: &'i Inst) -> Option<CallParts<'i>>
    where
        'a: 'i,
    {
        // A project call as the summaries resolved it; any other call by the inferred values.
        if let Some(call) = result_call(&|v| self.ix.shape.inst(v), self.sites, inst) {
            return Some(call);
        }
        self.plain_call(inst)
    }

    /// The parts of a call instruction resolved by the inferred values alone.
    fn plain_call<'i>(&self, inst: &'i Inst) -> Option<CallParts<'i>> {
        let call = CallInst::of(&inst.kind)?;
        Some(CallParts {
            callee: call.callee(self.tcx, &self.types),
            recv: call.recv,
            args: call.args,
            kwargs: call.kwargs,
            site: None,
        })
    }

    /// The read-only origin of a call's (or a property read's) result: a declared producer, an
    /// `@lru_cache` function, or a project function that returns one's value (its summary's
    /// `returns_protected`), reached through the call at `span`.
    fn producer(&self, callee: &Callee, span: Span) -> Option<Ro> {
        match callee {
            Callee::Project(keys, _) => keys
                .iter()
                .find_map(|k| self.project_producer(k, span, None)),
            Callee::External(sym) => (self.returns.producers.protecting(sym, sym))
                .and_then(|c| Ro::produced(sym.clone(), c, vec![])),
            Callee::TooMany(_) | Callee::Unresolved => None,
        }
    }

    /// The read-only origin of the value of `inst` when it is what a method the instruction runs
    /// implicitly gives ([`CallSite::gives`]): the first such method that returns a producer's
    /// value, called with the receiver and key that site binds. The reads after it take their
    /// value from its result, as `obj.a.b` takes it from what `obj.a` returns.
    fn implicit_result(&self, inst: &Inst) -> Option<Ro> {
        let (gives, produced) = site_calls(&|v| self.ix.shape.inst(v), self.sites, inst, false)
            .find_map(|call| {
                let site = call.site?;
                let gives = site.gives?;
                let produced = (site.project_callees().iter()).find_map(|bc| {
                    self.project_producer(&bc.callee, site.span, Some((site, bc)))
                })?;
                Some((gives, produced))
            })?;
        produced.derive(gives)
    }

    fn project_producer(
        &self,
        k: &FuncKey,
        span: Span,
        bound: Option<(&CallSite, &BoundCallee)>,
    ) -> Option<Ro> {
        let fqn = k.fqn();
        let declared = || self.returns.producers.protecting(&fqn, &k.qualname);
        let (r, _) = readonly::call_result(self.cx.index.summary(k), &fqn, declared);
        let r = r?.at_site(bound.or_else(|| self.bound_at(k, span)))?;
        Ro::returned(&self.call_hop(k, span), &r)
    }

    /// The call site at `span` and how it binds the project function `callee`, when the
    /// summaries resolved the call to it.
    fn bound_at(&self, callee: &FuncKey, span: Span) -> Option<(&'a CallSite, &'a BoundCallee)> {
        (self.sites.at(span).iter())
            .filter(|s| s.role == SiteRole::Call && s.runner == heki_effect::Runner::Caller)
            .find_map(|&s| {
                let bc = s.project_callees().iter().find(|bc| &bc.callee == callee)?;
                Some((s, bc))
            })
    }

    fn call_hop(&self, callee: &FuncKey, span: Span) -> CallHop {
        CallHop {
            caller: self.key.clone(),
            callee: callee.fqn(),
            span,
            path: self.unit.input.path.clone(),
        }
    }

    /// The tuples the project functions `callee` names return, called at `span`. A cached
    /// function's or a declared producer's result is shared as a whole ([`Self::producer`]).
    fn returned_tuples(&self, callee: &Callee, span: Span) -> TupleOrigins<'a> {
        let mut out = TupleOrigins::default();
        let Callee::Project(keys, _) = callee else {
            return out;
        };
        for k in keys {
            let fqn = k.fqn();
            let declared = || self.returns.producers.protecting(&fqn, &k.qualname);
            let (_, items) = readonly::call_result(self.cx.index.summary(k), &fqn, declared);
            if let Some(items) = items {
                let call = std::rc::Rc::new(self.call_hop(k, span));
                out.add(TupleOrigin {
                    items,
                    at: ItemPath::ROOT,
                    call,
                    bound: self.bound_at(k, span),
                });
            }
        }
        out
    }

    /// The position a subscript reads of a tuple (`t[1]`, an item of target unpacking), negative
    /// when it counts from the end (`t[-1]`, a target after a starred one).
    fn position(&self, index: VarId, is_slice: bool) -> Option<i64> {
        self.ix.shape.int_const(index).filter(|_| !is_slice)
    }

    /// The tuples each value may be, from the project calls and property reads returning them,
    /// through copies, phis and reads of their positions: a fixpoint over the function's values
    /// ([`fixpoint`]) whose facts only grow, each value's to a bounded number. Past the budget the
    /// tuples are unknown: no value's positions are known. A function with no call, getter read or
    /// subscript of a project `__getitem__` has no tuple to find, and costs no step.
    fn tuple_facts(&self) -> Answer<FxHashMap<VarId, TupleOrigins<'a>>> {
        let shape = &self.ix.shape;
        let f = self.f;
        let returns_tuples = |inst: &Inst| match &inst.kind {
            InstKind::Call { .. } | InstKind::MethodCall { .. } => true,
            InstKind::AttrLoad { attr, .. } => self.returns.getters.contains(attr.as_str()),
            InstKind::SubscriptLoad { .. } => {
                (self.sites.at(inst.span).iter()).any(|s| s.gives.is_some())
            }
            _ => false,
        };
        if !(f.blocks.iter()).any(|b| b.insts.iter().any(returns_tuples)) {
            return Answer::Known(FxHashMap::default());
        }
        let sites: Vec<(VarId, TupleSite)> = (f.blocks.iter())
            .flat_map(|b| {
                let phis = b.phis.iter().map(|p| (p.dst, TupleSite::Phi(p)));
                phis.chain(
                    b.insts
                        .iter()
                        .filter_map(|i| Some((i.kind.dst()?, TupleSite::Inst(i)))),
                )
            })
            .collect();
        let vars: Vec<VarId> = sites.iter().map(|(v, _)| *v).collect();
        let index: FxHashMap<VarId, usize> =
            vars.iter().enumerate().map(|(i, v)| (*v, i)).collect();
        let readers = |i: usize, out: &mut Vec<usize>| {
            for u in shape.readers(vars[i]) {
                let dst = match *u {
                    Use::Inst(b, k) => f.block(b).insts[k as usize].kind.dst(),
                    Use::Phi(b, k) => Some(f.block(b).phis[k as usize].dst),
                    Use::Terminator(_) => None,
                };
                out.extend(dst.and_then(|d| index.get(&d).copied()));
            }
        };
        let spec = Sparse {
            nodes: vars.len(),
            readers: &readers,
            // Each visit that changes a value's tuples adds one or opens them.
            max_visits: u32::try_from(readonly::MAX_ITEM_ENTRIES + 2).unwrap_or(u32::MAX),
        };
        let transfer = |i: usize, known: &walk::Facts<TupleOrigins<'a>>| {
            let of = |w: VarId| index.get(&w).and_then(|j| known.get(*j));
            let found = match sites[i].1 {
                TupleSite::Phi(phi) => {
                    let mut joined = TupleOrigins::default();
                    for (_, v) in &phi.incoming {
                        if let Some(t) = of(*v) {
                            joined.join(t);
                        }
                    }
                    joined
                }
                TupleSite::Inst(inst) => self.inst_tuples(inst, of)?,
            };
            (!found.is_empty()).then_some(found)
        };
        let budget = Budget::of_function("heki_rules::mut_rules::Mut202Fn::tuple_facts", f);
        fixpoint(&budget, spec, transfer).map(|found| {
            (found.into_vec().into_iter().enumerate())
                .filter_map(|(i, fact)| Some((vars[i], fact?)))
                .collect()
        })
    }

    /// The tuples the value `inst` defines may be, given those of its operands (`of`).
    fn inst_tuples<'k>(
        &self,
        inst: &Inst,
        of: impl Fn(VarId) -> Option<&'k TupleOrigins<'a>>,
    ) -> Option<TupleOrigins<'a>>
    where
        'a: 'k,
    {
        match &inst.kind {
            InstKind::Copy { src, .. } => of(*src).cloned(),
            // A position of the operand's tuples, else what a project `__getitem__` returns.
            InstKind::SubscriptLoad {
                obj,
                index,
                is_slice,
                ..
            } => (self.position(*index, *is_slice))
                .and_then(|i| Some(of(*obj)?.at(i)))
                .or_else(|| self.call_tuples(inst)),
            InstKind::AttrLoad { obj, attr, .. }
                if self.returns.getters.contains(attr.as_str()) =>
            {
                (self.tcx.resolve_attr_load(self.types.get(obj), attr))
                    .map(|getter| self.returned_tuples(&getter, inst.span))
            }
            InstKind::Call { .. } | InstKind::MethodCall { .. } => self.call_tuples(inst),
            _ => None,
        }
    }

    /// The tuples the project call `inst` makes may return. A dotted getter returns what its last
    /// lookup returns, as `obj.a.b` is what `.b` returns.
    fn call_tuples(&self, inst: &Inst) -> Option<TupleOrigins<'a>> {
        let returns = |call: &CallParts<'_>| call.result_step() == Some(ReturnStep::ITSELF);
        let call = site_calls(&|v| self.ix.shape.inst(v), self.sites, inst, false)
            .find(returns)
            .or_else(|| self.call_of(inst).filter(returns))?;
        Some(self.returned_tuples(&call.callee, inst.span))
    }

    /// The origin of what position `index` of a value that may be the tuples `tuples` holds, as
    /// the tuples hold it (what the value is where it is no such tuple is read apart, as
    /// [`readonly::position_reads_other_values`] says).
    fn read_position(&self, tuples: &TupleOrigins<'a>, index: i64) -> Option<Ro> {
        if tuples.open {
            return None;
        }
        (tuples.of.iter())
            .filter_map(|o| {
                let fact = o.items.at(o.items.position(o.at, index)?)?;
                Ro::returned(&o.call, &fact.at_site(o.bound)?)
            })
            .reduce(|a, b| a.join(&b))
    }

    /// Value produced by one instruction from read-only operands (the derivations of
    /// `heki_effect::readonly`, which the return flow applies backward).
    fn transfer(&self, inst: &Inst) -> Option<Ro> {
        match &inst.kind {
            InstKind::Copy { src, .. } => self.ro.get(src).cloned(),
            // An operand of no known origin gives what a project `__getitem__` returns, as
            // `obj.__getitem__(k)` does.
            InstKind::SubscriptLoad { obj, .. }
                if !self.ro.contains_key(obj)
                    && !matches!(&self.tuples, Answer::Known(t) if t.contains_key(obj)) =>
            {
                self.implicit_result(inst)
            }
            InstKind::SubscriptLoad {
                obj,
                index,
                is_slice,
                ..
            } => {
                let class = match self.types.get(obj) {
                    Some(Val::Inst(class, _)) => Some(class.as_str()),
                    _ => None,
                };
                let step = readonly::subscript_step(&self.ix.shape, inst, class);
                let derived = || self.ro.get(obj)?.derive(step);
                let Some(index) = self.position(*index, *is_slice) else {
                    return derived();
                };
                // A value that may be a tuple: the tuple's position, and what the value is
                // elsewhere as the read reaches it; unknown tuples hold nothing known.
                let at = match &self.tuples {
                    Answer::Known(tuples) => match tuples.get(obj) {
                        Some(t) => self.read_position(t, index),
                        None => return derived(),
                    },
                    Answer::Open => None,
                };
                let other = derived().filter(|_| readonly::position_reads_other_values(step));
                match (at, other) {
                    (Some(at), Some(other)) => Some(at.join(&other)),
                    (at, other) => at.or(other),
                }
            }
            InstKind::AttrLoad { obj, attr, .. } => {
                if let Some(r) = self.ro.get(obj) {
                    return r.derive(ReturnStep::ELEMENT);
                }
                // `readonly-returns` may name a property: `obj.schema`.
                if let Some(Val::Inst(class, _)) = self.types.get(obj) {
                    let class = ContractClass::with_qualname(self.cx.decls, class.clone());
                    let (fqn, qualname) = class.member(attr);
                    if let Some(c) = self.returns.producers.protecting(&fqn, &qualname) {
                        return Ro::produced(fqn, c, vec![]);
                    }
                }
                // A property getter that returns a read-only producer's value.
                if !self.returns.getters.contains(attr.as_str()) {
                    return None;
                }
                let getter = self.tcx.resolve_attr_load(self.types.get(obj), attr)?;
                self.producer(&getter, inst.span)
            }
            InstKind::MakeIter { iterable, .. } => self.ro.get(iterable).cloned(),
            // An iterable of no known origin gives what a project `__getitem__` returns where
            // iterating reads subscripts.
            InstKind::IterNext { iter, .. } if !self.ro.contains_key(iter) => {
                self.implicit_result(inst)
            }
            InstKind::IterNext { iter, .. } => self.ro.get(iter)?.derive(ReturnStep::ELEMENT),
            InstKind::DictLiteral { .. } | InstKind::AllocBuiltin { .. } => {
                readonly::display_copies(self.f, &inst.kind)
                    .iter()
                    .filter_map(|v| self.ro.get(v)?.derive(ReturnStep::SHALLOW_COPY))
                    .reduce(|a, b| a.join(&b))
            }
            _ => {
                let mut call = self.call_of(inst)?;
                if call.site.is_some_and(|s| s.gives.is_some()) {
                    // A getter's call reads its operand as `obj.a` and `obj[k]` do: what is below
                    // an operand of known origin, else what a method the read runs gives.
                    let plain = self.plain_call(inst)?;
                    match readonly::first_operand(&plain.callee, plain.args, plain.kwargs) {
                        Some((operand, _)) if self.ro.contains_key(&operand) => call = plain,
                        _ => return self.implicit_result(inst),
                    }
                } else if let Some(r) = self.producer(&call.callee, inst.span) {
                    return Some(r);
                }
                let (operand, method, own_items) = match call.recv {
                    Some((recv, method)) if self.ro.contains_key(&recv) => {
                        let own_items = call.args.len() > 1 || !call.kwargs.is_empty();
                        (recv, Some(method), own_items)
                    }
                    _ => {
                        let (first, own_items) =
                            readonly::first_operand(&call.callee, call.args, call.kwargs)?;
                        (first, None, own_items)
                    }
                };
                let r = self.ro.get(&operand)?;
                let deep = readonly::deep_copy_requested(call.kwargs, |v| {
                    self.ix.shape.bool_const(v) == Some(true)
                });
                match readonly::call_derivation(method, &call.callee, self.cx.kb, deep, own_items)?
                {
                    Derivation::DeepCopy => None,
                    Derivation::Step(step) => r.derive(step),
                }
            }
        }
    }

    /// The read-only origins of the function's values, to a fixpoint: a phi joins the origins
    /// of every incoming value (a shallow copy on one branch and the shared object on the other
    /// is the shared object), and a value is derived again when its operand's origin grows. An
    /// origin only grows (`Ro::join`), so the loop ends. The tuples the values may be go to their
    /// fixpoint first.
    fn propagate(&mut self) {
        // A copy: the passes change `self`.
        let rpo = self.ix.shape.rpo().to_vec();
        // The tuples first, so a read at a position finds every tuple the value may be.
        self.tuples = self.tuple_facts();
        loop {
            let mut changed = false;
            for &bb in &rpo {
                changed |= self.origin_pass(bb);
            }
            if !changed {
                break;
            }
        }
    }

    /// One pass of the read-only origins over the block `bb`; whether any grew.
    fn origin_pass(&mut self, bb: BlockId) -> bool {
        let mut changed = false;
        let block = self.f.block(bb);
        for phi in &block.phis {
            let joined = phi
                .incoming
                .iter()
                .filter_map(|(_, v)| self.ro.get(v))
                .fold(None::<Ro>, |acc, r| {
                    Some(acc.map_or_else(|| r.clone(), |a| a.join(r)))
                });
            if let Some(r) = joined {
                changed |= self.grow(phi.dst, r);
            }
        }
        for inst in &block.insts {
            let Some(dst) = inst.kind.dst() else {
                continue;
            };
            if let Some(r) = self.transfer(inst) {
                changed |= self.grow(dst, r);
            }
        }
        changed
    }

    /// Join `r` into the origin of `var`; whether it grew.
    fn grow(&mut self, var: VarId, r: Ro) -> bool {
        let next = match self.ro.get(&var) {
            Some(old) => old.join(&r),
            None => r,
        };
        let grew = self.ro.get(&var) != Some(&next);
        if grew {
            self.ro.insert(var, next);
        }
        grew
    }

    /// Read-only origin of `var` in the block `at` when mutating its own top level is a
    /// violation.
    fn guarded(&self, var: VarId, at: BlockId) -> Option<Cow<'_, Ro>> {
        self.origin_at(var, at).filter(|r| r.shared().object)
    }

    /// The read-only origin `var` has in the block `at`: for a value a phi merges, the origins of
    /// the incoming values whose edge a test of a condition also tested on the way to `at` leaves
    /// possible. A value chosen where `flag` was false (`settings().copy() if flag else
    /// settings()`) is not the one a block reached only where `flag` is true (`if flag:`) sees.
    fn origin_at(&self, var: VarId, at: BlockId) -> Option<Cow<'_, Ro>> {
        let r = self.ro.get(&var)?;
        let shape = &self.ix.shape;
        let Def::Phi(block, index) = shape.def(shape.copy_root(var)) else {
            return Some(Cow::Borrowed(r));
        };
        let decided = self.decided();
        let ruled_out = |pred: BlockId| decided.contradict(block, pred, at, shape.dominators());
        let incoming = &self.f.block(block).phis[index as usize].incoming;
        if !incoming.iter().any(|(pred, _)| ruled_out(*pred)) {
            return Some(Cow::Borrowed(r));
        }
        (incoming.iter())
            .filter(|(pred, _)| !ruled_out(*pred))
            .filter_map(|(_, v)| self.ro.get(v))
            .fold(None::<Ro>, |acc, r| {
                Some(acc.map_or_else(|| r.clone(), |a| a.join(r)))
            })
            .map(Cow::Owned)
    }

    /// The blocks only one outcome of a test leads to, with the condition tested and the
    /// outcome, for the conditions two tests read whose truth no change can turn: a `bool`, a
    /// number, a string, or a tuple, or a union of them, and a value of no class heki knows. A
    /// list or a dict can be filled between the tests. A condition a loop defines keeps one
    /// value per round ([`Outcomes::same_round`]) (built on the first need).
    fn decided(&self) -> &Outcomes {
        self.decided.get_or_init(|| {
            let shape = &self.ix.shape;
            // The condition a test reads, and whether the test's `then` edge means it is truthy.
            let tested = |cond: VarId| {
                let root = shape.copy_root(cond);
                match shape.inst(root).map(|i| &i.kind) {
                    Some(InstKind::UnaryOp {
                        op: UnaryOpKind::Not,
                        operand,
                        ..
                    }) => (shape.copy_root(*operand), false),
                    _ => (root, true),
                }
            };
            // A test reading `v` itself, or its negation or a copy of it.
            let branch_on = |u: &Use, v: VarId| {
                matches!(u, Use::Terminator(b)
                    if matches!(self.f.block(*b).terminator, Terminator::Branch { cond, .. } if cond == v))
            };
            let only_tested = |v: VarId| {
                (shape.readers(v).iter()).all(|u| {
                    branch_on(u, v)
                        || matches!(u, Use::Inst(b, i) if matches!(
                            &self.f.block(*b).insts[*i as usize].kind,
                            InstKind::UnaryOp { op: UnaryOpKind::Not, dst, .. } | InstKind::Copy { dst, .. }
                                if shape.readers(*dst).iter().all(|w| branch_on(w, *dst))
                        ))
                })
            };
            // A value of no class heki knows may be a list a change between the tests fills,
            // unless the function only tests it.
            let fixed = |v: VarId| {
                let classes = self.types.get(&v).map_or(&[][..], Val::instance_classes);
                let keeps_truth = if classes.is_empty() {
                    only_tested(v)
                } else {
                    (classes.iter()).all(|c| FIXED_TRUTH_CLASSES.contains(&c.as_str()))
                };
                keeps_truth && matches!(shape.def(v), Def::Param | Def::Inst(..) | Def::Phi(..))
            };
            let mut decided = Vec::new();
            for bb in &self.f.blocks {
                let Terminator::Branch {
                    cond,
                    then_bb,
                    else_bb,
                } = &bb.terminator
                else {
                    continue;
                };
                let (cond, truthy) = tested(*cond);
                for (target, truthy) in [(*then_bb, truthy), (*else_bb, !truthy)] {
                    if shape.preds(target) == [bb.id] && bb.exc_target != Some(target) {
                        decided.push(Decided {
                            target,
                            cond,
                            truthy,
                        });
                    }
                }
            }
            let mut tests: FxHashMap<VarId, FxHashSet<BlockId>> = FxHashMap::default();
            for d in &decided {
                tests
                    .entry(d.cond)
                    .or_default()
                    .insert(shape.preds(d.target)[0]);
            }
            decided.retain(|d| tests[&d.cond].len() > 1 && fixed(d.cond));
            let per_round = (decided.iter())
                .filter_map(|d| match shape.def(d.cond) {
                    Def::Inst(b, _) | Def::Phi(b, _) => {
                        let header = shape.innermost(b)?.header == b;
                        Some((d.cond, (b, header)))
                    }
                    _ => None,
                })
                .collect();
            Outcomes::new(decided, per_round, shape.dominators(), self.f.blocks.len())
        })
    }

    fn run(mut self, out: &mut Vec<Diagnostic>) {
        self.below_copies(out);
        if !self.cx.enabled("MUT202", self.unit) && !self.cx.enabled("MUT114", self.unit) {
            return;
        }
        self.propagate();
        if self.ro.is_empty() {
            return;
        }
        // Filling a memo of a shared object, or initializing one of its attributes lazily,
        // leaves what it computes as it was (as for the helpers, `memo_param_paths`). Each
        // object is read on its own: a test of one object's attribute says nothing of another's.
        let objects: FxHashMap<VarId, u32> = self
            .ro
            .iter()
            .filter(|(_, r)| r.shared().object)
            .map(|(v, _)| (*v, self.ix.shape.copy_root(*v).0))
            .collect();
        let memo_fills: FxHashSet<(BlockId, u32)> = attr_writes(&self.ix.shape, &objects)
            .into_iter()
            .filter(|(attr, w)| w.fills_lazily(attr))
            .map(|(_, w)| (w.block, w.index))
            .collect();
        let mut reported: BTreeSet<Span> = BTreeSet::new();
        for bb in &self.f.blocks {
            for (index, inst) in bb.insts.iter().enumerate() {
                let at = (bb.id, u32::try_from(index).unwrap_or(u32::MAX));
                if memo_fills.contains(&at) {
                    continue;
                }
                if let Some(change) = self.violation(bb.id, inst)
                    && reported.insert(inst.span)
                {
                    self.report(out, inst, &change);
                }
            }
        }
    }

    /// Report the change `inst` makes to a shared value: under `MUT202` for a declared
    /// producer, of the contracts under whose sharing it is a change, and under `MUT114` for a
    /// cached function, exact when its narrowed claim holds ([`Self::cached_change_steps`]).
    /// A `MUT202` report of the cached function whose result changes takes the place of the
    /// `MUT114` report once every rule has reported (`gates::take_twin_reports`).
    fn report(&self, out: &mut Vec<Diagnostic>, inst: &'a Inst, change: &SharedChange) {
        let SharedChange {
            origin,
            changed,
            chain,
            contracts,
        } = change;
        if let Some(r) = &origin.cached {
            self.report_cached(out, inst, *changed, r, chain);
        }
        let declared = (origin.declared.as_ref()).filter(|_| self.cx.enabled("MUT202", self.unit));
        if let Some(r) = declared {
            let (through, related) = through(r, chain);
            // The message of the first contract of the report that has one.
            let message = (contracts.iter()).find_map(|&c| {
                let rule = self
                    .cx
                    .config
                    .readonly_returns
                    .get(usize::try_from(c).ok()?)?;
                rule.message.as_deref()
            });
            let help = "change a copy (`copy.deepcopy(...)`) instead".to_owned();
            let d = self.cx.emit(
                out,
                "MUT202",
                self.unit,
                inst.span,
                &self.shown_name(),
                r.producer.clone(),
                format!(
                    "`{}` mutates the shared object returned by read-only producer `{}`{through}",
                    self.shown_name(),
                    r.producer
                ),
                crate::message_then_help(message, Some(help)),
                &related,
            );
            // `declared` is only set where `MUT202` runs on this unit, so `emit` builds the report.
            let d = d.expect("MUT202 is enabled on this unit");
            d.contracts.clone_from(contracts);
        }
    }

    /// Report under `MUT114` the change `inst` makes to `changed`, the result of the cached
    /// function of `r`, through the helpers of `chain`: exact when its narrowed claim holds
    /// ([`Self::cached_change_steps`]).
    fn report_cached(
        &self,
        out: &mut Vec<Diagnostic>,
        inst: &'a Inst,
        changed: VarId,
        r: &RoOrigin,
        chain: &[CallHop],
    ) {
        let (through, related) = through(r, chain);
        let exact =
            self.cached_change_steps(inst, changed, r, chain, &mut |_| ControlFlow::Break(()));
        let (message, help) = match exact {
            Some((key, cached)) => (
                format!(
                    "`{}` changes in place the {kind} that `{}` returned; `{}` {}",
                    self.shown_name(),
                    key.qualname,
                    key.qualname,
                    self.kept_by(key, cached.keeper),
                    kind = cached.kind.as_str(),
                ),
                format!("change a copy (`{}(...)`) instead", cached.kind.as_str()),
            ),
            None => (
                format!(
                    "`{}` mutates the shared object returned by cached function `{}`{through}",
                    self.shown_name(),
                    r.producer
                ),
                "change a copy (`copy.deepcopy(...)`) instead".to_owned(),
            ),
        };
        let Some(d) = self.cx.emit(
            out,
            "MUT114",
            self.unit,
            inst.span,
            &self.shown_name(),
            exact.map_or_else(|| r.producer.clone(), |(key, _)| key.fqn()),
            message,
            Some(help),
            &related,
        ) else {
            return;
        };
        let tier = premises::tier("MUT114", exact.is_some());
        d.certainty = tier.at_most(d.certainty);
        d.finding = Some(r.producer.clone());
        if self.cx.open_premises && tier == Certainty::Heuristic {
            let mut open: Vec<OpenPremise> = Vec::new();
            self.cached_change_steps(inst, changed, r, chain, &mut |(cause, about)| {
                open.push(cause.open_at(None, about));
                ControlFlow::Continue(())
            });
            debug_assert!(!open.is_empty(), "a heuristic MUT114 report records why");
            d.open_records = open.into_iter().map(OpenRecord::from).collect();
        }
    }

    /// What keeps the results of the cached function `key` in an exact report's message: "is
    /// cached by `functools.lru_cache`", or "keeps it in `self._cache`".
    fn kept_by(&self, key: &FuncKey, keeper: heki_effect::Keeper) -> String {
        let memo = match self
            .cx
            .index
            .summary(key)
            .and_then(|s| s.result_cache.as_ref())
        {
            Some(ResultCache::Memo(memo)) => memo.container.as_str(),
            _ => "",
        };
        match keeper.decorator() {
            Some(decorator) => format!("is cached by `{decorator}`"),
            None => format!("keeps it in `{memo}`"),
        }
    }

    /// The change `inst` makes to a shared value, itself or through a project function it
    /// hands the value to.
    fn violation(&self, at: BlockId, inst: &'a Inst) -> Option<SharedChange> {
        let changed = match &inst.kind {
            InstKind::AttrStore { obj, .. }
            | InstKind::AttrDelete { obj, .. }
            | InstKind::SubscriptStore { obj, .. }
            | InstKind::SubscriptDelete { obj, .. } => Some(*obj),
            InstKind::BinOp {
                lhs,
                in_place: true,
                ..
            } if changed_by_operator(self.cx.decls, self.types.get(lhs)) => Some(*lhs),
            _ => self.container_method_receiver(inst),
        };
        if let Some((v, r)) = changed.and_then(|v| Some((v, self.guarded(v, at)?))) {
            let object = |s: Shared| s.object;
            return Some(SharedChange {
                origin: r.broken_by(object)?,
                changed: v,
                chain: Vec::new(),
                contracts: (r.declared.iter())
                    .flat_map(|d| d.contracts.places(object))
                    .collect(),
            });
        }
        // Passing a read-only value to a project function that mutates that parameter, also
        // through an offloading API that calls it on a worker thread. A worker in another
        // process changes a copy.
        let def = |v| self.ix.shape.inst(v);
        site_calls(&def, self.sites, inst, false)
            .chain(site_calls(&def, self.sites, inst, true))
            .filter(|call| !call.site.is_some_and(CallSite::passes_copies))
            .find_map(|call| self.call_violation(at, inst, &call))
    }

    fn call_violation(
        &self,
        at: BlockId,
        inst: &Inst,
        call: &CallParts<'a>,
    ) -> Option<SharedChange> {
        for (key, _, pos, var) in call.bound_arguments(self.cx) {
            let Some(r) = self.origin_at(var, at) else {
                continue;
            };
            // Summaries track parameters 0..64 (`mutated_param_paths` keys are `u8`).
            // A shallow copy shares only the objects below its top level: rebinding its
            // attributes changes the copy alone; a producer that is not deep shares only the
            // object itself, not what it holds as items. Filling a memo of the shared object,
            // or initializing one of its attributes lazily, leaves what it computes as it was.
            let p = u8::try_from(pos).ok().filter(|p| *p < 64);
            let run = self.facts_by_call().get(&call.site?.of_call())?.get(key)?;
            let mutates = |shared: Shared| {
                run.iter().any(|facts| {
                    p.is_some_and(|p| {
                        if !shared.object {
                            facts
                                .changed_param_attrs
                                .get(&p)
                                .is_some_and(|attrs| facts.changes_param_state(p, Some(attrs)))
                        } else if shared.elements {
                            facts.changes_param_state(p, None)
                        } else {
                            facts.changes_param_object(p)
                        }
                    })
                })
            };
            if mutates(r.shared()) {
                let hop = CallHop {
                    caller: self.key.clone(),
                    callee: key.fqn(),
                    span: inst.span,
                    path: self.unit.input.path.clone(),
                };
                return Some(SharedChange {
                    origin: r.broken_by(mutates)?,
                    changed: var,
                    chain: vec![hop],
                    contracts: (r.declared.iter())
                        .flat_map(|d| d.contracts.places(mutates))
                        .collect(),
                });
            }
        }
        None
    }
}

/// A change of a shared value: the value's origins under whose sharing it is a change, the
/// variable holding it, the call handing it to the project function that changes it (empty: the
/// instruction changes it itself), and the places of the `readonly-returns` contracts under whose
/// sharing it is a change.
struct SharedChange {
    origin: Ro,
    changed: VarId,
    chain: Vec<CallHop>,
    contracts: Vec<u32>,
}

// ==================================================================================== MUT115

mod below_copies;

// ==================================================================================== MUT107

/// `MUT107`: a method of the class (or of a subclass) other than the initializers rebinds or
/// changes in place, with a plain store, an attribute that the `__hash__` of its instances
/// reads. Reported at the method's first own write of the attribute, once per method and
/// attribute; the filters are `MUT101`'s (two-phase initialization, memo dictionaries,
/// disjoint constant keys) plus lazy initialization and `__hash__`'s own cache.
pub(crate) fn mut107(cx: &CheckContext<'_>, out: &mut Vec<Diagnostic>) {
    if !cx.selection.is_enabled("MUT107") {
        return;
    }
    let mut seen = FxHashSet::default();
    let mut sites: Option<Cow<'_, SitesByCaller<'_>>> = None;
    for_each_class_family(cx, |methods, family, init_called| {
        let hashes: Vec<_> = methods
            .iter()
            .filter(|h| h.name() == "__hash__" && !writes_may_run_descriptors(cx.decls, h))
            .filter_map(|h| Some((h, cx.index.summary(&h.key)?)))
            .collect();
        if hashes.is_empty() {
            return;
        }
        let sites = sites.get_or_insert_with(|| cx.sites_by_caller());
        let init_helpers = private_methods_named_in_initializers(cx, family);
        for (h, hs) in hashes {
            // Filter 5: what the hash computation writes itself (`self._hash = ...`, also
            // through its `self.helper()` calls) is its cache; a write elsewhere resets it.
            let cache: BTreeSet<&str> = hs
                .mutates_self_attrs
                .iter()
                .map(|a| a.attr.as_str())
                .collect();
            let reads: BTreeSet<&str> = hs
                .reads_self_attrs
                .iter()
                .map(|r| r.attr.as_str())
                .filter(|a| !cache.contains(a))
                .collect();
            // `__init_subclass__` / `__class_getitem__` are implicit class methods: they set
            // class attributes, not those of an instance.
            // Only checked methods are reported.
            let owner = (h.key.qualname.rsplit_once('.'))
                .map_or(h.key.qualname.as_str(), |(owner, _)| owner);
            let class = format!("{}.{owner}", h.key.module);
            let writers = family
                .iter()
                .filter_map(|m| Some((m, m.checked?)))
                .filter(|(m, _)| {
                    writer_holds(cx.decls, &class, &h.key.module, m)
                        && !IMPLICIT_CLASS_METHODS.contains(&m.name())
                        && m.name() != "__hash__"
                        && !filter1_init(m, init_called)
                        && !init_helpers.contains(&m.key)
                        && !writes_may_run_descriptors(cx.decls, m)
                        && !hashes_otherwise(cx.decls, m, h)
                })
                .filter_map(|(m, checked)| Some((m, checked, local_summary(cx.index, m)?)));
            // The helper definitions a hash runs can differ between sibling classes.
            let mut reads_on = FxHashMap::default();
            for (m, Checked { unit, f }, local) in writers {
                let shape = FnShape::new(f);
                let receiver = receiver_class(cx.decls, m, h);
                for attr in &reads {
                    let writes: Vec<&AttrKeyPath> = local
                        .mutates_self_attrs
                        .iter()
                        .filter(|w| w.attr == *attr)
                        .collect();
                    if writes.is_empty() {
                        continue;
                    }
                    let read_on_receiver = reads_on.entry(receiver.clone()).or_insert_with(|| {
                        self_reads_on(cx.index, cx.decls, sites, &h.key, &receiver)
                    });
                    // Filter 4: stored hashes (`self._hash`, which a deserialization hook
                    // recomputes), disjoint constant keys. The write is a plain store, and
                    // the hash reads the attribute on the writer's instances.
                    let Some(by_item) = read_on_receiver
                        .get(*attr)
                        .and_then(|read| read.only_items_at(&writes))
                    else {
                        continue;
                    };
                    if cx.decls.attr_write_runs_code(&receiver, attr) || is_stored_hash(attr) {
                        continue;
                    }
                    // Filters 2 and 3: lazy initialization, memo dictionaries and stores of
                    // keys found missing where the hash reads the attribute by item alone.
                    // Filter 6: an in-place change of a value the hash hands whole to `hash()`
                    // changes only the value's own hash, which its own class answers for.
                    let hashed_whole = hs
                        .hashed_whole_self_attrs
                        .as_deref()
                        .is_some_and(|h| h.contains(*attr));
                    let first = self_attr_writes(&shape).into_iter().find(|(a, w)| {
                        *a == *attr
                            && !w.keeps_read_value(cx.decls, cx.kb, &receiver, attr, by_item)
                            && !w.lazy_init
                            && (w.rebinds || !hashed_whole)
                    });
                    let Some((_, write)) = first else {
                        continue;
                    };
                    if !seen.insert((m.key.clone(), attr.to_string())) {
                        continue;
                    }
                    let class_qualname = hs.owner_class_qualname.as_deref().unwrap_or_default();
                    let change = if write.rebinds {
                        "rebinds"
                    } else {
                        "changes in place"
                    };
                    cx.emit(
                        out,
                        "MUT107",
                        unit,
                        write.span,
                        &m.key.qualname,
                        format!("{class_qualname}.{attr}->__hash__"),
                        format!(
                            "`{}` {change} `self.{attr}` outside initialization, and `{}` reads it",
                            m.key.qualname, h.key.qualname
                        ),
                        Some(
                            "hash only attributes that never change, and return a changed copy instead (`dataclasses.replace`)"
                                .to_owned(),
                        ),
                        &[],
                    );
                }
            }
        }
    });
}

/// The class of the instances both `writer` and `reader` run on: the writer's class when it
/// is the reader's class or a subclass of it, else the reader's class (the writer is inherited
/// from an ancestor).
fn receiver_class(decls: &ProjectDecls, writer: &Method<'_>, reader: &Method<'_>) -> String {
    let (class, reader_class) = (writer.class(), reader.class());
    if class == reader_class || decls.ancestors_of(&class).contains(&reader_class) {
        class
    } else {
        reader_class
    }
}

/// The `self` attributes the cached property `prop` reads on the instances of `receiver` and of
/// its project subclasses ([`reads_in`]).
fn reads_on_instances<'s, 'k>(
    index: &'s ProjectIndex,
    decls: &ProjectDecls,
    sites: &SitesByCaller<'k>,
    prop: &'k FuncKey,
    receiver: &str,
) -> FxHashSet<&'s str> {
    reads_in(
        index,
        decls,
        sites,
        prop,
        &InstanceClasses::of(decls, receiver),
    )
}

/// The classes whose definitions a `self` call may run on the instances of a receiver and of its
/// project subclasses: those along the receiver's MRO, in order, and those along the MRO of a
/// subclass and not along the receiver's (the subclass itself, or another base of it), which the
/// subclass may find first.
#[derive(Clone, PartialEq, Eq, Hash)]
struct InstanceClasses {
    mro: Vec<String>,
    below: BTreeSet<String>,
}

impl InstanceClasses {
    fn of(decls: &ProjectDecls, receiver: &str) -> Self {
        let mro: Vec<String> = std::iter::once(receiver.to_owned())
            .chain(decls.ancestors_of(receiver))
            .collect();
        let mut below = BTreeSet::new();
        for class in decls.subclasses_of(receiver, Asker::Tests) {
            below.extend(
                decls
                    .ancestors_of(&class)
                    .into_iter()
                    .filter(|c| !mro.contains(c)),
            );
            below.insert(class);
        }
        Self { mro, below }
    }

    /// The classes along the MRO of `class` alone: what an instance of exactly that class runs.
    fn along(decls: &ProjectDecls, class: &str) -> Self {
        Self {
            mro: std::iter::once(class.to_owned())
                .chain(decls.ancestors_of(class))
                .collect(),
            below: BTreeSet::new(),
        }
    }

    /// The classes whose body binds a name `wanted` admits, in the same order: a walk whose calls
    /// and property name only such names finds the same definitions among them
    /// ([`Binders::runs`]), so receivers whose other classes differ share one walk. A class
    /// among them installing a function whose name `wanted` admits binds the name it installs it
    /// under too (`key = Source.read`).
    fn binding(&self, decls: &ProjectDecls, wanted: impl Fn(&str) -> bool) -> Self {
        let installed: FxHashSet<String> = (self.mro.iter().chain(&self.below))
            .flat_map(|class| decls.installed_objects(class))
            .filter(|(_, object)| wanted(&mangling::member_name(object)))
            .map(|(name, _)| name)
            .collect();
        let binds = |class: &&String| {
            (decls.class_decl(class)).is_some_and(|d| {
                (d.body_attrs.iter()).any(|name| wanted(name) || installed.contains(&**name))
            })
        };
        Self {
            mro: self.mro.iter().filter(binds).cloned().collect(),
            below: self.below.iter().filter(binds).cloned().collect(),
        }
    }
}

/// The `self` attributes the cached property `prop` reads on the instances of `classes`: its own
/// reads, and those of the `self` methods and properties it calls. Each call runs the definition
/// the receiver's MRO finds, or one of a class below it ([`Binders::runs`]). A class gives the
/// function it defines or installs under a name (`read = Source.read`, [`Binders`]). A definition
/// of a class outside them (a sibling of the receiver) never runs there, and the summary of `prop`
/// joins its reads too. One walk serves every instance. Nothing when `prop` is along the
/// receiver's MRO and a class before it binds its name to a value, unless a subclass
/// can reinstall the getter ahead of that class.
fn reads_in<'s, 'k>(
    index: &'s ProjectIndex,
    decls: &ProjectDecls,
    sites: &SitesByCaller<'k>,
    prop: &'k FuncKey,
    classes: &InstanceClasses,
) -> FxHashSet<&'s str> {
    let InstanceClasses { mro, below } = classes;
    let binders = Binders::new(decls, mro.iter().chain(below));
    let mut origins = binders
        .classes_of(prop)
        .filter(|(class, _)| binders.asked.contains(class.as_ref()));
    let origin = origins.next();
    if origin.is_some()
        && binders
            .runs(decls, mro, |c| below.contains(c), &[prop], None)
            .is_empty()
    {
        return FxHashSet::default();
    }
    // A subclass can reinstall the getter before the mixin, even under the same name.
    let required = origin
        .as_ref()
        .filter(|_| origins.next().is_none())
        .and_then(|(class, name)| {
            mro.iter()
                .position(|m| *m == **class)
                .map(|at| (at, name.as_ref()))
        });
    let mut reads = FxHashSet::default();
    self_reads_through(
        index,
        sites,
        prop,
        |site| binders.called(decls, classes, site, required),
        |local, _| reads.extend(local.reads_self_attrs.iter().map(|r| r.attr.as_str())),
    );
    reads
}

/// The classes whose bodies give their instances each function as a method, by the function's
/// fqn: among the classes asked, those binding a name to it (`read = Source.read`,
/// [`ProjectDecls::installed_objects`]), each with that name. The class defining a method binds
/// it under its own name ([`Self::classes_of`]).
struct Binders {
    by_object: FxHashMap<String, Vec<(String, String)>>,
    asked: FxHashSet<String>,
}

impl Binders {
    fn new<'c>(decls: &ProjectDecls, classes: impl Iterator<Item = &'c String>) -> Self {
        let mut by_object: FxHashMap<String, Vec<(String, String)>> = FxHashMap::default();
        let mut asked = FxHashSet::default();
        for class in classes {
            for (name, object) in decls.installed_objects(class) {
                (by_object.entry(object).or_default()).push((class.clone(), name));
            }
            asked.insert(class.clone());
        }
        Self { by_object, asked }
    }

    /// The classes binding `method`, each with the name binding it: the class defining it, under
    /// its own name, then those installing it.
    fn classes_of<'m>(
        &'m self,
        method: &'m FuncKey,
    ) -> impl Iterator<Item = (Cow<'m, str>, Cow<'m, str>)> {
        let defining = method_class(method)
            .map(|class| (Cow::Owned(class), mangling::member_name(&method.qualname)));
        let installing = self
            .by_object
            .get(&format!("{}.{}", method.module, method.qualname));
        let installing = (installing.into_iter().flatten())
            .map(|(class, name)| (Cow::Borrowed(class.as_str()), Cow::Borrowed(name.as_str())));
        defining.into_iter().chain(installing)
    }

    /// The names a call whose callees are `callees` may look up on an instance: every callee a
    /// class asked binds is bound under the called name, by its own name or by a class installing
    /// it, so the name is one they share. A class installing a callee under another name
    /// (`unused = Source.read`) does not make it run for this call.
    fn called_names<'m>(&'m self, callees: &[&'m FuncKey]) -> Vec<Cow<'m, str>> {
        let mut shared: Option<Vec<Cow<'m, str>>> = None;
        for callee in callees {
            let bound: Vec<_> = self.classes_of(callee).collect();
            if !(bound.iter()).any(|(class, _)| self.asked.contains(class.as_ref())) {
                continue;
            }
            let names: Vec<Cow<'m, str>> = bound.into_iter().map(|(_, name)| name).collect();
            match &mut shared {
                Some(shared) => shared.retain(|name| names.contains(name)),
                None => shared = Some(names),
            }
        }
        let mut shared = shared.unwrap_or_default();
        shared.sort_unstable();
        shared.dedup();
        shared
    }

    /// A lookup through `super()` skips the caller's class and all earlier classes.
    /// A caller in a subclass outside this MRO has no known starting position here.
    fn called<'k>(
        &self,
        decls: &ProjectDecls,
        classes: &InstanceClasses,
        site: &'k CallSite,
        mut required: Option<(usize, &str)>,
    ) -> Vec<&'k FuncKey> {
        let callees: Vec<&FuncKey> = site.project_callees().iter().map(|bc| &bc.callee).collect();
        let mut mro = classes.mro.as_slice();
        if site.recv_is_super {
            let owner = method_class(&site.caller);
            let Some(at) = mro.iter().position(|c| Some(c) == owner.as_ref()) else {
                return callees
                    .into_iter()
                    .filter(|key| {
                        self.classes_of(key)
                            .any(|(c, _)| self.asked.contains(c.as_ref()))
                    })
                    .collect();
            };
            mro = &mro[at + 1..];
            required = required.and_then(|(i, name)| Some((i.checked_sub(at + 1)?, name)));
        }
        self.runs(
            decls,
            mro,
            |c| classes.below.contains(c),
            &callees,
            required,
        )
    }

    /// The callees an instance whose MRO is `mro` runs, for each name the call may look up
    /// ([`Self::called_names`]): those the first class along the MRO binding one under the name
    /// binds, which binds more than one when its body binds the name differently on different
    /// paths (a `def` on one, `read = Source.read` on another), unless a class body before it
    /// binds that name to a value (a mixin's `is_searchable = True` replaces a later base's
    /// property), which reading the name on the instance finds first; and those a class `in_below`
    /// admits binds under the name.
    fn runs<'k>(
        &self,
        decls: &ProjectDecls,
        mro: &[String],
        in_below: impl Fn(&str) -> bool,
        callees: &[&'k FuncKey],
        required: Option<(usize, &str)>,
    ) -> Vec<&'k FuncKey> {
        let mut out: Vec<&'k FuncKey> = Vec::new();
        for name in self.called_names(callees) {
            let at: Vec<Option<usize>> = (callees.iter())
                .map(|callee| {
                    (self.classes_of(callee))
                        .filter(|(_, bound)| *bound == name)
                        .filter_map(|(class, _)| mro.iter().position(|m| *m == *class))
                        .min()
                })
                .collect();
            let first = at.iter().flatten().min().copied().filter(|&first| {
                !mro[..first].iter().enumerate().any(|(i, c)| {
                    decls.class_decl(c).is_some_and(|d| {
                        d.binds_value(&name)
                            || required
                                .is_some_and(|(at, prop)| i < at && d.replaces_one_of(prop, &name))
                    })
                })
            });
            let found = (callees.iter().zip(&at))
                .filter(|(_, at)| at.is_some() && **at == first)
                .map(|(callee, _)| *callee);
            let below = callees.iter().copied().filter(|callee| {
                (self.classes_of(callee)).any(|(class, bound)| bound == name && in_below(&class))
            });
            for callee in found.chain(below) {
                if !out.contains(&callee) {
                    out.push(callee);
                }
            }
        }
        out
    }
}

/// The class `method` is defined in, as the declarations name it.
fn method_class(method: &FuncKey) -> Option<String> {
    Some(format!(
        "{}.{}",
        method.module,
        method.qualname.rsplit_once('.')?.0
    ))
}

fn reads_by_item(reader: &EffectSummary, attr: &str) -> bool {
    reader
        .item_read_self_attrs
        .as_deref()
        .is_some_and(|a| a.contains(attr))
}

#[derive(Default)]
struct HashReads<'s> {
    items: Vec<&'s Option<String>>,
    /// A caller can handle a missing key, or the lookup can return without it.
    other: Vec<&'s Option<String>>,
}

impl HashReads<'_> {
    /// A caught lookup of another key cannot observe this insertion. Return `None`
    /// when all reads name keys the writer leaves alone.
    fn only_items_at(&self, writes: &[&AttrKeyPath]) -> Option<bool> {
        let overlaps = |keys: &[&Option<String>]| {
            !keys.is_empty()
                && !disjoint_keys(keys.iter().copied(), writes.iter().map(|w| &w.const_key))
        };
        if overlaps(&self.other) {
            Some(false)
        } else {
            overlaps(&self.items).then_some(true)
        }
    }
}

/// The `self` attributes `method` reads when it runs on an instance of `receiver`: its own
/// reads, and those of the `self` methods and properties it calls, each call running the
/// definition `receiver`'s MRO finds ([`Binders::runs`]). The summary of `method` joins
/// the reads of every definition a `self` call may run, those overriding it in other subclasses
/// too.
fn self_reads_on<'s, 'k>(
    index: &'s ProjectIndex,
    decls: &ProjectDecls,
    sites: &SitesByCaller<'k>,
    method: &'k FuncKey,
    receiver: &str,
) -> FxHashMap<&'s str, HashReads<'s>> {
    let classes = InstanceClasses::along(decls, receiver);
    let binders = Binders::new(decls, classes.mro.iter());
    let mut reads: FxHashMap<&str, HashReads<'_>> = FxHashMap::default();
    self_reads_through(
        index,
        sites,
        method,
        |site| binders.called(decls, &classes, site, None),
        |local, caught| {
            for r in &local.reads_self_attrs {
                let read = reads.entry(r.attr.as_str()).or_default();
                if caught || !reads_by_item(local, &r.attr) {
                    read.other.push(&r.const_key);
                } else {
                    read.items.push(&r.const_key);
                }
            }
        },
    );
    reads
}

/// The `self` attributes `method` reads itself and through the `self` calls it makes, each call
/// site running the definitions `runs` gives it. Each method is visited once per answer to
/// whether a handler on the way to it could catch a missing key. The walk is over
/// the project index, so its budget is unmetered (`heki check` and the language server visit the
/// same methods).
fn self_reads_through<'s, 'k>(
    index: &'s ProjectIndex,
    sites: &SitesByCaller<'k>,
    method: &'k FuncKey,
    runs: impl Fn(&'k CallSite) -> Vec<&'k FuncKey>,
    mut read: impl FnMut(&'s EffectSummary, bool),
) {
    let local = |k: &'k FuncKey| {
        index
            .file_of(k)
            .and_then(|p| index.files.get(p))
            .and_then(|f| f.local_functions.get(k))
    };
    let next = |(k, caught): (&'k FuncKey, bool), out: &mut Vec<(&'k FuncKey, bool)>| {
        let handlers = local(k).and_then(|s| s.caught_self_calls.as_deref());
        let self_calls = sites.get(k).into_iter().flatten();
        for (_, site) in self_calls.filter(|(_, s)| s.recv_is_self) {
            out.extend(runs(site).into_iter().map(|target| {
                (
                    target,
                    caught || handlers.is_some_and(|calls| calls.contains(target)),
                )
            }));
        }
    };
    let visit = |(k, caught)| {
        if let Some(summary) = local(k) {
            read(summary, caught);
        }
        Visit::<()>::Expand
    };
    let budget = Budget::unmetered("MUT107 hash reads");
    reach(&budget, [(method, false)], next, visit).open_means(None);
}

/// Dunder methods Python makes class methods without a decorator.
const IMPLICIT_CLASS_METHODS: &[&str] = &["__init_subclass__", "__class_getitem__"];

/// The instances `writer` runs on never hash with `hash`, a `__hash__` of an ancestor of the
/// writer's class: a class between them defines its own `__hash__`, or `__eq__` alone, which
/// leaves its instances unhashable.
fn hashes_otherwise(decls: &ProjectDecls, writer: &Method<'_>, hash: &Method<'_>) -> bool {
    let (class, hash_class) = (writer.class(), hash.class());
    decls.ancestors_of(&class).contains(&hash_class)
        && decls.hash_owner(&class).is_some_and(|c| c != hash_class)
}

/// A stored hash value (`self._hash`, `self._hashcode`, `self.hash_value`): the hash itself, not
/// a field it is computed from.
fn is_stored_hash(attr: &str) -> bool {
    matches!(
        attr.trim_start_matches('_').to_ascii_lowercase().as_str(),
        "hash" | "hashcode" | "hash_code" | "hashvalue" | "hash_value"
    )
}

/// Filter 1 (`MUT107`) also covers the private methods the family's initialization methods
/// call by name on any receiver: `__new__` sets up the instance it allocates
/// (`self = object.__new__(cls)`, then `self.__setstate(state)`), which is no call on its own
/// `self`. The names come from the summaries (`EffectSummary::private_calls`): an initializer
/// of the family may be in another file.
fn private_methods_named_in_initializers<'m>(
    cx: &CheckContext<'_>,
    family: &[&'m Method<'_>],
) -> FxHashSet<&'m FuncKey> {
    let called: FxHashSet<&str> = family
        .iter()
        .filter(|m| INIT_METHODS.contains(&m.name()))
        .filter_map(|m| cx.index.summary(&m.key))
        .flat_map(|s| s.private_calls.iter().map(String::as_str))
        .collect();
    family
        .iter()
        .filter(|m| called.contains(m.name()))
        .map(|m| &m.key)
        .collect()
}

// ================================================================== MUT108 / MUT110 / MUT120

mod readonly_mutation;

pub use readonly_mutation::{CHAIN_RULES, ChainFacts, chain_facts};

/// `MUT108` (in-place changes of frozen dataclass / `NamedTuple` / `dataclass_transform` fields,
/// `Final` / `ReadOnly` attributes, and `ReadOnly` `TypedDict` keys), `MUT110` (`Sequence` /
/// `Mapping` / `AbstractSet` parameters handed to functions that change them), and `MUT120`
/// (read-only views changed where a type checker does not see it), through one analysis.
pub(crate) fn readonly_rules(cx: &CheckContext<'_>, out: &mut Vec<Diagnostic>) {
    readonly_mutation::run(cx, out);
}

// ==================================================================================== MUT112

mod conditional_ownership;

pub(crate) use conditional_ownership::mut112;

// ==================================================================================== MUT208

mod invalidation;

/// `MUT208`: writes to declared `invalidation` targets that some normal path leaves
/// unannounced (no call reaches one of the contract's invalidators).
pub(crate) fn mut208(
    cx: &CheckContext<'_>,
    out: &mut Vec<Diagnostic>,
) -> Result<(), RuleConfigError> {
    invalidation::run(cx, out)
}

// ==================================================================================== MUT209

pub(crate) mod walk_mirrors;

/// `MUT209` (contract): a mirror of a `walk-mirrors` contract misses a place its home reaches.
pub(crate) fn mut209(
    cx: &CheckContext<'_>,
    out: &mut Vec<Diagnostic>,
) -> Result<(), RuleConfigError> {
    walk_mirrors::run(cx, out)
}

// ==================================================================================== MUT113

mod iterated_mutation;

/// `MUT113` (opt-in): a dict, set, or deque of the instance changed while a method iterates it,
/// by another method while a generator is suspended inside the loop, or by a function the loop's
/// body calls.
pub(crate) fn mut113(cx: &CheckContext<'_>, out: &mut Vec<Diagnostic>) {
    iterated_mutation::run(cx, out);
}

// ==================================================================================== MUT106

mod iter_consumption;

/// `MUT106` (opt-in): a single-pass iterator or generator consumed a second time.
pub(crate) fn mut106(
    cx: &CheckContext<'_>,
    unit: &crate::UnitRun<'_, '_>,
    out: &mut Vec<Diagnostic>,
) {
    iter_consumption::run(cx, unit, out);
}

// ==================================================================================== MUT203

struct ReadOwnerRule<'r> {
    /// How a report names the contract ([`heki_env::contract_label`]).
    label: String,
    targets: Vec<ContractTarget>,
    /// The targets as names of symbols outside the project, by the same index.
    external: FunctionMatchers,
    allowance: Allowance,
    note: Option<&'r str>,
    /// `unresolved`: whether reads heki cannot tie to a class are reported (`MUT206`).
    unresolved: UnresolvedMode,
}

/// Where one access (a read, a call) is reported.
pub(crate) struct DelegatedReport {
    pub func: FuncKey,
    /// Hops from `func` down to the accessing function (empty: `func` accesses itself).
    pub chain: Vec<CallHop>,
    /// The callers running `func` from outside the allowed functions.
    pub entering: Entering,
}

impl DelegatedReport {
    /// The span of the report of the access at `access`: the access itself, or the call of the
    /// first hop.
    pub(crate) fn span(&self, access: Span) -> Span {
        self.chain.first().map_or(access, |hop| hop.span)
    }

    /// The file holding [`Self::span`]: `accessor`'s, or `func`'s, which makes the call of the
    /// first hop. At the access itself `func` is the code judged to make it, which need not be
    /// a summarized function (a class body whose class only a stub declares, as the module's
    /// declarations are its implementation's).
    pub(crate) fn file<'i>(
        &self,
        index: &'i heki_effect::ProjectIndex,
        accessor: &FuncKey,
    ) -> &'i Path {
        let holder = self.chain.first().map_or(accessor, |_| &self.func);
        index.file_of_owner(holder).expect("summarized")
    }
}

/// The reports of the accesses of one function, by groups of accesses that [`delegated_reports`]
/// reports at the same places (the same object parameters, allowance, and family, and one target
/// and member named): the walk runs once per group, and a report at a call site stands for the
/// sites of every access of its group, each with the member it reaches, so the work grows with
/// the accesses plus the reports, not with their product, and the report reaches what the same
/// accesses reach where they are made. The generator expressions of a function share one
/// qualname, and so one key whose every call site runs the accesses of all of them.
pub(crate) struct AccessGroups<K> {
    groups: FxHashMap<K, AccessGroup>,
}

struct AccessGroup {
    sites: SiteGroup,
    /// The reports the walk finds at the access itself, where every access of the group is
    /// reported.
    at_access: Vec<DelegatedReport>,
}

impl<K: Eq + std::hash::Hash> AccessGroups<K> {
    pub(crate) fn new() -> Self {
        Self {
            groups: FxHashMap::default(),
        }
    }

    /// Report the access at `site` of the group `key`, which reaches `reach`, whose reports `walk`
    /// finds for its first access: `add` adds a report found there, standing for `sites`.
    pub(crate) fn report<'u, R: ReportKey>(
        &mut self,
        reports: &mut MergedReports<'u, R>,
        key: K,
        (site, reach): (SiteId, Accessed<'_>),
        walk: impl FnOnce() -> Vec<DelegatedReport>,
        mut add: impl FnMut(&mut MergedReports<'u, R>, &DelegatedReport, Sites),
    ) {
        match self.groups.entry(key) {
            Entry::Occupied(group) => {
                let group = group.get();
                reports.add_to_group(group.sites, site.clone(), reach);
                for r in &group.at_access {
                    add(reports, r, Sites::One(site.clone()));
                }
            }
            Entry::Vacant(group) => {
                let sites = reports.group();
                reports.add_to_group(sites, site.clone(), reach);
                let found = walk();
                // In the walk's order: the first report of a key gives its message and chain.
                for r in &found {
                    let stands_for = if r.chain.is_empty() {
                        Sites::One(site.clone())
                    } else {
                        Sites::Group(sites)
                    };
                    add(reports, r, stands_for);
                }
                let at_access = found.into_iter().filter(|r| r.chain.is_empty()).collect();
                group.insert(AccessGroup { sites, at_access });
            }
        }
    }
}

/// The targets of every `read-owners` contract, `(contract, target)`, by the classes of their
/// families: a typed read looks up the targets of its class instead of trying each.
struct ReadTargets {
    by_class: FxHashMap<String, Vec<(usize, usize)>>,
    count: usize,
}

impl ReadTargets {
    fn new(rules: &[ReadOwnerRule<'_>]) -> Self {
        let mut by_class: FxHashMap<String, Vec<(usize, usize)>> = FxHashMap::default();
        let mut count = 0;
        for (c, rule) in rules.iter().enumerate() {
            for (k, target) in rule.targets.iter().enumerate() {
                for class in &target.classes {
                    by_class.entry(class.clone()).or_default().push((c, k));
                }
            }
            count += rule.targets.len();
        }
        Self { by_class, count }
    }

    /// The targets `read` reads ([`ContractTarget::matches_read`]), ascending.
    fn read_by(
        &self,
        rules: &[ReadOwnerRule<'_>],
        decls: &ProjectDecls,
        read: &TypedFieldReadSite,
    ) -> Vec<(usize, usize)> {
        let (class, attr) = (read.class_qualname.as_str(), read.attr.as_str());
        let named: Vec<(usize, usize)> = (self.by_class.get(class).into_iter().flatten())
            .copied()
            .filter(|&(c, k)| rules[c].targets[k].matches(class, attr))
            .collect();
        // A read through a protocol reads the targets whose families hold every class
        // implementing it, so each target is tried. The protocol test is a declarations' read
        // the language server records, made as `matches_read` makes it: only when a target is
        // not named by the class.
        let through_protocol = named.len() < self.count
            && (!read.class_object || read.implementer_class)
            && decls.protocol_declares(class, attr);
        if !through_protocol {
            return named;
        }
        let through = std::cell::OnceCell::from(true);
        (rules.iter().enumerate())
            .flat_map(|(c, rule)| (0..rule.targets.len()).map(move |k| (c, k)))
            .filter(|&(c, k)| rules[c].targets[k].matches_read_through(decls, read, &through))
            .collect()
    }
}

/// `MUT203`: reads of `read-owners` targets outside their allowed readers. Read sites are
/// local facts; a read in a private helper with project callers is reported at the call sites
/// of its outermost non-private callers, found by walking the reverse call graph.
pub(crate) fn mut203<'c>(
    cx: &CheckContext<'c>,
    out: &mut Vec<Diagnostic>,
) -> Result<(), RuleConfigError> {
    let (reads, unresolved) = (
        cx.selection.is_enabled("MUT203"),
        cx.selection.is_enabled("MUT206"),
    );
    if !reads && !unresolved || cx.config.read_owners.is_empty() {
        return Ok(());
    }
    let all_classes = project_classes(cx);
    let mut rules = Vec::new();
    let escaping = std::cell::OnceCell::new();
    for (index, rule) in cx.config.read_owners.iter().enumerate() {
        let unresolved = UnresolvedMode::named(rule.unresolved.as_deref());
        let context = "read-owners.targets";
        // The targets as `Class.attr` first, whose errors name the part of a target that is
        // wrong.
        let targets = parse_read_targets(cx, &all_classes, &rule.targets, "read-owners", context)?;
        let external = (expanded_names(&rule.targets, &targets, read_name).into_iter())
            .map(|name| FunctionMatcher::outside_names(cx.kb, name, context))
            .collect::<Result<_, _>>()?;
        rules.push(ReadOwnerRule {
            label: heki_env::contract_label(&rule.name),
            targets,
            external: FunctionMatchers::new(external, context)?,
            allowance: Allowance::new(
                &AllowanceKeys {
                    allowed: (&rule.allowed_readers, "read-owners.allowed-readers"),
                    forbidden: (&rule.forbidden_readers, "read-owners.forbidden-readers"),
                },
                Overrides::Project(cx),
            )?
            .with_attribution(attribution(rule.attribution.as_deref()))
            .with_own_receiver(allows_own_receiver(rule.own_receiver.as_deref()))
            .with_guarded_by(
                (rule.guarded_by.as_deref())
                    .map(|lock| {
                        LockSpec::new(lock, (&all_classes, cx.decls), ("read-owners", &rule.name))
                    })
                    .transpose()?,
            )
            .with_protocols(named_protocols(
                cx,
                &all_classes,
                &rule.allowed_protocols,
                "read-owners.allowed-protocols",
            )?)
            .with_escaping(escaping_for(cx, unresolved.is_strict(), &escaping))
            .with_marks(AllowanceUses::owner(
                cx.allowance_uses,
                "read-owners",
                index,
            )),
            note: rule.message.as_deref(),
            unresolved,
        });
    }
    unresolved::mut206(cx, &rules, out);
    if !reads {
        return Ok(());
    }
    let sites = cx.sites_by_caller();
    // Whether a private function hands its accesses up is asked once per run, whichever access
    // asks it: the walks up a chain of private callers pass each caller once.
    let delegations = Delegations::default();
    let read_targets = ReadTargets::new(&rules);
    let held_locks = std::cell::OnceCell::new();
    let locks = || held_locks.get_or_init(|| HeldLocks::new(cx));
    let mut reports = MergedReports::default();
    let mut inside: Vec<Vec<InsideAllowed<'_>>> = rules
        .iter()
        .map(|r| r.targets.iter().map(|_| InsideAllowed::default()).collect())
        .collect();
    for (key, s) in cx.defined_functions() {
        let reader = key.fqn();
        let mut groups = AccessGroups::new();
        for read in s
            .typed_field_read_sites
            .iter()
            .filter(|r| r.counts_for_contracts())
        {
            for (contract, k) in read_targets.read_by(&rules, cx.decls, read) {
                let rule = &rules[contract];
                let (t, inside) = (&rule.targets[k], &mut inside[contract][k]);
                // Asked for a read target only: it marks the protocol's entries.
                if (rule.allowance).allows_protocol(cx.decls, &read.class_qualname, &read.attr) {
                    continue;
                }
                // A contract naming a lock allows a read holding it, there or along the calls
                // the read is reported through. The object is the reader's `self` alike for every
                // read of a group (`obj_params`).
                let lock = rule.allowance.guarded_by();
                let through_self = read.obj_params & 1 != 0;
                if lock
                    .is_some_and(|l| locks().holds_at_read(cx, l, (key, read.span), through_self))
                {
                    continue;
                }
                let named = read_member(t, read);
                let member = format!("{}.{}", read.class_qualname, read.attr);
                let owner = cx.index.owner_at(key, read.span);
                let walk = || {
                    delegated_reports(
                        cx,
                        (&sites, &delegations),
                        (&rule.allowance, &t.classes),
                        (owner, read.obj_params, read.obj_params),
                        inside,
                    )
                };
                let add = |reports: &mut MergedReports<'c, usize>, r: &DelegatedReport, sites| {
                    if lock.is_some_and(|l| {
                        locks().holds_along(cx, l, (key, through_self), (&r.func, &r.chain))
                    }) {
                        return;
                    }
                    let made = ReadMade {
                        reader: key,
                        span: read.span,
                        kind: read.kind.describe(),
                        target: (contract, k, &t.text),
                        named: &named,
                        reach: Accessed::of_class(&member, &read.class_qualname),
                    };
                    add_read_report(cx, reports, rule, &made, r, sites);
                };
                let group = (owner, read.obj_params, contract, k, named.clone());
                let reach = Accessed::of_class(&member, &read.class_qualname);
                let site = ((reader.clone(), read.span), reach);
                groups.report(&mut reports, group, site, walk, add);
            }
        }
        // A read of a symbol outside the project or of a module's name, judged where it is made
        // as a typed read is.
        for (_, a) in cx.external_accesses(key).filter(|(_, a)| a.kind.reads()) {
            for (contract, (rule, inside)) in rules.iter().zip(&mut inside).enumerate() {
                let lock = rule.allowance.guarded_by();
                if lock.is_some_and(|l| locks().holds_at_read(cx, l, (key, a.span), false)) {
                    continue;
                }
                for k in access_hits(&rule.targets, &rule.external, a, false) {
                    let (t, inside) = (&rule.targets[k], &mut inside[k]);
                    let named = matched_name(&t.text, || a.shown());
                    let member = a.shown();
                    let owner = cx.index.owner_at(key, a.span);
                    let walk = || {
                        delegated_reports(
                            cx,
                            (&sites, &delegations),
                            (&rule.allowance, &t.classes),
                            (owner, 0, 0),
                            inside,
                        )
                    };
                    let add =
                        |reports: &mut MergedReports<'c, usize>, r: &DelegatedReport, sites| {
                            if lock.is_some_and(|l| {
                                locks().holds_along(cx, l, (key, false), (&r.func, &r.chain))
                            }) {
                                return;
                            }
                            let read = ReadMade {
                                reader: key,
                                span: a.span,
                                kind: a.kind.describe(),
                                target: (contract, k, &t.text),
                                named: &named,
                                reach: Accessed::alone(&member),
                            };
                            add_read_report(cx, reports, rule, &read, r, sites);
                        };
                    let group = (owner, 0, contract, k, named.clone());
                    let site = ((reader.clone(), a.span), Accessed::alone(&member));
                    groups.report(&mut reports, group, site, walk, add);
                }
            }
        }
    }
    reports.emit(cx, ("MUT203", "allowed readers"), out, |examples| {
        let allowances = rules.iter().map(|r| &r.allowance).enumerate();
        for (key, path, s, placed) in placed_functions(cx, allowances, |c| examples.wants(c)) {
            for (_, a) in cx.external_accesses(key) {
                for &contract in &placed {
                    let rule = &rules[contract];
                    for k in access_hits(&rule.targets, &rule.external, a, false) {
                        let t = &rule.targets[k];
                        let named = format!("`{}`", matched_name(&t.text, || a.shown()));
                        let name = Named {
                            target: &t.text,
                            named: &named,
                            rank: k,
                            contract,
                        };
                        examples.add((&contract, name), key, path);
                    }
                }
            }
            let own = s.typed_field_read_sites.iter();
            for read in own.filter(|r| r.counts_for_contracts()) {
                // Whether a protocol the read goes through declares the attribute: asked once
                // per read, when a target first asks it ([`ContractTarget::matches_read`]).
                let through = std::cell::OnceCell::new();
                for &contract in &placed {
                    let rule = &rules[contract];
                    let hits = rule.targets.iter().enumerate();
                    let hits =
                        hits.filter(|(_, t)| t.matches_read_through(cx.decls, read, &through));
                    for (k, t) in hits {
                        let named = format!("`{}`", read_member(t, read));
                        let name = Named {
                            target: &t.text,
                            named: &named,
                            rank: k,
                            contract,
                        };
                        examples.add((&contract, name), key, path);
                    }
                }
            }
        }
    });
    Ok(())
}

/// A read of a `read-owners` target made in `reader`, as its reports name it
/// ([`add_read_report`]).
struct ReadMade<'s> {
    reader: &'s FuncKey,
    span: Span,
    /// How it reads, in words (`ReadKind::describe`, `AccessKind::describe`).
    kind: &'static str,
    /// The contract, the target's place among its targets, and its text.
    target: (usize, usize, &'s str),
    /// The name the report gives the target ([`matched_name`]).
    named: &'s str,
    /// What the read reaches: the member read, as the code names it ([`Diagnostic::reached`]).
    reach: Accessed<'s>,
}

/// Add the report `r` of `read` of a target of `rule`, standing for `sites`.
fn add_read_report<'c>(
    cx: &CheckContext<'c>,
    reports: &mut MergedReports<'c, usize>,
    rule: &ReadOwnerRule<'_>,
    read: &ReadMade<'_>,
    r: &DelegatedReport,
    sites: Sites,
) {
    let file = r.file(cx.index, read.reader);
    let lock = rule.allowance.guarded_by();
    let (contract, rank, target) = read.target;
    let quoted = format!("`{}`", read.named);
    let name = Named {
        target,
        named: &quoted,
        rank,
        contract,
    };
    let message = || {
        let via = if r.chain.is_empty() {
            String::new()
        } else {
            format!(" via `{}`", read.reader.fqn())
        };
        let place = match lock {
            Some(lock) => format!("holding no `{}`, the lock of {}", lock.text, rule.label),
            None => (rule.allowance).where_text("read owners", "forbidden readers", &rule.label),
        };
        format!(
            "`{}` reads {quoted} ({}){via} {place}",
            r.func.qualname, read.kind
        )
    };
    let chain = || r.chain.clone();
    let hold = lock.map(|l| format!("hold `{}`", l.text));
    reports.add(
        file,
        &r.func,
        r.span(read.span),
        (contract, name, read.reach),
        sites,
        rule.note.or(hold.as_deref()),
        message,
        chain,
        &r.entering,
    );
}

/// The name a report of the read `read` of the target `t` gives the target ([`matched_name`]).
fn read_member(t: &ContractTarget, read: &TypedFieldReadSite) -> String {
    matched_name(&t.text, || format!("{}.{}", read.class_qualname, read.attr))
}

/// One state of the walk from an access up the reverse call graph.
struct WalkState {
    func: FuncKey,
    /// Which facts of `func` run the access: its body, or what iterating its result runs.
    facts: Facts,
    /// `func` runs the access itself: it is the accessing function, or it calls the function
    /// below (not only returns its result).
    runs_access: bool,
    /// Parameters of `func` the accessed object may be, and those the object the member is
    /// looked up on may be ([`Allowance::owns`]).
    objs: (u64, u64),
    /// A function from the accessing one up to `func` that runs the access falls under
    /// `forbidden-*` (`Allowance::in_scope`).
    in_scope: bool,
    /// The state below (towards the accessing function) and the hops from `func` down to it.
    down: Option<(usize, Vec<CallHop>)>,
}

/// Where an access in `func` (at `span`, to an object that may be its parameters `obj`) is
/// reported: at the access itself, or — for a private helper with project callers running it —
/// at every call site of each outermost non-private caller, found breadth first over
/// `(function, facts, object parameters)` states (cycle-safe) along the call sites that run
/// those facts. A function returning a generator that accesses does not run the access: the
/// walk goes on to where the object it returns is iterated. Allowed functions end a path; an
/// initializer accessing its own instance and a function that only runs inside allowed
/// contexts (MUT201's rules) are not reported. With `forbidden-*`, a report needs a forbidden
/// function running the access between the reporting function and the access (both included).
/// With `attribution = "lexical"`, the access is judged in the function holding it alone, where
/// only a class's own initialization covers what it runs. `looked_up` are the parameters of
/// `func` the object the member is looked up on may be ([`Allowance::owns`]), followed up the
/// walk as `obj` is.
pub(crate) fn delegated_reports<'k>(
    cx: &CheckContext<'_>,
    (sites, delegations): (&SitesByCaller<'_>, &Delegations),
    (allowance, family): (&Allowance, &FxHashSet<String>),
    (func, obj, looked_up): (&'k FuncKey, u64, u64),
    inside: &mut InsideAllowed<'k>,
) -> Vec<DelegatedReport> {
    if allowance.is_lexical() {
        let (judged, (judged_obj, judged_looked_up)) =
            allowance.judged_access(cx.decls, func, (obj, looked_up));
        if allowance.allows(&judged)
            || !allowance.in_scope(&judged)
            || allowance.owns(cx, &judged, family, (judged_obj, judged_looked_up))
            || judged_outside_allowed(cx, sites, allowance, family, (func, obj), inside).is_none()
        {
            return Vec::new();
        }
        return vec![DelegatedReport {
            func: judged.into_owned(),
            chain: Vec::new(),
            entering: Entering::default(),
        }];
    }
    if allowance.allows(func) {
        return Vec::new();
    }
    let in_scope = allowance.in_scope(func);
    // Whether a function reports the accesses it runs itself, with the callers running it from
    // outside the allowed functions.
    let reports_itself = |func: &FuncKey, objs: (u64, u64), in_scope: bool, first: FirstCallers| {
        if !in_scope || allowance.owns(cx, func, family, objs) {
            return None;
        }
        outside_allowed(cx, sites, allowance, family, func, objs.0, first)
    };
    // A function handed on as a value has callers heki does not see: it keeps the accesses it
    // runs, as a function without callers does.
    let escapes = allowance.escapes(func);
    if escapes || !delegations.delegates(cx.index, sites, func, Handover::ByImplementation) {
        if !in_scope || allowance.owns(cx, func, family, (obj, looked_up)) {
            return Vec::new();
        }
        let entering = escapes
            .then(Entering::default)
            .or_else(|| judged_outside_allowed(cx, sites, allowance, family, (func, obj), inside));
        return Vec::from_iter(entering.map(|entering| DelegatedReport {
            func: func.clone(),
            chain: Vec::new(),
            entering,
        }));
    }
    let facts = cx
        .index
        .summary(func)
        .map_or(Facts::Body, EffectSummary::body_facts);
    let mut states = vec![WalkState {
        func: func.clone(),
        facts,
        runs_access: true,
        objs: (obj, looked_up),
        in_scope,
        down: None,
    }];
    let mut visited: FxHashSet<(FuncKey, Facts, (u64, u64), bool)> = FxHashSet::default();
    visited.insert((func.clone(), facts, (obj, looked_up), in_scope));
    // The report at state `j` of the walk: at the access itself, or at `func`'s call site of
    // the state below, with the hops down to the access, and the callers running `func` from
    // outside the allowed functions.
    let report_at =
        |states: &[WalkState], j: usize, func: &FuncKey, mut chain: Vec<CallHop>, entering| {
            let mut j = j;
            while let Some((below, h)) = &states[j].down {
                chain.extend(h.iter().cloned());
                j = *below;
            }
            DelegatedReport {
                func: func.clone(),
                chain,
                entering,
            }
        };
    // What a caller's call sites hand over or keep is decided once per caller, whichever of its
    // sites the walk reaches (a function calling its generator expressions at many sites).
    let mut reporting: FxHashMap<_, Option<Entering>> = FxHashMap::default();
    let mut out = Vec::new();
    let mut i = 0;
    while i < states.len() {
        let (callee, facts, objs, below_in_scope) = (
            states[i].func.clone(),
            states[i].facts,
            states[i].objs,
            states[i].in_scope,
        );
        let (handing_over, keeping): (Vec<Caller<'_>>, Vec<Caller<'_>>) =
            callers_of(cx.index, sites, &callee, facts)
                .into_iter()
                .partition(|c| Handover::ByImplementation.hands_over(c));

        // Callers through a protocol declaring the method leave the accesses with the function
        // running them, also when its other callers take them over.
        let kept = FirstCallers::KeptBy(Handover::ByImplementation);
        if states[i].runs_access
            && !keeping.is_empty()
            && let Some(entering) = reports_itself(&callee, objs, below_in_scope, kept)
        {
            out.push(report_at(&states, i, &callee, Vec::new(), entering));
        }
        for c in handing_over {
            let caller_objs = (c.bc.caller_params_of(objs.0), c.bc.caller_params_of(objs.1));
            let hop = |from: &FuncKey, to: &FuncKey| CallHop {
                caller: from.clone(),
                callee: to.fqn(),
                span: c.site.span,
                path: c.path.to_path_buf(),
            };
            let hops = match c.via {
                None => vec![hop(c.caller, &callee)],
                Some(p) => vec![hop(c.caller, p), hop(p, &callee)],
            };
            if c.into == Facts::Result {
                // The function returning the object does not run the access.
                let state = (c.caller.clone(), Facts::Result, caller_objs, below_in_scope);
                if visited.insert(state) {
                    states.push(WalkState {
                        func: c.caller.clone(),
                        facts: Facts::Result,
                        runs_access: false,
                        objs: caller_objs,
                        in_scope: below_in_scope,
                        down: Some((i, hops)),
                    });
                }
                continue;
            }
            if allowance.allows(c.caller) || c.via.is_some_and(|p| allowance.allows(p)) {
                continue;
            }
            let in_scope = below_in_scope
                || allowance.in_scope(c.caller)
                || c.via.is_some_and(|p| allowance.in_scope(p));
            let escapes = allowance.escapes(c.caller);
            let delegating = !escapes
                && delegations.delegates(cx.index, sites, c.caller, Handover::ByImplementation);
            if escapes {
                if in_scope && !allowance.owns(cx, c.caller, family, caller_objs) {
                    out.push(report_at(&states, i, c.caller, hops, Entering::default()));
                }
            } else if delegating {
                if visited.insert((c.caller.clone(), c.into, caller_objs, in_scope)) {
                    states.push(WalkState {
                        func: c.caller.clone(),
                        facts: c.into,
                        runs_access: true,
                        objs: caller_objs,
                        in_scope,
                        down: Some((i, hops)),
                    });
                }
            } else if let Some(entering) = (reporting.entry((c.caller, caller_objs, in_scope)))
                .or_insert_with(|| {
                    reports_itself(c.caller, caller_objs, in_scope, FirstCallers::All)
                })
                .clone()
            {
                out.push(report_at(&states, i, c.caller, hops, entering));
            }
        }
        i += 1;
    }
    out
}

// ==================================================================================== MUT204

mod call_owners;

pub(crate) use call_owners::{
    CallTargets, FunctionMatchers, Subclasses, call_verb, called_members, group_texts, mut204,
    parse_call_targets, site_callee,
};

/// A store binding `__setattr__` or `__delattr__` after a class body, and what it does to the
/// cached-property rules ([`attr_hook_notes`]).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct AttrHookNote {
    /// The file and the byte offset of the store.
    pub path: PathBuf,
    pub start: u32,
    /// `__setattr__` or `__delattr__`.
    pub name: String,
    /// The project classes it binds the hook on for the writes of every module, with their
    /// subclasses: those of its receiver, or those a class decorator or a call hands the
    /// parameter it stores through. Empty, with `test_classes`, when none is known (the receiver
    /// may be any class object).
    pub classes: Vec<String>,
    /// The project classes it binds the hook on for the writes of test modules only: every class
    /// of a store in a test module, and a class only test modules hand over.
    pub test_classes: Vec<String>,
    /// The classes with a `@cached_property` that inherit the hook from `classes`: `MUT101` and
    /// `MUT111` drop the writes of their attributes.
    pub dropped_for: Vec<String>,
    /// The other classes with a `@cached_property` that inherit the hook from `test_classes`:
    /// `MUT101` and `MUT111` drop the writes of their attributes in test modules only.
    pub test_dropped_for: Vec<String>,
    /// The store is in a test module: only the writes of test modules see it.
    pub in_tests: bool,
}

/// The stores binding an attribute hook after a class body
/// ([`heki_effect::ProjectDecls::attr_hook_sites`]), each with the classes holding a
/// `@cached_property` whose writes `MUT101` and `MUT111` drop for it: those along whose MRO it
/// binds the hook ([`heki_effect::WriteHook::OnClass`]), split by the writers that see it there
/// ([`heki_effect::ProjectDecls::hook_site_classes`]). A store through a receiver that may be
/// any class drops none: it only keeps the writes' reports heuristic.
pub fn attr_hook_notes(index: &ProjectIndex) -> Vec<AttrHookNote> {
    let mut sites: Vec<(&Path, bool, &heki_effect::HookSite)> = (index.files.values())
        .flat_map(|f| {
            let stores = f.decls.stores_elsewhere.as_deref();
            let sites = stores.map_or(&[][..], |s| &s.hook_sites[..]);
            (sites.iter())
                .filter(|s| heki_effect::ATTR_HOOKS.contains(&s.name.as_str()))
                .map(move |s| (f.path.as_path(), f.decls.test_module, s))
        })
        .collect();
    if sites.is_empty() {
        return Vec::new();
    }
    sites.sort_by_key(|(path, _, s)| (*path, s.span.start));
    let decls = index.project_decls();
    let mut cached: Vec<String> = (index.files.values())
        .flat_map(|f| f.functions.iter())
        .filter(|(_, s)| s.is_cached_property)
        .filter_map(|(k, s)| {
            let owner = s.owner_class_qualname.as_deref()?;
            Some(decls.canonical(&format!("{}.{owner}", k.module)))
        })
        .collect();
    cached.sort();
    cached.dedup();
    let mros: Vec<(&String, Vec<String>)> = cached.iter().map(|c| (c, decls.mro_of(c))).collect();
    (sites.into_iter())
        .map(|(path, in_tests, site)| {
            let (all, tests): (Vec<_>, Vec<_>) = (decls
                .hook_site_classes(site, Asker::of(in_tests)))
            .into_iter()
            .partition(|(_, by)| *by == Asker::Production);
            let classes: Vec<String> = all.into_iter().map(|(c, _)| c).collect();
            let test_classes: Vec<String> = tests.into_iter().map(|(c, _)| c).collect();
            let inherits = |from: &[String]| -> Vec<String> {
                (mros.iter())
                    .filter(|(_, mro)| mro.iter().any(|c| from.contains(c)))
                    .map(|(c, _)| (*c).clone())
                    .collect()
            };
            let dropped_for = inherits(&classes);
            let test_dropped_for = (inherits(&test_classes).into_iter())
                .filter(|c| !dropped_for.contains(c))
                .collect();
            AttrHookNote {
                path: path.to_path_buf(),
                start: site.span.start,
                name: site.name.clone(),
                classes,
                test_classes,
                dropped_for,
                test_dropped_for,
                in_tests,
            }
        })
        .collect()
}

#[cfg(test)]
mod matcher_index_tests {
    use super::*;

    /// The index tries a function against the entries that can name it only: it finds what a
    /// scan of every entry finds.
    #[test]
    fn indexed_entries_name_what_a_scan_names() {
        let texts = [
            "pkg.store:Store.add",
            "pkg.store:*",
            "pkg.*:run",
            "pkg.store.Store.add",
            "Store.add",
            "add",
            "run",
            "Store.__run",
            "Store._Store__run",
            "pkg.store:Store.__run",
            "pkg.api_*",
            "pkg.store:Store.add{,.*}",
            "*.add",
            "pkg.store.Store",
            "pkg.store",
            "store",
            "pkg.*",
            "pkg.store.*",
            "store.*",
            "pkg.store.Store.*",
            "Store.add.*",
            "Store.__run.*",
            "Store._Store__run.*",
            "vendor.*",
            "pkg.s*.*",
            "Parser.__content",
            "Parser._Parser__content",
            "Parser.__content.*",
            "pkg.store.Parser._Parser__content.*",
            "Parser.__content.__go",
            "_Parser__content.__go",
            "__content.*",
            "__go",
            "_Parser__content__go",
            "__Deep",
            "__Deep.*",
            "_Parser__content__Deep.__go",
            "Parser.__content.__Deep.*",
        ];
        let list: Vec<FunctionMatcher> = (texts.iter())
            .map(|t| FunctionMatcher::place(t, "test").unwrap())
            .collect();
        let matchers = Matchers::new(list.clone());
        assert!(!matchers.by_module.is_empty() && !matchers.by_last.is_empty());
        assert!(!matchers.by_stem.is_empty());
        let check = |module: &str, qualname: &str| {
            let key = FuncKey {
                module: module.to_owned(),
                qualname: qualname.to_owned(),
            };
            let scanned: Vec<usize> = (list.iter().enumerate())
                .filter(|(_, m)| m.names_code(&key))
                .map(|(i, _)| i)
                .collect();
            assert_eq!(matchers.naming(&key), scanned, "{module}:{qualname}");
            assert_eq!(
                matchers.any(&key),
                !scanned.is_empty(),
                "{module}:{qualname}"
            );
        };
        for (module, qualname) in [
            ("pkg.store", "Store.add"),
            ("pkg.store", "Store.add.inner"),
            ("pkg.store", "Store.__run"),
            ("pkg.store", "Store._Store__run"),
            ("pkg.store", "Store"),
            ("pkg.jobs", "run"),
            ("pkg", "api_commit"),
            ("other", "add"),
            ("other", "Other.add"),
            ("pkg.store", "<module>"),
            ("pkg.store", "Store.add.<locals>.inner"),
            ("pkg.store.sub", "helper"),
            ("pkg.store", "Store.__run.<locals>.<lambda>"),
            ("vendor.pkg.store", "Store.add"),
        ] {
            check(module, qualname);
        }
        // A private class or method at each level, each written as in the source or mangled.
        for content in ["__content", "_Parser__content"] {
            check("pkg.store", &format!("Parser.{content}"));
            for inner in [
                "go",
                "__go",
                "_Parser__content__go",
                "__Deep.go",
                "__Deep.__go",
                "_Parser__content__Deep.__go",
                "_Parser__content__Deep._Parser__content__Deep__go",
                "<locals>.__go",
                "<locals>.__Deep.__go",
                "<locals>._Deep.__go.<locals>.<lambda>",
            ] {
                check("pkg.store", &format!("Parser.{content}.{inner}"));
            }
        }
    }
}
