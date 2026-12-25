//! Ordered sets and maps for facts that mostly hold a few entries.
//!
//! The summaries and the declarations of a project hold hundreds of thousands of sets and maps.
//! Most of them are empty or hold one to three entries, and a node of a [`BTreeMap`] has room for
//! eleven whatever it holds. [`SmallMap`] and [`SmallSet`] keep up to [`FEW`] entries as a sorted
//! slice of their exact size, and more of them as a [`BTreeMap`], where an insertion moves few
//! others. A field of either type takes two words, and an empty one no allocation.
//!
//! They have the methods of the collections of the standard library that the facts use, with the
//! same results: the entries in key order, and the same equality, order, hash, debug text, and
//! serialized form, whichever form the entries are in.

use serde::de::{Deserialize, Deserializer, MapAccess, SeqAccess, Visitor};
use serde::ser::{Serialize, Serializer};
use std::borrow::Borrow;
use std::cmp::Ordering;
use std::collections::{BTreeMap, btree_map};
use std::fmt;
use std::hash::{Hash, Hasher};
use std::marker::PhantomData;
use std::mem;
use std::ops::{Bound, Index, RangeBounds};
use std::{slice, vec};

/// The most entries kept as a slice.
const FEW: usize = 16;

/// An ordered map ([the module](self)).
pub struct SmallMap<K, V>(Form<K, V>);

/// The entries in key order.
#[derive(Clone)]
enum Form<K, V> {
    Slice(Box<[(K, V)]>),
    /// More than [`FEW`] entries, or what removals left of them. The box keeps every field at two
    /// words, and few maps are in this form.
    #[expect(clippy::box_collection)]
    Tree(Box<BTreeMap<K, V>>),
}

/// Where `key` is in `entries`, or where it belongs.
fn position<K: Borrow<Q>, V, Q: Ord + ?Sized>(entries: &[(K, V)], key: &Q) -> Result<usize, usize> {
    entries.binary_search_by(|(k, _)| k.borrow().cmp(key))
}

/// Put `entry` into `entries` at `at`, where its key belongs.
fn insert_at<K, V>(entries: &mut Box<[(K, V)]>, at: usize, entry: (K, V)) {
    let mut more = mem::take(entries).into_vec();
    more.reserve_exact(1);
    more.insert(at, entry);
    *entries = more.into_boxed_slice();
}

impl<K, V> SmallMap<K, V> {
    pub fn new() -> Self {
        Self(Form::Slice(Box::default()))
    }

    pub fn clear(&mut self) {
        *self = Self::new();
    }

    pub fn len(&self) -> usize {
        match &self.0 {
            Form::Slice(entries) => entries.len(),
            Form::Tree(tree) => tree.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn iter(&self) -> Iter<'_, K, V> {
        match &self.0 {
            Form::Slice(entries) => Either::Slice(Pairs(entries.iter())),
            Form::Tree(tree) => Either::Tree(tree.iter()),
        }
    }

    pub fn iter_mut(&mut self) -> IterMut<'_, K, V> {
        match &mut self.0 {
            Form::Slice(entries) => Either::Slice(PairsMut(entries.iter_mut())),
            Form::Tree(tree) => Either::Tree(tree.iter_mut()),
        }
    }

    pub fn keys(&self) -> Keys<'_, K, V> {
        Firsts(self.iter())
    }

    pub fn values(&self) -> impl DoubleEndedIterator<Item = &V> + ExactSizeIterator + Clone {
        self.iter().map(|(_, value)| value)
    }

    pub fn values_mut(&mut self) -> impl Iterator<Item = &mut V> {
        self.iter_mut().map(|(_, value)| value)
    }

    pub fn into_keys(self) -> Firsts<IntoIter<K, V>> {
        Firsts(self.into_iter())
    }

    pub fn into_values(self) -> impl Iterator<Item = V> {
        self.into_iter().map(|(_, value)| value)
    }
}

impl<K: Ord, V> SmallMap<K, V> {
    /// The map of `entries`, in any order: of those with one key, the last, as when they are
    /// collected into a [`BTreeMap`].
    fn of(mut entries: Vec<(K, V)>) -> Self {
        entries.sort_by(|(a, _), (b, _)| a.cmp(b));
        entries.dedup_by(|later, kept| {
            let same = later.0 == kept.0;
            if same {
                mem::swap(later, kept);
            }
            same
        });
        Self(if entries.len() <= FEW {
            Form::Slice(entries.into_boxed_slice())
        } else {
            Form::Tree(Box::new(entries.into_iter().collect()))
        })
    }

