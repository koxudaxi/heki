//! The tables of the project-wide indexes, metered.
//!
//! A walk counts its steps on a [`Budget`](super::Budget), but a loop that scans an index once
//! per item takes no step: it shows only in time, which no test compares. So the indexes keep
//! their tables in [`Metered`], whose every read and write counts the entries it hands out or
//! touches into the [`Tally`] of the table. While [`record_steps`](super::record_steps) is on,
//! [`recorded_steps`](super::recorded_steps) gives each tally as a record beside the steps of
//! the walks, and the shapes that compare the steps at two sizes compare the reads of every
//! table too: a loop reading a table once per item grows like the square of the shape.
//!
//! A `Metered` table has the methods of its collection that the indexes use, with the same
//! names, and no way to the collection itself, so that no code reads a table past its tally.

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::borrow::Borrow;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, btree_map, hash_map};
use std::fmt;
use std::hash::{BuildHasher, Hash};
use std::marker::PhantomData;
use std::ops::{Index, RangeBounds};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

/// The entries the tables of one index handed out, counted while
/// [`record_steps`](super::record_steps) is on. Declared with [`tally!`](crate::tally).
pub struct Tally {
    name: &'static str,
    /// This tally's slot in the counts of every thread, `usize::MAX` until its first count.
    slot: AtomicUsize,
}

/// The most tallies a run can count.
const MAX_TALLIES: usize = 256;

/// The counts of one thread, by tally slot. Only that thread adds to them.
type Counts = [AtomicU64; MAX_TALLIES];

/// The tallies counted so far, by slot.
static TALLIES: Mutex<Vec<&'static Tally>> = Mutex::new(Vec::new());
/// The counts of every thread that counted.
static THREAD_COUNTS: Mutex<Vec<Arc<Counts>>> = Mutex::new(Vec::new());

thread_local! {
    /// This thread's counts, made on its first count. Each thread adds to its own, so that the
    /// threads of a parallel pass never write the same memory.
    static COUNTS: Arc<Counts> = {
        let counts = Arc::new(std::array::from_fn(|_| AtomicU64::new(0)));
        (THREAD_COUNTS.lock().unwrap_or_else(PoisonError::into_inner)).push(Arc::clone(&counts));
        counts
    };
}

impl Tally {
    pub const fn new(name: &'static str) -> Self {
        Self {
            name,
            slot: AtomicUsize::new(usize::MAX),
        }
    }

    /// Count `n` entries. Without [`record_steps`](super::record_steps) this is one relaxed
    /// load of a flag no thread writes during a run.
    #[inline]
    pub fn add(&'static self, n: usize) {
        if super::RECORDING.load(Ordering::Relaxed) {
            self.add_recorded(n);
        }
    }

    fn add_recorded(&'static self, n: usize) {
        let slot = self.slot();
        COUNTS.with(|counts| {
            let count = &counts[slot];
            count.store(count.load(Ordering::Relaxed) + n as u64, Ordering::Relaxed);
        });
    }

    fn slot(&'static self) -> usize {
        let slot = self.slot.load(Ordering::Acquire);
        if slot != usize::MAX {
            return slot;
        }
        let mut tallies = TALLIES.lock().unwrap_or_else(PoisonError::into_inner);
        let slot = self.slot.load(Ordering::Acquire);
        if slot != usize::MAX {
            return slot;
        }
        let slot = tallies.len();
        assert!(slot < MAX_TALLIES, "more than {MAX_TALLIES} tallies");
        tallies.push(self);
        self.slot.store(slot, Ordering::Release);
        slot
    }
}

/// Each tally counted since the last call, with the entries of every thread (they are reset),
/// as a record of an unmetered owner named after the tally.
pub(super) fn recorded_tallies() -> Vec<super::StepRecord> {
    let tallies = TALLIES.lock().unwrap_or_else(PoisonError::into_inner);
    let threads = THREAD_COUNTS.lock().unwrap_or_else(PoisonError::into_inner);
    let mut out = Vec::new();
    for (slot, tally) in tallies.iter().enumerate() {
        let taken: u64 = (threads.iter())
            .map(|counts| counts[slot].swap(0, Ordering::Relaxed))
            .sum();
        if taken > 0 {
            out.push(super::StepRecord {
                owner: tally.name,
                function: None,
                start: None,
                limit: None,
                taken: usize::try_from(taken).unwrap_or(usize::MAX),
                spent: false,
            });
        }
    }
    out
}

/// The tally a [`Metered`] table counts into, named by a marker type ([`tally!`](crate::tally)).
pub trait Tallied {
    fn tally() -> &'static Tally;
}

