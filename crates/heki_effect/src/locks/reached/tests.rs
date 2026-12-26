//! Facts held in layers read, compare, and are written as the map of all of them.

use super::*;
use crate::locks::{LockAcquire, OwnerTests};
use crate::positions::{self, Tokens};
use crate::{CallHop, FuncKey, numbered_hops};
use heki_ir::walk::Answer;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

type Locks = Reached<LockAcquire>;
type Names = Reached<(), [SharedHop; 0]>;
type All<V, C = SharedChain> = BTreeMap<ObjRef, (V, C)>;

fn name(i: usize) -> ObjRef {
    ObjRef::Global(format!("m.LOCK_{i}"))
}

fn hop(callee: &str) -> SharedHop {
    let (module, qualname) = ("m".to_owned(), "f".to_owned());
    SharedHop::from(CallHop {
        caller: FuncKey { module, qualname },
        callee: callee.to_owned(),
        span: heki_ast::Span { start: 3, end: 7 },
        path: "m.py".into(),
    })
}

fn acquire(on_every_return: bool) -> (LockAcquire, SharedChain) {
    let acq = LockAcquire {
        guards: crate::EffectGuards::default(),
        tests: Answer::Known(OwnerTests::default()),
        on_every_return,
    };
    (acq, vec![hop("threading.Lock")])
}

fn flat(facts: &All<LockAcquire>) -> Locks {
    Reached::of(facts.clone().into_iter().collect())
}

fn read<V: Clone, C: Chain>(facts: &Reached<V, C>) -> All<V, C> {
    let all: Vec<_> = facts.iter().map(|(n, fact)| (n.clone(), fact)).collect();
    assert!(all.is_sorted_by(|(a, _), (b, _)| a < b));
    all.into_iter().collect()
}

fn behind(lead: &SharedHop, facts: &All<LockAcquire>) -> All<LockAcquire> {
    let chain = |chain: &SharedChain| std::iter::once(lead).chain(chain).cloned().collect();
    (facts.iter())
        .map(|(n, (fact, rest))| (n.clone(), (fact.clone(), chain(rest))))
        .collect()
}

/// `all`, held on the facts of the callee behind `lead` where they are the same.
fn held_on(all: &All<LockAcquire>, lead: &SharedHop, callee: &Locks) -> Locks {
    let below = behind(lead, &read(callee));
    let rest = all.iter().filter(|(n, fact)| below.get(n) != Some(fact));
    let rest = rest.map(|(n, fact)| (n.clone(), fact.clone())).collect();
    Reached::on(rest, vec![lead.clone()], callee.clone())
}

fn layer<V, C>(facts: &Reached<V, C>) -> &Arc<Layer<V, C>> {
    facts.0.as_ref().expect("facts")
}

/// `facts` say what the map `all` says, however either is held.
fn assert_holds(facts: &Locks, all: &All<LockAcquire>) {
    assert_eq!(&read(facts), all);
    assert_eq!(facts.is_empty(), all.is_empty());
    assert!(all.keys().all(|n| facts.contains(n)));
    assert!(!facts.contains(&name(usize::MAX)));
    assert_eq!(facts, &flat(all));
    let hops = |held: Vec<Held<'_, _>>| held.iter().map(Held::hop_count).collect::<Vec<_>>();
    assert!(
        hops(facts.facts())
            .into_iter()
            .eq(all.values().map(|(_, chain)| chain.len()))
    );
    let mut changed = facts.clone();
    changed.own_mut().insert(name(usize::MAX), acquire(false));
    assert_eq!(&read(facts), all);
    assert_ne!(&changed, facts);
    assert_eq!(changed.layers().count(), 1);
    // Outside a cache entry, the map of all the facts.
    let written = Tokens::of(facts, None).unwrap();
    assert_eq!(written.toks, Tokens::of(all, None).unwrap().toks);
    assert_eq!(&written.read::<Locks>().unwrap(), facts);
    let numbered = numbered_hops(|| Tokens::of(facts, None)).unwrap();
    let again = numbered_hops(|| numbered.read::<Locks>()).unwrap();
    assert_eq!(&again, facts);
    assert_eq!(again.layers().count(), facts.layers().count());
}

/// Functions that each call one or two of those before them and take a lock of their own or one
/// taken on the way, whose acquisition then differs.
#[test]
fn a_function_holds_what_its_callees_do_not() {
    let mut functions: Vec<(All<LockAcquire>, Locks)> = Vec::new();
    for f in 0..120_usize {
        let calls = [f.checked_sub(1), f.checked_sub(1 + f % 7)];
        let callees: Vec<_> = (calls.into_iter().flatten())
            .filter(|_| f % 40 != 0)
            .map(|callee| (hop(&format!("m.f{callee}")), &functions[callee]))
            .collect();
        let mut all = All::new();
        for (lead, (theirs, _)) in &callees {
            for (lock, fact) in behind(lead, theirs) {
                all.entry(lock).or_insert(fact);
            }
        }
        if f % 3 == 0 {
            all.insert(name(f % 50), acquire(f % 2 == 0));
        }
        let facts = match callees.first() {
            Some((lead, (_, callee))) => held_on(&all, lead, callee),
            None => flat(&all),
        };
        assert_holds(&facts, &all);
        let sizes: Vec<usize> = facts.layers().map(|layer| layer.own.len()).collect();
        assert!(
            sizes.is_sorted_by(|above, below| 2 * above < *below),
            "{sizes:?}"
        );
        // The hops in front of facts below, held only where there are such facts.
        let lowest = facts.layers().last();
        assert!(lowest.is_none_or(|layer| layer.lead.is_empty()));
        functions.push((all, facts));
    }
    let most = functions.iter().map(|(all, _)| all.len()).max().unwrap();
    let layers = functions.iter().map(|(_, facts)| facts.layers().count());
    assert!(most > 20 && layers.max().unwrap() > 2);
    assert!((functions.iter()).any(|(_, facts)| layer(facts).own.is_empty()));
}

