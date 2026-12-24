//! Whether a change is announced after a point of a function, by the function itself or by the
//! calls it makes ([`CoveredAfter`]).

use super::{After, Announces, Asked, CallFlow, FlowWrite, FuncFlow, Point, Unannounced};
use super::{body_runs_at, handled::Taken};
use crate::{CallSite, Facts, ProjectIndex};
use heki_ast::Place;
use heki_ir::walk::{Budget, Join, Sparse, fixpoint};
use rustc_hash::FxHashMap;
use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

/// A definition of a function whose flow is followed.
#[derive(Clone, Copy)]
pub(super) struct Owner<'i> {
    pub path: &'i Path,
    pub flow: &'i FuncFlow,
}

/// Answers kept by question.
type Kept<K, V> = RefCell<FxHashMap<K, V>>;

/// The contracts announced after points of the project's functions. What the call sites from one
/// on announce does not depend on the point the chain is entered from, so it is kept per site
/// while the summaries it reads stay the same: for the propagation of one function, or one check
/// of the rules.
pub struct CoveredAfter<'i> {
    index: &'i ProjectIndex,
    /// By definition, object asked about, and whether its handlers are followed.
    resolved: Kept<(*const FuncFlow, Asked, bool), Rc<Resolved>>,
    /// By file, call site, object asked about, and contract: [`Self::witness`].
    witnesses: Kept<(&'i Path, u32, Option<Asked>, u64), Option<u32>>,
    steps: Budget,
}

/// A call on the way of every normal path, with its index in the file's `call_sites`.
type Followed<'i> = (u32, &'i CallSite, &'i CallFlow);

/// What each handler of a function announces, handlers its own exceptions reach included.
#[derive(Clone, PartialEq)]
struct Announced(Vec<u64>);

impl Join for Announced {
    fn join(&mut self, other: &Self) -> bool {
        let before = self.0.clone();
        for (mine, theirs) in self.0.iter_mut().zip(&other.0) {
            *mine &= theirs;
        }
        self.0 != before
    }

    fn weight(&self) -> usize {
        self.0.len()
    }
}

/// The handlers of a function, resolved for one object asked about.
struct Resolved {
    announced: Vec<u64>,
    /// By call site: the contracts announced from it on.
    from: Kept<u32, u64>,
}

impl Resolved {
    fn of(announced: Announced) -> Self {
        Self {
            announced: announced.0,
            from: RefCell::default(),
        }
    }
}

impl<'i> CoveredAfter<'i> {
    pub fn new(index: &'i ProjectIndex) -> Self {
        Self {
            index,
            resolved: RefCell::default(),
            witnesses: RefCell::default(),
            steps: Budget::unmetered("invalidation::CoveredAfter"),
        }
    }

    /// The contracts of `mask` announced of the object the write `w` of `owner` writes: by the
    /// function's own invalidator calls on every normal path, or by a project call on every such
    /// path whose callees announce them on every path of their own (`must_invalidate`): every
    /// function the call may run, an abstract method aside. A different helper in each branch is
    /// not combined. A helper announcing the change of some object counts where the call hands it
    /// the written one. A handler an exception after the write may reach announces them too.
    pub(super) fn after_write(&self, owner: Owner<'i>, w: &FlowWrite, mask: u64) -> u64 {
        self.after(owner, &w.point, w.asked(), true) & mask
    }

    /// The contracts of `mask` announced after the call at `site` of `path` of the object the
    /// callee knows by its parameters `params` (bits, 0 when it is none of them): of one of the
    /// objects the call binds to them.
    pub fn after_call(&self, path: &'i Path, site: &'i CallSite, params: u64, mask: u64) -> u64 {
        self.caller(path, site).map_or(0, |(owner, call)| {
            let asked = call.asked(params).into_iter();
            let announced = asked.map(|asked| self.after(owner, &call.point, asked, true));
            announced.fold(0, |all, announced| all | announced) & mask
        })
    }

    /// The definition that makes the call at `site` of `path`, if a contract is configured.
    pub(super) fn caller(
        &self,
        path: &'i Path,
        site: &'i CallSite,
    ) -> Option<(Owner<'i>, &'i CallFlow)> {
        let call = site.flow.as_deref()?;
        let flows = self.index.files[path].flows.get(&site.caller)?;
        let flow = flows.get(usize::try_from(call.definition).ok()?)?;
        Some((Owner { path, flow }, call))
    }

