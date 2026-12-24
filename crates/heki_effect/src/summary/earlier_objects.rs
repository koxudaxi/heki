//! The changes of objects that were there before the call and that no global of the body holds
//! ([`EarlierChange`]): an object another function keeps and returned here, and the class object
//! of a class.

use super::{Call, Extractor, reached_through};
use crate::outside_facts::{ChangedBy, EarlierChange, EarlierObject};
use crate::resolver::Val;
use heki_ast::Span;
use heki_ir::walk::{Answer, KeySet};
use heki_ir::{InstKind, VarId};

impl Extractor<'_> {
    /// The objects the object `var` holds is reached from that may be older than the call: none
    /// past the function's budget.
    fn earlier_objects(&self, var: VarId) -> Vec<EarlierObject> {
        if let Some(class) = self.class_object(var) {
            return vec![EarlierObject::Class(class)];
        }
        let own = |v: VarId| {
            let mut calls = KeySet::new();
            if let Some(inst) = self.shape.inst(v)
                && matches!(
                    inst.kind,
                    InstKind::Call { .. } | InstKind::MethodCall { .. }
                )
                && reached_through(&inst.kind).is_none()
            {
                calls.insert(inst.span);
            }
            calls
        };
        let sources = |v: VarId, out: &mut Vec<VarId>| self.root_sources(v, |s| out.push(s));
        match self.returned_by.ask(&self.walk_budget, var, own, sources) {
            Answer::Known(calls) => (calls.iter().copied())
                .map(EarlierObject::Returned)
                .collect(),
            Answer::Open => Vec::new(),
        }
    }

    /// The project class whose class object `var` holds, one a call of the function does not
    /// make, unless a global names it: that change is the global's.
    fn class_object(&self, var: VarId) -> Option<String> {
        let Some(Val::Class(class)) = self.val(var).map(Val::closed) else {
            return None;
        };
        let lasting = self.cx.project.is_project_class(class) && !class.contains("<locals>");
        (lasting && !self.reach_of(var).globals).then(|| class.clone())
    }

    /// Record the change of the object `var` holds, at `span`.
    pub(super) fn note_earlier_change(&mut self, var: VarId, span: Span) {
        if self.opt_in.earlier_objects {
            let by = ChangedBy::Body(span);
            let found = self.earlier_objects(var).into_iter();
            let mut changes = found.map(|object| EarlierChange { object, by }).peekable();
            if changes.peek().is_some() {
                self.summary.shared_state_mut().earlier.extend(changes);
            }
        }
    }

    /// The objects `call` hands its project callee `callee` (its index), which that callee may
    /// change: the receiver `recv` (parameter 0) and the arguments `bound`.
    pub(super) fn earlier_handed(
        &self,
        call: &Call<'_>,
        callee: usize,
        recv: Option<VarId>,
        bound: &[(u8, VarId)],
    ) -> Vec<EarlierChange> {
        let mut out = Vec::new();
        if !self.opt_in.earlier_objects {
            return out;
        }
        for (param, var) in recv
            .map(|r| (0, r))
            .into_iter()
            .chain(bound.iter().copied())
        {
            let by = ChangedBy::Callee {
                site: call.span,
                callee,
                param,
            };
            let found = self.earlier_objects(var).into_iter();
            out.extend(found.map(|object| EarlierChange { object, by }));
        }
        out
    }
}
