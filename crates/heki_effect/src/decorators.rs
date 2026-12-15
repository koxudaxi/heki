//! What a decorator leaves of the function it decorates: the one table the premises about
//! decorated functions read. A decorator is known by the object its head is bound to in the
//! function's module ([`ModuleDecls::decorator_symbol`]), not by its spelling: a `final` the
//! project defines, or one of another library, may replace the function. Any decorator the
//! table does not name may replace the function, so a premise it touches is open.

use crate::ModuleDecls;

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

pub(crate) const DECORATORS: &[Decorator] = &[
    Decorator {
        name: "staticmethod",
        modules: Some(&["builtins"]),
        keeps_call: true,
        keeps_arguments: true,
        keeps_return: true,
        getter: false,
        beside_cache: true,
        annotations: ReadsAnnotations::Nothing,
        takes_arguments: false,
        hands_on: false,
    },
    Decorator {
        name: "classmethod",
        modules: Some(&["builtins"]),
        keeps_call: true,
        keeps_arguments: true,
        keeps_return: true,
        getter: false,
        beside_cache: true,
        annotations: ReadsAnnotations::Nothing,
        takes_arguments: false,
        hands_on: false,
    },
    Decorator {
        name: "abstractmethod",
        modules: Some(&["abc"]),
        keeps_call: true,
        keeps_arguments: true,
        keeps_return: true,
        getter: false,
        beside_cache: false,
        annotations: ReadsAnnotations::Nothing,
        takes_arguments: false,
        hands_on: false,
    },
    Decorator {
        name: "override",
        modules: Some(TYPING),
        keeps_call: true,
        keeps_arguments: true,
        keeps_return: true,
        getter: false,
        beside_cache: true,
        annotations: ReadsAnnotations::Nothing,
        takes_arguments: false,
        hands_on: false,
    },
    Decorator {
        name: "final",
        modules: Some(TYPING),
        keeps_call: true,
        keeps_arguments: true,
        keeps_return: true,
        getter: false,
        beside_cache: true,
        annotations: ReadsAnnotations::Nothing,
        takes_arguments: false,
        hands_on: false,
    },
    Decorator {
        name: "property",
        modules: Some(&["builtins"]),
        keeps_call: false,
        keeps_arguments: true,
        keeps_return: true,
        getter: true,
        beside_cache: false,
        annotations: ReadsAnnotations::Nothing,
        takes_arguments: false,
        hands_on: false,
    },
    Decorator {
        name: "cached_property",
        modules: Some(&["functools"]),
        keeps_call: false,
        keeps_arguments: true,
        keeps_return: false,
        getter: true,
        beside_cache: false,
        annotations: ReadsAnnotations::Nothing,
        takes_arguments: false,
        hands_on: false,
    },
    // A `cached_property` of another module (`werkzeug.utils`, the project's own) after the
    // `functools` one, which [`of_symbol`] finds first.
    Decorator {
        name: "cached_property",
        modules: None,
        keeps_call: false,
        keeps_arguments: true,
        keeps_return: false,
        getter: true,
        beside_cache: false,
        annotations: ReadsAnnotations::Unknown,
        takes_arguments: false,
        hands_on: false,
    },
    // Decorators that keep none of the premises above and read no annotation of what they
    // decorate but `dataclass`: the class-body annotations (its fields), and the constructor's
    // for the docstring it writes; a context manager decorator wraps the generator it is
    // handed without looking at its signature.
    Decorator {
        name: "dataclass",
        modules: Some(&["dataclasses"]),
        keeps_call: false,
        keeps_arguments: false,
        keeps_return: false,
        getter: false,
        beside_cache: false,
        annotations: ReadsAnnotations::ConstructorWithoutDocstring,
        takes_arguments: true,
        hands_on: false,
    },
    Decorator {
        name: "total_ordering",
        modules: Some(&["functools"]),
        keeps_call: false,
        keeps_arguments: false,
        keeps_return: false,
        getter: false,
        beside_cache: false,
        annotations: ReadsAnnotations::Nothing,
        takes_arguments: false,
        hands_on: false,
    },
    Decorator {
        name: "unique",
        modules: Some(&["enum"]),
        keeps_call: false,
        keeps_arguments: false,
        keeps_return: false,
        getter: false,
        beside_cache: false,
        annotations: ReadsAnnotations::Nothing,
        takes_arguments: false,
        hands_on: false,
    },
    Decorator {
        name: "contextmanager",
        modules: Some(&["contextlib"]),
        keeps_call: false,
        keeps_arguments: true,
        keeps_return: false,
        getter: false,
        beside_cache: false,
        annotations: ReadsAnnotations::Nothing,
        takes_arguments: false,
        hands_on: false,
    },
    Decorator {
        name: "asynccontextmanager",
        modules: Some(&["contextlib"]),
        keeps_call: false,
        keeps_arguments: true,
        keeps_return: false,
        getter: false,
        beside_cache: false,
        annotations: ReadsAnnotations::Nothing,
        takes_arguments: false,
        hands_on: false,
    },
    // OpenTelemetry's `_agnosticcontextmanager` is `contextmanager` with a `__call__` that also
    // wraps a coroutine function: a generator function it decorates makes a context manager.
    Decorator {
        name: "_agnosticcontextmanager",
        modules: Some(&["opentelemetry.util._decorator"]),
        keeps_call: false,
        keeps_arguments: true,
        keeps_return: false,
        getter: false,
        beside_cache: false,
        annotations: ReadsAnnotations::Nothing,
        takes_arguments: false,
        hands_on: false,
    },
    // `functools.wraps(wrapped)` copies the name, the docstring and the annotations of `wrapped`
    // onto the function it decorates and returns that function: calling it runs its body. What
    // the annotations become is `wrapped`'s, so the row says nothing of what it reads.
    Decorator {
        name: "wraps",
        modules: Some(&["functools"]),
        keeps_call: true,
        keeps_arguments: true,
        keeps_return: true,
        getter: false,
        beside_cache: true,
        annotations: ReadsAnnotations::Unknown,
        takes_arguments: true,
        hands_on: false,
    },
    // A fixture: pytest runs the generator to its `yield` before each test requesting it and
    // resumes it after, so a generator fixture is a context manager. `pytest_asyncio` drives
    // an async one the same way.
    Decorator {
        name: "fixture",
        modules: Some(&["pytest", "_pytest.fixtures", "pytest_asyncio"]),
        keeps_call: false,
        keeps_arguments: false,
        keeps_return: false,
        getter: false,
        beside_cache: false,
        annotations: ReadsAnnotations::Unknown,
        takes_arguments: true,
        hands_on: true,
    },
    // `trio.as_safe_channel` runs the async generator it decorates in a task of its own and
    // hands its items through a channel, entered as a context manager.
    Decorator {
        name: "as_safe_channel",
        modules: Some(&["trio"]),
        keeps_call: false,
        keeps_arguments: true,
        keeps_return: false,
        getter: false,
        beside_cache: false,
        annotations: ReadsAnnotations::Unknown,
        takes_arguments: false,
        hands_on: false,
    },
    // Django's `transaction.atomic`, bare or called with its options (`atomic(using="replica")`),
    // decorates with an `Atomic`, a `contextlib.ContextDecorator`: each call runs the function
    // inside a transaction with the call's arguments (`return func(*args, **kwds)`), and the
    // transaction runs code around the body.
    Decorator {
        name: "atomic",
        modules: Some(&["django.db.transaction"]),
        keeps_call: false,
        keeps_arguments: true,
        keeps_return: false,
        getter: false,
        beside_cache: false,
        annotations: ReadsAnnotations::Unknown,
        takes_arguments: true,
        hands_on: false,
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
        keeps_call: false,
        keeps_arguments: true,
        keeps_return: false,
        getter: false,
        beside_cache: false,
        annotations: ReadsAnnotations::Unknown,
        takes_arguments: true,
        hands_on: false,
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
    (!decorator.contains('(') || found.takes_arguments).then_some(found)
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
    is(decorator, decls, |d| d.keeps_arguments) || is_functools_cache(decorator, decls)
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
