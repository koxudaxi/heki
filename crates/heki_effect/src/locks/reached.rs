//! What a function reaches through its calls under the names of locks, held once for the
//! functions that reach the same.

use super::ObjRef;
use crate::{SharedChain, SharedHop, hops};
use heki_ir::small::SmallMap;
use serde::de::{self, Deserialize, DeserializeOwned, Deserializer};
use serde::{Serialize, Serializer};
use std::borrow::Cow;
use std::sync::Arc;

/// Facts by name ([`crate::LockFacts`]). A function reaches what its callees reach, so it holds
/// the facts that differ from those of one of them, and that one's for the rest. It reads,
/// compares, and is written outside a cache entry as the map of all the facts. Each fact is with
/// its chain, the calls to what it is of: a `C`, which takes no space where no fact has one.
#[derive(Debug, Clone)]
pub struct Reached<V, C = SharedChain>(Option<Arc<Layer<V, C>>>);

type Facts<V, C> = SmallMap<ObjRef, (V, C)>;

/// A part of a layer: compared, and written to and read from a cache entry.
pub trait Part: Clone + Eq + Serialize + DeserializeOwned + Send + Sync + 'static {}
impl<T: Clone + Eq + Serialize + DeserializeOwned + Send + Sync + 'static> Part for T {}

/// What holds a chain.
pub trait Chain: Part + AsRef<[SharedHop]> + TryFrom<SharedChain> {
    fn holding(chain: SharedChain) -> Self {
        (Self::try_from(chain).ok()).expect("facts without chains are behind no hops")
    }
}
impl Chain for SharedChain {}
impl Chain for [SharedHop; 0] {}

#[derive(Debug, Clone)]
struct Layer<V, C> {
    /// These hide the facts below under the same names.
    own: Facts<V, C>,
    /// The hops of the call to the callee whose facts are below, in front of their chains.
    lead: SharedChain,
    /// More than twice as many facts of their own, so a lookup takes few steps.
    below: Reached<V, C>,
}

/// A fact where it is held: its chain is behind the hops of the layers above.
#[derive(Debug)]
pub(crate) struct Held<'f, V, C = SharedChain> {
    pub(crate) name: &'f ObjRef,
    pub(crate) fact: &'f V,
    chain: &'f C,
    top: &'f Reached<V, C>,
    /// The layers above, and the hops they put in front.
    above: usize,
    led: usize,
}

impl<'f, V, C: Chain> Held<'f, V, C> {
    /// How many hops the whole chain has.
    pub(crate) fn hop_count(&self) -> usize {
        self.led + self.chain.as_ref().len()
    }

    fn hops(&self) -> impl Iterator<Item = &'f SharedHop> {
        let above = self.top.layers().take(self.above);
        (above.flat_map(|layer| &layer.lead)).chain(self.chain.as_ref())
    }

    /// The whole chain.
    pub(crate) fn chain(&self) -> Cow<'f, [SharedHop]> {
        if self.led == 0 {
            return Cow::Borrowed(self.chain.as_ref());
        }
        let mut chain = Vec::with_capacity(self.hop_count());
        chain.extend(self.hops().cloned());
        Cow::Owned(chain)
    }
}

impl<V: PartialEq, C: Chain> PartialEq for Held<'_, V, C> {
    fn eq(&self, other: &Self) -> bool {
        (self.name, self.fact, self.hop_count()) == (other.name, other.fact, other.hop_count())
            && self.hops().eq(other.hops())
    }
}

impl<V, C> Reached<V, C> {
    /// The facts `own`, all held here.
    pub(crate) fn of(own: Facts<V, C>) -> Self {
        let (lead, below) = Default::default();
        Self(Some(Arc::new(Layer { own, lead, below })))
    }

    fn layers(&self) -> impl Iterator<Item = &Arc<Layer<V, C>>> {
        std::iter::successors(self.0.as_ref(), |layer| layer.below.0.as_ref())
    }

    /// Where the facts are held. Held in the same place, they are the same.
    fn at(&self) -> Option<*const Layer<V, C>> {
        self.0.as_ref().map(Arc::as_ptr)
    }

    pub fn is_empty(&self) -> bool {
        self.layers().all(|layer| layer.own.is_empty())
    }

    /// The facts of the layers, hidden ones too.
    pub(crate) fn len(&self) -> usize {
        self.layers().map(|layer| layer.own.len()).sum()
    }

    /// Every name, in no order, once per layer that holds it.
    pub(crate) fn names(&self) -> impl Iterator<Item = &ObjRef> {
        self.layers().flat_map(|layer| layer.own.keys())
    }

    pub fn contains(&self, name: &ObjRef) -> bool {
        self.layers().any(|layer| layer.own.contains_key(name))
    }

