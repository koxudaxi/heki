//! What each transfer of an inference read, so that a pass over a loop runs again only the
//! transfers whose operands changed since they ran.

use heki_ir::VarId;
use std::cell::{Cell, RefCell};

/// The reads of the transfers of one function's inference, each kept under the variable the
/// transfer defines.
#[derive(Default)]
pub(super) struct Reads {
    /// Whether the transfers are noted: another pass reads them.
    noting: bool,
    /// How many times a fact changed so far.
    clock: u32,
    /// By variable, the clock once its fact last changed.
    changed_at: Vec<u32>,
    /// The variables the running transfer read.
    running: RefCell<Vec<VarId>>,
    /// The running transfer read what the facts of variables do not tell: it runs in each pass.
    unnoted: Cell<bool>,
    /// By variable, the last transfer defining it.
    last: Vec<Option<Transfer>>,
    /// The variables the transfers of `last` read, one transfer after another.
    vars: Vec<VarId>,
}

/// A transfer that gives the fact its variable holds.
#[derive(Clone, Copy)]
struct Transfer {
    /// The clock when it ran.
    ran_at: u32,
    /// Its variables in [`Reads::vars`].
    from: usize,
    to: usize,
}

impl Reads {
    /// The reads of a function with `vars` variables, whose loops take more than one pass.
    pub(super) fn of_loops(vars: usize) -> Self {
        Self {
            noting: true,
            changed_at: vec![0; vars],
            last: vec![None; vars],
            ..Self::default()
        }
    }

    /// The transfer defining `var` starts: what it gave before counts no longer.
    pub(super) fn start(&mut self, var: VarId) {
        self.running.get_mut().clear();
        self.unnoted.set(false);
        if let Some(last) = self.last.get_mut(var.0 as usize) {
            *last = None;
        }
    }

    /// The running transfer reads the fact of `var`.
    pub(super) fn read(&self, var: VarId) {
        if self.noting {
            self.running.borrow_mut().push(var);
        }
    }

    /// The running transfer reads or changes something else a pass may change: a closure cell,
    /// the items of a display, a lambda's body.
    pub(super) fn read_unnoted(&self) {
        self.unnoted.set(true);
    }

    /// The running transfer gave the fact `var` holds.
    pub(super) fn gave(&mut self, var: VarId) {
        if self.noting && !self.unnoted.get() {
            let from = self.vars.len();
            self.vars.append(self.running.get_mut());
            self.last[var.0 as usize] = Some(Transfer {
                ran_at: self.clock,
                from,
                to: self.vars.len(),
            });
        }
    }

    /// The fact of `var` changed.
    pub(super) fn changed(&mut self, var: VarId) {
        if self.noting {
            self.clock += 1;
            self.changed_at[var.0 as usize] = self.clock;
        }
    }

    /// Whether the transfer defining `var` gives what it gave when it last ran: no fact it read
    /// changed since.
    pub(super) fn stand(&self, var: VarId) -> bool {
        (self.last.get(var.0 as usize).copied().flatten()).is_some_and(|last| {
            (self.vars[last.from..last.to].iter())
                .all(|v| self.changed_at[v.0 as usize] <= last.ran_at)
        })
    }
}
