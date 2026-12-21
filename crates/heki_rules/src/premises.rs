//! The premises of the exact claims (docs/precision.md): one row per premise, saying what it
//! states and the one place heki decides it, and the premises each exact rule's claim rests on.
//!
//! - Each rule page lists its claim's premises under "What a report states" by these names;
//!   `scripts/build_docs.py` checks the two lists agree.
//! - `heki rule --output-format json` lists them with each rule.
//! - The run-time oracle (`tests/oracle`) enumerates them: it generates programs that keep every
//!   premise of a claim but one.
//! - A rule's exact or heuristic tier comes from [`tier`], which takes the rule's premises from
//!   this table. Once every rule of a check has reported, a report made in a function whose
//!   analysis rests on declarations of the Python environment becomes heuristic
//!   (`crate::cap_environment_reports`, [`UNLOCKED_LIBRARY_TYPE`]), whatever its rule decided.
//! - A heuristic report of a rule with a row can record which premises it left open and why
//!   (`heki_diagnostics::Diagnostic::open_records`), each with an [`OpenCause`] from the closed
//!   list kept next to its premise below ([`CAUSES`]). The causes come from the steps of the
//!   decision that sets the report's tier, so they cannot disagree with it. A run records them
//!   only when it asks (`CheckExtras::open_premises`): `heki recommend` counts the reports by
//!   them (`crate::recommend::premises`); no output format of `heki check` writes them. The
//!   list grows with what the homes tell apart: a cause stands for the cases its facts cannot
//!   separate yet, and says so, rather than guessing one of them. The rules recording causes so
//!   far are `EFF101`, `EFF105`, `EFF102`, `EFF103`, `IMP102`, `IMP104`, `IMP107`, `IMP302`, the
//!   eight `OPT` rewrites (a cause of "Rewrite proven safe" per proof obligation,
//!   [`OBLIGATION_CAUSES`]), `OPT113`, `DATA101`, `MUT110`, and `MUT114`.
//! - The exact tier of a size-dependent `OPT` rewrite and of `OPT113` also asks for a
//!   [`Condition`] that is no premise: "Trip count open" (Safety × Profitability:
//!   the claim holds over a loop the code counts, the change does not pay off there). A
//!   report heuristic only for it records the condition with its cause ([`ConditionCause`]) in
//!   the same list, so every heuristic report names why it is not exact, while the premise rows,
//!   the claims, and the oracle's strips stay as they are.

use heki_diagnostics::{Axis, Certainty, OpenCondition, OpenPremise, OpenRecord, RelatedLocation};
use heki_soundness::ObligationKind;
use schemars::JsonSchema;
use serde::Serialize;
use std::ops::ControlFlow;

/// One premise of an exact claim.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct Premise {
    /// The name the rule pages give it, unique in the table.
    pub name: &'static str,
    /// What it states, as the rule pages state it.
    pub states: &'static str,
    /// Where heki decides it (`crate::module::item`): the one home every rule reading the
    /// premise goes through. Several entries are steps of one decision, in order.
    pub decided_in: &'static [&'static str],
}

/// Why a premise of a report is open: one of the closed list kept next to the premise
/// ([`CAUSES`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OpenCause {
    /// Unique within its premise, kebab-case.
    pub id: &'static str,
    pub premise: &'static Premise,
    /// What it states, as the rule pages and the reports state it.
    pub states: &'static str,
    pub closer: Closer,
}

/// What closes an open cause, for every case the cause stands for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum Closer {
    /// An annotation the user writes; heki trusts it under R2, so it must be true.
    Annotation,
    /// A change of the code's shape.
    Code,
    /// A fact only heki's shipped catalog can hold (no `[[tool.heki.ecosystem]]` key sets it).
    HekiCatalog,
    /// Nothing the user can apply to every case: heki cannot establish the premise today, the
    /// code states the opposite, or the cause stands for cases with different closers that the
    /// facts do not tell apart yet.
    None,
}

impl OpenCause {
    /// The record of this cause on a report: where the premise is open, and what the statement
    /// leaves out.
    pub fn open_at(
        &'static self,
        at: Option<RelatedLocation>,
        detail: Option<String>,
    ) -> OpenPremise {
        OpenPremise {
            premise: self.premise.name,
            cause: self.id,
            at,
            detail,
        }
    }
}

/// The steps of one decision that do not hold, told to whoever asks: a decision stops at the
/// first (`ControlFlow::Break`), so it spends nothing on the steps after it, and an explanation
/// goes on through the others.
pub(crate) struct Told<'s, S> {
    steps: &'s mut dyn FnMut(S) -> ControlFlow<()>,
    /// A step did not hold.
    pub open: bool,
    /// The last step told stops the decision.
    pub stopped: bool,
}

impl<'s, S> Told<'s, S> {
    pub fn new(steps: &'s mut dyn FnMut(S) -> ControlFlow<()>) -> Self {
        Self {
            steps,
            open: false,
            stopped: false,
        }
    }

    /// Tells `step`; true when the decision stops at it.
    pub fn step(&mut self, step: S) -> bool {
        self.open = true;
        self.stopped = (self.steps)(step).is_break();
        self.stopped
    }
}

pub const EVERY_RETURN: Premise = Premise {
    name: "Every return",
    states: "each function on the chain has made the next call on every path on which it returns normally, exception edges into handlers included",
    decided_in: &[
        "heki_ir::facts::paths::Paths::on_every_return",
        "heki_effect::paths::with_paths",
        "heki_effect::CallSite::made_on_every_return",
        "heki_effect::summary::Extractor::must_through_one_of",
        "heki_effect::callgraph::site_must_chain",
        "heki_effect::ProjectIndex::site_must_take",
        "heki_effect::ProjectIndex::must_targets",
        "heki_effect::ProjectIndex::site_path_changes",
    ],
};

pub const NOT_MADE_ON_EVERY_RETURN: OpenCause = OpenCause {
    id: "not-made-on-every-return",
    premise: &EVERY_RETURN,
    states: "a function on the chain returns normally on a path on which it has not made the next call: a branch, an early return, a loop that may run no time, a handler that returns or goes on, or a `with` whose manager may suppress the exception (a library class's too, when a project subclass it may be gives an exit of its own)",
    closer: Closer::Code,
};

pub const NEVER_RETURNS: OpenCause = OpenCause {
    id: "never-returns",
    premise: &EVERY_RETURN,
    states: "the call never returns normally: every target it can run is abstract or always raises, and heki claims nothing about a return that never happens",
    closer: Closer::None,
};

pub const EVERY_IMPLEMENTATION: Premise = Premise {
    name: "Every implementation",
    states: "each call on the chain has as its targets every implementation it can run (R1, R2, R5), each with the fact",
    decided_in: &[
        "heki_effect::summary::Extractor::targets_complete",
        "heki_effect::resolver::TypeCtx::inst_targets_complete",
        "heki_effect::infer::established_values",
        "heki_effect::resolver::ProjectDecls::lookup_rebound",
        "heki_effect::resolver::ProjectDecls::replaces_delegate",
        "heki_effect::resolver::ProjectDecls::effect_methods_replaced",
        "heki_effect::callgraph::site_must_chain",
        "heki_effect::ProjectIndex::site_must_take",
        "heki_effect::ProjectIndex::must_targets",
        "heki_effect::ProjectIndex::site_path_changes",
        "heki_rules::cap_environment_reports",
    ],
};

pub const INCOMPLETE_TARGETS: OpenCause = OpenCause {
    id: "incomplete-targets",
    premise: &EVERY_IMPLEMENTATION,
    states: "the call's targets may not be every implementation it can run: a receiver typed by a protocol (R5), a base class heki knows nothing of that may define the method, a project subclass of a library class binding a name the ecosystem catalog says the library's method looks up on the instance (R3: a Django manager's `get_queryset` or `_queryset_class`, a queryset's `_fetch_all` or `get`, an `httpx.Client`'s or a `requests.Session`'s `request` or `send`) or, where the catalog tells states of the class apart (an `httpx.Client`'s transport), its constructor or the method, also called through the library class with the instance first, also by a store through an instance of the subclass, or a class decorator returning another class than it gets, an instance of such a subclass, or of the library class itself, the project gives a state the catalog does not describe (a `transport` passed to the inherited constructor, an adapter it does not construct mounted on it, also through a mixin, the library class, or a receiver heki cannot type, a store of such a name into an instance or the class object of the library class, or of a name the adapter's or the transport's methods look up into an instance or the class object of the adapter or transport class the catalog keeps the state with (a mounted adapter, a client's transport), also into the class of the same name in the library's package no catalog row names, and a value stored under such a name through a receiver of no project class, an instance of a library class only where the object may be one of that class: any value under a name the library reads, such as a dict of adapters or a connection pool, and one that may be a callable under the name of the method or of the constructor), a project model whose `save` may return without calling `super().save(...)` behind a Django `create`, a base another module binds only under `if TYPE_CHECKING:`, more than 64 classes to dispatch over, a member of a union that does not resolve, an instance of a class, or the `__init__` a call of the class runs, where a project class along the MRO binds `__new__` (which may return an object of another class or an instance an earlier call made), code stores `__new__` on the classes its metaclass makes or `__call__` on the metaclass after its body, or a project function decorating a class along it may return another object than its parameter, or such a class object or `super()` past the decorated class, a receiver read from an attribute that may hold a value no store into the instance binds (a call or a function a class body binds the name to, a binding on the class object after its body, or what `__getattr__` gives, read on an instance holding no value of its own, such as one whose `__init__` stores it on some paths only, one after a `del`, or one `__new__` made alone, and what a store of the name through a receiver heki cannot type binds, or through an instance of a library class that an instance of the family may be: one a class of the family derives from, a builtin type, a metaclass, a protocol, an ABC, a class the stubs do not hold, or a standard-library proxy, or through a receiver read from an attribute without an annotation that more than the constructor of one class stores, or from a global another module stores into, or from either where a store binds it to more than an object made there, an annotated parameter or a literal), or a name the project binds to another object (R1: a store or `del` of the function, the class, or the method in its module or another, also through `setattr`, its `__code__`, a class's `__bases__`, or the parameter of a class decorator or of a helper it hands the class to, and for a class a decorator heki does not follow gets, such as a factory's call or a method, a store of a special method, or of a name the library's method looks up, through any value that may be a class object), or a store under the method's name through a receiver of no project class (a parameter without an annotation, `Any`, a protocol, or an instance of a library class the object of the call may be one of) of a value that may be a callable, which the instance may hold: any value but a constant, a display, an instance of a class without `__call__`, and a JSON value a loader builds without a hook, or a patch the function making the call applies, in force at the call (`@mock.patch(...)`, `with mock.patch(...)`, `monkeypatch.setattr(...)` before it), which may bind any name the call rests on to a double while it lasts",
    closer: Closer::None,
};

pub const RECEIVER_CLASS_NOT_ESTABLISHED: OpenCause = OpenCause {
    id: "receiver-class-not-established",
    premise: &EVERY_IMPLEMENTATION,
    states: "the code at the call does not establish the class of the object the call runs a method of: heki takes it from what it infers has flowed into the value (an item of a container, an attribute, what another call returns, a closure cell, a global, a parameter whose annotation names a class another class may pass, or a value a true test of such a class narrows), and code it does not follow may hand on an object of another class. The class is established for `self` and `cls`, a module, class or function the code names, an instance the function constructs by calling its class by name, `super()`, a parameter annotated with classes only they and their subclasses pass to `isinstance` (R2), a value a true `isinstance` test of such classes decides, and a copy of one of these",
    closer: Closer::None,
};

pub const UNLOCKED_LIBRARY_TYPE: OpenCause = OpenCause {
    id: "unlocked-library-type",
    premise: &EVERY_IMPLEMENTATION,
    states: "the report rests on a declaration of the Python environment (`[tool.heki.library-types]`), which no lock pins yet: a call was resolved through a type the environment declares, or the function the report is made in, or one it calls, read such a declaration. Where the environment holds another version of the package, that code may differ",
    closer: Closer::None,
};

pub const IMPLEMENTATION_WITHOUT_THE_FACT: OpenCause = OpenCause {
    id: "implementation-without-the-fact",
    premise: &EVERY_IMPLEMENTATION,
    states: "an implementation the call can run has not been established to make the call whenever it returns",
    closer: Closer::Code,
};

pub const NOT_RUN_AT_THE_CALL: OpenCause = OpenCause {
    id: "not-run-at-the-call",
    premise: &EVERY_IMPLEMENTATION,
    states: "the call does not run a synchronous body there and then: a target is an `async def` or a generator, an API runs the callable, or the call iterates or hands on what a call returns",
    closer: Closer::None,
};

pub const DECORATED: OpenCause = OpenCause {
    id: "decorated",
    premise: &EVERY_IMPLEMENTATION,
    states: "a decorator of a target may not run its body on every call (only `staticmethod`, `classmethod`, `property`, `abstractmethod`, `override`, and `final` of the builtins, `abc`, `typing`, and `typing_extensions` are known to)",
    closer: Closer::None,
};

pub const DEFINED_TWICE: OpenCause = OpenCause {
    id: "defined-twice",
    premise: &EVERY_IMPLEMENTATION,
    states: "the name of a target is bound to more than one definition",
    closer: Closer::Code,
};

pub const WAITS: Premise = Premise {
    name: "Waits",
    states: "the last call waits for the network, a database, a child process, or a sleep on every call, as the ecosystem catalog describes it (R3), for every argument heki cannot evaluate (R6); a call in a helper whose case or receiver state depends on the helper's parameter, by the value each call of the helper passes there",
    decided_in: &[
        "heki_kb::EcosystemEntry::case_for",
        "heki_effect::resolver::arg_fact",
        "heki_effect::summary::Extractor::unconditional",
        "heki_effect::summary::Extractor::given_waits",
        "heki_effect::guards::given",
    ],
};

pub const WAITS_ON_ANOTHER_THREAD: OpenCause = OpenCause {
    id: "waits-on-another-thread",
    premise: &WAITS,
    states: "the last call waits for another thread (a lock, an event, a queue, a thread, a future), which may have done its part already",
    closer: Closer::None,
};

