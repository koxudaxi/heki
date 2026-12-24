//! Which objects a function's writes, invalidator calls, and calls of project functions are
//! about, as `MUT208` tells them apart ([`Holders`]).

use super::{Call, Extractor};
use crate::consumption::resolve_inst;
use crate::guarded::origin::Root;
use crate::guards::CHANGING_METHODS;
use crate::handlers::{ANY_EXCEPTION, WithExit};
use crate::invalidation::{
    self, ANY_HANDED, Events, FuncFlow, Handed, Holders, Invalidator, MAX_HOLDERS,
};
use crate::resolver::{Callee, FunctionDecl};
use crate::{FuncKey, guarded};
use heki_ir::walk::{Budget, Closure, Def, Join, Visit, reach};
use heki_ir::{InstKind, IrFunction, VarId};
use rustc_hash::FxHashMap;
use std::cell::{OnceCell, RefCell};
use std::collections::BTreeSet;

/// What telling the objects of a function apart keeps.
pub(super) struct Kept {
    budget: Budget,
    /// [`Extractor::roots_of`].
    roots: Closure<VarId, Roots>,
    /// [`Extractor::contents`].
    contents: OnceCell<FxHashMap<Root, Holders>>,
    /// `Contracts::speaks_for_receiver`, by class.
    of_receiver: RefCell<FxHashMap<String, u64>>,
}

impl Kept {
    pub(super) fn new(f: &IrFunction) -> Self {
        Self {
            budget: Budget::of_function("summary::objects", f),
            roots: Closure::new(),
            contents: OnceCell::new(),
            of_receiver: RefCell::default(),
        }
    }
}

/// The roots a value is read from, `None` for any object or for more than [`MAX_HOLDERS`], and
/// whether an attribute, an item or an iteration of one is read.
#[derive(Clone, PartialEq)]
struct Roots {
    on: Holders,
    read: bool,
}

impl Default for Roots {
    fn default() -> Self {
        Self {
            on: Some(BTreeSet::new()),
            read: false,
        }
    }
}

impl Join for Roots {
    fn join(&mut self, other: &Self) -> bool {
        let before = (self.on.as_ref().map(BTreeSet::len), self.read);
        let all = self.on.take().zip(other.on.as_ref());
        let all = all.map(|(mut all, more)| {
            all.extend(more.iter().cloned());
            all
        });
        self.on = all.filter(|all| all.len() <= MAX_HOLDERS);
        self.read |= other.read;
        before != (self.on.as_ref().map(BTreeSet::len), self.read)
    }

    fn weight(&self) -> usize {
        self.on.as_ref().map_or(1, |on| on.len().max(1))
    }
}

/// The contracts one call announces: those every callee whose body may run at the call is an
/// invalidator of (an abstract method never runs).
#[derive(Default)]
pub(super) struct Announced {
    /// By a callee that speaks for one object at least, or for every object.
    any: Option<u64>,
    every: Option<u64>,
    /// The receiver of a callee that speaks for it only.
    recv: Option<VarId>,
}

impl Announced {
    /// Join the contracts a callee announces, `own` of them for its receiver `recv` only.
    pub(super) fn callee(&mut self, (all, own): (u64, u64), recv: Option<VarId>) {
        let every = all & !own;
        self.any = Some(self.any.map_or(all, |a| a & all));
        self.every = Some(self.every.map_or(every, |e| e & every));
        self.recv = self.recv.or(recv.filter(|_| own != 0));
    }
}