    /// The contracts announced after `point` of the object asked about on every path to a normal
    /// return: with `handled`, also on those past a handler of the function.
    pub(super) fn after(
        &self,
        owner: Owner<'i>,
        point: &Point,
        asked: Asked,
        handled: bool,
    ) -> u64 {
        self.past(owner, point, asked, &self.resolved(owner, asked, handled))
    }

    /// [`Self::after`], by what the handlers announce.
    fn past(&self, owner: Owner<'i>, point: &Point, asked: Asked, handlers: &Resolved) -> u64 {
        let from = |site| self.from(owner, site, asked, handlers);
        let later = point.next_call.map_or(0, from);
        self.joined(owner, point, asked, handlers, later)
    }

    /// The contracts announced after `point` where those of `later` are from its next call on.
    fn joined(
        &self,
        owner: Owner<'i>,
        point: &Point,
        asked: Asked,
        handlers: &Resolved,
        later: u64,
    ) -> u64 {
        let After { announced, taken } = owner.flow.after(point, asked);
        // What the function announces itself after the next call too holds where it does there.
        let next = (point.next_call).and_then(|i| self.call(owner.path, i));
        let past_next = next.map_or(0, |(_, _, call)| {
            owner.flow.after(&call.point, asked).announced
        });
        (announced & !(taken.before_call() & past_next) | later) & !taken.lost(&handlers.announced)
    }

    /// What the calls from `site` on announce of the object asked about.
    fn from(&self, owner: Owner<'i>, site: u32, asked: Asked, handlers: &Resolved) -> u64 {
        let answer = |i| handlers.from.borrow().get(&i).copied();
        let (chain, answered) = self.unanswered(owner.path, site, answer);
        let mut later = answered.unwrap_or(0);
        for (i, site, call) in chain.into_iter().rev() {
            later = self.announced_at(site, call, owner.flow, asked)
                | self.joined(owner, &call.point, asked, handlers, later);
            handlers.from.borrow_mut().insert(i, later);
        }
        later
    }

