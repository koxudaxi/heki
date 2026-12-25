//! The calls a call makes that the code does not write there: of the callables the catalog says
//! a library function runs (`[[invokes]]`), and of the default factories that building an instance
//! runs. They are kept beside the other calls, for the rules that follow them
//! ([`Extractor::apart`]).

use super::later_runs::Kept;
use super::{Bindings, Call, Extractor};
use crate::resolver::{Callee, FunctionDecl, Val};
use heki_ir::{BlockId, VarId};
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
        let is_known = |v| self.val(v).is_some() || self.partial(v).is_some() || self.resolves(v);
        let called = (self.values_called(symbol, call).into_iter())
            .filter(|(row, value)| !row.text || is_known(*value))
            .map(|(row, value)| {
                let mut kept = Kept::new((row.arg, value), call, row.hands_on);
                // An API that takes the callable by keyword too keeps the keywords.
                kept.kwargs.retain(|_| row.param.is_none());
                Kept {
                    star_from: kept.star_from.filter(|_| !row.own),
                    awaited: row.awaits,
                    party: row.on_thread.then_some(OffloadsTo::Thread),
                    unstarted: (self.cx.kb.runs_of(symbol).iter()).any(|row| row.lazy),
                    ..kept
                }
            });
        (self.kept_callable(symbol, call).into_iter())
            .chain(called)
            .collect()
    }

    /// Whether heki resolves what calling `var` calls.
    fn resolves(&self, var: VarId) -> bool {
        !matches!(self.callable_callee(var).0, Callee::Unresolved)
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
        let by_mapping = |name: &str| {
            let (_, value) = mapped.iter().flatten().find(|(k, _)| k == name)?;
            value.var()
        };
        let passed = |arg, name: Option<&str>| {
            let value = (call.passed().var((arg, name))).or_else(|| by_mapping(name?));
            value.filter(|v| !crate::guarded::is_none(self.shape, *v))
        };
        // A parameter or a branch may be `None`, which replaces nothing.
        let written = |v: &VarId| self.shape.inst(self.shape.copy_root(*v)).is_some();
        let replaces = |k| passed(None, Some(k)).is_some_and(|v| written(&v) && self.resolves(v));
        (rows.into_iter())
            .filter(|row| row.holds_for(call.args.len()))
            .filter(|row| !row.unless.as_deref().is_some_and(replaces))
            .filter_map(|row| Some((row, passed(row.arg, row.param.as_deref())?)))
            .collect()
    }

    /// The calls that the call `call` of the class `class` makes besides its `__init__`:
    /// [`Self::calls_of_new`], and those of the default factories of the fields it leaves out.
    /// Of a library function only one of the catalog is followed.
    pub(super) fn calls_to_build<'c>(
        &self,
        bb: BlockId,
        class: &str,
        call: &Call<'c>,
    ) -> Vec<(Callee, Call<'c>)> {
        let mut calls = self.calls_of_new(class, call);
        let project = self.cx.project;
        // A `partial` of the class held elsewhere passes arguments the call does not show.
        let named = call.value.is_none_or(|v| self.class_called(v).is_some());
        let unpacks = call.star_from.is_some() || call.kwargs.iter().any(|(k, _)| k.is_none());
        if !self.opt_in.callbacks || call.method == Some("__new__") || unpacks || !named {
            return calls;
        }
        let keywords = call.kwargs.iter().filter_map(|(name, _)| name.as_deref());
        for factory in project.factories_run(class, call.args.len(), &keywords.collect()) {
            let factory = Val::Ref(factory.to_owned());
            let callee = self.cx.resolve_call(Some(&factory));
            let built = factory.class_object(project);
            let run = Call {
                recv: None,
                constructs: built.map(str::to_owned),
                method: None,
                ..self.unwritten_call(bb, None, "", call.span)
            };
            if let Some(class) = built {
                calls.extend(self.calls_of_new(class, &run));
            }
            let known = match &callee {
                Callee::External(symbol) => self.cx.catalog(symbol).is_some(),
                Callee::Unresolved => built.is_some(),
                _ => true,
            };
            calls.extend(known.then_some((callee, run)));
        }
        calls
    }
}
