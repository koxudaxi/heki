//! `guarded-by` of a `write-owners` or `read-owners` contract: the thread lock the accesses of
//! its targets hold ([`LockSpec`]), and whether a write ([`HeldLocks::holds`]) or a read
//! ([`HeldLocks::holds_at_read`]) holds it.
use super::held_by_callers::{HeldLock, LockedCall, every_call_holds};
use super::is_private;
use crate::mut_rules::{ContractClasses, namespace_form};
use crate::{CheckContext, DottedPattern, RuleConfigError};
use heki_ast::Span;
use heki_effect::guarded::{self, Conditions, LockKey, StateKey};
use heki_effect::{
    CallHop, CallSite, FuncKey, ProjectDecls, PropagatedFieldWrite, PropagatedLock, SiteRole,
    TypedFieldWriteSite,
};
use heki_env::HekiConfig;
use heki_ir::walk::Budget;
use rustc_hash::{FxHashMap, FxHashSet};
use std::cell::RefCell;

/// Whether the check runs a `write-owners` contract naming a lock (`MUT201` with `guarded-by`):
/// the locks held at writes and calls are then computed ([`heki_effect::OptInFacts::guarded`]).
pub(crate) fn guards_writes(config: &HekiConfig, selection: &crate::RuleSelection) -> bool {
    selection.is_enabled("MUT201") && config.write_owners.iter().any(|r| r.guarded_by.is_some())
}

/// Whether the check runs a `read-owners` contract naming a lock (`MUT203` with `guarded-by`):
/// the locks held at reads and calls are then computed ([`heki_effect::OptInFacts::guarded`]).
pub(crate) fn guards_reads(config: &HekiConfig, selection: &crate::RuleSelection) -> bool {
    selection.is_enabled("MUT203") && config.read_owners.iter().any(|r| r.guarded_by.is_some())
}

/// The lock a `guarded-by` entry names.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct LockSpec {
    /// The entry as written, which reports quote.
    pub(crate) text: String,
    /// `Class.attr`: the attribute holding the lock on the object a write goes through.
    attr: Option<String>,
    /// The lock as a module global or a class attribute read through its class, fully qualified.
    globals: Vec<String>,
}

impl LockSpec {
    /// The lock `text` names in the contract `contract` of `section`, as Python reads a dotted
    /// name: a name of a project module's namespace (`pkg.state._LOCK`, [`namespace_form`]),
    /// or `Class.attr` with the project classes `all` the class part names.
    pub(crate) fn new(
        text: &str,
        (all, decls): (&ContractClasses, &ProjectDecls),
        (section, contract): (&'static str, &str),
    ) -> Result<Self, RuleConfigError> {
        let Some((class, attr)) = text
            .rsplit_once('.')
            .filter(|(c, a)| !c.is_empty() && !a.is_empty() && !text.contains(':'))
        else {
            return Err(RuleConfigError::InvalidLock {
                section,
                contract: contract.to_owned(),
                lock: text.to_owned(),
            });
        };
        if namespace_form(text, |m| decls.module(m).is_some()).is_some() {
            return Ok(Self {
                text: text.to_owned(),
                attr: None,
                globals: vec![text.to_owned()],
            });
        }
        let context = match section {
            "read-owners" => "read-owners.guarded-by",
            _ => "write-owners.guarded-by",
        };
        let pattern = DottedPattern::new(class, context)?;
        let globals = (all.named_by(&pattern))
            .map(|c| format!("{}.{attr}", c.fqn))
            .collect();
        Ok(Self {
            text: text.to_owned(),
            attr: Some(attr.to_owned()),
            globals,
        })
    }

    /// The lock in the names of the function making a write, written through its own `self`
    /// (`through_self`) or not: the attribute of `self`, or the global. Compared with held
    /// locks only through [`HeldLocks::keys`], which names a condition by its lock as they are.
    fn keys(&self, through_self: bool) -> impl Iterator<Item = LockKey> + '_ {
        let attr = (self.attr.as_ref())
            .filter(|_| through_self)
            .map(|a| LockKey::SelfAttr(a.clone()));
        attr.into_iter()
            .chain(self.globals.iter().cloned().map(LockKey::Global))
    }
}

/// A call site with the locks held at it in the names of the locks they take (a condition by
/// the lock it is made on, [`Conditions::lock_of`]).
struct HeldCall<'k> {
    site: &'k CallSite,
    caller_is_method: bool,
    locks: Box<[LockKey]>,
}

