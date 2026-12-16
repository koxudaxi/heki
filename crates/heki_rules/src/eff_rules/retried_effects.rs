//! `EFF124` (`retry-repeats-effects`, opt-in, heuristic): a second attempt of a call
//! over the same input repeats what the first attempt did to state that outlives both.
//!
//! - **Attempts** ([`heki_effect::attempts`]): a call in an `except` clause of the `try` whose
//!   body holds a call of the same project functions, a call in the `try` body of a retry loop,
//!   and a redo replacing a first result that only a test reads, over the same input or one
//!   built from it.
//! - **Classes**: for a handler retry or a retry loop, the classes the callee may raise
//!   (`MayRaise::classes`) that the clause takes and every clause before it is known not to
//!   take: a clause whose classes heki cannot tell may take it first. The checks of the
//!   exception the clause binds must let the class on to the second call or round the loop
//!   (`Attempt::runs_again_as`): `if not isinstance(error, C): raise` lets only `C` on.
//! - **Repeat**: an effect of the callee that may run before a raise of such a class
//!   (`MayRaise::around`, `before`), or for a redo any effect of it (the first call completed),
//!   on a target both attempts share: the output, module globals, the receiver when both calls
//!   are on one object, an argument both calls pass as one object. An attribute of the receiver,
//!   or an argument read from `self`, that a store of the attribute may replace between the two
//!   calls is not shared.
//! - **Silencing**: a manager silences one channel of the output (`redirect_stdout` the
//!   standard output, `redirect_stderr` the standard error, `warnings.catch_warnings` with an
//!   `ignore` filter the warnings), and the effects of a callee do not say which channel its
//!   output goes to (a warning, a log record, a print). So no silencer proves that the output
//!   of an attempt is hidden: a repeat of the output is reported inside one too, and no loss of
//!   the output past a raise is claimed.
//!
//! Whether the first attempt raised past its effects or before them depends on the input, so the
//! rule is heuristic. Targets heki cannot tell (`Targets::open`) give no report.

use crate::CheckContext;
use heki_ast::Span;
use heki_ast::text;
use heki_diagnostics::Diagnostic;
use heki_effect::attempts::{Attempt, AttemptKind, CallAt, Helper, Values, attempts};
use heki_effect::handlers::{Takes, clause_takes};
use heki_effect::raises::Targets;
use heki_effect::{BoundCallee, CallSite, FuncKey, SiteRole, TypeCtx, Val};
use heki_ir::walk::{Budget, FnShape};
use heki_ir::{IrFunction, VarId};
use rustc_hash::FxHashMap;

/// The class every exception derives from: its clause takes any exception.
const BASE_EXCEPTION: &str = "builtins.BaseException";

/// The builtin containers, whose `len` runs a `__len__` of the project only on an instance of a
/// project subclass.
const CONTAINERS: &[&str] = &[
    "builtins.bytearray",
    "builtins.bytes",
    "builtins.dict",
    "builtins.frozenset",
    "builtins.list",
    "builtins.set",
    "builtins.str",
    "builtins.tuple",
];

pub(super) fn run(cx: &CheckContext<'_>, unit: &crate::UnitRun<'_, '_>, out: &mut Vec<Diagnostic>) {
    if !cx.enabled("EFF124", unit) {
        return;
    }
    let file = cx.index.files.get(&unit.input.path);
    let mut sites: FxHashMap<&str, FxHashMap<Span, &CallSite>> = FxHashMap::default();
    let calls = (file.into_iter().flat_map(|file| &file.call_sites))
        .filter(|s| matches!(s.role, SiteRole::Call));
    for site in calls {
        if !site.project_callees().is_empty() {
            (sites.entry(site.caller.qualname.as_str()).or_default()).insert(site.span, site);
        }
    }
    let tcx = unit.type_ctx(cx);
    for f in unit.input.ir.functions.iter().filter(|f| !f.is_class_body) {
        let key = CheckContext::key(unit, f);
        let Some(own) = sites.get(key.qualname.as_str()) else {
            continue;
        };
        let shape = FnShape::new(f);
        let budget = Budget::of_function("EFF124", f);
        let callee = |span: Span| {
            let mut keys: Vec<&FuncKey> = own
                .get(&span)?
                .project_callees()
                .iter()
                .map(|bc| &bc.callee)
                .collect();
            keys.sort();
            Some(keys)
        };
        let values = Values::of(f, &unit.input.ir.constants);
        // A value whose `len` runs no `__len__` of the project: an instance of a builtin
        // container no project class derives from. The types are inferred on the first ask.
        let builtin = |v: VarId| {
            matches!(values.inferred_val(&tcx, v), Some(Val::Inst(class, _))
                if CONTAINERS.contains(&class.as_str())
                    && (tcx.project.subclasses_of(&class, tcx.asker())).is_empty())
        };
        // Past the budget no attempt is known, and none is reported.
        let found = attempts(&shape, &budget, &values, callee, &builtin).open_means(Vec::new());
        if found.is_empty() {
            continue;
        }
        let judge = Judge {
            cx,
            f,
            shape: &shape,
            budget: &budget,
            tcx: &tcx,
            values,
        };
        for attempt in &found {
            if let Some(finding) = judge.finding(attempt, own) {
                report(cx, unit, &key, attempt, &finding, out);
            }
        }
    }
}

