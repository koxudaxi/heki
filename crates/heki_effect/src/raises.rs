//! Which exceptions a function may raise ([`MayRaise`]), for the rules that ask where an
//! exception ends and for `heki inspect`.
//!
//! - **Origins**: a `raise` of a class heki names in project code, and a call of a catalog entry
//!   with a `raises` row ([`heki_kb::RaisesRow`]). A row raised `on = "input"` counts only where
//!   some value the call is given is no constant.
//! - **Handlers**: each origin and each call of a project function records the `except` clauses
//!   around it, innermost first ([`Level`]), past the `with` statements around it to the `try`
//!   around those (a `contextlib.suppress` manager counts as a clause of its classes). A clause
//!   taking the class removes it, unless the clause raises the exception again. A clause heki
//!   cannot decide keeps it with [`RaiseWay::maybe_taken`]. Whether a clause takes a class is
//!   the class's MRO ([`crate::exc_classes::ExcClasses`]), carried with the class so that
//!   callers in other modules decide their clauses without the declarations.
//! - **Propagation**: bottom-up over the SCCs with the other summary facts
//!   (`callgraph::recompute`): a call adds what its callees may raise, less what its clauses
//!   take, with the call put before each way's chain. A call heki cannot resolve, a raise of a
//!   value of no known class, or a component past its pass limit makes the fact open.
//! - **Bounds**: at most [`MAX_WAYS`] ways per class and kind of origin (a `raise`, a call
//!   given a value that is no constant, a call given only constants), one per origin, the
//!   shortest kept; a class that had more ways leaving the function says so
//!   ([`ClassWays::more`]).
//!
//! - **Effects around raises** ([`Around`]): per class, the outliving effects that may run
//!   before a raise of it (`before`) and those past it that a raise there skips (`after`). The
//!   local pass records where the function's own effects and its project calls are
//!   ([`EffectOrder`]): closures over the blocks, backward, forward, and forward past each
//!   `raise` along the ways on of the constructs around it. Propagation maps each call's
//!   effects through the arguments it binds. A may-fact on both sides: an effect counts on a side
//!   wherever it may run there.
//!
//! The fact is computed only while a reader asks for it (`OptInFacts::raises`, and
//! `OptInFacts::raise_effects` for [`Around`]).

use crate::handlers::{
    Clause, Takes, class_named, clause_chain, type_expression, type_expression_inst, with_exit,
};
use crate::{CallHop, ProjectDecls, SharedChain, TypeCtx};
use heki_ast::Span;
use heki_ir::walk::{Answer, Budget, Closure, Def, FnShape, Join, Visit, reach};
use heki_ir::{BlockId, BuiltinKind, InstKind, IrFunction, Terminator, VarId};
use heki_kb::{ExecEffectKind, RaisesOn, StubLayers};
use rustc_hash::{FxHashMap, FxHashSet};
use serde::{Deserialize, Serialize};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

/// The most ways one class keeps of each kind of origin: enough for a rule to name the sites
/// raising it.
pub const MAX_WAYS: usize = 4;

/// The most `self` attributes one [`Targets`] names: past them it is [`Targets::open`].
pub const MAX_SELF_ATTRS: usize = 8;

/// The most project calls a function's [`EffectOrder`] places apart: past them every side
/// counts every call.
pub const MAX_ORDERED_CALLS: usize = 64;

/// The class every exception derives from: its clause takes any exception.
const BASE_EXCEPTION: &str = "builtins.BaseException";

/// What a function may raise, and the local facts it is joined from.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MayRaise {
    /// It may raise more than [`Self::classes`] says: a call heki cannot resolve, a raise of a
    /// value of no class heki knows, a callee whose fact is open, or a cycle past its pass limit.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub open: bool,
    /// Per class (its fqn), the ways it leaves the function.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub classes: BTreeMap<String, ClassWays>,
    /// The function itself returns the literal `1`, or calls `sys.exit(1)` or raises
    /// `SystemExit(1)`: as an entry point it exits with the status an uncaught exception exits
    /// with, for a result (local).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub exits_with_one: bool,
    /// The clauses around each call of a project function, by the call's span (sorted; local).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub catches: Vec<(Span, Arc<[Level]>)>,
    /// A call heki cannot resolve, or an A1 hazard, may run in the function or in a function it
    /// calls, or it is in a cycle past its pass limit: a call of it may change more than its
    /// summary lists (only with `OptInFacts::raise_effects`). Unlike [`Self::open`], a raise of
    /// a value of no class heki knows leaves it unset.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub effects_open: bool,
    /// Per class of [`Self::classes`], the outliving effects around its raises (only with
    /// `OptInFacts::raise_effects`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub around: BTreeMap<String, Around>,
    /// Where the function's own effects and its project calls are, relative to its origins and
    /// calls (a local fact, which the final summary drops once [`Self::around`] is joined).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub order: Option<Box<EffectOrder>>,
}

/// The outliving effects around the raises of one class: those that may run before a raise of
/// it, and those past one that the raise skips.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Around {
    pub before: Targets,
    pub after: Targets,
}

/// What outlives a call that effects change: the function's parameters (bit `i`: parameter
/// `i`, `self` included), the attributes of `self` it changes, module globals, the program's
/// output (`ExecEffectKind::Output`), or more than heki can tell (`open`: a call it cannot
/// resolve, past [`MAX_SELF_ATTRS`], past a walk's budget).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Targets {
    #[serde(default, skip_serializing_if = "crate::no_params")]
    pub params: u64,
    /// Bit `i`: parameter `i` is changed below its top level (an object it holds as an
    /// attribute, an item or an element), which a shallow copy of it shares
    /// (`EffectSummary::changed_param_attrs`).
    #[serde(default, skip_serializing_if = "crate::no_params")]
    pub params_below: u64,
    /// Sorted, at most [`MAX_SELF_ATTRS`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub self_attrs: Vec<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub globals: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub output: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub open: bool,
}

