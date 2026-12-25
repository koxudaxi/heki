//! The calls a call makes that the code does not write there: of the callables the catalog says
//! a library function runs (`[[invokes]]`). They are kept beside the other calls, for the rules
//! that follow them ([`Extractor::apart`]).

use super::keywords::KwArg;
use super::later_runs::Kept;
use super::{Bindings, Call, Extractor};
use crate::resolver::{Callee, FunctionDecl, Val};
use heki_ir::VarId;
use heki_kb::{InvokedValue, OffloadsTo, StubLayers};

impl<'a> Extractor<'a> {
    /// The callables the library call `call` of `symbol` runs, now or later. One it runs per
    /// item of what it iterates or on a worker is another site's ([`super::Handing::Api`]).
    pub(super) fn kept_callables(&self, symbol: &str, call: &Call<'_>) -> Vec<Kept> {
        let (args, star) = (call.args, call.star_from);
        if !self.opt_in.callbacks
            || super::offloaded_callable(self.cx.kb, symbol, args, star).is_some()
            || crate::consumption::per_item_callable(symbol, args, call.kwargs, star).is_some()
        {
            return Vec::new();
        }
        let is_known = |v| {
            let callee = self.callable_callee(v).0;
            self.val(v).is_some() || !matches!(callee, Callee::Unresolved)
        };
        let called = (self.values_called(symbol, call).into_iter())
            .filter(|(row, value)| !row.text || is_known(*value))
            .map(|(row, value)| {
                let kept = Kept::new((row.arg, value), call, row.hands_on);
                Kept {
                    known: row.own || kept.known,
                    awaited: row.awaits,
                    party: row.on_thread.then_some(OffloadsTo::Thread),
                    ..kept
                }
            });
        (self.kept_callable(symbol, call).into_iter())
            .chain(called)
            .collect()
    }

    /// The parameters of `decl` without a default that `call` leaves out, when the library makes it
    /// (its positions bind from `offset` on): the library passes them objects of its own, like the
    /// dict of an `object_hook`. A call in the code that leaves one out is of another function.
    pub(super) fn left_to_the_library(
        &self,
        passing: &Bindings<'_>,
        (call, decl, offset): (&Call<'_>, &FunctionDecl, usize),
    ) -> impl Iterator<Item = u8> {
        let known = self.beside && !passing.unpacks && call.per_item.is_none();
        let required = decl.required_positional;
        let left = u8::try_from(offset + passing.slots.len()).unwrap_or(required)..required;
        left.filter(move |p| known && (passing.keywords.iter()).all(|k| k.2 != Some((*p).into())))
    }

    /// The arguments but `None` that the library call `call` of `symbol` calls, each with the
    /// catalog's row that says so.
    fn values_called(&self, symbol: &str, call: &Call<'_>) -> Vec<(&'a InvokedValue, VarId)> {
        let kb = self.cx.kb;
        let rows: Vec<_> = (kb.runs_of(symbol).into_iter())
            .flat_map(|row| row.values.iter().filter(|v| v.calls))
            .collect();
        // A method read off its class takes the receiver first, which no position counts.
        let of_class = |v| match self.val(v) {
            Some(Val::Ref(class) | Val::Class(class)) => kb.stubs().class_mro(class).is_some(),
            _ => false,
        };
        if rows.is_empty() || call.recv_var.is_some_and(of_class) {
            return Vec::new();
        }
        let unpacks = call.kwargs.iter().any(|(name, _)| name.is_none());
        let mapped = unpacks.then(|| self.passed_keywords(call).named);
        let by_mapping = |name: &str| match mapped.iter().flatten().find(|(k, _)| k == name)?.1 {
            KwArg::Var(v) => Some(v),
            KwArg::Held(_) => None,
        };
        let passed = |arg, name: Option<&str>| {
            let value = (call.passed().var((arg, name))).or_else(|| by_mapping(name?));
            value.filter(|v| !crate::guarded::is_none(self.shape, *v))
        };
        (rows.into_iter())
            .filter(|row| row.holds_for(call.args.len()))
            .filter(|row| (row.unless.as_deref()).is_none_or(|k| passed(None, Some(k)).is_none()))
            .filter_map(|row| Some((row, passed(row.arg, row.param.as_deref())?)))
            .collect()
    }
}
