//! Second attempts of one call over the same input, for `EFF124`: a call that runs again after
//! a first call of the same function raised and a clause took the exception, or after the first
//! call's result was replaced without being used.
//!
//! - **Handler retry** ([`AttemptKind::Handler`]): the first call in a `try` body (inside `with`
//!   statements there too, whose managers are taken to let the exception through), the second
//!   in the body of an `except` clause of that `try`.
//! - **Retry loop** ([`AttemptKind::Loop`]): a call in the `try` body of a loop the builder
//!   recognizes as a retry loop (`LoopBound::RetryPattern`), with a clause of the `try` inside
//!   the loop: the next iteration runs the call again.
//! - **Redo** ([`AttemptKind::Redo`]): `r = f(x)`, then `r = f(x2)` on a way from a test of the
//!   first result, which nothing else reads: every use of it ends in a test or in the join with
//!   the second result.
//! - **Same callee**: the caller says which calls run the same functions (`callee`).
//! - **Same input** ([`Input`]): every argument of the first call that is no constant is passed
//!   at the same position or keyword of the second, as the same value or as a value built from
//!   it in the function (`[n.replace(".", "_") for n in names]` from `names`). The receiver of a
//!   method call is no input. A call unpacking arguments (`*xs`, `**kw`) is left out.
//!
//! Which classes a clause takes, and whether the effects of the attempts reach one target, are
//! the rule's questions. Every walk spends the function's budget, and past it the answer is
//! open.

use crate::handlers::{Clause, clause_chain, dispatch_blocks};
use heki_ast::Span;
use heki_ir::walk::{Answer, Budget, FnShape, Visit, reach};
use heki_ir::{BlockId, InstKind, IrFunction, LoopBound, Terminator, VarId};
use rustc_hash::FxHashMap;

/// The most first calls a second call is tried against: past them a second call over the same
/// input as a later one is not found.
pub const MAX_TRIED: usize = 8;

/// How the second call comes to run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttemptKind {
    Handler,
    Loop,
    Redo,
}

/// How the second call's input relates to the first call's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Input {
    /// Every input of the first call is passed again as itself.
    Same,
    /// One is passed as a value built from it.
    Built,
}

/// A call instruction: its block, its place in the block, its span, and its operands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CallAt<'f> {
    pub block: BlockId,
    pub at: usize,
    pub span: Span,
    /// The receiver of a method call, `None` for a call of a function.
    pub recv: Option<VarId>,
    /// The positional arguments.
    pub args: &'f [VarId],
}

/// A second attempt of a call.
#[derive(Debug, Clone)]
pub struct Attempt<'f> {
    pub kind: AttemptKind,
    pub first: CallAt<'f>,
    /// The first call again for a retry loop.
    pub second: CallAt<'f>,
    /// For a handler retry or a retry loop: the clauses of the `try` in the order Python tests
    /// them, up to the one whose body runs the second call or goes round the loop.
    pub clauses: Vec<Clause<'f>>,
    pub input: Input,
}

/// The receiver, positional and keyword arguments of a call instruction a source call writes,
/// and its result.
struct CallArgs<'f> {
    recv: Option<VarId>,
    args: &'f [VarId],
    kwargs: &'f [(Option<String>, VarId)],
    unpacks: bool,
    dst: VarId,
}

fn call_args(kind: &InstKind) -> Option<CallArgs<'_>> {
    let (recv, args, kwargs, star_from, dst) = match kind {
        InstKind::Call {
            dst,
            args,
            kwargs,
            star_from,
            ..
        } => (None, args, kwargs, star_from, dst),
        InstKind::MethodCall {
            dst,
            recv,
            args,
            kwargs,
            star_from,
            synthesized: false,
            ..
        } => (Some(*recv), args, kwargs, star_from, dst),
        _ => return None,
    };
    Some(CallArgs {
        recv,
        args,
        kwargs,
        unpacks: star_from.is_some() || kwargs.iter().any(|(k, _)| k.is_none()),
        dst: *dst,
    })
}

