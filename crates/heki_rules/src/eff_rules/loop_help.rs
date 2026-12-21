//! Context-specific advice for `EFF102` and `EFF103` loop reports.

use heki_effect::{CallHop, PerItem};
use heki_ir::walk::{Answer, Budget, Def, FnShape, Visit, reach};
use heki_ir::{BlockId, ConstLiteral, InstKind, IrFunction, VarId};
use rustc_hash::{FxHashMap, FxHashSet};

/// What repeats an effect `EFF102` / `EFF103` report: a data-sized loop around the call, or the
/// builtin calling the callee once per item (`sorted(xs, key=f)`).
pub(super) struct Repeats<'s>(pub(super) Option<&'s PerItem>);

impl Repeats<'_> {
    pub(super) fn every(&self) -> String {
        match self.0 {
            Some(p) => format!(
                "for every item `{}` calls it with",
                p.api.strip_prefix("builtins.").unwrap_or(&p.api)
            ),
            None => "on every loop iteration".to_owned(),
        }
    }

    /// What the help moves the work in front of.
    pub(super) fn ahead_of(&self) -> &'static str {
        match self.0 {
            Some(_) => "call",
            None => "loop",
        }
    }
}

/// Advice for an `EFF102` report, tailored to the library at the end of `chain`.
pub(super) fn client_help(repeats: &Repeats<'_>, chain: &[CallHop]) -> String {
    let target = chain.last().map_or("", |h| h.callee.as_str());
    if matches!(
        target,
        "urllib.request.urlopen" | "urllib.request.OpenerDirector.open"
    ) {
        return format!(
            "reuse one `http.client.HTTPSConnection` per host before the {}, or use the pooled \
             client of an HTTP library the project already depends on (`urllib` sends \
             `Connection: close` and opens a new connection per request even with one opener)",
            repeats.ahead_of()
        );
    }
    format!(
        "create one client or session before the {} and reuse it (a reused client keeps state \
         such as cookies from call to call)",
        repeats.ahead_of()
    )
}

/// Per-function shared budget and memo tables for `EFF103` query-help classification.
pub(super) struct QueryHelpState<'a> {
    f: &'a IrFunction,
    shape: &'a FnShape<'a>,
    budget: Budget,
    invariant: FxHashMap<(usize, VarId), bool>,
    mutated: FxHashMap<usize, FxHashSet<VarId>>,
}

impl<'a> QueryHelpState<'a> {
    pub(super) fn new(f: &'a IrFunction, shape: &'a FnShape<'a>) -> Self {
        Self {
            f,
            shape,
            budget: Budget::of_function("heki_rules::eff_rules::loop_help::invariant", f),
            invariant: FxHashMap::default(),
            mutated: FxHashMap::default(),
        }
    }

    /// Advice for an `EFF103` report: batch SQL writes (`INSERT`/`UPDATE`/`DELETE`), hoist a
    /// direct SQL `SELECT` whose arguments do not depend on or mutate in each iteration, or
    /// batch keyed reads.
    pub(super) fn query_help(
        &mut self,
        repeats: &Repeats<'_>,
        chain: &[CallHop],
        at: (BlockId, usize),
    ) -> String {
        if repeats.0.is_none() {
            let word = (chain.len() == 1 && is_sql_target(chain))
                .then(|| self.direct_sql_word(at))
                .flatten();
            if word.is_some_and(|w| WRITE_KEYWORDS.iter().any(|k| w.eq_ignore_ascii_case(k))) {
                return "batch the writes into one `executemany` or bulk statement for the items \
                        instead of running one statement per iteration"
                    .to_owned();
            }
            let hoistable =
                word.is_some_and(|w| w.eq_ignore_ascii_case("SELECT")) || chain.len() > 1;
            if hoistable && self.call_args_loop_invariant(at) {
                return "if this call is a read whose rows do not change between iterations, run \
                        the query once before the loop and reuse the result (its arguments do not \
                        depend on each iteration)"
                    .to_owned();
            }
        }
        format!(
            "before the {}, fetch only the keys it asks for, in batches below the driver's \
             bound-variable limit, and look the rows up in input order, keeping duplicates and \
             missing keys (never load the whole table for a few keys)",
            repeats.ahead_of()
        )
    }

