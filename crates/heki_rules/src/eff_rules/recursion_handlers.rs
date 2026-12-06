//! `EFF114` (`recursion-error-as-value`, opt-in): an `except` clause that takes the
//! `RecursionError` a call cycle reached from its `try` body can raise, and that no path through
//! completes by raising, so the function goes on with a value that depends on the depth of the
//! stack instead of the error.
//!
//! - **Call cycle**: a call in the `try` body runs, through calls whose bodies run on its stack,
//!   a function on a call cycle (`EffectSummary::call_cycle`). A call heki cannot resolve is not
//!   followed.
//! - **Catches RecursionError**: the clause is the first of its `try` whose classes include
//!   `RecursionError` (`RecursionError`, `RuntimeError`, `Exception`, `BaseException`, a bare
//!   `except`, or a tuple holding one, as the builtins the module does not rebind); an earlier
//!   clause of classes heki cannot tell (a name bound to a tuple, a class from outside the
//!   project and the builtins) may take it first, and stops the report. `except*` clauses are
//!   left out.
//! - **Completes normally**: every path through the clause's body ends in a fall-through, a
//!   `return`, a `break`, or a `continue`, none in a `raise` or a call that ends the process.
//!   Instructions in the body that may raise are not counted (the premise heki leaves open).
//!
//! A clause that reports the error (to `stderr`, through `logging` with the exception, or
//! `traceback`) and returns an exit status (an integer constant on every `return`) is a CLI
//! boundary: the claim holds there, and the code is deliberate. A clause that hands the exception
//! it binds on, on every path ([`HandedOn`]), is not reported: the error reaches the caller or a
//! record of failures, so a recursion too deep shows as a failure.

use crate::{CheckContext, ModuleUnit};
use heki_ast::Span;
use heki_diagnostics::Diagnostic;
use heki_effect::consumption::resolve_inst;
use heki_effect::{
    BoundCallee, CallCycle, CallSite, Callee, Facts, FuncKey, Need, ProjectDecls, Runner, SiteRole,
    TypeCtx, Val, call_cycle_parts,
};
use heki_ir::walk::{Answer, Budget, FnShape, Visit, reach};
use heki_ir::{
    BlockId, BuiltinKind, CaughtTypes, ConstLiteral, Inst, InstKind, IrFunction, Terminator, VarId,
    is_builtin_name,
};
use rustc_hash::{FxHashMap, FxHashSet};
use std::path::Path;

/// The calls a report lists from the function a reported call runs down to the function on the
/// call cycle: the first ones, so that a report stays small however long the chain is.
const MAX_LISTED_CALLS: usize = 8;

/// The builtin classes a `RecursionError` is an instance of.
const RECURSION_ERROR_CLASSES: &[&str] = &[
    "builtins.RecursionError",
    "builtins.RuntimeError",
    "builtins.Exception",
    "builtins.BaseException",
];

/// Calls that never return normally: they end the process.
const EXITS: &[&str] = &[
    "sys.exit",
    "os._exit",
    "os.abort",
    "builtins.exit",
    "builtins.quit",
];

/// The methods of `logging.Logger` that log a message.
const LOG_LEVELS: &[&str] = &[
    "debug",
    "info",
    "warning",
    "warn",
    "error",
    "exception",
    "critical",
    "fatal",
    "log",
];

/// Calls that report the exception being handled: its traceback, printed to `stderr`.
const TRACEBACK_PRINTS: &[&str] = &["traceback.print_exc", "traceback.print_exception"];

/// Whether an `except` clause takes the exception a rule asks about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Takes {
    Yes,
    No,
    /// Its classes are not all known (a name bound to a tuple, a name from outside the project
    /// and the builtins, a class of unknown value).
    Unknown,
}

/// One `except` clause of a `try`: the block testing its classes, the block its body starts in
/// (with the `CatchException`), its classes (none for a bare `except`), the
/// variable it binds the exception to, and its span.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Clause<'f> {
    pub(super) test: BlockId,
    body: BlockId,
    pub(super) types: Option<&'f CaughtTypes>,
    caught: Option<VarId>,
    pub(super) span: Span,
}

impl<'f> Clause<'f> {
    /// The clause tested in block `test` whose body starts in block `body`, when `body` starts
    /// by binding an exception.
    fn at(f: &'f IrFunction, test: BlockId, body: BlockId) -> Option<Self> {
        let inst = f.block(body).insts.first()?;
        match &inst.kind {
            InstKind::CatchException { dst, exc_types } => Some(Self {
                test,
                body,
                types: exc_types.as_ref(),
                caught: *dst,
                span: inst.span,
            }),
            _ => None,
        }
    }
}

/// What a `RecursionError` reaching a `try`'s dispatch block does there.
#[derive(Debug, Clone, Copy)]
enum Dispatch {
    /// The clause at this index takes it.
    TakenBy(usize),
    /// No clause takes it: the block ending the dispatch raises it again.
    PassedOn(BlockId),
    /// A clause may take it or not (unknown classes).
    Undecided,
}