/// Facts are not equal to others that differ in a name, a fact, or a hop of a chain alone.
#[test]
fn each_part_of_a_fact_counts() {
    let callee = flat(&(0..9).map(|i| (name(i), acquire(false))).collect());
    let through =
        |callee_name: &str| Reached::on(SmallMap::new(), vec![hop(callee_name)], callee.clone());
    assert_eq!(through("m.g"), through("m.g"));
    assert_ne!(through("m.g"), through("m.h"));
    assert_ne!(through("m.g"), callee);
    let with = |i: usize, every: bool| {
        let own = SmallMap::from_iter([(name(i), acquire(every))]);
        Reached::on(own, Vec::new(), callee.clone())
    };
    assert_eq!(with(8, false), callee);
    assert_ne!(with(8, true), callee);
    assert_ne!(with(9, false), callee);
}

/// The names two calls reach are those of both, and one that adds none holds the same layer.
#[test]
fn joined_names_are_those_of_both() {
    let mut functions: Vec<(BTreeSet<ObjRef>, Names)> = Vec::new();
    for f in 0..120_usize {
        let own = (f % 4 == 0).then(|| name(f * 7 % 90));
        let mut all: BTreeSet<ObjRef> = own.into_iter().collect();
        let mut names = Reached::of(
            all.iter()
                .map(|n| (n.clone(), Default::default()))
                .collect(),
        );
        for callee in [f.checked_sub(1), f.checked_sub(1 + f % 5)] {
            let Some((theirs, shared)) = callee.map(|callee| &functions[callee]) else {
                continue;
            };
            all.extend(theirs.iter().cloned());
            names.join(shared);
        }
        assert!(read(&names).into_keys().eq(all.iter().cloned()));
        assert!(names.layers().count() <= all.len().ilog2() as usize + 2);
        if all.len() == functions.last().map_or(0, |(before, _)| before.len()) {
            assert!(Arc::ptr_eq(
                layer(&names),
                layer(&functions.last().unwrap().1)
            ));
        }
        functions.push((all, names));
    }
    assert!(functions.last().unwrap().0.len() > 20);
}

/// A cache entry holds a layer once, and what is read from it shares the layer again.
#[test]
fn an_entry_holds_a_layer_once() {
    let callee = flat(&(0..9).map(|i| (name(i), acquire(false))).collect());
    let callers: Vec<Locks> = (0..5)
        .map(|i| {
            let own = SmallMap::from_iter([(name(20 + i), acquire(true))]);
            Reached::on(own, vec![hop("m.g")], callee.clone())
        })
        .collect();
    let all = (callee, callers.clone(), callers);
    let written = numbered_hops(|| Tokens::of(&all, None)).unwrap();
    let whole = Tokens::of(&all, None).unwrap();
    assert!(written.toks.len() * 5 < whole.toks.len());
    let (callee, callers, again) =
        numbered_hops(|| written.read::<(Locks, Vec<Locks>, Vec<Locks>)>()).unwrap();
    assert_eq!((&callee, &callers), (&all.0, &all.1));
    for (facts, same) in callers.iter().zip(&again) {
        assert!(Arc::ptr_eq(layer(facts), layer(same)));
        assert!(Arc::ptr_eq(layer(&layer(facts).below), layer(&callee)));
    }
}

/// Facts moved in one batch with the places of a file share a layer as before, and a layer that
/// holds no place of the file stays itself.
#[test]
fn facts_moved_in_one_batch_share_a_layer() {
    let file = Path::new("m.py");
    let at = |start: u32| {
        let mut chain = vec![hop("threading.Lock")];
        chain[0].make_mut().span.start = start;
        flat(&All::from([(name(0), (acquire(false).0, chain))]))
    };
    let relocation = positions::relocation(file, &at(3), &at(5)).unwrap();
    let names: Names = Reached::of(SmallMap::from_iter([(name(1), ((), []))]));
    let (locks, elsewhere) = (at(3), Path::new("other.py"));
    let mut moving = positions::Moving::new(file, &relocation);
    assert_eq!(moving.relocated(&names, elsewhere), Some(None));
    let both = (locks.clone(), names.clone());
    let (first, same) = moving.relocated(&both, elsewhere).unwrap().expect("moved");
    let second = moving.relocated(&locks, elsewhere).unwrap().expect("moved");
    assert_eq!(first, at(5));
    assert!(Arc::ptr_eq(layer(&first), layer(&second)));
    assert!(Arc::ptr_eq(layer(&same), layer(&names)));
}

/// The number of a layer not read before it, or of one of other facts, is damage.
#[test]
fn the_number_of_a_layer_not_read_is_damage() {
    let locks = flat(&All::from([(name(0), acquire(false))]));
    let no_layers: [(); 0] = [];
    let written = |n: usize| {
        let numbered = (no_layers.as_slice(), Some(n));
        numbered_hops(|| Tokens::of(&(&locks, numbered), None)).unwrap()
    };
    let same = numbered_hops(|| written(0).read::<(Locks, Locks)>());
    assert_eq!(same, Some((locks.clone(), locks.clone())));
    assert!(numbered_hops(|| written(1).read::<(Locks, Locks)>()).is_none());
    assert!(numbered_hops(|| written(0).read::<(Locks, Names)>()).is_none());
}