impl Targets {
    /// What a call of the function with the summary `s` may change that outlives it, in its own
    /// terms: the parameters it changes (`self` when it changes an attribute of it), the `self`
    /// attributes, module globals, the output, and `open` when it, or a function it calls, makes
    /// a call heki cannot resolve ([`MayRaise::effects_open`]).
    pub fn of_summary(s: &crate::EffectSummary) -> Self {
        let mut t = Self {
            params: s.mutates_params,
            globals: s.changes_globals(),
            output: s.transitive_exec_effects.contains(&ExecEffectKind::Output)
                || s.direct_exec_effects.contains(&ExecEffectKind::Output),
            open: s.unknown_calls || s.raises.as_deref().is_some_and(|r| r.effects_open),
            ..Self::default()
        };
        for &i in s.changed_param_attrs.keys().filter(|i| **i < 64) {
            t.params_below |= 1u64 << i;
        }
        for w in &s.mutates_self_attrs {
            t.params |= 1;
            t.add_self_attr(&w.attr);
        }
        t
    }

    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// Add the attribute `attr` of `self`: past [`MAX_SELF_ATTRS`] the targets are open.
    pub fn add_self_attr(&mut self, attr: &str) -> bool {
        match self.self_attrs.binary_search_by(|a| a.as_str().cmp(attr)) {
            Ok(_) => false,
            Err(_) if self.self_attrs.len() >= MAX_SELF_ATTRS => {
                !std::mem::replace(&mut self.open, true)
            }
            Err(i) => {
                self.self_attrs.insert(i, attr.to_owned());
                true
            }
        }
    }
}

impl Join for Targets {
    fn join(&mut self, other: &Self) -> bool {
        let mut grew = other.params & !self.params != 0;
        grew |= other.params_below & !self.params_below != 0;
        self.params |= other.params;
        self.params_below |= other.params_below;
        for attr in &other.self_attrs {
            grew |= self.add_self_attr(attr);
        }
        grew |= self.globals.join(&other.globals);
        grew |= self.output.join(&other.output);
        grew |= self.open.join(&other.open);
        grew
    }

    fn weight(&self) -> usize {
        1 + self.self_attrs.len()
    }
}

/// The effects on one side of a place: the function's own, and its project calls (bit `i`:
/// call `i` of [`EffectOrder::calls`]) whose effects may run there.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Side {
    #[serde(default, skip_serializing_if = "Targets::is_empty")]
    pub own: Targets,
    #[serde(default, skip_serializing_if = "crate::no_params")]
    pub calls: u64,
}

impl Join for Side {
    fn join(&mut self, other: &Self) -> bool {
        let grew = other.calls & !self.calls != 0;
        self.calls |= other.calls;
        self.own.join(&other.own) || grew
    }

    fn weight(&self) -> usize {
        self.own.weight()
    }
}

/// The two sides of a place: what may run before it, and what may run past it on the way it
/// would have gone on had it not raised.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Anchor {
    pub before: Side,
    pub after: Side,
}

impl Anchor {
    fn join(&mut self, other: &Self) {
        self.before.join(&other.before);
        self.after.join(&other.after);
    }
}

/// Where a function's own effects and its project calls are relative to its places that may
/// raise, recorded by the local pass for [`MayRaise::around`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EffectOrder {
    /// The project calls by span (sorted), each with its sides.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub calls: Vec<(Span, Anchor)>,
    /// The function has more than [`MAX_ORDERED_CALLS`] project calls: every side counts every
    /// call.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unordered: bool,
    /// Per class, the sides of the function's own origins of it, joined.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub origins: BTreeMap<String, Anchor>,
    /// Effects on every side: those the catalog declares of the function itself, and `open`
    /// for an A1 hazard (`exec`, `locals()`, a body too large to model). A call heki cannot
    /// resolve is an effect point of its own, open where it runs.
    #[serde(default, skip_serializing_if = "Targets::is_empty")]
    pub everywhere: Targets,
}

/// What each project call of an [`EffectOrder`] changes, by its index, and all of them joined.
#[derive(Debug, Default)]
pub struct CallTargets {
    each: Vec<Targets>,
    all: Targets,
}

impl EffectOrder {
    /// What each project call changes: the effects of the calls `calls` at its span. One
    /// lookup per call, so the cost grows with the calls, not with their product.
    pub fn call_targets(&self, calls: &[CallEffects]) -> CallTargets {
        let mut out = CallTargets {
            each: vec![Targets::default(); self.calls.len()],
            all: Targets::default(),
        };
        for c in calls {
            if let Some((i, _)) = self.call_at(c.span) {
                out.each[i].join(&c.whole);
                out.all.join(&c.whole);
            }
        }
        out
    }

    /// The targets of `side`, with what each project call it counts changes. A side counts at
    /// most [`MAX_ORDERED_CALLS`] calls apart, or every call.
    pub fn targets(&self, side: &Side, whole: &CallTargets) -> Targets {
        let mut out = side.own.clone();
        out.join(&self.everywhere);
        if self.unordered {
            out.join(&whole.all);
        } else {
            for (i, w) in whole.each.iter().enumerate().take(MAX_ORDERED_CALLS) {
                if side.calls & (1u64 << i) != 0 {
                    out.join(w);
                }
            }
        }
        out
    }

    /// The sides of the project call at `span`.
    pub fn call_at(&self, span: Span) -> Option<(usize, &Anchor)> {
        let key = (span.start, span.end);
        let i = (self.calls)
            .binary_search_by_key(&key, |(s, _)| (s.start, s.end))
            .ok()?;
        Some((i, &self.calls[i].1))
    }
}

/// The ways an exception class leaves a function.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClassWays {
    /// The classes on the class's MRO, the class first, or `None` when heki cannot place it.
    pub mro: Option<Arc<[String]>>,
    /// At most [`MAX_WAYS`] of each kind of origin, one per origin, those with no doubt first,
    /// then the shortest.
    pub ways: Vec<RaiseWay>,
    /// Ways that may leave the function were left out past [`MAX_WAYS`] of their kind: those a
    /// callee left out count only where the clauses around its call let the class through.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub more: bool,
}

