//! The locks a function's calls bring it ([`crate::LockFacts::acquires`]). What the callees hold
//! stays borrowed until it is known which acquisitions the function holds otherwise than the
//! callee it shares its facts with: only those are copied.

use super::reached::Held;
use super::{LockAcquire, ObjRef, Reached};
use super::{given_back, guards_at_call, may_give_back, may_rebind, with_owner_tests};
use crate::callgraph::{RunTarget, extend_chain};
use crate::{BoundCallee, EffectSummary, ProjectIndex, guards};
use heki_ir::small::SmallMap;
use std::borrow::Cow;
use std::cell::LazyCell;
use std::cmp::Reverse;

/// The acquisitions of one lock on their way into the facts of a function, joined.
struct Arrival<'f> {
    /// The call it comes through, by its place among the function's; none for its own.
    call: Option<usize>,
    held: Held<'f, LockAcquire>,
    /// The hops of its chain, those of the call in front.
    hops: usize,
    /// What the function holds, where that is not what the callee does.
    changed: Option<Box<LockAcquire>>,
}

impl Arrival<'_> {
    fn fact(&self) -> &LockAcquire {
        self.changed.as_deref().unwrap_or(self.held.fact)
    }

    /// Add `other`, one more acquisition of the lock, as [`super::add_acquisition`] does.
    fn add(&mut self, other: Self) {
        let mut fact = self.fact().clone();
        if fact.join(other.fact(), other.hops < self.hops) {
            (self.call, self.held, self.hops) = (other.call, other.held, other.hops);
        }
        self.changed = (fact != *self.held.fact).then(|| Box::new(fact));
    }

    /// The call whose callee holds the acquisition of `name` as the function does, behind its hops.
    fn unchanged(&self, name: &ObjRef, calls: &[RunTarget<'_>]) -> Option<usize> {
        let same = self.changed.is_none() && name == self.held.name;
        self.call.filter(|c| same && !calls[*c].rewrite)
    }
}

impl<'f> RunTarget<'f> {
    fn acquires(&self) -> &'f Reached<LockAcquire> {
        &self.facts.lock_facts().acquires
    }

    /// Whether it is the first of [`ProjectIndex::must_targets`], when those are known.
    fn is_first(&self, index: &ProjectIndex) -> bool {
        let runs = |bc: &&BoundCallee| index.summary(&bc.callee).is_none_or(|c| !c.is_abstract());
        self.site.project_callees().iter().find(runs) == Some(self.bc)
    }

    /// The acquisitions in the names of the caller, whose own facts are `local`, behind the tests
    /// of state on every path to the call too; `every` are those of them it takes on every return.
    fn arrivals(
        &self,
        (call, index, local): (usize, &ProjectIndex, &EffectSummary),
        every: &SmallMap<Cow<'f, ObjRef>, Held<'f, LockAcquire>>,
    ) -> impl Iterator<Item = (Cow<'f, ObjRef>, Arrival<'f>)> {
        // The binding the callee's tests read: the target's stays the site's callee.
        let bc = guards::tested_binding(self.bc, self.facts);
        let (writes, capacities) = (&local.mutated_param_paths, &index.param_capacities);
        (self.acquires().facts().into_iter()).filter_map(move |held| {
            let (theirs, name) = (held.fact, held.name.through(self.bc)?);
            let taken = every.get(&name).is_some_and(|h| h.name == held.name);
            let fact = LockAcquire {
                guards: guards_at_call(self.site, &bc, &theirs.guards, writes, capacities)?,
                tests: match &self.site.state_tests {
                    Some(more) => with_owner_tests(&theirs.tests, &name, more),
                    None => theirs.tests.clone(),
                },
                on_every_return: taken,
            };
            let arrival = Arrival {
                call: Some(call),
                hops: self.lead.len() + held.hop_count() - usize::from(self.rewrite),
                held,
                changed: (fact != *theirs).then(|| Box::new(fact)),
            };
            Some((name, arrival))
        })
    }
}

