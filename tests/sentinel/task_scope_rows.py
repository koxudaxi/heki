# The checks of the `task_scope` and `wraps_generator` rows, shared by the sentinels of the
# standard library and of the distributions (prepended to their checks as source text).
#
# `task_scope`: entering a `with` over what the row's call returns (or over an instance of the
# row's class) and cancelling the scope cancels the task that entered it. The scope is cancelled
# the way its kind is: a deadline 10 ms ahead (`timeout`, `move_on_after`, `fail_after` and
# their `_at` forms), a child task that raises (task groups and nurseries), or `cancel()`
# (`CancelScope`). The body's `sleep(1)` must end at once with the backend's cancellation.
#
# A library context manager that holds a scope across its `yield` (`pydantic_ai.Agent.iter`, the MCP
# clients, `trio_websocket.open_websocket`): there is no way to cancel such a scope from outside,
# so the row is checked by what it does. Every scope the library enters in the entering task
# (`asyncio.TaskGroup`, `asyncio.timeout`, AnyIO's and Trio's `CancelScope`, which their task
# groups and nurseries enter) is recorded, and the body of the `with` must run while one entered
# by the task that runs the body is still open (`LIBRARY_DRIVERS`: each row's offline set-up).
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


import os as _os
import sys as _sys
import threading as _threading

_OPEN = {}


def _current_key():
    task = None
    try:
        task = _asyncio.current_task()
    except RuntimeError:
        pass
    if task is None and "trio" in _sys.modules:
        try:
            task = _sys.modules["trio"].lowlevel.current_task()
        except RuntimeError:
            pass
    return (_threading.get_ident(), id(task))


def _spy(cls, enter, exit_):
    """Wrap `cls.enter` / `cls.exit_` to record the scopes the current task has open."""
    saved = (getattr(cls, enter), getattr(cls, exit_))

    def opened(self):
        _OPEN.setdefault(_current_key(), []).append(id(self))

    def closed(self):
        scopes = _OPEN.get(_current_key(), [])
        if id(self) in scopes:
            scopes.remove(id(self))

    if _inspect.iscoroutinefunction(saved[0]):

        async def entered(self, *args, **kwargs):
            opened(self)
            return await saved[0](self, *args, **kwargs)

        async def exited(self, *args, **kwargs):
            try:
                return await saved[1](self, *args, **kwargs)
            finally:
                closed(self)

    else:

        def entered(self, *args, **kwargs):
            opened(self)
            return saved[0](self, *args, **kwargs)

        def exited(self, *args, **kwargs):
            try:
                return saved[1](self, *args, **kwargs)
            finally:
                closed(self)

    setattr(cls, enter, entered)
    setattr(cls, exit_, exited)
    return lambda: (setattr(cls, enter, saved[0]), setattr(cls, exit_, saved[1]))


def _scope_classes(backend):
    """The classes whose enter and exit are the scopes of the backend, as (class, enter, exit)."""
    if backend == "trio":
        return []
    classes = [(_asyncio.TaskGroup, "__aenter__", "__aexit__")]
    timeouts = _importlib.import_module("asyncio.timeouts")
    classes.append((timeouts.Timeout, "__aenter__", "__aexit__"))
    try:
        anyio_asyncio = _importlib.import_module("anyio._backends._asyncio")
        classes.append((anyio_asyncio.CancelScope, "__enter__", "__exit__"))
    except ImportError:
        pass
    return classes


def _open_here():
    trio = _sys.modules.get("trio")
    if trio is not None:
        try:
            # Trio's own bookkeeping: the cancel scopes the running task is inside. Its
            # `__enter__` and `__exit__` are not wrapped, as their interrupt protection is read
            # from the code of the function.
            status, depth = trio.lowlevel.current_task()._cancel_status, 0
            while status is not None:
                depth, status = depth + 1, status.parent
            return depth
        except RuntimeError:
            pass
    return len(_OPEN.get(_current_key(), []))


def _http_factory(module):
    """A factory of the module's HTTP client class serving fixed answers, no network."""
    httpx = getattr(module, "httpx", None) or module.httpx2

    def handler(request):
        if request.method == "GET":
            return httpx.Response(
                200,
                headers={"content-type": "text/event-stream"},
                content=b"event: endpoint\r\ndata: /messages?session_id=sentinel\r\n\r\n",
            )
        return httpx.Response(202)

    def factory(headers=None, timeout=None, auth=None, **kwargs):
        return httpx.AsyncClient(transport=httpx.MockTransport(handler), headers=headers, auth=auth)

    return factory


def _agent_driver(method):
    def drive(symbol, obj):
        _os.environ["PYDANTIC_AI_NO_BANNER"] = "1"
        agent_module = _importlib.import_module("pydantic_ai")
        model = _importlib.import_module("pydantic_ai.models.test").TestModel()
        agent = agent_module.Agent(model)
        return getattr(agent, method)("sentinel")

    return drive


