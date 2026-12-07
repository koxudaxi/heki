//! `EFF124` (`retry-repeats-or-loses-effects`, opt-in, heuristic): a second attempt of a call
//! over the same input repeats what the first attempt did to state that outlives both, or, run
//! silenced, loses what the first attempt never reached.
//!
//! - **Attempts** ([`heki_effect::attempts`]): a call in an `except` clause of the `try` whose
//!   body holds a call of the same project functions, a call in the `try` body of a retry loop,
//!   and a redo replacing a first result that only a test reads, over the same input or one
//!   built from it.
//! - **Classes**: for a handler retry or a retry loop, the classes the callee may raise
//!   (`MayRaise::classes`) that the clause takes and no clause before it does.
//! - **Repeat**: an effect of the callee that may run before a raise of such a class
//!   (`MayRaise::around`, `before`), or for a redo any effect of it (the first call completed),
//!   on a target both attempts share: the output, module globals, the receiver when both calls
//!   are on one object, an argument both calls pass as one object.
//! - **Loss**: the second call runs inside `warnings.catch_warnings()` with an `ignore` filter,
//!   or inside `contextlib.redirect_stdout` / `redirect_stderr`, and the callee writes the output
//!   past a raise of the class (`after`): neither attempt writes it. A silenced second call
//!   repeats no output.
//!
//! Whether the first attempt raised past its effects or before them depends on the input, so the
//! rule is heuristic. Targets heki cannot tell (`Targets::open`) give no report.

use crate::CheckContext;
use heki_ast::Span;
use heki_diagnostics::Diagnostic;
use heki_effect::attempts::{Attempt, AttemptKind, Values, attempts, call_operands};
use heki_effect::consumption::resolve_inst;
use heki_effect::handlers::{Takes, clause_takes};
use heki_effect::raises::Targets;
use heki_effect::{BoundCallee, CallSite, Callee, FuncKey, SiteRole, TypeCtx, Val};
use heki_ir::walk::{Answer, Budget, FnShape};
use heki_ir::{BlockId, InstKind, IrFunction, VarId};
use rustc_hash::{FxHashMap, FxHashSet};

/// Context managers that silence what the code inside them writes to the output.
const SILENCING: &[&str] = &["contextlib.redirect_stdout", "contextlib.redirect_stderr"];

/// The context manager that silences warnings when an `ignore` filter is set inside it.
const CATCH_WARNINGS: &str = "warnings.catch_warnings";

/// The calls that set a warnings filter, its action first.
const FILTERS: &[&str] = &["warnings.simplefilter", "warnings.filterwarnings"];

/// The class every exception derives from: its clause takes any exception.
const BASE_EXCEPTION: &str = "builtins.BaseException";

pub(super) fn run(cx: &CheckContext<'_>, unit: &crate::UnitRun<'_, '_>, out: &mut Vec<Diagnostic>) {
    if !cx.enabled("EFF124", unit) {
        return;
    }
    let Some(file) = cx.index.files.get(&unit.input.path) else {
        return;
    };
    let mut sites: FxHashMap<&str, FxHashMap<Span, &CallSite>> = FxHashMap::default();
    for site in (file.call_sites.iter()).filter(|s| matches!(s.role, SiteRole::Call)) {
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
        let Answer::Known(found) = attempts(&shape, &budget, callee) else {
            continue;
        };
        if found.is_empty() {
            continue;
        }
        let judge = Judge {
            cx,
            f,
            shape: &shape,
            tcx: &tcx,
            types: tcx.infer(f),
            values: Values::of(f),
            ignoring: FxHashSet::default(),
        };
        let judge = Judge {
            ignoring: judge.ignoring(),
            ..judge
        };
        for attempt in &found {
            if let Some(finding) = judge.finding(attempt, own) {
                report(cx, unit, &key, attempt, &finding, out);
            }
        }
    }
}

/// How the output of a call is silenced.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Silence {
    None,
    /// Inside `warnings.catch_warnings()` with no `ignore` filter: the warnings are recorded or
    /// filtered as the code inside says, not shown as they are.
    Kept,
    /// Inside a manager that drops the output.
    Ignored,
}

/// What a second attempt repeats or loses.
struct Finding {
    callee: String,
    class: Option<String>,
    repeated: Vec<String>,
    lost: Vec<String>,
}

struct Judge<'j, 'f> {
    cx: &'j CheckContext<'j>,
    f: &'f IrFunction,
    shape: &'j FnShape<'f>,
    tcx: &'j TypeCtx<'j>,
    types: FxHashMap<VarId, Val>,
    values: Values<'f>,
    /// The `with` exits whose body sets an `ignore` warnings filter ([`Judge::ignoring`]).
    ignoring: FxHashSet<BlockId>,
}