/// What a second attempt repeats.
struct Finding {
    callee: String,
    class: Option<String>,
    repeated: Vec<String>,
}

struct Judge<'j, 'f> {
    cx: &'j CheckContext<'j>,
    f: &'f IrFunction,
    shape: &'j FnShape<'f>,
    budget: &'j Budget,
    tcx: &'j TypeCtx<'j>,
    values: Values<'f>,
}

impl Judge<'_, '_> {
    fn finding(&self, a: &Attempt<'_>, own: &FxHashMap<Span, &CallSite>) -> Option<Finding> {
        let (first, second) = (own.get(&a.first.span)?, own.get(&a.second.span)?);
        let inside = match a.kind {
            AttemptKind::Loop => self.shape.innermost_index(a.first.block),
            AttemptKind::Handler | AttemptKind::Redo => None,
        };
        let mut finding = Finding {
            callee: String::new(),
            class: None,
            repeated: Vec::new(),
        };
        let callees = (first.project_callees().iter())
            .zip(second.project_callees())
            .filter_map(|(bc1, bc2)| Some((bc1, bc2, self.cx.index.summary(&bc1.callee)?)));
        for (bc1, bc2, summary) in callees {
            finding.callee.clone_from(&bc1.callee.qualname);
            let pair = Pair {
                judge: self,
                calls: (a.first, a.second),
                sites: (first, second),
                bound: (bc1, bc2),
                inside,
            };
            if a.kind == AttemptKind::Redo {
                let repeated = pair.shared(&Targets::of_summary(summary));
                add(&mut finding.repeated, repeated);
                continue;
            }
            let Some(raises) = summary.raises.as_deref() else {
                continue;
            };
            for (class, ways) in &raises.classes {
                let mro = ways.mro.as_deref();
                if !self.reaches_last_clause(a, mro) {
                    continue;
                }
                let Some(sides) = raises.around.get(class) else {
                    continue;
                };
                let repeated = pair.shared(&sides.before);
                if repeated.is_empty() || finding.class.is_some() || !self.runs_again(a, mro, own) {
                    continue;
                }
                finding.class = Some(class.clone());
                add(&mut finding.repeated, repeated);
            }
        }
        (!finding.repeated.is_empty()).then_some(finding)
    }

    /// Whether an exception of a class with the MRO `mro` reaches the last clause of the
    /// attempt and that clause takes it: every clause before it is known not to take it. A
    /// clause whose classes are not all known may take it first, so it gives no report.
    fn reaches_last_clause(&self, a: &Attempt<'_>, mro: Option<&[String]>) -> bool {
        let takes = |clause| {
            clause_takes(
                self.shape,
                self.tcx,
                self.cx.decls,
                clause,
                |_, fqn| match (fqn, mro) {
                    (Some(BASE_EXCEPTION), _) => Takes::Yes,
                    (Some(c), Some(mro)) if mro.iter().any(|m| m == c) => Takes::Yes,
                    (Some(_), Some(_)) => Takes::No,
                    _ => Takes::Unknown,
                },
            )
        };
        (a.clauses.split_last()).is_some_and(|(last, earlier)| {
            takes(last) == Takes::Yes && earlier.iter().all(|c| takes(c) == Takes::No)
        })
    }

    /// Whether the attempt runs again after an exception of a class with the MRO `mro` that its
    /// last clause takes ([`Attempt::runs_again_as`]): a check of the exception in the clause,
    /// also through what the project functions of the calls `own` give it return, may raise it
    /// again or leave the loop. Past the budget it gives no report.
    fn runs_again(
        &self,
        a: &Attempt<'_>,
        mro: Option<&[String]>,
        own: &FxHashMap<Span, &CallSite>,
    ) -> bool {
        let (index, decls) = (self.cx.index, self.cx.decls);
        // A construction gives the instance, not what `__init__` returns.
        let helpers = |span: Span| {
            let site = own.get(&span).filter(|s| s.constructs.is_none())?;
            let callees = site.project_callees().iter().map(|bc| Helper {
                callee: &bc.callee,
                returns: (index.summary(&bc.callee)).and_then(|s| s.returns_by_class.as_deref()),
                decl: decls.function_decl(&bc.callee),
                binds_recv: site.binds_recv,
            });
            Some(callees.collect())
        };
        (a.runs_again_as(
            self.shape,
            self.budget,
            &self.values,
            self.tcx,
            mro,
            &helpers,
        ))
        .open_means(false)
    }
}

/// One callee of the two calls of an attempt.
struct Pair<'p, 'j, 'f> {
    judge: &'p Judge<'j, 'f>,
    calls: (CallAt<'p>, CallAt<'p>),
    sites: (&'p CallSite, &'p CallSite),
    bound: (&'p BoundCallee, &'p BoundCallee),
    /// The loop running the call again, for a retry loop: an index into the function's loops.
    inside: Option<usize>,
}