/// One way an exception leaves a function: where it is raised, and the calls leading there.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RaiseWay {
    pub origin: Arc<Origin>,
    /// The calls from the function to the origin's function, outermost first (empty for an
    /// origin in the function itself).
    pub chain: SharedChain,
    /// A clause on the way may take it: heki cannot place the class or the clause's class.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub maybe_taken: bool,
}

/// Where an exception is raised.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Origin {
    pub path: PathBuf,
    pub span: Span,
    pub kind: OriginKind,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum OriginKind {
    /// A `raise` statement of the project, with what its exception is given as the message.
    Raise { message: Message },
    /// A call of the catalog entry `callee`, which raises the class on what `on` says.
    /// `constant`: every value the call is given is a constant (only a row raised on the
    /// environment is kept then).
    Catalog {
        callee: String,
        on: RaisesOn,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        constant: bool,
    },
}

/// The first argument of the exception a `raise` constructs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Message {
    /// No argument, or a class raised as it is.
    Absent,
    /// A string literal.
    Constant,
    /// Any other value.
    Built,
}

impl Message {
    pub fn name(self) -> &'static str {
        match self {
            Self::Absent => "absent",
            Self::Constant => "constant",
            Self::Built => "built",
        }
    }
}

/// The clauses of one `try` around a site, in the order Python tests them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Level {
    pub clauses: Vec<CatchClause>,
}

/// One `except` clause: its classes by fqn (`None` for a bare `except`, a `None` class for one
/// heki cannot name), and whether its body raises the exception again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatchClause {
    pub classes: Option<Vec<Option<String>>>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hands_on: bool,
}

impl CatchClause {
    /// Whether the clause takes an exception whose class has the MRO `mro`.
    fn takes(&self, mro: Option<&[String]>) -> Takes {
        let Some(classes) = &self.classes else {
            return Takes::Yes;
        };
        let mut takes = Takes::No;
        for class in classes {
            let answer = match (class.as_deref(), mro) {
                (Some(BASE_EXCEPTION), _) => Takes::Yes,
                (Some(c), Some(mro)) if mro.iter().any(|m| m == c) => Takes::Yes,
                (Some(_), Some(_)) => Takes::No,
                _ => Takes::Unknown,
            };
            match answer {
                Takes::Yes => return Takes::Yes,
                Takes::No => {}
                Takes::Unknown => takes = Takes::Unknown,
            }
        }
        takes
    }
}

/// What the clauses `levels` do to an exception whose class has the MRO `mro`: `None` when one
/// takes it for good, else whether a clause may have taken it. A clause heki cannot decide that
/// raises the exception again may hand it on past a later clause of its `try` taking it.
pub fn past(levels: &[Level], mro: Option<&[String]>) -> Option<bool> {
    let mut doubt = false;
    for level in levels {
        let mut handed_on = false;
        for clause in &level.clauses {
            match clause.takes(mro) {
                Takes::Yes if clause.hands_on || handed_on => break,
                Takes::Yes => return None,
                Takes::Unknown => {
                    doubt = true;
                    handed_on |= clause.hands_on;
                }
                Takes::No => {}
            }
        }
    }
    Some(doubt)
}

impl MayRaise {
    /// Add the way `way` for the class `class` with the MRO `mro`, keeping [`MAX_WAYS`] of its
    /// kind.
    pub fn add(&mut self, class: &str, mro: Option<&Arc<[String]>>, way: RaiseWay) {
        let entry = self
            .classes
            .entry(class.to_owned())
            .or_insert_with(|| ClassWays {
                mro: mro.cloned(),
                ways: Vec::new(),
                more: false,
            });
        if let Some(i) = entry.ways.iter().position(|w| w.origin == way.origin) {
            if rank(&way) < rank(&entry.ways[i]) {
                entry.ways[i] = way;
            } else {
                return;
            }
        } else {
            entry.ways.push(way);
        }
        entry.ways.sort_by(|a, b| rank(a).cmp(&rank(b)));
        let mut per_kind = [0; Kind::COUNT];
        let before = entry.ways.len();
        entry.ways.retain(|w| {
            let kept = &mut per_kind[Kind::of(w) as usize];
            *kept += 1;
            *kept <= MAX_WAYS
        });
        entry.more |= entry.ways.len() < before;
    }

    /// Add what a call at `span` running a function that may raise `callee` lets through the
    /// call's clauses, with `hop` put before each way's chain.
    pub fn join_call(&mut self, span: Span, callee: &MayRaise, hop: &Arc<CallHop>) {
        self.open |= callee.open;
        let levels = self.catches_at(span);
        for (class, ways) in &callee.classes {
            // What the clauses do depends on the class only: it holds for every way of it, the
            // ones left out too, which so leave the function (`more`) exactly when these do.
            let Some(doubt) = past(&levels, ways.mro.as_deref()) else {
                continue;
            };
            for way in &ways.ways {
                let mut chain = Vec::with_capacity(way.chain.len() + 1);
                chain.push(hop.clone());
                chain.extend(way.chain.iter().cloned());
                let way = RaiseWay {
                    origin: way.origin.clone(),
                    chain,
                    maybe_taken: way.maybe_taken || doubt,
                };
                self.add(class, ways.mro.as_ref(), way);
            }
            if ways.more
                && let Some(entry) = self.classes.get_mut(class)
            {
                entry.more = true;
            }
        }
    }

    /// Whether an exception whose class has the MRO `mro` raised in the call at `span` may
    /// leave the call's clauses.
    pub fn lets_through(&self, span: Span, mro: Option<&[String]>) -> bool {
        past(&self.catches_at(span), mro).is_some()
    }

