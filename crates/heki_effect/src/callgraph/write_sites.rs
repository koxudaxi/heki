//! Bounded, order-independent accumulation of [`TypedFieldWriteSite`] during call-graph
//! propagation.
//!
//! Each write identity keeps at most [`WRITTEN_OBJECTS_KEPT_APART`] distinct `obj_params` masks
//! separate. Once a bucket exceeds that limit (for example down a chain of private helpers that
//! each pass a choice of parameters), it collapses into one deterministic joined site whose
//! fields combine by a commutative, associative, idempotent merge.

use crate::{
    Construction, EffectSummary, EntryKey, Facts, FuncKey, TypedFieldWriteSite,
    WRITTEN_OBJECTS_KEPT_APART, WriteKind,
};
use heki_ast::Place;
use rustc_hash::FxHashMap;
use std::collections::BTreeSet;

/// Identity of a typed write site apart from its written-object parameter mask (`obj_params`),
/// call chain, construction provenance, and protocol flag.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct WriteSiteBucketKey {
    class_qualname: String,
    attr: String,
    kind: WriteKind,
    place: Place,
    key: Option<String>,
    key_from: EntryKey,
    passed: bool,
    contexts: u64,
    fresh: bool,
    origin: Option<String>,
}

impl WriteSiteBucketKey {
    fn of(site: &TypedFieldWriteSite) -> Self {
        Self {
            class_qualname: site.class_qualname.clone(),
            attr: site.attr.clone(),
            kind: site.kind,
            place: site.place.clone(),
            key: site.key.clone(),
            key_from: site.key_from,
            passed: site.passed,
            contexts: site.contexts,
            fresh: site.fresh,
            origin: site_origin(site).map(str::to_owned),
        }
    }
}

enum WriteSiteBucket {
    /// Distinct `obj_params` masks kept apart, up to [`WRITTEN_OBJECTS_KEPT_APART`].
    Separate(Vec<TypedFieldWriteSite>),
    /// Collapsed once distinct `obj_params` masks exceed [`WRITTEN_OBJECTS_KEPT_APART`].
    Joined(TypedFieldWriteSite),
}

impl WriteSiteBucket {
    fn single(site: TypedFieldWriteSite) -> Self {
        Self::Separate(vec![site])
    }

    fn insert(&mut self, site: TypedFieldWriteSite) {
        match self {
            Self::Joined(joined) => merge_site(joined, site),
            Self::Separate(sites) => {
                if let Some(existing) = sites.iter_mut().find(|s| s.obj_params == site.obj_params) {
                    merge_site(existing, site);
                    return;
                }
                if sites.len() < WRITTEN_OBJECTS_KEPT_APART {
                    sites.push(site);
                    return;
                }
                let mut iter = std::mem::take(sites).into_iter();
                let mut joined = iter.next().expect("non-empty bucket");
                for other in iter {
                    merge_site(&mut joined, other);
                }
                merge_site(&mut joined, site);
                *self = Self::Joined(joined);
            }
        }
    }
}

/// Associative, commutative, idempotent merge of two sites in the same bucket: bitwise OR on
/// `obj_params`, shortest then lexicographically smallest `via_chain`, equality-meet on
/// `construction`, and boolean OR on `through_protocol`.
fn merge_site(into: &mut TypedFieldWriteSite, incoming: TypedFieldWriteSite) {
    into.obj_params |= incoming.obj_params;
    if into.construction != incoming.construction {
        into.construction = Construction::No;
    }
    into.through_protocol |= incoming.through_protocol;
    if (incoming.via_chain.len(), &incoming.via_chain) < (into.via_chain.len(), &into.via_chain) {
        into.via_chain = incoming.via_chain;
    }
}

/// Accumulator for a summary's `typed_field_write_sites` during one [`super::recompute`].
#[derive(Default)]
pub(super) struct WriteSites {
    buckets: FxHashMap<WriteSiteBucketKey, WriteSiteBucket>,
}

impl WriteSites {
    pub(super) fn from_set(sites: BTreeSet<TypedFieldWriteSite>) -> Self {
        let mut out = Self {
            buckets: FxHashMap::with_capacity_and_hasher(sites.len(), Default::default()),
        };
        for site in sites {
            out.insert_unchecked(site);
        }
        out
    }

    /// Insert `site` for `owner`, dropping writes whose original writer is `owner` itself
    /// returning around a call cycle.
    pub(super) fn insert(&mut self, owner: &FuncKey, site: TypedFieldWriteSite) {
        if site_origin(&site).is_some_and(|o| is_fqn_of(o, owner)) {
            return;
        }
        self.insert_unchecked(site);
    }

    fn insert_unchecked(&mut self, site: TypedFieldWriteSite) {
        let key = WriteSiteBucketKey::of(&site);
        match self.buckets.get_mut(&key) {
            Some(bucket) => bucket.insert(site),
            None => {
                self.buckets.insert(key, WriteSiteBucket::single(site));
            }
        }
    }

    pub(super) fn into_set(self) -> BTreeSet<TypedFieldWriteSite> {
        let mut out = BTreeSet::new();
        for bucket in self.buckets.into_values() {
            match bucket {
                WriteSiteBucket::Separate(sites) => out.extend(sites),
                WriteSiteBucket::Joined(site) => {
                    out.insert(site);
                }
            }
        }
        out
    }
}

