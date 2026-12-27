//! The failures of an import that the handlers around it take ([`ImportFailure`],
//! [`super::ImportSite::handled`]): the `except` clauses whose classes may match the failure,
//! of which one whose body may end without raising takes it, and the handlers its exception
//! reaches when no clause takes it or a clause raises again.

use super::{ImportSite, may_run_code};
use crate::handlers::with_exit;
use heki_ir::walk::{Budget, FnShape, Visit, reach};
use heki_ir::{BlockId, CaughtTypes, InstKind, IrFunction, ModuleIr, Terminator};
use rustc_hash::{FxHashMap, FxHashSet};
use serde::{Deserialize, Serialize};
use std::cell::{OnceCell, RefCell};
use std::collections::BTreeSet;

/// A failure of an import, ordered by what a handler taking it takes: one that takes any import
/// error takes a missing module too.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ImportFailure {
    /// The module is not there (`ModuleNotFoundError`): not installed, or a module a project
    /// package does not have.
    MissingModule,
    /// Any `ImportError`, also a plain one: a name a module does not bind, as one still loading
    /// in an import cycle has not yet.
    AnyImportError,
}

impl ImportFailure {
    /// The builtin classes an `except` clause names to take the failure: its own class and its
    /// bases.
    fn classes(self) -> &'static [&'static str] {
        match self {
            Self::MissingModule => &[
                "ModuleNotFoundError",
                "ImportError",
                "Exception",
                "BaseException",
            ],
            Self::AnyImportError => &["ImportError", "Exception", "BaseException"],
        }
    }
}

/// What reaches a handler: the import's failure, also raised again by a clause (`raise`), or
/// an exception whose class heki does not tell: one a clause raised in its place (`raise
/// Error(...) from e`), or one a handler nested in the clause raised again.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Raised {
    Failure(ImportFailure),
    /// A plain `ImportError` no handler did anything with but raise it again: any other that may
    /// match it counts as taking it, but one that only [`goes_on`].
    Untouched,
    Other,
}

/// How an `except` clause matches what reaches it, from never to always.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Match {
    Never,
    May,
    Always,
}

/// What an exception does at a handler block or clause test it reaches
/// ([`ImportHandlers::reached`]).
enum Reached {
    /// A handler takes it: the code after the handler runs on.
    Taken,
    /// It goes on to these handler blocks and clause tests.
    PassedOn(Vec<(BlockId, Raised)>),
}

/// What the handlers around an import do with its failures.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Around {
    /// The widest failure one takes ([`super::ImportSite::handled`]). A handler that passes a
    /// missing module on but takes a plain `ImportError` (`except ModuleNotFoundError: raise`
    /// before `except ImportError:`) counts as taking any import error.
    pub(crate) handled: Option<ImportFailure>,
    /// [`super::ImportSite::raised_again`].
    pub(crate) raised_again: bool,
    /// [`super::ImportSite::answered`].
    pub(crate) answered: bool,
}

/// What the handlers of one function take of the failures of its imports, each handler walked
/// once.
pub(crate) struct ImportHandlers<'s, 'f> {
    ir: &'s ModuleIr,
    shape: &'s FnShape<'f>,
    /// [`Self::around`] by the handler block an import raises into.
    by_handler: RefCell<FxHashMap<BlockId, Around>>,
    /// Built for the functions whose imports a handler may take only.
    body_ends: OnceCell<BodyEnds>,
}

impl<'s, 'f> ImportHandlers<'s, 'f> {
    pub(crate) fn new(shape: &'s FnShape<'f>, ir: &'s ModuleIr) -> Self {
        Self {
            ir,
            shape,
            by_handler: RefCell::default(),
            body_ends: OnceCell::new(),
        }
    }

    /// What the handlers around an import in block `bb` do with its failures.
    pub(crate) fn around(&self, bb: BlockId) -> Around {
        let Some(handler) = self.shape.f.block(bb).exc_target else {
            return Around::default();
        };
        let handler = self.shape.raised_into(handler);
        let around = || Around {
            handled: [ImportFailure::AnyImportError, ImportFailure::MissingModule]
                .into_iter()
                .find(|&failure| self.takes(handler, Raised::Failure(failure))),
            raised_again: self.raises_again(handler),
            answered: self.takes(handler, Raised::Untouched),
        };
        *(self.by_handler.borrow_mut().entry(handler)).or_insert_with(around)
    }