impl Extractor<'_> {
    /// The contracts a call of the project function `key` on `recv` announces when its body runs
    /// there, and those of them it announces for its receiver only.
    pub(super) fn announces(
        &self,
        key: &FuncKey,
        decl: &FunctionDecl,
        recv: Option<VarId>,
    ) -> (u64, u64) {
        // A generator's body runs only where it is iterated, an offloaded one on another thread.
        let Some(c) =
            (self.contracts).filter(|_| !decl.is_generator && decl.offloaded_by.is_none())
        else {
            return (0, 0);
        };
        let project = self.cx.project;
        let all =
            c.invalidator_of(&key.fqn(), &key.qualname) | c.overriding_invalidator(key, project);
        let class = guarded::defining_class(key).filter(|_| all != 0);
        let only_self = |class: &String| {
            let on = recv.and_then(|v| self.project_class(v));
            project.changes_only_self(key, on.as_ref().unwrap_or(class), self.cx.asker())
        };
        let own = class.filter(only_self).map_or(0, |class| {
            let mut kept = self.objects.of_receiver.borrow_mut();
            let of_class = kept.entry(class);
            *of_class.or_insert_with_key(|class| c.speaks_for_receiver(class, project))
        });
        (all, all & own)
    }

    /// Keep what the call at [`Self::pos`] announces.
    pub(super) fn keep_announced(&mut self, announced: &Announced) {
        let every = announced.every.unwrap_or(0);
        let own = announced.any.unwrap_or(0) & !every;
        let recv = announced.recv.filter(|_| own != 0);
        let on = recv.and_then(|v| self.object_of(v));
        for (contracts, on) in [(every, None), (own, Some(on))] {
            self.announce(contracts, on);
        }
    }

    /// Keep that the call at [`Self::pos`] announces `contracts`: `on` its receiver, or for every
    /// object.
    pub(super) fn announce(&mut self, contracts: u64, on: Option<Holders>) {
        let at = self.pos;
        if let Some(events) = self.events.as_mut().filter(|_| contracts != 0) {
            (events.invalidators).push(Invalidator { at, contracts, on });
        }
    }

    /// The objects `call` hands its callee, with the parameters they bind (`args`), or any
    /// object where it unpacks arguments (`unpacks`).
    pub(super) fn handed_objects(
        &self,
        call: &Call<'_>,
        args: &[(u8, VarId)],
        unpacks: bool,
    ) -> Vec<Handed> {
        if unpacks {
            return vec![ANY_HANDED];
        }
        let bit = |p: u8| 1u64.checked_shl(u32::from(p)).unwrap_or(0);
        let bound = args.iter().map(|&(p, v)| (bit(p), v));
        let named = (call.kwargs.iter().map(|(_, v)| *v))
            .filter(|v| args.iter().all(|(_, bound)| bound != v))
            .map(|v| (0, v));
        (bound.chain(named))
            .map(|(params, v)| Handed {
                params,
                object: self.object_of(v),
                reaches: (self.roots_of(v)).and_then(|(on, _)| self.with_contents(on)),
            })
            .filter(|h| h.reaches.as_ref().is_none_or(|on| !on.is_empty()))
            .collect()
    }

    /// An API that runs a callable the call at [`Self::pos`] hands it (`map(f, items)`,
    /// `sync_to_async(f)(x)`) may hand it any object, unless the call shows (`shown`) the
    /// arguments (`asyncio.to_thread(f, x)`).
    pub(super) fn keep_unshown_arguments(&mut self, shown: bool) {
        let events = self.events.as_mut().filter(|_| !shown);
        let calls = events.into_iter().flat_map(|e| &mut e.calls).rev();
        let made_here = calls.take_while(|call| call.at == self.pos);
        made_here.for_each(|call| call.handed.push(ANY_HANDED));
    }

    /// What follows each point of the function that matters to `MUT208` ([`invalidation::analyze`]),
    /// those of its project calls kept on their sites.
    pub(super) fn invalidation_flow(&mut self, events: Events) -> FuncFlow {
        let contracts = self.contracts.map_or(0, |c| c.invalidations());
        let suppresses = |exit: &WithExit<'_>| {
            let taken = exit.suppressed(self.shape, self.cx, self.cx.project);
            let mut classes = taken.iter().flatten().flatten();
            classes.any(|c| {
                let name = c.strip_prefix("builtins.").unwrap_or(c);
                ANY_EXCEPTION.contains(&name)
            })
        };
        let may_raise = |kind: &InstKind| match resolve_inst(self.cx, &self.types, kind) {
            Callee::External(symbol) => self.cx.kb.may_raise(&symbol),
            _ => false,
        };
        let known = invalidation::Exceptions {
            suppresses: &suppresses,
            may_raise: &may_raise,
        };
        let (flow, calls) = invalidation::analyze(self.shape, events, contracts, known);
        for (site, flow) in calls {
            self.sites[site].flow = Some(Box::new(flow));
        }
        flow
    }

    /// The object `var` holds, by the places the function got it from: what an attribute, an
    /// item, or an iteration gives is told by the object it is read from and what that holds.
    pub(super) fn object_of(&self, var: VarId) -> Holders {
        let (on, read) = self.roots_of(var)?;
        let on = if read { self.with_contents(on)? } else { on };
        (!on.is_empty()).then_some(on)
    }

    /// The objects `on` with those they hold, and what these hold.
    fn with_contents(&self, on: BTreeSet<Root>) -> Holders {
        let contents = self.objects.contents.get_or_init(|| self.contents());
        let mut all: BTreeSet<&Root> = BTreeSet::new();
        let held = |root, out: &mut Vec<_>| {
            out.extend(contents.get(root).into_iter().flatten().flatten());
        };
        let open = reach(&self.objects.budget, &on, held, |root| {
            all.insert(root);
            if contents.get(root) == Some(&None) || all.len() > MAX_HOLDERS {
                Visit::Stop(())
            } else {
                Visit::Expand
            }
        });
        (open.open_means(Some(())).is_none()).then(|| all.into_iter().cloned().collect())
    }

    /// By object: those the function makes it of or stores in its attributes and items; `None`
    /// for any object.
    fn contents(&self) -> FxHashMap<Root, Holders> {
        let mut out: FxHashMap<Root, Holders> = FxHashMap::default();
        for inst in self.f.blocks.iter().flat_map(|b| &b.insts) {
            let (into, values) = match &inst.kind {
                InstKind::AttrStore { obj, value, .. }
                | InstKind::SubscriptStore { obj, value, .. } => (*obj, vec![*value]),
                InstKind::MethodCall {
                    recv, method, args, ..
                } if CHANGING_METHODS.contains(&method.as_str()) => (*recv, args.clone()),
                made => match made.dst() {
                    Some(v) if matches!(self.root(v), Found::Root(Root::Var(_))) => {
                        (v, made.operands())
                    }
                    _ => continue,
                },
            };
            let values = values.into_iter().filter(|v| !self.makes_new(Some(*v)));
            let values: Option<Vec<_>> = values.map(|v| Some(self.roots_of(v)?.0)).collect();
            let values: Holders = values.map(|each| each.into_iter().flatten().collect());
            for root in self.roots_of(into).into_iter().flat_map(|(on, _)| on) {
                let held = out.entry(root).or_insert_with(|| Some(BTreeSet::new()));
                let all = held.take().zip(values.clone()).map(|(mut all, more)| {
                    all.extend(more);
                    all
                });
                *held = all.filter(|all| all.len() <= MAX_HOLDERS);
            }
        }
        out
    }

    /// The roots `var` is read from, and whether an attribute, an item or an iteration of one is
    /// read; `None` when one is the result of another call, which may be any object, or past the
    /// budget.
    fn roots_of(&self, var: VarId) -> Option<(BTreeSet<Root>, bool)> {
        let shape = self.shape;
        let through = |v: VarId| {
            let inst = shape
                .inst(v)
                .filter(|_| !self.same_objects.contains_key(&v))?;
            super::reached_through(&inst.kind).map(|(_, src)| (&inst.kind, src))
        };
        let own = |v: VarId| Roots {
            on: match self.root(v) {
                Found::Root(root) => Some(BTreeSet::from([root])),
                Found::Any => None,
                Found::Through | Found::NoObject => Some(BTreeSet::new()),
            },
            read: through(v).is_some_and(|(kind, _)| !matches!(kind, InstKind::Copy { .. })),
        };
        let sources = |v: VarId, out: &mut Vec<VarId>| {
            if let Def::Phi(b, i) = shape.def(v) {
                let phi = &self.f.block(b).phis[i as usize];
                out.extend(phi.incoming.iter().map(|(_, v)| *v));
            } else {
                out.extend(
                    self.same_objects
                        .get(&v)
                        .copied()
                        .or(through(v).map(|t| t.1)),
                );
            }
        };
        let found = (self.objects.roots).ask(&self.objects.budget, var, own, sources);
        let found = found.map(Some).open_means(None)?;
        found.on.clone().map(|on| (on, found.read))
    }

    fn root(&self, v: VarId) -> Found {
        let shape = self.shape;
        let inst = match shape.def(v) {
            Def::Phi(..) => return Found::Through,
            _ => match shape.inst(v) {
                Some(inst) => &inst.kind,
                // A parameter.
                None => return Found::Root(Root::Var(v)),
            },
        };
        if self.same_objects.contains_key(&v) || super::reached_through(inst).is_some() {
            return Found::Through;
        }
        match inst {
            InstKind::LoadGlobal { name, .. } => {
                Found::Root(Root::Global(self.cx.global_fqn(name)))
            }
            InstKind::LoadDeref { name, .. } => Found::Root(Root::Captured(name.clone())),
            InstKind::AllocBuiltin { .. } | InstKind::DictLiteral { .. } => {
                Found::Root(Root::Var(v))
            }
            InstKind::Call { callee_var, .. } if self.makes_new(*callee_var) => {
                Found::Root(Root::Var(v))
            }
            InstKind::Const { .. }
            | InstKind::BinOp { .. }
            | InstKind::Compare { .. }
            | InstKind::UnaryOp { .. }
            | InstKind::BuildString { .. }
            | InstKind::Format { .. } => Found::NoObject,
            _ => Found::Any,
        }
    }

    /// Whether calling `callee` makes a new instance of a project class.
    fn makes_new(&self, callee: Option<VarId>) -> bool {
        let class = callee.and_then(|v| match self.val(v) {
            Some(crate::resolver::Val::Ref(class)) => Some(class),
            _ => None,
        });
        class.is_some_and(|class| {
            let project = self.cx.project;
            project.is_project_class(class) && !project.may_reuse_instances(class, self.cx.asker())
        })
    }
}

/// What a value is among the objects of a function.
enum Found {
    Root(Root),
    /// What another value holds.
    Through,
    /// A number, a string, or another value no attribute is written on.
    NoObject,
    /// It may be any object.
    Any,
}
