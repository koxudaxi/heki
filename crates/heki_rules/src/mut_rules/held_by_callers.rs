//! Whether every project call of a function is made holding a thread lock: a function called
//! only so runs holding it ([`every_call_holds`]). `EFF117` asks it for any lock; a lock
//! contract asks it for the lock it names.

use heki_effect::FuncKey;
use heki_effect::guarded::LockKey;
use heki_ir::walk::Budget;
use rustc_hash::{FxHashMap, FxHashSet};

/// How many calls above a function [`every_call_holds`] looks.
pub(crate) const CALLER_DEPTH: usize = 2;

/// A project call of a function, as [`every_call_holds`] reads it.
#[derive(Debug, Clone, Copy)]
pub(crate) struct LockedCall<'k> {
    pub(crate) caller: &'k FuncKey,
    /// Made holding a thread lock (`LockHeld::thread`).
    pub(crate) held: bool,
    /// The named thread locks held at the call, in the caller's names
    /// (`CallSite::held_locks`).
    pub(crate) locks: &'k [LockKey],
    /// The call binds the callee's `self` to the caller's ([`guarded::passes_own_self`]).
    ///
    /// [`guarded::passes_own_self`]: heki_effect::guarded::passes_own_self
    pub(crate) passes_self: bool,
}

/// The lock [`every_call_holds`] asks about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HeldLock<'l> {
    /// Any thread lock.
    Any,
    /// One named lock, in the names of the functions asked about.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "no rule asks for one named lock yet")
    )]
    Named(&'l LockKey),
}

impl<'k> AsRef<LockedCall<'k>> for LockedCall<'k> {
    fn as_ref(&self) -> &Self {
        self
    }
}

impl HeldLock<'_> {
    /// Whether `call` holds the lock, or, when its caller runs holding it (`caller_holds`),
    /// passes it on to the callee: a lock of `self` only through a call passing the caller's
    /// `self`.
    fn held_by(self, call: &LockedCall<'_>, caller_holds: impl FnOnce() -> bool) -> bool {
        match self {
            Self::Any => call.held || caller_holds(),
            Self::Named(lock) => match lock.across_call(call.passes_self) {
                LockKey::Unnamed => false,
                lock => call.locks.contains(&lock) || caller_holds(),
            },
        }
    }
}

/// The functions with project calls, outside `entries`, every call of which holds `lock`
/// (`callers`: the calls of each function), looking at most [`CALLER_DEPTH`] calls above: each
/// call holds it, or is made in a function answering so one call further up. A function of
/// `entries` (a thread entry) runs holding nothing of its callers'. The depth grows by one with
/// each call up, so the answers are found one depth at a time from the deepest, a step per call
/// and depth.
pub(crate) fn every_call_holds<'k, C: AsRef<LockedCall<'k>>>(
    callers: &FxHashMap<&'k FuncKey, Vec<C>>,
    entries: &FxHashSet<&'k FuncKey>,
    lock: HeldLock<'_>,
    steps: &Budget,
) -> FxHashSet<&'k FuncKey> {
    // At the depth past the last one looked at, no function answers.
    let mut above: FxHashSet<&'k FuncKey> = FxHashSet::default();
    for _ in 0..CALLER_DEPTH {
        let call_holds = |call: &C| {
            steps.take(1);
            let call = call.as_ref();
            lock.held_by(call, || above.contains(call.caller))
        };
        above = (callers.iter())
            .filter(|(f, calls)| !entries.contains(*f) && calls.iter().all(call_holds))
            .map(|(f, _)| *f)
            .collect();
    }
    above
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(qualname: &str) -> FuncKey {
        FuncKey {
            module: "m".to_owned(),
            qualname: qualname.to_owned(),
        }
    }

    /// `C.helper` called by `C.outer` on its own `self`, holding what `inner` names, and `C.outer`
    /// called by `C.top` holding what `outer` names; `C.other` calls `C.helper` on another
    /// instance holding `self._lock` and the global.
    fn holding<'a>(
        keys: &'a [FuncKey; 4],
        inner: &'a [LockKey],
        outer: &'a [LockKey],
        other: Option<&'a [LockKey]>,
    ) -> Vec<String> {
        let [helper, outer_key, top, other_key] = keys;
        let call = |caller, locks: &'a [LockKey], passes_self| LockedCall {
            caller,
            held: !locks.is_empty(),
            locks,
            passes_self,
        };
        let mut helper_calls = vec![call(outer_key, inner, true)];
        helper_calls.extend(other.map(|other| call(other_key, other, false)));
        let callers: FxHashMap<&FuncKey, Vec<LockedCall<'_>>> = FxHashMap::from_iter([
            (helper, helper_calls),
            (outer_key, vec![call(top, outer, true)]),
        ]);
        let steps = Budget::unmetered("heki_rules::mut_rules::held_by_callers::tests");
        let lock = LockKey::SelfAttr("_lock".to_owned());
        let global = LockKey::Global("m._LOCK".to_owned());
        let unnamed = LockKey::Unnamed;
        let queries = [
            ("any", HeldLock::Any),
            ("self._lock", HeldLock::Named(&lock)),
            ("m._LOCK", HeldLock::Named(&global)),
            ("unnamed", HeldLock::Named(&unnamed)),
        ];
        let entries = FxHashSet::default();
        let mut out = Vec::new();
        for (name, query) in queries {
            let mut held: Vec<&str> = every_call_holds(&callers, &entries, query, &steps)
                .into_iter()
                .map(|f| f.qualname.as_str())
                .collect();
            held.sort_unstable();
            out.push(format!("{name}: {}", held.join(" ")));
        }
        out
    }

    #[test]
    fn a_named_lock_passes_up_only_along_calls_holding_it_or_passing_self() {
        let keys = [
            key("C.helper"),
            key("C.outer"),
            key("C.top"),
            key("C.other"),
        ];
        let lock = LockKey::SelfAttr("_lock".to_owned());
        let global = LockKey::Global("m._LOCK".to_owned());
        let other_lock = LockKey::SelfAttr("_other".to_owned());
        // The helper's caller holds the lock itself.
        assert_eq!(
            holding(&keys, std::slice::from_ref(&lock), &[], None),
            [
                "any: C.helper",
                "self._lock: C.helper",
                "m._LOCK: ",
                "unnamed: "
            ]
        );
        // Its caller runs holding it: every call of the caller holds it.
        assert_eq!(
            holding(&keys, &[], &[lock.clone(), global.clone()], None),
            [
                "any: C.helper C.outer",
                "self._lock: C.helper C.outer",
                "m._LOCK: C.helper C.outer",
                "unnamed: "
            ]
        );
        // Another lock is not the lock asked about.
        assert_eq!(
            holding(&keys, std::slice::from_ref(&other_lock), &[], None),
            ["any: C.helper", "self._lock: ", "m._LOCK: ", "unnamed: "]
        );
        // A call on another instance holds the global for the helper, not the lock of its `self`.
        assert_eq!(
            holding(
                &keys,
                &[lock.clone(), global.clone()],
                &[],
                Some(&[lock.clone(), global.clone()])
            ),
            [
                "any: C.helper",
                "self._lock: ",
                "m._LOCK: C.helper",
                "unnamed: "
            ]
        );
    }
}
