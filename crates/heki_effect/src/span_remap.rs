//! Location-insensitive local fact comparison and exact span remapping for incremental cache
//! restore.
//!
//! Two local [`FileSummary`] values are compared by serializing every field canonically while
//! extracting `heki_ast::Span` struct values into a parallel list. When the non-span canonical
//! bytes match identically and every old span maps to a single new span, no semantic fact changed
//! and only byte positions inside the file moved.

use crate::{
    CallHop, EffectSummary, FileSummary, FuncKey, OptInTables, TypedFieldWriteSite, WriteKind,
};
use heki_ast::Span;
use rustc_hash::FxHashMap;
use serde::ser::{self, Serialize};
use serde::{Deserialize, Serialize as DeriveSerialize};
use std::fmt::{self, Display};
use std::path::Path;
use std::sync::Arc;

/// Exact 1-to-1 mapping of spans observed in one file before and after a fact-preserving edit.
#[derive(Debug, Clone, Default, PartialEq, Eq, DeriveSerialize, Deserialize)]
pub struct SpanMap {
    /// Sorted by old span (`start`, then `end`).
    pairs: Vec<(Span, Span)>,
}

impl SpanMap {
    /// Build a mapping from parallel old/new span lists. Returns `None` if an old span maps to
    /// two distinct new spans.
    pub fn from_pairs(old: &[Span], new: &[Span]) -> Option<Self> {
        if old.len() != new.len() {
            return None;
        }
        let mut pairs: Vec<(Span, Span)> = old.iter().copied().zip(new.iter().copied()).collect();
        pairs.sort_unstable_by_key(|(o, _)| (o.start, o.end));
        let mut deduped: Vec<(Span, Span)> = Vec::with_capacity(pairs.len());
        for (o, n) in pairs {
            if let Some(&(po, pn)) = deduped.last()
                && po == o
            {
                if pn != n {
                    return None;
                }
                continue;
            }
            deduped.push((o, n));
        }
        Some(Self { pairs: deduped })
    }

    /// True when every recorded span kept its exact byte offsets.
    pub fn is_identity(&self) -> bool {
        self.pairs.iter().all(|(o, n)| o == n)
    }

    /// The mapped span for `old`, or `None` when `old` was not observed in the local facts.
    pub fn get(&self, old: Span) -> Option<Span> {
        let idx = self
            .pairs
            .binary_search_by_key(&(old.start, old.end), |(o, _)| (o.start, o.end))
            .ok()?;
        Some(self.pairs[idx].1)
    }

    /// Whether `old` maps to a different span (false if equal or absent).
    pub fn moved(&self, old: Span) -> bool {
        self.get(old).is_some_and(|n| n != old)
    }
}

/// Outcome of comparing an old and new local [`FileSummary`].
pub enum LocalFactMatch {
    /// Every local fact and every span is identical.
    Exact,
    /// Every local fact is identical, and spans remap uniquely through `SpanMap`.
    SpansOnly(SpanMap),
    /// At least one non-span local fact changed, or spans could not be mapped unambiguously.
    Changed,
}

/// View of the local facts of a [`FileSummary`] (excluding propagated final facts and
/// `decl_reads`, which is invalidation metadata rather than a fact).
#[derive(DeriveSerialize)]
struct LocalFactsView<'a> {
    path: &'a Path,
    module_name: &'a str,
    content_hash: &'a str,
    local_functions: &'a FxHashMap<FuncKey, Arc<EffectSummary>>,
    call_sites: &'a [crate::CallSite],
    reference_sites: &'a [crate::CallSite],
    decls: &'a crate::ModuleDecls,
    flows: &'a FxHashMap<FuncKey, crate::FuncFlow>,
    cache_flows: &'a FxHashMap<FuncKey, Vec<crate::CacheFlow>>,
    external_accesses: &'a FxHashMap<FuncKey, Vec<crate::ExternalAccess>>,
    unbound_calls: &'a FxHashMap<FuncKey, Vec<crate::UnboundCall>>,
    opt_in_local: Option<OptInLocalView<'a>>,
}

#[derive(DeriveSerialize)]
struct OptInLocalView<'a> {
    blind_spots: &'a FxHashMap<FuncKey, Vec<crate::BlindCall>>,
    unawaited_handoffs: &'a FxHashMap<FuncKey, Vec<crate::UnawaitedHandoff>>,
    kept_removals: &'a std::collections::BTreeSet<String>,
    fresh_returns_local: &'a FxHashMap<FuncKey, crate::fresh::FreshReturn>,
    imports: &'a Option<Box<crate::imports::ModuleImports>>,
    annotation_facts: &'a std::collections::BTreeMap<String, crate::AnnotationFacts>,
    exempt_marks: &'a FxHashMap<FuncKey, Vec<crate::exempt_marks::ExemptMark>>,
    lambda_holders: &'a std::collections::BTreeSet<String>,
    lambda_parameters:
        &'a std::collections::BTreeMap<String, std::collections::BTreeSet<heki_env::CallConstants>>,
    passed_functions: &'a std::collections::BTreeMap<String, Vec<crate::PassedFunctions>>,
    class_owners: &'a [crate::ClassOwner],
    references_open: bool,
    main_guards: &'a [Span],
    slot_stores: &'a Option<Box<crate::slots::SlotStores>>,
}