pub const CONDITIONAL_WAIT: OpenCause = OpenCause {
    id: "conditional-wait",
    premise: &WAITS,
    states: "the catalog does not establish that the last call waits on every call: an argument that may come from the caller can select a case that returns at once, or it waits only in some state (a SQLite connection that may be in memory, a database call that may be answered without the database)",
    closer: Closer::None,
};

pub const TOUCHES_THE_FILE_SYSTEM: Premise = Premise {
    name: "Touches the file system",
    states: "the last call reads or changes the local file system on every call, as the ecosystem catalog describes it (R3), for every argument heki cannot evaluate (R6); a call in a helper whose case depends on the helper's parameter, by the value each call of the helper passes there",
    decided_in: &[
        "heki_kb::EcosystemEntry::case_for",
        "heki_kb::EcosystemEntry::emits_in",
        "heki_effect::resolver::arg_fact",
        "heki_effect::summary::Extractor::unconditional",
        "heki_effect::summary::Extractor::given_waits",
        "heki_effect::guards::given",
    ],
};

pub const CONDITIONAL_FILE_ACCESS: OpenCause = OpenCause {
    id: "conditional-file-access",
    premise: &TOUCHES_THE_FILE_SYSTEM,
    states: "the catalog does not establish that the last call touches the file system on every call: a file object's member, which its buffer or the memory it wraps can answer, a call that works only once its result is iterated, does no I/O on some platforms, or goes through a file system that may be memory or the network, a reader whose source may be a URL, or an argument that may come from the caller can select a case that does not",
    closer: Closer::None,
};

pub const SENDS: Premise = Premise {
    name: "Sends",
    states: "the last call sends a database statement on every call, as the ecosystem catalog describes it (R3)",
    decided_in: &[
        "heki_kb::EcosystemEntry::emits_in",
        "heki_effect::summary::Extractor::unconditional",
    ],
};

pub const CONDITIONAL_STATEMENT: OpenCause = OpenCause {
    id: "conditional-statement",
    premise: &SENDS,
    states: "the catalog does not establish that the last call sends a statement on every call: it sends one only in some session state, or an argument that may come from the caller can select a case that does not",
    closer: Closer::None,
};

pub const ALLOCATES: Premise = Premise {
    name: "Allocates",
    states: "the last call makes a new client, session, connection, or pool on every call that returns, as the ecosystem catalog describes it (R3), for every argument heki cannot evaluate (R6)",
    decided_in: &[
        "heki_kb::EcosystemEntry::case_for",
        "heki_kb::EcosystemEntry::emits_in",
        "heki_effect::summary::Extractor::unconditional",
    ],
};

pub const CONDITIONAL_ALLOCATION: OpenCause = OpenCause {
    id: "conditional-allocation",
    premise: &ALLOCATES,
    states: "the catalog does not establish that the last call makes a client on every call: an argument that may come from the caller can select a case that does not (a client handed to `openai.OpenAI(http_client=...)`, a `data:` URL for `urlopen`)",
    closer: Closer::None,
};

pub const EVERY_ITERATION: Premise = Premise {
    name: "Every iteration",
    states: "the call runs on every iteration of the loop that completes, exception edges into handlers included",
    decided_in: &["heki_ir::facts::paths::Paths::on_every_iteration"],
};

pub const NOT_EVERY_ITERATION: OpenCause = OpenCause {
    id: "not-every-iteration",
    premise: &EVERY_ITERATION,
    states: "the call is not established to run on every iteration of the loop that completes: a `continue`, a branch, or a handler that goes on skips it, or no iteration completes",
    closer: Closer::Code,
};

pub const REPEATED_BY_A_BUILTIN: OpenCause = OpenCause {
    id: "repeated-by-a-builtin",
    premise: &EVERY_ITERATION,
    states: "a builtin repeats the call once per item it is handed (`map(f, xs)`, `sorted(xs, key=f)`), and heki establishes iterations only of the function's own loops",
    closer: Closer::None,
};

pub const ORIGIN: Premise = Premise {
    name: "Origin",
    states: "the loop steps through items the data decides (a parameter, the rows of a query, the lines of a file, the entries of a directory), and the code does not fix their number",
    decided_in: &[
        "heki_ir::facts::origin::ItemOrigins::of_loop",
        "heki_rules::eff_rules::data_origin",
        "heki_ir::facts::FnIndex::fixed_trips",
    ],
};

pub const FIXED_BY_THE_CODE: OpenCause = OpenCause {
    id: "fixed-by-the-code",
    premise: &ORIGIN,
    states: "the code fixes the loop's items or bounds their number: a literal, a display, a module constant, `range` of constants, a slice, a length test, or a counter",
    closer: Closer::None,
};

pub const ITEMS_NOT_FROM_THE_DATA: OpenCause = OpenCause {
    id: "items-not-from-the-data",
    premise: &ORIGIN,
    states: "the loop's items come from something heki does not take as the data: a method's receiver, a project function's result whose returns heki does not follow to such items, or a call heki does not resolve",
    closer: Closer::None,
};

pub const LIBRARY_CALL_WITHOUT_ITEMS: OpenCause = OpenCause {
    id: "library-call-without-items",
    premise: &ORIGIN,
    states: "the loop's items are a library call's result whose catalog entry does not say that the data decides their number (`items`)",
    closer: Closer::HekiCatalog,
};

pub const NO_ITEMS_FOLLOWED: OpenCause = OpenCause {
    id: "no-items-followed",
    premise: &ORIGIN,
    states: "heki follows no items the loop steps through: a `while` loop, or an iterable the walk does not decide",
    closer: Closer::None,
};

pub const LOOP_CARRIED_ON_EVERY_PATH: Premise = Premise {
    name: "Loop-carried on every path",
    states: "every path around the back edge carries the new value, computed from the previous one",
    decided_in: &[
        "heki_rules::data_rules::carries_only",
        "heki_rules::data_rules::holds_previous",
    ],
};

pub const PREVIOUS_VALUE_NOT_HELD: OpenCause = OpenCause {
    id: "previous-value-not-held",
    premise: &LOOP_CARRIED_ON_EVERY_PATH,
    states: "the data the reallocating call combines is not established to hold the previous value itself on every path: a value only some paths make it, or a value computed from it",
    closer: Closer::Code,
};

pub const RESET_ON_A_PATH: OpenCause = OpenCause {
    id: "reset-on-a-path",
    premise: &LOOP_CARRIED_ON_EVERY_PATH,
    states: "a path around the back edge is not established to carry the update: it resets the variable or binds it to another value",
    closer: Closer::Code,
};

pub const REALLOCATES: Premise = Premise {
    name: "Reallocates",
    states: "the call copies all of its inputs into a new value on every call, as the ecosystem catalog describes it",
    decided_in: &["heki_effect::ProjectIndex::site_must"],
};

pub const NOT_THE_CATALOG_CALL: OpenCause = OpenCause {
    id: "not-the-catalog-call",
    premise: &REALLOCATES,
    states: "the update is not established to be a catalog call that copies all of its inputs on every call: it is a project function's result, which may return another value on some path (heki establishes the reallocation only of the catalog call itself at the update), or a catalog call whose targets or effect heki does not establish there",
    closer: Closer::None,
};

pub const READ_ONLY_PARAMETER: Premise = Premise {
    name: "Read-only parameter",
    states: "the parameter is annotated `Sequence`, `Mapping`, `AbstractSet`, or `ReadOnly`",
    decided_in: &["heki_effect::resolver::param_access"],
};

pub const PASSED_AS_ITSELF: Premise = Premise {
    name: "Passed as itself",
    states: "on every path to the call or the change, the value is the parameter, a local alias of it, or what a call hands back of it as itself (`typing.cast`, a project function returning its parameter on every path)",
    decided_in: &[
        "heki_effect::summary::merge_phi",
        "heki_effect::summary::Extractor::build_same_objects",
        "heki_effect::summary::Extractor::offload_target",
    ],
};

pub const MAY_RUN_ON_COPIES: OpenCause = OpenCause {
    id: "may-run-on-copies",
    premise: &PASSED_AS_ITSELF,
    states: "a call of the chain hands the value to an executor that heki cannot tell a thread pool from a process pool (a value typed `concurrent.futures.Executor`, or one of a class heki does not know, given to `run_in_executor`): a process pool hands the function a copy made by pickling",
    closer: Closer::Annotation,
};

pub const CHANGED_AT_THE_LINE: Premise = Premise {
    name: "Changed at the line",
    states: "the named line changes in place the object bound to the parameter of the function it is in, a builtin container whose changing methods no project subclass replaces",
    decided_in: &[
        "heki_effect::summary::Extractor::container_mut",
        "heki_effect::resolver::ProjectDecls::method_not_overridden",
    ],
};

pub const NO_CHANGING_BODY: OpenCause = OpenCause {
    id: "no-changing-body",
    premise: &CHANGED_AT_THE_LINE,
    states: "no function the calls shown reach changes the object in its own body: the change is made where a generator that another function returns is iterated",
    closer: Closer::None,
};

pub const NOT_A_BUILTIN_CONTAINER_CHANGE: OpenCause = OpenCause {
    id: "not-a-builtin-container-change",
    premise: &CHANGED_AT_THE_LINE,
    states: "the function the calls end at changes the object, but not where heki establishes it a builtin container whose changing method no project subclass replaces: it may be a value of another class (a `Sequence` whose `append` returns a new one), or a project subclass overrides the method",
    closer: Closer::None,
};

pub const CACHED: Premise = Premise {
    name: "Cached",
    states: "the decorator is `functools.cache`, or `functools.lru_cache` that keeps results; or the function keeps its results in a builtin `dict` named as a cache or memo that outlives the call, a later call can find what an earlier one stored there, and every return a run can reach hands out what the dict holds under one key when the function returns",
    decided_in: &[
        "heki_effect::readonly::cache_decorator",
        "heki_effect::cache_flow::hand_memo",
    ],
};

pub const KEYED: Premise = Premise {
    name: "Keyed",
    states: "the cached function takes a parameter besides `self` / `cls`; a memo's key is computed from those parameters",
    decided_in: &[
        "heki_effect::readonly::cached_result",
        "heki_effect::cache_flow::hand_memo",
    ],
};

pub const CONTAINER_KIND: Premise = Premise {
    name: "Container kind",
    states: "every return a run can reach hands out a builtin container of the named kind, by its return annotation (R2) or by construction; a memo's, by its return annotation only",
    decided_in: &[
        "heki_effect::readonly::annotated_kind",
        "heki_effect::readonly::constructed_kind",
    ],
};

/// The cause of "Cached", "Keyed", and "Container kind" for a cached function whose summary
/// does not establish them ([`heki_effect::CachedResult`] keeps no reason).
const CACHED_RESULT_STATES: &str = "the cached function's summary does not establish that it is a synchronous function a `functools` cache, or a memo named as one that it fills itself and hands out on every return, keeps the results of, that takes a parameter besides `self` / `cls`, and that hands out a builtin container of one kind on every return, or heki does not find the function; the summary keeps no reason, so heki cannot tell which of the three fails, and each is open";

pub const NOT_ESTABLISHED_CACHED: OpenCause = OpenCause {
    id: "cached-result-not-established",
    premise: &CACHED,
    states: CACHED_RESULT_STATES,
    closer: Closer::None,
};

pub const NOT_ESTABLISHED_KEYED: OpenCause = OpenCause {
    id: "cached-result-not-established",
    premise: &KEYED,
    states: CACHED_RESULT_STATES,
    closer: Closer::None,
};

pub const NOT_ESTABLISHED_CONTAINER_KIND: OpenCause = OpenCause {
    id: "cached-result-not-established",
    premise: &CONTAINER_KIND,
    states: CACHED_RESULT_STATES,
    closer: Closer::None,
};

/// The causes a cached function's summary without a [`heki_effect::CachedResult`] leaves open,
/// one for each premise that fact stands for.
pub const CACHED_RESULT_NOT_ESTABLISHED: [&OpenCause; 3] = [
    &NOT_ESTABLISHED_CACHED,
    &NOT_ESTABLISHED_KEYED,
    &NOT_ESTABLISHED_CONTAINER_KIND,
];

pub const SAME_OBJECT: Premise = Premise {
    name: "Same object",
    states: "the changed object is the cached call's result on every path, with no copy",
    decided_in: &["heki_rules::mut_rules::Mut202Fn::must_results"],
};

pub const NOT_THE_RESULT_ON_EVERY_PATH: OpenCause = OpenCause {
    id: "not-the-result-on-every-path",
    premise: &SAME_OBJECT,
    states: "the changed object is not established to be the result of a direct call of the cached function on every path: another value on some path, a value derived from it (an item, an attribute, the contents of a copy), or a call that resolves to more than one function",
    closer: Closer::Code,
};

pub const RETURNED_THROUGH_A_FUNCTION: OpenCause = OpenCause {
    id: "returned-through-a-function",
    premise: &SAME_OBJECT,
    states: "the value comes from a project function that returns the cached function's result, which heki does not establish to be that result itself, with no copy, on every path",
    closer: Closer::None,
};

pub const CHANGED_IN_PLACE: Premise = Premise {
    name: "Changed in place",
    states: "the line is an in-place change of a container of that kind, which no project subclass replaces",
    decided_in: &[
        "heki_effect::readonly::ContainerKind::mutators",
        "heki_effect::resolver::ProjectDecls::method_not_overridden",
    ],
};

pub const CHANGED_IN_A_CALLED_FUNCTION: OpenCause = OpenCause {
    id: "changed-in-a-called-function",
    premise: &CHANGED_IN_PLACE,
    states: "the line hands the value to a project function that changes it, where the claim names an in-place change at the line itself",
    closer: Closer::None,
};

pub const NOT_A_CHANGE_OF_THE_KIND: OpenCause = OpenCause {
    id: "not-a-change-of-the-kind",
    premise: &CHANGED_IN_PLACE,
    states: "the line is no in-place change heki knows for a container of the cached result's kind: an attribute store or deletion, or a method or operator that does not change that kind",
    closer: Closer::None,
};