/// How a value is used.
#[derive(Debug, Clone, Copy)]
enum Use {
    /// In computing this value.
    Value(VarId),
    /// As the condition of the branch ending this block.
    Test(BlockId),
    /// Joined at a phi.
    Join,
    /// As the accumulator a comprehension fills.
    Fill,
    /// Any other way: stored, returned, raised, or read by an instruction with no result.
    Other,
}

/// The values of one function: what defines each, what each is used by.
pub struct Values<'f> {
    f: &'f IrFunction,
    defs: FxHashMap<VarId, &'f InstKind>,
    /// The block defining each value (parameters aside).
    blocks: FxHashMap<VarId, BlockId>,
    joins: FxHashMap<VarId, Vec<VarId>>,
    uses: FxHashMap<VarId, Vec<Use>>,
    /// The elements a comprehension appends to the accumulator it builds.
    filled: FxHashMap<VarId, Vec<VarId>>,
}

impl<'f> Values<'f> {
    pub fn of(f: &'f IrFunction) -> Self {
        let mut flow = Self {
            f,
            defs: FxHashMap::default(),
            blocks: FxHashMap::default(),
            joins: FxHashMap::default(),
            uses: FxHashMap::default(),
            filled: FxHashMap::default(),
        };
        for b in &f.blocks {
            for phi in &b.phis {
                for &(_, v) in &phi.incoming {
                    flow.uses.entry(v).or_default().push(Use::Join);
                }
                (flow.joins.entry(phi.dst).or_default()).extend(phi.incoming.iter().map(|i| i.1));
                flow.blocks.insert(phi.dst, b.id);
            }
            for inst in &b.insts {
                let dst = inst.kind.dst();
                if let Some(d) = dst {
                    flow.defs.insert(d, &inst.kind);
                    flow.blocks.insert(d, b.id);
                }
                let fills = match &inst.kind {
                    InstKind::MethodCall {
                        recv,
                        synthesized: true,
                        ..
                    } => Some(*recv),
                    _ => None,
                };
                for v in f.reads(&inst.kind) {
                    let used = match (fills, dst) {
                        (Some(acc), _) if acc == v => Use::Fill,
                        (Some(acc), _) => {
                            flow.filled.entry(acc).or_default().push(v);
                            Use::Value(acc)
                        }
                        (None, Some(d)) => Use::Value(d),
                        (None, None) => Use::Other,
                    };
                    flow.uses.entry(v).or_default().push(used);
                }
            }
            let read = match b.terminator {
                Terminator::Branch { cond, .. } => Some((cond, Use::Test(b.id))),
                Terminator::Return(Some(v)) | Terminator::Raise(Some(v)) => Some((v, Use::Other)),
                _ => None,
            };
            if let Some((v, used)) = read {
                flow.uses.entry(v).or_default().push(used);
            }
        }
        flow
    }

    /// The value `v` is a copy of.
    fn root(&self, mut v: VarId) -> VarId {
        // Each copy is defined before the value it copies to, so the chain is shorter than the
        // function's values.
        for _ in 0..self.defs.len() {
            match self.defs.get(&v) {
                Some(InstKind::Copy { src, .. }) => v = *src,
                _ => break,
            }
        }
        v
    }

