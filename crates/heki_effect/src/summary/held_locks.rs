//! The thread locks a function holds at its accesses of shared state
//! ([`crate::EffectSummary::guarded`]).

use super::Extractor;
use crate::ArgOrigin;
use crate::guarded::origin::Origins;
use crate::guarded::{self, LockPoints, LockedAccess};
use heki_ast::Span;
use heki_ir::{InstKind, VarId};
use rustc_hash::FxHashSet;
use std::collections::BTreeMap;
use std::collections::btree_map::Entry;

impl<'f> Extractor<'f> {
    /// The thread locks the function holds, by its own acquisitions and releases: the facts of
    /// its callees are not known yet ([`LockPoints::of`]).
    pub(super) fn thread_lock_points(&self) -> &LockPoints {
        self.thread_locks.get_or_init(|| {
            LockPoints::of(&self.origins(), &self.live, self.contracts, &|_, _, _| {
                Vec::new()
            })
        })
    }

    /// What tells the objects the function's variables hold apart.
    pub(super) fn origins(&self) -> Origins<'_, 'f, 'f> {
        let bound = &self.rebound_names;
        Origins::new(self.cx, self.shape, &self.types, &self.same_objects, bound)
    }

    /// `EFF117`: the thread locks the function returns holding, its writes of shared state made
    /// holding a named one, the attributes it binds through `self`, and what can run before each
    /// of its calls with project callees.
    pub(super) fn guarded_facts(&mut self) {
        let thread_starts = self.calls_after();
        let returns_alive = guarded::returns_alive(self.cx, self.shape, &self.types, &self.live);
        let self_stores = self.self_stores();
        let conditions = guarded::condition_bindings(self.cx, self.shape, &self.types);
        let points = self.thread_lock_points();
        let mut locked_writes: BTreeMap<_, guarded::LockedWrite> = BTreeMap::new();
        if !points.is_empty() {
            for w in guarded::state_writes(self.cx, self.shape, &self.types, &self.live) {
                let locks = points.named_at(w.at.0, w.at.1);
                match locked_writes.entry((w.span, w.state.clone(), w.kind, w.written.clone())) {
                    Entry::Vacant(first) => {
                        first.insert(guarded::LockedWrite {
                            state: w.state,
                            locks,
                            kind: w.kind,
                            written: w.written,
                            span: w.span,
                        });
                    }
                    // Another copy of the write, in a `finally` body.
                    Entry::Occupied(mut same) => {
                        same.get_mut().locks.retain(|lock| locks.contains(lock));
                    }
                }
            }
        }
        locked_writes.retain(|_, w| !w.locks.is_empty());
        let facts = guarded::GuardFacts {
            returns_holding: points.returns_holding().clone(),
            locked_writes: locked_writes.into_values().collect(),
            accesses: self.accesses(points),
            returns_alive,
            self_stores,
            conditions,
            thread_starts,
        };
        if !facts.is_empty() {
            self.summary.guarded = Some(Box::new(facts));
        }
    }

    /// Keep [`crate::RareOrigin::own_locks`] of the arguments of the call at [`Self::pos`], by
    /// the parameter each binds (`bound`).
    pub(super) fn keep_own_locks<'b>(
        &self,
        params: &mut [ArgOrigin],
        bound: impl Iterator<Item = &'b (u8, VarId)>,
    ) {
        let points = self.thread_lock_points();
        let given_back = points.released_entry_at(self.pos.0, self.pos.1);
        if !given_back && !points.holds_at(self.pos.0, self.pos.1) {
            return;
        }
        let origins = self.origins();
        for (p, var) in bound {
            let itself = origins.of(*var).map(|object| (object, None));
            let holder = origins.attribute(*var);
            let holder = holder.map(|(object, attr)| (object, Some(attr)));
            let own = itself
                .into_iter()
                .chain(holder)
                .flat_map(|(object, field)| {
                    let locks = points.own_at(self.pos, Some(&object)).into_iter();
                    locks.map(move |lock| (field.clone(), lock))
                });
            params[usize::from(*p)].change_rare(|r| {
                r.own_locks = own.collect();
                r.lock_given_back = given_back;
            });
        }
    }

    /// Whether a contract with `guarded-by` may judge a read of `attr`.
    pub(super) fn reads_guarded(&self, attr: &str) -> bool {
        self.opt_in.guarded && self.contracts.is_some_and(|c| c.guarded_read(attr))
    }

    /// Keep the access at `span` of `object`, made at [`Self::pos`], where a contract may judge
    /// it (`judged`).
    pub(super) fn keep_access(&mut self, judged: bool, span: Span, object: Option<VarId>) {
        if judged {
            self.accessed_at.push((span, self.pos, object));
        }
    }

    /// [`guarded::GuardFacts::self_stores`] of a method.
    fn self_stores(&self) -> BTreeMap<String, guarded::SelfBinding> {
        let mut out: BTreeMap<String, guarded::SelfBinding> = BTreeMap::new();
        if self.self_vars.is_empty() {
            return out;
        }
        let callees = self.callees_by_result();
        for inst in self.f.blocks.iter().flat_map(|b| &b.insts) {
            if let InstKind::AttrStore { obj, attr, value } = &inst.kind
                && self.self_vars.contains(obj)
            {
                let binding = self.self_binding(*value, &callees);
                let weakest = out.entry(attr.clone()).or_insert(binding);
                *weakest = (*weakest).min(binding);
            }
        }
        out
    }

    /// [`guarded::GuardFacts::accesses`].
    fn accesses(&self, points: &LockPoints) -> Vec<LockedAccess> {
        let last_name = |name: &str| name.rsplit(['.', ':']).next().unwrap_or(name).to_owned();
        let named: FxHashSet<Span> = (self.external.iter())
            .filter(|a| a.kind.reads())
            .filter(|a| (self.contracts).is_some_and(|c| c.guarded_read(&last_name(&a.name))))
            .map(|a| a.span)
            .collect();
        let blocks = self.f.blocks.iter().filter(|_| !named.is_empty());
        let insts = blocks.flat_map(|bb| {
            let at = move |(i, inst): (usize, &heki_ir::Inst)| (inst.span, (bb.id, i), None);
            bb.insts.iter().enumerate().map(at)
        });
        let of_modules = insts.filter(|(span, ..)| named.contains(span));
        let origins = self.origins();
        let mut out: BTreeMap<Span, LockedAccess> = BTreeMap::new();
        for (span, at, var) in self.accessed_at.iter().copied().chain(of_modules) {
            let object = var.and_then(|v| origins.of(v));
            let here = LockedAccess {
                span,
                locks: points.named_at(at.0, at.1),
                own: points.own_at(at, object.as_ref()),
                param: (object.and_then(|o| o.param(self.shape)))
                    .filter(|_| !points.released_entry_at(at.0, at.1)),
            };
            match out.entry(span) {
                Entry::Vacant(first) => {
                    first.insert(here);
                }
                Entry::Occupied(mut same) => same.get_mut().meet(&here),
            }
        }
        (out.into_values())
            .filter(|a| !a.locks.is_empty() || !a.own.is_empty() || a.param.is_some())
            .collect()
    }
}
