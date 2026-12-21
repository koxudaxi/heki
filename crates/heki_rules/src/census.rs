//! The census contract candidates are drawn from (`heki recommend`): per project class
//! attribute, the functions writing it outside the initialization of their own instance, the
//! initializers writing it, and the functions reading it; per project class, the modules using
//! it; per project module, its functions, those reaching a blocking effect, and those reaching
//! code heki does not see ([`ProjectIndex::reaching_blind_spots`]). Each module also lists its
//! functions reaching a read of the environment, and the writers give each class's methods that
//! change their object ([`Census::mutators`]).
//!
//! The sites are each function's own typed read sites and the typed write sites of its summary,
//! which every summary keeps for every project class whatever the contracts, so the census is a
//! pass over the index and computes no fact of its own. A write is counted in the function the
//! contracts judge it in: a private helper's writes are its callers', on the objects they hand it.
//! It is keyed by the class heki types the accessed object with, not the class defining the
//! attribute: a write on an instance of a subclass is the subclass's.
//! Without an ownership contract the summaries keep no write into an entry of an attribute's
//! container (`obj.attr["k"].append(v)`) and do not answer whether a write constructs its
//! object; a contract trial, which declares the contracts, sees those.

use crate::eff_rules::reads_environment;
use crate::mut_rules::{
    Delegations, below_on_chain_hops, binds_receiver, function_keys, judges_write_in_chain,
    keeps_accesses, write_holder_chain,
};
use crate::{SitesByCaller, sites_by_caller};
use heki_ast::Span;
use heki_effect::{
    BLOCKING_EFFECTS, CallHop, EffectSummary, FuncKey, ObjectTarget, ProjectDecls, ProjectIndex,
    WriteKind, initializes_own_self,
};
use heki_kb::{EffectiveEcosystemKb, ExecEffectKind};
use rustc_hash::{FxHashMap, FxHashSet};
use serde::Serialize;
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

/// One function's accesses of one attribute: where the first is, and how many there are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Accesses<'i> {
    pub function: &'i FuncKey,
    pub path: &'i Path,
    /// The first access in source order.
    pub first: Span,
    pub sites: usize,
    /// Every access is through the receiver of the method making it (`self.attr`, `cls.attr`),
    /// which `own-receiver = "allow"` allows.
    pub own_receiver: bool,
}

/// The functions below the one a write is judged in on its chain, outermost first, each with its
/// file: the private helpers handing it the write. Empty for a write its own code makes.
pub type Chain<'i> = Vec<(&'i FuncKey, &'i Path)>;

/// One function's writes of one attribute outside the initialization of its own instance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Writes<'i> {
    pub accesses: Accesses<'i>,
    /// Some write rebinds or deletes the attribute (`obj.attr = v`, `setattr`, `__dict__`).
    pub rebinds: bool,
    /// Some write changes the attribute's object in place (`obj.attr.append(v)`, also through a
    /// local alias).
    pub in_place: bool,
    /// Every write is of an object the function constructs itself and fills before anyone else
    /// holds it (a factory).
    pub fresh: bool,
    /// The chains of its writes, each once: the contracts allow a write when any function on
    /// its chain (the function, then its chain) is an allowed writer.
    pub chains: Vec<Chain<'i>>,
}

/// What the project does with one attribute of one class.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttributeUse<'i> {
    /// The class heki types the accessed objects with, fully qualified.
    pub class: &'i str,
    pub attr: &'i str,
    /// The functions writing it outside the initialization of their own instance, sorted.
    pub writers: Vec<Writes<'i>>,
    /// The initializers (`__init__`, `__post_init__`, ...) of the class writing it on their own
    /// instance, sorted.
    pub initializers: Vec<Accesses<'i>>,
    /// The functions reading it, sorted. A read through a protocol declaring the attribute is
    /// the protocol's, as the contracts judge it.
    pub readers: Vec<Accesses<'i>>,
    /// The methods whose code, or a private helper it runs, writes it only through their own
    /// receiver outside the initialization of their instance, not only on objects they construct,
    /// sorted: each changes the object it is called on, wherever the contracts judge the write.
    pub receiver_writers: Vec<&'i FuncKey>,
}