    /// The facts in the order of their names.
    pub(crate) fn facts(&self) -> Vec<Held<'_, V, C>> {
        let (mut facts, mut led) = (Vec::with_capacity(self.len()), 0);
        for (above, layer) in self.layers().enumerate() {
            facts.extend(layer.own.iter().map(|(name, (fact, chain))| Held {
                name,
                fact,
                chain,
                top: self,
                above,
                led,
            }));
            led += layer.lead.len();
        }
        // Stable, and quick on sorted runs: of the facts under one name, the uppermost stays.
        if !facts.is_sorted_by_key(|held| held.name) {
            facts.sort_by_key(|held| held.name);
        }
        facts.dedup_by_key(|held| held.name);
        facts
    }
}

impl<V: Clone, C: Chain> Reached<V, C> {
    /// The facts in the order of their names, with their whole chains.
    pub(crate) fn iter(&self) -> impl Iterator<Item = (&ObjRef, (V, C))> {
        let whole = |held: &Held<'_, V, C>| C::holding(held.chain().into_owned());
        (self.facts().into_iter()).map(move |h| (h.name, (h.fact.clone(), whole(&h))))
    }

    /// The facts, all held here, to change.
    pub(crate) fn own_mut(&mut self) -> &mut Facts<V, C> {
        if self.layers().count() != 1 {
            *self = Self::of(self.iter().map(|(n, fact)| (n.clone(), fact)).collect());
        }
        let layer = self.0.as_mut().expect("one layer");
        &mut Arc::make_mut(layer).own
    }

    /// The facts `own`, and for other names those `below` holds behind `lead`.
    pub(crate) fn on(mut own: Facts<V, C>, mut lead: SharedChain, mut below: Self) -> Self {
        while let Some(layer) = &below.0
            && layer.own.len() <= 2 * own.len()
        {
            for (name, (fact, rest)) in &layer.own {
                let whole = || C::holding([&*lead, rest.as_ref()].concat());
                (own.entry(name.clone())).or_insert_with(|| (fact.clone(), whole()));
            }
            lead.extend_from_slice(&layer.lead);
            below = layer.below.clone();
        }
        if below.0.is_none() {
            lead = SharedChain::new(); // No fact is behind it.
        }
        if own.is_empty() && lead.is_empty() {
            return below;
        }
        Self(Some(Arc::new(Layer { own, lead, below })))
    }
}

impl Reached<(), [SharedHop; 0]> {
    /// Add the names of `other`.
    pub(crate) fn join(&mut self, other: &Self) {
        let (more, few) = match self.len() < other.len() {
            true => (other.clone(), &*self),
            false => (self.clone(), other),
        };
        let rest = few.names().filter(|name| !more.contains(name));
        let rest = rest.map(|name| (name.clone(), ((), []))).collect();
        *self = Self::on(rest, SharedChain::new(), more);
    }
}

impl<V, C> Default for Reached<V, C> {
    fn default() -> Self {
        Self(None)
    }
}

impl<V: PartialEq, C: Chain> PartialEq for Reached<V, C> {
    fn eq(&self, other: &Self) -> bool {
        // Facts found anew mostly differ by a layer a callee brought: one name of each tells.
        let some_held = |a: &Self, b: &Self| {
            (a.layers().filter_map(|layer| layer.own.keys().next())).all(|name| b.contains(name))
        };
        self.at() == other.at()
            || some_held(self, other) && some_held(other, self) && self.facts() == other.facts()
    }
}

impl<V: Eq, C: Chain> Eq for Reached<V, C> {}

/// Inside [`crate::numbered_hops`] the list of the layers from the uppermost down, and the number
/// of the first written before; elsewhere the map of the facts.
impl<V: Part, C: Chain> Serialize for Reached<V, C> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        if !hops::numbered() {
            return serializer.collect_map(self.iter());
        }
        let new = |layer: &&Arc<_>| hops::number_of(layer).is_none();
        let whole: Vec<_> = self.layers().take_while(new).collect();
        let met = self.layers().nth(whole.len()).and_then(hops::number_of);
        let parts: Vec<_> = (whole.iter().map(|l| (&l.own, &l.lead))).collect();
        let written = (parts, met).serialize(serializer)?;
        // From the lowest up, as they are read.
        (whole.into_iter().rev()).for_each(|layer| hops::wrote(layer.clone()));
        Ok(written)
    }
}

impl<'de, V: Part, C: Chain> Deserialize<'de> for Reached<V, C> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        if !hops::numbered() {
            return SmallMap::deserialize(deserializer).map(Self::of);
        }
        let (whole, met): (Vec<(_, _)>, Option<usize>) = Deserialize::deserialize(deserializer)?;
        let known =
            |n| hops::read_as(n).ok_or_else(|| de::Error::custom("no layer has the number"));
        let mut facts = Self(met.map(known).transpose()?);
        for (own, lead) in whole.into_iter().rev() {
            let below = facts;
            let layer = Arc::new(Layer { own, lead, below });
            facts = Self(Some(hops::read(layer, |a, b| {
                a.below.at() == b.below.at() && a.lead == b.lead && a.own == b.own
            })));
        }
        Ok(facts)
    }
}

#[cfg(test)]
mod tests;