pub const REPLACED_BY_A_SUBCLASS: OpenCause = OpenCause {
    id: "replaced-by-a-subclass",
    premise: &CHANGED_IN_PLACE,
    states: "the cached function's result is of the container kind only by its return annotation, which under R2 admits a project subclass, and one overrides the changing method or operator, derives from a class outside the project that may define it, may install it through a metaclass, or defines `__getattribute__`",
    closer: Closer::Code,
};

pub const BUILTIN_TYPE_BY_CONSTRUCTION: Premise = Premise {
    name: "Builtin type by construction",
    states: "the value is of the builtin type the rule names by its construction; annotations are never trusted",
    decided_in: &["heki_soundness::interpreter::FrameState::exact_type"],
};

pub const LOOP_CARRIED: Premise = Premise {
    name: "Loop-carried",
    states: "the result is the value the next iteration starts from",
    decided_in: &["heki_soundness::opt_rules::loop_carried_phi"],
};

pub const IN_A_LOOP: Premise = Premise {
    name: "In a loop",
    states: "the statement is in the body of a loop",
    decided_in: &["heki_soundness::opt_rules::find_sites"],
};

pub const REWRITE_PROVEN_SAFE: Premise = Premise {
    name: "Rewrite proven safe",
    states: "every proof obligation of the rewrite is established",
    decided_in: &["heki_soundness::obligations::SafetyVerdict::evaluate"],
};

pub const FRAME_INTROSPECTION: OpenCause = OpenCause {
    id: "frame-introspection",
    premise: &REWRITE_PROVEN_SAFE,
    states: "the function introspects or rebinds its frame (`locals()`, `exec`, `sys._getframe`, ...), which can read or rebind its locals behind the analysis (assumption A1)",
    closer: Closer::Code,
};

pub const ANALYSIS_NOT_CONVERGED: OpenCause = OpenCause {
    id: "analysis-not-converged",
    premise: &REWRITE_PROVEN_SAFE,
    states: "the abstract interpretation of the function did not reach a fixpoint",
    closer: Closer::None,
};

pub const EXACT_TYPE: OpenCause = OpenCause {
    id: "exact-type",
    premise: &REWRITE_PROVEN_SAFE,
    states: "the exact builtin type a value of the statement must have is not established by its construction at the statement: it is another type, or unknown there (annotations are never trusted)",
    closer: Closer::Code,
};

pub const UNIQUE: OpenCause = OpenCause {
    id: "unique",
    premise: &REWRITE_PROVEN_SAFE,
    states: "the value may be shared: a reference to it heki does not track may exist (a parameter, an attribute, a container, a call that keeps it), which would see the change in place",
    closer: Closer::Code,
};

pub const EXCLUSIVE_ACCESS_AT_WRITE: OpenCause = OpenCause {
    id: "exclusive-access-at-write",
    premise: &REWRITE_PROVEN_SAFE,
    states: "another reference to the object, or the old binding, may be used after the write",
    closer: Closer::Code,
};

pub const EVAL_ORDER_PRESERVED: OpenCause = OpenCause {
    id: "eval-order-preserved",
    premise: &REWRITE_PROVEN_SAFE,
    states: "the rewrite may evaluate the statement's parts in another order: the right-hand side changes the value before the original reads it, an update evaluates every entry before inserting any, or copying a dict compares its keys and releases the values it replaced at other points",
    closer: Closer::Code,
};

pub const EXCEPTION_STATE_SAFE: OpenCause = OpenCause {
    id: "exception-state-safe",
    premise: &REWRITE_PROVEN_SAFE,
    states: "an exception handler may see another state after the rewrite: a value partly updated in place, a name still bound to the old object, or an accumulator not joined yet",
    closer: Closer::Code,
};

pub const DICT_UNPACK_LEADING: OpenCause = OpenCause {
    id: "dict-unpack-leading",
    premise: &REWRITE_PROVEN_SAFE,
    states: "the accumulator is not the leading `**` entry of the display, or is unpacked again",
    closer: Closer::Code,
};

pub const SET_ORDER_UNOBSERVED: OpenCause = OpenCause {
    id: "set-order-unobserved",
    premise: &REWRITE_PROVEN_SAFE,
    states: "something may observe the iteration order of the set the rewrite grows in place, or the value may be a set",
    closer: Closer::Code,
};

pub const VALUE_LOOP_INVARIANT: OpenCause = OpenCause {
    id: "value-loop-invariant",
    premise: &REWRITE_PROVEN_SAFE,
    states: "the value the rewrite builds once before the loop may change during the loop",
    closer: Closer::Code,
};

pub const ZERO_TRIP_EXCEPTION_SAFE: OpenCause = OpenCause {
    id: "zero-trip-exception-safe",
    premise: &REWRITE_PROVEN_SAFE,
    states: "the `set(...)` the rewrite builds before the loop may raise even when the loop runs no time: an element that may be unhashable, or a name that may be unbound there",
    closer: Closer::Code,
};

pub const HASH_CONSISTENT_PROBE: OpenCause = OpenCause {
    id: "hash-consistent-probe",
    premise: &REWRITE_PROVEN_SAFE,
    states: "the value looked up may compare otherwise through `hash` than through `==`: a custom `__eq__` / `__hash__`, or an unhashable value",
    closer: Closer::Code,
};

pub const NO_INTERMEDIATE_READS: OpenCause = OpenCause {
    id: "no-intermediate-reads",
    premise: &REWRITE_PROVEN_SAFE,
    states: "the accumulator is read inside the loop besides the accumulation",
    closer: Closer::Code,
};

pub const ONLY_PAIRED_APPENDS: OpenCause = OpenCause {
    id: "only-paired-appends",
    premise: &REWRITE_PROVEN_SAFE,
    states: "the list changes otherwise than by the appends a set kept beside it would mirror",
    closer: Closer::Code,
};

pub const DEQUE_EQUIVALENT_OPS: OpenCause = OpenCause {
    id: "deque-equivalent-ops",
    premise: &REWRITE_PROVEN_SAFE,
    states: "a use of the list has no `collections.deque` equivalent, or no construction of it can become a deque",
    closer: Closer::Code,
};

pub const SIDE_EFFECT_FREE: OpenCause = OpenCause {
    id: "side-effect-free",
    premise: &REWRITE_PROVEN_SAFE,
    states: "what the rewrite evaluates before the loop may have side effects, or `set` does not name the builtin there",
    closer: Closer::Code,
};

/// The cause of "Rewrite proven safe" each proof obligation stands for when it is not
/// established, one row per obligation kind in the order of its declaration.
pub const OBLIGATION_CAUSES: &[(ObligationKind, &OpenCause)] = &[
    (ObligationKind::A1HazardFree, &FRAME_INTROSPECTION),
    (ObligationKind::AnalysisConverged, &ANALYSIS_NOT_CONVERGED),
    (ObligationKind::ExactType, &EXACT_TYPE),
    (ObligationKind::Unique, &UNIQUE),
    (
        ObligationKind::ExclusiveAccessAtWrite,
        &EXCLUSIVE_ACCESS_AT_WRITE,
    ),
    (ObligationKind::EvalOrderPreserved, &EVAL_ORDER_PRESERVED),
    (ObligationKind::ExceptionStateSafe, &EXCEPTION_STATE_SAFE),
    (ObligationKind::DictUnpackLeading, &DICT_UNPACK_LEADING),
    (ObligationKind::SetOrderUnobserved, &SET_ORDER_UNOBSERVED),
    (ObligationKind::ValueLoopInvariant, &VALUE_LOOP_INVARIANT),
    (
        ObligationKind::ZeroTripExceptionSafe,
        &ZERO_TRIP_EXCEPTION_SAFE,
    ),
    (ObligationKind::HashConsistentProbe, &HASH_CONSISTENT_PROBE),
    (ObligationKind::NoIntermediateReads, &NO_INTERMEDIATE_READS),
    (ObligationKind::OnlyPairedAppends, &ONLY_PAIRED_APPENDS),
    (ObligationKind::DequeEquivalentOps, &DEQUE_EQUIVALENT_OPS),
    (ObligationKind::SideEffectFree, &SIDE_EFFECT_FREE),
];

/// The cause of "Rewrite proven safe" an obligation of `kind` that is not established stands
/// for ([`OBLIGATION_CAUSES`]).
pub fn obligation_cause(kind: ObligationKind) -> &'static OpenCause {
    OBLIGATION_CAUSES
        .iter()
        .find_map(|(k, cause)| (*k == kind).then_some(*cause))
        .expect("every obligation kind has a row")
}

pub const EQUALITY_OF_KEYS: Premise = Premise {
    name: "Equality of keys",
    states: "the comparison is `==` between keys of the two items, and each key the inner loop loads runs no code of the project",
    decided_in: &[
        "heki_rules::opt_rules::opt113",
        "heki_effect::resolver::ProjectDecls::plain_attr",
    ],
};

pub const ITEM_TYPE_UNKNOWN: OpenCause = OpenCause {
    id: "item-type-unknown",
    premise: &EQUALITY_OF_KEYS,
    states: "a key the inner loop loads is an attribute or an item of an item whose type heki does not know, so the load may run a property or a method",
    closer: Closer::Annotation,
};

pub const KEY_LOAD_MAY_RUN_CODE: OpenCause = OpenCause {
    id: "key-load-may-run-code",
    premise: &EQUALITY_OF_KEYS,
    states: "a key the inner loop loads from an item of a known type may run code of the project: no plain attribute of that name (a property, a method, another descriptor, `__getattr__` or `__getattribute__` along the class's MRO or in a project subclass, a base heki does not know, or a metaclass), a subscript or an unpacking of a value that is no builtin container, or a membership test it answers, or one of these on a builtin container whose project subclass defines the method it calls (`__getitem__`, `__missing__`, `__iter__`, `__contains__`)",
    closer: Closer::None,
};

pub const STEPS_THROUGH_INPUTS: Premise = Premise {
    name: "Steps through inputs",
    states: "each loop steps through items of the function's inputs",
    decided_in: &["heki_rules::opt_rules::JoinPremises::steps_through_inputs"],
};

pub const INPUT_ITEMS_FIXED_BY_THE_CODE: OpenCause = OpenCause {
    id: "fixed-by-the-code",
    premise: &STEPS_THROUGH_INPUTS,
    states: "a loop steps through items the code fixes: a module constant or a display",
    closer: Closer::None,
};

pub const ITEMS_NOT_FROM_THE_INPUTS: OpenCause = OpenCause {
    id: "items-not-from-the-inputs",
    premise: &STEPS_THROUGH_INPUTS,
    states: "a loop's items are not established to come from the function's inputs: they come from a call's result or a method's receiver (`self.rows`), or heki follows none",
    closer: Closer::None,
};

pub const IDLE_ON_A_MISMATCH: Premise = Premise {
    name: "Idle on a mismatch",
    states: "an inner item whose key differs runs only the loads of the two keys and the comparison",
    decided_in: &["heki_rules::opt_rules::JoinPremises::idle_on_mismatch"],
};

pub const WORK_ON_A_MISMATCH: OpenCause = OpenCause {
    id: "work-on-a-mismatch",
    premise: &IDLE_ON_A_MISMATCH,
    states: "an inner item whose key differs is not established to run only the key loads and the comparison: a statement before the test or after the `if`, an `else` or `elif`, an earlier `and` operand, or a way out of the inner loop on that path",
    closer: Closer::Code,
};

pub const ITERABLE_TYPE_UNKNOWN: OpenCause = OpenCause {
    id: "iterable-type-unknown",
    premise: &IDLE_ON_A_MISMATCH,
    states: "the inner loop's iterable is a value whose type heki does not know, which may be a generator that runs code for each item",
    closer: Closer::Annotation,
};

pub const ADVANCING_RUNS_CODE: OpenCause = OpenCause {
    id: "advancing-runs-code",
    premise: &IDLE_ON_A_MISMATCH,
    states: "advancing the inner loop may run code of the project: its iterable is a call's result (a generator, `map`, `filter`, a project function), or a container whose class or a project subclass of a builtin container defines its own `__iter__` (for `reversed`, `__reversed__`, `__len__` or `__getitem__`)",
    closer: Closer::None,
};

pub const SAME_COLLECTION_SAME_KEYS: Premise = Premise {
    name: "Same collection, same keys",
    states: "the inner loop steps through the same collection, with the same keys, on every iteration of the outer loop",
    decided_in: &[
        "heki_rules::opt_rules::JoinPremises::same_collection_each_time",
        "heki_rules::opt_rules::JoinPremises::keys_unchanged",
    ],
};

pub const CACHED_PROPERTY: Premise = Premise {
    name: "Cached property",
    states: "every class the instance may be (R2, R5) that names the property gets it from a synchronous getter, the first definition along its MRO with no base heki does not know before it, of a cached-property decorator the ecosystem catalog lists as keeping the value in the instance `__dict__` (`[[cached_properties]]`: `functools`, Django, Werkzeug, propcache, kombu; R3; for one that keeps it in a slot on an instance without a `__dict__`, no class along the MRO defines `__slots__`), and none has a metaclass other than `type` or `abc.ABCMeta`; an instance of a class that names nothing so holds no value of it, and a value the method itself stores back under the name after removing the entry is none the getter computed (a write that may find one makes no claim)",
    decided_in: &[
        "heki_rules::mut_rules::stale_reads::classes_running",
        "heki_rules::mut_rules::CacheEvents::cover",
        "heki_rules::mut_rules::kept_values::may_hold",
        "heki_rules::mut_rules::kept_values::cached_getter_reads",
        "heki_effect::resolver::ProjectDecls::function_taken",
        "heki_effect::resolver::ProjectDecls::defines_slots",
        "heki_effect::resolver::ProjectDecls::has_custom_metaclass",
        "heki_kb::EffectiveEcosystemKb::cached_property",
    ],
};