pub(super) fn run(cx: &CheckContext<'_>, unit: &ModuleUnit<'_>, out: &mut Vec<Diagnostic>) {
    if !cx.enabled("EFF114", unit) {
        return;
    }
    let tcx = TypeCtx::new(&unit.input, cx.decls, cx.kb);
    let mut sites: Option<SitesOfFunctions<'_>> = None;
    let mut chains = CycleChains::default();
    for f in unit.input.ir.functions.iter().filter(|f| !f.is_class_body) {
        let has_handler = f.blocks.iter().any(|b| {
            matches!(
                b.insts.first().map(|i| &i.kind),
                Some(InstKind::CatchException { .. })
            )
        });
        if !has_handler {
            continue;
        }
        let sites = sites.get_or_insert_with(|| sites_of_functions(cx, unit));
        let key = CheckContext::key(unit, f);
        let Some(own_sites) = sites.get(key.qualname.as_str()) else {
            continue;
        };
        let reaches_cycle = own_sites
            .values()
            .flatten()
            .any(|site| cycle_at(cx, site).is_some());
        if !reaches_cycle {
            continue;
        }
        let shape = FnShape::new(f);
        let handlers = Handlers::of(&shape, &tcx, cx.decls);
        if !handlers
            .dispatches
            .values()
            .any(|d| matches!(d, Dispatch::TakenBy(_)))
        {
            continue;
        }
        let types = tcx.infer(f);
        let budget = Budget::of_function("EFF114", f);
        let exits = |inst: &Inst| {
            ends_process(&tcx, &types, &inst.kind)
                || own_sites
                    .get(&inst.span)
                    .is_some_and(|at| at.iter().any(|site| never_returns(cx, site)))
        };
        for (dispatch, body_blocks) in handlers.try_bodies(&shape) {
            let Some(Dispatch::TakenBy(k)) = handlers.dispatches.get(&dispatch).copied() else {
                continue;
            };
            let Some(witness) = cycle_in_try_body(cx, f, &body_blocks, own_sites) else {
                continue;
            };
            let clause = handlers.clauses[&dispatch][k];
            let Answer::Known(Some(body)) =
                completes_normally(f, &shape, &budget, clause.body, &exits)
            else {
                continue;
            };
            let handed_on = HandedOn {
                f,
                shape: &shape,
                tcx: &tcx,
                types: &types,
                caught: clause.caught,
            };
            match handed_on.on_every_path(&budget, clause.body, &body) {
                Answer::Known(true) => continue,
                // A walk spent the function's budget: the clause is open, and not reported.
                Answer::Open => continue,
                Answer::Known(false) => {}
            }
            if is_cli_boundary(f, &shape, &tcx, &types, &body, clause.caught) {
                continue;
            }
            let chain = match witness.cycle {
                CallCycle::On => None,
                CallCycle::Reaches => {
                    match chains.below(cx, &budget, (witness.callee, witness.part)) {
                        Answer::Known(chain) => chain,
                        // The walk down to the cycle spent the function's budget.
                        Answer::Open => continue,
                    }
                }
            };
            let finding = Finding {
                clause,
                witness,
                chain,
            };
            report(cx, unit, f, &key, &finding, out);
        }
    }
}

/// The call sites of a module's functions, by caller qualname, then by span.
type SitesOfFunctions<'a> = FxHashMap<&'a str, FxHashMap<Span, Vec<&'a CallSite>>>;

fn sites_of_functions<'a>(cx: &CheckContext<'a>, unit: &ModuleUnit<'_>) -> SitesOfFunctions<'a> {
    let mut out = SitesOfFunctions::default();
    let file = cx.index.files.get(&unit.input.path);
    for site in file.into_iter().flat_map(|f| &f.call_sites) {
        out.entry(site.caller.qualname.as_str())
            .or_default()
            .entry(site.span)
            .or_default()
            .push(site);
    }
    out
}

/// The `except` clauses of a function's `try` statements, by dispatch block (the block an
/// exception raised in a `try` body goes to first), and what each dispatch does with a
/// `RecursionError`.
struct Handlers<'f> {
    clauses: FxHashMap<BlockId, Vec<Clause<'f>>>,
    dispatches: FxHashMap<BlockId, Dispatch>,
}

impl<'f> Handlers<'f> {
    fn of(shape: &FnShape<'f>, tcx: &TypeCtx<'_>, decls: &ProjectDecls) -> Self {
        let f = shape.f;
        // A block an `except*` clause raises into is no dispatch: no clause of its `try` takes
        // what the clause raised.
        let landing: FxHashSet<BlockId> = (f.blocks.iter())
            .filter_map(|b| b.exc_target.map(|h| shape.raised_into(h)))
            .collect();
        let mut out = Self {
            clauses: FxHashMap::default(),
            dispatches: FxHashMap::default(),
        };
        for d in landing {
            let (clauses, end) = clause_chain(shape, d);
            if clauses.is_empty() {
                continue;
            }
            let mut dispatch = end.map_or(Dispatch::Undecided, Dispatch::PassedOn);
            for (k, clause) in clauses.iter().enumerate() {
                let takes = clause_takes(shape, tcx, decls, clause, |_, fqn| {
                    fqn.map_or(Takes::Unknown, |fqn| class_takes(decls, fqn))
                });
                match takes {
                    Takes::Yes => {
                        dispatch = Dispatch::TakenBy(k);
                        break;
                    }
                    Takes::Unknown => {
                        dispatch = Dispatch::Undecided;
                        break;
                    }
                    Takes::No => {}
                }
            }
            out.clauses.insert(d, clauses);
            out.dispatches.insert(d, dispatch);
        }
        out
    }

    /// The blocks of each `try` body whose `RecursionError` reaches the dispatch block that
    /// takes it ([`Self::taking_dispatch`]), by dispatch block, in block order.
    fn try_bodies(&self, shape: &FnShape<'_>) -> Vec<(BlockId, Vec<BlockId>)> {
        let mut taking: FxHashMap<BlockId, Option<BlockId>> = FxHashMap::default();
        let mut bodies: FxHashMap<BlockId, Vec<BlockId>> = FxHashMap::default();
        for b in &shape.f.blocks {
            let Some(landing) = b.exc_target else {
                continue;
            };
            let dispatch = *taking
                .entry(landing)
                .or_insert_with(|| self.taking_dispatch(shape, landing));
            if let Some(d) = dispatch {
                bodies.entry(d).or_default().push(b.id);
            }
        }
        let mut out: Vec<(BlockId, Vec<BlockId>)> = bodies.into_iter().collect();
        out.sort_unstable_by_key(|(d, _)| *d);
        out
    }

    /// The dispatch block where a `RecursionError` raised into `landing` (a block's exception
    /// target) is taken or may be: past the exits of `with` statements (the context managers
    /// are taken to let it through) and past `try` statements none of whose clauses takes it.
    /// `None` when it reaches no such block heki follows (a `finally` body, which raises it
    /// again after running).
    fn taking_dispatch(&self, shape: &FnShape<'_>, landing: BlockId) -> Option<BlockId> {
        let f = shape.f;
        // What an `except*` clause raises goes past the clauses of its `try`.
        let enter = |b: BlockId| match shape.raised_into(b) {
            raise if raise != b => f.block(raise).exc_target,
            _ => Some(b),
        };
        let mut at = enter(landing)?;
        // Each step goes out to an enclosing statement, so there are fewer than the blocks.
        for _ in 0..f.blocks.len() {
            let exits_with = || {
                matches!(
                    f.block(at).insts.first().map(|i| &i.kind),
                    Some(InstKind::ExitWith { .. })
                )
            };
            at = match self.dispatches.get(&at) {
                Some(Dispatch::TakenBy(_) | Dispatch::Undecided) => break,
                Some(Dispatch::PassedOn(end)) => enter(f.block(*end).exc_target?)?,
                None if exits_with() => enter(f.block(at).exc_target?)?,
                None => return None,
            };
        }
        Some(at)
    }
}