impl<'a> LocalFactsView<'a> {
    fn of(file: &'a FileSummary) -> Self {
        // Destructure every field so new fields are not silently dropped.
        let FileSummary {
            path,
            module_name,
            content_hash,
            functions: _,
            local_functions,
            call_sites,
            reference_sites,
            decls,
            decl_reads: _,
            flows,
            cache_flows,
            external_accesses,
            unbound_calls,
            opt_in_tables,
        } = file;
        let opt_in_local = opt_in_tables.as_deref().map(|t| {
            let OptInTables {
                blind_spots,
                unawaited_handoffs,
                kept_removals,
                fresh_returns,
                imports,
                annotation_facts,
                exempt_marks,
                lambda_holders,
                lambda_parameters,
                passed_functions,
                class_owners,
                references_open,
                main_guards,
                slot_stores,
            } = t;
            OptInLocalView {
                blind_spots,
                unawaited_handoffs,
                kept_removals,
                fresh_returns_local: &fresh_returns.local,
                imports,
                annotation_facts,
                exempt_marks,
                lambda_holders,
                lambda_parameters,
                passed_functions,
                class_owners,
                references_open: *references_open,
                main_guards,
                slot_stores,
            }
        });
        Self {
            path,
            module_name,
            content_hash,
            local_functions,
            call_sites,
            reference_sites,
            decls,
            flows,
            cache_flows,
            external_accesses,
            unbound_calls,
            opt_in_local,
        }
    }
}

/// Compare the local facts of `old` and `new`, separating span-only shifts from semantic changes.
pub fn compare_local_facts(old: &FileSummary, new: &FileSummary) -> LocalFactMatch {
    let Some((old_bytes, old_spans)) = canonical_without_spans(&LocalFactsView::of(old)) else {
        return LocalFactMatch::Changed;
    };
    let Some((new_bytes, new_spans)) = canonical_without_spans(&LocalFactsView::of(new)) else {
        return LocalFactMatch::Changed;
    };
    if old_bytes != new_bytes || old_spans.len() != new_spans.len() {
        return LocalFactMatch::Changed;
    }
    if old_spans == new_spans {
        return LocalFactMatch::Exact;
    }
    match SpanMap::from_pairs(&old_spans, &new_spans) {
        Some(map) => LocalFactMatch::SpansOnly(map),
        None => LocalFactMatch::Changed,
    }
}

/// Remap `old` (the edited file's cached propagated summary) using `new_local` (freshly extracted
/// local facts) and `map` (the exact span map from `old` to `new_local`). Returns `Err(reason)` if
/// any propagated sub-table cannot be remapped conservatively.
pub fn update_edited_summary(
    old: &FileSummary,
    new_local: FileSummary,
    map: &SpanMap,
) -> Result<FileSummary, &'static str> {
    let edited_path = &new_local.path;
    let edited_module = &new_local.module_name;
    let mut functions =
        FxHashMap::with_capacity_and_hasher(old.functions.len(), Default::default());
    for (key, old_final) in &old.functions {
        let new_loc = new_local.local_functions.get(key);
        let old_loc = old.local_functions.get(key);
        if let (Some(ol), Some(nl)) = (old_loc, new_loc)
            && (Arc::ptr_eq(old_final, ol) || old_final == ol)
        {
            functions.insert(key.clone(), Arc::clone(nl));
            continue;
        }
        let mut updated = (**old_final).clone();
        remap_effect_summary(
            &mut updated,
            edited_path,
            edited_path,
            edited_module,
            map,
            old_loc.map(Arc::as_ref),
            new_loc.map(Arc::as_ref),
        )?;
        let arc = match new_loc {
            Some(nl) if **nl == updated => Arc::clone(nl),
            _ => Arc::new(updated),
        };
        functions.insert(key.clone(), arc);
    }
    let mut out = new_local;
    out.functions = functions;
    if let (Some(old_t), Some(new_t)) = (
        old.opt_in_tables.as_deref(),
        out.opt_in_tables.as_deref_mut(),
    ) {
        new_t.fresh_returns.resolved = old_t.fresh_returns.resolved.clone();
    }
    Ok(out)
}

/// Remap propagated spans pointing into `edited_path` inside another file's cached summary.
/// Returns `false` if any span could not be remapped unambiguously.
pub fn remap_external_summary(
    summary: &mut FileSummary,
    edited_path: &Path,
    edited_module: &str,
    map: &SpanMap,
) -> bool {
    if summary.path == edited_path || map.is_identity() {
        return true;
    }
    let owner_path = summary.path.clone();
    for (key, func_arc) in &mut summary.functions {
        if let Some(loc) = summary.local_functions.get(key)
            && Arc::ptr_eq(func_arc, loc)
        {
            continue;
        }
        let mut updated = (**func_arc).clone();
        if remap_effect_summary(
            &mut updated,
            &owner_path,
            edited_path,
            edited_module,
            map,
            None,
            None,
        )
        .is_err()
        {
            return false;
        }
        if updated != **func_arc {
            *func_arc = Arc::new(updated);
        }
    }
    true
}

fn callee_in_module(fqn: &str, module: &str) -> bool {
    fqn.strip_prefix(module)
        .is_some_and(|rest| rest.starts_with('.'))
}

