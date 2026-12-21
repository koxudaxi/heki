//! Bounded storage and interprocedural propagation for typed attribute write sites (`MUT201`).
//!
//! `EffectSummary::typed_field_write_sites` separates a function's own writes (`own`, where
//! `place.span` is the diagnostic span for per-line suppressions and `EFF201`) from bounded
//! propagated summaries of private callees, iterated generators, and parameter-keyed writes
//! (`delegated`, where the diagnostic span is `via_chain[0].span` and `origins` records the
//! underlying writer sites for Ratchet counts and LSP relocation).

use super::{Through, bound_params, extend_chain, indirect_writes, is_fqn_of, may_keep_at_call};
use crate::guarded::{self, LockKey, StateKey};
use crate::{
    BoundCallee, CallHop, CallSite, Construction, EffectSummary, EntryKey, Facts, FuncKey,
    ProjectIndex, SharedChain, TypedFieldWrite, TypedFieldWriteSite, WriteKind, zero_hop_spans,
};
use heki_ast::{Place, Span};
use rustc_hash::{FxHashMap, FxHashSet};
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::collections::BTreeSet;
use std::path::Path;
use std::sync::{Arc, OnceLock};

/// Maximum incomparable multi-bit parameter masks kept apart per write bucket before widening.
pub(crate) const WRITTEN_OBJECTS_KEPT_APART: usize = 8;

/// Maximum distinct lock sets kept apart per `(bucket, obj, construction_fresh)` before intersecting.
const MAX_LOCK_SETS: usize = 8;

/// Maximum distinct origin-set entries kept apart per `(bucket, obj, construction_fresh)` before
/// collapsing.
const MAX_ENTRIES_PER_GROUP: usize = 32;

fn is_zero_binding(v: &(u64, u64)) -> bool {
    *v == (0, 0)
}

/// Helper argument binding and held locks persisted on own `IndirectHelper` / `IndirectItemMut`
/// sites so Early Cutoff detects binding or lock changes without re-scanning `call_sites`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct IndirectCallMeta {
    /// Callee parameter masks `(field_params, inst_params)` receiving `(class, attr)` as a field
    /// or `class` as an instance.
    #[serde(default, skip_serializing_if = "is_zero_binding")]
    pub binding: (u64, u64),
    /// Thread locks held at the indirect call site when `OptInFacts::guards_writes` is enabled.
    #[serde(default, skip_serializing_if = "no_locks")]
    pub held_locks: Arc<[PropagatedLock]>,
}

impl TypedFieldWriteSite {
    /// Construct a direct (non-delegated, non-indirect) own write site.
    #[allow(clippy::too_many_arguments)]
    pub fn direct(
        class_qualname: String,
        attr: String,
        kind: WriteKind,
        place: Place,
        obj_params: u64,
        fresh: bool,
        key: Option<String>,
        construction: Construction,
        through_protocol: bool,
        key_from: EntryKey,
    ) -> Self {
        Self {
            class_qualname,
            attr,
            kind,
            place,
            via_chain: Vec::new(),
            obj_params,
            fresh,
            key,
            construction,
            contexts: 0,
            through_protocol,
            key_from,
            passed: false,
            indirect: None,
        }
    }
}

/// A function's own typed write sites alongside bounded propagated summaries from callees.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TypedWriteSites {
    /// Own direct writes (`via_chain` empty) and own direct `IndirectHelper` / `IndirectItemMut`
    /// call sites (`!passed`, `via_chain.len() <= 2`). Never copied verbatim into callers; never
    /// merged across `place.span`.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub own: BTreeSet<TypedFieldWriteSite>,
    /// Bounded propagated summaries from private callees (`delegates_to_callers`), `iterated`
    /// generators (`rewrites`), and `EntryKey::Param` (`passed: true`) instantiations.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub delegated: Vec<PropagatedFieldWrite>,
}

impl TypedWriteSites {
    pub fn is_empty(&self) -> bool {
        self.own.is_empty() && self.delegated.is_empty()
    }

    pub(crate) fn extend_own(&mut self, other: Self) {
        self.own.extend(other.own);
    }

    /// Copy with every source span zeroed for Early Cutoff. `origins` spans are zeroed without
    /// deduplicating so line shifts hit Early Cutoff while adding or removing a sibling write
    /// changes `origins.len()` and re-checks callers' `Diagnostic::sites` counts.
    pub(crate) fn without_locations(self) -> Self {
        let zero = Span { start: 0, end: 0 };
        let own = self
            .own
            .into_iter()
            .map(|mut site| {
                site.place.span = zero;
                zero_hop_spans(&mut site.via_chain);
                site
            })
            .collect();
        let delegated = self
            .delegated
            .into_iter()
            .map(|mut site| {
                zero_hop_spans(&mut site.via_chain);
                let origins: Vec<OriginSite> = site
                    .origins
                    .iter()
                    .map(|origin| OriginSite {
                        writer: origin.writer.clone(),
                        place: Place {
                            path: origin.place.path.clone(),
                            span: zero,
                        },
                    })
                    .collect();
                site.origins = Arc::new(origins);
                site
            })
            .collect();
        Self { own, delegated }
    }

    /// Every `(class_qualname, attr)` written by either own or delegated sites.
    pub fn class_attrs(&self) -> impl Iterator<Item = (&String, &String)> {
        self.own
            .iter()
            .map(|w| (&w.class_qualname, &w.attr))
            .chain(self.delegated.iter().map(|w| (&w.class_qualname, &w.attr)))
    }

    /// Whether any own or delegated site changes an attribute of `attrs` in place.
    pub fn any_in_place_attr(&self, attrs: &BTreeSet<String>) -> bool {
        self.own
            .iter()
            .any(|w| !w.kind.rebinds() && attrs.contains(&w.attr))
            || self
                .delegated
                .iter()
                .any(|w| !w.kind.rebinds() && attrs.contains(&w.attr))
    }

    /// Whether any own or delegated site writes a parameter's entry keyed by a parameter.
    pub fn has_param_keyed_object_write(&self) -> bool {
        self.own
            .iter()
            .any(|w| w.obj_params != 0 && matches!(w.key_from, EntryKey::Param(_)))
            || self
                .delegated
                .iter()
                .any(|w| w.obj.mask() != 0 && matches!(w.key_from, EntryKey::Param(_)))
    }

    /// Whether `own` or `delegated` sites record a write of `(class, attr)` on an object that
    /// may be one of `obj_params` in the caller through call binding `bc`.
    pub(crate) fn records_write_on(
        &self,
        bc: &BoundCallee,
        class: &str,
        attr: &str,
        obj_params: u64,
    ) -> bool {
        self.own.iter().any(|own| {
            own.class_qualname == class
                && own.attr == attr
                && bound_params(own.obj_params, bc) & obj_params != 0
        }) || self.delegated.iter().any(|del| {
            del.class_qualname == class
                && del.attr == attr
                && bound_params(del.obj.mask(), bc) & obj_params != 0
        })
    }
}

/// One underlying write site carried inside [`PropagatedFieldWrite::origins`].
///
/// Wraps `Place` (`path` + `span`) so `positions::relocated` shifts spans in the writer's file.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct OriginSite {
    pub writer: String,
    pub place: Place,
}

/// The caller parameters a propagated write's target object may be.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ObjectTarget {
    /// Single path's may-alias mask (`m & 1 != 0` gets `self` benefit of the doubt).
    May(u64),
    /// Widened union of more than [`WRITTEN_OBJECTS_KEPT_APART`] incomparable multi-bit masks:
    /// excused by `self` only when every touched parameter maps exclusively to `self` (`m == 1`).
    All(u64),
}

impl From<u64> for ObjectTarget {
    fn from(mask: u64) -> Self {
        Self::May(mask)
    }
}

impl ObjectTarget {
    /// Whether this target may be excused as the enclosing method's own `self` (bit 0).
    pub fn may_be_own_self(self) -> bool {
        match self {
            Self::May(m) => m & 1 != 0,
            Self::All(m) => m == 1,
        }
    }

    /// Underlying bitmask of touched parameters.
    pub fn mask(self) -> u64 {
        match self {
            Self::May(m) | Self::All(m) => m,
        }
    }

