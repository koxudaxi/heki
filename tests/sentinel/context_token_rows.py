# The check of the `context_token` rows, shared by the sentinels of the standard library and of
# the distributions (prepended to their checks as source text).
#
# `context_token = true`: entering a `with` over what the row's call returns changes what the
# library reads from the current context (the value of the variable, the current OpenTelemetry
# context, structlog's bound values, Sentry's current and isolation scopes), and exiting it in
# the same context puts the earlier value back.
# `context_token = { reset = ... }`: the call changes it and returns a token, and handing the
# token to the reset (a method of the same receiver by a bare name, a function by a dotted path;
# a mapping of tokens is passed as keywords) puts the earlier value back.
# For both, the value is one of the context, not of the process: the same exit or reset run in a
# copy of the context leaves the value set in the context that entered. A reset by token in
# another context raises (`ContextVar.reset`) or logs (`opentelemetry.context.detach`); both
# are let through here.

import contextvars as _contextvars
import importlib as _importlib
import logging as _logging


def _module(name):
    return _importlib.import_module(name)


def resolve_path(path):
    parts = path.split(".")
    for i in range(len(parts), 0, -1):
        try:
            obj = _importlib.import_module(".".join(parts[:i]))
        except ImportError:
            continue
        for name in parts[i:]:
            obj = getattr(obj, name)
        return obj
    raise ImportError(path)


def _observer(symbol, receiver):
    top = symbol.split(".")[0]
    if top == "contextvars":
        return lambda: receiver.get()
    if top in ("opentelemetry", "logfire"):
        return lambda: _module("opentelemetry.context").get_current()
    if top == "structlog":
        return lambda: dict(_module("structlog.contextvars").get_contextvars())
    if top == "sentry_sdk":
        scope = _module("sentry_sdk.scope").Scope
        return lambda: (id(scope.get_current_scope()), id(scope.get_isolation_scope()))
    raise LookupError(f"{symbol}: the sentinel does not know what the row sets")


def _receiver(symbol):
    # An instance to call a method row on: one the library makes, of the row's class or, for
    # the abstract `Tracer`, of its no-op implementation.
    owner = symbol.rpartition(".")[0]
    if owner == "contextvars.ContextVar":
        return _contextvars.ContextVar("sentinel", default="outer")
    if owner in ("opentelemetry.trace.Tracer", "opentelemetry.trace.NoOpTracer"):
        return _module("opentelemetry.trace").NoOpTracer()
    if owner == "opentelemetry.trace.ProxyTracer":
        return _module("opentelemetry.trace").get_tracer("sentinel")
    if owner == "opentelemetry.sdk.trace.Tracer":
        return _module("opentelemetry.sdk.trace").TracerProvider().get_tracer("sentinel")
    if owner in ("logfire.Logfire", "logfire._internal.main.Logfire"):
        return _module("logfire").Logfire()
    return None


def _arguments(symbol):
    name = symbol.rpartition(".")[2]
    if name == "set":
        return ("inner",), {}
    if name == "attach":
        return (_module("opentelemetry.context").set_value("sentinel", "inner"),), {}
    if name == "use_span":
        return (_module("opentelemetry.trace").INVALID_SPAN,), {}
    if name in ("start_as_current_span", "span"):
        return ("sentinel",), {}
    if name in ("bound_contextvars", "bind_contextvars"):
        return (), {"sentinel": "inner"}
    if name in ("use_scope", "use_isolation_scope"):
        return (_module("sentry_sdk").Scope(),), {}
    return (), {}


def _quietly(call, *args):
    # The library's own log of a failed reset (OpenTelemetry's "Failed to detach context") is
    # what the row says happens; keep it out of the sentinel's output.
    _logging.disable(_logging.CRITICAL)
    try:
        call(*args)
    except Exception:
        pass
    finally:
        _logging.disable(_logging.NOTSET)


def context_token_failures(symbol, obj, token):
    try:
        return _contextvars.copy_context().run(_context_token_failures, symbol, obj, token)
    except Exception as e:
        return [f"{symbol}: context_token: the check did not run: {e!r}"]


def _context_token_failures(symbol, obj, token):
    receiver = _receiver(symbol)
    call = getattr(receiver, symbol.rpartition(".")[2]) if receiver is not None else obj
    observe = _observer(symbol, receiver)
    args, kwargs = _arguments(symbol)
    scoped = token is True
    if not scoped:
        name = token["reset"]
        reset_call = getattr(receiver, name) if "." not in name else resolve_path(name)

        def reset(taken):
            if isinstance(taken, dict):
                return reset_call(**taken)
            return reset_call(taken)

    def take():
        if scoped:
            manager = call(*args, **kwargs)
            manager.__enter__()
            return manager
        return call(*args, **kwargs)

    def give(taken):
        if scoped:
            taken.__exit__(None, None, None)
        else:
            reset(taken)

    outer = observe()
    taken = take()
    inner = observe()
    give(taken)
    after = observe()
    failures = []
    if inner == outer:
        failures.append(f"{symbol}: context_token, but the call sets nothing the library reads")
    if after != outer:
        failures.append(f"{symbol}: context_token, but its exit or reset does not put the value back")
    entered = _contextvars.copy_context()

    def enter():
        return take(), observe()

    taken, inner = entered.run(enter)
    other = entered.run(_contextvars.copy_context)
    other.run(_quietly, give, taken)
    if entered.run(observe) != inner:
        failures.append(
            f"{symbol}: context_token, but an exit or reset in another context took the value back "
            "in the context that set it: it is no context variable"
        )
    return failures