def _stdio_driver(symbol, obj):
    mcp = _importlib.import_module("mcp")
    params = mcp.StdioServerParameters(
        command=_sys.executable, args=["-I", "-c", "import time; time.sleep(30)"]
    )
    return obj(params)


def _sse_driver(symbol, obj):
    module = _importlib.import_module(obj.__module__)
    return obj("http://sentinel.invalid/sse", httpx_client_factory=_http_factory(module))


def _streamable_driver(symbol, obj):
    module = _importlib.import_module(obj.__module__)
    factory = _http_factory(module)
    if "http_client" in _inspect.signature(obj).parameters:
        return obj("http://sentinel.invalid/mcp", http_client=factory())
    return obj("http://sentinel.invalid/mcp", httpx_client_factory=factory)


def _session_driver(symbol, obj):
    anyio = _importlib.import_module("anyio")
    send, receive = anyio.create_memory_object_stream(1)
    other_send, other_receive = anyio.create_memory_object_stream(1)
    return obj(receive, other_send)


class _Served:
    """Starts a WebSocket server on the loopback address (the only connection the sentinel
    makes: the guard of the child is lifted for it) and gives the client's manager."""

    def __init__(self, obj, url_form):
        self.obj, self.url_form = obj, url_form

    async def __aenter__(self):
        import socket
        import _socket

        trio = _importlib.import_module("trio")
        trio_websocket = _importlib.import_module("trio_websocket")
        self.guard = (socket.socket.connect, socket.socket.connect_ex, socket.getaddrinfo)
        socket.socket.connect = _socket.socket.connect
        socket.socket.connect_ex = _socket.socket.connect_ex
        socket.getaddrinfo = _socket.getaddrinfo
        self.manager = trio.open_nursery()
        self.nursery = nursery = await self.manager.__aenter__()

        async def handler(request):
            await request.accept()

        server = await nursery.start(trio_websocket.serve_websocket, handler, "127.0.0.1", 0, None)
        port = server.port
        if self.url_form:
            return self.obj(f"ws://127.0.0.1:{port}/")
        return self.obj("127.0.0.1", port, "/", use_ssl=False)

    async def __aexit__(self, *exc):
        import socket

        self.nursery.cancel_scope.cancel()
        try:
            return await self.manager.__aexit__(*exc)
        finally:
            socket.socket.connect, socket.socket.connect_ex, socket.getaddrinfo = self.guard


def _websocket_driver(url_form):
    return lambda symbol, obj: _Served(obj, url_form)


LIBRARY_DRIVERS = {
    "trio_websocket.open_websocket": ("trio", _websocket_driver(False)),
    "trio_websocket.open_websocket_url": ("trio", _websocket_driver(True)),
    "pydantic_ai.Agent.iter": ("asyncio", _agent_driver("iter")),
    "pydantic_ai.agent.Agent.iter": ("asyncio", _agent_driver("iter")),
    "pydantic_ai.Agent.run_stream": ("asyncio", _agent_driver("run_stream")),
    "pydantic_ai.agent.Agent.run_stream": ("asyncio", _agent_driver("run_stream")),
    "mcp.client.stdio.stdio_client": ("asyncio", _stdio_driver),
    "mcp.stdio_client": ("asyncio", _stdio_driver),
    "mcp.client.sse.sse_client": ("asyncio", _sse_driver),
    "mcp.client.streamable_http.streamablehttp_client": ("asyncio", _streamable_driver),
    "mcp.client.streamable_http.streamable_http_client": ("asyncio", _streamable_driver),
    "mcp.ClientSession": ("asyncio", _session_driver),
    "mcp.client.session.ClientSession": ("asyncio", _session_driver),
}


def library_scope_failures(symbol, backend, make):
    seen = {}
    restore = [_spy(*row) for row in _scope_classes(backend)]

    async def enter(manager):
        before = _open_here()
        if hasattr(manager, "__aenter__"):
            async with manager:
                seen["held"] = _open_here() - before
        else:
            with manager:
                seen["held"] = _open_here() - before

    async def main():
        manager = make()
        if isinstance(manager, _Served):
            async with manager as served:
                await enter(served)
        else:
            await enter(manager)

    try:
        if backend == "trio":
            _importlib.import_module("trio").run(main)
        else:
            _asyncio.run(main())
    except BaseException as e:
        return [f"{symbol}: the sentinel could not run it: {e!r}"]
    finally:
        for undo in restore:
            undo()
    if seen.get("held", 0) < 1:
        return [f"{symbol}: task_scope, but the task running the body holds no scope inside it"]
    return []


def task_scope_failures(symbol, obj):
    if symbol in LIBRARY_DRIVERS:
        backend, driver = LIBRARY_DRIVERS[symbol]
        return library_scope_failures(symbol, backend, lambda: driver(symbol, obj))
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