pub const READS_ON_EVERY_PATH: Premise = Premise {
    name: "Reads on every path",
    states: "the getter reads the written attribute, with the written constant key or as a whole, on every path on which it returns normally, itself or through `self` methods and properties it calls on every such path, each of whose implementations runs its body at every call and has the fact",
    decided_in: &[
        "heki_effect::summary::Extractor::must_self_reads",
        "heki_effect::callgraph::must_reads_through_self_calls",
    ],
};

pub const PLAIN_WRITE: Premise = Premise {
    name: "Plain write",
    states: "the write rebinds or deletes the attribute with a plain store (no property, descriptor, `__setattr__`, `__delattr__`, or metaclass in a class the instance may be, none of those hooks bound on one after its body, and every base a project class, a plain one, or a library base the ecosystem catalog lists as defining no attribute hooks and no data descriptor of the name, R3: `django.db.models.Model`), or changes in place the builtin list, dict, or set the attribute holds by its type through a changing method or an item store that no project subclass replaces",
    decided_in: &[
        "heki_rules::mut_rules::kept_values::plain_write",
        "heki_effect::resolver::ProjectDecls::bases_store_plainly",
        "heki_effect::cache_flow::in_place_change",
        "heki_effect::resolver::ProjectDecls::method_not_overridden",
    ],
};

pub const KEPT_TO_THE_RETURN: Premise = Premise {
    name: "Kept to the return",
    states: "no point from the write to the method's normal return may remove or replace the kept value, the write's own instruction (iterating its argument, hashing a key) and exception edges into handlers included: no store or deletion of the property's name, of an item of a `__dict__` under it, or of a `__dict__` or `__class__`, through any reference but one established as an object that keeps no value under the name (a value built in the method, an instance of classes none of which binds a property getter of the name); no `await` or `yield`; no call whose targets may remove or replace it, every call on those paths being a project call whose targets are every implementation it can run or a call of a library the catalog covers handed no callable, no instance of a project class, and no value of unknown type (R3); and no code of the project an instruction runs implicitly: a special method of an operand's class (an operator, a comparison, `in`, a conversion or format, a subscript, an unpacking, a call's `*` or `**` argument, a hashed key, a truth test, `with`), established as `object`'s, a builtin type's (with what it runs on the items, a stored key compared under an equal hash), or a library class's handed no instance of a project class (R3) on every class the operand may be (R2), where a value of a nominal container ABC (`Sequence`, `Mapping`, `collections.abc.Set`, their mutable ABCs) is one of its family's builtins or a project class implementing it (deriving, through project classes, from the ABC or a class of its family, or registered with one) unless a `register` heki cannot resolve or a `__subclasshook__` opens the family, and any other abstract class, a protocol, `object`, and a value heki does not class establish none, and a comparison or a conversion gives a builtin value only when those methods are; an attribute access (`__getattr__`, `__setattr__`, a property heki does not resolve, another descriptor); a raise of a value that may be a class; a class statement or an import of a project module",
    decided_in: &[
        "heki_effect::summary::Extractor::kept_value_points",
        "heki_effect::summary::Extractor::established_values",
        "heki_ir::IrFunction::special_methods",
        "heki_effect::invokes::special_methods_run_project_code",
        "heki_effect::ProjectDecls::implementers",
        "heki_effect::invokes::may_keep_under",
        "heki_effect::invokes::attribute_access_runs_project_code",
        "heki_effect::cache_flow::cache_flow",
        "heki_rules::mut_rules::kept_values::KeptAfterWrites::kept_to_return",
    ],
};

pub const READS_THE_PROPERTY: Premise = Premise {
    name: "Reads the property",
    states: "the function's own body reads the property on the object (`obj.p`, a constant `getattr`, an item of `obj.__dict__`), where a value computed before may be: not a read of `self.p` after the function removed the entry on every path, where only a value stored back or one an earlier read of the function computed may be",
    decided_in: &[
        "heki_rules::mut_rules::stale_reads::CachedReads::of",
        "heki_rules::mut_rules::stale_reads::holding_at_reads",
    ],
};

pub const RUNS_THE_WRITER: Premise = Premise {
    name: "Runs the writer",
    states: "every class the object may be (R2) gets the property from a `@cached_property` getter and runs a write of it whose `MUT101` report is exact: the first definition of the writing method along its MRO, or one the definitions before it reach through `super()` without invalidating the property on every path on which they return normally",
    decided_in: &[
        "heki_rules::mut_rules::stale_reads::CachedReads::exact_read",
        "heki_rules::mut_rules::stale_reads::classes_running",
    ],
};

pub const COLLECTION_MAY_CHANGE: OpenCause = OpenCause {
    id: "collection-may-change",
    premise: &SAME_COLLECTION_SAME_KEYS,
    states: "the inner loop is not established to step through the same collection on every outer iteration: its iterable is computed in the outer loop from other than values bound before it, or the outer loop changes one of those values (a changing method, a store, `del`, a call that receives it, a closure, `yield`, or `await`)",
    closer: Closer::Code,
};

pub const KEYS_MAY_CHANGE: OpenCause = OpenCause {
    id: "keys-may-change",
    premise: &SAME_COLLECTION_SAME_KEYS,
    states: "the outer loop may change the compared key of an inner item: a store into or deletion of what the key loads, or a call or closure that reaches the item or the key's object",
    closer: Closer::Code,
};

pub const SET_BY_INIT: Premise = Premise {
    name: "Set by init",
    states: "an `__init__` or `__post_init__` of a class of the MRO stores the attribute through `self`",
    decided_in: &["heki_effect::ProjectDecls::unset_attributes"],
};

pub const SKIPS_INIT: Premise = Premise {
    name: "Built without init",
    states: "pickle or copy rebuilds the instance from a state whose keys (the first `__getstate__` of the MRO: the namespace, the namespace without literal keys, or literal keys) and whose `__setstate__` (none stores the attribute by name, defaults it, calls `__init__`, or stores a whole state that may hold it) leave the attribute out, or a `cls.__new__(cls)` site in the class's module makes the object and stores other attributes only before it returns it",
    decided_in: &[
        "heki_effect::ProjectDecls::unset_attributes",
        "heki_effect::resolver::stores::record_construction_facts",
    ],
};

pub const NO_LATER_STORE: Premise = Premise {
    name: "No later store",
    states: "nothing stores the attribute later: no store through a receiver of a class of the MRO outside `__init__`, `__post_init__` and `__setstate__`, in their modules or another, none of the attribute by name through a receiver of no class heki knows, and no store under a name heki cannot read through a receiver of a class of the MRO but the restore's (one through a receiver of no class heki knows names no attribute and no class, and does not count)",
    decided_in: &["heki_effect::ProjectDecls::unset_attributes"],
};

pub const NO_DEFAULT: Premise = Premise {
    name: "No default",
    states: "the MRO holds project classes and `object` only, with no metaclass, no `__getattr__`, `__getattribute__` or `__new__`, and no class-body binding (a method too) or property of the attribute's name",
    decided_in: &["heki_effect::ProjectDecls::unset_attributes"],
};

pub const REACHES_THE_PATH: Premise = Premise {
    name: "Reaches the path",
    states: "pickle and copy take the default path to the state: no `__reduce__` or `__reduce_ex__` in the MRO, no `copyreg` registration of the class, and no project code calls `__setstate__` itself (with `__copy__` or `__deepcopy__` in the MRO the claim names pickle only)",
    decided_in: &[
        "heki_effect::ProjectDecls::unset_attributes",
        "heki_effect::ProjectDecls::copy_registered",
    ],
};

pub const UNGUARDED_READ: Premise = Premise {
    name: "Unguarded read",
    states: "a method of the class reads `self.x`: not `__init__`, a method `__init__` calls, the restore or copy methods, a static or class method, nor a method with an `except` clause or a string constant naming the attribute (`hasattr(self, \"x\")`, `getattr(self, \"x\", None)`)",
    decided_in: &["heki_rules::mut_rules::unset_restores::first_reads"],
};

pub const NEW_OBJECT: Premise = Premise {
    name: "New object",
    states: "the object is built as the builtin itself where it is changed, copied there by a copy the catalog describes from a value of a builtin container type no project subclass copies otherwise (R2), or returned by project functions whose every return is such an object that they keep nowhere, and the call or property read resolves to every function it can run",
    decided_in: &[
        "heki_effect::fresh::source",
        "heki_effect::fresh::FreshReturn::join_callee",
    ],
};

pub const UNNAMED: Premise = Premise {
    name: "Unnamed",
    states: "the object is only the value of the changed expression; nothing reads it but the change and, for an augmented item assignment, the item load it starts with",
    decided_in: &["heki_rules::mut_rules::lost_changes::changes"],
};

pub const NON_REENTRANT: Premise = Premise {
    name: "Non-reentrant",
    states: "the lock is an instance of a class the catalog or the configuration flags as non-reentrant, by the value inferred or an annotation (R2, R3), and no project class a value of it may be binds how it is taken or given back (`acquire`, `release`, `__enter__`, `__exit__`, `__aenter__`, `__aexit__`)",
    decided_in: &[
        "heki_effect::locks::lock_class",
        "heki_rules::eff_rules::lock_retaken::non_reentrant",
    ],
};

pub const HELD: Premise = Premise {
    name: "Held",
    states: "a `with` over the lock, or an awaited or blocking `acquire()`, holds it on every path to the reported call or inner acquisition, and nothing the holder runs on the way gives it back or binds its name, nor suspends a generator holding it",
    decided_in: &[
        "heki_effect::held::at_entry",
        "heki_effect::locks::lock_steps",
        "heki_effect::ProjectIndex::site_rebinds",
        "heki_rules::eff_rules::lock_retaken::Suspensions",
    ],
};

pub const HANDLE_HELD: Premise = Premise {
    name: "Handle held",
    states: "a `with` over a call the ecosystem catalog marks `holds_path` holds the handle on every path to the change, and nothing the holder runs on the way closes the handle, hands it to a call, binds the name its path is reached by, or changes the working directory",
    decided_in: &[
        "heki_effect::held::at_entry_by_edges",
        "heki_effect::fs_paths::HandleSteps::of",
        "heki_effect::ProjectIndex::site_rebinds",
    ],
};

pub const SHARES_NO_DELETE: Premise = Premise {
    name: "Shares no delete",
    states: "the catalog says the handle opens the file or directory at the call and does not share delete on Windows: a `logging` file handler only with `delay` false, a `tempfile.NamedTemporaryFile` only with `delete` or `delete_on_close` false",
    decided_in: &["heki_effect::fs_paths::PathCx::held_term"],
};

pub const SAME_PATH: Premise = Premise {
    name: "Same path",
    states: "the change names the held path, or a directory above it, by the same value or the same derivation (`/`, `joinpath` and `os.path.join` with literal parts, `str()`, `os.fspath()`, `pathlib.Path()`, a handle's `name` and `fileno()`) through the arguments of each call. Two literals spelling one name are two paths",
    decided_in: &[
        "heki_effect::fs_paths::PathCx::term",
        "heki_effect::fs_paths::PathCx::site_change_term",
        "heki_effect::fs_paths::ChangeKind::takes",
    ],
};

pub const RUNS_ON_WINDOWS: Premise = Premise {
    name: "Runs on Windows",
    states: "a run on Windows reaches the change (no test of `sys.platform`, `os.name` or `platform.system()`, also one a project function returns, keeps it off Windows on the way, in the holder or in a function on the chain), and no retry loop runs it again after a clause taking `PermissionError`",
    decided_in: &[
        "heki_effect::fs_paths::PathCx::windows_blocks",
        "heki_effect::fs_paths::PathCx::returned_on_windows",
        "heki_effect::fs_paths::PathCx::retried",
        "heki_effect::fs_paths::must_changes_through_calls",
    ],
};

pub const SAME_LOCK: Premise = Premise {
    name: "Same lock",
    states: "both sides name the lock the same way through the arguments of each call (an attribute of a parameter, a module global, a closure variable), and no function on the way may bind that name or give a lock back under it",
    decided_in: &[
        "heki_effect::locks::ObjRef::through",
        "heki_effect::locks::may_rebind",
        "heki_effect::locks::may_give_back",
    ],
};

pub const GENERATOR_FUNCTION: Premise = Premise {
    name: "Generator function",
    states: "every function the call runs is a generator function (a `def` or an `async def` with `yield` in its body) whose every decorator keeps the call, and the name of each is bound to one definition",
    decided_in: &[
        "heki_effect::FunctionDecl::is_generator",
        "heki_effect::EffectSummary::decorator_may_replace",
        "heki_effect::MustExec::bound_twice",
    ],
};

pub const NEVER_ITERATED: Premise = Premise {
    name: "Never iterated",
    states: "the generator is only the value of the call, with no name, and nothing reads it but a truth test (a branch, `not`, the builtin `bool`); or the library call that runs the function drops what it returns or tests it for truth, as the catalog describes it (R3)",
    decided_in: &[
        "heki_rules::eff_rules::never_iterated::unused_calls",
        "heki_effect::UnawaitedHandoff::tests_result",
    ],
};

pub const PLAIN_GENERATOR: Premise = Premise {
    name: "Plain generator",
    states: "the function is a generator function, outside test code, whose every decorator keeps the call, its name is bound to one definition, and the project only calls it: no reference hands the function on, so no code turns it into a context manager, a fixture, or a dependency (R1); a reference handing it to a call the catalog says makes a context manager of it (`wraps-generator`: `fastapi.Depends`, `contextlib.asynccontextmanager(f)`) makes it no plain generator",
    decided_in: &[
        "heki_effect::decorators::all_keep",
        "heki_effect::MustExec::bound_twice",
        "heki_effect::ProjectIndex::hand_ons",
        "heki_rules::eff_rules::yield_in_scope::plain_generator",
    ],
};

pub const UNKNOWN_DECORATOR: OpenCause = OpenCause {
    id: "unknown-decorator",
    premise: &PLAIN_GENERATOR,
    states: "a decorator of the generator function is not one heki knows to keep the call: it may turn the function into a context manager or run it elsewhere",
    closer: Closer::None,
};

