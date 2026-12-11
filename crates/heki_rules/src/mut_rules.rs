//! Family 1 rules: `MUT101`, `MUT106`, `MUT107`, `MUT108`, `MUT208`, `MUT110`, `MUT112`,
//! `MUT113`, `MUT119`, `MUT120`, `MUT201`, `MUT202`, `MUT203`, `MUT204`.

use crate::allowance_uses::{AllowanceUses, OwnerMarks};
use crate::premises::{self, OpenCause, Told};
use crate::selector::{FunctionSelector, attribute_target, selected_by_entry, source_targets};
use crate::{
    CheckContext, DottedPattern, FnSites, ModuleUnit, NamePart, RuleConfigError, SitesByCaller,
    SitesBySpan, def_spellings, has_glob_syntax, last_name, module_of, qualname_spellings,
    split_last_dot,
};
use heki_ast::Span;
use heki_diagnostics::{Certainty, Diagnostic, OpenPremise, OpenRecord};
use heki_effect::exempt_marks::ExemptMark;
use heki_effect::guarded::StateKey;
use heki_effect::readonly::{
    self, Derivation, ItemPath, ProtectedReturn, ReturnOrigin, ReturnedItems,
};
use heki_effect::{
    AccessKind, ArgOrigin, Asker, AttrKeyPath, BoundCallee, CacheEvent, CacheFlow, CallHop,
    CallSite, CallTarget, Callee, Construction, ContractClass, ContractSharing, DeclKeys, Delivery,
    ELEMENTS_PATH, EffectSummary, ExternalAccess, Facts, FuncKey, ITEMS_ATTR, ProjectDecls,
    ProjectIndex, ResultCache, ReturnStep, SelfAttrWrite, Shared, SiteRole, TypeCtx,
    TypedFieldReadSite, TypedFieldWriteSite, Unresolved, Val, WriteHook, WriteKind, attr_writes,
    container_call_receiver, initializes_own_self, is_initializer, self_attr_writes,
};
use heki_env::flags;
use heki_env::modes::{
    ATTRIBUTION, FRESH_OBJECTS, OWN_RECEIVER, REFERENCES, TARGETS_CALL_EACH_OTHER,
    UNLISTED_ATTRIBUTES, UNLISTED_DICT_KEYS, UNRESOLVED, UNRESOLVED_OWNERS,
};
use heki_env::{AttributeEntry, ClassEntry, FunctionEntry, HekiConfig};
use heki_ir::walk::{
    self, Answer, Budget, FnShape, Join, ReadLog, Sparse, Use, Visit, fixpoint, reach,
};
use heki_ir::{BlockId, FnIndex, Inst, InstKind, IrFunction, PhiNode, VarId};
use heki_kb::EffectiveEcosystemKb;
use heki_semantic::{ClassInfo, SemanticModel, mangling};
use rustc_hash::{FxHashMap, FxHashSet};
use std::borrow::Cow;
use std::collections::hash_map::Entry;
use std::collections::{BTreeMap, BTreeSet};
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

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
}

impl StaleWrite<'_, '_> {
    /// Whether the write establishes the exact claim for the instances the code `asker` names
    /// may hold. Production code reaches no write of a test module's method.
    fn exact_for(&self, asker: Asker) -> bool {
        match asker {
            Asker::Tests => self.exact_in_tests,
            Asker::Production => self.exact,
        }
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
            // Filter 4: the method invalidates the cache after the write on every path.
            let invalidations: Vec<Option<CacheEvents>> = flows
                .iter()
                .map(|flow| {
                    invalidates(ms, p_name).then(|| CacheEvents::of(index, m, flow, p_name))
                })
                .collect();
            let Some(local) = local_summary(index, m) else {
                continue;
            };
            // A private helper whose every caller invalidates the property is covered.
            let covered_by_callers = is_private(m.name())
                && index.reverse_call_graph.get(&m.key).is_some_and(|callers| {
                    !callers.is_empty()
                        && callers
                            .iter()
                            .all(|c| index.summary(c).is_some_and(|cs| invalidates(cs, p_name)))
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
                let first = flows.iter().zip(&invalidations).enumerate().find_map(
                    |(fi, (flow, points))| {
                        // Filter 2: memo / cache dictionaries, and stores of keys found
                        // missing where the getter reads the attribute by item alone.
                        let by_item = ps
                            .item_read_self_attrs
                            .as_deref()
                            .is_some_and(|items| items.contains(attr));
                        let mut own: Vec<&SelfAttrWrite> = flow
                            .writes_of(attr)
                            .filter(|w| !w.keeps_read_value(attr, by_item))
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
                        if let Some(points) = points {
                            own.retain(|w| !points.cover(flow, w.block, w.index));
                        }
                        own.first().map(|w| (fi, *w))
                    },
                );
                let Some((fi, write)) = first else {
                    continue;
                };
                // Filter 3: disjoint constant dict keys.
                if disjoint_keys(
                    read_keys.iter().copied(),
                    writes.iter().map(|w| &w.const_key),
                ) {
                    continue;
                }
                let kept = kept[fi].get_or_insert_with(|| {
                    let calls = calls.get_or_init(|| kept_values::calls_by_span(index, m));
                    kept_values::KeptAfterWrites::of(index, calls, &flows[fi], p_name)
                });
                let established = |asker| {
                    kept_values::established(
                        index, decls, kb, &m.key, p_name, attr, write, kept, asker,
                    )
                };
                let asker = kept_values::asker_of(decls, &m.key);
                let exact = established(asker);
                let exact_in_tests = match asker {
                    Asker::Tests => exact,
                    Asker::Production => established(Asker::Tests),
                };
                found(StaleWrite {
                    prop: p,
                    writer: m,
                    attr,
                    span: write.span,
                    rebinds: write.rebinds,
                    exact,
                    exact_in_tests,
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
    let reads = if report_reads {
        stale_reads::CachedReads::of(cx)
    } else {
        stale_reads::CachedReads::default()
    };
    let read_classes = reads.property_classes();
    let sites = std::cell::OnceCell::new();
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
                    }
                }
                if read {
                    stale.entry(&w.prop.key).or_default().push(w);
                }
            },
        );
    }
    if report_reads {
        reads.report(cx, &stale, out);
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
    /// The write is exact for the instances test code may hold (the tier of a reader in test
    /// code).
    pub exact_in_tests: bool,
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

/// Where a method invalidates the cached property `prop` of its own instance, and where it reads
/// it (computing the value again): instructions as `(block, index)`.
struct CacheEvents {
    /// `del self.prop`, removing `"prop"` from `self.__dict__` (`pop`, `del`, `clear`), and calls
    /// on `self` of methods whose summary invalidates it.
    invalidations: FxHashSet<(BlockId, u32)>,
    /// `self.prop`, and calls on `self` of methods whose summary reads it.
    reads: FxHashSet<(BlockId, u32)>,
    /// Per block, whether every normal path from its start to a return passes an invalidation.
    covered: Vec<bool>,
    /// Per block, whether every path from the entry to its start passes an invalidation with no
    /// read of the property after it.
    absent: Vec<bool>,
    /// Per block, whether the property's entry is gone whenever the block is entered
    /// ([`heki_effect::FlowBlock::removed_on_entry`]).
    removed_on_entry: Vec<bool>,
}

/// The last of a block's events that invalidates the property or reads it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum LastEvent {
    Invalidates,
    Reads,
}

impl CacheEvents {
    fn of(index: &ProjectIndex, m: &Method<'_>, flow: &CacheFlow, prop: &str) -> Self {
        let file = index.files.get(m.path);
        // What the `self` calls at `span` do to the property: `(invalidate, read)`.
        let self_call = |span: Span| {
            let callees = file
                .into_iter()
                .flat_map(|file| &file.call_sites)
                .filter(|site| site.span == span && site.caller == m.key && site.recv_is_self)
                .flat_map(|site| site.project_callees())
                .filter_map(|bc| index.summary(&bc.callee));
            callees.fold((false, false), |(inv, read), s| {
                (
                    inv || invalidates(s, prop),
                    read || s.reads_self_attrs.iter().any(|r| r.attr == prop),
                )
            })
        };
        let mut out = Self {
            invalidations: FxHashSet::default(),
            reads: FxHashSet::default(),
            covered: Vec::new(),
            absent: Vec::new(),
            removed_on_entry: (flow.blocks.iter())
                .map(|b| b.removed_on_entry.iter().any(|n| flow.name(*n) == prop))
                .collect(),
        };
        for (b, block) in flow.blocks.iter().enumerate() {
            let b = BlockId(u32::try_from(b).unwrap_or(u32::MAX));
            for &(index, event) in &block.events {
                let (invalidates, reads) = match event {
                    CacheEvent::DeleteAttr(name) | CacheEvent::RemoveEntry(name) => {
                        (flow.name(name) == prop, false)
                    }
                    CacheEvent::LoadAttr(name) => (false, flow.name(name) == prop),
                    CacheEvent::ClearDict => (true, false),
                    CacheEvent::SelfCall(span) => self_call(span),
                    // Points that may remove the value are no invalidation the code states.
                    CacheEvent::MayRemove(_) | CacheEvent::MayRemoveAny | CacheEvent::Calls(_) => {
                        (false, false)
                    }
                };
                if invalidates {
                    out.invalidations.insert((b, index));
                } else if reads {
                    out.reads.insert((b, index));
                }
            }
        }
        let budget = Budget::unmetered("mut_rules::CacheEvents");
        // Open: every write is covered, and none is reported.
        let n = flow.blocks.len();
        out.covered = out.covered(flow, &budget).open_means(vec![true; n]);
        out.absent = out.absent(flow, &budget).open_means(vec![true; n]);
        out
    }

    /// The last event of `b` (before instruction `upto`) that invalidates the property or reads
    /// it.
    fn last_event(&self, flow: &CacheFlow, b: BlockId, upto: Option<u32>) -> Option<LastEvent> {
        let events = flow.blocks[b.0 as usize].events.iter().map(|(i, _)| *i);
        (events.filter(|i| upto.is_none_or(|u| *i < u)))
            .filter_map(|i| {
                if self.invalidations.contains(&(b, i)) {
                    Some(LastEvent::Invalidates)
                } else {
                    self.reads.contains(&(b, i)).then_some(LastEvent::Reads)
                }
            })
            .next_back()
            .or_else(|| self.removed_on_entry[b.0 as usize].then_some(LastEvent::Invalidates))
    }

