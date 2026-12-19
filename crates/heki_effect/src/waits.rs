//! Where the waits of a function take their timeout from (`heki inspect`'s `waits`). A wait is a
//! library call the catalog knows the timeout argument of ([`heki_kb::EcosystemEntry::timeout_slot`],
//! [`heki_kb::Starts::timeout`]). For each one of its own body the function keeps what it passes
//! there ([`WaitCall`]), and for each argument of its project calls what it passes to the
//! callee's parameter ([`Handed`]), so a reader follows a timeout up a chain of calls to the
//! function it inspects. Kept only while a reader of waits runs
//! ([`crate::OptInFacts::waits`]); never propagated.

use heki_ast::Span;
use serde::{Deserialize, Serialize};

use crate::FuncKey;

/// What a function keeps of its waits ([`crate::EffectSummary::waits`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WaitFacts {
    /// The waits of its own body, in the order of the calls.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub calls: Vec<WaitCall>,
    /// What its project calls pass to their callees' parameters.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub handed: Vec<Handed>,
}

/// A call of the function's own body that waits and takes a timeout.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WaitCall {
    pub span: Span,
    /// The library call (`subprocess.run`, `threading.Lock.acquire`).
    pub symbol: String,
    pub timeout: Timeout,
}

/// The value a project call at `span` binds to the parameter `param` of `callee`: an argument,
/// or the literal default of one the call leaves out.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Handed {
    pub span: Span,
    pub callee: FuncKey,
    pub param: u8,
    pub value: Timeout,
}

/// A value given as a timeout, and where it comes from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Timeout {
    pub from: TimeoutFrom,
    /// The variable's name, or the literal of a default; `None`: the source at [`Self::span`]
    /// writes it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub span: Option<Span>,
    /// The value is the literal default of a parameter the call leaves out.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub default: bool,
}

impl Timeout {
    /// No value: the call leaves the timeout out.
    pub const ABSENT: Self = Self {
        from: TimeoutFrom::Absent,
        text: None,
        span: None,
        default: false,
    };
}

/// Where a timeout comes from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum TimeoutFrom {
    /// None given (left out, or `None`): the call waits without a limit.
    Absent,
    /// A literal, or a module constant bound once.
    Constant,
    /// The function's parameters (bit `i`: parameter `i`) as themselves, through copies.
    Param(u64),
    /// A value computed from the function's parameters (bit `i`: parameter `i`).
    Derived(u64),
    /// A value computed from a deadline: a local holding a clock reading plus a budget
    /// (`deadline = time.monotonic() + timeout`), by its name.
    Deadline(Option<String>),
    /// Anything else: an attribute, a call's result, a global heki does not read as a constant.
    Other,
}
