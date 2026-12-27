//! `MUT111` (opt-in): functions that read a `@cached_property` a method of its class family can
//! leave stale (the writes `MUT101` finds, whatever is selected).
//!
//! A read is a typed read site in the function's own body (`self.prop`, `obj.prop`,
//! `getattr(obj, "prop")`, `obj.__dict__["prop"]`). The object may be an instance of the read's
//! class or of any project subclass of it whose instances the reader's code may hold (production
//! code holds none of a test module's class). A stale write reaches the read when an instance of one
//! such class runs both the cached property and the writing method: the first definition of each
//! along its MRO, or one that the definitions before it reach through `super()` without
//! invalidating the property themselves. A property getter or a helper that reads the property is
//! the function reported; the functions calling it are not.

use super::{CacheEvents, OpenCall, StaleWrite};
use crate::{CallerSites, CheckContext, ModuleUnit};
use heki_ast::{Place, Span};
use heki_diagnostics::{Diagnostic, FoldKey};
use heki_effect::Asker;
use heki_effect::{
    CacheEvent, FuncKey, Hold, Holds, ProjectDecls, ProjectIndex, ReadKind, TypedFieldReadSite,
};
use heki_ir::BlockId;
use heki_kb::EffectiveEcosystemKb;
use heki_semantic::mangling;
use rustc_hash::{FxHashMap, FxHashSet};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// A read of an attribute that is a `@cached_property` of a class the read object may be an
/// instance of.
struct CachedRead<'a> {
    unit: &'a ModuleUnit<'a>,
    /// The function the read is in, as the source holds it: the one around a comprehension
    /// for a read in the comprehension ([`heki_ir::source_scope`]), so that the report names
    /// the same function whatever the target version.
    reader: FuncKey,
    site: &'a TypedFieldReadSite,
    /// The code the reader is in: the subclasses whose instances it may hold, and the tier of
    /// the writes it reads after ([`StaleWrite::read_exact_for`]).
    asker: Asker,
    /// `(class, getter)`: the classes the read object may be ([`CachedReads::object_classes`])
    /// whose instances run a `@cached_property` getter for the attribute.
    props: Vec<(String, FuncKey)>,
    /// No value the getter computed before the reader removed the entry may be at the read: only
    /// one a store put back, one a read of the reader computed that a write or call since may
    /// have made stale, an open one a `self` call heki cannot tell about may have left, or one
    /// from before that may remain after a function handed the instance ([`holding_at_reads`]).
    /// The exact claim does not hold for those.
    after_removal: bool,
}

/// What the entry of a cached property may hold at each read of it, by the read's span
/// ([`holding_at_reads`]).
type HoldingAtReads = FxHashMap<Span, Holds>;

/// What the entry of `attr` may hold at each read of `self.<attr>` in the method `reader`
/// (defined in `path`), also with `getattr` or `hasattr` and the name, by the read's span
/// ([`Holds`]). A read after the method removed the entry
/// on every path to it, with nothing stored back since, computes the value from the attributes
/// as they are then (`self.__dict__.pop("config", None)`, then `return self.config`), and a
/// later read gets that value, which a write or call between them may have made stale. The
/// method's `MUT101` facts decide it ([`CacheEvents`]), joined over the definitions that make
/// the read.
fn holding_at_reads<'a>(
    index: &'a ProjectIndex,
    sites: &CallerSites<'a>,
    path: &Path,
    reader: &FuncKey,
    attr: &str,
) -> HoldingAtReads {
    let mut out = HoldingAtReads::default();
    for flow in index.cache_flows_in(path, reader) {
        let method = (path, reader);
        let events = CacheEvents::of(index, sites, method, flow, attr, OpenCall::MayInvalidate);
        for (b, block) in flow.blocks.iter().enumerate() {
            let b = BlockId(u32::try_from(b).unwrap_or(u32::MAX));
            let spans: FxHashMap<u32, Span> = (block.events.iter())
                .filter_map(|(i, event)| match event {
                    CacheEvent::LoadAttr(name, span) if flow.name(*name) == attr => {
                        Some((*i, *span))
                    }
                    _ => None,
                })
                .collect();
            for (i, at) in events.holding_at_reads(b) {
                if let Some(span) = spans.get(&i) {
                    let joined = out.entry(*span).or_default();
                    *joined = joined.join(at);
                }
            }
        }
    }
    out
}