pub const HANDED_ON: OpenCause = OpenCause {
    id: "handed-on",
    premise: &PLAIN_GENERATOR,
    states: "the project hands the function on (passes or stores it) to a call the catalog does not say makes a context manager of it, or a module's references passed their budget: the code it reaches may wrap the generator",
    closer: Closer::None,
};

pub const BOUND_TWICE: OpenCause = OpenCause {
    id: "bound-twice",
    premise: &PLAIN_GENERATOR,
    states: "the name of the generator function is bound to more than one definition",
    closer: Closer::Code,
};

pub const SCOPE_HELD: Premise = Premise {
    name: "Scope held",
    states: "on every path into the `yield` the function entered a `with` over a task scope it made (a call of a catalog symbol marked `task-scope`, through local copies and module aliases, or of project context managers) and has not exited it",
    decided_in: &[
        "heki_effect::task_scopes::ScopeHeld::of",
        "heki_effect::held::at_entry",
    ],
};

pub const MADE_ELSEWHERE: OpenCause = OpenCause {
    id: "made-elsewhere",
    premise: &SCOPE_HELD,
    states: "the `with` enters a task scope the function did not make (an attribute such as `self._tg`, a parameter, a name bound to several values): it may be entered already, or be another scope",
    closer: Closer::Code,
};

pub const HOLDS_ACROSS_ITS_YIELD: Premise = Premise {
    name: "Holds across its yield",
    states: "a project context manager the `with` enters holds a task scope at every one of its yields: a `contextmanager` or `asynccontextmanager` generator whose every yield is under a catalog scope or under project context managers that do (R2: every implementation the call can run), or a project class or function the configuration marks `task-scope` (R2)",
    decided_in: &[
        "heki_effect::task_scopes::ScopeHeld::facts",
        "heki_effect::callgraph::holds_task_scope",
        "heki_effect::task_scopes::enters_task_scope",
    ],
};

pub const SOME_YIELDS: OpenCause = OpenCause {
    id: "some-yields",
    premise: &HOLDS_ACROSS_ITS_YIELD,
    states: "a project context manager the `with` enters holds a task scope at some of its yields only, or one of the implementations the call can run holds none",
    closer: Closer::Code,
};

pub const CLASS_ENTER: OpenCause = OpenCause {
    id: "class-enter",
    premise: &HOLDS_ACROSS_ITS_YIELD,
    states: "the `with` enters a project class whose `__aenter__` or `__enter__` enters a task scope by hand, which heki does not follow to the class's exit; `task-scope = true` on the class in `[[tool.heki.ecosystem]]` declares that it holds one",
    closer: Closer::Annotation,
};

pub const JSON_VALUE: Premise = Premise {
    name: "JSON value",
    states: "the value is a data value: what a call or an attribute a catalog or project row names with `data-value` gives (`json.loads`, a declared `Schema.default`), an item, value, or subscript of one, or (for `DATA102`) a value of a declared union admitting `bool` and a number, followed through copies, sequences built of it, and project calls; a call of a function declared `data-key` ends it",
    decided_in: &[
        "heki_kb::EcosystemEntry::data_value",
        "heki_effect::data_values::local_facts",
        "heki_effect::data_values::resolve",
    ],
};

pub const UNRESOLVED_CALL: OpenCause = OpenCause {
    id: "unresolved-call",
    premise: &JSON_VALUE,
    states: "the value reaching the site is what a call heki cannot resolve returns when handed a data value: it may return something else",
    closer: Closer::None,
};

pub const BOTH_KINDS: Premise = Premise {
    name: "Both kinds",
    states: "what the value meets can hold the other kind: a set, a dict key, or a `functools` cache keyed by value holds any value, and the other side of `==`, `!=`, or `in` is another value, `0`, `1`, `True`, or `False`, not a constant that never merges with a boolean (`200`, `\"a\"`) or a value declared `str` or `bytes`",
    decided_in: &[
        "heki_effect::data_values::LocalFlow::may_merge",
        "heki_effect::readonly::untyped_cache",
    ],
};

pub const NOT_KEPT_APART: Premise = Premise {
    name: "Not kept apart",
    states: "no `isinstance(v, bool)` or `type(v)` test of the value runs on every path into the site (one in the same condition counts), and no `data-key` function took it on the way",
    decided_in: &["heki_effect::data_values::LocalFlow::kind_tested"],
};

pub const FALSY_SCALAR: Premise = Premise {
    name: "Falsy scalar",
    states: "the declaration does not say the value is a container (`enum: list[Any]` tests emptiness on purpose), so `false`, `0`, `0.0`, and `\"\"` are values it can hold, and the test is a truthiness test (`if v`, `not v`, `v or d`, `bool(v)`), not `is None`",
    decided_in: &["heki_effect::data_values::LocalFlow::declared_container"],
};

pub const QUOTED_LISTING: Premise = Premise {
    name: "Quoted listing",
    states: "the program is `git`, the subcommand and the flag listing pathnames are literal on every caller on the way, no word asks for `-z`, `--null`, `-q`, or `-c core.quotepath=off`, and every other word heki does not know stands for one operand",
    decided_in: &[
        "heki_kb::Starts::stdout",
        "heki_effect::data_values::listed::listing",
        "heki_effect::data_values::listed::resolve",
    ],
};

pub const USED_AS_A_NAME: Premise = Premise {
    name: "Used as a name",
    states: "a line of the listing, or a piece of one, reaches a use of a pathname through steps heki follows: a path made of it, a catalog call's path, and, for a listing whose lines are whole pathnames, a set member, a dict key, `in` against a container, `startswith`, `endswith`, or `fnmatch`",
    decided_in: &[
        "heki_effect::data_values::listed::local_facts",
        "heki_effect::data_values::listed::PathUse::takes",
    ],
};

pub const PATTERN_ARGUMENT: Premise = Premise {
    name: "Pattern argument",
    states: "a string literal is the `pattern` argument of a call in an annotated statement of a class body, and the call is of a library callable the catalog lists as taking a regular expression (`[[pattern_parameters]]`: `pydantic.Field`, `pydantic.StringConstraints`, `pydantic.constr`), named through an import of the module the class body does not rebind",
    decided_in: &[
        "heki_ast::keyword_strings",
        "heki_kb::EffectiveEcosystemKb::pattern_parameter",
        "heki_rules::data_rules::invalid_pattern::run",
    ],
};

pub const DEFAULT_ENGINE: Premise = Premise {
    name: "Default engine",
    states: "the class is a pydantic model whose merged configuration leaves `regex_engine` unset or sets it to `\"rust-regex\"`: every base it inherits a configuration from, short of the model bases (`pydantic.BaseModel`, `pydantic.RootModel`) and the standard library, is a project class whose class keywords and `model_config` heki reads whole, merged as pydantic merges them: a class's own setting first, then its direct bases with the later base winning",
    decided_in: &[
        "heki_effect::resolver::model_setting",
        "heki_effect::ProjectDecls::model_regex_engine",
    ],
};

pub const CONFIG_UNREAD: OpenCause = OpenCause {
    id: "config-unread",
    premise: &DEFAULT_ENGINE,
    states: "a base is a library class outside the model bases and the standard library, or a class the merge reads has a `Config` class, unpacks keywords, or binds `model_config` to a value heki does not read whole: it may choose `python-re`",
    closer: Closer::Code,
};

pub const ENGINE_REFUSES: Premise = Premise {
    name: "Engine refuses",
    states: "the parser of the Rust `regex` crate refuses the pattern (`regex-syntax` 0.8 with the settings of `Regex::new`, whose verdict every pydantic-core since 2.14.1 shares; older ones refuse more)",
    decided_in: &["heki_env::regex::rust_regex_refusal"],
};

pub const PUBLIC_MODULE: Premise = Premise {
    name: "Public module",
    states: "the module is code of a package the project distributes, no part of its dotted name starts with an underscore, and it is no test module",
    decided_in: &[
        "heki_effect::code_kind::code_kind",
        "heki_effect::resolver::public::public_module",
    ],
};

pub const EVERY_EXPORT_KNOWN: Premise = Premise {
    name: "Every export known",
    states: "heki knows every name the module exports: it reads the module's `__all__` (a list or tuple of string literals, changed only by `+=`, `.extend`, `.append`, and `.remove` with literals, or the public names of its namespace), or the module has none, binds no global through `globals()` or `exec`, star-imports only project modules heki knows the same of, its `__getattr__` raises for every name its tests do not decide, and no code of the project outside the test modules may bind a name heki does not know on the module object",
    decided_in: &[
        "heki_effect::resolver::public::exported",
        "heki_effect::ProjectDecls::bound_after_module_body",
    ],
};

pub const EVERY_MEMBER_KNOWN: Premise = Premise {
    name: "Every member known",
    states: "each class along the MRO of the class is a project class or one of `object`, `abc.ABC`, `typing.Generic`, and `typing.Protocol`, and none has a metaclass other than `type` and `abc.ABCMeta`, another decorator than `dataclass`, `total_ordering`, `unique`, `final`, and `runtime_checkable`, an attribute set by a name heki does not know, also through an object that may be the class or through the namespace of the class body (`locals()`, `vars()`, `exec`), a `__slots__` heki does not read, or a `__getattr__` or `__getattribute__`",
    decided_in: &["heki_effect::resolver::public::members"],
};

pub const PARAMETERS_KNOWN: Premise = Premise {
    name: "Parameters known",
    states: "the function's name is bound to one definition, which no decorator that may change its parameters wraps, which is no property or overload, and which no store of the project on the module or the class object may replace",
    decided_in: &[
        "heki_effect::ProjectDecls::binds_call_arguments",
        "crate::snapshot::api::unit_api",
    ],
};

pub const RECORDED_AND_GONE: Premise = Premise {
    name: "Recorded",
    states: "the summary snapshot records the module, the name, the member, or the parameters under the public path, and the project no longer gives it: no module or directory of modules has the name, the module neither exports the name nor gives it to `from module import name`, the class does not have the member, or a call the recorded parameters took fails or binds an argument to another parameter",
    decided_in: &[
        "crate::snapshot::api::imp107",
        "heki_effect::ProjectDecls::import_finds",
        "heki_effect::ProjectDecls::module_found",
        "crate::snapshot::signature::breaks",
    ],
};

pub const STILL_FOUND: OpenCause = OpenCause {
    id: "still-found",
    premise: &RECORDED_AND_GONE,
    states: "code outside the project may still get it: `from module import name` finds a name the module binds, star-imports, or serves from its `__getattr__`, or a submodule, though the module no longer exports it, the module's directory still holds files and is a namespace package, or a file heki does not read gives the module, such as an extension module or its source",
    closer: Closer::None,
};

pub const MAY_BE_FOUND: OpenCause = OpenCause {
    id: "may-be-found",
    premise: &RECORDED_AND_GONE,
    states: "heki cannot tell whether an import still finds it: the module may bind or serve names heki does not read, or code that importing the package runs puts a module under the name into `sys.modules`, or under one heki cannot read, adds a finder, or changes the `__path__` the import searches, or the build of the project makes extension modules, of which it may be one",
    closer: Closer::Code,
};

pub const LAZY_SERVED: Premise = Premise {
    name: "Served by the hook",
    states: "the module's own `__getattr__` returns a value for the name, which no statement of the module binds: a test of the name against literals or a table (the string keys of a dict display, or the string literals of a tuple, list, or set display or of `frozenset` of a set display, bound once and changed nowhere), or a read of a table by the name, decides it (L1); or a hook a project factory makes serves it as a key of the table the call passes; a hook that may call `warn` gives no names a factory makes",
    decided_in: &[
        "heki_effect::resolver::getattr_exports::lazy_listing",
        "heki_effect::ProjectDecls::lazy_listing",
    ],
};

pub const LAZY_BOUND_ON_READ: Premise = Premise {
    name: "Bound once read",
    states: "the name is a global of the module once read: the hook stores it into `globals()` or `setattr(sys.modules[__name__], ...)` in a block every `return` of a value passes, or the name is a submodule of the package, which importing it binds (L2)",
    decided_in: &[
        "heki_effect::resolver::getattr_exports::binds_every_served",
        "heki_rules::imp_rules::lazy_listing::imp105_imp106",
    ],
};

pub const LAZY_JOINED_AS_LIST: Premise = Premise {
    name: "Joined as a list",
    states: "`__dir__` or another plain module function returns `globals()` (or its keys) and the table holding the name joined as a list or tuple display or a concatenation, through `sorted`, `list`, or a list comprehension whose only filters are `not n.startswith(...)` tests the name passes, with no set or `dict.fromkeys` around it (L3)",
    decided_in: &["heki_effect::resolver::getattr_exports::returned_join"],
};

pub const LAZY_IN_ALL: Premise = Premise {
    name: "Listed in `__all__`",
    states: "the module binds `__all__` once, on every path, to a tuple or list of at most 4,096 string literals naming the name, which only `+=` or `extend` of such a display, `append`, or `remove` on every path change (L4)",
    decided_in: &["heki_effect::resolver::public::exported_names"],
};

pub const LAZY_NO_DIR: Premise = Premise {
    name: "No `__dir__`",
    states: "no statement of the module binds `__dir__`: neither a `def` nor the result of a factory call, so `dir()` lists only the module's globals (L4)",
    decided_in: &["heki_effect::ModuleDecls::binds"],
};

pub const LAZY_NOT_HIDDEN: Premise = Premise {
    name: "Not hidden on purpose",
    states: "the name is no deprecated name, the hook and the module functions it calls never call `warn`, and no submodule of the package, which no package lists before it is imported (L5)",
    decided_in: &[
        "heki_effect::resolver::getattr_exports::calls_warn",
        "heki_rules::imp_rules::lazy_listing::imp105_imp106",
    ],
};

pub const PACKAGE_CODE: Premise = Premise {
    name: "Package code",
    states: "the module of the import is code of a package the project distributes: in a package setuptools finds by `[tool.setuptools.packages.find]` or a module of its `py-modules`, else below a source root of a src layout, or in a top-level package named like the project (`[project] name`) or by the build backend's settings, in a project whose packaging metadata says it is a distribution",
    decided_in: &[
        "heki_effect::resolver::ModuleLayout::detect_without",
        "heki_effect::code_kind::code_kind",
    ],
};

