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

use super::{StaleWrite, invalidates};
use crate::{CheckContext, ModuleUnit};
use heki_ast::{Place, Span};
use heki_diagnostics::{Diagnostic, FoldKey};
use heki_effect::Asker;
use heki_effect::{FuncKey, ProjectDecls, ProjectIndex, TypedFieldReadSite};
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
    /// the writes it reads after ([`StaleWrite::exact_for`]).
    asker: Asker,
    /// `(class, getter)`: the classes the read object may be ([`CachedReads::object_classes`])
    /// whose instances run a `@cached_property` getter for the attribute.
    props: Vec<(String, FuncKey)>,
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
    /// the MRO ([`ProjectDecls::external_defines_for`]): `super()` in the definition before
    /// runs the library's, which calls no project definition (`dict.clear` between `Mixin.clear`
    /// and `Base.clear` of `Child(Mixin, dict, Base)`).
    behind_library: FxHashSet<FuncKey>,
}

impl MethodsRun {
    pub(crate) fn of(decls: &ProjectDecls, kb: &EffectiveEcosystemKb, class: &str) -> Self {
        let mut defs: FxHashMap<String, Vec<FuncKey>> = FxHashMap::default();
        let mut chains_to_next = FxHashSet::default();
        let mut behind_library = FxHashSet::default();
        // The names a class outside the project defines after the last project definition.
        let mut barred: FxHashSet<String> = FxHashSet::default();
        for c in decls.mro_of(class) {
            if !decls.is_project_class(&c) {
                let defined = defs
                    .keys()
                    .filter(|name| decls.external_defines_for(class, &c, name, kb));
                barred.extend(defined.cloned());
                continue;
            }
            let chains = decls.class_decl(&c).map(|d| &d.may_chain_to_next);
            for key in decls.methods_of(&c) {
                let own = key.qualname.rsplit_once('.').map_or("", |(_, own)| own);
                if chains.is_some_and(|names| names.contains(own)) {
                    chains_to_next.insert(key.clone());
                }
                let name = mangling::member_name(&key.qualname).into_owned();
                if barred.remove(&name) {
                    behind_library.insert(key.clone());
                }
                defs.entry(name).or_default().push(key);
            }
        }
        Self {
            defs,
            chains_to_next,
            behind_library,
        }
    }

    /// The method an instance runs for `name`: the first definition along the MRO.
    fn first(&self, name: &str) -> Option<&FuncKey> {
        self.defs.get(name).and_then(|d| d.first())
    }

    /// The definitions of the name of `method` along the MRO, when `method` is one of them.
    fn defs_of(&self, method: &FuncKey) -> Option<&[FuncKey]> {
        let defs = self
            .defs
            .get(mangling::member_name(&method.qualname).as_ref())?;
        defs.contains(method).then_some(defs.as_slice())
    }

    /// Whether `method` is a definition along the MRO, whether an instance runs it or not (a
    /// function nested in a method is none).
    pub(crate) fn defines(&self, method: &FuncKey) -> bool {
        self.defs_of(method).is_some()
    }

