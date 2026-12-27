//! The state a function's own body changes that outlives its call, and what it hands of it to its
//! calls ([`SharedStateFacts`]): the roots of the object each change changes, found by one walk.

use super::object_steps::ObjectAt;
use super::{Bindings, Call, Extractor, reached_through};
use crate::environment::AccessKind;
use crate::resolver::accessors::defined_as;
use crate::resolver::{Callee, FunctionDecl, Val, func_qualname};
use crate::{
    CallTarget, CellChange, FuncKey, GivenState, HandedState, Lender, SharedState, ownership,
    raises,
};
use heki_ast::Span;
use heki_ir::walk::{Answer, Budget, Closure, Def, Join, KeySet, Use, Visit, reach};
use heki_ir::{BlockId, InstKind, IrFunction, Terminator, VarId};
use std::borrow::Cow;
use std::collections::BTreeSet;
use std::iter::repeat;

/// How many states the variables of a function that nested functions read may be said to hold,
/// all of which each call of one is handed. Of a variable past them, heki does not know the
/// objects.
const HELD_IN_CELLS: usize = 64;

impl<'a> Extractor<'a> {
    /// The module globals and closure cells the object `at` may be reached from: the
    /// loads of globals and of the enclosing functions' variables (in the module body, the values
    /// it binds to the module's names) it is reached from along the steps of [`Self::reach`],
    /// and, when [`ObjectAt::outer`], the others of [`Root`]; open past the function's budget.
    fn global_roots(&self, at: ObjectAt<'a>) -> Answer<std::rc::Rc<KeySet<Root<'a>>>> {
        let own = |at| self.own_roots(at);
        let steps = |at, out: &mut Vec<_>| self.root_steps(at, |s| out.push(s));
        self.roots.ask(self.state_budget(at), at, own, steps)
    }

    /// The budget of the walks from `at`: those only a contract asks for have one of their own,
    /// so that no contract changes what the others find.
    fn state_budget(&self, at: ObjectAt<'a>) -> &Budget {
        match at.outer {
            true => &self.outer_budget,
            false => &self.walk_budget,
        }
    }

    /// The roots of [`Self::global_roots`] the value `v` itself is: the load of a global or of
    /// an enclosing function's variable, and in the module body a value bound to a module name.
    fn own_roots(&self, at: ObjectAt<'a>) -> KeySet<Root<'a>> {
        let (f, shape, v) = (self.f, self.shape, at.var);
        let mut roots = KeySet::new();
        if at.outer && self.is_scalar(v) {
            return roots;
        }
        if let Some(inst) = shape.inst(v) {
            if let Some((_, name)) = self.global_load(&inst.kind) {
                roots.insert(Root::Global(name));
            } else if let InstKind::LoadDeref { name, .. } = &inst.kind {
                let param = at.outer.then(|| self.cell_param(name)).flatten();
                roots.insert(param.map_or(Root::Cell(name), |p| Root::Param(p, at.is_below())));
            }
        }
        // What a module body binds to a name of its own is no older object, but what it imports.
        if f.is_module_body
            && (!at.outer
                || shape
                    .inst(v)
                    .is_some_and(|i| matches!(i.kind, InstKind::Import { .. })))
        {
            for u in shape.readers(v) {
                if let Use::Inst(b, i) = *u
                    && let InstKind::StoreGlobal { name, value } =
                        &f.block(b).insts[i as usize].kind
                    && *value == v
                {
                    roots.insert(Root::Global(name));
                }
            }
        }
        if at.outer {
            (self.outer_root(at).into_iter()).for_each(|root| {
                roots.insert(root);
            });
        }
        roots
    }

    /// The root the value `at` itself is besides the module's own names and the variables of the
    /// enclosing functions.
    fn outer_root(&self, at: ObjectAt<'a>) -> Option<Root<'a>> {
        let v = at.var;
        if let Some(Val::Class(class)) = self.val(v).map(Val::closed)
            && self.cx.project.is_project_class(class)
            && !class.contains("<locals>")
        {
            return Some(Root::Class(v));
        }
        let Def::Inst(b, i) = self.shape.def(v) else {
            // A comprehension's function is given its first iterable alone.
            let p = match self.param_position(v) {
                None if self.f.var_name(v) == Some(".0") => 0,
                p => p?,
            };
            // What `*args` and `**kwargs` bind is new, not what it holds.
            let packs =
                (self.f.params.get(usize::from(p))).is_some_and(|p| p.is_vararg || p.is_kwarg);
            return (at.is_below() || !packs).then_some(Root::Param(p, at.is_below()));
        };
        let kind = &self.f.block(b).insts[i as usize].kind;
        if matches!(kind, InstKind::Import { .. }) || self.names_library(kind) {
            return Some(Root::Named(v));
        }
        if let InstKind::AttrLoad { obj, attr, .. } = kind
            && let Some(Val::Inst(class, _)) = self.val(*obj).map(Val::closed)
            && self.cx.project.instances_share(class, attr)
        {
            return Some(Root::Class(*obj));
        }
        let hands_out = self.construction(kind).is_none()
            && self.part_handed_back(kind).is_none()
            && match self.called_at(b, i)?.as_ref() {
                Callee::Project(..) => true,
                Callee::External(s) => ownership::KEPT_OBJECT_CALLS.contains(&s.as_str()),
                _ => false,
            };
        hands_out.then_some(Root::Result(b, i, at.is_below()))
    }

    /// What the instruction at `i` in block `b` calls, a generator expression its own function.
    fn called_at(&self, b: BlockId, i: u32) -> Option<Cow<'_, Callee>> {
        match &self.f.block(b).insts[i as usize].kind {
            InstKind::MakeGenExpr { func_id, .. } => {
                func_id.map(|id| Cow::Owned(self.child_callee(id)))
            }
            _ => (self.callees.get(&(b, i as usize))).map(Cow::Borrowed),
        }
    }

    /// Whether `kind` reads a member of a module or a class of the library by its name
    /// (`sys.path`): what is changed below it is that object, not the module.
    pub(super) fn names_library(&self, kind: &InstKind) -> bool {
        let InstKind::AttrLoad { dst, .. } = kind else {
            return false;
        };
        matches!(self.val(*dst), Some(Val::Ref(fqn))
            if matches!(self.cx.project.symbol(fqn), crate::resolver::Symbol::External))
    }

    /// The objects the object `at` is reached from in one step of [`Self::reach`], each given to
    /// `step`, or when [`ObjectAt::outer`] in one of [`Self::object_steps`].
    fn root_steps(&self, at: ObjectAt<'a>, mut step: impl FnMut(ObjectAt<'a>)) {
        if at.outer {
            return self.object_steps(at, step);
        }
        match self.shape.def(at.var) {
            Def::Inst(b, i) => {
                let from = reached_through(&self.f.block(b).insts[i as usize].kind);
                if let Some((_, src)) = from.filter(|(dst, _)| *dst == at.var) {
                    step(ObjectAt::by(src));
                }
            }
            Def::Phi(b, i) => (self.f.block(b).phis[i as usize].incoming.iter())
                .for_each(|(_, v)| step(ObjectAt::by(*v))),
            Def::Param | Def::None => {}
        }
    }

    /// The shared state the object `var` holds may be reached from ([`Reached`]): the question
    /// of [`Self::global_roots`] kept to one name, so that no value keeps a set of names. A
    /// closure cell whose owner heki cannot find counts as a module global
    /// ([`Self::cell_state`]). Past the function's budget, more than one state with a module
    /// global among them.
    fn reached_state(&self, at: ObjectAt<'a>) -> Reached {
        let own = |at| {
            let mut reached = Reached::None;
            for state in (self.own_roots(at).iter()).flat_map(|root| self.root_states(*root)) {
                reached.join(&Reached::One(state));
            }
            reached
        };
        let steps = |at, out: &mut Vec<_>| self.root_steps(at, |s| out.push(s));
        (self.global_reach.ask(&self.walk_budget, at, own, steps))
            .map(|reached| (*reached).clone())
            .open_means(Reached::Many { global: true })
    }

    /// The shared state of the root `root` ([`Self::shared_states`]): one state, but for a call
    /// that may run several functions.
    fn root_states(&self, root: Root<'_>) -> Vec<SharedState> {
        let name = |v: VarId| match self.val(v).map(Val::closed) {
            Some(Val::Class(fqn) | Val::Ref(fqn)) => Some(self.cx.project.canonical(fqn)),
            Some(Val::Inst(class, _)) if matches!(root, Root::Class(_)) => {
                Some(self.cx.project.canonical(class))
            }
            _ => None,
        };
        let one = match root {
            Root::Global(name) => SharedState::Global(name.to_owned()),
            Root::Cell(name) => self.cell_state(name, false),
            Root::Class(v) => SharedState::Class(name(v).unwrap_or_default()),
            Root::Named(v) => SharedState::Global(name(v).unwrap_or_default()),
            Root::Param(param, below) => SharedState::Param { param, below },
            Root::Result(b, i, below) => {
                let callee = self.called_at(b, i);
                let Some(Callee::Project(funcs, _)) = callee.as_deref() else {
                    return vec![SharedState::Elsewhere(None)];
                };
                let site = self.f.block(b).insts[i as usize].span;
                let lender = |func: &FuncKey| Lender {
                    func: func.clone(),
                    site,
                    below,
                };
                let lenders = funcs.iter().map(lender);
                return lenders.map(|l| SharedState::Elsewhere(Some(l))).collect();
            }
        };
        vec![one]
    }

    /// Which of the facts of the shared state are asked for: of the objects a global or a closure
    /// cell holds (`false`), of every object older than the call (`true`, [`crate::OuterState`]).
    pub(super) fn state_depths(&self) -> impl Iterator<Item = bool> + use<> {
        let asked = [self.opt_in.shared_state, self.opt_in.outer_state];
        [false, true]
            .into_iter()
            .filter(move |outer| asked[usize::from(*outer)])
    }

    /// A change, at `span`, of state that outlives the call.
    pub(super) fn change_state(&mut self, state: SharedState, span: Span) {
        for outer in self.state_depths() {
            if !outer {
                match &state {
                    SharedState::Cell(cell) => {
                        self.summary.shared_state_mut().cells.push(cell.clone());
                    }
                    _ => self.changes_a_global(),
                }
            }
            let f = self.summary.shared_state_mut();
            f.changed_mut(outer).push((state.clone(), span));
        }
    }

    fn changes_a_global(&mut self) {
        self.effect_point(raises::Targets {
            globals: true,
            ..raises::Targets::default()
        });
        self.summary.shared_state_mut().globals = true;
    }

    /// A change of the module global `name` or of its object.
    pub(super) fn change_global(&mut self, name: &str, span: Span) {
        self.change_state(SharedState::Global(name.to_owned()), span);
    }

    /// Rebinding or deleting the module global `name`: a change of shared state, except in the
    /// module body, whose bindings define the module's names.
    pub(super) fn bind_global(&mut self, name: &str, span: Span) {
        if !self.f.is_module_body {
            self.change_global(name, span);
            let module = self.key.module.clone();
            self.namespace_access(&module, name, AccessKind::NamespaceWrite(None), span);
        }
    }

    /// A change of the closure cell of the enclosing functions' variable `name`: rebinding it
    /// (`rebinds`) or changing its object in place. A cell whose owner heki cannot find counts
    /// as a module global.
    pub(super) fn change_cell(&mut self, name: &str, rebinds: bool, span: Span) {
        let state = self.cell_state(name, rebinds);
        self.change_state(state, span);
    }

    /// The shared state of the enclosing functions' variable `name` ([`Self::change_cell`]).
    pub(super) fn cell_state(&self, name: &str, rebinds: bool) -> SharedState {
        self.cell_owner(name)
            .map_or(SharedState::Global(name.to_owned()), |owner| {
                SharedState::Cell(CellChange {
                    owner,
                    name: name.to_owned(),
                    rebinds,
                })
            })
    }

    /// The shared state the object `at` may be reached from: each module global and
    /// closure cell, or, when the walk is open past its budget, a module global whose name is not
    /// known (an empty name).
    fn shared_states(&self, at: ObjectAt<'a>) -> Vec<SharedState> {
        match self.global_roots(at) {
            // Each reader of a set of roots keeps a list of its own.
            Answer::Known(roots) if !at.outer || self.outer_budget.take(roots.len()) => {
                let states = roots.iter().flat_map(|root| self.root_states(*root));
                states.collect()
            }
            _ => vec![SharedState::Global(String::new())],
        }
    }

    /// The enclosing function whose variable `name` is (the nearest one whose nested functions
    /// capture it), by qualname.
    fn cell_owner(&self, name: &str) -> Option<String> {
        self.cx
            .ir()
            .enclosing_functions(self.f)
            .map(func_qualname)
            .find(|outer| self.cx.captures(outer, name))
            .map(str::to_owned)
    }

    /// The shared state, of every object older than the call when `outer`, the call at `site`
    /// hands to its project callee `callee`: the receiver `recv` (parameter 0) and the arguments
    /// `bound` (parameter, variable).
    pub(super) fn handed(
        &self,
        outer: bool,
        site: Span,
        callee: &FuncKey,
        recv: Option<VarId>,
        bound: &[(u8, VarId)],
    ) -> Vec<HandedState> {
        let args = recv
            .map(|r| (0, r))
            .into_iter()
            .chain(bound.iter().copied());
        let args = args.flat_map(|(param, var)| {
            let states = self.given_states(var, outer).into_iter();
            states.map(move |state| (param, state))
        });
        let cells = outer.then(|| self.handed_cells(callee));
        args.chain(cells.into_iter().flatten())
            .map(|(param, GivenState { state, below })| HandedState {
                site,
                callee: HandedState::callee(callee),
                param,
                state,
                below,
            })
            .collect()
    }

    /// The object the construction `call` hands `init`: what the project's `__new__` gives back,
    /// a new one where the class has none.
    pub(super) fn handed_new(&self, call: &Call<'_>, init: &FuncKey) -> Option<HandedState> {
        let (class, site, below) = (call.constructs.as_ref()?, call.span, false);
        let func = (self.cx.project).mro_definition(class, "__new__", false)?;
        Some(HandedState {
            site,
            callee: HandedState::callee(init),
            param: 0,
            state: SharedState::Elsewhere(Some(Lender { func, site, below })),
            below,
        })
    }

    /// The variables of the functions around this one, the outermost first, and of itself, which
    /// the functions nested in them read, each with its function. A position past the parameters
    /// stands for each, so that a call hands their objects as it does its arguments, and the last
    /// for all past it.
    fn cells(&self) -> impl Iterator<Item = (&'a IrFunction, &'a str, u8)> + use<'a> {
        let mut around: Vec<_> = self.cx.ir().enclosing_functions(self.f).collect();
        around.reverse();
        let of = |f: &'a IrFunction| f.captured_vars.iter().map(move |name| (f, name.as_str()));
        let positions = HandedState::CELLS.chain(repeat(HandedState::CELLS.end - 1));
        (around.into_iter().chain([self.f]).flat_map(of))
            .zip(positions)
            .map(|((f, name), param)| (f, name, param))
    }