/// What an instance of a project class runs: `MUT111` for the methods reading and writing a
/// cached property, `EFF117` for two methods writing one attribute.
pub(crate) struct MethodsRun {
    /// By the name the class holds each under (`_C__cache` of `def __cache`), the definitions
    /// along the class's MRO (its own first, then its project ancestors').
    defs: FxHashMap<String, Vec<FuncKey>>,
    /// The definitions that may call the next one of their name along the MRO through `super()`
    /// ([`heki_effect::ClassDecl::may_chain_to_next`]).
    chains_to_next: FxHashSet<FuncKey>,
    /// The definitions a class outside the project that defines their name comes before along
    /// the MRO ([`ProjectDecls::external_declares`]): `super()` in the definition before
    /// runs the library's, which calls no project definition (`dict.clear` between `Mixin.clear`
    /// and `Base.clear` of `Child(Mixin, dict, Base)`).
    behind_library: FxHashSet<FuncKey>,
    /// By name, how many of its definitions come before the first project class whose body
    /// binds the name to a value ([`heki_effect::ClassDecl::binds_value`], `is_searchable = True`
    /// in a mixin): reading the name on an instance finds that value, so it runs none of the
    /// definitions after it.
    replaced_after: FxHashMap<String, usize>,
    /// A possible replacement lets a later method run on some paths only. Its writes
    /// cannot establish that the instance runs the writer.
    uncertain_after: FxHashMap<String, usize>,
}

impl MethodsRun {
    fn of(decls: &ProjectDecls, kb: &EffectiveEcosystemKb, class: &str) -> Self {
        Self::among(decls, kb, class, |c| decls.methods_of(c))
    }

    /// The part that tells of `method`, by its name alone: asked of many classes about one method,
    /// it does not read every method of each.
    pub(crate) fn of_method(
        decls: &ProjectDecls,
        kb: &EffectiveEcosystemKb,
        class: &str,
        method: &FuncKey,
    ) -> Self {
        let name = mangling::member_name(&method.qualname);
        Self::among(decls, kb, class, |c| decls.methods_held_as(c, &name))
    }