    /// Map a widened `All(mask)` through a per-bit parameter mapping `f`.
    ///
    /// If any touched parameter maps to `0` (not a caller parameter), the widened bucket can no
    /// longer be excused as exclusively `self` and becomes `May(0)`. When every touched parameter
    /// maps to the same single parameter (for instance all 3+ args bound to `self`), `out` has
    /// one bit and collapses back to exact `May(out)`.
    pub fn map_all(mask: u64, f: impl Fn(u64) -> u64) -> Self {
        let mut out = 0;
        for k in 0..64 {
            let bit = 1u64 << k;
            if mask & bit != 0 {
                let mapped = f(bit);
                if mapped == 0 {
                    return Self::May(0);
                }
                out |= mapped;
            }
        }
        if out.count_ones() <= 1 {
            Self::May(out)
        } else {
            Self::All(out)
        }
    }

    /// Map this target across the call binding `bc` into the caller's parameter space.
    pub fn in_caller(self, bc: &BoundCallee) -> Self {
        match self {
            Self::May(m) => Self::May(bound_params(m, bc)),
            Self::All(m) => Self::map_all(m, |bit| bound_params(bit, bc)),
        }
    }

    #[cfg(test)]
    fn is_singleton(self) -> bool {
        matches!(self, Self::May(m) if m.count_ones() <= 1)
    }
}

/// A named thread lock carried on a propagated write (`OptInFacts::guards_writes`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PropagatedLock {
    /// `self.<attr>` acquired in a method of `defining_class` (fully qualified).
    SelfAttr {
        defining_class: String,
        attr: String,
    },
    /// Module global or class attribute lock, fully qualified.
    Global(String),
}

fn no_locks(locks: &Arc<[PropagatedLock]>) -> bool {
    locks.is_empty()
}

fn empty_locks() -> Arc<[PropagatedLock]> {
    static EMPTY: OnceLock<Arc<[PropagatedLock]>> = OnceLock::new();
    Arc::clone(EMPTY.get_or_init(|| Arc::from([])))
}

/// Bounded propagated summary of one or more delegated writes sharing a bucket.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PropagatedFieldWrite {
    pub class_qualname: String,
    pub attr: String,
    pub kind: WriteKind,
    pub key: Option<String>,
    #[serde(default)]
    pub key_from: EntryKey,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub passed: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub through_protocol: bool,
    pub fresh: bool,
    pub contexts: u64,
    pub obj: ObjectTarget,
    pub construction: Construction,
    #[serde(default, skip_serializing_if = "is_zero_binding")]
    pub indirect_binding: (u64, u64),
    #[serde(default, skip_serializing_if = "no_locks")]
    pub held_locks: Arc<[PropagatedLock]>,
    pub via_chain: SharedChain,
    pub origins: Arc<Vec<OriginSite>>,
}

impl PropagatedFieldWrite {
    /// Whether the write's fact is fresh in a function whose initializer status is `initializes`.
    pub fn fresh_in(&self, initializes: bool) -> bool {
        self.fresh || initializes && self.obj.may_be_own_self()
    }
}