    /// [`Self::around`] from the local `order` and the calls `calls`: per call its
    /// span, the effects of its callees, and per class it may let through its clauses, the
    /// effects around its callees' raises of it, each mapped into this function. A call that may
    /// raise a class adds what may run before it to `before` and what may run past it to
    /// `after`, with what its callees do around their raises.
    pub fn join_around(&mut self, order: &EffectOrder, calls: &[CallEffects]) {
        let whole = order.call_targets(calls);
        let mut around = BTreeMap::new();
        for class in self.classes.keys() {
            let mut sides = Around::default();
            let add = |sides: &mut Around, anchor: &Anchor| {
                sides.before.join(&order.targets(&anchor.before, &whole));
                sides.after.join(&order.targets(&anchor.after, &whole));
            };
            if let Some(anchor) = order.origins.get(class) {
                add(&mut sides, anchor);
            }
            for call in calls {
                let Some(raised) = call.raised.get(class) else {
                    continue;
                };
                if let Some((_, anchor)) = order.call_at(call.span) {
                    add(&mut sides, anchor);
                }
                sides.before.join(&raised.before);
                sides.after.join(&raised.after);
            }
            if sides != Around::default() {
                around.insert(class.clone(), sides);
            }
        }
        self.around = around;
        self.effects_open |= calls.iter().any(|c| c.whole.open);
    }

    /// Past a cycle's pass limit: every side may hold more than it says.
    pub fn open_around(&mut self) {
        self.effects_open = true;
        for sides in self.around.values_mut() {
            sides.before.open = true;
            sides.after.open = true;
        }
    }

    /// The clauses around the call at `span`.
    fn catches_at(&self, span: Span) -> Arc<[Level]> {
        let key = (span.start, span.end);
        match (self.catches).binary_search_by_key(&key, |(s, _)| (s.start, s.end)) {
            Ok(i) => self.catches[i].1.clone(),
            Err(_) => Arc::from(Vec::new()),
        }
    }

    /// The fact with every span zeroed, for comparisons that ignore where code moved.
    pub fn without_locations(&mut self) {
        for (span, _) in &mut self.catches {
            *span = Span { start: 0, end: 0 };
        }
        for ways in self.classes.values_mut() {
            for way in &mut ways.ways {
                Arc::make_mut(&mut way.origin).span = Span { start: 0, end: 0 };
                crate::zero_hop_spans(&mut way.chain);
            }
        }
    }
}

/// One project call's facts for [`MayRaise::join_around`], mapped into the caller.
#[derive(Debug)]
pub struct CallEffects {
    pub span: Span,
    /// What its callees may change.
    pub whole: Targets,
    /// Per class its callees may raise past its clauses, the effects around their raises.
    pub raised: BTreeMap<String, Around>,
}

/// A call of a catalog entry with `raises` rows, recorded while the function is summarized.
pub struct CatalogCall {
    pub block: BlockId,
    /// The call's instruction in [`Self::block`].
    pub at: usize,
    pub span: Span,
    /// The catalogued API.
    pub callee: String,
    /// The classes the call may raise there, and on what.
    pub rows: Vec<(String, RaisesOn)>,
    /// Every value the call is given is a constant.
    pub constant: bool,
}

/// Where a function may raise a class itself: a `raise` ending a block, or a call at an
/// instruction.
#[derive(Debug, Clone, Copy)]
pub enum Place {
    Raise(BlockId),
    At(BlockId, usize),
}

/// What [`LocalRaises::effect_order`] places: the function's own effects by instruction (the
/// block's length for its terminator), its project calls (sorted by span, each once), and its
/// own origins.
pub struct OrderInput<'p> {
    pub effects: &'p [((BlockId, usize), Targets)],
    pub calls: &'p [(Span, (BlockId, usize))],
    pub origins: &'p [(String, Place)],
    pub everywhere: Targets,
}

/// The sides of a block's own effects and project calls, by instruction: what comes before an
/// instruction and what comes past it, each joined once for the block, so that every place in
/// the block reads its two sides at the cost of a search.
struct BlockSides {
    /// The instructions, sorted.
    at: Vec<usize>,
    /// `before[k]`: the sides of the first `k` instructions joined.
    before: Vec<Side>,
    /// `past[k]`: the sides of the instructions from `k` on joined.
    past: Vec<Side>,
}

impl BlockSides {
    fn of(mut items: Vec<(usize, Side)>) -> Self {
        items.sort_by_key(|(at, _)| *at);
        let mut before = vec![Side::default()];
        for (_, side) in &items {
            let mut next = before[before.len() - 1].clone();
            next.join(side);
            before.push(next);
        }
        let mut past = vec![Side::default()];
        for (_, side) in items.iter().rev() {
            let mut next = past[past.len() - 1].clone();
            next.join(side);
            past.push(next);
        }
        past.reverse();
        let at = items.into_iter().map(|(at, _)| at).collect();
        Self { at, before, past }
    }

    /// The sides of the instructions before `at`.
    fn upto(&self, at: usize) -> &Side {
        &self.before[self.at.partition_point(|&i| i < at)]
    }

    /// The sides of the instructions past `at`.
    fn past(&self, at: usize) -> &Side {
        &self.past[self.at.partition_point(|&i| i <= at)]
    }
}

/// The code that runs however a place leaves the constructs around it, so a raise there skips
/// none of it: a `finally` body, when the place lies in its `try` before the body
/// ([`IrFunction::finally_trys`]). The builder lowers the body once per way out (the normal
/// copy, the exceptional one, one per `return`, `break` and `continue`), each copy keeping the
/// body's spans ([`IrFunction::finally_bodies`]), so the copy a raise's way on reaches is told
/// apart by its spans. The exits of a `with` statement need no region: the calls of a project
/// manager's `__enter__` and `__exit__` are no ordered project calls, and an exit has no
/// effect of its own.
struct Cleanups<'f> {
    f: &'f IrFunction,
    /// The `finally` bodies holding an effect or a project call: the spans of the places that
    /// leave through each, the body, and the headers of the loops around its `try`
    /// ([`IrFunction::finally_loops`]).
    regions: Vec<(Span, Span, &'f [BlockId])>,
}