/// The clauses a dispatch block tests in turn, and the block that raises the exception again
/// when none takes it (for `except*` clauses, the one raising the group again).
/// `None` when the chain ends otherwise.
pub(crate) fn clause_chain<'f>(
    shape: &FnShape<'f>,
    dispatch: BlockId,
) -> (Vec<Clause<'f>>, Option<BlockId>) {
    let f = shape.f;
    let mut clauses = Vec::new();
    let mut test = dispatch;
    // Each clause's test block comes after the previous one's, so the chain has fewer links
    // than the function has blocks.
    for _ in 0..f.blocks.len() {
        if let Some(raise) = shape.group_rest(test) {
            return (clauses, Some(raise));
        }
        match f.block(test).terminator {
            Terminator::Branch {
                then_bb, else_bb, ..
            } => {
                let Some(clause) = Clause::at(f, test, then_bb) else {
                    break;
                };
                clauses.push(clause);
                test = else_bb;
            }
            Terminator::Raise(None) if !clauses.is_empty() => return (clauses, Some(test)),
            _ => break,
        }
    }
    (clauses, None)
}

/// Whether the clause takes the exception a rule asks about: a bare `except` takes it, and
/// otherwise the classes the clause names (a tuple display of them included) are asked one by one
/// through `of_class`, given a class's value and the fqn it names ([`class_named`]). `Yes` for
/// one class decides the clause; `Unknown` for one makes it unknown unless another takes it.
pub(crate) fn clause_takes(
    shape: &FnShape<'_>,
    tcx: &TypeCtx<'_>,
    decls: &ProjectDecls,
    clause: &Clause<'_>,
    of_class: impl Fn(VarId, Option<&str>) -> Takes,
) -> Takes {
    if clause.types.is_none() {
        return Takes::Yes;
    }
    // A name the clause reads without an instruction (a parameter) is of no class heki knows.
    let Some(root) = type_expression(shape.f, clause.test) else {
        return Takes::Unknown;
    };
    let classes: Vec<VarId> = match type_expression_inst(shape.f, clause.test) {
        Some(InstKind::AllocBuiltin {
            kind: BuiltinKind::Tuple,
            elems,
            ..
        }) => elems.clone(),
        _ => vec![root],
    };
    let mut takes = Takes::No;
    for class in classes {
        let fqn = class_named(shape, tcx, decls, clause.test, class);
        match of_class(class, fqn.as_deref()) {
            Takes::Yes => return Takes::Yes,
            Takes::No => {}
            Takes::Unknown => takes = Takes::Unknown,
        }
    }
    takes
}

/// Whether `except C` takes a `RecursionError`, `fqn` naming `C` ([`class_named`]). Only a
/// builtin and a class statement of the project are known: a class statement makes a new class,
/// never one of [`RECURSION_ERROR_CLASSES`]. Any other name may be bound to one of them, or to a
/// tuple holding one (`threading.ThreadError` is `RuntimeError`), and a name nothing heki reads
/// binds comes back as a builtin of that name (one a star import may bind).
fn class_takes(decls: &ProjectDecls, fqn: &str) -> Takes {
    match fqn.strip_prefix("builtins.") {
        Some(name) if is_builtin_name(name) => {
            if RECURSION_ERROR_CLASSES.contains(&fqn) {
                Takes::Yes
            } else {
                Takes::No
            }
        }
        _ if decls.is_project_class(fqn) => Takes::No,
        _ => Takes::Unknown,
    }
}

/// The classes the earlier `except` clauses of the same `try` name, by the variable each clause
/// binds its exception to (`except E as e`), each by its fqn ([`class_named`]): Python takes the
/// first clause that matches, so the exception a later clause binds is an instance of none of
/// them. A class of no known fqn is left out (it rules out nothing heki can name).
///
/// The classes of one `try` are kept once, in clause order, and a clause's are the ones before
/// it, so the classes of a `try` with many clauses take room in proportion to them.
pub(crate) struct EarlierClauses {
    names: Vec<String>,
    /// Per variable, the range of `names` the clauses before its own name.
    before: FxHashMap<VarId, std::ops::Range<usize>>,
}

impl EarlierClauses {
    pub(crate) fn of(shape: &FnShape<'_>, tcx: &TypeCtx<'_>, decls: &ProjectDecls) -> Self {
        let f = shape.f;
        let mut out = Self {
            names: Vec::new(),
            before: FxHashMap::default(),
        };
        let dispatches: FxHashSet<BlockId> = (f.blocks.iter())
            .filter_map(|b| b.exc_target.map(|h| shape.raised_into(h)))
            .collect();
        for d in dispatches {
            let (clauses, _) = clause_chain(shape, d);
            let start = out.names.len();
            for clause in &clauses {
                if let Some(caught) = clause.caught {
                    out.before.insert(caught, start..out.names.len());
                }
                let names = std::cell::RefCell::new(&mut out.names);
                clause_takes(shape, tcx, decls, clause, |_, fqn| {
                    names.borrow_mut().extend(fqn.map(str::to_owned));
                    Takes::No
                });
            }
        }
        out
    }

    /// The classes the clauses before the one binding `caught` name: none for a variable no
    /// clause binds.
    pub(crate) fn before(&self, caught: VarId) -> &[String] {
        self.before
            .get(&caught)
            .map_or(&[], |r| &self.names[r.clone()])
    }
}

/// The fqn of the object the value `v` of a clause's class expression (computed in block
/// `test`) names, through re-exports and module aliases: a module-level name, or an attribute of
/// one naming a module (`builtins.RuntimeError`, `errors.Base` for `Base = Exception`); `None`
/// for anything else (a local variable, a call).
pub(crate) fn class_named(
    shape: &FnShape<'_>,
    tcx: &TypeCtx<'_>,
    decls: &ProjectDecls,
    test: BlockId,
    v: VarId,
) -> Option<String> {
    let defined = |v: VarId| {
        shape
            .defining(v)
            .filter(|(b, _)| *b == test)
            .map(|(_, i)| &i.kind)
    };
    let global = |kind: Option<&InstKind>| match kind? {
        InstKind::LoadGlobal { name, .. } | InstKind::LoadName { name, .. } => {
            tcx.named_object(name)
        }
        _ => None,
    };
    match defined(v)? {
        InstKind::AttrLoad { obj, attr, .. } => {
            let module = global(defined(*obj))?;
            Some(decls.object_named(&format!("{module}.{attr}"), tcx.asker()))
        }
        kind => global(Some(kind)),
    }
}