/// The locks held at the project's writes and calls, as the `guarded-by` contracts compare them:
/// built once per check, when one is declared.
pub(crate) struct HeldLocks<'k> {
    calls: Vec<HeldCall<'k>>,
    /// The calls by their span (`CallHop`s name a call by its caller and span).
    at: FxHashMap<Span, Vec<usize>>,
    /// The calls whose result their caller returns ([`SiteRole::Return`]), by caller.
    returns: FxHashMap<&'k FuncKey, Vec<usize>>,
    /// The project functions handed on as values: callers heki does not see may run them
    /// holding nothing ([`CheckContext::escaping_functions`]).
    escaping: FxHashSet<FuncKey>,
    conditions: Conditions,
    /// The functions every call of which holds each lock asked about ([`every_call_holds`]).
    held: RefCell<FxHashMap<LockKey, FxHashSet<FuncKey>>>,
}

impl<'k> HeldLocks<'k> {
    pub(crate) fn new(cx: &CheckContext<'k>) -> Self {
        let conditions = Conditions::of(cx.index);
        let (mut calls, mut at) = (Vec::new(), FxHashMap::default());
        let mut returns: FxHashMap<&'k FuncKey, Vec<usize>> = FxHashMap::default();
        for file in cx.index.files.values() {
            for site in &file.call_sites {
                let caller_is_method = (cx.index.summary(&site.caller))
                    .is_some_and(|s| s.owner_class_qualname.is_some());
                let class = guarded::defining_class(&site.caller);
                let locks = (site.held_locks.iter().flatten())
                    .map(|l| conditions.lock_of(cx.decls, class.as_deref(), l))
                    .collect();
                at.entry(site.span)
                    .or_insert_with(Vec::new)
                    .push(calls.len());
                if site.role == SiteRole::Return {
                    returns.entry(&site.caller).or_default().push(calls.len());
                }
                calls.push(HeldCall {
                    site,
                    caller_is_method,
                    locks,
                });
            }
        }
        Self {
            calls,
            at,
            returns,
            escaping: cx.escaping_functions(),
            conditions,
            held: RefCell::default(),
        }
    }