    /// The position of the variable `name` of the nearest enclosing function that has one
    /// ([`Self::cells`]).
    fn cell_param(&self, name: &str) -> Option<u8> {
        let around = self.cells().filter(|(f, ..)| f.id != self.f.id);
        around.filter(|c| c.1 == name).last().map(|c| c.2)
    }

    /// What a call hands the function `callee` of the variables of the functions around it: those
    /// of this function and of the ones around both. Of the others, heki does not know the
    /// objects.
    fn handed_cells(&self, callee: &FuncKey) -> Vec<(u8, GivenState)> {
        let Some((parent, _)) = callee.qualname.rsplit_once(".<locals>.") else {
            return Vec::new();
        };
        let nests = |owner: &str, name: &str| {
            let below = name.strip_prefix(owner);
            below.is_some_and(|rest| rest.is_empty() || rest.starts_with(".<locals>."))
        };
        let here = callee.module == self.key.module;
        let shared = |(f, ..): &(&IrFunction, _, _)| here && nests(func_qualname(f), parent);
        let shared = self.cells().filter(shared).count();
        let whole = |state| GivenState {
            state,
            below: false,
        };
        let held = self.held_in_cells.get_or_init(|| {
            let bound = crate::infer::cell_bindings(self.f);
            let mut held: Vec<(usize, u8, GivenState)> = Vec::new();
            for (at, (f, name, param)) in self.cells().enumerate() {
                let (own, below) = (f.id == self.f.id, false);
                let mut given: BTreeSet<GivenState> = match bound.get(name).filter(|_| own) {
                    Some(vars) => (vars.iter().flat_map(|v| self.given_states(*v, true))).collect(),
                    None => [whole(SharedState::Param { param, below })].into(),
                };
                if held.len() + given.len() > HELD_IN_CELLS {
                    given = [whole(SharedState::Elsewhere(None))].into();
                }
                for given in given {
                    if !held.iter().any(|(_, p, g)| (*p, g) == (param, &given)) {
                        held.push((at, param, given));
                    }
                }
            }
            held
        });
        let shared_with = held.iter().filter(|(at, ..)| *at < shared);
        let mut handed: Vec<_> =
            (shared_with.map(|(_, param, given)| (*param, given.clone()))).collect();
        if !here || !nests(parent, &self.key.qualname) {
            let others = HandedState::CELLS.skip(shared);
            handed.extend(others.map(|param| (param, whole(SharedState::Elsewhere(None)))));
        }
        handed
    }

