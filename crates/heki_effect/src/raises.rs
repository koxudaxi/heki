//! Which exceptions a function may raise ([`MayRaise`]), for the rules that ask where an
//! exception ends and for `heki inspect`.
//!
//! - **Origins**: a `raise` of a class heki names in project code, and a call of a catalog entry
//!   with a `raises` row ([`heki_kb::RaisesRow`]). A row raised `on = "input"` counts only where
//!   some value the call is given is no constant.
//! - **Handlers**: each origin and each call of a project function records the `except` clauses
//!   around it, innermost first ([`Level`]): a clause taking the class removes it, unless the
//!   clause raises the exception again; a clause heki cannot decide keeps it with
//!   [`RaiseWay::maybe_taken`]. Whether a clause takes a class is the class's MRO
//!   ([`crate::exc_classes::ExcClasses`]), carried with the class so that callers in other
//!   modules decide their clauses without the declarations.
//! - **Propagation**: bottom-up over the SCCs with the other summary facts
//!   (`callgraph::recompute`): a call adds what its callees may raise, less what its clauses
//!   take, with the call put before each way's chain. A call heki cannot resolve, a raise of a
//!   value of no known class, or a component past its pass limit makes the fact open.
//! - **Bounds**: at most [`MAX_WAYS`] ways per class, one per origin, the shortest kept; a class
//!   that had more says so ([`ClassWays::more`]).
//!
//! The fact is computed only while a reader asks for it (`OptInFacts::raises`).

use crate::handlers::{
    Clause, Takes, class_named, clause_chain, type_expression, type_expression_inst,
};
use crate::{CallHop, ProjectDecls, SharedChain, TypeCtx};
use heki_ast::Span;
use heki_ir::walk::{Budget, Closure, FnShape, Join};
use heki_ir::{BlockId, BuiltinKind, InstKind, Terminator};
use heki_kb::{RaisesOn, StubLayers};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

/// The most ways one class keeps: enough for a rule to name the sites raising it.
pub const MAX_WAYS: usize = 4;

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
    /// The clauses around each call of a project function, by the call's span (sorted; local).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub catches: Vec<(Span, Arc<[Level]>)>,
}

/// The ways an exception class leaves a function.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClassWays {
    /// The classes on the class's MRO, the class first, or `None` when heki cannot place it.
    pub mro: Option<Arc<[String]>>,
    /// At most [`MAX_WAYS`], one per origin, those with no doubt first, then the shortest.
    pub ways: Vec<RaiseWay>,
    /// Ways were left out past [`MAX_WAYS`].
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
    Catalog { callee: String, on: RaisesOn },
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
/// takes it for good, else whether a clause may have taken it.
pub fn past(levels: &[Level], mro: Option<&[String]>) -> Option<bool> {
    let mut doubt = false;
    for level in levels {
        for clause in &level.clauses {
            match clause.takes(mro) {
                Takes::Yes if clause.hands_on => break,
                Takes::Yes => return None,
                Takes::Unknown => doubt = true,
                Takes::No => {}
            }
        }
    }
    Some(doubt)
}

impl MayRaise {
    /// Add the way `way` for the class `class` with the MRO `mro`, keeping [`MAX_WAYS`].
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
        if entry.ways.len() > MAX_WAYS {
            entry.ways.truncate(MAX_WAYS);
            entry.more = true;
        }
    }

    /// Add what a call at `span` running a function that may raise `callee` lets through the
    /// call's clauses, with `hop` put before each way's chain.
    pub fn join_call(&mut self, span: Span, callee: &MayRaise, hop: &Arc<CallHop>) {
        self.open |= callee.open;
        let levels = self.catches_at(span);
        for (class, ways) in &callee.classes {
            for way in &ways.ways {
                let Some(doubt) = past(&levels, ways.mro.as_deref()) else {
                    continue;
                };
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

/// A call of a catalog entry with `raises` rows, recorded while the function is summarized.
pub struct CatalogCall {
    pub block: BlockId,
    pub span: Span,
    /// The catalogued API.
    pub callee: String,
    /// The classes the call may raise there, and on what.
    pub rows: Vec<(String, RaisesOn)>,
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
        Self {
            shape,
            tcx,
            decls: tcx.project,
            again: Closure::new(),
            budget: Budget::of_function("raises::raised_again", shape.f),
        }
    }

    /// The clauses an exception raised in block `b` meets, innermost first: each `try`'s
    /// clauses, then past its re-raise (or past a `finally` or `with` cleanup, to the block
    /// raising the exception again) to the `try` around it. Each step leaves a `try` for one
    /// around it, so there are fewer steps than blocks.
    pub fn levels_at(&self, b: BlockId) -> Vec<Level> {
        let f = self.shape.f;
        let mut levels = Vec::new();
        let mut at = b;
        for _ in 0..f.blocks.len() {
            let Some(handler) = f.block(at).exc_target else {
                break;
            };
            let dispatch = self.shape.raised_into(handler);
            let (clauses, rest) = clause_chain(self.shape, dispatch);
            let next = if clauses.is_empty() {
                self.raised_again(dispatch)
            } else {
                levels.push(Level {
                    clauses: clauses.iter().map(|c| self.clause(c)).collect(),
                });
                rest
            };
            match next {
                Some(next) => at = next,
                None => break,
            }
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
                    class_named(self.shape, self.tcx, self.decls, clause.test, v)
                        .map(|c| self.tcx.kb.stubs().canonical(&c).to_owned())
                })
                .collect()
        });
        let within = |s: Span| clause.span.start <= s.start && s.end <= clause.span.end;
        let hands_on = f.blocks.iter().any(|b| {
            let again = match b.terminator {
                Terminator::Raise(None) => true,
                Terminator::Raise(Some(v)) => clause.caught == Some(v),
                _ => false,
            };
            again && b.term_span.is_some_and(within)
        });
        CatchClause { classes, hands_on }
    }
}
