//! Who runs the callees of a call site, and on which thread.

use crate::ExecEffectKind;
use serde::{Deserialize, Serialize};

/// How an API runs a callable it is handed ([`CallSite::runner`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Runner {
    /// Called directly, on the caller's thread.
    #[default]
    Caller,
    /// On a worker thread: an offloading API's callable (`asyncio.to_thread(f, x)`,
    /// `ex.submit(f, x)`, once per item with [`CallSite::per_item`]: `ex.map(f, xs)`), a function
    /// decorated with `@sync_to_async`. Everything it does happens, but its blocking effects
    /// never block the caller's thread.
    Worker,
    /// On the caller's thread with a synchronous facade over an async database connection
    /// (SQLAlchemy's `AsyncSession.run_sync(f)`, Layer 2 `sync_facade_arg`): its database I/O
    /// through the facade is awaited for it; its other blocking calls block.
    SyncFacade,
    /// On the caller's thread, once per item of what a builtin iterates (`map(f, xs)`,
    /// `sorted(xs, key=f)`: [`CallSite::per_item`]). Its arguments are no values of the caller.
    PerItem,
    /// On the caller's thread, by a project callee it is handed to, through the parameter that
    /// callee calls (`each(xs, visit)` calling `visit`). The callee's facts of that parameter say
    /// on which paths ([`CallSite::handed_by`]); how often is not modeled. A callee run on a
    /// worker runs it there (`Runner::Worker`).
    Helper,
    /// By pydantic, which validates the input of a model (`User(email=...)`): no code calls it.
    Validation { on_worker: bool },
}

impl Runner {
    /// Whether the callees run on a worker thread or in another process.
    pub fn on_worker(self) -> bool {
        matches!(
            self,
            Runner::Worker | Runner::Validation { on_worker: true }
        )
    }

    /// Whether the callees run at the call, on the caller's thread.
    pub(crate) fn runs_here(self) -> bool {
        matches!(
            self,
            Runner::Caller | Runner::Validation { on_worker: false }
        )
    }

    /// The runner of the same callees when a worker makes the call.
    pub(crate) fn moved_to_worker(self) -> Self {
        match self {
            Runner::Validation { .. } => Runner::Validation { on_worker: true },
            _ => Runner::Worker,
        }
    }

    /// Whether pydantic runs the callees as the validators of a model.
    pub fn validates(self) -> bool {
        matches!(self, Runner::Validation { .. })
    }

    /// Execution effects that stay on the thread running the call.
    pub(crate) fn hides(self, e: ExecEffectKind) -> bool {
        match self {
            Runner::SyncFacade => e == ExecEffectKind::BlockingDb,
            _ => self.on_worker() && (e.blocks() || e == ExecEffectKind::Checkpoint),
        }
    }
}
