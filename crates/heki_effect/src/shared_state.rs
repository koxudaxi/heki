//! The state a function changes that outlives its call, or that its caller may see
//! ([`EffectSummary::shared_state`]).
//!
//! [`EffectSummary::shared_state`]: crate::EffectSummary::shared_state

use crate::{BoundCallee, EffectSummary, FuncKey, Origins, ProjectIndex};
use heki_ast::Span;
use heki_ir::walk::{Budget, Closure, Join};
use rustc_hash::FxBuildHasher;
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::collections::BTreeSet;
use std::hash::BuildHasher;
use std::ops::Range;

/// The shared state a function changes ([`EffectSummary::shared_state`]). The lists are sorted
/// and hold each entry once ([`SharedStateFacts::normalize`]); most hold one or two entries, so
/// they are vectors of their exact length.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SharedStateFacts {
    /// The module globals and the closure cells of enclosing functions the function's own body
    /// rebinds, deletes, or changes in place (an object reached from one through attributes,
    /// items, iteration, and element accessors: `CACHE.clear()`, `REGISTRY[k] = v`,
    /// `settings.DEBUG = True`), each with the span of its first change. A local fact, never
    /// propagated.
    pub changed: Vec<(SharedState, Span)>,
    /// The function's body, or a body that runs in it, changes a module global (propagated).
    pub globals: bool,
    /// The closure cells the function's body, or a body that runs in it, changes, except those
    /// of its own variables that stay inside its call: a variable it rebinds through a nested
    /// function, or one it binds only to new containers (`new_cells`; propagated).
    pub cells: Vec<CellChange>,
    /// The function's variables that nested functions capture and that it binds only to new
    /// containers (`out = []`): a nested function changing them in place changes an object of
    /// this call. A local fact.
    pub new_cells: Vec<String>,
    /// The shared state the function's calls hand to project functions, as an argument or as
    /// the receiver, by call: changed when the callee changes that parameter
    /// ([`EffectSummary::changes_argument`]). A local fact.
    pub handed: Vec<HandedState>,
    /// The same of every object older than the call ([`crate::OptInFacts::outer_state`]).
    pub outer: Option<Box<OuterState>>,
}

/// What a function changes of the objects older than its call, whether or not a name of its body
/// holds them. Apart from the other facts of [`SharedStateFacts`], so that no other rule reads
/// more of them where an effect boundary asks for these.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OuterState {
    /// The state the body changes, with the span of each change. A local fact.
    pub changed: Vec<(SharedState, Span)>,
    /// The state the function's calls hand to project functions, by call. A local fact.
    pub handed: Vec<HandedState>,
    /// The state the object the function gives back is, and the state objects below that one
    /// are. A local fact.
    pub gives: Vec<GivenState>,
    /// Whose objects those are to a caller ([`propagate_given`]).
    pub given: Given,
    /// By the place in `handed` of an entry that comes from another call: whose object it is.
    pub lent: Vec<(u32, Given)>,
    /// The parameters whose objects the body, or one it runs, changes past what
    /// [`EffectSummary::changes_argument`] says, or below which it does (propagated).
    pub changes: Origins,
}

pub(crate) fn sort_once<T: Ord>(entries: &mut Vec<T>) {
    entries.sort();
    entries.dedup();
    entries.shrink_to_fit();
}

/// The entries of `handed` for the call at `site` of `callee`, each with its place among them.
fn handed_among<'s>(
    handed: &'s [HandedState],
    site: Span,
    callee: &FuncKey,
) -> impl Iterator<Item = (u32, &'s HandedState)> {
    let from = handed.partition_point(|h| h.site.start < site.start);
    let callee = HandedState::callee(callee);
    (from as u32..)
        .zip(&handed[from..])
        .take_while(move |(_, h)| h.site.start == site.start)
        .filter(move |(_, h)| h.site == site && h.callee == callee)
}