    #[inline]
    pub fn get<Q: Ord + ?Sized>(&self, key: &Q) -> Option<&V>
    where
        K: Borrow<Q>,
    {
        match &self.0 {
            // Most maps are empty, and a lookup asks many of them for one name.
            Form::Slice(entries) if entries.is_empty() => None,
            Form::Slice(entries) => Some(&entries[position(entries, key).ok()?].1),
            Form::Tree(tree) => tree.get(key),
        }
    }

    pub fn get_mut<Q: Ord + ?Sized>(&mut self, key: &Q) -> Option<&mut V>
    where
        K: Borrow<Q>,
    {
        match &mut self.0 {
            Form::Slice(entries) => {
                let at = position(entries, key).ok()?;
                Some(&mut entries[at].1)
            }
            Form::Tree(tree) => tree.get_mut(key),
        }
    }

    pub fn get_key_value<Q: Ord + ?Sized>(&self, key: &Q) -> Option<(&K, &V)>
    where
        K: Borrow<Q>,
    {
        match &self.0 {
            Form::Slice(entries) => {
                let (key, value) = &entries[position(entries, key).ok()?];
                Some((key, value))
            }
            Form::Tree(tree) => tree.get_key_value(key),
        }
    }

    #[inline]
    pub fn contains_key<Q: Ord + ?Sized>(&self, key: &Q) -> bool
    where
        K: Borrow<Q>,
    {
        self.get(key).is_some()
    }

    pub fn entry(&mut self, key: K) -> Entry<'_, K, V> {
        Entry { map: self, key }
    }

    /// The value `key` had.
    pub fn insert(&mut self, key: K, value: V) -> Option<V> {
        self.make_room(&key);
        match &mut self.0 {
            Form::Slice(entries) => match position(entries, &key) {
                Ok(at) => Some(mem::replace(&mut entries[at].1, value)),
                Err(at) => {
                    insert_at(entries, at, (key, value));
                    None
                }
            },
            Form::Tree(tree) => tree.insert(key, value),
        }
    }

    /// Make a full slice a tree when `key` is new to it.
    fn make_room(&mut self, key: &K) {
        if let Form::Slice(entries) = &mut self.0
            && entries.len() == FEW
            && position(entries, key).is_err()
        {
            let entries = mem::take(entries).into_vec();
            self.0 = Form::Tree(Box::new(entries.into_iter().collect()));
        }
    }

    pub fn remove<Q: Ord + ?Sized>(&mut self, key: &Q) -> Option<V>
    where
        K: Borrow<Q>,
    {
        match &mut self.0 {
            Form::Slice(entries) => {
                let at = position(entries, key).ok()?;
                let mut rest = mem::take(entries).into_vec();
                let (_, value) = rest.remove(at);
                *entries = rest.into_boxed_slice();
                Some(value)
            }
            Form::Tree(tree) => tree.remove(key),
        }
    }

    pub fn retain(&mut self, mut keep: impl FnMut(&K, &mut V) -> bool) {
        match &mut self.0 {
            Form::Slice(entries) => {
                let mut kept = mem::take(entries).into_vec();
                kept.retain_mut(|(key, value)| keep(key, value));
                *entries = kept.into_boxed_slice();
            }
            Form::Tree(tree) => tree.retain(keep),
        }
    }

    /// The entries whose keys are in `range`, which does not end before it starts.
    pub fn range<Q: Ord + ?Sized, R: RangeBounds<Q>>(&self, range: R) -> Range<'_, K, V>
    where
        K: Borrow<Q>,
    {
        match &self.0 {
            Form::Slice(entries) => {
                let before = |key: &Q| entries.partition_point(|(k, _)| k.borrow() < key);
                let through = |key: &Q| entries.partition_point(|(k, _)| k.borrow() <= key);
                let start = match range.start_bound() {
                    Bound::Unbounded => 0,
                    Bound::Included(key) => before(key),
                    Bound::Excluded(key) => through(key),
                };
                let end = match range.end_bound() {
                    Bound::Unbounded => entries.len(),
                    Bound::Included(key) => through(key),
                    Bound::Excluded(key) => before(key),
                };
                Either::Slice(Pairs(entries[start..end].iter()))
            }
            Form::Tree(tree) => Either::Tree(tree.range(range)),
        }
    }
}

/// The place of a key in a map ([`SmallMap::entry`]).
pub struct Entry<'a, K, V> {
    map: &'a mut SmallMap<K, V>,
    key: K,
}