pub const NO_DISTRIBUTION: OpenCause = OpenCause {
    id: "no-distribution",
    premise: &PACKAGE_CODE,
    states: "the project has no packaging metadata: no `pyproject.toml` with a `[build-system]` or `[project]` table, no `setup.py`, and no `setup.cfg` that configures setuptools, so nothing says that a distribution ships its package and leaves the rest out",
    closer: Closer::Code,
};

pub const DEVELOPMENT_CODE: Premise = Premise {
    name: "Development code",
    states: "the module imported is development code that the installed package does not hold: a test module outside the package's tree, a module outside the source roots of a src layout, or one setuptools does not find by `packages.find`, in a project without a `setup.py` at its root (heki does not read one, and it may ship any file)",
    decided_in: &[
        "heki_effect::resolver::ModuleLayout::detect_without",
        "heki_effect::code_kind::code_kind",
    ],
};

pub const UNREAD_BUILD: OpenCause = OpenCause {
    id: "unread-build",
    premise: &DEVELOPMENT_CODE,
    states: "a build backend or a setting heki does not read decides the files the distribution ships, and may ship the module imported: a backend other than setuptools, Hatch, uv and Flit, Hatch's `include`, `only-include`, `force-include`, `sources` or `artifacts`, `[tool.setuptools] package-dir`, uv's `purelib` or `platlib` data, or a `setup.cfg` that configures setuptools",
    closer: Closer::None,
};

pub const IMPORTED_MODULE: Premise = Premise {
    name: "Module",
    states: "the import loads that module, its name resolved against the project's modules (for `from a import c`, the package `a`, which it loads in any case)",
    decided_in: &["heki_effect::imports::ImportGraph::resolving"],
};

pub const RUNS_ON_LOAD: Premise = Premise {
    name: "Runs on load",
    states: "the import is in the module body, on every path through it, outside class bodies, and not lazy: importing the module runs it (assuming the interpreter runs without `-X lazy_imports=all` or `PYTHON_LAZY_IMPORTS=all`)",
    decided_in: &["heki_effect::imports::ImportSite::always_imports_leaving"],
};

pub const NOT_RUN_ON_LOAD: OpenCause = OpenCause {
    id: "not-run-on-load",
    premise: &RUNS_ON_LOAD,
    states: "the import is in a function, a lazy import, or on a branch or in a class body of the module body: importing the module may not run it",
    closer: Closer::None,
};

pub const NO_MISSING_MODULE_HANDLER: Premise = Premise {
    name: "No handler",
    states: "no handler may take the `ModuleNotFoundError` of the import, which an installation without the module raises",
    decided_in: &["heki_effect::imports::ImportSite::handles"],
};

pub const CHAIN: Premise = Premise {
    name: "Chain",
    states: "each import of the chain, and the reported statement, is in a module body (or a class body it runs, or a constant by-name import there), runs on every path through it, is no lazy import (assuming the interpreter runs without `-X lazy_imports=all` or `PYTHON_LAZY_IMPORTS=all`), and loads the module shown, its parent packages first",
    decided_in: &["heki_effect::imports::ImportGraph::circular_failures"],
};

pub const NOT_LOADED_BEFORE: Premise = Premise {
    name: "Not loaded before",
    states: "each module the chain enters has not loaded yet: a module of the cycle by the claim, a module outside it when its import imports a module of the cycle whenever it runs",
    decided_in: &["heki_effect::imports::ImportGraph::circular_failures"],
};

pub const NO_IMPORT_ERROR_HANDLER: Premise = Premise {
    name: "No ImportError handler",
    states: "no handler may take the `ImportError` of an import of the chain or of the statement",
    decided_in: &["heki_effect::imports::ImportSite::always_imports_leaving"],
};

pub const NOT_A_SUBMODULE: Premise = Premise {
    name: "Not a submodule",
    states: "the project has no module `M.name`, and `name` is not a dunder the import system sets",
    decided_in: &["heki_effect::imports::ImportGraph::circular_failures"],
};

pub const NOT_BOUND_YET: Premise = Premise {
    name: "Not bound yet",
    states: "before the import `M` is paused at, `M` binds no `name`, no `__getattr__`, runs no star import, and changes its namespace by no `exec`, `globals()`, `vars()`, `locals()`, or `global` statement",
    decided_in: &["heki_effect::imports::ModuleImports::may_bind_before"],
};

pub const NOT_BOUND_ELSEWHERE: Premise = Premise {
    name: "Not bound elsewhere",
    states: "no other module of the project stores into or deletes `M.name`",
    decided_in: &["heki_effect::imports::ImportGraph::circular_failures"],
};

pub const NOTHING_ELSE_LOADS_THE_CYCLE: Premise = Premise {
    name: "Nothing else loads the cycle",
    states: "nothing that runs before the statement may load a module of the cycle out of the order shown",
    decided_in: &["heki_effect::imports::ImportGraph::circular_failures"],
};

pub const UNSEEN_MODULE: OpenCause = OpenCause {
    id: "unseen-module",
    premise: &NOTHING_ELSE_LOADS_THE_CYCLE,
    states: "code that runs before the statement may import a module below a project package that the project's files lack: a compiled extension or a module the build generates, whose code heki does not read, may load a module of the cycle first, and the report takes it to load nothing",
    closer: Closer::None,
};

pub const SPELLED_NAMES: Premise = Premise {
    name: "Spelled names",
    states: "in a project without packaging metadata (an application), every module of the chain and every module the report names is no test module, an absolute import in the project's files loads a module of its top-level package from the directory heki derives its name from, and no absolute import whose first name is no top-level name of the project starts with the name of another directory of its path or of its file, so every run in which the project's own imports work gives it heki's name",
    decided_in: &[
        "heki_effect::imports::ImportGraph::spelled_names",
        "heki_effect::code_kind::is_test_module",
    ],
};

pub const NOT_SPELLED: OpenCause = OpenCause {
    id: "not-spelled",
    premise: &SPELLED_NAMES,
    states: "the project's absolute imports load no module of the top-level package of a module of the chain or one the report names (the package imports itself by relative names only, or nothing imports it), or an absolute import whose first name is no top-level name of the project starts with the name of another directory of its path (a script run from inside the package importing its neighbours by their short names): a run may give the module another name",
    closer: Closer::Code,
};

pub const TEST_MODULE: OpenCause = OpenCause {
    id: "test-module",
    premise: &SPELLED_NAMES,
    states: "a module of the chain or one the report names is a test module, which a test runner may import under a name of its own choosing",
    closer: Closer::None,
};

pub const INSTALLED_NAMES: Premise = Premise {
    name: "Installed names",
    states: "in a project whose packaging metadata says it is a distribution, every module of the chain and every module the report names is code of a package the project distributes, so heki's module names are the names an installation gives them: below a source root of a src layout, or in a top-level package named like the project (`[project] name`) or by the build backend's settings",
    decided_in: &["heki_effect::code_kind::code_kind"],
};

pub const NOT_INSTALLED_NAMES: OpenCause = OpenCause {
    id: "not-package-code",
    premise: &INSTALLED_NAMES,
    states: "a module of the chain or one the report names is no package code heki can tell: test data, an example, a script, or code of a project whose packages heki finds named nowhere",
    closer: Closer::None,
};

pub const NO_DYNAMIC_LOADING: Premise = Premise {
    name: "No dynamic loading",
    states: "no code of the package, nor of a project module it may import, uses the import system's tables (`sys.modules`, `sys.meta_path`, `sys.path_hooks`, `sys.path`, `sys.path_importer_cache`) but to read them, changes a package's `__path__`, replaces or hands on its import functions, calls or hands on `importlib`'s loaders (`importlib.reload`, `importlib.util`, `importlib.machinery`, an entry point's `load`), `runpy` or `pkgutil`'s importers, or `site.addsitedir`, switches lazy imports on or filters them (`sys.set_lazy_imports`, `sys.set_lazy_imports_filter`), runs code by `exec` or `eval`, or gives an object another class: an import then finds the module heki names, and runs where heki places it",
    decided_in: &["heki_effect::imports::ImportGraph::may_load_dynamically"],
};

pub const MAY_LOAD_DYNAMICALLY: OpenCause = OpenCause {
    id: "dynamic-loading",
    premise: &NO_DYNAMIC_LOADING,
    states: "code of the package, or of a project module it may import, changes a table of the import system or hands it on, replaces or hands on an import function, calls or hands on a loader of `importlib`, `runpy`, `pkgutil` or `site`, switches lazy imports on or filters them, runs code by `exec` or `eval`, or stores an object's `__class__` or a package's `__path__`",
    closer: Closer::Code,
};

pub const BASE_MODULE: Premise = Premise {
    name: "Base module",
    states: "the module whose load runs the import is a base module: a top-level package module of the package code, unless a plugin entry point names it and it is not the project's own import package, or a module a script entry point names, or a package holding one",
    decided_in: &["heki_rules::imp_rules::dependencies::starts"],
};

pub const LOAD_CHAIN: Premise = Premise {
    name: "Load chain",
    states: "the reported import, and each import leading to it from the base module, is in a module body (or a class body it runs, or a constant by-name import there), runs on every path through it, is no lazy import (assuming the interpreter runs without `-X lazy_imports=all` or `PYTHON_LAZY_IMPORTS=all`), and loads the module shown, its parent packages first",
    decided_in: &["heki_effect::imports::ImportGraph::loaded_from"],
};

pub const UNHANDLED_FAILURE: Premise = Premise {
    name: "Unhandled failure",
    states: "no handler may take the `ModuleNotFoundError` of the reported import or of an import leading to it, which a module that is not installed raises, and no handler raises it again as the project's own failure (an install hint)",
    decided_in: &["heki_effect::imports::ImportSite::fails_unannounced"],
};

pub const EXTRA_DISTRIBUTION: Premise = Premise {
    name: "Distribution",
    states: "the project declares at least one of the distributions that may provide the imported module, and each of them in an extra: those `[tool.heki.imports] module-distributions` lists for it or a package holding it, else the catalog's and those named like it or a package holding it",
    decided_in: &[
        "heki_effect::imports::Distributions::providing",
        "heki_effect::imports::Distributions::declared_only",
    ],
};

pub const NO_COPY: Premise = Premise {
    name: "No copy",
    states: "without `module-distributions`, the project holds no module or package of the imported module's top-level name in a directory without `__init__.py`, which a `sys.path` entry may name",
    decided_in: &[
        "heki_effect::imports::ImportGraph::loose_names",
        "heki_effect::imports::Distributions::providing",
    ],
};

pub const KNOWN_DEPENDENCIES: Premise = Premise {
    name: "Known dependencies",
    states: "the project's `pyproject.toml` has a `[project]` or `[tool.poetry]` table, and `[project] dynamic` lists neither `dependencies` nor `optional-dependencies`",
    decided_in: &["heki_effect::imports::Distributions::of"],
};

pub const NOT_INSTALLED_OTHERWISE: Premise = Premise {
    name: "Not installed otherwise",
    states: "installing the package without its extras installs no distribution that provides the imported module: none of its dependencies provides it, nor a distribution one of them installs with it (a requirement whose marker is false on every Python `requires-python` admits installs nothing)",
    decided_in: &["heki_effect::imports::Distributions::declared_only"],
};

pub const NO_LOCK: OpenCause = OpenCause {
    id: "no-lock",
    premise: &NOT_INSTALLED_OTHERWISE,
    states: "heki reads no lock file, so it knows only some of what installing the dependencies installs (the catalog's `requires` rows): a distribution one of them installs with it may provide the imported module",
    closer: Closer::None,
};