/// The modules using one project class: constructing it, or reading or writing an attribute of
/// an instance of it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ClassUse<'i> {
    pub class: &'i str,
    /// Sorted.
    pub modules: Vec<&'i str>,
}

/// The functions of one project module, and what they reach.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModuleUse<'i> {
    pub module: &'i str,
    pub path: &'i Path,
    /// The module's functions and methods, its body left out, sorted.
    pub functions: Vec<&'i FuncKey>,
    /// The functions reaching a blocking effect (`effect-boundaries`' `blocking`), sorted.
    pub blocking: Vec<&'i FuncKey>,
    /// Per execution effect kind, the functions (including `<module>`) reaching it, sorted.
    pub exec_effects: BTreeMap<ExecEffectKind, Vec<&'i FuncKey>>,
    /// The functions reaching a read of the environment that a boundary forbidding
    /// `reads-environment` reports, sorted, the module body (`<module>`) among them when it
    /// reaches one as the module is imported.
    pub environment: Vec<&'i FuncKey>,
    /// The functions reaching code heki does not see, sorted, the module body among them when it
    /// reaches some as the module is imported.
    pub unseen: Vec<&'i FuncKey>,
    /// Whether the module body reaches a blocking effect as the module is imported.
    pub body_blocking: bool,
}

/// The census of a project, each list sorted by its keys (the modules by name).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Census<'i> {
    pub attributes: Vec<AttributeUse<'i>>,
    pub classes: Vec<ClassUse<'i>>,
    pub modules: Vec<ModuleUse<'i>>,
}

/// The totals of a [`Census`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct CensusTotals {
    pub classes: usize,
    pub attributes: usize,
    pub write_sites: usize,
    pub initializer_sites: usize,
    pub read_sites: usize,
    pub modules: usize,
    pub functions: usize,
}

/// The accesses of one attribute while they are gathered, by function.
#[derive(Default)]
struct Gathered<'i> {
    writers: BTreeMap<&'i FuncKey, Writes<'i>>,
    initializers: BTreeMap<&'i FuncKey, Accesses<'i>>,
    readers: BTreeMap<&'i FuncKey, Accesses<'i>>,
    /// Per method, whether its code's writes are all through its own receiver, and all of
    /// objects it constructs.
    receiver_writes: BTreeMap<&'i FuncKey, (bool, bool)>,
}