    /// [`Self::covered`] of every block. A block is not covered when it invalidates nothing and
    /// returns, or has a successor not covered: the blocks a return reaches backward through
    /// blocks that invalidate nothing.
    fn covered(&self, flow: &CacheFlow, budget: &Budget) -> Answer<Vec<bool>> {
        let n = flow.blocks.len();
        let block = |i: usize| BlockId(u32::try_from(i).unwrap_or(u32::MAX));
        let invalidates: Vec<bool> = (0..n)
            .map(|i| {
                flow.blocks[i]
                    .events
                    .iter()
                    .any(|(k, _)| self.invalidations.contains(&(block(i), *k)))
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
            out.extend(preds[i].iter().filter(|p| !invalidates[**p]));
        };
        reach(budget, returns, back, |i| {
            covered[i] = false;
            Visit::<()>::Expand
        })
        .map(|_| covered)
    }

    /// [`Self::absent`] of every block. The value is present at the start of the entry, of a
    /// handler (an exception may come from anywhere), and of a successor of a block reading it
    /// last, and present on through blocks that neither invalidate nor read it; a block no path
    /// enters keeps it absent.
    fn absent(&self, flow: &CacheFlow, budget: &Budget) -> Answer<Vec<bool>> {
        let n = flow.blocks.len();
        let block = |i: usize| BlockId(u32::try_from(i).unwrap_or(u32::MAX));
        let reachable = reachable_blocks(flow);
        let last: Vec<Option<LastEvent>> = (0..n)
            .map(|i| self.last_event(flow, block(i), None))
            .collect();
        let mut starts: Vec<usize> = vec![0];
        for (i, b) in flow.blocks.iter().enumerate() {
            starts.extend(b.exc_target.map(|h| h.0 as usize));
            if last[i] == Some(LastEvent::Reads) {
                starts.extend(b.succs.iter().map(|s| s.0 as usize));
            }
        }
        starts.retain(|i| reachable.get(*i).copied().unwrap_or(false));
        let mut absent = vec![true; n];
        let on = |i: usize, out: &mut Vec<usize>| {
            if last[i].is_none() {
                out.extend(flow.blocks[i].succs.iter().map(|s| s.0 as usize));
            }
        };
        reach(budget, starts, on, |i| {
            absent[i] = false;
            Visit::<()>::Expand
        })
        .map(|_| absent)
    }

    /// Whether the write at instruction `index` of `block` leaves no stale value behind on any
    /// normal path: the property is invalidated on every path after it, or its value is gone
    /// on every path to it (invalidated, and not read again since).
    fn cover(&self, flow: &CacheFlow, block: BlockId, index: u32) -> bool {
        self.invalidated_after(flow, block, index) || self.absent_before(flow, block, index)
    }

    /// Every normal path from just after the instruction to a return passes an invalidation.
    /// Raising paths carry no obligation (as for `MUT208`), and a loop that never returns adds
    /// none.
    fn invalidated_after(&self, flow: &CacheFlow, block: BlockId, index: u32) -> bool {
        let b = &flow.blocks[block.0 as usize];
        let later = b.events.iter().map(|(i, _)| *i).filter(|i| *i > index);
        later
            .into_iter()
            .any(|i| self.invalidations.contains(&(block, i)))
            || (!b.returns && b.succs.iter().all(|s| self.covered[s.0 as usize]))
    }

    /// Every path from the entry to the instruction passes an invalidation with no read of the
    /// property after it: the cached value is gone when the write happens. A block an exception
    /// enters may hold any value, and a block no path enters keeps its first value.
    fn absent_before(&self, flow: &CacheFlow, block: BlockId, index: u32) -> bool {
        match self.last_event(flow, block, Some(index)) {
            Some(last) => last == LastEvent::Invalidates,
            None => self.absent[block.0 as usize],
        }
    }
}

/// The blocks of a method a path from its entry enters, through normal and exception edges.
fn reachable_blocks(flow: &CacheFlow) -> Vec<bool> {
    let mut reachable = vec![false; flow.blocks.len()];
    let mut stack = vec![BlockId(0)];
    while let Some(b) = stack.pop() {
        let i = b.0 as usize;
        if i >= reachable.len() || reachable[i] {
            continue;
        }
        reachable[i] = true;
        let block = &flow.blocks[i];
        stack.extend(block.succs.iter().copied().chain(block.exc_target));
    }
    reachable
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
/// ([`crate::unmatched::ambiguous_entry`]).
pub(crate) fn namespace_form(text: &str, is_module: impl Fn(&str) -> bool) -> Option<String> {
    if split_item(text).is_some() || text.ends_with(ITEMS_ATTR) {
        return None;
    }
    // A glob module part has no dotted spelling yet (`pkg.*:REGISTRY`): it stays as written.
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
    /// The text of the member pattern the target names (`_cache`, `_*`), when it names one.
    pub(crate) fn attr_text(&self) -> Option<&str> {
        self.attr.as_ref().map(|a| a.pattern.name.text())
    }

    /// A target selecting nothing: a selector table naming its member or key through a string
    /// constant heki cannot read. Its member is a name no attribute has, and a `keyed` table's
    /// key one no entry has, so a list taking no key still rejects the table. It keeps the
    /// table's `exclude` entries, which select nothing more but are checked as any target's
    /// ([`parse_read_targets`] rejects a keyed one at any depth).
    pub(crate) fn selecting_nothing(
        text: String,
        keyed: bool,
        exclude: Vec<ContractTarget>,
    ) -> Self {
        let none = FxHashSet::default();
        Self::members(
            text,
            (
                FxHashSet::default(),
                MemberPattern::literal(TABLE_TEXT, &none, &[]),
            ),
            keyed.then(|| TABLE_TEXT.to_owned()),
            exclude,
        )
    }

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
        }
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
    fn first_keyed(&self) -> Option<&ContractTarget> {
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
    /// class, and `MUT201` reports a caller handing the write an instance of the family.
    pub(crate) fn may_write_unresolved(
        &self,
        what: &Unresolved,
        family: impl FnOnce(&str) -> Membership,
    ) -> bool {
        match what {
            Unresolved::Receiver(attr) => {
                self.matches_on_unknown(attr, || family(attr)) == Membership::Has
            }
            Unresolved::Name(class) | Unresolved::Existing(class) => {
                !self.names_items() && self.classes.contains(class)
            }
            // A write of a computed name on an object of unknown class is one of the target only
            // when some class may hold it: a namespace target names any object's, and a target
            // whose classes are none (a table naming its member through a constant heki cannot
            // read, or a class pattern matching no class) is no project object's.
            Unresolved::Anything => {
                !self.names_items() && (self.namespace.is_some() || !self.classes.is_empty())
            }
            // Any name of the module: a namespace target naming a name of it.
            Unresolved::Module(module) => self.names_names_of(module),
            // A name of a module heki does not name: a namespace target naming the name, or any
            // namespace target for a name heki cannot read.
            Unresolved::AnyModule(name) => {
                self.namespace.is_some() && name.as_deref().is_none_or(|n| self.matches_attr(n))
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
    /// has of `attr`).
    pub(crate) fn matches_on_unknown(
        &self,
        attr: &str,
        family: impl FnOnce() -> Membership,
    ) -> Membership {
        (self.attr.as_ref()).map_or(Membership::Lacks, |pattern| {
            pattern.matches_on_unknown(attr, family)
        })
    }

    /// What the class family has of the names the target's glob may name on an object of
    /// unknown class ([`GlobNames`]). `None` when its member is no glob, whose matches there take
    /// nothing of the family ([`Self::matches_on_unknown`]).
    pub(crate) fn glob_names(
        &self,
        members: &ClassMembers<'_>,
        decls: &ProjectDecls,
    ) -> Option<GlobNames> {
        let pattern = self.attr.as_ref().filter(|p| p.is_glob())?;
        let family = members.of_family(decls, self.classes.iter().map(String::as_str));
        Some(family.named_by(pattern))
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
    /// The text of a string constant, compared with the whole name: a pattern otherwise also
    /// matches a dot-separated suffix of it.
    whole: bool,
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
            whole: false,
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
            whole: false,
            holders: Some(written_names(classes, all)),
        })
    }

    /// The member named `name` as a whole, held by the classes `classes` (fqns) of `all`: the
    /// text of a string constant, whose glob characters, dots and colons are part of the name.
    pub(crate) fn literal(name: &str, classes: &FxHashSet<String>, all: &[ContractClass]) -> Self {
        Self::literal_held(name, written_names(classes, all))
    }

    /// [`Self::literal`], with the names its classes are written with (`holders`) found by the
    /// caller.
    pub(crate) fn literal_held(name: &str, holders: FxHashSet<String>) -> Self {
        let name = NamePart {
            text: name.to_owned(),
            glob: None,
        };
        Self {
            pattern: DottedPattern { module: None, name },
            whole: true,
            holders: Some(holders),
        }
    }

    pub(crate) fn matches(&self, attr: &str) -> bool {
        let named = |name: &str| match self.whole {
            true => name == self.pattern.name().text(),
            false => self.pattern.matches(name),
        };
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
        let mut names = FxHashSet::default();
        let mut any = false;
        let mut seen: FxHashSet<String> = FxHashSet::default();
        for class in family {
            for c in std::iter::once(class.to_owned()).chain(decls.ancestors_of(class)) {
                if !seen.insert(c.clone()) {
                    continue;
                }
                any |= self.computed.contains(c.as_str()) || decls.adds_unnamed_attrs(&c);
                names.extend(self.own_names(decls, &c));
            }
        }
        FamilyMembers { names, any }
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
/// ([`ClassMembers::of_family`]).
pub(crate) struct FamilyMembers<'a> {
    names: FxHashSet<&'a str>,
    /// Some class of the family may have any member.
    any: bool,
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
}

impl GlobNames {
    /// What the family has of the member `attr` ([`FamilyMembers::membership`]).
    pub(crate) fn membership(&self, attr: &str) -> Membership {
        membership_of(|name| self.names.contains(name), self.any, attr)
    }
}

/// The member names of the project's classes, each with the classes having it as they declare
/// it or the code writes it on their objects ([`ClassMembers::own_names`]): whether a name a
/// contract names is one objects of classes it does not cover carry too, so that an access of
/// the name on an object of unknown class may be one of theirs (`unresolved = "unique"`, and the
/// contracts `heki recommend` proposes). A protocol has no objects of its own and a
/// `TypedDict`'s keys are items, so neither has any.
pub(crate) struct MemberNames<'d> {
    classes: FxHashMap<&'d str, Vec<String>>,
}

impl<'d> MemberNames<'d> {
    pub(crate) fn new(
        index: &ProjectIndex,
        decls: &'d ProjectDecls,
        members: &ClassMembers<'d>,
    ) -> Self {
        // A module with a stub and an implementation declares its classes in both.
        let all: BTreeSet<String> = (index.files.values())
            .flat_map(|f| (f.decls.classes.keys()).map(move |q| format!("{}.{q}", f.module_name)))
            .collect();
        let mut classes: FxHashMap<&'d str, Vec<String>> = FxHashMap::default();
        for class in all {
            if decls.is_protocol(&class) || decls.is_typed_dict(&class) {
                continue;
            }
            let mut names = members.own_names(decls, &class);
            names.sort_unstable();
            names.dedup();
            for name in names {
                classes.entry(name).or_default().push(class.clone());
            }
        }
        Self { classes }
    }

    /// Whether a project class that `in_family` does not take (by fqn) has `name` too.
    pub(crate) fn others_have(&self, name: &str, in_family: impl Fn(&str) -> bool) -> bool {
        (self.classes.get(name)).is_some_and(|classes| classes.iter().any(|c| !in_family(c)))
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
pub(crate) fn write_hits<'s, 't>(
    decls: &ProjectDecls,
    function: &FuncKey,
    targets: &'t [ContractTarget],
    site: &'s TypedFieldWriteSite,
) -> (
    Cow<'s, TypedFieldWriteSite>,
    Vec<(usize, &'t ContractTarget)>,
) {
    match attributed(decls, function, site) {
        Some(site) => {
            let hits = target_hits(targets, &site);
            (site, hits)
        }
        None => (Cow::Borrowed(site), Vec::new()),
    }
}

/// The targets a write the ownership attribution already charged ([`attributed`]) hits
/// ([`write_hits`]).
fn target_hits<'t>(
    targets: &'t [ContractTarget],
    site: &TypedFieldWriteSite,
) -> Vec<(usize, &'t ContractTarget)> {
    let hits: Vec<(usize, &ContractTarget)> = targets
        .iter()
        .enumerate()
        .filter(|(_, t)| t.matches_write(site) && (t.key.is_some() || !site.passed))
        .collect();
    if hits.iter().any(|(_, t)| t.key.is_some()) {
        hits.into_iter().filter(|(_, t)| t.key.is_some()).collect()
    } else {
        hits
    }
}

/// The write the ownership attribution charges `site` to. A property is no attribute. Where a
/// function changes in place what a property returns, its summary already charges the attribute
/// of `self` the getter hands out, wherever every read runs that getter; a site that still names
/// the property is a write heki cannot tie to an attribute (an abstract getter, a computed
/// value, a generator, a read some class answers otherwise), which no target and no inventory
/// takes (`None`). A helper that never sees the class records the attribute path alone, and its
/// caller ties it to the class it hands over: there the attribute the getter hands out
/// ([`ProjectDecls::property_hands_out`]) is the one written, or none. The site itself stays for
/// every other rule (`MUT120` judges the property). Rebinding a property runs its setter, whose
/// own writes are recorded where it runs, and a helper's write on a property with a setter may
/// be such a rebinding: both stay the property's. The getters are those the code of `function`
/// may run ([`kept_values::asker_of`]): a test subclass overriding the property changes no
/// production write.
pub(crate) fn attributed<'s>(
    decls: &ProjectDecls,
    function: &FuncKey,
    site: &'s TypedFieldWriteSite,
) -> Option<Cow<'s, TypedFieldWriteSite>> {
    let read = (!site.kind.rebinds())
        .then(|| {
            let asker = kept_values::asker_of(decls, function);
            decls.property_hands_out(&site.class_qualname, &site.attr, asker)
        })
        .flatten();
    let Some((getter, handed)) = read else {
        return Some(Cow::Borrowed(site));
    };
    let helper = site.kind.through_helper();
    if helper && !getter.is_property {
        return Some(Cow::Borrowed(site));
    }
    let handed = handed.filter(|_| helper)?;
    Some(Cow::Owned(TypedFieldWriteSite {
        attr: handed.to_owned(),
        ..site.clone()
    }))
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
            named: Mutex::default(),
        }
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
            let found: Arc<[usize]> = match pattern.name().literal_last() {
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
            AttributeEntry::Table(table) if table.source.is_some() => {
                let rows = source_targets(cx, all, (entry.text(), table), (section, context));
                out.extend(rows?);
                continue;
            }
            AttributeEntry::Table(table) => {
                let target = attribute_target(cx, all, (entry.text(), table), (section, context));
                out.push(target?);
                continue;
            }
        };
        // A key is any text: only the name holding it may name a receiver.
        if !matches!(any_receiver_member(named_part(t), context), Ok(None)) {
            return Err(RuleConfigError::AnyReceiver {
                target: t.clone(),
                context,
            });
        }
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
                whole: false,
                holders: Some(holders.clone()),
            }),
            key,
            classes: classes.clone(),
            namespace: None,
            exclude: Vec::new(),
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

/// Whether an entry names the project function `key` as a method of the class family it names
/// with `include-overrides` ([`FunctionMatcher::overrides_in`]).
pub(crate) fn overrides_in(
    entries: &[FunctionMatcher],
    project: &ProjectDecls,
    key: &FuncKey,
) -> bool {
    entries.iter().any(|p| p.overrides_in(project, key))
}

/// The matchers of the entries `texts` of a key naming places ([`FunctionMatcher::place`]).
pub(crate) fn places(
    entries: &[FunctionEntry],
    context: &'static str,
    overrides: Overrides<'_, '_>,
) -> Result<Vec<FunctionMatcher>, RuleConfigError> {
    (entries.iter())
        .map(|e| FunctionMatcher::entry(e, context, overrides, false))
        .collect()
}

/// The functions a contract lets touch its targets: `allowed-*` patterns (matched against the
/// fqn and the qualname) and `exempt-methods` (a plain name matches the last qualname
/// component; an entry with a dot or a glob is a pattern like `allowed-*`). `forbidden-*`
/// patterns (matched like `allowed-*`) narrow where the contract applies: when set, only
/// accesses by them are reported, and the allowed functions stay exceptions inside them.
#[derive(Debug, Default, Clone, PartialEq)]
pub(crate) struct Allowance {
    allowed: Matchers,
    exempt_names: FxHashSet<String>,
    /// `exempt-methods` entries with a dot or a glob.
    exempt_patterns: Matchers,
    /// Each `exempt-methods` entry in list order: a name of `exempt_names`, or the place of
    /// its pattern in `exempt_patterns`.
    exempt_entries: Vec<ExemptEntry>,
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
    /// The project protocols `allowed-protocols` names, with their subclasses unless
    /// `protocol-subclasses = false` ([`Self::allows_protocol`]).
    protocols: FxHashSet<String>,
    /// The protocols of each `allowed-protocols` entry, in list order.
    protocol_entries: Vec<FxHashSet<String>>,
    /// `exempt-decorators`, in list order: a function carrying one of them (with a reason
    /// where the entry asks for one) is allowed like an `allowed-*` function.
    decorators: Vec<heki_env::ExemptDecorator>,
    /// The listed decorators each project function carries ([`CheckContext::decorated_functions`]);
    /// `None` while `decorators` is empty.
    decorated: Option<DecoratedFunctions>,
    /// Where an access an entry allows is marked (`unused-allowances`).
    marks: OwnerMarks,
    /// With `unresolved = "report"`: the functions some code hands on as values
    /// ([`CheckContext::escaping_functions`]), which have callers heki does not see. Each judges
    /// its accesses itself, as if it had no callers ([`delegated_reports`]).
    escaping: Option<Arc<FxHashSet<FuncKey>>>,
}

/// The entries of an `allowed-*`, `forbidden-*`, or `exempt-methods` key of an [`Allowance`], in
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
    /// The other entries.
    rest: Vec<usize>,
}

/// Where [`Matchers`] files an entry.
enum MatcherKey<'m> {
    Module(&'m str),
    Last(&'m str),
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
                MatcherKey::Any => out.rest.push(position),
            }
        }
        out.list = list;
        out
    }

    /// The positions of the entries that can name `key` (some more than once), the others never
    /// naming it ([`FunctionMatcher::encloses`]): a literal entry names the function by its last
    /// name, a function or class holding it by a name of its qualname, its module by the last
    /// name of the module.
    fn candidates(&self, key: &FuncKey) -> Vec<usize> {
        let mut out: Vec<usize> = (self.by_module.get(&key.module).into_iter().flatten())
            .copied()
            .collect();
        if !self.by_last.is_empty() {
            let module_last = key.module.rsplit('.').next().unwrap_or(&key.module);
            let mut add = |name: &str| out.extend(self.by_last.get(name).into_iter().flatten());
            add(module_last);
            for qualname in qualname_spellings(&key.qualname).take(2) {
                qualname.split('.').for_each(&mut add);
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

/// An `exempt-methods` entry of an [`Allowance`].
#[derive(Debug, Clone, PartialEq)]
enum ExemptEntry {
    Name(String),
    Pattern(usize),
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
        (self.matchers.matching(key).iter()).any(|&i| {
            self.matchers.guards(i)
                && self
                    .only
                    .as_ref()
                    .is_none_or(|o| o.binary_search(&i).is_ok())
        })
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
    /// The class families of `Class.method`: two for a text ending in `.*` ([`Self::place`]).
    method: Vec<MethodFamily<FxHashSet<String>>>,
    /// With `include-overrides` in a declared contract the summaries read, the methods of
    /// `Class.method` in the subclasses of what the class part names, told by the bases of a
    /// method's class: the summaries are built before the project's classes are listed
    /// ([`Self::overrides_in`]).
    by_bases: Vec<MethodFamily<DottedPattern>>,
    /// `<external>.<name>`: the last name of the symbols outside the project the text names,
    /// whatever module or class holds them ([`Self::names_external`]).
    outside: Option<DottedPattern>,
    /// The functions the text names are part of the operation a `call-owners` contract guards,
    /// and may call its targets ([`GuardedTargets`]); not for a target naming every callee
    /// (`*(module="pkg.*")`), which names calls, not functions.
    guards: bool,
    /// A selector table's functions, in place of what the text names: `whole` is then
    /// [`TABLE_TEXT`], which names no definition.
    table: Option<TableMatch>,
}

/// The functions a selector table of a list of functions selects ([`FunctionSelector`]).
#[derive(Debug, Clone, PartialEq)]
enum TableMatch {
    /// Listed against the project's functions when the contract is parsed.
    Listed(Arc<FxHashSet<FuncKey>>),
    /// Judged per function by the declarations ([`FunctionMatcher::overrides_in`]): the
    /// summaries are built before the project's functions are listed.
    ByDecls(Arc<FunctionSelector>),
    /// Without the project: it names nothing.
    Unknown,
}

/// The methods a `Class.method` text names in the subclasses of what its class part names: the
/// overrides of a call target, or of a place or callee entry with `include-overrides`.
/// `classes`: the classes the class part names and their subclasses (fqn), or the class part.
#[derive(Debug, Clone, PartialEq)]
struct MethodFamily<C> {
    classes: C,
    name: DottedPattern,
    /// The scopes nested in the methods count too (a key covering nested scopes, a text ending
    /// in [`NESTED_SCOPES`]).
    nested: bool,
}

/// What the matcher of a selector table holds as its whole text: a name no definition has.
const TABLE_TEXT: &str = "<selector-table>";

/// The name outside the project a write target names, by its name without its item key; a
/// selector table names members of project classes only ([`TABLE_TEXT`]).
fn external_name(target: &AttributeEntry) -> &str {
    target.pattern().map_or(TABLE_TEXT, named_part)
}

/// `name` of the entry of `entries` each of `targets` comes from, one for each target
/// [`parse_targets`] gives for them: a source table gives one target for each member and key
/// its rows name, each holding the entry's text as every target does.
fn expanded_names<'e>(
    entries: &'e [AttributeEntry],
    targets: &[ContractTarget],
    name: fn(&AttributeEntry) -> &str,
) -> Vec<&'e str> {
    let by_text: FxHashMap<&str, &str> = entries.iter().map(|e| (e.text(), name(e))).collect();
    (targets.iter()).map(|t| by_text[t.text.as_str()]).collect()
}

/// The suffix of an entry that also names the scopes nested in what it names (`m:f{,.*}`).
const NESTED_SCOPES: &str = "{,.*}";

/// What an entry of a key naming places or callees (`allowed-*`, `scopes`, ...) takes the
/// overrides of its methods from with `include-overrides` ([`FunctionMatcher::place`]).
#[derive(Clone, Copy)]
pub(crate) enum Overrides<'a, 'c> {
    /// `include-overrides` is off, and the project is not known: a selector table names
    /// nothing.
    Off,
    /// `include-overrides` is off: the project lists the functions a selector table selects.
    Project(&'a CheckContext<'c>),
    /// The project classes, whose subclasses the declarations list.
    Listed(&'a CheckContext<'c>, &'a ContractClasses),
    /// The bases of the class of each method ([`FunctionMatcher::overrides_in`]), with
    /// `include-overrides` (`methods`) or without it: the declarations judge a selector table
    /// per function either way.
    ByBases {
        methods: bool,
        sources: &'a std::collections::BTreeMap<String, heki_env::SourceTable>,
    },
}

impl<'a, 'c> Overrides<'a, 'c> {
    /// [`Self::Listed`] when `include-overrides` is `true`.
    pub(crate) fn of(
        include: Option<bool>,
        cx: &'a CheckContext<'c>,
        all: &'a ContractClasses,
    ) -> Self {
        if include.unwrap_or(flags::INCLUDE_OVERRIDES) {
            Self::Listed(cx, all)
        } else {
            Self::Project(cx)
        }
    }

    /// [`Self::ByBases`], naming the overrides of methods when `include-overrides` is `true`.
    pub(crate) fn by_bases(
        include: Option<bool>,
        sources: &'a std::collections::BTreeMap<String, heki_env::SourceTable>,
    ) -> Self {
        Self::ByBases {
            methods: include.unwrap_or(flags::INCLUDE_OVERRIDES),
            sources,
        }
    }
}

/// The holder standing for every module and class outside the project (`<external>._*`).
pub(crate) const EXTERNAL: &str = "<external>";

/// The holder standing for any receiver of a call written as an attribute call
/// (`<any>.split("#")`): the call target names the calls of that attribute at their sites,
/// whatever heki binds them to.
pub(crate) const ANY_RECEIVER: &str = "<any>";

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

    /// The matcher of the functions the target names, by its text without the argument list
    /// ([`split_arguments`]): a pattern names what [`FunctionMatcher::new`] names, a selected
    /// function itself only.
    pub(crate) fn matcher(
        &self,
        cx: &CheckContext<'_>,
        all_classes: &ContractClasses,
        context: &'static str,
    ) -> Result<FunctionMatcher, RuleConfigError> {
        let (name, _) = split_arguments(&self.text, context)?;
        if self.selected {
            FunctionMatcher::named(name, context)
        } else {
            FunctionMatcher::new(cx, all_classes, name, context)
        }
    }
}

impl CallTargetText {
    /// The matcher of the functions the target defines, for the definitions a contract holds
    /// and the roles they play. A target naming every callee by its arguments
    /// (`*(module="pkg.*")`) names no definition, so it has none.
    pub(crate) fn definition_matcher(
        &self,
        cx: &CheckContext<'_>,
        all_classes: &ContractClasses,
        context: &'static str,
    ) -> Result<Option<FunctionMatcher>, RuleConfigError> {
        if names_every_callee(&self.text) {
            return Ok(None);
        }
        self.matcher(cx, all_classes, context).map(Some)
    }
}

/// The targets of `call-owners` entries: a pattern as written, and for a selector table each
/// function it selects, which names that function and nothing else ([`CallTargetText`]). The
/// rules and the contract roles read targets from here alone.
pub(crate) fn call_owner_targets(
    cx: &CheckContext<'_>,
    entries: &[FunctionEntry],
    context: &'static str,
) -> Result<Vec<CallTargetText>, RuleConfigError> {
    let all: Vec<&FuncKey> = (cx.index.files.values())
        .flat_map(|f| f.local_functions.keys())
        .collect();
    let mut texts = Vec::new();
    for entry in entries {
        let FunctionEntry::Table(table) = entry else {
            texts.push(CallTargetText::pattern(entry.text()));
            continue;
        };
        let selector = FunctionSelector::new(table, Some(&cx.config.table_sources), context)?;
        let mut keys: Vec<FuncKey> = selector.selected(cx.decls, &all).into_iter().collect();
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
pub(crate) fn summary_call_target(entry: &FunctionEntry) -> &str {
    entry.pattern().unwrap_or("*")
}

impl FunctionMatcher {
    /// Whether a selector table judged by the declarations read rows of a source that name
    /// other methods in `project` now ([`FunctionSelector::rows_moved`]).
    pub(crate) fn rows_moved(&self, project: &ProjectDecls) -> bool {
        matches!(&self.table, Some(TableMatch::ByDecls(s)) if s.rows_moved(project))
    }

    /// [`FunctionSelector::read_rows`] of a table judged by the declarations.
    pub(crate) fn read_rows(&self, project: &ProjectDecls) {
        if let Some(TableMatch::ByDecls(s)) = &self.table {
            s.read_rows(project);
        }
    }

    pub(crate) fn new(
        cx: &CheckContext<'_>,
        all_classes: &ContractClasses,
        text: &str,
        context: &'static str,
    ) -> Result<Self, RuleConfigError> {
        let mut out = Self::named(text, context)?;
        if let Some((holder, last)) = split_last_dot(text) {
            let holder = DottedPattern::new(holder, context)?;
            let owners = class_set(cx, &holder, all_classes, Subclasses::Covered);
            if !owners.is_empty() {
                out.method.push(MethodFamily {
                    classes: owners,
                    name: DottedPattern::new(last, context)?,
                    nested: false,
                });
            }
        }
        Ok(out)
    }

    /// The matcher of an entry of a key naming places or callees (`allowed-*`, `forbidden-*`,
    /// `exempt-methods` patterns, an effect boundary's `scopes` and `allowed-callees`, and
    /// `invalidation`'s `invalidators` and `exempt-writers`): the whole text as a dotted pattern
    /// and, with `include-overrides`, for `Class.method`, the methods of that name in the class
    /// family the class part names. `nested`: the key covers the scopes nested in what it names
    /// (`scopes`), which a text ending in [`NESTED_SCOPES`] does too. A text ending in `.*` names
    /// what its stem names too, so `Class.method.*` takes the family of `Class.method` with the
    /// scopes nested in its methods, as well as the members of a family `Class.method` names.
    pub(crate) fn place(
        text: &str,
        context: &'static str,
        overrides: Overrides<'_, '_>,
        nested: bool,
    ) -> Result<Self, RuleConfigError> {
        let whole = DottedPattern::new(text, context)?;
        let stems = std::iter::once(
            text.strip_suffix(NESTED_SCOPES)
                .map_or((text, nested), |stem| (stem, true)),
        )
        .chain((text.strip_suffix(".*")).map(|stem| (stem, true)));
        let mut out = Self {
            whole,
            member: None,
            method: Vec::new(),
            by_bases: Vec::new(),
            outside: None,
            guards: true,
            table: None,
        };
        for (stem, nested) in stems {
            // A class part the whole text compiles but its own glob does not (`Base.{a,b.c}`)
            // names no class family.
            let parts = split_last_dot(stem).and_then(|(holder, last)| {
                let holder = DottedPattern::new(holder, context).ok()?;
                Some((holder, DottedPattern::new(last, context).ok()?))
            });
            let Some((holder, name)) = parts else {
                continue;
            };
            match overrides {
                Overrides::Off
                | Overrides::Project(_)
                | Overrides::ByBases { methods: false, .. } => {}
                Overrides::Listed(cx, all) => {
                    let classes = class_set(cx, &holder, all, Subclasses::Covered);
                    out.method.push(MethodFamily {
                        classes,
                        name,
                        nested,
                    });
                }
                Overrides::ByBases { methods: true, .. } => {
                    out.by_bases.push(MethodFamily {
                        classes: holder,
                        name,
                        nested,
                    });
                }
            }
        }
        Ok(out)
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
            return Self::place(entry.text(), context, overrides, nested);
        };
        let selector = |sources| {
            let selector = FunctionSelector::new(table, sources, context)?;
            Ok::<_, RuleConfigError>(if nested {
                selector.covering_nested()
            } else {
                selector
            })
        };
        // The sources a table may read: none when the project is not known, where a table
        // names nothing.
        let table = match overrides {
            Overrides::Off => {
                selector(None)?;
                TableMatch::Unknown
            }
            Overrides::Project(cx) | Overrides::Listed(cx, _) => {
                let selector = selector(Some(&cx.config.table_sources))?;
                let all: Vec<&FuncKey> = (cx.index.files.values())
                    .flat_map(|f| f.local_functions.keys())
                    .collect();
                TableMatch::Listed(Arc::new(selector.selected(cx.decls, &all)))
            }
            Overrides::ByBases { sources, .. } => {
                TableMatch::ByDecls(Arc::new(selector(Some(sources))?))
            }
        };
        Ok(Self {
            whole: DottedPattern::new(TABLE_TEXT, context)?,
            member: None,
            method: Vec::new(),
            by_bases: Vec::new(),
            outside: None,
            guards: true,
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
                by_bases: Vec::new(),
                outside: Some(DottedPattern::new(last, context)?),
                guards: true,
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
            by_bases: Vec::new(),
            outside: None,
            guards: true,
            table: None,
        })
    }

    /// The same matcher, naming calls only: no function it names is part of the guarded
    /// operation ([`Self::guards`]).
    pub(crate) fn naming_calls_only(self) -> Self {
        Self {
            guards: false,
            ..self
        }
    }

    /// Whether the functions the text names are part of the operation a `call-owners`
    /// contract guards ([`GuardedTargets`]).
    pub(crate) fn guards(&self) -> bool {
        self.guards
    }

    pub(crate) fn whole(&self) -> &DottedPattern {
        &self.whole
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

    /// Whether the whole text names the name `qualname` a project module binds (`fqn` is
    /// `module.qualname`): by its module part, or by the whole dotted name, as Python reads
    /// `pkg.run` (the module `pkg`, then its name `run`), never by a suffix
    /// ([`Self::names_whole_name`]). What it names [`Self::names_def`] names too, so a report
    /// of a glob target names the binding it matched.
    pub(crate) fn names_member(&self, fqn: &str, qualname: &str) -> bool {
        match self.whole.module() {
            Some(_) => self.names_def(fqn, qualname),
            None => self.names_whole_name(fqn),
        }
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
    /// not `pkg.api_helpers.api_reset` nor `vendor.pkg.api_commit`. A class member is
    /// named either way it is spelled ([`crate::def_spellings`]); an external symbol has one
    /// spelling.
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
                    && holder.as_ref().is_none_or(|holder| match module {
                        // What holds a project definition (the module, or the class or function
                        // `head` of it) is a scope of its module. An external symbol is its own
                        // fqn, named by any dotted suffix.
                        Some(module) => {
                            let scope = head.map_or(Cow::Borrowed(module), |head| {
                                Cow::Owned(format!("{module}.{head}"))
                            });
                            holder.names_scope(module, &scope)
                        }
                        None => head.is_some_and(|head| DottedPattern::matches(holder, head)),
                    })
            })
    }

    /// What the [`Matchers`] index files the entry under: the module of a literal module part,
    /// the last name of a literal text without one, or neither (tried for every function).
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
            _ => MatcherKey::Any,
        }
    }

    /// Whether `key` is a function the selector table selects, as listed when the contract
    /// was parsed.
    fn lists(&self, key: &FuncKey) -> bool {
        matches!(&self.table, Some(TableMatch::Listed(keys)) if keys.contains(key))
    }

    /// Whether `key` is a method of the class family of `Class.method` (or, with nested scopes,
    /// in one), as the project's classes list it.
    fn in_method_family(&self, key: &FuncKey) -> bool {
        (self.method.iter()).any(|m| m.has_method(key, |owner| m.classes.contains(owner)))
    }

    /// Whether the entry of a list of code names `key` ([`Self::matches`]), a function `key` is
    /// nested in (`outer` of `outer.<locals>.inner`, an override or a table's method included),
    /// or, without a module part, the module
    /// whose own code `key` is. A class names its body, not its methods: a method is not nested
    /// in the class's scope.
    pub(crate) fn names_code(&self, key: &FuncKey) -> bool {
        self.matches(key)
            || (key.qualname.match_indices(".<locals>")).any(|(i, _)| {
                let outer = &key.qualname[..i];
                self.names_parts(Some(&key.module), outer)
                    || (!self.method.is_empty() || self.table.is_some())
                        && self.matches(&FuncKey {
                            module: key.module.clone(),
                            qualname: outer.to_owned(),
                        })
            })
            || (self.whole.module().is_none() && self.table.is_none() && self.outside.is_none())
                && self.whole.name().is_match(&key.module)
    }

    /// Whether the text names `key` or a module, class, or function containing it
    /// ([`DottedPattern::names_within`]), or, with `include-overrides`, `key` is in a method of
    /// the class family the text names ([`Self::place`] with nested scopes).
    pub(crate) fn encloses(&self, key: &FuncKey) -> bool {
        self.whole.names_within(&key.fqn(), &key.qualname)
            || self.in_method_family(key)
            || self.lists(key)
    }

    /// Whether the project function `key` is a method of the class family the text names with
    /// `include-overrides` ([`Overrides::ByBases`]), by the bases of its class in `project`.
    /// A selector table judged by the declarations selects it here too.
    pub(crate) fn overrides_in(&self, project: &ProjectDecls, key: &FuncKey) -> bool {
        if let Some(TableMatch::ByDecls(selector)) = &self.table {
            return selector.selects(project, key);
        }
        self.by_bases.iter().any(|m| {
            m.has_method(key, |owner| {
                project.is_project_class(owner)
                    && std::iter::once(owner.to_owned())
                        .chain(project.ancestors_of(owner))
                        .any(|c| {
                            (m.classes).matches_class(&ContractClass::with_qualname(project, c))
                        })
            })
        })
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

impl<C> MethodFamily<C> {
    /// Whether `key` is a method of a class `in_family` (by its fqn) whose name the family's
    /// name matches or, with nested scopes, a scope inside such a method.
    fn has_method(&self, key: &FuncKey, in_family: impl Fn(&str) -> bool) -> bool {
        let q = key.qualname.as_str();
        let scopes = std::iter::once(q)
            .chain((q.match_indices('.').map(|(i, _)| &q[..i])).filter(|_| self.nested));
        scopes.into_iter().any(|scope| {
            scope.rsplit_once('.').is_some_and(|(owner, _)| {
                // A method overrides by the name its class holds it under: a private name
                // (`__run`, held as `_Sub__run`) is its own class's, and overrides nothing.
                self.name.matches_whole(&mangling::member_name(scope))
                    && in_family(&format!("{}.{owner}", key.module))
            })
        })
    }
}

/// The `allowed-*`, `forbidden-*`, and `exempt-methods` keys of one owner contract with their
/// configuration contexts (`write-owners.allowed-writers`, ...).
pub(crate) struct AllowanceKeys<'c> {
    pub allowed: (&'c [FunctionEntry], &'static str),
    pub forbidden: (&'c [FunctionEntry], &'static str),
    pub exempt: (&'c [FunctionEntry], &'static str),
}

