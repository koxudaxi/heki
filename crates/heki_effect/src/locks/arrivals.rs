//! The locks a function's calls bring it ([`crate::LockFacts::acquires`]). What the callees hold
//! stays borrowed until it is known which acquisitions the function holds otherwise than the
//! callee it shares its facts with: only those are copied.

use super::reached::Held;
use super::{LockAcquire, ObjRef, Reached};
use super::{guards_at_call, may_give_back, may_rebind, with_owner_tests};
use crate::callgraph::{RunTarget, extend_chain};
use crate::{EffectSummary, ProjectIndex, guards};
use heki_ir::small::SmallMap;
use std::borrow::Cow;
use std::cmp::Reverse;

/// An acquisition on its way into the facts of a function.
struct Arrival<'f> {
    /// The lock in the function's names.
    name: Cow<'f, ObjRef>,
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
    fn add(&mut self, other: &mut Self) {
        let mut fact = self.fact().clone();
        if fact.join(other.fact(), other.hops < self.hops) {
            std::mem::swap(&mut self.held, &mut other.held);
            (self.call, self.hops) = (other.call, other.hops);
        }
        self.changed = (fact != *self.held.fact).then(|| Box::new(fact));
    }

    /// The call whose callee holds the acquisition as the function does, behind the call's hops.
    fn unchanged(&self, calls: &[RunTarget<'_>]) -> Option<usize> {
        let same = self.changed.is_none() && *self.name == *self.held.name;
        self.call.filter(|c| same && !calls[*c].rewrite)
    }
}

impl<'f> RunTarget<'f> {
    fn acquires(&self) -> &'f Reached<LockAcquire> {
        &self.facts.lock_facts().acquires
    }

    /// The acquisitions in the names of the caller, whose own facts are `local`, behind the tests
    /// of state on every path to the call too; `every` are those it takes on every return.
    fn arrivals(
        &self,
        (call, index, local): (usize, &ProjectIndex, &EffectSummary),
        every: &SmallMap<Cow<'f, ObjRef>, Held<'f, LockAcquire>>,
    ) -> impl Iterator<Item = Arrival<'f>> {
        // The binding the callee's tests read: the target's stays the site's callee.
        let bc = guards::tested_binding(self.bc, self.facts);
        let (writes, capacities) = (&local.mutated_param_paths, &index.param_capacities);
        (self.acquires().facts().into_iter()).filter_map(move |held| {
            let (theirs, name) = (held.fact, held.name.through(self.bc)?);
            let taken = every
                .get(&name)
                .is_some_and(|h| std::ptr::eq(h.fact, theirs));
            let fact = LockAcquire {
                guards: guards_at_call(self.site, &bc, &theirs.guards, writes, capacities)?,
                tests: match &self.site.state_tests {
                    Some(more) => with_owner_tests(&theirs.tests, &name, more),
                    None => theirs.tests.clone(),
                },
                on_every_return: taken,
            };
            Some(Arrival {
                name,
                call: Some(call),
                hops: self.lead.len() + held.hop_count() - usize::from(self.rewrite),
                held,
                changed: (fact != *theirs).then(|| Box::new(fact)),
            })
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
        for held in target.acquires().facts() {
            let (n, guards) = (held.name, &held.fact.guards);
            if held.fact.on_every_return
                && !may_rebind(facts, n)
                && !may_give_back(facts, bc, n)
                && guards_at_call(site, bc, guards, &writes, capacities).is_some()
                && let Some(name) = n.through(bc)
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
/// ([`crate::OnEveryReturn::returned`]), but for one it may give back
/// ([`crate::LockFacts::gives_back`]).
pub(crate) fn take_through_calls(
    index: &ProjectIndex,
    local: &EffectSummary,
    facts: &mut EffectSummary,
    calls: &[RunTarget<'_>],
    on_every_return: bool,
) {
    let own = std::mem::take(&mut facts.lock_facts_mut().acquires);
    let count = own.len() + calls.iter().map(|c| c.acquires().len()).sum::<usize>();
    let mut arrivals = Vec::with_capacity(count);
    arrivals.extend(own.facts().into_iter().map(|held| Arrival {
        name: Cow::Borrowed(held.name),
        call: None,
        hops: held.hop_count(),
        held,
        changed: None,
    }));
    let mut numbers = 0..;
    for of_site in calls.chunk_by(|a, b| std::ptr::eq(a.site, b.site)) {
        let RunTarget { path, site, .. } = of_site[0];
        let returned = on_every_return && site.on_every_return.returned;
        let targets =
            (returned.then(|| index.must_targets(path, site)).flatten()).unwrap_or_default();
        let mut every = every_taken(index, &targets);
        every.retain(|lock, _| !facts.lock_facts().gives_back.contains(&**lock));
        for (call, c) in of_site.iter().zip(&mut numbers) {
            arrivals.extend(call.arrivals((c, index, local), &every));
        }
    }
    // Stable: those of one lock stay in the order of the calls, behind the function's own.
    if !arrivals.is_sorted_by(|a, b| a.name <= b.name) {
        arrivals.sort_by(|a, b| a.name.cmp(&b.name));
    }
    arrivals.dedup_by(|later, first| {
        let same = later.name == first.name;
        same.then(|| first.add(later)).is_some()
    });
    // Share with the callee that holds the most as the function does, and no other name.
    let mut unchanged = vec![0_usize; calls.len()];
    for call in arrivals.iter().filter_map(|a| a.unchanged(calls)) {
        unchanged[call] += 1;
    }
    let held = |name| arrivals.binary_search_by(|a| (*a.name).cmp(name)).is_ok();
    let shared = (0..calls.len())
        .filter(|c| unchanged[*c] > 0 && calls[*c].acquires().names().all(held))
        .max_by_key(|c| (unchanged[*c], Reverse(*c)));
    let rest = (arrivals.iter()).filter(|a| shared.is_none() || a.unchanged(calls) != shared);
    let rest = rest.map(|a| {
        let chain = a.held.chain();
        let chain = match a.call.map(|c| &calls[c]) {
            Some(call) => extend_chain(&call.lead, &chain, call.rewrite),
            None => chain.into_owned(),
        };
        (ObjRef::clone(&a.name), (a.fact().clone(), chain))
    });
    facts.lock_facts_mut().acquires = match shared.map(|c| &calls[c]) {
        Some(call) => Reached::on(rest.collect(), call.lead.clone(), call.acquires().clone()),
        None => Reached::of(rest.collect()),
    };
}