impl OuterState {
    /// The state handed at the call at `site` to its project callee `callee`.
    pub fn handed_at<'s>(
        &'s self,
        site: Span,
        callee: &FuncKey,
    ) -> impl Iterator<Item = &'s HandedState> {
        handed_among(&self.handed, site, callee).map(|(_, h)| h)
    }

    /// Clear the places, which the comparison of two summaries leaves out, and name each call by
    /// its position among the calls that hand something on, which an edit elsewhere keeps.
    fn clear_places(&mut self) {
        let sites: BTreeSet<u32> = self.handed.iter().map(|h| h.site.start).collect();
        let to = |at: &mut Span| {
            let before = u32::try_from(sites.range(..at.start).count()).unwrap_or(u32::MAX);
            let end = u32::from(sites.contains(&at.start));
            *at = Span { start: before, end };
        };
        let changed = self.changed.iter_mut().map(|(state, span)| {
            *span = Span { start: 0, end: 0 };
            state
        });
        let handed = self.handed.iter_mut().map(|h| {
            to(&mut h.site);
            &mut h.state
        });
        let given = self.gives.iter_mut().map(|g| &mut g.state);
        for state in changed.chain(handed).chain(given) {
            if let SharedState::Elsewhere(Some(lender)) = state {
                to(&mut lender.site);
            }
        }
    }
}

impl SharedStateFacts {
    pub(crate) fn is_empty(&self) -> bool {
        let Self {
            changed,
            globals,
            cells,
            new_cells,
            handed,
            outer,
        } = self;
        changed.is_empty()
            && !globals
            && cells.is_empty()
            && new_cells.is_empty()
            && handed.is_empty()
            && outer.is_none()
    }

    /// Sort the lists, keep each entry once (the first change of each state), and drop their
    /// spare room.
    pub(crate) fn normalize(&mut self) {
        self.changed
            .sort_by(|(a, x), (b, y)| a.cmp(b).then(x.start.cmp(&y.start)));
        self.changed.dedup_by(|later, first| later.0 == first.0);
        self.changed.shrink_to_fit();
        sort_once(&mut self.cells);
        sort_once(&mut self.new_cells);
        sort_once(&mut self.handed);
        if let Some(outer) = &mut self.outer {
            sort_once(&mut outer.changed);
            sort_once(&mut outer.handed);
            sort_once(&mut outer.gives);
        }
    }

    pub(crate) fn outer_mut(&mut self) -> &mut OuterState {
        self.outer.get_or_insert_default()
    }

    /// The state the body changes, of every object older than the call when `outer`.
    pub(crate) fn changed_mut(&mut self, outer: bool) -> &mut Vec<(SharedState, Span)> {
        match outer {
            true => &mut self.outer_mut().changed,
            false => &mut self.changed,
        }
    }

    /// The state the function's calls hand on, of every object older than the call when `outer`.
    pub(crate) fn handed_mut(&mut self, outer: bool) -> &mut Vec<HandedState> {
        match outer {
            true => &mut self.outer_mut().handed,
            false => &mut self.handed,
        }
    }

    /// Add what another body of the function changes, hands on and gives back.
    pub(crate) fn add_body(&mut self, other: &Self) {
        self.globals |= other.globals;
        self.cells.extend(other.cells.iter().cloned());
        self.changed.extend(other.changed.iter().cloned());
        self.handed.extend(other.handed.iter().cloned());
        if let Some(from) = &other.outer {
            let outer = self.outer_mut();
            outer.changed.extend(from.changed.iter().cloned());
            outer.handed.extend(from.handed.iter().cloned());
            outer.gives.extend(from.gives.iter().cloned());
        }
    }

    /// What callers take of the facts, when there is any.
    pub(crate) fn propagated(&self) -> Option<Self> {
        let outer = (self.outer.as_ref())
            .map(|o| OuterState {
                given: o.given,
                changes: o.changes,
                lent: o.lent.clone(),
                ..OuterState::default()
            })
            .filter(|o| *o != OuterState::default());
        let facts = Self {
            changed: Vec::new(),
            globals: self.globals,
            cells: self.cells.clone(),
            new_cells: self.new_cells.clone(),
            handed: Vec::new(),
            outer: outer.map(Box::new),
        };
        (!facts.is_empty()).then_some(facts)
    }