impl Pair<'_, '_, '_> {
    /// The targets of `t`, in the callee's terms, that both calls share, by the names a report
    /// gives them.
    fn shared(&self, t: &Targets) -> Vec<String> {
        let f = self.judge.f;
        let mut out = Vec::new();
        if t.output {
            out.push("the output".to_owned());
        }
        if t.globals {
            out.push("module globals".to_owned());
        }
        let (first, second) = self.calls;
        let same = |a: VarId, b: VarId| {
            (self.judge.values).same_object(self.judge.shape, self.judge.budget, a, b, self.inside)
        };
        let name = |v: VarId| f.source_var_name(v).map(str::to_owned);
        // An attribute no store may replace between the two calls holds one object for both.
        let kept = |attr: &str| {
            let place = |c: CallAt<'_>| (c.block, c.at);
            let values = &self.judge.values;
            !(values.attr_stored_between(attr, place(first), place(second))).open_means(true)
        };
        let offset = usize::from(self.sites.0.binds_recv);
        if offset == 1 && t.params & 1 != 0 {
            let on_self = self.sites.0.recv_is_self && self.sites.1.recv_is_self;
            let same_recv = (first.recv.zip(second.recv)).is_some_and(|(a, b)| same(a, b));
            if on_self || same_recv {
                let recv = if on_self {
                    Some("self".to_owned())
                } else {
                    first.recv.and_then(name)
                };
                let recv = recv.unwrap_or_else(|| "the receiver".to_owned());
                if t.self_attrs.is_empty() {
                    out.push(format!("`{recv}`"));
                }
                out.extend(
                    (t.self_attrs.iter())
                        .filter(|a| kept(a))
                        .map(|a| format!("`{recv}.{a}`")),
                );
            }
        }
        // The argument each call binds to the callee's parameter `k`, by position or by a
        // keyword naming it.
        let decls = self.judge.cx.decls;
        let bound = |call: CallAt<'_>, callee: &FuncKey, k: usize| {
            let decl = decls.function_decl(callee);
            call.argument_for(k - offset, |name| {
                decl.is_some_and(|d| d.keyword_param(name) == Some(k))
            })
        };
        for k in offset..64usize.min(self.bound.0.params.len()) {
            if t.params & (1u64 << k) == 0 {
                continue;
            }
            let (o1, o2) = (&self.bound.0.params[k], self.bound.1.params.get(k));
            let by_origin = o2.is_some_and(|o2| {
                o1.may_params & o2.may_params != 0
                    || (o1.rare().self_attr.as_deref())
                        .is_some_and(|a| o2.rare().self_attr.as_deref() == Some(a) && kept(a))
            });
            let arg1 = bound(first, &self.bound.0.callee, k);
            let arg2 = bound(second, &self.bound.1.callee, k);
            let by_value = (arg1.zip(arg2)).is_some_and(|(a, b)| same(a, b));
            if by_origin || by_value {
                let named = arg1.and_then(name);
                out.push(named.map_or_else(
                    || format!("argument {}", k - offset + 1),
                    |n| format!("`{n}`"),
                ));
            }
        }
        out
    }
}

fn add(to: &mut Vec<String>, names: Vec<String>) {
    for name in names {
        if !to.contains(&name) {
            to.push(name);
        }
    }
}

fn report(
    cx: &CheckContext<'_>,
    unit: &crate::UnitRun<'_, '_>,
    key: &FuncKey,
    a: &Attempt<'_>,
    finding: &Finding,
    out: &mut Vec<Diagnostic>,
) {
    let callee = finding.callee.rsplit('.').next().unwrap_or(&finding.callee);
    let class = finding
        .class
        .as_deref()
        .map(|c| c.strip_prefix("builtins.").unwrap_or(c));
    let class = class
        .map(|c| c.rsplit('.').next().unwrap_or(c))
        .unwrap_or_default();
    let line = cx.line(&unit.input.path, a.first.span);
    let targets = finding.repeated.join(", ");
    let message = match a.kind {
        AttemptKind::Handler => text![
            format!("This second attempt of `{callee}` over the same input may repeat what the call at line "),
            line,
            format!(" changed before it raised `{class}`: {targets}")
        ],
        AttemptKind::Loop => format!(
            "This retried call of `{callee}` may repeat in its next iteration what it changed before it raised `{class}`: {targets}"
        )
        .into(),
        AttemptKind::Redo => text![
            format!("This second call of `{callee}` over the same input repeats what the call at line "),
            line,
            format!(", whose result it replaces, changed: {targets}")
        ],
    };
    cx.emit(
        out,
        "EFF124",
        unit,
        a.second.span,
        &key.qualname,
        format!("{callee}:{class}"),
        message,
        Some("let each attempt write to its own buffer and keep only the one that succeeds, or make the effects happen once, after the attempts".to_owned()),
        &[],
    );
}