/// The instruction computing a clause's classes: the last one before the constant the clause's
/// test branches on (the test itself is not modeled).
pub(super) fn type_expression_inst(f: &IrFunction, test: BlockId) -> Option<&InstKind> {
    let insts = &f.block(test).insts;
    let (_, before) = insts.split_last()?;
    before.last().map(|i| &i.kind)
}

/// The value of a clause's classes ([`type_expression_inst`]).
pub(super) fn type_expression(f: &IrFunction, test: BlockId) -> Option<VarId> {
    type_expression_inst(f, test)?.dst()
}

/// The span of a clause's `except` line: from `except` to the end of its classes.
fn header_span(f: &IrFunction, clause: &Clause<'_>) -> Span {
    let start = clause.span.start;
    let insts = &f.block(clause.test).insts;
    let end = insts[..insts.len().saturating_sub(1)]
        .iter()
        .map(|i| i.span.end)
        .filter(|end| *end > start)
        .max()
        .unwrap_or(start + "except".len() as u32);
    Span { start, end }
}

/// A call in the `try` body that runs a call cycle: the site, the callee, its fact, and the part
/// of the callee's facts the call takes ([`Step`]).
#[derive(Clone, Copy)]
struct Witness<'a> {
    site: &'a CallSite,
    callee: &'a FuncKey,
    cycle: CallCycle,
    part: Option<usize>,
}

/// A function a chain runs, and the part of its facts the chain takes there: the facts it has
/// whatever its parameters are (`None`), or its way of that index
/// ([`heki_effect::EffectSummary::provided_ways`]). A way's facts arrive only when the
/// parameters are instances of the subclasses it needs, so the chain below goes on through a
/// call bringing the way's needs, never through a call whose override the receiver cannot run.
type Step<'a> = (&'a FuncKey, Option<usize>);

/// The call of a `try` body (`body_blocks`, [`Handlers::try_bodies`]) that runs a function on a
/// call cycle on the function's stack: the first, in block order, of a function on the cycle,
/// else the first of one reaching it.
fn cycle_in_try_body<'a>(
    cx: &CheckContext<'a>,
    f: &IrFunction,
    body_blocks: &[BlockId],
    sites: &FxHashMap<Span, Vec<&'a CallSite>>,
) -> Option<Witness<'a>> {
    body_blocks
        .iter()
        .flat_map(|b| &f.block(*b).insts)
        .flat_map(|inst| sites.get(&inst.span).into_iter().flatten())
        .filter_map(|site| cycle_at(cx, site))
        .reduce(|first, w| {
            if first.cycle != CallCycle::On && w.cycle == CallCycle::On {
                w
            } else {
                first
            }
        })
}

/// A project callee of `site` whose facts that run during the call reach a call cycle: one on
/// the cycle first, and the part the callee has whatever its parameters are before a way.
fn cycle_at<'a>(cx: &CheckContext<'a>, site: &'a CallSite) -> Option<Witness<'a>> {
    arrivals(cx, site)
        .into_iter()
        .map(|(w, _)| w)
        .max_by_key(|w| (w.cycle, w.part.is_none()))
}

/// The parts of the facts of `site`'s project callees that run during the call and reach a call
/// cycle, each with the needs, in the caller's terms, it arrives under
/// ([`call_cycle_parts`]).
fn arrivals<'a>(cx: &CheckContext<'a>, site: &'a CallSite) -> Vec<(Witness<'a>, Vec<Need>)> {
    if site.runner == Runner::Worker {
        return Vec::new();
    }
    (site.project_callees().iter())
        .flat_map(|bc| callee_arrivals(cx, site, bc).unwrap_or_default())
        .collect()
}

/// [`arrivals`] of one callee: none when it has no summary, or the call hands on none of the
/// facts that run during it.
fn callee_arrivals<'a>(
    cx: &CheckContext<'a>,
    site: &'a CallSite,
    bc: &'a BoundCallee,
) -> Option<Vec<(Witness<'a>, Vec<Need>)>> {
    let callee = cx.index.summary(&bc.callee)?;
    let delivery = cx.index.delivery(site, callee)?;
    if delivery.into != Facts::Body {
        return None;
    }
    let facts = callee.facts(delivery.from)?;
    // The ways of what iterating a plain function's result runs are not its body's.
    let body_ways = std::ptr::eq(facts, callee);
    let parts = call_cycle_parts(facts, callee, site, bc).into_iter();
    Some(
        parts
            .map(|(part, cycle, needs)| {
                let witness = Witness {
                    site,
                    callee: &bc.callee,
                    cycle,
                    part: part.filter(|_| body_ways),
                };
                (witness, needs)
            })
            .collect(),
    )
}

/// The first call from a function down to a function on a call cycle, run on its stack (none
/// for a function on the cycle), and the function on the cycle the calls from there end in.
#[derive(Clone, Copy)]
struct Hop<'a> {
    call: Option<Witness<'a>>,
    member: &'a FuncKey,
}

/// The calls from the callee of a reported call down to a function on a call cycle: the first
/// [`MAX_LISTED_CALLS`] of them, and the function on the cycle they end in.
struct Chain<'a> {
    calls: Vec<Witness<'a>>,
    member: &'a FuncKey,
}

/// The chains below the calls one module's check reports: the call sites of each file a chain
/// enters, indexed by caller once, and each step's first call down to a call cycle ([`Hop`]),
/// decided once for all the chains through it (`None`: its calls reach none).
#[derive(Default)]
struct CycleChains<'a> {
    sites: FxHashMap<&'a Path, FxHashMap<&'a FuncKey, Vec<&'a CallSite>>>,
    hops: FxHashMap<Step<'a>, Option<Hop<'a>>>,
}