    fn call(&self, path: &Path, i: u32) -> Option<Followed<'i>> {
        let site = self.index.files[path]
            .call_sites
            .get(usize::try_from(i).ok()?)?;
        Some((i, site, site.flow.as_deref()?))
    }

    /// The calls from `site` on that every normal path runs, in order, up to the first with an
    /// `answer`, and that answer.
    fn unanswered<T>(
        &self,
        path: &Path,
        site: u32,
        answer: impl Fn(u32) -> Option<T>,
    ) -> (Vec<Followed<'i>>, Option<T>) {
        let mut chain = Vec::new();
        let mut next = Some(site);
        // `next_call` follows the post-dominator tree, so the chain is finite; the bound only
        // guards an index from another version of the file.
        for _ in 0..self.index.files[path].call_sites.len() {
            let Some(call) = next.and_then(|i| self.call(path, i)) else {
                break;
            };
            if let Some(known) = answer(call.0) {
                return (chain, Some(known));
            }
            self.steps.take(1);
            next = call.2.point.next_call;
            chain.push(call);
        }
        (chain, None)
    }

    /// The contracts every function the call at `site` may run announces on every path, of the
    /// object asked about. Only a body that runs at its call is known to run to its end: a
    /// generator may be iterated in part. A nested function may know the object by itself, as a
    /// variable of the function around it.
    fn announced_at(&self, site: &CallSite, call: &CallFlow, flow: &FuncFlow, asked: Asked) -> u64 {
        let handed = match asked {
            Asked::Some => true,
            Asked::Every => false,
            Asked::Object(k) => flow.objects[usize::from(k)].shared || call.holds & 1u16 << k != 0,
        };
        // An exception the callee handled is lost on a caller that drops the result.
        let told = usize::from(call.dropped);
        let of_each = site.project_callees().iter().filter_map(|bc| {
            let callee = self.index.summary(&bc.callee);
            if callee.is_some_and(|cs| cs.is_abstract()) {
                return None;
            }
            let runs = callee.filter(|cs| {
                body_runs_at(self.index, site, cs).is_some_and(|d| d.from == Facts::Body)
            });
            let Announces { some, every } =
                runs.map_or_else(Default::default, |cs| cs.must_invalidate[told]);
            let nested = asked != Asked::Every && bc.callee.qualname.contains("<locals>");
            Some(if handed || nested { some } else { every })
        });
        of_each.reduce(|a, b| a & b).unwrap_or(0)
    }

    fn resolved(&self, owner: Owner<'i>, asked: Asked, handled: bool) -> Rc<Resolved> {
        let handlers = &owner.flow.handlers;
        let handled = handled && !handlers.is_empty();
        let key = (std::ptr::from_ref(owner.flow), asked, handled);
        if let Some(known) = self.resolved.borrow().get(&key) {
            return Rc::clone(known);
        }
        let every = || Announced(vec![u64::MAX; handlers.len()]);
        // One fact for them all: each pass reads what the calls after them announce once.
        let spec = Sparse {
            nodes: 1,
            readers: &|_, out| out.push(0),
            max_visits: 2 + 64 * u32::try_from(handlers.len()).unwrap_or(u32::MAX / 64),
        };
        let solved = handled.then(|| {
            let solved = fixpoint(&self.steps, spec, |_, facts| {
                let known = Resolved::of(facts.get(0).cloned().unwrap_or_else(every));
                let announced = handlers
                    .iter()
                    .map(|h| self.past(owner, &h.point, asked, &known));
                Some(Announced(announced.collect()))
            });
            solved.map(|facts| facts.get(0).cloned()).open_means(None)
        });
        let resolved = Rc::new(Resolved::of(solved.flatten().unwrap_or_else(every)));
        self.resolved.borrow_mut().insert(key, Rc::clone(&resolved));
        resolved
    }

    /// Why the change `contract` (a bit) goes unannounced after `point` for each of the objects
    /// `asked`, when a call after it announces it: that of another object, or one an exception
    /// skips.
    pub(super) fn why(
        &self,
        owner: Owner<'i>,
        mut point: &'i Point,
        asked: &[Asked],
        contract: u64,
    ) -> Option<Unannounced> {
        let announces =
            |point: &Point, asked| self.after(owner, point, asked, false) & contract != 0;
        let Some(&asked) = asked.iter().find(|asked| announces(point, **asked)) else {
            let (_, site, _) =
                self.call(owner.path, self.witness(owner, point, None, contract)?)?;
            let callee = &site.project_callees().first()?.callee;
            return Some(Unannounced::OnAnother(callee.qualname.as_str().into()));
        };
        let mut handler = None;
        // A handler on the way (`except E: raise`, a `finally`) hands the exception to the next.
        for _ in &owner.flow.handlers {
            let witness = || self.witness(owner, point, Some(asked), contract);
            let Some(next) = announces(point, asked).then(witness).flatten() else {
                break;
            };
            let next = &owner.flow.handlers[usize::try_from(next).ok()?];
            handler = Some(next.span);
            point = &next.point;
        }
        Some(Unannounced::Handled(Place::new(owner.path, handler?)))
    }

    /// The first call after `point` that announces `contract` of some object; with an object
    /// asked about, the first handler that does not announce it and that an exception after
    /// `point` reaches with it unannounced.
    fn witness(
        &self,
        owner: Owner<'i>,
        point: &Point,
        asked: Option<Asked>,
        contract: u64,
    ) -> Option<u32> {
        let handlers = asked.map(|asked| (asked, self.resolved(owner, asked, true)));
        let silent = |point: &Point| {
            let (asked, handlers) = handlers.as_ref()?;
            let taken: &Taken = &owner.flow.after(point, *asked).taken;
            taken.handlers_of(contract).find(|h| {
                let announced = handlers.announced.get(*h as usize);
                announced.is_some_and(|announced| announced & contract == 0)
            })
        };
        silent(point).or_else(|| {
            let key = |i| (owner.path, i, asked, contract);
            let answer = |i| self.witnesses.borrow().get(&key(i)).copied();
            let (chain, answered) = self.unanswered(owner.path, point.next_call?, answer);
            let mut found = answered.flatten();
            for (i, site, call) in chain.into_iter().rev() {
                let announced =
                    || call.announces | self.announced_at(site, call, owner.flow, Asked::Some);
                found = if asked.is_none() && announced() & contract != 0 {
                    Some(i)
                } else {
                    silent(&call.point).or(found)
                };
                self.witnesses.borrow_mut().insert(key(i), found);
            }
            found
        })
    }
}