impl<'a, K: Ord, V> Entry<'a, K, V> {
    pub fn and_modify(self, change: impl FnOnce(&mut V)) -> Self {
        if let Some(value) = self.map.get_mut(&self.key) {
            change(value);
        }
        self
    }

    pub fn or_insert(self, value: V) -> &'a mut V {
        self.or_insert_with(|| value)
    }

    pub fn or_default(self) -> &'a mut V
    where
        V: Default,
    {
        self.or_insert_with(V::default)
    }

    pub fn or_insert_with(self, value: impl FnOnce() -> V) -> &'a mut V {
        let Self { map, key } = self;
        map.make_room(&key);
        match &mut map.0 {
            Form::Slice(entries) => {
                let at = match position(entries, &key) {
                    Ok(at) => at,
                    Err(at) => {
                        insert_at(entries, at, (key, value()));
                        at
                    }
                };
                &mut entries[at].1
            }
            Form::Tree(tree) => tree.entry(key).or_insert_with(value),
        }
    }
}

impl<K, V> Default for SmallMap<K, V> {
    fn default() -> Self {
        Self::new()
    }
}

impl<K: Clone, V: Clone> Clone for SmallMap<K, V> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<K: PartialEq, V: PartialEq> PartialEq for SmallMap<K, V> {
    fn eq(&self, other: &Self) -> bool {
        self.len() == other.len() && self.iter().eq(other)
    }
}

impl<K: Eq, V: Eq> Eq for SmallMap<K, V> {}

impl<K: PartialOrd, V: PartialOrd> PartialOrd for SmallMap<K, V> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        self.iter().partial_cmp(other)
    }
}

impl<K: Ord, V: Ord> Ord for SmallMap<K, V> {
    fn cmp(&self, other: &Self) -> Ordering {
        self.iter().cmp(other)
    }
}

impl<K: Hash, V: Hash> Hash for SmallMap<K, V> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        state.write_usize(self.len());
        self.iter().for_each(|entry| entry.hash(state));
    }
}

impl<K: fmt::Debug, V: fmt::Debug> fmt::Debug for SmallMap<K, V> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_map().entries(self).finish()
    }
}

impl<K: Borrow<Q> + Ord, V, Q: Ord + ?Sized> Index<&Q> for SmallMap<K, V> {
    type Output = V;

    fn index(&self, key: &Q) -> &V {
        self.get(key).expect("no entry found for key")
    }
}

impl<K: Ord, V> FromIterator<(K, V)> for SmallMap<K, V> {
    fn from_iter<I: IntoIterator<Item = (K, V)>>(entries: I) -> Self {
        Self::of(entries.into_iter().collect())
    }
}

impl<K: Ord, V, const N: usize> From<[(K, V); N]> for SmallMap<K, V> {
    fn from(entries: [(K, V); N]) -> Self {
        entries.into_iter().collect()
    }
}

impl<K: Ord, V> Extend<(K, V)> for SmallMap<K, V> {
    fn extend<I: IntoIterator<Item = (K, V)>>(&mut self, entries: I) {
        for (key, value) in entries {
            self.insert(key, value);
        }
    }
}

impl<K, V> IntoIterator for SmallMap<K, V> {
    type Item = (K, V);
    type IntoIter = IntoIter<K, V>;

    fn into_iter(self) -> IntoIter<K, V> {
        match self.0 {
            Form::Slice(entries) => Either::Slice(entries.into_vec().into_iter()),
            Form::Tree(tree) => Either::Tree(tree.into_iter()),
        }
    }
}

impl<'a, K, V> IntoIterator for &'a SmallMap<K, V> {
    type Item = (&'a K, &'a V);
    type IntoIter = Iter<'a, K, V>;

    fn into_iter(self) -> Iter<'a, K, V> {
        self.iter()
    }
}

impl<'a, K, V> IntoIterator for &'a mut SmallMap<K, V> {
    type Item = (&'a K, &'a mut V);
    type IntoIter = IterMut<'a, K, V>;

    fn into_iter(self) -> IterMut<'a, K, V> {
        self.iter_mut()
    }
}

impl<K: Serialize, V: Serialize> Serialize for SmallMap<K, V> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_map(self)
    }
}

