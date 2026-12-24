//! What a decorator leaves of the function it decorates: the one table the premises about
//! decorated functions read. A decorator is known by the object its head is bound to in the
//! function's module ([`ModuleDecls::decorator_symbol`]), not by its spelling: a `final` the
//! project defines, or one of another library, may replace the function. Any decorator the
//! table does not name may replace the function, so a premise it touches is open.

use crate::{EffectSummary, ModuleDecls};
use heki_ast::{Applied, Argument};
use serde::{Deserialize, Serialize};

/// One decorator heki knows, and which premises about the function it keeps.
pub(crate) struct Decorator {
    pub name: &'static str,
    /// The modules that define it. `None` for a `cached_property` of another module than
    /// `functools`, a getter by its name wherever it is imported from: only the catalog's
    /// `[[cached_properties]]` make one an exact claim's, and it keeps no other premise.
    pub modules: Option<&'static [&'static str]>,
    /// Calling the function still runs its body as written: a generator function returns a
    /// generator, an `async def` a coroutine, a plain `def` what its body returns
    /// (`FunctionDecl::called_as_defined`).
    pub keeps_call: bool,
    /// Whenever the body runs, it is handed the arguments of the call as written: a call binds
    /// the parameters as it binds those of the function itself (`contextmanager` calls the
    /// generator function with them, a read of a property hands the getter the instance).
    /// pytest hands a fixture other objects, by name.
    pub keeps_arguments: bool,
    /// Every call runs the body and returns what it returns, a new object each time
    /// ([`keeps_returned_value`]); a cache hands out one object instead.
    pub keeps_return: bool,
    /// Whether a call that returns has run the body ([`ThroughDecorators::RunsBody`]).
    pub runs: BodyRuns,
    /// Reading the attribute on an instance runs the function (a getter).
    pub getter: bool,
    /// A `functools` cache beside it still keeps the function's own results (`MUT114`): it
    /// returns the object it is handed, or calls it as defined.
    pub beside_cache: bool,
    /// What it reads of the annotations of the function or class it decorates and of a class's
    /// methods (`heki recommend`'s read-only parameters, assumption T1).
    pub annotations: ReadsAnnotations,
    /// The forms in which it decorates the function.
    pub written: Written,
    /// It hands what it decorates to code heki does not see, which calls it on its own: pytest
    /// runs a fixture for the tests that request it.
    pub hands_on: bool,
}

/// How a decorator of the table is written. In another form it is handed something else than the
/// function, or gives something else than a function that calls it (`@functools.wraps` over a
/// `def` gives a decorator that nobody applied).
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Written {
    /// `@property`
    Bare,
    /// `@field_validator("name")`
    Called,
    /// `@dataclass` and `@dataclass(frozen=True)`
    Either,
}

impl Decorator {
    /// Whether it decorates in the form with a call (`called`), or in the one without.
    pub(crate) fn applies(&self, called: bool) -> bool {
        let other = if called {
            Written::Bare
        } else {
            Written::Called
        };
        self.written != other
    }
}

/// Whether a call through a decorator of the table that returns normally has run the body to its
/// normal end, on the caller's thread (awaited it, in the caller's task, for a coroutine
/// function).
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum BodyRuns {
    /// It may not have: a cache, a context manager, a fixture.
    May,
    Always,
    /// It has, unless the decorator is called with an option that changes it.
    Unless(&'static RetryCall),
}

/// The options of a retry decorator.
#[derive(PartialEq, Eq)]
pub(crate) struct RetryCall {
    /// The parameters of the decorator, in their order: a call passing another keyword may do
    /// anything.
    pub params: &'static [&'static str],
    /// The parameters that must be left out, or have this value, for each call that returns to
    /// have run the body.
    pub needs: &'static [(&'static str, Argument)],
    /// The hooks handed the dict that holds the keywords of every later run, which they may
    /// change.
    pub hooks: &'static [&'static str],
    /// The options handed it too, which are most often what a function of the library gives
    /// (`stop=stop_after_attempt(3)`) and then read none of it.
    pub strategies: &'static [&'static str],
}