    /// Whether `a` and `b` hold the same object: one value, or reads of one name, or of one
    /// attribute of objects that are the same this way.
    fn same(&self, budget: &Budget, a: VarId, b: VarId) -> Answer<bool> {
        let loads =
            |a: VarId, b: VarId| (self.defs.get(&self.root(a)), self.defs.get(&self.root(b)));
        let found = reach(
            budget,
            [(a, b)],
            |(a, b), next| {
                if let (
                    Some(InstKind::AttrLoad { obj: o1, .. }),
                    Some(InstKind::AttrLoad { obj: o2, .. }),
                ) = loads(a, b)
                {
                    next.push((*o1, *o2));
                }
            },
            |(a, b)| {
                if self.root(a) == self.root(b) {
                    return Visit::Stop(true);
                }
                match loads(a, b) {
                    (
                        Some(
                            InstKind::LoadGlobal { name: x, .. }
                            | InstKind::LoadName { name: x, .. },
                        ),
                        Some(
                            InstKind::LoadGlobal { name: y, .. }
                            | InstKind::LoadName { name: y, .. },
                        ),
                    ) => Visit::Stop(x == y),
                    (
                        Some(InstKind::AttrLoad { attr: x, .. }),
                        Some(InstKind::AttrLoad { attr: y, .. }),
                    ) if x == y => Visit::Expand,
                    _ => Visit::Stop(false),
                }
            },
        );
        found.map(|same| same == Some(true))
    }

    /// Whether `b` is built from `a` in the function: `a` is among the values its computation
    /// reads, through phis and the elements a comprehension appends.
    fn built_from(&self, budget: &Budget, a: VarId, b: VarId) -> Answer<bool> {
        let found = reach(
            budget,
            [b],
            |v, next| {
                if let Some(kind) = self.defs.get(&v) {
                    next.extend(self.f.reads(kind));
                }
                next.extend(self.joins.get(&v).into_iter().flatten());
                next.extend(self.filled.get(&v).into_iter().flatten());
            },
            |v| {
                // Past the budget the walk around this one answers open.
                if self.same(budget, v, a).open_means(false) {
                    Visit::Stop(())
                } else {
                    Visit::Expand
                }
            },
        );
        found.map(|f| f.is_some())
    }

    /// How the second call's input relates to the first's ([`Input`]), or `None` when one of
    /// the first call's inputs is not passed again as itself or built from it.
    fn input(
        &self,
        budget: &Budget,
        first: &CallArgs<'_>,
        second: &CallArgs<'_>,
    ) -> Answer<Option<Input>> {
        if first.unpacks || second.unpacks {
            return Answer::Known(None);
        }
        let positional = first
            .args
            .iter()
            .enumerate()
            .map(|(i, a)| (*a, second.args.get(i).copied()));
        let keywords = first.kwargs.iter().map(|(k, a)| {
            let again = second
                .kwargs
                .iter()
                .find(|(k2, _)| k2 == k)
                .map(|(_, v)| *v);
            (*a, again)
        });
        let mut input = Input::Same;
        for (a, again) in positional.chain(keywords) {
            if matches!(self.defs.get(&self.root(a)), Some(InstKind::Const { .. })) {
                continue;
            }
            let Some(b) = again else {
                return Answer::Known(None);
            };
            let relation = self.same(budget, a, b).and_then(|same| match same {
                true => Answer::Known(Some(Input::Same)),
                false => (self.built_from(budget, a, b)).map(|built| built.then_some(Input::Built)),
            });
            match relation {
                Answer::Known(Some(relation)) => input = input.max(relation),
                other => return other.map(|_| None),
            }
        }
        Answer::Known(Some(input))
    }