/// Whether `inner` lies in `outer`.
fn within(inner: Span, outer: Span) -> bool {
    outer.start <= inner.start && inner.end <= outer.end
}

impl<'f> Cleanups<'f> {
    /// The `finally` bodies of `f` that hold one of `items` (by block, by instruction).
    fn of(f: &'f IrFunction, items: &[Vec<(usize, Side)>]) -> Self {
        let trys = f.finally_trys.iter().zip(&f.finally_loops);
        let bodies = f.finally_bodies.iter().zip(trys).map(|(body, (t, loops))| {
            let places = Span {
                start: t.start,
                end: body.start,
            };
            (places, *body, loops.as_slice())
        });
        let mut out = Self {
            f,
            regions: bodies.collect(),
        };
        let held: Vec<bool> = (0..out.regions.len())
            .map(|r| {
                (items.iter().enumerate()).any(|(b, at)| {
                    at.iter()
                        .any(|(at, _)| out.holds(r, BlockId(b as u32), *at))
                })
            })
            .collect();
        let mut held = held.into_iter();
        out.regions.retain(|_| held.next().unwrap_or_default());
        out
    }

    /// Whether the body of region `r` holds instruction `at` of block `b` (the block's length:
    /// its terminator).
    fn holds(&self, r: usize, b: BlockId, at: usize) -> bool {
        let block = self.f.block(b);
        let span = block.insts.get(at).map(|i| i.span).or(block.term_span);
        span.is_some_and(|span| within(span, self.regions[r].1))
    }

    /// The regions `place` leaves through: their bodies run when the place raises. A raise
    /// origin has its statement's span (`Extractor::raise_facts` skips one without), a call
    /// its instruction's.
    fn left(&self, place: Place) -> Vec<usize> {
        let span = match place {
            Place::Raise(b) => self.f.block(b).term_span,
            Place::At(b, at) => self.f.block(b).insts.get(at).map(|i| i.span),
        };
        (self.regions.iter().enumerate())
            .filter(|(_, (places, ..))| span.is_some_and(|span| within(span, *places)))
            .map(|(r, _)| r)
            .collect()
    }

    /// The headers of the loops around a `try` of the regions `key`, where a later iteration
    /// begins.
    fn headers(&self, key: &[usize]) -> Vec<BlockId> {
        let mut out: Vec<BlockId> = key
            .iter()
            .flat_map(|&r| self.regions[r].2)
            .copied()
            .collect();
        out.sort();
        out.dedup();
        out
    }

    /// The regions of `key` whose `try` lies outside the loop of header `h`: an iteration that
    /// begins there runs the cleanup of the others again, so it skips that cleanup.
    fn outside(&self, key: &[usize], h: BlockId) -> Vec<usize> {
        let keep = |r: &&usize| !self.regions[**r].2.contains(&h);
        key.iter().filter(keep).copied().collect()
    }

    /// Whether the body of a region of `key` holds instruction `at` of block `b`.
    fn runs(&self, key: &[usize], b: BlockId, at: usize) -> bool {
        key.iter().any(|&r| self.holds(r, b, at))
    }

    /// Per block, the sides of `items` a place leaving through the regions `key` may skip.
    fn lasting(&self, key: &[usize], items: &[Vec<(usize, Side)>]) -> Vec<Side> {
        (items.iter().enumerate())
            .map(|(b, at)| {
                let mut side = Side::default();
                for (at, s) in at {
                    if !self.runs(key, BlockId(b as u32), *at) {
                        side.join(s);
                    }
                }
                side
            })
            .collect()
    }

    /// The sides of the instructions of block `b` (`items`) past `at` that a place leaving
    /// through the regions `key` may skip.
    fn past(&self, key: &[usize], b: BlockId, at: usize, items: &[(usize, Side)]) -> Side {
        let mut side = Side::default();
        for (i, s) in items {
            if *i > at && !self.runs(key, b, *i) {
                side.join(s);
            }
        }
        side
    }
}

/// The forward closures of [`LocalRaises::effect_order`], one per key (the cleanup regions a
/// place leaves through) and way: what a block reaches through normal edges, or through the ways
/// on that a `raise` cuts off as well (`skips`), each leaving out the cleanup of the key. The
/// header of a loop around some of the key's `try`s begins a later iteration, which runs their
/// cleanup again: from there the walk goes on with the key of the other regions
/// (`Cleanups::outside`), whose sides from that header (`later`) are asked first, as a smaller
/// key.
struct Onward<'o, 'f> {
    shape: &'o FnShape<'f>,
    budget: &'o Budget,
    lasting: &'o [Vec<Side>],
    /// Per key, each header of a loop around its `try`s and the key past it.
    again: Vec<Vec<(BlockId, usize)>>,
    /// The number of regions of each key.
    sizes: Vec<usize>,
    /// Per key and entry of `again`, the sides (each way) the key past the header has there.
    later: Vec<Vec<[Side; 2]>>,
    closures: [Vec<Closure<BlockId, Side>>; 2],
    unknown: Side,
}

impl Onward<'_, '_> {
    /// The entry of `again` of key `k` for block `b`, when `b` begins a later iteration.
    fn again(&self, k: usize, b: BlockId) -> Option<usize> {
        self.again[k].iter().position(|(h, _)| *h == b)
    }

    /// Fill `later`, the keys in order of size: the key past a header has fewer regions, so
    /// its own `later` is known before its closures are asked.
    fn fill(&mut self) {
        let mut order: Vec<usize> = (0..self.again.len()).collect();
        order.sort_by_key(|&k| self.sizes[k]);
        for k in order {
            let sides = (self.again[k].iter())
                .map(|&(h, past)| [false, true].map(|skips| self.side(skips, past, h)))
                .collect();
            self.later[k] = sides;
        }
    }