impl Allowance {
    /// [`FunctionMatcher::rows_moved`] of any entry of the allowance.
    pub(crate) fn rows_moved(&self, project: &ProjectDecls) -> bool {
        (self.allowed.iter())
            .chain(self.forbidden.iter())
            .chain(self.exempt_patterns.iter())
            .any(|m| m.rows_moved(project))
    }

    /// [`FunctionMatcher::read_rows`] of every entry of the allowance.
    pub(crate) fn read_rows(&self, project: &ProjectDecls) {
        (self.allowed.iter())
            .chain(self.forbidden.iter())
            .chain(self.exempt_patterns.iter())
            .for_each(|m| m.read_rows(project));
    }

    /// `overrides`: where `include-overrides` takes the overrides of the methods the entries
    /// name from.
    pub(crate) fn new(
        keys: &AllowanceKeys<'_>,
        overrides: Overrides<'_, '_>,
    ) -> Result<Self, RuleConfigError> {
        let mut out = Self {
            allowed: Matchers::new(places(keys.allowed.0, keys.allowed.1, overrides)?),
            exempt_names: FxHashSet::default(),
            exempt_patterns: Matchers::default(),
            exempt_entries: Vec::new(),
            forbidden: Matchers::new(places(keys.forbidden.0, keys.forbidden.1, overrides)?),
            targets: None,
            attribution: Attribution::CallGraph,
            own_receiver: false,
            guarded_by: None,
            protocols: FxHashSet::default(),
            protocol_entries: Vec::new(),
            decorators: Vec::new(),
            decorated: None,
            marks: OwnerMarks::default(),
            escaping: None,
        };
        let mut exempt_patterns = Vec::new();
        for entry in keys.exempt.0 {
            let e = entry.text();
            if entry.pattern().is_none() || e.contains(['.', ':']) || has_glob_syntax(e) {
                (out.exempt_entries).push(ExemptEntry::Pattern(exempt_patterns.len()));
                exempt_patterns.push(FunctionMatcher::entry(
                    entry,
                    keys.exempt.1,
                    overrides,
                    false,
                )?);
            } else {
                out.exempt_entries.push(ExemptEntry::Name(e.to_owned()));
                out.exempt_names.insert(e.to_owned());
            }
        }
        out.exempt_patterns = Matchers::new(exempt_patterns);
        Ok(out)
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

    /// [`Self::allows`] without marking the entries.
    pub(crate) fn admits(&self, key: &FuncKey) -> bool {
        self.exempts(key)
            || self.names_allowed(key)
            || self.targets.as_ref().is_some_and(|t| t.any(key))
            || self.decorates(key)
    }

    /// Whether an `exempt-decorators` entry exempts `key`.
    pub(crate) fn decorates(&self, key: &FuncKey) -> bool {
        self.exempting_decorators(key).next().is_some()
    }

    /// The positions of the `exempt-decorators` entries that exempt `key`.
    fn exempting_decorators(&self, key: &FuncKey) -> impl Iterator<Item = usize> + '_ {
        let marks = self.decorated.as_ref().and_then(|d| d.get(key));
        let marks = marks.map_or(&[][..], Vec::as_slice);
        heki_effect::exempt_marks::exempting(&self.decorators, marks)
    }