fn remap_chain(chain: &mut [Arc<CallHop>], edited_path: &Path, map: &SpanMap) -> bool {
    for hop in chain {
        if hop.path == edited_path {
            let Some(mapped) = map.get(hop.span) else {
                return false;
            };
            if mapped != hop.span {
                Arc::make_mut(hop).span = mapped;
            }
        }
    }
    true
}

fn remap_write_site(
    site: &mut TypedFieldWriteSite,
    owner_path: &Path,
    edited_path: &Path,
    edited_module: &str,
    map: &SpanMap,
) -> bool {
    if site.via_chain.is_empty() {
        if owner_path == edited_path {
            let Some(mapped) = map.get(site.span) else {
                return false;
            };
            site.span = mapped;
        }
        return true;
    }
    let last_in_edited = site
        .via_chain
        .last()
        .is_some_and(|h| callee_in_module(&h.callee, edited_module));
    let any_hop_in_edited = site.via_chain.iter().any(|h| h.path == edited_path);
    if !last_in_edited && !any_hop_in_edited {
        return true;
    }
    // A package `__init__.py` shares its dotted prefix with its submodules (`pkg.sub.f`), so a
    // dotted callee string alone cannot distinguish a write in `pkg/__init__.py` from `pkg/sub.py`.
    let edited_is_package = edited_path
        .file_name()
        .is_some_and(|n| n == "__init__.py" || n == "__init__.pyi");
    if last_in_edited && edited_is_package {
        return false;
    }
    if matches!(
        site.kind,
        WriteKind::IndirectHelper | WriteKind::IndirectItemMut
    ) {
        // Indirect write sites carry the call site span of the hop that introduced them.
        let matching: Vec<&Path> = site
            .via_chain
            .iter()
            .filter(|h| h.span == site.span)
            .map(|h| h.path.as_path())
            .collect();
        if matching.is_empty() {
            if last_in_edited {
                let Some(mapped) = map.get(site.span) else {
                    return false;
                };
                site.span = mapped;
            }
        } else {
            let all_edited = matching.iter().all(|p| *p == edited_path);
            let none_edited = matching.iter().all(|p| *p != edited_path);
            if all_edited {
                let Some(mapped) = map.get(site.span) else {
                    return false;
                };
                site.span = mapped;
            } else if !none_edited {
                return false;
            }
        }
    } else if last_in_edited {
        let Some(mapped) = map.get(site.span) else {
            return false;
        };
        site.span = mapped;
    }
    remap_chain(&mut site.via_chain, edited_path, map)
}