    /// `methods`: the methods of a class along the MRO to tell of.
    fn among(
        decls: &ProjectDecls,
        kb: &EffectiveEcosystemKb,
        class: &str,
        methods: impl Fn(&str) -> Vec<FuncKey>,
    ) -> Self {
        let mut defs: FxHashMap<String, Vec<FuncKey>> = FxHashMap::default();
        let mut chains_to_next = FxHashSet::default();
        let mut behind_library = FxHashSet::default();
        let mut replaced_after = FxHashMap::default();
        let mut uncertain_after = FxHashMap::default();
        // A wide base may contribute thousands of attributes to every subclass.
        // Only a name with a method in this MRO needs a cut in the chain.
        let mut classes = Vec::new();
        for c in decls.mro_of(class) {
            let methods = methods(&c);
            for key in &methods {
                defs.entry(mangling::member_name(&key.qualname).into_owned())
                    .or_default();
            }
            classes.push((c, methods));
        }
        // The names a class outside the project defines after the last project definition.
        let mut barred: FxHashSet<String> = FxHashSet::default();
        for (c, methods) in classes {
            let Some(decl) = decls.class_decl(&c) else {
                let defined = defs.iter().filter(|(name, keys)| {
                    !keys.is_empty() && decls.external_declares(&c, name, kb)
                });
                barred.extend(defined.map(|(name, _)| name.clone()));
                continue;
            };
            let mut record = |name: &str, before| {
                let cut = if decl.binds_value(name) {
                    &mut replaced_after
                } else {
                    &mut uncertain_after
                };
                cut.entry(name.to_owned()).or_insert(before);
            };
            if decl.possible_replacements.len() < defs.len() {
                for name in &decl.possible_replacements {
                    if let Some(keys) = defs.get(name.as_ref()) {
                        record(name, keys.len());
                    }
                }
            } else {
                for (name, keys) in &defs {
                    if decl.may_replace_method(name) {
                        record(name, keys.len());
                    }
                }
            }
            // A class body defining the name twice may leave bound a definition that does not
            // call the next one through `super()`, which `may_chain_to_next` joins over both.
            for name in decl.names_defined_more_than_once() {
                if let Some(keys) = defs.get(name) {
                    record(name, keys.len() + 1);
                }
            }
            for key in methods {
                if decl.may_chain_to_next.contains(own_name(&key.qualname)) {
                    chains_to_next.insert(key.clone());
                }
                let name = mangling::member_name(&key.qualname);
                if barred.remove(name.as_ref()) {
                    behind_library.insert(key.clone());
                }
                defs.get_mut(name.as_ref())
                    .expect("method in the MRO")
                    .push(key);
            }
        }
        Self {
            defs,
            chains_to_next,
            behind_library,
            replaced_after,
            uncertain_after,
        }
    }

    /// Called for a reachable writer. A value on just one path of an earlier class body
    /// can still hide it, even between two definitions linked by a call through `super()`.
    fn unshadowed(&self, writer: &FuncKey) -> bool {
        let name = mangling::member_name(&writer.qualname);
        self.uncertain_after
            .get(name.as_ref())
            .is_none_or(|&before| self.defs[name.as_ref()][..before].contains(writer))
    }

    /// The definitions of `name` an instance may run, in MRO order: those before a class body
    /// that binds the name to a value.
    fn reachable(&self, name: &str) -> &[FuncKey] {
        let defs = self.defs.get(name).map_or(&[][..], Vec::as_slice);
        let end = self.replaced_after.get(name).map_or(defs.len(), |&n| n);
        &defs[..end]
    }

    /// The method an instance runs for `name`: the first definition along the MRO, unless a class
    /// body before it binds the name to a value.
    fn first(&self, name: &str) -> Option<&FuncKey> {
        self.reachable(name).first()
    }

    /// Whether `method` is a definition along the MRO, whether an instance runs it or not (a
    /// function nested in a method is none).
    pub(crate) fn defines(&self, method: &FuncKey) -> bool {
        let name = mangling::member_name(&method.qualname);
        (self.defs.get(name.as_ref())).is_some_and(|defs| defs.contains(method))
    }

    /// The definitions an instance runs before `method`, when it runs `method`: none when
    /// `method` is the first definition of its name along the MRO, else each definition before
    /// it, each calling the next one: through `super()` or `super(Owner, obj)`, which along the
    /// instance's MRO is the next definition whatever class its own bases put after it
    /// ([`heki_effect::ClassDecl::may_chain_to_next`]) unless a library class defining the name
    /// comes between ([`Self::behind_library`]), or by naming it on `self`. `None` when an
    /// instance does not run it: a definition before it replaces it without calling the next
    /// one, a class body before it binds the name to a value ([`Self::reachable`]), or it is no
    /// definition along the MRO.
    pub(crate) fn runs_after(&self, index: &ProjectIndex, method: &FuncKey) -> Option<&[FuncKey]> {
        let defs = self.reachable(&mangling::member_name(&method.qualname));
        let at = defs.iter().position(|d| d == method)?;
        let calls_next = |pair: &[FuncKey]| {
            self.chains_to_next.contains(&pair[0]) && !self.behind_library.contains(&pair[1])
                || index.file_of(&pair[0]).is_some_and(|path| {
                    index.calls_in(path, &pair[0]).any(|site| {
                        site.recv_is_self
                            && site.project_callees().iter().any(|bc| bc.callee == pair[1])
                    })
                })
        };
        defs[..=at]
            .windows(2)
            .all(calls_next)
            .then_some(&defs[..at])
    }

