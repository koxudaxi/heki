//! `guarded-by` of a `write-owners` or `read-owners` contract: the thread lock the accesses of
//! its targets hold ([`LockSpec`]), and whether a write ([`HeldLocks::holds`]) or a read
//! ([`HeldLocks::holds_at_read`]) holds it.
use super::call_views::Made;
use super::held_by_callers::{HeldLock, LockedCall, every_call_holds};
use super::is_private;
use crate::mut_rules::{ContractClasses, ContractTarget, namespace_form};
use crate::{CheckContext, DottedPattern, RuleConfigError};
use heki_ast::Span;
use heki_effect::guarded::{self, Conditions, LockKey, LockedAccess, StateKey};
use heki_effect::{
    ArgOrigin, Asker, BoundCallee, CallHop, CallSite, EntriesRead, FuncKey, ProjectDecls,
    PropagatedFieldWrite, PropagatedLock, SharedHop, SiteRole, TypedFieldReadSite,
    TypedFieldWriteSite,
};
use heki_env::HekiConfig;
use heki_ir::walk::Budget;
use rustc_hash::{FxHashMap, FxHashSet};
use std::borrow::Cow;
use std::cell::RefCell;

/// A read of an attribute, with the target it is judged under.
type ReadOf<'r> = (&'r TypedFieldReadSite, &'r ContractTarget);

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
    /// The classes `Class` names, their project bases and subclasses.
    holders: FxHashSet<String>,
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
                holders: FxHashSet::default(),
                globals: vec![text.to_owned()],
            });
        }
        let context = match section {
            "read-owners" => "read-owners.guarded-by",
            _ => "write-owners.guarded-by",
        };
        let pattern = DottedPattern::new(class, context)?;
        let named: Vec<&String> = all.named_by(&pattern).map(|c| &c.fqn).collect();
        let family = |c: &&String| {
            let subclasses = decls.subclasses_of(c, Asker::Tests);
            (decls.ancestors_of(c).into_iter()).chain(subclasses.into_iter().chain([(*c).clone()]))
        };
        Ok(Self {
            text: text.to_owned(),
            attr: Some(attr.to_owned()),
            holders: named.iter().flat_map(family).collect(),
            globals: named.iter().map(|c| format!("{c}.{attr}")).collect(),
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

impl HeldCall<'_> {
    /// [`guarded::passes_own_self`], where the locks the caller's callers hold still count.
    fn passes_self(&self, bc: &BoundCallee) -> bool {
        let handed = bc.params.first().and_then(ArgOrigin::held_param);
        self.caller_is_method && handed == Some(&(0, None))
    }
}

/// The locks every one of `calls` holds; `None` without one.
fn held_by_all<'c, 'k: 'c>(calls: impl Iterator<Item = &'c HeldCall<'k>>) -> Option<Vec<LockKey>> {
    (calls.map(|call| call.locks.to_vec())).reduce(|mut all, locks| {
        all.retain(|lock| locks.contains(lock));
        all
    })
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
    /// Those of the calls `made`.
    pub(crate) fn new(cx: &CheckContext<'k>, made: Made) -> Self {
        let conditions = Conditions::of(cx.index);
        let (mut calls, mut at) = (Vec::new(), FxHashMap::default());
        let mut returns: FxHashMap<&'k FuncKey, Vec<usize>> = FxHashMap::default();
        for file in cx.index.files().values() {
            let sites = file.call_sites.iter();
            for site in sites.filter(|site| made.are_by(cx, &site.caller)) {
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
        let handed = site.indirect.as_deref().map_or(&[][..], |m| &m.held_locks);
        let facts = writer.and_then(|w| cx.index.summary(w)?.guarded.as_deref());
        let access = facts.and_then(|g| g.access(site.place.span));
        let own_self = match access {
            Some(access) if site.via_chain.is_empty() => access.param == Some(0),
            _ => handed.contains(&PropagatedLock::Param(0)),
        };
        self.holds_written(cx, lock, &site.class_qualname, handed)
            || access.is_some_and(|a| self.owns_held(cx, lock, &site.class_qualname, a))
            || self.holds_on_path(
                cx,
                lock,
                (key, writer),
                (Some(site.place.span), own_self),
                &site.via_chain,
            )
    }

    /// Whether the propagated write `site` of `key`'s summary holds `lock`: every path to it
    /// holds it, of the very object written, or every merged path held a lock matching `lock`
    /// (`site.held_locks`) and the representative `via_chain` holds it, or `key` is a private
    /// non-escaping function whose every caller holds `lock`.
    pub(crate) fn holds_propagated(
        &self,
        cx: &CheckContext<'k>,
        lock: &LockSpec,
        (key, writer): (&'k FuncKey, Option<&FuncKey>),
        site: &PropagatedFieldWrite,
    ) -> bool {
        let own_self = site.held_locks.contains(&PropagatedLock::Param(0));
        let span = writer.map(FuncKey::fqn).and_then(|fqn| {
            let origin = site.origins.iter().find(|o| o.writer == fqn)?;
            Some(origin.place.span)
        });
        self.holds_written(cx, lock, &site.class_qualname, &site.held_locks)
            || self.propagated_locks_hold(cx, lock, (key, writer), own_self, site)
                && self.holds_on_path(cx, lock, (key, writer), (span, own_self), &site.via_chain)
    }

    /// Whether `writer` holds `lock` at its write at `span`, or a call of `chain`, from `key`
    /// down to it, does ([`Self::held_along`]). `own_self`: the object written is the one `key`
    /// has as its `self`.
    fn holds_on_path(
        &self,
        cx: &CheckContext<'k>,
        lock: &LockSpec,
        (key, writer): (&FuncKey, Option<&FuncKey>),
        (span, own_self): (Option<Span>, bool),
        chain: &[SharedHop],
    ) -> bool {
        let class = writer.and_then(guarded::defining_class);
        let named = |l: &LockKey| self.conditions.lock_of(cx.decls, class.as_deref(), l);
        let at = writer.zip(span);
        let facts = at.and_then(|(w, span)| Some((cx.index.summary(w)?.guarded.as_deref()?, span)));
        let locked = facts.and_then(|(g, at)| g.locked_writes.iter().find(|w| w.span == at));
        // A write of the method's own state goes through its `self`; a write through another
        // object (a typed parameter) holds the locks held there, and the change a helper makes
        // to an object it is handed holds the locks of the call handing it.
        let (through_self, held): (bool, Vec<LockKey>) = match locked {
            Some(w) => (
                matches!(w.state, StateKey::Attr { .. }),
                w.locks.iter().map(named).collect(),
            ),
            None => {
                let access = facts.and_then(|(g, at)| g.access(at)).into_iter();
                let at_write = access.flat_map(|a| a.locks.iter().map(named));
                let at_call = at.and_then(|(w, span)| held_by_all(self.at(w, span)));
                (
                    false,
                    at_write.chain(at_call.into_iter().flatten()).collect(),
                )
            }
        };
        let at_write = through_self || chain.is_empty() && own_self;
        if (self.keys(cx, lock, class.as_deref(), at_write)).any(|w| held.contains(&w)) {
            return true;
        }
        let wanted = self.keys(cx, lock, class.as_deref(), at_write || own_self);
        self.held_along(wanted.collect(), chain.iter().map(|h| &**h), key)
    }

    fn propagated_locks_hold(
        &self,
        cx: &CheckContext<'k>,
        lock: &LockSpec,
        (key, writer): (&FuncKey, Option<&FuncKey>),
        own_self: bool,
        site: &PropagatedFieldWrite,
    ) -> bool {
        for held in site.held_locks.iter() {
            match held {
                PropagatedLock::Written(_) | PropagatedLock::Param(_) => {}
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
                        .chain(self.keys(cx, lock, caller_class.as_deref(), own_self))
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
                .keys(cx, lock, guarded::defining_class(key).as_deref(), own_self)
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
    /// the contract names is the lock it is made on ([`Conditions::lock_of`]). An attribute of
    /// the same name in a project class the contract does not name is another lock.
    fn keys<'s>(
        &'s self,
        cx: &'s CheckContext<'k>,
        lock: &'s LockSpec,
        class: Option<&'s str>,
        through_self: bool,
    ) -> impl Iterator<Item = LockKey> + 's {
        // A function nested in a method has the method's `self`.
        let method = class.and_then(|c| c.split_once(".<locals>"));
        let around = method.and_then(|(method, _)| Some(method.rsplit_once('.')?.0));
        let own = [class, around].into_iter().flatten();
        let another = (own.filter(|c| cx.decls.is_project_class(c)).take(1))
            .any(|c| !lock.holders.contains(c));
        (lock.keys(through_self && !another))
            .map(move |k| self.conditions.lock_of(cx.decls, class, &k))
    }

    /// Whether one of `held` is `lock` as an attribute of the object of `class` written.
    fn holds_written(
        &self,
        cx: &CheckContext<'k>,
        lock: &LockSpec,
        class: &str,
        held: &[PropagatedLock],
    ) -> bool {
        held.iter().any(|held| match held {
            PropagatedLock::Written(attr) => self.own_is(cx, lock, class, attr),
            _ => false,
        })
    }

    /// Whether `access`, of an object of `class`, holds `lock` as one of the object itself.
    fn owns_held(
        &self,
        cx: &CheckContext<'k>,
        lock: &LockSpec,
        class: &str,
        access: &LockedAccess,
    ) -> bool {
        (access.own.iter()).any(|own| self.own_is(cx, lock, class, own))
    }

    /// Whether a call of `chain` holds the lock of the very object `read` reads, which each
    /// function of it hands on as its parameter: `param` of the reader
    /// ([`heki_effect::RareOrigin::own_locks`]).
    fn own_held_along(
        &self,
        cx: &CheckContext<'k>,
        lock: &LockSpec,
        (read, mut param): (&TypedFieldReadSite, Option<u8>),
        chain: &[CallHop],
    ) -> bool {
        for hop in chain.iter().rev() {
            let Some(p) = param else { return false };
            let args: Vec<&ArgOrigin> = (self.at(&hop.caller, hop.span))
                .flat_map(|c| c.site.project_callees())
                .filter(|bc| bc.callee.fqn() == hop.callee)
                .filter_map(|bc| bc.params.get(usize::from(p)))
                .collect();
            let holds = |arg: &&ArgOrigin| {
                let mut own = arg
                    .rare()
                    .own_locks
                    .iter()
                    .filter(|(field, _)| field.is_none());
                own.any(|(_, own)| self.own_is(cx, lock, &read.class_qualname, own))
            };
            if !args.is_empty() && args.iter().all(holds) {
                return true;
            }
            let handed = args.first().and_then(|arg| arg.held_param());
            param = handed
                .filter(|of| args.iter().all(|arg| arg.held_param() == Some(of)))
                .and_then(|(q, field)| field.is_none().then_some(*q));
        }
        false
    }

    /// Whether `lock` is the one the attribute `own` of an object of `class` holds: the object
    /// accessed is then guarded by its own lock, whoever's `self` it is.
    fn own_is(&self, cx: &CheckContext<'k>, lock: &LockSpec, class: &str, own: &str) -> bool {
        let own = LockKey::SelfAttr(own.to_owned());
        let held = self.conditions.lock_of(cx.decls, Some(class), &own);
        self.keys(cx, lock, Some(class), true).any(|w| w == held)
    }

    /// Whether `reader` holds `lock` at its read at `span`: of an attribute (`read`: the lock may
    /// be one of the object read, as the reader's own `self` is) or of another name (`None`).
    pub(crate) fn holds_at_read(
        &self,
        cx: &CheckContext<'k>,
        lock: &LockSpec,
        (reader, span): (&FuncKey, Span),
        read: Option<ReadOf<'_>>,
    ) -> bool {
        let class = guarded::defining_class(reader);
        self.access_of(cx, (reader, span), read)
            .is_some_and(|access| {
                let held: Vec<LockKey> = (access.locks.iter())
                    .map(|l| self.conditions.lock_of(cx.decls, class.as_deref(), l))
                    .collect();
                let through_self = read.is_some() && access.param == Some(0);
                read.is_some_and(|(r, _)| self.owns_held(cx, lock, &r.class_qualname, &access))
                    || (self.keys(cx, lock, class.as_deref(), through_self))
                        .any(|w| held.contains(&w))
            })
    }

    /// The access of `function` at `span`: for a read of a target that tells entries apart, what
    /// each lookup of one it names holds.
    fn access_of(
        &self,
        cx: &CheckContext<'k>,
        (function, span): (&FuncKey, Span),
        read: Option<ReadOf<'_>>,
    ) -> Option<Cow<'k, LockedAccess>> {
        let facts = cx.index.summary(function)?.guarded.as_deref()?;
        match read.filter(|(_, target)| target.reads_entries()) {
            Some((read, target)) => {
                let asker = cx.decls.asker_of(function);
                let names = |entries: &EntriesRead| {
                    let entries = entries.clone();
                    let lookup = TypedFieldReadSite {
                        entries,
                        ..read.clone()
                    };
                    target.matches_read(cx.decls, asker, &lookup)
                };
                facts.entry_access(span, names).map(Cow::Owned)
            }
            None => facts.access(span).map(Cow::Borrowed),
        }
    }

    /// Whether a read of `reader` that does not hold `lock` itself holds it through the calls
    /// of `chain`, from `top` down to `reader`, as for [`Self::holds`].
    pub(crate) fn holds_along(
        &self,
        cx: &CheckContext<'k>,
        lock: &LockSpec,
        (reader, read): (&FuncKey, Option<ReadOf<'_>>),
        (top, chain): (&FuncKey, &[CallHop]),
    ) -> bool {
        let param = read.and_then(|r| self.access_of(cx, (reader, r.0.span), read)?.param);
        if read.is_some_and(|(read, _)| self.own_held_along(cx, lock, (read, param), chain)) {
            return true;
        }
        let class = guarded::defining_class(reader);
        let wanted = self.keys(cx, lock, class.as_deref(), param == Some(0));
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
    /// no missing binding. The hop binds the caller's `self` when one of them does, and holds
    /// what each of them holds: they differ where the call is one of a `finally` body, built
    /// once per way out of its `try`. A write through another object (`peer`) asks for no lock
    /// of `self`, so it is judged without the binding.
    fn call_of(&self, caller: &FuncKey, hop: &CallHop) -> Option<(Vec<LockKey>, bool)> {
        let calls: Vec<&HeldCall<'k>> = self.at(caller, hop.span).collect();
        let binding = |call: &HeldCall<'k>, returned: bool| {
            call.site.project_callees().iter().find_map(|bc| {
                let callee = bc.callee.fqn() == hop.callee;
                let passes = call.passes_self(bc);
                if returned {
                    (self.returning(&bc.callee, &hop.callee)).map(|own| passes && own)
                } else {
                    callee.then_some(passes)
                }
            })
        };
        let found = [false, true].into_iter().find_map(|returned| {
            let bound: Vec<(&HeldCall<'k>, bool)> = (calls.iter())
                .filter_map(|call| Some((*call, binding(call, returned)?)))
                .collect();
            let locks = held_by_all(bound.iter().map(|(call, _)| *call))?;
            Some((locks, bound.iter().any(|(_, passes)| *passes)))
        });
        found.or_else(|| Some((held_by_all(calls.into_iter())?, false)))
    }

    /// Whether `function` returns the result of a call of `callee`, and if so whether each
    /// such call passes `function`'s own `self`.
    fn returning(&self, function: &FuncKey, callee: &str) -> Option<bool> {
        let calls = (self.returns.get(function).into_iter().flatten()).map(|&i| &self.calls[i]);
        let mut found = None;
        for call in calls {
            for bc in call.site.project_callees() {
                if bc.callee.fqn() == callee {
                    let own = call.passes_self(bc);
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
                        passes_self: call.passes_self(bc),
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