impl<'a> CycleChains<'a> {
    /// The chain from `callee`, a step reaching a call cycle, down to a function on it (`None`
    /// when its calls reach none: the cycle is reached through what iterating its result runs).
    /// Open when the walk spends `budget`, the reporting function's.
    fn below(
        &mut self,
        cx: &CheckContext<'a>,
        budget: &Budget,
        callee: Step<'a>,
    ) -> Answer<Option<Chain<'a>>> {
        self.decide(cx, budget, callee).map(|first| {
            let first = first?;
            let mut calls = Vec::new();
            let mut call = first.call;
            while let Some(w) = call
                && calls.len() < MAX_LISTED_CALLS
            {
                calls.push(w);
                // Each step on a decided chain has its own hop decided.
                call = self
                    .hops
                    .get(&(w.callee, w.part))
                    .copied()
                    .flatten()
                    .and_then(|h| h.call);
            }
            Some(Chain {
                calls,
                member: first.member,
            })
        })
    }

    /// The hop of `start`, from a walk down its calls that ends at a function on a call cycle or
    /// at a step whose hop an earlier walk decided: the steps on the way take the hop to the next
    /// one. A walk ending at neither decides that no step it visited reaches a cycle.
    fn decide(
        &mut self,
        cx: &CheckContext<'a>,
        budget: &Budget,
        start: Step<'a>,
    ) -> Answer<Option<Hop<'a>>> {
        if let Some(hop) = self.hops.get(&start) {
            return Answer::Known(*hop);
        }
        let mut reached_by: FxHashMap<Step<'a>, (Step<'a>, Witness<'a>)> = FxHashMap::default();
        let mut visited: Vec<Step<'a>> = Vec::new();
        let (sites, hops) = (&mut self.sites, &self.hops);
        let found = reach(
            budget,
            [start],
            |step: Step<'a>, next| {
                let (k, _) = step;
                let own = cx
                    .index
                    .file_of(k)
                    .and_then(|path| sites_by_caller(cx, sites, path).get(k));
                let calls: Vec<(Witness<'a>, Vec<Need>)> = (own.into_iter().flatten())
                    .flat_map(|site| {
                        // The one [`cycle_at`] picks at a site first.
                        let mut at = arrivals(cx, site);
                        at.reverse();
                        at.sort_by_key(|(w, _)| std::cmp::Reverse((w.cycle, w.part.is_none())));
                        at
                    })
                    .collect();
                let wanted = way_needs(cx, step);
                // Past the limits of the ways, a part holds what any of its calls brings.
                let joined = calls.iter().any(|(_, needs)| needs == wanted);
                for (w, needs) in calls {
                    let to = (w.callee, w.part);
                    if (!joined || needs == wanted) && to != start && !reached_by.contains_key(&to)
                    {
                        next.push(to);
                        reached_by.insert(to, (step, w));
                    }
                }
            },
            |step| {
                visited.push(step);
                match hops.get(&step) {
                    Some(Some(hop)) => Visit::Stop((step, hop.member)),
                    Some(None) => Visit::Prune,
                    None if on_call_cycle(cx, step) => Visit::Stop((step, step.0)),
                    None => Visit::Expand,
                }
            },
        );
        match found {
            Answer::Open => Answer::Open,
            Answer::Known(None) => {
                for step in visited {
                    self.hops.insert(step, None);
                }
                Answer::Known(None)
            }
            Answer::Known(Some((end, member))) => {
                self.hops
                    .entry(end)
                    .or_insert(Some(Hop { call: None, member }));
                let mut at = end;
                while let Some((from, w)) = reached_by.remove(&at) {
                    at = from;
                    let hop = Hop {
                        call: Some(w),
                        member,
                    };
                    self.hops.insert(at, Some(hop));
                }
                Answer::Known(self.hops[&start])
            }
        }
    }
}

/// The needs of the part of a function's facts `step` takes, in its own terms: none for the
/// facts it has whatever its parameters are.
fn way_needs<'a>(cx: &CheckContext<'a>, (k, part): Step<'a>) -> &'a [Need] {
    part.and_then(|i| cx.index.summary(k)?.provided_ways().get(i))
        .map_or(&[], |w| w.needs.as_slice())
}

/// The call sites of the file at `path`, by caller, indexed the first time a chain enters it.
fn sites_by_caller<'s, 'a>(
    cx: &CheckContext<'a>,
    sites: &'s mut FxHashMap<&'a Path, FxHashMap<&'a FuncKey, Vec<&'a CallSite>>>,
    path: &'a Path,
) -> &'s FxHashMap<&'a FuncKey, Vec<&'a CallSite>> {
    sites.entry(path).or_insert_with(|| {
        let mut by_caller: FxHashMap<&'a FuncKey, Vec<&'a CallSite>> = FxHashMap::default();
        for site in &cx.index.files[path].call_sites {
            by_caller.entry(&site.caller).or_default().push(site);
        }
        by_caller
    })
}

/// Whether the function of `step` is on a call cycle: whatever its parameters are, or through
/// the way the step takes.
fn on_call_cycle(cx: &CheckContext<'_>, (k, part): Step<'_>) -> bool {
    cx.index.summary(k).is_some_and(|s| {
        s.call_cycle == Some(CallCycle::On)
            && (!s.on_call_cycle_only_provided()
                || part
                    .and_then(|i| s.provided_ways().get(i))
                    .is_some_and(|w| w.on_call_cycle))
    })
}

/// Whether the call at `site` never returns normally: each of its project callees, at least one,
/// returns on no path (`MustExec::never_returns`: it always raises, or never ends).
fn never_returns(cx: &CheckContext<'_>, site: &CallSite) -> bool {
    site.role == SiteRole::Call
        && !site.project_callees().is_empty()
        && site.project_callees().iter().all(|bc| {
            cx.index
                .summary(&bc.callee)
                .and_then(|s| s.must_exec.as_deref())
                .is_some_and(|m| m.never_returns)
        })
}

/// Whether the call `kind` ends the process ([`EXITS`]).
fn ends_process(tcx: &TypeCtx<'_>, types: &FxHashMap<VarId, Val>, kind: &InstKind) -> bool {
    match resolve_inst(tcx, types, kind) {
        Callee::External(symbol) => EXITS.contains(&symbol.as_str()),
        _ => false,
    }
}