    /// The name the source binds the call result `v` to: its own, or that of the one copy of it.
    fn bound_name(&self, v: VarId) -> Option<&'f str> {
        (self.f.source_var_name(v)).or_else(|| match self.uses.get(&v).map(Vec::as_slice) {
            Some([Use::Value(d)]) if matches!(self.defs.get(d), Some(InstKind::Copy { .. })) => {
                self.f.source_var_name(*d)
            }
            _ => None,
        })
    }

    /// The blocks whose branch tests the value `v`, when every use of it, and of the values
    /// computed from it, ends in such a test or in a phi: `None` when one is used another way
    /// or computes a value nothing uses.
    fn only_tested(&self, budget: &Budget, v: VarId) -> Answer<Option<Vec<BlockId>>> {
        let mut tests = Vec::new();
        let other = reach(
            budget,
            [v],
            |w, next| {
                for u in self.uses.get(&w).into_iter().flatten() {
                    if let Use::Value(d) = u {
                        next.push(*d);
                    }
                }
            },
            |w| {
                let uses = self.uses.get(&w).map_or(&[][..], Vec::as_slice);
                if uses.is_empty() || uses.iter().any(|u| matches!(u, Use::Other)) {
                    return Visit::Stop(());
                }
                tests.extend(uses.iter().filter_map(|u| match u {
                    Use::Test(b) => Some(*b),
                    _ => None,
                }));
                Visit::Expand
            },
        );
        other.map(|o| (o.is_none() && !tests.is_empty()).then_some(tests))
    }
}

/// The dispatch block an exception of an instruction of block `b` goes to, past the exits of
/// the `with` statements around it, when it is a dispatch with clauses.
fn dispatch_of(
    shape: &FnShape<'_>,
    budget: &Budget,
    chains: &FxHashMap<BlockId, Vec<Clause<'_>>>,
    b: BlockId,
) -> Answer<Option<BlockId>> {
    let f = shape.f;
    let out = |at: BlockId| f.block(at).exc_target.map(|t| shape.raised_into(t));
    let found = reach(
        budget,
        out(b),
        |at, next| next.extend(out(at)),
        |at| {
            let exits_with = matches!(
                f.block(at).insts.first().map(|i| &i.kind),
                Some(InstKind::ExitWith { .. })
            );
            match (chains.contains_key(&at), exits_with) {
                (true, _) => Visit::Stop(Some(at)),
                (false, true) => Visit::Expand,
                (false, false) => Visit::Stop(None),
            }
        },
    );
    found.map(Option::flatten)
}

fn within(inner: Span, outer: Span) -> bool {
    outer.start <= inner.start && inner.end <= outer.end
}

/// Whether block `to` is reached from block `from` by normal edges.
fn reaches(budget: &Budget, f: &IrFunction, from: BlockId, to: BlockId) -> Answer<bool> {
    let found = reach(
        budget,
        [from],
        |b, next| next.extend(f.block(b).terminator.successors()),
        |b| {
            if b == to {
                Visit::Stop(())
            } else {
                Visit::Expand
            }
        },
    );
    found.map(|f| f.is_some())
}

/// The second attempts in the function of `shape`. `callee` gives what a call at a span runs,
/// `None` for a call the rule does not follow. Two calls run the same functions when it gives
/// equal answers.
pub fn attempts<'f, K: Eq + std::hash::Hash>(
    shape: &FnShape<'f>,
    budget: &Budget,
    callee: impl Fn(Span) -> Option<K>,
) -> Answer<Vec<Attempt<'f>>> {
    find(shape, budget, callee).map_or(Answer::Open, Answer::Known)
}

/// The value of a known answer, `None` past the budget.
fn known<T>(answer: Answer<T>) -> Option<T> {
    answer.map(Some).open_means(None)
}