    /// The `except` clause whose test block `b` ends in: its body, the test after it, and its
    /// classes.
    fn clause(&self, b: BlockId) -> Option<(BlockId, BlockId, Option<&CaughtTypes>)> {
        let Terminator::Branch {
            then_bb, else_bb, ..
        } = self.shape.f.block(b).terminator
        else {
            return None;
        };
        match &self.shape.f.block(then_bb).insts.first()?.kind {
            InstKind::CatchException { exc_types, .. } => {
                Some((then_bb, else_bb, exc_types.as_ref()))
            }
            _ => None,
        }
    }

    /// [`Around::raised_again`] of an import raising into `handler`. A clause of `Exception` or
    /// of any exception raising again (one that logs) says nothing of imports. A `try` whose
    /// clauses name no class the failure may match, or only a `finally` body, passes it on: the
    /// search goes on at the `try` around it. A `with` exit is not followed. One step per clause
    /// test; an open answer reports nothing.
    fn raises_again(&self, handler: BlockId) -> bool {
        let shadowed = &self.ir.constants.shadowed;
        let missing = Raised::Failure(ImportFailure::MissingModule);
        reach(
            &Budget::unmetered("import_handlers"),
            [handler],
            |b, out| {
                if let Some((_, else_bb, _)) = self.clause(b) {
                    out.push(else_bb);
                } else {
                    out.extend(self.passed_on(b));
                }
            },
            |b| match self.clause(b) {
                // The end of the clauses, or a `finally` body: what it raises again goes on
                // to the handler around it ([`Self::passed_on`]).
                None => Visit::Expand,
                Some((then_bb, _, exc_types)) => match matches(exc_types, missing, shadowed) {
                    Match::Never => Visit::Expand,
                    Match::May => Visit::Stop(false),
                    Match::Always => {
                        let ends = (self.body_ends).get_or_init(|| BodyEnds::of(self.shape));
                        Visit::Stop(
                            names_import_failure(exc_types, shadowed) == Match::Always
                                && !ends.completes[then_bb.0 as usize],
                        )
                    }
                },
            },
        )
        .open_means(None)
        .unwrap_or(false)
    }

    /// The handlers around a `try` that the missing module goes on to from `b`, the end of the
    /// clauses of a handler (which raises it again) or a `finally` body that raises it again:
    /// none when `b` may complete without raising, so that the exception stops there.
    fn passed_on(&self, b: BlockId) -> Vec<BlockId> {
        let ends = (self.body_ends).get_or_init(|| BodyEnds::of(self.shape));
        if with_exit(self.shape, b).is_some() || ends.completes[b.0 as usize] {
            return Vec::new();
        }
        (ends.raises[b.0 as usize].iter())
            .filter(|r| r.same)
            .map(|r| self.shape.raised_into(r.to))
            .collect()
    }

    /// Whether `raised`, raised into `handler`, is taken there or by a handler it reaches
    /// ([`Self::reached`]). Unmetered: each handler block and clause test is a step once per
    /// [`Raised`].
    fn takes(&self, handler: BlockId, raised: Raised) -> bool {
        reach(
            &Budget::unmetered("import_handlers"),
            [(handler, raised)],
            |(b, raised), out| {
                if let Reached::PassedOn(to) = self.reached(b, raised) {
                    out.extend(to);
                }
            },
            |(b, raised)| match self.reached(b, raised) {
                Reached::Taken => Visit::Stop(()),
                Reached::PassedOn(_) => Visit::Expand,
            },
        )
        .open_means(None)
        .is_some()
    }

    /// What `raised` does at block `b`, a handler block or a clause test: the exit of a `with`
    /// block takes it (its context manager may suppress it); an `except` clause whose classes
    /// may match it takes it when its body may end without raising ([`BodyEnds`]), and one
    /// that certainly matches hides the later clauses; a `finally` body takes it when it may
    /// leave without raising it again. What a clause or a `finally` body raises goes to the
    /// handler around it. An exception past every `except*` clause is raised again: one that
    /// a clause matched was taken there.
    fn reached(&self, b: BlockId, raised: Raised) -> Reached {
        if let Some(raise) = self.shape.group_rest(b) {
            return Reached::PassedOn(vec![(raise, raised)]);
        }
        if with_exit(self.shape, b).is_some() {
            return Reached::Taken;
        }
        let mut to = Vec::new();
        let (body, matched) = if let Some((then_bb, else_bb, exc_types)) = self.clause(b) {
            let matched = matches(exc_types, raised, &self.ir.constants.shadowed);
            if matched != Match::Always {
                to.push((else_bb, raised));
            }
            (then_bb, matched)
        } else {
            // A `finally` body, or the end of the clauses (which raises the exception again).
            (b, Match::Always)
        };
        if matched != Match::Never {
            let ends = (self.body_ends).get_or_init(|| BodyEnds::of(self.shape));
            let block = self.shape.f.block(body);
            // A test that is more than names may raise another exception before the body runs.
            let raises_only = matches!(block.terminator, Terminator::Raise(None))
                && (block.insts.iter()).all(|i| tests_names(&i.kind) == Some(true));
            let untouched = raised == Raised::Untouched;
            let goes_on = untouched && body != b && goes_on(self.ir, self.shape, body);
            if !goes_on && (ends.completes[body.0 as usize] || untouched && !raises_only) {
                return Reached::Taken;
            }
            to.extend((ends.raises[body.0 as usize].iter()).map(|r| {
                (
                    self.shape.raised_into(r.to),
                    if r.same { raised } else { Raised::Other },
                )
            }));
        }
        Reached::PassedOn(to)
    }
}