/// Every premise of the table, once.
/// The premises of a `readonly-parameter` suggestion of `heki recommend`
/// ([`crate::recommend::types`]), in order: the claim is the first four ("the function only
/// reads the container bound to the parameter, and so does every function it hands it to, with
/// the builtin's own methods"), the rest are the edit's. A suggestion is no report, so these rows are not in [`ALL`].
pub const READONLY_PARAMETER: &[&Premise] = &[
    &Premise {
        name: "Only read here",
        states: "the function changes neither the parameter nor a local alias of it in place: no mutator method, item store or deletion, augmented assignment, or bound mutator",
        decided_in: &["heki_effect::EffectSummary::mutated_param_paths"],
    },
    &Premise {
        name: "Does not leave",
        states: "the object is not stored (an attribute, an item, a global, a closure cell, a display), captured by a nested function, yielded, or returned",
        decided_in: &["heki_effect::EffectSummary::only_read_params"],
    },
    &Premise {
        name: "Every call resolves and only reads",
        states: "each call it is handed to resolves to project functions whose parameter only reads it in every implementation, or to a library call Layer 1 lists as only reading that argument",
        decided_in: &["heki_effect::EffectSummary::only_read_params"],
    },
    &Premise {
        name: "The builtin's own reads",
        states: "no project class a value of the read-only type the suggestion writes may be (R2 over the family: one deriving, through project classes, from the builtin, from a standard-library class of its family such as OrderedDict, UserDict, or ChainMap, or from the ABC, or registered with one; a register heki cannot resolve or a __subclasshook__ admits any class) binds a method the reads of the object here and in its callees run: item access with __missing__, iteration (and the length hint of [*v], f(*v), and xs += v), size and truth, membership, comparison, conversion to text, operators, keys() and the items of **v, the length a sequence or mapping pattern tests and a mapping pattern's get, the methods called by name, and what the [[invokes]] entry of a library call reading it names; a read with no such list (a library call without an entry, a method the builtin lacks) may run any member of the class; none is created by a metaclass heki does not know, and none defines __getattribute__ where a method is called by name; a class outside the project is taken to run what the builtin runs",
        decided_in: &[
            "heki_effect::EffectSummary::read_kinds",
            "heki_effect::ProjectDecls::implementers",
            "heki_effect::read_override",
        ],
    },
    &Premise {
        name: "Literal container annotation",
        states: "the annotation is a builtin list, dict, or set, or its typing form, after Optional, | None, and quotes; not Annotated[...], a Mutable* ABC, or an alias",
        decided_in: &["heki_effect::resolver::param_annotation"],
    },
    &Premise {
        name: "Abstract use",
        states: "every use of the parameter exists on the read-only type, and a value derived from it is only iterated, unpacked, tested, measured, or handed to a call that only reads it; a set gives no iteration order",
        decided_in: &["heki_effect::ContainerParams::abstract_use"],
    },
    &Premise {
        name: "Name bound once",
        states: "the parameter name is not bound again, except `if p is None: p = <a new container of its kind>`",
        decided_in: &["heki_effect::ContainerParams::bound_once"],
    },
    &Premise {
        name: "Callees take it",
        states: "every project parameter it is handed to is unannotated, Any, object, or an abstract type the read-only type is, or is in the same group",
        decided_in: &["crate::recommend::types::callees_take_it"],
    },
    &Premise {
        name: "Whole family",
        states: "not a Protocol member, no @overload, one definition with a body that does something; the same parameter of every definition of its override family is in the group, and every base of their classes is a project class or object",
        decided_in: &["crate::recommend::types::whole_family"],
    },
    &Premise {
        name: "Not replaced",
        states: "nothing rebinds the function or replaces its code (R1)",
        decided_in: &["heki_effect::ProjectDecls::call_rebound"],
    },
    &Premise {
        name: "Annotations stay unread",
        states: "every decorator is in the decorator table, which leaves annotations unread (a dataclass without a docstring reads its constructor's signature); the class has no metaclass but type or abc.ABCMeta and no base outside the project but one of the standard library or one the catalog lists as reading only fields; the function is used only as the callee of calls (T1)",
        decided_in: &[
            "heki_effect::only_read::annotation_facts",
            "heki_effect::FileSummary::reference_sites",
        ],
    },
    &Premise {
        name: "No fact lost",
        states: "the file analyzed again with the groups' edits gives the same local facts and the same reports, every rule selected, and so do the modules an import-boundaries contract walking imports judges; a heuristic group's reports are not compared",
        decided_in: &[
            "crate::recommend::types::trial_all",
            "heki_effect::FileSummary::edit_changes",
        ],
    },
    &Premise {
        name: "A file to edit",
        states: "the file does not say it is generated (a leading comment with generated or DO NOT EDIT), and no stub declares the function",
        decided_in: &["crate::recommend::types::file_to_edit"],
    },
    &Premise {
        name: "A name for the type",
        states: "the module binds the read-only type under a name before the annotation is evaluated (an import above the def, anywhere with postponed annotations), or the name the edit imports it as is free there; no name is written that a scope the annotation is read in before the module (a method's class body, an enclosing function) or a star import of the module binds",
        decided_in: &[
            "crate::recommend::types::type_name",
            "crate::recommend::types::annotation_binder",
        ],
    },
];

pub const ALL: &[&Premise] = &[
    &PUBLIC_MODULE,
    &EVERY_EXPORT_KNOWN,
    &EVERY_MEMBER_KNOWN,
    &PARAMETERS_KNOWN,
    &RECORDED_AND_GONE,
    &LAZY_SERVED,
    &LAZY_BOUND_ON_READ,
    &LAZY_JOINED_AS_LIST,
    &LAZY_IN_ALL,
    &LAZY_NO_DIR,
    &LAZY_NOT_HIDDEN,
    &EVERY_RETURN,
    &EVERY_IMPLEMENTATION,
    &WAITS,
    &TOUCHES_THE_FILE_SYSTEM,
    &SENDS,
    &ALLOCATES,
    &EVERY_ITERATION,
    &ORIGIN,
    &LOOP_CARRIED_ON_EVERY_PATH,
    &REALLOCATES,
    &READ_ONLY_PARAMETER,
    &PASSED_AS_ITSELF,
    &CHANGED_AT_THE_LINE,
    &CACHED,
    &KEYED,
    &CONTAINER_KIND,
    &SAME_OBJECT,
    &CHANGED_IN_PLACE,
    &BUILTIN_TYPE_BY_CONSTRUCTION,
    &LOOP_CARRIED,
    &IN_A_LOOP,
    &REWRITE_PROVEN_SAFE,
    &EQUALITY_OF_KEYS,
    &STEPS_THROUGH_INPUTS,
    &IDLE_ON_A_MISMATCH,
    &SAME_COLLECTION_SAME_KEYS,
    &NEW_OBJECT,
    &UNNAMED,
    &SET_BY_INIT,
    &SKIPS_INIT,
    &NO_LATER_STORE,
    &NO_DEFAULT,
    &REACHES_THE_PATH,
    &UNGUARDED_READ,
    &CACHED_PROPERTY,
    &READS_ON_EVERY_PATH,
    &PLAIN_WRITE,
    &KEPT_TO_THE_RETURN,
    &READS_THE_PROPERTY,
    &RUNS_THE_WRITER,
    &NON_REENTRANT,
    &HELD,
    &SAME_LOCK,
    &HANDLE_HELD,
    &SHARES_NO_DELETE,
    &SAME_PATH,
    &RUNS_ON_WINDOWS,
    &GENERATOR_FUNCTION,
    &NEVER_ITERATED,
    &PLAIN_GENERATOR,
    &SCOPE_HELD,
    &HOLDS_ACROSS_ITS_YIELD,
    &JSON_VALUE,
    &BOTH_KINDS,
    &NOT_KEPT_APART,
    &FALSY_SCALAR,
    &QUOTED_LISTING,
    &USED_AS_A_NAME,
    &PATTERN_ARGUMENT,
    &DEFAULT_ENGINE,
    &ENGINE_REFUSES,
    &PACKAGE_CODE,
    &DEVELOPMENT_CODE,
    &IMPORTED_MODULE,
    &RUNS_ON_LOAD,
    &NO_MISSING_MODULE_HANDLER,
    &CHAIN,
    &NOT_LOADED_BEFORE,
    &NO_IMPORT_ERROR_HANDLER,
    &NOT_A_SUBMODULE,
    &NOT_BOUND_YET,
    &NOT_BOUND_ELSEWHERE,
    &NOTHING_ELSE_LOADS_THE_CYCLE,
    &INSTALLED_NAMES,
    &SPELLED_NAMES,
    &NO_DYNAMIC_LOADING,
    &BASE_MODULE,
    &LOAD_CHAIN,
    &UNHANDLED_FAILURE,
    &EXTRA_DISTRIBUTION,
    &NO_COPY,
    &KNOWN_DEPENDENCIES,
    &NOT_INSTALLED_OTHERWISE,
];

const MUT101_CLAIM: &[&Premise] = &[
    &CACHED_PROPERTY,
    &READS_ON_EVERY_PATH,
    &EVERY_IMPLEMENTATION,
    &PLAIN_WRITE,
    &KEPT_TO_THE_RETURN,
];

/// Every open cause, once, in the order of their premises in [`ALL`].
pub const CAUSES: &[&OpenCause] = &[
    &STILL_FOUND,
    &MAY_BE_FOUND,
    &NOT_MADE_ON_EVERY_RETURN,
    &NEVER_RETURNS,
    &INCOMPLETE_TARGETS,
    &RECEIVER_CLASS_NOT_ESTABLISHED,
    &UNLOCKED_LIBRARY_TYPE,
    &IMPLEMENTATION_WITHOUT_THE_FACT,
    &NOT_RUN_AT_THE_CALL,
    &DECORATED,
    &DEFINED_TWICE,
    &WAITS_ON_ANOTHER_THREAD,
    &CONDITIONAL_WAIT,
    &CONDITIONAL_FILE_ACCESS,
    &CONDITIONAL_STATEMENT,
    &CONDITIONAL_ALLOCATION,
    &NOT_EVERY_ITERATION,
    &REPEATED_BY_A_BUILTIN,
    &FIXED_BY_THE_CODE,
    &ITEMS_NOT_FROM_THE_DATA,
    &LIBRARY_CALL_WITHOUT_ITEMS,
    &NO_ITEMS_FOLLOWED,
    &PREVIOUS_VALUE_NOT_HELD,
    &RESET_ON_A_PATH,
    &NOT_THE_CATALOG_CALL,
    &MAY_RUN_ON_COPIES,
    &NO_CHANGING_BODY,
    &NOT_A_BUILTIN_CONTAINER_CHANGE,
    &NOT_ESTABLISHED_CACHED,
    &NOT_ESTABLISHED_KEYED,
    &NOT_ESTABLISHED_CONTAINER_KIND,
    &NOT_THE_RESULT_ON_EVERY_PATH,
    &RETURNED_THROUGH_A_FUNCTION,
    &CHANGED_IN_A_CALLED_FUNCTION,
    &NOT_A_CHANGE_OF_THE_KIND,
    &REPLACED_BY_A_SUBCLASS,
    &FRAME_INTROSPECTION,
    &ANALYSIS_NOT_CONVERGED,
    &EXACT_TYPE,
    &UNIQUE,
    &EXCLUSIVE_ACCESS_AT_WRITE,
    &EVAL_ORDER_PRESERVED,
    &EXCEPTION_STATE_SAFE,
    &DICT_UNPACK_LEADING,
    &SET_ORDER_UNOBSERVED,
    &VALUE_LOOP_INVARIANT,
    &ZERO_TRIP_EXCEPTION_SAFE,
    &HASH_CONSISTENT_PROBE,
    &NO_INTERMEDIATE_READS,
    &ONLY_PAIRED_APPENDS,
    &DEQUE_EQUIVALENT_OPS,
    &SIDE_EFFECT_FREE,
    &ITEM_TYPE_UNKNOWN,
    &KEY_LOAD_MAY_RUN_CODE,
    &INPUT_ITEMS_FIXED_BY_THE_CODE,
    &ITEMS_NOT_FROM_THE_INPUTS,
    &WORK_ON_A_MISMATCH,
    &ITERABLE_TYPE_UNKNOWN,
    &ADVANCING_RUNS_CODE,
    &COLLECTION_MAY_CHANGE,
    &KEYS_MAY_CHANGE,
    &UNKNOWN_DECORATOR,
    &HANDED_ON,
    &BOUND_TWICE,
    &MADE_ELSEWHERE,
    &SOME_YIELDS,
    &CLASS_ENTER,
    &UNRESOLVED_CALL,
    &CONFIG_UNREAD,
    &NO_DISTRIBUTION,
    &UNREAD_BUILD,
    &NOT_RUN_ON_LOAD,
    &UNSEEN_MODULE,
    &NOT_INSTALLED_NAMES,
    &NOT_SPELLED,
    &TEST_MODULE,
    &MAY_LOAD_DYNAMICALLY,
    &NO_LOCK,
];

/// The cause `id` of the premise named `premise`.
pub fn cause(premise: &str, id: &str) -> Option<&'static OpenCause> {
    CAUSES
        .iter()
        .copied()
        .find(|c| c.premise.name == premise && c.id == id)
}

/// A condition of an exact rule's exact tier that is no premise of its claim: the claim is true
/// whatever it says (the rule pages say so under "Not part of the claim"), and a report is exact
/// only when it holds because the change then pays off (Safety × Profitability).
/// The premise rows, the claims, and the oracle's strips do not list it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Condition {
    pub name: &'static str,
    pub axis: Axis,
    pub states: &'static str,
    /// Where heki decides it, as [`Premise::decided_in`].
    pub decided_in: &'static [&'static str],
}

pub const TRIP_COUNT_OPEN: Condition = Condition {
    name: "Trip count open",
    axis: Axis::Profitability,
    states: "the data decides the number of times the loop runs, so the cost grows with it: the loop steps through items the data decides, as \"Origin\" establishes them (a parameter, the rows of a query, the lines of a file, the entries of a directory), and the code does not fix or cap their number",
    decided_in: &[
        "heki_ir::facts::FnIndex::fixed_trips",
        "heki_rules::eff_rules::DataOrigins::of_loop_items",
    ],
};

/// Why a report left a [`Condition`] open, from a closed list kept next to the condition, as
/// [`OpenCause`] is for a premise.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct ConditionCause {
    /// Unique within its condition, kebab-case.
    pub id: &'static str,
    pub condition: &'static Condition,
    pub states: &'static str,
    pub closer: Closer,
}

pub const TRIP_COUNT_FIXED: ConditionCause = ConditionCause {
    id: "trip-count-fixed",
    condition: &TRIP_COUNT_OPEN,
    states: "the code fixes or caps the loop's trip count (`range` of constants, a display, a slice, a length test, a counter): the change pays off only for a loop the data sizes",
    closer: Closer::None,
};

pub const TRIPS_FIXED_BY_THE_CODE: ConditionCause = ConditionCause {
    id: FIXED_BY_THE_CODE.id,
    condition: &TRIP_COUNT_OPEN,
    states: "some of the loop's items are ones the code fixes (a literal, a display, a module constant, `range` of constants), although it does not fix their number",
    closer: FIXED_BY_THE_CODE.closer,
};

pub const TRIPS_NOT_FROM_THE_DATA: ConditionCause = ConditionCause {
    id: ITEMS_NOT_FROM_THE_DATA.id,
    condition: &TRIP_COUNT_OPEN,
    states: "the loop's items come from something heki does not take as the data: a method's receiver (`self.layers`), a project function's result whose returns heki does not follow to such items, or a call heki does not resolve, so the program's structure may decide their number",
    closer: ITEMS_NOT_FROM_THE_DATA.closer,
};

pub const TRIPS_FROM_A_CALL_WITHOUT_ITEMS: ConditionCause = ConditionCause {
    id: LIBRARY_CALL_WITHOUT_ITEMS.id,
    condition: &TRIP_COUNT_OPEN,
    states: "the loop's items are a library call's result whose catalog entry does not say that the data decides their number (`items`)",
    closer: LIBRARY_CALL_WITHOUT_ITEMS.closer,
};