    /// Hand the first iterable of a comprehension or generator expression to its own function,
    /// `child`.
    pub(super) fn hand_iterable(&mut self, child: &Callee, iterable: VarId, site: Span) {
        let handed = match child {
            Callee::Project(funcs, _) if self.opt_in.outer_state => {
                self.handed(true, site, &funcs[0], None, &[(0, iterable)])
            }
            _ => Vec::new(),
        };
        if !handed.is_empty()
            && let Some(CallTarget::Project(made)) = self.sites.last_mut().map(|s| &mut s.target)
        {
            made.iter_mut().for_each(|bc| bc.new_params &= !1);
            (self.summary.shared_state_mut().handed_mut(true)).extend(handed);
        }
    }

    /// The states the object `var` holds may be of, and, when `outer`, the others the objects
    /// below it may be of.
    fn given_states(&self, var: VarId, outer: bool) -> Vec<GivenState> {
        let given = |below: bool| {
            let at = match outer {
                true => ObjectAt::by(var).outer().or_below(below),
                false => ObjectAt::by(var),
            };
            let states = self.shared_states(at).into_iter();
            states.map(move |state| GivenState { state, below })
        };
        let mut all: Vec<GivenState> = given(false).collect();
        if outer {
            // The objects below a new result may be older than it.
            let known = |state: &SharedState| {
                let whole = |g: &&GivenState| !matches!(g.state, SharedState::Elsewhere(Some(_)));
                (all.iter().filter(whole)).any(|g| g.state.clone().below() == *state)
            };
            let more: Vec<GivenState> = given(true).filter(|g| !known(&g.state)).collect();
            all.extend(more);
        }
        all
    }

