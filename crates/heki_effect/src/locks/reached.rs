//! What a function reaches through its calls under the names of locks, held once for the
//! functions that reach the same.

use super::{LockAcquire, ObjRef};
use crate::{SharedChain, SharedHop, hops};
use heki_ir::small::SmallMap;
use serde::de::{Deserialize, DeserializeOwned, Deserializer};
use serde::{Serialize, Serializer};
use std::sync::Arc;

/// Facts by name ([`crate::LockFacts`]). A function reaches what its callees reach, so it holds
/// the facts that differ from those of one of them, and that one's for the rest. It reads,
/// compares, and is written outside a cache entry as the map of all the facts.
#[derive(Debug, Clone)]
pub struct Reached<V>(Option<Arc<Layer<V>>>);

#[derive(Debug, Clone, Serialize, serde::Deserialize)]
#[serde(bound = "V: Behind")]
struct Layer<V> {
    /// These hide the facts below under the same names.
    own: SmallMap<ObjRef, V>,
    /// A callee's facts, their chains behind the hops of the call. They hold more facts of
    /// their own than this layer, so a lookup takes few steps.
    below: Option<(SharedChain, Reached<V>)>,
}

/// A fact as the caller of its function holds it.
pub trait Behind: Clone + Eq + Send + Sync + Serialize + DeserializeOwned + 'static {
    /// The fact with `lead` in front of its chain.
    fn behind(&self, lead: &[SharedHop]) -> Self;
}

impl Behind for () {
    fn behind(&self, _: &[SharedHop]) {}
}

impl Behind for LockAcquire {
    fn behind(&self, lead: &[SharedHop]) -> Self {
        Self {
            chain: [lead, &self.chain].concat(),
            ..self.clone()
        }
    }
}

impl<V: Behind> Reached<V> {
    fn layers(&self) -> impl Iterator<Item = &Layer<V>> {
        std::iter::successors(self.0.as_deref(), |layer| {
            layer.below.as_ref()?.1.0.as_deref()
        })
    }

    pub fn is_empty(&self) -> bool {
        self.layers().all(|layer| layer.own.is_empty())
    }

    pub fn contains(&self, name: &ObjRef) -> bool {
        (self.layers()).any(|layer| layer.own.contains_key(name))
    }

    /// The facts in the order of their names, each with how many of the hops, given first, its
    /// chain is behind.
    fn facts(&self) -> (SharedChain, Vec<(&ObjRef, &V, usize)>) {
        let mut lead = SharedChain::new();
        let mut facts = Vec::new();
        for layer in self.layers() {
            let led = lead.len();
            facts.extend((layer.own.iter()).map(|(name, fact)| (name, fact, led)));
            lead.extend(layer.below.iter().flat_map(|(hops, _)| hops).cloned());
        }
        // Stable: of the facts under one name, the uppermost stays.
        facts.sort_by_key(|(name, ..)| *name);
        facts.dedup_by_key(|(name, ..)| *name);
        (lead, facts)
    }

    /// The facts in the order of their names.
    pub fn iter(&self) -> impl Iterator<Item = (&ObjRef, V)> {
        let (lead, facts) = self.facts();
        (facts.into_iter()).map(move |(name, fact, led)| (name, fact.behind(&lead[..led])))
    }

    /// The facts `own`, all held here.
    pub(crate) fn of(own: SmallMap<ObjRef, V>) -> Self {
        Self(Some(Arc::new(Layer { own, below: None })))
    }

    /// The facts, all held here, to change.
    pub(crate) fn own_mut(&mut self) -> &mut SmallMap<ObjRef, V> {
        if self.layers().count() != 1 {
            *self = Self::of(self.iter().map(|(n, fact)| (n.clone(), fact)).collect());
        }
        let layer = self.0.as_mut().expect("one layer");
        &mut Arc::make_mut(layer).own
    }

    /// The facts `own`, and for other names those `below` holds behind `lead`.
    fn on(mut own: SmallMap<ObjRef, V>, mut lead: SharedChain, mut below: Self) -> Self {
        while let Some(layer) = &below.0
            && layer.own.len() <= own.len()
        {
            for (name, fact) in &layer.own {
                (own.entry(name.clone())).or_insert_with(|| fact.behind(&lead));
            }
            let (hops, next) = layer.below.clone().unwrap_or_default();
            lead.extend(hops);
            below = next;
        }
        if own.is_empty() && lead.is_empty() {
            return below;
        }
        let below = (!below.is_empty()).then_some((lead, below));
        Self(Some(Arc::new(Layer { own, below })))
    }
}

impl Reached<()> {
    /// Add the names of `other`.
    pub(crate) fn join(&mut self, other: &Self) {
        let len = |names: &Self| names.layers().map(|layer| layer.own.len()).sum::<usize>();
        let (more, few) = match len(self) < len(other) {
            true => (other.clone(), &*self),
            false => (self.clone(), other),
        };
        let names = few.layers().flat_map(|layer| layer.own.keys());
        let rest = names.filter(|name| !more.contains(name));
        let rest = rest.map(|name| (name.clone(), ())).collect();
        *self = Self::on(rest, SharedChain::new(), more);
    }
}

impl Reached<LockAcquire> {
    /// Hold as one of `callees`, each behind the hops of its call, holds them the facts that
    /// are the same there: those of the callee that leaves the fewest to hold here.
    pub(crate) fn share(&mut self, callees: Vec<(SharedChain, &Self)>) {
        let all = std::mem::take(self.own_mut());
        let mut best = (Vec::new(), SharedChain::new(), &Self(None));
        for (lead, callee) in callees {
            let mut same = Vec::new();
            let (inner, facts) = callee.facts();
            let only_mine = facts.into_iter().all(|(name, theirs, led)| {
                all.get(name).is_some_and(|mine| {
                    if mine.is_behind([&lead, &inner[..led]], theirs) {
                        same.push(name);
                    }
                    true
                })
            });
            if only_mine && same.len() > best.0.len() {
                best = (same, lead, callee);
            }
        }
        let (same, lead, callee) = best;
        let rest = (all.into_iter()).filter(|(name, _)| same.binary_search(&name).is_err());
        *self = Self::on(rest.collect(), lead, callee.clone());
    }
}

impl<V> Default for Reached<V> {
    fn default() -> Self {
        Self(None)
    }
}

impl<V: Behind> PartialEq for Reached<V> {
    fn eq(&self, other: &Self) -> bool {
        let at = |facts: &Self| facts.0.as_ref().map(Arc::as_ptr);
        at(self) == at(other) || self.iter().eq(other.iter())
    }
}

impl<V: Behind> Eq for Reached<V> {}

/// Inside [`crate::numbered_hops`] each layer is written once, elsewhere the map of the facts.
impl<V: Behind> Serialize for Reached<V> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match &self.0 {
            _ if !hops::numbered() => serializer.collect_map(self.iter()),
            Some(layer) => hops::write_once(layer, serializer),
            None => Self::of(SmallMap::new()).serialize(serializer),
        }
    }
}

impl<'de, V: Behind> Deserialize<'de> for Reached<V> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        if hops::numbered() {
            return hops::read_once(deserializer).map(|layer| Self(Some(layer)));
        }
        SmallMap::deserialize(deserializer).map(Self::of)
    }
}

#[cfg(test)]
mod tests;