fn remap_effect_summary(
    s: &mut EffectSummary,
    owner_path: &Path,
    edited_path: &Path,
    edited_module: &str,
    map: &SpanMap,
    old_local: Option<&EffectSummary>,
    new_local: Option<&EffectSummary>,
) -> Result<(), &'static str> {
    let same_file = owner_path == edited_path;
    // Destructure every field so adding a field forces review here.
    let EffectSummary {
        direct_exec_effects: _,
        transitive_exec_effects: _,
        exec_chains,
        witness_ways,
        provided,
        must_exec,
        param_calls: _,
        mutates_params: _,
        typed_params: _,
        escapes_params: _,
        reallocates_params: _,
        consumes_params: _,
        unconditional_forwards: _,
        iterates_params: _,
        mutated_param_paths: _,
        entry_change_params: _,
        memo_param_paths: _,
        param_store_keys: _,
        changed_param_attrs: _,
        param_change_sites,
        param_inplace_sites,
        retyped_param_changes,
        inplace_param_slots: _,
        reads_self_attrs: _,
        returns_self_attrs: _,
        self_attrs_held_by_constructions: _,
        holds_params: _,
        lazily_read_self_attrs: _,
        hashed_whole_self_attrs: _,
        item_read_self_attrs: _,
        catches_self_reads: _,
        mutates_self_attrs: _,
        iterations,
        invalidates_cached: _,
        kept: _,
        typed_field_writes: _,
        typed_field_write_sites,
        typed_field_read_sites,
        sentinel_tests,
        deep_copies,
        private_calls: _,
        returns_protected,
        returned_items,
        exit_tests: _,
        must_invalidate: _,
        unmet_invalidation,
        exempt_unannounced: _,
        retains_params: _,
        retains_given: _,
        only_read_params: _,
        container_params: _,
        read_kinds: _,
        returns_new: _,
        return_origins: _,
        unresolved_write_sites,
        unresolved_access_sites,
        computed_reads,
        locks,
        exclusive,
        guarded,
        offloads_blocking_params: _,
        sync_driven_only: _,
        unknown_calls: _,
        environment_types: _,
        shared_state,
        dispatch,
        iterated,
        is_async: _,
        is_generator: _,
        is_cached_property: _,
        cached_per_arguments: _,
        result_cache: _,
        call_cycle: _,
        holds_task_scope: _,
        enters_task_scope: _,
        task_scopes,
        cached_result: _,
        owner_class_qualname: _,
        decorators: _,
        decorator_may_replace: _,
        exec_guards: _,
        declared_hidden: _,
        capacity_waits,
        set_order,
        data_values,
        override_roles: _,
        raises,
    } = s;

    for chain in exec_chains.values_mut() {
        if !remap_chain(chain, edited_path, map) {
            return Err("exec_chains");
        }
    }
    if let Some(ways) = witness_ways {
        for list in ways.values_mut() {
            for way in list {
                if !remap_chain(&mut way.chain, edited_path, map) {
                    return Err("witness_ways");
                }
            }
        }
    }
    if let Some(ways) = provided {
        for way in ways.iter_mut() {
            for chain in way.exec_effects.values_mut() {
                if !remap_chain(chain, edited_path, map) {
                    return Err("provided");
                }
            }
        }
    }
    if let Some(m) = must_exec {
        for chain in m
            .effects
            .values_mut()
            .chain(m.alternatives.values_mut())
            .chain(m.given.chains_mut())
        {
            if !remap_chain(chain, edited_path, map) {
                return Err("must_exec");
            }
        }
    }
    if let Some(prot) = returns_protected {
        for origin in prot.origins_mut() {
            if !remap_chain(&mut origin.chain, edited_path, map) {
                return Err("returns_protected");
            }
        }
    }
    for w in capacity_waits {
        if w.hop.path == edited_path {
            let Some(mapped) = map.get(w.hop.span) else {
                return Err("capacity_waits");
            };
            w.hop.span = mapped;
        }
    }
    if !typed_field_write_sites.is_empty() {
        let mut rebuilt = std::collections::BTreeSet::new();
        for mut site in std::mem::take(typed_field_write_sites) {
            if !remap_write_site(&mut site, owner_path, edited_path, edited_module, map) {
                return Err("typed_field_write_sites");
            }
            rebuilt.insert(site);
        }
        *typed_field_write_sites = rebuilt;
    }
    if let Some(r) = raises {
        for class_ways in r.classes.values_mut() {
            for way in &mut class_ways.ways {
                if !remap_chain(&mut way.chain, edited_path, map) {
                    return Err("raises.chain");
                }
                if way.origin.path == edited_path {
                    let Some(mapped) = map.get(way.origin.span) else {
                        return Err("raises.origin");
                    };
                    if mapped != way.origin.span {
                        Arc::make_mut(&mut way.origin).span = mapped;
                    }
                }
            }
        }
        if same_file {
            if let Some(nl) = new_local {
                r.catches = nl
                    .raises
                    .as_ref()
                    .map(|nr| nr.catches.clone())
                    .unwrap_or_default();
            } else if !r.catches.is_empty() {
                return Err("raises.catches_no_local");
            }
        }
    }
    if same_file {
        if let Some(nl) = new_local {
            *param_change_sites = nl.param_change_sites.clone();
            *param_inplace_sites = nl.param_inplace_sites.clone();
            *retyped_param_changes = nl.retyped_param_changes.clone();
            *typed_field_read_sites = nl.typed_field_read_sites.clone();
            *sentinel_tests = nl.sentinel_tests.clone();
            *deep_copies = nl.deep_copies.clone();
            *unresolved_write_sites = nl.unresolved_write_sites.clone();
            *unresolved_access_sites = nl.unresolved_access_sites.clone();
            *computed_reads = nl.computed_reads.clone();
            *guarded = nl.guarded.clone();
            *dispatch = nl.dispatch.clone();
            *task_scopes = nl.task_scopes.clone();
            if let Some(ss) = shared_state {
                let ss_mut = Arc::make_mut(ss);
                if let Some(nss) = &nl.shared_state {
                    ss_mut.changed = nss.changed.clone();
                    ss_mut.handed = nss.handed.clone();
                } else if !ss_mut.changed.is_empty() || !ss_mut.handed.is_empty() {
                    return Err("shared_state");
                }
            }
        } else {
            // A propagated-only entry (such as an `iterated` body or synthesized summary with no
            // matching `local_functions` entry) has no local body spans of its own; verify every
            // local-only span table is empty before accepting.
            let empty_local = param_change_sites.is_empty()
                && param_inplace_sites.is_empty()
                && retyped_param_changes
                    .as_deref()
                    .is_none_or(|m| m.is_empty())
                && typed_field_read_sites.is_empty()
                && sentinel_tests.as_deref().is_none_or(|v| v.is_empty())
                && deep_copies.as_deref().is_none_or(|v| v.is_empty())
                && unresolved_write_sites.is_empty()
                && unresolved_access_sites.is_empty()
                && computed_reads.as_deref().is_none_or(|v| v.is_empty())
                && guarded.is_none()
                && dispatch.is_none()
                && task_scopes.is_none()
                && shared_state
                    .as_deref()
                    .is_none_or(|ss| ss.changed.is_empty() && ss.handed.is_empty());
            if !empty_local {
                return Err("same_file.non_empty_no_local");
            }
        }
    }
    if let Some(it) = iterations
        && same_file
    {
        if let Some(nit) = new_local.and_then(|nl| nl.iterations.as_ref()) {
            it.self_container_change_sites = nit.self_container_change_sites.clone();
            it.container_iterations = nit.container_iterations.clone();
            it.result_iterations = nit.result_iterations.clone();
        } else if !it.self_container_change_sites.is_empty()
            || !it.container_iterations.is_empty()
            || !it.result_iterations.is_empty()
        {
            return Err("iterations");
        }
    }
    if let Some(items) = returned_items {
        for (_, r) in &mut items.shared {
            for origin in r.origins_mut() {
                if !remap_chain(&mut origin.chain, edited_path, map) {
                    return Err("returned_items");
                }
            }
        }
    }
    if let Some(lock_facts) = locks {
        for acq in lock_facts.acquires.values_mut() {
            if !remap_chain(&mut acq.chain, edited_path, map) {
                return Err("locks");
            }
        }
    }
    if let Some(uses) = exclusive {
        for u in uses.values_mut() {
            if !remap_chain(&mut u.chain, edited_path, map) {
                return Err("exclusive");
            }
        }
    }
    if let Some(dv) = data_values
        && same_file
    {
        if let Some(ndv) = new_local.and_then(|nl| nl.data_values.as_ref()) {
            dv.flows = ndv.flows.clone();
        } else if !dv.flows.is_empty() {
            return Err("data_values");
        }
    }
    if let Some(so) = set_order {
        if same_file {
            if let Some(nso) = new_local.and_then(|nl| nl.set_order.as_ref()) {
                so.flows = nso.flows.clone();
            } else if !so.flows.is_empty() {
                return Err("set_order.flows");
            }
        }
        if let Some(origin) = &mut so.returns {
            let origin = Arc::make_mut(origin);
            if origin.function.module == edited_module {
                let Some(mapped) = map.get(origin.take.span) else {
                    return Err("set_order.origin");
                };
                origin.take.span = mapped;
            }
            if !remap_chain(&mut origin.via, edited_path, map) {
                return Err("set_order.via");
            }
        }
        for chain in so.writes_params.values_mut() {
            if !remap_chain(chain, edited_path, map) {
                return Err("set_order.writes_params");
            }
        }
    }
    if !unmet_invalidation.is_empty() {
        if same_file
            && let (Some(ol), Some(nl)) = (old_local, new_local)
            && *unmet_invalidation == ol.unmet_invalidation
        {
            *unmet_invalidation = nl.unmet_invalidation.clone();
        } else {
            return Err("unmet_invalidation");
        }
    }
    if let Some(inner) = iterated {
        let inner_ol = old_local.and_then(|l| l.iterated.as_deref());
        let inner_nl = new_local.and_then(|l| l.iterated.as_deref());
        remap_effect_summary(
            inner,
            owner_path,
            edited_path,
            edited_module,
            map,
            inner_ol,
            inner_nl,
        )?;
    }
    Ok(())
}

