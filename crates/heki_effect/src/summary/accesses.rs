//! What reading, assigning or deleting an attribute runs that heki follows into no function
//! ([`crate::resolver::TypeCtx::run_by`]), noted for an effect boundary as a call it cannot judge.

use super::Extractor;
use crate::FuncKey;
use crate::blind_spots::{Blind, BlindCall};
use crate::resolver::accessors::AttrAccess;
use heki_ast::Span;
use heki_ir::VarId;
use std::sync::Arc;

impl Extractor<'_> {
    /// Note the access of `attr` on the object `obj` holds, at `span` in the current block, when
    /// it may run such code.
    pub(super) fn note_access(&mut self, obj: VarId, attr: &str, access: AttrAccess, span: Span) {
        if self.opt_in.callbacks
            && let Some(runs) = self.cx.run_by(self.val(obj), attr, access)
        {
            let i = self.blind.len();
            self.note_runs(attr, runs, span);
            if let Some(noted) = self.blind.get_mut(i) {
                noted.never_read = access != AttrAccess::Read;
                if let Some(query) = self.ask(obj, None) {
                    self.pending_receivers.push((i, query));
                }
            }
        }
    }

    /// Note that looking `attr` up at `span` in the current block runs one of `runs`, which no
    /// call follows.
    pub(super) fn note_runs(&mut self, attr: &str, runs: Arc<[FuncKey]>, span: Span) {
        if !self.opt_in.blind_spots {
            return;
        }
        self.blind.push(BlindCall {
            span,
            loop_depth: self.shape.loop_depth(self.pos.0),
            is_awaited: false,
            never_read: false,
            on_worker: false,
            blind: Blind::Access {
                attr: attr.to_owned(),
                runs,
            },
            params: 0,
            receiver_params: 0,
            member_receiver: None,
        });
    }
}
