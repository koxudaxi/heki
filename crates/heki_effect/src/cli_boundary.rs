//! Whether code reports the exception being handled and returns an exit status, as a command
//! line's handler of last resort does (`EFF114`'s CLI boundary): the one home of the question for
//! an `except` clause's body and for a function such a body calls
//! ([`crate::EffectSummary::error_report`]).
//!
//! - **Reports**: a call writes to `sys.stderr` (`print` with `file=sys.stderr`,
//!   `sys.stderr.write`), prints the traceback, or logs through `logging` with the exception
//!   (`exception()`, `exc_info=`, or the exception a clause binds, or text formatted from it, as an
//!   argument), or calls a project function that reports. In a clause body such a call on any
//!   path counts ([`ReportsAt::Anywhere`]). A function a clause calls reports only with such a
//!   call before each of its returns ([`ReportsAt::EachReturn`]).
//! - **Exit status**: an integer constant (a literal, or a module-level name bound once to an
//!   integer), a member of an enumeration that mixes `int` in read on its class (`Exit.ERROR` of
//!   `class Exit(IntEnum)`), or the result of a project function that reports and returns an
//!   exit status.

use std::borrow::Cow;

use crate::consumption::resolve_inst;
use crate::resolver::HandedPart;
use crate::{Callee, TypeCtx, Val};
use heki_ir::walk::FnShape;
use heki_ir::{BlockId, Inst, InstKind, Terminator, VarId};
use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};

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

/// The most calls handing an argument back that a status is followed through, nested
/// (`finish(settle(status))`).
const MAX_HANDED_BACK: usize = 8;

/// Calls that report the exception being handled: its traceback, printed to `stderr`.
const TRACEBACK_PRINTS: &[&str] = &["traceback.print_exc", "traceback.print_exception"];

/// What code does with the exception being handled, ordered by how much of a CLI boundary it is.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum ErrorReport {
    /// It does not report it.
    #[default]
    Silent,
    /// It reports it, and returns at least once.
    Reports,
    /// It reports it, and returns an exit status on every `return`, at least one.
    ReportsWithStatus,
}

/// Where a call that reports counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReportsAt {
    /// Anywhere: a clause body, where a report concerns the exception the clause handles, and the
    /// status it returns on every path is the failure the command line sees.
    Anywhere,
    /// Before each `return`: a function a clause calls, which may report under conditions of its
    /// own (a flag, a clause about another exception), and must report at every call to report
    /// the caller's exception.
    EachReturn,
}

impl ErrorReport {
    pub fn is_silent(&self) -> bool {
        *self == Self::Silent
    }
}

/// What the clause body `blocks` does with the exception it handles, which it binds to `caught`.
/// `called` tells what a project function a call runs does
/// ([`crate::EffectSummary::error_report`]).
pub fn error_report(
    shape: &FnShape<'_>,
    tcx: &TypeCtx<'_>,
    types: &FxHashMap<VarId, Val>,
    blocks: &[BlockId],
    caught: Option<VarId>,
    called: impl Fn(&Inst) -> ErrorReport,
) -> ErrorReport {
    report_of(
        shape,
        tcx,
        types,
        blocks,
        caught,
        ReportsAt::Anywhere,
        called,
    )
}

/// What the function of `shape` does with the exception being handled, by its own code
/// ([`crate::EffectSummary::error_report`]).
pub(crate) fn of_function(
    shape: &FnShape<'_>,
    tcx: &TypeCtx<'_>,
    types: &FxHashMap<VarId, Val>,
) -> ErrorReport {
    let blocks: Vec<BlockId> = shape.f.blocks.iter().map(|b| b.id).collect();
    let at = ReportsAt::EachReturn;
    report_of(shape, tcx, types, &blocks, None, at, |_| {
        ErrorReport::Silent
    })
}