    /// The definitions an instance runs before `method`, when it runs `method`: none when
    /// `method` is the first definition of its name along the MRO, else each definition before
    /// it, each calling the next one: through `super()` or `super(Owner, obj)`, which along the
    /// instance's MRO is the next definition whatever class its own bases put after it
    /// ([`heki_effect::ClassDecl::may_chain_to_next`]) unless a library class defining the name
    /// comes between ([`Self::behind_library`]), or by naming it on `self`. `None` when an
    /// instance does not run it: a definition before it replaces it without calling the next
    /// one, or it is no definition along the MRO.
    pub(crate) fn runs_after(&self, index: &ProjectIndex, method: &FuncKey) -> Option<&[FuncKey]> {
        let defs = self.defs_of(method)?;
        let at = defs.iter().position(|d| d == method)?;
        let calls_next = |pair: &[FuncKey]| {
            self.chains_to_next.contains(&pair[0]) && !self.behind_library.contains(&pair[1])
                || index.file_of(&pair[0]).is_some_and(|path| {
                    index.files[path].call_sites.iter().any(|site| {
                        site.caller == pair[0]
                            && site.recv_is_self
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
    /// invalidates `prop` itself (as for a private helper whose every caller invalidates it,
    /// `MUT101`).
    fn runs_stale(&self, index: &ProjectIndex, method: &FuncKey, prop: &str) -> bool {
        self.runs_after(index, method).is_some_and(|before| {
            !(before.iter()).any(|d| index.summary(d).is_some_and(|s| invalidates(s, prop)))
        })
    }

    /// Whether an instance runs `method` when it is a definition along the MRO: a function that
    /// is none (nested in a method) runs on the instance its method runs on.
    pub(crate) fn may_run(&self, index: &ProjectIndex, method: &FuncKey) -> bool {
        !self.defines(method) || self.runs_after(index, method).is_some()
    }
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
        .filter(|c| MethodsRun::of(decls, kb, c).runs_stale(index, writer, prop))
        .collect()
}

/// The reads of cached properties in the checked functions.
#[derive(Default)]
pub(super) struct CachedReads<'a> {
    reads: Vec<CachedRead<'a>>,
    lineages: FxHashMap<String, MethodsRun>,
}

impl<'a> CachedReads<'a> {
    pub(super) fn of(cx: &CheckContext<'a>) -> Self {
        let mut out = Self::default();
        let sites = cx
            .units
            .iter()
            .filter(|unit| cx.enabled("MUT111", unit))
            .flat_map(|unit| {
                let path = unit.input.path.as_path();
                cx.index
                    .files
                    .get(path)
                    .into_iter()
                    .flat_map(|file| &file.local_functions)
                    .filter(move |(reader, _)| cx.index.file_of(reader) == Some(path))
                    .flat_map(move |(reader, s)| {
                        s.typed_field_read_sites
                            .iter()
                            .filter(|site| !site.class_object)
                            .map(move |site| (unit, reader, site))
                    })
            });
        for (unit, reader, site) in sites {
            let asker = Asker::of(unit.input.test_module);
            let classes = out.object_classes(cx, reader, site, asker);
            let props = out.cached_properties(cx, &classes, &site.attr);
            if !props.is_empty() {
                out.reads.push(CachedRead {
                    unit,
                    reader: FuncKey {
                        module: reader.module.clone(),
                        qualname: heki_ir::source_scope(&reader.qualname).into_owned(),
                    },
                    site,
                    asker,
                    props,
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

    /// `MUT111`'s exact claim about `read`: every class the read object may be (the read's class
    /// and each project subclass the reader's code may hold, R2) gets the property from a
    /// `@cached_property` getter and runs a write of it whose `MUT101` report is exact. A read of
    /// `self` may also read another object, so the classes a replacing subclass leaves out of
    /// [`Self::object_classes`] count here, and the claim does not hold for them.
    fn exact_read(
        &self,
        cx: &CheckContext<'_>,
        read: &CachedRead<'_>,
        stale: &FxHashMap<&FuncKey, Vec<StaleWrite<'_, '_>>>,
    ) -> bool {
        let class = &read.site.class_qualname;
        let classes =
            std::iter::once(class.clone()).chain(cx.decls.subclasses_of(class, read.asker));
        classes.into_iter().all(|c| {
            let Some((_, getter)) = read.props.iter().find(|(pc, _)| *pc == c) else {
                return false;
            };
            let lineage = &self.lineages[&c];
            stale.get(getter).into_iter().flatten().any(|w| {
                w.exact_for(read.asker)
                    && lineage.runs_stale(cx.index, &w.writer.key, &read.site.attr)
            })
        })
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
    pub(super) fn report(
        &self,
        cx: &CheckContext<'_>,
        stale: &FxHashMap<&FuncKey, Vec<StaleWrite<'_, '_>>>,
        out: &mut Vec<Diagnostic>,
    ) {
        /// Per write (by place): whether it runs on no instance of the read's own class.
        type Writes<'w> = BTreeMap<(&'w Path, Span, &'w FuncKey), (bool, &'w StaleWrite<'w, 'w>)>;
        let mut found: BTreeMap<(&FuncKey, &str), (Span, &ModuleUnit<'_>, Writes<'_>)> =
            BTreeMap::new();
        // Per reading function and property name, the reads whose every class runs an exact
        // stale write.
        let mut exact_reads: FxHashSet<(&FuncKey, &str, Span)> = FxHashSet::default();
        for read in &self.reads {
            if self.exact_read(cx, read, stale) {
                exact_reads.insert((&read.reader, read.site.attr.as_str(), read.site.span));
            }
            let mut writes = Writes::new();
            for (class, getter) in &read.props {
                let lineage = &self.lineages[class];
                let foreign = *class != read.site.class_qualname;
                let reaching = stale
                    .get(getter)
                    .into_iter()
                    .flatten()
                    .filter(|w| lineage.runs_stale(cx.index, &w.writer.key, &read.site.attr));
                for w in reaching {
                    let slot = writes
                        .entry((w.writer.path, w.span, &w.writer.key))
                        .or_insert((foreign, w));
                    slot.0 &= foreign;
                }
            }
            if writes.is_empty() {
                continue;
            }
            let entry = found
                .entry((&read.reader, read.site.attr.as_str()))
                .or_insert_with(|| (read.site.span, read.unit, Writes::new()));
            entry.0 = entry.0.min(read.site.span);
            for (place, (foreign, w)) in writes {
                entry.2.entry(place).or_insert((foreign, w)).0 &= foreign;
            }
        }
        for ((reader, attr), (span, unit, writes)) in found {
            // The write named is one on the read's own class when there is one, an exact one
            // first among those.
            let asker = Asker::of(unit.input.test_module);
            let &(_, named) = writes
                .values()
                .min_by_key(|(foreign, w)| (*foreign, !w.exact_for(asker)))
                .expect("a read is recorded only with a stale write");
            let exact = named.exact_for(asker) && exact_reads.contains(&(reader, attr, span));
            let writer = &named.writer.key.qualname;
            let class_qualname = cx
                .index
                .summary(&named.prop.key)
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
                        w.writer.path,
                        w.span,
                        format!(
                            "`{}` changes `self.{}` without invalidating `{attr}`",
                            w.writer.key.qualname, w.attr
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
            }
        }
    }
}
