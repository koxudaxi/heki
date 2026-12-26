//! Facts held in layers read, compare, and are written as the map of all of them.

use super::*;
use crate::locks::OwnerTests;
use crate::positions::Tokens;
use crate::{CallHop, FuncKey, numbered_hops};
use heki_ir::walk::Answer;
use std::collections::{BTreeMap, BTreeSet};

type Facts = BTreeMap<ObjRef, LockAcquire>;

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

fn acquire(chain: SharedChain) -> LockAcquire {
    LockAcquire {
        class: "threading.Lock".to_owned(),
        chain,
        guards: crate::EffectGuards::default(),
        tests: Answer::Known(OwnerTests::default()),
        on_every_return: false,
    }
}

fn flat(facts: &Facts) -> Reached<LockAcquire> {
    Reached::of(facts.clone().into_iter().collect())
}

fn read<V: Behind>(facts: &Reached<V>) -> BTreeMap<ObjRef, V> {
    let all: Vec<_> = facts.iter().map(|(n, fact)| (n.clone(), fact)).collect();
    assert!(all.is_sorted_by(|(a, _), (b, _)| a < b));
    all.into_iter().collect()
}

/// `facts` say what the map `all` says, however either is held.
fn assert_holds(facts: &Reached<LockAcquire>, all: &Facts) {
    assert_eq!(&read(facts), all);
    assert_eq!(facts.is_empty(), all.is_empty());
    assert!(all.keys().all(|n| facts.contains(n)));
    assert!(!facts.contains(&name(usize::MAX)));
    assert_eq!(facts, &flat(all));
    let mut changed = facts.clone();
    changed
        .own_mut()
        .insert(name(usize::MAX), acquire(Vec::new()));
    assert_eq!(&read(facts), all);
    assert_ne!(&changed, facts);
    assert_eq!(changed.layers().count(), 1);
    // Outside a cache entry, the map of all the facts.
    let written = Tokens::of(facts, None).unwrap();
    assert_eq!(written.toks, Tokens::of(all, None).unwrap().toks);
    assert_eq!(&written.read::<Reached<LockAcquire>>().unwrap(), facts);
    let numbered = numbered_hops(|| Tokens::of(facts, None)).unwrap();
    assert_eq!(
        &numbered_hops(|| numbered.read::<Reached<LockAcquire>>()).unwrap(),
        facts
    );
}

/// Functions that each call one or two of those before them and take a lock of their own or one
/// taken on the way, whose acquisition then differs.
#[test]
fn a_function_holds_what_its_callees_do_not() {
    let mut functions: Vec<(Facts, Reached<LockAcquire>)> = Vec::new();
    for f in 0..120_usize {
        let calls = [f.checked_sub(1), f.checked_sub(1 + f % 7)];
        let callees = calls.into_iter().flatten().filter(|_| f % 40 != 0);
        let callees: Vec<_> = callees
            .map(|callee| (vec![hop(&format!("m.f{callee}"))], callee))
            .collect();
        let mut all = Facts::new();
        for (lead, callee) in &callees {
            for (lock, theirs) in &functions[*callee].0 {
                all.entry(lock.clone()).or_insert(theirs.behind(lead));
            }
        }
        if f % 3 == 0 {
            all.insert(name(f % 50), acquire(vec![hop("threading.Lock")]));
        }
        let mut facts = flat(&all);
        let shared = callees.iter();
        facts.share(
            shared
                .map(|(lead, i)| (lead.clone(), &functions[*i].1))
                .collect(),
        );
        assert_holds(&facts, &all);
        let sizes: Vec<usize> = facts.layers().map(|layer| layer.own.len()).collect();
        assert!(
            sizes.is_sorted_by(|above, below| above < below),
            "{sizes:?}"
        );
        functions.push((all, facts));
    }
    let most = functions.iter().map(|(all, _)| all.len()).max().unwrap();
    let layers = functions.iter().map(|(_, facts)| facts.layers().count());
    assert!(most > 20 && layers.clone().max().unwrap() > 2);
    assert!(
        functions
            .iter()
            .any(|(_, facts)| facts.layers().next().unwrap().own.is_empty())
    );
}

