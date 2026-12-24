//! The same operations on the collections of the standard library and on the small ones give the
//! same results, on both sides of the count at which the form changes.

use super::{FEW, Form, SmallMap, SmallSet};
use std::cell::Cell;
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Debug;
use std::hash::{BuildHasher, Hash};
use std::ops::Bound;

type Pair = (BTreeMap<u32, String>, SmallMap<u32, String>);

/// Counts of entries around the change of form.
const SIZES: [u32; 6] = [0, 1, 3, FEW as u32, FEW as u32 + 1, 3 * FEW as u32];

/// `count` different keys, out of order.
fn keys(count: u32) -> impl Iterator<Item = u32> {
    (0..count).map(move |i| (i * 7 + 3) % count.next_multiple_of(7).saturating_add(1) * 100 + i)
}

fn is_slice<K, V>(map: &SmallMap<K, V>) -> bool {
    matches!(map.0, Form::Slice(_))
}

fn hash_of(value: &impl Hash) -> u64 {
    rustc_hash::FxBuildHasher.hash_one(value)
}

fn as_json(value: &impl serde::Serialize) -> String {
    serde_json::to_string(value).unwrap()
}

/// Both maps read the same.
fn assert_same((std, small): &Pair) {
    assert!(small.iter().eq(std.iter()));
    assert!(small.iter().rev().eq(std.iter().rev()));
    assert_eq!(small.iter().len(), std.len());
    assert!(small.keys().eq(std.keys()));
    assert!(small.keys().rev().eq(std.keys().rev()));
    assert_eq!(small.keys().len(), std.len());
    assert!(small.values().eq(std.values()));
    assert_eq!(small.len(), std.len());
    assert_eq!(small.is_empty(), std.is_empty());
    assert_eq!(format!("{small:?}"), format!("{std:?}"));
    assert_eq!(hash_of(small), hash_of(std));
    assert_eq!(as_json(small), as_json(std));
    let read: SmallMap<u32, String> = serde_json::from_str(&as_json(std)).unwrap();
    assert_eq!(&read, small);
    for key in 0..=std.keys().last().map_or(1, |last| last + 1) {
        assert_eq!(small.get(&key), std.get(&key));
        assert_eq!(small.get_key_value(&key), std.get_key_value(&key));
        assert_eq!(small.contains_key(&key), std.contains_key(&key));
    }
}

fn inserted(count: u32) -> Pair {
    let mut maps = Pair::default();
    for key in keys(count) {
        let before = maps.0.insert(key, format!("v{key}"));
        assert_eq!(maps.1.insert(key, format!("v{key}")), before);
    }
    maps
}

#[test]
fn insertions_keep_the_order_and_change_the_form_past_a_few() {
    for count in SIZES {
        let maps = inserted(count);
        assert_eq!(maps.0.len(), count as usize);
        assert_eq!(is_slice(&maps.1), maps.0.len() <= FEW);
        assert_same(&maps);
    }
}

#[test]
fn an_insertion_into_a_full_slice_changes_the_form_only_for_a_new_key() {
    let (_, mut small) = inserted(FEW as u32);
    let held = *small.keys().next().unwrap();
    assert!(small.insert(held, "again".to_owned()).is_some());
    small.entry(held).or_default().push('!');
    assert_eq!(small[&held], "again!");
    assert!(is_slice(&small));
    assert_eq!(small.insert(9_999, String::new()), None);
    assert!(!is_slice(&small));
    assert!(small.insert(9_999, "tree".to_owned()).is_some());
    assert_eq!(small.len(), FEW + 1);
}

#[test]
fn collected_entries_keep_the_last_of_a_key() {
    for count in SIZES {
        let entries = || {
            keys(count)
                .chain(keys(count))
                .enumerate()
                .map(|(i, key)| (key, i.to_string()))
        };
        let maps: Pair = (entries().collect(), entries().collect());
        assert_eq!(is_slice(&maps.1), maps.0.len() <= FEW);
        assert_same(&maps);

        let mut extended = inserted(count / 2);
        extended.0.extend(entries());
        extended.1.extend(entries());
        assert_same(&extended);
    }
    let one = [(1, "a".to_owned()), (1, "b".to_owned())];
    assert_same(&(BTreeMap::from(one.clone()), SmallMap::from(one)));
}

#[test]
fn removals_and_retained_entries_are_those_of_a_tree() {
    for count in SIZES {
        let mut maps = inserted(count);
        for key in keys(count).step_by(3).chain([12_345]) {
            assert_eq!(maps.1.remove(&key), maps.0.remove(&key));
            assert_same(&maps);
        }
        let keep = |key: &u32, value: &mut String| {
            value.push('?');
            key.is_multiple_of(2)
        };
        maps.0.retain(keep);
        maps.1.retain(keep);
        assert_same(&maps);
        maps.1.clear();
        assert_eq!(maps.1, SmallMap::new());
    }
}

