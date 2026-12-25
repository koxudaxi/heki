//! What the calls of the library a function makes do, written in it or made by an API it hands
//! the library's function to, and what the configuration declares of the function itself.

use super::later_runs::Kept;
use super::object_steps::ObjectAt;
use super::{BLOCKING_EFFECTS, Call, Extractor, Passed, container_mutator};
use crate::environment::{self, AccessKind, ExternalAccess};
use crate::resolver::{BoundArg, Callee};
use crate::{Runner, guards};
use heki_ast::Span;
use heki_ir::small::SmallSet;
use heki_ir::{BlockId, VarId};
use heki_kb::{EcosystemEntry, EnvironmentAccess, ExecEffectKind, OffloadsTo, ProcessStateWrite};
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

/// How a call of a library function is made.
#[derive(Debug, Clone, Copy)]
pub(super) struct LibraryCall {
    pub at: (BlockId, Span),
    pub by: MadeBy,
    pub runner: Runner,
    /// Where the worker an API runs the function on is.
    pub worker: Option<OffloadsTo>,
    pub is_awaited: bool,
    /// Nothing runs the coroutine the call returns ([`Extractor::never_runs`]).
    pub never_runs: bool,
}

impl LibraryCall {
    pub fn directly(at: (BlockId, Span), by: MadeBy, is_awaited: bool) -> Self {
        Self {
            at,
            by,
            runner: Runner::Caller,
            worker: None,
            is_awaited,
            never_runs: false,
        }
    }
}

/// The keywords an API passes on to the callable it is handed, and from which argument on heki does
/// not see what it passes: the call's arguments past the callable, from position `after`, and maybe
/// its keywords, what a library keeps for a later call, or values heki does not see (items, a
/// facade).
pub(super) fn passed_on<'c>(
    call: &Call<'c>,
    kept: Option<&'c Kept>,
    worker: Option<&EcosystemEntry>,
    after: Option<usize>,
) -> (&'c [(Option<String>, VarId)], Option<u8>) {
    if let Some(kept) = kept {
        return (&kept.kwargs, (!kept.known).then_some(0));
    }
    let forwards = (worker.and_then(|e| e.result_of)).is_some_and(|r| r.keywords);
    let star_from = match after {
        Some(after) => call.star_from.map(|s| s.saturating_sub(after as u8)),
        None => Some(0),
    };
    (if forwards { call.kwargs } else { &[] }, star_from)
}

impl Extractor<'_> {
    /// Who makes the call of a special method an `async` statement awaits (`__aenter__`), when a
    /// reader asks for one: the statement for the rules on checkpoints, an API otherwise, whose
    /// other effects no default rule reads.
    pub(super) fn awaited_protocol(&self) -> Option<MadeBy> {
        if self.opt_in.checkpoints {
            Some(MadeBy::Instruction)
        } else {
            self.opt_in.callbacks.then_some(MadeBy::Api)
        }
    }

    /// What a call of the library's `symbol` passing `passed` does for the function, whether the
    /// code writes the call or hands `symbol` to an API that makes it.
    pub(super) fn library_call(&mut self, symbol: &str, passed: Passed<'_>, made: LibraryCall) {
        let (bb, span) = made.at;
        let name = self.cx.kb.library_name(symbol);
        if self.contracts.is_some_and(|c| c.external_call(&name))
            || self.keeps_environment(symbol, false)
        {
            let entry = self.cx.catalog(symbol);
            let imports = entry.and_then(|e| e.environment_access())
                == Some(EnvironmentAccess::Import)
                && !environment::guarded_against_import_errors(self.shape, bb)
                && self.imports_project_module(&passed);
            // A process has its own copy of the state.
            let leaves_state =
                made.worker == Some(OffloadsTo::Process) || self.passes_no_locale(entry, &passed);
            self.external.push(ExternalAccess {
                imports_project_module: imports,
                leaves_state,
                ..ExternalAccess::new(AccessKind::Call, name.into_owned(), span)
            });
        }
        if made.by != MadeBy::Api || self.opt_in.callbacks {
            self.external_call(symbol.to_owned(), passed, made);
        }
    }

    /// The call of the `close` of what the call of `callee` in block `bb` is given, which
    /// `with closing(thing):` runs at its end, for the rules that follow the calls the code does
    /// not write ([`Self::apart`]).
    pub(super) fn call_of_close(
        &self,
        bb: BlockId,
        callee: &Callee,
        call: &Call<'_>,
    ) -> Option<(Callee, Call<'static>)> {
        let method = match callee {
            _ if !self.opt_in.callbacks => return None,
            Callee::External(symbol) if symbol == "contextlib.closing" => "close",
            Callee::External(symbol) if symbol == "contextlib.aclosing" => "aclose",
            _ => return None,
        };
        let thing = call.passed().var((Some(0), Some("thing")))?;
        let callee = self.cx.resolve_method(self.val(thing), method);
        Some((
            callee,
            self.unwritten_call(bb, Some(thing), method, call.span),
        ))
    }

    /// Whether the call of `entry` passing `passed` sets no locale: `locale.setlocale(category)`
    /// reads it.
    fn passes_no_locale(&self, entry: Option<&EcosystemEntry>, passed: &Passed<'_>) -> bool {
        let Some(ProcessStateWrite::Locale(slot)) = entry.and_then(|e| e.process_state()) else {
            return false;
        };
        match passed.bound((slot.arg, slot.param.as_deref())) {
            BoundArg::Var(v) => crate::guarded::is_none(self.shape, v),
            bound => bound == BoundArg::Unbound,
        }
    }

    /// The change at `span` of the object whose bound method, a container's that changes it in
    /// place (`LOG.append`), `callable` holds, for a reader of every change
    /// ([`crate::OptInFacts::outer_state`]).
    pub(super) fn change_receiver(&mut self, callable: VarId, span: Span) {
        if self.opt_in.outer_state
            && let Some((recv, method)) = self.bound_method(callable)
            && container_mutator(&method)
        {
            // No fact of the parameters holds this change.
            (self.outer_changes).push((ObjectAt::by(recv).outer(), None, span));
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
        let hidden: SmallSet<ExecEffectKind> = if entry.excluded {
            let loop_sensitive = [
                ExecEffectKind::UnpooledClientAlloc,
                ExecEffectKind::DbQuery,
                ExecEffectKind::QuadraticRealloc,
            ];
            BLOCKING_EFFECTS
                .iter()
                .chain(&loop_sensitive)
                .chain(ExecEffectKind::CATEGORIES)
                .chain(ExecEffectKind::STARTS)
                .copied()
                .filter(|e| self.opt_in.keeps(*e))
                .collect()
        } else if entry.async_safe {
            BLOCKING_EFFECTS.iter().copied().collect()
        } else {
            SmallSet::new()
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
