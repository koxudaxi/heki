//! The library calls that start a process, a thread, or a task beside the code calling them.

use crate::{ArgSlot, ExecEffectKind};
use serde::{Deserialize, Serialize};

/// A library call that starts a party beside the code calling it (`[[starts]]`): a child
/// process, a program in place of the running one, a thread, or the workers of a pool. The row
/// says where the call takes what it hands the party (its command line, environment, working
/// directory, or the callable it runs) and which object ends the party. A table beside the
/// entries: the call needs no entry, and only the readers of starts look it up
/// (`heki inspect`), so a row changes nothing `heki check` computes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Starts {
    /// The callable, as call resolution names it (`subprocess.Popen`, `threading.Thread.start`).
    pub symbol: String,
    pub party: Party,
    /// The argument giving the program and its arguments, or the command a shell runs.
    #[serde(default)]
    pub argv: Option<ArgSlot>,
    /// The argument giving the party's environment variables.
    #[serde(default)]
    pub env: Option<ArgSlot>,
    /// The argument giving the party's working directory.
    #[serde(default)]
    pub cwd: Option<ArgSlot>,
    /// The argument giving the callable the party runs (`executor.submit(fn)`). A thread or
    /// process object runs the callable its construction is handed (`[[calls_unawaited]]`).
    #[serde(default)]
    pub target: Option<ArgSlot>,
    /// The call itself waits for the party to end (`subprocess.run`, `os.system`).
    #[serde(default)]
    pub waits: bool,
    /// For a call that waits, the argument limiting how long it waits
    /// ([`crate::EcosystemEntry::timeout_slot`] where the entry has no case of it).
    #[serde(default)]
    pub timeout: Option<ArgSlot>,
    /// The call returns a coroutine that starts the party when it runs
    /// (`asyncio.create_subprocess_exec`): only an awaited call starts it where it is made.
    #[serde(default)]
    pub when_awaited: bool,
    /// The object whose methods end the party, when heki follows one: none for a process id
    /// (`os.fork`).
    #[serde(default)]
    pub handle: Option<PartyHandle>,
    /// The methods of [`Self::handle`] that end the party (`wait`, `join`); `__exit__` stands
    /// for the end of a `with` statement over it.
    #[serde(default)]
    pub ends: Vec<String>,
    /// Where the call gives what the party wrote to its standard output, when it waits for the
    /// party and hands it back.
    #[serde(default)]
    pub stdout: Option<StdoutAt>,
}

/// Where a [`Starts`] call gives the party's standard output.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum StdoutAt {
    /// The call returns it (`subprocess.check_output`).
    Result,
    /// The `stdout` attribute of what the call returns holds it (`subprocess.run`).
    ResultAttribute,
}

impl Starts {
    /// The effects a call of the row has: the start ([`ExecEffectKind::is_start`]) and, where
    /// that may be of a process, the category of what uses one.
    pub fn effects(&self) -> &'static [ExecEffectKind] {
        use ExecEffectKind::{ProcessStart, Subprocess, TaskStart, ThreadStart};
        match self.party {
            Party::Process => &[ProcessStart, Subprocess],
            Party::Thread => &[ThreadStart],
            Party::ThreadOrProcess => &[ThreadStart, ProcessStart, Subprocess],
            Party::Task => &[TaskStart],
        }
    }
}

/// What a call of a [`Starts`] row starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Party {
    /// A child process, or a program in place of the running one (`os.execv`).
    Process,
    /// A thread of the process, or a worker thread of a pool.
    Thread,
    /// A worker of a pool that may run threads or processes (`concurrent.futures.Executor`,
    /// the base of both pools).
    ThreadOrProcess,
    /// A task of the event loop, which runs on beside the code starting it.
    Task,
}

impl Party {
    /// The party a start effect starts ([`ExecEffectKind::STARTS`]).
    pub const fn started_by(effect: ExecEffectKind) -> Option<Self> {
        match effect {
            ExecEffectKind::ProcessStart => Some(Self::Process),
            ExecEffectKind::ThreadStart => Some(Self::Thread),
            ExecEffectKind::TaskStart => Some(Self::Task),
            _ => None,
        }
    }

    /// The party's name in the JSON output.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Process => "process",
            Self::Thread => "thread",
            Self::ThreadOrProcess => "thread_or_process",
            Self::Task => "task",
        }
    }
}

/// The object whose methods end the party a [`Starts`] call starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PartyHandle {
    /// What the call returns, awaited when the call is (`subprocess.Popen`,
    /// `asyncio.create_subprocess_exec`).
    Result,
    /// The object whose method the call is (`Thread.start`, `executor.submit`).
    Receiver,
}
