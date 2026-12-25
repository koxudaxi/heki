//! The calls a contract judges an access by. The program runs without its tests, so what its own
//! code does is judged on the calls made outside the test modules: its reports are those of the
//! project without its tests, whatever a test calls, announces, or holds. What a test does
//! itself, and what a test outside the owners makes the program do, is judged on every call. A
//! walk up the callers is handed one of the two tables ([`Calls`]) and never asks whose call it
//! follows.

use super::guarded_by::HeldLocks;
use super::{Allowance, Delegations, Handover, MatcherKey, Matchers, spellings};
use crate::{CheckContext, SitesByCaller};
use heki_effect::{Asker, FileSummary, FuncKey, ProjectIndex};
use rustc_hash::{FxHashMap, FxHashSet};
use std::borrow::Cow;
use std::cell::OnceCell;
use std::collections::BTreeSet;
use std::sync::Arc;

/// Which calls of the project a [`Calls`] holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Made {
    /// Those made in test modules too.
    Anywhere,
    /// Those the program makes without its tests.
    ByProgram,
}

/// The two tables of calls the contracts of one rule are judged by, each built when a contract
/// first asks it and shared by all of them.
#[derive(Default)]
pub(crate) struct CallViews<'a> {
    anywhere: View<'a>,
    by_program: View<'a>,
    has_tests: OnceCell<bool>,
}

/// One table of calls, with what the walks over it found.
#[derive(Default)]
struct View<'a> {
    sites: OnceCell<Cow<'a, SitesByCaller<'a>>>,
    delegations: Delegations,
    escaping: OnceCell<Arc<FxHashSet<FuncKey>>>,
    locks: OnceCell<HeldLocks<'a>>,
}

impl<'a> CallViews<'a> {
    /// The calls an access in `func` is judged by under `allowance`, each for reports of its own.
    pub(crate) fn judging<'v>(
        &'v self,
        cx: &CheckContext<'a>,
        allowance: &Allowance,
        func: &FuncKey,
    ) -> impl Iterator<Item = Calls<'v, 'a>> {
        let apart = allowance.lets_tests && self.runs_without_tests(cx, func);
        let by_program = apart.then(|| self.calls(cx, Made::ByProgram));
        let every = Calls {
            through_tests: apart,
            ..self.calls(cx, Made::Anywhere)
        };
        let escaping = by_program.unwrap_or(every).made;
        let escaping = (allowance.judges_escaping).then(|| &**self.escaping(cx, escaping));
        (by_program.into_iter().chain([every])).map(move |calls| Calls { escaping, ..calls })
    }

    /// Whether `func` is code of a project with tests that runs without them.
    fn runs_without_tests(&self, cx: &CheckContext<'a>, func: &FuncKey) -> bool {
        let has_tests = || cx.index.files.values().any(|file| is_test_file(cx, file));
        cx.decls.asker_of(func) == Asker::Production && *self.has_tests.get_or_init(has_tests)
    }

    pub(crate) fn calls<'v>(&'v self, cx: &CheckContext<'a>, made: Made) -> Calls<'v, 'a> {
        let view = self.view(made);
        let sites = view.sites.get_or_init(|| match made {
            Made::Anywhere => cx.sites_by_caller(),
            Made::ByProgram => {
                let every = self.calls(cx, Made::Anywhere).sites.iter();
                let kept = every.filter(|(caller, _)| made.are_by(cx, caller));
                Cow::Owned(kept.map(|(caller, of)| (*caller, of.clone())).collect())
            }
        });
        Calls {
            sites,
            made,
            delegations: &view.delegations,
            escaping: None,
            through_tests: false,
        }
    }

    /// The locks held at the calls `made`.
    pub(crate) fn locks(&self, cx: &CheckContext<'a>, made: Made) -> &HeldLocks<'a> {
        let new = || HeldLocks::new(cx, made, Arc::clone(self.escaping(cx, made)));
        self.view(made).locks.get_or_init(new)
    }

    /// The project functions handed on as values: callers heki does not see may run them. What
    /// the tests hand on runs in the tests alone.
    fn escaping(&self, cx: &CheckContext<'a>, made: Made) -> &Arc<FxHashSet<FuncKey>> {
        self.view(made).escaping.get_or_init(|| {
            let handed_on = cx.escaping_functions(|by, function| {
                made.are_by(cx, by) || cx.decls.asker_of(function) == Asker::Tests
            });
            Arc::new(handed_on)
        })
    }

    fn view(&self, made: Made) -> &View<'a> {
        match made {
            Made::Anywhere => &self.anywhere,
            Made::ByProgram => &self.by_program,
        }
    }
}