    /// The ways on of block `b` ([`IrFunction::fall_through`]).
    fn ways_on(&self, b: BlockId) -> impl Iterator<Item = BlockId> + '_ {
        let all = &self.shape.f.fall_through;
        let from = all.partition_point(|&(a, _)| a < b);
        let to = all.partition_point(|&(a, _)| a <= b);
        all[from..to].iter().map(|&(_, s)| s)
    }

    /// The side of what block `b` reaches for key `k`. A `raise`'s way on (`skips`) may pass
    /// blocks no path reaches (code after the `raise`, the join of a construct whose every arm
    /// raised): they run nothing and go on along their own ways on, to code a path reaches,
    /// which goes on along its own edges only.
    fn side(&self, skips: bool, k: usize, b: BlockId) -> Side {
        let dead = |b: BlockId| skips && !self.shape.reachable(b);
        let own = |b: BlockId| match (self.again(k, b), dead(b)) {
            (Some(i), _) => self.later[k][i][usize::from(skips)].clone(),
            (None, true) => Side::default(),
            (None, false) => self.lasting[k][b.0 as usize].clone(),
        };
        let next = |b: BlockId, out: &mut Vec<BlockId>| {
            if self.again(k, b).is_some() {
                return;
            }
            out.extend(self.shape.f.block(b).terminator.successors());
            if dead(b) {
                out.extend(self.ways_on(b));
            }
        };
        let answer = self.closures[usize::from(skips)][k].ask(self.budget, b, own, next);
        answer
            .map(|s| (*s).clone())
            .open_means(self.unknown.clone())
    }
}

/// The kind of a way's origin for the bound on ways: each kind keeps [`MAX_WAYS`] of its own, so
/// that neither the project's `raise` statements nor the calls given only constants (which fail
/// on the environment alone) push out the calls given a value that is no constant.
#[derive(Clone, Copy)]
enum Kind {
    Raise,
    Call,
    ConstantCall,
}

impl Kind {
    const COUNT: usize = Self::ConstantCall as usize + 1;

    fn of(w: &RaiseWay) -> Self {
        match w.origin.kind {
            OriginKind::Raise { .. } => Self::Raise,
            OriginKind::Catalog {
                constant: false, ..
            } => Self::Call,
            OriginKind::Catalog { constant: true, .. } => Self::ConstantCall,
        }
    }
}

/// The order ways are kept in: no doubt first, then the shortest chain, then the origin.
fn rank(w: &RaiseWay) -> (bool, usize, &PathBuf, u32, u32) {
    (
        w.maybe_taken,
        w.chain.len(),
        &w.origin.path,
        w.origin.span.start,
        w.origin.span.end,
    )
}

/// The local pass over one function: its `raise` statements, catalog calls and calls of project
/// functions, each with the clauses around it.
pub struct LocalRaises<'a, 'f> {
    shape: &'a FnShape<'f>,
    tcx: &'a TypeCtx<'a>,
    decls: &'a ProjectDecls,
    /// Per block, the first block raising the exception again that it reaches
    /// ([`Self::raised_again`]), decided once per function for every cleanup.
    again: Closure<BlockId, FirstReRaise>,
    /// The budget of [`Self::again`]: one for the function, whatever number of raises it has.
    budget: Budget,
    /// Per handler block, the clauses an exception raised in a block it guards meets
    /// ([`Self::levels_at`]), built once however many raises and calls share the handler.
    levels: RefCell<FxHashMap<BlockId, Arc<[Level]>>>,
    /// The clauses (by span) whose body raises their exception again ([`reraising_clauses`]).
    reraising: FxHashSet<(u32, u32)>,
    /// Counts the blocks [`reraising_clauses`] reads and the levels [`Self::levels_at`] builds:
    /// fewer than the function's units, so it is never spent.
    steps: Budget,
}

/// The clauses of the function of `shape`, by span, that raise their exception again: a `raise`
/// of the value the clause binds ([`raised_values`]), or a bare `raise` whose innermost clause
/// around it is the clause (a bare `raise` in a clause nested in it raises that clause's
/// exception). One pass over the blocks, then one sweep over the clauses and bare raises by
/// start, whatever number of clauses ask.
fn reraising_clauses(shape: &FnShape<'_>, steps: &Budget) -> FxHashSet<(u32, u32)> {
    let f = shape.f;
    steps.take(f.blocks.len());
    let mut clauses: Vec<(u32, u32)> = Vec::new();
    let mut caught: FxHashMap<heki_ir::VarId, (u32, u32)> = FxHashMap::default();
    let mut bare: Vec<(u32, u32)> = Vec::new();
    let mut values = Vec::new();
    for b in &f.blocks {
        if let Some(inst) = b.insts.first()
            && let InstKind::CatchException { dst, .. } = &inst.kind
        {
            let span = (inst.span.start, inst.span.end);
            clauses.push(span);
            if let Some(dst) = dst {
                caught.insert(*dst, span);
            }
        }
        match (&b.terminator, b.term_span) {
            (Terminator::Raise(None), Some(s)) => bare.push((s.start, s.end)),
            (Terminator::Raise(Some(v)), Some(_)) => values.push(*v),
            _ => {}
        }
    }
    let mut out: FxHashSet<(u32, u32)> = (raised_values(shape, steps, values).iter())
        .filter_map(|v| caught.get(v))
        .copied()
        .collect();
    // Clauses nest or are apart, and a `raise` holds no clause: once the clauses starting before
    // a raise are on the stack, those ending before it are not around it, nor around a later one.
    clauses.sort_unstable_by_key(|&(start, end)| (start, std::cmp::Reverse(end)));
    bare.sort_unstable();
    let mut stack: Vec<(u32, u32)> = Vec::new();
    let mut next = clauses.iter().peekable();
    for (start, end) in bare {
        while let Some(&clause) = next.next_if(|c| c.0 <= start) {
            stack.push(clause);
        }
        while stack.last().is_some_and(|top| top.1 < end) {
            stack.pop();
        }
        out.extend(stack.last().copied());
    }
    out
}

