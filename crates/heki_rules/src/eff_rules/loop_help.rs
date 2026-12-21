//! Context-specific advice for `EFF102` and `EFF103` loop reports.

use heki_effect::{CallHop, PerItem};
use heki_ir::walk::{Answer, Budget, Def, FnShape, Visit, reach};
use heki_ir::{BlockId, ConstLiteral, InstKind, IrFunction, VarId};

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

/// Advice for an `EFF103` report: batch writes (`INSERT`/`UPDATE`/`DELETE`), hoist a query whose
/// arguments do not depend on the loop's item, or batch keyed reads.
pub(super) fn query_help(
    repeats: &Repeats<'_>,
    f: &IrFunction,
    shape: &FnShape<'_>,
    at: (BlockId, usize),
) -> String {
    if repeats.0.is_none() {
        if is_direct_write_statement(f, shape, at) {
            return "batch the writes into one `executemany` or bulk statement for the items \
                    instead of running one statement per iteration"
                .to_owned();
        }
        if call_args_loop_invariant(f, shape, at) {
            return "run the query once before the loop and reuse the result (its arguments do not \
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

/// Leading keywords of SQL data-modification statements.
const WRITE_KEYWORDS: &[&str] = &["INSERT", "UPDATE", "DELETE"];

/// Whether the call at `at` in `f` passes a SQL `INSERT`, `UPDATE`, or `DELETE` statement as its
/// first positional argument.
fn is_direct_write_statement(f: &IrFunction, shape: &FnShape<'_>, at: (BlockId, usize)) -> bool {
    call_operands(&f.block(at.0).insts[at.1].kind)
        .and_then(|ops| ops.args.first().copied())
        .and_then(|v| leading_sql_word(f, shape, v))
        .is_some_and(|w| WRITE_KEYWORDS.iter().any(|k| w.eq_ignore_ascii_case(k)))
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

/// Whether the call at `at` in `f` receives only values independent of the innermost enclosing
/// loop: none of its arguments or receiver depends on a loop-local definition, phi, or iterator.
fn call_args_loop_invariant(f: &IrFunction, shape: &FnShape<'_>, at: (BlockId, usize)) -> bool {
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
    let mut roots: Vec<VarId> = Vec::new();
    roots.extend(ops.head);
    roots.extend_from_slice(ops.args);
    roots.extend(ops.kwargs.iter().map(|(_, v)| *v));
    let budget = Budget::of_function("heki_rules::eff_rules::loop_help::invariant", f);
    let answer = reach(
        &budget,
        roots,
        |v, next| {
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
                    | InstKind::BuildString { parts: elems, .. } => next.extend_from_slice(elems),
                    _ => {}
                }
            }
        },
        |v| match shape.def(v) {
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
        },
    );
    matches!(answer, Answer::Known(None))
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
    cur.execute(a)
    cur.execute(b)
    if cond:
        col = "x"
    for x in xs:
        d = c
        cur.execute(f"SELECT {col}" + d, (x,))
"#,
        );
        let shape = FnShape::new(&f);
        let entry = BlockId(0);
        // Non-call instruction and outside-loop call both return false cleanly.
        assert!(!call_args_loop_invariant(&f, &shape, (entry, 0)));
        assert!(call_operands(&f.block(entry).insts[0].kind).is_none());
        let mut saw_whole = false;
        let mut saw_non_alpha = false;
        let mut saw_non_call_in_loop = false;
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
                        assert!(!call_args_loop_invariant(&f, &shape, (bb.id, idx)));
                    } else if !matches!(inst.kind, InstKind::Call { .. }) {
                        assert!(!call_args_loop_invariant(&f, &shape, (bb.id, idx)));
                        saw_non_call_in_loop = true;
                    }
                }
            }
        }
        assert!(saw_whole && saw_non_alpha && saw_non_call_in_loop);
    }
}
