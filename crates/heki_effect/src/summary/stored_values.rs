//! The value the instance stores when a `cached_property` is read ([`KeptFacts::stored_value`]).

use crate::resolver::{TypeCtx, Val};
use crate::{EffectSummary, KeptFacts};
use heki_ast::Span;
use heki_ir::walk::Answer;
use heki_ir::{FunctionKind, IrFunction, Must, Paths, Progress, VarId};
use rustc_hash::FxHashMap;

/// Whether the body never returns normally: it always raises, or never ends.
pub(super) fn never_returns(paths: &Paths<'_, '_>, f: &IrFunction) -> bool {
    f.blocks.first().is_some_and(|entry| {
        let returns = paths.on_every_return((entry.id, 0), Progress::Called);
        returns == Answer::Known(Must::NeverCompletes)
    })
}

/// Keep where `f` is defined when reading the `cached_property` it is the getter of stores a
/// value: not when an override replaces an abstract one, no name is bound to it at run time
/// (`runs`), or its body gives no value. An `async def` or a generator function gives its
/// coroutine or generator before the body runs.
pub(super) fn keep_stored_value(
    cx: &TypeCtx<'_>,
    (f, runs): (&IrFunction, bool),
    types: &FxHashMap<VarId, Val>,
    s: &mut EffectSummary,
) {
    let owner = "heki_effect::summary::keep_stored_value";
    let gives_value = || {
        f.kind != FunctionKind::Sync
            || !crate::with_paths(cx, f, types, owner, |paths, _| never_returns(paths, f))
    };
    if runs && s.is_cached_property && !s.is_abstract() && gives_value() {
        s.kept_mut().stored_value = Some(f.span);
    }
}

impl KeptFacts {
    /// The facts with every position zeroed.
    pub(crate) fn without_locations(mut self: Box<Self>) -> Box<Self> {
        self.stored_value = self.stored_value.map(|_| Span { start: 0, end: 0 });
        self
    }
}