impl Judge<'_, '_> {
    fn finding(&self, a: &Attempt<'_>, own: &FxHashMap<Span, &CallSite>) -> Option<Finding> {
        let (first, second) = (own.get(&a.first.span)?, own.get(&a.second.span)?);
        let (silence1, silence2) = (self.silenced(a.first.block), self.silenced(a.second.block));
        let shown = silence1 == Silence::None && silence2 == Silence::None;
        let silenced = silence2 == Silence::Ignored;
        let inside = match a.kind {
            AttemptKind::Loop => self.shape.innermost_index(a.first.block),
            AttemptKind::Handler | AttemptKind::Redo => None,
        };
        let mut finding = Finding {
            callee: String::new(),
            class: None,
            repeated: Vec::new(),
            lost: Vec::new(),
        };
        for (bc1, bc2) in first.project_callees().iter().zip(second.project_callees()) {
            let Some(summary) = self.cx.index.summary(&bc1.callee) else {
                continue;
            };
            finding.callee.clone_from(&bc1.callee.qualname);
            let pair = Pair {
                judge: self,
                calls: (a.first, a.second),
                sites: (first, second),
                bound: (bc1, bc2),
                inside,
            };
            if a.kind == AttemptKind::Redo {
                let repeated = pair.shared(&Targets::of_summary(summary), shown);
                add(&mut finding.repeated, repeated);
                continue;
            }
            let Some(raises) = summary.raises.as_deref() else {
                continue;
            };
            for (class, ways) in &raises.classes {
                if !self.reaches_last_clause(a, ways.mro.as_deref()) {
                    continue;
                }
                let Some(sides) = raises.around.get(class) else {
                    continue;
                };
                let repeated = pair.shared(&sides.before, shown);
                let lost = if silenced && sides.after.output {
                    vec!["the output".to_owned()]
                } else {
                    Vec::new()
                };
                if (repeated.is_empty() && lost.is_empty()) || finding.class.is_some() {
                    continue;
                }
                finding.class = Some(class.clone());
                add(&mut finding.repeated, repeated);
                add(&mut finding.lost, lost);
            }
        }
        (!finding.repeated.is_empty() || !finding.lost.is_empty()).then_some(finding)
    }

    /// Whether an exception of a class with the MRO `mro` reaches the last clause of the
    /// attempt and that clause takes it: no clause before it does.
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
        let Some((last, earlier)) = a.clauses.split_last() else {
            return false;
        };
        takes(last) == Takes::Yes && earlier.iter().all(|c| takes(c) != Takes::Yes)
    }

    /// The external symbol the instruction defining `v` calls.
    fn called(&self, kind: &InstKind) -> Option<String> {
        match resolve_inst(self.tcx, &self.types, kind) {
            Callee::External(symbol) => Some(symbol),
            _ => None,
        }
    }

    /// How the output of the code of block `b` is silenced ([`Silence`]).
    fn silenced(&self, b: BlockId) -> Silence {
        let f = self.f;
        let mut at = f.block(b).exc_target;
        // Each step goes out to an enclosing statement, so there are fewer than the blocks.
        for _ in 0..f.blocks.len() {
            let Some(exit) = at else {
                return Silence::None;
            };
            if let Some(InstKind::ExitWith { mgr, .. }) =
                f.block(exit).insts.first().map(|i| &i.kind)
                && let Some(manager) = self.values.def(*mgr)
                && let Some(symbol) = self.called(manager)
            {
                if SILENCING.contains(&symbol.as_str())
                    || (symbol == CATCH_WARNINGS && self.ignores_inside(exit, manager))
                {
                    return Silence::Ignored;
                }
                if symbol == CATCH_WARNINGS {
                    return Silence::Kept;
                }
            }
            at = f.block(exit).exc_target;
        }
        Silence::None
    }

    /// Whether `warnings.catch_warnings(...)`, the manager the `with` exiting at block `exit`
    /// enters, ignores warnings: its `action` is `"ignore"`, or a call inside the `with` sets an
    /// `ignore` filter.
    fn ignores_inside(&self, exit: BlockId, manager: &InstKind) -> bool {
        let by_action =
            call_arguments(manager).is_some_and(|(_, kw)| ignores_by_action(self.shape, kw));
        by_action || self.ignoring.contains(&exit)
    }

    /// The `with` exits whose body holds a call setting an `ignore` warnings filter: the exit a
    /// block of the call goes to when it raises.
    fn ignoring(&self) -> FxHashSet<BlockId> {
        let f = self.f;
        let sets = |kind: &InstKind| {
            call_arguments(kind).is_some_and(|(args, kwargs)| {
                (args
                    .first()
                    .is_some_and(|v| self.shape.str_const(*v) == Some("ignore"))
                    || ignores_by_action(self.shape, kwargs))
                    && (self.called(kind)).is_some_and(|s| FILTERS.contains(&s.as_str()))
            })
        };
        (f.blocks.iter())
            .filter(|bb| bb.insts.iter().any(|i| sets(&i.kind)))
            .filter_map(|bb| bb.exc_target)
            .collect()
    }
}