    fn direct_sql_word(&self, at: (BlockId, usize)) -> Option<&'a str> {
        call_operands(&self.f.block(at.0).insts[at.1].kind)
            .and_then(|ops| ops.args.first().copied())
            .and_then(|v| leading_sql_word(self.f, self.shape, v))
    }

    fn mutated_in_loop(&mut self, lp: usize) -> &FxHashSet<VarId> {
        let f = self.f;
        let shape = self.shape;
        self.mutated.entry(lp).or_insert_with(|| {
            let mut objs = FxHashSet::default();
            for bb in &f.blocks {
                if !shape.in_loop(lp, bb.id) {
                    continue;
                }
                for inst in &bb.insts {
                    match &inst.kind {
                        InstKind::SubscriptStore { obj, .. }
                        | InstKind::AttrStore { obj, .. }
                        | InstKind::MethodCall { recv: obj, .. } => {
                            objs.insert(shape.copy_root(*obj));
                        }
                        _ => {}
                    }
                }
            }
            objs
        })
    }

    /// Whether the SQL call at `at` receives only values independent of and unmutated in the
    /// innermost enclosing loop.
    fn call_args_loop_invariant(&mut self, at: (BlockId, usize)) -> bool {
        let f = self.f;
        let shape = self.shape;
        let Some(lp) = f
            .loops
            .iter()
            .enumerate()
            .filter(|(i, _)| shape.in_loop(*i, at.0))
            .max_by_key(|(i, _)| {
                f.loops
                    .iter()
                    .enumerate()
                    .filter(|(j, _)| shape.in_loop(*j, f.loops[*i].header))
                    .count()
            })
            .map(|(i, _)| i)
        else {
            return false;
        };
        let Some(ops) = call_operands(&f.block(at.0).insts[at.1].kind) else {
            return false;
        };
        let mut arg_roots: Vec<VarId> = Vec::new();
        arg_roots.extend_from_slice(ops.args);
        arg_roots.extend(ops.kwargs.iter().map(|(_, v)| *v));
        let mutated = self.mutated_in_loop(lp).clone();
        // Check receiver/callee without `mutated` so the executor call itself does not count as a
        // mutation of its receiver.
        if let Some(head) = ops.head
            && !self.value_loop_invariant(lp, head, None)
        {
            return false;
        }
        arg_roots
            .into_iter()
            .all(|v| self.value_loop_invariant(lp, v, Some(&mutated)))
    }

    fn value_loop_invariant(
        &mut self,
        lp: usize,
        root: VarId,
        mutated: Option<&FxHashSet<VarId>>,
    ) -> bool {
        let key = (lp, self.shape.copy_root(root));
        if mutated.is_some()
            && let Some(&cached) = self.invariant.get(&key)
        {
            return cached;
        }
        let f = self.f;
        let shape = self.shape;
        let memo = &self.invariant;
        let answer = reach(
            &self.budget,
            [root],
            |v, next| {
                if mutated.is_some() && memo.contains_key(&(lp, shape.copy_root(v))) {
                    return;
                }
                if let Def::Inst(bb, idx) = shape.def(v)
                    && shape.in_loop(lp, bb)
                {
                    match &f.block(bb).insts[idx as usize].kind {
                        InstKind::Copy { src, .. } | InstKind::Format { value: src, .. } => {
                            next.push(*src);
                        }
                        InstKind::BinOp { lhs, rhs, .. } => {
                            next.push(*lhs);
                            next.push(*rhs);
                        }
                        InstKind::AllocBuiltin { elems, .. }
                        | InstKind::BuildString { parts: elems, .. } => {
                            next.extend_from_slice(elems);
                        }
                        _ => {}
                    }
                }
            },
            |v| {
                let canonical = shape.copy_root(v);
                if mutated.is_some_and(|m| m.contains(&canonical)) {
                    return Visit::Stop(());
                }
                if mutated.is_some()
                    && let Some(&cached) = memo.get(&(lp, canonical))
                {
                    return if cached {
                        Visit::Expand
                    } else {
                        Visit::Stop(())
                    };
                }
                match shape.def(v) {
                    Def::None | Def::Param => Visit::Expand,
                    Def::Phi(bb, _) if shape.in_loop(lp, bb) => Visit::Stop(()),
                    Def::Phi(..) => Visit::Expand,
                    Def::Inst(bb, idx) if shape.in_loop(lp, bb) => {
                        match &f.block(bb).insts[idx as usize].kind {
                            InstKind::Const { .. }
                            | InstKind::LoadGlobal { .. }
                            | InstKind::LoadName { .. }
                            | InstKind::Copy { .. }
                            | InstKind::Format { .. }
                            | InstKind::BinOp { .. }
                            | InstKind::AllocBuiltin { .. }
                            | InstKind::BuildString { .. } => Visit::Expand,
                            _ => Visit::Stop(()),
                        }
                    }
                    Def::Inst(..) => Visit::Expand,
                }
            },
        );
        let ok = matches!(answer, Answer::Known(None));
        if mutated.is_some() {
            self.invariant.insert(key, ok);
        }
        ok
    }
}

/// DB-API and SQLAlchemy methods whose first positional argument is a SQL statement.
const SQL_EXECUTORS: &[&str] = &["execute", "executemany", "executescript", "exec_driver_sql"];

/// Leading keywords of SQL data-modification statements.
const WRITE_KEYWORDS: &[&str] = &["INSERT", "UPDATE", "DELETE"];

