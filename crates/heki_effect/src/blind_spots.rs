//! The calls heki is blind to (`OptInTables::blind_spots`): a call it resolves to no function,
//! so nothing the callee does reaches the caller and no rule reports through it, and a call of a
//! library function or class the ecosystem catalog has no entry for, which heki takes to have no
//! effect (docs/scope.md, "When heki cannot tell"). `heki recommend` and effect boundaries
//! read them. A boundary that skips unknown calls still needs calls of parameter methods
//! ([`crate::OptInFacts::parameter_methods`]). Which functions run on an event
//! loop or below a loop is [`crate::ProjectIndex::blind_spot_reach`].

use crate::FuncKey;
use crate::resolver::TypeCtx;
use crate::slots::SlotPart;
use heki_ast::Span;
use rustc_hash::FxHashSet;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// One call heki is blind to, in its function's own body (a local fact, never propagated).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct BlindCall {
    pub span: Span,
    /// The loops around the call in its function (0: none).
    pub loop_depth: u16,
    pub is_awaited: bool,
    /// Nothing reads what the call returns: a coroutine or a generator never runs. Or a
    /// [`Blind::Access`] that stores or deletes the attribute, which runs no getter.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub never_read: bool,
    /// A callable an API runs on a worker (`Runner::Worker`): it holds up no event loop.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub on_worker: bool,
    pub blind: Blind,
    /// The parameters of the function (a nested scope's captured ones at their positions) the
    /// value called is on every path, itself or as a choice among them: what calls of the
    /// function bind there decides what the call runs.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub params: u64,
    /// For a call of a member of a value (`c.name(f)`), [`Self::params`] of the value, when the
    /// function's declaration lists the call among the members it calls of each of them
    /// (`FunctionDecl::calls_members`): the modules calls of the function bind there decide what
    /// the call runs.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub receiver_params: u64,
    /// A method called on one parameter without explicit arguments. When an effect boundary
    /// supplies its class, a write through the receiver still depends on any earlier escapes.
    /// Or the object of a [`Blind::Access`] ([`crate::ProjectIndex::accessed`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) member_receiver: Option<Box<crate::NewArg>>,
}

impl crate::ProjectIndex {
    /// What the object whose attribute `access` reads or writes ([`Blind::Access`]) is for its
    /// construction, as propagation decides it for a write the function makes itself.
    pub fn accessed(&self, access: &BlindCall) -> crate::NewArg {
        let resolver = crate::callgraph::Resolver {
            index: self,
            in_scc: &|_| false,
        };
        let object = access.member_receiver.as_deref();
        object.map_or(crate::NewArg::Old, |o| {
            resolver.resolved(o).unwrap_or_else(|| o.clone())
        })
    }
}

fn is_zero(mask: &u64) -> bool {
    *mask == 0
}

/// What heki does not see of a call.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Blind {
    /// A call heki resolves to no function. `name` is the method called (`client.get(...)`,
    /// also through `m = client.get` or a property read) or the dotted name of the value called
    /// (`handler(...)`); `None` for a value computed in place (`make()(...)`).
    Unresolved {
        name: Option<String>,
        reason: UnresolvedReason,
        /// The project functions a call past the cap may run, when heki lists them all
        /// ([`crate::resolver::Callee::TooMany`]), or what a protocol without a known
        /// implementation declares: an effect boundary naming each of them in `allow-calls`
        /// judges the call without a summary of them.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        values: Option<Arc<[FuncKey]>>,
    },
    /// A call of `symbol`, spelled as heki resolves it (the exact spelling an ecosystem entry
    /// needs: entries are looked up without inheritance or aliases), a function or class outside
    /// the project that the catalog has no entry for, or one of the configuration that leaves
    /// `effects` out; of the standard library, only a name of a module that does I/O
    /// ([`heki_kb::EffectiveEcosystemKb::io_module_of`]). `registered`: the catalog lists the
    /// package, so only this name lacks an entry.
    Uncatalogued { symbol: String, registered: bool },
    /// An access of the attribute `attr` that runs functions of the project no call follows
    /// ([`crate::resolver::TypeCtx::run_by`]), kept where an effect boundary asks.
    Access { attr: String, runs: Arc<[FuncKey]> },
}