    /// Mark the entries of `allowed-*`, `exempt-methods`, and `exempt-decorators` that name or
    /// exempt `key`.
    pub(crate) fn mark(&self, key: &FuncKey) {
        if !self.marks.is_on() {
            return;
        }
        for position in self.allowed.naming(key) {
            self.marks.allowed.set(position);
        }
        let name = key.qualname.rsplit('.').next().unwrap_or(&key.qualname);
        for (position, e) in self.exempt_entries.iter().enumerate() {
            let names = match e {
                ExemptEntry::Name(n) => n == name,
                ExemptEntry::Pattern(p) => self.exempt_patterns[*p].matches(key),
            };
            if names {
                self.marks.exempt.set(position);
            }
        }
        for position in self.exempting_decorators(key) {
            self.marks.decorators.set(position);
        }
    }

    /// The same allowance, marking the entries that allow an access in `marks`.
    pub(crate) fn with_marks(self, marks: OwnerMarks) -> Self {
        Self { marks, ..self }
    }

    /// Whether the contract only narrows where it applies (`forbidden-*` without any `allowed-*`,
    /// `exempt-methods`, or `exempt-decorators`): it allows no function, so it judges no write outside the
    /// forbidden ones.
    pub(crate) fn only_forbids(&self) -> bool {
        !self.forbidden.is_empty()
            && self.allowed.is_empty()
            && self.exempt_names.is_empty()
            && self.exempt_patterns.is_empty()
            && self.targets.is_none()
            && self.decorators.is_empty()
    }

    /// Whether `exempt-methods` names `key`.
    pub(crate) fn exempts(&self, key: &FuncKey) -> bool {
        let name = key.qualname.rsplit('.').next().unwrap_or(&key.qualname);
        self.exempt_names.contains(name) || self.exempt_patterns.any(key)
    }

    /// Whether an `allowed-*` pattern names `key`.
    pub(crate) fn names_allowed(&self, key: &FuncKey) -> bool {
        self.allowed.any(key)
    }

    /// Whether an `exempt-methods` or `allowed-*` pattern, and whether a `forbidden-*` pattern,
    /// names the project function `key` as a method of the class family it names with
    /// `include-overrides`, for an allowance built with [`Overrides::ByBases`]
    /// ([`FunctionMatcher::overrides_in`]).
    pub(crate) fn overriding_context(&self, project: &ProjectDecls, key: &FuncKey) -> (bool, bool) {
        let named = |entries: &[FunctionMatcher]| overrides_in(entries, project, key);
        let allowed = named(&self.exempt_patterns) || named(&self.allowed);
        (allowed, named(&self.forbidden))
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

    /// The same allowance, allowing the functions that carry a decorator of `entries`
    /// (`exempt-decorators`); `decorated` says which ones each function carries
    /// ([`decorated_for`]).
    pub(crate) fn with_exempt_decorators(
        self,
        entries: &[heki_env::ExemptDecorator],
        decorated: Option<DecoratedFunctions>,
    ) -> Self {
        Self {
            decorators: entries.to_vec(),
            decorated,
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
            Self::ByImplementation => c.site.declared().is_none(),
        }
    }
}

/// Which callers of the function [`runs_inside_allowed_through`] starts from it follows: all,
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
    runs_inside_allowed_through(cx, sites, allowance, family, func, obj, FirstCallers::All)
}

/// The answers of [`judged_inside_allowed`] for the accesses of one contract to one family of
/// target classes, by the accessing function and the parameters its object may be: the
/// accesses of one function to one object share an answer, and each would walk the same callers.
pub(crate) type InsideAllowed<'k> = FxHashMap<(&'k FuncKey, u64), bool>;

/// [`runs_inside_allowed`] for an access in `func` to an object that may be its parameters
/// `obj`, in the function the contract judges it in ([`Allowance::judged_access`]).
fn judged_inside_allowed<'k>(
    cx: &CheckContext<'_>,
    sites: &SitesByCaller<'_>,
    allowance: &Allowance,
    family: &FxHashSet<String>,
    (func, obj): (&'k FuncKey, u64),
    inside: &mut InsideAllowed<'k>,
) -> bool {
    *inside.entry((func, obj)).or_insert_with(|| {
        let (judged, obj) = allowance.judged_access(cx.decls, func, obj);
        runs_inside_allowed(cx, sites, allowance, family, &judged, obj)
    })
}

