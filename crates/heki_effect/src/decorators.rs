//! What a decorator leaves of the function it decorates: the one table the premises about
//! decorated functions read. A decorator is known by the object its head is bound to in the
//! function's module ([`ModuleDecls::decorator_symbol`]), not by its spelling: a `final` the
//! project defines, or one of another library, may replace the function. Any decorator the
//! table does not name may replace the function, so a premise it touches is open.

use crate::{EffectSummary, ModuleDecls};
use serde::{Deserialize, Serialize};

/// One decorator heki knows, and which premises about the function it keeps.
pub(crate) struct Decorator {
    pub name: &'static str,
    /// The modules that define it. `None` for a `cached_property` of another module than
    /// `functools`, a getter by its name wherever it is imported from: only the catalog's
    /// `[[cached_properties]]` make one an exact claim's, and it keeps no other premise. A row
    /// naming them runs a coroutine function on the thread that awaits what it gives, if at all.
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
    /// A call that returns has run the body on the caller's thread (awaited it, in the caller's
    /// task, for a coroutine function) at least once, when the decorator is called with these
    /// options (words, one by position under its index) and those of `any_value` only. The library
    /// uses these before it runs the body, or to decide what the call returns. `None`: it may not
    /// have.
    pub runs: Option<&'static str>,
    /// The options that let the body run whatever they hold: the library uses them after the first
    /// run, or tests only whether they are true.
    pub any_value: &'static str,
    /// Reading the attribute on an instance runs the function (a getter).
    pub getter: bool,
    /// A `functools` cache beside it still keeps the function's own results (`MUT114`): it
    /// returns the object it is handed, or calls it as defined.
    pub beside_cache: bool,
    /// What it reads of the annotations of the function or class it decorates and of a class's
    /// methods (`heki recommend`'s read-only parameters, assumption T1).
    pub annotations: ReadsAnnotations,
    /// Called with arguments, it gives a decorator of the same row (`@dataclass(frozen=True)`).
    pub takes_arguments: bool,
    /// It hands what it decorates to code heki does not see, which calls it on its own: pytest
    /// runs a fixture for the tests that request it.
    pub hands_on: bool,
}

impl Decorator {
    /// Whether what it gives is no function, but an object a read of the attribute binds:
    /// anything written above it is handed that object.
    pub(crate) fn gives_descriptor(&self) -> bool {
        self.getter || matches!(self.name, "staticmethod" | "classmethod")
    }
}

/// What the decorators of a function leave of a call of it, all of it without one of these.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThroughDecorators {
    /// It may return another object than the body does, or hand that other arguments (a retry).
    pub may_replace: bool,
    /// It may return without having run the body ([`Decorator::runs`]).
    pub may_skip: bool,
    /// The body of a coroutine function may run on a thread without its event loop.
    pub may_leave_loop: bool,
}

impl ThroughDecorators {
    pub(crate) fn is_as_written(&self) -> bool {
        *self == Self::default()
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
    runs: Some(""),
    any_value: "",
    getter: false,
    beside_cache: false,
    annotations: ReadsAnnotations::Nothing,
    takes_arguments: false,
    hands_on: false,
};

/// No premise kept.
const REPLACES: Decorator = Decorator {
    keeps_call: false,
    keeps_arguments: false,
    keeps_return: false,
    runs: None,
    ..KEEPS
};

/// A retry, which calls the function at least once, with the options of backoff. `on_exception`
/// raises when it gives up, but with `raise_on_giveup=False` returns `None`, and `backoff.runtime`
/// has its `value` called before the function is.
const RETRIES: Decorator = Decorator {
    modules: Some(&["backoff"]),
    runs: Some("0 wait_gen max_tries max_time base factor max_value interval"),
    any_value: "1 exception predicate jitter giveup on_success on_backoff on_giveup logger \
        backoff_log_level giveup_log_level",
    annotations: ReadsAnnotations::Unknown,
    takes_arguments: true,
    ..REPLACES
};

/// Whether the call of tenacity's `symbol` hands what it is passed an exception or a result only
/// (`retry_if_exception(f)`). `retry_any(f)` hands `f` the state of the call.
pub(crate) fn hands_an_outcome(symbol: &str) -> bool {
    symbol.contains(".retry_if_") || symbol.contains(".retry_unless_")
}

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
        takes_arguments: true,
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
        takes_arguments: true,
        ..KEEPS
    },
    // A fixture: pytest runs the generator to its `yield` before each test requesting it and
    // resumes it after, so a generator fixture is a context manager. `pytest_asyncio` drives
    // an async one the same way.
    Decorator {
        name: "fixture",
        modules: Some(&["pytest", "_pytest.fixtures", "pytest_asyncio"]),
        annotations: ReadsAnnotations::Unknown,
        takes_arguments: true,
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
        takes_arguments: true,
        runs: Some("0 1 2 using savepoint durable"),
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
        takes_arguments: true,
        ..REPLACES
    },
    // tenacity's `retry` calls the function at least once and raises when it gives up. `sleep` may
    // be a coroutine function, which makes the wrapper of a plain function a coroutine function
    // too, `retry_error_callback` gives a call that failed each time a result, as a function given
    // as `retry` can, and a callable passed by position is taken for the function.
    Decorator {
        name: "retry",
        modules: Some(&["tenacity"]),
        runs: Some("before retry"),
        any_value: "stop wait after before_sleep reraise retry_error_cls enabled name",
        ..RETRIES
    },
    Decorator {
        name: "on_exception",
        ..RETRIES
    },
    Decorator {
        name: "on_predicate",
        ..RETRIES
    },
    // stamina's `retry` calls the function at least once and lets its last exception through, also
    // with retries turned off. Only its test mode uses `attempts` before the first call.
    Decorator {
        name: "retry",
        modules: Some(&["stamina"]),
        runs: Some("attempts"),
        any_value: "on timeout wait_initial wait_max wait_jitter wait_exp_base",
        ..RETRIES
    },
    // pydantic's `computed_field` makes a property of a function, and hands on a property it is
    // given.
    Decorator {
        name: "computed_field",
        modules: Some(&["pydantic", "pydantic.fields"]),
        keeps_arguments: true,
        getter: true,
        annotations: ReadsAnnotations::Unknown,
        takes_arguments: true,
        ..REPLACES
    },
];