    /// Whether the write `site` of `key`'s summary holds `lock`: the function making it holds
    /// the lock at the write, or a call of the chain the write came up through holds it (a lock
    /// of `self` only along calls passing the caller's `self`), or `key` is a private function
    /// heki sees every call of, each holding it ([`every_call_holds`]). `writer` is the function
    /// making the write: `key`, or the callee of the chain's last hop.
    pub(crate) fn holds(
        &self,
        cx: &CheckContext<'k>,
        lock: &LockSpec,
        (key, writer): (&'k FuncKey, Option<&FuncKey>),
        site: &TypedFieldWriteSite,
    ) -> bool {
        let class = writer.and_then(guarded::defining_class);
        let named = |l: &LockKey| self.conditions.lock_of(cx.decls, class.as_deref(), l);
        let facts = writer.and_then(|w| cx.index.summary(w)?.guarded.as_deref());
        let locked = facts.and_then(|g| g.locked_writes.iter().find(|w| w.span == site.place.span));
        // A write of the method's own state goes through its `self`; a write through another
        // object (a typed parameter) holds the locks held there, and the change a helper makes
        // to an object it is handed holds the locks of the call handing it.
        let (through_self, held): (bool, Vec<LockKey>) = match locked {
            Some(w) => (
                matches!(w.state, StateKey::Attr { .. }),
                w.locks.iter().map(named).collect(),
            ),
            None => {
                let at_write = (facts.into_iter())
                    .flat_map(|g| &g.locked_field_writes)
                    .filter(|w| w.span == site.place.span)
                    .flat_map(|w| w.locks.iter().map(named));
                let at_call = (writer.into_iter())
                    .flat_map(|w| self.at(w, site.place.span))
                    .flat_map(|c| c.locks.iter().cloned());
                (false, at_write.chain(at_call).collect())
            }
        };
        // The object written is the summary owner's own `self`: a lock of `self` held up the
        // chain is the object's own along calls passing `self`.
        let owner_self = site.obj_params & 1 != 0;
        let at_write = through_self || site.via_chain.is_empty() && owner_self;
        if (self.keys(cx, lock, class.as_deref(), at_write)).any(|w| held.contains(&w)) {
            return true;
        }
        let wanted = self.keys(cx, lock, class.as_deref(), at_write || owner_self);
        self.held_along(wanted.collect(), site.via_chain.iter().map(|h| &**h), key)
    }

    /// Whether the propagated write `site` of `key`'s summary holds `lock`: every merged path
    /// held a lock matching `lock` (`site.held_locks`) and the representative `via_chain` holds
    /// it, or `key` is a private non-escaping function whose every caller holds `lock`.
    pub(crate) fn holds_propagated(
        &self,
        cx: &CheckContext<'k>,
        lock: &LockSpec,
        (key, writer): (&'k FuncKey, Option<&FuncKey>),
        site: &PropagatedFieldWrite,
    ) -> bool {
        if !self.propagated_locks_hold(cx, lock, (key, writer), site) {
            return false;
        }
        let class = writer.and_then(guarded::defining_class);
        let named = |l: &LockKey| self.conditions.lock_of(cx.decls, class.as_deref(), l);
        let facts = writer.and_then(|w| cx.index.summary(w)?.guarded.as_deref());
        let writer_span = writer.and_then(|w| {
            let fqn = w.fqn();
            (site.origins.iter())
                .find(|o| o.writer == fqn)
                .map(|o| o.place.span)
        });
        let locked = writer_span
            .and_then(|span| facts.and_then(|g| g.locked_writes.iter().find(|w| w.span == span)));
        let (through_self, held): (bool, Vec<LockKey>) = match locked {
            Some(w) => (
                matches!(w.state, StateKey::Attr { .. }),
                w.locks.iter().map(named).collect(),
            ),
            None => {
                let at_write = writer_span.into_iter().flat_map(|span| {
                    (facts.into_iter())
                        .flat_map(|g| &g.locked_field_writes)
                        .filter(move |w| w.span == span)
                        .flat_map(|w| w.locks.iter().map(named))
                });
                let at_call = writer.into_iter().flat_map(|w| {
                    writer_span
                        .into_iter()
                        .flat_map(|span| self.at(w, span))
                        .flat_map(|c| c.locks.iter().cloned())
                });
                (false, at_write.chain(at_call).collect())
            }
        };
        if (self.keys(cx, lock, class.as_deref(), through_self)).any(|w| held.contains(&w)) {
            return true;
        }
        let owner_self = site.obj.may_be_own_self();
        let wanted = self.keys(cx, lock, class.as_deref(), through_self || owner_self);
        self.held_along(wanted.collect(), site.via_chain.iter().map(|h| &**h), key)
    }

    fn propagated_locks_hold(
        &self,
        cx: &CheckContext<'k>,
        lock: &LockSpec,
        (key, writer): (&FuncKey, Option<&FuncKey>),
        site: &PropagatedFieldWrite,
    ) -> bool {
        for held in site.held_locks.iter() {
            match held {
                PropagatedLock::SelfAttr {
                    defining_class,
                    attr,
                } => {
                    let actual = self.conditions.lock_of(
                        cx.decls,
                        Some(defining_class),
                        &LockKey::SelfAttr(attr.clone()),
                    );
                    if self
                        .keys(cx, lock, Some(defining_class), true)
                        .any(|w| w == actual)
                    {
                        return true;
                    }
                }
                PropagatedLock::Global(fqn) => {
                    let actual =
                        self.conditions
                            .lock_of(cx.decls, None, &LockKey::Global(fqn.clone()));
                    let writer_class = writer.and_then(guarded::defining_class);
                    let caller_class = guarded::defining_class(key);
                    if self
                        .keys(cx, lock, writer_class.as_deref(), writer_class.is_some())
                        .chain(self.keys(
                            cx,
                            lock,
                            caller_class.as_deref(),
                            site.obj.may_be_own_self(),
                        ))
                        .any(|w| w == actual)
                    {
                        return true;
                    }
                }
            }
        }
        is_private(&key.qualname)
            && !self.escaping.contains(key)
            && self
                .keys(
                    cx,
                    lock,
                    guarded::defining_class(key).as_deref(),
                    site.obj.may_be_own_self(),
                )
                .any(|w| self.every_call_holds(&w).contains(key))
    }

    /// Whether the write of a name of a module's namespace `key` makes at `span` holds `lock`,
    /// itself or through the calls of `chain` (from the function a report names down to `key`),
    /// as for [`Self::holds`]; `top` is the function the chain starts in.
    pub(crate) fn holds_named(
        &self,
        cx: &CheckContext<'k>,
        lock: &LockSpec,
        (key, span): (&FuncKey, Span),
        (top, chain): (&FuncKey, &[CallHop]),
    ) -> bool {
        let class = guarded::defining_class(key);
        let facts = cx.index.summary(key).and_then(|s| s.guarded.as_deref());
        let locked = facts.and_then(|g| g.locked_writes.iter().find(|w| w.span == span));
        let held = locked.map_or(&[][..], |w| &w.locks[..]);
        let held = held
            .iter()
            .map(|l| self.conditions.lock_of(cx.decls, class.as_deref(), l));
        let held: Vec<LockKey> = held.collect();
        if (self.keys(cx, lock, class.as_deref(), false)).any(|w| held.contains(&w)) {
            return true;
        }
        let wanted = self.keys(cx, lock, class.as_deref(), false);
        self.held_along(wanted.collect(), chain.iter(), top)
    }

    /// The keys of `lock` ([`LockSpec::keys`]) in the names of a method of `class` (`None`
    /// outside a class), each as the lock it takes, as the held locks are named: a condition
    /// the contract names is the lock it is made on ([`Conditions::lock_of`]).
    fn keys<'s>(
        &'s self,
        cx: &'s CheckContext<'k>,
        lock: &'s LockSpec,
        class: Option<&'s str>,
        through_self: bool,
    ) -> impl Iterator<Item = LockKey> + 's {
        (lock.keys(through_self)).map(move |k| self.conditions.lock_of(cx.decls, class, &k))
    }