/// The values the `raise` statements raising `values` may raise: each of them, and what it is
/// made from when it is the same exception by another name. A copy, a phi (an exception a clause
/// stores and the function raises after its loop of attempts), and `e.with_traceback(tb)`,
/// which returns `e`. One walk over the values for every `raise` of the function. Past the
/// budget, only the values as the statements name them.
fn raised_values(shape: &FnShape<'_>, steps: &Budget, values: Vec<VarId>) -> FxHashSet<VarId> {
    let mut raised = FxHashSet::default();
    let walked = reach(
        steps,
        values.iter().copied(),
        |v, next| match shape.def(v) {
            Def::Phi(b, i) => {
                let phi = &shape.f.block(b).phis[i as usize];
                next.extend(phi.incoming.iter().map(|&(_, v)| v));
            }
            Def::Inst(..) => match shape.inst(v).map(|i| &i.kind) {
                Some(InstKind::Copy { src, .. }) => next.push(*src),
                Some(InstKind::MethodCall { recv, method, .. }) if method == "with_traceback" => {
                    next.push(*recv);
                }
                _ => {}
            },
            Def::Param | Def::None => {}
        },
        |v| {
            raised.insert(v);
            Visit::<()>::Expand
        },
    );
    walked
        .map(|_| raised)
        .open_means(values.into_iter().collect())
}

/// The block raising the exception again (`raise` with no value) with the lowest id among
/// those a block reaches, `None` when it reaches none: the fact of [`LocalRaises::raised_again`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct FirstReRaise(Option<BlockId>);

impl Join for FirstReRaise {
    fn join(&mut self, other: &Self) -> bool {
        let grew = match (self.0, other.0) {
            (_, None) => false,
            (None, Some(_)) => true,
            (Some(kept), Some(new)) => new < kept,
        };
        if grew {
            self.0 = other.0;
        }
        grew
    }
}

impl<'a, 'f> LocalRaises<'a, 'f> {
    pub fn new(shape: &'a FnShape<'f>, tcx: &'a TypeCtx<'a>) -> Self {
        let steps = Budget::of_function("raises::levels", shape.f);
        Self {
            shape,
            tcx,
            decls: tcx.project,
            again: Closure::new(),
            budget: Budget::of_function("raises::raised_again", shape.f),
            levels: RefCell::default(),
            reraising: reraising_clauses(shape, &steps),
            steps,
        }
    }

    /// The clauses an exception raised in block `b` meets, innermost first: each `try`'s
    /// clauses, then past its re-raise (or past a `finally` body, to the block raising the
    /// exception again) to the `try` around it, and past the exit of a `with` statement to the
    /// handler around it ([`with_exit`]), where a `contextlib.suppress` manager is a clause of
    /// its classes. Each step leaves a statement for one around it, so there are fewer steps than
    /// blocks. The levels depend on the block's handler only: each handler's are built once.
    pub fn levels_at(&self, b: BlockId) -> Arc<[Level]> {
        let Some(handler) = self.shape.f.block(b).exc_target else {
            return Arc::from(Vec::new());
        };
        if let Some(levels) = self.levels.borrow().get(&handler) {
            return levels.clone();
        }
        let levels: Arc<[Level]> = Arc::from(self.levels_of(b));
        (self.levels.borrow_mut()).insert(handler, levels.clone());
        levels
    }

    /// [`Self::levels_at`], built.
    fn levels_of(&self, b: BlockId) -> Vec<Level> {
        let f = self.shape.f;
        let mut levels = Vec::new();
        let mut handler = f.block(b).exc_target;
        for _ in 0..f.blocks.len() {
            let Some(at) = handler else {
                break;
            };
            let dispatch = self.shape.raised_into(at);
            if let Some(exit) = with_exit(self.shape, dispatch) {
                let suppressed = exit.suppressed(self.shape, self.tcx, self.decls);
                self.steps.take(1 + suppressed.len());
                levels.extend(suppressed.into_iter().map(|classes| Level {
                    clauses: vec![CatchClause {
                        classes: Some(classes.into_iter().map(|c| self.canonical(c)).collect()),
                        hands_on: false,
                    }],
                }));
                handler = exit.onward;
                continue;
            }
            let (clauses, rest) = clause_chain(self.shape, dispatch);
            let next = if clauses.is_empty() {
                self.raised_again(dispatch)
            } else {
                self.steps.take(1 + clauses.len());
                levels.push(Level {
                    clauses: clauses.iter().map(|c| self.clause(c)).collect(),
                });
                rest
            };
            handler = next.and_then(|next| f.block(next).exc_target);
        }
        levels
    }

    /// The block after the cleanup starting at `handler` that raises the exception again
    /// (`raise` with no value), through normal edges: the one with the lowest id when it reaches
    /// several. Every cleanup of the function asks one closure, which decides each block once
    /// on one budget of the function, so the walks of all its raises take steps linear in the
    /// function, never one walk per raise (the budget suffices: the closure never answers open).
    fn raised_again(&self, handler: BlockId) -> Option<BlockId> {
        let f = self.shape.f;
        let own = |b: BlockId| {
            FirstReRaise(matches!(f.block(b).terminator, Terminator::Raise(None)).then_some(b))
        };
        let next = |b: BlockId, out: &mut Vec<BlockId>| {
            out.extend(f.block(b).terminator.successors());
        };
        (self.again.ask(&self.budget, handler, own, next))
            .map(|first| first.0)
            .open_means(None)
    }

