//! What the blocking calls of the catalog wait for.

use serde::{Deserialize, Serialize};

/// What a blocking call waits for ([`crate::ExecEffectKind::wait_kind`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WaitKind {
    /// Input or output the call performs: the network, a database, a child process, a sleep,
    /// the file system. The call waits whatever other threads do.
    Io,
    /// Another thread's progress (`blocking_sync`: a lock, an event, a condition, a barrier, a
    /// thread, a queue, a future). The call returns at once when that thread has already done
    /// its part, which is state at run time.
    Thread,
}

/// The object a call waits on until it is done ([`crate::EcosystemEntry::waits_until_done`]),
/// and with it what shows that it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WaitedOn {
    /// A future: `f.done()` is true, or `await asyncio.wrap_future(f)` has returned.
    Future,
    /// A child process: `p.poll()` or `p.returncode` gave an exit code, not `None`. The child
    /// has exited and been collected, and nothing sets the code back to `None`.
    Process,
}
