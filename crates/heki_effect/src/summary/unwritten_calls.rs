//! The calls a call makes that the code does not write there: of the callables and the methods
//! the catalog says a library function runs (`[[invokes]]`). They are kept beside the other calls,
//! for the rules that follow them ([`Extractor::apart`]).

use super::later_runs::Kept;
use super::{Bindings, Call, Extractor};
use crate::resolver::{Callee, FunctionDecl};
use heki_ir::{BlockId, VarId};
use heki_kb::InvokedValue;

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
        let called = (self.values_run(symbol, call).into_iter())
            .filter(|(row, value)| row.calls && (!row.text || is_known(*value)))
            .map(|(row, value)| {
                let kept = Kept::new((row.arg, value), call, row.hands_on);
                let (awaited, known) = (row.awaits, row.own || kept.known);
                Kept {
                    awaited,
                    known,
                    ..kept
                }
            });
        (self.kept_callable(symbol, call).into_iter())
            .chain(called)
            .collect()
    }

    /// The parameters of `decl` without a default that `call` leaves out, when the library makes it
    /// (its positions bind from `offset` on): the library passes them objects of its own, like the
    /// memo of `__deepcopy__`. A call in the code that leaves one out is one of another function.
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

    /// The arguments but `None` that the library call `call` of `symbol` runs something of, each
    /// with the catalog's row that says what. A complete row bounds the special methods a call
    /// may run, and says of a callable alone that the call does run it.
    fn values_run(&self, symbol: &str, call: &Call<'_>) -> Vec<(&'a InvokedValue, VarId)> {
        let rows = self.cx.kb.runs_of(symbol).into_iter();
        rows.flat_map(|row| row.values.iter().filter(|v| row.partial || v.calls))
            .filter(|v| v.holds_for(call.args.len()))
            .filter_map(|v| Some((v, call.passed().var((v.arg, v.param.as_deref()))?)))
            .filter(|(_, value)| !crate::guarded::is_none(self.shape, *value))
            .collect()
    }

    /// The calls the call of `callee` in block `bb` makes beside the one it writes.
    pub(super) fn calls_beside<'c>(
        &self,
        bb: BlockId,
        callee: &Callee,
        call: &Call<'c>,
    ) -> Vec<(Callee, Call<'c>)>
    where
        'a: 'c,
    {
        if !self.opt_in.callbacks {
            return Vec::new();
        }
        let class = call.constructs.as_deref();
        let mut calls = class.map_or_else(Vec::new, |class| self.calls_of_new(class, call));
        if let Callee::External(symbol) = callee {
            self.methods_run(bb, symbol, call, &mut calls);
        }
        calls
    }

    /// Adds the calls of the methods the library call `call` of `symbol` runs on the values it is
    /// handed. A special method of a value heki does not know is no call: most have none.
    fn methods_run<'c>(
        &self,
        bb: BlockId,
        symbol: &str,
        call: &Call<'_>,
        calls: &mut Vec<(Callee, Call<'c>)>,
    ) where
        'a: 'c,
    {
        for (row, on) in self.values_run(symbol, call) {
            for method in &row.methods {
                if !method.starts_with("__") {
                    let run = self.unwritten_call(bb, Some(on), method, call.span);
                    calls.push((self.cx.resolve_method(self.val(on), method), run));
                    continue;
                }
                // The library makes another instance of the class to initialize.
                let of_new = matches!(&**method, "__init__" | "__post_init__");
                let run = Call {
                    // The memo of a deep copy is the library's own object.
                    star_from: (method != "__deepcopy__").then_some(0),
                    ..self.unwritten_call(bb, (!of_new).then_some(on), method, call.span)
                };
                for value in self.project_instances(self.val(on)) {
                    let callee = self.cx.resolve_method(Some(&value), method);
                    if matches!(callee, Callee::Project(..)) {
                        let made = value.instance_classes().first().filter(|_| of_new);
                        let constructs = made.cloned();
                        let run = run.clone();
                        calls.push((callee, Call { constructs, ..run }));
                    }
                }
            }
        }
    }
}
