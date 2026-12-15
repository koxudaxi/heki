//! The maps against `BTreeMap`s of the same entries, over maps grown from one another (which share
//! nodes) and maps grown apart, with keys from both ends of the number range.

use super::{VarMap, equal, hash};
use heki_ir::VarId;
use rustc_hash::FxHashMap;
use std::collections::BTreeMap;

type Model = BTreeMap<u32, u8>;

const KEYS: [u32; 16] = [
    0,
    1,
    2,
    3,
    5,
    8,
    12,
    13,
    64,
    96,
    1 << 20 | 3,
    1 << 31,
    1 << 31 | 1,
    u32::MAX - 2,
    u32::MAX - 1,
    u32::MAX,
];

/// Two equal values join to themselves, as `Ty::join` does.
fn join(x: &u8, y: &u8) -> Option<u8> {
    match (x, y) {
        _ if x == y => Some(*x),
        _ if (x ^ y) & 1 == 1 => None,
        _ => Some(*x.max(y)),
    }
}

struct Rng(u64);

impl Rng {
    fn next(&mut self, below: usize) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        usize::try_from(self.0 >> 33).expect("31 bits") % below
    }

    fn grow(&mut self, map: &mut VarMap<u8>, model: &mut Model, inserts: usize) {
        for _ in 0..inserts {
            let key = KEYS[self.next(KEYS.len())];
            let value = u8::try_from(self.next(4)).expect("below 4");
            map.insert(VarId(key), value);
            model.insert(key, value);
        }
    }
}

fn assert_holds(map: &VarMap<u8>, model: &Model) {
    assert_eq!(map.is_empty(), model.is_empty());
    for key in KEYS {
        assert_eq!(map.get(VarId(key)), model.get(&key), "key {key}");
    }
}

fn root(map: &VarMap<u8>) -> &std::rc::Rc<super::Node<u8>> {
    map.0.as_ref().expect("a map with entries")
}

#[test]
fn maps_hold_what_the_models_hold() {
    for seed in 0..400 {
        let mut rng = Rng(seed);
        let (mut a, mut a_model) = (VarMap::default(), Model::new());
        let size = rng.next(10);
        rng.grow(&mut a, &mut a_model, size);
        // Half the time `b` grows from `a` and shares its nodes.
        let (mut b, mut b_model) = if rng.next(2) == 0 {
            (a.clone(), a_model.clone())
        } else {
            (VarMap::default(), Model::new())
        };
        let size = rng.next(6);
        rng.grow(&mut b, &mut b_model, size);
        assert_holds(&a, &a_model);
        assert_holds(&b, &b_model);

        let mut union = a.clone();
        union.extend(b.clone());
        let mut union_model = a_model.clone();
        union_model.extend(b_model.clone());
        assert_holds(&union, &union_model);

        let met = a.meet(&b, join);
        let met_model: Model = (a_model.iter())
            .filter_map(|(k, x)| Some((*k, join(x, b_model.get(k)?)?)))
            .collect();
        assert_holds(&met, &met_model);

        let keep = |v: VarId, x: &u8| (v.0 % 3 != u32::from(*x) % 3).then(|| x.wrapping_add(1));
        let maps = [a.clone(), b.clone(), union.clone(), met.clone()];
        let models = [&a_model, &b_model, &union_model, &met_model];
        for (kept, model) in VarMap::filter_map_each(&maps, keep).iter().zip(models) {
            let kept_model: Model = (model.iter())
                .filter_map(|(k, x)| Some((*k, keep(VarId(*k), x)?)))
                .collect();
            assert_holds(kept, &kept_model);
        }

        // The same entries in another order give the same shape.
        let mut rebuilt = VarMap::default();
        for (k, x) in a_model.iter().rev() {
            rebuilt.insert(VarId(*k), *x);
        }
        let maps = [a.clone(), b.clone(), rebuilt, union, met, VarMap::default()];
        let models = [
            &a_model,
            &b_model,
            &a_model,
            &union_model,
            &met_model,
            &Model::new(),
        ];
        let (numbers, count) = VarMap::numbered(&maps);
        for (i, number) in numbers.iter().enumerate() {
            assert_eq!(*number == 0, models[i].is_empty());
            for (j, other) in numbers.iter().enumerate() {
                assert_eq!(number == other, models[i] == models[j], "maps {i} and {j}");
            }
        }
        assert_eq!(
            count,
            1 + numbers.iter().filter(|n| **n > 0).max().unwrap_or(&0)
        );
        if !a.is_empty() && !b.is_empty() {
            assert_eq!(equal(root(&a), root(&b)), a_model == b_model);
            let mut hashes = FxHashMap::default();
            let (ha, hb) = (hash(root(&a), &mut hashes), hash(root(&b), &mut hashes));
            assert!(a_model != b_model || ha == hb);
        }

        a.clear();
        assert_holds(&a, &Model::new());
    }
}