/// The decorator of the table that `decorator` (its source text, on a function of the module
/// `decls` describes) is: the one its head is bound to there, written without a call
/// (`@final()` decorates with what calling `final` returns).
pub(crate) fn entry(decorator: &str, decls: &ModuleDecls) -> Option<&'static Decorator> {
    resolved_entry(decorator, &decls.decorator_symbol(decorator)?)
}

/// Match a decorator after the caller has resolved its head in the enclosing scope.
pub(crate) fn resolved_entry(decorator: &str, symbol: &str) -> Option<&'static Decorator> {
    applied_symbol(symbol, decorator.contains('('))
}

/// The decorator of the table the object `symbol` is, `called` with its options or applied itself.
pub(crate) fn applied_symbol(symbol: &str, called: bool) -> Option<&'static Decorator> {
    // Without a call `@functools.wraps` makes the function the one that is wrapped, and
    // `@backoff.on_predicate` its wait generator.
    of_symbol(symbol).filter(|d| match called {
        true => d.takes_arguments,
        false => !matches!(d.name, "wraps" | "on_predicate"),
    })
}

/// Whether `decorator` (its source text, on a function of the module `decls` describes) keeps
/// the call; `None` for a decorator outside the table.
pub(crate) fn entry_keeps_call(decorator: &str, decls: &ModuleDecls) -> Option<bool> {
    entry(decorator, decls).map(|d| d.keeps_call)
}

/// Whether the decorator `symbol` is ([`applied_symbol`]) hands the function the arguments of each
/// call as written: one of the table that keeps them, or a `functools` cache, which calls the
/// function with them when it holds no result for them.
pub(crate) fn keeps_arguments(symbol: &str, called: bool) -> bool {
    applied_symbol(symbol, called).is_some_and(|d| d.keeps_arguments)
        || FUNCTOOLS_CACHES.contains(&symbol)
}

const FUNCTOOLS_CACHES: &[&str] = &["functools.cache", "functools.lru_cache"];

/// Classes of applications, then their methods that register a function: those handed it
/// (`@app.before_request`), those called for a decorator (`@app.get("/")`), and what these call on
/// the object. The application awaits a coroutine function on its event loop.
const REGISTERS: &[&str] = &[
    "fastapi.FastAPI fastapi.applications.FastAPI: | get post put patch delete head options trace \
     api_route websocket middleware on_event exception_handler | add_api_route \
     add_api_websocket_route add_middleware add_exception_handler router",
    "fastapi.APIRouter fastapi.routing.APIRouter: | get post put patch delete head options trace \
     api_route websocket on_event | add_api_route add_api_websocket_route add_event_handler",
    "quart.Quart quart_trio.QuartTrio: before_request after_request before_serving after_serving | \
     get post put patch delete route websocket errorhandler | add_url_rule add_websocket",
    "quart.Blueprint: before_request after_request | \
     get post put patch delete route websocket errorhandler | add_url_rule add_websocket",
    "aiohttp.web.RouteTableDef: | get post put patch delete head options route",
    "aiogram.Router aiogram.Dispatcher: | message callback_query inline_query startup shutdown",
    "fastmcp.FastMCP mcp.server.fastmcp.FastMCP mcp.server.MCPServer \
     mcp.server.mcpserver.MCPServer: tool prompt | tool prompt resource custom_route | \
     add_tool add_resource add_prompt add_template",
    "cyclopts.App: command default | command default",
    "discord.Client: event |",
    "discord.ext.commands.Bot: event | command group listen | add_command add_listener",
    "discord.app_commands.CommandTree: error | command | add_command",
];

/// The methods of [`REGISTERS`] of the library class `class`.
pub(crate) fn registering_methods(class: &str) -> Option<&'static str> {
    REGISTERS.iter().find_map(|row| {
        let (classes, methods) = row.split_once(": ")?;
        classes.split(' ').any(|c| c == class).then_some(methods)
    })
}

/// Whether `decorator` is `functools.cache` or `functools.lru_cache`, applied directly or called
/// with its options (`@lru_cache(maxsize=None)`).
pub(crate) fn is_functools_cache(decorator: &str, decls: &ModuleDecls) -> bool {
    (decls.decorator_symbol(decorator)).is_some_and(|s| FUNCTOOLS_CACHES.contains(&&*s))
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