impl<'de, K: Deserialize<'de> + Ord, V: Deserialize<'de>> Deserialize<'de> for SmallMap<K, V> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Entries<K, V>(PhantomData<(K, V)>);
        impl<'de, K: Deserialize<'de> + Ord, V: Deserialize<'de>> Visitor<'de> for Entries<K, V> {
            type Value = SmallMap<K, V>;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a map")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut entries = Vec::new();
                while let Some(entry) = map.next_entry()? {
                    entries.push(entry);
                }
                Ok(SmallMap::of(entries))
            }
        }
        deserializer.deserialize_map(Entries(PhantomData))
    }
}

/// An ordered set ([the module](self)).
pub struct SmallSet<T>(SmallMap<T, ()>);

impl<T> SmallSet<T> {
    pub fn new() -> Self {
        Self(SmallMap::new())
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn iter(&self) -> Keys<'_, T, ()> {
        self.0.keys()
    }

    pub fn first(&self) -> Option<&T> {
        self.iter().next()
    }

    pub fn last(&self) -> Option<&T> {
        self.iter().next_back()
    }
}

impl<T: Ord> SmallSet<T> {
    #[inline]
    pub fn contains<Q: Ord + ?Sized>(&self, value: &Q) -> bool
    where
        T: Borrow<Q>,
    {
        self.0.contains_key(value)
    }

    /// `true` when `value` was not in the set.
    pub fn insert(&mut self, value: T) -> bool {
        self.0.insert(value, ()).is_none()
    }

    /// `true` when `value` was in the set.
    pub fn remove<Q: Ord + ?Sized>(&mut self, value: &Q) -> bool
    where
        T: Borrow<Q>,
    {
        self.0.remove(value).is_some()
    }

    pub fn retain(&mut self, mut keep: impl FnMut(&T) -> bool) {
        self.0.retain(|value, ()| keep(value));
    }

    /// The values in `range`, which does not end before it starts.
    pub fn range<Q: Ord + ?Sized, R: RangeBounds<Q>>(&self, range: R) -> Firsts<Range<'_, T, ()>>
    where
        T: Borrow<Q>,
    {
        Firsts(self.0.range(range))
    }

    /// The values `other` does not have.
    pub fn difference<'a>(&'a self, other: &'a Self) -> impl Iterator<Item = &'a T> {
        self.iter().filter(|value| !other.contains(*value))
    }

    /// The values both sets have. The values of the smaller set are looked up in the other, only
    /// those between its first and its last, so sets whose ranges do not meet are not walked.
    pub fn intersection<'a>(&'a self, other: &'a Self) -> impl Iterator<Item = &'a T> {
        let (few, many) = match self.len() <= other.len() {
            true => (self, other),
            false => (other, self),
        };
        let ends = many.first().zip(many.last()).into_iter();
        ends.flat_map(|(first, last)| few.range::<T, _>(first..=last))
            .filter(|value| many.contains(*value))
    }

    pub fn is_disjoint(&self, other: &Self) -> bool {
        self.intersection(other).next().is_none()
    }

    pub fn is_subset(&self, other: &Self) -> bool {
        self.len() <= other.len() && self.difference(other).next().is_none()
    }
}

impl<T> Default for SmallSet<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T: Clone> Clone for SmallSet<T> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<T: PartialEq> PartialEq for SmallSet<T> {
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}

impl<T: Eq> Eq for SmallSet<T> {}

impl<T: PartialOrd> PartialOrd for SmallSet<T> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        self.0.partial_cmp(&other.0)
    }
}

impl<T: Ord> Ord for SmallSet<T> {
    fn cmp(&self, other: &Self) -> Ordering {
        self.0.cmp(&other.0)
    }
}

impl<T: Hash> Hash for SmallSet<T> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.0.hash(state);
    }
}

impl<T: fmt::Debug> fmt::Debug for SmallSet<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_set().entries(self).finish()
    }
}

impl<T: Ord> FromIterator<T> for SmallSet<T> {
    fn from_iter<I: IntoIterator<Item = T>>(values: I) -> Self {
        Self(values.into_iter().map(|value| (value, ())).collect())
    }
}

impl<T: Ord, const N: usize> From<[T; N]> for SmallSet<T> {
    fn from(values: [T; N]) -> Self {
        values.into_iter().collect()
    }
}

impl<T: Ord> Extend<T> for SmallSet<T> {
    fn extend<I: IntoIterator<Item = T>>(&mut self, values: I) {
        self.0.extend(values.into_iter().map(|value| (value, ())));
    }
}

impl<T> IntoIterator for SmallSet<T> {
    type Item = T;
    type IntoIter = Firsts<IntoIter<T, ()>>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.into_keys()
    }
}