#[test]
fn entries_are_made_once_and_changed_in_place() {
    for count in SIZES {
        let mut maps = inserted(count);
        for key in keys(count).step_by(2).chain([7, 7, 54_321]) {
            maps.0
                .entry(key)
                .and_modify(|v| v.push('m'))
                .or_insert_with(|| "new".to_owned())
                .push('x');
            maps.1
                .entry(key)
                .and_modify(|v| v.push('m'))
                .or_insert_with(|| "new".to_owned())
                .push('x');
            maps.0.entry(key + 1).or_insert("held".to_owned()).push('i');
            maps.1.entry(key + 1).or_insert("held".to_owned()).push('i');
            assert_same(&maps);
        }
        for (key, value) in &mut maps.0 {
            value.push_str(&key.to_string());
        }
        for (key, value) in &mut maps.1 {
            value.push_str(&key.to_string());
        }
        maps.0.values_mut().for_each(|v| v.push('b'));
        maps.1.values_mut().for_each(|v| v.push('b'));
        if let Some(key) = keys(count).next() {
            maps.0.get_mut(&key).unwrap().push('c');
            maps.1.get_mut(&key).unwrap().push('c');
        }
        assert_eq!(maps.1.get_mut(&99_999), None);
        assert_same(&maps);
    }
}

#[test]
fn ranges_hold_the_entries_between_their_bounds() {
    for count in SIZES {
        let (std, small) = inserted(count);
        let ends = [0, 3, 103, 300, 301, 1_000, 5_000];
        for (i, &from) in ends.iter().enumerate() {
            assert!(small.range(from..).eq(std.range(from..)));
            assert!(small.range(..from).eq(std.range(..from)));
            assert!(small.range(..=from).rev().eq(std.range(..=from).rev()));
            for &to in &ends[i..] {
                assert!(small.range(from..to).eq(std.range(from..to)));
                assert!(small.range(from..=to).eq(std.range(from..=to)));
            }
            let after = (Bound::Excluded(from), Bound::Unbounded);
            assert!(small.range(after).eq(std.range(after)));
        }
    }
}

#[test]
fn maps_are_compared_by_their_entries_whatever_their_form() {
    for a in SIZES {
        for b in SIZES {
            let (left, right) = (inserted(a), inserted(b));
            assert_eq!(left.1 == right.1, left.0 == right.0);
            assert_eq!(left.1.cmp(&right.1), left.0.cmp(&right.0));
            assert_eq!(left.1.partial_cmp(&right.1), left.0.partial_cmp(&right.0));
        }
    }
    let (_, mut shrunk) = inserted(FEW as u32 + 1);
    let (_, mut slice) = inserted(FEW as u32 + 1);
    let few: Vec<u32> = shrunk.keys().copied().take(2).collect();
    shrunk.retain(|key, _| few.contains(key));
    slice = slice.into_iter().filter(|(k, _)| few.contains(k)).collect();
    assert!(!is_slice(&shrunk) && is_slice(&slice));
    assert_eq!(shrunk, slice);
    assert_eq!(shrunk.cmp(&slice), Ordering::Equal);
    assert_eq!(hash_of(&shrunk), hash_of(&slice));
}

#[test]
fn owned_entries_come_in_key_order() {
    for count in SIZES {
        let (std, small) = inserted(count);
        assert!(small.clone().into_iter().eq(std.clone()));
        assert!(
            small
                .clone()
                .into_iter()
                .rev()
                .eq(std.clone().into_iter().rev())
        );
        assert!(small.clone().into_keys().eq(std.clone().into_keys()));
        assert!(small.into_values().eq(std.into_values()));
    }
}

#[test]
#[should_panic(expected = "no entry found for key")]
fn indexing_a_missing_key_panics() {
    let _ = &SmallMap::from([(1, 2)])[&3];
}

/// Both sets read the same.
fn assert_same_set<T: Ord + Hash + Debug + serde::Serialize>(
    std: &BTreeSet<T>,
    small: &SmallSet<T>,
) {
    assert!(small.iter().eq(std));
    assert!(small.into_iter().rev().eq(std.iter().rev()));
    assert_eq!(small.iter().len(), std.len());
    assert_eq!(small.len(), std.len());
    assert_eq!(small.is_empty(), std.is_empty());
    assert_eq!(small.first(), std.first());
    assert_eq!(small.last(), std.last());
    assert_eq!(format!("{small:?}"), format!("{std:?}"));
    assert_eq!(hash_of(small), hash_of(std));
    assert_eq!(as_json(small), as_json(std));
}