/// Declare marker types for [`Metered`] tables, each with its [`Tally`]:
/// `tally! { pub(crate) Modules = "index ProjectDecls::modules"; }`.
#[macro_export]
macro_rules! tally {
    ($($(#[$attr:meta])* $vis:vis $marker:ident = $name:literal;)+) => {$(
        $(#[$attr])*
        $vis struct $marker;
        impl $crate::walk::Tallied for $marker {
            fn tally() -> &'static $crate::walk::Tally {
                static TALLY: $crate::walk::Tally = $crate::walk::Tally::new($name);
                &TALLY
            }
        }
    )+};
}

/// A table of a project-wide index, whose reads and writes count into the tally `T`: a lookup,
/// an insert, or a removal one entry, an iteration one per entry it yields, a whole-table
/// operation (a comparison, `retain`, serializing) one per entry it holds. `len` and
/// `is_empty` count nothing.
pub struct Metered<C, T> {
    table: C,
    tally: PhantomData<fn() -> T>,
}

/// How many entries a collection holds, for the operations of a [`Metered`] table that touch
/// all of them.
pub trait Entries {
    fn entries(&self) -> usize;
}

impl<K, V, S> Entries for HashMap<K, V, S> {
    fn entries(&self) -> usize {
        self.len()
    }
}

impl<K, S> Entries for HashSet<K, S> {
    fn entries(&self) -> usize {
        self.len()
    }
}

impl<K, V> Entries for BTreeMap<K, V> {
    fn entries(&self) -> usize {
        self.len()
    }
}

impl<K> Entries for BTreeSet<K> {
    fn entries(&self) -> usize {
        self.len()
    }
}

impl<V> Entries for Vec<V> {
    fn entries(&self) -> usize {
        self.len()
    }
}

impl<C: Entries, T: Tallied> Metered<C, T> {
    /// The table holding the entries of `table`, which count as touched.
    pub fn new(table: C) -> Self {
        T::tally().add(table.entries());
        Self {
            table,
            tally: PhantomData,
        }
    }

    pub fn len(&self) -> usize {
        self.table.entries()
    }

    pub fn is_empty(&self) -> bool {
        self.table.entries() == 0
    }

    /// Drop every entry: a table of the default collection.
    pub fn clear(&mut self)
    where
        C: Default,
    {
        self.touch_all();
        self.table = C::default();
    }

    fn touch_all(&self) {
        T::tally().add(self.table.entries());
    }

    fn read(&self) -> &C {
        T::tally().add(1);
        &self.table
    }

    fn write(&mut self) -> &mut C {
        T::tally().add(1);
        &mut self.table
    }
}

impl<C: Default, T> Default for Metered<C, T> {
    fn default() -> Self {
        Self {
            table: C::default(),
            tally: PhantomData,
        }
    }
}

impl<C: Clone + Entries, T: Tallied> Clone for Metered<C, T> {
    fn clone(&self) -> Self {
        self.touch_all();
        Self {
            table: self.table.clone(),
            tally: PhantomData,
        }
    }
}

impl<C: fmt::Debug, T> fmt::Debug for Metered<C, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.table.fmt(f)
    }
}

impl<C: PartialEq + Entries, T: Tallied> PartialEq for Metered<C, T> {
    fn eq(&self, other: &Self) -> bool {
        self.touch_all();
        self.table == other.table
    }
}

impl<C: Eq + Entries, T: Tallied> Eq for Metered<C, T> {}

impl<C: Serialize + Entries, T: Tallied> Serialize for Metered<C, T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.touch_all();
        self.table.serialize(serializer)
    }
}

impl<'de, C: Deserialize<'de> + Entries, T: Tallied> Deserialize<'de> for Metered<C, T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        C::deserialize(deserializer).map(Self::new)
    }
}

impl<C: Entries + FromIterator<A>, A, T: Tallied> FromIterator<A> for Metered<C, T> {
    fn from_iter<I: IntoIterator<Item = A>>(items: I) -> Self {
        Self::new(items.into_iter().collect())
    }
}

impl<C: Entries + Extend<A>, A, T: Tallied> Extend<A> for Metered<C, T> {
    fn extend<I: IntoIterator<Item = A>>(&mut self, items: I) {
        self.table
            .extend(items.into_iter().inspect(|_| T::tally().add(1)));
    }
}

/// An iterator over a [`Metered`] table, counting each entry it yields.
pub struct Counted<I, T> {
    inner: I,
    tally: PhantomData<fn() -> T>,
}

impl<I, T> Counted<I, T> {
    fn new(inner: I) -> Self {
        Self {
            inner,
            tally: PhantomData,
        }
    }
}