    /// The states the object the function gives back may be of, and those the objects below it
    /// may be of ([`crate::OuterState::gives`]). What a decorator puts in its place is not
    /// known, and a result kept for later calls is held by them too. Nobody gets what the setter
    /// or the deleter of a property gives back.
    pub(super) fn give_back(&mut self) {
        let unread = self.f.is_module_body || defined_as(self.f).is_some();
        if !self.opt_in.outer_state || unread {
            return;
        }
        let s = &self.summary;
        let replaced = s.decorator_may_replace() && !s.makes_context_manager;
        let kept = if s.cached_property.is_some() {
            Some(SharedState::Param {
                param: 0,
                below: true,
            })
        } else {
            (s.result_cache.is_some() || replaced).then_some(SharedState::Elsewhere(None))
        };
        let below = false;
        let mut gives: Vec<GivenState> = (kept.into_iter())
            .map(|state| GivenState { state, below })
            .collect();
        for block in &self.f.blocks {
            if let Terminator::Return(Some(v)) = block.terminator {
                gives.extend(self.given_states(v, true));
            }
            for inst in &block.insts {
                // What a generator yields is below the iterator a call of it gives.
                let (InstKind::Yield { value: Some(v), .. } | InstKind::YieldFrom { value: v, .. }) =
                    inst.kind
                else {
                    continue;
                };
                let yielded = self.given_states(v, true).into_iter();
                gives.extend(yielded.map(|g| GivenState { below: true, ..g }));
            }
        }
        if !gives.is_empty() {
            self.summary.shared_state_mut().outer_mut().gives = gives;
        }
    }