// ----------------------------------------------------------------- canonical serializer

#[derive(Debug)]
struct SerErr;

impl Display for SerErr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("canonical serialization failed")
    }
}

impl std::error::Error for SerErr {}

impl ser::Error for SerErr {
    fn custom<T: Display>(_: T) -> Self {
        Self
    }
}

/// Canonical byte stream of `value` with every `Span` replaced by a fixed tag and collected into
/// `spans` in deterministic order (map entries are sorted by their canonical key bytes).
fn canonical_without_spans(value: &impl Serialize) -> Option<(Vec<u8>, Vec<Span>)> {
    let mut ser = CanonSer {
        out: Vec::with_capacity(1024),
        spans: Vec::new(),
    };
    value.serialize(&mut ser).ok()?;
    Some((ser.out, ser.spans))
}

struct CanonSer {
    out: Vec<u8>,
    spans: Vec<Span>,
}

const TAG_BOOL: u8 = 1;
const TAG_I64: u8 = 2;
const TAG_I128: u8 = 3;
const TAG_U64: u8 = 4;
const TAG_U128: u8 = 5;
const TAG_F32: u8 = 6;
const TAG_F64: u8 = 7;
const TAG_CHAR: u8 = 8;
const TAG_STR: u8 = 9;
const TAG_BYTES: u8 = 10;
const TAG_NONE: u8 = 11;
const TAG_SOME: u8 = 12;
const TAG_UNIT: u8 = 13;
const TAG_UNIT_VARIANT: u8 = 14;
const TAG_NEWTYPE_VARIANT: u8 = 15;
const TAG_SEQ: u8 = 16;
const TAG_TUPLE: u8 = 17;
const TAG_TUPLE_VARIANT: u8 = 18;
const TAG_MAP: u8 = 19;
const TAG_STRUCT: u8 = 20;
const TAG_STRUCT_VARIANT: u8 = 21;
const TAG_END: u8 = 22;
const TAG_SPAN: u8 = 23;
const TAG_SKIP: u8 = 24;

impl CanonSer {
    fn write_len(&mut self, len: usize) {
        self.out.extend_from_slice(&(len as u64).to_le_bytes());
    }
}

struct SeqSer<'a>(&'a mut CanonSer);

type CanonMapEntry = (Vec<u8>, Vec<Span>, Vec<u8>, Vec<Span>);

struct MapSer<'a> {
    parent: &'a mut CanonSer,
    entries: Vec<CanonMapEntry>,
    cur_key: Option<(Vec<u8>, Vec<Span>)>,
}

struct StructSer<'a> {
    parent: &'a mut CanonSer,
    span_fields: Option<[Option<u32>; 2]>,
}

struct U32Capture(Option<u32>);