impl<I: Clone, T> Clone for Counted<I, T> {
    fn clone(&self) -> Self {
        Self::new(self.inner.clone())
    }
}

impl<I: Iterator, T: Tallied> Iterator for Counted<I, T> {
    type Item = I::Item;

    fn next(&mut self) -> Option<I::Item> {
        let item = self.inner.next()?;
        T::tally().add(1);
        Some(item)
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.inner.size_hint()
    }
}

impl<I: DoubleEndedIterator, T: Tallied> DoubleEndedIterator for Counted<I, T> {
    fn next_back(&mut self) -> Option<I::Item> {
        let item = self.inner.next_back()?;
        T::tally().add(1);
        Some(item)
    }
}

impl<I: ExactSizeIterator, T: Tallied> ExactSizeIterator for Counted<I, T> {}

// ------------------------------------------------------------------------------- hash maps

impl<K: Eq + Hash, V, S: BuildHasher, T: Tallied> Metered<HashMap<K, V, S>, T> {
    pub fn get<Q: Hash + Eq + ?Sized>(&self, key: &Q) -> Option<&V>
    where
        K: Borrow<Q>,
    {
        self.read().get(key)
    }

    pub fn get_key_value<Q: Hash + Eq + ?Sized>(&self, key: &Q) -> Option<(&K, &V)>
    where
        K: Borrow<Q>,
    {
        self.read().get_key_value(key)
    }

    pub fn contains_key<Q: Hash + Eq + ?Sized>(&self, key: &Q) -> bool
    where
        K: Borrow<Q>,
    {
        self.read().contains_key(key)
    }

    pub fn get_mut<Q: Hash + Eq + ?Sized>(&mut self, key: &Q) -> Option<&mut V>
    where
        K: Borrow<Q>,
    {
        self.write().get_mut(key)
    }

    pub fn insert(&mut self, key: K, value: V) -> Option<V> {
        self.write().insert(key, value)
    }

    pub fn remove<Q: Hash + Eq + ?Sized>(&mut self, key: &Q) -> Option<V>
    where
        K: Borrow<Q>,
    {
        self.write().remove(key)
    }

    pub fn entry(&mut self, key: K) -> hash_map::Entry<'_, K, V> {
        self.write().entry(key)
    }

    pub fn iter(&self) -> Counted<hash_map::Iter<'_, K, V>, T> {
        Counted::new(self.table.iter())
    }

    pub fn keys(&self) -> Counted<hash_map::Keys<'_, K, V>, T> {
        Counted::new(self.table.keys())
    }

    pub fn values(&self) -> Counted<hash_map::Values<'_, K, V>, T> {
        Counted::new(self.table.values())
    }

    pub fn values_mut(&mut self) -> Counted<hash_map::ValuesMut<'_, K, V>, T> {
        Counted::new(self.table.values_mut())
    }

    pub fn into_values(self) -> Counted<hash_map::IntoValues<K, V>, T> {
        Counted::new(self.table.into_values())
    }

    pub fn retain(&mut self, keep: impl FnMut(&K, &mut V) -> bool) {
        self.touch_all();
        self.table.retain(keep);
    }
}

impl<K: Eq + Hash, V, S: BuildHasher, T: Tallied> Metered<HashMap<K, Vec<V>, S>, T> {
    /// The list under `key`. Besides the lookup it counts one entry per item of the list, which
    /// it hands out whole: a loop over the list once per item of a shape counts its square.
    pub fn list<Q: Hash + Eq + ?Sized>(&self, key: &Q) -> Option<&[V]>
    where
        K: Borrow<Q>,
    {
        let list = self.read().get(key)?;
        T::tally().add(list.len());
        Some(list)
    }
}

impl<K: Eq + Hash + Borrow<Q>, Q: Hash + Eq + ?Sized, V, S: BuildHasher, T: Tallied> Index<&Q>
    for Metered<HashMap<K, V, S>, T>
{
    type Output = V;

    fn index(&self, key: &Q) -> &V {
        &self.read()[key]
    }
}

impl<'m, K, V, S, T: Tallied> IntoIterator for &'m Metered<HashMap<K, V, S>, T> {
    type Item = (&'m K, &'m V);
    type IntoIter = Counted<hash_map::Iter<'m, K, V>, T>;

    fn into_iter(self) -> Self::IntoIter {
        Counted::new(self.table.iter())
    }
}

impl<K, V, S, T: Tallied> IntoIterator for Metered<HashMap<K, V, S>, T> {
    type Item = (K, V);
    type IntoIter = Counted<hash_map::IntoIter<K, V>, T>;

    fn into_iter(self) -> Self::IntoIter {
        Counted::new(self.table.into_iter())
    }
}