/// [`runs_inside_allowed`] along the paths through the callers `first` of `func`.
fn runs_inside_allowed_through(
    cx: &CheckContext<'_>,
    sites: &SitesByCaller<'_>,
    allowance: &Allowance,
    family: &FxHashSet<String>,
    func: &FuncKey,
    obj: u64,
    first: FirstCallers,
) -> bool {
    if is_initializer(func) {
        return false;
    }
    let facts = cx
        .index
        .summary(func)
        .map_or(Facts::Body, EffectSummary::body_facts);
    let mut queue = std::collections::VecDeque::from([(func.clone(), facts, obj)]);
    let mut visited: FxHashSet<(FuncKey, Facts, u64)> = FxHashSet::default();
    visited.insert((func.clone(), facts, obj));
    let mut allowed_contexts = false;
    // The allowed functions the paths end in, marked once every path ends in one.
    let mut allowed_on_paths: Vec<&FuncKey> = Vec::new();
    let mut first = Some(first);
    while let Some((callee, facts, obj)) = queue.pop_front() {
        let mut callers = callers_of(cx.index, sites, &callee, facts);
        if let Some(first) = first.take() {
            callers.retain(|c| first.follows(c));
        }
        if callers.is_empty() {
            // A function without project callers, outside every allowed context.
            return false;
        }
        for c in callers {
            let caller_obj = c.bc.caller_params_of(obj);
            if allowance.is_lexical() && caller_obj == 0 {
                return false;
            }
            // A function returning the object does not run what iterating it runs.
            if c.into == Facts::Result {
                if visited.insert((c.caller.clone(), Facts::Result, caller_obj)) {
                    queue.push_back((c.caller.clone(), Facts::Result, caller_obj));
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
                return false;
            } else if visited.insert((c.caller.clone(), c.into, caller_obj)) {
                queue.push_back((c.caller.clone(), c.into, caller_obj));
            }
        }
    }
    if allowed_contexts {
        allowed_on_paths.into_iter().for_each(|k| allowance.mark(k));
    }
    allowed_contexts
}

/// Whether the helper `bc` calls changes the typed field `w` (an `IndirectHelper` write, or an
/// `IndirectItemMut` one of an entry of its value) that its caller hands it, as the field's
/// value or as the instance holding it, itself or through the callees it hands the argument
/// to. `delivers` says what of a callee runs at a call
/// (`None`: nothing that counts, such as a callee the contract allows). The helper's summary
/// also holds what its callees change, so a change made only inside allowed callees is no write
/// of the helper's caller.
pub(crate) fn helper_changes_field<'s>(
    cx: &CheckContext<'_>,
    sites: &SitesByCaller<'s>,
    bc: &BoundCallee,
    w: &TypedFieldWriteSite,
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
        changes_param(cx, sites, &bc.callee, k, want, &delivers)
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
            helper_changes_field(cx, sites, bc, w, |site, callee| {
                if allowed(callee) {
                    return None;
                }
                let summary = cx.index.summary(callee)?;
                cx.index
                    .delivery(site, summary)
                    .filter(|d| d.into == Facts::Body)
            })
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
fn changes_param<'s>(
    cx: &CheckContext<'_>,
    sites: &SitesByCaller<'s>,
    func: &FuncKey,
    k: usize,
    want: ParamChange<'_>,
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
            ParamChange::Attr(attr) => paths.is_some_and(|p| p.contains(attr)),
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
                let typed = cx
                    .index
                    .summary(&callee.callee)
                    .map_or(0, |s| s.typed_params);
                let handed: Vec<(usize, ParamChange<'_>)> = callee
                    .params
                    .iter()
                    .enumerate()
                    .flat_map(|(j, o)| {
                        let typed = j < 64 && typed >> j & 1 != 0;
                        handed_changes(o, k, want, typed)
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
/// parameter `k` as `want` says; `typed`: the callee types its parameter with a project class.
/// For an entry, they mirror `heki_effect`'s propagation of `entry_change_params`.
fn handed_changes<'a>(
    o: &ArgOrigin,
    k: usize,
    want: ParamChange<'a>,
    typed: bool,
) -> Vec<ParamChange<'a>> {
    let is_k = |p: &u8| usize::from(*p) == k;
    match (&o.param, want) {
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
/// for the rules that name one target per report.
pub(crate) struct MergedReports<'u, K = String> {
    reports: BTreeMap<(FuncKey, Span, K, String), MergedReport<'u>>,
    /// The sites of each group of accesses reported at the same places ([`AccessGroups`]).
    groups: Vec<BTreeSet<SiteId>>,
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
}

impl<'u, K: Ord> MergedReports<'u, K> {
    /// A new, empty group of sites.
    pub(crate) fn group(&mut self) -> SiteGroup {
        self.groups.push(BTreeSet::new());
        SiteGroup(self.groups.len() - 1)
    }

    /// Add `site` to `group`: every report standing for the group stands for it too.
    pub(crate) fn add_to_group(&mut self, group: SiteGroup, site: SiteId) {
        self.groups[group.0].insert(site);
    }

    /// Add a report of `func` at `span` under `key` for `name` (the target and the member it
    /// matched), standing for `sites`, with the contract's `message` as its help (`note`);
    /// `message` and `chain` are only built for the first report of the key and target.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn add(
        &mut self,
        file: &'u Path,
        func: &FuncKey,
        span: Span,
        (key, name): (K, Named<'_>),
        sites: impl Into<Sites>,
        note: Option<&str>,
        message: impl FnOnce() -> String,
        chain: impl FnOnce() -> Vec<CallHop>,
    ) {
        let report = self
            .reports
            .entry((func.clone(), span, key, name.target.to_owned()))
            .or_insert_with(|| MergedReport {
                path: file,
                message: message(),
                rank: name.rank,
                named: name.named.to_owned(),
                also: BTreeSet::new(),
                note: note.map(str::to_owned),
                chain: chain(),
                sites: BTreeSet::new(),
                groups: BTreeSet::new(),
                contracts: BTreeSet::new(),
            });
        if report.named != name.named {
            report.also.insert(name.named.to_owned());
        }
        report.contracts.insert(name.contract);
        match sites.into() {
            Sites::One(site) => {
                report.sites.insert(site);
            }
            Sites::Group(group) => {
                report.groups.insert(group);
            }
        }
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
    ) where
        K: Clone,
    {
        // Groups of equal sites are one group: the groups of two targets of one access hold the
        // same sites.
        let mut first_of: FxHashMap<&BTreeSet<SiteId>, usize> = FxHashMap::default();
        let canonical: Vec<usize> = (0..self.groups.len())
            .map(|g| *first_of.entry(&self.groups[g]).or_insert(g))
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
                        let grouped = union.1.iter().flat_map(|&g| &self.groups[g]);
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
            let mut message = r.message.clone();
            if !also.is_empty() {
                message.push_str(&format!(" (also {})", also.join(", ")));
            }
            let contracts: BTreeSet<usize> = members
                .iter()
                .flat_map(|&i| &reports[i].1.contracts)
                .copied()
                .collect();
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
                &r.chain,
            ) {
                d.sites = sites;
                d.contracts = contract_places(contracts);
                d.allowed_examples = allowed;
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

/// The listed decorators each project function carries ([`CheckContext::decorated_functions`]).
pub(crate) type DecoratedFunctions = Arc<FxHashMap<FuncKey, Vec<ExemptMark>>>;

/// [`DecoratedFunctions`], for a contract with `exempt-decorators` `entries`, computed at most
/// once per check (`known`).
pub(crate) fn decorated_for(
    cx: &CheckContext<'_>,
    entries: &[heki_env::ExemptDecorator],
    known: &std::sync::OnceLock<DecoratedFunctions>,
) -> Option<DecoratedFunctions> {
    (!entries.is_empty())
        .then(|| std::sync::Arc::clone(known.get_or_init(|| cx.decorated_functions().into())))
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
    /// ([`MemberNames`]) only where a path of callers binds the object to an instance of a
    /// target's class.
    Unique,
}

impl UnresolvedMode {
    /// The mode the value `value` names, a value outside [`UNRESOLVED_OWNERS`] naming none: it
    /// is checked where the rules parse it ([`owner_unresolved`]).
    pub(crate) fn named(value: Option<&str>) -> Self {
        match value {
            Some("report") => Self::Report,
            Some("unique") => Self::Unique,
            _ => Self::Ignore,
        }
    }

    /// Whether the contract reports the accesses heki cannot tie to a class, its strict mode.
    pub(crate) fn is_strict(self) -> bool {
        self != Self::Ignore
    }
}

/// Whether a boundary reports what it cannot judge (`unresolved`, [`UNRESOLVED`]).
pub(crate) fn reports_unresolved(
    value: Option<&str>,
    section: &'static str,
    contract: &str,
) -> Result<bool, RuleConfigError> {
    Ok(mode(
        value,
        UNRESOLVED,
        "`ignore` or `report`",
        section,
        contract,
        "unresolved",
    )? == "report")
}

/// What an ownership contract does with the accesses heki cannot tie to a class (`unresolved`,
/// [`UNRESOLVED_OWNERS`]).
pub(crate) fn owner_unresolved(
    value: Option<&str>,
    section: &'static str,
    contract: &str,
) -> Result<UnresolvedMode, RuleConfigError> {
    let value = mode(
        value,
        UNRESOLVED_OWNERS,
        "`ignore`, `report`, or `unique`",
        section,
        contract,
        "unresolved",
    )?;
    Ok(UnresolvedMode::named(Some(value)))
}

/// Whether a contract allows the writes that construct the object they write (`fresh-objects`).
pub(crate) fn allows_fresh(
    value: Option<&str>,
    section: &'static str,
    contract: &str,
) -> Result<bool, RuleConfigError> {
    Ok(mode(
        value,
        FRESH_OBJECTS,
        "`allow` or `report`",
        section,
        contract,
        "fresh-objects",
    )? == "allow")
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
    Reads,
}

impl References {
    /// What the `references` value `value` counts (a value outside [`REFERENCES`] counts
    /// nothing; it is checked where the rules parse it).
    pub(crate) fn named(value: &str) -> Self {
        match value {
            "calls" => Self::Calls,
            "calls-and-bases" => Self::CallsAndBases,
            "reads" => Self::Reads,
            _ => Self::Ignored,
        }
    }

    /// Whether the reference site `site` counts as a call.
    pub(crate) fn counts(self, site: &CallSite) -> bool {
        match self {
            Self::Ignored => false,
            Self::Calls => !site.is_base && !site.is_read,
            Self::CallsAndBases => !site.is_read,
            Self::Reads => true,
        }
    }
}

/// What a call contract counts as a call besides the calls themselves (`references`).
pub(crate) fn counts_references(
    value: Option<&str>,
    section: &'static str,
    contract: &str,
) -> Result<References, RuleConfigError> {
    let value = mode(
        value,
        REFERENCES,
        "`ignore`, `calls`, `calls-and-bases`, or `reads`",
        section,
        contract,
        "references",
    )?;
    Ok(References::named(value))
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

/// The project classes each `allowed-protocols` pattern of a contract names, with their subclasses
/// unless `protocol-subclasses = false` (a class that is no protocol allows nothing,
/// [`Allowance::allows_protocol`]).
pub(crate) fn named_protocols(
    cx: &CheckContext<'_>,
    all: &ContractClasses,
    (entries, subclasses): (&[ClassEntry], Option<bool>),
    context: &'static str,
) -> Result<Vec<FxHashSet<String>>, RuleConfigError> {
    let subclasses = Subclasses::of(subclasses, flags::PROTOCOL_SUBCLASSES);
    selected_by_entry(cx, all, (entries, context), subclasses)
}

/// Whether the targets of a `call-owners` contract may call each other
/// (`targets-call-each-other = "allow"`, the default): or each is judged like the one target of
/// its own contract (`"report"`).
pub(crate) fn targets_call_each_other(
    value: Option<&str>,
    section: &'static str,
    contract: &str,
) -> Result<bool, RuleConfigError> {
    Ok(mode(
        value,
        TARGETS_CALL_EACH_OTHER,
        "`allow` or `report`",
        section,
        contract,
        "targets-call-each-other",
    )? == "allow")
}

/// Whether an owner contract allows the accesses through the receiver of the method judging
/// them (`own-receiver = "allow"`).
pub(crate) fn allows_own_receiver(
    value: Option<&str>,
    section: &'static str,
    contract: &str,
) -> Result<bool, RuleConfigError> {
    Ok(mode(
        value,
        OWN_RECEIVER,
        "`report` or `allow`",
        section,
        contract,
        "own-receiver",
    )? == "allow")
}

/// The `attribution` of an owner contract.
pub(crate) fn attribution(
    value: Option<&str>,
    section: &'static str,
    contract: &str,
) -> Result<Attribution, RuleConfigError> {
    let value = mode(
        value,
        ATTRIBUTION,
        "`call-graph` or `lexical`",
        section,
        contract,
        "attribution",
    )?;
    Ok(if value == "lexical" {
        Attribution::Lexical
    } else {
        Attribution::CallGraph
    })
}

/// The value of a contract's mode key, one of `values` (the first when unset).
pub(crate) fn mode(
    value: Option<&str>,
    values: &'static [&'static str],
    expected: &'static str,
    section: &'static str,
    contract: &str,
    key: &'static str,
) -> Result<&'static str, RuleConfigError> {
    let Some(value) = value else {
        return Ok(values[0]);
    };
    values
        .iter()
        .find(|v| **v == value)
        .copied()
        .ok_or_else(|| RuleConfigError::UnknownMode {
            section,
            contract: contract.to_owned(),
            key,
            value: value.to_owned(),
            expected,
            values,
        })
}

#[derive(PartialEq)]
pub(crate) struct OwnerRule {
    /// How a report names the contract ([`heki_env::contract_label`]).
    label: String,
    targets: Vec<ContractTarget>,
    /// The targets as names outside the project, by the same index ([`named_part`]).
    external: FunctionMatchers,
    allowance: Allowance,
    forbid_cached: FxHashSet<String>,
    note: Option<String>,
    /// `fresh-objects = "allow"`: writes constructing the object they write are allowed.
    allow_fresh: bool,
    /// `unresolved`: whether writes heki cannot tie to a class are reported (`MUT205`).
    unresolved: UnresolvedMode,
    /// `unlisted-dict-keys = "report"`: the `__dict__` keys of the targets' classes that no
    /// target names are reported too.
    report_unlisted_keys: bool,
    /// `unlisted-attributes = "report"`: the attributes of the targets' classes that no target
    /// names are reported too, of the classes of [`Self::universe`] only when it is set
    /// ([`Self::unlisted_attributes_cover`]).
    report_unlisted_attrs: bool,
    /// `unlisted-attributes = "inventory"`: also the attributes the class body declares and the
    /// class's own initializers set ([`Self::report_unlisted_attrs`] holds too).
    inventory_attrs: bool,
    /// The classes of `universe` (fqn), when the contract sets it: the only classes whose
    /// attributes [`Self::report_unlisted_attrs`] judges, and whose own declarations no target
    /// names are reported ([`universe_declarations`]).
    universe: Option<FxHashSet<String>>,
}

impl OwnerRule {
    /// Whether the contract reports a write of `kind` of a member of `class` (fqn, one of its
    /// targets' classes) that no target names: a key written through the namespace
    /// (`dict_direct`) with `unlisted-dict-keys`, an attribute written any other way with
    /// `unlisted-attributes` ([`Self::unlisted_attributes_cover`]).
    fn reports_unlisted(&self, kind: WriteKind, class: &str) -> bool {
        if kind == WriteKind::DictDirect {
            self.report_unlisted_keys
        } else {
            self.unlisted_attributes_cover(class)
        }
    }

    /// Whether `unlisted-attributes` judges the attributes of `class` (fqn), in its write
    /// reports and its declaration reports alike: with a `universe`, the classes it holds
    /// (their subclasses included); without one, every class.
    fn unlisted_attributes_cover(&self, class: &str) -> bool {
        self.report_unlisted_attrs && self.universe.as_ref().is_none_or(|u| u.contains(class))
    }

    /// What `site` writes of the contract: the targets it hits, or a member of an object of a class
    /// some targets cover that is no listed member ([`NamedMembers::lists`]), when the contract
    /// reports such writes ([`Self::reports_unlisted`]), once for each family of the contract's
    /// targets covering the class, or once when the class is in the universe: an attribute of a
    /// universe class is new to it ([`Written::New`]). Each comes with the index of a target whose
    /// family it is. The items of an instance are no member, and a copy of a callee's item write
    /// with the key a call passes is the callee's write of the attribute. The write is judged
    /// as the ownership attribution charges it in the code of `function` ([`write_hits`]), and
    /// the site charged comes back for the report to name.
    fn written<'s, 'w>(
        &'s self,
        function: &FuncKey,
        site: &'w TypedFieldWriteSite,
        named: &NamedMembers<'_>,
    ) -> (Cow<'w, TypedFieldWriteSite>, Vec<(usize, Written<'s>)>) {
        let Some(site) = attributed(named.decls, function, site) else {
            return (Cow::Borrowed(site), Vec::new());
        };
        let written = self.written_of(&site, named);
        (site, written)
    }

    /// [`Self::written`] of a site the ownership attribution already charged.
    fn written_of<'s>(
        &'s self,
        site: &TypedFieldWriteSite,
        named: &NamedMembers<'_>,
    ) -> Vec<(usize, Written<'s>)> {
        let hits = target_hits(&self.targets, site);
        if !hits.is_empty()
            || site.attr == ITEMS_ATTR
            || site.passed
            || !self.reports_unlisted(site.kind, &site.class_qualname)
            || named.lists(site.kind, &site.class_qualname, &site.attr)
        {
            return hits
                .into_iter()
                .map(|(k, t)| (k, Written::Target(t)))
                .collect();
        }
        // New to a universe class whoever writes it, whether a target covers the class or
        // not (a table may give a universe and no target): reported once, ranked by the first
        // family covering the class.
        if self.universe.is_some() && site.kind != WriteKind::DictDirect {
            let families = self.families_of(&site.class_qualname);
            return vec![(families.first().map_or(0, |(k, _)| *k), Written::New)];
        }
        (self.families_of(&site.class_qualname).into_iter())
            .map(|(k, f)| (k, Written::Unlisted(f)))
            .collect()
    }

    /// The families of the contract's targets covering `class` (fqn), each once, with the index
    /// of a target whose family it is.
    fn families_of(&self, class: &str) -> Vec<(usize, &FxHashSet<String>)> {
        let mut families: Vec<(usize, &FxHashSet<String>)> = Vec::new();
        for (k, t) in self.targets.iter().enumerate() {
            if t.classes.contains(class) && !families.iter().any(|(_, f)| *f == &t.classes) {
                families.push((k, &t.classes));
            }
        }
        families
    }
}

/// A target with the place of its contract in the configuration and its place there.
type PlacedTarget<'r> = ((usize, usize), &'r ContractTarget);

/// The attributes and `__dict__` keys the `write-owners` contracts name, by class
/// (`unlisted-attributes`, `unlisted-dict-keys`): a target names the members its attribute
/// pattern matches (an entry target its container) on every class of its family, whichever
/// contract declares it. A member one contract guards is a listed member of the class for every
/// other contract, whose own allowance does not cover it. A contract that only forbids writers
/// (`forbidden-writers` without `allowed-writers`) judges no other writer, so it names no member.
struct NamedMembers<'r> {
    /// The targets covering each class (fqn). Empty when no contract reports unlisted members.
    by_class: FxHashMap<&'r str, Vec<PlacedTarget<'r>>>,
    decls: &'r ProjectDecls,
    kb: &'r EffectiveEcosystemKb,
}

impl<'r> NamedMembers<'r> {
    fn new(rules: &'r [OwnerRule], decls: &'r ProjectDecls, kb: &'r EffectiveEcosystemKb) -> Self {
        let mut by_class: FxHashMap<&str, Vec<_>> = FxHashMap::default();
        if rules
            .iter()
            .any(|r| r.report_unlisted_keys || r.report_unlisted_attrs)
        {
            let listing = (rules.iter().enumerate()).filter(|(_, r)| !r.allowance.only_forbids());
            for (contract, rule) in listing {
                for (place, target) in rule.targets.iter().enumerate() {
                    for class in &target.classes {
                        (by_class.entry(class).or_default()).push(((contract, place), target));
                    }
                }
            }
        }
        Self {
            by_class,
            decls,
            kb,
        }
    }

    /// The targets covering `class`.
    fn targets_of(&self, class: &str) -> impl Iterator<Item = &PlacedTarget<'r>> {
        self.by_class.get(class).into_iter().flatten()
    }

    /// Whether a target covering `class` names the attribute or `__dict__` key `member`.
    fn names(&self, class: &str, member: &str) -> bool {
        self.targets_of(class).any(|(_, t)| t.matches_attr(member))
    }

    /// Whether the attribute `attr` of `class` is no unlisted attribute: a target covering the
    /// class names it, or the class or a base declares it for every instance
    /// ([`ProjectDecls::base_declares`]: a special name, a class variable, a name a base
    /// outside the project declares).
    fn lists_attr(&self, class: &str, attr: &str) -> bool {
        self.names(class, attr) || self.decls.base_declares(class, attr, self.kb)
    }

    /// Whether `member`, written on an object of `class` by a write of `kind`, is no unlisted
    /// member: an attribute [`Self::lists_attr`] lists, or a `__dict__` key a target names.
    fn lists(&self, kind: WriteKind, class: &str, member: &str) -> bool {
        if kind == WriteKind::DictDirect {
            self.names(class, member)
        } else {
            self.lists_attr(class, member)
        }
    }

    /// [`Self::lists`] for a write on an object of unknown class, which may be of `class`: a
    /// glob target names there only the members its class family has
    /// ([`ContractTarget::matches_on_unknown`]; `family`, by the place of the target's contract
    /// and its place there), as it does for the write itself.
    fn lists_on_unknown(
        &self,
        kind: WriteKind,
        class: &str,
        member: &str,
        family: &mut impl FnMut((usize, usize), &ContractTarget) -> Membership,
    ) -> bool {
        let named = (self.targets_of(class))
            .any(|&(at, t)| t.matches_on_unknown(member, || family(at, t)) == Membership::Has);
        named || kind != WriteKind::DictDirect && self.decls.base_declares(class, member, self.kb)
    }
}