impl ser::Serializer for &mut U32Capture {
    type Ok = ();
    type Error = SerErr;
    type SerializeSeq = ser::Impossible<(), SerErr>;
    type SerializeTuple = ser::Impossible<(), SerErr>;
    type SerializeTupleStruct = ser::Impossible<(), SerErr>;
    type SerializeTupleVariant = ser::Impossible<(), SerErr>;
    type SerializeMap = ser::Impossible<(), SerErr>;
    type SerializeStruct = ser::Impossible<(), SerErr>;
    type SerializeStructVariant = ser::Impossible<(), SerErr>;

    fn serialize_bool(self, _: bool) -> Result<(), SerErr> {
        Err(SerErr)
    }
    fn serialize_i8(self, _: i8) -> Result<(), SerErr> {
        Err(SerErr)
    }
    fn serialize_i16(self, _: i16) -> Result<(), SerErr> {
        Err(SerErr)
    }
    fn serialize_i32(self, _: i32) -> Result<(), SerErr> {
        Err(SerErr)
    }
    fn serialize_i64(self, _: i64) -> Result<(), SerErr> {
        Err(SerErr)
    }
    fn serialize_u8(self, v: u8) -> Result<(), SerErr> {
        self.0 = Some(u32::from(v));
        Ok(())
    }
    fn serialize_u16(self, v: u16) -> Result<(), SerErr> {
        self.0 = Some(u32::from(v));
        Ok(())
    }
    fn serialize_u32(self, v: u32) -> Result<(), SerErr> {
        self.0 = Some(v);
        Ok(())
    }
    fn serialize_u64(self, v: u64) -> Result<(), SerErr> {
        self.0 = u32::try_from(v).ok();
        self.0.map(|_| ()).ok_or(SerErr)
    }
    fn serialize_f32(self, _: f32) -> Result<(), SerErr> {
        Err(SerErr)
    }
    fn serialize_f64(self, _: f64) -> Result<(), SerErr> {
        Err(SerErr)
    }
    fn serialize_char(self, _: char) -> Result<(), SerErr> {
        Err(SerErr)
    }
    fn serialize_str(self, _: &str) -> Result<(), SerErr> {
        Err(SerErr)
    }
    fn serialize_bytes(self, _: &[u8]) -> Result<(), SerErr> {
        Err(SerErr)
    }
    fn serialize_none(self) -> Result<(), SerErr> {
        Err(SerErr)
    }
    fn serialize_some<T: Serialize + ?Sized>(self, _: &T) -> Result<(), SerErr> {
        Err(SerErr)
    }
    fn serialize_unit(self) -> Result<(), SerErr> {
        Err(SerErr)
    }
    fn serialize_unit_struct(self, _: &'static str) -> Result<(), SerErr> {
        Err(SerErr)
    }
    fn serialize_unit_variant(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
    ) -> Result<(), SerErr> {
        Err(SerErr)
    }
    fn serialize_newtype_struct<T: Serialize + ?Sized>(
        self,
        _: &'static str,
        _: &T,
    ) -> Result<(), SerErr> {
        Err(SerErr)
    }
    fn serialize_newtype_variant<T: Serialize + ?Sized>(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
        _: &T,
    ) -> Result<(), SerErr> {
        Err(SerErr)
    }
    fn serialize_seq(self, _: Option<usize>) -> Result<Self::SerializeSeq, SerErr> {
        Err(SerErr)
    }
    fn serialize_tuple(self, _: usize) -> Result<Self::SerializeTuple, SerErr> {
        Err(SerErr)
    }
    fn serialize_tuple_struct(
        self,
        _: &'static str,
        _: usize,
    ) -> Result<Self::SerializeTupleStruct, SerErr> {
        Err(SerErr)
    }
    fn serialize_tuple_variant(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
        _: usize,
    ) -> Result<Self::SerializeTupleVariant, SerErr> {
        Err(SerErr)
    }
    fn serialize_map(self, _: Option<usize>) -> Result<Self::SerializeMap, SerErr> {
        Err(SerErr)
    }
    fn serialize_struct(self, _: &'static str, _: usize) -> Result<Self::SerializeStruct, SerErr> {
        Err(SerErr)
    }
    fn serialize_struct_variant(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
        _: usize,
    ) -> Result<Self::SerializeStructVariant, SerErr> {
        Err(SerErr)
    }
}

impl<'a> ser::Serializer for &'a mut CanonSer {
    type Ok = ();
    type Error = SerErr;
    type SerializeSeq = SeqSer<'a>;
    type SerializeTuple = SeqSer<'a>;
    type SerializeTupleStruct = SeqSer<'a>;
    type SerializeTupleVariant = SeqSer<'a>;
    type SerializeMap = MapSer<'a>;
    type SerializeStruct = StructSer<'a>;
    type SerializeStructVariant = StructSer<'a>;

    fn is_human_readable(&self) -> bool {
        false
    }

