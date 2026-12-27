//! The calls a contract judges its accesses by, chosen once from its list of allowed code. With
//! `<tests>` in it a test needs no judgement, and its call could only exempt the code it calls:
//! the program runs without its tests, so the contract is judged on the calls made outside the
//! test modules. Every other contract is judged on all calls, a test being a caller like any
//! other.

use super::guarded_by::{HeldLocks, LockSpec};
use super::{Allowance, Caller, Delegations, Handover};
use crate::{CheckContext, SitesByCaller};
use heki_effect::{Asker, FuncKey};
use heki_env::FunctionEntry;
use std::borrow::Cow;
use std::cell::OnceCell;

/// Which calls of the project a contract is judged by.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Made {
    #[default]
    Anywhere,
    /// Outside the test modules.
    ByProgram,
}

impl Made {
    /// Those of a contract that allows the code `allowed` lists.
    ///
    /// A pattern covering the test modules of today changes nothing: a test module outside it can
    /// appear, and a rule judged file by file would keep answers given without it.
    pub(crate) fn of(allowed: &[FunctionEntry]) -> Self {
        if allowed.iter().any(FunctionEntry::names_the_tests) {
            Self::ByProgram
        } else {
            Self::Anywhere
        }
    }

    pub(super) fn are_by(self, cx: &CheckContext<'_>, caller: &FuncKey) -> bool {
        self == Self::Anywhere || cx.decls.asker_of(caller) == Asker::Production
    }

    /// The functions making a call of `callee` among them, sorted.
    pub(super) fn callers_of<'i>(
        self,
        cx: &CheckContext<'i>,
        callee: &FuncKey,
    ) -> Vec<&'i FuncKey> {
        let callers = cx.index.callers(callee);
        let mut callers: Vec<_> = (callers.into_iter().flatten())
            .filter(|caller| self.are_by(cx, caller))
            .collect();
        callers.sort();
        callers
    }
}

/// Which callers of the function [`super::outside_allowed`] starts from it follows.
#[derive(Debug, Clone, Copy)]
pub(super) enum FirstCallers {
    All,
    /// Only those keeping the accesses with the function (`!Handover::hands_over`).
    KeptBy(Handover),
    /// The functions reading the property it is the getter of: a read that awaits or iterates
    /// nothing makes the coroutine or generator all the same.
    Reads,
}

impl FirstCallers {
    pub(super) fn follows(self, c: &Caller<'_>) -> bool {
        match self {
            Self::All | Self::Reads => true,
            Self::KeptBy(handover) => !handover.hands_over(c),
        }
    }

    pub(super) fn are_reads(self) -> bool {
        matches!(self, Self::Reads)
    }
}

/// The calls of each kind for the contracts of one rule, found when a contract first asks and
/// shared by all of them, with what the walks over them found.
#[derive(Default)]
pub(crate) struct CallViews<'a> {
    anywhere: View<'a>,
    by_program: View<'a>,
}

#[derive(Default)]
struct View<'a> {
    sites: OnceCell<Cow<'a, SitesByCaller<'a>>>,
    delegations: Delegations,
    locks: OnceCell<HeldLocks<'a>>,
}

impl<'a> CallViews<'a> {
    /// The calls `made`, by caller, and which private functions hand their accesses up to them.
    pub(crate) fn calls(
        &self,
        cx: &CheckContext<'a>,
        made: Made,
    ) -> (&SitesByCaller<'a>, &Delegations) {
        let view = self.view(made);
        let sites = view.sites.get_or_init(|| match made {
            Made::Anywhere => cx.sites_by_caller(),
            Made::ByProgram => {
                Cow::Owned((cx.sites_by_caller()).only(|caller| made.are_by(cx, caller)))
            }
        });
        (sites, &view.delegations)
    }

    /// The locks held at the calls `made`.
    pub(crate) fn locks(&self, cx: &CheckContext<'a>, made: Made) -> &HeldLocks<'a> {
        (self.view(made).locks).get_or_init(|| HeldLocks::new(cx, made))
    }

    /// The lock `allowance` names, with those held at the calls it is judged by.
    pub(super) fn guarded<'l>(
        &self,
        cx: &CheckContext<'a>,
        allowance: &'l Allowance,
    ) -> Option<(&HeldLocks<'a>, &'l LockSpec)> {
        let lock = allowance.guarded_by()?;
        Some((self.locks(cx, allowance.made), lock))
    }

    fn view(&self, made: Made) -> &View<'a> {
        match made {
            Made::Anywhere => &self.anywhere,
            Made::ByProgram => &self.by_program,
        }
    }
}