impl<'a, T> IntoIterator for &'a SmallSet<T> {
    type Item = &'a T;
    type IntoIter = Keys<'a, T, ()>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl<T: Serialize> Serialize for SmallSet<T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_seq(self)
    }
}

impl<'de, T: Deserialize<'de> + Ord> Deserialize<'de> for SmallSet<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Values<T>(PhantomData<T>);
        impl<'de, T: Deserialize<'de> + Ord> Visitor<'de> for Values<T> {
            type Value = SmallSet<T>;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a sequence")
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                let mut values = Vec::new();
                while let Some(value) = seq.next_element()? {
                    values.push((value, ()));
                }
                Ok(SmallSet(SmallMap::of(values)))
            }
        }
        deserializer.deserialize_seq(Values(PhantomData))
    }
}

pub type Iter<'a, K, V> = Either<Pairs<'a, K, V>, btree_map::Iter<'a, K, V>>;
pub type IterMut<'a, K, V> = Either<PairsMut<'a, K, V>, btree_map::IterMut<'a, K, V>>;
pub type IntoIter<K, V> = Either<vec::IntoIter<(K, V)>, btree_map::IntoIter<K, V>>;
pub type Range<'a, K, V> = Either<Pairs<'a, K, V>, btree_map::Range<'a, K, V>>;
/// The keys of a map, or the values of a set.
pub type Keys<'a, K, V> = Firsts<Iter<'a, K, V>>;

/// The entries of either form.
#[derive(Clone)]
pub enum Either<S, T> {
    Slice(S),
    Tree(T),
}

impl<S: Iterator, T: Iterator<Item = S::Item>> Iterator for Either<S, T> {
    type Item = S::Item;

    fn next(&mut self) -> Option<S::Item> {
        match self {
            Self::Slice(entries) => entries.next(),
            Self::Tree(entries) => entries.next(),
        }
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        match self {
            Self::Slice(entries) => entries.size_hint(),
            Self::Tree(entries) => entries.size_hint(),
        }
    }
}

impl<S, T> DoubleEndedIterator for Either<S, T>
where
    S: DoubleEndedIterator,
    T: DoubleEndedIterator<Item = S::Item>,
{
    fn next_back(&mut self) -> Option<S::Item> {
        match self {
            Self::Slice(entries) => entries.next_back(),
            Self::Tree(entries) => entries.next_back(),
        }
    }
}

impl<S: ExactSizeIterator, T: ExactSizeIterator<Item = S::Item>> ExactSizeIterator
    for Either<S, T>
{
}

/// The entries of a slice as the pairs of references a map hands out.
pub struct Pairs<'a, K, V>(slice::Iter<'a, (K, V)>);

impl<K, V> Clone for Pairs<'_, K, V> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<'a, K, V> Iterator for Pairs<'a, K, V> {
    type Item = (&'a K, &'a V);

    fn next(&mut self) -> Option<Self::Item> {
        self.0.next().map(|(key, value)| (key, value))
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.0.size_hint()
    }
}

impl<K, V> DoubleEndedIterator for Pairs<'_, K, V> {
    fn next_back(&mut self) -> Option<Self::Item> {
        self.0.next_back().map(|(key, value)| (key, value))
    }
}

impl<K, V> ExactSizeIterator for Pairs<'_, K, V> {}

/// The entries of a slice as [`SmallMap::iter_mut`] hands them out.
pub struct PairsMut<'a, K, V>(slice::IterMut<'a, (K, V)>);

impl<'a, K, V> Iterator for PairsMut<'a, K, V> {
    type Item = (&'a K, &'a mut V);

    fn next(&mut self) -> Option<Self::Item> {
        self.0.next().map(|(key, value)| (&*key, value))
    }
}

/// The keys of entries.
#[derive(Clone)]
pub struct Firsts<I>(I);

impl<K, V, I: Iterator<Item = (K, V)>> Iterator for Firsts<I> {
    type Item = K;

    fn next(&mut self) -> Option<K> {
        self.0.next().map(|(key, _)| key)
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.0.size_hint()
    }
}

impl<K, V, I: DoubleEndedIterator<Item = (K, V)>> DoubleEndedIterator for Firsts<I> {
    fn next_back(&mut self) -> Option<K> {
        self.0.next_back().map(|(key, _)| key)
    }
}

impl<K, V, I: ExactSizeIterator<Item = (K, V)>> ExactSizeIterator for Firsts<I> {}

#[cfg(test)]
#[path = "small/tests.rs"]
mod tests;