/// Pair of [`WriteSites`] accumulators for a function's body and its iterated result during one
/// [`super::recompute`].
pub(super) struct RecomputeWriteSites {
    body: WriteSites,
    iterated: WriteSites,
}

impl RecomputeWriteSites {
    pub(super) fn take_from(s: &mut EffectSummary) -> Self {
        let body = WriteSites::from_set(std::mem::take(&mut s.typed_field_write_sites));
        let iterated = s
            .iterated
            .as_deref_mut()
            .map(|it| WriteSites::from_set(std::mem::take(&mut it.typed_field_write_sites)))
            .unwrap_or_default();
        Self { body, iterated }
    }

    pub(super) fn for_facts(&mut self, into: Facts) -> &mut WriteSites {
        match into {
            Facts::Body => &mut self.body,
            Facts::Result => &mut self.iterated,
        }
    }

    pub(super) fn put_back(self, s: &mut EffectSummary) {
        s.typed_field_write_sites = self.body.into_set();
        if let Some(it) = s.iterated.as_deref_mut() {
            it.typed_field_write_sites = self.iterated.into_set();
        }
    }
}

/// Function holding the original write of `site` (`None` = the summary owner itself).
fn site_origin(site: &TypedFieldWriteSite) -> Option<&str> {
    site.via_chain.last().map(|h| h.callee.as_str())
}

/// `name == owner.fqn()`, without allocating the fqn.
fn is_fqn_of(name: &str, owner: &FuncKey) -> bool {
    name.strip_prefix(owner.module.as_str())
        .and_then(|rest| rest.strip_prefix('.'))
        == Some(owner.qualname.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::CallHop;
    use heki_ast::Span;
    use std::path::PathBuf;
    use std::sync::Arc;

    fn owner() -> FuncKey {
        FuncKey {
            module: "m".to_owned(),
            qualname: "caller".to_owned(),
        }
    }

    fn hop(callee: &str, start: u32) -> Arc<CallHop> {
        Arc::new(CallHop {
            caller: owner(),
            callee: callee.to_owned(),
            span: Span {
                start,
                end: start + 1,
            },
            path: PathBuf::from("m.py"),
        })
    }

    fn site(
        obj_params: u64,
        via_chain: Vec<Arc<CallHop>>,
        construction: Construction,
        through_protocol: bool,
        fresh: bool,
    ) -> TypedFieldWriteSite {
        TypedFieldWriteSite {
            class_qualname: "m.Model".to_owned(),
            attr: "x".to_owned(),
            kind: WriteKind::DirectAttr,
            place: Place::new("m.py", Span { start: 10, end: 20 }),
            via_chain,
            obj_params,
            fresh,
            key: None,
            construction,
            contexts: 0,
            through_protocol,
            key_from: EntryKey::Written,
            passed: false,
        }
    }

    #[test]
    fn keeps_up_to_limit_separate_and_joins_order_independently() {
        let origin = hop("m._leaf", 50);
        let all: Vec<TypedFieldWriteSite> = (0..(WRITTEN_OBJECTS_KEPT_APART + 4))
            .map(|i| {
                let chain = if i % 2 == 0 {
                    vec![hop(&format!("m._mid{i}"), i as u32), origin.clone()]
                } else {
                    vec![origin.clone()]
                };
                site(
                    1u64 << i,
                    chain,
                    if i == 0 {
                        Construction::Yes
                    } else {
                        Construction::No
                    },
                    i == 3,
                    false,
                )
            })
            .collect();

        // Below limit: stays separate.
        let mut small = WriteSites::default();
        for s in &all[..WRITTEN_OBJECTS_KEPT_APART] {
            small.insert(&owner(), s.clone());
        }
        assert_eq!(small.into_set().len(), WRITTEN_OBJECTS_KEPT_APART);

        // Past limit: collapses to 1 joined site regardless of insertion order.
        let mut forward = WriteSites::default();
        for s in &all {
            forward.insert(&owner(), s.clone());
        }
        let mut reverse = WriteSites::default();
        for s in all.iter().rev() {
            reverse.insert(&owner(), s.clone());
        }
        let forward_set = forward.into_set();
        let reverse_set = reverse.into_set();
        assert_eq!(forward_set, reverse_set);
        assert_eq!(forward_set.len(), 1);
        let joined = forward_set.iter().next().unwrap();
        assert_eq!(joined.obj_params, (1u64 << all.len()) - 1);
        assert_eq!(joined.via_chain, vec![origin]);
        assert_eq!(joined.construction, Construction::No);
        assert!(joined.through_protocol);
    }

    #[test]
    fn drops_cycle_returning_to_owner_and_separates_freshness() {
        let mut sites = WriteSites::default();
        sites.insert(
            &owner(),
            site(1, vec![hop("m.caller", 1)], Construction::No, false, false),
        );
        assert!(sites.into_set().is_empty());

        let mut both = WriteSites::default();
        let origin = hop("m._leaf", 50);
        both.insert(
            &owner(),
            site(1, vec![origin.clone()], Construction::Yes, false, false),
        );
        both.insert(
            &owner(),
            site(1, vec![origin], Construction::Yes, false, true),
        );
        assert_eq!(both.into_set().len(), 2);
    }
}