    /// Clear the places, which the comparison of two summaries leaves out.
    pub(crate) fn without_locations(&mut self) {
        for (_, span) in &mut self.changed {
            *span = Span { start: 0, end: 0 };
        }
        for h in &mut self.handed {
            h.site = Span { start: 0, end: 0 };
        }
        if let Some(outer) = &mut self.outer {
            outer.clear_places();
        }
    }
}

impl EffectSummary {
    /// [`SharedStateFacts::outer`].
    pub fn outer_state(&self) -> Option<&OuterState> {
        self.shared_state.as_ref()?.outer.as_deref()
    }

    /// The shared state handed at the call at `site` to its project callee `callee`
    /// ([`SharedStateFacts::handed`]).
    pub fn handed_at<'s>(
        &'s self,
        site: Span,
        callee: &FuncKey,
    ) -> impl Iterator<Item = &'s HandedState> {
        let handed = (self.shared_state.as_ref()).map_or(&[][..], |f| &f.handed);
        handed_among(handed, site, callee).map(|(_, h)| h)
    }
}

/// Shared state handed to a callee: the object of `state` (or one reached from it) is
/// argument `param` of a project function at the call at `site` (`helper(CACHE)`,
/// `registry.add(x)` on a module-level object).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct HandedState {
    pub site: Span,
    /// The function ([`Self::callee`]): two calls can be at one place, one of the result of the
    /// other, so its position among the targets of a call does not tell it.
    pub callee: u64,
    pub param: u8,
    pub state: SharedState,
    /// The argument is a new object holding objects of `state` (`helper(list(CACHE))`).
    pub below: bool,
}

impl HandedState {
    /// The positions that stand for the variables of enclosing functions, past the parameters.
    pub(crate) const CELLS: Range<u8> = 48..64;

    /// The number of `func` in [`Self::callee`].
    pub(crate) fn callee(func: &FuncKey) -> u64 {
        FxBuildHasher.hash_one(func)
    }
}

/// The state of an object a function gives back (`return CACHE`), or of one below a new object
/// it gives back (`return list(CACHE)`, `yield`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct GivenState {
    pub state: SharedState,
    pub below: bool,
}

/// Whose the object a function gives back is, and whose the objects below it are: held where
/// others get them too, or of its parameters.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Given {
    pub object: Origins,
    pub below: Origins,
}

/// State that outlives a call: a module global, or the closure cell of a variable of an
/// enclosing function ([`SharedStateFacts::changed`]).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SharedState {
    Global(String),
    Cell(CellChange),
    /// The class object of a class, by fully qualified name (`cls.count += 1`).
    Class(String),
    /// An object of the result of a call of a project function, whose own objects say what it is
    /// ([`ProjectIndex::whose`]). With `None`, an object that others hold too and heki cannot
    /// name: what a function of a library keeps, or what a decorator puts in a result's place.
    Elsewhere(Option<Lender>),
    /// An object of this parameter, or one `below` it, where the facts of the parameters
    /// ([`EffectSummary::mutates_params`]) leave its change out.
    Param {
        param: u8,
        below: bool,
    },
}

/// The call of a project function an object comes from ([`SharedState::Elsewhere`]).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Lender {
    pub func: FuncKey,
    pub site: Span,
    /// It is an object below the result.
    pub below: bool,
}

impl SharedState {
    /// The state of the objects below an object of this one.
    pub(crate) fn below(mut self) -> Self {
        if let Self::Param { below, .. } | Self::Elsewhere(Some(Lender { below, .. })) = &mut self {
            *below = true;
        }
        self
    }
}

/// Whose the objects are that the body of one function names: what it says itself (`own`), and
/// what its calls give back of what they are handed (`lent`, [`OuterState::lent`]).
struct Whose<'a, 's> {
    summary_of: &'a dyn Fn(&FuncKey) -> Option<&'s EffectSummary>,
    own: &'a OuterState,
    lent: &'a [(u32, Given)],
}

impl Whose<'_, '_> {
    /// Whose the objects of `state` are, or those below them when `below`.
    fn of(&self, state: &SharedState, below: bool) -> Origins {
        let mut out = self.alone(state, below);
        self.passed_through(state, below, |i, below| out.join(self.of_handed(i, below)));
        out
    }