    /// [`EffectOrder`]: the sides of each origin and project call. Closures over the blocks, on
    /// one budget of the function, decide every block once, whatever number of places ask: what
    /// reaches a block (through exception edges too), and per key of [`Onward`] what a block
    /// reaches through normal edges and what it reaches through the ways on that a `raise` cuts
    /// off ([`IrFunction::fall_through`]). Past the budget a side counts every call and is open.
    pub fn effect_order(&self, input: &OrderInput<'_>) -> EffectOrder {
        let f = self.shape.f;
        let n = f.blocks.len();
        let mut items: Vec<Vec<(usize, Side)>> = vec![Vec::new(); n];
        for (at, own) in input.effects {
            let side = Side {
                own: own.clone(),
                calls: 0,
            };
            items[at.0.0 as usize].push((at.1, side));
        }
        for (i, (_, at)) in input.calls.iter().enumerate().take(MAX_ORDERED_CALLS) {
            let side = Side {
                own: Targets::default(),
                calls: 1u64 << i,
            };
            items[at.0.0 as usize].push((at.1, side));
        }
        let cleanups = Cleanups::of(f, &items);
        let places: Vec<Place> = (input.origins.iter().map(|(_, place)| *place))
            .chain(input.calls.iter().map(|&(_, (b, at))| Place::At(b, at)))
            .collect();
        // The places by the cleanup code they leave through, each set with what runs past a
        // place in it on the way on (the cleanup it runs as it raises left out).
        let mut keys: Vec<Vec<usize>> = places.iter().map(|&p| cleanups.left(p)).collect();
        keys.push(Vec::new());
        // A later iteration of a loop around some of a key's `try`s goes on with the others. The
        // loops around a place's `try`s nest, so the key past an inner header and then an outer
        // one is the key past the outer one: one round finds every key.
        let past: Vec<Vec<usize>> = (keys.iter())
            .flat_map(|key| (cleanups.headers(key).into_iter()).map(|h| cleanups.outside(key, h)))
            .collect();
        keys.extend(past);
        keys.sort();
        keys.dedup();
        let lasting: Vec<Vec<Side>> = (keys.iter())
            .map(|key| cleanups.lasting(key, &items))
            .collect();
        let raw = items.clone();
        let items: Vec<BlockSides> = items.into_iter().map(BlockSides::of).collect();
        let whole: Vec<Side> = items.iter().map(|v| v.upto(usize::MAX).clone()).collect();
        let mut preds: Vec<Vec<BlockId>> = vec![Vec::new(); n];
        for b in &f.blocks {
            for s in b.terminator.successors().into_iter().chain(b.exc_target) {
                preds[s.0 as usize].push(b.id);
            }
        }
        let budget = Budget::of_function("raises::effect_order", f);
        let back = Closure::new();
        let unknown = Side {
            own: Targets {
                open: true,
                ..Targets::default()
            },
            calls: u64::MAX,
        };
        let settle = |answer: Answer<std::rc::Rc<Side>>| {
            answer.map(|s| (*s).clone()).open_means(unknown.clone())
        };
        let reaching = |b: BlockId| {
            let own = |b: BlockId| whole[b.0 as usize].clone();
            let next = |b: BlockId, out: &mut Vec<BlockId>| out.extend(&preds[b.0 as usize]);
            settle(back.ask(&budget, b, own, next))
        };
        let again = (keys.iter())
            .map(|key| {
                (cleanups.headers(key).into_iter())
                    .map(|h| {
                        let past = cleanups.outside(key, h);
                        (h, keys.binary_search(&past).unwrap_or_default())
                    })
                    .collect()
            })
            .collect();
        let fresh = || keys.iter().map(|_| Closure::new()).collect();
        let mut onward = Onward {
            shape: self.shape,
            budget: &budget,
            lasting: &lasting,
            again,
            sizes: keys.iter().map(Vec::len).collect(),
            later: vec![Vec::new(); keys.len()],
            closures: [fresh(), fresh()],
            unknown: unknown.clone(),
        };
        onward.fill();
        let before = |b: BlockId, at: usize| {
            let mut side = Side::default();
            for &p in &preds[b.0 as usize] {
                side.join(&reaching(p));
            }
            side.join(items[b.0 as usize].upto(at));
            side
        };
        let anchor = |place: Place| {
            let key = cleanups.left(place);
            let k = keys.binary_search(&key).unwrap_or_default();
            match place {
                Place::Raise(b) => {
                    let mut after = Side::default();
                    for s in onward.ways_on(b) {
                        after.join(&onward.side(true, k, s));
                    }
                    Anchor {
                        before: before(b, usize::MAX),
                        after,
                    }
                }
                Place::At(b, at) => {
                    let mut after = match key.is_empty() {
                        true => items[b.0 as usize].past(at).clone(),
                        false => cleanups.past(&key, b, at, &raw[b.0 as usize]),
                    };
                    for s in f.block(b).terminator.successors() {
                        after.join(&onward.side(false, k, s));
                    }
                    Anchor {
                        before: before(b, at),
                        after,
                    }
                }
            }
        };
        let mut origins: BTreeMap<String, Anchor> = BTreeMap::new();
        for (class, place) in input.origins {
            let sides = anchor(*place);
            origins.entry(class.clone()).or_default().join(&sides);
        }
        let calls = (input.calls.iter())
            .map(|&(span, (b, at))| (span, anchor(Place::At(b, at))))
            .collect();
        EffectOrder {
            calls,
            unordered: input.calls.len() > MAX_ORDERED_CALLS,
            origins,
            everywhere: input.everywhere.clone(),
        }
    }

    /// The classes of a clause by fqn, and whether its body raises the exception again.
    fn clause(&self, clause: &Clause<'_>) -> CatchClause {
        let f = self.shape.f;
        let classes = clause.types.map(|_| {
            let Some(root) = type_expression(f, clause.test) else {
                return vec![None];
            };
            let values = match type_expression_inst(f, clause.test) {
                Some(InstKind::AllocBuiltin {
                    kind: BuiltinKind::Tuple,
                    elems,
                    ..
                }) => elems.clone(),
                _ => vec![root],
            };
            values
                .into_iter()
                .map(|v| {
                    self.canonical(class_named(
                        self.shape,
                        self.tcx,
                        self.decls,
                        clause.test,
                        v,
                    ))
                })
                .collect()
        });
        let hands_on = (self.reraising).contains(&(clause.span.start, clause.span.end));
        CatchClause { classes, hands_on }
    }

    /// A class a clause names, by the fqn the stubs give it.
    fn canonical(&self, class: Option<String>) -> Option<String> {
        class.map(|c| self.tcx.kb.stubs().canonical(&c).to_owned())
    }
}