impl<'i> Census<'i> {
    /// The census of `index`, whose blind spots and reads of the environment
    /// (`heki_rules::recommend_facts`) count for [`ModuleUse::unseen`] and
    /// [`ModuleUse::environment`] when it has them, judged by the catalog `kb`; `decls` are its
    /// declarations. Its typed writes propagate (`Facts::Recommend`).
    pub fn of(index: &'i ProjectIndex, decls: &ProjectDecls, kb: &EffectiveEcosystemKb) -> Self {
        assert!(
            index.propagates_typed_writes(),
            "the census reads the writes private helpers hand their callers"
        );
        let judging = Judging::of(index);
        let mut attributes: BTreeMap<(&str, &str), Gathered<'_>> = BTreeMap::new();
        let mut classes: BTreeMap<&str, FxHashSet<&str>> = BTreeMap::new();
        let mut modules: BTreeMap<&str, ModuleUse<'_>> = BTreeMap::new();
        let blocking: FxHashSet<_> = BLOCKING_EFFECTS.iter().collect();
        let unseen = index.reaching_blind_spots();
        let environment = index.functions_reaching("reaching_environment", |func| {
            (index.file_of(func))
                .and_then(|path| index.files[path].external_accesses.get(func))
                .is_some_and(|accesses| {
                    (accesses.iter()).any(|a| reads_environment(kb, a, false).is_some())
                })
        });
        let mut files: Vec<_> = index.files.values().collect();
        // A module's implementation before its stub: the module's entry shows the first.
        files.sort_by_key(|f| (&f.module_name, heki_effect::is_stub(&f.path), &f.path));
        for file in files {
            let path = file.path.as_path();
            let module = file.module_name.as_str();
            // A module defined twice (a stub and its implementation) counts its functions once,
            // in the file defining them.
            let mut functions: Vec<_> = (file.local_functions.iter())
                .filter(|(f, _)| index.file_of(f) == Some(path))
                .collect();
            functions.sort_by(|a, b| a.0.cmp(b.0));
            // A file heki could not read defines no function, not even its body.
            if functions.is_empty() {
                continue;
            }
            // A module defined by an implementation and its stub is one entry; each function
            // counts in the file defining it.
            let census = modules.entry(module).or_insert(ModuleUse {
                module,
                path,
                functions: Vec::new(),
                blocking: Vec::new(),
                exec_effects: BTreeMap::new(),
                environment: Vec::new(),
                unseen: Vec::new(),
                body_blocking: false,
            });
            for &(function, local) in &functions {
                let binds = decls.function_decl(function).is_some_and(binds_receiver);
                let at = (module, path, function, binds);
                gather(&judging, &mut attributes, &mut classes, at, local);
                if environment.contains(function) {
                    census.environment.push(function);
                }
                if unseen.contains(function) {
                    census.unseen.push(function);
                }
                let mut reaches_blocking = false;
                if let Some(s) = index.summary(function) {
                    for &effect in s
                        .direct_exec_effects
                        .iter()
                        .chain(&s.transitive_exec_effects)
                    {
                        if blocking.contains(&effect) {
                            reaches_blocking = true;
                        }
                        if matches!(
                            effect,
                            ExecEffectKind::BlockingDb
                                | ExecEffectKind::BlockingNet
                                | ExecEffectKind::BlockingFs
                        ) {
                            census
                                .exec_effects
                                .entry(effect)
                                .or_default()
                                .push(function);
                        }
                    }
                }
                if function.qualname == "<module>" {
                    census.body_blocking = reaches_blocking;
                    continue;
                }
                census.functions.push(function);
                if reaches_blocking {
                    census.blocking.push(function);
                }
            }
            for site in &file.call_sites {
                if let Some(class) = &site.constructs {
                    classes.entry(class).or_default().insert(module);
                }
            }
        }
        Self {
            attributes: attributes
                .into_iter()
                .map(|((class, attr), g)| AttributeUse {
                    class,
                    attr,
                    writers: g.writers.into_values().collect(),
                    initializers: g.initializers.into_values().collect(),
                    readers: g.readers.into_values().collect(),
                    receiver_writers: (g.receiver_writes.into_iter())
                        .filter(|&(_, (own, fresh))| own && !fresh)
                        .map(|(method, _)| method)
                        .collect(),
                })
                .collect(),
            classes: classes
                .into_iter()
                .map(|(class, modules)| {
                    let mut modules: Vec<_> = modules.into_iter().collect();
                    modules.sort_unstable();
                    ClassUse { class, modules }
                })
                .collect(),
            modules: (modules.into_values())
                .map(|mut m| {
                    m.functions.sort_unstable();
                    m.blocking.sort_unstable();
                    for fns in m.exec_effects.values_mut() {
                        fns.sort_unstable();
                        fns.dedup();
                    }
                    m.environment.sort_unstable();
                    m.unseen.sort_unstable();
                    m
                })
                .collect(),
        }
    }

    /// Per project class, fully qualified, the methods defined on it that change their object
    /// once it is constructed, sorted: each writes an attribute of the class through its own
    /// receiver (`self.items.append(x)`, `self.state = s`), itself or through the private helpers
    /// that hand it their writes, outside the initialization of its instance. A special method (`__setitem__`) runs without a call naming it, and a method a
    /// decorator replaces (a property, a setter), a class method and a static method change no
    /// object a call is made on: none of them is one. `decls` are the project's declarations.
    pub fn mutators(&self, decls: &ProjectDecls) -> BTreeMap<&'i str, Vec<&'i FuncKey>> {
        let mut out: BTreeMap<&str, Vec<&FuncKey>> = BTreeMap::new();
        for a in &self.attributes {
            for &method in &a.receiver_writers {
                let (class, name) = method.qualname.rsplit_once('.').unwrap_or_default();
                let defined_on = (a.class.strip_prefix(method.module.as_str()))
                    .and_then(|rest| rest.strip_prefix('.'));
                let special = name.starts_with("__") && name.ends_with("__");
                let called = decls.function_decl(method).is_some_and(|d| {
                    binds_receiver(d) && !d.is_classmethod && !d.is_property && d.called_as_defined
                });
                if defined_on == Some(class) && !special && called {
                    out.entry(a.class).or_default().push(method);
                }
            }
        }
        for methods in out.values_mut() {
            methods.sort_unstable();
            methods.dedup();
        }
        out
    }