impl RetryCall {
    /// Whether each option the decorator `text` passes is `fine`.
    fn all_passed(&self, text: &str, fine: impl Fn(&&'static str, Argument) -> bool) -> bool {
        match heki_ast::call_arguments(text, self.params, &|_| None) {
            Some(Applied::Directly) => true,
            Some(Applied::Called(passed)) => (self.params.iter().zip(passed))
                .all(|(p, arg)| arg == Argument::Absent || fine(p, arg)),
            None => false,
        }
    }

    /// Whether the decorator `text` passes none of the options that change it.
    fn runs_body(&self, text: &str) -> bool {
        self.all_passed(text, |p, arg| {
            (self.needs.iter()).all(|(name, value)| name != p || arg == *value)
        })
    }

    /// Whether every run gets the arguments of the call: no function the code passes sees the
    /// dict of its keywords.
    fn keeps_arguments(&self, text: &str) -> bool {
        self.all_passed(text, |p, arg| {
            arg == Argument::None
                || !(self.hooks.contains(p)
                    || self.strategies.contains(p) && arg == Argument::Function)
        })
    }
}

/// What the decorators of a function leave of a call of it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ThroughDecorators {
    /// Each hands out what the body returns, each time ([`keeps_returned_value`]).
    #[default]
    AsWritten,
    /// A call that returns has run the body ([`BodyRuns`]), and may return another object (a
    /// retry, a logging wrapper).
    RunsBody,
    /// The body may not run, or not there.
    MayReplace,
}

impl ThroughDecorators {
    pub(crate) fn is_as_written(&self) -> bool {
        matches!(self, Self::AsWritten)
    }
}

impl EffectSummary {
    /// Whether a call may skip the body or return another object than the body does.
    pub fn decorator_may_replace(&self) -> bool {
        !self.through_decorators.is_as_written()
    }
}

/// What a decorator of the table reads of annotations: a different annotation elsewhere changes
/// nothing it does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ReadsAnnotations {
    Nothing,
    /// For a class without a docstring, the signature of the constructor `inspect.signature`
    /// finds: the class's own `__new__` or `__init__` (`dataclass` writes the docstring
    /// `C(rows: list[int])` from it).
    ConstructorWithoutDocstring,
    /// A decorator known by its name only (`modules: None`), or one whose definition heki does
    /// not read (`pytest.fixture`): it may read any, so only the catalog can say it reads none.
    Unknown,
}

/// `typing.override` and `typing.final` only set an attribute on the object they are handed
/// (`__override__`, `__final__`) and return it; `typing_extensions` defines the same functions.
const TYPING: &[&str] = &["typing", "typing_extensions"];

/// Every premise kept: a call runs the body with the call's arguments and returns its result.
const KEEPS: Decorator = Decorator {
    name: "",
    modules: None,
    keeps_call: true,
    keeps_arguments: true,
    keeps_return: true,
    runs: BodyRuns::Always,
    getter: false,
    beside_cache: false,
    annotations: ReadsAnnotations::Nothing,
    written: Written::Bare,
    hands_on: false,
};

/// No premise kept.
const REPLACES: Decorator = Decorator {
    keeps_call: false,
    keeps_arguments: false,
    keeps_return: false,
    runs: BodyRuns::May,
    ..KEEPS
};

/// A retry decorator, whose row says when it runs the body.
const RETRIES: Decorator = Decorator {
    keeps_arguments: true,
    annotations: ReadsAnnotations::Unknown,
    written: Written::Called,
    ..REPLACES
};