#[test]
fn sets_hold_what_a_tree_holds() {
    let name = |key: u32| format!("name{key:05}");
    for count in SIZES {
        let (mut std, mut small) = (BTreeSet::new(), SmallSet::default());
        for value in keys(count).chain(keys(count / 2)).map(name) {
            assert_eq!(small.contains(value.as_str()), std.contains(&value));
            assert_eq!(small.insert(value.clone()), std.insert(value));
        }
        assert_same_set(&std, &small);
        let read: SmallSet<String> = serde_json::from_str(&as_json(&std)).unwrap();
        assert_eq!(read, small);
        assert_eq!(small, std.iter().cloned().collect());
        let from = name(300);
        assert!(small.range(from.clone()..).eq(std.range(from..)));
        for value in keys(count).step_by(4).chain([12_345]).map(name) {
            assert_eq!(small.remove(value.as_str()), std.remove(&value));
        }
        assert_same_set(&std, &small);
        std.extend(keys(3).map(name));
        small.extend(keys(3).map(name));
        std.retain(|value| !value.ends_with('5'));
        small.retain(|value| !value.ends_with('5'));
        assert_same_set(&std, &small);
        assert!(small.clone().into_iter().eq(std));
        small.clear();
        assert!(small.is_empty());
    }
}

#[test]
fn sets_are_compared_by_their_values() {
    let sets = SIZES.map(|count| {
        let std: BTreeSet<u32> = keys(count).collect();
        let small: SmallSet<u32> = keys(count).collect();
        (std, small)
    });
    for (a, small_a) in &sets {
        for (b, small_b) in &sets {
            assert_eq!(small_a == small_b, a == b);
            assert_eq!(small_a.cmp(small_b), a.cmp(b));
            assert_eq!(small_a.partial_cmp(small_b), a.partial_cmp(b));
            assert!(small_a.difference(small_b).eq(a.difference(b)));
            assert!(small_a.intersection(small_b).eq(a.intersection(b)));
            assert_eq!(small_a.is_disjoint(small_b), a.is_disjoint(b));
            assert_eq!(small_a.is_subset(small_b), a.is_subset(b));
        }
    }
    assert_eq!(SmallSet::from([3, 1, 3]), [1, 3].into_iter().collect());
}

thread_local! {
    static COMPARISONS: Cell<usize> = const { Cell::new(0) };
}

/// A value that counts its comparisons.
#[derive(PartialEq, Eq)]
struct Counted(u32);

impl PartialOrd for Counted {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Counted {
    fn cmp(&self, other: &Self) -> Ordering {
        COMPARISONS.set(COMPARISONS.get() + 1);
        self.0.cmp(&other.0)
    }
}

/// Large sets are compared without a walk of all their values when their ranges do not meet, and
/// with a lookup per value of the smaller one when they do.
#[test]
fn large_sets_are_not_walked_to_be_told_apart() {
    let set = |values: &mut dyn Iterator<Item = u32>| values.map(Counted).collect::<SmallSet<_>>();
    let low = set(&mut (0..1000));
    let high = set(&mut (1000..2000));
    let ends = set(&mut [0, 5000].into_iter());
    let even = set(&mut (0..1000).map(|i| 2 * i + 2));
    for (a, b, disjoint) in [
        (&low, &high, true),
        (&ends, &even, true),
        (&ends, &low, false),
        (&ends, &high, true),
    ] {
        for (a, b) in [(a, b), (b, a)] {
            COMPARISONS.set(0);
            assert_eq!(a.is_disjoint(b), disjoint);
            assert!(COMPARISONS.get() < 100, "{}", COMPARISONS.get());
        }
    }
    COMPARISONS.set(0);
    assert!(!low.is_subset(&ends));
    assert_eq!(COMPARISONS.get(), 0);
}

#[test]
fn other_stored_values_are_refused() {
    let map = serde_json::from_str::<SmallMap<u32, u32>>("[]").unwrap_err();
    assert!(map.to_string().contains("expected a map"), "{map}");
    let set = serde_json::from_str::<SmallSet<u32>>("{}").unwrap_err();
    assert!(set.to_string().contains("expected a sequence"), "{set}");
}

/// Two words, as the fields of the summaries count on.
#[test]
fn a_field_takes_two_words() {
    let words = 2 * size_of::<usize>();
    assert_eq!(size_of::<SmallSet<String>>(), words);
    assert_eq!(size_of::<SmallMap<u8, String>>(), words);
}