/// Whether the classes of an `except` clause are names alone, whose test runs no other code; `None`
/// for any other instruction.
fn tests_names(kind: &InstKind) -> Option<bool> {
    let InstKind::CatchException { exc_types, .. } = kind else {
        return None;
    };
    let mut classes = exc_types.iter().flat_map(|t| &t.classes);
    Some(classes.all(Option::is_some))
}

/// Whether the clause `body` tests names alone and is one block of imports and stores of names
/// that returns or leads to the code after it.
fn goes_on(ir: &ModuleIr, shape: &FnShape<'_>, body: BlockId) -> bool {
    let block = shape.f.block(body);
    (block.insts.iter()).all(|i| tests_names(&i.kind).unwrap_or(!may_run_code(ir, &i.kind)))
        && match block.terminator {
            Terminator::Jump(to) => shape.dominators().common(to, body) != body,
            ref end => matches!(end, Terminator::Return(_)),
        }
}

/// The functions that tell whether a module is there: their caller may refuse to go on without it.
pub(crate) const LOOKS: [&str; 9] = [
    "importlib.find_loader",
    "importlib.metadata.distribution",
    "importlib.metadata.version",
    "importlib.util.find_spec",
    "importlib_metadata.distribution",
    "importlib_metadata.version",
    "pkg_resources.get_distribution",
    "pkg_resources.require",
    "pkgutil.find_loader",
];

/// The calls of a function importing a module by name, and where those of one of [`LOOKS`] start.
#[derive(Default)]
pub(crate) struct ByNameCalls {
    pub(crate) sites: Vec<ImportSite>,
    pub(crate) looks: Vec<u32>,
}

/// Whether the module has an `except` clause that may name an import error: what the clause
/// stores may be why a function refuses later.
pub(super) fn has_clause(ir: &ModuleIr) -> bool {
    let mut blocks = ir.functions.iter().flat_map(|f| &f.blocks);
    blocks.any(|b| b.insts.iter().any(|i| is_clause(ir, &i.kind)))
}

fn is_clause(ir: &ModuleIr, kind: &InstKind) -> bool {
    matches!(kind, InstKind::CatchException { exc_types, .. }
        if names_import_failure(exc_types.as_ref(), &ir.constants.shadowed) != Match::Never)
}

/// Where `f` first may refuse what the project lacks, whatever asked for it: at a clause that
/// may name an import error, unless it [`goes_on`], and at a `raise`, an `assert`, or a call that
/// ends the process: in a body a load runs, and in any function when the module `has_clause`.
pub(super) fn first_refusal(ir: &ModuleIr, f: &IrFunction, has_clause: bool) -> Option<u32> {
    let shape = OnceCell::new();
    let may_end = has_clause || f.id == ir.module_fn || f.is_class_body;
    let refuses = |b: BlockId, kind: &InstKind| match kind {
        InstKind::Call { callee: name, .. } | InstKind::MethodCall { method: name, .. } => {
            may_end && ["exit", "quit", "_exit"].contains(&name.as_str())
        }
        _ => is_clause(ir, kind) && !goes_on(ir, shape.get_or_init(|| FnShape::new(f)), b),
    };
    let at = f.blocks.iter().flat_map(|b| {
        let raises = may_end && matches!(b.terminator, Terminator::Raise(_));
        let ends = b.insts.iter().filter(|i| refuses(b.id, &i.kind));
        (ends.map(|i| i.span)).chain(b.term_span.filter(|_| raises))
    });
    at.map(|span| span.start).min()
}

