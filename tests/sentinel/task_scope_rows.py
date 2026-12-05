# The checks of the `task_scope` and `wraps_generator` rows, shared by the sentinels of the
# standard library and of the distributions (prepended to their checks as source text).
#
# `task_scope`: entering a `with` over what the row's call returns (or over an instance of the
# row's class) and cancelling the scope cancels the task that entered it. The scope is cancelled
# the way its kind is: a deadline 10 ms ahead (`timeout`, `move_on_after`, `fail_after` and
# their `_at` forms), a child task that raises (task groups and nurseries), or `cancel()`
# (`CancelScope`). The body's `sleep(1)` must end at once with the backend's cancellation.
#
# `wraps_generator`: the call, handed a generator function at the row's slot, gives something
# that runs the generator to its first `yield` before the code it wraps and resumes it after:
# a context manager (`contextlib`), a dependency of an endpoint (FastAPI's `Depends` and
# `Security`, driven through one ASGI request), or an application's lifespan (Starlette's and
# FastAPI's applications and routers, driven through the ASGI lifespan protocol).

import asyncio as _asyncio
import importlib as _importlib
import inspect as _inspect
import time as _time

_GROUPS = {"TaskGroup", "create_task_group", "open_nursery"}
_DELAYS = {"timeout", "move_on_after", "fail_after"}
_DEADLINES = {"timeout_at", "move_on_at", "fail_at"}


def _backend(symbol):
    top = symbol.split(".")[0]
    if top == "trio":
        trio = _importlib.import_module("trio")
        return trio.run, trio.sleep, trio.current_time, trio.Cancelled
    if top == "anyio":
        anyio = _importlib.import_module("anyio")

        def run(main):
            return anyio.run(main, backend="asyncio")

        return run, anyio.sleep, anyio.current_time, _asyncio.CancelledError
    return (
        lambda main: _asyncio.run(main()),
        _asyncio.sleep,
        lambda: _asyncio.get_running_loop().time(),
        _asyncio.CancelledError,
    )


def task_scope_failures(symbol, obj):
    run, sleep, now, cancelled = _backend(symbol)
    name = symbol.rpartition(".")[2]
    seen = {}

    async def failing_child():
        raise LookupError("child")

    async def body(scope):
        if name == "CancelScope":
            scope.cancel()
        elif name in _GROUPS:
            if hasattr(scope, "start_soon"):
                scope.start_soon(failing_child)
            else:
                scope.create_task(failing_child())
        start = _time.monotonic()
        try:
            await sleep(1)
        except BaseException as e:
            seen["raised"] = e
            raise
        finally:
            seen["elapsed"] = _time.monotonic() - start

    async def main():
        if name in _DELAYS:
            manager = obj(0.01)
        elif name in _DEADLINES:
            manager = obj(now() + 0.01)
        else:
            manager = obj()
        try:
            if hasattr(manager, "__aenter__"):
                async with manager as scope:
                    await body(scope if scope is not None else manager)
            else:
                with manager as scope:
                    await body(scope if scope is not None else manager)
        except BaseException as e:
            seen["after"] = e

    if name not in _GROUPS | _DELAYS | _DEADLINES | {"CancelScope"}:
        return [f"{symbol}: task_scope, but the sentinel has no way to cancel it"]
    try:
        run(main)
    except BaseException as e:
        return [f"{symbol}: the scope did not run: {e!r}"]
    raised = seen.get("raised")
    if not isinstance(raised, cancelled):
        return [f"{symbol}: cancelling the scope did not cancel the task inside: {raised!r}"]
    if seen.get("elapsed", 1) > 0.5:
        return [f"{symbol}: the task inside slept on after the scope was cancelled"]
    return []


def _argument_call(obj, slot, value):
    if slot.get("arg") is not None:
        return obj(*([None] * slot["arg"]), value)
    return obj(**{slot["param"]: value})


def _asgi(app, scope, messages):
    sent = []

    async def receive():
        return messages.pop(0) if messages else {"type": "http.disconnect"}

    async def send(message):
        sent.append(message)

    _asyncio.run(app(scope, receive, send))
    return sent


def wraps_generator_failures(symbol, obj, slot):
    events = []
    is_lifespan = slot.get("param") == "lifespan"
    is_async = is_lifespan or symbol.split(".")[0] == "fastapi" or "async" in symbol

    # A lifespan is handed the application and yields its state (none here); a dependency and a
    # context manager function take no argument here.
    if is_lifespan:

        async def generator(app):
            events.append("enter")
            yield
            events.append("exit")

    elif is_async:

        async def generator():
            events.append("enter")
            yield "value"
            events.append("exit")

    else:

        def generator():
            events.append("enter")
            yield "value"
            events.append("exit")

    try:
        made = _argument_call(obj, slot, generator)
        if is_lifespan:
            sent = _asgi(
                made,
                {"type": "lifespan", "asgi": {"version": "3.0"}, "state": {}},
                [{"type": "lifespan.startup"}, {"type": "lifespan.shutdown"}],
            )
            if [m["type"] for m in sent] != [
                "lifespan.startup.complete",
                "lifespan.shutdown.complete",
            ]:
                return [f"{symbol}: lifespan messages {sent!r}"]
            events.insert(1, "served")
        elif symbol.split(".")[0] == "fastapi":
            fastapi = _importlib.import_module("fastapi")
            app = fastapi.FastAPI()

            @app.get("/")
            async def endpoint(value=made):
                events.append(f"endpoint {value}")
                return {}

            _asgi(
                app,
                {
                    "type": "http",
                    "asgi": {"version": "3.0"},
                    "http_version": "1.1",
                    "method": "GET",
                    "scheme": "http",
                    "path": "/",
                    "raw_path": b"/",
                    "root_path": "",
                    "query_string": b"",
                    "headers": [],
                    "client": ("sentinel", 1),
                    "server": ("sentinel", 80),
                },
                [{"type": "http.request", "body": b"", "more_body": False}],
            )
            if events[:2] != ["enter", "endpoint value"]:
                return [f"{symbol}: the dependency ran as {events!r}"]
        elif _inspect.isasyncgenfunction(generator):

            async def use():
                async with made() as value:
                    events.append(f"inside {value}")

            _asyncio.run(use())
        else:
            with made() as value:
                events.append(f"inside {value}")
    except Exception as e:
        return [f"{symbol}: {e!r}"]
    if events[0] != "enter" or events[-1] != "exit" or len(events) != 3:
        return [f"{symbol}: the generator ran as {events!r}, not to its yield and back"]
    return []
