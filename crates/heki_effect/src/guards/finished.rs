//! Waiting on what is known to be done returns at once ([`LocalGuards::finished_at`]): a future
//! under `if f.done():`, or once `await asyncio.wrap_future(f)` has returned, and a child process
//! under `if p.poll() is not None:`. The catalog says which calls wait, on a future or on a
//! process, and which awaits finish a future.

use super::{Facts, GuardInputs, LocalGuards, fact};
use crate::resolver::Val;
use heki_ir::{BlockId, InstKind, VarId};
use heki_kb::WaitedOn;

/// What a done fact is about: a value (through copies), or an attribute of one that the
/// function never assigns (`self._future`, read again for every use).
pub(super) type DoneKey = (WaitedOn, VarId, Option<String>);

fn done_key(cx: &GuardInputs<'_, '_>, on: WaitedOn, v: VarId) -> DoneKey {
    let v = cx.shape.copy_root(v);
    match cx.def(v) {
        Some(InstKind::AttrLoad { obj, attr, .. }) if !cx.stored_attrs.contains(&attr.as_str()) => {
            (on, cx.shape.copy_root(*obj), Some(attr.clone()))
        }
        _ => (on, v, None),
    }
}

/// The future an `await` sees finish: awaiting the result of a catalog call that completes
/// only once the future it is handed is done (`EcosystemEntry::done_when_awaited`,
/// `await asyncio.wrap_future(f)`), through copies.
pub(super) fn finished_by(cx: &GuardInputs<'_, '_>, kind: &InstKind) -> Option<DoneKey> {
    let InstKind::Await { value, .. } = kind else {
        return None;
    };
    // `wrap_future(f)`, or `asyncio.wrap_future(f)` on the module.
    let (symbol, args, star_from) = match cx.def(cx.shape.copy_root(*value))? {
        InstKind::Call {
            callee_var: Some(callee),
            args,
            star_from,
            ..
        } => match cx.types.get(callee)? {
            Val::Ref(symbol) => (symbol.clone(), args, star_from),
            _ => return None,
        },
        InstKind::MethodCall {
            recv,
            method,
            args,
            star_from,
            ..
        } => match cx.types.get(recv)? {
            Val::Ref(module) => (format!("{module}.{method}"), args, star_from),
            _ => return None,
        },
        _ => return None,
    };
    let k = cx.project.catalog(cx.kb, &symbol)?.done_when_awaited?;
    if star_from.is_some_and(|s| s <= k) {
        return None;
    }
    Some(done_key(cx, WaitedOn::Future, *args.get(usize::from(k))?))
}

/// The child process whose exit code `v` is, or `None` while it runs: `p.poll()` or
/// `p.returncode`, through copies. An exit code once given stays, so where a value read earlier
/// was one, the process is done.
fn process_of_exit_code(cx: &GuardInputs<'_, '_>, v: VarId) -> Option<DoneKey> {
    let process = match cx.def(cx.shape.copy_root(v))? {
        InstKind::MethodCall { recv, method, .. } if method == "poll" => *recv,
        InstKind::AttrLoad { obj, attr, .. } if attr == "returncode" => *obj,
        _ => return None,
    };
    Some(done_key(cx, WaitedOn::Process, process))
}

impl Facts<'_, '_, '_> {
    /// The future or process `v` tells about, and the truthiness of `v` that shows it done:
    /// `f.done()`, an exit code, or a comparison of one with `None`.
    pub(super) fn done_test(&self, v: VarId) -> Option<(DoneKey, bool)> {
        let cx = self.cx;
        match cx.def(v)? {
            InstKind::MethodCall {
                recv,
                method,
                args,
                kwargs,
                ..
            } if method == "done" && args.is_empty() && kwargs.is_empty() => {
                Some((done_key(cx, WaitedOn::Future, *recv), true))
            }
            InstKind::Compare { .. } => {
                let (code, _, is_none) = self.tested(v)?;
                Some((process_of_exit_code(cx, code)?, !is_none))
            }
            // The exit code `0` is false as `None` is: a false one tells nothing.
            _ => Some((process_of_exit_code(cx, v)?, true)),
        }
    }
}

impl LocalGuards {
    /// Whether `recv`, a future or a process by `on`, is known done before instruction `index`
    /// of block `bb`: on every path there, a test showed it done or an `await` saw it finish.
    pub(crate) fn finished_at(
        &self,
        cx: &GuardInputs<'_, '_>,
        (bb, index): (BlockId, usize),
        on: WaitedOn,
        recv: VarId,
    ) -> bool {
        let key = done_key(cx, on, recv);
        let facts = self.facts.get_or_init(|| Facts::run(cx, self.classes(cx)));
        let earlier_here = facts
            .awaited
            .get(&(key.clone(), bb))
            .is_some_and(|&first| first < index);
        earlier_here
            || facts.futures.get(&key).is_some_and(|&atom| {
                facts
                    .finished
                    .get(bb.0 as usize)
                    .is_some_and(|set| set & fact(atom, true) != 0)
            })
    }
}