/// [`attempts`], `None` past the budget.
fn find<'f, K: Eq + std::hash::Hash>(
    shape: &FnShape<'f>,
    budget: &Budget,
    callee: impl Fn(Span) -> Option<K>,
) -> Option<Vec<Attempt<'f>>> {
    let f = shape.f;
    let mut calls = Vec::new();
    for b in &f.blocks {
        for (at, inst) in b.insts.iter().enumerate() {
            if let (Some(args), Some(key)) = (call_args(&inst.kind), callee(inst.span)) {
                let place = CallAt {
                    block: b.id,
                    at,
                    span: inst.span,
                    recv: args.recv,
                    args: args.args,
                };
                calls.push((place, args, key));
            }
        }
    }
    let mut out = Vec::new();
    if calls.len() < 2
        && f.loops
            .iter()
            .all(|l| !matches!(l.bound, LoopBound::RetryPattern))
    {
        return Some(out);
    }
    let flow = Values::of(f);
    let mut dispatches: Vec<BlockId> = dispatch_blocks(shape).into_iter().collect();
    dispatches.sort_unstable();
    let chains: FxHashMap<BlockId, Vec<Clause<'f>>> = (dispatches.iter())
        .map(|&d| (d, clause_chain(shape, d).0))
        .filter(|(_, chain)| !chain.is_empty())
        .collect();
    // The calls of each `try` body by what they run, in order.
    let mut firsts: FxHashMap<BlockId, FxHashMap<&K, Vec<usize>>> = FxHashMap::default();
    for (i, (first, _, key)) in calls.iter().enumerate() {
        if let Some(d) = known(dispatch_of(shape, budget, &chains, first.block))? {
            (firsts.entry(d).or_default().entry(key).or_default()).push(i);
        }
    }
    for d in &dispatches {
        let (Some(chain), Some(firsts)) = (chains.get(d), firsts.get(d)) else {
            continue;
        };
        for (k, clause) in chain.iter().enumerate() {
            for (second, again, key) in calls.iter().filter(|c| within(c.0.span, clause.span)) {
                for &i in firsts.get(key).into_iter().flatten().take(MAX_TRIED) {
                    budget.take(1).then_some(())?;
                    let (first, args, _) = &calls[i];
                    if let Some(input) = known(flow.input(budget, args, again))? {
                        out.push(Attempt {
                            kind: AttemptKind::Handler,
                            first: *first,
                            second: *second,
                            clauses: chain[..=k].to_vec(),
                            input,
                        });
                        break;
                    }
                }
            }
            for &i in firsts.values().flatten() {
                let (first, args, _) = &calls[i];
                let outside = |&li: &usize| {
                    let mut inputs = args.args.iter().chain(args.kwargs.iter().map(|(_, v)| v));
                    shape.in_loop(li, clause.body)
                        && inputs.all(|&v| {
                            matches!(flow.defs.get(&flow.root(v)), Some(InstKind::Const { .. }))
                                || !flow.defined_in(shape, v, li)
                        })
                };
                let retry_loop = (shape.innermost_index(first.block))
                    .filter(|&li| matches!(f.loops[li].bound, LoopBound::RetryPattern));
                if retry_loop.filter(outside).is_some() {
                    out.push(Attempt {
                        kind: AttemptKind::Loop,
                        first: *first,
                        second: *first,
                        clauses: chain[..=k].to_vec(),
                        input: Input::Same,
                    });
                }
            }
        }
    }
    // The calls binding their result to each name, by what they run, in order.
    let mut bound: FxHashMap<(&str, &K), Vec<usize>> = FxHashMap::default();
    for (i, (_, args, key)) in calls.iter().enumerate() {
        if let Some(name) = flow.bound_name(args.dst) {
            bound.entry((name, key)).or_default().push(i);
        }
    }
    let mut groups: Vec<&Vec<usize>> = bound.values().filter(|g| g.len() > 1).collect();
    groups.sort_unstable();
    for group in groups {
        for (n, &i) in group.iter().enumerate() {
            let (first, args, _) = &calls[i];
            let mut tests = None;
            for &j in group[n + 1..].iter().take(MAX_TRIED) {
                let (second, again, _) = &calls[j];
                budget.take(1).then_some(())?;
                let tests = match &tests {
                    Some(t) => t,
                    None => tests.insert(known(flow.only_tested(budget, args.dst))?),
                };
                let Some(tests) = tests else {
                    break;
                };
                let mut decided = false;
                for &t in tests {
                    if known(reaches(budget, f, t, second.block))? {
                        decided = true;
                        break;
                    }
                }
                if !decided {
                    continue;
                }
                if let Some(input) = known(flow.input(budget, args, again))? {
                    out.push(Attempt {
                        kind: AttemptKind::Redo,
                        first: *first,
                        second: *second,
                        clauses: Vec::new(),
                        input,
                    });
                    break;
                }
            }
        }
    }
    out.sort_by_key(|a| (a.second.span.start, a.first.span.start));
    Some(out)
}