/// A pydantic validator: the class holds a proxy whose attributes are those of the function, or
/// of the `classmethod` pydantic makes of it, so a call on the class may bind `cls` too.
const VALIDATES: Decorator = Decorator {
    keeps_arguments: false,
    annotations: ReadsAnnotations::Unknown,
    written: Written::Called,
    ..KEEPS
};

const BACKOFF: &[&str] = &["backoff", "backoff._decorator"];

/// The modules pydantic hands its validator decorators out of, those of version 1 included.
pub(crate) const PYDANTIC_VALIDATORS: &[&str] = &[
    "pydantic",
    "pydantic.functional_validators",
    "pydantic.class_validators",
    "pydantic.deprecated.class_validators",
    "pydantic.v1",
    "pydantic.v1.class_validators",
];

/// `sleep` may be a coroutine function, which makes the wrapper of a plain function a coroutine
/// function too, and `retry_error_callback` gives a call that failed each time a result.
const TENACITY_RETRY: RetryCall = RetryCall {
    params: &[
        "sleep",
        "stop",
        "wait",
        "retry",
        "before",
        "after",
        "before_sleep",
        "reraise",
        "retry_error_cls",
        "retry_error_callback",
        "name",
        "enabled",
    ],
    needs: &[
        ("sleep", Argument::Absent),
        ("retry_error_callback", Argument::None),
    ],
    hooks: &["before", "after", "before_sleep"],
    strategies: &["stop", "wait", "retry"],
};

/// The keywords after the options are those of backoff's wait generators. With
/// `raise_on_giveup=False`, a call that failed each time returns `None`.
const BACKOFF_ON_EXCEPTION: RetryCall = RetryCall {
    params: &[
        "wait_gen",
        "exception",
        "max_tries",
        "max_time",
        "jitter",
        "giveup",
        "on_success",
        "on_backoff",
        "on_giveup",
        "raise_on_giveup",
        "logger",
        "backoff_log_level",
        "giveup_log_level",
        "base",
        "factor",
        "max_value",
        "interval",
        "value",
    ],
    needs: &[("raise_on_giveup", Argument::Bool(true))],
    hooks: &["on_backoff"],
    strategies: &[],
};

const BACKOFF_ON_PREDICATE: RetryCall = RetryCall {
    params: &[
        "wait_gen",
        "predicate",
        "max_tries",
        "max_time",
        "jitter",
        "on_success",
        "on_backoff",
        "on_giveup",
        "logger",
        "backoff_log_level",
        "giveup_log_level",
        "base",
        "factor",
        "max_value",
        "interval",
        "value",
    ],
    needs: &[],
    hooks: &["on_backoff"],
    strategies: &[],
};

const STAMINA_RETRY: RetryCall = RetryCall {
    params: &[
        "on",
        "attempts",
        "timeout",
        "wait_initial",
        "wait_max",
        "wait_jitter",
        "wait_exp_base",
    ],
    needs: &[],
    hooks: &[],
    strategies: &[],
};

