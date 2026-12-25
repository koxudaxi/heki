//! The calls a statement makes of the methods of its value without the code writing them: those
//! of a loop, a `yield from`, an `await` and an `async with`, whose protocol is fixed. They are
//! kept beside the other calls, for the rules that follow them ([`Extractor::apart`]).

use super::{Call, Extractor};
use crate::resolver::{Callee, InstReach, Val};
use crate::types::HeldKeywords;
use heki_ast::Span;
use heki_ir::{BlockId, InstKind, VarId};

impl Extractor<'_> {
    /// The calls of methods of the project that `kind`, at `span` in the block `bb`, makes by its
    /// protocol, on each class its value may be of. Those with more candidates than heki follows
    /// are noted.
    pub(super) fn protocol_calls(
        &mut self,
        bb: BlockId,
        kind: &InstKind,
        span: Span,
    ) -> Vec<(Callee, Call<'static>)> {
        let (on, method, step) = match *kind {
            _ if !self.opt_in.callbacks => return Vec::new(),
            InstKind::MakeIter {
                iterable, is_async, ..
            } if is_async => (iterable, "__aiter__", Some("__anext__")),
            InstKind::MakeIter { iterable: on, .. }
            | InstKind::MakeGenExpr { outer_iter: on, .. }
            | InstKind::YieldFrom { value: on, .. } => (on, "__iter__", Some("__next__")),
            InstKind::Await { value, .. } => (value, "__await__", None),
            InstKind::EnterWith { mgr, is_async, .. } if is_async => (mgr, "__aenter__", None),
            InstKind::ExitWith { mgr, is_async } if is_async => (mgr, "__aexit__", None),
            _ => return Vec::new(),
        };
        let mut calls = Vec::new();
        for of in self.project_instances(self.val(on)) {
            let mut classes = of.instance_classes().iter();
            let has = !classes.all(|c| self.cx.project.lacks_member(c, method, self.cx.kb));
            // `iter()` of a class without `__iter__` calls `__getitem__`.
            let (method, step) = match method {
                "__iter__" if !has => ("__getitem__", None),
                _ => (method, step),
            };
            let callee = self.cx.resolve_method(Some(&of), method);
            if let Some(step) = step {
                let mut iterators = self.given_by(&callee);
                if iterators.is_empty() {
                    iterators.push(of.clone());
                }
                calls.extend(iterators.iter().map(|iterator| {
                    let itself = iterator.instance_classes() == of.instance_classes();
                    let call = self.unwritten_call(bb, itself.then_some(on), step, span);
                    (self.cx.resolve_method(Some(iterator), step), call)
                }));
            }
            calls.push((callee, self.unwritten_call(bb, Some(on), method, span)));
        }
        calls.retain(|(callee, call)| {
            if let Callee::TooMany(runs) = callee {
                let runs = runs.clone().unwrap_or_default();
                self.note_runs(call.method.unwrap_or_default(), runs, span);
            }
            matches!(callee, Callee::Project(..))
        });
        self.noted(bb, calls)
    }

    /// The instances of one class of the project each that `val` may be.
    pub(super) fn project_instances(&self, val: Option<&Val>) -> Vec<Val> {
        let Some(val) = val.map(Val::closed) else {
            return Vec::new();
        };
        let classes = val.instance_classes().iter();
        (classes.filter(|c| self.cx.project.is_project_class(c)))
            .map(|c| match val {
                Val::Inst(..) => val.clone(),
                _ => Val::Inst(c.clone(), InstReach::ANY_SUBCLASS.clone()),
            })
            .collect()
    }

    /// [`Self::project_instances`] of what the methods `callee` return.
    fn given_by(&self, callee: &Callee) -> Vec<Val> {
        let Callee::Project(found, binds) = callee else {
            return Vec::new();
        };
        let result = |f| (self.cx).callee_result(&Callee::Project(vec![f], *binds), |_, _| None);
        let given = found.iter().cloned().filter_map(|f| result(f)?.val());
        given
            .flat_map(|v| self.project_instances(Some(&v)))
            .collect()
    }

    /// The call of `method` that the code at `span` in the block `bb` makes on what `on` holds,
    /// or on an object it does not name, without writing it.
    pub(super) fn unwritten_call<'m>(
        &self,
        bb: BlockId,
        on: Option<VarId>,
        method: &'m str,
        span: Span,
    ) -> Call<'m> {
        let (recv, recv_is_self) = on.map_or_else(Default::default, |on| self.receiver(on, bb));
        Call {
            dst: None,
            value: None,
            recv: Some(recv),
            recv_var: on,
            args: &[],
            kwargs: &[],
            // Python passes these the exception and the index.
            star_from: matches!(method, "__aexit__" | "__getitem__").then_some(0),
            args_at: None,
            is_awaited: matches!(method, "__aenter__" | "__aexit__" | "__anext__" | "aclose"),
            recv_is_self,
            constructs: None,
            per_item: None,
            held: HeldKeywords::NONE,
            span,
            member: None,
            method: Some(method),
        }
    }

    /// `calls`, which the code in the block `bb` makes without writing them, noted where heki
    /// does not know what they run.
    pub(super) fn noted<'c>(
        &mut self,
        bb: BlockId,
        calls: impl IntoIterator<Item = (Callee, Call<'c>)>,
    ) -> Vec<(Callee, Call<'c>)> {
        let calls: Vec<_> = calls.into_iter().collect();
        let blind_spots = self.opt_in.blind_spots;
        for (callee, call) in calls.iter().filter(|_| blind_spots) {
            self.note_blind(bb, call.method.unwrap_or_default(), callee, call, None);
        }
        calls
    }
}