// ------------------------------------------------------------------------------- hash sets

impl<K: Eq + Hash, S: BuildHasher, T: Tallied> Metered<HashSet<K, S>, T> {
    pub fn contains<Q: Hash + Eq + ?Sized>(&self, key: &Q) -> bool
    where
        K: Borrow<Q>,
    {
        self.read().contains(key)
    }

    pub fn insert(&mut self, key: K) -> bool {
        self.write().insert(key)
    }

    pub fn iter(&self) -> Counted<std::collections::hash_set::Iter<'_, K>, T> {
        Counted::new(self.table.iter())
    }
}

impl<'m, K, S, T: Tallied> IntoIterator for &'m Metered<HashSet<K, S>, T> {
    type Item = &'m K;
    type IntoIter = Counted<std::collections::hash_set::Iter<'m, K>, T>;

    fn into_iter(self) -> Self::IntoIter {
        Counted::new(self.table.iter())
    }
}

// ------------------------------------------------------------------------------ tree maps

impl<K: Ord, V, T: Tallied> Metered<BTreeMap<K, V>, T> {
    pub fn get<Q: Ord + ?Sized>(&self, key: &Q) -> Option<&V>
    where
        K: Borrow<Q>,
    {
        self.read().get(key)
    }

    pub fn contains_key<Q: Ord + ?Sized>(&self, key: &Q) -> bool
    where
        K: Borrow<Q>,
    {
        self.read().contains_key(key)
    }

    pub fn insert(&mut self, key: K, value: V) -> Option<V> {
        self.write().insert(key, value)
    }

    pub fn entry(&mut self, key: K) -> btree_map::Entry<'_, K, V> {
        self.write().entry(key)
    }

    pub fn iter(&self) -> Counted<btree_map::Iter<'_, K, V>, T> {
        Counted::new(self.table.iter())
    }

    pub fn keys(&self) -> Counted<btree_map::Keys<'_, K, V>, T> {
        Counted::new(self.table.keys())
    }

    pub fn values(&self) -> Counted<btree_map::Values<'_, K, V>, T> {
        Counted::new(self.table.values())
    }

    pub fn range<Q: Ord + ?Sized, R: RangeBounds<Q>>(
        &self,
        range: R,
    ) -> Counted<btree_map::Range<'_, K, V>, T>
    where
        K: Borrow<Q>,
    {
        T::tally().add(1);
        Counted::new(self.table.range(range))
    }
}

impl<'m, K, V, T: Tallied> IntoIterator for &'m Metered<BTreeMap<K, V>, T> {
    type Item = (&'m K, &'m V);
    type IntoIter = Counted<btree_map::Iter<'m, K, V>, T>;

    fn into_iter(self) -> Self::IntoIter {
        Counted::new(self.table.iter())
    }
}

// ------------------------------------------------------------------------------ tree sets

impl<K: Ord, T: Tallied> Metered<BTreeSet<K>, T> {
    pub fn contains<Q: Ord + ?Sized>(&self, key: &Q) -> bool
    where
        K: Borrow<Q>,
    {
        self.read().contains(key)
    }

    pub fn insert(&mut self, key: K) -> bool {
        self.write().insert(key)
    }

    pub fn iter(&self) -> Counted<std::collections::btree_set::Iter<'_, K>, T> {
        Counted::new(self.table.iter())
    }
}

impl<'m, K, T: Tallied> IntoIterator for &'m Metered<BTreeSet<K>, T> {
    type Item = &'m K;
    type IntoIter = Counted<std::collections::btree_set::Iter<'m, K>, T>;

    fn into_iter(self) -> Self::IntoIter {
        Counted::new(self.table.iter())
    }
}

// ---------------------------------------------------------------------------------- vectors

impl<V, T: Tallied> Metered<Vec<V>, T> {
    pub fn get(&self, i: usize) -> Option<&V> {
        self.read().get(i)
    }

    pub fn push(&mut self, value: V) {
        self.write().push(value);
    }

    pub fn iter(&self) -> Counted<std::slice::Iter<'_, V>, T> {
        Counted::new(self.table.iter())
    }
}

impl<V, T: Tallied> Index<usize> for Metered<Vec<V>, T> {
    type Output = V;

    fn index(&self, i: usize) -> &V {
        &self.read()[i]
    }
}

impl<'m, V, T: Tallied> IntoIterator for &'m Metered<Vec<V>, T> {
    type Item = &'m V;
    type IntoIter = Counted<std::slice::Iter<'m, V>, T>;

    fn into_iter(self) -> Self::IntoIter {
        Counted::new(self.table.iter())
    }
}