    /// Whether `method` runs on an instance and can leave the cached property `prop` stale
    /// there: an instance runs it ([`Self::runs_after`]), and no definition it runs before
    /// invalidates `prop` itself whenever it returns (as for a private helper whose every
    /// caller does, `MUT101`).
    fn runs_stale(&self, index: &ProjectIndex, method: &FuncKey, prop: &str) -> bool {
        self.runs_after(index, method).is_some_and(|before| {
            !(before.iter()).any(|d| {
                (index.summary(d)).is_some_and(|s| s.invalidates_cached_on_every_return(prop))
            })
        })
    }

    /// Whether an instance runs `method` when it is a definition along the MRO: a function that
    /// is none (nested in a method) runs on the instance its method runs on.
    pub(crate) fn may_run(&self, index: &ProjectIndex, method: &FuncKey) -> bool {
        !self.defines(method) || self.runs_after(index, method).is_some()
    }
}

/// The last part of a dotted name: a method's own name, a class's name without its module.
fn own_name(dotted: &str) -> &str {
    dotted.rsplit_once('.').map_or(dotted, |(_, own)| own)
}

/// The project classes (the writer's own and its project subclasses whose instances the code
/// `asker` names may hold) an instance of which runs `writer` and can have the cached property
/// `prop` left stale by it (see [`MethodsRun::runs_stale`]).
pub(super) fn classes_running(
    index: &ProjectIndex,
    decls: &ProjectDecls,
    kb: &EffectiveEcosystemKb,
    writer: &FuncKey,
    prop: &str,
    asker: Asker,
) -> BTreeSet<String> {
    let class = writer
        .qualname
        .rsplit_once('.')
        .map(|(owner, _)| format!("{}.{owner}", writer.module));
    class
        .into_iter()
        .flat_map(|class| std::iter::once(class.clone()).chain(decls.subclasses_of(&class, asker)))
        .filter(|c| MethodsRun::of_method(decls, kb, c, writer).runs_stale(index, writer, prop))
        .collect()
}

/// The `self` attributes each cached property getter reads on the instances of exactly one class
/// that runs a reader ([`super::reads_in`] along the class's MRO). Only the classes binding a name
/// some `self` call or property read names decide what a walk finds, so one walk serves every
/// class whose such classes agree (the leaf subclasses of one base, each defining other methods).
struct ReadsOn<'r, 's> {
    sites: &'r CallerSites<'s>,
    /// The names of the project definitions `self` calls and property reads may run.
    called: Option<FxHashSet<String>>,
    by_class: FxHashMap<(&'r FuncKey, &'r str), usize>,
    by_classes: FxHashMap<(&'r FuncKey, super::InstanceClasses), usize>,
    walked: Vec<FxHashSet<&'s str>>,
}

impl<'r, 's> ReadsOn<'r, 's> {
    fn new(sites: &'r CallerSites<'s>) -> Self {
        Self {
            sites,
            called: None,
            by_class: FxHashMap::default(),
            by_classes: FxHashMap::default(),
            walked: Vec::new(),
        }
    }

    fn of(
        &mut self,
        cx: &CheckContext<'s>,
        getter: &'r FuncKey,
        class: &'r str,
    ) -> &FxHashSet<&'s str> {
        let at = match self.by_class.get(&(getter, class)) {
            Some(&at) => at,
            None => {
                let sites = self.sites.get();
                let called = self.called.get_or_insert_with(|| {
                    let self_sites = sites.every().flatten().filter(|(_, s)| s.recv_is_self);
                    (self_sites.flat_map(|(_, s)| s.project_callees()))
                        .map(|bc| mangling::member_name(&bc.callee.qualname).into_owned())
                        .collect()
                });
                let getter_name = mangling::member_name(&getter.qualname);
                let classes = super::InstanceClasses::along(cx.decls, class)
                    .binding(cx.decls, |name| {
                        called.contains(name) || name == getter_name
                    });
                let walked = &mut self.walked;
                let at = *(self.by_classes.entry((getter, classes))).or_insert_with_key(
                    |(getter, classes)| {
                        walked.push(super::reads_in(cx.index, cx.decls, sites, getter, classes));
                        walked.len() - 1
                    },
                );
                self.by_class.insert((getter, class), at);
                at
            }
        };
        &self.walked[at]
    }
}

