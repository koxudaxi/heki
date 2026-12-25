//! What the call of a test says about code outside the test modules. An `allowed-*` list that
//! names the tests (`<tests>`, or a pattern) allows the accesses the tests make. The program
//! runs without its tests, so its own functions are judged by the callers they have there.

use super::{Allowance, Caller};
use heki_effect::{Asker, FuncKey, ProjectDecls};

/// Whether `caller` is code of a test module and `callee` is not.
pub(super) fn is_tested_by(decls: &ProjectDecls, callee: &FuncKey, caller: &FuncKey) -> bool {
    decls.asker_of(caller) == Asker::Tests && decls.asker_of(callee) == Asker::Production
}

impl Allowance {
    /// Whether the call of `callee` by `caller` counts for how the contract judges `callee`: the
    /// call of a test the contract allows does for test code only. Judged lexically, no caller
    /// allows what a function does, and every call counts.
    pub(super) fn call_counts(
        &self,
        decls: &ProjectDecls,
        callee: &FuncKey,
        caller: &FuncKey,
    ) -> bool {
        self.is_lexical() || !is_tested_by(decls, callee, caller) || !self.names_allowed(caller)
    }

    /// Take the calls that do not count for `judged` ([`Self::call_counts`]) out of `callers`, and
    /// give the functions making them.
    pub(super) fn take_tests<'a>(
        &self,
        decls: &ProjectDecls,
        judged: &FuncKey,
        callers: &mut Vec<Caller<'a>>,
    ) -> Vec<&'a FuncKey> {
        let by_test = |c: &mut Caller<'a>| {
            (std::iter::once(c.caller).chain(c.via)).any(|k| !self.call_counts(decls, judged, k))
        };
        callers.extract_if(.., by_test).map(|c| c.caller).collect()
    }
}