pub(crate) const DECORATORS: &[Decorator] = &[
    Decorator {
        name: "staticmethod",
        modules: Some(&["builtins"]),
        beside_cache: true,
        ..KEEPS
    },
    Decorator {
        name: "classmethod",
        modules: Some(&["builtins"]),
        beside_cache: true,
        ..KEEPS
    },
    Decorator {
        name: "abstractmethod",
        modules: Some(&["abc"]),
        ..KEEPS
    },
    Decorator {
        name: "override",
        modules: Some(TYPING),
        beside_cache: true,
        ..KEEPS
    },
    Decorator {
        name: "final",
        modules: Some(TYPING),
        beside_cache: true,
        ..KEEPS
    },
    Decorator {
        name: "property",
        modules: Some(&["builtins"]),
        keeps_call: false,
        getter: true,
        ..KEEPS
    },
    Decorator {
        name: "cached_property",
        modules: Some(&["functools"]),
        keeps_arguments: true,
        getter: true,
        ..REPLACES
    },
    // A `cached_property` of another module (`werkzeug.utils`, the project's own) after the
    // `functools` one, which [`of_symbol`] finds first.
    Decorator {
        name: "cached_property",
        modules: None,
        keeps_arguments: true,
        getter: true,
        annotations: ReadsAnnotations::Unknown,
        ..REPLACES
    },
    // Decorators that keep none of the premises above and read no annotation of what they
    // decorate but `dataclass`: the class-body annotations (its fields), and the constructor's
    // for the docstring it writes; a context manager decorator wraps the generator it is
    // handed without looking at its signature.
    Decorator {
        name: "dataclass",
        modules: Some(&["dataclasses"]),
        annotations: ReadsAnnotations::ConstructorWithoutDocstring,
        written: Written::Either,
        ..REPLACES
    },
    Decorator {
        name: "total_ordering",
        modules: Some(&["functools"]),
        ..REPLACES
    },
    Decorator {
        name: "unique",
        modules: Some(&["enum"]),
        ..REPLACES
    },
    Decorator {
        name: "contextmanager",
        modules: Some(&["contextlib"]),
        keeps_arguments: true,
        ..REPLACES
    },
    Decorator {
        name: "asynccontextmanager",
        modules: Some(&["contextlib"]),
        keeps_arguments: true,
        ..REPLACES
    },
    // OpenTelemetry's `_agnosticcontextmanager` is `contextmanager` with a `__call__` that also
    // wraps a coroutine function: a generator function it decorates makes a context manager.
    Decorator {
        name: "_agnosticcontextmanager",
        modules: Some(&["opentelemetry.util._decorator"]),
        keeps_arguments: true,
        ..REPLACES
    },
    // `functools.wraps(wrapped)` copies the name, the docstring and the annotations of `wrapped`
    // onto the function it decorates and returns that function: calling it runs its body. What
    // the annotations become is `wrapped`'s, so the row says nothing of what it reads.
    Decorator {
        name: "wraps",
        modules: Some(&["functools"]),
        beside_cache: true,
        annotations: ReadsAnnotations::Unknown,
        written: Written::Called,
        ..KEEPS
    },
    // A fixture: pytest runs the generator to its `yield` before each test requesting it and
    // resumes it after, so a generator fixture is a context manager. `pytest_asyncio` drives
    // an async one the same way.
    Decorator {
        name: "fixture",
        modules: Some(&["pytest", "_pytest.fixtures", "pytest_asyncio"]),
        annotations: ReadsAnnotations::Unknown,
        written: Written::Either,
        hands_on: true,
        ..REPLACES
    },
    // `trio.as_safe_channel` runs the async generator it decorates in a task of its own and
    // hands its items through a channel, entered as a context manager.
    Decorator {
        name: "as_safe_channel",
        modules: Some(&["trio"]),
        keeps_arguments: true,
        annotations: ReadsAnnotations::Unknown,
        ..REPLACES
    },
    // Django's `transaction.atomic`, bare or called with its options (`atomic(using="replica")`),
    // decorates with an `Atomic`, a `contextlib.ContextDecorator`: each call runs the function
    // inside a transaction with the call's arguments (`return func(*args, **kwds)`), and the
    // transaction runs code around the body.
    Decorator {
        name: "atomic",
        modules: Some(&["django.db.transaction"]),
        keeps_arguments: true,
        annotations: ReadsAnnotations::Unknown,
        written: Written::Either,
        runs: BodyRuns::Always,
        ..REPLACES
    },
    // OpenTelemetry's `Tracer.start_as_current_span(name, ...)`, applied as a decorator
    // (`@tracer.start_as_current_span("upsert")`), returns a manager `contextmanager` or
    // `_agnosticcontextmanager` makes, a `contextlib.ContextDecorator`: each call runs the
    // function inside a new span with the call's arguments. The tracer is a module global, so
    // the row is found through the class of the instance it holds.
    Decorator {
        name: "start_as_current_span",
        modules: Some(&[
            "opentelemetry.trace.Tracer",
            "opentelemetry.trace.ProxyTracer",
            "opentelemetry.trace.NoOpTracer",
            "opentelemetry.sdk.trace.Tracer",
        ]),
        keeps_arguments: true,
        annotations: ReadsAnnotations::Unknown,
        written: Written::Called,
        runs: BodyRuns::Always,
        ..REPLACES
    },
    // tenacity, backoff and stamina call the function on the caller's thread (await it in the
    // caller's task) with the call's arguments, at least once, and raise when they give up. A
    // retried call may return the result of a later run.
    Decorator {
        name: "retry",
        modules: Some(&["tenacity"]),
        runs: BodyRuns::Unless(&TENACITY_RETRY),
        written: Written::Either,
        ..RETRIES
    },
    Decorator {
        name: "on_exception",
        modules: Some(BACKOFF),
        runs: BodyRuns::Unless(&BACKOFF_ON_EXCEPTION),
        ..RETRIES
    },
    Decorator {
        name: "on_predicate",
        modules: Some(BACKOFF),
        runs: BodyRuns::Unless(&BACKOFF_ON_PREDICATE),
        ..RETRIES
    },
    Decorator {
        name: "retry",
        modules: Some(&["stamina", "stamina._core"]),
        runs: BodyRuns::Unless(&STAMINA_RETRY),
        ..RETRIES
    },
    // pydantic's `computed_field` makes a property of a function, and hands on a property it is
    // given: a read of the attribute runs the getter.
    Decorator {
        name: "computed_field",
        modules: Some(&["pydantic", "pydantic.fields"]),
        keeps_call: false,
        getter: true,
        annotations: ReadsAnnotations::Unknown,
        written: Written::Either,
        ..KEEPS
    },
    Decorator {
        name: "field_validator",
        modules: Some(PYDANTIC_VALIDATORS),
        ..VALIDATES
    },
    Decorator {
        name: "model_validator",
        modules: Some(PYDANTIC_VALIDATORS),
        ..VALIDATES
    },
    Decorator {
        name: "validator",
        modules: Some(PYDANTIC_VALIDATORS),
        ..VALIDATES
    },
    Decorator {
        name: "root_validator",
        modules: Some(PYDANTIC_VALIDATORS),
        written: Written::Either,
        ..VALIDATES
    },
];