pub const TRIPS_WITHOUT_ITEMS_FOLLOWED: ConditionCause = ConditionCause {
    id: NO_ITEMS_FOLLOWED.id,
    condition: &TRIP_COUNT_OPEN,
    states: "heki follows no items the loop steps through: a `while` loop, `range` of a number that is no constant or length, or an iterable the walk does not decide",
    closer: NO_ITEMS_FOLLOWED.closer,
};

/// The causes of "Trip count open" for a loop whose items "Origin" does not establish as the
/// data's: one for each cause of "Origin", with its id and closer ([`trip_count_cause`]).
const TRIP_COUNT_ORIGIN_CAUSES: &[&ConditionCause] = &[
    &TRIPS_FIXED_BY_THE_CODE,
    &TRIPS_NOT_FROM_THE_DATA,
    &TRIPS_FROM_A_CALL_WITHOUT_ITEMS,
    &TRIPS_WITHOUT_ITEMS_FOLLOWED,
];

/// Every cause of a condition, once.
pub const CONDITION_CAUSES: &[&ConditionCause] = &[
    &TRIP_COUNT_FIXED,
    &TRIPS_FIXED_BY_THE_CODE,
    &TRIPS_NOT_FROM_THE_DATA,
    &TRIPS_FROM_A_CALL_WITHOUT_ITEMS,
    &TRIPS_WITHOUT_ITEMS_FOLLOWED,
];

/// The cause of "Trip count open" for a loop whose items are not the data's, `origin` being the
/// cause of "Origin" that says why ([`TRIP_COUNT_ORIGIN_CAUSES`]).
pub fn trip_count_cause(origin: &OpenCause) -> &'static ConditionCause {
    TRIP_COUNT_ORIGIN_CAUSES
        .iter()
        .copied()
        .find(|c| c.id == origin.id)
        .unwrap_or(&TRIPS_NOT_FROM_THE_DATA)
}

impl ConditionCause {
    /// The record of this cause on a report: where the condition is open, and what the
    /// statement leaves out.
    pub fn open_at(
        &'static self,
        at: Option<RelatedLocation>,
        detail: Option<String>,
    ) -> OpenRecord {
        OpenRecord::Condition(OpenCondition {
            axis: self.condition.axis,
            condition: self.condition.name,
            cause: self.id,
            at,
            detail,
        })
    }
}

/// The cause `id` of the condition named `condition`.
pub fn condition_cause(condition: &str, id: &str) -> Option<&'static ConditionCause> {
    CONDITION_CAUSES
        .iter()
        .copied()
        .find(|c| c.condition.name == condition && c.id == id)
}

const OPT_ACCUMULATION: &[&Premise] = &[
    &BUILTIN_TYPE_BY_CONSTRUCTION,
    &LOOP_CARRIED,
    &IN_A_LOOP,
    &REWRITE_PROVEN_SAFE,
];
const OPT_SCAN: &[&Premise] = &[
    &BUILTIN_TYPE_BY_CONSTRUCTION,
    &IN_A_LOOP,
    &REWRITE_PROVEN_SAFE,
];

/// The premises of the exact claim of the rule `code`, in the order its page lists them; empty
/// for a rule without an exact claim.
pub fn of_rule(code: &str) -> &'static [&'static Premise] {
    match code {
        "EFF101" => &[&EVERY_RETURN, &EVERY_IMPLEMENTATION, &WAITS],
        "EFF105" => &[
            &EVERY_RETURN,
            &EVERY_IMPLEMENTATION,
            &TOUCHES_THE_FILE_SYSTEM,
        ],
        "EFF109" => &[
            &NON_REENTRANT,
            &HELD,
            &SAME_LOCK,
            &EVERY_IMPLEMENTATION,
            &EVERY_RETURN,
        ],
        "EFF125" => &[
            &HANDLE_HELD,
            &SHARES_NO_DELETE,
            &SAME_PATH,
            &RUNS_ON_WINDOWS,
            &EVERY_IMPLEMENTATION,
            &EVERY_RETURN,
        ],
        "EFF116" => &[&GENERATOR_FUNCTION, &EVERY_IMPLEMENTATION, &NEVER_ITERATED],
        "EFF119" => &[&PLAIN_GENERATOR, &SCOPE_HELD, &HOLDS_ACROSS_ITS_YIELD],
        "DATA102" => &[&JSON_VALUE, &BOTH_KINDS, &NOT_KEPT_APART],
        "DATA103" => &[&JSON_VALUE, &FALSY_SCALAR],
        "DATA104" => &[&PATTERN_ARGUMENT, &DEFAULT_ENGINE, &ENGINE_REFUSES],
        "DATA105" => &[&QUOTED_LISTING, &USED_AS_A_NAME],
        "EFF103" => &[
            &ORIGIN,
            &EVERY_ITERATION,
            &EVERY_RETURN,
            &EVERY_IMPLEMENTATION,
            &SENDS,
        ],
        "EFF102" => &[
            &ORIGIN,
            &EVERY_ITERATION,
            &EVERY_RETURN,
            &EVERY_IMPLEMENTATION,
            &ALLOCATES,
        ],
        "DATA101" => &[
            &LOOP_CARRIED_ON_EVERY_PATH,
            &EVERY_ITERATION,
            &ORIGIN,
            &REALLOCATES,
        ],
        "MUT110" => &[
            &READ_ONLY_PARAMETER,
            &PASSED_AS_ITSELF,
            &CHANGED_AT_THE_LINE,
        ],
        "MUT101" => MUT101_CLAIM,
        "MUT111" => &[
            &CACHED_PROPERTY,
            &READS_ON_EVERY_PATH,
            &EVERY_IMPLEMENTATION,
            &PLAIN_WRITE,
            &KEPT_TO_THE_RETURN,
            &READS_THE_PROPERTY,
            &RUNS_THE_WRITER,
        ],
        "IMP102" => &[
            &CHAIN,
            &NOT_LOADED_BEFORE,
            &NO_IMPORT_ERROR_HANDLER,
            &NOT_A_SUBMODULE,
            &NOT_BOUND_YET,
            &NOT_BOUND_ELSEWHERE,
            &NOTHING_ELSE_LOADS_THE_CYCLE,
            &INSTALLED_NAMES,
            &SPELLED_NAMES,
            &NO_DYNAMIC_LOADING,
        ],
        "IMP105" => &[&LAZY_SERVED, &LAZY_BOUND_ON_READ, &LAZY_JOINED_AS_LIST],
        "IMP107" => &[
            &PUBLIC_MODULE,
            &EVERY_EXPORT_KNOWN,
            &EVERY_MEMBER_KNOWN,
            &PARAMETERS_KNOWN,
            &RECORDED_AND_GONE,
        ],
        "IMP106" => &[&LAZY_SERVED, &LAZY_IN_ALL, &LAZY_NO_DIR, &LAZY_NOT_HIDDEN],
        "IMP104" => &[
            &PACKAGE_CODE,
            &DEVELOPMENT_CODE,
            &IMPORTED_MODULE,
            &RUNS_ON_LOAD,
            &NO_MISSING_MODULE_HANDLER,
            &NO_DYNAMIC_LOADING,
        ],
        "IMP302" => &[
            &BASE_MODULE,
            &LOAD_CHAIN,
            &UNHANDLED_FAILURE,
            &EXTRA_DISTRIBUTION,
            &NO_COPY,
            &KNOWN_DEPENDENCIES,
            &NOT_INSTALLED_OTHERWISE,
        ],
        "MUT114" => &[
            &CACHED,
            &KEYED,
            &CONTAINER_KIND,
            &SAME_OBJECT,
            &EVERY_IMPLEMENTATION,
            &CHANGED_IN_PLACE,
        ],
        "MUT119" => &[&NEW_OBJECT, &UNNAMED, &CHANGED_IN_PLACE],
        "MUT121" => &[
            &SET_BY_INIT,
            &SKIPS_INIT,
            &NO_LATER_STORE,
            &NO_DEFAULT,
            &REACHES_THE_PATH,
            &UNGUARDED_READ,
        ],
        "OPT101" | "OPT102" | "OPT103" => OPT_ACCUMULATION,
        "OPT110" | "OPT111" | "OPT120" | "OPT121" | "OPT130" => OPT_SCAN,
        "OPT113" => &[
            &EQUALITY_OF_KEYS,
            &STEPS_THROUGH_INPUTS,
            &IDLE_ON_A_MISMATCH,
            &SAME_COLLECTION_SAME_KEYS,
        ],
        _ => &[],
    }
}

/// The tier of one report of the exact rule `code`: exact when every premise of its claim
/// ([`of_rule`]) is established, heuristic otherwise. A rule's report never claims more than
/// the table lists for it.
pub fn tier(code: &str, established: bool) -> Certainty {
    debug_assert!(
        !of_rule(code).is_empty(),
        "{code} decides an exact tier but has no premises in the table"
    );
    if established {
        Certainty::Exact
    } else {
        Certainty::Heuristic
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::CORE_RULES;

    #[test]
    fn every_exact_rule_has_premises_and_every_premise_a_rule() {
        for rule in CORE_RULES {
            let exact = rule.certainty == Certainty::Exact;
            // An experimental rule, or a select-only rule built heuristic first, decides the tier
            // of the claim it awaits its certification for (docs/precision.md): its reports stay
            // heuristic until then.
            let awaiting = crate::experimental::experimental_rule(rule.code).is_some()
                || crate::precision::AWAITING_CERTIFICATION.contains(&rule.code);
            let premises = !of_rule(rule.code).is_empty();
            assert!(
                exact <= premises && premises <= (exact || awaiting),
                "{}",
                rule.code
            );
        }
        for premise in ALL {
            assert!(
                CORE_RULES
                    .iter()
                    .any(|r| of_rule(r.code).iter().any(|p| p.name == premise.name)),
                "{} belongs to no rule",
                premise.name
            );
        }
    }

    #[test]
    fn premise_names_are_unique() {
        for (i, a) in ALL.iter().enumerate() {
            for b in &ALL[i + 1..] {
                assert_ne!(a.name, b.name);
            }
        }
    }

    #[test]
    fn every_cause_belongs_to_a_premise_of_the_table_once_and_is_kebab_case() {
        for (i, c) in CAUSES.iter().enumerate() {
            assert!(
                ALL.contains(&c.premise),
                "{} belongs to no premise of the table",
                c.id
            );
            assert!(
                !c.id.is_empty()
                    && !c.id.starts_with('-')
                    && !c.id.ends_with('-')
                    && !c.id.contains("--")
                    && c.id.chars().all(|ch| ch.is_ascii_lowercase() || ch == '-'),
                "{} is not kebab-case",
                c.id
            );
            for d in &CAUSES[i + 1..] {
                assert!(
                    c.premise.name != d.premise.name || c.id != d.id,
                    "{}: {} twice",
                    c.premise.name,
                    c.id
                );
            }
            assert_eq!(cause(c.premise.name, c.id), Some(*c));
        }
    }

    #[test]
    fn a_condition_is_no_premise_and_its_causes_are_unique_kebab_case() {
        let keys: std::collections::BTreeSet<(&str, &str)> = CONDITION_CAUSES
            .iter()
            .map(|c| (c.condition.name, c.id))
            .collect();
        assert_eq!(keys.len(), CONDITION_CAUSES.len(), "a cause twice");
        for c in CONDITION_CAUSES {
            assert!(
                ALL.iter().all(|p| p.name != c.condition.name),
                "{} is a premise row",
                c.condition.name
            );
            assert!(
                c.id.chars().all(|ch| ch.is_ascii_lowercase() || ch == '-')
                    && !c.id.starts_with('-')
                    && !c.id.ends_with('-'),
                "{} is not kebab-case",
                c.id
            );
            assert_eq!(condition_cause(c.condition.name, c.id), Some(*c));
        }
    }

    #[test]
    fn each_cause_of_origin_has_one_of_trip_count_open_with_its_closer() {
        let origin: Vec<&OpenCause> = CAUSES
            .iter()
            .copied()
            .filter(|c| *c.premise == ORIGIN)
            .collect();
        assert_eq!(origin.len(), TRIP_COUNT_ORIGIN_CAUSES.len());
        for o in origin {
            let c = trip_count_cause(o);
            assert_eq!((c.id, c.closer), (o.id, o.closer), "{}", o.id);
            assert_eq!(*c.condition, TRIP_COUNT_OPEN);
            assert!(CONDITION_CAUSES.contains(&c), "{}", o.id);
        }
    }

    #[test]
    fn the_causes_follow_the_order_of_their_premises() {
        let position = |c: &OpenCause| ALL.iter().position(|p| *p == c.premise);
        assert!(CAUSES.windows(2).all(|w| position(w[0]) <= position(w[1])));
    }

    #[test]
    fn every_obligation_kind_has_one_cause_of_the_rewrite_premise() {
        use ObligationKind as K;
        // Exhaustive: a new obligation kind does not compile here until it has its row.
        let row = |kind: ObligationKind| match kind {
            K::A1HazardFree => 0,
            K::AnalysisConverged => 1,
            K::ExactType => 2,
            K::Unique => 3,
            K::ExclusiveAccessAtWrite => 4,
            K::EvalOrderPreserved => 5,
            K::ExceptionStateSafe => 6,
            K::DictUnpackLeading => 7,
            K::SetOrderUnobserved => 8,
            K::ValueLoopInvariant => 9,
            K::ZeroTripExceptionSafe => 10,
            K::HashConsistentProbe => 11,
            K::NoIntermediateReads => 12,
            K::OnlyPairedAppends => 13,
            K::DequeEquivalentOps => 14,
            K::SideEffectFree => 15,
        };
        assert_eq!(OBLIGATION_CAUSES.len(), 16);
        for (i, (kind, cause)) in OBLIGATION_CAUSES.iter().enumerate() {
            assert_eq!(row(*kind), i, "{kind}");
            assert_eq!(cause.premise, &REWRITE_PROVEN_SAFE, "{kind}");
            assert_eq!(obligation_cause(*kind), *cause);
            assert!(CAUSES.contains(cause), "{kind}");
        }
    }
}