    /// The module globals the call hands its project callee `key` (`decl`, whose first
    /// positional argument binds parameter `offset`) through the defaults `globals` that
    /// name them ([`ProjectDecls::default_globals`]): a default is evaluated once, where the
    /// function is defined, so a call leaving its parameter unbound hands the global itself. A
    /// global of another module is named with that module (`pkg.m._seen`).
    pub(super) fn handed_defaults(
        &self,
        call: &Call<'_>,
        (key, decl, offset): (&FuncKey, &FunctionDecl, usize),
        passing: &Bindings<'_>,
        globals: &[(u8, Box<str>)],
    ) -> Vec<HandedState> {
        let own = key.module == self.cx.module_name();
        passing
            .unbound_defaults(call, decl, offset, globals)
            .map(|(param, name)| HandedState {
                site: call.span,
                callee: HandedState::callee(key),
                param,
                state: SharedState::Global(if own {
                    name.to_owned()
                } else {
                    format!("{}.{name}", key.module)
                }),
                below: false,
            })
            .collect()
    }

    /// A change of the object `var` holds, at `span`: a change of the global or closure cell it
    /// is reached from, if any. Whether it changes a module global is known here, where its
    /// effect point is ([`Self::reached_state`]). Which states it changes is found once the
    /// body is read ([`Self::add_object_changes`]).
    pub(super) fn change_object(&mut self, var: VarId, span: Span) {
        let at = ObjectAt::by(var);
        if self.opt_in.outer_state {
            // The facts of the parameters ([`crate::EffectSummary::mutates_params`]) hold the
            // change of this one, but of no object the function put in it.
            let held = self.param_alias.get(&var).map(|(param, _)| *param);
            self.outer_changes.push((at.outer(), held, span));
        }
        if self.opt_in.shared_state {
            let reached = self.reached_state(at);
            if reached.global() {
                self.changes_a_global();
            }
            let recorded = self.summary.shared_state.as_deref();
            let before = recorded.map_or(0, |f| f.changed.len());
            self.object_changes.push((at, span, before, reached));
        }
    }