/// A `raise` that leaves the bodies of the blocks dominating it ([`BodyEnds`]) from one of them
/// on.
#[derive(Debug, Clone, Copy)]
struct RaiseOut {
    /// The handler it raises into.
    to: BlockId,
    /// Whether it raises again the exception the body took: a bare `raise` under no block of
    /// the body but its first that an exception enters. Under such a block it raises what
    /// entered that block (a nested handler's exception), which heki does not tell.
    same: bool,
    /// The first block, in the preorder of the dominator tree, whose body it leaves: the one
    /// after the nearest block dominating both it and its handler.
    leaves_from: u32,
}

/// How the body of each block of a function ends, the body being the blocks the block
/// dominates: it completes when a path through it reaches a block outside it by a normal edge
/// (the code after the `try`, or out of a loop) or returns, and otherwise it ends in the
/// `raise`s whose handlers are outside it; a `raise` into a handler inside it goes on in a `try`
/// of the body. An edge from block `b` to block `s` leaves the bodies of the blocks dominating
/// `b` but not `s`, those after the nearest block dominating both in the preorder of the
/// dominator tree. So one sweep up the tree from its leaves finds every body's end from its own
/// block's edges and its children's bodies, and no body is walked: the bodies of a run of
/// clauses each leading on to the rest of the function hold each other.
struct BodyEnds {
    /// Per block, whether its body completes; a block the entry does not reach dominates
    /// nothing, and its body completes.
    completes: Vec<bool>,
    /// Per block, the `raise`s leaving its body: one per handler and [`RaiseOut::same`].
    raises: Vec<Vec<RaiseOut>>,
}

impl BodyEnds {
    fn of(shape: &FnShape<'_>) -> Self {
        let (f, dominators) = (shape.f, shape.dominators());
        let number = |b: BlockId| {
            dominators
                .number(b)
                .expect("the entry reaches the blocks of the reverse postorder")
        };
        // The nearest block dominating both ends of an edge is its target or the target's
        // immediate dominator, found in one step up from the target.
        let leaves_from = |b: BlockId, to: BlockId| number(dominators.common(to, b)) + 1;
        let entered: FxHashSet<BlockId> = f.blocks.iter().filter_map(|b| b.exc_target).collect();
        let blocks = f.blocks.len();
        // Per block, the first block whose body an edge of the block's body leaves; a `return`
        // leaves every body.
        let mut leaving = vec![u32::MAX; blocks];
        let mut out = Self {
            completes: vec![true; blocks],
            raises: vec![Vec::new(); blocks],
        };
        // The reverse postorder lists a block after the blocks dominating it, so backwards each
        // block comes after the blocks of its body.
        for &b in shape.rpo().iter().rev() {
            let (i, block) = (b.0 as usize, f.block(b));
            for s in block.terminator.successors() {
                leaving[i] = leaving[i].min(leaves_from(b, s));
            }
            match block.terminator {
                Terminator::Return(_) => leaving[i] = 0,
                Terminator::Raise(raised) => {
                    if let Some(to) = block.exc_target {
                        let raise = RaiseOut {
                            to,
                            same: raised.is_none(),
                            leaves_from: leaves_from(b, to),
                        };
                        keep(&mut out.raises[i], raise);
                    }
                }
                _ => {}
            }
            let at = number(b);
            out.completes[i] = leaving[i] <= at;
            out.raises[i].retain(|r| r.leaves_from <= at);
            let Some(parent) = dominators.strict_dominator(b) else {
                continue;
            };
            let p = parent.0 as usize;
            leaving[p] = leaving[p].min(leaving[i]);
            let passed: Vec<RaiseOut> = (out.raises[i].iter())
                .map(|&r| RaiseOut {
                    same: r.same && !entered.contains(&b),
                    ..r
                })
                .collect();
            for raise in passed {
                keep(&mut out.raises[p], raise);
            }
        }
        out
    }
}

/// Adds `raise` to `raises`, once per handler and [`RaiseOut::same`]: of two, the one leaving
/// the larger bodies.
fn keep(raises: &mut Vec<RaiseOut>, raise: RaiseOut) {
    match (raises.iter_mut()).find(|r| (r.to, r.same) == (raise.to, raise.same)) {
        Some(kept) => kept.leaves_from = kept.leaves_from.min(raise.leaves_from),
        None => raises.push(raise),
    }
}

/// How an `except` clause whose classes are `types` (none for a bare `except`) matches
/// `raised`. `shadowed` are the builtins the module may rebind.
fn matches(types: Option<&CaughtTypes>, raised: Raised, shadowed: &BTreeSet<String>) -> Match {
    let Some(types) = types else {
        return Match::Always;
    };
    let failure = match raised {
        Raised::Failure(failure) => Some(failure),
        Raised::Untouched => Some(ImportFailure::AnyImportError),
        Raised::Other => None,
    };
    (types.classes.iter())
        .map(|class| match class {
            Some(class) => class_matches(class, failure, shadowed),
            None => Match::May,
        })
        .max()
        .unwrap_or(Match::May)
}