/// The keyword arguments of a call: each name (`None` for `**kw`) and value.
type Kwargs = [(Option<String>, VarId)];

/// Whether the keyword arguments `kwargs` pass `action="ignore"`.
fn ignores_by_action(shape: &FnShape<'_>, kwargs: &Kwargs) -> bool {
    (kwargs.iter())
        .any(|(k, v)| k.as_deref() == Some("action") && shape.str_const(*v) == Some("ignore"))
}

/// The positional and keyword arguments of a call or method call.
fn call_arguments(kind: &InstKind) -> Option<(&[VarId], &Kwargs)> {
    match kind {
        InstKind::Call { args, kwargs, .. } | InstKind::MethodCall { args, kwargs, .. } => {
            Some((args, kwargs))
        }
        _ => None,
    }
}

/// One callee of the two calls of an attempt.
struct Pair<'p, 'j, 'f> {
    judge: &'p Judge<'j, 'f>,
    calls: (heki_effect::attempts::CallAt, heki_effect::attempts::CallAt),
    sites: (&'p CallSite, &'p CallSite),
    bound: (&'p BoundCallee, &'p BoundCallee),
    /// The loop running the call again, for a retry loop: an index into the function's loops.
    inside: Option<usize>,
}

impl Pair<'_, '_, '_> {
    /// The targets of `t`, in the callee's terms, that both calls share, by the names a report
    /// gives them. The output counts only with `output`.
    fn shared(&self, t: &Targets, output: bool) -> Vec<String> {
        let f = self.judge.f;
        let mut out = Vec::new();
        if t.output && output {
            out.push("the output".to_owned());
        }
        if t.globals {
            out.push("module globals".to_owned());
        }
        let (Some((recv1, args1)), Some((recv2, args2))) = (
            call_operands(f, self.calls.0),
            call_operands(f, self.calls.1),
        ) else {
            return out;
        };
        let name = |v: VarId| f.source_var_name(v).map(str::to_owned);
        let offset = usize::from(self.sites.0.binds_recv);
        if offset == 1 && t.params & 1 != 0 {
            let on_self = self.sites.0.recv_is_self && self.sites.1.recv_is_self;
            let same = match (recv1, recv2) {
                (Some(a), Some(b)) => {
                    self.judge
                        .values
                        .same_object(self.judge.shape, a, b, self.inside)
                }
                _ => false,
            };
            if on_self || same {
                let recv = if on_self {
                    Some("self".to_owned())
                } else {
                    recv1.and_then(name)
                };
                let recv = recv.unwrap_or_else(|| "the receiver".to_owned());
                if t.self_attrs.is_empty() {
                    out.push(format!("`{recv}`"));
                }
                out.extend(t.self_attrs.iter().map(|a| format!("`{recv}.{a}`")));
            }
        }
        for k in offset..64usize.min(self.bound.0.params.len()) {
            if t.params & (1u64 << k) == 0 {
                continue;
            }
            let (o1, o2) = (&self.bound.0.params[k], self.bound.1.params.get(k));
            let by_origin = o2.is_some_and(|o2| {
                o1.may_params & o2.may_params != 0
                    || (o1.self_attr.is_some() && o1.self_attr == o2.self_attr)
            });
            let i = k - offset;
            let by_value = match (args1.get(i), args2.get(i)) {
                (Some(&a), Some(&b)) => {
                    self.judge
                        .values
                        .same_object(self.judge.shape, a, b, self.inside)
                }
                _ => false,
            };
            if by_origin || by_value {
                let named = args1.get(i).and_then(|&a| name(a));
                out.push(named.map_or_else(|| format!("argument {}", i + 1), |n| format!("`{n}`")));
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
    let (line, _) = unit.lines.line_col(a.first.span.start);
    let lost = finding.lost.join(", ");
    let lost = format!("past its raise of `{class}`, which neither attempt writes: {lost}");
    let message = if finding.repeated.is_empty() {
        format!(
            "This silenced second attempt of `{callee}` over the same input loses what the call at line {line} never reached {lost}"
        )
    } else {
        let targets = finding.repeated.join(", ");
        let mut message = match a.kind {
            AttemptKind::Handler => format!(
                "This second attempt of `{callee}` over the same input may repeat what the call at line {line} changed before it raised `{class}`: {targets}"
            ),
            AttemptKind::Loop => format!(
                "This retried call of `{callee}` may repeat in its next iteration what it changed before it raised `{class}`: {targets}"
            ),
            AttemptKind::Redo => format!(
                "This second call of `{callee}` over the same input repeats what the call at line {line}, whose result it replaces, changed: {targets}"
            ),
        };
        if !finding.lost.is_empty() {
            message.push_str(&format!(
                ", and it runs silenced and loses what the first never reached {lost}"
            ));
        }
        message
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