/// The reads of cached properties in the checked functions.
#[derive(Default)]
pub(super) struct CachedReads<'a> {
    reads: Vec<CachedRead<'a>>,
    lineages: FxHashMap<String, MethodsRun>,
}

impl<'a> CachedReads<'a> {
    pub(super) fn of(cx: &CheckContext<'a>, by_caller: &CallerSites<'a>) -> Self {
        let mut out = Self::default();
        let sites = cx
            .units
            .iter()
            .filter(|unit| cx.enabled("MUT111", unit))
            .flat_map(|unit| {
                let path = unit.input.path.as_path();
                (cx.index.own_file(&unit.input).into_iter())
                    .flat_map(|file| &file.local_functions)
                    .filter(move |(reader, _)| cx.index.file_of(reader) == Some(path))
                    .flat_map(move |(reader, s)| {
                        s.typed_field_read_sites
                            .iter()
                            .filter(|site| !site.class_object)
                            .map(move |site| (unit, reader, site))
                    })
            });
        // The reads of `self.<attr>` after the reader removed the entry, by reader and name:
        // each method's facts are read once, whatever number of reads it makes.
        let mut after_removal: FxHashMap<(&FuncKey, &str), HoldingAtReads> = FxHashMap::default();
        for (unit, reader, site) in sites {
            let asker = Asker::of(unit.input.test_module);
            let classes = out.object_classes(cx, reader, site, asker);
            let props = out.cached_properties(cx, &classes, &site.attr);
            if props.is_empty() {
                continue;
            }
            // A read heki has no facts for may find a value computed before.
            let before = Holds::of(Hold::Kept);
            let by_name = matches!(
                site.kind,
                ReadKind::DirectAttr | ReadKind::GetAttr | ReadKind::HasAttr
            );
            let at = if by_name && site.obj_params == 1 {
                let path = unit.input.path.as_path();
                let at = (after_removal.entry((reader, site.attr.as_str()))).or_insert_with(|| {
                    holding_at_reads(cx.index, by_caller, path, reader, &site.attr)
                });
                at.get(&site.span).copied().unwrap_or(before)
            } else {
                before
            };
            if at.stale_possible() {
                out.reads.push(CachedRead {
                    unit,
                    reader: FuncKey {
                        module: reader.module.clone(),
                        qualname: heki_ir::source_scope(&reader.qualname).into_owned(),
                    },
                    site,
                    asker,
                    props,
                    after_removal: !at.has(Hold::Kept),
                });
            }
        }
        out
    }

    /// The classes the object `site` reads may be (R2): the read's class and each project
    /// subclass whose instances the code `asker` names may hold. A read of the first parameter
    /// alone (`self`) in a method reads an instance running that method: not one of a subclass
    /// replacing it without calling it through `super()`.
    fn object_classes(
        &mut self,
        cx: &CheckContext<'_>,
        reader: &FuncKey,
        site: &TypedFieldReadSite,
        asker: Asker,
    ) -> Vec<String> {
        let class = &site.class_qualname;
        let mut classes: Vec<String> = std::iter::once(class.clone())
            .chain(cx.decls.subclasses_of(class, asker))
            .collect();
        if site.obj_params == 1 {
            classes.retain(|c| self.lineage(cx, c).may_run(cx.index, reader));
        }
        classes
    }