    /// The changes of shared state of the objects [`Self::change_object`] recorded: each module
    /// global and closure cell an object may be reached from ([`Self::shared_states`]), with
    /// the span of the first change that reaches it, which is the change of it
    /// [`SharedStateFacts::normalize`] keeps. One walk over the changes in the order of their
    /// spans visits each value once: a value an earlier change reached was changed there
    /// first, and so was each value it is reached from. Each change of state goes where its
    /// object change was recorded among the other changes of state, which decides the change
    /// `normalize` keeps of two at one start. Past the budget, each change the walk did not
    /// finish keeps the state it was found to reach when it was recorded ([`Reached::states`]).
    ///
    /// Of the objects older than the call ([`crate::OuterState`]), every change is one of each
    /// state its object may be of: a contract judges and counts the places.
    pub(super) fn add_object_changes(&mut self) {
        // An answer kept while the body was read may miss what the calls after it give.
        self.roots = Closure::new();
        for (at, held, span) in std::mem::take(&mut self.outer_changes) {
            let unseen = |state: &SharedState| !matches!(state, SharedState::Param { param, .. } if Some(*param) == held);
            let states = self.shared_states(at).into_iter().filter(unseen);
            let changed = states.map(|state| (state, span));
            (self.summary.shared_state_mut().changed_mut(true)).extend(changed);
        }
        let mut changes = std::mem::take(&mut self.object_changes);
        changes.sort_by_key(|&(_, span, ..)| span.start);
        let mut found: Vec<(usize, SharedState, Span)> = Vec::new();
        let mut current = 0;
        let next = |node: ChangeNode<'a>, out: &mut Vec<ChangeNode<'a>>| match node {
            ChangeNode::Change(i) => out.push(ChangeNode::Value(changes[i].0)),
            ChangeNode::Value(at) => self.root_steps(at, |s| out.push(ChangeNode::Value(s))),
        };
        let visit = |node: ChangeNode<'a>| {
            match node {
                ChangeNode::Change(i) => current = i,
                ChangeNode::Value(at) => {
                    let (_, span, before, _) = changes[current];
                    let roots = self.own_roots(at);
                    let states = roots.iter().flat_map(|root| self.root_states(*root));
                    found.extend(states.map(|state| (before, state, span)));
                }
            }
            Visit::<()>::Expand
        };
        let starts = (0..changes.len()).map(ChangeNode::Change);
        let done = match reach(&self.walk_budget, starts, next, visit) {
            Answer::Known(_) => changes.len(),
            Answer::Open => current,
        };
        found.extend(
            (changes[done..].iter()).flat_map(|(_, span, before, reached)| {
                (reached.states()).map(move |state| (*before, state, *span))
            }),
        );
        if found.is_empty() {
            return;
        }
        found.sort_by_key(|&(before, ..)| before);
        let f = self.summary.shared_state_mut();
        // A change kept as more than one closure cell reads as a module global.
        f.globals |= (found.iter()).any(|(_, state, _)| matches!(state, SharedState::Global(_)));
        f.cells
            .extend(found.iter().filter_map(|(_, state, _)| match state {
                SharedState::Cell(cell) => Some(cell.clone()),
                _ => None,
            }));
        let changed = &mut f.changed;
        // A recorded object change goes before the change of state that was recorded at its
        // count of changes.
        let mut all: Vec<(usize, (SharedState, Span))> = std::mem::take(changed)
            .into_iter()
            .enumerate()
            .map(|(i, change)| (2 * i + 1, change))
            .chain(
                found
                    .into_iter()
                    .map(|(before, state, span)| (2 * before, (state, span))),
            )
            .collect();
        all.sort_by_key(|&(order, _)| order);
        *changed = all.into_iter().map(|(_, change)| change).collect();
    }
}