    /// [`Self::of`] of the state of the entry `i` of what the calls hand on.
    fn of_handed(&self, i: u32, below: bool) -> Origins {
        match self.lent.binary_search_by_key(&i, |(at, _)| *at) {
            Ok(at) if below => self.lent[at].1.below,
            Ok(at) => self.lent[at].1.object,
            Err(_) => self.alone(&self.own.handed[i as usize].state, below),
        }
    }

    /// What `state` says without what the call it comes from was handed.
    fn alone(&self, state: &SharedState, below: bool) -> Origins {
        let mut out = Origins::default();
        match state {
            SharedState::Param { param, below: b } if below || *b => out.elements = bit(*param),
            SharedState::Param { param, .. } => out.params = bit(*param),
            SharedState::Elsewhere(Some(lender)) => out.held = self.given(lender, below).held,
            // A variable bound again is no object. Its object is a parameter of the function.
            SharedState::Cell(_) => {}
            _ => out.held = true,
        }
        out
    }

    /// What the call `lender` gives back, or what is below it.
    fn given(&self, lender: &Lender, below: bool) -> Origins {
        let facts = (self.summary_of)(&lender.func).and_then(EffectSummary::outer_state);
        let given = facts.map(|f| f.given).unwrap_or_default();
        if below || lender.below {
            given.below
        } else {
            given.object
        }
    }

    /// The entries handed to the call `state` comes from whose objects its result is, each with
    /// whether it is one below.
    fn passed_through(&self, state: &SharedState, below: bool, mut each: impl FnMut(u32, bool)) {
        let SharedState::Elsewhere(Some(lender)) = state else {
            return;
        };
        let given = self.given(lender, below);
        for (i, h) in handed_among(&self.own.handed, lender.site, &lender.func) {
            if given.elements & bit(h.param) != 0 {
                each(i, true);
            } else if given.params & bit(h.param) != 0 && !h.below {
                each(i, false);
            }
        }
    }

    /// [`OuterState::lent`]: one walk over the entries, each resolved once.
    fn resolve(&self) -> Vec<(u32, Given)> {
        let state = |i: u32| &self.own.handed[i as usize].state;
        let kept = Closure::new();
        let budget = Budget::of_graph("heki_effect::shared_state::whose", self.own.handed.len());
        let whose = |i: u32, below: bool| {
            let own = |(i, below): (u32, bool)| self.alone(state(i), below);
            let next = |(i, below): (u32, bool), out: &mut Vec<_>| {
                self.passed_through(state(i), below, |i, below| out.push((i, below)));
            };
            let held = Origins {
                held: true,
                ..Origins::default()
            };
            (kept.ask(&budget, (i, below), own, next))
                .map(|origins| *origins)
                .open_means(held)
        };
        (0..self.own.handed.len() as u32)
            .filter(|i| matches!(state(*i), SharedState::Elsewhere(Some(_))))
            .map(|i| {
                let given = Given {
                    object: whose(i, false),
                    below: whose(i, true),
                };
                (i, given)
            })
            .collect()
    }
}

impl Join for Origins {
    fn join(&mut self, other: &Self) -> bool {
        let before = *self;
        Origins::join(self, *other);
        *self != before
    }
}

/// The bit of parameter `param` in [`Origins`].
pub(crate) fn bit(param: u8) -> u64 {
    1u64.checked_shl(param.into()).unwrap_or(0)
}

/// What a function gives back ([`OuterState::given`]), and what its body changes of its
/// parameters ([`OuterState::changes`]), through the calls whose results those are.
pub(crate) fn propagate_given<'s>(
    summary_of: &dyn Fn(&FuncKey) -> Option<&'s EffectSummary>,
    s: &mut EffectSummary,
) {
    let Some(own) = s.outer_state() else {
        return;
    };
    let whose = |lent| Whose {
        summary_of,
        own,
        lent,
    };
    let lent = whose(&[]).resolve();
    let whose = whose(&lent);
    let mut given = Given::default();
    for g in &own.gives {
        if !g.below {
            (given.object).join(whose.of(&g.state, false));
        }
        (given.below).join(whose.of(&g.state, true));
    }
    let mut changes = Origins::default();
    for (state, _) in &own.changed {
        changes.join(whose.of(state, false));
    }
    let outer = s.shared_state_mut().outer_mut();
    outer.given = given;
    outer.lent = lent;
    outer.changes.join(changes);
}