/// Per-SCC-member monotonic widening state across `cycles` passes so widening never oscillates.
#[derive(Default)]
pub(crate) struct WidenedWriteBuckets {
    /// Multi-bit parameter masks widened to `All(u)` per `(facts, bucket)`.
    objects: FxHashMap<(Facts, BucketKey), u64>,
    /// Intersected lock sets per `(facts, bucket, lock_group)` once a partition widens.
    locks: FxHashMap<(Facts, BucketKey, LockGroupKey), Arc<[PropagatedLock]>>,
    /// Widened `obj_params` masks in `EffectSummary::typed_field_writes`.
    facts: FxHashMap<(Facts, String, String, WriteKind, bool), u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum LockObj {
    Mask(u64),
    All,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct LockGroupKey {
    obj: LockObj,
    fresh_yes: bool,
}

/// Join the objects of each write run in `writes` past [`WRITTEN_OBJECTS_KEPT_APART`], keeping
/// already-widened runs widened monotonically across SCC passes when `widened` is present.
pub(crate) fn join_facts_in(
    writes: &mut BTreeSet<TypedFieldWrite>,
    facts: Facts,
    mut widened: Option<&mut WidenedWriteBuckets>,
) {
    let same = |a: &TypedFieldWrite, b: &TypedFieldWrite| {
        (&a.class_qualname, &a.attr, a.kind, a.fresh)
            == (&b.class_qualname, &b.attr, b.kind, b.fresh)
    };
    let mut runs: Vec<(TypedFieldWrite, usize)> = Vec::new();
    for w in writes.iter() {
        match runs.last_mut() {
            Some((first, n)) if same(first, w) => *n += 1,
            _ => runs.push((w.clone(), 1)),
        }
    }
    for (first, n) in runs {
        let key = || {
            (
                facts,
                first.class_qualname.clone(),
                first.attr.clone(),
                first.kind,
                first.fresh,
            )
        };
        let prior = widened
            .as_deref()
            .and_then(|w| w.facts.get(&key()).copied());
        if n <= WRITTEN_OBJECTS_KEPT_APART && prior.is_none() {
            continue;
        }
        let joined: Vec<TypedFieldWrite> = writes.range(first.clone()..).take(n).cloned().collect();
        let obj_params = joined
            .iter()
            .fold(prior.unwrap_or(0), |mask, w| mask | w.obj_params);
        for w in &joined {
            writes.remove(w);
        }
        if let Some(w) = widened.as_deref_mut() {
            w.facts.insert(key(), obj_params);
        }
        writes.insert(TypedFieldWrite {
            obj_params,
            ..first
        });
    }
}

/// Pre-collapsed own sites of one callee (`(FuncKey, Facts)`), sharing one `Arc<Vec<OriginSite>>`
/// per identical bucket across all callers and all call sites.
pub(crate) struct OwnTemplate {
    class_qualname: String,
    attr: String,
    kind: WriteKind,
    key: Option<String>,
    key_from: EntryKey,
    through_protocol: bool,
    fresh: bool,
    contexts: u64,
    obj_params: u64,
    construction: Construction,
    writer: String,
    writer_host: Option<String>,
    indirect_binding: (u64, u64),
    via_chain: SharedChain,
    seed_locks: Arc<[PropagatedLock]>,
    origins: Arc<Vec<OriginSite>>,
}

/// Cache of pre-collapsed `own` write templates per `(callee, Facts)` for one propagation run.
#[derive(Default)]
pub(crate) struct OwnTemplates {
    entries: FxHashMap<(FuncKey, Facts), Arc<[OwnTemplate]>>,
}

impl OwnTemplates {
    /// Precompute templates for every callee referenced by `out` that lies outside `region`
    /// (already final), visiting each external callee at most once.
    pub(super) fn seed_external(
        &mut self,
        index: &ProjectIndex,
        out: &super::OutSites,
        nodes: &[FuncKey],
        pos: &FxHashMap<&FuncKey, usize>,
    ) {
        if index.typed_writes != crate::TypedWrites::Propagated {
            return;
        }
        let mut seen: FxHashSet<&FuncKey> = FxHashSet::default();
        for func in nodes {
            for (path, si) in out.get(func).into_iter().flatten() {
                for bc in index.files[path].call_sites[*si].project_callees() {
                    if !pos.contains_key(&bc.callee) && seen.insert(&bc.callee) {
                        self.update_func(index, &bc.callee);
                    }
                }
            }
        }
    }

    /// Recompute the cached templates of `func` (both `Body` and `Result` if present) after its
    /// summary is stored.
    pub(crate) fn update_func(&mut self, index: &ProjectIndex, func: &FuncKey) {
        if index.typed_writes != crate::TypedWrites::Propagated {
            return;
        }
        let Some(summary) = index.summary(func) else {
            return;
        };
        let guards_writes = index.opt_in.guards_writes;
        let needs_body = crate::delegates_to_callers(&func.qualname)
            || summary
                .typed_field_write_sites
                .own
                .iter()
                .any(|w| matches!(w.key_from, EntryKey::Param(_)));
        let body_facts = summary.body_facts();
        if needs_body && !summary.typed_field_write_sites.own.is_empty() {
            let built = build_own_templates(guards_writes, func, summary, summary);
            self.entries.insert((func.clone(), body_facts), built);
        } else {
            self.entries.remove(&(func.clone(), body_facts));
        }
        if let Some(iterated) = summary.iterated.as_deref()
            && !iterated.typed_field_write_sites.own.is_empty()
        {
            let built = build_own_templates(guards_writes, func, summary, iterated);
            self.entries.insert((func.clone(), Facts::Result), built);
        } else if body_facts == Facts::Body {
            self.entries.remove(&(func.clone(), Facts::Result));
        }
    }

    fn get(&self, callee: &FuncKey, which: Facts) -> &[OwnTemplate] {
        self.entries
            .get(&(callee.clone(), which))
            .map_or(&[], |a| a.as_ref())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct OwnTemplateKey {
    class_qualname: String,
    attr: String,
    kind: WriteKind,
    key: Option<String>,
    key_from: EntryKey,
    through_protocol: bool,
    fresh: bool,
    contexts: u64,
    obj_params: u64,
    construction: Construction,
    writer: String,
    writer_host: Option<String>,
    indirect_binding: (u64, u64),
    seed_locks: Arc<[PropagatedLock]>,
}

fn build_own_templates(
    guards_writes: bool,
    callee: &FuncKey,
    callee_summary: &EffectSummary,
    facts: &EffectSummary,
) -> Arc<[OwnTemplate]> {
    let own = &facts.typed_field_write_sites.own;
    let defining_class = guards_writes
        .then(|| guarded::defining_class(callee))
        .flatten();

    let mut locked_writes_by_span: FxHashMap<Span, (bool, &[LockKey])> = FxHashMap::default();
    let mut locked_fields_by_span: FxHashMap<Span, Vec<&LockKey>> = FxHashMap::default();
    if guards_writes && let Some(g) = callee_summary.guarded.as_deref() {
        for lw in &g.locked_writes {
            let through_self = matches!(lw.state, StateKey::Attr { .. });
            locked_writes_by_span
                .entry(lw.span)
                .or_insert((through_self, lw.locks.as_slice()));
        }
        for lfw in &g.locked_field_writes {
            locked_fields_by_span
                .entry(lfw.span)
                .or_default()
                .extend(lfw.locks.iter());
        }
    }

    let callee_fqn = callee.fqn();
    let mut grouped: FxHashMap<OwnTemplateKey, (SharedChain, Vec<OriginSite>)> =
        FxHashMap::default();
    let mut order: Vec<OwnTemplateKey> = Vec::new();
    for w in own {
        let seed_locks = if guards_writes {
            seed_locks_for_own(
                w,
                defining_class.as_deref(),
                &locked_writes_by_span,
                &locked_fields_by_span,
            )
        } else {
            empty_locks()
        };
        let writer = w
            .via_chain
            .last()
            .map_or_else(|| callee_fqn.clone(), |h| h.callee.clone());
        let writer_host = w.kind.through_helper().then(|| {
            w.via_chain
                .last()
                .map_or_else(|| callee_fqn.clone(), |h| h.caller.fqn())
        });
        let indirect_binding = w.indirect.as_deref().map_or((0, 0), |m| m.binding);
        let origin = OriginSite {
            writer: writer.clone(),
            place: w.place.clone(),
        };
        let key = OwnTemplateKey {
            class_qualname: w.class_qualname.clone(),
            attr: w.attr.clone(),
            kind: w.kind,
            key: w.key.clone(),
            key_from: w.key_from,
            through_protocol: w.through_protocol,
            fresh: w.fresh,
            contexts: w.contexts,
            obj_params: w.obj_params,
            construction: w.construction.clone(),
            writer,
            writer_host,
            indirect_binding,
            seed_locks,
        };
        match grouped.get_mut(&key) {
            Some((chain, origins)) => {
                origins.push(origin);
                if prefer_chain(&w.via_chain, chain) {
                    *chain = w.via_chain.clone();
                }
            }
            None => {
                order.push(key.clone());
                grouped.insert(key, (w.via_chain.clone(), vec![origin]));
            }
        }
    }

    let templates: Vec<OwnTemplate> = order
        .into_iter()
        .map(|key| {
            let (via_chain, mut origins) = grouped.remove(&key).unwrap_or_default();
            origins.sort();
            origins.dedup();
            OwnTemplate {
                class_qualname: key.class_qualname,
                attr: key.attr,
                kind: key.kind,
                key: key.key,
                key_from: key.key_from,
                through_protocol: key.through_protocol,
                fresh: key.fresh,
                contexts: key.contexts,
                obj_params: key.obj_params,
                construction: key.construction,
                writer: key.writer,
                writer_host: key.writer_host,
                indirect_binding: key.indirect_binding,
                via_chain,
                seed_locks: key.seed_locks,
                origins: Arc::new(origins),
            }
        })
        .collect();
    Arc::from(templates)
}

fn push_lock(
    out: &mut Vec<PropagatedLock>,
    lock: &LockKey,
    defining_class: Option<&str>,
    allow_self: bool,
) {
    match lock {
        LockKey::Global(fqn) => out.push(PropagatedLock::Global(fqn.clone())),
        LockKey::SelfAttr(attr) if allow_self => {
            if let Some(cls) = defining_class {
                out.push(PropagatedLock::SelfAttr {
                    defining_class: cls.to_owned(),
                    attr: attr.clone(),
                });
            }
        }
        LockKey::SelfAttr(_) | LockKey::Unnamed => {}
    }
}

fn finalize_locks(mut locks: Vec<PropagatedLock>) -> Arc<[PropagatedLock]> {
    if locks.is_empty() {
        return empty_locks();
    }
    locks.sort();
    locks.dedup();
    Arc::from(locks)
}

fn seed_locks_for_own(
    w: &TypedFieldWriteSite,
    defining_class: Option<&str>,
    locked_writes: &FxHashMap<Span, (bool, &[LockKey])>,
    locked_fields: &FxHashMap<Span, Vec<&LockKey>>,
) -> Arc<[PropagatedLock]> {
    let mut out = Vec::new();
    if let Some(&(through_self, locks)) = locked_writes.get(&w.place.span) {
        for lock in locks {
            push_lock(&mut out, lock, defining_class, through_self);
        }
        return finalize_locks(out);
    }
    if let Some(locks) = locked_fields.get(&w.place.span) {
        for lock in locks {
            push_lock(&mut out, lock, defining_class, false);
        }
    }
    if let Some(meta) = w.indirect.as_deref() {
        out.extend(meta.held_locks.iter().cloned());
    }
    finalize_locks(out)
}

fn locks_in_caller(
    guards_writes: bool,
    base: &Arc<[PropagatedLock]>,
    site: &CallSite,
    bc: &BoundCallee,
    caller_is_method: bool,
    caller_class: Option<&str>,
    caller_obj: ObjectTarget,
) -> Arc<[PropagatedLock]> {
    if !guards_writes {
        return empty_locks();
    }
    let Some(held) = site.held_locks.as_deref().filter(|h| !h.is_empty()) else {
        return Arc::clone(base);
    };
    let allow_self = caller_obj.may_be_own_self() && guarded::passes_own_self(caller_is_method, bc);
    let mut extra = Vec::new();
    for lock in held {
        push_lock(&mut extra, lock, caller_class, allow_self);
    }
    if extra.is_empty() || extra.iter().all(|l| base.binary_search(l).is_ok()) {
        return Arc::clone(base);
    }
    let mut merged = Vec::with_capacity(base.len() + extra.len());
    merged.extend(base.iter().cloned());
    merged.extend(extra);
    finalize_locks(merged)
}

fn binding_for_callee(bc: &BoundCallee, class_qualname: &str, attr: &str) -> (u64, u64) {
    let (mut field_mask, mut inst_mask) = (0u64, 0u64);
    for (k, o) in bc.params.iter().enumerate().take(64) {
        if o.fields().any(|(c, a, _)| c == class_qualname && a == attr) {
            field_mask |= 1u64 << k;
        } else if o.instance_classes().any(|c| *c == class_qualname) {
            inst_mask |= 1u64 << k;
        }
    }
    (field_mask, inst_mask)
}

/// Exact bucket key for grouping propagated writes before object/lock reduction.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct BucketKey {
    class_qualname: String,
    attr: String,
    kind: WriteKind,
    key: Option<String>,
    key_from: EntryKey,
    passed: bool,
    through_protocol: bool,
    fresh: bool,
    contexts: u64,
    /// Underlying writer fqn (`via_chain.last().callee`): keeps distinct reporting calls and
    /// delegation boundaries separate while collapsing sibling writes inside one writer.
    writer: String,
    /// For `IndirectHelper` / `IndirectItemMut`, the function hosting the indirect call so two
    /// private wrappers with different escape/delegation boundaries calling one untyped helper
    /// never share a bucket.
    writer_host: Option<String>,
    /// For `IndirectHelper` / `IndirectItemMut`, callee parameter binding mask so calls passing
    /// the target field to different helper parameters stay distinct.
    indirect_binding: (u64, u64),
}

/// Lazy origin accumulator avoiding repeated `Vec<OriginSite>` cloning across merges.
///
/// Deduplicates identical `Arc` pointers in O(1) and materializes a sorted deduplicated `Vec`
/// once in `into_arc` (returning the original `Arc` untouched when only one chunk was added).
#[derive(Default)]
struct OriginAcc {
    chunks: Vec<Arc<Vec<OriginSite>>>,
    seen: Option<FxHashSet<usize>>,
}

impl OriginAcc {
    fn from_arc(arc: Arc<Vec<OriginSite>>) -> Self {
        Self {
            chunks: vec![arc],
            seen: None,
        }
    }

    fn same_as(&self, other: &Self) -> bool {
        self.chunks.len() == 1
            && other.chunks.len() == 1
            && (Arc::ptr_eq(&self.chunks[0], &other.chunks[0])
                || self.chunks[0].as_ref() == other.chunks[0].as_ref())
    }

    fn push(&mut self, arc: Arc<Vec<OriginSite>>) {
        let ptr = Arc::as_ptr(&arc) as usize;
        if let Some(seen) = self.seen.as_mut() {
            if seen.insert(ptr) {
                self.chunks.push(arc);
            }
            return;
        }
        if self.chunks.iter().any(|c| Arc::ptr_eq(c, &arc)) {
            return;
        }
        if self.chunks.len() >= 4 {
            let mut seen: FxHashSet<usize> = self
                .chunks
                .iter()
                .map(|c| Arc::as_ptr(c) as usize)
                .collect();
            seen.insert(ptr);
            self.seen = Some(seen);
        }
        self.chunks.push(arc);
    }

    fn extend(&mut self, other: Self) {
        for arc in other.chunks {
            self.push(arc);
        }
    }

    fn into_arc(mut self) -> Arc<Vec<OriginSite>> {
        if self.chunks.len() == 1 {
            return self.chunks.pop().expect("single chunk");
        }
        let total: usize = self.chunks.iter().map(|c| c.len()).sum();
        let mut merged = Vec::with_capacity(total);
        for chunk in self.chunks {
            merged.extend(chunk.iter().cloned());
        }
        merged.sort();
        merged.dedup();
        Arc::new(merged)
    }
}

struct BucketEntry {
    held_locks: Arc<[PropagatedLock]>,
    construction: Construction,
    via_chain: SharedChain,
    origins: OriginAcc,
}

#[derive(Default)]
struct ObjGroup {
    entries: Vec<BucketEntry>,
    widened_fresh: bool,
    widened_non_fresh: bool,
}

impl ObjGroup {
    fn insert(&mut self, incoming: BucketEntry, merge_same_state: bool) {
        let is_fresh = incoming.construction == Construction::Yes;
        let already_widened = if is_fresh {
            self.widened_fresh
        } else {
            self.widened_non_fresh
        };
        if already_widened
            && let Some(existing) = self
                .entries
                .iter_mut()
                .find(|e| (e.construction == Construction::Yes) == is_fresh)
        {
            existing.held_locks = intersect_locks(&existing.held_locks, &incoming.held_locks);
            merge_into(existing, incoming);
            return;
        }
        if let Some(existing) = self.entries.iter_mut().find(|e| {
            e.held_locks == incoming.held_locks
                && (e.origins.same_as(&incoming.origins)
                    || merge_same_state && e.construction == incoming.construction)
        }) {
            merge_into(existing, incoming);
            return;
        }
        self.entries.push(incoming);
        // Bound per-object entries eagerly for both singleton and multi-bit receivers.
        if self.entries.len() > MAX_ENTRIES_PER_GROUP {
            let reduced = reduce_locks_partitioned(
                std::mem::take(&mut self.entries),
                (None, None),
                (self.widened_fresh, self.widened_non_fresh),
                merge_same_state,
            );
            self.entries = reduced.entries;
            self.widened_fresh |= reduced.fresh.is_some();
            self.widened_non_fresh |= reduced.non_fresh.is_some();
        }
    }
}

#[derive(Default)]
struct BucketState {
    singletons: FxHashMap<u64, ObjGroup>,
    multi: FxHashMap<u64, ObjGroup>,
    all: Option<(u64, ObjGroup)>,
}

impl BucketState {
    fn insert(&mut self, obj: ObjectTarget, incoming: BucketEntry) {
        match obj {
            ObjectTarget::May(m) if m.count_ones() <= 1 => {
                self.singletons
                    .entry(m)
                    .or_default()
                    .insert(incoming, false);
            }
            ObjectTarget::All(u) => {
                self.promote_multi_into_all(u);
                self.all
                    .as_mut()
                    .expect("all initialized")
                    .1
                    .insert(incoming, true);
            }
            ObjectTarget::May(m) => {
                if let Some((u, group)) = self.all.as_mut() {
                    *u |= m;
                    group.insert(incoming, true);
                    return;
                }
                self.multi.entry(m).or_default().insert(incoming, false);
                if self.multi.len() > WRITTEN_OBJECTS_KEPT_APART {
                    self.prune_redundant_multi_supersets();
                    if self.multi.len() > WRITTEN_OBJECTS_KEPT_APART {
                        self.promote_multi_into_all(0);
                    }
                }
            }
        }
    }

    /// Drop multi-bit mask entries whose exact `(held_locks, construction, origins)` already
    /// appear under a strictly smaller mask `km ⊂ m`: any caller excusing `km` via `self` also
    /// excuses `m`, and any caller reporting `km` already reports those exact origins.
    fn prune_redundant_multi_supersets(&mut self) {
        let mut masks: Vec<u64> = self.multi.keys().copied().collect();
        masks.sort_by_key(|m| (m.count_ones(), *m));
        let mut kept: Vec<u64> = Vec::with_capacity(masks.len());
        for m in masks {
            let mut group = self.multi.remove(&m).unwrap_or_default();
            if !group.widened_fresh && !group.widened_non_fresh {
                group.entries.retain(|entry| {
                    !kept.iter().any(|&km| {
                        (km & m) == km
                            && self.multi[&km].entries.iter().any(|k| {
                                k.held_locks == entry.held_locks
                                    && k.construction == entry.construction
                                    && k.origins.same_as(&entry.origins)
                            })
                    })
                });
            }
            if !group.entries.is_empty() {
                self.multi.insert(m, group);
                kept.push(m);
            }
        }
    }

    fn promote_multi_into_all(&mut self, seed: u64) {
        let (mut union, mut group) = self.all.take().unwrap_or_else(|| (0, ObjGroup::default()));
        union |= seed;
        for (m, sub) in self.multi.drain() {
            union |= m;
            group.widened_fresh |= sub.widened_fresh;
            group.widened_non_fresh |= sub.widened_non_fresh;
            group.entries.extend(sub.entries);
        }
        let reduced = reduce_locks_partitioned(
            std::mem::take(&mut group.entries),
            (None, None),
            (group.widened_fresh, group.widened_non_fresh),
            true,
        );
        group.entries = reduced.entries;
        group.widened_fresh |= reduced.fresh.is_some();
        group.widened_non_fresh |= reduced.non_fresh.is_some();
        self.all = Some((union, group));
    }
}

/// Collector accumulating delegated writes across all edges of one function's recomputation.
#[derive(Default)]
pub(crate) struct WriteSiteCollector {
    buckets: FxHashMap<BucketKey, BucketState>,
}

impl WriteSiteCollector {
    fn insert(&mut self, key: BucketKey, obj: ObjectTarget, incoming: BucketEntry) {
        self.buckets.entry(key).or_default().insert(obj, incoming);
    }

    /// Reduce every bucket and return the canonically sorted delegated writes.
    pub(crate) fn finish(
        self,
        facts: Facts,
        mut widened: Option<&mut WidenedWriteBuckets>,
    ) -> Vec<PropagatedFieldWrite> {
        let mut out = Vec::new();
        for (key, mut state) in self.buckets {
            let prior_obj = widened
                .as_deref()
                .and_then(|w| w.objects.get(&(facts, key.clone())).copied());

            let mut singleton_keys: Vec<u64> = state.singletons.keys().copied().collect();
            singleton_keys.sort_unstable();
            for m in singleton_keys {
                let group = state.singletons.remove(&m).unwrap_or_default();
                emit_group(
                    &mut out,
                    &key,
                    ObjectTarget::May(m),
                    LockObj::Mask(m),
                    group,
                    facts,
                    &mut widened,
                );
            }

            if let Some(prior_mask) = prior_obj
                && (state.all.is_some() || !state.multi.is_empty())
            {
                state.promote_multi_into_all(prior_mask);
            }
            if let Some((union, group)) = state.all {
                if let Some(w) = widened.as_deref_mut() {
                    w.objects.insert((facts, key.clone()), union);
                }
                emit_group(
                    &mut out,
                    &key,
                    ObjectTarget::All(union),
                    LockObj::All,
                    group,
                    facts,
                    &mut widened,
                );
            } else {
                let mut multi_keys: Vec<u64> = state.multi.keys().copied().collect();
                multi_keys.sort_unstable();
                for m in multi_keys {
                    let group = state.multi.remove(&m).unwrap_or_default();
                    emit_group(
                        &mut out,
                        &key,
                        ObjectTarget::May(m),
                        LockObj::Mask(m),
                        group,
                        facts,
                        &mut widened,
                    );
                }
            }
        }
        out.sort_by(propagated_order);
        out
    }
}

fn emit_group(
    out: &mut Vec<PropagatedFieldWrite>,
    key: &BucketKey,
    obj: ObjectTarget,
    lobj: LockObj,
    group: ObjGroup,
    facts: Facts,
    widened: &mut Option<&mut WidenedWriteBuckets>,
) {
    let lkey = |fresh_yes| {
        (
            facts,
            key.clone(),
            LockGroupKey {
                obj: lobj,
                fresh_yes,
            },
        )
    };
    let prior_fresh = widened
        .as_deref()
        .and_then(|w| w.locks.get(&lkey(true)).cloned());
    let prior_non_fresh = widened
        .as_deref()
        .and_then(|w| w.locks.get(&lkey(false)).cloned());
    let reduced = reduce_locks_partitioned(
        group.entries,
        (prior_fresh.as_ref(), prior_non_fresh.as_ref()),
        (group.widened_fresh, group.widened_non_fresh),
        matches!(obj, ObjectTarget::All(_)),
    );
    if let Some(w) = widened.as_deref_mut() {
        if let Some(locks) = reduced.fresh {
            w.locks.insert(lkey(true), locks);
        }
        if let Some(locks) = reduced.non_fresh {
            w.locks.insert(lkey(false), locks);
        }
    }
    for entry in reduced.entries {
        out.push(PropagatedFieldWrite {
            class_qualname: key.class_qualname.clone(),
            attr: key.attr.clone(),
            kind: key.kind,
            key: key.key.clone(),
            key_from: key.key_from,
            passed: key.passed,
            through_protocol: key.through_protocol,
            fresh: key.fresh,
            contexts: key.contexts,
            obj,
            construction: entry.construction,
            indirect_binding: key.indirect_binding,
            held_locks: entry.held_locks,
            via_chain: entry.via_chain,
            origins: entry.origins.into_arc(),
        });
    }
}

fn propagated_order(a: &PropagatedFieldWrite, b: &PropagatedFieldWrite) -> Ordering {
    (&a.class_qualname, &a.attr, a.kind, &a.key, a.key_from)
        .cmp(&(&b.class_qualname, &b.attr, b.kind, &b.key, b.key_from))
        .then_with(|| {
            (
                a.passed,
                a.through_protocol,
                a.fresh,
                a.contexts,
                a.obj,
                a.indirect_binding,
                &a.held_locks,
                &a.construction,
            )
                .cmp(&(
                    b.passed,
                    b.through_protocol,
                    b.fresh,
                    b.contexts,
                    b.obj,
                    b.indirect_binding,
                    &b.held_locks,
                    &b.construction,
                ))
        })
        .then_with(|| chain_cmp(&a.via_chain, &b.via_chain))
}

fn join_construction(a: &Construction, b: &Construction) -> Construction {
    if a == b { a.clone() } else { Construction::No }
}

/// Earliest source-order chain comparison: `(path, span, callee, caller)` per hop.
pub fn chain_cmp(a: &[Arc<CallHop>], b: &[Arc<CallHop>]) -> Ordering {
    for (ha, hb) in a.iter().zip(b.iter()) {
        let ord = (&ha.path, ha.span, &ha.callee, &ha.caller)
            .cmp(&(&hb.path, hb.span, &hb.callee, &hb.caller));
        if ord != Ordering::Equal {
            return ord;
        }
    }
    a.len().cmp(&b.len())
}

fn prefer_chain(incoming: &[Arc<CallHop>], existing: &[Arc<CallHop>]) -> bool {
    incoming
        .len()
        .cmp(&existing.len())
        .then_with(|| chain_cmp(incoming, existing))
        == Ordering::Less
}

fn merge_into(existing: &mut BucketEntry, incoming: BucketEntry) {
    existing.construction = join_construction(&existing.construction, &incoming.construction);
    existing.origins.extend(incoming.origins);
    if prefer_chain(&incoming.via_chain, &existing.via_chain) {
        existing.via_chain = incoming.via_chain;
    }
}

fn intersect_locks(a: &[PropagatedLock], b: &[PropagatedLock]) -> Arc<[PropagatedLock]> {
    if a.is_empty() || b.is_empty() {
        return empty_locks();
    }
    let mut out = Vec::new();
    let (mut i, mut j) = (0, 0);
    while i < a.len() && j < b.len() {
        match a[i].cmp(&b[j]) {
            Ordering::Less => i += 1,
            Ordering::Greater => j += 1,
            Ordering::Equal => {
                out.push(a[i].clone());
                i += 1;
                j += 1;
            }
        }
    }
    if out.is_empty() {
        empty_locks()
    } else {
        Arc::from(out)
    }
}

type LockSet = Arc<[PropagatedLock]>;

struct PartitionedLocks {
    entries: Vec<BucketEntry>,
    fresh: Option<LockSet>,
    non_fresh: Option<LockSet>,
}

/// Reduce entries sharing one `(BucketKey, obj)`: merge identical `(held_locks, origins)` first
/// (joining `Construction::Yes` + `No` on the exact same origins), then reduce `Construction::Yes`
/// and non-`Yes` partitions independently so widening locks on fresh calls never strips a lock
/// from non-fresh calls.
fn reduce_locks_partitioned(
    entries: Vec<BucketEntry>,
    (prior_fresh, prior_non_fresh): (Option<&LockSet>, Option<&LockSet>),
    (force_fresh, force_non_fresh): (bool, bool),
    merge_same_state: bool,
) -> PartitionedLocks {
    let mut merged: Vec<BucketEntry> = Vec::new();
    for incoming in entries {
        if let Some(existing) = merged.iter_mut().find(|e| {
            e.held_locks == incoming.held_locks
                && (e.origins.same_as(&incoming.origins)
                    || merge_same_state && e.construction == incoming.construction)
        }) {
            merge_into(existing, incoming);
        } else {
            merged.push(incoming);
        }
    }
    let (fresh_part, non_fresh_part): (Vec<BucketEntry>, Vec<BucketEntry>) = merged
        .into_iter()
        .partition(|e| e.construction == Construction::Yes);
    let (mut out, fresh) = reduce_locks_part(fresh_part, prior_fresh, force_fresh);
    let (non_fresh_out, non_fresh) =
        reduce_locks_part(non_fresh_part, prior_non_fresh, force_non_fresh);
    out.extend(non_fresh_out);
    PartitionedLocks {
        entries: out,
        fresh,
        non_fresh,
    }
}

fn reduce_locks_part(
    mut entries: Vec<BucketEntry>,
    prior_locks: Option<&Arc<[PropagatedLock]>>,
    force_widen: bool,
) -> (Vec<BucketEntry>, Option<Arc<[PropagatedLock]>>) {
    if entries.is_empty() {
        return (entries, None);
    }
    entries.sort_by(|a, b| {
        a.held_locks
            .cmp(&b.held_locks)
            .then_with(|| chain_cmp(&a.via_chain, &b.via_chain))
    });
    let mut distinct_locks = 0usize;
    let mut prev_locks: Option<&[PropagatedLock]> = None;
    for entry in &entries {
        if prev_locks != Some(entry.held_locks.as_ref()) {
            distinct_locks += 1;
            prev_locks = Some(entry.held_locks.as_ref());
        }
    }
    if !force_widen
        && prior_locks.is_none()
        && distinct_locks <= MAX_LOCK_SETS
        && entries.len() <= MAX_ENTRIES_PER_GROUP
    {
        return (entries, None);
    }
    let mut iter = entries.into_iter();
    let mut combined = iter.next().expect("non-empty partition");
    let mut locks = match prior_locks {
        Some(prev) => intersect_locks(prev, &combined.held_locks),
        None => Arc::clone(&combined.held_locks),
    };
    for next in iter {
        locks = intersect_locks(&locks, &next.held_locks);
        merge_into(&mut combined, next);
    }
    combined.held_locks = Arc::clone(&locks);
    (vec![combined], Some(locks))
}

fn map_construction(
    construction: &Construction,
    here: Option<&super::Resolver<'_>>,
    site: &CallSite,
    bc: &BoundCallee,
) -> Construction {
    match (construction, here) {
        (Construction::Yes, Some(_)) => Construction::Yes,
        (Construction::Param { param, own, cond }, Some(r)) => {
            r.through_param((site, bc), *param, *own, cond, false)
        }
        _ => Construction::No,
    }
}

/// Transfer typed field writes across one call edge into the caller's `own` sites (for direct
/// indirect-helper writes), `collector` (for delegated writes), and `typed_field_writes`.
#[allow(clippy::too_many_arguments)]
pub(super) fn transfer_typed_writes(
    index: &ProjectIndex,
    own_templates: &OwnTemplates,
    t: &mut EffectSummary,
    collector: &mut WriteSiteCollector,
    caller: &FuncKey,
    caller_is_method: bool,
    (site, path): (&CallSite, &Path),
    bc: &BoundCallee,
    callee: &EffectSummary,
    facts: &EffectSummary,
    from: Facts,
    lead: &[Arc<CallHop>],
    rewrite: bool,
    here: Option<&super::Resolver<'_>>,
    contexts: u64,
) {
    let guards_writes = index.opt_in.guards_writes;
    let caller_class = guards_writes
        .then(|| guarded::defining_class(caller))
        .flatten();

    for w in indirect_writes(index, site, bc, callee, facts, lead) {
        let construction = match (w.through, here) {
            (Through::Instance | Through::Items, Some(r))
                if !may_keep_at_call(facts, w.param, site, bc) =>
            {
                r.through_arg(Some(w.origin), true)
            }
            _ => Construction::No,
        };
        let via_chain = w.via_chain(lead);
        let indirect = w.kind.through_helper().then(|| {
            let binding = binding_for_callee(bc, w.class, w.attr);
            let held_locks = if guards_writes {
                let allow_self =
                    w.obj_params & 1 != 0 && guarded::passes_own_self(caller_is_method, bc);
                let mut locks = Vec::new();
                for lock in site.held_locks.iter().flatten() {
                    push_lock(&mut locks, lock, caller_class.as_deref(), allow_self);
                }
                finalize_locks(locks)
            } else {
                empty_locks()
            };
            Box::new(IndirectCallMeta {
                binding,
                held_locks,
            })
        });
        let written = TypedFieldWriteSite {
            class_qualname: w.class.to_owned(),
            attr: w.attr.to_owned(),
            kind: w.kind,
            place: Place::new(path, site.span),
            obj_params: w.obj_params,
            fresh: w.origin.fresh,
            key: None,
            construction,
            contexts: if via_chain.is_empty() { 0 } else { contexts },
            via_chain,
            through_protocol: false,
            key_from: EntryKey::Written,
            passed: false,
            indirect,
        };
        match w.keys {
            Some(keys) => {
                for key in keys {
                    insert_own_site(
                        t,
                        caller,
                        TypedFieldWriteSite {
                            key: key.clone(),
                            ..written.clone()
                        },
                    );
                }
            }
            None => insert_own_site(t, caller, written),
        }
    }

    let delegates = rewrite || crate::delegates_to_callers(&bc.callee.qualname);
    let templates = own_templates.get(&bc.callee, from);

    for tmpl in templates {
        if is_fqn_of(&tmpl.writer, caller) {
            continue;
        }
        let caller_obj = ObjectTarget::May(bound_params(tmpl.obj_params, bc));
        let construction = map_construction(&tmpl.construction, here, site, bc);
        let held_locks = locks_in_caller(
            guards_writes,
            &tmpl.seed_locks,
            site,
            bc,
            caller_is_method,
            caller_class.as_deref(),
            caller_obj,
        );
        let via_chain = extend_chain(lead, &tmpl.via_chain, rewrite);
        if let EntryKey::Param(p) = tmpl.key_from {
            let (key, key_from) = bc.passed_key(p);
            let bkey = BucketKey {
                class_qualname: tmpl.class_qualname.clone(),
                attr: tmpl.attr.clone(),
                kind: tmpl.kind,
                key,
                key_from,
                passed: true,
                through_protocol: tmpl.through_protocol,
                fresh: tmpl.fresh,
                contexts: tmpl.contexts | contexts,
                writer: tmpl.writer.clone(),
                writer_host: tmpl.writer_host.clone(),
                indirect_binding: tmpl.indirect_binding,
            };
            collector.insert(
                bkey,
                caller_obj,
                BucketEntry {
                    held_locks: Arc::clone(&held_locks),
                    construction: construction.clone(),
                    via_chain: via_chain.clone(),
                    origins: OriginAcc::from_arc(Arc::clone(&tmpl.origins)),
                },
            );
        }
        if delegates {
            let key_from = match tmpl.key_from {
                EntryKey::Param(_) => EntryKey::Written,
                other => other,
            };
            let bkey = BucketKey {
                class_qualname: tmpl.class_qualname.clone(),
                attr: tmpl.attr.clone(),
                kind: tmpl.kind,
                key: tmpl.key.clone(),
                key_from,
                passed: false,
                through_protocol: tmpl.through_protocol,
                fresh: tmpl.fresh,
                contexts: tmpl.contexts | contexts,
                writer: tmpl.writer.clone(),
                writer_host: tmpl.writer_host.clone(),
                indirect_binding: tmpl.indirect_binding,
            };
            collector.insert(
                bkey,
                caller_obj,
                BucketEntry {
                    held_locks,
                    construction,
                    via_chain,
                    origins: OriginAcc::from_arc(Arc::clone(&tmpl.origins)),
                },
            );
        }
    }

    for w in &facts.typed_field_write_sites.delegated {
        let wants_passed = matches!(w.key_from, EntryKey::Param(_));
        let wants_delegated = delegates && !(w.passed && wants_passed);
        if !wants_passed && !wants_delegated {
            continue;
        }
        let last_hop = w
            .via_chain
            .last()
            .expect("propagated write chain is non-empty");
        if is_fqn_of(&last_hop.callee, caller) {
            continue;
        }
        let caller_obj = w.obj.in_caller(bc);
        let construction = map_construction(&w.construction, here, site, bc);
        let held_locks = locks_in_caller(
            guards_writes,
            &w.held_locks,
            site,
            bc,
            caller_is_method,
            caller_class.as_deref(),
            caller_obj,
        );
        let via_chain = extend_chain(lead, &w.via_chain, rewrite);
        let writer_host = w.kind.through_helper().then(|| last_hop.caller.fqn());
        if let EntryKey::Param(p) = w.key_from {
            let (key, key_from) = bc.passed_key(p);
            let bkey = BucketKey {
                class_qualname: w.class_qualname.clone(),
                attr: w.attr.clone(),
                kind: w.kind,
                key,
                key_from,
                passed: true,
                through_protocol: w.through_protocol,
                fresh: w.fresh,
                contexts: w.contexts | contexts,
                writer: last_hop.callee.clone(),
                writer_host: writer_host.clone(),
                indirect_binding: w.indirect_binding,
            };
            collector.insert(
                bkey,
                caller_obj,
                BucketEntry {
                    held_locks: Arc::clone(&held_locks),
                    construction: construction.clone(),
                    via_chain: via_chain.clone(),
                    origins: OriginAcc::from_arc(Arc::clone(&w.origins)),
                },
            );
        }
        if wants_delegated {
            let key_from = match w.key_from {
                EntryKey::Param(_) => EntryKey::Written,
                other => other,
            };
            let bkey = BucketKey {
                class_qualname: w.class_qualname.clone(),
                attr: w.attr.clone(),
                kind: w.kind,
                key: w.key.clone(),
                key_from,
                passed: w.passed,
                through_protocol: w.through_protocol,
                fresh: w.fresh,
                contexts: w.contexts | contexts,
                writer: last_hop.callee.clone(),
                writer_host,
                indirect_binding: w.indirect_binding,
            };
            collector.insert(
                bkey,
                caller_obj,
                BucketEntry {
                    held_locks,
                    construction,
                    via_chain,
                    origins: OriginAcc::from_arc(Arc::clone(&w.origins)),
                },
            );
        }
    }

    for w in &facts.typed_field_writes {
        let (obj_params, fresh) = w.in_caller(caller, t, bc);
        if fresh == w.fresh && obj_params == w.obj_params {
            if !t.typed_field_writes.contains(w) {
                t.typed_field_writes.insert(w.clone());
            }
        } else {
            t.typed_field_writes.insert(TypedFieldWrite {
                fresh,
                obj_params,
                ..w.clone()
            });
        }
    }
}

/// Function holding the original write of an own site (`None` = the summary owner itself).
fn own_site_origin(site: &TypedFieldWriteSite) -> Option<&str> {
    site.via_chain.last().map(|h| h.callee.as_str())
}

/// Insert an own typed write site (direct or direct `IndirectHelper` / `IndirectItemMut`), keeping
/// one shortest chain per original write and written object (`obj_params`).
pub(crate) fn insert_own_site(s: &mut EffectSummary, owner: &FuncKey, site: TypedFieldWriteSite) {
    let origin = own_site_origin(&site);
    if origin.is_some_and(|o| is_fqn_of(o, owner)) {
        return;
    }
    let first = TypedFieldWriteSite {
        class_qualname: site.class_qualname.clone(),
        attr: site.attr.clone(),
        kind: site.kind,
        place: site.place.clone(),
        via_chain: Vec::new(),
        obj_params: 0,
        fresh: false,
        key: None,
        construction: Construction::No,
        contexts: 0,
        through_protocol: false,
        key_from: EntryKey::Written,
        passed: false,
        indirect: None,
    };
    let existing = s
        .typed_field_write_sites
        .own
        .range(first..)
        .take_while(|t| {
            t.class_qualname == site.class_qualname
                && t.attr == site.attr
                && t.kind == site.kind
                && t.place == site.place
        })
        .find(|t| {
            t.obj_params == site.obj_params
                && t.key == site.key
                && t.key_from == site.key_from
                && t.passed == site.passed
                && t.contexts == site.contexts
                && t.indirect == site.indirect
                && own_site_origin(t) == origin
        })
        .cloned();
    let mut site = site;
    if let Some(existing) = existing {
        let construction = join_construction(&existing.construction, &site.construction);
        if existing.via_chain.len() <= site.via_chain.len() {
            if existing.construction != construction {
                s.typed_field_write_sites.own.remove(&existing);
                s.typed_field_write_sites.own.insert(TypedFieldWriteSite {
                    construction,
                    ..existing
                });
            }
            return;
        }
        s.typed_field_write_sites.own.remove(&existing);
        site.construction = construction;
    }
    s.typed_field_write_sites.own.insert(site);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::positions;
    use std::path::PathBuf;

    fn origin(writer: &str, path: &str, start: u32) -> OriginSite {
        OriginSite {
            writer: writer.to_owned(),
            place: Place::new(
                Path::new(path),
                Span {
                    start,
                    end: start + 5,
                },
            ),
        }
    }

    fn hop(caller: &str, callee: &str, path: &str, start: u32) -> Arc<CallHop> {
        Arc::new(CallHop {
            caller: FuncKey {
                module: "m".to_owned(),
                qualname: caller.to_owned(),
            },
            callee: callee.to_owned(),
            span: Span {
                start,
                end: start + 4,
            },
            path: PathBuf::from(path),
        })
    }

    fn bucket_key(attr: &str) -> BucketKey {
        BucketKey {
            class_qualname: "m.Model".to_owned(),
            attr: attr.to_owned(),
            kind: WriteKind::DirectAttr,
            key: None,
            key_from: EntryKey::Written,
            passed: false,
            through_protocol: false,
            fresh: false,
            contexts: 0,
            writer: "m._h".to_owned(),
            writer_host: None,
            indirect_binding: (0, 0),
        }
    }

    fn global_lock(name: &str) -> PropagatedLock {
        PropagatedLock::Global(format!("m.{name}"))
    }

    #[test]
    fn object_target_all_collapses_when_all_map_to_self_and_rejects_missing_bit() {
        assert!(ObjectTarget::May(0b11).may_be_own_self());
        assert!(!ObjectTarget::All(0b11).may_be_own_self());
        assert!(ObjectTarget::All(0b1).may_be_own_self());
        assert_eq!(
            ObjectTarget::map_all(0b111, |_| 0b1),
            ObjectTarget::May(0b1)
        );
        assert_eq!(
            ObjectTarget::map_all(0b111, |b| if b == 0b100 { 0 } else { 0b1 }),
            ObjectTarget::May(0)
        );
        assert_eq!(
            ObjectTarget::map_all(0b111, |b| if b == 0b100 { 0b10 } else { 0b1 }),
            ObjectTarget::All(0b11)
        );
    }

    #[test]
    fn origin_acc_preserves_single_arc_dedups_many_chunks_and_checks_equality() {
        let a = Arc::new(vec![origin("m._h", "m.py", 10), origin("m._h", "m.py", 20)]);
        let a_copy = Arc::new(vec![origin("m._h", "m.py", 10), origin("m._h", "m.py", 20)]);
        let b = Arc::new(vec![origin("m._h", "m.py", 99)]);
        assert!(OriginAcc::from_arc(Arc::clone(&a)).same_as(&OriginAcc::from_arc(Arc::clone(&a))));
        assert!(OriginAcc::from_arc(Arc::clone(&a)).same_as(&OriginAcc::from_arc(a_copy)));
        assert!(!OriginAcc::from_arc(Arc::clone(&a)).same_as(&OriginAcc::from_arc(b)));

        let mut single = OriginAcc::from_arc(Arc::clone(&a));
        single.push(Arc::clone(&a));
        let out_single = single.into_arc();
        assert!(Arc::ptr_eq(&out_single, &a));

        let mut acc = OriginAcc::from_arc(Arc::clone(&a));
        let chunks: Vec<Arc<Vec<OriginSite>>> = (0..6u32)
            .map(|i| Arc::new(vec![origin("m._h", "m.py", 30 + i * 10)]))
            .collect();
        for c in &chunks {
            acc.push(Arc::clone(c));
        }
        acc.push(Arc::clone(&chunks[0]));
        let merged = acc.into_arc();
        let starts: Vec<u32> = merged.iter().map(|o| o.place.span.start).collect();
        assert_eq!(starts, vec![10, 20, 30, 40, 50, 60, 70, 80]);
    }

    #[test]
    fn lock_sets_partition_fresh_and_non_fresh_and_widen_eagerly_and_monotonically() {
        let bk = bucket_key("x");
        let common = global_lock("COMMON");
        let mk_entry =
            |locks: Vec<PropagatedLock>, construction: Construction, span: u32, orig: u32| {
                BucketEntry {
                    held_locks: finalize_locks(locks),
                    construction,
                    via_chain: vec![hop("f", "m._h", "m.py", span)],
                    origins: OriginAcc::from_arc(Arc::new(vec![origin("m._h", "m.py", orig)])),
                }
            };

        // Guarded, unguarded, and fresh entries stay separate; fresh widening never strips COMMON
        // from the non-fresh entry.
        let mut c1 = WriteSiteCollector::default();
        c1.insert(
            bk.clone(),
            ObjectTarget::May(1),
            mk_entry(vec![common.clone()], Construction::No, 10, 1),
        );
        for i in 0..10u32 {
            c1.insert(
                bk.clone(),
                ObjectTarget::May(1),
                mk_entry(
                    vec![global_lock(&format!("FL{i}"))],
                    Construction::Yes,
                    20 + i,
                    100 + i,
                ),
            );
        }
        let partitioned = c1.finish(Facts::Body, None);
        assert_eq!(partitioned.len(), 2);
        let non_fresh = partitioned
            .iter()
            .find(|w| w.construction == Construction::No)
            .unwrap();
        let fresh = partitioned
            .iter()
            .find(|w| w.construction == Construction::Yes)
            .unwrap();
        assert_eq!(non_fresh.held_locks.as_ref(), std::slice::from_ref(&common));
        assert!(fresh.held_locks.is_empty());

        // Over MAX_ENTRIES_PER_GROUP distinct lock sets on a singleton receiver trigger eager
        // reduction and widen monotonically across SCC passes.
        let mut widened = WidenedWriteBuckets::default();
        let mut c2 = WriteSiteCollector::default();
        for i in 0..40u32 {
            c2.insert(
                bk.clone(),
                ObjectTarget::May(1),
                mk_entry(
                    vec![common.clone(), global_lock(&format!("L{i}"))],
                    Construction::No,
                    10 + i,
                    i,
                ),
            );
        }
        let pass1 = c2.finish(Facts::Body, Some(&mut widened));
        assert_eq!(pass1.len(), 1);
        assert_eq!(pass1[0].held_locks.as_ref(), std::slice::from_ref(&common));
        assert_eq!(pass1[0].origins.len(), 40);

        let mut c3 = WriteSiteCollector::default();
        c3.insert(
            bk.clone(),
            ObjectTarget::May(1),
            mk_entry(vec![global_lock("OTHER")], Construction::No, 50, 99),
        );
        let pass2 = c3.finish(Facts::Body, Some(&mut widened));
        assert_eq!(pass2.len(), 1);
        assert!(pass2[0].held_locks.is_empty());
    }

    #[test]
    fn multi_bit_reduction_prunes_redundant_supersets_widens_past_eight_and_preserves_singletons() {
        let bk = bucket_key("x");
        // Nine comparable supersets of 0b011 sharing one origin prune down to 1 exact mask.
        let shared_origin = Arc::new(vec![origin("m._h", "m.py", 1)]);
        let mut comparable = WriteSiteCollector::default();
        for k in 0..9u32 {
            let mask = if k == 0 {
                0b11
            } else {
                0b11 | (1u64 << (k + 1))
            };
            comparable.insert(
                bk.clone(),
                ObjectTarget::May(mask),
                BucketEntry {
                    held_locks: empty_locks(),
                    construction: Construction::No,
                    via_chain: vec![hop("f", "m._h", "m.py", k)],
                    origins: OriginAcc::from_arc(Arc::clone(&shared_origin)),
                },
            );
        }
        let pruned = comparable.finish(Facts::Body, None);
        assert_eq!(pruned.len(), 1);
        assert_eq!(pruned[0].obj, ObjectTarget::May(0b11));

        let mut widened = WidenedWriteBuckets::default();
        let mut collector = WriteSiteCollector::default();
        for bit in 0..9u32 {
            collector.insert(
                bk.clone(),
                ObjectTarget::May(1u64 << bit),
                BucketEntry {
                    held_locks: empty_locks(),
                    construction: Construction::No,
                    via_chain: vec![hop("f", "m._h", "m.py", bit)],
                    origins: OriginAcc::from_arc(Arc::new(vec![origin("m._h", "m.py", bit)])),
                },
            );
        }
        let mut mask_union = 0u64;
        let mut idx = 100u32;
        for i in 0..7u32 {
            for j in (i + 1)..7u32 {
                let m = (1u64 << i) | (1u64 << j);
                mask_union |= m;
                collector.insert(
                    bk.clone(),
                    ObjectTarget::May(m),
                    BucketEntry {
                        held_locks: empty_locks(),
                        construction: Construction::No,
                        via_chain: vec![hop("f", "m._h", "m.py", idx)],
                        origins: OriginAcc::from_arc(Arc::new(vec![origin("m._h", "m.py", idx)])),
                    },
                );
                idx += 1;
            }
        }
        let out = collector.finish(Facts::Body, Some(&mut widened));
        let singletons: Vec<_> = out.iter().filter(|w| w.obj.is_singleton()).collect();
        let alls: Vec<_> = out
            .iter()
            .filter(|w| matches!(w.obj, ObjectTarget::All(_)))
            .collect();
        assert_eq!(singletons.len(), 9);
        assert_eq!(alls.len(), 1);
        assert_eq!(alls[0].obj, ObjectTarget::All(mask_union));

        // Next SCC pass with 1 multi-bit mask stays widened and grows monotonically.
        let mut c2 = WriteSiteCollector::default();
        c2.insert(
            bk.clone(),
            ObjectTarget::May((1 << 10) | (1 << 11)),
            BucketEntry {
                held_locks: empty_locks(),
                construction: Construction::No,
                via_chain: vec![hop("f", "m._h", "m.py", 500)],
                origins: OriginAcc::from_arc(Arc::new(vec![origin("m._h", "m.py", 500)])),
            },
        );
        let out2 = c2.finish(Facts::Body, Some(&mut widened));
        assert_eq!(out2.len(), 1);
        assert_eq!(
            out2[0].obj,
            ObjectTarget::All(mask_union | (1 << 10) | (1 << 11))
        );
    }

    #[test]
    fn without_locations_preserves_origin_count_and_relocation_shifts_cross_file_origins() {
        let make = |shift: u32| TypedWriteSites {
            own: BTreeSet::new(),
            delegated: vec![PropagatedFieldWrite {
                class_qualname: "m.Model".to_owned(),
                attr: "x".to_owned(),
                kind: WriteKind::DirectAttr,
                key: None,
                key_from: EntryKey::Written,
                passed: false,
                through_protocol: false,
                fresh: false,
                contexts: 0,
                obj: ObjectTarget::May(1),
                construction: Construction::No,
                indirect_binding: (0, 0),
                held_locks: empty_locks(),
                via_chain: vec![hop("caller", "helper._h", "caller.py", 100)],
                origins: Arc::new(vec![
                    origin("helper._h", "helper.py", 10 + shift),
                    origin("helper._h", "helper.py", 30 + shift),
                ]),
            }],
        };
        let before = make(0);
        let shifted = make(5);
        let zeroed_before = before.clone().without_locations();
        let zeroed_shifted = shifted.clone().without_locations();
        assert_eq!(zeroed_before.delegated[0].origins.len(), 2);
        assert_eq!(zeroed_before, zeroed_shifted);

        let reloc = positions::relocation(
            Path::new("helper.py"),
            &before.delegated[0].origins,
            &shifted.delegated[0].origins,
        )
        .expect("monotonic shift produces relocation");
        let moved = positions::relocated(
            &before,
            Path::new("caller.py"),
            Path::new("helper.py"),
            &reloc,
        )
        .expect("relocation succeeds")
        .expect("origins in helper.py moved");
        assert_eq!(moved, shifted);
    }

    #[test]
    fn join_facts_in_keeps_widened_run_monotonic_across_scc_passes() {
        let mut widened = WidenedWriteBuckets::default();
        let mut pass1: BTreeSet<TypedFieldWrite> = (0..10u32)
            .map(|i| TypedFieldWrite {
                class_qualname: "m.Model".to_owned(),
                attr: "x".to_owned(),
                kind: WriteKind::DirectAttr,
                fresh: false,
                obj_params: 1u64 << i,
            })
            .collect();
        join_facts_in(&mut pass1, Facts::Body, Some(&mut widened));
        assert_eq!(pass1.len(), 1);
        assert_eq!(pass1.iter().next().unwrap().obj_params, (1u64 << 10) - 1);

        let mut pass2 = BTreeSet::from([
            TypedFieldWrite {
                class_qualname: "m.Model".to_owned(),
                attr: "x".to_owned(),
                kind: WriteKind::DirectAttr,
                fresh: false,
                obj_params: 1u64 << 12,
            },
            TypedFieldWrite {
                class_qualname: "m.Model".to_owned(),
                attr: "x".to_owned(),
                kind: WriteKind::DirectAttr,
                fresh: false,
                obj_params: 1u64 << 13,
            },
        ]);
        join_facts_in(&mut pass2, Facts::Body, Some(&mut widened));
        assert_eq!(pass2.len(), 1);
        assert_eq!(
            pass2.iter().next().unwrap().obj_params,
            ((1u64 << 10) - 1) | (1u64 << 12) | (1u64 << 13)
        );
    }
}