    fn serialize_bool(self, v: bool) -> Result<(), SerErr> {
        self.out.push(TAG_BOOL);
        self.out.push(u8::from(v));
        Ok(())
    }
    fn serialize_i8(self, v: i8) -> Result<(), SerErr> {
        self.serialize_i64(i64::from(v))
    }
    fn serialize_i16(self, v: i16) -> Result<(), SerErr> {
        self.serialize_i64(i64::from(v))
    }
    fn serialize_i32(self, v: i32) -> Result<(), SerErr> {
        self.serialize_i64(i64::from(v))
    }
    fn serialize_i64(self, v: i64) -> Result<(), SerErr> {
        self.out.push(TAG_I64);
        self.out.extend_from_slice(&v.to_le_bytes());
        Ok(())
    }
    fn serialize_i128(self, v: i128) -> Result<(), SerErr> {
        self.out.push(TAG_I128);
        self.out.extend_from_slice(&v.to_le_bytes());
        Ok(())
    }
    fn serialize_u8(self, v: u8) -> Result<(), SerErr> {
        self.serialize_u64(u64::from(v))
    }
    fn serialize_u16(self, v: u16) -> Result<(), SerErr> {
        self.serialize_u64(u64::from(v))
    }
    fn serialize_u32(self, v: u32) -> Result<(), SerErr> {
        self.serialize_u64(u64::from(v))
    }
    fn serialize_u64(self, v: u64) -> Result<(), SerErr> {
        self.out.push(TAG_U64);
        self.out.extend_from_slice(&v.to_le_bytes());
        Ok(())
    }
    fn serialize_u128(self, v: u128) -> Result<(), SerErr> {
        self.out.push(TAG_U128);
        self.out.extend_from_slice(&v.to_le_bytes());
        Ok(())
    }
    fn serialize_f32(self, v: f32) -> Result<(), SerErr> {
        self.out.push(TAG_F32);
        self.out.extend_from_slice(&v.to_bits().to_le_bytes());
        Ok(())
    }
    fn serialize_f64(self, v: f64) -> Result<(), SerErr> {
        self.out.push(TAG_F64);
        self.out.extend_from_slice(&v.to_bits().to_le_bytes());
        Ok(())
    }
    fn serialize_char(self, v: char) -> Result<(), SerErr> {
        self.out.push(TAG_CHAR);
        self.out.extend_from_slice(&(v as u32).to_le_bytes());
        Ok(())
    }
    fn serialize_str(self, v: &str) -> Result<(), SerErr> {
        self.out.push(TAG_STR);
        self.write_len(v.len());
        self.out.extend_from_slice(v.as_bytes());
        Ok(())
    }
    fn serialize_bytes(self, v: &[u8]) -> Result<(), SerErr> {
        self.out.push(TAG_BYTES);
        self.write_len(v.len());
        self.out.extend_from_slice(v);
        Ok(())
    }
    fn serialize_none(self) -> Result<(), SerErr> {
        self.out.push(TAG_NONE);
        Ok(())
    }
    fn serialize_some<T: Serialize + ?Sized>(self, value: &T) -> Result<(), SerErr> {
        self.out.push(TAG_SOME);
        value.serialize(self)
    }
    fn serialize_unit(self) -> Result<(), SerErr> {
        self.out.push(TAG_UNIT);
        Ok(())
    }
    fn serialize_unit_struct(self, _: &'static str) -> Result<(), SerErr> {
        self.out.push(TAG_UNIT);
        Ok(())
    }
    fn serialize_unit_variant(
        self,
        _: &'static str,
        idx: u32,
        _: &'static str,
    ) -> Result<(), SerErr> {
        self.out.push(TAG_UNIT_VARIANT);
        self.out.extend_from_slice(&idx.to_le_bytes());
        Ok(())
    }
    fn serialize_newtype_struct<T: Serialize + ?Sized>(
        self,
        _: &'static str,
        value: &T,
    ) -> Result<(), SerErr> {
        value.serialize(self)
    }
    fn serialize_newtype_variant<T: Serialize + ?Sized>(
        self,
        _: &'static str,
        idx: u32,
        _: &'static str,
        value: &T,
    ) -> Result<(), SerErr> {
        self.out.push(TAG_NEWTYPE_VARIANT);
        self.out.extend_from_slice(&idx.to_le_bytes());
        value.serialize(self)
    }
    fn serialize_seq(self, _: Option<usize>) -> Result<SeqSer<'a>, SerErr> {
        self.out.push(TAG_SEQ);
        Ok(SeqSer(self))
    }
    fn serialize_tuple(self, _: usize) -> Result<SeqSer<'a>, SerErr> {
        self.out.push(TAG_TUPLE);
        Ok(SeqSer(self))
    }
    fn serialize_tuple_struct(self, _: &'static str, _: usize) -> Result<SeqSer<'a>, SerErr> {
        self.out.push(TAG_TUPLE);
        Ok(SeqSer(self))
    }
    fn serialize_tuple_variant(
        self,
        _: &'static str,
        idx: u32,
        _: &'static str,
        _: usize,
    ) -> Result<SeqSer<'a>, SerErr> {
        self.out.push(TAG_TUPLE_VARIANT);
        self.out.extend_from_slice(&idx.to_le_bytes());
        Ok(SeqSer(self))
    }
    fn serialize_map(self, len: Option<usize>) -> Result<MapSer<'a>, SerErr> {
        Ok(MapSer {
            parent: self,
            entries: Vec::with_capacity(len.unwrap_or(0)),
            cur_key: None,
        })
    }
    fn serialize_struct(self, name: &'static str, len: usize) -> Result<StructSer<'a>, SerErr> {
        if name == "Span" && len == 2 {
            return Ok(StructSer {
                parent: self,
                span_fields: Some([None, None]),
            });
        }
        self.out.push(TAG_STRUCT);
        self.write_len(name.len());
        self.out.extend_from_slice(name.as_bytes());
        Ok(StructSer {
            parent: self,
            span_fields: None,
        })
    }
    fn serialize_struct_variant(
        self,
        _: &'static str,
        idx: u32,
        _: &'static str,
        _: usize,
    ) -> Result<StructSer<'a>, SerErr> {
        self.out.push(TAG_STRUCT_VARIANT);
        self.out.extend_from_slice(&idx.to_le_bytes());
        Ok(StructSer {
            parent: self,
            span_fields: None,
        })
    }
}