/// A recorded change of an object: the object, the span, how many changes of shared state were
/// recorded before it ([`Extractor::add_object_changes`]), and the state it was found to reach.
pub(super) type ObjectChange<'a> = (ObjectAt<'a>, Span, usize, Reached);

/// The shared state a value may be reached from ([`Extractor::reached_state`]), kept to one
/// name so that the fact of each value is one step to join.
#[derive(Debug, Clone, PartialEq, Default)]
pub(super) enum Reached {
    /// No module global and no closure cell.
    #[default]
    None,
    /// This one state.
    One(SharedState),
    /// More than one state, a module global among them or not.
    Many { global: bool },
}

impl Reached {
    /// Whether a module global is among the states.
    fn global(&self) -> bool {
        match self {
            Reached::None => false,
            Reached::One(state) => matches!(state, SharedState::Global(_)),
            Reached::Many { global } => *global,
        }
    }

    /// The states a change of an object reached this way changes: the one state, or for more
    /// than one a module global whose name is not known (an empty name), as in
    /// [`Extractor::shared_states`].
    fn states(&self) -> impl Iterator<Item = SharedState> + '_ {
        let state = match self {
            Reached::None => None,
            Reached::One(state) => Some(state.clone()),
            Reached::Many { .. } => Some(SharedState::Global(String::new())),
        };
        state.into_iter()
    }
}

impl Join for Reached {
    fn join(&mut self, other: &Self) -> bool {
        let joined = match (&*self, other) {
            (_, Reached::None) => return false,
            (Reached::None, _) => other.clone(),
            (Reached::One(a), Reached::One(b)) if a == b => return false,
            _ => Reached::Many {
                global: self.global() || other.global(),
            },
        };
        let grew = joined != *self;
        *self = joined;
        grew
    }
}

/// A node of the walk of [`Extractor::add_object_changes`]: a recorded change of an object, by
/// its index, or a value it is reached from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum ChangeNode<'a> {
    Change(usize),
    Value(ObjectAt<'a>),
}

/// Where an object that outlives the call is held ([`Extractor::global_roots`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Root<'a> {
    /// A module global, by name.
    Global(&'a str),
    /// The closure cell of an enclosing function's variable, by name.
    Cell(&'a str),
    /// What an import of the function binds, or a member of the library, by its name.
    Named(VarId),
    /// The class object the value is, or the class of the instance it is.
    Class(VarId),
    /// The result of the call at this place of a function that may hand out an object it did
    /// not make ([`SharedState::Elsewhere`]), or an object below it.
    Result(BlockId, u32, bool),
    /// The object of a parameter, or one below it.
    Param(u8, bool),
}