/// The names a class body binds, each with its first binding or annotation: the attributes a
/// class declares itself (`seed: int = 0`, `seed = 0`, `seed: int`, `seed = seed`), without the
/// methods, nested classes, and imports (they bind their name to the function, class, or module
/// they make), the names the body declares `global` or `nonlocal` (their assignments bind no
/// class attribute), and the dunder names (`__slots__`, `__doc__`) the interpreter reads. The bindings
/// are the class scope's: the IR holds no instruction for `seed = seed`, whose value already
/// has the name it is bound to.
fn class_body_names<'f>(f: &'f IrFunction, semantic: &'f SemanticModel) -> BTreeMap<&'f str, Span> {
    let class = (f.owner_class).and_then(|id| semantic.classes.get(id.0 as usize));
    let scope = class.and_then(|c| semantic.scopes.get(c.scope.0 as usize));
    let made = |c: &ClassInfo, name: &str| {
        c.methods.iter().any(|m| m == name)
            || (semantic.classes.iter()).any(|n| n.parent_class == Some(c.id) && n.name == name)
            || (semantic.imports.iter()).any(|i| i.scope == c.scope && i.bound_name == name)
    };
    let bound = (class.zip(scope).into_iter())
        .flat_map(|(c, sc)| {
            let outside = move |name: &str| {
                sc.global_decls
                    .iter()
                    .chain(&sc.nonlocal_decls)
                    .any(|n| n == name)
            };
            (sc.bindings.iter()).filter(move |b| !made(c, &b.name) && !outside(&b.name))
        })
        .map(|b| (b.name.as_str(), b.span));
    let annotated = (f.local_annotations.iter()).map(|a| (a.target.as_str(), a.span));
    let mut out: BTreeMap<&str, Span> = BTreeMap::new();
    for (name, span) in bound.chain(annotated) {
        let dunder = name.starts_with("__") && name.ends_with("__");
        if name.contains('.') || dunder {
            continue;
        }
        let first = out.entry(name).or_insert(span);
        *first = (*first).min(span);
    }
    out
}

/// `unlisted-attributes = "inventory"`: the attributes the body of a class some targets cover
/// declares that no `write-owners` target names are `MUT201` writes of the class body, judged
/// as the writes of the contract are ([`Allowance::judged`]: the code of a class statement the
/// module body runs is its class's) and reported at the declaration.
fn inventory_declarations<'c>(
    cx: &CheckContext<'c>,
    rules: &[OwnerRule],
    named: &NamedMembers<'_>,
    reports: &mut MergedReports<'c, usize>,
) {
    if !rules.iter().any(|r| r.inventory_attrs) {
        return;
    }
    for unit in cx.units {
        for f in unit.input.ir.functions.iter().filter(|f| f.is_class_body) {
            let class = format!("{}.{}", unit.input.module_name, f.qualname);
            // The universe reports the declarations of its classes once, whoever runs them.
            if universe_contract(rules, &class).is_some() {
                continue;
            }
            let declared = class_body_names(f, unit.input.semantic);
            let key = CheckContext::key(unit, f);
            let inventories = (rules.iter().enumerate())
                .filter(|(_, r)| r.inventory_attrs && r.unlisted_attributes_cover(&class));
            for (r, rule) in inventories {
                let (judged, _) = rule.allowance.judged_access(cx.decls, &key, 0u64);
                if rule.allowance.allows(&judged) || !rule.allowance.in_scope(&judged) {
                    continue;
                }
                for (ti, _) in rule.families_of(&class) {
                    for (&attr, &span) in &declared {
                        if named.lists_attr(&class, attr) {
                            continue;
                        }
                        let qualname = cx.decls.class_qualname(&class).unwrap_or(&class);
                        let (text, member) =
                            (format!("{qualname}.{attr}"), format!("{class}.{attr}"));
                        let quoted = format!("`{member}`");
                        let name = Named {
                            target: &text,
                            named: &quoted,
                            rank: ti,
                            contract: r,
                        };
                        let place = rule.allowance.where_text(
                            "write owners",
                            "forbidden writers",
                            &rule.label,
                        );
                        reports.add(
                            &unit.input.path,
                            &judged,
                            span,
                            (r, name),
                            (key.fqn(), span),
                            rule.note.as_deref(),
                            || {
                                format!(
                                    "`{}` declares `{member}` (in the class body), an attribute no target names, {place}",
                                    f.qualname
                                )
                            },
                            Vec::new,
                        );
                    }
                }
            }
        }
    }
}

/// The contract that reports the declarations of the universe class `class` no target names,
/// with its universe: the first whose `universe` holds it and that reports unlisted attributes.
/// Folded from the defaults table, one universe is every contract's, and a declaration is
/// reported once.
fn universe_contract<'r>(
    rules: &'r [OwnerRule],
    class: &str,
) -> Option<(usize, &'r FxHashSet<String>)> {
    (rules.iter().enumerate()).find_map(|(r, rule)| {
        let universe = rule.universe.as_ref()?;
        rule.unlisted_attributes_cover(class)
            .then_some((r, universe))
    })
}

/// Add the `MUT201` report of the attribute `attr` that the universe class `class` declares in
/// `func`, at `span`, `how` (`in the class body`), under the contract `r`. No writer is judged:
/// the declaration is reported because no target names it.
#[allow(clippy::too_many_arguments)]
fn add_universe_declaration<'c>(
    cx: &CheckContext<'c>,
    rules: &[OwnerRule],
    (path, func, span): (&'c Path, &FuncKey, Span),
    (r, class, attr, how): (usize, &str, &str, &str),
    reports: &mut MergedReports<'c, usize>,
) {
    let qualname = cx.decls.class_qualname(class).unwrap_or(class);
    let (text, member) = (format!("{qualname}.{attr}"), format!("{class}.{attr}"));
    let quoted = format!("`{member}`");
    let name = Named {
        target: &text,
        named: &quoted,
        rank: 0,
        contract: r,
    };
    reports.add(
        path,
        func,
        span,
        (r, name),
        (func.fqn(), span),
        rules[r].note.as_deref(),
        || {
            format!(
                "`{}` declares `{member}` ({how}), an attribute no target names, of a class in the universe of {}",
                func.qualname, rules[r].label
            )
        },
        Vec::new,
    );
}

/// `universe`: the attributes the class body of a universe class binds that no `write-owners`
/// target names ([`universe_contract`]).
fn universe_declarations<'c>(
    cx: &CheckContext<'c>,
    rules: &[OwnerRule],
    named: &NamedMembers<'_>,
    reports: &mut MergedReports<'c, usize>,
) {
    for unit in cx.units {
        for f in unit.input.ir.functions.iter().filter(|f| f.is_class_body) {
            let class = format!("{}.{}", unit.input.module_name, f.qualname);
            let Some((r, _)) = universe_contract(rules, &class) else {
                continue;
            };
            let key = CheckContext::key(unit, f);
            for (attr, span) in class_body_names(f, unit.input.semantic) {
                if !named.lists_attr(&class, attr) {
                    let at = (unit.input.path.as_path(), &key, span);
                    add_universe_declaration(
                        cx,
                        rules,
                        at,
                        (r, &class, attr, "in the class body"),
                        reports,
                    );
                }
            }
        }
    }
}

/// `universe`: an attribute a universe class's own initializer binds on its own instance
/// (`self.x = v`, `setattr(self, "x", v)`) that no `write-owners` target names
/// ([`universe_contract`]). A write a callee hands up is the callee's (the initializer of a
/// base the universe may not hold), and a change of a container the attribute holds declares
/// nothing. `owner` holds the write (`ProjectIndex::owner_at`): the code of a class statement
/// is its class's, never an initializer. Whether it reported one.
fn universe_initializer_write<'c>(
    cx: &CheckContext<'c>,
    rules: &[OwnerRule],
    named: &NamedMembers<'_>,
    (unit, owner, site): (&'c ModuleUnit<'c>, &FuncKey, &TypedFieldWriteSite),
    reports: &mut MergedReports<'c, usize>,
) -> bool {
    let binds = matches!(site.kind, WriteKind::DirectAttr | WriteKind::SetAttr);
    if let Some((r, universe)) = universe_contract(rules, &site.class_qualname)
        && binds
        && site.via_chain.is_empty()
        && (initializes_itself(cx, owner, universe, site.obj_params)
            || allocates_itself(cx, owner, site))
        && !named.lists_attr(&site.class_qualname, &site.attr)
    {
        let at = (unit.input.path.as_path(), owner, site.place.span);
        let how = "in its own initializer";
        add_universe_declaration(
            cx,
            rules,
            at,
            (r, &site.class_qualname, &site.attr, how),
            reports,
        );
        return true;
    }
    false
}

/// Whether `owner` is the `__new__` of the class `site` writes an attribute of, on an object that
/// is no parameter: what `super().__new__(cls)` allocates is the class's own, as `self` is in
/// `__init__`.
fn allocates_itself(cx: &CheckContext<'_>, owner: &FuncKey, site: &TypedFieldWriteSite) -> bool {
    site.obj_params == 0
        && owner.qualname.rsplit('.').next() == Some("__new__")
        && cx.index.summary(owner).is_some_and(|s| {
            s.owner_class_qualname
                .as_deref()
                .is_some_and(|c| format!("{}.{c}", owner.module) == site.class_qualname)
        })
}

/// The name a report of the write `site` of the target `t` gives the target ([`matched_name`]):
/// the configured text, or the member written, with the key of an entry target.
fn written_member(t: &ContractTarget, site: &TypedFieldWriteSite) -> String {
    matched_name(&t.text, || {
        member_text(&site.class_qualname, &site.attr, t.key.as_deref())
    })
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

/// How a report of a write of `kind` calls a member no target names.
fn unlisted_member(kind: WriteKind) -> &'static str {
    if kind == WriteKind::DictDirect {
        ", a `__dict__` key no target names,"
    } else {
        ", an attribute no target names,"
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
                    let Some(unit) = cx.unit(r.file(cx.index, key)) else {
                        return;
                    };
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
                    let n = (contract, name);
                    reports.add(
                        &unit.input.path,
                        &r.func,
                        span,
                        n,
                        sites,
                        note,
                        message,
                        chain,
                    );
                };
                let group = (owner, contract, k, named.clone());
                groups.report(reports, group, (key.fqn(), a.span), walk, add);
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

/// What a write site writes of a `write-owners` contract ([`OwnerRule::written`]).
enum Written<'r> {
    Target(&'r ContractTarget),
    /// An attribute or a `__dict__` key no target names, on an object of this target family's
    /// class, judged as a write of a target is.
    Unlisted(&'r FxHashSet<String>),
    /// An attribute no target names, on an object of a class in the contract's `universe`, whether
    /// a target covers the class or not: new to the class, whoever writes it. What the contract
    /// allows (its allowed writers, exempt methods and decorators, allowed protocols,
    /// `own-receiver`, `fresh-objects`, and the functions that run only inside them) is a write of
    /// the targets.
    New,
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
    let (escaping, decorated) = (std::cell::OnceCell::new(), std::sync::OnceLock::new());
    for (index, rule) in cx.config.write_owners.iter().enumerate() {
        let unresolved = owner_unresolved(rule.unresolved.as_deref(), "write-owners", &rule.name)?;
        let targets = parse_targets(
            cx,
            &all_classes,
            &rule.targets,
            "write-owners",
            "write-owners.targets",
        )?;
        let external = (expanded_names(&rule.targets, &targets, external_name).into_iter())
            .map(|name| FunctionMatcher::named(name, "write-owners.targets"))
            .collect::<Result<_, _>>()?;
        let keys = AllowanceKeys {
            allowed: (&rule.allowed_writers, "write-owners.allowed-writers"),
            forbidden: (&rule.forbidden_writers, "write-owners.forbidden-writers"),
            exempt: (&rule.exempt_methods, "write-owners.exempt-methods"),
        };
        let overrides = Overrides::of(rule.include_overrides, cx, &all_classes);
        let allowance = Allowance::new(&keys, overrides)?
            .with_attribution(attribution(
                rule.attribution.as_deref(),
                "write-owners",
                &rule.name,
            )?)
            .with_own_receiver(allows_own_receiver(
                rule.own_receiver.as_deref(),
                "write-owners",
                &rule.name,
            )?)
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
                (&rule.allowed_protocols, rule.protocol_subclasses),
                "write-owners.allowed-protocols",
            )?)
            .with_escaping(escaping_for(cx, unresolved.is_strict(), &escaping))
            .with_exempt_decorators(
                &rule.exempt_decorators,
                decorated_for(cx, &rule.exempt_decorators, &decorated),
            )
            .with_marks(AllowanceUses::owner(
                cx.allowance_uses,
                "write-owners",
                index,
            ));
        let forbid_cached = class_patterns(
            cx,
            (
                &rule.forbid_cached_property_on,
                "write-owners.forbid-cached-property-on",
            ),
            &all_classes,
        )?;
        let unlisted_attributes = mode(
            rule.unlisted_attributes.as_deref(),
            UNLISTED_ATTRIBUTES,
            "`ignore`, `report`, or `inventory`",
            "write-owners",
            &rule.name,
            "unlisted-attributes",
        )?;
        rules.push(OwnerRule {
            label: heki_env::contract_label("write-owners", index, &rule.name),
            targets,
            external: FunctionMatchers::new(external, "write-owners.targets")?,
            allowance,
            forbid_cached,
            note: rule.message.clone(),
            allow_fresh: allows_fresh(rule.fresh_objects.as_deref(), "write-owners", &rule.name)?,
            unresolved,
            report_unlisted_keys: mode(
                rule.unlisted_dict_keys.as_deref(),
                UNLISTED_DICT_KEYS,
                "`ignore` or `report`",
                "write-owners",
                &rule.name,
                "unlisted-dict-keys",
            )? == "report",
            report_unlisted_attrs: unlisted_attributes != "ignore",
            inventory_attrs: unlisted_attributes == "inventory",
            universe: (!rule.universe.is_empty())
                .then(|| {
                    class_patterns(cx, (&rule.universe, "write-owners.universe"), &all_classes)
                })
                .transpose()?,
        });
    }
    Ok(rules)
}