fn is_sql_target(chain: &[CallHop]) -> bool {
    chain.last().is_some_and(|h| {
        let method = h.callee.rsplit('.').next().unwrap_or(&h.callee);
        SQL_EXECUTORS.contains(&method)
            && !h.callee.starts_with("redis.")
            && !h.callee.starts_with("postgrest.")
    })
}

struct CallOperands<'a> {
    head: Option<VarId>,
    args: &'a [VarId],
    kwargs: &'a [(Option<String>, VarId)],
}

/// Callee/receiver, positional arguments, and keyword arguments of a call instruction.
fn call_operands(kind: &InstKind) -> Option<CallOperands<'_>> {
    match kind {
        InstKind::Call {
            callee_var,
            args,
            kwargs,
            ..
        } => Some(CallOperands {
            head: *callee_var,
            args,
            kwargs,
        }),
        InstKind::MethodCall {
            recv, args, kwargs, ..
        } => Some(CallOperands {
            head: Some(*recv),
            args,
            kwargs,
        }),
        _ => None,
    }
}

/// The first ASCII word of the string literal or head expression defining `v`, when the code
/// fixes its start (`"INSERT INTO ..."`, `f"DELETE FROM {table}"`, `"UPDATE " + t`, `... % x`).
fn leading_sql_word<'a>(f: &'a IrFunction, shape: &'a FnShape<'a>, v: VarId) -> Option<&'a str> {
    let root = shape.copy_root(v);
    let (text, whole) = match shape.inst(root).map(|i| &i.kind) {
        Some(InstKind::Const {
            literal: ConstLiteral::Str(s),
            ..
        }) => (s.as_str(), true),
        _ => (f.str_head(root)?, false),
    };
    let trimmed = text.trim_start();
    match trimmed.find(|c: char| !c.is_ascii_alphabetic()) {
        Some(end) if end > 0 => Some(&trimmed[..end]),
        None if whole && !trimmed.is_empty() => Some(trimmed),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use heki_ast::parse_module;
    use heki_env::{PythonVersion, RuntimeProfile};
    use heki_ir::build_module_ir;
    use heki_semantic::analyze_module;

    fn lower_single(src: &str) -> IrFunction {
        let parsed = parse_module(src).unwrap();
        let profile = RuntimeProfile::from(PythonVersion::PY315);
        let semantic = analyze_module(&parsed, src, profile);
        build_module_ir(&parsed, src, &semantic, profile)
            .functions
            .into_iter()
            .find(|f| f.qualname == "f")
            .unwrap()
    }

    #[test]
    fn leading_word_and_invariance_edge_cases() {
        let f = lower_single(
            r#"
def f(cur, col, xs, cond):
    a = "INSERT"
    b = "123"
    c = col
    params = [0]
    cur.execute(a)
    cur.execute(b)
    if cond:
        col = "x"
    for x in xs:
        d = c
        v = make_val(x)
        params[0] = x
        cur.execute("SELECT 1", c)
        cur.execute("SELECT 1", (d, c))
        cur.execute("SELECT 1", v)
        cur.execute("SELECT 1", (v, c))
        cur.execute(f"SELECT {col}" + d, params)
        cur.execute("SELECT 1", params)
        make_cur(x).execute("SELECT 1")
"#,
        );
        let shape = FnShape::new(&f);
        let mut state = QueryHelpState::new(&f, &shape);
        let entry = BlockId(0);
        assert!(!state.call_args_loop_invariant((entry, 0)));
        assert!(call_operands(&f.block(entry).insts[0].kind).is_none());
        let mut saw_whole = false;
        let mut saw_non_alpha = false;
        let mut saw_non_call_in_loop = false;
        let mut saw_invariant = 0;
        let mut saw_variant = 0;
        for bb in &f.blocks {
            for (idx, inst) in bb.insts.iter().enumerate() {
                if let InstKind::Const {
                    dst,
                    literal: ConstLiteral::Str(s),
                } = &inst.kind
                {
                    if s == "INSERT" {
                        assert_eq!(leading_sql_word(&f, &shape, *dst), Some("INSERT"));
                        saw_whole = true;
                    } else if s == "123" {
                        assert_eq!(leading_sql_word(&f, &shape, *dst), None);
                        saw_non_alpha = true;
                    }
                }
                if shape.in_loop(0, bb.id) {
                    if matches!(inst.kind, InstKind::MethodCall { .. }) {
                        if state.call_args_loop_invariant((bb.id, idx)) {
                            saw_invariant += 1;
                        } else {
                            saw_variant += 1;
                        }
                    } else if !matches!(inst.kind, InstKind::Call { .. }) {
                        assert!(!state.call_args_loop_invariant((bb.id, idx)));
                        saw_non_call_in_loop = true;
                    }
                }
            }
        }
        assert!(
            saw_whole
                && saw_non_alpha
                && saw_non_call_in_loop
                && saw_invariant >= 2
                && saw_variant >= 3
        );
    }
}