/// The decorator of the table that `decorator` (its source text, on a function of the module
/// `decls` describes) is: the one its head is bound to there, written without a call
/// (`@final()` decorates with what calling `final` returns).
fn entry(decorator: &str, decls: &ModuleDecls) -> Option<&'static Decorator> {
    resolved_entry(decorator, &decls.decorator_symbol(decorator)?)
}

/// Match a decorator after the caller has resolved its head in the enclosing scope.
pub(crate) fn resolved_entry(decorator: &str, symbol: &str) -> Option<&'static Decorator> {
    let found = of_symbol(symbol)?;
    found.applies(decorator.contains('(')).then_some(found)
}

/// Whether `decorator` (its source text, on a function of the module `decls` describes) keeps
/// the call; `None` for a decorator outside the table.
pub(crate) fn entry_keeps_call(decorator: &str, decls: &ModuleDecls) -> Option<bool> {
    entry(decorator, decls).map(|d| d.keeps_call)
}

/// Whether `decorator` (its source text, on a function of the module `decls` describes) hands the
/// function the arguments of each call as written: a decorator of the table that keeps them, or a
/// `functools` cache, which calls the function with them when it holds no result for them.
pub(crate) fn keeps_arguments(decorator: &str, decls: &ModuleDecls) -> bool {
    let of_table = |d: &Decorator| match d.runs {
        BodyRuns::Unless(call) => call.keeps_arguments(decorator),
        BodyRuns::May | BodyRuns::Always => d.keeps_arguments,
    };
    is(decorator, decls, of_table) || is_functools_cache(decorator, decls)
}