/// The acquisitions of the first of `targets` that each of them, every implementation a call
/// runs, attempts whenever it returns ([`ProjectIndex::site_must_takes`]).
pub(super) fn every_taken<'f>(
    index: &ProjectIndex,
    targets: &[RunTarget<'f>],
) -> SmallMap<Cow<'f, ObjRef>, Held<'f, LockAcquire>> {
    let (writes, capacities) = (SmallMap::new(), &index.param_capacities);
    let mut taken = targets.iter().map(|target| {
        let (site, bc, facts) = (target.site, target.bc, target.facts);
        let mut taken = SmallMap::new();
        let given = LazyCell::new(|| given_back(facts, bc).collect());
        for held in target.acquires().facts() {
            let (n, guards) = (held.name, &held.fact.guards);
            if held.fact.on_every_return
                && let Some(name) = n.through(bc)
                && !may_rebind(facts, n)
                && !may_give_back(&given, &name)
                && guards_at_call(site, bc, guards, &writes, capacities).is_some()
            {
                taken.entry(name).or_insert(held);
            }
        }
        taken
    });
    let mut every = taken.next().unwrap_or_default();
    for taken in taken {
        every.retain(|name, _| taken.contains_key(name));
    }
    every
}

/// Add to the function's own acquisitions in `facts` those its `calls` bring. Its local facts
/// are `local`. With `on_every_return`, it takes on every return each lock that every
/// implementation of a call does which has returned whenever the function does
/// ([`crate::OnEveryReturn::surely_returned`]), but for one it may give back
/// ([`crate::LockFacts::gives_back`]).
pub(crate) fn take_through_calls(
    index: &ProjectIndex,
    local: &EffectSummary,
    facts: &mut EffectSummary,
    calls: &[RunTarget<'_>],
    on_every_return: bool,
) {
    let own = facts.locks.as_deref_mut().map(|l| &mut l.acquires);
    let own = own.map(std::mem::take).unwrap_or_default();
    let own = own.facts().into_iter().map(|held| {
        let arrival = Arrival {
            call: None,
            hops: held.hop_count(),
            held,
            changed: None,
        };
        (Cow::Borrowed(arrival.held.name), arrival)
    });
    let mut arrivals: SmallMap<Cow<'_, ObjRef>, Arrival<'_>> = own.collect();
    for (c, call) in calls.iter().enumerate() {
        // A lock every implementation takes is taken the first one's way.
        let first =
            on_every_return && call.site.on_every_return.surely_returned() && call.is_first(index);
        let targets = first.then(|| index.must_targets(call.path, call.site));
        let mut every = every_taken(index, &targets.flatten().unwrap_or_default());
        every.retain(|lock, _| !facts.lock_facts().gives_back.contains(&**lock));
        for (name, arrival) in call.arrivals((c, index, local), &every) {
            match arrivals.get_mut(&name) {
                Some(held) => held.add(arrival),
                None => _ = arrivals.insert(name, arrival),
            }
        }
    }
    // Share with the callee that holds the most as the function does, and no other name.
    let mut unchanged = vec![0_usize; calls.len()];
    for call in (arrivals.iter()).filter_map(|(name, a)| a.unchanged(name, calls)) {
        unchanged[call] += 1;
    }
    let held = |name: &ObjRef| arrivals.contains_key(name);
    let shared = (0..calls.len())
        .filter(|c| unchanged[*c] > 0 && calls[*c].acquires().names().all(held))
        .max_by_key(|c| (unchanged[*c], Reverse(*c)));
    let rest = (arrivals.iter())
        .filter(|(name, a)| shared.is_none() || a.unchanged(name, calls) != shared);
    let rest = rest.map(|(name, a)| {
        let chain = a.held.chain();
        let chain = match a.call.map(|c| &calls[c]) {
            Some(call) => extend_chain(&call.lead, &chain, call.rewrite),
            None => chain.into_owned(),
        };
        (ObjRef::clone(name), (a.fact().clone(), chain))
    });
    let acquires = match shared.map(|c| &calls[c]) {
        Some(call) => Reached::on(rest.collect(), call.lead.clone(), call.acquires().clone()),
        None => Reached::of(rest.collect()),
    };
    if !acquires.is_empty() {
        facts.lock_facts_mut().acquires = acquires;
    }
}

#[cfg(test)]
mod tests;
