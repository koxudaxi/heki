//! What a call makes or hands a library that runs later: a coroutine, a lazy iterator, a
//! function the library keeps.

use super::{Call, Extractor, run_on_worker};
use crate::CallSite;
use crate::resolver::{Callee, FunctionDecl, Val};
use heki_ir::walk::{Answer, Visit, reach};
use heki_ir::{InstKind, VarId};
use heki_kb::{OffloadsTo, RunsOn};

/// A callable a library call runs, now or after it returns ([`Extractor::kept_callables`]).
#[derive(Debug, Clone)]
pub(super) struct Kept {
    pub callable: VarId,
    /// The arguments the library calls it with.
    pub args: Vec<VarId>,
    pub kwargs: Vec<(Option<String>, VarId)>,
    /// The position heki does not know the arguments from, `None` when those are all.
    pub star_from: Option<u8>,
    /// Whether the library awaits the coroutine the callable returns.
    pub awaited: bool,
    /// Where another thread or process runs the callable.
    pub party: Option<OffloadsTo>,
    /// The object the call returns runs the callable, once something starts it.
    pub unstarted: bool,
}

impl Kept {
    /// The callable the argument at `arg` of `call` holds, run with the arguments past it when
    /// the call `hands_on` those, and with others heki does not see when it does not.
    pub(super) fn new((arg, value): (Option<u8>, VarId), call: &Call<'_>, hands_on: bool) -> Self {
        let first = arg.filter(|_| hands_on);
        let first = first.map_or(call.args.len(), |i| usize::from(i) + 1);
        let known = call.star_from.map_or(call.args.len(), usize::from);
        let args = call.args.get(first..known).unwrap_or_default().to_vec();
        let kwargs = if hands_on { call.kwargs } else { &[] };
        Self {
            callable: value,
            star_from: (!hands_on || call.star_from.is_some()).then_some(args.len() as u8),
            args,
            kwargs: kwargs.to_vec(),
            awaited: false,
            party: None,
            unstarted: false,
        }
    }
}

/// Put the `sites` kept beside the others, made for one call, where `worker` makes that call, if
/// it does; with `never_runs`, nothing makes it.
pub(super) fn run_beside(sites: &mut [CallSite], worker: Option<OffloadsTo>, never_runs: bool) {
    for site in sites {
        let never_runs = never_runs || site.never_runs;
        match worker {
            Some(target) => run_on_worker(std::slice::from_mut(site), target, never_runs),
            None => site.never_runs = never_runs,
        }
    }
}