/// Whether `decorator` is `functools.cache` or `functools.lru_cache`, applied directly or called
/// with its options (`@lru_cache(maxsize=None)`).
pub(crate) fn is_functools_cache(decorator: &str, decls: &ModuleDecls) -> bool {
    matches!(
        decls.decorator_symbol(decorator).as_deref(),
        Some("functools.cache" | "functools.lru_cache")
    )
}

/// The decorator of the table the object `symbol` names (`dataclasses.dataclass`).
pub(crate) fn of_symbol(symbol: &str) -> Option<&'static Decorator> {
    let (module, name) = symbol.rsplit_once('.')?;
    DECORATORS
        .iter()
        .find(|d| d.name == name && d.modules.is_none_or(|m| m.contains(&module)))
}

/// Whether `decorator` (its source text, on a function of the module `decls` describes) is a
/// decorator of the table that has `keep`.
pub(crate) fn is(decorator: &str, decls: &ModuleDecls, keep: impl Fn(&Decorator) -> bool) -> bool {
    entry(decorator, decls).is_some_and(keep)
}

/// Whether reading `f`, a method of the module `decls` describes, on an instance runs it: a
/// decorator makes a getter of it, not of a `classmethod` or `staticmethod`, which
/// `computed_field` hands on.
pub(crate) fn makes_getter(f: &heki_ir::IrFunction, decls: &ModuleDecls) -> bool {
    let mut decorators = f.decorators.iter();
    decorators.any(|d| is(d, decls, |k| k.getter))
        && !decorators.any(|d| {
            is(d, decls, |k| {
                matches!(k.name, "classmethod" | "staticmethod")
            })
        })
}

/// Whether a call through `decorator`, a decorator of the table written with no conditional
/// expression, that returns has run the body; `None` for a decorator outside the table.
pub(crate) fn runs_body(decorator: &str, decls: &ModuleDecls) -> Option<bool> {
    entry(decorator, decls).map(|d| match d.runs {
        BodyRuns::May => false,
        BodyRuns::Always => true,
        BodyRuns::Unless(call) => call.runs_body(decorator),
    })
}

/// Whether every decorator of `decorators` (their source text, on a function of the module
/// `decls` describes) has `keep`.
pub(crate) fn all_keep(
    decorators: &[String],
    decls: &ModuleDecls,
    keep: impl Fn(&Decorator) -> bool,
) -> bool {
    decorators.iter().all(|d| is(d, decls, &keep))
}

/// Whether calling a function decorated with `decorators` returns what its body returns: a
/// decorator may hand out one cached object (`@lru_cache`, `@cached_property`), so only the
/// decorators that call the body each time keep its result.
pub(crate) fn keeps_returned_value(decorators: &[String], decls: &ModuleDecls) -> bool {
    all_keep(decorators, decls, |d| d.keeps_return)
}

/// Whether `f` is a generator function decorated into a context manager: once with
/// `contextmanager` or OpenTelemetry's `_agnosticcontextmanager` (a generator), or with
/// `asynccontextmanager` (an async generator), every other decorator keeping the call, so
/// entering the manager runs the body to its `yield`.
pub(crate) fn makes_context_manager(f: &heki_ir::IrFunction, decls: &ModuleDecls) -> bool {
    let wrappers: &[&str] = match f.kind {
        heki_ir::FunctionKind::Generator => &["contextmanager", "_agnosticcontextmanager"],
        heki_ir::FunctionKind::AsyncGenerator => &["asynccontextmanager"],
        _ => return false,
    };
    let mut wrapped = 0;
    for d in &f.decorators {
        match entry(d, decls) {
            Some(found) if wrappers.contains(&found.name) => wrapped += 1,
            Some(found) if found.keeps_call => {}
            _ => return false,
        }
    }
    wrapped == 1
}