/// Why heki resolves a call to no function, from what it knows of the receiver (`obj` of
/// `obj.m(...)`) or of the value called (`f` of `f(...)`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UnresolvedReason {
    /// Parameter `param` (named `name`) of the calling function, which has no annotation.
    UnannotatedParameter { param: u8, name: String },
    /// Parameter `param` (named `name`) of a lambda, which no annotation can type: the class
    /// comes from the callable the lambda is passed to, or from a `lambda-parameters` table.
    LambdaParameter { param: u8, name: String },
    /// Parameter `param` (named `name`) of a lambda that is no argument of a call: nothing types
    /// it, and neither the callable it is passed to nor a `lambda-parameters` table applies.
    UnpassedLambdaParameter { param: u8, name: String },
    /// Parameter `param` (named `name`), whose annotation gives heki no class (`type`, a type
    /// variable, a name heki does not find).
    UnresolvedAnnotation { param: u8, name: String },
    /// A value annotated, or narrowed to, `Any` or `object`. `slot`: the value is an item of
    /// an attribute of a project instance whose annotation gives its items that type
    /// (`list[Any]`), read by iterating or subscripting the attribute.
    AnyValue {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        slot: Option<Box<SlotRef>>,
    },
    /// A value annotated `Callable`: heki does not know which function it holds.
    CallableValue,
    /// A name nothing heki sees binds: a star import of a module outside the project, or a
    /// name bound at run time (`globals()[name] = ...`).
    UnboundName,
    /// A value of a project protocol whose implementations heki cannot list.
    UnlistedProtocol,
    /// The result of a call heki gives no class.
    CallResult,
    /// An attribute heki gives no class.
    Attribute,
    /// The bound method `getattr(obj, name)` returns, for a name heki cannot evaluate.
    ComputedName,
    /// More implementations than heki follows ([`crate::resolver::CHA_CANDIDATE_LIMIT`]).
    TooManyImplementations,
    /// A value whose class, module, or name heki knows, but not the member called: a base class
    /// heki knows nothing of may define it, or it is in a module heki could not read.
    UnknownMember,
    /// Any other value heki gives no class: an item of a container, a global, a loop variable.
    UntypedValue,
}

impl UnresolvedReason {
    /// The reason's name, as the JSON payloads spell it.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::UnannotatedParameter { .. } => "unannotated-parameter",
            Self::LambdaParameter { .. } => "lambda-parameter",
            Self::UnpassedLambdaParameter { .. } => "unpassed-lambda-parameter",
            Self::UnresolvedAnnotation { .. } => "unresolved-annotation",
            Self::AnyValue { .. } => "any-value",
            Self::CallableValue => "callable-value",
            Self::UnboundName => "unbound-name",
            Self::UnlistedProtocol => "unlisted-protocol",
            Self::CallResult => "call-result",
            Self::Attribute => "attribute",
            Self::ComputedName => "computed-name",
            Self::TooManyImplementations => "too-many-implementations",
            Self::UnknownMember => "unknown-member",
            Self::UntypedValue => "untyped-value",
        }
    }

    /// The attribute slot an `Any` value is an item of.
    pub fn slot(&self) -> Option<&SlotRef> {
        match self {
            Self::AnyValue { slot } => slot.as_deref(),
            _ => None,
        }
    }

    /// The parameter's name, for a reason about a parameter.
    pub fn parameter(&self) -> Option<&str> {
        match self {
            Self::UnannotatedParameter { name, .. }
            | Self::LambdaParameter { name, .. }
            | Self::UnpassedLambdaParameter { name, .. }
            | Self::UnresolvedAnnotation { name, .. } => Some(name),
            _ => None,
        }
    }
}

/// An attribute of the instances of a project class, and the part of the container it holds
/// that a value is read from ([`crate::slots::SlotClasses`] names the classes stored there).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct SlotRef {
    /// The class of the instance the attribute is read from (fqn).
    pub holder: String,
    pub attr: String,
    pub part: SlotPart,
}

/// Whether a call of the library name `symbol` is blind ([`Blind::Uncatalogued`]), and if so
/// whether the catalog lists its package; `None` for a name of the project, for one of a module
/// of the standard library that does no I/O, and for one the catalog says something of: an entry
/// with what a call does, if anything, or a row of what it starts.
pub(crate) fn uncatalogued(cx: &TypeCtx<'_>, symbol: &str) -> Option<bool> {
    let package = symbol.split('.').next().unwrap_or(symbol);
    if heki_env::is_stdlib_module(package) && cx.kb.io_module_of(symbol).is_none()
        || cx.kb.starts(symbol).is_some()
        || cx.catalog(symbol).is_some_and(|e| !e.effects_unsaid)
        || cx.project.in_project_module(symbol)
    {
        return None;
    }
    Some(cx.kb.is_opaque_to_layer3(package))
}

/// Which functions run on an event loop and which below a loop
/// ([`crate::ProjectIndex::blind_spot_reach`]): what a blind call in them may hold up.
#[derive(Debug, Default)]
pub struct BlindSpotReach {
    /// Every `async def`, and every function a call in one of these runs on the same thread
    /// (not handed to a worker thread), transitively.
    pub on_event_loop: FxHashSet<FuncKey>,
    /// Every function a call inside a loop, or a builtin calling it once per item, runs, and
    /// every function a call in one of these runs, transitively.
    pub below_loop: FxHashSet<FuncKey>,
}