impl ser::SerializeSeq for SeqSer<'_> {
    type Ok = ();
    type Error = SerErr;
    fn serialize_element<T: Serialize + ?Sized>(&mut self, v: &T) -> Result<(), SerErr> {
        v.serialize(&mut *self.0)
    }
    fn end(self) -> Result<(), SerErr> {
        self.0.out.push(TAG_END);
        Ok(())
    }
}
impl ser::SerializeTuple for SeqSer<'_> {
    type Ok = ();
    type Error = SerErr;
    fn serialize_element<T: Serialize + ?Sized>(&mut self, v: &T) -> Result<(), SerErr> {
        v.serialize(&mut *self.0)
    }
    fn end(self) -> Result<(), SerErr> {
        self.0.out.push(TAG_END);
        Ok(())
    }
}
impl ser::SerializeTupleStruct for SeqSer<'_> {
    type Ok = ();
    type Error = SerErr;
    fn serialize_field<T: Serialize + ?Sized>(&mut self, v: &T) -> Result<(), SerErr> {
        v.serialize(&mut *self.0)
    }
    fn end(self) -> Result<(), SerErr> {
        self.0.out.push(TAG_END);
        Ok(())
    }
}
impl ser::SerializeTupleVariant for SeqSer<'_> {
    type Ok = ();
    type Error = SerErr;
    fn serialize_field<T: Serialize + ?Sized>(&mut self, v: &T) -> Result<(), SerErr> {
        v.serialize(&mut *self.0)
    }
    fn end(self) -> Result<(), SerErr> {
        self.0.out.push(TAG_END);
        Ok(())
    }
}

impl ser::SerializeMap for MapSer<'_> {
    type Ok = ();
    type Error = SerErr;
    fn serialize_key<T: Serialize + ?Sized>(&mut self, key: &T) -> Result<(), SerErr> {
        let mut sub = CanonSer {
            out: Vec::new(),
            spans: Vec::new(),
        };
        key.serialize(&mut sub)?;
        self.cur_key = Some((sub.out, sub.spans));
        Ok(())
    }
    fn serialize_value<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), SerErr> {
        let (kb, ks) = self.cur_key.take().ok_or(SerErr)?;
        let mut sub = CanonSer {
            out: Vec::new(),
            spans: Vec::new(),
        };
        value.serialize(&mut sub)?;
        self.entries.push((kb, ks, sub.out, sub.spans));
        Ok(())
    }
    fn end(mut self) -> Result<(), SerErr> {
        self.entries
            .sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.2.cmp(&b.2)));
        self.parent.out.push(TAG_MAP);
        self.parent.write_len(self.entries.len());
        for (kb, ks, vb, vs) in self.entries {
            self.parent.out.extend_from_slice(&kb);
            self.parent.spans.extend(ks);
            self.parent.out.extend_from_slice(&vb);
            self.parent.spans.extend(vs);
        }
        self.parent.out.push(TAG_END);
        Ok(())
    }
}

impl ser::SerializeStruct for StructSer<'_> {
    type Ok = ();
    type Error = SerErr;
    fn serialize_field<T: Serialize + ?Sized>(
        &mut self,
        key: &'static str,
        value: &T,
    ) -> Result<(), SerErr> {
        if let Some(fields) = &mut self.span_fields {
            let slot = match key {
                "start" => &mut fields[0],
                "end" => &mut fields[1],
                _ => return Err(SerErr),
            };
            let mut cap = U32Capture(None);
            value.serialize(&mut cap)?;
            *slot = cap.0;
            return Ok(());
        }
        value.serialize(&mut *self.parent)
    }
    fn skip_field(&mut self, _: &'static str) -> Result<(), SerErr> {
        if self.span_fields.is_some() {
            return Err(SerErr);
        }
        self.parent.out.push(TAG_SKIP);
        Ok(())
    }
    fn end(self) -> Result<(), SerErr> {
        if let Some([Some(start), Some(end)]) = self.span_fields {
            self.parent.out.push(TAG_SPAN);
            self.parent.spans.push(Span { start, end });
            return Ok(());
        } else if self.span_fields.is_some() {
            return Err(SerErr);
        }
        self.parent.out.push(TAG_END);
        Ok(())
    }
}

impl ser::SerializeStructVariant for StructSer<'_> {
    type Ok = ();
    type Error = SerErr;
    fn serialize_field<T: Serialize + ?Sized>(
        &mut self,
        _: &'static str,
        value: &T,
    ) -> Result<(), SerErr> {
        value.serialize(&mut *self.parent)
    }
    fn skip_field(&mut self, _: &'static str) -> Result<(), SerErr> {
        self.parent.out.push(TAG_SKIP);
        Ok(())
    }
    fn end(self) -> Result<(), SerErr> {
        self.parent.out.push(TAG_END);
        Ok(())
    }
}
