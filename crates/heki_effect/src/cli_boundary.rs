//! Whether code reports the exception being handled and returns an exit status, as a command
//! line's handler of last resort does (`EFF114`'s CLI boundary): the one home of the question for
//! an `except` clause's body and for a function such a body calls
//! ([`crate::EffectSummary::error_report`]).
//!
//! - **Reports**: on every path to each `return`, a call writes to `sys.stderr` (`print` with
//!   `file=sys.stderr`, `sys.stderr.write`), prints the traceback, or logs through `logging` with
//!   the exception (`exception()`, `exc_info=`, or the exception a clause binds, or text
//!   formatted from it, as an argument), or calls a project function that reports. A report
//!   only some paths make (under a flag, in a clause of its own) does not count.
//! - **Exit status**: an integer constant (a literal, or a module-level name bound once to an
//!   integer), a member of an enumeration that mixes `int` in read on its class (`Exit.ERROR` of
//!   `class Exit(IntEnum)`), or the result of a project function that reports and returns an
//!   exit status.

use crate::consumption::resolve_inst;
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

/// Calls that report the exception being handled: its traceback, printed to `stderr`.
const TRACEBACK_PRINTS: &[&str] = &["traceback.print_exc", "traceback.print_exception"];

/// What code does with the exception being handled, ordered by how much of a CLI boundary it is.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum ErrorReport {
    /// It does not report it.
    #[default]
    Silent,
    /// It reports it before every `return`, at least one.
    Reports,
    /// It reports it before every `return`, at least one, and returns an exit status there.
    ReportsWithStatus,
}

impl ErrorReport {
    pub fn is_silent(&self) -> bool {
        *self == Self::Silent
    }
}

/// What the code of `blocks` does with the exception being handled, the one a clause binds to
/// `caught` among them. `called` tells what a project function a call runs does
/// ([`crate::EffectSummary::error_report`]).
pub fn error_report(
    shape: &FnShape<'_>,
    tcx: &TypeCtx<'_>,
    types: &FxHashMap<VarId, Val>,
    blocks: &[BlockId],
    caught: Option<VarId>,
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
    let dominators = shape.dominators();
    let returns: Vec<(BlockId, Option<VarId>)> = (blocks.iter())
        .filter_map(|b| match f.block(*b).terminator {
            Terminator::Return(value) => Some((*b, value)),
            _ => None,
        })
        .collect();
    let reported = |b: BlockId| reporting.iter().any(|r| dominators.dominates(*r, b));
    if returns.is_empty() || !returns.iter().all(|(b, _)| reported(*b)) {
        return ErrorReport::Silent;
    }
    let status = |v: VarId| {
        exit_status(shape, tcx, types, v)
            || shape
                .inst(shape.copy_root(v))
                .is_some_and(|inst| called(inst) == ErrorReport::ReportsWithStatus)
    };
    if returns.iter().all(|(_, value)| value.is_some_and(status)) {
        ErrorReport::ReportsWithStatus
    } else {
        ErrorReport::Reports
    }
}

/// What the function of `shape` does with the exception being handled, by its own code
/// ([`crate::EffectSummary::error_report`]).
pub(crate) fn of_function(
    shape: &FnShape<'_>,
    tcx: &TypeCtx<'_>,
    types: &FxHashMap<VarId, Val>,
) -> ErrorReport {
    let blocks: Vec<BlockId> = shape.f.blocks.iter().map(|b| b.id).collect();
    error_report(shape, tcx, types, &blocks, None, |_| ErrorReport::Silent)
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