/// The blocks of the clause body starting in `start`, when every path through it completes
/// normally: the blocks `start` dominates and reaches by normal edges, none of which raises or
/// calls one of [`EXITS`]. A path leaving them (to the code after the `try`, through
/// `break`, `continue`, or the end of the body) or returning completes. `Known(None)` when a
/// path raises; `Open` when the walk spends its budget.
fn completes_normally(
    f: &IrFunction,
    shape: &FnShape<'_>,
    budget: &Budget,
    start: BlockId,
    exits: &dyn Fn(&Inst) -> bool,
) -> Answer<Option<Vec<BlockId>>> {
    let dominators = shape.dominators();
    let mut body = Vec::new();
    let raises = reach(
        budget,
        [start],
        |b, next| next.extend(f.block(b).terminator.successors()),
        |b| {
            if !dominators.dominates(start, b) {
                return Visit::Prune;
            }
            body.push(b);
            let block = f.block(b);
            if block.insts.iter().any(exits) || matches!(block.terminator, Terminator::Raise(_)) {
                Visit::Stop(())
            } else {
                Visit::Expand
            }
        },
    );
    raises.map(|raised| raised.is_none().then_some(body))
}

/// Whether the clause body (`body`, binding the exception to `caught`) is a CLI boundary: it
/// reports the error and returns an integer constant, an exit status, on every `return` (at
/// least one).
fn is_cli_boundary(
    f: &IrFunction,
    shape: &FnShape<'_>,
    tcx: &TypeCtx<'_>,
    types: &FxHashMap<VarId, Val>,
    body: &[BlockId],
    caught: Option<VarId>,
) -> bool {
    let mut returns = body
        .iter()
        .filter_map(|b| match f.block(*b).terminator {
            Terminator::Return(value) => Some(value),
            _ => None,
        })
        .peekable();
    let exit_status = |value: Option<VarId>| {
        value.is_some_and(|v| tcx.int_constant_in(shape, v, types).is_some())
    };
    if returns.peek().is_none() || !returns.all(exit_status) {
        return false;
    }
    body.iter()
        .flat_map(|b| &f.block(*b).insts)
        .any(|inst| reports_error(shape, tcx, types, &inst.kind, caught))
}

/// Whether the call `kind` reports the error being handled: writes to `sys.stderr` (`print` with
/// `file=sys.stderr`, `sys.stderr.write`), prints the traceback, or logs through `logging` with
/// the exception (`exception()`, `exc_info=`, or the caught exception, or text formatted from
/// it, as an argument).
fn reports_error(
    shape: &FnShape<'_>,
    tcx: &TypeCtx<'_>,
    types: &FxHashMap<VarId, Val>,
    kind: &InstKind,
    caught: Option<VarId>,
) -> bool {
    let is_stderr = |v: VarId| match shape.inst(v).map(|i| &i.kind) {
        Some(InstKind::AttrLoad { obj, attr, .. }) => {
            attr == "stderr" && matches!(types.get(obj), Some(Val::Ref(m)) if m == "sys")
        }
        _ => false,
    };
    let (args, kwargs) = match kind {
        InstKind::MethodCall { recv, method, .. }
            if is_stderr(*recv) && matches!(method.as_str(), "write" | "writelines") =>
        {
            return true;
        }
        InstKind::Call { args, kwargs, .. } | InstKind::MethodCall { args, kwargs, .. } => {
            (args, kwargs)
        }
        _ => return false,
    };
    let level = match (resolve_inst(tcx, types, kind), kind) {
        (Callee::External(symbol), _) if symbol == "builtins.print" => {
            return kwargs
                .iter()
                .any(|(name, v)| name.as_deref() == Some("file") && is_stderr(*v));
        }
        (Callee::External(symbol), _) if TRACEBACK_PRINTS.contains(&symbol.as_str()) => {
            return true;
        }
        (Callee::External(symbol), _) => {
            match symbol
                .strip_prefix("logging.Logger.")
                .or_else(|| symbol.strip_prefix("logging."))
            {
                Some(level) => level.to_owned(),
                None => return false,
            }
        }
        // A logger of a class heki does not know (a parameter, an attribute, another library's
        // logger): a method named as a logging level.
        (Callee::Unresolved, InstKind::MethodCall { method, .. })
            if LOG_LEVELS.contains(&method.as_str()) =>
        {
            method.clone()
        }
        _ => return false,
    };
    // The exception, or a replacement field formatting it (`f"{error}"`, `f"{error!r}"`).
    let field_of_caught = |v: VarId| {
        let mut v = shape.copy_root(v);
        // A field is a `Format`, of a `Convert` with a conversion: at most two steps.
        for _ in 0..2 {
            match shape.inst(v).map(|i| &i.kind) {
                Some(InstKind::Format { value, .. } | InstKind::Convert { value, .. }) => {
                    v = shape.copy_root(*value);
                }
                _ => break,
            }
        }
        caught == Some(v)
    };
    let from_caught = |v: VarId| {
        field_of_caught(v)
            || matches!(
                shape.inst(shape.copy_root(v)).map(|i| &i.kind),
                Some(InstKind::BuildString { parts, .. }) if parts.iter().any(|p| field_of_caught(*p))
            )
    };
    level == "exception"
        || kwargs
            .iter()
            .any(|(name, _)| name.as_deref() == Some("exc_info"))
        || args
            .iter()
            .chain(kwargs.iter().map(|(_, v)| v))
            .any(|v| from_caught(*v))
}

/// Builtins whose result carries the value they are given (its text, its type, one of its
/// attributes) without handing it on.
const CARRIERS: &[&str] = &[
    "builtins.str",
    "builtins.repr",
    "builtins.ascii",
    "builtins.format",
    "builtins.type",
    "builtins.getattr",
    "builtins.vars",
];

/// Builtins that only test the value they are given: their result does not carry it.
const TESTS: &[&str] = &[
    "builtins.isinstance",
    "builtins.issubclass",
    "builtins.hasattr",
    "builtins.callable",
    "builtins.id",
    "builtins.hash",
    "builtins.bool",
    "builtins.len",
];

/// The exception an `except` clause binds (`caught`), and whether its body hands it on.
///
/// A value carries the exception when it is the exception or is built from it: copied (`err =
/// exc`, a merge of such values), formatted (`f"{exc}"`, `"%s" % exc`, `str(exc)`,
/// `"{}".format(exc)`, `type(exc).__name__`), an attribute or item of it (`exc.args[0]`), a
/// container or closure holding it, an item iterated from it, or the result of a method called
/// on it. The body hands the exception on where it passes such a value to any other call (a
/// function of the project or not, `print`, a logger at any level, `list.append`), stores it in
/// an attribute, an item, a global or a nonlocal name, yields it, or returns it. Binding it to a
/// local name (`_ = exc`), deleting the name, or calling a method of the exception itself
/// (`exc.add_note(...)`) hands nothing on: what is not read after the clause is lost. Only the
/// bound exception counts: a clause printing the traceback without binding it is judged as a
/// CLI boundary ([`is_cli_boundary`]). A call is
/// taken to keep what it is given, as heki cannot tell what a call does with it: a log at a low
/// level still records the error, and the level is the program's choice.
struct HandedOn<'a, 'f> {
    f: &'f IrFunction,
    shape: &'a FnShape<'f>,
    tcx: &'a TypeCtx<'a>,
    types: &'a FxHashMap<VarId, Val>,
    caught: Option<VarId>,
}