    /// Whether `reader` holds `lock` at its read at `span`, of an object it reads through its
    /// own `self` (`through_self`: the lock may be the attribute of `self`) or not.
    pub(crate) fn holds_at_read(
        &self,
        cx: &CheckContext<'k>,
        lock: &LockSpec,
        (reader, span): (&FuncKey, Span),
        through_self: bool,
    ) -> bool {
        let class = guarded::defining_class(reader);
        let facts = cx.index.summary(reader).and_then(|s| s.guarded.as_deref());
        let locked = facts.and_then(|g| g.locked_reads.iter().find(|r| r.span == span));
        locked.is_some_and(|r| {
            let held: Vec<LockKey> = (r.locks.iter())
                .map(|l| self.conditions.lock_of(cx.decls, class.as_deref(), l))
                .collect();
            (self.keys(cx, lock, class.as_deref(), through_self)).any(|w| held.contains(&w))
        })
    }

    /// Whether a read of `reader` that does not hold `lock` itself holds it through the calls
    /// of `chain`, from `top` down to `reader`, as for [`Self::holds`].
    pub(crate) fn holds_along(
        &self,
        cx: &CheckContext<'k>,
        lock: &LockSpec,
        (reader, through_self): (&FuncKey, bool),
        (top, chain): (&FuncKey, &[CallHop]),
    ) -> bool {
        let class = guarded::defining_class(reader);
        let wanted = self.keys(cx, lock, class.as_deref(), through_self);
        self.held_along(wanted.collect(), chain.iter(), top)
    }