impl Made {
    /// Whether a call by `caller` is one of them.
    pub(super) fn are_by(self, cx: &CheckContext<'_>, caller: &FuncKey) -> bool {
        self == Self::Anywhere || cx.decls.asker_of(caller) == Asker::Production
    }

    /// The functions making a call of `callee` among them, sorted. A check of one file asks this
    /// of the functions it meets, where [`CallViews`] reads the declarations of every module.
    pub(super) fn callers<'i>(self, cx: &CheckContext<'i>, callee: &FuncKey) -> Vec<&'i FuncKey> {
        let callers = cx.index.reverse_call_graph.get(callee);
        let mut callers: Vec<_> = (callers.into_iter().flatten())
            .filter(|caller| self.are_by(cx, caller))
            .collect();
        callers.sort();
        callers
    }
}

/// The calls one walk up the callers follows.
#[derive(Clone, Copy)]
pub(crate) struct Calls<'v, 'a> {
    pub(crate) sites: &'v SitesByCaller<'a>,
    pub(crate) made: Made,
    delegations: &'v Delegations,
    /// The functions that judge their accesses themselves because code hands them on as values
    /// ([`Allowance::with_callers`]).
    escaping: Option<&'v FxHashSet<FuncKey>>,
    /// Only a path through a test the contract does not allow makes a report: the calls of the
    /// program are judged on their own.
    through_tests: bool,
}

impl Calls<'_, '_> {
    /// Whether a path up to `caller` makes a report of `allowance` for what `caller` is.
    pub(super) fn report_through(
        &self,
        cx: &CheckContext<'_>,
        allowance: &Allowance,
        caller: &FuncKey,
    ) -> bool {
        !self.through_tests
            || cx.decls.asker_of(caller) == Asker::Tests && !allowance.admits(caller)
    }

    /// Whether `func` hands its accesses up to its callers.
    pub(super) fn hand_up(&self, index: &ProjectIndex, func: &FuncKey, handover: Handover) -> bool {
        (self.delegations).delegates(index, self.sites, func, handover)
    }

    /// Whether `func` judges its accesses itself because code hands it on as a value.
    pub(super) fn escapes(&self, func: &FuncKey) -> bool {
        self.escaping.is_some_and(|e| e.contains(func))
    }
}

/// The functions and class bodies of the test modules, by the names an entry of a list finds
/// them by: every contract asks which of them it names, and most name none.
pub(crate) struct TestCode<'a> {
    all: Vec<&'a FuncKey>,
    by_name: FxHashMap<String, Vec<&'a FuncKey>>,
}

impl<'a> TestCode<'a> {
    pub(crate) fn of(cx: &CheckContext<'a>) -> Self {
        let mut all = Vec::new();
        let mut by_name: FxHashMap<String, Vec<_>> = FxHashMap::default();
        let files = cx.index.files.values();
        for file in files.filter(|file| is_test_file(cx, file)) {
            let bodies = file.class_owners().iter().map(|c| &c.class);
            all.extend(file.functions.keys().chain(bodies));
        }
        for &key in &all {
            let mut names = BTreeSet::from([key.module.clone()]);
            names.extend(key.module.split('.').map(str::to_owned));
            for qualname in spellings(&key.qualname).iter().flatten() {
                names.extend(qualname.split('.').map(str::to_owned));
            }
            (names.into_iter()).for_each(|name| by_name.entry(name).or_default().push(key));
        }
        Self { all, by_name }
    }

    fn named_by(&self, list: &Matchers) -> bool {
        list.iter().any(|entry| {
            let known = match entry.index_key() {
                MatcherKey::Module(name) | MatcherKey::Last(name) | MatcherKey::Stem(name) => {
                    self.by_name.get(name)
                }
                MatcherKey::Any => Some(&self.all),
            };
            (known.into_iter().flatten()).any(|key| entry.names_code(key))
        })
    }
}

fn is_test_file(cx: &CheckContext<'_>, file: &FileSummary) -> bool {
    let first = file.functions.keys().next();
    first.is_some_and(|f| cx.decls.asker_of(f) == Asker::Tests)
}

impl Allowance {
    /// The same allowance, judging the accesses of the functions some code hands on as values in
    /// those functions (`judges_escaping`, with `unresolved` accesses reported), and knowing
    /// whether a test may allow an access: the list names one, or a test may hold the lock the
    /// contract names.
    pub(crate) fn with_callers(self, tests: &TestCode<'_>, judges_escaping: bool) -> Self {
        Self {
            lets_tests: self.guarded_by.is_some() || tests.named_by(&self.allowed),
            judges_escaping,
            ..self
        }
    }
}