    /// What an instance of `class` runs, read once.
    fn lineage(&mut self, cx: &CheckContext<'_>, class: &str) -> &MethodsRun {
        (self.lineages.entry(class.to_owned()))
            .or_insert_with(|| MethodsRun::of(cx.decls, cx.kb, class))
    }

    /// The `@cached_property` getters an instance of each of `classes` runs for the attribute
    /// `attr`, with that class.
    fn cached_properties(
        &mut self,
        cx: &CheckContext<'_>,
        classes: &[String],
        attr: &str,
    ) -> Vec<(String, FuncKey)> {
        let mut out = Vec::new();
        for c in classes {
            let lineage = self.lineage(cx, c);
            if let Some(getter) = lineage.first(attr)
                && cx
                    .index
                    .summary(getter)
                    .is_some_and(|s| s.is_cached_property)
            {
                out.push((c.clone(), getter.clone()));
            }
        }
        out
    }

    /// The stale writes reaching `read`, each with the class of the read object it reaches on:
    /// an instance of the class runs the getter and the write ([`MethodsRun::runs_stale`]), and
    /// the getter reads the written attribute on an instance of that class, each `self` call
    /// running the definition its MRO finds ([`ReadsOn`]). A definition of a class outside that
    /// MRO (a sibling subclass, or a subclass replacing the reader) reads nothing for it.
    fn reaching<'r, 's>(
        &'r self,
        cx: &CheckContext<'s>,
        read: &'r CachedRead<'_>,
        stale: &'r FxHashMap<&FuncKey, Vec<&'r StaleWrite>>,
        reads_on: &mut ReadsOn<'r, 's>,
    ) -> Vec<(&'r str, &'r StaleWrite, bool)> {
        let mut out = Vec::new();
        for (class, getter) in &read.props {
            let lineage = &self.lineages[class];
            let running: Vec<&StaleWrite> = (stale.get(getter).into_iter().flatten().copied())
                .filter(|w| lineage.runs_stale(cx.index, &w.writer, &read.site.attr))
                .collect();
            if running.is_empty() {
                continue;
            }
            let reads = reads_on.of(cx, getter, class);
            let read_on_reader = running
                .into_iter()
                .filter(|w| reads.contains(w.attr.as_str()));
            out.extend(read_on_reader.map(|w| {
                let exact = w.read_exact_for(read.asker) && lineage.unshadowed(&w.writer);
                (class.as_str(), w, exact)
            }));
        }
        out
    }

    /// `MUT111`'s exact claim about `read`: every class the read object may be (the read's class
    /// and each project subclass the reader's code may hold, R2) gets the property from a
    /// `@cached_property` getter and runs a write of it reaching the read ([`Self::reaching`])
    /// whose `MUT101` report is exact. A read of `self` may also read another object, so the
    /// classes a replacing subclass leaves out of [`Self::object_classes`] count here, and the
    /// claim does not hold for them. Nor does it for a read that may find no value computed
    /// before the reader removed the entry ([`CachedRead::after_removal`]), or of an object that
    /// is one candidate.
    fn exact_read(
        cx: &CheckContext<'_>,
        read: &CachedRead<'_>,
        reaching: &[(&str, &StaleWrite, bool)],
    ) -> bool {
        let class = &read.site.class_qualname;
        let classes =
            std::iter::once(class.clone()).chain(cx.decls.subclasses_of(class, read.asker));
        !(read.after_removal || read.site.candidate)
            && classes
                .into_iter()
                .all(|c| (reaching.iter()).any(|(rc, _, exact)| *rc == c && *exact))
    }

    /// The classes defining the cached properties read.
    pub(super) fn property_classes(&self) -> FxHashSet<String> {
        self.reads
            .iter()
            .flat_map(|r| &r.props)
            .filter_map(|(_, getter)| {
                let (owner, _) = getter.qualname.rsplit_once('.')?;
                Some(format!("{}.{owner}", getter.module))
            })
            .collect()
    }

