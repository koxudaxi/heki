//! What the calls of the library a function makes do besides where they are written: a library
//! function an API runs, and what the configuration declares of the function itself.

use super::{BLOCKING_EFFECTS, Call, Extractor, Passed, run_on_worker};
use crate::environment::{AccessKind, ExternalAccess};
use crate::{Runner, guards};
use heki_ir::{BlockId, VarId};
use heki_kb::{ExecEffectKind, OffloadsTo, ProcessStateWrite};
use std::collections::BTreeSet;
use std::sync::Arc;

/// Which code makes a call the catalog describes ([`Extractor::external_call`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum MadeBy {
    /// The instruction itself, whose targets are the call's.
    Instruction,
    /// An operation of the instruction (an iteration, a getter).
    Operation,
    /// An API the instruction calls, which runs the function it is handed
    /// (`asyncio.to_thread(requests.get, url)`, `map(os.remove, paths)`), or a statement awaiting
    /// a step of an asynchronous protocol that no rule but the categories reads.
    Api,
}

impl MadeBy {
    /// Whether the call's effect `e` counts for the function. Of what an API runs only what is
    /// done on any thread does: the rules on blocking calls and on loops judge the calls the
    /// code writes.
    pub(super) fn counts(self, e: ExecEffectKind) -> bool {
        self != Self::Api || e.is_category() || e.is_start()
    }
}

/// How an API runs the library function a call hands it.
pub(super) struct LibraryRun {
    pub at: BlockId,
    /// The object of a bound method.
    pub recv: Option<VarId>,
    /// Where the call's own arguments the function gets start; `None` when the API passes it
    /// others (the items of an iterable, a facade).
    pub passes: Option<usize>,
    /// It gets the call's keyword arguments too.
    pub keywords: bool,
    pub runner: Runner,
    pub worker: Option<OffloadsTo>,
}

impl Extractor<'_> {
    /// Who makes the call of a special method an `async` statement awaits (`__aenter__`), when a
    /// reader asks for one: the statement for the rules on checkpoints, an API otherwise, whose
    /// other effects no default rule reads.
    pub(super) fn awaited_protocol(&self) -> Option<MadeBy> {
        if self.opt_in.checkpoints {
            Some(MadeBy::Instruction)
        } else {
            self.opt_in.io.then_some(MadeBy::Api)
        }
    }

    /// [`ExternalAccess::reads_state`] of a call of `symbol` passing `passed`.
    pub(super) fn reads_state(&self, symbol: &str, passed: &Passed<'_>) -> bool {
        let write = self.cx.catalog(symbol).and_then(|e| e.process_state());
        let Some(ProcessStateWrite::Locale(slot)) = write else {
            return false;
        };
        let at = (slot.arg, slot.param.as_deref());
        crate::resolver::passed_var(passed.args, passed.kwargs, passed.star_from, at)
            .is_none_or(|v| crate::guarded::is_none(self.shape, v))
    }

    /// The call of the library's `symbol` by the API `call` hands it to.
    pub(super) fn handed_library_call(&mut self, symbol: &str, call: &Call<'_>, run: LibraryRun) {
        if self.contracts.is_some_and(|c| c.external_call(symbol))
            || self.keeps_environment(symbol, false)
        {
            let access = ExternalAccess::new(AccessKind::Call, symbol.to_owned(), call.span);
            self.external.push(access);
        }
        // What the default rules read of a call (a write by name, a patch, a wait) is the
        // API's: only a call with an effect that counts is one of the function's.
        let entry = self.cx.catalog(symbol);
        let effects = (entry.into_iter()).flat_map(|e| {
            (e.effects.iter()).chain(e.cases.iter().flat_map(|c| c.effects.iter().flatten()))
        });
        if self.cx.kb.starts(symbol).is_none() && !effects.copied().any(|e| MadeBy::Api.counts(e)) {
            return;
        }
        let star_from = match run.passes {
            Some(first) => (call.star_from).map(|s| s.saturating_sub(first as u8)),
            None => Some(0),
        };
        let passed = Passed {
            recv: run.recv,
            ..Passed::written(
                run.passes.map_or(&[][..], |first| &call.args[first..]),
                if run.keywords { call.kwargs } else { &[] },
                star_from,
            )
        };
        let first = self.sites.len();
        self.external_call(
            (run.at, call.span),
            symbol.to_owned(),
            passed,
            false,
            MadeBy::Api,
            run.runner,
        );
        match run.worker {
            Some(target) => run_on_worker(&mut self.sites[first..], target, false),
            None => (self.sites[first..].iter_mut()).for_each(|s| s.runner = run.runner),
        }
    }

    /// A `[[tool.heki.ecosystem]]` entry naming the function declares what calling it does, as
    /// for an external function (the built-in catalog does not apply to project code): its
    /// `effects` run in the body, its `offloads_blocking_arg` (the receiver not counted) is a
    /// parameter the body offloads, and `excluded` / `async_safe` keep every effect / the
    /// blocking ones from its callers.
    pub(super) fn apply_declaration(&mut self) {
        let fqn = self.key.fqn();
        let Some(entry) = self.cx.kb.declared(&fqn) else {
            return;
        };
        let hidden: BTreeSet<ExecEffectKind> = if entry.excluded {
            let loop_sensitive = [
                ExecEffectKind::UnpooledClientAlloc,
                ExecEffectKind::DbQuery,
                ExecEffectKind::QuadraticRealloc,
            ];
            BLOCKING_EFFECTS
                .iter()
                .chain(&loop_sensitive)
                .chain(ExecEffectKind::CATEGORIES)
                .copied()
                .filter(|e| self.opt_in.keeps(*e))
                .collect()
        } else if entry.async_safe {
            BLOCKING_EFFECTS.iter().copied().collect()
        } else {
            BTreeSet::new()
        };
        for &e in entry.effects.iter().filter(|e| self.opt_in.keeps(**e)) {
            let had = !self.summary.direct_exec_effects.insert(e);
            guards::add_occurrence(
                &mut self.summary.exec_guards,
                e,
                had,
                &crate::EffectGuards::default(),
            );
            let chain = vec![Arc::new(self.hop(fqn.clone(), self.f.span))];
            self.summary.add_way(e, Vec::new(), false, chain, true);
        }
        if let Some(k) = entry.offloads_blocking_arg {
            let static_method = self
                .f
                .has_decorator(&["staticmethod"], heki_ast::Branches::Any);
            let bound_first = self.f.owner_class_qualname.is_some() && !static_method;
            let p = u32::from(k) + u32::from(bound_first);
            if p < 64 {
                self.summary.offloads_blocking_params |= 1u64 << p;
            }
        }
        self.summary.hide_exec_effects(&hidden);
        self.summary.declared_hidden = hidden;
    }
}