/// What the code of `blocks` does with the exception being handled, a call that reports counting
/// where `at` says.
fn report_of(
    shape: &FnShape<'_>,
    tcx: &TypeCtx<'_>,
    types: &FxHashMap<VarId, Val>,
    blocks: &[BlockId],
    caught: Option<VarId>,
    at: ReportsAt,
    called: impl Fn(&Inst) -> ErrorReport,
) -> ErrorReport {
    let f = shape.f;
    let reporting: Vec<BlockId> = (blocks.iter().copied())
        .filter(|b| {
            f.block(*b).insts.iter().any(|inst| {
                reports_error(shape, tcx, types, &inst.kind, caught)
                    || called(inst) >= ErrorReport::Reports
            })
        })
        .collect();
    if reporting.is_empty() {
        return ErrorReport::Silent;
    }
    let returns: Vec<(BlockId, Option<VarId>)> = (blocks.iter())
        .filter_map(|b| match f.block(*b).terminator {
            Terminator::Return(value) => Some((*b, value)),
            _ => None,
        })
        .collect();
    let reported = |b: BlockId| match at {
        ReportsAt::Anywhere => true,
        ReportsAt::EachReturn => (reporting.iter()).any(|r| shape.dominators().dominates(*r, b)),
    };
    if returns.is_empty() || !returns.iter().all(|(b, _)| reported(*b)) {
        return ErrorReport::Silent;
    }
    let status = |v: VarId| {
        let v = handed_back_root(shape, tcx, types, v);
        exit_status(shape, tcx, types, v)
            || shape
                .inst(v)
                .is_some_and(|inst| called(inst) == ErrorReport::ReportsWithStatus)
    };
    if returns.iter().all(|(_, value)| value.is_some_and(status)) {
        ErrorReport::ReportsWithStatus
    } else {
        ErrorReport::Reports
    }
}

/// The value `v` holds, past copies and the calls handing an argument back as itself
/// ([`TypeCtx::handed_back_by`]: `finish(status)` of a `finish` releasing a lock and returning
/// its parameter, also through a `functools.partial` object): the status such a call returns is
/// the one it is handed. Each step goes to an argument of the call, at most [`MAX_HANDED_BACK`]
/// of them.
fn handed_back_root(
    shape: &FnShape<'_>,
    tcx: &TypeCtx<'_>,
    types: &FxHashMap<VarId, Val>,
    v: VarId,
) -> VarId {
    let val = |v: VarId| types.get(&v);
    let method_callee = |recv: VarId, method: &str| tcx.resolve_method(types.get(&recv), method);
    let partial =
        |v: VarId| tcx.partial_object(&|v| types.get(&v).map(Cow::Borrowed), &|v| shape.inst(v), v);
    let mut v = shape.copy_root(v);
    for _ in 0..MAX_HANDED_BACK {
        let handed = (shape.inst(v))
            .and_then(|inst| tcx.handed_back_by(&inst.kind, &val, &method_callee, &partial));
        let Some((_, holder, HandedPart::Itself)) = handed else {
            break;
        };
        v = shape.copy_root(holder);
    }
    v
}

/// Whether `v` holds an exit status of its own: an integer constant, or a member of an
/// enumeration that mixes `int` in, read on its class.
fn exit_status(
    shape: &FnShape<'_>,
    tcx: &TypeCtx<'_>,
    types: &FxHashMap<VarId, Val>,
    v: VarId,
) -> bool {
    if tcx.int_constant_in(shape, v, types).is_some() {
        return true;
    }
    let Some(InstKind::AttrLoad { obj, attr, .. }) =
        shape.inst(shape.copy_root(v)).map(|i| &i.kind)
    else {
        return false;
    };
    let Some(Val::Ref(class)) = types.get(obj) else {
        return false;
    };
    tcx.project.enum_member(class, attr) && tcx.project.int_enum(class)
}

/// Whether the call `kind` reports the error being handled, `caught` the exception a clause
/// binds.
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