/// Whether an `except` clause whose classes are `types` names a class of an import failure
/// itself: `ImportError` or `ModuleNotFoundError` of the builtins. It may when the module may
/// rebind the name.
fn names_import_failure(types: Option<&CaughtTypes>, shadowed: &BTreeSet<String>) -> Match {
    (types.iter().flat_map(|t| t.classes.iter().flatten()))
        .map(|class| {
            let (name, qualified) = match class.strip_prefix("builtins.") {
                Some(name) => (name, true),
                None => (class.as_str(), false),
            };
            if !["ImportError", "ModuleNotFoundError"].contains(&name) {
                Match::Never
            } else if qualified || !shadowed.contains(name) {
                Match::Always
            } else {
                Match::May
            }
        })
        .max()
        .unwrap_or(Match::Never)
}

/// How the class named `class` in an `except` clause matches `failure`, or an exception of
/// a class heki does not tell (`None`). A builtin exception class the module does not rebind
/// matches when it is the failure's class or a base of it, and never otherwise (a subclass
/// does not take its base: `ModuleNotFoundError` passes a plain `ImportError` on). Any
/// other name may match.
fn class_matches(
    class: &str,
    failure: Option<ImportFailure>,
    shadowed: &BTreeSet<String>,
) -> Match {
    let (name, qualified) = match class.strip_prefix("builtins.") {
        Some(name) => (name, true),
        None => (class, false),
    };
    if !heki_ir::is_builtin_name(name) || (!qualified && shadowed.contains(name)) {
        return Match::May;
    }
    let Some(failure) = failure else {
        return if name == "BaseException" {
            Match::Always
        } else {
            Match::May
        };
    };
    if failure.classes().contains(&name) {
        return Match::Always;
    }
    let exception_class = ["Error", "Exit", "Interrupt", "Iteration", "Warning"]
        .iter()
        .any(|end| name.ends_with(end));
    if exception_class {
        Match::Never
    } else {
        Match::May
    }
}

#[cfg(test)]
mod tests {
    use super::{ImportFailure, Match, Raised, matches};
    use heki_ir::CaughtTypes;
    use std::collections::BTreeSet;

    /// The classes of a clause naming `classes` (`?` for an element that is no name).
    fn clause(classes: &[&str]) -> CaughtTypes {
        CaughtTypes {
            text: classes.join(", "),
            classes: (classes.iter())
                .map(|c| (*c != "?").then(|| (*c).to_owned()))
                .collect(),
        }
    }

    #[test]
    fn except_clauses_matching_import_failures() {
        let shadowed: BTreeSet<String> = ["KeyError".to_owned()].into();
        use ImportFailure::{AnyImportError as Any, MissingModule as Missing};
        use Match::{Always, May, Never};
        for (classes, failure, matched) in [
            (&["ImportError"][..], Any, Always),
            (&["ImportError"], Missing, Always),
            (&["ModuleNotFoundError"], Any, Never),
            (&["ModuleNotFoundError"], Missing, Always),
            (&["builtins.ModuleNotFoundError"], Missing, Always),
            (&["KeyError", "ModuleNotFoundError"], Any, May),
            (&["KeyError", "ModuleNotFoundError"], Missing, Always),
            (&["ModuleNotFoundError", "OSError"], Any, Never),
            (&["ValueError", "builtins.KeyError"], Any, Never),
            (&["OSError", "StopIteration"], Missing, Never),
            (&["SystemExit"], Any, Never),
            (&["Exception"], Missing, Always),
            (&["BaseException"], Any, Always),
            (&["OSError", "ImportError"], Missing, Always),
            (&["OSError", "?"], Missing, May),
            (&[], Missing, May),
            (&["ExceptionGroup"], Any, May),
            (&["MyError"], Missing, May),
            (&["errors.TimeoutError"], Any, May),
            (&["int"], Missing, May),
        ] {
            assert_eq!(
                matches(Some(&clause(classes)), Raised::Failure(failure), &shadowed),
                matched,
                "{classes:?} {failure:?}"
            );
        }
        for (classes, matched) in [
            (None, Always),
            (Some(&["OSError"][..]), May),
            (Some(&["BaseException"]), Always),
        ] {
            let types = classes.map(clause);
            assert_eq!(
                matches(types.as_ref(), Raised::Other, &shadowed),
                matched,
                "{classes:?}"
            );
        }
    }
}