/// The project classes the entries of a contract key select, the subclasses of the classes a
/// pattern names included.
fn class_patterns(
    cx: &CheckContext<'_>,
    (entries, context): (&[ClassEntry], &'static str),
    all: &ContractClasses,
) -> Result<FxHashSet<String>, RuleConfigError> {
    let selected = selected_by_entry(cx, all, (entries, context), Subclasses::Covered)?;
    Ok(selected.into_iter().flatten().collect())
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
    unresolved::mut205(cx, &rules, &NamedMembers::new(&rules, cx.decls, cx.kb), out);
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
                let (charged, hits) = write_hits(cx.decls, key, &rule.targets, site);
                for (ti, t) in hits {
                    let named = format!("`{}`", written_member(t, &charged));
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
    let named_members = NamedMembers::new(&rules, cx.decls, cx.kb);

    let keys_by_fqn = (cx.shared_tables().function_keys).get_or_init(|| function_keys(cx.index));

    let mut paths: Vec<_> = cx.index.files.keys().collect();
    paths.sort();
    let mut reports = MergedReports::default();
    let mut sites = None;
    // The inventory of unlisted attributes counts a class's own initialization as a write, so
    // no class is its own initializer for it ([`Allowance::owns`]); its answers about the
    // functions that only run inside allowed ones are kept in the slot after the targets'.
    let mut inside: Vec<Vec<InsideAllowed<'_>>> = rules
        .iter()
        .map(|r| {
            (0..=r.targets.len())
                .map(|_| InsideAllowed::default())
                .collect()
        })
        .collect();
    let no_family = FxHashSet::default();
    let names_protocols = rules.iter().any(|r| r.allowance.names_protocols());
    let held_locks = std::cell::OnceCell::new();
    let delegations = Delegations::default();
    for path in paths {
        let file = &cx.index.files[path];
        let Some(unit) = cx.unit(path) else {
            continue;
        };
        let _judging = crate::allowance_uses::Judging::file(path);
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
                let declared = universe_initializer_write(
                    cx,
                    &rules,
                    &named_members,
                    (unit, owner, site),
                    &mut reports,
                );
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
                    let (charged, written) = rule.written(key, site, &named_members);
                    for (ti, written) in written {
                        // What the contract allows is a write of its targets, never of an
                        // attribute new to a class of its universe.
                        let allowed = !matches!(written, Written::New);
                        // Constructing an object is no write of its owners' state.
                        if allowed && rule.allow_fresh && site.construction == Construction::Yes {
                            continue;
                        }
                        // Asked for a written target only: it marks the protocol's entries.
                        if allowed
                            && site.through_protocol
                            && protocols.get(&write_of(site)).is_some_and(|p| {
                                rule.allowance.allows_protocol(cx.decls, p, &site.attr)
                            })
                        {
                            continue;
                        }
                        let family = match written {
                            Written::Target(t) => &t.classes,
                            Written::Unlisted(family) => family,
                            Written::New => &no_family,
                        };
                        let inventory = !allowed
                            || rule.inventory_attrs && matches!(written, Written::Unlisted(_));
                        // The universe reports the declaration once, whoever writes it.
                        if inventory && declared {
                            continue;
                        }
                        let (family, slot) = if inventory {
                            (&no_family, rule.targets.len())
                        } else {
                            (family, ti)
                        };
                        let mut chain: Vec<FuncKey> = vec![judged.clone().into_owned()];
                        chain.extend(below_on_chain(keys_by_fqn, site).cloned());
                        // Allowed writers and exempt methods anywhere on the chain; with
                        // `forbidden-writers`, a forbidden function must be on it.
                        if allowed && chain.iter().any(|k| rule.allowance.allows(k))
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
                        let target = matches!(written, Written::Target(_));
                        if !lexical && !judges_write_in(keys_by_fqn, (owner, site), keeps)
                            || allowed
                                && rule.allowance.owns(
                                    cx,
                                    &judged,
                                    family,
                                    (obj_params, obj_params),
                                )
                            || target
                                && rule.allowance.allows_holding(
                                    cx,
                                    || held_locks.get_or_init(|| HeldLocks::new(cx)),
                                    (key, writer_of(keys_by_fqn, key, site)),
                                    site,
                                )
                        {
                            continue;
                        }
                        // A helper handed the field that changes it only inside allowed
                        // writers or exempt methods.
                        let allowed_callees = std::cell::RefCell::new(Vec::new());
                        if allowed
                            && site.kind.through_helper()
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
                        // path starts in an allowed context) writes inside them.
                        if allowed
                            && !rule.allowance.escapes(owner)
                            && judged_inside_allowed(
                                cx,
                                sites,
                                &rule.allowance,
                                family,
                                (owner, site.obj_params),
                                &mut inside[r][slot],
                            )
                        {
                            continue;
                        }
                        let writer = site
                            .via_chain
                            .last()
                            .map_or_else(|| key.fqn(), |h| h.callee.clone());
                        let member = format!("{}.{}", charged.class_qualname, charged.attr);
                        // The report's target: the configured one, or the unlisted member as a
                        // target naming it would (`Class.key`).
                        let (text, named, unlisted) = match written {
                            Written::Target(t) => (t.text.clone(), written_member(t, &charged), ""),
                            Written::Unlisted(_) | Written::New => {
                                let class = &charged.class_qualname;
                                let qualname = cx.decls.class_qualname(class).unwrap_or(class);
                                let text = format!("{qualname}.{}", charged.attr);
                                (text, member, unlisted_member(charged.kind))
                            }
                        };
                        let quoted = format!("`{named}`");
                        let name = Named {
                            target: &text,
                            named: &quoted,
                            rank: ti,
                            contract: r,
                        };
                        // A contract naming a lock reports a write of a target holding none.
                        let lock = rule.allowance.guarded_by().filter(|_| target);
                        let hold = lock.map(|l| format!("hold `{}`", l.text));
                        reports.add(
                            &unit.input.path,
                            &judged,
                            span,
                            (r, name),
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
                                } else if allowed {
                                    rule.allowance.where_text(
                                        "write owners",
                                        "forbidden writers",
                                        &rule.label,
                                    )
                                } else {
                                    format!("of a class in the universe of {}", rule.label)
                                };
                                format!(
                                    "`{}` writes `{named}` ({}){via}{unlisted} {place}",
                                    judged.qualname,
                                    site.kind.describe(),
                                )
                            },
                            || heki_effect::owned_chain(&site.via_chain),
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
    inventory_declarations(cx, &rules, &named_members, &mut reports);
    universe_declarations(cx, &rules, &named_members, &mut reports);
    reports.emit(cx, ("MUT201", "allowed writers"), out, |examples| {
        let (found, reads) = (cx.shared_tables().write_examples).get_or_init(|| {
            ReadLog::isolated(cx.decls, || {
                AllowedExamples::every(|every| write_examples(cx, &rules, every))
            })
        });
        ReadLog::replay(cx.decls, std::sync::Arc::clone(reads));
        examples.take_from(found);
    });

    // `forbid-cached-property-on`: a `@cached_property` defined on a guarded class.
    for unit in cx.units {
        for f in &unit.input.ir.functions {
            let Some(owner) = &f.owner_class_qualname else {
                continue;
            };
            let cached = cx
                .index
                .summary(&CheckContext::key(unit, f))
                .is_some_and(|s| s.is_cached_property);
            if f.is_class_body || !cached {
                continue;
            }
            let class = format!("{}.{owner}", unit.input.module_name);
            let forbidding = rules.iter().enumerate();
            for (r, rule) in forbidding.filter(|(_, r)| r.forbid_cached.contains(&class)) {
                if let Some(d) = cx.emit(
                    out,
                    "MUT201",
                    unit,
                    f.span,
                    &f.qualname,
                    format!("{owner}.{}", f.name),
                    format!(
                        "`@cached_property` `{}` is defined on `{owner}`, which {} forbids caching on",
                        f.name, rule.label
                    ),
                    rule.note.clone(),
                    &[],
                ) {
                    d.contracts = contract_places([r]);
                }
            }
        }
    }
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
                s.decorators
                    .iter()
                    .any(|d| m.decorator_is(d, &["property", "cached_property"]))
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
/// `grow(acc)`), which takes the positional arguments after it, keyword arguments left
/// unbound; not one it runs once per item of them (`ex.map(grow, accs)`).
pub(crate) fn site_call<'i>(
    def: &dyn Fn(VarId) -> Option<&'i Inst>,
    sites: FnSites<'_, 'i>,
    inst: &'i Inst,
    worker: bool,
) -> Option<CallParts<'i>> {
    let call = CallInst::of(&inst.kind)?;
    let runner = if worker {
        heki_effect::Runner::Worker
    } else {
        heki_effect::Runner::Caller
    };
    let site = sites.at(inst.span).iter().find(|s| {
        s.role == SiteRole::Call
            && s.runner == runner
            && (!worker || s.per_item.is_none())
            && !s.project_callees().is_empty()
    })?;
    if wraps_call_at_own_span(def, inst, &call) {
        return None;
    }
    let callee = Callee::Project(
        site.project_callees()
            .iter()
            .map(|bc| bc.callee.clone())
            .collect(),
        site.binds_recv,
    );
    if !worker {
        return Some(CallParts {
            recv: call.recv,
            args: call.args,
            kwargs: call.kwargs,
            callee,
            site: Some(site),
        });
    }
    let k = usize::from(site.handed_callable?);
    let callable = *call.args.get(k)?;
    let recv = match def(callable).map(|i| &i.kind) {
        Some(InstKind::AttrLoad { obj, attr, .. }) if site.binds_recv => {
            Some((*obj, attr.as_str()))
        }
        _ => None,
    };
    Some(CallParts {
        recv,
        args: &call.args[k + 1..],
        kwargs: &[],
        callee,
        site: Some(site),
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

/// Whether an instance of `class` is a builtin container of [`MUTABLE_BUILTINS`], also as an
/// instance of a project subclass of one (a return fact types a value by the subclass its returns
/// build). An in-place operator changes it unless a subclass overrides the operator, which an
/// exact claim reads apart ([`ProjectDecls::method_not_overridden`]).
fn mutable_builtin(decls: &ProjectDecls, class: &str) -> bool {
    MUTABLE_BUILTINS
        .iter()
        .any(|b| decls.derives_from(class, b))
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
    /// The project functions the function calls, by their dotted names (built on the first
    /// explanation of a `MUT114` report, [`Self::cached_function`]).
    callees_by_fqn: std::cell::OnceCell<FxHashMap<String, &'a FuncKey>>,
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

/// The cached function whose result a variable is on every path (`MUT114`'s "Same object"),
/// and whether each call it is the result of runs that function ("Every implementation").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MustResult<'k> {
    /// No value reaches it yet.
    Unset,
    /// On every path, the result of a direct call resolved to this one function; `complete`
    /// when each such call has as its targets every implementation it can run
    /// ([`Mut202Fn::call_result`]).
    Of { callee: &'k FuncKey, complete: bool },
    /// Something else on some path; `complete` is false when a path is the result of a call that
    /// does not have every implementation as its targets, so a join with another value keeps
    /// "Every implementation" open apart from "Same object".
    Other { complete: bool },
}

impl MustResult<'_> {
    /// A value that is no result of a call, so nothing about it is open but "Same object".
    const OTHER: Self = Self::Other { complete: true };

    /// Whether every call this value is the result of has every implementation as its targets.
    fn complete(self) -> bool {
        !matches!(
            self,
            Self::Of {
                complete: false,
                ..
            } | Self::Other { complete: false }
        )
    }

    fn join(self, other: Self) -> Self {
        match (self, other) {
            (Self::Unset, x) | (x, Self::Unset) => x,
            (
                Self::Of { callee, complete },
                Self::Of {
                    callee: b,
                    complete: c,
                },
            ) if callee == b => Self::Of {
                callee,
                complete: complete && c,
            },
            _ => Self::Other {
                complete: self.complete() && other.complete(),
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
            types: tcx.infer(f),
            ro: FxHashMap::default(),
            tuples: Answer::Known(FxHashMap::default()),
            facts_by_call: std::cell::OnceCell::new(),
            cached: std::cell::OnceCell::new(),
            shape: std::cell::OnceCell::new(),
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
                        _ => self.call_result(inst),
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

    /// What the call instruction `inst` is the result of: the one project function it resolves
    /// to, or other when it resolves to several or to one with no summary. Whether the targets
    /// are every implementation the call can run is decided once for every project call
    /// ([`TypeCtx::inst_targets_complete`]: no protocol receiver, base heki knows nothing of,
    /// unresolved member of a union, or name the project binds to another object, R1, R2, R5).
    /// An instruction that is no call with a project callee gives nothing open.
    fn call_result(&self, inst: &'a Inst) -> MustResult<'a> {
        let shape = self.shape();
        let callees = site_call(&|v| shape.inst(v), self.sites, inst, false)
            .and_then(|call| call.site)
            .map_or(&[][..], |site| site.project_callees());
        let complete = callees.is_empty()
            || self
                .tcx
                .inst_targets_complete(&inst.kind, (shape, &self.types), |v| self.types.get(&v));
        match callees {
            [bc] if self.cx.index.summary(&bc.callee).is_some() => MustResult::Of {
                callee: &bc.callee,
                complete,
            },
            _ => MustResult::Other { complete },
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
        let (result_of, complete) = match self.must_results().get(&changed).copied() {
            Some(MustResult::Of { callee, complete }) if r.via.is_empty() => {
                (Some(callee), complete)
            }
            Some(MustResult::Other { complete }) if r.via.is_empty() => (None, complete),
            _ => (None, true),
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
        if !complete && told.step((&premises::INCOMPLETE_TARGETS, result_of.and_then(named))) {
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
            || self
                .cx
                .decls
                .method_not_overridden(cached.kind.class(), method, by_name);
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
        if let Some(call) = site_call(&|v| self.ix.shape.inst(v), self.sites, inst, false) {
            return Some(call);
        }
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
            Callee::Project(keys, _) => keys.iter().find_map(|k| {
                let fqn = k.fqn();
                let declared = || self.returns.producers.protecting(&fqn, &k.qualname);
                let summary = self.cx.index.summary(k);
                let (r, _) = readonly::call_result(summary, &fqn, declared);
                let r = r?.at_site(self.bound_at(k, span))?;
                Ro::returned(&self.call_hop(k, span), &r)
            }),
            Callee::External(sym) => (self.returns.producers.protecting(sym, sym))
                .and_then(|c| Ro::produced(sym.clone(), c, vec![])),
            Callee::TooMany(_) | Callee::Unresolved => None,
        }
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
    /// tuples are unknown: no value's positions are known. A function with no call or getter read
    /// has no tuple to find, and costs no step.
    fn tuple_facts(&self) -> Answer<FxHashMap<VarId, TupleOrigins<'a>>> {
        let shape = &self.ix.shape;
        let f = self.f;
        let returns_tuples = |inst: &Inst| match &inst.kind {
            InstKind::Call { .. } | InstKind::MethodCall { .. } => true,
            InstKind::AttrLoad { attr, .. } => self.returns.getters.contains(attr.as_str()),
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
            InstKind::SubscriptLoad {
                obj,
                index,
                is_slice,
                ..
            } => (self.position(*index, *is_slice)).and_then(|i| Some(of(*obj)?.at(i))),
            InstKind::AttrLoad { obj, attr, .. }
                if self.returns.getters.contains(attr.as_str()) =>
            {
                (self.tcx.resolve_attr_load(self.types.get(obj), attr))
                    .map(|getter| self.returned_tuples(&getter, inst.span))
            }
            InstKind::Call { .. } | InstKind::MethodCall { .. } => self
                .call_of(inst)
                .map(|call| self.returned_tuples(&call.callee, inst.span)),
            _ => None,
        }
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
            InstKind::IterNext { iter, .. } => self.ro.get(iter)?.derive(ReturnStep::ELEMENT),
            InstKind::DictLiteral { .. } | InstKind::AllocBuiltin { .. } => {
                readonly::display_copies(self.f, &inst.kind)
                    .iter()
                    .filter_map(|v| self.ro.get(v)?.derive(ReturnStep::SHALLOW_COPY))
                    .reduce(|a, b| a.join(&b))
            }
            _ => {
                let call = self.call_of(inst)?;
                if let Some(r) = self.producer(&call.callee, inst.span) {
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

    /// Read-only origin of `var` when mutating its own top level is a violation.
    fn guarded(&self, var: VarId) -> Option<&Ro> {
        self.ro.get(&var).filter(|r| r.shared().object)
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
                if let Some(change) = self.violation(inst)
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
    fn report(&self, out: &mut Vec<Diagnostic>, inst: &'a Inst, change: &SharedChange) {
        let SharedChange {
            origin,
            changed,
            chain,
            contracts,
        } = change;
        // A value from a wrapper: the wrapper called here, then the hops down to the producer,
        // then the hop to the mutating helper.
        let through = |r: &RoOrigin| {
            let through = (r.via.first()).map(|h| format!(" through `{}`", h.callee));
            let mut related = r.via.clone();
            related.extend(chain.iter().cloned());
            (through.unwrap_or_default(), related)
        };
        if let Some(r) = &origin.declared {
            let (through, related) = through(r);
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
                Some("change a copy (`copy.deepcopy(...)`) instead".to_owned()),
                &related,
            );
            if let Some(d) = d {
                d.contracts.clone_from(contracts);
            }
        }
        let Some(r) = &origin.cached else {
            return;
        };
        let changed = *changed;
        let (through, related) = through(r);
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
    fn violation(&self, inst: &Inst) -> Option<SharedChange> {
        let changed = match &inst.kind {
            InstKind::AttrStore { obj, .. }
            | InstKind::AttrDelete { obj, .. }
            | InstKind::SubscriptStore { obj, .. }
            | InstKind::SubscriptDelete { obj, .. } => Some(*obj),
            InstKind::BinOp {
                lhs,
                in_place: true,
                ..
            } if matches!(self.types.get(lhs), Some(Val::Inst(t, _)) if mutable_builtin(self.cx.decls, t)) => {
                Some(*lhs)
            }
            _ => self.container_method_receiver(inst),
        };
        if let Some((v, r)) = changed.and_then(|v| Some((v, self.guarded(v)?))) {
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
        let call = site_call(&def, self.sites, inst, false)
            .or_else(|| site_call(&def, self.sites, inst, true))
            .filter(|call| !call.site.is_some_and(CallSite::passes_copies))?;
        for (key, _, pos, var) in call.bound_arguments(self.cx) {
            let Some(r) = self.ro.get(&var) else {
                continue;
            };
            // Summaries track parameters 0..64 (`mutated_param_paths` keys are `u8`).
            // A shallow copy shares only the objects below its top level: rebinding its
            // attributes changes the copy alone; a producer that is not deep shares only the
            // object itself, not what it holds as items. Filling a memo of the shared object,
            // or initializing one of its attributes lazily, leaves what it computes as it was.
            let p = u8::try_from(pos).ok().filter(|p| *p < 64);
            let run = self.facts_run_by_call(inst.span, key);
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
    let mut sites: Option<SitesByCaller<'_>> = None;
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
            let mut reads: BTreeMap<&str, Vec<&Option<String>>> = BTreeMap::new();
            for r in &hs.reads_self_attrs {
                if !cache.contains(r.attr.as_str()) {
                    reads.entry(&r.attr).or_default().push(&r.const_key);
                }
            }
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
            // What the hash reads on the instances of each writer's class, decided once per
            // class.
            // What the hash reads on the instances of each writer's class, decided once per
            // class.
            let mut reads_on: FxHashMap<String, FxHashSet<&str>> = FxHashMap::default();
            for (m, Checked { unit, f }, local) in writers {
                let shape = FnShape::new(f);
                let receiver = receiver_class(cx.decls, m, h);
                for (attr, read_keys) in &reads {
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
                    if !read_on_receiver.contains(*attr)
                        || cx.decls.attr_write_runs_code(&receiver, attr)
                        || is_stored_hash(attr)
                        || disjoint_keys(
                            read_keys.iter().copied(),
                            writes.iter().map(|w| &w.const_key),
                        )
                    {
                        continue;
                    }
                    // Filters 2 and 3: lazy initialization, memo dictionaries. Filter 6: an
                    // in-place change of a value the hash hands whole to `hash()` changes only
                    // the value's own hash, which its own class answers for.
                    let hashed_whole = hs
                        .hashed_whole_self_attrs
                        .as_deref()
                        .is_some_and(|h| h.contains(*attr));
                    let first = self_attr_writes(&shape).into_iter().find(|(a, w)| {
                        *a == *attr
                            && !w.adds_to_memo(attr)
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
/// its project subclasses: its own reads, and those of the `self` methods and properties it
/// calls. Each call runs the definition `receiver`'s MRO finds, or one of a class that is along
/// the MRO of a subclass and not along the receiver's (the subclass itself, or another base of
/// it), which the subclass may find first. A definition of a class outside them (a sibling of the
/// receiver) never runs there, and the summary of `prop` joins its reads too. One walk serves
/// every instance.
fn reads_on_instances<'s, 'k>(
    index: &'s ProjectIndex,
    decls: &ProjectDecls,
    sites: &SitesByCaller<'k>,
    prop: &'k FuncKey,
    receiver: &str,
) -> FxHashSet<&'s str> {
    let mro: Vec<String> = std::iter::once(receiver.to_owned())
        .chain(decls.ancestors_of(receiver))
        .collect();
    let mut below: FxHashSet<String> = FxHashSet::default();
    for class in decls.subclasses_of(receiver, Asker::Tests) {
        below.extend(
            decls
                .ancestors_of(&class)
                .into_iter()
                .filter(|c| !mro.contains(c)),
        );
        below.insert(class);
    }
    self_reads_through(index, sites, prop, |site, out| {
        let callees = site.project_callees().iter().map(|bc| &bc.callee);
        let first = (callees.clone())
            .filter_map(|k| {
                let class = method_class(k)?;
                Some((mro.iter().position(|c| *c == class)?, k))
            })
            .min_by_key(|(at, _)| *at);
        out.extend(first.map(|(_, k)| k));
        out.extend(callees.filter(|k| method_class(k).is_some_and(|c| below.contains(&c))));
    })
}

/// The class `method` is defined in, as the declarations name it.
fn method_class(method: &FuncKey) -> Option<String> {
    Some(format!(
        "{}.{}",
        method.module,
        method.qualname.rsplit_once('.')?.0
    ))
}

/// The `self` attributes `method` reads when it runs on an instance of `receiver`: its own
/// reads, and those of the `self` methods and properties it calls, each call running the
/// definition `receiver`'s MRO finds. The summary of `method` joins the reads of every
/// definition a `self` call may run, those overriding it in other subclasses too.
fn self_reads_on<'s, 'k>(
    index: &'s ProjectIndex,
    decls: &ProjectDecls,
    sites: &SitesByCaller<'k>,
    method: &'k FuncKey,
    receiver: &str,
) -> FxHashSet<&'s str> {
    let mro: Vec<String> = std::iter::once(receiver.to_owned())
        .chain(decls.ancestors_of(receiver))
        .collect();
    let mro_position = |k: &FuncKey| {
        let class = method_class(k)?;
        mro.iter().position(|c| *c == class)
    };
    self_reads_through(index, sites, method, |site, out| {
        let runs = (site.project_callees().iter())
            .filter_map(|bc| Some((mro_position(&bc.callee)?, &bc.callee)))
            .min_by_key(|(at, _)| *at);
        out.extend(runs.map(|(_, callee)| callee));
    })
}

/// The `self` attributes `method` reads itself and through the `self` calls it makes, each call
/// site running the definitions `runs` gives it. Each method is visited once. The walk is over
/// the project index, so its budget is unmetered (`heki check` and the language server visit the
/// same methods).
fn self_reads_through<'s, 'k>(
    index: &'s ProjectIndex,
    sites: &SitesByCaller<'k>,
    method: &'k FuncKey,
    runs: impl Fn(&'k CallSite, &mut Vec<&'k FuncKey>),
) -> FxHashSet<&'s str> {
    let next = |k: &'k FuncKey, out: &mut Vec<&'k FuncKey>| {
        let self_calls = sites.get(k).into_iter().flatten();
        for (_, site) in self_calls.filter(|(_, s)| s.recv_is_self) {
            runs(site, out);
        }
    };
    let mut reads = FxHashSet::default();
    let visit = |k: &'k FuncKey| {
        let local = index
            .file_of(k)
            .and_then(|p| index.files.get(p))
            .and_then(|f| f.local_functions.get(k));
        reads.extend(
            local
                .into_iter()
                .flat_map(|l| l.reads_self_attrs.iter().map(|r| r.attr.as_str())),
        );
        Visit::<()>::Expand
    };
    let budget = Budget::unmetered("MUT107 hash reads");
    reach(&budget, [method], next, visit).open_means(None);
    reads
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
/// sites of every access of its group, so the work grows with the accesses plus the reports, not
/// with their product. The generator expressions of a function share one qualname, and so one
/// key whose every call site runs the accesses of all of them.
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

    /// Report the access at `site` of the group `key`, whose reports `walk` finds for its first
    /// access: `add` adds a report found there, standing for `sites`.
    pub(crate) fn report<'u, R: Ord>(
        &mut self,
        reports: &mut MergedReports<'u, R>,
        key: K,
        site: SiteId,
        walk: impl FnOnce() -> Vec<DelegatedReport>,
        mut add: impl FnMut(&mut MergedReports<'u, R>, &DelegatedReport, Sites),
    ) {
        match self.groups.entry(key) {
            Entry::Occupied(group) => {
                let group = group.get();
                reports.add_to_group(group.sites, site.clone());
                for r in &group.at_access {
                    add(reports, r, Sites::One(site.clone()));
                }
            }
            Entry::Vacant(group) => {
                let sites = reports.group();
                reports.add_to_group(sites, site.clone());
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
    let (escaping, decorated) = (std::cell::OnceCell::new(), std::sync::OnceLock::new());
    for (index, rule) in cx.config.read_owners.iter().enumerate() {
        let unresolved = owner_unresolved(rule.unresolved.as_deref(), "read-owners", &rule.name)?;
        let context = "read-owners.targets";
        // The targets as `Class.attr` first, whose errors name the part of a target that is
        // wrong.
        let targets = parse_read_targets(cx, &all_classes, &rule.targets, "read-owners", context)?;
        let external = (expanded_names(&rule.targets, &targets, |t| {
            t.pattern().unwrap_or(TABLE_TEXT)
        })
        .into_iter())
        .map(|name| FunctionMatcher::named(name, context))
        .collect::<Result<_, _>>()?;
        rules.push(ReadOwnerRule {
            label: heki_env::contract_label("read-owners", index, &rule.name),
            targets,
            external: FunctionMatchers::new(external, context)?,
            allowance: Allowance::new(
                &AllowanceKeys {
                    allowed: (&rule.allowed_readers, "read-owners.allowed-readers"),
                    forbidden: (&rule.forbidden_readers, "read-owners.forbidden-readers"),
                    exempt: (&rule.exempt_methods, "read-owners.exempt-methods"),
                },
                Overrides::of(rule.include_overrides, cx, &all_classes),
            )?
            .with_attribution(attribution(
                rule.attribution.as_deref(),
                "read-owners",
                &rule.name,
            )?)
            .with_own_receiver(allows_own_receiver(
                rule.own_receiver.as_deref(),
                "read-owners",
                &rule.name,
            )?)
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
                (&rule.allowed_protocols, rule.protocol_subclasses),
                "read-owners.allowed-protocols",
            )?)
            .with_escaping(escaping_for(cx, unresolved.is_strict(), &escaping))
            .with_exempt_decorators(
                &rule.exempt_decorators,
                decorated_for(cx, &rule.exempt_decorators, &decorated),
            )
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
                    };
                    add_read_report(cx, reports, rule, &made, r, sites);
                };
                let group = (owner, read.obj_params, contract, k, named.clone());
                groups.report(&mut reports, group, (reader.clone(), read.span), walk, add);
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
                            };
                            add_read_report(cx, reports, rule, &read, r, sites);
                        };
                    let group = (owner, 0, contract, k, named.clone());
                    groups.report(&mut reports, group, (reader.clone(), a.span), walk, add);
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
        (contract, name),
        sites,
        rule.note.or(hold.as_deref()),
        message,
        chain,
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
            || judged_inside_allowed(cx, sites, allowance, family, (func, obj), inside)
        {
            return Vec::new();
        }
        return vec![DelegatedReport {
            func: judged.into_owned(),
            chain: Vec::new(),
        }];
    }
    if allowance.allows(func) {
        return Vec::new();
    }
    let in_scope = allowance.in_scope(func);
    let reports_itself = |func: &FuncKey, objs: (u64, u64), in_scope: bool, first: FirstCallers| {
        in_scope
            && !allowance.owns(cx, func, family, objs)
            && !runs_inside_allowed_through(cx, sites, allowance, family, func, objs.0, first)
    };
    // A function handed on as a value has callers heki does not see: it keeps the accesses it
    // runs, as a function without callers does.
    let escapes = allowance.escapes(func);
    if escapes || !delegations.delegates(cx.index, sites, func, Handover::ByImplementation) {
        if !in_scope
            || allowance.owns(cx, func, family, (obj, looked_up))
            || !escapes && judged_inside_allowed(cx, sites, allowance, family, (func, obj), inside)
        {
            return Vec::new();
        }
        return vec![DelegatedReport {
            func: func.clone(),
            chain: Vec::new(),
        }];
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
    // the state below, with the hops down to the access.
    let report_at = |states: &[WalkState], j: usize, func: &FuncKey, mut chain: Vec<CallHop>| {
        let mut j = j;
        while let Some((below, h)) = &states[j].down {
            chain.extend(h.iter().cloned());
            j = *below;
        }
        DelegatedReport {
            func: func.clone(),
            chain,
        }
    };
    // What a caller's call sites hand over or keep is decided once per caller, whichever of its
    // sites the walk reaches (a function calling its generator expressions at many sites).
    let mut reporting: FxHashMap<(&FuncKey, (u64, u64), bool), bool> = FxHashMap::default();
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
        if states[i].runs_access
            && !keeping.is_empty()
            && reports_itself(
                &callee,
                objs,
                below_in_scope,
                FirstCallers::KeptBy(Handover::ByImplementation),
            )
        {
            out.push(report_at(&states, i, &callee, Vec::new()));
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
                    out.push(report_at(&states, i, c.caller, hops));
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
            } else if *reporting
                .entry((c.caller, caller_objs, in_scope))
                .or_insert_with(|| {
                    reports_itself(c.caller, caller_objs, in_scope, FirstCallers::All)
                })
            {
                out.push(report_at(&states, i, c.caller, hops));
            }
        }
        i += 1;
    }
    out
}

// ==================================================================================== MUT204

mod call_owners;

pub(crate) use call_owners::{
    CallTargets, FunctionMatchers, Subclasses, any_receiver_member, call_verb, group_texts,
    is_position, mut204, names_every_callee, parse_call_targets, site_callee, split_arguments,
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
            (sites.iter()).map(move |s| (f.path.as_path(), f.decls.test_module, s))
        })
        .collect();
    if sites.is_empty() {
        return Vec::new();
    }
    sites.sort_by_key(|(path, _, s)| (*path, s.start));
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
                start: site.start,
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
        ];
        let list: Vec<FunctionMatcher> = (texts.iter())
            .map(|t| FunctionMatcher::place(t, "test", Overrides::Off, false).unwrap())
            .collect();
        let matchers = Matchers::new(list.clone());
        assert!(!matchers.by_module.is_empty() && !matchers.by_last.is_empty());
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
        ] {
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
        }
    }
}