impl Extractor<'_> {
    /// The callable the library call `call` of `symbol` keeps to call later: in the thread or
    /// process object it makes (`threading.Thread(target=f)`), or on the event loop, at the exit
    /// or at a signal (`loop.call_soon(f)`, `group.start_soon(f)`).
    pub(super) fn kept_callable(&self, symbol: &str, call: &Call<'_>) -> Option<Kept> {
        let kb = self.cx.kb;
        let passed = |arg, param: &Option<String>| call.passed().var((arg, param.as_deref()));
        if let Some(row) = kb.calls_unawaited.get(symbol) {
            let callable = passed(row.arg, &row.param)?;
            let Some(on) = row.runs_on else {
                // A function that tests something is called once per item of the arguments.
                return Some(Kept::new((row.arg, callable), call, !row.tests_result));
            };
            let party = match on {
                RunsOn::Thread => OffloadsTo::Thread,
                RunsOn::Process | RunsOn::ForkChild => OffloadsTo::Process,
            };
            return Some(self.in_party_object(symbol, call, (callable, party)));
        }
        // What a coroutine or a future does counts where it is made.
        let row = kb.starts(symbol).filter(|row| !row.takes_coroutine)?;
        let target = row.target.as_ref()?;
        let callable = passed(target.arg, &target.param)?;
        Some(Kept {
            awaited: true,
            ..Kept::new((target.arg, callable), call, true)
        })
    }

    /// The callable a thread or process object runs, with what its `args` and `kwargs` hold:
    /// `Thread(group, target, name, args, kwargs)`, `Timer(interval, function, args, kwargs)`.
    fn in_party_object(
        &self,
        symbol: &str,
        call: &Call<'_>,
        (callable, party): (VarId, OffloadsTo),
    ) -> Kept {
        let at = if symbol == "threading.Timer" { 2 } else { 3 };
        let passed = |i: u8, name| call.passed().var((Some(at + i), Some(name)));
        let args = passed(0, "args");
        let elements = args.and_then(|v| self.display_elements(v));
        Kept {
            callable,
            star_from: (args.is_some() && elements.is_none()).then_some(0),
            args: elements.unwrap_or_default().to_vec(),
            kwargs: passed(1, "kwargs").map_or_else(Vec::new, |v| {
                self.display_entries(v).unwrap_or_else(|| vec![(None, v)])
            }),
            awaited: false,
            party: Some(party),
            unstarted: true,
        }
    }

    /// Whether nothing runs the coroutine, the worker or the lazy iterator `dst` holds: it is
    /// not awaited where it is made, and only copies read it. One the function returns runs, for
    /// whoever gets it.
    pub(super) fn never_runs(&self, dst: Option<VarId>, is_awaited: bool) -> bool {
        !is_awaited
            && !self.any_copy(dst, |v| {
                let mut uses = self.uses.get(&v).into_iter().flatten();
                self.flow_uses().contains(&v) || uses.any(|u| !matches!(u, InstKind::Copy { .. }))
            })
    }

    /// Whether calling the project callees of `site` runs no body of theirs, only makes the
    /// object that does: each `kind` holds of.
    pub(super) fn only_makes(&self, site: &CallSite, kind: fn(&FunctionDecl) -> bool) -> bool {
        let callees = site.project_callees();
        !callees.is_empty()
            && (callees.iter())
                .all(|bc| (self.cx.project.function_decl(&bc.callee)).is_some_and(kind))
    }

    /// Whether `found` is true of a variable among `held` and the copies of them, or may be past
    /// the function's budget.
    fn any_copy(
        &self,
        held: impl IntoIterator<Item = VarId>,
        mut found: impl FnMut(VarId) -> bool,
    ) -> bool {
        let copies = |v: VarId, next: &mut Vec<VarId>| {
            let uses = self.uses.get(&v).into_iter().flatten();
            next.extend(uses.filter_map(|u| match u {
                InstKind::Copy { dst, .. } => Some(*dst),
                _ => None,
            }));
        };
        let visit = |v| match found(v) {
            true => Visit::Stop(()),
            false => Visit::Expand,
        };
        !matches!(
            reach(&self.walk_budget, held, copies, visit),
            Answer::Known(None)
        )
    }

    /// The library function whoever gets the object `call` returns may run with it, when the
    /// function hands the object on: the one iterating it (`Path.glob`, a query), or starting
    /// the thread or process it is, unless the function starts that itself.
    pub(super) fn run_elsewhere(&self, call: &Call<'_>) -> Option<String> {
        let dst = call.dst.filter(|_| self.opt_in.callbacks)?;
        let Val::Inst(class, _) = self.val(dst)?.closed() else {
            return None;
        };
        let iterates = Some(format!("{class}.__iter__")).filter(|s| self.cx.catalog(s).is_some());
        let starts = || {
            let start = format!("{class}.start");
            let started = |v| {
                let mut uses = self.uses.get(&v).into_iter().flatten();
                uses.any(|u| matches!(u, InstKind::MethodCall { recv, method, .. } if *recv == v && method == "start"))
            };
            (self.cx.kb.starts(&start).is_some() && !self.any_copy([dst], started)).then_some(start)
        };
        iterates.or_else(starts).filter(|_| self.hands_on(dst))
    }

    /// Whether a function of the project, one heki does not know, a caller, or an object gets
    /// what `dst` holds.
    fn hands_on(&self, dst: VarId) -> bool {
        self.any_copy([dst], |v| {
            let mut uses = self.uses.get(&v).into_iter().flatten();
            self.flow_uses().contains(&v)
                || uses.any(|u| match u {
                    InstKind::Call { args, kwargs, .. }
                    | InstKind::MethodCall { args, kwargs, .. } => {
                        (args.contains(&v) || kwargs.iter().any(|(_, a)| *a == v))
                            && !matches!(self.callee_of(u), Callee::External(_))
                    }
                    InstKind::AttrStore { .. }
                    | InstKind::SubscriptStore { .. }
                    | InstKind::StoreGlobal { .. }
                    | InstKind::StoreDeref { .. }
                    | InstKind::AllocBuiltin { .. }
                    | InstKind::DictLiteral { .. }
                    | InstKind::Yield { .. } => true,
                    _ => false,
                })
        })
    }

    /// Keep the sites `add` makes beside the others ([`crate::OptInTables::callbacks`]), and
    /// record nothing of them for the rules that read the others: no event of the body, no object
    /// an argument hands over, no shared state, no wait.
    pub(super) fn apart<T>(&mut self, add: impl FnOnce(&mut Self) -> T) {
        let first = self.sites.len();
        let events = self.events.take();
        let caught = self.summary.caught_self_calls.take();
        let ownership = std::mem::take(&mut self.ownership);
        let opt_in = self.opt_in;
        let beside = std::mem::replace(&mut self.beside, true);
        self.opt_in.waits = false;
        self.opt_in.shared_state = false;
        add(self);
        self.events = events;
        self.summary.caught_self_calls = caught;
        self.ownership = ownership;
        self.opt_in = opt_in;
        self.beside = beside;
        self.callbacks.extend(self.sites.drain(first..));
    }
}