    /// The counts over the whole project.
    pub fn totals(&self) -> CensusTotals {
        let sites = |a: &[Accesses<'_>]| a.iter().map(|a| a.sites).sum::<usize>();
        CensusTotals {
            classes: self.classes.len(),
            attributes: self.attributes.len(),
            write_sites: (self.attributes.iter())
                .flat_map(|a| &a.writers)
                .map(|w| w.accesses.sites)
                .sum(),
            initializer_sites: self.attributes.iter().map(|a| sites(&a.initializers)).sum(),
            read_sites: self.attributes.iter().map(|a| sites(&a.readers)).sum(),
            modules: self.modules.len(),
            functions: self.modules.iter().map(|m| m.functions.len()).sum(),
        }
    }
}

/// What tells the function a write is judged in, as the contracts judging accesses by the call
/// graph judge it ([`judges_write_in`]): a private helper hands its writes to its callers.
struct Judging<'i> {
    index: &'i ProjectIndex,
    sites: SitesByCaller<'i>,
    keys_by_fqn: FxHashMap<String, FuncKey>,
    delegations: Delegations,
}

impl<'i> Judging<'i> {
    fn of(index: &'i ProjectIndex) -> Self {
        Self {
            index,
            sites: sites_by_caller(index),
            keys_by_fqn: function_keys(index),
            delegations: Delegations::default(),
        }
    }

    /// The function judging a write of `function`'s summary, with the span of the code making it.
    fn judge(
        &self,
        function: &'i FuncKey,
        via_chain: &[Arc<CallHop>],
        place_span: Span,
        kind: WriteKind,
    ) -> Option<(&'i FuncKey, Span)> {
        let (owner, span) = write_holder_chain(self.index, function, via_chain, place_span);
        let keeps = |k: &FuncKey| keeps_accesses(self.index, &self.sites, k, &self.delegations);
        judges_write_in_chain(&self.keys_by_fqn, owner, via_chain, kind, keeps)
            .then_some((owner, span))
    }

    /// The chain of a write below the function holding it ([`below_on_chain_hops`]).
    fn chain(&self, via_chain: &[Arc<CallHop>]) -> Chain<'i> {
        (below_on_chain_hops(&self.keys_by_fqn, via_chain))
            .filter_map(|k| {
                let path = self.index.file_of(k)?;
                let (key, _) = self
                    .index
                    .files
                    .get(path)?
                    .local_functions
                    .get_key_value(k)?;
                Some((key, path))
            })
            .collect()
    }
}