impl<'f> Values<'f> {
    /// Whether the values `a` and `b` hold the same object ([`Self::same`]), and for a call run
    /// again by the loop `inside` (an index into the loops of the function of `shape`), `a` is
    /// defined outside it (one iteration's object is not the next's).
    pub fn same_object(
        &self,
        shape: &FnShape<'_>,
        budget: &Budget,
        a: VarId,
        b: VarId,
        inside: Option<usize>,
    ) -> bool {
        // Past the budget they count as different objects: no target is shared.
        (self.same(budget, a, b)).open_means(false)
            && !inside.is_some_and(|li| self.defined_in(shape, a, li))
    }

    /// The instruction defining the value `v` (none for a parameter or a phi).
    pub fn def(&self, v: VarId) -> Option<&'f InstKind> {
        self.defs.get(&v).copied()
    }

    /// Whether the value `v` is a copy of one defined in the body of loop `li` (an index into
    /// the loops of the function of `shape`).
    fn defined_in(&self, shape: &FnShape<'_>, v: VarId, li: usize) -> bool {
        (self.blocks.get(&self.root(v))).is_some_and(|&b| shape.in_loop(li, b))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use heki_ast::parse_module;
    use heki_env::{PythonVersion, RuntimeProfile};
    use heki_ir::build_module_ir;
    use heki_semantic::analyze_module;

    /// The attempts in function `name` of `src`, two calls being the same when they call the
    /// same name: `(kind, first line, second line, input, clauses)`.
    fn found(src: &str, name: &str) -> Vec<(AttemptKind, usize, usize, Input, usize)> {
        let parsed = parse_module(src).expect("valid python");
        let profile = RuntimeProfile::from(PythonVersion::PY315);
        let semantic = analyze_module(&parsed, src, profile);
        let ir = build_module_ir(&parsed, src, &semantic, profile);
        let f = ir.functions.iter().find(|f| f.name == name).unwrap();
        let shape = FnShape::new(f);
        let names: FxHashMap<Span, String> = (f.blocks.iter().flat_map(|b| &b.insts))
            .filter_map(|i| match &i.kind {
                InstKind::Call { callee, .. } => Some((i.span, callee.clone())),
                InstKind::MethodCall { method, .. } => Some((i.span, method.clone())),
                _ => None,
            })
            .filter(|(_, n)| n.contains("parse"))
            .collect();
        let line = |s: Span| src[..s.start as usize].matches('\n').count() + 1;
        let budget = Budget::of_function("attempts", f);
        let found = attempts(&shape, &budget, |s| names.get(&s).cloned());
        assert!(!found.is_open(), "open");
        (found.open_means(Vec::new()).iter())
            .map(|a| {
                (
                    a.kind,
                    line(a.first.span),
                    line(a.second.span),
                    a.input,
                    a.clauses.len(),
                )
            })
            .collect()
    }

    const PARSE: &str = "class Refused(Exception):\n    pass\n\n\ndef parse(names, strict=True):\n    return names\n\n\n";

    #[test]
    fn a_handler_retry_of_the_same_input_is_an_attempt() {
        let src = format!(
            "{PARSE}def load(names, other):
    try:
        return parse(names)
    except ValueError:
        return parse(other)
    except Refused:
        return parse(names, strict=False)
"
        );
        assert_eq!(
            found(&src, "load"),
            [(AttemptKind::Handler, 11, 15, Input::Same, 2)]
        );
    }

    #[test]
    fn a_first_call_inside_a_with_in_the_try_body_is_an_attempt() {
        let src = format!(
            "{PARSE}def load(names, lock):
    try:
        with lock:
            return parse(names)
    except Refused:
        return parse(names, strict=False)
"
        );
        assert_eq!(
            found(&src, "load"),
            [(AttemptKind::Handler, 12, 14, Input::Same, 1)]
        );
    }

    #[test]
    fn calls_of_other_inputs_or_unpacking_are_no_attempts() {
        let src = format!(
            "{PARSE}def fallback(primary, secondary):
    try:
        return parse(primary)
    except Refused:
        return parse(secondary)


def dropped(names, strict):
    try:
        return parse(names, strict)
    except Refused:
        return parse(names)


def unpacked(names, kw):
    try:
        return parse(names, **kw)
    except Refused:
        return parse(names)


def nested(names):
    try:
        try:
            return parse(names)
        except KeyError:
            pass
    except Refused:
        return parse(names)
"
        );
        for name in ["fallback", "dropped", "unpacked", "nested"] {
            assert_eq!(found(&src, name), [], "{name}");
        }
    }

    #[test]
    fn a_global_or_an_attribute_read_twice_is_the_same_input() {
        let src = format!(
            "{PARSE}NAMES = []


def of_global():
    try:
        return parse(NAMES)
    except Refused:
        return parse(NAMES, strict=False)


class Loader:
    def of_attribute(self):
        try:
            return parse(self.names)
        except Refused:
            return parse(self.names, strict=False)


def in_with(names, lock):
    with lock:
        parse(names)
    try:
        parse(names)
    finally:
        parse(names)
"
        );
        assert_eq!(
            found(&src, "of_global"),
            [(AttemptKind::Handler, 14, 16, Input::Same, 1)]
        );
        assert_eq!(
            found(&src, "of_attribute"),
            [(AttemptKind::Handler, 22, 24, Input::Same, 1)]
        );
        assert_eq!(found(&src, "in_with"), []);
    }

    #[test]
    fn a_retry_loop_runs_its_call_again() {
        let src = format!(
            "{PARSE}def retried(names):
    for attempt in range(3):
        try:
            return parse(names)
        except Refused:
            continue
    return []


def flagged(names):
    for strict in (True, False):
        try:
            return parse(names, strict=strict)
        except Refused:
            continue


def once(names):
    for name in names:
        try:
            parse(name)
        except Refused:
            continue
"
        );
        assert_eq!(
            found(&src, "retried"),
            [(AttemptKind::Loop, 12, 12, Input::Same, 1)]
        );
        assert_eq!(found(&src, "once"), []);
        assert_eq!(found(&src, "flagged"), []);
    }

    #[test]
    fn a_redo_replaces_a_result_only_tested() {
        let src = format!(
            "{PARSE}def redo(names):
    models = parse(names, strict=False)
    if any('.' in model for model in models):
        models = parse([name.replace('.', '_') for name in names], strict=False)
    return models


def len_tested(names):
    models = parse(names)
    if not models:
        models = parse(names)
    return models


def used(names):
    models = parse(names)
    print(models)
    if not models:
        models = parse(names)
    return models


def unconditional(names):
    models = parse(names)
    models = parse(names)
    return models


def tested_elsewhere(names, strict):
    models = parse(names)
    if strict:
        if not models:
            raise ValueError('nothing parsed')
    else:
        models = parse(names)
    return models
"
        );
        assert_eq!(
            found(&src, "redo"),
            [(AttemptKind::Redo, 10, 12, Input::Built, 0)]
        );
        assert_eq!(
            found(&src, "len_tested"),
            [(AttemptKind::Redo, 17, 19, Input::Same, 0)]
        );
        assert_eq!(found(&src, "used"), []);
        assert_eq!(found(&src, "unconditional"), []);
        // The second call runs on the branch that skips the test of the first result.
        assert_eq!(found(&src, "tested_elsewhere"), []);
    }
}