    /// Whether a call of `chain` (from `top` down, walked up from its last hop) holds a lock of
    /// `wanted` (in the names of the chain's last callee), or `top` is a private function heki
    /// sees every call of, each holding it ([`every_call_holds`]): a lock of `self` passes up
    /// only along calls passing the caller's `self`.
    fn held_along<'h>(
        &self,
        mut wanted: Vec<LockKey>,
        chain: impl Iterator<Item = &'h CallHop>,
        top: &FuncKey,
    ) -> bool {
        let chain: Vec<&CallHop> = chain.collect();
        let mut i = chain.len();
        while let Some(last) = i.checked_sub(1) {
            let hop = chain[last];
            i = last;
            // A hop a function iterating a generator adds stands for the call creating the
            // generator, in the caller of the hop before it, which it also stands for.
            let caller = match last.checked_sub(1).map(|p| chain[p]) {
                Some(prev) if hop.relocated_after(prev) => {
                    i = last - 1;
                    &prev.caller
                }
                _ => &hop.caller,
            };
            let Some((locks, passes_self)) = self.call_of(caller, hop) else {
                return false;
            };
            wanted = (wanted.iter())
                .map(|w| w.across_call(passes_self))
                .filter(|w| *w != LockKey::Unnamed)
                .collect();
            if wanted.iter().any(|w| locks.contains(w)) {
                return true;
            }
        }
        is_private(&top.qualname)
            && !self.escaping.contains(top)
            && wanted
                .iter()
                .any(|w| self.every_call_holds(w).contains(top))
    }

    /// The locks held at the call `hop` stands for, which `caller` makes at the hop's span, and
    /// whether that call binds the callee's `self` to the caller's own. A plain function
    /// returning a generator has its hop replaced by one to the generator
    /// (`callgraph::extend_chain`): the call there is then of a callee returning a call of the
    /// generator, which binds the generator's `self` to the caller's only when the call
    /// passes the caller's `self` and every such return passes the callee's own. Any other
    /// call there holds the same locks and passes no `self`. The generators one helper call
    /// iterates (`drain(self._count(), peer._count())`) each give a call at the helper call's
    /// span that the hop names alike: calls disagreeing leave the hop ambiguous, which claims
    /// no missing lock. The hop holds the locks held at any of them, and binds the caller's
    /// `self` when one of them does. A write through another object (`peer`) asks for no lock
    /// of `self` (`obj_params`), so it is judged without the binding.
    fn call_of(&self, caller: &FuncKey, hop: &CallHop) -> Option<(Vec<LockKey>, bool)> {
        let calls: Vec<&HeldCall<'k>> = self.at(caller, hop.span).collect();
        let binding = |call: &HeldCall<'k>, returned: bool| {
            call.site.project_callees().iter().find_map(|bc| {
                let callee = bc.callee.fqn() == hop.callee;
                let passes = guarded::passes_own_self(call.caller_is_method, bc);
                if returned {
                    (self.returning(&bc.callee, &hop.callee)).map(|own| passes && own)
                } else {
                    callee.then_some(passes)
                }
            })
        };
        let found = [false, true].into_iter().find_map(|returned| {
            let bound = (calls.iter()).filter_map(|call| Some((call, binding(call, returned)?)));
            bound.fold(
                None,
                |found: Option<(Vec<LockKey>, bool)>, (call, passes)| {
                    Some(match found {
                        None => (call.locks.to_vec(), passes),
                        Some((mut locks, any)) => {
                            let more = call.locks.iter().filter(|l| !locks.contains(l));
                            let more: Vec<LockKey> = more.cloned().collect();
                            locks.extend(more);
                            (locks, any || passes)
                        }
                    })
                },
            )
        });
        found.or_else(|| Some((calls.first()?.locks.to_vec(), false)))
    }

    /// Whether `function` returns the result of a call of `callee`, and if so whether each
    /// such call passes `function`'s own `self`.
    fn returning(&self, function: &FuncKey, callee: &str) -> Option<bool> {
        let calls = (self.returns.get(function).into_iter().flatten()).map(|&i| &self.calls[i]);
        let mut found = None;
        for call in calls {
            for bc in call.site.project_callees() {
                if bc.callee.fqn() == callee {
                    let own = guarded::passes_own_self(call.caller_is_method, bc);
                    found = Some(found.unwrap_or(true) && own);
                }
            }
        }
        found
    }

    /// The calls `caller` makes at `span`.
    fn at<'s>(
        &'s self,
        caller: &'s FuncKey,
        span: Span,
    ) -> impl Iterator<Item = &'s HeldCall<'k>> + 's {
        let found = self.at.get(&span).into_iter().flatten();
        found
            .map(|&i| &self.calls[i])
            .filter(move |c| c.site.caller == *caller)
    }

    /// The functions every call of which holds `lock`, in their names.
    fn every_call_holds(&self, lock: &LockKey) -> std::cell::Ref<'_, FxHashSet<FuncKey>> {
        if !self.held.borrow().contains_key(lock) {
            let mut callers: FxHashMap<&FuncKey, Vec<LockedCall<'_>>> = FxHashMap::default();
            for call in &self.calls {
                for bc in call.site.project_callees() {
                    callers.entry(&bc.callee).or_default().push(LockedCall {
                        caller: &call.site.caller,
                        held: !call.locks.is_empty(),
                        locks: &call.locks,
                        passes_self: guarded::passes_own_self(call.caller_is_method, bc),
                    });
                }
            }
            let entries: FxHashSet<&FuncKey> = self.escaping.iter().collect();
            let steps = Budget::unmetered("heki_rules::mut_rules::guarded_by::every_call_holds");
            let held = every_call_holds(&callers, &entries, HeldLock::Named(lock), &steps);
            let held = held.into_iter().cloned().collect();
            self.held.borrow_mut().insert(lock.clone(), held);
        }
        std::cell::Ref::map(self.held.borrow(), |h| &h[lock])
    }
}