impl HandedOn<'_, '_> {
    /// Whether every path through the clause body (`body`, entered at `start`, every path of
    /// which completes normally) hands the exception on before it leaves the body or returns.
    /// `Open` when a walk spends the function's budget.
    ///
    /// A merge carries the exception on a path only by the value the path brings to it, so the
    /// values carrying it are those every path still to decide carries it on: a merge carries it
    /// when each value it takes from a block reached before the exception is handed on carries
    /// it ([`Self::carrying_values`]). Each round finds the blocks reached that way with the
    /// values of the round before, until no path drops the exception or the values stay the
    /// same; the values only grow, a round for each merge at most.
    fn on_every_path(&self, budget: &Budget, start: BlockId, body: &[BlockId]) -> Answer<bool> {
        let inside: FxHashSet<BlockId> = body.iter().copied().collect();
        // In a module body, or under `global` or `nonlocal`, the clause binds its name by a store
        // of the exception under that name.
        let binding = self.caught.and_then(|v| self.f.var_name(v));
        let mut undecided: Option<FxHashSet<BlockId>> = None;
        let mut before: Option<FxHashSet<VarId>> = None;
        loop {
            let carried = match self.carrying_values(budget, body, undecided.as_ref()) {
                Answer::Known(carried) => carried,
                Answer::Open => return Answer::Open,
            };
            if before.as_ref() == Some(&carried) {
                return Answer::Known(false);
            }
            let hands_on = |b: BlockId| {
                let block = self.f.block(b);
                block
                    .insts
                    .iter()
                    .any(|inst| self.hands_on(&inst.kind, &carried, binding))
                    || matches!(block.terminator, Terminator::Return(Some(v)) if carried.contains(&v))
            };
            let mut reached = FxHashSet::default();
            let mut drops = false;
            let walk = reach(
                budget,
                [start],
                |b, next| next.extend(self.f.block(b).terminator.successors()),
                |b| {
                    if !inside.contains(&b) {
                        // The path left the clause body without handing the exception on.
                        drops = true;
                        return Visit::<()>::Prune;
                    }
                    if hands_on(b) {
                        return Visit::Prune;
                    }
                    reached.insert(b);
                    match self.f.block(b).terminator {
                        Terminator::Return(_) => {
                            drops = true;
                            Visit::Prune
                        }
                        _ => Visit::Expand,
                    }
                },
            );
            if walk.is_open() {
                return Answer::Open;
            }
            if !drops {
                return Answer::Known(true);
            }
            undecided = Some(reached);
            before = Some(carried);
        }
    }

    /// The values of `body` that carry the exception on every path through the blocks
    /// `undecided` (every block when `None`): a merge carries it when each value it takes from
    /// one of those blocks does (`result = exc if verbose else None` carries it on no path the
    /// `else` side takes). From the values the exception flows into, the merges lacking one and
    /// what is built only from them are taken out.
    fn carrying_values(
        &self,
        budget: &Budget,
        body: &[BlockId],
        undecided: Option<&FxHashSet<BlockId>>,
    ) -> Answer<FxHashSet<VarId>> {
        let mut carried_by: FxHashMap<VarId, Vec<VarId>> = FxHashMap::default();
        let mut merges: FxHashMap<VarId, &[(BlockId, VarId)]> = FxHashMap::default();
        let mut built_from: FxHashMap<VarId, Vec<VarId>> = FxHashMap::default();
        for b in body {
            let block = self.f.block(*b);
            for phi in &block.phis {
                merges.insert(phi.dst, &phi.incoming);
                for (_, v) in &phi.incoming {
                    carried_by.entry(*v).or_default().push(phi.dst);
                }
            }
            for inst in &block.insts {
                if let Some(dst) = inst.kind.dst() {
                    let operands = self.carried_operands(&inst.kind);
                    for v in &operands {
                        carried_by.entry(*v).or_default().push(dst);
                    }
                    built_from.entry(dst).or_default().extend(operands);
                }
            }
        }
        let mut carried = FxHashSet::default();
        let walk = reach(
            budget,
            self.caught,
            |v, next| next.extend(carried_by.get(&v).into_iter().flatten()),
            |v| {
                carried.insert(v);
                Visit::<()>::Expand
            },
        );
        if walk.is_open() {
            return Answer::Open;
        }
        let lacks = |v: VarId, carried: &FxHashSet<VarId>| match merges.get(&v) {
            Some(incoming) => incoming.iter().any(|(from, value)| {
                undecided.is_none_or(|u| u.contains(from)) && !carried.contains(value)
            }),
            None => {
                Some(v) != self.caught
                    && !(built_from.get(&v).into_iter().flatten()).any(|o| carried.contains(o))
            }
        };
        let mut lacking: Vec<VarId> = (carried.iter().copied())
            .filter(|v| merges.contains_key(v) && lacks(*v, &carried))
            .collect();
        while let Some(v) = lacking.pop() {
            if !carried.remove(&v) {
                continue;
            }
            for u in carried_by.get(&v).into_iter().flatten() {
                if carried.contains(u) && lacks(*u, &carried) {
                    lacking.push(*u);
                }
            }
        }
        Answer::Known(carried)
    }