/// The facts of a callee that holds a name the caller does not are not the caller's.
#[test]
fn a_callee_with_a_name_the_caller_lacks_is_not_shared() {
    let all: Facts = (0..4)
        .map(|i| (name(i), acquire(vec![hop("m.g")])))
        .collect();
    let mut fewer = all.clone();
    fewer.remove(&name(2));
    let (callee, mut facts) = (flat(&all), flat(&fewer));
    facts.share(vec![(SharedChain::new(), &callee)]);
    assert_holds(&facts, &fewer);
    assert_eq!(facts.layers().count(), 1);
    let mut same = flat(&all);
    same.share(vec![(SharedChain::new(), &callee)]);
    assert!(Arc::ptr_eq(
        same.0.as_ref().unwrap(),
        callee.0.as_ref().unwrap()
    ));
}

/// The names two calls reach are those of both, and one that adds none holds the same layer.
#[test]
fn joined_names_are_those_of_both() {
    let mut functions: Vec<(BTreeSet<ObjRef>, Reached<()>)> = Vec::new();
    for f in 0..120_usize {
        let own = (f % 4 == 0).then(|| name(f * 7 % 90));
        let mut all: BTreeSet<ObjRef> = own.into_iter().collect();
        let mut names = Reached::of(all.iter().map(|n| (n.clone(), ())).collect());
        for callee in [f.checked_sub(1), f.checked_sub(1 + f % 5)] {
            let Some((theirs, shared)) = callee.map(|callee| &functions[callee]) else {
                continue;
            };
            all.extend(theirs.iter().cloned());
            names.join(shared);
        }
        assert!(read(&names).into_keys().eq(all.iter().cloned()));
        assert!(names.layers().count() <= 8);
        if all.len() == functions.last().map_or(0, |(before, _)| before.len()) {
            let before = &functions.last().unwrap().1;
            assert!(Arc::ptr_eq(
                names.0.as_ref().unwrap(),
                before.0.as_ref().unwrap()
            ));
        }
        functions.push((all, names));
    }
    assert!(functions.last().unwrap().0.len() > 20);
}

/// A cache entry holds a layer once, and what is read from it shares the layer again.
#[test]
fn an_entry_holds_a_layer_once() {
    let callee = flat(&(0..9).map(|i| (name(i), acquire(Vec::new()))).collect());
    let callers: Vec<_> = (0..5)
        .map(|i| {
            let all = callee
                .iter()
                .map(|(n, fact)| (n.clone(), fact.behind(&[hop("m.g")])));
            let mut facts = Reached::of(all.collect());
            facts.own_mut().insert(name(20 + i), acquire(Vec::new()));
            facts.share(vec![(vec![hop("m.g")], &callee)]);
            facts
        })
        .collect();
    let all = (callee, callers.clone(), callers);
    let written = numbered_hops(|| Tokens::of(&all, None)).unwrap();
    let whole = Tokens::of(&all, None).unwrap();
    assert!(written.toks.len() * 5 < whole.toks.len());
    type All = (
        Reached<LockAcquire>,
        Vec<Reached<LockAcquire>>,
        Vec<Reached<LockAcquire>>,
    );
    let (callee, callers, again) = numbered_hops(|| written.read::<All>()).unwrap();
    assert_eq!((&callee, &callers), (&all.0, &all.1));
    let at = |facts: &Reached<LockAcquire>| facts.0.clone().unwrap();
    for (facts, same) in callers.iter().zip(&again) {
        assert!(Arc::ptr_eq(&at(facts), &at(same)));
        let below = &facts.0.as_ref().unwrap().below.as_ref().unwrap().1;
        assert!(Arc::ptr_eq(&at(below), &at(&callee)));
    }
}

/// The number of a layer not read before it, or of one of other facts, is damage.
#[test]
fn the_number_of_a_layer_not_read_is_damage() {
    #[derive(Serialize)]
    enum Once {
        Met(usize),
    }
    let locks = flat(&Facts::from([(name(0), acquire(Vec::new()))]));
    let written = |n| numbered_hops(|| Tokens::of(&(&locks, Once::Met(n)), None)).unwrap();
    type Locks = Reached<LockAcquire>;
    let same = numbered_hops(|| written(0).read::<(Locks, Locks)>());
    assert_eq!(same, Some((locks.clone(), locks.clone())));
    assert!(numbered_hops(|| written(1).read::<(Locks, Locks)>()).is_none());
    assert!(numbered_hops(|| written(0).read::<(Locks, Reached<()>)>()).is_none());
}
