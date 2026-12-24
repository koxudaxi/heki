//! What the call instructions of a function call: by the values its variables hold where the
//! checks around the call narrow them, as its call sites record it, and by the types of the
//! variables alone, as a rule that infers the function again resolves it.

use super::{Call, Declared, Extractor};
use crate::readonly::{self, Derivation};
use crate::resolver::{Callee, Val};
use crate::{CallSite, FileSummary, FuncKey};
use heki_ir::{InstKind, VarId};
use std::sync::Arc;

impl FileSummary {
    /// Whether the function `qualname` may make a call that the types of its operands alone
    /// resolve to a project function none of the call's sites names
    /// ([`crate::OptInTables::calls_beyond_sites`]): its sites do not say all that a rule
    /// inferring the function again may resolve.
    pub fn calls_beyond_sites(&self, qualname: &str) -> bool {
        (self.opt_in_tables.as_ref()).is_some_and(|t| t.calls_beyond_sites.contains(qualname))
    }
}

impl Extractor<'_> {
    /// The functions the unresolved call `callee` may run, where heki lists them: the ones past
    /// its cap, or what the protocol `value` (called) or the receiver of `method` is typed with
    /// declares, which stands for the implementations heki does not see. A union may run a method
    /// of a class beside the protocol.
    pub(super) fn may_run(
        &self,
        callee: &Callee,
        value: Option<VarId>,
        method: Option<(VarId, &str)>,
    ) -> Option<Arc<[FuncKey]>> {
        if let Callee::TooMany(listed) = callee {
            return listed.clone();
        }
        let (subject, member) = method.or_else(|| Some((value?, "__call__")))?;
        if !matches!(self.val(subject), Some(Val::Inst(..))) {
            return None;
        }
        let declared = self.declarations(subject, &[member], Declared::Called);
        (!declared.is_empty()).then(|| declared.into())
    }

    /// Notes ([`crate::OptInTables::calls_beyond_sites`]) that the types alone resolve the call
    /// `kind` to a project function that none of its sites, those from `sites` on, names: a check
    /// narrows the receiver to a class of which heki knows no such method, or the call passes
    /// what the function does not take.
    pub(super) fn note_call_beyond_sites(&mut self, kind: &InstKind, sites: usize) {
        let val = |v: VarId| self.types.get(&v);
        let callee = match kind {
            InstKind::Call { callee_var, .. } => {
                (self.cx).resolve_held_call(*callee_var, (self.shape, &self.types), val)
            }
            InstKind::MethodCall { recv, method, .. } => self.cx.resolve_method(val(*recv), method),
            _ => return,
        };
        if let Callee::Project(functions, _) = callee {
            let recorded = |function: &FuncKey| {
                (self.sites[sites..]
                    .iter()
                    .flat_map(CallSite::project_callees))
                .any(|bound| bound.callee == *function)
            };
            self.calls_beyond_sites |= !functions.iter().all(recorded);
        }
    }

    /// The value a contract declares shared that the call of the library function `name` returns
    /// (`producers`), and the change of one it announces (`invalidators`).
    pub(super) fn shared_library_values(&mut self, name: &str, call: &Call<'_>) {
        let Some(c) = self.contracts else {
            return;
        };
        if let Some(dst) = call.dst.filter(|d| self.may_return(*d))
            && let Some(produced) = c.readonly_producer(name, name)
        {
            self.seed_protected(dst, name.to_owned(), produced, call.span);
        }
        self.announce(c.invalidator_of(name, name), None);
    }

    /// What the call instruction `kind` calls (`Unresolved` for any other instruction).
    pub(super) fn callee_of(&self, kind: &InstKind) -> Callee {
        match kind {
            InstKind::Call { callee_var, .. } => {
                self.cx.resolve_call(callee_var.and_then(|v| self.val(v)))
            }
            InstKind::MethodCall { recv, method, .. } => self.method_callee(*recv, method),
            _ => Callee::Unresolved,
        }
    }

    /// What `recv.method(...)` calls ([`TypeCtx::resolve_method_of`]).
    pub(super) fn method_callee(&self, recv: VarId, method: &str) -> Callee {
        self.cx
            .resolve_method_of(self.val(recv), self.inferred.ty(recv), method)
    }

    /// `MUT202` derivations of a call's result from its receiver and from its first argument
    /// (copies and element views; see [`readonly::call_derivation`]).
    pub(super) fn derivations(&self, kind: &InstKind) -> Vec<(VarId, Derivation)> {
        let (recv, method, args, kwargs, callee) = match kind {
            InstKind::Call {
                callee_var,
                args,
                kwargs,
                ..
            } => (
                None,
                None,
                args,
                kwargs,
                self.cx.resolve_call(callee_var.and_then(|v| self.val(v))),
            ),
            InstKind::MethodCall {
                recv,
                method,
                args,
                kwargs,
                ..
            } => (
                Some(*recv),
                Some(method.as_str()),
                args,
                kwargs,
                self.method_callee(*recv, method),
            ),
            _ => return Vec::new(),
        };
        let deep =
            readonly::deep_copy_requested(kwargs, |v| self.shape.bool_const(v) == Some(true));
        let own_items = args.len() > 1 || !kwargs.is_empty();
        let mut out = Vec::new();
        if let Some(r) = recv
            && let Some(d) = readonly::call_derivation(method, &callee, self.cx.kb, deep, own_items)
        {
            out.push((r, d));
        }
        if let Some((a, own_items)) = readonly::first_operand(&callee, args, kwargs)
            && let Some(d) = readonly::call_derivation(None, &callee, self.cx.kb, deep, own_items)
        {
            out.push((a, d));
        }
        out
    }
}