    /// The operands of `kind` whose value its result carries.
    fn carried_operands(&self, kind: &InstKind) -> Vec<VarId> {
        match kind {
            InstKind::Copy { .. }
            | InstKind::BinOp { .. }
            | InstKind::Convert { .. }
            | InstKind::Format { .. }
            | InstKind::BuildString { .. }
            | InstKind::AttrLoad { .. }
            | InstKind::SubscriptLoad { .. }
            | InstKind::AllocBuiltin { .. }
            | InstKind::DictLiteral { .. }
            | InstKind::MakeClosure { .. }
            | InstKind::MakeGenExpr { .. }
            | InstKind::MakeIter { .. }
            | InstKind::IterNext { .. } => kind.operands(),
            InstKind::MethodCall {
                recv, args, kwargs, ..
            } if self.formats(*recv) => std::iter::once(*recv)
                .chain(args.iter().copied())
                .chain(kwargs.iter().map(|(_, v)| *v))
                .collect(),
            InstKind::MethodCall { recv, .. } => vec![*recv],
            InstKind::Call { args, kwargs, .. }
                if kind.comprehension_operands().is_some() || self.is_external(kind, CARRIERS) =>
            {
                args.iter()
                    .copied()
                    .chain(kwargs.iter().map(|(_, v)| *v))
                    .collect()
            }
            _ => Vec::new(),
        }
    }

    /// Whether the instruction `kind` hands on a value of `carried` ([`HandedOn`]).
    /// `binding` is the name the clause binds the exception to: Python deletes it at the end of
    /// the clause, so a store under that name (a global in a module body, or a name declared
    /// `global` or `nonlocal`) hands nothing on.
    fn hands_on(&self, kind: &InstKind, carried: &FxHashSet<VarId>, binding: Option<&str>) -> bool {
        let given = |v: &VarId| carried.contains(v);
        match kind {
            InstKind::Call { args, kwargs, .. } => {
                !self.only_reads(kind)
                    && (args.iter().any(given) || kwargs.iter().any(|(_, v)| given(v)))
            }
            InstKind::MethodCall {
                recv, args, kwargs, ..
            } => {
                !self.formats(*recv)
                    && !given(recv)
                    && (args.iter().any(given) || kwargs.iter().any(|(_, v)| given(v)))
            }
            InstKind::AttrStore { value, .. }
            | InstKind::SubscriptStore { value, .. }
            | InstKind::YieldFrom { value, .. } => given(value),
            InstKind::StoreGlobal { name, value } | InstKind::StoreDeref { name, value } => {
                given(value) && Some(name.as_str()) != binding
            }
            InstKind::Yield { value, .. } => value.is_some_and(|v| given(&v)),
            _ => false,
        }
    }

    /// Whether the call `kind` only reads what it is given: a builtin of [`CARRIERS`] or
    /// [`TESTS`], or a comprehension (its function runs here and its result is a new value).
    fn only_reads(&self, kind: &InstKind) -> bool {
        kind.comprehension_operands().is_some()
            || self.is_external(kind, CARRIERS)
            || self.is_external(kind, TESTS)
    }

    fn is_external(&self, kind: &InstKind, symbols: &[&str]) -> bool {
        matches!(resolve_inst(self.tcx, self.types, kind),
            Callee::External(symbol) if symbols.contains(&symbol.as_str()))
    }

    /// Whether a method called on `recv` formats its arguments into a new string: `recv` is a
    /// string literal (`"{}: {}".format(name, exc)`, `", ".join(parts)`).
    fn formats(&self, recv: VarId) -> bool {
        matches!(
            self.shape.inst(self.shape.copy_root(recv)).map(|i| &i.kind),
            Some(InstKind::Const {
                literal: ConstLiteral::Str(_),
                ..
            })
        )
    }
}

/// A clause to report: the clause, the call in its `try` body running a call cycle, and the
/// calls from that call's callee down to a function on the cycle (none when the callee is on it,
/// or when its calls reach none).
struct Finding<'f, 'a> {
    clause: Clause<'f>,
    witness: Witness<'a>,
    chain: Option<Chain<'a>>,
}

fn report(
    cx: &CheckContext<'_>,
    unit: &ModuleUnit<'_>,
    f: &IrFunction,
    key: &FuncKey,
    finding: &Finding<'_, '_>,
    out: &mut Vec<Diagnostic>,
) {
    let Finding {
        clause,
        witness,
        chain,
    } = finding;
    let (handler, classes) = match clause.types {
        Some(types) => (format!("`except {}`", types.text), types.text.as_str()),
        None => ("the bare `except`".to_owned(), "bare"),
    };
    let own_cycle = cx
        .index
        .summary(key)
        .is_some_and(|s| s.call_cycle == Some(CallCycle::On));
    let nested_in_own = |callee: &FuncKey| {
        callee.module == key.module
            && (callee.qualname == key.qualname
                || callee
                    .qualname
                    .strip_prefix(key.qualname.as_str())
                    .is_some_and(|rest| rest.starts_with(".<locals>.")))
    };
    let function = key.qualname.as_str();
    let calls = chain.as_ref().map_or(&[][..], |c| c.calls.as_slice());
    let recursion = match chain {
        _ if own_cycle && nested_in_own(witness.callee) => {
            format!("the recursion of `{function}`")
        }
        _ if witness.cycle == CallCycle::On => {
            format!("the recursion of `{}`", witness.callee.qualname)
        }
        Some(chain) if !chain.calls.is_empty() => format!(
            "the recursion of `{}` below `{}`",
            chain.member.qualname, witness.callee.qualname
        ),
        // The cycle is reached through what iterating the callee's result runs.
        _ => format!("a recursion below `{}`", witness.callee.qualname),
    };
    let called = match witness.callee.qualname.rsplit('.').next() {
        Some("<genexpr>") => "a generator expression".to_owned(),
        Some("<lambda>") => "a lambda".to_owned(),
        Some(scope) if scope.starts_with('<') => "a comprehension".to_owned(),
        _ => format!("`{}`", witness.callee.qualname),
    };
    let related = cx.related_at(
        &unit.input.path,
        witness.site.span,
        format!("`{function}` runs {called} in the `try` body"),
    );
    let d = cx
        .emit(
        out,
        "EFF114",
        unit,
        header_span(f, clause),
        function,
        format!("{classes}->{}", witness.callee.qualname),
        format!(
            "{handler} takes the `RecursionError` {recursion} can raise, and no path through it raises, so `{function}` goes on with a value instead of the error"
        ),
        Some(
            "let `RecursionError` through (`except RecursionError: raise` before this clause), or catch only the errors the `try` body is expected to raise".to_owned(),
        ),
        &[],
    )
        .expect("`run` checked that EFF114 runs on the unit");
    d.related.push(related);
    for w in calls {
        let path = cx.index.file_of(&w.site.caller).unwrap_or(&unit.input.path);
        d.related.push(cx.related_at(
            path,
            w.site.span,
            format!("`{}` calls `{}`", w.site.caller.qualname, w.callee.qualname),
        ));
    }
}