impl ProjectIndex {
    /// Whose the objects of `state` are, or those below them when `below`, which the body of
    /// `func` changes or hands on: held where others get them too (`held`), or of the function's
    /// parameters.
    pub fn whose(&self, func: &FuncKey, state: &SharedState, below: bool) -> Origins {
        let none = OuterState::default();
        // The other states say it themselves.
        let calls = matches!(state, SharedState::Elsewhere(Some(_))).then_some(func);
        let whose = Whose {
            summary_of: &|k| self.summary(k),
            own: calls
                .and_then(|f| self.local_summary(f)?.outer_state())
                .unwrap_or(&none),
            lent: (calls.and_then(|f| self.summary(f)?.outer_state())).map_or(&[], |o| &o.lent),
        };
        whose.of(state, below)
    }

    /// What the call of `caller` at `site` hands its project callee `bc` of the objects older than
    /// the call: by parameter, the state, and whether it is one below a new object. A parameter of
    /// which neither an entry, nor the binding, nor [`BoundCallee::new_params`] says anything is
    /// handed an object heki does not know, so that no change of one is left out.
    pub fn handed_to<'s>(
        &'s self,
        caller: &FuncKey,
        (site, bc): (Span, &BoundCallee),
    ) -> Vec<(u8, Cow<'s, SharedState>, bool)> {
        let local = self.local_summary(caller).and_then(|s| s.outer_state());
        let entries = (local.into_iter()).flat_map(|o| o.handed_at(site, &bc.callee));
        let mut handed: Vec<_> = entries
            .map(|h| (h.param, Cow::Borrowed(&h.state), h.below))
            .collect();
        for (o, k) in bc.params.iter().zip(0..64) {
            let mut bind = |param, below, copied| {
                handed.push((k, Cow::Owned(SharedState::Param { param, below }), copied));
            };
            // A part of a parameter is below its top level, and a copy shares only what is.
            if let Some((p, part)) = &o.param {
                bind(*p, part.is_some(), false);
            }
            (o.rare().param_elements.iter()).for_each(|(p, _)| bind(*p, true, false));
            (o.rare().param_copy.iter()).for_each(|(p, _)| bind(*p, true, true));
        }
        let said = (handed.iter()).fold(bc.new_params, |mask, h| mask | bit(h.0));
        // What `*args` and `**kwargs` bind, the last parameters, is new, not what it holds.
        let packs = (self.function_decl(&bc.callee)).map_or(0..0, |decl| {
            let all = decl.param_names.len();
            all - usize::from(decl.has_varargs) - usize::from(decl.has_kwargs)..all
        });
        let unsaid = (0..64).filter(|p| said & bit(*p) == 0);
        let unknown = || Cow::Owned(SharedState::Elsewhere(None));
        handed.extend(unsaid.map(|p| (p, unknown(), packs.contains(&p.into()))));
        handed
    }

    /// Whose the objects are that a callee changes of `handed`, which `func` hands it, when the
    /// callee's `facts` change any.
    pub fn changed_of(
        &self,
        func: &FuncKey,
        (j, state, below): &(u8, Cow<'_, SharedState>, bool),
        facts: &EffectSummary,
    ) -> Option<Origins> {
        let outer = facts.outer_state().map(|o| o.changes).unwrap_or_default();
        let whole = !below && (facts.changes_argument(*j) || outer.params & bit(*j) != 0);
        let deep = outer.elements & bit(*j) != 0 || facts.changed_param_attrs.contains_key(j);
        let of = |counts: bool, below| counts.then(|| self.whose(func, state, below));
        let mut changed = of(whole, false).or(of(deep, !below))?;
        changed.join(of(deep, !below).unwrap_or_default());
        Some(changed)
    }
}

/// A change of the closure cell of variable `name` of the function `owner` (a qualname in the
/// changing function's module), made by a function nested in it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct CellChange {
    pub owner: String,
    pub name: String,
    /// The variable is rebound (`nonlocal n; n += 1`), not its object changed in place.
    pub rebinds: bool,
}