/// Add the typed accesses of `function` (in `module`, file `path`; `binds_receiver`: it is a
/// method binding a receiver; `local` its own summary). A write is the function's that the
/// contracts judge it in: a private helper's writes are its callers', on the objects they hand
/// it ([`Judging`]). An access in a class statement the module body runs is the class's
/// ([`ProjectIndex::owner_at`]), as the contracts judge it.
fn gather<'i>(
    judging: &Judging<'i>,
    attributes: &mut BTreeMap<(&'i str, &'i str), Gathered<'i>>,
    classes: &mut BTreeMap<&'i str, FxHashSet<&'i str>>,
    (module, path, function, binds_receiver): (&'i str, &'i Path, &'i FuncKey, bool),
    local: &'i EffectSummary,
) {
    let index = judging.index;
    // As the owner contracts judge `own-receiver`: an object that may be the receiver gets the
    // benefit of the doubt.
    let through_receiver = |obj: ObjectTarget| binds_receiver && obj.may_be_own_self();
    let access = |function: &'i FuncKey, span, count, obj| Accesses {
        function,
        path,
        first: span,
        sites: count,
        own_receiver: through_receiver(obj),
    };
    let add = |into: &mut Accesses<'i>, span: Span, count: usize, obj| {
        into.first = into.first.min(span);
        into.sites += count;
        into.own_receiver &= through_receiver(obj);
    };
    let mut seen_origins: FxHashSet<(&'i str, &'i str, &'i FuncKey, &'i heki_effect::OriginSite)> =
        FxHashSet::default();
    let mut record_write =
        |class: &'i str,
         attr: &'i str,
         kind: WriteKind,
         obj: ObjectTarget,
         fresh: bool,
         via_chain: &[Arc<CallHop>],
         place_span: Span,
         origins: Option<&'i [heki_effect::OriginSite]>| {
            let gathered = attributes.entry((class, attr)).or_default();
            let initializes = initializes_own_instance(function, local, class, obj);
            if binds_receiver && !initializes {
                let (own, is_fresh) = gathered
                    .receiver_writes
                    .entry(function)
                    .or_insert((true, true));
                *own &= through_receiver(obj);
                *is_fresh &= fresh;
            }
            let Some((owner, span)) = judging.judge(function, via_chain, place_span, kind) else {
                return;
            };
            let count = match origins {
                None => 1,
                Some(os) => os
                    .iter()
                    .filter(|o| seen_origins.insert((class, attr, owner, *o)))
                    .count(),
            };
            if initializes {
                match gathered.initializers.get_mut(function) {
                    Some(a) => add(a, span, count, obj),
                    None => {
                        let first = access(function, span, count, obj);
                        gathered.initializers.insert(function, first);
                    }
                }
                return;
            }
            let rebinds = kind.rebinds();
            let in_place = !rebinds;
            let chain = judging.chain(via_chain);
            match gathered.writers.get_mut(owner) {
                Some(w) => {
                    add(&mut w.accesses, span, count, obj);
                    w.rebinds |= rebinds;
                    w.in_place |= in_place;
                    w.fresh &= fresh;
                    if !w.chains.contains(&chain) {
                        w.chains.push(chain);
                    }
                }
                None => {
                    gathered.writers.insert(
                        owner,
                        Writes {
                            accesses: access(owner, span, count, obj),
                            rebinds,
                            in_place,
                            fresh,
                            chains: vec![chain],
                        },
                    );
                }
            }
        };
    // The writes its code makes, and those its private callees hand it.
    let summary = index.summary(function);
    for site in summary.iter().flat_map(|s| &s.typed_field_write_sites.own) {
        let class = site.class_qualname.as_str();
        if site.via_chain.is_empty() {
            classes.entry(class).or_default().insert(module);
        }
        if site.passed || site.kind.through_helper() {
            continue;
        }
        record_write(
            class,
            site.attr.as_str(),
            site.kind,
            ObjectTarget::May(site.obj_params),
            site.fresh,
            &site.via_chain,
            site.place.span,
            None,
        );
    }
    for site in summary
        .iter()
        .flat_map(|s| &s.typed_field_write_sites.delegated)
        .filter(|s| !s.passed && !s.kind.through_helper())
    {
        let place_span = site
            .origins
            .first()
            .map_or(Span { start: 0, end: 0 }, |o| o.place.span);
        record_write(
            site.class_qualname.as_str(),
            site.attr.as_str(),
            site.kind,
            site.obj,
            site.fresh,
            &site.via_chain,
            place_span,
            Some(site.origins.as_slice()),
        );
    }
    for site in local
        .typed_field_read_sites
        .iter()
        .filter(|s| s.counts_for_contracts())
    {
        let class = site.class_qualname.as_str();
        classes.entry(class).or_default().insert(module);
        let gathered = attributes.entry((class, site.attr.as_str())).or_default();
        let owner = index.owner_at(function, site.span);
        let obj = ObjectTarget::May(site.obj_params);
        match gathered.readers.get_mut(owner) {
            Some(a) => add(a, site.span, 1, obj),
            None => {
                gathered
                    .readers
                    .insert(owner, access(owner, site.span, 1, obj));
            }
        }
    }
}

/// Whether a write by `function` (its own summary `local`) of an object `obj`, an instance of
/// `class`, initializes its own instance: an initializer of `class` writing its `self`
/// ([`initializes_own_self`]), which the ownership contracts allow anyway.
fn initializes_own_instance(
    function: &FuncKey,
    local: &EffectSummary,
    class: &str,
    obj: ObjectTarget,
) -> bool {
    initializes_own_self(function, local, u64::from(obj.may_be_own_self()))
        && local.owner_class_qualname.as_deref().is_some_and(|owner| {
            class
                .strip_prefix(function.module.as_str())
                .and_then(|rest| rest.strip_prefix('.'))
                == Some(owner)
        })
}