    /// One report per reading function and property name, at its first read a stale write
    /// reaches. The message names the first such write that runs on an instance of the read's
    /// own class when there is one, else the first; every write reaching one of its reads is a
    /// related location. Output folds the readers after the same writes
    /// ([`crate::fold_root_causes`]).
    pub(super) fn report<'s>(
        &self,
        cx: &CheckContext<'s>,
        stale: &FxHashMap<&FuncKey, Vec<&StaleWrite>>,
        sites: &CallerSites<'s>,
        out: &mut Vec<Diagnostic>,
    ) {
        /// A write can reach several reads. Keep its rank and property for the first
        /// read it reaches, even if a later read has a stronger guarantee.
        type Writes<'w> =
            BTreeMap<(&'w Path, Span, &'w FuncKey), ((Span, bool, bool), &'w StaleWrite)>;
        let mut found: BTreeMap<(&FuncKey, &str), (&ModuleUnit<'_>, Writes<'_>)> = BTreeMap::new();
        // Per reading function and property name, the reads whose every class runs an exact
        // stale write.
        let mut exact_reads: FxHashSet<(&FuncKey, &str, Span)> = FxHashSet::default();
        let mut reads_on = ReadsOn::new(sites);
        for read in &self.reads {
            let reaching = self.reaching(cx, read, stale, &mut reads_on);
            if reaching.is_empty() {
                continue;
            }
            if Self::exact_read(cx, read, &reaching) {
                exact_reads.insert((&read.reader, read.site.attr.as_str(), read.site.span));
            }
            let (_, writes) = found
                .entry((&read.reader, read.site.attr.as_str()))
                .or_insert_with(|| (read.unit, Writes::new()));
            for (class, w, exact) in reaching {
                let rank = (read.site.span, class != read.site.class_qualname, !exact);
                let slot = writes
                    .entry((w.path.as_path(), w.span, &w.writer))
                    .or_insert((rank, w));
                *slot = std::cmp::min_by_key(*slot, (rank, w), |(rank, _)| *rank);
            }
        }
        for ((reader, attr), (unit, writes)) in found {
            // Among the writers reaching the reported read, prefer its own class,
            // then a proven writer on that class.
            let &((span, _, uncertain), named) = writes
                .values()
                .min_by_key(|(rank, _)| *rank)
                .expect("a read is recorded only with a stale write");
            let exact = !uncertain && exact_reads.contains(&(reader, attr, span));
            let writer = &named.writer.qualname;
            let class_qualname = cx
                .index
                .summary(&named.prop)
                .and_then(|ps| ps.owner_class_qualname.as_deref())
                .unwrap_or_default();
            // Readers of the same property after the same writes share a fix at those writes.
            let fold_key = FoldKey {
                text: format!("{class_qualname}.{attr}"),
                places: (writes.keys())
                    .map(|(path, span, _)| Place::new(*path, *span))
                    .collect(),
            };
            let related = writes
                .values()
                .map(|(_, w)| {
                    cx.related_at(
                        w.path.as_path(),
                        w.span,
                        format!(
                            "`{}` changes `self.{}` without invalidating `{attr}`",
                            w.writer.qualname, w.attr
                        ),
                    )
                })
                .collect();
            if let Some(d) = cx.emit(
                out,
                "MUT111",
                unit,
                span,
                &reader.qualname,
                format!("{class_qualname}.{attr}"),
                format!(
                    "`{}` reads `{attr}`, which `{writer}` can leave stale",
                    reader.qualname
                ),
                Some(format!(
                    "invalidate it in `{writer}` after the change, compute it without caching, or read it only before `{writer}` runs"
                )),
                &[],
            ) {
                d.related = related;
                d.certainty = crate::premises::tier("MUT111", exact).at_most(d.certainty);
                d.fold_key = Some(fold_key);
                d.key_qualname = Some(format!("{class_qualname}.{attr}"));
            }
        }
    }
}
